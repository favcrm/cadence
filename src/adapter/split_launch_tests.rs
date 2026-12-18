use super::{build, require_split_launch_path, AdapterHooks, ProviderEnv};
use crate::store::Agent;
#[test]
fn actual_adapter_entrypoint_refuses_every_uncovered_provider_and_master() {
    // A managed Pi-family row is the one constructed seam — it is
    // covered separately below: build succeeds so `open` can reach the
    // fail-closed protected-prereq gate, but no launch can occur. Every
    // other provider/endpoint still refuses at construction.
    for (provider, endpoint) in [
        ("agy", "managed"),
        ("claude", "managed"),
        ("codex", "managed"),
        ("codex", "managed-ws"),
        ("devin", "cloud"),
    ] {
        for alias in ["master", "fixture-worker"] {
            let agent = Agent {
                alias: alias.into(),
                uid: format!("agt-{alias}"),
                provider: provider.into(),
                endpoint_kind: endpoint.into(),
                role: if alias == "master" {
                    "master"
                } else {
                    "worker"
                }
                .into(),
                team_role: None,
                cwd: "/tmp".into(),
                sandbox: "".into(),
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
                state: "registered".into(),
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
            let hooks = AdapterHooks {
                on_event: Box::new(|_, _| panic!("unsupported provider emitted traffic")),
                on_request: Box::new(|_| panic!("unsupported provider requested authority")),
            };
            let result = build(
                &agent,
                hooks,
                std::path::Path::new("/nonexistent/fixture.log"),
                &ProviderEnv::refusing_providers(),
                Some(21001),
            );
            let Err(error) = result else {
                panic!("{provider}/{endpoint}/{alias} constructed");
            };
            assert!(
                error.to_string().contains("protected agent-UID launch"),
                "{error}"
            );
        }
    }
}
/// A managed Pi-family row constructs under split so `open` reaches the
/// protected gate — but `open` itself must fail closed on the
/// unavailable external prerequisites. Construction is not launch
/// authority.
#[test]
fn managed_pi_family_constructs_but_open_fails_closed_on_prereqs() {
    for provider in ["pi", "omp"] {
        let agent = Agent {
            alias: "fixture-worker".into(),
            uid: "agt-fixture-worker".into(),
            provider: provider.into(),
            endpoint_kind: "managed".into(),
            role: "worker".into(),
            team_role: None,
            cwd: "/tmp".into(),
            sandbox: "".into(),
            instructions: None,
            thread_id: None,
            session_id: None,
            model: None,
            effort: None,
            pid: None,
            pid_start: None,
            endpoint: None,
            params: Some(serde_json::json!({"model":"devin/swe-2-high"})),
            model_selection: None,
            quota: None,
            generation: None,
            state: "registered".into(),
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
        let hooks = AdapterHooks {
            on_event: Box::new(|_, _| {}),
            on_request: Box::new(|_| {}),
        };
        // Bind a real settings store so open() reaches the protected
        // prerequisite gate instead of refusing on an unbound adapter.
        let dir = tempfile::tempdir().unwrap();
        let tracker = dir.path().join("pm");
        crate::issue::Pm::init(&tracker).unwrap();
        let store = std::sync::Arc::new(
            crate::store::Store::open(&dir.path().join("cadence.sqlite3")).unwrap(),
        );
        let mut settings = store.import_legacy_settings(&tracker).unwrap();
        settings.doc.pi = Some(
            serde_json::from_value(serde_json::json!({
                "models": { "allow": ["devin/swe-2-high"] }
            }))
            .unwrap(),
        );
        store
            .save_settings(settings.revision, settings.doc, "cad-1159-fixture")
            .unwrap();
        let env = ProviderEnv::refusing_providers().with_settings_store(store);
        env.set("CADENCE_PM_DIR", tracker.to_str().unwrap());
        let adapter = build(
            &agent,
            hooks,
            std::path::Path::new("/nonexistent/fixture.log"),
            &env,
            Some(21001),
        )
        .unwrap_or_else(|e| panic!("managed/{provider} constructs under split: {e}"));
        // open() must fail closed — the protected prerequisites are absent.
        let e = match adapter.open(&agent) {
            Err(e) => e,
            Ok(_) => panic!("{provider}: open succeeded with the prerequisites unavailable"),
        };
        // x86_64-linux reaches the fixed-supervisor gate; every other
        // target stops at the unsupported-target stub. Both are
        // fail-closed, and each asserts its own exact refusal rather than
        // accepting any earlier error.
        #[cfg(all(unix, target_os = "linux", target_arch = "x86_64"))]
        assert!(
            e.to_string()
                .contains("protected managed-Pi prerequisites unavailable"),
            "{provider}: {e}"
        );
        #[cfg(not(all(unix, target_os = "linux", target_arch = "x86_64")))]
        assert!(
            e.to_string()
                .contains("protected managed-Pi launch is Linux-only"),
            "{provider}: {e}"
        );
    }
}
#[test]
fn split_managed_and_remote_paths_refuse_before_constructors() {
    // The managed Pi family constructs; every other managed/remote
    // path refuses.
    for provider in ["pi", "omp"] {
        assert!(
            require_split_launch_path(Some(21001), provider, "managed").is_ok(),
            "{provider}/managed"
        );
    }
    for (provider, endpoint) in [
        ("agy", "managed"),
        ("claude", "managed"),
        ("codex", "managed"),
        ("codex", "managed-ws"),
        ("devin", "cloud"),
        ("pi", "managed-ws"),
        ("pi", "cloud"),
        ("pi", "unknown"),
        ("omp", "managed-ws"),
        ("omp", "cloud"),
        ("omp", "unknown"),
    ] {
        assert!(
            require_split_launch_path(Some(21001), provider, endpoint).is_err(),
            "{provider}/{endpoint}"
        );
        assert!(require_split_launch_path(None, provider, endpoint).is_ok());
    }
}
#[test]
fn pty_retains_its_own_profile_gate_and_fake_is_not_production_coverage() {
    assert!(require_split_launch_path(Some(21001), "devin", "pty").is_ok());
    assert!(require_split_launch_path(Some(21001), "claude", "pty").is_ok());
    assert!(require_split_launch_path(Some(21001), "pi", "fake").is_ok());
}
