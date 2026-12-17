use super::*;

/// Holds the shared CAD-1922 environment lock for the test's whole life,
/// so no two tests rewrite `HOME`/`CADENCE_*` at once.
struct Cad1922SandboxEnv {
    saved: Vec<(&'static str, Option<std::ffi::OsString>)>,
    _lock: std::sync::MutexGuard<'static, ()>,
}

impl Cad1922SandboxEnv {
    fn isolated(home: &Path) -> Self {
        let names = [
            "HOME",
            "CADENCE_HOME",
            "CADENCE_STATE_DIR",
            "CADENCE_PM_DIR",
            "CADENCE_PROFILE",
            "CADENCE_SANDBOX_ROOT",
            "XDG_STATE_HOME",
            "XDG_CONFIG_HOME",
        ];
        let guard = crate::home::CAD1922_ENV_LOCK
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        let saved = Self {
            saved: names
                .iter()
                .map(|&name| (name, std::env::var_os(name)))
                .collect(),
            _lock: guard,
        };
        for name in names {
            std::env::remove_var(name);
        }
        std::env::set_var("HOME", home);
        saved
    }
}

impl Drop for Cad1922SandboxEnv {
    fn drop(&mut self) {
        for (name, value) in &self.saved {
            match value {
                Some(value) => std::env::set_var(name, value),
                None => std::env::remove_var(name),
            }
        }
    }
}

#[test]
fn cad1922_profile_home_refuses_cadence_home_installation() {
    let fixture = tempfile::tempdir().unwrap();
    let home = fixture.path().join("home");
    let root = fixture.path().join("live");
    std::fs::create_dir_all(&home).unwrap();
    std::fs::create_dir_all(&root).unwrap();
    std::fs::write(root.join(MARKER), r#"{"name":"live"}"#).unwrap();
    let _env = Cad1922SandboxEnv::isolated(&home);
    std::env::set_var("CADENCE_HOME", &root);
    std::env::set_var("CADENCE_SANDBOX_ROOT", fixture.path());
    std::env::set_var("CADENCE_PROFILE", "sandbox:live");

    assert!(!root.join("config").exists());
    let error = active_home().unwrap_err().to_string();
    assert!(error.contains("overlap"), "{error}");
    assert!(error.contains("CADENCE_HOME"), "{error}");
    assert!(error.contains(&root.display().to_string()), "{error}");
    assert!(!root.join("config").exists());
}

#[test]
fn cad1922_profile_home_refuses_contained_cadence_home_installation() {
    let fixture = tempfile::tempdir().unwrap();
    let home = fixture.path().join("home");
    let root = fixture.path().join("smoke");
    let production = root.join("config");
    std::fs::create_dir_all(&home).unwrap();
    std::fs::create_dir_all(&root).unwrap();
    std::fs::write(root.join(MARKER), r#"{"name":"smoke"}"#).unwrap();
    let _env = Cad1922SandboxEnv::isolated(&home);
    std::env::set_var("CADENCE_SANDBOX_ROOT", fixture.path());
    std::env::set_var("CADENCE_PROFILE", "sandbox:smoke");
    std::env::set_var("CADENCE_HOME", &production);

    assert!(!production.exists());
    let error = active_home().unwrap_err().to_string();
    assert!(error.contains("overlap"), "{error}");
    assert!(error.contains("CADENCE_HOME"), "{error}");
    assert!(error.contains(&production.display().to_string()), "{error}");
    assert!(!production.exists());
}

#[test]
fn cad1922_global_gate_refuses_cadence_home_but_accepts_own_state_export() {
    let fixture = tempfile::tempdir().unwrap();
    let home = fixture.path().join("home");
    let root = fixture.path().join("smoke");
    let state = root.join("state");
    std::fs::create_dir_all(&home).unwrap();
    std::fs::create_dir_all(&state).unwrap();
    std::fs::write(root.join(MARKER), r#"{"name":"smoke","allow_global":true}"#).unwrap();
    let mut env = Cad1922SandboxEnv::isolated(&home);
    env.saved
        .push((ALLOW_GLOBAL_ENV, std::env::var_os(ALLOW_GLOBAL_ENV)));
    std::env::set_var("CADENCE_SANDBOX_ROOT", fixture.path());
    std::env::set_var("CADENCE_PROFILE", "sandbox:smoke");
    std::env::set_var(ALLOW_GLOBAL_ENV, "1");
    std::env::set_var("CADENCE_STATE_DIR", &state);
    std::env::set_var("CADENCE_HOME", &root);

    let error = refuse_global_unless_allowed("acceptance")
        .unwrap_err()
        .to_string();
    assert!(error.contains("overlap"), "{error}");
    assert!(error.contains("CADENCE_HOME"), "{error}");
    assert!(error.contains(&root.display().to_string()), "{error}");

    // Removing production evidence leaves the legitimate exported shell.
    // The same marker, opt-in, profile and exact state export stay in place.
    std::env::remove_var("CADENCE_HOME");
    refuse_global_unless_allowed("acceptance").unwrap();
}

#[test]
fn cad1922_profile_home_accepts_disjoint_sandbox_own_exports() {
    let fixture = tempfile::tempdir().unwrap();
    let home = fixture.path().join("home");
    let base = fixture.path().join("sandboxes");
    let root = base.join("safe");
    let production = fixture.path().join("production");
    std::fs::create_dir_all(&home).unwrap();
    std::fs::create_dir_all(root.join("state")).unwrap();
    std::fs::create_dir_all(root.join("pm")).unwrap();
    std::fs::create_dir_all(&production).unwrap();
    std::fs::write(root.join(MARKER), r#"{"name":"safe"}"#).unwrap();
    let _env = Cad1922SandboxEnv::isolated(&home);
    std::env::set_var("CADENCE_HOME", &production);
    std::env::set_var("CADENCE_SANDBOX_ROOT", &base);
    std::env::set_var("CADENCE_PROFILE", "sandbox:safe");
    std::env::set_var("CADENCE_STATE_DIR", root.join("state"));
    std::env::set_var("CADENCE_PM_DIR", root.join("pm"));
    std::env::set_var("XDG_CONFIG_HOME", root.join("config"));

    assert_eq!(active_home().unwrap(), Some(root.clone()));
    assert!(!root.join("config").exists());
    assert!(!production.join("config").exists());
}

/// A sandbox daemon removes `CADENCE_HOME`, so its upload workspace must
/// come from the checked sandbox root, never from the host's `$HOME`.
#[test]
fn cad1922_sandbox_workspace_never_binds_the_host_home() {
    let fixture = tempfile::tempdir().unwrap();
    let home = fixture.path().join("host");
    std::fs::create_dir_all(home.join(".cadence")).unwrap();
    let _env = Cad1922SandboxEnv::isolated(&home);
    std::env::set_var("CADENCE_SANDBOX_ROOT", fixture.path().join("sandboxes"));
    let sb = Sandbox::open("iso").unwrap();
    std::fs::create_dir_all(sb.state_dir()).unwrap();
    std::fs::create_dir_all(sb.pm_dir()).unwrap();
    std::fs::write(sb.marker(), r#"{"name":"iso"}"#).unwrap();
    std::env::set_var("CADENCE_PROFILE", sb.profile());
    let host_workspace = home.join(".cadence/workspace");

    // The failure this pins: without the sandbox root the instance
    // binds the host's workspace.
    let unbound = crate::home::workspace_for_instance(&sb.pm_dir(), None, None, None).unwrap();
    assert_eq!(unbound, host_workspace);

    let root = active_home().unwrap();
    assert_eq!(root.as_deref(), Some(sb.root.as_path()));
    let bound =
        crate::home::workspace_for_instance(&sb.pm_dir(), root.as_deref(), None, None).unwrap();
    assert_eq!(bound, sb.root.join("workspace"));
    assert!(!bound.starts_with(&home));
    // A caller's CADENCE_HOME captured in the env cannot override it.
    let bound = crate::home::workspace_for_instance(
        &sb.pm_dir(),
        root.as_deref(),
        Some(home.join(".cadence").to_str().unwrap()),
        None,
    )
    .unwrap();
    assert_eq!(bound, sb.root.join("workspace"));
}

/// The daemon's real wiring: the profile comes from the instance's own
/// provider environment, and a profile that resolves to no valid sandbox
/// root is refused instead of binding the host's workspace.
#[test]
fn cad1922_daemon_workspace_refuses_a_stale_sandbox_profile() {
    let fixture = tempfile::tempdir().unwrap();
    let home = fixture.path().join("host");
    std::fs::create_dir_all(home.join(".cadence")).unwrap();
    let _env = Cad1922SandboxEnv::isolated(&home);
    std::env::set_var("CADENCE_SANDBOX_ROOT", fixture.path().join("sandboxes"));
    let sb = Sandbox::open("stale").unwrap();
    std::fs::create_dir_all(sb.state_dir()).unwrap();
    std::fs::create_dir_all(sb.pm_dir()).unwrap();
    // The process environment names no profile: only the instance does.
    let provider = crate::adapter::ProviderEnv::default();
    provider.set("CADENCE_PROFILE", sb.profile());
    provider.set("HOME", home.to_str().unwrap());

    // No marker: refused, never the host's workspace.
    let error = crate::home::workspace_for_provider_env(&sb.pm_dir(), &provider)
        .unwrap_err()
        .to_string();
    assert!(error.contains("refusing to fall back"), "{error}");
    // A marker naming another sandbox is no root for this profile.
    std::fs::write(sb.marker(), r#"{"name":"other"}"#).unwrap();
    assert!(crate::home::workspace_for_provider_env(&sb.pm_dir(), &provider).is_err());

    // A valid marker binds the sandbox's own workspace.
    std::fs::write(sb.marker(), r#"{"name":"stale"}"#).unwrap();
    let bound = crate::home::workspace_for_provider_env(&sb.pm_dir(), &provider).unwrap();
    assert_eq!(bound, sb.root.join("workspace"));

    // No profile at all is today's behaviour: the host's own workspace.
    let plain = crate::adapter::ProviderEnv::default();
    plain.set("HOME", home.to_str().unwrap());
    let host = crate::home::workspace_for_provider_env(&sb.pm_dir(), &plain).unwrap();
    assert_eq!(host, home.join(".cadence/workspace"));
}

/// `dev env` exports the sandbox's own roots; the deleting verbs still
/// refuse them, and the refusal names the clean-shell command.
#[test]
fn cad1922_refusal_in_an_exported_shell_names_the_clean_shell_command() {
    let fixture = tempfile::tempdir().unwrap();
    let home = fixture.path().join("home");
    std::fs::create_dir_all(&home).unwrap();
    let _env = Cad1922SandboxEnv::isolated(&home);
    std::env::set_var("CADENCE_SANDBOX_ROOT", fixture.path().join("sandboxes"));
    let sb = Sandbox::open("kk").unwrap();
    std::fs::create_dir_all(sb.state_dir()).unwrap();
    std::fs::write(sb.marker(), r#"{"name":"kk"}"#).unwrap();
    refuse_production(&sb).unwrap();

    std::env::set_var("CADENCE_STATE_DIR", sb.state_dir());
    std::env::set_var("CADENCE_PM_DIR", sb.pm_dir());
    std::env::set_var("XDG_CONFIG_HOME", sb.config_dir());
    std::env::set_var("CADENCE_PROFILE", sb.profile());
    let error = refuse_production(&sb).unwrap_err().to_string();
    assert!(error.contains("overlap"), "{error}");
    // The check leads and the advice is conditional: the command that
    // deletes a sandbox must never be offered before the live-install
    // warning.
    let stop = error.find("STOP").expect("a live-install warning");
    let only_if = error.find("Only if").expect("a condition");
    let command = error.find("env -u CADENCE_STATE_DIR").expect("a remedy");
    assert!(stop < only_if && only_if < command, "{error}");
    assert!(error.contains("live installation"), "{error}");
    assert!(error.contains("planted"), "{error}");
    // `reload` takes `--name`; a positional name is a usage error.
    assert!(error.contains("cadence dev reload --name kk"), "{error}");
    assert!(!error.contains("dev reload kk"), "{error}");
    assert!(error.contains("cadence dev down kk"), "{error}");
    assert!(error.contains("cadence dev reset kk"), "{error}");
}

#[test]
fn cad1922_adopt_pins_selected_sandbox_base() {
    let fixture = tempfile::tempdir().unwrap();
    let home = fixture.path().join("home");
    let first_base = fixture.path().join("first");
    let second_base = fixture.path().join("second");
    let first_root = first_base.join("smoke");
    let second_root = second_base.join("smoke");
    std::fs::create_dir_all(&home).unwrap();
    for root in [&first_root, &second_root] {
        std::fs::create_dir_all(root.join("state")).unwrap();
        std::fs::create_dir_all(root.join("pm")).unwrap();
        std::fs::write(root.join(MARKER), r#"{"name":"smoke"}"#).unwrap();
    }
    let _env = Cad1922SandboxEnv::isolated(&home);
    std::env::set_var("CADENCE_SANDBOX_ROOT", &second_base);
    std::env::set_var("CADENCE_PROFILE", "sandbox:smoke");

    // Both bases contain a usable sandbox with this name, so an
    // unchanged ambient base would select the wrong installation.
    assert_eq!(active_home().unwrap(), Some(second_root));
    assert_eq!(
        adopt(&first_root.join("state")).unwrap().as_deref(),
        Some("smoke")
    );
    assert_eq!(
        std::env::var_os("CADENCE_SANDBOX_ROOT"),
        Some(first_base.clone().into_os_string())
    );
    assert_eq!(base_dir().unwrap(), first_base);
    assert_eq!(Sandbox::open("smoke").unwrap().root, first_root);
    assert_eq!(active_home().unwrap(), Some(first_root));
}

#[test]
fn cad1922_deleting_guard_refuses_planted_production_marker() {
    let fixture = tempfile::tempdir().unwrap();
    let home = fixture.path().join("home");
    std::fs::create_dir_all(&home).unwrap();
    let _env = Cad1922SandboxEnv::isolated(&home);
    std::env::set_var("CADENCE_SANDBOX_ROOT", fixture.path().join("sandboxes"));

    let safe = Sandbox::open("safe").unwrap();
    std::fs::create_dir_all(safe.state_dir()).unwrap();
    std::fs::write(safe.marker(), r#"{"name":"safe"}"#).unwrap();
    require_marker(&safe).unwrap();
    refuse_production(&safe).unwrap();
    assert_eq!(
        owner_of(&safe.state_dir()).unwrap().as_deref(),
        Some("safe")
    );

    let planted = Sandbox {
        name: "pm".into(),
        base: home.clone(),
        root: home.join("pm"),
    };
    std::fs::create_dir_all(planted.state_dir()).unwrap();
    std::fs::write(planted.marker(), r#"{"name":"pm"}"#).unwrap();
    let canary = planted.root.join("ticket-canary");
    std::fs::write(&canary, b"existing tracker data\n").unwrap();
    require_marker(&planted).unwrap();

    let error = refuse_production(&planted).unwrap_err().to_string();
    assert!(error.contains("overlap"), "{error}");
    assert!(error.contains("production tracker"), "{error}");
    assert!(
        error.contains(&planted.root.display().to_string()),
        "{error}"
    );
    let error = owner_of(&planted.state_dir()).unwrap_err().to_string();
    assert!(error.contains("ungated"), "{error}");
    assert!(error.contains("overlap"), "{error}");
    assert_eq!(std::fs::read(&canary).unwrap(), b"existing tracker data\n");

    // The sandbox's own exported shell remains usable for store ownership
    // and read-only verbs, but exports cannot relax the deleting guard.
    std::env::set_var("CADENCE_PROFILE", safe.profile());
    std::env::set_var("CADENCE_STATE_DIR", safe.state_dir());
    std::env::set_var("CADENCE_PM_DIR", safe.pm_dir());
    std::env::set_var("XDG_CONFIG_HOME", safe.config_dir());
    assert_eq!(
        owner_of(&safe.state_dir()).unwrap().as_deref(),
        Some("safe")
    );
    refuse_production_readonly(&safe).unwrap();
    let error = refuse_production(&safe).unwrap_err().to_string();
    assert!(error.contains("overlap"), "{error}");
    assert!(error.contains("exported"), "{error}");

    // Even a matching forged profile cannot turn the host tracker into
    // disposable data, including through the read-only exemption.
    std::env::set_var("CADENCE_PROFILE", planted.profile());
    let error = refuse_production(&planted).unwrap_err().to_string();
    assert!(error.contains("production tracker"), "{error}");
    let error = refuse_production_readonly(&planted)
        .unwrap_err()
        .to_string();
    assert!(error.contains("production tracker"), "{error}");
}

#[test]
fn state_socket_refuses_a_symlinked_socket() {
    let dir = tempfile::TempDir::new().unwrap();
    let state = dir.path().join("state");
    std::fs::create_dir(&state).unwrap();
    std::os::unix::fs::symlink(
        dir.path().join("production.sock"),
        state.join("cadence.sock"),
    )
    .unwrap();
    let error = crate::client::rpc_state(&state, "health", json!({})).unwrap_err();
    assert!(
        error.to_string().contains("must not be a symlink"),
        "{error}"
    );
}

#[test]
fn state_socket_refuses_a_hard_linked_socket() {
    let dir = tempfile::TempDir::new().unwrap();
    let state = dir.path().join("state");
    std::fs::create_dir(&state).unwrap();
    let socket = state.join("cadence.sock");
    let _listener = std::os::unix::net::UnixListener::bind(&socket).unwrap();
    if std::fs::hard_link(&socket, state.join("other.sock")).is_err() {
        return;
    }
    let error = crate::client::rpc_state(&state, "health", json!({})).unwrap_err();
    assert!(error.to_string().contains("hard-linked"), "{error}");
}

#[test]
fn profile_parses_only_the_sandbox_prefix() {
    assert_eq!(
        parse_profile(Some("sandbox:smoke")).as_deref(),
        Some("smoke")
    );
    assert_eq!(parse_profile(Some("production")), None);
    assert_eq!(parse_profile(None), None);
}

#[test]
fn global_gate_refuses_under_a_profile_and_honours_the_opt_in() {
    assert!(global_gate(None, None, "x").is_ok());
    let hard = global_gate(Some("s"), None, "`ui tailscale`").unwrap_err();
    assert!(hard.to_string().contains("sandbox:s"), "{hard}");
    assert!(global_gate(Some("s"), Some(false), "merge").is_err());
    assert!(global_gate(Some("s"), Some(true), "merge").is_ok());
}

#[test]
fn names_are_one_safe_segment() {
    for ok in ["a", "smoke", "cad-310", "0", &"a".repeat(32)] {
        assert!(validate_name(ok).is_ok(), "{ok}");
    }
    for bad in ["", "-a", "A", "a/b", "..", "a b", "a_b", &"a".repeat(33)] {
        assert!(validate_name(bad).is_err(), "{bad}");
    }
}

#[test]
fn resolved_follows_symlinks_through_a_missing_tail() {
    let dir = tempfile::TempDir::new().unwrap();
    let real = dir.path().join("real");
    std::fs::create_dir(&real).unwrap();
    std::os::unix::fs::symlink(&real, dir.path().join("link")).unwrap();
    assert_eq!(
        resolved(&dir.path().join("link/missing/x")),
        std::fs::canonicalize(&real).unwrap().join("missing/x")
    );
}

#[test]
fn owner_of_needs_state_beside_a_marker_naming_its_root() {
    let dir = tempfile::TempDir::new().unwrap();
    let root = dir.path().join("sbx");
    std::fs::create_dir_all(root.join("state")).unwrap();
    // No marker: an ordinary state dir.
    assert_eq!(owner_of(&root.join("state")).unwrap(), None);
    std::fs::write(root.join(MARKER), r#"{"name":"sbx"}"#).unwrap();
    assert_eq!(
        owner_of(&root.join("state")).unwrap().as_deref(),
        Some("sbx")
    );
    // Only `<root>/state` belongs to the sandbox.
    assert_eq!(owner_of(&root.join("pm")).unwrap(), None);
    // A marker naming another sandbox, or unreadable, refuses.
    std::fs::write(root.join(MARKER), r#"{"name":"other"}"#).unwrap();
    let err = owner_of(&root.join("state")).unwrap_err();
    assert!(err.to_string().contains("ungated"), "{err}");
    std::fs::write(root.join(MARKER), "not json").unwrap();
    assert!(owner_of(&root.join("state")).is_err());
}

#[test]
fn resolved_pops_dotdot_where_the_filesystem_would() {
    let dir = tempfile::TempDir::new().unwrap();
    let real = dir.path().join("real");
    std::fs::create_dir_all(real.join("sub")).unwrap();
    std::os::unix::fs::symlink(real.join("sub"), dir.path().join("link")).unwrap();
    let canon = std::fs::canonicalize(&real).unwrap();
    // A `..` after a missing component pops it, as a create would.
    assert_eq!(resolved(&real.join("missing/../x")), canon.join("x"));
    // A `..` after a symlink leaves its target, not the link.
    assert_eq!(resolved(&dir.path().join("link/../y")), canon.join("y"));
}

#[test]
fn production_port_is_refused_only_under_a_profile() {
    assert!(production_port_gate(None, 3010).is_ok());
    assert!(production_port_gate(Some("x"), 3111).is_ok());
    let err = production_port_gate(Some("x"), 3010).unwrap_err();
    assert!(err.to_string().contains("sandbox:x"), "{err}");
}

/// Only a `--port` the caller typed can be "omitted"; a taken port
/// from `state/ui.json` says where it came from.
#[test]
fn a_taken_port_hint_names_where_the_port_came_from() {
    let dir = tempfile::TempDir::new().unwrap();
    let sb = Sandbox {
        name: "pt".into(),
        base: dir.path().to_path_buf(),
        root: dir.path().join("pt"),
    };
    std::fs::create_dir_all(sb.state_dir()).unwrap();
    let held = TcpListener::bind(("127.0.0.1", 0)).unwrap();
    let port = held.local_addr().unwrap().port();
    std::fs::write(
        sb.state_dir().join("ui.json"),
        format!(r#"{{"port":{port}}}"#),
    )
    .unwrap();
    let persisted = choose_port(&sb, None, &None).unwrap_err().to_string();
    assert!(persisted.contains("state/ui.json"), "{persisted}");
    assert!(!persisted.contains("omit it"), "{persisted}");
    let typed = choose_port(&sb, Some(port), &None).unwrap_err().to_string();
    assert!(typed.contains("omit it"), "{typed}");
}

/// A forged marker beside a `state` symlink onto another dir is
/// refused, never adopted — it would exempt that dir's database from
/// the rollout gates.
#[test]
fn owner_of_refuses_a_symlinked_state_beside_a_forged_marker() {
    let dir = tempfile::TempDir::new().unwrap();
    let elsewhere = dir.path().join("elsewhere");
    std::fs::create_dir_all(&elsewhere).unwrap();
    let root = dir.path().join("x");
    std::fs::create_dir_all(&root).unwrap();
    std::os::unix::fs::symlink(&elsewhere, root.join("state")).unwrap();
    std::fs::write(root.join(MARKER), r#"{"name":"x"}"#).unwrap();
    let err = owner_of(&root.join("state")).unwrap_err();
    assert!(err.to_string().contains("not the root's own"), "{err}");
    assert!(!crate::rollout::sandbox_exempt(&root.join("state")));
}

/// CAD-1187: the dev gate is the store's. A root marker alone, a
/// dev marker copied to another store, and a store outside the base
/// are not dev stores; only the marker naming this very store under
/// the base is.
#[test]
fn dev_owner_needs_the_marker_in_the_store_and_the_base() {
    let dir = tempfile::TempDir::new().unwrap();
    let base = dir.path().join("base");
    let root = base.join("sbx");
    let state = root.join("state");
    std::fs::create_dir_all(&state).unwrap();
    std::fs::write(root.join(MARKER), r#"{"name":"sbx"}"#).unwrap();
    // Root marker only (the pre-CAD-1187 exemption): not a dev store.
    assert_eq!(dev_owner_under(&state, Some(&base)).unwrap(), None);
    let sb = Sandbox::from_state_dir(&state).unwrap();
    write_dev_marker(&sb).unwrap();
    assert_eq!(
        dev_owner_under(&state, Some(&base)).unwrap().as_deref(),
        Some("sbx")
    );
    // Same store, but the base is somewhere else.
    assert_eq!(dev_owner_under(&state, Some(dir.path())).unwrap(), None);
    assert_eq!(dev_owner_under(&state, None).unwrap(), None);
    // A copied marker names another store's path.
    let other = dir.path().join("elsewhere/sbx");
    std::fs::create_dir_all(other.join("state")).unwrap();
    std::fs::write(other.join(MARKER), r#"{"name":"sbx"}"#).unwrap();
    std::fs::copy(state.join(DEV_MARKER), other.join("state").join(DEV_MARKER)).unwrap();
    assert_eq!(
        dev_owner_under(&other.join("state"), Some(&dir.path().join("elsewhere"))).unwrap(),
        None
    );
}

#[test]
fn env_lines_quote_paths() {
    let sb = Sandbox {
        name: "q".into(),
        base: PathBuf::from("/t/it's"),
        root: PathBuf::from("/t/it's/q"),
    };
    let text = env_lines(&sb, Some(3111), false);
    assert!(
        text.contains(r"export CADENCE_STATE_DIR='/t/it'\''s/q/state'"),
        "{text}"
    );
    assert!(
        text.contains("export CADENCE_PROFILE='sandbox:q'"),
        "{text}"
    );
    assert!(
        text.contains(r"export CADENCE_SANDBOX_ROOT='/t/it'\''s'"),
        "{text}"
    );
    // Like the sandbox's own children, never a pane or rollout
    // identity — and no grant the marker did not record.
    assert!(
        text.contains("unset CADENCE_ALIAS CADENCE_ROLLOUT_AS CADENCE_SANDBOX_ALLOW_GLOBAL\n"),
        "{text}"
    );
    assert!(text.contains("127.0.0.1:3111"), "{text}");
}

/// The suite's port fence: a second opener on the same file is a
/// different open-file-description, so its `flock` contends like
/// another process's — no separate process needed.
#[test]
fn a_fenced_port_is_refused_until_the_lease_drops() {
    let dir = tempfile::TempDir::new().unwrap();
    let lock_dir = Some(dir.path().to_path_buf());
    // No dir configured: no protocol, nothing is held.
    assert!(fenced_lease(&None, 3111).unwrap().is_none());
    let held = fenced_lease(&lock_dir, 3111).unwrap();
    assert!(held.is_some());
    assert!(fenced_lease(&lock_dir, 3111).is_err());
    assert!(fenced_lease(&lock_dir, 3112).unwrap().is_some());
    drop(held);
    assert!(fenced_lease(&lock_dir, 3111).unwrap().is_some());
}

/// A fence the suite already holds for the sandbox's own claim is
/// not a refusal — `choose_port` takes the port with no lease of
/// its own while the holder keeps the bind window closed. A held
/// fence with a foreign (or no) claim still refuses.
#[test]
fn a_fence_held_for_the_sandbox_is_not_a_refusal() {
    use std::io::Write;
    let dir = tempfile::TempDir::new().unwrap();
    let lock_dir = Some(dir.path().join("locks"));
    std::fs::create_dir_all(lock_dir.as_ref().unwrap()).unwrap();
    let free = TcpListener::bind(("127.0.0.1", 0)).unwrap();
    let port = free.local_addr().unwrap().port();
    drop(free);
    let sb = Sandbox {
        name: "iso".into(),
        base: dir.path().join("base"),
        root: dir.path().join("base").join("iso"),
    };
    std::fs::create_dir_all(sb.state_dir()).unwrap();
    std::fs::write(
        sb.state_dir().join("ui.json"),
        format!(r#"{{"port":{port}}}"#),
    )
    .unwrap();

    // The suite holds the fence without a claim: refused.
    let foreign = fenced_lease(&lock_dir, port).unwrap().unwrap();
    assert!(choose_port(&sb, None, &lock_dir).is_err());

    // The same hold named for this sandbox: proceeds, and the
    // caller's fence — not ours — covers the bind.
    let mut claim = &foreign;
    claim.write_all(port_claim("iso").as_bytes()).unwrap();
    let (picked, fence) = choose_port(&sb, None, &lock_dir).unwrap();
    assert_eq!(picked, port);
    assert!(fence.is_none());

    // Another sandbox's claim is foreign to this one.
    let other = Sandbox {
        name: "other".into(),
        base: dir.path().join("base"),
        root: dir.path().join("base").join("other"),
    };
    std::fs::create_dir_all(other.state_dir()).unwrap();
    std::fs::write(
        other.state_dir().join("ui.json"),
        format!(r#"{{"port":{port}}}"#),
    )
    .unwrap();
    assert!(choose_port(&other, None, &lock_dir).is_err());
}

/// CAD-1206: a board whose exe is not named like cadence is invisible
/// to `ui stop`/`dev down` (the CAD-1081 identity check), so a build
/// the board could not be found under is refused before any child is
/// started, never left running as an orphan.
#[test]
fn runnable_refuses_a_build_the_board_could_not_be_found_under() {
    use std::os::unix::fs::PermissionsExt;
    let dir = tempfile::Builder::new()
        .prefix("c1206-")
        .tempdir_in("/tmp")
        .unwrap();
    for (name, ok) in [
        ("cadence", true),
        ("cadence-new", true),
        ("cadence-old", true),
        ("a", false),
        ("cadencex", false),
        ("sleep", false),
    ] {
        let bin = dir.path().join(name);
        std::fs::write(&bin, "#!/bin/sh\n").unwrap();
        std::fs::set_permissions(&bin, std::fs::Permissions::from_mode(0o755)).unwrap();
        assert_eq!(runnable(&bin).is_ok(), ok, "{name}");
    }
}
