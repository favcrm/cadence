use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

use serde_json::{json, Value};

use super::{CallErr, Phase, ProviderEnv, DEFAULT_API_BASE, DEFAULT_MAX_ACU_LIMIT};
use crate::error::{Error, Result};
use crate::store::Agent;

pub(super) fn configured(env: &ProviderEnv, cadence_name: &str, plain: &str) -> Option<String> {
    if let Some(owned) = env.own(cadence_name) {
        return nonempty(owned);
    }
    if let Ok(value) = std::env::var(cadence_name) {
        // A blank override is intentional and must not reveal DEVIN_*.
        return nonempty(value);
    }
    if cadence_name != plain {
        if let Some(owned) = env.own(plain) {
            return nonempty(owned);
        }
        if let Ok(value) = std::env::var(plain) {
            return nonempty(value);
        }
    }
    None
}

fn nonempty(value: String) -> Option<String> {
    let trimmed = value.trim();
    if trimmed.is_empty() {
        None
    } else {
        Some(trimmed.to_string())
    }
}

pub(super) fn api_base(env: &ProviderEnv) -> String {
    env.var("CADENCE_DEVIN_API_BASE")
        .map(|s| s.trim().trim_end_matches('/').to_string())
        .filter(|s| s.starts_with("http://") || s.starts_with("https://"))
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| DEFAULT_API_BASE.to_string())
}

pub(super) fn millis(env: &ProviderEnv, name: &str, default: u64) -> u64 {
    env.var(name)
        .and_then(|s| s.parse().ok())
        .filter(|n| *n > 0)
        .unwrap_or(default)
}

pub(super) fn scrub(key: &str, text: String) -> String {
    if key.is_empty() {
        text
    } else {
        text.replace(key, "[redacted]")
    }
}

pub(super) fn bounded(text: &str) -> String {
    let flat: String = text
        .chars()
        .map(|c| if c.is_control() { ' ' } else { c })
        .collect();
    const LIMIT: usize = 180;
    if flat.chars().count() <= LIMIT {
        return flat;
    }
    let mut out: String = flat.chars().take(LIMIT).collect();
    out.push('…');
    out
}

pub(super) fn call_text(err: &CallErr) -> String {
    match err {
        CallErr::Status(code, detail) => format!("HTTP {code} {detail}"),
        CallErr::Transport(detail) => detail.clone(),
    }
}

pub(super) fn transient_call(err: &CallErr) -> bool {
    match err {
        CallErr::Transport(_) | CallErr::Status(429, _) => true,
        CallErr::Status(code, _) => *code >= 500,
    }
}

pub(super) fn encode(segment: &str) -> String {
    let mut out = String::new();
    for b in segment.bytes() {
        match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                out.push(b as char);
            }
            _ => out.push_str(&format!("%{b:02X}")),
        }
    }
    out
}

pub(super) fn split_repo(repo: &str) -> Result<(&str, &str)> {
    let Some((owner, name)) = repo.split_once('/') else {
        return Err(Error::rejected(format!(
            "repos entries must be owner/name, got '{repo}'"
        )));
    };
    if owner.is_empty()
        || name.is_empty()
        || name.contains('/')
        || owner.contains(char::is_whitespace)
        || name.contains(char::is_whitespace)
    {
        return Err(Error::rejected(format!(
            "repos entries must be owner/name, got '{repo}'"
        )));
    }
    Ok((owner, name))
}

pub(super) fn repo_enabled(body: &Value, owner: &str, name: &str) -> bool {
    let want = format!("{owner}/{name}");
    let items = body
        .get("repositories")
        .or_else(|| body.get("data"))
        .or_else(|| body.get("items"))
        .and_then(Value::as_array)
        .or_else(|| body.as_array());
    let Some(items) = items else {
        return false;
    };
    items.iter().any(|item| {
        if item.as_str() == Some(want.as_str()) || item.as_str() == Some(name) {
            return true;
        }
        let full = item.get("full_name").and_then(Value::as_str).unwrap_or("");
        let item_name = item.get("name").and_then(Value::as_str).unwrap_or("");
        let item_owner = item
            .get("owner")
            .and_then(Value::as_str)
            .or_else(|| item.get("org").and_then(Value::as_str))
            .unwrap_or("");
        full == want || (item_name == name && (item_owner.is_empty() || item_owner == owner))
    })
}

/// Docs show a `devin-` path id. A live list on 2026-09-23 returned a
/// 32-hex `session_id` with no prefix, and GET accepted that value.
pub(crate) fn valid_session_id(id: &str) -> bool {
    (id.starts_with("devin-") && id.len() > "devin-".len())
        || (id.len() == 32 && id.bytes().all(|byte| byte.is_ascii_hexdigit()))
}

