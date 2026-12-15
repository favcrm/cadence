use super::*;
use crate::private_app_update::test_helpers;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{SystemTime, UNIX_EPOCH};

struct HomeEnvGuard {
    prev_home: Option<std::ffi::OsString>,
    prev_xdg: Option<std::ffi::OsString>,
    _lock: std::sync::MutexGuard<'static, ()>,
}

impl HomeEnvGuard {
    fn enter(root: &Path) -> Self {
        let lock = crate::home::CAD1922_ENV_LOCK
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        let prev_home = std::env::var_os("HOME");
        let prev_xdg = std::env::var_os("XDG_CONFIG_HOME");
        let config = root.join("config");
        fs::create_dir_all(&config).unwrap();
        std::env::set_var("HOME", root);
        std::env::set_var("XDG_CONFIG_HOME", &config);
        Self {
            prev_home,
            prev_xdg,
            _lock: lock,
        }
    }
}

impl Drop for HomeEnvGuard {
    fn drop(&mut self) {
        match &self.prev_home {
            Some(v) => std::env::set_var("HOME", v),
            None => std::env::remove_var("HOME"),
        }
        match &self.prev_xdg {
            Some(v) => std::env::set_var("XDG_CONFIG_HOME", v),
            None => std::env::remove_var("XDG_CONFIG_HOME"),
        }
    }
}

fn write_login(root: &Path, endpoint: &str, caps: &[&str]) -> PathBuf {
    let auth_dir = root.join("config/cadence/remote-auth");
    fs::create_dir_all(&auth_dir).unwrap();
    fs::set_permissions(&auth_dir, fs::Permissions::from_mode(0o700)).unwrap();
    let path = auth_dir.join("cli-acme.json");
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_secs();
    let body = json!({
        "version": "hosted-cadence-auth.v1",
        "organization_id": "org_1",
        "organization_slug": "acme",
        "audience": endpoint,
        "issuer": "https://auth.example",
        "subject_id": "sub_12345",
        "capabilities": caps,
        "access_token": format!("hct_{}", "a".repeat(43)),
        "expires_at": now + 3600,
    });
    fs::write(&path, serde_json::to_vec(&body).unwrap()).unwrap();
    fs::set_permissions(&path, fs::Permissions::from_mode(0o600)).unwrap();
    auth_dir
}

type RecordedRequests = Arc<Mutex<Vec<(String, Value)>>>;

fn spawn_mock_board(
    issue_payload: Value,
    zip_bytes: Vec<u8>,
    override_digest: Option<String>,
    review_id: String,
    profile_tools: Option<Vec<String>>,
) -> (String, RecordedRequests, std::thread::JoinHandle<()>) {
    let digest_hex = override_digest.unwrap_or_else(|| test_helpers::sha256_hex(&zip_bytes));
    let zip_sha256 = format!("sha256:{digest_hex}");
    let pkg_digest = format!("sha256:{}", "d".repeat(64));
    let recorded = Arc::new(Mutex::new(Vec::<(String, Value)>::new()));
    let recorded_srv = Arc::clone(&recorded);
    let art_id = format!("art-{}", "1".repeat(32));
    let total = zip_bytes.len();
    let b64 = base64::engine::general_purpose::STANDARD.encode(&zip_bytes);

    let (endpoint, handle) = test_helpers::spawn_platform_loopback(
        64,
        art_id,
        digest_hex.clone(),
        move |path, req| match path {
            "/__platform/wiki/call" => {
                let action = req["action"].as_str().unwrap_or("").to_string();
                recorded_srv
                    .lock()
                    .unwrap()
                    .push((action, req["arguments"].clone()));
                (200, json!({"entries": []}))
            }
            "/__platform/cli/call" => {
                let verb = req["verb"].as_str().unwrap_or("").to_string();
                let args = req["arguments"].clone();
                recorded_srv
                    .lock()
                    .unwrap()
                    .push((verb.clone(), args.clone()));
                match verb.as_str() {
                    "issue_show" => (200, issue_payload.clone()),
                    "issue_history" => (200, json!({"comments": []})),
                    "agent_profile_show" => match &profile_tools {
                        Some(tools) => (
                            200,
                            json!({"profile": {"id": args["id"], "enabled_tools": tools}}),
                        ),
                        None => (404, json!({"ok": false, "code": "not_found"})),
                    },
                    "artifact_show" => (
                        200,
                        json!({"versions": [{"id": args["id"], "version": 1, "kind": "private-app-zip", "title": "app-update.zip", "bytes": total, "digest": digest_hex}]}),
                    ),
                    "artifact_read" => (
                        200,
                        json!({
                            "file": {"id": args["id"], "version": 1, "kind": "private-app-zip", "title": "app-update.zip", "bytes": total, "digest": digest_hex},
                            "offset": 0, "total": total, "content_base64": b64,
                        }),
                    ),
                    "platform_call" => {
                        let tool = args["tool"].as_str().unwrap_or("");
                        (
                            200,
                            json!({"ok": true, "data": test_helpers::review_tool_data(tool, &review_id, &pkg_digest, &zip_sha256)}),
                        )
                    }
                    _ => (404, json!({"ok": false, "code": "not_found"})),
                }
            }
            _ => (404, json!({"ok": false, "code": "not_found"})),
        },
    );
    (endpoint, recorded, handle)
}

