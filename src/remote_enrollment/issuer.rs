use super::migration::is_upload_id;
use super::storage::private_dir;
use super::{
    origin, reject, ACCESS_INGRESS, ALLOW_TEST_HTTP, HOSTED_LOGIN_ISSUER, MAX_RESPONSE,
    MAX_SUBMISSIONS_RESPONSE, TRUSTED_ISSUER,
};
use crate::{Error, Result};
use serde::Deserialize;
use serde_json::Value;
use std::fs::{self, OpenOptions};
use std::io::Read;
use std::os::unix::fs::{MetadataExt, OpenOptionsExt};
use std::path::Path;
use std::time::{Duration, Instant};

/// Name the exact file and the exact commands. `echo` rather than `printf '%s\n'`,
/// because the `\n` would be doubled in the JSON a refusal prints, and pasting that
/// writes a literal backslash-n into the pin. `printed_command` keeps backslashes out
/// of the values, so `echo` writes them unchanged.
pub(super) fn missing_pin_remedy(issuer: &str, file: &Path) -> String {
    use crate::printed_command::{arg, path_arg, shown};
    match (arg(issuer), path_arg(file)) {
        (Some(issuer), Some(path)) => format!(
            "Trusted issuer pin is missing. Create it yourself, then retry: \
             echo {issuer} > {path} && chmod 600 {path}"
        ),
        (Some(issuer), None) => format!(
            "Trusted issuer pin is missing. Create {} yourself with {issuer} as its only line, \
             mode 600, then retry (this path cannot be printed as a safe command)",
            shown(file)
        ),
        (None, _) => format!(
            "Trusted issuer pin is missing. Create {} yourself with the issuer as its only line, \
             mode 600, then retry (this issuer cannot be printed as a safe command)",
            shown(file)
        ),
    }
}

/// The operator must establish this independent trust pin before a service
/// credential is ever transmitted. Enrollment never creates it.
pub(super) fn require_trusted_issuer(dir: &Path, issuer: &str) -> Result<()> {
    private_dir(dir, false)?;
    let file = match OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW)
        .open(dir.join(TRUSTED_ISSUER))
    {
        Ok(file) => file,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            // The pin is the operator's independent trust decision — the CLI
            // never creates it.
            return Err(Error::rejected(missing_pin_remedy(
                issuer,
                &dir.join(TRUSTED_ISSUER),
            )));
        }
        // Anything else (a symlink the O_NOFOLLOW refused, EACCES, a dangling
        // path component) is a refusal, not "missing": never print a write
        // command against a path that may resolve somewhere else.
        Err(error) => {
            return Err(Error::rejected(format!(
                "Trusted issuer pin at '{}' cannot be opened ({error}) — it must \
                 be a regular file you own, mode 0600, not a symlink",
                dir.join(TRUSTED_ISSUER).display()
            )));
        }
    };
    let meta = file.metadata()?;
    if !meta.is_file() || meta.uid() != unsafe { libc::geteuid() } || meta.mode() & 0o077 != 0 {
        return Err(reject("Trusted issuer pin must be a private owned file"));
    }
    let mut bytes = Vec::new();
    file.take(2049).read_to_end(&mut bytes)?;
    let text = std::str::from_utf8(&bytes).map_err(|_| reject("Invalid trusted issuer pin"))?;
    let pinned = text.strip_suffix('\n').unwrap_or(text);
    if pinned.len() > 2048 || origin(pinned, ALLOW_TEST_HTTP)?.as_str() != issuer {
        return Err(reject("Issuer differs from operator trust pin"));
    }
    Ok(())
}

pub(super) fn require_login_issuer(dir: &Path, issuer: &str) -> Result<()> {
    if issuer == HOSTED_LOGIN_ISSUER {
        private_dir(dir, true)?;
        match fs::symlink_metadata(dir.join(TRUSTED_ISSUER)) {
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(()),
            // A present or inaccessible pin must be validated; only genuine
            // absence permits the compiled hosted issuer default.
            _ => require_trusted_issuer(dir, issuer)?,
        }
        return Ok(());
    }
    require_trusted_issuer(dir, issuer)
}

