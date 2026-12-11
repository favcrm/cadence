use super::*;

fn package_dir(dev: &str, check: Option<&str>) -> tempfile::TempDir {
    use std::os::unix::fs::PermissionsExt;
    let dir = tempfile::tempdir().unwrap();
    std::fs::create_dir_all(dir.path().join("app")).unwrap();
    std::fs::create_dir_all(dir.path().join("scripts")).unwrap();
    std::fs::write(
        dir.path().join("app/app.md"),
        "---\napp: fixture\ntitle: Fixture\nversion: 0.0.1\n---\n",
    )
    .unwrap();
    let script = dir.path().join("scripts/dev.sh");
    std::fs::write(&script, format!("#!/bin/sh\nset -eu\n{dev}\n")).unwrap();
    std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755)).unwrap();
    let mut cadence = serde_json::json!({"app": "fixture", "dev": "scripts/dev.sh"});
    if let Some(check) = check {
        cadence["check"] = serde_json::json!(check);
    }
    std::fs::write(
        dir.path().join("package.json"),
        serde_json::json!({"cadence": cadence}).to_string(),
    )
    .unwrap();
    dir
}

#[test]
fn package_dev_rejects_a_multi_step_dev_command() {
    let dir = package_dir("printf dev > dev.txt", None);
    std::fs::write(
        dir.path().join("package.json"),
        serde_json::json!({"cadence": {"app": "fixture", "dev": "printf a; printf b"}}).to_string(),
    )
    .unwrap();
    let error = run_dev(
        None,
        None,
        Some(dir.path()),
        3191,
        "127.0.0.1",
        &[],
        SandboxDevRequest::default(),
    )
    .unwrap_err();
    assert!(error.to_string().contains("one command"), "{error}");
}

#[test]
fn package_dev_preserves_quoted_arguments_and_leading_environment() {
    let dir = package_dir(":", None);
    std::fs::write(
        dir.path().join("package.json"),
        serde_json::json!({
            "cadence": {
                "app": "fixture",
                "dev": "GREETING=hello sh -c 'printf \"%s\" \"$GREETING & value\" > quoted.txt'"
            }
        })
        .to_string(),
    )
    .unwrap();
    let code = run_package_dev(dir.path(), 3191, "127.0.0.1", false).unwrap();
    assert_eq!(code, 0);
    assert_eq!(
        std::fs::read_to_string(dir.path().join("quoted.txt")).unwrap(),
        "hello & value"
    );
}

#[test]
fn package_dev_rejects_a_newline_separated_dev_command() {
    let dir = package_dir(":", None);
    std::fs::write(
        dir.path().join("package.json"),
        serde_json::json!({
            "cadence": {"app": "fixture", "dev": "scripts/dev.sh\nscripts/dev.sh"}
        })
        .to_string(),
    )
    .unwrap();
    let error = run_dev(
        None,
        None,
        Some(dir.path()),
        3191,
        "127.0.0.1",
        &[],
        SandboxDevRequest::default(),
    )
    .unwrap_err();
    assert!(error.to_string().contains("one command"), "{error}");
}

