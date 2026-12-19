use super::*;

impl Shared {
    pub(in crate::daemon) fn rpc_app_screen_service_call(
        self: &Arc<Self>,
        params: &Value,
        peer_pid: u32,
    ) -> Result<Value> {
        self.operator_connection("app screen service call", params, peer_pid)
            .map_err(|error| {
                screen_authority_error(error, "screen service requires operator connection")
            })?;
        let request: CallRequest = serde_json::from_value(params.clone())
            .map_err(|_| Error::rejected("unsupported screen service request"))?;
        bounded(request.operation, &request.args)?;
        let args = call_args(request.operation, &request.args)?;
        let proof = self.screen_service_proof(
            &request.action_token,
            &request.token,
            &request.key,
            &request.origin,
            request.operation,
        )?;
        let _csv = self.screen_csv_claim(&proof)?;
        response(self.screen_service_execute(&proof, args, peer_pid)?)
    }

    fn screen_slot_facts(&self, proof: &ScreenServiceProof, args: &Value) -> Result<Value> {
        let install = &proof.context.install_id;
        let context = proof
            .context
            .context_id
            .as_deref()
            .ok_or_else(|| Error::rejected("missing screen context"))?;
        self.screen_service_scope(install, context, true, Some(proof), || {
            self.screen_slot_facts_locked(proof, args)
        })
    }

    pub(super) fn screen_slot_facts_locked(
        &self,
        proof: &ScreenServiceProof,
        args: &Value,
    ) -> Result<Value> {
        let install = &proof.context.install_id;
        let context = proof
            .context
            .context_id
            .as_deref()
            .ok_or_else(|| Error::rejected("missing screen context"))?;
        let records = crate::store::app_records::RecordStore::open(&self.state_dir, install)?;
        match proof.operation {
            ScreenOperation::ContentApprove => {
                let shown =
                    records.app_content_show(context, required_str(args, "campaign_id")?)?;
                if shown["content"]["revision"] != args["expected_revision"] {
                    return Err(Error::rejected(
                        "content revision changed before confirmation",
                    ));
                }
                Ok(shown)
            }
            ScreenOperation::RecordsCsvImport | ScreenOperation::RecordsCsvConfirm => {
                let preview = records.app_record_csv_preview(
                    context,
                    &super::super::app_records_rpc::csv_text(args)?,
                )?;
                if preview["preview_token"] != args["preview_token"] {
                    return Err(Error::rejected("CSV preview changed before confirmation"));
                }
                super::super::app_records_rpc::csv_decisions(args)?;
                Ok(preview)
            }
            ScreenOperation::WorksReview | ScreenOperation::WorksExport => {
                // CAD-1662: the confirmation facts are the doc's current
                // revision and state, re-read here under the scope lock.
                let id = required_str(args, "id")?;
                let shown = records.app_works_get(context, id)?;
                if shown["revision"] != args["revision"] {
                    return Err(Error::conflict_coded(
                        "facts_changed",
                        "works revision changed before confirmation",
                    ));
                }
                Ok(shown)
            }
            ScreenOperation::SendsApprove | ScreenOperation::SendsResolve => {
                let id = required_str(args, "send_id")?;
                let send = records
                    .app_campaign_send(context, id)?
                    .ok_or_else(|| Error::rejected("send is unavailable in this scope"))?;
                if proof.operation == ScreenOperation::SendsResolve {
                    let customer = required_str(args, "customer_id")?;
                    let row = records
                        .app_campaign_delivery(context, id, customer)?
                        .ok_or_else(|| Error::rejected("delivery is unavailable in this scope"))?;
                    if row.state != "uncertain" {
                        return Err(Error::rejected("only uncertain deliveries can be resolved"));
                    }
                    return Ok(
                        json!({"send_id": id, "customer_id": customer, "state": row.state,
                        "email": crate::store::app_sends::masked_email(&row.email), "send_digest": send.send_digest}),
                    );
                }
                if send.state != "prepared" {
                    return Err(Error::rejected("send is not awaiting approval"));
                }
                let content = records.app_content_approved(context, &send.campaign_id)?;
                Ok(
                    json!({"send_id": id, "state": send.state, "send_digest": send.send_digest,
                    "campaign_id": send.campaign_id, "content_revision": content.0, "content_digest": content.1,
                    "audience": records.app_audience_show(context, &send.audience_freeze_id)?,
                    "binding": self.screen_smtp_facts_locked(proof)?,
                    "unsubscribe_origin": self.crm_send_origin()?}),
                )
            }
            ScreenOperation::SmtpBind
            | ScreenOperation::SmtpRebind
            | ScreenOperation::SmtpRevoke
            | ScreenOperation::SmtpManage => {
                let mut facts = self.screen_smtp_facts_locked(proof)?;
                if matches!(
                    proof.operation,
                    ScreenOperation::SmtpBind | ScreenOperation::SmtpRebind
                ) {
                    let mut choices = Vec::new();
                    for row in self.connection_list_locked()? {
                        if let Some(id) = row["id"].as_str() {
                            if let Ok(rev) = self.crm_sender_revision(id) {
                                if let Ok((_, projection)) = self.crm_smtp_authority(id, rev) {
                                    choices.push(json!({"connection_id": id, "auth_revision": rev, "sender": projection.to_json()}));
                                }
                            }
                        }
                    }
                    facts["connections"] = json!(choices);
                }
                Ok(facts)
            }
            ScreenOperation::SmtpTestSend => Ok(json!({
                "content": records.app_content_show(context, required_str(args, "campaign_id")?)?,
                "binding": self.screen_smtp_facts_locked(proof)?,
            })),
            ScreenOperation::ChatCampaignOpen | ScreenOperation::ChatCampaignBrief => {
                let shown =
                    records.app_content_show(context, required_str(args, "campaign_id")?)?;
                if proof.operation == ScreenOperation::ChatCampaignBrief {
                    let brief = required_str(args, "brief")?;
                    if brief.trim().is_empty() || brief.len() > 12_000 {
                        return Err(Error::rejected("campaign brief exceeds its bound"));
                    }
                    Ok(json!({"content": shown, "brief": brief, "effect": "assistant-message"}))
                } else {
                    Ok(json!({"content": shown}))
                }
            }
            ScreenOperation::WhatsappReplySend => self.whatsapp_reply_facts(install, context, args),
            ScreenOperation::WhatsappTemplateSend => {
                self.whatsapp_template_facts(install, context, args)
            }
            ScreenOperation::WhatsappBroadcastTestSend => {
                self.whatsapp_test_facts(install, context, args)
            }
            ScreenOperation::WhatsappBroadcastSend => {
                self.whatsapp_broadcast_facts(install, context, args)
            }
            ScreenOperation::WhatsappBroadcastStop => self.whatsapp_stop_facts(args),
            ScreenOperation::WhatsappHandoffRelease => self.whatsapp_release_facts(args),
            ScreenOperation::ChatWhatsappBrief => self.whatsapp_brief_facts(args),
            ScreenOperation::OriginManage => Ok(json!({"scope": "daemon-global",
                "unsubscribe_origin": self.store.crm_setting("unsubscribe_origin")?.or_else(|| self.messaging.unsubscribe_origin.clone())})),
            _ => Err(Error::rejected(
                "screen SLOT has no implemented authoritative card",
            )),
        }
    }

