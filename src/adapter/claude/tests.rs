use super::*;

fn agent(alias: &str, params: Value) -> Agent {
    Agent {
        alias: alias.into(),
        uid: format!("agt-{alias}"),
        provider: "claude".into(),
        endpoint_kind: "managed".into(),
        role: "worker".into(),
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
        params: Some(params),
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
    }
}

fn flag_values(cmd: &[String], flag: &str) -> Vec<String> {
    cmd.windows(2)
        .filter(|w| w[0] == flag)
        .map(|w| w[1].clone())
        .collect()
}

/// CAD-439: the master's provider launches under `cadence confine`
/// with its policy — the CI stand-in for the real-claude probes
/// (`scripts/master-read-probe.sh`). The wrapped line is exactly the
/// CAD-339 one; any other agent launches unwrapped.
#[test]
fn master_launch_is_confined() {
    let env = ProviderEnv::default();
    env.set("CADENCE_CONFINE_COMMAND", "/opt/cadence/bin/cadence");
    env.set("HOME", "/h");
    env.set("CADENCE_PM_DIR", "/pm");
    let state = Path::new("/s");
    let master = agent("master", json!({"permission_mode": "bypassPermissions"}));
    let (argv, policy) = launch_command(&env, state, &master, "s", false, None);
    let policy = policy.expect("the master is confined");
    let inner = build_command(&env, &master, "s", false, None);
    let mut want = vec![
        "/opt/cadence/bin/cadence".to_string(),
        "confine".to_string(),
    ];
    want.extend(policy.to_args());
    want.push("--".to_string());
    want.extend(inner.iter().cloned());
    assert_eq!(argv, want);
    assert_eq!(flag_values(&inner, "--permission-mode"), ["dontAsk"]);
    let reads = flag_values(&argv, "--read");
    let writes = flag_values(&argv, "--write");
    for p in ["/usr", "/etc", "/proc/self", "/h/.local/share/claude"] {
        assert!(reads.iter().any(|r| r == p), "{p}: {argv:?}");
    }
    for p in ["/s/master/cwd", "/s/master/tmp", "/s/master/claude", "/pm"] {
        assert!(writes.iter().any(|w| w == p), "{p}: {argv:?}");
    }
    for p in [
        "/",
        "/h",
        "/h/.claude",
        "/h/.claude.json",
        "/s",
        "/tmp",
        "/proc",
        "/dev",
        "/dev/pts",
    ] {
        assert!(
            !reads.iter().chain(&writes).any(|r| r == p),
            "{p}: {argv:?}"
        );
    }
    // Resume keeps the wrapper.
    let (argv, _) = launch_command(&env, state, &master, "s", true, None);
    assert_eq!(argv[..2], ["/opt/cadence/bin/cadence", "confine"]);
    assert!(argv.iter().any(|a| a == "--resume"));
    // A stored `unconfined` param does not unconfine the master where
    // the host can confine it (review round 2)…
    let loose = agent("master", json!({"unconfined": true}));
    if crate::confine::available().is_ok() {
        let (argv, policy) = launch_command(&env, state, &loose, "s", false, None);
        assert!(policy.is_some(), "{argv:?}");
        assert_eq!(argv[..2], ["/opt/cadence/bin/cadence", "confine"]);
    }
    // …only where it cannot (the operator's `--unconfined`): the
    // CAD-339 line, unwrapped.
    env.set(crate::master::TEST_NO_LANDLOCK, "1");
    let (argv, policy) = launch_command(&env, state, &loose, "s", false, None);
    assert!(policy.is_none());
    assert_eq!(argv, build_command(&env, &loose, "s", false, None));
    assert_eq!(flag_values(&argv, "--permission-mode"), ["dontAsk"]);
    // Without the param, a host without Landlock never launches it.
    let (argv, policy) = launch_command(&env, state, &master, "s", false, None);
    assert!(policy.is_some() && argv[1] == "confine");
    env.remove(crate::master::TEST_NO_LANDLOCK);
    // Any other agent: no wrapper, no policy.
    let dev = agent("dev-1", json!({}));
    let (argv, policy) = launch_command(&env, state, &dev, "s", false, None);
    assert!(policy.is_none());
    assert_eq!(argv, build_command(&env, &dev, "s", false, None));
    assert!(!argv.iter().any(|a| a == "confine"));
}

