//! Hosted `platform` verbs: request building only.

use cadence_agent::{Error, Result};
use serde_json::{json, Map};

use super::{
    platform_replay_key, platform_request_key, unavailable, unsupported, valid_media_artifact_ref,
    valid_media_job_id, valid_platform_handle, valid_platform_tool_slug, Built, Ctx,
    PlatformAction,
};

pub(super) fn build(action: &PlatformAction, ctx: &Ctx<'_>) -> Result<Built> {
    let mut args = Map::new();
    // CAD-1678: a hosted workspace owns its catalog, its accounts and
    // its per-project default, so a flag naming any of them cannot
    // cross faithfully — it refuses here rather than being silently
    // ignored by the door. The tool and its input are the only caller
    // facts that travel.
    match action {
        PlatformAction::Tools { project, .. } => {
            if project.is_some() {
                return Err(unsupported(
                    "platform tools",
                    "--project",
                    "a hosted workspace resolves its own default account",
                ));
            }
            args.insert("operation".into(), json!("tools"));
        }
        PlatformAction::ConnectedTools { query } => {
            args.insert("operation".into(), json!("connected_tools"));
            if let Some(raw) = query {
                let trimmed = raw.trim();
                if trimmed.is_empty() || trimmed.len() > 100 {
                    return Err(Error::invalid(
                        "platform_call",
                        "query must be 1-100 non-whitespace characters",
                    ));
                }
                args.insert("q".into(), json!(trimmed));
            }
        }
        PlatformAction::Call {
            tool,
            input,
            query,
            request,
            platform,
            account,
            project,
            connection,
            max_charge,
        } => {
            if platform.is_some() {
                return Err(unsupported(
                    "platform call",
                    "--platform",
                    "a hosted workspace runs its own registered platforms",
                ));
            }
            if account.is_some() {
                return Err(unsupported(
                    "platform call",
                    "--account",
                    "a hosted workspace funds and resolves its own account",
                ));
            }
            if project.is_some() {
                return Err(unsupported(
                    "platform call",
                    "--project",
                    "a hosted workspace resolves its own project",
                ));
            }
            if max_charge.is_some() {
                return Err(unsupported(
                    "platform call",
                    "--max-charge",
                    "a hosted workspace funds calls from its own balance",
                ));
            }
            if let Some(id) = connection {
                crate::cli::connection::validate_connection_id(id).map_err(|_| {
                    Error::invalid(
                        "platform_call",
                        "connection must be 1-128 of A-Z a-z 0-9 _ -",
                    )
                })?;
            }
            if !valid_platform_tool_slug(tool) {
                return Err(Error::invalid(
                    "platform_call",
                    "tool must be 1-128 of a-z 0-9 _ . - starting with a-z or 0-9",
                ));
            }
            let body = match input {
                Some(input) => Some(crate::cli::platform::parse_platform_input(input)?),
                None => None,
            };
            let query = match query {
                Some(query) => Some(crate::cli::platform::parse_platform_input(query)?),
                None => None,
            };
            if body.is_none() && query.is_none() {
                return Err(Error::usage(
                    "platform call needs --input or, on a hosted org, --query",
                ));
            }
            if connection.is_some() && (body.is_none() || query.is_some()) {
                return Err(Error::usage(
                    "a hosted connected read takes --input and no --query",
                ));
            }
            // The handle names the retry: an identical call replays the
            // door's recorded outcome instead of charging again, so a
            // second intentional run needs a fresh --request.
            let key = platform_request_key(
                tool,
                query.as_ref(),
                body.as_ref(),
                connection.as_deref(),
                request.as_deref(),
            )?;
            args.insert(
                "operation".into(),
                json!(if connection.is_some() {
                    "connected_read"
                } else {
                    "call"
                }),
            );
            args.insert("tool".into(), json!(tool));
            args.insert("key".into(), json!(key));
            if let Some(connection) = connection {
                args.insert("connectionId".into(), json!(connection));
            }
            if let Some(body) = body {
                args.insert("body".into(), body);
            }
            if let Some(query) = query {
                args.insert("query".into(), query);
            }
        }
        PlatformAction::Stage {
            tool,
            input,
            connection,
            request,
        } => {
            crate::cli::connection::validate_connection_id(connection).map_err(|_| {
                Error::invalid(
                    "platform_call",
                    "connection must be 1-128 of A-Z a-z 0-9 _ -",
                )
            })?;
            if !valid_platform_tool_slug(tool) {
                return Err(Error::invalid(
                    "platform_call",
                    "tool must be 1-128 of a-z 0-9 _ . - starting with a-z or 0-9",
                ));
            }
            let body = crate::cli::platform::parse_platform_input(input)?;
            let key = match request {
                Some(request) => {
                    if !valid_platform_handle(request) {
                        return Err(Error::invalid(
                            "platform_call",
                            "request must be 1-128 of A-Z a-z 0-9 _ . : -",
                        ));
                    }
                    request.clone()
                }
                None => platform_replay_key(tool, None, Some(&body), Some(connection)),
            };
            args.insert("operation".into(), json!("connected_effect"));
            args.insert("tool".into(), json!(tool));
            args.insert("connectionId".into(), json!(connection));
            args.insert("body".into(), body);
            args.insert("key".into(), json!(key));
        }
        PlatformAction::Status {
            request,
            job,
            tool,
            input,
            query,
            connection,
        } => {
            let body = match input {
                Some(input) => Some(crate::cli::platform::parse_platform_input(input)?),
                None => None,
            };
            let query = match query {
                Some(query) => Some(crate::cli::platform::parse_platform_input(query)?),
                None => None,
            };
            if (body.is_some() || query.is_some()) && tool.is_none() {
                return Err(Error::usage(
                    "platform status with --input or --query requires --tool <tool>",
                ));
            }
            if let Some(id) = connection {
                crate::cli::connection::validate_connection_id(id).map_err(|_| {
                    Error::invalid(
                        "platform_status",
                        "connection must be 1-128 of A-Z a-z 0-9 _ -",
                    )
                })?;
                if tool.is_none() || body.is_none() || query.is_some() || job.is_some() {
                    return Err(Error::usage(
                                "connected-read status takes --connection with --tool and --input, and no --query or --job",
                            ));
                }
            }
            let key = match request {
                Some(request) => {
                    if !valid_platform_handle(request) {
                        return Err(Error::invalid(
                            "platform_status",
                            "request must be 1-128 of A-Z a-z 0-9 _ . : -",
                        ));
                    }
                    Some(request.clone())
                }
                None if tool.is_some() => {
                    if body.is_none() && query.is_none() {
                        return Err(Error::usage(
                                    "platform status with --tool needs --request <handle>, or --input/--query to derive the handle",
                                ));
                    }
                    Some(platform_replay_key(
                        tool.as_deref().unwrap_or_default(),
                        query.as_ref(),
                        body.as_ref(),
                        connection.as_deref(),
                    ))
                }
                None => None,
            };
            if let Some(job_id) = job {
                if !valid_media_job_id(job_id) {
                    return Err(Error::invalid(
                        "platform_status",
                        "job must be med_ followed by 1-80 of A-Z a-z 0-9 _ -",
                    ));
                }
                args.insert("jobId".into(), json!(job_id));
            }
            if key.is_none() && job.is_none() {
                return Err(Error::usage(
                            "platform status requires --request <handle>, --job <job-id>, or --tool <tool> with --input/--query",
                        ));
            }
            args.insert("operation".into(), json!("status"));
            if let Some(key) = key {
                args.insert("key".into(), json!(key));
            }
            if let Some(tool) = tool {
                if !valid_platform_tool_slug(tool) {
                    return Err(Error::invalid(
                        "platform_status",
                        "tool must be 1-128 of a-z 0-9 _ . - starting with a-z or 0-9",
                    ));
                }
                args.insert("tool".into(), json!(tool));
            }
            if let Some(body) = body {
                args.insert("body".into(), body);
            }
            if let Some(query) = query {
                args.insert("query".into(), query);
            }
            if let Some(connection) = connection {
                args.insert("connectionId".into(), json!(connection));
            }
        }
        PlatformAction::Artifact { reference, .. } => {
            if !valid_media_artifact_ref(reference) {
                return Err(Error::invalid(
                    "platform_artifact",
                    "artifact ref must be med_<job-id>.<64-lowercase-hex-sha256>",
                ));
            }
            args.insert("operation".into(), json!("artifact"));
            args.insert("ref".into(), json!(reference));
        }
        _ => return Err(unavailable(ctx.command_path)),
    }
    Ok(("platform_call", args))
}
