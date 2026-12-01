//! Saved hosted credentials, coordinated renewal, and session status.

use std::fs::{self, File, OpenOptions};
use std::io::{Read, Write};
use std::os::fd::AsRawFd;
use std::os::unix::fs::{MetadataExt, OpenOptionsExt};
use std::path::Path;
use std::time::{Duration, Instant, UNIX_EPOCH};

use base64::Engine;
use serde_json::{json, Value};
use sha2::{Digest, Sha256};

use super::reply::two_factor_refusal_code;
#[cfg(any(test, feature = "ops-test-support"))]
use super::CREDENTIAL_WAITING;
use super::{
    now, reject, valid_id, valid_token, AssignmentCoordinationGuard, AssignmentCoordinationLock,
    CliIdentityPin, CliMaterial, RemoteTarget,
};
use crate::error::{Error, Result};
use crate::remote_auth::auth_dir;

const SESSION_VERSION: &str = "hosted-cadence-cli-session.v1";
/// Every capability this client knows. A stored login holds a subset that
/// includes `cli.read` and `cli.write` (the default login); a renewal keeps
/// exactly the stored set, so a CLI-only login stays CLI-only.
const CAPABILITIES: &[&str] = &[
    "cli.read",
    "cli.write",
    "wiki.read",
    "wiki.write",
    "web.read",
    "web.prepare",
    // CAD-1586: settings management scopes are opt-in like wiki — an
    // existing login without them stays valid for every other verb.
    "settings.read",
    "settings.write",
    // CAD-1946: opt-in like settings — the operator's merge approval.
    "audit.approve",
    // CAD-1922: the first run's one sign-in/registration grant may carry the
    // optional owner-only `billing.read`. Recognizing the scope here keeps
    // renewal's exact-equality check working for a grant that includes it;
    // it is never added to an ordinary login and `billing.cancel` is never
    // recognized (it can only be minted by the separate owner action).
    "billing.read",
];
pub(super) const RENEW_BEFORE: u64 = 60;
pub(super) const SKEW: u64 = 5;
const RENEWAL_WAIT: Duration = Duration::from_secs(20);

#[derive(Clone, serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct CliSession {
    pub(super) session_id: String,
    pub(super) refresh_token: String,
    pub(super) generation: u64,
    pub(super) device_label: String,
    pub(super) idle_expires_at: u64,
    pub(super) absolute_expires_at: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) actor_mode: Option<String>,
}

#[derive(Clone, serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct PendingRenewal {
    pub(super) operation_id: String,
    pub(super) expected_generation: u64,
}

/// Legacy credential fields remain readable; only new grants have the immutable
/// identity and renewable-session fields needed to refresh.
#[derive(Clone)]
pub(super) struct Credential {
    pub(super) organization_id: String,
    pub(super) organization_slug: Option<String>,
    pub(super) audience: String,
    pub(super) issuer: Option<String>,
    pub(super) subject_id: Option<String>,
    pub(super) capabilities: Vec<String>,
    pub(super) access_token: String,
    pub(super) expires_at: u64,
    pub(super) cli_session: Option<CliSession>,
    pub(super) pending: Option<PendingRenewal>,
}

/// Read the stored `hct_` for `target` from `dir` (the remote-auth dir).
/// The file must still name exactly this org's workspace and endpoint — a
/// credential recorded for another org is never sent to this host (contract
/// I1). Expired means "run `cadence login` again", not retry.
pub(super) fn private_directory(dir: &Path) -> Result<()> {
    let meta = match fs::symlink_metadata(dir) {
        Ok(meta) => meta,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            return Err(reject(
                "no remote credential directory — run `cadence login` first; nothing was sent",
            ));
        }
        Err(error) => return Err(error.into()),
    };
    if !meta.is_dir() || meta.uid() != unsafe { libc::geteuid() } || meta.mode() & 0o077 != 0 {
        return Err(reject(
            "remote credential directory must be owned by you, mode 0700, and not a symlink",
        ));
    }
    Ok(())
}

/// Command use retains the legacy access-only expiry refusal. Offline status
/// reads the same validated metadata without treating expiry as corrupt storage.
/// The capabilities the saved credential for `target` carries (CAD-2213).
///
/// Read-only and best-effort: a caller uses this to explain a refusal it
/// already has, never to authorize anything. An unreadable credential yields
/// an empty set rather than an error that would replace the real one.
pub fn saved_capabilities(target: &RemoteTarget) -> Vec<String> {
    let Ok(dir) = crate::remote_auth::auth_dir(None) else {
        return Vec::new();
    };
    load_credential(&dir, target)
        .map(|cred| cred.capabilities)
        .unwrap_or_default()
}

pub(super) fn load_credential(dir: &Path, target: &RemoteTarget) -> Result<Credential> {
    let cred = read_credential_metadata(dir, target)?;
    if cred.cli_session.is_none() && cred.expires_at <= now()? {
        return Err(reject(
            "the remote credential has expired — run `cadence login` again",
        ));
    }
    Ok(cred)
}