/// CAD-339: the master's launch line ignores stored permission
/// params — `cadence` commands only, edits, gh and push disallowed —
/// while any other agent keeps its params.
#[test]
fn master_tool_posture_is_fixed_by_alias() {
    let env = ProviderEnv::default();
    let loose = json!({"permission_mode": "bypassPermissions",
                           "allowed_tools": ["Bash(gh *)", "Edit"]});
    let cmd = build_command(&env, &agent("master", loose.clone()), "s", false, None);
    assert_eq!(flag_values(&cmd, "--permission-mode"), ["dontAsk"]);
    assert_eq!(flag_values(&cmd, "--tools"), ["Bash"]);
    assert!(cmd.iter().any(|a| a == "--restricted"), "{cmd:?}");
    assert!(cmd.iter().any(|a| a == "--strict-mcp-config"), "{cmd:?}");
    let allowed = flag_values(&cmd, "--allowedTools");
    assert_eq!(allowed, crate::master::CLAUDE_ALLOWED_TOOLS);
    // Review round 1, C1: never a bare `cadence *` — build-slot run
    // execs arbitrary argv — and nothing that execs or writes agents.
    for a in &allowed {
        assert!(a.starts_with("Bash(cadence "), "{a}");
        for bad in [
            "Bash(cadence *)",
            "build-slot",
            "agent set",
            "cadence send",
            "cadence dispatch",
        ] {
            assert!(!a.contains(bad), "{a}");
        }
    }
    let denied = flag_values(&cmd, "--disallowedTools");
    for tool in ["Edit", "Write", "Bash(gh *)", "Bash(git push *)"] {
        assert!(denied.iter().any(|d| d == tool), "{tool}: {cmd:?}");
    }
    let cmd = build_command(&env, &agent("dev-1", loose), "s", false, None);
    assert_eq!(
        flag_values(&cmd, "--permission-mode"),
        ["bypassPermissions"]
    );
    assert_eq!(flag_values(&cmd, "--allowedTools").len(), 3);
    assert!(flag_values(&cmd, "--disallowedTools").is_empty());
}

#[test]
fn master_scrub_drops_forge_and_platform_credentials() {
    let scrub = claude_env_scrub().and_names(crate::master::DENIED_ENV);
    for name in [
        "GH_TOKEN",
        "GITHUB_TOKEN",
        "SSH_AUTH_SOCK",
        "CLOUDFLARE_API_TOKEN",
    ] {
        assert!(scrub.removes_name(name), "{name}");
        assert!(!claude_env_scrub().removes_name(name), "{name}");
    }
    assert!(!scrub.removes_name("ANTHROPIC_API_KEY"));
    assert!(!scrub.removes_name("PATH"));
}

/// CAD-323: an aborted result is `interrupted`; an error result is
/// the interrupt's only when Cadence asked for one; a clean success
/// completes even then (the turn beat the interrupt).
#[test]
fn result_status_maps_interrupts() {
    let aborted = json!({"subtype": "error_during_execution", "is_error": true,
                             "terminal_reason": "aborted_tools"});
    assert_eq!(result_status(&aborted, false), "interrupted");
    let streaming = json!({"subtype": "success", "is_error": false,
                               "terminal_reason": "aborted_streaming"});
    assert_eq!(result_status(&streaming, false), "interrupted");
    assert_eq!(
        result_status(&json!({"subtype": "interrupted"}), false),
        "interrupted"
    );
    let error = json!({"subtype": "error_during_execution", "is_error": true});
    assert_eq!(result_status(&error, false), "failed");
    assert_eq!(result_status(&error, true), "interrupted");
    let success = json!({"subtype": "success", "is_error": false});
    assert_eq!(result_status(&success, true), "completed");
    assert_eq!(result_status(&success, false), "completed");
    assert_eq!(result_status(&json!({"subtype": "odd"}), false), "failed");
}

