//! Hosted web, account image, support, and endpoint requests.

use std::fs::OpenOptions;
use std::io::Read;
use std::os::unix::fs::{MetadataExt, OpenOptionsExt};
use std::path::Path;
use std::time::{Duration, Instant};

use serde_json::Value;

use super::http::request_timeout;
use super::protocol::{AUTH_TIMEOUT, CALL_TIMEOUT, MAX_BODY, WAKE_TIMEOUT_DEFAULT};
use super::reply::{classify, refusal_error, Verdict};
use super::session::{
    load_credential, private_lock, read_credential_metadata, renew_credential_locked,
    renewed_credential, valid_capabilities, Credential, CredentialPurpose, SKEW,
};
use super::{
    now, reject, valid_id, valid_token, AccountImageIdentity, AccountImageOperation,
    AccountImageResponse, RemoteTarget, WebIdentity, WebResponse,
};
use crate::error::{Error, Result};
use crate::remote_auth::auth_dir;

impl AccountImageIdentity {
    pub fn target(&self) -> RemoteTarget {
        RemoteTarget {
            identity: None,
            org: self.org.clone(),
            endpoint: self.audience.clone(),
            org_id: self.organization_id.clone(),
        }
    }
}

fn account_image_identity_from(
    target: &RemoteTarget,
    cred: &Credential,
) -> Result<AccountImageIdentity> {
    crate::proto::identifier(&target.org, "saved account")?;
    let at = now()?;
    let issuer = cred.issuer.as_deref().filter(|s| !s.is_empty());
    let subject = cred.subject_id.as_deref().filter(|s| valid_id(s));
    let (Some(issuer), Some(subject)) = (issuer, subject) else {
        return Err(reject(
            "saved account identity is missing or expired — run `cadence login` again",
        ));
    };
    if cred.organization_slug.as_deref() != Some(target.org.as_str())
        || cred.organization_id != target.org_id
        || cred.audience != target.endpoint
        || !valid_capabilities(&cred.capabilities)
    {
        return Err(reject(
            "saved account identity does not match its selected destination",
        ));
    }
    // A renewable record must stay renewable: never downgrade a malformed,
    // removed or replaced session to an old access-only approval.
    let (session_id, absolute_expires_at) = match &cred.cli_session {
        Some(session) => {
            if !session.session_id.strip_prefix("hcs_").is_some_and(|id| {
                id.len() == 36 && id.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')
            }) || session.generation == 0
                || !valid_token(&session.refresh_token, "hcr_")
                || session.device_label.is_empty()
                || session.device_label.len() > 120
                || session.idle_expires_at <= at
                || session.absolute_expires_at <= at
                || session.idle_expires_at > session.absolute_expires_at
            {
                return Err(reject(
                    "saved renewable account identity is invalid or expired",
                ));
            }
            (session.session_id.clone(), session.absolute_expires_at)
        }
        None if cred.expires_at > at.saturating_add(SKEW) && cred.pending.is_none() => {
            use sha2::{Digest, Sha256};
            // Internal non-secret lineage for a login with no issuer credential
            // id. A replacement bearer changes the source, never its authority.
            (
                format!(
                    "access-sha256:{:x}",
                    Sha256::digest(cred.access_token.as_bytes())
                ),
                cred.expires_at,
            )
        }
        None => {
            return Err(reject(
                "saved account login expired — run `cadence login` again",
            ));
        }
    };
    Ok(AccountImageIdentity {
        org: target.org.clone(),
        organization_id: cred.organization_id.clone(),
        audience: cred.audience.clone(),
        issuer: issuer.to_owned(),
        subject_id: subject.to_owned(),
        session_id,
        absolute_expires_at,
    })
}

