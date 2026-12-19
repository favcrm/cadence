use super::super::credential_entry_rpc::{
    BoundedSecretInputV1, EntryContextV1, EntryTargetV1, VerifiedHumanAttemptV1, NOT_READY,
};
use super::super::Shared;
use super::executors::InvokeOutcome;
use super::ProtectedConnections;
use super::ProtectedOwnerClient;
use crate::error::{Error, Result};
use crate::protected_runtime::ops::{OpsMethod, RuntimeCaller};
use cadence_core::connection_dispatch::canonical::material_digest_value;
use cadence_core::connection_dispatch::dto::{
    validate_resolved_destination_v1, AgenticosReadPolicyV1, AgenticosSearchConsoleReportV1,
    CurrencyV1, DestinationKindV1, DispatchCommitV1, DispatchStateV1, OutcomeKindV1,
    OutcomeResultV1, QuotePriceV1, ReasoningBillingV1, ReceiptResultV1, ResolvedDestinationV1,
    SettlementV1, SmtpVerifiedKindV1, SmtpVerifiedOutcomeV1, TextGenerateV1, ValidatedOutcomeV1,
};
use cadence_core::connection_dispatch::primitives::{
    parse_usd_decimal_to_pico, AgentUid, Digest, EpochMs, Ident, PicoUsd, Revision, UuidV1,
};
use cadence_core::connection_dispatch::{
    ErrorCodeV1, GrantStateV1, NativeBindingKindV1, NativeRuntimeBindingV1, NativeSessionV1,
    PrincipalBindingV1, PrincipalKindV1, RequesterV1, RuntimeBindingV1, UidGrantV1,
};
use serde_json::{json, Value};
use std::sync::Arc;

/// A completed dispatch is not necessarily a successful provider verification.
/// Preserve definitive refusal and ambiguity after the durable settlement.
pub(super) fn verification_result(settlement: SettlementV1) -> Result<Value> {
    if !settlement.fence
        && settlement.receipt.state == DispatchStateV1::Done
        && settlement.receipt.validate().is_ok()
        && matches!(
            &settlement.receipt.result,
            Some(ReceiptResultV1::SmtpVerified(result)) if result.verified
        )
    {
        return Ok(json!({"receipt": settlement.receipt, "fence": false}));
    }
    if !settlement.fence
        && settlement.receipt.state == DispatchStateV1::Refused
        && settlement.receipt.validate().is_ok()
    {
        return Err(Error::invalid(
            "provider_refused",
            "SMTP authentication was refused",
        ));
    }
    Err(Error::OutcomeUnknown(
        "SMTP verification outcome is unknown".to_string(),
    ))
}

pub(super) fn smtp_enrollment_metadata(
    enrollment: &crate::platform::smtp::SmtpEnrollment,
) -> String {
    json!({
        "host": &enrollment.host,
        "port": enrollment.port,
        "tls_mode": &enrollment.tls_mode,
        "username": &enrollment.username,
        "sender": &enrollment.sender,
        "sender_name": &enrollment.sender_name,
    })
    .to_string()
}

pub(super) fn default_scopes(provider: &str) -> Vec<String> {
    match provider {
        "smtp" => vec![crate::platform::smtp::SCOPE_EMAIL_SEND.to_string()],
        crate::platform::agenticos_provider::PLATFORM => {
            vec![crate::platform::agenticos_provider::SCOPE_DEDICATED_READ.to_string()]
        }
        _ => Vec::new(),
    }
}

pub(super) fn synthetic_record(attempt: &VerifiedHumanAttemptV1) -> crate::store::CredentialRecord {
    crate::store::CredentialRecord {
        connection_id: format!("conn-{}", uuid::Uuid::new_v4().simple()),
        credential_revision: 0,
        platform: attempt.provider().to_string(),
        account: attempt.target_id().to_string(),
        scopes: Vec::new(),
        fingerprint: String::new(),
        custody: String::new(),
        exchange: String::new(),
        enrolled_at: crate::store::now_public(),
        by: String::new(),
    }
}

