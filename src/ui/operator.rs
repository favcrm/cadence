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
mod attribution;
mod platform;
mod routes;
mod session_http;

pub(crate) use super::board_host;
pub(crate) use super::public_scheme;
#[cfg(test)]
#[allow(unused_imports)]
pub(crate) use super::PUBLIC_COOKIE;
#[cfg(test)]
#[allow(unused_imports)]
pub(super) use admission::admit_operator_class;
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
pub(super) use attribution::{
    active_agent_uid, board_caller, concrete_board_server, decide, meta, Attribution, Held,
    MetaSession, Verdict, BOARD_SESSION_REQUIRED, SESSION_REQUIRED,
};
#[cfg(test)]
#[allow(unused_imports)]
pub(super) use attribution::{agent_uid_attribution, pinned_agent_uid};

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
pub(super) use routes::{matches, route};
#[allow(unused_imports)]
pub use routes::{route_class, RouteClass, WriteRoute, WRITE_ROUTES};

#[cfg(test)]
#[allow(unused_imports)]
pub(super) use session_http::cookie_attrs;
#[allow(unused_imports)]
pub(super) use session_http::{
    credential_entry_session_proof, device_code, device_poll, logout, open,
};

#[cfg(test)]
#[allow(unused_imports)]
pub(super) use admission::cookie_name;

#[cfg(test)]
#[allow(unused_imports)]
use super::{HttpResp, ServeOpts, UI_ACTOR};
#[cfg(test)]
#[allow(unused_imports)]
use crate::operator_auth::Origin;
#[cfg(test)]
#[allow(unused_imports)]
use serde_json::Value;
#[cfg(test)]
#[allow(unused_imports)]
use tiny_http::{Header, Request};

#[cfg(test)]
mod tests;