    fn screen_smtp_facts_locked(&self, proof: &ScreenServiceProof) -> Result<Value> {
        let Some(link) = self
            .store
            .crm_smtp_link(proof.install(), proof.context()?)?
        else {
            return Ok(json!({"binding": null}));
        };
        Ok(
            json!({"binding": {"connection_id": link.connection_id, "auth_revision": link.auth_revision,
            "link_revision": link.link_revision, "state": link.state, "digest": link.digest}}),
        )
    }

    fn screen_confirmation_args(
        &self,
        proof: &mut ScreenServiceProof,
        args: &mut Value,
        confirmation: Confirmation,
    ) -> Result<()> {
        use ScreenOperation::*;
        match (proof.operation, confirmation) {
            (
                RecordsCsvConfirm | ContentApprove | SendsApprove | SmtpRevoke | SmtpManage
                | ChatCampaignOpen,
                Confirmation::Tap(tap),
            ) if tap.confirmed => {}
            // CAD-1562: the tap approves the host-computed digest of the
            // prepared reply the card drew; the frame never supplies it.
            (WhatsappReplySend, Confirmation::Tap(tap)) if tap.confirmed => {
                let facts = &proof
                    .confirmed
                    .as_ref()
                    .ok_or_else(|| Error::rejected("confirmation missing"))?
                    .1;
                *args = json!({"effect_id": facts["effect_id"], "digest": facts["digest"]});
            }
            // CAD-1590: each send tap approves the host-drawn card's own
            // effect and digest; the stop tap the card's broadcast.
            (
                WhatsappTemplateSend | WhatsappBroadcastTestSend | WhatsappBroadcastSend,
                Confirmation::Tap(tap),
            ) if tap.confirmed => {
                let facts = &proof
                    .confirmed
                    .as_ref()
                    .ok_or_else(|| Error::rejected("confirmation missing"))?
                    .1;
                *args = json!({"effect_id": facts["effect_id"], "digest": facts["digest"]});
            }
            (WhatsappBroadcastStop, Confirmation::Tap(tap)) if tap.confirmed => {
                let facts = &proof
                    .confirmed
                    .as_ref()
                    .ok_or_else(|| Error::rejected("confirmation missing"))?
                    .1;
                *args = json!({"broadcast_id": facts["broadcast_id"]});
            }
            // CAD-1651: the release tap confirms the card's own conversation.
            (WhatsappHandoffRelease, Confirmation::Tap(tap)) if tap.confirmed => {
                let facts = &proof
                    .confirmed
                    .as_ref()
                    .ok_or_else(|| Error::rejected("confirmation missing"))?
                    .1;
                *args = json!({"conversation_id": facts["conversation_id"]});
            }
            // CAD-1662: a review or export tap confirms the facts re-read at
            // execution (doc id and revision); the frame supplies neither.
            (WorksReview, Confirmation::WorksChoice(input))
                if input.confirmed && matches!(input.choice.as_str(), "approve" | "changes") =>
            {
                // CAD-1662: the reviewer's decision is bound to the doc
                // revision the host re-proved; the frame never supplies it.
                let facts = &proof
                    .confirmed
                    .as_ref()
                    .ok_or_else(|| Error::rejected("confirmation missing"))?
                    .1;
                *args = json!({"id": facts["id"], "revision": facts["revision"],
                    "decision": input.choice, "note": input.note});
            }
            (WorksExport, Confirmation::WorksChoice(input))
                if input.confirmed
                    && !input.choice.trim().is_empty()
                    && input.choice.len() <= 40 =>
            {
                let facts = &proof
                    .confirmed
                    .as_ref()
                    .ok_or_else(|| Error::rejected("confirmation missing"))?
                    .1;
                *args = json!({"id": facts["id"], "revision": facts["revision"], "format": input.choice});
            }
            (ChatCampaignBrief, Confirmation::Brief(input))
                if input.confirmed && args["brief"].as_str() == Some(input.brief.as_str()) => {}
            // CAD-1636: the tap confirms the guidance exactly as the card drew it.
            (ChatWhatsappBrief, Confirmation::Brief(input))
                if input.confirmed && args["guidance"].as_str() == Some(input.brief.as_str()) => {}
            (RecordsCsvImport, Confirmation::Csv(input)) if input.confirmed => {
                let held = self
                    .app_screen
                    .screen_service_confirmations
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .remove(&input.csv_confirm_token)
                    .ok_or_else(|| Error::rejected("CSV confirmation is spent or unknown"))?;
                let mut normalized = args.clone();
                normalized["decisions"] =
                    args.get("decisions").cloned().unwrap_or_else(|| json!([]));
                if held.issued.elapsed() >= CONFIRM_TTL
                    || held.proof.operation != RecordsCsvConfirm
                    || held.proof.action_token != proof.action_token
                    || held.proof.context.mount != proof.context.mount
                    || held.proof.context.session != proof.context.session
                    || held.args != normalized
                {
                    return Err(Error::rejected(
                        "CSV confirmation does not belong to this mounted plan",
                    ));
                }
                let digest =
                    crate::store::app_records::csv_decisions_digest(&normalized["decisions"])?;
                proof.csv_confirmation = Some((input.csv_confirm_token, digest));
            }
            (SmtpTestSend, Confirmation::Recipient(input)) if input.confirmed => {
                args["to_email"] = json!(input.to_email);
            }
            (SmtpBind | SmtpRebind, Confirmation::Connection(input)) if input.confirmed => {
                let facts = &proof
                    .confirmed
                    .as_ref()
                    .ok_or_else(|| Error::rejected("confirmation missing"))?
                    .1;
                if !facts["connections"].as_array().is_some_and(|choices| {
                    choices
                        .iter()
                        .any(|row| row["connection_id"] == input.connection_id)
                }) {
                    return Err(Error::rejected(
                        "SMTP connection was not an admitted host choice",
                    ));
                }
                args["connection_id"] = json!(input.connection_id);
                if proof.operation == SmtpBind {
                    args["request_id"] = json!(format!("screen-{}", crate::store::app_runs::material_digest(&json!({"mount": proof.context.mount, "connection": args["connection_id"]})).trim_start_matches("sha256:")));
                }
            }
            (SendsResolve, Confirmation::Resolution(input))
                if input.confirmed
                    && matches!(input.resolution.as_str(), "accepted" | "failed") =>
            {
                args["resolution"] = json!(input.resolution);
            }
            (OriginManage, Confirmation::GlobalOrigin(input)) if input.confirmed => {
                args["unsubscribe_origin"] = json!(input.unsubscribe_origin);
            }
            _ => {
                return Err(Error::rejected(
                    "confirmation does not match protected operation or was cancelled",
                ))
            }
        }
        let facts = &proof
            .confirmed
            .as_ref()
            .ok_or_else(|| Error::rejected("confirmation missing"))?
            .1;
        if proof.operation == SendsApprove {
            args["send_digest"] = facts["send_digest"].clone();
        }
        if matches!(proof.operation, SmtpRebind | SmtpRevoke) {
            let revision = facts["binding"]["link_revision"]
                .as_i64()
                .ok_or_else(|| Error::rejected("no current SMTP binding"))?;
            args["expected_revision"] = json!(revision);
        }
        Ok(())
    }

