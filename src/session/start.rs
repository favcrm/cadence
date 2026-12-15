use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};

use serde_json::{json, Value};

use super::ack::Acks;
use super::end::{orphan_worktree_key, orphan_worktree_text, uptime_mins};
use super::host::{host_report, host_row, host_scan_for, host_source, scrub_line};
use super::scope::{
    checkout_project, fleet, gh_open, issue_stem, scope, worktree_dirs, Fleet, Scope,
};
use super::{print_row, Finding, Row, Sev};
use crate::client;
use crate::error::{Error, Result};
use crate::issue::{self, project, time as itime};
use crate::overview;
use crate::ui;
use crate::worktree::layout;

// ---------- scope ----------

/// Which project `session start` judges. Findings outside it collapse
/// into one summary row that never fails the gate.
pub(super) enum Focus {
    /// Fleet-wide — `--all`, or (with the note) no project matched the
    /// cwd.
    All(Option<String>),
    /// `--project`, or the one project whose repo holds the cwd.
    Project(String),
    /// A cwd claimed by several projects (one checkout, two projects):
    /// every claimant is judged, so a real failure in either one still
    /// fails the gate instead of collapsing into the "others" summary
    /// (CAD-2001). Never folded into `All`: `All` would judge the whole
    /// fleet, which is not what this checkout names.
    Ambiguous(Vec<String>),
}

impl Focus {
    pub(super) fn covers(&self, project: Option<&str>) -> bool {
        match (self, project) {
            // Unattributed findings stay in scope — fail closed.
            (Focus::All(_), _) | (_, None) => true,
            (Focus::Project(want), Some(p)) => want == p,
            (Focus::Ambiguous(keys), Some(p)) => keys.iter().any(|key| key == p),
        }
    }

    pub(super) fn json(&self) -> Value {
        match self {
            Focus::All(note) => json!({"project": null, "all": true, "note": note}),
            Focus::Project(p) => json!({"project": p, "all": false}),
            Focus::Ambiguous(keys) => json!({
                "project": null,
                "all": false,
                "ambiguous": keys,
                "note": format!(
                    "the cwd is claimed by {} projects ({}) — judging all of them",
                    keys.len(),
                    keys.join(", ")
                ),
            }),
        }
    }
}

/// The focus a cwd names: its one claimant, every claimant when several
/// projects register the same checkout, or `None` when nothing claims it.
/// `issue`'s own match (remote first, then checkout path) without
/// `CADENCE_PROJECT`: an ambient env var must never narrow what the gate
/// judges.
fn cwd_focus(projects: &[project::Project], cwd: &Path) -> Option<Focus> {
    focus_from_claimants(project::claimants_for(projects, cwd))
}

/// Claimant keys as a focus. Sorted and deduped: two `repos` rows naming
/// one checkout are one repository, but two projects naming it are a tie
/// that names both — never the first or the last one.
pub(super) fn focus_from_claimants(mut keys: Vec<String>) -> Option<Focus> {
    keys.sort();
    keys.dedup();
    match keys.len() {
        0 => None,
        1 => Some(Focus::Project(keys.remove(0))),
        _ => Some(Focus::Ambiguous(keys)),
    }
}

