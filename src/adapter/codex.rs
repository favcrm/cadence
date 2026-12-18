//! Managed Codex adapter over stdio or a loopback WebSocket app-server
//! (`managed` / `managed_ws` endpoints).
//!
//! Ports the reference adapter: initialize + thread start/resume,
//! `turn/start` correlated by `clientUserMessageId`, turn completion via
//! `turn/completed`, final-answer `agentMessage` items, provider request
//! brokering, and `turn/interrupt` (the provider's own stop for
//! `cadence interrupt`, CAD-323 — the turn then completes `interrupted`).
//! Tool items (`commandExecution`, `mcpToolCall`, …) become one
//! `tool_use` event when they start and one `tool_result` when they
//! complete — an interrupted tool's partial output included — as
//! redacted one-line summaries, never the raw output. The app-server interface is marked
//! experimental by its vendor; the tested CLI version is negotiated at
//! initialize, not assumed.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};

use serde_json::{json, Value};

use super::link::Incoming;
use super::registry;
use super::stdio::{EnvScrub, StdioAdapter};
use super::ws::WsAdapter;
use super::{
    AdapterHooks, Identity, InterruptOutcome, ProviderAdapter, ProviderEnv, ProviderRequest,
    SteerOutcome, TurnResult,
};
use crate::error::{Error, Result};
use crate::store::Agent;

mod config;
pub(crate) use config::scrub_names;
use config::*;

/// Owned provider process + wire transport, selected by endpoint kind.
pub enum Transport {
    Stdio(Arc<StdioAdapter>),
    Ws(Arc<WsAdapter>),
}

/// A launched transport: provider pid plus its attachable endpoint.
pub struct Launched {
    pub pid: u32,
    pub endpoint: Option<String>,
}

impl Transport {
    /// Both transports spawn a local child, so the role's launch environment
    /// reaches either one, applied last (CAD-2239).
    fn launch(&self, cwd: &str, log: &Path, role: &super::RoleEnv) -> Result<Launched> {
        match self {
            Transport::Stdio(adapter) => Ok(Launched {
                pid: adapter.launch(cwd, log, &[], role)?,
                endpoint: None,
            }),
            Transport::Ws(adapter) => {
                let launched = adapter.launch(cwd, log, role)?;
                Ok(Launched {
                    pid: launched.pid,
                    endpoint: Some(launched.endpoint),
                })
            }
        }
    }

    fn send(&self, message: Value) -> Result<()> {
        match self {
            Transport::Stdio(a) => a.send(message),
            Transport::Ws(a) => a.send(message),
        }
    }

    fn request(&self, method: &str, params: Value) -> Result<Value> {
        match self {
            Transport::Stdio(a) => a.request(method, params),
            Transport::Ws(a) => a.request(method, params),
        }
    }

    fn request_timeout(&self, method: &str, params: Value, timeout: Duration) -> Result<Value> {
        match self {
            Transport::Stdio(a) => a.request_timeout(method, params, timeout),
            Transport::Ws(a) => a.request_timeout(method, params, timeout),
        }
    }

    /// A request whose send never blocks (CAD-323 interrupts): stdio
    /// writes non-blocking ([`StdioAdapter::request_bounded`]); the
    /// WebSocket already writes under a timeout.
    fn request_bounded(&self, method: &str, params: Value, timeout: Duration) -> Result<Value> {
        match self {
            Transport::Stdio(a) => a.request_bounded(method, params, timeout),
            Transport::Ws(a) => a.request_timeout(method, params, timeout),
        }
    }

    fn respond(&self, request_id: &Value, result: Value) -> Result<()> {
        match self {
            Transport::Stdio(a) => a.respond(request_id, result),
            Transport::Ws(a) => a.respond(request_id, result),
        }
    }

    fn disconnected(&self) -> bool {
        match self {
            Transport::Stdio(a) => a.disconnected(),
            Transport::Ws(a) => a.disconnected(),
        }
    }

    fn close(&self) {
        match self {
            Transport::Stdio(a) => a.close(),
            Transport::Ws(a) => a.close(),
        }
    }

    /// True when an official Codex TUI can attach to this endpoint.
    fn attachable(&self) -> bool {
        matches!(self, Transport::Ws(_))
    }
}

