use super::*;

impl Shared {
    /// CAD-1700: the operator assistant entry. The master push revision is
    /// bumped AFTER the call for the three write methods, on success and
    /// failure alike, so a watcher that reads the new stamp sees the rows
    /// the call wrote.
    pub(in crate::daemon) fn rpc_app_assistant_operator(
        self: &Arc<Self>,
        method: &str,
        params: &Value,
        peer_pid: u32,
    ) -> Result<Value> {
        let out = self.rpc_app_assistant_operator_inner(method, params, peer_pid);
        if matches!(
            method,
            "app_assistant_decision"
                | "app_assistant_permission_revoke"
                | "app_assistant_permission_block"
        ) {
            self.bump_master_rev();
        }
        out
    }

    fn rpc_app_assistant_operator_inner(
        self: &Arc<Self>,
        method: &str,
        params: &Value,
        peer_pid: u32,
    ) -> Result<Value> {
        let _assistant_guard = if matches!(
            method,
            "app_assistant_decision"
                | "app_assistant_permission_revoke"
                | "app_assistant_permission_block"
                | "app_assistant_operations"
                | "app_assistant_operation_operator_show"
        ) {
            Some(
                self.app_screen
                    .app_assistant_lock
                    .lock()
                    .map_err(|_| Error::internal("assistant mutation lock is poisoned"))?,
            )
        } else {
            None
        };
        self.operator_connection("app assistant operation", params, peer_pid)?;
        let allowed: &[&str] = match method {
            "app_assistant_actions_operator"
            | "app_assistant_operations"
            | "app_assistant_permissions" => &["install_id", "context_id"],
            "app_assistant_operation_operator_show" => {
                &["install_id", "context_id", "operation_id"]
            }
            "app_assistant_decision" => &[
                "install_id",
                "context_id",
                "operation_id",
                "decision",
                "expected_revision",
                "public_session",
            ],
            "app_assistant_permission_revoke" => &[
                "install_id",
                "context_id",
                "permission_id",
                "expected_revision",
            ],
            "app_assistant_permission_block" => {
                &["install_id", "context_id", "action_id", "resource_id"]
            }
            _ => return Err(Error::rejected("unknown assistant operator method")),
        };
        exact(params, allowed)?;
        let install = required_str(params, "install_id")?;
        let context = required_str(params, "context_id")?;
        self.store.app_context_proof(install, context)?;
        let records = RecordStore::open(&self.state_dir, install)?;
        match method {
            "app_assistant_actions_operator" => {
                let (digest, descriptor) = install_descriptor(self, install)?;
                let mut actions = Vec::new();
                for row in descriptor["actions"].as_array().into_iter().flatten() {
                    if let Some(id) = row["id"].as_str() {
                        if let Some(meta) = crate::app_assistant::registered_action(id) {
                            actions.push(json!({"id":id,"description":row["description"],"input_schema":meta.input_schema,"effect":meta.effect,"confirmation":meta.confirmation,"availability":"available"}));
                        }
                    }
                }
                actions.extend(
                    super::super::app_record_actions_rpc::declared_record_actions(self, install)?,
                );
                Ok(
                    json!({"contract":crate::issue::app_assistant::CONTRACT,"actions":actions,"descriptor_digest":digest}),
                )
            }
            "app_assistant_operation_operator_show" => {
                let operation = records
                    .app_assistant_operation_get(required_str(params, "operation_id")?, context)?;
                let operation = normalize_interrupted_operation(&records, context, operation)?;
                Ok(json!({"operation":operation}))
            }
            "app_assistant_operations" => {
                let mut operations = records.app_assistant_operations_list(context, 100)?;
                for operation in &mut operations {
                    *operation =
                        normalize_interrupted_operation(&records, context, operation.clone())?;
                }
                Ok(json!({"operations":operations}))
            }
            "app_assistant_permissions" => {
                Ok(json!({"permissions":records.app_assistant_permissions_list(context)?}))
            }
            "app_assistant_permission_revoke" => {
                let revision = params
                    .get("expected_revision")
                    .and_then(Value::as_i64)
                    .filter(|v| *v > 0)
                    .ok_or_else(|| {
                        Error::rejected("expected permission revision must be positive")
                    })?;
                Ok(
                    json!({"permission":records.app_assistant_permission_revoke(context, required_str(params,"permission_id")?, revision)?}),
                )
            }
            "app_assistant_permission_block" => {
                let action = required_str(params, "action_id")?;
                let resource = required_str(params, "resource_id")?;
                if action != "customer.tags.update" {
                    return Err(Error::rejected(
                        "only customer.tags.update supports a standing block",
                    ));
                }
                records.app_record_show(context, resource)?;
                let (descriptor_digest, descriptor) = install_descriptor(self, install)?;
                if !descriptor["actions"]
                    .as_array()
                    .is_some_and(|actions| actions.iter().any(|a| a["id"].as_str() == Some(action)))
                {
                    return Err(Error::rejected(
                        "action is not declared by this installation",
                    ));
                }
                let meta = crate::app_assistant::registered_action(action)
                    .ok_or_else(|| Error::rejected("unknown assistant action"))?;
                let digest = grant_digest(action, &meta, &descriptor_digest);
                let permission_id = uuid::Uuid::new_v4().to_string();
                let permission =
                    records.app_assistant_permission_save(AssistantPermissionWrite {
                        permission_id: &permission_id,
                        context,
                        action_id: action,
                        resource_id: resource,
                        effect: "deny",
                        semantics_digest: &digest,
                        scope_label: "This customer is blocked for tag updates",
                        sealed_human: None,
                    })?;
                Ok(json!({"permission":permission}))
            }
            "app_assistant_decision" => {
                let human = decision_human(self, params, peer_pid)?;
                self.decide_assistant_operation(&records, install, context, params, human.as_ref())
            }
            _ => Err(Error::rejected("unknown assistant operator method")),
        }
    }

