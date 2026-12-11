//! Rollout lease (CAD-268).
//!
//! One active lease, held in the daemon's database, gates `daemon restart`
//! and any schema crossing. Callers inside a cadence pane are
//! `$CADENCE_ALIAS`. Everyone else must pass `--as <identity>`. A path
//! or `HEAD` is never an identity.
//!
//! The lease table is created by schema 12. A database that is still on
//! schema 11 has no lease table, and the binary that wrote it has no
//! `cadence rollout` command, so it cannot record a backup receipt.
//! `authorize_migration` therefore refuses that crossing by default
//! (`no table` = `no lease`) and leaves the file untouched. The single
//! introduction of this feature is the explicit opt-in
//! `CADENCE_ROLLOUT_BOOTSTRAP=1`, which allows only schema 11 → 12 when
//! `rollout_leases` is absent. It does not authorize any later crossing.

use std::cell::{Cell, RefCell};
use std::collections::{HashMap, HashSet};
use std::fs::File;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use rusqlite::{params, Connection, OptionalExtension};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};

use crate::error::{Error, Result};
use crate::peer::proc_starttime;
use crate::store::{self, Store};

#[path = "rollout_caller.rs"]
mod caller;
#[path = "rollout_gate.rs"]
mod gate;
#[path = "rollout_grants.rs"]
mod grants;
#[path = "rollout_handoff.rs"]
mod handoff;
#[path = "rollout_host.rs"]
mod host;
#[path = "rollout_lease.rs"]
mod lease;
#[path = "rollout_migration.rs"]
mod migration;

use caller::*;
pub use caller::{
    db_file, parse_ttl, resolve_caller, resolve_caller_with, set_forwarded_identity, store_schema,
    unix_now, Caller, MigrationPermit, RestartTicket, SchemaCrossing,
};
use gate::*;
pub use gate::{ingest_gate_log, GateIngest};
use grants::*;
pub use grants::{
    canonical_state_dir, delegate_alias, grant, granted_lease_holder, note_restart_proceeded,
    require_delegate_grant, revoke, staging_delegate, staging_delegations, staging_register,
    staging_revoke, STAGING_OPS,
};
pub use handoff::{handoff, record_backup};
pub use host::require_operator;
use host::*;
pub use lease::{
    claim, reject_registered_alias, release, release_forced, renew, status, ClaimRequest,
};
pub use migration::{
    authorize_daemon_spawn, authorize_direct_run, authorize_migration, authorize_spawn_for,
    begin_restart, enforce_running_build, ensure_lease_tables, recheck_restart, sandbox_exempt,
    upsert_daemon_build,
};