pub struct CodexAdapter {
    transport: Transport,
    shared: Arc<Shared>,
    log_path: PathBuf,
    sandbox_command: Vec<String>,
    env: ProviderEnv,
    /// The daemon state dir, derived from the provider log path the same way
    /// the Claude adapter does (`<state>/logs/<agent>.log`).
    state_dir: PathBuf,
}

/// The state dir a provider log path belongs to: `<state>/logs/<agent>.log`.
fn adapter_state_dir(log_path: &Path) -> PathBuf {
    log_path
        .parent()
        .and_then(|p| p.parent())
        .map(Path::to_path_buf)
        .unwrap_or_else(|| PathBuf::from("."))
}

/// `turnId → itemId → agentMessage item`, collected while a turn runs.
type TurnItems = HashMap<String, HashMap<String, Value>>;

struct Shared {
    hooks: AdapterHooks,
    items: Mutex<TurnItems>,
    completed: Mutex<HashMap<String, Value>>,
    turn_cv: Condvar,
    thread_id: Mutex<Option<String>>,
    active_turn: Mutex<Option<String>>,
    /// Every transport message bumps this — the raw activity clock the
    /// daemon's stall watch reads (`ProviderAdapter::activity_at`).
    last_activity: Mutex<Instant>,
    /// `params.turn_idle_secs` (default 900 s) and optional
    /// `params.turn_max_secs`, read at `open`.
    idle_window: Mutex<Duration>,
    max_turn: Mutex<Option<Duration>>,
    /// The last provider-owned rate-limit snapshot. It remains raw JSON;
    /// the store adds Cadence identity and timestamps before exposure.
    quota: Mutex<Option<Value>>,
    native_ready: AtomicBool,
}

/// CAD-1015: the provider's own `turn/steer` on exactly `turn_id`.
/// `expectedTurnId` is the server-side precondition — the app-server
/// rejects the request when `turn_id` is not the currently active turn,
/// so a stale id can never reach a successor and no host-side fallback
/// (`turn/start`, `inject_items`) is needed or attempted.
///
/// Snapshot identifiers, then release reader-shared locks before waiting
/// for the RPC reply. Quota notifications also acquire `thread_id`; holding
/// it here would deadlock the sole reader before it could resolve the reply.
/// `expectedTurnId`, not a host mutex, enforces the runtime precondition.
///
/// `Queued` is claimed only when the reply carries the expected
/// `turnId`: a reply without it (or naming another turn) acknowledged
/// the request but proves nothing, so the outcome is `unknown` — the
/// input may have been accepted, never a silent success or a retry.
fn steer_shared(
    shared: &Shared,
    transport: &Transport,
    turn_id: &str,
    text: &str,
    client_message_id: &str,
) -> Result<SteerOutcome> {
    if shared.active_turn.lock().unwrap().as_deref() != Some(turn_id) {
        return Ok(SteerOutcome::NotRunning);
    }
    // The frame carries this immutable thread/turn pair even if the host
    // observes completion before the write; the server then refuses it.
    let thread = shared
        .thread_id
        .lock()
        .unwrap()
        .clone()
        .ok_or_else(|| Error::provider("Codex thread is not open"))?;
    let reply = transport.request_bounded(
        "turn/steer",
        json!({
            "threadId": thread,
            "expectedTurnId": turn_id,
            "input": [{"type": "text", "text": text}],
            "clientUserMessageId": client_message_id,
        }),
        STEER_DEADLINE,
    )?;
    match reply.get("turnId").and_then(Value::as_str) {
        Some(accepted) if accepted == turn_id => Ok(SteerOutcome::Queued),
        other => Err(Error::unknown(format!(
            "Codex turn/steer reply has turn id {other:?} for expected {turn_id}; \
             the provider outcome is uncertain"
        ))),
    }
}

fn shared_state(hooks: AdapterHooks) -> Arc<Shared> {
    Arc::new(Shared {
        hooks,
        items: Mutex::new(HashMap::new()),
        completed: Mutex::new(HashMap::new()),
        turn_cv: Condvar::new(),
        thread_id: Mutex::new(None),
        active_turn: Mutex::new(None),
        last_activity: Mutex::new(Instant::now()),
        idle_window: Mutex::new(DEFAULT_TURN_IDLE),
        max_turn: Mutex::new(None),
        quota: Mutex::new(None),
        native_ready: AtomicBool::new(false),
    })
}

