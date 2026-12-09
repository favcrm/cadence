//! Shadow-git per-turn worktree snapshots (`objects/info/alternates`).
//!
//! Captures pre- and post-turn worktree states in a private bare repository
//! under `<state_dir>/turn-snapshots/` without modifying the target repo's own
//! `.git`, index, or branches.

#![forbid(unsafe_code)]
#![cfg_attr(not(test), deny(clippy::wildcard_imports, clippy::unwrap_used))]

use std::ffi::OsStr;
use std::fs::{File, OpenOptions, TryLockError};
use std::io::Write;
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::{DirBuilderExt, MetadataExt, OpenOptionsExt, PermissionsExt};
use std::path::{Component, Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::{SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::error::{Error, Result};

mod retention;

#[cfg(test)]
mod retention_tests;

const MAX_FILE_BYTES: u64 = 1024 * 1024;
pub const DEFAULT_MAX_SNAPSHOTS: usize = 50;
const SNAPSHOT_STORE_BUSY: &str =
    "snapshot store is busy with another capture or worktree operation";
const EXCLUDE_PATTERNS: &[&str] = &[
    "node_modules/",
    "target/",
    ".venv/",
    "venv/",
    "__pycache__/",
    ".cadence/",
    "dist/",
    ".next/",
    "*.pyc",
    ".mypy_cache/",
    ".pytest_cache/",
    ".ruff_cache/",
    ".DS_Store",
];

/// Owns the private store lock from the pre-turn capture through recording the turn.
pub struct CapturedSnapshot {
    store_dir: PathBuf,
    workdir: PathBuf,
    requested_workdir: PathBuf,
    checkout: File,
    commit: SnapshotCommit,
    lock: File,
}

struct SnapshotCommit {
    sha: String,
    oversized_paths: Vec<PathBuf>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct TurnSnapshotRecord {
    pub message_id: String,
    pub alias: String,
    pub before_sha: String,
    pub after_sha: String,
    pub files_changed: usize,
    pub insertions: usize,
    pub deletions: usize,
    pub created_at: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    size_exclusions_changed: Option<bool>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct UndoOutcome {
    pub message_id: String,
    pub restored_files: usize,
    pub removed_files: usize,
}

fn ensure_private_dir(dir: &Path) -> Result<()> {
    if !dir.exists() {
        std::fs::DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(dir)?;
    }
    if std::fs::symlink_metadata(dir)?.file_type().is_symlink() {
        return Err(Error::rejected(format!(
            "snapshot path {} must not be a symlink",
            dir.display()
        )));
    }
    std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o700))?;
    Ok(())
}

fn write_private_atomic(path: &Path, bytes: &[u8]) -> Result<()> {
    let parent = path
        .parent()
        .ok_or_else(|| Error::rejected("snapshot path has no parent directory"))?;
    ensure_private_dir(parent)?;
    let tmp = parent.join(format!(".tmp-{}", uuid::Uuid::new_v4().simple()));
    let mut file = OpenOptions::new()
        .create_new(true)
        .write(true)
        .mode(0o600)
        .open(&tmp)?;
    file.write_all(bytes)?;
    file.sync_all()?;
    drop(file);
    std::fs::rename(&tmp, path)?;
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600))?;
    File::open(parent)?.sync_all()?;
    Ok(())
}

fn lock_store(store_dir: &Path) -> Result<File> {
    try_lock_store(store_dir)?.ok_or_else(|| Error::rejected(SNAPSHOT_STORE_BUSY))
}

fn try_lock_store(store_dir: &Path) -> Result<Option<File>> {
    let base = store_dir
        .parent()
        .ok_or_else(|| Error::rejected("snapshot store has no parent directory"))?;
    if !std::fs::symlink_metadata(base)?.is_dir() {
        return Err(Error::rejected("snapshot root must be a real directory"));
    }
    let lock = OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(false)
        .mode(0o600)
        .custom_flags(libc::O_NOFOLLOW)
        // Keep this inode beside the store, including after a checkout is removed.
        .open(store_dir.with_extension("lock"))?;
    match lock.try_lock() {
        Ok(()) => Ok(Some(lock)),
        Err(TryLockError::WouldBlock) => Ok(None),
        Err(TryLockError::Error(err)) => Err(err.into()),
    }
}

fn validate_workdir(workdir: &Path) -> Result<PathBuf> {
    let canon = std::fs::canonicalize(workdir).map_err(|_| {
        Error::rejected(format!(
            "snapshot workdir '{}' does not exist",
            workdir.display()
        ))
    })?;
    if !canon.is_dir() {
        return Err(Error::rejected(format!(
            "snapshot workdir '{}' is not a directory",
            canon.display()
        )));
    }
    if canon.parent().is_none() {
        return Err(Error::rejected(
            "turn snapshots are disabled at filesystem root '/'",
        ));
    }
    if let Some(home) = std::env::var_os("HOME").and_then(|h| std::fs::canonicalize(h).ok()) {
        if home == canon {
            return Err(Error::rejected(
                "turn snapshots are disabled directly in HOME",
            ));
        }
    }
    let out = crate::reaper::output(
        snapshot_git_command()
            .args(["-c", "core.fsmonitor=false", "-C"])
            .arg(&canon)
            .args(["rev-parse", "--is-inside-work-tree"]),
    )
    .map_err(|e| Error::rejected(format!("git failed probing workdir: {e}")))?;
    if !out.status.success() || String::from_utf8_lossy(&out.stdout).trim() != "true" {
        return Err(Error::rejected(format!(
            "snapshot workdir '{}' is not inside a git worktree",
            canon.display()
        )));
    }
    Ok(canon)
}

