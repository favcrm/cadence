use std::path::{Path, PathBuf};
use std::sync::atomic::Ordering;

use serde_json::{json, Value};
use uuid::Uuid;

use super::super::{
    daemon_bin_path_env, daemon_context_env, ensure_private_dir, is_reviewer_role, registry,
    reviewer_auth_env, role_env, Identity, TurnMessage,
};
use super::pi_confine::{master_confined, seed_worker_gitconfig};
use super::pi_launch::{
    copy_pi_auth, pi_cache_dir, pi_config_dir, pi_worker_config_dir, pi_worker_dir,
    record_current_session, settings_policy,
};
use super::pi_review::resolve_omp_review_role;
use super::{agenticos, devin_catalog, pi_launch, resolved_pi_model};
use crate::error::{Error, Result};
use crate::store::Agent;

pub(super) struct OpenIdentityCtx<'a> {
    pub(super) agent: &'a Agent,
    pub(super) master: bool,
    pub(super) want: &'a str,
    pub(super) pid: u32,
    pub(super) generation: String,
}

impl super::PiAdapter {
    pub(super) fn validate_pi_model(
        &self,
        agent: &Agent,
        params: &Value,
        master: bool,
    ) -> Result<String> {
        // CAD-559: pi launches only on an explicit model the operator
        // allowlisted — `master start`/`register` decide it, and a
        // hand-edited or stale row is refused here rather than falling
        // back to whatever Pi would pick.
        let want = params
            .get("model")
            .and_then(Value::as_str)
            .unwrap_or_default();
        if want.trim().is_empty() {
            return Err(Error::rejected(format!(
                "pi agent '{}' has no model configured — pass --model \
                 <provider/id> or configure the {} default in Settings > Agents; a \
                 silent provider fallback is never used (CAD-559)",
                agent.alias,
                if master { "master" } else { "worker" }
            )));
        }
        // This also runs on daemon restart and explicit resume, before the
        // private worker opens. Never silently repin an existing review.
        if let Some(binding) = params.get("omp_review_role") {
            let role = binding
                .as_str()
                .filter(|_| agent.provider == "omp" && !master && agent.role == "reviewer")
                .ok_or_else(|| Error::rejected("invalid OMP review binding"))?;
            let (model, effort) = resolve_omp_review_role(&self.env, role)?;
            if want != model || params.get("effort").and_then(Value::as_str) != effort.as_deref() {
                return Err(Error::rejected(
                    "OMP review role changed; a fresh review is required",
                ));
            }
        }
        let pi_policy = settings_policy(&self.env)?;
        crate::pi_policy::require_allowed(
            pi_policy.as_ref(),
            if master { "master" } else { "worker" },
            want,
        )?;
        Ok(want.to_string())
    }

