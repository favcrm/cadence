//! PR and git probe classification for `issue::reconcile`.

#![forbid(unsafe_code)]
#![cfg_attr(not(test), deny(clippy::wildcard_imports, clippy::unwrap_used))]

use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::Duration;

use serde_json::{json, Value};

use crate::issue::{
    board, finish, line_times::LineTimes, model, project, start, task_report, time,
};
use crate::worktree::layout;

/// One GitHub PR row relevant to an issue lane.
#[derive(Clone, Debug, PartialEq)]
pub struct Pr {
    pub number: u64,
    /// `open` | `merged` | `closed` — lowercase from `--state all`.
    pub state: String,
    /// Merge time (epoch seconds) when `state == "merged"`.
    pub merged_at: Option<i64>,
    /// The PR's recorded head commit — the coverage check binds the
    /// merge to exactly this commit, like `finish::pr_merged`.
    pub head_oid: String,
    /// PR base branch — must match the integration target for merge evidence.
    pub base: String,
}

/// What the GitHub probe answered for one branch — distinguishable so
/// a `gh` outage never reads as "no PR".
pub(super) enum GhProbe {
    /// The repo has no GitHub origin — PR channels do not apply.
    NoRemote,
    /// `gh` failed or answered garbage — PR state is UNKNOWN.
    Unreachable,
    Ok(Vec<Pr>),
}

/// The `gh pr list --head` lookup seam — scoped to the captured origin.
pub(super) type PrLookup<'a> = &'a dyn Fn(&Path, &str, Option<&str>) -> GhProbe;
/// The `gh pr view <url>` lookup seam for `ref pr:` targets.
pub(super) type PrView<'a> = &'a dyn Fn(&Path, &str) -> GhProbe;

/// Real `gh` lookups (bounded, like `finish::pr_merged`).
pub(super) fn gh_list(root: &Path, branch: &str, repo: Option<&str>) -> GhProbe {
    let Some(repo) = repo else {
        return GhProbe::NoRemote;
    };
    let mut cmd = Command::new("gh");
    cmd.args([
        "-R",
        repo,
        "pr",
        "list",
        "--head",
        branch,
        "--state",
        "all",
        "--json",
        "number,state,mergedAt,headRefOid,baseRefName",
        "--limit",
        "10",
    ])
    .current_dir(root);
    let Ok(out) = crate::gh_guard::run(&mut cmd, Duration::from_secs(10)) else {
        return GhProbe::Unreachable;
    };
    if !out.status.success() {
        return GhProbe::Unreachable;
    }
    let Ok(v) = serde_json::from_slice::<Value>(&out.stdout) else {
        return GhProbe::Unreachable;
    };
    let Some(rows) = v.as_array() else {
        return GhProbe::Unreachable;
    };
    GhProbe::Ok(
        rows.iter()
            .filter_map(|r| {
                Some(Pr {
                    number: r["number"].as_u64()?,
                    state: r["state"].as_str()?.to_ascii_lowercase(),
                    merged_at: r["mergedAt"].as_str().and_then(time::parse_iso),
                    head_oid: r["headRefOid"].as_str()?.to_string(),
                    base: r["baseRefName"].as_str()?.to_string(),
                })
            })
            .collect(),
    )
}

/// `gh pr view <url>` — a `ref pr:` target names its PR explicitly.
pub(super) fn gh_view(cwd: &Path, url: &str) -> GhProbe {
    if !url.contains("github.com") {
        return GhProbe::NoRemote;
    }
    let mut cmd = Command::new("gh");
    cmd.args([
        "pr",
        "view",
        url,
        "--json",
        "number,state,mergedAt,headRefOid,baseRefName",
    ])
    .current_dir(cwd);
    let Ok(out) = crate::gh_guard::run(&mut cmd, Duration::from_secs(10)) else {
        return GhProbe::Unreachable;
    };
    if !out.status.success() {
        return GhProbe::Unreachable;
    }
    let Ok(v) = serde_json::from_slice::<Value>(&out.stdout) else {
        return GhProbe::Unreachable;
    };
    (|| {
        Some(Pr {
            number: v["number"].as_u64()?,
            state: v["state"].as_str()?.to_ascii_lowercase(),
            merged_at: v["mergedAt"].as_str().and_then(time::parse_iso),
            head_oid: v["headRefOid"].as_str()?.to_string(),
            base: v["baseRefName"].as_str()?.to_string(),
        })
    })()
    .map(|p| GhProbe::Ok(vec![p]))
    .unwrap_or(GhProbe::Unreachable)
}