    fn decide_assistant_operation(
        self: &Arc<Self>,
        records: &RecordStore,
        install: &str,
        context: &str,
        params: &Value,
        human: Option<&Value>,
    ) -> Result<Value> {
        let operation_id = required_str(params, "operation_id")?;
        let decision = required_str(params, "decision")?;
        if !matches!(decision, "allow_once" | "allow_always" | "deny") {
            return Err(Error::rejected(
                "assistant decision must be allow_once, allow_always or deny",
            ));
        }
        let expected = params
            .get("expected_revision")
            .and_then(Value::as_i64)
            .filter(|v| *v > 0)
            .ok_or_else(|| Error::rejected("expected operation revision must be positive"))?;
        let op = records.app_assistant_operation_get(operation_id, context)?;
        if op["status"].as_str() != Some("pending_permission")
            || op["revision"].as_i64() != Some(expected)
        {
            return Err(Error::rejected(
                "assistant operation is not pending at the expected revision",
            ));
        }
        // CAD-1869 item 8: "Always allow" only where the card offered it.
        if decision == "allow_always"
            && op.pointer("/permission_request/allow_always") != Some(&json!(true))
        {
            return Err(Error::rejected(
                "this request did not offer Always allow; allow it once or deny it",
            ));
        }
        if decision == "deny" {
            let result = records.app_assistant_operation_set(AssistantOperationUpdate {
                operation_id,
                context,
                expected_revision: expected,
                status: "denied",
                summary: if op["action_id"] == "media.refine.prepare" {
                    "Denied; no image edit was started"
                } else {
                    "Denied; no customer change was made"
                },
                result: &Value::Null,
                resource_refs: &Value::Array(vec![]),
                permission_request: &Value::Null,
                error: None,
            })?;
            return Ok(json!({"operation":result}));
        }
        let action = required_str(&op, "action_id")?;
        // CAD-1415: a declared record action executes only as allow-once.
        if crate::app_assistant::registered_action(action).is_none() {
            if decision != "allow_once" {
                return Err(Error::rejected("record actions are allowed one time only"));
            }
            return super::super::app_record_actions_rpc::decide_record_action(
                self,
                records,
                install,
                context,
                &op,
                operation_id,
                expected,
            );
        }
        if action != "customer.tags.update"
            && action != "media.refine.prepare"
            && !is_paid_social(action)
        {
            return Err(Error::rejected(
                "no operator decision handler is registered for this action",
            ));
        }
        let (descriptor_digest, descriptor) = install_descriptor(self, install)?;
        if !descriptor["actions"]
            .as_array()
            .is_some_and(|actions| actions.iter().any(|a| a["id"].as_str() == Some(action)))
        {
            return Err(Error::rejected(
                "action is no longer declared by this installation",
            ));
        }
        let meta = crate::app_assistant::registered_action(action)
            .ok_or_else(|| Error::rejected("unknown assistant action"))?;
        let input = op
            .get("_input")
            .cloned()
            .ok_or_else(|| Error::rejected("assistant operation input is unavailable"))?;
        crate::app_assistant::validate_input(&meta.input_schema, &input)?;
        let operation_digest = crate::store::app_runs::material_digest(
            &json!({"contract":crate::issue::app_assistant::CONTRACT,"action":action,"schema":meta.input_schema,"handler_version":meta.handler_version,"descriptor_digest":descriptor_digest,"input":input}),
        );
        if op.get("_operation_digest").and_then(Value::as_str) != Some(operation_digest.as_str()) {
            return Err(Error::rejected(
                "assistant action semantics changed; permission must be requested again",
            ));
        }
        if action == "media.refine.prepare" {
            if decision == "allow_always" {
                self.refine_grant_save(
                    records,
                    context,
                    &grant_digest(action, &meta, &descriptor_digest),
                    human,
                )?;
            }
            return self.refine_run(
                records,
                install,
                context,
                &op,
                human,
                params.get("public_session").and_then(Value::as_str),
            );
        }
        if is_paid_social(action) {
            // CAD-1852: "Always allow" is the operator's standing grant for
            // this action in this installation. Only this operator-proofed
            // decide path writes it; an agent turn only reads it.
            if decision == "allow_always" {
                records.app_assistant_permission_save(AssistantPermissionWrite {
                    permission_id: &uuid::Uuid::new_v4().to_string(),
                    context,
                    action_id: action,
                    resource_id: super::super::app_assistant_social::STANDING_RESOURCE,
                    effect: "allow",
                    semantics_digest: &grant_digest(action, &meta, &descriptor_digest),
                    scope_label: if action == "social.posts.fetch" {
                        "Reading Instagram posts — this installation"
                    } else {
                        "Drafting posts — this installation"
                    },
                    sealed_human: None,
                })?;
            }
            return self.social_run(records, install, context, &op, &input);
        }
        let customer = required_str(&input, "customer_id")?;
        let preview = op
            .pointer("/permission_request/preview")
            .ok_or_else(|| Error::rejected("assistant permission preview is unavailable"))?;
        let current = records.app_record_show(context, customer)?;
        let revision = current
            .pointer("/record/revision")
            .and_then(Value::as_i64)
            .ok_or_else(|| Error::rejected("customer record revision unavailable"))?;
        if Some(revision) != preview.get("expected_revision").and_then(Value::as_i64)
            || current.pointer("/record/profile/tags") != preview.get("before_tags")
            || input.get("tags") != preview.get("after_tags")
        {
            return Err(Error::rejected(
                "customer changed since permission preview; review the updated impact",
            ));
        }
        let pinned = grant_digest(action, &meta, &descriptor_digest);
        let existing = records.app_assistant_permission_find(context, action, customer, "deny")?;
        if existing
            .as_ref()
            .is_some_and(|p| p["state"].as_str() == Some("active"))
        {
            return Err(Error::rejected("this action is blocked for this customer"));
        }
        let mut profile =
            crate::store::app_records::CustomerProfile::parse(&current["record"]["profile"])
                .map_err(|_| Error::rejected("customer profile cannot be safely updated"))?;
        profile.tags = serde_json::from_value(input["tags"].clone())
            .map_err(|_| Error::rejected("customer tags are invalid"))?;
        let updated = records.app_record_update(context, customer, revision, &profile, None)?;
        if decision == "allow_always" {
            let permission_id = uuid::Uuid::new_v4().to_string();
            let scope_label = format!(
                "{} — this installation, this customer",
                preview["customer_label"].as_str().unwrap_or("Customer")
            );
            records.app_assistant_permission_save(AssistantPermissionWrite {
                permission_id: &permission_id,
                context,
                action_id: action,
                resource_id: customer,
                effect: "allow",
                semantics_digest: &pinned,
                scope_label: &scope_label,
                sealed_human: None,
            })?;
        }
        let result = records.app_assistant_operation_set(AssistantOperationUpdate {
            operation_id,
            context,
            expected_revision: expected,
            status: "succeeded",
            summary: "Updated tags on one customer",
            result: &json!({"customer_id":customer,"tags":updated.pointer("/record/profile/tags").cloned().unwrap_or(json!([])),"revision":updated.pointer("/record/revision")}),
            resource_refs: &json!([{"kind":"customer","id":customer,"label":preview["customer_label"]}]),
            permission_request: &Value::Null,
            error: None,
        })?;
        Ok(json!({"operation":result}))
    }

