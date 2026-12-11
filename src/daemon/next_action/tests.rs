use super::*;
use crate::adapter::Probe;
use crate::daemon::{AgentCtl, Notify, ServeOptions, StallWatch};
use crate::delivery::{Observed, Record, VerdictRec};
use crate::store::{NewAgent, Take};
use std::collections::BTreeMap;
use std::sync::Mutex;

/// Dispatch calls the seam records — `(issue, to)`.
type Dispatches = Arc<Mutex<Vec<(String, String)>>>;

const SHA1: &str = "1111111111111111111111111111111111111111";
const PR1: &str = "https://github.com/acme/app/pull/7";

fn shared() -> (tempfile::TempDir, Arc<Shared>, Dispatches) {
    let dir = tempfile::TempDir::new().unwrap();
    let calls: Dispatches = Arc::new(Mutex::new(Vec::new()));
    let seen = Arc::clone(&calls);
    let s = Shared::new(
        dir.path(),
        &ServeOptions {
            checkup_dispatch: Some(Arc::new(move |s, _pm, id, to| {
                seen.lock().unwrap().push((id.to_string(), to.to_string()));
                // The kickoff row a real dispatch leaves behind, so the
                // loop's record can stand on it (CAD-2215).
                let kickoff = format!("d-{}", id.to_lowercase());
                dispatch_row(s, id, to, &kickoff);
                Ok(json!({
                    "dispatched": kickoff,
                    "message": kickoff,
                }))
            })),
            ..ServeOptions::default()
        },
    )
    .unwrap();
    (dir, s, calls)
}

fn worker(s: &Arc<Shared>, alias: &str, endpoint_kind: &str) {
    staff(s, alias, endpoint_kind, "worker", "idle", None, None);
}

/// Register one agent. `team_role` is the model-lookup key and must
/// not, by itself, make the agent a delivery reviewer.
fn staff(
    s: &Arc<Shared>,
    alias: &str,
    endpoint_kind: &str,
    role: &str,
    state: &str,
    params: Option<&str>,
    team_role: Option<&str>,
) {
    s.store
        .register_agent(&NewAgent {
            alias,
            provider: "fake",
            endpoint_kind,
            role,
            cwd: "/tmp",
            sandbox: "read-only",
            instructions: None,
            params,
            team_role,
            model_policy: None,
        })
        .unwrap();
    s.store.set_agent_state(alias, state, None).unwrap();
}

/// A pty lane whose live watch proves it busy — the checkup must
/// leave it alone.
fn busy_pane(s: &Arc<Shared>, alias: &str) {
    let ctl = Arc::new(AgentCtl {
        adapter: Mutex::new(None),
        wake: Notify::new(),
        thread: Mutex::new(None),
        stall: Mutex::new(StallWatch {
            idle_samples: 0,
            idle_since: None,
            last_probe: Some(Probe {
                idle: false,
                reason: "busy marker".into(),
                input_nonempty: false,
                prompt_visible: false,
                busy_marker: true,
                approval_menu: false,
                trust_prompt: false,
                steerable: false,
                queue_pending: false,
            }),
            ..StallWatch::default()
        }),
        cloud_held: std::sync::atomic::AtomicBool::new(false),
    });
    s.lifecycle
        .lock()
        .unwrap()
        .agents
        .insert(alias.to_string(), ctl);
    s.provider_env.set("CADENCE_DEVIN_ORG_ID", "org-test");
}

/// One tracker dir: project `tst` whose repo remote matches PR1,
/// then the issues the test names.
fn pm_scaffold(pm: &std::path::Path) {
    std::fs::create_dir_all(pm.join("notes")).unwrap();
    std::fs::write(
            pm.join("pm.yaml"),
            format!(
                "schema: 1\nnotes_dir: {}\nstatuses:\n- backlog\n- ready\n- doing\n- review\n- done\n- dropped\n",
                pm.join("notes").display()
            ),
        )
        .unwrap();
    std::fs::create_dir_all(pm.join("tst")).unwrap();
    std::fs::write(
        pm.join("tst/project.yaml"),
        "key: tst\nprefix: TST\nrepos:\n- remote: https://github.com/acme/app.git\n",
    )
    .unwrap();
}

/// An issue's `issue.md`: `status` then `extra` carries
/// owner/paths/refs/blocked_by.
fn issue(pm: &std::path::Path, id: &str, status: &str, extra: &str) {
    let dir = pm.join("tst").join(id);
    std::fs::create_dir_all(dir.join("reports")).unwrap();
    std::fs::write(
        dir.join("issue.md"),
        format!(
            "---\nid: {id}\ntitle: test {id}\nstatus: {status}\npriority: P2\n\
                 created: 2026-01-01T00:00:00Z\n{extra}---\n\nacceptance:\n- works\n"
        ),
    )
    .unwrap();
}

