//! Who the board trusts as the operator (CAD-313, CAD-428; ADR 0004
//! phase 1). Exactly one thing makes a board request the operator's: a
//! live **operator session** — an HttpOnly cookie the daemon issued in
//! exchange for a single-use `cadence ui login` link, AND the page's
//! session key in `X-Cadence-Session` ([`SESSION_HEADER`]; a cookie leaked
//! to another port's listener is worthless without it) — presented on
//! the origin it was issued for, by a process tied to no agent. Nothing
//! else does: not a loopback peer, not a relay (nginx, `socat`, an
//! agent's own proxy — the board sees the relay, never who is behind
//! it), not a Host, not a `Tailscale-User-*` or `X-Forwarded-*` header,
//! not the absence of a pane tie.
//!
//! [`board_caller`] is the one rule, as a table ([`decide`]):
//!
//! | session | the TCP peer | caller |
//! |---|---|---|
//! | valid | tied to an agent (pane or managed endpoint) | refused `session_from_agent`; the session is revoked |
//! | valid | the proven `tailscale serve` proxy (CAD-336) | the operator, as `<login> (tailscale)` (no login: refused) |
//! | valid operator | tied to no agent, or unattributable with its client socket alive and another uid's (sshd, tailscaled) | the operator, `operator (ui)` |
//! | valid public | same | the session's named user, `<name> <email> (board)` (CAD-526) |
//! | valid | unattributable otherwise (socket already closed, or ours with no visible owner) | refused `caller_identity` |
//! | none/invalid | tied to an agent | that agent (agent-allowed routes only) |
//! | none/invalid | tied to no agent, a relay, or the proxy | refused `operator_session_required` / `board_session_required` |
//! | none/invalid | unattributable | refused `caller_identity` |
//!
//! A session is bound to its origin: `loopback` — on this board's own
//! name, `cadence-<port>.localhost:<port>` ([`board_host`]), and no
//! other Host, so the cookie is never sent to another port's server;
//! `tailnet` (a request the tailnet proof passes); or `public` (CAD-526)
//! — this instance's configured AgenticOS board host, where the
//! `__Host-aos-board-session` cookie alone is the credential (the
//! contract's session has no page key) and every session names a
//! platform-verified user. Any other request has no origin, so no
//! session. A write that carries a session cookie must also carry
//! `Origin`, and it must be this very request's own scheme and Host —
//! a cookie replayed from another origin, or by a client that sends
//! none, is refused.
//!
//! [`WRITE_ROUTES`] classifies every write, and [`admit`] enforces the
//! class before any handler runs. Operator-only routes additionally run
//! positive process proof on the HTTP peer (`home::prove_operator_peer`):
//! the board is never less strict than the daemon verb it relays.

mod admission;
mod platform;
mod session_http;

use serde_json::{json, Value};
use tiny_http::Request;

pub(crate) use super::board_host;
pub(crate) use super::public_scheme;
#[cfg(test)]
#[allow(unused_imports)]
pub(crate) use super::PUBLIC_COOKIE;
use super::{
    agent_roots, coded_response, guard_fail, header_value, proxied_actor, HttpResp, ServeOpts,
    UI_ACTOR,
};
use crate::client;
use crate::operator_auth::Origin;

#[cfg(test)]
#[allow(unused_imports)]
pub(super) use admission::admit_operator_class;
#[cfg(test)]
#[allow(unused_imports)]
pub(super) use admission::cookie_name;
pub(crate) use admission::session_token_for;
#[allow(unused_imports)]
pub(super) use admission::{
    admit, admit_operator_read, admit_operator_read_caller, admit_read, admit_screen_read,
    anonymous_reads_on, authenticate_peer, board_origin, caller_spelling,
    chat_upload_session_proof, entry_cookie_name, is_board_origin, local_operator_proof,
    policy_caller, public_relay, public_session, read_actor, relay_owner_proof,
    request_origin_kind, Caller, LocalOperatorProof, Named, PublicProof, PublicRelay,
    ReadAdmission, ReadRelayProof, ENTRY_SESSION_REQUIRED, SESSION_HEADER,
};
#[allow(unused_imports)]
use admission::{
    check_entry_session, check_session, entry_session_cookie, request_origin, require_own_origin,
    session_cookie, session_key, ReqOrigin,
};

#[allow(unused_imports)]
pub(super) use platform::{
    dedicated_config, platform_login, platform_read, platform_session, platform_unknown,
    session_bounce,
};
#[cfg(test)]
#[allow(unused_imports)]
pub(super) use platform::{
    safe_dedicated_to, validate_dedicated_config, CLEAR_INTENT, INTENT_COOKIE,
};

#[cfg(test)]
#[allow(unused_imports)]
pub(super) use session_http::cookie_attrs;
#[allow(unused_imports)]
use session_http::require_entry_origin;
#[allow(unused_imports)]
pub(super) use session_http::{
    credential_entry_session_proof, device_code, device_poll, logout, open,
};

#[cfg(test)]
#[allow(unused_imports)]
use tiny_http::Header;

/// What a write route requires (ADR 0004 §5.9).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RouteClass {
    /// An operator session, or a caller attributed to exactly one agent
    /// (which writes as that agent, never as `operator`).
    AgentAllowed,
    /// An operator session (plus process proof on the peer).
    OperatorOnly,
    /// The login exchange and logout: the nonce or the session itself is
    /// the credential.
    Session,
    /// Never over HTTP (memory curation needs a native agent endpoint).
    Refused,
    /// The recipient's one-click unsubscribe (CAD-786): the token in
    /// the path is the only credential — no session, no Origin
    /// check; the handler owns the gate.
    RecipientToken,
    /// A signed-in user preference write. The route still runs the full
    /// browser/session guard; its handler narrows the verified identity
    /// and action (for example, self-only vs organization operator).
    CallerScoped,
    /// CAD-1537: an installed app's own screen — the mount and its read
    /// service calls. The guards run as for a write, and also on a
    /// `--read-only` board; an operator session (with peer proof) or a
    /// named member is admitted, never an agent. The daemon decides per
    /// operation: a member's or read-only board's mount is read-only.
    ScreenRead,
}

