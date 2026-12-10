//! CAD-2178 independent acceptance: hosted `issue finish` deletes a worktree
//! and a branch, so the bad case must be refused by the real guard. Written
//! from the ticket, not from the implementation.
//!
//! Real temp git repos (with a bare origin), a real ledger file and the real
//! release code. The dirty, merged and flag cases enter through the actual
//! `issue finish` routing for a hosted org (`run_with_finish`); the rest call
//! `finish_guidance::release`, the function that routing hands over to.
//! A fresh checkout is "recently active" for 30 minutes, so every fixture ages
//! the mtimes of the lane's files; otherwise that block would hide the guard
//! under test.

use super::*;
use cadence_agent::issue::cli::IssueAction;
use cadence_ops::local_assignment::{finish_guidance, CoordHttp, Coordinator, Reply};
use std::cell::{Cell, RefCell};
use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::rc::Rc;
use std::time::{Duration, SystemTime};

const ORG: &str = "ws_accept";
const ISSUE: &str = "CAD-1";

struct FakeRemote(Rc<Cell<usize>>);
impl CoordHttp for FakeRemote {
    fn send(&mut self, _: &str, _: &str, _: Option<&Value>) -> Result<Reply> {
        self.0.set(self.0.get() + 1);
        Err(Error::rejected("unexpected remote call"))
    }
}

fn git(dir: &Path, args: &[&str]) -> String {
    let out = Command::new("git")
        .arg("-C")
        .arg(dir)
        .args(args)
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "git {args:?}: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8(out.stdout).unwrap().trim().to_owned()
}

fn git_ok(dir: &Path, args: &[&str]) -> bool {
    Command::new("git")
        .arg("-C")
        .arg(dir)
        .args(args)
        .output()
        .unwrap()
        .status
        .success()
}

#[derive(Clone, Copy, PartialEq)]
enum Shape {
    /// Lane work landed on origin/main as one squash commit: ancestry is gone,
    /// the patch is applied.
    Squash,
    /// Lane work landed by fast-forward.
    FastForward,
    /// Lane work is on origin as the lane branch only; main never got it.
    PushedOnly,
}

fn lane_work(repo: &Path, lane: &Path, shape: Shape) {
    for name in ["a", "b"] {
        fs::write(lane.join(name), format!("{name}\n")).unwrap();
        git(lane, &["add", name]);
        git(lane, &["commit", "-m", name]);
    }
    match shape {
        Shape::Squash => {
            git(repo, &["merge", "--squash", "cadence/test"]);
            git(repo, &["commit", "-m", "squashed lane"]);
            git(repo, &["push", "origin", "main"]);
            assert!(
                !git_ok(
                    repo,
                    &["merge-base", "--is-ancestor", "cadence/test", "main"]
                ),
                "squash fixture must have lost ancestry"
            );
        }
        Shape::FastForward => {
            git(repo, &["merge", "--ff-only", "cadence/test"]);
            git(repo, &["push", "origin", "main"]);
        }
        Shape::PushedOnly => {
            git(lane, &["push", "origin", "cadence/test"]);
            assert!(git_ok(
                repo,
                &["rev-parse", "--verify", "refs/remotes/origin/cadence/test"]
            ));
        }
    }
}

struct Fx {
    _tmp: tempfile::TempDir,
    repo: PathBuf,
    lane: PathBuf,
    auth: PathBuf,
    state: PathBuf,
    calls: Rc<Cell<usize>>,
}

/// What the ledger records for the lane's attempt.
struct Rec {
    issue: &'static str,
    state: &'static str,
    claim: Option<&'static str>,
    lane_claim: Option<&'static str>,
    generation: Option<u64>,
    lane_generation: Option<u64>,
    fenced: bool,
    worktree: Option<PathBuf>,
}

impl Rec {
    fn ended(fx: &Fx) -> Rec {
        Rec {
            issue: ISSUE,
            state: "result",
            claim: Some("hlc_test"),
            lane_claim: Some("hlc_test"),
            generation: Some(1),
            lane_generation: Some(1),
            fenced: false,
            worktree: Some(fx.lane.clone()),
        }
    }
}

