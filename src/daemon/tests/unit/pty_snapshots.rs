use super::*;
use crate::daemon::actor::snapshots::TurnSnapshots;
use cadence_agent::turn_snapshot;

const TOKEN: &str = "pty-0123456789abcdef0123456789abcdef-turn";

struct SnapshotFixture {
    _dir: tempfile::TempDir,
    shared: Arc<Shared>,
    repo: PathBuf,
    agent: store::Agent,
    message: store::Message,
}

impl SnapshotFixture {
    fn new(kind: &str) -> Self {
        let (dir, shared) = shared();
        let repo = dir.path().join("repo");
        std::fs::create_dir_all(&repo).unwrap();
        let git = |args: &[&str]| {
            let output = std::process::Command::new("git")
                .arg("-C")
                .arg(&repo)
                .args(args)
                .output()
                .unwrap();
            assert!(
                output.status.success(),
                "git {args:?}: {}",
                String::from_utf8_lossy(&output.stderr)
            );
        };
        git(&["init"]);
        git(&["config", "user.name", "Tester"]);
        git(&["config", "user.email", "tester@example.com"]);
        std::fs::write(repo.join("app.txt"), "before\n").unwrap();
        git(&["add", "app.txt"]);
        git(&["commit", "-m", "init"]);
        let id = running_turn(&shared, &repo, "worker", ("claude", kind), Some(GEN), TOKEN);
        let agent = shared.store.agent("worker").unwrap();
        let message = shared.store.message(&id).unwrap().unwrap();
        Self {
            _dir: dir,
            shared,
            repo,
            agent,
            message,
        }
    }

    fn outcome(status: &str, token: &str) -> crate::error::Result<adapter::TurnResult> {
        Ok(adapter::TurnResult {
            turn_id: token.to_string(),
            status: status.to_string(),
            text: String::new(),
            stop_reason: None,
            error: None,
        })
    }

    fn begin(&self, snapshots: &TurnSnapshots) -> cadence_agent::turn_snapshot::CapturedSnapshot {
        snapshots
            .begin(&self.shared.state_dir, &self.agent, &self.message)
            .expect("capture must not be gated")
            .expect("real Git before-image")
    }

    fn submitted(&self, snapshots: &mut TurnSnapshots, token: &str) {
        let before = self.begin(snapshots);
        snapshots.after_adapter(
            &self.shared.store,
            &self.agent,
            &self.message,
            &Self::outcome("submitted", token),
            Some(before),
        );
        self.shared.store.mark_submitted(&self.message).unwrap();
    }

    fn finish(&self, status: &str, via: &str, token: &str) {
        let result = json!({"status": status, "text": "done", "via": via, "turn_id": token});
        assert!(self
            .shared
            .store
            .finish_running(&self.message.id, status, &result, None)
            .unwrap()
            .is_ok());
    }

    fn records(&self) -> Vec<turn_snapshot::TurnSnapshotRecord> {
        turn_snapshot::list(&self.shared.state_dir, &self.repo).unwrap()
    }

    fn snapshot_events(&self) -> Vec<store::Event> {
        self.shared
            .store
            .events_tail("worker", 100)
            .unwrap()
            .into_iter()
            .filter(|event| event.kind == "cadence/turn_snapshot")
            .collect()
    }
}

struct ReportingPty {
    shared: Arc<Shared>,
    repo: PathBuf,
    calls: std::sync::atomic::AtomicUsize,
    early_shutdown: bool,
}

impl ProviderAdapter for ReportingPty {
    fn open(&self, _agent: &Agent) -> Result<adapter::Identity> {
        unreachable!("the queue is given an already-open endpoint")
    }

    fn run_turn(&self, _prompt: &str, id: &str, on_started: &dyn Fn(&str)) -> Result<TurnResult> {
        match self.calls.fetch_add(1, Ordering::SeqCst) {
            0 => {
                assert_eq!(id, "actor-first");
                on_started(TOKEN);
                if self.early_shutdown {
                    std::fs::write(self.repo.join("app.txt"), "before\nearly report edit\n")
                        .unwrap();
                    self.report("result");
                    self.shared.closing.store(true, Ordering::SeqCst);
                }
                SnapshotFixture::outcome("submitted", TOKEN)
            }
            1 => {
                assert_eq!(id, "actor-next");
                let records = turn_snapshot::list(&self.shared.state_dir, &self.repo).unwrap();
                assert_eq!(
                    records.len(),
                    1,
                    "the previous turn must be captured before the next adapter call"
                );
                assert_eq!(records[0].message_id, "actor-first");
                let diff =
                    turn_snapshot::diff(&self.shared.state_dir, &self.repo, "actor-first").unwrap();
                assert!(diff.contains("+late edit"), "{diff}");
                std::fs::write(self.repo.join("app.txt"), "next turn mutation\n").unwrap();
                self.shared.closing.store(true, Ordering::SeqCst);
                Err(Error::pre_write("end test after the next delivery begins"))
            }
            _ => panic!("unexpected extra delivery"),
        }
    }

