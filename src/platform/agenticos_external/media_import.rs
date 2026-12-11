//! CAD-979: internal AgenticOS device media-import client.
//!
//! Approved under design contract sha256
//! `54e1c400e53282e7430ff3d902e252e685037585af20598ce539dc5f589ac27d`
//! (`/var/www/agent-notes/20261001-144656-4416f-cad979-revised-client-contract-kickoff.md`,
//! design PASS `/var/www/agent-notes/20261001-144808-4416f-cad979-client-design-review-verdict.md`,
//! `human` trigger 3 — secret handling/redaction). Re-authored on the lane
//! base after the experimental client (commit `2b3a58d5`, preserved under
//! tag `cad979-experimental-precontract`) predated that PASS.
//!
//! The publish sender (CAD-798, [`super::publish_sender`]) only *presents*
//! an operator-frozen `mediaKey` on the wire — it never uploads bytes, and
//! Instagram bindings refuse to freeze without an `image_digest`. The seam
//! that produces a `mediaKey` was missing: this module uploads a genuine
//! retained image byte-for-byte to the device custody door and returns the
//! backend-issued key, so an operator can later freeze it into a publish
//! intent before the immutable approval.
//!
//! Contract (proven against `agenticos-stack/agenticos-v2`, AOS-94/AOS-100
//! device-publish surface, `apps/api/src/device.ts` `POST
//! /connectors/media/import` mounted under `/v1/runtime`):
//! - `POST {base}/v1/runtime/connectors/media/import?connectionId=<id>&digest=<64hex>`
//!   with the raw image bytes as the body and `Content-Type` carrying the
//!   sniffed still type (`image/jpeg` or `image/png`).
//! - Bearer device credential holding the `publish.send` scope; anything
//!   less is a definitive 401/403 refusal, never a retry.
//! - Reply `200` + `{ok:true,data}` is a [`MediaReceipt`]: the key is
//!   `dp1.<workspace>.<connection>.<digest32>`, content-addressed and bound
//!   server-side to the credential's workspace and the connection. The
//!   door magic-bytes sniffs the still, recomputes the digest and answers
//!   a `readBack` echo Cadence re-verifies byte-for-byte.
//!
//! Invariants honoured (I1–I4 of the approved contract):
//! - **I1 — trusted input only.** Only bounded retained PNG/JPEG bytes
//!   whose magic signature matches the declared MIME may be sent, to the
//!   configured device origin, with redirects disabled; no caller-supplied
//!   URL is ever accepted. Empty or over-`ASSET_LIMIT` (2 MiB retained
//!   custody) bytes refuse before the wire, as does a signature/MIME
//!   mismatch or non-image bytes.
//! - **I2 — receipt only on a real success.** A receipt is produced only
//!   for an actual 2xx HTTP status carrying a structurally valid
//!   `{ok:true,data}` envelope whose `connectionId`, `digest`, `mime`,
//!   `sizeBytes`, `readBack.{bytes,digest}` and media-key binding all match
//!   the submitted bytes. A refusal or redirect status never mints a
//!   receipt — not even with a forged success body — and a malformed or
//!   over-cap envelope is an uncertain refusal, not evidence.
//! - **I3 — nothing untrusted escapes.** The bearer credential and any
//!   upstream `code`/`message` text never enter a returned refusal. Only
//!   the upstream `code` selects a fixed safe vocabulary; the upstream
//!   `message` is never consulted or copied.
//! - **I4 — no authority added.** This client introduces no operator
//!   authority, RPC/HTTP route, grant, runtime activation, publication
//!   dispatch or approval mutation. The caller supplies an existing trusted
//!   device credential; operator custody selection and any daemon seam are
//!   a separately designed integration, not implemented here.
//!
//! Ambiguous transport (timeout, reset, 5xx, non-JSON, envelope drift) is
//! `Ambiguous` — never a refusal and never evidence — so a retry of the
//! same import is safe: the door is idempotent on the digest key (a repeat
//! import returns the same receipt; a different image under the same key
//! is `key_conflict`). The credential appears only in the `authorization`
//! header, never in the URL, query, body or any refusal.

