use super::*;
use cadence_core::board_api::{AgentRow, AgentTotals};

/// A reachable, empty roster that carries its fetch number in
/// `totals.queued`, so a test can tell which fetch it was served.
fn versioned(n: u64) -> AgentsPayload {
    AgentsPayload {
        daemon: DaemonReach::Reachable,
        agents: vec![],
        totals: Some(AgentTotals {
            queued: n as i64,
            ..AgentTotals::default()
        }),
        by_issue: BTreeMap::new(),
        profiles: vec![],
    }
}

fn fixture(dir: &Path) {
    std::fs::create_dir_all(dir.join("comments")).unwrap();
    std::fs::create_dir_all(dir.join("artifacts")).unwrap();
    std::fs::write(dir.join("issue.md"), "a").unwrap();
}

/// CAD-1792: `/api/issues` rows keep their bytes whatever builds them -
/// an epic with progress and health, a bound agent strip, and a project
/// whose PROJECT.md is unreadable.
#[test]
fn issue_card_bytes_are_unchanged() {
    use crate::issue::board::Issue;
    use crate::issue::model::Front;
    const NOW: i64 = 1_790_000_000;
    let issue = |project: &str, id: &str, status: &str, parent: Option<&str>| {
        let mut front = Front::new(id, id, "2026-09-01T00:00:00Z");
        front.status = status.to_string();
        front.parent = parent.map(str::to_string);
        Issue {
            project: project.to_string(),
            dir: PathBuf::from("/nonexistent"),
            front,
            body: String::new(),
            comments: vec![],
            artifacts: vec![],
        }
    };
    let mut epic = issue("cadence", "CAD-1", "backlog", None);
    epic.front.item_type = Some("epic".into());
    epic.front.stage = Some("build".into());
    epic.front.stage_at = Some(crate::issue::time::iso(NOW - 2 * 86_400));
    let mut busy = issue("cadence", "CAD-3", "doing", Some("CAD-1"));
    busy.front.owner = Some("dev-1".into());
    busy.front.size = Some("S".into());
    busy.front.tags = vec!["ui".into()];
    let mut blocked = issue("cadence", "CAD-4", "ready", Some("CAD-1"));
    blocked.front.blocked_by = vec!["CAD-9".into()];
    let views = board::views(
        Path::new("/no-notes"),
        vec![
            epic,
            issue("cadence", "CAD-2", "done", Some("CAD-1")),
            busy,
            blocked,
            issue("cadence", "CAD-9", "doing", None),
            issue("broken", "BRK-1", "backlog", None),
        ],
    );
    let by_id: HashMap<String, &board::View> = views
        .iter()
        .map(|v| (v.issue.front.id.clone(), v))
        .collect();
    let work = |error: Option<&str>, unapproved: Option<&str>| work::ProjectWork {
        cfg: work::WorkConfig::default(),
        error: error.map(str::to_string),
        unapproved: unapproved.map(str::to_string),
    };
    let ctx = work::Ctx {
        by_id: &by_id,
        configs: HashMap::from([
            ("cadence".to_string(), work(None, None)),
            (
                "broken".to_string(),
                work(Some("PROJECT.md: bad"), Some("gates not approved")),
            ),
        ]),
        now: NOW,
    };
    let read = BoardRead {
        views: Arc::new(views.clone()),
        revs: Arc::new(HashMap::from([("CAD-1".to_string(), "abc123".to_string())])),
        by_issue: BTreeMap::from([(
            "CAD-3".to_string(),
            vec![CardAgent {
                alias: "w1".into(),
                task: "t1".into(),
                task_state: "running".into(),
                state: Some("running".into()),
                message: Some("m1".into()),
                resume: None,
            }],
        )]),
        approvals: Arc::new(work::Approvals::new()),
        freshness: Freshness {
            snapshot_age_secs: 0.5,
            stale: false,
            refresh_error: false,
        },
        pm_dir: PathBuf::from("/nonexistent"),
    };
    let cards: Vec<Value> = views.iter().map(|v| read.card(&ctx, v)).collect();
    super::super::board_api_golden::golden("issue_cards.json", &Value::Array(cards));
    // The handler's own envelope: cards flattened beside the freshness.
    let body = cadence_core::board_api::IssuesResponse {
        issues: views.iter().map(|v| read.card_item(&ctx, v)).collect(),
        freshness: read.freshness.clone(),
    };
    super::super::board_api_golden::golden(
        "issues_envelope.json",
        &serde_json::to_value(body).unwrap(),
    );
}

#[test]
fn delivery_observation_invalidates_the_overview_without_agent_or_tracker_changes() {
    let tmp = tempfile::TempDir::new().unwrap();
    let state = tmp.path().join("state");
    let tracker = tmp.path().join("pm");
    std::fs::create_dir_all(&state).unwrap();
    std::fs::create_dir_all(&tracker).unwrap();
    std::fs::write(tracker.join("pm.yaml"), "schema: 1\n").unwrap();
    let pm = Pm::at(&tracker).unwrap();
    let model = get(&state, &tracker);
    let key_before = model.tracker_views(&pm).0;
    let mut watch = Watch {
        tracker: dir_mtime(&tracker),
        delivery: model.delivery_stamp(),
        jobs: None,
        agents: None,
        monitoring: None,
        threads: None,
        master: None,
        cards: HashMap::new(),
        plans: HashMap::new(),
        rows: HashMap::new(),
        projects: None,
        overview: None,
        at: None,
        refresh_error: false,
        cards_stale: false,
    };
    let mut frames = Vec::new();
    model.tick(&mut watch, &mut frames);
    frames.clear();
    *lock(&model.changed_at) = None;
    // Delivery sync writes this outside the board's HTTP write path.
    std::fs::write(state.join("delivery.json"), "{}\n").unwrap();
    assert_ne!(key_before, model.tracker_views(&pm).0);
    model.tick(&mut watch, &mut frames);
    assert!(
        frames
            .iter()
            .any(|f| f.starts_with("event: issues\n") && f.contains("\"overview\"")),
        "{frames:?}"
    );
    assert!(lock(&model.changed_at).is_some());
    frames.clear();
    model.tick(&mut watch, &mut frames);
    assert!(
        frames.is_empty(),
        "stable delivery state must not cause a refetch loop"
    );
}

/// A model whose daemon fetch counts its calls, answers with the call
/// number as `agents.v`, runs `on_fetch(call)` and panics on `panic_on`.
fn fake_daemon(
    on_fetch: impl Fn(u64) + Send + Sync + 'static,
    panic_on: Option<u64>,
) -> (Arc<Model>, Arc<AtomicU64>) {
    fake_daemon_failing(on_fetch, panic_on, |_| false)
}

