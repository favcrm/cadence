use std::collections::{HashMap, HashSet};
use std::path::Path;

use serde_json::{json, Value};

use crate::client;
use crate::error::{Error, Result};
use crate::issue::{board, Pm};
use crate::ui::member_view::redact_agents_payload;
use crate::ui::{operator, read_model};

/// One task assignment enriched with its job context for the board. The
/// join stays exact: agent tasks are joined through the job's task rows and
/// `jobs.issue_id`, never by scanning message text for issue-shaped tokens.
#[derive(Clone)]
pub(crate) struct TaskBinding {
    pub(super) issue: String,
    pub(super) task_state: String,
    pub(super) task_title: Option<String>,
    pub(super) job: String,
    pub(super) job_title: Option<String>,
    pub(super) job_state: String,
}

/// `job_list` as the board reads it: every job, each row carrying its
/// tasks (`task_list`, CAD-325) so bindings need no per-job `job_show`.
pub(crate) fn board_job_list(state_dir: &Path) -> Option<Value> {
    client::rpc(
        state_dir,
        "job_list",
        json!({"all": true, "tasks_detail": true, "open_tasks_only": true}),
    )
    .ok()
}

/// task id → issue/job context for every task that belongs to an
/// issue-bound job.
pub(crate) fn task_issue_map(state_dir: &Path) -> HashMap<String, TaskBinding> {
    match board_job_list(state_dir) {
        Some(list) => task_issue_map_from(state_dir, &list),
        None => HashMap::new(),
    }
}

/// [`task_issue_map`] over a `job_list` already in hand. A row without
/// `task_list` comes from a daemon older than CAD-325 and falls back to
/// that job's `job_show` — the old per-job fan-out, which cost one RPC
/// per issue-bound job ever created on every board read.
pub(crate) fn task_issue_map_from(state_dir: &Path, list: &Value) -> HashMap<String, TaskBinding> {
    let mut map = HashMap::new();
    for job in list["jobs"].as_array().cloned().unwrap_or_default() {
        let Some(issue) = job["issue"].as_str().map(str::to_string) else {
            continue;
        };
        if issue.is_empty() {
            continue;
        }
        let Some(job_id) = job["id"].as_str() else {
            continue;
        };
        let show = if job["task_list"].is_array() {
            json!({"job": {"title": job["title"], "state": job["state"],
                           "tasks": job["task_list"]}})
        } else {
            let Ok(show) = client::rpc(state_dir, "job_show", json!({"job": job_id})) else {
                continue;
            };
            show
        };
        let job_title = show["job"]["title"].as_str().map(str::to_string);
        let job_state = show["job"]["state"]
            .as_str()
            .unwrap_or("unknown")
            .to_string();
        for task in show["job"]["tasks"].as_array().cloned().unwrap_or_default() {
            if let (Some(tid), Some(state)) = (task["id"].as_str(), task["state"].as_str()) {
                map.insert(
                    tid.to_string(),
                    TaskBinding {
                        issue: issue.clone(),
                        task_state: state.to_string(),
                        task_title: task["title"].as_str().map(str::to_string),
                        job: job_id.to_string(),
                        job_title: job_title.clone(),
                        job_state: job_state.clone(),
                    },
                );
            }
        }
    }
    map
}

pub(in crate::ui) struct MemberJobState {
    pub(in crate::ui) bindings: HashMap<String, TaskBinding>,
    pub(in crate::ui) outcomes: board::JobOutcomes,
    pub(in crate::ui) fingerprint: u64,
}

/// Resolve member-visible jobs once for both issue status and task strips.
pub(in crate::ui) fn readable_job_state(
    state_dir: &Path,
    pm: &Pm,
    actor: &str,
    proof: &operator::ReadRelayProof,
) -> Result<MemberJobState> {
    readable_job_state_with_bindings(state_dir, pm, actor, proof, true)
}

