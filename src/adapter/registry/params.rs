use super::*;

/// `agent set` patch validation — the live-mutable allowlist is explicit:
/// arbitrary keys like `upstream` or `session` would silently rewire
/// routing and session binding, so they are rejected rather than merged.
/// Error text is the historical wording, verbatim.
pub fn validate_live_param(provider: &str, kind: &str, key: &str, value: &Value) -> Result<()> {
    match key {
        "auto_ready" => {
            if !screen_probe(provider, kind) {
                return Err(Error::rejected(
                    "'auto_ready' only applies to pty endpoints — \
                     a screen probe exists only there",
                ));
            }
            if !(value.is_null() || value.as_str() == Some("verified")) {
                return Err(Error::rejected(
                    "'auto_ready' accepts \"verified\" or a bare key \
                     (removal) — no other value is implemented",
                ));
            }
            Ok(())
        }
        "stall_secs" => {
            if !has_actor(provider, kind) {
                return Err(Error::rejected(
                    "'stall_secs' only applies to endpoints with an actor — \
                     there is no turn to watch without one",
                ));
            }
            if !check_stall_secs(value) {
                return Err(Error::rejected(
                    "'stall_secs' must be a non-negative integer (0 \
                     disables stall detection) or a bare key removal",
                ));
            }
            Ok(())
        }
        "silent_end_secs" => {
            if !screen_probe(provider, kind) {
                return Err(Error::rejected(
                    "'silent_end_secs' only applies to pty endpoints — \
                     idle-pane detection needs a screen probe",
                ));
            }
            if !check_stall_secs(value) {
                return Err(Error::rejected(
                    "'silent_end_secs' must be a non-negative integer (0 \
                     disables silent-end detection) or a bare key removal",
                ));
            }
            Ok(())
        }
        "report_timeout_secs" => check_report_timeout(provider, kind, value),
        "delivery_watch_secs" => {
            if !screen_probe(provider, kind) {
                return Err(Error::rejected(
                    "'delivery_watch_secs' only applies to pty endpoints — \
                     the watchdog needs a screen probe",
                ));
            }
            if !check_stall_secs(value) {
                return Err(Error::rejected(
                    "'delivery_watch_secs' must be a non-negative integer (0 \
                     disables the delivery watchdog) or a bare key removal",
                ));
            }
            Ok(())
        }
        // CAD-251: unconsumed-inbox warning thresholds.
        "inbox_warn_unread" | "inbox_warn_idle_secs" => {
            if has_actor(provider, kind) {
                return Err(Error::rejected(format!(
                    "'{key}' only applies to inbox endpoints — a live \
                     endpoint consumes its own queue"
                )));
            }
            if !check_stall_secs(value) {
                return Err(Error::rejected(format!(
                    "'{key}' must be a non-negative integer or a bare key \
                     removal (back to the default)"
                )));
            }
            Ok(())
        }
        // CAD-96: idle auto-stop opt-out and per-agent bound.
        "auto_stop" | "auto_stop_idle_secs" => {
            if !has_actor(provider, kind) {
                return Err(Error::rejected(format!(
                    "'{key}' only applies to endpoints with an actor — an \
                     inbox has no process to stop"
                )));
            }
            let ok = if key == "auto_stop" {
                value.is_null() || value.as_str() == Some("off")
            } else {
                check_stall_secs(value)
            };
            if !ok {
                return Err(Error::rejected(if key == "auto_stop" {
                    "'auto_stop' accepts \"off\" (opt this agent out of idle \
                     auto-stop) or a bare key removal (back to the default)"
                } else {
                    "'auto_stop_idle_secs' must be a non-negative integer (0 \
                     turns auto-stop off for this agent) or a bare key removal"
                }));
            }
            Ok(())
        }
        other => Err(Error::rejected(format!(
            "'{other}' is not live-settable — allowed keys: auto_ready \
             (pty only), stall_secs, silent_end_secs (pty only), \
             auto_stop=off, auto_stop_idle_secs, \
             report_timeout_secs (pty only), delivery_watch_secs (pty only), \
             inbox_warn_unread, \
             inbox_warn_idle_secs (inbox only). Recreate the agent to \
             change wiring params like upstream \
             or session"
        ))),
    }
}