/// [`fake_daemon`] whose fetch number `n` reports a failed refresh when
/// `fails(n)`. Every snapshot carries `n` as its job and agent fingerprint.
fn fake_daemon_failing(
    on_fetch: impl Fn(u64) + Send + Sync + 'static,
    panic_on: Option<u64>,
    fails: impl Fn(u64) -> bool + Send + Sync + 'static,
) -> (Arc<Model>, Arc<AtomicU64>) {
    let calls = Arc::new(AtomicU64::new(0));
    let seen = calls.clone();
    let fetch: Fetch = Box::new(move |_| {
        let n = seen.fetch_add(1, Ordering::SeqCst) + 1;
        on_fetch(n);
        if panic_on == Some(n) {
            panic!("fetch {n} unwound");
        }
        DaemonSnap {
            at: Instant::now(),
            outcomes: Default::default(),
            jobs_fp: Some(n),
            // A failed fetch carries the real stand-in the fetcher builds.
            agents: if fails(n) {
                agents_payload_typed(Path::new("/nonexistent/state"), None, None)
            } else {
                versioned(n)
            },
            agents_fp: Some(n),
            approvals: Arc::new(Default::default()),
            failed: fails(n),
            agents_down: fails(n),
        }
    });
    (
        Arc::new(Model::new(
            Path::new("/nonexistent/state"),
            Path::new("/nonexistent/pm"),
            fetch,
        )),
        calls,
    )
}

struct FetchGate {
    entered: mpsc::Receiver<()>,
    release: mpsc::Sender<()>,
}

impl FetchGate {
    fn wait(&self) {
        self.entered
            .recv_timeout(Duration::from_secs(5))
            .expect("fetch never entered");
    }
}

impl Drop for FetchGate {
    fn drop(&mut self) {
        let _ = self.release.send(());
    }
}

fn fetch_gate(call: u64) -> (impl Fn(u64) + Send + Sync, FetchGate) {
    let (entered_tx, entered) = mpsc::channel();
    let (release, release_rx) = mpsc::channel();
    let release_rx = Mutex::new(release_rx);
    let hook = move |n| {
        if n == call {
            entered_tx.send(()).unwrap();
            lock(&release_rx)
                .recv_timeout(Duration::from_secs(5))
                .expect("fetch was not released");
        }
    };
    (hook, FetchGate { entered, release })
}

fn wait_for_joins(model: &Model, count: u64) {
    let deadline = Instant::now() + Duration::from_secs(5);
    while model.daemon_joins.load(Ordering::Relaxed) < count {
        assert!(
            Instant::now() < deadline,
            "readers never joined the parked fetch"
        );
        std::thread::sleep(Duration::from_millis(1));
    }
}

fn write_tracker_change(pm: &Path) {
    let stamp = dir_mtime(pm).unwrap_or_else(SystemTime::now) + Duration::from_secs(1);
    let path = pm.join("note.md");
    std::fs::write(&path, "x").unwrap();
    std::fs::File::open(path)
        .unwrap()
        .set_times(std::fs::FileTimes::new().set_modified(stamp))
        .unwrap();
}

#[test]
fn concurrent_cold_reads_share_one_daemon_fetch() {
    let (on_fetch, parked) = fetch_gate(1);
    let (model, calls) = fake_daemon(on_fetch, None);
    let barrier = Arc::new(std::sync::Barrier::new(8));
    let readers: Vec<_> = (0..8)
        .map(|_| {
            let (m, b) = (model.clone(), barrier.clone());
            std::thread::spawn(move || {
                b.wait();
                m.agents()["totals"]["queued"].clone()
            })
        })
        .collect();
    parked.wait();
    wait_for_joins(&model, 7);
    drop(parked);
    for reader in readers {
        assert_eq!(reader.join().unwrap(), 1);
    }
    assert_eq!(calls.load(Ordering::SeqCst), 1);
    assert_eq!(model.stats()["daemon_builds"], 1);
    assert_eq!(model.stats()["daemon_joins"], 7);
}

#[test]
fn a_watched_read_serves_the_kept_snapshot_while_a_refresh_is_slow() {
    let (on_fetch, parked) = fetch_gate(2);
    let (model, calls) = fake_daemon(on_fetch, None);
    lock(&model.hub).running = true;
    assert_eq!(model.agents()["totals"]["queued"], 1);
    let refresh = {
        let m = model.clone();
        std::thread::spawn(move || m.fetch_shared())
    };
    parked.wait();
    let asked = Instant::now();
    let served = model.agents();
    assert!(
        asked.elapsed() < Duration::from_millis(500),
        "a read waited on the slow refresh"
    );
    assert_eq!(served["totals"]["queued"], 1);
    assert!(served["snapshot_age_secs"].as_f64().unwrap() > 0.0);
    drop(parked);
    assert_eq!(
        refresh
            .join()
            .unwrap()
            .agents
            .totals
            .as_ref()
            .unwrap()
            .queued,
        2
    );
    assert_eq!(model.agents()["totals"]["queued"], 2);
    assert_eq!(calls.load(Ordering::SeqCst), 2);
}

#[test]
fn a_fetch_started_before_a_write_never_overwrites_the_post_write_view() {
    let (on_fetch, parked) = fetch_gate(1);
    let (model, calls) = fake_daemon(on_fetch, None);
    lock(&model.hub).running = true;
    let before_write = {
        let m = model.clone();
        std::thread::spawn(move || m.agents()["totals"]["queued"].clone())
    };
    parked.wait();
    model.invalidate();
    assert_eq!(
        model.agents()["totals"]["queued"],
        2,
        "the write must not join the older fetch"
    );
    drop(parked);
    assert_eq!(before_write.join().unwrap(), 1);
    assert_eq!(
        model.agents()["totals"]["queued"],
        2,
        "the late older fetch must not be kept"
    );
    assert_eq!(calls.load(Ordering::SeqCst), 2);
}

fn blank_watch() -> Watch {
    Watch {
        tracker: None,
        delivery: 0,
        jobs: None,
        agents: None,
        monitoring: None,
        threads: None,
        master: None,
        cards: HashMap::new(),
        plans: HashMap::new(),
        rows: HashMap::new(),
        projects: None,
        overview: None,
        at: None,
        refresh_error: false,
        cards_stale: false,
    }
}

#[test]
fn the_first_stream_subscriber_joins_the_shared_fetch() {
    let (on_fetch, parked) = fetch_gate(1);
    let (model, calls) = fake_daemon(on_fetch, None);
    let reader = {
        let m = model.clone();
        std::thread::spawn(move || m.agents()["totals"]["queued"].clone())
    };
    parked.wait();
    let subscriber = {
        let m = model.clone();
        std::thread::spawn(move || m.subscribe())
    };
    wait_for_joins(&model, 1);
    drop(parked);
    let _rx = subscriber.join().unwrap();
    assert_eq!(reader.join().unwrap(), 1);
    assert_eq!(
        calls.load(Ordering::SeqCst),
        1,
        "the stream baseline must not build a second snapshot"
    );
    assert_eq!(model.stats()["daemon_joins"], 1);
}

