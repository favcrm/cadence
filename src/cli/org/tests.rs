use super::*;
use std::os::unix::fs::PermissionsExt;
use std::sync::Mutex;

pub(in crate::cli) const EP_A: &str = "https://alpha.cadencecloud.app";
const EP_B: &str = "https://beta.cadencecloud.app";

pub(in crate::cli) static RESOLVE_ENV: Mutex<()> = Mutex::new(());

pub(in crate::cli) struct EnvGuard {
    home: tempfile::TempDir,
    saved: Vec<(&'static str, Option<std::ffi::OsString>)>,
}

impl EnvGuard {
    pub(in crate::cli) fn bare() -> Self {
        let home = tempfile::tempdir().unwrap();
        let saved = [
            "HOME",
            "XDG_CONFIG_HOME",
            "XDG_STATE_HOME",
            "CADENCE_ALIAS",
            "CADENCE_ORG",
            "CADENCE_STATE_DIR",
            "CADENCE_PM_DIR",
            "CADENCE_HOME",
            "CADENCE_PROFILE",
            "CADENCE_SOCKET",
        ]
        .into_iter()
        .map(|name| {
            let was = std::env::var_os(name);
            std::env::remove_var(name);
            (name, was)
        })
        .collect();
        std::env::set_var("HOME", home.path());
        std::env::set_var("XDG_CONFIG_HOME", home.path().join("config"));
        std::env::set_var("XDG_STATE_HOME", home.path().join("xdg-state"));
        // CAD-1922: a `HOME`/XDG-only environment with nothing in it
        // is a first run, which resolves `~/.cadence`. This fixture
        // models an EXISTING installation (ambient local state under
        // `XDG_STATE_HOME`), so it presents that installation's own
        // roots before anything resolves.
        std::fs::create_dir_all(home.path().join("xdg-state").join("cadence")).unwrap();
        std::fs::create_dir_all(home.path().join("config").join("cadence")).unwrap();
        Self { home, saved }
    }
    fn expected_state(&self) -> PathBuf {
        self.home.path().join("xdg-state").join("cadence")
    }
    fn registry_path(&self) -> PathBuf {
        std::env::var_os("XDG_CONFIG_HOME")
            .map(PathBuf::from)
            .unwrap()
            .join("cadence")
            .join("orgs.json")
    }
    pub(in crate::cli) fn write_registry(&self, registry: &Value) {
        let path = self.registry_path();
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, serde_json::to_vec_pretty(registry).unwrap()).unwrap();
    }
}

impl Drop for EnvGuard {
    fn drop(&mut self) {
        for (name, was) in self.saved.drain(..) {
            match was {
                Some(v) => std::env::set_var(name, v),
                None => std::env::remove_var(name),
            }
        }
    }
}

pub(in crate::cli) fn remote_registry(
    org: &str,
    endpoint: &str,
    org_id: &str,
    selected: bool,
) -> Value {
    json!({
        "selected": selected.then(|| json!({"org": org})),
        "connections": [{
            "selection": {"org": org},
            "destination": {"mode": "remote", "endpoint": endpoint, "org_id": org_id},
        }],
    })
}

// CAD-1988: a hosted session is read from its own stored file, not the
// absent legacy credential, and a bare call finds the only registered
// workspace. `auth_status_body` is the report seam; printing is trivial.
fn write_hosted_login(env: &EnvGuard, org: &str, org_id: &str, endpoint: &str) {
    let dir = env.home.path().join("config/cadence/remote-auth");
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o700)).unwrap();
    let path = dir.join(format!("cli-{org}.json"));
    let body = json!({
        "version": "hosted-cadence-auth.v1",
        "organization_id": org_id,
        "organization_slug": org,
        "audience": endpoint,
        "issuer": "https://issuer.example/original",
        "subject_id": "user_claimant",
        "capabilities": ["cli.read", "cli.write"],
        "access_token": format!("hct_{}", "a".repeat(43)),
        "expires_at": 4_000_000_000u64,
    });
    std::fs::write(&path, serde_json::to_vec(&body).unwrap()).unwrap();
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600)).unwrap();
}

#[test]
fn auth_status_reports_the_selected_hosted_session() {
    let _lock = RESOLVE_ENV.lock().unwrap_or_else(|e| e.into_inner());
    let env = EnvGuard::bare();
    env.write_registry(&remote_registry("acme", EP_A, "ws_alpha", true));
    write_hosted_login(&env, "acme", "ws_alpha", EP_A);
    let (report, code) = auth_status_body(None, None, None).unwrap();
    assert_eq!(report["state"], "access_valid_until_expiry");
    assert_eq!(report["live_verified"], false);
    assert_eq!(report["scopes"], json!(["cli.read", "cli.write"]));
    assert_eq!(code, 0);
}

#[test]
fn auth_status_finds_the_only_registered_hosted_session() {
    let _lock = RESOLVE_ENV.lock().unwrap_or_else(|e| e.into_inner());
    let env = EnvGuard::bare();
    env.write_registry(&remote_registry("acme", EP_A, "ws_alpha", false));
    write_hosted_login(&env, "acme", "ws_alpha", EP_A);
    let (report, code) = auth_status_body(None, None, None).unwrap();
    assert_eq!(report["state"], "access_valid_until_expiry");
    assert_eq!(code, 0);
}

#[test]
fn auth_status_refuses_several_hosted_workspaces_without_a_name() {
    let _lock = RESOLVE_ENV.lock().unwrap_or_else(|e| e.into_inner());
    let env = EnvGuard::bare();
    env.write_registry(&json!({
        "selected": null,
        "connections": [
            { "selection": { "org": "acme" },
              "destination": { "mode": "remote", "endpoint": EP_A, "org_id": "ws_alpha" } },
            { "selection": { "org": "beta" },
              "destination": { "mode": "remote", "endpoint": EP_B, "org_id": "ws_beta" } }
        ],
    }));
    let error = auth_status_body(None, None, None).unwrap_err();
    assert!(error.to_string().contains("--org"), "{error}");
}

#[test]
fn auth_status_reports_no_credential_for_a_hosted_workspace_without_one() {
    let _lock = RESOLVE_ENV.lock().unwrap_or_else(|e| e.into_inner());
    let env = EnvGuard::bare();
    env.write_registry(&remote_registry("acme", EP_A, "ws_alpha", true));
    let (report, code) = auth_status_body(None, None, None).unwrap();
    assert_eq!(report["state"], "no_credential");
    assert_eq!(code, 1);
}

