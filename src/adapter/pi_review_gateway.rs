//! An opt-in, per-launch OMP provider connection. Only the runner's helper
//! sees operator settings. Session files live outside its disposable client home.
use super::pi_review::{operator_command, operator_setting};
use super::ProviderEnv;
use crate::error::{Error, Result};
use serde_json::{json, Value};
use std::io::{BufRead, BufReader, Read};
use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
use std::os::unix::process::CommandExt;
use std::path::Path;
use std::process::{Child, Stdio};
use std::time::Duration;

pub(super) struct ReviewGateway {
    child: Child,
    home: tempfile::TempDir,
    url: String,
}

#[derive(serde::Deserialize)]
struct Ready {
    port: u16,
    token: String,
}

impl ReviewGateway {
    pub(super) fn start(
        env: &ProviderEnv,
        node: &Path,
        role: &str,
        model: &str,
        effort: &str,
        dir: &Path,
        worker: &mut Vec<(String, String)>,
    ) -> Result<Self> {
        if !node.is_absolute() {
            return Err(Error::rejected("CADENCE_OMP_REVIEW_NODE must be absolute"));
        }
        if ["OMP_AUTH_BROKER_URL", "OMP_AUTH_BROKER_ACCOUNT_POOL_FILE"]
            .iter()
            .any(|key| env.var(key).is_some())
        {
            return Err(Error::rejected(
                "OMP review gateway requires a local store without broker overrides",
            ));
        }
        let (provider, _) = model.split_once('/').ok_or_else(unavailable)?;
        // stdio uses a model selector, not a task agent. Do not broaden a
        // task's account pool or send the review to a configured fallback.
        let pools = operator_setting(env, "task.agentAccountPools")?;
        let chains = operator_setting(env, "retry.fallbackChains")?;
        if pools["value"].get(role).is_some()
            || chains["value"]
                .as_object()
                .ok_or_else(unavailable)?
                .iter()
                .any(|(key, chain)| {
                    (key == "default"
                        || key == model
                        || key
                            .strip_suffix('*')
                            .is_some_and(|prefix| model.starts_with(prefix)))
                        && !chain.as_array().is_some_and(Vec::is_empty)
                })
        {
            return Err(Error::rejected(
                "OMP review gateway requires a single route without a task account pool",
            ));
        }
        let home = tempfile::Builder::new()
            .prefix("review-")
            .permissions(std::fs::Permissions::from_mode(0o700))
            .tempdir_in(dir)?;
        let mut cmd = operator_command(env, Some((node, model, effort)))?;
        let child = crate::reaper::spawn(
            cmd.stdin(Stdio::piped())
                .stdout(Stdio::piped())
                .stderr(Stdio::null())
                .process_group(0),
        )
        .map_err(|_| unavailable())?;
        let mut gateway = Self {
            child,
            home,
            url: String::new(),
        };
        // Keep stdin open for the lifetime of the RPC worker. Do not include
        // the local bearer or subprocess output in any error, log or argv.
        let stdout = gateway.child.stdout.take().ok_or_else(unavailable)?;
        let (tx, rx) = std::sync::mpsc::sync_channel(1);
        std::thread::spawn(move || {
            if let Some(Ok(line)) = BufReader::new(stdout.take(512)).lines().next() {
                let _ = tx.send(serde_json::from_str::<Ready>(&line));
            }
        });
        let ready = rx
            .recv_timeout(Duration::from_secs(10))
            .map_err(|_| unavailable())?
            .map_err(|_| unavailable())?;
        if ready.port == 0
            || ready.token.len() != 64
            || !ready.token.bytes().all(|b| b.is_ascii_hexdigit())
        {
            return Err(unavailable());
        }
        gateway.url = format!("http://127.0.0.1:{}", ready.port);
        let root = gateway.home.path();
        let config = root.join("pi");
        super::ensure_private_dir(&config)?;
        let file = std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(config.join("models.yml"))?;
        serde_json::to_writer(
            file,
            &json!({"providers":{(provider):{
                "baseUrl":gateway.url, "apiKey":ready.token, "transport":"pi-native"
            }}}),
        )
        .map_err(|_| unavailable())?;
        worker.retain(|(key, _)| key != "PI_CODING_AGENT_DIR");
        for (key, path) in [
            ("PI_CODING_AGENT_DIR", config),
            ("HOME", root.to_owned()),
            ("XDG_CONFIG_HOME", root.join(".config")),
            ("XDG_DATA_HOME", root.join(".local/share")),
            ("XDG_STATE_HOME", root.join(".local/state")),
        ] {
            worker.push((key.into(), path.to_string_lossy().into_owned()));
        }
        for name in ["NO_PROXY", "no_proxy"] {
            worker.push((name.into(), "127.0.0.1,localhost".into()));
        }
        // stdio returns the complete response, not incremental deltas. The
        // helper's ten-minute inference deadline must fire before the client.
        worker.push(("PI_STREAM_FIRST_EVENT_TIMEOUT_MS".into(), "610000".into()));
        Ok(gateway)
    }

    #[cfg(test)]
    pub(super) fn test_process(child: Child, home: tempfile::TempDir, url: String) -> Self {
        Self { child, home, url }
    }

    pub(super) fn verify(&self, model: &Value) -> Result<()> {
        if model["transport"] != "pi-native" || model["baseUrl"] != self.url {
            return Err(Error::rejected(
                "OMP reviewer did not select its private gateway",
            ));
        }
        Ok(())
    }
}

fn unavailable() -> Error {
    Error::rejected("OMP review gateway or configured model unavailable")
}

impl Drop for ReviewGateway {
    fn drop(&mut self) {
        // The unreaped group leader pins the pgid even on a failed handshake.
        // A worker disconnect must revoke in-flight calls as well as the port.
        if let Ok(pgid) = libc::pid_t::try_from(self.child.id()) {
            let _ = crate::fd_fs::signal_process_group(pgid, libc::SIGKILL);
        }
        let _ = self.child.wait();
    }
}