#[test]
fn a_failed_refresh_keeps_the_last_good_snapshot_and_says_so() {
    let (model, calls) = fake_daemon_failing(|_| {}, None, |n| n == 2);
    lock(&model.hub).running = true;
    let good = model.agents();
    assert_eq!(good["totals"]["queued"], 1);
    assert_eq!(good["refresh_error"], false);
    let failed = model.fetch_shared();
    assert_eq!(
        failed.agents.totals.as_ref().unwrap().queued,
        1,
        "the failed fetch replaced last-good"
    );
    let served = model.agents();
    assert_eq!(served["totals"]["queued"], 1);
    assert_eq!(
        served["daemon"], "unreachable",
        "the board must show the daemon offline while last-good is served"
    );
    assert_eq!(served["refresh_error"], true);
    assert_eq!(served["stale"], true);
    assert_eq!(calls.load(Ordering::SeqCst), 2);
    // The next good fetch clears the error.
    assert_eq!(
        model.fetch_shared().agents.totals.as_ref().unwrap().queued,
        3
    );
    assert_eq!(model.agents()["refresh_error"], false);
}

#[test]
fn the_agent_meta_frame_carries_no_profile_job() {
    let fetch: Fetch = Box::new(|_| DaemonSnap {
        at: Instant::now(),
        outcomes: Default::default(),
        jobs_fp: Some(1),
        agents: AgentsPayload {
            profiles: vec![serde_json::json!({
                "id": "dev-1", "alias": "dev-1", "job": "PRIVATE STANDING JOB",
                "runtimes": [],
            })],
            ..versioned(1)
        },
        agents_fp: Some(1),
        approvals: Arc::new(Default::default()),
        failed: false,
        agents_down: false,
    });
    let model = Arc::new(Model::new(
        Path::new("/nonexistent/state"),
        Path::new("/nonexistent/pm"),
        fetch,
    ));
    let mut watch = blank_watch();
    let mut frames = Vec::new();
    model.tick(&mut watch, &mut frames);
    let meta = frames
        .iter()
        .find(|f| f.starts_with("event: agent_meta\n"))
        .unwrap_or_else(|| panic!("no agent_meta: {frames:?}"));
    assert!(
        meta.contains("dev-1"),
        "the profile still rides the frame: {meta}"
    );
    assert!(!meta.contains("PRIVATE STANDING JOB"), "job leaked: {meta}");
}

#[test]
fn the_stream_reports_an_unreachable_daemon_over_last_good_rows() {
    let (model, _) = fake_daemon_failing(|_| {}, None, |n| n == 2);
    let mut watch = blank_watch();
    let mut frames = Vec::new();
    model.tick(&mut watch, &mut frames);
    frames.clear();
    model.tick(&mut watch, &mut frames);
    let meta = frames
        .iter()
        .find(|f| f.starts_with("event: agent_meta\n"))
        .unwrap_or_else(|| panic!("no agent_meta: {frames:?}"));
    assert!(meta.contains("\"daemon\":\"unreachable\""), "{meta}");
    assert!(meta.contains("\"refresh_error\":true"), "{meta}");
}

#[test]
fn the_watcher_publishes_nothing_for_a_failed_refresh() {
    let (model, _) = fake_daemon_failing(|_| {}, None, |n| n == 2);
    let mut watch = blank_watch();
    let mut frames = Vec::new();
    model.tick(&mut watch, &mut frames);
    assert_eq!(watch.agents, Some(1));
    // A write drops last-good; the next fetch fails with nothing to
    // fall back on, so the stream keeps what it published.
    model.invalidate();
    frames.clear();
    model.tick(&mut watch, &mut frames);
    assert_eq!(watch.agents, Some(1), "published an unreachable stand-in");
    assert!(
        frames
            .iter()
            .all(|f| !f.starts_with("event: agent\n") && !f.contains("totals")),
        "{frames:?}"
    );
    model.tick(&mut watch, &mut frames);
    assert_eq!(watch.agents, Some(3));
}

#[test]
fn the_watcher_never_publishes_a_build_a_write_overtook() {
    // Fetch 1 (the watcher's) is slow; a write lands while it runs and
    // a post-write read builds fetch 2 and keeps it. Fetch 1 ends
    // afterwards: the cache refuses it, and the watcher must not
    // publish it after the newer view.
    let (on_fetch, parked) = fetch_gate(1);
    let (model, calls) = fake_daemon(on_fetch, None);
    let ticking = {
        let m = model.clone();
        std::thread::spawn(move || {
            let mut watch = blank_watch();
            let mut frames = Vec::new();
            m.tick(&mut watch, &mut frames);
            (watch.agents, watch.at)
        })
    };
    parked.wait();
    model.invalidate();
    let post_write = model.agents();
    assert_eq!(post_write["totals"]["queued"], 2);
    drop(parked);
    let (published, _) = ticking.join().unwrap();
    assert_ne!(published, Some(1), "published the pre-write build");
    assert_eq!(published, Some(3), "the watcher fetches a current view");
    assert_eq!(calls.load(Ordering::SeqCst), 3);
}

#[test]
fn a_daemon_outage_after_a_marked_change_still_streams_tracker_frames() {
    // Fetch 1 (an HTTP read's) is slow and good; the tick joins it and
    // marks the change it finds, so the kept snapshot predates the
    // mark. The daemon then goes down: every later fetch fails.
    let tmp = tempfile::TempDir::new().unwrap();
    let pm = tmp.path().join("pm");
    std::fs::create_dir_all(&pm).unwrap();
    let calls = Arc::new(AtomicU64::new(0));
    let seen = calls.clone();
    let (on_fetch, parked) = fetch_gate(1);
    let fetch: Fetch = Box::new(move |_| {
        let n = seen.fetch_add(1, Ordering::SeqCst) + 1;
        on_fetch(n);
        DaemonSnap {
            at: Instant::now(),
            outcomes: Default::default(),
            jobs_fp: (n == 1).then_some(n),
            agents: if n > 1 {
                agents_payload_typed(Path::new("/nonexistent/state"), None, None)
            } else {
                versioned(n)
            },
            agents_fp: (n == 1).then_some(n),
            approvals: Arc::new(Default::default()),
            failed: n > 1,
            agents_down: n > 1,
        }
    });
    let model = Arc::new(Model::new(Path::new("/nonexistent/state"), &pm, fetch));
    let reader = {
        let m = model.clone();
        std::thread::spawn(move || m.agents())
    };
    parked.wait();
    let mut watch = blank_watch();
    watch.tracker = dir_mtime(&pm);
    let mut frames = Vec::new();
    let ticking = {
        let m = model.clone();
        std::thread::spawn(move || {
            m.tick(&mut watch, &mut frames);
            (watch, frames)
        })
    };
    wait_for_joins(&model, 1);
    drop(parked);
    let (mut watch, mut frames) = ticking.join().unwrap();
    reader.join().unwrap();
    assert_eq!(watch.agents, Some(1));
    write_tracker_change(&pm);
    frames.clear();
    let before = calls.load(Ordering::SeqCst);
    model.tick(&mut watch, &mut frames);
    assert!(
        frames.iter().any(|f| f.starts_with("event: issues\n")),
        "the outage silenced the tracker frames: {frames:?}"
    );
    assert!(
        frames.iter().any(|f| f.starts_with("event: agent_meta\n")
            && f.contains("\"refresh_error\":true")
            && f.contains("\"daemon\":\"unreachable\"")),
        "the refresh error was not streamed: {frames:?}"
    );
    assert!(
        calls.load(Ordering::SeqCst) - before <= 1,
        "a down daemon was fetched more than once in one tick"
    );
}

