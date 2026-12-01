//! Hosted agent requests.

use serde_json::{json, Map};

use super::{unavailable, unsupported, Built, Ctx, Result};
use crate::cli::{agent, agent_enroll, agent_profile, AgentAction};

pub(super) fn build(action: &AgentAction, ctx: &Ctx<'_>) -> Result<Built> {
    let mut args = Map::new();
    let verb = match action {
        AgentAction::List {
            all,
            state,
            provider,
            kind,
            project,
            sort,
            limit,
            fields,
            placement: _,
            json: _,
        } => {
            if *all {
                return Err(unsupported(
                    "agent ls",
                    "--all",
                    "a remote list is already the whole board — there is no pane scope to widen",
                ));
            }
            if !project.is_empty() {
                return Err(unsupported(
                    "agent ls",
                    "--project",
                    "the remote read model has no project filter",
                ));
            }
            if sort.is_some() {
                return Err(unsupported(
                    "agent ls",
                    "--sort",
                    "sorting is a local transform",
                ));
            }
            if limit.is_some() {
                return Err(unsupported(
                    "agent ls",
                    "--limit",
                    "truncating is a local transform",
                ));
            }
            if !fields.is_empty() {
                return Err(unsupported(
                    "agent ls",
                    "--fields",
                    "field selection is a local transform",
                ));
            }
            for (key, values) in [("states", state), ("providers", provider), ("kinds", kind)] {
                if !values.is_empty() {
                    args.insert(key.into(), json!(values));
                }
            }
            "agent_list"
        }
        AgentAction::Profiles => "agent_profile_list",
        // `agent roles` is a pure read of a static table, so a hosted org
        // answers it from its pinned copy instead of refusing. It takes no
        // arguments at all.
        AgentAction::Roles => "agent_roles",
        // CAD-2101: the hosted profile verbs. The board owns the field names,
        // limits, revision fence and who may write.
        AgentAction::Profile { action } => {
            let (verb, built) = agent_profile::request(action)?;
            args = built;
            verb
        }
        // CAD-2758 / AOS-739: hosted CLI login enrollment.
        AgentAction::Enroll { action } => {
            let (verb, built) = agent_enroll::request(action);
            args = built;
            verb
        }
        AgentAction::Context { id } => {
            // The id is the board's own `ap_…`; a caller cannot name a path,
            // a verb or an authority field through it.
            args.insert("id".into(), json!(id));
            "agent_profile_context"
        }
        AgentAction::Show {
            alias,
            limit,
            since,
            all,
        } => {
            if since.is_some() {
                return Err(unsupported(
                    "agent show",
                    "--since",
                    "the remote route accepts only alias and limit",
                ));
            }
            args.insert("alias".into(), json!(alias));
            if !*all {
                args.insert(
                    "limit".into(),
                    json!(limit.unwrap_or(agent::DEFAULT_SHOW_MESSAGES)),
                );
            }
            "agent_show"
        }
        _ => return Err(unavailable(ctx.command_path)),
    };
    Ok((verb, args))
}
