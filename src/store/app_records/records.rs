use super::super::StoreConn;
use super::super::*;
use super::profile::{
    consent_transition, record_actor_valid, ConsentMethod, ConsentProvenance, ConsentState,
    ConsentTransition, CustomerConsent, CustomerProfile,
};
use super::{
    RecordStore, NOTE_BODY_BYTES, NOTE_PAGE_MAX, RECORD_BODY_BYTES, RECORD_LIMIT, RECORD_PAGE_MAX,
};
use rusqlite::{params, OptionalExtension};
use serde_json::Value;

/// One stored note row: body, author, created, deleted_at, deleted_by.
type NoteRow = (String, String, f64, Option<f64>, Option<String>);

impl RecordStore {
    fn notes_in(conn: &impl StoreConn, context: &str, record_id: &str) -> Result<Vec<Value>> {
        conn.query_vec(
            "SELECT note_id,body,actor,created FROM app_record_notes
             WHERE context_id=? AND record_id=? AND deleted_at IS NULL
             ORDER BY created DESC, note_id DESC LIMIT ?",
            params![context, record_id, NOTE_PAGE_MAX],
            |r| {
                Ok(json!({
                    "id": r.get::<_, String>(0)?,
                    "record_id": record_id,
                    "body": r.get::<_, String>(1)?,
                    "actor": r.get::<_, String>(2)?,
                    "created": r.get::<_, f64>(3)?,
                }))
            },
        )
        .map_err(|e| Error::internal(e.to_string()))
    }

    fn history_in(conn: &impl StoreConn, context: &str, id: &str) -> rusqlite::Result<Vec<Value>> {
        conn.query_vec(
            "SELECT revision,body_digest,actor,at FROM app_record_revisions WHERE context_id=? AND record_id=? ORDER BY revision",
            params![context, id],
            |r| {
                Ok(json!({"revision": r.get::<_, i64>(0)?, "digest": r.get::<_, String>(1)?, "actor": r.get::<_, String>(2)?, "at": r.get::<_, f64>(3)?}))
            },
        )
    }

    fn ids_in(
        conn: &impl StoreConn,
        sql: &str,
        params: impl rusqlite::Params,
    ) -> Result<Vec<String>> {
        conn.query_vec(sql, params, |r| r.get::<_, String>(0))
            .map_err(|e| Error::internal(e.to_string()))
    }

    fn consent_history_in(
        conn: &impl StoreConn,
        context: &str,
        id: &str,
    ) -> rusqlite::Result<Value> {
        // Per-channel consent transitions derived from the attributed
        // revision bodies: each entry names the revision, channel,
        // resulting state, actor and time. Unparseable bodies are
        // skipped — integrity of the live row is proven separately.
        let rows = conn.query_vec(
            "SELECT revision,body,actor,at FROM app_record_revisions WHERE context_id=? AND record_id=? ORDER BY revision",
            params![context, id],
            |r| {
                Ok((
                    r.get::<_, i64>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, String>(2)?,
                    r.get::<_, f64>(3)?,
                ))
            },
        )?;
        let mut provenance: std::collections::HashMap<i64, (String, Option<String>)> =
            std::collections::HashMap::new();
        for row in conn.query_vec(
            "SELECT revision,method,note FROM app_record_consent_provenance WHERE context_id=? AND record_id=?",
            params![context, id], |r| {
            Ok((
                r.get::<_, i64>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, Option<String>>(2)?,
            ))
        })? {
            let (revision, method, note) = row;
            provenance.insert(revision, (method, note));
        }
        let with_provenance = |mut entry: Value, revision: i64| {
            if let Some((method, note)) = provenance.get(&revision) {
                entry["method"] = json!(method);
                if let Some(note) = note {
                    entry["note"] = json!(note);
                }
            }
            entry
        };
        let mut history = Vec::new();
        let mut email: Option<&str> = None;
        let mut sms: Option<&str> = None;
        for (revision, body, actor, at) in rows {
            let Ok(profile) = serde_json::from_str::<CustomerProfile>(&body) else {
                continue;
            };
            let current_email = profile.consent.email.as_str();
            if email != Some(current_email) {
                email = Some(current_email);
                history.push(with_provenance(json!({"revision": revision, "channel": "email", "state": current_email, "actor": actor, "at": at}), revision));
            }
            let current_sms = profile.consent.sms.as_ref().map(ConsentState::as_str);
            if sms != current_sms {
                sms = current_sms;
                if let Some(state) = current_sms {
                    history.push(with_provenance(json!({"revision": revision, "channel": "sms", "state": state, "actor": actor, "at": at}), revision));
                }
            }
        }
        Ok(Value::Array(history))
    }

