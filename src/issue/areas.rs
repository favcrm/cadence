//! CAD-378: code-area owners and advisory path leases.
//!
//! Two parallel PMs can each be right about their own ticket and still
//! collide on the code: one reworks rules another epic owns, or two
//! lanes invent the same primitive. The merge queue catches text
//! conflicts; this module catches ownership overlaps early — and only
//! ever warns.
//!
//! - **Areas** (`areas:` in the project's `PROJECT.md` frontmatter): a
//!   name, file-level path globs, an owner (an epic id and/or a PM
//!   alias) and optionally `max_open_prs`. Symbol-level areas
//!   (`src/daemon.rs#slot_identity`) are refused as a config error:
//!   globs are file-level only.
//! - **Planned paths** (`paths:` on an issue, `issue set <ID>
//!   paths=a,b`): what a ticket expects to touch.
//! - **Open lanes**: issues with an open worktree ref, their planned
//!   paths and the files their branch committed against its base
//!   (`git diff --name-only <merge-base> HEAD` — two objects, so the
//!   worktree, its attribute filters, its fsmonitor and its hooks are
//!   never consulted; uncommitted and untracked work is invisible to
//!   the board. Local git only, never `gh`).
//!
//! `issue start` / `dispatch` warn when the ticket's planned paths
//! overlap an open lane, touch an area owned by someone else, or touch
//! an area already at `max_open_prs`; they never refuse. The overview
//! adds a Needs-you `area_ack` row while an open lane with a PR changes
//! files in an area owned by someone else, until the owner's PM (or the
//! operator) acks it through the daemon (`area_ack`), which binds the
//! acker from the connection and pins the lane's head — the row
//! re-raises when the lane commits again. The ack lives in the
//! daemon's state dir (`area_acks.json`), never in a tracker comment:
//! tracker files take any author an agent writes, so a comment could
//! forge the owner.
//!
//! A lane's `side.pm`, probed worktree and branch come from the
//! daemon's dispatch record (`dispatches.json`, written only by the
//! `dispatch_record` RPC and `master_dispatch`) — never `claim.by`,
//! `Actor:` trailers or planted comments, all of which an agent can
//! write. The record names the kickoff message the daemon delivered;
//! its `pm` is the sender the daemon attributed at send time (the job's
//! PM for a task dispatch), its worktree and branch come from the task
//! row or the kickoff body — never the request. Only the dispatch's own
//! PM may record it, and only that PM (or the operator) may replace an
//! existing record. A lane with no record is *unbound*: its `pm` is
//! nothing, its `head` pins nothing, and its area rows are never
//! suppressed — the fail-loud direction. The epic side
//! (`parent`, `plan_epic`) is still frontmatter and remains advisory:
//! a lane that claims membership of the owning epic is the same class
//! of self-assertion this feature tolerates. Everything here warns;
//! nothing refuses.
//!
//! Every string that reaches a terminal, a tracker comment or the
//! overview JSON is scrubbed of control and bidi characters
//! ([`scrub`]): refs, aliases and planted frontmatter are all
//! agent-writable.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Mutex;
use std::time::Duration;

use serde::Deserialize;
use serde_json::{json, Map, Value};

use crate::error::{Error, Result};
use crate::issue::board::Issue;
use crate::issue::model::{self, Front};
use crate::issue::parse;

/// Most planned paths one issue may declare.
pub const PATHS_MAX: usize = 64;
/// Changed files per lane kept for matching, sorted. A lane past the
/// cap warns on the prefix only — advisory, not exhaustive.
const CHANGED_MAX: usize = 8192;
/// Git readers [`open_lanes`] runs at once, whatever the lane count.
const LANE_GIT_WORKERS: usize = 4;
/// Bound on each git call reading a lane's changed files.
const GIT_TIMEOUT: Duration = Duration::from_secs(5);
/// Files named per lane in a warning before `…`.
const NAMED_MAX: usize = 5;

/// One `areas:` entry.
#[derive(Clone, Debug, PartialEq)]
pub struct Area {
    pub name: String,
    pub paths: Vec<String>,
    /// The owning epic (`CAD-411`), when the owner names one.
    pub epic: Option<String>,
    /// The owning PM's alias, when the owner names one.
    pub pm: Option<String>,
    pub max_open_prs: Option<u32>,
}

impl Area {
    /// `CAD-411/pm-cc`, `CAD-411` or `pm-cc`.
    pub fn owner(&self) -> String {
        [self.epic.as_deref(), self.pm.as_deref()]
            .into_iter()
            .flatten()
            .collect::<Vec<_>>()
            .join("/")
    }

    /// Does `glob` (a planned path) reach into this area?
    pub fn touches(&self, glob: &str) -> bool {
        self.paths.iter().any(|a| overlaps(a, glob))
    }

    /// Does this area cover the concrete file `path`?
    pub fn covers(&self, path: &str) -> bool {
        self.paths.iter().any(|a| matches(a, path))
    }

