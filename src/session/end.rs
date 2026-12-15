use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};

use serde_json::{json, Value};

use super::ack::Acks;
use super::host::{host_report, host_row, host_scan_for, host_source, scrub_line};
use super::scope::{fleet, gh_open, running_msg, scope, stoppable, Fleet, Scope, Stop};
use super::{print_row, Row, Sev};
use crate::adapter::registry;
use crate::client;
use crate::error::Result;
use crate::issue::{self, time as itime};
use crate::overview;

// ---------- session end ----------

pub struct EndOptions {
    pub project: Option<String>,
    pub json: bool,
    pub dry_run: bool,
    pub force_finish: bool,
    pub idle_secs: u64,
    /// `--host-report` fixture — debug/tests only; labelled in output.
    pub host_report: Option<PathBuf>,
    pub cwd: PathBuf,
    pub state_dir: PathBuf,
}

struct EndCtx<'a> {
    opts: &'a EndOptions,
    fl: &'a Fleet,
    sc: &'a Scope,
    now: i64,
}

struct EndHandoffResult {
    path: PathBuf,
    preview: Option<String>,
    md: String,
}

pub fn run_end(opts: &EndOptions) -> Result<i32> {
    let now = itime::now_epoch();
    let sc = scope(opts.project.as_deref())?;
    // A `--host-report` fixture is loaded (and validated) before any
    // sweep, stop or gc can run — a bad path must not error *after*
    // the mutations it was meant to observe.
    let host_scan = host_report(
        &host_scan_for(opts.state_dir.clone(), opts.cwd.clone()),
        opts.host_report.as_deref(),
    )?;
    let fl = fleet(&opts.state_dir);
    let ctx = EndCtx {
        opts,
        fl: &fl,
        sc: &sc,
        now,
    };
    let mut rows: Vec<Row> = Vec::new();
    let mut done = EndActions::default();
    let mut failures = 0u32;

    rows.push(run_end_finish_sweep(opts, &mut done, &mut failures));
    let (idle_row, stop_candidates) = run_end_idle_agents(&ctx, &mut done, &mut failures);
    rows.push(idle_row);
    rows.push(run_end_agent_gc(&ctx, &mut done, &mut failures));
    rows.push(run_end_host_sweep(opts, &host_scan, now));
    let (handoff_row, handoff) = run_end_handoff(&ctx, &done, &mut failures);
    rows.push(handoff_row);

    let worst = rows.iter().map(|r| r.sev).max().unwrap_or(Sev::Ok);
    let mut exit = match worst {
        Sev::Ok => 0,
        Sev::Warn => 1,
        Sev::Fail => 2,
    };
    if failures > 0 {
        exit = 2;
    }
    emit_end_output(opts, &rows, &stop_candidates, &done, &handoff);
    Ok(exit)
}

fn run_end_finish_sweep(opts: &EndOptions, done: &mut EndActions, failures: &mut u32) -> Row {
    // ---- merged-worktree sweep: the library call, not the CLI —
    // nothing prints ahead of a --json report, --project scopes it,
    // and its own dry run is the plan ----
    let mut sweep = Row::new("finish");
    match issue::Pm::open_default() {
        Err(_) => {
            sweep = sweep.ok("no tracker — nothing to finish");
        }
        Ok(pm) => match issue::finish::sweep(
            &pm,
            opts.project.as_deref(),
            false,
            opts.dry_run,
            "",
            &opts.state_dir,
        ) {
            Ok(out) => {
                let srows = out["rows"].as_array().cloned().unwrap_or_default();
                let (mut refused, mut would) = (0usize, 0usize);
                for r in &srows {
                    let wt = r["worktree"].as_str().unwrap_or("?");
                    let branch = r["branch"].as_str().unwrap_or("?");
                    let label = format!("{wt} ({branch})");
                    let reason = r["reason"]
                        .as_str()
                        .unwrap_or_default()
                        .lines()
                        .next()
                        .unwrap_or_default()
                        .to_string();
                    match r["outcome"].as_str().unwrap_or_default() {
                        "finished" => {
                            done.finished.push(wt.to_string());
                            sweep.items.push(format!("{label} — finished"));
                            if let Some(warning) = r["lifecycle_warning"].as_str() {
                                sweep.items.push(format!("{label} — warning: {warning}"));
                                sweep.sev = Sev::Warn;
                            }
                        }
                        "would-finish" => {
                            would += 1;
                            sweep.items.push(format!("{label} — would finish"));
                        }
                        "skipped" => {
                            sweep.items.push(format!("{label} — skipped({reason})"));
                        }
                        "refused" => {
                            refused += 1;
                            sweep.items.push(format!("{label} — refused({reason})"));
                        }
                        _ => {}
                    }
                }
                sweep.detail = if opts.dry_run {
                    format!(
                        "would run `cadence issue finish --merged` — {} candidate(s)",
                        would + refused
                    )
                } else {
                    // The same candidate set the dry run counts —
                    // finished + refused; `skipped` rows were never
                    // candidates, so they can't join the denominator.
                    format!(
                        "{} finished of {} candidate(s)",
                        done.finished.len(),
                        done.finished.len() + refused
                    )
                };
                if refused > 0 {
                    sweep.sev = Sev::Warn;
                }
            }
            Err(e) => {
                sweep = sweep.fail(format!("issue finish --merged failed: {e}"), "");
                *failures += 1;
            }
        },
    }
    // --force-finish honesty: `issue finish --merged` has no --force
    // (the flag conflicts with --merged outright) — say so rather than
    // reporting a force that never ran.
    if opts.force_finish {
        sweep
            .items
            .push("--force-finish ignored: issue finish --merged has no --force".to_string());
        // The note lifts an otherwise-clean sweep to warn; a Fail
        // stays Fail — downgrading it for display would lie.
        if sweep.sev == Sev::Ok {
            sweep.sev = Sev::Warn;
        }
        done.finish_notes
            .push("--force-finish ignored: issue finish --merged has no --force".to_string());
    }
    sweep
}

