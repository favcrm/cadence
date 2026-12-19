use super::super::app_records::RecordStore;
use super::super::*;
use super::*;

impl RecordStore {
    pub fn app_social_generation_intents(&self, context: &str) -> Result<Vec<Value>> {
        let conn = self.conn();
        let rows=conn.prepare("SELECT alias,tool,input_digest,input_json,scope_json,request_id,state,receipt_id,outcome,updated FROM app_social_generation_intents WHERE install_id=? AND context_id=? ORDER BY CASE WHEN state IN ('pending','uncertain') THEN 0 ELSE 1 END,updated DESC LIMIT 16")?.query_map(params![self.install(),context],|r|Ok((r.get::<_,String>(0)?,r.get::<_,String>(1)?,r.get::<_,String>(2)?,r.get::<_,String>(3)?,r.get::<_,String>(4)?,r.get::<_,String>(5)?,r.get::<_,String>(6)?,r.get::<_,Option<String>>(7)?,r.get::<_,Option<String>>(8)?,r.get::<_,f64>(9)?)))?.collect::<rusqlite::Result<Vec<_>>>()?;
        rows.into_iter().map(|r|Ok(json!({"alias":r.0,"tool":r.1,"input_digest":r.2,"input":serde_json::from_str::<Value>(&r.3).map_err(|_|Error::rejected("generation input is corrupt"))?,"scope":serde_json::from_str::<Value>(&r.4).map_err(|_|Error::rejected("generation intent scope is corrupt"))?,"request_id":r.5,"state":r.6,"receipt_id":r.7,"outcome":r.8,"updated_at":r.9}))).collect()
    }

    /// Retain one tool receipt for this context (SOC-54 records its kind).
    /// `kind` is the receipt's own `result.kind`; the screen library selects on
    /// it, so an upload or caption receipt cannot consume the source window.
    /// Rows written before this column existed keep `''` (unknown) and stay
    /// eligible, bounded, rather than disappearing on upgrade.
    pub fn app_social_tool_receipt_attach(
        &self,
        context: &str,
        receipt: &str,
        completed: f64,
        kind: &str,
    ) -> Result<()> {
        self.write_tx(|tx|{
            let changed=tx.execute("INSERT OR IGNORE INTO app_social_tool_receipts(install_id,context_id,receipt_id,completed_at,kind) VALUES(?,?,?,?,?)",params![self.install(),context,receipt,completed,kind])?;
            // Only a source-eligible row can join the library page; an upload
            // or caption never invalidates a scan in progress.
            if changed == 1 && matches!(kind, "social.source.posts" | "") {
                bump_source_revision(tx, context)?;
            }
            Ok(())
        })
    }
    pub fn app_social_tool_receipt_contains(&self, context: &str, receipt: &str) -> Result<bool> {
        Ok(self.conn().query_row("SELECT EXISTS(SELECT 1 FROM app_social_tool_receipts WHERE install_id=? AND context_id=? AND receipt_id=?)",params![self.install(),context,receipt],|r|r.get(0))?)
    }

    /// SOC-55: the context's source-candidate revision. The paged scan reads
    /// it before its first query and carries it in every cursor; a page whose
    /// cursor names another revision is refused, so the scan is a snapshot.
    pub fn app_social_source_revision(&self, context: &str) -> Result<u64> {
        let revision: Option<i64> = self
            .conn()
            .query_row(
                "SELECT revision FROM app_social_source_revision WHERE context_id=?",
                [context],
                |r| r.get(0),
            )
            .optional()?;
        Ok(revision.unwrap_or(0).max(0) as u64)
    }

    /// SOC-55: a legacy retained source read that never reached the attachment
    /// table is still this context's own receipt — the freshness row was
    /// written when this context fetched the handle. The page and the exact
    /// lookup treat that as the context link the attachment would have been;
    /// a source-backed draft does not (it keeps the attachment requirement).
    pub fn app_social_freshness_contains(&self, context: &str, receipt: &str) -> Result<bool> {
        Ok(self.conn().query_row("SELECT EXISTS(SELECT 1 FROM app_social_freshness WHERE install_id=? AND context_id=? AND receipt_id=?)",params![self.install(),context,receipt],|r|r.get(0))?)
    }