impl CodexAdapter {
    /// Hooks wired into a fresh transport adapter.
    fn build_transport(command: &[String], ws: bool, shared: &Arc<Shared>) -> Transport {
        let routed = Arc::clone(shared);
        let disconnected = Arc::clone(shared);
        let names = scrub_names();
        if ws {
            Transport::Ws(WsAdapter::new(
                command,
                &names,
                Box::new(move |incoming| routed.dispatch(incoming)),
                Box::new(move || disconnected.on_disconnect()),
            ))
        } else {
            Transport::Stdio(StdioAdapter::new(
                command,
                EnvScrub::names(&names),
                Box::new(move |incoming| routed.dispatch(incoming)),
                Box::new(move || disconnected.on_disconnect()),
            ))
        }
    }

    /// stdio endpoint: `codex app-server --listen stdio://`.
    pub fn new(hooks: AdapterHooks, log_path: &Path, env: &ProviderEnv) -> Self {
        let shared = shared_state(hooks);
        Self {
            transport: Self::build_transport(&codex_command(env), false, &shared),
            shared,
            log_path: log_path.to_path_buf(),
            sandbox_command: codex_sandbox_command(env),
            env: env.clone(),
            state_dir: adapter_state_dir(log_path),
        }
    }

    /// WebSocket endpoint: `codex app-server --listen ws://127.0.0.1:PORT`,
    /// attachable by an official TUI via `codex resume --remote`.
    pub fn new_ws(hooks: AdapterHooks, log_path: &Path, env: &ProviderEnv) -> Self {
        let shared = shared_state(hooks);
        Self {
            transport: Self::build_transport(&codex_ws_command(env), true, &shared),
            shared,
            log_path: log_path.to_path_buf(),
            sandbox_command: codex_sandbox_command(env),
            env: env.clone(),
            state_dir: adapter_state_dir(log_path),
        }
    }

    /// Read the provider-owned allowance snapshot after the native thread is
    /// known. A missing endpoint/auth capability is recorded as unknown and
    /// never prevents the agent from starting.
    fn read_rate_limits(&self) {
        match self
            .transport
            .request_timeout("account/rateLimits/read", json!({}), QUOTA_DEADLINE)
        {
            Ok(data) => self
                .shared
                .record_quota("account/rateLimits/read", Some(data), None),
            Err(_) => self.shared.record_quota(
                "account/rateLimits/read",
                None,
                Some("Codex account/rateLimits/read unavailable"),
            ),
        }
    }

    /// One minimal turn so a fresh thread's rollout is persisted and an
    /// official TUI can attach to it. Bounded by its own deadline.
    fn seed_turn(&self, thread_id: &str) -> Result<()> {
        let result = self.transport.request_timeout(
            "turn/start",
            json!({
                "threadId": thread_id,
                "input": [{"type": "text",
                    "text": "Cadence endpoint initialization. Reply READY."}],
            }),
            Duration::from_secs(120),
        )?;
        let turn_id = result
            .pointer("/turn/id")
            .and_then(Value::as_str)
            .ok_or_else(|| Error::unknown("seed turn/start returned no turn id"))?
            .to_string();
        let deadline = Instant::now() + Duration::from_secs(120);
        let mut completed = self.shared.completed.lock().unwrap();
        loop {
            if completed.remove(&turn_id).is_some() {
                return Ok(());
            }
            if self.transport.disconnected() {
                return Err(Error::unknown("Connection lost during seed turn"));
            }
            let remaining = deadline.saturating_duration_since(Instant::now());
            if remaining.is_zero() {
                return Err(Error::unknown("Seed turn deadline reached"));
            }
            let (guard, _) = self
                .shared
                .turn_cv
                .wait_timeout(completed, remaining)
                .unwrap();
            completed = guard;
        }
    }
}