/// Saved remote destinations from the CLI org registry. This read-only view
/// deliberately ignores `selected` and CADENCE_ORG: inventory is not selection
/// or authority. Each row still has to pass private credential identity checks.
pub fn account_image_targets() -> Result<Vec<RemoteTarget>> {
    let dir = auth_dir(None)?;
    let path = dir
        .parent()
        .ok_or_else(|| reject("saved org registry directory unavailable"))?
        .join("orgs.json");
    let file = match OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(path)
    {
        Ok(file) => file,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(error) => return Err(error.into()),
    };
    let meta = file.metadata()?;
    if !meta.is_file() || meta.uid() != unsafe { libc::geteuid() } || meta.len() > 65536 {
        return Err(reject(
            "saved org registry must be a bounded owned regular file",
        ));
    }
    let mut raw = Vec::new();
    file.take(65537).read_to_end(&mut raw)?;
    if raw.len() > 65536 {
        return Err(reject("saved org registry exceeds 64 KiB"));
    }
    let registry: Value =
        serde_json::from_slice(&raw).map_err(|_| reject("invalid saved org registry"))?;
    let rows = registry["connections"]
        .as_array()
        .ok_or_else(|| reject("invalid saved org registry"))?;
    let mut targets = Vec::new();
    let mut names = std::collections::HashSet::new();
    for row in rows {
        let org = row["selection"]["org"]
            .as_str()
            .ok_or_else(|| reject("saved org name is missing"))?;
        crate::proto::identifier(org, "saved org")?;
        if !names.insert(org) {
            return Err(reject("duplicate saved org"));
        }
        match row["destination"]["mode"].as_str() {
            Some("local") => continue,
            Some("remote") => {}
            _ => return Err(reject("invalid saved org destination")),
        }
        let endpoint = row["destination"]["endpoint"]
            .as_str()
            .ok_or_else(|| reject("saved org audience is missing"))?;
        let org_id = row["destination"]["org_id"]
            .as_str()
            .filter(|id| valid_id(id))
            .ok_or_else(|| reject("saved org workspace is missing"))?;
        targets.push(RemoteTarget {
            identity: None,
            org: org.to_owned(),
            endpoint: endpoint.to_owned(),
            org_id: org_id.to_owned(),
        });
    }
    targets.sort_by(|a, b| a.org.cmp(&b.org));
    Ok(targets)
}

/// Offline discovery only: no renewal, default lookup or account request.
/// The target is the already selected saved org, not a billing authority.
pub fn account_image_identity(target: &RemoteTarget) -> Result<AccountImageIdentity> {
    crate::proto::identifier(&target.org, "saved account")?;
    let dir = auth_dir(None)?;
    // Writers atomically replace the private file. Offline discovery must
    // never wait on a login lock held across renewal/network I/O.
    let identity = account_image_identity_from(target, &read_credential_metadata(&dir, target)?)?;
    crate::remote_enrollment::validate_account_image_destination(
        &dir,
        &identity.issuer,
        &identity.audience,
    )?;
    Ok(identity)
}

/// Custody owns renewal and the fixed image HTTP operation. The source lock
/// serializes logout/replacement with the entire operation, not only refresh.
/// Check the frozen identity BEFORE any renewal POST and again afterwards.
pub fn account_image_request(
    identity: &AccountImageIdentity,
    operation: AccountImageOperation,
    timeout_secs: u64,
) -> Result<AccountImageResponse> {
    crate::proto::identifier(&identity.org, "saved account")?;
    if !(1..=120).contains(&timeout_secs) {
        return Err(reject(
            "account image timeout is outside the supported bound",
        ));
    }
    let deadline = Instant::now() + Duration::from_secs(timeout_secs);
    let dir = auth_dir(None)?;
    let target = identity.target();
    let _lock = private_lock(&dir, &identity.org, deadline)?;
    let cred = load_credential(&dir, &target)?;
    if account_image_identity_from(&target, &cred)? != *identity {
        return Err(reject(
            "saved account source changed; frozen image authority is stale",
        ));
    }
    crate::remote_enrollment::validate_account_image_destination(
        &dir,
        &identity.issuer,
        &identity.audience,
    )?;
    if cred.cli_session.is_some() {
        renew_credential_locked(
            &dir,
            &target,
            deadline,
            cred,
            CredentialPurpose::Cli,
            crate::remote_enrollment::cli_session_post_detailed,
        )?;
    }
    let cred = load_credential(&dir, &target)?;
    if account_image_identity_from(&target, &cred)? != *identity {
        return Err(reject("saved account source changed during renewal"));
    }
    crate::remote_enrollment::account_image_send(
        &dir,
        &identity.issuer,
        &identity.audience,
        &cred.access_token,
        operation,
        deadline,
    )
}

