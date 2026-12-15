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

pub(crate) const fn route(
    method: &'static str,
    pattern: &'static str,
    class: RouteClass,
) -> WriteRoute {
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

pub(crate) fn matches(pattern: &str, path: &str) -> bool {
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
    if let Some(class) = super::super::endpoints::class_of(method, path) {
        return class;
    }
    WRITE_ROUTES
        .iter()
        .find(|r| r.method == method && matches(r.pattern, path))
        .map(|r| r.class)
        .unwrap_or(RouteClass::OperatorOnly)
}
