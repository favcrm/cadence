//! CAD-1019 slice 2: the remote CLI transport — allowlisted verbs over the
//! AgenticOS `POST /__platform/cli/{authorize,call}` relay (AOS-128, contract
//! `docs/design/remote-cli.md`) and the `POST /__platform/wiki/{authorize,call}`
//! wiki relay for the wiki actions (CAD-1401). A selected `Remote` org routes a
//! command here instead of the local daemon socket; there is no local fallback.
//!
//! Wire contract (pinned to `origin/cadence/aos-128-hosted-cadence-cli-allowlisted-p`,
//! `hosted-cadence-auth.ts` + `board/routes.ts` + `hosted-cadence/wiki.ts`):
//!
//! - `POST {endpoint}/__platform/cli/authorize` — bearer `hct_` → server-minted
//!   cli actor envelope. Body is exactly `{version:"hosted-cadence-cli.v1",
//!   organization_id, audience, requested_scopes:["cli.read","cli.write"],
//!   ttl_seconds}` (a strict object — an extra key is `invalid_request`).
//!   Container commands consume the envelope's `jti` in the native handler.
//!   Platform team writes claim a canonical, audited first-mutation receipt;
//!   roster reads and no-effect lookups do not consume an unused mutation nonce.
//!   [`call_once`] still mints a fresh envelope for every invocation and retry.
//!   `503 waking` is returned before any container forward, but a later failure
//!   can follow a committed effect. Never reuse an envelope or retry an uncertain
//!   mutation as though it had failed.
//! - `POST {endpoint}/__platform/cli/call` — same bearer + `{version,
//!   envelope, verb, arguments?}` — `verb` is one of
//!   [`REMOTE_VERBS`]; platform team arguments dispatch in the Worker without
//!   waking a container; other arguments reach `/api/cli/<verb>`. Authority keys
//!   (`actor`, `org`, `user`, `as`, `principal`, `wiki_as`) are refused
//!   server-side; this client never sends them. A team `role` argument is the
//!   requested *target* role, not caller authority: it is validated against
//!   `owner`/`member` and never establishes the caller's own role.
//! - `401/403` — the bearer no longer resolves to a live principal: re-login.
//! - `503 {"state":"waking","retry_after_s":N}` + `Retry-After` — the company
//!   container is waking; wait and retry inside the wake budget. A retry is
//!   safe: the refusal came back before the verb ran. `wake_failed`
//!   (`runtime_stopped`/`not_found`/`unavailable`) and every other failure
//!   end the command — never a redirect chase, never another org, never local.
//!
//! CAD-2001 adds the project-scoped review-evidence verbs
//! ([`PROJECT_SCOPED_GATE_VERBS`]). Each carries an explicit `project`, and
//! the two approvals also carry the `issue` they authorize, so no read can
//! answer from another project's evidence and no write is authorized by a
//! repo's first project. They are newer than the tenant that serves them: the
//! release order is the tenant server first, then this client, and a tenant
//! that does not know the name is refused by `tenant_cannot_serve` with
//! that order named. The older repo-scoped verbs stay in the tenant for old
//! clients; this build never sends them for the gate or the operator and
//! never falls back to them when the project is known.

use std::fs::File;
use std::time::{SystemTime, UNIX_EPOCH};

#[cfg(test)]
use serde_json::Map;
use serde_json::Value;

use crate::error::{Error, Result};

mod agent;
mod artifact;
mod call;
mod cloud_peer;
mod delivery;
mod http;
mod issue;
mod message;
mod platform;
mod protocol;
mod reply;
mod session;
mod settings;
mod team;
mod web;
mod wiki;

pub use artifact::{
    artifact_tenant_too_old, submit_document, template_tenant_too_old, upload_artifact,
    upload_artifact_for_slot, upload_template, DOCUMENT_LIFECYCLE_UNAVAILABLE,
};
pub(crate) use call::call_bounded;
pub use call::{call_verb, call_verb_for_slot};
pub use cloud_peer::{
    cloud_agent_credential, cloud_agent_credential_owned, cloud_agent_enroll_post,
    cloud_agent_identity, cloud_agent_peer_owner, cloud_agent_peer_post, cloud_agent_peer_ready,
    cloud_agent_post, cloud_agent_save_peer,
};
pub use delivery::{
    HOSTED_MERGE_GATE_VERBS, PROJECT_SCOPED_GATE_VERBS, VERDICT_AGENT_REVIEWS_UNSUPPORTED,
    VERDICT_BODY_UNSUPPORTED,
};
pub use issue::ISSUE_LS_LIMIT_UNSUPPORTED;
pub use platform::{
    connected_effect_stage_answer, connection_authorization_url, connection_list_answer,
    connection_providers_answer, connection_toolkit_slug, contains_qr_key,
    project_whatsapp_connection_answer,
};
pub(crate) use protocol::mutation_reconcile;
pub use protocol::{
    settings_op_scope, REMOTE_MASTER_STATUS_VERB, REMOTE_SETTINGS_VERB, REMOTE_VERBS,
    WAKE_TIMEOUT_DEFAULT,
};
pub use reply::REMOTE_CREDENTIAL_UNCERTAIN;
pub(crate) use session::private_lock;
pub use session::{
    assignment_coordination_lock, cli_material, cli_material_until, local_status, logout,
    saved_capabilities, status_report,
};
pub use web::{
    account_image_identity, account_image_request, account_image_targets, endpoint_request,
    support_request, web_credential_saved, web_envelope, web_identity, web_request,
};
pub(crate) use wiki::is_wiki_copy_refusal;
#[cfg(test)]
pub(crate) use wiki::wiki_copy_refusal_codes;
pub use wiki::{upload_file, WIKI_ACTIONS};