    fn show_in(&self, conn: &impl StoreConn, context: &str, id: &str) -> Result<Value> {
        let (revision, kind, body, digest): (i64, String, String, String) = conn
            .query_row(
                "SELECT revision,kind,body,body_digest FROM app_records WHERE context_id=? AND id=?",
                params![context, id],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
            )
            .optional()
            .map_err(|e| Error::internal(e.to_string()))?
            .ok_or_else(|| {
                Error::rejected("record is unavailable for this installation and context")
            })?;
        if kind != "customer" || revision < 1 || body.len() > RECORD_BODY_BYTES {
            return Err(Error::rejected("record integrity refused"));
        }
        let profile: CustomerProfile =
            serde_json::from_str(&body).map_err(|_| Error::rejected("record integrity refused"))?;
        if profile.digest(&self.install_id, context)? != digest {
            return Err(Error::rejected("record integrity refused"));
        }
        let history =
            Self::history_in(conn, context, id).map_err(|e| Error::internal(e.to_string()))?;
        let consent_history = Self::consent_history_in(conn, context, id)
            .map_err(|e| Error::internal(e.to_string()))?;
        let notes = Self::notes_in(conn, context, id)?;
        Ok(
            json!({"id": id, "install_id": self.install_id, "context_id": context, "kind": kind, "revision": revision, "digest": digest, "profile": profile, "history": history, "consent_history": consent_history, "notes": notes}),
        )
    }

    pub fn app_record_create(
        &self,
        context: &str,
        record_id: &str,
        profile: &CustomerProfile,
    ) -> Result<Value> {
        self.app_record_create_with(context, record_id, profile, None)
    }

    /// Create with optional consent provenance (CAD-1072). Provenance is
    /// optional here, unlike an update's grant, and is refused when the
    /// new profile grants nothing: it describes a consent change from
    /// the unknown default, never an orphan note.
    pub fn app_record_create_with(
        &self,
        context: &str,
        record_id: &str,
        profile: &CustomerProfile,
        provenance: Option<&ConsentProvenance>,
    ) -> Result<Value> {
        self.app_record_create_as(context, record_id, profile, provenance, None)
    }

    /// [`Self::app_record_create_with`] carrying the verified human behind
    /// an owner write (CAD-1374). `human` is daemon-derived, never request
    /// text; it is stored on the revision row in this same transaction.
    pub fn app_record_create_as(
        &self,
        context: &str,
        record_id: &str,
        profile: &CustomerProfile,
        provenance: Option<&ConsentProvenance>,
        human: Option<&Value>,
    ) -> Result<Value> {
        self.app_record_create_as_actor(context, record_id, profile, provenance, "operator", human)
    }

