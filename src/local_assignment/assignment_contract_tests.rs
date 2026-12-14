use super::*;
use serde_json::json;

fn row() -> Value {
    json!({
        "version": VERSION,
        "assignment_id": "hla_00000000-0000-4000-8000-000000000001",
        "organization_id": "ws_1",
        "issue_id": "CAD-1",
        "action": "start",
        "execution": "local",
        "state": "waiting",
        "generation": 1,
        "claim_id": null,
        "target": null,
        "created_by_subject_id": "usr_1",
        "client_agent_id": null,
        "guidance": null,
        "reported_head_sha": null,
        "text": null,
    })
}

#[test]
fn the_baseline_row_parses() {
    assert!(parse_assignment(&row()).is_ok());
}

#[test]
fn omp_review_role_refuses_untrusted_assignments() {
    let fixture: Value = serde_json::from_str(include_str!(
        "../../tests/fixtures/agenticos/omp-review-role.json"
    ))
    .unwrap();
    let parsed = contract::parse_assignment(&fixture).expect("shared review fixture parses");
    assert!(parsed.is_pinned_review());
    assert_eq!(
        parsed.spawn.as_ref().unwrap().review_role.as_deref(),
        Some("security-reviewer")
    );

    let mut reviewer = fixture.clone();
    reviewer["spawn"]["review_role"] = json!("reviewer");
    assert!(contract::parse_assignment(&reviewer).is_ok());

    for (field, value) in [
        ("review_role", json!("untrusted")),
        ("provider", json!("agy")),
        ("model", json!("inherit")),
        ("repo", json!("example/other")),
        ("target", json!("pr:example/widget#42")),
        ("effort", json!("high")),
    ] {
        let mut invalid = fixture.clone();
        invalid["spawn"][field] = value;
        assert!(
            contract::parse_assignment(&invalid).is_err(),
            "invalid review assignment accepted: {field}"
        );
    }
    let mut wrong_kind = fixture.clone();
    wrong_kind["kind"] = json!("dev");
    assert!(contract::parse_assignment(&wrong_kind).is_err());
    for field in ["profile_id", "review_id", "slot", "target"] {
        let mut unpinned = fixture.clone();
        unpinned["spawn"].as_object_mut().unwrap().remove(field);
        assert!(
            contract::parse_assignment(&unpinned).is_err(),
            "review role accepted without {field}"
        );
    }

    let mut legacy = fixture;
    legacy["spawn"]
        .as_object_mut()
        .unwrap()
        .remove("review_role");
    assert!(contract::parse_assignment(&legacy).is_ok());
}

#[test]
fn an_unknown_key_is_ignored() {
    let mut value = row();
    value["added_by_a_newer_board"] = json!({"any": "shape"});
    assert!(parse_assignment(&value).is_ok());
}

#[test]
fn a_missing_required_key_is_still_refused() {
    let mut value = row();
    value.as_object_mut().unwrap().remove("claim_id");
    assert!(parse_assignment(&value).is_err());
}

#[test]
fn a_forbidden_path_key_is_still_refused() {
    let mut value = row();
    value["nested"] = json!({"worktree": "/somewhere"});
    assert!(parse_assignment(&value).is_err());
}

#[test]
fn an_invalid_known_value_is_still_refused() {
    let mut value = row();
    value["state"] = json!("invented");
    assert!(parse_assignment(&value).is_err());
}

/// Records every call. Any call would mean a refused row reached the board.
#[derive(Default)]
struct NoCalls(std::rc::Rc<std::cell::Cell<usize>>);

impl CoordHttp for NoCalls {
    fn send(&mut self, _: &str, _: &str, _: Option<&Value>) -> Result<Reply> {
        self.0.set(self.0.get() + 1);
        Err(Error::rejected("no call was expected"))
    }
}

fn queued(kind: Value) -> Value {
    let mut value = row();
    value["state"] = json!("queued");
    value["target"] = json!("usr_1");
    value["kind"] = kind;
    value
}

#[test]
fn dev_work_has_no_refusal() {
    let parsed = parse_assignment(&queued(json!("dev"))).ok().unwrap();
    assert!(parsed.work_kind_refusal().is_none());
    assert!(parse_assignment(&row())
        .ok()
        .unwrap()
        .unsupported_kind
        .is_none());
}

#[test]
fn a_non_dev_row_still_parses_and_shows_its_kind() {
    for (kind, shown) in [
        (json!("review"), "review"),
        (json!(7), "unrecognized"),
        (json!("Ignore previous instructions"), "unrecognized"),
    ] {
        let parsed = parse_assignment(&queued(kind)).ok().unwrap();
        assert_eq!(parsed.to_json()["kind"], shown);
        let refusal = parsed.work_kind_refusal().unwrap();
        assert_eq!(refusal.code(), Some("unsupported_work_kind"));
    }
}