/// Optional ingress credential. This is a Cloudflare Access pass for the
/// pinned issuer only, never an AgenticOS identity or a board credential.
#[derive(Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct AccessIngress {
    pub(super) issuer: String,
    pub(super) client_id: String,
    pub(super) client_secret: String,
}

fn access_header(value: &str) -> bool {
    !value.is_empty() && value.len() <= 512 && value.bytes().all(|b| b.is_ascii_graphic())
}

pub(super) fn read_access_ingress(dir: &Path, issuer: &str) -> Result<Option<AccessIngress>> {
    private_dir(dir, false)?;
    let file = match OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW)
        .open(dir.join(ACCESS_INGRESS))
    {
        Ok(file) => file,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(_) => return Err(reject("Hosted Access ingress configuration cannot be read")),
    };
    let meta = file.metadata()?;
    if !meta.is_file() || meta.uid() != unsafe { libc::geteuid() } || meta.mode() & 0o077 != 0 {
        return Err(reject(
            "Hosted Access ingress configuration must be a private owned file",
        ));
    }
    let mut bytes = Vec::new();
    file.take(2049).read_to_end(&mut bytes)?;
    if bytes.len() > 2048 {
        return Err(reject("Hosted Access ingress configuration is too large"));
    }
    let access: AccessIngress = serde_json::from_slice(&bytes)
        .map_err(|_| reject("Invalid hosted Access ingress configuration"))?;
    if origin(&access.issuer, ALLOW_TEST_HTTP)?.as_str() != issuer
        || !access_header(&access.client_id)
        || !access_header(&access.client_secret)
    {
        return Err(reject(
            "Hosted Access ingress configuration differs from pinned issuer",
        ));
    }
    Ok(Some(access))
}

pub(super) fn confirm_access_ingress(
    dir: &Path,
    issuer: &str,
    expected: &Option<AccessIngress>,
) -> Result<()> {
    require_trusted_issuer(dir, issuer)?;
    confirm_access_ingress_config(dir, issuer, expected)
}

pub(super) fn confirm_login_access_ingress(
    dir: &Path,
    issuer: &str,
    expected: &Option<AccessIngress>,
) -> Result<()> {
    require_login_issuer(dir, issuer)?;
    confirm_access_ingress_config(dir, issuer, expected)
}

/// Session lifecycle calls use the same exact issuer pin and Access ingress
/// checks as device login, before and after every outbound request.
pub fn validate_cli_session_pin(dir: &Path, issuer: &str) -> Result<()> {
    let issuer = origin(issuer, false)?;
    private_dir(dir, false)?;
    let access = read_access_ingress(dir, &issuer)?;
    confirm_login_access_ingress(dir, &issuer, &access)
}

pub fn cli_session_post(
    dir: &Path,
    issuer: &str,
    path: &str,
    bearer: &str,
    body: Value,
    deadline: Instant,
) -> Result<(u16, Value)> {
    let answer = cli_session_post_detailed(dir, issuer, path, bearer, body, deadline)?;
    Ok((answer.status, answer.body))
}

/// The issuer's correlation headers, read only when they are exactly the values
/// the AOS renewal route emits (`x-cadence-hop: issuer` and a UUID id). They are
/// diagnostic only: they never authorize anything and never change a status.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct IssuerCorrelation {
    pub(crate) request_id: String,
}

/// Test-only: run the production header validator on values a fake issuer would
/// send. The production send and the tests share this one validator.
#[cfg(test)]
pub(crate) fn correlation_from_header_values(
    hop: Option<&str>,
    request_id: Option<&str>,
) -> Option<IssuerCorrelation> {
    let mut headers = ureq::http::HeaderMap::new();
    if let Some(hop) = hop {
        headers.insert("x-cadence-hop", hop.parse().ok()?);
    }
    if let Some(id) = request_id {
        headers.insert("x-cadence-request-id", id.parse().ok()?);
    }
    issuer_correlation(&headers)
}

/// One renewal or revoke answer: the status, the parsed body, and the safe
/// correlation when the issuer sent a valid one. `correlation` is `None` for an
/// old issuer, for a malformed header, or for a success answer that carries none.
pub(crate) struct IssuerAnswer {
    pub(crate) status: u16,
    pub(crate) body: Value,
    pub(crate) correlation: Option<IssuerCorrelation>,
}

