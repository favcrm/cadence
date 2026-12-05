//! Managed Agy adapter over the headless `stream-json` protocol
//! (`managed` endpoint, provider `agy`).
//!
//! `agy --input-format stream-json --output-format stream-json` reads one
//! `{"event":"user","message":{"role":"user","content":…}}` line per turn on
//! stdin and emits NDJSON events discriminated by top-level `"event"`
//! (`"init"`, `"step_update"`, `"result"`) on stdout. Bare `-p` must never
//! be passed because `agy` v1.5.24 consumes the next flag as the prompt.

use std::collections::VecDeque;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex, RwLock};
use std::time::{Duration, Instant};

use serde_json::{json, Value};
use uuid::Uuid;

use super::link::Incoming;
use super::registry;
use super::stdio::{EnvScrub, StdioAdapter};
use super::{AdapterHooks, Identity, ProviderAdapter, ProviderEnv, TurnResult};
use crate::error::{Error, Result};
use crate::store::Agent;

const DEFAULT_TURN_IDLE: Duration = Duration::from_secs(900);
const INTERRUPT_GRACE: Duration = Duration::from_secs(60);

/// Map an Agy `result` payload to a Cadence status.
fn result_status(result: &Value, interrupted_here: bool) -> &'static str {
    let status = result
        .get("status")
        .and_then(Value::as_str)
        .unwrap_or_default();
    let finished_reason = result
        .get("finished_reason")
        .or_else(|| result.get("finish_reason"))
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_ascii_lowercase();
    if status.eq_ignore_ascii_case("INTERRUPTED")
        || status.eq_ignore_ascii_case("CANCELLED")
        || finished_reason.starts_with("abort")
        || finished_reason.starts_with("interrupt")
    {
        "interrupted"
    } else if status.eq_ignore_ascii_case("SUCCESS") {
        "completed"
    } else if interrupted_here {
        "interrupted"
    } else {
        "failed"
    }
}

/// Scrub inherited provider/daemon variables while preserving intentional operator
/// Antigravity/Gemini auth & config variables.
pub(crate) fn agy_env_scrub() -> EnvScrub {
    EnvScrub::prefixes(
        &[
            "ANTIGRAVITY_",
            "AGY_",
            "CLAUDE_",
            "CLAUDECODE",
            "CODEX_",
            "CADENCE_",
        ],
        &["ANTIGRAVITY_CONFIG_DIR", "GEMINI_API_KEY", "GOOGLE_API_KEY"],
    )
    .and_names(super::CLOUD_SECRET_ENV)
}

fn agy_command(env: &ProviderEnv) -> Vec<String> {
    if let Some(cmd) = env.var("CADENCE_AGY_COMMAND") {
        let parts: Vec<String> = cmd.split_whitespace().map(str::to_string).collect();
        if !parts.is_empty() {
            return parts;
        }
    }
    vec!["agy".to_string()]
}

fn stored_session_id(agent: &Agent) -> Option<String> {
    agent
        .thread_id
        .as_deref()
        .filter(|s| !s.trim().is_empty())
        .or_else(|| agent.session_id.as_deref().filter(|s| !s.trim().is_empty()))
        .or_else(|| {
            agent
                .params
                .as_ref()
                .and_then(|p| p.get("session"))
                .and_then(Value::as_str)
                .filter(|s| !s.trim().is_empty())
        })
        .map(|s| s.trim().to_string())
}

