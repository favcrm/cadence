use std::path::Path;

use serde_json::{json, Value};
use tiny_http::{Header, Response, StatusCode};

use crate::issue::context;
use crate::ui::operator;

// ---------- server ----------

/// The Host allowlist: the gateway vhost (with or without its port —
/// browsers send `:18000`, a hand-set header may not) plus the bind
/// address forms.
pub(crate) fn host_allowed(host: &str, port: u16, extra: &[String]) -> bool {
    let host = host.trim().to_ascii_lowercase();
    host == "cadence.localhost"
        || host == "cadence.localhost:18000"
        || host == operator::board_host(port)
        || host == format!("127.0.0.1:{port}")
        || host == format!("localhost:{port}")
        || host == format!("[::1]:{port}")
        || extra.iter().any(|h| h.eq_ignore_ascii_case(&host))
}

pub(crate) fn json_response(value: Value) -> Response<std::io::Cursor<Vec<u8>>> {
    let body = serde_json::to_vec_pretty(&value).unwrap_or_default();
    use sha2::{Digest, Sha256};
    let etag = format!("\"{:x}\"", Sha256::digest(&body));
    let mut resp = Response::from_data(body).with_status_code(StatusCode(200));
    resp.add_header(Header::from_bytes("ETag", etag).unwrap());
    resp.add_header(Header::from_bytes("Cache-Control", "private, no-cache").unwrap());
    resp.add_header(Header::from_bytes("Vary", "Cookie, X-Cadence-Session").unwrap());
    resp.add_header(Header::from_bytes("Content-Type", "application/json").unwrap());
    resp
}

pub(crate) fn err_response(code: u16, message: &str) -> Response<std::io::Cursor<Vec<u8>>> {
    let body = serde_json::to_vec_pretty(&json!({"error": message})).unwrap_or_default();
    let mut resp = Response::from_data(body).with_status_code(StatusCode(code));
    resp.add_header(Header::from_bytes("Content-Type", "application/json").unwrap());
    resp
}

/// Defence in depth on an unauthenticated loopback origin that renders
/// agent-written Markdown. Social source previews use only these reviewed
/// image CDNs; the client checks the same host families before rendering.
pub(crate) const CSP: &str = "default-src 'self'; img-src 'self' data: https://cdninstagram.com https://*.cdninstagram.com https://fbcdn.net https://*.fbcdn.net; frame-src 'self' blob:; media-src 'self' blob:; font-src 'self' data:; style-src 'self' 'unsafe-inline'; base-uri 'none'; frame-ancestors 'none'";

/// Every response gets nosniff + no-referrer; HTML additionally gets
/// the CSP. Returns whether the response is HTML.
///
/// CAD-1006: a response that already carries a `Content-Security-Policy`
/// header keeps it — `send` must not append the board's own CSP onto the
/// private screen frame, which carries its own nonce-pinned policy. This
/// never removes or weakens the board CSP on any other response; it only
/// refrains from stacking a second, contradictory policy on a response
/// that deliberately set one.
pub(crate) fn add_security_headers(resp: &mut Response<std::io::Cursor<Vec<u8>>>) -> bool {
    let is_html = resp
        .headers()
        .iter()
        .any(|h| h.field.equiv("Content-Type") && h.value.as_str().starts_with("text/html"));
    let has_csp = resp
        .headers()
        .iter()
        .any(|h| h.field.equiv("Content-Security-Policy"));
    resp.add_header(Header::from_bytes("X-Content-Type-Options", "nosniff").unwrap());
    resp.add_header(Header::from_bytes("Referrer-Policy", "no-referrer").unwrap());
    if is_html && !has_csp {
        resp.add_header(Header::from_bytes("Content-Security-Policy", CSP).unwrap());
    }
    is_html
}

/// Percent-decode a URL path/query component (UTF-8, `+` untouched in
/// path context). Returns None on malformed input.
pub(crate) fn pct_decode(raw: &str) -> Option<String> {
    let bytes = raw.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        match bytes[i] {
            b'%' => {
                let hex = bytes.get(i + 1..i + 3)?;
                let v = u8::from_str_radix(std::str::from_utf8(hex).ok()?, 16).ok()?;
                out.push(v);
                i += 3;
            }
            b => {
                out.push(b);
                i += 1;
            }
        }
    }
    String::from_utf8(out).ok()
}

