use super::*;

/// CLI report filing also pings the asynchronous router. Exercise the
/// per-pass cap directly so partial fixture setup cannot create extra passes.
#[test]
fn report_router_caps_each_pass_and_retains_the_backlog() {
    use crate::daemon::ServeOptions;
    use crate::store::NewAgent;

    const REFLECTION: &str = "## Expected\ne\n## Evidence\nv\n## Cause\nc\n\
        ## Correction\nnone\n## Lesson\nnone\n## Next\nnone\n";
    let root = tempfile::tempdir().unwrap();
    let pm = issue::Pm::init(&root.path().join("pm")).unwrap();
    std::fs::create_dir_all(pm.dir.join("demo")).unwrap();
    std::fs::write(pm.dir.join("demo/project.yaml"), "key: demo\nprefix: D\n").unwrap();
    let yaml = pm.dir.join("pm.yaml");
    let mut config = std::fs::read_to_string(&yaml).unwrap();
    config.push_str("host:\n  question_escalate_after_secs: 0\n");
    std::fs::write(yaml, config).unwrap();
    let state = root.path().join("state");
    std::fs::create_dir_all(&state).unwrap();
    let opts = ServeOptions::default();
    opts.provider_env
        .set("CADENCE_PM_DIR", pm.dir.to_str().unwrap());
    let shared = Shared::new(&state, &opts).unwrap();
    // No serve/router/actor thread: report timestamps follow registration,
    // and the real store keeps each routed message available for inspection.
    shared
        .store
        .register_agent(&NewAgent {
            alias: ALIAS,
            provider: "fake",
            endpoint_kind: "fake",
            role: "worker",
            cwd: root.path().to_str().unwrap(),
            sandbox: "read-only",
            instructions: None,
            params: None,
            team_role: None,
            model_policy: None,
        })
        .unwrap();
    let new_issue = |title: &str| {
        issue::write::new_issue(
            &pm,
            root.path(),
            Some("demo"),
            title,
            None,
            None,
            &[],
            None,
            None,
            &[],
            None,
            None,
            "operator",
        )
        .unwrap()["id"]
            .as_str()
            .unwrap()
            .to_string()
    };
    let from_router = || {
        shared
            .store
            .messages(ALIAS)
            .unwrap()
            .iter()
            .filter(|message| message.source == "report")
            .count()
    };
    let question = new_issue("Pricing page");
    task_report::file(&pm,
        &format!("---\nagent: w1\noptions: [ship now, wait for legal]\nimpact: blocks the task\n---\n{REFLECTION}"),
        Some(&question), Some(task_report::Kind::Question), "w1",
    ).unwrap();
    assert_eq!(shared.route_reports().unwrap(), 1);
    assert_eq!(from_router(), 1);
    for n in 0..7 {
        let id = new_issue(&format!("Task {n}"));
        task_report::file(
            &pm,
            &format!("---\nagent: w1\n---\n{REFLECTION}"),
            Some(&id),
            Some(task_report::Kind::Done),
            "w1",
        )
        .unwrap();
    }
    assert_eq!(shared.route_reports().unwrap(), 5);
    assert_eq!(from_router(), 6, "one question + five reports");
    assert_eq!(shared.router_backlog.load(Ordering::SeqCst), 2);
    assert_eq!(shared.route_reports().unwrap(), 2);
    assert_eq!(from_router(), 8);
    assert_eq!(shared.router_backlog.load(Ordering::SeqCst), 0);
    assert_eq!(shared.route_reports().unwrap(), 0);
    assert_eq!(from_router(), 8, "later passes must not duplicate reports");
}

#[test]
fn identity_diagnostic_bounds_and_sanitizes_the_reason() {
    let error = Error::rejected(format!("failed\n\t{}", "é".repeat(300)));
    let mut output = Vec::new();
    record_master_identity_error(&mut output, 42, "identity", &error);
    let text = String::from_utf8(output).unwrap();
    assert!(text.starts_with("master identity unavailable: peer_pid=42 stage=identity reason="));
    assert_eq!(text.lines().count(), 1);
    assert!(!text.trim_end().chars().any(char::is_control));
    let (_, reason) = text.split_once("reason=").unwrap();
    assert_eq!(reason.trim_end().chars().count(), 256);
}