#[test]
fn private_app_dispatch_custody_mcp_lifecycle_and_settle_cleanup() {
    let root = std::env::temp_dir().join(format!("cad2584-del-e2e-{}", uuid::Uuid::new_v4()));
    let state_dir = root.join("state");
    fs::create_dir_all(&state_dir).unwrap();
    let _env = HomeEnvGuard::enter(&root);

    let art_id = format!("art-{}", "1".repeat(32));
    let zip_bytes = b"PK\x03\x04\x14\x00\x00\x00\x00\x00dispatch-custody-e2e".to_vec();
    let review_id = format!("par_{}", "f".repeat(32));
    let expected_digest = format!("sha256:{}", "e".repeat(64));
    let pkg_digest = format!("sha256:{}", "d".repeat(64));

    let issue_payload = json!({
        "issue": {
            "id": "CAD-2584",
            "title": "Update My Private App",
            "frontmatter": {
                "private_app_update": {
                    "install_id": "install_app1",
                    "expected_digest": expected_digest,
                    "expected_generation": "c1:g1",
                    "dedicated_updater": "agents/ap_updater",
                }
            }
        },
        "artifacts": [{"id": art_id, "kind": "private-app-zip", "version": 1, "name": "my-app.zip"}]
    });

    let (endpoint, recorded, handle) = spawn_mock_board(
        issue_payload,
        zip_bytes.clone(),
        None,
        review_id.clone(),
        Some(vec!["cadence_writes".into()]),
    );
    // Dispatcher login deliberately lacks cli.write: readiness must come from the updater profile's cadence_writes.
    let auth_dir = write_login(&root, &endpoint, &["cli.read", "wiki.read"]);
    let target = test_helpers::remote_target(&endpoint);
    let message_id = "msg-delivery-e2e";
    let kickoff = test_helpers::kickoff(
        "updater-codex",
        "CAD-2584",
        "/tmp/wt-e2e",
        message_id,
        &endpoint,
        Some("ap_updater"),
    );

    let delivered_text = Arc::new(Mutex::new(String::new()));
    let delivered_text_cb = Arc::clone(&delivered_text);
    let result = deliver_kickoff_with_adapter(
        &target,
        &state_dir,
        &kickoff,
        10,
        &|| Some("codex/managed".to_string()),
        &|params| {
            *delivered_text_cb.lock().unwrap() = params["text"].as_str().unwrap_or("").to_string();
            Ok(json!({"message": message_id, "state": "queued"}))
        },
    )
    .unwrap();

    let text = delivered_text.lock().unwrap().clone();
    assert!(text.contains(&format!("Private app package_ref: {art_id}")));
    assert!(text.contains("agents/ap_updater"));
    let zip_path =
        super::super::reporting::private_app_package_path(&state_dir, message_id).unwrap();
    assert!(zip_path.exists());
    assert!(!text.contains(&zip_path.display().to_string()));
    let binding = super::super::reporting::hosted_binding_target(&state_dir, message_id)
        .unwrap()
        .unwrap();
    let pkg = binding.private_app_package.expect("package custody bound");
    assert_eq!(pkg.artifact_ref, art_id);
    assert_eq!(pkg.file_name, "app-update.zip");

    let note_path = PathBuf::from(result["note"].as_str().unwrap());
    let note_json: Value = serde_json::from_slice(&fs::read(&note_path).unwrap()).unwrap();
    assert_eq!(note_json["private_app_package"]["package_ref"], art_id);

    // Now run Codex MCP lifecycle (prepare -> status -> apply -> reconcile) using bound custody.
    let slot = test_helpers::write_agent_slot(&state_dir, message_id, &target);
    let invoke = |tool, args: Value| -> Value {
        serde_json::from_str(
            &crate::mcp_agent::invoke_private_app_tool_with(
                &auth_dir, &state_dir, message_id, &target, &slot, tool, &args, 10,
            )
            .unwrap(),
        )
        .unwrap()
    };
    assert_eq!(
        invoke(
            "private_app_prepare",
            json!({"package_ref": pkg.artifact_ref})
        )["data"]["id"],
        review_id
    );
    assert_eq!(
        invoke("private_app_status", json!({"id": review_id}))["data"]["outcome"],
        "authorized"
    );
    assert_eq!(
        invoke(
            "private_app_apply",
            json!({"id": review_id, "digest": pkg_digest, "zip_sha256": pkg.zip_sha256})
        )["data"]["state"],
        "installed"
    );
    assert_eq!(
        invoke("private_app_reconcile", json!({"id": review_id}))["data"]["outcome"],
        "applied"
    );

    // Settle binding and confirm custody ZIP is deleted.
    super::super::reporting::settle_binding_for_test(&state_dir, message_id).unwrap();
    assert!(!zip_path.exists());

    let log = recorded.lock().unwrap();
    assert!(log.iter().any(|(v, _)| v == "agent_profile_show"));
    assert!(log.iter().any(|(v, _)| v == "artifact_read"));
    let _ = fs::remove_dir_all(&root);
    drop(handle);
}