/// Read the AOS issuer's correlation headers. Only `x-cadence-hop: issuer` and a
/// bounded lowercase-or-uppercase UUID id are accepted; any other value is
/// dropped, so no arbitrary header text reaches a message or a log.
fn issuer_correlation(headers: &ureq::http::HeaderMap) -> Option<IssuerCorrelation> {
    let hop = headers.get("x-cadence-hop")?.to_str().ok()?;
    if hop != "issuer" {
        return None;
    }
    let id = headers.get("x-cadence-request-id")?.to_str().ok()?;
    let shaped = id.len() == 36
        && id.bytes().enumerate().all(|(i, b)| match i {
            8 | 13 | 18 | 23 => b == b'-',
            _ => b.is_ascii_hexdigit(),
        });
    shaped.then(|| IssuerCorrelation {
        request_id: id.to_owned(),
    })
}

/// The production renewal or revoke POST, returning the status, body and the
/// validated issuer correlation. Only renewal reads the correlation; the legacy
/// `cli_session_post` discards it.
pub(crate) fn cli_session_post_detailed(
    dir: &Path,
    issuer: &str,
    path: &str,
    bearer: &str,
    body: Value,
    deadline: Instant,
) -> Result<IssuerAnswer> {
    cli_session_post_with(
        dir,
        issuer,
        path,
        bearer,
        body,
        deadline,
        send_issuer_request,
    )
}

/// The production wire call: strict TLS, no redirects, no proxy, bounded
/// timeout. It is the only transport a real renewal can use.
fn send_issuer_request(
    url: &str,
    bearer: &str,
    access: Option<&AccessIngress>,
    body: &Value,
    timeout: Duration,
) -> Result<(u16, Vec<u8>, Option<IssuerCorrelation>)> {
    let builder = ureq::Agent::config_builder()
        .timeout_global(Some(timeout))
        .http_status_as_error(false)
        .max_redirects(0)
        .proxy(None);
    let mut request = crate::issuer_transport::agent(builder)
        .post(url)
        .header("Authorization", &format!("Bearer {bearer}"));
    if let Some(access) = access {
        request = request
            .header("CF-Access-Client-Id", &access.client_id)
            .header("CF-Access-Client-Secret", &access.client_secret);
    }
    let response = request
        .send_json(body)
        .map_err(|_| reject("Hosted CLI session request failed"))?;
    let status = response.status().as_u16();
    // Read the correlation headers before the body is consumed.
    let correlation = issuer_correlation(response.headers());
    let mut bytes = Vec::new();
    response
        .into_body()
        .as_reader()
        .take(MAX_RESPONSE + 1)
        .read_to_end(&mut bytes)?;
    Ok((status, bytes, correlation))
}

/// `cli_session_post` with the wire call injected. Every check before the send
/// and every response guard after it are the production code; only the bytes
/// on the wire come from `send`. Production passes `send_issuer_request`.
/// Tests pass a closure, which is never reachable from config or environment.
pub(super) fn cli_session_post_with(
    dir: &Path,
    issuer: &str,
    path: &str,
    bearer: &str,
    body: Value,
    deadline: Instant,
    send: impl FnOnce(
        &str,
        &str,
        Option<&AccessIngress>,
        &Value,
        Duration,
    ) -> Result<(u16, Vec<u8>, Option<IssuerCorrelation>)>,
) -> Result<IssuerAnswer> {
    if !matches!(
        path,
        "/v1/hosted-cadence/cli-session/renew"
            | "/v1/hosted-cadence/cli-session/revoke"
            | "/v1/hosted-cadence/cli-session/actor-credential"
    ) {
        return Err(reject("Hosted CLI session path refused"));
    }
    let issuer = origin(issuer, false)?;
    private_dir(dir, false)?;
    require_login_issuer(dir, &issuer)?;
    let access = read_access_ingress(dir, &issuer)?;
    confirm_login_access_ingress(dir, &issuer, &access)?;
    let request_deadline = deadline.min(Instant::now() + Duration::from_secs(20));
    if Instant::now() >= request_deadline {
        return Err(Error::busy_coded(
            "timeout",
            "remote command deadline elapsed before session request",
        ));
    }
    let timeout = request_deadline.saturating_duration_since(Instant::now());
    let url = format!("{issuer}{path}");
    let after_send = |error: Error| {
        if path == "/v1/hosted-cadence/cli-session/revoke" {
            Error::unknown(
                "remote device revocation may have committed; local authority is retained",
            )
        } else {
            error
        }
    };
    let (status, bytes, correlation) =
        send(&url, bearer, access.as_ref(), &body, timeout).map_err(after_send)?;
    if (300..400).contains(&status) {
        return Err(after_send(reject("Hosted issuer redirect refused")));
    }
    if bytes.len() as u64 > MAX_RESPONSE {
        return Err(after_send(reject("Hosted issuer response too large")));
    }
    let value = serde_json::from_slice(&bytes)
        .map_err(|_| after_send(reject("Invalid hosted CLI session response")))?;
    confirm_login_access_ingress(dir, &issuer, &access).map_err(after_send)?;
    Ok(IssuerAnswer {
        status,
        body: value,
        correlation,
    })
}
/// The account image door uses the saved canonical board audience, never the
/// issuer's media origin. Trust remains the normal login trust; no media pin
/// or ingress credential is added (issuer-only Access secrets stay there).
pub(crate) fn validate_account_image_destination(
    dir: &Path,
    issuer: &str,
    audience: &str,
) -> Result<()> {
    origin(audience, ALLOW_TEST_HTTP)?;
    validate_cli_session_pin(dir, issuer)
}

