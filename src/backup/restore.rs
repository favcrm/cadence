use super::*;
use std::os::unix::io::AsRawFd;

#[derive(Default)]
pub struct RestoreOptions {
    /// Replace an existing store (after a verified pre-restore backup).
    pub force: bool,
    /// Checkouts on this host; each is matched to a recorded repo by its
    /// `origin` remote.
    pub repos: Vec<PathBuf>,
}

pub(super) struct Mapping {
    pub(super) remote: String,
    pub(super) from: String,
    pub(super) to: String,
}

/// Restore a backup (its manifest) or an export bundle (its directory)
/// into `state_dir`.
///
/// Core and record copies are jointly verified before anything is
/// activated; record copies are then staged to `app-records/` partials,
/// re-verified (sha, integrity, file schema, identity), and installed
/// without ever deleting the file being replaced first. A manifest with
/// no `app_records` restores core-only and leaves existing record files
/// alone. A manifest with record entries refuses without `--force` when
/// the target already holds a store or any of the listed record files, so
/// a wrong-identity, stale, truncated or mismatched snapshot never
/// overwrites a healthy current file. With `--force`, the existing store
/// (core plus record files) is backed up first; if activation then fails
/// midway, the verified pre-restore backup is the recovery path and any
/// `.replaced-*` asides refuse the next restore and daemon start.
pub fn restore(source: &Path, state_dir: &Path, opts: &RestoreOptions) -> Result<Value> {
    let manifest_path = if source.is_dir() {
        source.join(BUNDLE_MANIFEST)
    } else {
        source.to_path_buf()
    };
    let (manifest, src_db) = verify(&manifest_path)?;
    let manifest_dir = manifest_path
        .parent()
        .unwrap_or(Path::new("."))
        .to_path_buf();
    // Export bundles never carry record files; a backup manifest with
    // record entries restored from its own directory does.
    if source.is_dir() && !manifest.app_records.is_empty() {
        return Err(Error::rejected(format!(
            "{} is an export bundle and cannot carry record files",
            source.display()
        )));
    }
    let (mappings, unmapped) = plan_remap(&manifest.repos, &opts.repos)?;
    ensure_private_dir(state_dir)?;
    let _lock = lock_state_dir(state_dir)?;
    let leftovers = interrupted_restore_leftovers(state_dir);
    if !leftovers.is_empty() {
        let mut msg = format!(
            "an earlier restore into {} was interrupted: {} may hold the previous store. \
             Refusing to restore over it. Inspect them, move the store back to \
             cadence.sqlite3 (and its -wal/-shm) or each record file back to \
             app-records/<install_id>.sqlite3 (and its -wal/-shm) or somewhere safe, then retry",
            state_dir.display(),
            leftovers
                .iter()
                .map(|p| p.display().to_string())
                .collect::<Vec<_>>()
                .join(", ")
        );
        if leftovers.iter().any(|p| {
            p.file_name()
                .unwrap_or_default()
                .to_string_lossy()
                .contains(".orphaned-")
        }) {
            msg += " Quarantined new files from a failed activation (*.orphaned-*) are not previous files: remove them after inspection, never move them back.";
        }
        return Err(Error::rejected(msg));
    }
    let live = db_file(state_dir);
    let wal = sidecar(&live, "-wal");
    // Existing record files for the installations this manifest lists.
    // Unlisted files are left alone — they may belong to installations
    // the snapshot predates, and user data is never deleted here.
    let mut existing_records: Vec<(String, PathBuf)> = Vec::new();
    for entry in &manifest.app_records {
        let dest = crate::store::app_records::record_db_path(state_dir, &entry.install_id)?;
        if dest.exists()
            || fs::symlink_metadata(sidecar(&dest, "-wal")).is_ok()
            || fs::symlink_metadata(sidecar(&dest, "-shm")).is_ok()
        {
            existing_records.push((entry.install_id.clone(), dest));
        }
    }
    // A target whose record files exist but whose core store is gone
    // cannot take the pre-restore backup below (which needs the core
    // DB): refuse even with --force so nothing is overwritten without a
    // backup. The operator moves the record files aside after inspection.
    if !manifest.app_records.is_empty() && !live.exists() && !existing_records.is_empty() {
        return Err(Error::rejected(format!(
            "{} holds record files but no cadence database; refusing to replace them without a pre-restore backup. Move app-records/ aside after inspection, then retry",
            state_dir.display()
        )));
    }
    let mut pre_restore = None;
    if live.exists() || wal.exists() || !existing_records.is_empty() {
        if !opts.force {
            return Err(Error::rejected(format!(
                "{} already holds a cadence database or record files; refusing to replace them. \
                 Pass --force to replace them: a verified pre-restore backup is \
                 taken into {} first",
                state_dir.display(),
                default_dir(state_dir).display()
            )));
        }
        if live.exists() {
            let taken = backup(
                state_dir,
                &default_dir(state_dir),
                DEFAULT_KEEP,
                PRE_RESTORE,
            )?;
            pre_restore = Some(taken["manifest"].clone());
        }
    }
    // Phase 1: stage the core copy. No target file is touched: the copy
    // is hashed, remapped and integrity-checked as a partial.
    let partial = state_dir.join(format!(".{BUNDLE_DB}.restore-partial"));
    let _ = fs::remove_file(&partial);
    let rows = (|| -> Result<Vec<usize>> {
        copy_private(&src_db, &partial)?;
        let (sha256, _) = hash_file(&partial)?;
        if sha256 != manifest.sha256 {
            return Err(Error::rejected(format!(
                "{} changed while it was being restored",
                src_db.display()
            )));
        }
        let rows = apply_remap(&partial, &mappings)?;
        let (integrity, _) = inspect(&partial)?;
        require_ok(&partial, &integrity)?;
        sync_file(&partial)?;
        Ok(rows)
    })();
    let rows = match rows {
        Ok(rows) => rows,
        Err(error) => {
            let _ = fs::remove_file(&partial);
            return Err(error);
        }
    };
    // Phase 1b: the staged core's installation catalog must admit every
    // record entry — checked here, before any target mutation, against
    // the file that will actually activate (not just the manifest text).
    // `verify` already proved the backup dir's core copy; the staged
    // partial is hash-equal to it, and the per-entry `core_sha256`
    // binding plus this catalog check refuse core-from-A with records
    // from-B. Catalog installations without entries are allowed:
    // contexts predate the first record write.
    if !manifest.app_records.is_empty() {
        let staged_catalog = core_installations(&partial).map_err(|e| {
            let _ = fs::remove_file(&partial);
            Error::rejected(format!(
                "staged core copy has no readable installation catalog: {e}"
            ))
        })?;
        if !manifest.app_installations.is_empty() && manifest.app_installations != staged_catalog {
            let _ = fs::remove_file(&partial);
            return Err(Error::rejected(
                "backup manifest records an installation catalog that differs from its staged core copy; refusing a mixed-generation restore"
                    .to_string(),
            ));
        }
        for entry in &manifest.app_records {
            if entry.core_sha256 != manifest.sha256 {
                let _ = fs::remove_file(&partial);
                return Err(Error::rejected(format!(
                    "record entry for installation {:?} was taken with a different core snapshot; refusing a mixed-generation restore",
                    entry.install_id
                )));
            }
            if !staged_catalog.contains(&entry.install_id) {
                let _ = fs::remove_file(&partial);
                return Err(Error::rejected(format!(
                    "record entry for installation {:?} has no installation in the staged core snapshot; refusing a mixed-generation restore",
                    entry.install_id
                )));
            }
        }
    }
    // Phase 1c: stage every record copy. Every staged partial is
    // re-verified (sha, integrity, file schema, identity) before anything
    // activates; a failure here removes the staged partials and leaves
    // the target — core included — untouched.
    struct StagedRecord {
        install_id: String,
        partial: PathBuf,
        dest: PathBuf,
        sha256: String,
        bytes: u64,
        file_schema: i64,
    }
    let mut staged_records: Vec<StagedRecord> = Vec::new();
    // Owned sidecar paths: `sidecar(&live, ..)` would borrow temporaries.
    let live_wal = sidecar(&live, "-wal");
    let live_shm = sidecar(&live, "-shm");
    let records_dir = state_dir.join(crate::store::app_records::RECORDS_DIR);
    if !manifest.app_records.is_empty() {
        ensure_private_dir(&records_dir)?;
        for entry in &manifest.app_records {
            let src = manifest_dir.join(&entry.db_file);
            let dest = crate::store::app_records::record_db_path(state_dir, &entry.install_id)?;
            let app_partial = sidecar(&dest, ".restore-partial");
            let _ = fs::remove_file(&app_partial);
            let staged = (|| -> Result<StagedRecord> {
                copy_private(&src, &app_partial)?;
                let (sha256, size) = hash_file(&app_partial)?;
                if sha256 != entry.sha256 || size != entry.bytes {
                    return Err(Error::rejected(format!(
                        "record copy {} for installation {:?} changed while it was being restored",
                        src.display(),
                        entry.install_id
                    )));
                }
                let (integrity, file_schema, identity) =
                    inspect_app_record(&app_partial).map_err(|e| {
                        Error::rejected(format!(
                            "record copy {} for installation {:?} is corrupt or foreign: {e}",
                            src.display(),
                            entry.install_id
                        ))
                    })?;
                require_ok(&app_partial, &integrity)?;
                if file_schema != entry.file_schema || identity != entry.install_id {
                    return Err(Error::rejected(format!(
                        "record copy {} for installation {:?} mismatches its manifest",
                        src.display(),
                        entry.install_id
                    )));
                }
                newer_record_schema_refusal(file_schema)?;
                // Owner-only mode is a staged gate, not a post-activation
                // best effort: a failure here refuses before anything
                // activates, so a restored file can never stay too
                // permissive under a success. (Copies are created 0600,
                // so this only fires on genuine IO failures.)
                {
                    use std::os::unix::fs::PermissionsExt;
                    fs::set_permissions(&app_partial, fs::Permissions::from_mode(0o600))
                        .map_err(|e| {
                            Error::rejected(format!(
                                "record copy {} for installation {:?} could not be tightened to owner-only ({e}); refusing before activation",
                                src.display(),
                                entry.install_id
                            ))
                        })?;
                }
                sync_file(&app_partial)?;
                Ok(StagedRecord {
                    install_id: entry.install_id.clone(),
                    partial: app_partial.clone(),
                    dest,
                    sha256: entry.sha256.clone(),
                    bytes: entry.bytes,
                    file_schema: entry.file_schema,
                })
            })();
            match staged {
                Ok(staged) => staged_records.push(staged),
                Err(error) => {
                    let _ = fs::remove_file(&app_partial);
                    for staged in &staged_records {
                        let _ = fs::remove_file(&staged.partial);
                    }
                    let _ = fs::remove_file(&partial);
                    return Err(error);
                }
            }
        }
    }
    // Phase 2: activate the complete staged state at once. Core plus
    // every record file move aside first, then link in; any failure
    // renames every aside back, so a returned error never leaves a
    // partial replacement of a healthy target. Only a process crash
    // between the moves and the cleanup leaves asides behind — those
    // refuse the next restore and daemon start until recovered.
    let mut pairs: Vec<(PathBuf, PathBuf, Vec<PathBuf>)> = vec![(
        partial.clone(),
        live.clone(),
        vec![live.clone(), live_wal, live_shm],
    )];
    for staged in &staged_records {
        pairs.push((
            staged.partial.clone(),
            staged.dest.clone(),
            vec![
                staged.dest.clone(),
                sidecar(&staged.dest, "-wal"),
                sidecar(&staged.dest, "-shm"),
            ],
        ));
    }
    if let Err(error) = activate_all(&pairs) {
        let _ = fs::remove_file(&partial);
        for staged in &staged_records {
            let _ = fs::remove_file(&staged.partial);
        }
        return Err(error);
    }
    sync_dir(state_dir);
    let mut restored_records = Vec::new();
    if !staged_records.is_empty() {
        sync_dir(&records_dir);
        for staged in &staged_records {
            restored_records.push(json!({"install_id": staged.install_id, "db": staged.dest, "sha256": staged.sha256, "bytes": staged.bytes, "file_schema": staged.file_schema}));
        }
    }
    let mut remapped = Vec::new();
    let mut unchanged = Vec::new();
    for (mapping, rows) in mappings.iter().zip(rows) {
        let entry = json!({"remote": mapping.remote, "from": mapping.from,
                           "to": mapping.to, "rows": rows});
        if mapping.from == mapping.to {
            unchanged.push(entry);
        } else {
            remapped.push(entry);
        }
    }
    let mut out = json!({
        "restored": live,
        "from": manifest_path,
        "kind": manifest.kind,
        "schema_version": manifest.schema_version,
        "sha256": manifest.sha256,
        "remapped": remapped,
        "unchanged": unchanged,
        "unmapped": unmapped,
        "app_records": restored_records,
        "pre_restore_backup": pre_restore,
    });
    if manifest.schema_version < SCHEMA_VERSION {
        out["note"] = json!(format!(
            "schema {} is older than this binary's {SCHEMA_VERSION}: the daemon migrates it \
             only under a rollout lease with a backup receipt (`cadence rollout claim`, \
             `cadence rollout backup --path <copy outside the state dir>`)",
            manifest.schema_version
        ));
    }
    Ok(out)
}

