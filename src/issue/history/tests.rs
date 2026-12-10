use super::*;

#[test]
fn actor_parens() {
    let (rest, actor) = split_paren("set status=review (operator (ui))");
    assert_eq!(rest, "set status=review");
    assert_eq!(actor.as_deref(), Some("operator (ui)"));
    assert_eq!(split_paren("comment by fable-cc").1, None);
    assert_eq!(split_paren("wip (draft)").1, Some("draft".to_string()));
}

#[test]
fn subject_normalizing() {
    assert_eq!(
        normalized_subject(" feat: x (CAD-1) (#42) "),
        "feat: x (CAD-1)"
    );
    assert_eq!(normalized_subject("feat: x (CAD-1)"), "feat: x (CAD-1)");
    assert_eq!(normalized_subject("fix (#)"), "fix (#)");
    assert_eq!(normalized_subject("fix (#4a)"), "fix (#4a)");
}

#[test]
fn subject_kinds() {
    let (k, s, a) =
        parse_subject("CAD-1: set status=doing owner=me (operator (ui))", "CAD-1").unwrap();
    assert_eq!(k, "set");
    assert_eq!(s, "set status=doing owner=me");
    assert_eq!(a, "operator (ui)");
    assert!(parse_subject("CAD-1: created", "CAD-1").is_some());
    assert!(parse_subject("CAD-2: created", "CAD-1").is_none()); // other issue
    assert!(parse_subject("Revert \"CAD-1: created\"", "CAD-1").is_none());
    assert!(parse_subject("wip", "CAD-1").is_none());
    // Prefixed but unknown verb → not cadence-shaped.
    assert!(parse_subject("CAD-1: frobnicate", "CAD-1").is_none());
}

/// CAD-432: a stage move is a `stage` entry with from, to and note —
/// the note may end in `)` and is never read as the actor, which
/// comes from the trailer; plan decisions are `plan` entries.
#[test]
fn stage_and_plan_entries() {
    let raw = |subject: &str| RawCommit {
        full: "x".into(),
        sha: "abc1234".into(),
        at: "2026-09-18T00:00:00Z".into(),
        author: "cadence".into(),
        subject: subject.into(),
        trailer_actor: "pane-1".into(),
    };
    let e = entry(
        &raw("D-1: stage build → verify — tasks done (all 3)"),
        "D-1",
    );
    assert_eq!(e["kind"], "stage", "{e}");
    assert_eq!(e["by"], "pane-1");
    assert_eq!(
        (&e["from"], &e["to"], &e["note"]),
        (
            &json!("build"),
            &json!("verify"),
            &json!("tasks done (all 3)")
        )
    );
    let e = entry(&raw("D-1: stage verify → build"), "D-1");
    assert_eq!((&e["to"], &e["note"]), (&json!("build"), &Value::Null));
    let e = entry(
        &raw("D-1: plan approved by operator (2 tickets ready)"),
        "D-1",
    );
    assert_eq!(e["kind"], "plan", "{e}");
    assert_eq!(e["summary"], "plan approved by operator (2 tickets ready)");
    assert_eq!(
        entry(&raw("D-1: plan rejected by operator"), "D-1")["kind"],
        "plan"
    );
    assert_eq!(entry(&raw("D-1: staged"), "D-1")["kind"], "other");
}

#[test]
fn entry_fields_map() {
    let raw = RawCommit {
        full: "x".into(),
        sha: "abc1234".into(),
        at: "2026-09-18T00:00:00Z".into(),
        author: "cadence".into(),
        subject: "CAD-1: set status=review body (operator (ui))".into(),
        trailer_actor: String::new(),
    };
    let e = entry(&raw, "CAD-1");
    assert_eq!(e["kind"], "set");
    assert_eq!(e["by"], "operator (ui)");
    assert_eq!(e["fields"]["status"], "review");
    assert!(e["fields"]["body"].is_null());
    // A trailer beats the subject actor and the git author.
    let raw = RawCommit {
        trailer_actor: "fable-cc".into(),
        author: "cadence".into(),
        ..raw
    };
    assert_eq!(entry(&raw, "CAD-1")["by"], "fable-cc");
}