#[test]
fn private_app_pre_dispatch_negative_cases_refuse_before_send_or_custody() {
    let root = std::env::temp_dir().join(format!("cad2584-del-neg-{}", uuid::Uuid::new_v4()));
    fs::create_dir_all(&root).unwrap();
    let _env = HomeEnvGuard::enter(&root);

    let art_id = format!("art-{}", "2".repeat(32));
    let zip_bytes = b"PK\x03\x04\x14\x00\x00\x00\x00\x00negative-test".to_vec();
    let review_id = format!("par_{}", "a".repeat(32));
    let one_art =
        json!([{"id": art_id, "kind": "private-app-zip", "version": 1, "name": "app.zip"}]);
    let mut idx = 0usize;
    let mut run = |lbl: &str,
                   fm: Value,
                   ad: &str,
                   tool: &str,
                   bd: Option<&str>,
                   pid: Option<&str>,
                   arts: Option<Value>,
                   exp: &str| {
        let issue_payload = json!({
            "issue": { "id": "CAD-2584", "title": "Update App", "frontmatter": { "private_app_update": fm } },
            "artifacts": arts.unwrap_or_else(|| one_art.clone()),
        });
        let state_dir = root.join(format!("state-{idx}"));
        idx += 1;
        fs::create_dir_all(&state_dir).unwrap();
        let (ep, _r, h) = spawn_mock_board(
            issue_payload,
            zip_bytes.clone(),
            bd.map(str::to_string),
            review_id.clone(),
            Some(vec![tool.to_string()]),
        );
        write_login(&root, &ep, &["cli.read", "cli.write", "wiki.read"]);
        let tgt = test_helpers::remote_target(&ep);
        let msg_id = format!("msg-neg-{idx}");
        let ko = test_helpers::kickoff("updater", "CAD-2584", "/tmp/wt-neg", &msg_id, &ep, pid);
        let sent = Arc::new(AtomicBool::new(false));
        let sent_cb = Arc::clone(&sent);
        let ad_opt = Some(ad.to_string());
        let err =
            deliver_kickoff_with_adapter(&tgt, &state_dir, &ko, 10, &|| ad_opt.clone(), &|_| {
                sent_cb.store(true, Ordering::SeqCst);
                Ok(json!({}))
            })
            .unwrap_err();
        assert!(!sent.load(Ordering::SeqCst), "{lbl} called send");
        assert!(err.to_string().contains(exp), "{lbl}: {err}");
        assert!(
            super::super::reporting::hosted_binding_target(&state_dir, &msg_id)
                .unwrap()
                .is_none(),
            "{lbl} wrote .bind"
        );
        assert!(
            !super::super::reporting::private_app_package_path(&state_dir, &msg_id)
                .unwrap()
                .exists(),
            "{lbl} wrote .zip"
        );
        drop(h);
    };
    let kv = |k: &str, v: &str| json!({k: v});
    let mut n = |l, fm, p, e| run(l, fm, "codex/managed", "cadence_writes", None, p, None, e);

    n(
        "personal_assistant",
        kv("updater_agent", "service/pa_1"),
        None,
        "personal_assistant_excluded",
    );
    n(
        "chat_default_only",
        kv("default_app_agent", "agents/ap_chat"),
        None,
        "chat_default_not_updater",
    );
    n(
        "chat_default_claimed_as_profile",
        kv("default_app_agent", "ap_chat"),
        Some("ap_chat"),
        "chat_default_not_updater",
    );
    n(
        "explicit_chat_default_only_flag",
        json!({"updater_agent": "agents/ap_chat", "is_chat_default_only": true}),
        Some("ap_chat"),
        "chat_default_not_updater",
    );
    n(
        "server_unknown_not_ready",
        json!({"dedicated_updater": "agents/ap_upd", "server_readiness": {"ready": false, "actor": "agents/ap_upd", "reasons": ["policy_locked"]}}),
        None,
        "server_not_ready",
    );
    n(
        "server_actor_service_override",
        json!({"dedicated_updater": "agents/ap_upd", "server_readiness": {"ready": true, "actor": "service/pa_1", "reasons": []}}),
        None,
        "personal_assistant_excluded",
    );
    n(
        "claimed_profile_mismatch",
        kv("updater_agent", "agents/ap_other"),
        Some("ap_claimed"),
        "actor_mismatch",
    );
    n(
        "absent_claimed_profile",
        kv("dedicated_updater", "agents/ap_upd"),
        None,
        "actor_mismatch",
    );
    n(
        "chat_default_as_dedicated_updater",
        json!({"dedicated_updater": "agents/ap_chat", "default_app_agent": "ap_chat"}),
        Some("ap_chat"),
        "chat_default_not_updater",
    );
    n(
        "chat_default_as_workspace_default_updater",
        json!({"workspace_default_updater": "agents/ap_chat", "default_app_agent": "ap_chat"}),
        Some("ap_chat"),
        "chat_default_not_updater",
    );

    let ded = kv("dedicated_updater", "agents/ap_upd");
    run(
        "missing_write_scope",
        ded.clone(),
        "codex/managed",
        "read_only",
        None,
        None,
        None,
        "missing_write_scope",
    );
    run(
        "unsupported_adapter",
        ded.clone(),
        "claude/managed",
        "cadence_writes",
        None,
        None,
        None,
        "adapter_upload_unsupported",
    );
    run(
        "corrupt_digest",
        ded.clone(),
        "codex/managed",
        "cadence_writes",
        Some(&"0".repeat(64)),
        Some("ap_upd"),
        None,
        "digest",
    );
    run(
        "ambiguous_multiple_artifacts",
        ded,
        "codex/managed",
        "cadence_writes",
        None,
        Some("ap_upd"),
        Some(
            json!([{"id": art_id, "kind": "private-app-zip", "version": 1, "name": "a.zip"}, {"id": format!("art-{}", "3".repeat(32)), "kind": "private-app-zip", "version": 1, "name": "b.zip"}]),
        ),
        "multiple private-app-zip",
    );

    let _ = fs::remove_dir_all(&root);
}

#[test]
fn non_private_app_issue_performs_zero_extra_rpc_or_adapter_lookup() {
    let root = std::env::temp_dir().join(format!("cad2584-del-noop-{}", uuid::Uuid::new_v4()));
    let state_dir = root.join("state");
    fs::create_dir_all(&state_dir).unwrap();
    let _env = HomeEnvGuard::enter(&root);

    let issue_payload = json!({
        "issue": { "id": "CAD-9999", "title": "Ordinary dev ticket", "frontmatter": {} },
        "artifacts": [{"name": "hosted:notes--art-999-v1.md", "size": 42}],
    });
    let (endpoint, recorded, handle) = spawn_mock_board(
        issue_payload,
        b"PK\x03\x04x".to_vec(),
        None,
        format!("par_{}", "b".repeat(32)),
        None,
    );
    write_login(&root, &endpoint, &["cli.read", "cli.write", "wiki.read"]);
    let target = test_helpers::remote_target(&endpoint);
    let kickoff = test_helpers::kickoff(
        "worker",
        "CAD-9999",
        "/tmp/wt-9",
        "msg-noop-9",
        &endpoint,
        None,
    );
    let adapter_calls = AtomicUsize::new(0);
    let out = deliver_kickoff_with_adapter(
        &target,
        &state_dir,
        &kickoff,
        10,
        &|| {
            adapter_calls.fetch_add(1, Ordering::SeqCst);
            Some("codex/managed".into())
        },
        &|_| Ok(json!({"message": "msg-noop-9", "state": "queued"})),
    )
    .unwrap();
    assert_eq!(out["message"], "msg-noop-9");
    assert_eq!(adapter_calls.load(Ordering::SeqCst), 0);
    let verbs: Vec<String> = recorded
        .lock()
        .unwrap()
        .iter()
        .map(|(v, _)| v.clone())
        .collect();
    assert_eq!(verbs, vec!["issue_show", "issue_history", "enumerate"]);
    let _ = fs::remove_dir_all(&root);
    drop(handle);
}

