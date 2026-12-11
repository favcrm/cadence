use std::fs;
use std::path::PathBuf;
use std::process::Command;

use tempfile::TempDir;

use super::probe::GhProbe;
use super::*;
use crate::issue::model::{Claim, Front, Ref};

/// A pm dir + one project + a git repo wired like a lane path.
struct Rig {
    _tmp: TempDir,
    pm: Pm,
    repo: PathBuf,
    key: String,
}

fn rig() -> Rig {
    let tmp = TempDir::new().unwrap();
    let t = tmp.path();
    let pm_dir = t.join("pm");
    let mut pm = Pm::init(&pm_dir).unwrap();
    // The sweep derives candidacy through the board views, which
    // read the notes dir — keep it a throwaway path, never the
    // default /var/www/agent-notes.
    pm.config.notes_dir = t.join("notes").display().to_string();
    let key = "cad".to_string();
    let pdir = pm_dir.join(&key);
    fs::create_dir_all(&pdir).unwrap();
    fs::write(
        pdir.join("project.yaml"),
        "key: cad\nprefix: CAD\nrepos: []\n",
    )
    .unwrap();
    let repo = t.join("repo");
    fs::create_dir_all(&repo).unwrap();
    let git = |args: &[&str]| {
        let out = Command::new("git")
            .args(args)
            .current_dir(&repo)
            .output()
            .unwrap();
        assert!(out.status.success(), "git {args:?} failed");
        String::from_utf8_lossy(&out.stdout).trim().to_string()
    };
    git(&["init", "-b", "main"]);
    git(&["config", "user.email", "t@t"]);
    git(&["config", "user.name", "t"]);
    fs::write(repo.join("f"), "one").unwrap();
    git(&["add", "f"]);
    git(&["commit", "-m", "one"]);
    Rig {
        _tmp: tmp,
        pm,
        repo,
        key,
    }
}

/// One issue folder: status doing, a lane worktree+branch pair
/// recorded under `repo` like `issue start` mints them.
fn put_issue(rig: &Rig, n: u32, claim_at: Option<&str>) -> String {
    let id = format!("CAD-{n}");
    let dir = rig.pm.dir.join(&rig.key).join(&id);
    fs::create_dir_all(&dir).unwrap();
    let mut front = Front::new(&id, "t", "2026-09-28T00:00:00Z");
    front.status = "doing".to_string();
    if let Some(at) = claim_at {
        front.claim = Some(Claim {
            by: "op".to_string(),
            at: at.to_string(),
            session: None,
            last_seen: None,
            note: None,
            stale: None,
        });
    }
    front.refs.push(Ref {
        kind: "worktree".to_string(),
        path: Some(rig.repo.join(".cadence/wt/lane").display().to_string()),
        url: None,
        label: None,
        closed: None,
        worktree: None,
        cargo_target: None,
        agent: None,
    });
    front.refs.push(Ref {
        kind: "branch".to_string(),
        path: Some("cadence/lane".to_string()),
        url: None,
        label: None,
        closed: None,
        worktree: None,
        cargo_target: None,
        agent: None,
    });
    write::save_front(&dir, &front, "").unwrap();
    id
}

/// `put_issue` with a non-`doing` file status — the note-driven
/// tickets CAD-823 widened candidacy for.
fn put_issue_at(rig: &Rig, n: u32, claim_at: Option<&str>, status: &str) -> String {
    let id = put_issue(rig, n, claim_at);
    let dir = rig.pm.dir.join(&rig.key).join(&id);
    let (mut front, body) = write::load_front(&dir).unwrap();
    front.status = status.to_string();
    write::save_front(&dir, &front, &body).unwrap();
    id
}

/// A bare `backlog` issue with no worktree/branch/pr refs — the
/// probe has nothing to check, so it classifies `skipped`.
fn put_idle(rig: &Rig, n: u32) -> String {
    let id = format!("CAD-{n}");
    let dir = rig.pm.dir.join(&rig.key).join(&id);
    fs::create_dir_all(&dir).unwrap();
    let mut front = Front::new(&id, "t", "2026-09-28T00:00:00Z");
    front.status = "backlog".to_string();
    write::save_front(&dir, &front, "").unwrap();
    id
}

/// A verdict note naming `id`, timestamped by its filename.
fn verdict_note(rig: &Rig, id: &str, name: &str) {
    fs::create_dir_all(rig.pm.config.notes_dir()).unwrap();
    fs::write(
        rig.pm.config.notes_dir().join(name),
        format!("# Verdict: x\n> Issue: `{id}`\n\n## Verdict\npass\n"),
    )
    .unwrap();
}

/// Commit the issue's dir into tracker history at a pinned author
/// time — `status:` line times are author dates, so a test can
/// order a status write against a note's fixed filename stamp.
/// `20260928-120000` parses to 2026-09-28T12:00:00Z = 1790596800.
fn pm_commit(rig: &Rig, id: &str, at: i64) {
    let rel = format!("{}/{id}", rig.key);
    let date = format!("@{at} +0000");
    let out = Command::new("git")
        .arg("-C")
        .arg(&rig.pm.dir)
        .args(["-c", "user.name=t", "-c", "user.email=t@t", "add", "--"])
        .arg(&rel)
        .output()
        .unwrap();
    assert!(out.status.success(), "pm add: {out:?}");
    let out = Command::new("git")
        .arg("-C")
        .arg(&rig.pm.dir)
        .args(["-c", "user.name=t", "-c", "user.email=t@t"])
        .args(["commit", "-q", "-m", "move", "--"])
        .arg(&rel)
        .env("GIT_AUTHOR_DATE", &date)
        .env("GIT_COMMITTER_DATE", &date)
        .output()
        .unwrap();
    assert!(out.status.success(), "pm commit: {out:?}");
}

