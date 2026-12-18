//! Backup, export and restore of the daemon store (CAD-314)
//! plus per-installation app record files (CAD-767).
//!
//! - [`backup`] copies the live store with SQLite's online backup API from
//!   a read-only connection. In WAL mode that reader never blocks the
//!   daemon's writer, and the copy is one consistent snapshot. The copy is
//!   switched to a single self-contained file, checked with
//!   `PRAGMA integrity_check`, hashed, and described by a manifest (format,
//!   schema version, sha256, binary versions, repo remotes). Each
//!   `<state_dir>/app-records/<install_id>.sqlite3` present at backup time
//!   is copied the same way — online backup from a read-only connection,
//!   so WAL contents ride along and the daemon's writer is never blocked —
//!   then integrity-checked, hashed, and bound into the same manifest by
//!   installation ID, file-schema version, digest/size, integrity and the
//!   core copy's hash (`core_sha256`). The manifest also records the core
//!   snapshot's installation catalog (`app_installations`: distinct
//!   installation IDs across core tables carrying `install_id`), read from
//!   the snapshot copy itself: a record file whose installation is absent
//!   from the catalog — forged, deleted, or never installed — refuses as
//!   orphaned, while catalog installations without files are allowed
//!   (contexts and capabilities predate the first record write, and
//!   no-App installs stay compatible). The manifest is written last, then
//!   the whole set is re-verified from disk — entries against the backup
//!   core copy's catalog, never the manifest text alone. A failed partial
//!   backup removes every partial, copy and manifest it staged, so it
//!   never appears complete. `keep` prunes the oldest backups *with the
//!   that directory. Age comes from the stamp in the file name (then
//!   mtime), never from manifest content; the set just written is never
//!   pruned; a copy is deleted only when it is the regular file the
//!   manifest names and its sha256 and size match the manifest. A hand-made
//!   copy is never pruned.
//! - [`export`] is the portable form of the core store only: the same
//!   snapshot with endpoint tokens nulled and freed pages dropped
//!   (`VACUUM`), then every text cell is run through the CAD-109 secret
//!   scan. One blocking finding refuses the export and removes the bundle
//!   directory. App record files are never read into an export bundle.
//!   Nothing else in the state dir is ever read into the bundle.
//! - [`restore`] verifies a manifest and every copy it names, refuses a
//!   schema newer than this binary (core or record-file), refuses a
//!   mixed-generation set (a record entry stamped with another core
//!   snapshot's hash, or outside the core copy's installation catalog),
//!   refuses a state dir whose daemon holds `cadence.lock` (and holds that
//!   lock itself while it works), refuses interrupted-restore asides,
//!   refuses to replace an existing store or record file without `force`
//!   (and backs the existing store — core plus record files — up first
//!   when forced), then rewrites repo paths by matching remote URLs. Core
//!   and record copies are staged and jointly verified before anything
//!   activates — including a catalog check of every entry against the
//!   staged core copy that will actually go live — then the complete
//!   staged state activates at once ([`activate_all`]: every live file
//!   moves aside first, every staged file links in, and any failure
//!   renames every aside back, so a returned error never leaves a partial
//!   replacement). Record-file identity (filename versus the file's own
//!   `record_identity` row) and file schema are verified before
//!   activation; the installation catalog proof itself lives in the RPC
//!   layer (`RecordStore::open` checks identity and schema, the record
//!   RPCs resolve the installation through the workspace catalog and
//!   prove the live context per action).
//! - [`before_self_update`] is the backup a self-update takes before it
//!   swaps the binary. `cadence upgrade` (`upgrade::run`) calls it before
//!   it installs anything or moves the link, and refuses on `Err`.
//!
//! Cross-file reconciliation: core and app files are snapshotted in
//! sequence, never in one transaction — the manifest is the atomic commit
//! point, binding each record entry to the core generation it was taken
//! with. A backup that fails partway removes everything it staged. A
//! restore stages everything (core remap included) and proves the staged
//! core's catalog admits every record entry before moving a single live
//! file; activation then moves all live files aside and links all staged
//! files in, rolling every aside back on any failure. If activation fails,
//! the verified pre-restore backup remains the crash-independent recovery
//! path, and any `.replaced-*` asides a killed process leaves behind
//! refuse the next restore and the next daemon start until the operator
//! puts the previous files back. Core-only manifests (written before
//! CAD-767, or from a state with no `app-records/`) verify and restore
//! with an empty record set; a state with no record files backs up and
//! restores the same way. Older binaries ignore the new manifest fields
//! and restore core only (their pruning leaves record copies behind
//! rather than deleting blindly).
//!
//! Nothing here opens the live store for writing. Record bodies never
//! enter manifests, logs or errors — only installation IDs, digests,
//! sizes, schema versions and file names.

use std::collections::BTreeMap;
use std::fs::{self, File, OpenOptions};
use std::io::Read;
use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use rusqlite::backup::Backup;
use rusqlite::{params, Connection};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};

use crate::error::{Error, Result};
use crate::printed_command::{path_arg, shown};
use crate::rollout::{db_file, SCHEMA_VERSION};
use crate::secret;

pub mod portable;
pub mod portable_activate;
pub mod portable_fence;
pub mod portable_replace;

#[cfg(test)]
mod portable_selftest;

#[cfg(test)]
mod portable_activate_selftest;

mod export_scrub;
mod restore;

use export_scrub::*;
pub use export_scrub::{export, REDACTED};
#[cfg(test)]
use restore::*;
pub use restore::{
    interrupted_restore_leftovers, refuse_interrupted_restore, restore, RestoreOptions,
};

mod namespace;
use namespace::ArtifactDir;
#[cfg(test)]
mod artifact4;
#[cfg(test)]
mod tests;

/// Manifest format tag. A reader refuses any other value.
pub const FORMAT: &str = "cadence.backup/1";
/// Default retention per reason: the nightly schedule keeps a week.
pub const DEFAULT_KEEP: usize = 7;
/// The store's file name inside an export bundle.
pub const BUNDLE_DB: &str = "cadence.sqlite3";
/// The manifest's file name inside an export bundle.
pub const BUNDLE_MANIFEST: &str = "manifest.json";
/// Reason label of the backup a self-update takes.
pub const PRE_UPDATE: &str = "pre-update";
/// Reason label of the backup `restore --force` takes of the store it replaces.
pub const PRE_RESTORE: &str = "pre-restore";

/// Columns that hold filesystem paths. Restore rewrites them by prefix;
/// backup reads them to find which repos the store refers to. Paths inside
/// JSON params and event payloads are history and stay as written.
const PATH_COLUMNS: &[(&str, &str)] = &[
    ("agents", "cwd"),
    ("jobs", "repo"),
    ("jobs", "spec_path"),
    ("tasks", "worktree"),
    ("tasks", "spec_path"),
];

