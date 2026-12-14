use std::collections::BTreeMap;
use std::path::Path;

use cadence_core::board_api::{
    AgentRow, AgentTask, AgentTotals, AgentsPayload, CardAgent, DaemonReach, RunningMessage,
};
use serde_json::{json, Value};

use super::member_scope::{consume_agent_scope, task_issue_map, task_issue_map_from};
use crate::adapter::registry;
use crate::client;
use crate::doctor::host::redact_argv;
use crate::ui::member_view::{member_event, member_running_item};
use crate::ui::operator;

/// Keep an ad-hoc current-message description useful without putting the
/// queued prompt or provider credentials in browser JSON. The shared argv
/// scrubber handles credential-shaped flags, headers, URIs and token forms;
/// the character cap keeps one large prompt from becoming an agent row.
pub(crate) fn current_message_summary(m: &Value) -> Option<String> {
    let body = m["body"].as_str()?.trim();
    if body.is_empty() {
        return None;
    }
    let head: String = body.chars().take(512).collect();
    let tokens: Vec<String> = head.split_whitespace().map(str::to_string).collect();
    let safe = redact_argv(&tokens);
    if safe.is_empty() {
        return None;
    }
    let mut summary: String = safe.chars().take(180).collect();
    if safe.chars().count() > 180 {
        summary.push('…');
    }
    Some(summary)
}

/// One running message reduced for the board: id, task and a bounded
/// redacted description for ad-hoc current work. Never the turn token:
/// it is `message_report`'s credential and the board serves any local
/// HTTP caller (CAD-375; the daemon withholds it from the board's own
/// connection too).
pub(crate) fn running_json(m: &Value) -> Value {
    serde_json::to_value(RunningMessage {
        id: m["id"].clone(),
        task: m["task_id"].clone(),
        created: m["created"].clone(),
        summary: current_message_summary(m),
    })
    .expect("running message serializes")
}

pub(crate) fn agent_activity_seconds(value: &Value) -> Option<f64> {
    let seconds = if let Some(seconds) = value.as_f64() {
        seconds
    } else {
        let source = value.as_str()?;
        // Reuse the issue parser for calendar validation, then account for
        // fractional seconds and an optional RFC 3339 timezone offset.
        let base = source.get(..19)?;
        let mut suffix = source.get(19..)?;
        let epoch = crate::issue::time::parse_iso(&format!("{base}Z"))? as f64;
        let fraction = if let Some(rest) = suffix.strip_prefix('.') {
            let digits = rest.bytes().take_while(u8::is_ascii_digit).count();
            if digits == 0 {
                return None;
            }
            let (part, zone) = rest.split_at(digits);
            suffix = zone;
            format!("0.{part}").parse::<f64>().ok()?
        } else {
            0.0
        };
        let offset = if suffix == "Z" {
            0
        } else {
            let bytes = suffix.as_bytes();
            if bytes.len() != 6 || !matches!(bytes[0], b'+' | b'-') || bytes[3] != b':' {
                return None;
            }
            let hours = suffix.get(1..3)?.parse::<i64>().ok()?;
            let minutes = suffix.get(4..6)?.parse::<i64>().ok()?;
            if hours > 23 || minutes > 59 {
                return None;
            }
            let direction = if bytes[0] == b'+' { 1 } else { -1 };
            direction * (hours * 3600 + minutes * 60)
        };
        epoch + fraction - offset as f64
    };
    (seconds.is_finite() && seconds > 0.0 && seconds <= 8.64e12).then_some(seconds)
}

pub(crate) enum AgentReadError {
    Unavailable,
    Daemon(String),
}