fn run_end_idle_agents(
    ctx: &EndCtx<'_>,
    done: &mut EndActions,
    failures: &mut u32,
) -> (Row, Vec<String>) {
    let opts = ctx.opts;
    // ---- idle agents ----
    // --project scopes the stop sweep to that project's agents: the
    // owners of its issues plus any agent whose cwd lives under one of
    // its repo checkouts — everything else is left running.
    let owners: HashSet<&str> = ctx
        .sc
        .views
        .iter()
        .filter_map(|v| v.issue.front.owner.as_deref())
        .collect();
    let in_scope = |a: &Value| -> bool {
        if opts.project.is_none() {
            return true;
        }
        let alias = a["alias"].as_str().unwrap_or_default();
        if owners.contains(alias) {
            return true;
        }
        let cwd = a["cwd"].as_str().unwrap_or_default();
        !cwd.is_empty()
            && ctx.sc.repos.iter().any(|(_, _, p)| {
                // An empty declared repo path starts_with()s every
                // cwd — that would scope the whole fleet.
                !p.as_os_str().is_empty() && Path::new(cwd).starts_with(p)
            })
    };
    let mut idle_row = Row::new("agents");
    let mut stop_candidates: Vec<String> = Vec::new();
    let mut busy = 0u32;
    let mut out_of_scope = 0u32;
    if ctx.fl.reachable {
        for a in &ctx.fl.agents {
            let alias = a["alias"].as_str().unwrap_or_default();
            let provider = a["provider"].as_str().unwrap_or_default();
            let kind = a["endpoint_kind"].as_str().unwrap_or_default();
            if !registry::has_actor(provider, kind) {
                continue;
            }
            if !in_scope(a) {
                if a["state"].as_str() == Some("idle") {
                    out_of_scope += 1;
                }
                continue;
            }
            let show = ctx.fl.shows.get(alias).cloned().unwrap_or_default();
            match stoppable(&opts.state_dir, a, &show, opts.idle_secs, ctx.now) {
                Stop::Yes => stop_candidates.push(alias.to_string()),
                Stop::Busy => busy += 1,
                Stop::No => {}
            }
        }
    }
    if !ctx.fl.reachable {
        idle_row = idle_row.warn("daemon unreachable — nothing stopped", "");
    } else if stop_candidates.is_empty() {
        idle_row = idle_row.ok(format!(
            "nothing idle past {}s ({busy} busy)",
            opts.idle_secs
        ));
    } else {
        idle_row = Row::new("agents").ok(format!(
            "{} agent(s) idle > {}s{}",
            stop_candidates.len(),
            opts.idle_secs,
            if opts.dry_run { " (dry-run)" } else { "" }
        ));
        idle_row.items = stop_candidates.clone();
        if !opts.dry_run {
            for (i, alias) in stop_candidates.iter().enumerate() {
                // The fleet snapshot is stale — the finish sweep ran
                // git/gh per worktree. Re-verify against a live
                // agent_show before stopping: an agent that claimed
                // work meanwhile is skipped, never killed mid-turn.
                let still = client::rpc(&opts.state_dir, "agent_show", json!({"alias": alias}))
                    .map(|show| {
                        matches!(
                            stoppable(
                                &opts.state_dir,
                                &show["agent"],
                                &show,
                                opts.idle_secs,
                                itime::now_epoch(),
                            ),
                            Stop::Yes
                        )
                    })
                    .unwrap_or(false);
                if !still {
                    done.stop_skipped.push(alias.clone());
                    idle_row.items[i] =
                        format!("{alias} — skipped: busy or changed during the run");
                    continue;
                }
                match client::rpc(&opts.state_dir, "agent_stop", json!({"alias": alias})) {
                    Ok(_) => done.stopped.push(alias.clone()),
                    Err(e) => {
                        idle_row.items[i] = format!("{alias} — stop failed: {e}");
                        *failures += 1;
                    }
                }
            }
        }
    }
    if out_of_scope > 0 {
        idle_row.items.push(format!(
            "{out_of_scope} idle agent(s) outside project '{}' left alone",
            opts.project.as_deref().unwrap_or_default()
        ));
    }
    (idle_row, stop_candidates)
}

