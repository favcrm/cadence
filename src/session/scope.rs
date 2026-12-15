use std::collections::HashMap;
use std::path::{Path, PathBuf};

use serde_json::{json, Value};

use crate::client;
use crate::error::{Error, Result};
use crate::issue::{self, board, project};
use crate::overview;
use crate::worktree::layout;

// ---------- shared probes ----------

/// Agent rows plus each one's `agent_show` — the snapshot both verbs
/// read. Empty when the daemon is unreachable.
pub(super) struct Fleet {
    pub(super) reachable: bool,
    pub(super) info: Option<Value>,
    pub(super) agents: Vec<Value>,
    pub(super) shows: HashMap<String, Value>,
}

pub(super) fn fleet(state_dir: &Path) -> Fleet {
    let reachable = client::rpc(state_dir, "health", json!({})).is_ok();
    let info = client::rpc(state_dir, "daemon_info", json!({})).ok();
    let agents = client::rpc(state_dir, "agent_list", json!({}))
        .ok()
        .and_then(|v| v["agents"].as_array().cloned())
        .unwrap_or_default();
    let mut shows = HashMap::new();
    for a in &agents {
        if let Some(alias) = a["alias"].as_str() {
            if let Ok(show) = client::rpc(state_dir, "agent_show", json!({"alias": alias})) {
                shows.insert(alias.to_string(), show);
            }
        }
    }
    Fleet {
        reachable,
        info,
        agents,
        shows,
    }
}

/// The in-flight message for one agent — `running` or `submitting` —
/// as `(id, first-line, age_secs)`.
pub(super) fn running_msg(show: &Value, now: i64) -> Option<(String, String, i64)> {
    show["messages"].as_array()?.iter().find_map(|m| {
        if !matches!(
            m["state"].as_str().unwrap_or_default(),
            "running" | "submitting"
        ) {
            return None;
        }
        let started = m["started"]
            .as_f64()
            .or(m["created"].as_f64())
            .unwrap_or(now as f64) as i64;
        let head = m["body"]
            .as_str()
            .unwrap_or_default()
            .lines()
            .next()
            .unwrap_or_default()
            .chars()
            .take(60)
            .collect::<String>();
        Some((
            m["id"].as_str().unwrap_or_default().to_string(),
            head,
            (now - started).max(0),
        ))
    })
}

/// Whether an agent is safe to stop right now — the one predicate the
/// candidate pass (against the fleet snapshot) and the pre-stop
/// re-check (against a fresh `agent_show` taken immediately before
/// every `agent_stop`) share, so they can never drift again: an agent
/// that claimed work while the sweep ran is skipped, never killed
/// mid-turn. `Busy` means live work showed (a running message, or a
/// pane that wouldn't probe idle); `No` means it simply wasn't a
/// candidate. RPC/probe failures fail closed as `No`/`Busy`, never
/// `Yes`.
pub(super) enum Stop {
    Yes,
    Busy,
    No,
}

pub(super) fn stoppable(
    state_dir: &Path,
    agent: &Value,
    show: &Value,
    idle_secs: u64,
    now: i64,
) -> Stop {
    if running_msg(show, now).is_some() {
        return Stop::Busy;
    }
    if agent["state"].as_str() != Some("idle")
        || agent["dead"].as_bool().unwrap_or(false)
        || show["queued"].as_i64().unwrap_or(0) > 0
    {
        return Stop::No;
    }
    let updated = agent["updated"].as_f64().unwrap_or(now as f64) as i64;
    if now - updated < idle_secs as i64 {
        return Stop::No;
    }
    // Never stop a busy pane: a live pty endpoint must probe idle.
    if agent["endpoint_kind"].as_str().unwrap_or_default() == "pty" && agent["endpoint"].is_string()
    {
        let idle = client::rpc(
            state_dir,
            "agent_probe",
            json!({"alias": agent["alias"].as_str().unwrap_or_default()}),
        )
        .map(|p| p["idle"].as_bool().unwrap_or(false))
        .unwrap_or(false);
        return if idle { Stop::Yes } else { Stop::Busy };
    }
    Stop::Yes
}

/// Tracker projects and views for `scope` (`None` = all projects), plus
/// each project's locally-declared repo checkouts for the fs scans.
pub(super) struct Scope {
    pub(super) projects: Vec<project::Project>,
    pub(super) views: Vec<board::View>,
    /// `(project key, github slug if the remote is github, local path)`.
    pub(super) repos: Vec<(String, Option<String>, PathBuf)>,
    /// Issue id (uppercased) → status, for the worktree-name match.
    pub(super) issue_status: HashMap<String, String>,
}