    fn respond(&self, _request_id: &Value, _result: Value) -> Result<()> {
        unreachable!()
    }

    fn interrupt(&self) {}

    fn disconnected(&self) -> bool {
        assert_eq!(self.calls.load(Ordering::SeqCst), 1);
        let message = self.shared.store.message("actor-first").unwrap().unwrap();
        assert!(message.awaiting_report());
        assert!(turn_snapshot::list(&self.shared.state_dir, &self.repo)
            .unwrap()
            .is_empty());
        let mut managed_agent = self.shared.store.agent("queue-worker").unwrap();
        managed_agent.endpoint_kind = "managed".to_string();
        let mut managed_message = message.clone();
        managed_message.id = "overlapping-managed".to_string();
        assert!(
            matches!(
                TurnSnapshots::default().begin(
                    &self.shared.state_dir,
                    &managed_agent,
                    &managed_message
                ),
                Err(Error::GateRefused(_))
            ),
            "a managed worker must be gated while the PTY owns the checkout"
        );
        self.report("ack");
        assert_eq!(
            self.shared
                .store
                .message("actor-first")
                .unwrap()
                .unwrap()
                .state,
            "running"
        );
        assert!(matches!(
            self.shared.store.take_queued("queue-worker").unwrap(),
            Take::Empty
        ));
        assert!(turn_snapshot::list(&self.shared.state_dir, &self.repo)
            .unwrap()
            .is_empty());
        assert!(!self
            .shared
            .store
            .events_tail("queue-worker", 100)
            .unwrap()
            .iter()
            .any(|e| e.kind == "cadence/turn_snapshot"));
        std::fs::write(self.repo.join("app.txt"), "before\nlate edit\n").unwrap();
        assert_eq!(self.report("result")["state"], "reported");
        assert_eq!(self.report("result")["duplicate"], true);
        false
    }

    fn close(&self) {}
}

impl ReportingPty {
    fn report(&self, kind: &str) -> Value {
        self.shared
            .rpc_message_report(
                &json!({"message": "actor-first", "token": TOKEN, "kind": kind, "text": "done"}),
                0,
            )
            .unwrap()
    }
}

fn run_reporting_actor(f: &SnapshotFixture, early_shutdown: bool) -> Arc<ReportingPty> {
    f.shared
        .store
        .register_agent(&NewAgent {
            alias: "queue-worker",
            provider: "claude",
            endpoint_kind: "pty",
            role: "worker",
            cwd: f.repo.to_str().unwrap(),
            sandbox: "read-only",
            instructions: None,
            params: None,
            team_role: None,
            model_policy: None,
        })
        .unwrap();
    f.shared
        .store
        .set_identity(
            "queue-worker",
            &adapter::Identity {
                thread_id: "thread".into(),
                session_id: "session".into(),
                model: None,
                effort: None,
                pid: 0,
                endpoint: None,
                generation: Some(GEN.into()),
                attach: None,
            },
        )
        .unwrap();
    f.shared.store.set_enabled("queue-worker", true).unwrap();
    f.shared
        .store
        .enqueue("queue-worker", "first", None, "actor-first", "test")
        .unwrap();
    f.shared
        .store
        .enqueue("queue-worker", "next", None, "actor-next", "test")
        .unwrap();
    let ctl = Arc::new(AgentCtl {
        adapter: Mutex::new(None),
        wake: Notify::new(),
        thread: Mutex::new(None),
        stall: Mutex::new(StallWatch::default()),
        cloud_held: AtomicBool::new(false),
    });
    f.shared
        .lifecycle
        .lock()
        .unwrap()
        .agents
        .insert("queue-worker".into(), Arc::clone(&ctl));
    let adapter = Arc::new(ReportingPty {
        shared: Arc::clone(&f.shared),
        repo: f.repo.clone(),
        calls: std::sync::atomic::AtomicUsize::new(0),
        early_shutdown,
    });
    let agent = f.shared.store.agent("queue-worker").unwrap();
    f.shared
        .run_actor_queue("queue-worker", &ctl, agent, adapter.clone())
        .unwrap();
    adapter
}