/// Current store schema. v12 introduced `rollout_leases` and
/// `daemon_build`; v13 adds conversation threads (CAD-319); v14 adds
/// `agents.pid_start`, the recorded pid's process start time (CAD-385);
/// v15 adds `messages.priority` (CAD-158); v16 adds
/// `messages.issue`/`messages.worktree`, the dispatch lane a kickoff
/// belongs to (CAD-467); v17 adds the platform custody, grant and
/// project-default tables (CAD-366); v18 adds the pending-effect and
/// draft tables (CAD-506); v19 adds `app_grants.install_id`, the
/// install an app-derived grant belongs to (CAD-577).
/// CAD-753 keeps app record data in per-installation SQLite files;
/// this version tracks core tables only.
/// The newest migration in `store` writes this number.
/// v33 (CAD-1129): `app_favorites`, `app_install_requests` and
/// `app_update_checks` for the apps Explorer — new tables only.
/// v34 (CAD-1246): `events_alias_kind` on `events(alias, kind, seq)` —
/// an index only, so per-alias lookups stop full-scanning `events`.
/// v35 (CAD-1177): `app_tool_claims` and `app_tool_results`, the
/// standalone tool-invocation receipts — new tables only.
/// v36 (CAD-1282): `app_run_failures`, retrofitted for stores that passed the
/// `version < 20` block before CAD-1171 added it — one idempotent table.
/// v37 (CAD-1168): the retained `chat_files` table; v38 adds durable agent
/// and message participant identity; v39 adds topics, subscriptions and the
/// shared transcript; v40 (CAD-1393) adds company document template versions
/// and their drafts. v41 (CAD-1380/AOS-216) adds the `assistants`,
/// `assist_requests` and `job_subscribers` tables; v42 adds member job-request
/// provenance and `assist_stall_checks`; v43 adds `assist_job_shares`; v44
/// (CAD-1412) adds human principals, rooms, membership and read markers; v45
/// (CAD-1365) adds the metadata-only `app_media_*` tables; v46 (CAD-1337)
/// adds authenticated upload ownership and location metadata.
/// v47 (CAD-1423) adds notification preferences, device push consents and
/// private opaque notification intents; v48 (CAD-1420) adds the assistant
/// bootstrap state, template version and revision columns on the `assistants`
/// binding row.
/// v49 (CAD-914) adds resumable wiki transfer jobs and entry progress.
/// v50 (CAD-1482) adds retained image source lineage.
/// v51 (CAD-792) adds `app_run_artifact_fetches`, the successful worker
/// dependency-fetch receipt.
/// v52 (CAD-1548) adds `settings_authority` beside `model_defaults`.
/// v53 (CAD-804) adds `agents.gc_keep`, the explicit keep every agent-gc
/// path honours.
/// v54 (CAD-1239) adds the retired-agent archive marker, lifecycle revision
/// and retention triggers.
/// v55 (CAD-1353) adds `messages.stall_secs`, the budget chosen for one
/// dispatch, leaving `jobs.stall_secs` as the shared default.
/// v56 (CAD-1726) adds `artifacts`, the agent canvas artifact versions.
/// v57 (CAD-1853) adds the cloud-agent connection, its per-thread remote
/// session bindings, the explicit local assistant consent and the durable
/// operation correlation rows.
/// v58 records the operator's per-install automatic-update choice. The row
/// is a preference, not a grant: a routine checked release may apply, and a
/// release that changes declared access still waits for Apply.
/// v59 (CAD-1887) adds one operator disposition per succeeded run and at
/// most one selected ticket. Neither publishes the artifact.
///
/// v60 (CAD-1085) adds the protected Connection authority (config, reviewed
/// operation policy, approved manifest, one-use approval, quotes, immutable
/// dispatch rows, protected ledger and the metadata-only credential-entry
/// tables).
///
/// v61 (CAD-1962) adds workspace custody for an image an installation
/// imported into the shared media library, plus its accepted-intent ledger.
///
/// v62 (CAD-2042) denormalizes an owning run's installation/context and the
/// source-read marker onto capability receipts, with a partial scoped index,
/// so the retained-source page is an ordered range instead of a join+sort.
/// v63 (CAD-1857) adds `agent_endpoints`, the agent ingress endpoint registry.
///
/// v64 (CAD-2215) adds `assist_request_queue`, the durable acceptance of a
/// member job request before its canonical job exists. One row per
/// `(org, sub, request_key)` keeps a request pending behind an occupied
/// issue instead of refusing it; the joined autonomous promotion worker
/// turns it into the ordinary one-nonterminal-job-per-issue draft.
///
/// v65 (CAD-2215) adds `app_member_grants`, the explicit per-member grant for
/// one exact app conversation, retained as a revocable tombstone.
///
/// v66 (CAD-2215) adds the nullable
/// `connection_metadata.cursor_keyring_fingerprint`. `NULL` means the
/// operator never explicitly initialized the scoped-cursor keyring; the
/// migration never writes a value, so only the operator RPC can bind one.
///
/// v67 (CAD-2215) gives each app-conversation grant an authorization epoch.
/// Existing grants keep their authority; an explicit re-grant changes the
/// epoch, fencing readers that selected data under the previous grant.
///
/// v68 (CAD-2317) adds `routines`, `routine_runs`, `connection_policies`, and
/// `staged_routine_proposals`.
///
/// v69 (CAD-2378) adds `workspace_settings`, the company time zone.
///
/// v70 (CAD-2019 / CAD-2316 / CAD-2022) adds
/// `business_template_versions.source_format` (docx/html/authoring) and
/// `business_documents.has_unresolved_pricing`.
///
/// v71 (CAD-2711) adds `human_room_state`, `human_room_post_requests`,
/// `human_room_post_meta`, and `human_room_events` for unified `@mention`
/// outcomes, Human-Turn Brake counters, multi-agent request bindings, and
/// channel membership audit events.
/// v72 (CAD-2944 / CAD-2943) adds `project_budget_lines`, `project_variations`,
/// `project_quotations`, `project_invoices_bills`, `project_vendors`, and
/// `project_share_links` for Project Financials and scoped external share links.
pub const SCHEMA_VERSION: i64 = 72;

/// Last schema that has no lease table. The bootstrap opt-in covers
/// only this version.
pub const PRE_LEASE_SCHEMA: i64 = 11;

#[cfg(test)]
mod tests;
