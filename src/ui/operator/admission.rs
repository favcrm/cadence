use serde_json::{json, Value};
use tiny_http::Request;

use super::super::coded_response;
use super::super::{
    board_host, guard_fail, header_value, public_scheme, tailnet_proxy, write_guard, HttpResp,
    ServeOpts, PUBLIC_COOKIE,
};
use super::attribution::{attribute, board_caller, held_of, Attribution, Held};
use super::routes::{route_class, RouteClass};
use crate::client;
use crate::operator_auth::Origin;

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
pub(crate) fn admit(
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
pub(crate) fn admit_operator_class(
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
            if super::super::credential_entry::public_scoped_owner_route(request, opts) =>
        {
            Ok(())
        }
        Caller::Operator(_) => {
            super::super::home::prove_operator_peer(request, state_dir, opts, what, None)
        }
    }
}

/// Operator-only read of `/api/master/permissions`. The board relays
/// the list over its own daemon connection, so the HTTP peer must be
/// the operator — the same caller check as an OperatorOnly write,
/// without the write content-type guard (a same-origin GET does not
/// send one).
pub(crate) fn admit_operator_read(
    request: &Request,
    state_dir: &std::path::Path,
    opts: &ServeOpts,
) -> Result<(), HttpResp> {
    admit_operator_read_caller(request, state_dir, opts).map(|_| ())
}

/// [`admit_operator_read`], answering the admitted caller so a handler can
/// narrow it further (CAD-1218: the approval state read is for
/// `Caller::Operator` only).
pub(crate) fn admit_operator_read_caller(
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
            if super::super::credential_entry::public_scoped_owner_route(request, opts) =>
        {
            Ok(caller)
        }
        Caller::Operator(_) => {
            super::super::home::prove_operator_peer(request, state_dir, opts, &what, None)?;
            Ok(caller)
        }
    }
}

/// CAD-1537: a read of an installed app's own screen — its installation
/// receipt and contexts. Admits the operator (with peer proof, as
/// [`admit_operator_read`]) or a named member; never an agent.
pub(crate) fn admit_screen_read(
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
            super::super::home::prove_operator_peer(request, state_dir, opts, what, None)?;
            Ok(caller)
        }
    }
}

/// A public session's user as a board caller (CAD-526): what a verified
/// assertion proved, kept to the attribution fields a write needs.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Named {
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
pub(crate) struct PublicProof(String);

impl PublicProof {
    pub(crate) fn token(&self) -> &str {
        &self.0
    }
}

impl std::fmt::Debug for PublicProof {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("PublicProof(<redacted>)")
    }
}

