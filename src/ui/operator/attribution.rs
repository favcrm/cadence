use serde_json::{json, Value};
use tiny_http::Request;

use super::super::{
    agent_roots, coded_response, guard_fail, header_value, proxied_actor, HttpResp, ServeOpts,
    UI_ACTOR,
};
use super::admission::{
    check_entry_session, check_session, entry_session_cookie, request_origin, require_own_origin,
    session_cookie, session_key, Caller, Named, ReqOrigin, ENTRY_SESSION_REQUIRED,
};
use super::session_http::require_entry_origin;
use crate::client;
use crate::operator_auth::Origin;

/// How the board's peer attribution came out.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Attribution {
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
pub(crate) enum Verdict {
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
pub(crate) enum Held {
    Operator,
    Named(Named),
}

pub(crate) const SESSION_REQUIRED: &str =
    "board writes need the operator's session — this request \
     carries none (a caller tied to no agent, or any relay, is never the operator by default). \
     Sign in with `cadence ui login` from the operator's own shell";

/// The same refusal on the public surface: sign-in is the platform's.
pub(crate) const BOARD_SESSION_REQUIRED: &str =
    "board writes need a board session — this request carries none. \
     Sign in through your company's AgenticOS workspace";

/// The board's one caller rule (module table), pure so every row is
/// unit-tested — the proven-proxy rows included, which no integration
/// test can reach (a test cannot own a socket as tailscaled's uid).
///
/// `required` is the refusal a sessionless non-agent caller gets —
/// `board_session_required` on the public host, `operator_session_required`
/// elsewhere.
pub(crate) fn decide(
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

pub(crate) fn agent_uid_attribution(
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

pub(crate) fn pinned_agent_uid(
    configured: Option<u32>,
    active: Option<u32>,
) -> Result<Option<u32>, String> {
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
pub(crate) fn concrete_board_server(opts: &ServeOpts) -> Result<std::net::SocketAddr, String> {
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

pub(crate) fn active_agent_uid(state_dir: &std::path::Path) -> Result<Option<u32>, String> {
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
pub(super) fn attribute(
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
pub(super) fn held_of(origin: Origin, session: &Value) -> Option<Held> {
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
pub(crate) fn board_caller(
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
pub(super) fn device_config(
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
pub(crate) struct MetaSession {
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
pub(crate) fn meta(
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
