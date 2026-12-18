//! CAD-1163: generic portable coordination package (export and inactive restore).
//!
//! Export takes a private online snapshot of the store, projects it to the
//! coordination profile on that private copy only, runs the existing backup
//! scrub/scan/integrity checks on it, copies a pinned clean tracker commit,
//! and publishes the staged package with a no-replace rename only after
//! every member and the manifest are written. The source store and tracker
//! are only read and never written.
//!
//! Restore verifies every manifest member before writing, stages the core
//! store and tracker privately, and commits inactive: no actor is enabled,
//! no session or dispatch starts, and no default changes. Replacement and
//! activation remain refused until native operator admission is wired.
//!
//! CAD-2215: a coordination package never carries private or private-capable
//! state. Member-private job ownership, queued member requests, member
//! assistants and subscriptions, app contexts, app team defaults,
//! per-installation app record files, app conversations, app member grants
//! (revoked tombstones included), chat attachments, issue artifacts,
//! human-room transcripts and membership, cloud-agent state, the private
//! delivery and publication ledger, publication comments and a private
//! project policy are all outside the profile, so rather than dropping them
//! the export classifies the source first: any such record — or one it cannot
//! read — refuses with no package written, and the source keeps its data and
//! receipts. Only a workspace proven to hold none of them exports.
//! The store snapshot, the pinned tracker tree and the private ledger are
//! separate sources, not one atomic snapshot, so the source is classified
//! again after the package is built: private work observed during packaging
//! refuses publication instead of being published outside the classification
//! that admitted it.
//! Inspection and restore apply the same rule to a package: the PM root is
//! derived from the verified member inventory (never only from the manifest
//! field), a project-shaped record that root cannot authorize refuses, and a
//! staged store carrying an app conversation, a human-room topic or a
//! cloud-agent marker, or a tracker carrying a publication comment or a
//! private project policy, is refused rather than imported without the
//! provenance it would lose. Every tracker member is read once and that same
//! buffer is hashed and classified for the package, on inspection and on the
//! staged restore before publication.

#![deny(clippy::undocumented_unsafe_blocks)]
#![cfg_attr(not(test), deny(clippy::wildcard_imports, clippy::unwrap_used))]

#[cfg(target_os = "linux")]
use std::ffi::CString;
use std::fs::{self, OpenOptions};
use std::io::{Read, Write};
#[cfg(target_os = "linux")]
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt, PermissionsExt};
use std::path::{Component, Path, PathBuf};

use rusqlite::Connection;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};

use super::{artifact_snapshot, inspect, quote_ident, require_ok, scan_db, scrub, ArtifactDir};
use crate::error::{Error, Result};
use crate::rollout::db_file;
use crate::secret::Allowlist;

mod capture;
mod catalog;
mod classify;
mod restore;
mod tracker;
mod verify;

pub(super) use catalog::{check_catalog, omitted_names, DISABLED, DISABLED_TEXT, NULLED};
use catalog::{read_source_uuid, COORDINATION, PRIVATE_DELETE_GUARDS};
use classify::{classify_private_work, package_tracker_members};
use restore::table_present;
pub use restore::{
    activate, activate_preflight, refuse_if_inactive, restore_activate_disabled, restore_inactive,
};
pub(crate) use restore::{stage_inactive_members, verify_package_for_replace};
pub use tracker::admit_tracker;
use tracker::{
    admit_tracker_metadata, check_tracker_content, check_tracker_path, copy_tracker, git_bytes,
    git_plain, pm_root_of, Admission,
};
#[cfg(test)]
use verify::admit_transfer_manifest;
pub(super) use verify::inspect_package;
pub(crate) use verify::package_manifest_digest;
pub use verify::{
    inspect_portable, transfer_inventory_bytes, verify_transfer_package, VerifiedPackage,
    TRANSFER_INVENTORY_MAX_BYTES, TRANSFER_MANIFEST_MAX, TRANSFER_MEMBERS_MAX,
    TRANSFER_MEMBER_MAX_BYTES, TRANSFER_MEMBER_PATH_MAX_UNITS,
};

pub const PORTABLE_FORMAT: &str = "cadence.portable/1";
pub const INACTIVE_MARKER: &str = "portable-restore.json";
pub(super) const PKG_DB: &str = "cadence.sqlite3";
pub(super) const PKG_MANIFEST: &str = "manifest.json";
pub(super) const PKG_TRACKER: &str = "tracker";
/// Where the restored tracker lives inside a destination state dir.
pub(super) const TRACKER_DIR: &str = "portable-tracker";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Scope {
    /// Coordinator data and the pinned tracker. Not a full workspace.
    Coordination,
}

