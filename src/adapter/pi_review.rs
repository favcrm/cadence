//! Resolve the operator's OMP review role before registration, outside the PR checkout.
use super::{pi_command, pi_master_env_scrub, resolve_pi_launch_command, ProviderEnv};
use crate::error::{Error, Result};
use serde_json::Value;
use std::process::Command;
use std::time::Duration;

const KEY: &str = "task.agentModelOverrides";

/// Resolve on every launch. No model or effort is taken from the reviewed tree,
/// the hosted profile, a different role, or the daemon's default model.
pub fn resolve_omp_review_role(env: &ProviderEnv, role: &str) -> Result<(String, Option<String>)> {
    omp_review_model(&operator_setting(env, KEY)?, role)
}

/// Only trusted parent-side calls use this environment. In particular, the
/// gateway and role lookup must select the very same executable and store.
pub(super) fn operator_command(
    env: &ProviderEnv,
    gateway: Option<(&std::path::Path, &str, &str)>,
) -> Result<Command> {
    let env = crate::adapter::provider_env_for("omp", env);
    if env.var("PI_CONFIG_DIR").is_some() {
        return Err(Error::rejected(
            "OMP reviewer requires a supported operator configuration root",
        ));
    }
    let executable = resolve_pi_launch_command(&env, env.var("PATH").as_deref())
        .map_err(|_| Error::rejected("OMP review configuration executable unavailable"))?;
    let mut command = if let Some((node, model, effort)) = gateway {
        let mut cmd = Command::new(node);
        cmd.args([
            "--input-type=module",
            "-e",
            include_str!("pi_review_gateway.mjs"),
            "--",
            model,
            effort,
        ])
        .arg(executable);
        cmd
    } else {
        Command::new(executable)
    };
    pi_master_env_scrub().apply(&mut command);
    // The daemon may have a per-provider home or a dedicated operator store.
    // Never silently switch from that store to the ambient daemon account.
    for key in ["HOME", "PI_CODING_AGENT_DIR"] {
        if let Some(value) = env.var(key) {
            let path = std::path::Path::new(&value);
            if !path.is_absolute() || !path.is_dir() {
                return Err(Error::rejected("invalid OMP operator configuration root"));
            }
            command.env(key, path);
        }
    }
    if let Some(profile) = env.var("OMP_PROFILE") {
        command.env("OMP_PROFILE", profile);
    }
    command
        .current_dir("/")
        .args(pi_command(&env).into_iter().skip(1));
    Ok(command)
}

pub(super) fn operator_setting(env: &ProviderEnv, key: &str) -> Result<Value> {
    let mut command = operator_command(env, None)?;
    command.args(["config", "get", key, "--json"]);
    let (output, bounds) =
        crate::proc::run_bounded_limited(&mut command, Duration::from_secs(5), 64 * 1024)
            .map_err(|_| Error::rejected("OMP review configuration unavailable"))?;
    if !output.status.success() || bounds.stdout_exceeded || bounds.stderr_exceeded {
        return Err(Error::rejected("OMP review configuration unavailable"));
    }
    let invalid = || Error::rejected("invalid OMP review configuration");
    let raw = std::str::from_utf8(&output.stdout).map_err(|_| invalid())?;
    crate::model_defaults::reject_duplicate_json_keys(raw).map_err(|_| invalid())?;
    let settings: Value = serde_json::from_str(raw).map_err(|_| invalid())?;
    if settings["key"] != key || !settings["value"].is_object() {
        return Err(invalid());
    }
    Ok(settings)
}

