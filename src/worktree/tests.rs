use std::os::unix::fs::PermissionsExt;

use super::*;
use tempfile::TempDir;

fn project_with(build: Option<project::Build>) -> project::Project {
    project::Project {
        key: "demo".to_string(),
        prefix: "D".to_string(),
        repos: vec![],
        components: vec![],
        tags: vec![],
        default_owner: None,
        build,
        memory: None,
        intake: None,
        id: None,
        policy: None,
        archived: false,
        archived_at: None,
        archived_by: None,
        archive_revision: 0,
        archive_changed_at: None,
        archive_changed_by: None,
        name: None,
        goal: None,
        preset: None,
        client: None,
        target_date: None,
        financials_enabled: None,
    }
}

fn git(dir: &Path, args: &[&str]) -> String {
    let out = std::process::Command::new("git")
        .arg("-C")
        .arg(dir)
        .args(args)
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "git {}: {}",
        args.join(" "),
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8_lossy(&out.stdout).trim().to_string()
}

fn git_repo() -> TempDir {
    let dir = TempDir::new().unwrap();
    git(dir.path(), &["init", "-q", "-b", "main"]);
    git(dir.path(), &["config", "user.email", "t@t"]);
    git(dir.path(), &["config", "user.name", "t"]);
    std::fs::write(dir.path().join("f"), "x").unwrap();
    std::fs::write(dir.path().join(".gitignore"), "/target\n").unwrap();
    // A cargo package — the farm only plants in cargo checkouts.
    std::fs::write(
        dir.path().join("Cargo.toml"),
        "[package]\nname = \"t\"\nversion = \"0.0.0\"\n",
    )
    .unwrap();
    git(dir.path(), &["add", "-A"]);
    git(dir.path(), &["commit", "-qm", "init"]);
    dir
}

#[test]
fn shared_deps_default_and_per_worktree() {
    for build in [
        None,
        Some(project::Build::default()),
        Some(project::Build {
            target_dir: Some("shared".to_string()),
            ..Default::default()
        }),
    ] {
        assert!(shared_deps_enabled(&project_with(build)).unwrap());
    }
    let per = project_with(Some(project::Build {
        target_dir: Some("per-worktree".to_string()),
        ..Default::default()
    }));
    assert!(!shared_deps_enabled(&per).unwrap());
    let bad = project_with(Some(project::Build {
        target_dir: Some("/somewhere/else".to_string()),
        ..Default::default()
    }));
    let e = shared_deps_enabled(&bad).unwrap_err();
    assert!(e.to_string().contains("/somewhere/else"), "{e}");
}

#[test]
fn configure_plants_farm_and_stays_clean() {
    let repo = git_repo();
    let wt = repo.path();
    let effective = configure_cargo_target(wt, repo.path(), true).unwrap();
    assert_eq!(effective, Some(wt.join("target")));
    let debug = wt.join("target/debug");
    for name in SHARED_DEBUG_DIRS {
        let link = debug.join(name);
        assert_eq!(
            std::fs::read_link(&link).unwrap(),
            shared_target_dir(repo.path()).join("debug").join(name),
            "{name}"
        );
    }
    for name in SHARED_DEBUG_FILES {
        let link = debug.join(name);
        assert_eq!(
            std::fs::read_link(&link).unwrap(),
            shared_target_dir(repo.path()).join("debug").join(name),
            "{name}"
        );
    }
    // `debug/` itself is a real dir — uplifted binaries are per-lane.
    assert!(!debug.is_symlink());
    // No `.cargo/` anywhere — a tracked config would be untouched.
    assert!(!wt.join(".cargo").exists());
    assert_eq!(git(wt, &["status", "--porcelain"]), "");
    // Idempotent.
    configure_cargo_target(wt, repo.path(), true).unwrap();
    assert_eq!(git(wt, &["status", "--porcelain"]), "");
}

