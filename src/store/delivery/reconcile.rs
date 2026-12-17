//! Reconcile, cancel, job-event notices, and task-transition edges for turn delivery.

use rusqlite::{params, OptionalExtension};
use serde_json::{json, Value};
use uuid::Uuid;

use super::super::app_runs::worker_completion::AppCompletionProof;
use super::super::kickoff::{check_commit_sha, last_sha_line};
use super::super::messages::{Message, FENCING_UNKNOWN_SQL};
use super::super::plans::{Job, Task};
use super::super::{now, Store, StoreConn};
use crate::error::{Error, Result};

/// CAD-1380 R4: the constant next-action instruction carried by an assist
/// intent. No member text; the drain delivers it verbatim.
const ASSIST_NEXT_ACTION: &str =
    "Review the job's current state and report next steps through the normal worker path.";

/// One recipient of an assist intent before it is written as a payload.
struct AssistTarget {
    target: &'static str,
    alias: Option<String>,
    org: Option<String>,
    sub: Option<String>,
    assistant_id: Option<String>,
}

impl Store {
    /// Operator reconcile — the only exit from `unknown` that keeps the
    /// agent's history. No turn token: `unknown` means the submission
    /// token is stale by definition, so this is an operator statement
    /// ("I reviewed it; this is the terminal truth"), refused for every
    /// other state with an error naming that state.
    ///
    /// One transaction: the message takes the chosen terminal state
    /// with result `{status, via: "operator_reconcile", note}`; a
    /// `reconciled` event records message id, status, note and the
    /// caller. `completed`/`failed` route `reply_to` exactly like a
    /// normal finish (deterministic `cadence-result:` id — exactly
    /// once); `interrupted` routes one `cadence-notice:` instead — the
    /// replier learns the operator closed the turn, but nothing is
    /// reported as worker output. When the agent's last `unknown`
    /// reconciles, the fence lifts `attention` → `stopped` with
    /// `enabled=0` — the same condition as an operator stop, so a
    /// later daemon restart leaves it stopped rather than relaunching
    /// it.
    pub fn reconcile(
        &self,
        message_id: &str,
        status: &str,
        note: Option<&str>,
        by: &str,
        sha: Option<&str>,
    ) -> Result<Message> {
        if !matches!(status, "interrupted" | "completed" | "failed") {
            return Err(Error::rejected(format!(
                "reconcile status must be interrupted|completed|failed, not '{status}'"
            )));
        }
        let sha = sha.map(check_commit_sha).transpose()?;
        self.write_tx(|conn| {
            let tx = &mut *conn;
            let message = self
                .message_in(&tx, message_id)?
                .ok_or_else(|| Error::rejected(format!("No such message '{message_id}'")))?;
            if message.state != "unknown" {
                return Err(Error::rejected(format!(
                    "Message '{message_id}' is '{}', not unknown — only an unknown \
                             message can be reconciled",
                    message.state
                )));
            }
            let agent = self.agent_in(&tx, &message.alias)?;
            if message.source == "job_dispatch"
                && agent.provider == "sandbox"
                && agent.endpoint_kind == "sandbox"
            {
                return Err(Error::rejected(format!(
                    "Message '{message_id}' is cloud sandbox work — run \
                     `cadence agent stop {}` and let the poller stop/reconcile the \
                     remote; a local reconcile would release an unproven writer",
                    message.alias
                )));
            }
            let result = json!({
                "status": status,
                "via": "operator_reconcile",
                "note": note,
                "sha": sha,
            });
            // The state guard in the UPDATE is the atomic fence against a
            // concurrent transition between the check and the write.
            let n = tx.execute(
                "UPDATE messages SET state=?,result=?,completed=? WHERE id=? AND state='unknown'",
                params![status, result.to_string(), now(), message_id],
            )?;
            if n == 0 {
                return Err(Error::rejected(format!(
                    "Message '{message_id}' left unknown state before the reconcile committed"
                )));
            }
            Self::event(
                &tx,
                &message.alias,
                "reconciled",
                json!({"message": message_id, "status": status,
                               "note": note, "by": by}),
            )?;
            if matches!(status, "completed" | "failed") {
                self.route_result(&tx, &message, &result)?;
            } else {
                self.route_notice(&tx, &message, "interrupted", &result)?;
            }
            // An operator reconcile to `completed` behaves like a normal
            // completion for the task — same SHA rules: an explicit `sha`
            // field on the result, else a `SHA:` line in the note, else NULL.
            if !self.app_run_finished_in(
                &tx,
                &message,
                status,
                &result,
                &AppCompletionProof::OperatorReconcile,
            )? && status == "completed"
            {
                self.task_on_completed(&tx, &message, &result)?;
            }
            // The fence lifts when the last unknown reconciles — attention
            // drops to stopped and disabled, the same condition as an
            // operator stop: a restart must not relaunch a worker the
            // operator never resumed. `agent resume` is the next move.
            let remaining: i64 = tx.query_row(
                &format!("SELECT COUNT(*) FROM messages WHERE alias=? AND {FENCING_UNKNOWN_SQL}"),
                [&message.alias],
                |r| r.get(0),
            )?;
            // A nudge's unknown never fenced, so reconciling it lifts nothing.
            if remaining == 0 && !message.is_nudge() {
                tx.execute(
                    "UPDATE agents SET state='stopped',enabled=0,updated=? \
                             WHERE alias=? AND state='attention'",
                    params![now(), message.alias],
                )?;
            }
            self.message_in(&*tx, message_id)?
                .ok_or_else(|| Error::internal("reconciled message vanished"))
        })
    }