pub(super) fn read_credential_metadata(dir: &Path, target: &RemoteTarget) -> Result<Credential> {
    private_directory(dir)?;
    let path = dir.join(format!("cli-{}.json", target.org));
    let file = OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW)
        .open(&path)
        .map_err(|_| {
            reject(format!(
                "no remote credential for org '{}' — run `cadence login --issuer \
                 <issuer> --org {} --slug {}` first",
                target.org, target.org_id, target.org
            ))
        })?;
    let meta = file.metadata()?;
    if !meta.is_file()
        || meta.uid() != unsafe { libc::geteuid() }
        || meta.mode() & 0o077 != 0
        || meta.len() > 8192
    {
        return Err(reject(
            "remote credential must be a small private owned regular file",
        ));
    }
    let mut raw = Vec::new();
    file.take(8193).read_to_end(&mut raw)?;
    let body: Value =
        serde_json::from_slice(&raw).map_err(|_| reject("invalid remote credential"))?;
    let object = body
        .as_object()
        .ok_or_else(|| reject("invalid remote credential"))?;
    let allowed = [
        "version",
        "organization_id",
        "organization_slug",
        "audience",
        "issuer",
        "subject_id",
        "capabilities",
        "requested_capabilities",
        "access_token",
        "expires_at",
        "cli_session",
        "pending_renewal",
    ];
    if ![
        "version",
        "organization_id",
        "audience",
        "access_token",
        "expires_at",
    ]
    .iter()
    .all(|key| object.contains_key(*key))
        || object.keys().any(|key| !allowed.contains(&key.as_str()))
        || body["version"] != "hosted-cadence-auth.v1"
    {
        return Err(reject("invalid remote credential"));
    }
    let cred = Credential {
        organization_id: body["organization_id"]
            .as_str()
            .ok_or_else(|| reject("invalid remote credential"))?
            .to_owned(),
        organization_slug: body
            .get("organization_slug")
            .and_then(Value::as_str)
            .map(str::to_owned),
        audience: body["audience"]
            .as_str()
            .ok_or_else(|| reject("invalid remote credential"))?
            .to_owned(),
        issuer: body
            .get("issuer")
            .and_then(Value::as_str)
            .map(str::to_owned),
        subject_id: body
            .get("subject_id")
            .and_then(Value::as_str)
            .map(str::to_owned),
        capabilities: body
            .get("capabilities")
            .and_then(Value::as_array)
            .map(|a| {
                a.iter()
                    .filter_map(Value::as_str)
                    .map(str::to_owned)
                    .collect()
            })
            .unwrap_or_default(),
        access_token: body["access_token"]
            .as_str()
            .ok_or_else(|| reject("invalid remote credential"))?
            .to_owned(),
        expires_at: body["expires_at"]
            .as_u64()
            .ok_or_else(|| reject("invalid remote credential"))?,
        cli_session: body
            .get("cli_session")
            .filter(|v| !v.is_null())
            .cloned()
            .map(serde_json::from_value)
            .transpose()
            .map_err(|_| reject("invalid renewable CLI session"))?,
        pending: body
            .get("pending_renewal")
            .filter(|v| !v.is_null())
            .cloned()
            .map(serde_json::from_value)
            .transpose()
            .map_err(|_| reject("invalid pending CLI renewal"))?,
    };
    if cred.organization_id != target.org_id || cred.audience != target.endpoint {
        return Err(reject(
            "the stored credential belongs to a different workspace or host; \
             it is never sent to another destination — run `cadence login` again",
        ));
    }
    if let Some(identity) = &target.identity {
        if identity.subject_id.is_empty()
            || identity.issuer.is_empty()
            || cred.subject_id.as_deref() != Some(identity.subject_id.as_str())
            || cred.issuer.as_deref() != Some(identity.issuer.as_str())
        {
            return Err(reject(
                "saved login changed member or issuer; the original assignment identity was retained",
            ));
        }
    }
    if !valid_token(&cred.access_token, "hct_") {
        return Err(reject("invalid remote credential"));
    }
    Ok(cred)
}

#[doc(hidden)]
pub fn assignment_coordination_lock(
    dir: &Path,
    lock: AssignmentCoordinationLock<'_>,
    deadline: Instant,
) -> Result<AssignmentCoordinationGuard> {
    let (name, observe_assignment_wait) = match lock {
        AssignmentCoordinationLock::Ledger => (std::borrow::Cow::Borrowed("local-assign"), false),
        AssignmentCoordinationLock::Assignment {
            organization,
            assignment,
        } => {
            let mut key = Sha256::new();
            key.update((organization.len() as u64).to_be_bytes());
            key.update(organization.as_bytes());
            key.update(assignment.as_bytes());
            (format!("local-reassign-{:x}", key.finalize()).into(), true)
        }
        AssignmentCoordinationLock::EventConfig => {
            (std::borrow::Cow::Borrowed("hosted-event-config"), false)
        }
        AssignmentCoordinationLock::EventInbox => {
            (std::borrow::Cow::Borrowed("hosted-event-inbox"), false)
        }
        AssignmentCoordinationLock::WorkspaceOwner { organization } => {
            if organization.contains('/') || organization.contains('\0') {
                return Err(reject("invalid workspace coordination identity"));
            }
            (format!("hosted-workspace-{organization}").into(), false)
        }
    };
    Ok(AssignmentCoordinationGuard {
        _file: private_lock_inner(dir, &name, deadline, observe_assignment_wait)?,
    })
}