#[derive(Clone, Debug)]
pub struct PortableExportOptions {
    pub scope: Scope,
    /// The ordinary Git tracker checkout to pin into the package.
    pub tracker: PathBuf,
    /// Redact credential-shaped spans in private-copy message bodies.
    pub redact_history_secrets: bool,
    /// The operator's explicit claim that no unidentified chat-attachment
    /// custody root holds private bytes for this source. Proving that from the
    /// store cannot be done by this process — the daemon resolves the root
    /// from its in-process provider environment and persists no binding — so
    /// an otherwise-clean source refuses unless the operator states the fact.
    /// A source that does hold a classifiable private record refuses anyway.
    pub attest_chat_custody_absent: bool,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
pub struct Member {
    pub path: String,
    pub bytes: u64,
    pub sha256: String,
}

#[derive(Serialize, Deserialize, Clone, Debug)]
pub struct PortableManifest {
    pub format: String,
    pub scope: String,
    pub full_workspace: bool,
    pub created_at: String,
    /// Source workspace UUID: non-authoritative provenance, never the
    /// destination identity.
    pub source_uuid: Option<String>,
    pub cadence: String,
    pub schema_version: i64,
    pub tracker_revision: String,
    /// PM root inside the tracker: `.` for `pm.yaml` at the root, `pm` for a
    /// nested PM dir, `None` when the tracker holds no `pm.yaml`. Recorded
    /// at export; restore re-validates the staged copy with `Pm::at`.
    #[serde(default)]
    pub pm_root: Option<String>,
    pub tables: Vec<String>,
    pub omitted_tables: Vec<String>,
    /// Rows deleted from the private copy per omitted table.
    pub omitted_rows: Vec<(String, i64)>,
    pub nulled_columns: Vec<String>,
    pub disabled_columns: Vec<String>,
    pub exclusions: Vec<String>,
    /// None means strict history export; Some(0) still records explicit opt-in.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub redacted_message_bodies: Option<u64>,
    pub members: Vec<Member>,
}

/// Restore options. `destination` is the destination state dir (already a
/// PM path for the coordinator), passed explicitly; nothing is inferred.
#[derive(Default, Debug)]
pub struct PortableRestoreOptions {
    /// Replacement needs native operator admission; refused in this slice.
    pub replace: bool,
}

/// Native operator proof for activation (not wired). Defined in
/// `portable_replace`; re-exported so the activation signature stays.
pub use super::portable_replace::NativeOperatorProof;

// ---------- export ----------

/// Write a portable coordination package into the new directory `out`.
pub fn export_portable(
    state_dir: &Path,
    out: &Path,
    opts: &PortableExportOptions,
) -> Result<Value> {
    let custody_paths = super::refuse_custody_output(state_dir, out)?;
    if let Some(config) = &custody_paths {
        config.refuse_output(&opts.tracker)?;
    }
    let Scope::Coordination = opts.scope;
    let live = db_file(state_dir);
    if !live.is_file() {
        return Err(Error::rejected(format!(
            "no cadence database at {}",
            live.display()
        )));
    }
    refuse_existing(out)?;
    let allow = Allowlist::load(state_dir)?;
    let head = admit_tracker(&opts.tracker)?;
    // CAD-2215: refuse a workspace that evidences private work BEFORE any
    // snapshot copy of its store is written. `build_package` repeats this on
    // the snapshot, which is the authoritative copy it would project.
    classify_private_work(
        &live,
        state_dir,
        &opts.tracker,
        &opts.tracker,
        &head,
        opts.attest_chat_custody_absent,
    )?;
    let staging = private_staging(out)?;
    let manifest = match build_package(
        state_dir,
        &opts.tracker,
        &live,
        &staging,
        &opts.tracker,
        &head,
        &allow,
        opts,
    ) {
        Ok(manifest) => manifest,
        Err(error) => {
            let _ = fs::remove_dir_all(&staging);
            return Err(error);
        }
    };
    // CAD-2215: the store snapshot, the pinned tracker tree and the private
    // delivery ledger are three sources, not one atomic snapshot. The
    // package's own bytes were classified above; re-read the SOURCE now that
    // it is complete, so private work that appeared while it was packaged
    // refuses publication instead of being published outside the
    // classification that admitted it. Private content that appears after
    // this check is not in the package at all.
    if let Err(error) = classify_private_work(
        &live,
        state_dir,
        &opts.tracker,
        &opts.tracker,
        &head,
        opts.attest_chat_custody_absent,
    ) {
        let _ = fs::remove_dir_all(&staging);
        return Err(error);
    }
    if let Err(error) = reverify_tracker(&opts.tracker, &head) {
        let _ = fs::remove_dir_all(&staging);
        return Err(error);
    }
    publish(&staging, out, &manifest)
}

/// CAD-2215: re-prove, after the package is built, that the source tracker
/// is still the clean revision the package pinned. The package carries only
/// `head`'s tree, so a change here cannot make it unsafe — it makes the
/// receipt name a revision the source has moved past, which is refused
/// rather than published. The snapshot export instead re-stamps the whole
/// source through `TrackerCapture::verify_unchanged`.
fn reverify_tracker(tracker: &Path, head: &str) -> Result<()> {
    let now = git_plain(tracker, &["rev-parse", "--verify", "HEAD"])?;
    if now != head {
        return Err(Error::rejected(
            "portable export refused: the source tracker moved while the package was being \
             built; no package was written and the source is unchanged",
        ));
    }
    let status = git_plain(
        tracker,
        &["status", "--porcelain=v1", "--untracked-files=all"],
    )?;
    if !status.trim().is_empty() {
        return Err(Error::rejected(
            "portable export refused: the source tracker changed while the package was being \
             built; no package was written and the source is unchanged",
        ));
    }
    Ok(())
}

/// `export_portable` with an explicit app selection. No app schema is
/// supported by the coordination format yet, so any selected app refuses
/// before the store, tracker or output path is touched. Names are opaque
/// diagnostics, quoted and never interpreted as paths. An empty selection is
/// the coordination-only export.
pub fn export_portable_selected(
    state_dir: &Path,
    out: &Path,
    opts: &PortableExportOptions,
    apps: &[String],
) -> Result<Value> {
    if let Some(app) = apps.first() {
        return Err(Error::rejected(format!(
            "app {app:?} has no supported portable schema; the coordination format exports no app data, so nothing was written"
        )));
    }
    export_portable(state_dir, out, opts)
}

/// Capture a dirty working tree privately, then use the same native package
/// builder. Publication follows independent package validation and a final
/// source check; the source database and tracker are not one atomic snapshot.
pub fn export_portable_snapshot_selected(
    state_dir: &Path,
    out: &Path,
    opts: &PortableExportOptions,
    apps: &[String],
) -> Result<Value> {
    if !apps.is_empty() {
        return export_portable_selected(state_dir, out, opts, apps);
    }
    let custody_paths = super::refuse_custody_output(state_dir, out)?;
    if let Some(config) = &custody_paths {
        config.refuse_output(&opts.tracker)?;
    }
    refuse_existing(out)?;
    refuse_output_in_tracker(out, &opts.tracker)?;
    let live = db_file(state_dir);
    if !live.is_file() {
        return Err(Error::rejected(
            "portable export source database is missing",
        ));
    }
    let allow = Allowlist::load(state_dir)?;
    let captured = capture::TrackerCapture::new(&opts.tracker)?;
    let head = admit_tracker(captured.path())?;
    // CAD-2215: refuse before the store snapshot is written, classifying the
    // live store and the same captured tracker `build_package` would copy.
    classify_private_work(
        &live,
        state_dir,
        &opts.tracker,
        captured.path(),
        &head,
        opts.attest_chat_custody_absent,
    )?;
    let staging = private_staging(out)?;
    let result = (|| {
        let manifest = build_package(
            state_dir,
            &opts.tracker,
            &live,
            &staging,
            captured.path(),
            &head,
            &allow,
            opts,
        )?;
        let mut report = inspect_portable(&staging)?;
        captured.verify_package(&staging, &manifest.members)?;
        captured.verify_unchanged()?;
        report["source_capture"] = captured.evidence();
        report["exporter_revision"] = json!(crate::build_info::BUILD_COMMIT);
        report["source_fidelity"] = json!("captured_tracker_matches_package_and_rechecked");
        report["atomic_database_and_tracker"] = json!(false);
        report["bundle"] = json!(out);
        // CAD-2215: same three-source window as the ordinary export. The
        // package bytes were classified in `build_package`; re-read the LIVE
        // store and private ledger now that the package is complete, so
        // private work that appeared while packaging refuses publication.
        // `verify_unchanged` above separately re-proves the source tracker
        // still matches the private capture.
        classify_private_work(
            &live,
            state_dir,
            &opts.tracker,
            captured.path(),
            &head,
            opts.attest_chat_custody_absent,
        )?;
        rename_noreplace(&staging, out)?;
        Ok(report)
    })();
    if result.is_err() {
        let _ = fs::remove_dir_all(&staging);
    }
    result
}

fn refuse_output_in_tracker(out: &Path, tracker: &Path) -> Result<()> {
    let absolute = std::env::current_dir()?.join(out);
    let mut ancestor = absolute.as_path();
    let mut suffix = Vec::new();
    while ancestor.symlink_metadata().is_err() {
        suffix.push(
            ancestor
                .file_name()
                .ok_or_else(|| Error::rejected("output path has no resolvable parent"))?,
        );
        ancestor = ancestor
            .parent()
            .ok_or_else(|| Error::rejected("output path has no resolvable parent"))?;
    }
    let mut resolved = ancestor.canonicalize()?;
    for part in suffix.into_iter().rev() {
        resolved.push(part);
    }
    if resolved.starts_with(tracker.canonicalize()?) {
        return Err(Error::rejected(
            "snapshot export output must be outside the source tracker",
        ));
    }
    Ok(())
}

fn refuse_existing(out: &Path) -> Result<()> {
    if out.symlink_metadata().is_ok() {
        return Err(Error::rejected(format!(
            "{} already exists; export writes a new directory",
            out.display()
        )));
    }
    Ok(())
}

fn private_staging(out: &Path) -> Result<PathBuf> {
    let parent = out
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    fs::create_dir_all(parent)?;
    let name = out
        .file_name()
        .ok_or_else(|| Error::rejected("export output needs a directory name"))?;
    let staging = parent.join(format!(
        ".{}.partial-{}",
        name.to_string_lossy(),
        std::process::id()
    ));
    if staging.symlink_metadata().is_ok() {
        return Err(Error::rejected(format!(
            "{} exists from an earlier attempt; remove it after inspection",
            staging.display()
        )));
    }
    fs::DirBuilder::new().mode(0o700).create(&staging)?;
    Ok(staging)
}

#[allow(clippy::too_many_arguments)] // the package inputs are positional by design
fn build_package(
    state_dir: &Path,
    workspace: &Path,
    live: &Path,
    staging: &Path,
    tracker: &Path,
    head: &str,
    allow: &Allowlist,
    opts: &PortableExportOptions,
) -> Result<PortableManifest> {
    let mut output = ArtifactDir::open(staging, false)?;
    let temp_name = format!(".{PKG_DB}.partial");
    let partial = output.file_path(temp_name.as_ref())?;
    // Private online snapshot; the live store is only read.
    artifact_snapshot(live, &mut output, temp_name.as_ref())?;
    let source_uuid = read_source_uuid(&partial)?;
    check_catalog(&partial)?;
    // CAD-2215: prove the source holds no private member work BEFORE the
    // projection touches this copy and before any tracker blob is copied.
    // A refusal here leaves the staging dir to the caller's cleanup, never
    // a package: the source store, tracker and state dir are only read.
    classify_private_work(
        &partial,
        state_dir,
        workspace,
        tracker,
        head,
        opts.attest_chat_custody_absent,
    )?;
    output.sqlite_sidecars(temp_name.as_ref())?;
    let omitted_rows = project(&partial)?;
    // Existing redaction on the private copy, then a read-only secret scan
    // and integrity check of the projected copy.
    output.sqlite_sidecars(temp_name.as_ref())?;
    let scrub = scrub(&partial, opts.redact_history_secrets)?;
    scan_db(&partial, allow)?;
    let (integrity, schema) = inspect(&partial)?;
    require_ok(&partial, &integrity)?;
    output.clean_sidecars(temp_name.as_ref())?;
    output.publish(temp_name.as_ref(), PKG_DB.as_ref())?;
    let db = output.file_path(PKG_DB.as_ref())?;
    let tracker_dir = staging.join(PKG_TRACKER);
    copy_tracker(tracker, &tracker_dir, head)?;
    let pm_root = pm_root_of(&tracker_dir)?;
    // CAD-2215: build every tracker member from ONE read, hashing and
    // classifying that same buffer. The bytes recorded in the manifest are
    // therefore exactly the bytes classification admitted, and a concurrent
    // swap between a classified copy and a hashed one cannot occur.
    let tracker_members = package_tracker_members(&tracker_dir, pm_root.as_deref())?;
    let mut members = vec![member_for(&db, PKG_DB)?];
    members.extend(tracker_members);
    let mut package_exclusions = exclusions();
    if opts.redact_history_secrets {
        package_exclusions.push(
            "credential-shaped spans in UTF-8 text messages.body (opt-in; includes warn-only findings)"
                .into(),
        );
    }
    if opts.attest_chat_custody_absent {
        package_exclusions.push(
            "chat attachment custody outside the store, tracker and state directory (operator \
             asserted absent for this source; this package does not carry it)"
                .into(),
        );
    }
    let manifest = PortableManifest {
        pm_root,
        format: PORTABLE_FORMAT.into(),
        scope: "coordination".into(),
        full_workspace: false,
        created_at: crate::issue::time::iso(now_secs() as i64),
        source_uuid,
        cadence: env!("CARGO_PKG_VERSION").into(),
        schema_version: schema,
        tracker_revision: head.into(),
        tables: COORDINATION.iter().map(|t| t.to_string()).collect(),
        omitted_tables: omitted_names().iter().map(|t| t.to_string()).collect(),
        omitted_rows,
        nulled_columns: NULLED.iter().map(|(t, c)| format!("{t}.{c}")).collect(),
        disabled_columns: DISABLED
            .iter()
            .map(|(t, c)| format!("{t}.{c}"))
            .chain(DISABLED_TEXT.iter().map(|(t, c, _)| format!("{t}.{c}")))
            .collect(),
        exclusions: package_exclusions,
        redacted_message_bodies: scrub.redacted_message_bodies,
        members,
    };
    let text = serde_json::to_string_pretty(&manifest)?;
    write_private(&staging.join(PKG_MANIFEST), text.as_bytes())?;
    output.commit()?;
    Ok(manifest)
}

pub(super) fn sql_string(s: &str) -> String {
    format!("'{}'", s.replace('\'', "''"))
}

/// Project the private copy to the coordination profile. Known omitted
/// tables are deleted here (the source is never touched) and their row
/// counts recorded. Returns `(table, rows_removed)`.
fn project(db: &Path) -> Result<Vec<(String, i64)>> {
    let conn = Connection::open(db)?;
    let mut omitted = Vec::new();
    let tx = conn.unchecked_transaction()?;
    // Related private rows are removed together; enforce their foreign keys at commit.
    tx.pragma_update(None, "defer_foreign_keys", true)?;
    let mut guard_sql = Vec::new();
    for name in PRIVATE_DELETE_GUARDS {
        guard_sql.push(tx.query_row(
            "SELECT sql FROM sqlite_master WHERE type='trigger' AND name=?1",
            [name],
            |r| r.get::<_, String>(0),
        )?);
        tx.execute(&format!("DROP TRIGGER {}", quote_ident(name)), [])?;
    }
    // CAD-1412: human-room transcripts reuse the coordination topic tables.
    // Classification already refuses a source that holds human rooms; this is
    // defence in depth for a copy that somehow still carries one. Scrub those
    // rows before the room metadata is dropped, so no private human post,
    // delivery or membership leaks through the coordination profile.
    if tx.query_row(
        "SELECT count(*) FROM sqlite_master WHERE type='table' AND name='human_rooms'",
        [],
        |r| r.get::<_, i64>(0),
    )? > 0
    {
        tx.execute(
            "DELETE FROM topic_deliveries WHERE post_id IN (SELECT p.id FROM topic_posts p JOIN topics t ON t.id=p.topic_id WHERE t.type='human_room')",
            [],
        )?;
        tx.execute(
            "DELETE FROM topic_posts WHERE topic_id IN (SELECT id FROM topics WHERE type='human_room')",
            [],
        )?;
        tx.execute(
            "DELETE FROM topic_subscriptions WHERE topic_id IN (SELECT id FROM topics WHERE type='human_room')",
            [],
        )?;
        tx.execute("DELETE FROM topics WHERE type='human_room'", [])?;
    }
    // CAD-1853 review: the four cloud-agent tables are outside the
    // coordination profile, so their connection, grant, session and receipt
    // authority never travels — but the cloud request and result TEXT reuses
    // the coordination tables (`messages`, `thread_entries`, `threads`,
    // `events`). Classification already refuses a source with any cloud-agent
    // marker (tables, alias provider or `source='cloud_agent'` message), so
    // the closure below is defence in depth for a copy that somehow still
    // carries one. Exporting that text against an alias whose authority rows
    // are omitted would hand whoever restores the package a cloud
    // conversation that reads as an ordinary local one. Cloud content is
    // private to the source/owner that was admitted on the live workspace,
    // so it is omitted together with the authority that admitted it. The
    // inert alias row itself stays (its `endpoint`/`params` are nulled
    // below) so an explicit `cloud-agent connect` can reuse it; until then
    // every cloud projection of that alias fails closed.
    //
    // A settled turn also routes its reply as a `worker_result` (or a
    // `worker_notice`) on the ordinary alias of whoever invoked it, and that
    // copy is what `agent_show`/`thread_read` of that alias would serve after
    // a restore. Those rows are not on the cloud alias, so they are collected
    // by their ORIGIN — `messages.origin` names the cloud message, whose id
    // is the operation id — recursively, together with the canonical rows
    // they derive from. Their thread entries, receipts (`messages.result`
    // and `error`) and events travel with the same closure; the derived row's
    // own body is never filtered by alias or source.
    let cloud = crate::cloud_agent::PROVIDER;
    let cloud_alias = "SELECT alias FROM agents WHERE provider=?1";
    let cloud_messages = format!(
        "WITH RECURSIVE cloud_message(id) AS ( \
           SELECT id FROM messages \
            WHERE alias IN ({cloud_alias}) OR source='cloud_agent' \
           UNION \
           SELECT m.id FROM messages m JOIN cloud_message c ON m.origin=c.id \
         )"
    );
    tx.execute(
        &format!(
            "{cloud_messages} DELETE FROM thread_entries WHERE \
               message_id IN (SELECT id FROM cloud_message) \
               OR json_extract(payload,'$.message') IN (SELECT id FROM cloud_message) \
               OR thread_id IN (SELECT id FROM threads WHERE alias IN ({cloud_alias}))"
        ),
        [cloud],
    )?;
    // The closure is by REFERENCE as well as by row. A completed delivery
    // duplicates its result into the alias' own `turn_finished` event
    // (`payload.message` = the delivered message id, `payload.result` = the
    // result text), so an event on an ordinary alias can carry a cloud reply
    // that the message row no longer does. Every event naming a closed-over
    // message — the routed copy, its delivery, or the cloud request itself —
    // travels with it, whichever alias holds the event. Runs BEFORE the
    // message delete: the closure is derived from `messages`.
    tx.execute(
        &format!(
            "{cloud_messages} DELETE FROM events WHERE \
               json_extract(payload,'$.message') IN (SELECT id FROM cloud_message) \
               OR json_extract(payload,'$.delivery') IN (SELECT id FROM cloud_message)"
        ),
        [cloud],
    )?;
    // Provider traffic and adapter bookkeeping are TRANSCRIPT material, not
    // coordination data, and they can embed conversation text with no
    // canonical id at all: a continuity pack quotes earlier thread content
    // verbatim, the Codex adapter forwards completed assistant messages with
    // their full text, and tool use/results and permission denials carry
    // command, query and output summaries. No id-keyed closure can find any of
    // that, and a restore resumes the board, tasks, messages and receipts — so
    // every adapter bookkeeping kind is omitted whole, together with the
    // generic provider event. This list mirrors the `cadence/<kind>` emitters
    // under `src/adapter/`: a new adapter kind that can carry content belongs
    // in it (and in the portable guard's producer shapes).
    tx.execute(
        "DELETE FROM events WHERE kind IN ( \
           'provider_event', 'fake_pack', 'claim_used', 'claude_init', \
           'claude_result', 'cloud_session', 'codex_quota', 'interrupt_ack', \
           'pane_root', 'pane_root_unrecorded', 'permission_denied', \
           'pi_extension_error', 'pi_retry', 'pi_session_reset_failed', \
           'pi_ui_request', 'ready_claimed', 'serialized_body_limited', \
           'session_compacted', 'session_minted', 'session_resume_failed', \
           'stale_result', 'tool_progress', 'tool_result', 'tool_use')",
        [],
    )?;
    // Screen text is transcript material wherever it is stored: a render
    // failure keeps the pane before and after the paste, an approval menu
    // keeps the command/subject line it displayed, and a probe's `reason` is
    // that same extracted line (Claude, Cursor and Devin fill it from the
    // screen, not from a fixed verdict). Any of those can quote an earlier
    // private reply while the event names another delivery — or no message at
    // all. The events stay, with their message, attempt, retry and probe
    // verdicts; the captured prose does not.
    tx.execute(
        "UPDATE events SET payload=json_remove(payload, \
           '$.before','$.after','$.line','$.probe.reason', \
           '$.claim_probe','$.reprobe') \
          WHERE json_valid(payload)",
        [],
    )?;
    // Two coordination events COPY that screen line into their own `reason`
    // before persisting it: a blocked delivery says which approval menu is
    // open, and a refused recovery says the same. Keep the event, the
    // message and the static verdict; drop the copied subject.
    tx.execute(
        "UPDATE events SET payload=json_remove(payload,'$.reason') \
          WHERE kind IN ('gate_wait','submit_recover_refused') \
            AND json_valid(payload)",
        [],
    )?;
    // A monitor alert materializes the scoped event payload it fired on, so the
    // same screen prose can sit one level down in `monitor_alerts.payload`.
    // The alert keeps its identity, task, kind, state and fingerprint; the
    // copied transcript does not.
    // Provider error prose has no lineage at all: a failed turn publishes the
    // provider's own message into `agents.error` and into an `attention`
    // event, and a history-refusal note is a thread entry that references its
    // delivery only in the payload. None of those can be traced back to the
    // cloud row they quoted, so the portable copy does not carry the prose:
    // the agent keeps its state, the attention marker and the note's
    // reference, without the quoted text.
    tx.execute("UPDATE agents SET error=NULL", [])?;
    // Provider transcript and runtime notes that had no running message when
    // they arrived are canonical history with NO binding: an unbound entry can
    // quote a turn whose cloud operation is omitted, and nothing ties it back.
    // A portable export carries the BOUND conversation, not unbound provider
    // or runtime transcript.
    tx.execute("DELETE FROM thread_entries WHERE message_id IS NULL", [])?;
    // A brokered permission notice copies the tool command/input summary into
    // its delivery body. The notice row, its sender and its state stay; the
    // copied prose does not.
    // A brokered notice quotes the tool command/input summary that produced
    // it, and that prose is copied into its receipt, its completion event, its
    // thread entry and the entry's own error payload. The notice row, its
    // sender, state and binding stay; every copy of the quoted text goes.
    tx.execute(
        "UPDATE messages SET body='', result=NULL, error=NULL WHERE source='worker_notice'",
        [],
    )?;
    tx.execute(
        "UPDATE thread_entries SET text='', \
           payload=json_remove(payload,'$.error') \
          WHERE message_id IN (SELECT id FROM messages WHERE source='worker_notice') \
            AND json_valid(payload)",
        [],
    )?;
    tx.execute(
        "UPDATE thread_entries SET text='' \
          WHERE message_id IN (SELECT id FROM messages WHERE source='worker_notice')",
        [],
    )?;
    tx.execute(
        "UPDATE events SET payload=json_remove(payload,'$.result') \
          WHERE kind='turn_finished' AND json_valid(payload) \
            AND json_extract(payload,'$.message') IN \
                (SELECT id FROM messages WHERE source='worker_notice')",
        [],
    )?;
    // A provider session reset keeps the provider's error text in its event.
    tx.execute(
        "UPDATE events SET payload=json_remove(payload,'$.error') \
          WHERE kind='provider_session_reset' AND json_valid(payload)",
        [],
    )?;
    tx.execute(
        "UPDATE events SET payload=json_remove(payload,'$.reason') \
          WHERE kind='attention' AND json_valid(payload)",
        [],
    )?;
    tx.execute(
        "UPDATE monitor_alerts SET payload=json_remove(payload, \
           '$.payload.before','$.payload.after','$.payload.line', \
           '$.payload.probe.reason','$.payload.claim_probe','$.payload.reprobe') \
          WHERE json_valid(payload)",
        [],
    )?;
    tx.execute(
        &format!(
            "{cloud_messages} DELETE FROM messages WHERE id IN (SELECT id FROM cloud_message)"
        ),
        [cloud],
    )?;
    tx.execute(
        &format!("DELETE FROM threads WHERE alias IN ({cloud_alias})"),
        [cloud],
    )?;
    tx.execute(
        &format!("DELETE FROM events WHERE alias IN ({cloud_alias})"),
        [cloud],
    )?;
    for table in omitted_names() {
        let present: i64 = tx.query_row(
            "SELECT count(*) FROM sqlite_master WHERE type='table' AND name=?",
            [table],
            |r| r.get(0),
        )?;
        if present == 0 {
            // A catalog table this store predates: nothing to remove.
            omitted.push((table.to_string(), 0));
            continue;
        }
        let rows: i64 = tx.query_row(
            &format!("SELECT count(*) FROM {}", quote_ident(table)),
            [],
            |r| r.get(0),
        )?;
        omitted.push((table.to_string(), rows));
        tx.execute(&format!("DELETE FROM {}", quote_ident(table)), [])?;
    }
    for sql in &guard_sql {
        tx.execute(sql, [])?;
    }
    for (table, column) in NULLED {
        tx.execute(&format!("UPDATE {table} SET {column}=NULL"), [])?;
    }
    for (table, column) in DISABLED {
        if !table_present(&tx, table)? {
            continue;
        }
        tx.execute(&format!("UPDATE {table} SET {column}=0"), [])?;
    }
    for (table, column, value) in DISABLED_TEXT {
        if !table_present(&tx, table)? {
            continue;
        }
        tx.execute(
            &format!("UPDATE {table} SET {column}=?1"),
            rusqlite::params![value],
        )?;
    }
    tx.commit()?;
    conn.execute_batch("VACUUM")?;
    Ok(omitted)
}

pub(super) fn safe_relative(path: &Path) -> bool {
    !path.as_os_str().is_empty() && path.components().all(|c| matches!(c, Component::Normal(_)))
}

fn member_for(file: &Path, rel: &str) -> Result<Member> {
    let (sha256, bytes) = hash_file(file)?;
    Ok(Member {
        path: rel.to_string(),
        bytes,
        sha256,
    })
}

pub(super) fn hash_file(path: &Path) -> Result<(String, u64)> {
    let mut file = OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW)
        .open(path)?;
    let mut hasher = Sha256::new();
    let mut buf = vec![0u8; 64 * 1024];
    let mut total = 0u64;
    loop {
        let n = file.read(&mut buf)?;
        if n == 0 {
            break;
        }
        hasher.update(&buf[..n]);
        total += n as u64;
    }
    Ok((format!("{:x}", hasher.finalize()), total))
}