    /// CAD-1868: save the refine standing grant, sealed to the human who
    /// decided it. Only the operator-proofed decide path calls this. A public
    /// owner's grant stores that owner's board session; a local operator's
    /// grant stores the explicit local marker, only on a Standalone board.
    fn refine_grant_save(
        &self,
        records: &RecordStore,
        context: &str,
        digest: &str,
        human: Option<&Value>,
    ) -> Result<()> {
        let (sealed, scope_label) = match human {
            Some(human) => {
                let sealed = json!({"sub":human["sub"],"company":human["company"],
                    "session":human["session"],"role":human["role"],"display":human["display"]});
                if !public_grant_human(&sealed) {
                    return Err(Error::rejected(
                        "the board owner's session cannot carry a standing grant",
                    ));
                }
                (
                    sealed.to_string(),
                    "Refining library images — while you stay signed in on this board",
                )
            }
            None if !self.membership_standalone() => {
                return Err(Error::rejected(
                    "Always allow on a hosted board needs the signed-in board owner",
                ));
            }
            None => (
                LOCAL_OPERATOR_GRANT.to_owned(),
                "Refining library images — this installation",
            ),
        };
        records.app_assistant_permission_save(AssistantPermissionWrite {
            permission_id: &uuid::Uuid::new_v4().to_string(),
            context,
            action_id: "media.refine.prepare",
            resource_id: super::super::app_assistant_social::STANDING_RESOURCE,
            effect: "allow",
            semantics_digest: digest,
            scope_label,
            sealed_human: Some(&sealed),
        })?;
        Ok(())
    }