pub(super) fn human_principal(
    attempt: &VerifiedHumanAttemptV1,
    owner_epoch: Revision,
    workspace_id: &str,
) -> Result<(RequesterV1, PrincipalBindingV1)> {
    let human_uid = human_agent_uid(attempt.entry_session_binding())?;
    // The human entry session is created fresh for this attempt: its session,
    // session-authority, enrollment and agent generations are all the actual
    // first generation, not a borrowed agent runtime generation.
    let session_generation = ProtectedConnections::human_session_generation()?;
    let requester = RequesterV1 {
        agent_uid: human_uid.clone(),
        session_binding_id: UuidV1::try_from(attempt.attempt_id().to_string())
            .map_err(|_| Error::invalid("request_changed", "the attempt id changed"))?,
        runtime_generation: session_generation,
    };
    let principal = PrincipalBindingV1 {
        custody_domain: ident("local")?,
        workspace_id: ident(workspace_id)?,
        kind: PrincipalKindV1::Human,
        principal_id: ident(attempt.entry_session_binding())?,
        agent_uid: human_uid,
        alias: None,
        native_session: Some(NativeSessionV1 {
            session_id: ident(attempt.entry_session_binding())?,
            generation: session_generation,
        }),
        session_authority_ref: None,
        session_generation: Some(session_generation),
        conversation_generation: None,
        enrollment_generation: session_generation,
        binding: RuntimeBindingV1::Native(NativeRuntimeBindingV1 {
            kind: NativeBindingKindV1::Native,
            launch_digest: digest(
                "cadence-protected-human-launch-v1",
                &json!({
                    "workspace": workspace_id,
                    "runtime_generation": session_generation.get(),
                    "owner_epoch": owner_epoch.get(),
                }),
            )?,
            continuity_digest: digest(
                "cadence-protected-human-continuity-v1",
                &json!({
                    "workspace": workspace_id,
                    "session": attempt.entry_session_binding(),
                    "request": attempt.request_id(),
                }),
            )?,
            agent_generation: session_generation,
            owner_generation: owner_epoch,
        }),
    };
    Ok((requester, principal))
}

/// A stable, non-authorizing agent-shaped selector for a human entry session.
/// It is never matched against a UID grant (human-only operations carry none);
/// it exists because the shared principal DTO always names an `agt-` id.
fn human_agent_uid(session_binding: &str) -> Result<AgentUid> {
    use sha2::{Digest as _, Sha256};
    let mut hasher = Sha256::new();
    hasher.update(b"cadence-human-principal-v1");
    hasher.update(session_binding.as_bytes());
    let hex = hasher.finalize();
    let text: String = hex.iter().take(16).map(|b| format!("{b:02x}")).collect();
    AgentUid::try_from(format!("agt-{text}"))
        .map_err(|_| Error::invalid("request_changed", "the principal changed"))
}

// ---------------------------------------------------------------------------
// Shared hooks
// ---------------------------------------------------------------------------

impl super::super::Shared {
    /// The protected backend, if the daemon installed one.
    pub(crate) fn protected(&self) -> Result<&Arc<ProtectedConnections>> {
        self.protected
            .get()
            .ok_or_else(|| Error::invalid("runtime_unqualified", NOT_READY))
    }

    /// The live protected context one human credential request binds.
    pub(crate) fn protected_entry_context(&self, target: &EntryTargetV1) -> Result<EntryContextV1> {
        self.protected()?.entry_context(target)
    }

    /// The single trusted human credential mutation behind a claimed attempt.
    pub(crate) fn apply_human_credential_attempt(
        &self,
        attempt: &VerifiedHumanAttemptV1,
        input: &BoundedSecretInputV1,
    ) -> Result<Value> {
        self.protected()?.apply_human_attempt(attempt, input)
    }

    /// The single per-runtime operation entry the router calls. The caller is
    /// server-derived; nothing in `args` can name another actor/runtime.
    pub(crate) fn handle_runtime(
        &self,
        caller: &RuntimeCaller,
        method: OpsMethod,
        args: &Value,
    ) -> Result<Value> {
        self.protected()?.handle_runtime(caller, method, args)
    }