/// Alias → project for every agent something attributes: its cwd under
/// a declared repo checkout (deepest match), else the one project whose
/// open issues it owns. Anything else stays unattributed.
///
/// Two projects can register one checkout (CAD-2001). When the deepest
/// match is a tie between different projects, the cwd names no single
/// project: the agent stays unattributed rather than taking the last
/// equal-depth claimant, because a wrong key moves its findings out of
/// focus and downgrades a real failure to a warning.
pub(super) fn agent_projects(agents: &[Value], sc: &Scope) -> HashMap<String, String> {
    let mut out = HashMap::new();
    for a in agents {
        let alias = a["alias"].as_str().unwrap_or_default();
        let cwd = Path::new(a["cwd"].as_str().unwrap_or_default());
        // Deepest declared checkout holding the cwd, one entry per
        // project (several rows may name the same checkout).
        let mut hits: Vec<(&str, usize)> = Vec::new();
        for (k, _, p) in &sc.repos {
            // An empty declared path starts_with()s every cwd.
            if p.as_os_str().is_empty() || cwd.as_os_str().is_empty() || !cwd.starts_with(p) {
                continue;
            }
            let depth = p.components().count();
            match hits.iter_mut().find(|entry| entry.0 == k.as_str()) {
                Some(entry) => entry.1 = entry.1.max(depth),
                None => hits.push((k.as_str(), depth)),
            }
        }
        let key = if hits.is_empty() {
            // The cwd names no checkout: the one project whose open
            // issues this agent owns, never a guess between two.
            let owned: HashSet<&str> = sc
                .views
                .iter()
                .filter(|v| {
                    v.issue.front.owner.as_deref() == Some(alias)
                        && !matches!(v.status.as_str(), "done" | "dropped")
                })
                .map(|v| v.issue.project.as_str())
                .collect();
            (owned.len() == 1).then(|| owned.into_iter().next().unwrap_or_default().to_string())
        } else {
            let deepest = hits.iter().map(|(_, depth)| *depth).max().unwrap_or(0);
            let mut at_depth = hits
                .iter()
                .filter(|(_, depth)| *depth == deepest)
                .map(|(key, _)| *key);
            let first = at_depth.next();
            // A tie names no project; the owned-issue rule is not a
            // tie-breaker either — it may name a third project.
            first
                .filter(|_| at_depth.next().is_none())
                .map(str::to_string)
        };
        if let Some(k) = key {
            out.insert(alias.to_string(), k);
        }
    }
    out
}

/// `CAD-12` — an uppercase prefix, a dash, digits.
fn is_issue_id(w: &str) -> bool {
    w.split_once('-').is_some_and(|(p, n)| {
        !p.is_empty()
            && p.starts_with(|c: char| c.is_ascii_uppercase())
            && p.chars()
                .all(|c| c.is_ascii_uppercase() || c.is_ascii_digit())
            && !n.is_empty()
            && n.chars().all(|c| c.is_ascii_digit())
    })
}

/// A stable ack key, plus the agent alias when the row names one, for
/// an overview needs-me row. The rows carry `kind`/`title`/`command`
/// but no id, so the identity is read back from the shapes `overview`
/// writes: `agent <alias> …`, `… for <alias>`, `PR #<n> …` beside
/// `--repo <slug>`, `<ISSUE-ID> …`. A shape it can't read keys on the
/// kind alone — coarse, never wrong about which row it names.
pub(super) fn need_key(n: &Value) -> (String, Option<String>) {
    let kind = n["kind"].as_str().unwrap_or("needs");
    let title = n["title"].as_str().unwrap_or_default();
    let words: Vec<&str> = title.split_whitespace().collect();
    match kind {
        "inbox_unread" | "approval" => {
            if let Some((_, alias)) = title.rsplit_once(" for ") {
                let alias = alias.trim();
                let k = if kind == "inbox_unread" {
                    "inbox"
                } else {
                    kind
                };
                return (format!("{k}:{alias}"), Some(alias.to_string()));
            }
        }
        "merge" | "pr_no_verdict" => {
            let num = title
                .strip_prefix("PR #")
                .and_then(|r| r.split_whitespace().next());
            let cmd: Vec<&str> = n["command"]
                .as_str()
                .unwrap_or_default()
                .split_whitespace()
                .collect();
            let slug = cmd
                .iter()
                .position(|w| *w == "--repo")
                .and_then(|i| cmd.get(i + 1));
            if let (Some(num), Some(slug)) = (num, slug) {
                return (format!("{kind}:{slug}#{num}"), None);
            }
        }
        // Titles end in the slug: `main CI failed at <sha> — <slug>`.
        "ci_red" | "ci_unverified" => {
            if let Some(slug) = words.last() {
                return (format!("{kind}:{slug}"), None);
            }
        }
        _ => {}
    }
    if words.first() == Some(&"agent") {
        if let Some(alias) = words.get(1) {
            return (format!("{kind}:{alias}"), Some(alias.to_string()));
        }
    }
    if let Some(id) = words.first().filter(|w| is_issue_id(w)) {
        return (format!("{kind}:{id}"), None);
    }
    (kind.to_string(), None)
}

