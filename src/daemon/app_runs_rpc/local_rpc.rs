use super::*;

impl Shared {
    /// CAD-1119: an operator install or update is the consent for exactly
    /// the installed digest. Called only from the operator-gated catalog
    /// RPC after the bundle is committed; never from an agent path. The
    /// runtime snapshot re-proves the digest, so a concurrent update
    /// cannot receive consent meant for another version. A bundle that
    /// fails the approval checks is installed but not approved, and the
    /// result says why.
    pub(in crate::daemon) fn record_install_consent(
        &self,
        pm: &crate::issue::Pm,
        install: &str,
        digest: &str,
        via: &str,
    ) -> Value {
        match self.record_install_consent_checked(pm, install, digest, via, &|| Ok(())) {
            Ok(Ok(_)) => json!({"recorded": true, "via": via, "digest": digest}),
            Ok(Err(error)) | Err(error) => json!({"recorded": false, "via": via, "digest": digest,
                "reason": error.to_string()}),
        }
    }

    /// CAD-1374: the attributed owner's consent. `guard` re-proves the human
    /// immediately before the consent mutation, after the snapshot and contract
    /// I/O. A guard refusal is an `Err` the caller must propagate; it is never
    /// reported as a recorded consent. `changed` is false when the same digest
    /// was already approved, so no authority changed.
    pub(in crate::daemon) fn record_install_consent_guarded(
        &self,
        pm: &crate::issue::Pm,
        install: &str,
        digest: &str,
        via: &str,
        guard: &dyn Fn() -> Result<()>,
    ) -> Result<(Value, bool)> {
        Ok(
            match self.record_install_consent_checked(pm, install, digest, via, guard)? {
                Ok(changed) => (
                    json!({"recorded": true, "via": via, "digest": digest}),
                    changed,
                ),
                Err(error) => (
                    json!({"recorded": false, "via": via, "digest": digest,
                        "reason": error.to_string()}),
                    false,
                ),
            },
        )
    }

    /// The consent write. The outer `Err` is a guard refusal, which must not
    /// become success. The inner `Err` is a contract or I/O refusal, which keeps
    /// the existing warning behavior of [`Self::record_install_consent`].
    fn record_install_consent_checked(
        &self,
        pm: &crate::issue::Pm,
        install: &str,
        digest: &str,
        via: &str,
        guard: &dyn Fn() -> Result<()>,
    ) -> Result<std::result::Result<bool, Error>> {
        let mut stale = None;
        let outcome = workspace::with_runtime_snapshot(pm, install, |row, files| {
            let _release = self
                .app_screen
                .app_release_lock
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            if row["digest"].as_str() != Some(digest) {
                return Err(Error::rejected(
                    "installation changed before its consent was recorded",
                ));
            }
            let manifest = local_execution_contract(files)?;
            let capabilities = serde_json::to_value(&manifest.capabilities)
                .map_err(|e| Error::internal(e.to_string()))?;
            // Fresh authority, read after the I/O above and right before the write.
            if let Err(error) = guard() {
                stale = Some(error);
                return Err(Error::rejected(
                    "the board session changed; the consent was not recorded",
                ));
            }
            self.store
                .app_install_consent(install, digest, via, &capabilities)
        });
        if let Some(error) = stale {
            return Err(error);
        }
        Ok(outcome.map(|changed| changed.is_some()))
    }

    /// The consent and the switch an automatic apply observed. The client
    /// re-reads both before the Git fetch, which runs without the PM lock, so
    /// this reads them again under the caller's lock immediately before the
    /// upgrade commits. Revoke takes that same lock, so a revocation that
    /// landed during the fetch is visible here and the bundle is not replaced.
    pub(in crate::daemon) fn automatic_update_still_observed(
        &self,
        install_id: &str,
        observed_digest: &str,
    ) -> Result<()> {
        let preference = self.store.app_automatic_updates_get(install_id)?;
        if preference["automatic"] != true {
            return Err(Error::rejected(
                "automatic updates are off; the checked update was not applied",
            ));
        }
        let current = self.store.app_install_consent_current(install_id)?;
        if current["state"] != "approved" || current["digest"].as_str() != Some(observed_digest) {
            return Err(Error::rejected(
                "install consent changed before the automatic update",
            ));
        }
        Ok(())
    }