    /// Operator/agent cancel of a still-`queued` message — the row keeps
    /// its history; delivery never happens. Atomic vs `take_queued`: the
    /// state-guarded UPDATE loses cleanly to a claim that already moved
    /// the message to `submitting`. A `reply_to` gets one informational
    /// `worker_notice` so a waiter is never left hanging. A task-bound
    /// delivery is refused — `task cancel` owns that lifecycle.
    pub fn cancel(&self, message_id: &str, by: &str, reason: Option<&str>) -> Result<Message> {
        self.write_tx(|conn| {
            let tx = &mut *conn;
            let message = self
                .message_in(&tx, message_id)?
                .ok_or_else(|| Error::rejected(format!("No such message '{message_id}'")))?;
            if let Some(task) = &message.task_id {
                return Err(Error::rejected(format!(
                    "Message '{message_id}' is bound to task '{task}' — \
                             `cadence task cancel {task}` owns its lifecycle"
                )));
            }
            if message.state != "queued" {
                return Err(Error::rejected(format!(
                    "Message '{message_id}' is '{}' — only a queued message can be \
                             cancelled (a running turn is interrupted at the provider)",
                    message.state
                )));
            }
            let result = json!({
                "status": "cancelled", "via": "message_cancel",
                "by": by, "reason": reason,
            });
            // The state guard in the UPDATE is the atomic fence against a
            // concurrent claim between the check and the write.
            let n = tx.execute(
                "UPDATE messages SET state='cancelled',result=?,completed=?
                         WHERE id=? AND state='queued'",
                params![result.to_string(), now(), message_id],
            )?;
            if n == 0 {
                return Err(Error::rejected(format!(
                    "Message '{message_id}' left queued state before the cancel committed"
                )));
            }
            Self::event(
                &tx,
                &message.alias,
                "cancelled",
                json!({"message": message_id, "by": by, "reason": reason}),
            )?;
            self.route_notice(&tx, &message, "cancelled", &result)?;
            self.message_in(&*tx, message_id)?
                .ok_or_else(|| Error::internal("cancelled message vanished"))
        })
    }