    /// Is `who` on the owner's side: the owning epic itself or one of
    /// its tickets (child or plan ticket), or dispatched by the owning
    /// PM. Such work never needs a warning or an ack.
    pub fn owned_by(&self, who: &Side) -> bool {
        let epic = self.epic.as_deref().is_some_and(|e| {
            who.issue == e
                || who.parent.as_deref() == Some(e)
                || who.plan_epic.as_deref() == Some(e)
        });
        let pm = self
            .pm
            .as_deref()
            .is_some_and(|p| who.pm.as_deref() == Some(p));
        epic || pm
    }

    fn to_json(&self) -> Value {
        json!({"name": self.name, "paths": self.paths, "owner": self.owner(),
               "epic": self.epic, "pm": self.pm, "max_open_prs": self.max_open_prs})
    }
}

/// Who a piece of work belongs to, for [`Area::owned_by`].
#[derive(Clone, Debug, Default)]
pub struct Side {
    pub issue: String,
    pub parent: Option<String>,
    pub plan_epic: Option<String>,
    /// The PM that dispatched it — the requester at dispatch, the
    /// issue's claim holder for an open lane.
    pub pm: Option<String>,
}

impl Side {
    pub fn of(front: &Front, pm: Option<&str>) -> Side {
        Side {
            issue: front.id.clone(),
            parent: front.parent.clone(),
            plan_epic: front.plan_epic.clone(),
            pm: pm.filter(|p| !p.is_empty()).map(str::to_string),
        }
    }
}

