use super::super::crm_smtp_rpc::SenderTransport;
use super::*;
use crate::store::app_sends::mint_unsubscribe_token;

impl Shared {
    /// One worker per live send: the registry refuses a second
    /// runner for the same `(install, context, send)`, so a restart
    /// or a double approve can never double-submit.
    pub(in super::super) fn spawn_crm_send_worker(
        self: &Arc<Self>,
        install: &str,
        context: &str,
        send_id: &str,
    ) {
        // Boot/explicit resume gets no worker for an encrypted target,
        // even while custody is locked. Release C before registry work.
        let admission = (|| -> Result<()> {
            let _custody = self.custody_operation()?;
            let records = RecordStore::open(&self.state_dir, install)?;
            let send = records
                .app_campaign_send(context, send_id)?
                .ok_or_else(|| Error::rejected("campaign send is unavailable"))?;
            self.refuse_encrypted_campaign_sender(install, context, &send.connection_id)
        })();
        if admission.is_err() {
            eprintln!("crm send worker admission refused");
            return;
        }
        let key = format!("{install}/{context}/{send_id}");
        {
            let mut workers = self
                .workers
                .crm_send_workers
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            if !workers.insert(key.clone()) {
                return;
            }
        }
        let shared = Arc::clone(self);
        let install = install.to_string();
        let context = context.to_string();
        let send_id = send_id.to_string();
        std::thread::spawn(move || {
            if let Err(error) = shared.crm_send_run(&install, &context, &send_id) {
                eprintln!("crm send {send_id} worker failed: {error}");
            }
            shared
                .workers
                .crm_send_workers
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .remove(&key);
        });
    }

    /// Boot reconciliation: every send whose durable intent is still
    /// `sending` gets its `submitting` leftovers marked `uncertain`
    /// (they may have been delivered before the crash — never
    /// resend). Only supported legacy targets get a worker for the
    /// still-`queued` rest; encrypted history stays uncertain/non-resumed.
    pub(in super::super) fn reconcile_crm_sends(self: &Arc<Self>) {
        let Ok(sends) = self.store.crm_sends_sending() else {
            return;
        };
        for (install, context, send_id) in sends {
            match RecordStore::open(&self.state_dir, &install) {
                Ok(records) => {
                    let _ = records.app_campaign_mark_submitting_uncertain(&context, &send_id);
                    self.spawn_crm_send_worker(&install, &context, &send_id);
                }
                Err(error) => {
                    // The record file is gone — close the intent
                    // rather than leave a phantom running send.
                    eprintln!(
                        "crm send {send_id} reconciliation: record file unavailable: {error}"
                    );
                    let _ = self
                        .store
                        .crm_send_transition(&install, &context, &send_id, "closed");
                }
            }
        }
    }

    /// Close the send mid-flight: the claimed row, every queued row,
    /// the send itself and the core intent all land `closed` with
    /// one reason. Terminal rows are untouched.
    fn crm_send_close(
        &self,
        records: &RecordStore,
        install: &str,
        context: &str,
        send_id: &str,
        reason: &str,
    ) {
        if let Ok(deliveries) = records.app_campaign_deliveries(context, send_id) {
            for delivery in deliveries {
                if matches!(delivery.state.as_str(), "queued" | "submitting") {
                    let _ = records.app_campaign_delivery_finish(
                        context,
                        send_id,
                        &delivery.customer_id,
                        "closed",
                        None,
                        None,
                        Some(reason),
                        None,
                        &["queued", "submitting"],
                    );
                }
            }
        }
        let _ = records.app_campaign_send_close(context, send_id, "closed", Some(reason));
        let _ = self
            .store
            .crm_send_transition(install, context, send_id, "closed");
    }