pub(crate) fn context_query(
    raw_query: &str,
) -> std::result::Result<(Option<String>, Option<String>), &'static str> {
    let mut role = None;
    let mut expected_revision = None;
    for raw_pair in raw_query.split('&').filter(|pair| !pair.is_empty()) {
        let (raw_key, raw_value) = raw_pair
            .split_once('=')
            .ok_or("context query values must use key=value")?;
        let key = pct_decode(raw_key).ok_or("malformed context query")?;
        let value = pct_decode(raw_value).ok_or("malformed context query")?;
        match key.as_str() {
            "role" if role.is_none() => role = Some(context::canonical_role(&value).to_string()),
            "expected_revision" if expected_revision.is_none() => expected_revision = Some(value),
            "role" | "expected_revision" => return Err("duplicate context query key"),
            _ => return Err("unknown context query key"),
        }
    }
    if let Some(value) = role.as_deref() {
        if !context::valid_role(value) {
            return Err("bad context role");
        }
    }
    if let Some(value) = expected_revision.as_deref() {
        if !context::valid_revision(value) {
            return Err("bad expected revision");
        }
    }
    Ok((role, expected_revision))
}

pub(crate) fn content_type(path: &str) -> &'static str {
    match path.rsplit('.').next().unwrap_or_default() {
        "html" => "text/html; charset=utf-8",
        "js" => "text/javascript; charset=utf-8",
        "css" => "text/css; charset=utf-8",
        "svg" => "image/svg+xml",
        "png" => "image/png",
        "woff2" => "font/woff2",
        "json" => "application/json",
        "map" => "application/json",
        _ => "application/octet-stream",
    }
}

/// Static payload: `dist` dir first (dev / `--features ui` absent),
/// then the embedded build when compiled in.
pub(crate) fn static_file(dist: Option<&Path>, path: &str) -> Option<(String, Vec<u8>)> {
    if let Some(dist) = dist {
        let rel = path.trim_start_matches('/');
        if rel.is_empty()
            || rel
                .split('/')
                .any(|s| s.is_empty() || s == "." || s == "..")
        {
            return None;
        }
        let base = dist.canonicalize().ok()?;
        let file = base.join(rel).canonicalize().ok()?;
        if !file.starts_with(&base) || !file.is_file() {
            return None;
        }
        return std::fs::read(&file).ok().map(|b| (path.to_string(), b));
    }
    #[cfg(feature = "ui")]
    {
        let bytes: Option<&[u8]> = match path {
            "/" | "/index.html" => Some(super::embedded::INDEX.as_bytes()),
            "/assets/index.js" => Some(super::embedded::JS.as_bytes()),
            "/assets/index.css" => Some(super::embedded::CSS.as_bytes()),
            // Brand files Vite copies from `ui/public/` to the dist root —
            // without these arms the SPA fallback would answer with HTML.
            "/favicon.svg" => Some(super::embedded::FAVICON),
            "/icon.svg" => Some(super::embedded::ICON),
            "/apple-touch-icon.png" => Some(super::embedded::APPLE_TOUCH_ICON),
            // CAD-1423: the push/click service worker, served from the root so
            // its scope covers the whole board. Push and click only.
            "/notifications-sw.js" => Some(super::embedded::NOTIFICATIONS_SW),
            _ => path
                .strip_prefix("/assets/")
                .and_then(|name| super::embedded::ASSETS.get(name).copied()),
        };
        return bytes.map(|b| (path.to_string(), b.to_vec()));
    }
    #[allow(unreachable_code)]
    None
}

/// Whether a `q` value carries any positive weight, per the RFC 9110
/// §12.4.2 grammar: `("0" ["." 0*3DIGIT]) / ("1" ["." 0*3"0"])`. The
/// `0.` form is positive when a fraction digit is nonzero (`0.` alone
/// is zero); the `1.` form only when every fraction digit is zero —
/// including an empty one, `1.` is the full weight. Anything outside
/// the grammar (non-numeric, NaN/inf, negative, above 1, more than
/// three fraction digits) is malformed and admits nothing.
fn qvalue_allowed(raw: &str) -> bool {
    let (whole, frac) = match raw.split_once('.') {
        Some((whole, frac)) => (whole, frac),
        // "1" is the full weight; everything else whole is refused.
        None => return raw == "1",
    };
    if frac.len() > 3 || !frac.bytes().all(|b| b.is_ascii_digit()) {
        return false;
    }
    match whole {
        "0" => frac.bytes().any(|b| b != b'0'),
        "1" => frac.bytes().all(|b| b == b'0'),
        _ => false,
    }
}