// CAD-2009: independent integration acceptance; preserve these expectations.
#[test]
fn cad2009_home_registry_resolution_preserves_declared_root_refusals() {
    const CHILD: &str = "CAD2009_HOME_REGISTRY_CASE";
    const ROOT: &str = "CAD2009_HOME_REGISTRY_FIXTURE";
    const DONE: &str = "CAD2009_HOME_REGISTRY_CHILD_EXERCISED";
    const TEST: &str =
        "cli::org::tests::cad2009_home_registry_resolution_preserves_declared_root_refusals";

    let Some(case) = std::env::var_os(CHILD) else {
        for case in [
            "all-unset",
            "xdg-only",
            "cadence-home-only",
            "invalid-cadence-home-only",
            "invalid-cadence-home-xdg",
            "symlink-cadence-home-only",
            "symlink-cadence-home-xdg",
            "relative-home-xdg",
            "sandbox-invalid-base-xdg",
            "sandbox-no-home-xdg",
            "sandbox-overlap-xdg",
            "sandbox-valid",
            "fresh-exported-xdg",
        ] {
            let fixture = tempfile::tempdir().unwrap();
            let mut command = std::process::Command::new(std::env::current_exe().unwrap());
            command
                .args(["--exact", TEST, "--nocapture", "--test-threads=1"])
                .env_clear()
                .env(CHILD, case)
                .env(ROOT, fixture.path())
                .env("PATH", "/usr/bin:/bin")
                .current_dir(fixture.path())
                .stdin(std::process::Stdio::null());
            let output = cadence_agent::reaper::output(&mut command).unwrap();
            assert!(
                output.status.success(),
                "case {case}: stdout={} stderr={}",
                String::from_utf8_lossy(&output.stdout),
                String::from_utf8_lossy(&output.stderr)
            );
            assert!(
                String::from_utf8_lossy(&output.stdout).contains(DONE),
                "case {case}: the exact child acceptance did not execute"
            );
        }
        return;
    };
    let case = case.to_str().unwrap();
    let root = PathBuf::from(std::env::var_os(ROOT).unwrap());
    let home = root.join("home");
    let xdg = root.join("xdg");
    let install = root.join("install");
    let base = root.join("sandboxes");
    let sandbox = base.join("marked");
    std::fs::create_dir_all(&home).unwrap();
    std::fs::create_dir_all(&xdg).unwrap();
    std::fs::create_dir_all(&sandbox).unwrap();
    std::fs::write(sandbox.join(".cadence-sandbox"), br#"{"name":"marked"}"#).unwrap();

    let write_local = |config: &Path, name: &str| {
        std::fs::create_dir_all(config).unwrap();
        let raw = serde_json::to_vec(&json!({
            "selected": {"org": name},
            "connections": [{
                "selection": {"org": name},
                "destination": {
                    "mode": "local",
                    "state_dir": root.join("unused-state"),
                    "tracker_dir": root.join("unused-tracker")
                }
            }]
        }))
        .unwrap();
        let path = config.join("orgs.json");
        std::fs::write(&path, &raw).unwrap();
        (path, raw)
    };
    let mut originals = vec![
        write_local(&install.join("config"), "home-fixture"),
        write_local(&sandbox.join("config"), "sandbox-fixture"),
    ];
    if case != "fresh-exported-xdg" {
        originals.push(write_local(&xdg.join("cadence"), "xdg-fixture"));
    }
    std::os::unix::fs::symlink(&install, root.join("linked-install")).unwrap();

    // All environment changes below occur only in this isolated child.
    if !matches!(
        case,
        "all-unset"
            | "cadence-home-only"
            | "invalid-cadence-home-only"
            | "symlink-cadence-home-only"
    ) {
        std::env::set_var("XDG_CONFIG_HOME", &xdg);
    }
    match case {
        "cadence-home-only" => std::env::set_var("CADENCE_HOME", &install),
        "invalid-cadence-home-only" | "invalid-cadence-home-xdg" => {
            std::env::set_var("CADENCE_HOME", "relative-install");
        }
        "symlink-cadence-home-only" | "symlink-cadence-home-xdg" => {
            std::env::set_var("CADENCE_HOME", root.join("linked-install"));
        }
        "relative-home-xdg" => std::env::set_var("HOME", "relative-home"),
        "sandbox-invalid-base-xdg" => {
            std::env::set_var("CADENCE_PROFILE", "sandbox:marked");
            std::env::set_var("CADENCE_SANDBOX_ROOT", "relative-base");
        }
        "sandbox-no-home-xdg" | "sandbox-overlap-xdg" | "sandbox-valid" => {
            std::env::set_var("CADENCE_PROFILE", "sandbox:marked");
            std::env::set_var("CADENCE_SANDBOX_ROOT", &base);
            if case != "sandbox-no-home-xdg" {
                std::env::set_var("HOME", &home);
            }
            if case == "sandbox-overlap-xdg" {
                std::env::set_var("CADENCE_HOME", &sandbox);
            }
        }
        "fresh-exported-xdg" => std::env::set_var("HOME", &home),
        "all-unset" | "xdg-only" => {}
        _ => panic!("unknown case {case}"),
    }

    let expected = match case {
        "xdg-only" => Some((xdg.join("cadence"), Some("xdg-fixture"))),
        "cadence-home-only" => Some((install.join("config"), Some("home-fixture"))),
        "sandbox-valid" => Some((sandbox.join("config"), Some("sandbox-fixture"))),
        "fresh-exported-xdg" => Some((home.join(".cadence/config"), None)),
        _ => None,
    };
    let allowed_login_lock = expected
        .as_ref()
        .filter(|(_, selected)| selected.is_some())
        .map(|(config, _)| config.join("orgs.lock"));
    if let Some((config, selected)) = expected {
        assert_eq!(cadence_agent::home::config_dir().unwrap(), config, "{case}");
        assert_eq!(
            selected_org_readonly().unwrap().as_deref(),
            selected,
            "{case}"
        );
        for (path, _) in &originals {
            assert!(
                !path.parent().unwrap().join("orgs.lock").exists(),
                "{case}: read-only selection created a registry lock"
            );
        }
        // Every stored fixture is local: this must not need credentials.
        assert!(saved_login_token(None).unwrap().is_none(), "{case}");
    } else if case == "all-unset" {
        assert!(cadence_agent::home::config_dir().is_err());
        assert!(selected_org_readonly().unwrap().is_none());
        assert!(saved_login_token(None).unwrap().is_none());
    } else {
        assert!(cadence_agent::home::config_dir().is_err(), "{case}");
        assert!(
            selected_org_readonly().is_err(),
            "{case}: reported no saved org"
        );
        assert!(
            saved_login_token(None).is_err(),
            "{case}: silently went anonymous"
        );
    }
    for (path, raw) in originals {
        assert_eq!(std::fs::read(&path).unwrap(), raw, "{case}");
        let lock = path.parent().unwrap().join("orgs.lock");
        if lock.exists() {
            assert_eq!(
                allowed_login_lock.as_deref(),
                Some(lock.as_path()),
                "{case}: saved-login inspection created a lock outside its valid selected root"
            );
        }
    }
    assert!(!home.join(".cadence").exists(), "{case}");
    assert!(!home.join("pm").exists(), "{case}");
    assert!(!root.join("unused-state").exists(), "{case}");
    assert!(!root.join("unused-tracker").exists(), "{case}");
    assert!(!root.join("relative-install").exists(), "{case}");
    assert!(!root.join("relative-home").exists(), "{case}");
    assert!(!root.join("relative-base").exists(), "{case}");
    if case == "fresh-exported-xdg" {
        assert!(!xdg.join("cadence").exists());
    }
    println!("{DONE}");
}

#[test]
fn explicit_remote_org_without_a_registry_is_refused_not_local() {
    let _lock = RESOLVE_ENV.lock().unwrap_or_else(|e| e.into_inner());
    let _env = EnvGuard::bare();
    let err = resolve(Some("ghost"), None, None).unwrap_err();
    assert!(err.to_string().contains("org 'ghost'"), "{err}");
    std::env::set_var("CADENCE_ORG", "ghost");
    let err = resolve(None, None, None).unwrap_err();
    assert!(err.to_string().contains("org 'ghost'"), "{err}");
}

#[test]
fn no_org_without_a_registry_still_resolves_local() {
    let _lock = RESOLVE_ENV.lock().unwrap_or_else(|e| e.into_inner());
    let env = EnvGuard::bare();
    let resolved = resolve(None, None, None).unwrap();
    match resolved {
        Resolved::Local(dir) => assert_eq!(dir, env.expected_state(), "{dir:?}"),
        Resolved::Remote(_) => panic!("ambient local resolved remote"),
    }
}

#[test]
fn explicit_local_is_the_built_in_destination() {
    let _lock = RESOLVE_ENV.lock().unwrap_or_else(|e| e.into_inner());
    let env = EnvGuard::bare();
    let resolved = resolve(Some("local"), None, None).unwrap();
    match resolved {
        Resolved::Local(dir) => assert_eq!(dir, env.expected_state()),
        Resolved::Remote(_) => panic!("local resolved remote"),
    }
    env.write_registry(&json!({
        "selected": null,
        "connections": [{
            "selection": {"org": "local"},
            "destination": {
                "mode": "local",
                "state_dir": "/org/state",
                "tracker_dir": "/org/tracker",
            },
        }],
    }));
    let resolved = resolve(Some("local"), None, None).unwrap();
    match resolved {
        Resolved::Local(dir) => assert_eq!(dir, PathBuf::from("/org/state")),
        Resolved::Remote(_) => panic!("registered local resolved remote"),
    }
}

#[test]
fn explicit_org_names_a_registered_remote() {
    let _lock = RESOLVE_ENV.lock().unwrap_or_else(|e| e.into_inner());
    let env = EnvGuard::bare();
    env.write_registry(&remote_registry("acme", EP_A, "ws_alpha", false));
    let resolved = resolve(Some("acme"), None, None).unwrap();
    match resolved {
        Resolved::Remote(target) => {
            assert_eq!(target.org, "acme");
            assert_eq!(target.endpoint, EP_A);
            assert_eq!(target.org_id, "ws_alpha");
        }
        Resolved::Local(_) => panic!("remote org resolved local"),
    }
}

#[test]
fn unknown_explicit_org_in_a_real_registry_is_refused() {
    let _lock = RESOLVE_ENV.lock().unwrap_or_else(|e| e.into_inner());
    let env = EnvGuard::bare();
    env.write_registry(&remote_registry("acme", EP_A, "ws_alpha", false));
    let err = resolve(Some("ghost"), None, None).unwrap_err();
    assert!(err.to_string().contains("org 'ghost'"), "{err}");
}

#[test]
fn cadence_org_env_names_a_registered_remote() {
    let _lock = RESOLVE_ENV.lock().unwrap_or_else(|e| e.into_inner());
    let env = EnvGuard::bare();
    env.write_registry(&remote_registry("acme", EP_A, "ws_alpha", false));
    std::env::set_var("CADENCE_ORG", "acme");
    match resolve(None, None, None).unwrap() {
        Resolved::Remote(target) => assert_eq!(target.org, "acme"),
        Resolved::Local(_) => panic!("CADENCE_ORG remote resolved local"),
    }
}

#[test]
fn managed_and_pinned_callers_keep_their_existing_refusals() {
    let _lock = RESOLVE_ENV.lock().unwrap_or_else(|e| e.into_inner());
    let env = EnvGuard::bare();
    env.write_registry(&remote_registry("acme", EP_A, "ws_alpha", true));
    std::env::set_var("CADENCE_ALIAS", "worker-1");
    assert!(resolve(Some("acme"), None, None).is_err());
    let resolved = resolve(None, None, None).unwrap();
    assert!(matches!(resolved, Resolved::Local(_)));
    std::env::remove_var("CADENCE_ALIAS");
    std::env::set_var("CADENCE_STATE_DIR", "/pinned/state");
    assert!(resolve(Some("acme"), None, None).is_err());
    let resolved = resolve(None, None, None).unwrap();
    match resolved {
        Resolved::Local(dir) => assert_eq!(dir, PathBuf::from("/pinned/state")),
        Resolved::Remote(_) => panic!("pinned caller resolved remote"),
    }
}

#[test]
fn changed_endpoint_or_org_id_replaces_the_stale_binding() {
    // A verified grant for the same slug is authoritative: a recreated
    // or rotated workspace re-points the stored remote instead of
    // requiring a manual registry edit.
    let mut registry = Registry::default();
    apply_record_remote(&mut registry, "alpha", EP_A, "ws_alpha", false).unwrap();
    apply_record_remote(&mut registry, "alpha", EP_B, "ws_alpha", false).unwrap();
    assert_eq!(registry.connections.len(), 1);
    assert_remote(&registry, "alpha", EP_B, "ws_alpha");

    apply_record_remote(&mut registry, "alpha", EP_A, "ws_other", false).unwrap();
    assert_eq!(registry.connections.len(), 1);
    assert_remote(&registry, "alpha", EP_A, "ws_other");
}

#[test]
fn identical_relogin_is_idempotent() {
    let mut registry = Registry::default();
    apply_record_remote(&mut registry, "alpha", EP_A, "ws_alpha", false).unwrap();
    apply_record_remote(&mut registry, "alpha", EP_A, "ws_alpha", false).unwrap();
    assert_eq!(registry.connections.len(), 1);
    assert_remote(&registry, "alpha", EP_A, "ws_alpha");
}

#[test]
fn local_name_collision_is_still_refused() {
    let mut registry = Registry::default();
    registry.connections.push(Connection {
        selection: Selection {
            org: "alpha".into(),
        },
        destination: Destination::Local {
            state_dir: "/local/state".into(),
            tracker_dir: "/local/tracker".into(),
        },
    });
    let error = apply_record_remote(&mut registry, "alpha", EP_A, "ws_alpha", false)
        .expect_err("local row must not be replaced");
    assert!(
        error.to_string().contains("exists as a local connection"),
        "{error}"
    );
    assert_eq!(registry.connections.len(), 1);
    assert!(matches!(
        registry.connections[0].destination,
        Destination::Local { .. }
    ));
}

#[test]
fn replacement_leaves_other_orgs_and_the_default_untouched() {
    let mut registry = Registry::default();
    apply_record_remote(&mut registry, "beta", EP_B, "ws_beta", true).unwrap();
    apply_record_remote(&mut registry, "alpha", EP_A, "ws_alpha", false).unwrap();

    let selected = apply_record_remote(&mut registry, "alpha", EP_A, "ws_other", false).unwrap();
    assert!(!selected.1, "replacement without --use must not select");
    assert_eq!(
        registry.selected.as_ref().map(|s| s.org.as_str()),
        Some("beta")
    );
    assert_remote(&registry, "alpha", EP_A, "ws_other");
    assert_remote(&registry, "beta", EP_B, "ws_beta");
}

#[test]
fn replacing_the_selected_org_keeps_it_selected_and_use_can_move_it() {
    let mut registry = Registry::default();
    apply_record_remote(&mut registry, "alpha", EP_A, "ws_alpha", true).unwrap();
    let replaced = apply_record_remote(&mut registry, "alpha", EP_A, "ws_other", false).unwrap();
    assert!(replaced.1, "an already selected org stays selected");
    assert_eq!(
        registry.selected.as_ref().map(|s| s.org.as_str()),
        Some("alpha")
    );

    apply_record_remote(&mut registry, "beta", EP_B, "ws_beta", false).unwrap();
    apply_record_remote(&mut registry, "beta", EP_B, "ws_beta2", true).unwrap();
    assert_eq!(
        registry.selected.as_ref().map(|s| s.org.as_str()),
        Some("beta")
    );
}

#[test]
fn registry_write_succeeds_when_the_config_directory_cannot_be_opened_for_read() {
    // persist publishes the registry; a write+execute-only config dir
    // cannot be opened for the fsync, but must not turn a published
    // binding into a failed login that skips the credential save.
    let _lock = RESOLVE_ENV.lock().unwrap_or_else(|e| e.into_inner());
    let env = EnvGuard::bare();
    env.write_registry(&remote_registry("alpha", EP_A, "ws_alpha", true));
    let dir = env.registry_path().parent().unwrap().to_path_buf();
    std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o300)).unwrap();

    let stored = record_remote("alpha", EP_A, "ws_other", false, || Ok(())).unwrap();
    std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o700)).unwrap();

    assert_eq!(stored["destination"]["org_id"], "ws_other");
    let raw: Value = serde_json::from_slice(&std::fs::read(env.registry_path()).unwrap()).unwrap();
    assert_eq!(raw["connections"][0]["destination"]["org_id"], "ws_other");
}

