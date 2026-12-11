use super::*;
use cadence_agent::issue::cli::IssueAction;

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
        mode: None,
        context_app: None,
    };
    let (verb, args) = outcome(&cmd).unwrap();
    assert_eq!(verb, "message_send");
    assert_eq!(
        args,
        json!({"alias": "bookkeeper", "text": "Check bill #104", "message": "bk-msg-1"})
    );
}

#[test]
fn remote_send_forwards_mode_and_context_app_and_refuses_bad_inputs() {
    let specialist = Commands::Send {
        alias: Some("growth-marketer".into()),
        to: None,
        text: Some("Draft campaign post".into()),
        file: None,
        message: Some("gm-stage-1".into()),
        reply_to: None,
        task: None,
        ready: false,
        force: false,
        nudge: false,
        steer: SteerArgs::default(),
        wait: None,
        mode: Some(RemoteSendMode::DraftStage),
        context_app: Some(" social-content ".into()),
    };
    let (verb, args) = outcome(&specialist).unwrap();
    assert_eq!(verb, "message_send");
    assert_eq!(
        args,
        json!({
            "alias": "growth-marketer",
            "text": "Draft campaign post",
            "message": "gm-stage-1",
            "mode": "draft_stage",
            "context_app": "social-content",
        })
    );

    let msg_send = Commands::Message {
        action: MessageAction::Send {
            alias: "growth-marketer".into(),
            text: Some("Audit".into()),
            file: None,
            message: Some("gm-ro-1".into()),
            reply_to: None,
            task: None,
            ready: false,
            force: false,
            nudge: false,
            steer: SteerArgs::default(),
            mode: Some(RemoteSendMode::ReadOnly),
            context_app: None,
        },
    };
    let (verb, args) = outcome(&msg_send).unwrap();
    assert_eq!(verb, "message_send");
    assert_eq!(
        args,
        json!({
            "alias": "growth-marketer",
            "text": "Audit",
            "message": "gm-ro-1",
            "mode": "read_only",
        })
    );

    // Master rejects both --mode and --context-app.
    let master_mode = send_cmd(|c| {
        let Commands::Send { mode, .. } = c else {
            unreachable!()
        };
        *mode = Some(RemoteSendMode::ReadOnly);
    });
    assert!(outcome(&master_mode).is_err());

    let master_app = send_cmd(|c| {
        let Commands::Send { context_app, .. } = c else {
            unreachable!()
        };
        *context_app = Some("social-content".into());
    });
    assert!(outcome(&master_app).is_err());

    // Empty, >128B, and control-char --context-app fail closed before sending.
    for bad in ["   ", &"a".repeat(129), "social\ncontent"] {
        let invalid = Commands::Send {
            alias: Some("growth-marketer".into()),
            to: None,
            text: Some("hi".into()),
            file: None,
            message: Some("gm-bad-app".into()),
            reply_to: None,
            task: None,
            ready: false,
            force: false,
            nudge: false,
            steer: SteerArgs::default(),
            wait: None,
            mode: Some(RemoteSendMode::DraftStage),
            context_app: Some(bad.into()),
        };
        assert!(
            outcome(&invalid).is_err(),
            "accepted bad context_app {bad:?}"
        );
    }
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
        mode: None,
        context_app: None,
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

    // Matching display text alone cannot turn another refusal into login advice.
    let lookalike = Error::rejected("did not confirm why it refused the credential");
    let kept = scope_hint(lookalike, &caps, "audit.approve", "unused").to_string();
    assert!(
        kept.contains("did not confirm why it refused the credential"),
        "{kept}"
    );
    assert!(!kept.contains("does not carry"), "{kept}");

    // A different refusal is never rewritten.
    let ended = Error::rejected("the remote session ended (authentication, HTTP 401)");
    let kept = scope_hint(ended, &caps, "audit.approve", "unused").to_string();
    assert!(kept.contains("session ended"), "{kept}");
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
        let matches = super::super::super::help::root_command(false)
            .try_get_matches_from(argv)
            .unwrap();
        let cli = <Cli as clap::FromArgMatches>::from_arg_matches(&matches).unwrap();
        let path = super::super::super::action_dispatch::command_path(&matches);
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
    use super::super::super::connection::{WhatsappAction, WhatsappProviderArg};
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

    let local_err = super::super::super::channel::run_local()
        .unwrap_err()
        .to_string();
    assert!(local_err.contains("--org"), "{local_err}");
    assert!(local_err.contains("cadence topic"), "{local_err}");
}