/// A `done` report filed by `agent` on `issue`; returns its file
/// name, the `handled` key a record matches.
fn done_report(
    pm: &std::path::Path,
    issue: &str,
    at: i64,
    agent: &str,
    sha: Option<&str>,
    pr: Option<&str>,
) -> String {
    let iso = crate::issue::time::iso(at);
    let compact: String = iso.chars().filter(|c| *c != '-' && *c != ':').collect();
    let name = format!("{compact}-{agent}.md");
    let mut front =
        format!("schema: cadence.report/2\nkind: done\ntask: {issue}\nagent: {agent}\n");
    if let Some(sha) = sha {
        front.push_str(&format!("sha: {sha}\n"));
    }
    if let Some(pr) = pr {
        front.push_str(&format!("pr: {pr}\n"));
    }
    std::fs::write(
        pm.join("tst").join(issue).join("reports").join(&name),
        format!(
            "---\n{front}---\n\n## Expected\n\nx\n\n## Evidence\n\nx\n\n\
                 ## Cause\n\nx\n\n## Correction\n\nx\n\n## Lesson\n\nx\n\n## Next\n\nx\n"
        ),
    )
    .unwrap();
    name
}

/// CAD-2215: an ordinary record stands on the exact native dispatch row
/// it names. Store the row `dispatch_send` writes for a plain issue
/// kickoff: source `dispatch`, no task, the ticket, the worker's lane and
/// an operator sender.
fn dispatch_row(s: &Shared, issue: &str, to: &str, id: &str) {
    s.store
        .enqueue_steered(
            to,
            &format!("kickoff {issue}"),
            None,
            id,
            "dispatch",
            None,
            Some(issue),
            Some("/tmp/cad2215-lane"),
            &crate::store::Sender::Operator,
            &crate::store::Steer::NONE,
            None,
            None,
            None,
        )
        .unwrap();
}

/// Plant a delivery record, mutated by `edit`. Its dispatch row is
/// stored and already worked, so the lane stays idle.
fn record(s: &Arc<Shared>, id: &str, edit: impl FnOnce(&mut Record)) {
    dispatch_row(s, id, "w1", "m-test");
    let Take::Message(kickoff) = s.store.take_queued("w1").unwrap() else {
        panic!("the planted kickoff must be taken");
    };
    assert_eq!(kickoff.id, "m-test", "the lane held another turn first");
    s.store
        .finish(&kickoff, "completed", &json!({}), None)
        .unwrap();
    let mut all = delivery::load(&s.state_dir).unwrap();
    let mut r = Record::new_ordinary(id, "tst", "w1", 1, "m-test");
    edit(&mut r);
    all.insert(id.to_string(), r);
    delivery::save(&s.state_dir, &all).unwrap();
}

fn verdict(verdict: &str, sha: &str) -> VerdictRec {
    VerdictRec {
        verdict: verdict.to_string(),
        sha: sha.to_string(),
        reviewer: "r1".to_string(),
        summary: "needs changes".to_string(),
        report: "TST-1/reports/r.md".to_string(),
        at: 1,
    }
}

fn observed(head: &str, ci_green: bool) -> Observed {
    Observed {
        head: head.to_string(),
        pr_state: "OPEN".to_string(),
        ci_green,
        ..Observed::default()
    }
}

fn outcomes(s: &Shared, alias: &str) -> Vec<String> {
    s.store
        .events_tail(alias, 100)
        .unwrap()
        .iter()
        .filter(|e| e.kind == CHECKUP_EVENT)
        .map(|e| e.payload["outcome"].as_str().unwrap_or("?").to_string())
        .collect()
}

fn records(s: &Shared) -> BTreeMap<String, Record> {
    delivery::load(&s.state_dir).unwrap()
}

// ---- acceptance 1: a revise verdict or red CI gets one fix turn
// on the same PR — never a second ticket ----

#[test]
fn revise_on_the_head_sends_one_fix_turn() {
    let (_d, s, calls) = shared();
    worker(&s, "w1", "fake");
    let pm = tempfile::TempDir::new().unwrap();
    pm_scaffold(pm.path());
    s.provider_env
        .set("CADENCE_PM_DIR", pm.path().to_str().unwrap());
    issue(pm.path(), "TST-1", "review", "");
    let name = done_report(
        pm.path(),
        "TST-1",
        1_700_000_000,
        "w1",
        Some(SHA1),
        Some(PR1),
    );
    record(&s, "TST-1", |r| {
        r.state = State::Working;
        r.head = Some(SHA1.to_string());
        r.pr = Some(PR1.to_string());
        r.verdict = Some(verdict("revise", SHA1));
        r.revisions = 1;
        r.handled = vec![name];
    });

    s.checkup_tick();
    assert_eq!(outcomes(&s, "w1"), ["fix"]);
    let fix = s.store.queued_head("w1").unwrap().expect("a fix turn");
    assert!(fix.id.starts_with("checkup-fix-tst-1-"), "{}", fix.id);
    assert!(fix.body.contains(PR1), "{}", fix.body);
    assert_eq!(fix.source, "review");
    // The fix is a turn, not a ticket: nothing dispatched.
    assert!(calls.lock().unwrap().is_empty());

    // While the fix turn still waits in the queue the lane is a
    // turn-holding lane, not an idle one.
    s.checkup_tick();
    assert_eq!(outcomes(&s, "w1"), ["fix", "leave"]);
    // And still exactly one fix message exists.
    assert!(s.store.queued_head("w1").unwrap().is_some());
}

