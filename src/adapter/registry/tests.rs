#[test]
fn placement_is_derived_from_the_pair() {
    assert_eq!(super::placement("devin", "cloud"), super::Placement::Cloud);
    assert_eq!(super::placement("pi", "managed"), super::Placement::Local);
    assert_eq!(
        super::placement("codex", "managed-ws"),
        super::Placement::Local
    );
    assert_eq!(super::placement("claude", "pty"), super::Placement::Local);
    assert_eq!(
        super::placement("inbox", super::INBOX),
        super::Placement::Queue
    );
    assert_eq!(super::placement("fake", "fake"), super::Placement::Local);
}
use super::*;

#[test]
fn exact_turn_steering_matrix_refuses_unverified_backends() {
    for (provider, kind, expected) in [
        ("codex", "managed", true),
        ("codex", "managed-ws", true),
        ("pi", "managed", true),
        ("claude", "managed", false),
        ("claude", "pty", false),
        ("devin", "cloud", false),
        ("fake", "fake", false),
    ] {
        assert_eq!(
            spec(provider, kind)
                .unwrap()
                .supports_native_turn_steering(),
            expected,
            "{provider}/{kind}"
        );
    }
}

#[test]
fn every_factory_pair_has_a_spec_and_back() {
    // Every (provider, kind) the factory constructs has a spec…
    for (provider, kind) in [
        ("codex", "managed"),
        ("codex", "managed-ws"),
        ("claude", "managed"),
        ("agy", "managed"),
        ("claude", "pty"),
        ("devin", "pty"),
        ("devin", "cloud"),
        ("cursor", "pty"),
        ("tui-stub", "pty"),
        ("fake", "fake"),
    ] {
        assert!(spec_opt(provider, kind).is_some(), "{provider}/{kind}");
        assert!(spec(provider, kind).is_ok(), "{provider}/{kind}");
    }
    // …and every actor-owning spec constructs through the factory —
    // the pair table and the match arms cannot drift apart.
    for s in SPECS.iter().filter(|s| s.has_actor) {
        assert!(spec(s.provider, s.endpoint_kind).is_ok());
    }
}

#[test]
fn a_reviewer_pane_is_refused_and_other_roles_keep_theirs() {
    for provider in ["devin", "cursor", "claude"] {
        for role in ["reviewer", "Reviewer", "code-reviewer"] {
            let message = refuse_reviewer_pane(provider, "pty", role)
                .unwrap_err()
                .to_string();
            assert!(
                message.contains("a reviewer does not run in a terminal pane"),
                "{message}"
            );
            assert!(message.contains("cadence join <pm> claude"), "{message}");
        }
        for role in ["worker", "pm"] {
            assert!(refuse_reviewer_pane(provider, "pty", role).is_ok());
        }
    }
    assert!(refuse_reviewer_pane("claude", "managed", "reviewer").is_ok());
    assert!(refuse_reviewer_pane("tui-stub", "pty", "reviewer").is_ok());
}

#[test]
fn fake_kind_is_provider_agnostic() {
    let s = spec_opt("devin", "fake").unwrap();
    assert_eq!(s.provider, "fake");
    assert!(s.has_actor);
}

#[test]
fn unknown_pairs_reject_with_supported_combos() {
    assert_eq!(
        spec("codex", "pty").unwrap_err().to_string(),
        "No pty adapter for provider 'codex' (implemented: claude, devin, cursor)"
    );
    assert_eq!(
        spec("devin", "managed").unwrap_err().to_string(),
        "No managed adapter for provider 'devin' (implemented: codex, claude, pi, omp, agy)"
    );
    assert_eq!(
        spec("devin", "bogus").unwrap_err().to_string(),
        "Endpoint kind 'bogus' is not implemented \
             (implemented: managed, managed-ws, pty, cloud, fake)"
    );
}

