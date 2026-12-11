use super::*;
use crate::store::{NewAgent, Store};
use serde_json::json;
use std::thread;

const SHA: &str = "0123456789abcdef0123456789abcdef01234567";

fn kickoff<'a>(message: &'a str, claim: &'a str) -> Kickoff<'a> {
    Kickoff {
        alias: "worker",
        issue_id: "CAD1460",
        assignment_id: "hla_00000000000000000000000000000001",
        worktree: "/absent",
        message_id: message,
        claim_id: claim,
        generation: 3,
        organization_id: "ws_report_driver",
        audience: "https://hosted-report.invalid",
        subject_id: Some("user_member"),
        issuer: Some("https://hosted-report.invalid"),
        profile_id: None,
        action: "dispatch",
        note: None,
        review: None,
        task_bundle: None,
    }
}

fn store_message(dir: &Path) -> Store {
    Store::open(&dir.join("cadence.sqlite3")).unwrap()
}

fn register(store: &Store, dir: &Path) {
    store
        .register_agent(&NewAgent {
            alias: "worker",
            provider: "fake",
            endpoint_kind: "managed",
            role: "worker",
            cwd: dir.to_str().unwrap(),
            sandbox: "read-only",
            instructions: None,
            params: None,
            team_role: None,
            model_policy: None,
        })
        .unwrap();
}

fn bind(dir: &Path, message: &str) {
    store_kickoff_binding(
        dir,
        "acme",
        "https://hosted-report.invalid",
        &kickoff(message, "hlc_00000000000000000000000000000001"),
        "do the work",
    )
    .unwrap();
}

fn file(dir: &Path, message: &str) -> Value {
    let bytes = fs::read(binding_path(dir, message).unwrap()).unwrap();
    serde_json::from_slice(&bytes).unwrap()
}

#[test]
fn kickoff_without_original_identity_is_not_persisted() {
    let dir = tempfile::tempdir().unwrap();
    for (subject, issuer) in [
        (None, None),
        (Some("user_member"), None),
        (None, Some("https://hosted-report.invalid")),
        (
            Some("invalid/subject"),
            Some("https://hosted-report.invalid"),
        ),
        (Some("user_member"), Some("invalid\nissuer")),
    ] {
        let mut binding = kickoff("missing-1", "hlc_00000000000000000000000000000001");
        binding.subject_id = subject;
        binding.issuer = issuer;
        assert!(store_kickoff_binding(
            dir.path(),
            "acme",
            "https://hosted-report.invalid",
            &binding,
            "do the work",
        )
        .is_err());
        assert!(!binding_path(dir.path(), "missing-1").unwrap().exists());
    }
}

#[test]
fn crash_gap_recovers_from_the_message_row_without_transport() {
    let dir = tempfile::tempdir().unwrap();
    bind(dir.path(), "gap-1");
    let store = store_message(dir.path());
    register(&store, dir.path());
    store
        .enqueue("worker", "do the work", None, "gap-1", "user")
        .unwrap();
    let message = match store.take_queued("worker").unwrap() {
        crate::store::Take::Message(message) => message,
        _ => panic!("expected a claimed message"),
    };
    store.mark_running("gap-1", "turn-1").unwrap();
    store
        .finish(
            &message,
            "completed",
            &json!({"status": "completed", "text": "landed", "sha": SHA}),
            None,
        )
        .unwrap();
    assert!(file(dir.path(), "gap-1")["pending_state"].is_null());
    let started = Instant::now();
    ReportDriver::new(dir.path())
        .tick(&store, Instant::now())
        .unwrap();
    assert!(started.elapsed() < Duration::from_millis(500));
    let saved = file(dir.path(), "gap-1");
    assert_eq!(saved["pending_state"], "result");
    assert_eq!(saved["pending_head"], SHA);
    assert!(saved["reported_state"].is_null());
    assert_eq!(saved["text"], "do the work");
    assert_eq!(store.message("gap-1").unwrap().unwrap().state, "completed");
}