fn readable_job_state_with_bindings(
    state_dir: &Path,
    pm: &Pm,
    actor: &str,
    proof: &operator::ReadRelayProof,
    include_bindings: bool,
) -> Result<MemberJobState> {
    crate::issue::write::checked_project_dirs(pm)?;
    let readable = crate::ui::project_policy::readable(pm, actor);
    let mut params = json!({"all": true, "tasks_detail": true});
    proof.attach(&mut params);
    let mut list = client::rpc(state_dir, "job_list", params)?;
    // CAD-2215: a relayed NON-operator answer must carry the daemon's
    // job-scope acknowledgement, added by that same reply after it re-proved
    // the reader's membership, project scope and private-job denials. A
    // daemon without it is a mixed-version daemon that may have ignored the
    // proof and built the global list: that answer is unavailable — never an
    // empty (or full) "success". A proven operator's own relay is exempt,
    // because a full list is correct for it either way. The marker never
    // reaches a client and never enters the fingerprint.
    let relayed = !matches!(proof, operator::ReadRelayProof::Operator);
    let ack = list
        .as_object_mut()
        .and_then(|fields| fields.remove(crate::daemon::jobs_rpc::JOB_SCOPE_FIELD));
    let confirmed =
        ack.as_ref().and_then(Value::as_str) == Some(crate::daemon::jobs_rpc::JOB_SCOPE_ACK);
    if relayed && !confirmed {
        return Err(Error::internal(
            "job scope unavailable — the daemon did not confirm a reader-scoped answer",
        ));
    }
    let jobs = list["jobs"]
        .as_array()
        .ok_or_else(|| Error::internal("job task scope is unavailable"))?;
    if jobs.iter().any(|job| {
        job["issue"].as_str().is_some_and(|issue| !issue.is_empty()) && !job["task_list"].is_array()
    }) {
        return Err(Error::internal("job task scope is unavailable"));
    }
    let mut issue_access = HashMap::new();
    for job in jobs {
        let Some(issue) = job["issue"].as_str().filter(|issue| !issue.is_empty()) else {
            return Err(Error::internal("job issue scope is unavailable"));
        };
        if issue_access.contains_key(issue) {
            continue;
        }
        let admitted = match crate::issue::write::issue_dir(pm, issue) {
            Ok((project, _)) => readable.contains(&project.key),
            Err(Error::Rejected(_)) => false,
            Err(error) => return Err(error),
        };
        issue_access.insert(issue.to_string(), admitted);
    }
    if issue_access.values().any(|admitted| !admitted) {
        return Err(Error::internal("job issue scope changed"));
    }
    Ok(MemberJobState {
        bindings: if include_bindings {
            task_issue_map_from(state_dir, &list)
        } else {
            HashMap::new()
        },
        outcomes: board::outcomes_from_jobs(jobs),
        fingerprint: crate::ui::stream::value_fp(&list),
    })
}

/// Resolve each task through its job and the tracker's current project policy.
pub(in crate::ui) fn readable_task_bindings(
    state_dir: &Path,
    pm: &Pm,
    actor: &str,
    proof: &operator::ReadRelayProof,
) -> Result<HashMap<String, TaskBinding>> {
    Ok(readable_job_state(state_dir, pm, actor, proof)?.bindings)
}

#[derive(PartialEq, Eq)]
pub(in crate::ui) struct MemberAgentScope {
    aliases: HashSet<String>,
    running: HashMap<String, HashSet<String>>,
}

impl MemberAgentScope {
    /// True when the daemon proved this alias visible to the reader. A stream
    /// may name a row — or its tombstone — only for one of these.
    pub(in crate::ui) fn has_alias(&self, alias: &str) -> bool {
        self.aliases.contains(alias)
    }

    /// The daemon-verified aliases this reader may see, for deciding which
    /// thread pages its own stream may speak for.
    pub(in crate::ui) fn aliases(&self) -> impl Iterator<Item = &String> {
        self.aliases.iter()
    }
}

pub(in crate::ui) fn consume_agent_scope(reply: &mut Value, expected: &str) -> bool {
    matches!(
        reply.as_object_mut()
            .and_then(|fields| fields.remove(cadence_core::board_api::READER_SCOPE_FIELD)),
        Some(Value::String(value)) if value == expected
    )
}

