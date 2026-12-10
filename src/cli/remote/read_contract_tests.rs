use super::*;
use cadence_agent::issue::cli::IssueAction;

fn outcome(command: &Commands) -> std::result::Result<(&'static str, Value), String> {
    match verb_for(command, None) {
        Ok((verb, args)) => Ok((verb, Value::Object(args))),
        Err(e) => Err(e.to_string()),
    }
}

fn policy(
    project: &str,
    file: Option<PathBuf>,
    apply: bool,
    expected_revision: Option<u64>,
    preview_digest: Option<&str>,
) -> Commands {
    Commands::Delivery {
        action: DeliveryAction::Policy {
            project: project.into(),
            file,
            apply,
            expected_revision,
            preview_digest: preview_digest.map(str::to_string),
        },
    }
}

#[test]
fn delivery_policy_read_preview_and_apply_map_exact_arguments() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("proposal.json");
    let proposal = json!({"repos": ["owner/repo"], "delivery": "delivery: lean"});
    std::fs::write(&path, proposal.to_string()).unwrap();
    assert_eq!(
        outcome(&policy("project-1", None, false, None, None)).unwrap(),
        ("delivery_policy", json!({"project": "project-1"}))
    );
    assert_eq!(
        outcome(&policy("project-1", Some(path.clone()), false, None, None)).unwrap(),
        (
            "delivery_policy",
            json!({"project": "project-1", "proposal": proposal})
        )
    );
    assert_eq!(
        outcome(&policy("project-1", Some(path.clone()), true, None, None)).unwrap(),
        (
            "delivery_policy_set",
            json!({"project": "project-1", "repos": ["owner/repo"], "delivery": "delivery: lean", "expected_revision": null})
        )
    );
    let digest = format!("sha256:{}", "a".repeat(64));
    assert_eq!(
        outcome(&policy(
            "project-1",
            Some(path),
            true,
            Some(7),
            Some(&digest)
        ))
        .unwrap(),
        (
            "delivery_policy_set",
            json!({"project": "project-1", "repos": ["owner/repo"], "delivery": "delivery: lean", "expected_revision": 7, "preview_digest": digest})
        )
    );
}

#[test]
fn delivery_policy_refuses_invalid_local_inputs() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("proposal.json");
    assert!(outcome(&policy("-bad", None, false, None, None))
        .unwrap_err()
        .contains("project"));
    assert!(
        outcome(&policy("project", Some(path.clone()), false, None, None))
            .unwrap_err()
            .contains("--file")
    );
    std::fs::write(&path, r#"{"repos":["owner/repo"],"assigned_reviews":{}}"#).unwrap();
    assert!(
        outcome(&policy("project", Some(path.clone()), true, None, None))
            .unwrap_err()
            .contains("--preview-digest")
    );
    std::fs::write(&path, "[]").unwrap();
    assert!(
        outcome(&policy("project", Some(path.clone()), false, None, None))
            .unwrap_err()
            .contains("JSON object")
    );
    std::fs::write(&path, "x".repeat(64 * 1024 + 1)).unwrap();
    assert!(outcome(&policy("project", Some(path), false, None, None))
        .unwrap_err()
        .contains("64 KiB"));
}

fn platform(action: PlatformAction) -> Commands {
    Commands::Platform { action }
}

fn call_with(
    tool: &str,
    input: Option<&str>,
    query: Option<&str>,
    request: Option<&str>,
) -> Commands {
    platform(PlatformAction::Call {
        tool: tool.into(),
        input: input.map(str::to_string),
        query: query.map(str::to_string),
        request: request.map(str::to_string),
        platform: None,
        account: None,
        project: None,
        connection: None,
        max_charge: None,
    })
}