/// Columns an export sets to NULL. `generation` is the live endpoint
/// generation every turn token is bound to; without it no recorded token
/// validates. `messages.turn_id` is the turn token itself — the bearer a
/// running turn reports with. `pid` is a process on the source host,
/// and `pid_start` its start time there (CAD-385).
const SCRUB_COLUMNS: &[(&str, &str)] = &[
    ("agents", "generation"),
    ("agents", "pid"),
    ("agents", "pid_start"),
    ("messages", "turn_id"),
];

/// What an export bundle contains, recorded in its manifest.
const EXPORT_CONTAINS: &[&str] = &[
    "cadence.sqlite3: online-backup snapshot of the store, scrubbed and VACUUMed",
    "manifest.json: this file",
];

/// What an export bundle leaves out, recorded in its manifest.
const EXPORT_EXCLUDES: &[&str] = &[
    "every other state-dir file: ui.json, slots.json, daemon-instance, logs, cadence.lock, the socket",
    "app record files: <state dir>/app-records/*.sqlite3 (per-installation SQLite, covered by `cadence backup`, never exported)",
    "operator config: secret-allowlist.toml, intake-relay.yaml",
    "encrypted Connections custody: vault/ (DB, rollback journal, WAL/SHM); external key and provisioning scratch: never inventoried or read",
    ".env files",
    "state-dir folders: private/, sessions/, briefings/, reviews/, agents/, roles/, backups/",
    "provider auth (Claude, Codex, Devin, Cursor sign-in state in their own dirs): never read",
    "endpoint tokens: agents.generation (turn-token generation), messages.turn_id (turn tokens), agents.pid and agents.pid_start are set to NULL",
    "turn tokens and generations elsewhere (event payloads, message text): every token-shaped value (<prefix>-<hex12|hex32>-<hex32>), its generation, and every hex12|hex32 value under a JSON \"generation\" key is replaced with [redacted] wherever it appears; the export refuses if any remain",
    "freed database pages: VACUUM drops deleted rows",
    "the tracker (PM dir): a git repo with its own remote",
];

/// How long an online backup retries a busy or locked source.
const SNAPSHOT_TIMEOUT: Duration = Duration::from_secs(60);

/// How many finding locations an error or a result lists.
const LIST_CAP: usize = 20;

#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum Kind {
    Backup,
    Export,
}

/// One repo checkout the store refers to. `remote` is `origin` with any
/// userinfo stripped.
#[derive(Serialize, Deserialize, Clone, Debug)]
pub struct Repo {
    pub path: String,
    pub remote: String,
}

#[derive(Serialize, Deserialize, Clone, Debug)]
pub struct Versions {
    /// `cadence --version` of the binary that wrote the copy.
    pub cadence: String,
    /// The schema that binary migrates to.
    pub binary_schema: i64,
    /// The SQLite library that wrote the copy.
    pub sqlite: String,
}

#[derive(Serialize, Deserialize, Clone, Debug)]
pub struct ExportInfo {
    pub contains: Vec<String>,
    pub excludes: Vec<String>,
    pub scrubbed: Vec<String>,
    pub scanned_cells: u64,
    pub scan_warnings: usize,
    /// Distinct turn tokens and generations redacted, and the text cells
    /// they were redacted from (CAD-396).
    #[serde(default)]
    pub redacted_tokens: usize,
    #[serde(default)]
    pub redacted_cells: u64,
}

#[derive(Serialize, Deserialize, Clone, Debug)]
pub struct Manifest {
    pub format: String,
    pub kind: Kind,
    pub reason: String,
    /// RFC 3339 UTC, second precision.
    pub created_at: String,
    /// Unix seconds with sub-second precision; retention orders by it.
    pub created_epoch: f64,
    /// The copy's file name, in the manifest's own directory.
    pub db_file: String,
    pub sha256: String,
    pub bytes: u64,
    /// `schema_version` read from the copy itself.
    pub schema_version: i64,
    pub integrity_check: String,
    pub versions: Versions,
    pub repos: Vec<Repo>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub export: Option<ExportInfo>,
    /// Per-installation record snapshots (CAD-767), sorted by
    /// installation ID. Absent on core-only manifests written before
    /// CAD-767 or from a state with no record files; an empty list and
    /// a missing field both mean "no record files".
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub app_records: Vec<AppRecordFile>,
    /// The core snapshot's installation catalog at backup time: sorted
    /// distinct installation IDs across every core table carrying an
    /// `install_id` column (contexts, capabilities, runs, bindings,
    /// grants). Absent on older manifests. Restore proves the staged
    /// core copy yields the same catalog before activating anything.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub app_installations: Vec<String>,
}

/// One installation's record-file snapshot inside a backup manifest.
/// The entry binds the installation ID to the copy's file name,
/// file-schema version, digest/size and integrity verdict, taken with
/// the core snapshot this manifest describes; `core_sha256` repeats the
/// manifest's core copy hash so a record entry lifted from another backup
/// (same installation, different generation) refuses. Record bodies never
/// appear here — only identity, shape and hashes.
#[derive(Serialize, Deserialize, Clone, Debug)]
pub struct AppRecordFile {
    pub install_id: String,
    /// The copy's file name, in the manifest's own directory.
    pub db_file: String,
    pub sha256: String,
    pub bytes: u64,
    /// `record_schema.version` read from the copy itself.
    pub file_schema: i64,
    pub integrity_check: String,
    /// The manifest's core copy hash at backup time. Manifests written
    /// before this binding (including the unmerged CAD-767 draft head)
    /// carry `""` and refuse whenever they name record entries.
    #[serde(default)]
    pub core_sha256: String,
}

/// The default backup directory: `<state dir>/backups`.
pub fn default_dir(state_dir: &Path) -> PathBuf {
    state_dir.join("backups")
}

// ---------- app record files (CAD-767) ----------

