//! CAD-1380/AOS-216: `member_*` daemon RPC handlers — the member plane the
//! board's `/api/assist/<verb>` route relays to.
//!
//! A member never reaches the daemon's Unix socket and never carries an
//! agent/operator caller identity. The member proof is the **signed
//! assistant envelope itself** (`member_envelope`): the `/api/assist/*`
//! route verifies it, consumes its single-use `jti` at the HTTP boundary
//! (the ONE defined replay-consumption point), and forwards the raw signed
//! bytes to the daemon; the daemon then **re-verifies the Ed25519
//! signature and every claim pin against its own `board-identity.json` +
//! the platform JWKS** — daemon-verifiable authority, so the board relay
//! (or any caller) can never widen member authority by asserting a
//! `member_as`-style field it merely claims. The daemon does NOT re-consume
//! the jti (the route is the single consumption point); it re-checks the
//! cryptography only.
//!
//! `member_envelope` is honored only on a daemon-proven operator/board
//! connection — the channel the board's relay runs on. An agent
//! connection, an unproven connection, or any caller presenting a
//! `member_envelope` is refused at `proven_operator` before the envelope
//! is even read. After cryptographic re-verify the daemon re-binds the
//! envelope's `(org, sub, assistant)` to the stored `assistants` row it
//! owns (created by daemon-side provisioning, never by request), refusing
//! a triple naming no binding, a different org, or a non-`active` state.
//!
//! Every member effect re-checks the stored binding's `state` — `active`
//! admits, `revoked`/`archived` refuse. The live platform-membership
//! check happens on the board side at mint + at every `/call`
//! (`resolveWikiActor` re-reads `workspace_members`); a removed member
//! cannot mint or call. The deferred-effect commit-time revalidation
//! (kickoff §4) the platform's `POST /__platform/assistant/revalidate`
//! supplies is NOT yet invoked from a daemon commit path — see the
//! "Open gaps" note in the interface doc; no revocation acceptance is
//! claimed for a queued/resumed effect beyond the stored-binding refuse.

use super::*;

#[path = "members_rpc/assist.rs"]
mod assist;
#[path = "members_rpc/context.rs"]
mod context;
#[path = "members_rpc/jobs.rs"]
mod jobs;
#[path = "members_rpc/policy.rs"]
mod policy;
#[path = "members_rpc/runtime.rs"]
mod runtime;

pub(super) use context::{MemberContextTracker, MemberDeliveredContext, MemberRefreshTarget};

/// Refuse any request field outside `allowed` — the member surface admits
/// only `member_envelope` plus the verb's own arguments; an unlisted or
/// identity field is never silently dropped.
fn reject_unknown_fields(params: &Value, allowed: &[&str], verb: &str) -> Result<()> {
    let object = params
        .as_object()
        .ok_or_else(|| Error::rejected(format!("{verb} takes an object")))?;
    if let Some(field) = object.keys().find(|k| !allowed.contains(&k.as_str())) {
        return Err(Error::rejected(format!(
            "{verb} takes {} only; field '{field}' is not accepted",
            allowed.join(", ")
        )));
    }
    Ok(())
}

/// A daemon-proven member caller — bound to a stored assistant row AND
/// re-verified against the signed envelope the board relayed.
pub(crate) struct MemberCaller {
    pub org: String,
    pub sub: String,
    pub assistant_id: String,
    /// The daemon-owned agent alias the assistant runs as.
    pub alias: String,
    pub conversation_id: Option<String>,
    /// Binding state at admission (re-checked every effect; `active` only).
    #[allow(dead_code)]
    pub state: String,
    /// The envelope's issuing credential — the member's recorded authority
    /// provenance a deferred commit re-proves.
    pub credential_id: String,
}

/// The operation + scope + (optional) job + op provenance a
/// `member_authority_live` re-prove carries — the strict revalidate
/// body's bound fields. `op_credential_id` is the queued effect's own
/// CAD-1380 R4: pending assist intents drained per tick (oldest first).
pub(super) const ASSIST_NOTICE_BATCH: usize = 20;

/// Missing, unreadable, ambiguous and already-claimed issues share a refusal
/// that names neither the issue nor any existing job.
const MEMBER_JOB_ISSUE_UNAVAILABLE: &str =
    "member job request refused: the requested issue is unavailable";

/// A bounded, single-line diagnostic for an unresolved intent (no secrets:
/// the reason is a refusal message, never a credential).
fn bounded_reason(text: &str) -> String {
    text.chars().filter(|c| !c.is_control()).take(240).collect()
}

/// A required string field of a stored intent; empty or absent refuses.
fn intent_str(payload: &Value, key: &str) -> Option<String> {
    payload
        .get(key)
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
}

/// recorded `assist_requests.credential_id` — required for
/// `job_dispatch`, absent for every assistant-resource verb.
pub(super) struct MemberReprove<'a> {
    pub operation: &'a str,
    pub scope: &'a str,
    pub job_id: Option<&'a str>,
    /// The queued effect's own recorded provenance — required for
    /// `job_dispatch`, absent for every other op. The platform re-proves
    /// THIS credential live, never the binding's latest pin.
    pub op_credential_id: Option<&'a str>,
}

/// CAD-2215: pending accepted requests visited per autonomous promotion
/// sweep. Bounded so one tick never holds the publication lock or a store
/// connection over an unbounded scan.
pub(super) const ASSIST_REQUEST_BATCH: usize = 20;

/// One autonomous promotion outcome, keyed by the owner-facing request id.
/// The sweep returns these so the watch log and an independent test can
/// witness every attempt (`created`/`pending`/`refused`/`failed`) without
/// elapsed-time assumptions. This is the production trigger's return
/// value, not a test-only side channel.
#[derive(Debug, Clone, PartialEq, Eq)]
#[doc(hidden)]
pub struct AssistPromotion {
    pub request_id: String,
    /// `created`, `pending`, `refused` or `failed`.
    pub outcome: &'static str,
}

/// Daemon-side JWKS cache for the assist family — independent of the HTTP
/// route's, so the daemon's re-verify does not depend on the route's cache.
static MEMBER_JWKS: Mutex<crate::board_identity::JwksCache> =
    Mutex::new(crate::board_identity::JwksCache::new());
