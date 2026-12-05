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

/// Codex's command sandbox cannot open the daemon's Unix socket on this
/// Linux host. A thread-scoped local MCP server runs beside the provider,
/// retaining its enrolled process ancestry for Cadence caller checks.
fn agent_mcp_config(env: &ProviderEnv, agent: &Agent, log_path: &Path) -> Result<Value> {
    let state_dir = log_path
        .parent()
        .and_then(Path::parent)
        .ok_or_else(|| Error::provider("Codex MCP cannot derive daemon state directory"))?;
    let state_dir = std::fs::canonicalize(state_dir).map_err(|error| {
        Error::provider(format!(
            "Codex MCP cannot resolve daemon state directory: {error}"
        ))
    })?;
    let binary = std::env::current_exe()?;
    // The managed client's allowlist is built from the same reviewed
    // inventory the MCP server lists, so a generated platform tool cannot be
    // discoverable but undispatchable (or vice versa). Managed Codex runs
    // with approvalPolicy=never, so every reviewed tool is approved here;
    // the server still returns only `static_tool_names()` plus direct-callable
    // adapter tools.
    let generated = crate::mcp_agent::generated_tool_names(
        crate::platform::inventory()
            .iter()
            .map(|row| (row.platform.as_str(), row.tool.as_str(), row.direct)),
    );
    let mut enabled: Vec<String> = crate::mcp_agent::static_tool_names()
        .iter()
        .map(|name| (*name).to_string())
        .collect();
    let mut approvals = serde_json::Map::new();
    for name in crate::mcp_agent::static_tool_names() {
        approvals.insert((*name).to_string(), json!({"approval_mode": "approve"}));
    }
    for (name, _, _) in &generated {
        enabled.push(name.clone());
        approvals.insert(name.clone(), json!({"approval_mode": "approve"}));
    }
    let mut mcp_env = serde_json::Map::new();
    mcp_env.insert("CADENCE_ALIAS".into(), json!(agent.alias));
    mcp_env.insert("CADENCE_STATE_DIR".into(), json!(state_dir));
    if super::is_reviewer_role(&agent.role) {
        let agent_dir = state_dir.join("agents").join(&agent.alias);
        for (key, value) in super::reviewer_auth_env(agent, &agent_dir)? {
            mcp_env.insert(key, json!(value));
        }
        let gh_env = super::reviewer_gh_env(env, &agent.role, &agent_dir)?;
        for (key, value) in gh_env.pairs() {
            mcp_env.insert(key.clone(), json!(value));
        }
    }
    Ok(json!({
        "command": binary,
        "args": ["--state-dir", state_dir, "mcp-agent"],
        "env": mcp_env,
        "startup_timeout_sec": 10,
        "enabled_tools": enabled,
        "default_tools_approval_mode": "prompt",
        "tools": approvals,
    }))
}

