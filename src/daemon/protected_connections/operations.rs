use super::super::credential_entry_rpc::AgentCredentialIntent;
use super::executors::{load_openrouter_key, ProviderMaterial};
use super::support::{
    agenticos_provider_adapter, agenticos_read_destination, agenticos_read_request_body, digest,
    exactly_one_grant, fetch_openrouter_metadata, https_destination, ident, invalid_request,
    invoke_response, message_from_effect, now_epoch_ms, operation_not_granted, parse_dto,
    principal_binding_digest, random_uuid, refused, require_agenticos_membership,
    text_request_body, MODEL_MAX_OUTPUT, OPENROUTER_ENDPOINT, OPENROUTER_PROVIDER,
    OPENROUTER_ROUTING, QUOTE_READS_PER_PRINCIPAL, QUOTE_READS_PER_WORKSPACE, SMTP_PROVIDER,
};
use crate::error::{Error, Result};
use crate::protected_runtime::ops::RuntimeCaller;
use cadence_core::connection_dispatch::canonical::exact_byte_digest;
use cadence_core::connection_dispatch::dto::{
    validate_agenticos_read_policy_v1, AgentOperationV1, ConnectionInvokeV1,
    CredentialRequestArgsV1, DispatchStateV1, FallbackPolicyV1, HumanVerbV1, ModelQuoteV1,
    OperationKindV1, ParameterPolicyV1, QuoteArgsV1, ResolvedDestinationV1, ResultArgsV1,
    SendApprovalV1, SnapshotArgsV1, StageSendArgsV1, SNAPSHOT_LIFETIME_MS,
};
use cadence_core::connection_dispatch::primitives::{Counter, Digest, EpochMs, HttpsUrl, Revision};
use serde_json::{json, Value};

// ---------------------------------------------------------------------------
// Runtime operations
// ---------------------------------------------------------------------------

impl super::ProtectedConnections {
    pub(super) fn op_snapshot(&self, caller: &RuntimeCaller, args: &Value) -> Result<Value> {
        let args: SnapshotArgsV1 = parse_dto(args)?;
        if args.v != 1 {
            return Err(invalid_request());
        }
        let eligibility = self.eligibility_for(caller)?;
        let issued = self.issue_material(caller, &eligibility, args.manifest_id)?;
        Ok(json!({
            "snapshot": issued.snapshot,
            "loaded_receipt": issued.receipt,
        }))
    }

