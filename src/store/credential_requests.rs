//! CAD-1085: metadata-only credential requests and their one-use human
//! entry attempts.
//!
//! A request is the durable *intent* to let a human enroll, rotate or
//! verify one Connection credential through the trusted entry page. It
//! holds identifiers, the selected protected context (workspace, custody
//! domain/epoch, qualified-runtime digest), the opaque target account for a
//! fresh enrollment and fixed status words — never a credential, a
//! fragment, a low-entropy digest, a username or transport setting. Those
//! last values live only in the isolated form and cross exactly one submit
//! call into the daemon's provider mutation, which screens them with the
//! secret before anything is persisted (r3 I2).
//!
//! A form nonce is a 256-bit random value the entry page receives once.
//! Only its SHA-256 digest is persisted, bound to the live authenticated
//! owner session, the request revision, provider/verb/Connection, the
//! expected credential/authorization revisions and the current protected
//! context digest. It lives for [`NONCE_TTL_MS`] and is claimed at most
//! once — atomically, before the daemon forwards anything — so a replayed
//! submit, a second tab or a lost acknowledgement can never execute the
//! mutation twice.
//!
//! The tables are additive (`IF NOT EXISTS`, one forward migration) and do
//! not touch `platform_credentials`, `connection_metadata` or the immutable
//! ciphertext rows.

use super::{Store, StoreConn};
use crate::error::{Error, Result};
use rusqlite::params;
use serde_json::{json, Value};

mod attempts;

/// The additive schema for native credential requests. The owning daemon
/// migration executes this batch once, folded together with the connection
/// dispatch schema; every statement is idempotent so a half-applied forward
/// migration converges on reopen.
pub(crate) const SCHEMA: &str = "\
CREATE TABLE IF NOT EXISTS credential_requests(
 request_id TEXT PRIMARY KEY,
 request_revision INTEGER NOT NULL CHECK(request_revision>0),
 provider TEXT NOT NULL CHECK(length(provider) BETWEEN 1 AND 128),
 verb TEXT NOT NULL CHECK(verb IN ('enroll','rotate','verify')),
 connection_id TEXT,
 target_id TEXT NOT NULL CHECK(length(target_id) BETWEEN 1 AND 128),
 enrollment_shape TEXT CHECK(enrollment_shape IS NULL OR enrollment_shape IN ('token','smtp','native-model-api-key','native-model-devin-credentials')),
 scopes TEXT NOT NULL DEFAULT '[]',
 expected_credential_revision INTEGER CHECK(expected_credential_revision IS NULL OR expected_credential_revision>0),
 expected_authorization_revision INTEGER CHECK(expected_authorization_revision IS NULL OR expected_authorization_revision>0),
 custody_domain TEXT NOT NULL CHECK(length(custody_domain) BETWEEN 1 AND 64),
 custody_epoch INTEGER NOT NULL CHECK(custody_epoch>0),
 context_digest TEXT NOT NULL CHECK(length(context_digest) BETWEEN 16 AND 128),
 requester_kind TEXT NOT NULL CHECK(requester_kind IN ('operator_cli','operator_ui','agent')),
 requester_participant TEXT,
 conversation_id TEXT,
 target_agent_uid TEXT,
 state TEXT NOT NULL CHECK(state IN ('pending','submitting','done','cancelled','expired','unknown')),
 status TEXT NOT NULL,
 result_code TEXT,
 result_connection_id TEXT,
 verification_request_id TEXT,
 created_at_ms INTEGER NOT NULL,
 updated_at_ms INTEGER NOT NULL,
 expires_at_ms INTEGER NOT NULL,
 CHECK(
  (verb='enroll' AND connection_id IS NULL) OR
  (verb IN ('rotate','verify') AND (connection_id IS NOT NULL OR
    enrollment_shape IN ('native-model-api-key','native-model-devin-credentials')))
 ));
CREATE UNIQUE INDEX IF NOT EXISTS credential_requests_verify
 ON credential_requests(verification_request_id) WHERE verification_request_id IS NOT NULL;
CREATE INDEX IF NOT EXISTS credential_requests_conversation
 ON credential_requests(conversation_id, created_at_ms);
CREATE INDEX IF NOT EXISTS credential_requests_agent
 ON credential_requests(target_agent_uid, created_at_ms);