#[test]
fn failed_credential_commit_restores_the_previous_binding() {
    let _lock = RESOLVE_ENV.lock().unwrap_or_else(|e| e.into_inner());
    let env = EnvGuard::bare();
    let previous = remote_registry("alpha", EP_A, "ws_alpha", true);
    env.write_registry(&previous);

    let error = record_remote("alpha", EP_A, "ws_other", false, || {
        Err(Error::rejected("credential write refused"))
    })
    .expect_err("a failed credential save must fail the login");
    assert!(
        error.to_string().contains("credential write refused"),
        "{error}"
    );

    let stored: Value =
        serde_json::from_slice(&std::fs::read(env.registry_path()).unwrap()).unwrap();
    assert_eq!(stored, previous, "the previous binding must be restored");
}

#[test]
fn failed_credential_commit_restores_a_compact_registry_verbatim() {
    // read_registry accepts a compact file up to 64 KiB, but write
    // pretty-prints. A compact registry just under the read cap can be
    // impossible to reserialize; rollback must put the original bytes
    // back instead of failing after the replacement was published.
    let _lock = RESOLVE_ENV.lock().unwrap_or_else(|e| e.into_inner());
    let env = EnvGuard::bare();
    let long_id = format!("ws_{}", "a".repeat(196));
    let mut compact = None;
    for endpoint_len in 64_000..=65_400 {
        let registry = Registry {
            selected: Some(Selection {
                org: "alpha".into(),
            }),
            connections: vec![Connection {
                selection: Selection {
                    org: "alpha".into(),
                },
                destination: Destination::Remote {
                    endpoint: format!("https://{}.test", "a".repeat(endpoint_len)),
                    org_id: long_id.clone(),
                },
            }],
        };
        let raw = serde_json::to_vec(&registry).unwrap();
        if raw.len() <= 65536 && serde_json::to_vec_pretty(&registry).unwrap().len() > 65536 {
            compact = Some(raw);
            break;
        }
    }
    let compact = compact.expect("no compact registry crosses the pretty-print cap");
    let path = env.registry_path();
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(&path, &compact).unwrap();

    let error = record_remote("alpha", EP_A, "ws_new", false, || {
        Err(Error::rejected("credential write refused"))
    })
    .expect_err("a failed credential save must fail the login");
    assert!(
        error.to_string().contains("credential write refused"),
        "{error}"
    );
    assert_eq!(
        std::fs::read(&path).unwrap(),
        compact,
        "rollback must restore the compact registry bytes verbatim"
    );
}