/// One write route: method, path pattern (`*` is one non-empty
/// segment), class.
#[derive(Clone, Copy, Debug)]
pub struct WriteRoute {
    pub method: &'static str,
    pub pattern: &'static str,
    pub class: RouteClass,
}

const fn route(method: &'static str, pattern: &'static str, class: RouteClass) -> WriteRoute {
    WriteRoute {
        method,
        pattern,
        class,
    }
}

/// Every write route the board answers, classified in one place — and
/// ENFORCED from here: `write_route` runs [`admit`] on the class before
/// any handler, and the handlers themselves check no caller. A write
/// that matches no entry is [`RouteClass::OperatorOnly`]
/// ([`route_class`]) — a new route fails closed until it is listed.
pub const WRITE_ROUTES: &[WriteRoute] = &[
    route("POST", "/api/approvals/approve", RouteClass::OperatorOnly),
    // CAD-1393: company document templates and drafts — the approval is
    // the operator's alone; drafting is listed operator-only on the board
    // (agents use the daemon RPC or CLI, which share the same rules).
    route("POST", "/api/templates/create", RouteClass::OperatorOnly),
    route("POST", "/api/templates/revise", RouteClass::OperatorOnly),
    route("POST", "/api/templates/approve", RouteClass::OperatorOnly),
    route("POST", "/api/documents/create", RouteClass::OperatorOnly),
    route("POST", "/api/documents/export", RouteClass::OperatorOnly),
    route("POST", "/api/templates/intake", RouteClass::OperatorOnly),
    route("POST", "/api/routines", RouteClass::OperatorOnly),
    route("POST", "/api/routines/*/update", RouteClass::OperatorOnly),
    route("POST", "/api/routines/*/approve", RouteClass::OperatorOnly),
    route("POST", "/api/routines/*/run", RouteClass::OperatorOnly),
    route(
        "POST",
        "/api/routine-runs/*/decide",
        RouteClass::OperatorOnly,
    ),
    route(
        "POST",
        "/api/routine-proposals/*/decide",
        RouteClass::OperatorOnly,
    ),
    route("POST", "/api/routines/*/pause", RouteClass::OperatorOnly),
    route("POST", "/api/routines/*/resume", RouteClass::OperatorOnly),
    route("POST", "/api/routines/*/remove", RouteClass::OperatorOnly),
    route(
        "POST",
        "/api/connections/*/policy",
        RouteClass::OperatorOnly,
    ),
    route(
        "POST",
        "/api/connection-requests/*/continue",
        RouteClass::OperatorOnly,
    ),
    route("POST", "/api/approvals/*/revoke", RouteClass::OperatorOnly),
    route(
        "POST",
        "/api/app-effects/*/resolve",
        RouteClass::OperatorOnly,
    ),
    route(
        "POST",
        "/api/app-installations/*/bindings",
        RouteClass::OperatorOnly,
    ),
    route(
        "POST",
        "/api/app-installations/*/bindings/*/update",
        RouteClass::OperatorOnly,
    ),
    route(
        "POST",
        "/api/app-installations/*/bindings/*/revoke",
        RouteClass::OperatorOnly,
    ),
    route("POST", "/api/app-runs/*/effects", RouteClass::OperatorOnly),
    route(
        "POST",
        "/api/app-effects/*/decide",
        RouteClass::OperatorOnly,
    ),
    route(
        "POST",
        "/api/app-installations/*/assistant/operations/*/decision",
        RouteClass::OperatorOnly,
    ),
    route(
        "POST",
        "/api/app-installations/*/assistant/permissions/*/revoke",
        RouteClass::OperatorOnly,
    ),
    route(
        "POST",
        "/api/app-installations/*/assistant/permissions/block",
        RouteClass::OperatorOnly,
    ),
    route(
        "POST",
        "/api/app-effects/*/publish-now",
        RouteClass::OperatorOnly,
    ),
    route(
        "POST",
        "/api/app-effects/*/confirm-publish",
        RouteClass::OperatorOnly,
    ),
    route(
        "POST",
        "/api/app-installations/*/contexts",
        RouteClass::OperatorOnly,
    ),
    route(
        "POST",
        "/api/app-installations/*/contexts/*/update",
        RouteClass::OperatorOnly,
    ),
    route(
        "POST",
        "/api/app-installations/*/contexts/*/archive",
        RouteClass::OperatorOnly,
    ),
    route(
        "POST",
        "/api/app-installations/*/contexts/*/records",
        RouteClass::OperatorOnly,
    ),
    route(
        "POST",
        "/api/app-installations/*/contexts/*/records/*/update",
        RouteClass::OperatorOnly,
    ),
    route("POST", "/api/connections", RouteClass::OperatorOnly),
    // CAD-1085: board-origin human Continue mints one purpose/RID-bound
    // entry nonce; the secret routes remain entry-origin only.
    route(
        "POST",
        "/api/credential-entry/prepare",
        RouteClass::OperatorOnly,
    ),
    route(
        "POST",
        "/api/connections/*/rotate",
        RouteClass::OperatorOnly,
    ),
    route(
        "POST",
        "/api/connections/*/revoke",
        RouteClass::OperatorOnly,
    ),
    route(
        "POST",
        "/api/connections/*/status",
        RouteClass::OperatorOnly,
    ),
    route("POST", "/api/connections/*/test", RouteClass::OperatorOnly),
    route("POST", "/api/app-runs", RouteClass::OperatorOnly),
    // CAD-1123: one operator gesture creates, approves and dispatches.
    route("POST", "/api/app-runs/start", RouteClass::OperatorOnly),
    route(
        "POST",
        "/api/app-installations/*/team",
        RouteClass::OperatorOnly,
    ),
    route("POST", "/api/app-runs/*/approve", RouteClass::OperatorOnly),
    route("POST", "/api/app-runs/*/cancel", RouteClass::OperatorOnly),
    route("POST", "/api/app-runs/*/dispatch", RouteClass::OperatorOnly),
    route("POST", "/api/social-publishes", RouteClass::OperatorOnly),
    // CAD-979: the operator relay for `social_publish_media_import`. Writes a
    // cross-connection upstream media import — proven-operator-only, relayed
    // with the same `operator_connection` gate the underlying verb enforces.
    route(
        "POST",
        "/api/social-media-imports",
        RouteClass::OperatorOnly,
    ),
    route(
        "POST",
        "/api/social-publishes/*/cancel",
        RouteClass::OperatorOnly,
    ),
    // CAD-1041: the operator's send-now posts publicly — listed, never
    // left to the unlisted default.
    route(
        "POST",
        "/api/social-publishes/*/send-now",
        RouteClass::OperatorOnly,
    ),
    // CAD-1123 HP4: publish from the binding and the atomic reschedule.
    route(
        "POST",
        "/api/social-publish-starts",
        RouteClass::OperatorOnly,
    ),
    route(
        "POST",
        "/api/social-publishes/*/reschedule",
        RouteClass::OperatorOnly,
    ),
    route(
        "POST",
        "/api/app-installations/*/approve",
        RouteClass::OperatorOnly,
    ),
    route(
        "POST",
        "/api/app-installations/*/revoke",
        RouteClass::OperatorOnly,
    ),
    // CAD-1194: the install-check — read-only, but it fetches and
    // validates a source on the host, so it is the operator's like install.
    // CAD-1129: the apps Explorer. The catalog install/git-check and
    // the per-install update-check/remove/restore are the operator's,
    // like every install write; favorites, the workspace default and
    // an install request are the member verbs (`AgentAllowed` admits a
    // named member's session, which the daemon re-proves).
    // CAD-996: bounded manual `{files}` bundle upload — operator-only like the
    // sibling install route it stages into.
    // CAD-1006: the screen mint. Authority is the proven session
    // credential relayed to the daemon, never a caller field; the minted
    // nonce is the frame GET's one-use cap. CAD-1537: a member or a
    // `--read-only` board mounts read-only (`ScreenRead`); the SLOT and
    // tool routes below stay the operator's.
    route(
        "POST",
        "/api/app-screen-services/call",
        RouteClass::ScreenRead,
    ),
    route(
        "POST",
        "/api/app-screen-services/slot-prepare",
        RouteClass::OperatorOnly,
    ),
    route(
        "POST",
        "/api/app-screen-services/slot-confirm",
        RouteClass::OperatorOnly,
    ),
    // CAD-1177: the standalone tool invoke — operator-only write; the
    // daemon re-proves the session + mount action context it relays.
    route(
        "POST",
        "/api/app-screen-tools/invoke",
        RouteClass::OperatorOnly,
    ),
    // CAD-1177: the mount-teardown revoke — operator-only write; the
    // daemon only retires a context the proven session owns.
    route(
        "POST",
        "/api/app-screen-tools/revoke",
        RouteClass::OperatorOnly,
    ),
    route(
        "POST",
        "/api/app-social-drafts/create",
        RouteClass::OperatorOnly,
    ),
    route(
        "POST",
        "/api/app-social-drafts/list",
        RouteClass::OperatorOnly,
    ),
    route(
        "POST",
        "/api/app-social-drafts/show",
        RouteClass::OperatorOnly,
    ),
    route(
        "POST",
        "/api/app-social-drafts/update",
        RouteClass::OperatorOnly,
    ),
    route(
        "POST",
        "/api/app-social-drafts/discard",
        RouteClass::OperatorOnly,
    ),
    route(
        "POST",
        "/api/app-social-drafts/asset",
        RouteClass::OperatorOnly,
    ),
    // SOC-32: the composer's own-image upload — operator-only like the
    // draft writes; the daemon re-proves the mount/context/slot and the
    // route bounds/normalises the image.
    route(
        "POST",
        "/api/app-social-drafts/image",
        RouteClass::OperatorOnly,
    ),
    route(
        "POST",
        "/api/app-social-drafts/uploaded",
        RouteClass::OperatorOnly,
    ),
    route(
        "POST",
        "/api/app-social-drafts/sources/show",
        RouteClass::OperatorOnly,
    ),
    route(
        "POST",
        "/api/app-social-drafts/sources/page",
        RouteClass::OperatorOnly,
    ),
    route(
        "POST",
        "/api/app-social-drafts/sources/get",
        RouteClass::OperatorOnly,
    ),
    route(
        "POST",
        "/api/app-social-drafts/sources/save",
        RouteClass::OperatorOnly,
    ),
    route(
        "POST",
        "/api/app-social-drafts/effect-stage",
        RouteClass::OperatorOnly,
    ),
    route(
        "POST",
        "/api/app-social-drafts/confirm",
        RouteClass::OperatorOnly,
    ),
    route(
        "POST",
        "/api/app-social-drafts/schedule",
        RouteClass::OperatorOnly,
    ),
    route(
        "POST",
        "/api/app-social-drafts/reschedule",
        RouteClass::OperatorOnly,
    ),
    route(
        "POST",
        "/api/app-social-drafts/cancel",
        RouteClass::OperatorOnly,
    ),
    route("POST", "/api/issues", RouteClass::AgentAllowed),
    // CAD-140: filing a report or idea is creating a tracker issue —
    // the same class as `POST /api/issues`, through `report::file`.
    route("PATCH", "/api/issues/*", RouteClass::AgentAllowed),
    route("POST", "/api/issues/*/links", RouteClass::AgentAllowed),
    route("DELETE", "/api/issues/*/links", RouteClass::AgentAllowed),
    route("POST", "/api/issues/*/refs", RouteClass::AgentAllowed),
    route("POST", "/api/issues/*/comments", RouteClass::AgentAllowed),
    route("POST", "/api/issues/*/artifacts", RouteClass::AgentAllowed),
    route(
        "POST",
        "/api/monitors/*/alerts/*/ack",
        RouteClass::OperatorOnly,
    ),
    route("POST", "/api/issues/*/answers", RouteClass::OperatorOnly),
    // CAD-606: board Kick off — operator-only, same gate as `issue_kickoff`.
    route("POST", "/api/issues/*/kickoff", RouteClass::OperatorOnly),
    route("POST", "/api/ideas/*/decide", RouteClass::OperatorOnly),
    route("POST", "/api/plans/*/approve", RouteClass::OperatorOnly),
    route("POST", "/api/plans/*/reject", RouteClass::OperatorOnly),
    route("POST", "/api/delivery/*/merge", RouteClass::OperatorOnly),
    route("POST", "/api/delivery/*/decline", RouteClass::OperatorOnly),
    route("POST", "/api/threads/*/messages", RouteClass::OperatorOnly),
    // CAD-1853: cloud-agent writes mirror the daemon's own operator gate;
    // a browser request cannot relay a peer identity or remote id.
    route(
        "POST",
        "/api/cloud-agents/*/messages",
        RouteClass::OperatorOnly,
    ),
    route(
        "POST",
        "/api/cloud-agents/*/operations/*/read",
        RouteClass::OperatorOnly,
    ),
    // CAD-810 / CAD-821: every topic write is the operator's. Listed so the
    // classification is reviewed, and unlisted writes fail closed to the same class.
    route("POST", "/api/topics", RouteClass::OperatorOnly),
    route(
        "POST",
        "/api/topics/*/subscribers",
        RouteClass::OperatorOnly,
    ),
    route("POST", "/api/topics/*/posts", RouteClass::OperatorOnly),
    route("POST", "/api/topics/*/requests", RouteClass::OperatorOnly),
    // CAD-1168: the chat attachment upload — the operator's alone, like
    // the messages POST. Multipart body (the second non-JSON carve-out
    // after `/api/wiki/upload`); the daemon re-proves the caller.
    route("POST", "/api/chat/upload", RouteClass::OperatorOnly),
    // CAD-1098: making a conversation is the operator's chat, like the
    // message POST — the daemon proves the connection again.
    route(
        "POST",
        "/api/threads/*/conversations",
        RouteClass::OperatorOnly,
    ),
    // CAD-551: the composer's slash commands and Stop — the daemon's
    // `master_command` is operator-only, so the relay is too.
    route("POST", "/api/master/command", RouteClass::OperatorOnly),
    // CAD-1817: the workspace coordinator's bounded identity write. The
    // daemon's `master_identity_set` proves the operator connection again.
    route("POST", "/api/master/identity", RouteClass::OperatorOnly),
    // CAD-574: the rail's needs-row snooze/dismiss and agent
    // resume/unfence — the relays cross the daemon's operator gate, so
    // the board routes are the operator's alone (unlisted writes would
    // fail closed the same way; listed for the reader).
    route("POST", "/api/needs/dismiss", RouteClass::OperatorOnly),
    route("POST", "/api/needs/snooze", RouteClass::OperatorOnly),
    // CAD-615: permission decisions. OperatorOnly, same as the RPCs.
    route(
        "POST",
        "/api/master/permissions/*/allow-once",
        RouteClass::OperatorOnly,
    ),
    route(
        "POST",
        "/api/master/permissions/*/always",
        RouteClass::OperatorOnly,
    ),
    route(
        "POST",
        "/api/master/permissions/*/reject",
        RouteClass::OperatorOnly,
    ),
    route(
        "POST",
        "/api/master/permissions/rules/*/revoke",
        RouteClass::OperatorOnly,
    ),
    // Setup: create one agent row through the daemon's `agent_register`
    // (`rpc_register`). Operator-only; the daemon's own gate still applies.
    route("POST", "/api/agents", RouteClass::OperatorOnly),
    // CAD-1989: a hire saves a profile; no runtime row is written.
    route("POST", "/api/agent-profiles", RouteClass::OperatorOnly),
    route("POST", "/api/agents/*/resume", RouteClass::OperatorOnly),
    route("POST", "/api/agents/*/unfence", RouteClass::OperatorOnly),
    route(
        "POST",
        "/api/agents/*/instructions",
        RouteClass::OperatorOnly,
    ),
    route("POST", "/api/agents/*/skills", RouteClass::OperatorOnly),
    route("POST", "/api/agents/*/tools", RouteClass::OperatorOnly),
    // CAD-608: the issue page's lane. Unlisted writes would fail closed
    // the same way; listed so a reader sees they are the operator's.
    route("POST", "/api/issues/*/lane/ask", RouteClass::OperatorOnly),
    route(
        "POST",
        "/api/issues/*/lane/instruct",
        RouteClass::OperatorOnly,
    ),
    route(
        "POST",
        "/api/issues/*/lane/interrupt",
        RouteClass::OperatorOnly,
    ),
    route("POST", "/api/issues/*/lane/stop", RouteClass::OperatorOnly),
    route(
        "POST",
        "/api/issues/*/lane/unfence",
        RouteClass::OperatorOnly,
    ),
    route(
        "POST",
        "/api/issues/*/lane/reassign",
        RouteClass::OperatorOnly,
    ),
    route(
        "POST",
        "/api/issues/*/lane/snapshot-undo",
        RouteClass::OperatorOnly,
    ),
    route("POST", "/api/epics/*/stage", RouteClass::OperatorOnly),
    // CAD-561: the board's Update button and its check — operator-only,
    // like every other action that replaces the running build.
    // CAD-496: the board relays `plan_propose` over its own daemon
    // connection, so the daemon attributes the run to whoever that
    // connection proves — operator-only, like `plan_approve`.
    // CAD-547: `<app>/<wf>` names an installed app's workflow — an
    // extra path segment, still the operator's call (unlisted writes
    // would fail closed the same way; listed for the reader).
    route(
        "POST",
        "/api/projects/*/workflows/*/propose",
        RouteClass::OperatorOnly,
    ),
    route(
        "POST",
        "/api/projects/*/workflows/*/*/propose",
        RouteClass::OperatorOnly,
    ),
    // CAD-557: the board relays `app_approve` over its own daemon
    // connection, so the daemon attributes the approval to whoever that
    // connection proves — operator-only, like `plan_approve`.
    route("POST", "/api/apps/*/*/approve", RouteClass::OperatorOnly),
    // CAD-580: the wiki routes carry the caller's own wiki_as to the
    // daemon — every admitted caller (operator, named member, the
    // attributed agent) writes, and the daemon's per-prefix allowlist
    // decides where. The board relays; it never widens a caller.
    route("PUT", "/api/wiki/file", RouteClass::AgentAllowed),
    route("PUT", "/api/wiki/collection", RouteClass::AgentAllowed),
    route("POST", "/api/wiki/corrections", RouteClass::AgentAllowed),
    route(
        "POST",
        "/api/wiki/corrections/review",
        RouteClass::AgentAllowed,
    ),
    route("PUT", "/api/wiki/transfer", RouteClass::AgentAllowed),
    route("POST", "/api/wiki/upload", RouteClass::AgentAllowed),
    route("POST", "/api/wiki/mkdir", RouteClass::AgentAllowed),
    route("POST", "/api/wiki/mv", RouteClass::AgentAllowed),
    route("POST", "/api/wiki/rm", RouteClass::AgentAllowed),
    // CAD-577: the board relays `app_revoke` — withdrawing an approval
    // and every grant it derived is the operator's, like the approval.
    route("POST", "/api/apps/*/*/revoke", RouteClass::OperatorOnly),
    // CAD-577: the board relays `app_set_team` — the app's default team
    // is an operator-only write, attributed to the board's proven
    // connection by the daemon.
    route("POST", "/api/apps/*/*/team", RouteClass::OperatorOnly),
    // CAD-577: the board relays `app_add_worker` — joining a new worker
    // for one team role is the operator's, like the team write itself.
    route("POST", "/api/apps/*/*/worker", RouteClass::OperatorOnly),
    route("POST", "/api/memories/*/*/accept", RouteClass::Refused),
    route("POST", "/api/memories/*/*/reject", RouteClass::Refused),
    // The session paths are declared in `endpoints::ENDPOINTS`; their
    // class is answered there, so no row is repeated here.
    // CAD-777: the device-grant sign-in exchange — the pending id (code)
    // or the issuer-approved grant (poll) is the credential, never a
    // session. Agent peers are refused without side effects.

    // CAD-786: the unsubscribe origin write is operator-only like
    // every other /api/crm-send write (the class default).
    route("POST", "/api/crm-send/origin", RouteClass::OperatorOnly),
    // CAD-786: the token in the path is the credential — the
    // recipient's browser holds no board session.
    route("POST", "/unsubscribe/*", RouteClass::RecipientToken),
];