    /// Actor-aware create. The daemon derives `actor` from the caller
    /// (`agent:<alias>` for an autonomous turn, `operator` for a native
    /// owner write); it is never request text.
    pub fn app_record_create_as_actor(
        &self,
        context: &str,
        record_id: &str,
        profile: &CustomerProfile,
        provenance: Option<&ConsentProvenance>,
        actor: &str,
        human: Option<&Value>,
    ) -> Result<Value> {
        crate::proto::identifier(context, "context ID")?;
        if !record_actor_valid(actor) {
            return Err(Error::rejected("record actor is invalid"));
        }
        let unset = CustomerConsent {
            email: ConsentState::Unknown,
            sms: None,
        };
        if provenance.is_some()
            && consent_transition(&unset, &profile.consent) != ConsentTransition::Grant
        {
            return Err(Error::rejected("consent provenance needs a consent change"));
        }
        crate::proto::identifier(record_id, "record ID")?;
        let digest = profile.digest(&self.install_id, context)?;
        let body = serde_json::to_string(profile).map_err(|e| Error::internal(e.to_string()))?;
        // `write_tx` holds `BEGIN IMMEDIATE` across the
        // normalized-email check + writes: a sibling create blocks on
        // the write lock first, so exactly one ID wins an address and
        // the loser is refused with no second live row.
        let result = self.write_tx(|tx| {
            if let Some(existing) = tx
                .query_opt(
                    "SELECT body_digest FROM app_records WHERE context_id=? AND id=?",
                    params![context, record_id],
                    |r| r.get::<_, String>(0),
                )
                .map_err(|e| Error::internal(e.to_string()))?
            {
                if existing != digest {
                    return Err(Error::rejected("record ID already holds different content"));
                }
                return Ok(json!({"record": self.show_in(tx, context, record_id)?}));
            }
            // One address, one live row per context: a new ID behind a
            // held normalized email is refused, never merged. Profiles
            // without an address skip the check.
            Self::email_conflict_in(tx, context, record_id, profile)?;
            let count: i64 = tx
                .query_row(
                    "SELECT count(*) FROM app_records WHERE context_id=?",
                    [context],
                    |r| r.get(0),
                )
                .map_err(|e| Error::internal(e.to_string()))?;
            if count >= RECORD_LIMIT {
                return Err(Error::rejected("context has reached its record limit"));
            }
            tx.execute(
                "INSERT INTO app_records(context_id,id,kind,revision,body,body_digest,created,updated) VALUES(?, ?, 'customer', 1, ?, ?, ?, ?)",
                params![context, record_id, body, digest, now(), now()],
            )
            .map_err(|e| Error::internal(e.to_string()))?;
            tx.execute(
                "INSERT INTO app_record_revisions(context_id,record_id,revision,body,body_digest,actor,at,human) VALUES(?, ?, 1, ?, ?, ?, ?, ?)",
                params![context, record_id, body, digest, actor, now(), human.map(Value::to_string)],
            )
            .map_err(|e| Error::internal(e.to_string()))?;
            if let Some(provenance) = provenance {
                tx.execute(
                    "INSERT INTO app_record_consent_provenance(context_id,record_id,revision,method,note) VALUES(?, ?, 1, ?, ?)",
                    params![context, record_id, provenance.method.as_str(), provenance.note],
                )
                .map_err(|e| Error::internal(e.to_string()))?;
            }
            Ok(json!({"record": self.show_in(tx, context, record_id)?}))
        })?;
        Ok(result)
    }

    pub fn app_record_show(&self, context: &str, record_id: &str) -> Result<Value> {
        crate::proto::identifier(context, "context ID")?;
        crate::proto::identifier(record_id, "record ID")?;
        let conn = self.conn();
        Ok(json!({"record": self.show_in(&conn, context, record_id)?}))
    }

    pub fn app_record_list(&self, context: &str) -> Result<Value> {
        self.app_record_list_paged(context, None, RECORD_PAGE_MAX, None)
    }