/// A tracker with card CAD-1 bound to agent `w` by the daemon, and a
/// switch that makes every daemon fetch fail with the real stand-in.
#[allow(clippy::type_complexity)]
fn outage_fixture() -> (
    tempfile::TempDir,
    Arc<Model>,
    Arc<std::sync::atomic::AtomicBool>,
    Box<dyn Fn(&str)>,
) {
    let tmp = tempfile::TempDir::new().unwrap();
    let pm = Pm::init(&tmp.path().join("pm")).unwrap();
    issue_write::project_add(&pm, "cadence", "CAD", &[], &[], &[], None).unwrap();
    let pm_dir = pm.dir.clone();
    let write_card = move |title: &str| {
        let stamp = dir_mtime(&pm_dir).unwrap() + Duration::from_secs(1);
        let dir = pm_dir.join("cadence").join("CAD-1");
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(
            dir.join("issue.md"),
            format!(
                "---\nid: CAD-1\ntitle: {title}\nstatus: backlog\npriority: P2\n\
                     created: 2026-01-01T00:00:00Z\n---\n\nbody\n"
            ),
        )
        .unwrap();
        std::fs::File::open(dir.join("issue.md"))
            .unwrap()
            .set_times(std::fs::FileTimes::new().set_modified(stamp))
            .unwrap();
    };
    write_card("first");
    let second = pm.dir.join("cadence").join("CAD-2");
    std::fs::create_dir_all(&second).unwrap();
    std::fs::write(
        second.join("issue.md"),
        "---\nid: CAD-2\ntitle: other\nstatus: backlog\npriority: P2\n\
             created: 2026-01-01T00:00:00Z\n---\n\nbody\n",
    )
    .unwrap();
    let down = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let is_down = down.clone();
    let second_dir = second.clone();
    let fetch: Fetch = Box::new(move |_| {
        let failed = is_down.load(Ordering::SeqCst);
        // Agent `x` exists while card CAD-2 does.
        let row = |alias: &str| AgentRow {
            alias: alias.to_string(),
            ..AgentRow::default()
        };
        let mut agents = vec![row("w")];
        if second_dir.exists() {
            agents.push(row("x"));
        }
        DaemonSnap {
            at: Instant::now(),
            outcomes: Default::default(),
            jobs_fp: (!failed).then_some(1),
            agents: if failed {
                agents_payload_typed(Path::new("/nonexistent/state"), None, None)
            } else {
                AgentsPayload {
                    daemon: DaemonReach::Reachable,
                    agents,
                    totals: None,
                    by_issue: BTreeMap::from([(
                        "CAD-1".to_string(),
                        vec![CardAgent {
                            alias: "w".into(),
                            task: String::new(),
                            task_state: String::new(),
                            state: None,
                            message: None,
                            resume: None,
                        }],
                    )]),
                    profiles: vec![],
                }
            },
            agents_fp: (!failed).then_some(1),
            approvals: Arc::new(Default::default()),
            failed,
            agents_down: failed,
        }
    });
    let model = Arc::new(Model::new(Path::new("/nonexistent/state"), &pm.dir, fetch));
    (tmp, model, down, Box::new(write_card))
}

const TRACKER_TEST_TIMEOUT: Duration = Duration::from_secs(5);

#[derive(PartialEq)]
pub(super) enum TrackerPoint {
    BeforeLock,
    AfterWalk,
}

struct TrackerPause {
    point: TrackerPoint,
    reached: Sender<()>,
    resume: Receiver<()>,
}

std::thread_local! {
    static TRACKER_PAUSE: std::cell::Cell<Option<TrackerPause>> =
        const { std::cell::Cell::new(None) };
}

pub(super) fn pause_tracker(point: TrackerPoint) {
    if let Some(pause) = TRACKER_PAUSE.take() {
        if point == pause.point {
            pause.reached.send(()).unwrap();
            pause.resume.recv_timeout(TRACKER_TEST_TIMEOUT).unwrap();
        } else {
            TRACKER_PAUSE.set(Some(pause));
        }
    }
}

#[test]
fn tracker_reuses_a_scan_only_for_reads_already_waiting_when_it_started() {
    let (tmp, model, _, _) = outage_fixture();
    let pm = Pm::at(&tmp.path().join("pm")).unwrap();
    let path = pm.dir.join("cadence/CAD-1/issue.md");
    let issue = std::fs::read_to_string(&path).unwrap();
    let replace_title = |title_line: &str| {
        let next = path.with_extension("next");
        std::fs::write(&next, issue.replace("title: first", title_line)).unwrap();
        std::fs::rename(next, &path).unwrap();
    };

    std::thread::scope(|scope| {
        let (model, pm) = (&model, &pm);
        let read_at = |point| {
            let (reached, paused) = mpsc::channel();
            let (resume, released) = mpsc::channel();
            let reader = scope.spawn(move || {
                TRACKER_PAUSE.set(Some(TrackerPause {
                    point,
                    reached,
                    resume: released,
                }));
                model.tracker_views(pm).1
            });
            paused.recv_timeout(TRACKER_TEST_TIMEOUT).unwrap();
            (reader, resume)
        };

        let (waiting, resume_waiting) = read_at(TrackerPoint::BeforeLock);
        let (scanning, resume_scan) = read_at(TrackerPoint::AfterWalk);
        replace_title("title: after");
        let (later, resume_later) = read_at(TrackerPoint::BeforeLock);

        resume_scan.send(()).unwrap();
        assert_eq!(scanning.join().unwrap()[0].issue.front.title, "first");
        resume_waiting.send(()).unwrap();
        assert_eq!(waiting.join().unwrap()[0].issue.front.title, "first");
        resume_later.send(()).unwrap();
        assert_eq!(later.join().unwrap()[0].issue.front.title, "after");
    });

    // A reader tied with the scan start may have arrived second.
    replace_title("title: third");
    let mut tracker = lock(&model.tracker);
    let scan_started = tracker.scan_started.unwrap();
    tracker.refresh(&pm.dir, scan_started);
    let (_, tied) = tracker.views(&pm, None, None, None);
    assert_eq!(tied[0].issue.front.title, "third");
}

fn issue_frames(frames: &[Arc<str>]) -> Vec<String> {
    frames
        .iter()
        .filter(|f| f.starts_with("event: issue\n"))
        .map(|f| f.to_string())
        .collect()
}