fn git(repo: &Path, args: &[&str]) -> String {
    let out = Command::new("git")
        .args(args)
        .current_dir(repo)
        .output()
        .unwrap();
    assert!(out.status.success(), "git {args:?} failed");
    String::from_utf8_lossy(&out.stdout).trim().to_string()
}

/// `cadence/lane` with one commit past main.
fn lane(repo: &Path, merged: bool) {
    git(repo, &["branch", "cadence/lane"]);
    git(repo, &["checkout", "-q", "cadence/lane"]);
    std::fs::write(repo.join("f"), "two").unwrap();
    git(repo, &["commit", "-qam", "two"]);
    git(repo, &["checkout", "-q", "main"]);
    if merged {
        git(repo, &["merge", "-q", "--no-ff", "-m", "m", "cadence/lane"]);
    }
}

fn no_gh(_: &Path, _: &str, _: Option<&str>) -> GhProbe {
    GhProbe::NoRemote
}
fn no_view(_: &Path, _: &str) -> GhProbe {
    GhProbe::Unreachable
}

fn sweep(rig: &Rig, dry: bool, pl: PrLookup<'_>, pv: PrView<'_>) -> Value {
    run_inner(&rig.pm, None, dry, "op", None, 0, None, pl, pv, None).unwrap()
}

fn status(rig: &Rig, id: &str) -> String {
    let dir = rig.pm.dir.join(&rig.key).join(id);
    let (f, _) = write::load_front(&dir).unwrap();
    f.status
}

#[test]
fn merged_lane_closes() {
    let rig = rig();
    let id = put_issue(&rig, 1, None);
    lane(&rig.repo, true);
    let out = sweep(&rig, false, &no_gh, &no_view);
    assert_eq!(status(&rig, &id), "done", "{out}");
    assert!(out["done"].as_array().unwrap().contains(&json!(id)));
}

/// CAD-1150: a CLI close finding the tracker lock busy (a claim-sweep
/// commit in progress) waits and closes; with no wait (the daemon
/// path) it reports `error` at once.
#[test]
fn busy_lock_is_waited_out_by_the_cli_close_only() {
    let rig = rig();
    let id = put_issue(&rig, 1, None);
    lane(&rig.repo, true);
    let held = rig.pm.try_lock().unwrap().expect("lock free");
    let out = sweep(&rig, false, &no_gh, &no_view);
    assert_eq!(out["rows"][0]["outcome"], json!("error"), "{out}");
    assert_eq!(status(&rig, &id), "doing");
    let (waiting_tx, waiting_rx) = std::sync::mpsc::channel();
    super::super::pmlock::WAITING.with(|observer| *observer.borrow_mut() = Some(waiting_tx));
    let releaser = std::thread::spawn(move || {
        waiting_rx
            .recv_timeout(Duration::from_secs(5))
            .expect("close never contended");
        drop(held);
    });
    let out = run_inner(
        &rig.pm,
        None,
        false,
        "op",
        None,
        0,
        None,
        &no_gh,
        &no_view,
        Some(Instant::now() + Duration::from_secs(10)),
    )
    .unwrap();
    releaser.join().unwrap();
    assert_eq!(status(&rig, &id), "done", "{out}");
}

/// CAD-1359: the check clock — `now` starts at a real base and
/// advances only through the backoff the real `try_lock` loop
/// requests, so the recorded total is the exact virtual budget
/// spent.
struct ScriptedWait {
    now: std::cell::Cell<Instant>,
    waited: std::cell::RefCell<Duration>,
}

impl write::WaitClock for ScriptedWait {
    fn now(&self) -> Instant {
        self.now.get()
    }
    fn sleep(&self, d: Duration) {
        *self.waited.borrow_mut() += d;
        self.now.set(self.now.get() + d);
    }
}

/// CAD-1153/CAD-1359: `run` creates the shared deadline — one
/// `CLI_CLOSE_LOCK_WAIT` across the whole run, not per close. The
/// scripted clock makes the real `try_lock` loop deterministic:
/// the first close spends the full budget, the second sees it
/// already spent. `run` returns the rows, not an Err, when closes
/// fail.
#[test]
fn run_shares_one_close_lock_deadline() {
    let rig = rig();
    let state = rig.repo.join("state");
    fs::create_dir_all(&state).unwrap();
    let held = rig.pm.try_lock().unwrap().expect("lock free");
    let id1 = put_issue(&rig, 60, None);
    let id2 = put_issue(&rig, 61, None);
    lane(&rig.repo, true);
    let clock = ScriptedWait {
        now: std::cell::Cell::new(Instant::now()),
        waited: std::cell::RefCell::new(Duration::ZERO),
    };
    let out = run_with_clock(&rig.pm, None, false, "op", &state, 0, &clock).unwrap();
    drop(held);
    assert_eq!(out["rows"].as_array().unwrap().len(), 2, "{out}");
    assert!(
        out["rows"]
            .as_array()
            .unwrap()
            .iter()
            .all(|r| r["outcome"] == "error"),
        "{out}"
    );
    assert!(out["errors"].as_array().unwrap().len() == 2, "{out}");
    assert!(out["finish"].is_object(), "{out}");
    assert_eq!(status(&rig, &id1), "doing");
    assert_eq!(status(&rig, &id2), "doing");
    // The exact virtual total is independent of
    // CLI_CLOSE_LOCK_WAIT's configured value: a ZERO or shortened
    // constant underspends; a fresh 30 s per close totals 60 s.
    assert_eq!(
        *clock.waited.borrow(),
        Duration::from_secs(30),
        "two closes must share one 30 s close-lock deadline"
    );
}