#[test]
fn hosted_connected_read_retry_key_binds_the_connection() {
    let call = |connection: &str| {
        platform(PlatformAction::Call {
            tool: "search_console_report".into(),
            input: Some(r#"{"site_url":"sc-domain:example.test"}"#.into()),
            query: None,
            request: None,
            platform: None,
            account: None,
            project: None,
            connection: Some(connection.into()),
            max_charge: None,
        })
    };
    let (_, first) = outcome(&call("con_first")).expect("hosted read should be accepted");
    let (_, repeat) = outcome(&call("con_first")).expect("identical read should be accepted");
    let (_, different) = outcome(&call("con_second")).expect("other connection is distinct");
    assert!(valid_platform_handle(first["key"].as_str().unwrap()));
    assert_eq!(first["key"], repeat["key"]);
    assert_ne!(first["key"], different["key"]);
}

fn stage(tool: &str, input: &str, connection: &str, request: Option<&str>) -> Commands {
    platform(PlatformAction::Stage {
        tool: tool.into(),
        input: input.into(),
        connection: connection.into(),
        request: request.map(str::to_string),
    })
}

#[test]
fn hosted_stage_sends_exactly_the_connected_effect_arguments() {
    let (verb, args) = outcome(&stage(
        "gmail_send",
        r#"{"to":"a@b.test"}"#,
        "con_one",
        Some("req-1"),
    ))
    .expect("stage is accepted");
    assert_eq!(verb, "platform_call");
    assert_eq!(
        args,
        json!({
            "operation": "connected_effect",
            "tool": "gmail_send",
            "connectionId": "con_one",
            "body": {"to": "a@b.test"},
            "key": "req-1",
        })
    );
}

#[test]
fn hosted_stage_derives_its_key_from_tool_connection_and_input() {
    let key = |tool, input, con| {
        outcome(&stage(tool, input, con, None)).unwrap().1["key"]
            .as_str()
            .unwrap()
            .to_string()
    };
    let first = key("gmail_send", r#"{"to":"a"}"#, "con_one");
    assert!(valid_platform_handle(&first));
    assert_eq!(first, key("gmail_send", r#"{"to":"a"}"#, "con_one"));
    assert_ne!(first, key("gmail_send", r#"{"to":"b"}"#, "con_one"));
    assert_ne!(first, key("gmail_send", r#"{"to":"a"}"#, "con_two"));
}

#[test]
fn local_stage_refuses_before_contacting_anything() {
    let missing = std::path::Path::new("/nonexistent-cadence-state-dir");
    let action = PlatformAction::Stage {
        tool: "gmail_send".into(),
        input: "{}".into(),
        connection: "con_one".into(),
        request: None,
    };
    let error = super::super::platform::run_platform(missing, &action).unwrap_err();
    assert!(error.to_string().contains("Nothing was sent"), "{error}");
}

#[test]
fn hosted_connected_read_status_uses_the_same_connection_bound_key() {
    let input = r#"{"site_url":"sc-domain:example.test"}"#;
    let call = platform(PlatformAction::Call {
        tool: "search_console_report".into(),
        input: Some(input.into()),
        query: None,
        request: None,
        platform: None,
        account: None,
        project: None,
        connection: Some("con_first".into()),
        max_charge: None,
    });
    let (_, call_args) = outcome(&call).unwrap();
    let cli = Cli::try_parse_from([
        "cadence",
        "platform",
        "status",
        "--tool",
        "search_console_report",
        "--connection",
        "con_first",
        "--input",
        input,
    ])
    .expect("status accepts the connection needed to identify the read");
    let (_, status_args) = outcome(&cli.command).unwrap();
    assert_eq!(status_args["key"], call_args["key"]);
    assert_eq!(status_args["connectionId"], "con_first");
    assert_eq!(status_args["body"], call_args["body"]);
}

#[test]
fn hosted_platform_replay_key_is_stable_and_input_bound() {
    let (_, args) = outcome(&call_with(
        "generate_image",
        Some(r#"{"prompt": "synthetic"}"#),
        None,
        None,
    ))
    .unwrap();
    let key = args["key"].as_str().expect("a call carries a reply key");
    assert!(valid_platform_handle(key), "{key}");
    // The same command replays the same key; another input is another call.
    assert_eq!(
        outcome(&call_with(
            "generate_image",
            Some(r#"{"prompt": "synthetic"}"#),
            None,
            None
        ))
        .unwrap()
        .1["key"],
        json!(key)
    );
    assert_ne!(
        outcome(&call_with(
            "generate_image",
            Some(r#"{"prompt": "a different prompt"}"#),
            None,
            None
        ))
        .unwrap()
        .1["key"],
        json!(key)
    );
    let ordered = outcome(&call_with(
        "example_tool",
        Some(r#"{"nested":{"a":1,"b":2},"name":"x"}"#),
        None,
        None,
    ))
    .unwrap()
    .1["key"]
        .clone();
    let reordered = outcome(&call_with(
        "example_tool",
        Some(r#"{"name":"x","nested":{"b":2,"a":1}}"#),
        None,
        None,
    ))
    .unwrap()
    .1["key"]
        .clone();
    assert_eq!(
        ordered, reordered,
        "object key order must not trigger a new charge"
    );
    let query_key = outcome(&call_with(
        "read_posts",
        None,
        Some(r#"{"handle": "first"}"#),
        None,
    ))
    .unwrap()
    .1["key"]
        .clone();
    let other_query_key = outcome(&call_with(
        "read_posts",
        None,
        Some(r#"{"handle": "second"}"#),
        None,
    ))
    .unwrap()
    .1["key"]
        .clone();
    assert_ne!(
        query_key, other_query_key,
        "distinct queries cannot share a replay"
    );
}

#[test]
fn hosted_platform_refuses_an_invalid_request_handle() {
    let refused = outcome(&call_with(
        "generate_image",
        Some("{}"),
        None,
        Some("bad handle"),
    ))
    .unwrap_err();
    assert!(refused.contains("1-128"), "{refused}");
}

#[test]
fn hosted_platform_refuses_flags_the_workspace_owns() {
    for (label, action) in [
        (
            "--project",
            PlatformAction::Tools {
                json: true,
                project: Some("cadence".into()),
            },
        ),
        (
            "--platform",
            PlatformAction::Call {
                tool: "generate_image".into(),
                input: Some("{}".into()),
                query: None,
                request: None,
                platform: Some("agenticos".into()),
                account: None,
                project: None,
                connection: None,
                max_charge: None,
            },
        ),
        (
            "--account",
            PlatformAction::Call {
                tool: "generate_image".into(),
                input: Some("{}".into()),
                query: None,
                request: None,
                platform: None,
                account: Some("work".into()),
                project: None,
                connection: None,
                max_charge: None,
            },
        ),
    ] {
        let refused = outcome(&platform(action)).unwrap_err();
        assert!(refused.contains(label), "{label}: {refused}");
    }
}

fn connection(action: ConnectionAction) -> Commands {
    Commands::Connection { action }
}

fn enroll(
    toolkit: &str,
    scopes: Vec<String>,
    shape: Option<&str>,
    agent: Option<&str>,
    no_open: bool,
) -> Commands {
    connection(ConnectionAction::Enroll {
        provider: toolkit.into(),
        scopes,
        shape: shape.map(str::to_string),
        agent: agent.map(str::to_string),
        no_open,
    })
}

#[test]
fn hosted_connection_owner_reads_map_to_their_relay_operations() {
    for (action, operation) in [
        (ConnectionAction::Providers, "connection_providers"),
        (ConnectionAction::Ls, "connection_list"),
    ] {
        let (verb, args) = outcome(&connection(action)).unwrap();
        assert_eq!(verb, "platform_call");
        assert_eq!(args["operation"], json!(operation));
        assert_eq!(
            args.as_object().unwrap().len(),
            1,
            "a hosted connection read carries the operation and nothing else"
        );
    }
}

#[test]
fn hosted_connection_enroll_sends_only_the_exact_toolkit_body() {
    for no_open in [true, false] {
        let (verb, args) = outcome(&enroll(
            "google_search_console",
            Vec::new(),
            None,
            None,
            no_open,
        ))
        .unwrap();
        assert_eq!(verb, "platform_call");
        assert_eq!(args["operation"], json!("connection_start"));
        assert_eq!(
            args["body"],
            json!({"toolkit": "google_search_console"}),
            "the relay admits exactly the toolkit"
        );
        assert_eq!(
            args.as_object().unwrap().len(),
            2,
            "--no-open selects nothing on the wire: hosted enrollment never opens a browser"
        );
    }
}

#[test]
fn hosted_connection_enroll_refuses_local_only_flags() {
    for (label, scopes, shape, agent) in [
        (
            "--scope",
            vec!["search_console.read".to_string()],
            None,
            None,
        ),
        ("--shape", Vec::new(), Some("token"), None),
        ("--agent", Vec::new(), None, Some("synthetic-worker")),
    ] {
        let refused =
            outcome(&enroll("google_search_console", scopes, shape, agent, true)).unwrap_err();
        assert!(refused.contains(label), "{label}: {refused}");
        assert!(
            refused.contains("cannot"),
            "a discarded local flag must refuse, not be dropped: {refused}"
        );
    }
}

#[test]
fn hosted_connection_enroll_refuses_an_unsafe_toolkit_before_dispatch() {
    for toolkit in [
        String::new(),
        "Google".into(),
        "../etc".into(),
        "a b".into(),
        "UPPER".into(),
        "a.b".into(),
        "1abc".into(),
        "_abc".into(),
        "a".repeat(65),
    ] {
        let refused = outcome(&enroll(&toolkit, Vec::new(), None, None, true)).unwrap_err();
        assert!(refused.contains("toolkit"), "{toolkit:?}: {refused}");
    }
    // The server's own grammar is accepted, hyphens and digits included.
    let (_, args) = outcome(&enroll(
        "google-search_console2",
        Vec::new(),
        None,
        None,
        true,
    ))
    .expect("a lowercase identifier toolkit is accepted");
    assert_eq!(args["body"]["toolkit"], json!("google-search_console2"));
}

#[test]
fn hosted_connection_actions_outside_owner_enrollment_stay_unavailable() {
    // Local credential custody, rotation and SMTP keep refusing instead
    // of being half-mapped to a hosted operation that does not exist.
    // CAD-2233 routed revocation to the hosted `connection_revoke`
    // operation on purpose; its managed-caller owner gate is CAD-2320.
    let (verb, args) = outcome(&connection(ConnectionAction::Revoke {
        connection_id: "con_synthetic".into(),
    }))
    .expect("CAD-2233 maps revoke to its hosted operation");
    assert_eq!(verb, "platform_call");
    assert_eq!(
        args,
        json!({"operation": "connection_revoke", "connectionId": "con_synthetic"})
    );
    for action in [
        ConnectionAction::Show {
            connection_id: "con_synthetic".into(),
        },
        ConnectionAction::Check {
            connection_id: "con_synthetic".into(),
        },
        ConnectionAction::Manage { no_open: true },
    ] {
        let refused = outcome(&connection(action)).unwrap_err();
        assert!(
            refused.contains("not available on a remote org"),
            "{refused}"
        );
    }
}

#[test]
fn only_the_three_owner_enrollment_acts_are_the_managed_caller_gate() {
    assert_eq!(
        connection_owner_verb(&connection(ConnectionAction::Providers)),
        Some("connection providers")
    );
    assert_eq!(
        connection_owner_verb(&connection(ConnectionAction::Ls)),
        Some("connection ls")
    );
    assert_eq!(
        connection_owner_verb(&enroll(
            "google_search_console",
            Vec::new(),
            None,
            None,
            true
        )),
        Some("connection enroll")
    );
    assert_eq!(
        connection_owner_verb(&connection(ConnectionAction::Show {
            connection_id: "con_synthetic".into()
        })),
        None
    );
    assert_eq!(connection_owner_verb(&Commands::MyWork), None);
}

#[test]
fn hosted_connected_tools_maps_to_platform_call_and_allows_agents() {
    let bare = platform(PlatformAction::ConnectedTools { query: None });
    assert_eq!(connection_owner_verb(&bare), None);
    let (verb, args) = outcome(&bare).expect("bare connected-tools should be accepted");
    assert_eq!(verb, "platform_call");
    assert_eq!(args, json!({ "operation": "connected_tools" }));

    let filtered = platform(PlatformAction::ConnectedTools {
        query: Some("  linkedin  ".into()),
    });
    assert_eq!(connection_owner_verb(&filtered), None);
    let (verb, args) = outcome(&filtered).expect("filtered connected-tools should be accepted");
    assert_eq!(verb, "platform_call");
    assert_eq!(
        args,
        json!({ "operation": "connected_tools", "q": "linkedin" })
    );

    let too_long = platform(PlatformAction::ConnectedTools {
        query: Some("x".repeat(101)),
    });
    let err = outcome(&too_long).unwrap_err();
    assert!(err.contains("1-100"), "{err}");

    let empty = platform(PlatformAction::ConnectedTools {
        query: Some("   ".into()),
    });
    let err = outcome(&empty).unwrap_err();
    assert!(err.contains("1-100"), "{err}");

    let missing = std::path::Path::new("/nonexistent-cadence-state-dir");
    let local_err = super::super::platform::run_platform(
        missing,
        &PlatformAction::ConnectedTools { query: None },
    )
    .unwrap_err();
    assert!(local_err.to_string().contains("--org"), "{local_err}");
}

#[test]
fn hosted_platform_mixed_query_and_body_preserve_distinct_replay_keys() {
    use clap::Parser;

    let replay_key = |body: &str, query: &str| {
        let cli = Cli::try_parse_from([
            "cadence",
            "--org",
            "acme",
            "platform",
            "call",
            "example_tool",
            "--input",
            body,
            "--query",
            query,
        ])
        .unwrap_or_else(|error| {
            panic!("a hosted tool must accept query fields alongside its POST body: {error}")
        });
        let (_, args) = outcome(&cli.command).expect("mixed-input call needs a replay key");
        args["key"]
            .as_str()
            .expect("a hosted call needs a replay handle")
            .to_owned()
    };

    let original = replay_key(r#"{"prompt":"alpha"}"#, r#"{"resource":"first"}"#);
    let repeated = replay_key(r#"{"prompt":"alpha"}"#, r#"{"resource":"first"}"#);
    let changed_query = replay_key(r#"{"prompt":"alpha"}"#, r#"{"resource":"second"}"#);
    let changed_body = replay_key(r#"{"prompt":"beta"}"#, r#"{"resource":"first"}"#);

    assert_eq!(
        original, repeated,
        "repeating the same mixed-input invocation must reconcile the original call"
    );
    assert_ne!(
        original, changed_query,
        "changing only the query must not replay a call for a different resource"
    );
    assert_ne!(
        original, changed_body,
        "changing only the body must not replay a call with different content"
    );
}

#[test]
fn hosted_app_skill_maps_to_app_skill_platform_call() {
    use clap::Parser;

    let parse_skill = |app: &str, skill: &str| {
        let cli = Cli::try_parse_from(["cadence", "app", "skill", app, skill])
            .expect("app skill parses cleanly");
        outcome(&cli.command).expect("app skill maps to platform_call")
    };

    let (verb, args) = parse_skill("accounting", "bookkeeping");
    assert_eq!(verb, "platform_call");
    assert_eq!(args["operation"], json!("call"));
    assert_eq!(args["tool"], json!("app_skill"));
    assert_eq!(
        args["body"],
        json!({
            "app": "accounting",
            "skill": "bookkeeping",
        })
    );
    let key = args["key"]
        .as_str()
        .expect("app skill carries a replay handle");
    assert!(valid_platform_handle(key), "{key}");

    let (_, repeated) = parse_skill("accounting", "bookkeeping");
    assert_eq!(repeated["key"], json!(key));

    let (_, other) = parse_skill("accounting", "tax");
    assert_ne!(other["key"], json!(key));

    assert!(
        Cli::try_parse_from([
            "cadence",
            "app",
            "skill",
            "accounting",
            "bookkeeping",
            "--ref",
            "x"
        ])
        .is_err(),
        "app skill must not accept an unsupported --ref flag"
    );
}

#[test]
fn hosted_app_pending_maps_to_board_pending_actions_with_optional_filters() {
    use clap::Parser;

    let cli = Cli::try_parse_from(["cadence", "app", "pending"])
        .expect("bare app pending parses cleanly");
    let (verb, args) = outcome(&cli.command).expect("app pending maps to platform_call");
    assert_eq!(verb, "platform_call");
    assert_eq!(args["operation"], json!("call"));
    assert_eq!(args["tool"], json!("board_pending_actions"));
    assert_eq!(args["body"], json!({}));
    let key = args["key"]
        .as_str()
        .expect("app pending carries a replay handle");
    assert!(valid_platform_handle(key), "{key}");

    let filtered = Cli::try_parse_from([
        "cadence",
        "app",
        "pending",
        "--status",
        "pending",
        "--id",
        "act_123",
        "--conversation",
        "conv_456",
    ])
    .expect("filtered app pending parses cleanly");
    let (_, filtered_args) = outcome(&filtered.command).expect("filtered app pending maps");
    assert_eq!(
        filtered_args["body"],
        json!({
            "status": "pending",
            "id": "act_123",
            "conversation": "conv_456",
        })
    );

    for status in ["approved", "denied"] {
        let cli = Cli::try_parse_from(["cadence", "app", "pending", "--status", status])
            .unwrap_or_else(|e| panic!("status {status} should parse: {e}"));
        let (_, parsed) = outcome(&cli.command).expect("status filter maps");
        assert_eq!(parsed["body"], json!({ "status": status }));
    }

    assert!(
        Cli::try_parse_from(["cadence", "app", "pending", "--status", "invalid"]).is_err(),
        "app pending must reject unknown --status values"
    );
}

#[test]
fn hosted_app_pending_decisions_and_approvals_map_to_hosted_verbs() {
    use super::super::app::{run as run_local_app, ApprovalsAction};
    use clap::Parser;

    let list = Cli::try_parse_from(["cadence", "app", "pending", "list", "--status", "pending"])
        .expect("app pending list parses");
    let (verb, args) = outcome(&list.command).expect("pending list maps");
    assert_eq!(verb, "platform_call");
    assert_eq!(args["tool"], json!("board_pending_actions"));
    assert_eq!(args["body"], json!({ "status": "pending" }));

    let approve_once =
        Cli::try_parse_from(["cadence", "app", "pending", "approve", "act_123", "--once"])
            .expect("app pending approve --once parses");
    let (verb, args) = outcome(&approve_once.command).expect("approve --once maps");
    assert_eq!(verb, "app_pending_approve");
    assert_eq!(args, json!({ "action_id": "act_123" }));

    let approve_always = Cli::try_parse_from([
        "cadence",
        "app",
        "pending",
        "approve",
        "act_456",
        "--always",
        "--ttl-seconds",
        "604800",
        "--max-lines",
        "200",
        "--max-amount-minor",
        "500000",
        "--scope-json",
        r#"{"bank_account_id":"ba_1"}"#,
    ])
    .expect("app pending approve --always parses");
    let (verb, args) = outcome(&approve_always.command).expect("approve --always maps");
    assert_eq!(verb, "app_pending_approve");
    assert_eq!(
        args,
        json!({
            "action_id": "act_456",
            "always": true,
            "consent_confirmed": true,
            "ttl_seconds": 604800,
            "max_lines": 200,
            "max_amount_minor": 500000,
            "scope": { "bank_account_id": "ba_1" }
        })
    );

    assert!(
        Cli::try_parse_from([
            "cadence", "app", "pending", "approve", "act_456", "--once", "--always",
        ])
        .is_err(),
        "--once and --always must be mutually exclusive"
    );
    assert!(
        Cli::try_parse_from([
            "cadence",
            "app",
            "pending",
            "approve",
            "act_456",
            "--ttl-seconds",
            "3600",
        ])
        .is_err(),
        "--ttl-seconds must require --always"
    );

    let reject = Cli::try_parse_from([
        "cadence",
        "app",
        "pending",
        "reject",
        "act_789",
        "--reason",
        "duplicate upload",
    ])
    .expect("app pending reject parses");
    let (verb, args) = outcome(&reject.command).expect("reject maps");
    assert_eq!(verb, "app_pending_reject");
    assert_eq!(
        args,
        json!({ "action_id": "act_789", "reason": "duplicate upload" })
    );

    let approvals_list =
        Cli::try_parse_from(["cadence", "app", "approvals", "list", "--app", "accounting"])
            .expect("app approvals list parses");
    let (verb, args) = outcome(&approvals_list.command).expect("approvals list maps");
    assert_eq!(verb, "app_grants_list");
    assert_eq!(args, json!({ "app": "accounting" }));

    let approvals_revoke = Cli::try_parse_from([
        "cadence",
        "app",
        "approvals",
        "revoke",
        "ag_123",
        "--app",
        "accounting",
    ])
    .expect("app approvals revoke parses");
    let (verb, args) = outcome(&approvals_revoke.command).expect("approvals revoke maps");
    assert_eq!(verb, "app_grants_revoke");
    assert_eq!(args, json!({ "grant_id": "ag_123", "app": "accounting" }));

    let approvals = AppAction::Approvals {
        action: ApprovalsAction::List { app: None },
    };
    assert!(approvals.is_hosted_action());
    let err =
        run_local_app(PathBuf::from("/nonexistent-cadence-state-dir"), approvals).unwrap_err();
    assert_eq!(err.kind(), "usage", "{err}");
    assert!(err.to_string().contains("--org"), "{err}");
}

#[test]
fn hosted_app_skill_and_pending_require_org_and_stay_off_local_daemon() {
    use super::super::app::{run as run_local_app, PendingStatus};

    let skill = AppAction::Skill {
        app: "accounting".into(),
        skill: "bookkeeping".into(),
    };
    let pending = AppAction::Pending {
        action: None,
        status: Some(PendingStatus::Pending),
        id: None,
        conversation: None,
    };
    assert!(skill.is_hosted_action());
    assert!(pending.is_hosted_action());
    assert!(!AppAction::Ls { project: None }.is_hosted_action());

    for action in [skill, pending] {
        let err =
            run_local_app(PathBuf::from("/nonexistent-cadence-state-dir"), action).unwrap_err();
        assert_eq!(err.kind(), "usage", "{err}");
        assert!(err.to_string().contains("--org"), "{err}");
    }
}

#[test]
fn hosted_app_autonomy_show_and_set_build_verbs_and_stay_off_local_daemon() {
    use super::super::app::{run as run_local_app, AppAutonomyAction};
    use clap::Parser;

    let show = Cli::try_parse_from(["cadence", "app", "autonomy", "show", "crm"])
        .expect("app autonomy show parses cleanly");
    assert_eq!(
        outcome(&show.command).expect("app autonomy show maps to app_autonomy_show"),
        ("app_autonomy_show", json!({ "app": "crm" }))
    );

    let set = Cli::try_parse_from([
        "cadence",
        "app",
        "autonomy",
        "set",
        "crm",
        "--read-only",
        "false",
        "--tier1-auto-apply",
        "true",
        "--if-rev",
        "3",
    ])
    .expect("app autonomy set parses cleanly");
    assert_eq!(
        outcome(&set.command).expect("app autonomy set maps to app_autonomy_set"),
        (
            "app_autonomy_set",
            json!({
                "app": "crm",
                "read_only": false,
                "tier1_auto_apply": true,
                "if_rev": 3,
            })
        )
    );

    let missing_flags = Cli::try_parse_from(["cadence", "app", "autonomy", "set", "crm"])
        .expect("flags validated on build");
    let err = outcome(&missing_flags.command).unwrap_err();
    assert!(
        err.contains("--read-only") && err.contains("--tier1-auto-apply"),
        "{err}"
    );

    let action = AppAction::Autonomy {
        action: AppAutonomyAction::Show { app: "crm".into() },
    };
    assert!(action.is_hosted_action());
    let local_err =
        run_local_app(PathBuf::from("/nonexistent-cadence-state-dir"), action).unwrap_err();
    assert_eq!(local_err.kind(), "usage", "{local_err}");
    assert!(local_err.to_string().contains("--org"), "{local_err}");
}

#[test]
fn hosted_app_autonomy_is_refused_to_a_managed_caller_before_any_request() {
    use super::super::app::{AppAutonomyAction, ApprovalsAction, PendingAction};
    let _lock = crate::cli::org::tests::RESOLVE_ENV
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    std::env::set_var("CADENCE_ALIAS", "synthetic-worker");
    let target = || cadence_agent::remote_cli::RemoteTarget {
        org: "acme".into(),
        endpoint: "https://127.0.0.1:1".into(),
        org_id: "ws_synthetic".into(),
        identity: None,
    };
    let out = [
        run(
            target(),
            Commands::App {
                action: AppAction::Autonomy {
                    action: AppAutonomyAction::Show { app: "crm".into() },
                },
            },
            1,
            None,
            Some("app autonomy show".into()),
        ),
        run(
            target(),
            Commands::App {
                action: AppAction::Autonomy {
                    action: AppAutonomyAction::Set {
                        app: "crm".into(),
                        read_only: Some(false),
                        tier1_auto_apply: Some(true),
                        if_rev: Some(1),
                    },
                },
            },
            1,
            None,
            Some("app autonomy set".into()),
        ),
        run(
            target(),
            Commands::App {
                action: AppAction::Approvals {
                    action: ApprovalsAction::List {
                        app: Some("accounting".into()),
                    },
                },
            },
            1,
            None,
            Some("app approvals list".into()),
        ),
        run(
            target(),
            Commands::App {
                action: AppAction::Approvals {
                    action: ApprovalsAction::Revoke {
                        grant_id: "ag_1".into(),
                        app: Some("accounting".into()),
                    },
                },
            },
            1,
            None,
            Some("app approvals revoke".into()),
        ),
        run(
            target(),
            Commands::App {
                action: AppAction::Pending {
                    action: Some(PendingAction::Approve {
                        action_id: "act_1".into(),
                        once: true,
                        always: false,
                        ttl_seconds: None,
                        max_lines: None,
                        max_amount_minor: None,
                        scope_json: None,
                    }),
                    status: None,
                    id: None,
                    conversation: None,
                },
            },
            1,
            None,
            Some("app pending approve".into()),
        ),
        run(
            target(),
            Commands::App {
                action: AppAction::Pending {
                    action: Some(PendingAction::Reject {
                        action_id: "act_1".into(),
                        reason: Some("nope".into()),
                    }),
                    status: None,
                    id: None,
                    conversation: None,
                },
            },
            1,
            None,
            Some("app pending reject".into()),
        ),
    ];
    std::env::remove_var("CADENCE_ALIAS");
    for result in out {
        let err = result.unwrap_err();
        assert!(err.to_string().contains("managed caller"), "{err}");
        assert!(err.to_string().contains("Nothing was sent"), "{err}");
    }
}

struct AgentLs {
    all: bool,
    state: Vec<String>,
    provider: Vec<String>,
    kind: Vec<String>,
    project: Vec<String>,
    sort: Option<String>,
    limit: Option<usize>,
    fields: Vec<String>,
}
fn agent_ls(f: impl FnOnce(&mut AgentLs)) -> Commands {
    let mut ls = AgentLs {
        all: false,
        state: vec![],
        provider: vec![],
        kind: vec![],
        project: vec![],
        sort: None,
        limit: None,
        fields: vec![],
    };
    f(&mut ls);
    Commands::Agent {
        action: AgentAction::List {
            all: ls.all,
            state: ls.state,
            provider: ls.provider,
            kind: ls.kind,
            project: ls.project,
            sort: ls.sort,
            limit: ls.limit,
            fields: ls.fields,
            placement: None,
            json: false,
        },
    }
}

#[derive(Default)]
struct IssueLs {
    project: Vec<String>,
    status: Vec<String>,
    tags: Vec<String>,
    epic: Vec<String>,
    owner: Vec<String>,
    component: Vec<String>,
    priority: Vec<String>,
    types: Vec<String>,
    milestone: Vec<String>,
    stage: Vec<String>,
    health: Vec<String>,
    plan: Vec<String>,
    since: Option<String>,
    until: Option<String>,
    open: bool,
    ready: bool,
    blocked: bool,
    at: Option<String>,
    sort: Option<String>,
    limit: Option<usize>,
    fields: Vec<String>,
    summary: bool,
}
fn issue_ls(f: impl FnOnce(&mut IssueLs)) -> Commands {
    let mut ls = IssueLs::default();
    f(&mut ls);
    Commands::Issue {
        action: IssueAction::Ls {
            project: ls.project,
            status: ls.status,
            tags: ls.tags,
            epic: ls.epic,
            owner: ls.owner,
            component: ls.component,
            priority: ls.priority,
            types: ls.types,
            milestone: ls.milestone,
            stage: ls.stage,
            health: ls.health,
            plan: ls.plan,
            since: ls.since,
            until: ls.until,
            open: ls.open,
            ready: ls.ready,
            blocked: ls.blocked,
            at: ls.at,
            sort: ls.sort,
            limit: ls.limit,
            fields: ls.fields,
            summary: ls.summary,
            json: false,
        },
    }
}

fn inbox_cmd(
    alias: Option<&str>,
    peek: bool,
    after: Option<i64>,
    wait: u64,
    follow: bool,
    reader: Option<&str>,
    exec: Option<Vec<String>>,
) -> Commands {
    Commands::Inbox {
        alias: alias.map(str::to_string),
        action: None,
        peek,
        after,
        wait,
        follow,
        reader: reader.map(str::to_string),
        exec,
        exec_retry_ms: 1000,
        exec_timeout_ms: 120_000,
        exec_max_failures: 5,
    }
}

#[test]
fn agent_list_filters_use_the_plural_names_the_route_reads() {
    let (verb, args) = outcome(&agent_ls(|l| {
        l.state = vec!["idle".into(), "busy".into()];
        l.provider = vec!["pi".into()];
        l.kind = vec!["pty".into()];
    }))
    .unwrap();
    assert_eq!(verb, "agent_list");
    assert_eq!(
        args,
        json!({
            "states": ["idle", "busy"],
            "providers": ["pi"],
            "kinds": ["pty"],
        })
    );
}

#[test]
fn agent_list_unsupported_flags_refuse_before_any_request() {
    type Cases = Vec<(&'static str, fn(&mut AgentLs))>;
    let cases: Cases = vec![
        ("--all", |l| l.all = true),
        ("--project", |l| l.project = vec!["cadence".into()]),
        ("--sort", |l| l.sort = Some("alias".into())),
        ("--limit", |l| l.limit = Some(3)),
        ("--fields", |l| l.fields = vec!["alias".into()]),
    ];
    for (flag, over) in cases {
        let err = outcome(&agent_ls(over)).unwrap_err();
        assert!(err.contains(flag), "{flag}: {err}");
    }
}

#[test]
fn agent_show_sends_alias_and_limit_or_refuses_since() {
    let (verb, args) = outcome(&Commands::Agent {
        action: AgentAction::Show {
            alias: "w1".into(),
            limit: Some(5),
            since: None,
            all: false,
        },
    })
    .unwrap();
    assert_eq!(verb, "agent_show");
    assert_eq!(args, json!({"alias": "w1", "limit": 5}));

    let (_, args) = outcome(&Commands::Agent {
        action: AgentAction::Show {
            alias: "w1".into(),
            limit: None,
            since: None,
            all: false,
        },
    })
    .unwrap();
    assert_eq!(args["limit"], json!(20));

    let (_, args) = outcome(&Commands::Agent {
        action: AgentAction::Show {
            alias: "w1".into(),
            limit: None,
            since: None,
            all: true,
        },
    })
    .unwrap();
    assert_eq!(args, json!({"alias": "w1"}));
    let err = outcome(&Commands::Agent {
        action: AgentAction::Show {
            alias: "w1".into(),
            limit: None,
            since: Some("m1".into()),
            all: false,
        },
    })
    .unwrap_err();
    assert!(err.contains("--since"), "{err}");
}

#[test]
fn agent_roles_crosses_the_relay_without_arguments() {
    let (verb, args) = outcome(&Commands::Agent {
        action: AgentAction::Roles,
    })
    .unwrap();
    assert_eq!(verb, "agent_roles");
    assert_eq!(args, json!({}));
}

#[test]
fn agent_profile_reads_send_only_the_profile_id() {
    let (verb, args) = outcome(&Commands::Agent {
        action: AgentAction::Profiles,
    })
    .unwrap();
    assert_eq!(verb, "agent_profile_list");
    assert_eq!(args, json!({}));

    let (verb, args) = outcome(&Commands::Agent {
        action: AgentAction::Context {
            id: "ap_11111111-2222-4333-8444-555555555555".into(),
        },
    })
    .unwrap();
    assert_eq!(verb, "agent_profile_context");
    assert_eq!(
        args,
        json!({"id": "ap_11111111-2222-4333-8444-555555555555"})
    );
}

#[test]
fn agent_profile_commands_map_to_the_hosted_verbs() {
    use crate::cli::agent_profile::ProfileAction;
    let id = "ap_11111111-2222-4333-8444-555555555555";
    let profile = |action| Commands::Agent {
        action: AgentAction::Profile { action },
    };
    let (verb, args) = outcome(&profile(ProfileAction::Get { id: id.into() })).unwrap();
    assert_eq!((verb, args), ("agent_profile_show", json!({"id": id})));

    let (verb, args) = outcome(&profile(ProfileAction::Create {
        alias: "ledger".into(),
        catalogue: "accountant".into(),
        job_file: None,
        model: Some("inherit".into()),
    }))
    .unwrap();
    assert_eq!(verb, "agent_profile_create");
    assert_eq!(
        args,
        json!({"alias": "ledger", "catalogue": "accountant", "model": "inherit"})
    );

    let (verb, args) = outcome(&profile(ProfileAction::Edit {
        id: id.into(),
        set: vec!["role=Planner".into()],
        set_json: vec!["skills=[\"a\"]".into()],
        file: vec![],
        expect_rev: Some(4),
        latest: false,
    }))
    .unwrap();
    assert_eq!(verb, "agent_profile_update");
    assert_eq!(
        args,
        json!({"id": id, "expectedRevision": 4, "role": "Planner", "skills": ["a"]})
    );

    let (verb, args) = outcome(&profile(ProfileAction::Archive {
        id: id.into(),
        expect_rev: Some(4),
        latest: false,
    }))
    .unwrap();
    assert_eq!(verb, "agent_profile_update");
    assert_eq!(
        args,
        json!({"id": id, "expectedRevision": 4, "status": "archived"})
    );
}

#[test]
fn agent_enroll_commands_map_to_the_hosted_verbs() {
    use crate::cli::agent_enroll::EnrollAction;
    let id = "ap_11111111-2222-4333-8444-555555555555";
    let req = "cae_11111111-2222-4333-8444-555555555555";
    let enroll = |action| Commands::Agent {
        action: AgentAction::Enroll { action },
    };

    assert_eq!(
        outcome(&enroll(EnrollAction::Start { profile: None })).unwrap(),
        ("agent_enroll_start", json!({}))
    );
    assert_eq!(
        outcome(&enroll(EnrollAction::Start {
            profile: Some(id.into()),
        }))
        .unwrap(),
        ("agent_enroll_start", json!({"profile_id": id}))
    );
    assert_eq!(
        outcome(&enroll(EnrollAction::Status)).unwrap(),
        ("agent_enroll_status", json!({}))
    );
    assert_eq!(
        outcome(&enroll(EnrollAction::List)).unwrap(),
        ("agent_enroll_list", json!({}))
    );
    assert_eq!(
        outcome(&enroll(EnrollAction::Approve {
            request: req.into(),
            profile: id.into(),
            write: false,
        }))
        .unwrap(),
        (
            "agent_enroll_approve",
            json!({"request_id": req, "profile_id": id})
        )
    );
    assert_eq!(
        outcome(&enroll(EnrollAction::Approve {
            request: req.into(),
            profile: id.into(),
            write: true,
        }))
        .unwrap(),
        (
            "agent_enroll_approve",
            json!({"request_id": req, "profile_id": id, "capabilities": ["cli.read", "cli.write"]})
        )
    );
    assert_eq!(
        outcome(&enroll(EnrollAction::Revoke {
            request: req.into(),
        }))
        .unwrap(),
        ("agent_enroll_revoke", json!({"request_id": req}))
    );
}

#[test]
fn status_refuses_group_all_and_watch() {
    for command in [
        Commands::Status {
            group: Some("pm".into()),
            all: false,
            json: false,
            watch: None,
            placement: None,
        },
        Commands::Status {
            group: None,
            all: true,
            json: false,
            watch: None,
            placement: None,
        },
        Commands::Status {
            group: None,
            all: false,
            json: false,
            watch: Some(2),
            placement: None,
        },
    ] {
        assert!(outcome(&command).is_err());
    }
    let (verb, args) = outcome(&Commands::Status {
        group: None,
        all: false,
        json: false,
        watch: None,
        placement: None,
    })
    .unwrap();
    assert_eq!(verb, "status");
    assert_eq!(args, json!({}));
}

#[test]
fn issue_new_preserves_optional_retry_id() {
    let parse = |key: &str| {
        Cli::try_parse_from([
            "cadence",
            "issue",
            "new",
            "Synthetic issue",
            "--project",
            "demo",
            "--request-id",
            key,
        ])
        .expect("issue new accepts a retry ID")
    };
    let (verb, args) = outcome(&parse(" create-1 ").command).unwrap();
    assert_eq!(verb, "issue_new");
    assert_eq!(
        args,
        json!({
            "project": "demo",
            "title": "Synthetic issue",
            "request_id": " create-1 "
        })
    );
    for invalid in [" ", &"x".repeat(129)] {
        let err = outcome(&parse(invalid).command).unwrap_err();
        assert!(err.contains("--request-id"), "{err}");
    }
    let without_key = Cli::try_parse_from([
        "cadence",
        "issue",
        "new",
        "Synthetic issue",
        "--project",
        "demo",
    ])
    .unwrap();
    let (_, args) = outcome(&without_key.command).unwrap();
    assert!(args.get("request_id").is_none());
}

#[test]
fn issue_ls_sends_only_the_filter_the_route_owns() {
    use cadence_agent::remote_cli::{RemoteAnswer, ISSUE_LS_LIMIT_UNSUPPORTED};

    let command = issue_ls(|l| {
        l.project = vec!["ops".into()];
        l.status = vec!["doing".into()];
        l.tags = vec!["t".into()];
        l.owner = vec!["me".into()];
        l.plan = vec!["approved".into()];
        l.open = true;
        l.limit = Some(2);
    });
    let (verb, args) = verb_for(&command, None).unwrap();
    assert_eq!(verb, "issue_ls");
    let mut expected_args = json!({
        "project": "ops",
        "status": ["doing"], "tag": ["t"], "owner": ["me"],
        "plan": ["approved"], "open": true, "limit": 2,
    });
    assert_eq!(Some(&args), expected_args.as_object());

    for bad_limit in [0usize, 5001usize] {
        let err = outcome(&issue_ls(|l| l.limit = Some(bad_limit))).unwrap_err();
        assert!(err.contains("--limit"), "{bad_limit}: {err}");
    }

    let legacy_body = json!({
        "issues": [{"id": "OPS-1"}, {"id": "OPS-2"}, {"id": "OPS-3"}]
    });
    let Commands::Issue { action } = command else {
        unreachable!();
    };
    let mut replies = [
        Err(Error::invalid(
            ISSUE_LS_LIMIT_UNSUPPORTED,
            "the board does not know `limit` for `issue ls`",
        )),
        Ok(RemoteAnswer::Ok(legacy_body)),
    ]
    .into_iter();
    let answer = issue_query::call(&action, args, "ops", |sent| {
        assert_eq!(Some(&sent), expected_args.as_object());
        expected_args.as_object_mut().unwrap().remove("limit");
        replies.next().expect("unexpected issue ls request")
    })
    .unwrap();
    let RemoteAnswer::Ok(legacy_body) = answer else {
        panic!("expected a successful issue list after the compatibility retry");
    };
    assert_eq!(
        legacy_body,
        json!({"issues": [{"id": "OPS-1"}, {"id": "OPS-2"}]})
    );
}

#[test]
fn issue_ls_refuses_more_than_one_project() {
    // CAD-1999: the hosted route filters a single key; a repeated
    // `--project` must refuse, never silently keep one of them.
    let err = outcome(&issue_ls(|l| l.project = vec!["ops".into(), "cad".into()])).unwrap_err();
    assert!(err.contains("one --project"), "{err}");
}

#[test]
fn issue_ls_rejects_every_flag_the_route_cannot_apply() {
    type Cases = Vec<(&'static str, fn(&mut IssueLs))>;
    let cases: Cases = vec![
        ("--stage", |l| l.stage = vec!["build".into()]),
        ("--health", |l| l.health = vec!["on_track".into()]),
        ("--since", |l| l.since = Some("7d".into())),
        ("--until", |l| l.until = Some("now".into())),
        ("--ready", |l| l.ready = true),
        ("--blocked", |l| l.blocked = true),
        ("--at", |l| l.at = Some("HEAD~1".into())),
        ("--sort", |l| l.sort = Some("id".into())),
        ("--fields", |l| l.fields = vec!["id".into()]),
        ("--summary", |l| l.summary = true),
    ];
    for (flag, over) in cases {
        let err = outcome(&issue_ls(over)).unwrap_err();
        assert!(err.contains(flag), "{flag}: {err}");
    }
}

#[test]
fn issue_show_and_history_keep_their_id_limit_contract() {
    let (verb, args) = outcome(&Commands::Issue {
        action: IssueAction::Show {
            id: "CAD-1".into(),
            json: false,
        },
    })
    .unwrap();
    assert_eq!(verb, "issue_show");
    assert_eq!(args, json!({"id": "CAD-1"}));

    let (verb, args) = outcome(&Commands::Issue {
        action: IssueAction::Bundle {
            id: "CAD-1".into(),
            profile: None,
            json: false,
        },
    })
    .unwrap();
    assert_eq!(verb, "issue_bundle");
    assert_eq!(args, json!({"id": "CAD-1"}));

    let (verb, args) = outcome(&Commands::Issue {
        action: IssueAction::Bundle {
            id: "CAD-1".into(),
            profile: Some("ap_test_1".into()),
            json: false,
        },
    })
    .unwrap();
    assert_eq!(verb, "issue_bundle");
    assert_eq!(args, json!({"id": "CAD-1", "profile_id": "ap_test_1"}));

    let (verb, args) = outcome(&Commands::Issue {
        action: IssueAction::Log {
            id: "CAD-1".into(),
            limit: 50,
        },
    })
    .unwrap();
    assert_eq!(verb, "issue_history");
    assert_eq!(args, json!({"id": "CAD-1"}));
    let (_, args) = outcome(&Commands::Issue {
        action: IssueAction::Log {
            id: "CAD-1".into(),
            limit: 10,
        },
    })
    .unwrap();
    assert_eq!(args, json!({"id": "CAD-1", "limit": 10}));
}

#[test]
fn ticket_message_verbs_send_exactly_what_the_tenant_reads() {
    let say = |from: Option<&str>| {
        outcome(&Commands::Issue {
            action: IssueAction::Say {
                id: "CAD-1".into(),
                to: "developer".into(),
                from: from.map(Into::into),
                message: "tm-1".into(),
                text: Some("REVISE: head moved".into()),
                file: None,
            },
        })
        .unwrap()
    };
    let (verb, args) = say(Some("reviewer"));
    assert_eq!(verb, "issue_message_send");
    assert_eq!(
        args,
        json!({
            "id": "CAD-1",
            "to": "developer",
            "from": "reviewer",
            "message": "tm-1",
            "text": "REVISE: head moved",
        })
    );
    // Unset options are absent, not null: the tenant's argument check is exact.
    assert!(say(None).1.get("from").is_none());

    let messages = |to: Option<&str>, after: Option<u64>| {
        outcome(&Commands::Issue {
            action: IssueAction::Messages {
                id: "CAD-1".into(),
                to: to.map(Into::into),
                after,
            },
        })
        .unwrap()
    };
    assert_eq!(
        messages(None, None),
        ("issue_messages", json!({"id": "CAD-1"}))
    );
    assert_eq!(
        messages(Some("developer"), Some(7)).1,
        json!({"id": "CAD-1", "to": "developer", "after": 7})
    );

    let (verb, args) = outcome(&Commands::Issue {
        action: IssueAction::MessagesRead {
            id: "CAD-1".into(),
            role: "developer".into(),
            through: 7,
        },
    })
    .unwrap();
    assert_eq!(verb, "issue_messages_read");
    assert_eq!(
        args,
        json!({"id": "CAD-1", "role": "developer", "through": 7})
    );
}

#[test]
fn ticket_message_verbs_refuse_a_bad_value_before_the_wire() {
    let say = |to: &str, from: Option<&str>, message: &str, text: &str| {
        outcome(&Commands::Issue {
            action: IssueAction::Say {
                id: "CAD-1".into(),
                to: to.into(),
                from: from.map(Into::into),
                message: message.into(),
                text: Some(text.into()),
                file: None,
            },
        })
    };
    assert!(say(&"r".repeat(32), None, &"m".repeat(64), &"x".repeat(16_000)).is_ok());
    for bad in [
        say("Not A Role", None, "tm-1", "hi"),
        say("-dev", None, "tm-1", "hi"),
        say("", None, "tm-1", "hi"),
        say(&"r".repeat(33), None, "tm-1", "hi"),
        say("developer", Some("Not A Role"), "tm-1", "hi"),
        say("developer", None, "sys-reserved", "hi"),
        say("developer", None, "-leading", "hi"),
        say("developer", None, &"m".repeat(65), "hi"),
        say("developer", None, "tm-1", "   "),
        say("developer", None, "tm-1", &"x".repeat(16_001)),
    ] {
        assert!(bad.unwrap_err().contains("nothing was sent"));
    }
    let too_big = 1u64 << 53;
    assert!(outcome(&Commands::Issue {
        action: IssueAction::Messages {
            id: "CAD-1".into(),
            to: None,
            after: Some(too_big),
        },
    })
    .is_err());
    assert!(outcome(&Commands::Issue {
        action: IssueAction::MessagesRead {
            id: "CAD-1".into(),
            role: "developer".into(),
            through: too_big,
        },
    })
    .is_err());
}

// CAD-2083 acceptance, written from the ticket by the reviewer: real argv,
// the real verb map, and the tenant's own grammar (`TICKET_ROLE`,
// `TICKET_MESSAGE_ID`, `TICKET_MESSAGE_BODY_MAX`, `Number.isSafeInteger`).
fn cad2083_argv(args: &[String]) -> std::result::Result<(&'static str, Value), String> {
    use clap::Parser;
    let mut argv = vec!["cadence".to_string(), "--org".into(), "acme".into()];
    argv.extend_from_slice(args);
    let cli = crate::cli::Cli::try_parse_from(argv).map_err(|e| e.to_string())?;
    outcome(&cli.command)
}

fn cad2083_say(to: &str, from: Option<&str>, message: &str, text: &str) -> Vec<String> {
    let mut args: Vec<String> = ["issue", "say", "CAD-1"].map(Into::into).to_vec();
    args.push(format!("--to={to}"));
    if let Some(from) = from {
        args.push(format!("--from={from}"));
    }
    args.push(format!("--message={message}"));
    args.push(format!("--text={text}"));
    args
}

#[test]
fn cad2083_argv_sends_exactly_the_keys_the_tenant_admits() {
    assert_eq!(
        cad2083_argv(&cad2083_say("developer", Some("reviewer"), "tm-1", "hi")).unwrap(),
        (
            "issue_message_send",
            json!({"id": "CAD-1", "to": "developer", "from": "reviewer",
                "message": "tm-1", "text": "hi"})
        )
    );
    // The tenant's `exactKeys` and role check refuse a null: unset is absent.
    assert_eq!(
        cad2083_argv(&cad2083_say("developer", None, "tm-1", "hi")).unwrap(),
        (
            "issue_message_send",
            json!({"id": "CAD-1", "to": "developer", "message": "tm-1", "text": "hi"})
        )
    );
    let argv =
        |args: &[&str]| cad2083_argv(&args.iter().map(ToString::to_string).collect::<Vec<_>>());
    assert_eq!(
        argv(&["issue", "messages", "CAD-1"]).unwrap(),
        ("issue_messages", json!({"id": "CAD-1"}))
    );
    assert_eq!(
        argv(&[
            "issue",
            "messages",
            "CAD-1",
            "--to",
            "developer",
            "--after",
            "0"
        ])
        .unwrap(),
        (
            "issue_messages",
            json!({"id": "CAD-1", "to": "developer", "after": 0})
        )
    );
    assert_eq!(
        argv(&[
            "issue",
            "messages-read",
            "CAD-1",
            "--role",
            "developer",
            "--through",
            "7"
        ])
        .unwrap(),
        (
            "issue_messages_read",
            json!({"id": "CAD-1", "role": "developer", "through": 7})
        )
    );
    // `--role` and `--through` are both required by the tenant.
    assert!(argv(&["issue", "messages-read", "CAD-1", "--role", "developer"]).is_err());
    assert!(argv(&["issue", "messages-read", "CAD-1", "--through", "7"]).is_err());
}

#[test]
fn cad2083_values_follow_the_tenant_grammar_before_the_wire() {
    let refused = |args: Vec<String>| {
        let err = cad2083_argv(&args).unwrap_err();
        assert!(err.contains("nothing was sent"), "{args:?}: {err}");
    };
    let long_role = "r".repeat(32);
    for good in ["a", "a-", "a1", long_role.as_str()] {
        cad2083_argv(&cad2083_say(good, Some(good), "tm-1", "hi")).unwrap();
    }
    let too_long_role = "r".repeat(33);
    for bad in [
        "",
        "-a",
        "1a",
        "A",
        "a_b",
        "é",
        "a\n",
        too_long_role.as_str(),
    ] {
        refused(cad2083_say(bad, None, "tm-1", "hi"));
        refused(cad2083_say("developer", Some(bad), "tm-1", "hi"));
    }
    let long_id = "m".repeat(64);
    for good in ["1", "a-", "0-0", "sys", "sysx-1", long_id.as_str()] {
        cad2083_argv(&cad2083_say("developer", None, good, "hi")).unwrap();
    }
    let too_long_id = "m".repeat(65);
    for bad in ["", "-a", "A", "a_b", "sys-1", "a\n", too_long_id.as_str()] {
        refused(cad2083_say("developer", None, bad, "hi"));
    }
    // The cap is UTF-8 bytes, not characters.
    cad2083_argv(&cad2083_say("developer", None, "tm-1", &"é".repeat(8_000))).unwrap();
    refused(cad2083_say(
        "developer",
        None,
        "tm-1",
        &format!("{}x", "é".repeat(8_000)),
    ));
    for blank in ["   ", " \n\t"] {
        refused(cad2083_say("developer", None, "tm-1", blank));
    }
    let seq = |flag: &str, value: &str| -> Vec<String> {
        let mut args: Vec<String> = match flag {
            "--after" => ["issue", "messages", "CAD-1"].map(Into::into).to_vec(),
            _ => ["issue", "messages-read", "CAD-1", "--role", "developer"]
                .map(Into::into)
                .to_vec(),
        };
        args.push(format!("{flag}={value}"));
        args
    };
    for flag in ["--after", "--through"] {
        cad2083_argv(&seq(flag, "9007199254740991")).unwrap();
        refused(seq(flag, "9007199254740992"));
        assert!(cad2083_argv(&seq(flag, "-1")).is_err());
    }
}

#[test]
fn hosted_review_workflow_uses_shared_wire_fixture() {
    use clap::Parser;
    // Vendored from agenticos-v2/packages/contracts/src/hosted-cadence-review-workflow.fixture.json.
    let fixture: Value = serde_json::from_str(include_str!(
        "../../../contracts/hosted-cadence-review-workflow.fixture.json"
    ))
    .unwrap();
    let target = fixture["calls"]["delivery_ship"]["target"]
        .as_str()
        .unwrap();
    let cases: Vec<(&str, Vec<&str>)> = vec![
        (
            "review_request",
            vec![
                "issue",
                "review",
                "request",
                "SALE-42",
                "--target",
                target,
                "--slot",
                "commercial",
                "--agent",
                "ap_commercial",
                "--text",
                "Check scope and terms.",
            ],
        ),
        ("review_claim", vec!["issue", "claim", "revjob_example"]),
        (
            "review_claim",
            vec![
                "issue",
                "claim",
                "revjob_example",
                "--harness",
                "omp",
                "--session-id",
                "omp-sess-1",
            ],
        ),
        (
            "review_submit",
            vec![
                "issue",
                "review",
                "submit",
                "revjob_example",
                "--decision",
                "pass",
                "--text",
                "Scope and terms checked.",
            ],
        ),
        (
            "delivery_ship",
            vec![
                "delivery",
                "ship",
                "SALE-42",
                "--target",
                target,
                "--override",
                "--reason",
                "Owner accepts the remaining review risk.",
            ],
        ),
    ];
    for (verb, args) in cases {
        let mut argv = vec!["cadence"];
        argv.extend(args);
        let parsed = crate::cli::Cli::try_parse_from(argv).unwrap();
        assert!(
            parsed.agent.is_none(),
            "recipient --agent must not select the caller"
        );
        let (actual, body) = outcome(&parsed.command).unwrap();
        assert_eq!(actual, verb);
        assert_eq!(body, fixture["calls"][verb]);
    }
}
#[test]
fn issue_review_diff_maps_to_the_scoped_read_verb() {
    let parse = |argv: &[&str]| {
        let mut full = vec!["cadence"];
        full.extend_from_slice(argv);
        crate::cli::Cli::try_parse_from(full).unwrap()
    };
    let parsed = parse(&[
        "issue",
        "review",
        "diff",
        "revjob_example",
        "--cursor",
        "2:40",
    ]);
    let (verb, args) = outcome(&parsed.command).unwrap();
    assert_eq!(verb, "review_diff");
    assert_eq!(
        args,
        json!({
            "version": "hosted-cadence-review-workflow.v1",
            "review_id": "revjob_example",
            "cursor": "2:40",
        })
    );
    // The first page carries no cursor at all.
    let first = parse(&["issue", "review", "diff", "revjob_example"]);
    let (_, body) = outcome(&first.command).unwrap();
    assert_eq!(
        body,
        json!({
            "version": "hosted-cadence-review-workflow.v1",
            "review_id": "revjob_example",
        })
    );
    // Oversized, malformed and zero-page cursors never cross the wire.
    let with_cursor = |cursor: &str| {
        let mut argv = vec!["issue", "review", "diff", "revjob_example", "--cursor"];
        argv.push(cursor);
        parse(&argv)
    };
    let long = "x".repeat(65);
    for cursor in [
        "abc",
        "0:0",
        "2:x",
        "02:0",
        "301:0",
        "2:1000000000",
        long.as_str(),
    ] {
        let refused = with_cursor(cursor);
        assert!(outcome(&refused.command).is_err(), "{cursor} was accepted");
    }
    // The largest cursor the reader can return is still accepted.
    let (_, body) = outcome(&with_cursor("300:999999999").command).unwrap();
    assert_eq!(body["cursor"], "300:999999999");
}
#[test]
fn hosted_review_workflow_refuses_invalid_shapes() {
    let args = |parts: &[&str]| {
        parts
            .iter()
            .map(|part| (*part).to_string())
            .collect::<Vec<_>>()
    };
    for parts in [
        vec![
            "issue",
            "review",
            "request",
            "SALE-42",
            "--slot",
            "commercial",
        ],
        vec!["issue", "review", "request", "SALE-42", "--text", "brief"],
        vec!["issue", "claim", "revjob_"],
        vec!["issue", "claim", "revjob_example", "--by", "someone"],
        vec![
            "issue",
            "review",
            "submit",
            "revjob_example",
            "--decision",
            "approve",
            "--text",
            "report",
        ],
        vec!["delivery", "ship", "SALE-42", "--target", "x", "--override"],
    ] {
        assert!(cad2083_argv(&args(&parts)).is_err());
    }
}

#[test]
fn issue_review_sends_the_digest_it_was_given_and_refuses_a_bad_one() {
    let digest = "7743ce348d9284d677a185f33295b92266cc435a5b5f775029b300066d26693a";
    let (verb, args) = outcome(&Commands::Issue {
        action: IssueAction::Review {
            action: None,
            id: Some("CAD-1".into()),
            artifact: Some("hosted:drafts.md".into()),
            digest: Some(digest.into()),
            decision: Some("pass".into()),
            text: Some("Uses only the supplied facts.".into()),
            file: None,
        },
    })
    .unwrap();
    assert_eq!(verb, "issue_review");
    assert_eq!(
        args,
        json!({
            "id": "CAD-1",
            "artifact": "hosted:drafts.md",
            "digest": digest,
            "decision": "pass",
            "text": "Uses only the supplied facts.",
        })
    );

    let bad = |action: IssueAction| outcome(&Commands::Issue { action }).unwrap_err();
    let review =
        |artifact: &str, digest: &str, decision: &str, text: Option<&str>| IssueAction::Review {
            action: None,
            id: Some("CAD-1".into()),
            artifact: Some(artifact.into()),
            digest: Some(digest.into()),
            decision: Some(decision.into()),
            text: text.map(str::to_string),
            file: None,
        };
    // A native basename, an uppercase or short digest, an unknown decision
    // and a missing body are refused before any request is built.
    assert!(bad(review("drafts.md", digest, "pass", Some("Supported.")))
        .contains("invalid artifact identifier"));
    assert!(bad(review(
        "hosted:drafts.md",
        &digest.to_uppercase(),
        "pass",
        Some("Supported.")
    ))
    .contains("lowercase hex sha256"));
    assert!(bad(review(
        "hosted:drafts.md",
        "abc",
        "pass",
        Some("Supported.")
    ))
    .contains("lowercase hex sha256"));
    assert!(bad(review(
        "hosted:drafts.md",
        digest,
        "approve",
        Some("Supported.")
    ))
    .contains("pass, revise or blocked"));
    assert!(bad(review("hosted:drafts.md", digest, "pass", None)).contains("one of -m or --file"));
}

#[test]
fn issue_request_review_dispatches_exact_binding_and_refuses_invalid_values() {
    let head = "0123456789abcdef0123456789abcdef01234567";
    let request = |project: &str, repo: &str, pr: u64, head: &str| Commands::Issue {
        action: IssueAction::RequestReview {
            id: "CAD-1".into(),
            project: project.into(),
            pr,
            head: head.into(),
            repo: Some(repo.into()),
        },
    };
    let (verb, args) = outcome(&request("cadence", "favcrm/cadence", 42, head)).unwrap();
    assert_eq!(verb, "review_assignments_write");
    assert_eq!(
        args,
        json!({
            "project": "cadence",
            "issue": "CAD-1",
            "repo": "favcrm/cadence",
            "pr": 42,
            "head": head,
            "action": "dispatch",
        })
    );
    let bad = |project, repo, pr, head| outcome(&request(project, repo, pr, head)).unwrap_err();
    let upper = head.to_uppercase();
    assert!(bad("cadence", "favcrm/cadence", 42, "abc").contains("--head"));
    assert!(bad("cadence", "favcrm/cadence", 42, &upper).contains("--head"));
    assert!(bad("cadence", "favcrm/cadence", 0, head).contains("--pr"));
    for project in ["", "-cadence", "cadence-", "Cadence"] {
        assert!(bad(project, "favcrm/cadence", 42, head).contains("--project"));
    }
    for repo in ["", "cadence", "owner/name/extra"] {
        assert!(bad("cadence", repo, 42, head).contains("--repo"));
    }
}

#[test]
fn message_read_keeps_its_window_contract() {
    let (verb, args) = outcome(&Commands::Message {
        action: MessageAction::Read {
            message: "m1".into(),
            offset: 0,
            limit: None,
        },
    })
    .unwrap();
    assert_eq!(verb, "message_read");
    assert_eq!(args, json!({"message": "m1"}));
    let (_, args) = outcome(&Commands::Message {
        action: MessageAction::Read {
            message: "m1".into(),
            offset: 40,
            limit: Some(2000),
        },
    })
    .unwrap();
    assert_eq!(args, json!({"message": "m1", "offset": 40, "limit": 2000}));
}

#[test]
fn inbox_is_peek_only_and_needs_an_alias() {
    let err = outcome(&inbox_cmd(Some("m"), false, None, 0, false, None, None)).unwrap_err();
    assert!(err.contains("--peek"), "{err}");
    let err = outcome(&inbox_cmd(None, true, None, 0, false, None, None)).unwrap_err();
    assert!(err.contains("alias"), "{err}");
    for command in [
        inbox_cmd(Some("m"), true, None, 0, true, None, None),
        inbox_cmd(
            Some("m"),
            true,
            None,
            0,
            false,
            None,
            Some(vec!["cat".into()]),
        ),
        inbox_cmd(Some("m"), true, None, 5, false, None, None),
    ] {
        assert!(outcome(&command).is_err());
    }
    let (verb, args) = outcome(&inbox_cmd(
        Some("m"),
        true,
        Some(7),
        0,
        false,
        Some("ops"),
        None,
    ))
    .unwrap();
    assert_eq!(verb, "message_inbox");
    assert_eq!(args, json!({"alias": "m", "after": 7, "reader": "ops"}));
}

#[test]
fn inbox_runner_knobs_refuse_even_under_peek() {
    for (flag, retry, timeout, failures) in [
        ("--exec-retry-ms", 2000, 120_000, 5),
        ("--exec-timeout-ms", 1000, 60_000, 5),
        ("--exec-max-failures", 1000, 120_000, 3),
    ] {
        let mut command = inbox_cmd(Some("m"), true, None, 0, false, None, None);
        let Commands::Inbox {
            exec_retry_ms,
            exec_timeout_ms,
            exec_max_failures,
            ..
        } = &mut command
        else {
            unreachable!()
        };
        *exec_retry_ms = retry;
        *exec_timeout_ms = timeout;
        *exec_max_failures = failures;
        let err = outcome(&command).unwrap_err();
        assert!(err.contains(flag), "{flag}: {err}");
    }
    let (verb, _) = outcome(&inbox_cmd(Some("m"), true, None, 0, false, None, None)).unwrap();
    assert_eq!(verb, "message_inbox");
}

#[allow(clippy::too_many_arguments)]
fn inbox_ack_cmd(
    alias: &str,
    seqs: Vec<i64>,
    through: Option<i64>,
    reader: Option<&str>,
    reset: bool,
) -> Commands {
    Commands::Inbox {
        alias: None,
        action: Some(InboxAction::Ack {
            alias: alias.into(),
            seqs,
            through,
            reader: reader.map(str::to_string),
            reset,
        }),
        peek: false,
        after: None,
        wait: 0,
        follow: false,
        reader: None,
        exec: None,
        exec_retry_ms: 1000,
        exec_timeout_ms: 120_000,
        exec_max_failures: 5,
    }
}

#[test]
fn inbox_ack_maps_to_message_ack_with_seqs_through_and_reader() {
    let (verb, args) =
        outcome(&inbox_ack_cmd("bookkeeper", vec![3, 5], None, None, false)).unwrap();
    assert_eq!(verb, "message_ack");
    assert_eq!(args, json!({"alias": "bookkeeper", "seqs": [3, 5]}));

    let (verb, args) = outcome(&inbox_ack_cmd(
        "bookkeeper",
        vec![],
        Some(10),
        Some("ops"),
        false,
    ))
    .unwrap();
    assert_eq!(verb, "message_ack");
    assert_eq!(
        args,
        json!({"alias": "bookkeeper", "through": 10, "reader": "ops"})
    );
}

#[test]
fn inbox_ack_refuses_reset_invalid_bounds_and_outer_flags() {
    let err = outcome(&inbox_ack_cmd("m", vec![], None, None, true)).unwrap_err();
    assert!(err.contains("--reset"), "{err}");

    for cmd in [
        inbox_ack_cmd("  ", vec![1], None, None, false),
        inbox_ack_cmd("m", vec![], None, None, false),
        inbox_ack_cmd("m", vec![0], None, None, false),
        inbox_ack_cmd("m", vec![-2], None, None, false),
        inbox_ack_cmd("m", (1..=101).collect(), None, None, false),
        inbox_ack_cmd("m", vec![], Some(0), None, false),
        inbox_ack_cmd("m", vec![1], None, Some("  "), false),
        inbox_ack_cmd("m", vec![1], None, Some(&"r".repeat(65)), false),
    ] {
        assert!(outcome(&cmd).is_err());
    }

    for mutate in [
        |c: &mut Commands| {
            let Commands::Inbox { follow, .. } = c else {
                unreachable!()
            };
            *follow = true;
        },
        |c: &mut Commands| {
            let Commands::Inbox { peek, .. } = c else {
                unreachable!()
            };
            *peek = true;
        },
        |c: &mut Commands| {
            let Commands::Inbox { exec, .. } = c else {
                unreachable!()
            };
            *exec = Some(vec!["cat".into()]);
        },
        |c: &mut Commands| {
            let Commands::Inbox { alias, .. } = c else {
                unreachable!()
            };
            *alias = Some("outer".into());
        },
    ] {
        let mut cmd = inbox_ack_cmd("m", vec![1], None, None, false);
        mutate(&mut cmd);
        assert!(outcome(&cmd).is_err());
    }
}

#[test]
fn remote_send_accepts_specialist_alias() {
    let cmd = Commands::Send {
        alias: Some("bookkeeper".into()),
        to: None,
        text: Some("Check bill #104".into()),
        file: None,
        message: Some("bk-msg-1".into()),
        reply_to: None,
        task: None,
        ready: false,
        force: false,
        nudge: false,
        steer: SteerArgs::default(),
        wait: None,
    };
    let (verb, args) = outcome(&cmd).unwrap();
    assert_eq!(verb, "message_send");
    assert_eq!(
        args,
        json!({"alias": "bookkeeper", "text": "Check bill #104", "message": "bk-msg-1"})
    );
}

#[test]
fn remote_project_new_and_ls_map_but_add_and_set_remote_stay_unmapped() {
    use cadence_agent::issue::cli::ProjectAction;
    let (verb, args) = outcome(&Commands::Project {
        action: ProjectCmd::New {
            key: "ops".into(),
            name: Some("Operations".into()),
            repo: None,
            prefix: Some("OPS".into()),
            goal: None,
            agents: vec![],
            issue: None,
            visibility: None,
            grants: vec![],
            preset: None,
            client: None,
            target_date: None,
            financials: None,
        },
    })
    .unwrap();
    assert_eq!(verb, "project_new");
    assert_eq!(
        args,
        json!({"key": "ops", "name": "Operations", "prefix": "OPS"})
    );

    // The name is the hosted registry's own field: a create without it
    // refuses, and the local repo/PROJECT.md flags never cross.
    let err = outcome(&Commands::Project {
        action: ProjectCmd::New {
            key: "ops".into(),
            name: None,
            repo: None,
            prefix: None,
            goal: None,
            agents: vec![],
            issue: None,
            visibility: None,
            grants: vec![],
            preset: None,
            client: None,
            target_date: None,
            financials: None,
        },
    })
    .unwrap_err();
    assert!(err.contains("--name"), "{err}");
    let err = outcome(&Commands::Project {
        action: ProjectCmd::New {
            key: "ops".into(),
            name: Some("Operations".into()),
            repo: Some(std::path::PathBuf::from("/tmp/ops")),
            prefix: None,
            goal: None,
            agents: vec![],
            issue: None,
            visibility: None,
            grants: vec![],
            preset: None,
            client: None,
            target_date: None,
            financials: None,
        },
    })
    .unwrap_err();
    assert!(err.contains("--repo"), "{err}");

    // CAD-1950: the hosted create contract carries no access policy, so
    // the policy flags refuse rather than being dropped; the policy is
    // set afterwards with `issue project policy`. The last case is the
    // one a value comparison missed: `workspace-visible` is the local
    // default, but naming it here is still a request this verb cannot
    // honour, so it refuses by presence.
    for (visibility, grants) in [
        (
            Some(cadence_agent::issue::cli::PolicyVisibility::Private),
            Vec::new(),
        ),
        (
            Some(cadence_agent::issue::cli::PolicyVisibility::WorkspaceVisible),
            vec!["users/alex".to_string()],
        ),
        (
            Some(cadence_agent::issue::cli::PolicyVisibility::WorkspaceVisible),
            Vec::new(),
        ),
    ] {
        let err = outcome(&Commands::Project {
            action: ProjectCmd::New {
                key: "ops".into(),
                name: Some("Operations".into()),
                repo: None,
                prefix: None,
                goal: None,
                agents: vec![],
                issue: None,
                visibility,
                grants,
                preset: None,
                client: None,
                target_date: None,
                financials: None,
            },
        })
        .unwrap_err();
        assert!(err.contains("issue project policy"), "{err}");
    }

    let (verb, args) = outcome(&Commands::Project {
        action: ProjectCmd::Ls {
            sort: None,
            limit: None,
            fields: vec![],
            archived: false,
            json: false,
        },
    })
    .unwrap();
    assert_eq!(verb, "project_ls");
    assert_eq!(args, json!({}));

    let err = outcome(&Commands::Project {
        action: ProjectCmd::Ls {
            sort: None,
            limit: Some(5),
            fields: vec![],
            archived: false,
            json: false,
        },
    })
    .unwrap_err();
    assert!(err.contains("--limit"), "{err}");

    let (verb, args) = outcome(&Commands::Issue {
        action: IssueAction::Project {
            action: ProjectAction::Ls {
                sort: None,
                limit: None,
                fields: vec![],
                archived: false,
                json: false,
            },
        },
    })
    .unwrap();
    assert_eq!(verb, "project_ls");
    assert_eq!(args, json!({}));

    let timeline = |kinds: Vec<String>, limit| {
        outcome(&Commands::Issue {
            action: IssueAction::Project {
                action: ProjectAction::Timeline {
                    key: "atlas".into(),
                    since: Some("2026-11-01".into()),
                    kinds,
                    open: true,
                    limit,
                    before: Some("cursor".into()),
                    json: false,
                },
            },
        })
    };
    let (verb, args) = timeline(vec!["status".into(), "review".into()], Some(20)).unwrap();
    assert_eq!(verb, "project_timeline");
    assert_eq!(
        args,
        json!({"project": "atlas", "limit": 20, "before": "cursor",
               "kinds": ["status", "review"], "since": "2026-11-01T00:00:00Z",
               "open_only": true})
    );
    assert!(timeline(vec!["decision".into()], None)
        .unwrap_err()
        .contains("--kind"));
    assert!(timeline(vec![], Some(101)).unwrap_err().contains("--limit"));
    let (_, args) = timeline(vec!["status".into(), "status".into()], None).unwrap();
    assert_eq!(args["kinds"], json!(["status"]));
    // A millisecond epoch is past year 9999: refused here, so the board's 400
    // for it can never be read as "this board is too old".
    let far = outcome(&Commands::Issue {
        action: IssueAction::Project {
            action: ProjectAction::Timeline {
                key: "atlas".into(),
                since: Some("1762819200000".into()),
                kinds: vec![],
                open: false,
                limit: None,
                before: None,
                json: false,
            },
        },
    });
    assert!(far.unwrap_err().contains("--since"));

    let err = outcome(&Commands::Issue {
        action: IssueAction::Project {
            action: ProjectAction::Ls {
                sort: Some("key".into()),
                limit: None,
                fields: vec![],
                archived: false,
                json: false,
            },
        },
    })
    .unwrap_err();
    assert!(err.contains("--sort"), "{err}");

    let add = outcome(&Commands::Issue {
        action: IssueAction::Project {
            action: ProjectAction::Add {
                key: "cadence".into(),
                prefix: "CAD".into(),
                repos: vec![],
                components: vec![],
                tags: vec![],
                owner: None,
            },
        },
    })
    .unwrap_err();
    assert!(add.contains("not available on a remote org"), "{add}");
    let set_remote = outcome(&Commands::Issue {
        action: IssueAction::Project {
            action: ProjectAction::SetRemote {
                key: "cadence".into(),
                from: "github.com/old/name".into(),
                to: "github.com/new/name".into(),
            },
        },
    })
    .unwrap_err();
    assert!(
        set_remote.contains("not available on a remote org"),
        "{set_remote}"
    );

    let policy_with_key = |key: &str, visibility, grants: Vec<String>, clear_grants| {
        outcome(&Commands::Issue {
            action: IssueAction::Project {
                action: ProjectAction::Policy {
                    key: key.into(),
                    visibility,
                    grants,
                    clear_grants,
                    json: false,
                },
            },
        })
    };
    let policy = |visibility, grants: Vec<String>, clear_grants| {
        policy_with_key("atlas", visibility, grants, clear_grants)
    };
    assert_eq!(
        policy(None, Vec::new(), false).unwrap(),
        ("project_policy_read", json!({"project": "atlas"}))
    );
    for err in [
        policy_with_key("../escape", None, Vec::new(), false).unwrap_err(),
        policy_with_key("ATLAS", None, Vec::new(), false).unwrap_err(),
        policy_with_key("", None, Vec::new(), false).unwrap_err(),
    ] {
        assert!(err.contains("nothing was sent"), "{err}");
    }
    let err = policy(None, vec!["users/alex".into()], false).unwrap_err();
    assert!(
        err.contains("--visibility") && err.contains("nothing was sent"),
        "{err}"
    );
    let err = policy(None, Vec::new(), true).unwrap_err();
    assert!(
        err.contains("--visibility") && err.contains("nothing was sent"),
        "{err}"
    );
    let err = policy(None, vec!["users/alex".into()], true).unwrap_err();
    assert!(
        err.contains("--visibility") && err.contains("nothing was sent"),
        "{err}"
    );
    let err = policy(
        Some(cadence_agent::issue::cli::PolicyVisibility::Private),
        Vec::new(),
        false,
    )
    .unwrap_err();
    assert!(
        err.contains("--clear-grants") && err.contains("nothing was sent"),
        "{err}"
    );
    for blank in ["", "   "] {
        let err = policy(
            Some(cadence_agent::issue::cli::PolicyVisibility::Private),
            vec![blank.into()],
            false,
        )
        .unwrap_err();
        assert!(
            err.contains("non-empty") && err.contains("nothing was sent"),
            "{err}"
        );
    }
    let err = policy(
        Some(cadence_agent::issue::cli::PolicyVisibility::Private),
        vec!["operator".into()],
        true,
    )
    .unwrap_err();
    assert!(
        err.contains("cannot be combined") && err.contains("nothing was sent"),
        "{err}"
    );
    let err = policy(
        Some(cadence_agent::issue::cli::PolicyVisibility::WorkspaceVisible),
        Vec::new(),
        true,
    )
    .unwrap_err();
    assert!(
        err.contains("--clear-grants") && err.contains("nothing was sent"),
        "{err}"
    );
    let err = policy(
        Some(cadence_agent::issue::cli::PolicyVisibility::WorkspaceVisible),
        vec!["users/alex".into()],
        true,
    )
    .unwrap_err();
    assert!(
        err.contains("cannot be combined") && err.contains("nothing was sent"),
        "{err}"
    );
    assert_eq!(
        policy(
            Some(cadence_agent::issue::cli::PolicyVisibility::Private),
            Vec::new(),
            true,
        )
        .unwrap(),
        (
            "project_policy",
            json!({"project": "atlas", "visibility": "private", "grants": []}),
        )
    );
    assert_eq!(
        policy(
            Some(cadence_agent::issue::cli::PolicyVisibility::Private),
            vec!["agents/ap_11111111-1111-4111-8111-111111111111".into()],
            false,
        )
        .unwrap(),
        (
            "project_policy",
            json!({
                "project": "atlas",
                "visibility": "private",
                "grants": ["agents/ap_11111111-1111-4111-8111-111111111111"],
            }),
        )
    );
    assert_eq!(
        policy(
            Some(cadence_agent::issue::cli::PolicyVisibility::WorkspaceVisible),
            Vec::new(),
            false,
        )
        .unwrap(),
        (
            "project_policy",
            json!({"project": "atlas", "visibility": "workspace-visible", "grants": []}),
        )
    );
    // End-to-end Clap argv parsing for CAD-2650 policy read, --json parity, and guarded writes.
    let argv =
        |parts: &[&str]| cad2083_argv(&parts.iter().map(ToString::to_string).collect::<Vec<_>>());
    assert_eq!(
        argv(&["issue", "project", "policy", "atlas"]).unwrap(),
        ("project_policy_read", json!({"project": "atlas"}))
    );
    assert_eq!(
        argv(&["issue", "project", "policy", "atlas", "--json"]).unwrap(),
        ("project_policy_read", json!({"project": "atlas"}))
    );
    assert_eq!(
        argv(&[
            "issue",
            "project",
            "policy",
            "atlas",
            "--visibility",
            "private",
            "--clear-grants",
        ])
        .unwrap(),
        (
            "project_policy",
            json!({"project": "atlas", "visibility": "private", "grants": []}),
        )
    );
    assert!(argv(&[
        "issue",
        "project",
        "policy",
        "atlas",
        "--visibility",
        "workspace-visible",
        "--clear-grants",
    ])
    .is_err());
}

/// CAD-1568: `cadence send`/`message send` become `message_send` with
/// exactly `alias`+`text`+`message`. `--message` is required: it is the
/// stable key a lost reply reconciles by and a safe resubmission dedupes
/// under. Every local-only surface is refused before a request exists.
fn send_cmd(f: impl FnOnce(&mut Commands)) -> Commands {
    let mut command = Commands::Send {
        alias: Some("master".into()),
        to: None,
        text: Some("please coordinate".into()),
        file: None,
        message: Some("cad1568-proof-1".into()),
        reply_to: None,
        task: None,
        ready: false,
        force: false,
        nudge: false,
        steer: SteerArgs::default(),
        wait: None,
    };
    f(&mut command);
    command
}

#[test]
fn remote_send_refuses_wait() {
    let with_wait = send_cmd(|c| {
        let Commands::Send { wait, .. } = c else {
            unreachable!()
        };
        *wait = Some(30);
    });
    let err = outcome(&with_wait).unwrap_err();
    assert!(err.to_string().contains("--wait"), "{err}");
}

#[test]
fn remote_send_requires_an_explicit_stable_message_id() {
    let missing_id = send_cmd(|c| {
        let Commands::Send { message, .. } = c else {
            unreachable!()
        };
        *message = None;
    });
    assert!(outcome(&missing_id).is_err());
    let reserved_id = send_cmd(|c| {
        let Commands::Send { message, .. } = c else {
            unreachable!()
        };
        *message = Some("sys-wake-9".into());
    });
    assert!(outcome(&reserved_id).is_err());
}

#[test]
fn remote_send_refuses_local_only_flags_before_any_request() {
    let cases: [fn(&mut Commands); 6] = [
        |c| {
            let Commands::Send { ready, .. } = c else {
                unreachable!()
            };
            *ready = true;
        },
        |c| {
            let Commands::Send { nudge, .. } = c else {
                unreachable!()
            };
            *nudge = true;
        },
        |c| {
            let Commands::Send { steer, .. } = c else {
                unreachable!()
            };
            steer.priority = Some("urgent".into());
        },
        |c| {
            let Commands::Send { steer, .. } = c else {
                unreachable!()
            };
            steer.supersedes = vec!["m1".into()];
        },
        |c| {
            let Commands::Send { reply_to, .. } = c else {
                unreachable!()
            };
            *reply_to = Some("pm".into());
        },
        |c| {
            let Commands::Send { task, .. } = c else {
                unreachable!()
            };
            *task = Some("j1-t1".into());
        },
    ];
    for mutate in cases {
        assert!(outcome(&send_cmd(mutate)).is_err());
    }
}

#[test]
fn remote_send_refuses_missing_or_empty_body() {
    let root = tempfile::tempdir().unwrap();
    let missing_file = send_cmd(|c| {
        let Commands::Send { text, file, .. } = c else {
            unreachable!()
        };
        *text = None;
        *file = Some(root.path().join("absent.md"));
    });
    assert!(outcome(&missing_file).is_err());
    let empty_text = send_cmd(|c| {
        let Commands::Send { text, .. } = c else {
            unreachable!()
        };
        *text = Some("   ".into());
    });
    assert!(outcome(&empty_text).is_err());
}

#[test]
fn remote_link_maps_to_the_board_verb_and_refuses_locally() {
    use cadence_agent::issue::cli::IssueAction;
    let link = |kind: &str, target: &str| Commands::Issue {
        action: IssueAction::Link {
            id: "CAD-16".into(),
            kind: kind.into(),
            target: target.into(),
        },
    };

    let (verb, args) = verb_for(&link("blocked_by", "CAD-9"), None).unwrap();
    assert_eq!(verb, "issue_link");
    assert_eq!(args.get("id").and_then(Value::as_str), Some("CAD-16"));
    assert_eq!(args.get("kind").and_then(Value::as_str), Some("blocked_by"));
    assert_eq!(args.get("target").and_then(Value::as_str), Some("CAD-9"));

    // Both refusals are knowable here, so neither reaches the wire.
    let unknown = verb_for(&link("cousin", "CAD-9"), None)
        .unwrap_err()
        .to_string();
    assert!(
        unknown.contains("blocked_by, relates, parent or duplicate_of"),
        "{unknown}"
    );
    assert!(unknown.contains("nothing was sent"), "{unknown}");

    // A value the board would refuse is refused here, never trimmed into a
    // different write: a trailing newline is not "repaired" to a valid kind.
    let padded_kind = verb_for(&link("relates\n", "CAD-9"), None)
        .unwrap_err()
        .to_string();
    assert!(padded_kind.contains("unknown link kind"), "{padded_kind}");

    let self_link = verb_for(&link("relates", "CAD-16"), None)
        .unwrap_err()
        .to_string();
    assert!(self_link.contains("cannot link itself"), "{self_link}");

    // The shared grammar bounds both ids, so a malformed one costs no request.
    for malformed in ["CAD-", "cad-16", "CAD-1234567890", "CAD-9\nX"] {
        let err = verb_for(&link("relates", malformed), None)
            .unwrap_err()
            .to_string();
        assert!(err.contains("invalid target id"), "{malformed}: {err}");
        assert!(err.contains("nothing was sent"), "{malformed}: {err}");
    }

    let unlink = Commands::Issue {
        action: IssueAction::Unlink {
            id: "CAD-16".into(),
            kind: "parent".into(),
            target: "CAD-9".into(),
        },
    };
    assert_eq!(verb_for(&unlink, None).unwrap().0, "issue_unlink");
}

#[test]
fn verbs_outside_the_read_allowlist_refuse() {
    let err = outcome(&Commands::Agent {
        action: AgentAction::Stop { alias: "w1".into() },
    })
    .unwrap_err();
    assert!(err.contains("not available on a remote org"), "{err}");
}

#[test]
fn a_scope_gap_refusal_names_the_login_flag_and_the_credential() {
    let caps = vec!["cli.read".to_string(), "cli.write".to_string()];
    let uncertain = Error::invalid(
        REMOTE_CREDENTIAL_UNCERTAIN,
        "the remote did not confirm why it refused the credential (uncertain, HTTP 401); \
         nothing was retried",
    );
    let hinted = scope_hint(
        uncertain,
        &caps,
        "audit.approve",
        "cadence login --audit-approve",
    )
    .to_string();
    assert!(
        hinted.contains("does not carry `audit.approve`"),
        "{hinted}"
    );
    assert!(hinted.contains("cadence login --audit-approve"), "{hinted}");
    assert!(hinted.contains("cli.read, cli.write"), "{hinted}");
    // A known cause replaces the uncertain-401 text; it never leads with it.
    assert!(!hinted.contains("uncertain"), "{hinted}");

    // A credential that carries the scope keeps the original message.
    let owned = vec!["audit.approve".to_string()];
    let plain = scope_hint(Error::rejected("boom"), &owned, "audit.approve", "unused").to_string();
    assert!(plain.contains("boom"), "{plain}");
    assert!(!plain.contains("does not carry"), "{plain}");

    // A different refusal is never rewritten.
    let ended = Error::rejected("the remote session ended (authentication, HTTP 401)");
    let kept = scope_hint(ended, &caps, "audit.approve", "unused").to_string();
    assert!(kept.contains("session ended"), "{kept}");
    assert!(!kept.contains("does not carry"), "{kept}");

    // Matching display text alone cannot turn another refusal into login advice.
    let lookalike = Error::rejected("did not confirm why it refused the credential");
    let kept = scope_hint(lookalike, &caps, "audit.approve", "unused").to_string();
    assert!(
        kept.contains("did not confirm why it refused the credential"),
        "{kept}"
    );
    assert!(!kept.contains("does not carry"), "{kept}");
}

#[test]
fn unavailable_commands_keep_the_hosted_context_and_hide_arguments() {
    for (argv, expected) in [
        (
            vec![
                "cadence",
                "issue",
                "edit",
                "CAD-1",
                "--unlink",
                "blocked_by:private-value",
            ],
            "`cadence issue edit`",
        ),
        (
            vec!["cadence", "wiki", "mkdir", "private-value"],
            "`cadence wiki mkdir`",
        ),
    ] {
        let matches = super::super::help::root_command(false)
            .try_get_matches_from(argv)
            .unwrap();
        let cli = <Cli as clap::FromArgMatches>::from_arg_matches(&matches).unwrap();
        let path = super::super::action_dispatch::command_path(&matches);
        let err = verb_for(&cli.command, path.as_deref()).unwrap_err();
        let message = err.to_string();
        assert_eq!(err.kind(), "rejected");
        assert!(message.contains(expected), "{message}");
        assert!(!message.contains("private-value"), "{message}");
        assert!(!message.contains("--org local"), "{message}");
        assert!(!message.contains("org switch"), "{message}");
        assert!(message.contains("nothing was sent"), "{message}");
        if expected == "`cadence wiki mkdir`" {
            assert!(message.contains("cadence commands --all"), "{message}");
        }
    }
}

// CAD-2127: `platform status` is a read that resolves the same request
// handle a `platform call` used — by `--request`, by `--job`, or by
// deriving the identical `pcli_<sha256>` key from `--tool` plus its
// input/query.
fn status_with(
    request: Option<&str>,
    job: Option<&str>,
    tool: Option<&str>,
    input: Option<&str>,
    query: Option<&str>,
) -> Commands {
    platform(PlatformAction::Status {
        request: request.map(str::to_string),
        job: job.map(str::to_string),
        tool: tool.map(str::to_string),
        input: input.map(str::to_string),
        query: query.map(str::to_string),
        connection: None,
    })
}

/// The mapped refusal for a command that must never build a request.
fn refusal(command: &Commands) -> Error {
    match verb_for(command, None) {
        Ok((verb, _)) => panic!("`{verb}` must refuse before any request is built"),
        Err(error) => error,
    }
}

#[test]
fn hosted_connections_map_to_owner_platform_calls() {
    let cases = [
        (
            ConnectionAction::Providers,
            json!({"operation": "connection_providers"}),
        ),
        (
            ConnectionAction::Ls,
            json!({"operation": "connection_list"}),
        ),
        (
            ConnectionAction::Revoke {
                connection_id: "con_synthetic".into(),
            },
            json!({
                "operation": "connection_revoke",
                "connectionId": "con_synthetic"
            }),
        ),
        (
            ConnectionAction::Sites {
                connection_id: "con_synthetic".into(),
            },
            json!({
                "operation": "connection_sites",
                "connectionId": "con_synthetic"
            }),
        ),
        (
            ConnectionAction::SelectSite {
                connection_id: "con_synthetic".into(),
                site_url: "sc-domain:example.test".into(),
            },
            json!({
                "operation": "connection_select_site",
                "connectionId": "con_synthetic",
                "body": {"siteUrl": "sc-domain:example.test"}
            }),
        ),
        (
            ConnectionAction::Assets {
                connection_id: "con_synthetic".into(),
            },
            json!({
                "operation": "connection_assets",
                "connectionId": "con_synthetic"
            }),
        ),
        (
            ConnectionAction::SelectAsset {
                connection_id: "con_synthetic".into(),
                value: "act_1234567890".into(),
            },
            json!({
                "operation": "connection_select_asset",
                "connectionId": "con_synthetic",
                "body": {"value": "act_1234567890"}
            }),
        ),
    ];
    for (action, expected) in cases {
        let (verb, args) = outcome(&Commands::Connection { action }).unwrap();
        assert_eq!(verb, "platform_call");
        assert_eq!(args, expected);
    }
}

#[test]
fn hosted_whatsapp_connections_map_strictly_and_require_human_owner() {
    use super::super::connection::{WhatsappAction, WhatsappProviderArg};
    for (action, expected, owner_verb) in [
        (
            WhatsappAction::Status {
                provider: WhatsappProviderArg::Linked,
            },
            json!({"operation": "whatsapp_status", "body": {"provider": "linked"}}),
            "connection whatsapp status",
        ),
        (
            WhatsappAction::Status {
                provider: WhatsappProviderArg::Official,
            },
            json!({"operation": "whatsapp_status", "body": {"provider": "official"}}),
            "connection whatsapp status",
        ),
        (
            WhatsappAction::Connect {
                provider: WhatsappProviderArg::Linked,
            },
            json!({"operation": "whatsapp_connect", "body": {"provider": "linked"}}),
            "connection whatsapp connect",
        ),
        (
            WhatsappAction::Start {
                provider: WhatsappProviderArg::Official,
            },
            json!({"operation": "whatsapp_start", "body": {"provider": "official"}}),
            "connection whatsapp start",
        ),
        (
            WhatsappAction::Stop {
                provider: WhatsappProviderArg::Linked,
            },
            json!({"operation": "whatsapp_stop", "body": {"provider": "linked"}}),
            "connection whatsapp stop",
        ),
        (
            WhatsappAction::Disconnect {
                provider: WhatsappProviderArg::Official,
                confirm: true,
            },
            json!({"operation": "whatsapp_disconnect", "body": {"provider": "official", "confirm": true}}),
            "connection whatsapp disconnect",
        ),
        (
            WhatsappAction::Rescope { request: None },
            json!({"operation": "whatsapp_rescope", "body": {"provider": "official"}}),
            "connection whatsapp rescope",
        ),
        (
            WhatsappAction::Rescope {
                request: Some("req_rescope_1".into()),
            },
            json!({"operation": "whatsapp_rescope", "body": {"provider": "official"}, "key": "req_rescope_1"}),
            "connection whatsapp rescope",
        ),
    ] {
        let cmd = Commands::Connection {
            action: ConnectionAction::Whatsapp { action },
        };
        assert_eq!(connection_owner_verb(&cmd), Some(owner_verb));
        let (verb, args) = outcome(&cmd).unwrap();
        assert_eq!(verb, "platform_call");
        assert_eq!(args, expected);
    }

    let err = outcome(&Commands::Connection {
        action: ConnectionAction::Whatsapp {
            action: WhatsappAction::Disconnect {
                provider: WhatsappProviderArg::Linked,
                confirm: false,
            },
        },
    })
    .unwrap_err();
    assert!(
        err.contains("--confirm"),
        "disconnect without --confirm must refuse: {err}"
    );

    for payload in [
        json!({"ok": true, "data": {"qr": "secret"}}),
        json!({"ok": true, "data": {"qrCode": "secret"}}),
        json!({"ok": true, "data": {"QRCode": "secret"}}),
        json!({"nested": [{"QR_SVG": "<svg/>"}]}),
        json!({"nested": [{"pairingQr": "raw"}]}),
        json!({"nested": [{"pairingQR": "raw"}]}),
        json!({"meta": {"qr-data": "raw"}}),
    ] {
        assert!(
            cadence_agent::remote_cli::contains_qr_key(&payload),
            "expected QR key detection for {payload}"
        );
    }
    for safe in [
        json!({"ok": true, "data": {"provider": "linked", "state": "pairing", "pairing_url": "https://example.test/account#linked"}}),
        json!({"ok": true, "data": {"query": "ok", "square": 1, "require": true, "displayPhoneNumber": "+85290001111"}}),
    ] {
        assert!(
            !cadence_agent::remote_cli::contains_qr_key(&safe),
            "unexpected false positive QR key detection for {safe}"
        );
    }

    let linked_status = cadence_agent::remote_cli::project_whatsapp_connection_answer(
        "whatsapp_status",
        &json!({"ok": true, "data": {
            "provider": "linked",
            "connected": true,
            "state": "connected",
            "extraInternalToken": "strip-me"
        }}),
    )
    .unwrap();
    assert_eq!(
        linked_status,
        json!({"ok": true, "data": {"provider": "linked", "connected": true, "state": "connected"}})
    );

    let official_status = cadence_agent::remote_cli::project_whatsapp_connection_answer(
        "whatsapp_status",
        &json!({"ok": true, "data": {
            "provider": "official",
            "connected": true,
            "enabled": true,
            "binding": {"status": "active", "workspaceName": "Acme", "favcrmToken": "secret"},
            "displayPhoneNumber": "+852 9000 1111",
            "verifiedName": "Acme Support",
            "webhook": {"subscribed": true, "status": "verified", "rawSecret": "strip"},
            "wabaId": "strip-me",
            "phoneNumberId": "strip-me"
        }}),
    )
    .unwrap();
    assert_eq!(
        official_status,
        json!({"ok": true, "data": {
            "provider": "official",
            "connected": true,
            "enabled": true,
            "binding": {"status": "active", "workspaceName": "Acme"},
            "displayPhoneNumber": "+852 9000 1111",
            "verifiedName": "Acme Support",
            "webhook": {"subscribed": true, "status": "verified"}
        }})
    );

    let connect_ok = cadence_agent::remote_cli::project_whatsapp_connection_answer(
        "whatsapp_connect",
        &json!({"ok": true, "data": {
            "provider": "linked",
            "action": "connect",
            "state": "pairing",
            "url": "https://alpha.board.example.test/apps/waba?waba=connection&mode=linked",
            "expiresAt": "2026-11-23T02:00:00Z",
            "extraRenamedSecret": "strip-me"
        }}),
    )
    .unwrap();
    assert_eq!(
        connect_ok,
        json!({"ok": true, "data": {
            "provider": "linked",
            "action": "connect",
            "state": "pairing",
            "url": "https://alpha.board.example.test/apps/waba?waba=connection&mode=linked",
            "expiresAt": "2026-11-23T02:00:00Z"
        }})
    );
    for bad_connect in [
        json!({"ok": true, "data": {"provider": "linked", "action": "connect", "url": "http://insecure.example.test"}}),
        json!({"ok": true, "data": {"provider": "linked", "action": "connect", "url": "data:text/plain,abc"}}),
        json!({"ok": true, "data": {"provider": "linked", "action": "connect", "url": "https://user:pass@example.test/"}}),
        json!({"ok": true, "data": {"provider": "linked", "action": "connect", "qr": "raw"}}),
        json!({"ok": true, "data": {"provider": "linked", "action": "connect", "qrCode": "raw"}}),
    ] {
        assert!(
            cadence_agent::remote_cli::project_whatsapp_connection_answer(
                "whatsapp_connect",
                &bad_connect
            )
            .is_none(),
            "expected refusal for {bad_connect}"
        );
    }
}

#[test]
fn hosted_platform_status_maps_a_request_handle_or_job_id_to_a_read() {
    let (verb, args) = outcome(&status_with(Some("cad2127-run-1"), None, None, None, None))
        .expect("a request handle is a complete status target");
    assert_eq!(verb, "platform_call");
    assert_eq!(args, json!({"operation": "status", "key": "cad2127-run-1"}));

    let (verb, args) = outcome(&status_with(None, Some("med_job-1"), None, None, None))
        .expect("a hosted media job id is a complete status target");
    assert_eq!(verb, "platform_call");
    assert_eq!(args, json!({"operation": "status", "jobId": "med_job-1"}));

    // Both targets may ride together; neither dispatches or polls.
    let (_, args) = outcome(&status_with(
        Some("cad2127-run-1"),
        Some("med_job-1"),
        None,
        None,
        None,
    ))
    .unwrap();
    assert_eq!(
        args,
        json!({"operation": "status", "key": "cad2127-run-1", "jobId": "med_job-1"})
    );
}

#[test]
fn hosted_platform_status_derives_exactly_the_call_key_from_tool_and_body() {
    // The status key must be the same replay handle the failed call used:
    // a derived key that differed would reconcile the wrong request.
    for (tool, input, query) in [
        ("generate_image", Some(r#"{"prompt": "synthetic"}"#), None),
        ("read_posts", None, Some(r#"{"handle": "first"}"#)),
        (
            "example_tool",
            Some(r#"{"prompt": "synthetic"}"#),
            Some(r#"{"resource": "first"}"#),
        ),
    ] {
        let (verb, call_args) =
            outcome(&call_with(tool, input, query, None)).expect("the call maps to a replay key");
        assert_eq!(verb, "platform_call");
        let call_key = call_args["key"]
            .as_str()
            .expect("a call carries its reply key")
            .to_owned();
        assert!(
            call_key.starts_with("pcli_"),
            "a derived handle is the sha256 replay key: {call_key}"
        );
        assert_eq!(call_key.len(), "pcli_".len() + 64, "{call_key}");

        let (verb, status_args) = outcome(&status_with(None, None, Some(tool), input, query))
            .expect("tool plus its input derives the same handle");
        assert_eq!(verb, "platform_call");
        assert_eq!(status_args["operation"], json!("status"));
        assert_eq!(status_args["key"], json!(call_key));
        assert_eq!(status_args["tool"], json!(tool));
        assert!(
            valid_platform_handle(&call_key),
            "the derived handle is the wire grammar: {call_key}"
        );
    }
}

#[test]
fn hosted_platform_status_refuses_bad_handles_jobs_and_missing_targets() {
    // Everything below is decided in `verb_for`, before any request exists.
    let bad_handles: Vec<String> = vec![
        String::new(),
        "bad handle".into(),
        "bad/handle".into(),
        "a".repeat(129),
    ];
    for handle in bad_handles {
        let error = refusal(&status_with(Some(handle.as_str()), None, None, None, None));
        assert_eq!(error.kind(), "rejected", "{handle:?}: {error}");
        let message = error.to_string();
        assert!(message.contains("1-128"), "{handle:?}: {message}");
    }

    let too_long = format!("med_{}", "a".repeat(81));
    for job in ["job-1", "med_", "med_bad/job", too_long.as_str()] {
        let error = refusal(&status_with(None, Some(job), None, None, None));
        assert_eq!(error.kind(), "rejected", "{job:?}: {error}");
        let message = error.to_string();
        assert!(message.contains("med_"), "{job:?}: {message}");
    }

    // No target at all.
    let error = refusal(&status_with(None, None, None, None, None));
    assert_eq!(error.kind(), "usage", "{error}");
    let message = error.to_string();
    assert!(message.contains("--request"), "{message}");
    assert!(message.contains("--job"), "{message}");

    // A tool with no request and no body/query cannot derive a handle.
    let error = refusal(&status_with(None, None, Some("generate_image"), None, None));
    assert_eq!(error.kind(), "usage", "{error}");
    let message = error.to_string();
    assert!(message.contains("--input"), "{message}");
    assert!(message.contains("--query"), "{message}");

    // Body/query without a tool cannot name the tool the key hashed.
    let error = refusal(&status_with(None, None, None, Some("{}"), None));
    assert_eq!(error.kind(), "usage", "{error}");
    let message = error.to_string();
    assert!(message.contains("--tool"), "{message}");
}

// CAD-2127 follow-up (independent security review): the hosted call echoes
// the tool name on the pre-call correlation line and puts it on the wire,
// so a name outside the slug grammar — notably one carrying a newline or
// control byte that could forge that line — is refused while the call is
// mapped, before any request or stderr correlation exists.
#[test]
fn hosted_platform_refuses_an_unsafe_tool_name_before_dispatch() {
    let too_long = format!("a{}", "a".repeat(128));
    for tool in [
        "GenerateImage",
        "generate image",
        "generate\nimage",
        "generate\rimage",
        "generate\u{1b}image",
        "-generate_image",
        ".generate_image",
        "generate/image",
        "genérate_image",
        "",
        too_long.as_str(),
    ] {
        let error = refusal(&call_with(tool, Some("{}"), None, None));
        assert_eq!(error.kind(), "rejected", "{tool:?}: {error}");
        let message = error.to_string();
        assert!(message.contains("a-z"), "{tool:?}: {message}");
        // The refusal is a fixed sentence: the rejected name cannot forge
        // a second line in the caller's terminal.
        assert!(!message.contains('\n'), "{tool:?}: {message:?}");
        assert!(!message.contains('\r'), "{tool:?}: {message:?}");
    }
    // The same guard accepts the declared slug, so it is a grammar check,
    // not a blanket refusal.
    assert!(outcome(&call_with("generate_image", Some("{}"), None, None)).is_ok());
}

#[test]
fn hosted_platform_artifact_maps_a_verified_ref_and_refuses_bad_ones() {
    let digest = "a".repeat(64);
    let reference = format!("med_job-1.{digest}");
    let (verb, args) = outcome(&platform(PlatformAction::Artifact {
        reference: reference.clone(),
        out: PathBuf::from("/tmp/cad2127-image.png"),
    }))
    .expect("a complete ref maps to the artifact read");
    assert_eq!(verb, "platform_call");
    assert_eq!(args, json!({"operation": "artifact", "ref": reference}));

    // A ref without a job id, a short/upper-case digest, or a non-hex
    // digest cannot name a retained artifact, so it refuses locally.
    for bad in [
        "med_job-1".to_string(),
        format!("job-1.{digest}"),
        format!("med_.{digest}"),
        format!("med_job-1.{}", "a".repeat(63)),
        format!("med_job-1.{}", "A".repeat(64)),
        format!("med_job-1.{}", "z".repeat(64)),
    ] {
        let error = refusal(&platform(PlatformAction::Artifact {
            reference: bad.clone(),
            out: PathBuf::from("/tmp/cad2127-image.png"),
        }));
        assert_eq!(error.kind(), "rejected", "{bad}: {error}");
        let message = error.to_string();
        assert!(message.contains("med_<job-id>"), "{bad}: {message}");
    }
}

fn artifact_ref_for(bytes: &[u8]) -> (String, String) {
    use sha2::{Digest, Sha256};
    let digest: String = Sha256::digest(bytes)
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect();
    (format!("med_job1.{digest}"), digest)
}

fn artifact_page(
    reference: &str,
    job_id: &str,
    digest: &str,
    mime: &str,
    offset: u64,
    total: u64,
    chunk: &[u8],
) -> Value {
    use base64::Engine;
    json!({
        "ok": true,
        "data": {
            "ref": reference,
            "jobId": job_id,
            "digest": digest,
            "mime": mime,
            "offset": offset,
            "total": total,
            "bytes": chunk.len(),
            "content_base64": base64::engine::general_purpose::STANDARD.encode(chunk),
        },
    })
}

fn run_artifact_pages(
    reference: &str,
    out: &std::path::Path,
    pages: Vec<std::result::Result<Value, String>>,
) -> (Result<Value>, usize) {
    let served = std::cell::Cell::new(0usize);
    let mut pages = pages.into_iter();
    let result = collect_platform_artifact(reference, out, |_offset| {
        served.set(served.get() + 1);
        match pages.next() {
            Some(Ok(page)) => Ok(page),
            Some(Err(message)) => Err(Error::rejected(message)),
            None => Err(Error::rejected(
                "the download asked for a page it should not need",
            )),
        }
    });
    (result, served.get())
}

// CAD-2127: a multi-page artifact is spooled, checked page by page and in
// full, and only then created at the destination.
#[test]
fn a_multi_page_artifact_is_verified_before_the_destination_is_created() {
    let bytes = b"\x89PNG\r\n\x1a\nsynthetic-provider-image-bytes";
    let (reference, digest) = artifact_ref_for(bytes);
    let total = bytes.len() as u64;
    let split = 8usize; // page one keeps the PNG signature intact
    let dir = tempfile::tempdir().unwrap();
    let out = dir.path().join("image.png");
    let mut fetched = Vec::new();
    let mut existed_during_fetch = false;
    let receipt = collect_platform_artifact(&reference, &out, |offset| {
        fetched.push(offset);
        existed_during_fetch |= out.exists();
        let chunk = if offset == 0 {
            &bytes[..split]
        } else {
            &bytes[split..]
        };
        Ok(artifact_page(
            &reference,
            "med_job1",
            &digest,
            "image/png",
            offset,
            total,
            chunk,
        ))
    })
    .expect("a verified two-page artifact is written");
    assert_eq!(fetched, vec![0, split as u64], "pages are contiguous");
    assert!(
        !existed_during_fetch,
        "the destination must not exist before the full digest check"
    );
    assert_eq!(receipt["ref"].as_str(), Some(reference.as_str()));
    assert_eq!(receipt["jobId"], json!("med_job1"));
    assert_eq!(receipt["digest"].as_str(), Some(digest.as_str()));
    assert_eq!(receipt["mime"], json!("image/png"));
    assert_eq!(receipt["bytes"], json!(total));
    assert_eq!(
        receipt["written"].as_str(),
        Some(out.to_str().unwrap()),
        "the receipt names the created file"
    );
    assert_eq!(std::fs::read(&out).unwrap(), bytes.as_slice());
    use std::os::unix::fs::PermissionsExt;
    let mode = std::fs::metadata(&out).unwrap().permissions().mode() & 0o777;
    assert_eq!(mode, 0o600, "a retained artifact stays private");
}

#[test]
fn a_large_video_artifact_is_verified_before_the_destination_is_created() {
    let bytes = vec![0x56; 10 * 1024 * 1024 + 1];
    let (reference, digest) = artifact_ref_for(&bytes);
    let dir = tempfile::tempdir().unwrap();
    let out = dir.path().join("video.mp4");
    let receipt = collect_platform_artifact(&reference, &out, |offset| {
        assert!(
            !out.exists(),
            "unverified video must not reach the destination"
        );
        let start = offset as usize;
        let end = (start + 1024 * 1024).min(bytes.len());
        Ok(artifact_page(
            &reference,
            "med_job1",
            &digest,
            "video/mp4",
            offset,
            bytes.len() as u64,
            &bytes[start..end],
        ))
    })
    .expect("a verified video above the image limit is written");
    assert_eq!(receipt["mime"], json!("video/mp4"));
    assert_eq!(receipt["bytes"], json!(bytes.len()));
    assert_eq!(std::fs::read(&out).unwrap(), bytes);
}

#[test]
fn a_tampered_video_leaves_no_destination() {
    let bytes = b"synthetic-webm";
    let (reference, digest) = artifact_ref_for(bytes);
    let dir = tempfile::tempdir().unwrap();
    let good = dir.path().join("verified.webm");
    let (verified, _) = run_artifact_pages(
        &reference,
        &good,
        vec![Ok(artifact_page(
            &reference,
            "med_job1",
            &digest,
            "video/webm",
            0,
            bytes.len() as u64,
            bytes,
        ))],
    );
    assert!(verified.is_ok());
    assert_eq!(std::fs::read(&good).unwrap(), bytes);
    let out = dir.path().join("video.webm");
    let (result, _) = run_artifact_pages(
        &reference,
        &out,
        vec![Ok(artifact_page(
            &reference,
            "med_job1",
            &digest,
            "video/webm",
            0,
            bytes.len() as u64,
            b"tampered-webm!",
        ))],
    );
    assert!(result.is_err());
    assert!(!out.exists());
}

#[test]
fn an_existing_destination_is_refused_before_any_page_is_fetched() {
    let bytes = b"\x89PNG\r\n\x1a\nsynthetic-provider-image-bytes";
    let (reference, digest) = artifact_ref_for(bytes);
    let split = 8usize;
    let dir = tempfile::tempdir().unwrap();
    let out = dir.path().join("image.png");
    std::fs::write(&out, b"keep me").unwrap();
    let (result, served) = run_artifact_pages(
        &reference,
        &out,
        vec![Ok(artifact_page(
            &reference,
            "med_job1",
            &digest,
            "image/png",
            0,
            bytes.len() as u64,
            &bytes[..split],
        ))],
    );
    let error = result.expect_err("an existing file must never be adopted");
    assert_eq!(error.kind(), "rejected", "{error}");
    assert!(error.to_string().contains("already exists"), "{error}");
    assert_eq!(served, 0, "no page may be fetched for an existing file");
    assert_eq!(std::fs::read(&out).unwrap(), b"keep me".as_slice());
}

#[test]
fn a_destination_created_during_download_is_not_replaced() {
    let bytes = b"synthetic-video";
    let (reference, digest) = artifact_ref_for(bytes);
    let dir = tempfile::tempdir().unwrap();
    let out = dir.path().join("video.mp4");
    let result = collect_platform_artifact(&reference, &out, |offset| {
        std::fs::write(&out, b"other writer").unwrap();
        Ok(artifact_page(
            &reference,
            "med_job1",
            &digest,
            "video/mp4",
            offset,
            bytes.len() as u64,
            bytes,
        ))
    });
    assert!(result.is_err());
    assert_eq!(std::fs::read(&out).unwrap(), b"other writer");
    assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 1);
}

#[test]
fn a_replaced_destination_directory_is_not_reported_as_success() {
    let bytes = b"synthetic-video";
    let (reference, digest) = artifact_ref_for(bytes);
    let dir = tempfile::tempdir().unwrap();
    let parent = dir.path().join("destination");
    let moved = dir.path().join("moved-destination");
    std::fs::create_dir(&parent).unwrap();
    let out = parent.join("video.mp4");
    let result = collect_platform_artifact(&reference, &out, |offset| {
        std::fs::rename(&parent, &moved).unwrap();
        std::fs::create_dir(&parent).unwrap();
        Ok(artifact_page(
            &reference,
            "med_job1",
            &digest,
            "video/mp4",
            offset,
            bytes.len() as u64,
            bytes,
        ))
    });
    assert!(
        result.is_err(),
        "the reported path no longer names the pinned directory"
    );
    assert!(!out.exists());
}

#[test]
fn a_substituted_spool_cannot_publish_unverified_bytes() {
    let bytes = b"synthetic-video";
    let (reference, digest) = artifact_ref_for(bytes);
    let dir = tempfile::tempdir().unwrap();
    let out = dir.path().join("video.mp4");
    let result = collect_platform_artifact(&reference, &out, |offset| {
        let stage = std::fs::read_dir(dir.path())
            .unwrap()
            .map(|entry| entry.unwrap().path())
            .find(|path| {
                path.file_name()
                    .unwrap()
                    .to_string_lossy()
                    .starts_with(".cadence-media-artifact-")
            })
            .expect("the download is staged before fetching");
        let is_dir = stage.is_dir();
        std::fs::rename(&stage, dir.path().join("moved-stage")).unwrap();
        if is_dir {
            std::fs::create_dir(&stage).unwrap();
            std::fs::write(stage.join("artifact"), b"substituted").unwrap();
        } else {
            std::fs::write(&stage, b"substituted").unwrap();
        }
        Ok(artifact_page(
            &reference,
            "med_job1",
            &digest,
            "video/mp4",
            offset,
            bytes.len() as u64,
            bytes,
        ))
    });
    if result.is_ok() {
        assert_eq!(std::fs::read(&out).unwrap(), bytes);
    } else {
        assert!(!out.exists(), "a refused download must not publish a file");
    }
}

#[test]
fn an_unverified_artifact_page_leaves_no_partial_file() {
    let bytes = b"\x89PNG\r\n\x1a\nsynthetic-provider-image-bytes";
    let (reference, digest) = artifact_ref_for(bytes);
    let total = bytes.len() as u64;
    let split = 8usize;
    let first = || {
        artifact_page(
            &reference,
            "med_job1",
            &digest,
            "image/png",
            0,
            total,
            &bytes[..split],
        )
    };
    let second = |offset, total, chunk: &[u8]| {
        artifact_page(
            &reference,
            "med_job1",
            &digest,
            "image/png",
            offset,
            total,
            chunk,
        )
    };
    let (other_reference, other_digest) = artifact_ref_for(b"not the served bytes");

    let cases: Vec<(&str, Vec<std::result::Result<Value, String>>)> = vec![
        (
            "a foreign ref",
            vec![
                Ok(first()),
                Ok(artifact_page(
                    &format!("med_other.{digest}"),
                    "med_job1",
                    &digest,
                    "image/png",
                    split as u64,
                    total,
                    &bytes[split..],
                )),
            ],
        ),
        (
            "a foreign job id",
            vec![
                Ok(first()),
                Ok(artifact_page(
                    &reference,
                    "med_job2",
                    &digest,
                    "image/png",
                    split as u64,
                    total,
                    &bytes[split..],
                )),
            ],
        ),
        (
            "a foreign digest",
            vec![
                Ok(first()),
                Ok(artifact_page(
                    &reference,
                    "med_job1",
                    &"0".repeat(64),
                    "image/png",
                    split as u64,
                    total,
                    &bytes[split..],
                )),
            ],
        ),
        (
            "a non-contiguous offset",
            vec![
                Ok(first()),
                Ok(second(split as u64 + 1, total, &bytes[split..])),
            ],
        ),
        (
            "a changed total",
            vec![
                Ok(first()),
                Ok(second(split as u64, total + 1, &bytes[split..])),
            ],
        ),
        (
            "a changed mime",
            vec![
                Ok(first()),
                Ok(artifact_page(
                    &reference,
                    "med_job1",
                    &digest,
                    "image/jpeg",
                    split as u64,
                    total,
                    &bytes[split..],
                )),
            ],
        ),
        (
            "a digest that does not match the bytes",
            vec![
                Ok(artifact_page(
                    &other_reference,
                    "med_job1",
                    &other_digest,
                    "image/png",
                    0,
                    total,
                    &bytes[..split],
                )),
                Ok(artifact_page(
                    &other_reference,
                    "med_job1",
                    &other_digest,
                    "image/png",
                    split as u64,
                    total,
                    &bytes[split..],
                )),
            ],
        ),
        (
            "a later page fetch error",
            vec![Ok(first()), Err("the second page never arrived".into())],
        ),
    ];

    for (label, pages) in cases {
        let dir = tempfile::tempdir().unwrap();
        let out = dir.path().join("image.png");
        let (result, served) = run_artifact_pages(&reference, &out, pages);
        let error = result.unwrap_err();
        assert_eq!(error.kind(), "rejected", "{label}: {error}");
        assert!(
            !out.exists(),
            "{label}: a refused download must leave no file at {}",
            out.display()
        );
        assert!(served >= 1, "{label}: no page was fetched");
        assert!(
            std::fs::read_dir(dir.path()).unwrap().next().is_none(),
            "{label}: the destination directory must stay empty"
        );
    }

    // A total of zero or beyond the supported bound cannot be a real
    // artifact, so it is refused before the destination is created.
    for (total, mime) in [
        (0u64, "image/png"),
        (PLATFORM_MEDIA_ARTIFACT_MAX_BYTES + 1, "image/png"),
        (PLATFORM_VIDEO_ARTIFACT_MAX_BYTES + 1, "video/mp4"),
    ] {
        let dir = tempfile::tempdir().unwrap();
        let out = dir.path().join("image.png");
        let (result, _) = run_artifact_pages(
            &reference,
            &out,
            vec![Ok(artifact_page(
                &reference,
                "med_job1",
                &digest,
                mime,
                0,
                total,
                &bytes[..split],
            ))],
        );
        let error = result.expect_err("an impossible total must refuse");
        assert_eq!(error.kind(), "rejected", "{total}: {error}");
        assert!(!out.exists(), "{total}: {error}");
    }
}

#[test]
fn remote_channel_commands_map_validate_and_mint_client_id() {
    let (verb, args) = outcome(&Commands::Channel {
        action: ChannelAction::Ls,
    })
    .unwrap();
    assert_eq!(verb, "channel_list");
    assert_eq!(args, json!({}));

    let (verb, args) = outcome(&Commands::Channel {
        action: ChannelAction::Read {
            room: " room-1 ".into(),
            before: Some("cur-9".into()),
            limit: Some(25),
        },
    })
    .unwrap();
    assert_eq!(verb, "channel_read");
    assert_eq!(
        args,
        json!({"room": "room-1", "before": "cur-9", "limit": 25})
    );

    let (verb, args) = outcome(&Commands::Channel {
        action: ChannelAction::Post {
            room: "room-1".into(),
            text: "Ship update".into(),
            client_id: Some("cid-1".into()),
        },
    })
    .unwrap();
    assert_eq!(verb, "channel_post");
    assert_eq!(
        args,
        json!({"room": "room-1", "body": "Ship update", "client_id": "cid-1"})
    );

    let (verb, auto_args) = outcome(&Commands::Channel {
        action: ChannelAction::Post {
            room: "room-1".into(),
            text: "Auto id".into(),
            client_id: None,
        },
    })
    .unwrap();
    assert_eq!(verb, "channel_post");
    let generated = auto_args["client_id"].as_str().unwrap();
    assert!(generated.starts_with("chn-"), "{generated}");
    assert!(generated.len() > 8 && generated.len() <= 128);

    for invalid in [
        Commands::Channel {
            action: ChannelAction::Read {
                room: "   ".into(),
                before: None,
                limit: None,
            },
        },
        Commands::Channel {
            action: ChannelAction::Read {
                room: "r".repeat(129),
                before: None,
                limit: None,
            },
        },
        Commands::Channel {
            action: ChannelAction::Read {
                room: "room-1".into(),
                before: Some("   ".into()),
                limit: None,
            },
        },
        Commands::Channel {
            action: ChannelAction::Read {
                room: "room-1".into(),
                before: None,
                limit: Some(0),
            },
        },
        Commands::Channel {
            action: ChannelAction::Read {
                room: "room-1".into(),
                before: None,
                limit: Some(101),
            },
        },
        Commands::Channel {
            action: ChannelAction::Post {
                room: "room-1".into(),
                text: "   ".into(),
                client_id: Some("cid-1".into()),
            },
        },
        Commands::Channel {
            action: ChannelAction::Post {
                room: "room-1".into(),
                text: "x".repeat(16_001),
                client_id: Some("cid-1".into()),
            },
        },
        Commands::Channel {
            action: ChannelAction::Post {
                room: "room-1".into(),
                text: "ok".into(),
                client_id: Some("bad\nid".into()),
            },
        },
    ] {
        assert!(outcome(&invalid).is_err());
    }

    let local_err = super::super::channel::run_local().unwrap_err().to_string();
    assert!(local_err.contains("--org"), "{local_err}");
    assert!(local_err.contains("cadence topic"), "{local_err}");
}
