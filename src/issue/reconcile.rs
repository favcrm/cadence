//! CAD-754 `issue reconcile` — close the gap between merge reality
//! and tracker status. `doing`/`review` is a claims ledger: work that
//! landed keeps its status until someone sweeps it (on 2026-09-28,
//! 86 of 101 `doing` leaves and 13 of 14 `review` items already had
//! merged PRs). The sweep classifies every `doing`/`review` LEAF
//! issue — containers derive — and marks `done` the ones whose
//! recorded work provably merged, in the same commit shape as
//! `mark_done_on_merge` (CAD-449), one per issue naming the evidence.
//!
//! Evidence channels, in order of authority:
//! - a recorded `pr:` ref (`gh pr view <url>`) that reports merged
//! - a `branch`/worktree ref whose branch a merged GitHub PR covered
//!   (`gh pr list --head`), head-commit checked like `pr_merged`
//! - a branch tip that landed on the verified integration branch
//!   (ancestry | pr, or a cherry/patch content guess — which closes the
//!   issue only; `finish` never deletes on a guess, CAD-2181)
//!
//! A close additionally requires: no OPEN PR on any of the issue's
//! branches or pr refs (a post-merge revision in flight means the
//! ticket is still live work), and — when a merge timestamp is
//! known — no claim recorded after it (a re-claim means a second
//! increment started). When merge evidence exists but GitHub cannot
//! be checked, the issue is `held`, never closed on a guess.
//!
//! After the flips, `finish --merged` sweeps the worktree refs the
//! same merge evidence already proved — `reconcile` is the status
//! half of the same reality check. The daemon tick (watch.rs) calls
//! [`run_daemon`], which skips the finish sweep: probing worktree
//! liveness goes through `client::rpc`, which the daemon must not
//! issue to itself unbounded (the CAD-1021 reclaim pass is the bounded
//! exception: `finish::with_probe_timeout` caps each probe).

use std::collections::{HashMap, HashSet};
use std::path::Path;
use std::time::{Duration, Instant};

use serde_json::{json, Value};

use crate::error::{Error, Result};
use crate::issue::{board, finish, line_times::LineTimes, model, project, start, time, write, Pm};

mod probe;

pub use probe::Pr;
use probe::{classify, gh_list, gh_view, note_fresh, probe, PrLookup, PrView, Verdict};

/// One lock-wait deadline shared by every close of a CLI reconcile
/// (CAD-1153): a busy tracker costs at most this across the whole run
/// — not `wait` per close — so N merged tickets cannot block ~N x 30 s.
/// The daemon path passes `None` and keeps the never-wait rule.
const CLI_CLOSE_LOCK_WAIT: Duration = Duration::from_secs(30);

/// `issue reconcile [--project P] [--dry-run] [--limit N]` — the
/// sweep. Leaf issues whose file OR derived status is `doing`/`review`
/// are marked done when their recorded work merged. The derived side
/// (CAD-823) covers a ticket whose file never left backlog/ready
/// while a note or a live job says in flight — a verdict no longer
/// fakes `done`, so it must still reach the probe — and a live job
/// still outranks even a terminal file (CAD-244). The notes-derived
/// arm admits only a fresh note: a `status:` write recorded after the
/// newest tagged note (an operator park/reopen) wins, and a failed
/// history walk admits nothing through it — the sweep reports that
/// failure on `history` instead of widening on a guess (CAD-878).
/// A job-derived candidate needs no history at all; it widens even
/// when the walk fails. (One commit per issue, `mark_done_on_merge`
/// semantics: `expect` pins the status it was read at so a mid-sweep
/// reopen is never overwritten.) `held`/`stalled` rows are reported,
/// not moved. `limit` charges only evidence-bearing candidates — an
/// issue with lanes or `pr:` refs; a ref-less candidate classifies
/// `skipped` for free so idle note-driven tickets ahead of it never
/// starve it. The CLI starts at the head; daemon ticks retain a
/// rotating cursor so unresolved candidates cannot starve later ones
/// (see [`run_daemon`]).
/// Then `finish --merged` sweeps the same evidence — worktree refs
/// and branches the merge already covered get cleaned up.
pub fn run(
    pm: &Pm,
    project: Option<&str>,
    dry_run: bool,
    actor: &str,
    state_dir: &Path,
    limit: usize,
) -> Result<Value> {
    run_with_clock(
        pm,
        project,
        dry_run,
        actor,
        state_dir,
        limit,
        &write::RealWait,
    )
}