#[test]
fn recovery_uses_the_durable_reported_revision_not_checkout_head() {
    for mode in ["missing", "invalid", "trailer", "explicit"] {
        let dir = tempfile::tempdir().unwrap();
        let repo = dir.path().join("checkout");
        fs::create_dir(&repo).unwrap();
        let git = |args: &[&str]| {
            let output = Command::new("git")
                .arg("-C")
                .arg(&repo)
                .args([
                    "-c",
                    "user.name=Synthetic revision proof",
                    "-c",
                    "user.email=revision@example.test",
                    "-c",
                    "commit.gpgsign=false",
                ])
                .args(args)
                .env("GIT_CONFIG_GLOBAL", "/dev/null")
                .env("GIT_CONFIG_NOSYSTEM", "1")
                .output()
                .unwrap();
            assert!(output.status.success(), "{:?}", output.stderr);
            String::from_utf8(output.stdout).unwrap().trim().to_string()
        };
        git(&["init", "--initial-branch=revision-proof"]);
        git(&["commit", "--allow-empty", "-m", "Original revision"]);
        let original = git(&["rev-parse", "HEAD"]);
        let mut binding = kickoff("revision-1", "hlc_00000000000000000000000000000001");
        binding.worktree = repo.to_str().unwrap();
        store_kickoff_binding(
            dir.path(),
            "acme",
            "https://hosted-report.invalid",
            &binding,
            "do the work",
        )
        .unwrap();
        let store = store_message(dir.path());
        register(&store, &repo);
        store
            .enqueue("worker", "do the work", None, "revision-1", "user")
            .unwrap();
        let message = match store.take_queued("worker").unwrap() {
            crate::store::Take::Message(message) => message,
            _ => panic!("expected a claimed message"),
        };
        store.mark_running("revision-1", "turn-1").unwrap();
        let result = match mode {
            "missing" => json!({"text": "Completed without reporting a revision"}),
            "invalid" => json!({"sha": "not-a-revision", "text": format!("SHA: {original}")}),
            "trailer" => json!({"text": format!("Completed\nSHA: {original}")}),
            "explicit" => json!({"sha": original, "text": format!("SHA: {}", "f".repeat(40))}),
            _ => unreachable!(),
        };
        store.finish(&message, "completed", &result, None).unwrap();
        git(&["commit", "--allow-empty", "-m", "Later unrelated revision"]);
        assert_ne!(git(&["rev-parse", "HEAD"]), original);
        ReportDriver::new(dir.path())
            .tick(&store, Instant::now())
            .unwrap();
        let pending = file(dir.path(), "revision-1");
        if matches!(mode, "missing" | "invalid") {
            assert_eq!(pending["pending_state"], "failed", "{mode}");
            assert!(pending["pending_head"].is_null(), "{mode}");
        } else {
            assert_eq!(pending["pending_state"], "result", "{mode}");
            assert_eq!(pending["pending_head"], original, "{mode}");
        }
        assert_eq!(
            store.message("revision-1").unwrap().unwrap().result,
            Some(result)
        );
    }
}

#[test]
fn cancelled_and_reconciled_rows_report_and_unknown_does_not() {
    let dir = tempfile::tempdir().unwrap();
    let store = store_message(dir.path());
    register(&store, dir.path());
    bind(dir.path(), "cancel-1");
    store
        .enqueue("worker", "queued work", None, "cancel-1", "user")
        .unwrap();
    store
        .cancel("cancel-1", "operator", Some("dropped"))
        .unwrap();
    bind(dir.path(), "unknown-1");
    store
        .enqueue("worker", "lost", None, "unknown-1", "user")
        .unwrap();
    let lost = match store.take_queued("worker").unwrap() {
        crate::store::Take::Message(message) => message,
        _ => panic!("expected a claimed message"),
    };
    store.mark_running("unknown-1", "turn-2").unwrap();
    store
        .finish(
            &lost,
            "unknown",
            &json!({"status": "unknown", "text": ""}),
            Some("lost"),
        )
        .unwrap();
    ReportDriver::new(dir.path())
        .tick(&store, Instant::now())
        .unwrap();
    assert_eq!(file(dir.path(), "cancel-1")["pending_state"], "failed");
    assert!(file(dir.path(), "cancel-1")["pending_head"].is_null());
    assert!(file(dir.path(), "unknown-1")["pending_state"].is_null());
    store
        .reconcile(
            "unknown-1",
            "completed",
            Some("checked"),
            "operator",
            Some(SHA),
        )
        .unwrap();
    ReportDriver::new(dir.path())
        .tick(&store, Instant::now())
        .unwrap();
    let reconciled = file(dir.path(), "unknown-1");
    assert_eq!(reconciled["pending_state"], "result");
    assert_eq!(reconciled["pending_head"], SHA);
    let row = store.message("unknown-1").unwrap().unwrap();
    assert_eq!(row.state, "completed");
    assert_eq!(row.result.as_ref().unwrap()["sha"], SHA);
}

