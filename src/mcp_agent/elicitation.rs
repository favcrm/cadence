use std::collections::VecDeque;
use std::io::Write;
use std::path::Path;
use std::sync::mpsc;
use std::time::{Duration, Instant};

use serde_json::{json, Map, Value};

use super::private_app::resolve_hosted_turn_context;
use super::{
    parse_pr_binding_fields, ELICIT_WAIT_DEADLINE, MAX_ELICIT_BUFFERED_LINES,
    PRIVATE_APP_WAKE_TIMEOUT_SECS,
};
use crate::error::{Error, Result};

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct DeliveryRequestEnqueueCall {
    pub(super) project: String,
    pub(super) issue: String,
    pub(super) repo: String,
    pub(super) pr: u64,
    pub(super) head: String,
    pub(super) actions: Vec<String>,
    pub(super) summary: String,
}

pub(super) fn parse_delivery_request_enqueue_call(
    args: &Value,
) -> Result<DeliveryRequestEnqueueCall> {
    let object = args
        .as_object()
        .ok_or_else(|| Error::rejected("tool arguments must be an object"))?;
    let allowed = [
        "project", "issue", "repo", "pr", "head", "actions", "summary",
    ];
    if let Some(key) = object.keys().find(|key| !allowed.contains(&key.as_str())) {
        return Err(Error::rejected(format!("unexpected tool argument '{key}'")));
    }
    let (issue, project, repo, pr, head) = parse_pr_binding_fields(object, "issue")?;
    let mut actions: Vec<String> = Vec::new();
    match object.get("actions") {
        None => actions.extend(["approve".to_string(), "enqueue".to_string()]),
        Some(Value::Array(items)) if !items.is_empty() && items.len() <= 3 => {
            for item in items {
                let Some(act) = item.as_str() else {
                    return Err(Error::rejected("actions items must be strings"));
                };
                if !matches!(act, "accept-revise" | "approve" | "enqueue") {
                    return Err(Error::rejected(format!(
                        "unsupported approval action '{act}'"
                    )));
                }
                if actions.iter().any(|existing| existing == act) {
                    return Err(Error::rejected(format!(
                        "duplicate approval action '{act}'"
                    )));
                }
                actions.push(act.to_string());
            }
            if !actions.iter().any(|act| act == "enqueue") {
                return Err(Error::rejected(
                    "delivery_request_enqueue actions must include 'enqueue'",
                ));
            }
        }
        Some(_) => {
            return Err(Error::rejected(
                "tool argument 'actions' must be a non-empty array of valid actions",
            ))
        }
    }
    let summary = match object.get("summary") {
        None => {
            let head_short = &head[..12];
            let raw = if actions.iter().any(|act| act == "approve") {
                format!("Approve & enqueue {repo}#{pr} ({head_short}) for {issue}")
            } else {
                format!("Enqueue {repo}#{pr} ({head_short}) for {issue}")
            };
            crate::delivery::hosted_gate::truncate_utf8_bytes(&raw, 200)
        }
        Some(Value::String(s)) => {
            let trimmed = s.trim();
            if !crate::delivery::hosted_gate::valid_delivery_text(trimmed) {
                return Err(Error::rejected(
                    "tool argument 'summary' must be 1..=200 UTF-8 bytes with no control characters and not 'user' or 'daemon'",
                ));
            }
            trimmed.to_string()
        }
        Some(_) => return Err(Error::rejected("tool argument 'summary' must be a string")),
    };

    Ok(DeliveryRequestEnqueueCall {
        project,
        issue,
        repo,
        pr,
        head,
        actions,
        summary,
    })
}

pub(super) fn supports_url_elicitation(request: &Value) -> bool {
    matches!(
        request.pointer("/params/capabilities/elicitation/url"),
        Some(Value::Object(_)) | Some(Value::Bool(true))
    )
}

fn valid_https_url(url: &str) -> bool {
    let Some(rest) = url.strip_prefix("https://") else {
        return false;
    };
    !url.bytes().any(|b| b <= 0x20 || b == 0x7f)
        && rest
            .split(['/', '?', '#'])
            .next()
            .is_some_and(|authority| !authority.is_empty())
}