    /// The local-operator marker is honoured only on a Standalone board, an
    /// allowlist: hosted (`Native`) and `RequiredUnavailable` both refuse.
    fn membership_standalone(&self) -> bool {
        matches!(
            self.auth.membership_mode,
            super::super::public_membership::MembershipMode::Standalone
        )
    }

    /// CAD-1868: the refine standing grant as an agent turn may use it now.
    /// The stored human is re-proven here, at run time: a public owner through
    /// the unchanged `fresh_run_human`, the local marker only while the board
    /// is Standalone. A missing, malformed or lapsed human pauses the grant.
    fn refine_grant(
        &self,
        records: &RecordStore,
        install: &str,
        context: &str,
    ) -> Result<RefineGrant> {
        let action = "media.refine.prepare";
        let (descriptor_digest, _) = install_descriptor(self, install)?;
        let meta = crate::app_assistant::registered_action(action)
            .ok_or_else(|| Error::rejected("unknown assistant action"))?;
        let pinned = grant_digest(action, &meta, &descriptor_digest);
        let Some(grant) = records
            .app_assistant_permission_find(
                context,
                action,
                super::super::app_assistant_social::STANDING_RESOURCE,
                "allow",
            )?
            .filter(|p| {
                p["state"].as_str() == Some("active")
                    && p["semantics_digest"].as_str() == Some(pinned.as_str())
            })
        else {
            return Ok(RefineGrant::None);
        };
        let stored =
            records.app_assistant_permission_sealed_human(context, required_str(&grant, "id")?)?;
        if stored.as_deref() == Some(LOCAL_OPERATOR_GRANT) {
            return Ok(if self.membership_standalone() {
                RefineGrant::Local
            } else {
                RefineGrant::Paused
            });
        }
        Ok(
            match stored.and_then(|text| serde_json::from_str::<Value>(&text).ok()) {
                Some(human) if public_grant_human(&human) => {
                    if self.fresh_run_human(&human).is_ok() {
                        RefineGrant::Owner(human)
                    } else {
                        RefineGrant::Paused
                    }
                }
                _ => RefineGrant::Paused,
            },
        )
    }

