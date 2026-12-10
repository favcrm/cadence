use super::*;

#[test]
fn operator_actions_and_forged_identity_are_not_bridge_tools() {
    for (name, args) in [
        ("wiki_index_status", json!({})),
        ("wiki_index_refresh", json!({})),
        ("wiki_search", json!({"q":"needle","alias":"operator"})),
        ("wiki_search", json!({"q":"needle","as":"operator"})),
        ("issue_show", json!({"id":"--state-dir"})),
        ("issue_bundle", json!({"id":"--state-dir"})),
        (
            "app_run_artifact",
            json!({"artifact_id":"artifact-1","message":"m1","token":"t1","alias":"other"}),
        ),
        (
            "app_run_artifact",
            json!({"artifact_id":"artifact-1","message":"m1","token":"t1","provider":"codex"}),
        ),
        (
            "app_run_artifact",
            json!({"artifact_id":"artifact-1","message":"m1","token":"t1","path":"/tmp/x"}),
        ),
        (
            "app_run_artifact",
            json!({"artifact_id":"artifact-1","message":"m1","token":"t1","command":"sh"}),
        ),
        (
            "app_run_artifact",
            json!({"artifact_id":"artifact-1","message":"m1"}),
        ),
        (
            "app_run_artifact",
            json!({"artifact_id":"artifact-1","token":"t1"}),
        ),
        (
            "app_run_artifact",
            json!({"artifact_id":"artifact-1","message":"m1","token":""}),
        ),
        (
            "app_run_artifact",
            json!({"artifact_id":"--help","message":"m1","token":"t1"}),
        ),
    ] {
        assert!(command_args(name, &args, &[]).is_err(), "{name}: {args}");
    }
}

/// CAD-1974: the two control values leave the provider's input and become
/// flags. Sending them inside `--input` would be refused by the platform as
/// unknown request fields, and omitting them would be refused by the gate.
#[test]
fn a_connected_read_marshals_its_controls_as_flags() {
    let generated = [PlatformTool {
        name: "agenticos-provider_search_console_report".into(),
        platform: "agenticos-provider".into(),
        tool: "search_console_report".into(),
        description: "Report".into(),
        effect: "read".into(),
        connected_read: true,
    }];
    let argv = command_args(
        "agenticos-provider_search_console_report",
        &json!({"connection":"con_alpha","max_charge":25,"site_url":"sc-domain:x.test"}),
        &generated,
    )
    .unwrap();
    assert_eq!(
        argv,
        vec![
            "platform",
            "call",
            "search_console_report",
            "--platform",
            "agenticos-provider",
            "--connection",
            "con_alpha",
            "--max-charge",
            "25",
            "--input",
            r#"{"site_url":"sc-domain:x.test"}"#,
        ]
    );
    // Both controls are required: a call missing either never becomes argv.
    assert!(command_args(
        "agenticos-provider_search_console_report",
        &json!({"max_charge":25}),
        &generated
    )
    .is_err());
    assert!(command_args(
        "agenticos-provider_search_console_report",
        &json!({"connection":"con_alpha"}),
        &generated
    )
    .is_err());
    let error = command_args(
        "agenticos-provider_search_console_report",
        &json!({"connection":"con_alpha","max_charge":"25"}),
        &generated,
    )
    .unwrap_err();
    assert!(error.to_string().contains("max_charge"), "{error}");
}

/// CAD-1974: discovery never advertises a tool the gate would refuse for
/// want of an enrollment this surface cannot perform.
#[test]
fn an_unavailable_platform_tool_is_not_advertised() {
    let listing = json!({"platforms": [
        {"platform": "agenticos-provider",
         "tools": [
            {"tool":"search_console_report","effect":"read","direct":true,
             "connected_read":true,"available":true,"label":"Report"},
            {"tool":"analytics_report","effect":"read","direct":true,
             "connected_read":true,"available":false,
             "unavailable":"no credential is enrolled for agenticos-provider — run ..."}]},
        {"platform": "local",
         "tools": [{"tool":"publish","effect":"send","direct":true,"available":true}]}
    ]});
    let tools = platform_tools_from(&listing);
    let names: Vec<&str> = tools.iter().map(|tool| tool.name.as_str()).collect();
    assert!(
        names.contains(&"agenticos-provider_search_console_report"),
        "got {names:?}"
    );
    assert!(names.contains(&"local_publish"));
    assert!(
        !names.iter().any(|name| name.contains("analytics")),
        "an unavailable tool must not be offered: {names:?}"
    );
    assert!(tools
        .iter()
        .find(|tool| tool.tool == "search_console_report")
        .is_some_and(|tool| tool.connected_read));
}

#[test]
fn a_generated_platform_tool_marshals_its_arguments() {
    let generated = [PlatformTool {
        name: "agenticos_post_draft".into(),
        platform: "agenticos".into(),
        tool: "post_draft".into(),
        description: "Draft".into(),
        effect: "draft".into(),
        connected_read: false,
    }];
    let argv = command_args(
        "agenticos_post_draft",
        &json!({"connection_id":"conn-1"}),
        &generated,
    )
    .unwrap();
    let expected: Vec<String> = [
        "platform",
        "call",
        "post_draft",
        "--platform",
        "agenticos",
        "--input",
        "{\"connection_id\":\"conn-1\"}",
    ]
    .into_iter()
    .map(str::to_string)
    .collect();
    assert_eq!(argv, expected);
    // The static tools stay reachable, and the listing grows by one.
    assert_eq!(
        tools(&[]).as_array().unwrap().len(),
        STATIC_TOOL_NAMES.len()
    );
    assert_eq!(
        tools(&generated).as_array().unwrap().len(),
        STATIC_TOOL_NAMES.len() + 1
    );
    // A dotted tool slug survives as an MCP-safe name.
    assert_eq!(mcp_name_part("email.send"), "email_send");
    assert_eq!(mcp_name_part("account-images"), "account-images");
}

#[test]
fn generated_names_do_not_collide() {
    let names = generated_tool_names(
        [
            ("a.b", "c", true),
            ("a_b", "c", true),
            ("local", "hidden", false),
        ]
        .into_iter(),
    );
    assert_eq!(names.len(), 2, "a non-direct tool is absent");
    assert_ne!(names[0].0, names[1].0);
    assert_eq!(names[0].0, "a_b_c");
    assert!(names[1].0.starts_with("a_b_c_"), "{}", names[1].0);
}

#[test]
fn private_app_tools_validate_arguments_and_exclude_owner_controls() {
    let valid_sha = format!("sha256:{}", "a".repeat(64));
    let valid_par = format!("par_{}", "b".repeat(32));
    for args in [
        json!({}),
        json!({"package_ref": "pkg_1", "url": "https://github.com/org/repo/releases/download/v1/app.zip"}),
        json!({"package_ref": "../escape"}),
        json!({"url": "http://github.com/org/repo/releases/download/v1/app.zip"}),
        json!({"url": "https://evil.example/org/repo/app.zip"}),
        json!({"url": "https://github.com/org/repo/archive/v1.tar.gz"}),
        json!({"package_ref": "pkg_1", "expected_digest": valid_sha}),
        json!({"package_ref": "pkg_1", "expected_generation": "gen_1"}),
        json!({"package_ref": "pkg_1", "install_id": "bad_id"}),
    ] {
        assert!(parse_private_app_call("private_app_prepare", &args).is_err());
        assert!(command_args("private_app_prepare", &args, &[]).is_err());
    }
    for key in ["path", "file", "org", "alias", "provider"] {
        let args = json!({"package_ref": "pkg_1", key: "val"});
        assert!(parse_private_app_call("private_app_prepare", &args).is_err());
        assert!(command_args("private_app_prepare", &args, &[]).is_err());
    }
    for (name, args) in [
        ("private_app_review_authorize", json!({"id": valid_par})),
        (
            "private_app_update_policy",
            json!({"operation": "read", "install_id": "install_demo"}),
        ),
        ("private_app_status", json!({"id": "par_short"})),
        ("private_app_status", json!({"id": 123})),
        ("private_app_reconcile", json!({"id": "par_short"})),
        ("private_app_reconcile", json!({"id": true})),
        (
            "private_app_apply",
            json!({"id": valid_par, "digest": valid_sha}),
        ),
        (
            "private_app_apply",
            json!({"id": 123, "digest": 456, "zip_sha256": 789}),
        ),
        (
            "private_app_apply",
            json!({"id": valid_par, "digest": "bad", "zip_sha256": valid_sha}),
        ),
    ] {
        assert!(
            parse_private_app_call(name, &args).is_err(),
            "expected refusal for {name}: {args}"
        );
        assert!(command_args(name, &args, &[]).is_err());
    }

    let r1 = deterministic_prepare_request_id(
        "artifact",
        "msg_1",
        &valid_sha,
        Some("install_demo"),
        Some(&valid_sha),
        Some("g1"),
    );
    let r2 = deterministic_prepare_request_id(
        "artifact",
        "msg_1",
        &valid_sha,
        Some("install_demo"),
        Some(&valid_sha),
        Some("g1"),
    );
    let r3 = deterministic_prepare_request_id(
        "artifact",
        "msg_2",
        &valid_sha,
        Some("install_demo"),
        Some(&valid_sha),
        Some("g1"),
    );
    assert!(r1.starts_with("parq_") && r1.len() == 37);
    assert_eq!(r1, r2);
    assert_ne!(r1, r3);
}

