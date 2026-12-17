use rusqlite::params;
use serde_json::{json, Value};
use sha2::{Digest, Sha256};

use crate::error::{Error, Result};
use crate::store::{StoreConn, WriteTxn};

pub(crate) const SCHEMA: &str = "
CREATE TABLE IF NOT EXISTS cloud_agents(
    id TEXT PRIMARY KEY,
    alias TEXT NOT NULL UNIQUE,
    organization_id TEXT NOT NULL,
    org_slug TEXT NOT NULL,
    endpoint TEXT NOT NULL,
    remote_agent_id TEXT NOT NULL,
    runtime TEXT NOT NULL,
    model TEXT,
    capabilities TEXT NOT NULL,
    provider_session_id TEXT,
    provenance TEXT,
    recipient_uid TEXT NOT NULL,
    consent_scope TEXT NOT NULL,
    state TEXT NOT NULL,
    created REAL NOT NULL,
    updated REAL NOT NULL,
    UNIQUE(endpoint, organization_id, remote_agent_id));
CREATE TABLE IF NOT EXISTS cloud_agent_sources(
    cloud_agent_id TEXT NOT NULL,
    source_kind TEXT NOT NULL,
    source_uid TEXT NOT NULL,
    registration_epoch INTEGER NOT NULL,
    owner_issuer TEXT NOT NULL,
    owner_subject TEXT NOT NULL,
    label TEXT NOT NULL,
    scope TEXT NOT NULL,
    granted_by TEXT NOT NULL,
    granted_at REAL NOT NULL,
    invoker_id TEXT,
    state TEXT NOT NULL,
    PRIMARY KEY(cloud_agent_id, source_kind, source_uid, registration_epoch,
                owner_issuer, owner_subject));
CREATE TABLE IF NOT EXISTS cloud_agent_sessions(
    id TEXT PRIMARY KEY,
    cloud_agent_id TEXT NOT NULL,
    source_kind TEXT NOT NULL,
    source_uid TEXT NOT NULL,
    registration_epoch INTEGER NOT NULL,
    owner_issuer TEXT NOT NULL,
    owner_subject TEXT NOT NULL,
    thread_id TEXT NOT NULL,
    conversation_id TEXT NOT NULL,
    remote_session_id TEXT NOT NULL,
    provider_session_id TEXT,
    invoker_id TEXT,
    created REAL NOT NULL,
    UNIQUE(cloud_agent_id, source_kind, source_uid, registration_epoch,
           owner_issuer, owner_subject, thread_id),
    UNIQUE(cloud_agent_id, source_kind, source_uid, registration_epoch,
           owner_issuer, owner_subject, conversation_id),
    UNIQUE(cloud_agent_id, remote_session_id));
CREATE TABLE IF NOT EXISTS cloud_agent_operations(
    operation_id TEXT NOT NULL,
    cloud_agent_id TEXT NOT NULL,
    source_kind TEXT NOT NULL,
    source_uid TEXT NOT NULL,
    registration_epoch INTEGER NOT NULL,
    owner_issuer TEXT NOT NULL,
    owner_subject TEXT NOT NULL,
    recipient_uid TEXT NOT NULL,
    sender_label TEXT NOT NULL,
    thread_id TEXT NOT NULL,
    conversation_id TEXT NOT NULL,
    remote_session_id TEXT NOT NULL,
    request_digest TEXT NOT NULL,
    request_text TEXT NOT NULL,
    status TEXT NOT NULL,
    remote_operation_id TEXT,
    message_id TEXT,
    reply_text TEXT,
    reply_message_id TEXT,
    error_code TEXT,
    error_message TEXT,
    created REAL NOT NULL,
    updated REAL NOT NULL,
    grant_admitted_at REAL NOT NULL DEFAULT 0,
    claimed_at REAL NOT NULL DEFAULT 0,
    PRIMARY KEY(cloud_agent_id, operation_id));
CREATE INDEX IF NOT EXISTS cloud_agent_operations_thread
    ON cloud_agent_operations(cloud_agent_id, thread_id, created);
CREATE INDEX IF NOT EXISTS cloud_agent_operations_status
    ON cloud_agent_operations(cloud_agent_id, status);
";

/// The local explicit consent a paid cloud turn needs for the source. It is
/// never implied by a saved hosted login's `cli.write`; the matching
/// server-side contract scope is `cloud_agent.write`.
pub const CONSENT_SCOPE: &str = "cloud_agent.write";