    /// Park a reference-edit quote. Under a usable standing grant the edit
    /// then runs sealed to the grant's human; otherwise the card waits.
    pub(super) fn refine_request_permission(
        self: &Arc<Self>,
        records: &RecordStore,
        install: &str,
        context: &str,
        message_id: &str,
        operation_id: &str,
        input: &Value,
    ) -> Result<Value> {
        let (asset_id, revision, sha256, instructions) = refine_input(input)?;
        self.refine_turn_pin(message_id, asset_id, revision, sha256)?;
        let (original, title) = self.refine_source_current(asset_id, revision, sha256)?;
        let (slot, quote) = self.refine_quote(install, context, asset_id, revision, sha256)?;
        let micros = quote["total_price_micros"]
            .as_u64()
            .ok_or_else(|| Error::rejected("reference-edit quote is missing its price"))?;
        let model = crate::platform::agenticos_external::reviewed_image_model();
        let reason = "Review one library image reference edit. The card freezes the source pin, instructions and model. The price shown is an estimate. Charged once. The source stays unchanged.";
        let grant = self.refine_grant(records, install, context)?;
        let parked = records
            .app_assistant_operation_set(crate::store::app_records::AssistantOperationUpdate {
                operation_id,
                context,
                expected_revision: 1,
                status: "pending_permission",
                summary: if matches!(grant, RefineGrant::Paused) {
                    "Always allow is paused; review this reference edit"
                } else {
                    "Review this reference edit before it costs anything"
                },
                result: &Value::Null,
                resource_refs: &json!([{"kind":"media","id":asset_id,"label":"Library image"}]),
                permission_request: &json!({
                    "reason": reason,
                    "scope": {"install_id":install,"context_id":context,"action_id":"media.refine.prepare","resource_id":asset_id},
                    "allow_always": true,
                    // The grant's real lifetime, so the button states it
                    // (CAD-1868): a Standalone board's local operator grants
                    // for this installation; a hosted owner's grant lapses
                    // with that board session.
                    "allow_always_scope": if self.membership_standalone() { "installation" } else { "session" },
                    "preview_kind": "media_refine",
                    "preview": {
                        "asset_id": asset_id,
                        "revision": revision,
                        "sha256": sha256,
                        "title": title,
                        "artifact_ref": original.reference(),
                        "instructions": instructions,
                        "workflow": "refine-image",
                        "slot": slot,
                        "model": model,
                        "quote": quote,
                        "estimate_micros": micros,
                        "currency": "USD",
                        "allow_once": true,
                    },
                }),
                error: None,
            })?;
        let human = match grant {
            RefineGrant::None | RefineGrant::Paused => {
                return Ok(json!({"operation": public_operation(parked)}))
            }
            RefineGrant::Local => None,
            RefineGrant::Owner(human) => Some(human),
        };
        let private = records.app_assistant_operation_get(operation_id, context)?;
        match self.refine_run(records, install, context, &private, human.as_ref(), None) {
            Ok(done) => Ok(done),
            // Refused before the run was submitted (lapsed owner, changed
            // source or tool): the card stays parked for the operator.
            Err(_) => {
                let current = records.app_assistant_operation_get(operation_id, context)?;
                Ok(json!({"operation": public_operation(current)}))
            }
        }
    }

    fn refine_source_current(
        &self,
        asset_id: &str,
        revision: i64,
        sha256: &str,
    ) -> Result<(crate::store::app_media::MediaOriginalProof, String)> {
        // CAD-2078 decision: this is not a display consumer. The refine
        // edit sends the retained PROVIDER original artifact as the source
        // reference, so an imported workspace asset — which has custody
        // bytes and no provider original — is refused BY THIS CALL below;
        // it protects against submitting a reference the provider cannot
        // fetch.
        let image = self.store.app_media_context_image(asset_id)?;
        let original = image.original;
        let hex = sha256
            .strip_prefix("sha256:")
            .filter(|hex| hex.len() == 64)
            .ok_or_else(|| Error::rejected("library image digest is not canonical"))?;
        let reference_ok = original
            .reference
            .split_once('.')
            .is_some_and(|(job, digest)| {
                digest == hex && job.starts_with("med_") && !original.reference().contains("://")
            });
        if image.asset.revision != revision || original.sha256() != sha256 || !reference_ok {
            return Err(Error::rejected(
                "producer reference is not the retained original artifact",
            ));
        }
        self.with_media_source_current(&original, || Ok(()))?;
        Ok((original, image.asset.title))
    }