use std::time::Duration;

use serde_json::Value;
use sha2::{Digest, Sha256};

use super::publish::{valid_connection_id, valid_media_key, Refusal};
use super::publish_sender::DeviceCredential;
use crate::error::Result;

/// Retained-custody byte bound the import enforces on the bytes it uploads
/// (`image.rs` `ASSET_LIMIT`, 2 MiB). The device door additionally hard-caps
/// at its own 10 MiB (`device.ts` `DEVICE_PUBLISH_MAX_IMAGE_BYTES`); Cadence
/// never sends anything past the retained-custody ceiling it already holds.
const IMPORT_MAX_BYTES: usize = super::image::ASSET_LIMIT;

/// Import replies are a small JSON receipt; cap the envelope like the other
/// device-door reads. An over-cap body is an uncertain refusal, never a
/// receipt.
const IMPORT_RESPONSE_CAP: u64 = 64 * 1024;

const IMPORT_PATH: &str = "/media/import";

/// Bounded well inside the worker→daemon RPC frame so a stuck door answers
/// the caller instead of hanging it.
const IMPORT_TIMEOUT: Duration = Duration::from_secs(60);

/// Byte-level sniff of a reviewed still at the import boundary (I1). The
/// publish door magic-bytes sniffs too, so Cadence must not send bytes whose
/// declared type does not match their signature — a mismatch would upload
/// malformed material under a lying content-type. This is deliberately the
/// prefix signature only: the full custody decode (square/dimension/pixel
/// limits in `image::image_data_mime`) belongs to the draft-custody path
/// that produced these bytes, not to this hand-off, which accepts any
/// already-reviewed jpeg/png still.
fn sniff_still_mime(bytes: &[u8]) -> Option<&'static str> {
    if bytes.starts_with(&[0x89, b'P', b'N', b'G', 0x0d, 0x0a, 0x1a, 0x0a]) {
        Some("image/png")
    } else if bytes.starts_with(&[0xff, 0xd8, 0xff]) {
        Some("image/jpeg")
    } else {
        None
    }
}

/// A validated media receipt: the backend-issued key plus the echoes the
/// caller may bind into a publish intent. Constructed only by
/// [`MediaImporter::import`] after every field is re-verified.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MediaReceipt {
    /// `dp1.<workspace>.<connection>.<digest32>` — opaque to Cadence beyond
    /// the connection/digest echo, which is re-validated on return.
    pub media_key: String,
    pub connection_id: String,
    /// Bare 64-hex SHA-256 of the uploaded bytes (no `sha256:` prefix); the
    /// caller presents it as the intent's `image_digest`.
    pub digest: String,
    pub mime: String,
    pub size_bytes: usize,
}

/// Production HTTP importer for the device custody door. Holds a device
/// credential with the `publish.send` scope; the door binds the key to the
/// credential's workspace and the named connection, never to a wire field.
pub struct MediaImporter {
    base: String,
    credential: DeviceCredential,
    http: ureq::Agent,
}

impl MediaImporter {
    pub fn new(base: &str, credential: DeviceCredential) -> Result<Self> {
        Self::with_timeout(base, credential, IMPORT_TIMEOUT)
    }

    /// Constructor with an explicit HTTP bound. Production uses
    /// [`IMPORT_TIMEOUT`]; tests pin a short bound to prove a stuck door
    /// surfaces as ambiguity, never a forged receipt.
    pub fn with_timeout(
        base: &str,
        credential: DeviceCredential,
        timeout: Duration,
    ) -> Result<Self> {
        let base = credential.door_base(base)?;
        let config = ureq::Agent::config_builder()
            .timeout_global(Some(timeout))
            .http_status_as_error(false)
            .max_redirects(0)
            .build();
        Ok(Self {
            base,
            credential,
            http: ureq::Agent::new_with_config(config),
        })
    }