/// CAD-1098 Gate 1 (acceptance): the master's `--allowedTools` are
/// chosen by the session profile at launch. Home is the full set; an
/// app session holds only scoped `cadence app ...` verbs, a strict
/// subset of Home's, so no setup or admin verb is reachable from it;
/// and the profile never alters a non-master agent's launch.
///
/// Guard: `master::allowed_tools(profile)` as used by
/// `build_command_for`.
#[test]
fn cad1098_master_allowed_tools_follow_the_session_profile() {
    use crate::master::Profile::{App, Home};
    let env = ProviderEnv::default();
    let master = agent("master", json!({}));
    let tools = |profile| {
        flag_values(
            &build_command_for(&env, &master, "s", false, None, profile).unwrap(),
            "--allowedTools",
        )
    };
    let home = tools(Home);
    assert_eq!(home, crate::master::CLAUDE_ALLOWED_TOOLS);
    assert!(home.iter().any(|t| t.starts_with("Bash(cadence issue ")));
    let app = tools(App);
    assert!(
        !app.is_empty(),
        "an app session must still hold the scoped verbs"
    );
    assert!(
        // CAD-1168: `attachment read` is in both profiles — an app
        // turn reads the file its own message carried.
        app.iter().all(|t| (t.starts_with("Bash(cadence app ")
            || *t == "Bash(cadence attachment read *)"
            || *t == "Bash(cadence artifact put *)")
            && home.contains(t)),
        "{app:?}"
    );
    // A worker's launch ignores the profile.
    let worker = agent("w1", json!({}));
    assert_eq!(
        build_command_for(&env, &worker, "s", false, None, Home).unwrap(),
        build_command_for(&env, &worker, "s", false, None, App).unwrap()
    );
}

#[test]
fn cad2092_claude_disabled_tools_fails_closed_on_invalid_entry() {
    let env = ProviderEnv::default();
    let valid = agent("w-tools", json!({"disabled_tools": ["Write", "WebFetch"]}));
    let cmd =
        build_command_for(&env, &valid, "s", false, None, crate::master::Profile::Home).unwrap();
    assert_eq!(
        flag_values(&cmd, "--disallowedTools"),
        ["Write", "WebFetch"]
    );

    let bad = agent("w-bad", json!({"disabled_tools": ["not-a-tool"]}));
    assert!(
        build_command_for(&env, &bad, "s", false, None, crate::master::Profile::Home).is_err(),
        "invalid disabled_tools must fail closed rather than launching with tools enabled"
    );
}

