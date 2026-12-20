//! The board's read model (CAD-325) — what `/api/issues`, `/api/agents`,
//! `/api/overview` and `/api/stream` answer from instead of re-reading
//! the tracker and fanning out daemon RPCs on every request.
//!
//! - **Tracker**: every issue folder is parsed once and kept with a
//!   stamp — `(inode, size, mtime)` of `issue.md` and of each comment and
//!   artifact. A read uses a metadata scan started after it arrived at
//!   the tracker, sharing one only with readers that were already waiting.
//!   Only folders whose stamps moved are re-parsed, so a completed tracker
//!   write still shows on the next read. Views are cached per tracker
//!   generation, notes-dir stamp and job state.
//! - **Daemon**: one `agent_list` (with the per-agent board slice) and one
//!   `job_list` (with each job's tasks) make a snapshot. While a board
//!   stream is open, one shared watcher refreshes it every second and
//!   reads are served from it; with no stream open a read fetches it.
//! - **Overview**: built from the indexed views, the last daemon probe
//!   pass and the status/claim line times cached per tracker HEAD
//!   (`issue::line_times`, CAD-403). A tracker change rebuilds it on the
//!   next read; a time-stale one is served while a background pass
//!   refreshes it.
//! - **Stream**: one watcher per board, not one per connection, emits
//!   the legacy `issues|jobs|agents|monitoring` frames unchanged plus
//!   entity diffs — `issue`, `agent` and `plan` upserts and deletes
//!   keyed by id — so a client can patch its cache instead of refetching.
//!
//! Nothing here writes: tracker writes still go through `issue::write`,
//! daemon writes through their RPCs.

use std::cell::OnceCell;
use std::collections::hash_map::DefaultHasher;
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::hash::{Hash, Hasher};
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::{Arc, Condvar, LazyLock, Mutex, MutexGuard};
use std::time::{Duration, Instant, SystemTime};

use cadence_core::board_api::{
    AgentsPayload, AgentsResponse, CardAgent, DaemonReach, Freshness, IssueListItem,
};
use serde_json::{json, Value};

use super::{agents_payload_typed, board_job_list, dir_mtime, event_resources, value_fp};
use crate::client;
use crate::issue::{board, model, plan, project, work, write as issue_write, Pm};
use crate::overview;

/// The shared stream watcher's poll period.
const WATCH_EVERY: Duration = Duration::from_secs(1);
/// Turn changes leave headroom for the HTTP read and render after the push;
/// unrelated tracker/agent work retains WATCH_EVERY.
const MASTER_WATCH_EVERY: Duration = Duration::from_millis(250);
/// While the watcher runs, reads serve its last kept daemon snapshot
/// whatever its age (`snapshot_age_secs` says how old) — the watcher's
/// next fetch replaces it, and a read never waits on a slow fetch. Past
/// this age a read joins or starts a fetch instead, so an unreachable
/// watcher cannot leave reads on data from long ago.
const DAEMON_MAX_STALE: Duration = Duration::from_secs(120);
/// A served snapshot this old reports `stale: true` beside its age.
const SNAPSHOT_STALE: Duration = Duration::from_secs(10);
/// An overview this young is served without a rebuild; an older one is
/// served while a background pass refreshes it.
const OVERVIEW_FRESH: Duration = Duration::from_secs(2);
/// The oldest overview ever served: past it a read builds synchronously.
/// A tracker-only rebuild reuses a daemon pass at most this old too.
const OVERVIEW_MAX_AGE: Duration = Duration::from_secs(10);
/// The watcher refreshes the overview on daemon changes only while
/// someone read it this recently.
const OVERVIEW_WANTED: Duration = Duration::from_secs(60);

/// `(state dir, PM dir)` → that board's model.
type Models = HashMap<(PathBuf, PathBuf), Arc<Model>>;

/// id → (diff fingerprint, the entity as a client renders it).
type Entities = HashMap<String, (u64, Value)>;

static MODELS: LazyLock<Mutex<Models>> = LazyLock::new(|| Mutex::new(HashMap::new()));

/// How one daemon snapshot is fetched. The board uses [`fetch_daemon`];
/// tests substitute a counting fake.
type Fetch = Box<dyn Fn(&Path) -> DaemonSnap + Send + Sync>;

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

/// The model for one board — one per `(state dir, PM dir)`, so every
/// request thread and stream of a server shares it.
pub(super) fn get(state_dir: &Path, pm_dir: &Path) -> Arc<Model> {
    lock(&MODELS)
        .entry((state_dir.to_path_buf(), pm_dir.to_path_buf()))
        .or_insert_with(|| Arc::new(Model::new(state_dir, pm_dir, Box::new(fetch_daemon))))
        .clone()
}

pub(super) struct Model {
    state_dir: PathBuf,
    pm_dir: PathBuf,
    tracker: Mutex<Tracker>,
    daemon: Mutex<DaemonSlot>,
    fetch: Fetch,
    overview: Mutex<OverviewState>,
    hub: Mutex<Hub>,
    /// When the daemon side last moved — a change the watcher saw, or a
    /// write through this board. Nothing read before it is served again.
    changed_at: Mutex<Option<Instant>>,
    /// One overview build at a time; other readers wait for its result.
    build_lock: Mutex<()>,
    overview_builds: AtomicU64,
    /// The builds a read ran itself — the cache missed. Waiting on an
    /// in-flight background rebuild is not counted: that is a fresh
    /// build, not a cache miss, and p95 covers the latency. Background
    /// refreshes are not counted here either: they scale with wall time.
    request_builds: AtomicU64,
    /// Issue folders [`board::load_all`] parsed on the watcher thread.
    /// The incremental `parses` counter does not see that scan.
    collection_parses: AtomicU64,
    /// Daemon fetches started, and callers that waited on one in flight
    /// instead of starting their own (CAD-1221).
    daemon_builds: AtomicU64,
    daemon_joins: AtomicU64,
}

/// Runs its closure on drop — resets a flag even when a panic unwinds.
struct OnDrop<F: FnMut()>(F);

impl<F: FnMut()> Drop for OnDrop<F> {
    fn drop(&mut self) {
        (self.0)()
    }
}

impl Model {
    fn new(state_dir: &Path, pm_dir: &Path, fetch: Fetch) -> Self {
        Model {
            state_dir: state_dir.to_path_buf(),
            pm_dir: pm_dir.to_path_buf(),
            tracker: Mutex::default(),
            daemon: Mutex::default(),
            fetch,
            overview: Mutex::default(),
            hub: Mutex::default(),
            changed_at: Mutex::default(),
            build_lock: Mutex::default(),
            overview_builds: AtomicU64::new(0),
            request_builds: AtomicU64::new(0),
            collection_parses: AtomicU64::new(0),
            daemon_builds: AtomicU64::new(0),
            daemon_joins: AtomicU64::new(0),
        }
    }
}

// ---------- tracker index ----------

/// One issue folder: its stamp and what it parsed to (`None` for a
/// folder `load_issue` refuses — skipped, like `load_all` does).
struct Entry {
    stamp: u64,
    loaded: Option<(board::Issue, String)>,
    // The issue is immutable until refresh replaces the entire stamped entry.
    overview_fp: OnceCell<u64>,
}

impl Entry {
    fn overview_fp(&self) -> u64 {
        *self.overview_fp.get_or_init(|| {
            self.loaded
                .as_ref()
                .map_or(0, |(issue, _)| overview_issue_fp(issue))
        })
    }
}

#[derive(Clone, PartialEq, Eq, Hash)]
struct ViewsKey {
    project: Option<String>,
    readable: Option<BTreeSet<String>>,
    gen: u64,
    notes: u64,
    /// `None` — derived without job state (the overview's view).
    jobs: Option<u64>,
}

#[derive(Default)]
struct Tracker {
    /// `project/id` → entry.
    entries: HashMap<String, Entry>,
    /// Start of the last completed metadata scan, independent of `gen`.
    scan_started: Option<Instant>,
    /// Bumped whenever any folder was added, removed or re-parsed.
    gen: u64,
    views: HashMap<ViewsKey, Arc<Vec<board::View>>>,
    revs: Option<(u64, Arc<HashMap<String, String>>)>,
    /// Folders parsed since the model was made — the index's cost meter.
    parses: u64,
}

fn hash_meta(path: &Path, h: &mut DefaultHasher) {
    match path.symlink_metadata() {
        Ok(m) => (
            m.ino(),
            m.len(),
            m.mtime(),
            m.mtime_nsec(),
            m.file_type().is_symlink(),
        )
            .hash(h),
        Err(_) => 0u8.hash(h),
    }
}

/// Everything under `dir` that changes how its entries read — names,
/// inodes, sizes and mtimes, in name order.
fn hash_dir(dir: &Path, h: &mut DefaultHasher) {
    hash_meta(dir, h);
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    let mut names: Vec<_> = entries.flatten().map(|e| e.file_name()).collect();
    names.sort();
    for name in names {
        name.hash(h);
        hash_meta(&dir.join(&name), h);
    }
}