fn build_command(
    env: &ProviderEnv,
    agent: &Agent,
    resume_session: Option<&str>,
) -> Result<Vec<String>> {
    let params = agent.params.clone().unwrap_or(Value::Null);
    let mut cmd = agy_command(env);
    cmd.extend([
        "--input-format".to_string(),
        "stream-json".to_string(),
        "--output-format".to_string(),
        "stream-json".to_string(),
    ]);
    if let Some(session_id) = resume_session.map(str::trim).filter(|s| !s.is_empty()) {
        cmd.extend(["--resume".to_string(), session_id.to_string()]);
    }
    let is_reviewer = super::is_reviewer_role(&agent.role);
    // `--mode plan` prepends `/plan` in `agy`, which stalls `cadence issue claim`
    // and `submit` behind a planning turn past `LOCAL_REVIEW_CLAIM_TIMEOUT_MS`,
    // and `--mode auto` fails on Linux hosts with `kernel.apparmor_restrict_unprivileged_userns = 1`
    // (printing a warning and falling back to plan mode for both workers and reviewers).
    // Default both reviewers and unconfigured workers to `--mode accept-edits`,
    // with `--sandbox` forced for reviewers so daemon-enforced isolation
    // (`reviewer_gh_env`, `empty-auth`, assignment-scoped `reviewer_read_only` 403 gate,
    // `--sandbox`) preserves confinement while honoring explicit worker `permission_mode`.
    let mode = if is_reviewer {
        "accept-edits"
    } else {
        match params.get("permission_mode") {
            None | Some(Value::Null) => "accept-edits",
            Some(Value::String(m)) => {
                registry::agy_permission_mode(m)?;
                m.as_str()
            }
            Some(_) => {
                return Err(Error::rejected(format!(
                    "agy permission_mode must be a string, one of: {}",
                    registry::AGY_PERMISSION_MODES.join(", ")
                )))
            }
        }
    };
    cmd.extend(["--mode".to_string(), mode.to_string()]);
    if let Some(model) = params
        .get("model")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|m| !m.is_empty())
    {
        cmd.extend(["--model".to_string(), model.to_string()]);
    }
    if let Some(effort_val) = params.get("effort").filter(|v| !v.is_null()) {
        let Some(effort) = effort_val.as_str() else {
            return Err(Error::rejected(format!(
                "agy effort must be a string, one of: {}",
                registry::AGY_EFFORTS.join(", ")
            )));
        };
        registry::agy_effort(effort)?;
        cmd.extend(["--effort".to_string(), effort.to_string()]);
    }
    if let Some(settings) = params
        .get("settings")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        cmd.extend(["--settings".to_string(), settings.to_string()]);
    }
    if is_reviewer || params.get("sandbox").and_then(Value::as_bool) == Some(true) {
        cmd.push("--sandbox".to_string());
    }
    Ok(cmd)
}

pub struct AgyAdapter {
    transport: RwLock<Arc<StdioAdapter>>,
    shared: Arc<Shared>,
    log_path: PathBuf,
    state_dir: PathBuf,
    env: ProviderEnv,
}

struct Shared {
    hooks: AdapterHooks,
    results: Mutex<VecDeque<Value>>,
    result_cv: Condvar,
    expected_session: Mutex<Option<String>>,
    observed_session: Mutex<Option<String>>,
    session_mismatch: Mutex<Option<String>>,
    generation: Mutex<String>,
    interrupt_at: Mutex<Option<Instant>>,
    active_turn: Mutex<Option<String>>,
    last_activity: Mutex<Instant>,
    idle_window: Mutex<Duration>,
    max_turn: Mutex<Option<Duration>>,
    pending_text: Mutex<Option<String>>,
    dead: AtomicBool,
}

impl AgyAdapter {
    pub fn new(hooks: AdapterHooks, log_path: &Path, env: &ProviderEnv) -> Self {
        let shared = Arc::new(Shared {
            hooks,
            results: Mutex::new(VecDeque::new()),
            result_cv: Condvar::new(),
            expected_session: Mutex::new(None),
            observed_session: Mutex::new(None),
            session_mismatch: Mutex::new(None),
            generation: Mutex::new(String::new()),
            interrupt_at: Mutex::new(None),
            active_turn: Mutex::new(None),
            last_activity: Mutex::new(Instant::now()),
            idle_window: Mutex::new(DEFAULT_TURN_IDLE),
            max_turn: Mutex::new(None),
            pending_text: Mutex::new(None),
            dead: AtomicBool::new(false),
        });
        let routed = Arc::clone(&shared);
        let disconnected = Arc::clone(&shared);
        Self {
            transport: RwLock::new(StdioAdapter::new_lines(
                &agy_command(env),
                agy_env_scrub(),
                Box::new(move |incoming| routed.dispatch(incoming)),
                Box::new(move || disconnected.on_disconnect()),
            )),
            shared,
            log_path: log_path.to_path_buf(),
            env: env.clone(),
            state_dir: log_path
                .parent()
                .and_then(|p| p.parent())
                .map(|p| p.to_path_buf())
                .unwrap_or_else(|| PathBuf::from(".")),
        }
    }

    fn transport_for(&self, command: &[String]) -> Arc<StdioAdapter> {
        let routed = Arc::clone(&self.shared);
        let disconnected = Arc::clone(&self.shared);
        StdioAdapter::new_lines(
            command,
            agy_env_scrub(),
            Box::new(move |incoming| routed.dispatch(incoming)),
            Box::new(move || disconnected.on_disconnect()),
        )
    }

    #[cfg(test)]
    fn observed_conversation_id(&self) -> Option<String> {
        self.shared.observed_session.lock().unwrap().clone()
    }
}