/// A configured but unavailable MCP server leaves the agent unable to do
/// Cadence work. Ask Codex for this thread's actual tool inventory before
/// advertising the endpoint as ready.
fn check_agent_mcp(transport: &Transport, thread_id: &str, alias: &str) -> Result<()> {
    let mut cursor: Option<String> = None;
    let mut seen = HashSet::new();
    let mut found = false;
    for _ in 0..32 {
        let mut params = json!({"threadId": thread_id, "detail":"toolsAndAuthOnly", "limit":100});
        if let Some(cursor) = &cursor {
            params["cursor"] = json!(cursor);
        }
        let inventory = transport
            .request_timeout("mcpServerStatus/list", params, Duration::from_secs(12))
            .map_err(|error| {
                Error::provider(format!("Codex Cadence MCP readiness failed: {error}"))
            })?;
        let servers = inventory["data"].as_array().ok_or_else(|| {
            Error::provider("Codex Cadence MCP readiness failed: invalid server inventory")
        })?;
        if let Some(server) = servers.iter().find(|server| server["name"] == "cadence") {
            if server["runtimeStatus"] != "connected"
                || !crate::mcp_agent::static_tool_names()
                    .iter()
                    .all(|name| server["tools"].get(*name).is_some())
            {
                return Err(Error::provider(format!(
                    "Codex Cadence MCP readiness failed: status {}, tools {}",
                    server["runtimeStatus"], server["tools"]
                )));
            }
            found = true;
            break;
        }
        let Some(next) = inventory["nextCursor"].as_str() else {
            break;
        };
        if !seen.insert(next.to_string()) {
            return Err(Error::provider(
                "Codex Cadence MCP readiness failed: repeated inventory cursor",
            ));
        }
        cursor = Some(next.to_string());
    }
    if !found {
        return Err(Error::provider(
            "Codex Cadence MCP readiness failed: server absent or inventory page limit reached",
        ));
    }
    // Listing tools only proves that the MCP process started. Exercise the
    // daemon connection from that process before declaring this worker ready.
    let proof = transport
        .request_timeout(
            "mcpServer/tool/call",
            json!({"threadId":thread_id, "server":"cadence", "tool":"self", "arguments":{}}),
            Duration::from_secs(12),
        )
        .map_err(|error| {
            Error::provider(format!("Codex Cadence MCP identity proof failed: {error}"))
        })?;
    let identity = proof["content"]
        .as_array()
        .and_then(|content| content.iter().find(|item| item["type"] == "text"))
        .and_then(|item| item["text"].as_str())
        .and_then(|text| serde_json::from_str::<Value>(text).ok());
    if proof["isError"] == true
        || identity
            .as_ref()
            .and_then(|identity| identity["alias"].as_str())
            != Some(alias)
    {
        return Err(Error::provider(format!(
            "Codex Cadence MCP identity proof failed for {alias}: {}",
            if proof["isError"] == true {
                proof["content"].to_string()
            } else {
                "missing or mismatched Cadence identity".to_string()
            }
        )));
    }
    Ok(())
}

/// Silence bound before a turn is `unknown` (`params.turn_idle_secs`) —
/// the same activity-based liveness as managed claude: a turn that keeps
/// streaming is alive however long it runs. `params.turn_max_secs` adds
/// an optional absolute cap (CAD-227; the old fixed 600 s wall clock
/// fenced healthy long turns).
const DEFAULT_TURN_IDLE: Duration = Duration::from_secs(900);
/// Quota is advisory startup telemetry. A provider/auth mode that does not
/// expose the endpoint must not hold an agent open for a turn window.
const QUOTA_DEADLINE: Duration = Duration::from_secs(5);
const SANDBOX_PROBE_DEADLINE: Duration = Duration::from_secs(10);
const SANDBOX_PROBE_OUTPUT_LIMIT: usize = 2048;
/// `turn/steer` joins an already-running turn, so a long wait would only
/// ever mean the request is lost — the provider answers it at once.
const STEER_DEADLINE: Duration = Duration::from_secs(5);

/// Initialize's userAgent carries the server version, not clientInfo.version.
/// Experimental exact-turn semantics must be revalidated on an upgrade.
fn verified_steering_runtime(reply: &Value) -> bool {
    reply
        .get("userAgent")
        .and_then(Value::as_str)
        .is_some_and(|agent| {
            matches!(
                agent.split_whitespace().next(),
                Some("cadence-agent/0.160.0" | "cadence-agent/0.161.0")
            )
        })
}

const ENV_SCRUB: &[&str] = &[
    "CODEX_THREAD_ID",
    "CODEX_SESSION_ID",
    "CLAUDE_CODE_SESSION_ID",
];

pub(crate) fn scrub_names() -> Vec<&'static str> {
    let mut names = ENV_SCRUB.to_vec();
    names.extend_from_slice(super::CLOUD_SECRET_ENV);
    names
}

/// App-server item types that are tool calls — recorded as `tool_use`
/// / `tool_result` (CAD-323). Messages, reasoning and plans are not.
const TOOL_ITEM_TYPES: &[&str] = &[
    "commandExecution",
    "fileChange",
    "mcpToolCall",
    "dynamicToolCall",
    "collabAgentToolCall",
    "webSearch",
    "imageView",
];

/// A tool item's `(name, input)` for [`crate::store::tool_summary`]:
/// an MCP call is named `server/tool` over its arguments; a file change
/// by its first path; the rest by their type over the item itself
/// (`command`, `query`, `path` are summary fields).
fn tool_item_call(kind: &str, item: &Value) -> (String, Value) {
    match kind {
        "mcpToolCall" | "dynamicToolCall" => {
            let tool = item.get("tool").and_then(Value::as_str).unwrap_or(kind);
            let name = match item.get("server").and_then(Value::as_str) {
                Some(server) => format!("{server}/{tool}"),
                None => tool.to_string(),
            };
            (name, item.get("arguments").cloned().unwrap_or(Value::Null))
        }
        "fileChange" => {
            let path = item
                .pointer("/changes/0/path")
                .cloned()
                .unwrap_or(Value::Null);
            (kind.to_string(), json!({ "path": path }))
        }
        _ => (kind.to_string(), item.clone()),
    }
}