#[test]
fn successful_relogin_commits_the_credential_after_replacing() {
    let _lock = RESOLVE_ENV.lock().unwrap_or_else(|e| e.into_inner());
    let env = EnvGuard::bare();
    env.write_registry(&remote_registry("alpha", EP_A, "ws_alpha", true));
    let mut committed = false;

    let stored = record_remote("alpha", EP_A, "ws_other", false, || {
        committed = true;
        Ok(())
    })
    .unwrap();
    assert!(committed);
    assert_eq!(stored["destination"]["org_id"], "ws_other");
    assert_eq!(stored["selected"], true);

    let raw: Value = serde_json::from_slice(&std::fs::read(env.registry_path()).unwrap()).unwrap();
    assert_eq!(raw["connections"][0]["destination"]["org_id"], "ws_other");
    assert_eq!(raw["connections"][0]["destination"]["endpoint"], EP_A);
}

fn assert_remote(registry: &Registry, org: &str, endpoint: &str, org_id: &str) {
    let stored = registry
        .connections
        .iter()
        .find(|c| c.selection.org == org)
        .unwrap_or_else(|| panic!("{org} is missing from the registry"));
    match &stored.destination {
        Destination::Remote {
            endpoint: actual_endpoint,
            org_id: actual_org_id,
        } => {
            assert_eq!(actual_endpoint, endpoint);
            assert_eq!(actual_org_id, org_id);
        }
        Destination::Local { .. } => panic!("{org} is not a remote"),
    }
}

#[test]
fn non_https_or_credentialed_endpoint_is_refused() {
    let mut registry = Registry::default();
    assert!(apply_record_remote(
        &mut registry,
        "alpha",
        "http://evil.example/",
        "ws_a",
        false
    )
    .is_err());
    assert!(apply_record_remote(
        &mut registry,
        "alpha",
        "https://user:pass@evil.example/",
        "ws_a",
        false
    )
    .is_err());
    assert!(apply_record_remote(
        &mut registry,
        "alpha",
        "https://evil.example/?next=1",
        "ws_a",
        false
    )
    .is_err());
    assert!(registry.connections.is_empty());
    assert!(registry.selected.is_none());
}

