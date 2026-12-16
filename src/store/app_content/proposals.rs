use super::*;
use rusqlite::{params, OptionalExtension};
use serde_json::Value;

impl RecordStore {
    /// Record a bounded operator-submitted proposal draft. Inert: the
    /// draft does not change, approval does not change, nothing
    /// sends. Bound to the observed source revision; a proposal ID
    /// replays only behind identical bytes. Attribution is honestly
    /// `operator` with `origin: operator-direct`: the operator
    /// connection proves the operator submitted it, never that an
    /// assistant produced it. `assistant` attribution arrives only
    /// through `app_content_assistant_propose` (CAD-813), which the
    /// daemon gates on a live assigned chat turn with a server-verified
    /// App binding; receipt-shaped fields stay refused on this path.
    pub fn app_content_propose(
        &self,
        context: &str,
        campaign: &str,
        proposal_id: &str,
        draft: &Draft,
    ) -> Result<Value> {
        crate::proto::identifier(context, "context ID")?;
        crate::proto::identifier(campaign, "campaign ID")?;
        crate::proto::identifier(proposal_id, "proposal ID")?;
        let conn = self.conn();
        let source_revision = self
            .content_row(&conn, context, campaign)?
            .map(|row| row.revision)
            .unwrap_or(0);
        let digest = proposal_digest(self.install(), context, campaign, proposal_id, draft);
        let blocks_text = serde_json::to_string(&draft.canonical_blocks())
            .map_err(|e| Error::internal(e.to_string()))?;
        if let Some(stored) = conn
            .query_row(
                "SELECT campaign_id,source_revision,content_digest,actor,origin,receipt_message,receipt_agent,receipt_request FROM app_content_proposals WHERE context_id=? AND proposal_id=?",
                params![context, proposal_id],
                |r| {
                    Ok((
                        r.get::<_, String>(0)?,
                        r.get::<_, i64>(1)?,
                        r.get::<_, String>(2)?,
                        r.get::<_, String>(3)?,
                        r.get::<_, String>(4)?,
                        r.get::<_, Option<String>>(5)?,
                        r.get::<_, Option<String>>(6)?,
                        r.get::<_, Option<String>>(7)?,
                    ))
                },
            )
            .optional()
            .map_err(|e| Error::internal(e.to_string()))?
        {
            if stored.0 == campaign && stored.1 == source_revision && stored.2 == digest
                && stored.3 == "operator" && stored.4 == "operator-direct"
                && stored.5.is_none() && stored.6.is_none() && stored.7.is_none()
            {
                drop(conn);
                return self.app_content_proposal_show(context, proposal_id);
            }
            return Err(Error::rejected("email proposal ID is already used"));
        }
        conn.execute(
            "INSERT INTO app_content_proposals(context_id,proposal_id,campaign_id,source_revision,subject,preheader,blocks,content_digest,actor,origin,state,created,decided) VALUES(?,?,?,?,?,?,?,?,'operator','operator-direct','pending',?,NULL)",
            params![context, proposal_id, campaign, source_revision, draft.subject, draft.preheader, blocks_text, digest, now()],
        )
        .map_err(|e| Error::internal(e.to_string()))?;
        drop(conn);
        self.app_content_proposal_show(context, proposal_id)
    }

    fn proposal_row(
        &self,
        conn: &impl StoreConn,
        context: &str,
        proposal_id: &str,
    ) -> Result<ProposalRow> {
        crate::proto::identifier(context, "context ID")?;
        crate::proto::identifier(proposal_id, "proposal ID")?;
        conn.query_row(
            "SELECT campaign_id,source_revision,subject,preheader,blocks,content_digest,actor,origin,receipt_message,receipt_agent,receipt_request,state,created,decided FROM app_content_proposals WHERE context_id=? AND proposal_id=?",
            params![context, proposal_id],
            |r| {
                Ok(ProposalRow {
                    campaign: r.get(0)?,
                    source_revision: r.get(1)?,
                    subject: r.get(2)?,
                    preheader: r.get(3)?,
                    blocks: r.get(4)?,
                    digest: r.get(5)?,
                    actor: r.get(6)?,
                    origin: r.get(7)?,
                    receipt_message: r.get(8)?,
                    receipt_agent: r.get(9)?,
                    receipt_request: r.get(10)?,
                    state: r.get(11)?,
                    created: r.get(12)?,
                    decided: r.get(13)?,
                })
            },
        )
        .optional()
        .map_err(|e| Error::internal(e.to_string()))?
        .ok_or_else(|| {
            Error::rejected("email proposal is unavailable for this installation and context")
        })
    }