    /// Upload one retained image to device custody and return the validated
    /// media key. `mime` is the still type Cadence already sniffed at
    /// custody time (`image/jpeg`/`image/png`); `bytes` are the exact
    /// retained bytes. Every refusal is definitive before or at the door —
    /// an ambiguous outcome means retry the same import, never a different
    /// body.
    pub fn import(
        &self,
        connection_id: &str,
        mime: &str,
        bytes: &[u8],
    ) -> std::result::Result<MediaReceipt, Refusal> {
        // I1 — input bound + signature, all before the wire.
        if !valid_connection_id(connection_id) {
            return Err(Refusal::new(
                "bad_connection",
                "media import connection id shape is invalid",
            ));
        }
        if !matches!(mime, "image/jpeg" | "image/png") {
            return Err(Refusal::new(
                "bad_image_digest",
                "media import only accepts a reviewed jpeg/png still",
            ));
        }
        if bytes.is_empty() || bytes.len() > IMPORT_MAX_BYTES {
            return Err(Refusal::new(
                "bad_image_digest",
                "media import bytes are empty or exceed the retained-custody bound",
            ));
        }
        // The declared type must match the actual byte signature before any
        // of it leaves: a label over mismatched or non-image bytes is
        // refused here rather than uploaded under a lying content-type.
        if sniff_still_mime(bytes) != Some(mime) {
            return Err(Refusal::new(
                "bad_image_digest",
                "media import bytes do not match the declared still type",
            ));
        }
        // Cadence computes the digest it expects back; the door recomputes
        // it over the same bytes and the receipt must echo it. The key that
        // comes back must embed this digest — anything else is refused.
        let digest = format!("{:x}", Sha256::digest(bytes));
        let url = format!("{}{}", self.base, self.credential.route(IMPORT_PATH));
        let mut request = self.http.post(&url);
        if let Some(authorization) = self.credential.authorization() {
            request = request.header("authorization", &authorization);
        }
        let envelope = request
            .header("content-type", mime)
            .query("connectionId", connection_id)
            .query("digest", &digest)
            .send(bytes)
            .map_err(|_| Fault::Ambiguous)
            .and_then(read_import_envelope)
            .map_err(Fault::into_refusal)?;
        receipt_of(connection_id, mime, bytes, &digest, &envelope)
    }
}

/// Transport outcome of one import call: a parsed refusal or an ambiguous
/// failure (timeout, reset, 5xx, non-JSON, envelope drift). Mirrors
/// `publish_sender::Fault` — ambiguity is never evidence and never a
/// definitive refusal, so a retry of the same import is always safe.
enum Fault {
    Refused(Refusal),
    Ambiguous,
}

impl Fault {
    fn into_refusal(self) -> Refusal {
        match self {
            Fault::Refused(r) => r,
            Fault::Ambiguous => Refusal::new(
                "refused",
                "media import outcome is uncertain; retry the same import",
            ),
        }
    }
}