    /// Install the backend after the `Arc<Shared>` exists (two-phase init, so
    /// the backend can hold a `Weak` back-reference and there is no cycle).
    pub(crate) fn install_protected(
        self: &Arc<Self>,
        owner: Option<Arc<dyn ProtectedOwnerClient>>,
    ) -> Result<()> {
        let backend = Arc::new(ProtectedConnections::new(self, owner));
        self.protected
            .set(backend)
            .map_err(|_| Error::internal("the protected backend is already installed"))
    }
}

// ---------------------------------------------------------------------------
// Runtime operation helpers
// ---------------------------------------------------------------------------

pub(super) const OPENROUTER_PROVIDER: &str = "openrouter";
pub(super) const OPENROUTER_ROUTING: &str = "openrouter-fixed";
const OPENROUTER_METADATA_URL: &str = "https://openrouter.ai/api/v1/models";
pub(super) const OPENROUTER_ENDPOINT: &str = "https://openrouter.ai/api/v1/chat/completions";
pub(super) const SMTP_PROVIDER: &str = "smtp";
pub(super) const QUOTE_READS_PER_PRINCIPAL: u64 = 10;
pub(super) const QUOTE_READS_PER_WORKSPACE: u64 = 30;
pub(super) const MODEL_MAX_OUTPUT: u32 = 8192;
const METADATA_MAX_BYTES: u64 = 2 * 1024 * 1024;
const METADATA_DEADLINE: std::time::Duration = std::time::Duration::from_secs(20);

pub(super) fn invalid_request() -> Error {
    Error::invalid("invalid_request", "the operation is malformed")
}

pub(super) fn pricing_unavailable() -> Error {
    Error::invalid("pricing_unavailable", "the model price is unavailable")
}

pub(super) fn destination_refused() -> Error {
    Error::invalid("destination_refused", "the destination is not approved")
}

pub(super) fn approval_required() -> Error {
    Error::invalid("approval_required", "a current human approval is required")
}

pub(super) fn operation_not_granted() -> Error {
    Error::invalid(
        "operation_not_granted",
        "the Connection does not grant this operation",
    )
}

pub(super) fn parse_dto<T: serde::de::DeserializeOwned>(args: &Value) -> Result<T> {
    serde_json::from_value(args.clone()).map_err(|_| invalid_request())
}

pub(super) fn agent_uid_of(caller: &RuntimeCaller) -> Result<AgentUid> {
    AgentUid::try_from(caller.agent_uid().to_string())
        .map_err(|_| Error::invalid("principal_required", "the runtime identity is invalid"))
}

pub(super) fn exactly_one_grant<'a>(grants: &'a [UidGrantV1], uid: &str) -> Result<&'a UidGrantV1> {
    let mut matching = grants
        .iter()
        .filter(|grant| grant.agent_uid.as_str() == uid);
    let Some(grant) = matching.next() else {
        return Err(operation_not_granted());
    };
    if matching.next().is_some() || grant.state != GrantStateV1::Active {
        return Err(operation_not_granted());
    }
    Ok(grant)
}

pub(super) fn principal_binding_digest(principal: &PrincipalBindingV1) -> Result<Digest> {
    Ok(material_digest_value(
        cadence_core::connection_dispatch::CONNECTION_DISPATCH_DOMAIN,
        &serde_json::to_value(principal).map_err(|_| refused())?,
    ))
}

