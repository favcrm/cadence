use rusqlite::{params, OptionalExtension};
use serde_json::{json, Value};

use super::types::*;
use crate::error::{Error, Result};
use crate::proto::identifier;
use crate::store::agents::Agent;
use crate::store::StoreConn;
use crate::store::{now, Sender, Store};

impl Store {
    /// Read only the settlement state of the message bound to this exact turn.
    pub fn pty_report_state(&self, id: &str, token: &str) -> Result<PtyReportState> {
        let conn = self.conn();
        let state: Option<i64> = conn
            .query_row(
                "SELECT CASE
                    WHEN state='running' THEN 1
                    WHEN state='completed' AND json_valid(result) THEN
                        CASE WHEN json_extract(result, '$.via')=?3
                                  AND json_extract(result, '$.turn_id')=?2
                             THEN 2 ELSE 0 END
                    ELSE 0
                 END FROM messages WHERE id=?1 AND turn_id=?2",
                params![id, token, PTY_REPORT_VIA],
                |row| row.get(0),
            )
            .optional()?;
        Ok(match state {
            Some(1) => PtyReportState::Awaiting,
            Some(2) => PtyReportState::Accepted,
            _ => PtyReportState::Inactive,
        })
    }

    /// Enqueue a durable message. Client-supplied `id` makes retries of the
    /// exact same envelope idempotent; reusing an id with different content
    /// is a conflict, not a duplicate.
    pub fn enqueue(
        &self,
        alias: &str,
        body: &str,
        reply_to: Option<&str>,
        id: &str,
        source: &str,
    ) -> Result<(bool, String)> {
        self.enqueue_task(alias, body, reply_to, id, source, None)
    }

    /// `enqueue` with an optional task attachment (`send --task`,
    /// dispatch kickoffs). The task must exist; the message carries
    /// `task_id` so the daemon can drive task edges off its state.
    pub fn enqueue_task(
        &self,
        alias: &str,
        body: &str,
        reply_to: Option<&str>,
        id: &str,
        source: &str,
        task_id: Option<&str>,
    ) -> Result<(bool, String)> {
        self.enqueue_sent(
            alias,
            body,
            reply_to,
            id,
            source,
            task_id,
            &Sender::Unattributed,
        )
    }

    /// `enqueue_task` with the daemon's attribution of who queued it —
    /// the role of the entry a threaded agent's chat records
    /// (CAD-319). Only the daemon derives `sender`, from the connection.
    #[allow(clippy::too_many_arguments)]
    pub fn enqueue_sent(
        &self,
        alias: &str,
        body: &str,
        reply_to: Option<&str>,
        id: &str,
        source: &str,
        task_id: Option<&str>,
        sender: &Sender,
    ) -> Result<(bool, String)> {
        self.enqueue_steered(
            alias,
            body,
            reply_to,
            id,
            source,
            task_id,
            None,
            None,
            sender,
            &Steer::NONE,
            None,
            None,
            None,
        )
    }

    /// CAD-1853: enqueue one canonical cloud request with the immutable
    /// source and recipient verified INSIDE this transaction.
    ///
    /// `Sender::Agent(alias)` is deliberately not trusted to re-resolve the
    /// alias: the caller's verified source UID and registration stamp must
    /// still match the live row, the alias must still be the pinned cloud
    /// recipient, and an existing message id must carry the same source and
    /// recipient. All of that is decided before the row or any external
    /// request exists, so an alias re-registration can neither capture the
    /// new turn nor inherit the reply. The message is marked `running`, and
    /// the durable operation witness is attached, in the same transaction —
    /// the local queue can never claim a cloud turn and a crash cannot leave
    /// a half-bound operation.
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn enqueue_cloud(
        &self,
        alias: &str,
        body: &str,
        reply_to: Option<&str>,
        id: &str,
        sender: &Sender,
        expected_recipient_uid: &str,
        expected_recipient_uid_context: Option<&str>,
        expected_sender_uid: Option<&str>,
        expected_sender_epoch: i64,
        cloud_agent_id: &str,
    ) -> Result<(bool, String)> {
        self.write_tx(|conn| {
            let tx = &mut *conn;
            let recipient = self.agent_in(&tx, alias)?;
            let contextual = expected_recipient_uid_context.unwrap_or(expected_recipient_uid);
            if recipient.uid != expected_recipient_uid || recipient.uid != contextual {
                return Err(Error::rejected(
                    "the cloud recipient changed before the request was queued; nothing was sent",
                ));
            }
            match sender {
                Sender::Agent(sender_alias) => {
                    let row = self.agent_in(&tx, sender_alias)?;
                    let epoch = crate::cloud_agent::registration_epoch(row.created);
                    if expected_sender_uid != Some(row.uid.as_str())
                        || epoch != expected_sender_epoch
                    {
                        return Err(Error::gate_coded(
                            "cloud_agent_source_stale",
                            "the invoking agent's registration changed before the request \
                             was queued; nothing was sent",
                        ));
                    }
                }
                Sender::Operator => {
                    if expected_sender_uid.is_some() {
                        return Err(Error::internal(
                            "an operator cloud send cannot claim an agent sender uid",
                        ));
                    }
                }
                _ => {
                    return Err(Error::internal(
                        "a cloud request has an operator or agent sender",
                    ))
                }
            }
            if let Some(existing) = self.message_in(&tx, id)? {
                let same = existing.alias == alias
                    && existing.source == crate::store::cloud_agent::MESSAGE_SOURCE
                    && existing.body == body
                    && existing.reply_to.as_deref() == reply_to
                    && existing.sender_uid.as_deref() == expected_sender_uid
                    && existing.recipient_uid.as_deref() == Some(recipient.uid.as_str());
                if !same {
                    return Err(Error::conflict_coded(
                        "cloud_agent_message_conflict",
                        "this cloud operation id is already bound to a different canonical \
                         message or identity; nothing was sent",
                    ));
                }
                self.cloud_agent_attach_in(&tx, cloud_agent_id, id, id, &recipient.uid)?;
                return Ok((true, existing.state));
            }
            let out = self.enqueue_tx_with_conversation(
                &tx,
                alias,
                body,
                reply_to,
                id,
                crate::store::cloud_agent::MESSAGE_SOURCE,
                None,
                None,
                None,
                sender,
                Priority::Normal,
                false,
                None,
                None,
                None,
                None,
                None,
                None,
                None,
            )?;
            Self::mark_running_in(&tx, id, &format!("cloud-{id}"))?;
            self.cloud_agent_attach_in(&tx, cloud_agent_id, id, id, &recipient.uid)?;
            Ok(out)
        })
    }