/// Read one import envelope (I2). The device door answers `200` +
/// `{ok:true,data}` on success and `4xx/5xx` + `{ok:false,error}` on
/// refusal — nothing else is authoritative.
///
/// A success receipt is accepted only on an actual 2xx status:
/// `max_redirects(0)` already means a 3xx never lands, but a forged or
/// confused peer could still answer `ok:true` on a redirect or an error
/// status, so the status is verified before the body is trusted. Only a
/// 4xx door error document is a definitive refusal; 5xx is always
/// ambiguous (the door may have imported). Any other status, a 2xx body
/// that is not a well-formed `{ok:true,data}` receipt, or an error status
/// whose body does not parse is envelope drift — ambiguous, never evidence.
fn read_import_envelope(
    mut response: ureq::http::Response<ureq::Body>,
) -> std::result::Result<Value, Fault> {
    let status = response.status().as_u16();
    if (500..=599).contains(&status) {
        return Err(Fault::Ambiguous);
    }
    let bytes = response
        .body_mut()
        .with_config()
        .limit(IMPORT_RESPONSE_CAP)
        .read_to_vec()
        .map_err(|_| Fault::Ambiguous)?;
    let envelope: Value = serde_json::from_slice(&bytes).map_err(|_| Fault::Ambiguous)?;
    if (200..=299).contains(&status) {
        // Only a 2xx may carry a success receipt, and it must be
        // `{ok:true}` with a `data` field present — `ok:false` or a missing
        // `data` on a success status is drift, not a refusal and not a
        // receipt.
        if envelope.get("ok") == Some(&Value::Bool(true)) && envelope.get("data").is_some() {
            return Ok(envelope["data"].clone());
        }
        return Err(Fault::Ambiguous);
    }
    // Below 2xx and not 5xx: only a 4xx door error document is an
    // authoritative refusal. A redirect (3xx) or 1xx can never carry one —
    // redirects are disabled anyway, so this is drift → ambiguous. The
    // error `code` is read only to select a fixed vocabulary; the upstream
    // `message` is never consulted (I3).
    if (400..=499).contains(&status) {
        if let Some(code) = envelope
            .get("error")
            .and_then(|error| error.get("code"))
            .and_then(Value::as_str)
        {
            return Err(Fault::Refused(import_refusal(code)));
        }
    }
    Err(Fault::Ambiguous)
}

/// Map one import door error code to the shared refusal vocabulary with a
/// **fixed** detail (I3). The upstream `code`/`message` are untrusted input
/// — a hostile or buggy door could reflect a credential fragment, a
/// provider URL or arbitrary text into a refusal that surfaces to an
/// operator or a log. Nothing from the door's `message` is copied here; the
/// upstream `message` field is never even read. Only a code in the landed
/// vocabulary selects a fixed safe detail; every other code — and any
/// injected text — collapses to a generic refusal that echoes nothing.
fn import_refusal(code: &str) -> Refusal {
    match code {
        // The bytes did not hash to the presented digest, or a different
        // image already holds this content key.
        "digest_mismatch" | "key_conflict" => {
            Refusal::new("key_conflict", "the door reports a media key conflict")
        }
        // Connection exists but has no linked publishable account.
        "not_ready" => Refusal::new(
            "not_publishable",
            "the connection has no publishable account",
        ),
        // No such connection under this credential's workspace.
        "not_found" => Refusal::new("wrong_connection", "no such connection"),
        // The credential lacks the publish.send scope.
        "insufficient_scope" => {
            Refusal::new("grant_mismatch", "the credential lacks the send scope")
        }
        // Oversize or a non-still media type.
        "payload_too_large" | "invalid_request" | "unsupported_media" | "empty_media" => {
            Refusal::new(
                "bad_image_digest",
                "the door rejected the still's shape or size",
            )
        }
        // Missing/expired/unknown bearer token — a definitive refusal.
        "unauthorized" => Refusal::new("refused", "the credential was not accepted"),
        // Any other code: the door refused but the code is not in the
        // landed vocabulary. Fail closed to a generic refusal carrying no
        // echoed detail.
        _ => Refusal::new("refused", "the door refused the import"),
    }
}