CREATE TABLE IF NOT EXISTS credential_request_nonces(
 nonce_digest TEXT PRIMARY KEY,
 request_id TEXT NOT NULL,
 attempt_id TEXT NOT NULL UNIQUE,
 session_binding TEXT NOT NULL,
 request_revision INTEGER NOT NULL,
 provider TEXT NOT NULL,
 verb TEXT NOT NULL,
 connection_id TEXT,
 target_id TEXT NOT NULL,
 expected_credential_revision INTEGER,
 expected_authorization_revision INTEGER,
 custody_epoch INTEGER NOT NULL,
 context_digest TEXT NOT NULL,
 issued_at_ms INTEGER NOT NULL,
 expires_at_ms INTEGER NOT NULL,
 claimed_at_ms INTEGER);
CREATE INDEX IF NOT EXISTS credential_request_nonces_request
 ON credential_request_nonces(request_id, claimed_at_ms);
CREATE TABLE IF NOT EXISTS credential_request_attempts(
 attempt_id TEXT PRIMARY KEY,
 request_id TEXT NOT NULL,
 nonce_digest TEXT NOT NULL UNIQUE,
 session_binding TEXT NOT NULL,
 verb TEXT NOT NULL,
 state TEXT NOT NULL CHECK(state IN ('claimed','applied','refused','unknown')),
 result_code TEXT,
 claimed_at_ms INTEGER NOT NULL,
 finished_at_ms INTEGER);
CREATE INDEX IF NOT EXISTS credential_request_attempts_request
 ON credential_request_attempts(request_id, claimed_at_ms);
CREATE TRIGGER IF NOT EXISTS credential_requests_no_delete
 BEFORE DELETE ON credential_requests
 BEGIN SELECT RAISE(ABORT,'credential request history is retained'); END;
CREATE TRIGGER IF NOT EXISTS credential_request_nonce_once
 BEFORE UPDATE OF claimed_at_ms ON credential_request_nonces
 WHEN OLD.claimed_at_ms IS NOT NULL AND NEW.claimed_at_ms IS NOT OLD.claimed_at_ms
 BEGIN SELECT RAISE(ABORT,'form nonce already claimed'); END;
CREATE TRIGGER IF NOT EXISTS credential_request_attempts_no_delete
 BEFORE DELETE ON credential_request_attempts
 BEGIN SELECT RAISE(ABORT,'credential attempt history is retained'); END;
CREATE TABLE IF NOT EXISTS protected_management_attempts(
 nonce_digest TEXT PRIMARY KEY,
 attempt_id TEXT NOT NULL UNIQUE,
 action TEXT NOT NULL CHECK(length(action) BETWEEN 1 AND 64),
 params_digest TEXT NOT NULL CHECK(length(params_digest) BETWEEN 16 AND 128),
 session_binding TEXT NOT NULL,
 custody_epoch INTEGER NOT NULL CHECK(custody_epoch>0),
 issued_at_ms INTEGER NOT NULL,
 expires_at_ms INTEGER NOT NULL,
 claimed_at_ms INTEGER,
 state TEXT NOT NULL CHECK(state IN('issued','claimed','applied','refused','unknown')),
 result_code TEXT,
 finished_at_ms INTEGER);
CREATE INDEX IF NOT EXISTS protected_management_attempts_session
 ON protected_management_attempts(session_binding,issued_at_ms);
CREATE TRIGGER IF NOT EXISTS protected_management_nonce_once
 BEFORE UPDATE OF claimed_at_ms ON protected_management_attempts
 WHEN OLD.claimed_at_ms IS NOT NULL AND NEW.claimed_at_ms IS NOT OLD.claimed_at_ms
 BEGIN SELECT RAISE(ABORT,'management nonce already claimed'); END;
CREATE TRIGGER IF NOT EXISTS protected_management_attempts_no_delete
 BEFORE DELETE ON protected_management_attempts
 BEGIN SELECT RAISE(ABORT,'management attempt history is retained'); END;
";

/// How long a request may wait for its human before it expires.
/// How long an open credential request lives before expiring.
#[doc(hidden)]
pub const REQUEST_TTL_MS: i64 = 30 * 60 * 1000;

/// How long one issued form nonce stays usable.
#[doc(hidden)]
pub const NONCE_TTL_MS: i64 = 60 * 1000;