/// Match each recorded repo to a checkout on this host by remote. A
/// `--repo` checkout wins. Otherwise the recorded path is kept when it is
/// still a checkout of the same remote. Anything else is unmapped and its
/// paths stay as written.
pub(super) fn plan_remap(
    recorded: &[Repo],
    candidates: &[PathBuf],
) -> Result<(Vec<Mapping>, Vec<Repo>)> {
    let mut by_key: BTreeMap<String, PathBuf> = BTreeMap::new();
    for candidate in candidates {
        let dir = candidate.canonicalize().map_err(|e| {
            Error::rejected(format!(
                "--repo {} is not a readable directory: {e}",
                candidate.display()
            ))
        })?;
        let root = repo_root(&dir).ok_or_else(|| {
            Error::rejected(format!(
                "--repo {} is not inside a git checkout",
                candidate.display()
            ))
        })?;
        let remote = crate::origin::url(&root)
            .filter(|u| !u.is_empty())
            .ok_or_else(|| {
                Error::rejected(format!(
                    "--repo {} has no origin remote to match by",
                    root.display()
                ))
            })?;
        let key = remote_key(&remote);
        if let Some(previous) = by_key.get(&key) {
            if previous != &root {
                return Err(Error::rejected(format!(
                    "--repo {} and {} are both checkouts of {key}; pass one",
                    previous.display(),
                    root.display()
                )));
            }
        }
        by_key.insert(key, root);
    }
    let mut mappings = Vec::new();
    let mut unmapped = Vec::new();
    for repo in recorded {
        let key = remote_key(&repo.remote);
        let to = by_key.get(&key).cloned().or_else(|| {
            let path = Path::new(&repo.path);
            let same = repo_root(path).as_deref() == Some(path)
                && crate::origin::url(path)
                    .filter(|u| !u.is_empty())
                    .map(|o| remote_key(&o))
                    .as_deref()
                    == Some(key.as_str());
            same.then(|| path.to_path_buf())
        });
        match to {
            Some(to) => mappings.push(Mapping {
                remote: repo.remote.clone(),
                from: repo.path.clone(),
                to: to.to_string_lossy().into_owned(),
            }),
            None => unmapped.push(repo.clone()),
        }
    }
    Ok((mappings, unmapped))
}