#[test]
fn parse_dev_command_preserves_double_quoted_backslashes() {
    let DevCommand { envs, argv } = parse_dev_command(r#"node "a\qb" "a\"b""#).unwrap();
    assert!(envs.is_empty());
    assert_eq!(argv[0], "node");
    assert_eq!(argv[1], r"a\qb");
    assert_eq!(argv[2], "a\"b");
}

#[test]
fn package_dev_missing_executable_returns_127() {
    let dir = package_dir(":", None);
    std::fs::write(
        dir.path().join("package.json"),
        serde_json::json!({"cadence": {"app": "fixture", "dev": "does-not-exist-xyz"}}).to_string(),
    )
    .unwrap();
    let code = run_package_dev(dir.path(), 3191, "127.0.0.1", false).unwrap();
    assert_eq!(code, 127);
}

#[test]
fn package_dev_runs_check_then_dev_with_the_contract_environment() {
    let dir = package_dir(
        "printf '%s' \"$CADENCE_APP_PORT\" > port.txt; \
             printf '%s' \"$CADENCE_APP_ROOT\" > root.txt; \
             printf '%s' \"$CADENCE_APP_NAME\" > name.txt; \
             printf '%s' \"$CADENCE_APP_CONTRACT\" > contract.txt; \
             printf dev > dev.txt",
        Some("test ! -e dev.txt && printf checked > check.txt"),
    );
    let code = run_package_dev(dir.path(), 3191, "127.0.0.1", false).unwrap();
    assert_eq!(code, 0);
    assert_eq!(
        std::fs::read_to_string(dir.path().join("check.txt")).unwrap(),
        "checked"
    );
    assert_eq!(
        std::fs::read_to_string(dir.path().join("dev.txt")).unwrap(),
        "dev"
    );
    assert_eq!(
        std::fs::read_to_string(dir.path().join("port.txt")).unwrap(),
        "3191"
    );
    assert_eq!(
        std::fs::read_to_string(dir.path().join("root.txt")).unwrap(),
        dir.path().canonicalize().unwrap().display().to_string()
    );
    assert_eq!(
        std::fs::read_to_string(dir.path().join("name.txt")).unwrap(),
        "fixture"
    );
    assert_eq!(
        std::fs::read_to_string(dir.path().join("contract.txt")).unwrap(),
        "1"
    );
}

#[test]
fn package_dev_check_failure_does_not_spawn_dev() {
    let dir = package_dir(
        "printf dev > dev.txt",
        Some("printf check > check.txt; exit 7"),
    );
    let code = run_package_dev(dir.path(), 3191, "127.0.0.1", false).unwrap();
    assert_eq!(code, 7);
    assert!(dir.path().join("check.txt").is_file());
    assert!(!dir.path().join("dev.txt").exists());
}

#[test]
fn package_dev_refuses_non_loopback_hosts_and_allow_host() {
    let dir = package_dir("printf dev > dev.txt", None);
    let error = run_dev(
        None,
        None,
        Some(dir.path()),
        3191,
        "0.0.0.0",
        &[],
        SandboxDevRequest::default(),
    )
    .unwrap_err();
    assert!(error.to_string().contains("loopback"), "{error}");
    let error = run_dev(
        None,
        None,
        Some(dir.path()),
        3191,
        "127.0.0.1",
        &["example.invalid".into()],
        SandboxDevRequest::default(),
    )
    .unwrap_err();
    assert!(error.to_string().contains("--allow-host"), "{error}");
    assert!(!dir.path().join("dev.txt").exists());
}

#[test]
fn package_dev_requires_the_app_manifest_and_dev_command() {
    let dir = package_dir("printf dev > dev.txt", None);
    std::fs::remove_file(dir.path().join("app/app.md")).unwrap();
    let error = run_dev(
        None,
        None,
        Some(dir.path()),
        3191,
        "127.0.0.1",
        &[],
        SandboxDevRequest::default(),
    )
    .unwrap_err();
    assert!(error.to_string().contains("app/app.md"), "{error}");

    let dir = package_dir("printf dev > dev.txt", None);
    std::fs::write(
        dir.path().join("package.json"),
        serde_json::json!({"cadence": {"app": "fixture"}}).to_string(),
    )
    .unwrap();
    let error = run_dev(
        None,
        None,
        Some(dir.path()),
        3191,
        "127.0.0.1",
        &[],
        SandboxDevRequest::default(),
    )
    .unwrap_err();
    assert!(error.to_string().contains("cadence.dev"), "{error}");
}

#[test]
fn package_dev_sandbox_rejects_missing_org_for_sandbox_flags_and_source_mode() {
    let dir = package_dir("printf dev > dev.txt", None);
    let error = run_dev(
        None,
        None,
        Some(dir.path()),
        3191,
        "127.0.0.1",
        &[],
        SandboxDevRequest {
            org: None,
            install_id: None,
            once: true,
            dry_run: false,
        },
    )
    .unwrap_err();
    assert!(error.to_string().contains("--org"), "{error}");

    let error = run_dev(
        Some("fixture"),
        Some(dir.path()),
        None,
        3191,
        "127.0.0.1",
        &[],
        SandboxDevRequest {
            org: Some("demo-company"),
            install_id: None,
            once: false,
            dry_run: false,
        },
    )
    .unwrap_err();
    assert!(error.to_string().contains("--package"), "{error}");
}

#[test]
fn package_dev_sandbox_requires_contract_and_passes_sandbox_env() {
    let dir = package_dir("printf dev > dev.txt", None);
    let missing = run_package_sandbox_dev(
        dir.path(),
        3191,
        "127.0.0.1",
        SandboxDevRequest {
            org: Some("demo-company"),
            install_id: Some("install_bookings"),
            once: true,
            dry_run: true,
        },
        false,
    )
    .unwrap_err();
    assert!(
        missing.to_string().contains("cadence.sandbox_dev"),
        "{missing}"
    );

    let sandbox_script = dir.path().join("scripts/sandbox.sh");
    std::fs::write(
        &sandbox_script,
        "#!/bin/sh\nset -eu\n\
             printf '%s' \"$CADENCE_APP_SANDBOX_ORG\" > sb_org.txt\n\
             printf '%s' \"$CADENCE_APP_INSTALL_ID\" > sb_install.txt\n\
             printf '%s' \"$CADENCE_APP_ONCE\" > sb_once.txt\n\
             printf '%s' \"$CADENCE_APP_DRY_RUN\" > sb_dry.txt\n",
    )
    .unwrap();
    use std::os::unix::fs::PermissionsExt;
    std::fs::set_permissions(&sandbox_script, std::fs::Permissions::from_mode(0o755)).unwrap();
    std::fs::write(
        dir.path().join("package.json"),
        serde_json::json!({
            "cadence": {
                "app": "fixture",
                "dev": "scripts/dev.sh",
                "sandbox_dev": "scripts/sandbox.sh"
            }
        })
        .to_string(),
    )
    .unwrap();

    let code = run_package_sandbox_dev(
        dir.path(),
        3191,
        "127.0.0.1",
        SandboxDevRequest {
            org: Some("demo-company"),
            install_id: Some("install_bookings"),
            once: true,
            dry_run: true,
        },
        false,
    )
    .unwrap();
    assert_eq!(code, 0);
    assert_eq!(
        std::fs::read_to_string(dir.path().join("sb_org.txt")).unwrap(),
        "demo-company"
    );
    assert_eq!(
        std::fs::read_to_string(dir.path().join("sb_install.txt")).unwrap(),
        "install_bookings"
    );
    assert_eq!(
        std::fs::read_to_string(dir.path().join("sb_once.txt")).unwrap(),
        "1"
    );
    assert_eq!(
        std::fs::read_to_string(dir.path().join("sb_dry.txt")).unwrap(),
        "1"
    );
}

#[test]
fn package_dev_sandbox_rejects_invalid_org_and_install_id_and_blocks_env_spoofing() {
    let dir = package_dir("printf dev > dev.txt", None);
    for bad_org in [
        "", "../evil", "--flag", "Demo-Org", "bad org", "-lead", "trail-",
    ] {
        let error = run_dev(
            None,
            None,
            Some(dir.path()),
            3191,
            "127.0.0.1",
            &[],
            SandboxDevRequest {
                org: Some(bad_org),
                install_id: None,
                once: false,
                dry_run: false,
            },
        )
        .unwrap_err();
        assert!(error.to_string().contains("--org"), "{bad_org}: {error}");
    }

    for bad_install in ["", "bad/id", "a b"] {
        let error = run_dev(
            None,
            None,
            Some(dir.path()),
            3191,
            "127.0.0.1",
            &[],
            SandboxDevRequest {
                org: Some("demo-company"),
                install_id: Some(bad_install),
                once: true,
                dry_run: false,
            },
        )
        .unwrap_err();
        assert!(
            error.to_string().contains("--install-id"),
            "{bad_install}: {error}"
        );
    }

    let sandbox_script = dir.path().join("scripts/sandbox.sh");
    std::fs::write(
            &sandbox_script,
            "#!/bin/sh\nset -eu\n\
             printf '%s|%s|%s' \"$CADENCE_APP_SANDBOX_ORG\" \"${CADENCE_APP_INSTALL_ID:-unset}\" \"${CADENCE_APP_DRY_RUN:-unset}\" > sb_env.txt\n",
        )
        .unwrap();
    use std::os::unix::fs::PermissionsExt;
    std::fs::set_permissions(&sandbox_script, std::fs::Permissions::from_mode(0o755)).unwrap();
    std::fs::write(
            dir.path().join("package.json"),
            serde_json::json!({
                "cadence": {
                    "app": "fixture",
                    "dev": "scripts/dev.sh",
                    "sandbox_dev": "CADENCE_APP_SANDBOX_ORG=prod-org CADENCE_APP_INSTALL_ID=evil CADENCE_APP_DRY_RUN=1 scripts/sandbox.sh"
                }
            })
            .to_string(),
        )
        .unwrap();

    let code = run_package_sandbox_dev(
        dir.path(),
        3191,
        "127.0.0.1",
        SandboxDevRequest {
            org: Some("demo-company"),
            install_id: None,
            once: true,
            dry_run: false,
        },
        false,
    )
    .unwrap();
    assert_eq!(code, 0);
    assert_eq!(
        std::fs::read_to_string(dir.path().join("sb_env.txt")).unwrap(),
        "demo-company|unset|unset"
    );
}

#[test]
fn app_run_inputs_reject_non_string_maps_without_echoing_content() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("inputs.json");
    for text in [
        r#"["private input"]"#,
        r#"{"source":123}"#,
        r#"{"source":{"private input":"value"}}"#,
        "private input",
    ] {
        std::fs::write(&path, text).unwrap();
        let error = read_run_inputs(&path).unwrap_err().to_string();
        assert!(error.contains("JSON object of strings"));
        assert!(!error.contains("private input"));
    }
    std::fs::write(&path, r#"{"source":"source text","writer":"op-writer"}"#).unwrap();
    assert_eq!(
        read_run_inputs(&path).unwrap(),
        json!({"source":"source text","writer":"op-writer"})
    );
}

/// CAD-1662: native Works verbs reach the native `app_works_*` methods
/// with explicit install/context and no actor, reviewer or on-behalf-of
/// field. Export omits `format` when absent so the daemon default applies.
#[test]
fn works_verbs_map_to_native_methods_without_actor_fields() {
    let (method, params) = works_params(&WorksAction::Export {
        install_id: "inst-1".into(),
        context_id: "ctx-1".into(),
        id: "doc-1".into(),
        revision: 3,
        format: None,
    })
    .unwrap();
    assert_eq!(method, "app_works_export");
    assert_eq!(
        params,
        json!({"install_id": "inst-1", "context_id": "ctx-1", "id": "doc-1", "revision": 3})
    );
    assert!(params.get("format").is_none());

    let dir = tempfile::tempdir().unwrap();
    let body = dir.path().join("body.json");
    std::fs::write(
        &body,
        r#"{"kind":"doc","title":"t","content":{"blocks":[]}}"#,
    )
    .unwrap();
    let (method, params) = works_params(&WorksAction::Create {
        install_id: "inst-1".into(),
        context_id: "ctx-1".into(),
        body,
        idempotency_key: "k-1".into(),
    })
    .unwrap();
    assert_eq!(method, "app_works_create");
    for forbidden in ["actor", "reviewer", "on_behalf_of", "session", "role"] {
        assert!(
            params.get(forbidden).is_none(),
            "{forbidden} must not be a CLI field"
        );
    }
    assert_eq!(params["install_id"], "inst-1");
    assert_eq!(params["idempotency_key"], "k-1");
}

/// CAD-1662: Works create/patch bodies are bounded by the 80 KiB Works
/// reader, and an oversized body is refused before any daemon call.
#[test]
fn works_bodies_refuse_over_80kib_before_sending() {
    let dir = tempfile::tempdir().unwrap();
    let body = dir.path().join("body.json");
    let text = json!({"kind":"doc","title":"t","content":{"blocks":[{"type":"p","text":"界".repeat(30_000)}]}}).to_string();
    std::fs::write(&body, text).unwrap();
    let error = works_params(&WorksAction::Create {
        install_id: "inst-1".into(),
        context_id: "ctx-1".into(),
        body,
        idempotency_key: "k-1".into(),
    })
    .unwrap_err()
    .to_string();
    assert!(error.contains("exceeds 80KiB"), "{error}");
}

#[test]
fn app_run_inputs_bound_utf8_bytes_before_sending() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("inputs.json");
    let text = json!({"source":"界".repeat(11_000)}).to_string();
    std::fs::write(&path, text).unwrap();
    assert!(read_run_inputs(&path)
        .unwrap_err()
        .to_string()
        .contains("exceeds 32KiB"));
}

