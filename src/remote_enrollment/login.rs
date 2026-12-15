use super::issuer::{
    confirm_access_ingress, confirm_login_access_ingress, issuer_agent, read_access_ingress,
    require_login_issuer, require_trusted_issuer, AccessIngress,
};
use super::storage::{enroll_child_locked, lock, private_dir};
use super::{
    id, now, origin, reject, token, ChildSource, EnrollmentInfo, ALLOW_TEST_HTTP, DEVICE_VERSION,
    MAX_RESPONSE, VERSION,
};
use crate::{Error, Result};
use base64::Engine;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::collections::BTreeSet;
use std::fs::{self, File, OpenOptions};
use std::io::{Read, Write};
use std::os::unix::fs::{MetadataExt, OpenOptionsExt};
use std::path::Path;
use std::time::{Duration, Instant};

#[cfg(test)]
pub(super) fn post_public(issuer: &str, path: &str, body: Value) -> Result<(u16, Value)> {
    post_public_with_access(issuer, path, body, None)
}

fn device_token_unknown(dir: &Path, org: Option<&str>) -> Error {
    Error::unknown(format!(
        "hosted device token outcome is unknown for workspace {}; inspect the original \
         authority directory {} and consult the issuer owner before requesting new consent. \
         A one-time credential may have been issued and its secret may not be recoverable",
        org.unwrap_or("selected during consent"),
        dir.display()
    ))
}

fn device_token_two_factor_refusal(code: &str, org: Option<&str>) -> Error {
    let target = org.unwrap_or("the workspace");
    match code {
        "two_factor_enrollment_required" | "two_factor_required" => reject(&format!(
            "{target} requires two-factor authentication — enroll an authenticator app in Account security and run `cadence login` again ({code})"
        )),
        _ => reject(&format!(
            "{target} requires a two-factor verified session — complete two-factor verification in the browser and run `cadence login` again ({code})"
        )),
    }
}

pub(super) fn post_public_with_access(
    issuer: &str,
    path: &str,
    body: Value,
    access: Option<&AccessIngress>,
) -> Result<(u16, Value)> {
    if access.is_some()
        && !matches!(
            path,
            "/v1/hosted-cadence/device/code" | "/v1/hosted-cadence/device/token"
        )
    {
        return Err(reject("Hosted Access ingress path refused"));
    }
    if access.is_some() {
        origin(issuer, ALLOW_TEST_HTTP)?;
    }
    let builder = ureq::Agent::config_builder()
        .timeout_global(Some(Duration::from_secs(20)))
        .http_status_as_error(false)
        .max_redirects(0)
        .proxy(None);
    let mut request = issuer_agent(builder).post(format!("{issuer}{path}"));
    if let Some(access) = access {
        if access.issuer != issuer {
            return Err(reject("Hosted Access ingress issuer changed"));
        }
        request = request
            .header("CF-Access-Client-Id", &access.client_id)
            .header("CF-Access-Client-Secret", &access.client_secret);
    }
    let failed_response = |message: &str| {
        if path == "/v1/hosted-cadence/device/token" {
            Error::unknown("hosted device token outcome is unknown")
        } else {
            reject(message)
        }
    };
    let response = request
        .send_json(body)
        .map_err(|_| failed_response("Hosted browser request failed"))?;
    let status = response.status().as_u16();
    if (300..400).contains(&status) {
        return Err(failed_response("Hosted issuer redirect refused"));
    }
    let mut bytes = Vec::new();
    response
        .into_body()
        .as_reader()
        .take(MAX_RESPONSE + 1)
        .read_to_end(&mut bytes)
        .map_err(|error| {
            if path == "/v1/hosted-cadence/device/token" {
                failed_response("Hosted issuer response could not be read")
            } else {
                error.into()
            }
        })?;
    if bytes.len() as u64 > MAX_RESPONSE {
        return Err(failed_response("Hosted issuer response too large"));
    }
    let value = serde_json::from_slice(&bytes)
        .map_err(|_| failed_response("Invalid hosted browser response"))?;
    Ok((status, value))
}
fn exact_fields(value: &Value, required: &[&str], optional: &[&str]) -> bool {
    value.as_object().is_some_and(|fields| {
        required.iter().all(|key| fields.contains_key(*key))
            && fields
                .keys()
                .all(|key| required.contains(&key.as_str()) || optional.contains(&key.as_str()))
    })
}

pub(super) fn field<'a>(value: &'a Value, key: &str) -> Result<&'a str> {
    value
        .get(key)
        .and_then(Value::as_str)
        .ok_or_else(|| reject("Incomplete issuer enrollment"))
}
pub(super) fn timestamp(value: &Value, key: &str) -> Result<u64> {
    value
        .get(key)
        .and_then(Value::as_u64)
        .ok_or_else(|| reject("Incomplete issuer enrollment"))
}