/// Rewrite every path column by its longest matching recorded root.
/// Returns the rows rewritten per mapping.
pub(super) fn apply_remap(db: &Path, mappings: &[Mapping]) -> Result<Vec<usize>> {
    let mut rows = vec![0usize; mappings.len()];
    if mappings.iter().all(|m| m.from == m.to) {
        return Ok(rows);
    }
    // CAD-1011: refuse to remap a durable-sealed/latch-carrying source.
    crate::store::preflight_writer_guard(db)?;
    let conn = Connection::open(db)?;
    let tx = rusqlite::Transaction::new_unchecked(&conn, rusqlite::TransactionBehavior::Immediate)?;
    crate::store::require_legacy_writer_tx(&tx)?;
    for (table, column) in PATH_COLUMNS {
        if !has_column(&tx, table, column)? {
            continue;
        }
        let values: Vec<(i64, String)> = tx
            .prepare(&format!(
                "SELECT rowid, {column} FROM {table} WHERE {column} IS NOT NULL"
            ))?
            .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?
            .collect::<rusqlite::Result<_>>()?;
        for (rowid, value) in values {
            let best = mappings
                .iter()
                .enumerate()
                .filter(|(_, m)| m.from != m.to && under(&value, &m.from))
                .max_by_key(|(_, m)| m.from.len());
            if let Some((i, mapping)) = best {
                let rewritten = format!("{}{}", mapping.to, &value[mapping.from.len()..]);
                tx.execute(
                    &format!("UPDATE {table} SET {column}=?1 WHERE rowid=?2"),
                    params![rewritten, rowid],
                )?;
                rows[i] += 1;
            }
        }
    }
    tx.commit()?;
    conn.close().map_err(|(_, e)| e)?;
    Ok(rows)
}