    pub(super) fn build_launch_env(
        &self,
        agent: &Agent,
        master: bool,
        want: &str,
        has_confinement: bool,
    ) -> Result<(Vec<(String, String)>, role_env::RoleEnv)> {
        if self.agent_uid.is_some()
            && !master
            && is_reviewer_role(&agent.role)
            && agent
                .params
                .as_ref()
                .and_then(|p| p.get("cadence_auth_dir"))
                .is_some()
        {
            return Err(Error::invalid(
                "reviewer_auth_missing",
                "isolated CADENCE_AUTH_DIR cannot be dropped in helper-uid launch mode",
            ));
        }
        // A master carries no role pin (an empty role is never a review); the
        // worker branch below replaces this with the role's environment.
        let mut role_env = super::super::reviewer_gh_env(&self.env, "", &self.state_dir)?;
        let mut env = if self.agent_uid.is_none() {
            let mut env = vec![
                ("CADENCE_ALIAS".to_string(), agent.alias.clone()),
                (
                    "CADENCE_STATE_DIR".to_string(),
                    self.state_dir.to_string_lossy().to_string(),
                ),
            ];
            env.extend(daemon_context_env(&self.env));
            env.extend(daemon_bin_path_env(&self.env));
            if master {
                let pm = self
                    .env
                    .var("CADENCE_PM_DIR")
                    .filter(|v| !v.is_empty())
                    .is_none()
                    .then(crate::issue::default_dir)
                    .and_then(Result::ok);
                env.extend(crate::master::env_overrides(
                    "pi",
                    &self.state_dir,
                    pm.as_deref(),
                    master_confined(&self.env, agent),
                ));
                if *self.profile.lock().unwrap() == crate::master::Profile::App {
                    env.push((
                        crate::master::CONVERSATION_ENV.to_string(),
                        "app".to_string(),
                    ));
                }
            }
            // CAD-570: every pi agent gets its own XDG_CACHE_HOME inside
            // its private dir, created 0700 — pi-devin's model catalog
            // lives at `$XDG_CACHE_HOME/pi-devin/models.json`, and under
            // Landlock the operator's `~/.cache` is denied outright (the
            // smoke host's confined master EACCES'd it every open). The
            // dir is inside the already-granted provider/worker dir, so
            // confinement needs nothing new; unconfined, the explicit
            // value keeps a worker off the shared `~/.cache` its env
            // allowlist would otherwise inherit — two agents never share
            // one catalog file. Push order is deliberate: the worker's
            // env keep-list re-inherits the operator's XDG_CACHE_HOME and
            // `env_overrides` sets none, so this pair always wins.
            let cache_dir = pi_cache_dir(&self.state_dir, &agent.alias)?;
            ensure_private_dir(&cache_dir)?;
            env.push((
                "XDG_CACHE_HOME".to_string(),
                cache_dir.to_string_lossy().to_string(),
            ));
            let tool_out_dir = cache_dir.join("tool-out");
            ensure_private_dir(&tool_out_dir)?;
            env.push((
                "CADENCE_PI_OUTPUT_DIR".to_string(),
                tool_out_dir.to_string_lossy().to_string(),
            ));
            if !master && want.starts_with("devin/") {
                self.seed_devin_worker_catalog(&cache_dir, want)?;
            }
            if !master {
                role_env = self.configure_worker_env(agent, want, has_confinement, &mut env)?;
            }
            env
        } else {
            Vec::new()
        }; // Helper privately derives protected HOME/env/cwd.
           // No update checks or telemetry on any managed startup path.
        env.push(("PI_OFFLINE".to_string(), "1".to_string()));
        Ok((env, role_env))
    }

    fn seed_devin_worker_catalog(&self, cache_dir: &Path, want: &str) -> Result<()> {
        let source_root = self
            .env
            .var("XDG_CACHE_HOME")
            .filter(|v| !v.is_empty())
            .map(PathBuf::from)
            .or_else(|| {
                self.env
                    .var("HOME")
                    .filter(|v| !v.is_empty())
                    .map(|v| PathBuf::from(v).join(".cache"))
            })
            .ok_or_else(|| Error::rejected("Offline Devin catalog source is unavailable"))?;
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_err(|_| Error::rejected("Offline Devin catalog clock is unavailable"))?
            .as_millis();
        let now = u64::try_from(now)
            .map_err(|_| Error::rejected("Offline Devin catalog clock is unavailable"))?;
        devin_catalog::seed(
            cache_dir,
            &source_root.join("pi-devin/models.json"),
            want,
            now,
        )
    }

    fn configure_worker_env(
        &self,
        agent: &Agent,
        want: &str,
        has_confinement: bool,
        env: &mut Vec<(String, String)>,
    ) -> Result<role_env::RoleEnv> {
        // CAD-544 worker: a private `PI_CODING_AGENT_DIR` under the
        // state dir — auth arrives as the scoped file copy, never
        // via env or argv; `~/.pi` is never inherited. An
        // unattended worker must not stall on a git credential
        // prompt, so GIT_TERMINAL_PROMPT=0.
        let config = pi_worker_config_dir(&self.state_dir, &agent.alias)?;
        let operator = crate::master::operator_provider_config(
            "pi",
            self.env.var("PI_CODING_AGENT_DIR"),
            self.env.var("HOME"),
        );
        if agent.provider == "omp" {
            // OMP uses its native agent.db, not Pi's auth.json. Keep its
            // login private; never copy the operator's entire database.
            ensure_private_dir(&config)?;
        } else if want.starts_with("agenticos/") {
            agenticos::seed(&config, &pi_config_dir(&self.state_dir), want)?;
        } else if let Some(operator) = operator.as_deref() {
            copy_pi_auth(&config, operator)?;
        } else {
            ensure_private_dir(&config)?;
        }
        env.push((
            "PI_CODING_AGENT_DIR".to_string(),
            config.to_string_lossy().to_string(),
        ));
        env.push(("GIT_TERMINAL_PROMPT".to_string(), "0".to_string()));
        // CAD-844: a reviewer keeps HOME, so without this `gh` would
        // read the operator's saved login and could post with their
        // account. Pin a private, empty gh config instead; a read-only
        // token, when the operator provisions one, is a separate input.
        let role_env =
            pi_launch::reviewer_gh_env(&self.env, &agent.role, &self.state_dir, &agent.alias)?;
        if is_reviewer_role(&agent.role) {
            let worker_dir = pi_worker_dir(&self.state_dir, &agent.alias)?;
            env.extend(reviewer_auth_env(agent, &worker_dir)?);
        }
        if has_confinement {
            // CAD-556: under Landlock the daemon's TMPDIR may be a
            // shared root — the worker gets its own so `mktemp`
            // and friends stay inside the policy. And git reads
            // `~/.gitconfig` fatally on EACCES: point the global
            // config at the worker's file (seeded with the
            // operator's identity — repo-local `user.*` still
            // outranks it, empty is fine).
            let dir = pi_worker_dir(&self.state_dir, &agent.alias)?;
            let tmp = dir.join("tmp");
            ensure_private_dir(&tmp)?;
            seed_worker_gitconfig(&dir, &self.env)?;
            env.push(("TMPDIR".to_string(), tmp.to_string_lossy().to_string()));
            env.push((
                "GIT_CONFIG_GLOBAL".to_string(),
                dir.join("gitconfig").to_string_lossy().to_string(),
            ));
        }
        Ok(role_env)
    }