    pub(super) fn op_quote(&self, caller: &RuntimeCaller, args: &Value) -> Result<Value> {
        let args: QuoteArgsV1 = parse_dto(args)?;
        if args.v != 1 {
            return Err(invalid_request());
        }
        let eligibility = self.eligibility_for(caller)?;
        let loaded = self.load_for_operation(
            caller,
            &eligibility,
            &args.snapshot_id,
            &args.loaded_receipt_id,
        )?;
        let shared = self.shared()?;
        let authority = shared.store.protected_authority()?;
        let connection = shared
            .store
            .protected_connection_row(args.connection_id.as_str())?
            .ok_or_else(|| Error::invalid("not_found", "the selector is unavailable"))?;
        if connection.platform != OPENROUTER_PROVIDER {
            return Err(Error::invalid(
                "operation_not_granted",
                "the Connection does not grant this operation",
            ));
        }
        let binding = loaded
            .snapshot
            .connection_bindings
            .iter()
            .find(|binding| binding.connection_id == args.connection_id)
            .ok_or_else(|| {
                Error::invalid(
                    "loaded_state_mismatch",
                    "the Connection is not bound to the issued snapshot",
                )
            })?;
        if binding.credential_revision != args.expected_credential_revision
            || binding.authorization_revision != args.expected_authorization_revision
            || binding.credential_revision.get() as i64 != connection.credential_revision
        {
            return Err(Error::invalid(
                "stale_revision",
                "the credential or authorization revision changed",
            ));
        }
        let policy_row = shared
            .store
            .protected_policy_row(args.connection_id.as_str())?
            .ok_or_else(|| {
                Error::invalid(
                    "operation_not_granted",
                    "the Connection has no reviewed protected policy",
                )
            })?;
        if policy_row.state != "active"
            || !policy_row.policy.active
            || policy_row.credential_revision != connection.credential_revision
            || !policy_row
                .policy
                .allowed_operations
                .contains(&OperationKindV1::TextGenerate)
        {
            return Err(Error::invalid(
                "operation_not_granted",
                "the Connection does not grant this operation",
            ));
        }
        if !policy_row.policy.allowed_models.contains(&args.model) {
            return Err(Error::invalid(
                "operation_not_granted",
                "the Connection does not grant this model",
            ));
        }
        let capability = loaded
            .snapshot
            .capabilities
            .iter()
            .find(|capability| capability.capability_id == args.capability_id)
            .ok_or_else(|| {
                Error::invalid("capability_unavailable", "the capability is not available")
            })?;
        if capability.operation != OperationKindV1::TextGenerate
            || capability.connection_scope != args.connection_id
        {
            return Err(Error::invalid(
                "capability_unavailable",
                "the capability is not available",
            ));
        }
        let grants = shared.store.protected_grants(
            caller.agent_uid(),
            &connection.platform,
            &connection.account,
        )?;
        let grant = exactly_one_grant(&grants, caller.agent_uid())?;
        let role_policy = shared.store.protected_role_model_policy()?;
        cadence_core::connection_dispatch::pi_model_decision(
            grant.role,
            &args.model,
            role_policy.as_ref(),
        )
        .map_err(|_| {
            Error::invalid(
                "operation_not_granted",
                "the model is not allowed for this agent role",
            )
        })?;
        let scope = policy_row
            .policy
            .data_scope(&args.data_scope_id)
            .ok_or_else(|| {
                Error::invalid("data_policy_refused", "the data scope is not approved")
            })?;
        if scope.source == cadence_core::connection_dispatch::dto::DataScopeSourceV1::CallerText
            && !scope.allow_caller_text
        {
            return Err(Error::invalid(
                "data_policy_refused",
                "the data scope is not approved",
            ));
        }
        // The metadata read has its OWN finite allowance, checked before any
        // network I/O.
        let now = now_epoch_ms()?.get();
        let (principal_reads, workspace_reads) = shared
            .store
            .protected_quote_counts(caller.session_binding(), now)?;
        if principal_reads >= QUOTE_READS_PER_PRINCIPAL
            || workspace_reads >= QUOTE_READS_PER_WORKSPACE
        {
            return Err(Error::invalid(
                "rate_limit",
                "the metadata read rate limit is reached",
            ));
        }
        let metadata = fetch_openrouter_metadata(args.model.as_str())?;
        let observed = std::cmp::max(now, authority.clock_floor_ms.get());
        let expires = observed
            .checked_add(SNAPSHOT_LIFETIME_MS)
            .ok_or_else(|| Error::invalid("clock_regression", "the clock is unusable"))?;
        let quote = ModelQuoteV1 {
            v: 1,
            quote_id: random_uuid()?,
            connection_id: args.connection_id.clone(),
            credential_revision: binding.credential_revision,
            authorization_revision: binding.authorization_revision,
            policy_revision: Revision::new(policy_row.policy_revision as u64)
                .map_err(|_| refused())?,
            provider_profile: policy_row.policy.provider_profile.clone(),
            routing_profile: ident(OPENROUTER_ROUTING)?,
            model: args.model.clone(),
            endpoints: vec![
                HttpsUrl::try_from(OPENROUTER_ENDPOINT.to_string()).map_err(|_| refused())?
            ],
            fallback: FallbackPolicyV1::Disallowed,
            parameters: ParameterPolicyV1::Required,
            service_tier: ident("default")?,
            metadata_digest: Digest::try_from(exact_byte_digest(&metadata.entry_bytes))
                .map_err(|_| refused())?,
            metadata_observed_ms: EpochMs::new(observed)
                .map_err(|_| Error::invalid("clock_regression", "the clock is unusable"))?,
            metadata_expires_ms: EpochMs::new(expires)
                .map_err(|_| Error::invalid("clock_regression", "the clock is unusable"))?,
            context_bound: Counter::new(metadata.context_bound).map_err(|_| {
                Error::invalid("pricing_unavailable", "the model bound is unusable")
            })?,
            max_output_bound: Counter::new(MODEL_MAX_OUTPUT as u64).map_err(|_| refused())?,
            price: metadata.price,
            privacy_policy: ident("provider-published")?,
            max_cost_micros: args.max_cost_micros,
        };
        cadence_core::connection_dispatch::dto::validate_model_quote_v1(&quote)
            .map_err(|_| Error::invalid("pricing_unavailable", "the quote is unusable"))?;
        shared.store.protected_put_quote(
            quote.clone(),
            caller.session_binding().to_string(),
            self.process_activation.clone(),
        )?;
        Ok(json!({"quote": quote}))
    }