pub(super) fn build_url_elicitation_request(
    rpc_id: Value,
    org: &str,
    request: &Value,
) -> Result<Value> {
    let id = request
        .get("id")
        .and_then(Value::as_str)
        .filter(|v| crate::delivery::hosted_gate::valid_approval_id(v))
        .ok_or_else(|| Error::rejected("approval request receipt missing apr_* id"))?;
    let short_code = request
        .get("short_code")
        .and_then(Value::as_str)
        .filter(|v| crate::delivery::hosted_gate::valid_approval_short_code(v))
        .ok_or_else(|| Error::rejected("approval request receipt missing APR-* short_code"))?;
    let url = request
        .get("url")
        .and_then(Value::as_str)
        .filter(|v| valid_https_url(v))
        .ok_or_else(|| Error::rejected("approval request receipt missing valid https url"))?;
    let repo = request
        .get("repo")
        .and_then(Value::as_str)
        .unwrap_or("repo");
    let pr = request.get("pr").and_then(Value::as_u64).unwrap_or(0);
    let head = request.get("head").and_then(Value::as_str).unwrap_or("");
    let head_short = head.get(..12).unwrap_or(head);
    Ok(json!({
        "jsonrpc": "2.0",
        "id": rpc_id,
        "method": "elicitation/create",
        "params": {
            "mode": "url",
            "elicitationId": id,
            "url": url,
            "message": format!(
                "Approve exact-head request {short_code} for {repo}#{pr} @ {head_short}. CLI fallback: cadence --org {org} approve {short_code}"
            )
        }
    }))
}

pub(super) fn next_inbound_line(
    pending_inbound: &mut VecDeque<String>,
    rx_line: &mpsc::Receiver<String>,
) -> Option<String> {
    pending_inbound.pop_front().or_else(|| rx_line.recv().ok())
}

pub(super) fn await_elicitation_reply(
    rpc_id: &Value,
    stdout: &mut impl Write,
    pending_inbound: &mut VecDeque<String>,
    rx_line: &mpsc::Receiver<String>,
    deadline: Duration,
) -> (String, usize) {
    let cutoff = Instant::now()
        .checked_add(deadline)
        .unwrap_or_else(Instant::now);
    let mut buffered = 0usize;
    loop {
        if pending_inbound.len() >= MAX_ELICIT_BUFFERED_LINES {
            return ("interrupted".to_string(), buffered);
        }
        let now = Instant::now();
        if now >= cutoff {
            return ("timeout".to_string(), buffered);
        }
        let line = match rx_line.recv_timeout(cutoff.saturating_duration_since(now)) {
            Ok(line) => line,
            Err(mpsc::RecvTimeoutError::Timeout) => return ("timeout".to_string(), buffered),
            Err(mpsc::RecvTimeoutError::Disconnected) => {
                return ("disconnected".to_string(), buffered)
            }
        };
        let Ok(msg) = serde_json::from_str::<Value>(&line) else {
            continue;
        };
        if msg.get("method").is_none() && msg.get("id") == Some(rpc_id) {
            let action = if let Some(act) = msg.pointer("/result/action").and_then(Value::as_str) {
                act.to_string()
            } else if msg.get("error").is_some() {
                "error".to_string()
            } else {
                "unknown".to_string()
            };
            return (action, buffered);
        }
        if msg.get("method").and_then(Value::as_str) == Some("ping") {
            if let Some(ping_id) = msg.get("id") {
                let pong = json!({"jsonrpc": "2.0", "id": ping_id, "result": {}});
                let _ = writeln!(stdout, "{pong}").and_then(|()| stdout.flush());
            }
            continue;
        }
        pending_inbound.push_back(line);
        buffered += 1;
        if pending_inbound.len() >= MAX_ELICIT_BUFFERED_LINES {
            return ("interrupted".to_string(), buffered);
        }
    }
}