    pub fn app_content_proposal_show(&self, context: &str, proposal_id: &str) -> Result<Value> {
        let conn = self.conn();
        let row = self.proposal_row(&conn, context, proposal_id)?;
        let raw: Value = serde_json::from_str(&row.blocks).unwrap_or(Value::Null);
        let receipt = match (
            &row.receipt_message,
            &row.receipt_agent,
            &row.receipt_request,
        ) {
            (Some(message), Some(agent), Some(request)) => json!({
                "message_id": message,
                "agent": agent,
                "request_id": request,
                "install_id": self.install(),
                "context_id": context,
                "campaign_id": row.campaign,
                "source_revision": row.source_revision,
            }),
            _ => Value::Null,
        };
        Ok(json!({"proposal": {
            "proposal_id": proposal_id,
            "install_id": self.install(),
            "context_id": context,
            "campaign_id": row.campaign,
            "source_revision": row.source_revision,
            "subject": row.subject,
            "preheader": row.preheader,
            "blocks": raw,
            "content_digest": row.digest,
            "actor": row.actor,
            "origin": row.origin,
            "assistant_receipt": receipt,
            "state": row.state,
            "created": row.created,
            "decided": row.decided,
        }}))
    }

    /// CAD-1014: render a STORED proposal (the assistant's inert pending
    /// draft) through the exact same `render_html`/`render_text` the
    /// saved-content path uses — the operator's before-Apply preview.
    /// Pure read: no apply/save/approve/send, no doc write, no freeze.
    /// `send_ready:false`/`preview_only` always; the render carries the
    /// proposal id, its state and the source revision it was drafted
    /// against so the UI labels it as a proposal, never as live content.
    /// A proposal that is not `pending` refuses — only an unapplied draft
    /// has a preview to render.
    pub fn app_content_proposal_render(
        &self,
        context: &str,
        proposal_id: &str,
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
        let conn = self.conn();
        let row = self.proposal_row(&conn, context, proposal_id)?;
        if row.state != "pending" {
            return Err(Error::rejected(
                "only a pending proposal has a before-apply preview",
            ));
        }
        let raw: Value = serde_json::from_str(&row.blocks).unwrap_or(Value::Null);
        let blocks = raw
            .as_array()
            .cloned()
            .ok_or_else(|| Error::rejected("email proposal blocks are not an array"))?;
        let draft = Draft::parse(&row.subject, &row.preheader, &blocks)?;
        let binding = self.resolve_binding(&conn, context, binding_id)?;
        let html = render_html(&draft, sample_first_name, &binding.view);
        let text = render_text(&draft, sample_first_name, &binding.view);
        let render_digest = material_digest(&json!({
            "domain": "cadence-app-content-render-v1",
            "content_digest": row.digest,
            "binding_digest": binding.digest,
            "proposal_id": proposal_id,
            "html": html,
            "text": text,
        }));
        let unsubscribe = unsubscribe_url(&binding.view);
        Ok(json!({
            "render": {
                "proposal_id": proposal_id,
                "campaign_id": row.campaign,
                "install_id": self.install(),
                "context_id": context,
                "state": row.state,
                "source_revision": row.source_revision,
                "content_digest": row.digest,
                "sample_first_name": sample_first_name,
                "binding": {
                    "binding_id": binding.binding_id,
                    "revision": binding.revision,
                    "digest": binding.digest,
                    "preview_only": binding.preview_only,
                },
                "preview_only": true,
                "send_ready": false,
                "sender": {"name": binding.view.sender_name, "address": binding.view.sender_address},
                "unsubscribe_url": unsubscribe,
                "html": html,
                "text": text,
                "render_digest": render_digest,
            },
        }))
    }

