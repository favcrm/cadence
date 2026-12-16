//! Strict v1 wire DTOs for protected Connections: dispatch, management,
//! manifest/snapshot/receipt. Every struct rejects unknown fields; every
//! selector is a bounded identifier, canonical UUID, digest or exact integer
//! string. No DTO accepts secrets, URLs the caller chooses, actor/role
//! assertions, runtime proofs or `authorized` booleans.
use crate::connection_dispatch::canonical::CONNECTION_DISPATCH_DOMAIN;
use crate::connection_dispatch::primitives::{
    AgentUid, Digest, EpochMs, Ident, MaxOutputTokens, ModelId, Revision, UsdMicros, UuidV1,
};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use std::fmt;

mod admission;
mod receipt;

pub use admission::*;
pub use receipt::*;

pub const CONNECTION_CONTRACT_VERSION: u32 = 1;
pub const MAX_OPERATION_BYTES: usize = 1024 * 1024;
pub const MAX_MANAGEMENT_BYTES: usize = 256 * 1024;
pub const MAX_CREDENTIAL_SUBMIT_BYTES: usize = 96 * 1024;
pub const MAX_RAW_CREDENTIAL_BYTES: usize = 65_536;
pub const MAX_SNAPSHOT_BYTES: usize = 256 * 1024;
pub const MAX_REFUSAL_BYTES: usize = 2 * 1024;
pub const MAX_MODEL_TEXT_BYTES: usize = 1024 * 1024;
pub const MAX_RECEIPT_METADATA_BYTES: usize = 8 * 1024;
pub const MAX_RECEIPT_BYTES: usize = MAX_MODEL_TEXT_BYTES + MAX_RECEIPT_METADATA_BYTES;
pub const MAX_MESSAGES: usize = 100;
pub const MAX_MESSAGE_BYTES: usize = 65_536;
pub const SNAPSHOT_LIFETIME_MS: u64 = 60_000;
pub const QUOTE_LIFETIME_MS: u64 = 60_000;
pub const RATE_WINDOW_MS: u64 = 60_000;
pub const DAILY_WINDOW_MS: u64 = 86_400_000;

/// The closed refusal/admission error set. The wire string and the human
/// message are fixed per variant; adapters never compose them.
#[derive(
    Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize, JsonSchema,
)]
#[serde(rename_all = "snake_case")]
pub enum ErrorCodeV1 {
    InvalidRequest,
    UnsupportedVersion,
    DigestMismatch,
    PrincipalRequired,
    SessionExpired,
    ManagementForbidden,
    OperationNotGranted,
    RuntimeRevoked,
    DataPolicyRefused,
    DestinationRefused,
    NotFound,
    MethodNotAllowed,
    StaleRevision,
    IdempotencyConflict,
    LoadedStateMismatch,
    PlacementChanged,
    ApprovalRequired,
    PriceChanged,
    PayloadTooLarge,
    RateLimit,
    SpendLimit,
    RuntimeUnqualified,
    CapabilityUnavailable,
    CustodyLocked,
    PricingUnavailable,
    UnsupportedVerification,
    EntrySessionRequired,
    AlreadySubmitted,
    NonceExpired,
    RequestChanged,
    RequestNotReady,
    ProviderRefused,
    ReservationOverrun,
    ClockRegression,
    StateConflict,
    LedgerMismatch,
}

