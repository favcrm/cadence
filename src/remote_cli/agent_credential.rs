//! CAD-2149 (client half of AOS-502): a managed local session sends its hosted
//! CLI verbs on a credential of its own, bound to its kickoff, instead of its
//! member's login.
//!
//! This is attribution and server-side refusal. A confined review role receives
//! its scoped credential from the peer-authenticated daemon, not member auth
//! or a worker-readable cache.
//!
//! What moves and what does not:
//! - Every hosted CLI verb the managed session sends rides the credential,
//!   except [`stays_on_login`] (wiki and the audit verdicts). `issue review`
//!   rides the credential: its author check compares the reviewer with an
//!   artifact's author, and `issue attach` is recorded as the agent. That is an allowlist of what
//!   keeps the login, so a verb added later defaults to the restricted bearer.
//! - Claim, daemon reports and `agent report` never come through here; they
//!   stay on the member's login.
//! - The credential is minted on the member's login, lazily at first use, and
//!   cached 0600 beside the kickoff's `.bind` file. It lives at most 900 s and
//!   has no refresh token: renewal is a fresh mint.
//!
//! When it is not used, and what that costs:
//! - For `platform_call` and an assigned-review retry (including its read),
//!   an unavailable or refused agent credential stops the action. Retrying
//!   as the member could give the call a person's authority.
//! - Other verbs keep the login when the board has no mint route (404), the
//!   login has no renewable session (409 `renewable_login_required`), or the
//!   tenant answers `human_session_required`. One stderr line names this.
//! - A 401, a 403 `forbidden` and every other refusal is never retried on the
//!   login, or the refusal would be undone.

use std::fs::{self, OpenOptions};
use std::io::{Read, Write};
use std::os::unix::fs::{MetadataExt, OpenOptionsExt};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Instant;

use serde_json::{json, Value};

use super::http::{post, request_timeout};
use super::protocol::{Surface, AUTH_TIMEOUT};
use super::reply::refusal_fields;
use super::session::{renewed_credential, Credential, RENEW_BEFORE, SKEW};
use super::{now, reject, valid_token, RemoteTarget};
use crate::error::{Error, Result};

pub(super) const HUMAN_SESSION_REQUIRED: &str = "human_session_required";
const VERSION: &str = "hosted-cadence-local-assignment.v1";
const FILE_VERSION: &str = "cadence-agent-credential.v1";
/// The longest the board lets a credential live, plus clock skew.
const MAX_LIFETIME: u64 = 900 + SKEW;

/// One managed kickoff's credential: where it is cached and which claim it
/// serves. Built by the CLI from the live kickoff binding.
pub struct AgentSlot {
    pub path: PathBuf,
    pub org: String,
    pub endpoint: String,
    pub org_id: String,
    pub assignment_id: String,
    pub claim_id: String,
    pub generation: u64,
    /// Set once the login is kept, so the line is said once and the next verb
    /// of the same invocation does not ask the board again.
    declined: AtomicBool,
    /// Require an agent credential (never fall back to the member login,
    /// including on wiki/stays_on_login routes). Used for `work_kind: "review"`.
    pub require_agent: bool,
    /// Optional member login directory to mint from when `CADENCE_AUTH_DIR`
    /// is pinned to an empty isolation directory (e.g. `empty-auth`).
    pub mint_auth_dir: Option<PathBuf>,
    /// Review workers ask the daemon to refresh; they never open member auth.
    review_refresh_state: Option<PathBuf>,
    review_turn: Option<String>,
    review_pin: Option<(String, String)>,
    review_credential: Mutex<Option<Credential>>,
}

impl AgentSlot {
    pub fn new(
        path: PathBuf,
        target: &RemoteTarget,
        assignment_id: String,
        claim_id: String,
        generation: u64,
    ) -> Self {
        Self {
            path,
            org: target.org.clone(),
            endpoint: target.endpoint.clone(),
            org_id: target.org_id.clone(),
            assignment_id,
            claim_id,
            generation,
            declined: AtomicBool::new(false),
            require_agent: false,
            mint_auth_dir: None,
            review_refresh_state: None,
            review_turn: None,
            review_pin: None,
            review_credential: Mutex::new(None),
        }
    }