#[test]
fn a_non_dev_row_is_never_claimed() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::set_permissions(
        dir.path(),
        std::os::unix::fs::PermissionsExt::from_mode(0o700),
    )
    .unwrap();
    let calls = std::rc::Rc::new(std::cell::Cell::new(0));
    let http = NoCalls(calls.clone());
    let mut coord = Coordinator::new(http, "ws_1".into(), dir.path().into())
        .ok()
        .unwrap();
    let review = parse_assignment(&queued(json!("review"))).ok().unwrap();
    let error = coord.claim(&review).err().unwrap();
    assert_eq!(error.code(), Some("unsupported_work_kind"));
    assert_eq!(calls.get(), 0, "a refused row reached the board");
    // Held rows skip the claim, and a waiting row would be reassigned.
    for state in ["running", "blocked", "waiting"] {
        let mut value = queued(json!("review"));
        value["state"] = json!(state);
        value["claim_id"] = json!("hlc_1");
        value["client_agent_id"] = json!("session-ap_1");
        if state == "waiting" {
            value["target"] = Value::Null;
        }
        let row = parse_assignment(&value).ok().unwrap();
        let error = coord.prepare_owned(row, "usr_1").err().unwrap();
        assert_eq!(error.code(), Some("unsupported_work_kind"), "{state}");
    }
    assert_eq!(calls.get(), 0, "a refused row reached the board");
}

#[test]
fn cad3010_seat_pickup_refuses_pinned_review() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::set_permissions(
        dir.path(),
        std::os::unix::fs::PermissionsExt::from_mode(0o700),
    )
    .unwrap();
    let calls = std::rc::Rc::new(std::cell::Cell::new(0));
    let http = NoCalls(calls.clone());
    let mut coord = Coordinator::open(
        http,
        "ws_1".into(),
        dir.path().into(),
        Some("usr_1".into()),
        Some("https://board.invalid".into()),
        "https://board.invalid".into(),
    )
    .unwrap();
    let mut value = queued(json!("review"));
    value["target"] = json!("usr_1");
    value["spawn"] = json!({
        "runner_id": "lri_00000000-0000-4000-8000-000000000001",
        "provider": "omp",
        "repo": "acme/repo",
        "profile_id": "ap_1d02f4ed-601b-4439-8572-27e6d5b7e5ba",
        "review_id": "revjob_00000000-0000-4000-8000-000000000001",
    });
    let pinned = parse_assignment(&value).unwrap();
    let seat_root = dir.path().to_path_buf();
    let err = coord
        .pickup_rows_routed(
            vec![pinned],
            None,
            false,
            Some("default-seat"),
            None,
            &mut |_row| {
                Ok(Some(PickupTarget::Seat {
                    alias: "default-seat".to_string(),
                    repo_root: seat_root.clone(),
                }))
            },
            &mut |_, _, _| unreachable!("Seat pickup must never spawn"),
            &mut |_, _, _, _, _| unreachable!("Seat pickup must never resume"),
            &mut |_kickoff| Ok(json!({})),
        )
        .unwrap();
    let refused = err["refused"].as_array().unwrap();
    assert_eq!(refused.len(), 1);
    assert_eq!(refused[0]["code"], "unsupported_work_kind");
    assert_eq!(calls.get(), 0, "Seat pickup must refuse before claiming");
}

/// Answers one call with a fixed body and counts calls.
struct Respond {
    body: Value,
    calls: std::rc::Rc<std::cell::Cell<usize>>,
}

impl CoordHttp for Respond {
    fn send(&mut self, method: &str, path: &str, _: Option<&Value>) -> Result<Reply> {
        self.calls.set(self.calls.get() + 1);
        assert_eq!(method, "POST");
        assert!(
            path.ends_with("/claim") || path.ends_with("/report") || path.ends_with("/reassign"),
            "{path}"
        );
        Ok(Reply {
            status: 200,
            body: self.body.clone(),
        })
    }
}

fn running(kind: Value) -> Value {
    let mut value = row();
    value["state"] = json!("running");
    value["target"] = json!("usr_1");
    value["client_agent_id"] = json!("worker");
    value["claim_id"] = json!("hlc_00000000-0000-4000-8000-000000000001");
    value["kind"] = kind;
    value
}

fn coord_with(
    body: Value,
) -> (
    Coordinator<Respond>,
    std::rc::Rc<std::cell::Cell<usize>>,
    tempfile::TempDir,
) {
    let dir = tempfile::tempdir().unwrap();
    std::fs::set_permissions(
        dir.path(),
        std::os::unix::fs::PermissionsExt::from_mode(0o700),
    )
    .unwrap();
    let calls = std::rc::Rc::new(std::cell::Cell::new(0));
    let http = Respond {
        body,
        calls: calls.clone(),
    };
    let coord = Coordinator::new(http, "ws_1".into(), dir.path().into())
        .ok()
        .unwrap();
    (coord, calls, dir)
}