pub(super) fn device_code(value: &Value) -> Result<(&str, &str, &str, u64)> {
    let device = field(value, "device_code")?;
    let user = field(value, "user_code")?;
    let verification = field(value, "verification_uri")?;
    let complete = field(value, "verification_uri_complete")?;
    let code_chars = user.bytes().enumerate().all(|(i, b)| {
        if i == 4 {
            b == b'-'
        } else {
            b.is_ascii_uppercase() || (b'2'..=b'9').contains(&b)
        }
    });
    let verification_uri: ureq::http::Uri = verification
        .parse()
        .map_err(|_| reject("Invalid hosted browser URL"))?;
    if field(value, "version")? != DEVICE_VERSION
        || !token(device, "hcd_")
        || user.len() != 9
        || !code_chars
        || verification_uri.scheme_str() != Some("https")
        || verification_uri
            .authority()
            .is_none_or(|a| a.as_str().contains('@'))
        || verification_uri.host().is_none_or(str::is_empty)
        || verification.contains(['\n', '\r', '#', '?'])
        || complete != format!("{verification}?code={user}")
        || timestamp(value, "expires_in")? == 0
        || timestamp(value, "expires_in")? > 600
        || timestamp(value, "interval")? < 5
        || timestamp(value, "interval")? > 30
    {
        return Err(reject("Invalid hosted device grant"));
    }
    Ok((device, user, complete, timestamp(value, "interval")?))
}

pub(super) fn browser_grant(value: &Value, org: &str, audience: &str) -> Result<()> {
    let at = now()?;
    let principal = &value["principal"];
    let credential = &value["credential"];
    let caps = value["capabilities"]
        .as_array()
        .ok_or_else(|| reject("Invalid hosted browser capabilities"))?;
    if field(value, "version")? != VERSION
        || field(value, "organization_id")? != org
        || field(value, "audience")? != audience
        || field(principal, "kind")? != "user"
        || field(principal, "current_role")? != "owner"
        || !id(field(principal, "subject_id")?)
        || caps.len() != 2
        || !caps.contains(&json!("bridge.enroll"))
        || !caps.contains(&json!("results.submit"))
        || field(credential, "token_type")? != "Bearer"
        || field(credential, "renewal")? != "reexchange"
        || !token(field(credential, "access_token")?, "hct_")
        || !id(field(credential, "credential_id")?)
        || timestamp(credential, "issued_at")? > at
        || timestamp(credential, "expires_at")? <= at
        || timestamp(credential, "expires_at")? - timestamp(credential, "issued_at")? > 300
    {
        return Err(reject("Issuer grant did not match hosted browser consent"));
    }
    Ok(())
}

/// Complete one AOS-76 owner consent. The shared lock orders an in-flight
/// exchange and child save before remove; no device code or verifier is stored.
pub fn enroll_browser(
    issuer: &str,
    org: &str,
    audience: &str,
    client_agent: &str,
    dir: &Path,
    show_code: impl FnOnce(&str, &str) -> Result<()>,
) -> Result<EnrollmentInfo> {
    enroll_browser_with(
        issuer,
        org,
        audience,
        client_agent,
        dir,
        show_code,
        &mut RealLoginRuntime,
    )
}

/// `enroll_browser` on an injected runtime — private, production only
/// ever passes [`RealLoginRuntime`]; tests drive a scripted one so the
/// poll loop's waits run on virtual time (CAD-1341).
pub(super) fn enroll_browser_with(
    issuer: &str,
    org: &str,
    audience: &str,
    client_agent: &str,
    dir: &Path,
    show_code: impl FnOnce(&str, &str) -> Result<()>,
    runtime: &mut dyn LoginRuntime,
) -> Result<EnrollmentInfo> {
    let issuer = origin(issuer, ALLOW_TEST_HTTP)?;
    let audience = origin(audience, ALLOW_TEST_HTTP)?;
    if !id(org) || !id(client_agent) {
        return Err(reject("Invalid hosted browser enrollment request"));
    }
    private_dir(dir, false)?;
    let _guard = lock(dir, true)?;
    require_trusted_issuer(dir, &issuer)?;
    let access = read_access_ingress(dir, &issuer)?;
    let mut random = [0_u8; 32];
    getrandom::fill(&mut random).map_err(|_| reject("Unable to create PKCE verifier"))?;
    let verifier = base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(random);
    let challenge = base64::engine::general_purpose::URL_SAFE_NO_PAD
        .encode(Sha256::digest(verifier.as_bytes()));
    confirm_access_ingress(dir, &issuer, &access)?;
    let (status, code) = runtime.post_public(
        &issuer,
        "/v1/hosted-cadence/device/code",
        json!({"version":DEVICE_VERSION,"organization_id":org,"audience":audience,
            "client_label":"Cadence local team","requested_capabilities":["bridge.enroll","results.submit"],
            "code_challenge":challenge}),
        access.as_ref(),
    )?;
    if status != 200 {
        return Err(reject("Hosted issuer refused device authorization"));
    }
    let (device, user, verification, mut interval) = device_code(&code)?;
    show_code(verification, user)?;
    let deadline = runtime.now() + Duration::from_secs(timestamp(&code, "expires_in")?);
    let grant = loop {
        if runtime.now() >= deadline {
            return Err(reject("Hosted browser authorization expired; start again"));
        }
        runtime.wait(Duration::from_secs(interval));
        if runtime.now() >= deadline {
            return Err(reject("Hosted browser authorization expired; start again"));
        }
        confirm_access_ingress(dir, &issuer, &access)?;
        let (status, response) = runtime
            .post_public(
                &issuer,
                "/v1/hosted-cadence/device/token",
                json!({"device_code":device,"code_verifier":verifier}),
                access.as_ref(),
            )
            .map_err(|error| {
                if error.kind() == "unknown" {
                    device_token_unknown(dir, Some(org))
                } else {
                    error
                }
            })?;
        if runtime.now() >= deadline {
            return Err(if status == 400 {
                reject("Hosted browser authorization expired; start again")
            } else {
                device_token_unknown(dir, Some(org))
            });
        }
        if status == 200 {
            break response;
        }
        match (status, response["error"].as_str()) {
            (400, Some("authorization_pending")) => {}
            (400, Some("slow_down")) => interval = interval.saturating_add(5).min(30),
            (400, Some("access_denied")) => return Err(reject("Hosted browser consent denied")),
            (400, Some("expired_token")) => return Err(reject("Hosted device code expired")),
            (400, Some("invalid_grant" | "invalid_request")) => {
                return Err(reject("Hosted browser grant refused"))
            }
            (
                403,
                Some(
                    code @ ("two_factor_enrollment_required"
                    | "two_factor_verification_required"
                    | "two_factor_required"),
                ),
            ) => return Err(device_token_two_factor_refusal(code, Some(org))),
            _ => return Err(device_token_unknown(dir, Some(org))),
        }
    };
    browser_grant(&grant, org, &audience).map_err(|_| device_token_unknown(dir, Some(org)))?;
    confirm_access_ingress(dir, &issuer, &access)
        .map_err(|_| device_token_unknown(dir, Some(org)))?;
    enroll_child_locked(
        &issuer,
        org,
        &audience,
        client_agent,
        dir,
        &grant,
        ChildSource::Browser(access.as_ref()),
    )
}