#[test]
fn red_ci_on_the_head_sends_one_fix_turn() {
    let (_d, s, calls) = shared();
    worker(&s, "w1", "fake");
    let pm = tempfile::TempDir::new().unwrap();
    pm_scaffold(pm.path());
    s.provider_env
        .set("CADENCE_PM_DIR", pm.path().to_str().unwrap());
    issue(pm.path(), "TST-1", "review", "");
    let name = done_report(
        pm.path(),
        "TST-1",
        1_700_000_000,
        "w1",
        Some(SHA1),
        Some(PR1),
    );
    record(&s, "TST-1", |r| {
        r.state = State::Passed;
        r.head = Some(SHA1.to_string());
        r.pr = Some(PR1.to_string());
        r.verdict = Some(verdict("pass", SHA1));
        r.observed = Some(observed(SHA1, false));
        r.handled = vec![name];
    });

    s.checkup_tick();
    assert_eq!(outcomes(&s, "w1"), ["fix"]);
    let fix = s.store.queued_head("w1").unwrap().unwrap();
    assert!(fix.body.contains("CI is failing"), "{}", fix.body);
    assert!(calls.lock().unwrap().is_empty());
}

#[test]
fn a_fix_turn_sent_and_unanswered_escalates_once() {
    let (_d, s, _calls) = shared();
    worker(&s, "w1", "fake");
    let pm = tempfile::TempDir::new().unwrap();
    pm_scaffold(pm.path());
    s.provider_env
        .set("CADENCE_PM_DIR", pm.path().to_str().unwrap());
    issue(pm.path(), "TST-1", "review", "");
    let name = done_report(
        pm.path(),
        "TST-1",
        1_700_000_000,
        "w1",
        Some(SHA1),
        Some(PR1),
    );
    record(&s, "TST-1", |r| {
        r.state = State::Working;
        r.head = Some(SHA1.to_string());
        r.pr = Some(PR1.to_string());
        r.verdict = Some(verdict("revise", SHA1));
        r.revisions = 1;
        r.handled = vec![name];
    });
    // The lane already got this head's fix turn — it took it and
    // went idle without a new done report.
    s.store
        .enqueue(
            "w1",
            "fix it",
            None,
            "checkup-fix-tst-1-111111111111",
            "review",
        )
        .unwrap();
    let Take::Message(m) = s.store.take_queued("w1").unwrap() else {
        panic!("the fix turn must be taken");
    };
    s.store.finish(&m, "completed", &json!({}), None).unwrap();

    s.checkup_tick();
    assert_eq!(outcomes(&s, "w1"), ["escalate"]);
    let esc = crate::master::escalations(&s.state_dir);
    assert!(esc.contains_key("TST-1/next-action"), "{esc:?}");
    // And the row is one Needs-you in the overview.
    let view = crate::overview::overview_cached(&s.state_dir, pm.path());
    let rows: Vec<_> = view["needs_me"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|r| r["kind"].as_str() == Some("next_action"))
        .collect();
    assert_eq!(rows.len(), 1, "{:?}", view["needs_me"]);
    // A second pass records nothing new.
    s.checkup_tick();
    assert_eq!(crate::master::escalations(&s.state_dir).len(), 1);
}

// ---- acceptance 2: a green PR with no reviewer gets one free
// reviewer — the loop's own pick, no author work in those files ----

#[test]
fn unstaffed_green_pr_routes_one_review_to_a_free_reviewer() {
    let (_d, s, calls) = shared();
    worker(&s, "w1", "fake");
    staff(&s, "r1", "fake", "reviewer", "idle", None, None);
    let pm = tempfile::TempDir::new().unwrap();
    pm_scaffold(pm.path());
    s.provider_env
        .set("CADENCE_PM_DIR", pm.path().to_str().unwrap());
    issue(pm.path(), "TST-1", "review", "");
    let name = done_report(
        pm.path(),
        "TST-1",
        1_700_000_000,
        "w1",
        Some(SHA1),
        Some(PR1),
    );
    // The loop saw the done report but nobody was free to review.
    record(&s, "TST-1", |r| {
        r.state = State::Unstaffed;
        r.head = Some(SHA1.to_string());
        r.pr = Some(PR1.to_string());
        r.handled = vec![name];
    });

    s.checkup_tick();
    assert_eq!(outcomes(&s, "w1"), ["review"]);
    let rec = &records(&s)["TST-1"];
    assert_eq!(rec.state, State::Reviewing);
    assert_eq!(rec.reviewer.as_deref(), Some("r1"));
    // The reviewer got the kickoff; the author got nothing.
    assert!(s.store.queued_head("r1").unwrap().is_some());
    assert!(s.store.queued_head("w1").unwrap().is_none());
    assert!(calls.lock().unwrap().is_empty());
}

