//! `.cadence/wt/<name>` worktree helpers — `cadence devin --worktree`
//! mints agent checkouts and `cadence issue start` mints issue-bound
//! ones; both share the same layout (`<root>/.cadence/wt/<name>` on
//! `cadence/<name>`, owned by [`layout`]) and the `.cadence/` ignore
//! rule.

use std::path::{Path, PathBuf};

use crate::error::{Error, Result};
use crate::issue::{git, project};
use crate::proto;

mod hooks;
pub mod layout;
pub mod lifecycle;

pub use hooks::{install_pre_push_hook, setup_development, shared_target_dir, HOOKS_DIR};
pub(crate) use hooks::{lane_env_is_setups, record_lane_env};

/// Keep `.cadence/` out of a repo's index: append the entry to its
/// `.gitignore` when nothing already covers it.
pub fn ensure_cadence_ignored(root: &Path) -> Result<()> {
    let path = root.join(".gitignore");
    let existing = std::fs::read_to_string(&path).unwrap_or_default();
    let covered = existing.lines().any(|l| {
        matches!(
            l.trim(),
            ".cadence" | ".cadence/" | "/.cadence" | "/.cadence/"
        )
    });
    if !covered {
        use std::io::Write;
        let mut file = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(&path)?;
        writeln!(file, ".cadence/")?;
    }
    Ok(())
}

/// The main checkout root for `dir` — `--git-common-dir` maps linked
/// worktrees back to the same root, so `…/.cadence/wt/` always lands
/// under the primary checkout rather than nested inside a worktree.
pub fn main_root(dir: &Path) -> Result<PathBuf> {
    let (root, _) = project::repo_identity(dir).ok_or_else(|| {
        Error::rejected(format!(
            "'{}' is not inside a git repository",
            dir.display()
        ))
    })?;
    Ok(root)
}

/// Confirm that a development path is a canonical, registered worktree of
/// `root` and has the expected branch before an idempotent reuse.
#[doc(hidden)]
pub fn validate_registered_branch(root: &Path, lane: &Path, branch: &str) -> Result<()> {
    let meta = std::fs::symlink_metadata(lane)?;
    if !meta.is_dir() || meta.file_type().is_symlink() {
        return Err(Error::rejected(format!(
            "Worktree path {} is not a real directory — refusing reuse",
            lane.display()
        )));
    }
    let actual_path = lane.canonicalize()?;
    if actual_path.as_path() != lane {
        return Err(Error::rejected(format!(
            "Worktree path {} differs from its canonical identity — refusing reuse",
            lane.display()
        )));
    }
    let actual_root = main_root(&actual_path)?.canonicalize()?;
    if actual_root != root.canonicalize()? {
        return Err(Error::rejected(format!(
            "Worktree {} belongs to repo {}, not {} — refusing reuse",
            lane.display(),
            actual_root.display(),
            root.display()
        )));
    }
    let registered = git(root, &["worktree", "list", "--porcelain"])?;
    if !registered
        .lines()
        .any(|line| line == format!("worktree {}", actual_path.display()))
    {
        return Err(Error::rejected(format!(
            "Worktree {} is not registered by repo {} — refusing reuse",
            lane.display(),
            root.display()
        )));
    }
    if crate::issue::finish::git_branch(&actual_path)?.as_deref() != Some(branch) {
        return Err(Error::rejected(format!(
            "Worktree {} is not checked out on expected branch {} — refusing reuse",
            lane.display(),
            branch
        )));
    }
    Ok(())
}

/// `git worktree add <dir> [-b <branch>] <base>` — the bare plumbing;
/// existence and idempotency decisions are the caller's.
pub fn add(root: &Path, dir: &Path, branch: Option<&str>, base: &str) -> Result<()> {
    let target = dir.to_string_lossy().into_owned();
    let mut args = vec!["worktree", "add", &target];
    if let Some(branch) = branch {
        args.push("-b");
        args.push(branch);
    }
    args.push(base);
    git(root, &args)?;
    Ok(())
}