fn store_dir_for(state_dir: &Path, canon_workdir: &Path) -> PathBuf {
    let digest = Sha256::digest(canon_workdir.to_string_lossy().as_bytes());
    let key: String = digest.iter().take(8).map(|b| format!("{b:02x}")).collect();
    state_dir.join("turn-snapshots").join(key)
}

fn snapshot_git_command() -> Command {
    let mut cmd = Command::new("git");
    // A caller's Git context must not redirect shadow writes or GC into the real repository.
    for var in [
        "GIT_DIR",
        "GIT_COMMON_DIR",
        "GIT_WORK_TREE",
        "GIT_INDEX_FILE",
        "GIT_OBJECT_DIRECTORY",
        "GIT_ALTERNATE_OBJECT_DIRECTORIES",
        "GIT_QUARANTINE_PATH",
        "GIT_NAMESPACE",
        "GIT_SHALLOW_FILE",
        "GIT_CONFIG",
        "GIT_CONFIG_COUNT",
        "GIT_CONFIG_PARAMETERS",
    ] {
        cmd.env_remove(var);
    }
    cmd
}

fn shadow_git(repo_dir: &Path, canon_workdir: &Path, args: &[&str]) -> Command {
    let mut cmd = snapshot_git_command();
    // Read-only Git calls must not refresh the private index behind the writer fence.
    cmd.env("GIT_OPTIONAL_LOCKS", "0");
    cmd.args([
        "-c",
        "core.fsmonitor=false",
        "-c",
        "core.quotePath=false",
        "-c",
        "user.name=cadence-snapshot",
        "-c",
        "user.email=cadence-snapshot@localhost",
        "-c",
        "commit.gpgsign=false",
        "-c",
        "core.hooksPath=/dev/null",
        "-c",
        "core.fsync=committed,reference",
        "-c",
        "gc.auto=0",
        "-c",
        "maintenance.auto=false",
        "--literal-pathspecs",
        "--git-dir",
    ])
    .arg(repo_dir)
    .arg("--work-tree")
    .arg(canon_workdir)
    .args(args);
    cmd
}

fn spawn_locked_git(cmd: &mut Command, lock: &File) -> std::io::Result<Child> {
    // Git owns this descriptor until it exits, even if Cadence dies first.
    // None of the locked Git commands take input on stdin.
    cmd.stdin(lock.try_clone()?)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    let child = crate::reaper::spawn(cmd);
    cmd.stdin(Stdio::null());
    child
}

fn run_shadow_git(repo_dir: &Path, canon_workdir: &Path, args: &[&str]) -> Result<Vec<u8>> {
    read_git_output(&mut shadow_git(repo_dir, canon_workdir, args), args, None)
}

fn read_git_output(cmd: &mut Command, args: &[&str], lock: Option<&File>) -> Result<Vec<u8>> {
    let out = match lock {
        Some(lock) => spawn_locked_git(cmd, lock).and_then(Child::wait_with_output),
        None => crate::reaper::output(cmd),
    }
    .map_err(|e| Error::rejected(format!("shadow git failed: {e}")))?;
    if !out.status.success() {
        return Err(Error::rejected(format!(
            "shadow git {} failed: {}",
            args.join(" "),
            String::from_utf8_lossy(&out.stderr).trim()
        )));
    }
    Ok(out.stdout)
}