pub(super) fn write_private(path: &Path, bytes: &[u8]) -> Result<()> {
    write_private_mode(path, bytes, 0o600)
}

pub(super) fn write_private_mode(path: &Path, bytes: &[u8], mode: u32) -> Result<()> {
    let mut f = OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(mode)
        .custom_flags(libc::O_NOFOLLOW)
        .open(path)?;
    f.write_all(bytes)?;
    f.set_permissions(fs::Permissions::from_mode(mode))?;
    Ok(())
}

// ---------- publish ----------

/// Publish the staged package as `out` with a no-replace rename. A
/// concurrently created `out` makes the rename fail rather than replace it.
fn publish(staging: &Path, out: &Path, manifest: &PortableManifest) -> Result<Value> {
    if let Err(e) = rename_noreplace(staging, out) {
        let _ = fs::remove_dir_all(staging);
        return Err(e);
    }
    Ok(json!({
        "portable": true,
        "bundle": out,
        "format": manifest.format,
        "scope": manifest.scope,
        "full_workspace": manifest.full_workspace,
        "tracker_revision": manifest.tracker_revision,
        "schema_version": manifest.schema_version,
        "members": manifest.members.len(),
        "tables": manifest.tables,
        "omitted_tables": manifest.omitted_tables,
        "omitted_rows": manifest.omitted_rows,
        "exclusions": manifest.exclusions,
        "redacted_message_bodies": manifest.redacted_message_bodies,
    }))
}