/// An issue folder's stamp: `issue.md`, `comments/` and `artifacts/` —
/// the three things [`board::load_issue`] reads. The shared entity diff and a
/// reader's own card diff use the same stamp, so a body/comment/artifact edit
/// that leaves the card text unchanged still moves it.
pub(super) fn folder_stamp(dir: &Path) -> u64 {
    let mut h = DefaultHasher::new();
    hash_meta(&dir.join("issue.md"), &mut h);
    hash_dir(&dir.join("comments"), &mut h);
    hash_dir(&dir.join("artifacts"), &mut h);
    h.finish()
}

/// The tracker repo's `HEAD` stamp — `.git/HEAD`, the ref it names and
/// `packed-refs`, stat'd (and `HEAD` read): a commit, reset or pull moves
/// it without touching the issue folders, and the overview's git clocks
/// and `tracker_behind` row depend on it.
fn head_stamp(pm_dir: &Path) -> u64 {
    let git = pm_dir.join(".git");
    let mut h = DefaultHasher::new();
    let head = std::fs::read_to_string(git.join("HEAD")).unwrap_or_default();
    head.hash(&mut h);
    if let Some(name) = head.trim().strip_prefix("ref: ") {
        hash_meta(&git.join(name), &mut h);
    }
    hash_meta(&git.join("packed-refs"), &mut h);
    h.finish()
}

/// Issue counts per project key from entries the tracker already parsed.
fn project_counts(tracker: &Tracker) -> HashMap<String, usize> {
    let mut counts = HashMap::new();
    for entry in tracker.entries.values() {
        if let Some((issue, _)) = &entry.loaded {
            *counts.entry(issue.project.clone()).or_default() += 1;
        }
    }
    counts
}

/// A proposed plan and an intake row both render the issue title.
/// Every other title is entity-patch data, not an aggregate input.
fn overview_renders_title(front: &model::Front) -> bool {
    let proposed = front.plan.as_ref().is_some_and(|p| p.state == "proposed");
    let intake = front.status == "backlog" && front.tags.iter().any(|t| t == "intake");
    proposed || intake
}

fn overview_issue_fp(issue: &board::Issue) -> u64 {
    let mut front = issue.front.clone();
    if !overview_renders_title(&front) {
        front.title.clear();
    }
    let comments: Vec<Value> = issue
        .comments
        .iter()
        .map(|c| {
            json!({
                "name": c.name,
                "author": c.front.author,
                "at": c.front.at,
                "kind": c.front.kind,
                "body": c.body,
            })
        })
        .collect();
    value_fp(&json!({
        "project": issue.project,
        "front": front,
        "body": issue.body,
        "comments": comments,
        "artifacts": issue.artifacts,
    }))
}

/// Files beside issue folders — `PROJECT.md`, project config — whose
/// mtime can change the overview without a folder re-parse.
fn project_side_stamp(pm_dir: &Path) -> u64 {
    let mut h = DefaultHasher::new();
    hash_meta(&pm_dir.join("pm.yaml"), &mut h);
    for project in project::list(pm_dir).unwrap_or_default() {
        project.key.hash(&mut h);
        let dir = pm_dir.join(&project.key);
        let Ok(entries) = std::fs::read_dir(&dir) else {
            continue;
        };
        let mut names: Vec<_> = entries.flatten().map(|e| e.file_name()).collect();
        names.sort();
        for name in names {
            let path = dir.join(&name);
            if model::valid_id(&name.to_string_lossy()) && path.is_dir() {
                continue;
            }
            name.hash(&mut h);
            hash_meta(&path, &mut h);
            if path.is_dir() {
                hash_dir(&path, &mut h);
            }
        }
    }
    h.finish()
}

/// Upstream refs only. A local `issue set` commit moves `HEAD` and the
/// branch ref; it does not move `refs/remotes`, which is what the
/// overview's behind-count row follows.
fn upstream_stamp(pm_dir: &Path) -> u64 {
    let git = pm_dir.join(".git");
    let mut h = DefaultHasher::new();
    hash_dir(&git.join("refs").join("remotes"), &mut h);
    hash_meta(&git.join("packed-refs"), &mut h);
    h.finish()
}

/// Everything already loaded that can change the rendered overview.
/// `delivery` is the CI observation stamp: it moves the overview
/// without an issue edit, so a title-only skip must not hide it.
fn overview_inputs_fp(pm: &Pm, tracker: &Tracker, delivery: u64) -> u64 {
    let mut parts: Vec<(String, u64)> = tracker
        .entries
        .iter()
        .map(|(key, entry)| (key.clone(), entry.overview_fp()))
        .collect();
    parts.sort();
    let mut h = DefaultHasher::new();
    notes_stamp(&pm.config.notes_dir()).hash(&mut h);
    project_side_stamp(&pm.dir).hash(&mut h);
    upstream_stamp(&pm.dir).hash(&mut h);
    delivery.hash(&mut h);
    parts.hash(&mut h);
    h.finish()
}

/// The notes dir's stamp — derived statuses read the tagged notes.
fn notes_stamp(dir: &Path) -> u64 {
    let mut h = DefaultHasher::new();
    dir.hash(&mut h);
    hash_dir(dir, &mut h);
    h.finish()
}

impl Tracker {
    /// Re-stamp every issue folder and re-parse those that moved, unless
    /// a completed scan already covered this request.
    fn refresh(&mut self, pm_dir: &Path, requested_at: Instant) {
        if self
            .scan_started
            .is_some_and(|started| requested_at < started)
        {
            return;
        }
        // Publish the start only after the whole scan completes. If it
        // unwinds, the next reader must refresh rather than reusing it.
        self.scan_started = None;
        let started = Instant::now();
        let mut seen = HashSet::new();
        let mut changed = false;
        for p in project::list(pm_dir).unwrap_or_default() {
            let dir = pm_dir.join(&p.key);
            if !board::is_real_dir(&dir) {
                continue;
            }
            let Ok(entries) = std::fs::read_dir(&dir) else {
                continue;
            };
            for entry in entries.flatten() {
                let id = entry.file_name().to_string_lossy().to_string();
                // file_type() is lstat-style: a symlinked folder is skipped.
                let is_dir = entry.file_type().map(|t| t.is_dir()).unwrap_or(false);
                if !model::valid_id(&id) || !is_dir {
                    continue;
                }
                let key = format!("{}/{id}", p.key);
                // Stamp first, then parse: a write racing the parse moves
                // the stamp again, so the next read re-parses it.
                let stamp = folder_stamp(&entry.path());
                seen.insert(key.clone());
                if self.entries.get(&key).is_some_and(|e| e.stamp == stamp) {
                    continue;
                }
                self.parses += 1;
                let loaded = board::load_issue(pm_dir, &p.key, &id).ok().map(|issue| {
                    let rev = issue_write::issue_rev(&issue.dir).unwrap_or_default();
                    (issue, rev)
                });
                self.entries.insert(
                    key,
                    Entry {
                        stamp,
                        loaded,
                        overview_fp: OnceCell::new(),
                    },
                );
                changed = true;
            }
        }
        let before = self.entries.len();
        self.entries.retain(|k, _| seen.contains(k));
        if changed || self.entries.len() != before {
            self.gen += 1;
            self.views.clear();
            self.revs = None;
        }
        #[cfg(test)]
        tests::pause_tracker(tests::TrackerPoint::AfterWalk);
        self.scan_started = Some(started);
    }

    /// The loaded issues, `load_all` order, optionally one project's.
    fn issues(
        &self,
        project: Option<&str>,
        readable: Option<&BTreeSet<String>>,
    ) -> Vec<board::Issue> {
        let mut visible_ids = HashSet::new();
        let mut issues: Vec<board::Issue> = self
            .entries
            .values()
            .filter_map(|e| e.loaded.as_ref())
            .filter(|(i, _)| project.is_none_or(|p| i.project == p))
            .filter(|(i, _)| readable.is_none_or(|keys| keys.contains(&i.project)))
            .map(|(i, _)| {
                if readable.is_some() {
                    visible_ids.insert(i.front.id.as_str());
                }
                i.clone()
            })
            .collect();
        if readable.is_some() {
            // A readable row is not permission to reveal its hidden relationship targets.
            // Remove those targets before readiness, inverse links and roll-ups derive.
            for issue in &mut issues {
                let front = &mut issue.front;
                for target in [&mut front.parent, &mut front.duplicate_of] {
                    if target
                        .as_ref()
                        .is_some_and(|id| !visible_ids.contains(id.as_str()))
                    {
                        *target = None;
                    }
                }
                front
                    .blocked_by
                    .retain(|id| visible_ids.contains(id.as_str()));
                front.relates.retain(|id| visible_ids.contains(id.as_str()));
            }
        }
        issues.sort_by_key(|i| board::natural_key(&i.front.id));
        issues
    }

