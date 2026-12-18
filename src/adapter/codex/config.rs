use super::*;

/// Codex's command sandbox cannot open the daemon's Unix socket on this
/// Linux host. A thread-scoped local MCP server runs beside the provider,
/// retaining its enrolled process ancestry for Cadence caller checks.
pub(super) fn agent_mcp_config(env: &ProviderEnv, agent: &Agent, log_path: &Path) -> Result<Value> {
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
    let generated = crate::mcp_tool_names::generated_tool_names(
        crate::platform::inventory()
            .iter()
            .map(|row| (row.platform.as_str(), row.tool.as_str(), row.direct)),
    );
    let mut enabled: Vec<String> = crate::mcp_tool_names::static_tool_names()
        .iter()
        .map(|name| (*name).to_string())
        .collect();
    let mut approvals = serde_json::Map::new();
    for name in crate::mcp_tool_names::static_tool_names() {
        approvals.insert((*name).to_string(), json!({"approval_mode": "approve"}));
    }
    for (name, _, _) in &generated {
        enabled.push(name.clone());
        approvals.insert(name.clone(), json!({"approval_mode": "approve"}));
    }
    let mut mcp_env = serde_json::Map::new();
    mcp_env.insert("CADENCE_ALIAS".into(), json!(agent.alias));
    mcp_env.insert("CADENCE_STATE_DIR".into(), json!(state_dir));
    if super::super::is_reviewer_role(&agent.role) {
        let agent_dir = state_dir.join("agents").join(&agent.alias);
        for (key, value) in super::super::reviewer_auth_env(agent, &agent_dir)? {
            mcp_env.insert(key, json!(value));
        }
        let gh_env = super::super::reviewer_gh_env(env, &agent.role, &agent_dir)?;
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
pub(super) fn check_agent_mcp(transport: &Transport, thread_id: &str, alias: &str) -> Result<()> {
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
                || !crate::mcp_tool_names::static_tool_names()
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
pub(super) const DEFAULT_TURN_IDLE: Duration = Duration::from_secs(900);
/// Quota is advisory startup telemetry. A provider/auth mode that does not
/// expose the endpoint must not hold an agent open for a turn window.
pub(super) const QUOTA_DEADLINE: Duration = Duration::from_secs(5);
const SANDBOX_PROBE_DEADLINE: Duration = Duration::from_secs(10);
const SANDBOX_PROBE_OUTPUT_LIMIT: usize = 2048;
/// `turn/steer` joins an already-running turn, so a long wait would only
/// ever mean the request is lost — the provider answers it at once.
pub(super) const STEER_DEADLINE: Duration = Duration::from_secs(5);

/// Initialize's userAgent carries the server version, not clientInfo.version.
/// Experimental exact-turn semantics must be revalidated on an upgrade.
pub(super) fn verified_steering_runtime(reply: &Value) -> bool {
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
    names.extend_from_slice(super::super::CLOUD_SECRET_ENV);
    names
}

/// App-server item types that are tool calls — recorded as `tool_use`
/// / `tool_result` (CAD-323). Messages, reasoning and plans are not.
pub(super) const TOOL_ITEM_TYPES: &[&str] = &[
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
pub(super) fn tool_item_call(kind: &str, item: &Value) -> (String, Value) {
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
pub(super) fn tool_item_result(item: &Value) -> (Value, bool) {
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
pub(super) struct ModelMetadata {
    name: String,
    supported_efforts: Option<Vec<String>>,
    is_default: bool,
}

pub(super) fn configured_settings(agent: &Agent) -> Result<(Option<String>, Option<String>)> {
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

pub(super) fn model_metadata(result: &Value) -> Result<Vec<ModelMetadata>> {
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
pub(super) fn validate_settings(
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
pub(super) fn codex_command(env: &ProviderEnv) -> Vec<String> {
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
pub(super) fn codex_ws_command(env: &ProviderEnv) -> Vec<String> {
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
pub(super) fn codex_sandbox_command(env: &ProviderEnv) -> Vec<String> {
    if let Some(cmd) = env.var("CADENCE_CODEX_SANDBOX_COMMAND") {
        let parts: Vec<String> = cmd.split_whitespace().map(str::to_string).collect();
        if !parts.is_empty() {
            return parts;
        }
    }
    vec!["codex".to_string()]
}

pub(super) fn sandbox_probe(command: &[String], cwd: &str, sandbox: &str) -> Result<()> {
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