/// The canonical message `source` of a cloud request or reply. NOT the
/// provider id (`agenticos-cloud`, [`crate::cloud_agent::PROVIDER`]): the
/// row's provenance is the cloud agent that owns it, while the connection's
/// provider names the platform adapter. A reader that mixes the two skips
/// exactly the rows it must admit.
pub const MESSAGE_SOURCE: &str = "cloud_agent";

pub const STATE_CONNECTED: &str = "connected";
pub const STATE_DISCONNECTED: &str = "disconnected";

pub const SOURCE_USER: &str = "user";
pub const SOURCE_PEER: &str = "local_peer";

pub const SOURCE_ACTIVE: &str = "active";
pub const SOURCE_REVOKED: &str = "revoked";

/// The FULL stable logical owner a cloud source belongs to.
///
/// A native UID + registration stamp is not enough on its own: the same peer
/// row can be re-enrolled under another human, and the same human login can be
/// replaced by a different subject at the same tenant. Both halves of the
/// issuer-verified parent identity therefore key every source, provider
/// session, operation witness and peer credential: a replaced owner starts
/// with no inherited grant, session or cached reply.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Owner {
    pub issuer: String,
    pub subject: String,
}

impl Owner {
    pub fn new(issuer: impl Into<String>, subject: impl Into<String>) -> Owner {
        Owner {
            issuer: issuer.into(),
            subject: subject.into(),
        }
    }

    pub fn is_empty(&self) -> bool {
        self.issuer.trim().is_empty() || self.subject.trim().is_empty()
    }

    pub fn to_json(&self) -> Value {
        json!({"issuer": self.issuer, "subject": self.subject})
    }
}

pub const STATUS_QUEUED: &str = "queued";
pub const STATUS_RUNNING: &str = "running";
pub const STATUS_PARKED: &str = "parked";
pub const STATUS_COMPLETED: &str = "completed";
pub const STATUS_FAILED: &str = "failed";
pub const STATUS_UNKNOWN: &str = "unknown";

pub const STATUSES: &[&str] = &[
    STATUS_QUEUED,
    STATUS_RUNNING,
    STATUS_PARKED,
    STATUS_COMPLETED,
    STATUS_FAILED,
    STATUS_UNKNOWN,
];

/// Terminal statuses. A terminal row is never re-invoked; `unknown` is not
/// terminal — it is resolved only by readback.
pub fn settled(status: &str) -> bool {
    matches!(status, STATUS_COMPLETED | STATUS_FAILED)
}

/// One connected cloud-agent target.
#[derive(Debug, Clone)]
pub struct CloudAgent {
    pub id: String,
    pub alias: String,
    pub organization_id: String,
    pub org_slug: String,
    pub endpoint: String,
    pub remote_agent_id: String,
    pub runtime: String,
    pub model: Option<String>,
    pub capabilities: Value,
    pub provider_session_id: Option<String>,
    pub provenance: Value,
    /// The local `agents.uid` this connection was created against. The
    /// canonical request is enqueued to that exact registration, never to
    /// whatever the alias happens to resolve to later.
    pub recipient_uid: String,
    pub consent_scope: String,
    pub state: String,
    pub created: f64,
    pub updated: f64,
}

impl CloudAgent {
    pub fn connected(&self) -> bool {
        self.state == STATE_CONNECTED
    }

    pub fn to_json(&self) -> Value {
        json!({
            "id": self.id,
            "alias": self.alias,
            "kind": "cloud",
            "organization_id": self.organization_id,
            "org": self.org_slug,
            "endpoint": self.endpoint,
            "remote_agent_id": self.remote_agent_id,
            "runtime": self.runtime,
            "model": self.model,
            "capabilities": self.capabilities,
            "provider_session_id": self.provider_session_id,
            "provenance": self.provenance,
            "recipient_uid": self.recipient_uid,
            "consent_scope": self.consent_scope,
            "state": self.state,
            "connected": self.connected(),
            "local_execution": false,
            "shell": false,
            "git": false,
            "effects": false,
            "cancellation": false,
            "created": self.created,
            "updated": self.updated,
        })
    }
}

