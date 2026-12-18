//! Jobs, tasks and verdicts.

use crate::adapter::registry;
use crate::error::{Error, Result};
use crate::proto::identifier;
use crate::task_acceptance;
use rusqlite::params;
use serde_json::{json, Value};
use std::collections::{BTreeMap, HashMap};
use uuid::Uuid;

use super::agents::Agent;
use super::assistants::AssistDispatchExpect;
use super::kickoff::{check_commit_sha, criteria_too_long, flatten_controls, kickoff_body};
use super::messages::{row_message, Message, Priority};
use super::StoreConn;
use super::{is_task_terminal, is_terminal, now, take_bytes, Sender, Store};

mod dispatch_and_verdicts;
const OPEN_JOB_FOR_ISSUE: &str =
    "SELECT id FROM jobs WHERE issue_id=? AND state NOT IN ('done','cancelled','failed')";

/// CAD-1239: an archived worker cannot be assigned new work or have a
/// terminal task reopened onto it. Runs inside the assignment transaction.
fn refuse_archived_assignee(worker: &Agent) -> Result<()> {
    if worker.archived_at.is_some() {
        return Err(Error::rejected(format!(
            "Agent '{}' is archived — it cannot take an assignment",
            worker.alias
        )));
    }
    Ok(())
}

/// The `jobs.state` vocabulary for `job list --state`.
pub const JOB_STATES: &[&str] = &["draft", "open", "done", "failed", "cancelled"];

/// A job: the rollup container binding a spec, a PM (group root) and a
/// set of tasks. `state`: `draft|open|done|failed|cancelled`.
#[derive(Debug, Clone, PartialEq)]
pub struct Job {
    pub id: String,
    pub title: Option<String>,
    pub spec_path: String,
    pub spec_sha256: Option<String>,
    pub pm_alias: String,
    /// Board issue (`<PREFIX>-<n>`), grammar-validated only — the
    /// daemon never reads the board filesystem.
    pub issue_id: Option<String>,
    pub repo: Option<String>,
    pub base_ref: Option<String>,
    pub state: String,
    pub max_revisions: i64,
    /// Silence budget for turns this job's kickoffs start: over it the
    /// turn is reported stalled. NULL → the assignee's `stall_secs`
    /// param, then the daemon default.
    pub stall_secs: Option<i64>,
    pub error: Option<String>,
    pub created: f64,
    pub updated: f64,
}

/// A non-terminal task assigned to an alias with its job's binding:
/// `issue` is the job's issue (`None` when unbound); `job_title` and
/// `job_state` are `None` only if the job row is missing.
#[derive(Debug, Clone)]
pub struct AssigneeTask {
    pub task: Task,
    pub issue: Option<String>,
    pub job_title: Option<String>,
    pub job_state: Option<String>,
}

type JobTaskCounts = HashMap<String, BTreeMap<String, i64>>;

/// [`Store::job_task_summary`]: per-job task counts by state and task lists.
#[derive(Default)]
pub struct JobTaskSummary {
    pub counts: JobTaskCounts,
    pub lists: HashMap<String, Vec<Task>>,
}

/// The task detail exposed by `job_list`; other task fields stay in the store.
#[derive(serde::Serialize)]
pub struct JobListTask {
    pub id: String,
    pub state: String,
    pub title: Option<String>,
}

pub struct JobListTaskSummary {
    pub counts: JobTaskCounts,
    pub lists: HashMap<String, Vec<JobListTask>>,
}

/// A task: the dispatch/QA unit inside a job. `revision` counts
/// attempts; each attempt is one kickoff message (`dispatch_message`).
#[derive(Debug, Clone, PartialEq)]
pub struct Task {
    pub id: String,
    pub job_id: String,
    pub title: Option<String>,
    pub role: String,
    pub assignee: Option<String>,
    pub spec_path: Option<String>,
    pub acceptance: Option<String>,
    pub worktree: Option<String>,
    pub branch: Option<String>,
    pub base_sha: Option<String>,
    /// The worker's reported commit for the current revision — the
    /// only SHA a verdict may name. NULL until reported.
    pub head_sha: Option<String>,
    pub state: String,
    pub revision: i64,
    pub dispatch_message: Option<String>,
    pub error: Option<String>,
    pub created: f64,
    pub updated: f64,
}

/// One durable dispatch/report event for a task. `None` means the field
/// was missing or the payload was unreadable — never a value to guess at.
#[derive(Clone, Debug)]
#[doc(hidden)]
pub struct TaskHistoryEvent {
    pub kind: String,
    pub alias: String,
    pub task: Option<String>,
    pub job: Option<String>,
    pub revision: Option<i64>,
    pub message: Option<String>,
    pub assignee: Option<String>,
    /// `Some(None)` is an explicitly recorded null (a legitimate SHA-less
    /// completion); `None` means the field was absent. `sha_bad` marks a
    /// field present with a non-string, non-null type.
    pub sha: Option<Option<String>>,
    pub sha_bad: bool,
    /// The project bound at dispatch. `None` on a pre-cutover or corrupt
    /// event — historical recovery refuses rather than rebinding.
    pub project: Option<String>,
}