    /// Require scoped agent credentials for every verb and optionally mint
    /// using an explicit member login directory.
    pub fn with_require_agent(mut self, mint_auth_dir: Option<PathBuf>) -> Self {
        self.require_agent = true;
        self.mint_auth_dir = mint_auth_dir;
        self
    }

    fn serves(&self, target: &RemoteTarget) -> bool {
        self.org == target.org && self.endpoint == target.endpoint && self.org_id == target.org_id
    }

    /// Keep the member's login for the rest of this invocation. Says so once.
    pub(super) fn keep_login(&self, note: &impl Fn(&str), why: &str) {
        if !self.declined.swap(true, Ordering::SeqCst) {
            note(&format!(
                "cadence: using your login for hosted verbs, not an agent credential \
                 ({why}); the board will attribute them to you"
            ));
        }
    }

    pub(super) fn declined(&self) -> bool {
        self.declined.load(Ordering::SeqCst)
    }

    /// The board no longer accepts the cached bearer. Drop it so the next use
    /// re-mints instead of failing every verb until it ages out of its own
    /// lifetime.
    pub(super) fn invalidate(&self) {
        if self.review_turn.is_some() {
            *self
                .review_credential
                .lock()
                .unwrap_or_else(|e| e.into_inner()) = None;
        } else {
            let _ = fs::remove_file(&self.path);
        }
    }
}

static BOUND: Mutex<Option<Arc<AgentSlot>>> = Mutex::new(None);

/// Called once by the CLI when it settles a managed caller's destination. A
/// human shell never calls it, so it never reads the cached credential.
pub fn bind_managed_session(slot: AgentSlot) {
    *BOUND.lock().unwrap_or_else(|error| error.into_inner()) = Some(Arc::new(slot));
}

/// Test seam: forget the bound session, so a test can prove a path binds none.
///
/// CAD-2165: debug builds only. A release binary must never carry a hook that
/// can reset the managed-session binding. `debug_assertions` keeps plain
/// `cargo test` and `clippy --all-targets` working (the bin tests call it
/// without the `test-seam` feature) while excluding it from release builds,
/// which the release seam check is there to enforce.
#[doc(hidden)]
#[cfg(any(debug_assertions, feature = "test-seam"))]
pub fn unbind_managed_session() {
    *BOUND.lock().unwrap_or_else(|error| error.into_inner()) = None;
}

/// The session `bind_managed_session` recorded, if this is a managed caller.
pub fn bound_session() -> Option<Arc<AgentSlot>> {
    BOUND
        .lock()
        .unwrap_or_else(|error| error.into_inner())
        .clone()
}

/// Wiki traffic and verdicts keep the member's login (operator decision,
/// AOS-502). An allowlist: anything not named here uses the agent credential.
pub(super) fn stays_on_login(surface: Surface, verb: &str) -> bool {
    matches!(surface, Surface::Wiki) || matches!(verb, "audit_verdict" | "audit_verdict_project")
}

/// Whether this call is sent on the agent credential at all.
pub(super) fn applies<'a>(
    slot: Option<&'a AgentSlot>,
    target: &RemoteTarget,
    surface: Surface,
    verb: &str,
) -> Option<&'a AgentSlot> {
    slot.filter(|slot| {
        slot.serves(target)
            && (slot.require_agent || !stays_on_login(surface, verb))
            && !slot.declined()
    })
}

pub(super) fn platform_agent_required() -> Error {
    Error::invalid(
        "agent_credential_required",
        "A managed platform action needs an agent credential; the member login was not used for the action.",
    )
}

/// Where the bearer came from. A 401 to a fresh mint is the agent's own
/// refusal, but a 401 to a cached one means the cache went stale.
pub(super) enum Source {
    Cached,
    Minted,
}