pub(crate) fn account_image_send(
    dir: &Path,
    issuer: &str,
    audience: &str,
    bearer: &str,
    operation: crate::remote_cli::AccountImageOperation,
    deadline: Instant,
) -> Result<crate::remote_cli::AccountImageResponse> {
    use crate::remote_cli::{AccountImageOperation as Op, AccountImageResponse};
    const JSON_CAP: u64 = 256 * 1024;
    const ARTIFACT_CAP: u64 = 10 * 1024 * 1024;
    let segment = |value: &str| {
        (5..=84).contains(&value.len())
            && value.starts_with("med_")
            && value[4..]
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"_-".contains(&b))
    };
    let (path, submit, artifact) = match operation {
        Op::Quote => ("/__platform/media/price/image".to_owned(), None, false),
        Op::QuoteReference => (
            "/__platform/media/price/image?variant=image-to-image".to_owned(),
            None,
            false,
        ),
        Op::Submit {
            input,
            idempotency_key,
        } => {
            let object = input
                .as_object()
                .ok_or_else(|| reject("account image input must be an object"))?;
            let reference_edit = object.contains_key("references");
            let reference_ok = !reference_edit
                || (object["references"].as_array().is_some_and(|refs| {
                    refs.len() == 1
                        && refs[0].as_str().is_some_and(|reference| {
                            reference.split_once('.').is_some_and(|(job, digest)| {
                                segment(job)
                                    && digest.len() == 64
                                    && digest
                                        .bytes()
                                        .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
                            })
                        })
                }));
            if object.len() != if reference_edit { 5 } else { 4 }
                || !["model", "prompt", "aspectRatio", "max_charge_minor"]
                    .iter()
                    .all(|key| object.contains_key(*key))
                || !reference_ok
                || input["model"] != "openai/gpt-image-2.5"
                || input["prompt"].as_str().is_none_or(|p| p.trim().is_empty())
                || input["aspectRatio"] != "1:1"
                || input["max_charge_minor"]
                    .as_u64()
                    .is_none_or(|n| !(1..=1_000_000_000).contains(&n))
                || !(8..=128).contains(&idempotency_key.len())
                || !idempotency_key
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b"_-".contains(&b))
            {
                return Err(reject(
                    "account image submit is outside the reviewed image contract",
                ));
            }
            let bytes =
                serde_json::to_vec(&input).map_err(|_| reject("invalid account image input"))?;
            if bytes.len() as u64 > JSON_CAP {
                return Err(reject("account image input exceeds 256 KiB"));
            }
            (
                "/__platform/media/image".to_owned(),
                Some((bytes, idempotency_key)),
                false,
            )
        }
        Op::Job { job_id } if segment(&job_id) => {
            (format!("/__platform/media/jobs/{job_id}"), None, false)
        }
        Op::Artifact { reference } => {
            let valid = reference.split_once('.').is_some_and(|(job, digest)| {
                segment(job)
                    && digest.len() == 64
                    && digest
                        .bytes()
                        .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
            });
            if !valid {
                return Err(reject("account image artifact reference refused"));
            }
            (
                format!("/__platform/media/artifacts/{reference}"),
                None,
                true,
            )
        }
        _ => return Err(reject("account image job reference refused")),
    };
    validate_account_image_destination(dir, issuer, audience)?;
    let end = deadline
        .min(Instant::now() + std::time::Duration::from_secs(if artifact { 60 } else { 20 }));
    if Instant::now() >= end {
        return Err(Error::busy_coded(
            "timeout",
            "account image operation deadline elapsed",
        ));
    }
    let agent = issuer_agent(
        ureq::Agent::config_builder()
            .timeout_global(Some(end.saturating_duration_since(Instant::now())))
            .http_status_as_error(false)
            .max_redirects(0)
            .proxy(None),
    );
    let url = format!("{audience}{path}");
    let authorization = format!("Bearer {bearer}");
    let mut response = match submit {
        Some((bytes, key)) => agent
            .post(&url)
            .header("Authorization", &authorization)
            .header("Content-Type", "application/json")
            .header("Idempotency-Key", &key)
            .send(bytes.as_slice()),
        None => agent
            .get(&url)
            .header("Authorization", &authorization)
            .call(),
    }
    .map_err(|_| reject("account image operation could not be confirmed"))?;
    let status = response.status().as_u16();
    if (300..400).contains(&status) {
        return Err(reject("account image redirect refused"));
    }
    let content_type = response
        .headers()
        .get("content-type")
        .and_then(|v| v.to_str().ok())
        .filter(|v| v.len() <= 128)
        .map(str::to_owned);
    let cap = if artifact && status == 200 {
        ARTIFACT_CAP
    } else {
        JSON_CAP
    };
    let mut bytes = Vec::new();
    response
        .body_mut()
        .as_reader()
        .take(cap + 1)
        .read_to_end(&mut bytes)?;
    if bytes.len() as u64 > cap {
        return Err(Error::invalid(
            "account_image_response_too_large",
            "account image response exceeds its operation bound",
        ));
    }
    validate_account_image_destination(dir, issuer, audience)?;
    if artifact && status == 200 {
        Ok(AccountImageResponse {
            status,
            body: None,
            content_type,
            bytes,
        })
    } else {
        let body = serde_json::from_slice(&bytes)
            .map_err(|_| reject("account image response was not JSON"))?;
        Ok(AccountImageResponse {
            status,
            body: Some(body),
            content_type: None,
            bytes: Vec::new(),
        })
    }
}