/// A completed tool item's output and error flag: a command's
/// aggregated output (partial when the turn was interrupted mid-run),
/// an MCP call's result content or error message. A failed or declined
/// status, or a nonzero exit code, is an error.
fn tool_item_result(item: &Value) -> (Value, bool) {
    let output = item
        .get("aggregatedOutput")
        .filter(|o| !o.is_null())
        .cloned()
        .or_else(|| item.pointer("/result/content").cloned())
        .or_else(|| item.pointer("/error/message").cloned())
        .unwrap_or(Value::Null);
    let status = item.get("status").and_then(Value::as_str).unwrap_or("");
    let exit_failed = item
        .get("exitCode")
        .and_then(Value::as_i64)
        .is_some_and(|code| code != 0);
    let is_error = matches!(status, "failed" | "declined") || exit_failed;
    (output, is_error)
}

/// The provider's model catalogue is queried only when a caller requests a
/// model or effort. The app-server returns this metadata through
/// `model/list`; keeping the parser local means an unknown/changed wire shape
/// is surfaced as unknown availability instead of becoming a silent default.
#[derive(Debug)]
struct ModelMetadata {
    name: String,
    supported_efforts: Option<Vec<String>>,
    is_default: bool,
}

fn configured_settings(agent: &Agent) -> Result<(Option<String>, Option<String>)> {
    let params = agent.params.as_ref();
    let model = match params.and_then(|p| p.get("model")) {
        None => None,
        Some(Value::String(model)) if !model.trim().is_empty() => Some(model.clone()),
        Some(_) => return Err(Error::rejected("codex model must be a non-empty string")),
    };
    let effort = match params.and_then(|p| p.get("effort")) {
        None => None,
        Some(Value::String(effort)) => {
            registry::codex_effort(effort)?;
            Some(effort.clone())
        }
        Some(_) => {
            return Err(Error::rejected(format!(
                "codex effort must be a string, one of: {}",
                registry::CODEX_EFFORTS.join(", ")
            )))
        }
    };
    Ok((model, effort))
}

fn model_metadata(result: &Value) -> Result<Vec<ModelMetadata>> {
    let data = result
        .get("data")
        .and_then(Value::as_array)
        .ok_or_else(|| {
            Error::provider("Codex model availability unknown: model/list returned no data")
        })?;
    let mut models = Vec::with_capacity(data.len());
    for item in data {
        let name = item
            .get("id")
            .and_then(Value::as_str)
            .filter(|name| !name.is_empty())
            .or_else(|| {
                item.get("model")
                    .and_then(Value::as_str)
                    .filter(|name| !name.is_empty())
            })
            .ok_or_else(|| {
                Error::provider(
                    "Codex model availability unknown: model/list returned an entry without an id",
                )
            })?
            .to_string();
        let supported_efforts = item
            .get("supportedReasoningEfforts")
            .and_then(Value::as_array)
            .map(|items| {
                items
                    .iter()
                    .filter_map(|item| {
                        item.as_str()
                            .or_else(|| item.get("reasoningEffort").and_then(Value::as_str))
                            .map(str::to_string)
                    })
                    .collect::<Vec<_>>()
            });
        models.push(ModelMetadata {
            name,
            supported_efforts,
            is_default: item
                .get("isDefault")
                .and_then(Value::as_bool)
                .unwrap_or(false),
        });
    }
    Ok(models)
}