/// Live per-installation record-file IDs, sorted. A missing
/// `app-records/` directory means no record files (core-only state).
/// WAL sidecars (`*.sqlite3-wal`/`-shm`) and dotfiles (staging partials
/// from an interrupted restore) are not live databases and are ignored —
/// the online backup reads WAL state through the database file itself.
/// Anything else that cannot be an installation file refuses the backup:
/// a non-identifier filename or a symlink or non-regular file. The error
/// names the installation ID or file name, never a record body.
fn inventory_app_records(state_dir: &Path) -> Result<Vec<String>> {
    let dir = state_dir.join(crate::store::app_records::RECORDS_DIR);
    let entries = match fs::read_dir(&dir) {
        Ok(entries) => entries,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(e) => {
            return Err(Error::rejected(format!(
                "cannot inventory {}: {e}",
                dir.display()
            )))
        }
    };
    let mut out = Vec::new();
    for entry in entries.flatten() {
        let name = entry.file_name().to_string_lossy().into_owned();
        if name.starts_with('.') {
            continue;
        }
        let Some(install) = name.strip_suffix(".sqlite3") else {
            continue;
        };
        if install.is_empty() {
            return Err(Error::rejected(format!(
                "orphaned record file {name:?} in {}; remove it after inspection",
                dir.display()
            )));
        }
        if crate::proto::identifier(install, "installation ID").is_err() {
            return Err(Error::rejected(format!(
                "orphaned record file {name:?} in {}; remove it after inspection",
                dir.display()
            )));
        }
        let path = entry.path();
        match fs::symlink_metadata(&path) {
            Ok(meta) if meta.file_type().is_file() => {}
            _ => {
                return Err(Error::rejected(format!(
                    "orphaned record file {name:?} in {}; remove it after inspection",
                    dir.display()
                )))
            }
        }
        out.push(install.to_string());
    }
    out.sort();
    out.dedup();
    Ok(out)
}

/// `(integrity_check, file_schema, install_id)` of a record file,
/// read-only. Anything SQLite cannot read, or whose schema/identity rows
/// do not match, is corruption or a foreign file — refused with an
/// explicit recovery error that never carries a record body.
fn inspect_app_record(db: &Path) -> Result<(String, i64, String)> {
    const CORRUPT: &str =
        "record file is corrupt or foreign; restore the installation backup or remove the file after inspection";
    let conn =
        crate::store::open_read_only(db).map_err(|_| Error::rejected(CORRUPT.to_string()))?;
    let integrity: Vec<String> = conn
        .prepare("PRAGMA integrity_check")
        .map_err(|_| Error::rejected(CORRUPT.to_string()))?
        .query_map([], |r| r.get(0))
        .map_err(|_| Error::rejected(CORRUPT.to_string()))?
        .collect::<rusqlite::Result<_>>()
        .map_err(|_| Error::rejected(CORRUPT.to_string()))?;
    let integrity = integrity.join("; ");
    let schema: i64 = conn
        .query_row("SELECT version FROM record_schema", [], |r| r.get(0))
        .map_err(|_| Error::rejected(CORRUPT.to_string()))?;
    let identity: String = conn
        .query_row("SELECT install_id FROM record_identity", [], |r| r.get(0))
        .map_err(|_| Error::rejected(CORRUPT.to_string()))?;
    Ok((integrity, schema, identity))
}

fn newer_record_schema_refusal(schema: i64) -> Result<()> {
    if schema > crate::store::app_records::FILE_SCHEMA {
        return Err(Error::rejected(format!(
            "record file schema {schema} is newer than this binary's {}; restore it with the cadence build that wrote it or a newer one",
            crate::store::app_records::FILE_SCHEMA
        )));
    }
    Ok(())
}

/// The core snapshot's installation catalog: sorted distinct
/// installation IDs across every core table carrying an `install_id`
/// column (contexts, capabilities, runs, bindings, grants — discovered
/// through `sqlite_master`, so older schemas without app tables yield
/// whatever they carry and future tables are covered). Read from a core
/// copy, read-only, never the live store. A stored ID outside the
/// installation grammar refuses — core data must name installations the
/// same way files do. Errors name the table or installation, never
/// record bodies (which live outside core by design).
fn core_installations(db: &Path) -> Result<Vec<String>> {
    let conn = crate::store::open_read_only(db).map_err(|e| {
        Error::rejected(format!(
            "cannot read installation catalog from {}: {e}",
            db.display()
        ))
    })?;
    let tables: Vec<String> = conn
        .prepare(
            "SELECT name FROM sqlite_master WHERE type='table' AND name NOT LIKE 'sqlite\\_%' ESCAPE '\\' ORDER BY name",
        )?
        .query_map([], |r| r.get(0))?
        .collect::<rusqlite::Result<_>>()?;
    let mut set = std::collections::BTreeSet::new();
    for table in &tables {
        let columns: Vec<String> = conn
            .prepare(&format!("PRAGMA table_info({})", quote_ident(table)))?
            .query_map([], |r| r.get::<_, String>(1))?
            .collect::<rusqlite::Result<_>>()?;
        if !columns.iter().any(|c| c == "install_id") {
            continue;
        }
        let mut stmt = conn.prepare(&format!(
            "SELECT DISTINCT install_id FROM {}",
            quote_ident(table)
        ))?;
        let ids = stmt
            .query_map([], |r| r.get::<_, Option<String>>(0))?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        for id in ids.into_iter().flatten() {
            if crate::proto::identifier(&id, "installation ID").is_err() {
                return Err(Error::rejected(format!(
                    "core catalog in {} names an invalid installation in {table:?}; inspect the store before backing up",
                    db.display()
                )));
            }
            set.insert(id);
        }
    }
    Ok(set.into_iter().collect())
}

/// Snapshot every inventoried record file into `dir` under
/// `<stem>.app-<install_id>.sqlite3`, bound into manifest entries sorted
/// by installation ID. Every file's installation must appear in
/// `catalog` (the core snapshot's installation set): a forged file for a
/// deleted or never-installed ID refuses as orphaned. Catalog
/// installations without files are allowed — contexts and capabilities
/// predate the first record write, and no-App installs stay compatible.
/// A file created after `inventoried` refuses the backup so a partial set
/// never appears complete. Each entry stamps `core_sha256` with the core
/// copy's hash. Staged copies are caller-cleaned on error (see `backup`).
fn snapshot_app_records_into(
    state_dir: &Path,
    output: &mut ArtifactDir,
    stem: &str,
    inventoried: &[String],
    catalog: &[String],
    core_sha256: &str,
) -> Result<Vec<AppRecordFile>> {
    for install_id in inventoried {
        if !catalog.contains(install_id) {
            return Err(Error::rejected(format!(
                "record file for installation {install_id:?} has no installation in the core snapshot; restore the installation backup or remove the file after inspection"
            )));
        }
    }
    let mut out = Vec::new();
    for install_id in inventoried {
        let live = crate::store::app_records::record_db_path(state_dir, install_id)?;
        let db_name = format!("{stem}.app-{install_id}.sqlite3");
        let temp_name = format!(".{db_name}.partial");
        let partial = output.file_path(temp_name.as_ref())?;
        let dest = output.file_path(db_name.as_ref())?;
        // snapshot() maps a missing source to a rejected open; name the
        // installation explicitly so the refusal is actionable.
        if !live.is_file() {
            return Err(Error::rejected(format!(
                "record file for installation {install_id:?} disappeared during backup; retry the backup"
            )));
        }
        artifact_snapshot(&live, output, temp_name.as_ref()).map_err(|e| {
            Error::rejected(format!(
                "cannot snapshot record file for installation {install_id:?}: {e}"
            ))
        })?;
        let staged = (|| -> Result<AppRecordFile> {
            let (integrity, file_schema, identity) = inspect_app_record(&partial)?;
            require_ok(&partial, &integrity)?;
            if identity != *install_id {
                return Err(Error::rejected(format!(
                    "record file identity differs from installation {install_id:?}; restore the installation backup or remove the file after inspection"
                )));
            }
            if file_schema != crate::store::app_records::FILE_SCHEMA {
                newer_record_schema_refusal(file_schema)?;
                return Err(Error::rejected(format!(
                    "record file schema for installation {install_id:?} is unsupported; restore the installation backup or remove the file after inspection"
                )));
            }
            output.clean_sidecars(temp_name.as_ref())?;
            output.publish(temp_name.as_ref(), db_name.as_ref())?;
            let (sha256, bytes) = hash_file(&dest)?;
            Ok(AppRecordFile {
                install_id: install_id.clone(),
                db_file: db_name.clone(),
                sha256,
                bytes,
                file_schema,
                integrity_check: integrity,
                core_sha256: core_sha256.to_string(),
            })
        })();
        out.push(staged?);
    }
    // A file created after the inventory is a partial set: refuse rather
    // than report complete without it.
    let current = inventory_app_records(state_dir)?;
    if current != inventoried {
        return Err(Error::rejected(
            "record files changed during backup; retry the backup".to_string(),
        ));
    }
    Ok(out)
}