#[test]
fn private_app_tools_loopback_end_to_end_and_uncertain_guidance() {
    use crate::local_assignment::reporting;
    use crate::private_app_update::test_helpers;
    use std::sync::{
        atomic::{AtomicUsize, Ordering},
        Arc, Mutex,
    };

    let root = std::env::temp_dir().join(format!("cad2584-mcp-e2e-{}", uuid::Uuid::new_v4()));
    let state_dir = root.join("state");
    let auth_dir = root.join("auth");
    std::fs::create_dir_all(&state_dir).unwrap();
    std::fs::create_dir_all(&auth_dir).unwrap();

    let zip_bytes = b"PK\x03\x04\x14\x00\x00\x00\x00\x00demo-private-app-zip-payload";
    let zip_hex = test_helpers::sha256_hex(zip_bytes);
    let zip_sha256 = format!("sha256:{zip_hex}");
    let pkg_digest = format!("sha256:{}", "d".repeat(64));
    let expected_installed_digest = format!("sha256:{}", "e".repeat(64));
    let review_id = format!("par_{}", "f".repeat(32));
    let artifact_id = format!("art-{}", "1".repeat(32));
    let message_id = "msg-cad2584-e2e";

    let fail_mode = Arc::new(AtomicUsize::new(0));
    let recorded = Arc::new(Mutex::new(Vec::<(String, Value)>::new()));
    let fail_mode_srv = Arc::clone(&fail_mode);
    let recorded_srv = Arc::clone(&recorded);
    let review_id_srv = review_id.clone();
    let pkg_digest_srv = pkg_digest.clone();
    let zip_sha_srv = zip_sha256.clone();

    let (endpoint, handle) = test_helpers::spawn_platform_loopback(
        32,
        artifact_id.clone(),
        zip_hex,
        move |path, req| match path {
            "/__platform/cli/call" => {
                let args = req["arguments"].clone();
                let tool = args["tool"].as_str().unwrap_or("").to_string();
                recorded_srv
                    .lock()
                    .unwrap()
                    .push((tool.clone(), args.clone()));
                let mode = fail_mode_srv.load(Ordering::SeqCst);
                if (mode == 1 && tool == "private_app_review_request")
                    || (mode == 2 && tool == "private_app_review_apply")
                {
                    (500, json!({"ok": false, "error": {"code": "internal"}}))
                } else if mode == 3 {
                    (
                        409,
                        json!({"ok": false, "error": {"code": "installation_stale"}}),
                    )
                } else {
                    (
                        200,
                        json!({"ok": true, "data": test_helpers::review_tool_data(&tool, &review_id_srv, &pkg_digest_srv, &zip_sha_srv)}),
                    )
                }
            }
            _ => (404, json!({"error": {"code": "not_found"}})),
        },
    );

    let ko = test_helpers::kickoff(
        "updater", "CAD-2584", "/tmp/wt", message_id, &endpoint, None,
    );
    reporting::store_kickoff_binding(&state_dir, "acme", &endpoint, &ko, "update private app")
        .unwrap();
    reporting::store_private_app_package(
        &state_dir,
        message_id,
        "pkg_ref_1",
        "app-update.zip",
        zip_bytes,
        Some("install_app1"),
        Some(&expected_installed_digest),
        Some("c1:g1"),
    )
    .unwrap();

    let target = test_helpers::remote_target(&endpoint);
    let slot = test_helpers::write_agent_slot(&state_dir, message_id, &target);
    let expected_req_id = deterministic_prepare_request_id(
        "artifact",
        message_id,
        &zip_sha256,
        Some("install_app1"),
        Some(&expected_installed_digest),
        Some("c1:g1"),
    );

    let call = |name, args: Value| {
        execute_private_app_call_with(
            &auth_dir,
            &state_dir,
            message_id,
            &target,
            &slot,
            parse_private_app_call(name, &args).unwrap(),
            10,
        )
    };
    let call_json =
        |name, args: Value| -> Value { serde_json::from_str(&call(name, args).unwrap()).unwrap() };

    assert_eq!(
        call_json("private_app_prepare", json!({"package_ref": "pkg_ref_1"}))["data"]["id"],
        review_id
    );
    assert_eq!(
        call_json("private_app_status", json!({"id": review_id}))["data"]["outcome"],
        "authorized"
    );
    assert_eq!(
        call_json(
            "private_app_apply",
            json!({"id": review_id, "digest": pkg_digest, "zip_sha256": zip_sha256})
        )["data"]["outcome"],
        "applied"
    );

    // Uncertain prepare error names exact request_id for idempotent reconciliation.
    fail_mode.store(1, Ordering::SeqCst);
    let prep_err = call("private_app_prepare", json!({"package_ref": "pkg_ref_1"})).unwrap_err();
    assert!(matches!(prep_err, Error::OutcomeUnknown(_)), "{prep_err:?}");
    assert!(
        prep_err.to_string().contains(&expected_req_id),
        "{prep_err}"
    );

    // Uncertain apply error names private_app_reconcile + review id; reconcile succeeds as a read.
    fail_mode.store(2, Ordering::SeqCst);
    let apply_err = call(
        "private_app_apply",
        json!({"id": review_id, "digest": pkg_digest, "zip_sha256": zip_sha256}),
    )
    .unwrap_err();
    assert!(
        matches!(apply_err, Error::OutcomeUnknown(_)),
        "{apply_err:?}"
    );
    let apply_msg = apply_err.to_string();
    assert!(
        apply_msg.contains("private_app_reconcile") && apply_msg.contains(&review_id),
        "{apply_msg}"
    );
    assert_eq!(
        call_json("private_app_reconcile", json!({"id": review_id}))["data"]["outcome"],
        "applied"
    );

    // HTTP 409 conflicts fail closed as Rejected (never returned as Ok).
    fail_mode.store(3, Ordering::SeqCst);
    let conflict_err = call(
        "private_app_apply",
        json!({"id": review_id, "digest": pkg_digest, "zip_sha256": zip_sha256}),
    )
    .unwrap_err();
    assert!(
        matches!(conflict_err, Error::Rejected(_)),
        "{conflict_err:?}"
    );
    assert!(
        conflict_err.to_string().contains("installation_stale"),
        "{conflict_err}"
    );

    let log = recorded.lock().unwrap();
    let req_call = log
        .iter()
        .find(|(tool, _)| tool == "private_app_review_request")
        .unwrap();
    assert_eq!(req_call.1["body"]["artifact_id"], artifact_id);
    assert_eq!(req_call.1["body"]["zip_sha256"], zip_sha256);
    assert_eq!(req_call.1["body"]["install_id"], "install_app1");
    assert_eq!(
        req_call.1["body"]["expected_digest"],
        expected_installed_digest
    );
    assert_eq!(req_call.1["body"]["expected_generation"], "c1:g1");
    assert_eq!(req_call.1["body"]["request_id"], expected_req_id);

    let _ = std::fs::remove_dir_all(&root);
    drop(handle);
}