    /// Record approval of the new digest only while the observed consent still
    /// holds. A retry of a request that already approved this digest is a
    /// no-op. A revoke or a switch turned off after the fetch refuses, and
    /// does not write a fresh approval over that decision.
    pub(in crate::daemon) fn record_automatic_upgrade_consent(
        &self,
        pm: &crate::issue::Pm,
        install: &str,
        new_digest: &str,
        observed_digest: &str,
    ) -> Result<Value> {
        let (value, _) =
            self.record_install_consent_guarded(pm, install, new_digest, "upgrade", &|| {
                let current = self.store.app_install_consent_current(install)?;
                if current["state"] == "approved" && current["digest"].as_str() == Some(new_digest)
                {
                    return Ok(());
                }
                self.automatic_update_still_observed(install, observed_digest)
            })?;
        Ok(value)
    }

    pub(in crate::daemon) fn rpc_app_local(
        self: &Arc<Self>,
        method: &str,
        params: &Value,
        peer_pid: u32,
    ) -> Result<Value> {
        let allowed: &[&str] = match method {
            "app_local_install_revoke" => &[
                "install_id",
                "digest",
                "public_session",
                "expected_generation",
                "hosted_operation_id",
            ],
            "app_local_install_approve" => &["install_id", "digest", "public_session"],
            // CAD-1365: create/start additionally admit the trusted
            // host's relayed session credential (token/key/origin) —
            // resolved natively before any run work, never a
            // body-selected identity. Other lifecycle verbs keep their
            // exact field sets.
            "app_run_create" => &[
                "install_id",
                "workflow",
                "inputs",
                "request_id",
                "owner_pm",
                "project_link",
                "context_id",
                "source_receipt_id",
                "selected_post_id",
                "public_session",
                "token",
                "key",
                "origin",
            ],
            "app_run_start" => &[
                "install_id",
                "workflow",
                "inputs",
                "request_id",
                "context_id",
                "source_receipt_id",
                "selected_post_id",
                "expected_quotes",
                "public_session",
                "token",
                "key",
                "origin",
            ],
            "app_run_approve" => &["run_id", "digest", "public_session"],
            "app_run_cancel" | "app_run_dispatch" | "app_run_retire_legacy" => {
                &["run_id", "public_session"]
            }
            "app_run_show" => &["run_id"],
            "app_run_list" => &["install_id", "context_id"],
            "app_run_artifact" => &["artifact_id", "message", "token"],
            "app_run_disposition" => &[
                "run_id",
                "request_id",
                "artifact_id",
                "digest",
                "decision",
                "public_session",
            ],
            "app_run_ticket_reserve" => &[
                "run_id",
                "request_id",
                "artifact_id",
                "digest",
                "index",
                "public_session",
            ],
            "app_run_ticket_bind" => &["run_id", "request_id", "issue_id", "public_session"],
            _ => return Err(Error::rejected("unknown app lifecycle method")),
        };
        let fields = params
            .as_object()
            .ok_or_else(|| Error::rejected("app lifecycle payload must be an object"))?;
        if fields.keys().any(|k| !allowed.contains(&k.as_str())) {
            return Err(Error::rejected(
                "app lifecycle payload has unsupported fields",
            ));
        }
        for field in [
            "project_link",
            "install_id",
            "context_id",
            "source_receipt_id",
            "selected_post_id",
        ] {
            if fields.get(field).is_some_and(|value| !value.is_string()) {
                return Err(Error::rejected(
                    "optional app references must be strings when present",
                ));
            }
        }
        if method == "app_run_artifact" && fields.contains_key("message") {
            let caller = self.agent_caller(peer_pid, "app dependency artifact")?;
            let AgentCaller::Agent(alias) = caller else {
                return Err(Error::rejected(
                    "dependency artifact requires its assigned worker",
                ));
            };
            let message = required_str(params, "message")?;
            let token = required_str(params, "token")?;
            if self.store.message(message)?.map(|m| m.alias) != Some(alias) {
                return Err(Error::rejected("artifact turn belongs to another worker"));
            }
            return self.app_artifact_current(
                required_str(params, "artifact_id")?,
                Some((message, token)),
            );
        }
        self.operator_connection("app local lifecycle", params, peer_pid)?;
        // CAD-1374: a board owner's write is attributed to its verified human.
        // Only the owner lifecycle verbs may carry a public proof; an agent
        // grant holder never does (a present proof is a refused attempt).
        let human = match (method, params.get("public_session")) {
            (_, None) => None,
            (
                "app_local_install_approve"
                | "app_local_install_revoke"
                | "app_run_approve"
                | "app_run_cancel"
                | "app_run_retire_legacy"
                | "app_run_dispatch"
                | "app_run_start"
                | "app_run_create"
                | "app_run_disposition"
                | "app_run_ticket_reserve"
                | "app_run_ticket_bind",
                Some(_),
            ) => {
                // An agent (registered pane or managed endpoint) never carries
                // a human proof, even through the grant exception.
                if self.slot_identity(peer_pid)?.is_some() {
                    return Err(Error::rejected(
                        "agent connections cannot carry a board owner's proof",
                    ));
                }
                // The canonical verified human: stable identity, company, session
                // reference, the effective role and the display label. Only
                // the verified human is stamped, never the request's own fields.
                self.verified_owner_human(params)?.map(|human| {
                    json!({
                        "sub": human["sub"],
                        "company": human["company"],
                        "session": human["session"],
                        "role": human["role"],
                        "display": human["display"],
                    })
                })
            }
            _ => {
                return Err(Error::rejected(
                    "app lifecycle payload has unsupported fields",
                ))
            }
        };
        let human = human.as_ref();
        match method {
            "app_local_install_approve" | "app_local_install_revoke" => {
                let pm = self.pm_at(&self.pm_dir()?)?;
                let generation = params
                    .get("expected_generation")
                    .map(|_| required_str(params, "expected_generation"))
                    .transpose()?;
                let hosted_operation_id = params
                    .get("hosted_operation_id")
                    .map(|_| required_str(params, "hosted_operation_id"))
                    .transpose()?;
                if let Some(id) = hosted_operation_id {
                    crate::proto::identifier(id, "hosted operation ID")?;
                    if generation.is_none() {
                        return Err(Error::rejected(
                            "hosted revoke requires a catalog generation",
                        ));
                    }
                }
                let mutation_started = std::cell::Cell::new(false);
                let result = workspace::with_runtime_snapshot(
                    &pm,
                    required_str(params, "install_id")?,
                    |row, files| {
                        let _release = self
                            .app_screen
                            .app_release_lock
                            .lock()
                            .unwrap_or_else(|e| e.into_inner());
                        let digest = required_str(params, "digest")?;
                        if row["digest"].as_str() != Some(digest) {
                            return Err(Error::rejected("installation digest is stale"));
                        }
                        // The snapshot and the SQLite decision share this held PM
                        // lock, so another catalog writer cannot slip past the pin.
                        if generation.is_some_and(|expected| {
                            row["catalog_generation"].as_str() != Some(expected)
                        }) {
                            return Err(Error::rejected("workspace catalog generation is stale"));
                        }
                        if method == "app_local_install_approve" {
                            local_execution_contract(files)?;
                        }
                        mutation_started.set(true);
                        self.store.app_capability_decide_as(
                            required_str(params, "install_id")?,
                            digest,
                            method == "app_local_install_approve",
                            human,
                        )
                    },
                );
                workspace::hosted_mutation_outcome(
                    result,
                    mutation_started.get(),
                    hosted_operation_id,
                    "revoke",
                )
            }
            "app_run_create" => self.create_app_run_as(params, None, None, human, false),
            "app_run_start" => self.start_app_run(params, human),
            "app_run_approve" => {
                let id = required_str(params, "run_id")?;
                self.with_app_run_current(id, |current_bundle| {
                    self.store.app_run_decide_as(
                        id,
                        Some(required_str(params, "digest")?),
                        false,
                        Some(current_bundle),
                        human,
                    )
                })
            }
            "app_run_cancel" => {
                let _release = self
                    .app_screen
                    .app_release_lock
                    .lock()
                    .unwrap_or_else(|e| e.into_inner());
                self.store.app_run_decide_as(
                    required_str(params, "run_id")?,
                    None,
                    true,
                    None,
                    human,
                )
            }
            "app_run_retire_legacy" => self
                .store
                .app_run_retire_legacy(required_str(params, "run_id")?, human),
            "app_run_dispatch" => {
                let run = self.dispatch_app_run_as(required_str(params, "run_id")?, human)?;
                // CAD-1120: a kickoff queued for a worker the idle timer
                // parked wakes it now, through the CAD-413 auto-resume
                // (which re-checks that the timer's stop is still the
                // newest); the stall watch does the same for later steps.
                self.auto_resume_tick();
                Ok(run)
            }
            "app_run_show" => self.store.app_run_show(required_str(params, "run_id")?),
            "app_run_list" => self.store.app_run_list_filtered(
                optional_str(params, "install_id"),
                optional_str(params, "context_id"),
            ),
            "app_run_artifact" => {
                if fields.contains_key("token") {
                    return Err(Error::rejected("token requires its assigned message"));
                }
                self.store
                    .app_artifact_for_operator(required_str(params, "artifact_id")?)
            }
            "app_run_disposition" => self.store.app_run_disposition(
                required_str(params, "run_id")?,
                required_str(params, "request_id")?,
                required_str(params, "artifact_id")?,
                required_str(params, "digest")?,
                required_str(params, "decision")?,
                human,
            ),
            "app_run_ticket_reserve" => {
                let index = params.get("index").and_then(Value::as_u64).ok_or_else(|| {
                    Error::rejected("suggestion index must be a positive integer")
                })?;
                if index == 0 || index > 64 {
                    return Err(Error::rejected(
                        "suggestion index is outside the proposal list",
                    ));
                }
                self.store.app_run_ticket_reserve(
                    required_str(params, "run_id")?,
                    required_str(params, "request_id")?,
                    required_str(params, "artifact_id")?,
                    required_str(params, "digest")?,
                    index as u32,
                    human,
                )
            }
            "app_run_ticket_bind" => self.bind_app_run_ticket(params, human),
            _ => Err(Error::rejected("unknown app lifecycle method")),
        }
    }