impl Shared {
    /// Merge a sparse provider update. Omitted fields retain their last
    /// confirmed value, while Codex's nullable window fields explicitly
    /// replace stale telemetry with a JSON null. Other nullable fields,
    /// including account identity, remain conservative and retain the last
    /// confirmed value.
    fn merge_non_null(target: &mut Value, patch: &Value) {
        match (target, patch) {
            (Value::Object(target), Value::Object(patch)) => {
                for (key, value) in patch {
                    if value.is_null() {
                        if matches!(key.as_str(), "resetsAt" | "windowDurationMins") {
                            target.insert(key.clone(), Value::Null);
                        }
                        continue;
                    }
                    match target.get_mut(key) {
                        Some(existing) if existing.is_object() && value.is_object() => {
                            Self::merge_non_null(existing, value);
                        }
                        _ => {
                            target.insert(key.clone(), value.clone());
                        }
                    }
                }
            }
            (target, patch) if !patch.is_null() => *target = patch.clone(),
            _ => {}
        }
    }

    fn record_quota(&self, source: &str, data: Option<Value>, reason: Option<&str>) {
        let mut snapshot = json!({
            "state": if data.is_some() {
                "reported"
            } else if reason.is_some() {
                "unavailable"
            } else {
                "unknown"
            },
            "source": source,
        });
        if let Some(data) = data {
            snapshot["data"] = data;
        }
        if let Some(reason) = reason {
            snapshot["reason"] = json!(reason);
        }
        *self.quota.lock().unwrap() = Some(snapshot);
    }

    fn merge_quota_update(&self, source: &str, patch: &Value) -> Value {
        let mut quota = self.quota.lock().unwrap();
        let snapshot =
            quota.get_or_insert_with(|| json!({"state": "unknown", "source": source, "data": {}}));
        if !snapshot.get("data").is_some_and(Value::is_object) {
            snapshot["data"] = json!({});
        }
        let data = snapshot.get_mut("data").expect("quota data inserted");
        Self::merge_non_null(data, patch);
        snapshot["state"] = json!("reported");
        snapshot["source"] = json!(source);
        snapshot["data"].clone()
    }

    fn quota_snapshot(&self) -> Option<Value> {
        self.quota.lock().unwrap().clone()
    }

    fn dispatch(&self, incoming: Incoming) {
        *self.last_activity.lock().unwrap() = Instant::now();
        match incoming {
            Incoming::Request { id, method, params } => {
                (self.hooks.on_request)(ProviderRequest { id, method, params });
            }
            Incoming::Notification { method, params } => self.notification(&method, params),
        }
    }

    fn notification(&self, method: &str, params: Value) {
        match method {
            "item/started" => {
                let item = &params["item"];
                let kind = item.get("type").and_then(Value::as_str).unwrap_or("");
                if TOOL_ITEM_TYPES.contains(&kind) {
                    let (name, input) = tool_item_call(kind, item);
                    self.emit(
                        "cadence/tool_use",
                        &json!({
                            "tool": name,
                            "summary": crate::store::tool_summary(&name, &input),
                            "tool_use_id": item.get("id"),
                        }),
                    );
                }
            }
            "item/completed" => {
                let item = &params["item"];
                let kind = item.get("type").and_then(Value::as_str).unwrap_or("");
                if TOOL_ITEM_TYPES.contains(&kind) {
                    let (output, is_error) = tool_item_result(item);
                    self.emit(
                        "cadence/tool_result",
                        &json!({
                            "summary": crate::store::tool_result_summary(&output),
                            "is_error": is_error,
                            "tool_use_id": item.get("id"),
                            "status": item.get("status"),
                        }),
                    );
                }
                if kind == "contextCompaction" {
                    self.emit(
                        "cadence/session_compacted",
                        &json!({"trigger": "provider", "turn_id": params.get("turnId")}),
                    );
                }
                if kind == "agentMessage" {
                    if let (Some(turn), Some(id)) = (
                        params.get("turnId").and_then(Value::as_str),
                        item.get("id").and_then(Value::as_str),
                    ) {
                        self.items
                            .lock()
                            .unwrap()
                            .entry(turn.to_string())
                            .or_default()
                            .insert(id.to_string(), item.clone());
                    }
                    self.emit("item/completed", &params);
                }
            }
            "turn/completed" => {
                if let Some(turn_id) = params.pointer("/turn/id").and_then(Value::as_str) {
                    self.completed
                        .lock()
                        .unwrap()
                        .insert(turn_id.to_string(), params["turn"].clone());
                    self.turn_cv.notify_all();
                }
                // The recorded lifecycle envelope carries no item bodies:
                // `turn.items` holds agent text and tool output, which
                // reach the store only as redacted thread entries and
                // summaries (CAD-320/323) — here, just their count.
                let turn = &params["turn"];
                self.emit(
                    method,
                    &json!({"turn": {
                        "id": turn.get("id"),
                        "status": turn.get("status"),
                        "error": turn.get("error"),
                        "items": turn.get("items").and_then(Value::as_array).map(Vec::len),
                    }}),
                );
            }
            "account/rateLimits/updated" => {
                let data = self.merge_quota_update(method, &params);
                let thread_id = self.thread_id.lock().unwrap().clone();
                self.emit(
                    "cadence/codex_quota",
                    &json!({
                        "thread_id": thread_id,
                        "source": method,
                        "data": data,
                    }),
                );
            }
            // CAD-324: the app-server compacted the thread's context —
            // the daemon gives the next turn a continuity pack.
            "thread/compacted" => self.emit(
                "cadence/session_compacted",
                &json!({"trigger": "provider", "turn_id": params.get("turnId")}),
            ),
            "turn/started" | "error" | "serverRequest/resolved" => self.emit(method, &params),
            _ => {}
        }
    }