pub(crate) fn private_lock(dir: &Path, slug: &str, deadline: Instant) -> Result<File> {
    private_lock_inner(dir, slug, deadline, false)
}

fn private_lock_inner(
    dir: &Path,
    slug: &str,
    deadline: Instant,
    #[cfg_attr(not(any(test, feature = "ops-test-support")), allow(unused_variables))]
    observe_assignment_wait: bool,
) -> Result<File> {
    private_directory(dir)?;

    let file = OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .mode(0o600)
        .custom_flags(libc::O_NOFOLLOW)
        .open(dir.join(format!(".cli-{slug}.lock")))?;
    let meta = file.metadata()?;
    if !meta.is_file() || meta.uid() != unsafe { libc::geteuid() } || meta.mode() & 0o077 != 0 {
        return Err(reject(
            "remote credential lock must be a private owned file",
        ));
    }
    loop {
        if unsafe { libc::flock(file.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) } == 0 {
            return Ok(file);
        }
        #[cfg(any(test, feature = "ops-test-support"))]
        if observe_assignment_wait {
            CREDENTIAL_WAITING.with(|observer| {
                if let Some(sender) = observer.borrow_mut().take() {
                    let _ = sender.send(());
                }
            });
        }
        if Instant::now() >= deadline {
            return Err(Error::busy_coded(
                "timeout",
                "remote credential lock deadline elapsed",
            ));
        }
        std::thread::sleep(
            Duration::from_millis(10).min(deadline.saturating_duration_since(Instant::now())),
        );
    }
}

pub(super) fn save_credential(dir: &Path, slug: &str, cred: &Credential) -> Result<()> {
    private_directory(dir)?;
    let path = dir.join(format!("cli-{slug}.json"));
    match fs::symlink_metadata(&path) {
        Ok(meta)
            if meta.is_file()
                && meta.uid() == unsafe { libc::geteuid() }
                && meta.mode() & 0o077 == 0 => {}
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
        _ => {
            return Err(reject(
                "remote credential destination must be a private owned regular file",
            ));
        }
    }
    let mut random = [0u8; 16];
    getrandom::fill(&mut random)
        .map_err(|_| reject("unable to create remote credential temporary path"))?;
    let tmp = dir.join(format!(
        ".cli-{slug}.tmp-{}-{}",
        std::process::id(),
        base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(random)
    ));
    let body = serde_json::json!({"version":"hosted-cadence-auth.v1","organization_id":cred.organization_id,
        "organization_slug":cred.organization_slug,"audience":cred.audience,"issuer":cred.issuer,
        "subject_id":cred.subject_id,"capabilities":cred.capabilities,"access_token":cred.access_token,
        "expires_at":cred.expires_at,"cli_session":cred.cli_session,"pending_renewal":cred.pending});
    let mut file = OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .custom_flags(libc::O_NOFOLLOW)
        .open(&tmp)
        .map_err(|_| reject("remote credential temporary path refused"))?;
    let result = (|| {
        file.write_all(
            &serde_json::to_vec(&body).map_err(|_| reject("cannot encode remote credential"))?,
        )?;
        file.sync_all()?;
        fs::rename(&tmp, &path)?;
        File::open(dir)?.sync_all()?;
        Ok(())
    })();
    if result.is_err() {
        let _ = fs::remove_file(tmp);
    }
    result
}

pub(super) fn renewed_credential(
    dir: &Path,
    target: &RemoteTarget,
    deadline: Instant,
) -> Result<Credential> {
    renewed_credential_with(
        dir,
        target,
        deadline,
        crate::remote_enrollment::cli_session_post_detailed,
    )
}

/// The renewal state machine (lock, load, due check, pending persist, POST,
/// validate, save) with the issuer POST injected. Production passes the real
/// `cli_session_post`; tests pass a closure that answers in place of the wire
/// call, after the real pre-send checks, which live inside `cli_session_post`.
pub(super) fn renewed_credential_with(
    dir: &Path,
    target: &RemoteTarget,
    deadline: Instant,
    post: impl FnOnce(
        &Path,
        &str,
        &str,
        &str,
        Value,
        Instant,
    ) -> Result<crate::remote_enrollment::IssuerAnswer>,
) -> Result<Credential> {
    renewed_credential_for(dir, target, deadline, CredentialPurpose::Cli, post)
}