fn omp_review_model(settings: &Value, role: &str) -> Result<(String, Option<String>)> {
    if !matches!(role, "reviewer" | "security-reviewer")
        || settings.get("key").and_then(Value::as_str) != Some(KEY)
    {
        return Err(Error::rejected("invalid OMP review role configuration"));
    }
    let raw = settings
        .get("value")
        .and_then(|values| values.get(role))
        .and_then(Value::as_str)
        .ok_or_else(|| Error::rejected("OMP review role has no configured model"))?;
    let (model, effort) = match raw.rsplit_once(':') {
        Some((model, effort)) => {
            crate::adapter::registry::pi_effort(effort)
                .map_err(|_| Error::rejected("invalid OMP review effort"))?;
            (model, Some(effort.to_string()))
        }
        None => (raw, None),
    };
    if !model.contains('/')
        || model.split('/').any(|part| {
            part.is_empty()
                || !part
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.'))
        })
    {
        return Err(Error::rejected(
            "OMP review model must be provider-qualified",
        ));
    }
    Ok((crate::model_defaults::validate_model_id(model)?, effort))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn omp_review_role_uses_operator_config_and_refuses_ambiguous_choices() {
        let first = format!("synthetic-{}/model-{}", "provider", 1);
        let second = format!("synthetic-{}/model-{}", "provider", 2);
        let changed = format!("synthetic-{}/model-{}", "provider", 3);
        let mut settings = json!({
            "key": "task.agentModelOverrides",
            "value": {"reviewer": first, "security-reviewer": format!("{second}:high")},
            "type": "record"
        });
        assert_eq!(
            omp_review_model(&settings, "reviewer").unwrap(),
            (first.clone(), None)
        );
        assert_eq!(
            omp_review_model(&settings, "security-reviewer").unwrap(),
            (second, Some("high".into()))
        );
        settings["value"]["security-reviewer"] = json!(changed);
        assert_eq!(
            omp_review_model(&settings, "security-reviewer").unwrap(),
            (changed, None)
        );
        for invalid in [
            json!(null),
            json!({}),
            json!({"key": KEY, "value": {}}),
            json!({"key": KEY, "value": {"reviewer": []}}),
            json!({"key": KEY, "value": {"reviewer": ""}}),
            json!({"key": KEY, "value": {"reviewer": "unqualified"}}),
            json!({"key": KEY, "value": {"reviewer": format!("{first}:unknown")}}),
            json!({"key": KEY, "value": {"reviewer": format!("{first}:high:low")}}),
        ] {
            assert!(
                omp_review_model(&invalid, "reviewer").is_err(),
                "invalid operator setting accepted: {invalid}"
            );
        }
        assert!(omp_review_model(&settings, "untrusted").is_err());
    }

    #[test]
    fn omp_review_role_uses_the_selected_store_without_home_fallback() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("selected");
        std::fs::create_dir(&root).unwrap();
        let script = dir.path().join("omp.sh");
        std::fs::write(&script, r#"
            if [ "$PI_CODING_AGENT_DIR" = "$HOME/selected" ] && [ "$OMP_PROFILE" = "isolated" ]; then
                cat "$PI_CODING_AGENT_DIR/settings"
            else
                echo '{"key":"task.agentModelOverrides","value":{"reviewer":"fixture/wrong-home"}}'
            fi
        "#).unwrap();
        let env = ProviderEnv::refusing_providers();
        env.set(
            "CADENCE_PI_COMMAND",
            format!("/bin/sh {}", script.display()),
        );
        env.set("HOME", dir.path().to_str().unwrap());
        env.set("PI_CODING_AGENT_DIR", root.to_str().unwrap());
        env.set("OMP_PROFILE", "isolated");
        let settings = root.join("settings");
        std::fs::write(
            &settings,
            json!({"key":KEY,"value":{"reviewer":"fixture/selected"}}).to_string(),
        )
        .unwrap();
        assert_eq!(
            resolve_omp_review_role(&env, "reviewer").unwrap().0,
            "fixture/selected"
        );
        // A config-root override must never be stripped and silently fall
        // back to an otherwise valid, but different, operator store.
        let other = env.with_var("PI_CONFIG_DIR", ".other-omp");
        assert!(resolve_omp_review_role(&other, "reviewer").is_err());
        std::fs::write(&settings, json!({"key":KEY,"value":{}}).to_string()).unwrap();
        assert!(resolve_omp_review_role(&env, "reviewer").is_err());
        env.set("PI_CODING_AGENT_DIR", "relative");
        assert!(resolve_omp_review_role(&env, "reviewer").is_err());
    }

    #[test]
    fn omp_review_role_reads_fresh_operator_settings_outside_the_checkout() {
        let dir = tempfile::tempdir().unwrap();
        let script = dir.path().join("role.sh");
        let env = ProviderEnv::refusing_providers();
        env.set(
            "CADENCE_PI_COMMAND",
            format!("/bin/sh {}", script.display()),
        );
        let lookup = |json: &str, exit: i32| {
            std::fs::write(&script, format!(
                "[ \"$PWD\" = / ] && [ \"$*\" = 'config get task.agentModelOverrides --json' ] || exit 1\nprintf '%s' '{json}'\nexit {exit}\n"
            )).unwrap();
            resolve_omp_review_role(&env, "reviewer")
        };
        for id in [1, 2] {
            let model = format!("fixture/model-{id}");
            let settings = json!({"key": KEY, "value": {"reviewer": model}}).to_string();
            assert_eq!(lookup(&settings, 0).unwrap(), (model, None));
            assert!(lookup(&settings, 1).is_err());
        }
        assert!(lookup(r#"{"key":"task.agentModelOverrides","value":{"reviewer":"fixture/a","reviewer":"fixture/b"}}"#, 0).is_err());
        assert!(lookup(&"x".repeat(65537), 0).is_err());
    }
}