    fn refine_quote(
        &self,
        install: &str,
        context: &str,
        asset_id: &str,
        revision: i64,
        sha256: &str,
    ) -> Result<(String, Value)> {
        let _ = (asset_id, revision, sha256);
        let pm = self.pm_at(&self.pm_dir()?)?;
        let (slot, request) = workspace::with_runtime_snapshot(&pm, install, |row, files| {
            let _custody = self
                .platform_custody_lock
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            let _release = self
                .app_screen
                .app_release_lock
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            let manifest = crate::issue::app::parse_manifest(
                files
                    .get("app.md")
                    .ok_or_else(|| Error::rejected("installation manifest unavailable"))?,
            )?;
            let text = files
                .get("workflows/refine-image.md")
                .ok_or_else(|| Error::rejected("this installation has no refine-image workflow"))?;
            let template = crate::issue::workflow::parse_template(text)
                .map_err(|_| Error::rejected("refine-image declarations refused"))?;
            if template.execution != crate::issue::workflow::Execution::Host {
                return Err(Error::rejected("refine-image must run on the host"));
            }
            let expected = [
                "library_asset_id",
                "library_revision",
                "library_sha256",
                "instructions",
            ];
            let inputs_ok = template.input_order.len() == expected.len()
                && template.inputs.len() == expected.len()
                && template
                    .input_order
                    .iter()
                    .zip(expected)
                    .all(|(got, want)| got == want)
                && expected.iter().all(|name| {
                    template.inputs.get(*name).is_some_and(|spec| {
                        !spec.optional
                            && spec.kind.is_none()
                            && spec.default.is_none()
                            && !spec.context_default
                    })
                });
            if !inputs_ok {
                return Err(Error::rejected(
                    "refine-image inputs must be the four required strings library_asset_id, library_revision, library_sha256, instructions",
                ));
            }
            let slots: Vec<&str> = template
                .capability_slots
                .iter()
                .filter(|slot| {
                    manifest.capabilities.get(*slot).is_some_and(|need| {
                        need.capability == "media.generate" && need.effect == "draft"
                    })
                })
                .map(String::as_str)
                .collect();
            let [slot] = slots.as_slice() else {
                return Err(Error::rejected(
                    "refine-image must declare one media.generate draft slot",
                ));
            };
            let proof = self
                .app_binding_live(install, Some(context), slot, row, files)?
                .ok_or_else(|| Error::rejected("capability binding is absent — finish setup"))?;
            Ok((
                (*slot).to_owned(),
                self.prepare_app_capability_quote(&proof)?.reference_edit(),
            ))
        })?;
        let quote = request.fetch()?;
        if !quote.valid() || quote.currency != "USD" || quote.units != 1 {
            return Err(Error::rejected(
                "reference-edit quote is outside the reviewed price bound",
            ));
        }
        Ok((slot, json!(quote)))
    }

    fn refine_run(
        self: &Arc<Self>,
        records: &RecordStore,
        install: &str,
        context: &str,
        op: &Value,
        human: Option<&Value>,
        public_session: Option<&str>,
    ) -> Result<Value> {
        let operation_id = required_str(op, "id")?;
        let input = op
            .get("_input")
            .ok_or_else(|| Error::rejected("assistant operation input is unavailable"))?;
        let expected = op["revision"]
            .as_i64()
            .ok_or_else(|| Error::rejected("assistant operation revision is unavailable"))?;
        let preview = op
            .pointer("/permission_request/preview")
            .ok_or_else(|| Error::rejected("assistant permission preview is unavailable"))?;
        let (asset_id, revision, sha256, instructions) = refine_input(input)?;
        if op.pointer("/permission_request/preview_kind") != Some(&json!("media_refine"))
            || !op
                .pointer("/permission_request/allow_always")
                .is_some_and(Value::is_boolean)
            || preview["asset_id"] != asset_id
            || preview["revision"] != revision
            || preview["sha256"] != sha256
            || preview["instructions"] != instructions
            || preview["workflow"] != "refine-image"
            || preview["model"] != crate::platform::agenticos_external::reviewed_image_model()
            || preview["currency"] != "USD"
            || preview["allow_once"] != true
        {
            return Err(Error::rejected(
                "the library image changed since the price was shown",
            ));
        }
        let (original, title) = self.refine_source_current(asset_id, revision, sha256)?;
        if preview["title"] != title || preview["artifact_ref"] != original.reference() {
            return Err(Error::rejected(
                "producer reference changed since the price was shown",
            ));
        }
        let (slot, live) = self.refine_quote(install, context, asset_id, revision, sha256)?;
        // The live quote is the run's `max_charge_minor`; the estimate on the
        // card is not compared with it (CAD-1852).
        if slot != preview["slot"].as_str().unwrap_or("") {
            return Err(Error::rejected(
                "the image tool changed since the card was shown",
            ));
        }
        let mut params = json!({
            "install_id": install,
            "context_id": context,
            "workflow": "refine-image",
            "request_id": operation_id,
            "inputs": {
                "library_asset_id": asset_id,
                "library_revision": revision.to_string(),
                "library_sha256": sha256,
                "instructions": instructions,
            }
        });
        // Reuse the verified public approver's native session for creator
        // attribution and saved-account ownership, not the local operator fallback.
        if let Some(token) = public_session {
            params["token"] = json!(token);
            params["origin"] = json!("public");
        }
        let expected_quote = json!({slot: live});
        // CAD-1868: a human with no browser credential is the sealed owner of
        // a refine standing grant (an agent turn); the run acts as that owner.
        // A decide always relays its credential with its human.
        let sealed_grant = human.is_some() && public_session.is_none();
        let created =
            self.create_app_run_as(&params, None, Some(&expected_quote), human, sealed_grant)?;
        let run_id = created["id"]
            .as_str()
            .ok_or_else(|| Error::rejected("image run id is missing"))?
            .to_owned();
        let digest = created["snapshot_digest"]
            .as_str()
            .ok_or_else(|| Error::rejected("image run digest is missing"))?
            .to_owned();
        if created["state"] == "awaiting_approval" {
            self.with_app_run_current(&run_id, |bundle| {
                self.store
                    .app_run_decide_as(&run_id, Some(&digest), false, Some(bundle), human)
            })?;
        }
        let pinned = json!({"run_id": run_id, "source_asset_id": asset_id});
        records.app_assistant_operation_set(
            crate::store::app_records::AssistantOperationUpdate {
                operation_id,
                context,
                expected_revision: expected,
                status: "running",
                summary: "Submitting the reference edit",
                result: &pinned,
                resource_refs: &json!([{"kind":"media","id":asset_id,"label":"Library image"}]),
                permission_request: &Value::Null,
                error: None,
            },
        )?;
        let outcome = self.refine_dispatch(&run_id, human);
        self.refine_finish(records, context, op, expected + 1, &run_id, outcome)
    }