/// Per-issue classification inputs, gathered before any write.
pub(super) struct Probe<'a> {
    pub(super) id: String,
    pub(super) status: String,
    claim_at: Option<i64>,
    /// `(branch, repo root)` — one per branch ref + implied worktree
    /// branch, deduped; roots resolved via `assumed_root`/`repo_identity`.
    pub(super) lanes: Vec<(String, PathBuf)>,
    refs: &'a [model::Ref],
    /// Managed lane paths that could not resolve to a usable repo root.
    missing_worktrees: Vec<&'a Path>,
    /// `ref pr:` urls — evidence without a local lane.
    pr_urls: Vec<String>,
    /// A root GitHub could run in for url probes (any lane's root).
    any_root: Option<PathBuf>,
}

impl Probe<'_> {
    pub(super) fn missing_checkouts_unchanged(&self) -> bool {
        self.missing_worktrees
            .iter()
            .all(|lane| layout::root_of(lane).is_none())
    }
}

/// Resolved verdict for one issue — `reason` is the human/log string.
pub(super) enum Verdict<'a> {
    Close(super::CloseEvidence<'a>),
    /// Merged evidence exists but a live signal blocks the flip.
    Held(&'static str),
    /// PRs exist, all closed unmerged, nothing merged — parked work.
    Stalled,
    /// Real work in flight — leave alone.
    Open(&'static str),
    /// Nothing to classify.
    Skip(&'static str),
}

/// A branch's tip — `(tip, is_local)`. Local `refs/heads` first, else
/// the remote-tracking tip (the pushed state `finish --remote`
/// defends; `merge_rule` decides what either is covered by).
fn lane_tip(root: &Path, branch: &str) -> Option<(String, bool)> {
    finish::branch_tip(root, branch)
        .map(|t| (t, true))
        .or_else(|| finish::tracking_tip(root, branch).map(|t| (t, false)))
}

/// The note-driven arm's freshness check (CAD-823): a notes-derived
/// `doing`/`review` admits a non-terminal file only when the newest
/// tagged note is at least as fresh as the `status:` line's last
/// recorded write. A status move after the note — the operator
/// parking or re-scoping — outranks a stale note. `None` for `times`
/// (the history walk failed) means "cannot tell" — don't widen on a
/// guess; `None` for `status_at` means no write was ever recorded,
/// so the note is the freshest signal.
pub(super) fn note_fresh(times: Option<&LineTimes>, v: &board::View) -> bool {
    let Some(times) = times else { return false };
    let Some(at) = times.status_at(&v.issue.project, &v.issue.front.id) else {
        return true;
    };
    v.chain
        .last()
        .and_then(|n| time::parse_iso(&n.at))
        .is_some_and(|note_at| note_at >= at)
}

/// Everything one issue's refs say about its lanes, before evidence.
pub(super) fn probe(issue: &board::Issue) -> Probe<'_> {
    let front = &issue.front;
    let mut lanes: Vec<(String, PathBuf)> = Vec::new();
    let mut roots: Vec<PathBuf> = Vec::new();
    let mut missing_worktrees = Vec::new();
    let mut push_root = |p: Option<PathBuf>| {
        if let Some(p) = p {
            if !roots.iter().any(|r| r == &p) {
                roots.push(p);
            }
        }
    };
    // Repo roots from every recorded worktree (open or closed — the
    // path shape holds the root even when the dir is gone).
    for r in front.refs.iter().filter(|r| r.kind == "worktree") {
        let Some(p) = r.path.as_deref() else { continue };
        let d = Path::new(p);
        if d.is_dir() {
            if let Some((root, _)) = project::repo_identity(d) {
                push_root(Some(root));
                continue;
            }
        }
        let root = layout::assumed_root(d);
        if root.is_none() && layout::recorded_root(d).is_some() {
            missing_worktrees.push(d);
        }
        push_root(root);
    }
    let mut branch = |name: &str| {
        if model::check_ref_value(name).is_err() {
            return;
        }
        for root in &roots {
            if !lanes.iter().any(|(b, _)| b == name) {
                lanes.push((name.to_string(), root.clone()));
            }
        }
    };
    // Branch refs first — open and closed alike (a finished lane's
    // delivery still counts; the evidence check decides, not the ref
    // state). Then the implied branch of every worktree ref.
    for r in front.refs.iter().filter(|r| r.kind == "branch") {
        if let Some(name) = r.path.as_deref() {
            branch(name);
        }
    }
    for wt in front.refs.iter().filter(|r| r.kind == "worktree") {
        if let Some(name) = Path::new(wt.path.as_deref().unwrap_or(""))
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
        {
            branch(&layout::branch(&name));
        }
    }
    let pr_urls = front
        .refs
        .iter()
        .filter(|r| r.kind == "pr")
        .filter_map(|r| r.url.clone().or_else(|| r.path.clone()))
        .filter(|u| u.starts_with("http"))
        .collect();
    Probe {
        id: front.id.clone(),
        status: front.status.clone(),
        claim_at: front.claim.as_ref().and_then(|c| time::parse_iso(&c.at)),
        lanes,
        refs: &front.refs,
        missing_worktrees,
        pr_urls,
        any_root: roots.first().cloned(),
    }
}

/// Does this PR land on the expected base and cover the lane's work?
/// Reconcile accepts a local tip behind the merged head, but only when
/// Git can prove that ancestry. An absent branch has no work to protect.
fn covers(root: &Path, into: &str, tip: Option<&str>, pr: &Pr) -> bool {
    if pr.base != finish::target_branch(into) {
        return false;
    }
    match tip {
        None => true,
        Some(t) => {
            t == pr.head_oid
                || finish::git(root, &["cat-file", "-e", &pr.head_oid]).is_ok()
                    && finish::git(root, &["merge-base", "--is-ancestor", t, &pr.head_oid]).is_ok()
        }
    }
}

fn lane_integration(project: &project::Project, root: &Path, branch: &str) -> Option<String> {
    let configured = start::configured_integration(project, root).ok()?;
    finish::native_merge_target(root, branch, configured)
}

/// The local inputs used to classify a lane, kept for the locked status write.
pub(super) struct LaneTarget<'a> {
    root: &'a Path,
    branch: &'a str,
    into: Option<String>,
    oid: Option<String>,
    tip: Option<String>,
    origin: Option<String>,
    declared_repo: Option<String>,
}

impl LaneTarget<'_> {
    pub(super) fn still_current(&self, project: &project::Project) -> bool {
        lane_integration(project, self.root, self.branch) == self.into
            && self
                .into
                .as_deref()
                .and_then(|into| finish::merge_target_oid(self.root, into))
                == self.oid
            && lane_tip(self.root, self.branch).map(|(oid, _)| oid) == self.tip
            && self.repositories_unchanged(project)
    }

    fn repositories_unchanged(&self, project: &project::Project) -> bool {
        let (origin, declared) =
            lane_repositories(self.root, self.declared_repo.as_ref().map(|_| project));
        origin == self.origin && declared == self.declared_repo
    }

    fn covers_linked(&self, repo: &str, pr: &Pr) -> bool {
        if !self
            .origin
            .as_deref()
            .or(self.declared_repo.as_deref())
            .is_some_and(|lane_repo| lane_repo.eq_ignore_ascii_case(repo))
        {
            return false;
        }
        self.into
            .as_deref()
            .zip(self.tip.as_deref())
            .is_some_and(|(into, tip)| covers(self.root, into, Some(tip), pr))
    }
}

