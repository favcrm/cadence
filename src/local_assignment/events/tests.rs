use super::*;

fn inbox(cursor: u64) -> Inbox {
    Inbox {
        version: 1,
        organization_id: "ws_1".into(),
        endpoint: "https://example.test".into(),
        subject_id: "usr_1".into(),
        issuer: "https://issuer.test".into(),
        cursor,
        initialized: true,
        resumed_operation: None,
        selected_operation: None,
        recovery_watermark: None,
        recovery_notice_after: None,
        entries: Vec::new(),
        reread_assignments: false,
    }
}

#[test]
fn review_snapshot_deduplicates_active_claims_and_revokes_obsolete_owners() {
    use std::cell::RefCell;

    let fixture: Value = serde_json::from_str(include_str!(
        "../../../tests/fixtures/agenticos/omp-review-role.json"
    ))
    .unwrap();
    let assignment_id = |n: u32| format!("hla_00000000-0000-4000-8000-{n:012}");
    let claim_id = |n: u32| format!("hlc_00000000-0000-4000-8000-{n:012}");
    let row = |id, generation, claim, state: &str| {
        let mut value = fixture.clone();
        value["assignment_id"] = json!(assignment_id(id));
        value["generation"] = json!(generation);
        value["claim_id"] = json!(claim_id(claim));
        value["client_agent_id"] = json!("worker");
        value["state"] = json!(state);
        parse_assignment(&value).unwrap()
    };
    let owner = |generation, claim| ReviewClaim {
        generation,
        claim_id: claim_id(claim),
    };
    let observed = BTreeMap::from([
        (assignment_id(1), owner(2, 1)),
        (assignment_id(2), owner(2, 2)),
        (assignment_id(3), owner(2, 3)),
        (assignment_id(4), owner(2, 4)),
        (assignment_id(5), owner(2, 5)),
        (assignment_id(6), owner(2, 6)),
    ]);
    let mut rows = vec![
        row(1, 2, 1, "running"),
        row(2, 1, 2, "running"),
        row(3, 2, 3, "result"),
        row(4, 3, 7, "running"),
        row(5, 2, 8, "running"),
        row(7, 1, 9, "running"),
    ];
    let revoked = RefCell::new(Vec::new());
    reconcile_reviews(&mut rows, observed, &|id, claim| {
        revoked.borrow_mut().push((
            id.to_string(),
            claim.map(|claim| (claim.generation, claim.claim_id.clone())),
        ));
    });

    // The only occupied slot is already running: it must not be offered
    // to pickup again, and a stale observation cannot evict its successor.
    assert!(!rows.iter().any(|row| row.assignment_id == assignment_id(1)));
    assert!(!rows.iter().any(|row| row.assignment_id == assignment_id(2)));
    assert!(rows.iter().any(|row| row.assignment_id == assignment_id(7)));
    let mut revoked = revoked.into_inner();
    revoked.sort();
    assert_eq!(
        revoked,
        vec![
            (assignment_id(3), Some((2, claim_id(3)))),
            (assignment_id(4), Some((2, claim_id(4)))),
            (assignment_id(5), Some((2, claim_id(5)))),
            (assignment_id(6), Some((2, claim_id(6)))),
        ]
    );
}

#[test]
fn an_unset_reread_flag_leaves_the_file_readable_by_an_older_client() {
    let text = serde_json::to_string(&inbox(1)).unwrap();
    assert!(!text.contains("reread_assignments"), "{text}");
    assert!(
        !serde_json::from_str::<Inbox>(&text)
            .unwrap()
            .reread_assignments
    );
}

/// Fails on any call: a refused row must settle without the board.
struct NoCalls;

impl CoordHttp for NoCalls {
    fn send(&mut self, _: &str, _: &str, _: Option<&Value>) -> Result<Reply> {
        panic!("a non-dev row reached the board");
    }
}