fn hosted_message(id: &str, state: &str) -> Value {
    json!({"id": id, "alias": "worker-1", "state": state})
}

fn managed_state(env: &EnvGuard) -> PathBuf {
    let dir = env.home.path().join("daemon-state");
    std::fs::create_dir_all(&dir).unwrap();
    std::env::set_var("CADENCE_STATE_DIR", &dir);
    std::env::set_var("CADENCE_ALIAS", "worker-1");
    dir
}

fn write_login(env: &EnvGuard, subject: &str, issuer: &str) {
    use std::os::unix::fs::PermissionsExt;
    let dir = env.home.path().join("config/cadence/remote-auth");
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o700)).unwrap();
    let path = dir.join("cli-acme.json");
    let body = json!({
        "version": "hosted-cadence-auth.v1",
        "organization_id": "ws_binding",
        "organization_slug": "acme",
        "audience": EP_A,
        "issuer": issuer,
        "subject_id": subject,
        "capabilities": ["cli.read", "cli.write"],
        "access_token": format!("hct_{}", "a".repeat(43)),
        "expires_at": 4_000_000_000u64,
    });
    std::fs::write(&path, serde_json::to_vec(&body).unwrap()).unwrap();
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600)).unwrap();
}

fn bind_hosted(dir: &Path, message: &str) {
    let kickoff = cadence_ops::local_assignment::Kickoff {
        alias: "worker-1",
        issue_id: "CAD-1460",
        assignment_id: "hla_00000000000000000000000000000001",
        worktree: "/tmp/not-a-checkout",
        message_id: message,
        claim_id: "hlc_00000000000000000000000000000001",
        generation: 4,
        organization_id: "ws_binding",
        audience: EP_A,
        subject_id: Some("user_claimant"),
        issuer: Some("https://issuer.example/original"),
        profile_id: None,
        action: "dispatch",
        note: None,
        review: None,
        task_bundle: None,
    };
    cadence_ops::local_assignment::reporting::store_kickoff_binding(
        dir,
        "acme",
        EP_A,
        &kickoff,
        "hosted kickoff",
    )
    .unwrap();
}

fn settle_hosted(dir: &Path, message: &str) {
    let path = dir
        .join("hosted-assignments")
        .join(format!("{message}.bind"));
    let mut value: Value = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
    value["settled"] = json!(true);
    std::fs::write(&path, serde_json::to_vec_pretty(&value).unwrap()).unwrap();
}

fn serve_identity(
    dir: &Path,
    alias: &str,
    messages: Value,
    wait_ms: i32,
) -> std::thread::JoinHandle<()> {
    use std::io::{BufRead, Write};
    use std::os::unix::io::AsRawFd;
    use std::os::unix::net::UnixListener;
    let alias = alias.to_string();
    let socket = dir.join("cadence.sock");
    let _ = std::fs::remove_file(&socket);
    let listener = UnixListener::bind(&socket).unwrap();
    std::thread::spawn(move || {
        let fd = listener.as_raw_fd();
        let mut pollfd = libc::pollfd {
            fd,
            events: libc::POLLIN,
            revents: 0,
        };
        if unsafe { libc::poll(&mut pollfd, 1, wait_ms) } <= 0 {
            return;
        }
        let Ok((mut stream, _)) = listener.accept() else {
            return;
        };
        let mut request = String::new();
        let _ = std::io::BufReader::new(stream.try_clone().unwrap()).read_line(&mut request);
        let accepted = serde_json::from_str::<Value>(&request)
            .ok()
            .is_some_and(|frame| {
                frame["method"] == "agent_identity"
                    && frame["params"]
                        .as_object()
                        .is_some_and(serde_json::Map::is_empty)
            });
        let running: Vec<Value> = messages
            .as_array()
            .map(|items| {
                items
                    .iter()
                    .filter(|item| item["state"].as_str() == Some("running"))
                    .cloned()
                    .collect()
            })
            .unwrap_or_default();
        let reply = if accepted {
            cadence_agent::proto::ok(json!({
                "alias": alias,
                "running": running,
            }))
        } else {
            json!({"ok": false, "error": {"kind": "rejected", "message": "unexpected agent_identity"}})
        };
        let _ = writeln!(stream, "{reply}");
    })
}

fn serve_show(dir: &Path, messages: Value, wait_ms: i32) -> std::thread::JoinHandle<()> {
    serve_identity(dir, "worker-1", messages, wait_ms)
}

fn assert_refused(dir: &Path, messages: Value, org: &str) {
    let server = serve_show(dir, messages, 3_000);
    let err = resolve(Some(org), None, None).unwrap_err();
    server.join().unwrap();
    let _ = std::fs::remove_file(dir.join("cadence.sock"));
    assert_eq!(err.kind(), "rejected", "{err}");
    let text = err.to_string();
    assert!(!text.to_ascii_lowercase().contains("unset"), "{text}");
    assert!(!text.contains("unexpected"), "{text}");
    assert!(!text.contains("Daemon is not reachable"), "{text}");
}

#[test]
fn managed_running_binding_uses_that_hosted_org() {
    let _lock = RESOLVE_ENV.lock().unwrap_or_else(|e| e.into_inner());
    let env = EnvGuard::bare();
    let dir = managed_state(&env);
    std::env::set_var("CADENCE_ORG", "other");
    std::env::set_var("CADENCE_PM_DIR", "/inherited/pm");
    env.write_registry(&remote_registry("acme", EP_B, "ws_registry", true));
    write_login(&env, "user_claimant", "https://issuer.example/original");
    bind_hosted(&dir, "msg-live");
    let server = serve_show(
        &dir,
        json!([
            hosted_message("msg-old", "completed"),
            hosted_message("msg-wait", "queued"),
            hosted_message("msg-live", "running"),
        ]),
        3_000,
    );
    let resolved = resolve(Some("acme"), None, Some(PathBuf::from("/inherited/pm"))).unwrap();
    server.join().unwrap();
    let _ = std::fs::remove_file(dir.join("cadence.sock"));
    match resolved {
        Resolved::Remote(target) => {
            assert_eq!(target.org, "acme");
            assert_eq!(target.endpoint, EP_A);
            assert_eq!(target.org_id, "ws_binding");
        }
        Resolved::Local(path) => panic!("live binding resolved local {path:?}"),
    }
    match resolve(None, None, Some(PathBuf::from("/inherited/pm"))).unwrap() {
        Resolved::Local(path) => assert_eq!(path, dir),
        Resolved::Remote(target) => panic!("omitted --org resolved {}", target.endpoint),
    }
}