/// The tail of an agent's event log for the agent page — the last `n`
/// events via the daemon's `agent_events` RPC (the one the CLI long-polls).
/// An operator sees an `events_error` for a failed read; a member cannot
/// receive the earlier detail when its scoped event read fails.
pub(crate) fn agent_events_tail(
    state_dir: &Path,
    alias: &str,
    cursor: i64,
    n: i64,
    proof: Option<&operator::ReadRelayProof>,
) -> std::result::Result<Vec<Value>, AgentReadError> {
    let mut params = if proof.is_some() {
        json!({"alias": alias, "tail": true,
            "cursor_format": cadence_core::board_api::AGENT_EVENTS_CURSOR_FORMAT})
    } else {
        json!({"alias": alias, "after": (cursor - n).max(0)})
    };
    if let Some(proof) = proof {
        proof.attach(&mut params);
    }
    let mut reply = client::rpc(state_dir, "agent_events", params)
        .map_err(|e| AgentReadError::Daemon(e.to_string()))?;
    if proof.is_some()
        && !consume_agent_scope(&mut reply, cadence_core::board_api::AGENT_EVENTS_SCOPE_ACK)
    {
        return Err(AgentReadError::Unavailable);
    }
    let mut events = reply["events"].as_array().cloned().ok_or_else(|| {
        if proof.is_some() {
            AgentReadError::Unavailable
        } else {
            AgentReadError::Daemon("agent events are unavailable".to_string())
        }
    })?;
    if proof.is_some()
        && events.iter().any(|event| {
            event.get("seq").is_some()
                || event.get("event_seq").is_some()
                || event
                    .get("id")
                    .and_then(Value::as_str)
                    .is_none_or(str::is_empty)
                || event
                    .get("cursor")
                    .and_then(Value::as_str)
                    .is_none_or(str::is_empty)
        })
    {
        return Err(AgentReadError::Unavailable);
    }
    if proof.is_some() {
        let start = events.len().saturating_sub(n.max(0) as usize);
        events.drain(..start);
        Ok(events)
    } else {
        Ok(events
            .into_iter()
            .filter(|e| e["seq"].as_i64().unwrap_or(0) > cursor - n)
            .collect())
    }
}

/// What the board needs from the daemon — agent rows enriched with the
/// exact task/issue binding, plus the per-agent queue/fence counts and
/// the per-issue agent map for cards and drawers.
/// `daemon: "unreachable"` instead of a 500 when the socket is down:
/// the board still renders. Built from an `agent_list` asked with
/// `board: true` and a [`board_job_list`] — the read model fetches both
/// once and shares the job list with the cards' job outcomes.
#[cfg(test)]
pub(crate) fn agents_payload_from(
    state_dir: &Path,
    list: Option<&Value>,
    jobs: Option<&Value>,
) -> Value {
    serde_json::to_value(agents_payload_typed(state_dir, list, jobs)).expect("agents serialize")
}