#[test]
fn issue_detail_replies_require_reader_proof_for_jobs_and_agents() {
    let (_tmp, fixture, _down, _write_card) = outage_fixture();
    let pm = Pm::at(&fixture.pm_dir).unwrap();
    let fetch: Fetch = Box::new(move |state| {
        let mut snap = (fixture.fetch)(state);
        snap.outcomes
            .insert("CAD-1".into(), board::JobOutcome::Status("doing"));
        snap
    });
    let model = Model::new(Path::new("/nonexistent/state"), &pm.dir, fetch);
    let card = |actor| {
        let reply = model.reply_board(&pm, actor);
        let by_id = reply.by_id();
        reply.card(&reply.ctx(&by_id), by_id["CAD-1"])
    };
    let operator = card("operator");
    assert_eq!(operator["agents"][0]["alias"], "w");
    assert_eq!(operator["status"], "doing");
    let member = card("users/granted");
    assert!(member.get("agents").is_none());
    assert_eq!(member["status"], "backlog");
    assert_eq!(member["ready"], false);
}

#[test]
fn cards_changed_during_an_outage_are_rebuilt_with_their_bindings_on_recovery() {
    let (tmp, model, down, write_card) = outage_fixture();
    let mut watch = blank_watch();
    let mut frames = Vec::new();
    model.tick(&mut watch, &mut frames);
    assert!(
        issue_frames(&frames)
            .iter()
            .any(|f| f.contains("\"alias\":\"w\"")),
        "{frames:?}"
    );
    // A board write drops last-good; the daemon then goes down and a
    // tracker change lands.
    model.invalidate();
    down.store(true, Ordering::SeqCst);
    write_card("second");
    std::fs::write(tmp.path().join("pm").join("note.md"), "x").unwrap();
    frames.clear();
    model.tick(&mut watch, &mut frames);
    assert!(
        issue_frames(&frames).is_empty(),
        "a card built from the stand-in went out: {frames:?}"
    );
    // The daemon is back with the same data: the card is rebuilt.
    down.store(false, Ordering::SeqCst);
    frames.clear();
    model.tick(&mut watch, &mut frames);
    let rebuilt = issue_frames(&frames);
    assert!(
        rebuilt
            .iter()
            .any(|f| f.contains("\"alias\":\"w\"") && f.contains("second")),
        "recovery left the card stripped: {frames:?}"
    );
}

#[test]
fn a_client_that_refetched_mid_outage_gets_cards_and_agents_upserted_on_recovery() {
    let (_tmp, model, down, _write_card) = outage_fixture();
    let mut watch = blank_watch();
    let mut frames = Vec::new();
    model.tick(&mut watch, &mut frames);
    // Nothing changes on disk during the outage; the client's own
    // `/api/issues` read is built from the stand-in.
    model.invalidate();
    down.store(true, Ordering::SeqCst);
    frames.clear();
    model.tick(&mut watch, &mut frames);
    assert!(issue_frames(&frames).is_empty(), "{frames:?}");
    let pm = Pm::at(&model.pm_dir).unwrap();
    let read = model.board(&pm, None);
    assert!(
        !read.by_issue.contains_key("CAD-1"),
        "the read was not stripped"
    );
    assert_eq!(
        model.agents()["agents"],
        json!([]),
        "the read was not empty"
    );
    down.store(false, Ordering::SeqCst);
    frames.clear();
    model.tick(&mut watch, &mut frames);
    assert!(
        issue_frames(&frames)
            .iter()
            .any(|f| f.contains("\"alias\":\"w\"")),
        "the stripped cards were never repaired: {frames:?}"
    );
    assert!(
        frames
            .iter()
            .any(|f| f.starts_with("event: agent\n") && f.contains("\"alias\":\"w\"")),
        "the emptied agent list was never repaired: {frames:?}"
    );
}

#[test]
fn what_was_removed_during_an_outage_is_deleted_on_recovery() {
    let (tmp, model, down, _write_card) = outage_fixture();
    let mut watch = blank_watch();
    let mut frames = Vec::new();
    model.tick(&mut watch, &mut frames);
    assert!(
        issue_frames(&frames).iter().any(|f| f.contains("CAD-2")),
        "{frames:?}"
    );
    model.invalidate();
    down.store(true, Ordering::SeqCst);
    std::fs::remove_dir_all(tmp.path().join("pm").join("cadence").join("CAD-2")).unwrap();
    for _ in 0..2 {
        frames.clear();
        model.tick(&mut watch, &mut frames);
        assert!(issue_frames(&frames).is_empty(), "{frames:?}");
    }
    down.store(false, Ordering::SeqCst);
    frames.clear();
    model.tick(&mut watch, &mut frames);
    let deleted = |kind: &str, id: &str| {
        frames.iter().any(|f| {
            f.starts_with(&format!("event: {kind}\n"))
                && f.contains("\"op\":\"delete\"")
                && f.contains(id)
        })
    };
    assert!(deleted("issue", "CAD-2"), "ghost card: {frames:?}");
    assert!(deleted("agent", "\"x\""), "ghost agent: {frames:?}");
    assert!(
        issue_frames(&frames)
            .iter()
            .any(|f| f.contains("CAD-1") && f.contains("\"alias\":\"w\"")),
        "survivor not upserted: {frames:?}"
    );
}

#[test]
fn a_tick_skips_a_snapshot_older_than_the_one_it_published() {
    let (model, _) = fake_daemon(|_| {}, None);
    let mut watch = blank_watch();
    let mut frames = Vec::new();
    model.tick(&mut watch, &mut frames);
    let published = watch.agents;
    watch.at = Some(Instant::now() + Duration::from_secs(60));
    model.tick(&mut watch, &mut frames);
    assert_eq!(watch.agents, published, "an older snapshot was published");
}

#[test]
fn a_waiter_retries_when_the_fetch_it_joined_unwinds() {
    let (on_fetch, parked) = fetch_gate(1);
    let (model, calls) = fake_daemon(on_fetch, Some(1));
    let crashing = {
        let m = model.clone();
        std::thread::spawn(move || m.agents())
    };
    parked.wait();
    let waiter = {
        let m = model.clone();
        std::thread::spawn(move || m.agents())
    };
    wait_for_joins(&model, 1);
    drop(parked);
    assert_eq!(waiter.join().unwrap()["totals"]["queued"], 2);
    assert!(crashing.join().is_err());
    assert_eq!(calls.load(Ordering::SeqCst), 2);
}

#[test]
fn folder_stamp_moves_on_every_input_the_loader_reads() {
    let tmp = tempfile::TempDir::new().unwrap();
    let dir = tmp.path().join("CAD-1");
    fixture(&dir);
    let s0 = folder_stamp(&dir);
    assert_eq!(s0, folder_stamp(&dir), "stable while nothing moves");

    std::fs::write(dir.join("issue.md"), "ab").unwrap();
    let s1 = folder_stamp(&dir);
    assert_ne!(s0, s1, "issue.md edit");

    std::fs::write(dir.join("comments").join("c.md"), "x").unwrap();
    let s2 = folder_stamp(&dir);
    assert_ne!(s1, s2, "new comment");

    std::fs::write(dir.join("comments").join("c.md"), "xy").unwrap();
    let s3 = folder_stamp(&dir);
    assert_ne!(s2, s3, "comment edited in place");

    std::fs::write(dir.join("artifacts").join("a.txt"), "1").unwrap();
    let s4 = folder_stamp(&dir);
    assert_ne!(s3, s4, "new artifact");

    // Same size, same content length — a rename-over still moves the
    // inode, which is how `issue::write` replaces issue.md.
    std::fs::write(dir.join("next.md"), "ab").unwrap();
    std::fs::rename(dir.join("next.md"), dir.join("issue.md")).unwrap();
    assert_ne!(s4, folder_stamp(&dir), "atomic replace");
}