fn matches(pattern: &str, path: &str) -> bool {
    let mut want = pattern.split('/');
    let mut got = path.split('/');
    loop {
        match (want.next(), got.next()) {
            (None, None) => return true,
            (Some("*"), Some(seg)) if !seg.is_empty() => {}
            (Some(w), Some(g)) if w == g => {}
            _ => return false,
        }
    }
}

/// The class of a write — [`RouteClass::OperatorOnly`] when unlisted.
pub fn route_class(method: &str, path: &str) -> RouteClass {
    // The endpoint table answers first: a migrated path is declared in
    // exactly one place (CAD-1670).
    if let Some(class) = super::endpoints::class_of(method, path) {
        return class;
    }
    WRITE_ROUTES
        .iter()
        .find(|r| r.method == method && matches(r.pattern, path))
        .map(|r| r.class)
        .unwrap_or(RouteClass::OperatorOnly)
}

/// How the board's peer attribution came out.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum Attribution {
    /// Tied to exactly this agent.
    Agent(String),
    /// The kernel says this TCP socket belongs to the configured
    /// agent UID; alias attribution is unavailable across UID.
    AgentUid,
    /// A local process tied to no agent — the operator's browser, a
    /// relay, or a detached agent child alike.
    NoAgent,
    /// Unattributable, but the connection's client socket is still open
    /// and belongs to ANOTHER uid — a privilege-separated proxy
    /// (tailscaled, sshd) whose process this user cannot see.
    Foreign(String),
    /// Unattributable in any other way: unreadable ancestry, several
    /// agents, no daemon — or a client socket that is already gone or is
    /// this uid's with no visible owner (a sender that closed its end
    /// early to escape attribution).
    Unknown(String),
    /// CAD-1193: a required identity read could not answer inside the
    /// metadata budget — distinct from `Unknown`, which is evidence
    /// against the caller. Only ever produced on a bounded read.
    Unavailable(String),
    /// The proven `tailscale serve` proxy, with its login (or why none).
    Proxy(Result<String, String>),
}