/// The guard that earns the gate: an unstarted branch's empty
/// diff reverse-applies, so `merge_rule` alone reports it "patch"
/// merged — a freshly claimed ticket would read as done. CAD-754's
/// own lane caught this on the first live dry run.
#[test]
fn unstarted_lane_is_not_merged() {
    let rig = rig();
    let id = put_issue(&rig, 12, None);
    git(&rig.repo, &["branch", "cadence/lane"]); // cut, never committed
    let out = sweep(&rig, false, &no_gh, &no_view);
    assert_eq!(status(&rig, &id), "doing", "{out}");
    assert_eq!(out["rows"][0]["outcome"], "open");
    assert_eq!(out["rows"][0]["reason"], "not-started");
}

#[test]
fn unmerged_lane_stays_open() {
    let rig = rig();
    let id = put_issue(&rig, 2, None);
    lane(&rig.repo, false);
    let out = sweep(&rig, false, &no_gh, &no_view);
    assert_eq!(status(&rig, &id), "doing");
    assert_eq!(out["rows"][0]["outcome"], "open");
}

#[test]
fn merged_pr_with_claim_before_merge_closes() {
    let rig = rig();
    let id = put_issue(&rig, 3, Some("2026-09-25T10:00:00Z"));
    lane(&rig.repo, false); // local tip unmerged — gh carries the evidence
    let pl = |_: &Path, _: &str, _: Option<&str>| {
        GhProbe::Ok(vec![Pr {
            number: 42,
            state: "merged".to_string(),
            merged_at: Some(time::parse_iso("2026-09-26T10:00:00Z").unwrap()),
            head_oid: git(&rig.repo, &["rev-parse", "cadence/lane"]),
            base: "main".to_string(),
        }])
    };
    let out = sweep(&rig, false, &pl, &no_view);
    assert_eq!(status(&rig, &id), "done", "{out}");
}

#[test]
fn claim_after_merge_holds() {
    let rig = rig();
    let id = put_issue(&rig, 4, Some("2026-09-27T10:00:00Z"));
    lane(&rig.repo, false);
    let pl = |_: &Path, _: &str, _: Option<&str>| {
        GhProbe::Ok(vec![Pr {
            number: 42,
            state: "merged".to_string(),
            merged_at: Some(time::parse_iso("2026-09-26T10:00:00Z").unwrap()),
            head_oid: git(&rig.repo, &["rev-parse", "cadence/lane"]),
            base: "main".to_string(),
        }])
    };
    let out = sweep(&rig, false, &pl, &no_view);
    assert_eq!(status(&rig, &id), "doing");
    assert_eq!(out["rows"][0]["outcome"], "held");
    assert_eq!(out["rows"][0]["reason"], "post-merge-claim");
}

#[test]
fn open_pr_on_the_branch_holds() {
    let rig = rig();
    let id = put_issue(&rig, 5, None);
    lane(&rig.repo, true); // merged AND an open follow-up PR
    let pl = |_: &Path, _: &str, _: Option<&str>| {
        GhProbe::Ok(vec![
            Pr {
                number: 42,
                state: "merged".to_string(),
                merged_at: Some(time::parse_iso("2026-09-26T10:00:00Z").unwrap()),
                head_oid: git(&rig.repo, &["rev-parse", "cadence/lane"]),
                base: "main".to_string(),
            },
            Pr {
                number: 43,
                state: "open".to_string(),
                merged_at: None,
                head_oid: "x".to_string(),
                base: "main".to_string(),
            },
        ])
    };
    let out = sweep(&rig, false, &pl, &no_view);
    assert_eq!(status(&rig, &id), "doing");
    assert_eq!(out["rows"][0]["reason"], "open-pr");
}

#[test]
fn claim_with_undated_merge_holds() {
    let rig = rig();
    let id = put_issue(&rig, 6, Some("2026-09-25T10:00:00Z"));
    lane(&rig.repo, true); // ancestry evidence — no mergedAt anywhere
    let out = sweep(&rig, false, &no_gh, &no_view);
    assert_eq!(status(&rig, &id), "doing");
    assert_eq!(out["rows"][0]["reason"], "claim-undated");
}

#[test]
fn closed_unmerged_pr_reports_stalled() {
    let rig = rig();
    let id = put_issue(&rig, 7, None);
    lane(&rig.repo, false);
    let pl = |_: &Path, _: &str, _: Option<&str>| {
        GhProbe::Ok(vec![Pr {
            number: 42,
            state: "closed".to_string(),
            merged_at: None,
            head_oid: "x".to_string(),
            base: "main".to_string(),
        }])
    };
    let out = sweep(&rig, false, &pl, &no_view);
    assert_eq!(status(&rig, &id), "doing");
    assert_eq!(out["rows"][0]["outcome"], "stalled");
}

#[test]
fn dry_run_writes_nothing() {
    let rig = rig();
    let id = put_issue(&rig, 8, None);
    lane(&rig.repo, true);
    let out = sweep(&rig, true, &no_gh, &no_view);
    assert_eq!(status(&rig, &id), "doing");
    assert_eq!(out["rows"][0]["outcome"], "would-close");
}