    fn views(
        &mut self,
        pm: &Pm,
        project: Option<&str>,
        jobs: Option<(&board::JobOutcomes, u64)>,
        readable: Option<&BTreeSet<String>>,
    ) -> (u64, Arc<Vec<board::View>>) {
        let notes_dir = pm.config.notes_dir();
        let key = ViewsKey {
            project: project.map(str::to_string),
            readable: readable.cloned(),
            gen: self.gen,
            notes: notes_stamp(&notes_dir),
            jobs: jobs.map(|(_, fp)| fp),
        };
        let mut h = DefaultHasher::new();
        key.hash(&mut h);
        let fp = h.finish();
        if let Some(views) = self.views.get(&key) {
            return (fp, views.clone());
        }
        let issues = self.issues(project, readable);
        let views = Arc::new(match jobs {
            Some((outcomes, _)) => board::views_with_jobs(&notes_dir, issues, outcomes),
            // A project-scoped reply without job proof cannot assert readiness.
            None if readable.is_some() => board::views_with_job_state(
                &notes_dir,
                issues,
                &board::JobState::Unavailable("no reader-scoped job proof".into()),
            ),
            None => board::views(&notes_dir, issues),
        });
        // Keys of an older generation or notes stamp never hit again.
        self.views
            .retain(|k, _| k.gen == key.gen && k.notes == key.notes);
        self.views.insert(key, views.clone());
        (fp, views)
    }

    /// id → `issue.md` rev, for the cards' `rev` token.
    fn revs(&mut self) -> Arc<HashMap<String, String>> {
        if let Some((gen, revs)) = &self.revs {
            if *gen == self.gen {
                return revs.clone();
            }
        }
        let revs: Arc<HashMap<String, String>> = Arc::new(
            self.entries
                .values()
                .filter_map(|e| e.loaded.as_ref())
                .map(|(i, rev)| (i.front.id.clone(), rev.clone()))
                .collect(),
        );
        self.revs = Some((self.gen, revs.clone()));
        revs
    }
}

/// The derived tracker plus the daemon's per-issue agent strip — what the
/// issue routes render cards, drawers and epics from.
pub(super) struct BoardRead {
    pub views: Arc<Vec<board::View>>,
    revs: Arc<HashMap<String, String>>,
    pub by_issue: BTreeMap<String, Vec<CardAgent>>,
    /// CAD-405 gate approvals, read with the daemon snapshot.
    pub approvals: Arc<work::Approvals>,
    /// Age, staleness and refresh error of the daemon snapshot behind
    /// this read — the same keys `/api/agents` and the stream carry.
    pub freshness: Freshness,
    pm_dir: PathBuf,
}

impl BoardRead {
    pub fn by_id(&self) -> HashMap<String, &board::View> {
        self.views
            .iter()
            .map(|v| (v.issue.front.id.clone(), v))
            .collect()
    }

    /// The CAD-405 work context the cards and drawers render from.
    pub fn ctx<'a>(&self, by_id: &'a HashMap<String, &'a board::View>) -> work::Ctx<'a> {
        work::Ctx::new(
            &self.pm_dir,
            by_id,
            crate::issue::time::now_epoch(),
            &self.approvals,
        )
    }

    /// The `/api/issues` card: `work::card_json` with the indexed rev and
    /// the issue's agent strip.
    pub fn card_item(&self, ctx: &work::Ctx, v: &board::View) -> IssueListItem {
        let id = &v.issue.front.id;
        let rev =
            self.revs.get(id).cloned().unwrap_or_else(|| {
                crate::issue::write::issue_rev(&v.issue.dir).unwrap_or_default()
            });
        IssueListItem {
            card: board::card_rev(v, &rev),
            work: work::item_block(ctx, v),
            agents: self.by_issue.get(id).cloned(),
        }
    }

    pub fn card(&self, ctx: &work::Ctx, v: &board::View) -> Value {
        serde_json::to_value(self.card_item(ctx, v)).expect("issue card serializes")
    }
}

// ---------- daemon snapshot ----------

/// The daemon side of a model: the kept snapshot and the fetch running
/// now, if any. Held only for a field swap, never across an RPC.
#[derive(Default)]
struct DaemonSlot {
    /// The last snapshot kept. Always fetched after the last change mark:
    /// an invalidation clears it, and a fetch that started before the mark
    /// is never kept.
    kept: Option<Arc<DaemonSnap>>,
    /// The fetch in flight. Callers that need a snapshot join it while it
    /// started after the last change mark.
    building: Option<Arc<Build>>,
    /// The last fetch failed (and left `kept` alone, or had nothing kept).
    refresh_failed: bool,
    /// ...and it was `agent_list` that failed: the daemon is unreachable.
    daemon_down: bool,
}

/// One daemon fetch shared by its callers. Ends `Done` with the snapshot,
/// or `Abandoned` when its builder unwound, so waiters retry.
struct Build {
    started: Instant,
    outcome: Mutex<Outcome>,
    finished: Condvar,
}

enum Outcome {
    Running,
    Done(Arc<DaemonSnap>),
    Abandoned,
}

impl Build {
    fn new() -> Self {
        Build {
            started: Instant::now(),
            outcome: Mutex::new(Outcome::Running),
            finished: Condvar::new(),
        }
    }

    /// Waits for the fetch to end. `None` when its builder abandoned it.
    fn wait(&self) -> Option<Arc<DaemonSnap>> {
        let mut outcome = lock(&self.outcome);
        loop {
            match &*outcome {
                Outcome::Running => {
                    outcome = self
                        .finished
                        .wait(outcome)
                        .unwrap_or_else(|e| e.into_inner());
                }
                Outcome::Done(snap) => return Some(snap.clone()),
                Outcome::Abandoned => return None,
            }
        }
    }

    fn end(&self, outcome: Outcome) {
        *lock(&self.outcome) = outcome;
        self.finished.notify_all();
    }
}

/// Ends a fetch that unwinds before [`Model::fetch_shared`] completes it:
/// waiters wake to retry, and the slot forgets the build.
struct BuildGuard<'a> {
    model: &'a Model,
    build: Arc<Build>,
    done: bool,
}

impl Drop for BuildGuard<'_> {
    fn drop(&mut self) {
        if self.done {
            return;
        }
        {
            let mut slot = lock(&self.model.daemon);
            if slot
                .building
                .as_ref()
                .is_some_and(|b| Arc::ptr_eq(b, &self.build))
            {
                slot.building = None;
            }
        }
        self.build.end(Outcome::Abandoned);
    }
}

pub(super) struct DaemonSnap {
    /// When the fetch started. The data is at least this old, and a
    /// slower, older fetch never replaces a newer one.
    at: Instant,
    outcomes: board::JobOutcomes,
    /// `None` when `job_list` failed.
    jobs_fp: Option<u64>,
    agents: AgentsPayload,
    /// `None` when `agent_list` failed.
    agents_fp: Option<u64>,
    approvals: Arc<work::Approvals>,
    /// `agent_list` or `job_list` failed: the agents are an "unreachable"
    /// stand-in, never served in place of a good snapshot.
    failed: bool,
    /// `agent_list` itself failed: `agents` says `unreachable`.
    agents_down: bool,
}

/// Fields of an `agent_list` row (and of the board's agent row) that the
/// daemon computes from "now" and so move every second on their own — a
/// running turn's `silent_secs`, a silent end's `ended_secs`, the
/// awaiting-report clock, a mailbox's backlog age (`inbox`, beside the
/// absolute `oldest_created_at` that still moves on a new or drained
/// backlog), its health block's idle and unread ages and the warning
/// text that quotes them. They stay in what is served (the
/// overview's age cap bounds them); they are left out of the change
/// fingerprints, which would otherwise mark a change every tick while an
/// agent runs and keep the overview cache from ever serving. Job and
/// monitor rows carry no such field: their times are absolute stamps.
const TICKING: &[(&str, &[&str])] = &[
    // `oldest_unread_age_secs` on a board inbox row (CAD-480) is the
    // same clock-derived age `inbox.oldest_age_secs` carries.
    ("", &["silent_secs", "ended_secs", "oldest_unread_age_secs"]),
    ("awaiting_report", &["since_secs", "remaining_secs"]),
    ("inbox", &["oldest_age_secs"]),
    (
        "inbox_health",
        &["idle_secs", "oldest_unread_age_secs", "warning"],
    ),
];

/// An agent row without its [`TICKING`] fields — what a change is.
fn stable_row(row: &Value) -> Value {
    let mut row = row.clone();
    for (block, keys) in TICKING {
        let target = if block.is_empty() {
            Some(&mut row)
        } else {
            row.get_mut(*block)
        };
        if let Some(obj) = target.and_then(Value::as_object_mut) {
            for key in *keys {
                obj.remove(*key);
            }
        }
    }
    row
}

/// The fingerprint of a list of agent rows, ticking fields left out.
fn rows_fp(rows: &Value) -> Value {
    Value::Array(
        rows.as_array()
            .map(|rows| rows.iter().map(stable_row).collect())
            .unwrap_or_default(),
    )
}

