use super::*;
use rusqlite::{params, OptionalExtension};
use serde_json::Value;

impl RecordStore {
    pub(super) fn content_row(
        &self,
        conn: &impl super::StoreConn,
        context: &str,
        campaign: &str,
    ) -> Result<Option<ContentRow>> {
        crate::proto::identifier(context, "context ID")?;
        crate::proto::identifier(campaign, "campaign ID")?;
        conn.query_row(
            "SELECT revision,subject,preheader,blocks,content_digest,approval_revision,approval_digest,html,text_override,name,draft_segment_id FROM app_content_docs WHERE context_id=? AND campaign_id=?",
            params![context, campaign],
            |r| {
                let blocks: String = r.get(3)?;
                let parsed: Value = serde_json::from_str(&blocks).unwrap_or(Value::Null);
                Ok(ContentRow {
                    revision: r.get(0)?,
                    subject: r.get(1)?,
                    preheader: r.get(2)?,
                    blocks: parsed,
                    digest: r.get(4)?,
                    approval_revision: r.get(5)?,
                    approval_digest: r.get(6)?,
                    html: r.get(7)?,
                    text: r.get(8)?,
                    name: r.get(9)?,
                    draft_segment_id: r.get(10)?,
                })
            },
        )
        .optional()
        .map_err(|e| Error::internal(e.to_string()))
    }

    fn content_doc_json(&self, context: &str, campaign: &str, row: ContentRow) -> Value {
        let valid = row.approval_revision == Some(row.revision)
            && row.approval_digest.as_deref() == Some(row.digest.as_str());
        let draft_audience = row.draft_segment_id.as_ref().map_or(
            Value::Null,
            |segment_id| json!({"mode":"segment","segment_id":segment_id}),
        );
        json!({
            "campaign_id": campaign,
            "name": row.name,
            "draft_audience": draft_audience,
            "install_id": self.install(),
            "context_id": context,
            "revision": row.revision,
            "subject": row.subject,
            "preheader": row.preheader,
            "blocks": row.blocks,
            "mode": if row.html.is_some() { "html" } else { "blocks" },
            "html": row.html,
            "text_override": row.text,
            "content_digest": row.digest,
            "approval": {
                "revision": row.approval_revision,
                "digest": row.approval_digest,
                "valid": valid,
                "scope": "content-only",
            },
        })
    }

    /// Save a new operator revision with CAS. A missing doc requires
    /// no expected revision; an existing doc requires the observed
    /// one. Any save invalidates an earlier approval. Attribution is
    /// the fixed operator identity — the daemon never forwards a
    /// caller-chosen actor.
    pub fn app_content_save(
        &self,
        context: &str,
        campaign: &str,
        expected_revision: Option<i64>,
        draft: &Draft,
    ) -> Result<Value> {
        self.app_content_save_as(context, campaign, expected_revision, draft, None)
    }