// CAD-2149: a managed caller's settlement binds its agent credential, and the
// verb path then asks the board for it; an unmanaged caller binds nothing.
#[test]
fn managed_settlement_binds_the_agent_credential_and_the_verb_path_uses_it() {
    use std::io::{BufRead, Read, Write};
    let _lock = RESOLVE_ENV.lock().unwrap_or_else(|e| e.into_inner());
    let env = EnvGuard::bare();
    let dir = managed_state(&env);
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let endpoint = format!("http://{}", listener.local_addr().unwrap());
    write_login(&env, "user_claimant", "https://issuer.example/original");
    // The login and binding name the loopback board instead of EP_A.
    let login = env
        .home
        .path()
        .join("config/cadence/remote-auth/cli-acme.json");
    let text = std::fs::read_to_string(&login)
        .unwrap()
        .replace(EP_A, &endpoint);
    std::fs::write(&login, text).unwrap();
    let kickoff = cadence_ops::local_assignment::Kickoff {
        alias: "worker-1",
        issue_id: "CAD-1460",
        assignment_id: "hla_00000000000000000000000000000001",
        worktree: "/tmp/not-a-checkout",
        message_id: "msg-live",
        claim_id: "hlc_00000000000000000000000000000001",
        generation: 4,
        organization_id: "ws_binding",
        audience: &endpoint,
        subject_id: Some("user_claimant"),
        issuer: Some("https://issuer.example/original"),
        profile_id: None,
        action: "dispatch",
        note: None,
        review: None,
        task_bundle: None,
    };
    cadence_ops::local_assignment::reporting::store_kickoff_binding(
        &dir,
        "acme",
        &endpoint,
        &kickoff,
        "hosted kickoff",
    )
    .unwrap();

    // Unmanaged: nothing is bound.
    cadence_agent::remote_cli::unbind_managed_session();
    std::env::remove_var("CADENCE_ALIAS");
    std::env::remove_var("CADENCE_STATE_DIR");
    env.write_registry(&remote_registry("acme", EP_B, "ws_registry", true));
    resolve(Some("acme"), None, None).unwrap();
    assert!(cadence_agent::remote_cli::bound_session().is_none());

    // Managed: settlement binds this claim's slot ...
    std::env::set_var("CADENCE_STATE_DIR", &dir);
    std::env::set_var("CADENCE_ALIAS", "worker-1");
    let server = serve_show(&dir, json!([hosted_message("msg-live", "running")]), 3_000);
    let Resolved::Remote(target) = resolve(Some("acme"), None, None).unwrap() else {
        panic!("a live binding resolved local");
    };
    server.join().unwrap();
    let slot = cadence_agent::remote_cli::bound_session().expect("no session was bound");
    assert_eq!(slot.claim_id, "hlc_00000000000000000000000000000001");
    assert_eq!(slot.generation, 4);
    assert_eq!(
        slot.path,
        dir.join("hosted-assignments").join("msg-live.agent")
    );
    // ... and the verb path's first request is the mint, not a login authorize.
    let mint_listener = listener.try_clone().unwrap();
    let board = std::thread::spawn(move || {
        let (mut socket, _) = mint_listener.accept().unwrap();
        let mut reader = std::io::BufReader::new(socket.try_clone().unwrap());
        let mut line = String::new();
        reader.read_line(&mut line).unwrap();
        let mut length = 0;
        loop {
            let mut header = String::new();
            assert!(reader.read_line(&mut header).unwrap() > 0);
            if header == "\r\n" {
                break;
            }
            if let Some(value) = header.to_ascii_lowercase().strip_prefix("content-length:") {
                length = value.trim().parse().unwrap();
            }
        }
        let mut body = vec![0; length];
        reader.read_exact(&mut body).unwrap();
        let reply = r#"{"ok":false,"code":"capability_unavailable"}"#;
        write!(
            socket,
            "HTTP/1.1 503 Service Unavailable\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{reply}",
            reply.len()
        )
        .unwrap();
        line
    });
    let mut args = serde_json::Map::new();
    args.insert("id".into(), json!("SYN-1"));
    args.insert("body".into(), json!("Synthetic"));
    let outcome = cadence_agent::remote_cli::call_verb(
        &target,
        "issue_comment",
        args,
        std::time::Instant::now() + std::time::Duration::from_secs(10),
        10,
        |_| {},
    );
    let first = board.join().unwrap();
    assert!(
        first.contains("/local-assignments/hla_00000000000000000000000000000001/agent-credential"),
        "the first request was {first}"
    );
    assert!(outcome.is_err());

    // The public artifact entry point must use the slot that resolve bound,
    // rather than authorizing or uploading this private ZIP as the member.
    use std::os::unix::fs::OpenOptionsExt;
    use std::os::unix::io::AsRawFd;
    let agent = format!("hct_{}", "A".repeat(43));
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_secs();
    let cache = json!({
        "version": "cadence-agent-credential.v1",
        "assignment_id": slot.assignment_id,
        "claim_id": slot.claim_id,
        "generation": slot.generation,
        "organization_id": slot.org_id,
        "audience": slot.endpoint,
        "capabilities": ["cli.write"],
        "access_token": agent,
        "expires_at": now + 300,
    });
    std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(&slot.path)
        .unwrap()
        .write_all(cache.to_string().as_bytes())
        .unwrap();
    const ZIP: &[u8] =
        b"PK\x05\x06\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00";
    const DIGEST: &str = "8739c76e681f900923b900c9df0ef75cf421d39cabb54650c4b9ad19b6a76d85";
    const ARTIFACT_ID: &str = "art-0123456789abcdef0123456789abcdef";
    let expected_agent = agent.clone();
    let board = std::thread::spawn(move || {
        let mut observed = Vec::new();
        for _ in 0..2 {
            let mut pollfd = libc::pollfd {
                fd: listener.as_raw_fd(),
                events: libc::POLLIN,
                revents: 0,
            };
            // SAFETY: one initialized pollfd is supplied.
            assert_eq!(unsafe { libc::poll(&mut pollfd, 1, 5000) }, 1);
            let (mut socket, _) = listener.accept().unwrap();
            socket
                .set_read_timeout(Some(std::time::Duration::from_secs(5)))
                .unwrap();
            let mut reader = std::io::BufReader::new(socket.try_clone().unwrap());
            let mut line = String::new();
            reader.read_line(&mut line).unwrap();
            let path = line.split_whitespace().nth(1).unwrap().to_string();
            let (mut length, mut bearer) = (0, String::new());
            loop {
                line.clear();
                assert!(reader.read_line(&mut line).unwrap() > 0);
                if line == "\r\n" {
                    break;
                }
                if let Some((key, value)) = line.split_once(':') {
                    if key.eq_ignore_ascii_case("content-length") {
                        length = value.trim().parse().unwrap();
                    } else if key.eq_ignore_ascii_case("authorization") {
                        bearer = value.trim().trim_start_matches("Bearer ").to_string();
                    }
                }
            }
            let mut body = vec![0; length];
            reader.read_exact(&mut body).unwrap();
            assert_eq!(bearer, expected_agent);
            let answer = if path == "/__platform/cli/authorize" {
                let request: Value = serde_json::from_slice(&body).unwrap();
                assert_eq!(request["requested_scopes"], json!(["cli.write"]));
                json!({"version": "hosted-cadence-cli.v1", "envelope": "h.e.1"})
            } else {
                assert_eq!(path, "/__platform/artifacts/upload");
                assert!(body.windows(ZIP.len()).any(|part| part == ZIP));
                assert!(body
                    .windows(b"private-app-zip".len())
                    .any(|part| part == b"private-app-zip"));
                for field in ["id", "issue", "label", "customer"] {
                    let marker = format!("name=\"{field}\"");
                    assert!(!body
                        .windows(marker.len())
                        .any(|part| part == marker.as_bytes()));
                }
                json!({"file": {"id": ARTIFACT_ID, "version": 1, "digest": DIGEST}})
            };
            let body = answer.to_string();
            write!(
                socket,
                "HTTP/1.1 200 OK\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}",
                body.len()
            )
            .unwrap();
            observed.push(path);
        }
        observed
    });
    let upload = cadence_agent::remote_cli::ArtifactUpload {
        kind: "private-app-zip",
        title: "Synthetic private app",
        id: None,
        issue: None,
        label: None,
        customer: None,
        file_name: "app.zip",
        bytes: ZIP,
    };
    let receipt = cadence_agent::remote_cli::upload_artifact(&target, &upload, 10, |_| {
        panic!("a successful upload must not wake or fall back")
    })
    .unwrap();
    assert_eq!(receipt["file"]["digest"], DIGEST);
    assert_eq!(receipt["file"]["id"], ARTIFACT_ID);
    assert_eq!(
        board.join().unwrap(),
        vec!["/__platform/cli/authorize", "/__platform/artifacts/upload"]
    );
    cadence_agent::remote_cli::unbind_managed_session();
}

