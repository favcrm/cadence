//! Resolve the operator's OMP review role before registration, outside the PR checkout.
use super::{pi_command, pi_master_env_scrub, resolve_pi_launch_command, ProviderEnv};
use crate::error::{Error, Result};
use serde_json::Value;
use std::io::Read;
use std::os::fd::OwnedFd;
use std::os::unix::net::UnixStream;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

const KEY: &str = "task.agentModelOverrides";

/// Resolve on every launch. No model or effort is taken from the reviewed tree,
/// the hosted profile, a different role, or the daemon's default model.
pub fn resolve_omp_review_role(env: &ProviderEnv, role: &str) -> Result<(String, Option<String>)> {
    let env = crate::adapter::provider_env_for("omp", env);
    let executable = resolve_pi_launch_command(&env, env.var("PATH").as_deref())
        .map_err(|_| Error::rejected("OMP review configuration executable unavailable"))?;
    let mut command = Command::new(executable);
    pi_master_env_scrub().apply(&mut command);
    command
        .args(pi_command(&env).into_iter().skip(1))
        .args(["config", "get", KEY, "--json"])
        .current_dir("/")
        .stdin(Stdio::null())
        .stderr(Stdio::null());
    let data = read_config(command)?;
    let invalid = || Error::rejected("invalid OMP review configuration");
    let raw = std::str::from_utf8(&data).map_err(|_| invalid())?;
    crate::model_defaults::reject_duplicate_json_keys(raw).map_err(|_| invalid())?;
    let settings: Value = serde_json::from_str(raw).map_err(|_| invalid())?;
    omp_review_model(&settings, role)
}

// Bound both bytes and time, including when a wrapper exits but leaves stdout open.
fn read_config(mut command: Command) -> Result<Vec<u8>> {
    let unavailable = || Error::rejected("OMP review configuration unavailable");
    let (mut output, writer) = UnixStream::pair().map_err(|_| unavailable())?;
    output.set_nonblocking(true).map_err(|_| unavailable())?;
    command.stdout(Stdio::from(OwnedFd::from(writer)));
    let mut child = crate::reaper::spawn(&mut command).map_err(|_| unavailable())?;
    drop(command);
    let deadline = Instant::now() + Duration::from_secs(5);
    let mut data = Vec::new();
    let mut buffer = [0u8; 4096];
    let mut eof = false;
    let mut exited = false;
    while Instant::now() < deadline {
        if !exited {
            match child.try_wait() {
                Ok(Some(status)) if status.success() => exited = true,
                Ok(None) => {}
                _ => break,
            }
        }
        if !eof {
            match output.read(&mut buffer) {
                Ok(0) => eof = true,
                Ok(n) if data.len() + n <= 64 * 1024 => {
                    data.extend_from_slice(&buffer[..n]);
                    continue;
                }
                Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {}
                _ => break,
            }
        }
        if eof && exited {
            return Ok(data);
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    let _ = child.kill();
    let _ = child.wait();
    Err(unavailable())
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
            crate::adapter::registry::pi_effort(effort)?;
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