    /// `enqueue_sent` with steering (CAD-158): the new message's rank,
    /// and the still-`queued` messages it replaces — all in ONE
    /// transaction. Every named id must be `alias`'s own, still
    /// `queued` (never claimed, so never pasted), and an instruction:
    /// not a routed notice and not a task kickoff (`task cancel` owns
    /// that). Any other id refuses the whole call, naming it and its
    /// state, and nothing changes. Each superseded row keeps its history
    /// as `cancelled` with reason `superseded by <id>` and the caller,
    /// and its `reply_to` gets one `superseded` notice naming the new id.
    ///
    /// `issue`/`worktree` record the dispatch lane on the row
    /// (CAD-467): which issue's kickoff this is and the worktree it
    /// runs against. Only a dispatch may write them (CAD-378):
    /// `dispatch_send` resolves the lane daemon-side, `task_dispatch`
    /// reads its job rows; `send` refuses the fields outright and
    /// every other enqueue passes `None`.
    /// `refs` is the operator chat's cited rows (CAD-574): they land on
    /// the thread entry's payload and join the retry comparison — a
    /// resend naming different refs is the conflict it always was.
    /// `app` is the operator chat's server-verified App binding
    /// (CAD-802): same treatment — payload stamp plus retry
    /// comparison. Every other enqueue passes `None` for both.
    /// A retry of the same envelope is `duplicate` only when it names
    /// the same superseded set; otherwise it is a conflict.
    #[allow(clippy::too_many_arguments)]
    pub fn enqueue_steered(
        &self,
        alias: &str,
        body: &str,
        reply_to: Option<&str>,
        id: &str,
        source: &str,
        task_id: Option<&str>,
        issue: Option<&str>,
        worktree: Option<&str>,
        sender: &Sender,
        steer: &Steer,
        refs: Option<&Value>,
        app: Option<&Value>,
        attachments: Option<&Value>,
    ) -> Result<(bool, String)> {
        self.enqueue_steered_with_human_for(
            alias,
            None,
            body,
            reply_to,
            id,
            source,
            task_id,
            issue,
            worktree,
            sender,
            steer,
            refs,
            app,
            attachments,
            None,
        )
    }

    /// The one steering-enqueue body (CAD-1374 + CAD-1412): an optional
    /// expected recipient uid checked inside the write transaction AND
    /// the optional verified human stamped on the entry and `queued`
    /// event. Neither is a request field — both are daemon derivations;
    /// `None`/`None` is the ordinary path.
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn enqueue_steered_with_human_for(
        &self,
        alias: &str,
        expected_uid: Option<&str>,
        body: &str,
        reply_to: Option<&str>,
        id: &str,
        source: &str,
        task_id: Option<&str>,
        issue: Option<&str>,
        worktree: Option<&str>,
        sender: &Sender,
        steer: &Steer,
        refs: Option<&Value>,
        app: Option<&Value>,
        attachments: Option<&Value>,
        human: Option<&Value>,
    ) -> Result<(bool, String)> {
        self.enqueue_steered_for_with_conversation(
            alias,
            expected_uid,
            body,
            reply_to,
            id,
            source,
            task_id,
            issue,
            worktree,
            sender,
            steer,
            refs,
            app,
            attachments,
            None,
            human,
            None,
            None,
            None,
            None,
        )
    }

    /// `authorized_until` is daemon-derived and checked after acquiring
    /// the queue writer. Ordinary sends pass `None`.
    #[allow(clippy::too_many_arguments)]
    #[doc(hidden)]
    pub fn enqueue_steered_for_with_conversation(
        &self,
        alias: &str,
        expected_uid: Option<&str>,
        body: &str,
        reply_to: Option<&str>,
        id: &str,
        source: &str,
        task_id: Option<&str>,
        issue: Option<&str>,
        worktree: Option<&str>,
        sender: &Sender,
        steer: &Steer,
        refs: Option<&Value>,
        app: Option<&Value>,
        attachments: Option<&Value>,
        conversation: Option<&str>,
        human: Option<&Value>,
        media_refs: Option<&Value>,
        authorized_until: Option<f64>,
        selection: Option<IssueSelection>,
        request_post: Option<&str>,
    ) -> Result<(bool, String)> {
        self.enqueue_steered_for_with_channel_binding(
            alias,
            expected_uid,
            body,
            reply_to,
            id,
            source,
            task_id,
            issue,
            worktree,
            sender,
            steer,
            refs,
            app,
            attachments,
            conversation,
            human,
            media_refs,
            authorized_until,
            selection,
            request_post,
            None,
        )
    }