    /// CAD-813: mint a one-time, host-stamped proposal request.
    /// The daemon proved the chat message carries the server-verified
    /// App binding for this installation and context before calling
    /// here, so the stamped campaign and source revision are host
    /// scope, never agent text: `source_revision` is the live draft
    /// revision read here (0 when no draft exists yet). Inert: no
    /// proposal, no draft change, no approval change. A request id
    /// replays only behind the identical stamped scope; the assistant
    /// redeems it exactly once across all proposal ids.
    pub fn app_content_proposal_request(
        &self,
        context: &str,
        campaign: &str,
        message: &str,
        request_id: &str,
    ) -> Result<Value> {
        crate::proto::identifier(context, "context ID")?;
        crate::proto::identifier(campaign, "campaign ID")?;
        crate::proto::identifier(request_id, "proposal request ID")?;
        if message.is_empty() || message.len() > 128 || message.chars().any(char::is_control) {
            return Err(Error::rejected("proposal message identity is malformed"));
        }
        let conn = self.conn();
        let source_revision = self
            .content_row(&conn, context, campaign)?
            .map(|row| row.revision)
            .unwrap_or(0);
        if let Some(stored) = conn
            .query_row(
                "SELECT campaign_id,source_revision,message_id,state,used_by FROM app_content_proposal_requests WHERE context_id=? AND request_id=?",
                params![context, request_id],
                |r| {
                    Ok(ProposalRequestRow {
                        campaign: r.get(0)?,
                        source_revision: r.get(1)?,
                        message: r.get(2)?,
                        state: r.get(3)?,
                        used_by: r.get(4)?,
                        created: 0.0,
                        decided: None,
                    })
                },
            )
            .optional()
            .map_err(|e| Error::internal(e.to_string()))?
        {
            if stored.campaign == campaign
                && stored.source_revision == source_revision
                && stored.message == message
            {
                drop(conn);
                return self.app_content_proposal_request_show(context, request_id);
            }
            return Err(Error::rejected("email proposal request ID is already used"));
        }
        conn.execute(
            "INSERT INTO app_content_proposal_requests(context_id,request_id,campaign_id,source_revision,message_id,state,used_by,created,decided) VALUES(?,?,?,?,?,'open',NULL,?,NULL)",
            params![context, request_id, campaign, source_revision, message, now()],
        )
        .map_err(|e| {
            if is_claim_conflict(&e) {
                Error::rejected("email proposal request ID is already used")
            } else {
                Error::internal(e.to_string())
            }
        })?;
        drop(conn);
        self.app_content_proposal_request_show(context, request_id)
    }

    fn proposal_request_row(
        &self,
        conn: &impl StoreConn,
        context: &str,
        request_id: &str,
    ) -> Result<ProposalRequestRow> {
        crate::proto::identifier(context, "context ID")?;
        crate::proto::identifier(request_id, "proposal request ID")?;
        conn.query_row(
            "SELECT campaign_id,source_revision,message_id,state,used_by,created,decided FROM app_content_proposal_requests WHERE context_id=? AND request_id=?",
            params![context, request_id],
            |r| {
                Ok(ProposalRequestRow {
                    campaign: r.get(0)?,
                    source_revision: r.get(1)?,
                    message: r.get(2)?,
                    state: r.get(3)?,
                    used_by: r.get(4)?,
                    created: r.get(5)?,
                    decided: r.get(6)?,
                })
            },
        )
        .optional()
        .map_err(|e| Error::internal(e.to_string()))?
        .ok_or_else(|| {
            Error::rejected("email proposal request is unknown for this installation and context")
        })
    }