#[test]
fn hosted_app_tools_advertise_strict_schemas_and_validate_inputs() {
    let listed = tools(&[]);
    let arr = listed.as_array().unwrap();
    for name in [
        "app_describe",
        "app_skill",
        "app_call",
        "board_pending_actions",
    ] {
        let entry = arr
            .iter()
            .find(|t| t["name"] == name)
            .unwrap_or_else(|| panic!("missing tool {name}"));
        assert_eq!(entry["inputSchema"]["additionalProperties"], json!(false));
    }

    assert!(matches!(
        parse_hosted_app_call("app_describe", &json!({"app": "waba"})).unwrap(),
        HostedAppToolCall::Describe { .. }
    ));
    assert!(matches!(
        parse_hosted_app_call("app_skill", &json!({"app": "waba", "skill": "waba-ops"})).unwrap(),
        HostedAppToolCall::Skill { .. }
    ));
    assert!(matches!(
        parse_hosted_app_call(
            "app_call",
            &json!({
                "app": "waba",
                "operation": "whatsapp.reply.stage",
                "args": {"provider": "official", "conversation_id": "conv_1", "text": "hi"},
                "reason": "reply to customer",
                "request_id": "req_1"
            })
        )
        .unwrap(),
        HostedAppToolCall::Call { .. }
    ));
    assert!(matches!(
        parse_hosted_app_call("board_pending_actions", &json!({"status": "pending"})).unwrap(),
        HostedAppToolCall::PendingActions { .. }
    ));

    for (name, bad_args) in [
        ("app_describe", json!({})),
        ("app_describe", json!({"app": "Bad_App"})),
        ("app_skill", json!({"app": "waba"})),
        ("app_skill", json!({"app": "waba", "skill": ""})),
        ("app_call", json!({"app": "waba"})),
        (
            "app_call",
            json!({"app": "waba", "operation": "whatsapp.status", "args": "not_object"}),
        ),
        ("app_call", json!({"app": "waba", "operation": "BadOp"})),
        (
            "app_call",
            json!({"app": "waba", "operation": "whatsapp.status", "request_id": "bad id!"}),
        ),
        (
            "app_call",
            json!({"app": "waba", "operation": "whatsapp.status", "extra": true}),
        ),
        ("board_pending_actions", json!({"conversation": "home"})),
        ("board_pending_actions", json!({"status": "executed"})),
    ] {
        assert!(
            parse_hosted_app_call(name, &bad_args).is_err(),
            "expected refusal for {name}: {bad_args}"
        );
    }
}

#[test]
fn hosted_app_tools_loopback_end_to_end_qr_guard_and_uncertain() {
    use crate::local_assignment::reporting;
    use crate::private_app_update::test_helpers;
    use std::sync::{
        atomic::{AtomicUsize, Ordering},
        Arc, Mutex,
    };

    let root = std::env::temp_dir().join(format!("cad2649-mcp-app-{}", uuid::Uuid::new_v4()));
    let state_dir = root.join("state");
    let auth_dir = root.join("auth");
    std::fs::create_dir_all(&state_dir).unwrap();
    std::fs::create_dir_all(&auth_dir).unwrap();

    let message_id = "msg-cad2649-mcp";
    let mode = Arc::new(AtomicUsize::new(0));
    let recorded = Arc::new(Mutex::new(Vec::<(String, Value)>::new()));
    let mode_srv = Arc::clone(&mode);
    let recorded_srv = Arc::clone(&recorded);
    let artifact_id = format!("art-{}", "1".repeat(32));
    let dummy_hex = "0".repeat(64);

    let (endpoint, handle) =
        test_helpers::spawn_platform_loopback(32, artifact_id, dummy_hex, move |path, req| {
            match path {
                "/__platform/cli/call" => {
                    let args = req["arguments"].clone();
                    let tool = args["tool"].as_str().unwrap_or("").to_string();
                    recorded_srv
                        .lock()
                        .unwrap()
                        .push((tool.clone(), args.clone()));
                    match mode_srv.load(Ordering::SeqCst) {
                        1 => (500, json!({"ok": false, "error": {"code": "internal"}})),
                        2 => (
                            200,
                            json!({"ok": true, "data": {"state": "pairing", "qr": "SECRET-QR"}}),
                        ),
                        3 => (
                            200,
                            json!({"ok": true, "data": {"state": "pairing", "qrCode": "CAMEL-QR"}}),
                        ),
                        _ => (
                            200,
                            json!({
                                "ok": true,
                                "data": {
                                    "tool": tool,
                                    "staged": args["body"]["operation"] == "whatsapp.reply.stage",
                                    "action_id": "0123456789abcdef0123456789abcdef"
                                }
                            }),
                        ),
                    }
                }
                _ => (404, json!({"error": {"code": "not_found"}})),
            }
        });

    let ko = test_helpers::kickoff(
        "waba-agent",
        "CAD-2649",
        "/tmp/wt",
        message_id,
        &endpoint,
        None,
    );
    reporting::store_kickoff_binding(&state_dir, "acme", &endpoint, &ko, "handle waba").unwrap();
    let target = test_helpers::remote_target(&endpoint);
    let slot = test_helpers::write_agent_slot(&state_dir, message_id, &target);

    let desc: Value = serde_json::from_str(
        &invoke_hosted_app_tool_with(
            &auth_dir,
            message_id,
            &target,
            &slot,
            "app_describe",
            &json!({"app": "waba"}),
            10,
        )
        .unwrap(),
    )
    .unwrap();
    assert_eq!(desc["data"]["tool"], "app_describe");

    let skill: Value = serde_json::from_str(
        &invoke_hosted_app_tool_with(
            &auth_dir,
            message_id,
            &target,
            &slot,
            "app_skill",
            &json!({"app": "waba", "skill": "waba-ops"}),
            10,
        )
        .unwrap(),
    )
    .unwrap();
    assert_eq!(skill["data"]["tool"], "app_skill");

    let staged: Value = serde_json::from_str(
        &invoke_hosted_app_tool_with(
            &auth_dir,
            message_id,
            &target,
            &slot,
            "app_call",
            &json!({
                "app": "waba",
                "operation": "whatsapp.reply.stage",
                "args": {"provider": "official", "conversation_id": "conv_1", "text": "Hi"},
                "reason": "customer asked",
                "request_id": "req_stage_1"
            }),
            10,
        )
        .unwrap(),
    )
    .unwrap();
    assert_eq!(staged["data"]["staged"], true);

    let pending: Value = serde_json::from_str(
        &invoke_hosted_app_tool_with(
            &auth_dir,
            message_id,
            &target,
            &slot,
            "board_pending_actions",
            &json!({"id": "0123456789abcdef0123456789abcdef"}),
            10,
        )
        .unwrap(),
    )
    .unwrap();
    assert_eq!(pending["data"]["tool"], "board_pending_actions");

    // QR payloads (including camelCase variants) are refused even if returned from app_call.
    for qr_mode in [2, 3] {
        mode.store(qr_mode, Ordering::SeqCst);
        let qr_err = invoke_hosted_app_tool_with(
            &auth_dir,
            message_id,
            &target,
            &slot,
            "app_call",
            &json!({"app": "waba", "operation": "whatsapp.status", "args": {"provider": "linked"}}),
            10,
        )
        .unwrap_err();
        assert!(qr_err.to_string().contains("QR"), "{qr_err}");
    }

    // Uncertain app_call names exact request_id and board_pending_actions.
    mode.store(1, Ordering::SeqCst);
    let expected_req = deterministic_app_call_request_id(
        message_id,
        "waba",
        "whatsapp.reply.stage",
        r#"{"conversation_id":"conv_1","provider":"official","text":"Hi"}"#,
        None,
    );
    let unc_err = invoke_hosted_app_tool_with(
        &auth_dir,
        message_id,
        &target,
        &slot,
        "app_call",
        &json!({
            "app": "waba",
            "operation": "whatsapp.reply.stage",
            "args": {"provider": "official", "conversation_id": "conv_1", "text": "Hi"}
        }),
        10,
    )
    .unwrap_err();
    assert!(matches!(unc_err, Error::OutcomeUnknown(_)), "{unc_err:?}");
    let msg = unc_err.to_string();
    assert!(
        msg.contains(&expected_req) && msg.contains("board_pending_actions"),
        "{msg}"
    );

    let log = recorded.lock().unwrap();
    let app_call_req = log.iter().find(|(t, _)| t == "app_call").unwrap();
    assert_eq!(app_call_req.1["key"], "req_stage_1");
    assert!(app_call_req.1["body"]["args"].is_string());

    let _ = std::fs::remove_dir_all(&root);
    drop(handle);
}