/// A verdict: the QA record bound to one exact `(task, revision, sha)`.
/// Rows are append-only — re-dispatch starts a new revision and old
/// verdicts remain as the audit trail.
#[derive(Debug, Clone)]
pub struct Verdict {
    pub seq: i64,
    pub task_id: String,
    pub revision: i64,
    pub sha: String,
    pub verdict: String,
    pub reviewer: String,
    pub evidence: Option<Value>,
    pub message: Option<String>,
    /// The CLI's worktree-verification result (`{checked, skipped}`)
    /// bound to this verdict — NULL on unscoped tasks and on verdicts
    /// recorded before CAD-51.
    pub verify: Option<Value>,
    pub created: f64,
}

/// The verdict that applies to `revision`: the highest `seq` among rows
/// for that revision. A later reopen can leave higher revision numbers
/// in the history; those are not the current verdict.
pub fn current_verdict(revision: i64, verdicts: &[Verdict]) -> Option<&Verdict> {
    verdicts
        .iter()
        .filter(|v| v.revision == revision)
        .max_by_key(|v| v.seq)
}

fn row_job(row: &rusqlite::Row) -> rusqlite::Result<Job> {
    Ok(Job {
        id: row.get("id")?,
        title: row.get("title")?,
        spec_path: row.get("spec_path")?,
        spec_sha256: row.get("spec_sha256")?,
        pm_alias: row.get("pm_alias")?,
        issue_id: row.get("issue_id")?,
        repo: row.get("repo")?,
        base_ref: row.get("base_ref")?,
        state: row.get("state")?,
        max_revisions: row.get("max_revisions")?,
        stall_secs: row.get("stall_secs")?,
        error: row.get("error")?,
        created: row.get("created")?,
        updated: row.get("updated")?,
    })
}

fn row_task(row: &rusqlite::Row) -> rusqlite::Result<Task> {
    Ok(Task {
        id: row.get("id")?,
        job_id: row.get("job_id")?,
        title: row.get("title")?,
        role: row.get("role")?,
        assignee: row.get("assignee")?,
        spec_path: row.get("spec_path")?,
        acceptance: row.get("acceptance")?,
        worktree: row.get("worktree")?,
        branch: row.get("branch")?,
        base_sha: row.get("base_sha")?,
        head_sha: row.get("head_sha")?,
        state: row.get("state")?,
        revision: row.get("revision")?,
        dispatch_message: row.get("dispatch_message")?,
        error: row.get("error")?,
        created: row.get("created")?,
        updated: row.get("updated")?,
    })
}

fn job_task_counts(conn: &impl StoreConn) -> Result<JobTaskCounts> {
    let mut counts = JobTaskCounts::new();
    for (job, state, n) in conn.query_vec(
        "SELECT job_id, state, COUNT(*) FROM tasks GROUP BY job_id, state",
        [],
        |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
    )? {
        counts.entry(job).or_default().insert(state, n);
    }
    Ok(counts)
}

fn row_verdict(row: &rusqlite::Row) -> rusqlite::Result<Verdict> {
    let evidence: Option<String> = row.get("evidence")?;
    let verify: Option<String> = row.get("verify")?;
    Ok(Verdict {
        seq: row.get("seq")?,
        task_id: row.get("task_id")?,
        revision: row.get("revision")?,
        sha: row.get("sha")?,
        verdict: row.get("verdict")?,
        reviewer: row.get("reviewer")?,
        evidence: evidence.and_then(|e| serde_json::from_str(&e).ok()),
        message: row.get("message")?,
        verify: verify.and_then(|v| serde_json::from_str(&v).ok()),
        created: row.get("created")?,
    })
}

impl Job {
    pub fn to_json(&self) -> Value {
        json!({
            "id": self.id, "title": self.title, "spec_path": self.spec_path,
            "spec_sha256": self.spec_sha256, "pm": self.pm_alias,
            "issue": self.issue_id, "repo": self.repo, "base_ref": self.base_ref,
            "state": self.state, "max_revisions": self.max_revisions,
            "stall_secs": self.stall_secs,
            "error": self.error, "created": self.created, "updated": self.updated,
        })
    }
}

impl Task {
    pub fn to_json(&self) -> Value {
        json!({
            "id": self.id, "job": self.job_id, "title": self.title,
            "role": self.role, "assignee": self.assignee,
            "spec_path": self.spec_path, "acceptance": self.acceptance,
            "worktree": self.worktree, "branch": self.branch,
            "base_sha": self.base_sha, "head_sha": self.head_sha,
            "state": self.state, "revision": self.revision,
            "dispatch_message": self.dispatch_message, "error": self.error,
            "created": self.created, "updated": self.updated,
        })
    }
}