/// The Claude CLI's `--effort` levels.
pub const CLAUDE_EFFORTS: &[&str] = &["low", "medium", "high", "xhigh", "max"];

/// Reject an effort level the Claude CLI does not accept — the launch
/// verbs, `agent_register` and `agent set --next-launch` share this.
pub fn claude_effort(level: &str) -> Result<()> {
    if CLAUDE_EFFORTS.contains(&level) {
        Ok(())
    } else {
        Err(Error::rejected(format!(
            "unknown claude effort '{level}' — expected one of: {}",
            CLAUDE_EFFORTS.join(", ")
        )))
    }
}

/// Pi's `set_thinking_level` levels (rpc.md). `xhigh`/`max` apply only
/// to models that expose them — launch-time validation is on the name;
/// the adapter verifies what stuck through `get_state`.
pub const PI_EFFORTS: &[&str] = &["off", "minimal", "low", "medium", "high", "xhigh", "max"];

/// Reject an effort level Pi's RPC surface does not name.
pub fn pi_effort(level: &str) -> Result<()> {
    if PI_EFFORTS.contains(&level) {
        Ok(())
    } else {
        Err(Error::rejected(format!(
            "unknown pi effort '{level}' — expected one of: {}",
            PI_EFFORTS.join(", ")
        )))
    }
}

/// The Agy CLI's `--mode` levels.
pub const AGY_PERMISSION_MODES: &[&str] = &["auto", "accept-edits", "plan"];

/// Reject an Agy permission mode outside the three-value vocabulary.
pub fn agy_permission_mode(mode: &str) -> Result<()> {
    if AGY_PERMISSION_MODES.contains(&mode) {
        Ok(())
    } else {
        Err(Error::rejected(format!(
            "unknown agy permission mode '{mode}' — expected one of: {}",
            AGY_PERMISSION_MODES.join(", ")
        )))
    }
}

/// The Agy CLI's `--effort` levels.
pub const AGY_EFFORTS: &[&str] = &["low", "medium", "high", "xhigh", "max"];

/// Reject an effort level the Agy CLI does not accept.
pub fn agy_effort(level: &str) -> Result<()> {
    if AGY_EFFORTS.contains(&level) {
        Ok(())
    } else {
        Err(Error::rejected(format!(
            "unknown agy effort '{level}' — expected one of: {}",
            AGY_EFFORTS.join(", ")
        )))
    }
}

/// Launch params `agent set --next-launch` may change: stored for the
/// next open, never pushed to the live process.
pub(super) const NEXT_LAUNCH_PARAMS: &[&str] = &["model", "effort", "approval_policy", "confine"];

/// Who may change an agent param through `agent set` (CAD-149) — see
/// [`param_class`]. Every key a spec lists in `launch_params` or
/// `live_settable_params` is classified explicitly (a registry test
/// holds that), so a new param forces the decision.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ParamClass {
    /// Which model runs and how hard it thinks — the agent itself may
    /// change these; they grant nothing.
    SelfService,
    /// Widens what the agent may do unattended: approvals, permission
    /// modes, tool allowlists, secrets, spend. Only the operator or the
    /// agent's own PM.
    TrustBearing,
    /// Oversight, delivery and wiring (watchdogs, auto-stop, readiness,
    /// routing). Not a grant, but a peer — or the agent on itself — must
    /// not switch off what watches it: only the operator or its PM.
    Posture,
}

/// The only params an agent may set on itself.
pub const SELF_SERVICE_PARAMS: &[&str] = &["model", "effort"];

/// Params that widen what an agent may do unattended — enumerated from
/// every spec's `launch_params`.
pub const TRUST_BEARING_PARAMS: &[&str] = &[
    "approval_policy",
    "sandbox",
    "permission_mode",
    "settings",
    "bypass",
    "bypass_approval",
    "allowed_tools",
    "skills",
    "disabled_tools",
    "broker_approvals",
    "permission_timeout_secs",
    "secret_ids",
    "max_acu_limit",
    "repos",
    "devin_mode",
    "playbook_id",
    "knowledge_ids",
];