/// `git worktree add <root>/.cadence/wt/<name> -b cadence/<name>` — the
/// new checkout becomes the agent's cwd. Clean failures: no git repo
/// under `base`, a pre-existing worktree dir, or a branch collision.
pub fn create_worktree(base: &Path, name: &str) -> Result<PathBuf> {
    create_worktree_on(base, name, None)
}

/// Create a lane cut from an explicitly named base ref. `None` keeps the
/// historical resolution (configured integration ref, then the remote HEAD).
pub fn create_worktree_on(base: &Path, name: &str, base_ref: Option<&str>) -> Result<PathBuf> {
    proto::identifier(name, "Worktree name")?;
    let root = main_root(base)?;
    let dir = layout::worktree_dir(&root, name);
    let branch = layout::branch(name);
    let recovery = lifecycle::recoverable_record(
        &root,
        &dir,
        "development",
        "cadence agent worktree",
        Some(&branch),
        None,
    )?;
    let branch_exists = git(
        &root,
        &[
            "rev-parse",
            "--verify",
            "--quiet",
            &format!("refs/heads/{branch}"),
        ],
    )
    .is_ok();
    let actor = std::env::var("CADENCE_ALIAS").unwrap_or_else(|_| "operator".to_string());
    let (pinned_sha, owner) = if let Some(record) = &recovery {
        if record.owner != actor {
            return Err(Error::rejected(format!(
                "managed worktree {} is owned by '{}', not '{}'; inventory it before recovery",
                dir.display(),
                record.owner,
                actor
            )));
        }
        (record.pinned_sha.clone(), record.owner.clone())
    } else {
        if dir.exists() {
            return Err(Error::rejected(format!(
                "Worktree '{name}' already exists at {} — inventory it and explicitly adopt it before reuse",
                dir.display()
            )));
        }
        if branch_exists {
            return Err(Error::rejected(format!(
                "Branch '{branch}' already exists without matching lifecycle ownership — refusing reuse"
            )));
        }
        let resolved = crate::issue::start::resolve_base(&root, base_ref, None)?;
        if let Some(warning) = &resolved.warning {
            eprintln!("cadence: {warning}");
        }
        (resolved.sha, actor)
    };
    ensure_cadence_ignored(&root)?;
    // The recovery branches below add a checkout without `begin`; refuse a
    // symlinked destination parent before Git creates anything.
    lifecycle::validate_creation_parent(&root, &dir)?;
    if let Some(record) = recovery {
        if dir.exists() {
            validate_registered_branch(&root, &dir, &branch)?;
        } else if branch_exists {
            if let Err(e) = add(&root, &dir, None, &branch) {
                let _ = lifecycle::transition(&root, &dir, "setup-failed", Some(&e.to_string()));
                return Err(e);
            }
        } else if matches!(record.state.as_str(), "preparing" | "setup-failed") {
            let pinned = git(
                &root,
                &[
                    "rev-parse",
                    "--verify",
                    &format!("{}^{{commit}}", record.pinned_sha),
                ],
            )?;
            if pinned != record.pinned_sha {
                return Err(Error::rejected(format!(
                    "recorded base {} no longer resolves to the same commit",
                    record.pinned_sha
                )));
            }
            if let Err(e) = add(&root, &dir, Some(&branch), &pinned) {
                let _ = lifecycle::transition(&root, &dir, "setup-failed", Some(&e.to_string()));
                return Err(e);
            }
        } else {
            return Err(Error::rejected(format!(
                "managed worktree {} and branch {branch} are both missing; refusing to recreate active work",
                dir.display()
            )));
        }
        if let Err(e) = setup_development(&dir, &root, true)
            .and_then(|_| lifecycle::activate(&root, record.clone()))
        {
            let _ = lifecycle::transition(&root, &dir, "setup-failed", Some(&e.to_string()));
            return Err(e);
        }
        return Ok(dir);
    }

    let record = lifecycle::new_record(lifecycle::CheckoutSpec {
        repo: &root,
        purpose: "development",
        tool: "cadence agent worktree",
        owner: &owner,
        path: &dir,
        branch: Some(&branch),
        pinned_sha: &pinned_sha,
        issue: None,
    });
    lifecycle::begin(&root, record.clone())?;
    if let Err(e) = add(&root, &dir, Some(&branch), &pinned_sha) {
        let _ = lifecycle::transition(&root, &dir, "setup-failed", Some(&e.to_string()));
        return Err(Error::rejected(format!(
            "{e} — inspect lifecycle inventory before retrying the named checkout"
        )));
    }
    if let Err(e) =
        setup_development(&dir, &root, true).and_then(|_| lifecycle::activate(&root, record))
    {
        let _ = lifecycle::transition(&root, &dir, "setup-failed", Some(&e.to_string()));
        return Err(e);
    }
    Ok(dir)
}

