//! Hosted `app` verbs: request building only.

use cadence_agent::{Error, Result};
use serde_json::{json, Map, Value};

use super::{platform_request_key, unavailable, AppAction, Built, Ctx};
use crate::cli::app::AppAutonomyAction;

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
            status,
            id,
            conversation,
        } => {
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
        _ => return Err(unavailable(ctx.command_path)),
    };
    Ok((verb, args))
}