/// `run` bounded to one ticket (CAD-1377): `issue` names the only
/// candidate the sweep classifies and the only issue whose lanes the
/// cleanup half sweeps — every other `doing`/`review` leaf stays
/// untouched (no probe, no row, no finish work). A `limit` still caps
/// the selected candidates that reach classification; the rest are
/// reported under `deferred`, never implied complete. `issue` must
/// already exist (the CLI resolves it before the sweep, so an
/// unknown id or a `--project` mismatch refuses ahead of any probe);
/// a ticket whose file status is already terminal is reported
/// `skipped`/`already-done` — done is not delete proof, its lanes
/// still face `finish`'s guard.
pub fn run_selected(
    pm: &Pm,
    issue: &str,
    project: Option<&str>,
    dry_run: bool,
    actor: &str,
    state_dir: &Path,
    limit: usize,
) -> Result<Value> {
    run_inner_with_selected(
        pm,
        project,
        dry_run,
        actor,
        Some(state_dir),
        limit,
        None,
        Some(issue),
        &gh_list,
        &gh_view,
        Some(Instant::now() + CLI_CLOSE_LOCK_WAIT),
        &write::RealWait,
        &LineTimes::load,
    )
}

/// [`run`] on an injected [`write::WaitClock`] (CAD-1359): the same
/// production entry — the shared close deadline is still
/// `clock.now() + CLI_CLOSE_LOCK_WAIT`, computed once, and each close
/// waits the real `try_lock` loop on its remaining budget. `pub(crate)`
/// for the deterministic shared-deadline check; production passes
/// [`write::RealWait`].
#[allow(clippy::too_many_arguments)]
pub(crate) fn run_with_clock(
    pm: &Pm,
    project: Option<&str>,
    dry_run: bool,
    actor: &str,
    state_dir: &Path,
    limit: usize,
    clock: &dyn write::WaitClock,
) -> Result<Value> {
    run_inner_with(
        pm,
        project,
        dry_run,
        actor,
        Some(state_dir),
        limit,
        None,
        &gh_list,
        &gh_view,
        Some(clock.now() + CLI_CLOSE_LOCK_WAIT),
        clock,
        &LineTimes::load,
    )
}

/// The daemon tick — same sweep without the finish pass: worktree
/// liveness probes go through `client::rpc`, which the daemon must
/// not call on itself unbounded (CAD-754; the CAD-1021 reclaim pass
/// bounds its probes). `limit` caps issues per tick; `cursor` is the
/// daemon-owned continuation: the id of the last evidence-bearing
/// candidate the previous tick examined. The sweep resumes strictly
/// after it in natural id order and wraps to the head once, so a
/// persistently unresolved prefix can never starve later merged
/// tickets (CAD-1241). The result carries `"cursor"` — the last
/// candidate this run classified — for the caller to hold; a deleted
/// cursor resumes at its natural successor, insertions are reached
/// when the rotation wraps, and a failed run returns `Err`, leaving
/// the caller's cursor untouched.
pub fn run_daemon(pm: &Pm, actor: &str, limit: usize, cursor: Option<&str>) -> Result<Value> {
    run_inner(
        pm, None, false, actor, None, limit, cursor, &gh_list, &gh_view, None,
    )
}

/// The `LineTimes::load` seam — tests inject a failure or a fixed
/// clock so the sweep's fail-closed notes arm is provable without
/// timing games. The string is the load error the sweep reports.
type HistoryLoad<'a> = &'a dyn Fn(&Path, Duration) -> std::result::Result<LineTimes, String>;

/// Scrub before truncating so a credential is never cut into an
/// unrecognizable prefix. Keep one bounded, control-free diagnostic
/// line for both sweep output and daemon logs.
fn safe_history_error(e: &str) -> String {
    let line = e.lines().next().unwrap_or("");
    crate::doctor::host::redact_argv(&[line])
        .chars()
        .filter(|c| !c.is_control())
        .take(512)
        .collect()
}