    /// [`Self::app_content_save`] carrying the verified human behind an
    /// owner save (CAD-1374). `human` is daemon-derived, never request
    /// text; it lands on the doc and its revision row in this transaction.
    pub fn app_content_save_as(
        &self,
        context: &str,
        campaign: &str,
        expected_revision: Option<i64>,
        draft: &Draft,
        human: Option<&Value>,
    ) -> Result<Value> {
        crate::proto::identifier(context, "context ID")?;
        crate::proto::identifier(campaign, "campaign ID")?;
        let blocks_text = serde_json::to_string(&draft.canonical_blocks())
            .map_err(|e| Error::internal(e.to_string()))?;
        self.write_tx(|tx| {
            let current: Option<i64> = tx
                .query_row(
                    "SELECT revision FROM app_content_docs WHERE context_id=? AND campaign_id=?",
                    params![context, campaign],
                    |r| r.get(0),
                )
                .optional()
                .map_err(|e| Error::internal(e.to_string()))?;
            let revision = match (current, expected_revision) {
                (None, None) => 1,
                (None, Some(_)) => {
                    return Err(Error::rejected(
                        "email content is unknown; save without an expected revision",
                    ));
                }
                (Some(_), None) => {
                    return Err(Error::rejected(
                        "email content already exists; name the observed revision",
                    ));
                }
                (Some(current), Some(expected)) => {
                    if current != expected {
                        return Err(Error::rejected("email content revision is stale"));
                    }
                    current
                        .checked_add(1)
                        .ok_or_else(|| Error::rejected("email content revision exhausted"))?
                }
            };
            let digest = content_digest(self.install(), context, campaign, revision, draft);
            if current.is_none() {
                tx.execute(
                    "INSERT INTO app_content_docs(context_id,campaign_id,revision,subject,preheader,blocks,content_digest,approval_revision,approval_digest,actor,created,updated,html,text_override,name) VALUES(?,?,?,?,?,?,?,NULL,NULL,'operator',?,?,?,?,?)",
                    params![context, campaign, revision, draft.subject, draft.preheader, blocks_text, digest, now(), now(), draft.html, draft.text, draft.name],
                )
                .map_err(|e| Error::internal(e.to_string()))?;
            } else {
                let changed = tx
                    .execute(
                        "UPDATE app_content_docs SET revision=?,subject=?,preheader=?,blocks=?,content_digest=?,approval_revision=NULL,approval_digest=NULL,actor='operator',updated=?,html=?,text_override=?,name=COALESCE(?,name) WHERE context_id=? AND campaign_id=? AND revision=?",
                        params![revision, draft.subject, draft.preheader, blocks_text, digest, now(), draft.html, draft.text, draft.name, context, campaign, current],
                    )
                    .map_err(|e| Error::internal(e.to_string()))?;
                if changed != 1 {
                    return Err(Error::rejected("email content revision is stale"));
                }
            }
            tx.execute(
                "INSERT INTO app_content_revisions(context_id,campaign_id,revision,subject,preheader,blocks,content_digest,actor,origin,proposal_id,at,html,text_override,human) VALUES(?,?,?,?,?,?,?,'operator','operator',NULL,?,?,?,?)",
                params![context, campaign, revision, draft.subject, draft.preheader, blocks_text, digest, now(), draft.html, draft.text, human.map(Value::to_string)],
            )
            .map_err(|e| Error::internal(e.to_string()))?;
            Ok(())
        })?;
        Ok(json!({"content": self.app_content_show(context, campaign)?["content"]}))
    }

    /// Create an assistant-attributed, unsent campaign draft. The
    /// campaign must be new; the write stores the connection-derived
    /// agent attribution and never creates an approval or send receipt.
    pub fn app_content_create_assistant(
        &self,
        context: &str,
        campaign: &str,
        actor: &str,
        operation_id: &str,
        draft: &Draft,
        segment_id: Option<&str>,
    ) -> Result<Value> {
        crate::proto::identifier(context, "context ID")?;
        crate::proto::identifier(campaign, "campaign ID")?;
        crate::proto::identifier(actor, "assistant identity")?;
        crate::proto::identifier(operation_id, "operation ID")?;
        if let Some(segment_id) = segment_id {
            crate::proto::identifier(segment_id, "segment ID")?;
        }
        let blocks_text = serde_json::to_string(&draft.canonical_blocks())
            .map_err(|e| Error::internal(e.to_string()))?;
        self.write_tx(|tx| {
            let existing: Option<String> = tx.query_row(
                "SELECT content_digest FROM app_content_docs WHERE context_id=? AND campaign_id=?",
                params![context,campaign], |row| row.get(0),
            ).optional().map_err(|e| Error::internal(e.to_string()))?;
            if existing.is_some() { return Err(Error::rejected("campaign already exists; assistant create is fresh-draft only")); }
            if let Some(segment_id) = segment_id {
                let exists: bool = tx.query_row(
                    "SELECT EXISTS(SELECT 1 FROM app_segments WHERE context_id=? AND id=?)",
                    params![context,segment_id], |row| row.get(0),
                ).map_err(|e| Error::internal(e.to_string()))?;
                if !exists { return Err(Error::rejected("segment is unavailable in this context")); }
            }
            let revision = 1;
            let digest = content_digest(self.install(), context, campaign, revision, draft);
            tx.execute(
                "INSERT INTO app_content_docs(context_id,campaign_id,revision,subject,preheader,blocks,content_digest,approval_revision,approval_digest,actor,created,updated,html,text_override,name,draft_segment_id) VALUES(?,?,?,?,?,?,?,NULL,NULL,?,?,?,?,?,?,?)",
                params![context,campaign,revision,draft.subject,draft.preheader,blocks_text,digest,actor,now(),now(),draft.html,draft.text,draft.name,segment_id],
            ).map_err(|e| Error::internal(e.to_string()))?;
            tx.execute(
                "INSERT INTO app_content_revisions(context_id,campaign_id,revision,subject,preheader,blocks,content_digest,actor,origin,proposal_id,at,html,text_override) VALUES(?,?,?,?,?,?,?,?,'proposal',?,?,?,?)",
                params![context,campaign,revision,draft.subject,draft.preheader,blocks_text,digest,actor,operation_id,now(),draft.html,draft.text],
            ).map_err(|e| Error::internal(e.to_string()))?;
            Ok(())
        })?;
        Ok(json!({"content":self.app_content_show(context,campaign)?["content"]}))
    }