/// The `debug/` children cargo fills with *hashed* names —
/// `<name>-<metadata>.<ext>` keyed by package id (which includes the
/// source path), features and profile — so two lanes' artifacts never
/// share a filename. These are the dirs a worktree symlinks into the
/// shared cache; cargo's build-lock files join them so concurrent
/// lanes queue on cargo's own locking. Everything else under `debug/` —
/// uplifted binaries, uplifted rlibs, `.d` files — is unhashed and
/// stays per-lane, which is what keeps one lane's `cargo test` from
/// exec'ing another lane's `debug/cadence`.
pub(crate) const SHARED_DEBUG_DIRS: [&str; 4] = ["deps", ".fingerprint", "build", "incremental"];
/// `examples/` is deliberately absent: cargo uplifts example binaries
/// to `debug/examples/<name>` *unhashed*, so sharing it hands one lane
/// another lane's example — the bug this farm exists to prevent. Any
/// link an older cadence planted is unlinked on sight.
pub(crate) const RETIRED_DEBUG_DIRS: [&str; 1] = ["examples"];
/// Cargo's build locks (all three exist on modern toolchains) are
/// shared too, so two lanes building at once serialise on cargo's own
/// locking rather than racing writes into the shared `deps/`.
pub(crate) const SHARED_DEBUG_FILES: [&str; 3] =
    [".cargo-lock", ".cargo-build-lock", ".cargo-artifact-lock"];

/// Should the project's worktrees share the dep cache?
/// `build: {target_dir: per-worktree}` in `project.yaml` opts a lane
/// back onto fully-private build output; anything else is rejected.
pub fn shared_deps_enabled(project: &project::Project) -> Result<bool> {
    match project.build.as_ref().and_then(|b| b.target_dir.as_deref()) {
        None | Some("shared") => Ok(true),
        Some("per-worktree") => Ok(false),
        Some(other) => Err(Error::rejected(format!(
            "[build] target_dir = \"{other}\" in {}'s project.yaml — \
             expected \"shared\" or \"per-worktree\"",
            project.key
        ))),
    }
}

/// `build.target-dir` from one cargo config file, resolved the way
/// cargo resolves it: relative values are relative to the directory
/// that contains `.cargo/`. `None` on a missing, unreadable or
/// target-dir-less file — a malformed config is the operator's
/// problem, not a reason to fail `issue start`.
fn config_target_dir(conf: &Path) -> Option<PathBuf> {
    let text = std::fs::read_to_string(conf).ok()?;
    let doc = toml::from_str::<toml::Table>(&text).ok()?;
    let dir = doc.get("build")?.get("target-dir")?.as_str()?;
    let dir = PathBuf::from(dir);
    Some(if dir.is_absolute() {
        dir
    } else {
        conf.parent()?.parent()?.join(dir)
    })
}

/// Where cargo will actually put this worktree's build output, per
/// cargo's own precedence: `CARGO_TARGET_DIR` first (it outranks
/// every config file; relative values are anchored to the worktree,
/// the only sane cwd-independent reading), then `.cargo/config.toml`
/// or legacy `.cargo/config` in the worktree and every ancestor up to
/// `/`, then `$CARGO_HOME/config.toml` (default `~/.cargo/config.toml`)
/// — first `build.target-dir` wins. An ancestor or home-level
/// redirect applies to every lane exactly like a worktree-local one
/// does, so it is honoured here too rather than planting a farm cargo
/// would ignore.
pub fn effective_target_dir(wt_dir: &Path) -> PathBuf {
    if let Some(v) = std::env::var_os("CARGO_TARGET_DIR").filter(|v| !v.is_empty()) {
        let dir = PathBuf::from(v);
        return if dir.is_absolute() {
            dir
        } else {
            wt_dir.join(dir)
        };
    }
    for dir in wt_dir.ancestors() {
        for name in ["config.toml", "config"] {
            if let Some(target) = config_target_dir(&dir.join(".cargo").join(name)) {
                return target;
            }
        }
    }
    let cargo_home = std::env::var_os("CARGO_HOME")
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".cargo")));
    if let Some(home) = cargo_home {
        if let Some(target) = config_target_dir(&home.join("config.toml")) {
            return target;
        }
    }
    wt_dir.join("target")
}