/// CAD-1853: rotate a login that carries the cloud-agent scopes. A board
/// login without those scopes is not cloud consent. An older grant of
/// exactly the three cloud scopes still renews.
fn renewed_cloud_credential_with(
    dir: &Path,
    target: &RemoteTarget,
    deadline: Instant,
    post: impl FnOnce(
        &Path,
        &str,
        &str,
        &str,
        Value,
        Instant,
    ) -> Result<crate::remote_enrollment::IssuerAnswer>,
) -> Result<Credential> {
    renewed_credential_for(dir, target, deadline, CredentialPurpose::CloudAgent, post)
}

/// The cloud transport boundary's custody: rotate the saved cloud-purpose
/// login when it is due and return the credential whose token is actually
/// sent. Not due means no wire call. The lock is taken here, so the frozen
/// owner and the saved consent are re-read after any concurrent replacement.
fn renewed_cloud_credential(dir: &Path, target: &RemoteTarget) -> Result<Credential> {
    renewed_cloud_credential_with(
        dir,
        target,
        Instant::now() + RENEWAL_WAIT,
        crate::remote_enrollment::cli_session_post_detailed,
    )
}

/// What a cloud send actually uses: the saved cloud-purpose login, rotated
/// under its own purpose only when renewal is due. A login with no renewable
/// session, or one whose access token is still fresh, is used as it is — a
/// grant this purpose may not rotate (say, one saved without enrollment
/// authority) can still serve the scope it carries until it expires. Once
/// renewal is due the strict purpose rule decides, so an unrecognized grant
/// is refused instead of being sent with an expired token.
pub(super) fn cloud_send_credential(
    dir: &Path,
    target: &RemoteTarget,
    cred: Credential,
) -> Result<Credential> {
    let at = now()?;
    if cred.cli_session.is_none()
        || (cred.pending.is_none() && cred.expires_at > at.saturating_add(RENEW_BEFORE))
    {
        return Ok(cred);
    }
    renewed_cloud_credential(dir, target)
}

fn renewed_credential_for(
    dir: &Path,
    target: &RemoteTarget,
    deadline: Instant,
    purpose: CredentialPurpose,
    post: impl FnOnce(
        &Path,
        &str,
        &str,
        &str,
        Value,
        Instant,
    ) -> Result<crate::remote_enrollment::IssuerAnswer>,
) -> Result<Credential> {
    let _lock = private_lock(dir, &target.org, deadline)?;
    if Instant::now() >= deadline {
        return Err(Error::busy_coded(
            "timeout",
            "remote command deadline elapsed before session renewal",
        ));
    }
    let cred = load_credential(dir, target)?;
    renew_credential_locked(dir, target, deadline, cred, purpose, post)
}

/// Caller holds the source lock, including any frozen-identity check.
pub(super) fn renew_credential_locked(
    dir: &Path,
    target: &RemoteTarget,
    deadline: Instant,
    mut cred: Credential,
    purpose: CredentialPurpose,
    post: impl FnOnce(
        &Path,
        &str,
        &str,
        &str,
        Value,
        Instant,
    ) -> Result<crate::remote_enrollment::IssuerAnswer>,
) -> Result<Credential> {
    let at = now()?;
    // Cloud renewal checks the saved scopes even while the access token is
    // fresh, so a board login is never rotated as cloud consent. The CLI
    // purpose keeps the legacy tolerance: a login without a renewable
    // session is refused only once renewal is actually due.
    if purpose == CredentialPurpose::CloudAgent && !purpose.admits(&cred.capabilities) {
        return Err(purpose_refusal(purpose));
    }
    let due = cred.pending.is_some() || cred.expires_at <= at.saturating_add(RENEW_BEFORE);
    if !due {
        return Ok(cred);
    }
    let Some(session) = cred.cli_session.clone() else {
        return Err(purpose_refusal(purpose));
    };
    let issuer = cred.issuer.as_deref().ok_or_else(|| {
        reject(format!(
            "renewable session issuer missing — run `{}` again",
            purpose.login_hint()
        ))
    })?;
    if cred.organization_slug.as_deref() != Some(target.org.as_str())
        || cred.subject_id.as_deref().is_none_or(|s| !valid_id(s))
        || !purpose.admits(&cred.capabilities)
        || session.idle_expires_at <= at
        || session.absolute_expires_at <= at
        || session.idle_expires_at > session.absolute_expires_at
        || session.session_id.strip_prefix("hcs_").is_none_or(|v| {
            v.len() != 36 || !v.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')
        })
        || !valid_token(&session.refresh_token, "hcr_")
        || session.device_label.is_empty()
        || session.device_label.len() > 120
        || session.generation == 0
    {
        return Err(purpose_refusal(purpose));
    }
    let pending = match cred.pending.clone() {
        Some(pending) => pending,
        None => {
            let mut random = [0u8; 32];
            getrandom::fill(&mut random)
                .map_err(|_| reject("unable to create renewal operation"))?;
            let operation_id = format!(
                "op_{}",
                base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(random)
            );
            let pending = PendingRenewal {
                operation_id,
                expected_generation: session.generation,
            };
            crate::remote_enrollment::validate_cli_session_pin(dir, issuer)?;
            cred.pending = Some(pending.clone());
            save_credential(dir, &target.org, &cred)?;
            pending
        }
    };
    if pending.expected_generation != session.generation
        || !valid_operation_id(&pending.operation_id)
    {
        return Err(reject(
            "pending CLI renewal is inconsistent — run `cadence login` again",
        ));
    }
    let request = serde_json::json!({"version":SESSION_VERSION,"session_id":session.session_id,
        "operation_id":pending.operation_id,"expected_generation":pending.expected_generation,
        "organization_id":cred.organization_id,"organization_slug":target.org,"audience":cred.audience,
        "subject_id":cred.subject_id,"device_label":session.device_label,"capabilities":cred.capabilities});
    let request_deadline = deadline.min(Instant::now() + RENEWAL_WAIT);
    let answer = post(
        dir,
        issuer,
        "/v1/hosted-cadence/cli-session/renew",
        &session.refresh_token,
        request,
        request_deadline,
    )?;
    if answer.status != 200 {
        return Err(renewal_refusal(
            answer.status,
            &answer.body,
            answer.correlation.as_ref(),
        ));
    }
    let body = answer.body;
    validate_renewal_response(&body, &cred, target, &pending)?;
    let next = serde_json::from_value::<CliSession>(body["cli_session"].clone())
        .map_err(|_| reject("remote renewal returned invalid session metadata"))?;
    cred.access_token = body["credential"]["access_token"]
        .as_str()
        .unwrap()
        .to_owned();
    cred.expires_at = body["credential"]["expires_at"].as_u64().unwrap();
    cred.cli_session = Some(next);
    cred.pending = None;
    save_credential(dir, &target.org, &cred)?;
    Ok(cred)
}