    /// The worker's drain loop: claim → re-verify → submit → record,
    /// one interval apart, deterministic `customer_id` order.
    pub(super) fn crm_send_run(
        self: &Arc<Self>,
        install: &str,
        context: &str,
        send_id: &str,
    ) -> Result<()> {
        let records = RecordStore::open(&self.state_dir, install)?;
        let send = records
            .app_campaign_send(context, send_id)?
            .ok_or_else(|| Error::rejected("campaign send is unavailable"))?;
        if send.state != "sending" {
            return Ok(());
        }
        // CAD-1063: deliveries the platform holds for owner approval.
        // They keep their token in memory only (raw tokens never reach
        // a durable row), are skipped for the rest of the pass, and
        // are re-presented after the poll interval.
        let mut waiting: std::collections::HashMap<String, String> =
            std::collections::HashMap::new();
        let mut passed: std::collections::HashSet<String> = std::collections::HashSet::new();
        let mut gate = RetryGate::default();
        let started = std::time::Instant::now();
        let interval_ms = self.workers.crm_send_interval.as_millis() as u64;
        loop {
            // test-seam: a fixture budget parks the worker between
            // rows so mid-send mutations are deterministic.
            #[cfg(feature = "test-seam")]
            if let Some(gate) = &self.test_hooks.crm_send_row_gate {
                cadence_agent::send_row_gate_take(gate);
            }
            let deliveries = records.app_campaign_deliveries(context, send_id)?;
            let now_ms = started.elapsed().as_millis() as u64;
            let Some(next) = deliveries.iter().find(|d| {
                d.state == "queued"
                    && !passed.contains(&d.customer_id)
                    && gate.ready(&d.customer_id, now_ms)
            }) else {
                if deliveries.iter().any(|d| d.state == "queued") {
                    let queued = deliveries
                        .iter()
                        .filter(|d| d.state == "queued")
                        .map(|d| d.customer_id.as_str());
                    let backoff = gate.next_wait_ms(queued, now_ms);
                    let poll = self.workers.crm_send_pending_poll.as_millis() as u64;
                    let wait = match (passed.is_empty(), backoff) {
                        (false, Some(b)) => b.min(poll),
                        (false, None) => poll,
                        (true, Some(b)) => b,
                        (true, None) => poll,
                    };
                    std::thread::sleep(Duration::from_millis(wait));
                    passed.clear();
                    continue;
                }
                break;
            };
            let customer_id = next.customer_id.clone();
            // Classify and claim in one short C -> D section, before the
            // scope proof (P) and before any token write. Encrypted use
            // must not become a submitting row even if the loader refuses.
            let claimed = {
                let _custody = self.custody_operation()?;
                self.refuse_encrypted_campaign_sender(install, context, &send.connection_id)?;
                records.app_campaign_delivery_claim(context, send_id, &customer_id)?
            };
            if !claimed {
                continue;
            }
            // Every check again, right before submission: context
            // proof, live link at the pinned revision/digest,
            // authority, content still approved at the pinned
            // revision, customer still sendable — all inside the
            // custody lock the submission itself holds.
            let step = match self.crm_smtp_scope(install, context, false, || {
                self.crm_send_row_step(
                    &records,
                    install,
                    context,
                    &send,
                    &customer_id,
                    waiting.get(&customer_id).cloned(),
                )
            }) {
                Ok(step) => step,
                Err(error) => {
                    // Authority-level failure — the authority beneath
                    // the send is gone: this row, the queued rest and
                    // the send itself close with one reason.
                    self.crm_send_close(&records, install, context, send_id, &error.to_string());
                    return Ok(());
                }
            };
            match step {
                Step::Requeue => {}
                Step::Waiting { message, token } => {
                    records.app_campaign_delivery_finish(
                        context,
                        send_id,
                        &customer_id,
                        "queued",
                        None,
                        Some(&message),
                        Some(crate::platform::hosted_email::WAITING_APPROVAL_REASON),
                        None,
                        &["submitting"],
                    )?;
                    waiting.insert(customer_id.clone(), token);
                    passed.insert(customer_id.clone());
                    continue;
                }
                Step::Suppressed(why) => {
                    records.app_campaign_delivery_finish(
                        context,
                        send_id,
                        &customer_id,
                        "suppressed",
                        None,
                        None,
                        Some(&why),
                        None,
                        &["submitting"],
                    )?;
                }
                Step::Done(outcome) => {
                    waiting.remove(&customer_id);
                    match outcome {
                        crate::platform::smtp::SmtpOutcome::Accepted { code, message } => {
                            records.app_campaign_delivery_finish(
                                context,
                                send_id,
                                &customer_id,
                                "accepted",
                                Some(i64::from(code)),
                                Some(&message),
                                None,
                                None,
                                &["submitting"],
                            )?;
                        }
                        crate::platform::smtp::SmtpOutcome::Rejected { code, message } => {
                            records.app_campaign_delivery_finish(
                                context,
                                send_id,
                                &customer_id,
                                "failed",
                                Some(i64::from(code)),
                                Some(&message),
                                None,
                                None,
                                &["submitting"],
                            )?;
                        }
                        crate::platform::smtp::SmtpOutcome::Uncertain { message } => {
                            records.app_campaign_delivery_finish(
                                context,
                                send_id,
                                &customer_id,
                                "uncertain",
                                None,
                                Some(&message),
                                None,
                                None,
                                &["submitting"],
                            )?;
                        }
                        // `crm_send_row_step` turns this into `Step::Waiting`.
                        crate::platform::smtp::SmtpOutcome::PendingApproval { .. } => {
                            return Err(Error::internal("pending approval escaped the row step"));
                        }
                        // The only outcomes left are the retryable ones.
                        other => {
                            let Some((code, message)) = retry_evidence(&other) else {
                                return Err(Error::internal("unclassified submission outcome"));
                            };
                            if let Some(attempts) = self.crm_send_delivery_retry(
                                &records,
                                context,
                                send_id,
                                &customer_id,
                                code,
                                message,
                            )? {
                                let now = started.elapsed().as_millis() as u64;
                                gate.defer(&customer_id, attempts, now, interval_ms);
                            }
                        }
                    }
                }
            }
            std::thread::sleep(self.workers.crm_send_interval);
        }
        // Nothing queued and no other worker can claim — the send is
        // done. A concurrent close already landed its state; only a
        // live 'sending' row moves to completed.
        if let Some(current) = records.app_campaign_send(context, send_id)? {
            if current.state == "sending" {
                records.app_campaign_send_close(context, send_id, "completed", None)?;
                self.store
                    .crm_send_transition(install, context, send_id, "completed")?;
            }
        }
        Ok(())
    }