pub(super) fn scope(project: Option<&str>) -> Result<Scope> {
    let mut out = Scope {
        projects: Vec::new(),
        views: Vec::new(),
        repos: Vec::new(),
        issue_status: HashMap::new(),
    };
    let Ok(pm) = issue::Pm::open_default() else {
        return Ok(out);
    };
    let all = project::list(&pm.dir)?;
    let mut projects = all.clone();
    if let Some(want) = project {
        if !all.iter().any(|p| p.key == want) {
            return Err(Error::rejected(format!(
                "unknown project '{want}' — `cadence issue project ls` lists the keys"
            )));
        }
        projects.retain(|p| p.key == want);
    }
    for p in &projects {
        for r in &p.repos {
            let Some(path) = r.path.as_deref().map(project::expand_home) else {
                continue;
            };
            let slug = r
                .remote
                .as_deref()
                .map(project::normalize_remote)
                .and_then(|n| n.strip_prefix("github.com/").map(str::to_string));
            out.repos.push((p.key.clone(), slug, path));
        }
    }
    let issues = board::load_all(&pm.dir, None).unwrap_or_default();
    let views = board::views(&pm.config.notes_dir(), issues);
    for v in views {
        if project.is_some() && v.issue.project != project.unwrap_or_default() {
            continue;
        }
        out.issue_status
            .insert(v.issue.front.id.to_uppercase(), v.status.clone());
        out.views.push(v);
    }
    // All projects — `build_repo_match` must find the build's repo
    // even when `--project` narrowed the checks above.
    out.projects = all;
    Ok(out)
}

/// The `cadence/<wt-name>` open-PR branch names, lowercased, plus the
/// full per-slug `prs` payload for the handoff — one `gh` fetch shared
/// with the overview cache.
pub(super) fn gh_open(
    state_dir: &Path,
    sc: &Scope,
    cache_only: bool,
) -> (Vec<String>, HashMap<String, Value>) {
    let mut slugs: Vec<String> = sc.repos.iter().filter_map(|(_, s, _)| s.clone()).collect();
    slugs.sort();
    slugs.dedup();
    // A dry run writes nothing — the gh cache included — so it reads
    // whatever a previous real fetch left instead of refreshing.
    let (repos, _state) = if cache_only {
        overview::github_repos_cached(state_dir, &slugs)
    } else {
        overview::github_repos(state_dir, &slugs)
    };
    let mut branches = Vec::new();
    for data in repos.values() {
        for pr in data["prs"].as_array().cloned().unwrap_or_default() {
            if let Some(h) = pr["headRefName"].as_str() {
                branches.push(h.to_lowercase());
            }
        }
    }
    (branches, repos)
}

/// `.cadence/wt/*` dirs under each repo checkout, skipping tool-owned
/// review trees (the `.cadence-review-tree` marker `cadence review`
/// leaves) and names without a `<prefix>-<n>-` issue stem.
pub(super) fn worktree_dirs(repos: &[(String, Option<String>, PathBuf)]) -> Vec<(PathBuf, String)> {
    let mut out = Vec::new();
    let mut scanned: Vec<&PathBuf> = Vec::new();
    for (_, _, root) in repos {
        // One checkout two projects register is still one directory
        // listing (CAD-2001).
        if scanned.contains(&root) {
            continue;
        }
        scanned.push(root);
        let wt = layout::worktrees_dir(root);
        let Ok(entries) = std::fs::read_dir(&wt) else {
            continue;
        };
        for e in entries.flatten() {
            if !e.path().is_dir() {
                continue;
            }
            if e.path().join(".cadence-review-tree").is_file() {
                continue;
            }
            if let Some(name) = e.file_name().to_str() {
                out.push((root.clone(), name.to_string()));
            }
        }
    }
    out
}

/// The project a scanned checkout belongs to: its one claimant, else
/// `None` when several projects register it (CAD-2001). A stray worktree
/// on a shared checkout names no single project, and a warning labelled
/// with the wrong one is worse than an unlabelled warning.
pub(super) fn checkout_project(
    repos: &[(String, Option<String>, PathBuf)],
    root: &Path,
) -> Option<String> {
    let mut keys: Vec<&str> = repos
        .iter()
        .filter(|(_, _, path)| path == root)
        .map(|(key, _, _)| key.as_str())
        .collect();
    keys.sort();
    keys.dedup();
    match keys.as_slice() {
        [one] => Some((*one).to_string()),
        _ => None,
    }
}

/// `<prefix>-<num>` issue id out of a `cad-70-review-verb` worktree
/// name — `cadence/<name>` branches and `.cadence/wt/<name>` dirs share
/// the stem.
pub(super) fn issue_stem(name: &str) -> Option<String> {
    let mut parts = name.splitn(3, '-');
    let prefix = parts.next()?;
    let num: u64 = parts.next()?.parse().ok()?;
    if prefix.is_empty() || !prefix.chars().all(|c| c.is_ascii_lowercase()) {
        return None;
    }
    Some(format!("{}-{}", prefix.to_uppercase(), num))
}
