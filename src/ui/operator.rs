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

use serde::Deserialize;
use serde_json::{json, Value};
use tiny_http::{Header, Request, Response, StatusCode};

use super::{
    agent_roots, coded_response, guard_fail, header_value, parse_json, pct_decode, proxied_actor,
    read_body, tailnet_proxy, write_guard, DeviceLogin, DevicePending, HttpResp, ServeOpts,
    UI_ACTOR,
};
use crate::client;
use crate::error::{Error, Result as CadenceResult};
use crate::operator_auth::Origin;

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

/// Admit a write by its class ([`route_class`]) before any handler
/// runs — the one place the board enforces who may write:
///
/// - `OperatorOnly` (and every unlisted write): read-only off, the
///   cross-site guards, an operator session ([`board_caller`]) — an
///   agent or a `member`-role named user is refused — then positive
///   process proof on the HTTP peer (`home::prove_operator_peer`),
///   because the handler relays over the board's own daemon connection.
///   A public session that asserts the `owner` role stands in for that
///   proof: the platform's verified role is the operator claim on this
///   surface (CAD-526 — the public peer is the platform relay, which a
///   process proof cannot identify);
/// - `AgentAllowed`: read-only off, the guards, and [`board_caller`]:
///   the operator's session, a named user's session, or the one agent
///   the peer is tied to;
/// - `Session` and `Refused`: `None` — the handler owns its credential
///   (the nonce, the session) or its refusal (memory curation).
pub(super) fn admit(
    request: &Request,
    method: &str,
    path: &str,
    state_dir: &std::path::Path,
    opts: &ServeOpts,
) -> Result<Option<Caller>, HttpResp> {
    // Transfer status/export is a bounded authenticated read carried by POST.
    // Keep the browser origin guard, without requiring write capability.
    if method == "POST" && path == "/api/wiki/job_status" {
        write_guard(request, "application/json", opts)?;
        return board_caller(request, state_dir, opts, false, None).map(Some);
    }
    let class = route_class(method, path);
    if matches!(
        class,
        RouteClass::Session | RouteClass::Refused | RouteClass::RecipientToken
    ) {
        return Ok(None);
    }
    if opts.read_only && class != RouteClass::ScreenRead {
        return Err(guard_fail(
            "read_only",
            "board is read-only — writes are disabled",
        ));
    }
    let ct = if path.ends_with("/artifacts") {
        "application/octet-stream"
    } else if path == "/api/wiki/upload"
        || path == "/api/chat/upload"
        || path == "/api/app-social-drafts/image"
    {
        // Multipart is the one non-exact rule — `write_guard` checks
        // the bounded `multipart/form-data; boundary=` prefix; the
        // header/origin/fetch-site guards still run exact.
        "multipart/form-data"
    } else {
        "application/json"
    };
    write_guard(request, ct, opts)?;
    let caller = board_caller(request, state_dir, opts, true, None)?;
    if class == RouteClass::ScreenRead {
        let what = format!("{method} {path}");
        return admit_screen_caller(request, state_dir, opts, caller, &what).map(Some);
    }
    if class == RouteClass::OperatorOnly {
        admit_operator_class(
            request,
            state_dir,
            opts,
            &caller,
            &format!("{method} {path}"),
        )?;
    }
    Ok(Some(caller))
}

/// May this resolved caller perform an `OperatorOnly` route?
///
/// Extracted so the decision is directly callable (CAD-1950): reaching it
/// through `admit` otherwise needs a board session and, for a member, the
/// daemon that verifies one — a socket in the way of the rule being checked.
/// `what` is the request line (`POST /api/projects/pay/policy`), so a refusal
/// names the route the caller tried.
fn admit_operator_class(
    request: &Request,
    state_dir: &std::path::Path,
    opts: &ServeOpts,
    caller: &Caller,
    what: &str,
) -> Result<(), HttpResp> {
    match caller {
        Caller::Agent(alias) => Err(guard_fail(
            "operator_only",
            &format!(
                "{what} is the operator's decision — this request comes \
                 from agent '{alias}'; decide from the operator's browser"
            ),
        )),
        // A member reads/participates/requests but never decides:
        // approvals, grants and operator methods are the owner's
        // role (contract §2, CAD-526).
        Caller::Named(named) if !named.operator => Err(guard_fail(
            "member_role",
            &format!(
                "{what} needs the board owner's role — this session is \
                 {}'s, mapped `member`",
                named.actor
            ),
        )),
        // The verified `owner` role is the operator claim on the
        // public surface — no loopback process proof applies to a
        // request the platform relay delivered.
        Caller::Named(_) => Ok(()),
        // Only these scoped HTTPS routes already proved current board owner
        // authority and rejected agent attribution in `board_caller`.
        Caller::Operator(_)
            if super::credential_entry::public_scoped_owner_route(request, opts) =>
        {
            Ok(())
        }
        Caller::Operator(_) => {
            super::home::prove_operator_peer(request, state_dir, opts, what, None)
        }
    }
}

/// Operator-only read of `/api/master/permissions`. The board relays
/// the list over its own daemon connection, so the HTTP peer must be
/// the operator — the same caller check as an OperatorOnly write,
/// without the write content-type guard (a same-origin GET does not
/// send one).
pub(super) fn admit_operator_read(
    request: &Request,
    state_dir: &std::path::Path,
    opts: &ServeOpts,
) -> Result<(), HttpResp> {
    admit_operator_read_caller(request, state_dir, opts).map(|_| ())
}

/// [`admit_operator_read`], answering the admitted caller so a handler can
/// narrow it further (CAD-1218: the approval state read is for
/// `Caller::Operator` only).
pub(super) fn admit_operator_read_caller(
    request: &Request,
    state_dir: &std::path::Path,
    opts: &ServeOpts,
) -> Result<Caller, HttpResp> {
    let caller = board_caller(request, state_dir, opts, false, None)?;
    let what = format!(
        "GET {}",
        request.url().split('?').next().unwrap_or_default()
    );
    match &caller {
        Caller::Agent(alias) => Err(guard_fail(
            "operator_only",
            &format!(
                "{what} is the operator's decision — this request comes \
                 from agent '{alias}'; decide from the operator's browser"
            ),
        )),
        Caller::Named(named) if !named.operator => Err(guard_fail(
            "member_role",
            &format!(
                "{what} needs the board owner's role — this session is \
                 {}'s, mapped `member`",
                named.actor
            ),
        )),
        Caller::Named(_) => Ok(caller),
        Caller::Operator(_)
            if super::credential_entry::public_scoped_owner_route(request, opts) =>
        {
            Ok(caller)
        }
        Caller::Operator(_) => {
            super::home::prove_operator_peer(request, state_dir, opts, &what, None)?;
            Ok(caller)
        }
    }
}

/// CAD-1537: a read of an installed app's own screen — its installation
/// receipt and contexts. Admits the operator (with peer proof, as
/// [`admit_operator_read`]) or a named member; never an agent.
pub(super) fn admit_screen_read(
    request: &Request,
    state_dir: &std::path::Path,
    opts: &ServeOpts,
) -> Result<Caller, HttpResp> {
    let caller = board_caller(request, state_dir, opts, false, None)?;
    let what = format!(
        "GET {}",
        request.url().split('?').next().unwrap_or_default()
    );
    admit_screen_caller(request, state_dir, opts, caller, &what)
}

/// The [`RouteClass::ScreenRead`] caller rule: an agent is refused, a
/// named user of either role is admitted (the daemon re-proves the role),
/// and the operator still needs positive process proof on the peer.
fn admit_screen_caller(
    request: &Request,
    state_dir: &std::path::Path,
    opts: &ServeOpts,
    caller: Caller,
    what: &str,
) -> Result<Caller, HttpResp> {
    match &caller {
        Caller::Agent(alias) => Err(guard_fail(
            "operator_only",
            &format!(
                "{what} is a board viewer's read — this request comes from agent \
                 '{alias}'; open it from a browser"
            ),
        )),
        Caller::Named(_) => Ok(caller),
        Caller::Operator(_) => {
            super::home::prove_operator_peer(request, state_dir, opts, what, None)?;
            Ok(caller)
        }
    }
}

/// A public session's user as a board caller (CAD-526): what a verified
/// assertion proved, kept to the attribution fields a write needs.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Named {
    /// `Fable Chen <fable@example.com> (board)` — the audit actor.
    pub actor: String,
    /// The `[A-Za-z0-9_-]` comment-author / ack handle.
    pub author: String,
    /// The assertion's `sub` — the platform's stable person id, the
    /// only spelling `Activity-Receipt` self-assignment proofs compare.
    pub sub: String,
    /// `owner`-mapped sessions pass operator-only routes.
    pub operator: bool,
}

/// CAD-1374: the public session bearer a named board write relays to the
/// daemon so the daemon re-checks it. A transient credential: no derived
/// `Debug`, no `Display`, no serialization — it can only be read as the
/// request's opaque `public_session` value.
pub(super) struct PublicProof(String);

impl PublicProof {
    pub(super) fn token(&self) -> &str {
        &self.0
    }
}

impl std::fmt::Debug for PublicProof {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("PublicProof(<redacted>)")
    }
}

/// How a board write's public origin relates to its session proof.
pub(super) enum PublicRelay {
    /// Not the public host: a local/tailnet operator write, unchanged.
    NotPublic,
    /// A public-host write carrying its session bearer.
    Proven(PublicProof),
    /// A public-host write with no session bearer. Never relayed: the
    /// board refuses it rather than fall back to an anonymous operator.
    Missing,
}

/// CAD-1374: attach the public session bearer to a daemon params object
/// for an owner write that persists human attribution. A public-host write
/// with no bearer is refused before any RPC; a local/tailnet write is left
/// unchanged, and so is any write that does not persist attribution.
pub(super) fn relay_owner_proof(
    params: &mut Value,
    relay: PublicRelay,
) -> Result<(), super::HttpResp> {
    match relay {
        PublicRelay::NotPublic => Ok(()),
        PublicRelay::Proven(proof) => {
            params["public_session"] = Value::String(proof.token().to_string());
            Ok(())
        }
        PublicRelay::Missing => Err(super::err_response(
            401,
            "board session required for this write",
        )),
    }
}

/// The origin of a board write and, on the public host, its session
/// bearer re-read from the cookie. The board decides origin from the
/// Host it was reached on (`request_origin`), never from a request
/// field. The daemon re-checks the bearer against its own row.
pub(super) fn public_relay(request: &Request, opts: &ServeOpts) -> PublicRelay {
    match request_origin(request, opts) {
        ReqOrigin::Known(Origin::Public) => match session_cookie(request, opts, Origin::Public) {
            Some(token) => PublicRelay::Proven(PublicProof(token)),
            None => PublicRelay::Missing,
        },
        _ => PublicRelay::NotPublic,
    }
}

/// The local or tailnet operator session on this request, read from the
/// cookie the board already checked. Never taken from a JSON body. Public
/// hosts use [`public_relay`] instead.
pub(super) struct LocalOperatorProof {
    pub token: String,
    pub key: String,
    pub origin: String,
}

pub(super) fn local_operator_proof(
    request: &Request,
    opts: &ServeOpts,
) -> Option<LocalOperatorProof> {
    let origin = request_origin_kind(request, opts)?;
    if origin == Origin::Public {
        return None;
    }
    let token = session_cookie(request, opts, origin)?;
    Some(LocalOperatorProof {
        token,
        key: session_key(request),
        origin: origin.as_str().to_string(),
    })
}

/// A board write's caller, once [`board_caller`] has decided.
pub(super) enum Caller {
    /// Holds a live operator session: `actor` is `operator (ui)` or a
    /// proven tailnet login; comment authors and monitor acks record
    /// `operator`.
    Operator(String),
    /// Holds a live public session minted from a platform assertion —
    /// the named user, never a shared operator identity.
    Named(Named),
    /// A process tied to a registered pane or a live managed endpoint,
    /// with no session: its alias is the actor and author.
    Agent(String),
}

impl Caller {
    pub(super) fn actor(&self) -> &str {
        match self {
            Caller::Operator(actor) => actor,
            Caller::Named(named) => &named.actor,
            Caller::Agent(alias) => alias,
        }
    }

    pub(super) fn author(&self) -> &str {
        match self {
            Caller::Operator(_) => "operator",
            Caller::Named(named) => &named.author,
            Caller::Agent(alias) => alias,
        }
    }
}

/// This board's own loopback name: `cadence-<port>.localhost:<port>`.
/// Browsers resolve every `*.localhost` name to loopback (RFC 6761) and
/// scope cookies by host, not port — so a session cookie set on this
/// name is never sent to another board, an agent's dev server or any
/// other service on `127.0.0.1`/`localhost`/`cadence.localhost`, whatever
/// its port. Loopback sessions are opened and honoured on this Host only.
pub(crate) use super::board_host;

/// Where a request came from, for session binding. `Entry` is the
/// deployment-pinned credential-entry origin: a distinct browser origin and
/// a distinct, daemon-issued entry session scope — never the loopback
/// operator session and never inferred from a `Host` value alone.
#[derive(Clone, Debug)]
enum ReqOrigin {
    Known(Origin),
    Entry(super::credential_entry::EntryOrigin),
    /// No session can be used or opened on this request: the Host is not
    /// this board's own name, or names the tailnet without the proof.
    NoSession(String),
}