pub(super) fn message_from_effect(
    effect: &crate::store::EffectRow,
) -> Result<crate::platform::smtp::SmtpMessage> {
    let object = effect.input.as_object().ok_or_else(approval_required)?;
    let field = |name: &str| object.get(name).and_then(Value::as_str).map(str::to_string);
    let to = field("to")
        .or_else(|| field("recipient"))
        .ok_or_else(approval_required)?;
    let subject = field("subject").ok_or_else(approval_required)?;
    let html = field("html").unwrap_or_default();
    let text = field("text").unwrap_or_default();
    if html.is_empty() && text.is_empty() {
        return Err(approval_required());
    }
    let unsubscribe_url = field("unsubscribe_url").unwrap_or_default();
    let idempotency_key = effect.source_hash.clone().filter(|hash| {
        let key = hash.strip_prefix("sha256:").unwrap_or(hash);
        !key.is_empty()
            && key.len() <= 128
            && key
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
    });
    Ok(crate::platform::smtp::SmtpMessage {
        to,
        subject,
        html,
        text,
        unsubscribe_url,
        idempotency_key,
    })
}

pub(super) fn text_request_body(operation: &TextGenerateV1) -> Result<Vec<u8>> {
    let mut messages = Vec::with_capacity(operation.messages.len());
    for message in &operation.messages {
        messages.push(json!({
            "role": serde_json::to_value(message.role).map_err(|_| invalid_request())?,
            "content": message.content,
        }));
    }
    serde_json::to_vec(&json!({
        "model": operation.model.as_str(),
        "messages": messages,
        "max_tokens": operation.max_output_tokens.get(),
        "stream": false,
    }))
    .map_err(|_| invalid_request())
}

pub(super) fn https_destination(endpoint: &str) -> Result<ResolvedDestinationV1> {
    let rest = endpoint
        .strip_prefix("https://")
        .ok_or_else(destination_refused)?;
    let (host, path) = match rest.split_once('/') {
        Some((host, path)) => (host, format!("/{path}")),
        None => (rest, "/".to_string()),
    };
    if host.is_empty() || host.contains(['@', ':']) {
        return Err(destination_refused());
    }
    let destination = ResolvedDestinationV1 {
        kind: cadence_core::connection_dispatch::dto::DestinationKindV1::Https,
        host: ident(host)?,
        port: None,
        path: Some(path),
    };
    cadence_core::connection_dispatch::dto::validate_resolved_destination_v1(&destination)
        .map_err(|_| destination_refused())?;
    Ok(destination)
}

pub(super) fn agenticos_read_destination() -> Result<ResolvedDestinationV1> {
    let destination = ResolvedDestinationV1 {
        kind: DestinationKindV1::Https,
        host: ident("api-v2.agenticos.hk")?,
        port: None,
        path: Some(
            cadence_core::connection_dispatch::dto::AGENTICOS_PROVIDER_READ_PATH
                .trim_start_matches('/')
                .to_string(),
        ),
    };
    validate_resolved_destination_v1(&destination).map_err(|_| destination_refused())?;
    Ok(destination)
}

#[cfg(any(test, feature = "test-seam"))]
pub(super) fn agenticos_provider_adapter(
    shared: &Shared,
) -> Result<crate::platform::agenticos_provider::AgenticosProviderAdapter> {
    match shared
        .test_hooks
        .agenticos_provider_fixture_origin
        .as_deref()
    {
        Some(origin) => crate::platform::agenticos_provider::AgenticosProviderAdapter::new(origin),
        None => crate::platform::agenticos_provider::AgenticosProviderAdapter::for_dedicated_read(),
    }
}

#[cfg(not(any(test, feature = "test-seam")))]
pub(super) fn agenticos_provider_adapter(
    _shared: &Shared,
) -> Result<crate::platform::agenticos_provider::AgenticosProviderAdapter> {
    crate::platform::agenticos_provider::AgenticosProviderAdapter::for_dedicated_read()
}