/// Validate the requested `(model, effort)` pair against the provider's
/// advertised model catalogue. A catalogue failure is intentionally a
/// provider error labelled "availability unknown"; accepting the request
/// would otherwise silently inherit the user's global Codex model.
fn validate_settings(
    transport: &Transport,
    model: Option<&str>,
    effort: Option<&str>,
) -> Result<()> {
    if model.is_none() && effort.is_none() {
        return Ok(());
    }
    let mut models = Vec::new();
    let mut cursor: Option<String> = None;
    for _ in 0..32 {
        let mut request = json!({"includeHidden": true, "limit": 256});
        if let Some(value) = &cursor {
            request["cursor"] = json!(value);
        }
        let result = transport.request("model/list", request).map_err(|error| {
            Error::provider(format!(
                "Codex model availability unknown: model/list failed: {error}"
            ))
        })?;
        models.extend(model_metadata(&result)?);
        cursor = result
            .get("nextCursor")
            .and_then(Value::as_str)
            .filter(|value| !value.is_empty())
            .map(str::to_string);
        if cursor.is_none() {
            break;
        }
    }
    if cursor.is_some() {
        return Err(Error::provider(
            "Codex model availability unknown: model/list pagination exceeded its bound",
        ));
    }
    let selected = match model {
        Some(name) => models.iter().find(|entry| entry.name == name),
        None => models.iter().find(|entry| entry.is_default),
    };
    let Some(selected) = selected else {
        if model.is_none() {
            return Err(Error::provider(
                "Codex model availability unknown: model/list did not identify a default model",
            ));
        }
        let requested = model.unwrap_or("provider default");
        return Err(Error::provider(format!(
            "Codex provider rejected model '{requested}': it is not present in model/list metadata"
        )));
    };
    if let Some(effort) = effort {
        let Some(supported) = selected.supported_efforts.as_ref() else {
            return Err(Error::provider(format!(
                "Codex effort availability unknown for model '{}': model/list omitted supportedReasoningEfforts",
                selected.name
            )));
        };
        if !supported.iter().any(|candidate| candidate == effort) {
            return Err(Error::provider(format!(
                "Codex provider rejected effort '{effort}' for model '{}': supported efforts are {}",
                selected.name,
                if supported.is_empty() {
                    "none".to_string()
                } else {
                    supported.join(", ")
                }
            )));
        }
    }
    Ok(())
}

/// Provider command; `CADENCE_CODEX_COMMAND` overrides it (test/mock use).
fn codex_command(env: &ProviderEnv) -> Vec<String> {
    if let Some(cmd) = env.var("CADENCE_CODEX_COMMAND") {
        let parts: Vec<String> = cmd.split_whitespace().map(str::to_string).collect();
        if !parts.is_empty() {
            return parts;
        }
    }
    ["codex", "app-server", "--listen", "stdio://"]
        .iter()
        .map(|s| s.to_string())
        .collect()
}

/// Command prefix for the WebSocket app-server; `--listen <url>` is
/// appended by the transport. `CADENCE_CODEX_WS_COMMAND` overrides it.
fn codex_ws_command(env: &ProviderEnv) -> Vec<String> {
    if let Some(cmd) = env.var("CADENCE_CODEX_WS_COMMAND") {
        let parts: Vec<String> = cmd.split_whitespace().map(str::to_string).collect();
        if !parts.is_empty() {
            return parts;
        }
    }
    ["codex", "app-server"]
        .iter()
        .map(|s| s.to_string())
        .collect()
}

/// The provider's own sandbox entry point. The override is for isolated
/// provider fixtures, like the app-server command overrides above.
fn codex_sandbox_command(env: &ProviderEnv) -> Vec<String> {
    if let Some(cmd) = env.var("CADENCE_CODEX_SANDBOX_COMMAND") {
        let parts: Vec<String> = cmd.split_whitespace().map(str::to_string).collect();
        if !parts.is_empty() {
            return parts;
        }
    }
    vec!["codex".to_string()]
}