#[test]
fn stable_row_drops_only_the_ticking_fields() {
    let row = json!({
        "alias": "w", "state": "busy", "stalled": false,
        "silent_secs": 12, "ended_secs": 3,
        "awaiting_report": {"message": "m", "since_secs": 40, "remaining_secs": 20},
        "inbox_health": {"unread": 2, "idle_secs": 9, "oldest_unread_age_secs": 9,
                         "warning": "oldest 9s", "stale": false},
    });
    let later = json!({
        "alias": "w", "state": "busy", "stalled": false,
        "silent_secs": 13, "ended_secs": 4,
        "awaiting_report": {"message": "m", "since_secs": 41, "remaining_secs": 19},
        "inbox_health": {"unread": 2, "idle_secs": 10, "oldest_unread_age_secs": 10,
                         "warning": "oldest 10s", "stale": false},
    });
    assert_eq!(value_fp(&stable_row(&row)), value_fp(&stable_row(&later)));
    let mut moved = later.clone();
    moved["inbox_health"]["unread"] = json!(3);
    assert_ne!(value_fp(&stable_row(&row)), value_fp(&stable_row(&moved)));
    moved = later;
    moved["stalled"] = json!(true);
    assert_ne!(value_fp(&stable_row(&row)), value_fp(&stable_row(&moved)));
}

#[test]
fn mailbox_backlog_age_ticks_but_the_backlog_still_moves() {
    let mailbox = |queued: i64, oldest: Option<f64>, age: Option<f64>| {
        json!({"alias": "box", "inbox": {
            "state": if queued > 0 { "backlog" } else { "idle" },
            "queued": queued,
            "oldest_created_at": oldest,
            "oldest_age_secs": age,
        }})
    };
    let one = mailbox(1, Some(100.0), Some(5.0));
    // The clock alone: no change.
    assert_eq!(
        value_fp(&stable_row(&one)),
        value_fp(&stable_row(&mailbox(1, Some(100.0), Some(6.0))))
    );
    // A new message queued: a change.
    assert_ne!(
        value_fp(&stable_row(&one)),
        value_fp(&stable_row(&mailbox(2, Some(100.0), Some(6.0))))
    );
    // The backlog drained: a change.
    assert_ne!(
        value_fp(&stable_row(&one)),
        value_fp(&stable_row(&mailbox(0, None, None)))
    );
}

#[test]
fn aggregate_changes_follow_visible_semantics_not_display_clocks() {
    let projects = json!({"projects": [{"key": "cadence", "issues": 12}]});
    let overview = json!({"generated_at": 10, "projects": [{"key": "cadence", "open_by_status": {"doing": 2}, "oldest_review_age": 10}],
            "needs_me": [{"title": "proposed plan title", "age": 10, "audience": "operator", "summary": "needs decision"}],
            "recent_updates": [{"title": "recent title", "since": 10}], "signed_in": true});
    let mut ticking = overview.clone();
    ticking["generated_at"] = json!(20);
    ticking["projects"][0]["oldest_review_age"] = json!(20);
    ticking["needs_me"][0]["age"] = json!(20);
    assert_eq!(aggregate_fp(&overview), aggregate_fp(&ticking));
    let project_fp = Some(value_fp(&projects));
    let fp = Some(aggregate_fp(&overview));
    assert_eq!(
        aggregate_frame(project_fp, project_fp, fp, Some(aggregate_fp(&ticking))),
        frame("aggregates", &json!({"resources": []})),
        "duplicate aggregate snapshots do not cause collection reads"
    );
    for path in ["title", "audience", "summary"] {
        let mut changed = overview.clone();
        changed["needs_me"][0][path] = json!("changed");
        assert_ne!(
            aggregate_fp(&overview),
            aggregate_fp(&changed),
            "actionable {path} stays in fingerprint"
        );
    }
    let mut below = overview.clone();
    below["needs_me"][0]["age"] = json!(14 * 86400 - 1);
    let mut above = below.clone();
    above["needs_me"][0]["age"] = json!(14 * 86400 + 1);
    assert_eq!(
        aggregate_frame(
            project_fp,
            project_fp,
            Some(aggregate_fp(&below)),
            Some(aggregate_fp(&above))
        ),
        frame("aggregates", &json!({"resources": ["overview"]})),
        "otherwise identical real-shaped Needs-you row crosses Old boundary"
    );
    let mut reordered = overview.clone();
    reordered["needs_me"]
        .as_array_mut()
        .unwrap()
        .push(json!({"kind": "other", "age": 11, "subject": {"kind": "issue", "id": "CAD-7"}}));
    let mut changed_order = reordered.clone();
    changed_order["needs_me"][0]["age"] = json!(12);
    assert_ne!(
        aggregate_fp(&reordered),
        aggregate_fp(&changed_order),
        "age-based rail ordering remains actionable"
    );
    let mut unknown_age = overview.clone();
    unknown_age["future_extension"] = json!({"age": 10});
    let mut changed_unknown = unknown_age.clone();
    changed_unknown["future_extension"]["age"] = json!(20);
    assert_ne!(
        aggregate_fp(&unknown_age),
        aggregate_fp(&changed_unknown),
        "unknown age fields are preserved"
    );
    let mut oldest_changed = overview.clone();
    oldest_changed["projects"][0]["oldest_review_age"] = json!(5);
    assert_ne!(
        aggregate_fp(&overview),
        aggregate_fp(&oldest_changed),
        "a different oldest review is not a mere display-clock tick"
    );
    let mut changed = overview.clone();
    changed["recent_updates"][0]["title"] = json!("changed recent title");
    assert_ne!(aggregate_fp(&overview), aggregate_fp(&changed));
    changed = overview.clone();
    changed["signed_in"] = json!(false);
    assert_ne!(
        aggregate_fp(&overview),
        aggregate_fp(&changed),
        "session data is retained"
    );
    changed = overview.clone();
    changed["projects"][0]["open_by_status"]["doing"] = json!(3);
    assert_eq!(
        aggregate_frame(project_fp, project_fp, fp, Some(aggregate_fp(&changed))),
        frame("aggregates", &json!({"resources": ["overview"]}))
    );
    let mut count = projects.clone();
    count["projects"][0]["issues"] = json!(13);
    assert_eq!(
        aggregate_frame(project_fp, Some(value_fp(&count)), fp, fp),
        frame("aggregates", &json!({"resources": ["projects"]}))
    );
    assert_eq!(
        aggregate_frame(project_fp, project_fp, None, None),
        frame("aggregates", &json!({"resources": ["overview"]})),
        "hidden overview is conservatively marked invalid"
    );
}