#[test]
fn generated_capabilities_cover_the_legacy_list() {
    let caps = capabilities();
    for name in [
        "agent_registry",
        "durable_queue",
        "managed_codex_stdio",
        "managed_codex_ws",
        "managed_claude_stream",
        "managed_pi_rpc",
        "managed_agy_stream",
        "native_turn_steering",
        "pty_claude_tmux",
        "pty_devin_tmux",
        "pty_cursor_tmux",
        "pty_verified_autoready",
        "operator_reconcile",
        "inbox_endpoint",
        "job_lifecycle",
        "revision_bound_verdicts",
        "approval_brokering",
        "result_routing",
        "model_defaults",
        "threads",
        "fake_provider_tests",
        "devin_cloud",
        // CAD-1853: the actorless cloud conversational endpoint's own
        // capability, unioned once from its spec.
        "cloud_agent_conversation",
    ] {
        assert!(caps.contains(&name), "missing {name}");
    }
}

#[test]
fn model_matrix_keeps_devin_and_drops_test_doubles() {
    let rows = model_provider_matrix();
    let ids: Vec<&str> = rows.iter().map(|row| row.id).collect();
    // `agenticos-cloud` is a real registered provider row (CAD-1853) with
    // no launch model of its own, exactly like `sandbox`: it stays visible
    // ineligible so the settings page explains why it has no default.
    assert_eq!(
        ids,
        vec![
            "codex",
            "claude",
            "pi",
            "omp",
            "agy",
            "devin",
            "cursor",
            "sandbox",
            "agenticos-cloud"
        ]
    );
    assert!(rows
        .iter()
        .any(|row| { row.id == "sandbox" && !row.eligible && row.limitation.is_some() }));
    assert!(rows
        .iter()
        .any(|row| { row.id == "agenticos-cloud" && !row.eligible && row.limitation.is_some() }));
    assert!(rows.iter().any(|row| row.id == "claude" && row.eligible));
    assert!(rows.iter().any(|row| row.id == "pi" && row.eligible));
    assert!(rows.iter().any(|row| row.id == "agy" && row.eligible));
    assert!(rows
        .iter()
        .any(|row| { row.id == "devin" && !row.eligible && row.limitation.is_some() }));
    assert!(rows.iter().all(|row| row.id != "fake" && row.id != "inbox"));
    assert!(supports_model("claude", "managed"));
    assert!(supports_model("pi", "managed"));
    assert!(supports_model("agy", "managed"));
    assert!(supports_model("cursor", "pty"));
    assert!(!supports_model("devin", "pty"));
    assert!(!supports_model("fake", "fake"));
    assert!(!supports_model("inbox", "inbox"));
}

#[test]
fn resume_commands_fill_agent_ids() {
    assert_eq!(
        resume_command("devin", "pty", "devin-abc123", "", "tmux://s/w"),
        Some("devin -r devin-abc123".to_string())
    );
    assert_eq!(
        resume_command("claude", "managed", "t1", "claude-sess-9", ""),
        Some("claude --resume claude-sess-9".to_string())
    );
    assert_eq!(
        resume_command("codex", "managed-ws", "thr-7", "", "ws://127.0.0.1:9/x"),
        Some("codex resume --remote ws://127.0.0.1:9/x thr-7".to_string())
    );
    // No endpoint → no remote resume command; mailbox/fake → none.
    assert_eq!(resume_command("codex", "managed", "thr-7", "", ""), None);
    assert_eq!(resume_command("inbox", "inbox", "x", "", ""), None);
    assert_eq!(resume_command("fake", "fake", "", "", ""), None);
    // A dead agent with no thread has nothing to resume.
    assert_eq!(resume_command("devin", "pty", "", "", ""), None);
    assert_eq!(
        resume_command(
            "devin",
            "cloud",
            "devin-1",
            "devin-1",
            "https://app.devin.ai/sessions/devin-1"
        ),
        Some("wake archived devin session devin-1".to_string())
    );
}