    /// SOC-54: the candidate source receipts of this context, bounded. Typed
    /// source attachments come first, so an upload or caption cannot consume
    /// the window at any threshold. Unknown-kind rows from before the column
    /// existed take only the remaining room, and the saved handles' newest
    /// completed read comes next, and unknown legacy rows take only what is
    /// left — so an upgraded install keeps its newest page even when unknown
    /// rows fill the allowance, plus as much older history as fits. The
    /// authoritative kind and ownership checks run on each returned receipt.
    pub fn app_social_tool_receipt_ids(&self, context: &str, limit: usize) -> Result<Vec<String>> {
        let conn = self.conn();
        let typed = conn
            .prepare(
                "SELECT receipt_id FROM app_social_tool_receipts
                  WHERE install_id=? AND context_id=? AND kind='social.source.posts'
                  ORDER BY completed_at DESC, receipt_id DESC LIMIT ?",
            )?
            .query_map(params![self.install(), context, limit as i64], |r| {
                r.get::<_, String>(0)
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        // Rows retained before the kind column existed cannot be classified
        // here (the receipt lives in the daemon store), so they get what is
        // left of the window AFTER the typed reads — never the other way, so a
        // legacy upload cannot displace a typed source read. The freshness arm
        // keeps an upgraded install's newest page even when its window is full
        // of unknown rows.
        let legacy = if typed.len() < limit {
            conn.prepare(
                "SELECT receipt_id FROM app_social_tool_receipts
                  WHERE install_id=? AND context_id=? AND kind=''
                  ORDER BY completed_at DESC, receipt_id DESC LIMIT ?",
            )?
            .query_map(params![self.install(), context, limit as i64], |r| {
                r.get::<_, String>(0)
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?
        } else {
            Vec::new()
        };
        // Only when it can contribute: a full typed window needs no history
        // sort, and the fallback still exists whenever there is room.
        let fresh = if typed.len() < limit {
            conn.prepare(
                "SELECT receipt_id FROM app_social_freshness
                  WHERE install_id=? AND context_id=?
                  ORDER BY completed_at DESC, handle LIMIT ?",
            )?
            .query_map(params![self.install(), context, limit as i64], |r| {
                r.get::<_, String>(0)
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?
        } else {
            Vec::new()
        };
        // Freshest page next, BEFORE the unknown rows: otherwise a window full
        // of pre-upgrade uploads would leave the newest read out entirely.
        let mut out = typed;
        for id in fresh.into_iter().chain(legacy) {
            if out.len() == limit {
                break;
            }
            if !out.contains(&id) {
                out.push(id);
            }
        }
        out.truncate(limit);
        Ok(out)
    }

    pub fn app_social_sources_show(&self, context: &str) -> Result<Value> {
        let row = self.conn().query_row("SELECT revision,handles_json,updated FROM app_social_sources WHERE install_id=? AND context_id=?", params![self.install(), context], |r| Ok((r.get::<_, i64>(0)?, r.get::<_, String>(1)?, r.get::<_, f64>(2)?))).optional()?;
        let (revision, raw, updated) = row.unwrap_or((0, String::from("[]"), 0.0));
        let handles = serde_json::from_str::<Vec<String>>(&raw)
            .map_err(|_| Error::rejected("social source settings are corrupt"))?;
        let conn = self.conn();
        let freshness: Vec<Value> = conn.prepare("SELECT handle,receipt_id,completed_at FROM app_social_freshness WHERE install_id=? AND context_id=? ORDER BY completed_at DESC,handle")?
            .query_map(params![self.install(), context], |r| Ok(json!({"handle":r.get::<_,String>(0)?,"receipt_id":r.get::<_,String>(1)?,"completed_at":r.get::<_,f64>(2)?})))?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        Ok(
            json!({"revision":revision,"handles":handles,"updated_at":updated,"freshness":freshness}),
        )
    }

    fn table_columns(conn: &impl StoreConn, table: &str) -> Result<Vec<String>> {
        conn.query_vec(&format!("PRAGMA table_info({table})"), [], |row| {
            row.get::<_, String>(1)
        })
        .map_err(Into::into)
    }

    fn social_effect_in(conn: &impl StoreConn, install: &str, id: &str) -> Result<Value> {
        let columns = Self::table_columns(conn, "app_social_effects")?;
        let due = if columns.iter().any(|column| column == "due_epoch") {
            "due_epoch"
        } else {
            "NULL"
        };
        let timezone = if columns.iter().any(|column| column == "timezone") {
            "timezone"
        } else {
            "NULL"
        };
        let sql = format!(
            "SELECT context_id,draft_id,revision,request_id,digest,frozen_json,state,approval_id,outcome_json,created,updated,{due} AS due_epoch,{timezone} AS timezone FROM app_social_effects WHERE install_id=? AND effect_id=?"
        );
        let row = conn
            .query_row(&sql, params![install, id], |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, i64>(2)?,
                    r.get::<_, String>(3)?,
                    r.get::<_, String>(4)?,
                    r.get::<_, String>(5)?,
                    r.get::<_, String>(6)?,
                    r.get::<_, String>(7)?,
                    r.get::<_, Option<String>>(8)?,
                    r.get::<_, f64>(9)?,
                    r.get::<_, f64>(10)?,
                    r.get::<_, Option<i64>>(11)?,
                    r.get::<_, Option<String>>(12)?,
                ))
            })
            .optional()?
            .ok_or_else(|| Error::rejected("social draft effect not found"))?;
        let frozen: Value = serde_json::from_str(&row.5)
            .map_err(|_| Error::rejected("social draft effect is corrupt"))?;
        Ok(
            json!({"effect":{"effect_id":id,"install_id":install,"context_id":row.0,"draft_id":row.1,"revision":row.2,"request":row.3,"digest":row.4,"state":row.6,"needs_you":row.6=="waiting","approval_id":row.7,"authorization_kind":"social_draft","authority":frozen,"record":{},"outcome":row.8.and_then(|v|serde_json::from_str::<Value>(&v).ok()),"due_epoch":row.11,"timezone":row.12,"created_at":row.9,"updated_at":row.10}}),
        )
    }
    pub fn app_social_effect_show(&self, id: &str) -> Result<Value> {
        Self::social_effect_in(&*self.conn(), self.install(), id)
    }
    pub fn app_social_effect_list(&self, context: &str) -> Result<Value> {
        self.app_social_effect_list_scoped(Some(context), None, 0)
    }

    pub fn app_social_effect_list_page(&self, context: &str, offset: usize) -> Result<Value> {
        self.app_social_effect_list_scoped(Some(context), None, offset)
    }

    pub fn app_social_effect_list_state(
        &self,
        context: &str,
        state: &str,
        offset: usize,
    ) -> Result<Value> {
        self.app_social_effect_list_scoped(Some(context), Some(state), offset)
    }

    pub fn app_social_effect_list_install(&self) -> Result<Value> {
        self.app_social_effect_list_scoped(None, None, 0)
    }

    pub fn app_social_effect_list_install_page(&self, offset: usize) -> Result<Value> {
        self.app_social_effect_list_scoped(None, None, offset)
    }

    pub fn app_social_effect_list_install_state(
        &self,
        state: &str,
        offset: usize,
    ) -> Result<Value> {
        self.app_social_effect_list_scoped(None, Some(state), offset)
    }

    fn app_social_effect_list_scoped(
        &self,
        context: Option<&str>,
        state: Option<&str>,
        offset: usize,
    ) -> Result<Value> {
        let conn = self.conn();
        let effect_columns = Self::table_columns(&*conn, "app_social_effects")?;
        if effect_columns.is_empty() {
            return Ok(json!({"effects": []}));
        }
        if !social_effect_table_supported(&*conn)? {
            return Err(Error::rejected(
                "social effect table definition is unknown; refusing a read-only inventory",
            ));
        }
        let draft_columns = Self::table_columns(&*conn, "app_social_drafts")?;
        let discarded = if draft_columns.iter().any(|column| column == "discarded_at") {
            "AND NOT EXISTS (SELECT 1 FROM app_social_drafts d WHERE d.install_id=e.install_id AND d.context_id=e.context_id AND d.draft_id=e.draft_id AND d.discarded_at IS NOT NULL)"
        } else {
            ""
        };
        let ids = match state {
            Some(state) => conn
                .prepare(&format!("SELECT e.effect_id FROM app_social_effects e WHERE e.install_id=? AND (? IS NULL OR e.context_id=?) AND (? IS NULL OR e.state=?) {discarded} ORDER BY e.created DESC,e.effect_id LIMIT 100 OFFSET ?"))?
                .query_map(
                    params![self.install(), context, context, state, state, offset as i64],
                    |r| r.get::<_, String>(0),
                )?
                .collect::<rusqlite::Result<Vec<_>>>()?,
            None => conn
                .prepare(&format!("SELECT e.effect_id FROM app_social_effects e WHERE e.install_id=? AND (? IS NULL OR e.context_id=?) {discarded} ORDER BY e.created DESC,e.effect_id LIMIT 101 OFFSET ?"))?
                .query_map(
                    params![self.install(), context, context, offset as i64],
                    |r| r.get::<_, String>(0),
                )?
                .collect::<rusqlite::Result<Vec<_>>>()?,
        };
        if ids.len() > 100 {
            return Err(Error::rejected(
                "social effect inventory exceeds its supported bound",
            ));
        }
        let effects = ids
            .iter()
            .map(|id| {
                Self::social_effect_in(&*conn, self.install(), id).map(|v| v["effect"].clone())
            })
            .collect::<Result<Vec<_>>>()?;
        Ok(json!({"effects":effects}))
    }
    pub fn app_social_effect_stage(&self, context: &str, stage: &EffectStage<'_>) -> Result<Value> {
        let EffectStage {
            draft,
            revision,
            request,
            effect_id,
            frozen,
            approval,
        } = *stage;
        let digest = crate::store::app_runs::material_digest(frozen);
        let packed = serde_json::to_string(frozen).map_err(|e| Error::internal(e.to_string()))?;
        self.write_tx(|tx|{
            if let Some((existing,))=tx.query_row("SELECT effect_id FROM app_social_effects WHERE request_id=?",[request],|r|Ok((r.get::<_,String>(0)?,))).optional()? {
                let shown=Self::social_effect_in(tx,self.install(),&existing)?;
                let stored_frozen = &shown["effect"]["authority"];
                if stable_social_effect_material(stored_frozen) != stable_social_effect_material(frozen) {
                    return Err(Error::rejected("social effect request ID was reused for changed frozen material"));
                }
                return Ok(shown);
            }
            let at=now();tx.execute("INSERT INTO app_social_effects(effect_id,install_id,context_id,draft_id,revision,request_id,digest,frozen_json,state,approval_id,created,updated) VALUES(?,?,?,?,?,?,?,?,?,?,?,?)",params![effect_id,self.install(),context,draft,revision,request,digest,packed,"waiting",approval,at,at])?;
            Self::social_effect_in(tx,self.install(),effect_id)
        })
    }
    pub fn app_social_effect_schedule(
        &self,
        id: &str,
        digest: &str,
        due_epoch: i64,
        approval_id: &str,
    ) -> Result<Value> {
        if due_epoch <= 0 {
            return Err(Error::rejected("scheduled social effect time is invalid"));
        }
        self.write_tx(|tx| {
            let row: Option<(String, String, String)> = tx.query_row(
                "SELECT state,digest,frozen_json FROM app_social_effects WHERE install_id=? AND effect_id=?",
                params![self.install(), id],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
            ).optional()?;
            let Some((state, stored_digest, frozen_json)) = row else {
                return Err(Error::rejected("social draft effect not found"));
            };
            if stored_digest != digest || !matches!(state.as_str(), "waiting" | "approved") {
                return Err(Error::rejected("social effect digest is stale or effect is not schedulable"));
            }
            let frozen: Value = serde_json::from_str(&frozen_json)
                .map_err(|_| Error::rejected("social draft effect is corrupt"))?;
            let timezone = frozen["timezone"]
                .as_str()
                .filter(|tz| tz.parse::<chrono_tz::Tz>().is_ok())
                .ok_or_else(|| Error::rejected("approved social effect timezone is invalid"))?;
            tx.execute(
                "UPDATE app_social_effects SET state='scheduled',approval_id=?,due_epoch=?,timezone=?,updated=? WHERE install_id=? AND effect_id=? AND digest=? AND state IN ('waiting','approved')",
                params![approval_id, due_epoch, timezone, now(), self.install(), id, digest],
            )?;
            Self::social_effect_in(tx, self.install(), id)
        })
    }

    pub fn app_social_effect_reschedule(
        &self,
        id: &str,
        digest: &str,
        expected_due_epoch: i64,
        due_epoch: i64,
        approval_id: &str,
    ) -> Result<Value> {
        if due_epoch <= 0 || expected_due_epoch <= 0 {
            return Err(Error::rejected("scheduled social effect time is invalid"));
        }
        self.write_tx(|tx| {
            let changed = tx.execute(
                "UPDATE app_social_effects SET due_epoch=?,approval_id=?,updated=? WHERE install_id=? AND effect_id=? AND digest=? AND state='scheduled' AND due_epoch=? AND due_epoch<>?",
                params![due_epoch, approval_id, now(), self.install(), id, digest, expected_due_epoch, due_epoch],
            )?;
            if changed == 1 {
                return Self::social_effect_in(tx, self.install(), id);
            }
            let current: Option<(String, String, Option<i64>)> = tx.query_row(
                "SELECT state,digest,due_epoch FROM app_social_effects WHERE install_id=? AND effect_id=?",
                params![self.install(), id],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
            ).optional()?;
            match current {
                Some((state, stored, Some(due))) if state == "scheduled" && stored == digest && due == expected_due_epoch && due == due_epoch => Self::social_effect_in(tx, self.install(), id),
                Some((state, stored, Some(due))) if state == "scheduled" && stored == digest && due != expected_due_epoch => Err(Error::conflict(due, "scheduled social effect time is stale")),
                _ => Err(Error::rejected("social effect is not scheduled at the requested digest")),
            }
        })
    }

    pub fn app_social_effect_cancel(
        &self,
        id: &str,
        digest: &str,
        expected_due_epoch: i64,
    ) -> Result<Value> {
        let changed = self.write_tx(|tx| {
            let changed = tx.execute(
                "UPDATE app_social_effects SET state='cancelled',updated=? WHERE install_id=? AND effect_id=? AND digest=? AND state='scheduled' AND due_epoch=?",
                params![now(), self.install(), id, digest, expected_due_epoch],
            )?;
            if changed == 1 {
                return Ok(Some(Self::social_effect_in(tx, self.install(), id)?));
            }
            let current: Option<(String, String, Option<i64>)> = tx.query_row(
                "SELECT state,digest,due_epoch FROM app_social_effects WHERE install_id=? AND effect_id=?",
                params![self.install(), id],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
            ).optional()?;
            match current {
                Some((state, stored, Some(due))) if state == "scheduled" && stored == digest && due != expected_due_epoch => Err(Error::conflict(due, "scheduled social effect time is stale")),
                _ => Ok(None),
            }
        })?;
        changed.ok_or_else(|| Error::rejected("social effect is no longer cancellable"))
    }

    pub fn app_social_effect_due(&self, now_epoch: i64, limit: usize) -> Result<Vec<Value>> {
        let conn = self.conn();
        let ids = conn.prepare("SELECT effect_id FROM app_social_effects WHERE install_id=? AND state='scheduled' AND due_epoch<=? ORDER BY due_epoch,effect_id LIMIT ?")?
            .query_map(params![self.install(), now_epoch, limit as i64], |r| r.get::<_, String>(0))?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        ids.iter()
            .map(|id| {
                Self::social_effect_in(&*conn, self.install(), id).map(|v| v["effect"].clone())
            })
            .collect()
    }

    pub fn app_social_effect_hold_scheduled(
        &self,
        id: &str,
        digest: &str,
        due_epoch: i64,
        reason: &str,
    ) -> Result<bool> {
        self.write_tx(|tx| {
            Ok(tx.execute(
                "UPDATE app_social_effects SET state='refused',outcome_json=?,updated=? WHERE install_id=? AND effect_id=? AND digest=? AND state='scheduled' AND due_epoch=?",
                params![serde_json::to_string(&json!({"reason":reason})).map_err(|e| Error::internal(e.to_string()))?, now(), self.install(), id, digest, due_epoch],
            )? == 1)
        })
    }

    pub fn app_social_effect_sending(&self, limit: usize) -> Result<Vec<Value>> {
        let conn = self.conn();
        let ids = conn.prepare("SELECT effect_id FROM app_social_effects WHERE install_id=? AND state='sending' ORDER BY updated,effect_id LIMIT ?")?
            .query_map(params![self.install(), limit as i64], |r| r.get::<_, String>(0))?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        ids.iter()
            .map(|id| {
                Self::social_effect_in(&*conn, self.install(), id).map(|v| v["effect"].clone())
            })
            .collect()
    }

    pub fn app_social_effect_claim_scheduled_send(
        &self,
        id: &str,
        digest: &str,
        due_epoch: i64,
        approval_id: &str,
    ) -> Result<Option<Value>> {
        self.write_tx(|tx| {
            let changed = tx.execute(
                "UPDATE app_social_effects SET state='sending',updated=? WHERE install_id=? AND effect_id=? AND digest=? AND state='scheduled' AND due_epoch=? AND approval_id=? AND due_epoch<=?",
                params![now(), self.install(), id, digest, due_epoch, approval_id, crate::store::time::now_epoch()],
            )?;
            if changed != 1 { return Ok(None); }
            Ok(Some(Self::social_effect_in(tx, self.install(), id)?))
        })
    }

    pub fn app_social_effect_decide(
        &self,
        id: &str,
        digest: &str,
        accept: bool,
    ) -> Result<Option<Value>> {
        self.write_tx(|tx|{
            let state:Option<(String,String)>=tx.query_row("SELECT state,digest FROM app_social_effects WHERE install_id=? AND effect_id=?",params![self.install(),id],|r|Ok((r.get(0)?,r.get(1)?))).optional()?;
            let Some((state,stored))=state else{return Ok(None)};
            if stored!=digest||state!="waiting"{return Err(Error::rejected("social effect digest is stale or effect is no longer waiting"));}
            tx.execute("UPDATE app_social_effects SET state=?,updated=? WHERE install_id=? AND effect_id=? AND state='waiting' AND digest=?",params![if accept{"approved"}else{"declined"},now(),self.install(),id,digest])?;
            Ok(Some(Self::social_effect_in(tx,self.install(),id)?))
        })
    }
    pub fn app_social_effect_media_key(&self, id: &str, key: Option<&str>) -> Result<()> {
        self.write_tx(|tx| {
            let old: Option<Option<String>> = tx.query_row("SELECT media_key FROM app_social_effects WHERE install_id=? AND effect_id=? AND state IN ('approved','scheduled')",params![self.install(),id],|r|r.get(0)).optional()?;
            let Some(old)=old else{return Err(Error::rejected("social effect is no longer approved"));};
            if old.as_deref().is_some_and(|saved|Some(saved)!=key){return Err(Error::rejected("social effect media import key changed"));}
            tx.execute("UPDATE app_social_effects SET media_key=?,updated=? WHERE install_id=? AND effect_id=? AND state IN ('approved','scheduled')",params![key,now(),self.install(),id])?;
            Ok(())
        })
    }
    pub fn app_social_effect_claim_send(&self, id: &str, digest: &str) -> Result<Option<Value>> {
        self.write_tx(|tx|{
            let changed=tx.execute("UPDATE app_social_effects SET state='sending',updated=? WHERE install_id=? AND effect_id=? AND digest=? AND state='approved'",params![now(),self.install(),id,digest])?;
            if changed!=1{return Ok(None)};Ok(Some(Self::social_effect_in(tx,self.install(),id)?))
        })
    }
    pub fn app_social_effect_finish(
        &self,
        id: &str,
        state: &str,
        outcome: &Value,
    ) -> Result<Value> {
        if !matches!(state, "posted" | "refused") {
            return Err(Error::rejected("social effect outcome state is invalid"));
        }
        self.write_tx(|tx|{
            let changed=tx.execute("UPDATE app_social_effects SET state=?,outcome_json=?,updated=? WHERE install_id=? AND effect_id=? AND state='sending'",params![state,serde_json::to_string(outcome).map_err(|e|Error::internal(e.to_string()))?,now(),self.install(),id])?;
            if changed!=1{return Err(Error::rejected("social effect is not in sending state"));}
            Self::social_effect_in(tx,self.install(),id)
        })
    }

    pub fn app_social_sources_save(
        &self,
        context: &str,
        expected: i64,
        handles: &[String],
        request: &str,
    ) -> Result<Value> {
        crate::proto::identifier(context, "context ID")?;
        crate::proto::identifier(request, "social source request ID")?;
        if expected < 0 || handles.len() > 20 {
            return Err(Error::rejected(
                "social source settings exceed their supported bound",
            ));
        }
        let mut normalized = Vec::with_capacity(handles.len());
        for value in handles {
            let raw = value.trim().strip_prefix('@').unwrap_or(value.trim());
            let h = raw.to_ascii_lowercase();
            if h.is_empty()
                || h.len() > 30
                || !h.as_bytes()[0].is_ascii_alphanumeric()
                || !h
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'.'))
            {
                return Err(Error::rejected("social source handle is invalid"));
            }
            if normalized.contains(&h) {
                return Err(Error::rejected("social source handles must be unique"));
            }
            normalized.push(h);
        }
        let canonical =
            serde_json::to_string(&normalized).map_err(|e| Error::internal(e.to_string()))?;
        let intent = crate::store::app_runs::material_digest(
            &json!({"context":context,"expected_revision":expected,"handles":normalized}),
        );
        self.write_tx(|tx|{
            if let Some(saved)=tx.query_row("SELECT intent_digest FROM app_social_source_requests WHERE request_id=?",[request],|r|r.get::<_,String>(0)).optional()? {
                if saved!=intent { return Err(Error::rejected("social source request ID was reused for another update")); }
                let row=tx.query_row("SELECT revision,handles_json,updated FROM app_social_sources WHERE install_id=? AND context_id=?",params![self.install(),context],|r|Ok((r.get::<_,i64>(0)?,r.get::<_,String>(1)?,r.get::<_,f64>(2)?)))?;
                return Ok(json!({"revision":row.0,"handles":serde_json::from_str::<Vec<String>>(&row.1).map_err(|_|Error::rejected("social source settings are corrupt"))?,"updated_at":row.2}));
            }
            let current=tx.query_row("SELECT revision FROM app_social_sources WHERE install_id=? AND context_id=?",params![self.install(),context],|r|r.get::<_,i64>(0)).optional()?.unwrap_or(0);
            if current!=expected { return Err(Error::conflict(current,"social source settings revision is stale")); }
            let next=current+1;let at=now();
            tx.execute("INSERT INTO app_social_sources(install_id,context_id,revision,handles_json,updated) VALUES(?,?,?,?,?) ON CONFLICT(context_id) DO UPDATE SET revision=excluded.revision,handles_json=excluded.handles_json,updated=excluded.updated",params![self.install(),context,next,canonical,at])?;
            tx.execute("INSERT INTO app_social_source_requests(request_id,install_id,context_id,intent_digest,at) VALUES(?,?,?,?,?)",params![request,self.install(),context,intent,at])?;
            Ok(json!({"revision":next,"handles":normalized,"updated_at":at}))
        })
    }

    /// SOC-55: the next retained attachment candidates of this context, in
    /// the page's `(completed_at DESC, receipt_id DESC)` order after `after`.
    /// Only the two source-eligible kinds are read — a typed source read or a
    /// row retained before the kind column existed — so uploads and captions
    /// can never consume the scan at any threshold. Each kind arm is an
    /// ordered walk of `app_social_tool_receipts_source_order`; the merged
    /// result is the union's exact head because both arms are sorted.
    pub fn app_social_source_candidates(
        &self,
        context: &str,
        after: Option<(f64, &str)>,
        limit: usize,
    ) -> Result<Vec<SourceCandidate>> {
        if limit == 0 {
            return Ok(Vec::new());
        }
        let mut rows =
            self.source_candidates_of_kind(context, "social.source.posts", after, limit)?;
        rows.extend(self.source_candidates_of_kind(context, "", after, limit)?);
        rows.sort_by(|a, b| {
            b.completed_at
                .total_cmp(&a.completed_at)
                .then_with(|| b.receipt_id.cmp(&a.receipt_id))
        });
        rows.truncate(limit);
        Ok(rows)
    }

    fn source_candidates_of_kind(
        &self,
        context: &str,
        kind: &str,
        after: Option<(f64, &str)>,
        limit: usize,
    ) -> Result<Vec<SourceCandidate>> {
        let conn = self.conn();
        let sql = match after {
            Some(_) => {
                "SELECT receipt_id,completed_at FROM app_social_tool_receipts
                  WHERE install_id=? AND context_id=? AND kind=?
                    AND (completed_at<? OR (completed_at=? AND receipt_id<?))
                  ORDER BY completed_at DESC, receipt_id DESC LIMIT ?"
            }
            None => {
                "SELECT receipt_id,completed_at FROM app_social_tool_receipts
                  WHERE install_id=? AND context_id=? AND kind=?
                  ORDER BY completed_at DESC, receipt_id DESC LIMIT ?"
            }
        };
        let mut stmt = conn.prepare(sql)?;
        let row = |r: &rusqlite::Row<'_>| {
            Ok(SourceCandidate {
                receipt_id: r.get::<_, String>(0)?,
                completed_at: r.get::<_, f64>(1)?,
            })
        };
        let rows = match after {
            Some((at, id)) => stmt
                .query_map(
                    params![self.install(), context, kind, at, at, id, limit as i64],
                    row,
                )?
                .collect::<rusqlite::Result<Vec<_>>>()?,
            None => stmt
                .query_map(params![self.install(), context, kind, limit as i64], row)?
                .collect::<rusqlite::Result<Vec<_>>>()?,
        };
        Ok(rows)
    }