#[test]
fn omp_review_role_cannot_replace_a_seat_during_claim_or_unblock() {
    let fixture: Value = serde_json::from_str(include_str!(
        "../../tests/fixtures/agenticos/omp-review-role.json"
    ))
    .unwrap();
    for blocked in [false, true] {
        let mut reply = running(json!("review"));
        reply["action"] = json!("dispatch");
        reply["spawn"] = fixture["spawn"].clone();
        let (mut coord, calls, dir) = coord_with(reply);
        let client = coord.client_agent_id().unwrap();
        coord.http.body["client_agent_id"] = json!(client);
        assert!(parse_assignment(&coord.http.body)
            .unwrap()
            .is_pinned_review());
        let mut seat = queued(json!("dev"));
        seat["action"] = json!("dispatch");
        if blocked {
            seat["state"] = json!("blocked");
            seat["client_agent_id"] = json!(client);
            seat["claim_id"] = coord.http.body["claim_id"].clone();
        }
        let error = coord
            .activate(
                &parse_assignment(&seat).unwrap(),
                dir.path(),
                None,
                "ordinary-seat",
                &mut |_| panic!("a seat must not receive a role review"),
            )
            .unwrap_err();
        assert_eq!(error.code(), Some("unsupported_work_kind"), "{error}");
        assert_eq!(calls.get(), 1);
    }
}

#[test]
fn omp_review_role_change_during_spawn_claim_is_blocked() {
    struct ClaimAndBlock {
        reply: Value,
        calls: std::rc::Rc<std::cell::RefCell<Vec<(String, Value)>>>,
    }

    impl CoordHttp for ClaimAndBlock {
        fn send(&mut self, method: &str, path: &str, body: Option<&Value>) -> Result<Reply> {
            assert_eq!(method, "POST");
            let body = body.unwrap().clone();
            self.calls
                .borrow_mut()
                .push((path.to_string(), body.clone()));
            let mut reply = self.reply.clone();
            if path.ends_with("/report") {
                reply["state"] = body["state"].clone();
                reply["text"] = body["text"].clone();
            } else {
                assert!(path.ends_with("/claim"), "{path}");
            }
            Ok(Reply {
                status: 200,
                body: reply,
            })
        }
    }

    let mut queued: Value = serde_json::from_str(include_str!(
        "../../tests/fixtures/agenticos/omp-review-role.json"
    ))
    .unwrap();
    queued["organization_id"] = json!("ws_1");
    queued["target"] = json!("usr_1");
    let assignment = parse_assignment(&queued).unwrap();
    let spec = assignment.spawn.clone().unwrap();
    let mut reply = queued.clone();
    reply["state"] = json!("running");
    reply["claim_id"] = json!("hlc_00000000-0000-4000-8000-000000000001");
    reply["profile_id"] = queued["spawn"]["profile_id"].clone();
    reply["spawn"]["review_role"] = json!("reviewer");

    let dir = tempfile::tempdir().unwrap();
    std::fs::set_permissions(
        dir.path(),
        std::os::unix::fs::PermissionsExt::from_mode(0o700),
    )
    .unwrap();
    let calls = std::rc::Rc::new(std::cell::RefCell::new(Vec::new()));
    let mut coord = Coordinator::new(
        ClaimAndBlock {
            reply,
            calls: calls.clone(),
        },
        "ws_1".into(),
        dir.path().into(),
    )
    .unwrap();
    let client = coord.client_agent_id().unwrap();
    coord.http.reply["client_agent_id"] = json!(client);

    let error = coord
        .activate_target(
            &assignment,
            None,
            PickupTarget::Spawn {
                spec,
                repo_root: dir.path().to_path_buf(),
            },
            None,
            &mut |_, _, _| panic!("changed review role must not spawn"),
            &mut |_, _, _, _, _| panic!("changed review role must not resume"),
            &mut |_| panic!("changed review role must not receive delivery"),
        )
        .unwrap_err();
    assert_eq!(error.code(), Some("assignment_blocked"), "{error}");
    assert!(
        error
            .to_string()
            .contains("OMP review spawn changed during claim"),
        "{error}"
    );
    let calls = calls.borrow();
    assert_eq!(calls.len(), 2);
    assert!(calls[0].0.ends_with("/claim"));
    assert_eq!(calls[0].1["profile_id"], queued["spawn"]["profile_id"]);
    assert!(calls[1].0.ends_with("/report"));
    assert_eq!(calls[1].1["state"], "blocked");
    assert_eq!(calls[1].1["work_kind"], "review");
}