#[test]
fn entity_protocol_preserves_target_and_filters_covered_resources() {
    // Every legacy event kind, not only jobs. Entity clients drop
    // collections the stream already patches, and an issues event
    // also drops the aggregates the aggregates frame owns. Anything
    // else — outbox, app_runs, app_outputs, workflows — must remain.
    // A hardcoded list, so deleting one of those from the filter or
    // from the event's resource set fails here.
    let kept = [
        (
            "issues",
            &[
                "workflows",
                "apps",
                "app",
                "app_runs",
                "outbox",
                "app_outputs",
                // CAD-1950: a project's recorded policy is its own read,
                // not a collection the entity frame patches.
                "projectPolicy",
            ][..],
        ),
        (
            "jobs",
            &["overview", "app_runs", "outbox", "app_outputs"][..],
        ),
        ("agents", &["overview", "outbox", "apps", "app"][..]),
        ("monitoring", &["overview"][..]),
    ];
    for (kind, expect) in kept {
        let text = entity_frame(&legacy_frame(kind));
        let data = text
            .split_once("\ndata: ")
            .map(|(_, tail)| tail.trim())
            .unwrap();
        let value: Value = serde_json::from_str(data).unwrap();
        let got: Vec<&str> = value["resources"]
            .as_array()
            .unwrap()
            .iter()
            .map(|r| r.as_str().unwrap())
            .collect();
        assert_eq!(
            got, expect,
            "{kind} entity frame dropped a covered resource"
        );
        let source = event_resources(kind);
        for dropped in ["issues", "agents", "issue"] {
            if source.contains(&dropped) {
                assert!(
                    !got.contains(&dropped),
                    "{kind} still refetches patched collection {dropped}"
                );
            }
        }
        if kind == "issues" {
            assert!(!got.contains(&"projects") && !got.contains(&"overview"));
        }
    }
    let source = frame(
        "issue",
        &json!({"id": "CAD-1", "op": "upsert", "issue": {"id": "CAD-1"}}),
    );
    let optimized = entity_frame(&source);
    assert!(optimized.contains("\"resource\":\"issue\""));
    assert!(optimized.contains("\"rev\":"));
    assert!(optimized.contains("\"id\":\"CAD-1\""));
    assert_eq!(
        optimized,
        entity_frame(&source),
        "stable revision for stable patch"
    );
}

#[test]
fn ordinary_title_is_not_an_overview_input_but_status_and_rendered_titles_are() {
    let issue = |title: &str, status: &str| {
        let mut issue = board::Issue {
            project: "cadence".into(),
            dir: PathBuf::from("cadence/CAD-2"),
            front: model::Front::new("CAD-2", title, "2026-09-01T00:00:00Z"),
            body: "body".into(),
            comments: vec![],
            artifacts: vec![],
        };
        issue.front.status = status.into();
        issue
    };
    let titled = issue("one", "doing");
    let retitled = issue("two", "doing");
    assert_eq!(
        overview_issue_fp(&titled),
        overview_issue_fp(&retitled),
        "ordinary title edits do not move the overview input"
    );
    let mut done = retitled.clone();
    done.front.status = "done".into();
    assert_ne!(
        overview_issue_fp(&titled),
        overview_issue_fp(&done),
        "status changes the overview input"
    );
    let mut plan = titled.clone();
    plan.front.plan = Some(model::Plan {
        state: "proposed".into(),
        proposed_by: "pm".into(),
        proposed_at: "2026-09-01T00:00:00Z".into(),
        tickets: vec![],
        decided_by: None,
        decided_at: None,
        reason: None,
        workflow: None,
        intake: None,
    });
    let mut plan_retitled = plan.clone();
    plan_retitled.front.title = "renamed plan".into();
    assert_ne!(
        overview_issue_fp(&plan),
        overview_issue_fp(&plan_retitled),
        "a proposed plan renders its title"
    );
    let mut intake = issue("report", "backlog");
    intake.front.tags = vec!["intake".into()];
    let mut intake_retitled = intake.clone();
    intake_retitled.front.title = "renamed report".into();
    assert_ne!(
        overview_issue_fp(&intake),
        overview_issue_fp(&intake_retitled),
        "an intake row renders its title"
    );
}

#[test]
fn warm_overview_inputs_follow_issue_replacements_and_removal() {
    let tmp = tempfile::TempDir::new().unwrap();
    let mut pm = Pm::init(&tmp.path().join("pm")).unwrap();
    issue_write::project_add(&pm, "cadence", "CAD", &[], &[], &[], None).unwrap();
    let notes = tmp.path().join("notes");
    std::fs::create_dir(&notes).unwrap();
    pm.config.notes_dir = notes.to_str().unwrap().into();

    let dir = pm.dir.join("cadence/CAD-1");
    std::fs::create_dir(&dir).unwrap();
    let replace_issue = |title: &str, status: &str, tags: &str| {
        let next = dir.join("next.md");
        std::fs::write(
            &next,
            format!(
                "---\nid: CAD-1\ntitle: {title}\nstatus: {status}\npriority: P2\n\
                     created: 2026-01-01T00:00:00Z\ntags: {tags}\n---\n\nbody\n"
            ),
        )
        .unwrap();
        std::fs::rename(next, dir.join("issue.md")).unwrap();
    };
    let read_inputs = |tracker: &mut Tracker| {
        tracker.refresh(&pm.dir, Instant::now());
        overview_inputs_fp(&pm, tracker, 0)
    };
    let mut tracker = Tracker::default();

    replace_issue("ordinary title", "doing", "[]");
    let first = read_inputs(&mut tracker);
    replace_issue("ordinary rename", "doing", "[]");
    assert_eq!(read_inputs(&mut tracker), first);

    replace_issue("ordinary rename", "backlog", "[]");
    let backlogged = read_inputs(&mut tracker);
    assert_ne!(backlogged, first);
    replace_issue("intake title", "backlog", "[intake]");
    let intake = read_inputs(&mut tracker);
    replace_issue("renamed intake", "backlog", "[intake]");
    let renamed = read_inputs(&mut tracker);
    assert_ne!(renamed, intake);

    std::fs::write(notes.join("note.md"), "test note").unwrap();
    let noted = read_inputs(&mut tracker);
    assert_ne!(noted, renamed);
    std::fs::remove_dir_all(dir).unwrap();
    assert_ne!(read_inputs(&mut tracker), noted);
}