#[test]
fn a_matching_receipt_is_accepted_and_a_fence_is_not() {
    let prepared = Prepared {
        org: "acme".to_string(),
        endpoint: "https://hosted-report.invalid".to_string(),
        organization_id: "ws_report_driver".to_string(),
        assignment_id: "hla_00000000000000000000000000000001".to_string(),
        claim_id: "hlc_00000000000000000000000000000001".to_string(),
        generation: 3,
        pending_state: "result".to_string(),
        pending_head: Some(SHA.to_string()),
        body: json!({}),
        work_kind: None,
        subject_id: Some("user_member".to_string()),
        issuer: Some("https://hosted-report.invalid".to_string()),
    };
    let receipt = |sha: Value, state: &str| {
        json!({
            "version": VERSION,
            "assignment_id": "hla_00000000000000000000000000000001",
            "organization_id": "ws_report_driver",
            "issue_id": "CAD1460",
            "action": "dispatch",
            "execution": "local",
            "state": state,
            "generation": 3,
            "claim_id": "hlc_00000000000000000000000000000001",
            "target": Value::Null,
            "created_by_subject_id": "user_member",
            "client_agent_id": Value::Null,
            "guidance": Value::Null,
            "reported_head_sha": sha,
            "text": Value::Null,
        })
    };
    assert!(matches!(
        classify_reply(&prepared, 200, &receipt(json!(SHA), "result")).unwrap(),
        ReportAck::Accepted
    ));
    assert!(classify_reply(
        &prepared,
        200,
        &receipt(json!("aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa"), "result")
    )
    .is_err());
    assert!(matches!(
        classify_reply(&prepared, 409, &json!({"code": "fenced"})).unwrap(),
        ReportAck::Fenced
    ));
    let dir = tempfile::tempdir().unwrap();
    bind(dir.path(), "fence-1");
    let path = binding_path(dir.path(), "fence-1").unwrap();
    let mut binding = read_kickoff_file(&path).unwrap().unwrap();
    binding.pending_state = Some("result".to_string());
    binding.pending_head = Some(SHA.to_string());
    write_kickoff_file(&path, &binding).unwrap();
    mark_fenced(&path).unwrap();
    let saved = file(dir.path(), "fence-1");
    assert!(saved["reported_state"].is_null());
    assert_eq!(saved["settled"], true);
    assert_eq!(saved["pending_head"], SHA);
}

#[test]
fn concurrent_different_claims_cannot_overwrite_the_first() {
    let dir = tempfile::tempdir().unwrap();
    let state = dir.path().to_path_buf();
    let left = "hlc_00000000000000000000000000000001";
    let right = "hlc_00000000000000000000000000000002";
    let left_ok = std::sync::atomic::AtomicUsize::new(0);
    let right_ok = std::sync::atomic::AtomicUsize::new(0);
    thread::scope(|scope| {
        for index in 0..8 {
            let state = state.clone();
            let left_ok = &left_ok;
            let right_ok = &right_ok;
            scope.spawn(move || {
                let claim = if index % 2 == 0 { left } else { right };
                let saved = store_kickoff_binding(
                    &state,
                    "acme",
                    "https://hosted-report.invalid",
                    &kickoff("race-1", claim),
                    "do the work",
                );
                if saved.is_ok() {
                    let counter = if claim == left { left_ok } else { right_ok };
                    counter.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                }
            });
        }
    });
    let saved = file(dir.path(), "race-1");
    let claim = saved["claim_id"].as_str().unwrap();
    assert!(claim == left || claim == right);
    assert_eq!(saved["text"], "do the work");
    assert_eq!(saved["generation"], 3);
    if claim == left {
        assert!(left_ok.load(std::sync::atomic::Ordering::SeqCst) > 0);
        assert_eq!(right_ok.load(std::sync::atomic::Ordering::SeqCst), 0);
    } else {
        assert!(right_ok.load(std::sync::atomic::Ordering::SeqCst) > 0);
        assert_eq!(left_ok.load(std::sync::atomic::Ordering::SeqCst), 0);
    }
}

#[test]
fn hosted_binding_target_reads_only_a_live_file() {
    let dir = tempfile::tempdir().unwrap();
    assert!(hosted_binding_target(dir.path(), "target-1")
        .unwrap()
        .is_none());
    bind(dir.path(), "target-1");
    let target = hosted_binding_target(dir.path(), "target-1")
        .unwrap()
        .unwrap();
    assert_eq!(target.org, "acme");
    assert_eq!(target.endpoint, "https://hosted-report.invalid");
    assert_eq!(target.organization_id, "ws_report_driver");
    let path = binding_path(dir.path(), "target-1").unwrap();
    let mut value: Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
    value["reported_state"] = json!("result");
    fs::write(&path, serde_json::to_vec_pretty(&value).unwrap()).unwrap();
    assert!(hosted_binding_target(dir.path(), "target-1")
        .unwrap()
        .is_none());
    value["reported_state"] = Value::Null;
    value["settled"] = json!(true);
    fs::write(&path, serde_json::to_vec_pretty(&value).unwrap()).unwrap();
    assert!(hosted_binding_target(dir.path(), "target-1")
        .unwrap()
        .is_none());
}