// Retain the existing focused guard's real entry point, without changing
// its fixture/assertions or restoring any retired test inventory.
#[cfg(test)]
fn snapshot_app_records(
    state_dir: &Path,
    dir: &Path,
    stem: &str,
    inventoried: &[String],
    catalog: &[String],
    core_sha256: &str,
) -> Result<Vec<AppRecordFile>> {
    let mut output = ArtifactDir::open(dir, false)?;
    let entries = snapshot_app_records_into(
        state_dir,
        &mut output,
        stem,
        inventoried,
        catalog,
        core_sha256,
    )?;
    output.commit()?;
    Ok(entries)
}

// ---------- backup ----------

/// Take a verified backup of `<state_dir>/cadence.sqlite3` plus every
/// `<state_dir>/app-records/<install_id>.sqlite3` into `dir`, then prune
/// that directory to the newest `keep` backups with `reason`.
///
/// Each record file is snapshotted with the same online-backup API as the
/// core store, so WAL contents ride along without blocking the daemon.
/// The core snapshot's installation catalog (distinct installation IDs
/// across core tables carrying `install_id`) gates every file: a record
/// file whose installation is absent from the catalog — forged, deleted,
/// or never installed — refuses as orphaned. Catalog installations
/// without files are allowed (contexts predate the first record write;
/// no-App installs stay compatible). A record file that is missing
/// mid-snapshot, corrupt, foreign (identity or schema mismatch), or newly
/// created after the inventory refuses the whole backup — the error names
/// the installation ID, never a record body — and everything staged is
/// removed, so a partial backup never appears complete. A state with no
/// `app-records/` backs up core-only.
// Resolve even a not-yet-created output through its existing ancestor so a
// symlink alias cannot place artifact writes inside the protected vault. The
// inventory remains explicit core/app only; this adds no custody/key reader.
fn refuse_custody_output(
    state_dir: &Path,
    output: &Path,
) -> Result<Option<crate::platform::encrypted_config::Config>> {
    // Shared path-only admission before output creation, inspection/pruning
    // or cleanup. Never construct custody or open its key/vault database.
    let configured = crate::platform::encrypted_config::load(state_dir, None)?;
    // Artifacts over an encrypted state stay unsupported away from Linux:
    // refuse before inspecting the output, allocating a namespace,
    // inventorying or cleaning anything. `load` above still refuses present
    // but malformed/future/casefolded references itself.
    #[cfg(not(target_os = "linux"))]
    if configured.is_some() {
        return Err(Error::rejected(
            "encrypted custody artifacts are unsupported on this platform; nothing was written",
        ));
    }
    if let Some(config) = &configured {
        config.refuse_output(output)?;
    }
    let protected = crate::platform::encrypted_config::resolve_output(&state_dir.join("vault"))?;
    let resolved = crate::platform::encrypted_config::resolve_output(output)?;
    if resolved.starts_with(&protected) || protected.starts_with(resolved) {
        return Err(Error::rejected(
            "artifact output overlaps encrypted custody",
        ));
    }
    Ok(configured)
}

pub fn backup(state_dir: &Path, dir: &Path, keep: usize, reason: &str) -> Result<Value> {
    let _custody_paths = refuse_custody_output(state_dir, dir)?;
    validate_reason(reason)?;
    if keep == 0 {
        return Err(Error::rejected("--keep must be at least 1"));
    }
    let live = db_file(state_dir);
    if !live.is_file() {
        return Err(Error::rejected(format!(
            "no cadence database at {}",
            live.display()
        )));
    }
    let mut output = ArtifactDir::open(dir, false)?;
    let dir = output.view()?;
    let now = epoch_now();
    let stem = format!(
        "cadence-{reason}-{}-{}",
        crate::issue::time::basic(now as i64),
        &uuid::Uuid::new_v4().simple().to_string()[..8]
    );
    let db_name = format!("{stem}.sqlite3");
    let temp_name = format!(".{db_name}.partial");
    let partial = output.file_path(temp_name.as_ref())?;
    let db = output.file_path(db_name.as_ref())?;
    let manifest_name = format!("{stem}.manifest.json");
    let manifest_path = output.file_path(manifest_name.as_ref())?;
    // The live inventory: files created after this point refuse the
    // backup below instead of silently missing from it.
    let inventoried = inventory_app_records(state_dir)?;
    let taken = (|| -> Result<Manifest> {
        artifact_snapshot(&live, &mut output, temp_name.as_ref())?;
        let (integrity, schema) = inspect(&partial)?;
        require_ok(&partial, &integrity)?;
        let repos = discover_repos(&partial)?;
        output.clean_sidecars(temp_name.as_ref())?;
        output.publish(temp_name.as_ref(), db_name.as_ref())?;
        let (sha256, bytes) = hash_file(&db)?;
        // The catalog comes from the snapshot copy, so it describes the
        // exact core generation the record files are bound to.
        let catalog = core_installations(&db)?;
        let app_records = snapshot_app_records_into(
            state_dir,
            &mut output,
            &stem,
            &inventoried,
            &catalog,
            &sha256,
        )?;
        let manifest = Manifest {
            format: FORMAT.into(),
            kind: Kind::Backup,
            reason: reason.into(),
            created_at: crate::issue::time::iso(now as i64),
            created_epoch: now,
            db_file: db_name.clone(),
            sha256,
            bytes,
            schema_version: schema,
            integrity_check: integrity,
            versions: versions(),
            repos,
            export: None,
            app_records,
            app_installations: catalog,
        };
        artifact_write(
            &mut output,
            manifest_name.as_ref(),
            &serde_json::to_vec_pretty(&manifest)?,
        )?;
        verify(&manifest_path)?;
        Ok(manifest)
    })();
    let manifest = taken?;
    // A verified completed set remains if retention subsequently refuses.
    output.commit()?;
    let pruned = prune(&dir, reason, keep, &manifest_path).map_err(|e| {
        Error::rejected(format!(
            "backup {} was written and verified, but pruning old {reason:?} backups in {} \
             failed: {e}",
            manifest_path.display(),
            dir.display()
        ))
    })?;
    // The set this call promises must still be on disk.
    let mut promised = vec![db, manifest_path];
    for entry in &manifest.app_records {
        promised.push(dir.join(&entry.db_file));
    }
    for path in &promised {
        if !is_regular_file(path) {
            return Err(Error::internal(format!(
                "backup {} vanished after pruning {}; nothing is backed up",
                path.display(),
                dir.display()
            )));
        }
    }
    Ok(json!({
        "backup": true,
        "manifest": output.public_path(manifest_name.as_ref()),
        "db": output.public_path(db_name.as_ref()),
        "sha256": manifest.sha256,
        "bytes": manifest.bytes,
        "schema_version": manifest.schema_version,
        "integrity_check": manifest.integrity_check,
        "reason": manifest.reason,
        "repos": manifest.repos,
        "app_records": manifest.app_records,
        "keep": keep,
        "pruned": pruned.removed,
        "prune_skipped": pruned.skipped,
    }))
}