    /// Bounded search and pagination over one context's customers.
    /// `query` is a bounded substring matched against the record ID
    /// and body; `limit` is 1..=RECORD_PAGE_MAX; `cursor` pages after
    /// a record ID. The response carries `records`, `total` (the full
    /// filtered count, independent of the page), `truncated` and
    /// `next_cursor` (null when complete) alongside each record's show
    /// receipt.
    pub fn app_record_list_paged(
        &self,
        context: &str,
        query: Option<&str>,
        limit: i64,
        cursor: Option<&str>,
    ) -> Result<Value> {
        crate::proto::identifier(context, "context ID")?;
        if !(1..=RECORD_PAGE_MAX).contains(&limit) {
            return Err(Error::rejected("record page limit is out of bounds"));
        }
        let like = match query {
            None => None,
            Some(text) => {
                if text.is_empty() || text.len() > 120 || text.chars().any(char::is_control) {
                    return Err(Error::rejected("record search query is out of bounds"));
                }
                let mut escaped = String::with_capacity(text.len() + 2);
                escaped.push('%');
                for ch in text.chars() {
                    if matches!(ch, '\\' | '%' | '_') {
                        escaped.push('\\');
                    }
                    escaped.push(ch);
                }
                escaped.push('%');
                Some(escaped)
            }
        };
        if let Some(after) = cursor {
            crate::proto::identifier(after, "record cursor")?;
        }
        let conn = self.conn();
        // The assistant asks "how many customers" with `customers.search`;
        // answering from the page alone forced one call per twenty rows
        // until the provider rejected the accumulated turn. Report the
        // full filtered count with every page so the count is one call,
        // while `records` stays bounded.
        let total: i64 = match like.as_deref() {
            None => conn
                .query_row(
                    "SELECT COUNT(*) FROM app_records WHERE context_id=?",
                    params![context],
                    |r| r.get(0),
                )
                .map_err(|e| Error::internal(e.to_string()))?,
            Some(pattern) => conn
                .query_row(
                    "SELECT COUNT(*) FROM app_records WHERE context_id=? AND (id LIKE ? ESCAPE '\\' OR body LIKE ? ESCAPE '\\')",
                    params![context, pattern, pattern],
                    |r| r.get(0),
                )
                .map_err(|e| Error::internal(e.to_string()))?,
        };
        let mut sql = String::from("SELECT id FROM app_records WHERE context_id=?");
        if cursor.is_some() {
            sql.push_str(" AND id > ?");
        }
        if like.is_some() {
            sql.push_str(" AND (id LIKE ? ESCAPE '\\' OR body LIKE ? ESCAPE '\\')");
        }
        sql.push_str(" ORDER BY id LIMIT ?");
        let take = limit
            .checked_add(1)
            .ok_or_else(|| Error::rejected("record page limit is out of bounds"))?;
        // Placeholder order follows the SQL above: context, cursor,
        // search patterns, page bound.
        let ids = match (cursor, like.as_deref()) {
            (None, None) => Self::ids_in(&conn, &sql, params![context, take])?,
            (Some(after), None) => Self::ids_in(&conn, &sql, params![context, after, take])?,
            (None, Some(pattern)) => {
                Self::ids_in(&conn, &sql, params![context, pattern, pattern, take])?
            }
            (Some(after), Some(pattern)) => {
                Self::ids_in(&conn, &sql, params![context, after, pattern, pattern, take])?
            }
        };
        let truncated = ids.len() as i64 > limit;
        let page: Vec<String> = ids.into_iter().take(limit as usize).collect();
        let next_cursor = if truncated {
            page.last()
                .cloned()
                .map(Value::String)
                .unwrap_or(Value::Null)
        } else {
            Value::Null
        };
        let records = page
            .iter()
            .map(|id| self.show_in(&conn, context, id))
            .collect::<Result<Vec<_>>>()?;
        Ok(
            json!({"records": records, "total": total, "truncated": truncated, "next_cursor": next_cursor}),
        )
    }

    pub fn app_record_update(
        &self,
        context: &str,
        record_id: &str,
        expected: i64,
        profile: &CustomerProfile,
        provenance: Option<&ConsentProvenance>,
    ) -> Result<Value> {
        self.app_record_update_as(context, record_id, expected, profile, provenance, None)
    }