impl Shared {
    fn dispatch(&self, incoming: Incoming) {
        let Incoming::Notification { params, .. } = incoming else {
            return;
        };
        *self.last_activity.lock().unwrap() = Instant::now();
        let Some(event) = params.get("event").and_then(Value::as_str) else {
            return;
        };
        match event {
            "init" => self.on_init(&params),
            "step_update" => self.on_step_update(&params),
            "result" => {
                let res = params.get("result").unwrap_or(&params);
                let conv_id = params
                    .get("conversation_id")
                    .or_else(|| res.get("conversation_id"))
                    .and_then(Value::as_str);
                self.record_conversation_id(conv_id, None);
                self.flush_text(res.get("response").and_then(Value::as_str));
                self.results.lock().unwrap().push_back(params.clone());
                self.result_cv.notify_all();
                self.emit_result_meta(&params, res);
            }
            _ => {}
        }
    }

    fn record_conversation_id(&self, observed: Option<&str>, model: Option<&str>) {
        let observed = observed.map(str::trim).filter(|s| !s.is_empty());
        let mut mismatch = false;
        if let Some(got) = observed {
            let mut expected = self.expected_session.lock().unwrap();
            if let Some(want) = expected.as_deref() {
                if got != want {
                    *self.session_mismatch.lock().unwrap() = Some(format!(
                        "Agy session mismatch: reported conversation_id {got}, expected {want} — \
                         another session owns conversation {want}; remove and rejoin to mint a fresh session"
                    ));
                    mismatch = true;
                } else {
                    *self.observed_session.lock().unwrap() = Some(got.to_string());
                }
            } else {
                *expected = Some(got.to_string());
                *self.observed_session.lock().unwrap() = Some(got.to_string());
            }
        }
        if mismatch {
            self.result_cv.notify_all();
            return;
        }
        if observed.is_some() || model.is_some() {
            let mut detail = serde_json::Map::new();
            if let Some(id) = observed {
                detail.insert("conversation_id".to_string(), json!(id));
            }
            if let Some(m) = model.filter(|m| !m.trim().is_empty()) {
                detail.insert("model".to_string(), json!(m));
            }
            self.emit("cadence/agy_init", &Value::Object(detail));
        }
    }

    fn on_init(&self, event: &Value) {
        let observed = event.get("conversation_id").and_then(Value::as_str);
        let model = event.get("model").and_then(Value::as_str);
        self.record_conversation_id(observed, model);
    }

    fn on_step_update(&self, event: &Value) {
        let step_type = event.get("step_type").and_then(Value::as_str);
        if matches!(step_type, Some("assistant_text" | "text")) {
            if let Some(text) = event.get("text").and_then(Value::as_str) {
                if !text.trim().is_empty() {
                    self.flush_text(None);
                    *self.pending_text.lock().unwrap() = Some(text.to_string());
                }
            }
        }
    }

    fn flush_text(&self, final_text: Option<&str>) {
        let Some(text) = self.pending_text.lock().unwrap().take() else {
            return;
        };
        if final_text.is_some_and(|f| f.trim() == text.trim()) {
            return;
        }
        self.emit("cadence/assistant_text", &json!({ "text": text }));
    }

    fn emit_result_meta(&self, params: &Value, result: &Value) {
        let meta = json!({
            "conversation_id": params.get("conversation_id").or_else(|| result.get("conversation_id")),
            "status": result.get("status"),
            "finished_reason": result.get("finished_reason").or_else(|| result.get("finish_reason")),
        });
        self.emit("cadence/agy_result", &meta);
    }

    fn emit(&self, method: &str, params: &Value) {
        (self.hooks.on_event)(method, params.clone());
    }

    fn on_disconnect(&self) {
        self.dead.store(true, Ordering::SeqCst);
        let _guard = self.results.lock().unwrap();
        self.result_cv.notify_all();
    }
}

impl ProviderAdapter for AgyAdapter {
    fn note_activity(&self) {
        *self.shared.last_activity.lock().unwrap() = Instant::now();
    }

    fn activity_at(&self) -> Option<Instant> {
        Some(*self.shared.last_activity.lock().unwrap())
    }