#[test]
fn configure_merges_existing_target_into_shared() {
    let repo = git_repo();
    let wt = repo.path();
    // A pre-shared lane already built: real dirs with artifacts.
    let debug = wt.join("target/debug");
    std::fs::create_dir_all(debug.join("deps")).unwrap();
    std::fs::write(debug.join("deps/libdep-abc.rlib"), "rlib").unwrap();
    std::fs::create_dir_all(debug.join(".fingerprint/dep-abc")).unwrap();
    std::fs::write(debug.join("probe"), "bin").unwrap();
    configure_cargo_target(wt, repo.path(), true).unwrap();
    let shared = shared_target_dir(repo.path()).join("debug");
    // Artifacts moved into the cache; the lane's own bin stayed.
    assert_eq!(
        std::fs::read_to_string(shared.join("deps/libdep-abc.rlib")).unwrap(),
        "rlib"
    );
    assert!(shared.join(".fingerprint/dep-abc").is_dir());
    assert_eq!(std::fs::read_to_string(debug.join("probe")).unwrap(), "bin");
    assert!(debug.join("deps").is_symlink());
}

#[test]
fn configure_per_worktree_unplants_farm() {
    let repo = git_repo();
    let wt = repo.path();
    configure_cargo_target(wt, repo.path(), true).unwrap();
    let effective = configure_cargo_target(wt, repo.path(), false).unwrap();
    assert_eq!(effective, Some(wt.join("target")));
    for name in SHARED_DEBUG_DIRS {
        let p = wt.join("target/debug").join(name);
        assert!(p.is_dir() && !p.is_symlink(), "{name}");
    }
    for name in SHARED_DEBUG_FILES {
        assert!(!wt.join("target/debug").join(name).exists(), "{name}");
    }
    // The shared cache kept its dirs — nothing was deleted.
    assert!(shared_target_dir(repo.path()).join("debug/deps").is_dir());
}

#[test]
fn configure_preserves_operator_target_dir_and_config() {
    let repo = git_repo();
    let wt = repo.path();
    let cargo = wt.join(".cargo");
    std::fs::create_dir_all(&cargo).unwrap();
    let conf_text = "[build]\ntarget-dir = \"/var/cache/mine\"\njobs = 2\n";
    std::fs::write(cargo.join("config.toml"), conf_text).unwrap();
    git(wt, &["add", "-A"]);
    git(wt, &["commit", "-qm", "cargo config"]);
    let effective = configure_cargo_target(wt, repo.path(), true).unwrap();
    assert_eq!(effective, Some(PathBuf::from("/var/cache/mine")));
    // Tracked config survives byte-for-byte; no farm planted.
    assert_eq!(
        std::fs::read_to_string(cargo.join("config.toml")).unwrap(),
        conf_text
    );
    assert!(!wt.join("target").exists());
    assert_eq!(git(wt, &["status", "--porcelain"]), "");
    // A relative operator choice resolves against the worktree.
    std::fs::write(
        cargo.join("config.toml"),
        "[build]\ntarget-dir = \"build-out\"\n",
    )
    .unwrap();
    let effective = configure_cargo_target(wt, repo.path(), true).unwrap();
    assert_eq!(effective, Some(wt.join("build-out")));
    assert!(!wt.join("target").exists());
}

#[test]
fn configure_refuses_foreign_symlinks() {
    let repo = git_repo();
    let wt = repo.path();
    let foreign = wt.join("elsewhere");
    std::fs::create_dir_all(&foreign).unwrap();
    let debug = wt.join("target/debug");
    std::fs::create_dir_all(&debug).unwrap();
    std::os::unix::fs::symlink(&foreign, debug.join("deps")).unwrap();
    // A foreign `deps` link would leave the lane half-shared —
    // refused loudly, and the link itself is untouched.
    let e = configure_cargo_target(wt, repo.path(), true).unwrap_err();
    assert!(e.to_string().contains("outside the shared cache"), "{e}");
    assert_eq!(std::fs::read_link(debug.join("deps")).unwrap(), foreign);
    // `per-worktree` opts out cleanly around it.
    assert_eq!(
        configure_cargo_target(wt, repo.path(), false).unwrap(),
        Some(wt.join("target"))
    );
    assert_eq!(std::fs::read_link(debug.join("deps")).unwrap(), foreign);
}