    pub fn app_content_proposal_request_show(
        &self,
        context: &str,
        request_id: &str,
    ) -> Result<Value> {
        let conn = self.conn();
        let row = self.proposal_request_row(&conn, context, request_id)?;
        Ok(json!({"request": {
            "request_id": request_id,
            "install_id": self.install(),
            "context_id": context,
            "campaign_id": row.campaign,
            "source_revision": row.source_revision,
            "message_id": row.message,
            "state": row.state,
            "used_by": row.used_by,
            "created": row.created,
            "decided": row.decided,
        }}))
    }

    /// CAD-813: redeem a stamped proposal request for one bounded
    /// assistant-authored proposal draft. The daemon — never the
    /// caller — proved the turn (assigned agent, live token, endpoint
    /// session) and the App binding (installation, context) before
    /// calling here, so `agent` and `message` are daemon-resolved
    /// provenance, not request fields; campaign and source revision
    /// come from the stamped request alone, never agent text. Inert
    /// like the operator path: the draft does not change, approval
    /// does not change, nothing sends. The claim is atomic under an
    /// IMMEDIATE transaction: one chat message redeems one proposal
    /// across ALL proposal ids — a fresh id on the same message
    /// refuses as already claimed, a spent request refuses, and a
    /// request whose stamped source drifted behind the live draft
    /// refuses as stale. The identical redemption (same id, bytes
    /// and provenance) replays idempotently. Attribution is honestly
    /// `assistant` with `origin: assistant-receipt`. Content
    /// validation and renderer grammar are the shared CAD-782 path:
    /// the `Draft` arrived already parsed.
    pub fn app_content_assistant_propose(
        &self,
        context: &str,
        campaign: &str,
        proposal_id: &str,
        draft: &Draft,
        claim: &AssistantClaim<'_>,
    ) -> Result<Value> {
        let agent = claim.agent;
        let message = claim.message;
        let request_id = claim.request;
        crate::proto::identifier(context, "context ID")?;
        crate::proto::identifier(campaign, "campaign ID")?;
        crate::proto::identifier(proposal_id, "proposal ID")?;
        // Daemon-resolved provenance, never caller authority: the
        // agent alias follows the agent grammar
        // (`[A-Za-z0-9._-]`, 1-80), the message id and request id are
        // bounded text — the daemon proved all three against its
        // store before calling here, so an unknown triple refuses on
        // lookup.
        if agent.is_empty()
            || agent.len() > 80
            || !agent
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_'))
        {
            return Err(Error::rejected("proposal agent identity is malformed"));
        }
        if message.is_empty() || message.len() > 128 || message.chars().any(char::is_control) {
            return Err(Error::rejected("proposal message identity is malformed"));
        }
        crate::proto::identifier(request_id, "proposal request ID")?;
        let digest = proposal_digest(self.install(), context, campaign, proposal_id, draft);
        let blocks_text = serde_json::to_string(&draft.canonical_blocks())
            .map_err(|e| Error::internal(e.to_string()))?;
        // `write_tx` holds `BEGIN IMMEDIATE` across the whole redeem:
        // concurrent redeemers of one message serialize on the write
        // lock; the losers meet the spent request, the per-message
        // claim or the UNIQUE backstop below.
        self.write_tx(|tx| {
            let source_revision = tx
                .query_opt(
                    "SELECT revision FROM app_content_docs WHERE context_id=? AND campaign_id=?",
                    params![context, campaign],
                    |r| r.get::<_, i64>(0),
                )
                .map_err(|e| Error::internal(e.to_string()))?
                .unwrap_or(0);
        // The stamped request decides scope: unknown requests,
        // requests for another message or campaign, spent requests
        // and requests whose stamped source drifted behind the live
        // draft all refuse — agent text never widens them.
            let stamped: ProposalRequestRow = tx
                .query_opt(
                    "SELECT campaign_id,source_revision,message_id,state,used_by,created,decided FROM app_content_proposal_requests WHERE context_id=? AND request_id=?",
                    params![context, request_id],
                    |r| {
                        Ok(ProposalRequestRow {
                            campaign: r.get(0)?,
                            source_revision: r.get(1)?,
                            message: r.get(2)?,
                            state: r.get(3)?,
                            used_by: r.get(4)?,
                            created: r.get(5)?,
                            decided: r.get(6)?,
                        })
                    },
                )
                .map_err(|e| Error::internal(e.to_string()))?
                .ok_or_else(|| {
                    Error::rejected(
                        "email proposal request is unknown for this installation and context",
                    )
                })?;
        if stamped.message != message {
            return Err(Error::rejected(
                "email proposal request was stamped for another chat message",
            ));
        }
        if stamped.campaign != campaign {
            return Err(Error::rejected(
                "email proposal does not match its stamped campaign",
            ));
        }
        if stamped.source_revision != source_revision {
            return Err(Error::rejected("email proposal source revision is stale"));
        }
        // Same id, identical bytes and provenance: idempotent replay
        // — checked before the spent gate so a retried redemption
        // reads back instead of refusing.
        // Same id otherwise: already used. A row under another id on
        // this message: the one claim is spent.
        #[allow(clippy::type_complexity)]
        let existing: Option<(
            String,
            i64,
            String,
            String,
            String,
            Option<String>,
            Option<String>,
            Option<String>,
            )> = tx
                .query_opt(
                    "SELECT campaign_id,source_revision,content_digest,actor,origin,receipt_message,receipt_agent,receipt_request FROM app_content_proposals WHERE context_id=? AND proposal_id=?",
                    params![context, proposal_id],
                    |r| {
                        Ok((
                            r.get(0)?,
                            r.get(1)?,
                            r.get(2)?,
                            r.get(3)?,
                            r.get(4)?,
                            r.get(5)?,
                            r.get(6)?,
                            r.get(7)?,
                        ))
                    },
                )
                .map_err(|e| Error::internal(e.to_string()))?;
            if let Some(stored) = existing {
                if stored.0 == campaign
                    && stored.1 == source_revision
                    && stored.2 == digest
                    && stored.3 == "assistant"
                    && stored.4 == "assistant-receipt"
                    && stored.5.as_deref() == Some(message)
                    && stored.6.as_deref() == Some(agent)
                    && stored.7.as_deref() == Some(request_id)
                {
                    // Idempotent replay: commit (empty) then re-read.
                    return Ok(true);
                }
                return Err(Error::rejected("email proposal ID is already used"));
            }
            let claimed: Option<String> = tx
                .query_opt(
                    "SELECT proposal_id FROM app_content_proposals WHERE context_id=? AND receipt_message=?",
                    params![context, message],
                    |r| r.get(0),
                )
                .map_err(|e| Error::internal(e.to_string()))?;
            if claimed.is_some() {
                return Err(Error::rejected("email proposal message is already claimed"));
            }
            let spent = tx
                .execute(
                    "UPDATE app_content_proposal_requests SET state='used',used_by=?,decided=? WHERE context_id=? AND request_id=? AND state='open'",
                    params![proposal_id, now(), context, request_id],
                )
                .map_err(|e| Error::internal(e.to_string()))?;
            if spent != 1 {
                return Err(Error::rejected("email proposal request is already claimed"));
            }
            if let Err(error) = tx.execute(
                "INSERT INTO app_content_proposals(context_id,proposal_id,campaign_id,source_revision,subject,preheader,blocks,content_digest,actor,origin,receipt_message,receipt_agent,receipt_request,state,created,decided) VALUES(?,?,?,?,?,?,?,?,'assistant','assistant-receipt',?,?,?,'pending',?,NULL)",
                params![context, proposal_id, campaign, source_revision, draft.subject, draft.preheader, blocks_text, digest, message, agent, request_id, now()],
            ) {
                if is_claim_conflict(&error) {
                    return Err(Error::rejected(
                        "email proposal message is already claimed",
                    ));
                }
                return Err(Error::internal(error.to_string()));
            }
            Ok(false)
        })?;
        self.app_content_proposal_show(context, proposal_id)
    }