    fn open(&self, agent: &Agent) -> Result<Identity> {
        let stored_session = stored_session_id(agent);
        let command = build_command(&self.env, agent, stored_session.as_deref())?;
        *self.shared.expected_session.lock().unwrap() = stored_session.clone();
        *self.shared.observed_session.lock().unwrap() = stored_session.clone();
        *self.shared.session_mismatch.lock().unwrap() = None;
        let generation = Uuid::new_v4().simple().to_string()[..12].to_string();
        *self.shared.generation.lock().unwrap() = generation.clone();
        self.shared.dead.store(false, Ordering::SeqCst);

        let mut env = vec![
            ("CADENCE_ALIAS".to_string(), agent.alias.clone()),
            (
                "CADENCE_STATE_DIR".to_string(),
                self.state_dir.to_string_lossy().to_string(),
            ),
            ("GIT_TERMINAL_PROMPT".to_string(), "0".to_string()),
        ];
        env.extend(super::daemon_context_env(&self.env));
        env.extend(super::daemon_bin_path_env(&self.env));

        let agent_dir = self.state_dir.join("agents").join(&agent.alias);
        let role_env = super::reviewer_gh_env(&self.env, &agent.role, &agent_dir)?;
        if super::is_reviewer_role(&agent.role) {
            match agent
                .params
                .as_ref()
                .and_then(|p| p.get("cadence_auth_dir"))
            {
                Some(val) => {
                    let raw = val
                        .as_str()
                        .filter(|v| !v.is_empty() && Path::new(v).is_absolute())
                        .ok_or_else(|| {
                            Error::invalid(
                                "reviewer_auth_missing",
                                "reviewer cadence_auth_dir must be a non-empty absolute path",
                            )
                        })?;
                    env.push(("CADENCE_AUTH_DIR".to_string(), raw.to_string()));
                }
                None => {
                    let empty_auth = agent_dir.join("empty-auth");
                    super::ensure_private_dir(&empty_auth)?;
                    env.push((
                        "CADENCE_AUTH_DIR".to_string(),
                        empty_auth.to_string_lossy().to_string(),
                    ));
                }
            }
        }

        let params = agent.params.clone().unwrap_or(Value::Null);
        let idle_secs = params
            .get("turn_idle_secs")
            .and_then(Value::as_u64)
            .unwrap_or(DEFAULT_TURN_IDLE.as_secs());
        *self.shared.idle_window.lock().unwrap() = Duration::from_secs(idle_secs.max(1));
        *self.shared.max_turn.lock().unwrap() = params
            .get("turn_max_secs")
            .and_then(Value::as_u64)
            .map(|s| Duration::from_secs(s.max(1)));
        *self.shared.last_activity.lock().unwrap() = Instant::now();

        let transport = self.transport_for(&command);
        if let Some(parent) = self.log_path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        let pid = transport.launch(&agent.cwd, &self.log_path, &env, &role_env)?;
        *self.transport.write().unwrap() = transport;
        let session_id = stored_session.unwrap_or_default();
        Ok(Identity {
            thread_id: session_id.clone(),
            session_id,
            model: agent.model.clone(),
            effort: None,
            pid,
            endpoint: None,
            generation: Some(generation),
            attach: None,
        })
    }

    fn run_turn(
        &self,
        prompt: &str,
        client_message_id: &str,
        on_started: &dyn Fn(&str),
    ) -> Result<TurnResult> {
        self.run_turn_slotted(
            prompt,
            None,
            super::TurnMessage::unclaimed(client_message_id),
            on_started,
        )
    }