fn run_end_agent_gc(ctx: &EndCtx<'_>, done: &mut EndActions, failures: &mut u32) -> Row {
    let opts = ctx.opts;
    // ---- agent gc ----
    let mut gc_row = Row::new("gc");
    if !ctx.fl.reachable {
        return gc_row.ok("skipped — daemon unreachable");
    }
    if let Some(p) = opts.project.as_deref() {
        // `agent_gc` has no scope parameter — it sweeps the whole
        // fleet. Under --project that's another project's agents, so
        // skip it and say so rather than overreach.
        return gc_row.ok(format!("gc is fleet-wide — skipped under --project {p}"));
    }
    if opts.dry_run {
        // The daemon's read-only plan applies the caller rule (CAD-149):
        // what this caller may sweep, and what it may not. A daemon
        // without the plan RPC falls back to the listing.
        match client::rpc(
            &opts.state_dir,
            // Session end's 1h cleanup is an explicit override of the
            // manual 7-day floor, like `agent gc --force`; the daemon
            // refuses a below-floor request without it.
            "agent_gc_plan",
            json!({"older_than": 3600, "force": true}),
        ) {
            Ok(plan) => {
                let cands = plan_aliases(&plan["candidates"]);
                let refused = plan_aliases(&plan["not_permitted"]);
                gc_row = gc_not_permitted(
                    gc_row,
                    format!("would sweep {} dead agent(s)", cands.len()),
                    &refused,
                );
                gc_row.items.splice(0..0, cands);
            }
            Err(_) => {
                let cands: Vec<String> = ctx
                    .fl
                    .agents
                    .iter()
                    .filter(|a| {
                        a["endpoint"].is_null()
                            && matches!(a["state"].as_str(), Some("attention" | "stopped"))
                            && ctx.now - a["updated"].as_f64().unwrap_or(ctx.now as f64) as i64
                                > 3600
                    })
                    .filter_map(|a| a["alias"].as_str().map(str::to_string))
                    .collect();
                gc_row = gc_row.ok(format!("would sweep {} dead agent(s)", cands.len()));
                gc_row.items = cands;
            }
        }
    } else {
        match client::rpc(
            &opts.state_dir,
            "agent_gc",
            json!({"older_than": 3600, "force": true}),
        ) {
            Ok(v) => {
                done.gc_removed = str_list(&v["removed"]);
                gc_row = gc_not_permitted(
                    gc_row,
                    format!("removed {}", done.gc_removed.len()),
                    &str_list(&v["not_permitted"]),
                );
            }
            Err(e) => {
                gc_row = gc_row.fail(format!("agent gc failed: {e}"), "");
                *failures += 1;
            }
        }
    }
    gc_row
}

fn run_end_host_sweep(opts: &EndOptions, host_scan: &Value, now: i64) -> Row {
    // ---- host sweep: the CAD-72 watchdog again — orphans are
    // reported, never killed; disk state rides along. A report, not
    // a gate: a full disk is `warn` here — `session start` is where a
    // full host is correctly `fail` — so only this verb's own failures
    // (a sweep RPC error, an unwritable handoff) set exit 2. ----
    let acks = Acks::load(&opts.state_dir);
    let mut sweep_row = host_row("sweep", host_scan, opts.host_report.as_deref(), &acks, now);
    if sweep_row.sev == Sev::Fail {
        sweep_row.sev = Sev::Warn;
    }
    if sweep_row.detail == "host clean" {
        sweep_row.detail = "clean".to_string();
    }
    sweep_row
}