    pub(super) fn refine_resume(
        self: &Arc<Self>,
        records: &RecordStore,
        _install: &str,
        context: &str,
        message_id: &str,
        op: &Value,
    ) -> Result<Value> {
        let run_id = op["result"]["run_id"]
            .as_str()
            .ok_or_else(|| Error::rejected("reference edit run is not pinned"))?
            .to_owned();
        let input = op
            .get("_input")
            .ok_or_else(|| Error::rejected("assistant operation input is unavailable"))?;
        let (asset_id, revision, sha256, _) = refine_input(input)?;
        self.refine_turn_pin(message_id, asset_id, revision, sha256)?;
        self.refine_source_current(asset_id, revision, sha256)?;
        let expected = op["revision"]
            .as_i64()
            .ok_or_else(|| Error::rejected("assistant operation revision is unavailable"))?;
        // Acting human stays unset: dispatch re-reads the sealed approver.
        let outcome = self.refine_dispatch(&run_id, None);
        self.refine_finish(records, context, op, expected, &run_id, outcome)
    }

    fn refine_dispatch(&self, run_id: &str, acting: Option<&Value>) -> Result<Value> {
        let shown = self.store.app_run_show(run_id)?;
        if shown["state"] == "succeeded" {
            return Ok(shown);
        }
        self.dispatch_app_run_as(run_id, acting)
    }

    /// The invoking message's one durable library pin. Caller image fields
    /// are not authority; they must equal this stored selector.
    fn refine_turn_pin(
        &self,
        message_id: &str,
        asset_id: &str,
        revision: i64,
        sha256: &str,
    ) -> Result<()> {
        let pinned = self.store.message_media_refs(message_id)?;
        let rows = pinned
            .as_ref()
            .and_then(Value::as_array)
            .filter(|rows| rows.len() == 1)
            .ok_or_else(|| {
                Error::rejected(
                    "refinement needs exactly one library image on the invoking message",
                )
            })?;
        let row = rows[0].as_object().filter(|row| {
            row.len() == 3
                && row.contains_key("asset_id")
                && row.contains_key("revision")
                && row.contains_key("sha256")
        });
        let Some(row) = row else {
            return Err(Error::rejected(
                "refinement image pin is not a durable library reference",
            ));
        };
        if row["asset_id"].as_str() != Some(asset_id)
            || row["revision"].as_i64() != Some(revision)
            || row["sha256"].as_str() != Some(sha256)
        {
            return Err(Error::rejected(
                "refinement source is not the library image pinned to this turn",
            ));
        }
        Ok(())
    }

    fn refine_finish(
        &self,
        records: &RecordStore,
        context: &str,
        op: &Value,
        expected: i64,
        run_id: &str,
        outcome: Result<Value>,
    ) -> Result<Value> {
        use crate::store::app_records::AssistantOperationUpdate as Update;
        let operation_id = required_str(op, "id")?;
        let input = op
            .get("_input")
            .ok_or_else(|| Error::rejected("assistant operation input is unavailable"))?;
        let asset_id = required_str(input, "asset_id")?;
        let sha256 = required_str(input, "sha256")?;
        let failure = outcome.as_ref().err().map(ToString::to_string);
        let (status, summary, result, error) = match outcome {
            Ok(run) => {
                let linked = self.store.app_media_lineage_for_run(run_id)?;
                let matched = linked.as_ref().is_some_and(|row| {
                    row["source_asset_id"] == asset_id && row["source_sha256"] == sha256
                });
                let body = json!({
                    "run_id": run_id,
                    "run_state": run["state"],
                    "source_asset_id": asset_id,
                    "result_asset_id": linked.as_ref().and_then(|row| row["asset_id"].as_str()),
                    "result_revision": linked.as_ref().and_then(|row| row["revision"].as_i64()),
                    "lineage": linked,
                });
                if run["state"] == "succeeded" && matched {
                    (
                        "succeeded",
                        "Retained a new image linked to the source".to_owned(),
                        body,
                        None,
                    )
                } else {
                    (
                        "unknown",
                        "The reference edit did not retain this run's linked image".to_owned(),
                        body,
                        Some("linked catalog image was not recorded for this run"),
                    )
                }
            }
            Err(error) => {
                let (status, summary) = refine_failure(&error);
                (
                    status,
                    summary.to_owned(),
                    json!({"run_id": run_id, "source_asset_id": asset_id}),
                    failure.as_deref(),
                )
            }
        };
        let done = records.app_assistant_operation_set(Update {
            operation_id,
            context,
            expected_revision: expected,
            status,
            summary: &summary,
            result: &result,
            resource_refs: &json!([{"kind":"media","id":asset_id,"label":"Library image"}]),
            permission_request: &Value::Null,
            error,
        })?;
        Ok(json!({"operation": public_operation(done)}))
    }
}