    /// One claim: the per-submission re-verification plus the
    /// transport, all inside the custody lock. Errors bubble up to
    /// the caller as authority-level failures (the send closes);
    /// `Step` carries only per-row results.
    pub(super) fn crm_send_row_step(
        &self,
        records: &RecordStore,
        install: &str,
        context: &str,
        send: &crate::store::app_sends::CampaignSend,
        customer_id: &str,
        reuse_token: Option<String>,
    ) -> Result<Step> {
        // Repeat admission at the internal submission entry. Hold the
        // existing submission custody section from before token writes;
        // never reenter it below, and never mint a campaign decrypt witness.
        let _custody = self.custody_operation()?;
        self.refuse_encrypted_campaign_sender(install, context, &send.connection_id)?;
        // Mint this attempt's unsubscribe token and land its sha256
        // in the App token table plus the core index BEFORE any
        // socket opens — a submitted message's token must always be
        // redeemable. Raw tokens never reach a durable row; a retry
        // mints a fresh one. If the hash writes fail, the row goes
        // back to `queued` (attempt already counted by the claim)
        // and is never submitted.
        let reused = reuse_token.is_some();
        let token = reuse_token.unwrap_or_else(mint_unsubscribe_token);
        let token_hash = unsubscribe_token_hash(&token);
        if !reused
            && records
                .app_unsubscribe_token_record(context, &send.send_id, customer_id, &token_hash)
                .and_then(|()| {
                    self.store
                        .crm_unsubscribe_index_add(&token_hash, install, context)
                })
                .is_err()
        {
            let _ = records.app_campaign_delivery_requeue(context, &send.send_id, customer_id);
            let attempts = records
                .app_campaign_delivery(context, &send.send_id, customer_id)?
                .map(|d| d.attempts)
                .unwrap_or(DELIVERY_ATTEMPT_MAX);
            if attempts >= DELIVERY_ATTEMPT_MAX {
                records.app_campaign_delivery_finish(
                    context,
                    &send.send_id,
                    customer_id,
                    "failed",
                    None,
                    None,
                    Some("unsubscribe token could not be recorded"),
                    None,
                    &["queued"],
                )?;
            }
            // The row is already back in `queued`; the loop's next
            // pass claims and re-mints it.
            return Ok(Step::Requeue);
        }
        let link = self
            .store
            .crm_smtp_link(install, context)?
            .ok_or_else(|| Error::rejected("SMTP sender binding is gone"))?;
        if link.state != "live"
            || link.link_revision != send.link_revision
            || link.digest != send.link_digest
        {
            return Err(Error::rejected("SMTP sender binding changed"));
        }
        let (transport, projection) =
            self.crm_smtp_authority(&link.connection_id, link.auth_revision)?;
        let (content_revision, content_digest) =
            records.app_content_approved(context, &send.campaign_id)?;
        if content_revision != send.content_revision || content_digest != send.content_digest {
            return Err(Error::rejected("approved content changed mid-send"));
        }
        let (email, first_name) = match records.app_customer_sendable(context, customer_id)? {
            Sendable::Ok { email, first_name } => (email, first_name),
            Sendable::Refused(why) => return Ok(Step::Suppressed(why.to_string())),
        };
        let delivery = records
            .app_campaign_delivery(context, &send.send_id, customer_id)?
            .ok_or_else(|| Error::internal("claimed delivery vanished"))?;
        let unsubscribe_url = format!("{}/unsubscribe/{}", self.crm_send_origin()?, token);
        let rendered = records.app_content_send_bytes(
            context,
            &send.campaign_id,
            &projection.sender_name,
            &projection.sender,
            first_name.as_deref(),
            &unsubscribe_url,
        )?;
        let subject = rendered["subject"].as_str().unwrap_or_default().to_string();
        let html = rendered["html"].as_str().unwrap_or_default().to_string();
        let text = rendered["text"].as_str().unwrap_or_default().to_string();
        let outcome = match &transport {
            SenderTransport::Smtp(envelope) => {
                let message = crate::platform::smtp::SmtpMessage {
                    to: email,
                    subject,
                    html,
                    text,
                    unsubscribe_url,
                    idempotency_key: Some(delivery.idempotency_key.clone()),
                };
                self.smtp_deliver(envelope, &message, &content_digest)?
            }
            SenderTransport::Hosted(hosted) => {
                let message = crate::platform::hosted_email::HostedMessage {
                    to: email,
                    subject,
                    text,
                    html,
                };
                let key = crate::platform::hosted_email::idempotency_key(
                    &delivery.idempotency_key,
                    &crate::platform::hosted_email::content_digest(&message),
                );
                hosted.send_outcome(&message, &key)?
            }
        };
        if let crate::platform::smtp::SmtpOutcome::PendingApproval { message } = outcome {
            return Ok(Step::Waiting { message, token });
        }
        Ok(Step::Done(outcome))
    }