/// Copy `src` — file, dir or symlink — to `dst`, recursively.
fn copy_into(src: &Path, dst: &Path) -> Result<()> {
    let meta = std::fs::symlink_metadata(src)?;
    if meta.file_type().is_symlink() {
        std::os::unix::fs::symlink(std::fs::read_link(src)?, dst)?;
    } else if meta.is_dir() {
        std::fs::create_dir_all(dst)?;
        for entry in std::fs::read_dir(src)? {
            let entry = entry?;
            copy_into(&entry.path(), &dst.join(entry.file_name()))?;
        }
    } else {
        std::fs::copy(src, dst)?;
    }
    Ok(())
}

/// Remove `path` whatever its kind — file, dir or symlink.
fn remove_any(path: &Path) -> Result<()> {
    if path.symlink_metadata()?.is_dir() {
        std::fs::remove_dir_all(path)?;
    } else {
        std::fs::remove_file(path)?;
    }
    Ok(())
}

/// Copy every entry of `src` into `dst`, skipping names already
/// present — the reverse of `merge_dir_into`. Used when a shared link
/// is retired: the lane gets back whatever the cache holds without
/// emptying it (another lane may still link there).
fn copy_missing(src: &Path, dst: &Path) -> Result<()> {
    if !src.is_dir() {
        return Ok(());
    }
    std::fs::create_dir_all(dst)?;
    for entry in std::fs::read_dir(src)? {
        let entry = entry?;
        let dest = dst.join(entry.file_name());
        if !dest.exists() && !dest.is_symlink() {
            copy_into(&entry.path(), &dest)?;
        }
    }
    Ok(())
}

/// Move every entry of `src` into `dst`, skipping names the cache
/// already has. A `.cadence` dir on another filesystem (EXDEV) falls
/// back to copy+remove. When `src` is empty it is removed; when a
/// collision left entries behind, `src` is renamed aside to
/// `<name>.local` — the lane's copy of a colliding artifact is never
/// silently deleted.
fn merge_dir_into(src: &Path, dst: &Path) -> Result<()> {
    for entry in std::fs::read_dir(src)? {
        let entry = entry?;
        let dest = dst.join(entry.file_name());
        if dest.exists() || dest.is_symlink() {
            continue;
        }
        match std::fs::rename(entry.path(), &dest) {
            Ok(()) => {}
            Err(e) if e.raw_os_error() == Some(libc::EXDEV) => {
                copy_into(&entry.path(), &dest)?;
                remove_any(&entry.path())?;
            }
            Err(e) => return Err(e.into()),
        }
    }
    if src.read_dir()?.next().is_none() {
        std::fs::remove_dir_all(src)?;
    } else {
        let kept = src.with_file_name(format!(
            "{}.local",
            src.file_name().unwrap_or_default().to_string_lossy()
        ));
        std::fs::rename(src, &kept)?;
    }
    Ok(())
}

/// Is `link` a symlink pointing at `target`?
fn is_link_to(link: &Path, target: &Path) -> bool {
    link.symlink_metadata()
        .ok()
        .filter(|m| m.file_type().is_symlink())
        .is_some_and(|_| std::fs::read_link(link).is_ok_and(|t| t == target))
}