#[test]
fn kind_level_fallbacks_match_legacy_checks() {
    assert!(!has_actor("inbox", "inbox"));
    // An unregistered mailbox pair still answers by kind.
    assert!(!has_actor("devin", "inbox"));
    assert!(has_actor("devin", "pty"));
    // Wholly unknown kinds default to actor-owning (never mailbox).
    assert!(has_actor("devin", "bogus"));
    assert!(attachable("devin", "pty"));
    assert!(attachable("codex", "managed-ws"));
    assert!(!attachable("claude", "managed"));
    assert!(!attachable("inbox", "inbox"));
    assert!(ready_gate("devin", "pty"));
    assert!(!ready_gate("codex", "managed-ws"));
    assert!(screen_probe("devin", "pty"));
    assert!(reports_turn_result("claude", "managed"));
    assert!(reports_turn_result("fake", "fake"));
    assert!(!reports_turn_result("devin", "pty"));
    assert_eq!(report_hint("claude", "managed"), Reporting::TurnResult);
    assert_eq!(report_hint("codex", "managed-ws"), Reporting::Explicit);
    assert!(respond_rejection("claude", "managed").is_some());
    assert!(respond_rejection("codex", "managed-ws").is_none());
}

#[test]
fn devin_permission_modes_validated() {
    for mode in DEVIN_PERMISSION_MODES {
        assert!(devin_permission_mode(mode).is_ok(), "{mode}");
    }
    // Everything else rejects — including claude's own vocabulary —
    // and the error always lists the four accepted values.
    for bad in [
        "bypass",
        "manual",
        "acceptEdits",
        "bypassPermissions",
        "",
        "AUTO",
    ] {
        let msg = devin_permission_mode(bad).unwrap_err().to_string();
        for accepted in DEVIN_PERMISSION_MODES {
            assert!(
                msg.contains(accepted),
                "'{bad}' error missing '{accepted}': {msg}"
            );
        }
    }
}

#[test]
fn devin_launch_params_validated_at_register() {
    // Only (devin, pty) carries the enumerated check — other pairs
    // pass params through untouched.
    for mode in DEVIN_PERMISSION_MODES {
        assert!(
            validate_launch_params("devin", "pty", &json!({"permission_mode": mode})).is_ok(),
            "{mode}"
        );
    }
    let msg = validate_launch_params("devin", "pty", &json!({"permission_mode": "bogus"}))
        .unwrap_err()
        .to_string();
    for accepted in DEVIN_PERMISSION_MODES {
        assert!(msg.contains(accepted), "missing '{accepted}': {msg}");
    }
    // Non-string values reject too; unrelated keys pass through.
    assert!(validate_launch_params("devin", "pty", &json!({"permission_mode": 1})).is_err());
    assert!(validate_launch_params(
        "devin",
        "pty",
        &json!({"session": "s", "upstream": "pm", "auto_ready": "verified"})
    )
    .is_ok());
    assert!(
        validate_launch_params("claude", "managed", &json!({"permission_mode": "bogus"})).is_ok()
    );
}

#[test]
fn cursor_permission_modes_validated() {
    for mode in CURSOR_PERMISSION_MODES {
        assert!(cursor_permission_mode(mode).is_ok(), "{mode}");
    }
    // Everything else rejects — including devin's own vocabulary —
    // and the error always lists the two accepted values.
    for bad in ["auto", "smart", "dangerous", "bypass", "", "FORCE"] {
        let msg = cursor_permission_mode(bad).unwrap_err().to_string();
        for accepted in CURSOR_PERMISSION_MODES {
            assert!(
                msg.contains(accepted),
                "'{bad}' error missing '{accepted}': {msg}"
            );
        }
    }
}

#[test]
fn cursor_launch_params_validated_at_register() {
    for mode in CURSOR_PERMISSION_MODES {
        assert!(
            validate_launch_params("cursor", "pty", &json!({"permission_mode": mode})).is_ok(),
            "{mode}"
        );
    }
    let msg = validate_launch_params("cursor", "pty", &json!({"permission_mode": "bogus"}))
        .unwrap_err()
        .to_string();
    for accepted in CURSOR_PERMISSION_MODES {
        assert!(msg.contains(accepted), "missing '{accepted}': {msg}");
    }
    // Non-string values reject too; unrelated keys pass through.
    assert!(validate_launch_params("cursor", "pty", &json!({"permission_mode": 1})).is_err());
    assert!(validate_launch_params(
        "cursor",
        "pty",
        &json!({"session": "c", "model": "g", "upstream": "pm", "auto_ready": "verified"})
    )
    .is_ok());
}