/// Whether a `;`-separated parameter list's `q` admits the token:
/// `q=<value>` matches case-insensitively and trims whitespace; a
/// token with no `q` parameter admits at full weight.
fn token_allowed(params: &str) -> bool {
    for param in params.split(';') {
        let (key, value) = param.split_once('=').unwrap_or((param.trim(), ""));
        if key.trim().eq_ignore_ascii_case("q") {
            return qvalue_allowed(value.trim());
        }
    }
    true
}

/// Whether `Accept-Encoding` allows `want`. An explicit token for `want`
/// answers with its own q (an explicit `q=0` refuses even when a `*`
/// offer would count); a positive `*` admits an unlisted coding; no
/// match at all refuses. `identity` is what the raw file is — a client
/// can refuse it, and then raw must not be served either.
pub(crate) fn accepts_encoding(header: Option<&str>, want: &str) -> bool {
    let Some(header) = header else {
        return false;
    };
    let mut star = false;
    for part in header.split(',') {
        let mut it = part.splitn(2, ';');
        let token = it.next().unwrap_or("").trim();
        let allowed = it.next().map(token_allowed).unwrap_or(true);
        if token.eq_ignore_ascii_case(want) {
            return allowed;
        }
        if token == "*" && allowed {
            star = true;
        }
    }
    star
}

/// Whether `Accept-Encoding` refuses the raw, identity-coded file. Per
/// RFC 9110 §12.5.3 a `*;q=0` offer excludes identity too — unless a
/// more-specific `identity` entry overrides it with its own q (an
/// explicit `identity;q=0` refuses regardless of `*`, an explicit
/// positive `identity` allows regardless of `*`; first explicit wins).
/// A missing header or no matching token allows the raw file. A refused
/// identity with no acceptable coded answer is a refusal the route
/// reports (406), never raw bytes against the client's stated rule.
fn identity_refused(header: Option<&str>) -> bool {
    let Some(header) = header else {
        return false;
    };
    let mut star_zero = false;
    for part in header.split(',') {
        let mut it = part.splitn(2, ';');
        let token = it.next().unwrap_or("").trim();
        let allowed = it.next().map(token_allowed).unwrap_or(true);
        if token.eq_ignore_ascii_case("identity") {
            return !allowed;
        }
        if token == "*" {
            star_zero = !allowed;
        }
    }
    star_zero
}

/// The precompressed sibling the build emits (`<file>.br` / `<file>.gz`),
/// when the client accepts it. Nothing is compressed at request time and
/// nothing compressed leaves this path: the bytes are the build's own
/// artifact, and the answer keeps the plain file's name and Content-Type.
pub(crate) fn encoded_file(
    dist: Option<&Path>,
    target: &str,
    accept_encoding: Option<&str>,
) -> Option<(String, Vec<u8>, &'static str)> {
    for (suffix, encoding) in [(".br", "br"), (".gz", "gzip")] {
        if !accepts_encoding(accept_encoding, encoding) {
            continue;
        }
        if let Some(dist) = dist {
            // Filesystem mode: the sibling sits beside the file in dist.
            let compressed = format!("{target}{suffix}");
            if let Some((_, bytes)) = static_file(Some(dist), &compressed) {
                return Some((target.to_string(), bytes, encoding));
            }
            continue;
        }
        #[cfg(feature = "ui")]
        {
            // Embedded mode: match the target directly — no path
            // construction on the request path.
            let bytes: Option<&[u8]> = match (target, encoding) {
                ("/assets/index.js", "br") => Some(super::embedded::JS_BR),
                ("/assets/index.js", "gzip") => Some(super::embedded::JS_GZ),
                ("/assets/index.css", "br") => Some(super::embedded::CSS_BR),
                ("/assets/index.css", "gzip") => Some(super::embedded::CSS_GZ),
                ("/index.html", "br") => Some(super::embedded::INDEX_BR),
                ("/index.html", "gzip") => Some(super::embedded::INDEX_GZ),
                _ => target
                    .strip_prefix("/assets/")
                    .and_then(|name| match encoding {
                        "br" => super::embedded::ASSETS_BR.get(name).copied(),
                        "gzip" => super::embedded::ASSETS_GZ.get(name).copied(),
                        _ => None,
                    }),
            };
            if let Some(b) = bytes {
                return Some((target.to_string(), b.to_vec(), encoding));
            }
        }
        #[allow(unreachable_code)]
        continue;
    }
    None
}