/// Verify the stored credential for `target` and return its identity. Fails
/// closed when the credential has no issuer, expired, or was minted for
/// another workspace or audience.
/// Read-only local guard for a command whose requests go through the
/// daemon: the saved credential must exist and be current, but renewal
/// belongs to the daemon. The refusal text is the pre-cutover web path's.
pub fn web_credential_saved(target: &RemoteTarget) -> Result<()> {
    let dir = auth_dir(None)?;
    load_credential(&dir, target).map(|_| ())
}

pub fn web_identity(target: &RemoteTarget) -> Result<WebIdentity> {
    let dir = auth_dir(None).map_err(|_| {
        reject("remote credential directory is unavailable — set HOME or XDG_CONFIG_HOME")
    })?;
    let deadline = Instant::now() + Duration::from_secs(WAKE_TIMEOUT_DEFAULT);
    let cred = renewed_credential(&dir, target, deadline)?;
    let issuer = cred.issuer.clone().ok_or_else(|| {
        reject("the stored login has no pinned issuer — run `cadence login --web` again")
    })?;
    Ok(WebIdentity {
        org: target.org.clone(),
        organization_id: cred.organization_id.clone(),
        audience: cred.audience.clone(),
        issuer,
    })
}

/// One bounded web request. `headers` carry only the web contract's own
/// headers (`X-Workspace-Id`, `X-Content-Sha256`, `Content-Type`); a bearer
/// or envelope is never taken from the caller.
pub fn web_request(
    target: &RemoteTarget,
    scope: &str,
    method: &str,
    path: &str,
    headers: &[(&str, String)],
    body: Option<&[u8]>,
    wake_timeout: u64,
) -> Result<WebResponse> {
    if !matches!(scope, "web.read" | "web.prepare") {
        return Err(reject("web request scope is not allowed"));
    }
    let dir = auth_dir(None).map_err(|_| {
        reject("remote credential directory is unavailable — set HOME or XDG_CONFIG_HOME")
    })?;
    let deadline = Instant::now() + Duration::from_secs(wake_timeout);
    let cred = renewed_credential(&dir, target, deadline)?;
    if !cred.capabilities.iter().any(|c| c == scope) {
        return Err(reject(format!(
            "this login for '{}' lacks {scope} — run `cadence login --web` for that workspace",
            target.org
        )));
    }
    // `/v1/web-sites` is a platform route on the public issuer. Board hosts are
    // answered by the board catch-all before any `/v1` route, so the board
    // audience is never sent a web request. The issuer is the one the saved,
    // renewed credential was minted by; it is never taken from an argument.
    let issuer = cred.issuer.clone().ok_or_else(|| {
        reject("the stored login has no pinned issuer — run `cadence login --web` again")
    })?;
    let (status, body) = crate::remote_enrollment::web_issuer_request(
        &dir,
        &issuer,
        crate::remote_enrollment::WebRequest {
            method,
            path,
            bearer: &cred.access_token,
            headers,
            body,
        },
        deadline,
    )?;
    Ok(WebResponse { status, body })
}

/// Unwrap the server envelope: `data` on `ok:true`, else a stable refusal
/// carrying the server's own `error.code` (never the raw body).
pub fn web_envelope(response: WebResponse) -> Result<Value> {
    let body = response
        .body
        .ok_or_else(|| reject("remote web answer was not JSON"))?;
    if body["ok"] == Value::Bool(true) {
        return Ok(body["data"].clone());
    }
    let code = body["error"]["code"].as_str().unwrap_or("unavailable");
    if response.status == 409 && body["ok"] == Value::Bool(false) && code == "revision_conflict" {
        return Err(Error::invalid(
            "revision_conflict",
            format!("remote web request refused ({} {code})", response.status),
        ));
    }
    let message = match response.status {
        401 | 403 if code == "unauthorized" || code == "forbidden" => {
            "the remote refused the credential — run `cadence login` again"
        }
        _ => "remote web request refused",
    };
    Err(Error::rejected(format!(
        "{message} ({} {code})",
        response.status
    )))
}