// CAD-2149, independent acceptance: the assignment ending removes ITS
// credential file and only that one, whichever way it ends.
#[test]
fn ending_an_assignment_removes_only_its_own_agent_credential_file() {
    use std::os::unix::fs::PermissionsExt;
    let dir = tempfile::tempdir().unwrap();
    let plant = |message: &str| {
        bind(dir.path(), message);
        let path = agent_credential_path(dir.path(), message).unwrap();
        fs::write(&path, b"{}").unwrap();
        fs::set_permissions(&path, fs::Permissions::from_mode(0o600)).unwrap();
        path
    };
    let (fenced, accepted, live) = (
        plant("end-fenced"),
        plant("end-accepted"),
        plant("end-live"),
    );
    mark_fenced(&binding_path(dir.path(), "end-fenced").unwrap()).unwrap();
    assert!(!fenced.exists() && accepted.exists() && live.exists());
    mark_accepted(&binding_path(dir.path(), "end-accepted").unwrap(), "result").unwrap();
    assert!(
        !accepted.exists(),
        "an accepted final report left its credential"
    );
    assert!(live.exists(), "another assignment's credential was removed");
    assert!(hosted_binding_target(dir.path(), "end-fenced")
        .unwrap()
        .is_none());
    assert!(hosted_binding_target(dir.path(), "end-accepted")
        .unwrap()
        .is_none());
    assert!(hosted_binding_target(dir.path(), "end-live")
        .unwrap()
        .is_some());
}

#[test]
fn cad2584_private_app_package_custody_pins_digest_and_cleans_up_on_settle() {
    let dir = tempfile::tempdir().unwrap();
    bind(dir.path(), "pkg-1");
    let zip_bytes = b"PK\x03\x04synthetic-private-app-zip";
    let install_id = "install_demo123";
    let expected_digest = format!("sha256:{}", "a".repeat(64));

    // Target pins require install_id and reject malformed filenames or non-ZIP bytes.
    assert!(store_private_app_package(
        dir.path(),
        "pkg-1",
        "pkg_ref_1",
        "../evil.zip",
        zip_bytes,
        None,
        None,
        None,
    )
    .is_err());
    assert!(store_private_app_package(
        dir.path(),
        "pkg-1",
        "pkg_ref_1",
        "app.zip",
        b"not-a-zip",
        None,
        None,
        None,
    )
    .is_err());
    assert!(store_private_app_package(
        dir.path(),
        "pkg-1",
        "pkg_ref_1",
        "app.zip",
        zip_bytes,
        None,
        Some(&expected_digest),
        None,
    )
    .is_err());

    let custody = store_private_app_package(
        dir.path(),
        "pkg-1",
        "pkg_ref_1",
        "app-v1.zip",
        zip_bytes,
        Some(install_id),
        Some(&expected_digest),
        Some("c1:gen1"),
    )
    .unwrap();
    assert_eq!(custody.artifact_ref, "pkg_ref_1");
    assert_eq!(custody.zip_sha256, sha256_prefixed(zip_bytes));

    // Exact repeat is idempotent; conflicting repeat refuses.
    assert_eq!(
        store_private_app_package(
            dir.path(),
            "pkg-1",
            "pkg_ref_1",
            "app-v1.zip",
            zip_bytes,
            Some(install_id),
            Some(&expected_digest),
            Some("c1:gen1"),
        )
        .unwrap(),
        custody
    );
    assert!(store_private_app_package(
        dir.path(),
        "pkg-1",
        "pkg_ref_2",
        "app-v1.zip",
        zip_bytes,
        Some(install_id),
        Some(&expected_digest),
        Some("c1:gen1"),
    )
    .is_err());

    // Wrong ref refused; matching ref returns verified bytes.
    assert!(read_private_app_package(dir.path(), "pkg-1", "wrong_ref").is_err());
    let (read_custody, read_bytes) =
        read_private_app_package(dir.path(), "pkg-1", "pkg_ref_1").unwrap();
    assert_eq!(read_custody, custody);
    assert_eq!(read_bytes, zip_bytes);

    // Tampered .zip fails SHA-256 verification.
    let zip_path = private_app_package_path(dir.path(), "pkg-1").unwrap();
    fs::write(&zip_path, b"PK\x03\x04tampered").unwrap();
    assert!(read_private_app_package(dir.path(), "pkg-1", "pkg_ref_1").is_err());

    // Restore good bytes, then settle: both .agent and .zip disappear.
    fs::write(&zip_path, zip_bytes).unwrap();
    assert!(read_private_app_package(dir.path(), "pkg-1", "pkg_ref_1").is_ok());
    mark_fenced(&binding_path(dir.path(), "pkg-1").unwrap()).unwrap();
    assert!(!zip_path.exists());
    assert!(read_private_app_package(dir.path(), "pkg-1", "pkg_ref_1").is_err());
}