/// How a board write's public origin relates to its session proof.
pub(crate) enum PublicRelay {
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
pub(crate) fn relay_owner_proof(
    params: &mut Value,
    relay: PublicRelay,
) -> Result<(), super::super::HttpResp> {
    match relay {
        PublicRelay::NotPublic => Ok(()),
        PublicRelay::Proven(proof) => {
            params["public_session"] = Value::String(proof.token().to_string());
            Ok(())
        }
        PublicRelay::Missing => Err(super::super::err_response(
            401,
            "board session required for this write",
        )),
    }
}

/// The origin of a board write and, on the public host, its session
/// bearer re-read from the cookie. The board decides origin from the
/// Host it was reached on (`request_origin`), never from a request
/// field. The daemon re-checks the bearer against its own row.
pub(crate) fn public_relay(request: &Request, opts: &ServeOpts) -> PublicRelay {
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
pub(crate) struct LocalOperatorProof {
    pub token: String,
    pub key: String,
    pub origin: String,
}

pub(crate) fn local_operator_proof(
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
pub(crate) enum Caller {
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
    pub(crate) fn actor(&self) -> &str {
        match self {
            Caller::Operator(actor) => actor,
            Caller::Named(named) => &named.actor,
            Caller::Agent(alias) => alias,
        }
    }

    pub(crate) fn author(&self) -> &str {
        match self {
            Caller::Operator(_) => "operator",
            Caller::Named(named) => &named.author,
            Caller::Agent(alias) => alias,
        }
    }
}

// This board's own loopback name: `cadence-<port>.localhost:<port>`.
// Browsers resolve every `*.localhost` name to loopback (RFC 6761) and
// scope cookies by host, not port — so a session cookie set on this
// name is never sent to another board, an agent's dev server or any
// other service on `127.0.0.1`/`localhost`/`cadence.localhost`, whatever
// its port. Loopback sessions are opened and honoured on this Host only.

/// Where a request came from, for session binding. `Entry` is the
/// deployment-pinned credential-entry origin: a distinct browser origin and
/// a distinct, daemon-issued entry session scope — never the loopback
/// operator session and never inferred from a `Host` value alone.
#[derive(Clone, Debug)]
pub(super) enum ReqOrigin {
    Known(Origin),
    Entry(super::super::credential_entry::EntryOrigin),
    /// No session can be used or opened on this request: the Host is not
    /// this board's own name, or names the tailnet without the proof.
    NoSession(String),
}

pub(super) fn request_origin(request: &Request, opts: &ServeOpts) -> ReqOrigin {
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
            if let Some(entry) = super::super::credential_entry::EntryOrigin::from_opts(opts) {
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
/// The unprefixed spelling the platform worker accepts inbound as a
/// local-dev allowance — the board reads it too; it always mints the
/// `__Host-` name.
const PUBLIC_COOKIE_INSECURE: &str = "aos-board-session";

/// The session cookie's name on this board. The port keeps two boards
/// on one host from clobbering each other's cookie (cookies ignore
/// ports); `__Host-` on the https origins (tailnet, and the public
/// board host — CAD-526) makes the browser enforce `Secure`, `Path=/`
/// and no `Domain`.
pub(crate) fn cookie_name(opts: &ServeOpts, origin: Origin) -> String {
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
pub(crate) fn board_origin(opts: &ServeOpts) -> String {
    if let Some(public) = &opts.public {
        format!("{}://{}", public_scheme(&public.host), public.host)
    } else if let Some((dns, port)) = &opts.tailnet {
        super::super::tailnet_url(dns, *port)
    } else {
        format!("http://{}", board_host(opts.port))
    }
}

/// Is `origin` a configured ordinary board Origin (never the entry origin)?
/// The auth-only POST's single cross-origin exception admits exactly this
/// set; the nonce/human Continue is still the authority.
pub(crate) fn is_board_origin(opts: &ServeOpts, origin: &str) -> bool {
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
    if let Some(entry) = super::super::credential_entry::EntryOrigin::from_opts(opts) {
        if origin == entry.origin().to_ascii_lowercase() {
            return false;
        }
    }
    super::super::write_path::origin_allowed(
        &origin,
        opts.port,
        &opts.allow_hosts,
        &opts.allow_origins,
    )
}

/// The browser peer of the auth-only POST must not be tied to an agent or
/// be unattributable. A proxy/foreign socket or an unowned local browser is
/// fine; the nonce and the daemon's positive UI-peer proof are the
/// authority. No session is consulted here.
pub(crate) fn authenticate_peer(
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
pub(crate) fn entry_cookie_name(opts: &ServeOpts) -> String {
    format!("__Host-cadence_entry_{}", opts.port)
}

pub(super) fn entry_session_cookie(request: &Request, opts: &ServeOpts) -> Option<String> {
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
pub(crate) fn request_origin_kind(request: &Request, opts: &ServeOpts) -> Option<Origin> {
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
pub(crate) fn chat_upload_session_proof(request: &Request, opts: &ServeOpts) -> Option<Value> {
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
pub(super) fn session_cookie(
    request: &Request,
    opts: &ServeOpts,
    origin: Origin,
) -> Option<String> {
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

// The scheme a public board host speaks (contract §1): `*.localhost`
// is a trustworthy context where plain http applies; every real board
// host is https — `cadencecloud.app` sits on an HSTS-preloaded TLD.

/// A cookie-bearing write must say where it comes from, and it must be
/// here: `Origin` present and equal to this request's scheme + Host.
pub(super) fn require_own_origin(request: &Request, origin: Origin) -> Result<(), HttpResp> {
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
pub(crate) const SESSION_HEADER: &str = "X-Cadence-Session";

/// The page's session key, `""` when the request carries none.
pub(super) fn session_key(request: &Request) -> String {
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
pub(super) fn check_session(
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
pub(super) fn check_entry_session(
    state_dir: &std::path::Path,
    token: &str,
    key: &str,
    entry: &super::super::credential_entry::EntryOrigin,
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
pub(crate) const ENTRY_SESSION_REQUIRED: &str =
    "The credential form needs the signed-in operator's session on this trusted entry \
     origin — sign in on that origin (device sign-in), then reopen the entry link";

/// The live public session this request's `__Host-` cookie names — the
/// read gate for the board's public surface (CAD-526): on that host a
/// request either carries a valid session or gets bounced to the
/// platform sign-in. `Err` is a daemon failure the caller must answer.
pub(crate) fn public_session(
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
    Entry(super::super::credential_entry::EntryOrigin),
}

pub(crate) struct ReadAdmission {
    proof: Option<(String, String, SessionScope)>,
    checked_at: std::time::Instant,
    held: Option<Held>,
}

/// Reader proof sent only over the board-to-daemon connection.
pub(crate) enum ReadRelayProof {
    Operator,
    Public(String),
    Cli(String),
    Anonymous,
}

impl ReadRelayProof {
    pub(crate) fn attach(&self, params: &mut Value) {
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
pub(crate) fn read_actor(
    _admission: &ReadAdmission,
    request: &Request,
    state_dir: &std::path::Path,
    opts: &ServeOpts,
) -> Result<String, HttpResp> {
    board_caller(request, state_dir, opts, false, None).map(|caller| policy_caller(&caller))
}

/// A project policy must use the verified subject, not a lossy display handle.
pub(crate) fn policy_caller(caller: &Caller) -> String {
    match caller {
        Caller::Named(named) if !named.operator => {
            crate::project_policy::policy_user_actor(&named.sub)
        }
        _ => caller_spelling(caller),
    }
}

/// The project-policy spelling for a resolved board caller.
pub(crate) fn caller_spelling(caller: &Caller) -> String {
    match caller {
        Caller::Operator(_) => "operator".to_string(),
        Caller::Named(named) if named.operator => "operator".to_string(),
        Caller::Named(named) => format!("users/{}", named.author),
        Caller::Agent(alias) => format!("agents/{alias}"),
    }
}

impl ReadAdmission {
    pub(crate) fn relay_proof(&self) -> ReadRelayProof {
        match &self.proof {
            Some((token, _, SessionScope::Origin(Origin::Public))) => {
                ReadRelayProof::Public(token.clone())
            }
            Some(_) => ReadRelayProof::Operator,
            None => ReadRelayProof::Anonymous,
        }
    }

    pub(crate) const RECHECK: std::time::Duration = std::time::Duration::from_secs(5);

    pub(crate) fn wait_timeout(&self) -> std::time::Duration {
        if self.proof.is_none() {
            Self::RECHECK
        } else {
            Self::RECHECK.saturating_sub(self.checked_at.elapsed())
        }
    }

    /// Revalidate a stream's session and the identity/role it admitted.
    /// Bytes already handed to the blocking writer are not retractable.
    pub(crate) fn still_live(&mut self, state_dir: &std::path::Path) -> bool {
        self.revalidate(state_dir, false)
    }

    /// Check again immediately before forwarding a data frame.
    pub(crate) fn still_live_before_frame(&mut self, state_dir: &std::path::Path) -> bool {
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
pub(crate) fn anonymous_reads_on(opts: &ServeOpts, origin: Option<Origin>) -> bool {
    opts.allow_anonymous_reads
        && !opts.board_public_only
        && opts.public.is_none()
        && origin == Some(Origin::Loopback)
}

pub(crate) fn admit_read(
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