/// A verified login: the operator named the slug, and the issuer's grant
/// echoed exactly the workspace and audience that were requested.
pub struct LoginGrant {
    pub organization_id: String,
    pub slug: String,
    pub endpoint: String,
    pub expires_at: u64,
    pub(super) issuer: String,
    pub(super) subject_id: String,
    pub(super) capabilities: Vec<String>,
    /// The scopes this consent asked for, recorded beside what the issuer
    /// granted so a narrowed grant is evidence, not an inference (CAD-2213).
    pub requested: Vec<String>,
    pub(super) cli_session: Option<CliSession>,
    pub(super) token: String,
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CliSession {
    pub session_id: String,
    pub refresh_token: String,
    pub generation: u64,
    pub device_label: String,
    pub idle_expires_at: u64,
    pub absolute_expires_at: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub actor_mode: Option<String>,
}

impl CliSession {
    fn from_value(value: &Value, at: u64) -> Result<Self> {
        let session = &value["cli_session"];
        let actor_mode = match session.get("actor_mode") {
            None => None,
            Some(Value::String(mode)) if matches!(mode.as_str(), "human" | "assistant") => {
                Some(mode.clone())
            }
            Some(_) => return Err(reject("Invalid CLI session metadata")),
        };
        let result = Self {
            session_id: field(session, "session_id")?.to_owned(),
            refresh_token: field(session, "refresh_token")?.to_owned(),
            generation: timestamp(session, "generation")?,
            device_label: field(session, "device_label")?.to_owned(),
            idle_expires_at: timestamp(session, "idle_expires_at")?,
            absolute_expires_at: timestamp(session, "absolute_expires_at")?,
            actor_mode,
        };
        let fields = session
            .as_object()
            .ok_or_else(|| reject("Invalid CLI session metadata"))?;
        let expected_len = if result.actor_mode.is_some() { 7 } else { 6 };
        if fields.len() != expected_len
            || !result.session_id.strip_prefix("hcs_").is_some_and(|s| {
                s.len() == 36 && s.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')
            })
            || !token(&result.refresh_token, "hcr_")
            || result.generation != 1
            || result.device_label.is_empty()
            || result.device_label.len() > 120
            || result.idle_expires_at <= at
            || result.absolute_expires_at <= at
            || result.idle_expires_at > result.absolute_expires_at
        {
            return Err(reject("Invalid CLI session metadata"));
        }
        Ok(result)
    }
}

pub(super) const CLOUD_SUFFIX: &str = ".cadencecloud.app";

/// A DNS label: lowercase letters, digits and inner hyphens, 1..=63.
pub(super) fn slug(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= 63
        && !value.starts_with('-')
        && !value.ends_with('-')
        && value
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
}

/// CAD-1853: the explicit cloud-assistant device grant. `bridge.enroll` is
/// the narrow extra authority that lets this consent enroll one managed
/// local peer; the cloud pair is what the human login itself may spend. The
/// enrolled child requests only the pair.
pub(crate) const CLOUD_AGENT_LOGIN_SCOPES: [&str; 3] =
    ["bridge.enroll", "cloud_agent.read", "cloud_agent.write"];

/// The issuer may narrow the consent: a grant is the CLI pair (always) plus
/// any unique subset of the other requested capabilities. It never names an
/// unrequested or duplicate capability, and it never drops a CLI scope.
/// Requested web scopes and requested cloud-agent scopes are kept whole:
/// asking for them and receiving only some of them is not a usable login.
/// The first run's optional owner-only `billing.read` is the opposite: an
/// owner may decline it and a member cannot consent it, so its absence is a
/// valid narrowed grant. `billing.cancel` is never requested here.
fn consented_caps(caps: &[Value], requested: &[&str]) -> bool {
    let mut seen = BTreeSet::new();
    caps.iter().all(|c| {
        c.as_str()
            .is_some_and(|c| requested.contains(&c) && seen.insert(c))
    }) && ["cli.read", "cli.write"].iter().all(|c| seen.contains(c))
        && requested
            .iter()
            .filter(|c| c.starts_with("web."))
            .all(|c| seen.contains(c))
        && CLOUD_AGENT_LOGIN_SCOPES
            .iter()
            .filter(|c| requested.contains(c))
            .all(|c| seen.contains(c))
}

/// Human workspace roles the hosted login exchange returns. Bridge
/// enrollment stays owner-only; service identity stays `kind: service`.
pub(crate) fn human_workspace_role(role: &str) -> bool {
    matches!(role, "owner" | "member")
}

/// Accept an owner or member grant for the requested workspace and audience
/// (`https://<slug>.cadencecloud.app`), with capabilities that
/// [`consented_caps`] allows for `requested`. The role does not add scopes.
/// The issuer binds slug to workspace itself; the response carries no slug field.
pub(super) fn login_grant(
    value: &Value,
    org: Option<&str>,
    hint: Option<&str>,
    issuer: &str,
    requested: &[&str],
) -> Result<LoginGrant> {
    let at = now()?;
    let (principal, credential) = (&value["principal"], &value["credential"]);
    let organization_id = field(value, "organization_id")?;
    let slug_value = if org.is_some() {
        hint.ok_or_else(|| reject("Legacy login needs --slug"))?
    } else {
        field(value, "organization_slug")?
    };
    let endpoint = format!("https://{slug_value}{CLOUD_SUFFIX}");
    let caps = value["capabilities"]
        .as_array()
        .ok_or_else(|| reject("Invalid hosted login capabilities"))?;
    let exact_caps = consented_caps(caps, requested);
    if !exact_fields(
        value,
        &[
            "version",
            "organization_id",
            "audience",
            "principal",
            "capabilities",
            "credential",
            "cli_session",
        ],
        &["organization_slug"],
    ) || !exact_fields(principal, &["kind", "current_role", "subject_id"], &[])
        || !exact_fields(
            credential,
            &[
                "token_type",
                "access_token",
                "credential_id",
                "issued_at",
                "expires_at",
                "renewal",
            ],
            &[],
        )
        || field(value, "version")? != VERSION
        || org.is_some_and(|expected| organization_id != expected)
        || hint.is_some_and(|expected| slug_value != expected)
        || !id(organization_id)
        || !slug(slug_value)
        || field(value, "audience")? != endpoint
        || field(principal, "kind")? != "user"
        || !human_workspace_role(field(principal, "current_role")?)
        || !id(field(principal, "subject_id")?)
        || !exact_caps
        || field(credential, "token_type")? != "Bearer"
        || field(credential, "renewal")? != "reexchange"
        || !token(field(credential, "access_token")?, "hct_")
        || !id(field(credential, "credential_id")?)
        || timestamp(credential, "issued_at")? > at
        || timestamp(credential, "expires_at")? <= at
    {
        return Err(reject("Issuer grant did not match hosted login consent"));
    }
    let issued_at = timestamp(credential, "issued_at")?;
    let expires_at = timestamp(credential, "expires_at")?;
    if expires_at - issued_at > 300 {
        return Err(reject(
            "Issuer access credential lifetime exceeded five minutes",
        ));
    }
    let cli_session = Some(CliSession::from_value(value, at)?);
    let fields = value
        .as_object()
        .ok_or_else(|| reject("Issuer grant response shape invalid"))?;
    let allowed = [
        "version",
        "organization_id",
        "audience",
        "organization_slug",
        "principal",
        "capabilities",
        "credential",
        "cli_session",
    ];
    if fields.keys().any(|key| !allowed.contains(&key.as_str()))
        || [
            "version",
            "organization_id",
            "audience",
            "principal",
            "capabilities",
            "credential",
        ]
        .iter()
        .any(|key| !fields.contains_key(*key))
        || fields.contains_key("organization_slug") && fields["organization_slug"] != slug_value
    {
        return Err(reject("Issuer grant response shape invalid"));
    }
    Ok(LoginGrant {
        organization_id: organization_id.to_string(),
        slug: slug_value.to_string(),
        endpoint,
        expires_at,
        issuer: issuer.to_owned(),
        subject_id: field(principal, "subject_id")?.to_owned(),
        capabilities: serde_json::from_value(value["capabilities"].clone())
            .map_err(|_| reject("Invalid hosted login capabilities"))?,
        requested: Vec::new(),
        cli_session,
        token: field(credential, "access_token")?.to_string(),
    })
}
impl LoginGrant {
    /// The capabilities the issuer actually granted this consent, as the
    /// credential recorded them. Printed after login so a narrowed grant is
    /// visible immediately instead of surfacing later as an opaque 401
    /// (CAD-2213).
    pub fn capabilities(&self) -> &[String] {
        &self.capabilities
    }