/// CAD-591: each agent that the old "any idle peer" rule would pick
/// sorts ahead of `rev`. The route lands on `rev` only when the
/// implementer, the busy reviewer, the foreign-PM reviewer, and a
/// `qa` team-role label are all refused.
#[test]
fn review_skips_implementers_busy_reviewers_and_foreign_pm_groups() {
    let (_d, s, calls) = shared();
    worker(&s, "w1", "fake");
    staff(&s, "a-impl", "fake", "worker", "idle", None, None);
    staff(&s, "b-busy", "fake", "reviewer", "busy", None, None);
    staff(
        &s,
        "c-foreign",
        "fake",
        "reviewer",
        "idle",
        Some(r#"{"upstream":"other-pm"}"#),
        None,
    );
    staff(&s, "d-team", "fake", "worker", "idle", None, Some("qa"));
    staff(&s, "rev", "fake", "reviewer", "idle", None, None);
    let pm = tempfile::TempDir::new().unwrap();
    pm_scaffold(pm.path());
    s.provider_env
        .set("CADENCE_PM_DIR", pm.path().to_str().unwrap());
    issue(pm.path(), "TST-1", "review", "");
    let name = done_report(
        pm.path(),
        "TST-1",
        1_700_000_000,
        "w1",
        Some(SHA1),
        Some(PR1),
    );
    record(&s, "TST-1", |r| {
        r.state = State::Unstaffed;
        r.head = Some(SHA1.to_string());
        r.pr = Some(PR1.to_string());
        r.handled = vec![name];
    });

    s.checkup_tick();
    assert_eq!(outcomes(&s, "w1"), ["review"]);
    assert_eq!(records(&s)["TST-1"].reviewer.as_deref(), Some("rev"));
    for alias in ["a-impl", "b-busy", "c-foreign", "d-team", "w1"] {
        assert!(
            s.store.queued_head(alias).unwrap().is_none(),
            "{alias} was handed the review"
        );
    }
    assert!(s.store.queued_head("rev").unwrap().is_some());
    assert!(calls.lock().unwrap().is_empty());
}

#[test]
fn only_implementers_leave_the_review_unstaffed_in_needs_you() {
    let (_d, s, calls) = shared();
    worker(&s, "w1", "fake");
    staff(&s, "rev", "fake", "worker", "idle", None, None);
    let pm = tempfile::TempDir::new().unwrap();
    pm_scaffold(pm.path());
    s.provider_env
        .set("CADENCE_PM_DIR", pm.path().to_str().unwrap());
    issue(pm.path(), "TST-1", "review", "");
    let name = done_report(
        pm.path(),
        "TST-1",
        1_700_000_000,
        "w1",
        Some(SHA1),
        Some(PR1),
    );
    record(&s, "TST-1", |r| {
        r.state = State::Unstaffed;
        r.head = Some(SHA1.to_string());
        r.pr = Some(PR1.to_string());
        r.handled = vec![name];
    });

    s.checkup_tick();
    assert_eq!(outcomes(&s, "w1"), ["escalate"]);
    assert_eq!(records(&s)["TST-1"].state, State::Unstaffed);
    assert!(records(&s)["TST-1"].reviewer.is_none());
    assert!(s.store.queued_head("rev").unwrap().is_none());
    assert!(s.store.queued_head("w1").unwrap().is_none());
    assert!(calls.lock().unwrap().is_empty());
    let view = crate::overview::overview_cached(&s.state_dir, pm.path());
    let rows: Vec<_> = view["needs_me"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|r| r["kind"].as_str() == Some("review_unstaffed"))
        .collect();
    assert_eq!(rows.len(), 1, "{:?}", view["needs_me"]);
}

/// CAD-591: a designated reviewer who is busy is not a fresh
/// assignment. The kickoff is not queued, and Needs-you keeps the
/// unstaffed row.
#[test]
fn busy_reviewer_pool_leaves_the_review_unstaffed_in_needs_you() {
    let (_d, s, calls) = shared();
    worker(&s, "w1", "fake");
    staff(&s, "rev", "fake", "reviewer", "busy", None, None);
    let pm = tempfile::TempDir::new().unwrap();
    pm_scaffold(pm.path());
    s.provider_env
        .set("CADENCE_PM_DIR", pm.path().to_str().unwrap());
    issue(pm.path(), "TST-1", "review", "");
    let name = done_report(
        pm.path(),
        "TST-1",
        1_700_000_000,
        "w1",
        Some(SHA1),
        Some(PR1),
    );
    record(&s, "TST-1", |r| {
        r.state = State::Unstaffed;
        r.head = Some(SHA1.to_string());
        r.pr = Some(PR1.to_string());
        r.handled = vec![name];
    });

    s.checkup_tick();
    assert_eq!(outcomes(&s, "w1"), ["escalate"]);
    assert_eq!(records(&s)["TST-1"].state, State::Unstaffed);
    assert!(records(&s)["TST-1"].reviewer.is_none());
    assert!(s.store.queued_head("rev").unwrap().is_none());
    assert!(s.store.queued_head("w1").unwrap().is_none());
    assert!(calls.lock().unwrap().is_empty());
    let view = crate::overview::overview_cached(&s.state_dir, pm.path());
    let rows: Vec<_> = view["needs_me"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|r| r["kind"].as_str() == Some("review_unstaffed"))
        .collect();
    assert_eq!(rows.len(), 1, "{:?}", view["needs_me"]);
}

#[test]
fn an_unrecorded_done_report_is_kept_for_operator_recovery_only() {
    let (_d, s, calls) = shared();
    worker(&s, "w1", "fake");
    staff(&s, "r1", "fake", "reviewer", "idle", None, None);
    let pm = tempfile::TempDir::new().unwrap();
    pm_scaffold(pm.path());
    s.provider_env
        .set("CADENCE_PM_DIR", pm.path().to_str().unwrap());
    issue(pm.path(), "TST-1", "doing", "");
    let name = done_report(
        pm.path(),
        "TST-1",
        1_700_000_000,
        "w1",
        Some(SHA1),
        Some(PR1),
    );

    // CAD-2215: a done report with no native dispatch receipt is kept
    // for operator recovery only — recorded under its legacy key and
    // never routed to a reviewer.
    s.checkup_tick();
    assert_eq!(outcomes(&s, "w1"), ["leave"]);
    let all = records(&s);
    assert!(!all.contains_key("TST-1"), "{all:?}");
    let legacy = &all[&delivery::legacy_key("TST-1", &name)];
    assert!(!legacy.origin.is_verified_ordinary());
    assert!(legacy.reviewer.is_none());
    assert!(s.store.queued_head("r1").unwrap().is_none());
    assert!(calls.lock().unwrap().is_empty());
}

#[test]
fn a_pr_with_nobody_to_review_is_needs_you_not_a_dispatch() {
    let (_d, s, calls) = shared();
    worker(&s, "w1", "fake");
    let pm = tempfile::TempDir::new().unwrap();
    pm_scaffold(pm.path());
    s.provider_env
        .set("CADENCE_PM_DIR", pm.path().to_str().unwrap());
    issue(pm.path(), "TST-1", "review", "");
    // A ready ticket exists — but the lane's PR still needs its
    // review, so nothing else may start for it.
    issue(pm.path(), "TST-2", "ready", "paths:\n- src/elsewhere.rs\n");
    let name = done_report(
        pm.path(),
        "TST-1",
        1_700_000_000,
        "w1",
        Some(SHA1),
        Some(PR1),
    );
    record(&s, "TST-1", |r| {
        r.state = State::Unstaffed;
        r.head = Some(SHA1.to_string());
        r.pr = Some(PR1.to_string());
        r.handled = vec![name];
    });

    s.checkup_tick();
    // Nobody free: the record stays unstaffed — its row is the
    // operator's — and no ticket goes to the lane.
    assert_eq!(outcomes(&s, "w1"), ["escalate"]);
    assert_eq!(records(&s)["TST-1"].state, State::Unstaffed);
    assert!(calls.lock().unwrap().is_empty());
}

// ---- acceptance 3: a PR waiting on a person dispatches one safe
// ready ticket; the waiting PR is untouched ----

#[test]
fn a_passed_pr_waiting_on_a_person_dispatches_one_safe_ticket() {
    let (_d, s, calls) = shared();
    worker(&s, "w1", "fake");
    let pm = tempfile::TempDir::new().unwrap();
    pm_scaffold(pm.path());
    s.provider_env
        .set("CADENCE_PM_DIR", pm.path().to_str().unwrap());
    issue(pm.path(), "TST-1", "review", "");
    // The safe pick: ready, declared paths touching nothing live.
    issue(pm.path(), "TST-2", "ready", "paths:\n- src/other.rs\n");
    let name = done_report(
        pm.path(),
        "TST-1",
        1_700_000_000,
        "w1",
        Some(SHA1),
        Some(PR1),
    );
    record(&s, "TST-1", |r| {
        r.state = State::Passed;
        r.head = Some(SHA1.to_string());
        r.pr = Some(PR1.to_string());
        r.verdict = Some(verdict("pass", SHA1));
        r.observed = Some(observed(SHA1, true));
        r.handled = vec![name];
    });

    s.checkup_tick();
    assert_eq!(outcomes(&s, "w1"), ["dispatch"]);
    assert_eq!(
        calls.lock().unwrap().as_slice(),
        &[("TST-2".to_string(), "w1".to_string())]
    );
    // The waiting PR's record is untouched — nobody merged it.
    let rec = &records(&s)["TST-1"];
    assert_eq!(rec.state, State::Passed);
    // And the new work enters the loop.
    assert_eq!(records(&s)["TST-2"].worker, "w1");
}

#[test]
fn a_candidate_sharing_files_with_an_open_pr_is_never_picked() {
    let (_d, s, calls) = shared();
    worker(&s, "w1", "fake");
    let pm = tempfile::TempDir::new().unwrap();
    pm_scaffold(pm.path());
    s.provider_env
        .set("CADENCE_PM_DIR", pm.path().to_str().unwrap());
    // The waiting PR declares its surface via the issue's paths.
    issue(
        pm.path(),
        "TST-1",
        "review",
        "paths:\n- src/app.rs\nrefs:\n- kind: pr\n  url: https://github.com/acme/app/pull/7\n",
    );
    // Same file as the open PR — unsafe, and id-ordered first so
    // the pick proves the overlap skip, not a ranking accident.
    issue(pm.path(), "TST-2", "ready", "paths:\n- src/app.rs\n");
    // Disjoint — the safe pick.
    issue(pm.path(), "TST-3", "ready", "paths:\n- src/docs.rs\n");
    let name = done_report(
        pm.path(),
        "TST-1",
        1_700_000_000,
        "w1",
        Some(SHA1),
        Some(PR1),
    );
    record(&s, "TST-1", |r| {
        r.state = State::Passed;
        r.head = Some(SHA1.to_string());
        r.pr = Some(PR1.to_string());
        r.verdict = Some(verdict("pass", SHA1));
        r.observed = Some(observed(SHA1, true));
        r.handled = vec![name];
    });

    s.checkup_tick();
    assert_eq!(outcomes(&s, "w1"), ["dispatch"]);
    assert_eq!(
        calls.lock().unwrap().as_slice(),
        &[("TST-3".to_string(), "w1".to_string())]
    );
}

#[test]
fn an_in_flight_lane_claims_its_files_too() {
    let (_d, s, calls) = shared();
    worker(&s, "w1", "fake");
    let pm = tempfile::TempDir::new().unwrap();
    pm_scaffold(pm.path());
    s.provider_env
        .set("CADENCE_PM_DIR", pm.path().to_str().unwrap());
    issue(pm.path(), "TST-1", "review", "");
    // Another lane holds TST-9 in doing — its declared paths are
    // claimed even with nothing committed yet.
    issue(
        pm.path(),
        "TST-9",
        "doing",
        "paths:\n- src/live.rs\nrefs:\n- kind: worktree\n  path: /tmp/wt-tst9\n",
    );
    issue(pm.path(), "TST-2", "ready", "paths:\n- src/live.rs\n");
    let name = done_report(
        pm.path(),
        "TST-1",
        1_700_000_000,
        "w1",
        Some(SHA1),
        Some(PR1),
    );
    record(&s, "TST-1", |r| {
        r.state = State::Passed;
        r.head = Some(SHA1.to_string());
        r.pr = Some(PR1.to_string());
        r.verdict = Some(verdict("pass", SHA1));
        r.observed = Some(observed(SHA1, true));
        r.handled = vec![name];
    });

    s.checkup_tick();
    // The only candidate overlapped a lane in flight — Needs-you.
    assert_eq!(outcomes(&s, "w1"), ["escalate"]);
    assert!(calls.lock().unwrap().is_empty());
    assert!(crate::master::escalations(&s.state_dir).contains_key("TST-1/next-action"));
}

#[test]
fn a_ticket_done_but_awaiting_acceptance_claims_its_files() {
    let (_d, s, calls) = shared();
    worker(&s, "w1", "fake");
    let pm = tempfile::TempDir::new().unwrap();
    pm_scaffold(pm.path());
    s.provider_env
        .set("CADENCE_PM_DIR", pm.path().to_str().unwrap());
    issue(pm.path(), "TST-1", "review", "");
    // Done on the tracker, PR still open — operator acceptance
    // pending; its paths stay claimed.
    issue(
        pm.path(),
        "TST-9",
        "done",
        "paths:\n- src/accept.rs\nrefs:\n- kind: pr\n  url: https://github.com/acme/app/pull/9\n",
    );
    issue(pm.path(), "TST-2", "ready", "paths:\n- src/accept.rs\n");
    let name = done_report(
        pm.path(),
        "TST-1",
        1_700_000_000,
        "w1",
        Some(SHA1),
        Some(PR1),
    );
    record(&s, "TST-1", |r| {
        r.state = State::Passed;
        r.head = Some(SHA1.to_string());
        r.pr = Some(PR1.to_string());
        r.verdict = Some(verdict("pass", SHA1));
        r.observed = Some(observed(SHA1, true));
        r.handled = vec![name];
    });

    s.checkup_tick();
    assert_eq!(outcomes(&s, "w1"), ["escalate"]);
    assert!(calls.lock().unwrap().is_empty());
}

// ---- acceptance 4: nothing safe → exactly one Needs-you row ----

#[test]
fn no_safe_candidate_records_one_needs_you_row() {
    let (_d, s, calls) = shared();
    worker(&s, "w1", "fake");
    let pm = tempfile::TempDir::new().unwrap();
    pm_scaffold(pm.path());
    s.provider_env
        .set("CADENCE_PM_DIR", pm.path().to_str().unwrap());
    issue(pm.path(), "TST-1", "review", "");
    let name = done_report(
        pm.path(),
        "TST-1",
        1_700_000_000,
        "w1",
        Some(SHA1),
        Some(PR1),
    );
    record(&s, "TST-1", |r| {
        r.state = State::Passed;
        r.head = Some(SHA1.to_string());
        r.pr = Some(PR1.to_string());
        r.verdict = Some(verdict("pass", SHA1));
        r.observed = Some(observed(SHA1, true));
        r.handled = vec![name];
    });

    s.checkup_tick();
    assert_eq!(outcomes(&s, "w1"), ["escalate"]);
    assert!(calls.lock().unwrap().is_empty());
    let esc = crate::master::escalations(&s.state_dir);
    assert_eq!(esc.len(), 1, "{esc:?}");
    assert!(esc.contains_key("TST-1/next-action"));
    // The alert remains exactly once, as a secondary cause when a
    // reviewed green merge gives the operator a concrete next step.
    let view = crate::overview::overview_cached(&s.state_dir, pm.path());
    let rows: Vec<_> = view["needs_me"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|r| {
            r["causes"]
                .as_array()
                .is_some_and(|causes| causes.iter().any(|c| c["cause"] == "next_action"))
        })
        .collect();
    assert_eq!(rows.len(), 1, "{:?}", view["needs_me"]);
    assert_eq!(rows[0]["audience"], "operator");
    assert_eq!(rows[0]["kind"], "merge_decision");
    assert_eq!(rows[0]["merge"]["sha"], SHA1);
    assert_eq!(rows[0]["merge"]["pr"], PR1);
    // Pass two: still one record, still one row.
    s.checkup_tick();
    assert_eq!(crate::master::escalations(&s.state_dir).len(), 1);
    assert_eq!(outcomes(&s, "w1"), ["escalate", "escalate"]);
}

// ---- acceptance 5: busy lanes are left alone; the action never
// merges or touches a provider ----

#[test]
fn a_lane_with_a_turn_is_visited_but_never_actioned() {
    let (_d, s, calls) = shared();
    worker(&s, "w1", "fake");
    let pm = tempfile::TempDir::new().unwrap();
    pm_scaffold(pm.path());
    s.provider_env
        .set("CADENCE_PM_DIR", pm.path().to_str().unwrap());
    issue(pm.path(), "TST-1", "review", "");
    issue(pm.path(), "TST-2", "ready", "paths:\n- src/o.rs\n");
    let name = done_report(
        pm.path(),
        "TST-1",
        1_700_000_000,
        "w1",
        Some(SHA1),
        Some(PR1),
    );
    record(&s, "TST-1", |r| {
        r.state = State::Passed;
        r.head = Some(SHA1.to_string());
        r.pr = Some(PR1.to_string());
        r.verdict = Some(verdict("pass", SHA1));
        r.observed = Some(observed(SHA1, true));
        r.handled = vec![name];
    });
    // A queued turn is in flight — the lane is a turn-holding
    // lane, never an idle one.
    s.store
        .enqueue("w1", "work", None, "m-turn", "test")
        .unwrap();

    s.checkup_tick();
    assert_eq!(outcomes(&s, "w1"), ["leave"]);
    assert!(calls.lock().unwrap().is_empty());
}

#[test]
fn a_busy_pane_is_left_alone() {
    let (_d, s, calls) = shared();
    worker(&s, "w1", "pty");
    let pm = tempfile::TempDir::new().unwrap();
    pm_scaffold(pm.path());
    s.provider_env
        .set("CADENCE_PM_DIR", pm.path().to_str().unwrap());
    issue(pm.path(), "TST-1", "review", "");
    issue(pm.path(), "TST-2", "ready", "paths:\n- src/o.rs\n");
    let name = done_report(
        pm.path(),
        "TST-1",
        1_700_000_000,
        "w1",
        Some(SHA1),
        Some(PR1),
    );
    record(&s, "TST-1", |r| {
        r.state = State::Passed;
        r.head = Some(SHA1.to_string());
        r.pr = Some(PR1.to_string());
        r.verdict = Some(verdict("pass", SHA1));
        r.observed = Some(observed(SHA1, true));
        r.handled = vec![name];
    });
    busy_pane(&s, "w1");

    s.checkup_tick();
    assert_eq!(outcomes(&s, "w1"), ["leave"]);
    assert!(calls.lock().unwrap().is_empty());
    assert!(crate::master::escalations(&s.state_dir).is_empty());
}

#[test]
fn a_not_idle_agent_is_left_alone() {
    let (_d, s, calls) = shared();
    worker(&s, "w1", "fake");
    s.store.set_agent_state("w1", "busy", None).unwrap();
    let pm = tempfile::TempDir::new().unwrap();
    pm_scaffold(pm.path());
    s.provider_env
        .set("CADENCE_PM_DIR", pm.path().to_str().unwrap());
    issue(pm.path(), "TST-1", "review", "");
    issue(pm.path(), "TST-2", "ready", "paths:\n- src/o.rs\n");
    done_report(
        pm.path(),
        "TST-1",
        1_700_000_000,
        "w1",
        Some(SHA1),
        Some(PR1),
    );

    s.checkup_tick();
    assert_eq!(outcomes(&s, "w1"), ["leave"]);
    assert!(calls.lock().unwrap().is_empty());
}

#[test]
fn nothing_merges_and_no_provider_starts() {
    let (_d, s, _calls) = shared();
    worker(&s, "w1", "fake");
    let pm = tempfile::TempDir::new().unwrap();
    pm_scaffold(pm.path());
    s.provider_env
        .set("CADENCE_PM_DIR", pm.path().to_str().unwrap());
    issue(pm.path(), "TST-1", "review", "");
    let name = done_report(
        pm.path(),
        "TST-1",
        1_700_000_000,
        "w1",
        Some(SHA1),
        Some(PR1),
    );
    record(&s, "TST-1", |r| {
        r.state = State::Passed;
        r.head = Some(SHA1.to_string());
        r.pr = Some(PR1.to_string());
        r.verdict = Some(verdict("pass", SHA1));
        r.observed = Some(observed(SHA1, true));
        r.handled = vec![name];
    });

    s.checkup_tick();
    // A mergeable-looking record stays Passed — the checkup is
    // not a merger.
    assert_eq!(records(&s)["TST-1"].state, State::Passed);
    let kinds: Vec<String> = s
        .store
        .events_tail(DAEMON_ALIAS, 100)
        .unwrap()
        .iter()
        .map(|e| e.kind.clone())
        .collect();
    assert!(
        kinds
            .iter()
            .all(|k| !k.contains("merge") && !k.contains("restart")),
        "{kinds:?}"
    );
}

// ---- one action, exactly ----

#[test]
fn one_action_per_idle_lane_per_pass() {
    let (_d, s, calls) = shared();
    worker(&s, "w1", "fake");
    let pm = tempfile::TempDir::new().unwrap();
    pm_scaffold(pm.path());
    s.provider_env
        .set("CADENCE_PM_DIR", pm.path().to_str().unwrap());
    issue(pm.path(), "TST-1", "review", "");
    issue(pm.path(), "TST-2", "ready", "paths:\n- src/o.rs\n");
    let name = done_report(
        pm.path(),
        "TST-1",
        1_700_000_000,
        "w1",
        Some(SHA1),
        Some(PR1),
    );
    // Fix is due AND a safe ticket exists — exactly the fix goes
    // out; the lane is not asked to start a second ticket too.
    record(&s, "TST-1", |r| {
        r.state = State::Working;
        r.head = Some(SHA1.to_string());
        r.pr = Some(PR1.to_string());
        r.verdict = Some(verdict("revise", SHA1));
        r.revisions = 1;
        r.handled = vec![name];
    });

    s.checkup_tick();
    assert_eq!(outcomes(&s, "w1"), ["fix"]);
    assert!(calls.lock().unwrap().is_empty());
    assert_eq!(s.store.queued_head("w1").unwrap().unwrap().source, "review");
}

#[test]
fn a_raced_ticket_leaves_ready_between_pick_and_dispatch() {
    // dispatch_one itself re-checks under dispatch_lock: called
    // directly on a ticket already doing, it refuses.
    let (_d, s, calls) = shared();
    worker(&s, "w1", "fake");
    let pm = tempfile::TempDir::new().unwrap();
    pm_scaffold(pm.path());
    s.provider_env
        .set("CADENCE_PM_DIR", pm.path().to_str().unwrap());
    issue(pm.path(), "TST-2", "doing", "paths:\n- src/o.rs\n");
    let p = Pm::at(pm.path()).unwrap();
    let agent = s.store.agent("w1").unwrap();
    let (outcome, _) = s.dispatch_one(&p, &agent, "TST-2", "tst").unwrap();
    assert_eq!(outcome, Outcome::Leave);
    assert!(calls.lock().unwrap().is_empty());
}

#[test]
fn a_ticket_owned_by_someone_else_is_never_picked() {
    let (_d, s, calls) = shared();
    worker(&s, "w1", "fake");
    let pm = tempfile::TempDir::new().unwrap();
    pm_scaffold(pm.path());
    s.provider_env
        .set("CADENCE_PM_DIR", pm.path().to_str().unwrap());
    issue(pm.path(), "TST-1", "review", "");
    // Ready and safe — but bound to another lane.
    issue(
        pm.path(),
        "TST-2",
        "ready",
        "owner: w9\npaths:\n- src/o.rs\n",
    );
    let name = done_report(
        pm.path(),
        "TST-1",
        1_700_000_000,
        "w1",
        Some(SHA1),
        Some(PR1),
    );
    record(&s, "TST-1", |r| {
        r.state = State::Passed;
        r.head = Some(SHA1.to_string());
        r.pr = Some(PR1.to_string());
        r.verdict = Some(verdict("pass", SHA1));
        r.observed = Some(observed(SHA1, true));
        r.handled = vec![name];
    });

    s.checkup_tick();
    assert_eq!(outcomes(&s, "w1"), ["escalate"]);
    assert!(calls.lock().unwrap().is_empty());
}