impl Verdict {
    pub fn to_json(&self) -> Value {
        json!({
            "seq": self.seq, "task": self.task_id, "revision": self.revision,
            "sha": self.sha, "verdict": self.verdict,
            "reviewer": self.reviewer, "evidence": self.evidence,
            "message": self.message, "verify": self.verify,
            "created": self.created,
        })
    }
}

/// A pre-dispatch snapshot: the exact native task/job/worker inputs and
/// proposed kickoff revision/id. Capture source bytes outside the write
/// transaction, then fence this snapshot when admitting the prepared delivery.
pub struct DispatchPlan {
    pub task: Task,
    pub job: Job,
    pub worker: Agent,
    pub revision: i64,
    pub message_id: String,
    pub duplicate: bool,
}

impl DispatchPlan {
    /// Source capture must not authorize a changed task/job/worker. Compare
    /// the material rows, not timestamps alone, inside the admission write.
    pub(super) fn verify_current(
        &self,
        task: &Task,
        job: &Job,
        worker: &Agent,
        revision: i64,
        message: &str,
    ) -> Result<()> {
        if self.duplicate
            || task != &self.task
            || job != &self.job
            || revision != self.revision
            || message != self.message_id
            || worker.alias != self.worker.alias
            || worker.uid != self.worker.uid
            || worker.provider != self.worker.provider
            || worker.endpoint_kind != self.worker.endpoint_kind
            || worker.role != self.worker.role
            || worker.team_role != self.worker.team_role
            || worker.cwd != self.worker.cwd
            || worker.sandbox != self.worker.sandbox
            || worker.instructions != self.worker.instructions
            || worker.params != self.worker.params
            || worker.model_selection != self.worker.model_selection
        {
            return Err(Error::rejected(format!(
                "context refused: stale-task-inputs: task '{}' or its job/worker changed \
                 while preparing context — retry to capture its current scope; nothing was queued",
                self.task.id
            )));
        }
        Ok(())
    }
}

#[doc(hidden)]
pub struct PreparedJobKickoff {
    pub body: String,
    pub selection: super::messages::IssueSelection,
    pub intake_acceptance: Option<String>,
}

pub(super) struct DispatchPreparation<'a> {
    pub(super) plan: &'a DispatchPlan,
    /// Absent only when the captured plan already names an accepted kickoff.
    pub(super) delivery: Option<PreparedJobKickoff>,
    /// The ticket's project at this dispatch, recorded in the durable
    /// `task_dispatched` event so a later recovery never re-derives it from
    /// the ticket's current location.
    pub(super) project: Option<&'a str>,
}

impl Store {
    /// Re-prove assist provenance at the message admission boundary, including
    /// the automatic-monitor path when it consumes a prepared native dispatch.
    pub(super) fn task_dispatch_authority_in(
        &self,
        tx: &impl StoreConn,
        task: &Task,
        expect: Option<&AssistDispatchExpect>,
    ) -> Result<()> {
        match expect {
            Some(expect) => {
                if expect.job != task.job_id {
                    return Err(Error::rejected(
                        "task dispatch refused: the captured assist provenance names a \
                         different job (CAD-1380)",
                    ));
                }
                self.assist_expect_in(tx, expect)?;
            }
            None => {
                let bound = task.job_id.starts_with("assist-")
                    || tx
                        .query_opt(
                            "SELECT 1 FROM assist_requests WHERE job=?",
                            [task.job_id.as_str()],
                            |_| Ok(()),
                        )?
                        .is_some();
                if bound {
                    return Err(Error::rejected(format!(
                        "task dispatch refused: job '{}' is assist-bound and needs its \
                         member provenance re-proven (CAD-1380)",
                        task.job_id
                    )));
                }
            }
        }
        Ok(())
    }

    pub(super) fn job_in(&self, conn: &impl super::StoreConn, id: &str) -> Result<Job> {
        conn.query_row("SELECT * FROM jobs WHERE id=?", [id], row_job)
            .map_err(|e| match e {
                rusqlite::Error::QueryReturnedNoRows => {
                    Error::rejected(format!("No such job '{id}'"))
                }
                other => other.into(),
            })
    }

    pub(super) fn task_in(&self, conn: &impl super::StoreConn, id: &str) -> Result<Task> {
        conn.query_row("SELECT * FROM tasks WHERE id=?", [id], row_task)
            .map_err(|e| match e {
                rusqlite::Error::QueryReturnedNoRows => {
                    Error::rejected(format!("No such task '{id}'"))
                }
                other => other.into(),
            })
    }