impl ErrorCodeV1 {
    pub fn as_str(self) -> &'static str {
        match self {
            ErrorCodeV1::InvalidRequest => "invalid_request",
            ErrorCodeV1::UnsupportedVersion => "unsupported_version",
            ErrorCodeV1::DigestMismatch => "digest_mismatch",
            ErrorCodeV1::PrincipalRequired => "principal_required",
            ErrorCodeV1::SessionExpired => "session_expired",
            ErrorCodeV1::ManagementForbidden => "management_forbidden",
            ErrorCodeV1::OperationNotGranted => "operation_not_granted",
            ErrorCodeV1::RuntimeRevoked => "runtime_revoked",
            ErrorCodeV1::DataPolicyRefused => "data_policy_refused",
            ErrorCodeV1::DestinationRefused => "destination_refused",
            ErrorCodeV1::NotFound => "not_found",
            ErrorCodeV1::MethodNotAllowed => "method_not_allowed",
            ErrorCodeV1::StaleRevision => "stale_revision",
            ErrorCodeV1::IdempotencyConflict => "idempotency_conflict",
            ErrorCodeV1::LoadedStateMismatch => "loaded_state_mismatch",
            ErrorCodeV1::PlacementChanged => "placement_changed",
            ErrorCodeV1::ApprovalRequired => "approval_required",
            ErrorCodeV1::PriceChanged => "price_changed",
            ErrorCodeV1::PayloadTooLarge => "payload_too_large",
            ErrorCodeV1::RateLimit => "rate_limit",
            ErrorCodeV1::SpendLimit => "spend_limit",
            ErrorCodeV1::RuntimeUnqualified => "runtime_unqualified",
            ErrorCodeV1::CapabilityUnavailable => "capability_unavailable",
            ErrorCodeV1::CustodyLocked => "custody_locked",
            ErrorCodeV1::PricingUnavailable => "pricing_unavailable",
            ErrorCodeV1::UnsupportedVerification => "unsupported_verification",
            ErrorCodeV1::EntrySessionRequired => "entry_session_required",
            ErrorCodeV1::AlreadySubmitted => "already_submitted",
            ErrorCodeV1::NonceExpired => "nonce_expired",
            ErrorCodeV1::RequestChanged => "request_changed",
            ErrorCodeV1::RequestNotReady => "request_not_ready",
            ErrorCodeV1::ProviderRefused => "provider_refused",
            ErrorCodeV1::ReservationOverrun => "reservation_overrun",
            ErrorCodeV1::ClockRegression => "clock_regression",
            ErrorCodeV1::StateConflict => "state_conflict",
            ErrorCodeV1::LedgerMismatch => "ledger_mismatch",
        }
    }

    pub fn message(self) -> &'static str {
        match self {
            ErrorCodeV1::InvalidRequest => "request is malformed",
            ErrorCodeV1::UnsupportedVersion => "contract version is unsupported",
            ErrorCodeV1::DigestMismatch => "material digest does not match the frozen dispatch",
            ErrorCodeV1::PrincipalRequired => "a positively identified caller is required",
            ErrorCodeV1::SessionExpired => "the session binding has expired",
            ErrorCodeV1::ManagementForbidden => "management authority is required",
            ErrorCodeV1::OperationNotGranted => "the connection does not grant this operation",
            ErrorCodeV1::RuntimeRevoked => "the runtime is fenced or revoked",
            ErrorCodeV1::DataPolicyRefused => "the data scope does not permit this payload",
            ErrorCodeV1::DestinationRefused => "the destination is not approved",
            ErrorCodeV1::NotFound => "the selector is unavailable",
            ErrorCodeV1::MethodNotAllowed => "the method is not allowed",
            ErrorCodeV1::StaleRevision => {
                "the credential, authorization or policy revision changed"
            }
            ErrorCodeV1::IdempotencyConflict => {
                "the idempotency key is bound to different material"
            }
            ErrorCodeV1::LoadedStateMismatch => "the loaded runtime state does not match",
            ErrorCodeV1::PlacementChanged => "the placement or custody epoch changed",
            ErrorCodeV1::ApprovalRequired => "a current human approval is required",
            ErrorCodeV1::PriceChanged => "the model quote is stale or bound to other material",
            ErrorCodeV1::PayloadTooLarge => "the payload exceeds its byte limit",
            ErrorCodeV1::RateLimit => "a rate or concurrency limit refused the operation",
            ErrorCodeV1::SpendLimit => "a spending limit refused the operation",
            ErrorCodeV1::RuntimeUnqualified => "no qualified runtime is current",
            ErrorCodeV1::CapabilityUnavailable => "the capability is not available",
            ErrorCodeV1::CustodyLocked => "custody is locked or unavailable",
            ErrorCodeV1::PricingUnavailable => "no bounded price is available",
            ErrorCodeV1::UnsupportedVerification => {
                "the provider has no reviewed verification adapter"
            }
            ErrorCodeV1::EntrySessionRequired => "an authenticated human entry session is required",
            ErrorCodeV1::AlreadySubmitted => "the entry attempt was already submitted",
            ErrorCodeV1::NonceExpired => "the one-use form nonce expired",
            ErrorCodeV1::RequestChanged => "the credential request changed",
            ErrorCodeV1::RequestNotReady => "the credential request is not ready",
            ErrorCodeV1::ProviderRefused => "the provider refused before execution",
            ErrorCodeV1::ReservationOverrun => "actual validated cost exceeded the reservation",
            ErrorCodeV1::ClockRegression => "the durable clock floor is ahead of the request time",
            ErrorCodeV1::StateConflict => "the dispatch state does not permit this transition",
            ErrorCodeV1::LedgerMismatch => "the protected ledger prefix does not match",
        }
    }

    pub fn status(self) -> u16 {
        match self {
            ErrorCodeV1::InvalidRequest
            | ErrorCodeV1::UnsupportedVersion
            | ErrorCodeV1::DigestMismatch
            | ErrorCodeV1::UnsupportedVerification => 400,
            ErrorCodeV1::PrincipalRequired
            | ErrorCodeV1::SessionExpired
            | ErrorCodeV1::EntrySessionRequired => 401,
            ErrorCodeV1::ManagementForbidden
            | ErrorCodeV1::OperationNotGranted
            | ErrorCodeV1::RuntimeRevoked
            | ErrorCodeV1::DataPolicyRefused
            | ErrorCodeV1::DestinationRefused => 403,
            ErrorCodeV1::NotFound => 404,
            ErrorCodeV1::MethodNotAllowed => 405,
            ErrorCodeV1::StaleRevision
            | ErrorCodeV1::IdempotencyConflict
            | ErrorCodeV1::LoadedStateMismatch
            | ErrorCodeV1::PlacementChanged
            | ErrorCodeV1::ApprovalRequired
            | ErrorCodeV1::PriceChanged
            | ErrorCodeV1::AlreadySubmitted
            | ErrorCodeV1::NonceExpired
            | ErrorCodeV1::RequestChanged
            | ErrorCodeV1::ClockRegression
            | ErrorCodeV1::StateConflict
            | ErrorCodeV1::LedgerMismatch => 409,
            ErrorCodeV1::PayloadTooLarge => 413,
            ErrorCodeV1::RateLimit | ErrorCodeV1::SpendLimit => 429,
            ErrorCodeV1::RuntimeUnqualified
            | ErrorCodeV1::CapabilityUnavailable
            | ErrorCodeV1::CustodyLocked
            | ErrorCodeV1::PricingUnavailable
            | ErrorCodeV1::RequestNotReady => 503,
            // Terminal receipt states answer 200 with a closed refusal.
            ErrorCodeV1::ProviderRefused | ErrorCodeV1::ReservationOverrun => 200,
        }
    }

    /// Codes a settlement may report as a definitive pre-execution refusal.
    pub fn is_settlement_refusal(self) -> bool {
        matches!(
            self,
            ErrorCodeV1::ProviderRefused
                | ErrorCodeV1::OperationNotGranted
                | ErrorCodeV1::DataPolicyRefused
                | ErrorCodeV1::DestinationRefused
                | ErrorCodeV1::PricingUnavailable
                | ErrorCodeV1::CustodyLocked
        )
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DispatchError {
    pub code: ErrorCodeV1,
    pub message: &'static str,
}

impl DispatchError {
    pub fn new(code: ErrorCodeV1) -> Self {
        Self {
            code,
            message: code.message(),
        }
    }
    pub fn code_str(&self) -> &'static str {
        self.code.as_str()
    }
}