/// The backup a self-update takes before it replaces the binary. An
/// install with no store yet has nothing to lose, so that is not an error.
/// A caller must abort the update on `Err`.
pub fn before_self_update(state_dir: &Path) -> Result<Value> {
    if !db_file(state_dir).is_file() {
        return Ok(json!({"skipped": "no database", "state_dir": state_dir}));
    }
    backup(state_dir, &default_dir(state_dir), DEFAULT_KEEP, PRE_UPDATE)
}

struct Pruned {
    removed: Vec<PathBuf>,
    /// Old manifests whose copy is not the file they describe (a symlink,
    /// another file, changed bytes): left alone.
    skipped: Vec<Value>,
}

/// `(stamp, uuid)` of a file cadence names `cadence-<reason>-<stamp>-<uuid8>`
/// — the name `backup` writes. Anything else is not ours.
fn backup_stem_parts<'a>(stem: &'a str, reason: &str) -> Option<(&'a str, &'a str)> {
    let rest = stem.strip_prefix("cadence-")?.strip_prefix(reason)?;
    let rest = rest.strip_prefix('-')?;
    let (stamp, id) = rest.split_once('-')?;
    let stamp_ok = stamp.len() == 16
        && stamp.as_bytes()[8] == b'T'
        && stamp.ends_with('Z')
        && stamp
            .bytes()
            .enumerate()
            .all(|(i, b)| i == 8 || i == 15 || b.is_ascii_digit());
    let id_ok = id.len() == 8 && id.bytes().all(|b| b.is_ascii_hexdigit());
    (stamp_ok && id_ok).then_some((stamp, id))
}

/// An old backup pair of ours, ordered newest first by `age`
/// (file-name stamp, manifest mtime, uuid).
struct Candidate {
    age: (String, SystemTime, String),
    manifest_path: PathBuf,
    db: PathBuf,
    manifest: Manifest,
}

fn is_regular_file(path: &Path) -> bool {
    fs::symlink_metadata(path).is_ok_and(|m| m.file_type().is_file())
}

/// Remove the oldest backups with `reason` beyond `keep`. `current` (the
/// manifest just written) is never removed and counts as one of `keep`.
/// Age is the stamp in the file name, then the manifest's mtime — never
/// manifest content. A copy is deleted only when it is the regular file
/// the manifest names next to its manifest and its sha256 and size match;
/// otherwise the set is reported under `skipped` and left alone. Record
/// copies go before the core copy: a manifest without its copies is
/// inert, a copy without its manifest is never pruned again.
fn prune(dir: &Path, reason: &str, keep: usize, current: &Path) -> Result<Pruned> {
    let mut found: Vec<Candidate> = Vec::new();
    for entry in fs::read_dir(dir)?.flatten() {
        let name = entry.file_name().to_string_lossy().into_owned();
        let Some(stem) = name.strip_suffix(".manifest.json") else {
            continue;
        };
        let Some((stamp, id)) = backup_stem_parts(stem, reason) else {
            continue;
        };
        let path = entry.path();
        if path == current || !is_regular_file(&path) {
            continue;
        }
        let Ok(bytes) = fs::read(&path) else {
            continue;
        };
        let Ok(manifest) = serde_json::from_slice::<Manifest>(&bytes) else {
            continue;
        };
        if manifest.format != FORMAT
            || manifest.kind != Kind::Backup
            || manifest.reason != reason
            || manifest.db_file != format!("{stem}.sqlite3")
        {
            continue;
        }
        let mtime = entry
            .metadata()
            .and_then(|m| m.modified())
            .unwrap_or(UNIX_EPOCH);
        let db = dir.join(&manifest.db_file);
        found.push(Candidate {
            age: (stamp.to_string(), mtime, id.to_string()),
            manifest_path: path,
            db,
            manifest,
        });
    }
    found.sort_by(|a, b| b.age.cmp(&a.age));
    let mut out = Pruned {
        removed: Vec::new(),
        skipped: Vec::new(),
    };
    for Candidate {
        manifest_path,
        db,
        manifest,
        ..
    } in found.into_iter().skip(keep.saturating_sub(1))
    {
        // Record copies first: every listed file must be the regular
        // file the manifest names with matching sha256/size, else the
        // whole set is left alone for inspection.
        let mut app_paths: Vec<PathBuf> = Vec::new();
        let mut app_skipped = false;
        for entry in &manifest.app_records {
            if !plain_file_name(&entry.db_file) {
                out.skipped.push(
                    json!({"manifest": manifest_path, "db": dir.join(&entry.db_file),
                    "why": "the manifest names a record copy that is not a plain file name"}),
                );
                app_skipped = true;
                break;
            }
            let path = dir.join(&entry.db_file);
            match fs::symlink_metadata(&path) {
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
                Ok(meta) if meta.file_type().is_file() => {
                    let matches = hash_file(&path)
                        .is_ok_and(|(sha, size)| sha == entry.sha256 && size == entry.bytes);
                    if !matches {
                        out.skipped
                            .push(json!({"manifest": manifest_path, "db": path,
                            "why": "the record copy does not match its manifest (sha256/size)"}));
                        app_skipped = true;
                        break;
                    }
                    app_paths.push(path);
                }
                Ok(_) => {
                    out.skipped
                        .push(json!({"manifest": manifest_path, "db": path,
                        "why": "the record copy is not a regular file"}));
                    app_skipped = true;
                    break;
                }
                Err(e) => {
                    return Err(Error::internal(format!("pruning {}: {e}", path.display())));
                }
            }
        }
        if app_skipped {
            continue;
        }
        match fs::symlink_metadata(&db) {
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                // A manifest without its core copy is inert: drop it
                // with any matching record copies, so no copy is left
                // without its manifest.
                for path in &app_paths {
                    fs::remove_file(path)
                        .map_err(|e| Error::internal(format!("pruning {}: {e}", path.display())))?;
                    out.removed.push(path.clone());
                }
            }
            Ok(meta) if meta.file_type().is_file() => {
                let matches = hash_file(&db)
                    .is_ok_and(|(sha, size)| sha == manifest.sha256 && size == manifest.bytes);
                if !matches {
                    out.skipped.push(json!({"manifest": manifest_path, "db": db,
                        "why": "the copy does not match its manifest (sha256/size)"}));
                    continue;
                }
                // Record copies go first, then the core copy: a manifest
                // without its copies is inert, a copy without its
                // manifest is never pruned again.
                for path in &app_paths {
                    fs::remove_file(path)
                        .map_err(|e| Error::internal(format!("pruning {}: {e}", path.display())))?;
                    out.removed.push(path.clone());
                }
                fs::remove_file(&db)
                    .map_err(|e| Error::internal(format!("pruning {}: {e}", db.display())))?;
                out.removed.push(db);
            }
            Ok(_) => {
                out.skipped.push(json!({"manifest": manifest_path, "db": db,
                    "why": "the copy is not a regular file"}));
                continue;
            }
            Err(e) => {
                return Err(Error::internal(format!("pruning {}: {e}", db.display())));
            }
        }
        match fs::remove_file(&manifest_path) {
            Ok(()) => out.removed.push(manifest_path),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => {
                return Err(Error::internal(format!(
                    "pruning {}: {e}",
                    manifest_path.display()
                )))
            }
        }
    }
    Ok(out)
}

