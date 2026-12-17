use rusqlite::{params, OptionalExtension};
use serde_json::{json, Value};

use super::*;

impl Store {
    /// The verified App binding the enqueue note for `id` recorded
    /// (CAD-802), `None` when its payload carries none — the stored
    /// side of the retry's content comparison.
    pub(in crate::store) fn entry_app_in(tx: &impl StoreConn, id: &str) -> Result<Option<Value>> {
        Self::entry_payload_field_in(tx, id, "app")
    }

    /// The verified human the enqueue note for `id` recorded (CAD-1374),
    /// `None` when its payload carries none — the stored side of the
    /// retry's comparison, so a reused id under another human conflicts.
    pub(in crate::store) fn entry_human_in(tx: &impl StoreConn, id: &str) -> Result<Option<Value>> {
        Self::entry_payload_field_in(tx, id, "human")
    }

    /// The delivery-time App hint for `id` (CAD-802): the send-time
    /// stamp re-proved against the live store. An archived context, a
    /// revised or re-digested one, or any malformed stamp drops the
    /// hint — fail closed on the hint, never on the message, which
    /// delivers exactly as queued. Returns install, context, label
    /// and revision for the provider envelope; never profiles,
    /// secrets or digests.
    pub fn message_app(&self, message_id: &str) -> Result<Option<Value>> {
        // The store holds one mutex-guarded connection: scope the
        // guard so the re-proof below (which locks again) cannot
        // self-deadlock and wedge the daemon.
        let stamped = {
            let conn = self.conn();
            Self::entry_app_in(&conn, message_id)?
        };
        let Some(stamped) = stamped else {
            return Ok(None);
        };
        let obj = match stamped.as_object() {
            Some(obj) => obj,
            None => return Ok(None),
        };
        if obj.get("verified") != Some(&Value::Bool(true)) {
            return Ok(None);
        }
        let install = obj
            .get("install_id")
            .and_then(Value::as_str)
            .unwrap_or_default();
        let context = obj
            .get("context_id")
            .and_then(Value::as_str)
            .unwrap_or_default();
        let stamp_revision = obj.get("context_revision").and_then(Value::as_i64);
        let stamp_digest = obj.get("context_digest").and_then(Value::as_str);
        if install.is_empty()
            || context.is_empty()
            || stamp_revision.is_none()
            || stamp_digest.is_none()
        {
            return Ok(None);
        }
        let (config, proof) = match self.app_context_proof(install, context) {
            Ok(proven) => proven,
            Err(_) => return Ok(None),
        };
        if proof.revision != stamp_revision.unwrap() || proof.digest != stamp_digest.unwrap() {
            return Ok(None);
        }
        Ok(Some(json!({
            "install_id": proof.install_id,
            "context_id": proof.id,
            "label": config.label,
            "revision": proof.revision,
        })))
    }

    /// The refs the enqueue note for `id` recorded (CAD-574), `None`
    /// when its payload carries none — the stored side of the retry's
    /// content comparison.
    pub(in crate::store) fn entry_refs_in(tx: &impl StoreConn, id: &str) -> Result<Option<Value>> {
        Self::entry_payload_field_in(tx, id, "refs")
    }

    /// The stored `payload.attachments` of `message_id`'s enqueue
    /// entry — metadata rows only ({id,name,size,mime,sha256}), what
    /// `delivery_body` renders into the attachment envelope. `None`
    /// when the entry carries none.
    pub fn message_attachments(&self, message_id: &str) -> Result<Option<Value>> {
        let conn = self.conn();
        Self::entry_attachments_in(&conn, message_id)
    }

    /// The attachments the enqueue note for `id` recorded (CAD-1168),
    /// `None` when its payload carries none — the stored side of the
    /// retry's content comparison.
    pub(in crate::store) fn entry_attachments_in(
        tx: &impl StoreConn,
        id: &str,
    ) -> Result<Option<Value>> {
        Self::entry_payload_field_in(tx, id, "attachments")
    }

    /// CAD-1481: the library-image selectors pinned on the enqueue note.
    pub fn message_media_refs(&self, message_id: &str) -> Result<Option<Value>> {
        let conn = self.conn();
        Self::entry_payload_field_in(&conn, message_id, "media_refs")
    }

    pub(in crate::store) fn entry_media_refs_in(
        tx: &impl StoreConn,
        id: &str,
    ) -> Result<Option<Value>> {
        Self::entry_payload_field_in(tx, id, "media_refs")
    }