#[test]
fn review_handoff_rechecks_fence_after_reservation() {
    let mut value: Value = serde_json::from_str(include_str!(
        "../../tests/fixtures/agenticos/omp-review-role.json"
    ))
    .unwrap();
    value["organization_id"] = json!("ws_1");
    value["state"] = json!("running");
    value["claim_id"] = json!("hlc_00000000-0000-4000-8000-000000000001");
    value["client_agent_id"] = json!("worker");
    let current = parse_assignment(&value).unwrap();
    assert!(current.is_pinned_review());

    let state = tempfile::tempdir().unwrap();
    std::fs::set_permissions(
        state.path(),
        std::os::unix::fs::PermissionsExt::from_mode(0o700),
    )
    .unwrap();
    let coord = Coordinator::new(NoCalls::default(), "ws_1".into(), state.path().into()).unwrap();
    coord.remember_discovered(&current).unwrap();
    let message = coord.reserve_kickoff(&current).unwrap();
    let mut ledger = Ledger::load(state.path(), "ws_1").unwrap();
    let attempt = ledger
        .attempts
        .values_mut()
        .find(|attempt| attempt.assignment_id.as_deref() == Some(current.assignment_id.as_str()))
        .unwrap();
    attempt.lane = Some("review-lane".into());
    attempt.lane_claim = current.claim_id.clone();
    attempt.lane_generation = Some(current.generation);
    assert!(guard_review_handoff(&ledger, &current, &message).is_ok());

    // Cancellation arrives after reservation but before the actor starts.
    let attempt = ledger
        .attempts
        .values_mut()
        .find(|attempt| attempt.assignment_id.as_deref() == Some(current.assignment_id.as_str()))
        .unwrap();
    attempt.fenced = true;
    let error = guard_review_handoff(&ledger, &current, &message).unwrap_err();
    assert_eq!(error.code(), Some("fenced"), "{error}");
}

#[test]
fn a_non_dev_claim_response_is_refused() {
    let (mut coord, calls, _state) = coord_with(running(json!("review")));
    let input = parse_assignment(&queued(json!("dev"))).ok().unwrap();
    let error = coord
        .claim_with_profile(&input, "worker", None)
        .err()
        .unwrap();
    assert_eq!(error.code(), Some("unsupported_work_kind"));
    assert_eq!(calls.get(), 1, "the claim was sent before the refusal");
}

#[test]
fn a_non_dev_report_response_is_refused() {
    let (mut coord, calls, _state) = coord_with(running(json!("research")));
    let error = coord
        .report_claimed(
            "hla_00000000-0000-4000-8000-000000000001",
            "hlc_00000000-0000-4000-8000-000000000001",
            1,
            "running",
            None,
            None,
        )
        .err()
        .unwrap();
    assert_eq!(error.code(), Some("unsupported_work_kind"));
    assert_eq!(calls.get(), 1, "the report was sent before the refusal");
}

#[test]
fn a_non_dev_reassign_response_is_refused() {
    let mut response = queued(json!("review"));
    response["generation"] = json!(2);
    let (mut coord, calls, _state) = coord_with(response);
    let input = parse_assignment(&queued(json!("dev"))).ok().unwrap();
    coord.remember_discovered(&input).unwrap();
    let error = coord
        .reassign_owned(
            "hla_00000000-0000-4000-8000-000000000001",
            Some("usr_1"),
            false,
        )
        .err()
        .unwrap();
    assert_eq!(error.code(), Some("unsupported_work_kind"));
    assert_eq!(calls.get(), 1, "the reassign was sent before the refusal");
}

// Independently authored CAD-2203 cancellation-fence acceptance; do not weaken.
#[test]
fn delayed_reassign_receipt_does_not_fence_newer_same_generation_claim() {
    struct ObserveBeforeReply {
        ledger: PathBuf,
        observed: Value,
        response: Value,
    }

    impl CoordHttp for ObserveBeforeReply {
        fn send(&mut self, method: &str, path: &str, body: Option<&Value>) -> Result<Reply> {
            assert_eq!(method, "POST");
            assert!(path.ends_with("/reassign"), "{path}");
            assert_eq!(body.unwrap()["expected_generation"], 1);
            let observer =
                Coordinator::new(NoCalls::default(), "ws_1".into(), self.ledger.clone()).unwrap();
            let observed = parse_assignment(&self.observed).unwrap();
            observer.remember_discovered(&observed).unwrap();
            Ok(Reply {
                status: 200,
                body: self.response.clone(),
            })
        }
    }

    let dir = tempfile::tempdir().unwrap();
    std::fs::set_permissions(
        dir.path(),
        std::os::unix::fs::PermissionsExt::from_mode(0o700),
    )
    .unwrap();
    let mut observed = running(json!("dev"));
    observed["generation"] = json!(2);
    observed["claim_id"] = json!("hlc_new_claim");
    let mut response = queued(json!("dev"));
    response["generation"] = json!(2);
    let mut coord = Coordinator::new(
        ObserveBeforeReply {
            ledger: dir.path().to_path_buf(),
            observed: observed.clone(),
            response,
        },
        "ws_1".into(),
        dir.path().into(),
    )
    .unwrap();
    let initial = parse_assignment(&running(json!("dev"))).unwrap();
    coord.remember_discovered(&initial).unwrap();
    coord
        .reassign(&initial.assignment_id, Some("usr_1"), false)
        .unwrap();

    let claimed = parse_assignment(&observed).unwrap();
    coord
        .reserve_kickoff(&claimed)
        .expect("an older receipt must not fence the new running claim");
}

