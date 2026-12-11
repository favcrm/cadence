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
mod tests;