/// Is `path` under an exclusive flock right now? A non-blocking
/// LOCK_EX attempt — only EWOULDBLOCK means held (any other errno is
/// just an unreadable file, not a build). Success means free, and the
/// `File` drop releases the probe lock immediately. `Err` when the
/// file can't even be opened (e.g. fd exhaustion) — callers that
/// need certainty must not treat that as "unlocked".
fn lock_held(path: &Path) -> Result<bool> {
    let f = std::fs::File::open(path).map_err(|e| {
        Error::rejected(format!(
            "cannot probe {} ({e}) — retry `issue start` when the lane is idle",
            path.display()
        ))
    })?;
    Ok(matches!(
        crate::fd_fs::flock_exclusive_nonblocking(&f),
        Err(e) if e.raw_os_error() == Some(libc::EWOULDBLOCK)
    ))
}

/// Advisory lock check for diagnostics — a probe failure reads as
/// "not locked" since the flag is informational only.
pub(crate) fn file_locked(path: &Path) -> bool {
    lock_held(path).unwrap_or(false)
}

/// Test-only holder for a synthetic cargo lock. Releasing with `flock` is
/// deliberate: closing one descriptor does not release an open-file-
/// description lock while duplicate references still exist.
#[cfg(test)]
pub(crate) struct TestFileLock {
    file: Option<std::fs::File>,
}

#[cfg(test)]
impl TestFileLock {
    pub(crate) fn acquire(path: &Path) -> Self {
        let file = std::fs::File::open(path).expect("lock fixture");
        crate::fd_fs::flock_exclusive(&file).expect("lock fixture");
        Self { file: Some(file) }
    }

    pub(crate) fn release(mut self) {
        let file = self.file.take().expect("lock fixture already released");
        crate::fd_fs::flock_unlock(&file).expect("unlock fixture");
    }
}

#[cfg(test)]
impl Drop for TestFileLock {
    fn drop(&mut self) {
        let Some(file) = self.file.take() else {
            return;
        };
        let _ = crate::fd_fs::flock_unlock(&file);
    }
}