    /// Clone saved content into a host-minted, initial-revision draft.
    /// Selection references are explicitly supplied by the operator UI
    /// because the content store has no canonical campaign-selection link;
    /// they are re-resolved in this context and never copy frozen recipients.
    pub fn app_content_clone(
        &self,
        context: &str,
        source_campaign: &str,
        options: &CloneOptions<'_>,
    ) -> Result<Value> {
        let CloneOptions {
            expected_revision,
            name,
            copy_audience,
            source_freeze_id,
            copy_sender,
            source_binding_id,
        } = *options;
        crate::proto::identifier(context, "context ID")?;
        crate::proto::identifier(source_campaign, "campaign ID")?;
        if expected_revision <= 0 {
            return Err(Error::rejected(
                "expected content revision must be positive",
            ));
        }
        if copy_audience != source_freeze_id.is_some() || copy_sender != source_binding_id.is_some()
        {
            return Err(Error::rejected("campaign clone selections are malformed"));
        }
        if name.trim() != name
            || name.chars().count() > NAME_CHARS
            || name.contains(['{', '}'])
            || reject_text(name, NAME_BYTES, false).is_err()
        {
            return Err(Error::rejected(
                "campaign name exceeds its supported shape or bounds",
            ));
        }
        if let Some(freeze) = source_freeze_id {
            crate::proto::identifier(freeze, "freeze ID")?;
        }
        if let Some(binding) = source_binding_id {
            crate::proto::identifier(binding, "sender binding ID")?;
            if binding == PREVIEW_BINDING_ID {
                return Err(Error::rejected("sender binding is unavailable for cloning"));
            }
        }

        let (target, audience, sender_binding_id) = self.write_tx(|tx| {
            let source = self.content_row(tx, context, source_campaign)?.ok_or_else(|| {
                Error::rejected("email content is unavailable for this installation and context")
            })?;
            if source.revision != expected_revision {
                return Err(Error::rejected("email content revision is stale"));
            }
            let audience = match source_freeze_id {
                None => None,
                Some(freeze) => {
                    let found: Option<(String, Option<String>)> = tx
                        .query_row(
                            "SELECT base,exclusion_list_id FROM app_audience_freezes WHERE context_id=? AND freeze_id=?",
                            params![context, freeze],
                            |row| Ok((row.get(0)?, row.get(1)?)),
                        )
                        .optional()
                        .map_err(|e| Error::internal(e.to_string()))?;
                    let (base, exclusion_list_id) = found.ok_or_else(|| {
                        Error::rejected("audience selection is unavailable for this installation and context")
                    })?;
                    let base: Value = serde_json::from_str(&base)
                        .map_err(|_| Error::rejected("audience selection is corrupt"))?;
                    crate::store::app_audiences::AudienceBase::parse(&base)
                        .map_err(|_| Error::rejected("audience selection is corrupt"))?;
                    Some(json!({"base": base, "exclusion_list_id": exclusion_list_id}))
                }
            };
            if let Some(binding) = source_binding_id {
                let found: bool = tx
                    .query_row(
                        "SELECT EXISTS(SELECT 1 FROM app_sender_bindings WHERE context_id=? AND binding_id=?)",
                        params![context, binding],
                        |row| row.get(0),
                    )
                    .map_err(|e| Error::internal(e.to_string()))?;
                if !found {
                    return Err(Error::rejected(
                        "sender binding is unavailable for this installation and context",
                    ));
                }
            }

            // The clone uses exactly the saved format and payload bytes;
            // source rows are host-sanitized and the original is untouched.
            let mut draft = if let Some(html) = source.html.as_deref() {
                Draft::parse_html(&source.subject, &source.preheader, html)?
            } else {
                let blocks = source.blocks.as_array().ok_or_else(|| {
                    Error::rejected("stored email content is unavailable")
                })?;
                Draft::parse(&source.subject, &source.preheader, blocks)?
            };
            if let Some(html) = source.html {
                draft.html = Some(html);
            }
            draft = draft.with_text(source.text.as_deref())?.with_name(Some(name))?;
            let target = format!("campaign-{}", uuid::Uuid::new_v4().simple());
            let blocks_text = serde_json::to_string(&draft.canonical_blocks())
                .map_err(|e| Error::internal(e.to_string()))?;
            let digest = content_digest(self.install(), context, &target, 1, &draft);
            tx.execute(
                "INSERT INTO app_content_docs(context_id,campaign_id,revision,subject,preheader,blocks,content_digest,approval_revision,approval_digest,actor,created,updated,html,text_override,name) VALUES(?,?,1,?,?,?,?,NULL,NULL,'operator',?,?,?, ?,?)",
                params![context, target, draft.subject, draft.preheader, blocks_text, digest, now(), now(), draft.html, draft.text, draft.name],
            )
            .map_err(|e| Error::internal(e.to_string()))?;
            tx.execute(
                "INSERT INTO app_content_revisions(context_id,campaign_id,revision,subject,preheader,blocks,content_digest,actor,origin,proposal_id,at,html,text_override) VALUES(?,?,1,?,?,?,?,'operator','operator',NULL,?,?,?)",
                params![context, target, draft.subject, draft.preheader, blocks_text, digest, now(), draft.html, draft.text],
            )
            .map_err(|e| Error::internal(e.to_string()))?;
            Ok((target, audience, source_binding_id.map(str::to_owned)))
        })?;
        let content = self.app_content_show(context, &target)?["content"].clone();
        Ok(json!({
            "content": content,
            "starter_selection": {
                "audience": audience,
                "sender_binding_id": sender_binding_id,
            }
        }))
    }