    pub(in crate::store) fn entry_conversation_in(
        tx: &impl StoreConn,
        id: &str,
    ) -> Result<Option<String>> {
        Ok(Self::entry_payload_field_in(tx, id, "conversation")?
            .and_then(|value| value.as_str().map(str::to_string)))
    }

    /// One named field of the enqueue note's payload for `id`, `None`
    /// when the payload carries none — the stored side of the retry's
    /// content comparison.
    fn entry_payload_field_in(tx: &impl StoreConn, id: &str, field: &str) -> Result<Option<Value>> {
        let first: Option<Option<String>> = tx
            .query_row(
                "SELECT payload FROM thread_entries WHERE message_id=? \
                 ORDER BY seq LIMIT 1",
                [id],
                |r| r.get(0),
            )
            .optional()?;
        Ok(first
            .flatten()
            .and_then(|p| serde_json::from_str::<Value>(&p).ok())
            .and_then(|v| v.get(field).filter(|r| !r.is_null()).cloned()))
    }

    /// The `turn_result` entry for a finished message. The payload is
    /// built from named fields only — the stored result carries the
    /// turn token, which must never be copied here. Text held for the
    /// message ([`Self::thread_hold_running`]) that the result does not
    /// carry lands first, as `assistant_text`.
    pub(in crate::store) fn thread_note_finished(
        &self,
        tx: &impl StoreConn,
        message: &super::super::Message,
        status: &str,
        result: &Value,
        error: Option<&str>,
    ) -> Result<()> {
        let text = result.get("text").and_then(Value::as_str).unwrap_or("");
        let held = self
            .thread_held
            .lock()
            .unwrap()
            .remove(&message.id)
            .unwrap_or_default();
        for item in held {
            let body = item.text.trim();
            if body.is_empty() || text.contains(body) {
                continue;
            }
            Self::thread_append_in(
                tx,
                &message.alias,
                NewEntry {
                    role: ROLE_AGENT,
                    kind: KIND_ASSISTANT_TEXT,
                    text: &item.text,
                    payload: Some(item.payload),
                    message_id: Some(&message.id),
                },
            )?;
        }
        let mut payload = json!({"status": status});
        if let Some(error) = error.filter(|e| !e.is_empty()) {
            payload["error"] = json!(error);
        }
        if let Some(stop) = result.get("stop_reason").and_then(Value::as_str) {
            payload["stop_reason"] = json!(stop);
        }
        Self::thread_append_in(
            tx,
            &message.alias,
            NewEntry {
                role: ROLE_AGENT,
                kind: KIND_TURN_RESULT,
                text,
                payload: Some(payload),
                message_id: Some(&message.id),
            },
        )?;
        Ok(())
    }

    /// The sender the daemon attributed when `message_id` was queued,
    /// recovered from the recipient's thread entry: `(role, from)` —
    /// `from` is the agent alias an agent caller was proven to be
    /// (`role` is `system`), `None` for operator and unattributed
    /// sends. `None` overall when the message produced no thread entry
    /// (an unthreaded recipient keeps none). This is the
    /// connection-derived record, not a request field: `dispatch_record`
    /// binds a lane's PM from it (CAD-378).
    pub fn message_sender(&self, message_id: &str) -> Result<Option<(String, Option<String>)>> {
        let conn = self.conn();
        match conn.query_row(
            "SELECT role,payload FROM thread_entries WHERE message_id=? \
             ORDER BY seq LIMIT 1",
            [message_id],
            |row| Ok((row.get::<_, String>(0)?, row.get::<_, Option<String>>(1)?)),
        ) {
            Ok((role, payload)) => {
                let from = payload
                    .and_then(|p| serde_json::from_str::<Value>(&p).ok())
                    .and_then(|v| v.get("from").and_then(Value::as_str).map(str::to_string));
                Ok(Some((role, from)))
            }
            Err(rusqlite::Error::QueryReturnedNoRows) => Ok(None),
            Err(e) => Err(e.into()),
        }
    }