/// Re-verify one import receipt against exactly what was sent (I2). Every
/// field must echo the request — the key is not trusted until its embedded
/// connection and digest match, and the read-back must prove the door
/// stored the same bytes Cadence uploaded.
fn receipt_of(
    connection_id: &str,
    mime: &str,
    bytes: &[u8],
    digest: &str,
    data: &Value,
) -> std::result::Result<MediaReceipt, Refusal> {
    let get_str = |field: &str| -> std::result::Result<&str, Refusal> {
        data.get(field)
            .and_then(Value::as_str)
            .ok_or_else(|| Refusal::new("bad_effect", format!("media receipt omits {field}")))
    };
    let media_key = get_str("mediaKey")?;
    if !valid_media_key(media_key) {
        return Err(Refusal::new(
            "bad_effect",
            "media receipt key is not a device media key",
        ));
    }
    if get_str("connectionId")? != connection_id {
        return Err(Refusal::new(
            "grant_binding_mismatch",
            "media receipt echoes a different connection",
        ));
    }
    let echoed_digest = get_str("digest")?;
    if echoed_digest != digest {
        return Err(Refusal::new(
            "key_conflict",
            "media receipt digest differs from the uploaded bytes",
        ));
    }
    if get_str("mime")? != mime {
        return Err(Refusal::new(
            "bad_image_digest",
            "media receipt mime differs from the uploaded still",
        ));
    }
    let size_bytes = data
        .get("sizeBytes")
        .and_then(Value::as_u64)
        .ok_or_else(|| Refusal::new("bad_effect", "media receipt omits sizeBytes"))?;
    if size_bytes != bytes.len() as u64 {
        return Err(Refusal::new(
            "key_conflict",
            "media receipt size differs from the uploaded bytes",
        ));
    }
    // Read-back proof: the door must report it stored exactly these bytes
    // under exactly this digest. This is the custody guarantee — without it
    // a forged or truncated store would still mint a plausible key.
    let read_back = data
        .get("readBack")
        .ok_or_else(|| Refusal::new("bad_effect", "media receipt omits readBack"))?;
    let rb_bytes = read_back
        .get("bytes")
        .and_then(Value::as_u64)
        .ok_or_else(|| Refusal::new("bad_effect", "media readBack omits bytes"))?;
    let rb_digest = read_back
        .get("digest")
        .and_then(Value::as_str)
        .ok_or_else(|| Refusal::new("bad_effect", "media readBack omits digest"))?;
    if rb_bytes != bytes.len() as u64 || rb_digest != digest {
        return Err(Refusal::new(
            "key_conflict",
            "media read-back does not match the uploaded bytes",
        ));
    }
    // The returned key must bind this connection and digest. A well-formed
    // key naming another connection or digest is a forged binding, refused.
    let parts: Vec<&str> = media_key.split('.').collect();
    let binds = parts.len() == 4
        && parts[0] == "dp1"
        && parts[2] == connection_id
        && parts[3] == &digest[..32];
    if !binds {
        return Err(Refusal::new(
            "grant_binding_mismatch",
            "media key does not bind this connection and digest",
        ));
    }
    Ok(MediaReceipt {
        media_key: media_key.to_owned(),
        connection_id: connection_id.to_owned(),
        digest: digest.to_owned(),
        mime: mime.to_owned(),
        size_bytes: bytes.len(),
    })
}

// ===========================================================================
// v9: destinations resolver — maps a local custody `conn-<uuid4>` to the
// AOS `connectionId` that is the upstream wire identity. Design contract
// sha256 `9e0b28eff67383c9a3ace0adcce9d3225047dee8ffa1fb4dc722e19b8c363f6a`
// (`native-contract-v9.md`, Design PASS `design-review/v9-verdict.md`).
//
// Two credentials (B1, upstream-enforced): the READER holds
// `provider.read`/`provider.draft` and is used ONLY for
// `GET /v1/runtime/connectors/destinations` — it supplies the local→AOS
// `connectionId` map and never asserts workspace. The SENDER
// (`publish.send`) is the workspace authority: its import door binds the
// minted key to the send bearer's workspace, so a `connectionId` outside
// that workspace is `not_found` and never mints a key.
// ===========================================================================

const DESTINATIONS_PATH: &str = "/destinations";

/// One upstream destination row (`toDeviceDestination`, AOS
/// `device-publish.ts`): `{connectionId, toolkit, displayName,
/// destinationId, status, available, publishable}` — no workspace/account
/// field, so it can never be used as workspace evidence.
#[derive(Debug, Clone)]
pub struct DestinationRow {
    /// The remote AOS `connectionId` — the wire identity to map to.
    pub connection_id: String,
    pub toolkit: String,
    pub destination_id: String,
    /// `publishable` — a row not publishable cannot be a send target.
    pub publishable: bool,
    /// `displayName` — shown to the owner only; never an identity.
    pub display_name: String,
    /// `available` — the connection is live now.
    pub available: bool,
}

