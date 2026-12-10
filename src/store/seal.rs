//! Durable producer-closure latch + owner witness barrier (CAD-1011).
//!
//! One `cadence.sqlite3` writer gate: every mutation runs inside
//! `BEGIN IMMEDIATE` after a durable `closure_state` check evaluated *in*
//! the same transaction, so a queued writer either commits before the
//! barrier or sees `closed` and rolls back — no check-then-act gap, and the
//! check serializes at the file level against every connection (the
//! daemon's `Store`, `open_side`, and `rollout` writers).
//!
//! Callers get a `WriteTxn` facade — never the `Transaction`/`Connection` —
//! so a business callback cannot run `COMMIT`/`BEGIN`/`SAVEPOINT`/DDL,
//! cannot touch the latch/witness rows (those need the `Owner` arm), and
//! cannot return a borrowed `Statement`. The authorizer is the structural
//! deny that a prepared statement can never bypass (it fires at PREPARE);
//! the facade + `'t`/`R: 'static` bounds keep a prepared write inside the
//! armed window.
//!
//! `OpenMode::Protected` remains a refusal-only selector. Positive protected
//! opening requires an authenticated, externally consumed Store owner grant
//! before file creation, recovery or WAL mutation. Fresh init and externally
//! validated restore are distinct; no snapshot marker elects an incarnation.

use crate::error::{Error, Result};
use rusqlite::hooks::{AuthAction, Authorization};
use rusqlite::{Connection, OpenFlags, OptionalExtension, Transaction, TransactionBehavior};
use std::path::Path;
use std::sync::atomic::{AtomicU8, Ordering};
use std::sync::Arc;

use super::Store;

#[path = "owner.rs"]
pub(crate) mod owner;

#[cfg(any(
    test,
    all(
        debug_assertions,
        feature = "test-seam",
        target_os = "linux",
        target_arch = "x86_64"
    )
))]
#[path = "owner_guard.rs"]
pub(crate) mod owner_guard;

/// Raw SQLite callers must distinguish a lease refusal from a closure
/// refusal or a callback rejection. Only this module can construct the
/// marker, at the actual lease check; classifiers may inspect its type.
#[derive(Debug)]
pub(super) struct LeaseFenceRefusal(Error);

impl std::fmt::Display for LeaseFenceRefusal {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        self.0.fmt(f)
    }
}

impl std::error::Error for LeaseFenceRefusal {}

fn raw_lease_refusal(reason: String) -> rusqlite::Error {
    rusqlite::Error::ToSqlConversionFailure(Box::new(LeaseFenceRefusal(Error::rejected(format!(
        "store write refused — the daemon's hosted lease is lost: {reason}"
    )))))
}

/// Highest reviewed schema the guard understands. A newer/unknown
/// protected schema is `Unknown`, never default-open. v35 and v36 add only the
/// standalone `app_tool_claims`/`app_tool_results` tables and one retrofitted `app_run_failures` — they touch no
/// sealed/witnessed surface, so the guard's assumptions are unchanged.
/// v37 (CAD-1168) adds only the `chat_files` table, likewise. v38/v39
/// (CAD-818 threads) add participant identity, topics, subscriptions and the
/// shared transcript, touching no sealed surface. v40 (CAD-1393) adds only the
/// `business_template_*` tables and their triggers. v41-v43 (CAD-1380/AOS-216)
/// add member-assistant tables and provenance; v44 (CAD-1412) adds human room
/// tables; v45 (CAD-1365) adds only the metadata-only app_media_* tables.
/// v46 (CAD-1337) adds nullable upload ownership/location metadata,
/// the account registry and upload indexes. v47 (CAD-1423) adds notification
/// preferences, push devices and private intents. v48 (CAD-1420) adds only
/// the three `assistants` bootstrap lifecycle columns on the binding row.
/// v49 (CAD-914) adds wiki transfer job tables. v50 (CAD-1482) adds image
/// lineage. v51 (CAD-792) adds `app_run_artifact_fetches`, the worker
/// dependency-fetch receipt. v52 (CAD-1548) adds `settings_authority`.
/// v53 (CAD-804) adds `agents.gc_keep`; v54 (CAD-1239) adds the archive
/// marker and triggers; v55 (CAD-1353) adds `messages.stall_secs`; v56
/// (CAD-1726) adds the `artifacts` table; v57 (CAD-1853) adds the
/// cloud-agent connection, source, session and operation tables. v58 adds
/// `app_update_preferences`, the operator's per-install automatic-update
/// choice. v59 (CAD-1887) adds the operator disposition and selected-ticket
/// tables; v60 (CAD-1085) adds the connection-dispatch ledger tables; v61
/// (CAD-1962) adds the imported-media custody tables; v62 (CAD-2042) adds the
/// retained-source scope columns and page index plus a migration-progress
/// table; v63 (CAD-1857) adds `agent_endpoints`. v64 (CAD-2215) adds the
/// `assist_request_queue` table and an index on `assist_requests(job)`; v65
/// adds `app_member_grants`; v66 adds the nullable
/// `connection_metadata.cursor_keyring_fingerprint`; v67 adds and backfills
/// `app_member_grants.authorization_epoch`; v68 (CAD-2317) adds `routines`,
/// `routine_runs`, `connection_policies`, `staged_routine_proposals`, and
/// `credential_request_resolutions` (and their indexes). None changes a latch
/// or witness table or adds a trigger, so the bound extends to 68 (CAD-2310,
/// CAD-2317). v69 (CAD-2378) adds only `workspace_settings`, likewise; v70
/// (CAD-2019 / CAD-2316 / CAD-2022) adds only
/// `business_template_versions.source_format` and
/// `business_documents.has_unresolved_pricing`, likewise (bound extends to 70).
/// v71 (CAD-2711) adds only `human_room_state`, `human_room_post_requests`,
/// `human_room_post_meta`, and `human_room_events`, likewise (bound extends to 71).
/// v72 (CAD-2944) adds only `project_budget_lines`, `project_variations`,
/// `project_quotations`, `project_invoices_bills`, `project_vendors`, and
/// `project_share_links` (no latch/witness tables or triggers; bound extends to 72).
///
/// It stays a reviewed literal rather than `rollout::SCHEMA_VERSION`, so a
/// migration that does touch a latch or witness table is never accepted
/// unread; the assertion below fails the build when the two part.
pub(crate) const PROTECTED_SCHEMA_MAX: i64 = 72;
const _: () = assert!(
    PROTECTED_SCHEMA_MAX == crate::rollout::SCHEMA_VERSION,
    "review the new migrations for latch/witness tables, then raise PROTECTED_SCHEMA_MAX"
);

/// Arm level + transaction-control phase, shared between the `Store` and
/// the connection's authorizer. Atomic because the authorizer callback must
/// be `Send`; the conn mutex already serializes every transition, so the
/// atomics are only for `Send`-safety, never a second writer.
#[derive(Default)]
pub(super) struct GuardState {
    /// 0 = Disarmed (default; all writes denied), 1 = Business, 2 = Owner.
    arm: AtomicU8,
    /// 0 = Callback (deny tx-boundary), 1 = TxControl (guard's own
    /// BEGIN/COMMIT/ROLLBACK/SAVEPOINT window).
    phase: AtomicU8,
    pub(super) owner: std::sync::Mutex<Option<owner::CurrentDatabase>>,
}
impl GuardState {
    const DISARMED: u8 = 0;
    const BUSINESS: u8 = 1;
    const OWNER: u8 = 2;
    const CALLBACK: u8 = 0;
    const TX_CONTROL: u8 = 1;
}

/// The finite owner-maintenance operation a permit authorizes. A permit
/// minted for `Close` can never authorize `Witness` and vice versa — the
/// discriminant is a private field checked at the barrier, so separate
/// one-use permits cannot be repurposed across operations.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum OwnerOp {
    /// `propose_close` — flip the durable closure latch.
    Close,
    /// `witness_commit` — the sealed-store witness barrier.
    Witness,
}

/// A single-use, externally-issued authority to run ONE owner
/// maintenance operation on *this* database. The permit is bound to the
/// database's identity, the closure challenge, the operator's close
/// attempt, the produced artifact identity, the latch epoch and a
/// wall-clock deadline — every field is read back and compared against
/// the durable latch inside the sealed tx before the write commits.
///
/// Forgery resistance: the type is opaque — its fields are private and
/// there is no setter, `Default`, `Clone` or `Debug` deriving that would
/// let a caller reshape a permit mid-flight. `consumed` makes the
/// barrier one-use: `take()` flips the flag once; a second maintenance
/// call on the same permit refuses. A caller can never mint one — only
/// `OwnerMaintenancePermit::issue` (opaque authenticated private owner grant)
/// and the `#[cfg(test)]` synthetic factory produce one.
pub(super) struct OwnerMaintenancePermit {
    /// The operation this permit authorizes — `Close` vs `Witness`; a
    /// permit issued for one operation refuses the other.
    op: OwnerOp,
    /// The database this permit authorizes — bound to the *recorded local
    /// identity* (the canonicalized path at open), so a permit minted for
    /// one store cannot authorize maintenance on another. Real grants ALSO
    /// compare the external database id/incarnation/epoch under the writer lock.
    database_id: String,
    /// The closure challenge the sealed latch recorded.
    challenge: Vec<u8>,
    /// The operator's close-attempt identifier.
    attempt: String,
    /// The produced artifact identity the witness attests to.
    artifact: String,
    /// The latch epoch the closure was issued under.
    epoch: u64,
    /// Unix-deadline the permit expires at — a stale permit refuses.
    deadline_unix: i64,
    /// One-use barrier — flipped by `take()`; a spent permit refuses.
    consumed: std::sync::atomic::AtomicBool,
    grant: Option<owner::StoreOwnerGrant>,
}

impl OwnerMaintenancePermit {
    /// Only the authenticated constructor relay supplies this opaque grant.
    /// Binding selectors alone, a hosted lease or a launch grant cannot.
    #[cfg(all(target_os = "linux", target_arch = "x86_64"))]
    pub(super) fn issue(grant: owner::StoreOwnerGrant) -> Result<Self> {
        let b = grant.binding();
        b.validate()?;
        let op = match b.purpose {
            owner::Purpose::Close => OwnerOp::Close,
            owner::Purpose::Witness => OwnerOp::Witness,
            _ => return Err(Error::rejected("not a Store maintenance grant")),
        };
        grant.recheck()?;
        Ok(Self {
            op,
            database_id: b.path.clone(),
            challenge: b.challenge.clone(),
            attempt: b.attempt.clone(),
            artifact: b.artifact.clone(),
            epoch: b.database_epoch,
            deadline_unix: b.deadline_unix,
            consumed: std::sync::atomic::AtomicBool::new(false),
            grant: Some(grant),
        })
    }

