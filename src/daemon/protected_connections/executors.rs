use super::super::Shared;
use super::support::{
    agenticos_provider_adapter, done_verified, refused, refused_outcome, unknown_outcome,
};
use super::{EXECUTION_DEADLINE, MODEL_RESPONSE_MAX, OPENROUTER_BASE};
use crate::error::{Error, Result};
use crate::protected_runtime::ops::RuntimeCaller;
use cadence_core::connection_dispatch::canonical::exact_byte_digest;
use cadence_core::connection_dispatch::dto::{
    AgentOperationV1, AgenticosReadOutcomeV1, AgenticosReadPriceV1, AgenticosReadResultKindV1,
    ConnectionInvokeV1, CurrencyV1, DispatchCommitV1, DispatchReceiptV1, DispatchStateV1,
    OutcomeKindV1, OutcomeResultV1, ResolvedDestinationV1, ResolvedMaterialV1, SettlementV1,
    SmtpAcceptedKindV1, SmtpAcceptedOutcomeV1, TextGenerateV1, TextGeneratedKindV1, TextOutcomeV1,
    UsageV1, ValidatedOutcomeV1,
};
use cadence_core::connection_dispatch::primitives::{Counter, Digest, Ident};
use cadence_core::connection_dispatch::{
    verify_frozen_dispatch_v1, ErrorCodeV1, PrincipalBindingV1, RequesterV1, RuntimeFactsV1,
};
use serde_json::Value;

/// What one invoke answers. A duplicate is a status, never a second charge or
/// a second provider call.
#[allow(dead_code)]
pub(crate) enum InvokeOutcome {
    Duplicate {
        dispatch_id: String,
        request_id: String,
        state: DispatchStateV1,
        receipt: Option<DispatchReceiptV1>,
    },
    Settled(SettlementV1),
}

/// The trusted dispatch principal. Constructed only by the verified runtime
/// socket adapter from the kernel peer facts, the loaded snapshot/receipt and
/// the enrolled stable agent UID; every field is copied from real evidence.
pub(crate) struct DispatchPrincipal {
    /// The kernel-verified runtime subject this principal was derived from.
    pub(super) caller: RuntimeCaller,
    pub(super) requester: RequesterV1,
    pub(super) principal: PrincipalBindingV1,
    pub(super) runtime: RuntimeFactsV1,
    pub(super) key_id: Ident,
    pub(super) manifest_id: Option<Ident>,
}

impl DispatchPrincipal {
    pub(crate) fn new(
        caller: RuntimeCaller,
        requester: RequesterV1,
        principal: PrincipalBindingV1,
        runtime: RuntimeFactsV1,
        key_id: Ident,
        manifest_id: Ident,
    ) -> Self {
        Self {
            caller,
            requester,
            principal,
            runtime,
            key_id,
            manifest_id: Some(manifest_id),
        }
    }
    pub(crate) fn principal_key(&self) -> &str {
        self.principal.principal_id.as_str()
    }
}

/// The exact provider material one dispatch binds. `body` is frozen before
/// admission and is the only payload that may reach the provider.
pub(crate) struct ProviderMaterial {
    pub destination: ResolvedDestinationV1,
    pub body: Vec<u8>,
    pub recipient: Option<String>,
    pub approval_id: Option<Ident>,
    pub key_id: Ident,
    pub smtp_test_ca: Option<Vec<u8>>,
}

impl ProviderMaterial {
    pub(super) fn resolved(&self) -> Result<ResolvedMaterialV1> {
        Ok(ResolvedMaterialV1 {
            destination: self.destination.clone(),
            provider_body_digest: Digest::try_from(exact_byte_digest(&self.body))
                .map_err(|_| refused())?,
        })
    }
}

/// The one-shot permit. Not `Clone`, consumed by value; the fields are the
/// frozen commit plus the exact bytes it bound. Nothing reconstructs it from a
/// durable row.
pub(super) struct ExecutionPermit {
    pub(super) commit: DispatchCommitV1,
    pub(super) material: ProviderMaterial,
    pub(super) consumed: bool,
}

impl ExecutionPermit {
    pub(super) fn execute(
        mut self,
        shared: &Shared,
        invoke: &ConnectionInvokeV1,
    ) -> ValidatedOutcomeV1 {
        if self.consumed {
            return unknown_outcome();
        }
        self.consumed = true;
        if verify_frozen_dispatch_v1(
            &self.commit,
            &self.material.body,
            &self.commit.frozen_identity,
        )
        .is_err()
        {
            return refused_outcome(ErrorCodeV1::DigestMismatch);
        }
        match &invoke.operation {
            AgentOperationV1::TextGenerate(operation) => {
                execute_text(shared, &self.commit, operation, &self.material)
            }
            AgentOperationV1::SmtpSend(_) | AgentOperationV1::SmtpTestSend(_) => {
                execute_smtp_send(shared, &self.commit, &self.material)
            }
            AgentOperationV1::AgenticosSearchConsoleReport(_) => {
                execute_agenticos_read(shared, &self.commit, &self.material)
            }
        }
    }