/// Two RPCs against a CAD-325 daemon: `job_list` with task rows (job
/// outcomes and task bindings) and `agent_list` with each actor's board
/// slice. An older daemon still answers — through the per-job and
/// per-agent fallbacks in [`agents_payload_typed`].
///
/// The three calls run concurrently: each daemon connection can wait up
/// to one 50 ms accept poll before it is served, so in sequence they
/// cost that wait three times over.
fn fetch_daemon(state_dir: &Path) -> DaemonSnap {
    let at = Instant::now();
    let (jobs, list, approvals) = std::thread::scope(|s| {
        let jobs = s.spawn(|| board_job_list(state_dir));
        let list = s.spawn(|| client::rpc(state_dir, "agent_list", json!({"board": true})).ok());
        let approvals = s.spawn(|| work::fetch_approvals(state_dir));
        (
            jobs.join().unwrap_or_default(),
            list.join().unwrap_or_default(),
            approvals.join().unwrap_or_default(),
        )
    });
    let agents_down = list.is_none();
    let failed = agents_down || jobs.is_none();
    let agents = agents_payload_typed(state_dir, list.as_ref(), jobs.as_ref());
    let agents_fp = list.map(|l| {
        let rows = serde_json::to_value(&agents.agents).expect("agent rows serialize");
        value_fp(&json!([
            rows_fp(&l["agents"]),
            rows_fp(&rows),
            &agents.profiles
        ]))
    });
    let outcomes = jobs
        .as_ref()
        .map(|l| board::outcomes_from_jobs(l["jobs"].as_array().map(Vec::as_slice).unwrap_or(&[])))
        .unwrap_or_default();
    DaemonSnap {
        at,
        outcomes,
        jobs_fp: jobs.as_ref().map(value_fp),
        agents,
        agents_fp,
        approvals: Arc::new(approvals),
        failed,
        agents_down,
    }
}

// ---------- overview ----------

#[derive(Default)]
struct OverviewState {
    /// The last build: value, when its inputs were read, its tracker key.
    value: Option<(Value, Instant, u64)>,
    /// The last daemon pass and when it started.
    sources: Option<(Arc<overview::DaemonSources>, Instant)>,
    building: bool,
    wanted: Option<Instant>,
    /// Fingerprint of tracker fields that can change the rendered
    /// overview. An ordinary title edit leaves it unchanged, so the
    /// watcher can reuse the cached aggregate without rebuilding.
    inputs: Option<u64>,
}

// ---------- stream hub ----------

#[derive(Default)]
struct Hub {
    subs: Vec<Sender<Arc<str>>>,
    running: bool,
}

/// What the watcher last saw — legacy fingerprints plus the entity maps
/// the diffs are taken against.
struct Watch {
    tracker: Option<SystemTime>,
    delivery: u64,
    jobs: Option<u64>,
    agents: Option<u64>,
    monitoring: Option<u64>,
    /// CAD-818: the Threads stamp (newest topic/pair change), fingerprinted.
    threads: Option<u64>,
    /// CAD-1700: the master push stamp (running/queued turns, master thread
    /// entries, app assistant and permission revision), fingerprinted.
    master: Option<u64>,
    /// id → fingerprint of the card as the client would render it.
    cards: HashMap<String, u64>,
    plans: HashMap<String, u64>,
    rows: HashMap<String, u64>,
    projects: Option<u64>,
    overview: Option<u64>,
    /// Fetch start of the newest snapshot published: an older one is never
    /// published after it.
    at: Option<Instant>,
    /// The refresh-error state last published.
    refresh_error: bool,
    /// Cards and plans are owed a rebuild: a change came while the daemon
    /// was failing, and a stand-in snapshot has no bindings or job state.
    cards_stale: bool,
}

/// A heartbeat the stream loop drops: a failed send is how the watcher
/// learns a client hung up.
pub(super) const HEARTBEAT: &str = "";

/// The end of one watcher write batch on the subscriber channel. Every frame
/// a tick produces is sent under the hub lock, but a receiver can wake after
/// the first of them, so "nothing more is queued right now" proves nothing.
/// A reader that must decide a whole tick at once (the member stream) waits
/// for this marker; a reader that forwards each frame as it comes (the
/// operator stream) drops it. It is never written to a socket.
pub(super) const BATCH_END: &str = "\u{0}batch_end";

fn frame(event: &str, data: &Value) -> Arc<str> {
    format!("event: {event}\ndata: {data}\n\n").into()
}

/// The frame shape every client before CAD-325 keys on.
fn legacy_frame(name: &str) -> Arc<str> {
    frame(name, &json!({"resources": event_resources(name)}))
}

/// Upsert/delete frames for `kind` between `old` and `new` entity maps.
fn diff_frames(kind: &str, old: &HashMap<String, u64>, new: &Entities, frames: &mut Vec<Arc<str>>) {
    let mut ids: Vec<&String> = new
        .iter()
        .filter(|(id, (fp, _))| old.get(*id) != Some(fp))
        .map(|(id, _)| id)
        .collect();
    ids.sort_by_key(|id| board::natural_key(id));
    for id in ids {
        let data = json!({"op": "upsert", "id": id, kind: new[id].1});
        frames.push(frame(kind, &data));
    }
    let mut gone: Vec<&String> = old.keys().filter(|id| !new.contains_key(*id)).collect();
    gone.sort_by_key(|id| board::natural_key(id));
    for id in gone {
        frames.push(frame(kind, &json!({"op": "delete", "id": id})));
    }
}

/// Opt-in entity clients retain legacy compatibility without refetching
/// collections already supplied as authoritative entity patches.
pub(super) fn entity_frame(text: &str) -> String {
    let Some((head, tail)) = text.split_once("\ndata: ") else {
        return text.into();
    };
    let Some(kind) = head.strip_prefix("event: ") else {
        return text.into();
    };
    let Ok(mut data) = serde_json::from_str::<Value>(tail.trim()) else {
        return text.into();
    };
    if matches!(kind, "issue" | "agent" | "plan") {
        data["resource"] = json!(kind);
        data["rev"] = json!(format!("{:016x}", value_fp(&data)));
    } else if let Some(resources) = data["resources"].as_array_mut() {
        resources.retain(|r| {
            !matches!(r.as_str(), Some("issues" | "agents" | "issue"))
                && !(kind == "issues" && matches!(r.as_str(), Some("projects" | "overview")))
        });
    }
    format!("event: {kind}\ndata: {data}\n\n")
}

/// Compare rendered aggregates, not inferred issue fields. Ignore only
/// display clocks; audience/rank/warnings and every title/body/count remain.
fn aggregate_fp(value: &Value) -> u64 {
    let mut stable = value.clone();
    let now = stable["generated_at"].as_i64();
    if let Some(root) = stable.as_object_mut() {
        root.remove("generated_at");
    }
    // homeNeeds sorts plans/questions first, then descending age. Keep
    // that permutation as well as the fourteen-day Old bucket, rather
    // than treating an action input as an arbitrary decorative clock.
    if let Some(rows) = stable["needs_me"].as_array_mut() {
        let mut order: Vec<_> = rows
            .iter()
            .enumerate()
            .map(|(i, row)| {
                let rank = match row["kind"].as_str() {
                    Some("plan") => 0,
                    Some("question") => 1,
                    _ => 2,
                };
                (rank, std::cmp::Reverse(row["age"].as_i64().unwrap_or(0)), i)
            })
            .collect();
        order.sort();
        let order: Vec<_> = order.into_iter().map(|(_, _, i)| i).collect();
        for row in rows {
            let age = row["age"].as_i64().unwrap_or(0);
            if let Some(fields) = row.as_object_mut() {
                fields.insert("age".into(), json!(age >= 14 * 86400));
            }
        }
        stable["needs_age_order"] = json!(order);
    }
    if let Some(projects) = stable["projects"].as_array_mut() {
        for project in projects {
            if let (Some(now), Some(age)) = (now, project["oldest_review_age"].as_i64()) {
                project["oldest_review_age"] = json!(now - age);
            }
            // Claim age is a display clock backed by the retained since.
            if let Some(claims) = project["claims"].as_array_mut() {
                for claim in claims {
                    if let Some(fields) = claim.as_object_mut() {
                        fields.remove("age_secs");
                    }
                }
            }
        }
    }
    // Unknown/nested age fields remain: normalization follows audited
    // consumer paths, never recursive key spelling.
    value_fp(&stable)
}

fn aggregate_frame(
    old_projects: Option<u64>,
    projects: Option<u64>,
    old_overview: Option<u64>,
    overview: Option<u64>,
) -> Arc<str> {
    let mut resources = Vec::new();
    if projects != old_projects {
        resources.push("projects");
    }
    // A hidden/unbuilt overview cannot prove sameness: mark it invalid
    // conservatively. Hidden clients defer reads until they show it.
    if overview.is_none() || overview != old_overview {
        resources.push("overview");
    }
    // An empty list proves this tracker batch checked the aggregate
    // outputs without requiring any client read (also a stream checkpoint).
    frame("aggregates", &json!({"resources": resources}))
}

fn fps(map: &Entities) -> HashMap<String, u64> {
    map.iter().map(|(k, (fp, _))| (k.clone(), *fp)).collect()
}

impl Model {
    /// The daemon snapshot a read serves. While the watcher runs, its kept
    /// snapshot, however old up to [`DAEMON_MAX_STALE`]: the watcher's next
    /// fetch replaces it, and a read never waits on a slow one. Otherwise a
    /// fetch shared with every caller that needs one now.
    fn daemon_snap(&self) -> Arc<DaemonSnap> {
        let watched = lock(&self.hub).running;
        let kept = lock(&self.daemon).kept.clone();
        if let Some(snap) = kept.filter(|snap| {
            watched
                && !snap.failed
                && snap.at.elapsed() < DAEMON_MAX_STALE
                && self.after_change(snap.at)
        }) {
            return snap;
        }
        self.fetch_shared()
    }