    /// Optional job read: `Ok(None)` only when no row exists. Any other
    /// store failure propagates, so a caller can never mistake a failed
    /// read for an absent job.
    #[doc(hidden)]
    pub fn job_opt(&self, id: &str) -> Result<Option<Job>> {
        let conn = self.conn();
        match conn.query_row("SELECT * FROM jobs WHERE id=?", [id], row_job) {
            Ok(job) => Ok(Some(job)),
            Err(rusqlite::Error::QueryReturnedNoRows) => Ok(None),
            Err(e) => Err(e.into()),
        }
    }

    pub fn job(&self, id: &str) -> Result<Job> {
        let conn = self.conn();
        self.job_in(&conn, id)
    }

    pub fn task(&self, id: &str) -> Result<Task> {
        let conn = self.conn();
        self.task_in(&conn, id)
    }

    /// CAD-160 (ADR-0002 phase 1): the body a task-bound message (`send
    /// --task`, `ask --task`) is delivered as. For an open task it is
    /// the sender's text, then the task's objective, then every
    /// still-unchecked acceptance criterion — a steering message
    /// restates what the worker is still on the hook for, so it cannot
    /// read as a replacement. Only the task's assignee is on the hook:
    /// a message to anyone else (a worker's note to its PM), or bound
    /// to an unassigned or terminal task, is `text` unchanged. A
    /// composed message needs non-blank text — the amendment comes
    /// first. Criteria are never cut: the restated objective gives way
    /// first, and a body that still exceeds `ceiling` refuses naming
    /// the ceiling and the spec file.
    pub fn compose_task_message(
        &self,
        task_id: &str,
        recipient: &str,
        text: &str,
        ceiling: usize,
    ) -> Result<String> {
        Self::refuse_app_task(&self.conn(), task_id)?;
        let task = self.task(task_id)?;
        if is_task_terminal(&task.state) || task.assignee.as_deref() != Some(recipient) {
            return Ok(text.to_string());
        }
        if text.trim().is_empty() {
            return Err(Error::rejected(
                "Prompt must contain 1-48000 characters — a message to an open task \
                 needs non-blank text before its restated objective and criteria",
            ));
        }
        let job = self.job(&task.job_id)?;
        let spec = task.spec_path.as_deref().unwrap_or(&job.spec_path);
        let criteria = task_acceptance::outstanding_listing(task.acceptance.as_deref());
        let criteria = criteria.as_deref().unwrap_or("none");
        // The approved intake scope belongs to this exact kickoff, not to
        // the independently maintained task criteria or a later dispatch.
        let intake_scope = if let Some(message) = task.dispatch_message.as_deref() {
            self.conn()
                .query_opt(
                    "SELECT json_extract(payload, '$.intake_acceptance') FROM events
                 WHERE job_id=? AND task_id=? AND kind='task_dispatched'
                   AND json_extract(payload, '$.message')=?
                   AND json_extract(payload, '$.revision')=?
                   AND json_extract(payload, '$.assignee')=? LIMIT 1",
                    params![job.id, task.id, message, task.revision, recipient],
                    |row| row.get::<_, Option<String>>(0),
                )?
                .flatten()
        } else {
            None
        };
        let intake_scope = intake_scope
            .map(|scope| format!(" Approved intake scope: {scope}."))
            .unwrap_or_default();
        let objective = flatten_controls(
            task.title
                .as_deref()
                .or(job.title.as_deref())
                .unwrap_or("implement per spec"),
        );
        let build = |objective: &str| {
            format!(
                "{text} — Task {} (job {}) is still open; this message amends it and does \
                 not replace it. Objective: {objective}. Spec: {}. Outstanding criteria: \
                 {criteria}.{intake_scope}",
                task.id,
                job.id,
                flatten_controls(spec)
            )
        };
        let full = build(&objective);
        let over = full.len().saturating_sub(ceiling);
        if over == 0 {
            return Ok(full);
        }
        const CUT: &str = "…";
        if let Some(keep) = objective.len().checked_sub(over + CUT.len()) {
            return Ok(build(&format!("{}{CUT}", take_bytes(&objective, keep))));
        }
        let total = full.len() - objective.len();
        Err(criteria_too_long(
            &task.id,
            "message",
            total,
            criteria.len(),
            ceiling,
            spec,
        ))
    }

    pub fn task_opt(&self, id: &str) -> Result<Option<Task>> {
        let conn = self.conn();
        match conn.query_row("SELECT * FROM tasks WHERE id=?", [id], row_task) {
            Ok(t) => Ok(Some(t)),
            Err(rusqlite::Error::QueryReturnedNoRows) => Ok(None),
            Err(e) => Err(e.into()),
        }
    }