/// Oversight, delivery and wiring params.
pub const POSTURE_PARAMS: &[&str] = &[
    "auto_ready",
    "auto_stop",
    "auto_stop_idle_secs",
    "stall_secs",
    "silent_end_secs",
    "report_timeout_secs",
    "delivery_watch_secs",
    "turn_idle_secs",
    "turn_max_secs",
    "inbox_warn_unread",
    "inbox_warn_idle_secs",
    "session",
    "upstream",
    "agents_md",
    "platform",
    "tags",
    "attachment_urls",
    // CAD-556: opting a pi worker out of its Landlock policy widens
    // what it can touch — an agent must never shed that itself.
    "confine",
];

/// The class of one param key. A key no list names is trust-bearing —
/// fail closed, never self-service by omission.
pub fn param_class(key: &str) -> ParamClass {
    if SELF_SERVICE_PARAMS.contains(&key) && !TRUST_BEARING_PARAMS.contains(&key) {
        ParamClass::SelfService
    } else if POSTURE_PARAMS.contains(&key) && !TRUST_BEARING_PARAMS.contains(&key) {
        ParamClass::Posture
    } else {
        ParamClass::TrustBearing
    }
}

/// Validate one `agent set --next-launch` key: `model`/`effort` only,
/// and only where the endpoint launches with that param. A null value
/// (bare key) clears it back to the provider default.
pub fn validate_next_launch_param(
    provider: &str,
    kind: &str,
    key: &str,
    value: &Value,
) -> Result<()> {
    let launches = spec(provider, kind)
        .map(|s| s.launch_params.contains(&key))
        .unwrap_or(false);
    if !NEXT_LAUNCH_PARAMS.contains(&key) || !launches {
        return Err(Error::rejected(format!(
            "'{key}' cannot be set for the next launch of a {provider}/{kind} \
             agent — --next-launch takes the launch params an endpoint \
             declares (agy: model, effort; claude: model, effort; cursor: model; \
             codex: model, effort, approval_policy). Recreate the agent to \
             change wiring params like upstream or session"
        )));
    }
    match (key, value) {
        (_, Value::Null) => Ok(()),
        ("effort", Value::String(level)) if provider == "claude" => claude_effort(level),
        ("effort", Value::String(level)) if provider == "codex" => codex_effort(level),
        ("effort", Value::String(level)) if provider == "agy" => agy_effort(level),
        ("effort", Value::String(level)) if pi_family_managed(provider, kind) => pi_effort(level),
        ("approval_policy", Value::String(policy)) => codex_approval_policy(policy),
        ("confine", Value::Bool(_)) => Ok(()),
        ("model", Value::String(m)) if !m.trim().is_empty() => Ok(()),
        _ => Err(Error::rejected(format!(
            "'{key}' needs a non-empty string value (or bool for confine), \
             or a bare key to clear it"
        ))),
    }
}

/// Reject a Devin permission mode outside the four-value vocabulary —
/// the launch verbs and `agent_register` share this check, and the
/// error always names every accepted value.
pub fn devin_permission_mode(mode: &str) -> Result<()> {
    if DEVIN_PERMISSION_MODES.contains(&mode) {
        Ok(())
    } else {
        Err(Error::rejected(format!(
            "unknown devin permission mode '{mode}' — expected one of: {}",
            DEVIN_PERMISSION_MODES.join(", ")
        )))
    }
}

/// The Codex app-server's `approvalPolicy` vocabulary for
/// `thread/start`/`thread/resume` — `never` is the cadence worker
/// posture: no approval round-trips to stall an unattended turn on.
pub const CODEX_APPROVAL_POLICIES: &[&str] = &["never", "on-request", "on-failure", "untrusted"];

/// The policy a codex open sends when none is stored.
pub const CODEX_DEFAULT_APPROVAL_POLICY: &str = "never";

/// The Codex `sandbox` values cadence sends on `thread/start` /
/// `thread/resume`. Codex also knows `danger-full-access`; cadence never
/// sends it.
pub const CODEX_SANDBOXES: &[&str] = &["read-only", "workspace-write"];

/// The Codex app-server effort vocabulary. The model metadata queried at
/// open time is authoritative for the pair: for example, Luna supports
/// `max` but does not advertise `ultra`, while Astra does.
pub const CODEX_EFFORTS: &[&str] = &["low", "medium", "high", "xhigh", "max", "ultra"];