    /// The snapshot from the fetch in flight when it started after the
    /// last change mark, else from a fetch started now. Concurrent callers
    /// share one fetch. A waiter whose fetch was abandoned retries. The
    /// fetch runs outside the slot lock, which is held only to swap fields.
    fn fetch_shared(&self) -> Arc<DaemonSnap> {
        loop {
            let (build, leader) = {
                let mut slot = lock(&self.daemon);
                match slot.building.clone() {
                    Some(build) if self.after_change(build.started) => (build, false),
                    _ => {
                        let build = Arc::new(Build::new());
                        slot.building = Some(build.clone());
                        (build, true)
                    }
                }
            };
            if !leader {
                self.daemon_joins.fetch_add(1, Ordering::Relaxed);
                if let Some(snap) = build.wait() {
                    return snap;
                }
                continue;
            }
            self.daemon_builds.fetch_add(1, Ordering::Relaxed);
            let mut guard = BuildGuard {
                model: self,
                build: build.clone(),
                done: false,
            };
            // The snapshot is as old as the fetch's start, whatever the
            // fetcher stamped: the change marks compare against that start.
            let mut fetched = (self.fetch)(&self.state_dir);
            fetched.at = build.started;
            let snap = {
                let mut slot = lock(&self.daemon);
                if slot
                    .building
                    .as_ref()
                    .is_some_and(|b| Arc::ptr_eq(b, &build))
                {
                    slot.building = None;
                }
                self.keep_in(&mut slot, Arc::new(fetched))
            };
            build.end(Outcome::Done(snap.clone()));
            guard.done = true;
            return snap;
        }
    }

    /// Keep `snap` unless a newer one is kept or it started before the
    /// last change mark (a fetch racing a write may predate the write),
    /// and return what the fetch's callers are served. The mark is read
    /// under the slot lock: [`Self::invalidate`] marks first and clears
    /// the slot after, so either this keep sees the mark or the clear
    /// lands after it. A failed fetch is never kept and never replaces the
    /// last good snapshot: that is served instead, with the failure
    /// reported by [`Self::freshness`]; with none kept, the failed
    /// snapshot answers its callers alone.
    fn keep_in(&self, slot: &mut DaemonSlot, snap: Arc<DaemonSnap>) -> Arc<DaemonSnap> {
        if !self.after_change(snap.at) {
            return snap;
        }
        slot.refresh_failed = snap.failed;
        slot.daemon_down = snap.agents_down;
        if snap.failed {
            // Only a kept snapshot still current stands in for it.
            let current = slot.kept.clone().filter(|k| self.after_change(k.at));
            return current.unwrap_or(snap);
        }
        if slot.kept.as_ref().is_none_or(|old| old.at <= snap.at) {
            slot.kept = Some(snap.clone());
        }
        snap
    }

    /// The snapshot the stream watcher publishes from: one fetched after
    /// the last change mark (a build a write overtook is fetched again,
    /// never published) and not older than `after`, the newest snapshot
    /// already published. `None` when a write keeps overtaking the fetch.
    /// A failed snapshot (no current good one to fall back on) comes back
    /// at once, never retried against a daemon that is down:
    /// the watcher publishes tracker changes from it, never daemon ones.
    fn fetch_current(&self, after: Option<Instant>) -> Option<Arc<DaemonSnap>> {
        for _ in 0..3 {
            let snap = self.fetch_shared();
            if snap.failed {
                // Nothing current to retry for: the caller publishes what
                // needs no daemon.
                return Some(snap);
            }
            if !self.after_change(snap.at) {
                continue;
            }
            if after.is_some_and(|at| snap.at < at) {
                return None;
            }
            return Some(snap);
        }
        None
    }

    /// The `/api/agents` payload of `snap`, as served and as the stream's
    /// `agent_meta` carries its daemon, totals and bindings: last-good rows
    /// stay while `agent_list` is failing, but the daemon is reported
    /// `unreachable` then, like a first-time failure, so the board shows
    /// it offline.
    fn served_agents(&self, snap: &DaemonSnap) -> Value {
        let mut payload = snap.agents.clone();
        if snap.agents_down || lock(&self.daemon).daemon_down {
            payload.daemon = DaemonReach::Unreachable;
        }
        let feed_items = project_native_agent_feed(&payload.agents);
        let mut val = serde_json::to_value(AgentsResponse {
            payload,
            freshness: self.freshness(snap),
        })
        .expect("agents serialize");
        if let Some(obj) = val.as_object_mut() {
            obj.insert("feed_items".to_string(), Value::Array(feed_items));
        }
        val
    }

    /// Age, staleness and refresh error of `snap` as it is served, beside
    /// an HTTP payload or a stream frame.
    fn freshness(&self, snap: &DaemonSnap) -> Freshness {
        let error = snap.failed || lock(&self.daemon).refresh_failed;
        let age = snap.at.elapsed();
        Freshness {
            snapshot_age_secs: age.as_secs_f64(),
            stale: error || age >= SNAPSHOT_STALE,
            refresh_error: error,
        }
    }

    /// Was something read at `at` read after the last change mark?
    fn after_change(&self, at: Instant) -> bool {
        lock(&self.changed_at).is_none_or(|c| at >= c)
    }

    fn mark_changed(&self, at: Instant) {
        let mut c = lock(&self.changed_at);
        if c.is_none_or(|old| old < at) {
            *c = Some(at);
        }
    }

    /// Cost meters for tests: folders parsed, overview builds, and the
    /// builds a read ran itself (the cache missed; waiting on an in-flight
    /// background rebuild is not counted) — so far.
    pub(super) fn stats(&self) -> Value {
        json!({
            "parses": lock(&self.tracker).parses,
            "overview_builds": self.overview_builds.load(Ordering::Relaxed),
            "request_builds": self.request_builds.load(Ordering::Relaxed),
            "collection_parses": self.collection_parses.load(Ordering::Relaxed),
            "daemon_builds": self.daemon_builds.load(Ordering::Relaxed),
            "daemon_joins": self.daemon_joins.load(Ordering::Relaxed),
        })
    }