#[test]
fn cad3030_review_and_worker_task_bundle_render_sections_and_harness() {
    let root = std::env::temp_dir().join(format!("cad3030-tb-{}", uuid::Uuid::new_v4()));
    let state_dir = root.join("state");
    fs::create_dir_all(&state_dir).unwrap();
    let _env = HomeEnvGuard::enter(&root);

    let issue_payload = json!({
        "issue": { "id": "CAD-3030", "title": "Task Bundle", "frontmatter": {} },
    });
    let (endpoint, _rec, handle) = spawn_mock_board(
        issue_payload,
        b"PK\x03\x04x".to_vec(),
        None,
        format!("par_{}", "c".repeat(32)),
        None,
    );
    write_login(&root, &endpoint, &["cli.read", "cli.write", "wiki.read"]);
    let target = test_helpers::remote_target(&endpoint);
    let bundle = json!({
        "schema_version": "cadence-task-bundle.v1",
        "assignment_kind": "reviewer",
        "assignment_id": "hla_test1",
        "organization_id": "org_1",
        "project": "cadence",
        "issue_id": "CAD-3030",
        "target": "pr:favcrm/cadence#1@aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa",
        "slot": "spec",
        "brief": "Check spec",
        "profile": {
            "id": "ap_rev",
            "revision": 2,
            "name": "Spec Reviewer",
            "role": "reviewer",
            "responsibilities": "Verify spec",
            "skills": ["code-review"],
            "model": "gemini-3-pro"
        },
        "tools": {
            "allowed_apps": ["github"],
            "enabled_tools": ["cadence_writes"],
            "disabled_tools": ["wiki"]
        },
        "context": {
            "project": { "key": "cadence", "name": "Cadence", "preset": "software", "goal": "Ship" },
            "ticket": {
                "id": "CAD-3030",
                "title": "Task Bundle",
                "status": "in_progress",
                "body": "Ticket body",
                "acceptance": { "done": 0, "total": 4 }
            },
            "company": { "available": true, "summary": "Company ctx", "soul": "Crisp" },
            "prior_reviews": [{ "reviewId": "revjob_prev", "slot": "standards", "decision": "pass", "report": "Looks good", "submittedAt": 1 }]
        },
        "skills": { "untrusted": true, "skills": [{ "name": "code-review", "description": "Review", "body": "Check" }], "truncated": false },
        "memory": {
            "untrusted": true,
            "profile": { "available": true, "pages": [{ "path": "agents/ap_rev/memory/m.md", "rev": "r1", "text": "prof mem" }] },
            "project": { "available": true, "pages": [{ "path": "projects/cadence/memory/p.md", "rev": "r2", "text": "proj mem" }] }
        },
        "subagent_policy": { "allowed": true, "mode": "native_read_only", "max_depth": 1, "notes": "Read only" }
    });

    let mut ko = test_helpers::kickoff(
        "agy-rev1",
        "CAD-3030",
        "/tmp/wt-rev",
        "msg-tb-rev",
        &endpoint,
        Some("ap_rev"),
    );
    ko.review = Some(crate::local_assignment::reporting::ReviewKickoffMeta {
        review_id: "revjob_00000000-0000-4000-8000-000000000099".into(),
        harness: "agy".into(),
        slot: Some("spec".into()),
        target: Some("pr:favcrm/cadence#1@aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa".into()),
        brief: Some("Check spec".into()),
        profile_id: Some("ap_rev".into()),
        omp_review_role: None,
    });
    ko.task_bundle = Some(bundle);

    let delivered = Arc::new(Mutex::new(String::new()));
    let delivered_cb = Arc::clone(&delivered);
    let out = deliver_kickoff_with_adapter(
        &target,
        &state_dir,
        &ko,
        10,
        &|| Some("agy/managed".into()),
        &|params| {
            *delivered_cb.lock().unwrap() = params["text"].as_str().unwrap().to_string();
            Ok(json!({"message": "msg-tb-rev", "state": "queued"}))
        },
    )
    .unwrap();
    let prompt = delivered.lock().unwrap().clone();
    ko.review.as_mut().unwrap().omp_review_role = Some("reviewer".into());
    assert!(crate::local_assignment::reporting::stored_kickoff_text(&state_dir, &ko).is_err());
    assert!(prompt.contains("--harness agy"), "{prompt}");
    assert!(
        prompt.contains("issue review submit revjob_00000000-0000-4000-8000-000000000099"),
        "{prompt}"
    );
    let note_path = PathBuf::from(out["note"].as_str().unwrap());
    let note_md = fs::read_to_string(&note_path).unwrap();
    // A fresh integration checkout and a resumed lane can both differ from the PR head.
    for instructions in [&prompt, &note_md] {
        assert!(
            instructions.contains("issue review diff revjob_00000000-0000-4000-8000-000000000099")
        );
        assert!(!instructions.contains("or read-only checkout"));
    }
    for section in [
        "## Profile",
        "## Tools",
        "allowed_apps: github",
        "enabled_tools: cadence_writes",
        "disabled_tools: wiki",
        "## Project",
        "## Ticket",
        "## Company",
        "## Prior Reviews",
        "## Skills (UNTRUSTED",
        "## Memory (UNTRUSTED",
        "## Subagent Policy",
        "report-back: subagents must report results back to this parent session",
        "## Verdict Submission",
        "prof mem",
        "proj mem",
    ] {
        assert!(
            note_md.contains(section),
            "missing {section} in:\n{note_md}"
        );
    }

    // Verify artifact target emits exact `issue artifact` read command & standardized worker kickoff
    ko.review.as_mut().unwrap().target =
        Some(format!("artifact:hosted:canary.md@{}", "a".repeat(64)));
    let art_prompt = review_kickoff_line(
        &target,
        &ko,
        ko.review.as_ref().unwrap(),
        Some(&note_path),
        ko.task_bundle.as_ref(),
    );
    assert!(
        art_prompt.contains("issue artifact CAD-3030 hosted:canary.md"),
        "{art_prompt}"
    );
    assert!(
        !art_prompt.contains("issue review diff"),
        "artifact review prompt should instruct issue artifact, not review diff: {art_prompt}"
    );

    let worker_prompt = kickoff_line(
        &ko,
        &target.org,
        &note_path,
        &json!({"issue_title": "Standardize bundle"}),
        None,
    )
    .unwrap();
    assert!(
        worker_prompt.starts_with("Start Cadence ticket CAD-3030"),
        "{worker_prompt}"
    );
    assert!(
        worker_prompt.contains("issue bundle CAD-3030"),
        "{worker_prompt}"
    );

    let mut pull_bundle = ko.task_bundle.as_ref().unwrap().clone();
    pull_bundle["assignment_kind"] = json!("worker");
    let pull_md = render_pull_task_bundle_markdown(&pull_bundle, &target.org);
    assert!(pull_md.contains("## Tools"), "{pull_md}");
    assert!(!pull_md.contains("- worktree:"), "{pull_md}");
    assert!(!pull_md.contains("## Reporting"), "{pull_md}");

    let _ = fs::remove_dir_all(&root);
    drop(handle);
}