    pub(super) fn op_stage_send(&self, caller: &RuntimeCaller, args: &Value) -> Result<Value> {
        let args: StageSendArgsV1 = parse_dto(args)?;
        if args.v != 1 {
            return Err(invalid_request());
        }
        let eligibility = self.eligibility_for(caller)?;
        let loaded = self.load_for_operation(
            caller,
            &eligibility,
            &args.snapshot_id,
            &args.loaded_receipt_id,
        )?;
        let shared = self.shared()?;
        let authority = shared.store.protected_authority()?;
        let connection = shared
            .store
            .protected_connection_row(args.connection_id.as_str())?
            .ok_or_else(|| Error::invalid("not_found", "the selector is unavailable"))?;
        if connection.platform != SMTP_PROVIDER {
            return Err(Error::invalid(
                "operation_not_granted",
                "the Connection does not grant this operation",
            ));
        }
        let binding = loaded
            .snapshot
            .connection_bindings
            .iter()
            .find(|binding| binding.connection_id == args.connection_id)
            .ok_or_else(|| {
                Error::invalid(
                    "loaded_state_mismatch",
                    "the Connection is not bound to the issued snapshot",
                )
            })?;
        if binding.credential_revision.get() as i64 != connection.credential_revision {
            return Err(Error::invalid(
                "stale_revision",
                "the credential revision changed",
            ));
        }
        let policy_row = shared
            .store
            .protected_policy_row(args.connection_id.as_str())?
            .ok_or_else(|| {
                Error::invalid(
                    "operation_not_granted",
                    "the Connection has no reviewed protected policy",
                )
            })?;
        if policy_row.state != "active"
            || !policy_row.policy.active
            || !policy_row
                .policy
                .allowed_operations
                .contains(&OperationKindV1::SmtpSend)
        {
            return Err(Error::invalid(
                "operation_not_granted",
                "the Connection does not grant this operation",
            ));
        }
        let capability = loaded
            .snapshot
            .capabilities
            .iter()
            .find(|capability| capability.capability_id == args.capability_id)
            .ok_or_else(|| {
                Error::invalid("capability_unavailable", "the capability is not available")
            })?;
        if capability.operation != OperationKindV1::SmtpSend
            || capability.connection_scope != args.connection_id
        {
            return Err(Error::invalid(
                "capability_unavailable",
                "the capability is not available",
            ));
        }
        let grants = shared.store.protected_grants(
            caller.agent_uid(),
            &connection.platform,
            &connection.account,
        )?;
        exactly_one_grant(&grants, caller.agent_uid())?;
        // The source is the EXISTING human-decided effect. Model text can
        // never approve it; a missing/declined/wrong row refuses.
        let effect = shared
            .store
            .effect_by_id(args.source_id.as_str())?
            .ok_or_else(|| {
                Error::invalid("approval_required", "a current human approval is required")
            })?;
        if effect.state != "decided"
            || effect.decision.is_none()
            || effect.platform != connection.platform
            || effect.account != connection.account
            || effect.source_hash.as_deref() != Some(args.expected_source_digest.as_str())
        {
            return Err(Error::invalid(
                "approval_required",
                "a current human approval is required",
            ));
        }
        let message = message_from_effect(&effect)?;
        let projection = self.smtp_projection(&connection)?;
        let content_digest = effect
            .source_hash
            .clone()
            .unwrap_or_else(|| exact_byte_digest(effect.input.to_string().as_bytes()));
        let body = crate::platform::smtp::assemble_frozen(
            &projection.sender_name,
            &projection.sender,
            &projection.host,
            &message,
            &content_digest,
        )?;
        let body_digest =
            Digest::try_from(exact_byte_digest(body.as_bytes())).map_err(|_| refused())?;
        let destination = ResolvedDestinationV1 {
            kind: cadence_core::connection_dispatch::dto::DestinationKindV1::Smtp,
            host: ident(&projection.host)?,
            port: Some(projection.port),
            path: None,
        };
        let destination_digest =
            cadence_core::connection_dispatch::dto::destination_digest_for(&destination);
        let key_id = ident(&connection.custody)?;
        let principal = self.agent_principal(caller, &eligibility, &loaded, &key_id)?;
        let principal_digest = principal_binding_digest(&principal.principal)?;
        let approval_id = ident(&format!(
            "apr-{}",
            exact_byte_digest(
                format!(
                    "{}|{}|{}|{}|{}",
                    caller.session_binding(),
                    args.source_id.as_str(),
                    args.connection_id.as_str(),
                    binding.credential_revision.get(),
                    binding.authorization_revision.get(),
                )
                .as_bytes()
            )
            .trim_start_matches("sha256:")
        ))?;
        let approval = SendApprovalV1 {
            approval_id: approval_id.clone(),
            connection_id: args.connection_id.clone(),
            source_id: args.source_id.clone(),
            source_digest: args.expected_source_digest.clone(),
            action: ident("smtp.send")?,
            principal_digest,
            credential_revision: binding.credential_revision,
            authorization_revision: binding.authorization_revision,
            policy_revision: Revision::new(policy_row.policy_revision as u64)
                .map_err(|_| refused())?,
            body_digest,
            destination_digest,
            policy_digest: Digest::try_from(policy_row.policy_digest.clone())
                .map_err(|_| refused())?,
            human_decision_ref: args.source_id.clone(),
            consumed_dispatch_id: None,
        };
        let principal_key = caller.session_binding().to_string();
        let source_id = args.source_id.clone();
        let staged = shared.store.protected_stage_send_approval(
            &authority.workspace_id,
            eligibility.owner_epoch,
            digest(
                "cadence-protected-management-binding-v1",
                &json!({
                    "kind": "stage_send",
                    "connection_id": args.connection_id.as_str(),
                    "source_id": args.source_id.as_str(),
                    "runtime_generation": eligibility.runtime_generation.get(),
                }),
            )?,
            approval,
            principal_key,
            message.to,
            body.into_bytes(),
            source_id.as_str().to_string(),
            args.connection_id.as_str().to_string(),
            binding.credential_revision,
            binding.authorization_revision,
        )?;
        Ok(json!({"approval": staged}))
    }