/// One explicitly granted invoker source: the human user, or one enrolled
/// local peer pinned to its immutable local UID + registration epoch.
#[derive(Debug, Clone, PartialEq)]
pub struct CloudSource {
    pub cloud_agent_id: String,
    pub kind: String,
    pub uid: String,
    pub registration_epoch: i64,
    pub owner: Owner,
    pub label: String,
    pub scope: String,
    pub granted_by: String,
    pub granted_at: f64,
    pub invoker_id: Option<String>,
    pub state: String,
}

impl CloudSource {
    pub fn active(&self) -> bool {
        self.state == SOURCE_ACTIVE
    }

    pub fn to_json(&self) -> Value {
        json!({
            "kind": self.kind,
            "uid": self.uid,
            "registration_epoch": self.registration_epoch,
            "owner": self.owner.to_json(),
            "label": self.label,
            "scope": self.scope,
            "invoker_id": self.invoker_id,
            "state": self.state,
            "granted_by": self.granted_by,
            "granted_at": self.granted_at,
        })
    }
}

/// One local thread's remote provider session, under exactly one source.
#[derive(Debug, Clone)]
pub struct CloudSession {
    pub id: String,
    pub cloud_agent_id: String,
    pub source_kind: String,
    pub source_uid: String,
    pub registration_epoch: i64,
    pub owner: Owner,
    pub thread_id: String,
    pub conversation_id: String,
    pub remote_session_id: String,
    pub provider_session_id: Option<String>,
    pub invoker_id: Option<String>,
    pub created: f64,
}

impl CloudSession {
    pub fn to_json(&self) -> Value {
        json!({
            "id": self.id,
            "cloud_agent_id": self.cloud_agent_id,
            "source": {
                "kind": self.source_kind,
                "uid": self.source_uid,
                "registration_epoch": self.registration_epoch,
                "owner": self.owner.to_json(),
            },
            "thread_id": self.thread_id,
            "conversation_id": self.conversation_id,
            "remote_session_id": self.remote_session_id,
            "provider_session_id": self.provider_session_id,
            "invoker_id": self.invoker_id,
            "created": self.created,
        })
    }
}

/// One row on an ordinary alias whose immutable origin provenance reaches a
/// cloud request/result, with the UID binding the delivery carried.
#[derive(Debug, Clone)]
pub struct CloudDerivedRow {
    pub message_id: String,
    pub sender_uid: Option<String>,
    pub recipient_uid: Option<String>,
    /// The backing operation's connection, never inferred from the delivered
    /// alias. Missing authority does not remove the cloud classification.
    pub cloud_agent_id: Option<String>,
    /// The backing operation's immutable logical owner (issuer + subject).
    /// A viewer whose own verified owner differs is a replaced human and must
    /// not read this row, however legitimate its own grant on the connection
    /// is — the UID binding alone is not an owner proof.
    pub owner_issuer: Option<String>,
    pub owner_subject: Option<String>,
}

/// One durable request ⇄ remote operation correlation.
#[derive(Debug, Clone)]
pub struct CloudOperation {
    pub operation_id: String,
    pub cloud_agent_id: String,
    pub source_kind: String,
    pub source_uid: String,
    pub registration_epoch: i64,
    pub owner: Owner,
    pub recipient_uid: String,
    pub sender_label: String,
    pub thread_id: String,
    pub conversation_id: String,
    pub remote_session_id: String,
    pub request_digest: String,
    pub request_text: String,
    pub status: String,
    pub remote_operation_id: Option<String>,
    pub message_id: Option<String>,
    pub reply_text: Option<String>,
    pub reply_message_id: Option<String>,
    pub error_code: Option<String>,
    pub error_message: Option<String>,
    pub created: f64,
    pub updated: f64,
    /// The `cloud_agent_sources.granted_at` lineage this operation was
    /// ADMITTED under, copied at admission. A wake must present that same
    /// grant still current: a consent that was revoked and later regranted
    /// for the same stable owner is a different lineage and may not revive
    /// this request — a new operation id is the supported path.
    pub grant_admitted_at: f64,
    /// When this operation's submission was last claimed across the
    /// transport boundary, or `0` while it has never been claimed. The claim
    /// is the durable submission eligibility witness: an operation that has
    /// ever been claimed can never be claimed again, even if the contract's
    /// own answer leaves the row `queued` (an accepted-queued response
    /// without a remote operation id). A row that never reached the
    /// transport is still `queued` with `claimed_at = 0` and may be retried
    /// by an explicit wake.
    pub claimed_at: f64,
}