/// Findings outside the focus, as one summary row: count and worst
/// severity per project. Capped at `warn` — another project's backlog
/// is worth a line, never a no-go.
pub(super) fn others_row(out: &[Finding], focus: &Focus) -> Option<Row> {
    if out.is_empty() {
        return None;
    }
    let mut per: Vec<(String, usize, Sev)> = Vec::new();
    for f in out {
        let p = f.project.clone().unwrap_or_default();
        match per.iter_mut().find(|(k, _, _)| *k == p) {
            Some(e) => {
                e.1 += 1;
                e.2 = e.2.max(f.sev);
            }
            None => per.push((p, 1, f.sev)),
        }
    }
    per.sort();
    let worst = per.iter().map(|e| e.2).max().unwrap_or(Sev::Ok);
    let here = match focus {
        Focus::Project(p) => p.clone(),
        Focus::Ambiguous(keys) => keys.join(" + "),
        Focus::All(_) => String::new(),
    };
    let mut row = Row::new("others");
    row.sev = worst.min(Sev::Warn);
    row.detail = format!(
        "{} item(s) outside {here}: {}",
        out.len(),
        per.iter()
            .map(|(k, n, s)| format!("{k} {n} (worst {})", s.name()))
            .collect::<Vec<_>>()
            .join(", ")
    );
    row.remedy = Some("cadence session start --all".to_string());
    Some(row)
}

/// A check row from its keyed findings — acks applied, the ones in
/// focus kept, the rest handed back for the summary row.
pub(super) fn findings_row(
    name: &'static str,
    mut findings: Vec<Finding>,
    focus: &Focus,
    acks: &Acks,
    now: i64,
    clean: &str,
    elsewhere: &mut Vec<Finding>,
) -> Row {
    for f in &mut findings {
        acks.apply(f, now);
    }
    let (mine, theirs): (Vec<Finding>, Vec<Finding>) = findings
        .into_iter()
        .partition(|f| focus.covers(f.project.as_deref()));
    elsewhere.extend(theirs);
    let mut row = Row::new(name);
    if mine.is_empty() {
        return row.ok(clean);
    }
    row.sev = mine.iter().map(|f| f.sev).max().unwrap_or(Sev::Ok);
    row.detail = format!("{} item(s)", mine.len());
    row.findings = mine;
    row
}

// ---------- session start ----------

pub struct StartOptions {
    pub project: Option<String>,
    /// `--all`: judge every project, today's fleet-wide gate.
    pub all: bool,
    pub json: bool,
    pub fix: bool,
    /// `--host-report` fixture — debug/tests only; labelled in output.
    pub host_report: Option<PathBuf>,
    pub cwd: PathBuf,
    pub state_dir: PathBuf,
}

fn resolve_start_focus(opts: &StartOptions, sc: &Scope) -> Result<Focus> {
    if opts.all {
        return Ok(Focus::All(None));
    }
    if let Some(p) = &opts.project {
        if !sc.projects.iter().any(|x| &x.key == p) {
            return Err(Error::rejected(format!(
                "unknown project '{p}' — `cadence issue project ls` lists the keys"
            )));
        }
        return Ok(Focus::Project(p.clone()));
    }
    Ok(match cwd_focus(&sc.projects, &opts.cwd) {
        Some(focus) => focus,
        None => Focus::All(Some(format!(
            "{} is not inside a known project repo — judging every project, as --all",
            opts.cwd.display()
        ))),
    })
}