    /// CAD-1887: record an issue only when it is this reservation's
    /// committed selected ticket. The tracker lock is held across the
    /// check and the SQLite update. A missing id, a different issue, or
    /// an uncommitted match never binds, and this path does not commit,
    /// allocate, or clear crash leftovers.
    fn bind_app_run_ticket(&self, params: &Value, human: Option<&Value>) -> Result<Value> {
        let run_id = required_str(params, "run_id")?;
        let request_id = required_str(params, "request_id")?;
        let issue_id = required_str(params, "issue_id")?;
        if let Some(reserved) = self.unbound_selected_ticket(run_id, request_id)? {
            let pm = self.pm()?;
            // Scope the lock to the claimed issue when it exists so an
            // unrelated crash does not block a clean ticket, and an
            // overlapping crash refuses before SQLite. A missing issue
            // has nothing to lock; the confirm below refuses it.
            let _lock = match crate::issue::write::issue_dir(&pm, issue_id) {
                Ok((_, dir)) => Some(pm.lock_for_paths(&[dir.join("issue.md")])?),
                Err(_) => None,
            };
            crate::issue::write::confirm_committed_selected_issue(
                &pm,
                _lock.as_ref(),
                issue_id,
                &reserved,
            )?;
            let bound = self
                .store
                .app_run_ticket_bind(run_id, request_id, issue_id, human)?;
            drop(_lock);
            return Ok(bound);
        }
        self.store
            .app_run_ticket_bind(run_id, request_id, issue_id, human)
    }