impl fmt::Display for DispatchError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}: {}", self.code.as_str(), self.message)
    }
}
impl std::error::Error for DispatchError {}

fn validation_error(code: ErrorCodeV1) -> DispatchError {
    DispatchError::new(code)
}

/// Exact length of a canonical-decimal vector, refusing oversized snapshots.
fn bounded<T>(items: &[T], max: usize, code: ErrorCodeV1) -> Result<(), DispatchError> {
    if items.len() > max {
        return Err(validation_error(code));
    }
    Ok(())
}

fn require_v(v: u32) -> Result<(), DispatchError> {
    if v != CONNECTION_CONTRACT_VERSION {
        return Err(validation_error(ErrorCodeV1::UnsupportedVersion));
    }
    Ok(())
}

// ---------------------------------------------------------------------------
// Operation union (agent path: three tags; smtp.verify@1 is not representable)
// ---------------------------------------------------------------------------

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub enum TextGenerateKindV1 {
    #[serde(rename = "text.generate@1")]
    TextGenerate,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub enum SmtpSendKindV1 {
    #[serde(rename = "smtp.send@1")]
    SmtpSend,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub enum SmtpTestSendKindV1 {
    #[serde(rename = "smtp.test_send@1")]
    SmtpTestSend,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub enum SmtpVerifyKindV1 {
    #[serde(rename = "smtp.verify@1")]
    SmtpVerify,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub enum TextGeneratedKindV1 {
    #[serde(rename = "text.generated@1")]
    TextGenerated,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub enum SmtpAcceptedKindV1 {
    #[serde(rename = "smtp.accepted@1")]
    SmtpAccepted,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub enum SmtpVerifiedKindV1 {
    #[serde(rename = "smtp.verified@1")]
    SmtpVerified,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub enum AgenticosSearchConsoleReportKindV1 {
    #[serde(rename = "agenticos.search_console_report@1")]
    AgenticosSearchConsoleReport,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub enum AgenticosReadResultKindV1 {
    #[serde(rename = "agenticos.read@1")]
    AgenticosRead,
}

/// The typed operations a protected Connection dispatch may name.
#[derive(
    Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize, JsonSchema,
)]
#[serde(rename_all = "snake_case")]
pub enum OperationKindV1 {
    #[serde(rename = "text.generate@1")]
    TextGenerate,
    #[serde(rename = "smtp.send@1")]
    SmtpSend,
    #[serde(rename = "smtp.test_send@1")]
    SmtpTestSend,
    #[serde(rename = "smtp.verify@1")]
    SmtpVerify,
    #[serde(rename = "agenticos.search_console_report@1")]
    AgenticosSearchConsoleReport,
}

impl OperationKindV1 {
    pub fn as_str(self) -> &'static str {
        match self {
            OperationKindV1::TextGenerate => "text.generate@1",
            OperationKindV1::SmtpSend => "smtp.send@1",
            OperationKindV1::SmtpTestSend => "smtp.test_send@1",
            OperationKindV1::SmtpVerify => "smtp.verify@1",
            OperationKindV1::AgenticosSearchConsoleReport => "agenticos.search_console_report@1",
        }
    }
    /// Operations a human may invoke; never obtainable from an agent grant.
    pub fn is_human_only(self) -> bool {
        matches!(
            self,
            OperationKindV1::SmtpTestSend | OperationKindV1::SmtpVerify
        )
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum MessageRole {
    System,
    User,
    Assistant,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct MessageV1 {
    pub role: MessageRole,
    pub content: String,
}

/// `text.generate@1`: explicit model, bounded messages, explicit caller cap.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct TextGenerateV1 {
    pub kind: TextGenerateKindV1,
    pub quote_id: UuidV1,
    pub model: ModelId,
    pub messages: Vec<MessageV1>,
    pub max_output_tokens: MaxOutputTokens,
    pub max_cost_micros: UsdMicros,
    pub data_scope_id: Ident,
}

/// `smtp.send@1`: the exact server-resolved human-approved send only.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct SmtpSendV1 {
    pub kind: SmtpSendKindV1,
    pub approved_send_id: Ident,
}

/// `smtp.test_send@1`: human-only test whose server record binds the content.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct NativeSmtpTestV1 {
    pub kind: SmtpTestSendKindV1,
    pub test_request_id: UuidV1,
}

/// Internal human verification operation. Never part of the agent union.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct HumanSmtpVerifyV1 {
    pub kind: SmtpVerifyKindV1,
    pub verification_request_id: UuidV1,
}

/// The agent-invokable union: three tags, `smtp.verify@1` impossible.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub enum SearchConsoleDimensionV1 {
    #[serde(rename = "query")]
    Query,
    #[serde(rename = "page")]
    Page,
    #[serde(rename = "country")]
    Country,
    #[serde(rename = "device")]
    Device,
    #[serde(rename = "date")]
    Date,
    #[serde(rename = "searchAppearance")]
    SearchAppearance,
}

impl SearchConsoleDimensionV1 {
    pub fn as_str(self) -> &'static str {
        match self {
            SearchConsoleDimensionV1::Query => "query",
            SearchConsoleDimensionV1::Page => "page",
            SearchConsoleDimensionV1::Country => "country",
            SearchConsoleDimensionV1::Device => "device",
            SearchConsoleDimensionV1::Date => "date",
            SearchConsoleDimensionV1::SearchAppearance => "searchAppearance",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct AgenticosSearchConsoleReportV1 {
    pub kind: AgenticosSearchConsoleReportKindV1,
    pub site_url: String,
    pub start_date: String,
    pub end_date: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub dimensions: Vec<SearchConsoleDimensionV1>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub row_limit: Option<u16>,
}

#[allow(clippy::large_enum_variant)]
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(untagged)]
pub enum AgentOperationV1 {
    TextGenerate(TextGenerateV1),
    SmtpSend(SmtpSendV1),
    SmtpTestSend(NativeSmtpTestV1),
    AgenticosSearchConsoleReport(AgenticosSearchConsoleReportV1),
}

impl AgentOperationV1 {
    pub fn kind(&self) -> OperationKindV1 {
        match self {
            AgentOperationV1::TextGenerate(_) => OperationKindV1::TextGenerate,
            AgentOperationV1::SmtpSend(_) => OperationKindV1::SmtpSend,
            AgentOperationV1::SmtpTestSend(_) => OperationKindV1::SmtpTestSend,
            AgentOperationV1::AgenticosSearchConsoleReport(_) => {
                OperationKindV1::AgenticosSearchConsoleReport
            }
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ConnectionInvokeV1 {
    pub v: u32,
    pub connection_id: Ident,
    pub expected_credential_revision: Revision,
    pub expected_authorization_revision: Revision,
    pub idempotency_key: Ident,
    pub snapshot_id: UuidV1,
    pub loaded_receipt_id: UuidV1,
    pub capability_id: Ident,
    pub operation: AgentOperationV1,
}

/// Human verification admission, constructed only after the trusted custody
/// owner claimed the exact human attempt.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct HumanSmtpVerifyAdmissionV1 {
    pub v: u32,
    pub connection_id: Ident,
    pub expected_credential_revision: Revision,
    pub expected_authorization_revision: Revision,
    pub verification_request_id: UuidV1,
}

#[allow(clippy::large_enum_variant)]
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum AdmissionRequestV1 {
    Agent(ConnectionInvokeV1),
    HumanSmtpVerify(HumanSmtpVerifyAdmissionV1),
}

impl AdmissionRequestV1 {
    pub fn kind(&self) -> OperationKindV1 {
        match self {
            AdmissionRequestV1::Agent(invoke) => invoke.operation.kind(),
            AdmissionRequestV1::HumanSmtpVerify(_) => OperationKindV1::SmtpVerify,
        }
    }
    pub fn connection_id(&self) -> &Ident {
        match self {
            AdmissionRequestV1::Agent(invoke) => &invoke.connection_id,
            AdmissionRequestV1::HumanSmtpVerify(request) => &request.connection_id,
        }
    }
    pub fn expected_credential_revision(&self) -> Revision {
        match self {
            AdmissionRequestV1::Agent(invoke) => invoke.expected_credential_revision,
            AdmissionRequestV1::HumanSmtpVerify(request) => request.expected_credential_revision,
        }
    }
    pub fn expected_authorization_revision(&self) -> Revision {
        match self {
            AdmissionRequestV1::Agent(invoke) => invoke.expected_authorization_revision,
            AdmissionRequestV1::HumanSmtpVerify(request) => request.expected_authorization_revision,
        }
    }
    pub fn idempotency_key(&self) -> &str {
        match self {
            AdmissionRequestV1::Agent(invoke) => invoke.idempotency_key.as_str(),
            AdmissionRequestV1::HumanSmtpVerify(request) => {
                request.verification_request_id.as_str()
            }
        }
    }
    pub fn validate(&self) -> Result<(), DispatchError> {
        match self {
            AdmissionRequestV1::Agent(invoke) => validate_connection_invoke_v1(invoke),
            AdmissionRequestV1::HumanSmtpVerify(request) => {
                require_v(request.v)?;
                Ok(())
            }
        }
    }
}

fn is_valid_calendar_date(value: &str) -> bool {
    let bytes = value.as_bytes();
    if bytes.len() != 10 || bytes[4] != b'-' || bytes[7] != b'-' {
        return false;
    }
    if !bytes[0..4].iter().all(u8::is_ascii_digit)
        || !bytes[5..7].iter().all(u8::is_ascii_digit)
        || !bytes[8..10].iter().all(u8::is_ascii_digit)
    {
        return false;
    }
    let (Ok(year), Ok(month), Ok(day)) = (
        value[0..4].parse::<u16>(),
        value[5..7].parse::<u8>(),
        value[8..10].parse::<u8>(),
    ) else {
        return false;
    };
    if year == 0 || !(1..=12).contains(&month) {
        return false;
    }
    let leap = (year % 4 == 0 && year % 100 != 0) || (year % 400 == 0);
    let max_day = match month {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        4 | 6 | 9 | 11 => 30,
        2 if leap => 29,
        2 => 28,
        _ => return false,
    };
    (1..=max_day).contains(&day)
}

fn valid_search_console_site_url(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= crate::connection_dispatch::primitives::MAX_HTTPS_URL_BYTES
        && !value
            .chars()
            .any(|ch| ch.is_whitespace() || ch.is_control())
}

pub fn validate_connection_invoke_v1(invoke: &ConnectionInvokeV1) -> Result<(), DispatchError> {
    require_v(invoke.v)?;
    match &invoke.operation {
        AgentOperationV1::TextGenerate(operation) => {
            if operation.messages.is_empty() || operation.messages.len() > MAX_MESSAGES {
                return Err(validation_error(ErrorCodeV1::InvalidRequest));
            }
            let mut bytes = 0usize;
            for message in &operation.messages {
                bytes = bytes
                    .checked_add(message.content.len())
                    .ok_or_else(|| validation_error(ErrorCodeV1::PayloadTooLarge))?;
            }
            if bytes > MAX_MESSAGE_BYTES {
                return Err(validation_error(ErrorCodeV1::PayloadTooLarge));
            }
        }
        AgentOperationV1::SmtpSend(_) | AgentOperationV1::SmtpTestSend(_) => {}
        AgentOperationV1::AgenticosSearchConsoleReport(operation) => {
            if !valid_search_console_site_url(&operation.site_url)
                || !is_valid_calendar_date(&operation.start_date)
                || !is_valid_calendar_date(&operation.end_date)
                || operation.start_date > operation.end_date
                || operation.dimensions.len() > 1
            {
                return Err(validation_error(ErrorCodeV1::InvalidRequest));
            }
            if let Some(limit) = operation.row_limit
                && !(1..=1000).contains(&limit)
            {
                return Err(validation_error(ErrorCodeV1::InvalidRequest));
            }
        }
    }
    Ok(())
}

/// The canonical material of an agent operation (used for input/payload
/// digests and the frozen commitment).
pub fn operation_material(invoke: &ConnectionInvokeV1) -> serde_json::Value {
    serde_json::to_value(&invoke.operation).expect("an operation serializes")
}

pub fn messages_digest(messages: &[MessageV1]) -> Digest {
    let material = serde_json::json!({"kind": "text.input@1", "messages": messages});
    crate::connection_dispatch::canonical::material_digest_value(
        CONNECTION_DISPATCH_DOMAIN,
        &material,
    )
}

/// The exact destination material digest used by send approvals and the
/// dispatch commitment.
pub fn destination_digest_for(destination: &ResolvedDestinationV1) -> Digest {
    crate::connection_dispatch::canonical::material_digest_value(
        CONNECTION_DISPATCH_DOMAIN,
        &serde_json::json!({"kind": "destination@1", "destination": destination}),
    )
}

// ---------------------------------------------------------------------------
// Args for the five operations
// ---------------------------------------------------------------------------

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct SnapshotArgsV1 {
    pub v: u32,
    pub manifest_id: Ident,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct QuoteArgsV1 {
    pub v: u32,
    pub connection_id: Ident,
    pub expected_credential_revision: Revision,
    pub expected_authorization_revision: Revision,
    pub snapshot_id: UuidV1,
    pub loaded_receipt_id: UuidV1,
    pub capability_id: Ident,
    pub model: ModelId,
    pub max_output_tokens: MaxOutputTokens,
    pub max_cost_micros: UsdMicros,
    pub data_scope_id: Ident,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct StageSendArgsV1 {
    pub v: u32,
    pub connection_id: Ident,
    pub snapshot_id: UuidV1,
    pub loaded_receipt_id: UuidV1,
    pub capability_id: Ident,
    pub source_id: Ident,
    pub expected_source_digest: Digest,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ResultArgsV1 {
    pub v: u32,
    pub dispatch_id: UuidV1,
    pub request_id: UuidV1,
}

// ---------------------------------------------------------------------------
// Manifest / snapshot / loaded receipt (public, secret-free)
// ---------------------------------------------------------------------------

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum ArtifactKindV1 {
    Skill,
    Mcp,
    Tool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum EffectClassV1 {
    Read,
    Draft,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ArtifactV1 {
    pub artifact_id: Ident,
    pub kind: ArtifactKindV1,
    pub version: Ident,
    pub content_digest: Digest,
    pub implementation_digest: Digest,
    pub resource_digest: Digest,
    pub input_schema_digest: Digest,
    pub output_schema_digest: Digest,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct CallableV1 {
    pub name: Ident,
    pub version: Ident,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct CapabilityV1 {
    pub capability_id: Ident,
    pub callable: CallableV1,
    pub artifact_id: Ident,
    pub operation: OperationKindV1,
    pub effect: EffectClassV1,
    pub connection_scope: Ident,
    pub policy_scope: Ident,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ManifestV1 {
    pub v: u32,
    pub manifest_id: Ident,
    pub revision: Revision,
    pub artifacts: Vec<ArtifactV1>,
    pub capabilities: Vec<CapabilityV1>,
    pub policy_digest: Digest,
    pub material_digest: Digest,
}

pub fn validate_manifest_v1(manifest: &ManifestV1) -> Result<(), DispatchError> {
    require_v(manifest.v)?;
    if manifest.artifacts.is_empty() || manifest.capabilities.is_empty() {
        return Err(validation_error(ErrorCodeV1::InvalidRequest));
    }
    bounded(&manifest.artifacts, 1024, ErrorCodeV1::PayloadTooLarge)?;
    bounded(&manifest.capabilities, 1024, ErrorCodeV1::PayloadTooLarge)?;
    let mut artifact_ids = std::collections::BTreeSet::new();
    for artifact in &manifest.artifacts {
        if !artifact_ids.insert(artifact.artifact_id.as_str()) {
            return Err(validation_error(ErrorCodeV1::InvalidRequest));
        }
    }
    let mut capability_ids = std::collections::BTreeSet::new();
    for capability in &manifest.capabilities {
        if !capability_ids.insert(capability.capability_id.as_str()) {
            return Err(validation_error(ErrorCodeV1::InvalidRequest));
        }
        if !artifact_ids.contains(capability.artifact_id.as_str()) {
            return Err(validation_error(ErrorCodeV1::CapabilityUnavailable));
        }
    }
    Ok(())
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct RequesterV1 {
    pub agent_uid: AgentUid,
    pub session_binding_id: UuidV1,
    pub runtime_generation: Revision,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ConnectionBindingV1 {
    pub connection_id: Ident,
    pub provider_kind: ProviderKindV1,
    pub credential_revision: Revision,
    pub authorization_revision: Revision,
    pub allowed_operations: Vec<OperationKindV1>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct SnapshotV1 {
    pub v: u32,
    pub snapshot_id: UuidV1,
    pub requester: RequesterV1,
    pub manifest_id: Ident,
    pub manifest_revision: Revision,
    pub manifest_digest: Digest,
    pub policy_digest: Digest,
    pub connection_bindings: Vec<ConnectionBindingV1>,
    pub capabilities: Vec<CapabilityV1>,
    pub issued_at_ms: EpochMs,
    pub expires_at_ms: EpochMs,
}

pub fn validate_snapshot_v1(snapshot: &SnapshotV1) -> Result<(), DispatchError> {
    require_v(snapshot.v)?;
    let lifetime = snapshot
        .expires_at_ms
        .get()
        .saturating_sub(snapshot.issued_at_ms.get());
    if lifetime == 0 || lifetime > SNAPSHOT_LIFETIME_MS {
        return Err(validation_error(ErrorCodeV1::InvalidRequest));
    }
    let mut connections = std::collections::BTreeSet::new();
    for binding in &snapshot.connection_bindings {
        if !connections.insert(binding.connection_id.as_str()) {
            return Err(validation_error(ErrorCodeV1::InvalidRequest));
        }
        if binding.allowed_operations.is_empty() {
            return Err(validation_error(ErrorCodeV1::InvalidRequest));
        }
    }
    Ok(())
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct LoadedReceiptV1 {
    pub v: u32,
    pub loaded_receipt_id: UuidV1,
    pub snapshot_id: UuidV1,
    pub manifest_digest: Digest,
    pub observed_registry_digest: Digest,
    pub runtime_generation: Revision,
    pub enrollment_id: UuidV1,
    pub issued_at_ms: EpochMs,
    pub expires_at_ms: EpochMs,
}

pub fn validate_loaded_receipt_v1(
    receipt: &LoadedReceiptV1,
    snapshot: &SnapshotV1,
) -> Result<(), DispatchError> {
    require_v(receipt.v)?;
    if receipt.snapshot_id != snapshot.snapshot_id
        || receipt.manifest_digest != snapshot.manifest_digest
        || receipt.runtime_generation != snapshot.requester.runtime_generation
    {
        return Err(validation_error(ErrorCodeV1::LoadedStateMismatch));
    }
    if receipt.expires_at_ms.get() > snapshot.expires_at_ms.get()
        || receipt.expires_at_ms.get() <= receipt.issued_at_ms.get()
    {
        return Err(validation_error(ErrorCodeV1::InvalidRequest));
    }
    Ok(())
}

// ---------------------------------------------------------------------------
// Provider, destination, principal binding
// ---------------------------------------------------------------------------

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum ProviderKindV1 {
    Smtp,
    Openrouter,
    #[serde(rename = "agenticos-provider")]
    AgenticosProvider,
}

impl ProviderKindV1 {
    pub fn as_str(self) -> &'static str {
        match self {
            ProviderKindV1::Smtp => "smtp",
            ProviderKindV1::Openrouter => "openrouter",
            ProviderKindV1::AgenticosProvider => "agenticos-provider",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub enum RuntimeProfileV1 {
    #[serde(rename = "native-oci-agent/1")]
    NativeOciAgent1,
    #[serde(rename = "tenant-custody-worker/1")]
    TenantCustodyWorker1,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum FenceStateV1 {
    Clear,
    Revoking,
    Revoked,
    Unknown,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum PrincipalKindV1 {
    Agent,
    Human,
}

#[derive(
    Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize, JsonSchema,
)]
#[serde(rename_all = "snake_case")]
pub enum RoleV1 {
    Master,
    Worker,
}

impl RoleV1 {
    pub fn as_str(self) -> &'static str {
        match self {
            RoleV1::Master => "master",
            RoleV1::Worker => "worker",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum GrantStateV1 {
    Active,
    Revoked,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct NativeSessionV1 {
    pub session_id: Ident,
    pub generation: Revision,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct NativeRuntimeBindingV1 {
    pub kind: NativeBindingKindV1,
    pub launch_digest: Digest,
    pub continuity_digest: Digest,
    pub agent_generation: Revision,
    pub owner_generation: Revision,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub enum NativeBindingKindV1 {
    #[serde(rename = "native")]
    Native,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct HostedRuntimeBindingV1 {
    pub kind: HostedBindingKindV1,
    pub session_object_id: Ident,
    pub placement_epoch: Revision,
    pub activation_id: UuidV1,
    pub custody_epoch: Revision,
    pub restore_epoch: Revision,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub enum HostedBindingKindV1 {
    #[serde(rename = "hosted")]
    Hosted,
}

/// Native launch/continuity or hosted object/placement/activation/restore.
#[allow(clippy::large_enum_variant)]
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(untagged)]
pub enum RuntimeBindingV1 {
    Native(NativeRuntimeBindingV1),
    Hosted(HostedRuntimeBindingV1),
}

/// The persisted principal binding. Untrusted selectors never reach this
/// shape; it is built by the trusted adapter from durable rows.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct PrincipalBindingV1 {
    pub custody_domain: Ident,
    pub workspace_id: Ident,
    pub kind: PrincipalKindV1,
    pub principal_id: Ident,
    pub agent_uid: AgentUid,
    pub alias: Option<Ident>,
    pub native_session: Option<NativeSessionV1>,
    pub session_authority_ref: Option<Ident>,
    pub session_generation: Option<Revision>,
    pub conversation_generation: Option<Revision>,
    pub enrollment_generation: Revision,
    pub binding: RuntimeBindingV1,
}

// ---------------------------------------------------------------------------
// Trusted-adapter admission facts
// ---------------------------------------------------------------------------

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct RuntimeFactsV1 {
    pub profile: RuntimeProfileV1,
    pub runtime_generation: Revision,
    pub enrollment_id: UuidV1,
    pub loaded_receipt_id: UuidV1,
    pub observed_registry_digest: Digest,
    pub owner_epoch: Revision,
    pub custody_epoch: Option<Revision>,
    pub fence: FenceStateV1,
    pub snapshot_issued_ms: EpochMs,
    pub snapshot_expires_ms: EpochMs,
    pub receipt_issued_ms: EpochMs,
    pub receipt_expires_ms: EpochMs,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ConnectionFactsV1 {
    pub connection_id: Ident,
    pub provider_kind: ProviderKindV1,
    pub workspace_id: Ident,
    pub custody_domain: Ident,
    pub account: Ident,
    pub incarnation: Ident,
    pub credential_revision: Revision,
    pub authorization_revision: Revision,
    pub policy_revision: Revision,
    pub key_id: Ident,
    pub exchange: Option<Ident>,
    pub enabled: bool,
    pub fence: FenceStateV1,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum DataScopeSourceV1 {
    CallerText,
    ImmutableSource,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct DataScopeV1 {
    pub scope_id: Ident,
    pub source: DataScopeSourceV1,
    pub retention_policy: Ident,
    pub allow_caller_text: bool,
    pub content_digest: Option<Digest>,
}