/// The scrubbed history-load error when the sweep's walk failed, for
/// every output consumer (CLI rows, the sync post-pass, the daemon
/// tick) — `Some` only on `"state": "failed"`, so a caller prints it
/// or skips it in one check instead of re-reading two JSON fields.
pub fn history_failure(out: &Value) -> Option<&str> {
    if out["history"]["state"].as_str() == Some("failed") {
        Some(out["history"]["error"].as_str().unwrap_or("unknown"))
    } else {
        None
    }
}

#[allow(clippy::too_many_arguments)]
fn run_inner(
    pm: &Pm,
    project: Option<&str>,
    dry_run: bool,
    actor: &str,
    state_dir: Option<&Path>,
    limit: usize,
    cursor: Option<&str>,
    pr_list: PrLookup<'_>,
    pr_view: PrView<'_>,
    close_lock_deadline: Option<Instant>,
) -> Result<Value> {
    run_inner_with(
        pm,
        project,
        dry_run,
        actor,
        state_dir,
        limit,
        cursor,
        pr_list,
        pr_view,
        close_lock_deadline,
        &write::RealWait,
        &LineTimes::load,
    )
}

/// [`run_inner`] on an injected [`write::WaitClock`] (CAD-1359): each
/// close passes the real try_lock retry loop the deadline's remaining
/// budget measured on `clock` — identical arithmetic to the wall-time
/// path, only the clock source differs.
#[allow(clippy::too_many_arguments)]
fn run_inner_with(
    pm: &Pm,
    project: Option<&str>,
    dry_run: bool,
    actor: &str,
    state_dir: Option<&Path>,
    limit: usize,
    cursor: Option<&str>,
    pr_list: PrLookup<'_>,
    pr_view: PrView<'_>,
    close_lock_deadline: Option<Instant>,
    clock: &dyn write::WaitClock,
    history: HistoryLoad<'_>,
) -> Result<Value> {
    run_inner_with_selected(
        pm,
        project,
        dry_run,
        actor,
        state_dir,
        limit,
        cursor,
        None,
        pr_list,
        pr_view,
        close_lock_deadline,
        clock,
        history,
    )
}

fn is_in_flight(status: &str) -> bool {
    matches!(status, "doing" | "review")
}

struct ReconcileScope<'a> {
    project: Option<&'a str>,
    dry_run: bool,
    actor: &'a str,
    state_dir: Option<&'a Path>,
    limit: usize,
    cursor: Option<&'a str>,
    selected: Option<&'a str>,
}

struct ReconcileDeps<'a> {
    pr_list: PrLookup<'a>,
    pr_view: PrView<'a>,
    close_lock_deadline: Option<Instant>,
    clock: &'a dyn write::WaitClock,
    history: HistoryLoad<'a>,
}

struct LoadedBoard {
    jobs: board::JobState,
    views: Vec<board::View>,
    children: HashSet<String>,
    times: Option<LineTimes>,
    history_state: Value,
}

#[derive(Default)]
struct ClassifySummary {
    done: Vec<String>,
    held: Vec<String>,
    stalled: Vec<String>,
    errors: Vec<String>,
    deferred: Vec<String>,
    classified: usize,
    last_classified: Option<String>,
}

struct CloseEvidence<'a> {
    how: &'static str,
    branch: String,
    pr: Option<u64>,
    merged_at: Option<i64>,
    targets: Vec<probe::LaneTarget<'a>>,
    linked_targets: Vec<probe::LinkedTarget>,
}

enum CloseTransition {
    Closed,
    Failed,
    Unchanged,
}

/// [`run_inner_with`] plus the `--issue` selector (CAD-1377):
/// `selected` narrows the sweep — after views and the children set
/// are derived — to exactly that issue and gates its cleanup half on
/// a safe verdict.
#[allow(clippy::too_many_arguments)]
fn run_inner_with_selected(
    pm: &Pm,
    project: Option<&str>,
    dry_run: bool,
    actor: &str,
    state_dir: Option<&Path>,
    limit: usize,
    cursor: Option<&str>,
    selected: Option<&str>,
    pr_list: PrLookup<'_>,
    pr_view: PrView<'_>,
    close_lock_deadline: Option<Instant>,
    clock: &dyn write::WaitClock,
    history: HistoryLoad<'_>,
) -> Result<Value> {
    let scope = ReconcileScope {
        project,
        dry_run,
        actor,
        state_dir,
        limit,
        cursor,
        selected,
    };
    let deps = ReconcileDeps {
        pr_list,
        pr_view,
        close_lock_deadline,
        clock,
        history,
    };
    run_reconcile_selected(pm, &scope, &deps)
}