/// `path` is `root` or lies below it.
pub(super) fn under(path: &str, root: &str) -> bool {
    path == root
        || (path.starts_with(root) && (root.ends_with('/') || path[root.len()..].starts_with('/')))
}

/// Put `partial` at `live` without ever deleting the store it replaces
/// first. Each existing file in `old` (the store and its sidecars — a
/// stale `-wal` must never be replayed onto the restored file) is renamed
/// aside; the new file is then linked in with `hard_link`, which refuses
/// an existing target. On failure every aside file is renamed back. On
/// success the aside files are removed (`--force` took a verified
/// pre-restore backup before this point). Record files install the same
/// way, one installation at a time.
/// Files an interrupted `restore --force` left behind: the previous store
/// (or its sidecars) renamed aside as `cadence.sqlite3*.replaced-*` in the
/// state dir, or a previous record file renamed aside as
/// `app-records/*.sqlite3*.replaced-*` — plus quarantined new files a
/// failed activation could not unlink, `*.orphaned-*` (stray installs that
/// are not previous files: remove after inspection, never move back).
/// A restore refuses while any exist, and so does the daemon
/// ([`refuse_interrupted_restore`]).
pub fn interrupted_restore_leftovers(state_dir: &Path) -> Vec<PathBuf> {
    fn leftover(name: &str) -> bool {
        name.contains(".replaced-") || name.contains(".orphaned-")
    }
    let mut out: Vec<PathBuf> = fs::read_dir(state_dir)
        .into_iter()
        .flatten()
        .flatten()
        .filter(|e| {
            let name = e.file_name().to_string_lossy().into_owned();
            name.starts_with(BUNDLE_DB) && leftover(&name)
        })
        .map(|e| e.path())
        .collect();
    let records_dir = state_dir.join(crate::store::app_records::RECORDS_DIR);
    if let Ok(entries) = fs::read_dir(&records_dir) {
        out.extend(
            entries
                .flatten()
                .filter(|e| leftover(&e.file_name().to_string_lossy()))
                .map(|e| e.path()),
        );
    }
    out.sort();
    out
}