fn sandbox_probe(command: &[String], cwd: &str, sandbox: &str) -> Result<()> {
    // Validation also happens before the app-server thread request. A corrupt
    // row must not turn into a broader `codex sandbox` default here.
    registry::codex_sandbox(sandbox)?;
    let mut probe = Command::new(&command[0]);
    // `codex sandbox -C` requires a named permission profile in Codex
    // 0.157.1. Set the child's cwd directly: this exercises the same
    // workspace without requiring a separate profile or widening policy.
    probe.current_dir(cwd);
    probe.args(&command[1..]);
    probe.args([
        "sandbox",
        "-c",
        &format!("sandbox_mode=\"{sandbox}\""),
        "--",
    ]);
    let file = if sandbox == "workspace-write" {
        let file = tempfile::NamedTempFile::new_in(cwd).map_err(|error| {
            Error::provider(format!("Codex workspace-write readiness file: {error}"))
        })?;
        probe.args([
            "/bin/sh",
            "-c",
            "printf cadence > \"$1\" && test \"$(cat \"$1\")\" = cadence",
            "--",
        ]);
        probe.arg(file.path());
        Some(file)
    } else {
        probe.arg("/bin/true");
        None
    };
    let result = crate::proc::run_bounded_limited(
        &mut probe,
        SANDBOX_PROBE_DEADLINE,
        SANDBOX_PROBE_OUTPUT_LIMIT,
    );
    drop(file);
    let (output, bounds) = result.map_err(|error| {
        Error::provider(format!(
            "Codex sandbox readiness failed ({sandbox}): {error}. Check the host's \
             confined sandbox prerequisites before assigning this worker \
             (Ubuntu 24.04: bwrap AppArmor user namespace profile)."
        ))
    })?;
    if !output.status.success() || bounds.stdout_exceeded || bounds.stderr_exceeded {
        let stderr = String::from_utf8_lossy(&output.stderr);
        let detail = stderr.trim().lines().next().unwrap_or("no error detail");
        return Err(Error::provider(format!(
            "Codex sandbox readiness failed ({sandbox}, exit {}): {detail}. \
             Check the host's confined sandbox prerequisites before assigning \
             this worker (Ubuntu 24.04: bwrap AppArmor user namespace profile).",
            output.status
        )));
    }
    Ok(())
}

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
mod tests {
    //! CAD-1015 adversarial seam tests for `steer_turn`. The transport
    //! is a real [`StdioAdapter`] over a scripted child that answers
    //! JSON-RPC by request id, so every test exercises the actual
    //! `request_bounded` wire path — a scripted refusal proves no
    //! steering frame was accepted, a scripted reply with the wrong or
    //! a missing `turnId` proves the adapter never claims `Queued`.
    use super::*;
    use std::io::Write;

    /// CAD-2239: every local transport hands its child the role's `gh`
    /// environment after its own scrub — the managed-WS child included. The
    /// child is `env`, so the assertion is on what the process really got.
    #[test]
    fn a_pinned_role_child_gets_the_role_gh_env_on_both_transports() {
        let dir = tempfile::TempDir::new().unwrap();
        let state = dir.path().join("state");
        let env = ProviderEnv::default();
        env.set("CADENCE_REVIEWER_GH_TOKEN", "synthetic-read-only");
        let role =
            super::super::reviewer_gh_env(&env, "reviewer", &state.join("agents/r")).unwrap();
        // The codex scrub plus the very names the role sets: the role
        // environment must win, so it is applied after the scrub.
        let mut scrub: Vec<&str> = scrub_names().to_vec();
        scrub.extend([
            "GH_TOKEN",
            "GITHUB_TOKEN",
            "GH_ENTERPRISE_TOKEN",
            "GITHUB_ENTERPRISE_TOKEN",
        ]);
        let dump = vec![
            "sh".to_string(),
            "-c".to_string(),
            "env >&2; echo END-OF-ENV >&2".to_string(),
            "sh".to_string(),
        ];
        let launch = |transport: Transport, log: PathBuf| {
            let _ = transport.launch(dir.path().to_str().unwrap(), &log, &role);
            // A stdio launch returns at spawn: wait for the child's end
            // marker, and fail loudly if it never comes.
            let started = Instant::now();
            loop {
                let text = std::fs::read_to_string(&log).unwrap_or_default();
                if text.contains("END-OF-ENV") {
                    transport.close();
                    return text;
                }
                assert!(
                    started.elapsed() < Duration::from_secs(10),
                    "the child never finished dumping its environment: {text}"
                );
                std::thread::sleep(Duration::from_millis(20));
            }
        };
        let stdio = launch(
            Transport::Stdio(StdioAdapter::new(
                &dump,
                EnvScrub::names(&scrub),
                Box::new(|_| {}),
                Box::new(|| {}),
            )),
            dir.path().join("stdio.log"),
        );
        let ws = launch(
            Transport::Ws(WsAdapter::new(
                &dump,
                &scrub,
                Box::new(|_| {}),
                Box::new(|| {}),
            )),
            dir.path().join("ws.log"),
        );
        for (name, log) in [("stdio", stdio), ("ws", ws)] {
            let lines: Vec<&str> = log.lines().collect();
            assert!(
                lines
                    .iter()
                    .any(|l| l.starts_with("GH_CONFIG_DIR=") && l.contains("gh-review")),
                "{name}: {log}"
            );
            assert!(
                lines.contains(&"GH_TOKEN=synthetic-read-only"),
                "{name}: {log}"
            );
            for empty in [
                "GITHUB_TOKEN=",
                "GH_ENTERPRISE_TOKEN=",
                "GITHUB_ENTERPRISE_TOKEN=",
            ] {
                assert!(lines.contains(&empty), "{name} missing {empty}: {log}");
            }
        }
    }

