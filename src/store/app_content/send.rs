use super::*;
use rusqlite::{params, OptionalExtension};
use serde_json::Value;

impl RecordStore {
    /// Operator approval pins the exact current content revision and
    /// digest — content only. Audience freezes and sender bindings
    /// are named explicitly at send-preparation time and digest-bound
    /// there; rotating either changes the send digest while this
    /// approval stands. Any later save or apply clears the pin, so a
    /// stale approval never reads as current.
    pub fn app_content_approve(
        &self,
        context: &str,
        campaign: &str,
        expected_revision: i64,
    ) -> Result<Value> {
        if expected_revision <= 0 {
            return Err(Error::rejected(
                "expected content revision must be positive",
            ));
        }
        let conn = self.conn();
        let row = self.content_row(&conn, context, campaign)?.ok_or_else(|| {
            Error::rejected("email content is unavailable for this installation and context")
        })?;
        if row.revision != expected_revision {
            return Err(Error::rejected("email content revision is stale"));
        }
        let changed = conn
            .execute(
                "UPDATE app_content_docs SET approval_revision=?,approval_digest=?,updated=? WHERE context_id=? AND campaign_id=? AND revision=?",
                params![row.revision, row.digest, now(), context, campaign, row.revision],
            )
            .map_err(|e| Error::internal(e.to_string()))?;
        if changed != 1 {
            return Err(Error::rejected("email content revision is stale"));
        }
        drop(conn);
        self.app_content_show(context, campaign)
    }

    fn send_payload(&self, conn: &impl StoreConn, prep: &SendPrep) -> Result<Value> {
        let context = prep.context;
        let campaign = prep.campaign;
        let kind = prep.kind;
        let binding = prep.binding;
        let (revision, draft, digest) = self.draft_at(conn, context, campaign, None)?;
        let html = render_html(&draft, None, &binding.view);
        let text = render_text(&draft, None, &binding.view);
        let audience_digest = match prep.audience_freeze_id {
            None => Value::Null,
            Some(freeze) => {
                crate::proto::identifier(freeze, "freeze ID")?;
                let row: Option<(String, String)> = conn
                    .query_row(
                        "SELECT member_ids,digest FROM app_audience_freezes WHERE context_id=? AND freeze_id=?",
                        params![context, freeze],
                        |r| Ok((r.get(0)?, r.get(1)?)),
                    )
                    .optional()
                    .map_err(|e| Error::internal(e.to_string()))?;
                let (_, frozen) = row.ok_or_else(|| {
                    Error::rejected(
                        "audience freeze is unavailable for this installation and context",
                    )
                })?;
                Value::String(frozen)
            }
        };
        let unsubscribe = unsubscribe_url(&binding.view);
        // Test and final preparation share this exact shape and the
        // same renderer. The binding digest is frozen into the
        // payload: rotating the sender binding changes the send
        // digest while the content digest — and content approval —
        // stand independent. Substituting frozen bytes outside this
        // digest (a different sender, a real unsubscribe token) is a
        // different payload, never a silent edit. In this ticket every
        // payload is preview-only (`preview_only: true`,
        // `send_ready: false`): no verified binding exists yet.
        let payload = json!({
            "kind": kind,
            "campaign_id": campaign,
            "install_id": self.install(),
            "context_id": context,
            "content_revision": revision,
            "content_digest": digest,
            "audience_freeze_id": prep.audience_freeze_id,
            "audience_digest": audience_digest,
            "sender_binding": {
                "binding_id": binding.binding_id,
                "revision": binding.revision,
                "digest": binding.digest,
                "connection_id": binding.connection_id,
                "preview_only": binding.preview_only,
            },
            "preview_only": true,
            "send_ready": false,
            "sender": {"name": binding.view.sender_name, "address": binding.view.sender_address},
            "unsubscribe_url": unsubscribe,
            "headers": {
                "List-Unsubscribe": format!("<{unsubscribe}>"),
                "List-Unsubscribe-Post": "List-Unsubscribe=One-Click",
            },
            "to_email": prep.to_email,
            "html": html,
            "text": text,
            "payload_digest": material_digest(&json!({
                "domain": "cadence-app-content-send-v1",
                "kind": kind,
                "install_id": self.install(),
                "context_id": context,
                "campaign_id": campaign,
                "content_digest": digest,
                "audience_digest": audience_digest,
                "binding_digest": binding.digest,
                "to_email": prep.to_email,
                "html": html,
                "text": text,
            })),
        });
        Ok(payload)
    }