#[test]
fn configure_skips_non_cargo_checkout() {
    let dir = TempDir::new().unwrap();
    let wt = dir.path();
    // No Cargo.toml — and a pre-existing `target/debug/build`
    // the lane owns (a Maven-style layout, say). The farm must
    // not create, move or link anything.
    let owned = wt.join("target/debug/build/artifact");
    std::fs::create_dir_all(owned.parent().unwrap()).unwrap();
    std::fs::write(&owned, "maven-out").unwrap();
    let effective = configure_cargo_target(wt, wt, true).unwrap();
    assert_eq!(effective, None);
    assert_eq!(std::fs::read_to_string(&owned).unwrap(), "maven-out");
    assert!(!wt.join("target/debug/deps").exists());
}

#[test]
fn file_lock_probe_releases_a_cloned_holder() {
    let dir = TempDir::new().unwrap();
    let lock = dir.path().join(".cargo-lock");
    std::fs::write(&lock, "").unwrap();
    let holder = std::fs::File::open(&lock).unwrap();
    crate::fd_fs::flock_exclusive(&holder).unwrap();
    let clone = holder.try_clone().unwrap();
    assert!(file_locked(&lock));
    crate::fd_fs::flock_unlock(&holder).unwrap();
    drop(holder);
    assert!(!file_locked(&lock));
    drop(clone);
}

#[test]
fn configure_refuses_half_shared_when_lock_held() {
    let repo = git_repo();
    let wt = repo.path();
    // A pre-shared lane: real hashed dirs full of artifacts AND a
    // lock file held by a "build". The refusal must come before
    // any merge — every artifact stays in the lane.
    let debug = wt.join("target/debug");
    for name in SHARED_DEBUG_DIRS {
        let dir = debug.join(name);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("lane-artifact.rlib"), name).unwrap();
    }
    let lock = debug.join(".cargo-lock");
    std::fs::write(&lock, "").unwrap();
    let f = TestFileLock::acquire(&lock);
    let e = configure_cargo_target(wt, repo.path(), true).unwrap_err();
    assert!(
        e.to_string()
            .contains("retry `issue start` when the lane is idle"),
        "{e}"
    );
    // Nothing linked, nothing moved — the running build's files
    // are exactly where cargo left them.
    for name in SHARED_DEBUG_DIRS.iter().chain(&SHARED_DEBUG_FILES) {
        assert!(!debug.join(name).is_symlink(), "{name}");
    }
    for name in SHARED_DEBUG_DIRS {
        assert_eq!(
            std::fs::read_to_string(debug.join(name).join("lane-artifact.rlib")).unwrap(),
            name,
            "{name} artifacts moved under a held lock"
        );
    }
    assert!(!shared_target_dir(repo.path())
        .join("debug/deps/lane-artifact.rlib")
        .exists());
    f.release();
    // And it plants cleanly once the build is done — artifacts
    // merge into the cache, dirs become links.
    assert_eq!(
        configure_cargo_target(wt, repo.path(), true).unwrap(),
        Some(wt.join("target"))
    );
    assert!(debug.join("deps").is_symlink());
    assert!(shared_target_dir(repo.path())
        .join("debug/deps/lane-artifact.rlib")
        .is_file());
}

#[test]
fn configure_retires_shared_examples_link() {
    let repo = git_repo();
    let wt = repo.path();
    // An r2-era farm: examples linked into the shared cache, with
    // an artifact already in it.
    let debug = wt.join("target/debug");
    let shared_ex = shared_target_dir(repo.path()).join("debug/examples");
    std::fs::create_dir_all(&debug).unwrap();
    std::fs::create_dir_all(&shared_ex).unwrap();
    std::fs::write(shared_ex.join("myexample"), "built").unwrap();
    std::os::unix::fs::symlink(&shared_ex, debug.join("examples")).unwrap();
    configure_cargo_target(wt, repo.path(), true).unwrap();
    // The examples link is gone — a real per-lane dir instead —
    // and its shared content was copied back, not lost.
    assert!(debug.join("examples").is_dir() && !debug.join("examples").is_symlink());
    assert_eq!(
        std::fs::read_to_string(debug.join("examples/myexample")).unwrap(),
        "built"
    );
    // The shared copy stays — another r2-era lane may still link it.
    assert!(shared_ex.join("myexample").is_file());
    assert!(debug.join("deps").is_symlink());
}