    pub(super) fn execute_human_verify(&mut self, shared: &Shared) -> ValidatedOutcomeV1 {
        if self.consumed {
            return unknown_outcome();
        }
        self.consumed = true;
        if verify_frozen_dispatch_v1(
            &self.commit,
            &self.material.body,
            &self.commit.frozen_identity,
        )
        .is_err()
        {
            return refused_outcome(ErrorCodeV1::DigestMismatch);
        }
        execute_smtp_verify(shared, &self.commit, &self.material)
    }
}

fn execute_agenticos_read(
    shared: &Shared,
    commit: &DispatchCommitV1,
    material: &ProviderMaterial,
) -> ValidatedOutcomeV1 {
    if material.destination.https_endpoint().as_deref()
        != Some(crate::platform::agenticos_provider::READ_ENDPOINT_URL)
    {
        return refused_outcome(ErrorCodeV1::DestinationRefused);
    }
    let token = match load_openrouter_key(shared, commit) {
        Ok(token) => token,
        Err(_) => return refused_outcome(ErrorCodeV1::CustodyLocked),
    };
    let adapter = match agenticos_provider_adapter(shared) {
        Ok(adapter) => adapter,
        Err(_) => return refused_outcome(ErrorCodeV1::DestinationRefused),
    };
    let slug = match Ident::try_from(
        crate::platform::agenticos_provider::SLUG_SEARCH_CONSOLE_REPORT.to_string(),
    ) {
        Ok(slug) => slug,
        Err(_) => return refused_outcome(ErrorCodeV1::InvalidRequest),
    };
    match adapter.execute_dedicated_read(
        token.as_bytes(),
        &material.body,
        commit.idempotency_key.as_str(),
    ) {
        Ok(reply) => ValidatedOutcomeV1 {
            v: 1,
            kind: OutcomeKindV1::Done,
            usage: None,
            result: Some(OutcomeResultV1::AgenticosRead(AgenticosReadOutcomeV1 {
                kind: AgenticosReadResultKindV1::AgenticosRead,
                slug,
                repeated: reply.repeated,
                price: reply.price.map(|p| AgenticosReadPriceV1 {
                    amount: p.amount,
                    currency: CurrencyV1::Usd,
                    scale: p.scale,
                }),
                result_json: reply.result_json,
            })),
            refused_code: None,
        },
        Err(crate::platform::adapter::AppCapabilityError::Refused(_))
        | Err(crate::platform::adapter::AppCapabilityError::InsufficientFunds(_)) => {
            refused_outcome(ErrorCodeV1::ProviderRefused)
        }
        Err(crate::platform::adapter::AppCapabilityError::Uncertain(_)) => unknown_outcome(),
    }
}

// ---------------------------------------------------------------------------
// Provider execution (never holds a store lock)
// ---------------------------------------------------------------------------

fn execute_smtp_verify(
    shared: &Shared,
    commit: &DispatchCommitV1,
    material: &ProviderMaterial,
) -> ValidatedOutcomeV1 {
    let envelope = match load_smtp_envelope(shared, commit) {
        Ok(envelope) => envelope,
        Err(_) => return refused_outcome(ErrorCodeV1::CustodyLocked),
    };
    let deadline = crate::platform::OpDeadline::in_seconds(EXECUTION_DEADLINE.as_secs());
    let addresses = match public_smtp_addresses(&envelope.host, envelope.port, &deadline) {
        Ok(addresses) => addresses,
        Err(_) => return refused_outcome(ErrorCodeV1::DestinationRefused),
    };
    match crate::platform::smtp::verify_login(
        &envelope,
        &addresses,
        material.smtp_test_ca.as_deref(),
        &deadline,
    ) {
        Ok(()) => done_verified(),
        // AUTH was refused: a definitive pre-execution refusal, no mail sent.
        Err(failure) if failure.code == crate::platform::smtp::FailureCode::AuthFailed => {
            refused_outcome(ErrorCodeV1::ProviderRefused)
        }
        // Interrupted/ambiguous AUTH is unknown and is never retried.
        Err(_) => unknown_outcome(),
    }
}