fn age(dir: &Path) {
    let past = SystemTime::now() - Duration::from_secs(2 * 3600);
    for entry in fs::read_dir(dir).unwrap() {
        let entry = entry.unwrap();
        let path = entry.path();
        let kind = entry.file_type().unwrap();
        if kind.is_dir() {
            if entry.file_name() != ".git" {
                age(&path);
            }
        } else if kind.is_file() {
            fs::OpenOptions::new()
                .write(true)
                .open(&path)
                .unwrap()
                .set_modified(past)
                .unwrap();
        }
    }
}

impl Fx {
    fn new(shape: Shape) -> Fx {
        Fx::build(move |repo, lane| lane_work(repo, lane, shape))
    }

    fn build(f: impl FnOnce(&Path, &Path)) -> Fx {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        let (repo, origin) = (root.join("repo"), root.join("origin.git"));
        let (auth, state) = (root.join("auth"), root.join("state"));
        for dir in [&repo, &auth, &state] {
            fs::create_dir(dir).unwrap();
            fs::set_permissions(dir, fs::Permissions::from_mode(0o700)).unwrap();
        }
        git(root, &["init", "--bare", "-b", "main", "origin.git"]);
        git(&repo, &["init", "-b", "main"]);
        for (k, v) in [
            ("user.email", "t@t"),
            ("user.name", "t"),
            ("commit.gpgsign", "false"),
        ] {
            git(&repo, &["config", k, v]);
        }
        fs::write(repo.join("file"), "base\n").unwrap();
        fs::create_dir_all(repo.join(".git/info")).unwrap();
        fs::write(repo.join(".git/info/exclude"), ".cadence/\n").unwrap();
        fs::write(repo.join(".gitignore"), "target/\ndocs/*\n.env\n").unwrap();
        git(&repo, &["add", ".gitignore"]);
        git(&repo, &["add", "file"]);
        git(&repo, &["commit", "-m", "base"]);
        git(
            &repo,
            &["remote", "add", "origin", origin.to_str().unwrap()],
        );
        git(&repo, &["push", "origin", "main"]);
        git(
            &repo,
            &[
                "symbolic-ref",
                "refs/remotes/origin/HEAD",
                "refs/remotes/origin/main",
            ],
        );
        let lane = repo.join(".cadence/wt/test");
        fs::create_dir_all(lane.parent().unwrap()).unwrap();
        git(
            &repo,
            &[
                "worktree",
                "add",
                "-b",
                "cadence/test",
                lane.to_str().unwrap(),
                "main",
            ],
        );
        f(&repo, &lane);
        git(&repo, &["push", "origin", "main"]);
        age(&lane);
        let fx = Fx {
            _tmp: tmp,
            repo,
            lane,
            auth,
            state,
            calls: Rc::new(Cell::new(0)),
        };
        fx.ledger(&Rec::ended(&fx));
        fx
    }

    fn ledger(&self, rec: &Rec) {
        let attempt = serde_json::json!({
            "operation_id": "op_test", "issue_id": rec.issue, "action": "start",
            "target": null, "assignment_id": "hla_test", "generation": rec.generation,
            "claim_id": rec.claim, "state": rec.state, "fenced": rec.fenced,
            "reassign_operation_id": null, "worktree": rec.worktree,
            "lane": rec.worktree.as_ref().map(|_| "test"),
            "lane_claim": rec.lane_claim, "lane_generation": rec.lane_generation
        });
        let ledger = serde_json::json!({
            "version": 1, "client_agent_id": "la_accept", "repo": null, "alias": null,
            "attempts": {"test": attempt}, "origins": {}
        });
        let path = self.auth.join(format!("local-assign-{ORG}.json"));
        fs::write(&path, serde_json::to_vec_pretty(&ledger).unwrap()).unwrap();
        fs::set_permissions(&path, fs::Permissions::from_mode(0o600)).unwrap();
    }

    fn coord(&self) -> Coordinator<FakeRemote> {
        Coordinator::new(
            FakeRemote(self.calls.clone()),
            ORG.into(),
            self.auth.clone(),
        )
        .unwrap()
    }

    fn release(&self) -> Result<Value> {
        finish_guidance::release(&self.coord(), ISSUE, None, &self.state)
    }

    fn intact(&self) {
        assert!(self.lane.is_dir(), "lane directory was removed");
        assert!(
            git(&self.repo, &["worktree", "list", "--porcelain"])
                .contains(self.lane.to_str().unwrap()),
            "lane no longer registered"
        );
        assert!(
            git_ok(
                &self.repo,
                &["rev-parse", "--verify", "refs/heads/cadence/test"]
            ),
            "local branch was deleted"
        );
        assert_eq!(self.calls.get(), 0, "no remote call is allowed");
    }