/// The credential to send now: the cached one while it has time left, else a
/// fresh mint on the member's login. `Ok(None)` means the login is kept (and
/// the one line was said); `Err` means nothing was sent.
pub(super) fn bearer(
    slot: &AgentSlot,
    target: &RemoteTarget,
    dir: &Path,
    deadline: Instant,
    note: &impl Fn(&str),
    allow_login_fallback: bool,
) -> Result<Option<(Credential, Source)>> {
    if slot.declined() {
        return Ok(None);
    }
    let at = now()?;
    if let Some(turn) = &slot.review_turn {
        if let Some(credential) = slot
            .review_credential
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
        {
            if credential.expires_at > at.saturating_add(RENEW_BEFORE) {
                return Ok(Some((credential, Source::Cached)));
            }
        }
        let state = slot
            .review_refresh_state
            .as_ref()
            .ok_or_else(platform_agent_required)?;
        let response = crate::client::rpc_timeout(
            state,
            "hosted_review_refresh",
            json!({ "org": slot.org, "turn_id": turn }),
            request_timeout(deadline, std::time::Duration::from_secs(30))?,
        )?;
        let (fresh_target, fresh_slot) = review_response(state, turn, &slot.org, &response)?;
        if !slot.serves(&fresh_target)
            || slot.assignment_id != fresh_slot.assignment_id
            || slot.claim_id != fresh_slot.claim_id
            || slot.generation != fresh_slot.generation
            || slot.review_pin != fresh_slot.review_pin
            || target.identity != fresh_target.identity
        {
            return Err(platform_agent_required());
        }
        let credential = fresh_slot
            .review_credential
            .into_inner()
            .unwrap_or_else(|e| e.into_inner())
            .ok_or_else(platform_agent_required)?;
        return Ok(Some((credential, Source::Minted)));
    }
    if let Some(cached) = read_cached(slot, target, at) {
        return Ok(Some((cached, Source::Cached)));
    }
    let mint_dir = slot.mint_auth_dir.as_deref().unwrap_or(dir);
    match mint(slot, target, mint_dir, deadline)? {
        Minted::Credential(cred) => {
            // A cache that cannot be written only costs the next process a mint.
            let _ = write_cache(slot, &cred);
            Ok(Some((*cred, Source::Minted)))
        }
        Minted::Keep(why) => {
            if allow_login_fallback {
                slot.keep_login(note, why);
            }
            Ok(None)
        }
    }
}

// The board intersects these review scopes with the member's grant. A subset
// is valid, but unknown or repeated scopes must never cross the review boundary.
fn review_capabilities(value: Option<&Value>) -> bool {
    let Some(items) = value.and_then(Value::as_array) else {
        return false;
    };
    let mut read = false;
    let mut write = false;
    if items.is_empty() {
        return false;
    }
    for item in items {
        let seen = match item.as_str() {
            Some("cli.read") => &mut read,
            Some("cli.write") => &mut write,
            _ => return false,
        };
        if *seen {
            return false;
        }
        *seen = true;
    }
    true
}

