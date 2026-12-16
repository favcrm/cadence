//! Plan outcome, dispatch receipt, settlement, and verification DTOs.

use crate::connection_dispatch::canonical::{ParseError, parse_strict};
use crate::connection_dispatch::ledger::{CheckpointAckV1, LedgerHeadV1, LedgerRecordV1};
use crate::connection_dispatch::primitives::{
    AgentUid, Counter, Digest, Ident, ModelId, Revision, UsdMicros, UuidV1,
};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use super::{require_v, validation_error, *};

#[allow(clippy::large_enum_variant)]
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PlanOutcomeV1 {
    Prepared(PreparedDispatchV1),
    Duplicate(ExistingDispatchStatusV1),
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ExistingDispatchStatusV1 {
    pub dispatch_id: UuidV1,
    pub request_id: UuidV1,
    pub state: DispatchStateV1,
    pub commitment_digest: Digest,
    pub payload_digest: Digest,
    pub reserved_micros: UsdMicros,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum DispatchStateV1 {
    Committed,
    Done,
    Refused,
    Unknown,
    Overrun,
}

#[allow(clippy::struct_field_names)]
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct UsageV1 {
    pub input_tokens: Counter,
    pub output_tokens: Counter,
    pub reasoning_tokens: Counter,
    pub total_tokens: Counter,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ReceiptCostV1 {
    pub currency: CurrencyV1,
    pub reserved_micros: UsdMicros,
    pub actual_micros: Option<UsdMicros>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ReceiptErrorV1 {
    pub v: u32,
    pub code: ErrorCodeV1,
    pub message: String,
}

impl ReceiptErrorV1 {
    pub fn fixed(code: ErrorCodeV1) -> Self {
        Self {
            v: CONNECTION_CONTRACT_VERSION,
            code,
            message: code.message().to_string(),
        }
    }
    pub fn validate(&self) -> Result<(), DispatchError> {
        require_v(self.v)?;
        if self.message != self.code.message() {
            return Err(validation_error(ErrorCodeV1::InvalidRequest));
        }
        Ok(())
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct TextGeneratedV1 {
    pub kind: TextGeneratedKindV1,
    pub model: ModelId,
    pub text: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct SmtpAcceptedV1 {
    pub kind: SmtpAcceptedKindV1,
    pub accepted: bool,
    /// Exactly `server-acceptance-only`; no delivery claim exists.
    pub claim: SmtpAcceptanceClaimV1,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub enum SmtpAcceptanceClaimV1 {
    #[serde(rename = "server-acceptance-only")]
    ServerAcceptanceOnly,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct SmtpVerifiedV1 {
    pub kind: SmtpVerifiedKindV1,
    pub verified: bool,
    /// Exactly `authentication-only`; verification grants no send/spend.
    pub claim: SmtpVerificationClaimV1,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub enum SmtpVerificationClaimV1 {
    #[serde(rename = "authentication-only")]
    AuthenticationOnly,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct AgenticosReadPriceV1 {
    pub amount: String,
    pub currency: CurrencyV1,
    pub scale: u8,
}

fn valid_agenticos_read_price(price: &AgenticosReadPriceV1) -> bool {
    if price.currency != CurrencyV1::Usd || price.scale != 6 {
        return false;
    }
    let Some((whole, fraction)) = price.amount.split_once('.') else {
        return false;
    };
    !whole.is_empty()
        && whole.len() <= 10
        && whole.bytes().all(|byte| byte.is_ascii_digit())
        && (whole == "0" || !whole.starts_with('0'))
        && fraction.len() == 6
        && fraction.bytes().all(|byte| byte.is_ascii_digit())
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct AgenticosReadResultV1 {
    pub kind: AgenticosReadResultKindV1,
    pub slug: Ident,
    pub repeated: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub price: Option<AgenticosReadPriceV1>,
    pub result_json: String,
}

#[allow(clippy::large_enum_variant)]
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(untagged)]
pub enum ReceiptResultV1 {
    TextGenerated(TextGeneratedV1),
    SmtpAccepted(SmtpAcceptedV1),
    SmtpVerified(SmtpVerifiedV1),
    AgenticosRead(AgenticosReadResultV1),
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct DispatchReceiptV1 {
    pub v: u32,
    pub dispatch_id: UuidV1,
    pub request_id: UuidV1,
    pub payload_digest: Digest,
    pub commitment_digest: Digest,
    pub state: DispatchStateV1,
    pub result: Option<ReceiptResultV1>,
    pub error: Option<ReceiptErrorV1>,
    pub cost: ReceiptCostV1,
    pub usage: Option<UsageV1>,
}

impl DispatchReceiptV1 {
    /// Every nullable combination is pinned; an impossible receipt refuses.
    pub fn validate(&self) -> Result<(), DispatchError> {
        require_v(self.v)?;
        if let Some(error) = &self.error {
            error.validate()?;
        }
        let model_result = matches!(&self.result, Some(ReceiptResultV1::TextGenerated(result)) if {
            result.kind == TextGeneratedKindV1::TextGenerated
                && result.text.len() <= MAX_MODEL_TEXT_BYTES
        });
        match self.state {
            DispatchStateV1::Committed | DispatchStateV1::Unknown => {
                if self.result.is_some()
                    || self.error.is_some()
                    || self.usage.is_some()
                    || self.cost.actual_micros.is_some()
                {
                    return Err(validation_error(ErrorCodeV1::InvalidRequest));
                }
            }
            DispatchStateV1::Done => {
                if self.error.is_some() || self.cost.actual_micros.is_none() {
                    return Err(validation_error(ErrorCodeV1::InvalidRequest));
                }
                match &self.result {
                    Some(ReceiptResultV1::TextGenerated(_)) => {
                        if !model_result || self.usage.is_none() {
                            return Err(validation_error(ErrorCodeV1::InvalidRequest));
                        }
                    }
                    Some(ReceiptResultV1::SmtpAccepted(result)) => {
                        if !result.accepted || self.usage.is_some() {
                            return Err(validation_error(ErrorCodeV1::InvalidRequest));
                        }
                    }
                    Some(ReceiptResultV1::SmtpVerified(result)) => {
                        if !result.verified || self.usage.is_some() {
                            return Err(validation_error(ErrorCodeV1::InvalidRequest));
                        }
                    }
                    Some(ReceiptResultV1::AgenticosRead(result)) => {
                        if result.result_json.len() > MAX_AGENTICOS_READ_BYTES {
                            return Err(validation_error(ErrorCodeV1::PayloadTooLarge));
                        }
                        if self.usage.is_some()
                            || result.kind != AgenticosReadResultKindV1::AgenticosRead
                            || result.slug.as_str() != AGENTICOS_SEARCH_CONSOLE_SLUG
                            || result.result_json.is_empty()
                            || (!result.repeated && result.price.is_none())
                            || !result.price.as_ref().is_none_or(valid_agenticos_read_price)
                        {
                            return Err(validation_error(ErrorCodeV1::InvalidRequest));
                        }
                    }
                    None => return Err(validation_error(ErrorCodeV1::InvalidRequest)),
                }
            }
            DispatchStateV1::Refused => {
                if self.result.is_some() || self.usage.is_some() || self.error.is_none() {
                    return Err(validation_error(ErrorCodeV1::InvalidRequest));
                }
                if !self
                    .error
                    .as_ref()
                    .map(|e| e.code.is_settlement_refusal())
                    .unwrap_or(false)
                {
                    return Err(validation_error(ErrorCodeV1::InvalidRequest));
                }
            }
            DispatchStateV1::Overrun => {
                if self.result.is_some() || self.usage.is_none() {
                    return Err(validation_error(ErrorCodeV1::InvalidRequest));
                }
                match &self.error {
                    Some(error) if error.code == ErrorCodeV1::ReservationOverrun => {}
                    _ => return Err(validation_error(ErrorCodeV1::InvalidRequest)),
                }
                if self.cost.actual_micros.is_none() {
                    return Err(validation_error(ErrorCodeV1::InvalidRequest));
                }
            }
        }
        // Receipt metadata is bounded to 8 KiB; the model text or read payload may add 1 MiB.
        let mut metadata = self.clone();
        match metadata.result.as_mut() {
            Some(ReceiptResultV1::TextGenerated(result)) => result.text.clear(),
            Some(ReceiptResultV1::AgenticosRead(result)) => result.result_json.clear(),
            _ => {}
        }
        let bytes = serde_json::to_vec(&metadata)
            .map_err(|_| validation_error(ErrorCodeV1::PayloadTooLarge))?;
        if bytes.len() > MAX_RECEIPT_METADATA_BYTES {
            return Err(validation_error(ErrorCodeV1::PayloadTooLarge));
        }
        Ok(())
    }
}

pub fn validate_dispatch_receipt_v1(receipt: &DispatchReceiptV1) -> Result<(), DispatchError> {
    receipt.validate()
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum OutcomeKindV1 {
    Done,
    Refused,
    Unknown,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct TextOutcomeV1 {
    pub kind: TextGeneratedKindV1,
    pub model: ModelId,
    pub text: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct SmtpAcceptedOutcomeV1 {
    pub kind: SmtpAcceptedKindV1,
    pub accepted: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct SmtpVerifiedOutcomeV1 {
    pub kind: SmtpVerifiedKindV1,
    pub verified: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct AgenticosReadOutcomeV1 {
    pub kind: AgenticosReadResultKindV1,
    pub slug: Ident,
    pub repeated: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub price: Option<AgenticosReadPriceV1>,
    pub result_json: String,
}

#[allow(clippy::large_enum_variant)]
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(untagged)]
pub enum OutcomeResultV1 {
    TextGenerated(TextOutcomeV1),
    SmtpAccepted(SmtpAcceptedOutcomeV1),
    SmtpVerified(SmtpVerifiedOutcomeV1),
    AgenticosRead(AgenticosReadOutcomeV1),
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ValidatedOutcomeV1 {
    pub v: u32,
    pub kind: OutcomeKindV1,
    pub usage: Option<UsageV1>,
    pub result: Option<OutcomeResultV1>,
    pub refused_code: Option<ErrorCodeV1>,
}

impl ValidatedOutcomeV1 {
    pub fn validate(&self) -> Result<(), DispatchError> {
        require_v(self.v)?;
        match self.kind {
            OutcomeKindV1::Done => {
                if self.result.is_none() || self.refused_code.is_some() {
                    return Err(validation_error(ErrorCodeV1::InvalidRequest));
                }
                match self.result.as_ref() {
                    Some(OutcomeResultV1::TextGenerated(result)) => {
                        if self.usage.is_none()
                            || result.kind != TextGeneratedKindV1::TextGenerated
                            || result.text.len() > MAX_MODEL_TEXT_BYTES
                        {
                            return Err(validation_error(ErrorCodeV1::InvalidRequest));
                        }
                    }
                    Some(OutcomeResultV1::SmtpAccepted(result)) => {
                        if self.usage.is_some() || !result.accepted {
                            return Err(validation_error(ErrorCodeV1::InvalidRequest));
                        }
                    }
                    Some(OutcomeResultV1::SmtpVerified(result)) => {
                        if self.usage.is_some() || !result.verified {
                            return Err(validation_error(ErrorCodeV1::InvalidRequest));
                        }
                    }
                    Some(OutcomeResultV1::AgenticosRead(result)) => {
                        if result.result_json.len() > MAX_AGENTICOS_READ_BYTES {
                            return Err(validation_error(ErrorCodeV1::PayloadTooLarge));
                        }
                        if self.usage.is_some()
                            || result.kind != AgenticosReadResultKindV1::AgenticosRead
                            || result.slug.as_str() != AGENTICOS_SEARCH_CONSOLE_SLUG
                            || result.result_json.is_empty()
                            || (!result.repeated && result.price.is_none())
                            || !result.price.as_ref().is_none_or(valid_agenticos_read_price)
                        {
                            return Err(validation_error(ErrorCodeV1::InvalidRequest));
                        }
                    }
                    None => return Err(validation_error(ErrorCodeV1::InvalidRequest)),
                }
            }
            OutcomeKindV1::Refused => {
                if self.usage.is_some() || self.result.is_some() {
                    return Err(validation_error(ErrorCodeV1::InvalidRequest));
                }
                let Some(code) = self.refused_code else {
                    return Err(validation_error(ErrorCodeV1::InvalidRequest));
                };
                if !code.is_settlement_refusal() {
                    return Err(validation_error(ErrorCodeV1::InvalidRequest));
                }
            }
            OutcomeKindV1::Unknown => {
                if self.usage.is_some() || self.result.is_some() || self.refused_code.is_some() {
                    return Err(validation_error(ErrorCodeV1::InvalidRequest));
                }
            }
        }
        Ok(())
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct SettlementV1 {
    pub v: u32,
    pub receipt: DispatchReceiptV1,
    /// True when the settlement recorded an overrun and the adapter must fence.
    pub fence: bool,
}

// ---------------------------------------------------------------------------
// Human management DTOs (metadata only; no credential field exists here)
// ---------------------------------------------------------------------------

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum HumanVerbV1 {
    Enroll,
    Rotate,
    Verify,
}

/// Metadata-only guest intent. Actor, conversation, custody and request state
/// are derived by the trusted parent; no credential field is accepted.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct CredentialRequestArgsV1 {
    pub v: u32,
    pub provider: String,
    pub verb: HumanVerbV1,
    #[serde(default)]
    pub connection_id: Option<String>,
    #[serde(default)]
    pub scopes: Vec<String>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum CredentialRequestStateV1 {
    Pending,
    Submitting,
    Done,
    Cancelled,
    Expired,
    Unknown,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum CredentialRequestStatusV1 {
    PendingHuman,
    Recorded,
    Refused,
    Unknown,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct EnrollmentIntentV1 {
    pub workspace_id: Ident,
    pub custody_domain: Ident,
    pub custody_epoch: Revision,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct CredentialRequestV1 {
    pub v: u32,
    pub request_id: UuidV1,
    pub participant_uid: AgentUid,
    pub conversation_id: Ident,
    pub provider_kind: ProviderKindV1,
    pub connection_id: Option<Ident>,
    pub enrollment_intent: Option<EnrollmentIntentV1>,
    pub expected_credential_revision: Option<Revision>,
    pub expected_authorization_revision: Option<Revision>,
    pub expected_request_revision: Revision,
    pub custody_domain: Ident,
    pub custody_epoch: Revision,
    pub allowed_verb: HumanVerbV1,
    pub state: CredentialRequestStateV1,
    pub status: CredentialRequestStatusV1,
}

pub fn validate_credential_request_v1(request: &CredentialRequestV1) -> Result<(), DispatchError> {
    require_v(request.v)?;
    match (&request.connection_id, &request.enrollment_intent) {
        (Some(_), None) => {
            if request.expected_credential_revision.is_none()
                || request.expected_authorization_revision.is_none()
            {
                return Err(validation_error(ErrorCodeV1::InvalidRequest));
            }
            if request.allowed_verb == HumanVerbV1::Enroll {
                return Err(validation_error(ErrorCodeV1::InvalidRequest));
            }
        }
        (None, Some(intent)) => {
            if request.allowed_verb != HumanVerbV1::Enroll
                || request.expected_credential_revision.is_some()
                || request.expected_authorization_revision.is_some()
                || intent.custody_domain != request.custody_domain
                || intent.custody_epoch != request.custody_epoch
            {
                return Err(validation_error(ErrorCodeV1::InvalidRequest));
            }
        }
        _ => return Err(validation_error(ErrorCodeV1::InvalidRequest)),
    }
    Ok(())
}

/// `verifyV1`: exactly the five fields; no password/role/destination/adapter.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct VerifyConnectionV1 {
    pub v: u32,
    pub attempt_id: UuidV1,
    pub connection_id: Ident,
    pub expected_credential_revision: Revision,
    pub expected_authorization_revision: Revision,
    pub verification_request_id: UuidV1,
}

pub fn validate_verify_connection_v1(request: &VerifyConnectionV1) -> Result<(), DispatchError> {
    require_v(request.v)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum SessionMethodV1 {
    SnapshotV1,
    ModelQuoteV1,
    StageSendV1,
    InvokeV1,
    ResultV1,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct SessionCallV1 {
    pub v: u32,
    pub invocation_id: UuidV1,
    pub session_object_id: Ident,
    pub method: SessionMethodV1,
    pub input_digest: Digest,
    pub task_key: Ident,
}

pub fn validate_session_call_v1(call: &SessionCallV1) -> Result<(), DispatchError> {
    require_v(call.v)
}

/// A receipt's frozen identity vs the handle that produced it.
pub fn validate_receipt_against_commit(
    receipt: &DispatchReceiptV1,
    commit: &DispatchCommitV1,
) -> Result<(), DispatchError> {
    receipt.validate()?;
    if receipt.dispatch_id != commit.dispatch_id
        || receipt.request_id != commit.request_id
        || receipt.payload_digest != commit.payload_digest
        || receipt.commitment_digest != commit.commitment_digest
        || receipt.cost.reserved_micros != commit.reserved_micros
    {
        return Err(validation_error(ErrorCodeV1::LoadedStateMismatch));
    }
    Ok(())
}

/// Result of a definitive settlement, including overrun accounting.
pub fn settlement_actual_is_overrun(actual: UsdMicros, reserved: UsdMicros) -> bool {
    actual.get() > reserved.get()
}

/// Ledger record re-export so adapters can journal metadata-only changes.
pub fn ledger_record_matches_prefix(
    record: &LedgerRecordV1,
    head: &LedgerHeadV1,
) -> Result<(), DispatchError> {
    if record.sequence != head.sequence || record.digest != head.digest {
        return Err(validation_error(ErrorCodeV1::LedgerMismatch));
    }
    Ok(())
}

// ---------------------------------------------------------------------------
// Byte-bounded strict decoders (the exact v1 limits, applied before parsing)
// ---------------------------------------------------------------------------

/// Management JSON: 256 KiB.
pub fn parse_management_json<T: serde::de::DeserializeOwned>(
    bytes: &[u8],
) -> Result<T, ParseError> {
    parse_strict(bytes, MAX_MANAGEMENT_BYTES)
}

/// Credential submit: 96 KiB (the raw credential itself stays <= 65,536).
pub fn parse_credential_submit_json<T: serde::de::DeserializeOwned>(
    bytes: &[u8],
) -> Result<T, ParseError> {
    parse_strict(bytes, MAX_CREDENTIAL_SUBMIT_BYTES)
}

/// One whole operation: 1 MiB.
pub fn parse_operation_json<T: serde::de::DeserializeOwned>(bytes: &[u8]) -> Result<T, ParseError> {
    parse_strict(bytes, MAX_OPERATION_BYTES)
}

/// Snapshot / provider metadata: 256 KiB.
pub fn parse_snapshot_json<T: serde::de::DeserializeOwned>(bytes: &[u8]) -> Result<T, ParseError> {
    parse_strict(bytes, MAX_SNAPSHOT_BYTES)
}

/// Pure acknowledgement comparison for a durable commit row. Confers no
/// authority (see [`PreparedDispatchV1::checkpoint_matches`]).
pub fn checkpoint_matches_commit(
    commit: &DispatchCommitV1,
    acknowledgement: &CheckpointAckV1,
) -> Result<(), DispatchError> {
    acknowledgement
        .validate()
        .map_err(|_| validation_error(ErrorCodeV1::LedgerMismatch))?;
    // `ack.custody_domain` is the checkpoint plane (local|hosted), not the
    // Connection's data custody domain, so it is intentionally not compared
    // with `commit.custody_domain`.
    if acknowledgement.workspace_id != commit.workspace_id
        || acknowledgement.database_epoch != commit.database_epoch
        || acknowledgement.sequence != commit.ledger_sequence
        || acknowledgement.digest != commit.ledger_digest
    {
        return Err(validation_error(ErrorCodeV1::LedgerMismatch));
    }
    Ok(())
}