#[derive(Deserialize)]
struct Raw {
    #[serde(default)]
    areas: Option<BTreeMap<String, RawArea>>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawArea {
    paths: Vec<String>,
    owner: String,
    #[serde(default)]
    max_open_prs: Option<u32>,
}

/// `PROJECT.md`'s `areas:` block. No frontmatter or no `areas:` is no
/// areas; anything malformed is an error naming the area and the value.
/// The rest of the frontmatter belongs to other readers and is ignored.
pub fn parse_config(text: &str) -> Result<Vec<Area>> {
    let trimmed = text.strip_prefix('\u{feff}').unwrap_or(text);
    if !trimmed.starts_with("---\n") && !trimmed.starts_with("---\r\n") {
        return Ok(vec![]);
    }
    let (yaml, _) = parse::split_front(trimmed)?;
    // Rejected section text (the area name, a path, an owner, a
    // serde_yaml echo) is embedded in these messages; scrub it so a
    // control character or a bidi/format mark can never reach a lint
    // warning or a `project ls` note. Matching stays raw — this is
    // display only.
    let bad = |m: String| Error::rejected(format!("PROJECT.md areas: {}", scrub(&m)));
    let raw: Raw = serde_yaml::from_str(yaml).map_err(|e| bad(e.to_string()))?;
    let mut out = Vec::new();
    for (name, a) in raw.areas.unwrap_or_default() {
        if !model::valid_tag(&name) {
            return Err(bad(format!(
                "area '{name}' — 1-32 lowercase letters, digits or hyphens"
            )));
        }
        if a.paths.is_empty() {
            return Err(bad(format!("area '{name}' lists no paths")));
        }
        for p in &a.paths {
            check_path(p).map_err(|e| bad(format!("area '{name}': {e}")))?;
        }
        let (epic, pm) = parse_owner(&a.owner).map_err(|e| bad(format!("area '{name}': {e}")))?;
        if a.max_open_prs == Some(0) {
            return Err(bad(format!(
                "area '{name}': max_open_prs must be at least 1 (omit it for no limit)"
            )));
        }
        out.push(Area {
            name,
            paths: a.paths,
            epic,
            pm,
            max_open_prs: a.max_open_prs,
        });
    }
    Ok(out)
}

/// `EPIC`, `pm-alias` or `EPIC/pm-alias` — an issue id is the epic, any
/// other alias-shaped word the PM.
fn parse_owner(owner: &str) -> std::result::Result<(Option<String>, Option<String>), String> {
    let (mut epic, mut pm) = (None, None);
    let parts: Vec<&str> = owner.split('/').map(str::trim).collect();
    // `owner`/`part` are agent-writable echoes; the display copies are
    // scrubbed while the checks below read the raw strings.
    if owner.trim().is_empty() || parts.len() > 2 {
        return Err(format!(
            "owner '{}' — an epic id, a PM alias, or 'EPIC/pm-alias'",
            scrub(owner)
        ));
    }
    for part in parts {
        if model::valid_id(part) {
            if epic.replace(part.to_string()).is_some() {
                return Err(format!("owner '{}' names two epics", scrub(owner)));
            }
        } else if crate::issue::claim::check_alias(part, "owner").is_ok() {
            if pm.replace(part.to_string()).is_some() {
                return Err(format!("owner '{}' names two PMs", scrub(owner)));
            }
        } else {
            return Err(format!(
                "owner '{}': '{}' is neither an issue id nor an alias",
                scrub(owner),
                scrub(part)
            ));
        }
    }
    Ok((epic, pm))
}

pub use cadence_core::delivery_rules::{check_path, PATH_MAX, WILD_MAX};

/*

/// One planned path or area glob: repo-relative, file-level. `*` and
/// `?` match inside one path segment, a `**` segment any number of
/// segments, and a trailing `/` (or a plain directory path) everything
/// under it.
pub fn check_path(p: &str) -> Result<()> {
    // `p` is agent-writable and echoed raw into the message; scrub the
    // display copy so a control/format byte never reaches a warning —
    // the match below still reads `p` itself.
    let bad = |why: &str| Err(Error::rejected(format!("path '{}' {why}", scrub(p))));
    if p.is_empty() {
        return bad("is empty");
    }
    if p.len() > PATH_MAX {
        return bad(&format!("is longer than {PATH_MAX} bytes"));
    }
    if p.contains('#') {
        return bad(
            "names a symbol — areas and planned paths are file-level globs only \
             (symbol-level areas are not supported)",
        );
    }
    if p.chars().any(|c| c.is_control() || c == '\\' || c == ',') {
        return bad("contains a control character, a backslash or a comma");
    }
    if p.starts_with('/') || p.starts_with('~') {
        return bad("must be relative to the repo root");
    }
    let body = p.strip_suffix('/').unwrap_or(p);
    if body
        .split('/')
        .any(|s| s.is_empty() || s == "." || s == "..")
    {
        return bad("has an empty, '.' or '..' segment");
    }
    if p.chars().filter(|c| matches!(c, '*' | '?')).count() > WILD_MAX {
        return bad(&format!("has more than {WILD_MAX} wildcards"));
    }
    Ok(())
}
*/

pub(crate) use cadence_core::delivery_rules::scrub;

/// `issue set <ID> paths=a,b` — validated, sorted, de-duplicated; an
/// empty value clears.
pub fn parse_paths(value: &str) -> Result<Vec<String>> {
    let mut out: Vec<String> = value
        .split(',')
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
        .collect();
    for p in &out {
        check_path(p)?;
    }
    out.sort();
    out.dedup();
    if out.len() > PATHS_MAX {
        return Err(Error::rejected(format!(
            "{} planned paths — at most {PATHS_MAX}; use a directory or a glob",
            out.len()
        )));
    }
    Ok(out)
}

fn is_wild(seg: &str) -> bool {
    seg.contains('*') || seg.contains('?')
}

/// The glob's segments, a trailing `/` read as `/**`.
fn segments(glob: &str) -> Vec<&str> {
    match glob.strip_suffix('/') {
        Some(dir) => dir.split('/').chain(std::iter::once("**")).collect(),
        None => glob.split('/').collect(),
    }
}

/// Does `glob` cover the concrete file `path`? A glob without wildcards
/// is a file or a directory: it covers itself and everything under it.
/// One matcher for `areas:` and a delivery policy's `risk.when.paths`
/// ([`cadence_core::delivery_rules::area_match`]), so the two cannot diverge.
pub fn matches(glob: &str, path: &str) -> bool {
    cadence_core::delivery_rules::area_match(glob, path)
}

/// Can two globs cover a common file? Exact when either side is a plain
/// path; otherwise conservative — their literal leading segments are
/// compared, so an advisory warning may over-report, never under-report.
pub fn overlaps(a: &str, b: &str) -> bool {
    let plain = |g: &str| !segments(g).iter().any(|s| is_wild(s));
    let body = |g: &str| g.strip_suffix('/').unwrap_or(g).to_string();
    if plain(a) && plain(b) {
        return matches(a, &body(b)) || matches(b, &body(a));
    }
    if matches(a, &body(b)) || matches(b, &body(a)) {
        return true;
    }
    let lit = |g: &str| -> Vec<String> {
        segments(g)
            .into_iter()
            .take_while(|s| !is_wild(s))
            .map(str::to_string)
            .collect()
    };
    let (la, lb) = (lit(a), lit(b));
    let n = la.len().min(lb.len());
    la[..n] == lb[..n]
}

/// `<pm>/<key>/PROJECT.md`'s areas, strictly: a symlinked, unreadable
/// or malformed file is an error.
pub fn load(pm_dir: &Path, key: &str) -> Result<Vec<Area>> {
    match crate::issue::work::read_project_md(pm_dir, key)? {
        None => Ok(vec![]),
        Some(text) => parse_config(&text).map_err(|e| Error::rejected(format!("{key}: {e}"))),
    }
}

/// [`load`] for readers and advisory checks: a bad config is no areas
/// plus the error, surfaced as `areas_error` (the `config_error`
/// pattern) — an advisory feature never blocks work.
pub fn load_or_error(pm_dir: &Path, key: &str) -> (Vec<Area>, Option<String>) {
    match load(pm_dir, key) {
        Ok(areas) => (areas, None),
        Err(e) => (vec![], Some(e.to_string())),
    }
}

/// One open lane: an issue whose worktree ref is still open.
#[derive(Clone, Debug)]
pub struct Lane {
    pub issue: String,
    pub project: String,
    pub side: Side,
    /// The lane's worker — the issue's `owner`.
    pub worker: Option<String>,
    /// The open `pr` ref, else the review loop's recorded PR.
    pub pr: Option<String>,
    /// A daemon dispatch record exists for this issue — the lane's pm,
    /// worktree and branch are what the dispatch recorded, not live
    /// frontmatter. An unbound lane's rows are never suppressed.
    pub bound: bool,
    /// The recorded lane's committed tip — what an ack pins to. `None`
    /// for an unbound lane: nothing a daemon saw can be pinned.
    pub head: Option<String>,
    /// The probed dir: the dispatch record's worktree when bound, else
    /// the open frontmatter ref (advisory only — never trusted for an
    /// ack or a pm).
    pub worktree: PathBuf,
    /// The rev the probe diffs: the recorded branch when bound, `HEAD`
    /// of the frontmatter worktree otherwise.
    pub probe_rev: String,
    pub planned: Vec<String>,
    pub changed: Vec<String>,
    /// Why `changed` could not be read (a missing checkout, a git error).
    pub changed_error: Option<String>,
}

impl Lane {
    /// `CAD-1 (worker w1, PR <url>)` — scrubbed: the ref values and
    /// alias are agent-writable and land in terminals and comments.
    pub fn label(&self) -> String {
        scrub(&format!(
            "{} (worker {}, PR {})",
            self.issue,
            self.worker.as_deref().unwrap_or("-"),
            self.pr.as_deref().unwrap_or("none yet")
        ))
    }