    /// Variant of [`Self::enqueue_steered_for_with_conversation`] that binds a
    /// channel/ticket `@mention` provenance row atomically inside the enqueue write tx
    /// before any caller wakes the agent.
    #[allow(clippy::too_many_arguments)]
    #[doc(hidden)]
    pub fn enqueue_steered_for_with_channel_binding(
        &self,
        alias: &str,
        expected_uid: Option<&str>,
        body: &str,
        reply_to: Option<&str>,
        id: &str,
        source: &str,
        task_id: Option<&str>,
        issue: Option<&str>,
        worktree: Option<&str>,
        sender: &Sender,
        steer: &Steer,
        refs: Option<&Value>,
        app: Option<&Value>,
        attachments: Option<&Value>,
        conversation: Option<&str>,
        human: Option<&Value>,
        media_refs: Option<&Value>,
        authorized_until: Option<f64>,
        selection: Option<IssueSelection>,
        request_post: Option<&str>,
        channel_binding: Option<crate::store::human_threads::ChannelPostRequestBinding<'_>>,
    ) -> Result<(bool, String)> {
        self.write_tx(|conn| {
            let tx = &mut *conn;
            if let Some(uid) = expected_uid {
                if self.agent_in(&tx, alias)?.uid != uid {
                    return Err(Error::rejected(
                        "Recipient changed before the request was queued; nothing was sent",
                    ));
                }
            }
            let mut named: Vec<&str> = Vec::new();
            for m in steer.supersedes {
                if !named.contains(&m.as_str()) {
                    named.push(m);
                }
            }
            let retry = self.message_in(&tx, id)?.is_some();
            let superseded = if retry {
                // The envelope itself is compared by `enqueue_tx`; the
                // superseded set is part of it.
                let mut replaced = Self::superseded_by_in(&tx, id)?;
                replaced.sort();
                let mut wanted: Vec<String> = named.iter().map(|m| m.to_string()).collect();
                wanted.sort();
                if replaced != wanted {
                    return Err(Error::rejected(
                        "Message id was already used with different content",
                    ));
                }
                Vec::new()
            } else {
                named
                    .iter()
                    .map(|m| self.supersedable_in(&tx, alias, m))
                    .collect::<Result<Vec<_>>>()?
            };
            // Existing-envelope retries mint no work; new turns must still
            // be authorized after the connection and SQLite writer waits.
            if !retry
                && authorized_until
                    .is_some_and(|until| crate::issue::time::now_epoch() as f64 >= until)
            {
                return Err(Error::rejected(
                    "the bound grant expired before the queue write — nothing was queued",
                ));
            }
            let out = self.enqueue_tx_with_conversation(
                &tx,
                alias,
                body,
                reply_to,
                id,
                source,
                task_id,
                issue,
                worktree,
                sender,
                steer.priority,
                false,
                refs,
                app,
                attachments,
                human,
                conversation,
                media_refs,
                selection,
            )?;
            if let Some(post) = request_post {
                crate::store::topics::bind_request_in(&tx, post, id)?;
            }
            if let Some(cb) = channel_binding {
                if cb.bind_primary_topic_post {
                    crate::store::topics::bind_request_in(&tx, cb.post_id, id)?;
                }
                Self::human_room_bind_post_request_in(
                    &tx,
                    cb.post_id,
                    cb.agent_uid,
                    id,
                    cb.origin_actor,
                    cb.authority_mode,
                )?;
            }
            for old in &superseded {
                self.supersede_in(&tx, old, id, steer)?;
            }
            self.notify_superseded(&tx, &superseded, id, steer)?;
            if !retry && steer.is_steering() {
                Self::event_scoped(
                    &tx,
                    alias,
                    "steered",
                    json!({"message": id, "priority": steer.priority.as_str(),
                                   "supersedes": named, "by": steer.by,
                                   "by_kind": steer.by_kind}),
                    None,
                    task_id,
                )?;
            }
            Ok(out)
        })
    }

    /// CAD-445: a message the daemon itself originates — a master wake,
    /// and any later system message. The only way in for an id with
    /// [`crate::proto::DAEMON_MESSAGE_PREFIX`] or a source of
    /// [`crate::proto::DAEMON_SOURCES`]; every other enqueue refuses both.
    /// Unattributed (a system entry in a thread), owing no report.
    /// CAD-468: `nudge` is daemon-writable too — the silent-end report
    /// reminder rides the turnless nudge lane; its `sys-` id still
    /// proves daemon provenance (no caller can mint the prefix, and no
    /// caller path reaches this enqueue). The id's kind segment must
    /// be the source — `sys-nudge-…` is a daemon nudge, `sys-wake-…` a
    /// wake; a crossed pair is refused like any other mismatch.
    pub fn enqueue_daemon(
        &self,
        alias: &str,
        body: &str,
        id: &str,
        source: &str,
    ) -> Result<(bool, String)> {
        let daemon_id = format!("{}{}-", crate::proto::DAEMON_MESSAGE_PREFIX, source);
        if !(crate::proto::DAEMON_SOURCES.contains(&source) || source == NUDGE_SOURCE)
            || !id.starts_with(&daemon_id)
        {
            return Err(Error::internal(format!(
                "a daemon message needs a daemon id and source, not {id}/{source}"
            )));
        }
        self.enqueue_daemon_task(alias, body, id, source, None)
    }