/// What [`decide`] rules.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum Verdict {
    Operator(String),
    /// A verified public session's named user (CAD-526).
    Named(Named),
    Agent(String),
    /// A live session presented by an agent: revoke it, refuse.
    Stolen(String),
    Refuse(&'static str, String),
}

/// The live session a request proved. `Operator` rows exist on the
/// loopback/tailnet surfaces; `Named` only on the public one.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum Held {
    Operator,
    Named(Named),
}

pub(super) const SESSION_REQUIRED: &str =
    "board writes need the operator's session — this request \
     carries none (a caller tied to no agent, or any relay, is never the operator by default). \
     Sign in with `cadence ui login` from the operator's own shell";

/// The same refusal on the public surface: sign-in is the platform's.
pub(super) const BOARD_SESSION_REQUIRED: &str =
    "board writes need a board session — this request carries none. \
     Sign in through your company's AgenticOS workspace";

/// The board's one caller rule (module table), pure so every row is
/// unit-tested — the proven-proxy rows included, which no integration
/// test can reach (a test cannot own a socket as tailscaled's uid).
///
/// `required` is the refusal a sessionless non-agent caller gets —
/// `board_session_required` on the public host, `operator_session_required`
/// elsewhere.
pub(super) fn decide(
    held: Option<Held>,
    attribution: Attribution,
    required: (&'static str, &'static str),
) -> Verdict {
    match (held, attribution) {
        (Some(_), Attribution::Agent(alias)) => Verdict::Stolen(alias),
        (Some(_), Attribution::AgentUid) => {
            Verdict::Stolen(crate::agent_uid::AGENT_USER.to_string())
        }
        // The tailnet rows arise only on the tailnet origin, where a
        // named public session can never be presented — but a proven
        // login names the operator whatever cookie rode along.
        (Some(_), Attribution::Proxy(Ok(actor))) => Verdict::Operator(actor),
        (Some(_), Attribution::Proxy(Err(why))) => {
            Verdict::Refuse("caller_identity", format!("board write refused: {why}."))
        }
        (Some(Held::Named(named)), Attribution::NoAgent | Attribution::Foreign(_)) => {
            Verdict::Named(named)
        }
        (Some(Held::Operator), Attribution::NoAgent | Attribution::Foreign(_)) => {
            Verdict::Operator(UI_ACTOR.to_string())
        }
        (Some(Held::Named(_)), Attribution::Unknown(why)) => Verdict::Refuse(
            "caller_identity",
            format!(
                "board write refused: a board session is honoured only from a caller \
                 the board can attribute, or another uid's proxy — {why}"
            ),
        ),
        (Some(Held::Operator), Attribution::Unknown(why)) => Verdict::Refuse(
            "caller_identity",
            format!(
                "board write refused: an operator session is honoured only from a caller \
                 the board can attribute, or another uid's proxy — {why}"
            ),
        ),
        (None, Attribution::Agent(alias)) => Verdict::Agent(alias),
        (None, Attribution::AgentUid) => Verdict::Refuse(
            "caller_identity",
            "board writes from the agent UID use the daemon socket".to_string(),
        ),
        (None, Attribution::NoAgent | Attribution::Proxy(_)) => {
            Verdict::Refuse(required.0, required.1.to_string())
        }
        (None, Attribution::Unknown(why) | Attribution::Foreign(why)) => Verdict::Refuse(
            "caller_identity",
            format!(
                "board write refused: caller identity underivable — {why}. Writes \
                 attribute the peer process to the registered pane or managed endpoint \
                 it is tied to; the operator writes with a session (`cadence ui login`)."
            ),
        ),
        // A bounded metadata read whose identity dependency did not
        // answer: not a caller's fault, not a grant — unknown.
        (_, Attribution::Unavailable(why)) => Verdict::Refuse(
            "identity_unavailable",
            format!("caller identity could not be read: {why}"),
        ),
    }
}