    #[test]
    fn steering_requires_the_verified_initialize_version() {
        for version in ["0.160.0", "0.161.0"] {
            assert!(verified_steering_runtime(
                &json!({"userAgent": format!("cadence-agent/{version} (Linux; x86_64)")})
            ));
        }
        for reply in [
            json!({}),
            json!({"userAgent": "cadence-agent/0.159.0"}),
            json!({"userAgent": "cadence-agent/0.160.0-dev"}),
            json!({"userAgent": "cadence-agent/0.161.0-dev"}),
            json!({"userAgent": "cadence-agent/0.161.1"}),
            json!({"userAgent": "cadence-agent/0.162.0"}),
            json!({"serverInfo": {"version": "0.160.0"}}),
        ] {
            assert!(!verified_steering_runtime(&reply), "{reply}");
        }
    }

    fn hooks() -> AdapterHooks {
        AdapterHooks {
            on_event: Box::new(|_, _| {}),
            on_request: Box::new(|_| {}),
        }
    }

    /// A JSON-RPC peer that replies to `turn/steer` per `reply` —
    /// `"ok"` echoes the request's `expectedTurnId` back as `turnId`,
    /// `"wrong"` returns a different turn id, `"missing"` omits it,
    /// `"error"` answers with a JSON-RPC error (the provider's refusal),
    /// anything else never responds (a steer that must time out).
    fn fake_server(reply: &str) -> (CodexAdapter, tempfile::TempDir) {
        let dir = tempfile::tempdir().unwrap();
        let log = dir.path().join("stderr.log");
        let script = dir.path().join("app_server.sh");
        let mut file = std::fs::File::create(&script).unwrap();
        write!(
            file,
            "#!/bin/sh\n\
             # One response per line; id is the first integer in the frame.\n\
             while IFS= read -r line; do\n\
             id=$(printf '%s' \"$line\" | sed -n 's/.*\"id\"[ ]*:[ ]*\\([0-9]*\\).*/\\1/p')\n\
             [ -z \"$id\" ] && continue\n\
             case {mode} in\n\
             ok) printf '{{\"id\":%s,\"result\":{{\"turnId\":\"%s\"}}}}\\n' \"$id\" $(printf '%s' \"$line\" | sed -n 's/.*\"expectedTurnId\"[ ]*:[ ]*\"\\([^\"]*\\)\".*/\\1/p');;\n\
             wrong) printf '{{\"id\":%s,\"result\":{{\"turnId\":\"turn-other\"}}}}\\n' \"$id\";;\n\
             missing) printf '{{\"id\":%s,\"result\":{{}}}}\\n' \"$id\";;\n\
             error) printf '{{\"id\":%s,\"error\":{{\"code\":-32000,\"message\":\"active turn mismatch\"}}}}\\n' \"$id\";;\n\
             *) :;;\n\
             esac\n\
             done\n",
            mode = reply
        )
        .unwrap();
        drop(file);
        let mut perms = std::fs::metadata(&script).unwrap().permissions();
        {
            use std::os::unix::fs::PermissionsExt;
            perms.set_mode(0o700);
        }
        std::fs::set_permissions(&script, perms).unwrap();
        let shared = shared_state(hooks());
        // This seam simulates an already-verified initialize handshake.
        shared.native_ready.store(true, Ordering::SeqCst);
        let adapter = CodexAdapter {
            transport: Transport::Stdio(StdioAdapter::new(
                &[script.to_str().unwrap().to_string()],
                EnvScrub::names(&[]),
                Box::new(|_| {}),
                Box::new(|| {}),
            )),
            shared,
            log_path: log.clone(),
            sandbox_command: vec![],
            env: ProviderEnv::default(),
            state_dir: adapter_state_dir(&log),
        };
        // Launch the peer by hand — `open` is a full provider
        // handshake; the steer seam needs only the transport.
        if let Transport::Stdio(a) = &adapter.transport {
            a.launch(
                "/tmp",
                &adapter.log_path,
                &[],
                &super::super::reviewer_gh_env(
                    &ProviderEnv::default(),
                    "worker",
                    &dir.path().join("a"),
                )
                .unwrap(),
            )
            .unwrap();
        }
        (adapter, dir)
    }

