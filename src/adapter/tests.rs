/// CAD-1624: omp rides the Pi adapter with its own program. The override
/// must stay on the copy — a shared map would silently launch every pi
/// agent as omp, and vice versa.
#[test]
fn with_var_does_not_mutate_the_shared_env() {
    let env = ProviderEnv::default();
    env.set("CADENCE_PI_COMMAND", "pi");
    let omp = env.with_var("CADENCE_PI_COMMAND", "omp");
    assert_eq!(env.var("CADENCE_PI_COMMAND").as_deref(), Some("pi"));
    assert_eq!(omp.var("CADENCE_PI_COMMAND").as_deref(), Some("omp"));
}

/// CAD-1624/CAD-1633: the omp endpoint runs its own program only when
/// the configured command is absent, blank or the bare default `pi`;
/// any explicit command (operator or sealed fixture) wins, and the
/// shared map is never mutated. Display code recomputing launch policy
/// uses the same rule.
#[test]
fn provider_env_keeps_explicit_commands_and_defaults_omp() {
    let absent = ProviderEnv::default();
    assert_eq!(
        provider_env_for("omp", &absent)
            .var("CADENCE_PI_COMMAND")
            .as_deref(),
        Some("omp")
    );
    for default in ["", "   ", "pi", " pi "] {
        let env = ProviderEnv::default();
        env.set("CADENCE_PI_COMMAND", default);
        assert_eq!(
            provider_env_for("omp", &env)
                .var("CADENCE_PI_COMMAND")
                .as_deref(),
            Some("omp"),
            "{default:?}"
        );
        assert_eq!(
            env.var("CADENCE_PI_COMMAND").as_deref(),
            Some(default),
            "shared env mutated for {default:?}"
        );
    }
    for explicit in ["/bin/false", "/opt/omp/bin/omp --flag"] {
        let env = ProviderEnv::default();
        env.set("CADENCE_PI_COMMAND", explicit);
        assert_eq!(
            provider_env_for("omp", &env)
                .var("CADENCE_PI_COMMAND")
                .as_deref(),
            Some(explicit)
        );
    }
    let env = ProviderEnv::default();
    env.set("CADENCE_PI_COMMAND", "pi");
    assert_eq!(
        provider_env_for("pi", &env)
            .var("CADENCE_PI_COMMAND")
            .as_deref(),
        Some("pi")
    );
}

/// CAD-1009: the slot stands for the token wherever the daemon's
/// block puts it (many places), all filled with the one token; and
/// an endpoint that cannot redeem loses the whole block, not just
/// the first slot.
#[test]
fn turn_slot_fills_every_token_position_or_drops_the_block() {
    let slot = "<<cadence-turn-slot:abc>>";
    let block = crate::master::scoped_verb_reference(
        "i",
        "c",
        "m1",
        slot,
        std::path::Path::new("/t"),
        &crate::app_assistant::Declared {
            actions: ["segments.save".to_string()].into(),
            ..Default::default()
        },
    )
    .unwrap();
    let prompt = format!("[App context]\n{block}\n\nhello");
    assert!(prompt.matches(slot).count() >= 2);
    let filled = with_turn_token(&prompt, Some(slot), "pi-1-ff");
    assert!(!filled.contains(slot));
    assert!(filled.matches("pi-1-ff").count() >= 2);
    assert_eq!(with_turn_token("x", None, "t"), "x");
    let dropped = without_turn_slot(&prompt, slot);
    assert_eq!(dropped, "[App context]\n\nhello");
}

use std::process::Command;

use super::*;

fn assert_child_lacks_secrets(command: &mut Command) {
    let output = command.output().expect("spawn env");
    let text = String::from_utf8_lossy(&output.stdout);
    assert!(
        !text.contains("cog_test_secret_value"),
        "spawned env contained a devin cloud secret:\n{text}"
    );
    for name in CLOUD_SECRET_ENV {
        assert!(
            !text
                .lines()
                .any(|line| line.starts_with(&format!("{name}="))),
            "{name} leaked into a spawned worker:\n{text}"
        );
    }
}

#[test]
fn spawned_worker_env_drops_devin_cloud_secrets() {
    let mut pane = Command::new("env");
    for name in CLOUD_SECRET_ENV {
        pane.env(name, "cog_test_secret_value");
    }
    pane.args(cloud_secret_env_prefix().split_whitespace());
    assert_child_lacks_secrets(&mut pane);

    let claude = claude::claude_env_scrub();
    let mut managed = Command::new("env");
    for name in CLOUD_SECRET_ENV {
        assert!(claude.removes_name(name), "claude scrub missed {name}");
        managed.env(name, "cog_test_secret_value");
        managed.env_remove(name);
    }
    assert_child_lacks_secrets(&mut managed);

    let agy = agy::agy_env_scrub();
    for name in CLOUD_SECRET_ENV {
        assert!(agy.removes_name(name), "agy scrub missed {name}");
    }

    let codex = codex::scrub_names();
    let mut app = Command::new("env");
    for name in CLOUD_SECRET_ENV {
        assert!(codex.contains(name), "codex scrub missed {name}");
        app.env(name, "cog_test_secret_value");
        app.env_remove(name);
    }
    assert_child_lacks_secrets(&mut app);
}