    pub(super) fn op_invoke(&self, caller: &RuntimeCaller, args: &Value) -> Result<Value> {
        let invoke: ConnectionInvokeV1 = parse_dto(args)?;
        if invoke.v != 1 {
            return Err(invalid_request());
        }
        let eligibility = self.eligibility_for(caller)?;
        let loaded = self.load_for_operation(
            caller,
            &eligibility,
            &invoke.snapshot_id,
            &invoke.loaded_receipt_id,
        )?;
        let shared = self.shared()?;
        let connection = shared
            .store
            .protected_connection_row(invoke.connection_id.as_str())?
            .ok_or_else(|| Error::invalid("not_found", "the selector is unavailable"))?;
        let binding = loaded
            .snapshot
            .connection_bindings
            .iter()
            .find(|binding| binding.connection_id == invoke.connection_id)
            .ok_or_else(|| {
                Error::invalid(
                    "loaded_state_mismatch",
                    "the Connection is not bound to the issued snapshot",
                )
            })?;
        if binding.credential_revision != invoke.expected_credential_revision
            || binding.authorization_revision != invoke.expected_authorization_revision
            || binding.credential_revision.get() as i64 != connection.credential_revision
        {
            return Err(Error::invalid(
                "stale_revision",
                "the credential or authorization revision changed",
            ));
        }
        let policy_row = shared
            .store
            .protected_policy_row(invoke.connection_id.as_str())?
            .ok_or_else(|| {
                Error::invalid(
                    "operation_not_granted",
                    "the Connection has no reviewed protected policy",
                )
            })?;
        let key_id = ident(&connection.custody)?;
        let principal = self.agent_principal(caller, &eligibility, &loaded, &key_id)?;
        let principal_digest = principal_binding_digest(&principal.principal)?;
        let material = match &invoke.operation {
            AgentOperationV1::TextGenerate(operation) => {
                let quote = shared
                    .store
                    .protected_quote(operation.quote_id.as_str())?
                    .ok_or_else(|| {
                        Error::invalid("pricing_unavailable", "the quote is unavailable")
                    })?;
                if shared
                    .store
                    .protected_quote_activation(operation.quote_id.as_str())?
                    .as_deref()
                    != Some(self.process_activation.as_str())
                {
                    return Err(Error::invalid(
                        "price_changed",
                        "the quote was observed by a previous process",
                    ));
                }
                if quote.connection_id != invoke.connection_id
                    || quote.credential_revision != binding.credential_revision
                    || quote.authorization_revision != binding.authorization_revision
                    || quote.policy_revision.get() as i64 != policy_row.policy_revision
                    || quote.model != operation.model
                    || quote.max_cost_micros != operation.max_cost_micros
                {
                    return Err(Error::invalid("price_changed", "the quote is stale"));
                }
                let endpoint = quote
                    .endpoints
                    .first()
                    .ok_or_else(|| Error::invalid("pricing_unavailable", "the quote is unusable"))?
                    .as_str();
                ProviderMaterial {
                    destination: https_destination(endpoint)?,
                    body: text_request_body(operation)?,
                    recipient: None,
                    approval_id: None,
                    key_id: key_id.clone(),
                    smtp_test_ca: None,
                }
            }
            AgentOperationV1::SmtpSend(operation) => {
                if connection.platform != SMTP_PROVIDER {
                    return Err(Error::invalid(
                        "operation_not_granted",
                        "the Connection does not grant this operation",
                    ));
                }
                let (approval, consumed, recipient, body) = shared
                    .store
                    .protected_approval_material(operation.approved_send_id.as_str())?
                    .ok_or_else(|| {
                        Error::invalid("approval_required", "a current human approval is required")
                    })?;
                if consumed.is_some()
                    || approval.connection_id != invoke.connection_id
                    || approval.credential_revision != binding.credential_revision
                    || approval.authorization_revision != binding.authorization_revision
                    || approval.policy_revision.get() as i64 != policy_row.policy_revision
                    || approval.principal_digest != principal_digest
                {
                    return Err(Error::invalid(
                        "approval_required",
                        "a current human approval is required",
                    ));
                }
                let projection = self.smtp_projection(&connection)?;
                ProviderMaterial {
                    destination: ResolvedDestinationV1 {
                        kind: cadence_core::connection_dispatch::dto::DestinationKindV1::Smtp,
                        host: ident(&projection.host)?,
                        port: Some(projection.port),
                        path: None,
                    },
                    body,
                    recipient: Some(recipient),
                    approval_id: Some(approval.approval_id.clone()),
                    key_id: key_id.clone(),
                    smtp_test_ca: shared.smtp_test_ca.clone(),
                }
            }
            // No reviewed human test-send record producer exists in this
            // profile, so the tag refuses truthfully rather than inventing a
            // record or running a second approval UI.
            AgentOperationV1::SmtpTestSend(_) => {
                return Err(Error::invalid(
                    "unsupported_verification",
                    "this profile has no reviewed human test-send record",
                ))
            }
            AgentOperationV1::AgenticosSearchConsoleReport(operation) => {
                if connection.platform != crate::platform::agenticos_provider::PLATFORM
                    || connection.scopes
                        != [crate::platform::agenticos_provider::SCOPE_DEDICATED_READ]
                {
                    return Err(operation_not_granted());
                }
                validate_agenticos_read_policy_v1(&policy_row.policy)
                    .map_err(|e| Error::invalid(e.code.as_str(), e.message))?;
                let read_policy = policy_row
                    .policy
                    .agenticos_read
                    .as_ref()
                    .ok_or_else(operation_not_granted)?;
                require_agenticos_membership(&shared, read_policy, &eligibility.workspace_id)?;
                if operation.site_url != read_policy.site_url {
                    return Err(Error::invalid(
                        "data_policy_refused",
                        "the requested site_url does not match the approved policy",
                    ));
                }
                ProviderMaterial {
                    destination: agenticos_read_destination()?,
                    body: agenticos_read_request_body(read_policy, operation)?,
                    recipient: None,
                    approval_id: None,
                    key_id: key_id.clone(),
                    smtp_test_ca: None,
                }
            }
        };
        Ok(invoke_response(
            self.dispatch(principal, invoke, loaded, material)?,
        ))
    }