    fn open_thread(adapter: &CodexAdapter, thread: &str, turn: &str) {
        *adapter.shared.thread_id.lock().unwrap() = Some(thread.to_string());
        *adapter.shared.active_turn.lock().unwrap() = Some(turn.to_string());
    }

    /// The guard runs before the wire: a steer at a turn that is not
    /// `active_turn` is `NotRunning` and sends nothing — a stale id can
    /// never leak into a successor run.
    #[test]
    fn steer_wrong_turn_is_not_running_before_wire() {
        let (adapter, _dir) = fake_server("ok");
        open_thread(&adapter, "thread-1", "turn-live");
        let outcome = adapter
            .steer_turn("turn-stale", "steer text", "msg-1")
            .unwrap();
        assert_eq!(outcome, SteerOutcome::NotRunning);
        // No `active_turn` at all is the same answer: nothing in flight
        // means the target cannot be running.
        *adapter.shared.active_turn.lock().unwrap() = None;
        let outcome = adapter
            .steer_turn("turn-live", "steer text", "msg-2")
            .unwrap();
        assert_eq!(outcome, SteerOutcome::NotRunning);
        adapter.transport.close();
    }

    /// `active_turn` names the target but the thread is not open: a
    /// provider error before the wire — a steer never targets a
    /// thread-less endpoint.
    #[test]
    fn steer_without_thread_is_provider_error() {
        let (adapter, _dir) = fake_server("ok");
        *adapter.shared.active_turn.lock().unwrap() = Some("turn-1".to_string());
        let error = adapter.steer_turn("turn-1", "text", "msg").unwrap_err();
        assert!(matches!(error, Error::Provider(_)), "{error:?}");
        adapter.transport.close();
    }

    /// The provider accepted exactly this turn: `Queued` is the reply's
    /// `turnId` matching `expectedTurnId`, nothing else.
    #[test]
    fn steer_accepted_is_queued() {
        let (adapter, _dir) = fake_server("ok");
        open_thread(&adapter, "thread-1", "turn-1");
        let outcome = adapter.steer_turn("turn-1", "amendment", "msg-1").unwrap();
        assert_eq!(outcome, SteerOutcome::Queued);
        adapter.transport.close();
    }

    /// A reply that names another turn acknowledged the request but
    /// proves nothing — the outcome is `unknown`, never `Queued`.
    #[test]
    fn steer_reply_for_other_turn_is_unknown() {
        let (adapter, _dir) = fake_server("wrong");
        open_thread(&adapter, "thread-1", "turn-1");
        let error = adapter
            .steer_turn("turn-1", "amendment", "msg-1")
            .unwrap_err();
        assert!(matches!(error, Error::OutcomeUnknown(_)), "{error:?}");
        adapter.transport.close();
    }

    /// A reply with no `turnId` leaves delivery uncertain — the input
    /// may have been accepted; the caller sees `unknown`, not success.
    #[test]
    fn steer_reply_without_turn_id_is_unknown() {
        let (adapter, _dir) = fake_server("missing");
        open_thread(&adapter, "thread-1", "turn-1");
        let error = adapter
            .steer_turn("turn-1", "amendment", "msg-1")
            .unwrap_err();
        assert!(matches!(error, Error::OutcomeUnknown(_)), "{error:?}");
        adapter.transport.close();
    }

    /// The provider's exact-turn refusal (stale or non-steerable
    /// `expectedTurnId`) surfaces as its own error — never `Queued`,
    /// never a `turn/start` fallback.
    #[test]
    fn steer_provider_refusal_is_provider_error() {
        let (adapter, _dir) = fake_server("error");
        open_thread(&adapter, "thread-1", "turn-stale");
        let error = adapter
            .steer_turn("turn-stale", "amendment", "msg-1")
            .unwrap_err();
        assert!(matches!(error, Error::Provider(_)), "{error:?}");
        adapter.transport.close();
    }