/// CAD-2662: `memory_match` sends only the extra axes (and an optional
/// turn pair). A project, role, provider or alias argument is refused by
/// name, so a caller cannot widen past its own turn from here.
#[test]
fn memory_match_refuses_project_role_and_provider_arguments() {
    let (method, params) = memory_match_params(&json!({
        "paths": ["src/adapter/codex.rs"], "components": ["daemon"], "tags": ["memory"]
    }))
    .unwrap();
    assert_eq!(method, "memory_match");
    assert_eq!(
        params,
        json!({"paths": ["src/adapter/codex.rs"], "components": ["daemon"], "tags": ["memory"]})
    );
    let (_, bare) = memory_match_params(&json!({})).unwrap();
    assert_eq!(bare, json!({"paths": [], "components": [], "tags": []}));
    for (key, value) in [
        ("project", json!("other")),
        ("role", json!("pm")),
        ("provider", json!("claude")),
        ("alias", json!("someone")),
        ("issue", json!("CAD-1")),
    ] {
        let mut args = json!({"paths": ["src/x.rs"]});
        args[key] = value;
        let error = memory_match_params(&args).unwrap_err();
        assert_eq!(
            error.to_string(),
            format!("unexpected tool argument '{key}'"),
            "{key}"
        );
    }
    assert!(memory_match_params(&json!({"paths": "src/x.rs"})).is_err());
    assert!(memory_match_params(&json!({"message": "m1"})).is_err());
    let (_, turn) = memory_match_params(&json!({"message": "m1", "token": "t1"})).unwrap();
    assert_eq!(turn["message"], "m1");
    assert_eq!(turn["token"], "t1");
}

/// CAD-2662: `memory_propose` builds the CLI's own request through the
/// shared builder, minus the project the daemon derives from the turn.
#[test]
fn memory_propose_sends_the_cli_request_without_a_project() {
    let (method, params) = memory_propose_params(&json!({
        "kind": "gotcha",
        "text": "Fact line\n\n**Why:** w\n\n**How to apply:** h\n",
        "source": "CAD-2662",
        "scope_paths": ["src/adapter/**"],
        "scope_project": false
    }))
    .unwrap();
    assert_eq!(method, "memory_propose");
    let scope = crate::memory::Scope {
        paths: vec!["src/adapter/**".into()],
        ..crate::memory::Scope::default()
    };
    let cli = crate::memory::cli::propose_params(&crate::memory::cli::Proposal {
        project: Some("cadence"),
        kind: "gotcha",
        scope: &scope,
        source: Some("CAD-2662"),
        confidence: None,
        from: None,
        text: Some("Fact line\n\n**Why:** w\n\n**How to apply:** h\n"),
        id: None,
        nature: "judgement",
        audience: "project",
        roles: &[],
        evidence_refs: &[],
        verification_condition: None,
    });
    let mut expected = cli;
    expected.as_object_mut().unwrap().remove("project");
    assert_eq!(params, expected);
    assert!(params.get("project").is_none());
    let error = memory_propose_params(&json!({
        "kind": "rule", "text": "x", "source": "CAD-1", "project": "other"
    }))
    .unwrap_err();
    assert_eq!(error.to_string(), "unexpected tool argument 'project'");
    let missing = memory_propose_params(&json!({"kind": "rule", "text": "x"})).unwrap_err();
    assert_eq!(
        missing.to_string(),
        "required string argument 'source' is missing"
    );
}

/// CAD-2663: `thread_search` sends only its query or hit handle, its
/// bounds and an optional turn pair. An agent, thread or conversation
/// argument is refused by name, so a call cannot leave its own thread.
#[test]
fn thread_search_refuses_agent_thread_and_conversation_arguments() {
    let (method, params) =
        thread_search_params(&json!({"query": "retry budget", "limit": 3})).unwrap();
    assert_eq!(method, "thread_search");
    assert_eq!(params, json!({"query": "retry budget", "limit": 3}));
    let (_, around) =
        thread_search_params(&json!({"around": "csc1_x", "before": 1, "after": 2})).unwrap();
    assert_eq!(around, json!({"around": "csc1_x", "before": 1, "after": 2}));
    for key in ["alias", "thread", "conversation", "project", "agent"] {
        let mut args = json!({"query": "x"});
        args[key] = json!("other");
        let error = thread_search_params(&args).unwrap_err().to_string();
        assert!(error.contains(key), "{key}: {error}");
    }
    assert!(thread_search_params(&json!({"query": "x", "limit": "3"})).is_err());
    assert!(thread_search_params(&json!({"query": "x", "message": "m1"})).is_err());
    let (_, turn) =
        thread_search_params(&json!({"query": "x", "message": "m1", "token": "t1"})).unwrap();
    assert_eq!(turn["message"], "m1");
    assert!(static_tool_names().contains(&"thread_search"));
    for phrase in ["exact fact", "say so instead", "around", "only your own"] {
        assert!(
            THREAD_SEARCH_DESCRIPTION.to_lowercase().contains(phrase),
            "{phrase}"
        );
    }
}

#[test]
fn memory_tool_descriptions_say_when_to_call() {
    for phrase in [
        "at the start of a task",
        "whenever the scope changes",
        "before you repeat an approach that already failed",
    ] {
        assert!(MEMORY_MATCH_DESCRIPTION.contains(phrase), "{phrase}");
    }
    assert!(MEMORY_PROPOSE_DESCRIPTION.contains("never accepted by this call"));
    let listed = tools(&[]);
    for name in ["memory_match", "memory_propose"] {
        assert!(
            listed
                .as_array()
                .unwrap()
                .iter()
                .any(|tool| tool["name"] == name),
            "{name}"
        );
        assert!(static_tool_names().contains(&name));
    }
}

#[test]
fn issue_bundle_and_workspace_skill_show_args_and_validation() {
    assert!(static_tool_names().contains(&"issue_bundle"));
    assert!(static_tool_names().contains(&"workspace_skill_show"));

    assert_eq!(
        command_args("issue_bundle", &json!({"id": "CAD-42"}), &[]).unwrap(),
        vec!["issue", "bundle", "CAD-42", "--json"]
    );
    assert_eq!(
        command_args(
            "issue_bundle",
            &json!({"id": "CAD-42", "profile_id": "ap_worker_1"}),
            &[]
        )
        .unwrap(),
        vec![
            "issue",
            "bundle",
            "CAD-42",
            "--profile",
            "ap_worker_1",
            "--json"
        ]
    );
    for bad in [
        "bad_id",
        "ap_../etc/passwd",
        "ap_foo/bar",
        " ap_worker_1 ",
        "-ap_worker_1",
    ] {
        assert!(
            command_args(
                "issue_bundle",
                &json!({"id": "CAD-42", "profile_id": bad}),
                &[]
            )
            .is_err(),
            "expected refusal for {bad:?}"
        );
    }

    let state = std::path::Path::new("/tmp/cadence-state");
    let argv = vec![
        "issue".into(),
        "bundle".into(),
        "CAD-42".into(),
        "--json".into(),
    ];
    assert_eq!(
        build_invoke_args(state, Some("demo-company"), &argv).unwrap(),
        vec![
            std::ffi::OsString::from("--org"),
            std::ffi::OsString::from("demo-company"),
            "issue".into(),
            "bundle".into(),
            "CAD-42".into(),
            "--json".into(),
        ]
    );
    assert_eq!(
        build_invoke_args(state, None, &argv).unwrap(),
        vec![
            std::ffi::OsString::from("--state-dir"),
            std::ffi::OsString::from("/tmp/cadence-state"),
            "issue".into(),
            "bundle".into(),
            "CAD-42".into(),
            "--json".into(),
        ]
    );
    assert!(build_invoke_args(state, Some("-bad"), &argv).is_err());
    assert!(build_invoke_args(state, Some(""), &argv).is_err());

    assert_eq!(
        command_args("workspace_skill_show", &json!({"name": "cadence"}), &[]).unwrap(),
        vec!["workspace-skill", "show", "cadence"]
    );
    for bad in ["../cadence", "-flag", "a/b", "a b", ""] {
        assert!(
            command_args("workspace_skill_show", &json!({"name": bad}), &[]).is_err(),
            "expected refusal for {bad:?}"
        );
    }
}