    /// Optional session actor mode (`"human"` or `"assistant"`, CAD-2747).
    pub fn actor_mode(&self) -> Option<&str> {
        self.cli_session
            .as_ref()
            .and_then(|session| session.actor_mode.as_deref())
    }

    /// Write the `hct_` to `cli-<slug>.json` at 0600 (temp file, then
    /// rename), separate from `orgs.json`. Never printed.
    pub fn save_credential(&self, dir: &Path) -> Result<()> {
        private_dir(dir, false)?;
        let deadline = Instant::now() + Duration::from_secs(30);
        let _guard = crate::remote_cli::private_lock(dir, &self.slug, deadline)?;
        let destination = dir.join(format!("cli-{}.json", self.slug));
        match fs::symlink_metadata(&destination) {
            Ok(meta)
                if meta.is_file()
                    && meta.uid() == unsafe { libc::geteuid() }
                    && meta.mode() & 0o077 == 0 => {}
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            _ => {
                return Err(reject(
                    "CLI credential destination must be a private owned regular file",
                ));
            }
        }
        let mut random = [0u8; 16];
        getrandom::fill(&mut random)
            .map_err(|_| reject("Unable to create CLI credential temporary path"))?;
        let tmp = dir.join(format!(
            ".cli-{}.tmp-{}",
            self.slug,
            base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(random)
        ));
        let body = serde_json::to_vec(&json!({"version": VERSION,
            "organization_id": self.organization_id, "organization_slug": self.slug,
            "audience": self.endpoint, "issuer": self.issuer, "subject_id": self.subject_id,
            "capabilities": self.capabilities, "requested_capabilities": self.requested,
            "access_token": self.token,
            "expires_at": self.expires_at, "cli_session": self.cli_session}))
        .map_err(|e| Error::internal(e.to_string()))?;
        let mut file = OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .custom_flags(libc::O_NOFOLLOW)
            .open(&tmp)
            .map_err(|_| reject("CLI credential temporary path refused"))?;
        // A mode-0300 auth directory is valid for saving (write + execute)
        // but cannot be opened for read. Keep the handle best-effort: once
        // the rename publishes the credential, a directory fsync failure
        // must not make the caller roll the registry back and pair the old
        // binding with the new credential.
        let dir_handle = File::open(dir).ok();
        let result = (|| {
            file.write_all(&body)?;
            file.sync_all()?;
            fs::rename(&tmp, destination)?;
            if let Some(dir) = &dir_handle {
                let _ = dir.sync_all();
            }
            Ok(())
        })();
        if result.is_err() {
            let _ = fs::remove_file(tmp);
        }
        result
    }
}

/// What the login device poll needs from its environment: a monotonic
/// clock, a wait and the public request/response transport
/// (CAD-1124). Production always uses [`RealLoginRuntime`]; tests drive
/// [`login_browser_with`] with a scripted in-memory one. The seam is
/// private and `pub fn login_browser` constructs the real runtime itself
/// — no caller, environment or remote input can ever select another.
pub(super) trait LoginRuntime {
    fn now(&mut self) -> Instant;
    fn wait(&mut self, interval: Duration);
    fn post_public(
        &mut self,
        issuer: &str,
        path: &str,
        body: Value,
        access: Option<&AccessIngress>,
    ) -> Result<(u16, Value)>;
}

/// The production login runtime: the real monotonic clock, a real sleep
/// and the real [`post_public_with_access`] transport, unchanged.
struct RealLoginRuntime;

impl LoginRuntime for RealLoginRuntime {
    fn now(&mut self) -> Instant {
        Instant::now()
    }
    fn wait(&mut self, interval: Duration) {
        std::thread::sleep(interval);
    }
    fn post_public(
        &mut self,
        issuer: &str,
        path: &str,
        body: Value,
        access: Option<&AccessIngress>,
    ) -> Result<(u16, Value)> {
        post_public_with_access(issuer, path, body, access)
    }
}

/// `cadence login` (CAD-1019 slice 1b): the hosted-cadence device grant
/// (PKCE, `hcd_` device code, `hct_` bridge) against the operator-pinned
/// issuer. The operator names the workspace and slug; the request carries
/// audience `https://<slug>.cadencecloud.app`, and `login_grant` accepts
/// only a grant that echoes both. Nothing is persisted here: the caller
/// records the org, then saves. On a fresh HOME the login creates the
/// credential directory (0700) itself, then stops at the operator's
/// trusted-issuer pin — the pin is never created automatically.
pub fn login_browser(
    issuer: &str,
    org: &str,
    slug_value: &str,
    dir: &Path,
    show_code: impl FnOnce(&str, &str) -> Result<()>,
) -> Result<LoginGrant> {
    login_browser_with(
        issuer,
        org,
        slug_value,
        dir,
        show_code,
        &mut RealLoginRuntime,
    )
}

/// Ordinary portal and org-flag logins request CLI and wiki capabilities.
/// `--web` deliberately requests CLI and Publish Web capabilities instead,
/// without adding wiki consent; `--settings` requests the CLI pair plus the
/// Settings scopes (`settings.read`, `settings.write` — CAD-1586 remote
/// `settings agents`/`master status`/`master resume` need them). The two
/// flags combine. The issuer may narrow the requested set; accepting a
/// member role never widens it.
#[derive(Clone, Copy)]
pub(super) enum LoginScope {
    Wiki,
    /// CAD-1429: `cadence login --web` asks for the Publish Web scopes on top
    /// of the CLI pair, and only on this explicit request.
    Web,
    /// CAD-1586: `cadence login --settings` asks for the Settings scopes on
    /// top of the CLI pair — remote settings verbs refuse without them.
    Settings,
    /// Both opt-ins on one consent: `--web --settings`.
    WebAndSettings,
    /// CAD-1922: the first run's one sign-in/registration grant. It is the
    /// ordinary wiki login plus the optional, owner-only `billing.read`, so
    /// the handover can read this workspace's own offer. `billing.cancel` is
    /// never requested, and the approving owner may decline `billing.read`
    /// (owner-only scopes start unchecked); a member cannot consent it at
    /// all. Either way the issuer returns a narrowed grant that
    /// [`consented_caps`] accepts.
    FirstRun,
}

impl LoginScope {
    fn requested(self) -> Vec<&'static str> {
        match self {
            LoginScope::Wiki => vec!["cli.read", "cli.write", "wiki.read", "wiki.write"],
            LoginScope::Web => vec!["cli.read", "cli.write", "web.read", "web.prepare"],
            LoginScope::Settings => {
                vec!["cli.read", "cli.write", "settings.read", "settings.write"]
            }
            LoginScope::WebAndSettings => vec![
                "cli.read",
                "cli.write",
                "web.read",
                "web.prepare",
                "settings.read",
                "settings.write",
            ],
            LoginScope::FirstRun => vec![
                "cli.read",
                "cli.write",
                "wiki.read",
                "wiki.write",
                "billing.read",
            ],
        }
    }
}