/// Reject an effort level outside the Codex app-server vocabulary. Whether
/// a particular model supports that level is checked against `model/list`
/// when the endpoint opens.
pub fn codex_effort(level: &str) -> Result<()> {
    if CODEX_EFFORTS.contains(&level) {
        Ok(())
    } else {
        Err(Error::rejected(format!(
            "unknown codex effort '{level}' — expected one of: {}",
            CODEX_EFFORTS.join(", ")
        )))
    }
}

/// Reject a Codex approval policy outside the four-value vocabulary —
/// `agent_register`, `agent set --next-launch` and the adapter's open
/// share this check, and the error always names every accepted value.
pub fn codex_approval_policy(policy: &str) -> Result<()> {
    if CODEX_APPROVAL_POLICIES.contains(&policy) {
        Ok(())
    } else {
        Err(Error::rejected(format!(
            "unknown codex approval_policy '{policy}' — expected one of: {}",
            CODEX_APPROVAL_POLICIES.join(", ")
        )))
    }
}

/// Reject a Codex sandbox outside [`CODEX_SANDBOXES`] — the adapter's
/// open runs it on the stored value, and the error names the refused
/// value and every accepted one.
pub fn codex_sandbox(sandbox: &str) -> Result<()> {
    if CODEX_SANDBOXES.contains(&sandbox) {
        Ok(())
    } else {
        Err(Error::rejected(format!(
            "unknown codex sandbox '{sandbox}' — expected one of: {}",
            CODEX_SANDBOXES.join(", ")
        )))
    }
}

/// Reject a Cursor permission mode outside its two-value vocabulary —
/// each accepted value maps to one `cursor-agent` flag.
pub fn cursor_permission_mode(mode: &str) -> Result<()> {
    if CURSOR_PERMISSION_MODES.contains(&mode) {
        Ok(())
    } else {
        Err(Error::rejected(format!(
            "unknown cursor permission mode '{mode}' — expected one of: {}",
            CURSOR_PERMISSION_MODES.join(", ")
        )))
    }
}

/// `stall_secs` accepts an unsigned integer, a digit string (`agent
/// set` values arrive as strings), or null — shared by the launch and
/// live-set checks so both reject the same values.
fn check_stall_secs(value: &Value) -> bool {
    value.is_null()
        || value.as_u64().is_some()
        || value.as_str().is_some_and(|s| s.parse::<u64>().is_ok())
}

/// CAD-250: `report_timeout_secs` bounds a delivered pty turn's wait on
/// its explicit report — only a pasted turn owes one.
fn check_report_timeout(provider: &str, kind: &str, value: &Value) -> Result<()> {
    if !screen_probe(provider, kind) {
        return Err(Error::rejected(
            "'report_timeout_secs' only applies to pty endpoints — only a \
             pasted turn waits on an explicit report",
        ));
    }
    if !check_stall_secs(value) {
        return Err(Error::rejected(
            "'report_timeout_secs' must be a non-negative integer (0 \
             disables the report bound) or a bare key removal",
        ));
    }
    Ok(())
}

fn owner_repo(repo: &str) -> bool {
    let Some((owner, name)) = repo.split_once('/') else {
        return false;
    };
    !owner.is_empty()
        && !name.is_empty()
        && !name.contains('/')
        && !owner.contains(char::is_whitespace)
        && !name.contains(char::is_whitespace)
}

fn cloud_string_list(key: &str, value: &Value, repos: bool) -> Result<()> {
    if value.is_null() {
        return Ok(());
    }
    let items: Vec<&str> = match value {
        Value::String(text) => vec![text.as_str()],
        Value::Array(items) => {
            let mut out = Vec::with_capacity(items.len());
            for item in items {
                let Some(text) = item.as_str().filter(|text| !text.is_empty()) else {
                    return Err(Error::rejected(format!(
                        "'{key}' entries must be non-empty strings"
                    )));
                };
                out.push(text);
            }
            out
        }
        _ => {
            return Err(Error::rejected(format!(
                "'{key}' must be a string or an array of strings"
            )))
        }
    };
    if items.iter().any(|text| text.is_empty()) {
        return Err(Error::rejected(format!(
            "'{key}' entries must be non-empty strings"
        )));
    }
    if repos {
        for repo in items {
            if !owner_repo(repo) {
                return Err(Error::rejected(format!(
                    "repos entries must be owner/name, got '{repo}'"
                )));
            }
        }
    }
    Ok(())
}