    /// [`Self::app_record_update`] carrying the verified human (CAD-1374).
    pub fn app_record_update_as(
        &self,
        context: &str,
        record_id: &str,
        expected: i64,
        profile: &CustomerProfile,
        provenance: Option<&ConsentProvenance>,
        human: Option<&Value>,
    ) -> Result<Value> {
        self.update_record(
            context, record_id, expected, profile, provenance, false, "operator", human,
        )
    }

    /// Actor-aware update. `actor` is daemon-derived, never request text.
    #[allow(clippy::too_many_arguments)]
    pub fn app_record_update_as_actor(
        &self,
        context: &str,
        record_id: &str,
        expected: i64,
        profile: &CustomerProfile,
        provenance: Option<&ConsentProvenance>,
        actor: &str,
        human: Option<&Value>,
    ) -> Result<Value> {
        self.update_record(
            context, record_id, expected, profile, provenance, false, actor, human,
        )
    }

    /// `from_import`: a CSV update row that grants consent is recorded
    /// with the implied `imported` method instead of refused.
    #[allow(clippy::too_many_arguments)]
    pub(super) fn update_record(
        &self,
        context: &str,
        record_id: &str,
        expected: i64,
        profile: &CustomerProfile,
        provenance: Option<&ConsentProvenance>,
        from_import: bool,
        actor: &str,
        human: Option<&Value>,
    ) -> Result<Value> {
        crate::proto::identifier(context, "context ID")?;
        crate::proto::identifier(record_id, "record ID")?;
        if !record_actor_valid(actor) {
            return Err(Error::rejected("record actor is invalid"));
        }
        if expected < 1 {
            return Err(Error::rejected("expected record revision must be positive"));
        }
        let digest = profile.digest(&self.install_id, context)?;
        let body = serde_json::to_string(profile).map_err(|e| Error::internal(e.to_string()))?;
        self.write_tx(|tx| {
            let current = self.show_in(&tx, context, record_id)?;
            if current["revision"].as_i64() != Some(expected) {
                return Err(Error::rejected("record revision is stale"));
            }
            // A move onto another live row's normalized email is refused,
            // never merged; the row itself is excluded from the check.
            Self::email_conflict_in(&tx, context, record_id, profile)?;
            let before: CustomerProfile = serde_json::from_value(current["profile"].clone())
                .map_err(|_| Error::rejected("record integrity refused"))?;
            let transition = consent_transition(&before.consent, &profile.consent);
            let implied = ConsentProvenance {
                method: ConsentMethod::Imported,
                note: None,
            };
            let provenance = match (transition, provenance) {
                (ConsentTransition::Grant, None) if from_import => Some(&implied),
                (ConsentTransition::Grant, None) => {
                    return Err(Error::rejected("granting consent requires a method"))
                }
                (ConsentTransition::None, Some(_)) => {
                    return Err(Error::rejected("consent provenance needs a consent change"))
                }
                (_, given) => given,
            };
            let revision = expected
                .checked_add(1)
                .ok_or_else(|| Error::rejected("record revision exhausted"))?;
            let changed = tx
                .execute(
                    "UPDATE app_records SET revision=?, body=?, body_digest=?, updated=? WHERE context_id=? AND id=? AND revision=?",
                    params![revision, body, digest, now(), context, record_id, expected],
                )
                .map_err(|e| Error::internal(e.to_string()))?;
            if changed != 1 {
                return Err(Error::rejected("record revision is stale"));
            }
            tx.execute(
                "INSERT INTO app_record_revisions(context_id,record_id,revision,body,body_digest,actor,at,human) VALUES(?, ?, ?, ?, ?, ?, ?, ?)",
                params![context, record_id, revision, body, digest, actor, now(), human.map(Value::to_string)],
            )
            .map_err(|e| Error::internal(e.to_string()))?;
            if let Some(provenance) = provenance {
                tx.execute(
                    "INSERT INTO app_record_consent_provenance(context_id,record_id,revision,method,note) VALUES(?, ?, ?, ?, ?)",
                    params![context, record_id, revision, provenance.method.as_str(), provenance.note],
                )
                .map_err(|e| Error::internal(e.to_string()))?;
            }
            let result = json!({"record": self.show_in(&tx, context, record_id)?});
            Ok(result)
        })
    }

