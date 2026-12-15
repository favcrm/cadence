use serde::Deserialize;
use serde_json::{json, Value};
use tiny_http::{Header, Request, Response, StatusCode};

use super::super::{
    coded_response, guard_fail, header_value, parse_json, read_body, write_guard, DeviceLogin,
    DevicePending, HttpResp, ServeOpts,
};
use super::admission::{
    cookie_name, entry_cookie_name, entry_session_cookie, request_origin, require_own_origin,
    session_cookie, session_key, ReqOrigin,
};
use super::attribution::{attribute, device_config, Attribution};
use crate::client;
use crate::operator_auth::Origin;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct SessionReq {
    nonce: String,
}

pub(super) fn set_cookie(resp: &mut HttpResp, value: &str) {
    if let Ok(h) = Header::from_bytes("Set-Cookie", value.as_bytes()) {
        resp.add_header(h);
    }
}

pub(super) fn no_store(mut resp: HttpResp) -> HttpResp {
    resp.add_header(Header::from_bytes("Cache-Control", "no-store").unwrap());
    resp
}

pub(crate) fn cookie_attrs(origin: Origin, max_age: i64) -> String {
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
pub(super) fn require_entry_origin(
    request: &Request,
    entry: &super::super::credential_entry::EntryOrigin,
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
pub(crate) fn credential_entry_session_proof(request: &Request, opts: &ServeOpts) -> Option<Value> {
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
pub(crate) fn open(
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
pub(crate) fn logout(request: &Request, state_dir: &std::path::Path, opts: &ServeOpts) -> HttpResp {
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
    super::super::err_response(404, "no such write route")
}

/// The device sign-in surface for this request: a board origin (loopback/
/// tailnet) with its normal session scope, or the pinned credential-entry
/// origin with the distinct entry scope the daemon will persist.
fn device_origin(
    request: &Request,
    opts: &ServeOpts,
) -> std::result::Result<(Origin, Option<super::super::credential_entry::EntryOrigin>), HttpResp> {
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
pub(crate) fn device_code(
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
        if pending.len() >= super::super::DEVICE_PENDING_CAP {
            return super::super::err_response(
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
        if pending.len() >= super::super::DEVICE_PENDING_CAP {
            return super::super::err_response(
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
    super::super::json_response(json!({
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
pub(crate) fn device_poll(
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
                return super::super::json_response(json!({"status": "expired"}));
            }
        }
    };
    let user_agent = header_value(request, "User-Agent").unwrap_or_default();
    match crate::device_login::poll_token(&*login.transport, &config, &code) {
        Ok(crate::device_login::Poll::Pending) => {
            repend(login, req.pending_id, code, expires_at);
            super::super::json_response(json!({"status": "pending"}))
        }
        Ok(crate::device_login::Poll::SlowDown) => {
            repend(login, req.pending_id, code, expires_at);
            super::super::json_response(json!({"status": "slow_down"}))
        }
        Ok(crate::device_login::Poll::Denied) => {
            super::super::json_response(json!({"status": "denied"}))
        }
        Ok(crate::device_login::Poll::Gone) => {
            super::super::json_response(json!({"status": "expired"}))
        }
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
            super::super::json_response(json!({"status": "expired"}))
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