// ---------- verify ----------

/// Read a manifest and prove every copy it names: format, core schema no
/// newer than this binary, sha256/size, integrity, and the schema recorded
/// inside each copy. Each record entry additionally proves its
/// installation ID (filename grammar, manifest binding and the
/// `record_identity` row inside the copy) and its file schema. A missing,
/// truncated, corrupt, wrong-identity or mismatched copy refuses before
/// anything is activated. Core-only manifests (no `app_records` field)
/// verify with an empty record set.
pub fn verify(manifest_path: &Path) -> Result<(Manifest, PathBuf)> {
    let bytes = fs::read(manifest_path).map_err(|e| {
        Error::rejected(format!(
            "cannot read manifest {}: {e}",
            manifest_path.display()
        ))
    })?;
    let manifest: Manifest = serde_json::from_slice(&bytes).map_err(|e| {
        Error::rejected(format!(
            "{} is not a cadence backup manifest: {e}",
            manifest_path.display()
        ))
    })?;
    if manifest.format != FORMAT {
        return Err(Error::rejected(format!(
            "{} has format {:?}; this binary reads {FORMAT:?}",
            manifest_path.display(),
            manifest.format
        )));
    }
    newer_schema_refusal(manifest.schema_version)?;
    if !plain_file_name(&manifest.db_file) {
        return Err(Error::rejected(format!(
            "{} names db_file {:?}; it must be a plain file name next to the manifest",
            manifest_path.display(),
            manifest.db_file
        )));
    }
    let db = manifest_path
        .parent()
        .unwrap_or(Path::new("."))
        .join(&manifest.db_file);
    let (sha256, size) = hash_file(&db)?;
    if sha256 != manifest.sha256 || size != manifest.bytes {
        return Err(Error::rejected(format!(
            "{} does not match its manifest: sha256 {sha256} ({size} bytes), \
             manifest records {} ({} bytes)",
            db.display(),
            manifest.sha256,
            manifest.bytes
        )));
    }
    let (integrity, schema) = inspect(&db)?;
    require_ok(&db, &integrity)?;
    if schema != manifest.schema_version {
        return Err(Error::rejected(format!(
            "{} holds schema {schema}, its manifest records {}",
            db.display(),
            manifest.schema_version
        )));
    }
    verify_app_records(manifest_path, &manifest)?;
    Ok((manifest, db))
}