    pub(super) fn apply_initial_effort(&self, params: &Value) -> Result<()> {
        // Effort: validate against the model's real levels, then verify
        // what stuck — Pi answers success even on a silent fallback.
        let Some(effort) = params.get("effort").and_then(Value::as_str) else {
            return Ok(());
        };
        let applied = self
            .request("set_thinking_level", json!({"level": effort}))
            .and_then(|r| {
                if r.get("success").and_then(Value::as_bool) == Some(true) {
                    Ok(())
                } else {
                    Err(self.command_error("set_thinking_level", &r))
                }
            })
            .and_then(|()| self.request("get_state", json!({})))
            .map(|r| {
                r.pointer("/data/thinkingLevel")
                    .and_then(Value::as_str)
                    .map(str::to_string)
            });
        match applied {
            Ok(Some(level)) if level == effort => Ok(()),
            Ok(got) => Err(Error::provider(format!(
                "pi refused effort '{effort}' (thinking level stayed at \
                 {}) — supported levels: {}",
                got.as_deref().unwrap_or("unknown"),
                registry::PI_EFFORTS.join(", ")
            ))),
            Err(e) => Err(e),
        }
    }

    pub(super) fn inspect_runtime_commands(&self, guard_path: Option<&Path>) {
        // An old/mocked runtime may not support the extension commands.
        // Ordinary queued turns remain compatible; native input is disabled.
        let commands_data = self.checked("get_commands", json!({})).ok();
        let guard_ready = guard_path.is_some()
            && commands_data.as_ref().is_some_and(|data| {
                data.get("commands")
                    .and_then(Value::as_array)
                    .is_some_and(|commands| {
                        [
                            "cadence-bind-turn",
                            "cadence-steer-turn",
                            "cadence-abandon-turn",
                        ]
                        .iter()
                        .all(|name| {
                            commands.iter().any(|command| {
                                command.get("name").and_then(Value::as_str) == Some(*name)
                                    && command.get("source").and_then(Value::as_str)
                                        == Some("extension")
                                    && command.pointer("/sourceInfo/path").and_then(Value::as_str)
                                        == guard_path.and_then(|path| path.to_str())
                            })
                        })
                    })
            });
        self.shared.guard_ready.store(guard_ready, Ordering::SeqCst);
        // CAD-2092: loaded skill evidence comes strictly from what the
        // runtime reports in `get_commands`, never from installed files.
        if let Some(commands) = commands_data
            .as_ref()
            .and_then(|data| data.get("commands"))
            .and_then(Value::as_array)
        {
            let mut loaded: Vec<String> = Vec::new();
            for command in commands {
                if command.get("source").and_then(Value::as_str) != Some("skill") {
                    continue;
                }
                if let Some(raw) = command.get("name").and_then(Value::as_str) {
                    let name = raw.strip_prefix("skill:").unwrap_or(raw).to_string();
                    if !name.is_empty() && !loaded.contains(&name) {
                        loaded.push(name);
                    }
                }
            }
            self.shared
                .emit("cadence/skills_loaded", &json!({ "skills": loaded }));
        }
    }

