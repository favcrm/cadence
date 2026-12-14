use super::issuer::require_trusted_issuer;
use super::storage::{lock, private_dir, read_locked, valid_for_continuity};
use super::{
    now, reject, Enrollment, EnrollmentInfo, EnrollmentSource, CONTINUITY_RECORD,
    CONTINUITY_VERSION, MAX_RESPONSE,
};
use crate::{Error, Result};
use base64::Engine;
use ring::signature::{Ed25519KeyPair, KeyPair};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::fs::{self, File, OpenOptions};
use std::io::{Read, Write};
use std::os::unix::fs::{MetadataExt, OpenOptionsExt, PermissionsExt};
use std::path::Path;
use std::time::Duration;

#[derive(Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(super) enum ContinuityState {
    Pending,
    Bound,
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct ContinuityRecord {
    pub(super) version: String,
    pub(super) issuer: String,
    pub(super) organization_id: String,
    pub(super) audience: String,
    pub(super) subject_id: String,
    pub(super) bridge_id: String,
    pub(super) agent_id: String,
    pub(super) credential_id: String,
    pub(super) seed: String,
    pub(super) state: ContinuityState,
    pub(super) lineage_id: Option<String>,
    pub(super) key_id: Option<String>,
    pub(super) generation: Option<u64>,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct SealedContinuity {
    record: ContinuityRecord,
    checksum: String,
}

#[derive(Clone, Debug)]
pub struct ContinuityInfo {
    pub(super) lineage_id: String,
    pub(super) organization_id: String,
    pub(super) audience: String,
    pub(super) subject_id: String,
    pub(super) agent_id: String,
    pub(super) generation: u64,
}
impl ContinuityInfo {
    pub fn lineage_id(&self) -> &str {
        &self.lineage_id
    }
    pub fn agent_id(&self) -> &str {
        &self.agent_id
    }
    pub fn organization_id(&self) -> &str {
        &self.organization_id
    }
    pub fn audience(&self) -> &str {
        &self.audience
    }
    pub fn subject_id(&self) -> &str {
        &self.subject_id
    }
    pub fn generation(&self) -> u64 {
        self.generation
    }
}

impl ContinuityRecord {
    fn for_child(enrollment: &Enrollment, seed: String) -> Self {
        Self {
            version: CONTINUITY_VERSION.into(),
            issuer: enrollment.issuer.clone(),
            organization_id: enrollment.organization_id.clone(),
            audience: enrollment.audience.clone(),
            subject_id: enrollment.subject_id.clone(),
            bridge_id: enrollment.bridge_id.clone(),
            agent_id: enrollment.agent_id.clone(),
            credential_id: enrollment.credential_id.clone(),
            seed,
            state: ContinuityState::Pending,
            lineage_id: None,
            key_id: None,
            generation: None,
        }
    }

    fn valid_for(&self, enrollment: &Enrollment) -> Result<Ed25519KeyPair> {
        if self.version != CONTINUITY_VERSION
            || enrollment.source != EnrollmentSource::Browser
            || self.issuer != enrollment.issuer
            || self.organization_id != enrollment.organization_id
            || self.audience != enrollment.audience
            || self.subject_id != enrollment.subject_id
            || self.bridge_id != enrollment.bridge_id
            || self.agent_id != enrollment.agent_id
            || self.credential_id != enrollment.credential_id
            || !continuity_b64(&self.seed)
            || match self.state {
                ContinuityState::Pending => {
                    self.lineage_id.is_some() || self.key_id.is_some() || self.generation.is_some()
                }
                ContinuityState::Bound => {
                    self.lineage_id
                        .as_deref()
                        .is_none_or(|value| !continuity_lineage_id(value))
                        || self
                            .key_id
                            .as_deref()
                            .is_none_or(|value| !continuity_minted(value, "key_"))
                        || self.generation != Some(1)
                }
            }
        {
            return Err(reject(
                "Hosted continuity record does not match browser enrollment; use a new private enrollment directory",
            ));
        }
        let seed = base64::engine::general_purpose::URL_SAFE_NO_PAD
            .decode(&self.seed)
            .map_err(|_| reject("Invalid hosted continuity key"))?;
        Ed25519KeyPair::from_seed_unchecked(&seed)
            .map_err(|_| reject("Invalid hosted continuity key"))
    }

    fn info(&self) -> Result<ContinuityInfo> {
        if self.state != ContinuityState::Bound {
            return Err(reject("Hosted continuity bind is pending or uncertain"));
        }
        Ok(ContinuityInfo {
            lineage_id: self
                .lineage_id
                .clone()
                .ok_or_else(|| reject("Invalid lineage"))?,
            organization_id: self.organization_id.clone(),
            audience: self.audience.clone(),
            subject_id: self.subject_id.clone(),
            agent_id: self.agent_id.clone(),
            generation: self
                .generation
                .ok_or_else(|| reject("Invalid generation"))?,
        })
    }
}

fn continuity_b64(value: &str) -> bool {
    value.len() == 43
        && value
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || b"_-".contains(&byte))
}
fn continuity_minted(value: &str, prefix: &str) -> bool {
    value.strip_prefix(prefix).is_some_and(continuity_b64)
}
fn continuity_lineage_id(value: &str) -> bool {
    let Some(suffix) = value.strip_prefix("hcl_") else {
        return false;
    };
    let bytes = suffix.as_bytes();
    bytes.len() == 36
        && bytes[8] == b'-'
        && bytes[13] == b'-'
        && bytes[18] == b'-'
        && bytes[23] == b'-'
        && bytes[14] == b'4'
        && b"89ab".contains(&bytes[19])
        && bytes.iter().enumerate().all(|(index, byte)| {
            matches!(index, 8 | 13 | 18 | 23)
                || byte.is_ascii_digit()
                || (b'a'..=b'f').contains(byte)
        })
}
pub(super) fn continuity_checksum(record: &ContinuityRecord) -> Result<String> {
    let bytes =
        serde_json::to_vec(record).map_err(|_| reject("Invalid hosted continuity record"))?;
    Ok(format!("{:x}", Sha256::digest(bytes)))
}
pub(super) fn read_continuity_locked(dir: &Path) -> Result<ContinuityRecord> {
    let file = OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW)
        .open(dir.join(CONTINUITY_RECORD))?;
    let meta = file.metadata()?;
    if !meta.is_file() || meta.uid() != unsafe { libc::geteuid() } || meta.mode() & 0o077 != 0 {
        return Err(reject(
            "Hosted continuity record must be a private owned file",
        ));
    }
    let mut bytes = Vec::new();
    file.take(MAX_RESPONSE + 1).read_to_end(&mut bytes)?;
    if bytes.len() as u64 > MAX_RESPONSE {
        return Err(reject("Hosted continuity record too large"));
    }
    let sealed: SealedContinuity =
        serde_json::from_slice(&bytes).map_err(|_| reject("Invalid hosted continuity record"))?;
    if sealed.checksum != continuity_checksum(&sealed.record)? {
        return Err(reject("Hosted continuity record checksum mismatch"));
    }
    Ok(sealed.record)
}
fn save_continuity_locked(dir: &Path, record: &ContinuityRecord) -> Result<()> {
    let path = dir.join(CONTINUITY_RECORD);
    match fs::symlink_metadata(&path) {
        Ok(meta)
            if !meta.is_file()
                || meta.uid() != unsafe { libc::geteuid() }
                || meta.mode() & 0o077 != 0 =>
        {
            return Err(reject("Hosted continuity path is not a private owned file"));
        }
        Err(error) if error.kind() != std::io::ErrorKind::NotFound => return Err(error.into()),
        _ => {}
    }
    let sealed = SealedContinuity {
        record: record.clone(),
        checksum: continuity_checksum(record)?,
    };
    let mut temp = tempfile::NamedTempFile::new_in(dir)?;
    temp.as_file()
        .set_permissions(fs::Permissions::from_mode(0o600))?;
    temp.write_all(&serde_json::to_vec(&sealed).map_err(|_| reject("Invalid continuity"))?)?;
    temp.as_file().sync_all()?;
    if record.state == ContinuityState::Bound {
        // The pending key is already durable. Sync the new temp entry before
        // publication, then make rename the last fallible step. A crash can
        // recover either Pending (retry the same key) or a complete Bound file.
        File::open(dir)?.sync_all()?;
    }
    temp.persist(path)
        .map_err(|_| reject("Unable to save hosted continuity"))?;
    if record.state == ContinuityState::Pending {
        // No network request is allowed until the recovery key itself is durable.
        File::open(dir)?.sync_all()?;
    }
    Ok(())
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct ContinuityChallenge {
    version: String,
    challenge_id: String,
    operation_id: String,
    nonce: String,
    registry_epoch: String,
    issued_at_ms: u64,
    expires_at_ms: u64,
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct ContinuityBindReply {
    version: String,
    lineage_id: String,
    key_id: String,
    generation: u64,
    delivery: String,
    organization_id: String,
    audience: String,
    subject_id: String,
    bridge_id: String,
    agent_id: String,
    credential_kind: String,
}

pub(super) fn continuity_unknown(dir: &Path) -> Error {
    let shown = crate::printed_command::shown(dir);
    let command = match crate::printed_command::path_arg(dir) {
        Some(arg) => format!("`cadence remote enrollment bind-continuity --enrollment-dir {arg}`"),
        None => "`cadence remote enrollment bind-continuity` with --enrollment-dir set to that \
                 directory (its path cannot be printed as a safe command)"
            .to_string(),
    };
    Error::unknown(format!(
        "hosted continuity binding is unknown; retain the pending key in {shown} and reconcile \
         with {command} before this enrollment expires, five minutes at most after it was \
         issued. After that this directory cannot finish: repeat `browser` with owner consent in \
         a new private enrollment directory"
    ))
}

/// The enrollment read before a bind must still be the one the bind answered
/// for. By then `bind_browser` has returned and the binding may be committed, so
/// a mismatch is never a definite refusal: the caller inspects before repeating.
pub fn require_bound_enrollment(
    enrolled: &EnrollmentInfo,
    bound: &ContinuityInfo,
    dir: &Path,
) -> Result<()> {
    if bound.organization_id() != enrolled.organization_id()
        || bound.audience() != enrolled.audience()
        || bound.subject_id() != enrolled.subject_id()
        || bound.agent_id() != enrolled.agent_id()
    {
        return Err(Error::unknown(format!(
            "Browser enrollment changed during continuity binding; inspect the original \
             enrollment directory {} before retrying",
            dir.display()
        )));
    }
    Ok(())
}

/// Bind a browser child while its short-lived bearer and original owner consent
/// are still live. A private pending seed is durable before either HTTP request;
/// a lost bind response never manufactures a bound lineage.
pub fn bind_browser(dir: &Path) -> Result<ContinuityInfo> {
    private_dir(dir, false)?;
    let _guard = lock(dir, true)?;
    let enrollment = read_locked(dir)?;
    valid_for_continuity(dir, &enrollment)?;
    require_trusted_issuer(dir, &enrollment.issuer)?;
    if enrollment.source != EnrollmentSource::Browser {
        return Err(reject(
            "Only browser enrollment supports browser continuity",
        ));
    }
    let mut continuity = match fs::symlink_metadata(dir.join(CONTINUITY_RECORD)) {
        Ok(_) => {
            let stored = read_continuity_locked(dir)?;
            stored.valid_for(&enrollment)?;
            if stored.state == ContinuityState::Bound {
                return stored.info();
            }
            stored
        }
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            let mut bytes = [0_u8; 32];
            getrandom::fill(&mut bytes).map_err(|_| reject("Unable to create continuity key"))?;
            let seed = base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(bytes);
            let pending = ContinuityRecord::for_child(&enrollment, seed);
            save_continuity_locked(dir, &pending)?;
            pending
        }
        Err(error) => return Err(error.into()),
    };
    let key = continuity.valid_for(&enrollment)?;
    let public = base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(key.public_key().as_ref());
    let challenge: ContinuityChallenge = serde_json::from_value(post_continuity(
        &enrollment.issuer,
        "/v1/hosted-cadence/continuity/challenge",
        &enrollment.child_token,
        json!({"version":CONTINUITY_VERSION}),
    )?)
    .map_err(|_| reject("Invalid hosted continuity challenge"))?;
    let at = now()?
        .checked_mul(1000)
        .ok_or_else(|| reject("Invalid system clock"))?;
    if challenge.version != CONTINUITY_VERSION
        || !continuity_minted(&challenge.challenge_id, "ch_")
        || !continuity_minted(&challenge.operation_id, "op_")
        || !continuity_b64(&challenge.nonce)
        || !continuity_b64(&challenge.registry_epoch)
        || challenge.issued_at_ms > at.saturating_add(2_000)
        || challenge.expires_at_ms <= at
        || challenge.expires_at_ms <= challenge.issued_at_ms
        || challenge.expires_at_ms - challenge.issued_at_ms > 30_000
    {
        return Err(reject("Invalid or expired hosted continuity challenge"));
    }
    let proof = format!(
        "{{\"version\":\"{CONTINUITY_VERSION}\",\"action\":\"bind_key\",\"challengeId\":\"{}\",\"nonce\":\"{}\",\"registryEpoch\":\"{}\",\"publicKey\":\"{public}\"}}",
        challenge.challenge_id, challenge.nonce, challenge.registry_epoch,
    );
    let signature = base64::engine::general_purpose::URL_SAFE_NO_PAD
        .encode(key.sign(proof.as_bytes()).as_ref());
    let reply: ContinuityBindReply = serde_json::from_value(
        post_continuity(
            &enrollment.issuer,
            "/v1/hosted-cadence/continuity/bind",
            &enrollment.child_token,
            json!({"version":CONTINUITY_VERSION,"challengeId":challenge.challenge_id,
        "publicKey":public,"signature":signature}),
        )
        .map_err(|error| {
            if error.kind() == "unknown" {
                continuity_unknown(dir)
            } else {
                error
            }
        })?,
    )
    .map_err(|_| continuity_unknown(dir))?;
    if reply.version != CONTINUITY_VERSION
        || !continuity_lineage_id(&reply.lineage_id)
        || !continuity_minted(&reply.key_id, "key_")
        || reply.generation != 1
        || (reply.delivery != "bound" && reply.delivery != "metadata")
        || reply.organization_id != enrollment.organization_id
        || reply.audience != enrollment.audience
        || reply.subject_id != enrollment.subject_id
        || reply.bridge_id != enrollment.bridge_id
        || reply.agent_id != enrollment.agent_id
        || reply.credential_kind != "child"
    {
        return Err(continuity_unknown(dir));
    }
    require_trusted_issuer(dir, &enrollment.issuer).map_err(|_| continuity_unknown(dir))?;
    enrollment
        .valid(now().map_err(|_| continuity_unknown(dir))?)
        .map_err(|_| continuity_unknown(dir))?;
    continuity.state = ContinuityState::Bound;
    continuity.lineage_id = Some(reply.lineage_id);
    continuity.key_id = Some(reply.key_id);
    continuity.generation = Some(reply.generation);
    save_continuity_locked(dir, &continuity).map_err(|_| continuity_unknown(dir))?;
    continuity.info().map_err(|_| continuity_unknown(dir))
}

/// Metadata only; the local key never leaves the protected record.
pub fn bound_browser(dir: &Path) -> Result<ContinuityInfo> {
    private_dir(dir, false)?;
    let _guard = lock(dir, false)?;
    let enrollment = read_locked(dir)?;
    enrollment.valid(0)?;
    require_trusted_issuer(dir, &enrollment.issuer)?;
    let continuity = read_continuity_locked(dir)?;
    continuity.valid_for(&enrollment)?;
    continuity.info()
}

#[derive(Clone, Copy)]
pub(super) enum ContinuityRefusal {
    FreshConsent,
    Parked,
    Authorization,
    Uncertain,
    Invalid,
}

impl ContinuityRefusal {
    fn error(self) -> Error {
        reject(match self {
            Self::FreshConsent => {
                "Hosted continuity requires fresh consent in a new private enrollment directory"
            }
            Self::Parked => "Hosted continuity is parked while original session status is uncertain",
            Self::Authorization => "Hosted continuity authorization or issuer configuration refused",
            Self::Uncertain => "Hosted continuity request uncertain; retry the same pending key with `cadence remote enrollment bind-continuity --enrollment-dir <same-enrollment-dir>`",
            Self::Invalid => "Invalid hosted continuity issuer response",
        })
    }
}

fn generic_authorization_code(code: &str) -> bool {
    let bytes = code.as_bytes();
    !bytes.is_empty()
        && bytes.len() <= 64
        && bytes[0].is_ascii_lowercase()
        && bytes
            .iter()
            .all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit() || *byte == b'_')
        && !matches!(
            code,
            "lineage_terminal" | "parked" | "authority_unavailable" | "unauthorized" | "forbidden"
        )
}