/// A linked PR without a live lane still needs the target of its own repository.
pub(super) struct LinkedTarget {
    repo: String,
    branch: String,
}

impl LinkedTarget {
    pub(super) fn still_current(&self, p: &Probe<'_>, project: &project::Project) -> bool {
        linked_base(p, project, &self.repo).as_deref() == Some(self.branch.as_str())
    }
}

fn configured_repo_slug(remote: &str) -> Option<String> {
    cadence_core::github::origin_slug(remote)
        .map(str::to_owned)
        .or_else(|| {
            let remote = project::normalize_remote(remote);
            let (host, slug) = remote.split_once('/')?;
            host.eq_ignore_ascii_case("github.com")
                .then(|| slug.to_owned())
        })
}

fn declared_checkout_repos<'a>(
    project: &'a project::Project,
    root: &'a Path,
) -> impl Iterator<Item = String> + 'a {
    let canonical_root = root.canonicalize().ok();
    project.repos.iter().filter_map(move |repo| {
        let remote = repo.remote.as_deref()?;
        let path = project::expand_home(repo.path.as_deref()?);
        let same_checkout = path.as_path() == root
            || canonical_root.as_deref().is_some_and(|canonical| {
                path.canonicalize()
                    .is_ok_and(|path| path.as_path() == canonical)
            });
        if !same_checkout {
            return None;
        }
        configured_repo_slug(remote)
    })
}