/// The largest credential the trusted form may submit.
#[doc(hidden)]
pub const MAX_SECRET_BYTES: usize = 65_536;

/// Fixed state words (r3 §F3).
#[doc(hidden)]
pub const STATE_PENDING: &str = "pending";
#[doc(hidden)]
pub const STATE_SUBMITTING: &str = "submitting";
#[doc(hidden)]
pub const STATE_DONE: &str = "done";
#[doc(hidden)]
pub const STATE_CANCELLED: &str = "cancelled";
#[doc(hidden)]
pub const STATE_EXPIRED: &str = "expired";
#[doc(hidden)]
pub const STATE_UNKNOWN: &str = "unknown";

/// Fixed status words the entry page and chat card speak.
#[doc(hidden)]
pub const STATUS_AWAITING_HUMAN: &str = "awaiting_human";
#[doc(hidden)]
pub const STATUS_SUBMITTING: &str = "submitting";
#[doc(hidden)]
pub const STATUS_SAVED: &str = "saved";
#[doc(hidden)]
pub const STATUS_VERIFIED: &str = "verified";
#[doc(hidden)]
pub const STATUS_REFUSED: &str = "refused";
#[doc(hidden)]
pub const STATUS_CANCELLED: &str = "cancelled";
#[doc(hidden)]
pub const STATUS_EXPIRED: &str = "expired";
#[doc(hidden)]
pub const STATUS_UNKNOWN: &str = "unknown";

/// The fixed human verb a request allows.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[doc(hidden)]
pub enum CredentialVerb {
    Enroll,
    Rotate,
    Verify,
}

impl CredentialVerb {
    #[doc(hidden)]
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Enroll => "enroll",
            Self::Rotate => "rotate",
            Self::Verify => "verify",
        }
    }
    #[doc(hidden)]
    pub fn parse(value: &str) -> Result<Self> {
        match value {
            "enroll" => Ok(Self::Enroll),
            "rotate" => Ok(Self::Rotate),
            "verify" => Ok(Self::Verify),
            _ => Err(Error::invalid(
                "invalid_request",
                "unknown credential request verb",
            )),
        }
    }
}

/// A fresh request. Every field is an identifier or the protected context
/// digest; no credential or human-entered metadata appears here.
#[derive(Clone, Debug)]
#[doc(hidden)]
pub struct NewCredentialRequest {
    pub provider: String,
    pub verb: CredentialVerb,
    pub connection_id: Option<String>,
    pub shape: Option<String>,
    pub scopes: Vec<String>,
    pub expected_credential_revision: Option<i64>,
    pub expected_authorization_revision: Option<i64>,
    pub requester_kind: String,
    pub requester_participant: Option<String>,
    pub conversation_id: Option<String>,
    pub target_agent_uid: Option<String>,
    pub custody_domain: String,
    pub custody_epoch: i64,
    pub context_digest: String,
    /// A server-resolved opaque target for a source that is not a business
    /// Connection (the native-model broker's own source id). Never browser
    /// text and never a credential.
    pub target_id_override: Option<String>,
}

/// One durable request row, metadata only.
#[derive(Clone, Debug, PartialEq)]
#[doc(hidden)]
pub struct CredentialRequest {
    pub request_id: String,
    pub request_revision: i64,
    pub provider: String,
    pub verb: String,
    pub connection_id: Option<String>,
    /// Opaque target account for a fresh enrollment; the connection id for
    /// rotate/verify. The human-facing alias is derived from it.
    pub target_id: String,
    pub shape: Option<String>,
    pub scopes: Vec<String>,
    pub expected_credential_revision: Option<i64>,
    pub expected_authorization_revision: Option<i64>,
    pub custody_domain: String,
    pub custody_epoch: i64,
    pub context_digest: String,
    pub requester_kind: String,
    pub requester_participant: Option<String>,
    pub conversation_id: Option<String>,
    pub target_agent_uid: Option<String>,
    pub state: String,
    pub status: String,
    pub result_code: Option<String>,
    pub result_connection_id: Option<String>,
    pub verification_request_id: Option<String>,
    pub created_at_ms: i64,
    pub updated_at_ms: i64,
    pub expires_at_ms: i64,
}

