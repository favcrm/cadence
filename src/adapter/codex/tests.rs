//! CAD-1015 adversarial seam tests for `steer_turn`. The transport
//! is a real [`StdioAdapter`] over a scripted child that answers
//! JSON-RPC by request id, so every test exercises the actual
//! `request_bounded` wire path — a scripted refusal proves no
//! steering frame was accepted, a scripted reply with the wrong or
//! a missing `turnId` proves the adapter never claims `Queued`.
use super::*;
use std::io::Write;

/// CAD-2239: every local transport hands its child the role's `gh`
/// environment after its own scrub — the managed-WS child included. The
/// child is `env`, so the assertion is on what the process really got.
#[test]
fn a_pinned_role_child_gets_the_role_gh_env_on_both_transports() {
    let dir = tempfile::TempDir::new().unwrap();
    let state = dir.path().join("state");
    let env = ProviderEnv::default();
    env.set("CADENCE_REVIEWER_GH_TOKEN", "synthetic-read-only");
    let role = super::super::reviewer_gh_env(&env, "reviewer", &state.join("agents/r")).unwrap();
    // The codex scrub plus the very names the role sets: the role
    // environment must win, so it is applied after the scrub.
    let mut scrub: Vec<&str> = scrub_names().to_vec();
    scrub.extend([
        "GH_TOKEN",
        "GITHUB_TOKEN",
        "GH_ENTERPRISE_TOKEN",
        "GITHUB_ENTERPRISE_TOKEN",
    ]);
    let dump = vec![
        "sh".to_string(),
        "-c".to_string(),
        "env >&2; echo END-OF-ENV >&2".to_string(),
        "sh".to_string(),
    ];
    let launch = |transport: Transport, log: PathBuf| {
        let _ = transport.launch(dir.path().to_str().unwrap(), &log, &role);
        // A stdio launch returns at spawn: wait for the child's end
        // marker, and fail loudly if it never comes.
        let started = Instant::now();
        loop {
            let text = std::fs::read_to_string(&log).unwrap_or_default();
            if text.contains("END-OF-ENV") {
                transport.close();
                return text;
            }
            assert!(
                started.elapsed() < Duration::from_secs(10),
                "the child never finished dumping its environment: {text}"
            );
            std::thread::sleep(Duration::from_millis(20));
        }
    };
    let stdio = launch(
        Transport::Stdio(StdioAdapter::new(
            &dump,
            EnvScrub::names(&scrub),
            Box::new(|_| {}),
            Box::new(|| {}),
        )),
        dir.path().join("stdio.log"),
    );
    let ws = launch(
        Transport::Ws(WsAdapter::new(
            &dump,
            &scrub,
            Box::new(|_| {}),
            Box::new(|| {}),
        )),
        dir.path().join("ws.log"),
    );
    for (name, log) in [("stdio", stdio), ("ws", ws)] {
        let lines: Vec<&str> = log.lines().collect();
        assert!(
            lines
                .iter()
                .any(|l| l.starts_with("GH_CONFIG_DIR=") && l.contains("gh-review")),
            "{name}: {log}"
        );
        assert!(
            lines.contains(&"GH_TOKEN=synthetic-read-only"),
            "{name}: {log}"
        );
        for empty in [
            "GITHUB_TOKEN=",
            "GH_ENTERPRISE_TOKEN=",
            "GITHUB_ENTERPRISE_TOKEN=",
        ] {
            assert!(lines.contains(&empty), "{name} missing {empty}: {log}");
        }
    }
}

#[test]
fn steering_requires_the_verified_initialize_version() {
    for version in ["0.160.0", "0.161.0"] {
        assert!(verified_steering_runtime(
            &json!({"userAgent": format!("cadence-agent/{version} (Linux; x86_64)")})
        ));
    }
    for reply in [
        json!({}),
        json!({"userAgent": "cadence-agent/0.159.0"}),
        json!({"userAgent": "cadence-agent/0.160.0-dev"}),
        json!({"userAgent": "cadence-agent/0.161.0-dev"}),
        json!({"userAgent": "cadence-agent/0.161.1"}),
        json!({"userAgent": "cadence-agent/0.162.0"}),
        json!({"serverInfo": {"version": "0.160.0"}}),
    ] {
        assert!(!verified_steering_runtime(&reply), "{reply}");
    }
}

fn hooks() -> AdapterHooks {
    AdapterHooks {
        on_event: Box::new(|_, _| {}),
        on_request: Box::new(|_| {}),
    }
}