pub(super) fn require_agenticos_membership(
    shared: &Shared,
    read_policy: &AgenticosReadPolicyV1,
    authority_workspace: &str,
) -> Result<()> {
    let expected_workspace = read_policy
        .workspace
        .as_ref()
        .map(Ident::as_str)
        .unwrap_or(authority_workspace);
    match &shared.auth.membership_mode {
        crate::daemon::public_membership::MembershipMode::Dedicated(ctx) => {
            if ctx.realm.company != expected_workspace
                || read_policy
                    .deployment
                    .as_ref()
                    .is_none_or(|deployment| deployment.as_str() != ctx.deployment.as_str())
            {
                return Err(operation_not_granted());
            }
            Ok(())
        }
        crate::daemon::public_membership::MembershipMode::Native(ctx) => {
            if ctx.company != expected_workspace
                || ctx.realm.company != expected_workspace
                || read_policy.deployment.is_some()
            {
                return Err(operation_not_granted());
            }
            Ok(())
        }
        crate::daemon::public_membership::MembershipMode::Standalone
        | crate::daemon::public_membership::MembershipMode::RequiredUnavailable => {
            Err(Error::invalid(
                "capability_unavailable",
                "dedicated provider reads require a native or dedicated board workspace",
            ))
        }
    }
}

pub(super) fn agenticos_read_request_body(
    read_policy: &AgenticosReadPolicyV1,
    operation: &AgenticosSearchConsoleReportV1,
) -> Result<Vec<u8>> {
    let mut input = serde_json::Map::new();
    input.insert("site_url".to_string(), json!(operation.site_url));
    input.insert("start_date".to_string(), json!(operation.start_date));
    input.insert("end_date".to_string(), json!(operation.end_date));
    if !operation.dimensions.is_empty() {
        let dimensions: Vec<&'static str> = operation
            .dimensions
            .iter()
            .map(|dim| dim.as_str())
            .collect();
        input.insert("dimensions".to_string(), json!(dimensions));
    }
    if let Some(limit) = operation.row_limit {
        input.insert("row_limit".to_string(), json!(limit));
    }
    serde_json::to_vec(&json!({
        "slug": read_policy.slug.as_str(),
        "connection_id": read_policy.upstream_connection_id.as_str(),
        "input": Value::Object(input),
    }))
    .map_err(|_| invalid_request())
}

pub(super) fn invoke_response(outcome: InvokeOutcome) -> Value {
    match outcome {
        InvokeOutcome::Settled(settlement) => json!({
            "dispatch_id": settlement.receipt.dispatch_id,
            "request_id": settlement.receipt.request_id,
            "state": settlement.receipt.state,
            "receipt": settlement.receipt,
        }),
        InvokeOutcome::Duplicate {
            dispatch_id,
            request_id,
            state,
            receipt,
        } => json!({
            "dispatch_id": dispatch_id,
            "request_id": request_id,
            "state": state,
            "receipt": receipt,
        }),
    }
}

pub(super) struct OpenRouterMetadata {
    pub(super) entry_bytes: Vec<u8>,
    pub(super) context_bound: u64,
    pub(super) price: QuotePriceV1,
}

/// Fetch ONLY the configured public catalog metadata. No prompt, no
/// credential, no redirect, cookie, proxy or retry. Any surprise refuses.
pub(super) fn fetch_openrouter_metadata(model: &str) -> Result<OpenRouterMetadata> {
    let agent: ureq::Agent = ureq::Agent::config_builder()
        .timeout_global(Some(METADATA_DEADLINE))
        .max_redirects(0)
        .http_status_as_error(false)
        .build()
        .into();
    let mut response = agent
        .get(OPENROUTER_METADATA_URL)
        .call()
        .map_err(|_| pricing_unavailable())?;
    if response.status().as_u16() != 200 {
        return Err(pricing_unavailable());
    }
    let bytes = response
        .body_mut()
        .with_config()
        .limit(METADATA_MAX_BYTES)
        .read_to_vec()
        .map_err(|_| pricing_unavailable())?;
    let root: Value = serde_json::from_slice(&bytes).map_err(|_| pricing_unavailable())?;
    let entries = root
        .get("data")
        .and_then(Value::as_array)
        .ok_or_else(pricing_unavailable)?;
    let entry = entries
        .iter()
        .find(|entry| entry.get("id").and_then(Value::as_str) == Some(model))
        .ok_or_else(pricing_unavailable)?;
    let pricing = entry
        .get("pricing")
        .and_then(Value::as_object)
        .ok_or_else(pricing_unavailable)?;
    let rate = |name: &str| -> Result<PicoUsd> {
        match pricing.get(name) {
            None | Some(Value::Null) => Ok(PicoUsd::zero()),
            Some(Value::String(text)) => {
                parse_usd_decimal_to_pico(text).map_err(|_| pricing_unavailable())
            }
            Some(_) => Err(pricing_unavailable()),
        }
    };
    let prompt = rate("prompt")?;
    let completion = rate("completion")?;
    let request = rate("request")?;
    if prompt.get() == 0 || completion.get() == 0 {
        return Err(pricing_unavailable());
    }
    let context_bound = entry
        .get("context_length")
        .and_then(Value::as_u64)
        .filter(|value| *value > 0)
        .ok_or_else(pricing_unavailable)?;
    let entry_bytes = serde_json::to_vec(entry).map_err(|_| pricing_unavailable())?;
    Ok(OpenRouterMetadata {
        entry_bytes,
        context_bound,
        price: QuotePriceV1 {
            currency: CurrencyV1::Usd,
            prompt_pico_per_token: prompt,
            completion_pico_per_token: completion,
            request_pico: request,
            reasoning_billing: ReasoningBillingV1::IncludedInCompletion,
        },
    })
}