/// Prove every record copy a manifest names. Duplicate installation IDs
/// or file names, a non-identifier installation, a non-plain file name,
/// a sha/size mismatch, a failed integrity check, a schema newer than
/// this binary (or differing from the manifest entry), an identity row
/// that disagrees with the entry, a record entry lifted from another core
/// generation (`core_sha256` differs from the manifest's core hash), a
/// record entry outside the backup core copy's installation catalog, or a
/// recorded catalog that disagrees with that copy all refuse. The catalog
/// is read from the backup's own core copy — never trusted from the
/// manifest alone — so core from backup A with records from backup B
/// cannot pass. Errors name the installation ID or file name, never a
/// record body.
fn verify_app_records(manifest_path: &Path, manifest: &Manifest) -> Result<()> {
    use std::collections::BTreeSet;
    let dir = manifest_path.parent().unwrap_or(Path::new("."));
    // The catalog this backup's core copy carries. Every entry must be
    // a member; catalog installations without entries are allowed (see
    // `snapshot_app_records`: contexts predate the first record write).
    let catalog = core_installations(&dir.join(&manifest.db_file)).map_err(|e| {
        Error::rejected(format!(
            "{} core copy has no readable installation catalog: {e}",
            manifest_path.display()
        ))
    })?;
    if !manifest.app_installations.is_empty() && manifest.app_installations != catalog {
        return Err(Error::rejected(format!(
            "{} records an installation catalog that differs from its core copy",
            manifest_path.display()
        )));
    }
    let mut installs = BTreeSet::new();
    let mut files = BTreeSet::new();
    for entry in &manifest.app_records {
        if crate::proto::identifier(&entry.install_id, "installation ID").is_err() {
            return Err(Error::rejected(format!(
                "{} names an invalid installation {:?}",
                manifest_path.display(),
                entry.install_id
            )));
        }
        if !plain_file_name(&entry.db_file) {
            return Err(Error::rejected(format!(
                "{} names record db_file {:?}; it must be a plain file name next to the manifest",
                manifest_path.display(),
                entry.db_file
            )));
        }
        if !installs.insert(&entry.install_id) {
            return Err(Error::rejected(format!(
                "{} lists installation {:?} twice",
                manifest_path.display(),
                entry.install_id
            )));
        }
        if !files.insert(&entry.db_file) {
            return Err(Error::rejected(format!(
                "{} lists record file {:?} twice",
                manifest_path.display(),
                entry.db_file
            )));
        }
        if entry.db_file == manifest.db_file {
            return Err(Error::rejected(format!(
                "{} lists record file {:?} that collides with the core copy",
                manifest_path.display(),
                entry.db_file
            )));
        }
        let path = dir.join(&entry.db_file);
        let (sha256, size) = hash_file(&path).map_err(|e| {
            Error::rejected(format!(
                "cannot read record copy {} for installation {:?}: {e}",
                path.display(),
                entry.install_id
            ))
        })?;
        if sha256 != entry.sha256 || size != entry.bytes {
            return Err(Error::rejected(format!(
                "record copy {} for installation {:?} does not match its manifest: sha256 {sha256} ({size} bytes), manifest records {} ({} bytes)",
                path.display(),
                entry.install_id,
                entry.sha256,
                entry.bytes
            )));
        }
        let (integrity, file_schema, identity) = inspect_app_record(&path).map_err(|e| {
            Error::rejected(format!(
                "record copy {} for installation {:?} is corrupt or foreign: {e}",
                path.display(),
                entry.install_id
            ))
        })?;
        require_ok(&path, &integrity).map_err(|e| {
            Error::rejected(format!(
                "record copy {} for installation {:?}: {e}",
                path.display(),
                entry.install_id
            ))
        })?;
        if integrity != entry.integrity_check {
            return Err(Error::rejected(format!(
                "record copy {} for installation {:?} holds integrity {integrity:?}, its manifest records {:?}",
                path.display(),
                entry.install_id,
                entry.integrity_check
            )));
        }
        newer_record_schema_refusal(entry.file_schema)?;
        newer_record_schema_refusal(file_schema)?;
        if file_schema != entry.file_schema {
            return Err(Error::rejected(format!(
                "record copy {} for installation {:?} holds file schema {file_schema}, its manifest records {}",
                path.display(),
                entry.install_id,
                entry.file_schema
            )));
        }
        if identity != entry.install_id {
            return Err(Error::rejected(format!(
                "record copy {} identity differs from installation {:?}; restore the installation backup or remove the file after inspection",
                path.display(),
                entry.install_id
            )));
        }
        if entry.core_sha256 != manifest.sha256 {
            return Err(Error::rejected(format!(
                "record entry for installation {:?} was taken with a different core snapshot; refusing a mixed-generation backup",
                entry.install_id
            )));
        }
        if !catalog.contains(&entry.install_id) {
            return Err(Error::rejected(format!(
                "record entry for installation {:?} has no installation in the backup core snapshot; refusing a mixed-generation backup",
                entry.install_id
            )));
        }
    }
    Ok(())
}

fn newer_schema_refusal(schema: i64) -> Result<()> {
    if schema > SCHEMA_VERSION {
        return Err(Error::rejected(format!(
            "backup schema {schema} is newer than this binary's schema {SCHEMA_VERSION}; \
             restore it with the cadence build that wrote it or a newer one"
        )));
    }
    Ok(())
}

// ---------- export ----------

/// Every repo checkout the store's path columns point into, with its
/// credential-free `origin`. Paths that no longer exist, or that are not
/// in a checkout with an origin, are skipped.
fn discover_repos(db: &Path) -> Result<Vec<Repo>> {
    let conn = crate::store::open_read_only(db)?;
    let mut values: Vec<String> = Vec::new();
    for (table, column) in PATH_COLUMNS {
        if !has_column(&conn, table, column)? {
            continue;
        }
        let mut stmt = conn.prepare(&format!(
            "SELECT DISTINCT {column} FROM {table} WHERE {column} IS NOT NULL"
        ))?;
        for value in stmt.query_map([], |r| r.get::<_, String>(0))? {
            values.push(value?);
        }
    }
    values.sort();
    values.dedup();
    let mut roots: BTreeMap<PathBuf, String> = BTreeMap::new();
    for value in values {
        let path = Path::new(&value);
        let dir = if path.is_dir() {
            path
        } else {
            match path.parent() {
                Some(parent) if parent.is_dir() => parent,
                _ => continue,
            }
        };
        let Ok(dir) = dir.canonicalize() else {
            continue;
        };
        if roots.keys().any(|root| dir.starts_with(root)) {
            continue;
        }
        let Some(root) = repo_root(&dir) else {
            continue;
        };
        if roots.contains_key(&root) {
            continue;
        }
        if let Some(remote) = crate::origin::url(&root).filter(|u| !u.is_empty()) {
            roots.insert(root, strip_credentials(&remote));
        }
    }
    Ok(roots
        .into_iter()
        .map(|(path, remote)| Repo {
            path: path.to_string_lossy().into_owned(),
            remote,
        })
        .collect())
}

fn git(dir: &Path, args: &[&str]) -> Option<String> {
    let out = crate::reaper::spawn(
        Command::new("git")
            .arg("-C")
            .arg(dir)
            .args(args)
            .env("GIT_TERMINAL_PROMPT", "0")
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::null()),
    )
    .ok()?
    .wait_with_output()
    .ok()?;
    if !out.status.success() {
        return None;
    }
    let text = String::from_utf8_lossy(&out.stdout).trim().to_string();
    (!text.is_empty()).then_some(text)
}

/// The main checkout a path belongs to: a linked worktree resolves to the
/// checkout that owns its object store.
fn repo_root(dir: &Path) -> Option<PathBuf> {
    let common = git(
        dir,
        &["rev-parse", "--path-format=absolute", "--git-common-dir"],
    )?;
    let common = PathBuf::from(common);
    if common.file_name()? != ".git" {
        return None;
    }
    common.parent()?.canonicalize().ok()
}

/// A remote URL without userinfo: `https://user:token@host/p` becomes
/// `https://host/p`. The scp form (`git@host:p`) has no secret to strip.
pub fn strip_credentials(url: &str) -> String {
    let url = url.trim();
    let Some((scheme, rest)) = url.split_once("://") else {
        return url.to_string();
    };
    let (authority, path) = rest.split_at(rest.find('/').unwrap_or(rest.len()));
    let host = authority
        .rsplit_once('@')
        .map_or(authority, |(_, host)| host);
    format!("{scheme}://{host}{path}")
}