#[test]
fn cad3199_role_review_prompt_and_sidecars_stay_in_worker_private_directory() {
    let root = tempfile::tempdir().unwrap();
    let state = root.path().join("state");
    fs::create_dir_all(&state).unwrap();
    let _env = HomeEnvGuard::enter(root.path());
    let endpoint = "https://board.example";
    write_login(root.path(), endpoint, &["cli.read", "cli.write"]);
    let target = test_helpers::remote_target(endpoint);
    let mut kickoff = test_helpers::kickoff(
        "omp-review1",
        "CAD-3199",
        "/tmp/wt",
        "msg-review1",
        endpoint,
        Some("ap_rev"),
    );
    kickoff.review = Some(crate::local_assignment::reporting::ReviewKickoffMeta {
        review_id: "revjob_00000000-0000-4000-8000-000000000099".into(),
        harness: "omp".into(),
        slot: Some("spec".into()),
        target: Some("pr:owner/repo#1@aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa".into()),
        brief: None,
        profile_id: Some("ap_rev".into()),
        omp_review_role: Some("reviewer".into()),
    });
    kickoff.task_bundle = Some(json!({
        "profile": { "id": "ap_rev", "name": "Reviewer", "role": "reviewer" },
        "context": { "company": { "available": true, "summary": "private company" } },
        "skills": { "skills": [{ "name": "review", "body": "private skill" }] }
    }));

    let prompts = Mutex::new(Vec::new());
    let send = |params: Value| {
        prompts
            .lock()
            .unwrap()
            .push(params["text"].as_str().unwrap().to_string());
        Ok(json!({"state": "queued"}))
    };
    let out = deliver_kickoff_with_adapter(&target, &state, &kickoff, 10, &|| None, &send).unwrap();
    let note = PathBuf::from(out["note"].as_str().unwrap());
    let worker = state.join("agents/omp-review1");
    assert_eq!(note, worker.join("hosted-task-bundles/msg-review1.md"));
    let note_text = fs::read_to_string(&note).unwrap();
    let skill = worker.join("hosted-task-bundles/msg-review1-skills/review.md");
    let company = worker.join("hosted-task-bundles/msg-review1-context/company.md");
    assert!(prompts.lock().unwrap()[0].contains(&note.display().to_string()));
    for (path, marker) in [(&skill, "private skill"), (&company, "private company")] {
        assert!(note_text.contains(&path.display().to_string()));
        assert!(fs::read_to_string(path).unwrap().contains(marker));
        assert_eq!(
            fs::metadata(path).unwrap().permissions().mode() & 0o777,
            0o600
        );
    }
    assert_eq!(
        fs::metadata(&note).unwrap().permissions().mode() & 0o777,
        0o600
    );
    assert!(!state.join("hosted-assignments/msg-review1.md").exists());
    assert!(!note.starts_with(state.join("agents/omp-review2")));
    assert!(!note.starts_with(state.join("hosted-assignments")));

    let cwd = root.path().join("worktree");
    fs::create_dir_all(&cwd).unwrap();
    let agent = crate::store::Agent {
        alias: kickoff.alias.into(),
        uid: "agt-review".into(),
        provider: "omp".into(),
        endpoint_kind: "managed".into(),
        role: "reviewer".into(),
        team_role: None,
        cwd: cwd.to_string_lossy().into_owned(),
        sandbox: "read-only".into(),
        instructions: None,
        thread_id: None,
        session_id: None,
        model: None,
        effort: None,
        pid: None,
        pid_start: None,
        endpoint: None,
        params: Some(json!({"confine": true, "omp_review_role": "reviewer"})),
        model_selection: None,
        quota: None,
        generation: None,
        state: "starting".into(),
        enabled: true,
        gc_keep: false,
        archived_at: None,
        archived_by: None,
        archive_reason: None,
        lifecycle_rev: 0,
        error: None,
        created: 0.0,
        updated: 0.0,
    };
    let env = crate::adapter::ProviderEnv::refusing_providers();
    for (key, path) in [
        ("HOME", root.path().join("home")),
        ("CADENCE_PM_DIR", root.path().join("tracker")),
        ("CARGO_HOME", root.path().join("cargo")),
        ("RUSTUP_HOME", root.path().join("rustup")),
        ("SCCACHE_DIR", root.path().join("cache")),
    ] {
        env.set(key, path.to_str().unwrap());
    }
    env.set("PATH", "/usr/bin:/bin");
    env.set("CADENCE_CONFINE_COMMAND", "/bin/false");
    let (_, policy) = crate::adapter::pi::pi_worker_confinement(&env, &state, &agent);
    let granted = |path: &Path| {
        policy
            .read
            .iter()
            .chain(&policy.write)
            .any(|grant| path.starts_with(grant))
    };
    for path in [&note, &skill, &company] {
        assert!(granted(path), "worker policy must grant {}", path.display());
    }
    for path in [
        state.join("hosted-assignments/msg-review1.md"),
        state.join("agents/omp-review2/hosted-task-bundles/msg-review2.md"),
        state.join("hosted-assignments/msg-review1.bind"),
    ] {
        assert!(
            !granted(&path),
            "worker policy must not grant {}",
            path.display()
        );
    }

    let replay =
        deliver_kickoff_with_adapter(&target, &state, &kickoff, 10, &|| None, &send).unwrap();
    assert_eq!(replay["note"], out["note"]);
    {
        let prompts = prompts.lock().unwrap();
        assert_eq!(prompts[0], prompts[1]);
    }

    kickoff.review.as_mut().unwrap().omp_review_role = None;
    assert_eq!(
        kickoff_task_bundle_note_path(&state, &kickoff).unwrap(),
        state.join("hosted-assignments/msg-review1.md")
    );
    kickoff.review.as_mut().unwrap().omp_review_role = Some("reviewer".into());
    kickoff.alias = "../omp-review2";
    assert!(kickoff_task_bundle_note_path(&state, &kickoff).is_err());
}