    /// The reservation still waiting for its issue, shaped for the
    /// ticket body check. `None` leaves the store bind to answer
    /// (missing reservation, mismatched request, or an already-bound
    /// replay) without a tracker read.
    fn unbound_selected_ticket(&self, run_id: &str, request_id: &str) -> Result<Option<Value>> {
        let shown = match self.store.app_run_show(run_id) {
            Ok(value) => value,
            Err(_) => return Ok(None),
        };
        let ticket = &shown["ticket"];
        if !ticket.is_object()
            || ticket.get("request_id").and_then(Value::as_str) != Some(request_id)
            || !ticket.get("issue_id").is_some_and(Value::is_null)
        {
            return Ok(None);
        }
        Ok(Some(json!({
            "run_id": run_id,
            "request_id": request_id,
            "artifact_id": ticket["artifact_id"],
            "artifact_digest": ticket["artifact_digest"],
            "index": ticket["index"],
            "count": ticket["count"],
            "suggestion": ticket["suggestion"],
        })))
    }

    /// Capture only local receipts under the established lock order. The
    /// caller performs price I/O unlocked, then rechecks these same receipts.
    pub(in crate::daemon) fn prepare_app_run_quotes(
        &self,
        run: &Value,
    ) -> Result<BTreeMap<String, Result<super::app_capabilities_rpc::CapabilityQuoteRequest>>> {
        let install = required_str(run, "install_id")?;
        let pm = self.pm_at(&self.pm_dir()?)?;
        workspace::with_runtime_snapshot(&pm, install, |bundle, files| {
            let _custody = self.custody_operation()?;
            let _release = self
                .app_screen
                .app_release_lock
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            self.app_run_binding_current(run, bundle, files)?;
            let mut requests = BTreeMap::new();
            let reference_edit = library_reference_inputs_value(&run["snapshot"]["inputs"]);
            for (slot, binding) in run["snapshot"]["capabilities"]
                .as_object()
                .into_iter()
                .flatten()
            {
                let proof = serde_json::from_value(binding.clone())
                    .map_err(|_| Error::rejected("run capability binding receipt is invalid"))?;
                let request = self.prepare_app_capability_quote(&proof).map(|request| {
                    if reference_edit
                        && proof.config["declaration"]["capability"] == "media.generate"
                        && proof.config["declaration"]["effect"] == "draft"
                    {
                        request.reference_edit()
                    } else {
                        request
                    }
                });
                requests.insert(slot.clone(), request);
            }
            Ok(requests)
        })
    }