    /// Test-send preparation for one operator address: frozen content
    /// hash, same renderer as final send, sender material from the
    /// named binding (preview placeholders when unnamed, always
    /// labelled `preview_only: true`, never send-ready). No SMTP
    /// submission happens here (CAD-785/786 own delivery).
    pub fn app_content_test_prepare(
        &self,
        context: &str,
        campaign: &str,
        to_email: &str,
        binding_id: Option<&str>,
    ) -> Result<Value> {
        // Operator-typed recipients are never pasted HTML.
        if !strict_email(to_email) {
            return Err(Error::rejected(
                "email test recipient exceeds its supported shape or bounds",
            ));
        }
        let conn = self.conn();
        let binding = self.resolve_binding(&conn, context, binding_id)?;
        Ok(
            json!({"test_send": self.send_payload(&conn, &SendPrep { context, campaign, kind: "test", to_email: Some(to_email), audience_freeze_id: None, binding: &binding })?}),
        )
    }

    /// Verified test-send bytes for CAD-785: the exact current
    /// revision rendered through the same deterministic
    /// HTML/text renderer, but with the host-custodied verified
    /// sender — never the `.invalid` preview placeholders. The
    /// unsubscribe material stays the preview base: CAD-786 owns
    /// unsubscribe authority and per-recipient tokens, so the
    /// receipt labels it accordingly. No SMTP submission happens
    /// here; the CAD-785 daemon RPC performs it under the live
    /// installation/context link's authority.
    pub fn app_content_verified_test_bytes(
        &self,
        context: &str,
        campaign: &str,
        sender_name: &str,
        sender_address: &str,
    ) -> Result<Value> {
        let conn = self.conn();
        let (revision, draft, digest) = self.draft_at(&conn, context, campaign, None)?;
        let view = BindingView {
            sender_name: sender_name.to_string(),
            sender_address: sender_address.to_string(),
            unsubscribe_base: UNSUBSCRIBE_BASE.to_string(),
            unsubscribe_url: None,
        };
        let html = render_html(&draft, None, &view);
        let text = render_text(&draft, None, &view);
        let binding_digest = material_digest(&json!({
            "domain": "cadence-crm-smtp-sender-v1",
            "install_id": self.install(),
            "context_id": context,
            "sender_name": sender_name,
            "sender_address": sender_address,
        }));
        let payload_digest = material_digest(&json!({
            "domain": "cadence-app-content-send-v1",
            "kind": "test",
            "install_id": self.install(),
            "context_id": context,
            "campaign_id": campaign,
            "content_digest": digest,
            "audience_digest": Value::Null,
            "binding_digest": binding_digest,
            "to_email": Value::Null,
            "html": html,
            "text": text,
        }));
        Ok(json!({
            "subject": draft.subject,
            "content_revision": revision,
            "content_digest": digest,
            "binding_digest": binding_digest,
            "payload_digest": payload_digest,
            "html": html,
            "text": text,
            "unsubscribe_url": unsubscribe_url(&view),
        }))
    }

    /// Final-send preparation always refuses in this ticket: no
    /// verified sender binding exists yet. A named saved binding only
    /// proves the operator typed sender bytes — never a host-custodied
    /// CAD-785 connection, a verified sender, or CAD-786 unsubscribe
    /// authority — and domain syntax is not verification, so a
    /// real-looking address, an absent connection_id and a fictitious
    /// connection_id all refuse identically. Unknown bindings refuse
    /// as unavailable before this gate. CAD-785/786 supply the trusted
    /// evidence and the refusal lifts there. Still no SMTP submission.
    pub fn app_content_send_prepare(
        &self,
        context: &str,
        _campaign: &str,
        binding_id: &str,
        _audience_freeze_id: Option<&str>,
    ) -> Result<Value> {
        let conn = self.conn();
        let _binding = self.resolve_binding(&conn, context, Some(binding_id))?;
        Err(Error::rejected(
            "email final-send preparation moved to the operator `crm_send_prepare` verb — the approved bounded send path owns it",
        ))
    }

    /// Per-recipient bytes for the CAD-786 worker: the exact current
    /// revision rendered with the host-custodied verified sender,
    /// this recipient's first-name token and the real per-recipient
    /// unsubscribe URL. The caller proves approval separately
    /// (`app_content_approved`); this render still refuses if the
    /// revision/digest moved — a stale send renders nothing new.
    pub fn app_content_send_bytes(
        &self,
        context: &str,
        campaign: &str,
        sender_name: &str,
        sender_address: &str,
        first_name: Option<&str>,
        unsubscribe_url: &str,
    ) -> Result<Value> {
        let conn = self.conn();
        let (revision, draft, digest) = self.draft_at(&conn, context, campaign, None)?;
        let view = BindingView {
            sender_name: sender_name.to_string(),
            sender_address: sender_address.to_string(),
            unsubscribe_base: UNSUBSCRIBE_BASE.to_string(),
            unsubscribe_url: Some(unsubscribe_url.to_string()),
        };
        let html = render_html(&draft, first_name, &view);
        let text = render_text(&draft, first_name, &view);
        Ok(json!({
            "subject": personalize(&draft.subject, first_name),
            "content_revision": revision,
            "content_digest": digest,
            "html": html,
            "text": text,
            "unsubscribe_url": unsubscribe_url,
        }))
    }
}