#[test]
fn ref_pr_url_merged_closes_without_lane() {
    let rig = rig();
    git(
        &rig.repo,
        &[
            "remote",
            "add",
            "origin",
            "https://github.com/favcrm/cadence.git",
        ],
    );
    let project = rig.pm.dir.join(&rig.key).join("project.yaml");
    fs::write(
        &project,
        format!(
            "key: cad\nprefix: CAD\nrepos:\n  - path: '{}'\n",
            rig.repo.display()
        ),
    )
    .unwrap();
    let id = "CAD-9".to_string();
    let dir = rig.pm.dir.join(&rig.key).join(&id);
    fs::create_dir_all(&dir).unwrap();
    let mut front = Front::new(&id, "t", "2026-09-28T00:00:00Z");
    front.status = "review".to_string();
    front.refs.push(Ref {
        kind: "pr".to_string(),
        url: Some("https://github.com/favcrm/cadence/pull/9".to_string()),
        path: None,
        label: None,
        closed: None,
        worktree: None,
        cargo_target: None,
        agent: None,
    });
    write::save_front(&dir, &front, "").unwrap();
    let merged = |base: &'static str| {
        move |_: &Path, url: &str| {
            assert_eq!(url, "https://github.com/favcrm/cadence/pull/9");
            GhProbe::Ok(vec![Pr {
                number: 9,
                state: "merged".to_string(),
                merged_at: Some(1),
                head_oid: "x".to_string(),
                base: base.to_string(),
            }])
        }
    };
    // A configured origin without a declared base or origin/HEAD
    // cannot establish which target the merge must reach.
    let out = sweep(&rig, false, &no_gh, &merged("release"));
    assert_ne!(out["rows"][0]["outcome"], "closed", "{out}");
    assert_eq!(status(&rig, &id), "review", "{out}");

    fs::write(
        &project,
        format!(
            "key: cad\nprefix: CAD\nrepos:\n  - path: '{}'\n    base: release\n",
            rig.repo.display()
        ),
    )
    .unwrap();
    let out = sweep(&rig, false, &no_gh, &merged("main"));
    assert_ne!(out["rows"][0]["outcome"], "closed", "{out}");
    assert_eq!(status(&rig, &id), "review", "{out}");

    // A declared GitHub identity can use a local mirror's origin/HEAD
    // without fetching; an identifiable different GitHub origin cannot.
    let mirror = rig._tmp.path().join("mirror.git");
    git(&rig.repo, &["init", "--bare", mirror.to_str().unwrap()]);
    git(
        &rig.repo,
        &["remote", "set-url", "origin", mirror.to_str().unwrap()],
    );
    git(
        &rig.repo,
        &[
            "symbolic-ref",
            "refs/remotes/origin/HEAD",
            "refs/remotes/origin/release",
        ],
    );
    fs::write(
        &project,
        format!(
            "key: cad\nprefix: CAD\nrepos:\n  - path: '{}'\n    remote: git@GITHUB.COM:favcrm/cadence.git\n",
            rig.repo.display()
        ),
    )
    .unwrap();
    let out = sweep(&rig, true, &no_gh, &merged("release"));
    assert_eq!(out["rows"][0]["outcome"], "would-close", "{out}");
    assert_eq!(status(&rig, &id), "review", "{out}");
    for origin in [
        "https://github.com/other/repo.git",
        "http://github.com:80/owner/other.git",
    ] {
        git(&rig.repo, &["remote", "set-url", "origin", origin]);
        let out = sweep(&rig, true, &no_gh, &merged("release"));
        assert_ne!(out["rows"][0]["outcome"], "would-close", "{out}");
        assert_eq!(status(&rig, &id), "review", "{out}");
    }
    fs::write(
        &project,
        format!(
            "key: cad\nprefix: CAD\nrepos:\n  - path: '{}'\n    base: release\n",
            rig.repo.display()
        ),
    )
    .unwrap();
    git(
        &rig.repo,
        &[
            "remote",
            "set-url",
            "origin",
            "https://github.com/favcrm/cadence.git",
        ],
    );
    git(
        &rig.repo,
        &["symbolic-ref", "--delete", "refs/remotes/origin/HEAD"],
    );

    let out = sweep(&rig, false, &no_gh, &merged("release"));
    assert_eq!(out["rows"][0]["outcome"], "closed", "{out}");
    assert_eq!(status(&rig, &id), "done", "{out}");
}

#[test]
fn recorded_merged_pr_does_not_close_a_lane_with_later_work() {
    let rig = rig();
    let id = put_issue(&rig, 10, None);
    fs::write(
        rig.pm.dir.join(&rig.key).join("project.yaml"),
        format!(
            "key: cad\nprefix: CAD\nrepos:\n  - path: '{}'\n    remote: https://github.com/favcrm/cadence\n    base: main\n",
            rig.repo.display()
        ),
    )
    .unwrap();
    lane(&rig.repo, false);
    let delivered_head = git(&rig.repo, &["rev-parse", "cadence/lane"]);
    let url = "https://github.com/favcrm/cadence/pull/10";
    let dir = rig.pm.dir.join(&rig.key).join(&id);
    let (mut front, body) = write::load_front(&dir).unwrap();
    front.refs.push(Ref {
        kind: "pr".to_string(),
        url: Some(url.to_string()),
        path: None,
        label: None,
        closed: None,
        worktree: None,
        cargo_target: None,
        agent: None,
    });
    write::save_front(&dir, &front, &body).unwrap();
    // The local main has not fetched the squash merge: the recorded
    // PR, not local ancestry or a branch lookup, supplies the evidence.
    let pv = |_: &Path, actual_url: &str| {
        assert_eq!(actual_url, url);
        GhProbe::Ok(vec![Pr {
            number: 10,
            state: "merged".to_string(),
            merged_at: Some(1),
            head_oid: delivered_head.clone(),
            base: "main".to_string(),
        }])
    };
    let out = sweep(&rig, true, &no_gh, &pv);
    assert_eq!(out["rows"][0]["outcome"], "would-close", "{out}");
    assert_eq!(status(&rig, &id), "doing", "{out}");

    git(&rig.repo, &["checkout", "-q", "cadence/lane"]);
    fs::write(rig.repo.join("f"), "three").unwrap();
    git(&rig.repo, &["commit", "-qam", "later work"]);
    git(&rig.repo, &["checkout", "-q", "main"]);
    let out = sweep(&rig, false, &no_gh, &pv);
    assert_eq!(status(&rig, &id), "doing", "{out}");
    assert!(
        out["rows"][0]["outcome"] == "open" || out["rows"][0]["outcome"] == "held",
        "{out}"
    );
}