    /// CAD-1142/CAD-1141: re-quote every frozen slot so a provider outage or
    /// quote refusal is observed, and survived: a failed PRICE probe is not
    /// proof of authority loss, and the final locked receipt check remains
    /// authoritative. Price drift is accepted, so a fresh quote is not
    /// compared with the frozen one.
    pub(in crate::daemon) fn probe_app_run_prices(&self, run: &Value) -> Result<()> {
        if let Ok(requests) = self.prepare_app_run_quotes(run) {
            for request in requests.into_values() {
                let _ = request.and_then(|request| request.fetch());
            }
        }
        Ok(())
    }

    pub(in crate::daemon) fn with_app_run_current<T>(
        &self,
        id: &str,
        callback: impl FnOnce(&str) -> Result<T>,
    ) -> Result<T> {
        let run = self.store.app_run_show(id)?;
        self.probe_app_run_prices(&run)?;
        let pm = self.pm_at(&self.pm_dir()?)?;
        workspace::with_runtime_snapshot(&pm, run["install_id"].as_str().unwrap(), |row, files| {
            let _custody = self.custody_operation()?;
            let _release = self
                .app_screen
                .app_release_lock
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            self.app_run_binding_current(&run, row, files)?;
            callback(row["digest"].as_str().unwrap())
        })
    }
    pub(in crate::daemon) fn app_run_binding_current(
        &self,
        run: &Value,
        bundle: &Value,
        files: &BTreeMap<String, String>,
    ) -> Result<()> {
        if let Some(binding) = run["snapshot"]["publication"]
            .get("binding")
            .filter(|value| !value.is_null())
        {
            let binding: crate::store::app_bindings::BindingProof =
                serde_json::from_value(binding.clone())
                    .map_err(|_| Error::rejected("run binding receipt is invalid"))?;
            self.refuse_encrypted_binding(&binding.config)?;
            self.app_binding_receipt_current(
                required_str(run, "install_id")?,
                run["context_id"].as_str(),
                required_str(&run["snapshot"]["publication"], "slot")?,
                &binding,
                bundle,
                files,
            )?;
        }
        if let Some(capabilities) = run["snapshot"]["capabilities"].as_object() {
            for (slot, value) in capabilities {
                let proof: crate::store::app_bindings::BindingProof =
                    serde_json::from_value(value.clone()).map_err(|_| {
                        Error::rejected("run capability binding receipt is invalid")
                    })?;
                self.refuse_encrypted_binding(&proof.config)?;
                self.app_binding_receipt_current(
                    required_str(run, "install_id")?,
                    run["context_id"].as_str(),
                    slot,
                    &proof,
                    bundle,
                    files,
                )?;
                // Price liveness is probed by the caller before taking these
                // locks. This is the final, local authority recheck.
            }
        }
        Ok(())
    }
}
