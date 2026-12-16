//! Admission snapshot, quote, and dispatch commit DTOs and validators.

use crate::connection_dispatch::canonical::CONNECTION_DISPATCH_DOMAIN;
use crate::connection_dispatch::ledger::LedgerHeadV1;
use crate::connection_dispatch::primitives::{
    AgentUid, Counter, Digest, EpochMs, HttpsUrl, Ident, ModelId, PicoUsd, Revision, UsdMicros,
    UuidV1,
};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use super::{bounded, require_v, valid_search_console_site_url, validation_error, *};

pub const AGENTICOS_PROVIDER_MANIFEST_PIN: &str = "cadence-provider-tools@1";
pub const AGENTICOS_SEARCH_CONSOLE_SLUG: &str = "search_console_report";
pub const AGENTICOS_PROVIDER_READ_PATH: &str = "/v1/runtime/tools/read";
pub const MAX_AGENTICOS_READ_BYTES: usize = 1024 * 1024;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct AgenticosReadPolicyV1 {
    pub adapter_manifest_pin: Ident,
    pub slug: Ident,
    pub upstream_connection_id: Ident,
    pub site_url: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub workspace: Option<Ident>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub deployment: Option<Ident>,
}

pub fn validate_agenticos_read_policy_v1(policy: &OperationPolicyV1) -> Result<(), DispatchError> {
    let Some(read) = &policy.agenticos_read else {
        return Err(validation_error(ErrorCodeV1::OperationNotGranted));
    };
    if read.adapter_manifest_pin.as_str() != AGENTICOS_PROVIDER_MANIFEST_PIN
        || read.slug.as_str() != AGENTICOS_SEARCH_CONSOLE_SLUG
    {
        return Err(validation_error(ErrorCodeV1::CapabilityUnavailable));
    }
    if !valid_search_console_site_url(&read.site_url) {
        return Err(validation_error(ErrorCodeV1::DataPolicyRefused));
    }
    Ok(())
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct OperationPolicyV1 {
    pub policy_revision: Revision,
    pub active: bool,
    pub allowed_operations: Vec<OperationKindV1>,
    pub allowed_human_operations: Vec<OperationKindV1>,
    pub allowed_destinations: Vec<Ident>,
    pub allowed_models: Vec<ModelId>,
    pub provider_profile: Ident,
    pub data_scopes: Vec<DataScopeV1>,
    pub approved_document_digest: Digest,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub agenticos_read: Option<AgenticosReadPolicyV1>,
}

impl OperationPolicyV1 {
    pub fn data_scope(&self, scope_id: &Ident) -> Option<&DataScopeV1> {
        self.data_scopes
            .iter()
            .find(|scope| scope.scope_id == *scope_id)
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct UidGrantV1 {
    pub agent_uid: AgentUid,
    pub role: RoleV1,
    pub state: GrantStateV1,
    /// Hosted grants bind explicit subject ids; a native grant leaves it empty.
    pub allowed_subject_ids: Vec<Ident>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct RoleModelPolicyV1 {
    pub allow: Vec<ModelId>,
    pub master_allow: Option<Vec<ModelId>>,
    pub worker_allow: Option<Vec<ModelId>>,
    pub agentic_providers: Vec<Ident>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct LimitSetV1 {
    pub requests_per_60s: Counter,
    pub unresolved: Counter,
    pub daily_micros: UsdMicros,
    pub lifetime_micros: UsdMicros,
    pub per_call_micros: UsdMicros,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct OwnerLimitsV1 {
    pub principal: LimitSetV1,
    pub account: LimitSetV1,
    pub workspace: LimitSetV1,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ExposureScopeV1 {
    /// Request timestamps inside the caller's durable view of the window.
    pub recent_request_ms: Vec<EpochMs>,
    pub unresolved: Counter,
    pub daily_settled_micros: UsdMicros,
    /// ALL unresolved reservations regardless of age.
    pub unresolved_reserved_micros: UsdMicros,
    pub lifetime_settled_micros: UsdMicros,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ExposureFactsV1 {
    pub principal: ExposureScopeV1,
    pub account: ExposureScopeV1,
    pub workspace: ExposureScopeV1,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum DestinationKindV1 {
    Smtp,
    Https,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ResolvedDestinationV1 {
    pub kind: DestinationKindV1,
    pub host: Ident,
    pub port: Option<u16>,
    pub path: Option<String>,
}

impl ResolvedDestinationV1 {
    /// Exact SMTP destination label used by owner allowlists.
    pub fn smtp_label(&self) -> Option<String> {
        match (self.kind, self.port) {
            (DestinationKindV1::Smtp, Some(port)) => Some(format!("{}:{port}", self.host)),
            _ => None,
        }
    }

    /// The canonical `https://host[:port]/path` the quote endpoint set must
    /// contain. `path` is stored without its leading slash.
    pub fn https_endpoint(&self) -> Option<String> {
        match (self.kind, &self.path) {
            (DestinationKindV1::Https, Some(path)) => {
                let port = match self.port {
                    None | Some(443) => String::new(),
                    Some(port) => format!(":{port}"),
                };
                Some(format!("https://{}{}/{}", self.host, port, path))
            }
            _ => None,
        }
    }
}

/// SMTP is exactly 465/587 with no path; HTTPS is 443 (or default) with an
/// absolute path and no query/fragment. Anything else refuses.
pub fn validate_resolved_destination_v1(
    destination: &ResolvedDestinationV1,
) -> Result<(), DispatchError> {
    match destination.kind {
        DestinationKindV1::Smtp => {
            if !matches!(destination.port, Some(465) | Some(587)) || destination.path.is_some() {
                return Err(validation_error(ErrorCodeV1::DestinationRefused));
            }
        }
        DestinationKindV1::Https => {
            if !matches!(destination.port, None | Some(443)) {
                return Err(validation_error(ErrorCodeV1::DestinationRefused));
            }
            let Some(path) = destination.path.as_deref() else {
                return Err(validation_error(ErrorCodeV1::DestinationRefused));
            };
            if path.contains('?') || path.contains('#') || path.contains(' ') {
                return Err(validation_error(ErrorCodeV1::DestinationRefused));
            }
            let Some(endpoint) = destination.https_endpoint() else {
                return Err(validation_error(ErrorCodeV1::DestinationRefused));
            };
            HttpsUrl::try_from(endpoint)
                .map_err(|_| validation_error(ErrorCodeV1::DestinationRefused))?;
        }
    }
    Ok(())
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ResolvedMaterialV1 {
    pub destination: ResolvedDestinationV1,
    pub provider_body_digest: Digest,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct SendApprovalV1 {
    pub approval_id: Ident,
    pub connection_id: Ident,
    pub source_id: Ident,
    pub source_digest: Digest,
    pub action: Ident,
    pub principal_digest: Digest,
    pub credential_revision: Revision,
    pub authorization_revision: Revision,
    pub policy_revision: Revision,
    pub body_digest: Digest,
    pub destination_digest: Digest,
    pub policy_digest: Digest,
    /// Positive reference to the durable human decision record.
    pub human_decision_ref: Ident,
    pub consumed_dispatch_id: Option<UuidV1>,
}

/// The server record that binds a human test send or verification to exact
/// revisions, content and destination. The human decision reference is a
/// positive durable row id; there is no `approved` boolean.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct HumanActionRecordV1 {
    pub record_id: Ident,
    pub kind: OperationKindV1,
    pub connection_id: Ident,
    pub credential_revision: Revision,
    pub authorization_revision: Revision,
    pub policy_revision: Revision,
    pub body_digest: Digest,
    pub destination_digest: Digest,
    pub human_decision_ref: Ident,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ExistingDispatchV1 {
    pub v: u32,
    pub dispatch_id: UuidV1,
    pub request_id: UuidV1,
    pub state: DispatchStateV1,
    pub idempotency_digest: Digest,
    pub commitment_digest: Digest,
    pub payload_digest: Digest,
    pub reserved_micros: UsdMicros,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct AdmissionSnapshotV1 {
    pub v: u32,
    pub snapshot_id: UuidV1,
    pub dispatch_id: UuidV1,
    pub request_id: UuidV1,
    pub now_ms: EpochMs,
    pub clock_floor_ms: EpochMs,
    pub database_epoch: Revision,
    pub ledger_head: LedgerHeadV1,
    pub requester: RequesterV1,
    pub principal: PrincipalBindingV1,
    pub runtime: RuntimeFactsV1,
    pub connection: ConnectionFactsV1,
    pub policy: OperationPolicyV1,
    pub grants: Vec<UidGrantV1>,
    pub role_policy: Option<RoleModelPolicyV1>,
    pub limits: OwnerLimitsV1,
    pub exposure: ExposureFactsV1,
    pub manifest: ManifestV1,
    pub observed_registry_digest: Digest,
    pub policy_digest: Digest,
    pub resolved: ResolvedMaterialV1,
    pub approval: Option<SendApprovalV1>,
    pub test_send_record: Option<HumanActionRecordV1>,
    pub verify_record: Option<HumanActionRecordV1>,
    pub existing: Option<ExistingDispatchV1>,
}

pub fn validate_admission_snapshot_v1(snapshot: &AdmissionSnapshotV1) -> Result<(), DispatchError> {
    require_v(snapshot.v)?;
    if !snapshot.now_ms.at_or_after_floor(snapshot.clock_floor_ms) {
        return Err(validation_error(ErrorCodeV1::ClockRegression));
    }
    if snapshot.now_ms.get() >= snapshot.runtime.snapshot_expires_ms.get() {
        return Err(validation_error(ErrorCodeV1::SessionExpired));
    }
    if snapshot.now_ms.get() >= snapshot.runtime.receipt_expires_ms.get() {
        return Err(validation_error(ErrorCodeV1::LoadedStateMismatch));
    }
    if snapshot.runtime.receipt_expires_ms.get() > snapshot.runtime.snapshot_expires_ms.get()
        || snapshot.runtime.receipt_expires_ms.get() <= snapshot.runtime.receipt_issued_ms.get()
        || snapshot.runtime.snapshot_expires_ms.get() <= snapshot.runtime.snapshot_issued_ms.get()
        || snapshot
            .runtime
            .snapshot_expires_ms
            .get()
            .saturating_sub(snapshot.runtime.snapshot_issued_ms.get())
            > SNAPSHOT_LIFETIME_MS
    {
        return Err(validation_error(ErrorCodeV1::InvalidRequest));
    }
    if snapshot.runtime.profile != profile_of_principal(&snapshot.principal)
        || snapshot.principal.agent_uid != snapshot.requester.agent_uid
        || snapshot.runtime.runtime_generation != snapshot.requester.runtime_generation
    {
        return Err(validation_error(ErrorCodeV1::PrincipalRequired));
    }
    if snapshot.connection.fence != FenceStateV1::Clear
        || snapshot.runtime.fence != FenceStateV1::Clear
    {
        return Err(validation_error(ErrorCodeV1::RuntimeRevoked));
    }
    if snapshot.policy.policy_revision != snapshot.connection.policy_revision
        || snapshot.connection.workspace_id != snapshot.principal.workspace_id
        || snapshot.connection.custody_domain != snapshot.principal.custody_domain
    {
        return Err(validation_error(ErrorCodeV1::StaleRevision));
    }
    validate_manifest_v1(&snapshot.manifest)?;
    // Digests must agree between the manifest row, the snapshot view and the
    // observed registry; equality here is consistency, not authority.
    if snapshot.manifest.policy_digest != snapshot.policy_digest
        || snapshot.manifest.material_digest.as_str().is_empty()
    {
        return Err(validation_error(ErrorCodeV1::DigestMismatch));
    }
    if snapshot.observed_registry_digest != snapshot.runtime.observed_registry_digest {
        return Err(validation_error(ErrorCodeV1::LoadedStateMismatch));
    }
    // Ledger head shape and epoch floors.
    snapshot
        .ledger_head
        .validate()
        .map_err(|_| validation_error(ErrorCodeV1::LedgerMismatch))?;
    if snapshot.database_epoch.get() < snapshot.ledger_head.database_epoch.get() {
        return Err(validation_error(ErrorCodeV1::LedgerMismatch));
    }
    bounded(&snapshot.grants, 128, ErrorCodeV1::PayloadTooLarge)?;
    bounded(
        &snapshot.policy.allowed_models,
        512,
        ErrorCodeV1::PayloadTooLarge,
    )?;
    bounded(
        &snapshot.policy.data_scopes,
        128,
        ErrorCodeV1::PayloadTooLarge,
    )?;
    bounded(
        &snapshot.policy.allowed_destinations,
        128,
        ErrorCodeV1::PayloadTooLarge,
    )?;
    for scope in &snapshot.policy.data_scopes {
        match scope.source {
            DataScopeSourceV1::CallerText if !scope.allow_caller_text => {
                return Err(validation_error(ErrorCodeV1::DataPolicyRefused));
            }
            DataScopeSourceV1::ImmutableSource if scope.content_digest.is_none() => {
                return Err(validation_error(ErrorCodeV1::DataPolicyRefused));
            }
            _ => {}
        }
    }
    let mut scopes = std::collections::BTreeSet::new();
    for scope in &snapshot.policy.data_scopes {
        if !scopes.insert(scope.scope_id.as_str()) {
            return Err(validation_error(ErrorCodeV1::InvalidRequest));
        }
    }
    for scope in [
        &snapshot.exposure.principal,
        &snapshot.exposure.account,
        &snapshot.exposure.workspace,
    ] {
        bounded(&scope.recent_request_ms, 4096, ErrorCodeV1::PayloadTooLarge)?;
    }
    Ok(())
}

fn profile_of_principal(principal: &PrincipalBindingV1) -> RuntimeProfileV1 {
    match &principal.binding {
        RuntimeBindingV1::Native(_) => RuntimeProfileV1::NativeOciAgent1,
        RuntimeBindingV1::Hosted(_) => RuntimeProfileV1::TenantCustodyWorker1,
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct FrozenCredentialIdentityV1 {
    pub workspace_id: Ident,
    pub custody_domain: Ident,
    pub connection_id: Ident,
    pub provider: Ident,
    pub account: Ident,
    pub credential_revision: Revision,
    pub key_id: Ident,
    pub exchange: Option<Ident>,
}

// ---------------------------------------------------------------------------
// Model quote and price
// ---------------------------------------------------------------------------

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub enum CurrencyV1 {
    #[serde(rename = "USD")]
    Usd,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub enum ReasoningBillingV1 {
    /// Hidden reasoning tokens are billed inside the completion rate. Every
    /// other billing shape is unrepresentable, so it refuses at parse.
    #[serde(rename = "included_in_completion")]
    IncludedInCompletion,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct QuotePriceV1 {
    pub currency: CurrencyV1,
    pub prompt_pico_per_token: PicoUsd,
    pub completion_pico_per_token: PicoUsd,
    pub request_pico: PicoUsd,
    pub reasoning_billing: ReasoningBillingV1,
}

/// Provider routing is fixed: no fallback and required parameters. The closed
/// enums make any other routing shape unrepresentable, so it refuses at parse.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub enum FallbackPolicyV1 {
    #[serde(rename = "disallowed")]
    Disallowed,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub enum ParameterPolicyV1 {
    #[serde(rename = "required")]
    Required,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ModelQuoteV1 {
    pub v: u32,
    pub quote_id: UuidV1,
    pub connection_id: Ident,
    pub credential_revision: Revision,
    pub authorization_revision: Revision,
    pub policy_revision: Revision,
    pub provider_profile: Ident,
    pub routing_profile: Ident,
    pub model: ModelId,
    /// Exact fixed routing endpoint set; the destination must be one of them.
    pub endpoints: Vec<HttpsUrl>,
    pub fallback: FallbackPolicyV1,
    pub parameters: ParameterPolicyV1,
    pub service_tier: Ident,
    pub metadata_digest: Digest,
    pub metadata_observed_ms: EpochMs,
    pub metadata_expires_ms: EpochMs,
    pub context_bound: Counter,
    pub max_output_bound: Counter,
    pub price: QuotePriceV1,
    pub privacy_policy: Ident,
    pub max_cost_micros: UsdMicros,
}

pub fn validate_model_quote_v1(quote: &ModelQuoteV1) -> Result<(), DispatchError> {
    require_v(quote.v)?;
    if quote.context_bound.get() == 0
        || quote.max_output_bound.get() == 0
        || quote.endpoints.is_empty()
    {
        return Err(validation_error(ErrorCodeV1::PricingUnavailable));
    }
    let mut endpoints = std::collections::BTreeSet::new();
    for endpoint in &quote.endpoints {
        if !endpoints.insert(endpoint.as_str()) {
            return Err(validation_error(ErrorCodeV1::InvalidRequest));
        }
    }
    let lifetime = quote
        .metadata_expires_ms
        .get()
        .saturating_sub(quote.metadata_observed_ms.get());
    if lifetime == 0 || lifetime > QUOTE_LIFETIME_MS {
        return Err(validation_error(ErrorCodeV1::PricingUnavailable));
    }
    Ok(())
}

// ---------------------------------------------------------------------------
// Durable dispatch facts, prepared/committed handles and settlement
// ---------------------------------------------------------------------------

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct RateDimensionsV1 {
    pub principal_id: Ident,
    pub account_id: Ident,
    pub workspace_id: Ident,
    pub window_ms: Counter,
}

/// The exact durable `connection_dispatches` row material. Serialize-only in
/// the native Rust API (construct it through the planner); the hosted adapter
/// may read its own row back and must pass [`validate_commit_v1`].
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct DispatchCommitV1 {
    pub v: u32,
    pub dispatch_id: UuidV1,
    pub request_id: UuidV1,
    pub state: DispatchStateV1,
    pub workspace_id: Ident,
    pub custody_domain: Ident,
    pub connection_id: Ident,
    pub provider_kind: ProviderKindV1,
    pub connection_incarnation: Ident,
    pub credential_revision: Revision,
    pub authorization_revision: Revision,
    pub policy_revision: Revision,
    pub idempotency_key: Ident,
    pub idempotency_digest: Digest,
    pub principal_binding_digest: Digest,
    pub snapshot_id: UuidV1,
    pub loaded_receipt_id: UuidV1,
    pub manifest_digest: Digest,
    pub observed_registry_digest: Digest,
    pub runtime_generation: Revision,
    pub enrollment_id: UuidV1,
    pub capability_id: Ident,
    pub operation_kind: OperationKindV1,
    pub model: Option<ModelId>,
    pub input_digest: Digest,
    pub payload_digest: Digest,
    pub body_digest: Digest,
    pub destination_digest: Digest,
    pub quote_id: Option<UuidV1>,
    pub approval_id: Option<Ident>,
    pub request_timestamp_ms: EpochMs,
    pub database_epoch: Revision,
    pub rate_dimensions: RateDimensionsV1,
    pub reserved_micros: UsdMicros,
    pub frozen_quote: Option<ModelQuoteV1>,
    pub frozen_identity: FrozenCredentialIdentityV1,
    pub commitment_digest: Digest,
    pub ledger_sequence: Counter,
    pub ledger_digest: Digest,
}

impl DispatchCommitV1 {
    /// Exact immutable request material: idempotency key scope, binding,
    /// revisions, operation, payload/body/destination and reservation.
    /// Transient dispatch/request ids and wall-clock timestamps are excluded
    /// so a reconnect replays the status instead of charging twice.
    pub fn idempotency_material(&self) -> serde_json::Value {
        serde_json::json!({
            "kind": "connection.dispatch.idempotency@1",
            "workspace_id": self.workspace_id,
            "custody_domain": self.custody_domain,
            "principal_binding_digest": self.principal_binding_digest,
            "idempotency_key": self.idempotency_key,
            "connection_id": self.connection_id,
            "connection_incarnation": self.connection_incarnation,
            "credential_revision": self.credential_revision,
            "authorization_revision": self.authorization_revision,
            "policy_revision": self.policy_revision,
            "operation_kind": self.operation_kind,
            "model": self.model,
            "input_digest": self.input_digest,
            "payload_digest": self.payload_digest,
            "body_digest": self.body_digest,
            "destination_digest": self.destination_digest,
            "quote_id": self.quote_id,
            "approval_id": self.approval_id,
            "reserved_micros": self.reserved_micros,
        })
    }

    /// The immutable binding/reservation material: every dispatch field except
    /// the final journal position (`ledger_sequence`/`ledger_digest`) and the
    /// commitment digest itself. Safe to journal and safe to include in the
    /// ledger record's `refs` (it cannot contain the head it precedes).
    pub fn binding_material(&self) -> serde_json::Value {
        serde_json::json!({
            "kind": "connection.dispatch.binding@1",
            "dispatch_id": self.dispatch_id,
            "request_id": self.request_id,
            "state": self.state,
            "workspace_id": self.workspace_id,
            "custody_domain": self.custody_domain,
            "connection_id": self.connection_id,
            "provider_kind": self.provider_kind,
            "connection_incarnation": self.connection_incarnation,
            "credential_revision": self.credential_revision,
            "authorization_revision": self.authorization_revision,
            "policy_revision": self.policy_revision,
            "idempotency_key": self.idempotency_key,
            "idempotency_digest": self.idempotency_digest,
            "principal_binding_digest": self.principal_binding_digest,
            "snapshot_id": self.snapshot_id,
            "loaded_receipt_id": self.loaded_receipt_id,
            "manifest_digest": self.manifest_digest,
            "observed_registry_digest": self.observed_registry_digest,
            "runtime_generation": self.runtime_generation,
            "enrollment_id": self.enrollment_id,
            "capability_id": self.capability_id,
            "operation_kind": self.operation_kind,
            "model": self.model,
            "input_digest": self.input_digest,
            "payload_digest": self.payload_digest,
            "body_digest": self.body_digest,
            "destination_digest": self.destination_digest,
            "quote_id": self.quote_id,
            "approval_id": self.approval_id,
            "request_timestamp_ms": self.request_timestamp_ms,
            "database_epoch": self.database_epoch,
            "rate_dimensions": self.rate_dimensions,
            "reserved_micros": self.reserved_micros,
            "frozen_quote": self.frozen_quote,
            "frozen_identity": self.frozen_identity,
        })
    }

    /// Digest of the immutable binding/reservation, independent of the final
    /// ledger position.
    pub fn binding_digest(&self) -> Digest {
        crate::connection_dispatch::canonical::material_digest_value(
            CONNECTION_DISPATCH_DOMAIN,
            &self.binding_material(),
        )
    }

    /// Metadata digests an adapter may put in the ledger record's `refs`
    /// without referencing the head or the final commitment digest (so a
    /// generic metadata journal never has a circular hash).
    pub fn binding_refs(&self) -> Vec<Digest> {
        vec![
            self.principal_binding_digest.clone(),
            self.idempotency_digest.clone(),
            self.input_digest.clone(),
            self.payload_digest.clone(),
            self.body_digest.clone(),
            self.destination_digest.clone(),
        ]
    }

    /// The frozen commitment digest over every immutable binding and the real
    /// journal position.
    pub fn compute_commitment_digest(&self) -> Digest {
        let material = serde_json::json!({
            "kind": "connection.dispatch.commitment@1",
            "dispatch_id": self.dispatch_id,
            "request_id": self.request_id,
            "workspace_id": self.workspace_id,
            "custody_domain": self.custody_domain,
            "principal_binding_digest": self.principal_binding_digest,
            "connection_id": self.connection_id,
            "connection_incarnation": self.connection_incarnation,
            "provider_kind": self.provider_kind,
            "credential_revision": self.credential_revision,
            "authorization_revision": self.authorization_revision,
            "policy_revision": self.policy_revision,
            "idempotency_digest": self.idempotency_digest,
            "snapshot_id": self.snapshot_id,
            "loaded_receipt_id": self.loaded_receipt_id,
            "manifest_digest": self.manifest_digest,
            "observed_registry_digest": self.observed_registry_digest,
            "runtime_generation": self.runtime_generation,
            "enrollment_id": self.enrollment_id,
            "capability_id": self.capability_id,
            "operation_kind": self.operation_kind,
            "model": self.model,
            "input_digest": self.input_digest,
            "payload_digest": self.payload_digest,
            "body_digest": self.body_digest,
            "destination_digest": self.destination_digest,
            "quote_id": self.quote_id,
            "approval_id": self.approval_id,
            "request_timestamp_ms": self.request_timestamp_ms,
            "rate_dimensions": self.rate_dimensions,
            "reserved_micros": self.reserved_micros,
            "frozen_quote": self.frozen_quote,
            "frozen_identity": self.frozen_identity,
            "ledger_sequence": self.ledger_sequence,
            "ledger_digest": self.ledger_digest,
        });
        crate::connection_dispatch::canonical::material_digest_value(
            CONNECTION_DISPATCH_DOMAIN,
            &material,
        )
    }
}

/// Verify a durable commit row before it becomes an execution handle.
pub fn validate_commit_v1(commit: &DispatchCommitV1) -> Result<(), DispatchError> {
    require_v(commit.v)?;
    if commit.state != DispatchStateV1::Committed {
        return Err(validation_error(ErrorCodeV1::StateConflict));
    }
    if commit.ledger_sequence.get() == 0 {
        return Err(validation_error(ErrorCodeV1::LedgerMismatch));
    }
    let expected = commit.compute_commitment_digest();
    if expected != commit.commitment_digest {
        return Err(validation_error(ErrorCodeV1::DigestMismatch));
    }
    let idempotency = crate::connection_dispatch::canonical::material_digest_value(
        CONNECTION_DISPATCH_DOMAIN,
        &commit.idempotency_material(),
    );
    if idempotency != commit.idempotency_digest {
        return Err(validation_error(ErrorCodeV1::DigestMismatch));
    }
    if commit.operation_kind == OperationKindV1::TextGenerate && commit.frozen_quote.is_none() {
        return Err(validation_error(ErrorCodeV1::PricingUnavailable));
    }
    Ok(())
}

/// The planner's output: immutable binding/reservation data BEFORE the
/// durable transaction. Its `ledger_sequence`/`ledger_digest`/
/// `commitment_digest` are zero placeholders; [`Self::finalize`] binds the
/// actual transaction journal head. Plain data; possessing it authorizes
/// nothing.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PreparedDispatchV1 {
    commit: DispatchCommitV1,
    previous_head: LedgerHeadV1,
}

impl PreparedDispatchV1 {
    pub(crate) fn new(commit: DispatchCommitV1, previous_head: LedgerHeadV1) -> Self {
        Self {
            commit,
            previous_head,
        }
    }
    /// Reconstruct the planner output from its own wire form (the trusted
    /// adapter's plan result) plus the ledger head it observed, for
    /// [`Self::finalize`].
    pub fn resume(commit: DispatchCommitV1, previous_head: LedgerHeadV1) -> Self {
        Self {
            commit,
            previous_head,
        }
    }
    pub fn previous_head(&self) -> &LedgerHeadV1 {
        &self.previous_head
    }
    pub fn commit_facts(&self) -> &DispatchCommitV1 {
        &self.commit
    }
    pub fn dispatch_id(&self) -> &UuidV1 {
        &self.commit.dispatch_id
    }
    pub fn request_id(&self) -> &UuidV1 {
        &self.commit.request_id
    }
    pub fn reservation(&self) -> UsdMicros {
        self.commit.reserved_micros
    }
    pub fn binding_digest(&self) -> Digest {
        self.commit.binding_digest()
    }
    pub fn binding_refs(&self) -> Vec<Digest> {
        self.commit.binding_refs()
    }
    /// Bind the exact journal head produced by the NEW durable transaction.
    /// The record(s) that produced this head must reference
    /// [`Self::binding_refs`] (never this head or the final commitment
    /// digest), so no hash cycle exists. Returns the durable commit row.
    pub fn finalize(&self, head: &LedgerHeadV1) -> Result<DispatchCommitV1, DispatchError> {
        if self.commit.ledger_sequence.get() != 0 {
            return Err(validation_error(ErrorCodeV1::StateConflict));
        }
        if head.sequence.get() == 0
            || head.database_epoch != self.commit.database_epoch
            || self.previous_head.database_epoch != self.commit.database_epoch
            || head.sequence.get() <= self.previous_head.sequence.get()
        {
            return Err(validation_error(ErrorCodeV1::LedgerMismatch));
        }
        let mut commit = self.commit.clone();
        commit.ledger_sequence = head.sequence;
        commit.ledger_digest = head.digest.clone();
        commit.commitment_digest = commit.compute_commitment_digest();
        validate_commit_v1(&commit)?;
        Ok(commit)
    }
}