#[test]
fn linked_squash_pr_must_target_declared_base_not_checkout() {
    let rig = rig();
    let id = put_issue(&rig, 70, None);
    fs::write(
        rig.pm.dir.join(&rig.key).join("project.yaml"),
        format!(
            "key: cad\nprefix: CAD\nrepos:\n  - path: '{}'\n    remote: https://github.com/example/repo\n    base: main\n",
            rig.repo.display()
        ),
    )
    .unwrap();
    // A local origin with no origin/HEAD, and a checkout unrelated to
    // both the lane and its configured integration branch.
    let origin = rig._tmp.path().join("origin.git");
    git(&rig.repo, &["init", "--bare", origin.to_str().unwrap()]);
    git(
        &rig.repo,
        &["remote", "add", "origin", origin.to_str().unwrap()],
    );
    lane(&rig.repo, false);
    git(&rig.repo, &["checkout", "-qb", "unrelated"]);
    let head = git(&rig.repo, &["rev-parse", "cadence/lane"]);
    let url = "https://github.com/example/repo/pull/70";
    let dir = rig.pm.dir.join(&rig.key).join(&id);
    let (mut front, body) = write::load_front(&dir).unwrap();
    front.refs.push(Ref {
        kind: "pr".to_string(),
        url: Some(url.to_string()),
        path: None,
        label: None,
        closed: None,
        worktree: None,
        cargo_target: None,
        agent: None,
    });
    write::save_front(&dir, &front, &body).unwrap();
    let wrong_base = |_: &Path, _: &str| {
        GhProbe::Ok(vec![Pr {
            number: 70,
            state: "merged".to_string(),
            merged_at: Some(1),
            head_oid: head.clone(),
            base: "unrelated".to_string(),
        }])
    };
    let state = rig._tmp.path().join("state");
    fs::create_dir_all(&state).unwrap();
    let out = run_inner(
        &rig.pm,
        None,
        true,
        "op",
        Some(&state),
        1,
        None,
        &no_gh,
        &wrong_base,
        None,
    )
    .unwrap();
    assert_ne!(out["rows"][0]["outcome"], "would-close", "{out}");
    assert_eq!(status(&rig, &id), "doing", "{out}");
    assert!(
        out["cleanup_deferred"]
            .as_array()
            .unwrap()
            .contains(&json!(id)),
        "{out}"
    );
    assert!(
        out["finish"]["rows"].as_array().unwrap().is_empty(),
        "{out}"
    );

    // Only the PR base changes; exact-head squash evidence must be
    // accepted even though main has not fetched the merge.
    let correct_base = |_: &Path, _: &str| {
        GhProbe::Ok(vec![Pr {
            number: 70,
            state: "merged".to_string(),
            merged_at: Some(1),
            head_oid: head.clone(),
            base: "main".to_string(),
        }])
    };
    // A PR in another repository can have the same head and base;
    // it must not prove delivery of this lane.
    let (mut front, body) = write::load_front(&dir).unwrap();
    front.refs.iter_mut().find(|r| r.kind == "pr").unwrap().url =
        Some("https://github.com/other/repo/pull/70".to_string());
    write::save_front(&dir, &front, &body).unwrap();
    let out = sweep(&rig, false, &no_gh, &correct_base);
    assert_ne!(out["rows"][0]["outcome"], "closed", "{out}");
    assert_eq!(status(&rig, &id), "doing", "{out}");
    front.refs.iter_mut().find(|r| r.kind == "pr").unwrap().url = Some(url.to_string());
    write::save_front(&dir, &front, &body).unwrap();

    let out = sweep(&rig, true, &no_gh, &correct_base);
    assert_eq!(out["rows"][0]["outcome"], "would-close", "{out}");
    assert_eq!(status(&rig, &id), "doing", "{out}");

    // A recorded but absent lane cannot be its own integration target,
    // including when the local origin is a file mirror of the named repo.
    git(&rig.repo, &["branch", "-D", "cadence/lane"]);
    let out = sweep(&rig, true, &no_gh, &correct_base);
    assert_eq!(out["rows"][0]["outcome"], "would-close", "{out}");
    assert_eq!(status(&rig, &id), "doing", "{out}");
    fs::write(
        rig.pm.dir.join(&rig.key).join("project.yaml"),
        format!(
            "key: cad\nprefix: CAD\nrepos:\n  - path: '{}'\n    remote: https://github.com/example/repo\n    base: cadence/lane\n",
            rig.repo.display()
        ),
    )
    .unwrap();
    let self_target = |_: &Path, _: &str| {
        GhProbe::Ok(vec![Pr {
            number: 70,
            state: "merged".to_string(),
            merged_at: Some(1),
            head_oid: head.clone(),
            base: "cadence/lane".to_string(),
        }])
    };
    let out = sweep(&rig, false, &no_gh, &self_target);
    assert_ne!(out["rows"][0]["outcome"], "closed", "{out}");
    assert_eq!(status(&rig, &id), "doing", "{out}");

    // The recorded managed path remains authoritative even when its
    // repo checkout has disappeared since the lane was recorded.
    fs::rename(&rig.repo, rig._tmp.path().join("repo-moved")).unwrap();
    let out = sweep(&rig, false, &no_gh, &self_target);
    assert_ne!(out["rows"][0]["outcome"], "closed", "{out}");
    assert_eq!(status(&rig, &id), "doing", "{out}");
    fs::write(
        rig.pm.dir.join(&rig.key).join("project.yaml"),
        format!(
            "key: cad\nprefix: CAD\nrepos:\n  - path: '{}'\n    remote: https://github.com/example/repo\n    base: main\n",
            rig.repo.display()
        ),
    )
    .unwrap();
    let out = sweep(&rig, true, &no_gh, &correct_base);
    assert_eq!(out["rows"][0]["outcome"], "would-close", "{out}");
    assert_eq!(status(&rig, &id), "doing", "{out}");

    // The same PR cannot authorize a write if the missing root
    // reappears between probing and the locked Done transition.
    let consulted = std::cell::Cell::new(false);
    let restored_root = |cwd: &Path, actual_url: &str| {
        consulted.set(true);
        fs::rename(rig._tmp.path().join("repo-moved"), &rig.repo).unwrap();
        correct_base(cwd, actual_url)
    };
    let out = sweep(&rig, false, &no_gh, &restored_root);
    assert!(consulted.get(), "{out}");
    assert!(rig.repo.is_dir());
    assert_ne!(out["rows"][0]["outcome"], "closed", "{out}");
    assert!(out["done"].as_array().unwrap().is_empty(), "{out}");
    assert_eq!(status(&rig, &id), "doing", "{out}");
}