    /// No `steer_turn` frame leaves before the active-turn guard. A
    /// peer that would time out any request still gets `NotRunning`.
    #[test]
    fn steer_silent_peer_with_wrong_turn_is_not_running() {
        let (adapter, _dir) = fake_server("silent");
        open_thread(&adapter, "thread-1", "turn-live");
        let outcome = adapter.steer_turn("turn-stale", "text", "msg").unwrap();
        assert_eq!(outcome, SteerOutcome::NotRunning);
        adapter.transport.close();
    }

    #[test]
    fn agent_mcp_config_enables_all_static_private_app_tools_and_excludes_owner_tools() {
        let agent = Agent {
            alias: "updater".into(),
            uid: "uid-updater".into(),
            provider: "codex".into(),
            endpoint_kind: "exec".into(),
            role: "developer".into(),
            team_role: None,
            cwd: "/tmp".into(),
            sandbox: "workspace-write".into(),
            instructions: None,
            thread_id: None,
            session_id: None,
            model: None,
            effort: None,
            pid: None,
            pid_start: None,
            endpoint: None,
            params: None,
            model_selection: None,
            quota: None,
            generation: None,
            state: "idle".into(),
            enabled: true,
            gc_keep: false,
            archived_at: None,
            archived_by: None,
            archive_reason: None,
            lifecycle_rev: 0,
            error: None,
            created: 0.0,
            updated: 0.0,
        };
        let dir = tempfile::tempdir().unwrap();
        let logs = dir.path().join("logs");
        std::fs::create_dir_all(&logs).unwrap();
        let log_path = logs.join("stderr.log");
        let config = agent_mcp_config(&ProviderEnv::default(), &agent, &log_path).unwrap();
        let enabled: Vec<&str> = config["enabled_tools"]
            .as_array()
            .unwrap()
            .iter()
            .filter_map(Value::as_str)
            .collect();
        for required in crate::mcp_agent::static_tool_names() {
            assert!(
                enabled.contains(required),
                "missing static tool {required} in {enabled:?}"
            );
            assert_eq!(
                config["tools"][*required]["approval_mode"].as_str(),
                Some("approve"),
                "expected approve mode for {required}"
            );
        }
        assert!(enabled.contains(&"private_app_prepare"));
        assert!(enabled.contains(&"private_app_status"));
        assert!(enabled.contains(&"private_app_apply"));
        assert!(enabled.contains(&"private_app_reconcile"));
        assert!(!enabled.contains(&"private_app_review_authorize"));
        assert!(!enabled.contains(&"private_app_update_policy"));
    }

    #[test]
    fn agent_mcp_config_pins_reviewer_auth_and_gh_env() {
        let dir = tempfile::tempdir().unwrap();
        let logs = dir.path().join("logs");
        std::fs::create_dir_all(&logs).unwrap();
        let log_path = logs.join("stderr.log");
        let agent = Agent {
            alias: "codex-rev".into(),
            uid: "uid-codex-rev".into(),
            provider: "codex".into(),
            endpoint_kind: "exec".into(),
            role: "reviewer".into(),
            team_role: None,
            cwd: "/tmp".into(),
            sandbox: "read-only".into(),
            instructions: None,
            thread_id: None,
            session_id: None,
            model: None,
            effort: None,
            pid: None,
            pid_start: None,
            endpoint: None,
            params: None,
            model_selection: None,
            quota: None,
            generation: None,
            state: "idle".into(),
            enabled: true,
            gc_keep: false,
            archived_at: None,
            archived_by: None,
            archive_reason: None,
            lifecycle_rev: 0,
            error: None,
            created: 0.0,
            updated: 0.0,
        };
        let config = agent_mcp_config(&ProviderEnv::default(), &agent, &log_path).unwrap();
        let auth_dir = config["env"]["CADENCE_AUTH_DIR"].as_str().unwrap();
        let gh_dir = config["env"]["GH_CONFIG_DIR"].as_str().unwrap();
        assert!(auth_dir.ends_with("agents/codex-rev/empty-auth"));
        assert!(gh_dir.ends_with("agents/codex-rev/gh-review"));
        assert_eq!(config["env"]["GH_TOKEN"].as_str(), Some(""));
    }
}