#[test]
fn configure_merge_keeps_colliding_artifacts() {
    let repo = git_repo();
    let wt = repo.path();
    // The lane and the cache both carry `dup.rlib` — the merge
    // must not silently delete the lane's copy.
    let debug = wt.join("target/debug");
    let deps = debug.join("deps");
    let shared_deps = shared_target_dir(repo.path()).join("debug/deps");
    std::fs::create_dir_all(&deps).unwrap();
    std::fs::create_dir_all(&shared_deps).unwrap();
    std::fs::write(deps.join("dup.rlib"), "lane's copy").unwrap();
    std::fs::write(deps.join("own.rlib"), "lane only").unwrap();
    std::fs::write(shared_deps.join("dup.rlib"), "shared copy").unwrap();
    configure_cargo_target(wt, repo.path(), true).unwrap();
    assert!(deps.is_symlink());
    // `own.rlib` merged; the collision moved aside, not deleted.
    assert_eq!(
        std::fs::read_to_string(shared_deps.join("own.rlib")).unwrap(),
        "lane only"
    );
    assert_eq!(
        std::fs::read_to_string(shared_deps.join("dup.rlib")).unwrap(),
        "shared copy"
    );
    assert_eq!(
        std::fs::read_to_string(debug.join("deps.local/dup.rlib")).unwrap(),
        "lane's copy"
    );
}

#[test]
fn effective_target_dir_walks_ancestors() {
    let parent = TempDir::new().unwrap();
    let repo = parent.path().join("repo");
    std::fs::create_dir_all(&repo).unwrap();
    // An ancestor's config redirects every lane under it — cargo
    // walks ancestors, so cadence must see the same redirect.
    std::fs::create_dir_all(parent.path().join(".cargo")).unwrap();
    std::fs::write(
        parent.path().join(".cargo/config.toml"),
        "[build]\ntarget-dir = \"shared-out\"\n",
    )
    .unwrap();
    let effective = effective_target_dir(&repo);
    // Relative values resolve against the config's parent dir.
    assert_eq!(effective, parent.path().join("shared-out"));
    // A worktree-local config still wins over the ancestor's.
    std::fs::create_dir_all(repo.join(".cargo")).unwrap();
    std::fs::write(
        repo.join(".cargo/config.toml"),
        "[build]\ntarget-dir = \"/mine\"\n",
    )
    .unwrap();
    assert_eq!(effective_target_dir(&repo), PathBuf::from("/mine"));
}

// ---- CAD-2403: the installed lane pre-push hook, run as a script ----

const ZERO_SHA: &str = "0000000000000000000000000000000000000000";
const EMPTY_PATCH: &str = "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855";

/// Commit an executable script at `scripts/<name>` in the repo.
fn commit_script(repo: &Path, name: &str, body: &str) {
    let dir = repo.join("scripts");
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join(name);
    std::fs::write(&path, body).unwrap();
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
    git(repo, &["add", "-A"]);
    git(repo, &["commit", "-qm", &format!("add {name}")]);
}

/// A fake `scripts/pre-push` recording argv (one arg per line, plus a
/// marker line per run) under `rec` (outside the repo, so the tree
/// stays clean) and exiting `rc`.
fn recording_pre_push(rec: &Path, rc: i32) -> String {
    format!(
            "#!/bin/sh\necho run >> '{r}/runs'\nfor a in \"$@\"; do echo \"$a\" >> '{r}/argv'; done\n: >> '{r}/argv'\necho some plan output\nexit {rc}\n",
            r = rec.display()
        )
}