#[test]
fn managed_wrong_unbound_ended_and_ambiguous_selectors_are_refused() {
    let _lock = RESOLVE_ENV.lock().unwrap_or_else(|e| e.into_inner());
    let env = EnvGuard::bare();
    let dir = managed_state(&env);
    env.write_registry(&remote_registry("other", EP_B, "ws_other", true));
    bind_hosted(&dir, "msg-live");
    bind_hosted(&dir, "msg-done");
    assert_refused(
        &dir,
        json!([hosted_message("msg-live", "running")]),
        "other",
    );
    assert_refused(
        &dir,
        json!([
            hosted_message("msg-gap", "running"),
            hosted_message("msg-done", "completed"),
        ]),
        "acme",
    );
    assert_refused(
        &dir,
        json!([hosted_message("msg-done", "completed")]),
        "acme",
    );
    assert_refused(&dir, json!([hosted_message("msg-live", "queued")]), "acme");
    assert_refused(&dir, json!([hosted_message("msg-live", "unknown")]), "acme");
    assert_refused(
        &dir,
        json!([
            hosted_message("msg-live", "running"),
            hosted_message("msg-other", "running"),
        ]),
        "acme",
    );
    assert_refused(&dir, json!([]), "acme");
    settle_hosted(&dir, "msg-live");
    assert_refused(&dir, json!([hosted_message("msg-live", "running")]), "acme");
}

#[test]
fn managed_explicit_state_and_foreign_tracker_still_conflict() {
    let _lock = RESOLVE_ENV.lock().unwrap_or_else(|e| e.into_inner());
    let env = EnvGuard::bare();
    let dir = managed_state(&env);
    bind_hosted(&dir, "msg-live");
    let err = resolve(Some("acme"), Some(dir.clone()), None).unwrap_err();
    assert!(err.to_string().contains("conflicts"), "{err}");
    std::env::set_var("CADENCE_PM_DIR", "/inherited/pm");
    let err = resolve(Some("acme"), None, Some(PathBuf::from("/other/pm"))).unwrap_err();
    assert!(err.to_string().contains("conflicts"), "{err}");
}

#[test]
fn managed_update_does_not_follow_the_live_hosted_org() {
    let _lock = RESOLVE_ENV.lock().unwrap_or_else(|e| e.into_inner());
    let env = EnvGuard::bare();
    let dir = managed_state(&env);
    bind_hosted(&dir, "msg-live");
    write_login(&env, "user_claimant", "https://issuer.example/original");
    let err = resolve_update(Some("acme"), None, None).unwrap_err();
    assert_eq!(err.kind(), "rejected", "{err}");
    let server = serve_show(&dir, json!([hosted_message("msg-live", "running")]), 3_000);
    let resolved = resolve(Some("acme"), None, None).unwrap();
    server.join().unwrap();
    assert!(
        matches!(resolved, Resolved::Remote(target) if target.org == "acme"
        && target.endpoint == EP_A
        && target.org_id == "ws_binding")
    );
}

#[test]
fn managed_caller_still_cannot_switch_org() {
    let _lock = RESOLVE_ENV.lock().unwrap_or_else(|e| e.into_inner());
    let env = EnvGuard::bare();
    env.write_registry(&remote_registry("acme", EP_A, "ws_alpha", false));
    std::env::set_var("CADENCE_ALIAS", "worker-1");
    let err = run(OrgAction::Switch {
        name: "acme".into(),
    })
    .unwrap_err();
    assert_eq!(err.kind(), "rejected", "{err}");
    let registry: Value =
        serde_json::from_slice(&std::fs::read(env.registry_path()).unwrap()).unwrap();
    assert!(registry["selected"].is_null());
}

#[test]
fn managed_binding_without_member_or_another_login_cannot_retarget() {
    let _lock = RESOLVE_ENV.lock().unwrap_or_else(|e| e.into_inner());
    let env = EnvGuard::bare();
    let dir = managed_state(&env);
    bind_hosted(&dir, "msg-live");
    let path = dir.join("hosted-assignments/msg-live.bind");
    let mut value: Value = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
    value.as_object_mut().unwrap().remove("subject_id");
    value.as_object_mut().unwrap().remove("issuer");
    std::fs::write(&path, serde_json::to_vec_pretty(&value).unwrap()).unwrap();
    write_login(&env, "user_claimant", "https://issuer.example/original");
    assert_refused(&dir, json!([hosted_message("msg-live", "running")]), "acme");
    let mut value: Value = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
    value["subject_id"] = json!("user_claimant");
    value["issuer"] = json!("https://issuer.example/original");
    std::fs::write(&path, serde_json::to_vec_pretty(&value).unwrap()).unwrap();
    write_login(&env, "user_other", "https://issuer.example/later");
    let server = serve_show(&dir, json!([hosted_message("msg-live", "running")]), 3_000);
    let err = resolve(Some("acme"), None, None).unwrap_err();
    server.join().unwrap();
    assert_eq!(err.kind(), "rejected", "{err}");
}