    /// A deferred or never-submitted row retries bounded times —
    /// back to `queued` with the evidence attached — then `failed`.
    /// `uncertain` never reaches here: retry can never resend a
    /// maybe-delivered message. Returns the attempt count when the row
    /// was requeued (the caller backs it off), `None` once it failed.
    fn crm_send_delivery_retry(
        &self,
        records: &RecordStore,
        context: &str,
        send_id: &str,
        customer_id: &str,
        code: Option<u16>,
        message: &str,
    ) -> Result<Option<i64>> {
        let attempts = records
            .app_campaign_delivery(context, send_id, customer_id)?
            .map(|d| d.attempts)
            .unwrap_or(DELIVERY_ATTEMPT_MAX);
        if attempts >= DELIVERY_ATTEMPT_MAX {
            records.app_campaign_delivery_finish(
                context,
                send_id,
                customer_id,
                "failed",
                code.map(i64::from),
                Some(message),
                Some("retry bound exhausted"),
                None,
                &["submitting"],
            )?;
            return Ok(None);
        }
        {
            records.app_campaign_delivery_finish(
                context,
                send_id,
                customer_id,
                "queued",
                code.map(i64::from),
                Some(message),
                Some("retry scheduled"),
                None,
                &["submitting"],
            )?;
        }
        Ok(Some(attempts))
    }
}