fn check_binary_drift_row(opts: &StartOptions, sc: &Scope) -> Row {
    let mut bin = Row::new("binary");
    let repo_for_binary = match &opts.project {
        Some(p) => sc
            .repos
            .iter()
            .find(|(k, _, _)| k == p)
            .map(|(_, _, r)| r.clone()),
        None => overview::build_repo_match_pub(&sc.projects).map(|(_, r)| r),
    };
    let Some(repo) = repo_for_binary else {
        return bin.ok("no repo matches this build — drift unknown");
    };
    let d = overview::drift_of(&repo, overview::BUILD_COMMIT);
    if d["known"].as_bool() == Some(true) {
        let n = d["count"].as_i64().unwrap_or(0);
        bin = if n > 0 {
            bin.warn(
                format!(
                    "binary is {n} commit(s) behind {}",
                    d["ref"].as_str().unwrap_or("main")
                ),
                overview::CMD_UPGRADE_LATEST_MAIN,
            )
        } else {
            bin.ok(format!(
                "at {}",
                &overview::BUILD_COMMIT[..10.min(overview::BUILD_COMMIT.len())]
            ))
        };
    } else {
        bin = bin.ok(d["reason"].as_str().unwrap_or("cannot tell").to_string());
    }
    bin
}

fn check_daemon_row(opts: &StartOptions, fixes: &mut Vec<String>) -> (Fleet, Row) {
    let mut fl = fleet(&opts.state_dir);
    if !fl.reachable && opts.fix {
        match client::daemon_start(&opts.state_dir) {
            Ok(v) => {
                fixes.push(format!(
                    "daemon start → {}",
                    v["state"].as_str().unwrap_or("?")
                ));
                fl = fleet(&opts.state_dir);
            }
            Err(e) => fixes.push(format!("daemon start failed: {e}")),
        }
    }
    let mut drow = Row::new("daemon");
    if !fl.reachable {
        drow = drow.fail("unreachable", "cadence daemon start");
    } else {
        match &fl.info {
            Some(info) => {
                let dc = info["build_commit"].as_str().unwrap_or("unknown");
                if dc != "unknown" && dc != overview::BUILD_COMMIT {
                    drow = drow.warn(
                        format!("daemon build {dc} != binary {}", overview::BUILD_COMMIT),
                        "daemon behind — run `cadence daemon restart`",
                    );
                } else {
                    let up = match uptime_mins(info, itime::now_epoch()) {
                        Some(m) => format!("up {m}m"),
                        None => "uptime unknown".to_string(),
                    };
                    drow = drow.ok(format!("{up}, {} agents", fl.agents.len()));
                }
            }
            None => {
                drow = drow.warn(
                    "daemon predates daemon_info — build unreadable",
                    "cadence daemon restart",
                );
            }
        }
    }
    if let Some(f) = fixes.last().filter(|f| f.starts_with("daemon")) {
        drow.fixed = Some(f.clone());
    }
    (fl, drow)
}

fn check_board_row(opts: &StartOptions, fixes: &mut Vec<String>) -> Row {
    let mut board = Row::new("board");
    let ui_opts = ui::persisted_opts(&opts.state_dir);
    let port = ui_opts.port.unwrap_or(3010);
    if ui::detached_pid(&opts.state_dir).is_none() && opts.fix {
        match ui::start_quiet(&opts.state_dir, &ui::UiFlags::default(), false) {
            Ok(_) => {
                fixes.push("ui start".to_string());
                board.fixed = Some("ui start".to_string());
            }
            Err(e) => fixes.push(format!("ui start failed: {e}")),
        }
    }
    match ui::detached_pid(&opts.state_dir) {
        None => {
            if board.fixed.is_some() {
                board.warn("ui start ran but no pid yet", "cadence ui status")
            } else {
                board.warn("board down", "cadence ui start")
            }
        }
        Some(pid) => {
            let mut detail = format!("pid {pid}, :{port}");
            let mut ts_fix_result = None;
            let unhealthy = ui::health(&opts.state_dir).is_none();
            if unhealthy {
                detail.push_str(", health probe failed");
            }
            // `ts_live` is the post-fix truth: a persisted mapping that
            // is not serving lifts the row to warn even after `--fix`
            // ran something else (`board.fixed` set by `ui start` must
            // not mask a dead mapping or an errored ts_start).
            let mut ts_live = true;
            if let Some(ts) = &ui_opts.tailscale {
                let mut live = ui::serve_has_target(&ts.target).unwrap_or(false);
                if !live && opts.fix {
                    match ui::ts_start_quiet(&opts.state_dir, ts.https_port, ui_opts.read_only) {
                        Ok(_) => {
                            live = ui::serve_has_target(&ts.target).unwrap_or(false);
                            if live {
                                ts_fix_result =
                                    Some((true, format!("ui tailscale start → {}", ts.url())));
                            } else {
                                ts_fix_result = Some((
                                    false,
                                    "ui tailscale start ran but the mapping is still not live"
                                        .to_string(),
                                ));
                            }
                        }
                        Err(e) => {
                            ts_fix_result = Some((false, format!("ui tailscale start failed: {e}")))
                        }
                    }
                }
                ts_live = live;
                if live {
                    detail.push_str(&format!(", shared {}", ts.url()));
                } else {
                    detail.push_str(", tailscale mapping not live");
                }
            }
            board = if unhealthy {
                board.warn(detail, "cadence ui status")
            } else if !ts_live {
                board.warn(detail, "cadence ui tailscale start")
            } else {
                board.ok(detail)
            };
            if let Some((succeeded, result)) = ts_fix_result {
                if succeeded {
                    board.fixed = Some(result);
                } else {
                    board.items.push(result);
                }
            }
            board
        }
    }
}