pub fn login_portal(
    issuer: &str,
    hint: Option<&str>,
    dir: &Path,
    show_code: impl FnOnce(&str, &str) -> Result<()>,
) -> Result<LoginGrant> {
    login_portal_scoped(issuer, hint, dir, show_code, false, false, false, false)
}

/// CAD-1922: the first run's one sign-in grant. It is the same device flow and
/// the same single browser approval as [`login_portal`]; it additionally
/// *requests* the optional owner-only `billing.read` so the handover can read
/// this workspace's own offer. The approving owner may decline it (owner-only
/// scopes start unchecked), and a member cannot consent it at all; the issuer
/// then returns the ordinary narrowed grant, which [`consented_caps`] accepts.
/// `billing.cancel` is never requested.
pub fn login_portal_first_run(
    issuer: &str,
    hint: Option<&str>,
    dir: &Path,
    show_code: impl FnOnce(&str, &str) -> Result<()>,
) -> Result<LoginGrant> {
    let issuer = origin(issuer, ALLOW_TEST_HTTP)?;
    login_device_flow(
        &issuer,
        None,
        hint,
        dir,
        show_code,
        &mut RealLoginRuntime,
        LoginScope::FirstRun,
        false,
    )
}

/// The portal login. `web` adds the Publish Web scopes (`cadence login
/// --web`), `settings` adds the Settings scopes (`cadence login
/// --settings`), and `cloud_agent` adds the cloud-agent scopes (`cadence
/// login --cloud-agent`), and `audit_approve` adds `audit.approve`
/// (`cadence login --audit-approve`, CAD-1946). The flags combine. None of
/// them is a second login.
#[allow(clippy::too_many_arguments)]
pub fn login_portal_scoped(
    issuer: &str,
    hint: Option<&str>,
    dir: &Path,
    show_code: impl FnOnce(&str, &str) -> Result<()>,
    web: bool,
    settings: bool,
    cloud_agent: bool,
    audit_approve: bool,
) -> Result<LoginGrant> {
    let issuer = origin(issuer, ALLOW_TEST_HTTP)?;
    login_device_flow_with(
        &issuer,
        None,
        hint,
        dir,
        show_code,
        &mut RealLoginRuntime,
        match (web, settings) {
            (true, true) => LoginScope::WebAndSettings,
            (true, false) => LoginScope::Web,
            (false, true) => LoginScope::Settings,
            (false, false) => LoginScope::Wiki,
        },
        cloud_agent,
        audit_approve,
        false,
    )
}