/// CAD-1434: renewal's separate adapter. The issuer's renewal route answers
/// `{error:"<code>"}` (AOS `cli-session.ts`), not the gateway envelope, so it
/// has its own reader. Only the issuer's terminal refresh-grant refusals ask
/// for a fresh login. Anything else (a transient 503, a malformed answer) keeps
/// the saved login and pending operation for a later retry, with no consent.
pub(super) fn renewal_refusal(
    status: u16,
    body: &Value,
    correlation: Option<&crate::remote_enrollment::IssuerCorrelation>,
) -> Error {
    // The issuer's id is shown only when the header was valid (see
    // `issuer_correlation`). It is a support reference, never an authority.
    let request = correlation
        .map(|c| format!(" (issuer request {})", c.request_id))
        .unwrap_or_default();
    let raw_code = body.get("error").and_then(Value::as_str);
    if let Some(code) = two_factor_refusal_code(status, raw_code) {
        reject(format!(
            "the workspace requires two-factor authentication ({code}) — complete two-factor setup or verification in the browser and run `cadence login` again{request}"
        ))
    } else if renewal_session_ended(status, body) {
        reject(format!(
            "the renewable CLI session was rejected by the issuer — run `cadence login` again{request}"
        ))
    } else {
        reject(format!(
            "remote CLI session renewal is not complete (HTTP {status}); your saved login \
             is kept, retry the command later{request}"
        ))
    }
}

/// The issuer's terminal refresh-grant refusals: the one proof a fresh login
/// is the remedy for a renewal that did not complete.
pub(super) fn renewal_session_ended(status: u16, body: &Value) -> bool {
    let code = body.get("error").and_then(Value::as_str);
    matches!(
        (status, code.unwrap_or_default()),
        (401, "invalid_token") | (400, "invalid_grant")
    ) || two_factor_refusal_code(status, code).is_some()
}