/// Ask the daemon to re-verify the reader before projecting cached board rows.
pub(in crate::ui) fn member_agent_scope(
    state_dir: &Path,
    proof: &operator::ReadRelayProof,
) -> Result<MemberAgentScope> {
    let mut params = json!({"board": true});
    proof.attach(&mut params);
    let mut list = client::rpc(state_dir, "agent_list", params)?;
    if !consume_agent_scope(&mut list, cadence_core::board_api::AGENT_LIST_SCOPE_ACK) {
        return Err(Error::rejected("agent read scope is unavailable"));
    }
    let rows = list["agents"]
        .as_array()
        .ok_or_else(|| Error::internal("agent read scope is unavailable"))?;
    let mut scope = MemberAgentScope {
        aliases: HashSet::new(),
        running: HashMap::new(),
    };
    for row in rows {
        let alias = row["alias"]
            .as_str()
            .ok_or_else(|| Error::internal("agent read scope has no alias"))?;
        scope.aliases.insert(alias.to_owned());
        let ids = row["visible_running_messages"]
            .as_array()
            .ok_or_else(|| Error::internal("running message scope is unavailable"))?;
        let mut visible = HashSet::with_capacity(ids.len());
        for id in ids {
            visible.insert(
                id.as_str()
                    .ok_or_else(|| Error::internal("running message scope is malformed"))?
                    .to_string(),
            );
        }
        scope.running.insert(alias.to_string(), visible);
    }
    Ok(scope)
}

/// The daemon's scoped status rule (CAD-2215) over a board row's visible
/// running set: `busy` only when the reader's own work proves it, `null`
/// otherwise — never `idle`, because a hidden project's turn may be running
/// right now. The card's stored `state` comes from the shared operator
/// snapshot, so it is always replaced, never forwarded.
fn visible_agent_state(running: Option<&HashSet<String>>) -> Value {
    match running {
        Some(ids) if !ids.is_empty() => json!("busy"),
        _ => Value::Null,
    }
}

pub(in crate::ui) fn restrict_member_agent_rows(payload: &mut Value, scope: &MemberAgentScope) {
    if let Some(rows) = payload["agents"].as_array_mut() {
        rows.retain(|row| {
            row["alias"]
                .as_str()
                .is_some_and(|alias| scope.aliases.contains(alias))
        });
    }
    if let Some(by_issue) = payload["by_issue"].as_object_mut() {
        for rows in by_issue.values_mut().filter_map(Value::as_array_mut) {
            rows.retain(|row| {
                row["alias"]
                    .as_str()
                    .is_some_and(|alias| scope.aliases.contains(alias))
            });
        }
    }
    if let Some(profiles) = payload["profiles"].as_array_mut() {
        for profile in profiles {
            if let Some(runtimes) = profile["runtimes"].as_array_mut() {
                runtimes.retain(|runtime| {
                    runtime
                        .as_str()
                        .is_some_and(|alias| scope.aliases.contains(alias))
                });
            }
        }
    }
}

/// Filter the operator snapshot's issue strips using the daemon's live
/// member-specific agent and job bindings before any card is serialized.
pub(in crate::ui) fn scope_member_board(
    read: &mut read_model::BoardRead,
    scope: &MemberAgentScope,
    bindings: &HashMap<String, TaskBinding>,
) {
    read.by_issue.retain(|issue, rows| {
        rows.retain(|row| {
            scope.aliases.contains(&row.alias)
                && bindings
                    .get(&row.task)
                    .is_some_and(|binding| binding.issue == *issue)
        });
        for row in rows.iter_mut() {
            if row.message.as_ref().is_some_and(|id| {
                !scope
                    .running
                    .get(&row.alias)
                    .is_some_and(|ids| ids.contains(id))
            }) {
                row.message = None;
            }
            row.resume = None;
            // CAD-2215: the card's strip comes from the shared operator
            // snapshot, so its state is the stored one — replaced with the
            // reader's own proof, exactly as `scope_member_agents` does.
            let state = visible_agent_state(scope.running.get(&row.alias));
            row.state = state.as_str().map(str::to_string);
        }
        !rows.is_empty()
    });
}