#[test]
fn identity_diagnostic_tolerates_an_unavailable_output() {
    struct Unavailable;
    impl std::io::Write for Unavailable {
        fn write(&mut self, _: &[u8]) -> std::io::Result<usize> {
            Err(std::io::Error::other("closed"))
        }
        fn flush(&mut self) -> std::io::Result<()> {
            Err(std::io::Error::other("closed"))
        }
    }
    record_master_identity_error(
        &mut Unavailable,
        42,
        "registration",
        &Error::rejected("read"),
    );
}

#[test]
fn preferred_reads_provider_model_effort_and_fallbacks() {
    let md = "---\nname: master\npreferred: {provider: claude, model: opus, effort: high}\n\
              fallbacks: [{provider: codex, model: gpt-5.5, effort: high}]\n---\n# x\n";
    let got = preferred(md);
    assert_eq!(got.len(), 2);
    assert_eq!(got[0].0, "claude");
    assert_eq!(got[0].1.as_deref(), Some("opus"));
    assert_eq!(got[1].0, "codex");
    assert!(preferred("no frontmatter").is_empty());
}

/// CAD-322 round 2 (I2): a bare `master start` resolves
/// `preferred.provider`, then `fallbacks`, then the daemon's first
/// accepted provider — an explicit `--provider` wins over all of it.
#[test]
fn resolve_provider_honours_preferred_then_falls_back() {
    let prefs = |md: &str| preferred(md);
    // preferred.provider is used when the daemon accepts it.
    let md = "---\npreferred: {provider: pi, model: k, effort: high}\n---\n";
    assert_eq!(resolve_provider(None, &prefs(md)), "pi");
    // An unusable preferred (not in PROVIDERS) skips to fallbacks,
    // then to the first accepted provider.
    let md =
        "---\npreferred: {provider: codex}\nfallbacks: [{provider: pi}, {provider: cursor}]\n---\n";
    assert_eq!(resolve_provider(None, &prefs(md)), "pi");
    let md = "---\npreferred: {provider: codex}\n---\n";
    assert_eq!(
        resolve_provider(None, &prefs(md)),
        master::PROVIDERS[0],
        "no usable configured provider → first accepted"
    );
    assert_eq!(resolve_provider(None, &prefs("no frontmatter")), "claude");
    // An explicit request wins over a different preferred provider.
    assert_eq!(
        resolve_provider(
            Some("claude"),
            &prefs("---\npreferred: {provider: pi}\n---\n")
        ),
        "claude"
    );
}

#[test]
fn clip_keeps_char_boundaries() {
    let s = "é".repeat(10);
    let c = clip(&s, 5);
    assert!(c.starts_with("éé"), "{c}");
    assert!(c.contains("truncated"));
    assert_eq!(clip("short", 10), "short");
}

/// Framed byte streams served in `serve.rs` before `dispatch_method`.
/// They are real methods, so an allowlist entry may name one, but they
/// never appear in the JSON dispatch match.
fn framed_stream_methods() -> Vec<String> {
    let src = include_str!("../serve.rs");
    let marker = "framed_method.as_deref() == Some(\"";
    let mut out = Vec::new();
    for line in src.lines() {
        let Some(start) = line.find(marker) else {
            continue;
        };
        let rest = &line[start + marker.len()..];
        let Some(end) = rest.find('"') else {
            continue;
        };
        out.push(rest[..end].to_string());
    }
    out
}