#[cfg(test)]
use sha2::{Digest, Sha256};
#[cfg(test)]
use std::fs::{self, OpenOptions};
#[cfg(test)]
use std::io::Read;
#[cfg(test)]
use std::os::unix::fs::OpenOptionsExt;
#[cfg(test)]
use std::path::Path;
#[cfg(test)]
use std::time::{Duration, Instant};

#[cfg(test)]
use artifact::{
    artifact_receipt, artifact_refusal, submit_document_in, upload_artifact_in, upload_template_in,
};
#[cfg(test)]
use call::{call_verb_in, call_verb_until, call_verb_until_retry};
#[cfg(test)]
use delivery::{
    policy_receipt_correlates, review_claim_receipt_correlates, review_diff_page_usable,
    review_submit_receipt_correlates, tenant_cannot_serve,
};
#[cfg(test)]
use issue::{issue_receipt_correlates, timeline_board_too_old};
#[cfg(test)]
use protocol::{
    call_effect, cli_requested_scopes, lost_mutation_note, mutating_cli_verb, Effect, Surface,
    CLI_VERSION, WIKI_VERSION,
};
#[cfg(test)]
use reply::{
    classify, decode_refusal, message_family_refusal, refusal_correlation, refusal_message,
    Refusal, Verdict,
};
#[cfg(test)]
use session::{
    exact_object, load_credential, local_status_at, renewal_refusal, renewal_session_ended,
    renewed_credential_with, same_capabilities_json, valid_capabilities, validate_renewal_response,
    CliSession, Credential, PendingRenewal,
};
#[cfg(test)]
use web::{endpoint_request_in, support_request_in};
#[cfg(test)]
use wiki::{
    upload_file_in, upload_receipt_correlates, wiki_copy_refusal, wiki_copy_unserved,
    wiki_transfer_shape, wiki_write_receipt_correlates, WIKI_COPY_REFUSALS,
};

/// The tenant's `requiredText` uses ECMAScript `String.trim`, whose whitespace
/// differs from Rust's (notably U+FEFF is trimmed, while U+0085 is not).
fn trim_tenant_text(value: &str) -> &str {
    value.trim_matches(|c| {
        matches!(
            c,
            '\u{0009}'..='\u{000d}'
                | '\u{0020}'
                | '\u{00a0}'
                | '\u{1680}'
                | '\u{2000}'..='\u{200a}'
                | '\u{2028}'
                | '\u{2029}'
                | '\u{202f}'
                | '\u{205f}'
                | '\u{3000}'
                | '\u{feff}'
        )
    })
}

/// A present wire string that the membership schema requires nonempty.
fn nonempty_text(value: Option<&Value>) -> Option<&str> {
    value
        .and_then(Value::as_str)
        .filter(|text| !text.is_empty())
}

/// A `401`: the bearer is not accepted. A managed caller may drop a cached
/// agent credential and re-mint once; it must never fall back to the login.
pub(super) const CREDENTIAL_REJECTED: &str = "credential_rejected";

/// A resolved remote org destination, pinned once per invocation.
/// Ordinary selection reads the registry (`cli::org::resolve`): `org` is
/// the issuer-verified slug, and `endpoint`/`org_id` come from the grant
/// recorded at login. A managed caller with one live kickoff copies those
/// three fields from that binding instead, then still requires the saved
/// credential for this destination to name the original member and issuer.
/// Nothing here is caller-mutable mid-command.
#[derive(Clone, Debug)]
pub struct RemoteTarget {
    pub org: String,
    pub endpoint: String,
    pub org_id: String,
    /// Original actor identity for assignment-bound calls; checked on every
    /// credential load, including renewal and post-resolution reloads.
    pub identity: Option<CliIdentityPin>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CliIdentityPin {
    pub subject_id: String,
    pub issuer: String,
}

fn reject(message: impl Into<String>) -> Error {
    Error::rejected(message.into())
}

fn now() -> Result<u64> {
    Ok(SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_err(|_| reject("invalid system clock"))?
        .as_secs())
}

#[cfg(any(test, feature = "ops-test-support"))]
thread_local! {
    #[doc(hidden)]
    pub static CREDENTIAL_WAITING: std::cell::RefCell<Option<std::sync::mpsc::Sender<()>>> = const { std::cell::RefCell::new(None) };
}

/// The fixed coordination namespaces used by the local assignment protocol.
#[doc(hidden)]
pub enum AssignmentCoordinationLock<'a> {
    Ledger,
    Assignment {
        organization: &'a str,
        assignment: &'a str,
    },
    EventConfig,
    EventInbox,
    WorkspaceOwner {
        organization: &'a str,
    },
}