fn run_reconcile_selected(
    pm: &Pm,
    scope: &ReconcileScope<'_>,
    deps: &ReconcileDeps<'_>,
) -> Result<Value> {
    let mut board = load_reconcile_board(pm, scope, deps.history)?;
    let mut rows = Vec::new();
    let mut selected_has_lanes = false;
    if let Some(sel) = scope.selected {
        selected_has_lanes =
            narrow_selected_issue(&mut board.views, &board.children, sel, &mut rows)?;
    }
    let summary = classify_candidates(pm, scope, deps, &board, &mut rows);
    let (finish, cleanup_deferred) =
        run_cleanup_sweep(pm, scope, &board.views, &rows, selected_has_lanes)?;
    Ok(build_reconcile_report(
        scope,
        &board,
        summary,
        rows,
        cleanup_deferred,
        finish,
    ))
}

fn load_reconcile_board(
    pm: &Pm,
    scope: &ReconcileScope<'_>,
    history: HistoryLoad<'_>,
) -> Result<LoadedBoard> {
    let issues = board::load_all(&pm.dir, scope.project)?;
    // Candidacy follows the derived status, not only the file field:
    // a verdict note no longer fakes `done` (CAD-823), so a ticket
    // whose file was never moved off backlog/ready — but whose notes
    // or job derive doing|review — must still reach the probe, else a
    // merged PR strands it at review forever.
    //
    // Unknown job state narrows candidacy (a job-derived `doing`
    // cannot widen), which is the safe direction — but the report
    // names it, so a stranded ticket is diagnosable instead of
    // silent. A tracker-only caller keeps pre-job derivation.
    let jobs = scope
        .state_dir
        .map(board::fetch_job_state)
        .unwrap_or_else(board::JobState::tracker_only);
    let mut views = board::views_with_job_state(&pm.config.notes_dir(), issues, &jobs);
    // CAD-1241 continuation: rotate the natural-ordered board so the
    // sweep starts strictly after `cursor` and wraps once to the head.
    // A bounded tick then spends its budget on the NEXT batch instead
    // of re-examining the same unresolved prefix every run; one pass
    // over the rotated list never revisits a candidate in the same
    // tick. A cursor id that no longer exists lands on its natural
    // successor; a cursor at or past the end wraps to the start.
    if let Some(c) = scope.cursor {
        let key = board::natural_key(c);
        let start = views
            .iter()
            .position(|v| board::natural_key(&v.issue.front.id) > key)
            .unwrap_or(views.len());
        views.rotate_left(start);
    }
    // `status:` line times from tracker history — the note-driven arm
    // is only as fresh as the newest note vs the last status write
    // (a status move after the note is a deliberate park/reopen and
    // wins). When the walk fails the notes arm does not widen — a
    // candidacy that cannot tell a park from a fresh note stays
    // parked — and the failure is reported on the sweep's `history`
    // field instead of swallowed, so a stuck walk is diagnosable
    // rather than silently starving every note-driven ticket. Jobs
    // still widen on their own; file `doing`/`review` rows are
    // unaffected.
    let (times, history_state) = match history(&pm.dir, Duration::from_secs(10)) {
        Ok(t) => (Some(t), json!({"state": "ok"})),
        Err(e) => (
            None,
            json!({"state": "failed", "error": safe_history_error(&e)}),
        ),
    };
    // Owned strings: the `--issue` narrowing below mutates `views`,
    // which a borrowed set could not outlive.
    let children: HashSet<String> = views
        .iter()
        .filter_map(|v| v.issue.front.parent.clone())
        .collect();
    Ok(LoadedBoard {
        jobs,
        views,
        children,
        times,
        history_state,
    })
}