    /// Test-only synthetic factory — `#[cfg(test)]` so a release build
    /// can never mint one even under `test-seam`. Exists purely so unit
    /// tests exercise the owner-maintenance barrier.
    #[cfg(test)]
    pub(super) fn synthetic(
        database_id: &str,
        op: OwnerOp,
        challenge: &[u8],
        attempt: &str,
        artifact: &str,
        epoch: u64,
        deadline_unix: i64,
    ) -> Self {
        Self {
            op,
            database_id: database_id.to_string(),
            challenge: challenge.to_vec(),
            attempt: attempt.to_string(),
            artifact: artifact.to_string(),
            epoch,
            deadline_unix,
            consumed: std::sync::atomic::AtomicBool::new(false),
            grant: None,
        }
    }

    fn recheck(&self, conn: &Connection) -> Result<()> {
        if self.deadline_unix <= super::now() as i64 {
            return Err(Error::rejected(
                "owner-maintenance permit is past its deadline",
            ));
        }
        if let Some(grant) = &self.grant {
            grant.recheck()?;
            owner::check_identity(conn, grant.binding(), false)?;
        }
        Ok(())
    }

    /// Consume the one-use barrier for `expected` operation — refuses a
    /// permit minted for a different operation, a stale deadline, or a
    /// second use. `Ok` flips `consumed` exactly once.
    fn take(&self, expected: OwnerOp) -> Result<()> {
        if self.op != expected {
            return Err(Error::rejected(
                "owner-maintenance permit authorizes a different operation",
            ));
        }
        if self.deadline_unix <= super::now() as i64 {
            return Err(Error::rejected(
                "owner-maintenance permit is past its deadline",
            ));
        }
        if self
            .consumed
            .swap(true, std::sync::atomic::Ordering::SeqCst)
        {
            return Err(Error::rejected(
                "owner-maintenance permit is already consumed",
            ));
        }
        if let Some(grant) = &self.grant {
            // Burn before dispatch; missing external ACK is UNKNOWN, never retry.
            grant.consume()?;
        }
        Ok(())
    }

    /// The recorded local identity this permit is bound to.
    fn database_id(&self) -> &str {
        &self.database_id
    }
}

/// RAII: set the arm level for the duration of one guarded tx; `Drop`
/// restores `Disarmed`. The write window cannot outlive its tx.
struct ArmGuard<'a> {
    state: &'a GuardState,
    previous: u8,
}
impl<'a> ArmGuard<'a> {
    fn enter(state: &'a GuardState, level: u8) -> Self {
        let previous = state.arm.swap(level, Ordering::SeqCst);
        Self { state, previous }
    }
}
impl Drop for ArmGuard<'_> {
    fn drop(&mut self) {
        self.state.arm.store(self.previous, Ordering::SeqCst);
    }
}

/// RAII: set `TxControl` only around the guard's own boundary statements;
/// `Drop` restores `Callback`. Always `Callback` while `f` runs.
struct ControlPhase<'a> {
    state: &'a GuardState,
}
impl<'a> ControlPhase<'a> {
    fn enter(state: &'a GuardState) -> Self {
        state.phase.store(GuardState::TX_CONTROL, Ordering::SeqCst);
        Self { state }
    }
}
impl Drop for ControlPhase<'_> {
    fn drop(&mut self) {
        self.state
            .phase
            .store(GuardState::CALLBACK, Ordering::SeqCst);
    }
}

/// Constructor/maintenance scope: run `f` with `arm=Owner` +
/// `phase=TxControl` for the duration — the only scope in which DDL,
/// migration DML and tx-boundary statements are authorized. Internal to
/// `open_inner`/`propose_close`/`witness_commit`; a caller can never mint
/// `Owner`. RAII restores both on drop (panic-safe).
/// The owner arming window — `store`-module-internal (pub(super)) so the
/// finite owner-maintenance ops (schema bootstrap, WAL conversion,
/// record/enforce/ingest, propose_close, witness_commit) and the conn()
/// poison-recovery write may arm `Owner`+`TxControl` — never a business
/// caller surface, never `pub(crate)`.
pub(super) fn with_owner_tx_control<R>(state: &GuardState, f: impl FnOnce() -> R) -> R {
    let _a = ArmGuard::enter(state, GuardState::OWNER);
    let _c = ControlPhase::enter(state);
    f()
}

/// Each migration step checks the latch under its own writer lock, preserving
/// completed earlier steps if a later migration fails. Call only inside the
/// constructor's private owner/control window so refusal can roll back.
pub(super) fn begin_legacy_migration_tx(conn: &Connection) -> Result<Transaction<'_>> {
    let tx = Transaction::new_unchecked(conn, TransactionBehavior::Immediate)?;
    require_legacy_writer_tx(&tx)?;
    Ok(tx)
}

/// One finite migration step; callback failure or panic rolls it back before
/// the owner/control window closes. A sibling latch refuses before DDL.
#[cfg(test)]
pub(super) fn with_legacy_migration_tx<R>(
    conn: &Connection,
    state: &GuardState,
    f: impl FnOnce(&Connection) -> Result<R>,
) -> Result<R> {
    with_owner_tx_control(state, || {
        let tx = begin_legacy_migration_tx(conn)?;
        match f(&tx) {
            Ok(value) => {
                tx.commit()?;
                Ok(value)
            }
            Err(error) => {
                tx.rollback()?;
                Err(error)
            }
        }
    })
}

/// SQLite built-ins the store's business SQL actually uses — enumerated
/// from `src/store/**`. Everything else, and `load_extension`, is denied.
const ALLOWED_FUNCTIONS: &[&str] = &[
    "coalesce",
    "ifnull",
    "nullif",
    "count",
    "max",
    "min",
    "sum",
    "total",
    "abs",
    "length",
    "substr",
    "replace",
    "lower",
    "upper",
    "hex",
    "typeof",
    "instr",
    "strftime",
    "datetime",
    "date",
    "time",
    "julianday",
    "unixepoch",
    "round",
    "printf",
    "glob",
    "like",
    "group_concat",
    "json_extract",
    "json_array",
    "json_object",
    "json_array_length",
    "json_type",
    "json_valid",
    "json_quote",
    "json_remove",
    "json_set",
    "json_insert",
    "changes",
    "last_insert_rowid",
    "random",
    "randomblob",
    "trim",
    "ltrim",
    "rtrim",
    "char",
    "unicode",
    "avg",
];

/// Functions that must never be reachable from a business or owner
/// statement — extension-load, filesystem, tokenizer and sqlite-version
/// introspection surface. The Function arm already denies anything not in
/// `ALLOWED_FUNCTIONS`; this list makes the dangerous set explicit so the
/// adversarial test can assert each name is refused.
const DENIED_FUNCTIONS: &[&str] = &[
    "load_extension",
    "fts3_tokenizer",
    "fts5_api",
    "readfile",
    "writefile",
    "sqlite_compileoption_get",
    "sqlite_compileoption_used",
    "sqlite_offset",
    "sqlite_source_id",
    "sqlite_version",
    "zipfile",
];

/// PRAGMAs that read schema metadata and legitimately take a table
/// argument — `PRAGMA table_info(x)` is a read, not a mutation. Allowed
/// in the business lane with or without the argument.
const QUERY_PRAGMAS: &[&str] = &[
    "table_info",
    "table_xinfo",
    "index_list",
    "index_info",
    "index_xinfo",
    "foreign_key_list",
    "integrity_check",
    "quick_check",
    "compile_options",
    "data_version",
];

/// PRAGMAs allowed in the business lane ONLY in their argument-free read
/// form (`PRAGMA name` — `pragma_value: None`). A value form is a write
/// (`journal_mode=WAL`, `user_version=9`, `application_id=…`) and must
/// not pass. `wal_checkpoint`, `optimize`, `busy_timeout`, `synchronous`,
/// `foreign_keys=`, `cache_size=` and every other connection-state or
/// mutating pragma are in neither list — a business statement never
/// alters connection state, checkpoints or schema; a checkpoint is an
/// explicit owner-lane operation.
const READ_PRAGMAS: &[&str] = &[
    "journal_mode",
    "user_version",
    "schema_version",
    "page_count",
    "page_size",
    "application_id",
    "database_list",
    "foreign_key_check",
    "busy_timeout",
    "synchronous",
    "foreign_keys",
    "recursive_triggers",
    "cache_size",
    "mmap_size",
    "auto_vacuum",
    "encoding",
    "locking_mode",
    "max_page_count",
    "defer_foreign_keys",
    "query_only",
];