#[test]
fn finish_sweep_requires_verified_target_for_live_lane() {
    let rig = rig();
    let id = put_issue(&rig, 72, None);
    let project = rig.pm.dir.join(&rig.key).join("project.yaml");
    let project_config = |base: &str| {
        format!(
            "key: cad\nprefix: CAD\nrepos:\n  - path: '{}'\n{base}",
            rig.repo.display()
        )
    };
    fs::write(&project, project_config("")).unwrap();
    git(
        &rig.repo,
        &[
            "remote",
            "add",
            "origin",
            "https://github.com/example/repo.git",
        ],
    );
    lane(&rig.repo, true);
    // Record the already-merged target locally without fetching or
    // creating origin/HEAD. Only the project base changes below.
    git(
        &rig.repo,
        &["update-ref", "refs/remotes/origin/main", "refs/heads/main"],
    );
    let checkout = rig.repo.join(".cadence/wt/lane");
    fs::create_dir_all(checkout.parent().unwrap()).unwrap();
    git(
        &rig.repo,
        &[
            "worktree",
            "add",
            checkout.to_str().unwrap(),
            "cadence/lane",
        ],
    );
    // A fresh checkout is considered active; age its tracked file
    // so the control reaches the finish guard as an idle lane.
    fs::File::open(checkout.join("f"))
        .unwrap()
        .set_modified(std::time::SystemTime::UNIX_EPOCH)
        .unwrap();
    let head = git(&rig.repo, &["rev-parse", "refs/heads/cadence/lane"]);
    let state = rig._tmp.path().join("state");
    fs::create_dir_all(&state).unwrap();

    let out = finish::sweep_selected(&rig.pm, &[&id], false, true, "op", &state).unwrap();
    assert_eq!(out["rows"][0]["outcome"], "skipped", "{out}");
    assert_eq!(
        out["rows"][0]["reason"],
        "integration target unverified — set repos[].base or restore origin/HEAD",
        "{out}"
    );
    assert!(checkout.is_dir());
    assert_eq!(
        git(&rig.repo, &["rev-parse", "refs/heads/cadence/lane"]),
        head
    );
    let dir = rig.pm.dir.join(&rig.key).join(&id);
    let (front, _) = write::load_front(&dir).unwrap();
    for kind in ["worktree", "branch"] {
        assert!(front
            .refs
            .iter()
            .any(|r| r.kind == kind && r.closed != Some(true)));
    }

    fs::write(&project, project_config("    base: main\n")).unwrap();
    let out = finish::sweep_selected(&rig.pm, &[&id], false, true, "op", &state).unwrap();
    assert_eq!(out["rows"][0]["outcome"], "would-finish", "{out}");
    assert!(checkout.is_dir());
    assert_eq!(
        git(&rig.repo, &["rev-parse", "refs/heads/cadence/lane"]),
        head
    );
}