#[test]
fn codex_approval_policies_validated() {
    for policy in CODEX_APPROVAL_POLICIES {
        assert!(codex_approval_policy(policy).is_ok(), "{policy}");
    }
    // Everything else rejects — the error always lists the four
    // accepted values so the caller can self-correct.
    for bad in ["auto", "always", "bypass", "", "NEVER", "on_request"] {
        let msg = codex_approval_policy(bad).unwrap_err().to_string();
        for accepted in CODEX_APPROVAL_POLICIES {
            assert!(
                msg.contains(accepted),
                "'{bad}' error missing '{accepted}': {msg}"
            );
        }
    }
}

#[test]
fn codex_sandboxes_validated() {
    for sandbox in CODEX_SANDBOXES {
        assert!(codex_sandbox(sandbox).is_ok(), "{sandbox}");
    }
    // Everything else rejects — the error names the refused value
    // and every accepted one. `danger-full-access` is codex vocabulary
    // cadence never sends.
    for bad in ["danger-full-access", "", "READ-ONLY", "workspace_write"] {
        let msg = codex_sandbox(bad).unwrap_err().to_string();
        assert!(msg.contains(&format!("'{bad}'")), "{msg}");
        for accepted in CODEX_SANDBOXES {
            assert!(
                msg.contains(accepted),
                "'{bad}' error missing '{accepted}': {msg}"
            );
        }
    }
}

#[test]
fn codex_launch_params_validated_at_register() {
    // Both codex endpoints declare and enforce the same vocabulary.
    for kind in ["managed", "managed-ws"] {
        for policy in CODEX_APPROVAL_POLICIES {
            assert!(
                validate_launch_params("codex", kind, &json!({"approval_policy": policy})).is_ok(),
                "{kind} {policy}"
            );
        }
        let msg = validate_launch_params("codex", kind, &json!({"approval_policy": "bogus"}))
            .unwrap_err()
            .to_string();
        for accepted in CODEX_APPROVAL_POLICIES {
            assert!(msg.contains(accepted), "missing '{accepted}': {msg}");
        }
        // Non-string values reject too; unrelated keys pass through.
        assert!(validate_launch_params("codex", kind, &json!({"approval_policy": 1})).is_err());
        assert!(validate_launch_params(
            "codex",
            kind,
            &json!({"session": "s", "upstream": "pm", "stall_secs": 60})
        )
        .is_ok());
    }
    // Other providers pass the key through untouched.
    assert!(
        validate_launch_params("claude", "managed", &json!({"approval_policy": "bogus"})).is_ok()
    );
}

#[test]
fn codex_approval_policy_is_next_launch_settable() {
    for kind in ["managed", "managed-ws"] {
        // A valid value stores for the next open; null clears it.
        assert!(
            validate_next_launch_param("codex", kind, "approval_policy", &json!("on-failure"))
                .is_ok(),
            "{kind}"
        );
        assert!(
            validate_next_launch_param("codex", kind, "approval_policy", &Value::Null).is_ok(),
            "{kind}"
        );
        // A bogus value names all four accepted values.
        let msg = validate_next_launch_param("codex", kind, "approval_policy", &json!("bogus"))
            .unwrap_err()
            .to_string();
        for accepted in CODEX_APPROVAL_POLICIES {
            assert!(msg.contains(accepted), "missing '{accepted}': {msg}");
        }
    }
    // Endpoints that do not declare it refuse the key entirely.
    let msg = validate_next_launch_param("claude", "managed", "approval_policy", &json!("never"))
        .unwrap_err()
        .to_string();
    assert!(msg.contains("cannot be set"), "{msg}");
}