/// Review round 1, C2: the master policy is an allowlist over the
/// daemon's method table — every method of `Shared::dispatch` not
/// in [`MASTER_ALLOWED`] is refused, so a method added later is
/// refused by default; and nothing that acts for the operator,
/// messages an agent of its choosing or execs is on the list
/// (`answer_route` reaches only the author of the question the
/// master's own answer names, CAD-447).
#[test]
fn master_policy_allowlists_the_method_table() {
    let table = super::super::caller_rule::dispatch_methods();
    let streams = framed_stream_methods();
    // A parser that misses rustfmt-wrapped `| "next"` arms saw 417
    // of 450 methods, so a low floor let the completeness checks
    // below pass while skipping 33 methods. Keep the floor above that
    // result and below the real count.
    assert!(table.len() > 440, "method table parse: {}", table.len());
    assert!(
        streams.contains(&"app_media_inspect".to_string()),
        "retained image inspect must stay a framed stream"
    );
    for allowed in MASTER_ALLOWED {
        assert!(
            table.contains(&allowed.to_string()) || streams.contains(&allowed.to_string()),
            "{allowed} not a method"
        );
    }
    // `master_may_call` is exactly `MASTER_ALLOWED.contains`, so
    // comparing the two is a tautology that can never fail. What can
    // go wrong is the list naming something the daemon no longer
    // dispatches (checked above) or a reviewed refusal silently
    // becoming reachable (checked below).
    for never in [
        "shutdown",
        "agent_send",
        "agent_ask",
        "agent_stop",
        "thread_send",
        "conversation_list",
        "conversation_create",
        "plan_approve",
        "plan_reject",
        "slot_acquire",
        "slot_release",
        "slot_runner",
        "slot_launch",
        "agent_register",
        "agent_set",
        "agent_respond",
        "approval_record",
        "approval_record_shown",
        "approval_state",
        "approval_revoke_shown",
        "task_accept",
        "agent_file_write",
        "master_start",
        "master_models",
        "reports_changed",
        "memory_finalize",
        "model_defaults_set",
    ] {
        assert!(table.contains(&never.to_string()), "{never}");
        assert!(!master_may_call(never), "{never} must be refused");
    }
    assert!(!master_may_call("a_method_added_tomorrow"));
    // CAD-614: wiki reads and a text write are open; mutations
    // other than that write stay closed. The path ACL is separate.
    for open in [
        "wiki_ls",
        "wiki_read",
        "wiki_search",
        "wiki_history",
        "wiki_write",
    ] {
        assert!(master_may_call(open), "{open}");
    }
    for closed in ["wiki_mkdir", "wiki_mv", "wiki_rm", "wiki_put_blob"] {
        assert!(!master_may_call(closed), "{closed} must stay refused");
    }
}

/// CAD-1009: delivering the turn token to the master widens nothing.
/// The operator-only scoped verbs stay off its method allowlist, and
/// the `app_*` methods it holds are exactly the assistant set — an
/// allowlist, so a new verb must be named here to be reachable.
#[test]
fn delivered_turn_token_reaches_only_the_assistant_verbs() {
    for operator_only in [
        "app_record_csv_confirm",
        "app_record_csv_preview",
        "app_record_csv_import",
        "app_segment_save",
        "app_content_approve",
        "app_content_apply",
        "app_content_send",
        "app_audience_freeze",
        "app_campaign_freeze",
        "app_assistant_actions_operator",
        "app_assistant_operations",
        "app_assistant_operation_operator_show",
        "app_assistant_decision",
        "app_assistant_permissions",
        "app_assistant_permission_revoke",
        "app_assistant_permission_block",
    ] {
        assert!(!master_may_call(operator_only), "{operator_only}");
    }
    let mut held: Vec<&str> = MASTER_ALLOWED
        .iter()
        .copied()
        .filter(|m| m.starts_with("app_"))
        .collect();
    held.sort_unstable();
    assert_eq!(
        held,
        [
            "app_assistant_actions",
            "app_assistant_invoke",
            "app_assistant_operation_show",
            "app_content_assistant_draft",
            "app_content_assistant_proposal_show",
            "app_content_assistant_proposals",
            "app_media_inspect",
            "app_record_csv_assistant_import",
            "app_record_csv_assistant_preview",
            "app_segment_assistant_list",
            "app_segment_assistant_preview",
            "app_segment_assistant_save",
            "app_segment_assistant_show",
        ]
    );
}