impl CredentialRequest {
    /// The effective state for display: an expired pending request reads
    /// `expired` without a write. Nothing here grants authority.
    pub(crate) fn effective_state(&self, now_ms: i64) -> &str {
        if self.state == STATE_PENDING && now_ms >= self.expires_at_ms {
            STATE_EXPIRED
        } else {
            self.state.as_str()
        }
    }
    /// The human-facing account alias for a target. The opaque id itself is
    /// the only durable form.
    pub(crate) fn display_alias(&self) -> String {
        match self.verb.as_str() {
            "enroll" => format!("new {}", self.provider),
            _ => self.target_id.clone(),
        }
    }
    /// Metadata-only wire shape. Never carries a credential, digest, entry
    /// session binding or pre-submit transport/username value.
    #[doc(hidden)]
    pub fn to_json(&self, now_ms: i64) -> Value {
        let state = self.effective_state(now_ms);
        let status = if state == STATE_EXPIRED && self.state == STATE_PENDING {
            STATUS_EXPIRED
        } else {
            self.status.as_str()
        };
        json!({
            "request_id": self.request_id,
            "request_revision": self.request_revision,
            "provider": self.provider,
            "verb": self.verb,
            "connection_id": self.connection_id.as_deref().or(self.result_connection_id.as_deref()),
            "target_id": self.target_id,
            "display_alias": self.display_alias(),
            "shape": self.shape,
            "scopes": self.scopes,
            "expected_credential_revision": self.expected_credential_revision,
            "expected_authorization_revision": self.expected_authorization_revision,
            "custody_domain": self.custody_domain,
            "custody_epoch": self.custody_epoch,
            "context_digest": self.context_digest,
            "requester_kind": self.requester_kind,
            "requester_participant": self.requester_participant,
            "conversation_id": self.conversation_id,
            "target_agent_uid": self.target_agent_uid,
            "state": state,
            "status": status,
            "result_code": self.result_code,
            "verification_request_id": self.verification_request_id,
            "created_at_ms": self.created_at_ms,
            "updated_at_ms": self.updated_at_ms,
            "expires_at_ms": self.expires_at_ms,
            "entry_path": format!("/connections/enroll/{}", self.request_id),
        })
    }
}