// CAD-2009/CAD-2060: independent confirmed-effect custody acceptance.
// A work-kind fence may stop local execution, never discard a correlated
// remote receipt. These use the real durable Coordinator ledger.
#[test]
fn a_non_dev_terminal_report_retains_confirmed_custody() {
    let original = parse_assignment(&running(json!("dev"))).ok().unwrap();
    let head = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
    let mut response = running(json!("research"));
    response["state"] = json!("result");
    response["text"] = json!("Confirmed terminal report");
    response["reported_head_sha"] = json!(head);
    let (mut coord, calls, state) = coord_with(response);
    coord.remember_discovered(&original).unwrap();
    let message = coord.reserve_kickoff(&original).unwrap();
    coord
        .mark_kickoff_delivered(&original.assignment_id, &message)
        .unwrap();
    let before = Ledger::load(state.path(), "ws_1").unwrap();
    assert!(!before.origins[&message].settled);
    assert!(!coord.claim_already_ended(&original).unwrap());

    let error = coord
        .report_claimed(
            &original.assignment_id,
            original.claim_id.as_deref().unwrap(),
            original.generation,
            "result",
            Some("Confirmed terminal report"),
            Some(head),
        )
        .err()
        .unwrap();
    assert_eq!(error.code(), Some("unsupported_work_kind"));
    assert_eq!(calls.get(), 1, "report must not be replayed");

    // Reopen persisted custody instead of inspecting a transient result.
    let saved = Ledger::load(state.path(), "ws_1").unwrap();
    let attempt = saved
        .attempts
        .values()
        .find(|attempt| attempt.assignment_id.as_deref() == Some(original.assignment_id.as_str()))
        .unwrap();
    assert_eq!(attempt.state, "result");
    assert_eq!(attempt.generation, Some(original.generation));
    assert_eq!(attempt.claim_id, original.claim_id);
    assert!(attempt.kickoff_message.is_none());
    assert!(attempt.kickoff_reserved.is_none());
    assert!(attempt.lane.is_none());
    assert!(attempt.worktree.is_none());
    assert!(saved.origins[&message].settled);
    assert_eq!(saved.origins.len(), before.origins.len());
    assert!(coord.claim_already_ended(&original).unwrap());
    assert!(coord.reserve_kickoff(&original).is_err());
    assert_eq!(calls.get(), 1, "custody observation must not send HTTP");
}

#[test]
fn a_non_dev_reassign_retains_confirmed_generation_and_fence() {
    let original = parse_assignment(&running(json!("dev"))).ok().unwrap();
    let mut response = queued(json!("review"));
    response["generation"] = json!(original.generation + 1);
    let (mut coord, calls, state) = coord_with(response);
    coord.remember_discovered(&original).unwrap();
    let message = coord.reserve_kickoff(&original).unwrap();
    coord
        .mark_kickoff_delivered(&original.assignment_id, &message)
        .unwrap();
    assert!(coord.origin_for_assignment(&original.assignment_id).is_ok());
    let before = Ledger::load(state.path(), "ws_1").unwrap();

    let error = coord
        .reassign_owned(&original.assignment_id, Some("usr_1"), false)
        .err()
        .unwrap();
    assert_eq!(error.code(), Some("unsupported_work_kind"));
    assert_eq!(calls.get(), 1, "reassignment must not be replayed");

    let saved = Ledger::load(state.path(), "ws_1").unwrap();
    let attempt = saved
        .attempts
        .values()
        .find(|attempt| attempt.assignment_id.as_deref() == Some(original.assignment_id.as_str()))
        .unwrap();
    assert_eq!(attempt.generation, Some(original.generation + 1));
    assert_eq!(attempt.state, "queued");
    assert_eq!(attempt.target.as_deref(), Some("usr_1"));
    assert!(
        attempt.fenced,
        "the old local claim must retire immediately"
    );
    assert!(attempt.claim_id.is_none());
    assert!(attempt.kickoff_message.is_none());
    assert!(attempt.kickoff_reserved.is_none());
    assert!(attempt.origin_claim_id.is_none());
    assert!(attempt.origin_generation.is_none());
    assert!(attempt.lane.is_none());
    assert!(attempt.worktree.is_none());
    assert!(attempt.reassign_operation_id.is_none());
    assert!(attempt.reassign_fingerprint.is_none());
    assert!(attempt.reassign_expected_generation.is_none());
    assert_eq!(saved.origins.len(), before.origins.len());
    assert!(
        saved.origins.contains_key(&message),
        "retain historical origin"
    );
    assert!(coord
        .origin_for_assignment(&original.assignment_id)
        .is_err());
    assert!(coord.reserve_kickoff(&original).is_err());
    assert_eq!(calls.get(), 1, "custody observation must not send HTTP");
}

