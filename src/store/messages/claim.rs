use std::sync::Arc;

use rusqlite::params;
use serde_json::{json, Value};

use super::types::*;
use crate::adapter::registry;
use crate::error::{Error, Result};
use crate::store::agents::Agent;
use crate::store::schema::Take;
use crate::store::{now, Store, StoreConn};

impl Store {
    /// The caller already holds its record-scoped PM lock. Keep current native
    /// ownership and assignment fenced through the local file save, not Git
    /// hooks or network work. The caller restores the file if this tx fails.
    #[doc(hidden)]
    pub fn with_memory_feedback(
        &self,
        expected: &Agent,
        id: &str,
        token: &str,
        save: impl FnOnce(Agent, Message, String) -> Result<Value>,
    ) -> Result<Value> {
        self.with_owned_issue_turn(expected, id, token, "feedback", save)
    }

    /// CAD-2662: the issue this native agent's current owned active turn is
    /// bound to — the same fence `with_memory_feedback` applies, for a
    /// read-only lesson lookup. `purpose` names the refused operation.
    #[doc(hidden)]
    pub fn owned_issue_turn(
        &self,
        expected: &Agent,
        id: &str,
        token: &str,
        purpose: &str,
    ) -> Result<(Agent, Message, String)> {
        self.with_owned_issue_turn(expected, id, token, purpose, |agent, message, issue| {
            Ok((agent, message, issue))
        })
    }

    /// CAD-2663: this native agent's current owned active turn, with no
    /// issue or role requirement — the identity half of the fence below, for
    /// a read of the agent's own thread. Refusals start with `purpose`.
    #[doc(hidden)]
    pub fn owned_turn(
        &self,
        expected: &Agent,
        id: &str,
        token: &str,
        purpose: &str,
    ) -> Result<(Agent, Message)> {
        let conn = self.conn();
        self.owned_turn_in(&conn, expected, id, token, purpose)
    }

    /// Current registration, generation and process, and a running message
    /// the agent owns with the live turn token.
    fn owned_turn_in(
        &self,
        tx: &impl crate::store::StoreConn,
        expected: &Agent,
        id: &str,
        token: &str,
        purpose: &str,
    ) -> Result<(Agent, Message)> {
        let agent = self.agent_in(tx, &expected.alias)?;
        let message = self
            .message_in(tx, id)?
            .ok_or_else(|| Error::rejected(format!("unknown {purpose} message")))?;
        if message.alias != expected.alias
            || message.recipient_uid.as_deref() != Some(agent.uid.as_str())
            || message.state != "running"
            || message.turn_id.as_deref() != Some(token)
            || agent.uid != expected.uid
            || agent.created.to_bits() != expected.created.to_bits()
            || agent.generation != expected.generation
            || agent.pid != expected.pid
            || agent.pid_start != expected.pid_start
            || !registry::turn_token_current(
                &agent.provider,
                &agent.endpoint_kind,
                agent.generation.as_deref(),
                token,
            )
        {
            return Err(Error::rejected(format!(
                "{purpose} requires this native agent's current owned active turn"
            )));
        }
        Ok((agent, message))
    }