/// The typed proof a daemon-layer resolver hands to the store: the
/// resolved remote AOS wire identity for `(toolkit, destination_id)`.
/// `src/store` stays pure — it never performs this lookup; it only
/// persists `aos_connection_id` into `frozen`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ResolvedDestination {
    /// Remote AOS `connectionId` — the upstream wire identity.
    pub aos_connection_id: String,
    pub toolkit: String,
    pub destination_id: String,
}

/// Destinations-read refusal (fixed safe vocabulary, no echoed upstream
/// text — the reply is untrusted). `Unmapped` = 0 matches;
/// `Ambiguous` = >1 match or a full-window (completeness unknown);
/// `Unavailable` = transport/parse/upstream failure.
pub enum DestinationLookup {
    /// Resolved to exactly one AOS `connectionId`.
    One(ResolvedDestination),
    /// No row matched `(toolkit, destination_id)`.
    Unmapped,
    /// More than one match, or a full-window reply (cap reached).
    Ambiguous,
    /// The destinations read failed (transport, 5xx, malformed).
    Unavailable,
}

impl DestinationLookup {
    /// Collapse to a refusal for callers that treat non-resolution as a
    /// hard stop. `Unmapped` is a binding mismatch; `Ambiguous`/`Unavailable`
    /// are `capability_unavailable` — all fail closed, none mint a key.
    pub fn into_result(self) -> std::result::Result<ResolvedDestination, Refusal> {
        match self {
            DestinationLookup::One(r) => Ok(r),
            DestinationLookup::Unmapped => Err(Refusal::new(
                "grant_binding_mismatch",
                "no publishable destination binds this toolkit and destination",
            )),
            DestinationLookup::Ambiguous => Err(Refusal::new(
                "capability_unavailable",
                "the destinations read did not isolate one publishable binding",
            )),
            DestinationLookup::Unavailable => Err(Refusal::new(
                "capability_unavailable",
                "the destinations resolver is unavailable",
            )),
        }
    }
}

/// Read-credential destinations client (`provider.read`/`provider.draft`
/// scope). Supplies only the local→AOS `connectionId` map; the send
/// credential's workspace is enforced upstream at import and send, never
/// asserted here. Bounded like the importer (status allowlist, no
/// redirects, 64 KiB cap, timeout).
pub struct MediaResolver {
    base: String,
    credential: DeviceCredential,
    http: ureq::Agent,
}

impl MediaResolver {
    pub fn new(base: &str, credential: DeviceCredential) -> Result<Self> {
        let base = credential.door_base(base)?;
        let config = ureq::Agent::config_builder()
            .timeout_global(Some(IMPORT_TIMEOUT))
            .http_status_as_error(false)
            .max_redirects(0)
            .build();
        Ok(Self {
            base,
            credential,
            http: ureq::Agent::new_with_config(config),
        })
    }

    /// One read of the company's destination rows. Malformed rows are
    /// dropped, not trusted. `Err` is any transport, status or parse fault.
    fn rows(&self) -> std::result::Result<Vec<DestinationRow>, ()> {
        let url = format!("{}{}", self.base, self.credential.route(DESTINATIONS_PATH));
        let mut request = self.http.get(&url);
        if let Some(authorization) = self.credential.authorization() {
            request = request.header("authorization", &authorization);
        }
        let data = match request.call() {
            Ok(resp) => read_destinations_envelope(resp).map_err(|_| ())?,
            Err(_) => return Err(()),
        };
        parse_destinations(&data)
    }

    /// CAD-1290: the company's active, publishable destinations for one
    /// toolkit, for the owner to choose from. `None` when the read failed.
    pub fn list_active(&self, toolkit: &str) -> Option<Vec<DestinationRow>> {
        self.list_active_in(&[toolkit])
    }

    /// CAD-1939: the same list for several toolkits from one read.
    pub fn list_active_in(&self, toolkits: &[&str]) -> Option<Vec<DestinationRow>> {
        let mut rows = self.rows().ok()?;
        rows.retain(|r| toolkits.contains(&r.toolkit.as_str()) && r.publishable && r.available);
        Some(rows)
    }