fn checkout_origin(root: &Path) -> Option<String> {
    finish::git(root, &["remote", "get-url", "origin"]).ok()
}

/// Git treats a colon before the first slash as transport, not a local path.
fn is_local_origin(url: &str) -> bool {
    url.starts_with("file:///")
        || (!url.is_empty()
            && url
                .split('/')
                .next()
                .is_some_and(|head| !head.contains(':')))
}

fn lane_repositories(
    root: &Path,
    project: Option<&project::Project>,
) -> (Option<String>, Option<String>) {
    let url = checkout_origin(root);
    let origin = url
        .as_deref()
        .and_then(cadence_core::github::origin_slug)
        .map(str::to_owned);
    let declared = project
        .filter(|_| origin.is_none() && url.as_deref().is_none_or(is_local_origin))
        .and_then(|project| declared_lane_repo(project, root));
    (origin, declared)
}

fn declared_lane_repo(project: &project::Project, root: &Path) -> Option<String> {
    let mut repos = declared_checkout_repos(project, root);
    let repo = repos.next()?;
    repos
        .all(|other| other.eq_ignore_ascii_case(&repo))
        .then_some(repo)
}

fn missing_lane_is_target(
    p: &Probe<'_>,
    project: &project::Project,
    slug: &str,
    branch: &str,
) -> bool {
    if p.missing_worktrees.is_empty() {
        return false;
    }
    let explicit = p
        .refs
        .iter()
        .any(|r| r.kind == "branch" && r.path.as_deref() == Some(branch));
    let lane_name = layout::name_of_branch(branch).map(std::ffi::OsStr::new);
    p.missing_worktrees.iter().any(|lane| {
        (explicit || lane_name.is_some_and(|name| lane.file_name() == Some(name)))
            && layout::recorded_root(lane).is_some_and(|root| {
                declared_checkout_repos(project, root).any(|repo| repo.eq_ignore_ascii_case(slug))
            })
    })
}

fn linked_base(p: &Probe<'_>, project: &project::Project, slug: &str) -> Option<String> {
    let checkout_matches = |root: &Path, declared: bool| {
        checkout_origin(root).is_some_and(|origin| {
            cadence_core::github::origin_slug(&origin).map_or_else(
                || declared && is_local_origin(&origin),
                |repo| repo.eq_ignore_ascii_case(slug),
            )
        })
    };
    let mut configured = None;
    let mut checkouts = Vec::new();
    for repo in &project.repos {
        let named = repo
            .remote
            .as_deref()
            .map(|r| configured_repo_slug(r).is_some_and(|repo| repo.eq_ignore_ascii_case(slug)));
        if named == Some(false) {
            continue;
        }
        let checkout = || {
            repo.path
                .as_deref()
                .map(project::expand_home)
                .filter(|root| checkout_matches(root, named == Some(true)))
        };
        if let Some(spec) = repo.base.as_deref() {
            if named.unwrap_or_else(|| checkout().is_some()) {
                let branch = start::integration_branch(spec).ok()?;
                if configured.is_some_and(|other| other != branch) {
                    return None;
                }
                configured = Some(branch);
            }
        } else {
            checkouts.extend(checkout());
        }
    }
    let branch = if let Some(branch) = configured {
        branch.to_owned()
    } else {
        let recorded = p
            .lanes
            .iter()
            .map(|(_, root)| root.as_path())
            .filter(|root| checkout_matches(root, false));
        let mut refs = checkouts
            .iter()
            .map(PathBuf::as_path)
            .chain(recorded)
            .filter_map(|root| {
                finish::git(
                    root,
                    &["symbolic-ref", "--quiet", "refs/remotes/origin/HEAD"],
                )
                .ok()
                .filter(|r| r.starts_with("refs/remotes/origin/"))
            });
        let reference = refs.next()?;
        if !refs.all(|r| r == reference) {
            return None;
        }
        finish::target_branch(&reference).to_owned()
    };
    let local_lane_is_target = p.lanes.iter().any(|(lane, root)| {
        lane == &branch
            && (checkout_matches(root, false)
                || declared_checkout_repos(project, root)
                    .any(|repo| repo.eq_ignore_ascii_case(slug)))
    });
    (!local_lane_is_target && !missing_lane_is_target(p, project, slug, &branch)).then_some(branch)
}