#[test]
fn permission_mode_is_not_live_settable() {
    // Launch-only: `agent set` must refuse it — a live patch would
    // silently diverge the stored mode from the running pane.
    for pair in [("devin", "pty"), ("claude", "managed"), ("cursor", "pty")] {
        let msg = validate_live_param(pair.0, pair.1, "permission_mode", &json!("smart"))
            .unwrap_err()
            .to_string();
        assert!(msg.contains("not live-settable"), "{msg}");
    }
}

#[test]
fn devin_cloud_spec_is_headless_and_not_the_launch_default() {
    let spec = spec("devin", "cloud").unwrap();
    assert_eq!(spec.display, "Devin (cloud)");
    assert!(spec.has_actor);
    assert_eq!(spec.attach, Attach::Headless);
    assert!(!spec.ready_gate);
    assert!(!spec.screen_probe);
    assert_eq!(spec.reports, Reporting::TurnResult);
    assert_eq!(spec.report_hint, Reporting::TurnResult);
    assert!(spec.brokers_requests);
    assert!(spec.resumable);
    assert!(!spec.launch_default);
    assert!(spec.probe_bins.is_empty());
    assert!(!spec.session_disposable);
    assert_eq!(spec.capabilities, &["devin_cloud"]);
    assert_eq!(default_kind("devin").unwrap(), "pty");
    assert!(spec.launch_params.contains(&"repos"));
    assert!(spec.launch_params.contains(&"stall_secs"));
    let err = spec_fn_cloud();
    assert!(err.contains("claude"), "{err}");
    assert!(err.contains("devin"), "{err}");
}

fn spec_fn_cloud() -> String {
    super::spec("claude", "cloud").unwrap_err().to_string()
}

#[test]
fn devin_cloud_launch_params_are_validated() {
    assert!(validate_launch_params(
        "devin",
        "cloud",
        &json!({
            "repos": ["favcrm/cadence"],
            "devin_mode": "fast",
            "max_acu_limit": 4,
            "session": "devin-keep",
            "agents_md": true,
            "stall_secs": 30,
            "upstream": "pm",
        })
    )
    .is_ok());
    // `--param max_acu_limit=10` arrives as a digit string.
    assert!(validate_launch_params("devin", "cloud", &json!({"max_acu_limit": "10"})).is_ok());
    // Null clears an optional key.
    assert!(validate_launch_params(
        "devin",
        "cloud",
        &json!({"session": null, "devin_mode": null})
    )
    .is_ok());
    let mode = validate_launch_params("devin", "cloud", &json!({"devin_mode": "turbo"}))
        .unwrap_err()
        .to_string();
    for accepted in DEVIN_CLOUD_MODES {
        assert!(mode.contains(accepted), "{mode}");
    }
    assert!(validate_launch_params("devin", "cloud", &json!({"max_acu_limit": 0})).is_err());
    assert!(validate_launch_params("devin", "cloud", &json!({"repos": ["not-a-repo"]})).is_err());
    assert!(validate_launch_params("devin", "cloud", &json!({"session": "cookie"})).is_err());
    assert!(validate_launch_params(
        "devin",
        "cloud",
        &json!({"session": "0123456789abcdef0123456789abcdef"})
    )
    .is_ok());
    assert!(validate_launch_params(
        "devin",
        "cloud",
        &json!({"session": "0123456789abcdef0123456789abcde"})
    )
    .is_err());
    assert!(validate_launch_params(
        "devin",
        "cloud",
        &json!({"session": "gggggggggggggggggggggggggggggggg"})
    )
    .is_err());
    let unknown = validate_launch_params("devin", "cloud", &json!({"permission_mode": "smart"}))
        .unwrap_err()
        .to_string();
    assert!(
        unknown.contains("unknown devin cloud launch param"),
        "{unknown}"
    );
}