fn agent_uid_attribution(
    socket_uid: Option<u32>,
    agent_uid: Option<u32>,
    fallback: Attribution,
) -> Attribution {
    match (socket_uid, agent_uid) {
        (Some(socket_uid), Some(agent_uid)) if socket_uid == agent_uid => Attribution::AgentUid,
        (None, Some(_)) => {
            Attribution::Unknown("client socket UID could not be proved".to_string())
        }
        _ => fallback,
    }
}

fn pinned_agent_uid(configured: Option<u32>, active: Option<u32>) -> Result<Option<u32>, String> {
    if configured == active {
        Ok(active)
    } else {
        Err("agent UID record differs from the running daemon's boot pin".to_string())
    }
}

/// The board's concrete bound address — the destination half of every
/// connection's four-tuple (CAD-760). It is the configured bind the
/// listener took (`Server::http(host:port)`), never the HTTP Host or any
/// other request field. A host name or a wildcard (`0.0.0.0`, `::`,
/// `::ffff:0.0.0.0`) has no single destination: refused, so every
/// caller fails closed.
pub(super) fn concrete_board_server(opts: &ServeOpts) -> Result<std::net::SocketAddr, String> {
    let ip = opts
        .host
        .parse::<std::net::IpAddr>()
        .map_err(|_| "board bind address is not a concrete IP".to_string())?;
    let server = crate::peer::canonical(std::net::SocketAddr::new(ip, opts.port));
    if server.ip().is_unspecified() {
        return Err(
            "board bind address is wildcard; client destination cannot be proved".to_string(),
        );
    }
    Ok(server)
}