/// Preserve the workspace list's scope checks without constructing agent strips.
pub(super) fn readable_search_views(
    state_dir: &Path,
    pm: &Pm,
    actor: &str,
    proof: &operator::ReadRelayProof,
) -> Result<std::sync::Arc<Vec<board::View>>> {
    let jobs = readable_job_state_with_bindings(state_dir, pm, actor, proof, false)?;
    let scope = member_agent_scope(state_dir, proof)?;
    let readable = crate::ui::project_policy::readable(pm, actor);
    let views = read_model::get(state_dir, &pm.dir)
        .search_views(pm, Some((&readable, &jobs.outcomes, jobs.fingerprint)));
    if crate::ui::project_policy::readable(pm, actor) != readable
        || readable_job_state_with_bindings(state_dir, pm, actor, proof, false)?.fingerprint
            != jobs.fingerprint
        || member_agent_scope(state_dir, proof)? != scope
    {
        return Err(Error::rejected("member read scope changed"));
    }
    Ok(views)
}

/// Prove the same member scope around bounded issue-project lookups.
pub(super) fn readable_issue_projects(
    state_dir: &Path,
    pm: &Pm,
    actor: &str,
    proof: &operator::ReadRelayProof,
    ids: &[String],
) -> Result<Value> {
    let jobs = readable_job_state_with_bindings(state_dir, pm, actor, proof, false)?;
    let scope = member_agent_scope(state_dir, proof)?;
    let readable = super::issue_projects::active_readable(pm, actor)?;
    let result = super::issue_projects::resolve(pm, &readable, ids)?;
    if super::issue_projects::active_readable(pm, actor)? != readable
        || readable_job_state_with_bindings(state_dir, pm, actor, proof, false)?.fingerprint
            != jobs.fingerprint
        || member_agent_scope(state_dir, proof)? != scope
    {
        return Err(Error::rejected("member read scope changed"));
    }
    Ok(result)
}

/// Build cards from the current member-visible jobs and agent bindings.
pub(in crate::ui) fn readable_member_board(
    state_dir: &Path,
    pm: &Pm,
    actor: &str,
    proof: &operator::ReadRelayProof,
    project: Option<&str>,
) -> Result<read_model::BoardRead> {
    let jobs = readable_job_state(state_dir, pm, actor, proof)?;
    let scope = member_agent_scope(state_dir, proof)?;
    member_board_over(state_dir, pm, actor, proof, project, &jobs, &scope)
}

/// [`readable_member_board`] over the job and agent scopes a caller already
/// resolved for this read — the stream decides a whole batch of frames from
/// one projection instead of one per frame.
pub(in crate::ui) fn member_board_over(
    state_dir: &Path,
    pm: &Pm,
    actor: &str,
    proof: &operator::ReadRelayProof,
    project: Option<&str>,
    jobs: &MemberJobState,
    scope: &MemberAgentScope,
) -> Result<read_model::BoardRead> {
    let readable = crate::ui::project_policy::readable(pm, actor);
    let mut read = read_model::get(state_dir, &pm.dir).board_readable(
        pm,
        project,
        &readable,
        (&jobs.outcomes, jobs.fingerprint),
    );
    scope_member_board(&mut read, scope, &jobs.bindings);
    if crate::ui::project_policy::readable(pm, actor) != readable
        || readable_job_state(state_dir, pm, actor, proof)?.fingerprint != jobs.fingerprint
        || member_agent_scope(state_dir, proof)? != *scope
    {
        return Err(Error::rejected("member read scope changed"));
    }
    Ok(read)
}