fn collect_overview_needs(
    opts: &StartOptions,
    owner_of: &HashMap<String, String>,
) -> (Vec<Finding>, Vec<Finding>) {
    let agent_proj = |alias: &str| owner_of.get(alias).cloned();
    let mut recon: Vec<Finding> = Vec::new();
    let mut inbox: Vec<Finding> = Vec::new();
    // Overview computes the shared needs-me rows once (gh cache
    // included); inbox rows split out into their own check.
    let pm_dir = issue::default_dir().unwrap_or_default();
    let view = overview::overview(&opts.state_dir, &pm_dir);
    let needs = view["needs_me"].as_array().cloned().unwrap_or_default();
    // Hard failures: a fenced agent and an unknown message both
    // mean a turn's outcome is unaccounted for — the gate refuses
    // go until a human reconciles (or acknowledges) them.
    // Everything else warns.
    for n in &needs {
        let kind = n["kind"].as_str().unwrap_or_default();
        let line = format!(
            "{} — {}",
            n["title"].as_str().unwrap_or_default(),
            n["command"].as_str().unwrap_or_default()
        );
        let (key, alias) = need_key(n);
        let project = n["project"]
            .as_str()
            .filter(|p| !p.is_empty())
            .map(str::to_string)
            .or_else(|| alias.as_deref().and_then(agent_proj));
        let sev = if kind == "fenced" {
            Sev::Fail
        } else {
            Sev::Warn
        };
        let f = Finding::new(key, project, sev, line);
        if kind == "inbox_unread" {
            inbox.push(f);
        } else {
            recon.push(f);
        }
    }
    (recon, inbox)
}

fn collect_unknown_message_findings(
    fl: &Fleet,
    owner_of: &HashMap<String, String>,
    recon: &mut Vec<Finding>,
) {
    let agent_proj = |alias: &str| owner_of.get(alias).cloned();
    // Unknown messages — a fence the overview rows don't name.
    for a in &fl.agents {
        let alias = a["alias"].as_str().unwrap_or_default();
        let show = fl.shows.get(alias).cloned().unwrap_or_default();
        let mut named = false;
        for m in show["messages"].as_array().cloned().unwrap_or_default() {
            if m["state"].as_str() == Some("unknown") {
                named = true;
                let id = m["id"].as_str().unwrap_or("?");
                let head = m["body"]
                    .as_str()
                    .unwrap_or_default()
                    .lines()
                    .next()
                    .unwrap_or_default()
                    .chars()
                    .take(50)
                    .collect::<String>();
                recon.push(Finding::new(
                    format!("reconcile:{id}"),
                    agent_proj(alias),
                    Sev::Fail,
                    format!(
                        "agent {alias}: unknown message {id} ({head}) — cadence message reconcile {id} --status interrupted"
                    ),
                ));
            }
        }
        if !named && show["unknown"].as_i64().unwrap_or(0) > 0 {
            recon.push(Finding::new(
                format!("unknown:{alias}"),
                agent_proj(alias),
                Sev::Fail,
                format!("agent {alias}: unknown message(s) — cadence agent show {alias}"),
            ));
        }
    }
}