#[test]
fn changed_declared_target_cannot_commit_reconcile_close() {
    let rig = rig();
    let id = put_issue(&rig, 71, None);
    let project = rig.pm.dir.join(&rig.key).join("project.yaml");
    let project_with_base = |base: &str| {
        format!(
            "key: cad\nprefix: CAD\nrepos:\n  - path: '{}'\n    remote: https://github.com/example/repo\n    base: {base}\n",
            rig.repo.display()
        )
    };
    fs::write(&project, project_with_base("main")).unwrap();
    let origin = rig._tmp.path().join("origin.git");
    git(&rig.repo, &["init", "--bare", origin.to_str().unwrap()]);
    git(
        &rig.repo,
        &["remote", "add", "origin", origin.to_str().unwrap()],
    );
    lane(&rig.repo, false);
    git(&rig.repo, &["branch", "release"]);
    let head = git(&rig.repo, &["rev-parse", "cadence/lane"]);
    let url = "https://github.com/example/repo/pull/71";
    let dir = rig.pm.dir.join(&rig.key).join(&id);
    let (mut front, body) = write::load_front(&dir).unwrap();
    front.refs.push(Ref {
        kind: "pr".to_string(),
        url: Some(url.to_string()),
        path: None,
        label: None,
        closed: None,
        worktree: None,
        cargo_target: None,
        agent: None,
    });
    write::save_front(&dir, &front, &body).unwrap();
    pm_commit(&rig, &id, 1_790_553_600);
    let tracker_head = git(&rig.pm.dir, &["rev-parse", "HEAD"]);
    let no_listed_prs = |_: &Path, _: &str, _: Option<&str>| GhProbe::Ok(vec![]);
    let matching_pr = || {
        GhProbe::Ok(vec![Pr {
            number: 71,
            state: "merged".to_string(),
            merged_at: Some(1),
            head_oid: head.clone(),
            base: "main".to_string(),
        }])
    };
    let control = |_: &Path, _: &str| matching_pr();
    let out = sweep(&rig, true, &no_listed_prs, &control);
    assert_eq!(out["rows"][0]["outcome"], "would-close", "{out}");

    // The old target was captured before the linked PR lookup; change
    // the declaration while supplying that same positive evidence.
    let consulted = std::cell::Cell::new(false);
    let moved_target = |_: &Path, _: &str| {
        consulted.set(true);
        fs::write(&project, project_with_base("release")).unwrap();
        matching_pr()
    };
    let out = sweep(&rig, false, &no_listed_prs, &moved_target);
    assert!(consulted.get(), "{out}");
    assert_eq!(status(&rig, &id), "doing", "{out}");
    assert!(out["done"].as_array().unwrap().is_empty(), "{out}");
    assert_eq!(
        git(&rig.pm.dir, &["rev-parse", "HEAD"]),
        tracker_head,
        "{out}"
    );

    // The issue can gain another lane while the PR lookup is in
    // flight without changing status. The earlier evidence must
    // not authorize a Done write for the new binding.
    fs::write(&project, project_with_base("main")).unwrap();
    let out = sweep(&rig, true, &no_listed_prs, &control);
    assert_eq!(out["rows"][0]["outcome"], "would-close", "{out}");
    let consulted = std::cell::Cell::new(false);
    let moved_binding = |_: &Path, _: &str| {
        consulted.set(true);
        let (mut front, body) = write::load_front(&dir).unwrap();
        let mut worktree = front
            .refs
            .iter()
            .find(|r| r.kind == "worktree")
            .unwrap()
            .clone();
        worktree.path = Some(rig.repo.join(".cadence/wt/new-lane").display().to_string());
        let mut branch = front
            .refs
            .iter()
            .find(|r| r.kind == "branch")
            .unwrap()
            .clone();
        branch.path = Some("cadence/new-lane".to_string());
        front.refs.extend([worktree, branch]);
        write::save_front(&dir, &front, &body).unwrap();
        matching_pr()
    };
    let out = sweep(&rig, false, &no_listed_prs, &moved_binding);
    assert!(consulted.get(), "{out}");
    assert_eq!(status(&rig, &id), "doing", "{out}");
    assert!(out["done"].as_array().unwrap().is_empty(), "{out}");
    assert_eq!(
        git(&rig.pm.dir, &["rev-parse", "HEAD"]),
        tracker_head,
        "{out}"
    );
}

/// CAD-823 follow-up (Devin Review on #597): a ticket whose file
/// never left `backlog` still closes when its notes derive
/// `review` and the lane merged — a verdict can no longer fake
/// `done`, so candidacy follows the derived status.
#[test]
fn merged_lane_closes_note_driven_backlog() {
    let rig = rig();
    let id = put_issue_at(&rig, 20, None, "backlog");
    fs::create_dir_all(rig.pm.config.notes_dir()).unwrap();
    fs::write(
        rig.pm
            .config
            .notes_dir()
            .join("20260928-120000-x-verdict.md"),
        format!("# Verdict: x\n> Issue: `{id}`\n\n## Verdict\npass\n"),
    )
    .unwrap();
    lane(&rig.repo, true);
    let out = sweep(&rig, false, &no_gh, &no_view);
    assert_eq!(status(&rig, &id), "done", "{out}");
    assert!(out["done"].as_array().unwrap().contains(&json!(id)));
}

/// Same shape, nothing merged: the note-derived `review` makes it
/// a candidate but no evidence means no write — the file stays
/// `backlog`.
#[test]
fn unmerged_lane_keeps_note_driven_backlog() {
    let rig = rig();
    let id = put_issue_at(&rig, 21, None, "backlog");
    fs::create_dir_all(rig.pm.config.notes_dir()).unwrap();
    fs::write(
        rig.pm
            .config
            .notes_dir()
            .join("20260928-120000-x-verdict.md"),
        format!("# Verdict: x\n> Issue: `{id}`\n\n## Verdict\npass\n"),
    )
    .unwrap();
    lane(&rig.repo, false);
    let out = sweep(&rig, false, &no_gh, &no_view);
    assert_eq!(status(&rig, &id), "backlog", "{out}");
    assert_eq!(out["rows"][0]["outcome"], "open");
}

/// The notes arm is only as fresh as its newest note: a `status:`
/// write that landed *after* it — the operator parking or
/// re-opening the ticket — wins, and a merged lane must not
/// re-close the file. The note stamps 12:00Z; the status write is
/// committed an hour later.
#[test]
fn status_move_newer_than_the_note_is_not_reclosed() {
    let rig = rig();
    let id = put_issue_at(&rig, 30, None, "backlog");
    verdict_note(&rig, &id, "20260928-120000-x-verdict.md");
    pm_commit(&rig, &id, 1_790_600_400); // 2026-09-28T13:00:00Z
    lane(&rig.repo, true);
    let out = sweep(&rig, false, &no_gh, &no_view);
    assert_eq!(status(&rig, &id), "backlog", "{out}");
    assert!(out["done"].as_array().unwrap().is_empty(), "{out}");
    assert!(out["rows"].as_array().unwrap().is_empty(), "{out}");
}

/// The converse: the note landing *after* the last `status:` write
/// is the fresher signal, so the merged lane still closes the
/// parked-back ticket.
#[test]
fn note_newer_than_the_status_write_closes_on_merge() {
    let rig = rig();
    let id = put_issue_at(&rig, 31, None, "backlog");
    pm_commit(&rig, &id, 1_790_553_600); // 2026-09-28T00:00:00Z
    verdict_note(&rig, &id, "20260928-120000-x-verdict.md");
    lane(&rig.repo, true);
    let out = sweep(&rig, false, &no_gh, &no_view);
    assert_eq!(status(&rig, &id), "done", "{out}");
}

