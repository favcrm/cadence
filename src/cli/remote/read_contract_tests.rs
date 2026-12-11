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

    let parsed = crate::cli::Cli::try_parse_from([
        "cadence",
        "issue",
        "claim",
        "revjob_example",
        "--harness",
        "omp",
        "--session-id",
        "omp-sess-1",
    ])
    .unwrap();
    assert!(
        parsed.agent.is_none(),
        "recipient --agent must not select the caller"
    );
    let (actual, body) = outcome(&parsed.command).unwrap();
    assert_eq!(actual, "review_claim");
    assert_eq!(
        body,
        json!({
            "version": fixture["version"],
            "review_id": "revjob_example",
            "harness": "omp",
            "session_id": "omp-sess-1",
        })
    );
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

mod tail;