/// CAD-407: refuse to open the store while an interrupted restore's aside
/// files exist. The daemon checks this before anything opens or creates
/// `cadence.sqlite3`: a daemon started over them would build a fresh,
/// empty store next to the previous one. The error names every leftover
/// and the `mv` that recovers each case, or the steps in words when those
/// paths cannot be printed as safe commands. CAD-767: record-file asides in
/// `app-records/` refuse the same way — each is put back into its own
/// directory, never the state-dir root.
pub fn refuse_interrupted_restore(state_dir: &Path) -> Result<()> {
    let leftovers = interrupted_restore_leftovers(state_dir);
    if leftovers.is_empty() {
        return Ok(());
    }
    // Each command names these paths, so all of them must be printable. The restored
    // target has the leftover's own directory and a shorter name of the same file.
    let aside_dir = default_dir(state_dir);
    let printable = std::iter::once(aside_dir.as_path())
        .chain(leftovers.iter().map(PathBuf::as_path))
        .all(|p| path_arg(p).is_some());
    if !printable {
        return Err(Error::rejected(format!(
            "an interrupted restore left {} in {}; refusing to open the store there. These \
             paths cannot be printed as safe commands, so recover by hand. If {} exists and is \
             the store you restored, move these files out of the state dir. If it is not, move \
             it and its -wal/-shm out first, then rename each `.replaced-` file back to the name \
             before that suffix. Remove any `.orphaned-` file after inspection; those are not \
             previous files. Then start the daemon again",
            leftovers
                .iter()
                .map(|p| shown(p))
                .collect::<Vec<_>>()
                .join(", "),
            shown(state_dir),
            shown(&db_file(state_dir)),
        )));
    }
    // Unreachable after the check above, and harmless if that ever changes.
    let quote = |p: &Path| path_arg(p).unwrap_or_else(|| "VALUE_1".to_string());
    let is_orphan = |p: &&PathBuf| {
        p.file_name()
            .unwrap_or_default()
            .to_string_lossy()
            .contains(".orphaned-")
    };
    let (orphaned, replaced): (Vec<_>, Vec<_>) = leftovers.iter().partition(|p| is_orphan(p));
    let put_back = replaced
        .iter()
        .map(|aside| {
            let name = aside.file_name().unwrap_or_default().to_string_lossy();
            let original = name.split(".replaced-").next().unwrap_or_default();
            let parent = aside.parent().unwrap_or(state_dir);
            format!("mv {} {}", quote(aside), quote(&parent.join(original)))
        })
        .collect::<Vec<_>>()
        .join(" && ");
    let orphan_note = if orphaned.is_empty() {
        None
    } else {
        let rms = orphaned
            .iter()
            .map(|p| format!("rm {}", quote(p)))
            .collect::<Vec<_>>()
            .join(" && ");
        let scope = if replaced.is_empty() {
            "are present"
        } else {
            "are also present"
        };
        Some(format!(
            "Quarantined new files from a failed activation {scope}; remove them after inspection (they are not previous files, so do not move them back): {rms}"
        ))
    };
    let listed = leftovers
        .iter()
        .map(|p| shown(p))
        .collect::<Vec<_>>()
        .join(", ");
    let live = db_file(state_dir);
    let recovery = if live.exists() {
        let mut s = if put_back.is_empty() {
            format!(
                "{live} exists too. If it is not the store you restored (for \
                 example an empty store created after the interruption), move {live} and its \
                 -wal/-shm out of the state dir first",
                live = shown(&live),
            )
        } else {
            format!(
                "{live} exists too. If it is the store you restored, move the aside files \
                 out of the state dir: mkdir -p {dir} && mv {files} {dir}. If it is not (for \
                 example an empty store created after the interruption), move {live} and its \
                 -wal/-shm out of the state dir first, then put the previous store back: {put_back}",
                live = shown(&live),
                dir = quote(&aside_dir),
                files = leftovers
                    .iter()
                    .map(|p| quote(p))
                    .collect::<Vec<_>>()
                    .join(" "),
            )
        };
        if let Some(note) = &orphan_note {
            s += " ";
            s += note;
        }
        s
    } else if put_back.is_empty() {
        format!(
            "There is no previous store to put back. {}",
            orphan_note.expect("leftovers with neither asides nor markers")
        )
    } else {
        let mut s = format!("Put the previous store back: {put_back}");
        if let Some(note) = &orphan_note {
            s += " ";
            s += note;
        }
        s
    };
    Err(Error::rejected(format!(
        "an interrupted restore left {listed} in {}; refusing to open the store there. \
         {recovery}. Then start the daemon again",
        shown(state_dir)
    )))
}