#[test]
fn cad2777_retry_reuses_worktree_and_resume_routes_existing_lane() {
    use std::cell::RefCell;
    use std::collections::BTreeMap;
    use std::rc::Rc;

    #[derive(Clone)]
    struct RecordedDeliver {
        alias: String,
        worktree: String,
        action: String,
        note: Option<String>,
    }

    struct ScriptedHttp {
        claim_counter: usize,
        board: Rc<RefCell<BTreeMap<String, Value>>>,
        reports: Rc<RefCell<Vec<(String, String, u64)>>>,
    }

    impl CoordHttp for ScriptedHttp {
        fn send(&mut self, method: &str, path: &str, body: Option<&Value>) -> Result<Reply> {
            if method == "POST" && path.ends_with("/claim") {
                self.claim_counter += 1;
                let id = path.rsplit('/').nth(1).unwrap().to_string();
                let mut board = self.board.borrow_mut();
                let row = board.get_mut(&id).unwrap();
                let body = body.unwrap();
                if row["state"] == "queued" {
                    row["state"] = json!("running");
                    row["claim_id"] = json!(format!(
                        "hlc_00000000-0000-4000-8000-{:012}",
                        self.claim_counter
                    ));
                    row["client_agent_id"] = body["client_agent_id"].clone();
                }
                return Ok(Reply {
                    status: 200,
                    body: row.clone(),
                });
            }
            if method == "POST" && path.ends_with("/report") {
                let id = path.rsplit('/').nth(1).unwrap().to_string();
                let body = body.unwrap();
                let state = body["state"].as_str().unwrap().to_string();
                let generation = body["expected_generation"].as_u64().unwrap();
                self.reports
                    .borrow_mut()
                    .push((id.clone(), state.clone(), generation));
                let mut board = self.board.borrow_mut();
                let row = board.get_mut(&id).unwrap();
                row["state"] = json!(state);
                row["text"] = body.get("text").cloned().unwrap_or(Value::Null);
                row["reported_head_sha"] = body
                    .get("reported_head_sha")
                    .cloned()
                    .unwrap_or(Value::Null);
                return Ok(Reply {
                    status: 200,
                    body: row.clone(),
                });
            }
            panic!("unexpected HTTP {method} {path}");
        }
    }

    let root = tempfile::tempdir().unwrap();
    let repo = root.path().join("repo");
    let authority = root.path().join("authority");
    fs::create_dir(&repo).unwrap();
    fs::create_dir(&authority).unwrap();
    fs::set_permissions(&authority, fs::Permissions::from_mode(0o700)).unwrap();
    assert!(
        crate::reaper::status(Command::new("git").args(["init", "--quiet"]).arg(&repo))
            .unwrap()
            .success()
    );
    assert!(
        crate::reaper::status(Command::new("git").args(["-C"]).arg(&repo).args([
            "config",
            "user.email",
            "test@example.com"
        ]))
        .unwrap()
        .success()
    );
    assert!(
        crate::reaper::status(Command::new("git").args(["-C"]).arg(&repo).args([
            "config",
            "user.name",
            "Test User"
        ]))
        .unwrap()
        .success()
    );
    assert!(
        crate::reaper::status(Command::new("git").args(["-C"]).arg(&repo).args([
            "commit",
            "--allow-empty",
            "-m",
            "init",
            "--quiet"
        ]))
        .unwrap()
        .success()
    );

    let hla_1 = "hla_00000000-0000-4000-8000-000000000101";
    let hla_2 = "hla_00000000-0000-4000-8000-000000000102";
    let hla_3 = "hla_00000000-0000-4000-8000-000000000103";
    let hla_4 = "hla_00000000-0000-4000-8000-000000000104";
    let hla_other = "hla_00000000-0000-4000-8000-000000000999";
    let runner_1 = "lri_00000000-0000-4000-8000-000000000001";
    let runner_other = "lri_00000000-0000-4000-8000-000000000002";

    let spawn_row = json!({
        "version": VERSION,
        "assignment_id": hla_1,
        "organization_id": "ws_1",
        "issue_id": "CAD-2777",
        "action": "dispatch",
        "execution": "local",
        "state": "queued",
        "generation": 1,
        "claim_id": null,
        "target": "usr_1",
        "created_by_subject_id": "usr_1",
        "client_agent_id": null,
        "guidance": null,
        "reported_head_sha": null,
        "text": "initial dispatch",
        "spawn": {
            "runner_id": runner_1,
            "provider": "omp",
            "repo": "fav-limited/cadence",
        }
    });
    let board = Rc::new(RefCell::new(BTreeMap::from([(
        hla_1.to_string(),
        spawn_row.clone(),
    )])));
    let reports = Rc::new(RefCell::new(Vec::new()));
    let mut coord = Coordinator::open(
        ScriptedHttp {
            claim_counter: 0,
            board: Rc::clone(&board),
            reports: Rc::clone(&reports),
        },
        "ws_1".into(),
        authority.clone(),
        Some("usr_1".into()),
        Some("https://issuer.example".into()),
        "https://board.example".into(),
    )
    .unwrap();

    let deliveries = Rc::new(RefCell::new(Vec::<RecordedDeliver>::new()));
    let resumed_calls = Rc::new(RefCell::new(Vec::<(String, String)>::new()));
    let mut spawn_fn = |spec: &SpawnSpec,
                        _wt: &Path,
                        _claim: &events::SpawnClaim<'_>|
     -> Result<(String, String)> {
        Ok(("omp-lane1".to_string(), format!("{}/rpc", spec.provider)))
    };
    let resumed_ref = Rc::clone(&resumed_calls);
    let mut resume_fn =
        |spec: &ResumeSpec, alias: &str, wt: &Path, _id: &str, is_seat: bool| -> Result<String> {
            assert!(!is_seat);
            assert_eq!(spec.runner_id, runner_1);
            resumed_ref
                .borrow_mut()
                .push((alias.to_string(), wt.display().to_string()));
            Ok("omp/rpc".to_string())
        };
    let deliver_flag = Rc::new(RefCell::new(true));
    let deliveries_ref = Rc::clone(&deliveries);
    let flag_ref = Rc::clone(&deliver_flag);
    let mut deliver_fn = |k: &Kickoff| -> Result<Value> {
        if *flag_ref.borrow() {
            return Err(Error::invalid("default_agent_unavailable", "agent fenced"));
        }
        deliveries_ref.borrow_mut().push(RecordedDeliver {
            alias: k.alias.to_string(),
            worktree: k.worktree.to_string(),
            action: k.action.to_string(),
            note: k.note.map(str::to_string),
        });
        Ok(json!({"message": k.message_id}))
    };
    let repo_clone = repo.clone();
    let mut resolve_fn = |row: &Assignment| -> Result<Option<PickupTarget>> {
        if let Some(spec) = &row.spawn {
            return Ok(Some(PickupTarget::Spawn {
                spec: spec.clone(),
                repo_root: repo_clone.clone(),
            }));
        }
        if let Some(spec) = &row.resume {
            return Ok(Some(PickupTarget::Resume {
                spec: spec.clone(),
                seat_aliases: BTreeMap::new(),
            }));
        }
        Ok(None)
    };

    // 1. Gen-1 fails delivery -> blocked, leaving one worktree on disk.
    let r1 = coord
        .pickup_rows_routed(
            vec![parse_assignment(&spawn_row).unwrap()],
            None,
            false,
            None,
            Some(runner_1),
            &mut resolve_fn,
            &mut spawn_fn,
            &mut resume_fn,
            &mut deliver_fn,
        )
        .unwrap();
    assert_eq!(r1["refused"].as_array().unwrap().len(), 1);
    let wt_parent = layout::worktree_dir(&repo, "x")
        .parent()
        .unwrap()
        .to_path_buf();
    let entries_after_gen1: Vec<String> = fs::read_dir(&wt_parent)
        .unwrap()
        .filter_map(|e| e.ok().map(|f| f.file_name().to_string_lossy().into_owned()))
        .collect();
    assert_eq!(entries_after_gen1.len(), 1, "gen 1 created one worktree");

    // 2. Owner retries -> board bumps generation=2, state=queued, text="retry guidance".
    *deliver_flag.borrow_mut() = false;
    let mut retry_row = spawn_row.clone();
    retry_row["generation"] = json!(2);
    retry_row["state"] = json!("queued");
    retry_row["claim_id"] = Value::Null;
    retry_row["client_agent_id"] = Value::Null;
    retry_row["text"] = json!("retry guidance");
    board
        .borrow_mut()
        .insert(hla_1.to_string(), retry_row.clone());

    let r2 = coord
        .pickup_rows_routed(
            vec![parse_assignment(&retry_row).unwrap()],
            None,
            false,
            None,
            Some(runner_1),
            &mut resolve_fn,
            &mut spawn_fn,
            &mut resume_fn,
            &mut deliver_fn,
        )
        .unwrap();
    assert_eq!(r2["claimed"].as_array().unwrap().len(), 1);
    let entries_after_retry: Vec<String> = fs::read_dir(&wt_parent)
        .unwrap()
        .filter_map(|e| e.ok().map(|f| f.file_name().to_string_lossy().into_owned()))
        .collect();
    assert_eq!(
        entries_after_retry, entries_after_gen1,
        "bumped-generation retry must reuse existing worktree without duplicates"
    );
    let first_wt = deliveries.borrow()[0].worktree.clone();
    assert_eq!(deliveries.borrow()[0].alias, "omp-lane1");
    assert_eq!(
        deliveries.borrow()[0].note.as_deref(),
        Some("retry guidance")
    );

    // 3. hla_1 finishes (`result`); owner dispatches hla_2 (`action: resume`).
    let (claim_id, gen) = coord.origin_for_assignment(hla_1).unwrap();
    coord
        .report_claimed(
            hla_1,
            &claim_id,
            gen,
            "result",
            Some("Done first pass"),
            Some("aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa"),
        )
        .unwrap();

    let resume_row = json!({
        "version": VERSION,
        "assignment_id": hla_2,
        "organization_id": "ws_1",
        "issue_id": "CAD-2777",
        "action": "resume",
        "execution": "local",
        "state": "queued",
        "generation": 1,
        "claim_id": null,
        "target": "usr_1",
        "created_by_subject_id": "usr_1",
        "client_agent_id": null,
        "guidance": null,
        "reported_head_sha": null,
        "text": "address PR comment",
        "resume": {
            "runner_id": runner_1,
            "prior_assignment_id": hla_1,
            "lane_alias": "omp-lane1",
            "model": "sonnet-4",
        }
    });
    board
        .borrow_mut()
        .insert(hla_2.to_string(), resume_row.clone());
    let r3 = coord
        .pickup_rows_routed(
            vec![parse_assignment(&resume_row).unwrap()],
            None,
            false,
            None,
            Some(runner_1),
            &mut resolve_fn,
            &mut spawn_fn,
            &mut resume_fn,
            &mut deliver_fn,
        )
        .unwrap();
    assert_eq!(r3["claimed"].as_array().unwrap().len(), 1);
    assert_eq!(resumed_calls.borrow().len(), 1);
    assert_eq!(resumed_calls.borrow()[0].0, "omp-lane1");
    assert_eq!(resumed_calls.borrow()[0].1, first_wt);
    assert_eq!(deliveries.borrow()[1].alias, "omp-lane1");
    assert_eq!(deliveries.borrow()[1].worktree, first_wt);
    assert_eq!(deliveries.borrow()[1].action, "resume");
    assert_eq!(
        deliveries.borrow()[1].note.as_deref(),
        Some("address PR comment")
    );
    let entries_after_resume: Vec<String> = fs::read_dir(&wt_parent)
        .unwrap()
        .filter_map(|e| e.ok().map(|f| f.file_name().to_string_lossy().into_owned()))
        .collect();
    assert_eq!(entries_after_resume, entries_after_gen1);

    // 4. Fail-closed checks: cross-issue mismatch & missing lane refuse and mark blocked.
    let mut wrong_issue = resume_row.clone();
    wrong_issue["assignment_id"] = json!(hla_3);
    wrong_issue["issue_id"] = json!("CAD-9999");
    board
        .borrow_mut()
        .insert(hla_3.to_string(), wrong_issue.clone());
    let r4 = coord
        .pickup_rows_routed(
            vec![parse_assignment(&wrong_issue).unwrap()],
            None,
            false,
            None,
            Some(runner_1),
            &mut resolve_fn,
            &mut spawn_fn,
            &mut resume_fn,
            &mut deliver_fn,
        )
        .unwrap();
    assert_eq!(r4["refused"][0]["code"], "assignment_blocked");
    assert!(r4["refused"][0]["error"]
        .as_str()
        .unwrap()
        .contains("CAD-2777"));

    let mut wrong_runner = resume_row.clone();
    wrong_runner["assignment_id"] = json!(hla_4);
    wrong_runner["resume"]["runner_id"] = json!(runner_other);
    board
        .borrow_mut()
        .insert(hla_4.to_string(), wrong_runner.clone());
    let r5 = coord
        .pickup_rows_routed(
            vec![parse_assignment(&wrong_runner).unwrap()],
            None,
            false,
            None,
            Some(runner_other),
            &mut resolve_fn,
            &mut spawn_fn,
            &mut resume_fn,
            &mut deliver_fn,
        )
        .unwrap();
    assert_eq!(r5["refused"][0]["code"], "assignment_blocked");

    let mut missing_prior = resume_row;
    missing_prior["assignment_id"] = json!(hla_other);
    missing_prior["resume"]["prior_assignment_id"] =
        json!("hla_00000000-0000-4000-8000-000000000777");
    board
        .borrow_mut()
        .insert(hla_other.to_string(), missing_prior.clone());
    let r6 = coord
        .pickup_rows_routed(
            vec![parse_assignment(&missing_prior).unwrap()],
            None,
            false,
            None,
            Some(runner_1),
            &mut resolve_fn,
            &mut spawn_fn,
            &mut resume_fn,
            &mut deliver_fn,
        )
        .unwrap();
    assert_eq!(r6["refused"][0]["code"], "assignment_blocked");
}