fn narrow_selected_issue(
    views: &mut Vec<board::View>,
    children: &HashSet<String>,
    sel: &str,
    rows: &mut Vec<Value>,
) -> Result<bool> {
    // CAD-1377: `--issue` selects one ticket. The full board is
    // derived first so parent/container relationships stay correct,
    // THEN the view list narrows to the selected id — every other
    // candidate is filtered out BEFORE its probe, so its recorded
    // lanes cost no git/gh/spawn work at all (the probe itself runs
    // git: worktree roots and repo identity). An already-done selected
    // ticket is no status candidate, but its lanes are still reported
    // to the cleanup half — `done` is not delete proof.
    eprintln!("reconcile: scoping to {sel}");
    let Some(i) = views.iter().position(|v| v.issue.front.id == sel) else {
        return Err(Error::rejected(format!(
            "Unknown issue '{sel}' — `cadence issue ls` lists what exists"
        )));
    };
    let view = views.swap_remove(i);
    let f = &view.issue.front;
    let has_children = children.contains(f.id.as_str());
    let mut candidate = !has_children && model::item_type(f, has_children) != "epic";
    if candidate
        && !is_in_flight(&f.status)
        && !(is_in_flight(&view.status) && matches!(view.status_source, "job" | "notes"))
    {
        // Terminal or never-in-flight — the row says why the
        // close phase skipped it. Only a file status of `done`
        // earns the cleanup shortcut: a parked `ready`/`backlog`
        // or a `dropped` ticket has no merge evidence behind it,
        // so its lanes defer rather than sweep on a label.
        let mut row = json!({"issue": f.id, "status": f.status});
        row["detail"] = json!({});
        row["outcome"] = json!("skipped");
        row["reason"] = json!(if f.status == "done" {
            "already-done"
        } else {
            "not-in-flight"
        });
        rows.push(row);
        candidate = false;
    }
    let selected_has_lanes = !start::open_worktrees(f).is_empty();
    *views = if candidate { vec![view] } else { Vec::new() };
    Ok(selected_has_lanes)
}

fn classify_candidates(
    pm: &Pm,
    scope: &ReconcileScope<'_>,
    deps: &ReconcileDeps<'_>,
    board: &LoadedBoard,
    rows: &mut Vec<Value>,
) -> ClassifySummary {
    let mut summary = ClassifySummary::default();
    let mut projects = HashMap::new();
    for v in &board.views {
        let f = &v.issue.front;
        if !is_in_flight(&f.status)
            && !(is_in_flight(&v.status)
                && (v.status_source == "job"
                    || (v.status_source == "notes" && note_fresh(board.times.as_ref(), v))))
        {
            continue;
        }
        let is_parent = board.children.contains(f.id.as_str());
        if is_parent || model::item_type(f, is_parent) == "epic" {
            continue;
        }
        // CAD-1377: the budget is decided BEFORE the probe — `probe`
        // itself runs git (worktree roots, repo identity), so a
        // deferred ticket must be counted from its refs, never
        // probed. Ref-less candidates classify `skipped` for free and
        // never starve real probes.
        let evidence_bearing = f
            .refs
            .iter()
            .any(|r| matches!(r.kind.as_str(), "worktree" | "branch" | "pr"));
        if evidence_bearing && scope.limit > 0 && summary.classified >= scope.limit {
            summary.deferred.push(f.id.clone());
            continue;
        }
        let p = probe(&v.issue);
        if evidence_bearing {
            summary.classified += 1;
            // The id of the last evidence-bearing candidate this run examined
            // — advanced on every classify outcome so the next bounded tick
            // resumes strictly after it instead of repeating the prefix.
            summary.last_classified = Some(p.id.clone());
        }
        let project = if evidence_bearing {
            let key = v.issue.project.as_str();
            projects
                .entry(key)
                .or_insert_with(|| project::load(&pm.dir.join(key).join("project.yaml")).ok())
                .as_ref()
        } else {
            None
        };
        let (verdict, detail) = classify(&p, project, deps.pr_list, deps.pr_view);
        let mut row = json!({"issue": p.id, "status": p.status});
        row["detail"] = detail;
        match verdict {
            Verdict::Skip(why) => {
                row["outcome"] = json!("skipped");
                row["reason"] = json!(why);
            }
            Verdict::Open(why) => {
                row["outcome"] = json!("open");
                row["reason"] = json!(why);
            }
            Verdict::Stalled => {
                row["outcome"] = json!("stalled");
                row["reason"] = json!("pr-closed-unmerged");
                summary.stalled.push(p.id.clone());
            }
            Verdict::Held(why) => {
                row["outcome"] = json!("held");
                row["reason"] = json!(why);
                summary.held.push(p.id.clone());
            }
            Verdict::Close(ev) => match apply_close_verdict(pm, scope, deps, &p, f, ev, &mut row) {
                CloseTransition::Closed => summary.done.push(p.id.clone()),
                CloseTransition::Failed => summary.errors.push(p.id.clone()),
                CloseTransition::Unchanged => {}
            },
        }
        rows.push(row);
    }
    summary
}