#[test]
fn non_master_claude_defaults_cli_first_and_mounts_mcp_only_when_needed_with_reviewer_isolation() {
    let dir = tempfile::tempdir().unwrap();
    let state = dir.path();
    let env = ProviderEnv::default();
    env.set("CADENCE_MCP_AGENT_COMMAND", "/opt/cadence/bin/cadence");
    env.set("CADENCE_MCP_PERMISSION_COMMAND", "/opt/cadence/bin/cadence");
    let hooks = AdapterHooks {
        on_event: Box::new(|_, _| {}),
        on_request: Box::new(|_| {}),
    };
    let adapter = ClaudeAdapter::new(hooks, &state.join("agents/w.log"), &env);

    // 1. Plain non-master worker defaults to CLI-first (no `cadence-agent` MCP, no `--mcp-config`)
    //    and removes any stale `<alias>.mcp.json`.
    let worker = agent("w-mcp", json!({}));
    assert!(!include_agent_mcp(&worker, &env));
    let stale = state.join("agents/w-mcp.mcp.json");
    std::fs::create_dir_all(stale.parent().unwrap()).unwrap();
    std::fs::write(&stale, "{}").unwrap();
    assert!(adapter
        .write_mcp_config(&worker, false, false, &[])
        .unwrap()
        .is_none());
    assert!(!stale.exists());
    let worker_cmd = build_command(&env, &worker, "s", false, None);
    assert!(!worker_cmd.iter().any(|a| a == "--mcp-config"));
    assert!(!worker_cmd.iter().any(|a| a == "--strict-mcp-config"));
    assert!(!worker_cmd.iter().any(|a| a == "--permission-prompt-tool"));

    // 2. Brokered worker without explicit opt-in gets ONLY `cadence` (`mcp-permission`)
    //    plus strict/permission flags.
    let broker_worker = agent("w-broker", json!({"broker_approvals": true}));
    assert!(!include_agent_mcp(&broker_worker, &env));
    let broker_cfg = adapter
        .write_mcp_config(&broker_worker, false, true, &[])
        .unwrap()
        .expect("broker config generated");
    let broker_json: Value =
        serde_json::from_str(&std::fs::read_to_string(&broker_cfg).unwrap()).unwrap();
    assert!(broker_json["mcpServers"]["cadence-agent"].is_null());
    assert!(broker_json["mcpServers"]["cadence"].is_object());
    let broker_cmd = build_command(&env, &broker_worker, "s", false, Some(&broker_cfg));
    assert!(broker_cmd
        .windows(2)
        .any(|w| w == ["--mcp-config", broker_cfg.to_str().unwrap()]));
    assert!(broker_cmd.iter().any(|a| a == "--strict-mcp-config"));
    assert!(broker_cmd
        .windows(2)
        .any(|w| w == ["--permission-prompt-tool", "mcp__cadence__approve"]));

    // 3. Explicit opt-ins: params.mcp_agent=true, allowed_tools mcp__cadence-agent__*,
    //    and CADENCE_CLAUDE_MCP_AGENT=1 (with params.mcp_agent=false overriding env).
    let opted_param = agent("w-param", json!({"mcp_agent": true}));
    assert!(include_agent_mcp(&opted_param, &env));
    let opted_cfg = adapter
        .write_mcp_config(&opted_param, true, false, &[])
        .unwrap()
        .expect("opted-in config generated");
    let opted_json: Value =
        serde_json::from_str(&std::fs::read_to_string(&opted_cfg).unwrap()).unwrap();
    assert!(opted_json["mcpServers"]["cadence-agent"].is_object());
    assert!(opted_json["mcpServers"]["cadence"].is_null());

    let opted_tool = agent(
        "w-tool",
        json!({"allowed_tools": ["Bash(git *)", "mcp__cadence-agent__find_tools"]}),
    );
    assert!(include_agent_mcp(&opted_tool, &env));

    let env_enabled = ProviderEnv::default();
    env_enabled.set("CADENCE_CLAUDE_MCP_AGENT", "1");
    assert!(include_agent_mcp(&worker, &env_enabled));
    let forced_off = agent("w-off", json!({"mcp_agent": false}));
    assert!(!include_agent_mcp(&forced_off, &env_enabled));

    // 4. Reviewer defaults to skipping `cadence-agent` MCP, and when explicitly enabled
    //    keeps isolated `CADENCE_AUTH_DIR` (empty-auth) & `reviewer_gh_env` pinned into MCP env;
    //    relative `cadence_auth_dir` fails closed.
    let mut reviewer = agent("rev-mcp", json!({"mcp_agent": true}));
    reviewer.role = "reviewer".into();
    let reviewer_default = agent("rev-default", json!({}));
    assert!(!include_agent_mcp(&reviewer_default, &env));
    assert!(include_agent_mcp(&reviewer, &env));
    let rev_dir = state.join("agents").join(&reviewer.alias);
    let role_env = crate::adapter::reviewer_gh_env(&env, &reviewer.role, &rev_dir).unwrap();
    let auth_env = crate::adapter::reviewer_auth_env(&reviewer, &rev_dir).unwrap();
    let mut extra = auth_env;
    extra.extend(role_env.pairs().iter().cloned());
    let rev_cfg = adapter
        .write_mcp_config(&reviewer, true, false, &extra)
        .unwrap()
        .expect("reviewer opted-in config generated");
    let rev_json: Value =
        serde_json::from_str(&std::fs::read_to_string(&rev_cfg).unwrap()).unwrap();
    let mcp_env = &rev_json["mcpServers"]["cadence-agent"]["env"];
    assert!(mcp_env["CADENCE_AUTH_DIR"]
        .as_str()
        .unwrap()
        .ends_with("/empty-auth"));
    assert!(mcp_env["GH_CONFIG_DIR"]
        .as_str()
        .unwrap()
        .contains("gh-review"));
    assert_eq!(mcp_env["GITHUB_TOKEN"].as_str(), Some(""));

    reviewer.params = Some(json!({"cadence_auth_dir": "relative/bad"}));
    let err = crate::adapter::reviewer_auth_env(&reviewer, &rev_dir).unwrap_err();
    assert_eq!(err.code(), Some("reviewer_auth_missing"));
}