/// Holds the coordination lock until dropped, without exposing its file.
#[doc(hidden)]
pub struct AssignmentCoordinationGuard {
    _file: File,
}

fn valid_id(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= 200
        && value
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"_-".contains(&b))
}

fn valid_token(value: &str, prefix: &str) -> bool {
    value.strip_prefix(prefix).is_some_and(|s| {
        s.len() == 43
            && s.bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"_-".contains(&b))
    })
}

/// What one `artifact put` asks for. The server's answer says what happened.
pub struct ArtifactUpload<'a> {
    pub kind: &'a str,
    pub title: &'a str,
    pub id: Option<&'a str>,
    pub issue: Option<&'a str>,
    pub label: Option<&'a str>,
    pub customer: Option<&'a str>,
    pub file_name: &'a str,
    pub bytes: &'a [u8],
}

/// CAD-2316 / AOS-481: what one `POST /__platform/templates/upload` sends.
pub struct TemplateUpload<'a> {
    pub media_type: &'a str,
    pub file_name: &'a str,
    pub bytes: &'a [u8],
}

/// Run one allowlisted remote verb: a [`REMOTE_VERBS`] cli verb or a
/// [`WIKI_ACTIONS`] wiki action. The verb must be in one of them (a bug in
/// the caller is a local refusal, never a request). The credential is loaded and checked against `target` before
/// the first byte is sent; wake retries re-mint the envelope per attempt
/// and are bounded by `wake_timeout` seconds. Progress goes to `note`
/// (stderr at the call site); the returned Value is the remote's JSON body.
/// What one remote verb answered: `Ok` — the verb's JSON body (a read
/// result or a confirmed write), or `Conflict` — the checked write
/// conflict body (`{conflict, current_rev, card, error}`) the remote
/// answered instead of writing. A conflict is a verdict, not an
/// error: the call itself succeeded and proved nothing was written.
#[derive(Debug)]
pub enum RemoteAnswer {
    Ok(Value),
    Conflict(Value),
}

pub struct CliMaterial {
    pub access_token: String,
    pub subject_id: Option<String>,
    pub issuer: Option<String>,
}

/// Non-secret saved-login identity. Generation and bearer rotation are not
/// identity changes; a different login session is. Deserialization grants no
/// authority: every operation compares this receipt with private custody.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AccountImageIdentity {
    pub org: String,
    pub organization_id: String,
    pub audience: String,
    pub issuer: String,
    pub subject_id: String,
    pub session_id: String,
    pub absolute_expires_at: u64,
}

#[derive(Debug, Clone)]
pub enum AccountImageOperation {
    Quote,
    /// Image-to-image rate. Text-to-image stays `Quote`.
    QuoteReference,
    Submit {
        input: Value,
        idempotency_key: String,
    },
    Job {
        job_id: String,
    },
    Artifact {
        reference: String,
    },
}

/// JSON operations use `body`; only Artifact returns `bytes`/`content_type`.
/// Neither representation contains a credential or a caller-selected URL.
pub struct AccountImageResponse {
    pub status: u16,
    pub body: Option<Value>,
    pub content_type: Option<String>,
    pub bytes: Vec<u8>,
}

/// CAD-1429: a Publish Web management request. Only a verified, live `hct_`
/// credential for `target` is used; the bearer is never returned or printed.
/// The required scope is checked against the credential's own stored grant
/// (`web.read` or `web.prepare`); the server enforces it again per route.
/// Redirects are refused and the body is bounded, as for every relay call.
/// The answer is the server's `{ok,data|error}` envelope, unwrapped to `data`
/// on success and to the stable server `code` on refusal.
pub struct WebResponse {
    pub status: u16,
    pub body: Option<Value>,
}

/// CAD-1429: the verified identity a web record is bound to. It comes from the
/// same live credential check as every web request (owner file, issuer pin,
/// audience and org match, renewal). It never carries the token.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct WebIdentity {
    pub org: String,
    pub organization_id: String,
    pub audience: String,
    pub issuer: String,
}

mod actor_credential;
#[doc(hidden)]
#[cfg(any(debug_assertions, feature = "test-seam"))]
pub use actor_credential::unbind_cli_actor;
pub use actor_credential::{
    bind_cli_actor, cli_actor, cli_actor_is_explicit_non_human, cli_actor_is_non_human,
    detect_unmanaged_actor, refuse_non_human_actor, saved_login_is_assistant_only,
    valid_profile_id, CliActor, CliActorMode,
};
mod agent_credential;
pub use agent_credential::{
    bind_managed_session, bound_session, mint_review_credential, review_response, AgentSlot,
};
// The test seam is absent from a release or CI-profile build; only a debug
// build or the explicit `test-seam` feature may reset the session binding.
#[cfg(any(debug_assertions, feature = "test-seam"))]
pub use agent_credential::unbind_managed_session;
pub mod probe;

#[cfg(test)]
mod tests;