/// Point a worktree's cargo builds at the shared dep cache: inside
/// `<wt>/target/debug`, the hashed-content subdirs become symlinks to
/// `<root>/.cadence/target/shared/debug/<name>` (merging any existing
/// real dir first), while the lane's own `debug/` stays a real dir —
/// uplifted binaries like `debug/cadence` are per-lane files, so one
/// lane's `cargo test` can never exec another lane's binary. With
/// `shared=false` a previously-planted farm is undone (links into our
/// shared dir become empty real dirs) so a `per-worktree` lane is
/// fully private again. Nothing under `.cargo/` is written or
/// excluded — a tracked or hand-written `.cargo/config.toml` is never
/// touched.
///
/// Returns `Some(effective target dir)` for the worktree ref, or
/// `None` when the checkout is not a cargo package — a repo with no
/// `Cargo.toml` gets no `target/` created and nothing moved, so a
/// Maven-style `target/debug/build` it already owns is left
/// byte-identical. A failed plant removes the links it created so
/// the lane is never left half-shared (artifacts already folded into
/// the cache stay there; a retry re-links over them).
pub fn configure_cargo_target(wt_dir: &Path, root: &Path, shared: bool) -> Result<Option<PathBuf>> {
    let wt_debug = wt_dir.join("target").join("debug");
    let shared_debug = shared_target_dir(root).join("debug");
    if !shared {
        for name in SHARED_DEBUG_DIRS.iter().chain(&RETIRED_DEBUG_DIRS) {
            let link = wt_debug.join(name);
            if is_link_to(&link, &shared_debug.join(name)) {
                std::fs::remove_file(&link)?;
                std::fs::create_dir_all(&link)?;
                // A retired dir's shared content comes back to the
                // lane — the shared copy stays for any other lane
                // still linking it.
                if RETIRED_DEBUG_DIRS.contains(name) {
                    copy_missing(&shared_debug.join(name), &link)?;
                }
            }
        }
        for name in SHARED_DEBUG_FILES {
            let link = wt_debug.join(name);
            if is_link_to(&link, &shared_debug.join(name)) {
                std::fs::remove_file(&link)?;
            }
        }
        return Ok(if wt_dir.join("Cargo.toml").is_file() {
            Some(effective_target_dir(wt_dir))
        } else {
            None
        });
    }
    if !wt_dir.join("Cargo.toml").is_file() {
        return Ok(None);
    }
    let effective = effective_target_dir(wt_dir);
    // An operator's `build.target-dir` — worktree-local, an ancestor's
    // or the cargo-home one — redirects cargo elsewhere; the farm
    // would sit inert, so it is not planted.
    if effective != wt_dir.join("target") {
        return Ok(Some(effective));
    }
    // Probe the lane's real lock files BEFORE anything moves: merging
    // `deps/` etc. — or even retiring an old link — while a build
    // holds the lock pulls files out from under rustc, and a refusal
    // afterwards cannot put them back. All-or-nothing for data, not
    // just for links.
    for name in SHARED_DEBUG_FILES {
        let link = wt_debug.join(name);
        // Links (ours or foreign) are not real lock files — a live
        // build always holds a real one.
        if link.is_symlink() || !link.exists() {
            continue;
        }
        if lock_held(&link)? {
            return Err(Error::rejected(format!(
                "{} is locked by a running cargo build — \
                 retry `issue start` when the lane is idle",
                link.display()
            )));
        }
    }
    // An `examples` link planted under the r2 design shares unhashed
    // example binaries — retire it on sight, before it misleads a
    // build. The lane gets a real dir seeded with whatever the shared
    // copy already holds (copied, not moved — other r2-era lanes may
    // still link it).
    let retired = wt_debug.join(RETIRED_DEBUG_DIRS[0]);
    if is_link_to(&retired, &shared_debug.join(RETIRED_DEBUG_DIRS[0])) {
        std::fs::remove_file(&retired)?;
        std::fs::create_dir_all(&retired)?;
        copy_missing(&shared_debug.join(RETIRED_DEBUG_DIRS[0]), &retired)?;
    }
    let mut created: Vec<PathBuf> = Vec::new();
    let planted = (|| -> Result<()> {
        for name in SHARED_DEBUG_DIRS {
            let link = wt_debug.join(name);
            let shared_sub = shared_debug.join(name);
            std::fs::create_dir_all(&shared_sub)?;
            std::fs::create_dir_all(&wt_debug)?;
            if is_link_to(&link, &shared_sub) {
                continue;
            }
            if link.is_symlink() {
                // A symlink to somewhere else is the operator's —
                // leaving it while linking the rest would half-share
                // the lane, so refuse loudly instead.
                return Err(Error::rejected(format!(
                    "{} is a symlink outside the shared cache — remove it \
                     or set build.target_dir = \"per-worktree\" in project.yaml",
                    link.display()
                )));
            }
            if link.is_dir() {
                // A real dir from a pre-shared build — fold its
                // artifacts into the cache, then link.
                merge_dir_into(&link, &shared_sub)?;
            }
            std::os::unix::fs::symlink(&shared_sub, &link)?;
            created.push(link);
        }
        for name in SHARED_DEBUG_FILES {
            let link = wt_debug.join(name);
            let shared_file = shared_debug.join(name);
            std::fs::create_dir_all(&wt_debug)?;
            if is_link_to(&link, &shared_file) {
                continue;
            }
            if link.is_symlink() {
                return Err(Error::rejected(format!(
                    "{} is a symlink outside the shared cache — remove it \
                     or set build.target_dir = \"per-worktree\" in project.yaml",
                    link.display()
                )));
            }
            if link.exists() {
                // Re-probe: the pre-merge check ran first, but a build
                // could have started during it — a held lock still
                // refuses the whole plant.
                if lock_held(&link)? {
                    return Err(Error::rejected(format!(
                        "{} is locked by a running cargo build — \
                         retry `issue start` when the lane is idle",
                        link.display()
                    )));
                }
                std::fs::remove_file(&link)?;
            }
            std::os::unix::fs::symlink(&shared_file, &link)?;
            created.push(link);
        }
        Ok(())
    })();
    if planted.is_err() {
        for link in created {
            if link.is_symlink() {
                let _ = std::fs::remove_file(&link);
            }
        }
    }
    planted?;
    Ok(Some(effective))
}

#[cfg(test)]
mod tests;