fn request_origin(request: &Request, opts: &ServeOpts) -> ReqOrigin {
    match tailnet_proxy(request, opts) {
        Some(Ok(())) => ReqOrigin::Known(Origin::Tailnet),
        Some(Err(r)) => ReqOrigin::NoSession(format!(
            "this request names the tailnet but is not proven to come through tailscale \
             serve — {}: {}",
            r.check.as_str(),
            r.why
        )),
        None => {
            let host = header_value(request, "Host")
                .unwrap_or_default()
                .trim()
                .to_ascii_lowercase();
            // CAD-1085: the root-pinned credential-entry origin is a
            // distinct browser origin with its own daemon-issued entry
            // session scope. It is NOT folded into `Origin::Loopback`:
            // the entry cookie is separate, the daemon verifies that
            // `entry_origin` was persisted at sign-in, and a board-origin
            // session cannot satisfy it. The `Host` only routes the
            // request to that scope; it is not the authentication.
            if let Some(entry) = super::credential_entry::EntryOrigin::from_opts(opts) {
                if entry.matches_host(&host) {
                    return ReqOrigin::Entry(entry);
                }
            }
            // CAD-526: this instance's configured public name — the
            // `aud` assertions are minted for — is its own origin, as
            // distinct from the local login surface as tailnet is.
            if let Some(public) = &opts.public {
                if host == public.host {
                    return ReqOrigin::Known(Origin::Public);
                }
            }
            let own = board_host(opts.port);
            if host == own {
                ReqOrigin::Known(Origin::Loopback)
            } else {
                ReqOrigin::NoSession(format!(
                    "operator sessions live only on this board's own name, http://{own} — \
                     not '{host}'"
                ))
            }
        }
    }
}

/// The public session cookie (contract §7): `__Host-` pins `Secure`,
/// `Path=/` and no `Domain`, so a sibling host under `*.BOARD_DOMAIN`
/// can neither toss nor overwrite it.
pub(crate) use super::PUBLIC_COOKIE;
/// The unprefixed spelling the platform worker accepts inbound as a
/// local-dev allowance — the board reads it too; it always mints the
/// `__Host-` name.
const PUBLIC_COOKIE_INSECURE: &str = "aos-board-session";

/// The session cookie's name on this board. The port keeps two boards
/// on one host from clobbering each other's cookie (cookies ignore
/// ports); `__Host-` on the https origins (tailnet, and the public
/// board host — CAD-526) makes the browser enforce `Secure`, `Path=/`
/// and no `Domain`.
fn cookie_name(opts: &ServeOpts, origin: Origin) -> String {
    match origin {
        Origin::Loopback => format!("cadence_operator_{}", opts.port),
        Origin::Tailnet => format!("__Host-cadence_operator_{}", opts.port),
        Origin::Public => PUBLIC_COOKIE.to_string(),
    }
}

/// The ordinary board's browser Origin (public, tailnet or loopback). Used
/// for the entry page's selector-only "continue on the board" link; the
/// auth-only POST accepts any configured board Origin, not a caller-chosen
/// one.
pub(super) fn board_origin(opts: &ServeOpts) -> String {
    if let Some(public) = &opts.public {
        format!("{}://{}", public_scheme(&public.host), public.host)
    } else if let Some((dns, port)) = &opts.tailnet {
        super::tailnet_url(dns, *port)
    } else {
        format!("http://{}", board_host(opts.port))
    }
}

/// Is `origin` a configured ordinary board Origin (never the entry origin)?
/// The auth-only POST's single cross-origin exception admits exactly this
/// set; the nonce/human Continue is still the authority.
pub(super) fn is_board_origin(opts: &ServeOpts, origin: &str) -> bool {
    let origin = origin.trim();
    if opts.board_public_only {
        return opts.public.as_ref().is_some_and(|public| {
            origin.split_once("://").is_some_and(|(scheme, host)| {
                scheme.eq_ignore_ascii_case(public_scheme(&public.host))
                    && host.eq_ignore_ascii_case(&public.host)
            })
        });
    }
    let origin = origin.to_ascii_lowercase();
    if let Some(entry) = super::credential_entry::EntryOrigin::from_opts(opts) {
        if origin == entry.origin().to_ascii_lowercase() {
            return false;
        }
    }
    super::write_path::origin_allowed(&origin, opts.port, &opts.allow_hosts, &opts.allow_origins)
}

/// The browser peer of the auth-only POST must not be tied to an agent or
/// be unattributable. A proxy/foreign socket or an unowned local browser is
/// fine; the nonce and the daemon's positive UI-peer proof are the
/// authority. No session is consulted here.
pub(super) fn authenticate_peer(
    request: &Request,
    state_dir: &std::path::Path,
    opts: &ServeOpts,
) -> Result<(), HttpResp> {
    let origin = ReqOrigin::NoSession("credential-entry authentication peer".to_string());
    match attribute(request, state_dir, opts, &origin, None) {
        Attribution::Agent(alias) => Err(guard_fail(
            "session_from_agent",
            &format!("credential entry sign-in refused: this connection is agent '{alias}'"),
        )),
        Attribution::AgentUid => Err(guard_fail(
            "session_from_agent",
            "credential entry sign-in refused: this connection is the agent UID",
        )),
        Attribution::Unknown(why) | Attribution::Unavailable(why) => Err(guard_fail(
            "caller_identity",
            &format!("credential entry sign-in refused: the caller is unattributable — {why}"),
        )),
        Attribution::NoAgent | Attribution::Foreign(_) | Attribution::Proxy(_) => Ok(()),
    }
}

/// The credential-entry session cookie: a distinct name on a distinct
/// origin, issued only by the entry-origin device poll for a session the
/// daemon persisted with `entry_origin`. It is never the loopback cookie,
/// so a board-origin session cannot be replayed into the form.
pub(super) fn entry_cookie_name(opts: &ServeOpts) -> String {
    format!("__Host-cadence_entry_{}", opts.port)
}

fn entry_session_cookie(request: &Request, opts: &ServeOpts) -> Option<String> {
    cookie_value(request, &[entry_cookie_name(opts)])
}

fn cookie_value(request: &Request, names: &[String]) -> Option<String> {
    request
        .headers()
        .iter()
        .filter(|h| h.field.equiv("Cookie"))
        .flat_map(|h| h.value.as_str().split(';'))
        .filter_map(|pair| pair.trim().split_once('='))
        .find(|(k, _)| names.iter().any(|n| n == *k))
        .map(|(_, v)| v.trim().to_string())
        .filter(|v| !v.is_empty())
}

/// CAD-1006: the request's session origin for the screen credential
/// relay — the `Origin` `request_origin` resolves to, or `None` when the
/// request names no session-bearing host. Read-only; the daemon re-verifies
/// the credential itself, this only chooses which check applies.
pub(super) fn request_origin_kind(request: &Request, opts: &ServeOpts) -> Option<Origin> {
    match request_origin(request, opts) {
        ReqOrigin::Known(o) => Some(o),
        // The entry origin is a distinct session scope, not one of the
        // board's `Origin` kinds; relays that need a board session must
        // not treat it as loopback.
        ReqOrigin::Entry(_) | ReqOrigin::NoSession(_) => None,
    }
}

/// CAD-1006: the session cookie value this request presents for `origin`
/// — the raw bearer token relayed (with the page key) to the daemon's
/// native `check`/`check_public`, so the *daemon* proves the session and
/// binds the frame capability to the resolved id. Never logged, never
/// sent to the frame. `None` when the request carries no such cookie.
pub(crate) fn session_token_for(
    request: &Request,
    opts: &ServeOpts,
    origin: Origin,
) -> Option<String> {
    session_cookie(request, opts, origin)
}

/// The live request's internal session proof for a native relay. The proof
/// is never accepted from multipart fields and is rechecked by the daemon.
pub(super) fn chat_upload_session_proof(request: &Request, opts: &ServeOpts) -> Option<Value> {
    let origin = request_origin_kind(request, opts)?;
    let token = session_token_for(request, opts, origin)?;
    let key = if origin == Origin::Public {
        String::new()
    } else {
        session_key(request)
    };
    Some(json!({ "token": token, "key": key, "origin": origin.as_str() }))
}

/// The session token the request presents for `origin`, if any.
fn session_cookie(request: &Request, opts: &ServeOpts, origin: Origin) -> Option<String> {
    // The public surface reads both the `__Host-` name and the worker's
    // unprefixed local-dev allowance (contract §7); the minted name
    // wins when a request carries both.
    let names = match origin {
        Origin::Public => vec![
            PUBLIC_COOKIE.to_string(),
            PUBLIC_COOKIE_INSECURE.to_string(),
        ],
        _ => vec![cookie_name(opts, origin)],
    };
    cookie_value(request, &names)
}

/// This request's own origin, as a browser on it would send `Origin`.
fn own_origin(request: &Request, origin: Origin) -> String {
    let host = header_value(request, "Host")
        .unwrap_or_default()
        .trim()
        .to_ascii_lowercase();
    match origin {
        Origin::Loopback => format!("http://{host}"),
        Origin::Tailnet => format!("https://{}", host.trim_end_matches(":443")),
        // `*.board.localhost[:port]` is a trustworthy http context; a
        // real board host only ever serves https (contract §1).
        Origin::Public => format!("{}://{host}", public_scheme(&host)),
    }
}

/// The scheme a public board host speaks (contract §1): `*.localhost`
/// is a trustworthy context where plain http applies; every real board
/// host is https — `cadencecloud.app` sits on an HSTS-preloaded TLD.
pub(crate) use super::public_scheme;

/// A cookie-bearing write must say where it comes from, and it must be
/// here: `Origin` present and equal to this request's scheme + Host.
fn require_own_origin(request: &Request, origin: Origin) -> Result<(), HttpResp> {
    let want = own_origin(request, origin);
    match header_value(request, "Origin") {
        Some(got) if got.trim().eq_ignore_ascii_case(&want) => Ok(()),
        Some(got) => Err(guard_fail(
            "origin",
            &format!(
                "an operator session is only accepted from its own origin ({want}); \
                 this request says '{got}'"
            ),
        )),
        None => Err(guard_fail(
            "origin",
            "a request carrying an operator session must send Origin",
        )),
    }
}

/// Ask the daemon whether `token` is a live session on `origin`.
/// The header carrying a session's second credential (review round 2,
/// PR #249). The page keeps it in this browser's `localStorage` — scoped
/// to its exact origin, port included — so a listener on another port
/// that receives the cookie (cookies ignore ports) never has it, and a
/// cross-site page cannot set a custom header without a preflight this
/// board refuses.
/// Public sessions (CAD-526) have no page key: the `__Host-` cookie is
/// the whole credential on an origin no other port can share.
pub(super) const SESSION_HEADER: &str = "X-Cadence-Session";

/// The page's session key, `""` when the request carries none.
fn session_key(request: &Request) -> String {
    header_value(request, SESSION_HEADER)
        .map(|k| k.trim().to_string())
        .unwrap_or_default()
}

/// Ask the daemon whether the cookie's `token` and the page's `key`
/// together are a live session on `origin`. A `public` request is
/// answered by `board_session_check` — the cookie alone — and can only
/// ever name a `public` session row. `budget` bounds the daemon's
/// answer for courtesy metadata (CAD-1193): a transport failure inside
/// it is `daemon_unavailable`, which `/api/meta` reports as
/// `signed_in: null` — never a manufactured `false`.
fn check_session(
    state_dir: &std::path::Path,
    token: &str,
    key: &str,
    origin: Origin,
    budget: Option<&client::MetaBudget>,
) -> Result<Option<Value>, HttpResp> {
    let (method, params) = if origin == Origin::Public {
        ("board_session_check", json!({"token": token}))
    } else {
        (
            "operator_session_check",
            json!({"token": token, "key": key, "origin": origin.as_str()}),
        )
    };
    let answered = match budget {
        Some(b) => b.read(state_dir, method, params),
        None => client::rpc(state_dir, method, params),
    };
    match answered {
        Ok(v) if v["valid"] == true && v["session"].is_object() => Ok(Some(v["session"].clone())),
        Ok(v) if v["valid"] == false => Ok(None),
        Ok(_) => Err(coded_response(
            503,
            "session_unavailable",
            "the daemon did not answer whether this session is valid",
            None,
        )),
        Err(e) if e.to_string().contains("Unknown method") => Err(coded_response(
            501,
            "unsupported_daemon",
            "this daemon does not support operator sessions — upgrade it",
            None,
        )),
        Err(e) => Err(coded_response(
            503,
            "daemon_unavailable",
            &format!("board sessions are checked by the daemon: {e}"),
            None,
        )),
    }
}

