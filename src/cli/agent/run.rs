//! Local command dispatch for `cadence agent`.

use std::path::PathBuf;
use std::time::Duration;

use cadence_agent::adapter::registry;
use cadence_agent::client;
use cadence_agent::error::{Error, Result};
use cadence_agent::output::{print_json, print_line};
use serde_json::{json, Value};

use super::super::{
    agent_enroll, agent_profile, attach_agent, atty_stdin, brief_agent, cloud_agent, fenced_next,
    finish_resume, join, list_agents, parse_duration, resume_agent, retain_by_placement,
    shape_rows,
};
use super::{show_params, AgentAction, AgentJoin};

pub(in crate::cli) fn run(state_dir: PathBuf, action: AgentAction) -> Result<i32> {
    let result = match action {
        AgentAction::Register {
            alias,
            provider,
            endpoint,
            cwd,
            role,
            sandbox,
            instructions_file,
            params,
            team_role,
            provider_default_model,
        } => {
            let instructions = match instructions_file {
                Some(path) => Some(std::fs::read_to_string(path)?),
                None => None,
            };
            let mut obj = serde_json::Map::new();
            for kv in &params {
                let (k, v) = kv
                    .split_once('=')
                    .ok_or_else(|| Error::rejected("--param entries must be key=value"))?;
                if k.is_empty() {
                    return Err(Error::rejected("--param key must not be empty"));
                }
                obj.insert(k.to_string(), Value::String(v.to_string()));
            }
            let has_explicit_model = obj.contains_key("model");
            let params_json = (!obj.is_empty()).then(|| Value::Object(obj).to_string());
            // `--provider inbox` is the mailbox registration —
            // the endpoint kind follows the provider, and no
            // working directory is involved.
            let inbox = registry::is_inbox_provider(&provider);
            let endpoint = if inbox && endpoint == registry::DEFAULT_ENDPOINT_KIND {
                registry::INBOX.to_string()
            } else {
                endpoint
            };
            if provider_default_model {
                if has_explicit_model {
                    return Err(Error::invalid(
                        "conflicting_model_policy",
                        "an explicit model cannot be combined with --provider-default-model",
                    ));
                }
                if !registry::supports_model(&provider, &endpoint) {
                    return Err(Error::invalid(
                        "unsupported_model_setting",
                        format!(
                            "provider '{provider}' endpoint '{endpoint}' does not accept a model"
                        ),
                    ));
                }
            }
            let cwd = match cwd {
                Some(c) => c,
                None => std::env::current_dir()?,
            };
            client::rpc(
                &state_dir,
                "agent_register",
                json!({
                    "alias": alias, "provider": provider,
                    "endpoint_kind": endpoint, "cwd": cwd,
                    "role": role, "sandbox": sandbox,
                    "instructions": instructions,
                    "params": params_json,
                    "team_role": team_role,
                    "model_policy": if provider_default_model {
                        Some("provider_default")
                    } else {
                        None::<&str>
                    },
                }),
            )?
        }
        AgentAction::List {
            all,
            state,
            provider,
            kind,
            project,
            sort,
            limit,
            fields,
            placement,
            json: _,
        } => {
            // Stamp rows with their tracker project when the filter or
            // the sort reads it.
            let stamp = !project.is_empty() || sort.as_deref() == Some("project");
            let mut out = list_agents(&state_dir, &state, &provider, &kind, &project, all, stamp)?;
            if let Some(want) = placement {
                retain_by_placement(&mut out, want.placement());
            }
            shape_rows(
                &mut out,
                "agents",
                sort.as_deref(),
                &[
                    ("alias", "alias"),
                    ("state", "state"),
                    ("provider", "provider"),
                    ("kind", "endpoint_kind"),
                    ("role", "role"),
                    ("project", "project"),
                    ("cwd", "cwd"),
                    ("model", "model"),
                ],
                "alias",
                limit,
                &fields,
            )?;
            out
        }
        AgentAction::Show {
            alias,
            limit,
            since,
            all,
        } => {
            let params = show_params(&alias, limit, since, all);
            client::rpc(&state_dir, "agent_show", params)?
        }
        AgentAction::Requests { alias } => {
            client::rpc(&state_dir, "agent_requests", json!({"alias": alias}))?
        }
        AgentAction::Wait {
            alias,
            until,
            timeout,
            message,
        } => {
            // The wait lives on the daemon: pass the bound through and
            // keep this request's deadline above it (bound + 60 s) so a
            // met condition is never cut short and misread as a timeout.
            let bound = parse_duration(&timeout)? as u64;
            let out = client::rpc_timeout(
                &state_dir,
                "agent_wait",
                json!({"alias": alias, "until": until.as_str(),
                       "timeout": bound, "message": message}),
                Duration::from_secs(bound.saturating_add(60)),
            )?;
            print_json(&out);
            return Ok(0);
        }
        AgentAction::Respond {
            alias,
            request,
            decision,
            answers_file,
            reason,
        } => {
            let answers = match answers_file {
                Some(path) => Some(serde_json::from_str::<Value>(&std::fs::read_to_string(
                    path,
                )?)?),
                None => None,
            };
            client::rpc(
                &state_dir,
                "agent_respond",
                json!({"alias": alias, "request": request,
                       "decision": decision, "answers": answers,
                       "reason": reason}),
            )?
        }
        AgentAction::Unfence {
            alias,
            status,
            note,
            no_resume,
        } => {
            let mut result = client::rpc(
                &state_dir,
                "agent_unfence",
                json!({"alias": alias, "status": status.as_str(),
                       "note": note, "resume": !no_resume}),
            )?;
            if no_resume {
                print_json(&result);
                return Ok(0);
            }
            // The daemon waited for the open; surface what it
            // actually did. A failed resume gets the same
            // recovery hint `agent resume` prints.
            let show = client::rpc(&state_dir, "agent_show", json!({"alias": alias}))?;
            let agent = show["agent"].clone();
            result["endpoint"] = agent["endpoint"].clone();
            if result["resumed"] != json!(true) {
                if result["state"] == "attention" {
                    result["next"] = fenced_next(
                        &alias,
                        agent["error"].as_str().unwrap_or_default(),
                        show["unknown"].as_i64().unwrap_or(0),
                    );
                }
                print_json(&result);
                return Ok(0);
            }
            let (provider, kind) = (
                agent["provider"].as_str().unwrap_or_default(),
                agent["endpoint_kind"].as_str().unwrap_or_default(),
            );
            if !registry::attachable(provider, kind) || agent["endpoint"].is_null() {
                print_json(&finish_resume(&state_dir, &alias, result));
                return Ok(0);
            }
            result["next"] = json!({"attach": format!("cadence agent attach {alias}")});
            print_json(&finish_resume(&state_dir, &alias, result));
            if atty_stdin() && std::env::var_os("TMUX").is_none() {
                return attach_agent(&state_dir, &alias, true);
            }
            return attach_agent(&state_dir, &alias, false);
        }
        AgentAction::Stop { alias } => {
            client::rpc(&state_dir, "agent_stop", json!({"alias": alias}))?
        }
        AgentAction::Resume { alias, detach } => {
            return resume_agent(&state_dir, &alias, detach);
        }
        AgentAction::Attach { alias, run } => {
            return attach_agent(&state_dir, &alias, run);
        }
        AgentAction::Ready { alias, force } => {
            // The claimer identity is recorded for audit —
            // CADENCE_ALIAS when the claim came from a pane.
            let by = std::env::var("CADENCE_ALIAS").ok();
            client::rpc_relay(
                &state_dir,
                "agent_ready",
                json!({"alias": alias, "by": by, "force": force}),
            )?
        }
        AgentAction::Probe { alias } => {
            client::rpc(&state_dir, "agent_probe", json!({"alias": alias}))?
        }
        AgentAction::Answer {
            alias,
            choice,
            reason,
        } => {
            let by = std::env::var("CADENCE_ALIAS").ok();
            client::rpc(
                &state_dir,
                "agent_answer",
                json!({"alias": alias, "choice": choice, "by": by, "note": reason}),
            )?
        }
        AgentAction::RecoverSubmit {
            alias,
            message,
            generation,
        } => {
            let out = client::rpc(
                &state_dir,
                "agent_recover_submit",
                json!({"alias": alias, "message": message, "generation": generation}),
            )?;
            print_json(&out);
            return Ok(if out["state"] == "submitted" { 0 } else { 1 });
        }
        AgentAction::Set {
            alias,
            pairs,
            next_launch,
        } => {
            let mut patch = serde_json::Map::new();
            for kv in &pairs {
                match kv.split_once('=') {
                    Some((k, v)) => patch.insert(k.to_string(), Value::String(v.to_string())),
                    // A bare key deletes it from params.
                    None => patch.insert(kv.clone(), Value::Null),
                };
            }
            if patch.is_empty() {
                return Err(Error::rejected(
                    "agent set needs key=value pairs — e.g. \
                     `cadence agent set <alias> auto_ready=verified`",
                ));
            }
            client::rpc(
                &state_dir,
                "agent_set",
                json!({"alias": alias, "patch": patch, "next_launch": next_launch}),
            )?
        }
        AgentAction::Capture { alias } => {
            let out = client::rpc(&state_dir, "agent_capture", json!({"alias": alias}))?;
            if let Some(text) = out["capture"].as_str() {
                print_line(text);
                return Ok(0);
            }
            out
        }
        AgentAction::Instructions { alias, file } => {
            let text = crate::cli::read_master_command_file(
                &state_dir,
                Some(&file),
                cadence_agent::store::MAX_INSTRUCTIONS_BYTES as u64,
            )?;
            let mut out = client::rpc(
                &state_dir,
                "agent_instructions_set",
                json!({"alias": alias, "instructions": text}),
            )?;
            cadence_ops::briefing::deliver_job_update(&state_dir, &alias, &text, &mut out);
            out
        }
        AgentAction::Roles => {
            let roles: Vec<Value> = cadence_agent::agent_roles::ROLES
                .iter()
                .map(|r| json!({"id": r.id, "title": r.title, "job": r.job}))
                .collect();
            print_json(&json!({"roles": roles}));
            return Ok(0);
        }
        AgentAction::Profiles => {
            let list = client::rpc(&state_dir, "agent_list", json!({}))?;
            json!({"profiles": list["profiles"]})
        }
        AgentAction::Context { id } => {
            client::rpc(&state_dir, "agent_profile_context", json!({"id": id}))?
        }
        AgentAction::Profile { action } => {
            return agent_profile::run_native(state_dir, &action);
        }
        AgentAction::Enroll { action } => {
            return agent_enroll::run_native(&action);
        }
        AgentAction::ProposeHire { role, name, job_file } => {
            // The job is read through the master's command-file rules, never
            // a raw read.
            let job = match job_file {
                Some(path) => Some(crate::cli::read_master_command_file(
                    &state_dir,
                    Some(&path),
                    cadence_agent::store::MAX_INSTRUCTIONS_BYTES as u64,
                )?),
                None => None,
            };
            client::rpc(
                &state_dir,
                "hire_propose",
                json!({"role": role, "name": name, "job": job}),
            )?
        }
        AgentAction::Remove { alias, force } => client::rpc(
            &state_dir,
            "agent_remove",
            json!({"alias": alias, "force": force}),
        )?,
        AgentAction::Bootstrap { alias } => {
            let file = brief_agent(&state_dir, &alias, true, None)?;
            print_json(&json!({"alias": alias, "briefing": file,
                               "message": format!("bootstrap-{alias}")}));
            return Ok(0);
        }
        AgentAction::Gc { older_than, force } => {
            let secs = older_than.as_deref().map(parse_duration).transpose()?;
            require_gc_floor(secs, force)?;
            client::rpc(
                &state_dir,
                "agent_gc",
                json!({"older_than": secs, "force": force}),
            )?
        }
        AgentAction::Archive {
            aliases,
            reason,
            plan,
            expected,
        } => {
            if plan {
                client::rpc(
                    &state_dir,
                    "agent_archive_plan",
                    json!({"aliases": aliases}),
                )?
            } else {
                let reason = reason.ok_or_else(|| {
                    Error::usage("agent archive needs --reason (or --plan for a preview)")
                })?;
                let pairs = parse_expected(&expected)?;
                require_same_aliases(&aliases, &pairs)?;
                let entries: Vec<Value> = pairs
                    .iter()
                    .map(|(alias, digest)| json!({"alias": alias, "digest": digest}))
                    .collect();
                client::rpc(
                    &state_dir,
                    "agent_archive",
                    json!({"expected": entries, "reason": reason}),
                )?
            }
        }
        AgentAction::Restore { aliases, expected } => {
            let pairs = parse_expected_revs(&expected)?;
            require_same_aliases(&aliases, &pairs)?;
            let entries: Vec<Value> = pairs
                .iter()
                .map(|(alias, rev)| json!({"alias": alias, "lifecycle_rev": rev}))
                .collect();
            client::rpc(&state_dir, "agent_restore", json!({"expected": entries}))?
        }
        AgentAction::Join { args } => {
            let AgentJoin {
                group,
                provider,
                resume,
                tui,
                detach,
                cwd,
                alias,
                role,
                sandbox,
                instructions_file,
                worktree,
                no_bootstrap,
                auto_ready,
                agents_md,
                model,
                provider_default_model,
                team_role,
                effort,
                approval_policy,
                permission_mode,
                allow,
                bypass,
                turn_idle_secs,
                turn_max_secs,
                broker_approvals,
                permission_timeout_secs,
                cloud,
                cloud_params,
                confine,
                no_confine,
                profile,
            } = *args;
            return join::run(
                state_dir,
                group,
                provider,
                resume,
                tui,
                detach,
                cwd,
                alias,
                role,
                sandbox,
                instructions_file,
                worktree,
                no_bootstrap,
                auto_ready,
                agents_md,
                model,
                provider_default_model,
                team_role,
                effort,
                approval_policy,
                permission_mode,
                allow,
                bypass,
                turn_idle_secs,
                turn_max_secs,
                broker_approvals,
                permission_timeout_secs,
                cloud,
                cloud_params,
                confine,
                no_confine,
                profile,
            );
        }
        AgentAction::Cloud { action } => return cloud_agent::run(state_dir, action),
        AgentAction::Connect {
            cloud: true,
            workspace,
            alias,
            ..
        } => return cloud_agent::connect(state_dir, workspace, alias),
        // Routed before this function by the caller; refused here so a
        // future routing bypass cannot claim locally.
        AgentAction::Connect { .. }
        | AgentAction::Directory { .. }
        | AgentAction::Notify { .. }
        | AgentAction::Inbox { .. }
        | AgentAction::Watch
        | AgentAction::Assignments
        | AgentAction::Disconnect
        | AgentAction::Reassign { .. }
        | AgentAction::ReconcileRelease { .. }
        | AgentAction::Report { .. }
        | AgentAction::Tool { .. } => {
            return Err(Error::usage(
                "agent connect/watch/assignments/disconnect/reassign/reconcile-release/directory/notify/inbox/report/tool require a selected hosted org. Nothing was sent or claimed.",
            ))
        }
    };
    print_json(&result);
    Ok(0)
}