#[test]
fn subject_whole_word() {
    assert!(subject_mentions("fix (X-1) edge", "X-1"));
    assert!(subject_mentions("X-1: the fix", "X-1"));
    assert!(subject_mentions("backport X-1 to stable", "X-1"));
    assert!(!subject_mentions("wip X-12", "X-1"));
    assert!(!subject_mentions("X-1x thing", "X-1"));
    assert!(!subject_mentions("fix-X-1 thing", "X-1"));
    assert!(!subject_mentions("unrelated", "X-1"));
}

/// CAD-2184: `ls_at`'s `git archive` export root is owner-only even
/// when the caller runs with a permissive umask, and it is gone when
/// the listing returns. The child process is isolated: only its own
/// umask changes, never the suite's.
#[test]
fn historical_export_is_private_and_cleaned_up_under_umask_0002() {
    const CHILD: &str = "CADENCE_TEST_HISTORY_UMASK_CHILD";
    const TEST: &str =
        "issue::history::tests::historical_export_is_private_and_cleaned_up_under_umask_0002";
    if std::env::var_os(CHILD).is_some() {
        let mode = |p: &Path| std::fs::metadata(p).unwrap().permissions().mode() & 0o777;
        let root = tempfile::tempdir().unwrap();
        let scratch = root.path().join("scratch");
        std::fs::create_dir(&scratch).unwrap();
        // A plain creation proves the permissive umask is in effect.
        assert_eq!(mode(&scratch), 0o775);

        let pm = root.path().join("pm");
        std::fs::create_dir_all(pm.join("demo/D-1")).unwrap();
        std::fs::write(pm.join("demo/project.yaml"), "key: demo\nprefix: D\n").unwrap();
        std::fs::write(
            pm.join("demo/D-1/issue.md"),
            "---\nid: D-1\ntitle: t\nstatus: doing\npriority: P2\n\
             created: '2026-01-01T00:00:00Z'\n---\nbody\n",
        )
        .unwrap();
        let git = |args: &[&str]| {
            let out = Command::new("git")
                .arg("-C")
                .arg(&pm)
                .args(["-c", "user.name=test", "-c", "user.email=test@test"])
                .args(args)
                .output()
                .unwrap();
            assert!(out.status.success(), "git {args:?}: {out:?}");
        };
        git(&["init", "-q"]);
        git(&["add", "-A"]);
        git(&["commit", "-qm", "D-1: created"]);

        // Everything `ls_at` stages lands in this child-only TMPDIR.
        std::env::set_var("TMPDIR", &scratch);

        let export = TempExport::create().unwrap();
        assert_eq!(mode(export.0.path()), 0o700);
        let exported = export.0.path().to_path_buf();
        drop(export);
        assert!(!exported.exists(), "the export scratch outlived its owner");
        assert!(std::fs::read_dir(&scratch).unwrap().next().is_none());

        let (at, views) = ls_at(&pm, "HEAD", None).unwrap();
        assert_eq!(at["sha"].as_str().unwrap().len(), 40);
        assert_eq!(views.len(), 1);
        assert_eq!(views[0].issue.front.id, "D-1");
        assert_eq!(views[0].status, "doing");
        assert!(
            std::fs::read_dir(&scratch).unwrap().next().is_none(),
            "`ls_at` left its export scratch behind"
        );
        return;
    }

    let output = Command::new("sh")
        .arg("-c")
        .arg("umask 0002 && exec \"$0\" --exact \"$1\" --test-threads=1")
        .arg(std::env::current_exe().unwrap())
        .arg(TEST)
        // The inherited environment may name another repository
        // (`GIT_DIR`/`GIT_WORK_TREE`) or a user config that would
        // redirect both the fixture and the real `ls_at` git calls.
        // This child gets an explicit allowlist only.
        .env_clear()
        .env("PATH", std::env::var_os("PATH").unwrap_or_default())
        .env("TMPDIR", std::env::temp_dir())
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env(CHILD, "1")
        .output()
        .unwrap();
    assert!(
        output.status.success() && String::from_utf8_lossy(&output.stdout).contains("1 passed"),
        "stdout: {}\nstderr: {}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
}

#[test]
fn code_commits_cache_invalidates_when_a_new_commit_lands() {
    let root = tempfile::tempdir().unwrap();
    let pm = root.path().join("pm");
    let repo = root.path().join("repo");
    std::fs::create_dir_all(pm.join("demo/CAD-99")).unwrap();
    std::fs::create_dir_all(&repo).unwrap();
    std::fs::write(
        pm.join("demo/project.yaml"),
        format!(
            "key: demo\nprefix: CAD\nrepos:\n- path: {}\n",
            repo.display()
        ),
    )
    .unwrap();
    std::fs::write(
        pm.join("demo/CAD-99/issue.md"),
        "---\nid: CAD-99\ntitle: t\nstatus: doing\npriority: P2\n\
         created: '2026-01-01T00:00:00Z'\n---\nbody\n",
    )
    .unwrap();
    let git = |args: &[&str]| {
        let out = Command::new("git")
            .arg("-C")
            .arg(&repo)
            .args(["-c", "user.name=test", "-c", "user.email=test@test"])
            .args(args)
            .output()
            .unwrap();
        assert!(out.status.success(), "git {args:?}: {out:?}");
    };
    git(&["init", "-q", "-b", "main"]);
    std::fs::write(repo.join("a.txt"), "one\n").unwrap();
    git(&["add", "-A"]);
    git(&["commit", "-qm", "feat: first (CAD-99)"]);

    let issues = board::load_all(&pm, Some("demo")).unwrap();
    let issue = issues.iter().find(|i| i.front.id == "CAD-99").unwrap();

    let (first, skipped) = code_commits(&pm, issue);
    assert!(skipped.is_empty(), "{skipped:?}");
    assert_eq!(first.len(), 1, "{first:?}");
    // Warm cache hit returns identical result.
    let (cached, _) = code_commits(&pm, issue);
    assert_eq!(cached.len(), 1, "{cached:?}");

    // Second commit immediately after must invalidate via ref digest.
    std::fs::write(repo.join("b.txt"), "two\n").unwrap();
    git(&["add", "-A"]);
    git(&["commit", "-qm", "feat: second (CAD-99)"]);

    let (after, skipped) = code_commits(&pm, issue);
    assert!(skipped.is_empty(), "{skipped:?}");
    assert_eq!(after.len(), 2, "{after:?}");
}

/// A real tracker repo for `owner_assignments`: issues under
/// `demo/`, commits with author dates and `Actor:`/
/// `Activity-Receipt:` trailers set exactly like the writers do.
mod owner_assignments_tests {
    use super::owner_assignments;
    use crate::issue::time;
    use serde_json::{json, Value};
    use std::collections::HashMap;
    use std::path::Path;
    use std::process::Command;
    use std::time::Duration;

    /// `{project}/{id}` → provenance, at the real timeout/budget —
    /// `subject` is the caller's verified platform subject, `None`
    /// for the shared operator session.
    fn run_as(dir: &Path, cards: &[(&str, &str)], subject: Option<&str>) -> HashMap<String, Value> {
        owner_assignments(
            dir,
            &cards
                .iter()
                .map(|(r, o)| (r.to_string(), *o))
                .collect::<Vec<_>>(),
            subject,
            Duration::from_secs(20),
            128,
        )
    }

    fn run(dir: &Path, cards: &[(&str, &str)]) -> HashMap<String, Value> {
        run_as(dir, cards, None)
    }

    fn human_receipt(sub: &str, id: &str) -> Value {
        json!({
            "schema_version": 1,
            "company": "fixture-company",
            "human": {
                "company": "fixture-company",
                "sub": sub,
                "session": "fixture-session",
                "role": "member",
            },
            "action": "issue_created",
            "resource": format!("issue:{id}"),
            "reason": "synthetic assignment fixture",
            "request_id": "00000000-0000-4000-8000-000000000001",
            "correlation_id": "00000000-0000-4000-8000-000000000001",
            "causation_id": null,
            "event_id": "00000000-0000-4000-8000-000000000002",
            "at": 1000.0,
            "outcome": "committed",
            "digest": format!("sha256:{}", "0".repeat(64)),
        })
    }

    struct Tracker(tempfile::TempDir);

    impl Tracker {
        fn new() -> Self {
            let t = Tracker(tempfile::tempdir().unwrap());
            t.git(&["init", "-q"]);
            t
        }

        fn dir(&self) -> &Path {
            self.0.path()
        }

        fn git(&self, args: &[&str]) {
            let out = Command::new("git")
                .arg("-C")
                .arg(self.dir())
                .args(["-c", "user.name=test", "-c", "user.email=test@test"])
                .args(args)
                .output()
                .unwrap();
            assert!(out.status.success(), "git {args:?}: {out:?}");
        }

        /// Rewrite `demo/<id>/issue.md` with `owner`, then commit it
        /// with subject `subject`, trailers as one more paragraph,
        /// at `at` (author and committer dates alike).
        fn commit(&self, id: &str, owner: Option<&str>, subject: &str, trailers: &str, at: i64) {
            let owner_line = owner.map(|o| format!("owner: {o}\n")).unwrap_or_default();
            let text = format!(
                "---\nid: {id}\ntitle: t\nstatus: doing\npriority: P2\n{owner_line}created: \"2026-01-01T00:00:00Z\"\n---\nbody\n"
            );
            let dir = self.dir().join("demo").join(id);
            std::fs::create_dir_all(&dir).unwrap();
            std::fs::write(dir.join("issue.md"), text).unwrap();
            self.git(&["add", "-A"]);
            let date = format!("@{at} +0000");
            let msg = if trailers.is_empty() {
                subject.to_string()
            } else {
                format!("{subject}\n\n{trailers}")
            };
            let out = Command::new("git")
                .arg("-C")
                .arg(self.dir())
                .args(["-c", "user.name=test", "-c", "user.email=test@test"])
                .args(["commit", "-q", "-m", &msg])
                .env("GIT_AUTHOR_DATE", &date)
                .env("GIT_COMMITTER_DATE", &date)
                .output()
                .unwrap();
            assert!(out.status.success(), "{out:?}");
        }
    }

    /// Created unowned, then `set owner=` — 'assigned' by the
    /// recorded trailer actor at that commit's author time.
    #[test]
    fn later_assignment_reports_the_assigning_commit() {
        let t = Tracker::new();
        t.commit("D-1", None, "D-1: created", "Actor: avery", 1_000);
        t.commit(
            "D-1",
            Some("mira"),
            "D-1: set owner=mira",
            "Actor: avery",
            2_000,
        );
        let out = run(t.dir(), &[("demo/D-1", "mira")]);
        let a = &out["demo/D-1"];
        assert_eq!(
            a,
            &json!({
                "kind": "assigned",
                "actor": "avery",
                "at": time::iso(2_000),
                "self_assigned": false,
            }),
            "{a}"
        );
    }

    #[test]
    fn unreadable_parent_blob_is_not_a_creation_assignment() {
        let t = Tracker::new();
        t.commit("D-1", Some("avery"), "D-1: created", "Actor: avery", 1_000);
        t.commit(
            "D-1",
            Some("mira"),
            "D-1: set owner=mira",
            "Actor: avery",
            2_000,
        );
        let revision = |spec: &str| {
            let out = Command::new("git")
                .arg("-C")
                .arg(t.dir())
                .args(["rev-parse", "--verify", spec])
                .output()
                .unwrap();
            assert!(out.status.success(), "{out:?}");
            String::from_utf8(out.stdout).unwrap().trim().to_string()
        };
        let head = revision("HEAD");
        let blob = revision("HEAD^:demo/D-1/issue.md");
        let deadline = std::time::Instant::now() + Duration::from_secs(20);
        let cards = vec![("demo/D-1".to_string(), "mira")];
        let walk = super::super::owner_walk(t.dir(), &head, &cards, deadline).unwrap();
        // Object loss after the walk must not turn an unreadable
        // existing file into a proven creation-time assignment.
        std::fs::remove_file(
            t.dir()
                .join(".git/objects")
                .join(&blob[..2])
                .join(&blob[2..]),
        )
        .unwrap();
        let mut proof = super::super::OwnerProof {
            pm_dir: t.dir(),
            deadline,
            reads_left: 128,
        };
        let assignment =
            super::super::assignment_at(&mut proof, &head, "demo/D-1", "mira", None, &walk);
        assert_eq!(assignment, Value::Null);
    }

    /// Created carrying the owner — 'initial_owner' from the
    /// creation commit. `self_assigned` needs the caller's
    /// verified subject AND the commit's `Activity-Receipt`: the
    /// `Actor:` trailer spelling alone never proves self.
    #[test]
    fn initial_owner_and_self_assignment() {
        let t = Tracker::new();
        t.commit(
            "D-1",
            Some("avery"),
            "D-1: created",
            &format!(
                "Actor: avery\nActivity-Receipt: {}",
                human_receipt("avery", "D-1")
            ),
            1_000,
        );
        t.commit("D-2", Some("mira"), "D-2: created", "Actor: avery", 2_000);
        let out = run_as(
            t.dir(),
            &[("demo/D-1", "avery"), ("demo/D-2", "mira")],
            Some("avery"),
        );
        assert_eq!(out["demo/D-1"]["kind"], "initial_owner");
        assert_eq!(
            out["demo/D-1"]["self_assigned"], true,
            "{}",
            out["demo/D-1"]
        );
        assert_eq!(out["demo/D-2"]["kind"], "initial_owner");
        assert_eq!(
            out["demo/D-2"]["self_assigned"], false,
            "{}",
            out["demo/D-2"]
        );
    }

    /// An `Actor:` trailer that merely SPELLS the owner — no
    /// `Activity-Receipt` at all — can never be "self", even when
    /// the caller's subject matches: receipts are the only proven
    /// person.
    #[test]
    fn an_actor_spelling_without_a_receipt_is_never_self() {
        let t = Tracker::new();
        t.commit("D-1", Some("mira"), "D-1: created", "Actor: mira", 1_000);
        let out = run_as(t.dir(), &[("demo/D-1", "mira")], Some("mira"));
        assert_eq!(out["demo/D-1"]["kind"], "initial_owner");
        assert_eq!(
            out["demo/D-1"]["self_assigned"], false,
            "{}",
            out["demo/D-1"]
        );
    }

    /// A no-op owner + title edit that names owner in the subject
    /// (`kind other`, the `issue edit` shape) never resets the
    /// handoff — and neither does an `owner:`-line rewrite whose
    /// parsed value is unchanged. Provenance is the before/after
    /// parse, never the subject token or the line diff alone.
    #[test]
    fn a_noop_edit_subject_cannot_reset_the_handoff() {
        let t = Tracker::new();
        t.commit("D-1", None, "D-1: created", "Actor: avery", 1_000);
        t.commit(
            "D-1",
            Some("mira"),
            "D-1: set owner=mira",
            "Actor: avery",
            2_000,
        );
        let path = t.dir().join("demo/D-1/issue.md");
        let text = std::fs::read_to_string(&path)
            .unwrap()
            .replace("\ntitle: t\n", "\ntitle: changed\n");
        std::fs::write(path, text).unwrap();
        t.git(&["add", "-A"]);
        t.git(&[
            "commit",
            "-qm",
            "D-1: edit owner=mira title=changed",
            "-m",
            "Actor: operator",
        ]);
        // The owner line rewritten quoted — the same parsed owner —
        // IS an owner:-touching commit but is no transition.
        std::fs::write(
            t.dir().join("demo/D-1/issue.md"),
            "---\nid: D-1\ntitle: changed\nstatus: doing\npriority: P2\nowner: \"mira\"\ncreated: \"2026-01-01T00:00:00Z\"\n---\nbody\n",
        )
        .unwrap();
        t.git(&["add", "-A"]);
        t.git(&["commit", "-qm", "D-1: requote owner", "-m", "Actor: jordan"]);
        let out = run(t.dir(), &[("demo/D-1", "mira")]);
        let a = &out["demo/D-1"];
        assert_eq!(a["actor"], "avery", "{a}");
        assert_eq!(a["at"], time::iso(2_000), "{a}");
    }

    #[test]
    fn tenure_includes_multiline_owner_changes() {
        let t = Tracker::new();
        t.commit(
            "D-1",
            Some("\n  mira"),
            "D-1: created",
            "Actor: avery",
            1_000,
        );
        t.commit(
            "D-1",
            Some("\n  jordan"),
            "D-1: set owner=jordan",
            "Actor: riley",
            2_000,
        );
        t.commit(
            "D-1",
            Some("\n  mira"),
            "D-1: set owner=mira",
            "Actor: taylor",
            3_000,
        );
        let out = run(t.dir(), &[("demo/D-1", "mira")]);
        assert_eq!(
            out["demo/D-1"],
            json!({
                "kind": "assigned",
                "actor": "taylor",
                "at": time::iso(3_000),
                "self_assigned": false,
            })
        );
    }

    #[test]
    fn tenure_ignores_a_branch_local_owner_roundtrip() {
        let t = Tracker::new();
        t.commit("D-1", Some("mira"), "D-1: created", "Actor: avery", 1_000);
        t.git(&["checkout", "-qb", "side"]);
        t.commit(
            "D-1",
            Some("jordan"),
            "D-1: set owner=jordan",
            "Actor: riley",
            2_000,
        );
        t.commit(
            "D-1",
            Some("mira"),
            "D-1: set owner=mira",
            "Actor: taylor",
            3_000,
        );
        let path = t.dir().join("demo/D-1/issue.md");
        let text = std::fs::read_to_string(&path)
            .unwrap()
            .replace("\ntitle: t\n", "\ntitle: side edit\n");
        std::fs::write(path, text).unwrap();
        t.git(&["add", "-A"]);
        t.git(&["commit", "-qm", "D-1: edit title", "-m", "Actor: riley"]);
        t.git(&["checkout", "-"]);
        t.commit("D-2", Some("avery"), "D-2: created", "Actor: avery", 4_000);
        t.git(&[
            "merge",
            "--no-ff",
            "-qm",
            "Merge side\n\nActor: merge-fixture",
            "side",
        ]);
        let out = run(t.dir(), &[("demo/D-1", "mira")]);
        assert_eq!(out["demo/D-1"]["kind"], "initial_owner", "{out:?}");
        assert_eq!(out["demo/D-1"]["actor"], "avery", "{out:?}");
        assert_eq!(out["demo/D-1"]["at"], time::iso(1_000), "{out:?}");
    }

    /// Away and back inside one author second: ordered commit
    /// identity decides, so tenure and actor come from the newest
    /// transition — not the timestamp or the older claim.
    #[test]
    fn away_and_back_in_the_same_second_returns_the_newest() {
        let t = Tracker::new();
        t.commit("D-1", Some("mira"), "D-1: created", "Actor: avery", 5_000);
        t.commit(
            "D-1",
            Some("jordan"),
            "D-1: set owner=jordan",
            "Actor: mira",
            5_000,
        );
        t.commit(
            "D-1",
            Some("mira"),
            "D-1: set owner=mira",
            "Actor: jordan",
            5_000,
        );
        let out = run(t.dir(), &[("demo/D-1", "mira")]);
        let a = &out["demo/D-1"];
        assert_eq!(a["kind"], "assigned", "{a}");
        assert_eq!(a["actor"], "jordan", "{a}");
        assert_eq!(a["at"], time::iso(5_000), "{a}");
        assert_eq!(a["self_assigned"], false, "{a}");
    }

    /// No `Actor:` trailer and no `(actor)` suffix: the git author
    /// alone never proves a person, so the entry is `null` — while a
    /// sibling file in the same walk still resolves.
    #[test]
    fn unrecorded_actor_is_null_not_the_git_author() {
        let t = Tracker::new();
        t.commit("D-1", None, "D-1: created", "", 1_000);
        t.commit("D-1", Some("mira"), "D-1: set owner=mira", "", 2_000);
        t.commit("D-2", None, "D-2: created", "", 1_500);
        t.commit(
            "D-2",
            Some("mira"),
            "D-2: set owner=mira",
            "Actor: jordan",
            2_500,
        );
        let out = run(t.dir(), &[("demo/D-1", "mira"), ("demo/D-2", "mira")]);
        assert!(out["demo/D-1"].is_null(), "{}", out["demo/D-1"]);
        assert_eq!(out["demo/D-2"]["actor"], "jordan", "{}", out["demo/D-2"]);
    }

    /// An owner that is not in HEAD (uncommitted working-tree
    /// change, or a value no commit ever wrote) reports `null`.
    #[test]
    fn uncommitted_or_unknown_owner_is_null() {
        let t = Tracker::new();
        t.commit("D-1", None, "D-1: created", "Actor: avery", 1_000);
        // Working tree carries an owner HEAD never did.
        std::fs::write(
            t.dir().join("demo/D-1/issue.md"),
            "---\nid: D-1\ntitle: t\nstatus: doing\npriority: P2\nowner: mira\ncreated: \"x\"\n---\nbody\n",
        )
        .unwrap();
        let out = run(t.dir(), &[("demo/D-1", "mira")]);
        assert!(out["demo/D-1"].is_null(), "{}", out["demo/D-1"]);
        // A never-written owner is null too.
        t.git(&["checkout", "-q", "--", "demo/D-1/issue.md"]);
        let out = run(t.dir(), &[("demo/D-1", "nobody")]);
        assert!(out["demo/D-1"].is_null(), "{}", out["demo/D-1"]);
    }

    /// The walk is scoped to the asked files only: an unlisted
    /// issue's owner commits never appear in the answer.
    #[test]
    fn the_walk_is_scoped_to_the_asked_files() {
        let t = Tracker::new();
        t.commit("D-1", None, "D-1: created", "Actor: avery", 1_000);
        t.commit(
            "D-1",
            Some("mira"),
            "D-1, D-2: set owner=mira",
            "Actor: jordan",
            2_000,
        );
        // D-2 was never asked for: no entry, and its commits stay out.
        let out = run(t.dir(), &[("demo/D-1", "mira")]);
        assert_eq!(out.len(), 1);
        assert_eq!(out["demo/D-1"]["actor"], "jordan", "{}", out["demo/D-1"]);
        assert!(!out.contains_key("demo/D-2"));
    }

    /// A public board write's `Activity-Receipt:` trailer carries
    /// the verified subject: `self_assigned` follows it even when
    /// the `Actor:` trailer is a display string, and a receipt
    /// naming ANOTHER subject refuses self even when the actor
    /// string coincidentally equals the owner.
    #[test]
    fn receipt_sub_decides_self_assignment() {
        let t = Tracker::new();
        t.commit(
            "D-1",
            Some("mira"),
            "D-1: created",
            &format!(
                "Actor: Mira Chen <mira@x> (board)\nActivity-Receipt: {}",
                human_receipt("mira", "D-1")
            ),
            1_000,
        );
        // The same actor text but a receipt for someone else.
        t.commit(
            "D-2",
            Some("mira"),
            "D-2: created",
            &format!(
                "Actor: mira\nActivity-Receipt: {}",
                human_receipt("jordan", "D-2")
            ),
            2_000,
        );
        let out = run_as(
            t.dir(),
            &[("demo/D-1", "mira"), ("demo/D-2", "mira")],
            Some("mira"),
        );
        assert_eq!(
            out["demo/D-1"]["self_assigned"], true,
            "{}",
            out["demo/D-1"]
        );
        assert_eq!(
            out["demo/D-2"]["self_assigned"], false,
            "{}",
            out["demo/D-2"]
        );
    }

    /// `owner: operator` can never be a self-assignment — it is the
    /// shared authority, so even a recorded `Actor: operator`
    /// reports the handoff without `self_assigned`.
    #[test]
    fn the_operator_authority_is_never_self() {
        let t = Tracker::new();
        t.commit("D-1", None, "D-1: created", "Actor: avery", 1_000);
        t.commit(
            "D-1",
            Some("operator"),
            "D-1: set owner=operator",
            "Actor: operator",
            2_000,
        );
        let out = run(t.dir(), &[("demo/D-1", "operator")]);
        let a = &out["demo/D-1"];
        assert_eq!(a["kind"], "assigned", "{a}");
        assert_eq!(a["actor"], "operator", "{a}");
        assert_eq!(a["self_assigned"], false, "{a}");
    }

    #[test]
    fn invalid_or_duplicated_receipts_never_claim_self() {
        let t = Tracker::new();
        for (index, kind) in ["partial", "missing_role", "duplicate"].iter().enumerate() {
            let id = format!("D-{}", index + 1);
            let mut receipt = human_receipt("mira", &id);
            let claim = match *kind {
                "partial" => json!({"human": {"sub": "mira"}}).to_string(),
                "missing_role" => {
                    receipt["human"].as_object_mut().unwrap().remove("role");
                    receipt.to_string()
                }
                _ => format!("{receipt}\nActivity-Receipt: {receipt}"),
            };
            t.commit(
                &id,
                Some("mira"),
                &format!("{id}: created"),
                &format!("Actor: mira\nActivity-Receipt: {claim}"),
                1_000 + index as i64,
            );
            let rel = format!("demo/{id}");
            let out = run_as(t.dir(), &[(&rel, "mira")], Some("mira"));
            assert_eq!(out[&rel]["actor"], "mira", "{kind}: {out:?}");
            assert_eq!(out[&rel]["self_assigned"], false, "{kind}: {out:?}");
        }
    }

    #[test]
    fn a_colliding_handle_does_not_prove_the_same_person() {
        let t = Tracker::new();
        let subject = "mira/fixture";
        let other_subject = "mira@fixture";
        let owner = crate::ident::sanitized(subject);
        assert_eq!(owner, crate::ident::sanitized(other_subject));
        t.commit(
            "D-1",
            Some(&owner),
            "D-1: created",
            &format!(
                "Actor: mira\nActivity-Receipt: {}",
                human_receipt(other_subject, "D-1")
            ),
            1_000,
        );
        let out = run_as(t.dir(), &[("demo/D-1", &owner)], Some(subject));
        assert_eq!(out["demo/D-1"]["self_assigned"], false, "{out:?}");
    }

    /// No tracker repo at all: every asked card reports `null`,
    /// never an error and never a fabricated entry.
    #[test]
    fn a_repo_without_git_reports_null() {
        let dir = tempfile::tempdir().unwrap();
        let out = run(dir.path(), &[("demo/D-1", "mira")]);
        assert!(out["demo/D-1"].is_null(), "{out:?}");
    }
}