#[test]
fn a_non_dev_row_settles_through_pickup_and_holds_nothing_back() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::set_permissions(
        dir.path(),
        std::os::unix::fs::PermissionsExt::from_mode(0o700),
    )
    .unwrap();
    let repo = tempfile::tempdir().unwrap();
    let init = std::process::Command::new("git")
        .args(["init", "-q"])
        .current_dir(repo.path())
        .status()
        .unwrap();
    assert!(init.success());
    let mut coord = Coordinator::open(
        NoCalls,
        "ws_1".into(),
        dir.path().into(),
        Some("usr_1".into()),
        Some("https://issuer.test".into()),
        String::new(),
    )
    .ok()
    .unwrap();
    let stored = repo.path().display().to_string();
    coord
        .with_ledger(|ledger| {
            ledger.repo = Some(stored.clone());
            Ok(())
        })
        .unwrap();
    let row = parse_assignment(&json!({
        "version": super::super::VERSION,
        "assignment_id": "hla_00000000-0000-4000-8000-000000000001",
        "organization_id": "ws_1",
        "issue_id": "CAD-1",
        "action": "start",
        "execution": "local",
        "state": "queued",
        "generation": 1,
        "claim_id": null,
        "target": "usr_1",
        "created_by_subject_id": "usr_2",
        "client_agent_id": null,
        "guidance": null,
        "reported_head_sha": null,
        "text": null,
        "kind": "review",
    }))
    .ok()
    .unwrap();
    let mut deliver = |_: &Kickoff| -> Result<Value> { panic!("work was delivered") };
    let picked = coord
        .pickup_rows(vec![row], None, false, Some("worker"), &mut deliver)
        .ok()
        .unwrap();
    assert_eq!(picked["refused"][0]["code"], "unsupported_work_kind");
    assert!(pickup_reconciled(&mut coord, &picked).is_ok());
}

#[test]
fn a_skipped_event_moves_the_cursor_and_keeps_nothing() {
    let mut inbox = inbox(4);
    assert!(record_event(&mut inbox, json!({"type": "new"}), 9, false).unwrap());
    assert_eq!(inbox.cursor, 9);
    assert!(inbox.entries.is_empty());
    assert!(inbox.reread_assignments, "a skip must force a re-read");
    assert!(inbox.initialized, "a skip must not run notice recovery");
}

#[test]
fn a_skipped_event_needs_no_inbox_room() {
    let mut inbox = inbox(4);
    inbox.entries = vec![json!({}); INBOX_LIMIT];
    assert!(record_event(&mut inbox, json!({"type": "new"}), 5, false).unwrap());
    assert_eq!(inbox.cursor, 5);
    assert_eq!(inbox.entries.len(), INBOX_LIMIT);
}

#[test]
fn a_retained_event_is_kept_and_still_refused_when_full() {
    let mut roomy = inbox(4);
    assert!(record_event(&mut roomy, json!({"type": "x"}), 5, true).unwrap());
    assert_eq!(roomy.entries.len(), 1);
    assert!(!roomy.reread_assignments, "a known event needs no re-read");
    let mut full = inbox(4);
    full.entries = vec![json!({}); INBOX_LIMIT];
    assert!(record_event(&mut full, json!({"type": "x"}), 5, true).is_err());
    assert_eq!(full.cursor, 4);
}

// Independent acceptance for the persisted event fence and claim custody.
#[test]
fn cad3199_persisted_cancellation_fences_kickoff_but_stale_event_does_not() {
    use std::cell::Cell;
    let dir = tempfile::tempdir().unwrap();
    std::fs::set_permissions(
        dir.path(),
        std::os::unix::fs::PermissionsExt::from_mode(0o700),
    )
    .unwrap();
    let binding: WorkspaceBinding = serde_json::from_value(json!({
        "version": 1, "org": "example", "organization_id": "ws_1",
        "endpoint": "https://example.test", "subject_id": "usr_1",
        "issuer": "https://issuer.test",
        "runner_id": "lri_00000000-0000-4000-8000-000000000001",
        "agents": [], "connected": true, "lane_name": null,
        "default_alias": null, "resume_operation": null
    }))
    .unwrap();
    let kickoff = Kickoff {
        alias: "worker",
        issue_id: "CAD-1",
        assignment_id: "hla_test",
        worktree: "/absent",
        message_id: "message",
        claim_id: "claim",
        generation: 3,
        organization_id: "ws_1",
        audience: "https://example.test",
        subject_id: Some("usr_1"),
        issuer: Some("https://issuer.test"),
        profile_id: None,
        action: "dispatch",
        note: None,
        review: None,
        task_bundle: None,
    };
    for (generation, state, allowed) in [
        (2, "cancelled", true),
        (3, "cancelled", false),
        (4, "running", false),
    ] {
        let mut saved = inbox(0);
        let event = json!({
            "seq": 1, "type": "assignment_changed", "assignment_id": "hla_test",
            "generation": generation, "state": state
        });
        assert!(record_event(&mut saved, event, 1, true).unwrap());
        atomic(&binding.inbox_path(dir.path()), &saved).unwrap();
        let called = Cell::new(false);
        let result = send_if_current(dir.path(), &binding, &kickoff, || {
            called.set(true);
            Ok(json!({"delivered": true}))
        });
        assert_eq!(
            called.get(),
            allowed,
            "generation={generation} state={state} result={result:?}"
        );
        assert_eq!(
            result.is_ok(),
            allowed,
            "generation={generation} state={state} result={result:?}"
        );
    }
}