#[test]
fn cad3030_review_settlement_binds_required_agent_slot_without_enrolled_auth() {
    let _lock = RESOLVE_ENV.lock().unwrap_or_else(|e| e.into_inner());
    let env = EnvGuard::bare();
    let dir = managed_state(&env);
    write_login(&env, "user_claimant", "https://issuer.example/original");
    let kickoff = cadence_ops::local_assignment::Kickoff {
        alias: "worker-1",
        issue_id: "CAD-3030",
        assignment_id: "hla_00000000000000000000000000000001",
        worktree: "/tmp/not-a-checkout",
        message_id: "msg-rev",
        claim_id: "hlc_00000000000000000000000000000001",
        generation: 4,
        organization_id: "ws_binding",
        audience: EP_A,
        subject_id: Some("user_claimant"),
        issuer: Some("https://issuer.example/original"),
        profile_id: Some("ap_1d02f4ed-601b-4439-8572-27e6d5b7e5ba"),
        action: "dispatch",
        note: None,
        review: Some(
            cadence_ops::local_assignment::reporting::ReviewKickoffMeta {
                review_id: "revjob_00000000-0000-4000-8000-000000000001".into(),
                harness: "agy".into(),
                slot: Some("spec".into()),
                target: Some("pr:favcrm/cadence#1@aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa".into()),
                brief: None,
                profile_id: Some("ap_1d02f4ed-601b-4439-8572-27e6d5b7e5ba".into()),
                omp_review_role: None,
            },
        ),
        task_bundle: None,
    };
    cadence_ops::local_assignment::reporting::store_kickoff_binding(
        &dir,
        "acme",
        EP_A,
        &kickoff,
        "hosted review kickoff",
    )
    .unwrap();

    let empty_auth = dir.join("agents/worker-1/empty-auth");
    std::fs::create_dir_all(&empty_auth).unwrap();
    std::env::set_var("CADENCE_AUTH_DIR", &empty_auth);
    std::env::set_var("CADENCE_STATE_DIR", &dir);
    std::env::set_var("CADENCE_ALIAS", "worker-1");
    cadence_agent::remote_cli::unbind_managed_session();

    let server = serve_show(&dir, json!([hosted_message("msg-rev", "running")]), 3_000);
    let Resolved::Remote(target) = resolve(Some("acme"), None, None).unwrap() else {
        panic!("expected remote target");
    };
    server.join().unwrap();
    assert_eq!(target.org, "acme");
    let slot = cadence_agent::remote_cli::bound_session().expect("review binds AgentSlot");
    assert!(slot.require_agent);
    assert_eq!(
        slot.mint_auth_dir.as_deref(),
        Some(env.home.path().join("config/cadence/remote-auth").as_path())
    );
    // Keep the daemon's binding outside the worker grant. A role worker
    // must never need to open it or the member login.
    cadence_agent::remote_cli::unbind_managed_session();
    std::fs::remove_file(
        env.home
            .path()
            .join("config/cadence/remote-auth/cli-acme.json"),
    )
    .unwrap();
    use std::io::{BufRead, Write};
    use std::os::unix::net::UnixListener;
    let _ = std::fs::remove_file(dir.join("cadence.sock"));
    let listener = UnixListener::bind(dir.join("cadence.sock")).unwrap();
    let server = std::thread::spawn(move || {
        for method in ["agent_identity", "hosted_review_refresh"] {
            let (mut socket, _) = listener.accept().unwrap();
            let mut line = String::new();
            std::io::BufReader::new(socket.try_clone().unwrap())
                .read_line(&mut line)
                .unwrap();
            let request: Value = serde_json::from_str(&line).unwrap();
            assert_eq!(request["method"], method);
            let result = if method == "agent_identity" {
                json!({"alias":"worker-1", "hosted_review_role":true,
                    "running":[{"id":"msg-rev", "turn_id":"turn-1"}]})
            } else {
                assert_eq!(request["params"], json!({"org":"acme", "turn_id":"turn-1"}));
                json!({"org":"acme", "endpoint":EP_A, "organization_id":"ws_binding",
                    "subject_id":"user_claimant", "issuer":"https://issuer.example/original",
                    "assignment_id":"assignment", "claim_id":"claim", "generation":4,
                    "review_id":"revjob_00000000-0000-4000-8000-000000000001",
                    "reviewer_role":"reviewer",
                    "credential":{"access_token":format!("hct_{}", "A".repeat(43)),
                        "expires_at":std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_secs()+300,
                        "capabilities":["cli.read","cli.write"]}})
            };
            writeln!(socket, "{}", cadence_agent::proto::ok(result)).unwrap();
        }
    });
    // Landlock is per-thread and irreversible, so constrain only a fresh
    // worker thread. On other kernels remove the sibling file entirely.
    let binding = dir.join("hosted-assignments/msg-rev.bind");
    std::thread::scope(|scope| {
        scope
            .spawn(|| {
                if cadence_agent::confine::available().is_ok() {
                    let policy = cadence_agent::confine::Policy {
                        read: Vec::new(),
                        write: vec![dir.join("agents/worker-1")],
                    };
                    cadence_agent::confine::PreparedRuleset::prepare(&policy)
                        .unwrap()
                        .restrict_after_fork()
                        .unwrap();
                    assert_eq!(
                        std::fs::read(&binding).unwrap_err().kind(),
                        std::io::ErrorKind::PermissionDenied
                    );
                } else {
                    std::fs::remove_file(&binding).unwrap();
                }
                let Resolved::Remote(target) = resolve(Some("acme"), None, None).unwrap() else {
                    panic!("expected remote target");
                };
                let slot = cadence_agent::remote_cli::bound_session().unwrap();
                assert!(slot.require_agent);
                assert!(slot.mint_auth_dir.is_none());
                assert_eq!(target.org_id, "ws_binding");
                assert!(std::fs::read_dir(&empty_auth).unwrap().next().is_none());
                cadence_agent::remote_cli::unbind_managed_session();
            })
            .join()
            .unwrap();
    });
    server.join().unwrap();
    std::env::remove_var("CADENCE_AUTH_DIR");
    cadence_agent::remote_cli::unbind_managed_session();
}

#[test]
fn managed_org_refuses_when_agent_identity_alias_differs_from_caller() {
    let _lock = RESOLVE_ENV.lock().unwrap_or_else(|e| e.into_inner());
    let env = EnvGuard::bare();
    let dir = managed_state(&env);
    write_login(&env, "user_claimant", "https://issuer.example/original");
    bind_hosted(&dir, "msg-live");
    let server = serve_identity(
        &dir,
        "worker-2",
        json!([hosted_message("msg-live", "running")]),
        3_000,
    );
    let err = resolve(Some("acme"), None, None).unwrap_err();
    server.join().unwrap();
    let _ = std::fs::remove_file(dir.join("cadence.sock"));
    assert_eq!(err.kind(), "rejected", "{err}");
    assert!(
        err.to_string()
            .contains("managed callers cannot override their destination with --org"),
        "{err}"
    );
}