impl CloudOperation {
    pub fn settled(&self) -> bool {
        settled(&self.status)
    }

    pub fn digest(
        cloud_agent_id: &str,
        thread_id: &str,
        source_kind: &str,
        source_uid: &str,
        epoch: i64,
        text: &str,
    ) -> String {
        digest(&[
            cloud_agent_id,
            thread_id,
            source_kind,
            source_uid,
            &epoch.to_string(),
            text,
        ])
    }

    pub fn to_json(&self) -> Value {
        json!({
            "operation_id": self.operation_id,
            "cloud_agent_id": self.cloud_agent_id,
            "source": {
                "kind": self.source_kind,
                "uid": self.source_uid,
                "registration_epoch": self.registration_epoch,
                "owner": self.owner.to_json(),
                "label": self.sender_label,
            },
            "recipient_uid": self.recipient_uid,
            "thread_id": self.thread_id,
            "conversation_id": self.conversation_id,
            "remote_session_id": self.remote_session_id,
            "status": self.status,
            "terminal": self.settled(),
            "claimed": self.claimed_at > 0.0,
            "remote_operation_id": self.remote_operation_id,
            "message_id": self.message_id,
            "reply": self.reply_text.as_ref().map(|text| json!({
                "text": text,
                "message_id": self.reply_message_id,
            })),
            "error": self.error_code.as_ref().map(|code| json!({
                "code": code,
                "message": self.error_message,
            })),
            "created": self.created,
            "updated": self.updated,
        })
    }
}

pub(super) fn agent_row(row: &rusqlite::Row<'_>) -> rusqlite::Result<CloudAgent> {
    Ok(CloudAgent {
        id: row.get(0)?,
        alias: row.get(1)?,
        organization_id: row.get(2)?,
        org_slug: row.get(3)?,
        endpoint: row.get(4)?,
        remote_agent_id: row.get(5)?,
        runtime: row.get(6)?,
        model: row.get(7)?,
        capabilities: json_text(&row.get::<_, String>(8)?),
        provider_session_id: row.get(9)?,
        provenance: row
            .get::<_, Option<String>>(10)?
            .map(|text| json_text(&text))
            .unwrap_or(Value::Null),
        recipient_uid: row.get(11)?,
        consent_scope: row.get(12)?,
        state: row.get(13)?,
        created: row.get(14)?,
        updated: row.get(15)?,
    })
}

fn json_text(text: &str) -> Value {
    serde_json::from_str(text).unwrap_or(Value::Null)
}

pub(super) const AGENT_COLUMNS: &str = "id, alias, organization_id, org_slug, endpoint, \
remote_agent_id, runtime, model, capabilities, provider_session_id, provenance, \
recipient_uid, consent_scope, state, created, updated";

fn owner_of(issuer: String, subject: String) -> Owner {
    Owner { issuer, subject }
}

pub(super) fn source_row(row: &rusqlite::Row<'_>) -> rusqlite::Result<CloudSource> {
    Ok(CloudSource {
        cloud_agent_id: row.get(0)?,
        kind: row.get(1)?,
        uid: row.get(2)?,
        registration_epoch: row.get(3)?,
        owner: owner_of(row.get(4)?, row.get(5)?),
        label: row.get(6)?,
        scope: row.get(7)?,
        granted_by: row.get(8)?,
        granted_at: row.get(9)?,
        invoker_id: row.get(10)?,
        state: row.get(11)?,
    })
}

pub(super) const SOURCE_COLUMNS: &str = "cloud_agent_id, source_kind, source_uid, \
registration_epoch, owner_issuer, owner_subject, label, scope, granted_by, \
granted_at, invoker_id, state";

pub(super) fn session_row(row: &rusqlite::Row<'_>) -> rusqlite::Result<CloudSession> {
    Ok(CloudSession {
        id: row.get(0)?,
        cloud_agent_id: row.get(1)?,
        source_kind: row.get(2)?,
        source_uid: row.get(3)?,
        registration_epoch: row.get(4)?,
        owner: owner_of(row.get(5)?, row.get(6)?),
        thread_id: row.get(7)?,
        conversation_id: row.get(8)?,
        remote_session_id: row.get(9)?,
        provider_session_id: row.get(10)?,
        invoker_id: row.get(11)?,
        created: row.get(12)?,
    })
}