#[test]
fn cad3199_queue_revokes_behind_capacity_refusal_and_failed_read() {
    use std::sync::Mutex;

    struct ScriptedHttp {
        replies: std::collections::VecDeque<Option<Value>>,
        lanes: Arc<Mutex<BTreeMap<String, ReviewClaim>>>,
        expected_lanes: Vec<usize>,
        calls: usize,
    }
    impl CoordHttp for ScriptedHttp {
        fn send(&mut self, method: &str, _: &str, _: Option<&Value>) -> Result<Reply> {
            assert_eq!(method, "GET");
            assert_eq!(
                self.lanes.lock().unwrap().len(),
                self.expected_lanes[self.calls]
            );
            self.calls += 1;
            match self.replies.pop_front().unwrap() {
                Some(body) => Ok(Reply { status: 200, body }),
                None => Err(Error::rejected("synthetic read failure")),
            }
        }
    }

    let dir = tempfile::tempdir().unwrap();
    std::fs::set_permissions(
        dir.path(),
        std::os::unix::fs::PermissionsExt::from_mode(0o700),
    )
    .unwrap();
    let binding: WorkspaceBinding = serde_json::from_value(json!({
        "version": 1, "org": "example", "organization_id": "ws_fixture",
        "endpoint": "https://example.test", "subject_id": "usr_fixture",
        "issuer": "https://issuer.test",
        "runner_id": "lri_00000000-0000-4000-8000-000000003199",
        "agents": [], "connected": true, "lane_name": null,
        "default_alias": null, "resume_operation": null,
        "spawn_policy": {
            "spawn_allowed": true,
            "repos": [{"name": "example/widget", "path": "/absent"}],
            "harnesses": ["omp"], "max_concurrent": 1
        }
    }))
    .unwrap();
    let b: Value = serde_json::from_str(include_str!(
        "../../../tests/fixtures/agenticos/omp-review-role.json"
    ))
    .unwrap();
    let a_id = "hla_00000000-0000-4000-8000-000000003198";
    let b_id = b["assignment_id"].as_str().unwrap().to_string();
    let mut a = b.clone();
    a["assignment_id"] = json!(a_id);
    a["state"] = json!("running");
    a["claim_id"] = json!("hlc_00000000-0000-4000-8000-000000003198");
    a["client_agent_id"] = json!("worker");
    let owner = ReviewClaim {
        generation: 1,
        claim_id: "hlc_00000000-0000-4000-8000-000000003198".into(),
    };
    let lanes = Arc::new(Mutex::new(BTreeMap::from([(
        a_id.to_string(),
        owner.clone(),
    )])));
    let snapshot_lanes = Arc::clone(&lanes);
    let terminal_lanes = Arc::clone(&lanes);
    let runtime = EventRuntime {
        send: Arc::new(|_, _| panic!("unexpected delivery")),
        snapshot: Arc::new(move |_| {
            let reviews = snapshot_lanes.lock().unwrap().clone();
            RunnerRuntimeSnapshot {
                active_spawn_lanes: reviews.len() as u32,
                reviews,
                ..Default::default()
            }
        }),
        spawn_worker: Arc::new(|_, _, _| panic!("unexpected spawn")),
        resume_worker: Arc::new(|_, _, _, _, _| panic!("unexpected resume")),
        on_kickoff: Arc::new(|_| panic!("unexpected kickoff")),
        on_terminal: Arc::new(move |id, expected| {
            let mut lanes = terminal_lanes.lock().unwrap();
            if lanes.get(id) == expected {
                lanes.remove(id);
            }
        }),
        notify: Arc::new(|| {}),
    };
    let fake = ScriptedHttp {
        replies: [Some(b.clone()), Some(b.clone()), None, None].into(),
        lanes: Arc::clone(&lanes),
        expected_lanes: vec![1, 1, 0, 1],
        calls: 0,
    };
    let mut coord = Coordinator::open(
        fake,
        "ws_fixture".into(),
        dir.path().into(),
        Some("usr_fixture".into()),
        Some("https://issuer.test".into()),
        String::new(),
    )
    .unwrap();
    coord
        .remember_discovered(&parse_assignment(&a).unwrap())
        .unwrap();
    let mut queue = load_inbox(dir.path(), &binding).unwrap();
    assert!(record_event(
        &mut queue,
        json!({
            "seq": 1, "type": "assignment_changed", "assignment_id": b_id,
            "generation": 1, "state": "queued"
        }),
        1,
        true
    )
    .unwrap());
    atomic(&binding.inbox_path(dir.path()), &queue).unwrap();
    let mut deliver = |_: &Kickoff| -> Result<Value> { panic!("unexpected delivery") };
    let stop = AtomicBool::new(false);
    assert!(process(
        dir.path(),
        &binding,
        &mut coord,
        &mut NoCalls,
        &runtime,
        &mut deliver,
        &stop
    )
    .is_err());
    assert_eq!(load_inbox(dir.path(), &binding).unwrap().entries.len(), 1);
    assert_eq!(lanes.lock().unwrap().get(a_id), Some(&owner));

    let mut queue = load_inbox(dir.path(), &binding).unwrap();
    assert!(record_event(
        &mut queue,
        json!({
            "seq": 2, "type": "assignment_changed", "assignment_id": a_id,
            "generation": 1, "state": "cancelled"
        }),
        2,
        true
    )
    .unwrap());
    atomic(&binding.inbox_path(dir.path()), &queue).unwrap();
    assert!(process(
        dir.path(),
        &binding,
        &mut coord,
        &mut NoCalls,
        &runtime,
        &mut deliver,
        &stop
    )
    .is_err());
    assert!(lanes.lock().unwrap().is_empty());
    assert_eq!(load_inbox(dir.path(), &binding).unwrap().entries.len(), 2);
    coord
        .with_ledger(|ledger| {
            let attempt = ledger
                .attempts
                .values()
                .find(|attempt| attempt.assignment_id.as_deref() == Some(a_id))
                .unwrap();
            assert_eq!(attempt.state, "cancelled");
            assert!(attempt.fenced);
            Ok(())
        })
        .unwrap();

    // Replaying the retained cancellation must not evict a newer owner.
    let replacement = ReviewClaim {
        generation: 2,
        claim_id: "replacement".into(),
    };
    lanes
        .lock()
        .unwrap()
        .insert(a_id.into(), replacement.clone());
    assert!(process(
        dir.path(),
        &binding,
        &mut coord,
        &mut NoCalls,
        &runtime,
        &mut deliver,
        &stop
    )
    .is_err());
    assert_eq!(lanes.lock().unwrap().get(a_id), Some(&replacement));

    // No ledger row exists for C. A stale queued GET must not recreate
    // it when a later cancellation is already durably in the inbox.
    let c_id = "hla_00000000-0000-4000-8000-000000003197";
    let mut c = b.clone();
    c["assignment_id"] = json!(c_id);
    coord.http.replies.extend([Some(c), None]);
    coord.http.expected_lanes.extend([1, 1]);
    let mut queue = load_inbox(dir.path(), &binding).unwrap();
    queue.entries.clear();
    assert!(record_event(
        &mut queue,
        json!({
            "seq": 3, "type": "assignment_changed", "assignment_id": c_id,
            "generation": 1, "state": "queued"
        }),
        3,
        true
    )
    .unwrap());
    assert!(record_event(
        &mut queue,
        json!({
            "seq": 4, "type": "assignment_changed", "assignment_id": c_id,
            "generation": 1, "state": "cancelled"
        }),
        4,
        true
    )
    .unwrap());
    atomic(&binding.inbox_path(dir.path()), &queue).unwrap();
    assert!(process(
        dir.path(),
        &binding,
        &mut coord,
        &mut NoCalls,
        &runtime,
        &mut deliver,
        &stop
    )
    .is_err());
    assert_eq!(load_inbox(dir.path(), &binding).unwrap().entries.len(), 1);
    coord
        .with_ledger(|ledger| {
            assert!(!ledger
                .attempts
                .values()
                .any(|attempt| attempt.assignment_id.as_deref() == Some(c_id)));
            Ok(())
        })
        .unwrap();
}

