use super::{args, call, check_receipt, refuse, row_text, short};
use crate::error::Result;
use crate::remote_cli::RemoteTarget;
use serde_json::{json, Map, Value};

/// `cadence delivery request-enqueue` (CAD-3060): create an exact-head
pub fn valid_approval_id(value: &str) -> bool {
    value.starts_with("apr_")
        && value.len() > 4
        && value
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-'))
}

pub fn valid_approval_short_code(value: &str) -> bool {
    value.starts_with("APR-")
        && value.len() > 4
        && value
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-')
}

pub fn valid_delivery_text(value: &str) -> bool {
    let trimmed = value.trim();
    !trimmed.is_empty()
        && value.len() <= 200
        && !value.chars().any(char::is_control)
        && !matches!(trimmed.to_ascii_lowercase().as_str(), "user" | "daemon")
}

pub fn truncate_utf8_bytes(value: &str, max_bytes: usize) -> String {
    if value.len() <= max_bytes {
        return value.to_string();
    }
    let end = value
        .char_indices()
        .take_while(|(idx, ch)| idx + ch.len_utf8() <= max_bytes)
        .map(|(idx, ch)| idx + ch.len_utf8())
        .last()
        .unwrap_or(0);
    value[..end].to_string()
}

/// CAD-3060: create (or return matching idempotent pending) an exact-head
/// operator approval request (`apr_*`) without recording an owner decision.
#[allow(clippy::too_many_arguments)]
pub fn approval_request_create(
    target: &RemoteTarget,
    wake_timeout: u64,
    project: &str,
    issue: &str,
    repo: &str,
    pr: u64,
    head: &str,
    actions: &[&str],
    summary: &str,
) -> Result<Value> {
    let call_args = args(&[
        ("project", json!(project)),
        ("issue", json!(issue)),
        ("repo", json!(repo)),
        ("pr", json!(pr)),
        ("head", json!(head)),
        ("actions", json!(actions)),
        ("summary", json!(summary)),
    ]);
    let body = call(target, wake_timeout, "approval_request_create", call_args)?;
    approval_request_create_answer(&body, project, issue, repo, pr, head)
}

pub fn approval_request_create_answer(
    body: &Value,
    project: &str,
    issue: &str,
    repo: &str,
    pr: u64,
    head: &str,
) -> Result<Value> {
    let verb = "approval_request_create";
    check_receipt(verb, || {
        if body["ok"].as_bool() != Some(true) {
            return Err(refuse(format!("`{verb}` failed: {}", short(body))));
        }
        let req = body
            .get("request")
            .filter(|v| v.is_object())
            .ok_or_else(|| refuse(format!("`{verb}` receipt has no request object")))?;
        let id = row_text(req, "id", verb)?;
        if !valid_approval_id(id) {
            return Err(refuse(format!("`{verb}` receipt has malformed id '{id}'")));
        }
        let short_code = row_text(req, "short_code", verb)?;
        if !valid_approval_short_code(short_code) {
            return Err(refuse(format!(
                "`{verb}` receipt has malformed short_code '{short_code}'"
            )));
        }
        if req["project"].as_str() != Some(project)
            || !req["issue"]
                .as_str()
                .is_some_and(|i| i.eq_ignore_ascii_case(issue))
            || !req["repo"]
                .as_str()
                .is_some_and(|r| r.eq_ignore_ascii_case(repo))
            || req["pr"].as_u64() != Some(pr)
            || !req["head"]
                .as_str()
                .is_some_and(|h| h.eq_ignore_ascii_case(head))
        {
            return Err(refuse(format!(
                "`{verb}` receipt does not name {project}/{issue} {repo}#{pr} at {head}"
            )));
        }
        Ok(body.clone())
    })
}

/// Read one approval request by `apr_*` id or `APR-*` short code.
pub fn approval_request_read(target: &RemoteTarget, wake_timeout: u64, id: &str) -> Result<Value> {
    let body = call(
        target,
        wake_timeout,
        "approval_request_read",
        args(&[("id", json!(id))]),
    )?;
    let req = &body["request"];
    let req_id = req["id"].as_str().unwrap_or_default();
    let req_short = req["short_code"].as_str().unwrap_or_default();
    if body["ok"].as_bool() != Some(true)
        || !valid_approval_id(req_id)
        || !valid_approval_short_code(req_short)
        || (!req_id.eq_ignore_ascii_case(id) && !req_short.eq_ignore_ascii_case(id))
    {
        return Err(refuse(format!(
            "`approval_request_read` returned malformed reply: {}",
            short(&body)
        )));
    }
    Ok(body)
}

/// List approval requests visible to the caller, optionally filtered by project/state.
pub fn approval_request_list(
    target: &RemoteTarget,
    wake_timeout: u64,
    project: Option<&str>,
    state: Option<&str>,
) -> Result<Value> {
    let mut call_args = Map::new();
    if let Some(p) = project {
        call_args.insert("project".into(), json!(p));
    }
    if let Some(s) = state {
        call_args.insert("state".into(), json!(s));
    }
    let body = call(target, wake_timeout, "approval_request_list", call_args)?;
    if body["ok"].as_bool() != Some(true) || !body["requests"].is_array() {
        return Err(refuse(format!(
            "`approval_request_list` returned malformed reply: {}",
            short(&body)
        )));
    }
    Ok(body)
}

/// Owner-only decision (`approve` or `reject`) on a pending exact-head `apr_*` request.
pub fn approval_request_decide(
    target: &RemoteTarget,
    wake_timeout: u64,
    id: &str,
    decision: &str,
    source: Option<&str>,
) -> Result<Value> {
    let mut call_args = args(&[("id", json!(id)), ("decision", json!(decision))]);
    if let Some(src) = source {
        call_args.insert("source".into(), json!(src));
    }
    let body = call(target, wake_timeout, "approval_request_decide", call_args)?;
    approval_request_decide_answer(&body, decision)
}

pub(crate) fn approval_request_decide_answer(body: &Value, decision: &str) -> Result<Value> {
    let verb = "approval_request_decide";
    let expected_state = match decision {
        "approve" => "approved",
        "reject" => "rejected",
        _ => {
            return Err(refuse(format!(
                "`{verb}` unsupported decision '{decision}'"
            )))
        }
    };
    check_receipt(verb, || {
        if body["ok"].as_bool() != Some(true) || body["state"].as_str() != Some(expected_state) {
            return Err(refuse(format!(
                "`{verb}` did not record `{expected_state}`: {}",
                short(body)
            )));
        }
        Ok(body.clone())
    })
}