/// Refusal used on platforms without a no-replace rename. Nothing is published.
#[cfg(not(target_os = "linux"))]
pub(super) const NO_ATOMIC_PUBLISH: &str =
    "atomic no-replace publication is only implemented on Linux; nothing was published";

/// `renameat2(RENAME_NOREPLACE)`: fails with EEXIST when `dst` exists.
#[cfg(target_os = "linux")]
pub(super) fn rename_noreplace(src: &Path, dst: &Path) -> Result<()> {
    let s =
        CString::new(src.as_os_str().as_bytes()).map_err(|_| Error::rejected("path has NUL"))?;
    let d =
        CString::new(dst.as_os_str().as_bytes()).map_err(|_| Error::rejected("path has NUL"))?;
    // SAFETY: `s` and `d` are live NUL-terminated C strings passed to
    // `renameat2(AT_FDCWD, ..., RENAME_NOREPLACE)`.
    let rc = unsafe {
        libc::renameat2(
            libc::AT_FDCWD,
            s.as_ptr(),
            libc::AT_FDCWD,
            d.as_ptr(),
            libc::RENAME_NOREPLACE,
        )
    };
    if rc != 0 {
        let err = std::io::Error::last_os_error();
        return Err(if err.raw_os_error() == Some(libc::EEXIST) {
            Error::rejected(format!(
                "{} already exists; export will not replace it",
                dst.display()
            ))
        } else {
            Error::rejected(format!("cannot publish {}: {err}", dst.display()))
        });
    }
    Ok(())
}