/// Ask the daemon whether `token` is a live session **scoped to the
/// trusted entry origin**. A board/normal-loopback session is not one:
/// the daemon stored `entry_origin` at sign-in and compares it here.
fn check_entry_session(
    state_dir: &std::path::Path,
    token: &str,
    key: &str,
    entry: &super::credential_entry::EntryOrigin,
    budget: Option<&client::MetaBudget>,
) -> Result<Option<Value>, HttpResp> {
    let params = json!({
        "token": token, "key": key, "entry_origin": entry.origin(), "public_only": entry.public_only,
    });
    let answered = match budget {
        Some(b) => b.read(state_dir, "credential_entry_session_check", params),
        None => client::rpc(state_dir, "credential_entry_session_check", params),
    };
    match answered {
        Ok(v) if v["valid"] == true && v["session"].is_object() => Ok(Some(v["session"].clone())),
        Ok(v) if v["valid"] == false => Ok(None),
        Ok(_) => Err(coded_response(
            503,
            "session_unavailable",
            "the daemon did not answer whether this entry session is valid",
            None,
        )),
        Err(e) if e.to_string().contains("Unknown method") => Err(coded_response(
            501,
            "unsupported_daemon",
            "this daemon does not support trusted credential entry — upgrade it",
            None,
        )),
        Err(e) => Err(coded_response(
            503,
            "daemon_unavailable",
            &format!("credential-entry sessions are checked by the daemon: {e}"),
            None,
        )),
    }
}

/// The fixed `entry_session_required` refusal a credential form gets
/// without a live entry-origin session.
pub(super) const ENTRY_SESSION_REQUIRED: &str =
    "The credential form needs the signed-in operator's session on this trusted entry \
     origin — sign in on that origin (device sign-in), then reopen the entry link";

/// The live public session this request's `__Host-` cookie names — the
/// read gate for the board's public surface (CAD-526): on that host a
/// request either carries a valid session or gets bounced to the
/// platform sign-in. `Err` is a daemon failure the caller must answer.
pub(super) fn public_session(
    request: &Request,
    state_dir: &std::path::Path,
    opts: &ServeOpts,
) -> Result<Option<Value>, HttpResp> {
    match request_origin(request, opts) {
        ReqOrigin::Known(Origin::Public) => match session_cookie(request, opts, Origin::Public) {
            Some(token) => {
                let budget = client::MetaBudget::fresh(client::MetaBudget::READ_CAP);
                check_session(state_dir, &token, "", Origin::Public, Some(&budget))
            }
            None => Ok(None),
        },
        _ => Ok(None),
    }
}

/// Read authority is deliberately weaker than write/operator authority:
/// the daemon's live cookie + tab key (public sessions use only their
/// cookie), with no inferred privilege from the peer's process.
/// Credentials stay in this request/stream and are never serialized.
/// The session scope a read proved. `Entry` is the daemon-issued,
/// entry-origin-scoped session; `Origin` is one of the board's own.
#[derive(Clone, Debug)]
enum SessionScope {
    Origin(Origin),
    Entry(super::credential_entry::EntryOrigin),
}

pub(super) struct ReadAdmission {
    proof: Option<(String, String, SessionScope)>,
    checked_at: std::time::Instant,
    held: Option<Held>,
}

/// Reader proof sent only over the board-to-daemon connection.
pub(super) enum ReadRelayProof {
    Operator,
    Public(String),
    Cli(String),
    Anonymous,
}

impl ReadRelayProof {
    pub(super) fn attach(&self, params: &mut Value) {
        match self {
            Self::Operator => {}
            Self::Public(token) => params["public_session"] = json!(token),
            Self::Cli(envelope) => params["cli_envelope"] = json!(envelope),
            Self::Anonymous => params["read_as"] = json!("service/anonymous"),
        }
    }
}

/// The caller spelling for a read `admit_read` already admitted.
///
/// A verified owner is `operator`. A member uses its exact verified subject
/// only when it fits the grant grammar; anonymous reads are not operator proof.
pub(super) fn read_actor(
    _admission: &ReadAdmission,
    request: &Request,
    state_dir: &std::path::Path,
    opts: &ServeOpts,
) -> Result<String, HttpResp> {
    board_caller(request, state_dir, opts, false, None).map(|caller| policy_caller(&caller))
}

/// A project policy must use the verified subject, not a lossy display handle.
pub(super) fn policy_caller(caller: &Caller) -> String {
    match caller {
        Caller::Named(named) if !named.operator => {
            crate::project_policy::policy_user_actor(&named.sub)
        }
        _ => caller_spelling(caller),
    }
}

/// The project-policy spelling for a resolved board caller.
pub(super) fn caller_spelling(caller: &Caller) -> String {
    match caller {
        Caller::Operator(_) => "operator".to_string(),
        Caller::Named(named) if named.operator => "operator".to_string(),
        Caller::Named(named) => format!("users/{}", named.author),
        Caller::Agent(alias) => format!("agents/{alias}"),
    }
}

impl ReadAdmission {
    pub(super) fn relay_proof(&self) -> ReadRelayProof {
        match &self.proof {
            Some((token, _, SessionScope::Origin(Origin::Public))) => {
                ReadRelayProof::Public(token.clone())
            }
            Some(_) => ReadRelayProof::Operator,
            None => ReadRelayProof::Anonymous,
        }
    }

    pub(super) const RECHECK: std::time::Duration = std::time::Duration::from_secs(5);

    pub(super) fn wait_timeout(&self) -> std::time::Duration {
        if self.proof.is_none() {
            Self::RECHECK
        } else {
            Self::RECHECK.saturating_sub(self.checked_at.elapsed())
        }
    }

    /// Revalidate a stream's session and the identity/role it admitted.
    /// Bytes already handed to the blocking writer are not retractable.
    pub(super) fn still_live(&mut self, state_dir: &std::path::Path) -> bool {
        self.revalidate(state_dir, false)
    }

    /// Check again immediately before forwarding a data frame.
    pub(super) fn still_live_before_frame(&mut self, state_dir: &std::path::Path) -> bool {
        self.revalidate(state_dir, true)
    }

    fn revalidate(&mut self, state_dir: &std::path::Path, force: bool) -> bool {
        let Some((token, key, origin)) = &self.proof else {
            return true;
        };
        if !force && self.checked_at.elapsed() < Self::RECHECK {
            return true;
        }
        let checked_at = std::time::Instant::now();
        let budget = client::MetaBudget::fresh(client::MetaBudget::READ_CAP);
        let live = match origin {
            SessionScope::Origin(origin) => {
                check_session(state_dir, token, key, *origin, Some(&budget))
            }
            SessionScope::Entry(entry) => {
                check_entry_session(state_dir, token, key, entry, Some(&budget))
            }
        };
        match live {
            Ok(Some(session)) => {
                let held = match origin {
                    SessionScope::Origin(origin) => held_of(*origin, &session),
                    SessionScope::Entry(_) => Some(Held::Operator),
                };
                if held.is_none() || held != self.held {
                    return false;
                }
                self.checked_at = checked_at;
                true
            }
            _ => false,
        }
    }
}

/// `--allow-anonymous-reads` is a local bootstrap policy: only the
/// loopback origin. `admit_read` and `/api/meta` share this predicate so a
/// tailnet client is never told unsigned reads are available while its
/// private reads are refused.
pub(super) fn anonymous_reads_on(opts: &ServeOpts, origin: Option<Origin>) -> bool {
    opts.allow_anonymous_reads
        && !opts.board_public_only
        && opts.public.is_none()
        && origin == Some(Origin::Loopback)
}

pub(super) fn admit_read(
    request: &Request,
    state_dir: &std::path::Path,
    opts: &ServeOpts,
) -> Result<ReadAdmission, HttpResp> {
    let checked_at = std::time::Instant::now();
    let admission = |proof, held| ReadAdmission {
        proof,
        checked_at,
        held,
    };
    let scope = match request_origin(request, opts) {
        ReqOrigin::Known(origin) => Some(SessionScope::Origin(origin)),
        ReqOrigin::Entry(entry) => Some(SessionScope::Entry(entry)),
        ReqOrigin::NoSession(_) => None,
    };
    match &scope {
        Some(SessionScope::Origin(origin)) => {
            if let Some(token) = session_cookie(request, opts, *origin) {
                let key = session_key(request);
                let budget = client::MetaBudget::fresh(client::MetaBudget::READ_CAP);
                if let Some(session) =
                    check_session(state_dir, &token, &key, *origin, Some(&budget))?
                {
                    if let Some(held) = held_of(*origin, &session) {
                        return Ok(admission(
                            Some((token, key, SessionScope::Origin(*origin))),
                            Some(held),
                        ));
                    }
                }
            }
        }
        Some(SessionScope::Entry(entry)) => {
            if let Some(token) = entry_session_cookie(request, opts) {
                let key = session_key(request);
                let budget = client::MetaBudget::fresh(client::MetaBudget::READ_CAP);
                if check_entry_session(state_dir, &token, &key, entry, Some(&budget))?.is_some() {
                    return Ok(admission(
                        Some((token, key, SessionScope::Entry(entry.clone()))),
                        Some(Held::Operator),
                    ));
                }
            }
        }
        None => {}
    }
    // A session, when presented, is checked before the loopback bootstrap
    // fallback so a stream retains its real identity and role.
    if let Some(SessionScope::Origin(origin)) = &scope {
        if anonymous_reads_on(opts, Some(*origin)) {
            return Ok(admission(None, None));
        }
    }
    let (code, message) = match &scope {
        Some(SessionScope::Origin(Origin::Public)) => (
            "board_session_required",
            "a board session is required — sign in through your company's workspace",
        ),
        Some(SessionScope::Entry(_)) => ("entry_session_required", ENTRY_SESSION_REQUIRED),
        _ => (
            "operator_session_required",
            "a local board session is required — sign in with cadence ui login",
        ),
    };
    Err(coded_response(401, code, message, None))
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

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct SessionReq {
    nonce: String,
}

fn set_cookie(resp: &mut HttpResp, value: &str) {
    if let Ok(h) = Header::from_bytes("Set-Cookie", value.as_bytes()) {
        resp.add_header(h);
    }
}

fn no_store(mut resp: HttpResp) -> HttpResp {
    resp.add_header(Header::from_bytes("Cache-Control", "no-store").unwrap());
    resp
}

fn cookie_attrs(origin: Origin, max_age: i64) -> String {
    match origin {
        // The contract's full set (§7): `Secure` applies even on
        // `*.board.localhost` — those names are trustworthy contexts.
        Origin::Public => format!(
            "Path=/; HttpOnly; SameSite=Lax; Secure; Max-Age={}",
            max_age.min(crate::operator_auth::PUBLIC_SESSION_SECS)
        ),
        Origin::Tailnet => {
            format!("Path=/; HttpOnly; SameSite=Strict; Secure; Max-Age={max_age}")
        }
        Origin::Loopback => format!("Path=/; HttpOnly; SameSite=Strict; Max-Age={max_age}"),
    }
}

fn cookie_attrs_entry(max_age: i64) -> String {
    format!("Path=/; HttpOnly; SameSite=Strict; Secure; Max-Age={max_age}")
}

/// A write on the entry origin must name exactly that origin. The board's
/// Host routing is not the authentication; this is the same-origin guard
/// for the daemon-issued entry session.
fn require_entry_origin(
    request: &Request,
    entry: &super::credential_entry::EntryOrigin,
) -> Result<(), HttpResp> {
    match header_value(request, "Origin") {
        Some(got) if entry.matches_origin(&got) => Ok(()),
        Some(got) => Err(guard_fail(
            "origin",
            &format!(
                "the trusted credential origin only accepts its own Origin ({}); \
                 this request says '{got}'",
                entry.origin()
            ),
        )),
        None => Err(guard_fail(
            "origin",
            "a request carrying a credential-entry session must send Origin",
        )),
    }
}

/// The entry-origin session proof for a secret-bearing relay. Only an
/// entry-scoped cookie on the pinned origin produces one; it names the
/// pinned origin so the daemon can verify the server-issued scope.
pub(super) fn credential_entry_session_proof(request: &Request, opts: &ServeOpts) -> Option<Value> {
    let ReqOrigin::Entry(entry) = request_origin(request, opts) else {
        return None;
    };
    let token = entry_session_cookie(request, opts)?;
    Some(json!({
        "token": token,
        "key": session_key(request),
        "origin": Origin::Loopback.as_str(),
        "entry_origin": entry.origin(),
        "public_only": entry.public_only,
    }))
}

/// `POST /api/session {"nonce"}` — exchange a login link for a session:
/// the cookie (`Set-Cookie`) plus `{"session_key"}` for the page, both
/// required on later private reads and writes. The write guards apply, and the Host must be this board's own
/// name (or the proven tailnet), and `Origin` must be this request's
/// own; the link must have been minted for this origin. The peer is
/// attributed BEFORE the exchange, under the same rule as a
/// session-bearing write: a peer tied to an agent, or one the board
/// cannot attribute (its socket already gone, or this uid's with no
/// visible owner), spends the link and gets nothing.
pub(super) fn open(
    request: &mut Request,
    state_dir: &std::path::Path,
    opts: &ServeOpts,
) -> HttpResp {
    if let Err(resp) = write_guard(request, "application/json", opts) {
        return resp;
    }
    let origin = match request_origin(request, opts) {
        ReqOrigin::Known(o) => o,
        ReqOrigin::Entry(_) => {
            // HELD until the reviewed local board-continue transport lands:
            // no nonce is accepted in an entry URL/fragment. The entry
            // origin uses the existing device sign-in (if configured) for
            // now; board link exchange stays on the ordinary board origin.
            return guard_fail(
                "session_origin",
                "local link sign-in is not enabled on the trusted credential origin — \
                 do not put a sign-in nonce in this URL; use the configured device sign-in",
            );
        }
        ReqOrigin::NoSession(why) => {
            return guard_fail("session_origin", &format!("sign-in refused: {why}"))
        }
    };
    if origin == Origin::Public {
        // The public surface signs in through the platform assertion —
        // `POST /__platform/session`, never a local login link (contract
        // §9: refuse other sign-in methods on it).
        return guard_fail(
            "session_origin",
            "sign-in on this board is the platform's — POST a verified assertion to \
             /__platform/session, or browse to /__platform/login",
        );
    }
    if let Err(resp) = require_own_origin(request, origin) {
        return resp;
    }
    let bytes = match read_body(request, 4096) {
        Ok(b) => b,
        Err(resp) => return resp,
    };
    let req: SessionReq = match parse_json(&bytes) {
        Ok(r) => r,
        Err(resp) => return resp,
    };
    let user_agent = header_value(request, "User-Agent").unwrap_or_default();
    let refusal =
        match attribute(request, state_dir, opts, &ReqOrigin::Known(origin), None) {
        Attribution::Agent(alias) => Some((
            "session_from_agent",
            alias.clone(),
            format!("sign-in refused: this request comes from agent '{alias}' — the link is spent"),
        )),
        Attribution::AgentUid => Some((
            "session_from_agent",
            crate::agent_uid::AGENT_USER.to_string(),
            "sign-in refused: this request comes from the agent UID — the link is spent"
                .to_string(),
        )),
        // `Unavailable` cannot occur here — this caller passes no
        // budget; it maps to the same refusal as `Unknown` if ever
        // reached so the exchange stays fail-closed.
        Attribution::Unknown(why) | Attribution::Unavailable(why) => Some((
            "caller_identity",
            "unattributable".to_string(),
            format!("sign-in refused: the board cannot attribute this caller — {why}; the link is spent"),
        )),
        Attribution::NoAgent | Attribution::Foreign(_) | Attribution::Proxy(_) => None,
    };
    let opened = client::rpc(
        state_dir,
        "operator_session_open",
        json!({"nonce": req.nonce, "origin": origin.as_str(), "user_agent": user_agent}),
    );
    let opened = match opened {
        Ok(v) => v,
        Err(e) if e.code() == Some("login_link") => {
            return no_store(guard_fail("login_link", &e.to_string()))
        }
        // The daemon saw an agent on the BOARD's own connection: a board
        // an agent started opens no session.
        Err(e) if e.code() == Some("session_from_agent") => {
            return no_store(guard_fail("session_from_agent", &e.to_string()))
        }
        Err(e) if e.to_string().contains("Unknown method") => {
            return coded_response(
                501,
                "unsupported_daemon",
                "this daemon does not support operator sessions — upgrade it",
                None,
            )
        }
        Err(e) => {
            return coded_response(503, "daemon_unavailable", &e.to_string(), None);
        }
    };
    let token = opened["token"].as_str().unwrap_or_default().to_string();
    if let Some((check, agent, msg)) = refusal {
        let _ = client::rpc(
            state_dir,
            "operator_session_stolen",
            json!({"token": token, "agent": agent}),
        );
        return guard_fail(check, &msg);
    }
    let now = crate::issue::time::now_epoch();
    let expires = opened["session"]["expires_at"].as_i64().unwrap_or(now);
    // The key goes to this browser only, once: it keeps it in
    // `localStorage` and sends it as `X-Cadence-Session`.
    let key = opened["key"].as_str().unwrap_or_default();
    let body = serde_json::to_vec(&json!({ "session_key": key })).unwrap_or_default();
    let mut resp = Response::from_data(body).with_status_code(StatusCode(200));
    resp.add_header(Header::from_bytes("Content-Type", "application/json").unwrap());
    set_cookie(
        &mut resp,
        &format!(
            "{}={token}; {}",
            cookie_name(opts, origin),
            cookie_attrs(origin, (expires - now).max(0))
        ),
    );
    no_store(resp)
}

/// `POST /api/session/logout` — end the presenting session (if any) and
/// clear its cookie. Idempotent.
pub(super) fn logout(request: &Request, state_dir: &std::path::Path, opts: &ServeOpts) -> HttpResp {
    if let Err(resp) = write_guard(request, "application/json", opts) {
        return resp;
    }
    let origin = match request_origin(request, opts) {
        ReqOrigin::Known(origin) => origin,
        ReqOrigin::Entry(entry) => {
            if let Some(token) = entry_session_cookie(request, opts) {
                if let Err(resp) = require_entry_origin(request, &entry) {
                    return resp;
                }
                if let Err(e) = client::rpc(
                    state_dir,
                    "operator_session_logout",
                    json!({"token": token}),
                ) {
                    return coded_response(503, "daemon_unavailable", &e.to_string(), None);
                }
            }
            let mut resp = Response::from_data(Vec::new()).with_status_code(StatusCode(204));
            set_cookie(
                &mut resp,
                &format!("{}=; {}", entry_cookie_name(opts), cookie_attrs_entry(0)),
            );
            return no_store(resp);
        }
        ReqOrigin::NoSession(_) => {
            return guard_fail("session_origin", "logout: no session lives on this Host")
        }
    };
    if let Some(token) = session_cookie(request, opts, origin) {
        if let Err(resp) = require_own_origin(request, origin) {
            return resp;
        }
        if let Err(e) = client::rpc(
            state_dir,
            "operator_session_logout",
            json!({"token": token}),
        ) {
            return coded_response(503, "daemon_unavailable", &e.to_string(), None);
        }
    }
    let mut resp = Response::from_data(Vec::new()).with_status_code(StatusCode(204));
    set_cookie(
        &mut resp,
        &format!(
            "{}=; {}",
            cookie_name(opts, origin),
            cookie_attrs(origin, 0)
        ),
    );
    no_store(resp)
}

// ---------- `/api/session/device/*` — device-grant sign-in (CAD-777) ----------
//
// The board backend acts like `cadence login`: `code` requests a grant
// for the configured issuer + workspace and shows the human the user
// code; `poll` exchanges the approval for a board session. The issuer
// device code lives only in the board's pending map under a random
// pending id — the browser never sees it. The `agc_` credential is
// verified and dropped, never stored or returned.
//
// Both routes are inert unless device login resolved (404, like an
// unknown shape), run the same guards as `/api/session`, and refuse
// agent peers without side effects: nothing is spent, no pending is
// dropped, no session is minted for a pane.

/// Bodies the device routes accept — exact shapes, nothing else.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct DeviceCodeReq {}

/// Bodies the device routes accept — exact shapes, nothing else.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct DevicePollReq {
    pending_id: String,
}