pub(crate) fn agents_payload_typed(
    state_dir: &Path,
    list: Option<&Value>,
    jobs: Option<&Value>,
) -> AgentsPayload {
    let Some(list) = list else {
        return AgentsPayload {
            daemon: DaemonReach::Unreachable,
            agents: vec![],
            totals: None,
            by_issue: BTreeMap::new(),
            profiles: vec![],
        };
    };
    let task_map = jobs
        .map(|jobs| task_issue_map_from(state_dir, jobs))
        .unwrap_or_default();
    let agents = list["agents"].as_array().map(Vec::as_slice).unwrap_or(&[]);
    let mut out = Vec::new();
    let mut by_issue: BTreeMap<String, Vec<CardAgent>> = BTreeMap::new();
    let mut totals = AgentTotals::default();
    for agent in agents {
        let alias = agent["alias"].as_str().unwrap_or_default();
        let provider = agent["provider"].as_str().unwrap_or_default();
        let kind = agent["endpoint_kind"].as_str().unwrap_or_default();
        let resume = registry::resume_command(
            provider,
            kind,
            agent["thread_id"].as_str().unwrap_or_default(),
            agent["session_id"].as_str().unwrap_or_default(),
            agent["endpoint"].as_str().unwrap_or_default(),
        );
        // The fields the daemon reports on every row, mailbox or worker.
        let base = AgentRow {
            alias: alias.to_string(),
            provider: agent["provider"].as_str().map(str::to_string),
            endpoint_kind: agent["endpoint_kind"].as_str().map(str::to_string),
            role: agent["role"].clone(),
            team_role: agent["team_role"].clone(),
            model_selection: agent["model_selection"].clone(),
            model_lookup_role: agent["model_lookup_role"].clone(),
            // Preserve provider evidence so the UI can distinguish a
            // confirmed effective model from a requested/configured one.
            model: agent["model"].clone(),
            model_reported: agent["model_reported"].clone(),
            model_configured: agent["model_configured"].clone(),
            model_source: agent["model_source"].clone(),
            effort: agent["effort"].clone(),
            effort_reported: agent["effort_reported"].clone(),
            effort_source: agent["effort_source"].clone(),
            effort_applicable: agent["effort_applicable"].clone(),
            // Quota integrations can add this account/pool-scoped view;
            // absent data stays absent and is rendered unavailable below.
            quota: agent["quota"].clone(),
            usage_limit: agent["usage_limit"].clone(),
            group: agent["params"]["upstream"]
                .as_str()
                .unwrap_or(alias)
                .to_string(),
            group_root: agent["params"]["upstream"].is_null(),
            dead: agent["dead"].as_bool(),
            ..AgentRow::default()
        };
        // Mailboxes are not workers — they still appear on the Agents
        // screen (as kind "inbox") but never count as busy/fenced.
        if registry::placement(provider, kind) == registry::Placement::Queue {
            totals.inboxes += 1;
            // CAD-480: the mailbox's unread backlog and its oldest
            // unread age are the row's queue evidence — the daemon
            // computes both in `agent.inbox`.
            let unread = agent["inbox"]["queued"].as_i64().unwrap_or(0);
            totals.queued += unread;
            out.push(AgentRow {
                state: Some("inbox".to_string()),
                queued: unread,
                unread: Some(unread),
                oldest_unread_age_secs: Some(agent["inbox"]["oldest_age_secs"].clone()),
                inbox: Some(true),
                ..base
            });
            continue;
        }
        // A CAD-325 daemon folds the show slice into the row (`board`);
        // an older one answers it per agent.
        let show = match &agent["board"] {
            board if board.is_object() => Ok(board.clone()),
            _ => client::rpc(state_dir, "agent_show", json!({"alias": alias})),
        };
        let (mut running, mut parked) = (0i64, 0i64);
        let mut running_msgs: Vec<Value> = Vec::new();
        let mut last_activity = Value::Null;
        let mut latest_activity = 0.0;
        let (queued, unknown, cursor) = match &show {
            Ok(show) => {
                for m in show["messages"].as_array().cloned().unwrap_or_default() {
                    for ts in ["completed", "started", "created"] {
                        let at = &m[ts];
                        if let Some(seconds) = agent_activity_seconds(at) {
                            if seconds > latest_activity {
                                latest_activity = seconds;
                                last_activity = at.clone();
                            }
                        }
                    }
                    match m["state"].as_str() {
                        Some("running") => {
                            running += 1;
                            running_msgs.push(running_json(&m));
                        }
                        _ => {
                            if m["result"]["via"].as_str() == Some("pty_render_miss") {
                                parked += 1;
                            }
                        }
                    }
                }
                if let Some(n) = show["parked"].as_i64() {
                    parked = n;
                }
                (
                    show["queued"].as_i64().unwrap_or(0),
                    show["unknown"].as_i64().unwrap_or(0),
                    show["event_cursor"].as_i64().unwrap_or(0),
                )
            }
            Err(_) => (0, 0, 0),
        };
        // Exact binding: the agent's assigned tasks joined through
        // `jobs.issue_id`. A running kickoff's task is the live one.
        let mut on: Vec<String> = Vec::new();
        let mut bound: Vec<AgentTask> = Vec::new();
        for tid in agent["tasks"].as_array().cloned().unwrap_or_default() {
            let Some(tid) = tid.as_str() else { continue };
            let Some(binding) = task_map.get(tid) else {
                continue;
            };
            if !on.contains(&binding.issue) {
                on.push(binding.issue.clone());
            }
            let message = running_msgs
                .iter()
                .find(|m| m["task"].as_str() == Some(tid))
                .cloned()
                .unwrap_or(Value::Null);
            by_issue
                .entry(binding.issue.clone())
                .or_default()
                .push(CardAgent {
                    alias: alias.to_string(),
                    task: tid.to_string(),
                    task_state: binding.task_state.clone(),
                    state: agent["state"].as_str().map(str::to_string),
                    message: message["id"].as_str().map(str::to_string),
                    resume: resume.clone(),
                });
            bound.push(AgentTask {
                task: tid.to_string(),
                task_state: binding.task_state.clone(),
                title: binding.task_title.clone(),
                issue: binding.issue.clone(),
                job: binding.job.clone(),
                job_title: binding.job_title.clone(),
                job_state: binding.job_state.clone(),
                message,
            });
        }
        let fenced = unknown > 0 || agent["state"].as_str() == Some("attention");
        totals.running += running;
        totals.queued += queued;
        totals.parked += parked;
        if fenced {
            totals.fenced += 1;
        }
        // The daemon's own fence text already names the recovery path —
        // the board renders it as copyable code, verbatim.
        let recovery = if fenced {
            agent["error"].as_str().map(str::to_string)
        } else {
            None
        };
        out.push(AgentRow {
            // CAD-1752: only the catalogue identity of a hire, never the
            // whole params object - this list goes to every viewer.
            catalogue: Some(agent["params"]["catalogue"].clone()),
            look: Some(agent["params"]["look"].clone()),
            kind: Some(agent["params"]["kind"].clone()),
            state: agent["state"].as_str().map(str::to_string),
            running,
            queued,
            unknown,
            parked,
            fenced,
            on,
            tasks: bound,
            message: running_msgs.first().cloned().unwrap_or(Value::Null),
            running_messages: Some(running_msgs),
            recovery: Some(recovery),
            resume: Some(resume),
            resume_hint: Some("after stop".to_string()),
            last_activity: Some(last_activity),
            silent_secs: Some(agent["silent_secs"].clone()),
            stalled: Some(agent["stalled"].clone()),
            // CAD-96: `stopped (auto, idle 72m)` — null unless auto-stopped.
            state_label: Some(agent["state_label"].clone()),
            event_cursor: Some(cursor),
            ..base
        });
    }
    AgentsPayload {
        daemon: DaemonReach::Reachable,
        agents: out,
        totals: Some(totals),
        by_issue,
        profiles: list["profiles"].as_array().cloned().unwrap_or_default(),
    }
}