/// A JSON-RPC peer that replies to `turn/steer` per `reply` —
/// `"ok"` echoes the request's `expectedTurnId` back as `turnId`,
/// `"wrong"` returns a different turn id, `"missing"` omits it,
/// `"error"` answers with a JSON-RPC error (the provider's refusal),
/// anything else never responds (a steer that must time out).
fn fake_server(reply: &str) -> (CodexAdapter, tempfile::TempDir) {
    let dir = tempfile::tempdir().unwrap();
    let log = dir.path().join("stderr.log");
    let script = dir.path().join("app_server.sh");
    let mut file = std::fs::File::create(&script).unwrap();
    write!(
            file,
            "#!/bin/sh\n\
             # One response per line; id is the first integer in the frame.\n\
             while IFS= read -r line; do\n\
             id=$(printf '%s' \"$line\" | sed -n 's/.*\"id\"[ ]*:[ ]*\\([0-9]*\\).*/\\1/p')\n\
             [ -z \"$id\" ] && continue\n\
             case {mode} in\n\
             ok) printf '{{\"id\":%s,\"result\":{{\"turnId\":\"%s\"}}}}\\n' \"$id\" $(printf '%s' \"$line\" | sed -n 's/.*\"expectedTurnId\"[ ]*:[ ]*\"\\([^\"]*\\)\".*/\\1/p');;\n\
             wrong) printf '{{\"id\":%s,\"result\":{{\"turnId\":\"turn-other\"}}}}\\n' \"$id\";;\n\
             missing) printf '{{\"id\":%s,\"result\":{{}}}}\\n' \"$id\";;\n\
             error) printf '{{\"id\":%s,\"error\":{{\"code\":-32000,\"message\":\"active turn mismatch\"}}}}\\n' \"$id\";;\n\
             *) :;;\n\
             esac\n\
             done\n",
            mode = reply
        )
        .unwrap();
    drop(file);
    let mut perms = std::fs::metadata(&script).unwrap().permissions();
    {
        use std::os::unix::fs::PermissionsExt;
        perms.set_mode(0o700);
    }
    std::fs::set_permissions(&script, perms).unwrap();
    let shared = shared_state(hooks());
    // This seam simulates an already-verified initialize handshake.
    shared.native_ready.store(true, Ordering::SeqCst);
    let adapter = CodexAdapter {
        transport: Transport::Stdio(StdioAdapter::new(
            &[script.to_str().unwrap().to_string()],
            EnvScrub::names(&[]),
            Box::new(|_| {}),
            Box::new(|| {}),
        )),
        shared,
        log_path: log.clone(),
        sandbox_command: vec![],
        env: ProviderEnv::default(),
        state_dir: adapter_state_dir(&log),
    };
    // Launch the peer by hand — `open` is a full provider
    // handshake; the steer seam needs only the transport.
    if let Transport::Stdio(a) = &adapter.transport {
        a.launch(
            "/tmp",
            &adapter.log_path,
            &[],
            &super::super::reviewer_gh_env(
                &ProviderEnv::default(),
                "worker",
                &dir.path().join("a"),
            )
            .unwrap(),
        )
        .unwrap();
    }
    (adapter, dir)
}

fn open_thread(adapter: &CodexAdapter, thread: &str, turn: &str) {
    *adapter.shared.thread_id.lock().unwrap() = Some(thread.to_string());
    *adapter.shared.active_turn.lock().unwrap() = Some(turn.to_string());
}

/// The guard runs before the wire: a steer at a turn that is not
/// `active_turn` is `NotRunning` and sends nothing — a stale id can
/// never leak into a successor run.
#[test]
fn steer_wrong_turn_is_not_running_before_wire() {
    let (adapter, _dir) = fake_server("ok");
    open_thread(&adapter, "thread-1", "turn-live");
    let outcome = adapter
        .steer_turn("turn-stale", "steer text", "msg-1")
        .unwrap();
    assert_eq!(outcome, SteerOutcome::NotRunning);
    // No `active_turn` at all is the same answer: nothing in flight
    // means the target cannot be running.
    *adapter.shared.active_turn.lock().unwrap() = None;
    let outcome = adapter
        .steer_turn("turn-live", "steer text", "msg-2")
        .unwrap();
    assert_eq!(outcome, SteerOutcome::NotRunning);
    adapter.transport.close();
}

/// `active_turn` names the target but the thread is not open: a
/// provider error before the wire — a steer never targets a
/// thread-less endpoint.
#[test]
fn steer_without_thread_is_provider_error() {
    let (adapter, _dir) = fake_server("ok");
    *adapter.shared.active_turn.lock().unwrap() = Some("turn-1".to_string());
    let error = adapter.steer_turn("turn-1", "text", "msg").unwrap_err();
    assert!(matches!(error, Error::Provider(_)), "{error:?}");
    adapter.transport.close();
}

/// The provider accepted exactly this turn: `Queued` is the reply's
/// `turnId` matching `expectedTurnId`, nothing else.
#[test]
fn steer_accepted_is_queued() {
    let (adapter, _dir) = fake_server("ok");
    open_thread(&adapter, "thread-1", "turn-1");
    let outcome = adapter.steer_turn("turn-1", "amendment", "msg-1").unwrap();
    assert_eq!(outcome, SteerOutcome::Queued);
    adapter.transport.close();
}

/// A reply that names another turn acknowledged the request but
/// proves nothing — the outcome is `unknown`, never `Queued`.
#[test]
fn steer_reply_for_other_turn_is_unknown() {
    let (adapter, _dir) = fake_server("wrong");
    open_thread(&adapter, "thread-1", "turn-1");
    let error = adapter
        .steer_turn("turn-1", "amendment", "msg-1")
        .unwrap_err();
    assert!(matches!(error, Error::OutcomeUnknown(_)), "{error:?}");
    adapter.transport.close();
}