#[cfg(not(target_os = "linux"))]
pub(super) fn rename_noreplace(_src: &Path, _dst: &Path) -> Result<()> {
    Err(Error::rejected(NO_ATOMIC_PUBLISH))
}

fn exclusions() -> Vec<String> {
    [
        "authority: platform_credentials, platform_grants, platform_defaults, platform_drafts, platform_effects, app_grants, rollout_grants, rollout_leases, staging_grants, staging_instances, daemon_build, project_share_links (rows deleted from the private copy)",
        "private or private-capable state is never exported at any fidelity, and a source holding any of it refuses export instead of dropping it: queued-but-unpromoted member requests (assist_request_queue), member-private job ownership (assist_requests, assist_job_shares, assist_stall_checks), member job subscriptions (job_subscribers), member assistants (assistants), app member grants in any state including revoked tombstones (app_member_grants), app conversations (threads.install_id), app contexts (app_contexts), app team defaults (app-teams.json), per-installation app records (app-records/), chat attachments (chat_files, chat-file custody under the workspace .cadence/chat-files and the state chat-files/), chat upload accounts (chat_upload_accounts), issue artifacts (artifacts, artifacts/), member-private job specs (assist_jobs/), upload staging under wiki-uploads/, human-room topics and membership (human_rooms, human_room_members, human_room_mutes, human_room_state, human_room_post_requests, human_room_post_meta, human_room_events, topics.type=human_room), cloud-agent state (cloud_agents, cloud_agent_sources, cloud_agent_sessions, cloud_agent_operations, provider=agenticos-cloud aliases, source=cloud_agent messages), the state-dir private delivery/publication ledger (delivery-private.json), publication comments in the tracker, and private project policies (project.yaml visibility private). This package was classified as holding none of it",
        "live execution authority nulled: agents.generation, pid, pid_start, endpoint, thread_id, session_id, params; messages.turn_id; token-shaped values redacted by the existing scrub",
        "imported actors disabled: agents.enabled=0; monitors dispatch flags=0",
        "provenance purged: connection_metadata (source UUID recorded in the manifest only), model_defaults, settings_authority",
        "other app/business data outside the coordination profile and not classified above: app_installations, app_bindings, app_runs, app media/assets/records/sends, crm_*, social_publish_intents, cloud_dispatch_outbox, project_budget_lines, project_variations, project_quotations, project_invoices_bills, project_vendors (rows deleted from the private copy; declared omitted, not a full workspace)",
        "residual cloud-agent and human-room rows: the projection still deletes any it finds as defence in depth, but export already refuses a source holding cloud-agent or human-room state, so a published package carries none",
        "local checkouts, process identity, sockets and runtime files: not included",
    ]
    .iter()
    .map(|s| s.to_string())
    .collect()
}