/// `/api/agents/<alias>` — the drawer detail: the daemon's own
/// `agent_show` plus the last 20 events and the recovery/resume
/// commands the row chips hinted at.
///
/// CAD-1221: agent-local work only. `active_only` brings the rows the
/// drawer shows (running ones), never the full message history, and
/// `task_bindings` brings this alias's tasks with their issues from one
/// join on this alias's rows. The fleet's `agent_list` and `job_list`
/// are read only for a daemon that predates `task_bindings`.
pub(crate) fn agent_detail(
    state_dir: &Path,
    alias: &str,
    operator: bool,
    proof: &operator::ReadRelayProof,
    #[cfg(test)] after_show: Option<&crate::ui::AgentDetailReadHook>,
) -> std::result::Result<Value, AgentReadError> {
    // CAD-1752: the saved job text is the operator's to read; a member's
    // detail never carries `instructions`.
    let mut params = json!({"alias": alias, "active_only": true,
        "include_catalogue_instructions": operator,
        "include_profile_instructions": operator, "include_stats": true});
    proof.attach(&mut params);
    let mut show = client::rpc(state_dir, "agent_show", params)
        .map_err(|e| AgentReadError::Daemon(e.to_string()))?;
    if !operator && !consume_agent_scope(&mut show, cadence_core::board_api::AGENT_SHOW_SCOPE_ACK) {
        return Err(AgentReadError::Unavailable);
    }
    #[cfg(test)]
    if !operator {
        if let Some(hook) = after_show {
            hook(alias);
        }
    }
    let agent = &show["agent"];
    let cursor = show["event_cursor"].as_i64().unwrap_or(0);
    let (events, events_error) =
        match agent_events_tail(state_dir, alias, cursor, 20, (!operator).then_some(proof)) {
            Ok(events) if operator => (events, None),
            // A non-operator (fail closed) gets only the allowlisted fields.
            Ok(events) => (events.iter().map(member_event).collect(), None),
            Err(AgentReadError::Unavailable) => return Err(AgentReadError::Unavailable),
            Err(AgentReadError::Daemon(error)) if operator => (Vec::new(), Some(error)),
            Err(AgentReadError::Daemon(_)) => return Err(AgentReadError::Unavailable),
        };
    let provider = agent["provider"].as_str().unwrap_or_default();
    let kind = agent["endpoint_kind"].as_str().unwrap_or_default();
    let running: Vec<Value> = show["messages"]
        .as_array()
        .cloned()
        .unwrap_or_default()
        .iter()
        .filter(|m| m["state"].as_str() == Some("running"))
        // The operator keeps the bounded description; anyone else (fail
        // closed) gets ids, state and timing only.
        .map(|m| {
            if operator {
                running_json(m)
            } else {
                member_running_item(m)
            }
        })
        .collect();
    // CAD-2215: a fence is `attention` or an unreconciled `unknown` row, and a
    // scoped `agent_show` reports neither. A non-operator therefore gets
    // `null` (unavailable), never a fabricated `false`.
    let fenced = operator.then(|| {
        show["unknown"].as_i64().unwrap_or(0) > 0 || agent["state"].as_str() == Some("attention")
    });
    let (tasks, issues) = match show["task_bindings"].as_array() {
        Some(rows) => task_binding_view(rows),
        None if !operator => return Err(AgentReadError::Unavailable),
        None => legacy_task_view(state_dir, alias),
    };
    let (native_skills, native_tools) = if operator {
        let params_opt = agent.get("params").filter(|v| v.is_object());
        let skills_json = if registry::supports_per_agent_skills(provider, kind) {
            let configured_skills: Option<Vec<String>> = params_opt
                .and_then(|p| p.get("skills"))
                .and_then(Value::as_array)
                .map(|arr| {
                    arr.iter()
                        .filter_map(Value::as_str)
                        .map(str::to_string)
                        .collect()
                });
            // Loaded skill evidence comes strictly from runtime-reported
            // `loaded_skills` on the live session, never from installed files.
            let loaded_skills: Option<Vec<String>> = agent
                .get("loaded_skills")
                .and_then(Value::as_array)
                .map(|arr| {
                    arr.iter()
                        .filter_map(Value::as_str)
                        .map(str::to_string)
                        .collect()
                });
            let skills: Vec<Value> = crate::skill::bundled_catalog()
                .into_iter()
                .map(|mut item| {
                    let name = item["name"].as_str().unwrap_or_default().to_string();
                    let required = item["required"].as_bool().unwrap_or(false);
                    let enabled = required
                        || configured_skills
                            .as_ref()
                            .map(|list| list.iter().any(|s| s == &name))
                            .unwrap_or(true);
                    let loaded = loaded_skills
                        .as_ref()
                        .map(|list| list.iter().any(|s| s == &name));
                    item["enabled"] = json!(enabled);
                    item["loaded"] = json!(loaded);
                    item["applies"] = json!("next_launch");
                    item
                })
                .collect();
            json!(skills)
        } else {
            Value::Null
        };
        let tools = registry::native_tools_json(provider, kind, params_opt);
        (skills_json, json!(tools))
    } else {
        (Value::Null, Value::Null)
    };
    Ok(json!({
        "agent": agent,
        "queued": show["queued"],
        "unknown": show["unknown"],
        "running": running,
        "events": events,
        "events_error": events_error,
        "fenced": fenced,
        "recovery": match fenced {
            Some(true) => agent["error"].clone(),
            _ => Value::Null,
        },
        "resume": registry::resume_command(
            provider, kind,
            agent["thread_id"].as_str().unwrap_or_default(),
            agent["session_id"].as_str().unwrap_or_default(),
            agent["endpoint"].as_str().unwrap_or_default(),
        ),
        "tasks": tasks,
        "on": issues,
        "stats": show["stats"],
        "native_skills": native_skills,
        "native_tools": native_tools,
    }))
}

