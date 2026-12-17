#![cfg(test)]

use std::path::{Path, PathBuf};
use std::process::Command;

use super::resolve_base;

fn run_git(dir: &Path, args: &[&str]) {
    let out = Command::new("git")
        .arg("-C")
        .arg(dir)
        .args(args)
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "git {args:?} failed: {}",
        String::from_utf8_lossy(&out.stderr)
    );
}

fn rev(dir: &Path, spec: &str) -> String {
    let out = Command::new("git")
        .arg("-C")
        .arg(dir)
        .args(["rev-parse", spec])
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8(out.stdout).unwrap().trim().to_string()
}

struct Fixture {
    _tmp: tempfile::TempDir,
    checkout: PathBuf,
    main_sha: String,
    staging_sha: String,
    side_sha: String,
}

fn fixture() -> Fixture {
    let tmp = tempfile::tempdir().unwrap();
    let origin = tmp.path().join("origin.git");
    let checkout = tmp.path().join("checkout");
    std::fs::create_dir(&origin).unwrap();
    run_git(
        &origin,
        &["init", "--quiet", "--bare", "--initial-branch=main"],
    );
    std::fs::create_dir(&checkout).unwrap();
    run_git(&checkout, &["init", "--quiet", "--initial-branch=main"]);
    run_git(&checkout, &["config", "user.email", "t@example.com"]);
    run_git(&checkout, &["config", "user.name", "t"]);
    std::fs::write(checkout.join("f"), "main\n").unwrap();
    run_git(&checkout, &["add", "f"]);
    run_git(&checkout, &["commit", "--quiet", "-m", "main"]);
    let main_sha = rev(&checkout, "HEAD");
    run_git(
        &checkout,
        &["remote", "add", "origin", origin.to_str().unwrap()],
    );
    run_git(
        &checkout,
        &["push", "--quiet", "origin", "HEAD:refs/heads/main"],
    );
    run_git(&checkout, &["checkout", "--quiet", "-b", "staging"]);
    std::fs::write(checkout.join("s"), "staging\n").unwrap();
    run_git(&checkout, &["add", "s"]);
    run_git(&checkout, &["commit", "--quiet", "-m", "staging"]);
    let staging_sha = rev(&checkout, "HEAD");
    run_git(
        &checkout,
        &["push", "--quiet", "origin", "HEAD:refs/heads/staging"],
    );
    run_git(&checkout, &["checkout", "--quiet", "-b", "side", &main_sha]);
    std::fs::write(checkout.join("x"), "foreign\n").unwrap();
    run_git(&checkout, &["add", "x"]);
    run_git(&checkout, &["commit", "--quiet", "-m", "foreign"]);
    let side_sha = rev(&checkout, "HEAD");
    run_git(&checkout, &["fetch", "--quiet", "origin"]);
    // Reproduce a checkout whose clone never recorded origin/HEAD.
    // `--no-deref` matters: without it `update-ref -d` resolves the symbolic
    // ref and deletes its *target*, leaving the symref in place — which is
    // how this fixture passed locally (no symref to begin with) and failed
    // in CI (a fresh clone writes one).
    let _ = Command::new("git")
        .arg("-C")
        .arg(&checkout)
        .args(["update-ref", "--no-deref", "-d", "refs/remotes/origin/HEAD"])
        .output();
    let head = Command::new("git")
        .arg("-C")
        .arg(&checkout)
        .args(["symbolic-ref", "refs/remotes/origin/HEAD"])
        .output()
        .unwrap();
    assert!(!head.status.success(), "fixture must not have origin/HEAD");
    Fixture {
        _tmp: tmp,
        checkout,
        main_sha,
        staging_sha,
        side_sha,
    }
}

#[test]
fn parked_checkout_does_not_become_the_lane_base() {
    let fix = fixture();
    let resolved = resolve_base(&fix.checkout, None, None).expect("remote HEAD");
    assert_eq!(resolved.name, "origin/main");
    assert_eq!(resolved.sha, fix.main_sha);
    assert_ne!(resolved.sha, fix.side_sha);
    let warning = resolved.warning.expect("foreign checkout is named");
    assert!(warning.contains("side"), "{warning}");
    assert!(warning.contains("origin/main"), "{warning}");
    assert!(!warning.contains(&fix.side_sha), "{warning}");
}

#[test]
fn configured_base_is_the_integration_ref() {
    let fix = fixture();
    let resolved = resolve_base(&fix.checkout, None, Some("staging")).expect("configured");
    assert_eq!(resolved.name, "origin/staging");
    assert_eq!(resolved.sha, fix.staging_sha);
    assert_ne!(resolved.sha, fix.side_sha);
    assert!(resolved.warning.is_some());
}