fn endpoint_request_once(
    target: &RemoteTarget,
    cred: &Credential,
    method: &str,
    path: &str,
    body: Option<&Value>,
    deadline: Instant,
) -> Result<(u16, Option<u64>, Option<Value>)> {
    let origin = target.endpoint.trim_end_matches('/');
    let url = format!("{origin}{path}");
    let timeout = request_timeout(deadline, CALL_TIMEOUT)?;
    let builder = ureq::Agent::config_builder()
        .timeout_global(Some(timeout))
        .http_status_as_error(false)
        .max_redirects(0)
        .proxy(None);
    let agent = crate::issuer_transport::agent(builder);
    let bearer = format!("Bearer {}", cred.access_token);
    let response = match method {
        "GET" => agent
            .get(&url)
            .header("Authorization", &bearer)
            .call()
            .map_err(|_| Error::unknown("remote endpoint request failed; outcome uncertain"))?,
        "POST" => {
            let payload = serde_json::to_vec(body.unwrap_or(&Value::Object(Default::default())))
                .map_err(|_| reject("unable to encode endpoint request body"))?;
            agent
                .post(&url)
                .header("Authorization", &bearer)
                .header("Content-Type", "application/json")
                .send(&payload[..])
                .map_err(|_| Error::unknown("remote endpoint request failed; outcome uncertain"))?
        }
        _ => return Err(reject("unsupported endpoint HTTP method")),
    };
    let status = response.status().as_u16();
    let retry_after = response
        .headers()
        .get("retry-after")
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.parse::<u64>().ok());
    let mut bytes = Vec::new();
    response
        .into_body()
        .as_reader()
        .take(MAX_BODY + 1)
        .read_to_end(&mut bytes)
        .map_err(|_| Error::unknown("remote endpoint answer could not be read"))?;
    if bytes.len() as u64 > MAX_BODY {
        return Err(Error::unknown("remote endpoint answer exceeded size limit"));
    }
    Ok((status, retry_after, serde_json::from_slice(&bytes).ok()))
}

/// A support request goes directly to the selected hosted workspace using its
/// saved login. It is never sent through the issue relay or retried implicitly.
pub fn support_request(
    target: &RemoteTarget,
    method: &str,
    suffix: &str,
    body: Option<&Value>,
    timeout_secs: u64,
) -> Result<Value> {
    let dir = auth_dir(None).map_err(|_| {
        reject("remote credential directory is unavailable — set HOME or XDG_CONFIG_HOME")
    })?;
    support_request_in(&dir, target, method, suffix, body, timeout_secs)
}

pub(super) fn support_request_in(
    dir: &Path,
    target: &RemoteTarget,
    method: &str,
    suffix: &str,
    body: Option<&Value>,
    timeout_secs: u64,
) -> Result<Value> {
    if !matches!(method, "GET" | "POST")
        || !suffix
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"/-?=&_".contains(&b))
    {
        return Err(reject("invalid support request"));
    }
    let org = target
        .org_id
        .bytes()
        .map(|b| {
            if b.is_ascii_alphanumeric() || b"-._~".contains(&b) {
                (b as char).to_string()
            } else {
                format!("%{b:02X}")
            }
        })
        .collect::<String>();
    let path = format!("/__platform/hosted-cadence/{org}/support-cases{suffix}");
    let deadline = Instant::now()
        .checked_add(Duration::from_secs(timeout_secs))
        .ok_or_else(|| reject("invalid wake timeout"))?;
    let cred = renewed_credential(dir, target, deadline)?;
    if !valid_token(&cred.access_token, "hct_") {
        return Err(reject("invalid remote credential"));
    }
    let (status, _, answer) = endpoint_request_once(target, &cred, method, &path, body, deadline)?;
    if status == 501 {
        return Err(reject("this workspace's server does not support support cases yet; update the server first (nothing was saved)"));
    }
    if (method == "POST" && status == 201) || (method == "GET" && status == 200) {
        return answer.filter(Value::is_object).ok_or_else(|| {
            Error::unknown("support response was invalid; the request may have been saved")
        });
    }
    if method == "POST" && (status >= 500 || (200..300).contains(&status)) {
        return Err(Error::unknown(
            "support request outcome is unknown; repeat only with the same --request-id and input",
        ));
    }
    let code = answer
        .as_ref()
        .and_then(|v| v.get("error"))
        .and_then(|v| v.get("code"))
        .and_then(Value::as_str)
        .filter(|s| {
            !s.is_empty()
                && s.len() <= 80
                && s.bytes()
                    .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_')
        })
        .unwrap_or("request_failed");
    Err(reject(format!(
        "support request refused (HTTP {status}, {code})"
    )))
}