/// The full evidence pass for one issue's lanes and pr refs.
pub(super) fn classify<'a>(
    p: &'a Probe<'_>,
    project: Option<&project::Project>,
    pr_list: PrLookup<'_>,
    pr_view: PrView<'_>,
) -> (Verdict<'a>, Value) {
    if p.lanes.is_empty() && p.pr_urls.is_empty() {
        return (Verdict::Skip("no-refs"), json!({}));
    }
    let mut detail_lanes = Vec::new();
    let mut targets = Vec::with_capacity(p.lanes.len());
    let mut linked_targets = Vec::new();
    let mut merged: Option<(&'static str, String, Option<u64>)> = None;
    let mut open_pr: Option<u64> = None;
    let mut closed_pr = false;
    let mut merged_at: Option<i64> = None;
    let mut saw_unmerged = false;
    let mut saw_not_started = false;
    let mut target_unverified = false;
    let mut has_live_lane = false;
    let mut unverified_target_merge = false;
    // Every ref whose GitHub probe could not answer (CAD-1755): one
    // successful probe never vouches for another ref's PR state.
    let mut unverified: Vec<String> = Vec::new();

    for (branch, root) in &p.lanes {
        let (origin, declared_repo) =
            lane_repositories(root, project.filter(|_| !p.pr_urls.is_empty()));
        let into = project.and_then(|project| lane_integration(project, root, branch));
        let oid = into
            .as_deref()
            .and_then(|into| finish::merge_target_oid(root, into));
        let tip_pair = lane_tip(root, branch);
        let tip = tip_pair.as_ref().map(|(tip, _)| tip.as_str());
        has_live_lane |= tip.is_some();
        let mut row = json!({
            "branch": branch,
            "tip": tip,
            "local": Value::Null,
            "prs": Value::Null,
        });
        // CAD-754: an unstarted lane must never read as merged — an
        // empty diff reverse-applies, so `merge_rule` would call a
        // pristine branch "patch"-merged. `finish` gates this through
        // `Branch::NotStarted`; the same check runs here first. A
        // remote-only tip has no reflog to fork from — `rev-list`
        // counts its contribution over the default branch instead.
        let started = match (&tip_pair, oid.as_deref()) {
            (Some((t, true)), _) => !finish::not_started(root, branch, t),
            (Some((t, false)), Some(oid)) => {
                finish::git(root, &["rev-list", "--count", &format!("{oid}..{t}")])
                    .is_ok_and(|n| n != "0")
            }
            _ => true,
        };
        if started && tip.is_some() && into.is_none() {
            target_unverified = true;
            row["integration_target"] = json!("unverified");
        }
        if !started {
            row["local"] = json!("not-started");
            saw_not_started = true;
        } else if let (Some(t), Some(into)) = (tip, into.as_deref()) {
            // Local merge evidence — ancestry | cherry | patch | pr.
            let local = finish::merge_rule_at(root, branch, t, into, oid.as_deref())
                .filter(|proof| match proof {
                    finish::MergeProof::Ancestry => true,
                    finish::MergeProof::Pr(repo) => origin
                        .as_deref()
                        .is_some_and(|origin| origin.eq_ignore_ascii_case(repo)),
                })
                .map(|proof| proof.label())
                .or_else(|| {
                    oid.as_deref()
                        .and_then(|rev| finish::content_hint(root, t, rev))
                });
            if let Some(how) = local {
                row["local"] = json!(how);
                merged.get_or_insert((how, branch.clone(), None));
            } else {
                saw_unmerged = true;
            }
        }
        match pr_list(root, branch, origin.as_deref()) {
            GhProbe::NoRemote => row["prs"] = json!("no-remote"),
            GhProbe::Unreachable => {
                unverified.push(branch.clone());
                row["prs"] = json!("unreachable");
            }
            GhProbe::Ok(prs) => {
                row["prs"] = json!(prs
                    .iter()
                    .map(|pr| json!({"number": pr.number, "state": pr.state}))
                    .collect::<Vec<_>>());
                for pr in prs.iter().filter(|pr| pr.state == "open") {
                    open_pr.get_or_insert(pr.number);
                }
                closed_pr |= prs.iter().any(|pr| pr.state == "closed");
                if let Some(pr) = into.as_deref().and_then(|into| {
                    prs.iter()
                        .find(|pr| pr.state == "merged" && covers(root, into, tip, pr))
                }) {
                    merged_at = merged_at.max(pr.merged_at);
                    merged.get_or_insert(("pr", branch.clone(), Some(pr.number)));
                } else if into.is_none() {
                    unverified_target_merge |= prs.iter().any(|pr| pr.state == "merged");
                }
            }
        }
        // A linked PR can also depend on a recorded lane's tip being absent.
        targets.push(LaneTarget {
            root,
            branch,
            into,
            oid,
            tip: tip_pair.map(|(tip, _)| tip),
            origin,
            declared_repo,
        });
        detail_lanes.push(row);
    }
    let cwd = p.any_root.as_deref().unwrap_or_else(|| Path::new("."));
    for url in &p.pr_urls {
        match pr_view(cwd, url) {
            GhProbe::Ok(prs) => {
                let repo = if prs.iter().any(|pr| pr.state == "merged") {
                    task_report::parse_pr_url(url).ok().map(|(repo, _)| repo)
                } else {
                    None
                };
                let target = if has_live_lane {
                    None
                } else {
                    repo.as_deref()
                        .zip(project)
                        .and_then(|(repo, project)| linked_base(p, project, repo))
                };
                let mut used_target = false;
                for pr in prs {
                    match pr.state.as_str() {
                        "open" => {
                            open_pr.get_or_insert(pr.number);
                        }
                        "closed" => closed_pr = true,
                        "merged" => {
                            if has_live_lane {
                                // A merge in another repository cannot cover this lane.
                                if !repo.as_deref().is_some_and(|repo| {
                                    targets.iter().any(|lane| lane.covers_linked(repo, &pr))
                                }) {
                                    continue;
                                }
                            } else {
                                let Some(branch) = &target else {
                                    unverified_target_merge = true;
                                    continue;
                                };
                                if pr.base != *branch {
                                    saw_unmerged = true;
                                    continue;
                                }
                                used_target = true;
                            }
                            merged_at = merged_at.max(pr.merged_at);
                            merged.get_or_insert(("pr", url.clone(), Some(pr.number)));
                        }
                        _ => {}
                    }
                }
                if let Some((repo, branch)) = repo.zip(target).filter(|_| used_target) {
                    linked_targets.push(LinkedTarget { repo, branch });
                }
            }
            GhProbe::Unreachable => unverified.push(url.clone()),
            GhProbe::NoRemote => {}
        }
    }

    let mut detail = json!({"lanes": detail_lanes});
    if !unverified.is_empty() {
        detail["unverified"] = json!(unverified);
    }
    let close = |how, branch, pr| {
        Verdict::Close(super::CloseEvidence {
            how,
            branch,
            pr,
            merged_at,
            targets,
            linked_targets,
        })
    };
    let verdict = match merged {
        _ if (target_unverified || (unverified_target_merge && merged.is_none()))
            && open_pr.is_none() =>
        {
            Verdict::Held("integration-target-unverified")
        }
        Some((how, lane, pr)) => {
            if open_pr.is_some() {
                Verdict::Held("open-pr")
            } else if !unverified.is_empty() {
                // Merge evidence exists but some ref's PR state is
                // unverifiable — an open follow-up PR or a
                // closed-unmerged PR there could change the verdict.
                // Never close on a guess; `detail.unverified` names them.
                Verdict::Held("pr-state-unverified")
            } else if let Some(claim) = p.claim_at {
                match merged_at {
                    Some(at) if claim > at => Verdict::Held("post-merge-claim"),
                    None => Verdict::Held("claim-undated"),
                    _ => close(how, lane, pr),
                }
            } else {
                close(how, lane, pr)
            }
        }
        None => {
            if open_pr.is_some() {
                Verdict::Open("pr-open")
            } else if closed_pr {
                Verdict::Stalled
            } else if saw_unmerged {
                Verdict::Open("unmerged")
            } else if saw_not_started {
                Verdict::Open("not-started")
            } else {
                Verdict::Skip("no-evidence")
            }
        }
    };
    (verdict, detail)
}