pub(super) fn validate_renewal_response(
    body: &Value,
    prior: &Credential,
    target: &RemoteTarget,
    pending: &PendingRenewal,
) -> Result<()> {
    let top = body
        .as_object()
        .ok_or_else(|| reject("remote renewal returned invalid response"))?;
    let allowed = [
        "version",
        "organization_id",
        "organization_slug",
        "audience",
        "principal",
        "capabilities",
        "credential",
        "cli_session",
    ];
    let old_session = prior
        .cli_session
        .as_ref()
        .ok_or_else(|| reject("missing prior CLI session"))?;
    if top.keys().any(|key| !allowed.contains(&key.as_str()))
        || !(top.len() == 7 || top.len() == 8)
        || ![
            "version",
            "organization_id",
            "audience",
            "principal",
            "capabilities",
            "credential",
            "cli_session",
        ]
        .iter()
        .all(|key| top.contains_key(*key))
        || body["version"] != "hosted-cadence-auth.v1"
        || body["organization_id"] != prior.organization_id
        || body
            .get("organization_slug")
            .is_some_and(|v| v.as_str() != Some(target.org.as_str()))
        || body["audience"] != target.endpoint
        || !exact_object(&body["principal"], &["kind", "current_role", "subject_id"])
        || body["principal"]["kind"] != "user"
        || body["principal"]["current_role"]
            .as_str()
            .is_none_or(|role| !crate::remote_enrollment::human_workspace_role(role))
        || body["principal"]["subject_id"].as_str() != prior.subject_id.as_deref()
        || !same_capabilities_json(&body["capabilities"], &prior.capabilities)
        || !exact_object(
            &body["credential"],
            &[
                "credential_id",
                "access_token",
                "token_type",
                "issued_at",
                "expires_at",
                "renewal",
            ],
        )
        || body["credential"]["token_type"] != "Bearer"
        || body["credential"]["renewal"] != "reexchange"
        || body["credential"]["credential_id"]
            .as_str()
            .is_none_or(|v| !valid_id(v))
        || body["credential"]["access_token"]
            .as_str()
            .is_none_or(|v| !valid_token(v, "hct_"))
        || !valid_renewed_cli_session_shape(&body["cli_session"], old_session.actor_mode.as_deref())
        || body["cli_session"]["session_id"] != old_session.session_id
        || body["cli_session"]["generation"].as_u64() != pending.expected_generation.checked_add(1)
        || body["cli_session"]["device_label"] != old_session.device_label
        || body["cli_session"]["refresh_token"]
            .as_str()
            .is_none_or(|v| !valid_token(v, "hcr_") || v == old_session.refresh_token)
    {
        return Err(reject("remote renewal identity or scope mismatch"));
    }
    let issued = body["credential"]["issued_at"]
        .as_u64()
        .ok_or_else(|| reject("invalid renewed credential"))?;
    let expires = body["credential"]["expires_at"]
        .as_u64()
        .ok_or_else(|| reject("invalid renewed credential"))?;
    let at = now()?;
    if issued > at.saturating_add(SKEW)
        || expires <= at
        || expires <= issued
        || expires - issued > 300
    {
        return Err(reject("remote renewal returned an invalid access expiry"));
    }
    let metadata = &body["cli_session"];
    if !valid_renewed_cli_session_shape(metadata, old_session.actor_mode.as_deref())
        || metadata["idle_expires_at"]
            .as_u64()
            .is_none_or(|t| t <= at || t > old_session.absolute_expires_at)
        || metadata["absolute_expires_at"] != old_session.absolute_expires_at
    {
        return Err(reject("remote renewal returned invalid session expiry"));
    }
    Ok(())
}

fn valid_renewed_cli_session_shape(value: &Value, prior_actor_mode: Option<&str>) -> bool {
    let Some(map) = value.as_object() else {
        return false;
    };
    let required = [
        "session_id",
        "refresh_token",
        "generation",
        "device_label",
        "idle_expires_at",
        "absolute_expires_at",
    ];
    if !required.iter().all(|key| map.contains_key(*key))
        || map
            .keys()
            .any(|key| !required.contains(&key.as_str()) && key != "actor_mode")
    {
        return false;
    }
    match map.get("actor_mode") {
        None => prior_actor_mode.is_none(),
        Some(Value::String(mode)) if matches!(mode.as_str(), "human" | "assistant") => {
            prior_actor_mode.is_none_or(|prior| prior == mode.as_str())
        }
        Some(_) => false,
    }
}

/// CAD-1853: which saved consent a renewal may rotate. The purpose comes
/// from the caller's boundary, never from the credential's contents, so a
/// cloud-only grant is never rotated into CLI authority and a CLI login is
/// never rotated as cloud consent.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum CredentialPurpose {
    /// The default CLI/wiki/settings login: the CLI pair is required.
    Cli,
    /// A login that carries [`crate::remote_enrollment::CLOUD_AGENT_LOGIN_SCOPES`].
    /// That is the board login plus those scopes, or an older grant of
    /// exactly those three.
    CloudAgent,
}

impl CredentialPurpose {
    fn login_hint(self) -> &'static str {
        match self {
            CredentialPurpose::Cli => "cadence login",
            CredentialPurpose::CloudAgent => "cadence login --cloud-agent",
        }
    }

    /// Known, unique capabilities this purpose may renew. The renewal
    /// response must still match the saved set exactly; this predicate is
    /// what refuses a saved consent that purpose may never rotate.
    fn admits(self, values: &[String]) -> bool {
        match self {
            CredentialPurpose::Cli => valid_capabilities(values),
            CredentialPurpose::CloudAgent => {
                let scopes = crate::remote_enrollment::CLOUD_AGENT_LOGIN_SCOPES;
                let once = |scope: &str| {
                    values
                        .iter()
                        .filter(|value| value.as_str() == scope)
                        .count()
                        == 1
                };
                scopes.iter().all(|scope| once(scope))
                    && (values.len() == scopes.len() || valid_capabilities(values))
            }
        }
    }
}

fn purpose_refusal(purpose: CredentialPurpose) -> Error {
    match purpose {
        CredentialPurpose::Cli => {
            reject("renewable CLI session is invalid or expired — run `cadence login` again")
        }
        CredentialPurpose::CloudAgent => reject(
            "the saved login does not carry the cloud-agent scopes, or its renewable \
             session is invalid or expired — run `cadence login <slug> --cloud-agent` again",
        ),
    }
}

/// The issuer's own text for a renewal that did not complete, so a terminal
/// refusal stays actionable.
fn renewal_message(error: &Error) -> String {
    match error {
        Error::Rejected(text) | Error::Internal(text) => text.clone(),
        _ => "the saved cloud login could not be renewed, so nothing was sent".to_string(),
    }
}