    pub fn app_content_show(&self, context: &str, campaign: &str) -> Result<Value> {
        let conn = self.conn();
        let row = self.content_row(&conn, context, campaign)?.ok_or_else(|| {
            Error::invalid(
                "app_content_missing",
                "email content is unavailable for this installation and context",
            )
        })?;
        Ok(json!({"content": self.content_doc_json(context, campaign, row)}))
    }

    pub fn app_content_list(&self, context: &str) -> Result<Value> {
        crate::proto::identifier(context, "context ID")?;
        let conn = self.conn();
        let mut stmt = conn
            .prepare("SELECT campaign_id FROM app_content_docs WHERE context_id=? ORDER BY campaign_id LIMIT ?")
            .map_err(|e| Error::internal(e.to_string()))?;
        let found = stmt
            .query_map(params![context, CONTENT_LIST_MAX as i64 + 1], |r| {
                r.get::<_, String>(0)
            })
            .map_err(|e| Error::internal(e.to_string()))?;
        let mut ids = Vec::new();
        for row in found {
            ids.push(row.map_err(|e| Error::internal(e.to_string()))?);
            if ids.len() > CONTENT_LIST_MAX {
                return Err(Error::internal("email content listing exceeds its bound"));
            }
        }
        drop(stmt);
        let mut docs = Vec::with_capacity(ids.len());
        for id in &ids {
            let row = self.content_row(&conn, context, id)?.ok_or_else(|| {
                Error::internal("email content listing diverged from stored rows")
            })?;
            docs.push(self.content_doc_json(context, id, row));
        }
        Ok(json!({"contents": docs}))
    }