/// A reply with no `turnId` leaves delivery uncertain — the input
/// may have been accepted; the caller sees `unknown`, not success.
#[test]
fn steer_reply_without_turn_id_is_unknown() {
    let (adapter, _dir) = fake_server("missing");
    open_thread(&adapter, "thread-1", "turn-1");
    let error = adapter
        .steer_turn("turn-1", "amendment", "msg-1")
        .unwrap_err();
    assert!(matches!(error, Error::OutcomeUnknown(_)), "{error:?}");
    adapter.transport.close();
}

/// The provider's exact-turn refusal (stale or non-steerable
/// `expectedTurnId`) surfaces as its own error — never `Queued`,
/// never a `turn/start` fallback.
#[test]
fn steer_provider_refusal_is_provider_error() {
    let (adapter, _dir) = fake_server("error");
    open_thread(&adapter, "thread-1", "turn-stale");
    let error = adapter
        .steer_turn("turn-stale", "amendment", "msg-1")
        .unwrap_err();
    assert!(matches!(error, Error::Provider(_)), "{error:?}");
    adapter.transport.close();
}

/// No `steer_turn` frame leaves before the active-turn guard. A
/// peer that would time out any request still gets `NotRunning`.
#[test]
fn steer_silent_peer_with_wrong_turn_is_not_running() {
    let (adapter, _dir) = fake_server("silent");
    open_thread(&adapter, "thread-1", "turn-live");
    let outcome = adapter.steer_turn("turn-stale", "text", "msg").unwrap();
    assert_eq!(outcome, SteerOutcome::NotRunning);
    adapter.transport.close();
}

#[test]
fn agent_mcp_config_enables_all_static_private_app_tools_and_excludes_owner_tools() {
    let agent = Agent {
        alias: "updater".into(),
        uid: "uid-updater".into(),
        provider: "codex".into(),
        endpoint_kind: "exec".into(),
        role: "developer".into(),
        team_role: None,
        cwd: "/tmp".into(),
        sandbox: "workspace-write".into(),
        instructions: None,
        thread_id: None,
        session_id: None,
        model: None,
        effort: None,
        pid: None,
        pid_start: None,
        endpoint: None,
        params: None,
        model_selection: None,
        quota: None,
        generation: None,
        state: "idle".into(),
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
    let dir = tempfile::tempdir().unwrap();
    let logs = dir.path().join("logs");
    std::fs::create_dir_all(&logs).unwrap();
    let log_path = logs.join("stderr.log");
    let config = agent_mcp_config(&ProviderEnv::default(), &agent, &log_path).unwrap();
    let enabled: Vec<&str> = config["enabled_tools"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(Value::as_str)
        .collect();
    for required in crate::mcp_tool_names::static_tool_names() {
        assert!(
            enabled.contains(required),
            "missing static tool {required} in {enabled:?}"
        );
        assert_eq!(
            config["tools"][*required]["approval_mode"].as_str(),
            Some("approve"),
            "expected approve mode for {required}"
        );
    }
    assert!(enabled.contains(&"private_app_prepare"));
    assert!(enabled.contains(&"private_app_status"));
    assert!(enabled.contains(&"private_app_apply"));
    assert!(enabled.contains(&"private_app_reconcile"));
    assert!(!enabled.contains(&"private_app_review_authorize"));
    assert!(!enabled.contains(&"private_app_update_policy"));
}

#[test]
fn agent_mcp_config_pins_reviewer_auth_and_gh_env() {
    let dir = tempfile::tempdir().unwrap();
    let logs = dir.path().join("logs");
    std::fs::create_dir_all(&logs).unwrap();
    let log_path = logs.join("stderr.log");
    let agent = Agent {
        alias: "codex-rev".into(),
        uid: "uid-codex-rev".into(),
        provider: "codex".into(),
        endpoint_kind: "exec".into(),
        role: "reviewer".into(),
        team_role: None,
        cwd: "/tmp".into(),
        sandbox: "read-only".into(),
        instructions: None,
        thread_id: None,
        session_id: None,
        model: None,
        effort: None,
        pid: None,
        pid_start: None,
        endpoint: None,
        params: None,
        model_selection: None,
        quota: None,
        generation: None,
        state: "idle".into(),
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
    let config = agent_mcp_config(&ProviderEnv::default(), &agent, &log_path).unwrap();
    let auth_dir = config["env"]["CADENCE_AUTH_DIR"].as_str().unwrap();
    let gh_dir = config["env"]["GH_CONFIG_DIR"].as_str().unwrap();
    assert!(auth_dir.ends_with("agents/codex-rev/empty-auth"));
    assert!(gh_dir.ends_with("agents/codex-rev/gh-review"));
    assert_eq!(config["env"]["GH_TOKEN"].as_str(), Some(""));
}
