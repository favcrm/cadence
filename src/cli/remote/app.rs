//! Hosted `app` verbs: request building only.

use cadence_agent::{Error, Result};
use serde_json::{json, Map, Value};

use super::super::app::{ApprovalsAction, PendingAction};
use super::{platform_request_key, unavailable, AppAction, Built, Ctx};
use crate::cli::app::AppAutonomyAction;

fn parse_scope_json(raw: &str) -> Result<Value> {
    let parsed: Value = serde_json::from_str(raw)
        .map_err(|_| Error::usage("`--scope-json` must be valid JSON object text"))?;
    let Some(map) = parsed.as_object() else {
        return Err(Error::usage("`--scope-json` must be a JSON object"));
    };
    for (k, v) in map {
        if !(v.is_string() || v.is_number() || v.is_boolean()) {
            return Err(Error::usage(format!(
                "`--scope-json` key `{k}` must map to a string, number, or boolean"
            )));
        }
    }
    Ok(parsed)
}

pub(super) fn build(action: &AppAction, ctx: &Ctx<'_>) -> Result<Built> {
    let mut args = Map::new();
    let verb = match action {
        AppAction::Describe { app } => {
            let mut body = serde_json::Map::new();
            if let Some(app) = app {
                body.insert("app".into(), json!(app));
            }
            let body = Value::Object(body);
            let key = platform_request_key("app_describe", None, Some(&body), None, None)?;
            args.insert("operation".into(), json!("call"));
            args.insert("tool".into(), json!("app_describe"));
            args.insert("key".into(), json!(key));
            args.insert("body".into(), body);
            "platform_call"
        }
        AppAction::Call {
            app,
            operation,
            args: input,
            request,
            reason,
        } => {
            let input = crate::cli::platform::parse_platform_input(input)
                .map_err(|error| Error::invalid("app_call", format!("--args: {error}")))?;
            let mut body = json!({
                "app": app,
                "operation": operation,
                "args": serde_json::to_string(&input)?,
            });
            if let Some(reason) = reason {
                body["reason"] = json!(reason);
            }
            let key =
                platform_request_key("app_call", None, Some(&body), None, request.as_deref())?;
            args.insert("operation".into(), json!("call"));
            args.insert("tool".into(), json!("app_call"));
            args.insert("key".into(), json!(key));
            args.insert("body".into(), body);
            "platform_call"
        }
        AppAction::Skill { app, skill } => {
            let body = json!({
                "app": app,
                "skill": skill,
            });
            let key = platform_request_key("app_skill", None, Some(&body), None, None)?;
            args.insert("operation".into(), json!("call"));
            args.insert("tool".into(), json!("app_skill"));
            args.insert("key".into(), json!(key));
            args.insert("body".into(), body);
            "platform_call"
        }
        AppAction::Pending {
            action:
                Some(PendingAction::Approve {
                    action_id,
                    once: _,
                    always,
                    ttl_seconds,
                    max_lines,
                    max_amount_minor,
                    scope_json,
                }),
            status,
            id,
            conversation,
        } => {
            if status.is_some() || id.is_some() || conversation.is_some() {
                return Err(Error::usage(
                    "`--status`, `--id`, and `--conversation` apply only when listing `app pending`, not with `approve`",
                ));
            }
            args.insert("action_id".into(), json!(action_id));
            if *always {
                args.insert("always".into(), json!(true));
                args.insert("consent_confirmed".into(), json!(true));
                if let Some(ttl) = ttl_seconds {
                    args.insert("ttl_seconds".into(), json!(ttl));
                }
                if let Some(lines) = max_lines {
                    args.insert("max_lines".into(), json!(lines));
                }
                if let Some(amount) = max_amount_minor {
                    args.insert("max_amount_minor".into(), json!(amount));
                }
                if let Some(raw_scope) = scope_json {
                    args.insert("scope".into(), parse_scope_json(raw_scope)?);
                }
            }
            "app_pending_approve"
        }
        AppAction::Pending {
            action: Some(PendingAction::Reject { action_id, reason }),
            status,
            id,
            conversation,
        } => {
            if status.is_some() || id.is_some() || conversation.is_some() {
                return Err(Error::usage(
                    "`--status`, `--id`, and `--conversation` apply only when listing `app pending`, not with `reject`",
                ));
            }
            args.insert("action_id".into(), json!(action_id));
            if let Some(reason) = reason {
                args.insert("reason".into(), json!(reason));
            }
            "app_pending_reject"
        }
        AppAction::Pending {
            action,
            status,
            id,
            conversation,
        } => {
            let (status, id, conversation) = match action {
                Some(PendingAction::List {
                    status: s2,
                    id: i2,
                    conversation: c2,
                }) => (
                    s2.or(*status),
                    i2.as_ref().or(id.as_ref()),
                    c2.as_ref().or(conversation.as_ref()),
                ),
                None => (*status, id.as_ref(), conversation.as_ref()),
                Some(PendingAction::Approve { .. } | PendingAction::Reject { .. }) => {
                    unreachable!("handled above")
                }
            };
            let mut body = serde_json::Map::new();
            if let Some(status) = status {
                body.insert("status".into(), json!(status.as_str()));
            }
            if let Some(id) = id {
                body.insert("id".into(), json!(id));
            }
            if let Some(conversation) = conversation {
                body.insert("conversation".into(), json!(conversation));
            }
            let body = Value::Object(body);
            let key = platform_request_key("board_pending_actions", None, Some(&body), None, None)?;
            args.insert("operation".into(), json!("call"));
            args.insert("tool".into(), json!("board_pending_actions"));
            args.insert("key".into(), json!(key));
            args.insert("body".into(), body);
            "platform_call"
        }
        AppAction::Autonomy { action } => match action {
            AppAutonomyAction::Show { app } => {
                args.insert("app".into(), json!(app));
                "app_autonomy_show"
            }
            AppAutonomyAction::Set {
                app,
                read_only,
                tier1_auto_apply,
                if_rev,
            } => {
                if read_only.is_none() && tier1_auto_apply.is_none() {
                    return Err(Error::usage(
                        "specify --read-only <true|false> and/or --tier1-auto-apply <true|false>",
                    ));
                }
                args.insert("app".into(), json!(app));
                if let Some(read_only) = read_only {
                    args.insert("read_only".into(), json!(read_only));
                }
                if let Some(tier1_auto_apply) = tier1_auto_apply {
                    args.insert("tier1_auto_apply".into(), json!(tier1_auto_apply));
                }
                if let Some(if_rev) = if_rev {
                    args.insert("if_rev".into(), json!(if_rev));
                }
                "app_autonomy_set"
            }
        },
        AppAction::Approvals {
            action: ApprovalsAction::List { app },
        } => {
            if let Some(app) = app {
                args.insert("app".into(), json!(app));
            }
            "app_grants_list"
        }
        AppAction::Approvals {
            action: ApprovalsAction::Revoke { grant_id, app },
        } => {
            args.insert("grant_id".into(), json!(grant_id));
            if let Some(app) = app {
                args.insert("app".into(), json!(app));
            }
            "app_grants_revoke"
        }
        _ => return Err(unavailable(ctx.command_path)),
    };
    Ok((verb, args))
}