fn ensure_shadow_repo(store_dir: &Path, canon_workdir: &Path, lock: &File) -> Result<PathBuf> {
    let repo_dir = store_dir.join("repo.git");
    ensure_private_dir(&repo_dir)?;
    if !repo_dir.join("HEAD").exists() {
        let init_out = spawn_locked_git(
            snapshot_git_command()
                .args([
                    "-c",
                    "core.fsmonitor=false",
                    "init",
                    "--bare",
                    "--template=",
                ])
                .arg(&repo_dir),
            lock,
        )
        .and_then(Child::wait_with_output)
        .map_err(|e| Error::rejected(format!("failed to initialize shadow repo: {e}")))?;
        if !init_out.status.success() {
            return Err(Error::rejected(format!(
                "shadow git init failed: {}",
                String::from_utf8_lossy(&init_out.stderr).trim()
            )));
        }
        let common_out = crate::reaper::output(
            snapshot_git_command()
                .args(["-c", "core.fsmonitor=false", "-C"])
                .arg(canon_workdir)
                .args(["rev-parse", "--git-common-dir"]),
        );
        if let Ok(out) = common_out {
            if out.status.success() {
                let raw_common = String::from_utf8_lossy(&out.stdout).trim().to_string();
                let common_dir = if Path::new(&raw_common).is_absolute() {
                    PathBuf::from(raw_common)
                } else {
                    canon_workdir.join(raw_common)
                };
                if let Ok(canon_objects) = std::fs::canonicalize(common_dir.join("objects")) {
                    if canon_objects.is_dir() {
                        let info_dir = repo_dir.join("objects/info");
                        ensure_private_dir(&info_dir)?;
                        let alt_body = format!("{}\n", canon_objects.display());
                        write_private_atomic(&info_dir.join("alternates"), alt_body.as_bytes())?;
                    }
                }
            }
        }
        let exclude_dir = repo_dir.join("info");
        ensure_private_dir(&exclude_dir)?;
        let exclude_body = format!("{}\n", EXCLUDE_PATTERNS.join("\n"));
        write_private_atomic(&exclude_dir.join("exclude"), exclude_body.as_bytes())?;
    }
    Ok(repo_dir)
}

fn commit_snapshot(
    repo_dir: &Path,
    canon_workdir: &Path,
    lock: &File,
    commit_msg: &str,
) -> Result<SnapshotCommit> {
    let run = |args: &[&str]| {
        read_git_output(
            &mut shadow_git(repo_dir, canon_workdir, args),
            args,
            Some(lock),
        )
    };
    run(&["add", "-A"])?;
    let tracked = run_shadow_git(repo_dir, canon_workdir, &["ls-files", "-z"])?;
    let mut oversized_paths = Vec::new();
    for raw in tracked.split(|b| *b == 0).filter(|s| !s.is_empty()) {
        let rel = Path::new(OsStr::from_bytes(raw));
        let meta = std::fs::symlink_metadata(canon_workdir.join(rel))?;
        if meta.file_type().is_file() && meta.len() > MAX_FILE_BYTES {
            oversized_paths.push(rel.to_path_buf());
        }
    }
    let rm_args = ["rm", "--cached", "-q", "--ignore-unmatch", "-f", "--"];
    for chunk in oversized_paths.chunks(100) {
        let mut cmd = shadow_git(repo_dir, canon_workdir, &rm_args);
        cmd.args(chunk);
        read_git_output(&mut cmd, &rm_args, Some(lock))?;
    }
    run(&["commit", "--allow-empty", "-m", commit_msg])?;
    let sha_bytes = run_shadow_git(repo_dir, canon_workdir, &["rev-parse", "HEAD"])?;
    Ok(SnapshotCommit {
        sha: String::from_utf8_lossy(&sha_bytes).trim().to_string(),
        oversized_paths,
    })
}

fn read_records(index_path: &Path) -> Result<Vec<TurnSnapshotRecord>> {
    if !index_path.exists() {
        return Ok(Vec::new());
    }
    if std::fs::symlink_metadata(index_path)?
        .file_type()
        .is_symlink()
    {
        return Err(Error::rejected("snapshot index must not be a symlink"));
    }
    let bytes = std::fs::read(index_path)?;
    serde_json::from_slice(&bytes)
        .map_err(|e| Error::rejected(format!("corrupt snapshot index: {e}")))
}

fn parse_numstat(raw: &[u8]) -> (usize, usize, usize) {
    let mut files = 0usize;
    let mut insertions = 0usize;
    let mut deletions = 0usize;
    for line in String::from_utf8_lossy(raw).lines() {
        let mut parts = line.splitn(3, '\t');
        let (Some(ins), Some(del), Some(_path)) = (parts.next(), parts.next(), parts.next()) else {
            continue;
        };
        files += 1;
        insertions += ins.parse::<usize>().unwrap_or(0);
        deletions += del.parse::<usize>().unwrap_or(0);
    }
    (files, insertions, deletions)
}

fn safe_relative_path(canon_workdir: &Path, raw: &str) -> Result<PathBuf> {
    if raw.is_empty() {
        return Err(Error::rejected("empty snapshot path"));
    }
    let rel = Path::new(raw);
    for comp in rel.components() {
        match comp {
            Component::Normal(_) => {}
            _ => {
                return Err(Error::rejected(format!(
                    "unsafe path '{raw}' in turn snapshot"
                )));
            }
        }
    }
    let mut cur = canon_workdir.to_path_buf();
    for comp in rel.components() {
        cur.push(comp);
        if let Ok(meta) = std::fs::symlink_metadata(&cur) {
            if meta.file_type().is_symlink() {
                let target = std::fs::canonicalize(&cur).unwrap_or_else(|_| cur.clone());
                if !target.starts_with(canon_workdir) {
                    return Err(Error::rejected(format!("symlink '{raw}' escapes worktree")));
                }
            }
        }
    }
    Ok(canon_workdir.join(rel))
}