    /// CAD-1380 R1: the member authority the ORIGINAL enqueue of `message_id`
    /// recorded. Only a member-role message entry in the message's own alias
    /// thread counts; a malformed stamp is an error, never a guess.
    /// CAD-1568: a `cli_authority`-stamped member entry is a remote CLI
    /// principal's message, not a bound assistant's — it answers `None`,
    /// not a malformed member stamp.
    pub fn message_member_authority(&self, message_id: &str) -> Result<Option<MemberAuthority>> {
        let conn = self.conn();
        let row = conn.query_row(
            "SELECT e.role,e.kind,e.payload FROM thread_entries e \
             JOIN threads t ON t.id=e.thread_id \
             JOIN messages m ON m.id=e.message_id AND m.alias=t.alias \
             WHERE e.message_id=? ORDER BY e.seq LIMIT 1",
            [message_id],
            |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, Option<String>>(2)?,
                ))
            },
        );
        let (role, kind, payload) = match row {
            Ok(v) => v,
            Err(rusqlite::Error::QueryReturnedNoRows) => return Ok(None),
            Err(e) => return Err(e.into()),
        };
        if role != ROLE_MEMBER || kind != KIND_MESSAGE {
            return Ok(None);
        }
        let payload = payload.and_then(|p| serde_json::from_str::<Value>(&p).ok());
        // A `cli_authority` stamp is a remote CLI principal's message
        // (CAD-1568) — member-role for display, but not a bound
        // assistant's authority, so it is `None` here, never an error.
        if payload
            .as_ref()
            .and_then(|v| v.get("cli_authority"))
            .is_some()
        {
            return Ok(None);
        }
        let stamp = payload.and_then(|v| v.get("member_authority").cloned());
        let field = |k: &str| {
            stamp
                .as_ref()
                .and_then(|s| s.get(k))
                .and_then(Value::as_str)
                .filter(|s| !s.is_empty())
                .map(str::to_string)
        };
        match (
            field("org"),
            field("sub"),
            field("assistant_id"),
            field("credential_id"),
        ) {
            (Some(org), Some(sub), Some(assistant_id), Some(credential_id)) => {
                Ok(Some(MemberAuthority {
                    org,
                    sub,
                    assistant_id,
                    credential_id,
                }))
            }
            _ => Err(Error::rejected(format!(
                "member message '{message_id}' carries no verified member authority"
            ))),
        }
    }

    /// Entries after `after`, oldest first, at most `limit` (bounded by
    /// [`PAGE_MAX`]). An alias with no thread reads empty.
    pub fn thread_entries(&self, alias: &str, after: i64, limit: i64) -> Result<Vec<ThreadEntry>> {
        let conn = self.conn();
        let Some(thread) = Self::thread_in(&conn, alias)? else {
            return Ok(Vec::new());
        };
        Self::entries_after_in(&conn, &thread.id, after, limit)
    }

    /// [`Self::thread_entries`] for one thread by id (home or an app
    /// conversation).
    pub fn thread_entries_of(
        &self,
        thread_id: &str,
        after: i64,
        limit: i64,
    ) -> Result<Vec<ThreadEntry>> {
        let conn = self.conn();
        Self::entries_after_in(&conn, thread_id, after, limit)
    }

    fn entries_after_in(
        conn: &impl StoreConn,
        thread_id: &str,
        after: i64,
        limit: i64,
    ) -> Result<Vec<ThreadEntry>> {
        let limit = limit.clamp(1, PAGE_MAX);
        let rows = conn.query_vec(
            "SELECT * FROM thread_entries WHERE thread_id=? AND seq>?
             ORDER BY seq LIMIT ?",
            params![thread_id, after, limit],
            row_entry,
        )?;
        Ok(rows)
    }

    /// The newest `limit` entries with `seq < before` (`None`: the
    /// newest of all), oldest first, and whether older entries remain —
    /// a chat view opens on its latest page and pages backwards
    /// (CAD-328) instead of replaying the whole thread from the start.
    pub fn thread_entries_before(
        &self,
        alias: &str,
        before: Option<i64>,
        limit: i64,
    ) -> Result<(Vec<ThreadEntry>, bool)> {
        let conn = self.conn();
        let Some(thread) = Self::thread_in(&conn, alias)? else {
            return Ok((Vec::new(), false));
        };
        Self::entries_before_in(&conn, &thread.id, before, limit)
    }

    /// [`Self::thread_entries_before`] for one thread by id.
    pub fn thread_entries_before_of(
        &self,
        thread_id: &str,
        before: Option<i64>,
        limit: i64,
    ) -> Result<(Vec<ThreadEntry>, bool)> {
        let conn = self.conn();
        Self::entries_before_in(&conn, thread_id, before, limit)
    }

    fn entries_before_in(
        conn: &impl StoreConn,
        thread_id: &str,
        before: Option<i64>,
        limit: i64,
    ) -> Result<(Vec<ThreadEntry>, bool)> {
        let limit = limit.clamp(1, PAGE_MAX);
        let mut rows = conn.query_vec(
            "SELECT * FROM thread_entries WHERE thread_id=? AND seq<?
             ORDER BY seq DESC LIMIT ?",
            params![thread_id, before.unwrap_or(i64::MAX), limit + 1],
            row_entry,
        )?;
        let more = rows.len() as i64 > limit;
        rows.truncate(limit as usize);
        rows.reverse();
        Ok((rows, more))
    }

    /// Page a member's own assistant history after excluding operator-only
    /// entries, so hidden rows neither consume the limit nor affect `more`.
    #[doc(hidden)]
    pub fn member_thread_entries_after(
        &self,
        thread_id: &str,
        after: i64,
        limit: i64,
    ) -> Result<(Vec<ThreadEntry>, bool)> {
        let conn = self.conn();
        let limit = limit.clamp(1, PAGE_MAX);
        let mut rows = conn.query_vec(
            "SELECT * FROM thread_entries
             WHERE thread_id=? AND seq>? AND kind NOT IN (?,?,?)
             ORDER BY seq LIMIT ?",
            params![
                thread_id,
                after,
                KIND_ARTIFACT,
                KIND_HIRE_PROPOSAL,
                KIND_SURFACE,
                limit + 1
            ],
            row_entry,
        )?;
        let more = rows.len() as i64 > limit;
        rows.truncate(limit as usize);
        Ok((rows, more))
    }

    /// The same visible history, newest first for selection and oldest first
    /// in the returned page.
    #[doc(hidden)]
    pub fn member_thread_entries_before(
        &self,
        thread_id: &str,
        before: Option<i64>,
        limit: i64,
    ) -> Result<(Vec<ThreadEntry>, bool)> {
        let conn = self.conn();
        let limit = limit.clamp(1, PAGE_MAX);
        let mut rows = conn.query_vec(
            "SELECT * FROM thread_entries
             WHERE thread_id=? AND seq<? AND kind NOT IN (?,?,?)
             ORDER BY seq DESC LIMIT ?",
            params![
                thread_id,
                before.unwrap_or(i64::MAX),
                KIND_ARTIFACT,
                KIND_HIRE_PROPOSAL,
                KIND_SURFACE,
                limit + 1
            ],
            row_entry,
        )?;
        let more = rows.len() as i64 > limit;
        rows.truncate(limit as usize);
        rows.reverse();
        Ok((rows, more))
    }

    /// Project-filtered pages are selected before their cursor and limit, so
    /// inaccessible entries neither consume a page nor advance its cursor.
    #[doc(hidden)]
    pub fn thread_entries_after_scoped(
        &self,
        thread_id: &str,
        after: i64,
        limit: i64,
        issues: &[&str],
        denied: &super::super::PrivateJobDenials,
        member: bool,
    ) -> Result<Vec<ThreadEntry>> {
        let conn = self.conn();
        let issues = super::super::messages::project_filter_json(
            issues,
            Some(&denied.tasks),
            Some(&denied.issues),
            denied.exclude_cloud,
        )?;
        let sql = format!(
            "SELECT thread_entries.* FROM thread_entries
             WHERE thread_id=? AND seq>? AND {}
               AND (?=0 OR thread_entries.kind NOT IN (?,?,?))
             ORDER BY seq LIMIT ?",
            scoped_thread_message()
        );
        Ok(conn.query_vec(
            &sql,
            params![
                thread_id,
                after,
                issues,
                member,
                KIND_ARTIFACT,
                KIND_HIRE_PROPOSAL,
                KIND_SURFACE,
                limit.clamp(1, PAGE_MAX)
            ],
            row_entry,
        )?)
    }

    #[doc(hidden)]
    pub fn thread_entries_before_scoped(
        &self,
        thread_id: &str,
        before: Option<i64>,
        limit: i64,
        issues: &[&str],
        denied: &super::super::PrivateJobDenials,
        member: bool,
    ) -> Result<(Vec<ThreadEntry>, bool)> {
        let conn = self.conn();
        let issues = super::super::messages::project_filter_json(
            issues,
            Some(&denied.tasks),
            Some(&denied.issues),
            denied.exclude_cloud,
        )?;
        let limit = limit.clamp(1, PAGE_MAX);
        let sql = format!(
            "SELECT thread_entries.* FROM thread_entries
             WHERE thread_id=? AND seq<? AND {}
               AND (?=0 OR thread_entries.kind NOT IN (?,?,?))
             ORDER BY seq DESC LIMIT ?",
            scoped_thread_message()
        );
        let mut rows = conn.query_vec(
            &sql,
            params![
                thread_id,
                before.unwrap_or(i64::MAX),
                issues,
                member,
                KIND_ARTIFACT,
                KIND_HIRE_PROPOSAL,
                KIND_SURFACE,
                limit + 1
            ],
            row_entry,
        )?;
        let more = rows.len() as i64 > limit;
        rows.truncate(limit as usize);
        rows.reverse();
        Ok((rows, more))
    }

    /// CAD-2663: one batch of a thread as its own agent may search it. A row
    /// qualifies when its message:
    /// - belongs to the thread's own agent;
    /// - reached the agent, the [`Self::continuity_entries`] rule:
    ///   delivered ([`DELIVERED_STATES`]) and not `current`;
    /// - is either bound to an issue the agent's read scope admits (the
    ///   scoped-agent filter `thread_read` applies), or bound to no issue
    ///   and no task at all — a conversation turn the continuity pack
    ///   already carries back to this agent.
    ///
    /// Rows tied to no message (system notes) never qualify. Backward reads
    /// the rows below `anchor`, newest first; forward the rows above it,
    /// oldest first. The flag says more rows lie beyond the batch.
    #[allow(clippy::too_many_arguments)]
    #[doc(hidden)]
    pub fn thread_entries_reached_scoped(
        &self,
        thread_id: &str,
        current: &str,
        anchor: i64,
        backward: bool,
        limit: i64,
        issues: &[&str],
        denied: &super::super::PrivateJobDenials,
    ) -> Result<(Vec<ThreadEntry>, bool)> {
        let conn = self.conn();
        let issues = super::super::messages::project_filter_json(
            issues,
            Some(&denied.tasks),
            Some(&denied.issues),
            denied.exclude_cloud,
        )?;
        let limit = limit.clamp(1, PAGE_MAX);
        let (bound, order) = if backward {
            ("seq<?", "DESC")
        } else {
            ("seq>?", "ASC")
        };
        let sql = format!(
            "SELECT thread_entries.* FROM thread_entries
             WHERE thread_id=? AND {bound} AND EXISTS (SELECT 1 FROM messages
               WHERE messages.id=thread_entries.message_id
                 AND messages.alias=(SELECT alias FROM threads WHERE id=thread_entries.thread_id)
                 AND messages.id != ? AND messages.state IN {DELIVERED_STATES}
                 AND ((messages.issue IS NULL AND messages.task_id IS NULL)
                      OR (1 {})))
             ORDER BY seq {order} LIMIT ?",
            super::super::messages::INDEX_PROJECT_FILTER
        );
        let mut rows = conn.query_vec(
            &sql,
            params![thread_id, anchor, current, issues, limit + 1],
            row_entry,
        )?;
        let more = rows.len() as i64 > limit;
        rows.truncate(limit as usize);
        Ok((rows, more))
    }

    #[doc(hidden)]
    pub fn thread_reply_seq_scoped(
        &self,
        thread_id: &str,
        issues: &[&str],
        denied: &super::super::PrivateJobDenials,
    ) -> Result<i64> {
        let conn = self.conn();
        let issues = super::super::messages::project_filter_json(
            issues,
            Some(&denied.tasks),
            Some(&denied.issues),
            denied.exclude_cloud,
        )?;
        let sql = format!(
            "SELECT COALESCE((SELECT seq FROM thread_entries
             WHERE thread_id=? AND role=? AND kind IN (?,?)
               AND length(trim(text, ?)) > 0 AND {}
             ORDER BY seq DESC LIMIT 1), 0)",
            scoped_thread_message()
        );
        Ok(conn.query_row(
            &sql,
            params![
                thread_id,
                ROLE_AGENT,
                KIND_ASSISTANT_TEXT,
                KIND_TURN_RESULT,
                REPLY_WHITESPACE,
                issues
            ],
            |row| row.get(0),
        )?)
    }

    /// The thread as a continuity pack may carry it (CAD-324): the
    /// newest `limit` entries, oldest first, plus how many older ones
    /// qualify beyond them. Only what reached the agent qualifies — an
    /// entry tied to a message counts only once that message was
    /// delivered ([`DELIVERED_STATES`], an allowlist): a message still
    /// queued, or one the operator cancelled, never reaches a pack, and
    /// neither does `current`, the message the pack travels with.
    /// Entries tied to no message (system notes) qualify. An alias with
    /// no thread reads empty.
    pub fn continuity_entries(
        &self,
        alias: &str,
        current: &str,
        limit: i64,
    ) -> Result<(Vec<ThreadEntry>, i64)> {
        let conn = self.conn();
        let Some(thread) = Self::thread_in(&conn, alias)? else {
            return Ok((Vec::new(), 0));
        };
        Self::continuity_in(&conn, &thread.id, current, limit)
    }

    /// [`Self::continuity_entries`] for one conversation's thread: the
    /// pack of a session that serves it carries only these entries
    /// (CAD-1098 I7).
    pub fn continuity_entries_of(
        &self,
        thread_id: &str,
        current: &str,
        limit: i64,
    ) -> Result<(Vec<ThreadEntry>, i64)> {
        let conn = self.conn();
        Self::continuity_in(&conn, thread_id, current, limit)
    }

    fn continuity_in(
        conn: &impl StoreConn,
        thread_id: &str,
        current: &str,
        limit: i64,
    ) -> Result<(Vec<ThreadEntry>, i64)> {
        let filter = format!(
            "e.thread_id=?1 AND (e.message_id IS NULL OR (e.message_id != ?2 AND
             EXISTS(SELECT 1 FROM messages m WHERE m.id=e.message_id
                    AND m.state IN {DELIVERED_STATES})))"
        );
        let total: i64 = conn.query_row(
            &format!("SELECT COUNT(*) FROM thread_entries e WHERE {filter}"),
            params![thread_id, current],
            |r| r.get(0),
        )?;
        let limit = limit.clamp(1, PAGE_MAX);
        let mut rows = conn.query_vec(
            &format!(
                "SELECT e.* FROM thread_entries e WHERE {filter} ORDER BY e.seq DESC LIMIT ?3"
            ),
            params![thread_id, current, limit],
            row_entry,
        )?;
        rows.reverse();
        let older = total - rows.len() as i64;
        Ok((rows, older.max(0)))
    }

    /// Is a compaction still waiting for its continuity pack (CAD-324)?
    /// True when the alias's thread records a `session_compacted` note
    /// newer than its last `continuity_pack` note. Both are thread rows,
    /// so the answer survives a daemon restart.
    pub fn compaction_pending(&self, alias: &str) -> Result<bool> {
        let conn = self.conn();
        let Some(thread) = Self::thread_in(&conn, alias)? else {
            return Ok(false);
        };
        Self::compaction_pending_in(&conn, &thread.id)
    }

    /// [`Self::compaction_pending`] for one thread by id.
    pub fn compaction_pending_of(&self, thread_id: &str) -> Result<bool> {
        let conn = self.conn();
        Self::compaction_pending_in(&conn, thread_id)
    }

    fn compaction_pending_in(conn: &impl StoreConn, thread_id: &str) -> Result<bool> {
        let last = |event: &str| -> Result<i64> {
            Ok(conn.query_row(
                "SELECT COALESCE(MAX(seq), 0) FROM thread_entries
                 WHERE thread_id=? AND role='system' AND message_id IS NULL
                 AND json_extract(payload,'$.event')=?",
                params![thread_id, event],
                |r| r.get(0),
            )?)
        };
        Ok(last(COMPACTED_EVENT)? > last(PACK_EVENT)?)
    }

    /// Did the alias's last finished turn lose its outcome (CAD-324)?
    /// True when its most recently finished message — nudges and
    /// cancellations aside — is `unknown`, or was reconciled from
    /// `unknown` by the operator: the provider session that ran it was
    /// lost mid-turn, so the next session starts with a continuity pack.
    pub fn last_turn_lost(&self, alias: &str) -> Result<bool> {
        let conn = self.conn();
        let row: Option<(String, Option<String>)> = conn
            .query_row(
                "SELECT state, json_extract(result,'$.via') FROM messages
                 WHERE alias=? AND source != 'nudge' AND completed IS NOT NULL
                 AND state NOT IN ('queued','cancelled')
                 ORDER BY completed DESC, seq DESC LIMIT 1",
                [alias],
                |r| Ok((r.get(0)?, r.get(1).ok().flatten())),
            )
            .optional()?;
        Ok(row.is_some_and(|(state, via)| {
            state == "unknown" || via.as_deref() == Some("operator_reconcile")
        }))
    }
}