fn delivery_refs(front: &model::Front) -> impl Iterator<Item = (&str, &str)> {
    front.refs.iter().filter_map(|r| {
        let target = match r.kind.as_str() {
            "worktree" | "branch" => r.path.as_deref(),
            "pr" => r.url.as_deref().or(r.path.as_deref()),
            _ => None,
        }?;
        Some((r.kind.as_str(), target))
    })
}

fn apply_close_verdict(
    pm: &Pm,
    scope: &ReconcileScope<'_>,
    deps: &ReconcileDeps<'_>,
    p: &probe::Probe<'_>,
    before: &model::Front,
    ev: CloseEvidence<'_>,
    row: &mut Value,
) -> CloseTransition {
    let why = match (ev.pr, ev.merged_at) {
        (Some(n), Some(at)) => format!(
            "reconcile: {} merged ({}, PR #{n}, {})",
            ev.branch,
            ev.how,
            time::iso(at)
        ),
        (Some(n), None) => format!("reconcile: {} merged ({}, PR #{n})", ev.branch, ev.how),
        _ => format!("reconcile: {} merged ({})", ev.branch, ev.how),
    };
    row["merged_by"] = json!(ev.how);
    row["evidence"] = json!(why);
    if scope.dry_run {
        row["outcome"] = json!("would-close");
        return CloseTransition::Unchanged;
    }
    let wait = deps
        .close_lock_deadline
        .map(|d| d.saturating_duration_since(deps.clock.now()))
        .unwrap_or(Duration::ZERO);
    let result = write::lock_for_done_write(pm, &p.id, wait, deps.clock).and_then(|lock| {
        write::mark_done_on_merge_locked_if(
            pm,
            &lock,
            &p.id,
            &why,
            scope.actor,
            Some(&p.status),
            |project, current| {
                if !delivery_refs(before).eq(delivery_refs(current))
                    || before.claim.as_ref().map(|c| &c.at) != current.claim.as_ref().map(|c| &c.at)
                {
                    return Err(Error::rejected(
                        "lane refs, PR refs, or claim changed during reconcile — retry",
                    ));
                }
                if p.missing_checkouts_unchanged()
                    && ev.targets.iter().all(|lane| lane.still_current(project))
                    && ev
                        .linked_targets
                        .iter()
                        .all(|target| target.still_current(p, project))
                {
                    Ok(())
                } else {
                    Err(Error::rejected(
                        "lane tip or integration evidence changed during reconcile — retry",
                    ))
                }
            },
        )
        .map_err(|failure| failure.error)
    });
    match result {
        Ok(None) => {
            row["outcome"] = json!("closed");
            CloseTransition::Closed
        }
        Ok(Some(now)) => {
            row["outcome"] = json!("skipped");
            row["reason"] = json!(format!("status moved to {now} mid-sweep"));
            CloseTransition::Unchanged
        }
        Err(e) => {
            row["outcome"] = json!("error");
            row["reason"] = json!(e.to_string());
            CloseTransition::Failed
        }
    }
}

fn sweep_selected_or_empty(
    pm: &Pm,
    scope: &ReconcileScope<'_>,
    state_dir: &Path,
    cleanup_ids: &[String],
) -> Result<Value> {
    if cleanup_ids.is_empty() {
        Ok(json!({"rows": [], "refused": 0, "dry_run": scope.dry_run}))
    } else {
        finish::sweep_selected(
            pm,
            &cleanup_ids.iter().map(String::as_str).collect::<Vec<_>>(),
            false,
            scope.dry_run,
            scope.actor,
            state_dir,
        )
    }
}