    /// `enqueue_daemon` carrying a task tag (CAD-506): a pending
    /// effect's outcome lands as a daemon message on the task's lane —
    /// `task_id` names the task the staged call belonged to, validated
    /// by `enqueue_tx_as` like any other.
    pub fn enqueue_daemon_task(
        &self,
        alias: &str,
        body: &str,
        id: &str,
        source: &str,
        task_id: Option<&str>,
    ) -> Result<(bool, String)> {
        let daemon_id = format!("{}{}-", crate::proto::DAEMON_MESSAGE_PREFIX, source);
        if !(crate::proto::DAEMON_SOURCES.contains(&source) || source == NUDGE_SOURCE)
            || !id.starts_with(&daemon_id)
        {
            return Err(Error::internal(format!(
                "a daemon message needs a daemon id and source, not {id}/{source}"
            )));
        }
        self.write_tx(|conn| {
            let tx = &mut *conn;
            let out = self.enqueue_tx_as(
                &tx,
                alias,
                body,
                None,
                id,
                source,
                task_id,
                None,
                None,
                &Sender::Unattributed,
                Priority::Normal,
                true,
                None,
                None,
                None,
                None,
            )?;
            Ok(out)
        })
    }

    /// The ids a steering send superseded, oldest first.
    fn superseded_by_in(tx: &impl crate::store::StoreConn, id: &str) -> Result<Vec<String>> {
        let ids = tx.query_vec(
            "SELECT id FROM messages WHERE state='cancelled'
             AND json_extract(result,'$.superseded_by')=? ORDER BY seq",
            [id],
            |r| r.get::<_, String>(0),
        )?;
        Ok(ids)
    }

    /// CAD-158 fail-closed gate: `id` may be superseded by a send to
    /// `alias` only while it is `alias`'s own still-`queued` instruction.
    /// The refusal names the id and what it is.
    fn supersedable_in(
        &self,
        tx: &impl crate::store::StoreConn,
        alias: &str,
        id: &str,
    ) -> Result<Message> {
        let refuse = |why: String| {
            Error::rejected(format!(
                "--supersedes refused, nothing changed: message '{id}' {why} — only \
                 {alias}'s own still-queued instructions can be superseded"
            ))
        };
        let Some(message) = self.message_in(tx, id)? else {
            return Err(refuse("is unknown".to_string()));
        };
        if message.alias != alias {
            return Err(refuse(format!(
                "is agent '{}''s (state {})",
                message.alias, message.state
            )));
        }
        if message.state != "queued" {
            return Err(refuse(format!("is {}", message.state)));
        }
        if message.is_routed() {
            return Err(refuse(format!(
                "is a routed {} (state queued), not an instruction",
                message.source
            )));
        }
        if message.source == "job_dispatch" {
            return Err(refuse(format!(
                "is task '{}''s kickoff (state queued) — `cadence task cancel` owns it",
                message.task_id.as_deref().unwrap_or_default()
            )));
        }
        Ok(message)
    }

    /// Cancel one validated `queued` row as superseded by `new_id`. The
    /// state-guarded UPDATE loses cleanly to a concurrent claim, and the
    /// caller's transaction then rolls back the whole send.
    fn supersede_in(
        &self,
        tx: &impl crate::store::StoreConn,
        message: &Message,
        new_id: &str,
        steer: &Steer,
    ) -> Result<()> {
        let reason = format!("superseded by {new_id}");
        let result = json!({
            "status": "cancelled", "via": "supersede",
            "by": steer.by, "by_kind": steer.by_kind,
            "reason": reason, "superseded_by": new_id,
        });
        let n = tx.execute(
            "UPDATE messages SET state='cancelled',result=?,completed=?
             WHERE id=? AND state='queued'",
            params![result.to_string(), now(), message.id],
        )?;
        if n == 0 {
            return Err(Error::rejected(format!(
                "--supersedes refused, nothing changed: message '{}' left queued \
                 state before the supersede committed",
                message.id
            )));
        }
        // Scoped like the row's own `queued` event: a superseded
        // `--task` follow-up leaves its cancellation on the task's
        // (and job's) stream, not only the agent's.
        let job_id: Option<String> = match message.task_id.as_deref() {
            Some(task) => tx
                .query_row("SELECT job_id FROM tasks WHERE id=?", [task], |r| r.get(0))
                .optional()?,
            None => None,
        };
        Self::event_scoped(
            tx,
            &message.alias,
            "cancelled",
            json!({"message": message.id, "by": steer.by, "by_kind": steer.by_kind,
                   "reason": reason, "superseded_by": new_id}),
            job_id.as_deref(),
            message.task_id.as_deref(),
        )?;
        Ok(())
    }

    /// One `superseded` notice per DISTINCT `reply_to` of the rows a
    /// steering send replaced, naming every replaced id and the new one —
    /// and none to the caller itself: a PM superseding its own queued
    /// instructions already knows, and N notices would be N wasted
    /// turns. The deterministic notice id is keyed on the first
    /// replaced row per recipient.
    fn notify_superseded(
        &self,
        tx: &impl crate::store::StoreConn,
        superseded: &[Message],
        new_id: &str,
        steer: &Steer,
    ) -> Result<()> {
        let mut targets: Vec<&str> = Vec::new();
        for m in superseded {
            if let Some(target) = m.reply_to.as_deref() {
                let caller = steer.by_kind == "agent" && target == steer.by;
                if !caller && !targets.contains(&target) {
                    targets.push(target);
                }
            }
        }
        for target in targets {
            let group: Vec<&Message> = superseded
                .iter()
                .filter(|m| m.reply_to.as_deref() == Some(target))
                .collect();
            let result = json!({
                "status": "cancelled", "via": "supersede",
                "by": steer.by, "by_kind": steer.by_kind,
                "reason": format!("superseded by {new_id}"),
                "superseded_by": new_id,
                "superseded": group.iter().map(|m| m.id.as_str()).collect::<Vec<_>>(),
            });
            self.route_notice(tx, group[0], "superseded", &result)?;
        }
        Ok(())
    }