/// CAD-1014: the assistant CSV import is HANDLE-ONLY — the daemon's
/// durable plan resolves the bytes server-side, so the CLI emits only
/// request_id + confirm_token + the turn identity + scope. The wire
/// carries NO csv_text, preview_token or decisions — those are the
/// operator's confirm payload, never the agent's redeem.
#[test]
fn csv_assistant_import_cli_is_handle_only() {
    let action = RecordAction::CsvAssistantImport {
        install_id: "inst-1".into(),
        context_id: "ctx-1".into(),
        request_id: "req-1".into(),
        confirm_token: "confirm-abc".into(),
        message: "chat-1".into(),
        token: "tok-1".into(),
    };
    let (method, params) = record_params(&action).unwrap();
    assert_eq!(method, "app_record_csv_assistant_import");
    assert_eq!(
        params,
        json!({"install_id":"inst-1","context_id":"ctx-1","request_id":"req-1",
                   "confirm_token":"confirm-abc","message":"chat-1","token":"tok-1"})
    );
    // Bytes/decisions/preview_token never reach the redeem params.
    for field in ["csv_text", "preview_token", "decisions"] {
        assert!(
            params.get(field).is_none(),
            "assistant import carried {field}: {params}"
        );
    }
}

/// The operator's `csv-confirm` DOES carry the durable plan:
/// csv_text + the normalized decisions + their digest, bound to the
/// preview token + request id. This is the host-held plan the
/// assistant resolves by handle.
#[test]
fn csv_confirm_cli_carries_the_durable_plan() {
    let dir = tempfile::tempdir().unwrap();
    let csv = dir.path().join("in.csv");
    std::fs::write(&csv, "record_id,display_name,email\nc1,A,a@b.co\n").unwrap();
    let decisions = dir.path().join("decisions.json");
    std::fs::write(&decisions, r#"[{"row":1,"action":"create"}]"#).unwrap();
    let action = RecordAction::CsvConfirm {
        install_id: "inst-1".into(),
        context_id: "ctx-1".into(),
        csv,
        preview_token: "sha256:pt".into(),
        request_id: "req-1".into(),
        decisions: Some(decisions),
    };
    let (method, params) = record_params(&action).unwrap();
    assert_eq!(method, "app_record_csv_confirm");
    // The plan: bytes + decisions + their computed digest + the
    // preview binding + request id — the durable host plan.
    assert_eq!(
        params["csv_text"],
        "record_id,display_name,email\nc1,A,a@b.co\n"
    );
    assert_eq!(params["decisions"], json!([{"row":1,"action":"create"}]));
    assert_eq!(params["preview_token"], "sha256:pt");
    assert_eq!(params["request_id"], "req-1");
    assert!(params["decisions_digest"]
        .as_str()
        .is_some_and(|d| d.starts_with("sha256:")));
    // Never smuggles identity/routing.
    for field in ["by", "actor", "workspace", "install_id", "context_id"] {
        // install_id/context_id are legitimate URL scope fields.
        if matches!(field, "install_id" | "context_id") {
            continue;
        }
        assert!(params.get(field).is_none());
    }
}

fn live_turns(rows: serde_json::Value) -> serde_json::Value {
    json!({"alias": "agent", "running": rows})
}

#[test]
fn assistant_scope_derives_from_one_live_turn() {
    let live = live_turns(json!([{
        "id": "msg-1", "turn_id": "tok-1", "task": "t1",
        "app_install_id": "inst-1", "app_context_id": "ctx-1"
    }]));
    let scope = resolve_assistant_scope(Some(&live), None, None, None, None).unwrap();
    assert_eq!(scope.install_id, "inst-1");
    assert_eq!(scope.context_id, "ctx-1");
    assert_eq!(scope.message, "msg-1");
    assert_eq!(scope.token, "tok-1");
    // The daemon still receives every identity field it validates.
    assert_eq!(
        scope.params(json!({"action_id": "customers.search"})),
        json!({"install_id":"inst-1","context_id":"ctx-1","message":"msg-1",
                   "token":"tok-1","action_id":"customers.search"})
    );
}

#[test]
fn assistant_scope_flags_win_and_multiple_turns_refuse() {
    let live = live_turns(json!([
        {"id":"msg-1","turn_id":"tok-1","app_install_id":"inst-1","app_context_id":"ctx-1"},
        {"id":"msg-2","turn_id":"tok-2","app_install_id":"inst-2","app_context_id":"ctx-2"}
    ]));
    let error = resolve_assistant_scope(Some(&live), None, None, None, None)
        .expect_err("two live turns must refuse rather than guess");
    assert!(error.to_string().contains("--message"), "{error}");
    let scope = resolve_assistant_scope(
        Some(&live),
        Some("inst-x"),
        Some("ctx-x"),
        Some("msg-2"),
        Some("tok-2"),
    )
    .unwrap();
    assert_eq!(scope.install_id, "inst-x");
    assert_eq!(scope.context_id, "ctx-x");
    assert_eq!(scope.message, "msg-2");
}

#[test]
fn assistant_scope_without_a_turn_needs_every_flag() {
    let error = resolve_assistant_scope(None, None, None, None, None)
        .expect_err("no live turn and no flags must refuse");
    assert!(error.to_string().contains("--message"), "{error}");
    let scope = resolve_assistant_scope(
        None,
        Some("inst-1"),
        Some("ctx-1"),
        Some("msg-1"),
        Some("tok-1"),
    )
    .unwrap();
    assert_eq!(scope.token, "tok-1");
    // A live turn with no App stamp cannot invent an installation.
    let live = live_turns(json!([{"id":"msg-1","turn_id":"tok-1"}]));
    let error = resolve_assistant_scope(Some(&live), None, None, None, None)
        .expect_err("no stamp must refuse");
    assert!(error.to_string().contains("install"), "{error}");
}

#[test]
fn operation_ids_are_stable_per_turn_action_and_input() {
    let input = json!({"query": "acme"});
    let first = derive_operation_id("msg-1", "customers.search", &input);
    assert_eq!(
        first,
        derive_operation_id("msg-1", "customers.search", &input)
    );
    assert_ne!(
        first,
        derive_operation_id("msg-2", "customers.search", &input)
    );
    assert_ne!(
        first,
        derive_operation_id("msg-1", "customers.show", &input)
    );
    assert_ne!(
        first,
        derive_operation_id("msg-1", "customers.search", &json!({"query": "other"}))
    );
    assert!(first.starts_with("op-"), "{first}");
}

#[test]
fn assistant_input_accepts_inline_and_at_file() {
    let dir = tempfile::tempdir().unwrap();
    let state = dir.path();
    assert_eq!(
        parse_assistant_input(state, r#"{"query":"acme"}"#).unwrap(),
        json!({"query":"acme"})
    );
    let file = dir.path().join("input.json");
    std::fs::write(&file, r#"{"limit":3}"#).unwrap();
    let at = format!("@{}", file.display());
    assert_eq!(
        parse_assistant_input(state, &at).unwrap(),
        json!({"limit":3})
    );
    assert_eq!(
        parse_assistant_input(state, file.to_str().unwrap()).unwrap(),
        json!({"limit":3})
    );
    assert!(parse_assistant_input(state, r#"[1,2]"#).is_err());
    assert!(parse_assistant_input(state, "{not json").is_err());
}