#[test]
fn pty_ack_waits_for_report_and_late_edit_is_diffable_and_undoable() {
    let f = SnapshotFixture::new("pty");
    let adapter = run_reporting_actor(&f, false);
    assert_eq!(adapter.calls.load(Ordering::SeqCst), 2);
    let mut managed_agent = f.shared.store.agent("queue-worker").unwrap();
    managed_agent.endpoint_kind = "managed".to_string();
    let managed_message = f.shared.store.message("actor-first").unwrap().unwrap();
    let released = TurnSnapshots::default()
        .begin(&f.shared.state_dir, &managed_agent, &managed_message)
        .unwrap();
    assert!(
        released.is_some(),
        "settlement releases the checkout for a managed worker"
    );
    drop(released);
    let events: Vec<_> = f
        .shared
        .store
        .events_tail("queue-worker", 100)
        .unwrap()
        .into_iter()
        .filter(|event| event.kind == "cadence/turn_snapshot")
        .collect();
    assert_eq!(events.len(), 1);
    assert_eq!(events[0].payload["message"], "actor-first");
    std::fs::write(f.repo.join("app.txt"), "before\nlate edit\n").unwrap();
    turn_snapshot::undo(&f.shared.state_dir, &f.repo, "actor-first", false).unwrap();
    assert_eq!(
        std::fs::read_to_string(f.repo.join("app.txt")).unwrap(),
        "before\n"
    );
}

#[test]
fn actor_publishes_report_accepted_before_adapter_return_even_when_closing() {
    let f = SnapshotFixture::new("pty");
    let adapter = run_reporting_actor(&f, true);
    assert_eq!(adapter.calls.load(Ordering::SeqCst), 1);
    let records = f.records();
    assert_eq!(records.len(), 1);
    assert_eq!(records[0].message_id, "actor-first");
    let diff = turn_snapshot::diff(&f.shared.state_dir, &f.repo, "actor-first").unwrap();
    assert!(diff.contains("+early report edit"), "{diff}");
    let events = f.shared.store.events_tail("queue-worker", 100).unwrap();
    assert_eq!(
        events
            .iter()
            .filter(|e| e.kind == "cadence/turn_snapshot")
            .count(),
        1
    );
}

#[test]
fn pty_report_before_adapter_returns_still_finalizes_once() {
    let f = SnapshotFixture::new("pty");
    let mut snapshots = TurnSnapshots::default();
    let before = f.begin(&snapshots);
    std::fs::write(f.repo.join("app.txt"), "before\nearly report edit\n").unwrap();
    f.finish("completed", store::PTY_REPORT_VIA, TOKEN);
    snapshots.after_adapter(
        &f.shared.store,
        &f.agent,
        &f.message,
        &SnapshotFixture::outcome("submitted", TOKEN),
        Some(before),
    );
    snapshots.observe(&f.shared.store);
    snapshots.observe(&f.shared.store);
    assert_eq!(f.records().len(), 1);
    assert_eq!(f.snapshot_events().len(), 1);
    let patch = turn_snapshot::diff(&f.shared.state_dir, &f.repo, &f.message.id).unwrap();
    assert!(patch.contains("+early report edit"), "{patch}");
}

#[test]
fn pty_nonreports_and_mismatched_tokens_drop_the_capture() {
    for (status, via, result_token, submitted_token) in [
        ("unknown", "report_timeout", TOKEN, TOKEN),
        ("interrupted", "stop", TOKEN, TOKEN),
        ("completed", store::PTY_REPORT_VIA, "other-token", TOKEN),
        ("completed", "other_source", TOKEN, TOKEN),
        ("completed", store::PTY_REPORT_VIA, TOKEN, "other-token"),
    ] {
        let f = SnapshotFixture::new("pty");
        let mut snapshots = TurnSnapshots::default();
        f.submitted(&mut snapshots, submitted_token);
        std::fs::write(f.repo.join("app.txt"), "unsettled edit\n").unwrap();
        f.finish(status, via, result_token);
        snapshots.observe(&f.shared.store);
        snapshots.observe(&f.shared.store);
        assert!(
            f.records().is_empty(),
            "{status} {via} {result_token} {submitted_token}"
        );
        assert!(f.snapshot_events().is_empty());
        let fresh = f.begin(&snapshots);
        drop(fresh);
    }
}