#[test]
fn diff_frames_upsert_changed_and_delete_gone() {
    let old: HashMap<String, u64> = [("CAD-1", 1), ("CAD-2", 2), ("CAD-9", 9)]
        .into_iter()
        .map(|(k, v)| (k.to_string(), v))
        .collect();
    let new: Entities = [
        ("CAD-1", 1, json!({"id": "CAD-1"})),
        ("CAD-2", 3, json!({"id": "CAD-2", "status": "doing"})),
        ("CAD-10", 10, json!({"id": "CAD-10"})),
    ]
    .into_iter()
    .map(|(k, fp, v)| (k.to_string(), (fp, v)))
    .collect();
    let mut frames = Vec::new();
    diff_frames("issue", &old, &new, &mut frames);
    let text: Vec<&str> = frames.iter().map(|f| &**f).collect();
    assert_eq!(
            text,
            vec![
                "event: issue\ndata: {\"id\":\"CAD-2\",\"issue\":{\"id\":\"CAD-2\",\"status\":\"doing\"},\"op\":\"upsert\"}\n\n",
                "event: issue\ndata: {\"id\":\"CAD-10\",\"issue\":{\"id\":\"CAD-10\"},\"op\":\"upsert\"}\n\n",
                "event: issue\ndata: {\"id\":\"CAD-9\",\"op\":\"delete\"}\n\n",
            ]
        );
}

#[test]
fn project_native_agent_feed_orders_attention_stale_and_working() {
    use cadence_core::board_api::AgentRow;

    let mk = |alias: &str| AgentRow {
        alias: alias.into(),
        provider: Some("codex".into()),
        endpoint_kind: Some("cli".into()),
        role: json!("implementer"),
        ..Default::default()
    };

    let mut working = mk("atlas");
    working.running = 1;
    working.on = vec!["CAD-2786".into()];
    working.last_activity = Some(json!("2026-11-25T00:10:00Z"));
    working.message = json!({"summary": "Running UI vitest suite", "created": 1_764_029_200.0});

    let mut stale = mk("lumen");
    stale.running = 1;
    stale.silent_secs = Some(json!(300.0));
    stale.on = vec!["CAD-2780".into()];
    stale.last_activity = Some(json!("2026-11-25T00:05:00Z"));

    let mut fenced = mk("nova");
    fenced.fenced = true;
    fenced.on = vec!["CAD-2781".into()];
    fenced.last_activity = Some(json!("2026-11-25T00:08:00Z"));

    let mut master = mk("master");
    master.running = 1;

    let feed = project_native_agent_feed(&[working, stale, fenced, master]);
    assert_eq!(feed.len(), 3, "master must be filtered from feed_items");
    assert_eq!(feed[0]["alias"], json!("nova"));
    assert_eq!(feed[0]["state"], json!("blocked"));
    assert_eq!(feed[1]["alias"], json!("lumen"));
    assert_eq!(feed[1]["state"], json!("unverifiable"));
    assert_eq!(feed[2]["alias"], json!("atlas"));
    assert_eq!(feed[2]["state"], json!("working"));
    assert_eq!(feed[2]["latest_action"], json!("Running UI vitest suite"));
    assert!(feed[0].get("operator_action").is_none());
}

#[test]
fn project_native_agent_feed_matches_aos759_shared_fixture_contract() {
    use cadence_core::board_api::AgentRow;

    const REQUIRED_KEYS: [&str; 10] = [
        "id",
        "alias",
        "role",
        "state",
        "state_label",
        "task_title",
        "action_verb",
        "latest_action",
        "updated_at",
        "category",
    ];
    const VALID_STATES: [&str; 7] = [
        "action_required",
        "working",
        "monitoring",
        "unverifiable",
        "blocked",
        "completed",
        "failed",
    ];
    const VALID_CATEGORIES: [&str; 4] = ["working", "uploaded", "completed", "external"];

    let fixture_raw = include_str!("../../../ui/tests/fixtures/aos759-agent-feed.fixture.json");
    let fixture_items: Vec<Value> =
        serde_json::from_str(fixture_raw).expect("valid AOS-759 shared fixture JSON");
    assert!(
        fixture_items.len() >= 4,
        "shared fixture covers full state spectrum"
    );

    let mut saw_unverifiable = false;
    let mut saw_operator_action = false;
    for item in &fixture_items {
        for key in REQUIRED_KEYS {
            assert!(
                item.get(key).is_some_and(|v| !v.is_null()),
                "fixture item missing {key}: {item}"
            );
        }
        let st = item["state"].as_str().unwrap();
        let cat = item["category"].as_str().unwrap();
        assert!(VALID_STATES.contains(&st), "unexpected fixture state {st}");
        assert!(
            VALID_CATEGORIES.contains(&cat),
            "unexpected fixture category {cat}"
        );
        if st == "unverifiable" {
            saw_unverifiable = true;
        }
        if let Some(op) = item.get("operator_action").filter(|v| !v.is_null()) {
            saw_operator_action = true;
            assert_eq!(op["kind"], json!("delivery_enqueue"));
            assert_eq!(op["guard"], json!("operator_only_terminal"));
            assert!(op["title"].as_str().is_some_and(|s| !s.is_empty()));
            assert!(op["command"].as_str().is_some_and(|s| !s.is_empty()));
            let sha = op["head_sha"].as_str().unwrap_or_default();
            assert_eq!(sha.len(), 40, "head_sha must be 40-hex");
            assert!(sha.chars().all(|c| c.is_ascii_hexdigit()));
            let gates = op["gates"].as_array().expect("gates array");
            assert!(!gates.is_empty());
            for g in gates {
                assert!(g["name"].as_str().is_some_and(|s| !s.is_empty()));
                assert!(g["status"].as_str().is_some_and(|s| !s.is_empty()));
                assert!(g["ok"].is_boolean());
            }
        }
    }
    assert!(saw_unverifiable, "fixture includes unverifiable state");
    assert!(
        saw_operator_action,
        "fixture includes read-only operator_action shape"
    );

    // Native projection emits the same shared core contract fields without leaking operator_action.
    let mut worker = AgentRow {
        alias: "codex-runner-1".into(),
        provider: Some("codex".into()),
        endpoint_kind: Some("cli".into()),
        role: json!("Backend Engineer"),
        running: 1,
        on: vec!["AOS-759".into()],
        last_activity: Some(json!("2026-11-24T18:55:10Z")),
        message: json!({"summary": "Projecting /api/agents feed_items", "created": 1_764_010_200.0}),
        ..Default::default()
    };
    let mut stale = worker.clone();
    stale.alias = "local-omp-2".into();
    stale.silent_secs = Some(json!(300.0));
    worker.stalled = Some(json!(false));

    let projected = project_native_agent_feed(&[worker, stale]);
    assert_eq!(projected.len(), 2);
    for item in &projected {
        for key in REQUIRED_KEYS {
            assert!(
                item.get(key).is_some_and(|v| !v.is_null()),
                "native item missing {key}: {item}"
            );
        }
        let st = item["state"].as_str().unwrap();
        let cat = item["category"].as_str().unwrap();
        assert!(VALID_STATES.contains(&st));
        assert!(VALID_CATEGORIES.contains(&cat));
        assert!(item.get("operator_action").is_none());
    }
    assert_eq!(projected[0]["alias"], json!("local-omp-2"));
    assert_eq!(projected[0]["state"], json!("unverifiable"));
}