pub(super) fn continuity_refusal(status: u16, bytes: &[u8]) -> ContinuityRefusal {
    // A gateway may lose the issuer's body after a bind commits. An empty 503
    // has no authority to claim, but must retain the exact-key retry path.
    if status == 503 && bytes.is_empty() {
        return ContinuityRefusal::Uncertain;
    }
    let Ok(value) = serde_json::from_slice::<Value>(bytes) else {
        return ContinuityRefusal::Invalid;
    };
    let Some(fields) = value.as_object() else {
        return ContinuityRefusal::Invalid;
    };
    if fields.get("ok") != Some(&json!(false)) {
        return ContinuityRefusal::Invalid;
    }
    let Some(code) = fields.get("code").and_then(Value::as_str) else {
        return ContinuityRefusal::Invalid;
    };
    let reason = match fields.get("reason") {
        Some(reason) => match reason.as_str() {
            Some(reason) => Some(reason),
            None => return ContinuityRefusal::Invalid,
        },
        None => None,
    };
    if fields.len() != 2 + usize::from(reason.is_some()) {
        return ContinuityRefusal::Invalid;
    }
    match (status, code, reason) {
        (401, "lineage_terminal", None) | (409, "parked", Some("session_expired")) => {
            ContinuityRefusal::FreshConsent
        }
        (409, "parked", Some("session_uncertain")) => ContinuityRefusal::Parked,
        (401, "unauthorized", None) | (403, "forbidden", None) => ContinuityRefusal::Authorization,
        (503, "authority_unavailable", None) => ContinuityRefusal::Uncertain,
        (401 | 403, code, None) if generic_authorization_code(code) => {
            ContinuityRefusal::Authorization
        }
        _ => ContinuityRefusal::Invalid,
    }
}