    /// CAD-1015: a native nudge — steering bound to the turn that is
    /// running when the daemon submits it, delivered through the
    /// provider's own exact-turn input (`turn/steer`), never through
    /// the pane. Returns `(duplicate, state, bound_turn)` like
    /// `enqueue`, with the bound turn token the provider call must
    /// name.
    ///
    /// One `BEGIN IMMEDIATE` transaction does all of it:
    ///
    /// - **Validate against the live row.** The agent must be enabled,
    ///   `idle` or `busy` (a live endpoint — `endpoint` non-empty — is
    ///   what `busy` proves and what a native steer needs), and the
    ///   `target` snapshot the caller authorized — generation,
    ///   endpoint, session, thread — must still be exactly this row.
    ///   Any drift (a restart minted a new generation, a re-open moved
    ///   the session) is refused whole before anything is written.
    /// - **Dedupe by the envelope.** `enqueue_tx` compares body,
    ///   source, rank and every stamped field; a retry of the same
    ///   envelope returns `(true, stored_state, stored_turn)` — the
    ///   previously bound turn token, never a re-aim — and a same-id
    ///   different-body send is the usual conflict, never a second
    ///   row.
    /// - **Bind and submit atomically.** While a report-owing turn
    ///   (`running`, non-turnless, `turn_id` set) is in flight the new
    ///   row goes straight `queued -> submitting`, `turn_id` bound and
    ///   `started` stamped, in this same transaction — so no actor
    ///   claim (`take_queued` reads only `queued`) and no stop/restart
    ///   nudge sweep can interpose between the insert and the bind.
    ///   The `native_steer_submitting` event records message, turn and
    ///   caller. With no such turn the row goes terminal `cancelled`
    ///   (`skipped_inactive`, `native_turn_steering`) with a
    ///   `nudge_cancelled` event — steering for a moment that already
    ///   passed is never queued.
    ///
    /// The agent row is never touched here: the nudge owns no turn, so
    /// `agents.state` stays what the turn's own lifecycle left it, and
    /// the kickoff it runs beside is unaffected.
    pub fn begin_native_nudge(
        &self,
        target: &Agent,
        body: &str,
        id: &str,
        sender: &Sender,
        steer: &Steer,
    ) -> Result<(bool, String, Option<String>)> {
        self.write_tx(|conn| {
            let tx = &mut *conn;
            // The live row, not the caller's snapshot: every check below is
            // against what is durable now, in the write transaction.
            let current = self.agent_in(&tx, &target.alias)?;
            if !current.enabled {
                return Err(Error::rejected(format!(
                    "native steer refused, nothing changed: agent '{}' is disabled",
                    target.alias
                )));
            }
            if !matches!(current.state.as_str(), "idle" | "busy") {
                return Err(Error::rejected(format!(
                    "native steer refused, nothing changed: agent '{}' is {} — only a live \
                     idle|busy endpoint takes exact-turn input",
                    target.alias, current.state
                )));
            }
            let live_endpoint = current.endpoint.as_deref().filter(|e| !e.is_empty());
            // Stdio-managed sessions have no network endpoint address. Their
            // owned process and native session/thread identify the live runtime.
            let native_process = current.pid.is_some()
                && (current.session_id.as_deref().is_some_and(|s| !s.is_empty())
                    || current.thread_id.as_deref().is_some_and(|s| !s.is_empty()));
            if live_endpoint.is_none() && !native_process {
                return Err(Error::rejected(format!(
                    "native steer refused, nothing changed: agent '{}' has no live endpoint",
                    target.alias
                )));
            }
            // The snapshot the steer was authorized against must still be
            // the row: a re-open or restart that moved generation,
            // endpoint, session or thread makes the old target a different
            // endpoint, and steering it would land nowhere provable.
            let drift = [
                (
                    "generation",
                    target.generation.as_deref(),
                    current.generation.as_deref(),
                ),
                (
                    "endpoint",
                    target.endpoint.as_deref(),
                    current.endpoint.as_deref(),
                ),
                (
                    "session_id",
                    target.session_id.as_deref(),
                    current.session_id.as_deref(),
                ),
                (
                    "thread_id",
                    target.thread_id.as_deref(),
                    current.thread_id.as_deref(),
                ),
            ]
            .iter()
            .filter(|(_, was, now)| was != now)
            .map(|(field, _, _)| *field)
            .collect::<Vec<_>>();
            if !drift.is_empty()
                || target.pid != current.pid
                || target.pid_start != current.pid_start
            {
                return Err(Error::rejected(format!(
                    "native steer refused, nothing changed: agent '{}' no longer matches \
                     the authorized target ({} changed)",
                    target.alias,
                    drift.join(", ")
                )));
            }
            // The turn this nudge would steer: the report-owing row's
            // token, same rule `take_queued`'s hold uses.
            let running_turn: Option<(String, String)> = tx.query_opt(
                &format!(
                    "SELECT id,turn_id FROM messages WHERE alias=? AND state='running'
                         AND source NOT IN {TURNLESS_SOURCES_SQL}
                         AND turn_id IS NOT NULL AND turn_id != '' ORDER BY seq LIMIT 1"
                ),
                [&target.alias],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )?;
            let (duplicate, _) = self.enqueue_tx(
                &tx,
                &target.alias,
                body,
                None,
                id,
                NUDGE_SOURCE,
                None,
                None,
                None,
                sender,
                steer.priority,
                None,
                None,
                None,
            )?;
            if duplicate {
                // The stored row is authoritative: the retry learns the
                // bound turn and the state it is already in, never a
                // second enqueue. A conflicting envelope already refused
                // above.
                let stored = self
                    .message_in(&tx, id)?
                    .ok_or_else(|| Error::internal("deduped native nudge row vanished"))?;
                return Ok((true, stored.state, stored.turn_id));
            }
            let out = if let Some((target_message, turn)) = running_turn {
                // `submitting` in the same transaction the row was created
                // in: the claim gate and every nudge sweep see only
                // `queued`/`submitting`, so nothing can take or cancel the
                // row between its insert and this bind.
                let n = tx.execute(
                    "UPDATE messages SET state='submitting',turn_id=?,started=?,result=?
                     WHERE id=? AND state='queued'",
                    params![
                        turn,
                        now(),
                        json!({"target_message": target_message, "application": "unconfirmed"})
                            .to_string(),
                        id
                    ],
                )?;
                if n != 1 {
                    return Err(Error::internal(format!(
                        "native nudge {id} left queued state before its turn bind committed"
                    )));
                }
                Self::event(
                    &tx,
                    &target.alias,
                    "native_steer_submitting",
                    json!({"message": id, "turn": turn.clone(), "target_message": target_message,
                           "by": steer.by, "by_kind": steer.by_kind}),
                )?;
                // The returned token is the caller's steer target — the
                // same turn the event payload records.
                (false, "submitting".to_string(), Some(turn))
            } else {
                // No turn to steer: `skipped` is the durable outcome —
                // cancelled, never replayed, with the Codex
                // `skipped_inactive` via and the native-steer delivery
                // label. `nudge_cancelled` is the same event the other
                // nudge exits record.
                let result = json!({
                    "status": "skipped",
                    "via": "skipped_inactive",
                    "delivery": "native_turn_steering",
                    "reason": "no running turn to steer — a nudge is never replayed",
                });
                let n = tx.execute(
                    "UPDATE messages SET state='cancelled',result=?,completed=?
                     WHERE id=? AND state='queued'",
                    params![result.to_string(), now(), id],
                )?;
                if n != 1 {
                    return Err(Error::internal(format!(
                        "native nudge {id} left queued state before its skip committed"
                    )));
                }
                Self::event(
                    &tx,
                    &target.alias,
                    "nudge_cancelled",
                    json!({"message": id, "was": "queued", "state": "cancelled",
                           "reason": "skipped_inactive"}),
                )?;
                (false, "cancelled".to_string(), None)
            };
            Ok(out)
        })
    }