/// The identity two remotes are compared by: lower-case `host/path` with
/// no scheme, user, port, trailing slash or `.git`. `https://github.com/o/r`,
/// `git@github.com:o/r.git` and `ssh://git@github.com:22/o/r` are the same.
pub fn remote_key(url: &str) -> String {
    let url = url.trim();
    let (host, path) = if let Some((_, rest)) = url.split_once("://") {
        let (authority, path) = rest.split_at(rest.find('/').unwrap_or(rest.len()));
        let host = authority
            .rsplit_once('@')
            .map_or(authority, |(_, host)| host);
        (host.split(':').next().unwrap_or(host), path)
    } else if let Some((left, path)) = url.split_once(':').filter(|(l, _)| !l.contains('/')) {
        (left.rsplit_once('@').map_or(left, |(_, host)| host), path)
    } else {
        ("", url)
    };
    let path = path.trim_matches('/');
    let path = path
        .strip_suffix(".git")
        .unwrap_or(path)
        .trim_end_matches('/');
    format!("{host}/{path}").to_ascii_lowercase()
}

// ---------- sqlite and file helpers ----------

/// Copy `src` into the new file `dst` with the online backup API, from a
/// read-only connection, then make `dst` a single rollback-journal file.
fn artifact_snapshot(src: &Path, output: &mut ArtifactDir, name: &std::ffi::OsStr) -> Result<()> {
    // Every derived name is reserved before SQLite can touch it. All data
    // writes address the held directory; no prospective-name cleanup.
    drop(output.create(name)?);
    output.sqlite_sidecars(name)?;
    let dst = output.file_path(name)?;
    snapshot_reserved(src, &dst)
}
fn snapshot_reserved(src: &Path, dst: &Path) -> Result<()> {
    let from = crate::store::open_read_only(src)
        .map_err(|e| Error::rejected(format!("cannot open {} read-only: {e}", src.display())))?;
    let mut to = Connection::open(dst)?;
    {
        // -1: every page in one step, so the copy is one read snapshot
        // and a concurrent write cannot restart it. A WAL reader does not
        // block the writer. Busy/locked steps retry, bounded.
        use rusqlite::backup::StepResult;
        let backup = Backup::new(&from, &mut to)?;
        let deadline = std::time::Instant::now() + SNAPSHOT_TIMEOUT;
        loop {
            match backup.step(-1)? {
                StepResult::Done => break,
                _ if std::time::Instant::now() >= deadline => {
                    return Err(Error::rejected(format!(
                        "online backup of {} did not finish within {}s (store busy)",
                        src.display(),
                        SNAPSHOT_TIMEOUT.as_secs()
                    )));
                }
                _ => std::thread::sleep(Duration::from_millis(50)),
            }
        }
    }
    drop(from);
    to.pragma_update(None, "journal_mode", "DELETE")?;
    to.close().map_err(|(_, e)| e)?;
    sync_file(dst)
}

/// `(integrity_check, schema_version)` of a store file, read-only.
fn inspect(db: &Path) -> Result<(String, i64)> {
    let conn = crate::store::open_read_only(db)
        .map_err(|e| Error::rejected(format!("cannot open {}: {e}", db.display())))?;
    let integrity: Vec<String> = conn
        .prepare("PRAGMA integrity_check")?
        .query_map([], |r| r.get(0))?
        .collect::<rusqlite::Result<_>>()?;
    let schema: i64 = conn
        .query_row("SELECT version FROM schema_version", [], |r| r.get(0))
        .map_err(|e| {
            Error::rejected(format!(
                "{} is not a cadence store (schema_version: {e})",
                db.display()
            ))
        })?;
    Ok((integrity.join("; "), schema))
}

fn require_ok(db: &Path, integrity: &str) -> Result<()> {
    if integrity != "ok" {
        return Err(Error::rejected(format!(
            "{} failed PRAGMA integrity_check: {integrity}",
            db.display()
        )));
    }
    Ok(())
}

fn has_column(conn: &Connection, table: &str, column: &str) -> Result<bool> {
    let mut stmt = conn.prepare(&format!("PRAGMA table_info({})", quote_ident(table)))?;
    let names: Vec<String> = stmt
        .query_map([], |r| r.get::<_, String>(1))?
        .collect::<rusqlite::Result<_>>()?;
    Ok(names.iter().any(|name| name == column))
}

fn quote_ident(name: &str) -> String {
    format!("\"{}\"", name.replace('"', "\"\""))
}

fn hash_file(path: &Path) -> Result<(String, u64)> {
    let mut file = File::open(path)
        .map_err(|e| Error::rejected(format!("cannot read {}: {e}", path.display())))?;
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

/// Owner-only data and final name, both exclusive in the admitted namespace.
fn artifact_write(output: &mut ArtifactDir, name: &std::ffi::OsStr, bytes: &[u8]) -> Result<()> {
    use std::io::Write;
    let mut temp = name.to_os_string();
    temp.push(".partial");
    let mut file = output.create(&temp)?;
    file.write_all(bytes)?;
    file.sync_all()?;
    drop(file);
    output.publish(&temp, name)
}
#[cfg(test)]
fn write_private(path: &Path, bytes: &[u8]) -> Result<()> {
    let mut output = ArtifactDir::open(
        path.parent()
            .ok_or_else(|| Error::rejected("artifact parent unavailable"))?,
        false,
    )?;
    artifact_write(
        &mut output,
        path.file_name()
            .ok_or_else(|| Error::rejected("artifact name unavailable"))?,
        bytes,
    )?;
    output.commit()
}

fn copy_private(src: &Path, dst: &Path) -> Result<()> {
    let mut from = File::open(src)?;
    let mut to = OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(dst)?;
    std::io::copy(&mut from, &mut to)?;
    Ok(())
}

fn ensure_private_dir(dir: &Path) -> Result<()> {
    if !dir.is_dir() {
        fs::DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(dir)?;
    }
    Ok(())
}

fn sync_file(path: &Path) -> Result<()> {
    File::open(path)?.sync_all()?;
    Ok(())
}

/// Best effort: persist a rename in `dir`.
fn sync_dir(dir: &Path) {
    if let Ok(dir) = File::open(dir) {
        let _ = dir.sync_all();
    }
}

fn sidecar(path: &Path, suffix: &str) -> PathBuf {
    let mut name = path.as_os_str().to_owned();
    name.push(suffix);
    PathBuf::from(name)
}

fn plain_file_name(name: &str) -> bool {
    !name.is_empty() && !name.starts_with('.') && !name.contains('/') && !name.contains('\0')
}

fn validate_reason(reason: &str) -> Result<()> {
    let ok = !reason.is_empty()
        && reason.len() <= 32
        && reason
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-');
    if !ok {
        return Err(Error::rejected(format!(
            "--reason {reason:?}: use 1-32 characters of a-z, 0-9 and '-'"
        )));
    }
    Ok(())
}

fn versions() -> Versions {
    Versions {
        cadence: format!(
            "{}+{}",
            env!("CARGO_PKG_VERSION"),
            crate::build_info::BUILD_COMMIT
        ),
        binary_schema: SCHEMA_VERSION,
        sqlite: rusqlite::version().to_string(),
    }
}

fn epoch_now() -> f64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs_f64()
}