#[test]
fn explicit_base_is_the_operator_override() {
    let fix = fixture();
    let resolved = resolve_base(&fix.checkout, Some("side"), None).expect("override");
    assert_eq!(resolved.sha, fix.side_sha);
    assert!(resolved.warning.is_none());
}

#[test]
fn explicit_branch_base_is_the_remote_tip_not_a_stale_local_ref() {
    let fix = fixture();
    // Advance origin/main from a second clone; the checkout's local
    // `main` and its remote-tracking ref both stay behind.
    let other = fix._tmp.path().join("other");
    let origin = fix._tmp.path().join("origin.git");
    run_git(
        fix._tmp.path(),
        &[
            "clone",
            "--quiet",
            origin.to_str().unwrap(),
            other.to_str().unwrap(),
        ],
    );
    run_git(&other, &["config", "user.email", "t@example.com"]);
    run_git(&other, &["config", "user.name", "t"]);
    std::fs::write(other.join("n"), "newer\n").unwrap();
    run_git(&other, &["add", "n"]);
    run_git(&other, &["commit", "--quiet", "-m", "newer"]);
    run_git(
        &other,
        &["push", "--quiet", "origin", "HEAD:refs/heads/main"],
    );
    let remote_tip = rev(&other, "HEAD");
    assert_ne!(remote_tip, fix.main_sha);
    assert_eq!(rev(&fix.checkout, "main"), fix.main_sha);

    let resolved = resolve_base(&fix.checkout, Some("main"), None).expect("fresh");
    assert_eq!(resolved.name, "main");
    assert_eq!(resolved.sha, remote_tip);

    // A full SHA is used as given.
    let pinned = resolve_base(&fix.checkout, Some(&fix.main_sha), None).expect("sha");
    assert_eq!(pinned.sha, fix.main_sha);
}

#[test]
fn explicit_base_ignores_a_local_ref_shadowing_origin_main() {
    let fix = fixture();
    // A local tag named `origin/main` outranks the short remote-tracking name.
    run_git(&fix.checkout, &["tag", "origin/main", &fix.side_sha]);
    let resolved = resolve_base(&fix.checkout, Some("main"), None).expect("main");
    assert_eq!(resolved.sha, fix.main_sha);
    let resolved = resolve_base(&fix.checkout, Some("origin/main"), None).expect("origin/main");
    assert_eq!(resolved.sha, fix.main_sha);
}

#[test]
fn explicit_remote_base_refuses_a_branch_origin_dropped() {
    let fix = fixture();
    run_git(
        &fix.checkout,
        &["push", "--quiet", "origin", "--delete", "staging"],
    );
    // The push pruned the tracking ref; restore it as a stale leftover.
    run_git(
        &fix.checkout,
        &[
            "update-ref",
            "refs/remotes/origin/staging",
            &fix.staging_sha,
        ],
    );
    for base in ["origin/staging", "refs/remotes/origin/staging"] {
        let error = resolve_base(&fix.checkout, Some(base), None).expect_err(base);
        assert!(error.to_string().contains("no longer carries"), "{error}");
    }
}

#[test]
fn explicit_origin_head_resolves_the_remote_head_branch() {
    let fix = fixture();
    let resolved = resolve_base(&fix.checkout, Some("origin/HEAD"), None).expect("head");
    assert_eq!(resolved.sha, fix.main_sha);
}

#[test]
fn explicit_branch_base_refuses_when_origin_is_unreachable() {
    let fix = fixture();
    run_git(
        &fix.checkout,
        &["remote", "set-url", "origin", "/nonexistent/origin.git"],
    );
    let error = resolve_base(&fix.checkout, Some("main"), None).expect_err("must refuse");
    assert!(
        error.to_string().contains("Could not reach origin"),
        "{error}"
    );
    // A full SHA does not need the remote.
    resolve_base(&fix.checkout, Some(&fix.main_sha), None).expect("sha");
}

#[test]
fn a_repo_with_no_origin_still_uses_its_current_branch() {
    let fix = fixture();
    run_git(&fix.checkout, &["remote", "remove", "origin"]);
    let resolved = resolve_base(&fix.checkout, None, None).expect("local only");
    assert_eq!(resolved.name, "side");
    assert_eq!(resolved.sha, fix.side_sha);
    assert!(resolved.warning.is_none());
}