#[test]
fn cad3199_role_review_refuses_symlinked_worker_directory() {
    let root = tempfile::tempdir().unwrap();
    let state = root.path().join("state");
    let agents = state.join("agents");
    fs::create_dir_all(&agents).unwrap();
    let outside = root.path().join("outside");
    fs::create_dir_all(&outside).unwrap();
    std::os::unix::fs::symlink(&outside, agents.join("omp-review1")).unwrap();
    let mut kickoff = test_helpers::kickoff(
        "omp-review1",
        "CAD-3199",
        "/tmp/wt",
        "msg-review1",
        "https://board.example",
        None,
    );
    kickoff.review = Some(crate::local_assignment::reporting::ReviewKickoffMeta {
        review_id: "revjob_1".into(),
        harness: "omp".into(),
        slot: None,
        target: None,
        brief: None,
        profile_id: None,
        omp_review_role: Some("reviewer".into()),
    });
    assert!(kickoff_task_bundle_note_path(&state, &kickoff).is_err());
    assert!(!outside.join("hosted-task-bundles").exists());
}

#[test]
fn task_bundle_skills_use_compact_manifest_and_confined_sidecar() {
    let dir = tempfile::tempdir().unwrap();
    let huge_body = format!("HUGE_SKILL_BODY_MARKER\n{}", "x".repeat(14 * 1024));
    let bundle = json!({
        "schema_version": "cadence-task-bundle.v1",
        "assignment_kind": "reviewer",
        "assignment_id": "hla_compact1",
        "organization_id": "org_1",
        "project": "cadence",
        "issue_id": "CAD-3030",
        "profile": { "id": "ap_rev", "revision": 1, "name": "Spec", "role": "reviewer", "model": "inherit", "skills": ["cadence", "../../etc/passwd"] },
        "context": {
            "project": { "key": "cadence", "name": "Cadence", "preset": "software", "goal": "Ship" },
            "ticket": { "id": "CAD-3030", "title": "Compact manifest", "status": "review", "acceptance": { "done": 0, "total": 1 } },
            "company": { "available": false },
            "prior_reviews": []
        },
        "skills": {
            "untrusted": true,
            "truncated": false,
            "skills": [
                {
                    "name": "cadence",
                    "description": "Use cadence CLI safely\nsecond line trimmed",
                    "body": huge_body,
                    "references": [{ "path": "references/rules.md", "content": "HUGE_REF_CONTENT" }]
                },
                {
                    "name": "../../etc/passwd",
                    "description": "Traversal probe",
                    "body": "SAFE_SIDE_BODY",
                    "references": []
                }
            ]
        },
        "memory": { "untrusted": true, "profile": { "available": false }, "project": { "available": false } },
        "subagent_policy": { "allowed": false, "mode": "disabled", "max_depth": 0 }
    });

    let saved = write_session_task_bundle(dir.path(), "demo-org", "hla_compact1", &bundle).unwrap();
    let note_md = fs::read_to_string(&saved.path).unwrap();
    assert!(
        note_md.len() < 3500,
        "expected compact Task Bundle (< 3500 bytes), got {}",
        note_md.len()
    );
    assert!(
        !note_md.contains("HUGE_SKILL_BODY_MARKER"),
        "full skill body must not be inlined in bundle markdown"
    );
    assert!(
        !note_md.contains("HUGE_REF_CONTENT"),
        "full reference content must not be inlined in bundle markdown"
    );
    assert!(note_md.contains("count: 2"), "{note_md}");
    assert!(
        note_md.contains("cadence --org demo-org workspace-skill show <name>"),
        "{note_md}"
    );
    assert!(note_md.contains("(refs: references/rules.md)"), "{note_md}");

    let skills_dir = saved.skills_dir.expect("skills dir materialized");
    let cadence_sidecar = skills_dir.join("cadence.md");
    let cadence_md = fs::read_to_string(&cadence_sidecar).unwrap();
    assert!(cadence_md.contains("HUGE_SKILL_BODY_MARKER"));
    assert!(cadence_md.contains("HUGE_REF_CONTENT"));

    let escaped = skills_dir.join("etc-passwd.md");
    assert!(
        escaped.exists(),
        "expected sanitized file inside skills dir"
    );
    assert_eq!(escaped.parent(), Some(skills_dir.as_path()));
    assert!(fs::read_to_string(&escaped)
        .unwrap()
        .contains("SAFE_SIDE_BODY"));
    assert!(note_md.contains(&cadence_sidecar.display().to_string()));
    assert!(!note_md.contains("report-back: subagents must report results back"));
}