pub(super) fn require_session_id(id: &str) -> Result<()> {
    if valid_session_id(id) {
        Ok(())
    } else {
        Err(Error::rejected(format!(
            "devin cloud session id must look like 'devin-…' or 32 hex, got '{id}'"
        )))
    }
}

pub(super) fn mismatch(want: &str, got: &str) -> Error {
    Error::rejected(format!(
        "GenerationMismatch: recorded session '{want}' does not match provider session '{got}' — refusing to adopt"
    ))
}

pub(super) fn existing_session(agent: &Agent) -> Result<Option<String>> {
    let from_param = agent
        .params
        .as_ref()
        .and_then(|p| p.get("session"))
        .and_then(Value::as_str)
        .map(str::to_string);
    let from_row = agent.session_id.as_ref().filter(|s| !s.is_empty()).cloned();
    match (from_param, from_row) {
        (Some(param), Some(row)) if param != row => Err(mismatch(&row, &param)),
        (Some(param), _) => {
            require_session_id(&param)?;
            Ok(Some(param))
        }
        (None, Some(row)) => {
            require_session_id(&row)?;
            Ok(Some(row))
        }
        (None, None) => Ok(None),
    }
}

pub(super) fn str_param(agent: &Agent, key: &str) -> Option<String> {
    agent
        .params
        .as_ref()
        .and_then(|p| p.get(key))
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
}

pub(super) fn string_param(agent: &Agent, key: &str) -> Vec<String> {
    let Some(value) = agent.params.as_ref().and_then(|p| p.get(key)) else {
        return Vec::new();
    };
    match value {
        Value::Array(items) => items
            .iter()
            .filter_map(|v| v.as_str())
            .filter(|s| !s.is_empty())
            .map(str::to_string)
            .collect(),
        Value::String(s) if !s.is_empty() => vec![s.clone()],
        _ => Vec::new(),
    }
}

pub(super) fn bool_param(agent: &Agent, key: &str) -> bool {
    match agent.params.as_ref().and_then(|p| p.get(key)) {
        Some(Value::Bool(value)) => *value,
        Some(Value::String(value)) => matches!(value.as_str(), "true" | "1" | "yes"),
        _ => false,
    }
}

pub(super) fn acu_limit(agent: &Agent) -> f64 {
    let Some(value) = agent.params.as_ref().and_then(|p| p.get("max_acu_limit")) else {
        return DEFAULT_MAX_ACU_LIMIT as f64;
    };
    let parsed = value
        .as_f64()
        .or_else(|| value.as_str().and_then(|s| s.parse().ok()));
    parsed
        .filter(|n| n.is_finite() && *n > 0.0)
        .unwrap_or(DEFAULT_MAX_ACU_LIMIT as f64)
}

pub(super) fn acu_json(n: f64) -> Value {
    if n.fract() == 0.0 && (0.0..u64::MAX as f64).contains(&n) {
        json!(n as u64)
    } else {
        json!(n)
    }
}

pub(super) fn open_prompt(agent: &Agent) -> String {
    let mut text = agent.instructions.clone().unwrap_or_default();
    if text.trim().is_empty() {
        text = "You are a Cadence-managed Devin cloud session. The task arrives as the next message. Work in the repository attached to this session.".into();
    }
    scrub_path(&agent.cwd, text)
}

pub(super) fn scrub_path(cwd: &str, text: String) -> String {
    if cwd.is_empty() {
        text
    } else {
        text.replace(cwd, "(session repo)")
    }
}

pub(super) fn session_url(body: &Value, id: &str) -> String {
    body.get("url")
        .or_else(|| body.get("session_url"))
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
        .unwrap_or_else(|| format!("https://app.devin.ai/sessions/{id}"))
}

pub(super) fn status_of(body: &Value) -> (String, String) {
    let status = body
        .get("status")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_ascii_lowercase();
    let detail = body
        .get("status_detail")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_ascii_lowercase();
    (status, detail)
}