pub(super) fn active_agent_uid(state_dir: &std::path::Path) -> Result<Option<u32>, String> {
    let health = client::rpc_private_timeout(
        state_dir,
        "health",
        json!({}),
        std::time::Duration::from_secs(2),
    )
    .map_err(|error| format!("private daemon health refused: {error}"))?;
    match health.get("agent_uid") {
        Some(Value::Null) => Ok(None),
        Some(Value::Number(value)) => value
            .as_u64()
            .and_then(|uid| u32::try_from(uid).ok())
            .map(Some)
            .ok_or_else(|| "private daemon reported an invalid agent UID".to_string()),
        _ => Err("private daemon did not report its boot-pinned agent UID".to_string()),
    }
}

/// Attribute the TCP peer to an agent ([`crate::peer::tcp_peer_agent`]).
/// CAD-482: a seam-asserted request carries its caller in the headers —
/// `operator` is the same attribution a local un-owned browser gets,
/// `agent:<alias>` ties the write to that agent, `unproven` is
/// unattributable by assertion.
fn attribute(
    request: &Request,
    state_dir: &std::path::Path,
    opts: &ServeOpts,
    origin: &ReqOrigin,
    budget: Option<&client::MetaBudget>,
) -> Attribution {
    // CAD-1193: a bounded metadata read reports a failed dependency or
    // board fact as `Unavailable` (unknown); the same failures keep
    // `Unknown` — the caller-side refusal — for every guarded route.
    let bounded = budget.is_some();
    let dep_fail = |why: String| {
        if bounded {
            Attribution::Unavailable(why)
        } else {
            Attribution::Unknown(why)
        }
    };
    let configured = match crate::agent_uid::config::configured_uid(state_dir) {
        Ok(uid) => uid,
        Err(error) => {
            return dep_fail(format!("agent UID config refused: {error}"));
        }
    };
    // `serve` captured the daemon's UID once before opening the port.
    // Keep comparing the private record on every request so removal or
    // replacement cannot downgrade a board with an active agent UID.
    let agent_uid = match pinned_agent_uid(configured, opts.agent_uid) {
        Ok(uid) => uid,
        Err(error) => return dep_fail(error),
    };
    if agent_uid.is_some() {
        let server = match concrete_board_server(opts) {
            Ok(server) => server,
            Err(error) => return dep_fail(error),
        };
        let socket_uid = request
            .remote_addr()
            .and_then(|peer| {
                crate::peer::client_socket_exact(server, *peer)
                    .ok()
                    .flatten()
            })
            .map(|(_, uid)| uid);
        let classified = agent_uid_attribution(socket_uid, agent_uid, Attribution::NoAgent);
        if matches!(classified, Attribution::AgentUid) {
            return classified;
        }
        if let Attribution::Unknown(why) = classified {
            return dep_fail(why);
        }
    }
    if let Some(asserted) = crate::test_seam::asserted() {
        return match asserted {
            crate::test_seam::Asserted::Operator => Attribution::NoAgent,
            crate::test_seam::Asserted::Agent(alias) => Attribution::Agent(alias),
            crate::test_seam::Asserted::Unproven => {
                Attribution::Unknown("the request asserts an unproven caller".to_string())
            }
        };
    }
    if matches!(origin, ReqOrigin::Known(Origin::Tailnet)) {
        return Attribution::Proxy(proxied_actor(
            header_value(request, "Tailscale-User-Login").as_deref(),
        ));
    }
    // CAD-1193: under a metadata budget the required `agent_list` read
    // is itself a dependency — its failure is `Unavailable` (unknown),
    // distinct from a caller the board could attribute-fail on its own
    // evidence (a vanished socket is still the caller's `Unknown`).
    // Unbounded callers keep the exact `Unknown` they had.
    let roots = match agent_roots(state_dir, budget.copied()) {
        Ok(roots) => roots,
        Err(why) if budget.is_some() => return Attribution::Unavailable(why),
        Err(why) => {
            let why = match origin {
                ReqOrigin::NoSession(p) => format!("{why}. {p}"),
                ReqOrigin::Known(_) | ReqOrigin::Entry(_) => why,
            };
            return match foreign_socket(request, opts) {
                Some(uid) => Attribution::Foreign(format!("{why} (its socket is uid {uid}'s)")),
                None => Attribution::Unknown(why),
            };
        }
    };
    let found = Ok::<crate::peer::AgentRoots, String>(roots).and_then(|roots| {
        let server = concrete_board_server(opts)?;
        let peer = request
            .remote_addr()
            .ok_or_else(|| "the request has no peer address".to_string())?;
        if roots.is_empty() {
            // No live agent to tie the peer to — but the connection must
            // still be one: a loopback client whose socket is already
            // gone (an early-closed replay by an agent that then exited)
            // is unattributable, never "tied to no agent" (review round 2).
            let peer = crate::peer::canonical(*peer);
            if peer.ip().is_loopback() && crate::peer::client_socket_exact(server, peer)?.is_none()
            {
                return Err(format!(
                    "no local socket is the client end of {peer} → {server}"
                ));
            }
            return Ok(None);
        }
        crate::peer::tcp_peer_agent(server, *peer, &roots)
    });
    match found {
        Ok(Some(alias)) => Attribution::Agent(alias),
        Ok(None) => Attribution::NoAgent,
        Err(why) => {
            let why = match origin {
                ReqOrigin::NoSession(p) => format!("{why}. {p}"),
                ReqOrigin::Known(_) | ReqOrigin::Entry(_) => why,
            };
            // Only a live client socket of another uid excuses it.
            match foreign_socket(request, opts) {
                Some(uid) => Attribution::Foreign(format!("{why} (its socket is uid {uid}'s)")),
                None => Attribution::Unknown(why),
            }
        }
    }
}