/// Capture a pre-turn snapshot commit in the shadow repo.
/// Contention defers the worker: its writes must not enter another turn's undo.
pub fn capture_before(
    state_dir: &Path,
    workdir: &Path,
    alias: &str,
    message_id: &str,
) -> Result<CapturedSnapshot> {
    let requested_workdir = workdir.to_path_buf();
    let workdir = validate_workdir(workdir)?;
    let checkout = File::open(&workdir)?;
    let store_dir = store_dir_for(state_dir, &workdir);
    ensure_private_dir(&state_dir.join("turn-snapshots"))?;
    let lock = try_lock_store(&store_dir)?
        .ok_or_else(|| Error::GateRefused(SNAPSHOT_STORE_BUSY.into()))?;
    ensure_private_dir(&store_dir)?;
    let repo_dir = ensure_shadow_repo(&store_dir, &workdir, &lock)?;
    retention::resume(&store_dir, &workdir, &lock);
    let commit = commit_snapshot(
        &repo_dir,
        &workdir,
        &lock,
        &format!("before:{alias}:{message_id}"),
    )?;
    Ok(CapturedSnapshot {
        store_dir,
        workdir,
        requested_workdir,
        checkout,
        commit,
        lock,
    })
}

/// Capture a post-turn snapshot commit and record diff stats in `snapshots.json`.
pub fn capture_after(
    before: CapturedSnapshot,
    alias: &str,
    message_id: &str,
) -> Result<TurnSnapshotRecord> {
    let resolved = validate_workdir(&before.requested_workdir)?;
    let captured = before.checkout.metadata()?;
    let current = std::fs::metadata(&resolved)?;
    if resolved != before.workdir
        || (captured.dev(), captured.ino()) != (current.dev(), current.ino())
    {
        return Err(Error::rejected(
            "snapshot worktree moved or was replaced after the before capture",
        ));
    }
    let repo_dir = before.store_dir.join("repo.git");
    let index_path = before.store_dir.join("snapshots.json");
    let after = commit_snapshot(
        &repo_dir,
        &before.workdir,
        &before.lock,
        &format!("after:{alias}:{message_id}"),
    )?;
    let stat_bytes = run_shadow_git(
        &repo_dir,
        &before.workdir,
        &[
            "diff",
            "--numstat",
            "--no-renames",
            &before.commit.sha,
            &after.sha,
        ],
    )?;
    let (files_changed, insertions, deletions) = parse_numstat(&stat_bytes);
    let created_at = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    let record = TurnSnapshotRecord {
        message_id: message_id.to_string(),
        alias: alias.to_string(),
        before_sha: before.commit.sha,
        after_sha: after.sha,
        files_changed,
        insertions,
        deletions,
        created_at,
        // `ls-files` returns index paths in order, so this compares the two sets.
        size_exclusions_changed: Some(before.commit.oversized_paths != after.oversized_paths),
    };
    let mut records = read_records(&index_path)?;
    records.push(record.clone());
    let expired = records.len().saturating_sub(DEFAULT_MAX_SNAPSHOTS);
    if expired > 0 {
        // Checkpoint before dropping records; recovery works on either side of the index write.
        retention::mark_pending(&before.store_dir)?;
        records.drain(..expired);
    }
    let body = serde_json::to_vec_pretty(&records)
        .map_err(|e| Error::rejected(format!("failed to encode snapshot index: {e}")))?;
    write_private_atomic(&index_path, &body)?;
    if expired > 0 {
        retention::collect(&before.store_dir, &before.workdir, &before.lock, &records);
    }
    Ok(record)
}
/// Remove the private shadow snapshot store for `workdir` while enforcing strict
/// containment under `<state_dir>/turn-snapshots/` and refusing symlinks.
pub fn remove_worktree_store(state_dir: &Path, workdir: &Path) -> Result<bool> {
    let base_dir = state_dir.join("turn-snapshots");
    match std::fs::symlink_metadata(&base_dir) {
        Ok(meta) if meta.file_type().is_symlink() => {
            return Err(Error::rejected(format!(
                "snapshot base {} must not be a symlink",
                base_dir.display()
            )));
        }
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => return Ok(false),
        Err(err) => return Err(err.into()),
        Ok(_) => {}
    }
    let resolved = std::fs::canonicalize(workdir).unwrap_or_else(|_| workdir.to_path_buf());
    let mut removed = false;
    for candidate in [&resolved, workdir] {
        let store_dir = store_dir_for(state_dir, candidate);
        if store_dir.parent() != Some(base_dir.as_path()) {
            return Err(Error::rejected(
                "snapshot store path escapes turn-snapshots root",
            ));
        }
        let _lock = lock_store(&store_dir)?;
        match std::fs::symlink_metadata(&store_dir) {
            Ok(meta) if meta.file_type().is_symlink() => {
                return Err(Error::rejected(format!(
                    "snapshot store {} must not be a symlink",
                    store_dir.display()
                )));
            }
            Ok(_) => {
                std::fs::remove_dir_all(&store_dir)?;
                removed = true;
            }
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => {}
            Err(err) => return Err(err.into()),
        }
    }
    Ok(removed)
}