fn parse_expected(pairs: &[String]) -> Result<Vec<(String, String)>> {
    if pairs.is_empty() {
        return Err(Error::usage(
            "agent archive needs --expect alias=digest for every alias",
        ));
    }
    pairs
        .iter()
        .map(|pair| {
            pair.split_once('=')
                .filter(|(alias, digest)| !alias.is_empty() && !digest.is_empty())
                .map(|(alias, digest)| (alias.to_string(), digest.to_string()))
                .ok_or_else(|| Error::usage("--expect must be alias=digest"))
        })
        .collect()
}

fn parse_expected_revs(pairs: &[String]) -> Result<Vec<(String, i64)>> {
    if pairs.is_empty() {
        return Err(Error::usage(
            "agent restore needs --expect-rev alias=lifecycle_rev for every alias",
        ));
    }
    pairs
        .iter()
        .map(|pair| {
            let (alias, rev) = pair
                .split_once('=')
                .ok_or_else(|| Error::usage("--expect-rev must be alias=lifecycle_rev"))?;
            let rev = rev
                .parse::<i64>()
                .map_err(|_| Error::usage("--expect-rev lifecycle_rev must be an integer"))?;
            if alias.is_empty() {
                return Err(Error::usage("--expect-rev needs an alias"));
            }
            Ok((alias.to_string(), rev))
        })
        .collect()
}