/// A claimed attempt: the exact request it was claimed for. The daemon
/// turns this into the private `VerifiedHumanAttemptV1`; it is never
/// serialized.
#[derive(Clone, Debug)]
#[doc(hidden)]
pub struct ClaimedCredentialAttempt {
    pub request: CredentialRequest,
    pub attempt_id: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[doc(hidden)]
pub enum AttemptOutcome {
    Applied,
    Refused,
    Unknown,
}

fn identifier(value: &str, what: &str) -> Result<String> {
    crate::proto::identifier(value, what)
}

fn parse_scopes(raw: &str) -> Vec<String> {
    serde_json::from_str::<Vec<String>>(raw).unwrap_or_default()
}

pub(super) fn now_i64(value: i64) -> Result<i64> {
    if value <= 0 {
        return Err(Error::internal("credential request clock is unavailable"));
    }
    Ok(value)
}

fn request_row(row: &rusqlite::Row<'_>) -> rusqlite::Result<CredentialRequest> {
    let scopes: String = row.get("scopes")?;
    Ok(CredentialRequest {
        request_id: row.get("request_id")?,
        request_revision: row.get("request_revision")?,
        provider: row.get("provider")?,
        verb: row.get("verb")?,
        connection_id: row.get("connection_id")?,
        target_id: row.get("target_id")?,
        shape: row.get("enrollment_shape")?,
        scopes: parse_scopes(&scopes),
        expected_credential_revision: row.get("expected_credential_revision")?,
        expected_authorization_revision: row.get("expected_authorization_revision")?,
        custody_domain: row.get("custody_domain")?,
        custody_epoch: row.get("custody_epoch")?,
        context_digest: row.get("context_digest")?,
        requester_kind: row.get("requester_kind")?,
        requester_participant: row.get("requester_participant")?,
        conversation_id: row.get("conversation_id")?,
        target_agent_uid: row.get("target_agent_uid")?,
        state: row.get("state")?,
        status: row.get("status")?,
        result_code: row.get("result_code")?,
        result_connection_id: row.get("result_connection_id")?,
        verification_request_id: row.get("verification_request_id")?,
        created_at_ms: row.get("created_at_ms")?,
        updated_at_ms: row.get("updated_at_ms")?,
        expires_at_ms: row.get("expires_at_ms")?,
    })
}

pub(super) fn load_request(tx: &impl StoreConn, id: &str) -> Result<Option<CredentialRequest>> {
    tx.query_opt(
        "SELECT * FROM credential_requests WHERE request_id=?",
        [id],
        request_row,
    )
    .map_err(Error::from)
}

fn current_credential_revision(tx: &impl StoreConn, connection_id: &str) -> Result<Option<i64>> {
    tx.query_opt(
        "SELECT credential_revision FROM platform_credentials WHERE connection_id=?",
        [connection_id],
        |row| row.get::<_, i64>(0),
    )
    .map_err(Error::from)
}

/// Re-check the exact live target the request was bound to. Native model
/// sources and business Connections are distinct authorities; neither can
/// substitute for the other's credential revision.
pub(super) fn current_revision_matches(
    request: &CredentialRequest,
    tx: &impl StoreConn,
) -> Result<bool> {
    if !provider_shape_allowed(&request.provider, request.shape.as_deref())
        || (request.provider == "agenticos" && request.verb == CredentialVerb::Verify.as_str())
    {
        return Ok(false);
    }
    let Some(expected) = request.expected_credential_revision else {
        return Ok(!is_native_model_shape(request.shape.as_deref())
            || request.verb == CredentialVerb::Enroll.as_str());
    };
    if is_native_model_shape(request.shape.as_deref()) {
        return super::native_model_turn::rotation_source_matches_in(
            tx,
            &request.target_id,
            &request.provider,
            expected,
        );
    }
    let Some(connection_id) = request.connection_id.as_deref() else {
        return Ok(false);
    };
    Ok(current_credential_revision(tx, connection_id)? == Some(expected))
}

/// The exact isolated-form shapes that belong to the native-model source, not
/// a business Connection. They route to the model broker and never create a
/// Connection/vault row.
#[doc(hidden)]
pub const NATIVE_MODEL_SHAPES: &[&str] =
    &["native-model-api-key", "native-model-devin-credentials"];

#[doc(hidden)]
pub fn is_native_model_shape(shape: Option<&str>) -> bool {
    shape.is_some_and(|shape| NATIVE_MODEL_SHAPES.contains(&shape))
}

#[doc(hidden)]
pub fn provider_shape_allowed(provider: &str, shape: Option<&str>) -> bool {
    match (provider, shape) {
        ("agenticos", Some("native-model-api-key")) => true,
        ("agenticos", _) => false,
        ("devin", shape) if is_native_model_shape(shape) => true,
        (_, shape) if is_native_model_shape(shape) => false,
        ("agenticos-provider", Some("token") | None) => true,
        ("agenticos-provider", _) => false,
        _ => true,
    }
}

fn validate_new(new: &NewCredentialRequest) -> Result<()> {
    if new.requester_kind != "operator_cli"
        && new.requester_kind != "operator_ui"
        && new.requester_kind != "agent"
    {
        return Err(Error::invalid(
            "invalid_request",
            "unknown credential requester",
        ));
    }
    if !provider_shape_allowed(&new.provider, new.shape.as_deref())
        || (new.provider == "agenticos" && new.verb == CredentialVerb::Verify)
    {
        return Err(Error::invalid(
            "invalid_request",
            "this provider does not enroll that shape",
        ));
    }
    if new.provider == crate::store::platform_contract::AGENTICOS_PROVIDER_PLATFORM
        && new.verb == CredentialVerb::Verify
    {
        return Err(Error::invalid(
            "unsupported_verification",
            "this provider has no reviewed verification adapter",
        ));
    }
    if new.provider == crate::store::platform_contract::AGENTICOS_PROVIDER_PLATFORM
        && !new.scopes.is_empty()
        && (new.scopes.len() != 1
            || new.scopes[0] != crate::store::platform_contract::SCOPE_DEDICATED_READ)
    {
        return Err(Error::invalid(
            "invalid_request",
            "agenticos-provider credentials require the provider.read.dedicated scope",
        ));
    }
    let native_shape = is_native_model_shape(new.shape.as_deref());
    if native_shape {
        // A native model source is not a business Connection.
        if new.connection_id.is_some() || !new.scopes.is_empty() {
            return Err(Error::invalid(
                "invalid_request",
                "the native model source takes no connection or scope",
            ));
        }
        if new.verb != CredentialVerb::Enroll {
            match new.target_id_override.as_deref() {
                Some(source) => {
                    identifier(source, "Source")?;
                }
                None => {
                    return Err(Error::invalid(
                        "invalid_request",
                        "the native model source is required",
                    ));
                }
            }
        }
    } else {
        match new.verb {
            CredentialVerb::Enroll => {
                if new.connection_id.is_some() {
                    return Err(Error::invalid(
                        "invalid_request",
                        "an enrollment request names no existing connection",
                    ));
                }
            }
            CredentialVerb::Rotate | CredentialVerb::Verify => {
                let id = new.connection_id.as_deref().ok_or_else(|| {
                    Error::invalid("invalid_request", "this request needs a connection")
                })?;
                identifier(id, "Connection")?;
            }
        }
        if new.verb == CredentialVerb::Verify
            && !matches!(new.shape.as_deref(), None | Some("smtp"))
        {
            return Err(Error::invalid(
                "unsupported_verification",
                "this provider has no reviewed verification adapter",
            ));
        }
        if new.verb == CredentialVerb::Enroll && new.shape.is_none() {
            return Err(Error::invalid(
                "invalid_request",
                "an enrollment request needs its shape",
            ));
        }
        if let Some(shape) = new.shape.as_deref() {
            if !matches!(shape, "token" | "smtp") {
                return Err(Error::invalid(
                    "invalid_request",
                    "unknown enrollment shape",
                ));
            }
        }
    }
    if new.verb != CredentialVerb::Enroll && new.expected_credential_revision.is_none() {
        return Err(Error::invalid(
            "invalid_request",
            "this request needs the current credential revision",
        ));
    }
    if let Some(revision) = new.expected_credential_revision {
        if revision <= 0 {
            return Err(Error::invalid(
                "invalid_request",
                "invalid credential revision",
            ));
        }
    }
    if let Some(revision) = new.expected_authorization_revision {
        if revision <= 0 {
            return Err(Error::invalid(
                "invalid_request",
                "invalid authorization revision",
            ));
        }
    }
    if new.scopes.len() > 32 {
        return Err(Error::invalid("invalid_request", "too many scopes"));
    }
    for scope in &new.scopes {
        super::scope_name(scope)?;
    }
    if new.custody_epoch <= 0 {
        return Err(Error::invalid(
            "request_not_ready",
            "protected custody has no live epoch",
        ));
    }
    if new.context_digest.len() < 16 || new.context_digest.len() > 128 {
        return Err(Error::invalid(
            "request_not_ready",
            "the protected entry context is unavailable",
        ));
    }
    if let Some(uid) = new.requester_participant.as_deref() {
        if !uid.starts_with("agt-") || uid.len() > 128 {
            return Err(Error::invalid(
                "invalid_request",
                "agent participant identity is invalid",
            ));
        }
    }
    Ok(())
}

impl Store {
    /// Create one metadata-only request. The caller has already resolved
    /// the live protected context through the parent runtime owner; this
    /// store never invents an epoch or falls back to metadata.
    #[doc(hidden)]
    pub fn create_credential_request(
        &self,
        new: NewCredentialRequest,
        now_ms: i64,
    ) -> Result<CredentialRequest> {
        let now_ms = now_i64(now_ms)?;
        validate_new(&new)?;
        let provider =
            crate::store::platform_contract::provider_identifier(&new.provider, "Provider")?;
        let request_id = uuid::Uuid::new_v4().to_string();
        // A fresh enrollment's account handle is opaque and server-chosen;
        // no operator/machine text (which might equal the password) is
        // persisted before the secret is screened with it.
        let target_id = match new.target_id_override.clone() {
            Some(target) => target,
            None => match new.connection_id.as_deref() {
                Some(connection_id) => connection_id.to_string(),
                None => format!("acct-{}", uuid::Uuid::new_v4().simple()),
            },
        };
        let scopes = serde_json::to_string(&new.scopes).unwrap_or_else(|_| "[]".to_string());
        let verification_request_id = if new.verb == CredentialVerb::Verify {
            Some(request_id.clone())
        } else {
            None
        };
        self.write_tx(move |tx| {
            tx.execute(
                "INSERT INTO credential_requests(
                   request_id, request_revision, provider, verb, connection_id, target_id,
                   enrollment_shape, scopes, expected_credential_revision,
                   expected_authorization_revision, custody_domain, custody_epoch,
                   context_digest, requester_kind, requester_participant, conversation_id,
                   target_agent_uid, state, status, result_code, verification_request_id,
                   created_at_ms, updated_at_ms, expires_at_ms)
                 VALUES(?1,1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,?12,?13,?14,?15,?16,
                   'pending',?17,NULL,?18,?19,?19,?20)",
                params![
                    request_id,
                    provider,
                    new.verb.as_str(),
                    new.connection_id,
                    target_id,
                    new.shape,
                    scopes,
                    new.expected_credential_revision,
                    new.expected_authorization_revision,
                    new.custody_domain,
                    new.custody_epoch,
                    new.context_digest,
                    new.requester_kind,
                    new.requester_participant,
                    new.conversation_id,
                    new.target_agent_uid,
                    STATUS_AWAITING_HUMAN,
                    verification_request_id,
                    now_ms,
                    now_ms + REQUEST_TTL_MS,
                ],
            )?;
            load_request(tx, &request_id)?
                .ok_or_else(|| Error::internal("credential request did not persist"))
        })
    }

