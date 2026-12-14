use super::*;

struct NoProviderCalls;

impl ProviderAdapter for NoProviderCalls {
    fn open(&self, _: &Agent) -> Result<adapter::Identity> {
        unreachable!()
    }

    fn run_turn(&self, _: &str, _: &str, _: &dyn Fn(&str)) -> Result<TurnResult> {
        panic!("unauthorized queued turn reached the provider")
    }

    fn respond(&self, _: &Value, _: Value) -> Result<()> {
        unreachable!()
    }

    fn interrupt(&self) {}

    fn close(&self) {}

    fn disconnected(&self) -> bool {
        true
    }
}

fn reviewer() -> (tempfile::TempDir, Arc<Shared>) {
    let (dir, shared) = shared();
    shared
        .store
        .register_agent(&NewAgent {
            alias: "reviewer",
            provider: "omp",
            endpoint_kind: "managed",
            role: "reviewer",
            cwd: dir.path().to_str().unwrap(),
            sandbox: "read-only",
            instructions: None,
            params: Some(r#"{"omp_review_role":"reviewer"}"#),
            team_role: None,
            model_policy: None,
        })
        .unwrap();
    (dir, shared)
}

#[test]
fn reviewer_rejects_ordinary_and_forged_kickoffs_even_when_reserved() {
    let (_dir, shared) = reviewer();
    shared
        .reserve_review_turn("reviewer", "kickoff", "authorized body", None)
        .unwrap();
    let sender = &|_: &str| Ok(store::Sender::Unattributed);
    for params in [
        json!({"alias":"reviewer", "message":"other", "text":"other"}),
        json!({"alias":"reviewer", "message":"kickoff", "text":"authorized body"}),
        json!({"alias":"reviewer", "message":"steer", "text":"other", "nudge":true}),
        json!({"alias":"reviewer", "message":"followup", "text":"other", "source":"review"}),
    ] {
        assert!(shared.send_as(&params, sender).is_err());
    }
    assert!(shared
        .send_hosted_review_kickoff(&json!({
            "alias":"reviewer", "message":"kickoff", "text":"substituted body"
        }))
        .is_err());
    assert!(shared.store.messages("reviewer").unwrap().is_empty());
}

#[test]
fn prior_queued_message_is_failed_before_provider_admission() {
    let (_dir, shared) = reviewer();
    shared
        .store
        .set_identity(
            "reviewer",
            &adapter::Identity {
                thread_id: "thread".into(),
                session_id: "session".into(),
                model: None,
                effort: None,
                pid: 0,
                endpoint: None,
                generation: Some("generation".into()),
                attach: None,
            },
        )
        .unwrap();
    shared.store.set_enabled("reviewer", true).unwrap();
    shared
        .store
        .enqueue("reviewer", "old", None, "old-id", "user")
        .unwrap();
    shared
        .reserve_review_turn("reviewer", "kickoff", "body", None)
        .unwrap();
    let ctl = Arc::new(AgentCtl {
        adapter: Mutex::new(None),
        wake: Notify::new(),
        thread: Mutex::new(None),
        stall: Mutex::new(StallWatch::default()),
        cloud_held: AtomicBool::new(false),
    });
    let agent = shared.store.agent("reviewer").unwrap();
    let _ = shared.run_actor_queue("reviewer", &ctl, agent, Arc::new(NoProviderCalls));
    assert_eq!(
        shared.store.message("old-id").unwrap().unwrap().state,
        "failed"
    );
}

#[test]
fn prior_queue_and_revocation_cannot_authorize_a_review_turn() {
    let (_dir, shared) = reviewer();
    shared
        .store
        .enqueue("reviewer", "old", None, "old-id", "user")
        .unwrap();
    assert!(shared
        .reserve_review_turn("reviewer", "old-id", "old", None)
        .is_err());
    shared
        .reserve_review_turn("reviewer", "kickoff", "body", None)
        .unwrap();
    assert!(shared
        .check_review_turn("reviewer", "old-id", "old", false)
        .is_err());
    assert!(shared
        .check_review_turn("reviewer", "kickoff", "changed", false)
        .is_err());
    assert!(!shared.is_active_review_turn("reviewer", "kickoff"));
    shared
        .check_review_turn("reviewer", "kickoff", "body", true)
        .unwrap();
    assert!(shared.is_active_review_turn("reviewer", "kickoff"));
    assert!(shared
        .check_review_turn("reviewer", "kickoff", "body", true)
        .is_err());
    assert!(shared
        .reserve_review_turn("reviewer", "kickoff", "body", None)
        .is_err());
    shared.revoke_review_turn("reviewer");
    assert!(!shared.is_active_review_turn("reviewer", "kickoff"));
    assert!(shared
        .check_review_turn("reviewer", "kickoff", "body", true)
        .is_err());
}