/// Install the hook and run it directly with one pre-push stdin line.
/// Returns (exit code, last line of the receipt).
fn run_hook(repo: &Path, pushed: &str) -> (i32, String) {
    use std::io::Write;
    let hook = install_pre_push_hook(repo).unwrap();
    let home = TempDir::new().unwrap();
    let mut child = std::process::Command::new("sh")
        .arg(&hook)
        .current_dir(repo)
        .env_clear()
        .env("PATH", std::env::var("PATH").unwrap_or_default())
        .env("HOME", home.path())
        .env("USER", "tester")
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .spawn()
        .unwrap();
    let line = format!("refs/heads/x {pushed} refs/heads/x {ZERO_SHA}\n");
    child
        .stdin
        .take()
        .unwrap()
        .write_all(line.as_bytes())
        .unwrap();
    let out = child.wait_with_output().unwrap();
    let gd = git(repo, &["rev-parse", "--absolute-git-dir"]);
    let receipt = std::fs::read_to_string(Path::new(&gd).join("cadence-pre-push-receipt"))
        .unwrap_or_default();
    let last = receipt.lines().last().unwrap_or("").to_string();
    let rc = out.status.code().unwrap_or(-1);
    eprintln!(
        "hook rc={rc} receipt={last:?} stderr={}",
        String::from_utf8_lossy(&out.stderr)
    );
    (rc, last)
}

#[test]
fn pre_push_hook_no_pre_push_script_skips() {
    let repo = git_repo();
    let head = git(repo.path(), &["rev-parse", "HEAD"]);
    let (rc, receipt) = run_hook(repo.path(), &head);
    assert_eq!(rc, 0);
    assert!(
        receipt.contains("steps=skipped:no-pre-push rc=0"),
        "{receipt}"
    );
}

#[test]
fn pre_push_hook_repo_mode_runs_repo_script_without_args() {
    let repo = git_repo();
    let rec = TempDir::new().unwrap();
    commit_script(repo.path(), "pre-push", &recording_pre_push(rec.path(), 0));
    let head = git(repo.path(), &["rev-parse", "HEAD"]);
    let (rc, receipt) = run_hook(repo.path(), &head);
    assert_eq!(rc, 0, "{receipt}");
    assert!(receipt.starts_with(&format!("head={head} ")), "{receipt}");
    assert!(receipt.contains("mode=repo"), "{receipt}");
    assert!(receipt.contains("rc=0"), "{receipt}");
    assert_eq!(
        std::fs::read_to_string(rec.path().join("runs"))
            .unwrap()
            .lines()
            .count(),
        1
    );
    // A customer script gets no Cadence flags (no --receipt, no --tests).
    assert_eq!(
        std::fs::read_to_string(rec.path().join("argv"))
            .unwrap()
            .trim(),
        "",
        "repo-mode pre-push must receive no arguments"
    );
}

#[test]
fn pre_push_hook_repo_mode_failing_script_blocks_push() {
    let repo = git_repo();
    let rec = TempDir::new().unwrap();
    commit_script(repo.path(), "pre-push", &recording_pre_push(rec.path(), 1));
    let head = git(repo.path(), &["rev-parse", "HEAD"]);
    let (rc, receipt) = run_hook(repo.path(), &head);
    assert_ne!(rc, 0, "{receipt}");
    assert!(receipt.contains("mode=repo"), "{receipt}");
    assert!(receipt.contains("rc=1"), "{receipt}");
}

#[test]
fn pre_push_hook_repo_mode_refuses_pushed_sha_not_head() {
    let repo = git_repo();
    let rec = TempDir::new().unwrap();
    commit_script(repo.path(), "pre-push", &recording_pre_push(rec.path(), 0));
    let first = git(repo.path(), &["rev-parse", "HEAD"]);
    std::fs::write(repo.path().join("g"), "y").unwrap();
    git(repo.path(), &["add", "-A"]);
    git(repo.path(), &["commit", "-qm", "second"]);
    assert_ne!(first, git(repo.path(), &["rev-parse", "HEAD"]));
    let (rc, receipt) = run_hook(repo.path(), &first);
    assert_ne!(rc, 0, "{receipt}");
    assert!(receipt.contains("steps=refused:head-mismatch"), "{receipt}");
    assert!(
        !rec.path().join("runs").exists(),
        "the plan must not run against a different working tree"
    );
}