fn collect_stalled_doing_findings(sc: &Scope, fl: &Fleet, recon: &mut Vec<Finding>) {
    // `doing` issues with no live owner.
    for v in &sc.views {
        if v.status != "doing" {
            continue;
        }
        let id = &v.issue.front.id;
        let text = match v.issue.front.owner.as_deref() {
            None => Some(format!(
                "{id} doing with no owner — cadence issue set {id} owner=<alias>"
            )),
            Some(owner) => {
                let live = fl.agents.iter().any(|a| {
                    a["alias"].as_str() == Some(owner)
                        && !a["dead"].as_bool().unwrap_or(false)
                        && !matches!(
                            a["state"].as_str().unwrap_or_default(),
                            "stopped" | "stopping" | "offline"
                        )
                });
                (!live).then(|| {
                    format!("{id} doing but owner {owner} is not live — resume or reassign")
                })
            }
        };
        if let Some(text) = text {
            recon.push(Finding::new(
                format!("doing:{id}"),
                Some(v.issue.project.clone()),
                Sev::Warn,
                text,
            ));
        }
    }
}

fn collect_worktree_reconcile_findings(opts: &StartOptions, sc: &Scope, recon: &mut Vec<Finding>) {
    // Open PR on a cadence/<wt> branch whose local worktree is gone
    // (only checked where the PR's repo has a declared checkout —
    // the worktree may legitimately live on another host).
    let (pr_branches, gh_repos) = gh_open(&opts.state_dir, sc, false);
    for (slug, data) in &gh_repos {
        let Some((key, _, root)) = sc
            .repos
            .iter()
            .find(|(_, s, _)| s.as_deref() == Some(slug.as_str()))
        else {
            continue;
        };
        for pr in data["prs"].as_array().cloned().unwrap_or_default() {
            let Some(head) = pr["headRefName"].as_str() else {
                continue;
            };
            let Some(name) = layout::name_of_branch(head) else {
                continue;
            };
            if !layout::worktree_dir(root, name).exists() {
                let n = pr["number"].as_i64().unwrap_or(0);
                recon.push(Finding::new(
                    format!("pr:{slug}#{n}"),
                    Some(key.clone()),
                    Sev::Warn,
                    format!(
                        "PR #{n} branch {head} — no {} locally",
                        layout::rel_dir(name)
                    ),
                ));
            }
        }
    }
    // `.cadence/wt/*` with neither an open PR nor an open issue.
    for (root, name) in worktree_dirs(&sc.repos) {
        let branch = layout::branch(&name);
        let has_pr = pr_branches.contains(&branch);
        let open_issue = issue_stem(&name)
            .and_then(|id| sc.issue_status.get(&id))
            .is_some_and(|s| !matches!(s.as_str(), "done" | "dropped"));
        if !has_pr && !open_issue {
            let project = checkout_project(&sc.repos, &root);
            let rel = layout::rel_dir(&name);
            recon.push(Finding::new(
                orphan_worktree_key(&root, &rel),
                project,
                Sev::Warn,
                orphan_worktree_text(&root, &rel),
            ));
        }
    }
}