fn now_secs() -> f64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs_f64())
        .unwrap_or(0.0)
}

#[cfg(test)]
mod transfer_admission_tests {
    use super::*;

    fn manifest_with(members: &str) -> Vec<u8> {
        format!(
            "{{\"format\":\"cadence.portable/1\",\"scope\":\"x\",\"full_workspace\":false,\"created_at\":\"2026-01-01T00:00:00Z\",\"source_uuid\":\"u\",\"cadence\":\"1\",\"schema_version\":1,\"tracker_revision\":\"r\",\"pm_root\":null,\"tables\":[],\"omitted_tables\":[],\"omitted_rows\":[],\"nulled_columns\":[],\"disabled_columns\":[],\"exclusions\":[],\"redacted_message_bodies\":null,\"members\":{members}}}"
        )
        .into_bytes()
    }

    fn member(path: &str, bytes: u64) -> Member {
        Member {
            path: path.into(),
            bytes,
            sha256: "a".repeat(64),
        }
    }

    #[test]
    fn extra_member_key_is_refused_without_echoing_it() {
        let bytes =
            manifest_with("[{\"path\":\"a\",\"bytes\":1,\"sha256\":\"aa\",\"note\":\"secret-x\"}]");
        let err = admit_transfer_manifest(&bytes, &[member("a", 1)]).unwrap_err();
        let text = format!("{err:?}");
        assert!(text.contains("transfer schema does not admit"));
        assert!(!text.contains("secret-x"));
    }