// CAD-2403 review: a repository's own script runs like a git hook — git's
// remote and URL as arguments, the ref lines on stdin and
// CADENCE_PRE_PUSH_MODE=repo — and never receives this repository's
// `--receipt`, even with CADENCE_PRE_PUSH_LOCAL=1.
#[test]
fn pre_push_hook_repo_mode_passes_git_args_refs_and_mode() {
    use std::io::Write;
    let repo = git_repo();
    let rec = TempDir::new().unwrap();
    let d = rec.path().display();
    let body = format!(
            "#!/bin/sh\nprintf '%s\\n' \"$@\" > {d}/argv\ncat > {d}/stdin\nprintf '%s' \"$CADENCE_PRE_PUSH_MODE\" > {d}/mode\nexit 0\n"
        );
    commit_script(repo.path(), "pre-push", &body);
    let head = git(repo.path(), &["rev-parse", "HEAD"]);
    let hook = install_pre_push_hook(repo.path()).unwrap();
    let home = TempDir::new().unwrap();
    let mut child = std::process::Command::new("sh")
        .arg(&hook)
        .arg("origin")
        .arg("git@example.com:o/r.git")
        .current_dir(repo.path())
        .env_clear()
        .env("PATH", std::env::var("PATH").unwrap_or_default())
        .env("HOME", home.path())
        .env("USER", "tester")
        .env("CADENCE_PRE_PUSH_LOCAL", "1")
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .spawn()
        .unwrap();
    let line = format!("refs/heads/x {head} refs/heads/x {ZERO_SHA}\n");
    child
        .stdin
        .take()
        .unwrap()
        .write_all(line.as_bytes())
        .unwrap();
    let out = child.wait_with_output().unwrap();
    assert_eq!(out.status.code(), Some(0), "{:?}", out);
    let read = |n: &str| std::fs::read_to_string(rec.path().join(n)).unwrap();
    assert_eq!(read("argv"), "origin\ngit@example.com:o/r.git\n");
    assert_eq!(read("stdin"), line);
    assert_eq!(read("mode"), "repo");
}

#[test]
fn pre_push_hook_repo_mode_clean_pass_is_not_rerun() {
    let repo = git_repo();
    let rec = TempDir::new().unwrap();
    // Installing the hook writes the lane's `.env` (the cargo shim's PATH);
    // a repository that ignores it keeps a clean tree, which the skip needs.
    // Without the ignore the tree is dirty and the plan simply runs again.
    std::fs::write(repo.path().join(".gitignore"), ".env\n").unwrap();
    commit_script(repo.path(), "pre-push", &recording_pre_push(rec.path(), 0));
    let head = git(repo.path(), &["rev-parse", "HEAD"]);
    let (rc, receipt) = run_hook(repo.path(), &head);
    assert_eq!(rc, 0, "{receipt}");
    assert!(receipt.ends_with("tree=clean"), "{receipt}");
    let (rc, receipt) = run_hook(repo.path(), &head);
    assert_eq!(rc, 0, "{receipt}");
    assert_eq!(
        std::fs::read_to_string(rec.path().join("runs"))
            .unwrap()
            .lines()
            .count(),
        1,
        "second push of the same clean HEAD must not re-run the script"
    );
}

#[test]
fn pre_push_hook_boat_build_present_uses_boat_route() {
    let repo = git_repo();
    let rec = TempDir::new().unwrap();
    commit_script(repo.path(), "pre-push", &recording_pre_push(rec.path(), 0));
    // The fake Boat helper echoes the head it was asked to check ($3 of
    // `--receipt --head <sha>`) in a receipt line.
    let boat = format!(
            "#!/bin/sh\nfor a in \"$@\"; do echo \"$a\" >> '{r}/boat-argv'; done\necho \"head=$3 lane=x mode=boat patch={EMPTY_PATCH} rc=0 at=1\"\n",
            r = rec.path().display()
        );
    commit_script(repo.path(), "boat-build", &boat);
    let head = git(repo.path(), &["rev-parse", "HEAD"]);
    let (rc, receipt) = run_hook(repo.path(), &head);
    assert_eq!(rc, 0, "{receipt}");
    assert_eq!(
        std::fs::read_to_string(rec.path().join("boat-argv")).unwrap(),
        format!("--receipt\n--head\n{head}\n")
    );
    assert!(
        !rec.path().join("runs").exists(),
        "the repo's own pre-push must not be called directly on the Boat route"
    );
    assert!(
        receipt.starts_with(&format!("head={head} lane=x mode=boat")),
        "{receipt}"
    );
}