    /// Append a plain-text note to a customer's timeline. A note is
    /// never part of the profile or its digest, so it cannot change a
    /// segment or an audience freeze. The same id + bytes + actor is an
    /// idempotent replay; a different body under the same id refuses.
    pub fn app_note_create(
        &self,
        context: &str,
        record_id: &str,
        note_id: &str,
        body: &str,
        actor: &str,
    ) -> Result<Value> {
        crate::proto::identifier(context, "context ID")?;
        crate::proto::identifier(record_id, "record ID")?;
        crate::proto::identifier(note_id, "note ID")?;
        if !record_actor_valid(actor) {
            return Err(Error::rejected("note actor is invalid"));
        }
        if body.trim().is_empty()
            || body.len() > NOTE_BODY_BYTES
            || body
                .chars()
                .any(|c| c.is_control() && c != '\n' && c != '\t')
        {
            return Err(Error::rejected("note body exceeds its supported shape"));
        }
        self.write_tx(|tx| {
            let exists: Option<i64> = tx
                .query_opt(
                    "SELECT 1 FROM app_records WHERE context_id=? AND id=?",
                    params![context, record_id],
                    |_| Ok(1i64),
                )
                .map_err(|e| Error::internal(e.to_string()))?;
            if exists.is_none() {
                return Err(Error::rejected(
                    "customer record is unavailable for this installation and context",
                ));
            }
            let existing: Option<(String, String, f64, Option<f64>)> = tx
                .query_opt(
                    "SELECT body,actor,created,deleted_at FROM app_record_notes
                     WHERE context_id=? AND record_id=? AND note_id=?",
                    params![context, record_id, note_id],
                    |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
                )
                .map_err(|e| Error::internal(e.to_string()))?;
            if let Some((stored_body, stored_actor, created, deleted_at)) = existing {
                if deleted_at.is_none() && stored_body == body && stored_actor == actor {
                    return Ok(json!({"note": {
                        "id": note_id, "record_id": record_id, "body": stored_body,
                        "actor": stored_actor, "created": created,
                    }}));
                }
                return Err(Error::rejected("note ID is already used"));
            }
            let created = now();
            tx.execute(
                "INSERT INTO app_record_notes(context_id,record_id,note_id,body,actor,created) VALUES(?,?,?,?,?,?)",
                params![context, record_id, note_id, body, actor, created],
            )
            .map_err(|e| Error::internal(e.to_string()))?;
            Ok(json!({"note": {
                "id": note_id, "record_id": record_id, "body": body,
                "actor": actor, "created": created,
            }}))
        })
    }

    /// Newest-first notes for one customer, bounded to 50.
    pub fn app_note_list(&self, context: &str, record_id: &str, limit: i64) -> Result<Value> {
        crate::proto::identifier(context, "context ID")?;
        crate::proto::identifier(record_id, "record ID")?;
        let limit = limit.clamp(1, NOTE_PAGE_MAX);
        let conn = self.conn();
        let exists: Option<i64> = conn
            .query_opt(
                "SELECT 1 FROM app_records WHERE context_id=? AND id=?",
                params![context, record_id],
                |_| Ok(1i64),
            )
            .map_err(|e| Error::internal(e.to_string()))?;
        if exists.is_none() {
            return Err(Error::rejected(
                "customer record is unavailable for this installation and context",
            ));
        }
        let notes = conn
            .query_vec(
                "SELECT note_id,body,actor,created FROM app_record_notes
                 WHERE context_id=? AND record_id=? AND deleted_at IS NULL
                 ORDER BY created DESC, note_id DESC LIMIT ?",
                params![context, record_id, limit],
                |r| {
                    Ok(json!({
                        "id": r.get::<_, String>(0)?,
                        "record_id": record_id,
                        "body": r.get::<_, String>(1)?,
                        "actor": r.get::<_, String>(2)?,
                        "created": r.get::<_, f64>(3)?,
                    }))
                },
            )
            .map_err(|e| Error::internal(e.to_string()))?;
        Ok(json!({"record_id": record_id, "notes": notes, "count": notes.len()}))
    }