/// CAD-2747: request an assistant-scoped renewable CLI session
/// (`actor_mode: "assistant"`), which grants board/wiki capabilities without
/// elevating to human/owner authority.
pub fn login_portal_assistant(
    issuer: &str,
    hint: Option<&str>,
    dir: &Path,
    show_code: impl FnOnce(&str, &str) -> Result<()>,
) -> Result<LoginGrant> {
    let issuer = origin(issuer, ALLOW_TEST_HTTP)?;
    login_device_flow_with(
        &issuer,
        None,
        hint,
        dir,
        show_code,
        &mut RealLoginRuntime,
        LoginScope::Wiki,
        false,
        false,
        true,
    )
}

/// Start a hosted login device grant from the CLI registration entry point.
/// The browser first completes workspace registration at `/register`, then
/// continues to the normal hosted consent page. No credential is issued by
/// the registration page itself; the existing device token exchange remains
/// the only bearer-issuing step.
pub fn register_portal(
    issuer: &str,
    name: Option<&str>,
    workspace_slug: Option<&str>,
    dir: &Path,
    show_code: impl FnOnce(&str, &str) -> Result<()>,
) -> Result<LoginGrant> {
    register_portal_with(
        issuer,
        name,
        workspace_slug,
        dir,
        show_code,
        &mut RealLoginRuntime,
    )
}