/// Validate a 7..=40 hex git commit SHA without leading `-`.
pub fn validate_git_sha(raw: &str) -> Result<&str> {
    if (7..=40).contains(&raw.len())
        && !raw.starts_with('-')
        && raw.bytes().all(|b| b.is_ascii_hexdigit())
    {
        Ok(raw)
    } else {
        Err(Error::rejected(format!(
            "invalid snapshot commit SHA '{raw}'"
        )))
    }
}

/// List recorded turn snapshots for `workdir` (oldest to newest).
pub fn list(state_dir: &Path, workdir: &Path) -> Result<Vec<TurnSnapshotRecord>> {
    let canon = validate_workdir(workdir)?;
    let index_path = store_dir_for(state_dir, &canon).join("snapshots.json");
    read_records(&index_path)
}

fn resolve_record(
    state_dir: &Path,
    canon_workdir: &Path,
    selector: &str,
) -> Result<(PathBuf, TurnSnapshotRecord)> {
    let store_dir = store_dir_for(state_dir, canon_workdir);
    let repo_dir = store_dir.join("repo.git");
    let index_path = store_dir.join("snapshots.json");
    let records = read_records(&index_path)?;
    let found = if selector == "latest" {
        records.into_iter().last()
    } else {
        records.into_iter().rev().find(|r| r.message_id == selector)
    };
    let record = found.ok_or_else(|| no_snapshot(selector, canon_workdir))?;
    Ok((repo_dir, record))
}

fn no_snapshot(selector: &str, workdir: &Path) -> Error {
    Error::rejected(format!(
        "no turn snapshot matching '{selector}' for {}",
        workdir.display()
    ))
}

/// Return the unified diff for one recorded turn snapshot (`latest` or `message_id`).
pub fn diff(state_dir: &Path, workdir: &Path, selector: &str) -> Result<String> {
    let canon = validate_workdir(workdir)?;
    let (repo_dir, record) = resolve_record(state_dir, &canon, selector)?;
    let out = run_shadow_git(
        &repo_dir,
        &canon,
        &["diff", &record.before_sha, &record.after_sha],
    )?;
    Ok(String::from_utf8_lossy(&out).to_string())
}

/// Return unified diff between recorded snapshot SHAs or by `selector`/`to`.
pub fn diff_refs(state_dir: &Path, workdir: &Path, from: &str, to: Option<&str>) -> Result<String> {
    let canon = validate_workdir(workdir)?;
    let store_dir = store_dir_for(state_dir, &canon);
    let repo_dir = store_dir.join("repo.git");
    let records = read_records(&store_dir.join("snapshots.json"))?;
    if to.is_none() && (from == "latest" || records.iter().any(|r| r.message_id == from)) {
        return diff(state_dir, &canon, from);
    }
    let from_sha = validate_git_sha(from)?;
    let matched_from = records
        .iter()
        .rev()
        .find(|r| r.before_sha.starts_with(from_sha) || r.after_sha.starts_with(from_sha));
    let Some(from_rec) = matched_from else {
        return Err(Error::rejected(format!(
            "unknown snapshot commit '{from_sha}' for {}",
            canon.display()
        )));
    };
    let resolved_from = if from_rec.before_sha.starts_with(from_sha) {
        from_rec.before_sha.as_str()
    } else {
        from_rec.after_sha.as_str()
    };
    let resolved_to = match to {
        Some(raw_to) => {
            let to_sha = validate_git_sha(raw_to)?;
            let matched_to = records
                .iter()
                .rev()
                .find(|r| r.before_sha.starts_with(to_sha) || r.after_sha.starts_with(to_sha));
            let Some(to_rec) = matched_to else {
                return Err(Error::rejected(format!(
                    "unknown snapshot commit '{to_sha}' for {}",
                    canon.display()
                )));
            };
            if to_rec.after_sha.starts_with(to_sha) {
                to_rec.after_sha.as_str()
            } else {
                to_rec.before_sha.as_str()
            }
        }
        None => {
            if from_rec.after_sha.starts_with(from_sha) && from_rec.before_sha != from_rec.after_sha
            {
                return diff(state_dir, &canon, &from_rec.message_id);
            }
            from_rec.after_sha.as_str()
        }
    };
    let out = run_shadow_git(&repo_dir, &canon, &["diff", resolved_from, resolved_to])?;
    Ok(String::from_utf8_lossy(&out).to_string())
}