    fn emit(&self, method: &str, params: &Value) {
        (self.hooks.on_event)(method, params.clone());
    }

    /// Transport EOF: wake any turn-completion wait so it can re-check
    /// `disconnected` instead of sleeping out the turn deadline. The
    /// `completed` lock serializes against the waiter's check-then-sleep.
    fn on_disconnect(&self) {
        let _guard = self.completed.lock().unwrap();
        self.turn_cv.notify_all();
    }
}

impl ProviderAdapter for CodexAdapter {
    fn post_enrollment_ready(&self, agent: &Agent) -> Result<()> {
        let thread_id = self
            .shared
            .thread_id
            .lock()
            .unwrap()
            .clone()
            .ok_or_else(|| Error::provider("Codex Cadence MCP identity proof has no thread"))?;
        check_agent_mcp(&self.transport, &thread_id, &agent.alias)
    }

    /// The raw transport clock — `Shared::dispatch` stamps every
    /// incoming message, so the daemon's stall watch reads true
    /// provider traffic, not only the curated event stream.
    fn activity_at(&self) -> Option<Instant> {
        Some(*self.shared.last_activity.lock().unwrap())
    }

    fn quota_snapshot(&self) -> Option<Value> {
        self.shared.quota_snapshot()
    }

    fn open(&self, agent: &Agent) -> Result<Identity> {
        let window = |key: &str| {
            agent
                .params
                .as_ref()
                .and_then(|p| p.get(key))
                .and_then(Value::as_u64)
                .map(|s| Duration::from_secs(s.max(1)))
        };
        *self.shared.idle_window.lock().unwrap() =
            window("turn_idle_secs").unwrap_or(DEFAULT_TURN_IDLE);
        *self.shared.max_turn.lock().unwrap() = window("turn_max_secs");
        // Registration already restricts the sandbox; validating again
        // keeps a hand-edited store from reaching `thread/start`, and
        // doing it before launch means a bad row spawns nothing.
        registry::codex_sandbox(&agent.sandbox)?;
        sandbox_probe(&self.sandbox_command, &agent.cwd, &agent.sandbox)?;
        // CAD-844: a reviewer must not use the operator's saved `gh` or remote login.
        let agent_dir = self.state_dir.join("agents").join(&agent.alias);
        let reviewer_env = super::reviewer_gh_env(&self.env, &agent.role, &agent_dir)?
            .with_reviewer_auth(agent, &agent_dir)?;
        let launched = self
            .transport
            .launch(&agent.cwd, &self.log_path, &reviewer_env)?;
        // Everything after launch is guarded: any failure closes the
        // transport so no owned provider process is left behind.
        let opened = (|| -> Result<Identity> {
            self.shared.native_ready.store(false, Ordering::SeqCst);
            let hello = self.transport.request(
                "initialize",
                json!({"clientInfo": {"name": "cadence-agent", "version": "0.1.0"},
                       "capabilities": {"experimentalApi": true}}),
            )?;
            self.shared
                .native_ready
                .store(verified_steering_runtime(&hello), Ordering::SeqCst);
            self.transport
                .send(json!({"method": "initialized", "params": {}}))?;
            // `approval_policy` rides params so resume replays it
            // verbatim; a cadence-launched worker defaults to `never` —
            // the same unattended posture the other providers run.
            // Registration and `agent set --next-launch` already reject
            // unknown values; validating again here keeps a hand-edited
            // store from reaching the wire silently.
            let approval_policy = match agent.params.as_ref().and_then(|p| p.get("approval_policy"))
            {
                Some(v) => {
                    let policy = v.as_str().ok_or_else(|| {
                        Error::rejected(format!(
                            "codex approval_policy must be a string, one of: {}",
                            registry::CODEX_APPROVAL_POLICIES.join(", ")
                        ))
                    })?;
                    registry::codex_approval_policy(policy)?;
                    policy
                }
                None => registry::CODEX_DEFAULT_APPROVAL_POLICY,
            };
            let (configured_model, configured_effort) = configured_settings(agent)?;
            validate_settings(
                &self.transport,
                configured_model.as_deref(),
                configured_effort.as_deref(),
            )?;
            let mut params = json!({
                "cwd": agent.cwd,
                "sandbox": agent.sandbox,
                "approvalPolicy": approval_policy,
            });
            if let Some(model) = configured_model.as_deref() {
                params["model"] = json!(model);
            }
            // Give only this managed thread the Cadence tool bridge. Never
            // mutate the operator's global Codex configuration or grant
            // command execution general network access.
            params["config"] = json!({"mcp_servers": {
                "cadence": agent_mcp_config(&self.env, agent, &self.log_path)?
            }});
            if let Some(effort) = configured_effort.as_deref() {
                params["config"]["model_reasoning_effort"] = json!(effort);
            }
            let mut instructions = agent.instructions.clone().unwrap_or_default();
            if !instructions.is_empty() {
                instructions.push_str("\n\n");
            }
            instructions.push_str(
                "Use the cadence MCP tools for Cadence identity, wiki search/read, issue reads, \
                 project lessons, assigned app dependency artifacts, and staged private app updates. wiki_search is \
                 lexical AND over at most 12 tokens: send scoped keywords (vendor, operation or \
                 field, exact version or identifier) in the collection the question is authorized \
                 for, at most 3 variants and 20 merged candidates per question, then wiki_read at \
                 most 8 sources and cite path and revision. Stop and state the evidence limit when \
                 nothing authoritative is found. Call memory_match for the project lessons that \
                 apply to your task at its start, whenever the scope changes, and before you repeat \
                 an approach that already failed; call memory_propose when you resolve something a \
                 later task would otherwise rediscover. The command sandbox cannot reach Cadence's RPC \
                 socket. For an app dependency, call self and then app_run_artifact with the \
                 kickoff artifact_id and that turn's id and turn_id; do not pass an alias or fetch \
                 it from a shell. For a private app install/update turn, use private_app_prepare, \
                 private_app_status, private_app_apply, and private_app_reconcile. Your final \
                 answer is the managed turn result; do not call cadence message result from a \
                 shell.",
            );
            params["developerInstructions"] = json!(instructions);
            if let Some(thread) = &agent.thread_id {
                params["threadId"] = json!(thread);
            }
            let fresh = agent.thread_id.is_none();
            let method = if fresh {
                "thread/start"
            } else {
                "thread/resume"
            };
            let result = self.transport.request(method, params)?;
            let thread_id = result
                .pointer("/thread/id")
                .and_then(Value::as_str)
                .ok_or_else(|| Error::provider("thread/start returned no thread id"))?
                .to_string();
            *self.shared.thread_id.lock().unwrap() = Some(thread_id.clone());
            let effective_model = result
                .get("model")
                .or_else(|| result.pointer("/thread/model"))
                .and_then(Value::as_str)
                .map(str::to_string);
            let effective_effort = result
                .get("reasoningEffort")
                .or_else(|| result.pointer("/thread/reasoningEffort"))
                .and_then(Value::as_str)
                .map(str::to_string);
            if let (Some(requested), Some(effective)) =
                (configured_model.as_deref(), effective_model.as_deref())
            {
                if requested != effective {
                    return Err(Error::provider(format!(
                        "Codex provider selected model '{effective}' instead of requested '{requested}'; refusing silent substitution"
                    )));
                }
            } else if configured_model.is_some() {
                return Err(Error::provider(
                    "Codex effective model is unknown: thread response omitted model",
                ));
            }
            if let (Some(requested), Some(effective)) =
                (configured_effort.as_deref(), effective_effort.as_deref())
            {
                if requested != effective {
                    return Err(Error::provider(format!(
                        "Codex provider selected effort '{effective}' instead of requested '{requested}'; refusing silent substitution"
                    )));
                }
            } else if configured_effort.is_some() {
                return Err(Error::provider(
                    "Codex effective effort is unknown: thread response omitted reasoningEffort",
                ));
            }
            self.read_rate_limits();
            // A TUI can only resume a thread whose rollout is persisted —
            // which happens after its first turn. Seed fresh WebSocket
            // threads with one minimal turn so `agent attach` works.
            if fresh && self.transport.attachable() {
                self.seed_turn(&thread_id)?;
            }
            Ok(Identity {
                session_id: result
                    .pointer("/thread/sessionId")
                    .and_then(Value::as_str)
                    .unwrap_or(&thread_id)
                    .to_string(),
                thread_id,
                model: effective_model,
                effort: effective_effort,
                pid: launched.pid,
                endpoint: launched.endpoint.clone(),
                generation: None,
                attach: None,
            })
        })();
        opened.inspect_err(|_| self.transport.close())
    }