#[test]
fn bundle_tools_policy_persists_validates_replay_and_merges_conservatively() {
    let dir = tempfile::tempdir().unwrap();
    let bundle = json!({
        "schema_version": "cadence-task-bundle.v1",
        "tools": {
            "allowed_apps": ["GitHub", "waba"],
            "enabled_tools": ["cadence_writes"],
            "disabled_tools": ["wiki", "memory_propose"]
        }
    });
    let mut ko = kickoff("msg-tools-1", "hlc_tools1");
    ko.task_bundle = Some(bundle);
    store_kickoff_binding(dir.path(), "acme", "https://acme.example", &ko, "go").unwrap();

    // Exact repeat passes idempotently; mismatched tools policy is refused.
    store_kickoff_binding(dir.path(), "acme", "https://acme.example", &ko, "go").unwrap();
    let mut altered = kickoff("msg-tools-1", "hlc_tools1");
    altered.task_bundle = Some(json!({
        "schema_version": "cadence-task-bundle.v1",
        "tools": { "allowed_apps": null, "enabled_tools": [], "disabled_tools": [] }
    }));
    assert!(
        store_kickoff_binding(dir.path(), "acme", "https://acme.example", &altered, "go").is_err()
    );

    let target = hosted_binding_target(dir.path(), "msg-tools-1")
        .unwrap()
        .unwrap();
    assert_eq!(
        target.bundle_tools,
        Some(BundleToolsPolicy {
            allowed_apps: Some(vec!["github".into(), "waba".into()]),
            enabled_tools: vec!["cadence_writes".into()],
            disabled_tools: vec!["wiki".into(), "memory_propose".into()],
        })
    );

    // Malformed non-object `tools`, non-array `disabled_tools`/`enabled_tools`, and non-array `allowed_apps` fail closed.
    assert_eq!(
        BundleToolsPolicy::from_task_bundle(Some(&json!({ "tools": "bad" }))),
        Some(BundleToolsPolicy::deny_all_mcp())
    );
    assert_eq!(
        BundleToolsPolicy::from_task_bundle(Some(&json!({
            "tools": { "allowed_apps": "github", "enabled_tools": "cadence_writes", "disabled_tools": "wiki" }
        }))),
        Some(BundleToolsPolicy::deny_all_mcp())
    );
    assert_eq!(
        BundleToolsPolicy::from_task_bundle(Some(&json!({ "tools": null }))),
        None
    );

    // Legacy `.bind` files without `bundle_tools` remain valid and yield `None`.
    bind(dir.path(), "msg-legacy-1");
    let legacy = hosted_binding_target(dir.path(), "msg-legacy-1")
        .unwrap()
        .unwrap();
    assert_eq!(legacy.bundle_tools, None);

    // Multi-turn merge intersects `allowed_apps` & `enabled_tools` and unions `disabled_tools`.
    let merged = BundleToolsPolicy::merge_restrictive(&[
        BundleToolsPolicy {
            allowed_apps: Some(vec!["github".into(), "waba".into()]),
            enabled_tools: vec!["cadence_writes".into(), "channels_post".into()],
            disabled_tools: vec!["wiki".into()],
        },
        BundleToolsPolicy {
            allowed_apps: Some(vec!["waba".into(), "crm".into()]),
            enabled_tools: vec!["cadence_writes".into()],
            disabled_tools: vec!["mail".into()],
        },
    ]);
    assert_eq!(merged.allowed_apps, Some(vec!["waba".to_string()]));
    assert_eq!(merged.enabled_tools, vec!["cadence_writes".to_string()]);
    assert_eq!(
        merged.disabled_tools,
        vec!["wiki".to_string(), "mail".to_string()]
    );
}