/// Devin API v3 `SessionResponse` status enum, from
/// <https://docs.devin.ai/api-reference/v3/sessions/get-organizations-session>:
/// `new`, `claimed`, `running`, `exit`, `error`, `suspended`, `resuming`.
///
/// `status_detail` while `running`: `working`, `waiting_for_user`,
/// `waiting_for_approval`, `finished`. While `suspended`: `inactivity`,
/// `user_request`, `usage_limit_exceeded`, `out_of_credits`, `out_of_quota`,
/// `no_quota_allocation`, `payment_declined`, `org_usage_limit_exceeded`,
/// `user_usage_limit_exceeded`, `total_session_limit_exceeded`,
/// `contract_expired`, `error`.
///
/// A finished turn is `status_detail == finished` or `status == exit`.
/// `error` fails the turn. Suspended quota, credit, or usage details fail
/// it. `suspended` with `user_request` or `inactivity` interrupts it.
/// `blocked` is not in this enum (the older API used it for a user wait),
/// so it waits instead of failing.
///
/// N2: a done Devin often sits in `running` / `waiting_for_user`. A fresh
/// `source=devin` message that contains a `SHA:` line settles as completed.
/// The same state without that line raises one user-input request. A
/// waiting state already present at post time does not.
fn success_terminal(status: &str, detail: &str) -> bool {
    detail == "finished" || status == "exit" || status == "finished" || status == "completed"
}

fn quota_suspension(detail: &str) -> bool {
    matches!(
        detail,
        "usage_limit_exceeded"
            | "out_of_credits"
            | "out_of_quota"
            | "no_quota_allocation"
            | "payment_declined"
            | "org_usage_limit_exceeded"
            | "user_usage_limit_exceeded"
            | "total_session_limit_exceeded"
            | "contract_expired"
    )
}

pub(super) fn failure_terminal(status: &str, detail: &str) -> bool {
    status == "error" || detail == "error" || (status == "suspended" && quota_suspension(detail))
}

fn user_suspension(status: &str, detail: &str) -> bool {
    status == "suspended" && matches!(detail, "user_request" | "inactivity")
}

fn waiting_detail(detail: &str) -> bool {
    detail == "waiting_for_user" || detail == "waiting_for_approval" || detail == "blocked"
}

fn has_sha_line(text: &str) -> bool {
    text.lines().any(|line| {
        let rest = line
            .trim()
            .strip_prefix("SHA:")
            .or_else(|| line.trim().strip_prefix("sha:"));
        rest.is_some_and(|hex| {
            let hex = hex.trim();
            hex.len() == 40 && hex.bytes().all(|byte| byte.is_ascii_hexdigit())
        })
    })
}

/// `stale` means this status, detail, and Devin `event_id` set were already
/// present when we posted. A new error or quota suspension settles even
/// when the session wrote no new Devin message.
pub(super) fn phase_of(body: &Value, stale: bool, fresh_text: &str) -> Phase {
    let (status, detail) = status_of(body);
    let settled = success_terminal(&status, &detail)
        || failure_terminal(&status, &detail)
        || user_suspension(&status, &detail)
        || waiting_detail(&detail)
        || status == "blocked"
        || detail == "interrupted"
        || status == "interrupted";
    if stale && settled {
        return Phase::Running;
    }
    if success_terminal(&status, &detail) {
        Phase::Done
    } else if failure_terminal(&status, &detail) {
        Phase::Failed
    } else if user_suspension(&status, &detail)
        || detail == "interrupted"
        || status == "interrupted"
    {
        Phase::Interrupted
    } else if detail == "waiting_for_user" && has_sha_line(fresh_text) {
        Phase::Done
    } else if waiting_detail(&detail) || status == "blocked" {
        Phase::Wait
    } else {
        Phase::Running
    }
}

pub(super) fn create_claim(alias: &str) -> String {
    static NONCE: AtomicU64 = AtomicU64::new(1);
    let n = NONCE.fetch_add(1, Ordering::Relaxed);
    let tick = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|elapsed| elapsed.as_nanos())
        .unwrap_or(0);
    format!("cadence-agent:{alias}:{tick:x}-{n:x}")
}

pub(super) fn is_devin(message: &Value) -> bool {
    message.get("source").and_then(Value::as_str) == Some("devin")
}

pub(super) fn message_text(message: &Value) -> Option<&str> {
    message
        .get("message")
        .and_then(Value::as_str)
        .filter(|text| !text.is_empty())
}

pub(super) fn pull_request_urls(session: &Value) -> Vec<String> {
    session
        .get("pull_requests")
        .and_then(Value::as_array)
        .map(|prs| {
            prs.iter()
                .filter_map(|pr| {
                    pr.get("pr_url")
                        .and_then(Value::as_str)
                        .or_else(|| pr.get("url").and_then(Value::as_str))
                        .or_else(|| pr.as_str())
                        .map(str::to_string)
                })
                .collect()
        })
        .unwrap_or_default()
}