/// CAD-1922: the first run's registration grant. It is the same single
/// `/register` handoff and device grant as [`register_portal`], and it
/// *requests* the optional owner-only `billing.read` on that one consent. The
/// new workspace's owner may decline it; a member cannot consent it. Either
/// way the registration and sign-in still complete with the narrowed grant.
/// `billing.cancel` is never requested.
pub fn register_portal_first_run(
    issuer: &str,
    name: Option<&str>,
    workspace_slug: Option<&str>,
    dir: &Path,
    show_code: impl FnOnce(&str, &str) -> Result<()>,
) -> Result<LoginGrant> {
    register_portal_scoped_with(
        issuer,
        name,
        workspace_slug,
        dir,
        show_code,
        LoginScope::FirstRun,
        &mut RealLoginRuntime,
    )
}

pub(super) fn register_portal_with(
    issuer: &str,
    name: Option<&str>,
    workspace_slug: Option<&str>,
    dir: &Path,
    show_code: impl FnOnce(&str, &str) -> Result<()>,
    runtime: &mut dyn LoginRuntime,
) -> Result<LoginGrant> {
    register_portal_scoped_with(
        issuer,
        name,
        workspace_slug,
        dir,
        show_code,
        LoginScope::Wiki,
        runtime,
    )
}

fn register_portal_scoped_with(
    issuer: &str,
    name: Option<&str>,
    workspace_slug: Option<&str>,
    dir: &Path,
    show_code: impl FnOnce(&str, &str) -> Result<()>,
    scope: LoginScope,
    runtime: &mut dyn LoginRuntime,
) -> Result<LoginGrant> {
    let issuer = origin(issuer, ALLOW_TEST_HTTP)?;
    if let Some(name) = name {
        if name.is_empty() || name.len() > 80 || name.chars().any(char::is_control) {
            return Err(reject("Invalid workspace name"));
        }
    }
    if let Some(slug_value) = workspace_slug {
        if !slug(slug_value) {
            return Err(reject("Invalid workspace slug"));
        }
    }
    login_device_flow(
        &issuer,
        None,
        None,
        dir,
        |verification, code| {
            let registration = registration_url(verification, name, workspace_slug)?;
            show_code(&registration, code)
        },
        runtime,
        scope,
        false,
    )
}

/// Build the `/register` handoff from the issuer's device consent URL. The
/// `after` value is the consent URL's path and query; validation keeps the
/// browser on the issuer's HTTPS origin.
pub(super) fn registration_url(
    verification: &str,
    name: Option<&str>,
    workspace_slug: Option<&str>,
) -> Result<String> {
    let uri: ureq::http::Uri = verification
        .parse()
        .map_err(|_| reject("Invalid registration handoff URL"))?;
    let authority = uri
        .authority()
        .ok_or_else(|| reject("Registration handoff URL must be absolute"))?;
    if uri.scheme_str() != Some("https")
        || authority.as_str().contains('@')
        || uri.path().is_empty()
        || uri.path() == "/"
        || verification.contains('#')
    {
        return Err(reject("Registration handoff URL must be HTTPS"));
    }
    let after = uri
        .path_and_query()
        .map_or(uri.path(), |value| value.as_str());
    let mut query = vec![format!("after={}", query_encode(after))];
    if let Some(name) = name {
        query.push(format!("name={}", query_encode(name)));
    }
    if let Some(slug) = workspace_slug {
        query.push(format!("slug={}", query_encode(slug)));
    }
    Ok(format!(
        "https://{}/register?{}",
        authority,
        query.join("&")
    ))
}

fn query_encode(value: &str) -> String {
    let mut encoded = String::with_capacity(value.len());
    for byte in value.bytes() {
        if byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'.' | b'_' | b'~') {
            encoded.push(byte as char);
        } else {
            encoded.push('%');
            encoded.push_str(&format!("{byte:02X}"));
        }
    }
    encoded
}

pub(super) fn login_browser_with(
    issuer: &str,
    org: &str,
    slug_value: &str,
    dir: &Path,
    show_code: impl FnOnce(&str, &str) -> Result<()>,
    runtime: &mut dyn LoginRuntime,
) -> Result<LoginGrant> {
    let issuer = origin(issuer, ALLOW_TEST_HTTP)?;
    if !id(org) || !slug(slug_value) {
        return Err(reject("Invalid hosted login request"));
    }
    login_device_flow(
        &issuer,
        Some(org),
        Some(slug_value),
        dir,
        show_code,
        runtime,
        LoginScope::Wiki,
        false,
    )
}