    pub(super) fn screen_host_command_locked(
        &self,
        proof: &ScreenServiceProof,
        params: &Value,
    ) -> Result<Value> {
        use ScreenOperation::*;
        let mut args = params.clone();
        let fields = args
            .as_object_mut()
            .ok_or_else(|| Error::rejected("host command must be an object"))?;
        fields.remove("install_id");
        fields.remove("context_id");
        match proof.operation {
            ScreenRoutePatch => {
                if let Some(params) = args.get("params") {
                    check_route_params(params)?;
                }
                if let Some(view) = args.get("view").filter(|v| !v.is_null()) {
                    if !matches!(view.as_str(), Some("list" | "new")) {
                        return Err(Error::rejected("unsupported screen view"));
                    }
                }
                for key in ["record_id", "segment_id"] {
                    if let Some(id) = args.get(key).filter(|v| !v.is_null()) {
                        // CAD-1634: route-only grammar `[a-z0-9_-]{1,64}`, so
                        // WhatsApp ids with `_` deep-link; `proto::identifier`
                        // stays strict for every other caller.
                        let ok = id.as_str().is_some_and(|s| {
                            (1..=64).contains(&s.len())
                                && s.bytes().all(|b| {
                                    b.is_ascii_lowercase()
                                        || b.is_ascii_digit()
                                        || b == b'_'
                                        || b == b'-'
                                })
                        });
                        if !ok {
                            return Err(Error::rejected("invalid screen selector"));
                        }
                    }
                }
            }
            ScreenPreviewShow => {
                crate::proto::identifier(required_str(&args, "preview_id")?, "preview ID")?;
                let anchor: PreviewAnchor = serde_json::from_value(args["anchor"].clone())?;
                if let PreviewAnchor::Box(a) = anchor {
                    if [a.x, a.y, a.w, a.h].iter().any(|v| !v.is_finite()) || a.w < 0.0 || a.h < 0.0
                    {
                        return Err(Error::rejected("invalid preview anchor"));
                    }
                }
            }
            ScreenPreviewClear => {
                crate::proto::identifier(required_str(&args, "preview_id")?, "preview ID")?;
            }
            SmtpManage => {}
            _ => return Err(Error::rejected("unsupported host command")),
        }
        Ok(json!({"host_command": {"operation": proof.operation, "args": args}}))
    }