/// Mint in daemon custody and return only the short-lived, scope-checked agent
/// credential for delivery to the authenticated active review turn.
#[allow(clippy::too_many_arguments)]
pub fn mint_review_credential(
    slot: &AgentSlot,
    target: &RemoteTarget,
    dir: &Path,
    deadline: Instant,
    issue_id: &str,
    profile_id: &str,
    review_id: &str,
    review_target: &Value,
) -> Result<Value> {
    let login = renewed_credential(dir, target, deadline)?;
    let path = format!(
        "/__platform/hosted-cadence/{}/local-assignments/{}/agent-credential",
        slot.org_id, slot.assignment_id
    );
    let body = json!({
        "version": VERSION,
        "organization_id": slot.org_id,
        "expected_generation": slot.generation,
        "claim_id": slot.claim_id,
    });
    let (status, _, answer) = post(
        &slot.endpoint,
        &path,
        &login.access_token,
        &body,
        request_timeout(deadline, AUTH_TIMEOUT)?,
    )?;
    let answer = answer.ok_or_else(platform_agent_required)?;
    let actor = format!("agents/{profile_id}");
    if status != 200
        || issue_id.is_empty()
        || profile_id.is_empty()
        || review_id.is_empty()
        || !answer
            .pointer("/credential/credential_id")
            .and_then(Value::as_str)
            .is_some_and(|id| !id.is_empty())
        || !review_capabilities(answer.get("capabilities"))
        || answer
            .pointer("/principal/agent_id")
            .and_then(Value::as_str)
            != Some(profile_id)
        || answer.pointer("/principal/actor").and_then(Value::as_str) != Some(actor.as_str())
        || answer
            .pointer("/scope_pin/assignment_kind")
            .and_then(Value::as_str)
            != Some("reviewer")
        || answer
            .pointer("/scope_pin/issue_id")
            .and_then(Value::as_str)
            != Some(issue_id)
        || answer
            .pointer("/scope_pin/profile_id")
            .and_then(Value::as_str)
            != Some(profile_id)
        || answer
            .pointer("/scope_pin/review_id")
            .and_then(Value::as_str)
            != Some(review_id)
        || answer.pointer("/scope_pin/target") != Some(review_target)
    {
        return Err(platform_agent_required());
    }
    let credential = validated(slot, target, Some(&answer), now()?)?;
    Ok(json!({
        "access_token": credential.access_token,
        "expires_at": credential.expires_at,
        "capabilities": credential.capabilities,
    }))
}

/// Bind a response produced by the peer-authenticated daemon, never a worker file.
pub fn review_response(
    state: &Path,
    turn: &str,
    expected_org: &str,
    response: &Value,
) -> Result<(RemoteTarget, AgentSlot)> {
    let text = |key: &str| {
        response
            .get(key)
            .and_then(Value::as_str)
            .filter(|s| !s.is_empty())
            .ok_or_else(platform_agent_required)
    };
    if text("org")? != expected_org
        || turn.is_empty()
        || !matches!(text("reviewer_role")?, "reviewer" | "security-reviewer")
    {
        return Err(platform_agent_required());
    }
    let target = RemoteTarget {
        org: expected_org.to_owned(),
        endpoint: text("endpoint")?.to_owned(),
        org_id: text("organization_id")?.to_owned(),
        identity: Some(super::CliIdentityPin {
            subject_id: text("subject_id")?.to_owned(),
            issuer: text("issuer")?.to_owned(),
        }),
    };
    let mut slot = AgentSlot::new(
        PathBuf::new(),
        &target,
        text("assignment_id")?.to_owned(),
        text("claim_id")?.to_owned(),
        response
            .get("generation")
            .and_then(Value::as_u64)
            .ok_or_else(platform_agent_required)?,
    );
    slot.review_pin = Some((
        text("review_id")?.to_owned(),
        text("reviewer_role")?.to_owned(),
    ));
    let credential = response
        .get("credential")
        .ok_or_else(platform_agent_required)?;
    let token = credential
        .get("access_token")
        .and_then(Value::as_str)
        .ok_or_else(platform_agent_required)?;
    let expires = credential
        .get("expires_at")
        .and_then(Value::as_u64)
        .ok_or_else(platform_agent_required)?;
    if !review_capabilities(credential.get("capabilities")) {
        return Err(platform_agent_required());
    }
    let capabilities: Vec<String> = credential
        .get("capabilities")
        .and_then(Value::as_array)
        .ok_or_else(platform_agent_required)?
        .iter()
        .map(|value| {
            value
                .as_str()
                .filter(|s| !s.is_empty())
                .map(str::to_owned)
                .ok_or_else(platform_agent_required)
        })
        .collect::<Result<_>>()?;
    let at = now()?;
    if !valid_token(token, "hct_")
        || capabilities.is_empty()
        || expires <= at.saturating_add(SKEW)
        || expires > at.saturating_add(MAX_LIFETIME)
    {
        return Err(platform_agent_required());
    }
    slot.require_agent = true;
    slot.review_refresh_state = Some(state.to_path_buf());
    slot.review_turn = Some(turn.to_owned());
    *slot
        .review_credential
        .lock()
        .unwrap_or_else(|e| e.into_inner()) = Some(credential_from(
        &target,
        token.to_owned(),
        capabilities,
        expires,
    ));
    Ok((target, slot))
}