    fn run_turn(
        &self,
        prompt: &str,
        client_message_id: &str,
        on_started: &dyn Fn(&str),
    ) -> Result<TurnResult> {
        let thread_id = self
            .shared
            .thread_id
            .lock()
            .unwrap()
            .clone()
            .ok_or_else(|| Error::provider("Codex thread is not open"))?;
        let result = self.transport.request(
            "turn/start",
            json!({
                "threadId": thread_id,
                "input": [{"type": "text", "text": prompt}],
                "clientUserMessageId": client_message_id,
            }),
        )?;
        let turn_id = result
            .pointer("/turn/id")
            .and_then(Value::as_str)
            // The provider acknowledged the request but we cannot correlate
            // a turn — execution may have started, so this is not a
            // definitive failure.
            .ok_or_else(|| Error::unknown("turn/start acknowledged but returned no turn id"))?
            .to_string();
        *self.shared.active_turn.lock().unwrap() = Some(turn_id.clone());
        on_started(&turn_id);
        let start = Instant::now();
        *self.shared.last_activity.lock().unwrap() = start;
        let idle_window = *self.shared.idle_window.lock().unwrap();
        let max_turn = *self.shared.max_turn.lock().unwrap();
        let turn = {
            let mut completed = self.shared.completed.lock().unwrap();
            loop {
                if let Some(turn) = completed.remove(&turn_id) {
                    break turn;
                }
                if self.disconnected() {
                    return Err(Error::unknown(
                        "Connection lost during turn; provider outcome is unknown",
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
                let remaining = max_left.map_or(idle_left, |m| m.min(idle_left));
                let (guard, _) = self
                    .shared
                    .turn_cv
                    .wait_timeout(completed, remaining)
                    .unwrap();
                completed = guard;
            }
        };
        *self.shared.active_turn.lock().unwrap() = None;
        let mut items = self
            .shared
            .items
            .lock()
            .unwrap()
            .remove(&turn_id)
            .unwrap_or_default();
        if let Some(list) = turn.get("items").and_then(Value::as_array) {
            for item in list {
                if item.get("type").and_then(Value::as_str) == Some("agentMessage") {
                    if let Some(id) = item.get("id").and_then(Value::as_str) {
                        items.insert(id.to_string(), item.clone());
                    }
                }
            }
        }
        let mut messages: Vec<&Value> = items.values().collect();
        messages.sort_by_key(|item| item.get("id").and_then(Value::as_str).unwrap_or(""));
        let finals: Vec<&Value> = messages
            .iter()
            .filter(|item| item.get("phase").and_then(Value::as_str) == Some("final_answer"))
            .copied()
            .collect();
        // No final answer (an older, unphased Codex — or an interrupted
        // turn, CAD-323): the unphased items are the answer. Commentary
        // is never the result — the thread already shows it, and
        // repeating it as the turn result would record it twice.
        let status = turn
            .get("status")
            .and_then(Value::as_str)
            .unwrap_or("unknown")
            .to_string();
        // No final answer: the items stand in for it, as they always did
        // — except on an interrupted turn (CAD-323), whose commentary the
        // thread already holds; repeating it as the turn result would
        // record it twice and present a progress note as the answer.
        let selected = if !finals.is_empty() {
            finals
        } else if status == "interrupted" {
            messages
                .into_iter()
                .filter(|item| item.get("phase").and_then(Value::as_str) != Some("commentary"))
                .collect()
        } else {
            messages
        };
        let text = selected
            .iter()
            .filter_map(|item| item.get("text").and_then(Value::as_str))
            .collect::<Vec<_>>()
            .join("\n");
        Ok(TurnResult {
            turn_id: turn
                .get("id")
                .and_then(Value::as_str)
                .unwrap_or(&turn_id)
                .to_string(),
            status,
            text,
            stop_reason: None,
            error: turn
                .get("error")
                .filter(|e| !e.is_null())
                .map(|e| e.to_string()),
        })
    }

    fn respond(&self, request_id: &Value, result: Value) -> Result<()> {
        self.transport.respond(request_id, result)
    }

    fn interrupt(&self) {
        let thread_id = self.shared.thread_id.lock().unwrap().clone();
        let turn = self.shared.active_turn.lock().unwrap().clone();
        if let (Some(thread), Some(turn)) = (thread_id, turn) {
            if !self.disconnected() {
                let _ = self.transport.request_bounded(
                    "turn/interrupt",
                    json!({"threadId": thread, "turnId": turn}),
                    Duration::from_secs(5),
                );
            }
        }
    }

    /// CAD-323: `turn/interrupt` on exactly `turn_id` while it is the
    /// turn in flight — the provider completes it `interrupted`. Turn
    /// ids are the provider's own, so a stale id can never stop a later
    /// turn; a refusal is the provider's answer, surfaced as is.
    fn interrupt_turn(
        &self,
        turn_id: &str,
        _settle: &dyn Fn() -> Result<bool>,
    ) -> Result<InterruptOutcome> {
        let active = self.shared.active_turn.lock().unwrap().clone();
        if active.as_deref() != Some(turn_id) {
            return Ok(InterruptOutcome::NotRunning);
        }
        let thread = self
            .shared
            .thread_id
            .lock()
            .unwrap()
            .clone()
            .ok_or_else(|| Error::provider("Codex thread is not open"))?;
        self.transport.request_bounded(
            "turn/interrupt",
            json!({"threadId": thread, "turnId": turn_id}),
            Duration::from_secs(5),
        )?;
        Ok(InterruptOutcome::Delivered)
    }

    /// Only the initialized, verified runtime receives this experimental
    /// capability. Other versions retain ordinary queued work, not steering.
    fn native_turn_steering(&self) -> bool {
        self.shared.native_ready.load(Ordering::SeqCst) && !self.transport.disconnected()
    }

    /// Queue `text` into exactly `turn_id` while it runs. Only the
    /// provider's own precondition makes this safe; a refusal (stale or
    /// non-steerable turn) surfaces as the provider's error, never as a
    /// queued claim or a `turn/start`/`inject_items` fallback.
    fn steer_turn(
        &self,
        turn_id: &str,
        text: &str,
        client_message_id: &str,
    ) -> Result<SteerOutcome> {
        if !self.native_turn_steering() {
            return Err(Error::rejected("Codex runtime has no verified exact-turn input capability (validated servers: 0.160.0, 0.161.0)"));
        }
        steer_shared(
            &self.shared,
            &self.transport,
            turn_id,
            text,
            client_message_id,
        )
    }

    /// CAD-551: `stop` (the daemon's interrupt path) is the only session
    /// verb Codex's app-server protocol answers for the board.
    fn session_commands(&self) -> &'static [&'static str] {
        &["stop"]
    }

    fn disconnected(&self) -> bool {
        self.transport.disconnected()
    }

    fn close(&self) {
        self.shared.native_ready.store(false, Ordering::SeqCst);
        self.transport.close();
    }
}

#[cfg(test)]
mod tests;