fn run_cleanup_sweep(
    pm: &Pm,
    scope: &ReconcileScope<'_>,
    views: &[board::View],
    rows: &[Value],
    selected_has_lanes: bool,
) -> Result<(Option<Value>, Vec<String>)> {
    // The worktree half: after status flips, sweep the merged open
    // worktree refs in scope — the same merge evidence, one row each.
    // Skipped entirely under the daemon (state_dir None). CAD-1377:
    // a `--issue` or `limit`-bounded run sweeps ONLY the issues it
    // actually examined and whose status verdict is safe — closed,
    // would-close (dry run) or already done. A held, open, stalled or
    // failed-close ticket's lanes are deferred, never implied done:
    // its status says the work may still be live, so cleanup re-proves
    // nothing behind the verdict's back. A `limit 0`, no-selector run
    // keeps the full project sweep as deliberate maintenance.
    let mut cleanup_ids: Vec<String> = Vec::new();
    let mut cleanup_deferred: Vec<String> = Vec::new();
    if let Some(sel) = scope.selected {
        if selected_has_lanes {
            let safe = rows.iter().any(|r| {
                r["issue"].as_str() == Some(sel)
                    && matches!(r["outcome"].as_str(), Some("closed") | Some("would-close"))
            }) || rows.iter().any(|r| {
                r["issue"].as_str() == Some(sel) && r["reason"].as_str() == Some("already-done")
            });
            if safe {
                cleanup_ids.push(sel.to_string());
            } else {
                cleanup_deferred.push(sel.to_string());
            }
        }
    }
    let finish = match scope.state_dir {
        Some(d) if scope.selected.is_some() => {
            if !cleanup_ids.is_empty() {
                eprintln!(
                    "reconcile: cleanup pass over {} issue(s) with recorded lanes",
                    cleanup_ids.len()
                );
            }
            Some(sweep_selected_or_empty(pm, scope, d, &cleanup_ids)?)
        }
        Some(d) if scope.limit > 0 => {
            // Only a verdict-safe ticket's lanes face cleanup: closed,
            // or would-close under dry run. Held, stalled, open and
            // failed-close rows keep their lanes and are deferred —
            // bounded classification must not silently become
            // unbounded cleanup, and a live verdict never sweeps.
            for r in rows {
                let Some(id) = r["issue"].as_str() else {
                    continue;
                };
                match r["outcome"].as_str() {
                    Some("closed") | Some("would-close") => cleanup_ids.push(id.to_string()),
                    _ => {
                        if views
                            .iter()
                            .find(|v| v.issue.front.id == id)
                            .is_some_and(|v| !start::open_worktrees(&v.issue.front).is_empty())
                        {
                            cleanup_deferred.push(id.to_string());
                        }
                    }
                }
            }
            eprintln!(
                "reconcile: cleanup pass over {} safe issue(s); {} deferred",
                cleanup_ids.len(),
                cleanup_deferred.len()
            );
            Some(sweep_selected_or_empty(pm, scope, d, &cleanup_ids)?)
        }
        Some(d) => Some(finish::sweep(
            pm,
            scope.project,
            false,
            scope.dry_run,
            scope.actor,
            d,
        )?),
        None => None,
    };
    Ok((finish, cleanup_deferred))
}

fn build_reconcile_report(
    scope: &ReconcileScope<'_>,
    board: &LoadedBoard,
    summary: ClassifySummary,
    rows: Vec<Value>,
    cleanup_deferred: Vec<String>,
    finish: Option<Value>,
) -> Value {
    let finish_refused = finish
        .as_ref()
        .and_then(|f| f["refused"].as_u64())
        .unwrap_or(0);
    json!({
        "dry_run": scope.dry_run,
        "project": scope.project,
        "scope": scope.selected,
        "classified": summary.classified,
        "deferred": summary.deferred,
        "cleanup_deferred": cleanup_deferred,
        "cursor": summary.last_classified,
        "history": board.history_state,
        "jobs": board.jobs.json(),
        "rows": rows,
        "done": summary.done,
        "held": summary.held,
        "stalled": summary.stalled,
        "errors": summary.errors,
        "finish": finish,
        "finish_refused": finish_refused,
        "partial": !summary.deferred.is_empty()
            || !cleanup_deferred.is_empty()
            || !summary.errors.is_empty()
            || finish_refused > 0,
    })
}

#[cfg(test)]
mod tests {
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
}