#[test]
fn issue_request_review_marshals_and_validates_strictly() {
    assert!(static_tool_names().contains(&"issue_request_review"));
    let head = "a".repeat(40);
    assert_eq!(
        command_args(
            "issue_request_review",
            &json!({
                "id": "CAD-42",
                "project": "cadence",
                "repo": "favcrm/cadence",
                "pr": 2412,
                "head": head,
            }),
            &[],
        )
        .unwrap(),
        vec![
            "issue",
            "request-review",
            "CAD-42",
            "--project",
            "cadence",
            "--repo",
            "favcrm/cadence",
            "--pr",
            "2412",
            "--head",
            &head,
        ]
    );
    for bad in [
        json!({"id": "bad", "project": "cadence", "repo": "favcrm/cadence", "pr": 1, "head": "a".repeat(40)}),
        json!({"id": "CAD-42", "project": "-cadence", "repo": "favcrm/cadence", "pr": 1, "head": "a".repeat(40)}),
        json!({"id": "CAD-42", "project": "CADENCE", "repo": "favcrm/cadence", "pr": 1, "head": "a".repeat(40)}),
        json!({"id": "CAD-42", "project": "cadence", "repo": "bad/repo/extra", "pr": 1, "head": "a".repeat(40)}),
        json!({"id": "CAD-42", "project": "cadence", "repo": "favcrm/..", "pr": 1, "head": "a".repeat(40)}),
        json!({"id": "CAD-42", "project": "cadence", "repo": "favcrm/cadence", "pr": 0, "head": "a".repeat(40)}),
        json!({"id": "CAD-42", "project": "cadence", "repo": "favcrm/cadence", "pr": 1, "head": "not-sha"}),
        json!({"id": "CAD-42", "project": "cadence", "repo": "favcrm/cadence", "pr": 1, "head": "A".repeat(40)}),
        json!({"id": "CAD-42", "project": "cadence", "repo": "favcrm/cadence", "pr": 1, "head": "a".repeat(40), "extra": true}),
    ] {
        assert!(
            command_args("issue_request_review", &bad, &[]).is_err(),
            "expected refusal for {bad}"
        );
    }
    assert!(parse_delivery_request_enqueue_call(&json!({"project": "cadence", "issue": "CAD-3060", "repo": "favcrm/cadence", "pr": 1, "head": "A".repeat(40)})).is_err());
}

#[test]
fn delivery_request_enqueue_validates_schema_elicitation_and_url_mode_only() {
    assert!(static_tool_names().contains(&"delivery_request_enqueue"));
    let tools_json = tools(&[]);
    let entry = tools_json
        .as_array()
        .unwrap()
        .iter()
        .find(|item| item["name"] == "delivery_request_enqueue")
        .expect("delivery_request_enqueue tool registered");
    assert_eq!(entry["inputSchema"]["additionalProperties"], json!(false));

    let head = "b".repeat(40);
    let parsed = parse_delivery_request_enqueue_call(&json!({
        "project": "cadence",
        "issue": "CAD-3060",
        "repo": "favcrm/cadence",
        "pr": 42,
        "head": head,
        "actions": ["accept-revise", "enqueue"],
        "summary": "Review & merge #42"
    }))
    .unwrap();
    assert_eq!(
        parsed,
        DeliveryRequestEnqueueCall {
            project: "cadence".into(),
            issue: "CAD-3060".into(),
            repo: "favcrm/cadence".into(),
            pr: 42,
            head: head.clone(),
            actions: vec!["accept-revise".into(), "enqueue".into()],
            summary: "Review & merge #42".into(),
        }
    );

    let default_no_approve = parse_delivery_request_enqueue_call(&json!({
        "project": "cadence",
        "issue": "CAD-3060",
        "repo": "favcrm/cadence",
        "pr": 42,
        "head": head,
        "actions": ["enqueue"]
    }))
    .unwrap();
    assert!(default_no_approve.summary.starts_with("Enqueue "));

    let dash_summary = parse_delivery_request_enqueue_call(&json!({
        "project": "cadence",
        "issue": "CAD-3060",
        "repo": "favcrm/cadence",
        "pr": 42,
        "head": head,
        "summary": "- fix bug"
    }))
    .unwrap();
    assert_eq!(dash_summary.summary, "- fix bug");

    for bad in [
        json!({"project": "cadence", "issue": "bad", "repo": "favcrm/cadence", "pr": 1, "head": head}),
        json!({"project": "cadence", "issue": "CAD-3060", "repo": "favcrm/cadence", "pr": 1, "head": head, "extra": true}),
        json!({"project": "cadence", "issue": "CAD-3060", "repo": "favcrm/cadence", "pr": 1, "head": head, "actions": []}),
        json!({"project": "cadence", "issue": "CAD-3060", "repo": "favcrm/cadence", "pr": 1, "head": head, "actions": ["approve"]}),
        json!({"project": "cadence", "issue": "CAD-3060", "repo": "favcrm/cadence", "pr": 1, "head": head, "actions": ["approve", "approve", "enqueue"]}),
        json!({"project": "cadence", "issue": "CAD-3060", "repo": "favcrm/cadence", "pr": 1, "head": head, "summary": ""}),
        json!({"project": "cadence", "issue": "CAD-3060", "repo": "favcrm/cadence", "pr": 1, "head": head, "summary": "user"}),
        json!({"project": "cadence", "issue": "CAD-3060", "repo": "favcrm/cadence", "pr": 1, "head": head, "summary": "daemon"}),
        json!({"project": "cadence", "issue": "CAD-3060", "repo": "favcrm/cadence", "pr": 1, "head": head, "summary": "x".repeat(201)}),
        json!({"project": "cadence", "issue": "CAD-3060", "repo": "favcrm/cadence", "pr": 1, "head": head, "summary": "bad\u{0085}ctrl"}),
        json!({"project": "cadence", "issue": "CAD-3060", "repo": "favcrm/cadence", "pr": 1, "head": head, "summary": "line1\nline2"}),
    ] {
        assert!(
            parse_delivery_request_enqueue_call(&bad).is_err(),
            "expected error for {bad}"
        );
    }

    assert!(supports_url_elicitation(
        &json!({"params": {"capabilities": {"elicitation": {"url": {}}}}})
    ));
    assert!(!supports_url_elicitation(
        &json!({"params": {"capabilities": {"elicitation": {"form": {}}}}})
    ));
    assert!(!supports_url_elicitation(
        &json!({"params": {"capabilities": {}}})
    ));

    let elicit = build_url_elicitation_request(
        json!("elicit_1"),
        "acme",
        &json!({
            "id": "apr_1234",
            "short_code": "APR-ABCD1234",
            "repo": "favcrm/cadence",
            "pr": 42,
            "head": head,
            "url": "https://fav-limited.cadencecloud.app/projects/cadence/issues/CAD-3060?approval=apr_1234"
        }),
    )
    .unwrap();
    assert_eq!(elicit["method"], "elicitation/create");
    assert_eq!(elicit["params"]["mode"], "url");
    assert_ne!(elicit["params"]["mode"], "form");
    assert_eq!(elicit["params"]["elicitationId"], "apr_1234");
    assert!(elicit["params"]["message"]
        .as_str()
        .unwrap()
        .contains("cadence --org acme approve APR-ABCD1234"));

    for bad_url in [
        "https://",
        "https:///missing-host",
        "https://fav.example/a b",
        "https://fav.example/a\nb",
        "http://fav.example/insecure",
    ] {
        assert!(
            build_url_elicitation_request(
                json!("elicit_1"),
                "acme",
                &json!({
                    "id": "apr_1234",
                    "short_code": "APR-ABCD1234",
                    "repo": "favcrm/cadence",
                    "pr": 42,
                    "head": head,
                    "url": bad_url
                }),
            )
            .is_err(),
            "expected error for url {bad_url}"
        );
    }
    assert!(build_url_elicitation_request(
        json!("elicit_1"),
        "acme",
        &json!({
            "id": "apr_1234",
            "short_code": "APR-\x1bBAD",
            "repo": "favcrm/cadence",
            "pr": 42,
            "head": head,
            "url": "https://fav-limited.cadencecloud.app/projects/cadence/issues/CAD-3060?approval=apr_1234"
        }),
    )
    .is_err());

    let (tx, rx) = mpsc::sync_channel::<String>(64);
    let mut pending = VecDeque::new();
    let mut out: Vec<u8> = Vec::new();
    // A JSON-RPC request carrying the same id must be buffered, not treated as our reply.
    tx.send(json!({"jsonrpc":"2.0","id":"elicit_1","method":"tools/list"}).to_string())
        .unwrap();
    for idx in 1..MAX_ELICIT_BUFFERED_LINES {
        tx.send(json!({"jsonrpc":"2.0","id":idx,"method":"notifications/progress"}).to_string())
            .unwrap();
    }
    let (status, buffered) = await_elicitation_reply(
        &json!("elicit_1"),
        &mut out,
        &mut pending,
        &rx,
        Duration::from_millis(200),
    );
    assert_eq!(status, "interrupted");
    assert_eq!(buffered, MAX_ELICIT_BUFFERED_LINES);
    assert_eq!(pending.len(), MAX_ELICIT_BUFFERED_LINES);
}