pub(in crate::ui) fn scope_member_agents(
    payload: &mut Value,
    bindings: &HashMap<String, TaskBinding>,
    scope: &MemberAgentScope,
) {
    redact_agents_payload(payload);
    if let Some(rows) = payload["agents"].as_array_mut() {
        for row in rows {
            let allowed_messages = row["alias"]
                .as_str()
                .and_then(|alias| scope.running.get(alias));
            let mut visible = HashSet::new();
            let mut issues = Vec::<String>::new();
            if let Some(tasks) = row["tasks"].as_array_mut() {
                tasks.retain(|task| {
                    let Some(id) = task["task"].as_str() else {
                        return false;
                    };
                    let Some(binding) = bindings.get(id) else {
                        return false;
                    };
                    if task["issue"].as_str() != Some(binding.issue.as_str())
                        || task["job"].as_str() != Some(binding.job.as_str())
                    {
                        return false;
                    }
                    visible.insert(id.to_string());
                    if !issues.contains(&binding.issue) {
                        issues.push(binding.issue.clone());
                    }
                    true
                });
                for task in tasks {
                    if task["message"]["id"].as_str().is_some_and(|id| {
                        !allowed_messages.is_some_and(|messages| messages.contains(id))
                    }) {
                        task["message"] = Value::Null;
                    }
                }
            }
            row["on"] = json!(issues);
            if let Some(messages) = row["running_messages"].as_array_mut() {
                messages.retain(|message| {
                    message["task"]
                        .as_str()
                        .is_some_and(|task| visible.contains(task))
                        && message["id"].as_str().is_some_and(|id| {
                            allowed_messages.is_some_and(|messages| messages.contains(id))
                        })
                });
            }
            let (running, first) = row["running_messages"]
                .as_array()
                .map(|messages| (messages.len(), messages.first().cloned()))
                .unwrap_or_default();
            row["running"] = json!(running);
            row["message"] = first.unwrap_or(Value::Null);
            // CAD-2215: this row was rebuilt from the shared operator
            // snapshot, so its `state` is the stored one, and `dead` turns on
            // the unknown-message fence. Both move on hidden work, so the row
            // gets the daemon's scoped derivation instead.
            row["state"] = visible_agent_state(allowed_messages);
            if let Some(fields) = row.as_object_mut() {
                for key in [
                    "queued",
                    "unread",
                    "oldest_unread_age_secs",
                    "unknown",
                    "parked",
                    "fenced",
                    "recovery",
                    "resume",
                    "resume_hint",
                    "last_activity",
                    "silent_secs",
                    "stalled",
                    "state_label",
                    "event_cursor",
                    "dead",
                ] {
                    fields.remove(key);
                }
            }
        }
    }
    if let Some(by_issue) = payload["by_issue"].as_object_mut() {
        by_issue.retain(|issue, rows| {
            let Some(rows) = rows.as_array_mut() else {
                return false;
            };
            rows.retain(|row| {
                row["task"]
                    .as_str()
                    .and_then(|task| bindings.get(task))
                    .is_some_and(|binding| binding.issue == *issue)
            });
            for row in rows.iter_mut() {
                let allowed = row["alias"]
                    .as_str()
                    .and_then(|alias| scope.running.get(alias));
                if row["message"]
                    .as_str()
                    .is_some_and(|id| !allowed.is_some_and(|messages| messages.contains(id)))
                {
                    row["message"] = Value::Null;
                }
                row["state"] = visible_agent_state(allowed);
            }
            !rows.is_empty()
        });
    }
    if let Some(fields) = payload.as_object_mut() {
        fields.remove("totals");
    }
}

pub(super) fn scope_member_agent_detail(
    detail: &mut Value,
    bindings: &HashMap<String, TaskBinding>,
) {
    detail["agent"] = crate::ui::member_view::member_agent_row(&detail["agent"]);
    if let Some(agent) = detail["agent"].as_object_mut() {
        agent.remove("event_cursor");
    }
    let mut visible = HashSet::new();
    let mut issues = Vec::<String>::new();
    if let Some(tasks) = detail["tasks"].as_array_mut() {
        tasks.retain(|task| {
            let Some(id) = task.as_str() else {
                return false;
            };
            let Some(binding) = bindings.get(id) else {
                return false;
            };
            visible.insert(id.to_string());
            if !issues.contains(&binding.issue) {
                issues.push(binding.issue.clone());
            }
            true
        });
    }
    detail["on"] = json!(issues);
    if let Some(running) = detail["running"].as_array_mut() {
        running.retain(|message| {
            message["task"]
                .as_str()
                .is_some_and(|id| visible.contains(id))
        });
    }
    if let Some(events) = detail["events"].as_array_mut() {
        events.retain(|event| {
            event["task_id"]
                .as_str()
                .is_some_and(|id| visible.contains(id))
        });
        for event in events {
            if let Some(payload) = event["payload"].as_object_mut() {
                payload.remove("message");
                payload.remove("turn_id");
            }
        }
    }
    if let Some(fields) = detail.as_object_mut() {
        for key in ["queued", "unknown", "fenced", "recovery", "resume", "stats"] {
            fields.remove(key);
        }
    }
}