fn require_same_aliases<T>(aliases: &[String], pairs: &[(String, T)]) -> Result<()> {
    let positional: std::collections::HashSet<&str> = aliases.iter().map(String::as_str).collect();
    let expected: std::collections::HashSet<&str> =
        pairs.iter().map(|(alias, _)| alias.as_str()).collect();
    if positional != expected {
        return Err(Error::usage(
            "positional aliases and --expect/--expect-rev must name the same set",
        ));
    }
    Ok(())
}

/// CAD-804: the manual sweep honours the same 7-day floor as the timer.
/// A shorter window is refused unless the caller explicitly overrides it;
/// a mistyped `--older-than 1h` is otherwise unrecoverable.
fn require_gc_floor(secs: Option<f64>, force: bool) -> Result<()> {
    if let Some(secs) = secs {
        if secs < cadence_daemon::AGENT_GC_FLOOR_SECS as f64 && !force {
            return Err(Error::rejected(format!(
                "agent gc --older-than {secs}s is below the 7-day floor ({}s) — \
                 pass --force to sweep younger rows",
                cadence_daemon::AGENT_GC_FLOOR_SECS
            )));
        }
    }
    Ok(())
}

#[cfg(test)]
mod gc_floor_tests {
    use super::*;

    #[test]
    fn below_the_floor_requires_force() {
        assert!(require_gc_floor(Some(3600.0), false).is_err());
        assert!(require_gc_floor(Some(3600.0), true).is_ok());
        assert!(require_gc_floor(Some(7.0 * 86_400.0), false).is_ok());
        assert!(require_gc_floor(None, false).is_ok());
    }
}
