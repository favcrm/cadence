//! Hosted workspace coordinator requests.

use serde_json::{json, Map, Value};

use super::{unavailable, Built, Ctx, MasterAction, Result};

pub(super) fn build(action: &MasterAction, ctx: &Ctx<'_>) -> Result<Built> {
    let mut args = Map::new();
    let verb = match action {
        // CAD-1586: `cadence master status` on a remote org — the hosted
        // `master_status` verb (settings.read) carrying only an optional
        // grant id; it translates to the same `master.status` settings
        // operation the local RPC path takes.
        MasterAction::Status { grant } => {
            if let Some(id) = grant {
                args.insert("grant_id".into(), json!(id));
            }
            "master_status"
        }
        // CAD-1586: `cadence master resume` on a remote org — the bounded
        // recovery action rides the existing `settings_agents` verb as
        // operation `master.resume` (settings.write; no dedicated hosted
        // verb, no caller-supplied alias).
        MasterAction::Resume { grant } => {
            args.insert("operation".into(), json!("master.resume"));
            args.insert("expected_revision".into(), Value::Null);
            let mut payload = serde_json::Map::new();
            if let Some(id) = grant {
                payload.insert("grant_id".into(), json!(id));
            }
            args.insert("payload".into(), Value::Object(payload));
            "settings_agents"
        }
        _ => return Err(unavailable(ctx.command_path)),
    };
    Ok((verb, args))
}
