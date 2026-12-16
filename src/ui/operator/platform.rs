use serde::Deserialize;
use serde_json::json;
use tiny_http::{Header, Request, Response, StatusCode};

use super::super::{
    header_value, parse_json, pct_decode, public_scheme, read_body, HttpResp, ServeOpts,
    PUBLIC_COOKIE,
};
use super::admission::session_cookie;
use super::session_http::{cookie_attrs, no_store, set_cookie};
use crate::client;
use crate::error::{Error, Result as CadenceResult};
use crate::operator_auth::Origin;

pub(crate) const INTENT_COOKIE: &str = "__Host-aos-board-intent";
pub(crate) const CLEAR_INTENT: &str =
    "__Host-aos-board-intent=; Path=/; Secure; HttpOnly; SameSite=Lax; Max-Age=0";

/// Resolve the dedicated mode once, before the server starts accepting requests.
pub(crate) fn dedicated_config(opts: &ServeOpts) -> CadenceResult<Option<String>> {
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

pub(crate) fn validate_dedicated_config(
    opts: &ServeOpts,
    value: String,
) -> CadenceResult<Option<String>> {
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

pub(crate) fn safe_dedicated_to(raw: &str, opts: &ServeOpts) -> Option<String> {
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
pub(crate) fn platform_login(opts: &ServeOpts, query: &str, dedicated: Option<&str>) -> HttpResp {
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
pub(crate) fn platform_read(path: &str, dedicated: Option<&str>) -> HttpResp {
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
pub(crate) fn platform_unknown() -> HttpResp {
    platform_fail(404, "not_found", "Unknown route.")
}

/// A read on the public host without a live board session (contract
/// §9): a browser navigation bounces `302` to authorize with the
/// current URL as `to`; an API/fetch read gets `401` —
/// `board_session_required` — so no SPA request is mistaken for a
/// navigation.
pub(crate) fn session_bounce(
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
pub(crate) fn platform_session(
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
