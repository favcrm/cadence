//! Hosted `connection` verbs: request building only.

use cadence_agent::{Error, Result};
use serde_json::{json, Map};

use super::{unavailable, unsupported, valid_platform_handle, Built, ConnectionAction, Ctx};

pub(super) fn build(action: &ConnectionAction, ctx: &Ctx<'_>) -> Result<Built> {
    let mut args = Map::new();
    match action {
        ConnectionAction::Providers => {
            args.insert("operation".into(), json!("connection_providers"));
        }
        ConnectionAction::Ls => {
            args.insert("operation".into(), json!("connection_list"));
        }
        ConnectionAction::Enroll {
            provider,
            scopes,
            shape,
            agent,
            // Hosted enrollment prints the returned link for the
            // person's own browser; it never opens one here, so the
            // flag selects nothing on the wire.
            no_open: _,
        } => {
            if !scopes.is_empty() {
                return Err(unsupported(
                    "connection enroll",
                    "--scope",
                    "a hosted enrollment takes the scopes the provider's own consent \
                             screen grants, never a caller-selected list",
                ));
            }
            if shape.is_some() {
                return Err(unsupported(
                    "connection enroll",
                    "--shape",
                    "the hosted server records the shape of the account the provider \
                             authorizes",
                ));
            }
            if agent.is_some() {
                return Err(unsupported(
                    "connection enroll",
                    "--agent",
                    "a hosted enrollment binds the live workspace owner, not a local \
                             agent alias",
                ));
            }
            if !cadence_agent::remote_cli::connection_toolkit_slug(provider) {
                return Err(Error::invalid(
                    "connection_start",
                    "toolkit must be 1-64 of a-z 0-9 _ - starting with a-z",
                ));
            }
            args.insert("operation".into(), json!("connection_start"));
            args.insert("body".into(), json!({"toolkit": provider}));
        }
        ConnectionAction::Sites { connection_id } => {
            args.insert("operation".into(), json!("connection_sites"));
            args.insert("connectionId".into(), json!(connection_id));
        }
        ConnectionAction::SelectSite {
            connection_id,
            site_url,
        } => {
            args.insert("operation".into(), json!("connection_select_site"));
            args.insert("connectionId".into(), json!(connection_id));
            args.insert("body".into(), json!({ "siteUrl": site_url }));
        }
        ConnectionAction::Assets { connection_id } => {
            args.insert("operation".into(), json!("connection_assets"));
            args.insert("connectionId".into(), json!(connection_id));
        }
        ConnectionAction::SelectAsset {
            connection_id,
            value,
        } => {
            args.insert("operation".into(), json!("connection_select_asset"));
            args.insert("connectionId".into(), json!(connection_id));
            args.insert("body".into(), json!({ "value": value }));
        }
        ConnectionAction::Revoke { connection_id } => {
            args.insert("operation".into(), json!("connection_revoke"));
            args.insert("connectionId".into(), json!(connection_id));
        }
        ConnectionAction::Whatsapp { action } => match action {
            crate::cli::connection::WhatsappAction::Status { provider } => {
                args.insert("operation".into(), json!("whatsapp_status"));
                args.insert("body".into(), json!({ "provider": provider.as_str() }));
            }
            crate::cli::connection::WhatsappAction::Connect { provider } => {
                args.insert("operation".into(), json!("whatsapp_connect"));
                args.insert("body".into(), json!({ "provider": provider.as_str() }));
            }
            crate::cli::connection::WhatsappAction::Start { provider } => {
                args.insert("operation".into(), json!("whatsapp_start"));
                args.insert("body".into(), json!({ "provider": provider.as_str() }));
            }
            crate::cli::connection::WhatsappAction::Stop { provider } => {
                args.insert("operation".into(), json!("whatsapp_stop"));
                args.insert("body".into(), json!({ "provider": provider.as_str() }));
            }
            crate::cli::connection::WhatsappAction::Disconnect { provider, confirm } => {
                if !*confirm {
                    return Err(Error::usage(
                        "disconnecting WhatsApp is destructive and requires --confirm",
                    ));
                }
                args.insert("operation".into(), json!("whatsapp_disconnect"));
                args.insert(
                    "body".into(),
                    json!({ "provider": provider.as_str(), "confirm": true }),
                );
            }
            crate::cli::connection::WhatsappAction::Rescope { request } => {
                args.insert("operation".into(), json!("whatsapp_rescope"));
                args.insert("body".into(), json!({ "provider": "official" }));
                if let Some(req) = request.as_deref() {
                    if !valid_platform_handle(req) {
                        return Err(Error::invalid(
                            "whatsapp_rescope",
                            "request must be 1-128 of A-Z a-z 0-9 _ . : -",
                        ));
                    }
                    args.insert("key".into(), json!(req));
                }
            }
        },
        _ => return Err(unavailable(ctx.command_path)),
    }
    Ok(("platform_call", args))
}