    pub(in crate::daemon) fn rpc_app_screen_service_slot_prepare(
        self: &Arc<Self>,
        params: &Value,
        peer_pid: u32,
    ) -> Result<Value> {
        self.operator_connection("app screen service slot prepare", params, peer_pid)
            .map_err(|error| {
                screen_authority_error(error, "screen service requires operator connection")
            })?;
        let request: CallRequest = serde_json::from_value(params.clone())
            .map_err(|_| Error::rejected("unsupported screen slot request"))?;
        bounded(request.operation, &request.args)?;
        let args = slot_args(request.operation, &request.args)?;
        let proof = self.screen_service_proof(
            &request.action_token,
            &request.token,
            &request.key,
            &request.origin,
            request.operation,
        )?;
        let _csv = self.screen_csv_claim(&proof)?;
        let facts = self.screen_slot_facts(&proof, &args)?;
        let mut confirmations = self
            .app_screen
            .screen_service_confirmations
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        confirmations.retain(|_, item| item.issued.elapsed() < CONFIRM_TTL);
        if confirmations.len() >= 256
            || confirmations
                .values()
                .filter(|item| item.proof.action_token == request.action_token)
                .count()
                >= 4
        {
            return Err(Error::rejected("screen confirmation capacity reached"));
        }
        let mut bytes = [0u8; 32];
        getrandom::fill(&mut bytes)
            .map_err(|_| Error::rejected("confirmation entropy unavailable"))?;
        let token: String = bytes.iter().map(|b| format!("{b:02x}")).collect();
        // Only the trusted host receives card facts and token. No frame proof.
        let mut card = json!({"operation": request.operation, "facts": facts});
        // CAD-1590: the stop card also shows live counts, outside the
        // facts the confirmation binds.
        if request.operation == ScreenOperation::WhatsappBroadcastStop {
            card["live"] = self.whatsapp_stop_live(&args)?;
        }
        if request.operation == ScreenOperation::WhatsappHandoffRelease {
            card["live"] = self.whatsapp_release_live(&args)?;
        }
        confirmations.insert(
            token.clone(),
            ScreenServiceConfirmation {
                proof,
                args,
                facts,
                issued: Instant::now(),
            },
        );
        response(json!({"confirmation_token": token, "card": card}))
    }