    /// CAD-1014(b) composer-free scoped-chat draft: an assigned agent
    /// turn drafts a campaign email with NO manual mint. The host
    /// derives `source_revision` from the LIVE doc (0 when the campaign
    /// has none — a first draft), stamps `receipt_request` with the
    /// message id itself (the verified turn IS the request — there is
    /// no operator-minted request row to redeem), and claims the
    /// message via the `app_content_proposal_claim` unique index so one
    /// turn produces one draft. The proposal stays `pending` /
    /// `assistant-receipt` — never edits content, approves or sends;
    /// Apply/Discard are still the operator's. `request_id` in the
    /// provenance is the message id, honest because no mint exists.
    pub fn app_content_assistant_draft(
        &self,
        context: &str,
        campaign: &str,
        proposal_id: &str,
        draft: &Draft,
        agent: &str,
        message: &str,
    ) -> Result<Value> {
        crate::proto::identifier(context, "context ID")?;
        crate::proto::identifier(campaign, "campaign ID")?;
        crate::proto::identifier(proposal_id, "proposal ID")?;
        if agent.is_empty()
            || agent.len() > 80
            || !agent
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_'))
        {
            return Err(Error::rejected("draft agent identity is malformed"));
        }
        if message.is_empty() || message.len() > 128 || message.chars().any(char::is_control) {
            return Err(Error::rejected("draft message identity is malformed"));
        }
        let digest = proposal_digest(self.install(), context, campaign, proposal_id, draft);
        let blocks_text = serde_json::to_string(&draft.canonical_blocks())
            .map_err(|e| Error::internal(e.to_string()))?;
        let conn = self.conn();
        let tx =
            rusqlite::Transaction::new_unchecked(&conn, rusqlite::TransactionBehavior::Immediate)
                .map_err(|e| Error::internal(e.to_string()))?;
        // Host-derived source: the live draft revision, or 0 for a
        // first draft — never agent text.
        let source_revision = tx
            .query_row(
                "SELECT revision FROM app_content_docs WHERE context_id=? AND campaign_id=?",
                params![context, campaign],
                |r| r.get::<_, i64>(0),
            )
            .optional()
            .map_err(|e| Error::internal(e.to_string()))?
            .unwrap_or(0);
        // Idempotent replay of the same proposal id on the same
        // message+agent+identical bytes returns the stored proposal.
        let existing: Option<PriorDraft> = tx
            .query_row(
                "SELECT campaign_id,source_revision,content_digest,receipt_message,receipt_agent FROM app_content_proposals WHERE context_id=? AND proposal_id=?",
                params![context, proposal_id],
                |r| {
                    Ok(PriorDraft {
                        campaign_id: r.get(0)?,
                        source_revision: r.get(1)?,
                        content_digest: r.get(2)?,
                        receipt_message: r.get(3)?,
                        receipt_agent: r.get(4)?,
                    })
                },
            )
            .optional()
            .map_err(|e| Error::internal(e.to_string()))?;
        if let Some(stored) = existing {
            if stored.campaign_id == campaign
                && stored.source_revision == source_revision
                && stored.content_digest == digest
                && stored.receipt_message.as_deref() == Some(message)
                && stored.receipt_agent.as_deref() == Some(agent)
            {
                drop(tx);
                drop(conn);
                return self.app_content_proposal_show(context, proposal_id);
            }
            return Err(Error::rejected("email draft proposal ID is already used"));
        }
        // One turn = one draft: the unique claim index on
        // receipt_message refuses a second proposal for this message.
        if let Err(error) = tx.execute(
            "INSERT INTO app_content_proposals(context_id,proposal_id,campaign_id,source_revision,subject,preheader,blocks,content_digest,actor,origin,receipt_message,receipt_agent,receipt_request,state,created,decided) VALUES(?,?,?,?,?,?,?,?,'assistant','assistant-receipt',?,?,?,'pending',?,NULL)",
            params![context, proposal_id, campaign, source_revision, draft.subject, draft.preheader, blocks_text, digest, message, agent, message, now()],
        ) {
            if is_claim_conflict(&error) {
                return Err(Error::rejected(
                    "this scoped chat message already produced a draft",
                ));
            }
            return Err(Error::internal(error.to_string()));
        }
        tx.commit().map_err(|e| Error::internal(e.to_string()))?;
        drop(conn);
        self.app_content_proposal_show(context, proposal_id)
    }