/// Rename every aside file back, collecting the failures instead of
/// hiding them. Shared by [`put_back`] and link-phase rollback.
pub(super) fn rename_back(moved: &[(PathBuf, PathBuf)]) -> Vec<String> {
    moved
        .iter()
        .rev()
        .filter_map(|(from, aside)| {
            fs::rename(aside, from).err().map(|e| {
                format!(
                    "{} is still at {} ({e}); move it back by hand",
                    from.display(),
                    aside.display()
                )
            })
        })
        .collect()
}

/// The rollback verdict: success claims the put-back only when nothing
/// is stuck; anything stuck yields `ROLLBACK FAILED` naming every
/// affected path. The outcome is part of the error: a failed rollback
/// says where the previous store now is instead of claiming it was put
/// back.
pub(super) fn finish_rollback(failed: Vec<String>, what: String) -> Error {
    if failed.is_empty() {
        Error::internal(format!("{what}; the previous store was put back"))
    } else {
        Error::internal(format!(
            "{what}; ROLLBACK FAILED: {}. Do not start a daemon on this state dir \
             until the store is back in place",
            failed.join("; ")
        ))
    }
}

/// Rename every aside file back after a failed install. The outcome is
/// part of the error: a failed rollback says where the previous store now
/// is instead of claiming it was put back.
pub(super) fn put_back(moved: &[(PathBuf, PathBuf)], what: String) -> Error {
    finish_rollback(rename_back(moved), what)
}