/// The fail-closed SQLite authorizer, installed on every writable
/// `cadence.sqlite3` connection. Fires at PREPARE; combined with the
/// no-escape bounds it makes a prepared write unable to survive the armed
/// window. `Arc<GuardState>` is shared with the `Store`, so the same cells
/// the conn mutex drives feed the callback.
pub(super) fn install_authorizer(conn: &Connection, state: Arc<GuardState>) {
    conn.set_prepared_statement_cache_capacity(0);
    conn.authorizer(Some(move |ctx: rusqlite::hooks::AuthContext<'_>| {
        let armed = state.arm.load(Ordering::SeqCst);
        let tx_ctrl = state.phase.load(Ordering::SeqCst) == GuardState::TX_CONTROL;
        match ctx.action {
            // Transaction-boundary/savepoint actions are allowed ONLY in
            // the guard's private `TxControl` window — the WriteTxn facade
            // can't reach them, and a business or owner callback that issues
            // `COMMIT`/`BEGIN`/`SAVEPOINT`/`ROLLBACK` while the phase is
            // `Callback` is denied. This is the early-commit / tx-escape
            // denial; the name of a savepoint is never consulted.
            AuthAction::Transaction { .. } | AuthAction::Savepoint { .. } => {
                if tx_ctrl {
                    Authorization::Allow
                } else {
                    Authorization::Deny
                }
            }
            // DDL / attach / schema escape / analysis — owner-maintenance
            // (migrations) only, and only inside the guard's tx-control
            // window; never the business lane.
            AuthAction::CreateIndex { .. }
            | AuthAction::CreateTable { .. }
            | AuthAction::CreateTempIndex { .. }
            | AuthAction::CreateTempTable { .. }
            | AuthAction::CreateTempTrigger { .. }
            | AuthAction::CreateTempView { .. }
            | AuthAction::CreateTrigger { .. }
            | AuthAction::CreateView { .. }
            | AuthAction::DropIndex { .. }
            | AuthAction::DropTable { .. }
            | AuthAction::DropTempIndex { .. }
            | AuthAction::DropTempTable { .. }
            | AuthAction::DropTempTrigger { .. }
            | AuthAction::DropTempView { .. }
            | AuthAction::DropTrigger { .. }
            | AuthAction::DropView { .. }
            | AuthAction::AlterTable { .. }
            | AuthAction::Reindex { .. }
            | AuthAction::Analyze { .. }
            | AuthAction::CreateVtable { .. }
            | AuthAction::DropVtable { .. }
            | AuthAction::Attach { .. }
            | AuthAction::Detach { .. } => {
                // Owner-maintenance only; the owner arm is the authority,
                // not the tx-control phase (which gates BEGIN/COMMIT/
                // SAVEPOINT, not the DML/DDL inside the tx).
                if armed == GuardState::OWNER {
                    Authorization::Allow
                } else {
                    Authorization::Deny
                }
            }
            // The latch/witness rows are owner-maintenance only — a
            // business writer can never un-seal or forge a witness.
            AuthAction::Insert { table_name }
            | AuthAction::Update { table_name, .. }
            | AuthAction::Delete { table_name }
                if table_name == "closure_state"
                    || table_name == "owner_witness"
                    || table_name == "store_incarnation"
                    || table_name == "store_business_highwater"
                    || table_name == "store_witness_capture"
                    || table_name == "schema_version" =>
            {
                if armed == GuardState::OWNER {
                    Authorization::Allow
                } else {
                    Authorization::Deny
                }
            }
            AuthAction::Insert { .. } | AuthAction::Update { .. } | AuthAction::Delete { .. } => {
                if armed == GuardState::DISARMED {
                    Authorization::Deny
                } else {
                    Authorization::Allow
                }
            }
            AuthAction::Pragma {
                pragma_name,
                pragma_value,
            } => {
                // Business lane: only an argument-free read of a named
                // read-pragma passes. `PRAGMA optimize` (value-less but
                // mutating), `wal_checkpoint(TRUNCATE)`, `journal_mode=WAL`,
                // `busy_timeout`, `synchronous`, `foreign_keys=` and every
                // other value/arg form are denied — a business statement
                // never alters connection state, checkpoints or schema.
                // The owner lane may run pragma reads/writes for
                // maintenance (a checkpoint is its explicit operation).
                if armed == GuardState::OWNER
                    || QUERY_PRAGMAS.contains(&pragma_name)
                    || (pragma_value.is_none() && READ_PRAGMAS.contains(&pragma_name))
                {
                    Authorization::Allow
                } else {
                    Authorization::Deny
                }
            }
            AuthAction::Function { function_name } => {
                // Function names arrive in the caller's case; compare
                // case-insensitively. Dangerous extension/load/fs functions
                // are denied in every lane (owner included); the business
                // lane is restricted to the finite allowlist.
                let fname = function_name.to_ascii_lowercase();
                if DENIED_FUNCTIONS.contains(&fname.as_str()) {
                    Authorization::Deny
                } else if armed == GuardState::OWNER || ALLOWED_FUNCTIONS.contains(&fname.as_str())
                {
                    Authorization::Allow
                } else {
                    Authorization::Deny
                }
            }
            // Explicitly safe read actions — nothing else falls through.
            AuthAction::Read { .. } | AuthAction::Select | AuthAction::Recursive => {
                Authorization::Allow
            }
            // Deny-default: any current or future AuthAction variant not
            // named above is refused.
            _ => Authorization::Deny,
        }
    }));
}

/// The durable latch + witness schema — owner-maintenance writes only.
/// `closure_state` is one row (`id=1`); `owner_witness.seq` is the owner
/// barrier sequence, distinct from any business last-commit highwater.
#[allow(dead_code)]
pub(super) const SEAL_SCHEMA: &str = "
CREATE TABLE IF NOT EXISTS closure_state(
    id INTEGER PRIMARY KEY CHECK(id=1),
    closed INTEGER NOT NULL,
    reason TEXT,
    challenge BLOB,
    attempt TEXT,
    artifact TEXT,
    epoch INTEGER,
    witness_done INTEGER NOT NULL DEFAULT 0,
    closed_at REAL);
CREATE TABLE IF NOT EXISTS owner_witness(
    seq INTEGER PRIMARY KEY AUTOINCREMENT,
    challenge BLOB NOT NULL,
    attempt TEXT NOT NULL,
    artifact_identity TEXT NOT NULL,
    epoch INTEGER NOT NULL,
    db_schema INTEGER NOT NULL,
    committed_at REAL NOT NULL);
";

/// What the read-only preflight sees. The latch is refusal evidence, never
/// authority to *be* protected.
#[derive(Debug, PartialEq, Clone, Copy)]
pub(super) enum Preflight {
    /// No `closure_state` table — a pre-mechanism db.
    LatchAbsent,
    /// `closed=0`, well-formed — a protected-latch db, still open.
    LatchOpen,
    /// `closed=1` — sealed; refuse writable open in every mode.
    Sealed,
    /// `closure_state` present but unreadable/`closed`∉{0,1}/bad shape.
    Malformed,
}

fn table_exists(conn: &Connection, name: &str) -> rusqlite::Result<bool> {
    conn.query_row(
        "SELECT COUNT(*) FROM sqlite_schema WHERE type='table' AND name=?1",
        [name],
        |r| r.get::<_, i64>(0),
    )
    .map(|n| n > 0)
}

pub(super) fn preflight_read(conn: &Connection) -> rusqlite::Result<Preflight> {
    if !table_exists(conn, "closure_state")? {
        return Ok(Preflight::LatchAbsent);
    }
    match conn.query_row("SELECT closed FROM closure_state WHERE id=1", [], |r| {
        r.get::<_, i64>(0)
    }) {
        Ok(0) => Ok(Preflight::LatchOpen),
        Ok(1) => Ok(Preflight::Sealed),
        // Table present but no id=1 latch row yet — unsealed, treat as
        // open so a fixture-created schema stays writable.
        Err(rusqlite::Error::QueryReturnedNoRows) => Ok(Preflight::LatchOpen),
        Ok(_) | Err(_) => Ok(Preflight::Malformed),
    }
}

/// Deployment mode — chosen only inside authenticated daemon startup.
/// `Protected` is a *request*, not external authority.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum OpenMode {
    /// Non-protected deployment — today's behavior minus protected
    /// downgrade paths.
    Legacy,
    /// Requested protected operation: forces every strict refusal; the
    /// production constructor is unreachable, so a real protected open
    /// yields `Unknown`.
    Protected,
}

/// What `Store::verified_rollback` proved about the conn after a
/// poisoned panic — distinguishes a conn that was *already clean*
/// (autocommit, no rollback needed) from one whose live tx was actually
/// rolled back, and both from an *unverified* state (rollback attempted
/// but the conn never returned to autocommit, so it may still be inside
/// a tx). Recovery writes and `rolled_back` telemetry must only claim a
/// rollback that actually happened.
pub(super) enum PoisonRecovery {
    /// The conn was already in autocommit — nothing was rolled back.
    CleanAutocommit,
    /// A live tx existed and the ROLLBACK verifiably returned the conn
    /// to autocommit.
    RolledBack,
    /// A tx was open but the ROLLBACK was denied/failed or the conn is
    /// still not autocommit — rollback is UNVERIFIED; record no
    /// `rolled_back` event and run no recovery write.
    Unverified,
}

/// Why a writable open was refused.
#[derive(Debug)]
pub enum SealError {
    /// Durable latch set — the file was sealed; refuse writable.
    Closed(String),
    /// Missing/uninitialized/malformed/non-WAL/foreign — never default-open.
    Unknown(String),
}
/// Read-only latch check for sibling writers that open `cadence.sqlite3`
/// outside the `Store` (rollout `connect`/`immediate`, backup
/// copy-transform sources). Refuses when the file carries a closure
/// latch — sealed *or* open-latch — or when it can't be read. A
/// latch-absent legacy db and a non-existent path pass outside the fixed
/// protected enclave. Inside it, even absent/partial/shadow paths refuse;
/// only authentic owner startup can initialize the protected database.
pub(crate) fn preflight_writer_guard(path: &std::path::Path) -> Result<()> {
    owner::refuse_legacy_path(path)?;
    if !path.exists() {
        return Ok(());
    }
    let ro = Connection::open_with_flags(path, OpenFlags::SQLITE_OPEN_READ_ONLY)
        .map_err(|e| SealError::Unknown(format!("writer-guard open: {e}")))?;
    ro.busy_timeout(super::BUSY_TIMEOUT)
        .map_err(|e| SealError::Unknown(format!("writer-guard busy_timeout: {e}")))?;
    match preflight_read(&ro).map_err(|e| SealError::Unknown(format!("writer-guard read: {e}")))? {
        Preflight::LatchAbsent => Ok(()),
        Preflight::Sealed => {
            Err(SealError::Closed("producer closure latch is set — writes refused".into()).into())
        }
        Preflight::LatchOpen | Preflight::Malformed => Err(SealError::Unknown(
            "closure latch present on a sibling-writer path — refusing the write".into(),
        )
        .into()),
    }
}

impl From<SealError> for Error {
    fn from(e: SealError) -> Self {
        match e {
            SealError::Closed(why) => Error::rejected(format!("store sealed: {why}")),
            SealError::Unknown(why) => {
                Error::rejected(format!("store protected open unknown: {why}"))
            }
        }
    }
}

/// Recheck a legacy sibling writer after it has acquired BEGIN IMMEDIATE.
/// Only latch-absent databases qualify; this grants no protected authority.
/// Private callers must hold that transaction through their complete mutation.
pub(crate) fn require_legacy_writer_tx(tx: &Transaction<'_>) -> Result<()> {
    if tx.is_autocommit() {
        return Err(SealError::Unknown("sibling writer has no held transaction".into()).into());
    }
    let (name, filename): (String, String) =
        tx.query_row("PRAGMA database_list", [], |r| Ok((r.get(1)?, r.get(2)?)))?;
    if name != "main" {
        return Err(SealError::Unknown("sibling writer has no actual main database".into()).into());
    }
    owner::refuse_legacy_path(Path::new(&filename))?;
    match preflight_read(tx)
        .map_err(|e| SealError::Unknown(format!("held writer-guard read: {e}")))?
    {
        Preflight::LatchAbsent => Ok(()),
        Preflight::Sealed => {
            Err(SealError::Closed("producer closure latch is set — writes refused".into()).into())
        }
        Preflight::LatchOpen | Preflight::Malformed => Err(SealError::Unknown(
            "closure latch present on a sibling-writer path — refusing the write".into(),
        )
        .into()),
    }
}