    pub fn app_content_proposal_list(
        &self,
        context: &str,
        campaign: Option<&str>,
    ) -> Result<Value> {
        crate::proto::identifier(context, "context ID")?;
        if let Some(id) = campaign {
            crate::proto::identifier(id, "campaign ID")?;
        }
        let conn = self.conn();
        let mut stmt = conn
            .prepare("SELECT proposal_id FROM app_content_proposals WHERE context_id=? AND (? IS NULL OR campaign_id=?) ORDER BY proposal_id LIMIT ?")
            .map_err(|e| Error::internal(e.to_string()))?;
        let found = stmt
            .query_map(
                params![context, campaign, campaign, CONTENT_LIST_MAX as i64 + 1],
                |r| r.get::<_, String>(0),
            )
            .map_err(|e| Error::internal(e.to_string()))?;
        let mut ids = Vec::new();
        for row in found {
            ids.push(row.map_err(|e| Error::internal(e.to_string()))?);
            if ids.len() > CONTENT_LIST_MAX {
                return Err(Error::internal("email proposal listing exceeds its bound"));
            }
        }
        drop(stmt);
        drop(conn);
        let mut proposals = Vec::with_capacity(ids.len());
        for id in &ids {
            proposals.push(self.app_content_proposal_show(context, id)?["proposal"].clone());
        }
        Ok(json!({"proposals": proposals}))
    }