/// CAD-407: the pattern matches what every scheme mints under both
/// generation shapes, and nothing that is merely not a token.
#[test]
fn turn_token_pattern_matches_every_minted_shape() {
    let re = regex::Regex::new(&format!("^{}$", turn_token_pattern())).unwrap();
    let hex32 = "0123456789abcdef0123456789abcdef";
    let hex12 = "0123456789ab";
    for scheme in TURN_TOKEN_SCHEMES {
        for generation in [hex32, hex12] {
            let token = scheme.mint(generation);
            let caps = re.captures(&token).expect(&token);
            assert_eq!(&caps[1], generation, "{token}");
        }
    }
    for not_a_token in [
        "workspace",
        "turn-abc123",
        "pty-workspace-0123456789abcdef0123456789abcdef",
        "codex-0123456789ab-0123456789abcdef0123456789abcdef",
        "pty-0123456789a-0123456789abcdef0123456789abcdef",
        "pty-0123456789ab-0123456789abcdef",
    ] {
        assert!(!re.is_match(not_a_token), "{not_a_token}");
    }
}

/// CAD-162: every endpoint kind that exists today, judged by its own
/// scheme. A token minted under the live generation is current; one
/// from an earlier generation, from another endpoint kind, or with
/// no checkable generation at all is never current.
#[test]
fn turn_token_current_is_keyed_on_each_endpoints_own_scheme() {
    let gen = "0123456789abcdef0123456789abcdef";
    let old = "fedcba9876543210fedcba9876543210";
    let pty = PTY_TURN_TOKENS.mint(gen);
    let claude = CLAUDE_MANAGED_TURN_TOKENS.mint(gen);
    assert!(pty.starts_with(&format!("pty-{gen}-")), "{pty}");
    assert!(claude.starts_with(&format!("claude-{gen}-")), "{claude}");
    for provider in ["claude", "devin", "cursor", "tui-stub"] {
        // Current under its own scheme and generation.
        assert!(turn_token_current(provider, "pty", Some(gen), &pty));
        // Earlier generation: stale.
        assert!(!turn_token_current(provider, "pty", Some(old), &pty));
        // Another endpoint kind's token, SAME generation: refused.
        assert!(!turn_token_current(provider, "pty", Some(gen), &claude));
        // Generation not yet proven (cleared at store open): refused.
        assert!(!turn_token_current(provider, "pty", None, &pty));
    }
    assert!(turn_token_current("claude", "managed", Some(gen), &claude));
    assert!(!turn_token_current("claude", "managed", Some(old), &claude));
    assert!(!turn_token_current("claude", "managed", Some(gen), &pty));
    assert!(!turn_token_current("claude", "managed", None, &claude));
    // No checkable scheme: nothing is ever current — not even a
    // token shaped exactly like the endpoint's generation.
    for (provider, kind, generation) in [
        ("codex", "managed", gen),
        ("codex", "managed-ws", gen),
        ("devin", "cloud", "devin-0123"),
        ("devin", "cloud", gen),
        ("fake", "fake", gen),
        (INBOX, INBOX, gen),
        ("nosuch", "pty-like", gen),
    ] {
        for token in [
            pty.clone(),
            claude.clone(),
            format!("{kind}-{generation}-x"),
            format!("{provider}-{generation}-x"),
            format!("{generation}-x"),
            "m1".to_string(),
        ] {
            assert!(
                !turn_token_current(provider, kind, Some(generation), &token),
                "{provider}/{kind} accepted {token}"
            );
        }
    }
}

#[test]
fn turn_token_scheme_fails_closed_on_ambiguous_shapes() {
    let s = PTY_TURN_TOKENS;
    assert!(s.is_current("g1", "pty-g1-n"));
    // A generation containing the delimiter is ambiguous against
    // the nonce: never current, whatever the token.
    assert!(!s.is_current("a-b", "pty-a-b-n"));
    // Empty generation, missing nonce, prefix-only look-alikes.
    assert!(!s.is_current("", "pty--n"));
    assert!(!s.is_current("g1", "pty-g1-"));
    assert!(!s.is_current("g1", "pty-g1"));
    assert!(!s.is_current("g1", "pty-g10-n"));
    assert!(!s.is_current("g1", "ptyx-g1-n"));
    assert!(!s.is_current("g1", "xpty-g1-n"));
    assert!(!s.is_current("g1", "PTY-g1-n"));
}