fn cloud_string(key: &str, value: &Value) -> Result<()> {
    if value.is_null() {
        return Ok(());
    }
    match value.as_str() {
        Some(text) if !text.trim().is_empty() => Ok(()),
        _ => Err(Error::rejected(format!(
            "'{key}' must be a non-empty string, or null to clear it"
        ))),
    }
}

fn positive_acu(value: &Value) -> bool {
    if value.is_null() {
        return true;
    }
    if let Some(n) = value.as_u64() {
        return n > 0;
    }
    value
        .as_str()
        .and_then(|text| text.parse::<u64>().ok())
        .is_some_and(|n| n > 0)
}

fn validate_devin_cloud(params: &Value) -> Result<()> {
    let Some(obj) = params.as_object() else {
        return Err(Error::rejected(
            "devin cloud launch params must be a JSON object",
        ));
    };
    for key in obj.keys() {
        if !DEVIN_CLOUD_PARAMS.contains(&key.as_str()) {
            return Err(Error::rejected(format!(
                "unknown devin cloud launch param '{key}'"
            )));
        }
    }
    if let Some(value) = obj.get("repos") {
        cloud_string_list("repos", value, true)?;
    }
    for key in ["knowledge_ids", "secret_ids", "attachment_urls", "tags"] {
        if let Some(value) = obj.get(key) {
            cloud_string_list(key, value, false)?;
        }
    }
    if let Some(value) = obj.get("devin_mode") {
        if !value.is_null() {
            match value.as_str() {
                Some(mode) if DEVIN_CLOUD_MODES.contains(&mode) => {}
                Some(mode) => {
                    return Err(Error::rejected(format!(
                        "unknown devin_mode '{mode}' — expected one of: {}",
                        DEVIN_CLOUD_MODES.join(", ")
                    )))
                }
                None => {
                    return Err(Error::rejected(format!(
                        "devin_mode must be a string, one of: {}",
                        DEVIN_CLOUD_MODES.join(", ")
                    )))
                }
            }
        }
    }
    if let Some(value) = obj.get("max_acu_limit") {
        if !positive_acu(value) {
            return Err(Error::rejected(
                "'max_acu_limit' must be a positive integer, or null to clear it",
            ));
        }
    }
    for key in ["playbook_id", "platform", "upstream"] {
        if let Some(value) = obj.get(key) {
            cloud_string(key, value)?;
        }
    }
    if let Some(value) = obj.get("session") {
        if !value.is_null() {
            match value.as_str() {
                Some(id) if super::super::cloud::valid_session_id(id) => {}
                Some(id) => {
                    return Err(Error::rejected(format!(
                        "devin cloud session id must look like 'devin-…' or 32 hex, got '{id}'"
                    )))
                }
                None => {
                    return Err(Error::rejected(
                        "devin cloud session must be a string, or null to clear it",
                    ))
                }
            }
        }
    }
    for key in ["bypass_approval", "agents_md"] {
        if let Some(value) = obj.get(key) {
            if !(value.is_null() || value.is_boolean()) {
                return Err(Error::rejected(format!(
                    "'{key}' must be a boolean, or null to clear it"
                )));
            }
        }
    }
    Ok(())
}

/// Does this endpoint run the Pi adapter — and therefore its Landlock
/// confinement, its session handling and its Settings allowlist gate? The
/// capability decides, never the provider name, so a pi-compatible runtime
/// (pi, omp, and whatever joins them) inherits all three by construction.
pub fn pi_family_managed(provider: &str, kind: &str) -> bool {
    kind == "managed"
        && spec(provider, kind).is_ok_and(|spec| spec.capabilities.contains(&"managed_pi_rpc"))
}

