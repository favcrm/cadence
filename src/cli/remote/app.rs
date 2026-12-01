//! Hosted `app` verbs: request building only.

use cadence_agent::{Error, Result};
use serde_json::{json, Map, Value};

use super::{platform_request_key, unavailable, AppAction, Built, Ctx};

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
        _ => return Err(unavailable(ctx.command_path)),
    };
    Ok((verb, args))
}