/// `isolate_for_test` — the armed-fixture seal `Shared::new_leased`
/// invokes. Pure `ProviderEnv` cases only: every scenario is armed
/// through the env's own entries and a synthetic inherited lookup,
/// never by reading or mutating the shared process environment.
mod isolate_for_test {
    use super::*;

    /// Lookup table → the injected `inherited` closure.
    fn inherits<'a>(table: &'a [(&'a str, &'a str)]) -> impl Fn(&str) -> Option<String> + 'a {
        move |name| {
            table
                .iter()
                .find(|(n, _)| *n == name)
                .map(|(_, v)| v.to_string())
        }
    }

    /// A fixture that mocked nothing: every provider command
    /// resolves to `false`, held on this env so `var()` answers
    /// `REFUSED_COMMAND` without consulting ambient env.
    #[test]
    fn missing_commands_seal_to_refused() {
        let env = ProviderEnv::default();
        env.isolate_for_test_with(|_| None).unwrap();
        for name in PROVIDER_COMMAND_VARS {
            assert_eq!(env.own(name).as_deref(), Some(REFUSED_COMMAND), "{name}");
        }
    }

    /// A blank override — the value adapters silently fall past to
    /// the real CLI — must refuse, whether it sits on the env or
    /// arrives inherited.
    #[test]
    fn blank_overrides_refuse() {
        let env = ProviderEnv::default();
        env.set("CADENCE_CLAUDE_COMMAND", "");
        let err = env.isolate_for_test_with(|_| None).unwrap_err().to_string();
        assert!(err.contains("CADENCE_CLAUDE_COMMAND"), "{err}");

        let env = ProviderEnv::default();
        env.set("CADENCE_TMUX_COMMAND", "   ");
        assert!(env.isolate_for_test_with(|_| None).is_err());

        let env = ProviderEnv::default();
        let err = env
            .isolate_for_test_with(inherits(&[("CADENCE_TMUX_COMMAND", "\t")]))
            .unwrap_err()
            .to_string();
        assert!(err.contains("CADENCE_TMUX_COMMAND"), "{err}");
    }

    /// The supported mock channel, both forms: an explicit fake
    /// command set on the env survives verbatim, and a nonempty
    /// inherited fake is snapshotted into the env — `var()`
    /// resolves it from this env's own entries (visible via
    /// `vars()`), not from ambient env.
    #[test]
    fn explicit_and_inherited_fakes_are_preserved() {
        let env = ProviderEnv::default();
        env.set("CADENCE_CLAUDE_COMMAND", "python3 /fixtures/fake-claude.py");
        env.isolate_for_test_with(inherits(&[("CADENCE_TMUX_COMMAND", "/fixtures/fake-tmux")]))
            .unwrap();
        assert_eq!(
            env.var("CADENCE_CLAUDE_COMMAND").as_deref(),
            Some("python3 /fixtures/fake-claude.py")
        );
        assert_eq!(
            env.own("CADENCE_TMUX_COMMAND").as_deref(),
            Some("/fixtures/fake-tmux")
        );
        assert!(env.vars().contains(&(
            "CADENCE_TMUX_COMMAND".to_string(),
            "/fixtures/fake-tmux".to_string()
        )));
    }

    /// An own entry wins over the inherited value — a fixture's
    /// explicit mock is never displaced by ambient env.
    #[test]
    fn own_override_wins_over_inherited() {
        let env = ProviderEnv::default();
        env.set("CADENCE_CLAUDE_COMMAND", "/fixture/fake-claude");
        env.isolate_for_test_with(inherits(&[(
            "CADENCE_CLAUDE_COMMAND",
            "/ambient/other-claude",
        )]))
        .unwrap();
        assert_eq!(
            env.var("CADENCE_CLAUDE_COMMAND").as_deref(),
            Some("/fixture/fake-claude")
        );
    }

    /// Validation precedes every write: a refused env retains
    /// exactly its prior entries — no half-sealed state.
    #[test]
    fn a_refused_env_is_not_partially_sealed() {
        let env = ProviderEnv::default();
        env.set("CADENCE_PM_DIR", "/fixture/pm");
        env.set("CADENCE_TMUX_COMMAND", "");
        assert!(env.isolate_for_test_with(|_| None).is_err());
        assert_eq!(env.own("CADENCE_PM_DIR").as_deref(), Some("/fixture/pm"));
        for name in PROVIDER_COMMAND_VARS {
            if name != "CADENCE_TMUX_COMMAND" {
                assert!(
                    env.own(name).is_none(),
                    "{name} was sealed before the error"
                );
            }
        }
    }

    /// Non-command configuration rides the same env and is not
    /// provider-boundary state — the seal leaves it alone.
    #[test]
    fn unrelated_config_is_preserved() {
        let env = ProviderEnv::default();
        env.set("CADENCE_PM_DIR", "/fixture/pm");
        env.set("CADENCE_PROFILE", "sandbox:x");
        env.set("CADENCE_DAEMON_ID", "inst-1");
        env.isolate_for_test_with(|_| None).unwrap();
        assert_eq!(env.own("CADENCE_PM_DIR").as_deref(), Some("/fixture/pm"));
        assert_eq!(env.own("CADENCE_PROFILE").as_deref(), Some("sandbox:x"));
        assert_eq!(env.own("CADENCE_DAEMON_ID").as_deref(), Some("inst-1"));
    }

    /// Production behavior is unchanged: a fresh default env
    /// carries no entries — nothing is refused, injected, or
    /// rewritten until the armed-seam path asks for it.
    #[test]
    fn default_env_is_untouched() {
        let env = ProviderEnv::default();
        assert!(env.vars().is_empty());
        for name in PROVIDER_COMMAND_VARS {
            assert!(env.own(name).is_none(), "{name}");
        }
    }
}