/// Provider-level variant of [`pi_family_managed`]. The Settings allowlist
/// and confinement policy gate on the provider, so a stored row whose
/// kind is inconsistent with its provider must still fail closed rather
/// than skip the policy read.
pub fn pi_family_provider(provider: &str) -> bool {
    SPECS
        .iter()
        .any(|spec| spec.provider == provider && spec.capabilities.contains(&"managed_pi_rpc"))
}

/// Register-time validation for enumerated launch params. Params not
/// named here keep their historical pass-through (claude's modes are
/// provider-validated — its own CLI rejects bad values on spawn).
pub fn validate_launch_params(provider: &str, kind: &str, params: &Value) -> Result<()> {
    if let Some(v) = params.get("stall_secs") {
        if !has_actor(provider, kind) {
            return Err(Error::rejected(
                "'stall_secs' only applies to endpoints with an actor — \
                 there is no turn to watch without one",
            ));
        }
        if !check_stall_secs(v) {
            return Err(Error::rejected(
                "'stall_secs' must be a non-negative integer (0 disables \
                 stall detection) or a bare key removal",
            ));
        }
    }
    if let Some(v) = params.get("silent_end_secs") {
        if !screen_probe(provider, kind) {
            return Err(Error::rejected(
                "'silent_end_secs' only applies to pty endpoints — \
                 idle-pane detection needs a screen probe",
            ));
        }
        if !check_stall_secs(v) {
            return Err(Error::rejected(
                "'silent_end_secs' must be a non-negative integer (0 \
                 disables silent-end detection) or a bare key removal",
            ));
        }
    }
    if let Some(v) = params.get("report_timeout_secs") {
        check_report_timeout(provider, kind, v)?;
    }
    if let Some(v) = params.get("delivery_watch_secs") {
        if !screen_probe(provider, kind) {
            return Err(Error::rejected(
                "'delivery_watch_secs' only applies to pty endpoints — \
                 the watchdog needs a screen probe",
            ));
        }
        if !check_stall_secs(v) {
            return Err(Error::rejected(
                "'delivery_watch_secs' must be a non-negative integer (0 \
                 disables the delivery watchdog) or a bare key removal",
            ));
        }
    }
    if provider == "devin" && kind == "pty" {
        if let Some(v) = params.get("permission_mode") {
            match v.as_str() {
                Some(mode) => devin_permission_mode(mode)?,
                None => {
                    return Err(Error::rejected(format!(
                        "devin permission_mode must be a string, one of: {}",
                        DEVIN_PERMISSION_MODES.join(", ")
                    )))
                }
            }
        }
    }
    if provider == "codex" {
        if let Some(v) = params.get("model") {
            match v.as_str() {
                Some(model) if !model.trim().is_empty() => {}
                _ => return Err(Error::rejected("codex model must be a non-empty string")),
            }
        }
        if let Some(v) = params.get("effort") {
            match v.as_str() {
                Some(level) => codex_effort(level)?,
                None => {
                    return Err(Error::rejected(format!(
                        "codex effort must be a string, one of: {}",
                        CODEX_EFFORTS.join(", ")
                    )))
                }
            }
        }
        if let Some(v) = params.get("approval_policy") {
            match v.as_str() {
                Some(policy) => codex_approval_policy(policy)?,
                None => {
                    return Err(Error::rejected(format!(
                        "codex approval_policy must be a string, one of: {}",
                        CODEX_APPROVAL_POLICIES.join(", ")
                    )))
                }
            }
        }
    }
    if provider == "claude" {
        if let Some(v) = params.get("effort") {
            match v.as_str() {
                Some(level) => claude_effort(level)?,
                None => {
                    return Err(Error::rejected(format!(
                        "claude effort must be a string, one of: {}",
                        CLAUDE_EFFORTS.join(", ")
                    )))
                }
            }
        }
    }
    if provider == "agy" && kind == "managed" {
        if let Some(v) = params.get("model").filter(|v| !v.is_null()) {
            match v.as_str() {
                Some(model) if !model.trim().is_empty() => {}
                _ => return Err(Error::rejected("agy model must be a non-empty string")),
            }
        }
        if let Some(v) = params.get("effort").filter(|v| !v.is_null()) {
            match v.as_str() {
                Some(level) => agy_effort(level)?,
                None => {
                    return Err(Error::rejected(format!(
                        "agy effort must be a string, one of: {}",
                        AGY_EFFORTS.join(", ")
                    )))
                }
            }
        }
        if let Some(v) = params.get("permission_mode").filter(|v| !v.is_null()) {
            match v.as_str() {
                Some(mode) => agy_permission_mode(mode)?,
                None => {
                    return Err(Error::rejected(format!(
                        "agy permission_mode must be a string, one of: {}",
                        AGY_PERMISSION_MODES.join(", ")
                    )))
                }
            }
        }
        if let Some(v) = params.get("settings").filter(|v| !v.is_null()) {
            match v.as_str() {
                Some(settings) if !settings.trim().is_empty() => {}
                _ => return Err(Error::rejected("agy settings must be a non-empty string")),
            }
        }
        if let Some(v) = params.get("sandbox").filter(|v| !v.is_null()) {
            if !v.is_boolean() {
                return Err(Error::rejected("agy sandbox must be a boolean"));
            }
        }
    }
    if pi_family_managed(provider, kind) {
        if let Some(v) = params.get("model") {
            match v.as_str() {
                Some(model) if !model.trim().is_empty() => {}
                _ => {
                    return Err(Error::rejected(format!(
                        "{provider} model must be a non-empty string"
                    )))
                }
            }
        }
        if let Some(v) = params.get("effort") {
            match v.as_str() {
                Some(level) => pi_effort(level)?,
                None => {
                    return Err(Error::rejected(format!(
                        "{provider} effort must be a string, one of: {}",
                        PI_EFFORTS.join(", ")
                    )))
                }
            }
        }
    }
    // CAD-556: Landlock confinement is the Pi adapter's policy. Any managed
    // endpoint that runs that adapter (pi, omp) may ask for it; anywhere else
    // the flag would be silently meaningless, so it is refused, not dropped.
    if let Some(v) = params.get("confine") {
        if !pi_family_managed(provider, kind) {
            return Err(Error::rejected(
                "'confine' only applies to a managed Pi-family endpoint — \
                 the Pi adapter's Landlock policy is the only worker confinement today",
            ));
        }
        if !v.is_boolean() {
            return Err(Error::rejected(
                "'confine' must be a boolean (set by `join … pi --confine`)",
            ));
        }
    }
    if provider == "devin" && kind == "cloud" {
        validate_devin_cloud(params)?;
    }
    if provider == "cursor" && kind == "pty" {
        if let Some(v) = params.get("permission_mode") {
            match v.as_str() {
                Some(mode) => cursor_permission_mode(mode)?,
                None => {
                    return Err(Error::rejected(format!(
                        "cursor permission_mode must be a string, one of: {}",
                        CURSOR_PERMISSION_MODES.join(", ")
                    )))
                }
            }
        }
    }
    if provider == "claude" && kind == "managed" {
        if let Some(v) = params.get("broker_approvals") {
            if !v.is_boolean() {
                return Err(Error::rejected(
                    "claude broker_approvals must be a boolean (set by --broker-approvals)",
                ));
            }
        }
        if let Some(v) = params.get("permission_timeout_secs") {
            if v.as_u64().is_none_or(|s| s < 1) {
                return Err(Error::rejected(
                    "claude permission_timeout_secs must be a positive integer \
                     (set by --permission-timeout-secs)",
                ));
            }
        }
        let brokered = params
            .get("broker_approvals")
            .and_then(Value::as_bool)
            .unwrap_or(false);
        let bypassed =
            params.get("permission_mode").and_then(Value::as_str) == Some("bypassPermissions");
        if brokered && bypassed {
            return Err(Error::rejected(
                "broker_approvals and bypassPermissions are incompatible — \
                 bypass makes every prompt moot",
            ));
        }
    }
    if let Some(v) = params.get("skills") {
        if !v.is_null() {
            if !supports_per_agent_skills(provider, kind) {
                return Err(Error::rejected(format!(
                    "'skills' is only enforced on managed Pi/OMP runtimes, not {provider}/{kind}"
                )));
            }
            crate::skill::validate_skills_param(v)?;
        }
    }
    if let Some(v) = params.get("disabled_tools") {
        if !v.is_null() {
            validate_disabled_tools_param(provider, kind, v)?;
        }
    }
    Ok(())
}