    /// CAD-1015: record what the provider's exact-turn steer answered
    /// for a `submitting` native nudge — the terminal the submit path
    /// left it in. `disposition` is the daemon's allowlisted account of
    /// the adapter's reply:
    ///
    /// - `queued` — the provider accepted the input into the bound
    ///   turn: `completed` with `result.status accepted`, outcome
    ///   `queued`, application `unconfirmed` (a wire ack is not proof
    ///   the model applied it).
    /// - `skipped_inactive` — the turn ended before the steer could
    ///   bind: `cancelled`, status `skipped`, outcome `not_applied`.
    /// - `rejected` — the provider refused the turn precondition:
    ///   `failed`.
    /// - `unknown` — the reply proved nothing either way: `unknown`,
    ///   which for a `nudge` source never fences.
    ///
    /// Only a currently-`submitting` `nudge` row with a non-empty bound
    /// `turn_id` may be written, and the UPDATE is guarded on exactly
    /// that — a stop or restart that already swept the row to its own
    /// terminal keeps that evidence; this call records the disposition
    /// event but overwrites nothing. This is deliberately not
    /// [`Store::finish`]/`finish_in`: the nudge owns no turn, so no
    /// `agents.state` idles, no `reply_to` routes, no task edge runs.
    pub fn finish_native_nudge(
        &self,
        id: &str,
        disposition: &str,
        reason: Option<&str>,
    ) -> Result<()> {
        let (to_state, mut result) = match disposition {
            "queued" => (
                "completed",
                json!({"status": "accepted", "outcome": "queued",
                       "application": "unconfirmed",
                       "via": "native_turn_steering", "reason": reason}),
            ),
            "skipped_inactive" => (
                "cancelled",
                json!({"status": "skipped", "outcome": "not_applied",
                       "via": "native_turn_steering", "reason": reason}),
            ),
            "rejected" => (
                "failed",
                json!({"status": "failed", "outcome": "rejected",
                       "via": "native_turn_steering", "reason": reason}),
            ),
            "unknown" => (
                "unknown",
                json!({"status": "unknown", "outcome": "unknown",
                       "via": "native_turn_steering", "reason": reason}),
            ),
            other => {
                return Err(Error::rejected(format!(
                    "native nudge disposition must be queued|skipped_inactive|rejected|unknown, \
                     not '{other}'"
                )));
            }
        };
        self.write_tx(|conn| {
            let tx = &mut *conn;
            let Some(message) = self.message_in(&tx, id)? else {
                return Err(Error::rejected(format!("No such message '{id}'")));
            };
            if message.source != NUDGE_SOURCE {
                return Err(Error::rejected(format!(
                    "Message '{id}' is source '{}' — only a native nudge takes a \
                     steer disposition",
                    message.source
                )));
            }
            if let Some(target_message) = message
                .result
                .as_ref()
                .and_then(|value| value.get("target_message"))
            {
                result["target_message"] = target_message.clone();
            }
            // The guard that makes this exactly-once and terminal-safe: the
            // row must still be the `submitting` row `begin_native_nudge`
            // wrote, bound to a real turn. `n = 0` means stop/restart or a
            // reconcile already moved it — that terminal evidence stands,
            // and the disposition still lands on the event stream below so
            // the provider's answer is never silently dropped.
            let bound = message
                .turn_id
                .as_deref()
                .filter(|t| !t.is_empty())
                .map(str::to_string);
            let n = match bound.as_deref() {
                Some(turn) => tx.execute(
                    "UPDATE messages SET state=?,result=?,completed=?
                     WHERE id=? AND state='submitting' AND source=? AND turn_id=?",
                    params![to_state, result.to_string(), now(), id, NUDGE_SOURCE, turn],
                )?,
                None => 0,
            };
            Self::event(
                &tx,
                &message.alias,
                "native_steer_disposition",
                json!({"message": id, "disposition": disposition,
                       "reason": reason, "turn": bound,
                       "recorded": n == 1}),
            )?;
            Ok(())
        })
    }