    #[test]
    fn closed_member_object_is_admitted() {
        let bytes = manifest_with("[{\"path\":\"a\",\"bytes\":1,\"sha256\":\"aa\"}]");
        assert!(admit_transfer_manifest(&bytes, &[member("a", 1)]).is_ok());
    }

    #[test]
    fn long_member_path_is_refused() {
        let bytes = manifest_with("[]");
        let long = "x".repeat(TRANSFER_MEMBER_PATH_MAX_UNITS + 1);
        assert!(admit_transfer_manifest(&bytes, &[member(&long, 1)]).is_err());
    }

    #[test]
    fn oversized_member_is_refused() {
        let bytes = manifest_with("[]");
        let over = TRANSFER_MEMBER_MAX_BYTES + 1;
        assert!(admit_transfer_manifest(&bytes, &[member("a", over)]).is_err());
    }

    #[test]
    fn inventory_total_includes_manifest_bytes_and_is_capped() {
        let bytes = manifest_with("[]");
        // Members sum to exactly the cap, but the manifest's own bytes push it over.
        let members_sum = TRANSFER_INVENTORY_MAX_BYTES - bytes.len() as u64 + 1;
        let total = transfer_inventory_bytes(&bytes, &[member("a", members_sum)]).unwrap();
        assert_eq!(total, TRANSFER_INVENTORY_MAX_BYTES + 1);
        assert!(admit_transfer_manifest(&bytes, &[member("a", members_sum)]).is_err());
    }
}