#[test]
fn pty_turnless_deliveries_do_not_replace_capture_and_managed_turns_capture() {
    // A stop before the adapter yields any turn token also releases ownership.
    let f = SnapshotFixture::new("pty");
    let mut snapshots = TurnSnapshots::default();
    let before = f.begin(&snapshots);
    let stopped = Err(crate::error::Error::rejected("stopped before token"));
    snapshots.after_adapter(
        &f.shared.store,
        &f.agent,
        &f.message,
        &stopped,
        Some(before),
    );
    snapshots.observe(&f.shared.store);
    assert!(f.records().is_empty());
    assert!(f.snapshot_events().is_empty());
    drop(f.begin(&snapshots));
    let mut snapshots = TurnSnapshots::default();
    for source in [
        "worker_result",
        "worker_notice",
        "job_event",
        store::NUDGE_SOURCE,
    ] {
        let mut turnless = f.message.clone();
        turnless.source = source.to_string();
        assert!(
            snapshots
                .begin(&f.shared.state_dir, &f.agent, &turnless)
                .unwrap()
                .is_none(),
            "{source}"
        );
    }
    f.submitted(&mut snapshots, TOKEN);
    for source in ["worker_result", store::NUDGE_SOURCE] {
        let mut turnless = f.message.clone();
        turnless.source = source.to_string();
        let before = snapshots
            .begin(&f.shared.state_dir, &f.agent, &turnless)
            .unwrap();
        assert!(before.is_none());
        snapshots.after_adapter(
            &f.shared.store,
            &f.agent,
            &turnless,
            &SnapshotFixture::outcome("submitted", "other-token"),
            before,
        );
    }
    std::fs::write(f.repo.join("app.txt"), "before\noriginal turn\n").unwrap();
    f.finish("completed", store::PTY_REPORT_VIA, TOKEN);
    snapshots.observe(&f.shared.store);
    assert_eq!(f.records()[0].message_id, f.message.id);
    assert_eq!(f.snapshot_events().len(), 1);

    let managed = SnapshotFixture::new("managed");
    let mut snapshots = TurnSnapshots::default();
    let before = managed.begin(&snapshots);
    std::fs::write(managed.repo.join("app.txt"), "before\nmanaged edit\n").unwrap();
    snapshots.after_adapter(
        &managed.shared.store,
        &managed.agent,
        &managed.message,
        &SnapshotFixture::outcome("completed", TOKEN),
        Some(before),
    );
    assert_eq!(managed.records().len(), 1);
    assert_eq!(managed.snapshot_events().len(), 1);
    let patch = turn_snapshot::diff(
        &managed.shared.state_dir,
        &managed.repo,
        &managed.message.id,
    )
    .unwrap();
    assert!(patch.contains("+managed edit"), "{patch}");
}

#[test]
fn second_actor_requeues_without_delivering_while_pty_owns_checkout() {
    let f = SnapshotFixture::new("pty");
    let mut snapshots = TurnSnapshots::default();
    f.submitted(&mut snapshots, TOKEN);
    f.shared
        .store
        .register_agent(&NewAgent {
            alias: "other-worker",
            provider: "claude",
            endpoint_kind: "managed",
            role: "worker",
            cwd: f.repo.to_str().unwrap(),
            sandbox: "read-only",
            instructions: None,
            params: None,
            team_role: None,
            model_policy: None,
        })
        .unwrap();
    f.shared.store.set_enabled("other-worker", true).unwrap();
    f.shared
        .store
        .enqueue("other-worker", "other work", None, "other-work", "test")
        .unwrap();
    let ctl = Arc::new(AgentCtl {
        adapter: Mutex::new(None),
        wake: Notify::new(),
        thread: Mutex::new(None),
        stall: Mutex::new(StallWatch::default()),
        cloud_held: AtomicBool::new(false),
    });
    let adapter = Arc::new(ReportingPty {
        shared: Arc::clone(&f.shared),
        repo: f.repo.clone(),
        calls: std::sync::atomic::AtomicUsize::new(0),
        early_shutdown: false,
    });
    let agent = f.shared.store.agent("other-worker").unwrap();
    let events = crate::daemon::test_events::subscribe(&f.shared.state_dir);
    let actor_shared = Arc::clone(&f.shared);
    let actor_ctl = Arc::clone(&ctl);
    let actor_adapter = Arc::clone(&adapter);
    let actor = thread::spawn(move || {
        actor_shared.run_actor_queue("other-worker", &actor_ctl, agent, actor_adapter)
    });
    let gate = events.wait_for(
        crate::daemon::test_events::Event::TurnGateDeferred,
        1,
        Duration::from_secs(10),
    );
    f.shared.store.set_enabled("other-worker", false).unwrap();
    ctl.wake.notify_all();
    actor.join().unwrap().unwrap();
    gate.expect("contended actor must report the gate");
    assert!(f
        .shared
        .store
        .events_tail("other-worker", 100)
        .unwrap()
        .iter()
        .any(|event| event.kind == "gate_wait" && event.payload["message"] == "other-work"));
    assert_eq!(adapter.calls.load(Ordering::SeqCst), 0);
    assert_eq!(
        f.shared.store.message("other-work").unwrap().unwrap().state,
        "queued"
    );
    assert_eq!(
        std::fs::read_to_string(f.repo.join("app.txt")).unwrap(),
        "before\n"
    );
}