/// Only continuity has structured issuer refusals. Other hosted enrollment
/// calls retain their existing error behavior and never inspect these codes.
pub(super) fn post_continuity(
    issuer: &str,
    path: &str,
    bearer: &str,
    body: Value,
) -> Result<Value> {
    let bind = path == "/v1/hosted-cadence/continuity/bind";
    let uncertain = || {
        if bind {
            Error::unknown("hosted continuity binding may have committed")
        } else {
            ContinuityRefusal::Uncertain.error()
        }
    };
    let config = ureq::Agent::config_builder()
        .timeout_global(Some(Duration::from_secs(20)))
        .http_status_as_error(false)
        .max_redirects(0)
        .proxy(None)
        .build();
    let response = ureq::Agent::new_with_config(config)
        .post(format!("{issuer}{path}"))
        .header("Authorization", format!("Bearer {bearer}"))
        .send_json(body)
        .map_err(|_| uncertain())?;
    let status = response.status().as_u16();
    if (300..400).contains(&status) {
        return Err(if bind {
            uncertain()
        } else {
            reject("Hosted continuity issuer redirect refused")
        });
    }
    if status != 200 && !matches!(status, 401 | 403 | 404 | 409 | 503) {
        return Err(if bind {
            uncertain()
        } else {
            ContinuityRefusal::Invalid.error()
        });
    }
    let mut bytes = Vec::new();
    response
        .into_body()
        .as_reader()
        .take(MAX_RESPONSE + 1)
        .read_to_end(&mut bytes)
        .map_err(|_| uncertain())?;
    if bytes.len() as u64 > MAX_RESPONSE {
        return Err(if bind {
            uncertain()
        } else {
            ContinuityRefusal::Invalid.error()
        });
    }
    if status == 404 && !bind {
        return Err(reject("This issuer does not serve hosted continuity"));
    }
    if status != 200 {
        let refusal = continuity_refusal(status, &bytes);
        return Err(
            if bind
                && matches!(
                    refusal,
                    ContinuityRefusal::Uncertain | ContinuityRefusal::Invalid
                )
            {
                uncertain()
            } else {
                refusal.error()
            },
        );
    }
    serde_json::from_slice(&bytes).map_err(|_| {
        if bind {
            uncertain()
        } else {
            ContinuityRefusal::Invalid.error()
        }
    })
}