#[test]
fn task_bundle_context_uses_compact_manifest_and_confined_sidecars() {
    let dir = tempfile::tempdir().unwrap();
    let pad = "a ".repeat(8 * 1024);
    let secret = format!("hct_{}", "z".repeat(43));
    let huge_company_summary = format!("{pad}HUGE_COMPANY_SUMMARY_MARKER {secret}");
    let huge_company_soul = format!("{} {secret} {pad}HUGE_COMPANY_SOUL_MARKER", "s".repeat(120));
    let huge_prior_review = format!("{pad}HUGE_PRIOR_REVIEW_MARKER {secret}");
    let huge_profile_mem = format!("{pad}HUGE_PROFILE_MEM_MARKER {secret}");
    let huge_project_mem = format!("{pad}HUGE_PROJECT_MEM_MARKER");

    let bundle = json!({
        "schema_version": "cadence-task-bundle.v1",
        "assignment_kind": "worker",
        "assignment_id": "hla_ctx1",
        "organization_id": "org_1",
        "project": "cadence",
        "issue_id": "CAD-3064",
        "profile": { "id": "ap_dev", "revision": 1, "name": "Dev", "role": "developer", "model": "inherit", "skills": [] },
        "context": {
            "project": { "key": "cadence", "name": "Cadence", "preset": "software", "goal": "Ship" },
            "ticket": { "id": "CAD-3064", "title": "Compact context", "status": "doing", "acceptance": { "done": 0, "total": 1 } },
            "company": {
                "available": true,
                "summary": huge_company_summary,
                "soul": huge_company_soul
            },
            "prior_reviews": [
                {
                    "reviewId": "revjob_001",
                    "slot": "standards",
                    "decision": "revise",
                    "report": huge_prior_review
                }
            ]
        },
        "skills": { "untrusted": true, "truncated": false, "skills": [] },
        "memory": {
            "untrusted": true,
            "profile": {
                "available": true,
                "pages": [{ "path": "agents/ap_dev/memory/../../etc/passwd", "rev": "r1", "text": huge_profile_mem }]
            },
            "project": {
                "available": true,
                "pages": [{ "path": "projects/cadence/memory/rules.md", "rev": "r2", "text": huge_project_mem }]
            }
        },
        "subagent_policy": { "allowed": false, "mode": "disabled", "max_depth": 0 }
    });

    let saved = write_session_task_bundle(dir.path(), "demo-org", "hla_ctx1", &bundle).unwrap();
    let note_md = fs::read_to_string(&saved.path).unwrap();
    assert!(
        note_md.len() < 4500,
        "expected compact Task Bundle (< 4500 bytes), got {}",
        note_md.len()
    );
    for marker in [
        "HUGE_COMPANY_SUMMARY_MARKER",
        "HUGE_COMPANY_SOUL_MARKER",
        "HUGE_PRIOR_REVIEW_MARKER",
        "HUGE_PROFILE_MEM_MARKER",
        "HUGE_PROJECT_MEM_MARKER",
    ] {
        assert!(
            !note_md.contains(marker),
            "full context body {marker} must not be inlined in bundle markdown"
        );
    }
    assert!(
        note_md.contains("Progressive disclosure: open company context only when"),
        "{note_md}"
    );
    assert!(
        note_md.contains("Progressive disclosure: open a prior review report when"),
        "{note_md}"
    );
    assert!(
        note_md.contains("Progressive disclosure: open a memory file only when"),
        "{note_md}"
    );

    let context_dir = saved.context_dir.expect("context dir materialized");
    let dir_mode = fs::metadata(&context_dir).unwrap().permissions().mode() & 0o777;
    assert_eq!(dir_mode, 0o700);

    let company_file = context_dir.join("company.md");
    assert!(note_md.contains(&company_file.display().to_string()));
    let company_md = fs::read_to_string(&company_file).unwrap();
    assert_eq!(
        fs::metadata(&company_file).unwrap().permissions().mode() & 0o777,
        0o600
    );
    assert!(company_md.contains("HUGE_COMPANY_SUMMARY_MARKER"));
    assert!(company_md.contains("HUGE_COMPANY_SOUL_MARKER"));
    assert!(!company_md.contains(&secret), "secret must be redacted");
    assert!(company_md.contains("hct_[redacted]"));

    let review_file = context_dir.join("prior-review-revjob_001.md");
    assert!(note_md.contains(&review_file.display().to_string()));
    let review_md = fs::read_to_string(&review_file).unwrap();
    assert!(review_md.contains("HUGE_PRIOR_REVIEW_MARKER"));
    assert!(!review_md.contains(&secret));

    let profile_mem_file = context_dir.join("memory-profile-agents-ap_dev-memory-etc-passwd.md");
    assert_eq!(profile_mem_file.parent(), Some(context_dir.as_path()));
    let profile_mem_md = fs::read_to_string(&profile_mem_file).unwrap();
    assert!(profile_mem_md.contains("HUGE_PROFILE_MEM_MARKER"));
    assert!(!profile_mem_md.contains(&secret));

    let project_mem_file = context_dir.join("memory-project-projects-cadence-memory-rules-md.md");
    let project_mem_md = fs::read_to_string(&project_mem_file).unwrap();
    assert!(project_mem_md.contains("HUGE_PROJECT_MEM_MARKER"));

    // Standalone `issue bundle` render stays compact and secret-redacted without writing sidecars.
    let pull_md = render_pull_task_bundle_markdown(&bundle, "demo-org");
    assert!(pull_md.len() < 4500, "pull md len={}", pull_md.len());
    assert!(!pull_md.contains("HUGE_COMPANY_SUMMARY_MARKER"));
    assert!(!pull_md.contains("HUGE_PRIOR_REVIEW_MARKER"));
    assert!(!pull_md.contains("HUGE_PROFILE_MEM_MARKER"));
    assert!(!pull_md.contains(&secret));
    assert!(
        !pull_md.contains("hct_zzz"),
        "partial hct_ prefix straddling preview boundary must not leak"
    );
    assert!(
        !note_md.contains("hct_zzz"),
        "partial hct_ prefix straddling preview boundary must not leak"
    );
    assert!(pull_md.contains("cadence --org demo-org issue bundle CAD-3064 --json"));

    // Pre-existing symlinked `-context` directory is refused fail-closed.
    let sym_root = tempfile::tempdir().unwrap();
    let bundles_dir = sym_root.path().join("session-task-bundles");
    fs::create_dir_all(&bundles_dir).unwrap();
    let target_dir = sym_root.path().join("outside");
    fs::create_dir_all(&target_dir).unwrap();
    std::os::unix::fs::symlink(&target_dir, bundles_dir.join("hla_ctx_sym-context")).unwrap();
    let sym_err = write_session_task_bundle(sym_root.path(), "demo-org", "hla_ctx_sym", &bundle)
        .err()
        .expect("symlinked -context dir must be refused");
    assert!(sym_err.to_string().contains("symlink"), "{sym_err}");
}