    /// Transactional enqueue — validation, idempotent dedupe, insert,
    /// `queued` event — usable inside a caller's `BEGIN IMMEDIATE`.
    /// Every caller-reachable path (`agent_send`, `thread_send`,
    /// `task_dispatch`, dispatch kickoffs) comes through here, and the
    /// daemon's reserved ids and sources are refused (CAD-445).
    #[allow(clippy::too_many_arguments)]
    pub(in crate::store) fn enqueue_tx(
        &self,
        tx: &impl crate::store::StoreConn,
        alias: &str,
        body: &str,
        reply_to: Option<&str>,
        id: &str,
        source: &str,
        task_id: Option<&str>,
        issue: Option<&str>,
        worktree: Option<&str>,
        sender: &Sender,
        priority: Priority,
        refs: Option<&Value>,
        app: Option<&Value>,
        attachments: Option<&Value>,
    ) -> Result<(bool, String)> {
        self.enqueue_tx_with_conversation(
            tx,
            alias,
            body,
            reply_to,
            id,
            source,
            task_id,
            issue,
            worktree,
            sender,
            priority,
            false,
            refs,
            app,
            attachments,
            None,
            None,
            None,
            None,
        )
    }

    /// [`Self::enqueue_tx`] carrying the verified human (CAD-1374).
    #[allow(clippy::too_many_arguments)]
    pub(in crate::store) fn enqueue_tx_human(
        &self,
        tx: &impl crate::store::StoreConn,
        alias: &str,
        body: &str,
        reply_to: Option<&str>,
        id: &str,
        source: &str,
        task_id: Option<&str>,
        issue: Option<&str>,
        worktree: Option<&str>,
        sender: &Sender,
        priority: Priority,
        refs: Option<&Value>,
        app: Option<&Value>,
        attachments: Option<&Value>,
        human: Option<&Value>,
    ) -> Result<(bool, String)> {
        self.enqueue_tx_with_conversation(
            tx,
            alias,
            body,
            reply_to,
            id,
            source,
            task_id,
            issue,
            worktree,
            sender,
            priority,
            false,
            refs,
            app,
            attachments,
            human,
            None,
            None,
            None,
        )
    }