/// What `preflight` decided for the open path.
#[derive(Debug)]
#[allow(clippy::enum_variant_names)]
pub(super) enum PreflightDecision {
    /// Legacy, file absent or table-less — today's compatible open.
    LegacyFresh,
    /// Legacy, present non-WAL db — autocommit `journal_mode=WAL` allowed.
    LegacyConvertWal,
    /// Legacy, present WAL db — compatible open.
    LegacyOpen,
}

impl Store {
    /// Closed native diagnostic on the SAME genuinely opened Store. Root must
    /// establish healthy original consumed/current custody and a writer-free
    /// window outside this local probe; its result is not remote CAS evidence.
    #[cfg(all(
        debug_assertions,
        feature = "test-seam",
        target_os = "linux",
        target_arch = "x86_64"
    ))]
    #[allow(dead_code)] // CAD-1085: retained-opening replay belongs to the superseded split launch.
    pub(crate) fn reconsume_owned_opening(&self) -> Result<()> {
        let owner = self
            .seal_state
            .owner
            .lock()
            .map_err(|_| Error::rejected("retained opening replay Store owner is poisoned"))?;
        owner
            .as_ref()
            .ok_or_else(|| {
                Error::rejected("retained opening replay has no authenticated Store owner")
            })?
            .reconsume_opening()
    }

    /// Read-only preflight on the file — zero business writes before the
    /// decision. Runs *before* the writable `Connection::open`/WAL flip.
    pub(super) fn preflight(path: &Path, mode: OpenMode) -> Result<PreflightDecision> {
        if mode == OpenMode::Legacy {
            owner::refuse_legacy_path(path)?;
        }
        if !path.exists() {
            return match mode {
                OpenMode::Protected => Err(SealError::Unknown(
                    "protected open requires an existing initialized database".into(),
                )
                .into()),
                OpenMode::Legacy => Ok(PreflightDecision::LegacyFresh),
            };
        }
        let ro = Connection::open_with_flags(path, OpenFlags::SQLITE_OPEN_READ_ONLY)
            .map_err(|e| SealError::Unknown(format!("read-only open failed: {e}")))?;
        ro.busy_timeout(super::BUSY_TIMEOUT)
            .map_err(|e| SealError::Unknown(format!("busy_timeout: {e}")))?;
        let jmode: String = ro
            .query_row("PRAGMA journal_mode", [], |r| r.get(0))
            .map_err(|e| SealError::Unknown(format!("journal_mode read: {e}")))?;
        let has_schema = table_exists(&ro, "schema_version")
            .map_err(|e| SealError::Unknown(format!("schema_version read: {e}")))?;
        let latch =
            preflight_read(&ro).map_err(|e| SealError::Unknown(format!("latch read: {e}")))?;
        drop(ro);
        match mode {
            OpenMode::Protected => match latch {
                Preflight::Malformed => {
                    Err(SealError::Unknown("malformed protected latch".into()).into())
                }
                Preflight::Sealed => Err(SealError::Closed("database is sealed".into()).into()),
                Preflight::LatchAbsent => Err(SealError::Unknown(
                    "protected database carries no closure latch".into(),
                )
                .into()),
                Preflight::LatchOpen if jmode != "wal" => {
                    Err(SealError::Unknown("protected database is not WAL".into()).into())
                }
                // closed=0 exists, but no external init/restore factory — a
                // real production protected open is unreachable here.
                Preflight::LatchOpen => Err(SealError::Unknown(
                    "production protected open has no proven provenance — \
                     only synthetic test fixtures reach a guarded protected store"
                        .into(),
                )
                .into()),
            },
            OpenMode::Legacy => match latch {
                Preflight::Malformed => {
                    Err(SealError::Unknown("malformed closure latch".into()).into())
                }
                Preflight::Sealed | Preflight::LatchOpen => Err(SealError::Closed(
                    "database carries a protected closure latch".into(),
                )
                .into()),
                Preflight::LatchAbsent if !has_schema => Ok(PreflightDecision::LegacyFresh),
                Preflight::LatchAbsent if jmode != "wal" => Ok(PreflightDecision::LegacyConvertWal),
                Preflight::LatchAbsent => Ok(PreflightDecision::LegacyOpen),
            },
        }
    }

    fn advance_business_highwater(&self, conn: &Connection) -> Result<()> {
        if !self.protected_open {
            return Ok(());
        }
        // A private owner-only row counts successful guarded business commits,
        // not messages/events and never the distinct owner_witness sequence.
        let _armed = ArmGuard::enter(&self.seal_state, GuardState::OWNER);
        if conn.execute(
            "UPDATE store_business_highwater SET sequence=sequence+1
             WHERE id=1 AND sequence>=0 AND sequence<9007199254740991",
            [],
        )? != 1
        {
            return Err(Error::rejected(
                "protected business highwater absent/malformed/exhausted",
            ));
        }
        Ok(())
    }

    fn check_owner_writer(&self, conn: &Connection) -> Result<()> {
        let owner = self
            .seal_state
            .owner
            .lock()
            .map_err(|_| Error::rejected("Store owner binding is poisoned"))?;
        if let Some(current) = owner.as_ref() {
            current.recheck()?;
            current.check_identity(conn)?;
        } else if self.protected_open {
            return Err(Error::rejected(
                "protected Store has no authenticated incarnation",
            ));
        }
        Ok(())
    }

    /// The durable closure check, evaluated inside the held
    /// `BEGIN IMMEDIATE` so it serializes with the writer.
    fn check_closed_tx(tx: &Connection) -> Result<()> {
        match preflight_read(tx) {
            Ok(Preflight::LatchAbsent) | Ok(Preflight::LatchOpen) => Ok(()),
            Ok(Preflight::Sealed) => Err(SealError::Closed(
                "producer closure latch is set — writes refused".into(),
            )
            .into()),
            Err(e) => Err(SealError::Unknown(format!(
                "cannot read the closure latch — refusing the write: {e}"
            ))
            .into()),
            Ok(other) => Err(SealError::Unknown(format!(
                "cannot read the closure latch — refusing the write: {other:?}"
            ))
            .into()),
        }
    }

    /// The ONLY producer write entry point. Takes the conn mutex, opens
    /// `BEGIN IMMEDIATE`, re-checks the durable closure latch *inside*
    /// that tx, then hands the callback a restricted [`WriteTxn`] —
    /// closure-check and every DML are one SQLite writer critical
    /// section. A sealed store refuses before `f` runs; a callback error
    /// or panic rolls back inside the guard's private `TxControl` window
    /// (a bare `Transaction` drop would be denied by the authorizer).
    #[cfg(test)]
    pub(crate) fn with_sealed_tx<R>(
        &self,
        f: impl for<'t> FnOnce(&mut WriteTxn<'t>) -> Result<R>,
    ) -> Result<R>
    where
        R: 'static,
    {
        self.sealed_tx(GuardState::BUSINESS, false, f)
    }

    /// A consistent read snapshot remains available after lease loss or
    /// closure. The authorizer stays Disarmed, so even facade DML verbs
    /// refuse; only the guard opens/finishes the deferred read transaction.
    /// Owned results cannot carry a prepared statement outside the snapshot.
    #[cfg(all(debug_assertions, feature = "test-seam"))]
    #[doc(hidden)]
    pub fn read_tx<R>(&self, f: impl for<'t> FnOnce(&mut WriteTxn<'t>) -> Result<R>) -> Result<R>
    where
        R: 'static,
    {
        self.sealed_tx(GuardState::DISARMED, true, f)
    }

    /// A consistent read snapshot remains available after lease loss or
    /// closure. The authorizer stays Disarmed, so even facade DML verbs
    /// refuse; only the guard opens/finishes the deferred read transaction.
    /// Owned results cannot carry a prepared statement outside the snapshot.
    #[cfg(not(all(debug_assertions, feature = "test-seam")))]
    pub(crate) fn read_tx<R>(
        &self,
        f: impl for<'t> FnOnce(&mut WriteTxn<'t>) -> Result<R>,
    ) -> Result<R>
    where
        R: 'static,
    {
        self.sealed_tx(GuardState::DISARMED, true, f)
    }

    /// [`Self::with_sealed_tx`] plus a fence re-check inside the held
    /// conn mutex — a writer fenced while waiting on the lock is refused
    /// before the arm and before `BEGIN`, so the fence/latch/DML decision
    /// is one serialized critical section. `fence` yields the refusal
    /// reason when the lease is lost; `|| None` passes always-armed.
    pub(crate) fn with_sealed_tx_fenced<R>(
        &self,
        fence: impl Fn() -> Option<String>,
        f: impl for<'t> FnOnce(&mut WriteTxn<'t>) -> Result<R>,
    ) -> Result<R>
    where
        R: 'static,
    {
        self.sealed_tx_fenced(GuardState::BUSINESS, false, Some(fence), f)
    }

    /// Raw-error variant of [`Self::with_sealed_tx_fenced`].
    pub(crate) fn with_sealed_tx_fenced_raw<T>(
        &self,
        fence: impl Fn() -> Option<String>,
        f: impl for<'t> FnOnce(&mut WriteTxn<'t>) -> rusqlite::Result<T>,
    ) -> rusqlite::Result<T>
    where
        T: 'static,
    {
        self.sealed_tx_fenced_raw(GuardState::BUSINESS, false, Some(fence), f)
    }

    fn sealed_tx<R>(
        &self,
        arm: u8,
        on_sealed: bool,
        f: impl for<'t> FnOnce(&mut WriteTxn<'t>) -> Result<R>,
    ) -> Result<R>
    where
        R: 'static,
    {
        self.sealed_tx_fenced(arm, on_sealed, None::<fn() -> Option<String>>, f)
    }

    fn sealed_tx_fenced<R>(
        &self,
        arm: u8,
        on_sealed: bool,
        fence: Option<impl Fn() -> Option<String>>,
        f: impl for<'t> FnOnce(&mut WriteTxn<'t>) -> Result<R>,
    ) -> Result<R>
    where
        R: 'static,
    {
        let guard = self.conn();
        let state = &*self.seal_state;
        // Re-check the hosted-lease fence INSIDE the held mutex — a
        // writer fenced while waiting on the lock is refused before the
        // arm and before `BEGIN`, so fence/latch/DML serialize together.
        if let Some(fence) = fence.as_ref() {
            if let Some(reason) = fence() {
                return Err(Error::rejected(format!(
                    "store write refused — the daemon's hosted lease is lost: {reason}"
                )));
            }
        }
        let _armed = ArmGuard::enter(state, arm);
        // `begin` runs in the guard's TxControl window so the authorizer
        // permits the tx boundary.
        let tx = {
            let _ctrl = ControlPhase::enter(state);
            let behavior = if arm == GuardState::DISARMED {
                TransactionBehavior::Deferred
            } else {
                TransactionBehavior::Immediate
            };
            Transaction::new_unchecked(&guard, behavior).map_err(|e| {
                // BEGIN has admitted no callback/DML: known nonpublication.
                if matches!(e, rusqlite::Error::SqliteFailure(ref code, _) if code.code == rusqlite::ErrorCode::DatabaseBusy || code.code == rusqlite::ErrorCode::DatabaseLocked) {
                    Error::busy_coded("busy", "guarded core writer is busy")
                } else {
                    Error::invalid("storage_unavailable", "guarded core writer could not begin")
                }
            })?
        };
        // BEGIN may have waited on another connection after the first check.
        // Refuse a lease lost during that wait before any callback begins.
        if let Some(reason) = fence.as_ref().and_then(|check| check()) {
            Self::rollback_tx(state, &guard, tx)?;
            return Err(Error::rejected(format!(
                "store write refused — the daemon's hosted lease is lost: {reason}"
            )));
        }
        if arm == GuardState::BUSINESS {
            if let Err(e) = self.check_owner_writer(&tx) {
                Self::rollback_tx(state, &guard, tx)?;
                return Err(e);
            }
        }
        // Producer/business writes refuse a sealed latch. `witness_commit`
        // is the owner barrier that legitimately writes *after* seal — it
        // passes `on_sealed` and verifies the latch itself inside `f`.
        if !on_sealed {
            if let Err(e) = Self::check_closed_tx(&tx) {
                // A rollback failure is reported alongside the latch
                // refusal — never silently swallowed.
                Self::rollback_tx(state, &guard, tx)?;
                return Err(e);
            }
        }
        // (fall through) `f` runs with phase=Callback — the facade can
        // issue DML/read but no tx boundary; a panic is caught so the
        // rollback runs under TxControl, not a denied Transaction drop.
        // The facade borrow is scoped to the closure call so `tx` is
        // free to move/rollback/commit once it ends.
        let outcome = {
            let mut facade = WriteTxn { tx: &tx };
            std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| f(&mut facade)))
        };
        match outcome {
            Ok(Ok(v)) => {
                if let Some(reason) = fence.as_ref().and_then(|check| check()) {
                    Self::rollback_tx(state, &guard, tx)?;
                    return Err(Error::rejected(format!(
                        "store write refused — the daemon's hosted lease is lost: {reason}"
                    )));
                }
                if arm == GuardState::BUSINESS {
                    if let Err(e) = self
                        .advance_business_highwater(&tx)
                        .and_then(|()| self.check_owner_writer(&tx))
                    {
                        Self::rollback_tx(state, &guard, tx)?;
                        return Err(e);
                    }
                }
                let _ctrl = ControlPhase::enter(state);
                // Never infer nonpublication from autocommit after COMMIT error.
                tx.commit().map_err(|_| {
                    Error::invalid("outcome_unknown", "guarded core commit outcome unknown")
                })?;
                Ok(v)
            }
            Ok(Err(e)) => {
                // Propagate a rollback failure over the callback error —
                // a still-open tx is a worse fault than the abort itself.
                Self::rollback_tx(state, &guard, tx)?;
                Err(e)
            }
            Err(payload) => {
                // On unwind we still must not leave the conn inside a
                // tx; log a rollback failure, then resume the panic.
                if let Err(rb) = Self::rollback_tx(state, &guard, tx) {
                    eprintln!("store: sealed-tx panic rollback failed: {rb}");
                }
                std::panic::resume_unwind(payload);
            }
        }
    }

    /// `sealed_tx` with the rusqlite error channel preserved end-to-end —
    /// the callback and the boundary calls return `rusqlite::Result` so a
    /// caller classifies BUSY/constraint at the source.
    fn sealed_tx_fenced_raw<T>(
        &self,
        arm: u8,
        on_sealed: bool,
        fence: Option<impl Fn() -> Option<String>>,
        f: impl for<'t> FnOnce(&mut WriteTxn<'t>) -> rusqlite::Result<T>,
    ) -> rusqlite::Result<T>
    where
        T: 'static,
    {
        let guard = self.conn();
        let state = &*self.seal_state;
        if let Some(fence) = fence.as_ref() {
            if let Some(reason) = fence() {
                return Err(raw_lease_refusal(reason));
            }
        }
        let _armed = ArmGuard::enter(state, arm);
        let tx = {
            let _ctrl = ControlPhase::enter(state);
            Transaction::new_unchecked(&guard, TransactionBehavior::Immediate)?
        };
        if let Some(reason) = fence.as_ref().and_then(|check| check()) {
            if let Err(rb) = Self::rollback_tx(state, &guard, tx) {
                return Err(rusqlite::Error::ToSqlConversionFailure(Box::new(rb)));
            }
            return Err(raw_lease_refusal(reason));
        }
        if arm == GuardState::BUSINESS {
            if let Err(e) = self.check_owner_writer(&tx) {
                Self::rollback_tx(state, &guard, tx)
                    .map_err(|rb| rusqlite::Error::ToSqlConversionFailure(Box::new(rb)))?;
                return Err(rusqlite::Error::ToSqlConversionFailure(Box::new(e)));
            }
        }
        if !on_sealed {
            if let Err(e) = Self::check_closed_tx(&tx) {
                if let Err(rb) = Self::rollback_tx(state, &guard, tx) {
                    return Err(rusqlite::Error::ToSqlConversionFailure(Box::new(rb)));
                }
                return Err(rusqlite::Error::ToSqlConversionFailure(Box::new(e)));
            }
        }
        let outcome = {
            let mut facade = WriteTxn { tx: &tx };
            std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| f(&mut facade)))
        };
        match outcome {
            Ok(Ok(v)) => {
                if let Some(reason) = fence.as_ref().and_then(|check| check()) {
                    if let Err(rb) = Self::rollback_tx(state, &guard, tx) {
                        return Err(rusqlite::Error::ToSqlConversionFailure(Box::new(rb)));
                    }
                    return Err(raw_lease_refusal(reason));
                }
                if arm == GuardState::BUSINESS {
                    if let Err(e) = self
                        .advance_business_highwater(&tx)
                        .and_then(|()| self.check_owner_writer(&tx))
                    {
                        Self::rollback_tx(state, &guard, tx)
                            .map_err(|rb| rusqlite::Error::ToSqlConversionFailure(Box::new(rb)))?;
                        return Err(rusqlite::Error::ToSqlConversionFailure(Box::new(e)));
                    }
                }
                let _ctrl = ControlPhase::enter(state);
                tx.commit()?;
                Ok(v)
            }
            Ok(Err(e)) => {
                if let Err(rb) = Self::rollback_tx(state, &guard, tx) {
                    return Err(rusqlite::Error::ToSqlConversionFailure(Box::new(rb)));
                }
                Err(e)
            }
            Err(payload) => {
                if let Err(rb) = Self::rollback_tx(state, &guard, tx) {
                    eprintln!("store: sealed-tx panic rollback failed: {rb}");
                }
                std::panic::resume_unwind(payload);
            }
        }
    }

    /// Roll the live `BEGIN IMMEDIATE` back inside the guard's private
    /// `TxControl` window — the authorizer denies a `ROLLBACK` issued at
    /// `phase=Callback`, so the owner performs it here, never the
    /// callback's own `Transaction` drop (which would be refused and
    /// leave the connection inside a tx).
    ///
    /// Verified, not assumed: `tx.rollback()` runs `ROLLBACK` under
    /// TxControl, then we check the *actual* `conn.is_autocommit()` — the
    /// connection is passed in explicitly precisely so the verification
    /// reads live state, not the `rollback()` return value. `Ok` only
    /// when the conn is genuinely back in autocommit; a `rollback()`
    /// error, or a conn still inside a tx afterwards, is a reported
    /// failure — never a silent `Ok`.
    fn rollback_tx(state: &GuardState, conn: &Connection, tx: Transaction<'_>) -> Result<()> {
        let rb_err = {
            let _ctrl = ControlPhase::enter(state);
            tx.rollback().err()
        };
        if let Some(e) = rb_err {
            let _ = e;
            return Err(Error::invalid(
                "outcome_unknown",
                "guarded core rollback outcome unknown",
            ));
        }
        if !conn.is_autocommit() {
            return Err(Error::invalid(
                "outcome_unknown",
                "guarded core rollback unverified",
            ));
        }
        Ok(())
    }

    /// Verified rollback for the *guard's* connection after a panic while
    /// the conn mutex was held — used by `conn()` poison recovery.
    /// Distinguishes clean-autocommit from an actual rollback, and both
    /// from `Unverified`: a `ROLLBACK` the disarmed authorizer refuses,
    /// or one that errors, or one after which the conn is still inside a
    /// tx, is **not** ignored — it returns `Unverified` so the caller
    /// never mislabels a still-open tx as `rolled_back`.
    pub(super) fn verified_rollback(state: &GuardState, conn: &Connection) -> PoisonRecovery {
        if conn.is_autocommit() {
            return PoisonRecovery::CleanAutocommit; // nothing to roll back
        }
        let rb = {
            let _ctrl = ControlPhase::enter(state);
            conn.execute_batch("ROLLBACK")
        };
        // Verify against live state, not the return value alone: a
        // denied or failed ROLLBACK — or one that left the conn inside a
        // tx — is unverified, never `RolledBack`.
        if rb.is_ok() && conn.is_autocommit() {
            PoisonRecovery::RolledBack
        } else {
            PoisonRecovery::Unverified
        }
    }

    /// Owner-maintenance write scope: takes the conn mutex, opens a held
    /// `BEGIN IMMEDIATE`, re-checks the durable latch *inside* that tx,
    /// then runs `f(&Connection)` armed `Owner`+`TxControl` — the latch
    /// check and every DDL/migration/DML commit atomically, so a second
    /// connection cannot seal between the check and the write. `f` sees
    /// the live tx's `&Connection` (a `Transaction` derefs to it) — never
    /// a business facade. Private: only the finite owner-maintenance ops
    /// below call it; the authorizer still denies the latch tables unless
    /// `Owner`. A sealed store refuses inside the tx before `f` runs.
    fn with_owner_tx<R>(&self, f: impl FnOnce(&Connection) -> Result<R>) -> Result<R> {
        let guard = self.conn();
        self.check_owner_write_fence()?;
        let state = &*self.seal_state;
        let _armed = ArmGuard::enter(state, GuardState::OWNER);
        // BEGIN IMMEDIATE in the tx-control window; the authorizer
        // permits the boundary only here.
        let tx = {
            let _ctrl = ControlPhase::enter(state);
            Transaction::new_unchecked(&guard, TransactionBehavior::Immediate)
                .map_err(|e| Error::internal(e.to_string()))?
        };
        if let Err(error) = self.check_owner_write_fence() {
            Self::rollback_tx(state, &guard, tx)?;
            return Err(error);
        }
        // Latch check INSIDE the held tx — serializes the check+write
        // against any other writer on the file.
        if let Err(e) = Self::check_closed_tx(&tx) {
            Self::rollback_tx(state, &guard, tx)?;
            return Err(e);
        }
        // Catch a panic in `f` — a `Transaction` dropped on unwind would
        // run its auto-rollback *without* TxControl armed (the authorizer
        // denies it) and leave the conn inside a tx. Catch, then the
        // verified `rollback_tx` runs under the guard's own TxControl
        // window before resuming the unwind. Mirrors `sealed_tx`.
        let outcome = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| f(&tx)));
        match outcome {
            Ok(Ok(v)) => {
                if let Err(error) = self.check_owner_write_fence() {
                    Self::rollback_tx(state, &guard, tx)?;
                    return Err(error);
                }
                let _ctrl = ControlPhase::enter(state);
                tx.commit().map_err(|e| Error::internal(e.to_string()))?;
                Ok(v)
            }
            Ok(Err(e)) => {
                Self::rollback_tx(state, &guard, tx)?;
                Err(e)
            }
            Err(payload) => {
                if let Err(rb) = Self::rollback_tx(state, &guard, tx) {
                    eprintln!("store: owner-tx panic rollback failed: {rb}");
                }
                std::panic::resume_unwind(payload);
            }
        }
    }

    fn check_owner_write_fence(&self) -> Result<()> {
        if let Some(reason) = self.write_fence.get().and_then(|fence| fence.check()) {
            return Err(Error::rejected(format!(
                "store owner write refused — the daemon's hosted lease is lost: {reason}"
            )));
        }
        Ok(())
    }

    /// Finite legacy shutdown maintenance: folding already committed WAL
    /// pages introduces no business rows and may complete after lease loss.
    /// SQLite forbids checkpointing inside a transaction. No callback gets
    /// this owner arm; latch-bearing/protected stores refuse. This is neither
    /// physical retirement nor protected closure/FINAL evidence.
    pub(super) fn owner_checkpoint(&self) -> Result<bool> {
        let conn = self.conn();
        if self.protected_open || preflight_read(&conn)? != Preflight::LatchAbsent {
            return Err(SealError::Unknown(
                "checkpoint unavailable for a protected or latch-bearing store".into(),
            )
            .into());
        }
        let _armed = ArmGuard::enter(&self.seal_state, GuardState::OWNER);
        let _ctrl = ControlPhase::enter(&self.seal_state);
        conn.query_row("PRAGMA wal_checkpoint(PASSIVE)", [], |_| Ok(()))?;
        match conn.query_row("PRAGMA wal_checkpoint(TRUNCATE)", [], |row| {
            Ok((row.get::<_, i64>(0)?, row.get::<_, i64>(1)?))
        }) {
            Ok((0, log)) => Ok(log >= 0),
            Ok(_) => Ok(false),
            Err(error) => Err(error.into()),
        }
    }

    /// Owner maintenance: record the running daemon build in the rollout
    /// guard table (DDL + upsert). Finite operation — no caller callback.
    pub(crate) fn owner_record_running_build(&self, commit: &str) -> Result<()> {
        self.with_owner_tx(|conn| {
            crate::rollout::upsert_daemon_build(conn, commit, crate::rollout::unix_now())
        })
    }

    /// Owner maintenance: enforce that this binary's commit is the one
    /// the daemon last recorded unless the caller holds the lease.
    pub(crate) fn owner_enforce_running_build(&self) -> Result<()> {
        self.with_owner_tx(crate::rollout::enforce_running_build)
    }

    /// Owner maintenance: fold a refused migration's side log into the
    /// daemon event stream (the refusal cannot be written into the db it
    /// is refusing to modify).
    pub(crate) fn owner_ingest_rollout_gate(&self, state_dir: &Path) -> Result<()> {
        self.with_owner_tx(|conn| crate::rollout::ingest_gate_log(state_dir, conn))
            .map(|_| ())
    }

    /// Test/fixture write scope: seeds schema or fixture rows on the
    /// restricted [`WriteTxn`] facade under the owner arm — fixture
    /// DDL/DML are authorized, the latch is still honored (a sealed
    /// store refuses), and the callback never reaches a `Connection`/
    /// `Statement`/tx-boundary. Test/seam only — never a production
    /// writer.
    #[cfg(any(
        test,
        feature = "test-seam",
        all(debug_assertions, feature = "test-seam")
    ))]
    #[allow(dead_code)]
    #[doc(hidden)]
    pub fn fixture_write<R>(
        &self,
        f: impl for<'t> FnOnce(&mut WriteTxn<'t>) -> Result<R>,
    ) -> Result<R>
    where
        R: 'static,
    {
        if self.protected_open {
            return Err(Error::rejected(
                "fixture writes cannot mutate a protected Store",
            ));
        }
        // Owner arm so fixture DDL (CREATE/ALTER) is authorized; the
        // restricted WriteTxn facade still forbids a tx boundary. This
        // test-only owner scope may seed latch/witness rows; it is never
        // production owner authority and cannot write after closure.
        self.sealed_tx(GuardState::OWNER, false, f)
    }

    /// The conn-`lock()` poison recovery: write the `store_poisoned`
    /// forensic row in ONE held `BEGIN IMMEDIATE` whose critical section
    /// covers the closure-latch re-check and the insert — never a
    /// process-local preflight read then an unrestricted owner write.
    /// Only an explicit safe unsealed outcome (`LatchAbsent`/`LatchOpen`)
    /// may write; a `Sealed`, `Malformed` or unreadable latch records
    /// nothing (a sealed or Protected-unknown store never produces a
    /// false `rolled_back`/`store_poisoned` row). `conn` is the held
    /// guard — this never re-locks `self.conn()`. `pub(super)` — the
    /// private `GuardState`/`&Connection` it takes is never a pub(crate)
    /// authority escape.
    pub(super) fn forensic_poison_event(
        state: &GuardState,
        conn: &Connection,
        rolled_back: bool,
        state_label: &'static str,
    ) -> bool {
        let _armed = ArmGuard::enter(state, GuardState::OWNER);
        let tx = {
            let _ctrl = ControlPhase::enter(state);
            match Transaction::new_unchecked(conn, TransactionBehavior::Immediate) {
                Ok(t) => t,
                Err(e) => {
                    eprintln!("store: forensic tx begin failed: {e}");
                    return !matches!(
                        Self::verified_rollback(state, conn),
                        PoisonRecovery::Unverified
                    );
                }
            }
        };
        // Latch check INSIDE the held tx — serializes with the DML.
        let safe = matches!(
            preflight_read(&tx),
            Ok(Preflight::LatchAbsent) | Ok(Preflight::LatchOpen)
        ) && state.owner.lock().is_ok_and(|owner| {
            owner.as_ref().is_none_or(|current| {
                current
                    .recheck()
                    .and_then(|()| current.check_identity(&tx))
                    .is_ok()
            })
        });
        if !safe {
            // Transaction::drop ignores a denied rollback in Callback.
            // Refusal must explicitly relinquish the writer under the
            // owner's transaction-control window, just like other errors.
            if let Err(e) = Self::rollback_tx(state, conn, tx) {
                eprintln!("store: forensic refusal rollback failed: {e}");
            }
        } else {
            let out = Store::event(
                &tx,
                Store::DAEMON_STREAM,
                "store_poisoned",
                serde_json::json!({"rolled_back": rolled_back, "state": state_label}),
            );
            match out {
                Ok(()) => {
                    let _ctrl = ControlPhase::enter(state);
                    if let Err(e) = tx.commit() {
                        eprintln!("store: forensic commit failed: {e}");
                    }
                }
                Err(e) => {
                    eprintln!("store: could not record store_poisoned: {e}");
                    if let Err(e) = Self::rollback_tx(state, conn, tx) {
                        eprintln!("store: forensic event rollback failed: {e}");
                    }
                }
            }
        }
        // Commit/rollback errors can leave a transaction outstanding.
        // Reuse is permitted only after the actual connection is clean.
        !matches!(
            Self::verified_rollback(state, conn),
            PoisonRecovery::Unverified
        )
    }

    /// `propose_close` — flip the durable latch (owner lane), authorized
    /// by an [`OwnerMaintenancePermit`]. The permit is consumed one-use
    /// and its `challenge`/`attempt`/`epoch` are bound into the latch row
    /// so a later `witness_commit` must present the *same* permit binding.
    /// A caller cannot mint the owner arm or a permit from selectors. Real
    /// permits retain the private authenticated owner channel.
    #[allow(dead_code)]
    pub(super) fn propose_close(
        &self,
        permit: &OwnerMaintenancePermit,
        reason: &str,
    ) -> Result<()> {
        // A Close permit only — a Witness permit cannot propose the latch.
        permit.take(OwnerOp::Close)?;
        // The permit must be bound to THIS store's recorded local
        // identity — a permit minted for another database refuses.
        if permit.database_id() != self.db_identity {
            return Err(Error::rejected(
                "owner-maintenance permit is bound to a different database",
            ));
        }
        // Reject an epoch that cannot fit the latch's INTEGER column —
        // `as i64` would silently wrap a u64 > i64::MAX into a negative.
        let epoch = i64::try_from(permit.epoch)
            .map_err(|_| Error::rejected("owner-maintenance permit epoch overflows the latch"))?;
        // Closure authority is independent of the producer's hosted lease:
        // losing that lease must not prevent an externally authorized owner
        // from closing the producer. A Fence never grants this permit.
        // The external grant is already consumed; ACK loss never permits replay.
        self.sealed_tx(GuardState::OWNER, false, |wtx| {
            // Re-check the deadline + one-use inside the held tx — the
            // DML below must not outlive the permit's authority window.
            if permit.deadline_unix <= super::now() as i64 {
                return Err(Error::rejected(
                    "owner-maintenance permit is past its deadline",
                ));
            }
            permit.recheck(wtx.tx)?;
            wtx.execute_batch(SEAL_SCHEMA)?;
            if permit.grant.is_some() {
                let (closed, epoch, done): (i64, i64, i64) = wtx.query_row(
                    "SELECT closed,epoch,witness_done FROM closure_state WHERE id=1", [],
                    |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
                )?;
                if closed != 0 || epoch != permit.epoch as i64 || done != 0 {
                    return Err(Error::rejected("close permit does not match the current open epoch"));
                }
            }
            // The latch binds challenge + attempt + the exact artifact +
            // epoch — a later witness must present the same binding.
            wtx.execute(
                "INSERT INTO closure_state(id,closed,reason,challenge,attempt,artifact,epoch,witness_done,closed_at)
                 VALUES(1,1,?,?,?,?,?,0,?)
                 ON CONFLICT(id) DO UPDATE SET closed=1,reason=excluded.reason,
                   challenge=excluded.challenge,attempt=excluded.attempt,artifact=excluded.artifact,
                   epoch=excluded.epoch,closed_at=excluded.closed_at
                   WHERE closure_state.closed=0 AND closure_state.witness_done=0",
                rusqlite::params![
                    reason,
                    permit.challenge.as_slice(),
                    permit.attempt.as_str(),
                    permit.artifact.as_str(),
                    epoch,
                    super::now()
                ],
            )?;
            permit.recheck(wtx.tx)?;
            Ok(())
        })
    }

    /// `witness_commit` — the single owner-maintenance write allowed on a
    /// sealed store: one `owner_witness` row + `witness_done=1` in one tx,
    /// authorized by an [`OwnerMaintenancePermit`]. The permit is consumed
    /// one-use and *every* binding — database identity, challenge, close
    /// attempt, artifact identity, epoch and deadline — must equal the
    /// durable latch sealed by `propose_close`; a mismatch refuses before
    /// a single row writes. Authentic permits bind the external incarnation;
    /// only cfg(test) fixtures can use a synthetic permit.
    #[allow(dead_code)]
    pub(super) fn witness_commit(&self, permit: &OwnerMaintenancePermit) -> Result<u64> {
        // A Witness permit only — a Close permit cannot commit a witness.
        permit.take(OwnerOp::Witness)?;
        // The permit must be bound to THIS store's recorded local
        // identity.
        if permit.database_id() != self.db_identity {
            return Err(Error::rejected(
                "owner-maintenance permit is bound to a different database",
            ));
        }
        let epoch = i64::try_from(permit.epoch)
            .map_err(|_| Error::rejected("owner-maintenance permit epoch overflows the latch"))?;
        // The witness is the owner barrier that commits *after* the latch
        // is sealed — it runs `on_sealed` and verifies the latch in `f`.
        // As with close, independent owner authority may complete after a
        // producer lease loss; it cannot authorize further business writes.
        self.sealed_tx(GuardState::OWNER, true, |wtx| {
            // Deadline re-check inside the held tx before any DML.
            if permit.deadline_unix <= super::now() as i64 {
                return Err(Error::rejected(
                    "owner-maintenance permit is past its deadline",
                ));
            }
            permit.recheck(wtx.tx)?;
            let (closed, wdone, schallenge, sattempt, sartifact, sepoch): (
                i64,
                i64,
                Vec<u8>,
                String,
                Option<String>,
                i64,
            ) = wtx
                .query_row(
                    "SELECT closed,witness_done,challenge,attempt,artifact,epoch FROM closure_state WHERE id=1",
                    [],
                    |r| {
                        Ok((
                            r.get(0)?,
                            r.get(1)?,
                            r.get(2)?,
                            r.get(3)?,
                            r.get(4)?,
                            r.get(5)?,
                        ))
                    },
                )
                .map_err(|_| Error::rejected("no sealed latch for the witness"))?;
            if closed != 1 {
                return Err(Error::rejected("store is not sealed"));
            }
            if wdone != 0 {
                return Err(Error::rejected("owner witness already committed"));
            }
            // Every permit binding must equal the sealed latch —
            // challenge, close attempt, the exact artifact AND the epoch.
            // A witness for a different binding than the one that sealed
            // refuses.
            if schallenge != permit.challenge
                || sattempt != permit.attempt
                || sartifact.as_deref() != Some(permit.artifact.as_str())
                || sepoch != epoch
            {
                return Err(Error::rejected(
                    "witness permit does not match the sealed latch",
                ));
            }
            let schemas: Vec<i64> = wtx.query_vec("SELECT version FROM schema_version", [], |r| r.get(0))?;
            let [db_schema] = schemas.as_slice() else {
                return Err(Error::rejected("owner witness requires one actual schema version"));
            };
            if !(1..=PROTECTED_SCHEMA_MAX).contains(db_schema) {
                return Err(Error::rejected("owner witness database schema is unsupported"));
            }
            if *db_schema >= 45 {
                let media_tables: i64 = wtx.query_row(
                    "SELECT COUNT(*) FROM sqlite_master WHERE type='table' AND name IN ('app_media_assets','app_media_publish_requests','app_media_asset_origins')",
                    [],
                    |r| r.get(0),
                )?;
                if media_tables != 3 {
                    return Err(Error::rejected("owner witness database schema is unsupported"));
                }
            }
            if *db_schema >= 48 {
                let bootstrap_columns: i64 = wtx.query_row(
                    "SELECT COUNT(*) FROM pragma_table_info('assistants') WHERE name IN ('bootstrap_state','bootstrap_template_version','bootstrap_revision')",
                    [],
                    |r| r.get(0),
                )?;
                if bootstrap_columns != 3 {
                    return Err(Error::rejected("owner witness database schema is unsupported"));
                }
            }
            if *db_schema >= 50 {
                let lineage_tables: i64 = wtx.query_row(
                    "SELECT COUNT(*) FROM sqlite_master WHERE type='table' AND name='app_media_lineage'",
                    [], |row| row.get(0),
                )?;
                if lineage_tables != 1 {
                    return Err(Error::rejected("owner witness database schema is unsupported"));
                }
            }
            if *db_schema >= 51 {
                let fetch_tables: i64 = wtx.query_row(
                    "SELECT COUNT(*) FROM sqlite_master WHERE type='table' AND name='app_run_artifact_fetches'",
                    [],
                    |row| row.get(0),
                )?;
                if fetch_tables != 1 {
                    return Err(Error::rejected("owner witness database schema is unsupported"));
                }
            }
            if *db_schema >= 52 {
                let settings_tables: i64 = wtx.query_row(
                    "SELECT COUNT(*) FROM sqlite_master WHERE type='table' AND name='settings_authority'",
                    [],
                    |row| row.get(0),
                )?;
                if settings_tables != 1 {
                    return Err(Error::rejected("owner witness database schema is unsupported"));
                }
            }
            if *db_schema >= 57 {
                // The v57 migration creates exactly these four cloud-agent
                // tables: a hand-made 57 database without them is not the
                // schema this witness accepts.
                let cloud_tables: i64 = wtx.query_row(
                    "SELECT COUNT(*) FROM sqlite_master WHERE type='table' AND name IN ('cloud_agents','cloud_agent_sources','cloud_agent_sessions','cloud_agent_operations')",
                    [],
                    |row| row.get(0),
                )?;
                if cloud_tables != 4 {
                    return Err(Error::rejected("owner witness database schema is unsupported"));
                }
                // The v57 operation receipt carries both admission witnesses:
                // the consent lineage it was admitted under and the durable
                // submission claim. A v57 database without them is not the
                // schema this witness accepts.
                let cloud_columns: i64 = wtx.query_row(
                    "SELECT COUNT(*) FROM pragma_table_info('cloud_agent_operations') WHERE name IN ('grant_admitted_at','claimed_at')",
                    [],
                    |row| row.get(0),
                )?;
                if cloud_columns != 2 {
                    return Err(Error::rejected("owner witness database schema is unsupported"));
                }
            }
            if *db_schema >= 58 {
                // v58 is the automatic-update preference only. A database
                // stamped 58 without that table and its two columns is not
                // the schema this witness accepts.
                let preference_tables: i64 = wtx.query_row(
                    "SELECT COUNT(*) FROM sqlite_master WHERE type='table' AND name='app_update_preferences'",
                    [],
                    |row| row.get(0),
                )?;
                if preference_tables != 1 {
                    return Err(Error::rejected("owner witness database schema is unsupported"));
                }
                let preference_columns: i64 = wtx.query_row(
                    "SELECT COUNT(*) FROM pragma_table_info('app_update_preferences') WHERE name IN ('install_id','automatic')",
                    [],
                    |row| row.get(0),
                )?;
                if preference_columns != 2 {
                    return Err(Error::rejected("owner witness database schema is unsupported"));
                }
            }
            if *db_schema >= 59 {
                // v59 is the operator disposition and the one selected
                // ticket. A hand-made 59 database without both tables is
                // not the schema this witness accepts.
                let decision_tables: i64 = wtx.query_row(
                    "SELECT COUNT(*) FROM sqlite_master WHERE type='table' AND name IN ('app_run_dispositions','app_run_tickets')",
                    [],
                    |row| row.get(0),
                )?;
                if decision_tables != 2 {
                    return Err(Error::rejected("owner witness database schema is unsupported"));
                }
            }
            if *db_schema >= 63 {
                // v63 adds only the endpoint registry. A hand-made 63
                // database without it is not the schema this witness accepts.
                let endpoint_tables: i64 = wtx.query_row(
                    "SELECT COUNT(*) FROM sqlite_master WHERE type='table' AND name='agent_endpoints'",
                    [],
                    |row| row.get(0),
                )?;
                if endpoint_tables != 1 {
                    return Err(Error::rejected("owner witness database schema is unsupported"));
                }
            }
            wtx.execute(
                "INSERT INTO owner_witness(challenge,attempt,artifact_identity,epoch,db_schema,committed_at)
                 VALUES(?,?,?,?,?,?)",
                rusqlite::params![
                    permit.challenge.as_slice(),
                    permit.attempt.as_str(),
                    permit.artifact.as_str(),
                    epoch,
                    db_schema,
                    super::now()
                ],
            )?;
            let seq = wtx.query_row("SELECT last_insert_rowid()", [], |r| r.get::<_, i64>(0))?;
            if permit.grant.is_some() && !(1..=owner::MAX_OWNER_INTEGER).contains(&seq) {
                return Err(Error::rejected("owner witness sequence cannot cross the external exact-integer boundary"));
            }
            wtx.execute("UPDATE closure_state SET witness_done=1 WHERE id=1", [])?;
            if permit.grant.is_some() && wtx.execute(
                "INSERT INTO store_witness_capture(witness_seq,business_highwater,captured_at)
                 SELECT ?1,sequence,?2 FROM store_business_highwater WHERE id=1
                   AND sequence>=0 AND sequence<=9007199254740991",
                rusqlite::params![seq, super::now()],
            )? != 1 {
                return Err(Error::rejected("witness has no exact business highwater"));
            }
            permit.recheck(wtx.tx)?;
            Ok(seq as u64)
        })
    }
}