    /// Routed job notification to the PM — `source='job_event'` so it
    /// gets the same fire-and-forget delivery as `worker_result`:
    /// render-miss retries, park-instead-of-fence, never a turn of the
    /// PM's own. Deterministic id dedupes a retried write. A removed or
    /// replaced PM gets no copy; a task-scoped unresolved event records the
    /// route failure for monitor/operator follow-up.
    /// `new_state` is the task state the notification announces — the
    /// caller's UPDATE already landed, so the in-memory `task.state`
    /// is stale by the time this runs. `dedupe` names the triggering
    /// transition (e.g. `verdict:42`) so each distinct event notifies
    /// once while a retried write is a no-op.
    pub(in crate::store) fn route_job_event(
        &self,
        tx: &impl StoreConn,
        job: &Job,
        task: &Task,
        new_state: &str,
        dedupe: &str,
        note: &str,
    ) -> Result<bool> {
        let delivery = Uuid::new_v5(
            &Uuid::NAMESPACE_URL,
            format!(
                "cadence-job:{}:r{}:{}:{}",
                task.id, task.revision, new_state, dedupe
            )
            .as_bytes(),
        )
        .simple()
        .to_string();
        if self.message_in(tx, &delivery)?.is_some()
            || self.handoff_unresolved_exists(tx, &delivery)?
        {
            return Ok(false);
        }
        // CAD-1380 R4: an assist-bound job routes ONLY through inert
        // canonical intents, never the legacy PM queue below. The PM of an
        // assist job is the assistant, so the legacy path would bypass the
        // live jobs-scope proof the drain requires.
        if self.assist_intents_for_transition(tx, job, task, new_state, dedupe)? {
            return Ok(true);
        }
        let recipient = self.agent_opt_in(tx, &job.pm_alias)?;
        let Some(recipient) = recipient else {
            self.handoff_unresolved(
                tx,
                Some(&task.id),
                &job.pm_alias,
                &delivery,
                "job_event",
                &delivery,
                "recipient_missing",
                None,
                None,
            )?;
            return Ok(false);
        };
        if recipient.archived_at.is_some() {
            self.handoff_unresolved(
                tx,
                Some(&task.id),
                &job.pm_alias,
                &delivery,
                "job_event",
                &delivery,
                "recipient_archived",
                None,
                None,
            )?;
            return Ok(false);
        }
        let payload = json!({"job": job.id, "task": task.id,
                             "revision": task.revision, "state": new_state});
        let body = format!("Cadence job {}: {note} {payload}", job.id);
        tx.execute(
            "INSERT INTO messages(id,alias,body,reply_to,source,task_id,created,
                                  recipient_uid,recipient,sender)
             VALUES(?,?,?,NULL,'job_event',?,?,?,?,'daemon')",
            params![
                delivery,
                job.pm_alias,
                body,
                task.id,
                now(),
                recipient.uid,
                recipient.alias
            ],
        )?;
        Self::event_scoped(
            tx,
            &job.pm_alias,
            "queued",
            json!({
                "message": delivery,
                "source": "job_event",
                "recipient_identity": Self::agent_identity(&recipient),
            }),
            Some(&job.id),
            Some(&task.id),
        )?;
        // CAD-810 (additive): when the job has a `job:<id>` topic, its members
        // also get this event as a turnless topic notice, in this transaction.
        // The PM notify above is unchanged; a job without a topic is untouched.
        self.job_topic_fanout_in(tx, job, &delivery, &body)?;
        Ok(true)
    }

    /// CAD-1380 R4: write one inert `assist_intent` event per recipient for
    /// an assist-bound job's transition, in the caller's transaction. Returns
    /// `false` when the job has no `assist_requests` ledger (ordinary routing
    /// proceeds unchanged). Metadata only: job/task/revision/state and a
    /// constant next-action note. No member title, body, acceptance or raw
    /// verdict text. Targets: the Master (metadata only), the REVISE author
    /// (`new_state == "revising"`, only the actual assignee), and every
    /// `job_subscribers` row (owner included). No alias is fabricated. The
    /// live eligibility check happens in the guarded drain, not here.
    pub(crate) fn assist_intents_for_transition(
        &self,
        tx: &impl StoreConn,
        job: &Job,
        task: &Task,
        new_state: &str,
        dedupe: &str,
    ) -> Result<bool> {
        let bound: bool = tx
            .query_row(
                "SELECT 1 FROM assist_requests WHERE job=? LIMIT 1",
                [job.id.as_str()],
                |_| Ok(true),
            )
            .optional()?
            .unwrap_or(false);
        if !bound {
            return Ok(false);
        }
        let mut targets: Vec<AssistTarget> = vec![AssistTarget {
            target: "master",
            alias: Some(crate::master::ALIAS.to_string()),
            org: None,
            sub: None,
            assistant_id: None,
        }];
        if new_state == "revising" {
            if let Some(assignee) = task.assignee.clone() {
                targets.push(AssistTarget {
                    target: "author",
                    alias: Some(assignee),
                    org: None,
                    sub: None,
                    assistant_id: None,
                });
            }
        }
        let subs: Vec<(String, String, String)> = tx.query_vec(
            "SELECT org, sub, assistant_id FROM job_subscribers WHERE job=? ORDER BY created",
            [job.id.as_str()],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )?;
        for (org, sub, assistant_id) in subs {
            targets.push(AssistTarget {
                target: "subscriber",
                alias: None,
                org: Some(org),
                sub: Some(sub),
                assistant_id: Some(assistant_id),
            });
        }
        for AssistTarget {
            target,
            alias,
            org,
            sub,
            assistant_id,
        } in targets
        {
            let key_src = format!(
                "{}|{}|{}|{}|{}|{}|{}|{}|{}|{}",
                job.id,
                task.id,
                task.revision,
                new_state,
                dedupe,
                target,
                alias.as_deref().unwrap_or(""),
                org.as_deref().unwrap_or(""),
                sub.as_deref().unwrap_or(""),
                assistant_id.as_deref().unwrap_or(""),
            );
            let key = crate::operator_auth::digest(&key_src);
            let payload = json!({
                "key": key,
                "status": "pending",
                "job": job.id,
                "task": task.id,
                "revision": task.revision,
                "state": new_state,
                "dedupe": dedupe,
                "target": target,
                "alias": alias,
                "org": org,
                "sub": sub,
                "assistant_id": assistant_id,
                "note": ASSIST_NEXT_ACTION,
            });
            tx.execute(
                "INSERT INTO events(alias,kind,payload,job_id,task_id,at)
                 SELECT 'daemon','assist_intent',?,?,?,?
                 WHERE NOT EXISTS (
                   SELECT 1 FROM events WHERE kind='assist_intent'
                   AND json_extract(payload,'$.key')=?)",
                params![payload.to_string(), job.id, task.id, now(), key],
            )?;
        }
        Ok(true)
    }

    /// Notify a job's PM outside a state transition — the stall watch
    /// uses it for `turn_stalled`/`turn_resumed` on a task's kickoff.
    /// Same deterministic-dedupe delivery as [`route_job_event`].
    pub fn job_notice(
        &self,
        task_id: &str,
        new_state: &str,
        dedupe: &str,
        note: &str,
    ) -> Result<()> {
        self.write_tx(|conn| {
            let tx = &mut *conn;
            let task = self.task_in(&tx, task_id)?;
            let job = self.job_in(&tx, &task.job_id)?;
            self.route_job_event(&tx, &job, &task, new_state, dedupe, note)?;
            Ok(())
        })
    }

    /// Task edge for `mark_running`: a task-attached kickoff observed
    /// `running` moves its task `dispatched → running`. Only
    /// `job_dispatch` messages are kickoffs — `--task` follow-ups and
    /// `job_event` notifications attach `task_id` for indexing but
    /// never drive state. Guarded on the stored state and on the
    /// `dispatch_message` pointer so a cancelled, already-advanced or
    /// superseded kickoff is untouched: an older message can still be
    /// claimed after `fail` → `reopen` → `dispatch` moved the task on.
    pub(in crate::store) fn task_on_running(
        &self,
        tx: &impl StoreConn,
        message_id: &str,
        alias: &str,
    ) -> Result<()> {
        let (task_id, source): (Option<String>, String) = tx.query_row(
            "SELECT task_id,source FROM messages WHERE id=?",
            [message_id],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )?;
        if source != "job_dispatch" {
            return Ok(());
        }
        let Some(task_id) = task_id else {
            return Ok(());
        };
        let Ok(task) = self.task_in(tx, &task_id) else {
            return Ok(());
        };
        if task.state != "dispatched" || task.dispatch_message.as_deref() != Some(message_id) {
            return Ok(());
        }
        tx.execute(
            "UPDATE tasks SET state='running',updated=? WHERE id=? AND state='dispatched' \
             AND dispatch_message=?",
            params![now(), task.id, message_id],
        )?;
        Self::event_scoped(
            tx,
            alias,
            "task_running",
            json!({"task": task.id, "job": task.job_id,
                   "revision": task.revision, "message": message_id}),
            Some(&task.job_id),
            Some(&task.id),
        )?;
        Ok(())
    }

    /// Task edge for `finish`/`reconcile` on a task-attached kickoff:
    /// normal completion moves the task to `review` with `head_sha`
    /// bound to the reported commit — explicit `result.sha` first, else
    /// the last `SHA: <hex>` line of the result text (managed endpoints
    /// never call `message result`). A completion with no SHA still
    /// reaches `review` with NULL; `job task sha` repairs it. Any
    /// non-completion terminal leaves the task where it is — `job show`
    /// reports the drift and `job dispatch` starts the next revision.
    ///
    /// The report belongs to the kickoff that actually finished, never
    /// to the revision the task carries now. `jobs task fail` lets an
    /// in-flight kickoff run on, `reopen` resets the revision to 0, and
    /// a fresh `dispatch` can reach the same revision number again — so
    /// `task.revision` is not an attempt identity. Two durable rows are:
    /// `tasks.dispatch_message` (the live kickoff this task points at)
    /// and the `task_dispatched` event naming this exact message and its
    /// revision. Only a completion whose message is the live pointer may
    /// advance the task; a late completion of a superseded kickoff keeps
    /// its own `task_reported` evidence — the row historical private
    /// recovery binds a delivery to — and changes no newer task state.
    pub(super) fn task_on_completed(
        &self,
        tx: &impl StoreConn,
        message: &Message,
        result: &Value,
    ) -> Result<()> {
        // Only a dispatch kickoff carries the work axis: `--task`
        // follow-ups and `job_event` notifications attach `task_id`
        // for indexing but completing them must not move the task.
        if message.source != "job_dispatch" {
            return Ok(());
        }
        let Some(task_id) = message.task_id.as_deref() else {
            return Ok(());
        };
        let Ok(task) = self.task_in(tx, task_id) else {
            return Ok(());
        };
        // The revision of THIS kickoff, from the dispatch row that wrote
        // it. `task.revision` is only a fallback for a live pointer with
        // no dispatch event (a row older than the event stream) — a
        // superseded kickoff with no durable revision has nothing
        // truthful to bind and records no report. Payloads are parsed
        // exactly like `task_history_events`: an unreadable row or
        // revision is missing, never a guess.
        let dispatched_revision: Option<i64> = tx
            .query_vec(
                "SELECT payload FROM events
                 WHERE job_id=?1 AND task_id=?2 AND kind='task_dispatched'
                 ORDER BY seq DESC",
                params![task.job_id, task.id],
                |row| row.get::<_, Option<String>>(0),
            )?
            .into_iter()
            .flatten()
            .filter_map(|payload| serde_json::from_str::<Value>(&payload).ok())
            .find(|payload| {
                payload.get("message").and_then(Value::as_str) == Some(message.id.as_str())
            })
            .and_then(|payload| payload.get("revision").and_then(Value::as_i64));
        let live = matches!(task.state.as_str(), "dispatched" | "running")
            && task.dispatch_message.as_deref() == Some(message.id.as_str());
        let revision = dispatched_revision.or_else(|| live.then_some(task.revision));
        let Some(revision) = revision else {
            return Ok(());
        };
        let sha = result
            .get("sha")
            .and_then(Value::as_str)
            .map(str::to_string)
            .or_else(|| {
                ["text", "note"].iter().find_map(|field| {
                    result
                        .get(field)
                        .and_then(Value::as_str)
                        .and_then(last_sha_line)
                })
            });
        if live && revision == task.revision {
            // The pointer guard makes the stale check and the transition
            // one atomic decision: a completion that raced a later
            // dispatch loses here instead of moving the new attempt.
            tx.execute(
                "UPDATE tasks SET state='review',head_sha=?,updated=?
                 WHERE id=? AND state IN ('dispatched','running')
                   AND dispatch_message=?",
                params![sha, now(), task_id, message.id],
            )?;
        } else {
            // Superseded kickoff: keep its own report as evidence for the
            // attempt it finished, once. Private historical recovery requires
            // exactly one `task_reported` per dispatch message, so a replayed
            // finish of the same message never writes a second row.
            let reported: i64 = tx.query_row(
                "SELECT COUNT(*) FROM events
                 WHERE job_id=?1 AND task_id=?2 AND kind='task_reported'
                   AND json_extract(payload,'$.message')=?3",
                params![task.job_id, task.id, message.id],
                |row| row.get(0),
            )?;
            if reported > 0 {
                return Ok(());
            }
        }
        Self::event_scoped(
            tx,
            &message.alias,
            "task_reported",
            json!({"task": task_id, "job": task.job_id,
                   "revision": revision, "message": message.id,
                   "sha": sha}),
            Some(&task.job_id),
            Some(task_id),
        )?;
        Ok(())
    }
}