    fn gone(&self) {
        assert!(!self.lane.exists(), "lane directory should be gone");
        assert!(
            !git(&self.repo, &["worktree", "list", "--porcelain"])
                .contains(self.lane.to_str().unwrap()),
            "lane still registered"
        );
        assert!(
            !git_ok(
                &self.repo,
                &["rev-parse", "--verify", "refs/heads/cadence/test"]
            ),
            "local branch should be deleted"
        );
    }
}

#[derive(Default, Clone, Copy)]
struct Flags {
    force: bool,
    keep_branch: bool,
    remote: bool,
    merged: bool,
    dry_run: bool,
}

/// `cadence --org <hosted> issue finish CAD-1 [flags]` through the real
/// remote routing. The closure only supplies the coordinator; everything the
/// command does with a hosted org happens in `run_with_finish`.
fn cli_finish(fx: &Fx, flags: Flags) -> (Result<i32>, Option<Value>) {
    let command = Commands::Issue {
        action: IssueAction::Finish {
            id: Some(ISSUE.into()),
            worktree: None,
            force: flags.force,
            keep_branch: flags.keep_branch,
            remote: flags.remote,
            merged: flags.merged,
            project: None,
            dry_run: flags.dry_run,
            json: false,
        },
    };
    let target = RemoteTarget {
        org: "synthetic".into(),
        endpoint: "https://synthetic.cadencecloud.app".into(),
        org_id: ORG.into(),
        identity: None,
    };
    let coord = fx.coord();
    let out = RefCell::new(None);
    let result = run_with_finish(
        target,
        command,
        1,
        Some(fx.state.clone()),
        Some("issue finish".into()),
        |_, issue, worktree, state| {
            let value = finish_guidance::release(&coord, issue, worktree, state.unwrap())?;
            *out.borrow_mut() = Some(value.clone());
            Ok(value)
        },
        eprint_line,
    );
    (result, out.into_inner())
}

fn refusal(result: Result<impl std::fmt::Debug>) -> String {
    let message = result.expect_err("must be refused").to_string();
    assert!(!message.contains("reconcile"), "{message}");
    message
}

/// Case: A dirty lane is refused through `issue finish`; the guard named is the
/// uncommitted-changes one, not a downstream git failure.
#[test]
fn dirty_lane_is_refused_and_left_intact() {
    let fx = Fx::new(Shape::FastForward);
    fs::write(fx.lane.join("a"), "uncommitted edit\n").unwrap();
    age(&fx.lane);
    let (result, released) = cli_finish(&fx, Flags::default());
    let message = refusal(result);
    assert!(message.contains("uncommitted"), "{message}");
    assert!(!message.contains("pass --force"), "{message}");
    assert!(released.is_none());
    fx.intact();
}