/// A ref-less candidate classifies `skipped` without spending the
/// per-tick budget — otherwise a run of note-driven idle tickets
/// ahead of a real candidate would starve it forever.
#[test]
fn ref_less_candidates_never_starve_the_batch() {
    let rig = rig();
    for n in 10..40 {
        let id = put_idle(&rig, n);
        verdict_note(&rig, &id, &format!("20260928-120000-{n}-verdict.md"));
    }
    // CAD-99 sorts after all the idles and carries real refs.
    let id = put_issue(&rig, 99, None);
    lane(&rig.repo, true);
    let out = run_inner(
        &rig.pm, None, false, "op", None, 5, None, &no_gh, &no_view, None,
    )
    .unwrap();
    assert_eq!(status(&rig, &id), "done", "{out}");
    assert_eq!(out["classified"], 1, "{out}");
    let skipped = out["rows"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|r| r["outcome"] == "skipped")
        .count();
    assert_eq!(skipped, 30, "{out}");
}

/// CAD-878: a history-walk failure must surface on the sweep and
/// hold every note-driven candidate fail-closed — never widen on
/// an unknown park decision. The injected failure makes the arm
/// unreachable for the sweep's duration; the output says why.
#[test]
fn history_failure_parks_note_driven_and_reports() {
    let rig = rig();
    let id = put_issue_at(&rig, 40, None, "backlog");
    verdict_note(&rig, &id, "20260928-120000-x-verdict.md");
    lane(&rig.repo, true);
    let boom = |_: &Path, _: Duration| -> std::result::Result<LineTimes, String> {
        Err("tracker line times: git log HEAD failed".to_string())
    };
    let out = run_inner_with(
        &rig.pm,
        None,
        false,
        "op",
        None,
        0,
        None,
        &no_gh,
        &no_view,
        None,
        &write::RealWait,
        &boom,
    )
    .unwrap();
    // Note-driven and not provably fresh → excluded entirely, the
    // file keeps its parked status, and the sweep says why.
    assert_eq!(status(&rig, &id), "backlog", "{out}");
    assert!(out["rows"].as_array().unwrap().is_empty(), "{out}");
    assert!(out["done"].as_array().unwrap().is_empty(), "{out}");
    assert_eq!(out["history"]["state"], "failed", "{out}");
    let err = out["history"]["error"].as_str().unwrap_or("");
    assert!(err.contains("git log"), "{out}");
}

/// A file `doing`/`review` ticket does not need the notes arm, so
/// a failed history walk must not hold it back: only the
/// note-derived candidates park.
#[test]
fn history_failure_still_classifies_file_driven() {
    let rig = rig();
    let id = put_issue(&rig, 41, None); // file status doing
    lane(&rig.repo, true);
    let boom = |_: &Path, _: Duration| -> std::result::Result<LineTimes, String> {
        Err("tracker line times: out of time".to_string())
    };
    let out = run_inner_with(
        &rig.pm,
        None,
        false,
        "op",
        None,
        0,
        None,
        &no_gh,
        &no_view,
        None,
        &write::RealWait,
        &boom,
    )
    .unwrap();
    assert_eq!(status(&rig, &id), "done", "{out}");
    assert_eq!(out["history"]["state"], "failed", "{out}");
}

/// Recovery: the same parked ticket regains candidacy once the
/// history load succeeds again — the failure parked it, it did
/// not disqualify it.
#[test]
fn history_recovery_restores_note_driven_candidacy() {
    let rig = rig();
    let id = put_issue_at(&rig, 42, None, "backlog");
    verdict_note(&rig, &id, "20260928-120000-x-verdict.md");
    lane(&rig.repo, true);
    let boom = |_: &Path, _: Duration| -> std::result::Result<LineTimes, String> {
        Err("tracker line times: git log HEAD failed".to_string())
    };
    let out = run_inner_with(
        &rig.pm,
        None,
        false,
        "op",
        None,
        0,
        None,
        &no_gh,
        &no_view,
        None,
        &write::RealWait,
        &boom,
    )
    .unwrap();
    assert_eq!(status(&rig, &id), "backlog", "{out}");
    // Next sweep: the walk answers again, the fresh note admits
    // the arm and the merged lane closes the ticket.
    let out = sweep(&rig, false, &no_gh, &no_view);
    assert_eq!(status(&rig, &id), "done", "{out}");
    assert_eq!(out["history"]["state"], "ok", "{out}");
}

/// The reported error is single-line and bounded — the daemon log
/// and CLI row print it verbatim.
#[test]
fn history_error_is_one_scrubbed_line() {
    let rig = rig();
    put_issue(&rig, 43, None);
    let boom = |_: &Path, _: Duration| -> std::result::Result<LineTimes, String> {
        Err("tracker line times: spawn git: first\nsecond\nthird".to_string())
    };
    let out = run_inner_with(
        &rig.pm,
        None,
        false,
        "op",
        None,
        0,
        None,
        &no_gh,
        &no_view,
        None,
        &write::RealWait,
        &boom,
    )
    .unwrap();
    let err = out["history"]["error"].as_str().unwrap_or("");
    assert_eq!(err, "tracker line times: spawn git: first", "{err}");
    assert!(!err.contains('\n'), "{err}");
}

#[test]
fn containers_never_classified() {
    let rig = rig();
    let parent = put_issue(&rig, 10, None);
    // A child makes CAD-10 a rollup — its doing is derived.
    let kid = "CAD-11".to_string();
    let dir = rig.pm.dir.join(&rig.key).join(&kid);
    fs::create_dir_all(&dir).unwrap();
    let mut front = Front::new(&kid, "t", "2026-09-28T00:00:00Z");
    front.status = "backlog".to_string();
    front.parent = Some(parent.clone());
    write::save_front(&dir, &front, "").unwrap();
    lane(&rig.repo, true);
    let out = sweep(&rig, false, &no_gh, &no_view);
    assert_eq!(status(&rig, &parent), "doing", "{out}");
    assert_eq!(out["classified"], 0);
}