/// The drawer's `tasks` (the alias's non-terminal task ids, as
/// `agent_list` lists them) and `on` (distinct issues its tasks bind to,
/// first-seen order) from an `agent show` `task_bindings` array.
pub(super) fn task_binding_view(rows: &[Value]) -> (Value, Vec<String>) {
    let mut tasks: Vec<Value> = Vec::new();
    let mut issues: Vec<String> = Vec::new();
    for row in rows {
        if let Some(id) = row["id"].as_str() {
            tasks.push(json!(id));
        }
        if let Some(issue) = row["issue"].as_str().filter(|i| !i.is_empty()) {
            if !issues.iter().any(|known| known == issue) {
                issues.push(issue.to_string());
            }
        }
    }
    (Value::Array(tasks), issues)
}

/// Pre-CAD-1221 daemons answer `agent show` without `task_bindings`: the
/// alias's ids come from the fleet's `agent_list` row and the issues from
/// the fleet's `job_list`. Only that daemon pays for the fleet reads.
fn legacy_task_view(state_dir: &Path, alias: &str) -> (Value, Vec<String>) {
    let tasks = client::rpc(state_dir, "agent_list", json!({}))
        .ok()
        .and_then(|l| {
            l["agents"]
                .as_array()
                .cloned()
                .unwrap_or_default()
                .into_iter()
                .find(|a| a["alias"].as_str() == Some(alias))
        })
        .map(|a| a["tasks"].clone())
        .unwrap_or(json!([]));
    let task_map = task_issue_map(state_dir);
    let mut issues: Vec<String> = Vec::new();
    for t in tasks.as_array().cloned().unwrap_or_default() {
        if let Some(binding) = t.as_str().and_then(|tid| task_map.get(tid)) {
            if !issues.contains(&binding.issue) {
                issues.push(binding.issue.clone());
            }
        }
    }
    (tasks, issues)
}