    /// Soft-delete one note. The row and its author remain as audit.
    pub fn app_note_delete(
        &self,
        context: &str,
        record_id: &str,
        note_id: &str,
        actor: &str,
    ) -> Result<Value> {
        crate::proto::identifier(context, "context ID")?;
        crate::proto::identifier(record_id, "record ID")?;
        crate::proto::identifier(note_id, "note ID")?;
        if !record_actor_valid(actor) {
            return Err(Error::rejected("note actor is invalid"));
        }
        self.write_tx(|tx| {
            let row: Option<NoteRow> = tx
                .query_opt(
                    "SELECT body,actor,created,deleted_at,deleted_by FROM app_record_notes
                     WHERE context_id=? AND record_id=? AND note_id=?",
                    params![context, record_id, note_id],
                    |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?)),
                )
                .map_err(|e| Error::internal(e.to_string()))?;
            let Some((body, stored_actor, created, deleted_at, deleted_by)) = row else {
                return Err(Error::rejected(
                    "note is unavailable for this installation and context",
                ));
            };
            let deleted = deleted_at.unwrap_or_else(now);
            if deleted_at.is_none() {
                tx.execute(
                    "UPDATE app_record_notes SET deleted_at=?,deleted_by=? WHERE context_id=? AND record_id=? AND note_id=? AND deleted_at IS NULL",
                    params![deleted, actor, context, record_id, note_id],
                )
                .map_err(|e| Error::internal(e.to_string()))?;
            }
            Ok(json!({"deleted": true, "note": {
                "id": note_id, "record_id": record_id, "body": body,
                "actor": stored_actor, "created": created,
                "deleted": true, "deleted_by": deleted_by.unwrap_or_else(|| actor.to_string()),
                "deleted_at": deleted,
            }}))
        })
    }
}

impl Store {
    /// Best-effort audit event for a record write that already
    /// committed inside its installation file. The event is advisory:
    /// a failure here is logged, never reported as a write failure,
    /// because the record stands either way.
    pub fn note_app_record(
        &self,
        install: &str,
        context: &str,
        record: &str,
        revision: i64,
        digest: &str,
        created: bool,
    ) {
        if let Err(e) = self.write_tx(|tx| Self::event(&*tx, Self::DAEMON_STREAM,
            if created {
                "app_record_created"
            } else {
                "app_record_updated"
            },
            json!({"record_id": record, "install_id": install, "context_id": context, "revision": revision, "digest": digest, "actor": "operator"}),)) {
            eprintln!("store: best-effort app record audit failed: {e}");
        }
    }

    /// Best-effort audit event for a CSV import that already committed
    /// its per-row transactions. Counts only — no customer content.
    /// Advisory like `note_app_record`: a failure here is logged,
    /// never reported as an import failure.
    pub fn note_app_record_csv_import(
        &self,
        install: &str,
        context: &str,
        request: &str,
        applied: i64,
        skipped: i64,
        failed: i64,
    ) {
        if let Err(e) = self.write_tx(|tx| Self::event(&*tx, Self::DAEMON_STREAM,
            "app_record_csv_imported",
            json!({"install_id": install, "context_id": context, "request_id": request, "applied": applied, "skipped": skipped, "failed": failed, "actor": "operator"}),)) {
            eprintln!("store: best-effort app record audit failed: {e}");
        }
    }
}