    fn fresh_tracker(&self, pm_dir: &Path) -> MutexGuard<'_, Tracker> {
        // Capture the request before waiting for the scan lock. A scan
        // already underway could have missed a write that this read must see.
        let requested_at = Instant::now();
        #[cfg(test)]
        tests::pause_tracker(tests::TrackerPoint::BeforeLock);
        let mut tracker = lock(&self.tracker);
        tracker.refresh(pm_dir, requested_at);
        tracker
    }

    fn board_with(
        &self,
        pm: &Pm,
        project: Option<&str>,
        snap: &DaemonSnap,
        readable: Option<&BTreeSet<String>>,
        scoped_jobs: Option<(&board::JobOutcomes, u64)>,
    ) -> BoardRead {
        let mut t = self.fresh_tracker(&pm.dir);
        // Only an operator may fall back to global job outcomes and bindings.
        // Member GETs provide scoped jobs and filter the strip before serving;
        // CLI and write receipts have project identity but no runtime proof.
        let jobs = scoped_jobs.or_else(|| {
            readable
                .is_none()
                .then_some((&snap.outcomes, snap.jobs_fp.unwrap_or(0)))
        });
        let (_, views) = t.views(pm, project, jobs, readable);
        BoardRead {
            views,
            revs: t.revs(),
            by_issue: if jobs.is_some() {
                snap.agents.by_issue.clone()
            } else {
                BTreeMap::new()
            },
            approvals: snap.approvals.clone(),
            freshness: self.freshness(snap),
            pm_dir: pm.dir.clone(),
        }
    }

    /// Search needs derived views but not per-card revisions or agent strips.
    pub(super) fn search_views(
        &self,
        pm: &Pm,
        member: Option<(&BTreeSet<String>, &board::JobOutcomes, u64)>,
    ) -> Arc<Vec<board::View>> {
        let snap;
        let (readable, jobs, fingerprint) = match member {
            Some((projects, jobs, fp)) => (Some(projects), jobs, fp),
            None => {
                snap = self.daemon_snap();
                (None, &snap.outcomes, snap.jobs_fp.unwrap_or(0))
            }
        };
        self.fresh_tracker(&pm.dir)
            .views(pm, None, Some((jobs, fingerprint)), readable)
            .1
    }

    /// The derived tracker (optionally one project's, derived over that
    /// project alone — as `load_all(project)` did) with job state and
    /// the agent strip.
    pub(super) fn board(&self, pm: &Pm, project: Option<&str>) -> BoardRead {
        let snap = self.daemon_snap();
        self.board_with(pm, project, &snap, None, None)
    }

    /// CLI and write replies also hydrate neighboring tickets. Apply project
    /// access before deriving inverse links or building the detail index.
    pub(super) fn reply_board(&self, pm: &Pm, policy_actor: &str) -> BoardRead {
        if policy_actor == "operator" {
            return self.board(pm, None);
        }
        let readable = super::project_policy::readable(pm, policy_actor);
        self.board_with(pm, None, &self.daemon_snap(), Some(&readable), None)
    }

    /// Restrict raw issues before deriving relationships, roll-ups and card counts.
    pub(super) fn board_readable(
        &self,
        pm: &Pm,
        project: Option<&str>,
        readable: &BTreeSet<String>,
        scoped_jobs: (&board::JobOutcomes, u64),
    ) -> BoardRead {
        let snap = self.daemon_snap();
        self.board_with(pm, project, &snap, Some(readable), Some(scoped_jobs))
    }

    /// `/api/agents`, with the snapshot's [`Self::freshness`] keys:
    /// `snapshot_age_secs` is its age since its fetch started (the data is
    /// at least that old).
    pub(super) fn agents(&self) -> Value {
        self.served_agents(&self.daemon_snap())
    }

    /// A board write is about to answer — drop what the daemon side
    /// cached, and refuse anything read before now, so the writer's next
    /// read sees its own write. Tracker reads require a scan started
    /// after the read requested the tracker, with no invalidation needed.
    pub(super) fn invalidate(&self) {
        self.mark_changed(Instant::now());
        // A fetch in flight may predate the write: its build is dropped
        // here, so no reader joins it, and its keep is refused by the mark.
        *lock(&self.daemon) = DaemonSlot::default();
        let mut st = lock(&self.overview);
        st.value = None;
        st.sources = None;
        st.inputs = None;
    }

    /// The overview's tracker input and its key — the views' key plus
    /// the repo `HEAD`, so a commit alone rebuilds the overview too.
    fn tracker_views(&self, pm: &Pm) -> (u64, Arc<Vec<board::View>>) {
        let (key, views) = self.fresh_tracker(&pm.dir).views(pm, None, None, None);
        let mut h = DefaultHasher::new();
        (key, head_stamp(&pm.dir), self.delivery_stamp()).hash(&mut h);
        (h.finish(), views)
    }

    // CI observations move delivery state without moving an agent or
    // tracker issue. Atomic replacement must invalidate cached decisions.
    pub(super) fn delivery_stamp(&self) -> u64 {
        let mut h = DefaultHasher::new();
        hash_meta(&self.state_dir.join("delivery.json"), &mut h);
        h.finish()
    }

    fn compose(
        &self,
        views: &[board::View],
        sources: &overview::DaemonSources,
        gh_wait: Duration,
    ) -> Value {
        self.overview_builds.fetch_add(1, Ordering::Relaxed);
        overview::overview_board_from(
            &self.state_dir,
            &self.pm_dir,
            overview::Reuse { views, sources },
            gh_wait,
        )
    }

    /// The cached overview when it is still servable: same tracker key,
    /// daemon inputs read after the last change mark, younger than
    /// [`OVERVIEW_MAX_AGE`]. With how old it is.
    fn servable(&self, st: &OverviewState, key: u64) -> Option<(Value, Duration)> {
        let (value, at, k) = st.value.as_ref()?;
        let age = at.elapsed();
        (*k == key && age < OVERVIEW_MAX_AGE && self.after_change(*at))
            .then(|| (value.clone(), age))
    }

    fn keep_overview(&self, value: &Value, at: Instant, key: u64) {
        if !self.after_change(at) {
            return;
        }
        let inputs = self.overview_inputs();
        let mut st = lock(&self.overview);
        if st.value.as_ref().is_none_or(|(_, b, _)| *b <= at) {
            st.value = Some((value.clone(), at, key));
            st.inputs = inputs;
        }
    }

    /// Tracker fields that can change the rendered overview, from the
    /// issues already loaded. Ordinary titles are left out; a proposed
    /// plan or an intake row renders its title, so those stay in.
    fn overview_inputs(&self) -> Option<u64> {
        let pm = Pm::at(&self.pm_dir).ok()?;
        let t = self.fresh_tracker(&pm.dir);
        Some(overview_inputs_fp(&pm, &t, self.delivery_stamp()))
    }

    /// `/api/overview`. Served from the cache while it is servable (a
    /// background pass refreshes one older than [`OVERVIEW_FRESH`]);
    /// otherwise built now — one build at a time, later readers take its
    /// result. A tracker-only change reuses a recent daemon pass.
    pub(super) fn overview(self: &Arc<Self>) -> Value {
        self.overview_value(true)
    }

    fn overview_value(self: &Arc<Self>, mark_wanted: bool) -> Value {
        let Ok(pm) = Pm::at(&self.pm_dir) else {
            // No tracker to index — the plain build is all daemon.
            return overview::overview_board(&self.state_dir, &self.pm_dir);
        };
        let (key, _) = self.tracker_views(&pm);
        {
            let mut st = lock(&self.overview);
            if mark_wanted {
                st.wanted = Some(Instant::now());
            }
            if let Some((value, age)) = self.servable(&st, key) {
                if age >= OVERVIEW_FRESH && !st.building {
                    st.building = true;
                    self.rebuild_overview_later();
                }
                return value;
            }
        }
        let _one = lock(&self.build_lock);
        // Whoever held the lock may have built what this read needs; the
        // tracker may have moved while it waited.
        let (key, views) = self.tracker_views(&pm);
        let (recent, cold) = {
            let st = lock(&self.overview);
            if let Some((value, _)) = self.servable(&st, key) {
                return value;
            }
            let recent = st
                .sources
                .as_ref()
                .filter(|(_, at)| at.elapsed() < OVERVIEW_MAX_AGE && self.after_change(*at))
                .map(|(s, at)| (s.clone(), *at));
            (recent, st.value.is_none())
        };
        let (sources, at) = match recent {
            Some(recent) => recent,
            None => self.fresh_sources(),
        };
        // A cold build may wait on gh like the plain board build; a
        // rebuild serves the gh cache and lets its refresh land later.
        let gh_wait = if cold {
            overview::Options::board().gh_wait
        } else {
            Duration::ZERO
        };
        self.request_builds.fetch_add(1, Ordering::Relaxed);
        let value = self.compose(&views, &sources, gh_wait);
        self.keep_overview(&value, at, key);
        value
    }

    /// A daemon probe pass, kept for tracker-only rebuilds.
    fn fresh_sources(&self) -> (Arc<overview::DaemonSources>, Instant) {
        let at = Instant::now();
        let fresh = Arc::new(overview::daemon_sources(
            &self.state_dir,
            &overview::Options::board(),
        ));
        if self.after_change(at) {
            lock(&self.overview).sources = Some((fresh.clone(), at));
        }
        (fresh, at)
    }

    /// A full pass — fresh daemon probes, then the build — off the
    /// request path, under the build lock so a reader that needs a build
    /// waits for this one. The caller set `building`.
    fn rebuild_overview_later(self: &Arc<Self>) {
        let me = self.clone();
        std::thread::spawn(move || {
            let _reset = OnDrop(|| lock(&me.overview).building = false);
            let _one = lock(&me.build_lock);
            let (sources, at) = me.fresh_sources();
            if let Ok(pm) = Pm::at(&me.pm_dir) {
                let (key, views) = me.tracker_views(&pm);
                let value = me.compose(&views, &sources, overview::Options::board().gh_wait);
                me.keep_overview(&value, at, key);
            }
        });
    }

    /// The daemon moved under a watched board: refresh the overview in
    /// the background when someone has been reading it, so the refetch
    /// the change frame triggers finds (or waits for) a fresh build.
    fn nudge_overview(self: &Arc<Self>) {
        let mut st = lock(&self.overview);
        let wanted = st.wanted.is_some_and(|w| w.elapsed() < OVERVIEW_WANTED);
        if wanted && !st.building {
            st.building = true;
            self.rebuild_overview_later();
        }
    }

    /// Project counts from the loaded tracker, and the overview
    /// fingerprint when its inputs moved. A title-only edit re-parses
    /// that one folder for the entity patch and then stops: the
    /// collection is not scanned again and the overview is not rebuilt.
    fn aggregate_fps(self: &Arc<Self>) -> (Option<u64>, Option<u64>) {
        let Ok(pm) = Pm::at(&self.pm_dir) else {
            return (None, None);
        };
        let (projects, inputs) = {
            let t = self.fresh_tracker(&pm.dir);
            let projects = value_fp(&super::projects_payload(&pm, &project_counts(&t)));
            let inputs = overview_inputs_fp(&pm, &t, self.delivery_stamp());
            (projects, inputs)
        };
        let wanted = lock(&self.overview)
            .wanted
            .is_some_and(|at| at.elapsed() < OVERVIEW_WANTED);
        if !wanted {
            return (Some(projects), None);
        }
        if let Some(fp) = self.cached_overview_aggregate(inputs) {
            return (Some(projects), Some(fp));
        }
        (
            Some(projects),
            Some(aggregate_fp(&self.overview_value(false))),
        )
    }

    /// The cached overview's aggregate fingerprint when `inputs` still
    /// describes it. `None` when the cache is cold or the tracker change
    /// can affect the rendered overview.
    fn cached_overview_aggregate(&self, inputs: u64) -> Option<u64> {
        let value = {
            let st = lock(&self.overview);
            if st.inputs != Some(inputs) {
                return None;
            }
            st.value.as_ref().map(|(value, _, _)| value.clone())
        }?;
        Some(aggregate_fp(&value))
    }

    /// `/api/projects` from the indexed issues. Same bytes as a full
    /// collection load; the count does not read issue bodies again.
    pub(super) fn projects(&self, pm: &Pm) -> Value {
        let t = self.fresh_tracker(&pm.dir);
        super::projects_payload(pm, &project_counts(&t))
    }

    pub(super) fn archived_projects(&self, pm: &Pm) -> Value {
        let t = self.fresh_tracker(&pm.dir);
        super::stream::archived_projects_payload(pm, &project_counts(&t))
    }

    // ---------- stream ----------

    /// Join the board's stream. The first subscriber starts the watcher
    /// with a baseline taken here — before the caller writes the stream
    /// head, so a change the client makes once it sees the stream live
    /// is never absorbed into the baseline.
    pub(super) fn subscribe(self: &Arc<Self>) -> Receiver<Arc<str>> {
        let (tx, rx) = mpsc::channel();
        let start = {
            let mut hub = lock(&self.hub);
            hub.subs.push(tx);
            !std::mem::replace(&mut hub.running, true)
        };
        if start {
            // A panic before the watcher spawns must not leave `running` set.
            let _reset = self.reset_hub_on_panic();
            // The baseline joins the shared fetch like every other reader.
            let snap = self
                .fetch_current(None)
                .unwrap_or_else(|| self.fetch_shared());
            let (cards, plans) = self.entities(&snap);
            let (projects, overview) = self.aggregate_fps();
            let base = Watch {
                tracker: dir_mtime(&self.pm_dir),
                delivery: self.delivery_stamp(),
                jobs: snap.jobs_fp,
                agents: snap.agents_fp,
                monitoring: self.monitoring_fp(),
                threads: self.threads_fp(),
                master: self.master_fp(),
                cards: fps(&cards),
                plans: fps(&plans),
                rows: fps(&agent_rows(&snap)),
                projects,
                overview,
                at: Some(snap.at),
                refresh_error: snap.failed,
                cards_stale: false,
            };
            let me = self.clone();
            std::thread::spawn(move || me.watch(base));
        }
        rx
    }

    /// CAD-818: the Threads stamp — a fingerprint of the newest topic
    /// change and the newest conversation message, read by one cheap
    /// daemon RPC (the same pattern as `monitoring_fp`).
    fn threads_fp(&self) -> Option<u64> {
        client::rpc(&self.state_dir, "threads_stamp", json!({}))
            .ok()
            .map(|l| value_fp(&l))
    }

    fn master_fp(&self) -> Option<u64> {
        self.master_stamp().map(|l| value_fp(&l))
    }

    /// The raw `master_stamp` behind a `master` frame. A reader that may see
    /// only part of it (a signed member sees the turn, not the operator's
    /// transcript) decides from these fields itself.
    pub(super) fn master_stamp(&self) -> Option<Value> {
        client::rpc(&self.state_dir, "master_stamp", json!({})).ok()
    }

    fn monitoring_fp(&self) -> Option<u64> {
        client::rpc(&self.state_dir, "monitor_list", json!({}))
            .ok()
            .map(|l| value_fp(&l))
    }

    /// Cards and plans keyed by id, each with the fingerprint a diff
    /// compares — the card without its ticking claim age.
    fn entities(&self, snap: &DaemonSnap) -> (Entities, Entities) {
        let Ok(pm) = Pm::at(&self.pm_dir) else {
            return (HashMap::new(), HashMap::new());
        };
        let read = self.board_with(&pm, None, snap, None, None);
        let by_id = read.by_id();
        let ctx = read.ctx(&by_id);
        let mut cards = HashMap::new();
        let mut plans = HashMap::new();
        for v in read.views.iter() {
            let id = v.issue.front.id.clone();
            let card = read.card(&ctx, v);
            let mut stable = card.clone();
            if stable["claim"].is_object() {
                stable["claim"]["age_secs"] = Value::Null;
            }
            cards.insert(
                id.clone(),
                (value_fp(&json!([stable, folder_stamp(&v.issue.dir)])), card),
            );
            let plan = plan::plan_json(v, &by_id);
            if !plan.is_null() {
                plans.insert(id, (value_fp(&plan), plan));
            }
        }
        (cards, plans)
    }

    /// A panicking watcher (or a start that panics before the watcher
    /// runs) must not leave `running` set — no stream would ever start
    /// another. Dropping the senders ends the streams; clients reconnect
    /// and start a fresh watcher.
    fn reset_hub_on_panic(self: &Arc<Self>) -> OnDrop<impl FnMut()> {
        let me = self.clone();
        OnDrop(move || {
            if std::thread::panicking() {
                let mut hub = lock(&me.hub);
                hub.running = false;
                hub.subs.clear();
            }
        })
    }

    fn watch(self: Arc<Self>, mut w: Watch) {
        let _reset = self.reset_hub_on_panic();
        let mut next_watch = Instant::now() + WATCH_EVERY;
        let mut frames = Vec::new();
        loop {
            std::thread::sleep(MASTER_WATCH_EVERY);
            {
                // Nobody left — stop polling. `subscribe` checks
                // `running` under the same lock, so a racing subscriber
                // either lands before this or starts a new watcher.
                let mut hub = lock(&self.hub);
                if hub.subs.is_empty() {
                    hub.running = false;
                    return;
                }
            }
            frames.clear();
            if Instant::now() >= next_watch {
                frames.push(Arc::<str>::from(HEARTBEAT));
                self.tick(&mut w, &mut frames);
                next_watch = Instant::now() + WATCH_EVERY;
            }
            let master_fp = self.master_fp();
            if master_fp.is_some() && master_fp != w.master {
                w.master = master_fp;
                frames.push(legacy_frame("master"));
            }
            if frames.is_empty() {
                continue;
            }
            // The marker is part of the same lock-held send, so a subscriber
            // that sees it has seen every frame of this tick — no scheduling
            // assumption about how far the sender has got.
            frames.push(Arc::<str>::from(BATCH_END));
            let mut hub = lock(&self.hub);
            hub.subs
                .retain(|tx| frames.iter().all(|f| tx.send(f.clone()).is_ok()));
            if hub.subs.is_empty() {
                hub.running = false;
                return;
            }
        }
    }

    /// One poll: the legacy change frames, in the pre-CAD-325 order, then
    /// the entity diffs.
    fn tick(self: &Arc<Self>, w: &mut Watch, frames: &mut Vec<Arc<str>>) {
        // The change mark: whatever was read before this tick began may
        // predate the change it finds.
        let started = Instant::now();
        // Fetched before the watcher's state moves: with nothing current to
        // publish the tick leaves it as it was and the next one retries.
        let Some(snap) = self.fetch_current(w.at) else {
            return;
        };
        if !snap.failed {
            w.at = Some(snap.at);
        }
        let scanned = board::collection_parses();
        let tracker = dir_mtime(&self.pm_dir);
        let issues = tracker != w.tracker;
        if issues {
            w.tracker = tracker;
            frames.push(legacy_frame("issues"));
        }
        let delivery_stamp = self.delivery_stamp();
        let delivery = delivery_stamp != w.delivery;
        if delivery {
            w.delivery = delivery_stamp;
            if !issues {
                frames.push(legacy_frame("issues"));
            }
        }
        let jobs = !snap.failed && snap.jobs_fp != w.jobs;
        if jobs {
            w.jobs = snap.jobs_fp;
            frames.push(legacy_frame("jobs"));
        }
        let agents = !snap.failed && snap.agents_fp != w.agents;
        if agents {
            w.agents = snap.agents_fp;
            frames.push(legacy_frame("agents"));
        }
        let monitoring_fp = self.monitoring_fp();
        let monitoring = monitoring_fp.is_some() && monitoring_fp != w.monitoring;
        if monitoring {
            w.monitoring = monitoring_fp;
            frames.push(legacy_frame("monitoring"));
        }
        // CAD-818: one `threads` frame when the Threads stamp moves. Its
        // resource is `threads` alone, so no other stream refetches.
        let threads_fp = self.threads_fp();
        let threads = threads_fp.is_some() && threads_fp != w.threads;
        if threads {
            w.threads = threads_fp;
            frames.push(legacy_frame("threads"));
        }
        if snap.failed {
            // Cards, plans and agent rows read from the stand-in are
            // stripped or empty, and a client that refetches mid-outage
            // holds them. Poison what was published so the first good tick
            // upserts every card, plan and agent row again; the ids stay,
            // so an id removed meanwhile is still deleted.
            for fp in w
                .cards
                .values_mut()
                .chain(w.plans.values_mut())
                .chain(w.rows.values_mut())
            {
                *fp = u64::MAX;
            }
            w.cards_stale = true;
        } else if issues || jobs || agents || w.cards_stale {
            w.cards_stale = false;
            let (cards, plans) = self.entities(&snap);
            diff_frames("issue", &w.cards, &cards, frames);
            diff_frames("plan", &w.plans, &plans, frames);
            w.cards = fps(&cards);
            w.plans = fps(&plans);
        }
        let fresh = self.freshness(&snap);
        let error_moved = fresh.refresh_error != w.refresh_error;
        if error_moved {
            w.refresh_error = !w.refresh_error;
            if snap.failed {
                // The error alone: no daemon data to diff, and a client
                // that sees `agent_meta` refetches and shows it.
                let mut meta = json!({});
                if snap.agents_down {
                    meta["daemon"] = json!("unreachable");
                }
                merge_freshness(&mut meta, &fresh);
                frames.push(frame("agent_meta", &meta));
            }
        }
        if !snap.failed && (jobs || agents || error_moved) {
            let rows = agent_rows(&snap);
            diff_frames("agent", &w.rows, &rows, frames);
            w.rows = fps(&rows);
            // Bindings and totals can move without an agent row moving.
            let served = self.served_agents(&snap);
            // The frame is shared by every stream reader, and the profile's
            // job is the operator's: it never rides the stream.
            let mut profiles = served["profiles"].clone();
            for profile in profiles.as_array_mut().into_iter().flatten() {
                profile["job"] = Value::Null;
            }
            frames.push(frame(
                "agent_meta",
                &json!({
                    "daemon": served["daemon"], "totals": served["totals"],
                    "by_issue": served["by_issue"], "profiles": profiles,
                    "feed_items": served["feed_items"],
                    "snapshot_age_secs": served["snapshot_age_secs"],
                    "stale": served["stale"], "refresh_error": served["refresh_error"],
                }),
            ));
        }
        if issues || delivery {
            let (projects, overview) = self.aggregate_fps();
            frames.push(aggregate_frame(w.projects, projects, w.overview, overview));
            w.projects = projects;
            w.overview = overview;
        }
        if jobs || agents || monitoring || delivery {
            // Before the frames go out: the refetch they trigger must not
            // be served anything read before this tick.
            self.mark_changed(started);
            self.nudge_overview();
        }
        let scanned = board::collection_parses().saturating_sub(scanned);
        if scanned > 0 {
            self.collection_parses.fetch_add(scanned, Ordering::Relaxed);
        }
    }
}