enum Minted {
    Credential(Box<Credential>),
    Keep(&'static str),
}

fn credential_from(
    target: &RemoteTarget,
    token: String,
    capabilities: Vec<String>,
    expires_at: u64,
) -> Credential {
    Credential {
        organization_id: target.org_id.clone(),
        organization_slug: Some(target.org.clone()),
        audience: target.endpoint.clone(),
        issuer: target.identity.as_ref().map(|pin| pin.issuer.clone()),
        // `sub` stays the member on the board, so receipts that name the
        // sender still correlate.
        subject_id: target.identity.as_ref().map(|pin| pin.subject_id.clone()),
        capabilities,
        access_token: token,
        expires_at,
        cli_session: None,
        pending: None,
    }
}

fn mint(slot: &AgentSlot, target: &RemoteTarget, dir: &Path, deadline: Instant) -> Result<Minted> {
    let login = renewed_credential(dir, target, deadline)?;
    let path = format!(
        "/__platform/hosted-cadence/{}/local-assignments/{}/agent-credential",
        slot.org_id, slot.assignment_id
    );
    let body = json!({
        "version": VERSION,
        "organization_id": slot.org_id,
        "expected_generation": slot.generation,
        "claim_id": slot.claim_id,
    });
    let (status, _, answer) = post(
        &slot.endpoint,
        &path,
        &login.access_token,
        &body,
        request_timeout(deadline, AUTH_TIMEOUT)?,
    )
    .map_err(|error| {
        reject(format!(
            "could not ask for this session's agent credential ({error}); nothing was \
             sent, and your login was not used in its place — retry later"
        ))
    })?;
    // After the wire call, as login renewal does: a slow board must not age a
    // good answer out of its own lifetime.
    let at = now()?;
    let code = refusal_fields(answer.as_ref()).0;
    match mint_outcome(status, code) {
        MintOutcome::Issued => validated(slot, target, answer.as_ref(), at)
            .map(|cred| Minted::Credential(Box::new(cred))),
        MintOutcome::Keep(why) => Ok(Minted::Keep(why)),
        MintOutcome::Server => Err(reject(format!(
            "the board could not issue this session's agent credential (HTTP {status}); \
             nothing was sent, and your login was not used in its place — retry later"
        ))),
        MintOutcome::Refused => Err(reject(format!(
            "the board refused this session's agent credential (HTTP {status}{}); \
             nothing was sent, and your login was not used in its place",
            code.map_or(String::new(), |code| format!(", {code}"))
        ))),
    }
}

/// What one mint answer means. Only a `200` issues a credential, and only the
/// two documented compatibility answers keep the member's login; every other
/// answer refuses, because falling back would undo a refusal.
enum MintOutcome {
    Issued,
    Keep(&'static str),
    Server,
    Refused,
}

fn mint_outcome(status: u16, code: Option<&str>) -> MintOutcome {
    match (status, code) {
        (200, _) => MintOutcome::Issued,
        (404, _) => MintOutcome::Keep("this board does not offer one"),
        (409, Some("renewable_login_required")) => {
            MintOutcome::Keep("your login has no renewable session to bind it to")
        }
        (500..=599, _) => MintOutcome::Server,
        _ => MintOutcome::Refused,
    }
}

/// A 200 only counts when it names this claim and carries a usable bearer.
/// `at` is read after the answer arrived; the lifetime is bounded from the
/// board's own `issued_at`, never from when this client started asking.
pub(super) fn validated(
    slot: &AgentSlot,
    target: &RemoteTarget,
    answer: Option<&Value>,
    at: u64,
) -> Result<Credential> {
    let unusable =
        || reject("the board's agent credential answer was not usable; nothing was sent");
    let answer = answer.ok_or_else(unusable)?;
    let text = |pointer: &str| answer.pointer(pointer).and_then(Value::as_str);
    let credential = answer.get("credential").ok_or_else(unusable)?;
    let token = credential.get("access_token").and_then(Value::as_str);
    let expires_at = credential.get("expires_at").and_then(Value::as_u64);
    let issued_at = credential.get("issued_at").and_then(Value::as_u64);
    let capabilities: Option<Vec<String>> = answer
        .get("capabilities")
        .and_then(Value::as_array)
        .map(|values| {
            values
                .iter()
                .filter_map(|value| value.as_str().map(str::to_owned))
                .collect()
        });
    let (Some(token), Some(expires_at), Some(issued_at), Some(capabilities)) =
        (token, expires_at, issued_at, capabilities)
    else {
        return Err(unusable());
    };
    if text("/version") != Some(VERSION)
        || text("/assignment_id") != Some(slot.assignment_id.as_str())
        || text("/claim_id") != Some(slot.claim_id.as_str())
        || answer.get("generation").and_then(Value::as_u64) != Some(slot.generation)
        || text("/principal/kind") != Some("agent")
        || credential.get("token_type").and_then(Value::as_str) != Some("Bearer")
        || credential.get("renewal").and_then(Value::as_str) != Some("remint")
        || !valid_token(token, "hct_")
        || issued_at > at.saturating_add(SKEW)
        || expires_at <= at.saturating_add(SKEW)
        || expires_at > issued_at.saturating_add(MAX_LIFETIME)
        || capabilities.is_empty()
    {
        return Err(unusable());
    }
    Ok(credential_from(
        target,
        token.to_owned(),
        capabilities,
        expires_at,
    ))
}

fn read_cached(slot: &AgentSlot, target: &RemoteTarget, at: u64) -> Option<Credential> {
    let file = OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(&slot.path)
        .ok()?;
    let meta = file.metadata().ok()?;
    if !meta.is_file()
        || meta.uid() != unsafe { libc::geteuid() }
        || meta.mode() & 0o077 != 0
        || meta.len() > 8192
    {
        return None;
    }
    let mut raw = Vec::new();
    file.take(8193).read_to_end(&mut raw).ok()?;
    let value: Value = serde_json::from_slice(&raw).ok()?;
    let text = |key: &str| value.get(key).and_then(Value::as_str);
    let token = text("access_token")?;
    let expires_at = value.get("expires_at").and_then(Value::as_u64)?;
    let capabilities: Vec<String> = value
        .get("capabilities")?
        .as_array()?
        .iter()
        .filter_map(|value| value.as_str().map(str::to_owned))
        .collect();
    // The file must still be for exactly this claim and destination, and have
    // time left. Anything else is as if there were no file.
    if text("version") != Some(FILE_VERSION)
        || text("assignment_id") != Some(slot.assignment_id.as_str())
        || text("claim_id") != Some(slot.claim_id.as_str())
        || value.get("generation").and_then(Value::as_u64) != Some(slot.generation)
        || text("organization_id") != Some(slot.org_id.as_str())
        || text("audience") != Some(slot.endpoint.as_str())
        || !valid_token(token, "hct_")
        || expires_at <= at.saturating_add(RENEW_BEFORE)
        || expires_at > at.saturating_add(MAX_LIFETIME)
        || capabilities.is_empty()
    {
        return None;
    }
    Some(credential_from(
        target,
        token.to_owned(),
        capabilities,
        expires_at,
    ))
}

fn write_cache(slot: &AgentSlot, cred: &Credential) -> Result<()> {
    let body = json!({
        "version": FILE_VERSION,
        "assignment_id": slot.assignment_id,
        "claim_id": slot.claim_id,
        "generation": slot.generation,
        "organization_id": slot.org_id,
        "audience": slot.endpoint,
        "capabilities": cred.capabilities,
        "access_token": cred.access_token,
        "expires_at": cred.expires_at,
    });
    // A finished assignment leaves a tombstone beside the cache. Check it
    // before and after publishing, so a write that races the drop can never
    // leave a token on disk: whichever path runs last removes the cache.
    let tombstone = slot.path.with_extension("agent.dropped");
    let ended = || reject("the assignment has ended; the credential was not kept");
    if fs::symlink_metadata(&tombstone).is_ok() {
        let _ = fs::remove_file(&slot.path);
        return Err(ended());
    }
    let nonce = uuid::Uuid::new_v4().simple();
    let name = slot
        .path
        .file_name()
        .and_then(|name| name.to_str())
        .unwrap_or("agent");
    let tmp = slot.path.with_file_name(format!(".{name}.{nonce}.tmp"));
    let mut file = OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .custom_flags(libc::O_NOFOLLOW | libc::O_CLOEXEC)
        .open(&tmp)?;
    let result = (|| {
        file.write_all(body.to_string().as_bytes())?;
        file.sync_all()?;
        if fs::symlink_metadata(&tombstone).is_ok() {
            return Err(ended());
        }
        fs::rename(&tmp, &slot.path)?;
        if fs::symlink_metadata(&tombstone).is_ok() {
            let _ = fs::remove_file(&slot.path);
            return Err(ended());
        }
        Ok(())
    })();
    if result.is_err() {
        let _ = fs::remove_file(&tmp);
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cad3199_review_capabilities_accept_each_granted_subset() {
        for capabilities in [
            json!(["cli.read"]),
            json!(["cli.write"]),
            json!(["cli.read", "cli.write"]),
            json!(["cli.write", "cli.read"]),
        ] {
            assert!(review_capabilities(Some(&capabilities)));
        }
    }

    // CAD-2165: only the two documented compatibility answers keep the
    // member's login. A refusal is never turned into a fallback, because that
    // would undo the refusal.
    #[test]
    fn only_404_and_renewable_login_keep_the_login() {
        assert!(matches!(mint_outcome(200, None), MintOutcome::Issued));
        assert!(matches!(mint_outcome(404, None), MintOutcome::Keep(_)));
        assert!(matches!(
            mint_outcome(409, Some("renewable_login_required")),
            MintOutcome::Keep(_)
        ));
        for (status, code) in [
            (401, Some("unauthorized")),
            (403, Some("human_session_required")),
            (403, Some("forbidden")),
            (409, Some("other_conflict")),
            (400, None),
        ] {
            assert!(
                matches!(mint_outcome(status, code), MintOutcome::Refused),
                "{status} {code:?} must refuse"
            );
        }
        assert!(matches!(mint_outcome(503, None), MintOutcome::Server));
    }

    // CAD-2165: the drop's tombstone wins over a cache write, so a token
    // cannot be re-published after the assignment ended.
    #[test]
    fn a_tombstoned_assignment_keeps_no_cached_token() {
        let dir = std::env::temp_dir().join(format!("cad2165-cache-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let target = RemoteTarget {
            org: "acme".into(),
            endpoint: "https://alpha.example".into(),
            org_id: "ws_alpha".into(),
            identity: None,
        };
        let path = dir.join("msg_1.agent");
        let slot = AgentSlot::new(path.clone(), &target, "hla_x".into(), "hlc_y".into(), 1);
        let cred = credential_from(
            &target,
            format!("hct_{}", "a".repeat(43)),
            vec!["cli.read".into()],
            4_000_000_000,
        );
        write_cache(&slot, &cred).unwrap();
        assert!(path.exists());
        std::fs::write(path.with_extension("agent.dropped"), b"1\n").unwrap();
        write_cache(&slot, &cred).unwrap_err();
        assert!(!path.exists(), "a cache write after the drop kept a token");
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