    /// Jobs for `job list` — non-terminal by default, `all` includes
    /// done/cancelled/failed; `state` filters exactly.
    pub fn jobs(&self, state: Option<&str>, all: bool) -> Result<Vec<Job>> {
        let conn = self.conn();
        let sql = if state.is_some() {
            "SELECT * FROM jobs WHERE state=? ORDER BY created"
        } else if all {
            "SELECT * FROM jobs ORDER BY created"
        } else {
            "SELECT * FROM jobs WHERE state NOT IN ('done','cancelled','failed')
             ORDER BY created"
        };
        let mut stmt = conn.prepare(sql)?;
        let rows = if let Some(s) = state {
            stmt.query_map([s], row_job)?
        } else {
            stmt.query_map([], row_job)?
        };
        Ok(rows.collect::<rusqlite::Result<Vec<_>>>()?)
    }

    #[doc(hidden)]
    pub fn has_open_job_for_issue(&self, issue: &str) -> Result<bool> {
        Ok(self
            .conn()
            .query_opt(OPEN_JOB_FOR_ISSUE, [issue], |_| Ok(()))?
            .is_some())
    }

    pub fn tasks_for_job(&self, job_id: &str) -> Result<Vec<Task>> {
        self.read_tx(|conn| {
            let stmt_sql = "SELECT * FROM tasks WHERE job_id=? ORDER BY created";
            let rows = conn
                .query_vec(stmt_sql, [job_id], row_task)
                .map(|rows| rows.into_iter().map(Ok::<_, rusqlite::Error>))?;
            Ok(rows.collect::<rusqlite::Result<Vec<_>>>()?)
        })
    }

    /// Resolve task ids to their jobs' issue bindings in bounded batches.
    #[doc(hidden)]
    pub fn task_issue_bindings<S: AsRef<str>>(
        &self,
        ids: &[S],
    ) -> Result<std::collections::HashMap<String, Option<String>>> {
        if ids.is_empty() {
            return Ok(Default::default());
        }
        self.read_tx(|conn| {
            let mut bindings = std::collections::HashMap::with_capacity(ids.len());
            for chunk in ids.chunks(500) {
                let mut placeholders = String::with_capacity(chunk.len() * 2 - 1);
                for index in 0..chunk.len() {
                    if index > 0 {
                        placeholders.push(',');
                    }
                    placeholders.push('?');
                }
                let sql = format!(
                    "SELECT t.id, NULLIF(j.issue_id, '') FROM tasks t
                     LEFT JOIN jobs j ON j.id = t.job_id WHERE t.id IN ({placeholders})"
                );
                let rows = conn.query_vec(
                    &sql,
                    rusqlite::params_from_iter(chunk.iter().map(|id| id.as_ref())),
                    |row| Ok((row.get::<_, String>(0)?, row.get::<_, Option<String>>(1)?)),
                )?;
                bindings.extend(rows);
            }
            Ok(bindings)
        })
    }

    /// Counts and full task records from one snapshot, used for private
    /// delivery. `None` reads counts only; `Some(true)` leaves terminal
    /// tasks out of the lists, which follow `tasks_for_job` order.
    pub fn job_task_summary(&self, lists: Option<bool>) -> Result<JobTaskSummary> {
        self.read_tx(|conn| {
            let mut summary = JobTaskSummary {
                counts: job_task_counts(conn)?,
                ..JobTaskSummary::default()
            };
            if let Some(open_only) = lists {
                let sql = if open_only {
                    "SELECT * FROM tasks
                     WHERE state NOT IN ('verified','done','cancelled','failed')
                     ORDER BY created, rowid"
                } else {
                    "SELECT * FROM tasks ORDER BY created, rowid"
                };
                for task in conn.query_vec(sql, [], row_task)? {
                    summary
                        .lists
                        .entry(task.job_id.clone())
                        .or_default()
                        .push(task);
                }
            }
            Ok(summary)
        })
    }

    /// Read the counts and optional `job_list` details from the same snapshot.
    /// `Some(true)` filters only the list, never the counts.
    pub fn job_list_task_summary(&self, lists: Option<bool>) -> Result<JobListTaskSummary> {
        self.read_tx(|conn| {
            let mut summary = JobListTaskSummary {
                counts: job_task_counts(conn)?,
                lists: HashMap::new(),
            };
            if let Some(open_only) = lists {
                let sql = if open_only {
                    "SELECT job_id, id, state, title FROM tasks
                     WHERE state NOT IN ('verified','done','cancelled','failed')
                     ORDER BY created, rowid"
                } else {
                    "SELECT job_id, id, state, title FROM tasks ORDER BY created, rowid"
                };
                for (job, task) in conn.query_vec(sql, [], |r| {
                    Ok((
                        r.get(0)?,
                        JobListTask {
                            id: r.get(1)?,
                            state: r.get(2)?,
                            title: r.get(3)?,
                        },
                    ))
                })? {
                    summary.lists.entry(job).or_default().push(task);
                }
            }
            Ok(summary)
        })
    }