#[test]
fn delivery_request_enqueue_loopback_end_to_end_url_elicitation_and_fallback() {
    use crate::local_assignment::reporting;
    use crate::private_app_update::test_helpers;
    use std::sync::{
        atomic::{AtomicUsize, Ordering},
        Arc,
    };

    let root = std::env::temp_dir().join(format!("cad3060-mcp-{}", uuid::Uuid::new_v4()));
    let state_dir = root.join("state");
    let auth_dir = root.join("auth");
    std::fs::create_dir_all(&state_dir).unwrap();
    std::fs::create_dir_all(&auth_dir).unwrap();

    let head = "c".repeat(40);
    let other_head = "d".repeat(40);
    let mode = Arc::new(AtomicUsize::new(0));
    let mode_srv = Arc::clone(&mode);
    let head_srv = head.clone();
    let other_head_srv = other_head.clone();
    let artifact_id = format!("art-{}", "1".repeat(32));
    let dummy_hex = "0".repeat(64);

    let (endpoint, handle) = test_helpers::spawn_platform_loopback(
        8,
        artifact_id,
        dummy_hex,
        move |path, req| match path {
            "/__platform/cli/call" => {
                assert_eq!(req["verb"], "approval_request_create");
                let args = &req["arguments"];
                match mode_srv.load(Ordering::SeqCst) {
                    1 => (
                        409,
                        json!({"ok": false, "error": {"code": "gate_not_ready", "message": "CI is still running"}}),
                    ),
                    2 => (
                        200,
                        json!({
                            "ok": true,
                            "request": {
                                "id": "apr_9999",
                                "short_code": "APR-MISMATCH",
                                "project": args["project"],
                                "issue": args["issue"],
                                "repo": args["repo"],
                                "pr": args["pr"],
                                "head": other_head_srv,
                                "state": "pending",
                                "url": "https://fav-limited.cadencecloud.app/projects/cadence/issues/CAD-3060?approval=apr_9999"
                            }
                        }),
                    ),
                    _ => (
                        200,
                        json!({
                            "ok": true,
                            "request": {
                                "id": "apr_3060",
                                "short_code": "APR-3060CAFE",
                                "project": args["project"],
                                "issue": args["issue"],
                                "repo": args["repo"],
                                "pr": args["pr"],
                                "head": head_srv,
                                "state": "pending",
                                "url": "https://fav-limited.cadencecloud.app/projects/cadence/issues/CAD-3060?approval=apr_3060"
                            }
                        }),
                    ),
                }
            }
            _ => (404, json!({"error": {"code": "not_found"}})),
        },
    );

    let message_id = "msg-cad3060-mcp";
    let ko = test_helpers::kickoff(
        "delivery-agent",
        "CAD-3060",
        "/tmp/wt",
        message_id,
        &endpoint,
        None,
    );
    reporting::store_kickoff_binding(&state_dir, "acme", &endpoint, &ko, "enqueue PR").unwrap();
    let target = test_helpers::remote_target(&endpoint);
    let slot = test_helpers::write_agent_slot(&state_dir, message_id, &target);

    let call_args = json!({
        "project": "cadence",
        "issue": "CAD-3060",
        "repo": "favcrm/cadence",
        "pr": 2431,
        "head": head,
    });

    // 1. URL-mode elicitation happy path with interleaved ping + queued request.
    let call = parse_delivery_request_enqueue_call(&call_args).unwrap();
    let mut next_rpc_id = 1u64;
    let mut stdout: Vec<u8> = Vec::new();
    let mut pending = VecDeque::new();
    let (tx, rx) = mpsc::sync_channel::<String>(8);
    tx.send(json!({"jsonrpc":"2.0","id":"ping_1","method":"ping"}).to_string())
        .unwrap();
    tx.send(json!({"jsonrpc":"2.0","id":77,"method":"tools/list"}).to_string())
        .unwrap();
    tx.send(json!({"jsonrpc":"2.0","id":"elicit_1","result":{"action":"accept"}}).to_string())
        .unwrap();

    let url_out: Value = serde_json::from_str(
        &execute_delivery_request_enqueue_with(
            &auth_dir,
            &target,
            &slot,
            call.clone(),
            10,
            true,
            &mut next_rpc_id,
            &mut stdout,
            &mut pending,
            &rx,
            Duration::from_secs(2),
        )
        .unwrap(),
    )
    .unwrap();
    assert_eq!(url_out["elicitation_mode"], "url");
    assert_eq!(url_out["elicitation_action"], "accept");
    assert_eq!(url_out["queued_inbound"], 1);
    assert_eq!(
        url_out["approve_command"],
        "cadence --org acme approve APR-3060CAFE"
    );
    assert_eq!(pending.len(), 1);
    let emitted: Vec<Value> = String::from_utf8(stdout)
        .unwrap()
        .lines()
        .map(|l| serde_json::from_str::<Value>(l).unwrap())
        .collect();
    assert_eq!(emitted.len(), 2);
    assert_eq!(emitted[0]["method"], "elicitation/create");
    assert_eq!(emitted[0]["params"]["mode"], "url");
    assert_eq!(emitted[1]["id"], "ping_1");

    // 2. Clean CLI fallback when client does not advertise capabilities.elicitation.url.
    let mut fb_stdout: Vec<u8> = Vec::new();
    let fb_out: Value = serde_json::from_str(
        &execute_delivery_request_enqueue_with(
            &auth_dir,
            &target,
            &slot,
            call.clone(),
            10,
            false,
            &mut next_rpc_id,
            &mut fb_stdout,
            &mut pending,
            &rx,
            Duration::from_secs(2),
        )
        .unwrap(),
    )
    .unwrap();
    assert_eq!(fb_out["elicitation_mode"], "fallback_cli");
    assert!(fb_stdout.is_empty());

    // 3. Domain 409 conflict surfaces cleanly without emitting elicitation.
    mode.store(1, Ordering::SeqCst);
    let err_conflict = execute_delivery_request_enqueue_with(
        &auth_dir,
        &target,
        &slot,
        call.clone(),
        10,
        true,
        &mut next_rpc_id,
        &mut fb_stdout,
        &mut pending,
        &rx,
        Duration::from_secs(2),
    )
    .unwrap_err();
    assert!(
        err_conflict.to_string().contains("gate_not_ready"),
        "{err_conflict}"
    );
    assert!(fb_stdout.is_empty());

    // 4. Mismatched head receipt refused fail-closed before emitting elicitation.
    mode.store(2, Ordering::SeqCst);
    let err_head = execute_delivery_request_enqueue_with(
        &auth_dir,
        &target,
        &slot,
        call,
        10,
        true,
        &mut next_rpc_id,
        &mut fb_stdout,
        &mut pending,
        &rx,
        Duration::from_secs(2),
    )
    .unwrap_err();
    assert!(err_head.to_string().contains("does not name"), "{err_head}");
    assert!(fb_stdout.is_empty());

    let _ = std::fs::remove_dir_all(&root);
    drop(handle);
}