    fn run_turn_slotted(
        &self,
        prompt: &str,
        slot: Option<&str>,
        _message: super::TurnMessage<'_>,
        on_started: &dyn Fn(&str),
    ) -> Result<TurnResult> {
        let generation = self.shared.generation.lock().unwrap().clone();
        let turn_id = registry::AGY_MANAGED_TURN_TOKENS.mint(&generation);
        let prompt = &super::with_turn_token(prompt, slot, &turn_id);
        *self.shared.interrupt_at.lock().unwrap() = None;
        {
            let mut queue = self.shared.results.lock().unwrap();
            while let Some(stale) = queue.pop_front() {
                let res = stale.get("result").unwrap_or(&stale);
                self.shared.emit(
                    "cadence/stale_result",
                    &json!({
                        "status": res.get("status"),
                        "finished_reason": res.get("finished_reason").or_else(|| res.get("finish_reason")),
                        "conversation_id": stale.get("conversation_id").or_else(|| res.get("conversation_id")),
                    }),
                );
            }
        }
        self.transport.read().unwrap().send(json!({
            "event": "user",
            "message": {"role": "user", "content": prompt},
        }))?;
        *self.shared.active_turn.lock().unwrap() = Some(turn_id.clone());
        on_started(&turn_id);

        let start = Instant::now();
        *self.shared.last_activity.lock().unwrap() = start;
        let idle_window = *self.shared.idle_window.lock().unwrap();
        let max_turn = *self.shared.max_turn.lock().unwrap();
        let waited = (|| -> Result<Value> {
            let mut queue = self.shared.results.lock().unwrap();
            loop {
                if let Some(mismatch) = self.shared.session_mismatch.lock().unwrap().clone() {
                    return Err(Error::provider(mismatch));
                }
                if let Some(result) = queue.pop_front() {
                    return Ok(result);
                }
                if self.shared.dead.load(Ordering::SeqCst) {
                    return Err(Error::unknown(
                        "Agy process exited before a result; outcome is unknown",
                    ));
                }
                let now = Instant::now();
                let last = *self.shared.last_activity.lock().unwrap();
                let idle_left = (last + idle_window).saturating_duration_since(now);
                if idle_left.is_zero() {
                    return Err(Error::unknown(format!(
                        "No provider event for {}s; outcome is unknown",
                        idle_window.as_secs()
                    )));
                }
                let max_left = max_turn.map(|cap| (start + cap).saturating_duration_since(now));
                if matches!(max_left, Some(d) if d.is_zero()) {
                    return Err(Error::unknown(format!(
                        "Turn exceeded turn_max_secs ({}s); provider outcome needs review",
                        max_turn.unwrap_or_default().as_secs()
                    )));
                }
                let interrupt_deadline = self
                    .shared
                    .interrupt_at
                    .lock()
                    .unwrap()
                    .map(|at| at + INTERRUPT_GRACE);
                if let Some(at) = interrupt_deadline {
                    if now >= at {
                        return Err(Error::unknown(
                            "No result after interrupt; provider outcome is unknown",
                        ));
                    }
                }
                let mut remaining = idle_left;
                if let Some(d) = max_left {
                    remaining = remaining.min(d);
                }
                if let Some(at) = interrupt_deadline {
                    remaining = remaining.min(at.saturating_duration_since(now));
                }
                let (guard, _) = self
                    .shared
                    .result_cv
                    .wait_timeout(queue, remaining.min(Duration::from_millis(250)))
                    .unwrap();
                queue = guard;
            }
        })();
        *self.shared.active_turn.lock().unwrap() = None;
        let payload = waited.inspect_err(|_| self.shared.flush_text(None))?;
        let interrupted_here = self.shared.interrupt_at.lock().unwrap().take().is_some();
        let res = payload.get("result").unwrap_or(&payload);
        let status = result_status(res, interrupted_here);
        let text = res
            .get("response")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_string();
        let stop_reason = res
            .get("finished_reason")
            .or_else(|| res.get("finish_reason"))
            .and_then(Value::as_str)
            .map(str::to_string);
        let err_text = res
            .get("error")
            .and_then(|e| {
                e.as_str()
                    .map(str::to_string)
                    .or_else(|| (!e.is_null()).then(|| e.to_string()))
            })
            .filter(|s| !s.is_empty());
        let raw_status = res
            .get("status")
            .and_then(Value::as_str)
            .unwrap_or("unknown");
        let error = (status != "completed").then(|| {
            err_text
                .or_else(|| (!text.is_empty()).then(|| text.clone()))
                .unwrap_or_else(|| format!("Agy result status '{raw_status}'"))
        });
        Ok(TurnResult {
            turn_id,
            status: status.to_string(),
            text,
            stop_reason,
            error,
        })
    }

    fn respond(&self, _request_id: &Value, _result: Value) -> Result<()> {
        Err(Error::rejected(
            "managed agy endpoints broker no requests — configure permissions \
             with `--permission-mode <mode>` (auto, accept-edits, plan)",
        ))
    }

    fn interrupt(&self) {
        *self.shared.interrupt_at.lock().unwrap() = Some(Instant::now());
        self.transport.read().unwrap().interrupt();
    }

    fn interrupt_turn(
        &self,
        turn_id: &str,
        _settle: &dyn Fn() -> Result<bool>,
    ) -> Result<super::InterruptOutcome> {
        let active = self.shared.active_turn.lock().unwrap();
        if active.as_deref() != Some(turn_id) {
            return Ok(super::InterruptOutcome::NotRunning);
        }
        self.interrupt();
        Ok(super::InterruptOutcome::Delivered)
    }