#[test]
fn cad3199_terminal_events_revoke_exact_claim_without_readback() {
    use std::cell::RefCell;
    let id = "hla_test";
    let successor = ReviewClaim {
        generation: 3,
        claim_id: "claim-3".into(),
    };
    for (generation, state, should_revoke) in [
        (2, "cancelled", false),
        (3, "cancelled", true),
        (3, "result", true),
        (4, "running", true),
    ] {
        let mut owners = BTreeMap::from([(id.to_string(), successor.clone())]);
        let released = RefCell::new(Vec::new());
        revoke_invalidated_review(
            &json!({
                "type": "assignment_changed", "assignment_id": id,
                "generation": generation, "state": state
            }),
            &mut owners,
            &|released_id, claim| {
                released
                    .borrow_mut()
                    .push((released_id.to_string(), claim.cloned()));
            },
        );
        if should_revoke {
            assert_eq!(
                *released.borrow(),
                vec![(id.to_string(), Some(successor.clone()))]
            );
            assert!(!owners.contains_key(id));
        } else {
            assert!(released.borrow().is_empty());
            assert_eq!(owners.get(id), Some(&successor));
        }
    }
}

#[test]
fn a_replayed_event_changes_nothing() {
    let mut inbox = inbox(9);
    assert!(!record_event(&mut inbox, json!({"type": "x"}), 9, true).unwrap());
    assert!(inbox.entries.is_empty());
}

