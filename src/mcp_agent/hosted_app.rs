use std::path::Path;
use std::time::{Duration, Instant};

use serde_json::{json, Map, Value};
use sha2::{Digest, Sha256};

use super::private_app::{
    optional_nonempty_str, private_app_conflict_error, required_nonempty_str,
    resolve_hosted_turn_context, valid_request_id,
};
use super::{fields, PRIVATE_APP_WAKE_TIMEOUT_SECS};
use crate::error::{Error, Result};

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum HostedAppToolCall {
    Describe {
        app: String,
    },
    Skill {
        app: String,
        skill: String,
    },
    Call {
        app: String,
        operation: String,
        args_json: String,
        reason: Option<String>,
        request_id: Option<String>,
    },
    PendingActions {
        id: Option<String>,
        status: Option<String>,
    },
}

pub(super) fn is_hosted_app_tool(name: &str) -> bool {
    matches!(
        name,
        "app_describe" | "app_skill" | "app_call" | "board_pending_actions"
    )
}

fn valid_hosted_app_slug(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= 64
        && value.bytes().enumerate().all(|(idx, b)| {
            b.is_ascii_lowercase() || b.is_ascii_digit() || (idx > 0 && matches!(b, b'-' | b'_'))
        })
}

fn valid_hosted_app_operation(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= 128
        && value.bytes().enumerate().all(|(idx, b)| {
            b.is_ascii_lowercase()
                || b.is_ascii_digit()
                || (idx > 0 && matches!(b, b'.' | b'-' | b'_'))
        })
}

fn valid_hosted_skill_name(value: &str) -> bool {
    !value.is_empty() && value.len() <= 128 && !value.bytes().any(|b| b < 0x20 || b == 0x7f)
}

fn valid_hosted_action_id(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= 64
        && value
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'))
}

pub(super) fn deterministic_app_call_request_id(
    message_id: &str,
    app: &str,
    operation: &str,
    args_json: &str,
    reason: Option<&str>,
) -> String {
    use std::fmt::Write as _;
    let mut hasher = Sha256::new();
    for part in [
        "cadence-mcp-app-call.v1",
        message_id,
        app,
        operation,
        args_json,
        reason.unwrap_or(""),
    ] {
        hasher.update(part.as_bytes());
        hasher.update(b"\0");
    }
    let digest = hasher.finalize();
    let mut out = String::with_capacity(7 + 32);
    out.push_str("mcpapp_");
    for byte in &digest[..16] {
        let _ = write!(&mut out, "{byte:02x}");
    }
    out
}

pub(super) fn parse_hosted_app_call(name: &str, args: &Value) -> Result<HostedAppToolCall> {
    match name {
        "app_describe" => {
            let object = fields(args, &["app"], &["app"])?;
            let app = required_nonempty_str(object, "app")?;
            if !valid_hosted_app_slug(app) {
                return Err(Error::rejected("tool argument 'app' is invalid"));
            }
            Ok(HostedAppToolCall::Describe { app: app.into() })
        }
        "app_skill" => {
            let object = fields(args, &["app", "skill"], &["app", "skill"])?;
            let app = required_nonempty_str(object, "app")?;
            let skill = required_nonempty_str(object, "skill")?;
            if !valid_hosted_app_slug(app) {
                return Err(Error::rejected("tool argument 'app' is invalid"));
            }
            if !valid_hosted_skill_name(skill) {
                return Err(Error::rejected("tool argument 'skill' is invalid"));
            }
            Ok(HostedAppToolCall::Skill {
                app: app.into(),
                skill: skill.into(),
            })
        }
        "app_call" => {
            let object = args
                .as_object()
                .ok_or_else(|| Error::rejected("tool arguments must be an object"))?;
            if let Some(key) = object.keys().find(|key| {
                !matches!(
                    key.as_str(),
                    "app" | "operation" | "args" | "reason" | "request_id"
                )
            }) {
                return Err(Error::rejected(format!("unexpected tool argument '{key}'")));
            }
            let app = required_nonempty_str(object, "app")?;
            let operation = required_nonempty_str(object, "operation")?;
            if !valid_hosted_app_slug(app) {
                return Err(Error::rejected("tool argument 'app' is invalid"));
            }
            if !valid_hosted_app_operation(operation) {
                return Err(Error::rejected("tool argument 'operation' is invalid"));
            }
            let op_args = match object.get("args") {
                None => json!({}),
                Some(Value::Object(map)) => Value::Object(map.clone()),
                Some(_) => return Err(Error::rejected("tool argument 'args' must be an object")),
            };
            let args_json = serde_json::to_string(&op_args)
                .map_err(|_| Error::rejected("tool argument 'args' could not be serialized"))?;
            let reason = optional_nonempty_str(object, "reason")?;
            if let Some(ref value) = reason {
                if value.len() > 1000
                    || value
                        .bytes()
                        .any(|b| (b < 0x20 && !matches!(b, b'\t' | b'\n' | b'\r')) || b == 0x7f)
                {
                    return Err(Error::rejected("tool argument 'reason' is invalid"));
                }
            }
            let request_id = optional_nonempty_str(object, "request_id")?;
            if let Some(ref value) = request_id {
                if !valid_request_id(value) {
                    return Err(Error::rejected("tool argument 'request_id' is invalid"));
                }
            }
            Ok(HostedAppToolCall::Call {
                app: app.into(),
                operation: operation.into(),
                args_json,
                reason,
                request_id,
            })
        }
        "board_pending_actions" => {
            let object = fields(args, &["id", "status"], &[])?;
            let id = optional_nonempty_str(object, "id")?;
            if let Some(ref value) = id {
                if !valid_hosted_action_id(value) {
                    return Err(Error::rejected("tool argument 'id' is invalid"));
                }
            }
            let status = optional_nonempty_str(object, "status")?;
            if let Some(ref value) = status {
                if !matches!(value.as_str(), "pending" | "approved" | "denied") {
                    return Err(Error::rejected(
                        "tool argument 'status' must be pending, approved, or denied",
                    ));
                }
            }
            Ok(HostedAppToolCall::PendingActions { id, status })
        }
        _ => Err(Error::rejected("unknown Cadence agent tool")),
    }
}