fn device_off() -> HttpResp {
    super::err_response(404, "no such write route")
}

/// The device sign-in surface for this request: a board origin (loopback/
/// tailnet) with its normal session scope, or the pinned credential-entry
/// origin with the distinct entry scope the daemon will persist.
fn device_origin(
    request: &Request,
    opts: &ServeOpts,
) -> std::result::Result<(Origin, Option<super::credential_entry::EntryOrigin>), HttpResp> {
    match request_origin(request, opts) {
        ReqOrigin::Known(origin) => {
            if origin == Origin::Public {
                return Err(guard_fail(
                    "session_origin",
                    "sign-in on this board is the platform's — device login applies \
                     to the loopback/tailnet surface only",
                ));
            }
            require_own_origin(request, origin)?;
            Ok((origin, None))
        }
        ReqOrigin::Entry(entry) => {
            require_entry_origin(request, &entry)?;
            // The daemon records the entry scope; the response is consumed
            // by the entry document's memory-only key reader, never storage.
            Ok((Origin::Loopback, Some(entry)))
        }
        ReqOrigin::NoSession(why) => Err(guard_fail(
            "session_origin",
            &format!("sign-in refused: {why}"),
        )),
    }
}

/// Refuse agent peers on the device routes. Unlike the link exchange
/// there is no nonce to spend: refusal is side-effect free, and a
/// poll refusal never drops the pending grant.
fn device_attribution(
    request: &Request,
    state_dir: &std::path::Path,
    opts: &ServeOpts,
    origin: Origin,
) -> Option<HttpResp> {
    match attribute(request, state_dir, opts, &ReqOrigin::Known(origin), None) {
        Attribution::Agent(alias) => Some(guard_fail(
            "session_from_agent",
            &format!(
                "sign-in refused: this request comes from agent '{alias}' — \
                 device sign-in is never minted for a pane"
            ),
        )),
        Attribution::AgentUid => Some(guard_fail(
            "session_from_agent",
            "sign-in refused: this request comes from the agent UID — \
             device sign-in is never minted for a pane",
        )),
        // `Unavailable` is unreachable on this unbounded path; it
        // refuses exactly like `Unknown` so the route stays fail-closed.
        Attribution::Unknown(why) | Attribution::Unavailable(why) => Some(guard_fail(
            "caller_identity",
            &format!("sign-in refused: the board cannot attribute this caller — {why}"),
        )),
        Attribution::NoAgent | Attribution::Foreign(_) | Attribution::Proxy(_) => None,
    }
}

/// `POST /api/session/device/code {}` — request a grant for the
/// configured issuer + workspace. Answers the human's display block
/// plus a pending id; the device code stays server-side.
#[allow(clippy::too_many_lines)]
pub(super) fn device_code(
    request: &mut Request,
    state_dir: &std::path::Path,
    opts: &ServeOpts,
) -> HttpResp {
    let login = &opts.device_login;
    // CAD-841: the daemon's store decides whether the route serves at
    // all — `clear` on a running board closes it on this very request.
    let Some(config) = device_config(state_dir, None) else {
        return device_off();
    };
    if let Err(resp) = write_guard(request, "application/json", opts) {
        return resp;
    }
    let (origin, _entry) = match device_origin(request, opts) {
        Ok(o) => o,
        Err(resp) => return resp,
    };
    if let Some(resp) = device_attribution(request, state_dir, opts, origin) {
        return resp;
    }
    let bytes = match read_body(request, 1024) {
        Ok(b) => b,
        Err(resp) => return resp,
    };
    let _: DeviceCodeReq = match parse_json(&bytes) {
        Ok(r) => r,
        Err(resp) => return resp,
    };
    let now = crate::issue::time::now_epoch();
    {
        let mut pending = login.pending.lock().unwrap_or_else(|e| e.into_inner());
        pending.retain(|_, p| p.expires_at > now);
        if pending.len() >= super::DEVICE_PENDING_CAP {
            return super::err_response(
                429,
                "too many pending device grants — wait for one to settle and retry",
            );
        }
    }
    // The issuer call runs WITHOUT the lock: holding it across up to
    // 20 s of network would stall every poll's prune/remove.
    let (display, code) = match crate::device_login::request_code(&*login.transport, &config) {
        Ok(v) => v,
        Err(_) => {
            return coded_response(
                502,
                "issuer_unavailable",
                "the issuer refused the device request",
                None,
            );
        }
    };
    let pending_id = match crate::operator_auth::random_credential() {
        Ok(id) => id,
        Err(e) => return coded_response(500, "internal", &e.to_string(), None),
    };
    {
        // Re-check under the lock: the cap may have filled while the
        // issuer answered — a dropped code is simply a dead grant.
        let mut pending = login.pending.lock().unwrap_or_else(|e| e.into_inner());
        if pending.len() >= super::DEVICE_PENDING_CAP {
            return super::err_response(
                429,
                "too many pending device grants — wait for one to settle and retry",
            );
        }
        // Expiry counts from when the issuer answered, not from before
        // its (up to 20 s) call — a slow issuer must not shorten the
        // grant the operator sees.
        pending.insert(
            pending_id.clone(),
            DevicePending {
                device_code: code,
                expires_at: crate::issue::time::now_epoch() + display.expires_in as i64,
            },
        );
    }
    super::json_response(json!({
        "pending_id": pending_id,
        "user_code": display.user_code,
        "verification_uri": display.verification_uri,
        "verification_uri_complete": display.verification_uri_complete,
        "expires_in": display.expires_in,
        "interval": display.interval,
    }))
}