fn run_end_handoff(
    ctx: &EndCtx<'_>,
    done: &EndActions,
    failures: &mut u32,
) -> (Row, EndHandoffResult) {
    let opts = ctx.opts;
    // ---- handoff: --dry-run writes nothing — the row names the file
    // it would write and the markdown goes to stdout / the json
    // payload. Real runs use a timestamped name and never overwrite.
    let (_, gh_repos) = gh_open(&opts.state_dir, ctx.sc, opts.dry_run);
    let md = handoff_md(opts, ctx.fl, ctx.sc, &gh_repos, done, ctx.now);
    let mut handoff_path = PathBuf::new();
    let mut handoff_preview = None;
    let mut row = None;
    if opts.dry_run {
        let would = opts
            .state_dir
            .join("sessions")
            .join(handoff_name(ctx.now, 0));
        row = Some(Row::new("handoff").ok(format!("would write {}", would.display())));
        handoff_preview = Some(md.clone());
    } else {
        let dir = opts.state_dir.join("sessions");
        let path = (0..100u32)
            .map(|n| dir.join(handoff_name(ctx.now, n)))
            .find(|p| !p.exists());
        match path {
            None => {
                row = Some(Row::new("handoff").fail("no free handoff filename", ""));
                *failures += 1;
            }
            Some(p) => match std::fs::create_dir_all(&dir).and_then(|_| std::fs::write(&p, &md)) {
                Ok(_) => handoff_path = p,
                Err(e) => {
                    row = Some(Row::new("handoff").fail(format!("{e}"), ""));
                    *failures += 1;
                }
            },
        }
    }
    let row = row.unwrap_or_else(|| Row::new("handoff").ok(handoff_path.display().to_string()));
    (
        row,
        EndHandoffResult {
            path: handoff_path,
            preview: handoff_preview,
            md,
        },
    )
}

fn emit_end_output(
    opts: &EndOptions,
    rows: &[Row],
    stop_candidates: &[String],
    done: &EndActions,
    handoff: &EndHandoffResult,
) {
    if opts.json {
        println!(
            "{}",
            crate::output::json_text(&json!({
                "kind": "session-end",
                "dry_run": opts.dry_run,
                "host_source": host_source(opts.host_report.as_deref()),
                "steps": rows.iter().map(|r| r.json()).collect::<Vec<_>>(),
                "stop_candidates": stop_candidates,
                "stopped": done.stopped,
                "stop_skipped": done.stop_skipped,
                "gc_removed": done.gc_removed,
                "handoff": handoff.path,
                "handoff_md": if opts.dry_run { Some(&handoff.md) } else { None },
            }))
            .unwrap_or_default()
        );
    } else {
        println!(
            "session end{}",
            if opts.dry_run { " — dry run" } else { "" }
        );
        for r in rows {
            print_row(r);
        }
        if let Some(preview) = &handoff.preview {
            println!("\n{preview}");
        }
    }
}

/// What `session end` applied — reported on screen and in the handoff.
#[derive(Default)]
struct EndActions {
    stopped: Vec<String>,
    /// Candidates that went busy between the fleet snapshot and their
    /// pre-stop re-check — skipped, never killed mid-turn.
    stop_skipped: Vec<String>,
    gc_removed: Vec<String>,
    finished: Vec<String>,
    /// Honest finish notes (e.g. `--force-finish` ignored).
    finish_notes: Vec<String>,
}

/// Daemon uptime in whole minutes from `daemon_info`. `started_at` is
/// fractional epoch seconds, so it is read as f64; a missing or future
/// value is unknown rather than measured from the epoch.
pub(super) fn uptime_mins(info: &Value, now: i64) -> Option<i64> {
    let started = info["started_at"].as_f64().filter(|s| *s > 0.0)? as i64;
    (now >= started).then(|| (now - started) / 60)
}

/// The handoff filename — timestamped so two runs the same day never
/// overwrite each other; `n` disambiguates same-second runs.
fn handoff_name(now: i64, n: u32) -> String {
    let (y, mo, d, h, mi, s) = itime::utc_parts(now);
    if n == 0 {
        format!("{y:04}{mo:02}{d:02}T{h:02}{mi:02}{s:02}Z-end.md")
    } else {
        format!("{y:04}{mo:02}{d:02}T{h:02}{mi:02}{s:02}Z-{n}-end.md")
    }
}