pub(super) fn execute_hosted_app_call(
    state_dir: &Path,
    alias: &str,
    call: HostedAppToolCall,
) -> Result<String> {
    let (auth_dir, message_id, target, slot) = resolve_hosted_turn_context(state_dir, alias)?;
    execute_hosted_app_call_with(
        &auth_dir,
        &message_id,
        &target,
        &slot,
        call,
        PRIVATE_APP_WAKE_TIMEOUT_SECS,
    )
}

#[cfg(test)]
#[allow(clippy::too_many_arguments)]
pub(crate) fn invoke_hosted_app_tool_with(
    auth_dir: &Path,
    message_id: &str,
    target: &crate::remote_cli::RemoteTarget,
    slot: &crate::remote_cli::AgentSlot,
    name: &str,
    args: &Value,
    wake_timeout: u64,
) -> Result<String> {
    let call = parse_hosted_app_call(name, args)?;
    execute_hosted_app_call_with(auth_dir, message_id, target, slot, call, wake_timeout)
}

fn execute_hosted_app_call_with(
    auth_dir: &Path,
    message_id: &str,
    target: &crate::remote_cli::RemoteTarget,
    slot: &crate::remote_cli::AgentSlot,
    call: HostedAppToolCall,
    wake_timeout: u64,
) -> Result<String> {
    let deadline = Instant::now()
        .checked_add(Duration::from_secs(wake_timeout))
        .ok_or_else(|| Error::rejected("invalid hosted app wake timeout"))?;
    let mut arguments = Map::new();
    arguments.insert("operation".into(), json!("call"));
    let (tool_label, req_key) = match call {
        HostedAppToolCall::Describe { app } => {
            arguments.insert("tool".into(), json!("app_describe"));
            arguments.insert("body".into(), json!({ "app": app }));
            ("app_describe", None)
        }
        HostedAppToolCall::Skill { app, skill } => {
            arguments.insert("tool".into(), json!("app_skill"));
            arguments.insert("body".into(), json!({ "app": app, "skill": skill }));
            ("app_skill", None)
        }
        HostedAppToolCall::Call {
            app,
            operation,
            args_json,
            reason,
            request_id,
        } => {
            let key = request_id.unwrap_or_else(|| {
                deterministic_app_call_request_id(
                    message_id,
                    &app,
                    &operation,
                    &args_json,
                    reason.as_deref(),
                )
            });
            let mut body = Map::new();
            body.insert("app".into(), json!(app));
            body.insert("operation".into(), json!(operation));
            body.insert("args".into(), json!(args_json));
            if let Some(reason) = reason {
                body.insert("reason".into(), json!(reason));
            }
            arguments.insert("tool".into(), json!("app_call"));
            arguments.insert("key".into(), json!(key));
            arguments.insert("body".into(), Value::Object(body));
            ("app_call", Some(key))
        }
        HostedAppToolCall::PendingActions { id, status } => {
            let mut body = Map::new();
            if let Some(id) = id {
                body.insert("id".into(), json!(id));
            }
            if let Some(status) = status {
                body.insert("status".into(), json!(status));
            }
            arguments.insert("tool".into(), json!("board_pending_actions"));
            arguments.insert("body".into(), Value::Object(body));
            ("board_pending_actions", None)
        }
    };
    match crate::remote_cli::call_verb_for_slot(
        auth_dir,
        target,
        "platform_call",
        arguments,
        deadline,
        wake_timeout,
        slot,
        |_| {},
    ) {
        Ok(crate::remote_cli::RemoteAnswer::Ok(val)) => Ok(val.to_string()),
        Ok(crate::remote_cli::RemoteAnswer::Conflict(body)) => {
            Err(private_app_conflict_error(tool_label, &body))
        }
        Err(Error::OutcomeUnknown(_)) if tool_label == "app_call" => {
            let key = req_key.unwrap_or_default();
            Err(Error::unknown(format!(
                "app_call outcome is uncertain for request_id '{key}'; inspect board_pending_actions or a read-only status verb (for example whatsapp.status, whatsapp.reply.status, or whatsapp.template.status) before retrying"
            )))
        }
        Err(error) => Err(error),
    }
}