#[allow(clippy::too_many_arguments)]
pub(super) fn execute_delivery_request_enqueue(
    state_dir: &Path,
    alias: &str,
    args: &Value,
    elicitation_url_supported: bool,
    next_server_rpc_id: &mut u64,
    stdout: &mut impl Write,
    pending_inbound: &mut VecDeque<String>,
    rx_line: &mpsc::Receiver<String>,
) -> Result<String> {
    let call = parse_delivery_request_enqueue_call(args)?;
    let (auth_dir, _message_id, target, slot) = resolve_hosted_turn_context(state_dir, alias)?;
    execute_delivery_request_enqueue_with(
        &auth_dir,
        &target,
        &slot,
        call,
        PRIVATE_APP_WAKE_TIMEOUT_SECS,
        elicitation_url_supported,
        next_server_rpc_id,
        stdout,
        pending_inbound,
        rx_line,
        ELICIT_WAIT_DEADLINE,
    )
}

#[allow(clippy::too_many_arguments)]
pub(super) fn execute_delivery_request_enqueue_with(
    auth_dir: &Path,
    target: &crate::remote_cli::RemoteTarget,
    slot: &crate::remote_cli::AgentSlot,
    call: DeliveryRequestEnqueueCall,
    wake_timeout: u64,
    elicitation_url_supported: bool,
    next_server_rpc_id: &mut u64,
    stdout: &mut impl Write,
    pending_inbound: &mut VecDeque<String>,
    rx_line: &mpsc::Receiver<String>,
    elicit_deadline: Duration,
) -> Result<String> {
    let deadline = Instant::now()
        .checked_add(Duration::from_secs(wake_timeout))
        .ok_or_else(|| Error::rejected("invalid approval request wake timeout"))?;
    let mut arguments = Map::new();
    arguments.insert("project".into(), json!(call.project));
    arguments.insert("issue".into(), json!(call.issue));
    arguments.insert("repo".into(), json!(call.repo));
    arguments.insert("pr".into(), json!(call.pr));
    arguments.insert("head".into(), json!(call.head));
    arguments.insert("actions".into(), json!(call.actions));
    arguments.insert("summary".into(), json!(call.summary));

    let raw = match crate::remote_cli::call_verb_for_slot(
        auth_dir,
        target,
        "approval_request_create",
        arguments,
        deadline,
        wake_timeout,
        slot,
        |_| {},
    ) {
        Ok(crate::remote_cli::RemoteAnswer::Ok(val)) => val,
        Ok(crate::remote_cli::RemoteAnswer::Conflict(body)) => {
            return Err(Error::rejected(format!(
                "approval_request_create refused: {body}"
            )));
        }
        Err(error) => return Err(error),
    };
    let created = crate::delivery::hosted_gate::approval_request_create_answer(
        &raw,
        &call.project,
        &call.issue,
        &call.repo,
        call.pr,
        &call.head,
    )?;
    let req = created
        .get("request")
        .filter(|v| v.is_object())
        .ok_or_else(|| Error::rejected("approval request JSON reply missing request"))?;
    let short_code = req
        .get("short_code")
        .and_then(Value::as_str)
        .unwrap_or_default();
    let approve_command = format!("cadence --org {} approve {short_code}", target.org);

    if !elicitation_url_supported {
        return Ok(json!({
            "ok": true,
            "elicitation_mode": "fallback_cli",
            "approve_command": approve_command,
            "request": req,
        })
        .to_string());
    }

    if req.get("state").and_then(Value::as_str) != Some("pending") {
        return Ok(json!({
            "ok": true,
            "elicitation_mode": "not_needed",
            "approve_command": approve_command,
            "request": req,
        })
        .to_string());
    }

    let rpc_id = json!(format!("elicit_{}", *next_server_rpc_id));
    *next_server_rpc_id += 1;
    let elicit_req = build_url_elicitation_request(rpc_id.clone(), &target.org, req)?;
    if writeln!(stdout, "{elicit_req}")
        .and_then(|()| stdout.flush())
        .is_err()
    {
        return Ok(json!({
            "ok": true,
            "elicitation_mode": "fallback_cli",
            "approve_command": approve_command,
            "request": req,
        })
        .to_string());
    }

    let (elicitation_action, queued_inbound) =
        await_elicitation_reply(&rpc_id, stdout, pending_inbound, rx_line, elicit_deadline);

    Ok(json!({
        "ok": true,
        "elicitation_mode": "url",
        "elicitation_action": elicitation_action,
        "queued_inbound": queued_inbound,
        "approve_command": approve_command,
        "request": req,
    })
    .to_string())
}