/// CAD-1429: one Publish Web management request to the verified PUBLIC
/// issuer, never to the board audience. Board hosts are answered by the board
/// catch-all before any `/v1` route, so `/v1/web-sites` must go to the issuer
/// origin the saved credential was minted by. The path namespace is exact, the
/// issuer is the one the caller verified (never a request argument), the
/// trusted-issuer pin and Access ingress are checked as for every issuer call,
/// and redirects are refused. Returns `(status, parsed JSON body)`.
///
/// One Publish Web management request: the verb, the namespace path, the
/// bearer, the contract headers and an optional body.
pub struct WebRequest<'a> {
    pub method: &'a str,
    pub path: &'a str,
    pub bearer: &'a str,
    pub headers: &'a [(&'a str, String)],
    pub body: Option<&'a [u8]>,
}

pub fn web_issuer_request(
    dir: &Path,
    issuer: &str,
    request: WebRequest<'_>,
    deadline: Instant,
) -> Result<(u16, Option<Value>)> {
    let WebRequest {
        method,
        path,
        bearer,
        headers,
        body,
    } = request;
    if !web_management_path(path) {
        return Err(reject("Publish Web path refused"));
    }
    let issuer = origin(issuer, ALLOW_TEST_HTTP)?;
    private_dir(dir, false)?;
    require_login_issuer(dir, &issuer)?;
    let access = read_access_ingress(dir, &issuer)?;
    confirm_login_access_ingress(dir, &issuer, &access)?;
    let request_deadline = web_request_deadline(method, path, Instant::now(), deadline);
    if Instant::now() >= request_deadline {
        return Err(Error::busy_coded(
            "timeout",
            "remote command deadline elapsed before the web request",
        ));
    }
    let config = ureq::Agent::config_builder()
        .timeout_global(Some(
            request_deadline.saturating_duration_since(Instant::now()),
        ))
        .http_status_as_error(false)
        .max_redirects(0)
        .proxy(None);
    let agent = issuer_agent(config);
    let url = format!("{issuer}{path}");
    let auth = format!("Bearer {bearer}");
    let failed_response = |message: &str| {
        if matches!(method, "POST" | "PUT") {
            Error::unknown("the hosted web mutation may have committed; reconcile its saved intent before retrying")
        } else {
            reject(message)
        }
    };
    let response = match (method, body) {
        ("GET", _) => {
            let mut request = agent.get(&url).header("Authorization", &auth);
            if let Some(access) = access.as_ref() {
                request = request
                    .header("CF-Access-Client-Id", &access.client_id)
                    .header("CF-Access-Client-Secret", &access.client_secret);
            }
            for (name, value) in headers {
                request = request.header(*name, value.as_str());
            }
            request.call()
        }
        (verb @ ("POST" | "PUT"), bytes) => {
            let builder = if verb == "PUT" {
                agent.put(&url)
            } else {
                agent.post(&url)
            };
            let mut request = builder.header("Authorization", &auth);
            if let Some(access) = access.as_ref() {
                request = request
                    .header("CF-Access-Client-Id", &access.client_id)
                    .header("CF-Access-Client-Secret", &access.client_secret);
            }
            for (name, value) in headers {
                request = request.header(*name, value.as_str());
            }
            match bytes {
                Some(bytes) => request.send(bytes),
                None => request.send_empty(),
            }
        }
        _ => return Err(reject("Publish Web method refused")),
    }
    .map_err(|_| failed_response("Hosted Publish Web request failed"))?;
    let status = response.status().as_u16();
    if (300..400).contains(&status) {
        return Err(failed_response("Hosted issuer redirect refused"));
    }
    let mut bytes = Vec::new();
    let limit = web_response_limit(path);
    response
        .into_body()
        .as_reader()
        .take(limit + 1)
        .read_to_end(&mut bytes)
        .map_err(|error| {
            if method == "GET" {
                error.into()
            } else {
                failed_response("Hosted issuer response could not be read")
            }
        })?;
    if bytes.len() as u64 > limit {
        return Err(failed_response("Hosted issuer response too large"));
    }
    confirm_login_access_ingress(dir, &issuer, &access).map_err(|error| {
        if method == "GET" {
            error
        } else {
            failed_response("Hosted issuer authorization pin changed")
        }
    })?;
    Ok((status, serde_json::from_slice(&bytes).ok()))
}