/// Adds the keys of the freshness object `fresh` to the JSON object `into`.
pub(super) fn merge_freshness(into: &mut Value, fresh: &Freshness) {
    if let (Some(into), Ok(Value::Object(fresh))) =
        (into.as_object_mut(), serde_json::to_value(fresh))
    {
        into.extend(fresh);
    }
}

/// `/api/agents` rows keyed by alias.
fn agent_rows(snap: &DaemonSnap) -> Entities {
    snap.agents
        .agents
        .iter()
        .filter_map(|row| {
            let r = serde_json::to_value(row).ok()?;
            Some((row.alias.clone(), (value_fp(&stable_row(&r)), r)))
        })
        .collect()
}

const NATIVE_FEED_STALE_HEARTBEAT_SECS: f64 = 240.0;

fn unix_secs_to_iso(secs: i64) -> String {
    let days = secs.div_euclid(86_400);
    let rem = secs.rem_euclid(86_400);
    let h = rem / 3600;
    let m = (rem % 3600) / 60;
    let s = rem % 60;
    // Howard Hinnant civil-from-days algorithm in pure integer arithmetic.
    let z = days + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = (z - era * 146_097) as u64;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = (yoe as i64) + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let mo = if mp < 10 { mp + 3 } else { mp - 9 };
    let yr = y + i64::from(mo <= 2);
    format!("{yr:04}-{mo:02}-{d:02}T{h:02}:{m:02}:{s:02}Z")
}