/// Adding an endpoint kind forces a decision: every spec row names
/// its scheme, and only pty rows, managed claude and the managed
/// Pi family have one today.
#[test]
fn only_generation_minting_endpoints_carry_a_turn_token_scheme() {
    for s in SPECS {
        let expected = match (s.provider, s.endpoint_kind) {
            (_, "pty") => Some(PTY_TURN_TOKENS),
            ("claude", "managed") => Some(CLAUDE_MANAGED_TURN_TOKENS),
            ("agy", "managed") => Some(AGY_MANAGED_TURN_TOKENS),
            _ if pi_family_managed(s.provider, s.endpoint_kind) => Some(PI_MANAGED_TURN_TOKENS),
            _ => None,
        };
        assert_eq!(s.turn_token, expected, "{}/{}", s.provider, s.endpoint_kind);
    }
}

#[test]
fn agy_managed_spec_and_turn_tokens() {
    assert_eq!(default_kind("agy").unwrap(), "managed");
    assert!(refuse_reviewer_pane("agy", "managed", "reviewer").is_ok());
    let s = spec("agy", "managed").unwrap();
    assert_eq!(s.attach, Attach::Headless);
    assert_eq!(s.reports, Reporting::TurnResult);
    assert_eq!(s.turn_token, Some(AGY_MANAGED_TURN_TOKENS));
    assert!(s.resumable);
    assert!(s.launch_default);
    assert_eq!(s.probe_bins, &[("agy", &["--version"][..])]);
    assert_eq!(
        resume_command("agy", "managed", "conv-1", "conv-1", ""),
        Some("agy --resume conv-1".to_string())
    );
    let gen = "0123456789abcdef0123456789abcdef";
    let tok = AGY_MANAGED_TURN_TOKENS.mint(gen);
    assert!(turn_token_current("agy", "managed", Some(gen), &tok));
    assert!(!turn_token_current("claude", "managed", Some(gen), &tok));
    assert!(validate_launch_params("agy", "managed", &json!({"permission_mode": "plan"})).is_ok());
    assert!(
        validate_launch_params("agy", "managed", &json!({"permission_mode": "bogus"})).is_err()
    );
}

/// CAD-149: every param any endpoint launches with or patches live
/// — and every `--next-launch` key — is classified by name in
/// exactly one list; nothing falls into the fail-closed default by
/// accident. Only model and effort are self-service.
#[test]
fn every_registry_param_is_classified_once() {
    let lists = [SELF_SERVICE_PARAMS, TRUST_BEARING_PARAMS, POSTURE_PARAMS];
    let keys = SPECS
        .iter()
        .flat_map(|s| s.launch_params.iter().chain(s.live_settable_params))
        .chain(NEXT_LAUNCH_PARAMS);
    for key in keys {
        let named = lists.iter().filter(|l| l.contains(key)).count();
        assert_eq!(named, 1, "'{key}' must be classified in exactly one list");
    }
    assert_eq!(SELF_SERVICE_PARAMS, &["model", "effort"]);
    for key in [
        "approval_policy",
        "permission_mode",
        "bypass",
        "bypass_approval",
        "allowed_tools",
        "broker_approvals",
        "secret_ids",
    ] {
        assert_eq!(param_class(key), ParamClass::TrustBearing, "{key}");
    }
    assert_eq!(param_class("model"), ParamClass::SelfService);
    assert_eq!(param_class("effort"), ParamClass::SelfService);
    assert_eq!(param_class("auto_ready"), ParamClass::Posture);
    assert_eq!(param_class("stall_secs"), ParamClass::Posture);
    assert_eq!(param_class("sandbox"), ParamClass::TrustBearing);
    // Unknown keys fail closed.
    assert_eq!(param_class("no_such_key"), ParamClass::TrustBearing);
}