/// The end-of-day note: open PRs with head + verdict, live turns,
/// queued work, issues in review, and what the next session does first.
/// Pure — the caller decides whether (and where) it lands on disk.
fn handoff_md(
    opts: &EndOptions,
    fl: &Fleet,
    sc: &Scope,
    gh_repos: &HashMap<String, Value>,
    done: &EndActions,
    now: i64,
) -> String {
    let (y, mo, d, h, mi, s) = itime::utc_parts(now);
    let mut md = format!("# session end — {y:04}-{mo:02}-{d:02}T{h:02}:{mi:02}:{s:02}Z\n\n");

    md.push_str("## open PRs\n");
    let mut any_pr = false;
    for (slug, data) in gh_repos {
        for pr in data["prs"].as_array().cloned().unwrap_or_default() {
            any_pr = true;
            let rollup = pr["statusCheckRollup"]
                .as_array()
                .cloned()
                .unwrap_or_default();
            let verdict = overview::verdict_state_pub(&rollup).unwrap_or_else(|| "none".into());
            let checks = if overview::checks_green_pub(&rollup) {
                "green"
            } else {
                "not-green"
            };
            md.push_str(&format!(
                "- {slug}#{} {} — head {}, verdict {}, checks {}\n",
                pr["number"].as_i64().unwrap_or(0),
                scrub_line(pr["title"].as_str().unwrap_or("")),
                pr["headRefOid"]
                    .as_str()
                    .unwrap_or("?")
                    .chars()
                    .take(10)
                    .collect::<String>(),
                verdict,
                checks,
            ));
        }
    }
    if !any_pr {
        md.push_str("- none\n");
    }

    md.push_str("\n## running turns\n");
    let mut any_run = false;
    let mut queued_lines = String::new();
    for a in &fl.agents {
        let alias = a["alias"].as_str().unwrap_or_default();
        if done.stopped.iter().any(|s| s == alias) {
            continue;
        }
        // Post-sweep truth, not the pre-sweep snapshot: an agent that
        // claimed work during the run (the `stop_skipped` list) shows
        // here as running, and one we just stopped is absent.
        let show = if opts.dry_run {
            fl.shows.get(alias).cloned().unwrap_or_default()
        } else {
            client::rpc(&opts.state_dir, "agent_show", json!({"alias": alias}))
                .unwrap_or_else(|_| fl.shows.get(alias).cloned().unwrap_or_default())
        };
        if let Some((id, head, age)) = running_msg(&show, now) {
            any_run = true;
            md.push_str(&format!("- {alias}: {id} ({age}s) {}\n", scrub_line(&head)));
        }
        let queued = show["queued"].as_i64().unwrap_or(0);
        if queued > 0 {
            queued_lines.push_str(&format!("- {alias}: {queued} queued\n"));
        }
    }
    if !any_run {
        md.push_str("- none\n");
    }
    md.push_str("\n## queued kickoffs\n");
    md.push_str(if queued_lines.is_empty() {
        "- none\n"
    } else {
        &queued_lines
    });

    md.push_str("\n## issues in review\n");
    let review: Vec<&str> = sc
        .views
        .iter()
        .filter(|v| v.status == "review")
        .map(|v| v.issue.front.id.as_str())
        .collect();
    if review.is_empty() {
        md.push_str("- none\n");
    } else {
        for id in review {
            md.push_str(&format!("- {id}\n"));
        }
    }

    md.push_str("\n## done this run\n");
    md.push_str(&format!(
        "- stopped: {}\n",
        if done.stopped.is_empty() {
            "none".into()
        } else {
            done.stopped.join(", ")
        }
    ));
    if !done.stop_skipped.is_empty() {
        md.push_str(&format!(
            "- skipped (went busy during the run): {}\n",
            done.stop_skipped.join(", ")
        ));
    }
    md.push_str(&format!(
        "- gc removed: {}\n",
        if done.gc_removed.is_empty() {
            "none".into()
        } else {
            done.gc_removed.join(", ")
        }
    ));
    md.push_str(&format!(
        "- worktrees finished: {}\n",
        if done.finished.is_empty() {
            "none".into()
        } else {
            done.finished.join(", ")
        }
    ));
    for n in &done.finish_notes {
        md.push_str(&format!("- {n}\n"));
    }
    if opts.dry_run {
        md.push_str("- dry run — nothing above was applied\n");
    }

    md.push_str("\n## next session first\n");
    let pm_dir = issue::default_dir().unwrap_or_default();
    // Dry-run: the cache-only overview — a dry run writes nothing,
    // cache included.
    let view = if opts.dry_run {
        overview::overview_cached(&opts.state_dir, &pm_dir)
    } else {
        overview::overview(&opts.state_dir, &pm_dir)
    };
    let needs = view["needs_me"].as_array().cloned().unwrap_or_default();
    if needs.is_empty() {
        md.push_str("- nothing queued on a human\n");
    } else {
        for n in needs.iter().take(5) {
            md.push_str(&format!(
                "- {} — {}\n",
                scrub_line(n["title"].as_str().unwrap_or("")),
                scrub_line(n["command"].as_str().unwrap_or(""))
            ));
        }
    }
    let live = fl
        .agents
        .iter()
        .filter(|a| !a["dead"].as_bool().unwrap_or(false))
        .count();
    md.push_str(&format!(
        "\n## fleet\n- daemon {}: {} agent(s) live\n",
        if fl.reachable {
            "reachable"
        } else {
            "unreachable"
        },
        live
    ));
    if fl.reachable && live == 0 {
        md.push_str("- no live agents — `cadence daemon stop` is safe\n");
    } else if fl.reachable {
        md.push_str("- agents live — daemon left running\n");
    }
    md
}