fn execute_smtp_send(
    shared: &Shared,
    commit: &DispatchCommitV1,
    material: &ProviderMaterial,
) -> ValidatedOutcomeV1 {
    let envelope = match load_smtp_envelope(shared, commit) {
        Ok(envelope) => envelope,
        Err(_) => return refused_outcome(ErrorCodeV1::CustodyLocked),
    };
    let Some(recipient) = material.recipient.as_deref() else {
        return refused_outcome(ErrorCodeV1::DestinationRefused);
    };
    let Ok(body) = std::str::from_utf8(&material.body) else {
        return refused_outcome(ErrorCodeV1::DigestMismatch);
    };
    let deadline = crate::platform::OpDeadline::in_seconds(EXECUTION_DEADLINE.as_secs());
    let addresses = match public_smtp_addresses(&envelope.host, envelope.port, &deadline) {
        Ok(addresses) => addresses,
        Err(_) => return refused_outcome(ErrorCodeV1::DestinationRefused),
    };
    match crate::platform::smtp::send_frozen(
        &envelope,
        recipient,
        body,
        &addresses,
        material.smtp_test_ca.as_deref(),
    ) {
        Ok(crate::platform::smtp::SmtpOutcome::Accepted { .. }) => ValidatedOutcomeV1 {
            v: 1,
            kind: OutcomeKindV1::Done,
            usage: None,
            result: Some(OutcomeResultV1::SmtpAccepted(SmtpAcceptedOutcomeV1 {
                kind: SmtpAcceptedKindV1::SmtpAccepted,
                accepted: true,
            })),
            refused_code: None,
        },
        // Definitively not submitted before the message data was accepted.
        Ok(crate::platform::smtp::SmtpOutcome::NotSubmitted { .. })
        | Ok(crate::platform::smtp::SmtpOutcome::Rejected { .. }) => {
            refused_outcome(ErrorCodeV1::ProviderRefused)
        }
        // Deferred/uncertain: the server may hold the message.
        Ok(_) => unknown_outcome(),
        Err(_) => unknown_outcome(),
    }
}

fn execute_text(
    shared: &Shared,
    commit: &DispatchCommitV1,
    operation: &TextGenerateV1,
    material: &ProviderMaterial,
) -> ValidatedOutcomeV1 {
    let _ = operation;
    let endpoint = match material.destination.https_endpoint() {
        Some(endpoint) if endpoint.starts_with(OPENROUTER_BASE) => endpoint,
        _ => return refused_outcome(ErrorCodeV1::DestinationRefused),
    };
    let key = match load_openrouter_key(shared, commit) {
        Ok(key) => key,
        Err(_) => return refused_outcome(ErrorCodeV1::CustodyLocked),
    };
    let agent: ureq::Agent = ureq::Agent::config_builder()
        .timeout_global(Some(EXECUTION_DEADLINE))
        .max_redirects(0)
        .http_status_as_error(false)
        .build()
        .into();
    let mut response = match agent
        .post(&endpoint)
        .header("authorization", &format!("Bearer {}", key.as_str()))
        .header("content-type", "application/json")
        .send(material.body.as_slice())
    {
        Ok(response) => response,
        Err(_) => return unknown_outcome(),
    };
    let status = response.status().as_u16();
    if !(200..300).contains(&status) {
        // 4xx is a definitive pre-execution refusal; 5xx may have executed.
        return if (400..500).contains(&status) {
            refused_outcome(ErrorCodeV1::ProviderRefused)
        } else {
            unknown_outcome()
        };
    }
    let bytes = match response
        .body_mut()
        .with_config()
        .limit(MODEL_RESPONSE_MAX)
        .read_to_vec()
    {
        Ok(bytes) => bytes,
        Err(_) => return unknown_outcome(),
    };
    // Strict, bounded parse. Anything surprising is `unknown`: the provider
    // may have billed the call, so the reservation is retained.
    let Some((text, usage)) = parse_model_response(&bytes) else {
        return unknown_outcome();
    };
    let Some(model) = commit.model.clone() else {
        return unknown_outcome();
    };
    // The response text must not carry the credential or a known fragment.
    if crate::platform::refuse_leak("protected model response", &text, key.as_bytes()).is_err() {
        // Billed but withholdable: keep the reservation (unknown), never leak.
        return unknown_outcome();
    }
    ValidatedOutcomeV1 {
        v: 1,
        kind: OutcomeKindV1::Done,
        usage: Some(usage),
        result: Some(OutcomeResultV1::TextGenerated(TextOutcomeV1 {
            kind: TextGeneratedKindV1::TextGenerated,
            model,
            text,
        })),
        refused_code: None,
    }
}