#[allow(clippy::too_many_arguments)]
pub(super) fn login_device_flow(
    issuer: &str,
    org: Option<&str>,
    hint: Option<&str>,
    dir: &Path,
    show_code: impl FnOnce(&str, &str) -> Result<()>,
    runtime: &mut dyn LoginRuntime,
    scope: LoginScope,
    cloud_agent: bool,
) -> Result<LoginGrant> {
    login_device_flow_with(
        issuer,
        org,
        hint,
        dir,
        show_code,
        runtime,
        scope,
        cloud_agent,
        false,
        false,
    )
}

#[allow(clippy::too_many_arguments)]
pub(super) fn login_device_flow_with(
    issuer: &str,
    org: Option<&str>,
    hint: Option<&str>,
    dir: &Path,
    show_code: impl FnOnce(&str, &str) -> Result<()>,
    runtime: &mut dyn LoginRuntime,
    scope: LoginScope,
    cloud_agent: bool,
    audit_approve: bool,
    as_assistant: bool,
) -> Result<LoginGrant> {
    if org.is_some_and(|value| !id(value)) || hint.is_some_and(|value| !slug(value)) {
        return Err(reject("Invalid hosted login request"));
    }
    let issuer = issuer.to_owned();
    // Create the credential dir (0700, owner check kept) before checking the
    // optional issuer pin; a fresh HOME may use the compiled hosted default.
    private_dir(dir, true)?;
    let _guard = lock(dir, true)?;
    require_login_issuer(dir, &issuer)?;
    let access = read_access_ingress(dir, &issuer)?;
    let mut random = [0_u8; 32];
    getrandom::fill(&mut random).map_err(|_| reject("Unable to create PKCE verifier"))?;
    let verifier = base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(random);
    let challenge = base64::engine::general_purpose::URL_SAFE_NO_PAD
        .encode(Sha256::digest(verifier.as_bytes()));
    confirm_login_access_ingress(dir, &issuer, &access)?;
    let mut requested = scope.requested();
    if cloud_agent {
        requested.extend_from_slice(&CLOUD_AGENT_LOGIN_SCOPES);
    }
    if audit_approve {
        requested.push("audit.approve");
    }
    let mut request = json!({"version":DEVICE_VERSION,
        "client_label":"cadence-cli","requested_capabilities":requested,
        "code_challenge":challenge,"cli_session":"renewable"});
    if as_assistant {
        request["actor_mode"] = json!("assistant");
    }
    if let (Some(org), Some(hint)) = (org, hint) {
        request["organization_id"] = json!(org);
        request["audience"] = json!(format!("https://{hint}{CLOUD_SUFFIX}"));
    } else if org.is_none() {
        if let Some(hint) = hint {
            request["organization_slug"] = json!(hint);
        }
    }
    let (status, code) = runtime.post_public(
        &issuer,
        "/v1/hosted-cadence/device/code",
        request,
        access.as_ref(),
    )?;
    if status != 200 {
        return Err(reject("Hosted issuer refused device authorization"));
    }
    let (device, user, verification, mut interval) = device_code(&code)?;
    show_code(verification, user)?;
    let deadline = runtime.now() + Duration::from_secs(timestamp(&code, "expires_in")?);
    let expired = || reject("Hosted browser authorization expired; start again");
    let grant = loop {
        if runtime.now() >= deadline {
            return Err(expired());
        }
        runtime.wait(Duration::from_secs(interval));
        if runtime.now() >= deadline {
            return Err(expired());
        }
        confirm_login_access_ingress(dir, &issuer, &access)?;
        let (status, response) = runtime
            .post_public(
                &issuer,
                "/v1/hosted-cadence/device/token",
                json!({"device_code":device,"code_verifier":verifier}),
                access.as_ref(),
            )
            .map_err(|error| {
                if error.kind() == "unknown" {
                    device_token_unknown(dir, org.or(hint))
                } else {
                    error
                }
            })?;
        if runtime.now() >= deadline {
            return Err(if status == 400 {
                expired()
            } else {
                device_token_unknown(dir, org.or(hint))
            });
        }
        if status == 200 {
            break response;
        }
        match (status, response["error"].as_str()) {
            (400, Some("authorization_pending")) => {}
            (400, Some("slow_down")) => interval = interval.saturating_add(5).min(30),
            (400, Some("access_denied")) => return Err(reject("Hosted browser consent denied")),
            (400, Some("expired_token")) => return Err(reject("Hosted device code expired")),
            (400, Some("invalid_grant" | "invalid_request")) => {
                return Err(reject("Hosted browser grant refused"));
            }
            (
                403,
                Some(
                    code @ ("two_factor_enrollment_required"
                    | "two_factor_verification_required"
                    | "two_factor_required"),
                ),
            ) => return Err(device_token_two_factor_refusal(code, org.or(hint))),
            _ => return Err(device_token_unknown(dir, org.or(hint))),
        }
    };
    let grant = login_grant(&grant, org, hint, &issuer, &requested)
        .map_err(|_| device_token_unknown(dir, org.or(hint)))?;
    if as_assistant && grant.actor_mode() != Some("assistant") {
        return Err(reject(
            "Hosted issuer did not confirm an assistant CLI session for --as-assistant",
        ));
    }
    confirm_login_access_ingress(dir, &issuer, &access)
        .map_err(|_| device_token_unknown(dir, org.or(hint)))?;
    Ok(grant)
}