/// What a non-API GET answers with.
#[derive(Debug)]
pub(crate) enum StaticAnswer {
    /// A file of the build — or the SPA shell (`index.html`) for a client
    /// route. The `Option<&'static str>` is a `Content-Encoding` name when
    /// the build's precompressed sibling answers instead of the raw bytes.
    File(String, Vec<u8>, Option<&'static str>),
    /// A path that names a file the build does not have.
    Missing,
    /// No build to serve at all.
    NoBuild,
    /// The client refused the only representation the file has
    /// (`identity;q=0` and no coded sibling it accepts).
    NotAcceptable,
}

/// Extensions the build serves as files. A missing one is a 404, never
/// the SPA shell — with `nosniff`, the browser still must not be handed
/// HTML under a script, stylesheet, or image name. Wiki pages (`.md`)
/// and dotted ids (`CAD-1.2`) are not in this set.
pub(crate) fn is_static_ext(ext: &str) -> bool {
    matches!(
        ext.to_ascii_lowercase().as_str(),
        "html"
            | "js"
            | "mjs"
            | "css"
            | "svg"
            | "png"
            | "jpg"
            | "jpeg"
            | "gif"
            | "webp"
            | "ico"
            | "woff"
            | "woff2"
            | "ttf"
            | "map"
            | "json"
            | "webmanifest"
            | "br"
            | "gz"
    )
}

/// Wiki addresses (`/wiki` and `/wiki/<path>`) name pages and blobs in
/// the store, including `note.md` and `photo.png`. They are never build
/// files. File bytes stay on `/api/wiki/file` only.
pub(crate) fn is_wiki_path(path: &str) -> bool {
    path == "/wiki" || path.starts_with("/wiki/")
}

/// Whether a path is a client-side route (ui/src/lib/router.ts) that the
/// SPA shell answers so deep links and refreshes work. `/api` and
/// `/assets/` never are. A missing build asset (a static extension,
/// outside the wiki) is a 404. Anything else — including a wiki page and
/// a dotted issue id — is a route. One rule for every screen, not a
/// branch per path.
pub(crate) fn is_client_route(path: &str) -> bool {
    if path == "/api" || path.starts_with("/api/") || path.starts_with("/assets/") {
        return false;
    }
    if is_wiki_path(path) {
        return true;
    }
    !matches!(
        path.rsplit('/').next().unwrap_or_default().rsplit_once('.'),
        Some((_, ext)) if is_static_ext(ext)
    )
}

/// `Accept: application/json` asks for the JSON 404, not the shell.
/// A browser navigation sends `text/html` (and `*/*`), which does not
/// count — `*/*` would hide every refresh.
pub(crate) fn prefers_json(accept: Option<&str>) -> bool {
    let Some(accept) = accept else {
        return false;
    };
    accept.split(',').any(|part| {
        part.split(';')
            .next()
            .unwrap_or("")
            .trim()
            .eq_ignore_ascii_case("application/json")
    })
}

/// A build file when one matches; else the SPA shell for a client route.
/// `accept` is the request's Accept header and `accept_encoding` its
/// Accept-Encoding: a precompressed sibling the build emitted answers
/// only when the client named its coding, else the raw file stands —
/// unless the client refused identity (`identity;q=0`, or `*;q=0` with
/// no more-specific identity entry), and then a file with no acceptable
/// coded answer is a 406, never raw bytes against the client's stated
/// rule. A wiki GET that prefers JSON stays a 404 so the
/// file API remains `/api/wiki/file`.
pub(crate) fn static_answer_for(
    dist: Option<&Path>,
    path: &str,
    accept: Option<&str>,
    accept_encoding: Option<&str>,
) -> StaticAnswer {
    let target = if path == "/" { "/index.html" } else { path };
    let refuse_raw = identity_refused(accept_encoding);
    if !path.starts_with("/api/") {
        if let Some((name, bytes, encoding)) = encoded_file(dist, target, accept_encoding) {
            return StaticAnswer::File(name, bytes, Some(encoding));
        }
        if let Some((name, bytes)) = static_file(dist, target) {
            return if refuse_raw {
                StaticAnswer::NotAcceptable
            } else {
                StaticAnswer::File(name, bytes, None)
            };
        }
    }
    if !is_client_route(path) || (is_wiki_path(path) && prefers_json(accept)) {
        return StaticAnswer::Missing;
    }
    if let Some((name, bytes, encoding)) = encoded_file(dist, "/index.html", accept_encoding) {
        return StaticAnswer::File(name, bytes, Some(encoding));
    }
    match static_file(dist, "/index.html") {
        Some((name, bytes)) => {
            if refuse_raw {
                StaticAnswer::NotAcceptable
            } else {
                StaticAnswer::File(name, bytes, None)
            }
        }
        None => StaticAnswer::NoBuild,
    }
}