/// A READ whose saved cloud consent could not be renewed has proved no
/// current read authority: the cloud rows are withheld and the rest of the
/// page stays. Nothing was sent, so this is never an uncertain send outcome.
pub(super) fn cloud_renewal_withheld(error: Error) -> Error {
    Error::gate_coded("cloud_agent_unavailable", renewal_message(&error))
}

/// A SEND (or an enrollment) whose saved cloud consent could not be renewed
/// never reached the contract. It is a DEFINITE refusal — `cloud_agent_unavailable`
/// would classify the operation as a possibly-accepted send and strand it as
/// unknown, blocking the conversation until a readback of a turn that never
/// existed settles it.
pub(super) fn cloud_renewal_refused(error: Error) -> Error {
    Error::gate_coded("cloud_agent_authority_missing", renewal_message(&error))
}

/// Known, unique capabilities that include the CLI pair. Wiki, web,
/// settings and the optional first-run `billing.read` are optional. The
/// cloud-agent scopes are optional too, and only as the whole set: one or
/// two of them is not a login this client rotates.
pub(super) fn valid_capabilities(values: &[String]) -> bool {
    let once = |c: &str| values.iter().filter(|v| v.as_str() == c).count() == 1;
    let cloud = crate::remote_enrollment::CLOUD_AGENT_LOGIN_SCOPES;
    let cloud_present = cloud.iter().filter(|scope| once(scope)).count();
    let known = |scope: &str| CAPABILITIES.contains(&scope) || cloud.contains(&scope);
    values.iter().all(|v| known(v.as_str()))
        && values
            .iter()
            .enumerate()
            .all(|(i, v)| !values[..i].contains(v))
        && once("cli.read")
        && once("cli.write")
        && (cloud_present == 0 || cloud_present == cloud.len())
}
pub(super) fn same_capabilities_json(value: &Value, expected: &[String]) -> bool {
    value.as_array().is_some_and(|values| {
        values.len() == expected.len()
            && expected.iter().all(|item| {
                values
                    .iter()
                    .filter(|v| v.as_str() == Some(item.as_str()))
                    .count()
                    == 1
            })
    })
}
pub(super) fn exact_object(value: &Value, keys: &[&str]) -> bool {
    value.as_object().is_some_and(|object| {
        object.len() == keys.len() && keys.iter().all(|key| object.contains_key(*key))
    })
}
fn valid_operation_id(value: &str) -> bool {
    value.strip_prefix("op_").is_some_and(|s| {
        (32..=80).contains(&s.len())
            && s.bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"_-".contains(&b))
    })
}

/// CAD-1434: local-only credential state for `org list`/`org inspect`. It reads
/// the stored credential with no network call and never returns a token. The
/// result is a claim about what this machine holds, not about live connectivity
/// or permission: `renewable` means the saved refresh session can be used on
/// the next command; the server still decides each operation.
pub fn local_status(target: &RemoteTarget) -> Value {
    match auth_dir(None) {
        Ok(dir) => local_status_at(&dir, target),
        Err(_) => json!({"state": "unavailable", "live_verified": false}),
    }
}

/// CAD-1988: the documented `auth status` object for one hosted workspace and
/// the exit code a status read should carry. Local only; no network call.
pub fn status_report(dir: &Path, target: &RemoteTarget) -> (Value, i32) {
    let report = local_status_at(dir, target);
    let code = match report["state"].as_str() {
        Some("renewable" | "access_valid_until_expiry") => 0,
        _ => 1,
    };
    (report, code)
}

/// `local_status` with the credential dir injectable, so tests never touch the
/// real config directory. Only a missing file is absence. A permission or I/O
/// error is `unavailable`, never a claim that no credential exists.
pub(super) fn local_status_at(dir: &Path, target: &RemoteTarget) -> Value {
    let path = dir.join(format!("cli-{}.json", target.org));
    let meta = match fs::symlink_metadata(&path) {
        Ok(meta) => meta,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            return json!({"state": "no_credential", "live_verified": false});
        }
        Err(_) => {
            return json!({"state": "unavailable", "live_verified": false,
                "note": "the local credential store cannot be inspected; check its permissions"});
        }
    };
    let cred = match read_credential_metadata(dir, target) {
        Ok(cred) => cred,
        // Malformed, foreign or unreadable storage is a local problem, never
        // proof of absence or of server-side revocation.
        Err(_) => {
            return json!({"state": "invalid_local_credential", "live_verified": false,
                "note": "the saved credential cannot be read; run `cadence login` again"});
        }
    };
    let at = now().unwrap_or(0);
    let scopes: Vec<&str> = cred.capabilities.iter().map(String::as_str).collect();
    let mut out = json!({
        "scopes": scopes,
        "access_expires_at": cred.expires_at,
        "live_verified": false,
        // Local observation only: when this machine last wrote the credential
        // file. It is not a server renewal result and proves no health.
        "stored_at": meta
            .modified()
            .ok()
            .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
            .map(|d| d.as_secs()),
        "observed_at": at,
    });
    // Session expiry is reported whether or not the session is still live, so
    // the reader sees exactly why a renewal is no longer possible.
    if let Some(session) = cred.cli_session.as_ref() {
        out["session_idle_expires_at"] = json!(session.idle_expires_at);
        out["session_absolute_expires_at"] = json!(session.absolute_expires_at);
        out["pending_renewal"] = json!(cred.pending.is_some());
    }
    let state = match cred.cli_session.as_ref() {
        Some(session) if session.idle_expires_at > at && session.absolute_expires_at > at => {
            "renewable"
        }
        Some(_) => "reauthentication_required",
        None if cred.expires_at > at => "access_valid_until_expiry",
        None => "reauthentication_required",
    };
    out["state"] = json!(state);
    out
}