struct Reap(std::process::Child);
impl Drop for Reap {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

/// Case: A process whose cwd is inside the lane blocks release.
#[test]
fn process_inside_the_lane_is_refused() {
    let fx = Fx::new(Shape::FastForward);
    let child = Reap(
        Command::new("sleep")
            .arg("600")
            .current_dir(&fx.lane)
            .spawn()
            .unwrap(),
    );
    let message = refusal(fx.release());
    assert!(message.contains(&child.0.id().to_string()), "{message}");
    assert!(message.contains("cwd"), "{message}");
    fx.intact();
}

/// Case: An assignment that is still running or blocked is a turn inside the
/// lane.
#[test]
fn unfinished_assignment_is_refused() {
    let fx = Fx::new(Shape::FastForward);
    for state in ["running", "blocked"] {
        let mut rec = Rec::ended(&fx);
        rec.state = state;
        fx.ledger(&rec);
        let message = refusal(fx.release());
        assert!(message.contains("not ended"), "{state}: {message}");
        fx.intact();
    }
}

/// Case: Work that exists only on origin's lane branch is refused: stricter
/// than native finish, which accepts "pushed".
#[test]
fn unmerged_but_pushed_branch_is_refused() {
    let fx = Fx::new(Shape::PushedOnly);
    let message = refusal(fx.release());
    assert!(message.contains("not shown merged"), "{message}");
    fx.intact();
}

/// Case: A merged, clean, idle lane releases through `issue finish`: the
/// tip is on origin/main (fast-forward shape, non-GitHub origin).
#[test]
fn merged_clean_idle_lane_is_released_through_issue_finish() {
    let fx = Fx::new(Shape::FastForward);
    fx.intact();
    let (result, value) = cli_finish(&fx, Flags::default());
    assert_eq!(result.unwrap(), 0);
    let value = value.expect("routing must reach the release");
    assert_eq!(value["finished"], true, "{value}");
    assert_eq!(value["merged_by"], "ancestry", "{value}");
    fx.gone();
}

/// Case: Options that would widen or soften the release are refused before any
/// removal, even on a lane that would otherwise release.
#[test]
fn widening_flags_are_refused_and_remove_nothing() {
    let fx = Fx::new(Shape::FastForward);
    for (name, flags) in [
        (
            "--force",
            Flags {
                force: true,
                ..Flags::default()
            },
        ),
        (
            "--keep-branch",
            Flags {
                keep_branch: true,
                ..Flags::default()
            },
        ),
        (
            "--remote",
            Flags {
                remote: true,
                ..Flags::default()
            },
        ),
        (
            "--merged",
            Flags {
                merged: true,
                ..Flags::default()
            },
        ),
        (
            "--dry-run",
            Flags {
                dry_run: true,
                ..Flags::default()
            },
        ),
    ] {
        let (result, released) = cli_finish(&fx, flags);
        let message = refusal(result);
        assert!(message.contains(name), "{name}: {message}");
        assert!(released.is_none(), "{name} reached the release");
        fx.intact();
    }
}

/// Case: A lane the ledger cannot vouch for is refused, naming the manual path.
#[test]
fn unbound_or_mismatched_lane_is_refused_with_the_manual_path() {
    type Edit = fn(&mut Rec, &Fx);
    let edits: [(&str, Edit); 9] = [
        ("other issue", |r, _| r.issue = "CAD-9"),
        ("claim mismatch", |r, _| r.lane_claim = Some("hlc_other")),
        ("generation mismatch", |r, _| r.lane_generation = Some(2)),
        ("fenced, assignment still live", |r, _| {
            r.fenced = true;
            r.state = "running";
        }),
        ("fenced and ended, claim mismatch", |r, _| {
            r.fenced = true;
            r.lane_claim = Some("hlc_other");
        }),
        ("fenced and ended, generation mismatch", |r, _| {
            r.fenced = true;
            r.lane_generation = Some(2);
        }),
        ("no lane fields", |r, _| {
            r.worktree = None;
            r.claim = None;
        }),
        ("path outside the layout", |r, fx| {
            let outside = fx.repo.join("elsewhere");
            git(
                &fx.repo,
                &[
                    "worktree",
                    "add",
                    "-b",
                    "cadence/other",
                    outside.to_str().unwrap(),
                    "main",
                ],
            );
            r.worktree = Some(outside);
        }),
        ("not a checkout", |r, fx| {
            let dir = fx.repo.parent().unwrap().join("plain");
            fs::create_dir(&dir).unwrap();
            r.worktree = Some(dir);
        }),
    ];
    for (name, edit) in edits {
        let fx = Fx::new(Shape::FastForward);
        let mut rec = Rec::ended(&fx);
        edit(&mut rec, &fx);
        fx.ledger(&rec);
        let message = refusal(fx.release());
        assert!(
            message.contains("git worktree remove"),
            "{name}: manual path missing: {message}"
        );
        fx.intact();
    }
}

/// An assignment cancelled with `reassign --cancel` is ended and fenced; with
/// every binding field intact its merged lane releases.
#[test]
fn cancelled_fenced_row_with_intact_binding_releases() {
    let fx = Fx::new(Shape::FastForward);
    let mut rec = Rec::ended(&fx);
    rec.state = "cancelled";
    rec.fenced = true;
    fx.ledger(&rec);
    assert_eq!(fx.release().unwrap()["finished"], true);
    fx.gone();
}

fn tip(fx: &Fx) -> String {
    git(&fx.repo, &["rev-parse", "refs/heads/cadence/test"])
}

/// Refuse, with the branch tip unchanged and the lane intact.
fn assert_refused_keeping_tip(fx: &Fx) -> String {
    let before = tip(fx);
    let message = refusal(fx.release());
    assert_eq!(tip(fx), before, "branch tip moved");
    fx.intact();
    message
}

/// Data loss: the lane adds identical rows to a long run of repeated lines.
/// Reverse-applying the patch "works" by removing different, identical rows
/// from main (a 3-to-4 run does not exercise this; 9-to-10 and 10-to-12 do).
#[test]
fn repeated_line_is_not_taken_for_merged() {
    for (from, to) in [(9usize, 10usize), (10, 12)] {
        let fx = Fx::build(|repo, lane| {
            fs::write(repo.join("rows"), "x\n".repeat(from)).unwrap();
            git(repo, &["add", "rows"]);
            git(repo, &["commit", "-m", "rows"]);
            git(lane, &["merge", "--ff-only", "main"]);
            fs::write(lane.join("rows"), "x\n".repeat(to)).unwrap();
            git(lane, &["commit", "-am", "more rows"]);
        });
        assert_refused_keeping_tip(&fx);
        assert_eq!(
            git(&fx.repo, &["show", "cadence/test:rows"])
                .lines()
                .count(),
            to
        );
    }
}

/// Data loss: a mode-only commit (`chmod +x`).
#[test]
fn mode_only_commit_is_not_taken_for_merged() {
    let fx = Fx::build(|repo, lane| {
        fs::write(repo.join("run.sh"), "echo\n").unwrap();
        git(repo, &["add", "run.sh"]);
        git(repo, &["commit", "-m", "script"]);
        git(lane, &["merge", "--ff-only", "main"]);
        fs::set_permissions(lane.join("run.sh"), fs::Permissions::from_mode(0o755)).unwrap();
        git(lane, &["commit", "-am", "make executable"]);
    });
    assert_refused_keeping_tip(&fx);
    assert!(git(&fx.repo, &["ls-tree", "cadence/test", "run.sh"]).starts_with("100755"));
}

/// Data loss: every non-merge commit is on main, but the merge commit
/// carries a unique file.
#[test]
fn merge_commit_only_work_is_not_taken_for_merged() {
    let fx = Fx::build(|repo, lane| {
        fs::write(repo.join("main-only"), "main\n").unwrap();
        git(repo, &["add", "main-only"]);
        git(repo, &["commit", "-m", "main"]);
        fs::write(lane.join("lane-only"), "lane\n").unwrap();
        git(lane, &["add", "lane-only"]);
        git(lane, &["commit", "-m", "lane"]);
        let lane_commit = git(lane, &["rev-parse", "HEAD"]);
        git(lane, &["merge", "--no-ff", "--no-commit", "main"]);
        fs::write(lane.join("merge-only"), "unique resolution\n").unwrap();
        git(lane, &["add", "merge-only"]);
        git(lane, &["commit", "-m", "merge with unique file"]);
        git(repo, &["cherry-pick", &lane_commit]);
    });
    assert_refused_keeping_tip(&fx);
    assert_eq!(
        git(&fx.repo, &["show", "cadence/test:merge-only"]),
        "unique resolution"
    );
}

fn github(fx: &Fx) {
    git(
        &fx.repo,
        &["remote", "set-url", "origin", "https://github.com/o/r.git"],
    );
}

fn pr_row(tip: &str) -> Value {
    serde_json::json!({
        "number": 7, "headRefOid": tip, "baseRefName": "main",
        "mergedAt": "2026-11-05T00:00:00Z"
    })
}

/// `release` with a fake GitHub: `rows` is what `gh pr list` returns (`None`
/// = could not ask), given only for the slug `only_slug` when set.
fn release_prs(fx: &Fx, rows: Option<Value>, only_slug: Option<&str>) -> Result<Value> {
    finish_guidance::release_with(
        &fx.coord(),
        ISSUE,
        None,
        &fx.state,
        &|slug, _| match only_slug {
            Some(only) if only != slug => Some(serde_json::json!([])),
            _ => rows.clone(),
        },
    )
}

/// Squash shapes release only on an exact merged-PR match (`merged_by` pr):
/// multi-commit, with main moved on, and single-commit.
#[test]
fn squash_with_exact_pr_match_releases() {
    let builds: [fn(&Path, &Path); 3] = [
        |repo, lane| lane_work(repo, lane, Shape::Squash),
        |repo, lane| {
            lane_work(repo, lane, Shape::Squash);
            for n in ["unrelated1", "unrelated2"] {
                commit_file(repo, n, "x\n");
            }
        },
        |repo, lane| {
            commit_file(lane, "only", "only\n");
            git(repo, &["merge", "--squash", "cadence/test"]);
            git(repo, &["commit", "-m", "squashed"]);
        },
    ];
    for build in builds {
        let fx = Fx::build(build);
        github(&fx);
        let rows = serde_json::json!([pr_row(&tip(&fx))]);
        let v = release_prs(&fx, Some(rows), None).unwrap();
        assert_eq!(v["merged_by"], "pr", "{v}");
        fx.gone();
    }
}

type Rows = Box<dyn Fn(&str) -> Option<Value>>;

fn row_with(edit: fn(&mut Value)) -> Rows {
    Box::new(move |t| {
        let mut row = pr_row(t);
        edit(&mut row);
        Some(serde_json::json!([row]))
    })
}

/// Everything short of an exact merged PR on origin's GitHub repo refuses
/// with the lane intact and the manual path named.
#[test]
fn squash_without_exact_pr_evidence_is_refused() {
    const GH: &str = "https://github.com/o/r.git";
    let exact: fn() -> Rows = || row_with(|_| {});
    let cases: Vec<(&str, &str, Rows, Option<&str>)> = vec![
        ("could not ask", GH, Box::new(|_| None), None),
        (
            "empty list",
            GH,
            Box::new(|_| Some(serde_json::json!([]))),
            None,
        ),
        (
            "head mismatch",
            GH,
            row_with(|r| r["headRefOid"] = "0".repeat(40).into()),
            None,
        ),
        (
            "mergedAt null",
            GH,
            row_with(|r| r["mergedAt"] = Value::Null),
            None,
        ),
        (
            "wrong base",
            GH,
            row_with(|r| r["baseRefName"] = "develop".into()),
            None,
        ),
        ("other slug only", GH, exact(), Some("x/y")),
        (
            "host in path",
            "https://git.corp.test/github.com/o/r",
            exact(),
            None,
        ),
        ("notgithub.com", "https://notgithub.com/o/r", exact(), None),
        (
            "github.com.evil.example",
            "https://github.com.evil.example/o/r",
            exact(),
            None,
        ),
    ];
    for (name, url, rows, only) in cases {
        let fx = Fx::new(Shape::Squash);
        git(&fx.repo, &["remote", "set-url", "origin", url]);
        let before = tip(&fx);
        let message = refusal(release_prs(&fx, rows(&before), only));
        assert!(message.contains("git worktree remove"), "{name}: {message}");
        assert_eq!(tip(&fx), before, "{name}: tip moved");
        fx.intact();
    }
    // Pushed only, no PR.
    let fx = Fx::new(Shape::PushedOnly);
    github(&fx);
    refusal(release_prs(&fx, Some(serde_json::json!([])), None));
    fx.intact();
}

/// A local commit on top of a merged PR's head is not covered by that PR.
#[test]
fn local_commit_on_top_of_a_merged_pr_head_is_refused() {
    let fx = Fx::new(Shape::Squash);
    github(&fx);
    let merged_head = tip(&fx);
    commit_file(&fx.lane, "after-merge", "unpushed work\n");
    age(&fx.lane);
    let rows = serde_json::json!([pr_row(&merged_head)]);
    refusal(release_prs(&fx, Some(rows), None));
    fx.intact();
    assert_ne!(tip(&fx), merged_head);
    assert!(fx.lane.join("after-merge").is_file());
}

/// A squash whose file later changed on main cannot be proven merged without
/// the PR: refused, and nothing is removed.
#[test]
fn squash_then_file_changed_on_main_is_refused() {
    let fx = Fx::build(|repo, lane| {
        lane_work(repo, lane, Shape::Squash);
        fs::write(repo.join("a"), "a changed later on main\n").unwrap();
        git(repo, &["commit", "-am", "later change"]);
    });
    assert_refused_keeping_tip(&fx);
}

/// Only build output may be deleted with the worktree.
#[test]
fn ignored_files_decide_release() {
    let fx = Fx::new(Shape::FastForward);
    fs::create_dir_all(fx.lane.join("target/debug")).unwrap();
    fs::write(fx.lane.join("target/debug/out"), "bin").unwrap();
    fx.release().expect("target/ only must release");
    fx.gone();

    for file in ["docs/x.md", ".env"] {
        let fx = Fx::new(Shape::FastForward);
        let path = fx.lane.join(file);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(&path, "operator data").unwrap();
        let message = assert_refused_keeping_tip(&fx);
        // `git status --ignored` collapses a wholly ignored directory, so the
        // refusal names `docs/` rather than `docs/x.md`.
        let named = file.split_once('/').map_or(file, |(top, _)| top);
        assert!(message.contains(named), "{file}: {message}");
        assert_eq!(fs::read_to_string(&path).unwrap(), "operator data");
    }
}

fn commit_file(repo: &Path, name: &str, body: &str) {
    fs::write(repo.join(name), body).unwrap();
    git(repo, &["add", name]);
    git(repo, &["commit", "-m", name]);
}

/// A merge driver that always keeps "ours" (what a `merge=ours` attribute
/// does) makes git's own merge look clean.
fn install_ours_driver(repo: &Path, file: &str) {
    git(repo, &["config", "merge.ours.driver", "true"]);
    fs::write(
        repo.join(".git/info/attributes"),
        format!("{file} merge=ours\n"),
    )
    .unwrap();
}

/// Net-zero: add unique work, drop it, never pushed. The tip is reachable from
/// nothing else, so deleting the branch loses the history.
#[test]
fn net_zero_unpushed_branch_is_refused() {
    let mut added = String::new();
    let fx = Fx::build(|_, lane| {
        commit_file(lane, "unique", "unique work\n");
        added = git(lane, &["rev-parse", "HEAD"]);
        git(lane, &["revert", "--no-edit", "HEAD"]);
    });
    assert_refused_keeping_tip(&fx);
    assert!(
        git_ok(&fx.repo, &["cat-file", "-e", &added]),
        "work commit lost"
    );
    assert_eq!(
        git(
            &fx.repo,
            &["branch", "--contains", &added, "--format=%(refname:short)"]
        ),
        "cadence/test"
    );
}

/// A lane exactly at the merge-base: no regression. Either outcome must leave
/// a consistent state.
#[test]
fn lane_at_the_merge_base_is_consistent() {
    let fx = Fx::build(|_, _| {});
    match fx.release() {
        Ok(_) => fx.gone(),
        Err(_) => fx.intact(),
    }
}

/// `merge=ours` driver, cherry arm: every non-merge commit is on main, the
/// merge commit holds a hand edit, and main has since changed those lines.
#[test]
fn merge_driver_hides_a_merge_commit_hand_edit() {
    let fx = Fx::build(|repo, lane| {
        install_ours_driver(repo, "cfg");
        commit_file(repo, "cfg", "l1\nl2\nl3\nl4\nl5\n");
        git(lane, &["merge", "--ff-only", "main"]);
        fs::write(lane.join("cfg"), "l1\nlane2\nl3\nl4\nl5\n").unwrap();
        git(lane, &["commit", "-am", "lane edit"]);
        let lane_commit = git(lane, &["rev-parse", "HEAD"]);
        git(repo, &["cherry-pick", &lane_commit]);
        fs::write(repo.join("cfg"), "l1\nlane2\nl3\nmain4\nl5\n").unwrap();
        git(repo, &["commit", "-am", "main edit"]);
        git(lane, &["merge", "--no-ff", "--no-commit", "main"]);
        fs::write(lane.join("cfg"), "l1\nlane2\nl3\nl4\nl5\nhand edit\n").unwrap();
        git(lane, &["commit", "-am", "merge with hand edit"]);
        fs::write(repo.join("cfg"), "l1\nmain later\nl3\nmain4\nl5\n").unwrap();
        git(repo, &["commit", "-am", "main later"]);
    });
    assert_refused_keeping_tip(&fx);
    assert!(git(&fx.repo, &["show", "cadence/test:cfg"]).contains("hand edit"));
}

/// The driver on the patch arm: repeated rows added on the lane while main
/// edits other lines of the same file.
#[test]
fn merge_driver_hides_repeated_rows_on_the_patch_arm() {
    let fx = Fx::build(|repo, lane| {
        install_ours_driver(repo, "cfg");
        commit_file(repo, "cfg", &format!("head\n{}", "x\n".repeat(9)));
        git(lane, &["merge", "--ff-only", "main"]);
        fs::write(lane.join("cfg"), format!("head\n{}", "x\n".repeat(10))).unwrap();
        git(lane, &["commit", "-am", "one more row"]);
        fs::write(repo.join("cfg"), format!("HEAD\n{}", "x\n".repeat(9))).unwrap();
        git(repo, &["commit", "-am", "main edits another line"]);
    });
    assert_refused_keeping_tip(&fx);
    assert_eq!(
        git(&fx.repo, &["show", "cadence/test:cfg"])
            .matches('x')
            .count(),
        10
    );
}

/// `status.showUntrackedFiles=no` must not hide files from the guard.
#[test]
fn hidden_untracked_and_ignored_files_still_refuse() {
    let fx = Fx::build(|repo, lane| {
        git(repo, &["config", "status.showUntrackedFiles", "no"]);
        lane_work(repo, lane, Shape::FastForward);
    });
    fs::write(fx.lane.join("scratch.txt"), "mine").unwrap();
    age(&fx.lane);
    let message = assert_refused_keeping_tip(&fx);
    assert!(message.contains("uncommitted"), "{message}");
    assert_eq!(
        fs::read_to_string(fx.lane.join("scratch.txt")).unwrap(),
        "mine"
    );

    let fx = Fx::build(|repo, lane| {
        git(repo, &["config", "status.showUntrackedFiles", "no"]);
        lane_work(repo, lane, Shape::FastForward);
    });
    fs::write(fx.lane.join(".env"), "secret").unwrap();
    let message = assert_refused_keeping_tip(&fx);
    assert!(message.contains(".env"), "{message}");
    assert_eq!(fs::read_to_string(fx.lane.join(".env")).unwrap(), "secret");
}

/// An ignored `target/` below the top level is the operator's; the top-level
/// one is build output.
#[test]
fn nested_target_refuses_and_top_level_target_releases() {
    let fx = Fx::new(Shape::FastForward);
    let nested = fx.lane.join("docs/target/out");
    fs::create_dir_all(nested.parent().unwrap()).unwrap();
    fs::write(&nested, "keep").unwrap();
    let message = assert_refused_keeping_tip(&fx);
    assert!(message.contains("docs/"), "{message}");
    assert_eq!(fs::read_to_string(&nested).unwrap(), "keep");

    let fx = Fx::new(Shape::FastForward);
    fs::create_dir_all(fx.lane.join("target/debug")).unwrap();
    fs::write(fx.lane.join("target/debug/out"), "bin").unwrap();
    fx.release().expect("top-level target/ releases");
    fx.gone();
}

/// Without `origin/HEAD`, native would take the main checkout's current
/// branch as the default branch; hosted refuses.
#[test]
fn missing_origin_head_with_checkout_on_a_feature_branch_is_refused() {
    let fx = Fx::build(|repo, lane| {
        lane_work(repo, lane, Shape::FastForward);
        git(
            repo,
            &["symbolic-ref", "--delete", "refs/remotes/origin/HEAD"],
        );
        git(repo, &["switch", "-c", "feature"]);
    });
    let message = assert_refused_keeping_tip(&fx);
    assert!(message.contains("origin/HEAD"), "{message}");
}

/// `merge=union` (with repeated context) and `merge.default=union` make a
/// merge look clean too; hosted release takes no content evidence, so the
/// lane is refused for want of any.
#[test]
fn union_merge_settings_do_not_produce_evidence() {
    for default_union in [false, true] {
        let fx = Fx::build(|repo, lane| {
            if default_union {
                git(repo, &["config", "merge.default", "union"]);
            } else {
                fs::write(repo.join(".git/info/attributes"), "cfg merge=union\n").unwrap();
            }
            commit_file(repo, "cfg", &format!("head\n{}", "x\n".repeat(9)));
            git(lane, &["merge", "--ff-only", "main"]);
            fs::write(lane.join("cfg"), format!("head\n{}", "x\n".repeat(10))).unwrap();
            git(lane, &["commit", "-am", "one more row"]);
            fs::write(repo.join("cfg"), format!("HEAD\n{}", "x\n".repeat(9))).unwrap();
            git(repo, &["commit", "-am", "main edits another line"]);
        });
        assert_refused_keeping_tip(&fx);
        assert_eq!(
            git(&fx.repo, &["show", "cadence/test:cfg"])
                .matches('x')
                .count(),
            10
        );
    }
}