#[test]
fn bundle_tools_policy_filters_list_and_refuses_disallowed_calls() {
    let generated = vec![PlatformTool {
        name: "stripe_charges_list".into(),
        platform: "stripe".into(),
        tool: "charges_list".into(),
        description: "List charges".into(),
        effect: "read".into(),
        connected_read: true,
    }];
    let all_tools = tools(&generated);
    let listed_names = |policy: Option<&BundleToolsPolicy>| -> Vec<String> {
        filter_tools_by_policy(all_tools.clone(), policy)
            .as_array()
            .unwrap()
            .iter()
            .map(|entry| entry["name"].as_str().unwrap().to_string())
            .collect()
    };

    // Unrestricted policy advertises everything.
    assert_eq!(listed_names(None).len(), STATIC_TOOL_NAMES.len() + 1);

    // `filter_tools_to_self_only` strips every tool except `self` on fail-closed error paths.
    let self_only = filter_tools_to_self_only(all_tools.clone())
        .as_array()
        .unwrap()
        .iter()
        .map(|entry| entry["name"].as_str().unwrap().to_string())
        .collect::<Vec<_>>();
    assert_eq!(self_only, vec!["self".to_string()]);

    // `deny_all_mcp()` (malformed tools fail-closed) hides & refuses EVERY non-`self` tool,
    // including ungrouped static tools (`memory_propose`, `workspace_skill_show`, etc.).
    let deny_all = BundleToolsPolicy::deny_all_mcp();
    assert_eq!(listed_names(Some(&deny_all)), vec!["self".to_string()]);
    assert!(check_tool_call_policy("self", &json!({}), false, Some(&deny_all)).is_ok());
    for denied in [
        "memory_propose",
        "workspace_skill_show",
        "memory_match",
        "thread_search",
        "issue_show",
        "app_call",
        "wiki_search",
    ] {
        assert!(
            check_tool_call_policy(denied, &json!({}), false, Some(&deny_all)).is_err(),
            "{denied} must fail closed under deny_all_mcp"
        );
    }
    assert!(
        check_tool_call_policy("stripe_charges_list", &json!({}), true, Some(&deny_all)).is_err()
    );

    // `disabled_tools: ["wiki", "memory_propose"]` with empty `enabled_tools` hides & refuses wiki,
    // `memory_propose`, and opt-in `cadence_writes` tools, while keeping reads/PR review tools open.
    let wiki_policy = BundleToolsPolicy {
        allowed_apps: None,
        enabled_tools: vec![],
        disabled_tools: vec!["wiki".into(), "memory_propose".into()],
    };
    let names = listed_names(Some(&wiki_policy));
    assert!(names.contains(&"self".to_string()));
    assert!(names.contains(&"issue_show".to_string()));
    assert!(names.contains(&"project_schema".to_string()));
    assert!(names.contains(&"project_financials_summary".to_string()));
    assert!(names.contains(&"issue_request_review".to_string()));
    assert!(names.contains(&"delivery_request_enqueue".to_string()));
    assert!(names.contains(&"memory_match".to_string()));
    assert!(!names.contains(&"wiki_search".to_string()));
    assert!(!names.contains(&"wiki_read".to_string()));
    assert!(!names.contains(&"memory_propose".to_string()));
    for opt_in_tool in [
        "issue_deliverable_submit",
        "issue_set_fields",
        "project_variation_propose",
        "project_quotation_draft",
        "project_bill_submit",
    ] {
        assert!(
            !names.contains(&opt_in_tool.to_string()),
            "{opt_in_tool} must be hidden without cadence_writes"
        );
        let err = check_tool_call_policy(opt_in_tool, &json!({}), false, Some(&wiki_policy))
            .expect_err("opt-in cadence_writes tool must be refused when enabled_tools lacks it");
        assert!(
            err.to_string()
                .contains("requires opt-in group 'cadence_writes'"),
            "{err}"
        );
    }
    assert!(check_tool_call_policy("self", &json!({}), false, Some(&wiki_policy)).is_ok());
    assert!(check_tool_call_policy(
        "issue_show",
        &json!({"id": "CAD-1"}),
        false,
        Some(&wiki_policy)
    )
    .is_ok());
    assert!(check_tool_call_policy(
        "issue_request_review",
        &json!({}),
        false,
        Some(&wiki_policy)
    )
    .is_ok());
    assert!(
        check_tool_call_policy("wiki_search", &json!({"q": "x"}), false, Some(&wiki_policy))
            .is_err()
    );
    assert!(check_tool_call_policy(
        "wiki_read",
        &json!({"path": "global/a.md"}),
        false,
        Some(&wiki_policy)
    )
    .is_err());
    assert!(
        check_tool_call_policy("memory_propose", &json!({}), false, Some(&wiki_policy)).is_err()
    );

    // Opting into `cadence_writes` advertises & allows opt-in write tools, unless explicitly disabled.
    let cadence_writes_policy = BundleToolsPolicy {
        allowed_apps: None,
        enabled_tools: vec!["cadence_writes".into()],
        disabled_tools: vec!["project_bill_submit".into()],
    };
    let names = listed_names(Some(&cadence_writes_policy));
    assert!(names.contains(&"issue_set_fields".to_string()));
    assert!(names.contains(&"project_quotation_draft".to_string()));
    assert!(!names.contains(&"project_bill_submit".to_string()));
    assert!(check_tool_call_policy(
        "issue_set_fields",
        &json!({"id": "CAD-1"}),
        false,
        Some(&cadence_writes_policy)
    )
    .is_ok());
    assert!(check_tool_call_policy(
        "project_bill_submit",
        &json!({}),
        false,
        Some(&cadence_writes_policy)
    )
    .is_err());

    // `disabled_tools: ["apps", "catalog", "board", "artifacts", "private_app"]` wins even with `cadence_writes`.
    let grouped_policy = BundleToolsPolicy {
        allowed_apps: None,
        enabled_tools: vec!["cadence_writes".into()],
        disabled_tools: vec![
            "apps".into(),
            "catalog".into(),
            "board".into(),
            "artifacts".into(),
            "private_app".into(),
        ],
    };
    let names = listed_names(Some(&grouped_policy));
    for blocked in [
        "app_describe",
        "app_skill",
        "app_call",
        "stripe_charges_list",
        "issue_show",
        "issue_bundle",
        "delivery_request_enqueue",
        "issue_deliverable_submit",
        "issue_set_fields",
        "app_run_artifact",
        "private_app_prepare",
        "private_app_apply",
    ] {
        assert!(!names.contains(&blocked.to_string()), "{blocked} leaked");
        let is_platform = blocked == "stripe_charges_list";
        assert!(
            check_tool_call_policy(blocked, &json!({}), is_platform, Some(&grouped_policy))
                .is_err(),
            "{blocked} should be refused"
        );
    }

    // `allowed_apps: []` disables all app_* tools in list & call.
    let no_apps_policy = BundleToolsPolicy {
        allowed_apps: Some(vec![]),
        enabled_tools: vec![],
        disabled_tools: vec![],
    };
    let names = listed_names(Some(&no_apps_policy));
    assert!(!names.contains(&"app_describe".to_string()));
    assert!(!names.contains(&"app_call".to_string()));
    assert!(check_tool_call_policy(
        "app_describe",
        &json!({"app": "github"}),
        false,
        Some(&no_apps_policy)
    )
    .is_err());

    // `allowed_apps: ["github"]` permits github, refuses crm or missing app.
    let github_only = BundleToolsPolicy {
        allowed_apps: Some(vec!["github".into()]),
        enabled_tools: vec![],
        disabled_tools: vec![],
    };
    let names = listed_names(Some(&github_only));
    assert!(names.contains(&"app_describe".to_string()));
    assert!(names.contains(&"app_call".to_string()));
    assert!(check_tool_call_policy(
        "app_describe",
        &json!({"app": "github"}),
        false,
        Some(&github_only)
    )
    .is_ok());
    assert!(check_tool_call_policy(
        "app_call",
        &json!({"app": "GitHub", "operation": "status"}),
        false,
        Some(&github_only)
    )
    .is_ok());
    assert!(check_tool_call_policy(
        "app_describe",
        &json!({"app": "crm"}),
        false,
        Some(&github_only)
    )
    .is_err());
    assert!(check_tool_call_policy(
        "app_skill",
        &json!({"app": "crm", "skill": "s"}),
        false,
        Some(&github_only)
    )
    .is_err());
    assert!(check_tool_call_policy(
        "app_call",
        &json!({"app": "crm", "operation": "records.list"}),
        false,
        Some(&github_only)
    )
    .is_err());
    assert!(check_tool_call_policy(
        "app_call",
        &json!({"operation": "status"}),
        false,
        Some(&github_only)
    )
    .is_err());
}