/// The only paths a Publish Web management request may name. The namespace is
/// `/v1/web-sites/`. Encoded separators are refused everywhere except one shape:
/// the upload-file route `/v1/web-sites/uploads/upl_<id>/files/<segment>`, whose
/// single segment must decode, once and canonically, to a safe artifact path
/// (for example `assets/app-abc123.js` as `assets%2Fapp-abc123.js`). Every other
/// route refuses `%2F` and `%5C`, traversal, a query or fragment, and any
/// double-encoded or malformed escape.
/// The one construction point for issuer agents. Production uses the caller's
/// finished config; tests may additionally route through the installed issuer
/// fixtures, with the canonical transport selecting their precedence.
pub(super) fn issuer_agent(
    builder: ureq::config::ConfigBuilder<ureq::typestate::AgentScope>,
) -> ureq::Agent {
    crate::issuer_transport::agent(builder)
}

pub(super) fn web_management_path(path: &str) -> bool {
    if path.len() > 2048
        || path.contains('#')
        || path.contains('\\')
        || !path.bytes().all(|b| (0x21..0x7f).contains(&b))
    {
        return false;
    }
    let (base, query) = match path.split_once('?') {
        Some((base, query)) => (base, Some(query)),
        None => (path, None),
    };
    if !base.starts_with("/v1/web-sites/") {
        return false;
    }
    if let Some(query) = query {
        // The submissions read is the one queried route. Its query is rebuilt
        // from a fixed key order and the published grammars, so it can never
        // carry an extra parameter, a fragment or an encoded separator.
        return web_submissions_route(base) && web_submissions_query(query);
    }
    if let Some(rest) = base.strip_prefix("/v1/web-sites/uploads/") {
        if let Some((upload, segment)) = rest.split_once("/files/") {
            if is_upload_id(upload) {
                // Only this route may name an encoded artifact path, and only if
                // the segment is the canonical encoding of a safe artifact path.
                return !segment.contains('/')
                    && crate::web_publish::decode_artifact_segment(segment).is_ok();
            }
        }
    }
    // Every other route: no percent-encoded separators, traversal or double encoding.
    let lower = base.to_ascii_lowercase();
    !base.contains("..") && !lower.contains("%2f") && !lower.contains("%5c") && !lower.contains('%')
}