/// Undo by `message_id`, `"latest"`, or recorded snapshot SHA (`before_sha`/`after_sha`).
pub fn undo_by_target(
    state_dir: &Path,
    workdir: &Path,
    target: &str,
    force: bool,
) -> Result<UndoOutcome> {
    let canon = validate_workdir(workdir)?;
    if target == "latest" {
        return undo(state_dir, &canon, target, force);
    }
    let records = list(state_dir, &canon)?;
    if records.iter().any(|r| r.message_id == target) {
        return undo(state_dir, &canon, target, force);
    }
    let sha = validate_git_sha(target)?;
    let matched = records
        .into_iter()
        .rev()
        .find(|r| r.after_sha.starts_with(sha) || r.before_sha.starts_with(sha))
        .ok_or_else(|| {
            Error::rejected(format!(
                "no turn snapshot matching '{sha}' for {}",
                canon.display()
            ))
        })?;
    undo(state_dir, &canon, &matched.message_id, force)
}

/// Restore captured worktree changes. Refuses if the size exclusions changed
/// or were not recorded. `force` only bypasses the post-turn edit check.
pub fn undo(state_dir: &Path, workdir: &Path, selector: &str, force: bool) -> Result<UndoOutcome> {
    let canon = validate_workdir(workdir)?;
    let store_dir = store_dir_for(state_dir, &canon);
    if !state_dir.join("turn-snapshots").try_exists()? {
        return Err(no_snapshot(selector, &canon));
    }
    let lock = lock_store(&store_dir)?;
    match std::fs::symlink_metadata(&store_dir) {
        Ok(meta) if meta.is_dir() => {}
        Ok(_) => return Err(Error::rejected("snapshot store must be a real directory")),
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
            return Err(no_snapshot(selector, &canon));
        }
        Err(err) => return Err(err.into()),
    }
    let (repo_dir, record) = resolve_record(state_dir, &canon, selector)?;
    retention::resume(&store_dir, &canon, &lock);
    match record.size_exclusions_changed {
        Some(false) => {}
        Some(true) => {
            return Err(Error::rejected(
                "snapshot undo refused: the set of files excluded by the 1 MiB size limit changed during this turn; no files were changed",
            ));
        }
        None => {
            return Err(Error::rejected(
                "snapshot undo refused: this older snapshot lacks size exclusion information; no files were changed",
            ));
        }
    }
    let status_bytes = run_shadow_git(
        &repo_dir,
        &canon,
        &[
            "diff",
            "--name-status",
            "--no-renames",
            "-z",
            &record.before_sha,
            &record.after_sha,
        ],
    )?;

    let mut added: Vec<String> = Vec::new();
    let mut restore: Vec<String> = Vec::new();
    let mut parts = status_bytes.split(|b| *b == 0).filter(|s| !s.is_empty());
    while let Some(status_raw) = parts.next() {
        let Some(path_raw) = parts.next() else {
            break;
        };
        let status = String::from_utf8_lossy(status_raw);
        let rel = std::str::from_utf8(path_raw)
            .map_err(|_| Error::rejected("non-UTF8 path in turn snapshot"))?;
        safe_relative_path(&canon, rel)?;
        if status.starts_with('A') {
            added.push(rel.to_string());
        } else {
            restore.push(rel.to_string());
        }
    }

    let all_paths: Vec<&str> = added
        .iter()
        .chain(restore.iter())
        .map(String::as_str)
        .collect();
    if all_paths.is_empty() {
        return Ok(UndoOutcome {
            message_id: record.message_id,
            restored_files: 0,
            removed_files: 0,
        });
    }

    if !force {
        let mut cmd = shadow_git(
            &repo_dir,
            &canon,
            &["diff", "--name-only", "-z", &record.after_sha, "--"],
        );
        cmd.args(&all_paths);
        let out = crate::reaper::output(&mut cmd)
            .map_err(|e| Error::rejected(format!("shadow git conflict probe failed: {e}")))?;
        if !out.status.success() {
            return Err(Error::rejected(format!(
                "shadow git conflict probe failed: {}",
                String::from_utf8_lossy(&out.stderr).trim()
            )));
        }
        let conflicts: Vec<String> = out
            .stdout
            .split(|b| *b == 0)
            .filter(|s| !s.is_empty())
            .map(|s| String::from_utf8_lossy(s).to_string())
            .collect();
        if !conflicts.is_empty() {
            return Err(Error::rejected(format!(
                "snapshot undo conflict: {} changed after this turn (pass --force to overwrite)",
                conflicts.join(", ")
            )));
        }
    }

    let mut removed_files = 0usize;
    for rel in &added {
        let target = safe_relative_path(&canon, rel)?;
        match std::fs::remove_file(&target) {
            Ok(()) => removed_files += 1,
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => {}
            Err(err) => return Err(err.into()),
        }
    }

    let mut restored_files = 0usize;
    for chunk in restore.chunks(100) {
        let args = ["checkout", &record.before_sha, "--"];
        let mut cmd = shadow_git(&repo_dir, &canon, &args);
        cmd.args(chunk);
        read_git_output(&mut cmd, &args, Some(&lock))?;
        restored_files += chunk.len();
    }

    Ok(UndoOutcome {
        message_id: record.message_id,
        restored_files,
        removed_files,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    pub(super) fn init_real_repo(dir: &Path) {
        let run = |args: &[&str]| {
            let out = Command::new("git")
                .arg("-C")
                .arg(dir)
                .args(args)
                .output()
                .unwrap();
            assert!(
                out.status.success(),
                "git {:?} failed: {}",
                args,
                String::from_utf8_lossy(&out.stderr)
            );
        };
        run(&["init"]);
        run(&["config", "user.name", "Tester"]);
        run(&["config", "user.email", "tester@example.com"]);
        std::fs::write(dir.join("app.txt"), "v1\n").unwrap();
        run(&["add", "app.txt"]);
        run(&["commit", "-m", "init"]);
    }

    #[test]
    fn snapshots_capture_alternates_exclusions_diff_and_conflict_checked_undo() {
        let tmp = tempfile::tempdir().unwrap();
        let state = tmp.path().join("state");
        let repo = tmp.path().join("repo");
        std::fs::create_dir_all(&repo).unwrap();
        init_real_repo(&repo);

        // Exclusions: target/ and >1MiB files must stay out of shadow snapshots.
        std::fs::create_dir_all(repo.join("target")).unwrap();
        std::fs::write(repo.join("target/artifact.bin"), "ignored").unwrap();
        std::fs::write(
            repo.join("big[1].bin"),
            vec![b'x'; (MAX_FILE_BYTES as usize) + 64],
        )
        .unwrap();

        let real_head_before = String::from_utf8(
            Command::new("git")
                .args(["-C"])
                .arg(&repo)
                .args(["rev-parse", "HEAD"])
                .output()
                .unwrap()
                .stdout,
        )
        .unwrap();

        let before = capture_before(&state, &repo, "worker1", "msg-1").unwrap();
        std::fs::write(repo.join("app.txt"), "v1\nv2\n").unwrap();
        std::fs::write(repo.join("big1.bin"), "hello\n").unwrap();
        let rec = capture_after(before, "worker1", "msg-1").unwrap();
        assert_eq!(rec.files_changed, 2);
        assert_eq!(rec.insertions, 2);

        // Shadow repo must use alternates and never disturb the real repo's HEAD or status.
        let canon_repo = std::fs::canonicalize(&repo).unwrap();
        let alt = store_dir_for(&state, &canon_repo).join("repo.git/objects/info/alternates");
        assert!(alt.is_file(), "alternates must exist");
        let real_head_after = String::from_utf8(
            Command::new("git")
                .args(["-C"])
                .arg(&repo)
                .args(["rev-parse", "HEAD"])
                .output()
                .unwrap()
                .stdout,
        )
        .unwrap();
        assert_eq!(real_head_before, real_head_after);

        let patch = diff(&state, &repo, "latest").unwrap();
        assert!(patch.contains("app.txt"), "{patch}");
        assert!(patch.contains("big1.bin"), "{patch}");
        assert!(!patch.contains("target/artifact.bin"), "{patch}");
        assert!(!patch.contains("big[1].bin"), "{patch}");

        let listed = list(&state, &repo).unwrap();
        assert_eq!(listed.len(), 1);
        assert_eq!(listed[0].message_id, "msg-1");

        // Post-turn external edit triggers conflict refusal when force=false.
        std::fs::write(repo.join("app.txt"), "v1\nv2\nv3-post\n").unwrap();
        let err = undo(&state, &repo, "msg-1", false).unwrap_err();
        assert!(err.to_string().contains("conflict"), "{err}");
        assert!(
            repo.join("big1.bin").exists(),
            "conflict leaves files untouched"
        );

        // force=true restores modified file and removes turn-added file.
        let outcome = undo(&state, &repo, "msg-1", true).unwrap();
        assert_eq!(outcome.restored_files, 1);
        assert_eq!(outcome.removed_files, 1);
        assert_eq!(
            std::fs::read_to_string(repo.join("app.txt")).unwrap(),
            "v1\n"
        );
        assert!(!repo.join("big1.bin").exists());
    }

    #[test]
    fn undo_leaves_worktree_untouched_when_paths_cross_the_size_limit() {
        let at_limit = vec![b'a'; MAX_FILE_BYTES as usize];
        let oversized = vec![b'b'; MAX_FILE_BYTES as usize + 1];
        for (before_bytes, after_bytes) in [(&oversized, &at_limit), (&at_limit, &oversized)] {
            let tmp = tempfile::tempdir().unwrap();
            let state = tmp.path().join("state");
            let repo = tmp.path().join("repo");
            std::fs::create_dir_all(&repo).unwrap();
            init_real_repo(&repo);

            let changing = repo.join("changing.bin");
            let added = repo.join("added.txt");
            std::fs::write(&changing, before_bytes).unwrap();
            let before = capture_before(&state, &repo, "worker", "crossing").unwrap();
            std::fs::write(&changing, after_bytes).unwrap();
            std::fs::write(&added, "also part of the turn\n").unwrap();
            capture_after(before, "worker", "crossing").unwrap();

            for force in [false, true] {
                let err = undo(&state, &repo, "latest", force).unwrap_err();
                assert!(err.to_string().contains("1 MiB size limit"), "{err}");
                assert_eq!(&std::fs::read(&changing).unwrap(), after_bytes);
                assert_eq!(
                    std::fs::read_to_string(&added).unwrap(),
                    "also part of the turn\n"
                );
            }
        }
    }

    #[test]
    fn legacy_snapshot_can_be_read_but_not_undone() {
        let tmp = tempfile::tempdir().unwrap();
        let state = tmp.path().join("state");
        let repo = tmp.path().join("repo");
        std::fs::create_dir_all(&repo).unwrap();
        init_real_repo(&repo);

        let app = repo.join("app.txt");
        let before = capture_before(&state, &repo, "worker", "old").unwrap();
        std::fs::write(&app, "v2\n").unwrap();
        let mut record = capture_after(before, "worker", "old").unwrap();
        record.size_exclusions_changed = None;
        let index = store_dir_for(&state, &repo.canonicalize().unwrap()).join("snapshots.json");
        std::fs::write(index, serde_json::to_vec(&[record]).unwrap()).unwrap();

        assert!(diff(&state, &repo, "old").unwrap().contains("+v2"));
        let err = undo(&state, &repo, "old", true).unwrap_err();
        assert!(err.to_string().contains("older snapshot"), "{err}");
        assert_eq!(std::fs::read_to_string(&app).unwrap(), "v2\n");
    }

    #[test]
    fn refuses_root_and_home_workdirs() {
        let tmp = tempfile::tempdir().unwrap();
        assert!(capture_before(tmp.path(), Path::new("/"), "w", "m").is_err());
        if let Some(home) = std::env::var_os("HOME") {
            assert!(capture_before(tmp.path(), Path::new(&home), "w", "m").is_err());
        }
    }

    #[test]
    fn diff_refs_validates_shas_and_undo_resolves_a_recorded_sha() {
        let tmp = tempfile::tempdir().unwrap();
        let state = tmp.path().join("state");
        let repo = tmp.path().join("repo");
        std::fs::create_dir_all(&repo).unwrap();
        init_real_repo(&repo);

        for i in 1..=4 {
            let msg = format!("m-{i}");
            let before = capture_before(&state, &repo, "w1", &msg).unwrap();
            std::fs::write(repo.join("app.txt"), format!("v{i}\n")).unwrap();
            capture_after(before, "w1", &msg).unwrap();
        }
        let records = list(&state, &repo).unwrap();

        // `diff_refs` accepts valid recorded SHAs and refuses flag-like/unknown SHAs.
        let patch = diff_refs(
            &state,
            &repo,
            &records[2].before_sha,
            Some(&records[3].after_sha),
        )
        .unwrap();
        assert!(patch.contains("app.txt"), "{patch}");
        assert!(diff_refs(&state, &repo, "--exec=id", None).is_err());
        assert!(diff_refs(&state, &repo, "deadbeef1234", None).is_err());

        // `undo_by_target` resolves by snapshot SHA.
        let outcome = undo_by_target(&state, &repo, &records[3].after_sha, false).unwrap();
        assert_eq!(outcome.message_id, "m-4");
        assert_eq!(
            std::fs::read_to_string(repo.join("app.txt")).unwrap(),
            "v3\n"
        );

        assert!(remove_worktree_store(&state, &repo).unwrap());
        assert!(!remove_worktree_store(&state, &repo).unwrap());
    }

    #[cfg(unix)]
    #[test]
    fn remove_worktree_store_refuses_symlinks_and_leaves_target_intact() {
        let tmp = tempfile::tempdir().unwrap();
        let state = tmp.path().join("state");
        let repo = tmp.path().join("repo");
        let outside = tmp.path().join("outside");
        std::fs::create_dir_all(&state).unwrap();
        std::fs::create_dir_all(&repo).unwrap();
        std::fs::create_dir_all(&outside).unwrap();
        let sentinel = outside.join("sentinel.txt");
        std::fs::write(&sentinel, "keep").unwrap();

        // Case A: symlinked turn-snapshots/ root must be refused without touching target.
        let root_snapshots = state.join("turn-snapshots");
        std::os::unix::fs::symlink(&outside, &root_snapshots).unwrap();
        let err = remove_worktree_store(&state, &repo).unwrap_err();
        assert!(err.to_string().contains("symlink"), "{err}");
        assert_eq!(std::fs::read_to_string(&sentinel).unwrap(), "keep");

        // Case B: symlinked per-worktree store entry must be refused without touching target.
        std::fs::remove_file(&root_snapshots).unwrap();
        std::fs::create_dir_all(&root_snapshots).unwrap();
        let canonical = std::fs::canonicalize(&repo).unwrap();
        let store_entry = store_dir_for(&state, &canonical);
        std::os::unix::fs::symlink(&outside, &store_entry).unwrap();
        let err = remove_worktree_store(&state, &repo).unwrap_err();
        assert!(err.to_string().contains("symlink"), "{err}");
        assert_eq!(std::fs::read_to_string(&sentinel).unwrap(), "keep");
    }
}