    /// Native history for exactly one job/task: the durable
    /// `task_dispatched` and `task_reported` rows, oldest first. Scoped by
    /// the stored job/task columns. A payload field that is missing or
    /// unreadable stays `None` so the caller refuses rather than guesses.
    #[doc(hidden)]
    pub fn task_history_events(&self, job: &str, task: &str) -> Result<Vec<TaskHistoryEvent>> {
        self.read_tx(|conn| {
            Ok(conn.query_vec(
                "SELECT kind,alias,payload FROM events
                 WHERE job_id=? AND task_id=?
                   AND kind IN ('task_dispatched','task_reported')
                 ORDER BY seq",
                params![job, task],
                |row| {
                    let payload: String = row.get(2)?;
                    let value: Option<Value> = serde_json::from_str(&payload).ok();
                    let text = |key: &str| {
                        value
                            .as_ref()
                            .and_then(|value| value.get(key))
                            .and_then(Value::as_str)
                            .map(str::to_string)
                    };
                    Ok(TaskHistoryEvent {
                        kind: row.get(0)?,
                        alias: row.get(1)?,
                        task: text("task"),
                        job: text("job"),
                        revision: value
                            .as_ref()
                            .and_then(|value| value.get("revision"))
                            .and_then(Value::as_i64),
                        message: text("message"),
                        assignee: text("assignee"),
                        sha: match value.as_ref().and_then(|value| value.get("sha")) {
                            None => None,
                            Some(Value::Null) => Some(None),
                            Some(Value::String(sha)) => Some(Some(sha.clone())),
                            Some(_) => None,
                        },
                        sha_bad: matches!(
                            value.as_ref().and_then(|value| value.get("sha")),
                            Some(Value::Bool(_))
                                | Some(Value::Number(_))
                                | Some(Value::Array(_))
                                | Some(Value::Object(_))
                        ),
                        project: text("project"),
                    })
                },
            )?)
        })
    }

    /// Every durable dispatch message the store wrote for this task,
    /// oldest first. Native rows only; nothing is parsed from prose.
    #[doc(hidden)]
    pub fn task_dispatch_messages(&self, task: &str) -> Result<Vec<Message>> {
        self.read_tx(|conn| {
            Ok(conn.query_vec(
                "SELECT * FROM messages
                 WHERE task_id=? AND source='job_dispatch'
                 ORDER BY created, rowid",
                params![task],
                row_message,
            )?)
        })
    }

    /// An alias's non-terminal task assignments — derived, never stored.
    pub fn tasks_for_assignee(&self, alias: &str) -> Result<Vec<Task>> {
        self.read_tx(|conn| {
            let stmt_sql = "SELECT * FROM tasks WHERE assignee=?
                         AND state NOT IN ('verified','done','cancelled','failed')
                         ORDER BY updated";
            let rows = conn
                .query_vec(stmt_sql, [alias], row_task)
                .map(|rows| rows.into_iter().map(Ok::<_, rusqlite::Error>))?;
            Ok(rows.collect::<rusqlite::Result<Vec<_>>>()?)
        })
    }