    pub(super) fn op_result(&self, caller: &RuntimeCaller, args: &Value) -> Result<Value> {
        let args: ResultArgsV1 = parse_dto(args)?;
        if args.v != 1 {
            return Err(invalid_request());
        }
        let eligibility = self.eligibility_for(caller)?;
        let shared = self.shared()?;
        let principal_key = caller.session_binding().to_string();
        let row = shared.store.protected_reconcile(
            args.dispatch_id.as_str(),
            args.request_id.as_str(),
            &principal_key,
        )?;
        let Some(row) = row else {
            return Err(Error::invalid("not_found", "the selector is unavailable"));
        };
        if row.commit.runtime_generation != eligibility.runtime_generation {
            return Err(Error::invalid(
                "placement_changed",
                "the loaded runtime changed since the dispatch",
            ));
        }
        // Cached results are re-authorized against the CURRENT grant/policy.
        shared.store.protected_read_authorized(
            &principal_key,
            Some(caller.agent_uid()),
            row.commit.connection_id.as_str(),
        )?;
        let mut response = json!({
            "dispatch_id": row.commit.dispatch_id,
            "request_id": row.commit.request_id,
            "state": row.state,
            "receipt": row.receipt,
        });
        if row.state == DispatchStateV1::Unknown
            && row.commit.operation_kind == OperationKindV1::AgenticosSearchConsoleReport
        {
            let platform_lookup = match (
                load_openrouter_key(&shared, &row.commit),
                agenticos_provider_adapter(&shared),
            ) {
                (Ok(token), Ok(adapter)) => match adapter.lookup_dedicated_read(
                    token.as_bytes(),
                    row.commit.idempotency_key.as_str(),
                    crate::platform::agenticos_provider::SLUG_SEARCH_CONSOLE_REPORT,
                ) {
                    Ok(lookup) => json!({
                        "outcome": lookup.outcome,
                        "recorded": lookup.recorded,
                        "status": lookup.status,
                        "billing": lookup.billing,
                    }),
                    Err(_) => json!({"outcome": "unknown", "recorded": false}),
                },
                _ => json!({"outcome": "unknown", "recorded": false}),
            };
            response["platform_lookup"] = platform_lookup;
        }
        Ok(response)
    }