pub(super) fn identity_of(cred: &Credential, target: &RemoteTarget) -> Result<CliIdentityPin> {
    let issuer = cred
        .issuer
        .clone()
        .filter(|value| !value.trim().is_empty())
        .ok_or_else(|| {
            reject(format!(
                "the saved cloud login for org '{}' records no verified issuer — run \
                 `cadence login --cloud-agent` again; nothing was sent",
                target.org
            ))
        })?;
    let subject_id = cred
        .subject_id
        .clone()
        .filter(|value| !value.trim().is_empty())
        .ok_or_else(|| {
            reject(
                "the saved cloud login records no verified subject id — run \
                 `cadence login --cloud-agent` again; nothing was sent",
            )
        })?;
    if cred.organization_id != target.org_id || cred.audience != target.endpoint {
        return Err(reject(
            "the saved credential does not name this exact workspace; nothing was sent",
        ));
    }
    Ok(CliIdentityPin { subject_id, issuer })
}

/// Revoke one remote device/workspace session before removing its protected
/// local authority. A failed or offline issuer request leaves the record intact.
pub fn logout(dir: &Path, target: &RemoteTarget) -> Result<i32> {
    let deadline = Instant::now() + RENEWAL_WAIT;
    let _lock = private_lock(dir, &target.org, deadline)?;
    let cred = load_credential(dir, target)?;
    let session = cred.cli_session.as_ref().ok_or_else(|| {
        reject("no renewable CLI session for this workspace — run `cadence login` once")
    })?;
    let issuer = cred
        .issuer
        .as_deref()
        .ok_or_else(|| reject("renewable session issuer missing"))?;
    let unknown = || {
        Error::unknown(format!(
            "remote revocation of session {} for org {} is unknown; local authority is retained. \
             Reconcile by retrying `cadence auth logout --org {}` with this same saved session",
            session.session_id, target.org, target.org
        ))
    };
    let (status, body) = crate::remote_enrollment::cli_session_post(
        dir,
        issuer,
        "/v1/hosted-cadence/cli-session/revoke",
        &session.refresh_token,
        serde_json::json!({"version":SESSION_VERSION,"session_id":session.session_id}),
        deadline.min(Instant::now() + RENEWAL_WAIT),
    )
    .map_err(|error| {
        if error.kind() == "unknown" {
            unknown()
        } else {
            error
        }
    })?;
    if matches!(status, 400 | 401 | 403) {
        return Err(reject(
            "remote device revocation was refused; local authority retained",
        ));
    }
    if status != 200
        || !exact_object(&body, &["version", "status", "session_id"])
        || body["version"] != SESSION_VERSION
        || body["status"] != "revoked"
        || body["session_id"] != session.session_id
    {
        return Err(unknown());
    }
    let path = dir.join(format!("cli-{}.json", target.org));
    let meta = fs::symlink_metadata(&path)?;
    if !meta.is_file() || meta.uid() != unsafe { libc::geteuid() } || meta.mode() & 0o077 != 0 {
        return Err(reject(
            "remote credential changed during logout; local authority retained",
        ));
    }
    fs::remove_file(path)?;
    File::open(dir)?.sync_all()?;
    println!("Remote CLI session revoked for {}", target.org);
    Ok(0)
}

/// The live hosted CLI bearer for `target`, renewed when it is due.
/// The subject and issuer come from the stored login, not from the caller.
pub fn cli_material(dir: &Path, target: &RemoteTarget) -> Result<CliMaterial> {
    cli_material_until(dir, target, Instant::now() + Duration::from_secs(20))
}

/// Same saved-login renewal as [`cli_material`], bounded by the caller's
/// total deadline. The deadline covers lock, refresh, and return; it does
/// not start a second clock.
pub fn cli_material_until(
    dir: &Path,
    target: &RemoteTarget,
    deadline: Instant,
) -> Result<CliMaterial> {
    let cred = renewed_credential(dir, target, deadline)?;
    if !valid_token(&cred.access_token, "hct_") {
        return Err(reject("invalid remote credential"));
    }
    Ok(CliMaterial {
        access_token: cred.access_token,
        subject_id: cred.subject_id,
        issuer: cred.issuer,
    })
}