    /// One fence for every caller that acts within its own running turn:
    /// [`Self::owned_turn_in`] for a native PM or worker, and the issue that
    /// turn is bound to. Refusals start with `purpose`.
    fn with_owned_issue_turn<T: 'static>(
        &self,
        expected: &Agent,
        id: &str,
        token: &str,
        purpose: &str,
        save: impl FnOnce(Agent, Message, String) -> Result<T>,
    ) -> Result<T> {
        self.write_tx(|tx| {
            let (agent, message) = self.owned_turn_in(tx, expected, id, token, purpose)?;
            if !matches!(agent.role.as_str(), "pm" | "worker") {
                return Err(Error::rejected(format!(
                    "{purpose} requires this native agent's current owned active turn"
                )));
            }
            let bound_issue = match message.task_id.as_deref() {
                Some(task_id) => {
                    let task = self.task_in(tx, task_id)?;
                    let job = self.job_in(tx, &task.job_id)?;
                    if task.assignee.as_deref() != Some(message.alias.as_str())
                        || task.dispatch_message.as_deref() != Some(id)
                        || !matches!(task.state.as_str(), "dispatched" | "running")
                        || job.state != "open"
                    {
                        return Err(Error::rejected(format!(
                            "{purpose} task is not this active native assignment"
                        )));
                    }
                    let issue = job.issue_id.ok_or_else(|| {
                        Error::rejected(format!("{purpose} job has no issue scope"))
                    })?;
                    if message.issue.as_deref().is_some_and(|bound| bound != issue) {
                        return Err(Error::rejected(format!(
                            "{purpose} message and native job disagree on issue scope"
                        )));
                    }
                    issue
                }
                None => message.issue.clone().ok_or_else(|| {
                    Error::rejected(format!("{purpose} message has no trusted issue scope"))
                })?,
            };
            save(agent, message, bound_issue)
        })
    }

    /// Read the recipient binding from the source message's durable queued
    /// event. The event log is the existing cursor/idempotency primitive, so
    /// no schema column or migration is needed for this handoff proof.
    fn queued_recipient_identity(
        &self,
        tx: &impl crate::store::StoreConn,
        alias: &str,
        message_id: &str,
        source: &str,
    ) -> Result<Option<Value>> {
        let raws = tx.query_vec(
            "SELECT payload FROM events
             WHERE alias=? AND kind='queued' ORDER BY seq",
            [alias],
            |row| row.get::<_, String>(0),
        )?;
        for payload in raws {
            let Ok(payload) = serde_json::from_str::<Value>(&payload) else {
                continue;
            };
            if payload.get("message").and_then(Value::as_str) == Some(message_id)
                && payload.get("source").and_then(Value::as_str) == Some(source)
            {
                return Ok(payload.get("recipient_identity").cloned());
            }
        }
        Ok(None)
    }

    /// CAD-565: who the enqueue attributed the message to — the durable
    /// `queued` event's `sender` label, or its `source` for rows queued
    /// before the field existed (and for daemon-routed rows, which name
    /// their origin in `source`). `None` only when the queue event is
    /// missing entirely.
    pub fn queued_sender(&self, alias: &str, message_id: &str) -> Result<Option<String>> {
        let conn = self.conn();
        let mut stmt = conn.prepare(
            "SELECT payload FROM events
             WHERE alias=? AND kind='queued' ORDER BY seq",
        )?;
        let mut rows = stmt.query([alias])?;
        while let Some(row) = rows.next()? {
            let payload: String = row.get(0)?;
            let Ok(payload) = serde_json::from_str::<Value>(&payload) else {
                continue;
            };
            if payload.get("message").and_then(Value::as_str) == Some(message_id) {
                return Ok(payload
                    .get("sender")
                    .or_else(|| payload.get("source"))
                    .and_then(Value::as_str)
                    .map(str::to_string));
            }
        }
        Ok(None)
    }

    pub(in crate::store) fn recipient_binding(
        &self,
        tx: &impl crate::store::StoreConn,
        source_alias: &str,
        source_message: &str,
        source: &str,
        recipient: &str,
    ) -> Result<(Option<Value>, Option<Agent>, Option<&'static str>)> {
        let expected = self.queued_recipient_identity(tx, source_alias, source_message, source)?;
        let current = self.agent_opt_in(tx, recipient)?;
        let reason = match current.as_ref() {
            None => Some("recipient_missing"),
            Some(agent) if agent.archived_at.is_some() => Some("recipient_archived"),
            Some(_) if expected.is_none() => Some("recipient_identity_unavailable"),
            Some(agent) if !Self::identity_matches(expected.as_ref().unwrap(), agent) => {
                Some("recipient_identity_changed")
            }
            Some(_) => None,
        };
        Ok((expected, current, reason))
    }

    pub(in crate::store) fn handoff_unresolved_exists(
        &self,
        tx: &impl crate::store::StoreConn,
        delivery: &str,
    ) -> Result<bool> {
        let raws = tx.query_vec(
            "SELECT payload FROM events
             WHERE alias=? AND kind='handoff_unresolved' ORDER BY seq",
            [Self::DAEMON_STREAM],
            |row| row.get::<_, String>(0),
        )?;
        for payload in raws {
            let Ok(payload) = serde_json::from_str::<Value>(&payload) else {
                continue;
            };
            if payload.get("delivery").and_then(Value::as_str) == Some(delivery) {
                return Ok(true);
            }
        }
        Ok(false)
    }

    /// Record one durable route failure. Missing/replaced recipients are
    /// intentionally not retried into a later alias registration: the
    /// unresolved event keeps the result visible to the monitor/operator.
    #[allow(clippy::too_many_arguments)]
    pub(in crate::store) fn handoff_unresolved(
        &self,
        tx: &impl crate::store::StoreConn,
        task_id: Option<&str>,
        recipient: &str,
        delivery: &str,
        source: &str,
        source_message: &str,
        reason: &str,
        expected: Option<&Value>,
        current: Option<&Agent>,
    ) -> Result<()> {
        if self.handoff_unresolved_exists(tx, delivery)? {
            return Ok(());
        }

        let job_id = if let Some(task_id) = task_id {
            match tx.query_row("SELECT job_id FROM tasks WHERE id=?", [task_id], |row| {
                row.get::<_, String>(0)
            }) {
                Ok(job_id) => Some(job_id),
                Err(rusqlite::Error::QueryReturnedNoRows) => None,
                Err(error) => return Err(error.into()),
            }
        } else {
            None
        };
        Self::event_scoped(
            tx,
            Self::DAEMON_STREAM,
            "handoff_unresolved",
            json!({
                "recipient": recipient,
                "delivery": delivery,
                "source": source,
                "source_message": source_message,
                "task": task_id,
                "reason": reason,
                "expected_identity": expected.cloned().unwrap_or(Value::Null),
                "current_identity": current.map(Self::agent_identity).unwrap_or(Value::Null),
            }),
            job_id.as_deref(),
            task_id,
        )
    }

    fn fail_unresolved_routed(
        &self,
        tx: &impl crate::store::StoreConn,
        message: &Message,
        recipient: &Agent,
        expected: Option<&Value>,
        reason: &str,
    ) -> Result<()> {
        let result = json!({
            "status": "failed",
            "via": "handoff_unresolved",
            "message": message.id,
            "source": message.source,
            "reason": reason,
        });
        tx.execute(
            "UPDATE messages SET state='failed',result=?,error=?,completed=?
             WHERE id=? AND state='queued'",
            params![
                result.to_string(),
                format!("routed delivery withheld: {reason}"),
                now(),
                message.id
            ],
        )?;
        self.handoff_unresolved(
            tx,
            message.task_id.as_deref(),
            &message.alias,
            &message.id,
            &message.source,
            &message.id,
            reason,
            expected,
            Some(recipient),
        )
    }

    /// Atomically take the next queued message for `alias` — the oldest
    /// of the highest rank ([`QUEUE_ORDER_SQL`]) — and mark it
    /// `submitting`. The actor is the only caller; one actor per alias
    /// keeps turns serialized.
    pub fn take_queued(&self, alias: &str) -> Result<Take> {
        self.take_queued_app_proven(alias, None)
    }
    #[cfg(all(debug_assertions, feature = "test-seam"))]
    #[doc(hidden)]
    pub fn take_queued_app_proven(&self, alias: &str, proof: Option<(&str, &str)>) -> Result<Take> {
        self.take_queued_inner(alias, proof, false)
            .map(|(take, _)| take)
    }

    #[cfg(not(all(debug_assertions, feature = "test-seam")))]
    pub(crate) fn take_queued_app_proven(
        &self,
        alias: &str,
        proof: Option<(&str, &str)>,
    ) -> Result<Take> {
        self.take_queued_inner(alias, proof, false)
            .map(|(take, _)| take)
    }

    #[doc(hidden)]
    pub fn take_queued_for_actor(
        &self,
        alias: &str,
        proof: Option<(&str, &str)>,
    ) -> Result<ActorTake> {
        self.take_queued_inner(alias, proof, true)
    }

    fn take_queued_inner(
        &self,
        alias: &str,
        proof: Option<(&str, &str)>,
        actor: bool,
    ) -> Result<ActorTake> {
        self.write_tx(|conn| {
            let tx = &mut *conn;
            let agent = self.agent_in(&tx, alias)?;
            if !agent.enabled {
                return Ok((Take::Stop, None));
            }
            // CAD-250: the actor serializes report-owing turns. While one is
            // `running` (delivered, its report still owed), only routed
            // notifications and nudges — fire-and-forget, complete at paste —
            // may be claimed; every other delivery stays `queued`, never refused,
            // until that turn is reported, reconciled or bounded to
            // `unknown`.
            // CAD-565: the running turn's token rides along — a nudge binds
            // to it at claim (below) and is rechecked against it, in this
            // same transaction, on every later claim.
            let running_turn: Option<String> = tx.query_opt(
                &format!(
                    "SELECT turn_id FROM messages WHERE alias=? AND state='running'
                                 AND source NOT IN {TURNLESS_SOURCES_SQL} ORDER BY seq LIMIT 1"
                ),
                [alias],
                |r| r.get(0),
            )?;
            let holding = running_turn.is_some();
            let next_sql = if holding {
                format!(
                    "SELECT * FROM messages WHERE alias=? AND state='queued'
                             AND source IN {TURNLESS_SOURCES_SQL} {QUEUE_ORDER_SQL} LIMIT 1"
                )
            } else {
                format!(
                    "SELECT * FROM messages WHERE alias=? AND state='queued'
                             {QUEUE_ORDER_SQL} LIMIT 1"
                )
            };
            loop {
                let next = tx.query_row(&next_sql, [alias], row_message).ok();
                // CAD-810: a topic notice never reaches the actor. It is made
                // available here, in this transaction, after its provenance and
                // the recipient's identity are proven; the adapter, the turn
                // slot, `busy` and `submitting` are never touched.
                if let Some(notice) = next.as_ref().filter(|m| m.is_topic_notice()) {
                    self.consume_topic_notice_in(&tx, &agent, notice)?;
                    continue;
                }
                let Some(message) = next else {
                    // A prior routed row in this same transaction may have
                    // been failed as unresolved before the queue became empty.
                    // Commit that durable evidence even though no message is
                    // returned to the actor.
                    return Ok((Take::Empty, None));
                };
                if message.source == "app_run_dispatch" {
                    let (expected, bundle) = proof.ok_or_else(|| {
                        Error::rejected("app claim requires fresh filesystem installation proof")
                    })?;
                    if expected != message.id {
                        return Err(Error::rejected("app claim head changed"));
                    }
                    self.app_message_admit_in(&tx, &message, bundle)?;
                }
                if message.is_routed() {
                    let expected =
                        self.queued_recipient_identity(&tx, alias, &message.id, &message.source)?;
                    let reason = match expected.as_ref() {
                        None => Some("recipient_identity_unavailable"),
                        Some(expected) if !Self::identity_matches(expected, &agent) => {
                            Some("recipient_identity_changed")
                        }
                        Some(_) => None,
                    };
                    if let Some(reason) = reason {
                        self.fail_unresolved_routed(
                            &tx,
                            &message,
                            &agent,
                            expected.as_ref(),
                            reason,
                        )?;
                        continue;
                    }
                }
                if message.is_nudge() {
                    // CAD-565: a nudge enters the turn that was running when
                    // it was claimed — bound to it here, atomically, and the
                    // binding is rechecked on every claim. Only while *that*
                    // turn still runs does the nudge pass; an idle agent has
                    // nothing to steer and a nudge bound to an ended turn
                    // must never land in a later one. Skipped means
                    // `cancelled` with a persisted `skipped_inactive`
                    // result — Codex's `SkippedInactive` shape — so the
                    // delivery outcome is durable and readable.
                    let live = running_turn.as_deref();
                    let bound = message.turn_id.as_deref();
                    if bound.map_or(live.is_none(), |t| Some(t) != live) {
                        let result = json!({
                            "status": "skipped",
                            "via": "skipped_inactive",
                            "reason": "no running turn to steer — a nudge is never replayed",
                        });
                        let n = tx.execute(
                            "UPDATE messages SET state='cancelled',result=?,completed=?
                                     WHERE id=? AND state='queued'",
                            params![result.to_string(), now(), message.id],
                        )?;
                        if n == 1 {
                            Self::event(
                                &tx,
                                alias,
                                "nudge_cancelled",
                                json!({"message": message.id, "was": "queued",
                                               "state": "cancelled",
                                               "reason": "skipped_inactive"}),
                            )?;
                        }
                        continue;
                    }
                    if bound.is_none() {
                        tx.execute(
                            "UPDATE messages SET turn_id=? WHERE id=? AND state='queued'",
                            params![live.unwrap_or_default(), message.id],
                        )?;
                    }
                }
                tx.execute(
                    "UPDATE messages SET state='submitting',started=? WHERE id=?",
                    params![now(), message.id],
                )?;
                tx.execute(
                    "UPDATE agents SET state='busy',updated=? WHERE alias=?",
                    params![now(), alias],
                )?;
                Self::event(&tx, alias, "submitting", json!({"message": message.id}))?;
                let claim = (actor && agent.provider == "pi" && agent.endpoint_kind == "managed")
                    .then(|| NativeTurnClaim {
                        store: Arc::clone(&self.seal_state),
                        agent_uid: agent.uid,
                        message_seq: message.seq,
                        // This is the submitting row just inserted above. It
                        // distinguishes retries even at identical clock ticks.
                        submission_seq: tx.last_insert_rowid(),
                    });
                return Ok((Take::Message(Box::new(message)), claim));
            }
        })
    }

    /// CAD-810: make one daemon topic notice available to its recipient,
    /// in the claim's transaction. It is never a turn: no adapter call, no
    /// session switch, no turn slot or token, no `busy`/`submitting`.
    ///
    /// Provenance is required, not a source string: the message must have a
    /// `topic_deliveries` row whose `uid` is the recipient's CURRENT uid and
    /// whose `message_id` is this message. The enqueue-time identity fence
    /// (the same binding routed rows use) must also still match, so a reused
    /// alias never receives a notice queued for its predecessor. A failed
    /// proof fails the notice closed and no turn starts.
    ///
    /// The notice ends `available`: it has been made readable, which is not
    /// the same as seen. A later explicit read exposes it; nothing here
    /// marks it completed or delivered to a turn.
    fn consume_topic_notice_in(
        &self,
        tx: &impl crate::store::StoreConn,
        agent: &Agent,
        notice: &Message,
    ) -> Result<()> {
        let delivery_uid: Option<String> = tx.query_opt(
            "SELECT uid FROM topic_deliveries WHERE message_id=?",
            [notice.id.as_str()],
            |r| r.get(0),
        )?;
        let proven = delivery_uid.as_deref() == Some(agent.uid.as_str());
        let fenced =
            match self.queued_recipient_identity(tx, &agent.alias, &notice.id, &notice.source)? {
                Some(expected) => Self::identity_matches(&expected, agent),
                None => false,
            };
        let state = if proven && fenced {
            "available"
        } else {
            "refused"
        };
        let reason = if !proven {
            "delivery_provenance_mismatch"
        } else if !fenced {
            "recipient_identity_changed"
        } else {
            "ok"
        };
        tx.execute(
            "UPDATE messages SET state=?, result=?, completed=? WHERE id=? AND state='queued'",
            params![
                state,
                json!({"status": state, "via": "topic_notice", "reason": reason}).to_string(),
                now(),
                notice.id
            ],
        )?;
        Self::event(
            tx,
            &agent.alias,
            "topic_notice_available",
            json!({"message": notice.id, "state": state, "reason": reason}),
        )?;
        Ok(())
    }

    /// Record that the provider acknowledged a turn start, inside a caller's
    /// open transaction. Returns the message's alias so the caller can apply
    /// its own edges without a second write.
    pub(in crate::store) fn mark_running_in(
        tx: &impl crate::store::StoreConn,
        message_id: &str,
        turn_id: &str,
    ) -> Result<String> {
        tx.execute(
            "UPDATE messages SET state='running',turn_id=? WHERE id=?",
            params![turn_id, message_id],
        )?;
        let alias: String =
            tx.query_row("SELECT alias FROM messages WHERE id=?", [message_id], |r| {
                r.get(0)
            })?;
        Self::event(
            tx,
            &alias,
            "turn_started",
            json!({"message": message_id, "turn_id": turn_id}),
        )?;
        Ok(alias)
    }

    /// Record that the provider acknowledged a turn start.
    pub fn mark_running(&self, message_id: &str, turn_id: &str) -> Result<()> {
        self.write_tx(|conn| {
            let tx = &mut *conn;
            let alias = Self::mark_running_in(tx, message_id, turn_id)?;
            // Task edge: a task-attached kickoff observed running moves the
            // task dispatched → running (guarded — cancelled/advanced tasks
            // are untouched).
            self.task_on_running(tx, message_id, &alias)?;
            Ok(())
        })
    }

    /// Claim an `unknown` cloud kickoff for restart/reconcile. The guarded
    /// transition ensures one recovery consumer; the create replay and
    /// stop use the original kickoff identity.
    pub fn claim_cloud_recovery(&self, message_id: &str, turn_id: &str) -> Result<bool> {
        self.write_tx(|conn| {
            let tx = &mut *conn;
            let changed = tx.execute(
                "UPDATE messages SET state='running',turn_id=? \
                 WHERE id=? AND state='unknown'",
                params![turn_id, message_id],
            )?;
            if changed == 0 {
                return Ok(false);
            }
            let alias: String =
                tx.query_row("SELECT alias FROM messages WHERE id=?", [message_id], |r| {
                    r.get(0)
                })?;
            Self::event(
                &tx,
                &alias,
                "cloud_recovery_claimed",
                json!({"message": message_id, "turn_id": turn_id}),
            )?;
            self.task_on_running(&tx, message_id, &alias)?;
            Ok(true)
        })
    }

    /// Claim a queued kickoff for a non-actor backend. Returns `false` when
    /// the message was cancelled or already claimed, so the caller must not
    /// start an external job or resurrect a terminal delivery.
    pub fn mark_running_queued(&self, message_id: &str, turn_id: &str) -> Result<bool> {
        self.write_tx(|conn| {
            let tx = &mut *conn;
            let changed = tx.execute(
                "UPDATE messages SET state='running',turn_id=? \
                 WHERE id=? AND state='queued'",
                params![turn_id, message_id],
            )?;
            if changed == 0 {
                return Ok(false);
            }
            let alias: String =
                tx.query_row("SELECT alias FROM messages WHERE id=?", [message_id], |r| {
                    r.get(0)
                })?;
            Self::event(
                &tx,
                &alias,
                "turn_started",
                json!({"message": message_id, "turn_id": turn_id}),
            )?;
            self.task_on_running(&tx, message_id, &alias)?;
            Ok(true)
        })
    }

    /// Record an operator stop request for a running cloud kickoff. The
    /// poller observes it and calls the AOS stop route; the event is the
    /// durable handoff because the runner is not an AgentCtl.
    pub fn request_cloud_stop(&self, message_id: &str) -> Result<()> {
        self.write_tx(|conn| {
            let tx = &mut *conn;
            let alias: String =
                tx.query_row("SELECT alias FROM messages WHERE id=?", [message_id], |r| {
                    r.get(0)
                })?;
            let publishing: i64 = tx.query_row(
                "SELECT COUNT(*) FROM events WHERE kind='cloud_publication_started' \
                 AND json_extract(payload,'$.message')=? AND alias=?",
                params![message_id, alias],
                |r| r.get(0),
            )?;
            if publishing > 0 {
                return Err(Error::rejected(
                    "cloud dispatch is already completing; the stop was refused",
                ));
            }
            Self::event(
                &tx,
                &alias,
                "cloud_stop_requested",
                json!({"message": message_id}),
            )?;
            Ok(())
        })
    }

    /// Serialize the first publication write with a concurrent operator
    /// stop. A stop that commits first makes this return `false`; once this
    /// commits, `request_cloud_stop` refuses to cancel the completion.
    pub fn begin_cloud_publication(&self, message_id: &str) -> Result<bool> {
        self.write_tx(|conn| {
            let tx = &mut *conn;
            let alias: String =
                tx.query_row("SELECT alias FROM messages WHERE id=?", [message_id], |r| {
                    r.get(0)
                })?;
            let stopped: i64 = tx.query_row(
                "SELECT COUNT(*) FROM events WHERE kind='cloud_stop_requested' \
                 AND json_extract(payload,'$.message')=? AND alias=?",
                params![message_id, alias],
                |r| r.get(0),
            )?;
            if stopped > 0 {
                return Ok(false);
            }
            Self::event(
                &tx,
                &alias,
                "cloud_publication_started",
                json!({"message": message_id}),
            )?;
            Ok(true)
        })
    }

    /// Mark that a create request is about to be sent. A later definitive
    /// refusal cannot be assumed to mean no remote exists: an earlier
    /// attempt may have created it before its response was lost.
    pub fn note_cloud_create_attempt(&self, message_id: &str) -> Result<()> {
        self.write_tx(|conn| {
            let tx = &mut *conn;
            let alias: String =
                tx.query_row("SELECT alias FROM messages WHERE id=?", [message_id], |r| {
                    r.get(0)
                })?;
            Self::event(
                &tx,
                &alias,
                "cloud_create_attempted",
                json!({"message": message_id}),
            )?;
            Ok(())
        })
    }

    /// Whether any create request was already attempted for this kickoff.
    pub fn cloud_create_attempted(&self, message_id: &str) -> Result<bool> {
        self.read_tx(|conn| {
            let count: i64 = conn.query_row(
                "SELECT COUNT(*) FROM events WHERE kind='cloud_create_attempted' \
                 AND json_extract(payload,'$.message')=? \
                 AND alias=(SELECT alias FROM messages WHERE id=?)",
                params![message_id, message_id],
                |r| r.get(0),
            )?;
            Ok(count > 0)
        })
    }

    /// Authorize one create attempt and record it in the same transaction
    /// as the stop check. A stop that wins before the first attempt means
    /// no remote may be created. Once an attempt is recorded, a later
    /// definitive refusal is not proof that no remote exists.
    /// Returns `(authorized, had_prior_attempt)`.
    pub fn authorize_cloud_create(&self, message_id: &str) -> Result<(bool, bool)> {
        self.write_tx(|conn| {
            let tx = &mut *conn;
            let alias: String =
                tx.query_row("SELECT alias FROM messages WHERE id=?", [message_id], |r| {
                    r.get(0)
                })?;
            let stopped: i64 = tx.query_row(
                "SELECT COUNT(*) FROM events WHERE kind='cloud_stop_requested' \
                 AND json_extract(payload,'$.message')=? AND alias=?",
                params![message_id, alias],
                |r| r.get(0),
            )?;
            let attempted: i64 = tx.query_row(
                "SELECT COUNT(*) FROM events WHERE kind='cloud_create_attempted' \
                 AND json_extract(payload,'$.message')=? AND alias=?",
                params![message_id, alias],
                |r| r.get(0),
            )?;
            if stopped > 0 && attempted == 0 {
                return Ok((false, false));
            }
            Self::event(
                &tx,
                &alias,
                "cloud_create_attempted",
                json!({"message": message_id}),
            )?;
            Ok((true, attempted > 0))
        })
    }

    /// Whether an operator stop was requested for this kickoff.
    pub fn cloud_stop_requested(&self, message_id: &str) -> Result<bool> {
        self.read_tx(|conn| {
            let count: i64 = conn.query_row(
                "SELECT COUNT(*) FROM events WHERE kind='cloud_stop_requested' \
                 AND json_extract(payload,'$.message')=? \
                 AND alias=(SELECT alias FROM messages WHERE id=?)",
                params![message_id, message_id],
                |r| r.get(0),
            )?;
            Ok(count > 0)
        })
    }

    /// Return a cloud kickoff to `queued` when its remote job's state could
    /// not be proven and the stop was not confirmed. The guarded claim
    /// token means only the consumer that claimed this delivery can release
    /// it; a retry then re-enters the same task/revision remote job.
    pub fn requeue_cloud_claim(&self, message_id: &str, turn_id: &str) -> Result<bool> {
        self.write_tx(|conn| {
            let tx = &mut *conn;
            let changed = tx.execute(
                "UPDATE messages SET state='queued',turn_id=NULL \
                 WHERE id=? AND state='running' AND turn_id=?",
                params![message_id, turn_id],
            )?;
            if changed == 0 {
                return Ok(false);
            }
            let alias: String =
                tx.query_row("SELECT alias FROM messages WHERE id=?", [message_id], |r| {
                    r.get(0)
                })?;
            Self::event(
                &tx,
                &alias,
                "turn_requeued",
                json!({"message": message_id, "turn_id": turn_id,
                       "reason": "cloud sandbox job state unproven"}),
            )?;
            Ok(true)
        })
    }

    /// Return a `submitting` message to `queued` — the submission gate
    /// refused before any paste, so retry is safe.
    pub fn requeue(&self, message_id: &str) -> Result<()> {
        self.write_tx(|conn| {
            conn.execute(
                "UPDATE messages SET state='queued',started=NULL
                         WHERE id=? AND state='submitting'",
                [message_id],
            )?;
            Ok(())
        })
    }

    /// PTY submission was accepted by the terminal: the message stays
    /// `running` (turn_id already recorded) with a durable `submitted`
    /// marker until an explicit ack/result report lands.
    pub fn mark_submitted(&self, message: &Message) -> Result<()> {
        self.write_tx(|conn| {
            let tx = &mut *conn;
            tx.execute(
                "UPDATE messages SET result=? WHERE id=? AND state='running'",
                params![
                    json!({"status": "submitted", "ack": Value::Null}).to_string(),
                    message.id
                ],
            )?;
            Self::event(
                &tx,
                &message.alias,
                "submitted",
                json!({"message": message.id, "turn_id": message.turn_id}),
            )?;
            Ok(())
        })
    }

    /// Explicit acknowledgement for a running message; it stays
    /// `running` until a result completes it — a pty result report, or
    /// (CAD-162) the adapter's turn result on a managed endpoint. Only a
    /// pty-style (explicitly reported) turn carries the `submitted`
    /// marker, so a managed ack never makes its turn `awaiting_report`.
    pub fn mark_ack(&self, message: &Message, text: Option<&str>) -> Result<()> {
        self.write_tx(|conn| {
            let tx = &mut *conn;
            let turn_result = tx
                .query_opt(
                    "SELECT provider, endpoint_kind FROM agents WHERE alias=?",
                    [&message.alias],
                    |r| {
                        Ok(registry::reports_turn_result(
                            &r.get::<_, String>(0)?,
                            &r.get::<_, String>(1)?,
                        ))
                    },
                )?
                .unwrap_or(false);
            let status = if turn_result {
                "acknowledged"
            } else {
                "submitted"
            };
            let n = tx.execute(
                "UPDATE messages SET result=? WHERE id=? AND state='running'",
                params![
                    json!({"status": status,
                                   "ack": {"text": text, "at": now()}})
                    .to_string(),
                    message.id
                ],
            )?;
            if n == 0 {
                return Err(Error::rejected(format!(
                    "Message {} is not awaiting a report (state {})",
                    message.id, message.state
                )));
            }
            Self::event(
                &tx,
                &message.alias,
                "acknowledged",
                json!({"message": message.id, "turn_id": message.turn_id}),
            )?;
            Ok(())
        })
    }
}