pub(super) const SESSION_COLUMNS: &str = "id, cloud_agent_id, source_kind, source_uid, \
registration_epoch, owner_issuer, owner_subject, thread_id, conversation_id, \
remote_session_id, provider_session_id, invoker_id, created";

pub(super) fn operation_row(row: &rusqlite::Row<'_>) -> rusqlite::Result<CloudOperation> {
    Ok(CloudOperation {
        operation_id: row.get(0)?,
        cloud_agent_id: row.get(1)?,
        source_kind: row.get(2)?,
        source_uid: row.get(3)?,
        registration_epoch: row.get(4)?,
        owner: owner_of(row.get(5)?, row.get(6)?),
        recipient_uid: row.get(7)?,
        sender_label: row.get(8)?,
        thread_id: row.get(9)?,
        conversation_id: row.get(10)?,
        remote_session_id: row.get(11)?,
        request_digest: row.get(12)?,
        request_text: row.get(13)?,
        status: row.get(14)?,
        remote_operation_id: row.get(15)?,
        message_id: row.get(16)?,
        reply_text: row.get(17)?,
        reply_message_id: row.get(18)?,
        error_code: row.get(19)?,
        error_message: row.get(20)?,
        created: row.get(21)?,
        updated: row.get(22)?,
        grant_admitted_at: row.get(23)?,
        claimed_at: row.get(24)?,
    })
}

pub(super) const OPERATION_COLUMNS: &str = "operation_id, cloud_agent_id, source_kind, \
source_uid, registration_epoch, owner_issuer, owner_subject, recipient_uid, \
sender_label, thread_id, conversation_id, remote_session_id, request_digest, \
request_text, status, remote_operation_id, message_id, reply_text, \
reply_message_id, error_code, error_message, created, updated, grant_admitted_at, \
claimed_at";

pub(super) fn digest(parts: &[&str]) -> String {
    let mut hasher = Sha256::new();
    for part in parts {
        hasher.update((part.len() as u64).to_be_bytes());
        hasher.update(part.as_bytes());
    }
    hasher
        .finalize()
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

pub(super) fn is_unique_violation(error: &rusqlite::Error) -> bool {
    matches!(
        error,
        rusqlite::Error::SqliteFailure(code, _)
            if code.code == rusqlite::ErrorCode::ConstraintViolation
    )
}

/// Keep source, session and operation binding writes in the caller's sealed
/// transaction: a refused session must not publish a first invoker pin.
pub(super) fn pin_source_invoker_in(
    tx: &mut WriteTxn<'_>,
    cloud_agent_id: &str,
    kind: &str,
    uid: &str,
    epoch: i64,
    owner: &Owner,
    invoker_id: &str,
) -> Result<()> {
    let existing: Option<Option<String>> = tx.query_opt(
        "SELECT invoker_id FROM cloud_agent_sources \
         WHERE cloud_agent_id=?1 AND source_kind=?2 AND source_uid=?3 \
           AND registration_epoch=?4 AND owner_issuer=?5 AND owner_subject=?6",
        params![
            cloud_agent_id,
            kind,
            uid,
            epoch,
            owner.issuer,
            owner.subject
        ],
        |row| row.get(0),
    )?;
    match existing {
        None => Err(Error::gate_coded(
            "cloud_agent_consent_required",
            "this invoker source has no explicit cloud-agent consent on this target",
        )),
        Some(Some(pinned)) if pinned != invoker_id => Err(Error::gate_coded(
            "cloud_agent_invoker_changed",
            "the contract reported a different stable owner (invoker_id) than this \
             source is pinned to; no reply was recorded",
        )),
        Some(Some(_)) => Ok(()),
        Some(None) => {
            tx.execute(
                "UPDATE cloud_agent_sources SET invoker_id=?7 \
                 WHERE cloud_agent_id=?1 AND source_kind=?2 AND source_uid=?3 \
                   AND registration_epoch=?4 AND owner_issuer=?5 AND owner_subject=?6 \
                   AND invoker_id IS NULL",
                params![
                    cloud_agent_id,
                    kind,
                    uid,
                    epoch,
                    owner.issuer,
                    owner.subject,
                    invoker_id
                ],
            )?;
            Ok(())
        }
    }
}