/// `POST /api/session/device/poll {pending_id}` — exchange one wait
/// for its outcome. Terminal issuer states drop the pending; approval
/// verifies the credential and opens a device session with the same
/// cookie shape as `/api/session`.
#[allow(clippy::too_many_lines)]
pub(super) fn device_poll(
    request: &mut Request,
    state_dir: &std::path::Path,
    opts: &ServeOpts,
) -> HttpResp {
    let login = &opts.device_login;
    let Some(config) = device_config(state_dir, None) else {
        return device_off();
    };
    if let Err(resp) = write_guard(request, "application/json", opts) {
        return resp;
    }
    let (origin, entry) = match device_origin(request, opts) {
        Ok(o) => o,
        Err(resp) => return resp,
    };
    if let Some(resp) = device_attribution(request, state_dir, opts, origin) {
        return resp;
    }
    let bytes = match read_body(request, 1024) {
        Ok(b) => b,
        Err(resp) => return resp,
    };
    let req: DevicePollReq = match parse_json(&bytes) {
        Ok(r) => r,
        Err(resp) => return resp,
    };
    if !crate::operator_auth::well_formed(&req.pending_id) {
        return guard_fail("pending_id", "unknown device grant — request a code first");
    }
    let now = crate::issue::time::now_epoch();
    let (code, expires_at) = {
        let mut pending = login.pending.lock().unwrap_or_else(|e| e.into_inner());
        pending.retain(|_, p| p.expires_at > now);
        match pending.remove(&req.pending_id) {
            Some(p) => (p.device_code, p.expires_at),
            None => {
                return super::json_response(json!({"status": "expired"}));
            }
        }
    };
    let user_agent = header_value(request, "User-Agent").unwrap_or_default();
    match crate::device_login::poll_token(&*login.transport, &config, &code) {
        Ok(crate::device_login::Poll::Pending) => {
            repend(login, req.pending_id, code, expires_at);
            super::json_response(json!({"status": "pending"}))
        }
        Ok(crate::device_login::Poll::SlowDown) => {
            repend(login, req.pending_id, code, expires_at);
            super::json_response(json!({"status": "slow_down"}))
        }
        Ok(crate::device_login::Poll::Denied) => super::json_response(json!({"status": "denied"})),
        Ok(crate::device_login::Poll::Gone) => super::json_response(json!({"status": "expired"})),
        Ok(crate::device_login::Poll::Approved { token, .. }) => {
            // The daemon is the single live verification: it re-checks
            // the bearer against its pinned trust root at mint time, so
            // no second issuer call happens here — the device code is
            // already consumed and a transient failure would strand an
            // approved grant for nothing (review r5).
            // `rpc_answer` keeps the two failures apart (CAD-384): the
            // outer Err is transport — no daemon at the socket — and
            // the inner one is the daemon's own refusal, which the
            // browser reads as a sign-in refusal (403), never a
            // retryable outage. A failed live verification is the
            // issuer's answer, not a refusal — 502.
            let mut open_params = json!({
                // The daemon verifies this bearer live against its
                // pinned trust root and derives subject/workspace
                // itself — no identity field crosses this call.
                "token": token,
                "origin": origin.as_str(),
                "user_agent": user_agent,
            });
            if let Some(entry) = &entry {
                // Server-issued entry scope: the daemon requires this to
                // equal the live root profile origin and persists it on
                // the session row. A board-origin sign-in never has one.
                open_params["entry_origin"] = json!(entry.origin());
            }
            let opened = client::rpc_answer(state_dir, "operator_session_open_device", open_params);
            let opened = match opened {
                Err(e) => {
                    return coded_response(503, "daemon_unavailable", &e.to_string(), None);
                }
                Ok(Err(e)) => {
                    let (status, code) = if e.code() == Some("device_verification_failed") {
                        (502, "device_verification_failed")
                    } else {
                        (403, e.code().unwrap_or("device_sign_in_refused"))
                    };
                    return coded_response(status, code, &e.to_string(), None);
                }
                Ok(Ok(v)) => v,
            };
            let token = opened["token"].as_str().unwrap_or_default().to_string();
            let key = opened["key"].as_str().unwrap_or_default();
            let now = crate::issue::time::now_epoch();
            let expires = opened["session"]["expires_at"].as_i64().unwrap_or(now);
            let body = serde_json::to_vec(&json!({ "session_key": key })).unwrap_or_default();
            let mut resp = Response::from_data(body).with_status_code(StatusCode(200));
            resp.add_header(Header::from_bytes("Content-Type", "application/json").unwrap());
            let (name, attrs) = match &entry {
                Some(_) => (
                    entry_cookie_name(opts),
                    cookie_attrs_entry((expires - now).max(0)),
                ),
                None => (
                    cookie_name(opts, origin),
                    cookie_attrs(origin, (expires - now).max(0)),
                ),
            };
            set_cookie(&mut resp, &format!("{name}={token}; {attrs}"));
            no_store(resp)
        }
        Err(_) => {
            // Uncertain transport outcome: the grant may or may not
            // have been consumed issuer-side. Keep nothing pending —
            // a retry after an ambiguous exchange is a new code, the
            // same rule as the CLI's device login.
            super::json_response(json!({"status": "expired"}))
        }
    }
}

/// Return a still-waiting grant to the pending map after a poll,
/// keeping the issuer's expiry: a slow poller must not stretch the
/// grant past its TTL.
fn repend(login: &DeviceLogin, pending_id: String, code: String, expires_at: i64) {
    let mut pending = login.pending.lock().unwrap_or_else(|e| e.into_inner());
    // Always reinsert: the row held a slot before this poll removed
    // it, so the cap argument for dropping it does not hold — a
    // concurrent `/code` may already have taken the freed slot and a
    // transient overshoot is bounded by the in-flight polls. Dropping
    // the grant here would strand it at the issuer while the next
    // poll reports `expired`.
    pending.insert(
        pending_id,
        DevicePending {
            device_code: code,
            expires_at,
        },
    );
}

const INTENT_COOKIE: &str = "__Host-aos-board-intent";
const CLEAR_INTENT: &str =
    "__Host-aos-board-intent=; Path=/; Secure; HttpOnly; SameSite=Lax; Max-Age=0";

/// Resolve the dedicated mode once, before the server starts accepting requests.
pub(super) fn dedicated_config(opts: &ServeOpts) -> CadenceResult<Option<String>> {
    #[cfg(test)]
    if let Some(value) = &opts.dedicated_deployment_for_test {
        return validate_dedicated_config(opts, value.clone());
    }
    let value = match std::env::var("AGENTICOS_DEDICATED_BOARD_DEPLOYMENT") {
        Ok(value) => value,
        Err(std::env::VarError::NotPresent) => return Ok(None),
        Err(_) => return Err(Error::rejected("invalid dedicated board deployment")),
    };
    validate_dedicated_config(opts, value)
}

fn validate_dedicated_config(opts: &ServeOpts, value: String) -> CadenceResult<Option<String>> {
    if !opts.board_public_only {
        return Err(Error::rejected("dedicated board requires public-only mode"));
    }
    if !crate::board_identity::dedicated_deployment_ok(&value) {
        return Err(Error::rejected("invalid dedicated board deployment"));
    }
    let public = opts
        .public
        .as_ref()
        .ok_or_else(|| Error::rejected("dedicated board requires public identity"))?;
    let authorize = public
        .authorize_url
        .parse::<ureq::http::Uri>()
        .map_err(|_| Error::rejected("invalid dedicated authorize URL"))?;
    let authorize_authority = authorize
        .authority()
        .ok_or_else(|| Error::rejected("invalid dedicated authorize URL"))?;
    if !crate::board_identity::dedicated_issuer_ok(&public.issuer)
        || authorize.scheme_str() != Some("https")
        || authorize_authority.as_str().contains('@')
        || authorize.path() != "/v2/board/authorize"
        || authorize.query().is_some()
        || public.authorize_url
            != format!(
                "https://{}/v2/board/authorize",
                authorize_authority.as_str()
            )
        || public_scheme(&public.host) != "https"
        || !crate::board_identity::valid_aud(&public.host)
        || public.company.is_empty()
    {
        return Err(Error::rejected(
            "invalid dedicated public HTTPS configuration",
        ));
    }
    Ok(Some(value))
}

fn intent_redirect(to: &str, opts: &ServeOpts, deployment: &str) -> HttpResp {
    let Some(public) = opts.public.as_ref() else {
        return platform_fail(503, "capability_unavailable", "public identity unavailable");
    };
    let Ok(state) = crate::operator_auth::random_credential() else {
        return platform_fail(503, "capability_unavailable", "sign-in unavailable");
    };
    let location = format!(
        "{}?deployment={}&to={}&state={}",
        public.authorize_url,
        pct_encode(deployment),
        pct_encode(to),
        state
    );
    let mut resp = Response::from_data(Vec::new()).with_status_code(StatusCode(302));
    resp.add_header(Header::from_bytes("Location", location.as_bytes()).unwrap());
    set_cookie(
        &mut resp,
        &format!("{INTENT_COOKIE}={state}; Path=/; Secure; HttpOnly; SameSite=Lax; Max-Age=300"),
    );
    no_store(resp)
}

fn safe_dedicated_to(raw: &str, opts: &ServeOpts) -> Option<String> {
    let public = opts.public.as_ref()?;
    let origin = format!("https://{}", public.host);
    let tail = raw.strip_prefix(&origin)?;
    if !tail.starts_with('/')
        || tail.starts_with("//")
        || tail.starts_with("/__platform/")
        || tail.contains('#')
        || tail.bytes().any(|b| b == b'\\' || b.is_ascii_control())
    {
        return None;
    }
    let decoded = pct_decode(tail)?;
    if decoded.bytes().any(|b| b == b'\\' || b.is_ascii_control()) {
        return None;
    }
    Some(format!("{origin}{tail}"))
}

const CALLBACK_JS: &str = r#"(() => {
  const fragment = location.hash.slice(1);
  history.replaceState(null, '', location.pathname);
  const fail = () => { document.getElementById('status').textContent = 'Sign-in failed. Please try again.'; };
  const p = new URLSearchParams(fragment);
  if ([...p.keys()].some(k => !['assertion','state','next'].includes(k)) ||
      ['assertion','state','next'].some(k => p.getAll(k).length !== 1 || !p.get(k))) { fail(); return; }
  const assertion = p.get('assertion'), state = p.get('state'), next = p.get('next');
  let decoded;
  try { decoded = decodeURIComponent(next); } catch (_) { fail(); return; }
  if (!next.startsWith('/') || next.startsWith('//') || /[\\\x00-\x1f\x7f]/.test(next) ||
      /[\\\x00-\x1f\x7f]/.test(decoded)) { fail(); return; }
  let target;
  try { target = new URL(next, location.origin); } catch (_) { fail(); return; }
  if (target.origin !== location.origin || target.hash || target.pathname.startsWith('/__platform/')) { fail(); return; }
  fetch('/__platform/session', {method:'POST', credentials:'same-origin', headers:{'Content-Type':'application/json'}, body:JSON.stringify({assertion,state})})
    .then(r => { if (!r.ok) throw new Error(); return r.json(); })
    .then(r => { if (!r.ok) throw new Error(); location.replace(target.href); })
    .catch(fail);
})();"#;
// ---------- `/__platform/*` — the AgenticOS sign-in contract (CAD-526) ----------
//
// What the board itself answers on its public name
// (`docs/…/aos-board-identity-contract.md` §3, §8): the assertion-bearing
// session create, the login bounce, and a 404 for anything else under the
// reserved prefix. The worker's copies answer without a container; these
// are the same answers a request that did reach the container gets.

/// `{"ok": false, "error": {code, message}}` — the envelope the contract's
/// handoff page reads (`(await res.json()).error.code`), the same shape
/// the platform worker's `fail()` emits.
fn platform_fail(status: u16, code: &'static str, message: &str) -> HttpResp {
    let body = serde_json::to_vec(&json!({
        "ok": false,
        "error": {"code": code, "message": message},
    }))
    .unwrap_or_default();
    let mut resp = Response::from_data(body).with_status_code(StatusCode(status));
    resp.add_header(Header::from_bytes("Content-Type", "application/json").unwrap());
    no_store(resp)
}

/// The platform error codes the handoff page surfaces (contract §9).
/// `capability_unavailable` is the misconfigured-JWKS/config answer.
fn platform_status(code: &str) -> u16 {
    match code {
        "capability_unavailable" => 503,
        "not_a_member" | "role_unmapped" | "audience_mismatch" => 403,
        _ => 401,
    }
}

/// Percent-encode for a query value — `?to=<absolute URL>` needs the
/// URL's `?`, `&` and `#` escaped. Unreserved RFC 3986 characters pass.
fn pct_encode(raw: &str) -> String {
    raw.bytes()
        .map(|b| match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                (b as char).to_string()
            }
            _ => format!("%{b:02X}"),
        })
        .collect()
}

/// `302` to the platform's authorize endpoint with `to=<absolute URL>`
/// (contract §3 step 1): what an absent or expired credential answers.
fn redirect_to_authorize(to: &str, opts: &ServeOpts) -> HttpResp {
    let Some(public) = &opts.public else {
        return platform_fail(
            503,
            "capability_unavailable",
            "this board has no platform sign-in configured",
        );
    };
    let location = format!("{}?to={}", public.authorize_url, pct_encode(to));
    let mut resp = Response::from_data(Vec::new()).with_status_code(StatusCode(302));
    if let Ok(h) = Header::from_bytes("Location", location.as_bytes()) {
        resp.add_header(h);
    }
    no_store(resp)
}

/// The absolute URL a `to` may name (contract's `parseBoardUrl` mirror):
/// this board's public host only — a `to` for anywhere else is refused,
/// and a `to` under `/__platform/` collapses to `/` (it would loop).
fn board_url(raw: &str, opts: &ServeOpts) -> Option<String> {
    let public = opts.public.as_ref()?;
    let origin = format!("{}://{}", public_scheme(&public.host), public.host);
    let rest = raw
        .strip_prefix("https://")
        .or_else(|| raw.strip_prefix("http://"))?;
    let (hostport, tail) = match rest.split_once('/') {
        Some((h, t)) => (h, format!("/{t}")),
        None => (rest, "/".to_string()),
    };
    if hostport.contains('@') || !hostport.eq_ignore_ascii_case(&public.host) {
        return None;
    }
    let mut tail = tail.split('#').next().unwrap_or("/").to_string();
    if tail.is_empty() || tail.starts_with("//") || tail.starts_with("/__platform/") {
        tail = "/".to_string();
    }
    // Plain http `to`s name only a localhost board (contract §3).
    if !raw.starts_with("https://") && public_scheme(&public.host) != "http" {
        return None;
    }
    Some(format!("{origin}{tail}"))
}