    pub(super) fn verify_opened_identity(&self, ctx: OpenIdentityCtx<'_>) -> Result<Identity> {
        let state = self.request("get_state", json!({}))?;
        if state.get("success").and_then(Value::as_bool) != Some(true) {
            return Err(self.command_error("get_state", &state));
        }
        let data = state.get("data").cloned().unwrap_or(Value::Null);
        let session_id = match data
            .get("sessionId")
            .and_then(Value::as_str)
            .filter(|s| !s.is_empty())
        {
            Some(id) => id.to_string(),
            None if ctx.agent.provider == "omp" => {
                return Err(Error::provider(
                    "OMP did not report its native session identity",
                ));
            }
            None => Uuid::new_v4().to_string(),
        };
        if ctx.agent.provider == "omp"
            && !ctx.master
            && [
                ctx.agent.thread_id.as_deref(),
                ctx.agent.session_id.as_deref(),
            ]
            .into_iter()
            .flatten()
            .any(|owned| owned != session_id)
        {
            return Err(Error::rejected(
                "OMP reopened with a different native identity; refusing session replacement",
            ));
        }
        *self.pending_session_file.lock().unwrap() = None;
        // CAD-1752: the session file Pi actually opened (a lane
        // relaunch forks into a new one) is this worker's current one.
        if !ctx.master {
            if let Some(file) = data.get("sessionFile").and_then(Value::as_str) {
                record_current_session(&self.state_dir, &ctx.agent.alias, file);
                if ctx.agent.provider == "omp" && !Path::new(file).is_file() {
                    *self.pending_session_file.lock().unwrap() =
                        Some((ctx.agent.alias.clone(), file.to_string()));
                }
            }
        }
        let Some((reported_full, reported_id)) = resolved_pi_model(&data) else {
            return Err(Error::provider("pi did not report a nonempty provider and model id at open — transport closed (CAD-603)"));
        };
        // A bare worker id may resolve to Cursor. No conversation has
        // crossed RPC yet: close before a turn can launch its argv child.
        crate::pi_policy::require_safe_transport(&reported_full)?;
        // CAD-559: Pi answers get_state with whatever model it fell
        // back to — `--model` is a hint, not a contract. Refuse the
        // launch unless the running model is the allowlisted one.
        let matches = if ctx.want.contains('/') {
            reported_full == ctx.want
        } else {
            reported_id == ctx.want
        };
        if !matches {
            let config_note = if ctx.master {
                let config = pi_config_dir(&self.state_dir);
                format!(
                    "; Pi master reads PI_CODING_AGENT_DIR={} (models.json is {})",
                    config.display(),
                    if config.join("models.json").is_file() {
                        "present"
                    } else {
                        "absent"
                    }
                )
            } else {
                String::new()
            };
            return Err(Error::provider(format!(
                "pi reports model {} but '{}' was requested — the \
                 provider silently fell back instead of honoring \
                 --model (CAD-559){config_note}",
                reported_full, ctx.want
            )));
        }
        if let Some(gateway) = self.shared.review_gateway.lock().unwrap().as_ref() {
            gateway.verify(&data["model"])?;
        }
        let model = Some(reported_full);
        let effort = data
            .get("thinkingLevel")
            .and_then(Value::as_str)
            .map(str::to_string);
        // The earlier set_thinking_level acknowledgement is not the identity
        // that will be published as ready. Check that last observation too.
        if let Some(expected) = ctx
            .agent
            .params
            .as_ref()
            .filter(|params| params.get("omp_review_role").is_some())
            .and_then(|params| params.get("effort"))
            .and_then(Value::as_str)
        {
            if effort.as_deref() != Some(expected) {
                return Err(Error::rejected(
                    "OMP review effort was not confirmed at open",
                ));
            }
        }
        Ok(Identity {
            thread_id: session_id.clone(),
            session_id,
            model,
            effort,
            pid: ctx.pid,
            endpoint: None,
            generation: Some(ctx.generation),
            attach: None,
        })
    }

    /// Bind the durable model task before a protected turn's prompt.
    pub(super) fn bind_native_task(
        &self,
        message: &TurnMessage<'_>,
        turn_token: &str,
    ) -> Result<Option<Box<dyn crate::daemon::protected_runtime::NativeTaskGuard>>> {
        let Some(caller) = self.protected_caller.lock().unwrap().clone() else {
            return Ok(None);
        };
        let claim = message.claim.ok_or_else(|| {
            Error::invalid(
                "principal_required",
                "a durable actor message claim is required",
            )
        })?;
        let provider = crate::daemon::protected_runtime::console_provider()?;
        Ok(Some(provider.bind_native_task(
            &caller,
            message.id(),
            claim,
            turn_token,
        )?))
    }
}