    /// CAD-1266: every assignee's non-terminal task ids in one pass, each
    /// list in [`Self::tasks_for_assignee`] order. The fleet list scans once
    /// instead of once per agent. `tasks_assignee(assignee, state)` (CAD-1280)
    /// serves assignee-specific reads; the fleet query may still scan tasks.
    pub fn open_task_ids_by_assignee(
        &self,
    ) -> Result<std::collections::HashMap<String, Vec<String>>> {
        self.read_tx(|conn| {
            let rows = conn.query_vec(
                "SELECT assignee, id FROM tasks WHERE assignee IS NOT NULL
                 AND state NOT IN ('verified','done','cancelled','failed')
                 ORDER BY updated",
                [],
                |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)),
            )?;
            let mut by_assignee: std::collections::HashMap<String, Vec<String>> =
                std::collections::HashMap::new();
            for (assignee, id) in rows {
                by_assignee.entry(assignee).or_default().push(id);
            }
            Ok(by_assignee)
        })
    }

    /// The issue binding of each assigned, non-terminal task in the fleet.
    #[doc(hidden)]
    pub fn open_task_issue_bindings(
        &self,
    ) -> Result<std::collections::HashMap<String, Option<String>>> {
        self.read_tx(|conn| {
            let rows = conn.query_vec(
                "SELECT t.id, NULLIF(j.issue_id, '') FROM tasks t
                 LEFT JOIN jobs j ON j.id = t.job_id
                 WHERE t.assignee IS NOT NULL
                 AND t.state NOT IN ('verified','done','cancelled','failed')",
                [],
                |row| Ok((row.get::<_, String>(0)?, row.get::<_, Option<String>>(1)?)),
            )?;
            Ok(rows.into_iter().collect())
        })
    }

    /// An alias's non-terminal task assignments (the same rows as
    /// [`Self::tasks_for_assignee`], same order) each with its job's issue
    /// and job title/state, in one join over this alias's tasks. The
    /// agent-scoped binding `agent show` serves, so a detail read never
    /// lists the fleet's tasks or jobs. `issue` is `None` for an unbound job.
    pub fn assignee_tasks_bound(&self, alias: &str) -> Result<Vec<AssigneeTask>> {
        self.read_tx(|conn| {
            let stmt_sql = "SELECT t.*, NULLIF(j.issue_id,'') AS bound_issue,
                         j.title AS job_title, j.state AS job_state
                         FROM tasks t LEFT JOIN jobs j ON j.id = t.job_id
                         WHERE t.assignee=? AND t.state NOT IN
                         ('verified','done','cancelled','failed')
                         ORDER BY t.updated";
            Ok(conn.query_vec(stmt_sql, [alias], |row| {
                Ok(AssigneeTask {
                    task: row_task(row)?,
                    issue: row.get("bound_issue")?,
                    job_title: row.get("job_title")?,
                    job_state: row.get("job_state")?,
                })
            })?)
        })
    }

    pub fn verdicts_for_task(&self, task_id: &str) -> Result<Vec<Verdict>> {
        self.read_tx(|conn| {
            let stmt_sql = "SELECT * FROM verdicts WHERE task_id=? ORDER BY revision, seq";
            let rows = conn
                .query_vec(stmt_sql, [task_id], row_verdict)
                .map(|rows| rows.into_iter().map(Ok::<_, rusqlite::Error>))?;
            Ok(rows.collect::<rusqlite::Result<Vec<_>>>()?)
        })
    }

    /// Every message attached to a task (kickoffs + `--task` sends),
    /// oldest first — `job task show`'s delivery view.
    pub fn messages_for_task(&self, task_id: &str) -> Result<Vec<Message>> {
        self.read_tx(|conn| {
            let stmt_sql = "SELECT * FROM messages WHERE task_id=? ORDER BY seq";
            let rows = conn
                .query_vec(stmt_sql, [task_id], row_message)
                .map(|rows| rows.into_iter().map(Ok::<_, rusqlite::Error>))?;
            Ok(rows.collect::<rusqlite::Result<Vec<_>>>()?)
        })
    }

    /// `job new`: bookkeeping, not spawning. One transaction writes the
    /// job (`open`) plus its default task `<job>-t1` covering the spec.
    /// Idempotent on the client key: same id + same spec hash +
    /// same PM + same issue → `duplicate:true`; any difference →
    /// `rejected`, the same rule `enqueue` uses for message ids.
    /// One leaf issue maps to at most one non-terminal job.
    #[allow(clippy::too_many_arguments)]
    pub fn create_job(
        &self,
        id: &str,
        title: Option<&str>,
        spec_path: &str,
        spec_sha256: &str,
        pm_alias: &str,
        issue_id: Option<&str>,
        repo: Option<&str>,
        base_ref: Option<&str>,
        max_revisions: i64,
        stall_secs: Option<i64>,
        task_title: Option<&str>,
        task_worktree: Option<&str>,
        task_branch: Option<&str>,
        task_base_sha: Option<&str>,
        task_assignee: Option<&str>,
        task_acceptance: Option<&str>,
    ) -> Result<(bool, Job)> {
        identifier(id, "Job id")?;
        if let Some(issue) = issue_id {
            crate::issue::model::check_id(issue)?;
        }
        if max_revisions < 0 {
            return Err(Error::rejected("--max-revisions must be >= 0"));
        }
        if stall_secs.is_some_and(|s| s < 0) {
            return Err(Error::rejected("--stall-secs must be >= 0"));
        }
        self.write_tx(|conn| {
            let tx = &mut *conn;
            self.agent_in(&tx, pm_alias)?;
            if let Ok(existing) = self.job_in(&tx, id) {
                Self::refuse_app_job(&tx, id)?;
                let same = existing.pm_alias == pm_alias
                    && existing.spec_path == spec_path
                    && existing.spec_sha256.as_deref() == Some(spec_sha256)
                    && existing.issue_id.as_deref() == issue_id;
                if !same {
                    return Err(Error::rejected(
                        "Job id was already used with different content",
                    ));
                }
                return Ok((true, existing));
            }
            if let Some(issue) = issue_id {
                let holder: Option<String> =
                    tx.query_opt(OPEN_JOB_FOR_ISSUE, [issue], |r| r.get(0))?;
                if let Some(holder) = holder {
                    return Err(Error::rejected(format!(
                        "Issue {issue} already maps to job '{holder}' — \
                                 one leaf issue maps to one job"
                    )));
                }
            }
            let t = now();
            tx.execute(
                "INSERT INTO jobs(id,title,spec_path,spec_sha256,pm_alias,issue_id,
                         repo,base_ref,state,max_revisions,stall_secs,created,updated)
                         VALUES(?,?,?,?,?,?,?,?,'open',?,?,?,?)",
                params![
                    id,
                    title,
                    spec_path,
                    spec_sha256,
                    pm_alias,
                    issue_id,
                    repo,
                    base_ref,
                    max_revisions,
                    stall_secs,
                    t,
                    t
                ],
            )?;
            Self::event_scoped(
                &tx,
                pm_alias,
                "job_created",
                json!({"job": id, "spec": spec_path, "issue": issue_id}),
                Some(id),
                None,
            )?;
            if let Some(a) = task_assignee {
                let job = self.job_in(&tx, id)?;
                let worker = self.agent_in(&tx, a)?;
                self.check_group_member(&job, &worker)?;
                refuse_archived_assignee(&worker)?;
            }
            let task_id = format!("{id}-t1");
            tx.execute(
                "INSERT INTO tasks(id,job_id,title,assignee,acceptance,worktree,
                         branch,base_sha,state,created,updated)
                         VALUES(?,?,?,?,?,?,?,?,'draft',?,?)",
                params![
                    task_id,
                    id,
                    task_title.or(title),
                    task_assignee,
                    task_acceptance,
                    task_worktree,
                    task_branch,
                    task_base_sha,
                    t,
                    t
                ],
            )?;
            Self::event_scoped(
                &tx,
                pm_alias,
                "task_created",
                json!({"task": task_id, "job": id}),
                Some(id),
                Some(&task_id),
            )?;
            Ok((false, self.job_in(&conn, id)?))
        })
    }

    /// `job task add`: a draft task in an open job. `--assignee` is
    /// validated against the job's group immediately — eligible workers
    /// are the PM itself or agents whose `params.upstream` names it.
    #[allow(clippy::too_many_arguments)]
    pub fn create_task(
        &self,
        job_id: &str,
        id: &str,
        title: Option<&str>,
        assignee: Option<&str>,
        spec_path: Option<&str>,
        acceptance: Option<&str>,
        worktree: Option<&str>,
        branch: Option<&str>,
        base_sha: Option<&str>,
    ) -> Result<Task> {
        identifier(id, "Task id")?;
        self.write_tx(|conn| {
            let tx = &mut *conn;
            Self::refuse_app_job(&tx, job_id)?;
            let job = self.job_in(&tx, job_id)?;
            if job.state != "open" {
                return Err(Error::rejected(format!(
                    "Job '{job_id}' is '{}' — tasks can only be added to an open job",
                    job.state
                )));
            }
            if self.task_opt_in(&tx, id)? {
                return Err(Error::rejected(format!(
                    "Task id '{id}' is already used — task ids are global"
                )));
            }
            if let Some(w) = assignee {
                let worker = self.agent_in(&tx, w)?;
                self.check_group_member(&job, &worker)?;
                refuse_archived_assignee(&worker)?;
            }
            let t = now();
            tx.execute(
                "INSERT INTO tasks(id,job_id,title,assignee,spec_path,acceptance,
                         worktree,branch,base_sha,state,created,updated)
                         VALUES(?,?,?,?,?,?,?,?,?,'draft',?,?)",
                params![
                    id, job_id, title, assignee, spec_path, acceptance, worktree, branch, base_sha,
                    t, t
                ],
            )?;
            Self::event_scoped(
                &tx,
                &job.pm_alias,
                "task_created",
                json!({"task": id, "job": job_id, "assignee": assignee}),
                Some(job_id),
                Some(id),
            )?;
            self.task_in(&conn, id)
        })
    }

    fn task_opt_in(&self, conn: &impl super::StoreConn, id: &str) -> Result<bool> {
        Ok(conn
            .query_row("SELECT 1 FROM tasks WHERE id=?", [id], |_| Ok(()))
            .is_ok())
    }

    /// Eligible workers for a job: the PM itself or a group member
    /// (`params.upstream == pm`). Dispatch can never bind outside the
    /// job's group — routed results land on the PM via that same wire.
    pub(super) fn check_group_member(&self, job: &Job, worker: &Agent) -> Result<()> {
        let member = worker.alias == job.pm_alias
            || worker
                .params
                .as_ref()
                .and_then(|p| p.get("upstream"))
                .and_then(Value::as_str)
                == Some(job.pm_alias.as_str());
        if !member {
            return Err(Error::rejected(format!(
                "'{}' is not in job '{}'s group — join it first: \
                 `cadence join {} <provider>`",
                worker.alias, job.id, job.pm_alias
            )));
        }
        Ok(())
    }
}