/// Reverse a failed link phase: unlink every live path this activation
/// linked for a previously absent file (those have no aside to put
/// back), then rename every aside back. A new link whose removal fails
/// is first moved out of the live path under an `.orphaned-<tag>`
/// marker — picked up by [`interrupted_restore_leftovers`], with
/// remove-after-inspection recovery, so the daemon cannot silently open
/// the partial state; if that move also fails, the live path is reported
/// stuck. Never claims the previous state was put back when any unlink,
/// quarantine move or aside rename failed.
pub(super) fn rollback_links(
    linked: &[PathBuf],
    moved: &[(PathBuf, PathBuf)],
    what: String,
) -> Error {
    let tag = format!(
        "orphaned-{}-{}",
        crate::issue::time::basic(epoch_now() as i64),
        &uuid::Uuid::new_v4().simple().to_string()[..8]
    );
    let mut stuck: Vec<String> = Vec::new();
    for live in linked.iter().rev() {
        if moved.iter().any(|(from, _)| from == live) {
            continue;
        }
        if fs::remove_file(live).is_ok() {
            continue;
        }
        let marker = sidecar(live, &format!(".{tag}"));
        match fs::rename(live, &marker) {
            Ok(()) => stuck.push(format!(
                "newly installed {} could not be removed; it is quarantined at {} — remove {} after inspection",
                live.display(),
                marker.display(),
                marker.display()
            )),
            Err(e) => stuck.push(format!(
                "newly installed {} could not be removed ({e}) and left no recovery marker; remove {} after inspection",
                live.display(),
                live.display()
            )),
        }
    }
    let mut failed = stuck;
    failed.append(&mut rename_back(moved));
    finish_rollback(failed, what)
}

/// Single-pair [`activate_all`], kept for the focused no-clobber tests.
#[cfg(test)]
pub(super) fn install_no_clobber(partial: &Path, live: &Path, old: &[&Path]) -> Result<()> {
    activate_all(&[(
        partial.to_path_buf(),
        live.to_path_buf(),
        old.iter().map(|p| (*p).to_path_buf()).collect(),
    )])
}