/// The absolute URL of this very request — the `to` a browser
/// navigation bounces with.
fn request_url(request: &Request) -> String {
    let host = header_value(request, "Host").unwrap_or_default();
    format!("{}://{}{}", public_scheme(&host), host, request.url())
}

/// `GET /__platform/login` — the container-side bounce (contract §3):
/// `?to=<absolute board URL>` is honoured when it names this host;
/// anything else sends the user to the board root.
pub(super) fn platform_login(opts: &ServeOpts, query: &str, dedicated: Option<&str>) -> HttpResp {
    let fallback = opts
        .public
        .as_ref()
        .map(|public| format!("{}://{}/", public_scheme(&public.host), public.host))
        .unwrap_or_else(|| "/".to_string());
    if let Some(deployment) = dedicated {
        let values: Vec<_> = query
            .split('&')
            .filter_map(|part| {
                let (key, value) = part.split_once('=')?;
                (pct_decode(key).as_deref() == Some("to")).then_some(value)
            })
            .collect();
        let to = if values.len() == 1 {
            pct_decode(values[0])
                .and_then(|raw| safe_dedicated_to(&raw, opts))
                .unwrap_or(fallback)
        } else {
            fallback
        };
        return intent_redirect(&to, opts, deployment);
    }
    let to = query
        .split('&')
        .filter_map(|kv| kv.split_once('='))
        .find(|(k, _)| *k == "to")
        .and_then(|(_, v)| pct_decode(v))
        .and_then(|raw| board_url(&raw, opts))
        .unwrap_or(fallback);
    redirect_to_authorize(&to, opts)
}

/// The contract's response for any other read on `/__platform/*`:
/// `/__platform/callback` is the worker's own static page — a request
/// that still reached the container is bounced to `/`, everything else
/// is a plain 404 (contract §5/§8).
pub(super) fn platform_read(path: &str, dedicated: Option<&str>) -> HttpResp {
    if dedicated.is_some() && (path == "/__platform/callback" || path == "/__platform/callback.js")
    {
        let (body, content_type) = if path.ends_with(".js") {
            (CALLBACK_JS, "application/javascript")
        } else {
            ("<!doctype html><html><head><meta charset=\"utf-8\"><title>Signing in</title><script defer src=\"/__platform/callback.js\"></script></head><body><p id=\"status\">Signing in…</p><a href=\"/__platform/login\">Try again</a></body></html>", "text/html; charset=utf-8")
        };
        let mut resp = Response::from_data(body.as_bytes().to_vec());
        resp.add_header(Header::from_bytes("Content-Type", content_type).unwrap());
        resp.add_header(Header::from_bytes("Content-Security-Policy", "default-src 'none'; script-src 'self'; connect-src 'self'; base-uri 'none'; frame-ancestors 'none'; form-action 'none'").unwrap());
        return no_store(resp);
    }
    if path == "/__platform/callback" {
        let mut resp = Response::from_data(Vec::new()).with_status_code(StatusCode(302));
        if let Ok(h) = Header::from_bytes("Location", "/") {
            resp.add_header(h);
        }
        return no_store(resp);
    }
    platform_unknown()
}

/// `other /__platform/*` → 404 (contract §8) — every method included:
/// a non-GET on the reserved prefix never matches a board route.
pub(super) fn platform_unknown() -> HttpResp {
    platform_fail(404, "not_found", "Unknown route.")
}

/// A read on the public host without a live board session (contract
/// §9): a browser navigation bounces `302` to authorize with the
/// current URL as `to`; an API/fetch read gets `401` —
/// `board_session_required` — so no SPA request is mistaken for a
/// navigation.
pub(super) fn session_bounce(
    request: &Request,
    path: &str,
    opts: &ServeOpts,
    dedicated: Option<&str>,
) -> HttpResp {
    let navigation = !path.starts_with("/api/")
        && header_value(request, "Accept")
            .unwrap_or_default()
            .contains("text/html");
    if navigation {
        if let Some(deployment) = dedicated {
            let fallback = format!("https://{}/", opts.public.as_ref().unwrap().host);
            let to = safe_dedicated_to(&request_url(request), opts).unwrap_or(fallback);
            intent_redirect(&to, opts, deployment)
        } else {
            redirect_to_authorize(&request_url(request), opts)
        }
    } else {
        platform_fail(
            401,
            "board_session_required",
            "a board session is required — sign in through your company's workspace",
        )
    }
}

/// `POST /__platform/session` — the only request that reaches the
/// container unauthenticated (contract §5): the compact JWS in
/// `{assertion}` is the credential; the daemon verifies it against the
/// platform JWKS before a session exists. `X-Cadence-Board` is
/// deliberately not required — the handoff page is the worker's own
/// static file; the JSON content-type alone blocks a plain cross-site
/// form post, and the single-use `jti` is the real replay defence.
pub(super) fn platform_session(
    request: &mut Request,
    state_dir: &std::path::Path,
    opts: &ServeOpts,
    dedicated: Option<&str>,
) -> HttpResp {
    let mut response = platform_session_inner(request, state_dir, opts, dedicated);
    if dedicated.is_some() {
        set_cookie(&mut response, CLEAR_INTENT);
    }
    response
}

fn platform_session_inner(
    request: &mut Request,
    state_dir: &std::path::Path,
    opts: &ServeOpts,
    dedicated: Option<&str>,
) -> HttpResp {
    if opts.public.is_none() {
        return platform_fail(404, "not_found", "Unknown route.");
    }
    let ct = header_value(request, "Content-Type").unwrap_or_default();
    if ct.trim() != "application/json" {
        return platform_fail(
            400,
            "assertion_invalid",
            "request body must be application/json",
        );
    }
    // A browser caller must be same-origin here; a non-browser one
    // (the contract §10 CLI) sends neither header.
    if let Some(sfs) = header_value(request, "Sec-Fetch-Site") {
        if !sfs.eq_ignore_ascii_case("same-origin") {
            return platform_fail(403, "assertion_invalid", "cross-site request rejected");
        }
    }
    if dedicated.is_some() {
        let expected = format!("https://{}", opts.public.as_ref().unwrap().host);
        let origins: Vec<_> = request
            .headers()
            .iter()
            .filter(|h| h.field.equiv("Origin"))
            .collect();
        if origins.len() != 1 || origins[0].value.as_str() != expected {
            return platform_fail(403, "assertion_invalid", "origin is not this board's");
        }
    }
    if let Some(origin) = header_value(request, "Origin") {
        let host = header_value(request, "Host").unwrap_or_default();
        let own = format!("{}://{}", public_scheme(&host), host.to_ascii_lowercase());
        if !origin.trim().eq_ignore_ascii_case(&own) {
            return platform_fail(403, "assertion_invalid", "origin is not this board's");
        }
    }
    let bytes = match read_body(request, 8192) {
        Ok(b) => b,
        Err(resp) => return resp,
    };
    #[derive(Deserialize)]
    #[serde(deny_unknown_fields)]
    struct LegacySession {
        assertion: String,
    }
    #[derive(Deserialize)]
    #[serde(deny_unknown_fields)]
    struct DedicatedSession {
        assertion: String,
        state: Option<String>,
    }
    let parsed = if dedicated.is_some() {
        parse_json::<DedicatedSession>(&bytes).map(|req| (req.assertion, req.state))
    } else {
        parse_json::<LegacySession>(&bytes).map(|req| (req.assertion, None))
    };
    let Ok((assertion, state)) = parsed else {
        return platform_fail(400, "assertion_invalid", "request body is not valid JSON");
    };
    if assertion.is_empty() {
        return platform_fail(400, "assertion_invalid", "request body is not valid JSON");
    }
    if dedicated.is_some() {
        let mut cookies = request
            .headers()
            .iter()
            .filter(|h| h.field.equiv("Cookie"))
            .flat_map(|h| h.value.as_str().split(';'))
            .filter_map(|part| part.trim().split_once('='))
            .filter(|(name, _)| *name == INTENT_COOKIE)
            .map(|(_, value)| value);
        let state = state.as_deref().unwrap_or("");
        if !crate::operator_auth::well_formed(state)
            || !cookies
                .next()
                .is_some_and(|cookie| crate::operator_auth::same_credential(state, cookie))
            || cookies.next().is_some()
        {
            return platform_fail(403, "assertion_invalid", "sign-in intent invalid");
        }
    }
    let user_agent = header_value(request, "User-Agent").unwrap_or_default();
    // Only relay a prior session the browser actually presented. The daemon
    // verifies this opaque proof before allowing it to affect consent state.
    let prior_session = session_cookie(request, opts, Origin::Public);
    let mut proof = json!({
        "assertion": assertion,
        "user_agent": user_agent,
        "prior_session": prior_session,
    });
    if let Some(deployment) = dedicated {
        proof["dedicated_deployment"] = json!(deployment);
    }
    match client::rpc(state_dir, "board_session_open", proof) {
        Ok(opened) => {
            let token = opened["token"].as_str().unwrap_or_default();
            // The server's own session expiry rides the success body so
            // the AgenticOS edge binds its custody digest to the ACTUAL
            // session lifetime — never an approximation. The value comes
            // only from the daemon's opened row; a missing or malformed
            // expiry is an internal fault, not a sign-in with a guessed
            // or extended lifetime.
            let expires_at = opened["session"]["expires_at"].as_i64();
            let body = match expires_at {
                Some(at) if at > 0 => {
                    serde_json::to_vec(&json!({"ok": true, "expires_at": at})).unwrap_or_default()
                }
                _ => return platform_fail(500, "internal", "session expiry unavailable"),
            };
            let mut resp = Response::from_data(body).with_status_code(StatusCode(200));
            resp.add_header(Header::from_bytes("Content-Type", "application/json").unwrap());
            set_cookie(
                &mut resp,
                &format!(
                    "{PUBLIC_COOKIE}={token}; {}",
                    cookie_attrs(Origin::Public, crate::operator_auth::PUBLIC_SESSION_SECS)
                ),
            );
            no_store(resp)
        }
        Err(e) => {
            let code = e.code().unwrap_or("assertion_invalid");
            let code: &'static str = match code {
                "assertion_replayed" => "assertion_replayed",
                "assertion_expired" => "assertion_expired",
                "audience_mismatch" => "audience_mismatch",
                "issuer_mismatch" => "issuer_mismatch",
                "not_a_member" => "not_a_member",
                "role_unmapped" => "role_unmapped",
                "capability_unavailable" => "capability_unavailable",
                _ => "assertion_invalid",
            };
            platform_fail(platform_status(code), code, &e.to_string())
        }
    }
}

#[cfg(test)]
mod tests {
    /// A board session's display actor is not the policy key: the named
    /// handle is. Using `Caller::actor()` here made every project
    /// unreadable for a real board session (cad1452).
    #[test]
    fn a_board_session_maps_to_the_user_spelling_not_the_display_actor() {
        let named = Caller::Named(Named {
            actor: "Fable Chen <fable@example.com> (board)".into(),
            author: "usr_fable".into(),
            sub: "sub_fable".into(),
            operator: false,
        });
        assert_eq!(caller_spelling(&named), "users/usr_fable");
        assert_eq!(
            caller_spelling(&Caller::Operator("operator (ui)".into())),
            "operator"
        );
        assert_eq!(
            caller_spelling(&Caller::Agent("pane-3".into())),
            "agents/pane-3"
        );
    }
    use super::*;

    fn dedicated_fixture() -> ServeOpts {
        ServeOpts {
            board_public_only: true,
            public: Some(super::super::PublicBoard {
                host: "board.example.test".into(),
                issuer: "https://api.example.test".into(),
                company: "workspace".into(),
                authorize_url: "https://app.example.test/v2/board/authorize".into(),
            }),
            ..ServeOpts::default()
        }
    }