    /// Transactional enqueue with optional human attribution and conversation.
    #[allow(clippy::too_many_arguments)]
    pub(in crate::store) fn enqueue_tx_with_conversation(
        &self,
        tx: &impl crate::store::StoreConn,
        alias: &str,
        body: &str,
        reply_to: Option<&str>,
        id: &str,
        source: &str,
        task_id: Option<&str>,
        issue: Option<&str>,
        worktree: Option<&str>,
        sender: &Sender,
        priority: Priority,
        daemon: bool,
        refs: Option<&Value>,
        app: Option<&Value>,
        attachments: Option<&Value>,
        human: Option<&Value>,
        conversation: Option<&str>,
        media_refs: Option<&Value>,
        selection: Option<IssueSelection>,
    ) -> Result<(bool, String)> {
        if !daemon {
            crate::proto::caller_message(id, source)?;
        }
        if body.is_empty() || body.len() > 48_000 {
            return Err(Error::rejected("Prompt must contain 1-48000 characters"));
        }
        identifier(id, "Message id")?;
        let target = self.agent_in(tx, alias)?;
        if target.archived_at.is_some() {
            return Err(Error::rejected(format!(
                "Agent '{alias}' is archived — its alias is reserved"
            )));
        }
        let reply_recipient = if let Some(target) = reply_to {
            let recipient = self.agent_in(tx, target)?;
            if target == alias {
                return Err(Error::rejected(
                    "An agent cannot automatically reply to itself",
                ));
            }
            Some(recipient)
        } else {
            None
        };
        if let Some(task) = task_id {
            if source != "app_run_dispatch" {
                Self::refuse_app_task(tx, task)?;
            }
            self.task_in(tx, task)?;
        }
        // CAD-1568: a CLI retry must retain its canonical principal, not
        // merely its lossy display source. Keep the existing local retry
        // contract: starting a chat may add operator attribution later.
        if let Some(old) = self.message_in(tx, id)? {
            let same_sender = match sender {
                Sender::Cli(authority) => {
                    old.sender.as_deref() == Some(authority.sender_label().as_str())
                }
                _ => !old
                    .sender
                    .as_deref()
                    .is_some_and(|label| label.starts_with("cli:")),
            };
            // `refs` lives on the enqueue's thread-entry payload, not
            // the message row — the stored side is read back so a
            // retry naming different refs conflicts like any field.
            let same = old.alias == alias
                && old.body == body
                && old.reply_to.as_deref() == reply_to
                && old.source == source
                && old.task_id.as_deref() == task_id
                && old.issue.as_deref() == issue
                && old.worktree.as_deref() == worktree
                && old.priority == priority
                && same_sender
                && Self::entry_refs_in(tx, id)? == refs.cloned()
                && Self::entry_app_in(tx, id)? == app.cloned()
                && Self::entry_attachments_in(tx, id)? == attachments.cloned()
                && Self::entry_human_in(tx, id)? == human.cloned()
                && Self::entry_media_refs_in(tx, id)? == media_refs.cloned()
                && Self::entry_conversation_in(tx, id)?.as_deref() == conversation;
            if !same {
                return Err(Error::rejected(
                    "Message id was already used with different content",
                ));
            }
            return Ok((true, old.state));
        }
        let (sender_uid, sender_label) = self.sender_identity_in(tx, sender)?;
        let recipient = self.agent_in(tx, alias)?;
        let recipient_uid = recipient.uid.clone();
        let recipient_label = recipient.alias.clone();
        tx.execute(
            "INSERT INTO messages(id,alias,body,reply_to,source,task_id,issue,worktree,priority,created,
                                  sender_uid,recipient_uid,sender,recipient)
             VALUES(?,?,?,?,?,?,?,?,?,?,?,?,?,?)",
            params![
                id,
                alias,
                body,
                reply_to,
                source,
                task_id,
                issue,
                worktree,
                priority.rank(),
                now(),
                sender_uid,
                recipient_uid,
                sender_label,
                recipient_label
            ],
        )?;
        let mut queued = json!({
            "message": id,
            "source": source,
            "reply_to": reply_to,
            "sender": sender.label(),
            "recipient_identity": reply_recipient
                .as_ref()
                .map(Self::agent_identity)
                // A topic notice binds its own recipient's identity: the
                // claim's alias-reuse fence compares it with the live row.
                .or_else(|| {
                    (source == crate::proto::TOPIC_NOTICE_SOURCE)
                        .then(|| Self::agent_identity(&recipient))
                }),
        });
        // CAD-1374: the verified human is recorded only when present, so a
        // legacy enqueue keeps the exact event shape it always had.
        if let Some(human) = human {
            queued["human"] = human.clone();
        }
        Self::event_scoped(tx, alias, "queued", queued, None, task_id)?;
        if source != "app_run_dispatch" {
            Self::thread_note_enqueued(
                tx,
                alias,
                sender,
                source,
                body,
                id,
                refs,
                app,
                attachments,
                human,
                conversation,
                media_refs,
            )?;
        }
        // CAD-1822: the context selection commits with the accepted NEW row.
        // The existing-id comparison above returns before this point, so a
        // duplicate or rejected envelope can never write or retarget
        // selection; a failure here rolls the message row back too.
        if let Some(selection) = selection {
            match selection {
                IssueSelection::Pin(payload) => {
                    Self::event(tx, alias, crate::context_pack::PIN_EVENT, payload)?;
                }
                IssueSelection::Disabled { task, reason } => {
                    if Self::has_context_state_in(tx, alias)? {
                        Self::event(
                            tx,
                            alias,
                            crate::context_pack::DISABLED_EVENT,
                            json!({"message": id, "task": task, "reason": reason}),
                        )?;
                    }
                }
            }
        }
        Ok((false, "queued".to_string()))
    }
    /// CAD-819: the uid of a live agent row, `None` when the alias is gone
    /// (a routed copy from a removed agent keeps its origin, not a uid).
    pub(in crate::store) fn agent_uid_of_in(
        &self,
        tx: &impl crate::store::StoreConn,
        alias: &str,
    ) -> Result<Option<String>> {
        Ok(self.agent_opt_in(tx, alias)?.map(|a| a.uid))
    }

    /// CAD-819: the stored participant identity for a daemon-derived
    /// sender: `(uid, label)`. An agent sender carries its uid and alias;
    /// the operator stores the fixed `operator` label with no uid; an
    /// unattributed caller stores neither (an unknown sender).
    fn sender_identity_in(
        &self,
        tx: &impl crate::store::StoreConn,
        sender: &Sender,
    ) -> Result<(Option<String>, Option<String>)> {
        Ok(match sender {
            Sender::Agent(alias) => (Some(self.agent_in(tx, alias)?.uid), Some(alias.clone())),
            Sender::Operator | Sender::OperatorChat => (None, Some("operator".into())),
            // CAD-1380: a member is attributed by label only, never as the
            // operator and never with an agent uid.
            Sender::Member(_) | Sender::VerifiedMember(_) => (None, Some("member".into())),
            // CAD-1568: a remote CLI principal is attributed by its
            // verified canonical `(org, sub)` key, never as the operator
            // and never with an agent uid — `cli:<canonical>` is the
            // durable per-principal identity the enqueue dedupe and a
            // cli-scoped readback own.
            Sender::Cli(auth) => (None, Some(auth.sender_label())),
            Sender::Unattributed => (None, None),
        })
    }

    #[allow(clippy::too_many_arguments)]
    pub(in crate::store) fn enqueue_tx_as(
        &self,
        tx: &impl crate::store::StoreConn,
        alias: &str,
        body: &str,
        reply_to: Option<&str>,
        id: &str,
        source: &str,
        task_id: Option<&str>,
        issue: Option<&str>,
        worktree: Option<&str>,
        sender: &Sender,
        priority: Priority,
        daemon: bool,
        refs: Option<&Value>,
        app: Option<&Value>,
        attachments: Option<&Value>,
        human: Option<&Value>,
    ) -> Result<(bool, String)> {
        self.enqueue_tx_with_conversation(
            tx,
            alias,
            body,
            reply_to,
            id,
            source,
            task_id,
            issue,
            worktree,
            sender,
            priority,
            daemon,
            refs,
            app,
            attachments,
            human,
            None,
            None,
            None,
        )
    }

    pub(in crate::store) fn message_in(
        &self,
        conn: &impl crate::store::StoreConn,
        id: &str,
    ) -> Result<Option<Message>> {
        match conn.query_row("SELECT * FROM messages WHERE id=?", [id], row_message) {
            Ok(m) => Ok(Some(m)),
            Err(rusqlite::Error::QueryReturnedNoRows) => Ok(None),
            Err(e) => Err(e.into()),
        }
    }
}