pub fn run_start(opts: &StartOptions) -> Result<i32> {
    let mut rows: Vec<Row> = Vec::new();
    let mut fixes: Vec<String> = Vec::new();

    let now = itime::now_epoch();
    // ---- scope: every project is read; the focus decides which
    // findings can move the exit code (CAD-257) ----
    let sc = scope(None)?;
    let focus = resolve_start_focus(opts, &sc)?;
    let acks = Acks::load(&opts.state_dir);
    if let Some(e) = &acks.error {
        rows.push(Row::new("acks").warn(
            format!("{e} — no acknowledgement applied"),
            "fix or move the file, then `cadence session ack --list`",
        ));
    }

    // ---- host: the CAD-72 watchdog — disk, WAL, pipes, orphans,
    // temp dirs, stale worktrees in one read-only scan ----
    let host_scan = host_report(
        &host_scan_for(opts.state_dir.clone(), opts.cwd.clone()),
        opts.host_report.as_deref(),
    )?;
    let host = host_row("host", &host_scan, opts.host_report.as_deref(), &acks, now);
    rows.push(host);

    // ---- binary vs main ----
    rows.push(check_binary_drift_row(opts, &sc));

    // ---- daemon ----
    let (fl, drow) = check_daemon_row(opts, &mut fixes);
    rows.push(drow);

    // ---- board ----
    rows.push(check_board_row(opts, &mut fixes));

    // ---- reconcile + inbox: keyed findings, each attributed to a
    // project where something names one ----
    let mut elsewhere: Vec<Finding> = Vec::new();
    if !fl.reachable {
        rows.push(Row::new("reconcile").fail(
            "cannot inspect agents — daemon unreachable",
            "cadence daemon start",
        ));
        rows.push(Row::new("inbox").fail("cannot read mailboxes — daemon unreachable", ""));
    } else {
        let owner_of = agent_projects(&fl.agents, &sc);
        let (mut recon, inbox) = collect_overview_needs(opts, &owner_of);
        collect_unknown_message_findings(&fl, &owner_of, &mut recon);
        collect_stalled_doing_findings(&sc, &fl, &mut recon);
        collect_worktree_reconcile_findings(opts, &sc, &mut recon);
        rows.push(findings_row(
            "reconcile",
            recon,
            &focus,
            &acks,
            now,
            "nothing stale",
            &mut elsewhere,
        ));
        rows.push(findings_row(
            "inbox",
            inbox,
            &focus,
            &acks,
            now,
            "no unread",
            &mut elsewhere,
        ));
    }
    if let Some(r) = others_row(&elsewhere, &focus) {
        rows.push(r);
    }

    finish_start(
        rows,
        &focus,
        opts.json,
        host_source(opts.host_report.as_deref()),
    )
}

fn finish_start(rows: Vec<Row>, focus: &Focus, json_out: bool, host_source: String) -> Result<i32> {
    let worst = rows.iter().map(|r| r.sev).max().unwrap_or(Sev::Ok);
    let exit = match worst {
        Sev::Ok => 0,
        Sev::Warn => 1,
        Sev::Fail => 2,
    };
    if json_out {
        println!(
            "{}",
            crate::output::json_text(&json!({
                "kind": "session-start",
                "go": worst != Sev::Fail,
                "scope": focus.json(),
                "host_source": host_source,
                "checks": rows.iter().map(|r| r.json()).collect::<Vec<_>>(),
            }))
            .unwrap_or_default()
        );
    } else {
        let label = match worst {
            Sev::Ok => "GO",
            Sev::Warn => "GO (with warnings)",
            Sev::Fail => "NO-GO",
        };
        println!("session start — {label}");
        match focus {
            Focus::Project(p) => {
                println!("scope: project {p} — other projects summarised; --all for the fleet")
            }
            Focus::Ambiguous(keys) => println!(
                "scope: projects {} — one checkout claims them all; \
                 other projects summarised; --all for the fleet",
                keys.join(" + ")
            ),
            Focus::All(None) => println!("scope: every project (--all)"),
            Focus::All(Some(note)) => println!("scope: {}", scrub_line(note)),
        }
        for r in &rows {
            print_row(r);
        }
        let failing = rows.iter().any(|r| {
            (r.sev == Sev::Fail && r.key.is_some()) || r.findings.iter().any(|f| f.sev == Sev::Fail)
        });
        if failing {
            println!(
                "known and parked? cadence session ack <key> --reason <why> --expires <3d, max 14d>"
            );
        }
    }
    Ok(exit)
}