/// Activate staged `pairs` — `(partial, live, olds)` — without ever
/// deleting a file being replaced first. Every existing file in every
/// `olds` (each live file and its `-wal`/`-shm` sidecars — a stale `-wal`
/// must never replay onto a restored file) is renamed aside under one
/// tag; every partial is then hard-linked into place, which refuses an
/// existing target; partials and asides are removed only after every
/// link succeeded, and any removal failure is returned as an error that
/// names the activated live state plus the leftover to clear by hand.
/// A link failure unlinks every live path this call created for a
/// previously absent file (quarantining under an `.orphaned-` marker
/// when removal itself fails) and renames every aside back via
/// [`rollback_links`] — so a returned error leaves the previous files
/// in place and no new live file behind, never a partial replacement
/// spanning core and record files. Callers stage and fully
/// verify every partial before calling: nothing here checks content.
/// A process crash mid-activation leaves `.replaced-*` asides behind,
/// which refuse the next restore and daemon start until the operator
/// recovers them (see [`interrupted_restore_leftovers`]).
pub(super) fn activate_all(pairs: &[(PathBuf, PathBuf, Vec<PathBuf>)]) -> Result<()> {
    let tag = format!(
        ".replaced-{}-{}",
        crate::issue::time::basic(epoch_now() as i64),
        &uuid::Uuid::new_v4().simple().to_string()[..8]
    );
    let mut moved: Vec<(PathBuf, PathBuf)> = Vec::new();
    for (_, _, olds) in pairs {
        for old in olds {
            if fs::symlink_metadata(old).is_err() {
                continue;
            }
            let aside = sidecar(old, &tag);
            if let Err(e) = fs::rename(old, &aside) {
                return Err(put_back(
                    &moved,
                    format!("could not move {} aside ({e})", old.display()),
                ));
            }
            moved.push((old.clone(), aside));
        }
    }
    let mut linked: Vec<PathBuf> = Vec::new();
    for (partial, live, _) in pairs {
        if let Err(e) = fs::hard_link(partial, live) {
            return Err(rollback_links(
                &linked,
                &moved,
                format!("could not install {} ({e})", live.display()),
            ));
        }
        linked.push(live.clone());
    }
    // Post-activation cleanup: staged partials, then previous-file
    // asides. A failure here is surfaced — never a quiet success — with
    // the activated state distinguished from recovery: the restored set
    // is live, the named staged/previous files remain for explicit
    // removal, and leftover asides keep refusing the next restore and
    // daemon start until recovered.
    for (partial, live, _) in pairs {
        if let Err(e) = fs::remove_file(partial) {
            return Err(Error::internal(format!(
                "activation completed: {} is live, but staged {} could not be removed ({e}); remove {} by hand",
                live.display(),
                partial.display(),
                partial.display()
            )));
        }
    }
    for (from, aside) in &moved {
        if let Err(e) = fs::remove_file(aside) {
            return Err(Error::internal(format!(
                "activation completed: the restored set is live, but previous-file aside {} (for {}) could not be removed ({e}); move it out of the state dir after verifying the live files, otherwise the next restore and daemon start will refuse",
                aside.display(),
                from.display()
            )));
        }
    }
    Ok(())
}

/// Hold the daemon singleton lock for the restore. A running daemon
/// holds it for its whole life, so failing to take it means one is up;
/// holding it means none can start mid-restore.
pub(super) fn lock_state_dir(state_dir: &Path) -> Result<File> {
    let path = state_dir.join("cadence.lock");
    // O_NOFOLLOW: a planted symlink must not redirect the lock (or its
    // creation) outside the state dir.
    let file = OpenOptions::new()
        .create(true)
        .write(true)
        .truncate(false)
        .mode(0o600)
        .custom_flags(libc::O_NOFOLLOW)
        .open(&path)
        .map_err(|e| {
            Error::rejected(format!(
                "cannot open {} ({e}); it must be a regular file, not a symlink",
                path.display()
            ))
        })?;
    let rc = unsafe { libc::flock(file.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) };
    if rc != 0 {
        return Err(Error::rejected(format!(
            "a cadence daemon is running on {} (it holds cadence.lock); \
             refusing to restore over it. Stop it with `cadence daemon stop` first",
            state_dir.display()
        )));
    }
    Ok(file)
}

// ---------- repos and remotes ----------