fn now_utc_iso() -> String {
    let secs = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0);
    unix_secs_to_iso(secs)
}

fn native_iso_from_value(val: Option<&Value>) -> Option<String> {
    let v = val?;
    if let Some(s) = v.as_str() {
        let trimmed = s.trim();
        if trimmed.len() >= 19 && trimmed.contains('T') {
            return Some(trimmed.to_string());
        }
    }
    if let Some(secs) = v.as_f64() {
        if secs.is_finite() && secs > 0.0 {
            return Some(unix_secs_to_iso(secs.floor() as i64));
        }
    }
    None
}

fn truncate_single_line(raw: &str, max_chars: usize) -> String {
    let single = raw.split_whitespace().collect::<Vec<_>>().join(" ");
    let trimmed = single.trim();
    let count = trimmed.chars().count();
    if count <= max_chars {
        trimmed.to_string()
    } else {
        let mut out: String = trimmed.chars().take(max_chars.saturating_sub(1)).collect();
        out.push('…');
        out
    }
}

/// Additive Home right-rail Feed projection derived from daemon `AgentRow`s.
/// Never carries operator CLI commands across the shared stream frame.
fn project_native_agent_feed(agents: &[cadence_core::board_api::AgentRow]) -> Vec<Value> {
    let now_iso = now_utc_iso();
    let mut ranked: Vec<(u8, String, Value)> = Vec::new();

    for agent in agents {
        if agent.alias == "master" || agent.inbox == Some(true) {
            continue;
        }
        let has_signal = agent.running > 0
            || agent.queued > 0
            || agent.fenced
            || !agent.on.is_empty()
            || !agent.tasks.is_empty()
            || agent.last_activity.is_some();
        if !has_signal {
            continue;
        }

        let silent_secs = agent
            .silent_secs
            .as_ref()
            .and_then(Value::as_f64)
            .unwrap_or(0.0);
        let is_stale = agent.running > 0
            && (agent.stalled.as_ref().and_then(Value::as_bool) == Some(true)
                || silent_secs >= NATIVE_FEED_STALE_HEARTBEAT_SECS);

        let (state, state_label, action_verb, rank): (&str, String, &str, u8) = if agent.fenced {
            ("blocked", "Needs attention".to_string(), "BLOCKED", 1)
        } else if is_stale {
            ("unverifiable", "Unverifiable".to_string(), "STALE", 3)
        } else if agent.running > 0 {
            ("working", "Working".to_string(), "WORKING", 4)
        } else if agent.queued > 0 {
            ("monitoring", "Queued".to_string(), "QUEUED", 5)
        } else {
            let lbl = agent
                .state_label
                .as_ref()
                .and_then(Value::as_str)
                .filter(|s| !s.is_empty())
                .unwrap_or("Idle");
            ("completed", lbl.to_string(), "IDLE", 6)
        };

        let active_task = agent
            .tasks
            .iter()
            .find(|t| t.task_state == "running" || t.task_state == "queued")
            .or_else(|| agent.tasks.first());

        let ticket_id = agent
            .on
            .first()
            .cloned()
            .or_else(|| active_task.map(|t| t.issue.clone()));

        let task_title = active_task
            .and_then(|t| t.title.clone().or_else(|| t.job_title.clone()))
            .unwrap_or_else(|| match &ticket_id {
                Some(id) => format!("Assigned work on {id}"),
                None => format!("{} activity", agent.alias),
            });

        let summary_opt = agent
            .message
            .get("summary")
            .and_then(Value::as_str)
            .or_else(|| active_task.and_then(|t| t.message.get("summary").and_then(Value::as_str)))
            .map(|s| truncate_single_line(s, 180))
            .filter(|s| !s.is_empty());

        let latest_action = if let Some(summary) = summary_opt {
            summary
        } else if state == "blocked" {
            agent
                .recovery
                .as_ref()
                .and_then(|o| o.as_deref())
                .map(|s| truncate_single_line(s, 180))
                .filter(|s| !s.is_empty())
                .unwrap_or_else(|| "Agent is fenced and needs operator input.".to_string())
        } else if state == "unverifiable" {
            "No recent daemon heartbeat past threshold; execution liveness unconfirmed.".to_string()
        } else {
            format!(
                "{state_label} on {}",
                ticket_id.as_deref().unwrap_or(&agent.alias)
            )
        };

        let updated_at =
            native_iso_from_value(agent.last_activity.as_ref()).unwrap_or_else(|| now_iso.clone());
        let started_at = if agent.running > 0 && !is_stale {
            native_iso_from_value(agent.message.get("created"))
                .map(Value::String)
                .unwrap_or_else(|| Value::String(updated_at.clone()))
        } else {
            Value::Null
        };

        let role = agent
            .role
            .as_str()
            .filter(|s| !s.is_empty())
            .or(agent.provider.as_deref())
            .unwrap_or("Worker");

        let runner_label = match (agent.provider.as_deref(), agent.endpoint_kind.as_deref()) {
            (Some(p), Some(e)) => Value::String(format!("{p} · {e}")),
            (Some(p), None) => Value::String(p.to_string()),
            _ => Value::Null,
        };

        let look = agent
            .look
            .as_ref()
            .and_then(Value::as_str)
            .map(|s| Value::String(s.to_string()))
            .unwrap_or(Value::Null);

        let category = if state == "completed" {
            "completed"
        } else {
            "working"
        };

        let item = json!({
            "id": format!("agent:{}", agent.alias),
            "alias": agent.alias,
            "look": look,
            "role": role,
            "state": state,
            "state_label": state_label,
            "ticket_id": ticket_id,
            "task_title": task_title,
            "action_verb": action_verb,
            "latest_action": latest_action,
            "updated_at": updated_at,
            "started_at": started_at,
            "runner_label": runner_label,
            "category": category,
        });
        ranked.push((rank, updated_at, item));
    }

    ranked.sort_by(|a, b| a.0.cmp(&b.0).then_with(|| b.1.cmp(&a.1)));
    ranked.into_iter().take(16).map(|(_, _, v)| v).collect()
}

#[cfg(test)]
mod tests;