    /// One request, metadata only.
    #[doc(hidden)]
    pub fn credential_request(&self, request_id: &str) -> Result<Option<CredentialRequest>> {
        let conn = self.conn();
        load_request(&*conn, request_id)
    }

    /// Requests asked from one conversation, newest first.
    #[doc(hidden)]
    pub fn credential_requests_for_conversation(
        &self,
        conversation_id: &str,
        limit: i64,
    ) -> Result<Vec<CredentialRequest>> {
        let limit = limit.clamp(1, 50);
        let conn = self.conn();
        conn.query_vec(
            "SELECT * FROM credential_requests WHERE conversation_id=? \
             ORDER BY created_at_ms DESC, request_id LIMIT ?",
            params![conversation_id, limit],
            request_row,
        )
        .map_err(Error::from)
    }

    /// The most recent requests, metadata only.
    #[doc(hidden)]
    pub fn recent_credential_requests(&self, limit: i64) -> Result<Vec<CredentialRequest>> {
        let limit = limit.clamp(1, 50);
        let conn = self.conn();
        conn.query_vec(
            "SELECT * FROM credential_requests ORDER BY created_at_ms DESC, request_id LIMIT ?",
            params![limit],
            request_row,
        )
        .map_err(Error::from)
    }

    /// Mint one form nonce for this live authenticated owner session. The
    /// raw 256-bit value is returned exactly once; only its digest is
    /// stored. Any earlier unclaimed nonce for the same request/session is
    /// invalidated so only the newest form can submit.
    #[doc(hidden)]
    pub fn issue_credential_nonce(
        &self,
        request_id: &str,
        session_binding: &str,
        custody_epoch: i64,
        context_digest: &str,
        now_ms: i64,
    ) -> Result<(String, CredentialRequest)> {
        let now_ms = now_i64(now_ms)?;
        if session_binding.is_empty() || session_binding.len() > 128 {
            return Err(Error::invalid(
                "entry_session_required",
                "entry session is unavailable",
            ));
        }
        let mut nonce_bytes = [0u8; 32];
        getrandom::fill(&mut nonce_bytes)
            .map_err(|_| Error::internal("entropy for a form nonce is unavailable"))?;
        let nonce: String = nonce_bytes.iter().map(|b| format!("{b:02x}")).collect();
        let digest = crate::operator_auth::digest(&nonce);
        let attempt_id = uuid::Uuid::new_v4().to_string();
        let request_id = request_id.to_owned();
        let session_binding = session_binding.to_owned();
        let context_digest = context_digest.to_owned();
        let (nonce, request) = self.write_tx(move |tx| {
            let request = load_request(tx, &request_id)?.ok_or_else(|| {
                Error::invalid("request_changed", "credential request is unavailable")
            })?;
            if request.effective_state(now_ms) != STATE_PENDING {
                return Err(Error::invalid(
                    "request_changed",
                    "credential request is not awaiting a human",
                ));
            }
            if request.custody_epoch != custody_epoch || request.context_digest != context_digest {
                return Err(Error::invalid(
                    "request_changed",
                    "the protected context changed; start a new request",
                ));
            }
            if !current_revision_matches(&request, tx)? {
                return Err(Error::invalid(
                    "request_changed",
                    "the connection changed; start a new request",
                ));
            }
            // A reload supersedes the earlier form: expire it so a late
            // submit is `nonce_expired`, not mistaken for a used form.
            tx.execute(
                "UPDATE credential_request_nonces SET expires_at_ms=?1 \
                 WHERE request_id=?2 AND session_binding=?3 AND claimed_at_ms IS NULL",
                params![now_ms, request.request_id, session_binding],
            )?;
            tx.execute(
                "INSERT INTO credential_request_nonces(
                   nonce_digest, request_id, attempt_id, session_binding, request_revision,
                   provider, verb, connection_id, target_id, expected_credential_revision,
                   expected_authorization_revision, custody_epoch, context_digest,
                   issued_at_ms, expires_at_ms, claimed_at_ms)
                 VALUES(?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,?12,?13,?14,?15,NULL)",
                params![
                    digest,
                    request.request_id,
                    attempt_id,
                    session_binding,
                    request.request_revision,
                    request.provider,
                    request.verb,
                    request.connection_id,
                    request.target_id,
                    request.expected_credential_revision,
                    request.expected_authorization_revision,
                    request.custody_epoch,
                    request.context_digest,
                    now_ms,
                    now_ms + NONCE_TTL_MS,
                ],
            )?;
            Ok((nonce, request))
        })?;
        Ok((nonce, request))
    }
}

