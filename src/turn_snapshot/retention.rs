use std::fs::File;
use std::path::Path;

use super::{
    read_git_output, read_records, shadow_git, write_private_atomic, Error, Result,
    TurnSnapshotRecord,
};

const PENDING: &str = "prune.pending";

pub(super) fn mark_pending(store_dir: &Path) -> Result<()> {
    write_private_atomic(&store_dir.join(PENDING), b"")
}

pub(super) fn resume(store_dir: &Path, workdir: &Path, lock: &File) {
    let result = (|| {
        if !store_dir.join(PENDING).try_exists()? {
            return Ok(());
        }
        let records = read_records(&store_dir.join("snapshots.json"))?;
        compact(store_dir, workdir, lock, &records, true)
    })();
    report_failure(workdir, result);
}

pub(super) fn collect(
    store_dir: &Path,
    workdir: &Path,
    lock: &File,
    records: &[TurnSnapshotRecord],
) {
    report_failure(workdir, compact(store_dir, workdir, lock, records, false));
}

fn report_failure(workdir: &Path, result: Result<()>) {
    if let Err(error) = result {
        tracing::warn!(%error, workdir = %workdir.display(), "snapshot pruning failed; will retry when the store is opened for capture or Undo");
    }
}

fn clear_interrupted_git_locks(repo_dir: &Path) -> Result<()> {
    let head = std::fs::read_to_string(repo_dir.join("HEAD"))?;
    let mut locks = vec![
        repo_dir.join("HEAD.lock"),
        repo_dir.join("logs/HEAD.lock"),
        repo_dir.join("index.lock"),
        repo_dir.join("shallow.lock"),
        repo_dir.join("packed-refs.lock"),
        repo_dir.join("gc.pid.lock"),
    ];
    if let Some(target) = head.trim_end().strip_prefix("ref: ") {
        if !target.starts_with("refs/heads/")
            || !Path::new(target)
                .components()
                .all(|part| matches!(part, std::path::Component::Normal(_)))
        {
            return Err(Error::rejected("unexpected private snapshot HEAD ref"));
        }
        locks.push(repo_dir.join(format!("{target}.lock")));
        locks.push(repo_dir.join(format!("logs/{target}.lock")));
    }
    // The store lock also belongs to any surviving writer. Only a pending
    // private transaction can reach this recovery of its known Git locks.
    for path in locks {
        match std::fs::remove_file(path) {
            Ok(()) => {}
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => {}
            Err(err) => return Err(err.into()),
        }
    }
    Ok(())
}

/// Replace the shadow history with an anchor over the exact retained commits.
/// The caller has already persisted the trimmed index and holds the store lock.
fn compact(
    store_dir: &Path,
    workdir: &Path,
    lock: &File,
    records: &[TurnSnapshotRecord],
    recovering: bool,
) -> Result<()> {
    let repo_dir = &store_dir.join("repo.git");
    if !std::fs::symlink_metadata(repo_dir)?.is_dir() {
        return Err(Error::rejected(
            "shadow repository must be a real directory",
        ));
    }
    if recovering {
        clear_interrupted_git_locks(repo_dir)?;
    }
    let run = |args: &[&str]| {
        let mut cmd = shadow_git(repo_dir, workdir, args);
        // Private maintenance must not invoke inherited gc.recentObjectsHook
        // or honor user/system policy retaining otherwise unreachable data.
        cmd.env("GIT_CONFIG_NOSYSTEM", "1")
            .env("GIT_CONFIG_GLOBAL", "/dev/null");
        read_git_output(&mut cmd, args, Some(lock))
    };
    let mut roots: Vec<&str> = records
        .iter()
        .flat_map(|record| [record.before_sha.as_str(), record.after_sha.as_str()])
        .collect();
    if roots.iter().any(|sha| {
        !matches!(sha.len(), 40 | 64)
            || !sha
                .bytes()
                .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
    }) {
        return Err(Error::rejected("invalid full snapshot object ID"));
    }
    roots.sort_unstable();
    roots.dedup();

    let newest = records
        .last()
        .ok_or_else(|| Error::rejected("cannot compact an empty snapshot index"))?
        .after_sha
        .as_str();
    let tree = run(&["rev-parse", &format!("{newest}^{{tree}}")])?;
    let tree = std::str::from_utf8(&tree)
        .map_err(|_| Error::rejected("invalid shadow HEAD tree"))?
        .trim();
    let previous = run(&["rev-parse", "--verify", "HEAD"])?;
    let previous = std::str::from_utf8(&previous)
        .map_err(|_| Error::rejected("invalid shadow HEAD"))?
        .trim();
    if previous != newest {
        // Recovery can find an unrecorded after-image in the private index.
        run(&["read-tree", tree])?;
    }

    let mut args = vec!["commit-tree", tree];
    for root in &roots {
        args.extend(["-p", *root]);
    }
    args.extend(["-m", "cadence snapshot retention anchor"]);
    let anchor = run(&args)?;
    let anchor = std::str::from_utf8(&anchor)
        .map_err(|_| Error::rejected("invalid retention anchor"))?
        .trim();

    // Publish the roots before cutting their ancestry, so an interruption cannot
    // strand any retained snapshot even if an older shallow file is present.
    run(&["update-ref", "HEAD", anchor, previous])?;
    let mut shallow = roots.join("\n");
    shallow.push('\n');
    write_private_atomic(&repo_dir.join("shallow"), shallow.as_bytes())?;

    run(&[
        "reflog",
        "expire",
        "--expire=now",
        "--expire-unreachable=now",
        "--all",
    ])?;
    run(&[
        "-c",
        "gc.autoDetach=false",
        "-c",
        "gc.writeCommitGraph=false",
        "gc",
        "--no-keep-largest-pack",
        "--prune=now",
        "--quiet",
    ])?;
    std::fs::remove_file(store_dir.join(PENDING))?;
    File::open(store_dir)?.sync_all()?;
    Ok(())
}