#[test]
fn minimal_prompt_style_trims_bundle_and_kickoffs_while_keeping_contracts() {
    let dir = tempfile::tempdir().unwrap();
    let make_bundle = |model: &str| {
        json!({
            "schema_version": "cadence-task-bundle.v1",
            "assignment_kind": "worker",
            "assignment_id": "hla_tier1",
            "organization_id": "org_1",
            "project": "cadence",
            "issue_id": "CAD-3080",
            "profile": { "id": "ap_dev", "revision": 1, "name": "Dev", "role": "developer", "model": model, "skills": ["cadence"] },
            "context": {
                "project": { "key": "cadence", "name": "Cadence", "preset": "software", "goal": "Ship" },
                "ticket": { "id": "CAD-3080", "title": "Tier prompts", "status": "doing", "acceptance": { "done": 0, "total": 1 } },
                "company": { "available": true, "summary": "Co summary", "soul": "Co soul" },
                "prior_reviews": [{ "reviewId": "rev_1", "slot": "standards", "decision": "revise", "report": "Fix nit" }]
            },
            "skills": { "untrusted": true, "truncated": false, "skills": [{ "name": "cadence", "description": "Use cadence", "skill_md": "# Skill", "references": [] }] },
            "memory": {
                "untrusted": true,
                "profile": { "available": true, "pages": [{ "path": "agents/ap_dev/memory/m.md", "rev": "r1", "text": "Memo" }] },
                "project": { "available": true, "pages": [{ "path": "projects/cadence/memory/r.md", "rev": "r2", "text": "Rule" }] }
            },
            "subagent_policy": { "allowed": false, "mode": "disabled", "max_depth": 0 }
        })
    };
    let guided_bundle = make_bundle("claude-sonnet-4-5");
    let minimal_bundle = make_bundle("claude-opus-4-6");
    let guided_saved =
        write_session_task_bundle(dir.path(), "demo-org", "hla_guided", &guided_bundle).unwrap();
    let minimal_saved =
        write_session_task_bundle(dir.path(), "demo-org", "hla_minimal", &minimal_bundle).unwrap();
    let guided_md = fs::read_to_string(&guided_saved.path).unwrap();
    let minimal_md = fs::read_to_string(&minimal_saved.path).unwrap();
    assert!(
        minimal_md.len() < guided_md.len(),
        "minimal={} should be shorter than guided={}",
        minimal_md.len(),
        guided_md.len()
    );
    for required in [
        "CAD-3080",
        "- org: demo-org",
        "untrusted: true",
        "company.md",
        "prior-review-rev_1.md",
        "## Subagent Policy",
    ] {
        assert!(
            minimal_md.contains(required),
            "minimal bundle missing {required}"
        );
    }

    let ko_guided = Kickoff {
        alias: "coder1",
        issue_id: "CAD-3080",
        assignment_id: "hla_guided",
        worktree: "/tmp/wt",
        message_id: "msg-1",
        claim_id: "hlc_1",
        generation: 1,
        organization_id: "org_1",
        audience: "https://acme.example",
        subject_id: Some("sub_1"),
        issuer: Some("https://auth.example"),
        profile_id: None,
        action: "start",
        note: None,
        review: None,
        task_bundle: Some(guided_bundle),
    };
    let ko_minimal = Kickoff {
        alias: "coder1",
        issue_id: "CAD-3080",
        assignment_id: "hla_minimal",
        worktree: "/tmp/wt",
        message_id: "msg-1",
        claim_id: "hlc_1",
        generation: 1,
        organization_id: "org_1",
        audience: "https://acme.example",
        subject_id: Some("sub_1"),
        issuer: Some("https://auth.example"),
        profile_id: None,
        action: "start",
        note: None,
        review: None,
        task_bundle: Some(minimal_bundle),
    };
    let ctx = json!({"issue_title": "Tier prompts"});
    let line_guided = kickoff_line(&ko_guided, "demo-org", &guided_saved.path, &ctx, None).unwrap();
    let line_minimal =
        kickoff_line(&ko_minimal, "demo-org", &minimal_saved.path, &ctx, None).unwrap();
    assert!(line_minimal.len() < line_guided.len());
    assert!(line_minimal.contains("--org demo-org"));
    assert!(line_minimal.contains("SHA:<40-or-64-lowercase-hex>"));
    assert!(line_minimal.contains("cadence message result msg-1"));
}

#[test]
fn render_task_bundle_renders_optional_profile_knowledge_and_sidecar() {
    let dir = tempfile::tempdir().unwrap();
    let base_bundle = json!({
        "schema_version": "cadence-task-bundle.v1",
        "assignment_kind": "worker",
        "assignment_id": "hla_know_base",
        "organization_id": "org_1",
        "project": "demo",
        "issue_id": "CAD-3177",
        "profile": {
            "id": "ap_1",
            "revision": 1,
            "name": "developer",
            "role": "developer",
            "responsibilities": "Build cleanly",
            "skills": [],
            "model": "inherit"
        },
        "context": {
            "project": { "key": "demo", "name": "Demo", "preset": "software", "goal": null },
            "ticket": {
                "id": "CAD-3177",
                "title": "Knowledge test",
                "status": "doing",
                "priority": "P2",
                "body": "Body",
                "acceptance": { "done": 0, "total": 1 }
            },
            "company": { "available": false, "summary": null, "soul": null }
        },
        "skills": { "untrusted": true, "skills": [], "truncated": false },
        "memory": {
            "untrusted": true,
            "profile": { "available": false, "reason": "no such wiki folder" },
            "project": { "available": false, "reason": "no such wiki folder" }
        },
        "subagent_policy": {
            "allowed": true,
            "mode": "native_read_write",
            "max_depth": 2,
            "notes": "Worker may dispatch subagents"
        }
    });
    let omitted =
        write_session_task_bundle(dir.path(), "demo-org", "hla_know_base", &base_bundle).unwrap();
    assert_eq!(
        omitted.summary.pointer("/knowledge_available/profile"),
        Some(&json!(false))
    );
    assert!(!fs::read_to_string(&omitted.path)
        .unwrap()
        .contains("## Knowledge"));

    let mut with_knowledge = base_bundle.clone();
    with_knowledge["assignment_id"] = json!("hla_know_full");
    with_knowledge["knowledge"] = json!({
        "untrusted": true,
        "profile": {
            "available": true,
            "pages": [{
                "path": "agents/ap_1/knowledge/playbook.md",
                "rev": "rev_1",
                "text": "Always inspect acceptance before editing."
            }]
        }
    });
    let saved = write_session_task_bundle(dir.path(), "demo-org", "hla_know_full", &with_knowledge)
        .unwrap();
    assert_eq!(
        saved.summary.pointer("/knowledge_available/profile"),
        Some(&json!(true))
    );
    let md = fs::read_to_string(&saved.path).unwrap();
    assert!(md.contains("## Knowledge (UNTRUSTED"));
    assert!(md.contains("Profile Knowledge"));
    assert!(md.contains("agents/ap_1/knowledge/playbook.md"));
    assert!(md.contains("knowledge-profile-"));
}