    /// Does this lane plan or change anything in `area`?
    pub fn in_area(&self, area: &Area) -> bool {
        self.planned.iter().any(|p| area.touches(p)) || self.changed.iter().any(|c| area.covers(c))
    }

    /// This lane's planned or changed paths that `glob` reaches.
    pub fn hits(&self, glob: &str) -> Vec<String> {
        self.planned
            .iter()
            .filter(|p| overlaps(glob, p))
            .chain(self.changed.iter().filter(|c| matches(glob, c)))
            .cloned()
            .collect()
    }

    /// Display form — every field that can carry agent-written bytes
    /// is scrubbed.
    pub fn to_json(&self) -> Value {
        let scrubbed = |xs: &[String]| xs.iter().map(|x| scrub(x)).collect::<Vec<_>>();
        json!({"issue": self.issue, "project": self.project,
               "worker": self.worker.as_deref().map(scrub),
               "pm": self.side.pm.as_deref().map(scrub),
               "bound": self.bound,
               "pr": self.pr.as_deref().map(scrub),
               "worktree": scrub(&self.worktree.display().to_string()),
               "planned": scrubbed(&self.planned), "changed": scrubbed(&self.changed),
               "changed_error": self.changed_error.as_deref().map(scrub)})
    }
}

/// What a lane probes: committed changed files and the tip an ack
/// pins to.
type Probe = (std::result::Result<Vec<String>, String>, Option<String>);

/// The open lanes among `issues` (not done/dropped, with an open
/// worktree ref), each probed for its committed changes and head.
/// Probes run on a bounded pool — at most [`LANE_GIT_WORKERS`] git
/// readers at once whatever the lane count — so a board render cannot
/// fan out a process per lane. `prs` maps an issue id to the review
/// loop's recorded PR URL.
///
/// `state_dir` holds the daemon's dispatch records: a bound lane's
/// `side.pm`, probed dir and probed branch all come from the record
/// ([`dispatches`]), never live frontmatter — `claim.by`, refs and
/// tracker history are agent-writable. An unbound lane keeps its
/// frontmatter worktree for the advisory probe only: `pm` stays empty,
/// `head` pins nothing, and its rows never suppress.
/// `parent`/`plan_epic` stay frontmatter — advisory by design.
pub fn open_lanes(
    state_dir: &Path,
    issues: &[&Issue],
    prs: &BTreeMap<String, String>,
) -> Vec<Lane> {
    let records = dispatches(state_dir);
    let mut lanes: Vec<Lane> = issues
        .iter()
        .filter(|i| !matches!(i.front.status.as_str(), "done" | "dropped"))
        .filter_map(|i| {
            let f = &i.front;
            let wt = f
                .refs
                .iter()
                .find(|r| r.kind == "worktree" && r.closed != Some(true))
                .and_then(|r| r.path.clone())?;
            let pr = f
                .refs
                .iter()
                .find(|r| r.kind == "pr" && r.closed != Some(true))
                .and_then(|r| r.url.clone().or_else(|| r.path.clone()))
                .or_else(|| prs.get(&f.id).cloned());
            // Planted frontmatter bypasses `issue set`'s check_path —
            // validate on load and drop what a write would refuse.
            let planned: Vec<String> = f
                .paths
                .iter()
                .filter(|p| check_path(p).is_ok())
                .cloned()
                .collect();
            let rec = records.get(&f.id);
            let bound = rec.is_some();
            let (dir, rev) = match rec {
                Some(r) => (
                    r["worktree"].as_str().unwrap_or_default().to_string(),
                    r["branch"].as_str().unwrap_or("HEAD").to_string(),
                ),
                None => (wt.clone(), "HEAD".to_string()),
            };
            let mut side = Side::of(f, None);
            side.pm = rec
                .and_then(|r| r["pm"].as_str())
                .filter(|p| !p.is_empty())
                .map(str::to_string);
            Some(Lane {
                issue: f.id.clone(),
                project: i.project.clone(),
                side,
                worker: f.owner.clone(),
                pr,
                bound,
                head: None,
                worktree: PathBuf::from(dir),
                planned,
                changed: vec![],
                changed_error: None,
                probe_rev: rev,
            })
        })
        .collect();
    let next = AtomicUsize::new(0);
    let probed: Mutex<Vec<(usize, Probe)>> = Mutex::new(Vec::new());
    std::thread::scope(|s| {
        for _ in 0..LANE_GIT_WORKERS.min(lanes.len()) {
            s.spawn(|| loop {
                let i = next.fetch_add(1, Ordering::Relaxed);
                let Some(lane) = lanes.get(i) else { break };
                let probe: Probe = (
                    changed_files(&lane.worktree, &lane.probe_rev),
                    lane.bound
                        .then(|| lane_head(&lane.worktree, &lane.probe_rev).ok())
                        .flatten(),
                );
                probed
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .push((i, probe));
            });
        }
    });
    for (i, (changed, head)) in probed.into_inner().unwrap_or_default() {
        let lane = &mut lanes[i];
        match changed {
            Ok(files) => lane.changed = files,
            Err(e) => lane.changed_error = Some(e),
        }
        lane.head = head;
    }
    lanes
}

/// `git -C <dir>` as a pure object read. The `-c` flags disarm what an
/// agent-controlled worktree config could otherwise make the board
/// run: fsmonitor and hooks are off, and no external diff driver is
/// consulted. Inherited `GIT_*` env is dropped so a caller's
/// environment cannot retarget the repo, its index or its objects.
fn git_line(dir: &Path, args: &[&str]) -> std::result::Result<String, String> {
    let out = crate::proc::run_bounded(
        Command::new("git")
            .args([
                "-c",
                "core.fsmonitor=",
                "-c",
                "core.hooksPath=/dev/null",
                "-c",
                "diff.external=",
                "-c",
                "diff.noprefix=false",
            ])
            .arg("-C")
            .arg(dir)
            .args(args)
            .env_remove("GIT_DIR")
            .env_remove("GIT_WORKTREE")
            .env_remove("GIT_INDEX_FILE")
            .env_remove("GIT_OBJECT_DIRECTORY")
            .env_remove("GIT_ALTERNATE_OBJECT_DIRECTORIES"),
        GIT_TIMEOUT,
    )
    .map_err(|e| format!("git {}: {e:?}", args.join(" ")))?;
    if !out.status.success() {
        return Err(format!(
            "git {} failed: {}",
            args.join(" "),
            String::from_utf8_lossy(&out.stderr).trim()
        ));
    }
    Ok(String::from_utf8_lossy(&out.stdout).trim().to_string())
}

/// A rev name a probe may be given — the dispatch record's branch or
/// `HEAD`. A leading `-` would read as a git option; recorded branches
/// passed `model::check_ref_value` already, but a record file is a
/// state-dir write an attacker at the operator's uid could still edit,
/// so the guard lives here too: a refused rev errors the probe, which
/// raises the row (fail loud).
fn check_rev(rev: &str) -> std::result::Result<&str, String> {
    if rev.is_empty() || rev.starts_with('-') {
        Err(format!("rev '{rev}' is not a usable ref"))
    } else {
        Ok(rev)
    }
}

/// The files a lane's branch changed against its base — the merge base
/// of `rev` with the repo's default branch (`origin/HEAD`, else
/// `origin/main`, else `main`, else `master`). `rev` is the dispatch
/// record's branch (or `HEAD` for an unbound lane's advisory probe) —
/// never a live worktree ref. Both diff sides are commits, so this
/// never hashes, stats or filters a worktree file: uncommitted and
/// untracked work is invisible, by design — the board warns on what a
/// lane has committed. Sorted, de-duplicated, capped at
/// [`CHANGED_MAX`].
pub fn changed_files(wt: &Path, rev: &str) -> std::result::Result<Vec<String>, String> {
    if !wt.is_dir() {
        return Err(format!("worktree {} is missing", wt.display()));
    }
    let rev = check_rev(rev)?;
    let base = git_line(wt, &["symbolic-ref", "--short", "refs/remotes/origin/HEAD"])
        .ok()
        .into_iter()
        .chain(["origin/main", "main", "master"].map(str::to_string))
        .find(|b| git_line(wt, &["rev-parse", "--verify", "--quiet", b]).is_ok())
        .ok_or_else(|| "no default branch to diff against".to_string())?;
    let mb = git_line(wt, &["merge-base", rev, &base])?;
    let text = git_line(wt, &["diff", "--name-only", "--no-renames", &mb, rev])?;
    let mut files: Vec<String> = text
        .lines()
        .filter(|l| !l.is_empty())
        .map(str::to_string)
        .collect();
    files.sort();
    files.dedup();
    files.truncate(CHANGED_MAX);
    Ok(files)
}

/// The tip of the lane's recorded branch — what an ack pins to so the
/// row re-raises when the lane commits again.
pub fn lane_head(wt: &Path, rev: &str) -> std::result::Result<String, String> {
    if !wt.is_dir() {
        return Err(format!("worktree {} is missing", wt.display()));
    }
    git_line(wt, &["rev-parse", "--verify", check_rev(rev)?])
}

/// Files named in warning text — scrubbed; `files` can carry planted
/// or quoted-from-git bytes.
fn named(files: &[String]) -> String {
    let mut out: Vec<String> = files.iter().take(NAMED_MAX).map(|f| scrub(f)).collect();
    if files.len() > NAMED_MAX {
        out.push("…".to_string());
    }
    out.join(", ")
}

/// The advisory warnings for starting `me` with `planned` paths against
/// the other open `lanes`: planned paths overlapping a lane's planned
/// or changed paths; an area owned by someone other than `me`'s side;
/// an area already holding `max_open_prs` open lanes. Pure — the caller
/// prints and records them; nothing is refused.
pub fn warnings(areas: &[Area], me: &Side, planned: &[String], lanes: &[Lane]) -> Vec<Value> {
    let others: Vec<&Lane> = lanes.iter().filter(|l| l.issue != me.issue).collect();
    let mut out = Vec::new();
    for area in areas {
        let mine: Vec<String> = planned
            .iter()
            .filter(|p| area.touches(p))
            .cloned()
            .collect();
        if mine.is_empty() {
            continue;
        }
        let open: Vec<&Lane> = others.iter().copied().filter(|l| l.in_area(area)).collect();
        let open_names = if open.is_empty() {
            "none".to_string()
        } else {
            open.iter()
                .map(|l| l.label())
                .collect::<Vec<_>>()
                .join("; ")
        };
        if !area.owned_by(me) {
            out.push(json!({
                "kind": "owned",
                "area": area.name,
                "owner": area.owner(),
                "lanes": open.iter().map(|l| l.issue.clone()).collect::<Vec<_>>(),
                "text": scrub(&format!(
                    "{} plans {} in area '{}' owned by {} — agree it with the owner; \
                     open lanes there: {open_names}",
                    me.issue, named(&mine), area.name, area.owner()
                )),
            }));
        }
        if let Some(max) = area.max_open_prs {
            if open.len() >= max as usize {
                out.push(json!({
                    "kind": "capacity",
                    "area": area.name,
                    "owner": area.owner(),
                    "max_open_prs": max,
                    "lanes": open.iter().map(|l| l.issue.clone()).collect::<Vec<_>>(),
                    "text": scrub(&format!(
                        "area '{}' (owner {}) is at capacity: {} open lane(s)/PR(s), \
                         max_open_prs {max} — {open_names}",
                        area.name, area.owner(), open.len()
                    )),
                }));
            }
        }
    }
    for lane in others {
        let mut hits: Vec<String> = planned.iter().flat_map(|p| lane.hits(p)).collect();
        hits.sort();
        hits.dedup();
        if hits.is_empty() {
            continue;
        }
        out.push(json!({
            "kind": "overlap",
            "lane": lane.issue,
            "worker": lane.worker.as_deref().map(scrub),
            "pr": lane.pr.as_deref().map(scrub),
            "paths": hits.iter().map(|h| scrub(h)).collect::<Vec<_>>(),
            "text": scrub(&format!(
                "{}'s planned paths overlap open lane {}: {}",
                me.issue, lane.label(), named(&hits)
            )),
        }));
    }
    out
}

/// The `leases` block `issue start` and `dispatch` return: the areas
/// the ticket's planned paths touch and the warnings. Every failure is
/// reported in the block, never raised — the start goes ahead.
pub fn check_start(
    pm_dir: &Path,
    state_dir: &Path,
    project: &str,
    front: &Front,
    requester: &str,
) -> Value {
    let (areas, config_error) = load_or_error(pm_dir, project);
    // Planted frontmatter bypasses `issue set`'s check_path — validate
    // on load; a path a write would refuse is dropped, not matched.
    let planned: Vec<String> = front
        .paths
        .iter()
        .filter(|p| check_path(p).is_ok())
        .cloned()
        .collect();
    let touched: Vec<Value> = areas
        .iter()
        .filter(|a| planned.iter().any(|p| a.touches(p)))
        .map(Area::to_json)
        .collect();
    let mut block = json!({
        "planned": planned,
        "areas": touched,
        "warnings": [],
        "config_error": config_error,
    });
    if planned.is_empty() {
        return block;
    }
    let issues = match crate::issue::board::load_all(pm_dir, Some(project)) {
        Ok(issues) => issues,
        Err(e) => {
            block["error"] = json!(format!("open lanes unreadable: {e}"));
            return block;
        }
    };
    let refs: Vec<&Issue> = issues.iter().filter(|i| i.front.id != front.id).collect();
    let lanes = open_lanes(state_dir, &refs, &BTreeMap::new());
    let me = Side::of(front, Some(requester));
    block["warnings"] = json!(warnings(&areas, &me, &planned, &lanes));
    block
}

/// The warning lines of a `leases` block — what the CLI prints and the
/// `lease` comment records. Scrubbed at the boundary: a warning's text
/// already is, but a planted `config_error` or a caller-built block
/// goes through the same filter.
pub fn warning_lines(block: &Value) -> Vec<String> {
    let mut out: Vec<String> = block["warnings"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|w| w["text"].as_str().map(scrub))
        .collect();
    if let Some(e) = block["config_error"].as_str() {
        out.push(scrub(&format!("{e} — area checks skipped")));
    }
    out
}

// ---- acks: daemon-owned, never a tracker file ----

/// `<state>/area_acks.json` — written only by the daemon's `area_ack`.
pub fn acks_path(state_dir: &Path) -> PathBuf {
    state_dir.join("area_acks.json")
}

/// The ack key for `issue` × `area`.
pub fn ack_key(issue: &str, area: &str) -> String {
    format!("{issue}/{area}")
}

/// Every recorded ack; an unreadable file is none — the rows stay up,
/// the fail-safe direction.
pub fn acks(state_dir: &Path) -> Map<String, Value> {
    std::fs::read_to_string(acks_path(state_dir))
        .ok()
        .and_then(|t| serde_json::from_str::<Value>(&t).ok())
        .and_then(|v| v.as_object().cloned())
        .unwrap_or_default()
}

static ACK_WRITER: Mutex<()> = Mutex::new(());

/// Record one ack (tmp + rename, writers serialized in-process).
pub fn record_ack(state_dir: &Path, key: &str, record: Value) -> Result<()> {
    let _guard = ACK_WRITER.lock().unwrap_or_else(|e| e.into_inner());
    let mut all = acks(state_dir);
    all.insert(key.to_string(), record);
    let path = acks_path(state_dir);
    let tmp = path.with_extension("json.tmp");
    std::fs::write(&tmp, serde_json::to_vec_pretty(&Value::Object(all))?)?;
    std::fs::rename(&tmp, &path)?;
    Ok(())
}

/// `cadence issue ack <ID> --area <name>` — the command a Needs-you row
/// names.
pub fn cmd_ack(issue: &str, area: &str) -> String {
    format!("cadence issue ack {issue} --area {area}")
}

// ---- dispatch records: daemon-owned, never a tracker file ----

/// `<state>/dispatches.json` — what the daemon saw when a lane was
/// dispatched: the caller-derived `pm`, the worktree and branch the
/// dispatch bound, and the kickoff message id. Written only by the
/// `dispatch_record` RPC and `master_dispatch` — tracker data
/// (`claim.by`, refs, commit trailers, comments) is agent-writable and
/// binds nothing here.
pub fn dispatches_path(state_dir: &Path) -> PathBuf {
    state_dir.join("dispatches.json")
}

/// Every recorded dispatch, `{issue: {pm, worktree, branch, message,
/// at}}`; an unreadable file is none — every lane reads unbound, the
/// fail-safe direction.
pub fn dispatches(state_dir: &Path) -> Map<String, Value> {
    std::fs::read_to_string(dispatches_path(state_dir))
        .ok()
        .and_then(|t| serde_json::from_str::<Value>(&t).ok())
        .and_then(|v| v.as_object().cloned())
        .unwrap_or_default()
}

static DISPATCH_WRITER: Mutex<()> = Mutex::new(());

/// Record one dispatch (tmp + rename, writers serialized in-process).
///
/// One record per issue — a re-dispatch replaces it, but only under the
/// same PM or with `replace_other_pm`: a record another PM's dispatch
/// wrote is that PM's binding, and overwriting it is refused. The
/// `dispatch_record` RPC passes `replace_other_pm` for the proven
/// operator only; the daemon's own `master_dispatch` always may (its
/// record is the daemon's own dispatch). Everything else — any agent —
/// may only replace what it dispatched itself.
pub fn record_dispatch(
    state_dir: &Path,
    issue: &str,
    record: Value,
    replace_other_pm: bool,
) -> Result<()> {
    let _guard = DISPATCH_WRITER.lock().unwrap_or_else(|e| e.into_inner());
    let mut all = dispatches(state_dir);
    if let Some(old) = all.get(issue) {
        let old_pm = old["pm"].as_str().unwrap_or_default();
        let new_pm = record["pm"].as_str().unwrap_or_default();
        if old_pm != new_pm && !replace_other_pm {
            return Err(Error::rejected(format!(
                "dispatch record: {issue}'s record was written by '{old_pm}' — \
                 only that PM or the operator may replace it; a re-dispatch by \
                 '{new_pm}' cannot overwrite it"
            )));
        }
    }
    all.insert(issue.to_string(), record);
    let path = dispatches_path(state_dir);
    let tmp = path.with_extension("json.tmp");
    std::fs::write(&tmp, serde_json::to_vec_pretty(&Value::Object(all))?)?;
    std::fs::rename(&tmp, &path)?;
    Ok(())
}

/// One lane × owned-area pair that needs the owner's ack: the lane has
/// a PR and changed files in an area owned by someone else, and nobody
/// with the right has acked it.
#[derive(Clone, Debug)]
pub struct AckNeed {
    pub issue: String,
    pub project: String,
    pub area: Area,
    pub files: Vec<String>,
    pub pr: Option<String>,
    pub worker: Option<String>,
}

/// The ack rows for `lanes` of one project. `has_pr` answers whether a
/// lane has a PR beyond its own record (an open PR branch on GitHub).
///
/// An ack suppresses the row only while the lane's head is still the
/// commit the ack pinned: a lane that commits again after the ack —
/// touching the area or not — re-raises it, so a fresh change gets a
/// fresh look. Acks recorded without a `head` (pre-pinning records)
/// suppress nothing; the row stays up, the fail-safe direction.
///
/// A lane whose changed files cannot be *known* — no daemon dispatch
/// record (unbound), or the recorded lane unreadable — raises its row
/// instead of passing on an empty diff: unknown means needs-ack, never
/// empty-and-silent. The row names planned files as its evidence then.
pub fn ack_needs(
    areas: &[Area],
    lanes: &[Lane],
    acks: &Map<String, Value>,
    has_pr: impl Fn(&Lane) -> bool,
) -> Vec<AckNeed> {
    let mut out = Vec::new();
    for lane in lanes {
        if lane.pr.is_none() && !has_pr(lane) {
            continue;
        }
        for area in areas {
            if area.owned_by(&lane.side) {
                continue;
            }
            let unknown = !lane.bound || lane.changed_error.is_some();
            let mut files: Vec<String> = lane
                .changed
                .iter()
                .chain(unknown.then(|| lane.planned.iter()).into_iter().flatten())
                .filter(|c| area.covers(c))
                .map(|c| scrub(c))
                .collect();
            files.sort();
            files.dedup();
            if files.is_empty() && unknown {
                files.push("(changed files unknown)".to_string());
            }
            let acked = lane.bound
                && acks
                    .get(&ack_key(&lane.issue, &area.name))
                    .is_some_and(|a| {
                        lane.head
                            .as_deref()
                            .is_some_and(|h| a["head"].as_str() == Some(h))
                    });
            if files.is_empty() || acked {
                continue;
            }
            out.push(AckNeed {
                issue: lane.issue.clone(),
                project: lane.project.clone(),
                area: area.clone(),
                files,
                pr: lane.pr.clone(),
                worker: lane.worker.clone(),
            });
        }
    }
    out
}

impl AckNeed {
    pub fn title(&self) -> String {
        scrub(&format!(
            "{} changes area '{}' owned by {} — needs the owner's ack ({})",
            self.issue,
            self.area.name,
            self.area.owner(),
            named(&self.files)
        ))
    }
}

/// The board overlay for one project: each open lane with the areas it
/// plans or changes and the other lanes it overlaps.
pub fn overlay(areas: &[Area], lanes: &[Lane]) -> Vec<Value> {
    lanes
        .iter()
        .map(|l| {
            let in_areas: Vec<&str> = areas
                .iter()
                .filter(|a| l.in_area(a))
                .map(|a| a.name.as_str())
                .collect();
            let mine: Vec<&String> = l.planned.iter().chain(l.changed.iter()).collect();
            let overlaps_with: Vec<&str> = lanes
                .iter()
                .filter(|o| o.issue != l.issue)
                .filter(|o| mine.iter().any(|p| !o.hits(p).is_empty()))
                .map(|o| o.issue.as_str())
                .collect();
            json!({
                "issue": l.issue,
                "worker": l.worker.as_deref().map(scrub),
                "pm": l.side.pm.as_deref().map(scrub),
                "bound": l.bound,
                "worktree": scrub(&l.worktree.display().to_string()),
                "pr": l.pr.as_deref().map(scrub),
                "planned": l.planned.iter().map(|p| scrub(p)).collect::<Vec<_>>(),
                "changed_count": l.changed.len(),
                "changed_error": l.changed_error.as_deref().map(scrub),
                "areas": in_areas,
                "overlaps": overlaps_with,
            })
        })
        .collect()
}

#[cfg(test)]
mod tests;