#[test]
fn cad2746_legacy_workspace_binding_without_spawn_policy_deserializes() {
    let raw = json!({
        "version": 1,
        "org": "fav-limited",
        "organization_id": "ws_1",
        "endpoint": "https://example.test",
        "subject_id": "usr_1",
        "issuer": "https://issuer.test",
        "runner_id": "lri_00000000-0000-4000-8000-000000000001",
        "agents": [],
        "connected": true,
        "lane_name": null,
        "default_alias": null,
        "resume_operation": null
    });
    let parsed: WorkspaceBinding = serde_json::from_value(raw).unwrap();
    assert!(parsed.spawn_policy().is_none());
}

#[test]
fn cad2746_authorize_spawn_locally_enforces_allowlist_and_capacity() {
    let repo_dir = tempfile::tempdir().unwrap();
    let init = std::process::Command::new("git")
        .args(["init", "-q"])
        .current_dir(repo_dir.path())
        .status()
        .unwrap();
    assert!(init.success());

    let policy = validate_spawn_policy(&SpawnPolicy {
        spawn_allowed: true,
        repos: vec![SpawnRepoBinding {
            name: "fav-limited/cadence".into(),
            path: repo_dir.path().to_string_lossy().into_owned(),
        }],
        harnesses: vec!["omp".into()],
        max_concurrent: 1,
    })
    .unwrap();

    let spec = SpawnSpec {
        runner_id: "lri_00000000-0000-4000-8000-000000000001".into(),
        provider: "omp".into(),
        model: None,
        effort: None,
        review_role: None,
        repo: "fav-limited/cadence".into(),
        profile_id: None,
        review_id: None,
        slot: None,
        target: None,
        brief: None,
    };

    // Disabled host fails closed
    let disabled = authorize_spawn_locally(None, &spec, 0).unwrap_err();
    assert_eq!(disabled.code(), Some("spawn_not_allowed"));

    // Bad harness fails closed
    let mut bad_harness = spec.clone();
    bad_harness.provider = "codex".into();
    let refused_h = authorize_spawn_locally(Some(&policy), &bad_harness, 0).unwrap_err();
    assert_eq!(refused_h.code(), Some("spawn_target_not_allowed"));

    // Bad repo fails closed
    let mut bad_repo = spec.clone();
    bad_repo.repo = "other/repo".into();
    let refused_r = authorize_spawn_locally(Some(&policy), &bad_repo, 0).unwrap_err();
    assert_eq!(refused_r.code(), Some("spawn_target_not_allowed"));

    // At capacity fails closed
    let at_cap = authorize_spawn_locally(Some(&policy), &spec, 1).unwrap_err();
    assert_eq!(at_cap.code(), Some("runner_at_capacity"));

    // Within policy + capacity succeeds
    assert!(authorize_spawn_locally(Some(&policy), &spec, 0).is_ok());
}