    #[test]
    fn dedicated_login_uses_portal_and_intent_cookie() {
        let opts = dedicated_fixture();
        let mut not_public_only = opts.clone();
        not_public_only.board_public_only = false;
        assert!(validate_dedicated_config(&not_public_only, "fixture-board".into()).is_err());
        assert_eq!(
            validate_dedicated_config(&opts, "fixture-board".into())
                .unwrap()
                .as_deref(),
            Some("fixture-board")
        );
        let response = platform_login(
            &opts,
            "to=https%3A%2F%2Fboard.example.test%2Fprojects",
            Some("fixture-board"),
        );
        assert_eq!(response.status_code().0, 302);
        let header = |name: &'static str| {
            response
                .headers()
                .iter()
                .find(|h| h.field.equiv(name))
                .unwrap()
                .value
                .as_str()
                .to_owned()
        };
        let location = header("Location");
        let cookie = header("Set-Cookie");
        assert!(location.starts_with(
            "https://app.example.test/v2/board/authorize?deployment=fixture-board&to="
        ));
        let state = location.split("&state=").nth(1).unwrap();
        assert_eq!(state.len(), 64);
        assert!(cookie.starts_with(&format!("{INTENT_COOKIE}={state};")));
        assert!(cookie.contains("Secure; HttpOnly; SameSite=Lax; Max-Age=300"));
        assert_eq!(
            platform_read("/__platform/callback", Some("fixture-board"))
                .status_code()
                .0,
            200
        );
        assert_eq!(
            platform_read("/__platform/callback", None).status_code().0,
            302
        );
        assert!(safe_dedicated_to("https://board.example.test/%5cevil", &opts).is_none());
    }

    #[test]
    fn dedicated_session_refuses_missing_and_mismatched_intent() {
        let opts = dedicated_fixture();
        let state_dir = tempfile::tempdir().unwrap();
        for (body, cookie) in [
            (r#"{"assertion":"x"}"#, "__Host-aos-board-intent=aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa"),
            (r#"{"assertion":"x","state":"bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb"}"#, "__Host-aos-board-intent=aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa"),
            (r#"{"assertion":"x","state":"aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa"}"#, ""),
        ] {
            let mut request: Request = tiny_http::TestRequest::new()
                .with_method(tiny_http::Method::Post)
                .with_body(body)
                .with_header(Header::from_bytes("Host", "board.example.test").unwrap())
                .with_header(Header::from_bytes("Origin", "https://board.example.test").unwrap())
                .with_header(Header::from_bytes("Content-Type", "application/json").unwrap())
                .with_header(Header::from_bytes("Cookie", cookie).unwrap())
                .into();
            let response = platform_session(&mut request, state_dir.path(), &opts, Some("fixture-board"));
            assert_eq!(response.status_code().0, 403);
            assert!(response.headers().iter().any(|h| h.field.equiv("Set-Cookie") && h.value.as_str() == CLEAR_INTENT));
        }
        let mut request: Request = tiny_http::TestRequest::new()
            .with_method(tiny_http::Method::Post)
            .with_body(r#"{"assertion":"x","state":"aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa"}"#)
            .with_header(Header::from_bytes("Host", "board.example.test").unwrap())
            .with_header(Header::from_bytes("Origin", "https://board.example.test").unwrap())
            .with_header(Header::from_bytes("Content-Type", "application/json").unwrap())
            .with_header(Header::from_bytes("Cookie", "__Host-aos-board-intent=aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa").unwrap())
            .into();
        // A matching intent reaches the existing daemon RPC; this fixture has no daemon.
        let response =
            platform_session(&mut request, state_dir.path(), &opts, Some("fixture-board"));
        assert_ne!(response.status_code().0, 403);
        assert!(response
            .headers()
            .iter()
            .any(|h| h.field.equiv("Set-Cookie") && h.value.as_str() == CLEAR_INTENT));
    }

    #[test]
    fn agent_uid_socket_never_becomes_operator_on_either_fallback_arm() {
        for fallback in [
            Attribution::NoAgent,
            Attribution::Foreign("other uid".into()),
        ] {
            let attribution = agent_uid_attribution(Some(2000), Some(2000), fallback);
            assert_eq!(attribution, Attribution::AgentUid);
            assert_eq!(
                decide(
                    Some(Held::Operator),
                    attribution.clone(),
                    ("session", "required"),
                ),
                Verdict::Stolen(crate::agent_uid::AGENT_USER.to_string())
            );
            assert!(matches!(
                decide(None, attribution, ("session", "required")),
                Verdict::Refuse("caller_identity", _)
            ));
        }
        assert_eq!(
            agent_uid_attribution(Some(3000), Some(2000), Attribution::NoAgent),
            Attribution::NoAgent,
        );
        let missing = agent_uid_attribution(None, Some(2000), Attribution::NoAgent);
        assert!(matches!(missing, Attribution::Unknown(_)));
        assert!(matches!(
            decide(Some(Held::Operator), missing, ("session", "required")),
            Verdict::Refuse("caller_identity", _)
        ));
    }

    #[test]
    fn configured_uid_guard_refuses_record_drift_and_unbound_server() {
        assert_eq!(pinned_agent_uid(None, None).unwrap(), None);
        assert_eq!(
            pinned_agent_uid(Some(2000), Some(2000)).unwrap(),
            Some(2000)
        );
        assert!(pinned_agent_uid(None, Some(2000)).is_err());
        assert!(pinned_agent_uid(Some(3000), Some(2000)).is_err());
        for host in ["0.0.0.0", "::", "localhost"] {
            let opts = ServeOpts {
                host: host.into(),
                port: 3115,
                ..ServeOpts::default()
            };
            assert!(concrete_board_server(&opts).is_err(), "{host}");
        }
        let opts = ServeOpts {
            host: "127.0.0.1".into(),
            port: 3115,
            ..ServeOpts::default()
        };
        assert_eq!(
            concrete_board_server(&opts).unwrap(),
            "127.0.0.1:3115".parse().unwrap()
        );
    }

    /// CAD-1129 / CAD-1194 acceptance (reviewer-written, cc13-sonnet-spec794).
    /// In production the board relays every write over ITS OWN daemon
    /// connection, which proves operator and carries no agent identity, so
    /// this table is the only thing that keeps an agent off the install,
    /// check, git-check, remove and restore routes. The class of every
    /// explorer route is pinned here: only the three member verbs are
    /// `AgentAllowed`; everything else is `OperatorOnly`.
    #[test]
    fn explorer_routes_are_operator_only_except_the_member_verbs() {
        for path in [
            "/api/app-installations/check",
            "/api/app-installations",
            "/api/app-installations/upload",
            "/api/app-catalog/install",
            "/api/app-catalog/git-check",
            "/api/app-favorites/default",
            "/api/app-requests/dismiss",
            "/api/app-installations/inst-1/update-check",
            "/api/app-installations/inst-1/automatic-updates",
            "/api/app-installations/inst-1/remove-preview",
            "/api/app-installations/inst-1/remove",
            "/api/app-installations/inst-1/restore",
            "/api/app-catalog/unlisted-future-route",
        ] {
            assert_eq!(
                route_class("POST", path),
                RouteClass::OperatorOnly,
                "{path} must be operator-only"
            );
        }
        for path in [
            "/api/app-catalog/request",
            "/api/app-favorites",
            "/api/app-favorites/opened",
        ] {
            assert_eq!(
                route_class("POST", path),
                RouteClass::AgentAllowed,
                "{path} is a member verb"
            );
        }
        // no explorer write may be read as a GET-class or session route.
        for path in [
            "/api/app-installations/check",
            "/api/app-catalog/install",
            "/api/app-installations/inst-1/remove",
        ] {
            for method in ["PUT", "PATCH", "DELETE"] {
                assert_eq!(
                    route_class(method, path),
                    RouteClass::OperatorOnly,
                    "{method} {path}"
                );
            }
        }
    }

    #[test]
    fn route_table_classifies_and_fails_closed() {
        let operator_only = WRITE_ROUTES
            .iter()
            .filter(|r| r.class == RouteClass::OperatorOnly)
            .count();
        assert!(operator_only >= 7, "the table lost operator-only routes");
        assert_eq!(
            route_class("POST", "/api/plans/CAD-1/approve"),
            RouteClass::OperatorOnly
        );
        // CAD-810 / CAD-821: every topic write is the operator's.
        for path in [
            "/api/topics",
            "/api/topics/topic-abc/subscribers",
            "/api/topics/topic-abc/posts",
            "/api/topics/topic-abc/requests",
        ] {
            assert_eq!(
                route_class("POST", path),
                RouteClass::OperatorOnly,
                "{path}"
            );
        }
        assert_eq!(
            route_class("POST", "/api/ideas/CAD-1/decide"),
            RouteClass::OperatorOnly
        );
        // Setup: creating an agent is the operator's, never an agent's.
        assert_eq!(route_class("POST", "/api/agents"), RouteClass::OperatorOnly);
        assert_eq!(
            route_class("POST", "/api/issues/CAD-1/answers"),
            RouteClass::OperatorOnly
        );
        assert_eq!(
            route_class("POST", "/api/issues/CAD-1/kickoff"),
            RouteClass::OperatorOnly
        );
        assert_eq!(
            route_class("POST", "/api/social-publishes/spub-1/send-now"),
            RouteClass::OperatorOnly
        );
        for path in [
            "/api/social-publish-starts",
            "/api/social-publishes/spub-1/reschedule",
        ] {
            assert_eq!(
                route_class("POST", path),
                RouteClass::OperatorOnly,
                "{path}"
            );
        }
        assert_eq!(
            route_class("POST", "/api/issues/CAD-1/comments"),
            RouteClass::AgentAllowed
        );
        assert_eq!(
            route_class("PATCH", "/api/issues/CAD-1"),
            RouteClass::AgentAllowed
        );
        assert_eq!(route_class("POST", "/api/issues"), RouteClass::AgentAllowed);
        // CAD-140: filing a report is creating an issue, same class.
        assert_eq!(
            route_class("POST", "/api/reports"),
            RouteClass::AgentAllowed
        );
        assert_eq!(route_class("POST", "/api/session"), RouteClass::Session);
        // CAD-777: the device exchange is a login credential like the link.
        assert_eq!(
            route_class("POST", "/api/session/device/code"),
            RouteClass::Session
        );
        assert_eq!(
            route_class("POST", "/api/session/device/poll"),
            RouteClass::Session
        );
        // CAD-1098: making a conversation is the operator's chat, on
        // either path; the board is never less strict than the RPC.
        for path in [
            "/api/threads/master/conversations",
            "/api/app-installations/install-1/conversations",
        ] {
            assert_eq!(
                route_class("POST", path),
                RouteClass::OperatorOnly,
                "{path}"
            );
            // Listed in one of the two declarations: the endpoint table for
            // migrated paths (CAD-1682), otherwise `WRITE_ROUTES`.
            assert!(
                WRITE_ROUTES.iter().any(|r| r.method == "POST"
                    && r.class == RouteClass::OperatorOnly
                    && matches(r.pattern, path))
                    || crate::ui::endpoints::class_of("POST", path)
                        == Some(RouteClass::OperatorOnly),
                "{path} must be listed, not left to the fail-closed default"
            );
        }
        // Unlisted writes are operator-only.
        assert_eq!(route_class("POST", "/api/launch"), RouteClass::OperatorOnly);
        assert_eq!(
            route_class("POST", "/api/epics/E-1/stage"),
            RouteClass::OperatorOnly
        );
        // An app approval is the operator's, like the plan's.
        assert_eq!(
            route_class("POST", "/api/apps/demo/studio/approve"),
            RouteClass::OperatorOnly
        );
        // The app's default team and "Add worker" are the operator's too
        // (CAD-577).
        assert_eq!(
            route_class("POST", "/api/apps/demo/studio/team"),
            RouteClass::OperatorOnly
        );
        assert_eq!(
            route_class("POST", "/api/apps/demo/studio/worker"),
            RouteClass::OperatorOnly
        );
        // CAD-577 revoke and CAD-580 wiki both sit after approve.
        assert_eq!(
            route_class("POST", "/api/apps/demo/studio/revoke"),
            RouteClass::OperatorOnly
        );
        assert_eq!(
            route_class("PUT", "/api/wiki/file"),
            RouteClass::AgentAllowed
        );
        assert_eq!(
            route_class("POST", "/api/wiki/rm"),
            RouteClass::AgentAllowed
        );
        assert_eq!(
            route_class("DELETE", "/api/issues/CAD-1"),
            RouteClass::OperatorOnly
        );
        assert_eq!(
            route_class("POST", "/api/issues//comments"),
            RouteClass::OperatorOnly
        );
    }

    /// Every row of the caller table, including the proven-proxy rows no
    /// integration test can reach.
    #[test]
    fn the_caller_table() {
        let agent = || Attribution::Agent("pane-a".into());
        let proxy = |l: &str| Attribution::Proxy(Ok(format!("{l} (tailscale)")));
        let op = || Some(Held::Operator);
        let required = ("operator_session_required", "sign in");
        let member = || {
            Some(Held::Named(Named {
                actor: "Fable <f@e.co> (board)".into(),
                author: "fable".into(),
                sub: "sub_fable".into(),
                operator: false,
            }))
        };
        // With a session.
        assert_eq!(
            decide(op(), agent(), required),
            Verdict::Stolen("pane-a".into())
        );
        assert_eq!(
            decide(op(), proxy("fable@example.com"), required),
            Verdict::Operator("fable@example.com (tailscale)".into())
        );
        assert!(matches!(
            decide(op(), Attribution::Proxy(Err("no login".into())), required),
            Verdict::Refuse("caller_identity", _)
        ));
        assert_eq!(
            decide(op(), Attribution::NoAgent, required),
            Verdict::Operator(UI_ACTOR.into())
        );
        // Another uid's live socket (sshd, tailscaled) is excused; a
        // socket that is gone (an early-closed replay) is not.
        assert_eq!(
            decide(op(), Attribution::Foreign("sshd".into()), required),
            Verdict::Operator(UI_ACTOR.into())
        );
        assert!(matches!(
            decide(op(), Attribution::Unknown("socket gone".into()), required),
            Verdict::Refuse("caller_identity", _)
        ));
        // A named public session carries its own actor (CAD-526) and is
        // subject to the same agent/attribution rules.
        assert_eq!(
            decide(member(), Attribution::NoAgent, required),
            Verdict::Named(Named {
                actor: "Fable <f@e.co> (board)".into(),
                author: "fable".into(),
                sub: "sub_fable".into(),
                operator: false,
            })
        );
        assert_eq!(
            decide(member(), agent(), required),
            Verdict::Stolen("pane-a".into())
        );
        assert!(matches!(
            decide(member(), Attribution::Unknown("x".into()), required),
            Verdict::Refuse("caller_identity", _)
        ));
        assert!(matches!(
            decide(None, Attribution::Foreign("sshd".into()), required),
            Verdict::Refuse("caller_identity", _)
        ));
        // Without one: never the operator, whatever the peer.
        assert_eq!(
            decide(None, agent(), required),
            Verdict::Agent("pane-a".into())
        );
        assert!(matches!(
            decide(None, Attribution::NoAgent, required),
            Verdict::Refuse("operator_session_required", _)
        ));
        assert!(matches!(
            decide(None, proxy("fable@example.com"), required),
            Verdict::Refuse("operator_session_required", _)
        ));
        assert!(matches!(
            decide(None, Attribution::Unknown("x".into()), required),
            Verdict::Refuse("caller_identity", _)
        ));
        // The public surface's sessionless refusal carries its own code.
        assert!(matches!(
            decide(
                None,
                Attribution::NoAgent,
                ("board_session_required", "sign in through your workspace"),
            ),
            Verdict::Refuse("board_session_required", _)
        ));
    }

    #[test]
    fn cookie_attributes() {
        let opts = ServeOpts {
            port: 3123,
            ..Default::default()
        };
        assert_eq!(
            cookie_name(&opts, Origin::Loopback),
            "cadence_operator_3123"
        );
        assert_eq!(
            cookie_name(&opts, Origin::Tailnet),
            "__Host-cadence_operator_3123"
        );
        assert_eq!(cookie_name(&opts, Origin::Public), PUBLIC_COOKIE);
        let l = cookie_attrs(Origin::Loopback, 60);
        assert!(l.contains("HttpOnly") && l.contains("SameSite=Strict") && l.contains("Path=/"));
        assert!(!l.contains("Secure") && !l.contains("Domain"));
        assert!(cookie_attrs(Origin::Tailnet, 60).contains("Secure"));
        // The contract's public-cookie set (§7): `__Host-` name, Secure,
        // Path=/, no Domain, HttpOnly, SameSite=Lax, 60-minute ceiling.
        let p = cookie_attrs(Origin::Public, 99999);
        assert!(p.contains("Secure") && p.contains("Path=/") && p.contains("HttpOnly"));
        assert!(p.contains("SameSite=Lax") && !p.contains("Domain"));
        assert!(p.contains("Max-Age=3600"), "{p}");
    }

    /// CAD-1950 acceptance.
    ///
    /// Changing a project's policy is the board owner's decision. The route is
    /// declared operator-only in the endpoint table, and the rule `admit` runs
    /// for that class refuses a signed-in `member` — while the owner's own role
    /// passes the same call, so the refusal is the member rule and not a rule
    /// that refuses everyone.
    ///
    /// Authored independently of the implementation: a separate agent was given
    /// the requirement and the production seam (`admit_operator_class`), not the
    /// diff. It was shown to bite by flipping the endpoint row's class to
    /// `AgentAllowed`, observing this test fail on the class assertion, then
    /// restoring it. That is not the merge verdict — reviews and the operator's
    /// approval still decide this PR.
    #[test]
    fn a_member_cannot_change_a_project_policy() {
        use crate::ui::endpoints;
        use std::io::Read;

        const METHOD: &str = "POST";
        const PATH: &str = "/api/projects/pay/policy";
        let what = format!("{METHOD} {PATH}");

        // 1. The table declares the route operator-only — the class whose
        //    rule the second half of this test drives.
        assert_eq!(
            endpoints::class_of(METHOD, PATH),
            Some(RouteClass::OperatorOnly),
            "{what} must be declared OperatorOnly: a member must not decide a project's policy"
        );

        // A member refusal returns before the request or the state dir are
        // read, so an empty request and any path stand in for a real one.
        let request: Request = tiny_http::TestRequest::new().into();
        let state_dir = std::path::Path::new("/nonexistent/cad-1950");
        let opts = ServeOpts::default();
        let signed_in = |operator: bool| {
            Caller::Named(Named {
                actor: "Fable Chen <fable@example.com> (board)".into(),
                author: "usr_fable".into(),
                sub: "sub_fable".into(),
                operator,
            })
        };

        // 2. A signed-in member is refused on the member-role rule.
        let refused = admit_operator_class(&request, state_dir, &opts, &signed_in(false), &what)
            .expect_err("a member must not be admitted to an operator-only route");
        assert_eq!(
            refused.status_code().0,
            403,
            "{what} must refuse a member with 403"
        );
        let mut body = String::new();
        refused
            .into_reader()
            .read_to_string(&mut body)
            .expect("the refusal carries a readable body");
        let refusal: Value = serde_json::from_str(&body).expect("the refusal is JSON");
        assert_eq!(
            refusal["check"], "member_role",
            "{what} must refuse a member on the member-role rule, got {body}"
        );

        // 3. Control: the owner's role passes the same call.
        match admit_operator_class(&request, state_dir, &opts, &signed_in(true), &what) {
            Ok(()) => {}
            Err(refusal) => panic!(
                "{what} must admit the board owner's role, refused {}",
                refusal.status_code().0
            ),
        }
    }

    /// CAD-2092 independent HTTP peer acceptance. Authored from the ticket, not
    /// the implementation (AGENTS.md "Gates and security work"): the HTTP peer
    /// must be at least as strict as the daemon RPCs (`agent_skills_set` and
    /// `agent_tools_set`). Both routes are explicitly declared `OperatorOnly`
    /// alongside `/api/agents/*/instructions`, refuse an agent caller and a
    /// non-operator member at `admit_operator_class`, admit the owner positive
    /// control, and reject extra/malformed body fields before relaying to the
    /// daemon.
    #[test]
    fn agent_skills_and_tools_routes_are_operator_only_and_reject_extra_fields() {
        use std::io::Read;

        let read_json = |resp: HttpResp| -> (u16, Value) {
            let status = resp.status_code().0;
            let mut body = String::new();
            resp.into_reader()
                .read_to_string(&mut body)
                .expect("HTTP response carries a readable body");
            let parsed: Value = serde_json::from_str(&body)
                .unwrap_or_else(|e| panic!("expected JSON response, got {body:?}: {e}"));
            (status, parsed)
        };

        let request: Request = tiny_http::TestRequest::new().into();
        let state_dir = std::path::Path::new("/nonexistent/cad-2092");
        let opts = ServeOpts::default();
        let signed_in = |operator: bool| {
            Caller::Named(Named {
                actor: "Fable Chen <fable@example.com> (board)".into(),
                author: "usr_fable".into(),
                sub: "sub_fable".into(),
                operator,
            })
        };

        // 1. Explicit OperatorOnly classification matching `/instructions`, and
        //    admission refuses agent and non-operator member callers while
        //    admitting the owner positive control.
        for path in [
            "/api/agents/worker/instructions",
            "/api/agents/worker/skills",
            "/api/agents/worker/tools",
        ] {
            assert_eq!(
                route_class("POST", path),
                RouteClass::OperatorOnly,
                "POST {path} must be OperatorOnly"
            );
            assert!(
                WRITE_ROUTES.iter().any(|r| r.method == "POST"
                    && r.class == RouteClass::OperatorOnly
                    && matches(r.pattern, path)),
                "POST {path} must be explicitly listed in WRITE_ROUTES as OperatorOnly"
            );
            for method in ["PUT", "PATCH", "DELETE"] {
                assert_eq!(
                    route_class(method, path),
                    RouteClass::OperatorOnly,
                    "{method} {path} must stay OperatorOnly"
                );
            }

            let what = format!("POST {path}");

            let agent_refused = admit_operator_class(
                &request,
                state_dir,
                &opts,
                &Caller::Agent("worker".into()),
                &what,
            )
            .expect_err("an agent caller must be refused on operator-only agent config routes");
            let (status, body) = read_json(agent_refused);
            assert_eq!(status, 403, "{what} must refuse an agent caller with 403");
            assert_eq!(
                body["check"], "operator_only",
                "{what} must refuse an agent caller on operator_only, got {body}"
            );

            let member_refused =
                admit_operator_class(&request, state_dir, &opts, &signed_in(false), &what)
                    .expect_err("a non-operator member must be refused on agent config routes");
            let (status, body) = read_json(member_refused);
            assert_eq!(status, 403, "{what} must refuse a member caller with 403");
            assert_eq!(
                body["check"], "member_role",
                "{what} must refuse a member caller on member_role, got {body}"
            );

            // Positive control: the board owner passes the same gate.
            match admit_operator_class(&request, state_dir, &opts, &signed_in(true), &what) {
                Ok(()) => {}
                Err(refusal) => panic!(
                    "{what} must admit the board owner's role, refused {}",
                    refusal.status_code().0
                ),
            }
        }

        // 2. Route matching and strict body rejection before the daemon relay:
        //    unknown/forged extra fields and non-string/missing arrays return
        //    400 directly from `agent_action`.
        assert_eq!(
            crate::ui::home::agent_action_route("/api/agents/worker/skills"),
            Some(("worker", "skills"))
        );
        assert_eq!(
            crate::ui::home::agent_action_route("/api/agents/worker/tools"),
            Some(("worker", "tools"))
        );

        let post_action = |path: &'static str, verb: &str, raw: &'static str| -> (u16, Value) {
            let mut req: Request = tiny_http::TestRequest::new()
                .with_method(tiny_http::Method::Post)
                .with_path(path)
                .with_body(raw)
                .into();
            read_json(crate::ui::home::agent_action(
                &mut req, state_dir, "worker", verb,
            ))
        };

        for (raw, expected_fragment) in [
            (r#"{"skills":["cadence"],"by":"operator"}"#, "by"),
            (r#"{"skills":["cadence"],"extra":true}"#, "extra"),
            (r#"{}"#, "skills"),
            (r#"{"skills":["cadence",42]}"#, "strings"),
        ] {
            let (status, body) = post_action("/api/agents/worker/skills", "skills", raw);
            assert_eq!(
                status, 400,
                "skills body {raw} must be rejected with 400, got {status} {body}"
            );
            let err = body["error"].as_str().unwrap_or_default();
            assert!(
                err.contains(expected_fragment),
                "skills error for {raw} should mention {expected_fragment:?}, got {err:?}"
            );
        }

        for (raw, expected_fragment) in [
            (r#"{"disabled_tools":["bash"],"actor":"operator"}"#, "actor"),
            (r#"{"disabled_tools":["bash"],"extra":1}"#, "extra"),
            (r#"{}"#, "tools"),
            (r#"{"disabled_tools":["bash",1]}"#, "strings"),
        ] {
            let (status, body) = post_action("/api/agents/worker/tools", "tools", raw);
            assert_eq!(
                status, 400,
                "tools body {raw} must be rejected with 400, got {status} {body}"
            );
            let err = body["error"].as_str().unwrap_or_default();
            assert!(
                err.contains(expected_fragment),
                "tools error for {raw} should mention {expected_fragment:?}, got {err:?}"
            );
        }
    }

    #[test]
    fn lane_snapshot_undo_route_is_operator_only_and_refuses_agents_and_members() {
        use std::io::Read;

        let read_json = |resp: HttpResp| -> (u16, Value) {
            let status = resp.status_code().0;
            let mut body = String::new();
            resp.into_reader()
                .read_to_string(&mut body)
                .expect("HTTP response carries a readable body");
            let parsed: Value = serde_json::from_str(&body)
                .unwrap_or_else(|e| panic!("expected JSON response, got {body:?}: {e}"));
            (status, parsed)
        };

        let path = "/api/issues/CAD-1/lane/snapshot-undo";
        assert_eq!(route_class("POST", path), RouteClass::OperatorOnly);
        assert!(WRITE_ROUTES.iter().any(|r| r.method == "POST"
            && r.class == RouteClass::OperatorOnly
            && matches(r.pattern, path)));
        assert_eq!(
            crate::ui::lane::write_target("CAD-1/lane/snapshot-undo"),
            Some(("CAD-1", "snapshot-undo"))
        );

        let request: Request = tiny_http::TestRequest::new().into();
        let state_dir = std::path::Path::new("/nonexistent/cad-3086");
        let opts = ServeOpts::default();
        let what = format!("POST {path}");

        let agent_refused = admit_operator_class(
            &request,
            state_dir,
            &opts,
            &Caller::Agent("worker".into()),
            &what,
        )
        .expect_err("agent caller must be refused on lane snapshot-undo");
        let (status, body) = read_json(agent_refused);
        assert_eq!(status, 403);
        assert_eq!(body["check"], "operator_only");

        let non_operator = Caller::Named(Named {
            actor: "Fable Chen <fable@example.com> (board)".into(),
            author: "usr_fable".into(),
            sub: "sub_fable".into(),
            operator: false,
        });
        let member_refused = admit_operator_class(&request, state_dir, &opts, &non_operator, &what)
            .expect_err("non-operator member must be refused on lane snapshot-undo");
        let (status, body) = read_json(member_refused);
        assert_eq!(status, 403);
        assert_eq!(body["check"], "member_role");

        let operator = Caller::Named(Named {
            actor: "Fable Chen <fable@example.com> (board)".into(),
            author: "usr_fable".into(),
            sub: "sub_fable".into(),
            operator: true,
        });
        if let Err(refusal) = admit_operator_class(&request, state_dir, &opts, &operator, &what) {
            panic!(
                "board operator must pass admission, refused {}",
                refusal.status_code().0
            );
        }
    }
}