#[test]
fn resolve_bundle_tools_policy_fails_closed_on_identity_binding_and_rpc_errors() {
    use crate::local_assignment::reporting::store_kickoff_binding;
    use crate::local_assignment::Kickoff;
    use std::os::unix::fs::PermissionsExt;

    let dir = tempfile::tempdir().unwrap();
    let org_id = format!("org_{}", "1".repeat(32));

    // 1. Unreachable daemon fails closed (no `Ok(None)`).
    let err_rpc = resolve_active_bundle_tools_policy(dir.path(), "coder1")
        .expect_err("unreachable daemon must fail closed");
    assert!(!err_rpc.to_string().is_empty());

    // 2. Identity mismatch and malformed/missing `running` fail closed.
    assert!(resolve_bundle_tools_from_identity(
        dir.path(),
        "coder1",
        &json!({"alias": "other-agent", "running": []})
    )
    .is_err());
    assert!(resolve_bundle_tools_from_identity(
        dir.path(),
        "coder1",
        &json!({"alias": "coder1", "running": "not-an-array"})
    )
    .is_err());
    assert!(resolve_bundle_tools_from_identity(
        dir.path(),
        "coder1",
        &json!({"alias": "coder1", "running": [{"id": ""}]})
    )
    .is_err());

    // 3. Native turn (no `.bind` file) yields `Ok(None)`.
    assert_eq!(
        resolve_bundle_tools_from_identity(
            dir.path(),
            "coder1",
            &json!({"alias": "coder1", "running": [{"id": "native-msg-1"}]})
        )
        .unwrap(),
        None
    );

    // 4. Two held hosted turns merge conservatively (`allowed_apps` intersection + `disabled_tools` union).
    let store_turn = |msg_id: &'static str, claim_id: &'static str, bundle: Value| {
        let ko = Kickoff {
            alias: "coder1",
            issue_id: "CAD-3064",
            assignment_id: "hla_00000000000000000000000000000001",
            worktree: "/tmp/wt",
            message_id: msg_id,
            claim_id,
            generation: 1,
            organization_id: &org_id,
            audience: "https://acme.example",
            subject_id: Some("sub_12345"),
            issuer: Some("https://auth.example"),
            profile_id: None,
            action: "start",
            note: None,
            review: None,
            task_bundle: Some(bundle),
        };
        store_kickoff_binding(dir.path(), "acme", "https://acme.example", &ko, "go").unwrap();
    };
    store_turn(
        "msg-guard-1",
        "hlc_00000000000000000000000000000001",
        json!({"tools": {"allowed_apps": ["github", "waba"], "enabled_tools": ["cadence_writes", "channels_post"], "disabled_tools": ["wiki"]}}),
    );
    store_turn(
        "msg-guard-2",
        "hlc_00000000000000000000000000000002",
        json!({"tools": {"allowed_apps": ["waba", "crm"], "enabled_tools": ["cadence_writes"], "disabled_tools": ["catalog"]}}),
    );
    let merged = resolve_bundle_tools_from_identity(
        dir.path(),
        "coder1",
        &json!({
            "alias": "coder1",
            "running": [{"id": "msg-guard-1"}, {"id": "msg-guard-2"}]
        }),
    )
    .unwrap()
    .expect("merged policy present");
    assert_eq!(merged.allowed_apps, Some(vec!["waba".to_string()]));
    assert_eq!(merged.enabled_tools, vec!["cadence_writes".to_string()]);
    assert_eq!(
        merged.disabled_tools,
        vec!["wiki".to_string(), "catalog".to_string()]
    );

    // 5. Non-private (0o644) or symlinked `.bind` file fails closed.
    let bind_file = dir.path().join("hosted-assignments/msg-guard-1.bind");
    std::fs::set_permissions(&bind_file, std::fs::Permissions::from_mode(0o644)).unwrap();
    assert!(resolve_bundle_tools_from_identity(
        dir.path(),
        "coder1",
        &json!({"alias": "coder1", "running": [{"id": "msg-guard-1"}]})
    )
    .is_err());

    std::fs::remove_file(&bind_file).unwrap();
    let target_bind = dir.path().join("hosted-assignments/msg-guard-2.bind");
    std::os::unix::fs::symlink(&target_bind, &bind_file).unwrap();
    assert!(resolve_bundle_tools_from_identity(
        dir.path(),
        "coder1",
        &json!({"alias": "coder1", "running": [{"id": "msg-guard-1"}]})
    )
    .is_err());
}

#[test]
fn compact_discovery_hides_full_list_and_respects_bundle_policy() {
    let generated = vec![PlatformTool {
        name: "stripe_charges_list".into(),
        platform: "stripe".into(),
        tool: "charges_list".into(),
        description: "List charges".into(),
        effect: "read".into(),
        connected_read: true,
    }];
    let all_tools = tools(&generated);

    // Unrestricted catalog collapses to [self, find_tools, use_tool].
    let unrestricted = filter_tools_by_policy(all_tools.clone(), None);
    let compact = compact_advertised_tools(&unrestricted);
    let compact_names: Vec<&str> = compact
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|e| e.get("name").and_then(Value::as_str))
        .collect();
    assert_eq!(compact_names, vec!["self", "find_tools", "use_tool"]);

    // Fail-closed self-only catalog stays strictly ["self"].
    let deny_all = BundleToolsPolicy::deny_all_mcp();
    let denied_filtered = filter_tools_by_policy(all_tools.clone(), Some(&deny_all));
    let denied_compact = compact_advertised_tools(&denied_filtered);
    let denied_names: Vec<&str> = denied_compact
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|e| e.get("name").and_then(Value::as_str))
        .collect();
    assert_eq!(denied_names, vec!["self"]);

    // Filtered find_tools overview/query/id never leak disallowed tools.
    let policy = BundleToolsPolicy {
        allowed_apps: Some(vec![]),
        enabled_tools: vec![],
        disabled_tools: vec!["wiki".into(), "catalog".into()],
    };
    let filtered = filter_tools_by_policy(all_tools, Some(&policy));
    let overview: Value =
        serde_json::from_str(&execute_find_tools(&json!({}), &filtered).unwrap()).unwrap();
    assert!(overview["groups"].get("wiki").is_none());
    assert!(overview["groups"].get("catalog").is_none());
    assert!(overview["groups"].get("apps").is_none());
    assert!(overview["groups"].get("board").is_some());

    let search: Value =
        serde_json::from_str(&execute_find_tools(&json!({"query": "issue"}), &filtered).unwrap())
            .unwrap();
    let match_ids: Vec<&str> = search["matches"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|m| m["id"].as_str())
        .collect();
    assert!(match_ids.contains(&"issue_show"));
    assert!(!match_ids.contains(&"issue_deliverable_submit"));
    assert!(!match_ids.contains(&"wiki_search"));

    let detail: Value =
        serde_json::from_str(&execute_find_tools(&json!({"id": "issue_show"}), &filtered).unwrap())
            .unwrap();
    assert_eq!(detail["tool"]["name"], "issue_show");
    assert!(detail["tool"]["inputSchema"].is_object());
    assert!(execute_find_tools(&json!({"id": "wiki_search"}), &filtered).is_err());
    assert!(execute_find_tools(&json!({"id": "issue_deliverable_submit"}), &filtered).is_err());
    assert!(execute_find_tools(&json!({"query": "issue", "id": "issue_show"}), &filtered).is_err());
}

#[test]
fn use_tool_parses_args_and_rejects_recursive_or_disallowed_calls() {
    assert_eq!(
        parse_use_tool_args(&json!({"id": "issue_show", "args": {"id": "CAD-1"}})).unwrap(),
        ("issue_show".to_string(), json!({"id": "CAD-1"}))
    );
    assert_eq!(
        parse_use_tool_args(&json!({"id": "issue_show", "args": "{\"id\":\"CAD-2\"}"})).unwrap(),
        ("issue_show".to_string(), json!({"id": "CAD-2"}))
    );
    assert_eq!(
        parse_use_tool_args(&json!({"id": "self"})).unwrap(),
        ("self".to_string(), json!({}))
    );
    assert!(parse_use_tool_args(&json!({"id": "find_tools"})).is_err());
    assert!(parse_use_tool_args(&json!({"id": "use_tool"})).is_err());
    assert!(parse_use_tool_args(&json!({"id": "issue_show", "args": "[1,2]"})).is_err());

    // execute_tool_call enforces BundleToolsPolicy identically for use_tool targets.
    let dir = tempfile::tempdir().unwrap();
    let (tx, rx) = mpsc::sync_channel::<String>(1);
    drop(tx);
    let mut discovered = Some(Vec::new());
    let mut next_id = 1u64;
    let mut stdout: Vec<u8> = Vec::new();
    let mut pending = VecDeque::new();
    let policy = BundleToolsPolicy {
        allowed_apps: None,
        enabled_tools: vec![],
        disabled_tools: vec!["wiki".into()],
    };
    let err_wiki = execute_tool_call(
        dir.path(),
        "coder1",
        "wiki_search",
        &json!({"q": "cadence"}),
        Some(&policy),
        &mut discovered,
        false,
        &mut next_id,
        &mut stdout,
        &mut pending,
        &rx,
    )
    .unwrap_err();
    assert!(err_wiki.to_string().contains("disabled"), "{err_wiki}");

    let err_write = execute_tool_call(
        dir.path(),
        "coder1",
        "issue_deliverable_submit",
        &json!({"id": "CAD-1", "summary": "done"}),
        Some(&policy),
        &mut discovered,
        false,
        &mut next_id,
        &mut stdout,
        &mut pending,
        &rx,
    )
    .unwrap_err();
    assert!(
        err_write.to_string().contains("cadence_writes"),
        "{err_write}"
    );
}