    fn session_commands(&self) -> &'static [&'static str] {
        &["stop"]
    }

    fn disconnected(&self) -> bool {
        self.transport.read().unwrap().disconnected()
    }

    fn close(&self) {
        let transport = self.transport.read().unwrap().clone();
        transport.close_stdin();
        transport.wait_exit(Duration::from_secs(3));
        transport.close();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt;

    fn test_agent(alias: &str, role: &str, cwd: &Path, params: Value) -> Agent {
        Agent {
            alias: alias.into(),
            uid: format!("agt-{alias}"),
            provider: "agy".into(),
            endpoint_kind: "managed".into(),
            role: role.into(),
            team_role: None,
            cwd: cwd.to_string_lossy().into_owned(),
            sandbox: "read-only".into(),
            instructions: None,
            thread_id: None,
            session_id: None,
            model: None,
            effort: None,
            pid: None,
            pid_start: None,
            endpoint: None,
            params: Some(params),
            model_selection: None,
            quota: None,
            generation: None,
            state: "starting".into(),
            enabled: true,
            gc_keep: false,
            archived_at: None,
            archived_by: None,
            archive_reason: None,
            lifecycle_rev: 0,
            error: None,
            created: 0.0,
            updated: 0.0,
        }
    }

    struct EnvRestore(&'static str);
    impl Drop for EnvRestore {
        fn drop(&mut self) {
            std::env::remove_var(self.0);
        }
    }

    fn write_mock_agy(dir: &Path, script_body: &str) -> PathBuf {
        let path = dir.join("mock-agy.py");
        let full = format!("#!/usr/bin/env python3\n{script_body}");
        std::fs::write(&path, full).unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
        path
    }

    #[test]
    fn build_command_never_passes_bare_dash_p_and_enforces_reviewer_sandbox_mode() {
        let env = ProviderEnv::default();
        let cwd = Path::new("/tmp");
        let worker = test_agent(
            "w1",
            "worker",
            cwd,
            json!({
                "permission_mode": "accept-edits",
                "model": "gemini-3-pro",
                "effort": "high",
                "settings": "/tmp/settings.json",
                "sandbox": true,
            }),
        );
        let cmd = build_command(&env, &worker, None).unwrap();
        assert!(!cmd.iter().any(|a| a == "-p"), "{cmd:?}");
        assert!(cmd
            .windows(2)
            .any(|w| w == ["--input-format", "stream-json"]));
        assert!(cmd
            .windows(2)
            .any(|w| w == ["--output-format", "stream-json"]));
        assert!(cmd.windows(2).any(|w| w == ["--mode", "accept-edits"]));
        assert!(cmd.windows(2).any(|w| w == ["--model", "gemini-3-pro"]));
        assert!(cmd.windows(2).any(|w| w == ["--effort", "high"]));
        assert!(cmd
            .windows(2)
            .any(|w| w == ["--settings", "/tmp/settings.json"]));
        assert!(cmd.iter().any(|a| a == "--sandbox"));
        assert!(!cmd.iter().any(|a| a == "--resume"));

        // Worker without sandbox opt-in defaults to --mode accept-edits and does NOT pass --sandbox;
        // explicit permission_mode is still respected for non-reviewers.
        let plain_worker = test_agent("w2", "worker", cwd, json!({}));
        let plain_cmd = build_command(&env, &plain_worker, None).unwrap();
        assert!(
            plain_cmd
                .windows(2)
                .any(|w| w == ["--mode", "accept-edits"]),
            "{plain_cmd:?}"
        );
        assert!(!plain_cmd.iter().any(|a| a == "--sandbox"), "{plain_cmd:?}");

        let auto_worker = test_agent("w3", "worker", cwd, json!({"permission_mode": "auto"}));
        let auto_cmd = build_command(&env, &auto_worker, None).unwrap();
        assert!(
            auto_cmd.windows(2).any(|w| w == ["--mode", "auto"]),
            "{auto_cmd:?}"
        );

        // Reviewer role ALWAYS forces --mode accept-edits --sandbox (once), ignoring params.permission_mode and sandbox: false.
        let mut reviewer = test_agent(
            "rev-1",
            "reviewer",
            cwd,
            json!({"permission_mode": "auto", "sandbox": false}),
        );
        reviewer.thread_id = Some("conv-existing-99".to_string());
        let rev_cmd =
            build_command(&env, &reviewer, stored_session_id(&reviewer).as_deref()).unwrap();
        assert!(
            rev_cmd.windows(2).any(|w| w == ["--mode", "accept-edits"]),
            "{rev_cmd:?}"
        );
        assert_eq!(
            rev_cmd.iter().filter(|a| *a == "--sandbox").count(),
            1,
            "{rev_cmd:?}"
        );

        let rev_dup = test_agent("rev-2", "reviewer", cwd, json!({"sandbox": true}));
        let rev_dup_cmd = build_command(&env, &rev_dup, None).unwrap();
        assert_eq!(
            rev_dup_cmd.iter().filter(|a| *a == "--sandbox").count(),
            1,
            "{rev_dup_cmd:?}"
        );
        assert!(
            rev_cmd
                .windows(2)
                .any(|w| w == ["--resume", "conv-existing-99"]),
            "{rev_cmd:?}"
        );
    }

    #[test]
    fn agy_env_scrub_keeps_auth_and_drops_leaks_and_cloud_secrets() {
        let scrub = agy_env_scrub();
        for keep in ["ANTIGRAVITY_CONFIG_DIR", "GEMINI_API_KEY", "GOOGLE_API_KEY"] {
            assert!(!scrub.removes_name(keep), "scrub dropped keep {keep}");
        }
        for drop in [
            "ANTIGRAVITY_SESSION",
            "AGY_TOKEN",
            "CLAUDE_CONFIG_DIR",
            "CLAUDECODE",
            "CODEX_HOME",
            "CADENCE_AGY_COMMAND",
            "DEVIN_API_KEY",
        ] {
            assert!(scrub.removes_name(drop), "scrub missed {drop}");
        }
    }

    #[test]
    fn fresh_open_captures_conversation_id_and_resume_passes_flag() {
        let tmp = tempfile::tempdir().unwrap();
        let state = tmp.path().join("state");
        std::fs::create_dir_all(state.join("agents")).unwrap();
        let capture_path = tmp.path().join("captured.json");
        let script = write_mock_agy(
            tmp.path(),
            r#"
import json, os, sys
argv = sys.argv[1:]
cap_file = os.environ["MOCK_CAPTURE"]
init_conv = os.environ.get("MOCK_CONV_ID", "conv-fresh-123")
with open(cap_file, "w") as f:
    json.dump({"argv": argv, "gh_config": os.environ.get("GH_CONFIG_DIR"), "gh_token": os.environ.get("GH_TOKEN")}, f)
for line in sys.stdin:
    msg = json.loads(line)
    assert msg.get("event") == "user", f"unexpected stdin: {msg}"
    print(json.dumps({"event": "init", "conversation_id": init_conv, "model": "gemini-3"}), flush=True)
    print(json.dumps({"event": "step_update", "step_type": "thinking", "detail": "ignored"}), flush=True)
    print(json.dumps({"event": "result", "conversation_id": init_conv, "result": {"status": "SUCCESS", "response": "done ok"}}), flush=True)
"#,
        );
        let env = ProviderEnv::default();
        env.set("CADENCE_AGY_COMMAND", script.to_str().unwrap());
        std::env::set_var("MOCK_CAPTURE", &capture_path);
        std::env::set_var("MOCK_CONV_ID", "conv-fresh-123");
        let _restore_cap = EnvRestore("MOCK_CAPTURE");
        let _restore_conv = EnvRestore("MOCK_CONV_ID");

        let events = Arc::new(Mutex::new(Vec::<(String, Value)>::new()));
        let events_cb = Arc::clone(&events);
        let adapter = AgyAdapter::new(
            AdapterHooks {
                on_event: Box::new(move |m, p| events_cb.lock().unwrap().push((m.to_string(), p))),
                on_request: Box::new(|_| {}),
            },
            &state.join("logs/agy-w1.log"),
            &env,
        );
        let worker = test_agent("agy-w1", "worker", tmp.path(), json!({}));
        let id = adapter.open(&worker).unwrap();
        assert!(id.thread_id.is_empty());
        let turn = adapter.run_turn("hello agy", "msg-1", &|_| {}).unwrap();
        assert_eq!(turn.status, "completed");
        assert_eq!(turn.text, "done ok");
        assert_eq!(
            adapter.observed_conversation_id().as_deref(),
            Some("conv-fresh-123")
        );
        adapter.close();

        let cap: Value = serde_json::from_slice(&std::fs::read(&capture_path).unwrap()).unwrap();
        let argv = cap["argv"].as_array().unwrap();
        assert!(!argv.iter().any(|v| v == "-p"));
        assert!(!argv.iter().any(|v| v == "--resume"));
        assert!(events
            .lock()
            .unwrap()
            .iter()
            .any(|(m, p)| m == "cadence/agy_init" && p["conversation_id"] == "conv-fresh-123"));

        // Reopen with stored thread_id -> passes --resume conv-fresh-123.
        let mut resumed = test_agent("agy-w1", "worker", tmp.path(), json!({}));
        resumed.thread_id = Some("conv-fresh-123".to_string());
        let id2 = adapter.open(&resumed).unwrap();
        assert_eq!(id2.thread_id, "conv-fresh-123");
        let turn2 = adapter.run_turn("turn 2", "msg-2", &|_| {}).unwrap();
        assert_eq!(turn2.status, "completed");
        adapter.close();
        let cap2: Value = serde_json::from_slice(&std::fs::read(&capture_path).unwrap()).unwrap();
        let argv2: Vec<String> = cap2["argv"]
            .as_array()
            .unwrap()
            .iter()
            .filter_map(|v| v.as_str().map(str::to_string))
            .collect();
        assert!(
            argv2
                .windows(2)
                .any(|w| w == ["--resume", "conv-fresh-123"]),
            "{argv2:?}"
        );
    }

    #[test]
    fn reviewer_forces_accept_edits_sandbox_mode_and_pins_gh_and_empty_auth_and_mismatch_fences() {
        let tmp = tempfile::tempdir().unwrap();
        let state = tmp.path().join("state");
        std::fs::create_dir_all(state.join("agents")).unwrap();
        let capture_path = tmp.path().join("rev-cap.json");
        let script = write_mock_agy(
            tmp.path(),
            r#"
import json, os, sys
with open(os.environ["MOCK_REV_CAP"], "w") as f:
    json.dump({
        "argv": sys.argv[1:],
        "gh_config": os.environ.get("GH_CONFIG_DIR"),
        "gh_token": os.environ.get("GH_TOKEN"),
        "github_token": os.environ.get("GITHUB_TOKEN"),
        "cadence_auth_dir": os.environ.get("CADENCE_AUTH_DIR"),
    }, f)
for line in sys.stdin:
    print(json.dumps({"event": "init", "conversation_id": "conv-wrong"}), flush=True)
"#,
        );
        let env = ProviderEnv::default();
        env.set("CADENCE_AGY_COMMAND", script.to_str().unwrap());
        std::env::set_var("MOCK_REV_CAP", &capture_path);
        let _restore_rev = EnvRestore("MOCK_REV_CAP");

        let adapter = AgyAdapter::new(
            AdapterHooks {
                on_event: Box::new(|_, _| {}),
                on_request: Box::new(|_| {}),
            },
            &state.join("logs/agy-rev.log"),
            &env,
        );
        let mut reviewer = test_agent(
            "agy-rev",
            "reviewer",
            tmp.path(),
            json!({"permission_mode": "auto"}),
        );
        reviewer.thread_id = Some("conv-expected".to_string());
        adapter.open(&reviewer).unwrap();
        let err = adapter
            .run_turn("review", "msg-rev", &|_| {})
            .err()
            .unwrap();
        assert_eq!(err.kind(), "provider");
        assert!(err.to_string().contains("mismatch"), "{err}");
        adapter.close();

        let cap: Value = serde_json::from_slice(&std::fs::read(&capture_path).unwrap()).unwrap();
        let argv: Vec<String> = cap["argv"]
            .as_array()
            .unwrap()
            .iter()
            .filter_map(|v| v.as_str().map(str::to_string))
            .collect();
        assert!(
            argv.windows(2).any(|w| w == ["--mode", "accept-edits"]),
            "{argv:?}"
        );
        assert!(argv.iter().any(|a| a == "--sandbox"), "{argv:?}");
        assert!(cap["gh_config"].as_str().unwrap().contains("gh-review"));
        assert_eq!(cap["gh_token"].as_str(), Some(""));
        assert_eq!(cap["github_token"].as_str(), Some(""));
        assert!(cap["cadence_auth_dir"]
            .as_str()
            .unwrap()
            .ends_with("/empty-auth"));
    }

    #[test]
    fn result_status_maps_success_error_interrupt_and_eof_unknown() {
        assert_eq!(
            result_status(&json!({"status": "SUCCESS"}), false),
            "completed"
        );
        assert_eq!(
            result_status(&json!({"status": "SUCCESS"}), true),
            "completed"
        );
        assert_eq!(result_status(&json!({"status": "ERROR"}), false), "failed");
        assert_eq!(
            result_status(&json!({"status": "ERROR"}), true),
            "interrupted"
        );
        assert_eq!(
            result_status(&json!({"status": "INTERRUPTED"}), false),
            "interrupted"
        );
        assert_eq!(
            result_status(&json!({"status": "CANCELLED"}), false),
            "interrupted"
        );
        assert_eq!(
            result_status(
                &json!({"status": "ERROR", "finished_reason": "aborted_tools"}),
                false
            ),
            "interrupted"
        );

        // Process death before result -> OutcomeUnknown.
        let tmp = tempfile::tempdir().unwrap();
        let state = tmp.path().join("state");
        std::fs::create_dir_all(state.join("agents")).unwrap();
        let script = write_mock_agy(
            tmp.path(),
            r#"
import sys
for _ in sys.stdin:
    sys.exit(1)
"#,
        );
        let env = ProviderEnv::default();
        env.set("CADENCE_AGY_COMMAND", script.to_str().unwrap());
        let adapter = AgyAdapter::new(
            AdapterHooks {
                on_event: Box::new(|_, _| {}),
                on_request: Box::new(|_| {}),
            },
            &state.join("logs/agy-die.log"),
            &env,
        );
        let worker = test_agent("agy-die", "worker", tmp.path(), json!({}));
        adapter.open(&worker).unwrap();
        let err = adapter.run_turn("hi", "msg-die", &|_| {}).err().unwrap();
        assert_eq!(err.kind(), "unknown");
        adapter.close();
    }
}