    pub(in crate::daemon) fn rpc_app_screen_service_slot_confirm(
        self: &Arc<Self>,
        params: &Value,
        peer_pid: u32,
    ) -> Result<Value> {
        self.operator_connection("app screen service slot confirm", params, peer_pid)
            .map_err(|error| {
                screen_authority_error(error, "screen service requires operator connection")
            })?;
        let request: ConfirmRequest = serde_json::from_value(params.clone())
            .map_err(|_| Error::rejected("unsupported screen confirmation request"))?;
        // Burn BEFORE reproof or mutation. Failure is never automatic retry.
        let confirmed = self
            .app_screen
            .screen_service_confirmations
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .remove(&request.confirmation_token)
            .ok_or_else(|| Error::rejected("screen confirmation is spent or unknown"))?;
        if confirmed.issued.elapsed() >= CONFIRM_TTL
            || confirmed.proof.action_token != request.action_token
        {
            return Err(Error::rejected(
                "screen confirmation expired, cancelled or foreign",
            ));
        }
        let mut proof = self.screen_service_proof(
            &request.action_token,
            &request.token,
            &request.key,
            &request.origin,
            confirmed.proof.operation,
        )?;
        if proof.context.session != confirmed.proof.context.session
            || proof.context.mount != confirmed.proof.context.mount
        {
            return Err(screen_access_denied(
                "confirmation does not belong to current mount/session",
            ));
        }
        let _csv = self.screen_csv_claim(&proof)?;
        proof.confirmed = Some((confirmed.args.clone(), confirmed.facts));
        let mut args = confirmed.args;
        self.screen_confirmation_args(&mut proof, &mut args, request.confirmation)?;
        if proof.operation == ScreenOperation::RecordsCsvConfirm {
            // Native CSV semantics: absent decisions normalize to [].
            let decisions = args.get("decisions").cloned().unwrap_or_else(|| json!([]));
            args["decisions_digest"] =
                json!(crate::store::app_records::csv_decisions_digest(&decisions)?);
            args["decisions"] = decisions;
        }
        let result = self.screen_service_execute(&proof, args.clone(), peer_pid)?;
        if proof.operation == ScreenOperation::RecordsCsvConfirm {
            let token = required_str(&result, "confirm_token")?;
            // Private bridge: bind the native nonce to this live mount and
            // exact plan. Import consumes this entry and the native reserve
            // transaction spends the nonce. Never forward it to the frame.
            let mut held = self
                .app_screen
                .screen_service_confirmations
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            held.retain(|_, item| item.issued.elapsed() < CONFIRM_TTL);
            if held.len() >= 256
                || held
                    .values()
                    .filter(|item| item.proof.action_token == proof.action_token)
                    .count()
                    >= 4
            {
                return Err(Error::rejected("CSV confirmation capacity reached"));
            }
            args.as_object_mut()
                .expect("typed object")
                .remove("decisions_digest");
            let facts = proof.confirmed.as_ref().expect("confirmed facts").1.clone();
            held.insert(
                token.to_owned(),
                ScreenServiceConfirmation {
                    proof,
                    args,
                    facts,
                    issued: Instant::now(),
                },
            );
        }
        response(result)
    }
}