    pub(super) fn draft_at(
        &self,
        conn: &impl super::StoreConn,
        context: &str,
        campaign: &str,
        revision: Option<i64>,
    ) -> Result<(i64, Draft, String)> {
        let row = self.content_row(conn, context, campaign)?.ok_or_else(|| {
            Error::rejected("email content is unavailable for this installation and context")
        })?;
        if let Some(wanted) = revision {
            if wanted != row.revision {
                // Immutable history: fetch the exact requested
                // revision; anything else is stale, not approximate.
                type Hist = (
                    String,
                    String,
                    String,
                    String,
                    Option<String>,
                    Option<String>,
                );
                let (subject, preheader, blocks, digest, html, text): Hist = conn
                    .query_row(
                        "SELECT subject,preheader,blocks,content_digest,html,text_override FROM app_content_revisions WHERE context_id=? AND campaign_id=? AND revision=?",
                        params![context, campaign, wanted],
                        |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?, r.get(5)?)),
                    )
                    .optional()
                    .map_err(|e| Error::internal(e.to_string()))?
                    .ok_or_else(|| Error::rejected("email content revision is unknown"))?;
                let raw: Value = serde_json::from_str(&blocks)
                    .map_err(|_| Error::rejected("email content revision is corrupt"))?;
                let items = raw
                    .as_array()
                    .ok_or_else(|| Error::rejected("email content revision is corrupt"))?;
                let mut parsed = Vec::with_capacity(items.len());
                for item in items {
                    parsed.push(
                        Block::parse(item)
                            .map_err(Error::from)
                            .map_err(|_: Error| {
                                Error::rejected("email content revision is corrupt")
                            })?,
                    );
                }
                let draft = Draft {
                    subject,
                    preheader,
                    blocks: parsed,
                    html,
                    text,
                    name: None,
                };
                return Ok((wanted, draft, digest));
            }
        }
        let raw_blocks = row
            .blocks
            .as_array()
            .ok_or_else(|| Error::rejected("email content is corrupt"))?;
        let mut parsed = Vec::with_capacity(raw_blocks.len());
        for item in raw_blocks {
            parsed.push(
                Block::parse(item)
                    .map_err(Error::from)
                    .map_err(|_: Error| Error::rejected("email content is corrupt"))?,
            );
        }
        Ok((
            row.revision,
            Draft {
                subject: row.subject,
                preheader: row.preheader,
                blocks: parsed,
                html: row.html,
                text: row.text,
                name: None,
            },
            row.digest,
        ))
    }

    /// Render deterministic sanitized HTML and plain text from one
    /// exact revision (current when unnamed), with sample
    /// personalization and sender material from the named binding
    /// (preview placeholders when unnamed). Every render is labelled
    /// `preview_only: true` / `send_ready: false` and is never
    /// send-ready output: saved bindings are unverified operator
    /// material, so naming one changes the bytes and the digest but
    /// never the readiness.
    pub fn app_content_render(
        &self,
        context: &str,
        campaign: &str,
        revision: Option<i64>,
        sample_first_name: Option<&str>,
        binding_id: Option<&str>,
    ) -> Result<Value> {
        if let Some(name) = sample_first_name {
            if !sample_name_valid(name) {
                return Err(Error::rejected(
                    "email sample name exceeds its supported shape or bounds",
                ));
            }
        }
        if let Some(wanted) = revision {
            if wanted <= 0 {
                return Err(Error::rejected("email content revision must be positive"));
            }
        }
        let conn = self.conn();
        let binding = self.resolve_binding(&conn, context, binding_id)?;
        let (resolved, draft, digest) = self.draft_at(&conn, context, campaign, revision)?;
        let html = render_html(&draft, sample_first_name, &binding.view);
        let text = render_text(&draft, sample_first_name, &binding.view);
        let render_digest = material_digest(&json!({
            "domain": "cadence-app-content-render-v1",
            "content_digest": digest,
            "binding_digest": binding.digest,
            "html": html,
            "text": text,
        }));
        let unsubscribe = unsubscribe_url(&binding.view);
        Ok(json!({
            "render": {
                "campaign_id": campaign,
                "install_id": self.install(),
                "context_id": context,
                "revision": resolved,
                "content_digest": digest,
                "sample_first_name": sample_first_name,
                "binding": {
                    "binding_id": binding.binding_id,
                    "revision": binding.revision,
                    "digest": binding.digest,
                    "preview_only": binding.preview_only,
                },
                "preview_only": binding.preview_only,
                "send_ready": false,
                "sender": {"name": binding.view.sender_name, "address": binding.view.sender_address},
                "unsubscribe_url": unsubscribe,
                "html": html,
                "text": text,
                "render_digest": render_digest,
            },
        }))
    }
}