/// A JSON array of plan rows (objects with `alias`, or bare strings from
/// an older daemon) as aliases.
fn plan_aliases(v: &Value) -> Vec<String> {
    v.as_array()
        .map(|a| {
            a.iter()
                .filter_map(|x| {
                    x.get("alias")
                        .and_then(Value::as_str)
                        .or_else(|| x.as_str())
                        .map(str::to_string)
                })
                .collect()
        })
        .unwrap_or_default()
}

/// A JSON array of strings as a `Vec` (anything else is empty).
pub(super) fn str_list(v: &Value) -> Vec<String> {
    v.as_array()
        .map(|a| {
            a.iter()
                .filter_map(|x| x.as_str().map(str::to_string))
                .collect()
        })
        .unwrap_or_default()
}

/// The gc row, naming the dead agents the caller rule kept this caller
/// from sweeping (CAD-149): a warning with the remedy, never silence.
pub(super) fn gc_not_permitted(row: Row, detail: String, refused: &[String]) -> Row {
    if refused.is_empty() {
        return row.ok(detail);
    }
    let mut row = row.warn(
        format!(
            "{detail}; {} dead agent(s) not permitted for this caller",
            refused.len()
        ),
        "only the operator or an agent's own PM may remove it — run \
         `cadence session end` from the operator shell",
    );
    row.items = refused
        .iter()
        .map(|a| format!("{a} (not permitted for this caller)"))
        .collect();
    row
}

/// The finding key, which prints unquoted at the head of the row. The directory name
/// comes from `read_dir`, so an agent able to create one must not be able to put a
/// command in an operator's output. An ordinary path keeps its key, so acks survive.
pub(super) fn orphan_worktree_key(root: &Path, rel: &str) -> String {
    crate::printed_command::sanitized(&format!("worktree:{}/{rel}", root.display()))
}

/// The finding's text. It prints through `scrub_line`, which can rewrite across a
/// quoted span and leave part of a name unquoted, so a name the scrubber would change
/// gets no command.
pub(super) fn orphan_worktree_text(root: &Path, rel: &str) -> String {
    let path = root.join(rel);
    let text = format!(
        "orphan worktree {} — no open PR or issue; inspect, then {}",
        crate::printed_command::shown(&path),
        orphan_worktree_remedy(root, rel)
    );
    if scrub_line(&text) == text {
        text
    } else {
        format!(
            "orphan worktree {} — no open PR or issue; inspect, then remove it by hand (its name \
             cannot be printed as a safe command)",
            crate::printed_command::sanitized(&path.to_string_lossy())
        )
    }
}

/// The command that removes an orphan worktree. Its directory name comes from
/// `read_dir`, so it is as untrusted as the checkout's path.
pub(super) fn orphan_worktree_remedy(root: &Path, rel: &str) -> String {
    use crate::printed_command::{command, Part};
    command(&[
        Part::Fixed("git -C "),
        Part::Path(root),
        Part::Fixed(" worktree remove "),
        Part::Value(rel),
    ])
}