fn parse_model_response(bytes: &[u8]) -> Option<(String, UsageV1)> {
    let value: Value = serde_json::from_slice(bytes).ok()?;
    let root = value.as_object()?;
    let choices = root.get("choices")?.as_array()?;
    let first = choices.first()?.as_object()?;
    let message = first.get("message")?.as_object()?;
    let text = message.get("content")?.as_str()?.to_string();
    if text.len() > 1024 * 1024 {
        return None;
    }
    let usage = root.get("usage")?.as_object()?;
    let input = usage.get("prompt_tokens")?.as_u64()?;
    let output = usage.get("completion_tokens")?.as_u64()?;
    let total = usage
        .get("total_tokens")
        .and_then(Value::as_u64)
        .unwrap_or(input.checked_add(output)?);
    let reasoning = usage
        .get("completion_tokens_details")
        .and_then(Value::as_object)
        .and_then(|details| details.get("reasoning_tokens"))
        .and_then(Value::as_u64)
        .unwrap_or(0);
    Some((
        text,
        UsageV1 {
            input_tokens: Counter::new(input).ok()?,
            output_tokens: Counter::new(output).ok()?,
            reasoning_tokens: Counter::new(reasoning).ok()?,
            total_tokens: Counter::new(total).ok()?,
        },
    ))
}

// ---------------------------------------------------------------------------
// Secret materialization (inside the consuming adapter only)
// ---------------------------------------------------------------------------

fn load_smtp_envelope(
    shared: &Shared,
    commit: &DispatchCommitV1,
) -> Result<crate::platform::smtp::SmtpEnvelope> {
    let record = shared
        .store
        .connection_credential(commit.connection_id.as_str())?
        .ok_or_else(|| Error::invalid("not_found", "the credential is unavailable"))?;
    let operation = shared.custody_operation()?;
    let witness = operation.witness(super::super::custody_rpc::CustodyUse::Connections, &record)?;
    let bytes = shared.platform_custody.load_encrypted(&witness)?;
    let (envelope, projection) = crate::platform::smtp::custody_decode(&bytes)?;
    if projection.host.is_empty() {
        return Err(Error::internal("the stored SMTP transport is unusable"));
    }
    Ok(envelope)
}

pub(super) fn load_openrouter_key(
    shared: &Shared,
    commit: &DispatchCommitV1,
) -> Result<zeroize::Zeroizing<String>> {
    let record = shared
        .store
        .connection_credential(commit.connection_id.as_str())?
        .ok_or_else(|| Error::invalid("not_found", "the credential is unavailable"))?;
    let operation = shared.custody_operation()?;
    let witness = operation.witness(super::super::custody_rpc::CustodyUse::Connections, &record)?;
    let bytes = shared.platform_custody.load_encrypted(&witness)?;
    let text = std::str::from_utf8(&bytes)
        .map_err(|_| Error::invalid("custody_locked", "the stored credential is unusable"))?
        .trim()
        .to_string();
    if text.is_empty() {
        return Err(Error::invalid(
            "custody_locked",
            "the stored credential is unusable",
        ));
    }
    Ok(zeroize::Zeroizing::new(text))
}

/// Resolve an enrolled SMTP host and require every answer to be globally
/// routable. The returned set is what the session connects to, so a later
/// re-resolution cannot move the socket.
fn public_smtp_addresses(
    host: &str,
    port: u16,
    deadline: &crate::platform::OpDeadline,
) -> Result<Vec<std::net::SocketAddr>> {
    let addresses = crate::platform::smtp::resolve_host(host, port)?;
    if addresses.is_empty() || addresses.iter().any(|address| !public_ip(address.ip())) {
        return Err(Error::invalid(
            "destination_refused",
            "the destination is not approved",
        ));
    }
    if deadline.expired() {
        return Err(Error::invalid(
            "destination_refused",
            "the destination is not approved",
        ));
    }
    Ok(addresses)
}

/// Globally routable unicast only: not loopback, private, link-local, CGNAT,
/// documentation, benchmarking, multicast, reserved or unspecified. The same
/// predicate the git egress guard uses.
fn public_ip(ip: std::net::IpAddr) -> bool {
    use std::net::IpAddr;
    match ip {
        IpAddr::V4(v) => {
            let o = v.octets();
            !(v.is_unspecified()
                || v.is_loopback()
                || v.is_private()
                || v.is_link_local()
                || v.is_broadcast()
                || v.is_multicast()
                || v.is_documentation()
                || o[0] == 0
                || (o[0] == 100 && (64..=127).contains(&o[1]))
                || (o[0] == 198 && (18..=19).contains(&o[1]))
                || o[0] >= 240)
        }
        IpAddr::V6(v) => {
            if let Some(v4) = v.to_ipv4_mapped() {
                return public_ip(IpAddr::V4(v4));
            }
            let s = v.segments();
            !(v.is_unspecified()
                || v.is_loopback()
                || v.is_multicast()
                || (s[0] & 0xfe00) == 0xfc00
                || (s[0] & 0xffc0) == 0xfe80
                || (s[0] == 0x2001 && s[1] == 0x0db8)
                || (s[0] == 0x0064 && s[1] == 0xff9b))
        }
    }
}