/// CAD-310: the tracker and profile a launched agent gets back are
/// the daemon's own values; an empty one is not re-injected.
#[test]
fn daemon_context_env_is_the_daemon_tracker_and_profile() {
    let env = ProviderEnv::default();
    env.set("CADENCE_PM_DIR", "/sbx/pm");
    env.set("CADENCE_PROFILE", "sandbox:x");
    assert_eq!(
        daemon_context_env(&env),
        vec![
            ("CADENCE_PM_DIR".to_string(), "/sbx/pm".to_string()),
            ("CADENCE_PROFILE".to_string(), "sandbox:x".to_string()),
        ]
    );
    env.set("CADENCE_PROFILE", "");
    assert_eq!(
        daemon_context_env(&env),
        vec![("CADENCE_PM_DIR".to_string(), "/sbx/pm".to_string())]
    );
}

#[test]
fn prepend_bin_dir_to_path_puts_daemon_dir_first_without_duplicates() {
    let dir = std::path::Path::new("/opt/cadence/bin");
    assert_eq!(
        prepend_bin_dir_to_path(dir, Some("/home/user/.local/bin:/usr/bin")),
        "/opt/cadence/bin:/home/user/.local/bin:/usr/bin"
    );
    assert_eq!(
        prepend_bin_dir_to_path(
            dir,
            Some("/opt/cadence/bin:/home/user/.local/bin:/opt/cadence/bin")
        ),
        "/opt/cadence/bin:/home/user/.local/bin"
    );
    assert_eq!(prepend_bin_dir_to_path(dir, None), "/opt/cadence/bin");
}

#[test]
fn a_provider_log_keeps_only_the_newest_cap() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("worker.provider.log");
    let cap = PROVIDER_LOG_MAX_BYTES as usize;
    let mut data = vec![b'x'; cap + 4096];
    let tail = b"newest-line\n";
    let at = data.len() - tail.len();
    data[at..].copy_from_slice(tail);
    std::fs::write(&path, data).unwrap();
    drop(open_provider_log(&path).unwrap());
    let after = std::fs::read(&path).unwrap();
    assert_eq!(after.len(), cap);
    assert!(after.ends_with(tail));
    // A log under the cap is untouched.
    std::fs::write(&path, b"short log").unwrap();
    drop(open_provider_log(&path).unwrap());
    assert_eq!(std::fs::read(&path).unwrap(), b"short log");

    // A scratch agents/ dir: four over-cap logs shrink to the cap each.
    let agents = dir.path().join("agents");
    std::fs::create_dir(&agents).unwrap();
    for i in 0..4 {
        let log = agents.join(format!("worker-{i}.provider.log"));
        std::fs::write(&log, vec![b'x'; cap + 1024]).unwrap();
    }
    let total = |dir: &std::path::Path| {
        std::fs::read_dir(dir)
            .unwrap()
            .map(|entry| entry.unwrap().metadata().unwrap().len())
            .sum::<u64>()
    };
    let before = total(&agents);
    for i in 0..4 {
        let log = agents.join(format!("worker-{i}.provider.log"));
        drop(open_provider_log(&log).unwrap());
    }
    let after = total(&agents);
    assert!(after <= 4 * PROVIDER_LOG_MAX_BYTES);
    eprintln!(
        "scratch agents/ 4 logs: before={before} bytes, after={after} bytes, cap={}",
        PROVIDER_LOG_MAX_BYTES
    );
}