// ---------------------------------------------------------------------------
// Small helpers
// ---------------------------------------------------------------------------

pub(super) fn refused() -> Error {
    Error::invalid(
        "storage_unavailable",
        "the protected authority is unavailable",
    )
}

pub(super) fn ident(value: &str) -> Result<Ident> {
    Ident::try_from(value.to_string())
        .map_err(|_| Error::invalid("invalid_request", "a protected selector is malformed"))
}

pub(super) fn digest(domain: &str, value: &Value) -> Result<Digest> {
    Digest::try_from(cadence_core::connection_dispatch::material_digest_for_domain(domain, value))
        .map_err(|_| refused())
}

pub(super) fn random_uuid() -> Result<UuidV1> {
    UuidV1::try_from(uuid::Uuid::new_v4().to_string())
        .map_err(|_| Error::invalid("invalid_request", "a dispatch id is malformed"))
}

pub(super) fn now_epoch_ms() -> Result<EpochMs> {
    let millis = crate::store::connection_dispatch::now_ms()?;
    EpochMs::new(millis as u64)
        .map_err(|_| Error::invalid("clock_regression", "the clock is unusable"))
}

pub(super) fn runtime_binding_digest(commit: &DispatchCommitV1) -> Digest {
    Digest::try_from(
        cadence_core::connection_dispatch::material_digest_for_domain(
            "cadence-protected-runtime-binding-v1",
            &json!({
                "dispatch_id": commit.dispatch_id.as_str(),
                "connection_id": commit.connection_id.as_str(),
                "runtime_generation": commit.runtime_generation.get(),
                "enrollment_id": commit.enrollment_id.as_str(),
                "ledger_sequence": commit.ledger_sequence.get(),
            }),
        ),
    )
    .unwrap_or_else(|_| commit.ledger_digest.clone())
}

pub(super) fn unknown_outcome() -> ValidatedOutcomeV1 {
    ValidatedOutcomeV1 {
        v: 1,
        kind: OutcomeKindV1::Unknown,
        usage: None,
        result: None,
        refused_code: None,
    }
}

pub(super) fn refused_outcome(code: ErrorCodeV1) -> ValidatedOutcomeV1 {
    ValidatedOutcomeV1 {
        v: 1,
        kind: OutcomeKindV1::Refused,
        usage: None,
        result: None,
        refused_code: Some(code),
    }
}

pub(super) fn done_verified() -> ValidatedOutcomeV1 {
    ValidatedOutcomeV1 {
        v: 1,
        kind: OutcomeKindV1::Done,
        usage: None,
        result: Some(OutcomeResultV1::SmtpVerified(SmtpVerifiedOutcomeV1 {
            kind: SmtpVerifiedKindV1::SmtpVerified,
            verified: true,
        })),
        refused_code: None,
    }
}