/// CAD-2094: owner-only `/api/endpoints/*` request to a hosted tenant board
/// using the renewed `hct_` bearer token (never cookies or cross-origin headers).
pub fn endpoint_request(
    target: &RemoteTarget,
    method: &str,
    path: &str,
    body: Option<&Value>,
    wake_timeout: u64,
    note: impl Fn(&str),
) -> Result<Value> {
    let dir = auth_dir(None).map_err(|_| {
        reject("remote credential directory is unavailable — set HOME or XDG_CONFIG_HOME")
    })?;
    endpoint_request_in(&dir, target, method, path, body, wake_timeout, note)
}

pub(crate) fn endpoint_request_in(
    dir: &Path,
    target: &RemoteTarget,
    method: &str,
    path: &str,
    body: Option<&Value>,
    wake_timeout: u64,
    note: impl Fn(&str),
) -> Result<Value> {
    if !matches!(method, "GET" | "POST") {
        return Err(reject("unsupported endpoint HTTP method"));
    }
    if !path.starts_with("/api/endpoints")
        || path.contains("..")
        || path
            .bytes()
            .any(|b| b.is_ascii_whitespace() || b.is_ascii_control())
    {
        return Err(reject("endpoint request path is invalid"));
    }
    let deadline = Instant::now()
        .checked_add(Duration::from_secs(wake_timeout))
        .ok_or_else(|| reject("invalid wake timeout"))?;
    let waking = || {
        Error::busy_coded(
            "waking",
            format!(
                "org '{}' is still waking after {}s — retry, or pass a larger --wake-timeout",
                target.org, wake_timeout
            ),
        )
    };
    loop {
        request_timeout(deadline, AUTH_TIMEOUT).map_err(|_| waking())?;
        let cred = renewed_credential(dir, target, deadline)?;
        if !valid_token(&cred.access_token, "hct_") {
            return Err(reject("invalid remote credential"));
        }
        if !cred.capabilities.is_empty() && !cred.capabilities.iter().any(|c| c == "cli.write") {
            return Err(reject(
                "endpoint commands need the cli.write capability, which this remote login lacks — nothing was sent",
            ));
        }
        let (status, retry_after, answer) =
            endpoint_request_once(target, &cred, method, path, body, deadline)?;
        if status == 501 || (status == 404 && answer.is_none()) {
            return Err(reject(format!(
                "this workspace's server does not serve `/api/endpoints` yet (HTTP {status})"
            )));
        }
        if status == 200 && answer.as_ref().is_some_and(|v| v.is_object()) {
            return Ok(answer.unwrap_or(Value::Null));
        }
        match classify(status, retry_after, answer) {
            Verdict::Done(Ok(value)) => return Ok(value),
            Verdict::Done(Err(error)) => return Err(error),
            Verdict::Conflict(value) => return Err(refusal_error(status, Some(&value))),
            Verdict::Waking(wait) => {
                let remaining = deadline
                    .checked_duration_since(Instant::now())
                    .filter(|r| !r.is_zero())
                    .ok_or_else(waking)?;
                if wait >= remaining {
                    return Err(waking());
                }
                note(&format!("waking {}… ({}s)", target.org, wait.as_secs()));
                std::thread::sleep(wait);
            }
        }
    }
}