    /// Explicit operator Apply: a pending proposal becomes a new
    /// attributed revision (CAS against the current draft), the
    /// proposal marks applied, and any earlier approval is
    /// invalidated. A proposal whose source revision drifted behind
    /// the current draft is refused as stale — the operator
    /// re-reviews instead of silently merging.
    pub fn app_content_proposal_apply(
        &self,
        context: &str,
        proposal_id: &str,
        expected_revision: Option<i64>,
    ) -> Result<Value> {
        crate::proto::identifier(context, "context ID")?;
        crate::proto::identifier(proposal_id, "proposal ID")?;
        let conn = self.conn();
        let proposal = self.proposal_row(&conn, context, proposal_id)?;
        if proposal.state != "pending" {
            return Err(Error::rejected("email proposal is already decided"));
        }
        let raw: Value = serde_json::from_str(&proposal.blocks)
            .map_err(|_| Error::rejected("email proposal is corrupt"))?;
        let items = raw
            .as_array()
            .ok_or_else(|| Error::rejected("email proposal is corrupt"))?;
        let mut blocks = Vec::with_capacity(items.len());
        for item in items {
            blocks.push(
                Block::parse(item)
                    .map_err(Error::from)
                    .map_err(|_: Error| Error::rejected("email proposal is corrupt"))?,
            );
        }
        let draft = Draft {
            subject: proposal.subject.clone(),
            preheader: proposal.preheader.clone(),
            blocks,
            html: None,
            text: None,
            name: None,
        };
        // `write_tx` holds `BEGIN IMMEDIATE` across the revision check
        // + writes, so a racing apply blocks on the write lock first.
        // `conn` (the read guard) must be released before it re-locks
        // the same mutex.
        drop(conn);
        self.write_tx(|tx| {
        let current: Option<i64> = tx
            .query_opt(
                "SELECT revision FROM app_content_docs WHERE context_id=? AND campaign_id=?",
                params![context, proposal.campaign],
                |r| r.get(0),
            )
            .map_err(|e| Error::internal(e.to_string()))?;
        match current {
            None if proposal.source_revision != 0 => {
                return Err(Error::rejected("email proposal source revision is stale"));
            }
            Some(current) if current != proposal.source_revision => {
                return Err(Error::rejected("email proposal source revision is stale"));
            }
            _ => {}
        }
        match (current, expected_revision) {
            (Some(current), Some(expected)) if current != expected => {
                return Err(Error::rejected("email content revision is stale"));
            }
            (None, Some(_)) => {
                return Err(Error::rejected(
                    "email content is unknown; apply without an expected revision",
                ));
            }
            _ => {}
        }
        let revision = current.unwrap_or(0) + 1;
        let content_digest = content_digest(
            self.install(),
            context,
            &proposal.campaign,
            revision,
            &draft,
        );
        let stored = serde_json::to_string(&draft.canonical_blocks())
            .map_err(|e| Error::internal(e.to_string()))?;
        if current.is_none() {
            tx.execute(
                "INSERT INTO app_content_docs(context_id,campaign_id,revision,subject,preheader,blocks,content_digest,approval_revision,approval_digest,actor,created,updated) VALUES(?,?,?,?,?,?,?,NULL,NULL,'operator',?,?)",
                params![context, proposal.campaign, revision, draft.subject, draft.preheader, stored, content_digest, now(), now()],
            )
            .map_err(|e| Error::internal(e.to_string()))?;
        } else {
            let changed = tx
                .execute(
                    "UPDATE app_content_docs SET revision=?,subject=?,preheader=?,blocks=?,content_digest=?,approval_revision=NULL,approval_digest=NULL,actor='operator',updated=?,html=NULL,text_override=NULL WHERE context_id=? AND campaign_id=? AND revision=?",
                    params![revision, draft.subject, draft.preheader, stored, content_digest, now(), context, proposal.campaign, current],
                )
                .map_err(|e| Error::internal(e.to_string()))?;
            if changed != 1 {
                return Err(Error::rejected("email content revision is stale"));
            }
        }
        tx.execute(
            "INSERT INTO app_content_revisions(context_id,campaign_id,revision,subject,preheader,blocks,content_digest,actor,origin,proposal_id,at) VALUES(?,?,?,?,?,?,?,'operator','proposal',?,?)",
            params![context, proposal.campaign, revision, draft.subject, draft.preheader, stored, content_digest, proposal_id, now()],
        )
        .map_err(|e| Error::internal(e.to_string()))?;
        let decided = tx
            .execute(
                "UPDATE app_content_proposals SET state='applied',decided=? WHERE context_id=? AND proposal_id=? AND state='pending'",
                params![now(), context, proposal_id],
            )
            .map_err(|e| Error::internal(e.to_string()))?;
        if decided != 1 {
            return Err(Error::rejected("email proposal is already decided"));
        }
        Ok(())
        })?;
        Ok(json!({"content": self.app_content_show(context, &proposal.campaign)?["content"]}))
    }

    /// Explicit operator Discard: the proposal marks discarded and
    /// the draft does not change — verified by comparing the content
    /// digest before and after in tests.
    pub fn app_content_proposal_discard(&self, context: &str, proposal_id: &str) -> Result<Value> {
        crate::proto::identifier(context, "context ID")?;
        crate::proto::identifier(proposal_id, "proposal ID")?;
        let conn = self.conn();
        let changed = conn
            .execute(
                "UPDATE app_content_proposals SET state='discarded',decided=? WHERE context_id=? AND proposal_id=? AND state='pending'",
                params![now(), context, proposal_id],
            )
            .map_err(|e| Error::internal(e.to_string()))?;
        if changed != 1 {
            // Unknown IDs and already-decided proposals share one
            // refusal: neither admits whether the ID exists.
            return Err(Error::rejected("email proposal cannot be discarded"));
        }
        drop(conn);
        self.app_content_proposal_show(context, proposal_id)
    }
}