/// The uid owning the peer's still-open client socket when it is not
/// this process's — a privilege-separated proxy (tailscaled, sshd).
/// Matched on the full four-tuple (CAD-760); no concrete bound address,
/// no excuse.
fn foreign_socket(request: &Request, opts: &ServeOpts) -> Option<u32> {
    // SAFETY: geteuid has no preconditions and cannot fail.
    let euid = unsafe { libc::geteuid() };
    let server = concrete_board_server(opts).ok()?;
    request
        .remote_addr()
        .and_then(|peer| {
            crate::peer::client_socket_exact(server, *peer)
                .ok()
                .flatten()
        })
        .map(|(_, uid)| uid)
        .filter(|uid| *uid != euid)
}

/// What a live session row means for [`decide`]: the operator's on
/// loopback/tailnet, the assertion-named user's on the public host. A
/// `public` row whose record carries no user is no session at all —
/// the contract's sessions are always named.
fn held_of(origin: Origin, session: &Value) -> Option<Held> {
    match origin {
        Origin::Public => {
            serde_json::from_value::<crate::operator_auth::BoardUser>(session["user"].clone())
                .ok()
                .map(|user| {
                    Held::Named(Named {
                        actor: user.actor(),
                        author: user.handle.clone(),
                        sub: user.sub.clone(),
                        operator: user.is_operator(),
                    })
                })
        }
        _ => Some(Held::Operator),
    }
}