/// One durable protected-management attempt. Metadata only.
#[derive(Clone, Debug)]
#[doc(hidden)]
pub struct ManagementAttempt {
    pub attempt_id: String,
    pub action: String,
    pub state: String,
    pub result_code: Option<String>,
    pub expires_at_ms: i64,
}

pub(super) fn identifier_shape(value: &str) -> bool {
    !value.is_empty() && value.len() <= 64 && value.bytes().all(|b| (0x21..=0x7e).contains(&b))
}

#[cfg(test)]
mod agenticos_provider_tests {
    use super::*;

    fn base_new() -> NewCredentialRequest {
        NewCredentialRequest {
            provider: "agenticos-provider".to_string(),
            verb: CredentialVerb::Enroll,
            connection_id: None,
            shape: Some("token".to_string()),
            scopes: vec!["provider.read.dedicated".to_string()],
            expected_credential_revision: None,
            expected_authorization_revision: None,
            requester_kind: "operator_ui".to_string(),
            requester_participant: None,
            conversation_id: None,
            target_agent_uid: None,
            custody_domain: "local".to_string(),
            custody_epoch: 1,
            context_digest: "sha256:0000000000000000".to_string(),
            target_id_override: None,
        }
    }

    #[test]
    fn agenticos_provider_shape_scope_and_verify_rules() {
        assert!(provider_shape_allowed("agenticos-provider", Some("token")));
        assert!(provider_shape_allowed("agenticos-provider", None));
        assert!(!provider_shape_allowed("agenticos-provider", Some("smtp")));
        assert!(!provider_shape_allowed(
            "agenticos-provider",
            Some("native-model-api-key")
        ));

        validate_new(&base_new()).expect("dedicated token enroll validates");

        let mut empty_scopes = base_new();
        empty_scopes.scopes.clear();
        validate_new(&empty_scopes).expect("empty scopes defaults later");

        let mut bad_scope = base_new();
        bad_scope.scopes = vec!["provider.read".to_string()];
        assert_eq!(
            validate_new(&bad_scope).unwrap_err().code(),
            Some("invalid_request")
        );

        let mut bad_shape = base_new();
        bad_shape.shape = Some("smtp".to_string());
        assert_eq!(
            validate_new(&bad_shape).unwrap_err().code(),
            Some("invalid_request")
        );

        let mut verify = base_new();
        verify.verb = CredentialVerb::Verify;
        verify.connection_id = Some("conn-1".to_string());
        verify.expected_credential_revision = Some(1);
        assert_eq!(
            validate_new(&verify).unwrap_err().code(),
            Some("unsupported_verification")
        );
    }
}