    /// SOC-55: retained `sources_freshness` reads that never reached the
    /// attachment table — the pre-kind upgrade path. They are still this
    /// context's attributable source reads, so paging must include them; a
    /// receipt that is attached already is left to the attachment arm so it
    /// appears once. Ordered newest-first with the same keyset. The table
    /// holds one row per handle ever saved in the context, so ordering it is
    /// bounded by handle churn, not by receipt history.
    pub fn app_social_freshness_candidates(
        &self,
        context: &str,
        after: Option<(f64, &str)>,
        limit: usize,
    ) -> Result<Vec<SourceCandidate>> {
        if limit == 0 {
            return Ok(Vec::new());
        }
        let conn = self.conn();
        let sql = match after {
            Some(_) => {
                "SELECT f.receipt_id,f.completed_at FROM app_social_freshness f
                  WHERE f.install_id=? AND f.context_id=?
                    AND NOT EXISTS (SELECT 1 FROM app_social_tool_receipts a
                                     WHERE a.install_id=f.install_id
                                       AND a.context_id=f.context_id
                                       AND a.receipt_id=f.receipt_id)
                    AND (f.completed_at<? OR (f.completed_at=? AND f.receipt_id<?))
                  ORDER BY f.completed_at DESC, f.receipt_id DESC LIMIT ?"
            }
            None => {
                "SELECT f.receipt_id,f.completed_at FROM app_social_freshness f
                  WHERE f.install_id=? AND f.context_id=?
                    AND NOT EXISTS (SELECT 1 FROM app_social_tool_receipts a
                                     WHERE a.install_id=f.install_id
                                       AND a.context_id=f.context_id
                                       AND a.receipt_id=f.receipt_id)
                  ORDER BY f.completed_at DESC, f.receipt_id DESC LIMIT ?"
            }
        };
        let mut stmt = conn.prepare(sql)?;
        let row = |r: &rusqlite::Row<'_>| {
            Ok(SourceCandidate {
                receipt_id: r.get::<_, String>(0)?,
                completed_at: r.get::<_, f64>(1)?,
            })
        };
        let rows = match after {
            Some((at, id)) => stmt
                .query_map(
                    params![self.install(), context, at, at, id, limit as i64],
                    row,
                )?
                .collect::<rusqlite::Result<Vec<_>>>()?,
            None => stmt
                .query_map(params![self.install(), context, limit as i64], row)?
                .collect::<rusqlite::Result<Vec<_>>>()?,
        };
        Ok(rows)
    }
}