/// The shared read+DML surface a `Store` helper may use — implemented by
/// the read/owner `Connection` (and `Transaction`, which `Deref`s to it)
/// and by the business [`WriteTxn`] facade, so a `*.._in(conn, …)` helper
/// runs on a read guard, inside an open `Transaction`, or inside a sealed
/// business callback through one signature. Crucially it exposes **no
/// tx-boundary and no `&Connection` accessor** — the business facade
/// cannot reach a `Connection`/`Transaction`/`commit`/`rollback`, only
/// the read/DML verbs below. The authorizer still denies a boundary or
/// DDL the SQL text sneaks in at `phase=Callback`.
/// The restricted connection surface every read-guard and write-facade
/// shares: the `Connection`/`Transaction` DML+query verbs under their
/// rusqlite names, plus collecting helpers (`query_vec`)
/// that keep the `Statement` borrow local so no `Statement` escapes a
/// callback. Methods are generic over `rusqlite::Params`, so `params!`,
/// `[]`, `[x]` and `params_from_iter` all work unchanged — the trait is
/// used as `&impl StoreConn`, never `&dyn`.
///
/// `WriteTxn` additionally provides `execute`/`execute_batch`/`query_row`
/// inherent wrappers that flatten errors for prose callers; `StoreConn`
/// is how a business `*_in` helper written once runs on a read guard, a
/// live `Transaction`, and the sealed write facade alike.
#[doc(hidden)]
pub trait StoreConn {
    fn execute(&self, sql: &str, params: impl rusqlite::Params) -> rusqlite::Result<usize>;
    fn execute_batch(&self, sql: &str) -> rusqlite::Result<()>;
    fn query_row<T>(
        &self,
        sql: &str,
        params: impl rusqlite::Params,
        f: impl FnMut(&rusqlite::Row<'_>) -> rusqlite::Result<T>,
    ) -> rusqlite::Result<T>;
    /// `query_row` + `optional()` folded in — `Ok(None)` on no rows.
    fn query_opt<T>(
        &self,
        sql: &str,
        params: impl rusqlite::Params,
        f: impl FnMut(&rusqlite::Row<'_>) -> rusqlite::Result<T>,
    ) -> rusqlite::Result<Option<T>>;
    /// `query_map` collected to a `Vec` — the `Statement` borrow stays
    /// inside the impl so none escapes a callback.
    fn query_vec<T>(
        &self,
        sql: &str,
        params: impl rusqlite::Params,
        f: impl FnMut(&rusqlite::Row<'_>) -> rusqlite::Result<T>,
    ) -> rusqlite::Result<Vec<T>>;
    fn last_insert_rowid(&self) -> i64;
    fn changes(&self) -> u64;
}

/// Implement `StoreConn` for a type that derefs to a `&Connection`
/// (`Connection`, `MutexGuard`, owner fixtures) — or a `&Transaction`
/// (`Transaction`, `WriteTxn` via its `tx`). `|$g| expr` yields the
/// `&Connection`/`&Transaction` to call the matching inherent verb on.
macro_rules! storeconn_impl {
    ($t:ty, |$g:ident| -> $ret:ty { $get:expr }) => {
        impl StoreConn for $t {
            fn execute(&self, sql: &str, params: impl rusqlite::Params) -> rusqlite::Result<usize> {
                let $g = self;
                ($get).execute(sql, params)
            }
            fn execute_batch(&self, sql: &str) -> rusqlite::Result<()> {
                let $g = self;
                ($get).execute_batch(sql)
            }
            fn query_row<T>(
                &self,
                sql: &str,
                params: impl rusqlite::Params,
                f: impl FnMut(&rusqlite::Row<'_>) -> rusqlite::Result<T>,
            ) -> rusqlite::Result<T> {
                let $g = self;
                ($get).query_row(sql, params, f)
            }
            fn query_opt<T>(
                &self,
                sql: &str,
                params: impl rusqlite::Params,
                f: impl FnMut(&rusqlite::Row<'_>) -> rusqlite::Result<T>,
            ) -> rusqlite::Result<Option<T>> {
                let $g = self;
                ($get).query_row(sql, params, f).optional()
            }
            fn query_vec<T>(
                &self,
                sql: &str,
                params: impl rusqlite::Params,
                f: impl FnMut(&rusqlite::Row<'_>) -> rusqlite::Result<T>,
            ) -> rusqlite::Result<Vec<T>> {
                let $g = self;
                ($get).prepare(sql)?.query_map(params, f)?.collect()
            }
            fn last_insert_rowid(&self) -> i64 {
                let $g = self;
                ($get).last_insert_rowid()
            }
            fn changes(&self) -> u64 {
                let $g = self;
                ($get).changes()
            }
        }
    };
}

// Every impl resolves the getter to a `&Connection` and calls
// `Connection`'s inherent verbs — never the trait's same-named methods,
// which would recurse. `Transaction`/`WriteTxn` deref to `Connection`.
storeconn_impl!(Connection, |g| -> &Connection { g });
storeconn_impl!(Transaction<'_>, |g| -> &Connection { &**g });
storeconn_impl!(std::sync::MutexGuard<'_, Connection>, |g| -> &Connection {
    &**g
});
storeconn_impl!(WriteTxn<'_>, |g| -> &Connection { &**g.tx });

// Concrete `&`/`&mut`/guard/WriteTxn reference impls — each resolves to
// a `&Connection` so `Connection`'s inherent verbs run once (no trait
// recursion, no inherent-return-type mismatch). `conn`/`tx`/`&conn`/`&tx`
// at a `*_in(&impl StoreConn)` call site match one of these shapes.
storeconn_impl!(&Connection, |g| -> &Connection { *g });
storeconn_impl!(&mut Connection, |g| -> &Connection { &**g });
storeconn_impl!(&&Connection, |g| -> &Connection { **g });
storeconn_impl!(&&mut Connection, |g| -> &Connection { &***g });
storeconn_impl!(&std::sync::MutexGuard<'_, Connection>, |g| -> &Connection {
    &***g
});
storeconn_impl!(
    &mut std::sync::MutexGuard<'_, Connection>,
    |g| -> &Connection { &***g }
);
storeconn_impl!(
    &&std::sync::MutexGuard<'_, Connection>,
    |g| -> &Connection { &****g }
);
storeconn_impl!(
    &&mut std::sync::MutexGuard<'_, Connection>,
    |g| -> &Connection { &****g }
);
storeconn_impl!(&Transaction<'_>, |g| -> &Connection { &***g });
storeconn_impl!(&mut Transaction<'_>, |g| -> &Connection { &***g });
storeconn_impl!(&&Transaction<'_>, |g| -> &Connection { &****g });
storeconn_impl!(&&mut Transaction<'_>, |g| -> &Connection { &****g });
storeconn_impl!(&WriteTxn<'_>, |g| -> &Connection { &**g.tx });
storeconn_impl!(&mut WriteTxn<'_>, |g| -> &Connection { &**g.tx });
storeconn_impl!(&&WriteTxn<'_>, |g| -> &Connection { &**g.tx });
storeconn_impl!(&&mut WriteTxn<'_>, |g| -> &Connection { &**g.tx });

/// The restricted write facade handed to a business callback. Wraps the
/// live `Transaction`; exposes only DML/read
/// — never `commit`/`rollback`/tx-boundary, and never a `Connection` or
/// `Transaction` borrow that outlives the closure. `rusqlite`-typed
/// methods preserve the raw error so callers classify a BUSY/constraint
/// at the source; the crate-`Error` variants flatten for prose callers.
pub struct WriteTxn<'t> {
    tx: &'t Transaction<'t>,
}

impl<'t> WriteTxn<'t> {
    /// Raw-error `execute` — preserves `rusqlite::Error` (BUSY/constraint
    /// classification survives; the crate `Error` would flatten it).
    pub(crate) fn execute_raw(
        &self,
        sql: &str,
        params: impl rusqlite::Params,
    ) -> rusqlite::Result<usize> {
        self.tx.execute(sql, params)
    }
    /// `execute` — `pub` so external `tests/` hooks can drive DML on the
    /// restricted facade; the facade itself still forbids tx-boundary/
    /// `commit`/`rollback`/`Connection` escape at `phase=Callback`.
    pub fn execute(&self, sql: &str, params: impl rusqlite::Params) -> Result<usize> {
        self.execute_raw(sql, params).map_err(Into::into)
    }
    /// DML batch on the live tx — `pub` for test hooks; the authorizer
    /// still denies any tx-boundary/DDL the batch tries to sneak in (a
    /// `COMMIT`/`BEGIN` inside `sql` is denied at `phase=Callback`).
    pub fn execute_batch(&self, sql: &str) -> Result<()> {
        self.tx.execute_batch(sql).map_err(Into::into)
    }
    /// `query_row` — `pub` for test hooks that probe the tx.
    pub fn query_row<T>(
        &self,
        sql: &str,
        params: impl rusqlite::Params,
        f: impl FnMut(&rusqlite::Row<'_>) -> rusqlite::Result<T>,
    ) -> Result<T> {
        self.query_row_raw(sql, params, f).map_err(Into::into)
    }
    /// Raw-error `query_row` — keeps `QueryReturnedNoRows`/BUSY intact.
    pub(crate) fn query_row_raw<T>(
        &self,
        sql: &str,
        params: impl rusqlite::Params,
        f: impl FnMut(&rusqlite::Row<'_>) -> rusqlite::Result<T>,
    ) -> rusqlite::Result<T> {
        self.tx.query_row(sql, params, f)
    }
    /// `query_map` returning the collected Vec — `pub` for test hooks;
    /// the `Statement` borrow stays inside the impl so none escapes.
    /// Flattened to the crate `Result` like the other facade verbs.
    pub fn query_map<T>(
        &self,
        sql: &str,
        params: impl rusqlite::Params,
        f: impl FnMut(&rusqlite::Row<'_>) -> rusqlite::Result<T>,
    ) -> Result<Vec<T>> {
        let mut stmt = self.tx.prepare(sql).map_err(Error::from)?;
        let rows = stmt.query_map(params, f).map_err(Error::from)?;
        rows.collect::<rusqlite::Result<Vec<T>>>()
            .map_err(Error::from)
    }
}

#[cfg(test)]
mod tests;