/// The caller of a board request (module doc). `write` requires a
/// cookie-bearing request to carry its own `Origin` (browsers send none
/// on a same-origin GET, so `/api/meta` passes `false`). `Err` is the
/// refusal to send. `budget` bounds the dependent reads of a courtesy
/// metadata answer (CAD-1193); `None` — every guarded route — keeps the
/// full RPC bound. A dependency that cannot answer fails closed either
/// way; the bounded caller turns the refusal into `unknown`.
pub(super) fn board_caller(
    request: &Request,
    state_dir: &std::path::Path,
    opts: &ServeOpts,
    write: bool,
    budget: Option<&client::MetaBudget>,
) -> Result<Caller, HttpResp> {
    let origin = request_origin(request, opts);
    let (held, token) = match &origin {
        ReqOrigin::Known(o) => match session_cookie(request, opts, *o) {
            Some(token) => {
                if write {
                    require_own_origin(request, *o)?;
                }
                match check_session(state_dir, &token, &session_key(request), *o, budget)? {
                    Some(session) => (held_of(*o, &session), Some(token)),
                    None => (None, None),
                }
            }
            None => (None, None),
        },
        ReqOrigin::Entry(entry) => match entry_session_cookie(request, opts) {
            Some(token) => {
                if write {
                    require_entry_origin(request, entry)?;
                }
                match check_entry_session(state_dir, &token, &session_key(request), entry, budget)?
                {
                    Some(_) => (Some(Held::Operator), Some(token)),
                    None => (None, None),
                }
            }
            None => (None, None),
        },
        ReqOrigin::NoSession(_) => (None, None),
    };
    let required = match &origin {
        ReqOrigin::Known(Origin::Public) => ("board_session_required", BOARD_SESSION_REQUIRED),
        ReqOrigin::Entry(_) => ("entry_session_required", ENTRY_SESSION_REQUIRED),
        _ => ("operator_session_required", SESSION_REQUIRED),
    };
    let attribution = attribute(request, state_dir, opts, &origin, budget);
    match decide(held, attribution, required) {
        Verdict::Operator(actor) => Ok(Caller::Operator(actor)),
        Verdict::Named(named) => Ok(Caller::Named(named)),
        Verdict::Agent(alias) => Ok(Caller::Agent(alias)),
        Verdict::Stolen(alias) => {
            let token = token.unwrap_or_default();
            let _ = client::rpc(
                state_dir,
                "operator_session_stolen",
                json!({"token": token, "agent": alias}),
            );
            Err(guard_fail(
                "session_from_agent",
                &format!(
                    "an operator session was presented by agent '{alias}' — the session is \
                     revoked. Sign in again with `cadence ui login`"
                ),
            ))
        }
        // CAD-1193: a bounded read's unavailable dependency answers
        // 503 — `operator_viewer` reports it as `unknown`, never as a
        // resolved non-operator; every unbounded caller still gets the
        // plain 403 refusal.
        Verdict::Refuse("identity_unavailable", msg) => {
            Err(coded_response(503, "identity_unavailable", &msg, None))
        }
        Verdict::Refuse(check, msg) => Err(guard_fail(check, &msg)),
    }
}

/// The daemon-owned device-login config (CAD-841), fetched per
/// request — the daemon's store is the only authority, so a
/// `device-login set`/`clear` applies to this running board at once.
/// `None` → the flow is off (or the daemon is unreachable — the mint
/// would refuse anyway), and the routes answer the same `device_off`
/// as before.
fn device_config(
    state_dir: &std::path::Path,
    budget: Option<&client::MetaBudget>,
) -> Option<crate::device_login::DeviceConfig> {
    let out = match budget {
        Some(b) => b.read(state_dir, "device_login_config", json!({})).ok()?,
        None => client::rpc(state_dir, "device_login_config", json!({})).ok()?,
    };
    if out["configured"].as_bool() != Some(true) {
        return None;
    }
    crate::device_login::DeviceConfig::new(out["issuer"].as_str()?, out["org"].as_str()?).ok()
}

/// The session half of `/api/meta`.
pub(super) struct MetaSession {
    pub signed_in: Option<bool>,
    pub hosted: bool,
    pub session: Value,
    pub login_hint: &'static str,
    pub device_login: bool,
    pub tab_signed_out: bool,
}

/// `/api/meta`'s session fields under `budget` (CAD-1193):
/// `signed_in` is `true` for a live session, `false` when the daemon
/// positively answered that the presented credentials are not one, and
/// `null` when the session check itself could not answer in budget —
/// an unknown, never a manufactured sign-out. `tab_signed_out` is
/// reported only for the proven case (cookie present, daemon answered
/// not-valid): an unanswered check can never claim this tab is signed
/// out, and no answer here ever clears the request's credentials.
pub(super) fn meta(
    request: &Request,
    state_dir: &std::path::Path,
    opts: &ServeOpts,
    budget: &client::MetaBudget,
) -> MetaSession {
    let hosted = matches!(
        request_origin(request, opts),
        ReqOrigin::Known(Origin::Public)
    );
    let (hint, cookie, session) = match request_origin(request, opts) {
        ReqOrigin::Known(o) => {
            let hint = match o {
                Origin::Loopback => "cadence ui login",
                Origin::Tailnet => "cadence ui login --tailnet",
                Origin::Public => "sign in through your company's AgenticOS workspace",
            };
            let token = session_cookie(request, opts, o);
            // Three answers: `Some(Some)` live session, `Some(None)`
            // proven not valid, `None` unanswerable in budget — an
            // error is NOT a proven invalid.
            let session = token.as_deref().and_then(|token| {
                check_session(state_dir, token, &session_key(request), o, Some(budget)).ok()
            });
            (hint, token.is_some(), session)
        }
        ReqOrigin::Entry(entry) => {
            let token = entry_session_cookie(request, opts);
            let session = token.as_deref().and_then(|token| {
                check_entry_session(
                    state_dir,
                    token,
                    &session_key(request),
                    &entry,
                    Some(budget),
                )
                .ok()
            });
            (
                "sign in on this trusted credential origin",
                token.is_some(),
                session,
            )
        }
        ReqOrigin::NoSession(_) => ("cadence ui login", false, None),
    };
    // CAD-777/CAD-841: device sign-in is advertised on the operator
    // surface only — never to the public host or an unattributable
    // request — and only while the daemon's store says configured. On
    // an unanswerable check it stays silent rather than mislead.
    let device_login = matches!(
        request_origin(request, opts),
        ReqOrigin::Known(Origin::Loopback | Origin::Tailnet) | ReqOrigin::Entry(_)
    ) && device_config(state_dir, Some(budget)).is_some();
    // `None` with a cookie (a check that could not answer) reports
    // `signed_in: null`; `Some(None)` (proven not valid) and a request
    // carrying no session credential at all report `false`;
    // `Some(Some)` reports `true`.
    let proven_signed_out = session == Some(None);
    let signed_in = match &session {
        Some(s) => Some(s.is_some()),
        None if !cookie => Some(false),
        None => None,
    };
    MetaSession {
        signed_in,
        hosted,
        session: json!(session.flatten()),
        login_hint: hint,
        device_login,
        // A cookie but no live session for this browser: typically its
        // key storage was cleared. Public sessions have no page key, so
        // the cookie alone answers. An unanswerable check is NOT this
        // state.
        tab_signed_out: cookie && proven_signed_out,
    }
}

#[cfg(test)]
mod tests;