    /// Resolve `(toolkit, destination_id)` to its remote AOS `connectionId`
    /// under the read credential's scoped workspace. The reply row set is
    /// already filtered by `listWorkspaceConnectionBindings(…, 100)` — a
    /// full 100-row window means completeness is unknown, so it refuses
    /// `Ambiguous` even if a match is visible (an unseen later match can't
    /// be ruled out). A caller-supplied id is never trusted; the read is
    /// the only source of the map.
    pub fn resolve(&self, toolkit: &str, destination_id: &str) -> DestinationLookup {
        let rows = match self.rows() {
            Ok(rows) => rows,
            Err(()) => return DestinationLookup::Unavailable,
        };
        // A full 100-row window can't rule out an unseen later match.
        if rows.len() >= 100 {
            return DestinationLookup::Ambiguous;
        }
        let matches: Vec<&DestinationRow> = rows
            .iter()
            .filter(|r| r.toolkit == toolkit && r.destination_id == destination_id && r.publishable)
            .collect();
        match matches.len() {
            1 => DestinationLookup::One(ResolvedDestination {
                aos_connection_id: matches[0].connection_id.clone(),
                toolkit: toolkit.to_owned(),
                destination_id: destination_id.to_owned(),
            }),
            0 => DestinationLookup::Unmapped,
            _ => DestinationLookup::Ambiguous,
        }
    }
}

/// The destinations document (`DevicePublishDestinations`, AOS
/// `device-publish.ts`): `{version:"1", destinations:[…]}`. Strict by
/// design: a bare array, a missing `destinations` array or another version
/// is contract drift and fails the read, because "zero rows" would hide it
/// (CAD-1301). Individual malformed rows are dropped, not trusted.
fn parse_destinations(data: &Value) -> std::result::Result<Vec<DestinationRow>, ()> {
    if data.get("version").and_then(Value::as_str) != Some("1") {
        return Err(());
    }
    let rows = data
        .get("destinations")
        .and_then(Value::as_array)
        .ok_or(())?;
    Ok(rows
        .iter()
        .filter_map(|v| {
            Some(DestinationRow {
                connection_id: v.get("connectionId")?.as_str()?.to_owned(),
                toolkit: v.get("toolkit")?.as_str()?.to_owned(),
                destination_id: v.get("destinationId")?.as_str()?.to_owned(),
                publishable: v
                    .get("publishable")
                    .and_then(Value::as_bool)
                    .unwrap_or(false),
                display_name: v
                    .get("displayName")
                    .and_then(Value::as_str)
                    .unwrap_or_default()
                    .to_owned(),
                available: v.get("available").and_then(Value::as_bool).unwrap_or(false),
            })
        })
        .collect())
}

/// Read the destinations envelope. Only a 2xx `{ok:true,data:{…}}` is a
/// read; a 4xx door error is a refused read, 5xx/redirect/drift ambiguous.
/// The upstream `message` is never consulted.
fn read_destinations_envelope(
    mut response: ureq::http::Response<ureq::Body>,
) -> std::result::Result<Value, Fault> {
    let status = response.status().as_u16();
    if (500..=599).contains(&status) {
        return Err(Fault::Ambiguous);
    }
    let bytes = response
        .body_mut()
        .with_config()
        .limit(IMPORT_RESPONSE_CAP)
        .read_to_vec()
        .map_err(|_| Fault::Ambiguous)?;
    let envelope: Value = serde_json::from_slice(&bytes).map_err(|_| Fault::Ambiguous)?;
    if (200..=299).contains(&status) {
        if envelope.get("ok") == Some(&Value::Bool(true)) && envelope.get("data").is_some() {
            return Ok(envelope["data"].clone());
        }
        return Err(Fault::Ambiguous);
    }
    if (400..=499).contains(&status) {
        return Err(Fault::Refused(Refusal::new(
            "refused",
            "the destinations read was refused",
        )));
    }
    Err(Fault::Ambiguous)
}

#[cfg(test)]
mod tests;