/// The stored human of a local operator's refine grant (CAD-1868). Honoured
/// only while the board is in Standalone membership mode.
const LOCAL_OPERATOR_GRANT: &str = r#"{"kind":"local_operator"}"#;

/// What an agent-turn refine may do under the standing grant.
enum RefineGrant {
    /// No active grant for the current action semantics: park the card.
    None,
    /// A grant exists but its human is missing, malformed or no longer
    /// current: park the card; never fall back to the operator.
    Paused,
    /// The local operator's grant on a Standalone board.
    Local,
    /// The public owner's grant, re-proven fresh just now.
    Owner(Value),
}

/// A public owner's sealed human: exactly the five fields `decision_human`
/// builds, with a non-empty sub, company and session.
fn public_grant_human(human: &Value) -> bool {
    human.as_object().is_some_and(|fields| {
        fields.len() == 5
            && ["sub", "company", "session"].iter().all(|key| {
                fields
                    .get(*key)
                    .and_then(Value::as_str)
                    .is_some_and(|value| !value.is_empty())
            })
            && fields.contains_key("role")
            && fields.contains_key("display")
    })
}

/// Canonical owner for a decision. Absent `public_session` is the
/// credential-less local operator. A present proof is re-read from the
/// daemon's own session row; frame human fields are not accepted.
fn decision_human(shared: &Shared, params: &Value, peer_pid: u32) -> Result<Option<Value>> {
    match params.get("public_session") {
        None => Ok(None),
        Some(_) => {
            if shared.slot_identity(peer_pid)?.is_some() {
                return Err(Error::rejected(
                    "agent connections cannot carry a board owner's proof",
                ));
            }
            Ok(shared.verified_owner_human(params)?.map(|human| {
                json!({
                    "sub": human["sub"],
                    "company": human["company"],
                    "session": human["session"],
                    "role": human["role"],
                    "display": human["display"],
                })
            }))
        }
    }
}

/// How a failed reference edit reads. A typed 402 inside the run is a known
/// non-execution with nothing charged (CAD-1868); it is checked before the
/// uncertain branch, because the run reports a provider refusal as
/// `provider`, not `rejected`.
pub(super) fn refine_failure(error: &Error) -> (&'static str, &'static str) {
    if assistant_error_is_out_of_credit(error) {
        ("failed", OUT_OF_CREDIT)
    } else if error.kind() != "rejected" {
        (
            "unknown",
            "Reference edit outcome is uncertain; retry reuses the same run",
        )
    } else {
        ("failed", "Reference edit was refused")
    }
}

fn refine_input(input: &Value) -> Result<(&str, i64, &str, &str)> {
    let asset_id = required_str(input, "asset_id")?;
    let revision = input["revision"]
        .as_i64()
        .filter(|revision| *revision >= 1)
        .ok_or_else(|| Error::rejected("library image revision must be positive"))?;
    let sha256 = required_str(input, "sha256")?;
    let hex = sha256.strip_prefix("sha256:").unwrap_or("");
    if sha256.len() != 71
        || hex.len() != 64
        || !hex
            .bytes()
            .all(|byte| byte.is_ascii_hexdigit() && !byte.is_ascii_uppercase())
    {
        return Err(Error::rejected("library image digest is not canonical"));
    }
    let instructions = required_str(input, "instructions")?;
    if instructions.trim().is_empty() {
        return Err(Error::rejected("reference instructions are blank"));
    }
    Ok((asset_id, revision, sha256, instructions))
}