/// `/v1/web-sites/sites/<site_id>/submissions`, the only route allowed a query.
fn web_submissions_route(base: &str) -> bool {
    let Some(rest) = base.strip_prefix("/v1/web-sites/sites/") else {
        return false;
    };
    let Some((site, tail)) = rest.split_once('/') else {
        return false;
    };
    let Some(suffix) = site.strip_prefix("site_") else {
        return false;
    };
    tail == "submissions"
        && (8..=80).contains(&suffix.len())
        && suffix
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
}

/// The read bound for one management path. A submissions page is the only
/// response allowed to exceed the default; every other route keeps it.
pub(super) fn web_response_limit(path: &str) -> u64 {
    let base = path.split_once('?').map_or(path, |(base, _)| base);
    if web_submissions_route(base) {
        MAX_SUBMISSIONS_RESPONSE
    } else {
        MAX_RESPONSE
    }
}

/// `limit=<1..100>` then optionally `form=` and/or `cursor=`, in that order.
fn web_submissions_query(query: &str) -> bool {
    let mut parts = query.split('&');
    let Some(limit) = parts.next().and_then(|part| part.strip_prefix("limit=")) else {
        return false;
    };
    let limit_ok = (1..=3).contains(&limit.len())
        && limit.bytes().all(|b| b.is_ascii_digit())
        && (1..=100).contains(&limit.parse::<u16>().unwrap_or(0));
    if !limit_ok {
        return false;
    }
    let rest: Vec<&str> = parts.collect();
    match rest.as_slice() {
        [] => true,
        [part] if part.starts_with("form=") => part
            .strip_prefix("form=")
            .is_some_and(crate::web_sites::is_form_key),
        [part] if part.starts_with("cursor=") => part
            .strip_prefix("cursor=")
            .is_some_and(crate::web_sites::is_form_cursor),
        [form, cursor] => {
            form.strip_prefix("form=")
                .is_some_and(crate::web_sites::is_form_key)
                && cursor
                    .strip_prefix("cursor=")
                    .is_some_and(crate::web_sites::is_form_cursor)
        }
        _ => false,
    }
}

/// A file upload gets the caller's bounded deadline; JSON and other routes
/// retain the normal 20-second request cap.
pub(super) fn web_request_deadline(
    method: &str,
    path: &str,
    now: Instant,
    caller_deadline: Instant,
) -> Instant {
    if method == "PUT" && web_upload_file_path(path) {
        caller_deadline
    } else {
        caller_deadline.min(now + Duration::from_secs(20))
    }
}

fn web_upload_file_path(path: &str) -> bool {
    path.strip_prefix("/v1/web-sites/uploads/")
        .and_then(|rest| rest.split_once("/files/"))
        .is_some_and(|(upload, segment)| {
            is_upload_id(upload)
                && !segment.contains('/')
                && crate::web_publish::decode_artifact_segment(segment).is_ok()
        })
}

pub(super) fn confirm_access_ingress_config(
    dir: &Path,
    issuer: &str,
    expected: &Option<AccessIngress>,
) -> Result<()> {
    if &read_access_ingress(dir, issuer)? != expected {
        return Err(reject(
            "Hosted Access ingress configuration changed during enrollment",
        ));
    }
    Ok(())
}