    pub(super) fn op_request(&self, caller: &RuntimeCaller, args: &Value) -> Result<Value> {
        let args: CredentialRequestArgsV1 = parse_dto(args)?;
        if args.v != 1 {
            return Err(invalid_request());
        }
        let eligibility = self.eligibility_for(caller)?;
        if eligibility.runtime_generation.get() != caller.runtime_generation() {
            return Err(Error::invalid(
                "placement_changed",
                "the loaded runtime changed",
            ));
        }
        let provider =
            crate::platform::connections::provider_identifier(&args.provider, "Provider")?;
        let verb = match args.verb {
            HumanVerbV1::Enroll => crate::store::credential_requests::CredentialVerb::Enroll,
            HumanVerbV1::Rotate => crate::store::credential_requests::CredentialVerb::Rotate,
            HumanVerbV1::Verify => crate::store::credential_requests::CredentialVerb::Verify,
        };
        if args.scopes.len() > 16
            || args.scopes.iter().any(|scope| {
                scope.is_empty()
                    || scope.len() > 64
                    || scope.bytes().any(|b| !(0x21..=0x7e).contains(&b))
            })
        {
            return Err(invalid_request());
        }
        let shape = match verb {
            crate::store::credential_requests::CredentialVerb::Enroll => Some(
                self.shared()?
                    .connection_descriptor(&provider)?
                    .enrollment_shapes
                    .first()
                    .cloned()
                    .ok_or_else(|| {
                        Error::invalid(
                            "capability_unavailable",
                            "the provider has no reviewed enrollment shape",
                        )
                    })?,
            ),
            _ => None,
        };
        let intent = AgentCredentialIntent {
            provider,
            verb,
            connection_id: args.connection_id,
            shape,
            scopes: args.scopes,
            expected_credential_revision: None,
            expected_authorization_revision: None,
        };
        let now = now_epoch_ms()?.get() as i64;
        let shared = self.shared()?;
        // The card must land in the chat this turn actually came from, so the
        // conversation is the broker's measured live task and its durable
        // message. The random runtime session binding is never a chat, and no
        // caller field can name one.
        let conversation = shared.native_model()?.conversation_for_turn(caller)?;
        let request = super::super::credential_entry_rpc::create_agent_credential_request(
            shared.as_ref(),
            caller.agent_uid(),
            &conversation,
            intent,
            now,
        )?;
        Ok(json!({
            "request": request.to_json(now),
            "status": request.status,
        }))
    }
}
