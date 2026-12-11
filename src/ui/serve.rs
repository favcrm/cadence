//! The board's HTTP server core: the request dispatcher (`handle`), the
//! accept loop (`serve`), the response/static-file helpers they share, the
//! embedded SPA build, and the `/api/agents` read model it serves.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::Path;
use std::sync::{MutexGuard, TryLockError};
use std::time::{Duration, Instant};

use cadence_core::board_api::{
    AgentRow, AgentTask, AgentTotals, AgentsPayload, CardAgent, DaemonReach, MetaDaemon,
    MetaResponse, RunningMessage,
};
use serde_json::{json, Value};
use tiny_http::{Header, Method, Request, Response, Server, StatusCode};

use super::artifacts;
use super::cloud_agents;
use super::human_threads;
use super::member_view::{member_event, member_running_item, redact_agents_payload};
use super::notify_service;
use super::setup::{board_boot_agent_uid, setup_get, setup_refusal, WRITE_LOCK};
use super::stream::stream_events;
use super::write_path::{
    agent_settings_get, artifact_response, coded_response, header_value, model_defaults_get,
    request_identity, send, with_agents, write_route, HttpResp, BUSY_RETRY_AFTER_SECS,
};
use super::{
    agent_access, app_assistant, app_audiences, app_chat, app_content, app_contexts, app_explorer,
    app_records, app_release, app_runs, app_screens, approvals, apps, assist_route,
    business_templates, cli_route, connections, credential_entry, crm_send, delivery_sync,
    endpoints, home, lane, locale, member_assist, my_work, operator, platform_account, read_model,
    routines, social_publish, stages, threads, time_zone, topics, updates, wiki, wiki_envelope,
    work_conversations, workflows,
};
use super::{
    push_device_login_config, ready_file, startup_failed_file, tailnet_url, ServeOpts,
    READY_NONCE_ENV,
};
use crate::adapter::registry;
use crate::client;
use crate::doctor::host::redact_argv;
use crate::error::{Error, Result};
use crate::issue::{board, context, history, model, project, Pm};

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
            "/" | "/index.html" => Some(embedded::INDEX.as_bytes()),
            "/assets/index.js" => Some(embedded::JS.as_bytes()),
            "/assets/index.css" => Some(embedded::CSS.as_bytes()),
            // Brand files Vite copies from `ui/public/` to the dist root —
            // without these arms the SPA fallback would answer with HTML.
            "/favicon.svg" => Some(embedded::FAVICON),
            "/icon.svg" => Some(embedded::ICON),
            "/apple-touch-icon.png" => Some(embedded::APPLE_TOUCH_ICON),
            // CAD-1423: the push/click service worker, served from the root so
            // its scope covers the whole board. Push and click only.
            "/notifications-sw.js" => Some(embedded::NOTIFICATIONS_SW),
            _ => path
                .strip_prefix("/assets/")
                .and_then(|name| embedded::ASSETS.get(name).copied()),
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
                ("/assets/index.js", "br") => Some(embedded::JS_BR),
                ("/assets/index.js", "gzip") => Some(embedded::JS_GZ),
                ("/assets/index.css", "br") => Some(embedded::CSS_BR),
                ("/assets/index.css", "gzip") => Some(embedded::CSS_GZ),
                ("/index.html", "br") => Some(embedded::INDEX_BR),
                ("/index.html", "gzip") => Some(embedded::INDEX_GZ),
                _ => target
                    .strip_prefix("/assets/")
                    .and_then(|name| match encoding {
                        "br" => embedded::ASSETS_BR.get(name).copied(),
                        "gzip" => embedded::ASSETS_GZ.get(name).copied(),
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

#[cfg(feature = "ui")]
mod embedded {
    use std::collections::HashMap;
    use std::sync::LazyLock;

    pub const INDEX: &str = include_str!("../../ui/dist/index.html");
    pub const JS: &str = include_str!("../../ui/dist/assets/index.js");
    pub const CSS: &str = include_str!("../../ui/dist/assets/index.css");
    /// Brotli and gzip siblings the build's precompress step emits beside them.
    pub const INDEX_BR: &[u8] = include_bytes!("../../ui/dist/index.html.br");
    pub const INDEX_GZ: &[u8] = include_bytes!("../../ui/dist/index.html.gz");
    pub const JS_BR: &[u8] = include_bytes!("../../ui/dist/assets/index.js.br");
    pub const JS_GZ: &[u8] = include_bytes!("../../ui/dist/assets/index.js.gz");
    pub const CSS_BR: &[u8] = include_bytes!("../../ui/dist/assets/index.css.br");
    pub const CSS_GZ: &[u8] = include_bytes!("../../ui/dist/assets/index.css.gz");
    pub const FAVICON: &[u8] = include_bytes!("../../ui/dist/favicon.svg");
    pub const ICON: &[u8] = include_bytes!("../../ui/dist/icon.svg");
    pub const APPLE_TOUCH_ICON: &[u8] = include_bytes!("../../ui/dist/apple-touch-icon.png");
    pub const NOTIFICATIONS_SW: &[u8] = include_bytes!("../../ui/dist/notifications-sw.js");

    // Emitted latin woff2 fonts and code-split route chunks (plus `.br`/`.gz`
    // siblings) collected by `crates/cadence-ui/build.rs` when `--features ui`
    // is enabled.
    include!(concat!(env!("OUT_DIR"), "/embedded_ui_assets.rs"));
}

/// One task assignment enriched with its job context for the board. The
/// join stays exact: agent tasks are joined through the job's task rows and
/// `jobs.issue_id`, never by scanning message text for issue-shaped tokens.
#[derive(Clone)]
pub(crate) struct TaskBinding {
    issue: String,
    task_state: String,
    task_title: Option<String>,
    job: String,
    job_title: Option<String>,
    job_state: String,
}

/// `job_list` as the board reads it: every job, each row carrying its
/// tasks (`task_list`, CAD-325) so bindings need no per-job `job_show`.
pub(crate) fn board_job_list(state_dir: &Path) -> Option<Value> {
    client::rpc(
        state_dir,
        "job_list",
        json!({"all": true, "tasks_detail": true, "open_tasks_only": true}),
    )
    .ok()
}

/// task id → issue/job context for every task that belongs to an
/// issue-bound job.
pub(crate) fn task_issue_map(state_dir: &Path) -> HashMap<String, TaskBinding> {
    match board_job_list(state_dir) {
        Some(list) => task_issue_map_from(state_dir, &list),
        None => HashMap::new(),
    }
}

/// [`task_issue_map`] over a `job_list` already in hand. A row without
/// `task_list` comes from a daemon older than CAD-325 and falls back to
/// that job's `job_show` — the old per-job fan-out, which cost one RPC
/// per issue-bound job ever created on every board read.
pub(crate) fn task_issue_map_from(state_dir: &Path, list: &Value) -> HashMap<String, TaskBinding> {
    let mut map = HashMap::new();
    for job in list["jobs"].as_array().cloned().unwrap_or_default() {
        let Some(issue) = job["issue"].as_str().map(str::to_string) else {
            continue;
        };
        if issue.is_empty() {
            continue;
        }
        let Some(job_id) = job["id"].as_str() else {
            continue;
        };
        let show = if job["task_list"].is_array() {
            json!({"job": {"title": job["title"], "state": job["state"],
                           "tasks": job["task_list"]}})
        } else {
            let Ok(show) = client::rpc(state_dir, "job_show", json!({"job": job_id})) else {
                continue;
            };
            show
        };
        let job_title = show["job"]["title"].as_str().map(str::to_string);
        let job_state = show["job"]["state"]
            .as_str()
            .unwrap_or("unknown")
            .to_string();
        for task in show["job"]["tasks"].as_array().cloned().unwrap_or_default() {
            if let (Some(tid), Some(state)) = (task["id"].as_str(), task["state"].as_str()) {
                map.insert(
                    tid.to_string(),
                    TaskBinding {
                        issue: issue.clone(),
                        task_state: state.to_string(),
                        task_title: task["title"].as_str().map(str::to_string),
                        job: job_id.to_string(),
                        job_title: job_title.clone(),
                        job_state: job_state.clone(),
                    },
                );
            }
        }
    }
    map
}

pub(super) struct MemberJobState {
    pub(super) bindings: HashMap<String, TaskBinding>,
    pub(super) outcomes: board::JobOutcomes,
    pub(super) fingerprint: u64,
}

/// Resolve member-visible jobs once for both issue status and task strips.
pub(super) fn readable_job_state(
    state_dir: &Path,
    pm: &Pm,
    actor: &str,
    proof: &operator::ReadRelayProof,
) -> Result<MemberJobState> {
    crate::issue::write::checked_project_dirs(pm)?;
    let readable = super::project_policy::readable(pm, actor);
    let mut params = json!({"all": true, "tasks_detail": true});
    proof.attach(&mut params);
    let mut list = client::rpc(state_dir, "job_list", params)?;
    // CAD-2215: a relayed NON-operator answer must carry the daemon's
    // job-scope acknowledgement, added by that same reply after it re-proved
    // the reader's membership, project scope and private-job denials. A
    // daemon without it is a mixed-version daemon that may have ignored the
    // proof and built the global list: that answer is unavailable — never an
    // empty (or full) "success". A proven operator's own relay is exempt,
    // because a full list is correct for it either way. The marker never
    // reaches a client and never enters the fingerprint.
    let relayed = !matches!(proof, operator::ReadRelayProof::Operator);
    let ack = list
        .as_object_mut()
        .and_then(|fields| fields.remove(crate::daemon::jobs_rpc::JOB_SCOPE_FIELD));
    let confirmed =
        ack.as_ref().and_then(Value::as_str) == Some(crate::daemon::jobs_rpc::JOB_SCOPE_ACK);
    if relayed && !confirmed {
        return Err(Error::internal(
            "job scope unavailable — the daemon did not confirm a reader-scoped answer",
        ));
    }
    let jobs = list["jobs"]
        .as_array()
        .ok_or_else(|| Error::internal("job task scope is unavailable"))?;
    if jobs.iter().any(|job| {
        job["issue"].as_str().is_some_and(|issue| !issue.is_empty()) && !job["task_list"].is_array()
    }) {
        return Err(Error::internal("job task scope is unavailable"));
    }
    let mut issue_access = HashMap::new();
    for job in jobs {
        let Some(issue) = job["issue"].as_str().filter(|issue| !issue.is_empty()) else {
            return Err(Error::internal("job issue scope is unavailable"));
        };
        if issue_access.contains_key(issue) {
            continue;
        }
        let admitted = match crate::issue::write::issue_dir(pm, issue) {
            Ok((project, _)) => readable.contains(&project.key),
            Err(Error::Rejected(_)) => false,
            Err(error) => return Err(error),
        };
        issue_access.insert(issue.to_string(), admitted);
    }
    if issue_access.values().any(|admitted| !admitted) {
        return Err(Error::internal("job issue scope changed"));
    }
    Ok(MemberJobState {
        bindings: task_issue_map_from(state_dir, &list),
        outcomes: board::outcomes_from_jobs(jobs),
        fingerprint: super::stream::value_fp(&list),
    })
}

/// Resolve each task through its job and the tracker's current project policy.
pub(super) fn readable_task_bindings(
    state_dir: &Path,
    pm: &Pm,
    actor: &str,
    proof: &operator::ReadRelayProof,
) -> Result<HashMap<String, TaskBinding>> {
    Ok(readable_job_state(state_dir, pm, actor, proof)?.bindings)
}

#[derive(PartialEq, Eq)]
pub(super) struct MemberAgentScope {
    aliases: HashSet<String>,
    running: HashMap<String, HashSet<String>>,
}

impl MemberAgentScope {
    /// True when the daemon proved this alias visible to the reader. A stream
    /// may name a row — or its tombstone — only for one of these.
    pub(super) fn has_alias(&self, alias: &str) -> bool {
        self.aliases.contains(alias)
    }

    /// The daemon-verified aliases this reader may see, for deciding which
    /// thread pages its own stream may speak for.
    pub(super) fn aliases(&self) -> impl Iterator<Item = &String> {
        self.aliases.iter()
    }
}

pub(super) fn consume_agent_scope(reply: &mut Value, expected: &str) -> bool {
    matches!(
        reply.as_object_mut()
            .and_then(|fields| fields.remove(cadence_core::board_api::READER_SCOPE_FIELD)),
        Some(Value::String(value)) if value == expected
    )
}

/// Ask the daemon to re-verify the reader before projecting cached board rows.
pub(super) fn member_agent_scope(
    state_dir: &Path,
    proof: &operator::ReadRelayProof,
) -> Result<MemberAgentScope> {
    let mut params = json!({"board": true});
    proof.attach(&mut params);
    let mut list = client::rpc(state_dir, "agent_list", params)?;
    if !consume_agent_scope(&mut list, cadence_core::board_api::AGENT_LIST_SCOPE_ACK) {
        return Err(Error::rejected("agent read scope is unavailable"));
    }
    let rows = list["agents"]
        .as_array()
        .ok_or_else(|| Error::internal("agent read scope is unavailable"))?;
    let mut scope = MemberAgentScope {
        aliases: HashSet::new(),
        running: HashMap::new(),
    };
    for row in rows {
        let alias = row["alias"]
            .as_str()
            .ok_or_else(|| Error::internal("agent read scope has no alias"))?;
        scope.aliases.insert(alias.to_owned());
        let ids = row["visible_running_messages"]
            .as_array()
            .ok_or_else(|| Error::internal("running message scope is unavailable"))?;
        let mut visible = HashSet::with_capacity(ids.len());
        for id in ids {
            visible.insert(
                id.as_str()
                    .ok_or_else(|| Error::internal("running message scope is malformed"))?
                    .to_string(),
            );
        }
        scope.running.insert(alias.to_string(), visible);
    }
    Ok(scope)
}

/// The daemon's scoped status rule (CAD-2215) over a board row's visible
/// running set: `busy` only when the reader's own work proves it, `null`
/// otherwise — never `idle`, because a hidden project's turn may be running
/// right now. The card's stored `state` comes from the shared operator
/// snapshot, so it is always replaced, never forwarded.
fn visible_agent_state(running: Option<&HashSet<String>>) -> Value {
    match running {
        Some(ids) if !ids.is_empty() => json!("busy"),
        _ => Value::Null,
    }
}

pub(super) fn restrict_member_agent_rows(payload: &mut Value, scope: &MemberAgentScope) {
    if let Some(rows) = payload["agents"].as_array_mut() {
        rows.retain(|row| {
            row["alias"]
                .as_str()
                .is_some_and(|alias| scope.aliases.contains(alias))
        });
    }
    if let Some(by_issue) = payload["by_issue"].as_object_mut() {
        for rows in by_issue.values_mut().filter_map(Value::as_array_mut) {
            rows.retain(|row| {
                row["alias"]
                    .as_str()
                    .is_some_and(|alias| scope.aliases.contains(alias))
            });
        }
    }
    if let Some(profiles) = payload["profiles"].as_array_mut() {
        for profile in profiles {
            if let Some(runtimes) = profile["runtimes"].as_array_mut() {
                runtimes.retain(|runtime| {
                    runtime
                        .as_str()
                        .is_some_and(|alias| scope.aliases.contains(alias))
                });
            }
        }
    }
}

/// Filter the operator snapshot's issue strips using the daemon's live
/// member-specific agent and job bindings before any card is serialized.
pub(super) fn scope_member_board(
    read: &mut read_model::BoardRead,
    scope: &MemberAgentScope,
    bindings: &HashMap<String, TaskBinding>,
) {
    read.by_issue.retain(|issue, rows| {
        rows.retain(|row| {
            scope.aliases.contains(&row.alias)
                && bindings
                    .get(&row.task)
                    .is_some_and(|binding| binding.issue == *issue)
        });
        for row in rows.iter_mut() {
            if row.message.as_ref().is_some_and(|id| {
                !scope
                    .running
                    .get(&row.alias)
                    .is_some_and(|ids| ids.contains(id))
            }) {
                row.message = None;
            }
            row.resume = None;
            // CAD-2215: the card's strip comes from the shared operator
            // snapshot, so its state is the stored one — replaced with the
            // reader's own proof, exactly as `scope_member_agents` does.
            let state = visible_agent_state(scope.running.get(&row.alias));
            row.state = state.as_str().map(str::to_string);
        }
        !rows.is_empty()
    });
}

/// Build cards from the current member-visible jobs and agent bindings.
pub(super) fn readable_member_board(
    state_dir: &Path,
    pm: &Pm,
    actor: &str,
    proof: &operator::ReadRelayProof,
    project: Option<&str>,
) -> Result<read_model::BoardRead> {
    let jobs = readable_job_state(state_dir, pm, actor, proof)?;
    let scope = member_agent_scope(state_dir, proof)?;
    member_board_over(state_dir, pm, actor, proof, project, &jobs, &scope)
}

/// [`readable_member_board`] over the job and agent scopes a caller already
/// resolved for this read — the stream decides a whole batch of frames from
/// one projection instead of one per frame.
pub(super) fn member_board_over(
    state_dir: &Path,
    pm: &Pm,
    actor: &str,
    proof: &operator::ReadRelayProof,
    project: Option<&str>,
    jobs: &MemberJobState,
    scope: &MemberAgentScope,
) -> Result<read_model::BoardRead> {
    let readable = super::project_policy::readable(pm, actor);
    let mut read = read_model::get(state_dir, &pm.dir).board_readable(
        pm,
        project,
        &readable,
        (&jobs.outcomes, jobs.fingerprint),
    );
    scope_member_board(&mut read, scope, &jobs.bindings);
    if super::project_policy::readable(pm, actor) != readable
        || readable_job_state(state_dir, pm, actor, proof)?.fingerprint != jobs.fingerprint
        || member_agent_scope(state_dir, proof)? != *scope
    {
        return Err(Error::rejected("member read scope changed"));
    }
    Ok(read)
}

pub(super) fn scope_member_agents(
    payload: &mut Value,
    bindings: &HashMap<String, TaskBinding>,
    scope: &MemberAgentScope,
) {
    redact_agents_payload(payload);
    if let Some(rows) = payload["agents"].as_array_mut() {
        for row in rows {
            let allowed_messages = row["alias"]
                .as_str()
                .and_then(|alias| scope.running.get(alias));
            let mut visible = HashSet::new();
            let mut issues = Vec::<String>::new();
            if let Some(tasks) = row["tasks"].as_array_mut() {
                tasks.retain(|task| {
                    let Some(id) = task["task"].as_str() else {
                        return false;
                    };
                    let Some(binding) = bindings.get(id) else {
                        return false;
                    };
                    if task["issue"].as_str() != Some(binding.issue.as_str())
                        || task["job"].as_str() != Some(binding.job.as_str())
                    {
                        return false;
                    }
                    visible.insert(id.to_string());
                    if !issues.contains(&binding.issue) {
                        issues.push(binding.issue.clone());
                    }
                    true
                });
                for task in tasks {
                    if task["message"]["id"].as_str().is_some_and(|id| {
                        !allowed_messages.is_some_and(|messages| messages.contains(id))
                    }) {
                        task["message"] = Value::Null;
                    }
                }
            }
            row["on"] = json!(issues);
            if let Some(messages) = row["running_messages"].as_array_mut() {
                messages.retain(|message| {
                    message["task"]
                        .as_str()
                        .is_some_and(|task| visible.contains(task))
                        && message["id"].as_str().is_some_and(|id| {
                            allowed_messages.is_some_and(|messages| messages.contains(id))
                        })
                });
            }
            let (running, first) = row["running_messages"]
                .as_array()
                .map(|messages| (messages.len(), messages.first().cloned()))
                .unwrap_or_default();
            row["running"] = json!(running);
            row["message"] = first.unwrap_or(Value::Null);
            // CAD-2215: this row was rebuilt from the shared operator
            // snapshot, so its `state` is the stored one, and `dead` turns on
            // the unknown-message fence. Both move on hidden work, so the row
            // gets the daemon's scoped derivation instead.
            row["state"] = visible_agent_state(allowed_messages);
            if let Some(fields) = row.as_object_mut() {
                for key in [
                    "queued",
                    "unread",
                    "oldest_unread_age_secs",
                    "unknown",
                    "parked",
                    "fenced",
                    "recovery",
                    "resume",
                    "resume_hint",
                    "last_activity",
                    "silent_secs",
                    "stalled",
                    "state_label",
                    "event_cursor",
                    "dead",
                ] {
                    fields.remove(key);
                }
            }
        }
    }
    if let Some(by_issue) = payload["by_issue"].as_object_mut() {
        by_issue.retain(|issue, rows| {
            let Some(rows) = rows.as_array_mut() else {
                return false;
            };
            rows.retain(|row| {
                row["task"]
                    .as_str()
                    .and_then(|task| bindings.get(task))
                    .is_some_and(|binding| binding.issue == *issue)
            });
            for row in rows.iter_mut() {
                let allowed = row["alias"]
                    .as_str()
                    .and_then(|alias| scope.running.get(alias));
                if row["message"]
                    .as_str()
                    .is_some_and(|id| !allowed.is_some_and(|messages| messages.contains(id)))
                {
                    row["message"] = Value::Null;
                }
                row["state"] = visible_agent_state(allowed);
            }
            !rows.is_empty()
        });
    }
    if let Some(fields) = payload.as_object_mut() {
        fields.remove("totals");
    }
}

fn scope_member_agent_detail(detail: &mut Value, bindings: &HashMap<String, TaskBinding>) {
    detail["agent"] = super::member_view::member_agent_row(&detail["agent"]);
    if let Some(agent) = detail["agent"].as_object_mut() {
        agent.remove("event_cursor");
    }
    let mut visible = HashSet::new();
    let mut issues = Vec::<String>::new();
    if let Some(tasks) = detail["tasks"].as_array_mut() {
        tasks.retain(|task| {
            let Some(id) = task.as_str() else {
                return false;
            };
            let Some(binding) = bindings.get(id) else {
                return false;
            };
            visible.insert(id.to_string());
            if !issues.contains(&binding.issue) {
                issues.push(binding.issue.clone());
            }
            true
        });
    }
    detail["on"] = json!(issues);
    if let Some(running) = detail["running"].as_array_mut() {
        running.retain(|message| {
            message["task"]
                .as_str()
                .is_some_and(|id| visible.contains(id))
        });
    }
    if let Some(events) = detail["events"].as_array_mut() {
        events.retain(|event| {
            event["task_id"]
                .as_str()
                .is_some_and(|id| visible.contains(id))
        });
        for event in events {
            if let Some(payload) = event["payload"].as_object_mut() {
                payload.remove("message");
                payload.remove("turn_id");
            }
        }
    }
    if let Some(fields) = detail.as_object_mut() {
        for key in ["queued", "unknown", "fenced", "recovery", "resume", "stats"] {
            fields.remove(key);
        }
    }
}

/// Keep an ad-hoc current-message description useful without putting the
/// queued prompt or provider credentials in browser JSON. The shared argv
/// scrubber handles credential-shaped flags, headers, URIs and token forms;
/// the character cap keeps one large prompt from becoming an agent row.
pub(crate) fn current_message_summary(m: &Value) -> Option<String> {
    let body = m["body"].as_str()?.trim();
    if body.is_empty() {
        return None;
    }
    let head: String = body.chars().take(512).collect();
    let tokens: Vec<String> = head.split_whitespace().map(str::to_string).collect();
    let safe = redact_argv(&tokens);
    if safe.is_empty() {
        return None;
    }
    let mut summary: String = safe.chars().take(180).collect();
    if safe.chars().count() > 180 {
        summary.push('…');
    }
    Some(summary)
}

/// One running message reduced for the board: id, task and a bounded
/// redacted description for ad-hoc current work. Never the turn token:
/// it is `message_report`'s credential and the board serves any local
/// HTTP caller (CAD-375; the daemon withholds it from the board's own
/// connection too).
pub(crate) fn running_json(m: &Value) -> Value {
    serde_json::to_value(RunningMessage {
        id: m["id"].clone(),
        task: m["task_id"].clone(),
        created: m["created"].clone(),
        summary: current_message_summary(m),
    })
    .expect("running message serializes")
}

pub(crate) fn agent_activity_seconds(value: &Value) -> Option<f64> {
    let seconds = if let Some(seconds) = value.as_f64() {
        seconds
    } else {
        let source = value.as_str()?;
        // Reuse the issue parser for calendar validation, then account for
        // fractional seconds and an optional RFC 3339 timezone offset.
        let base = source.get(..19)?;
        let mut suffix = source.get(19..)?;
        let epoch = crate::issue::time::parse_iso(&format!("{base}Z"))? as f64;
        let fraction = if let Some(rest) = suffix.strip_prefix('.') {
            let digits = rest.bytes().take_while(u8::is_ascii_digit).count();
            if digits == 0 {
                return None;
            }
            let (part, zone) = rest.split_at(digits);
            suffix = zone;
            format!("0.{part}").parse::<f64>().ok()?
        } else {
            0.0
        };
        let offset = if suffix == "Z" {
            0
        } else {
            let bytes = suffix.as_bytes();
            if bytes.len() != 6 || !matches!(bytes[0], b'+' | b'-') || bytes[3] != b':' {
                return None;
            }
            let hours = suffix.get(1..3)?.parse::<i64>().ok()?;
            let minutes = suffix.get(4..6)?.parse::<i64>().ok()?;
            if hours > 23 || minutes > 59 {
                return None;
            }
            let direction = if bytes[0] == b'+' { 1 } else { -1 };
            direction * (hours * 3600 + minutes * 60)
        };
        epoch + fraction - offset as f64
    };
    (seconds.is_finite() && seconds > 0.0 && seconds <= 8.64e12).then_some(seconds)
}

pub(crate) enum AgentReadError {
    Unavailable,
    Daemon(String),
}

/// The tail of an agent's event log for the agent page — the last `n`
/// events via the daemon's `agent_events` RPC (the one the CLI long-polls).
/// An operator sees an `events_error` for a failed read; a member cannot
/// receive the earlier detail when its scoped event read fails.
pub(crate) fn agent_events_tail(
    state_dir: &Path,
    alias: &str,
    cursor: i64,
    n: i64,
    proof: Option<&operator::ReadRelayProof>,
) -> std::result::Result<Vec<Value>, AgentReadError> {
    let mut params = if proof.is_some() {
        json!({"alias": alias, "tail": true,
            "cursor_format": cadence_core::board_api::AGENT_EVENTS_CURSOR_FORMAT})
    } else {
        json!({"alias": alias, "after": (cursor - n).max(0)})
    };
    if let Some(proof) = proof {
        proof.attach(&mut params);
    }
    let mut reply = client::rpc(state_dir, "agent_events", params)
        .map_err(|e| AgentReadError::Daemon(e.to_string()))?;
    if proof.is_some()
        && !consume_agent_scope(&mut reply, cadence_core::board_api::AGENT_EVENTS_SCOPE_ACK)
    {
        return Err(AgentReadError::Unavailable);
    }
    let mut events = reply["events"].as_array().cloned().ok_or_else(|| {
        if proof.is_some() {
            AgentReadError::Unavailable
        } else {
            AgentReadError::Daemon("agent events are unavailable".to_string())
        }
    })?;
    if proof.is_some()
        && events.iter().any(|event| {
            event.get("seq").is_some()
                || event.get("event_seq").is_some()
                || event
                    .get("id")
                    .and_then(Value::as_str)
                    .is_none_or(str::is_empty)
                || event
                    .get("cursor")
                    .and_then(Value::as_str)
                    .is_none_or(str::is_empty)
        })
    {
        return Err(AgentReadError::Unavailable);
    }
    if proof.is_some() {
        let start = events.len().saturating_sub(n.max(0) as usize);
        events.drain(..start);
        Ok(events)
    } else {
        Ok(events
            .into_iter()
            .filter(|e| e["seq"].as_i64().unwrap_or(0) > cursor - n)
            .collect())
    }
}

/// What the board needs from the daemon — agent rows enriched with the
/// exact task/issue binding, plus the per-agent queue/fence counts and
/// the per-issue agent map for cards and drawers.
/// `daemon: "unreachable"` instead of a 500 when the socket is down:
/// the board still renders. Built from an `agent_list` asked with
/// `board: true` and a [`board_job_list`] — the read model fetches both
/// once and shares the job list with the cards' job outcomes.
#[cfg(test)]
pub(crate) fn agents_payload_from(
    state_dir: &Path,
    list: Option<&Value>,
    jobs: Option<&Value>,
) -> Value {
    serde_json::to_value(agents_payload_typed(state_dir, list, jobs)).expect("agents serialize")
}

pub(crate) fn agents_payload_typed(
    state_dir: &Path,
    list: Option<&Value>,
    jobs: Option<&Value>,
) -> AgentsPayload {
    let Some(list) = list else {
        return AgentsPayload {
            daemon: DaemonReach::Unreachable,
            agents: vec![],
            totals: None,
            by_issue: BTreeMap::new(),
            profiles: vec![],
        };
    };
    let task_map = jobs
        .map(|jobs| task_issue_map_from(state_dir, jobs))
        .unwrap_or_default();
    let agents = list["agents"].as_array().map(Vec::as_slice).unwrap_or(&[]);
    let mut out = Vec::new();
    let mut by_issue: BTreeMap<String, Vec<CardAgent>> = BTreeMap::new();
    let mut totals = AgentTotals::default();
    for agent in agents {
        let alias = agent["alias"].as_str().unwrap_or_default();
        let provider = agent["provider"].as_str().unwrap_or_default();
        let kind = agent["endpoint_kind"].as_str().unwrap_or_default();
        let resume = registry::resume_command(
            provider,
            kind,
            agent["thread_id"].as_str().unwrap_or_default(),
            agent["session_id"].as_str().unwrap_or_default(),
            agent["endpoint"].as_str().unwrap_or_default(),
        );
        // The fields the daemon reports on every row, mailbox or worker.
        let base = AgentRow {
            alias: alias.to_string(),
            provider: agent["provider"].as_str().map(str::to_string),
            endpoint_kind: agent["endpoint_kind"].as_str().map(str::to_string),
            role: agent["role"].clone(),
            team_role: agent["team_role"].clone(),
            model_selection: agent["model_selection"].clone(),
            model_lookup_role: agent["model_lookup_role"].clone(),
            // Preserve provider evidence so the UI can distinguish a
            // confirmed effective model from a requested/configured one.
            model: agent["model"].clone(),
            model_reported: agent["model_reported"].clone(),
            model_configured: agent["model_configured"].clone(),
            model_source: agent["model_source"].clone(),
            effort: agent["effort"].clone(),
            effort_reported: agent["effort_reported"].clone(),
            effort_source: agent["effort_source"].clone(),
            effort_applicable: agent["effort_applicable"].clone(),
            // Quota integrations can add this account/pool-scoped view;
            // absent data stays absent and is rendered unavailable below.
            quota: agent["quota"].clone(),
            usage_limit: agent["usage_limit"].clone(),
            group: agent["params"]["upstream"]
                .as_str()
                .unwrap_or(alias)
                .to_string(),
            group_root: agent["params"]["upstream"].is_null(),
            dead: agent["dead"].as_bool(),
            ..AgentRow::default()
        };
        // Mailboxes are not workers — they still appear on the Agents
        // screen (as kind "inbox") but never count as busy/fenced.
        if registry::placement(provider, kind) == registry::Placement::Queue {
            totals.inboxes += 1;
            // CAD-480: the mailbox's unread backlog and its oldest
            // unread age are the row's queue evidence — the daemon
            // computes both in `agent.inbox`.
            let unread = agent["inbox"]["queued"].as_i64().unwrap_or(0);
            totals.queued += unread;
            out.push(AgentRow {
                state: Some("inbox".to_string()),
                queued: unread,
                unread: Some(unread),
                oldest_unread_age_secs: Some(agent["inbox"]["oldest_age_secs"].clone()),
                inbox: Some(true),
                ..base
            });
            continue;
        }
        // A CAD-325 daemon folds the show slice into the row (`board`);
        // an older one answers it per agent.
        let show = match &agent["board"] {
            board if board.is_object() => Ok(board.clone()),
            _ => client::rpc(state_dir, "agent_show", json!({"alias": alias})),
        };
        let (mut running, mut parked) = (0i64, 0i64);
        let mut running_msgs: Vec<Value> = Vec::new();
        let mut last_activity = Value::Null;
        let mut latest_activity = 0.0;
        let (queued, unknown, cursor) = match &show {
            Ok(show) => {
                for m in show["messages"].as_array().cloned().unwrap_or_default() {
                    for ts in ["completed", "started", "created"] {
                        let at = &m[ts];
                        if let Some(seconds) = agent_activity_seconds(at) {
                            if seconds > latest_activity {
                                latest_activity = seconds;
                                last_activity = at.clone();
                            }
                        }
                    }
                    match m["state"].as_str() {
                        Some("running") => {
                            running += 1;
                            running_msgs.push(running_json(&m));
                        }
                        _ => {
                            if m["result"]["via"].as_str() == Some("pty_render_miss") {
                                parked += 1;
                            }
                        }
                    }
                }
                if let Some(n) = show["parked"].as_i64() {
                    parked = n;
                }
                (
                    show["queued"].as_i64().unwrap_or(0),
                    show["unknown"].as_i64().unwrap_or(0),
                    show["event_cursor"].as_i64().unwrap_or(0),
                )
            }
            Err(_) => (0, 0, 0),
        };
        // Exact binding: the agent's assigned tasks joined through
        // `jobs.issue_id`. A running kickoff's task is the live one.
        let mut on: Vec<String> = Vec::new();
        let mut bound: Vec<AgentTask> = Vec::new();
        for tid in agent["tasks"].as_array().cloned().unwrap_or_default() {
            let Some(tid) = tid.as_str() else { continue };
            let Some(binding) = task_map.get(tid) else {
                continue;
            };
            if !on.contains(&binding.issue) {
                on.push(binding.issue.clone());
            }
            let message = running_msgs
                .iter()
                .find(|m| m["task"].as_str() == Some(tid))
                .cloned()
                .unwrap_or(Value::Null);
            by_issue
                .entry(binding.issue.clone())
                .or_default()
                .push(CardAgent {
                    alias: alias.to_string(),
                    task: tid.to_string(),
                    task_state: binding.task_state.clone(),
                    state: agent["state"].as_str().map(str::to_string),
                    message: message["id"].as_str().map(str::to_string),
                    resume: resume.clone(),
                });
            bound.push(AgentTask {
                task: tid.to_string(),
                task_state: binding.task_state.clone(),
                title: binding.task_title.clone(),
                issue: binding.issue.clone(),
                job: binding.job.clone(),
                job_title: binding.job_title.clone(),
                job_state: binding.job_state.clone(),
                message,
            });
        }
        let fenced = unknown > 0 || agent["state"].as_str() == Some("attention");
        totals.running += running;
        totals.queued += queued;
        totals.parked += parked;
        if fenced {
            totals.fenced += 1;
        }
        // The daemon's own fence text already names the recovery path —
        // the board renders it as copyable code, verbatim.
        let recovery = if fenced {
            agent["error"].as_str().map(str::to_string)
        } else {
            None
        };
        out.push(AgentRow {
            // CAD-1752: only the catalogue identity of a hire, never the
            // whole params object - this list goes to every viewer.
            catalogue: Some(agent["params"]["catalogue"].clone()),
            look: Some(agent["params"]["look"].clone()),
            kind: Some(agent["params"]["kind"].clone()),
            state: agent["state"].as_str().map(str::to_string),
            running,
            queued,
            unknown,
            parked,
            fenced,
            on,
            tasks: bound,
            message: running_msgs.first().cloned().unwrap_or(Value::Null),
            running_messages: Some(running_msgs),
            recovery: Some(recovery),
            resume: Some(resume),
            resume_hint: Some("after stop".to_string()),
            last_activity: Some(last_activity),
            silent_secs: Some(agent["silent_secs"].clone()),
            stalled: Some(agent["stalled"].clone()),
            // CAD-96: `stopped (auto, idle 72m)` — null unless auto-stopped.
            state_label: Some(agent["state_label"].clone()),
            event_cursor: Some(cursor),
            ..base
        });
    }
    AgentsPayload {
        daemon: DaemonReach::Reachable,
        agents: out,
        totals: Some(totals),
        by_issue,
        profiles: list["profiles"].as_array().cloned().unwrap_or_default(),
    }
}

/// `/api/agents/<alias>` — the drawer detail: the daemon's own
/// `agent_show` plus the last 20 events and the recovery/resume
/// commands the row chips hinted at.
///
/// CAD-1221: agent-local work only. `active_only` brings the rows the
/// drawer shows (running ones), never the full message history, and
/// `task_bindings` brings this alias's tasks with their issues from one
/// join on this alias's rows. The fleet's `agent_list` and `job_list`
/// are read only for a daemon that predates `task_bindings`.
pub(crate) fn agent_detail(
    state_dir: &Path,
    alias: &str,
    operator: bool,
    proof: &operator::ReadRelayProof,
    #[cfg(test)] after_show: Option<&super::AgentDetailReadHook>,
) -> std::result::Result<Value, AgentReadError> {
    // CAD-1752: the saved job text is the operator's to read; a member's
    // detail never carries `instructions`.
    let mut params = json!({"alias": alias, "active_only": true,
        "include_catalogue_instructions": operator,
        "include_profile_instructions": operator, "include_stats": true});
    proof.attach(&mut params);
    let mut show = client::rpc(state_dir, "agent_show", params)
        .map_err(|e| AgentReadError::Daemon(e.to_string()))?;
    if !operator && !consume_agent_scope(&mut show, cadence_core::board_api::AGENT_SHOW_SCOPE_ACK) {
        return Err(AgentReadError::Unavailable);
    }
    #[cfg(test)]
    if !operator {
        if let Some(hook) = after_show {
            hook(alias);
        }
    }
    let agent = &show["agent"];
    let cursor = show["event_cursor"].as_i64().unwrap_or(0);
    let (events, events_error) =
        match agent_events_tail(state_dir, alias, cursor, 20, (!operator).then_some(proof)) {
            Ok(events) if operator => (events, None),
            // A non-operator (fail closed) gets only the allowlisted fields.
            Ok(events) => (events.iter().map(member_event).collect(), None),
            Err(AgentReadError::Unavailable) => return Err(AgentReadError::Unavailable),
            Err(AgentReadError::Daemon(error)) if operator => (Vec::new(), Some(error)),
            Err(AgentReadError::Daemon(_)) => return Err(AgentReadError::Unavailable),
        };
    let provider = agent["provider"].as_str().unwrap_or_default();
    let kind = agent["endpoint_kind"].as_str().unwrap_or_default();
    let running: Vec<Value> = show["messages"]
        .as_array()
        .cloned()
        .unwrap_or_default()
        .iter()
        .filter(|m| m["state"].as_str() == Some("running"))
        // The operator keeps the bounded description; anyone else (fail
        // closed) gets ids, state and timing only.
        .map(|m| {
            if operator {
                running_json(m)
            } else {
                member_running_item(m)
            }
        })
        .collect();
    // CAD-2215: a fence is `attention` or an unreconciled `unknown` row, and a
    // scoped `agent_show` reports neither. A non-operator therefore gets
    // `null` (unavailable), never a fabricated `false`.
    let fenced = operator.then(|| {
        show["unknown"].as_i64().unwrap_or(0) > 0 || agent["state"].as_str() == Some("attention")
    });
    let (tasks, issues) = match show["task_bindings"].as_array() {
        Some(rows) => task_binding_view(rows),
        None if !operator => return Err(AgentReadError::Unavailable),
        None => legacy_task_view(state_dir, alias),
    };
    let (native_skills, native_tools) = if operator {
        let params_opt = agent.get("params").filter(|v| v.is_object());
        let skills_json = if registry::supports_per_agent_skills(provider, kind) {
            let configured_skills: Option<Vec<String>> = params_opt
                .and_then(|p| p.get("skills"))
                .and_then(Value::as_array)
                .map(|arr| {
                    arr.iter()
                        .filter_map(Value::as_str)
                        .map(str::to_string)
                        .collect()
                });
            // Loaded skill evidence comes strictly from runtime-reported
            // `loaded_skills` on the live session, never from installed files.
            let loaded_skills: Option<Vec<String>> = agent
                .get("loaded_skills")
                .and_then(Value::as_array)
                .map(|arr| {
                    arr.iter()
                        .filter_map(Value::as_str)
                        .map(str::to_string)
                        .collect()
                });
            let skills: Vec<Value> = crate::skill::bundled_catalog()
                .into_iter()
                .map(|mut item| {
                    let name = item["name"].as_str().unwrap_or_default().to_string();
                    let required = item["required"].as_bool().unwrap_or(false);
                    let enabled = required
                        || configured_skills
                            .as_ref()
                            .map(|list| list.iter().any(|s| s == &name))
                            .unwrap_or(true);
                    let loaded = loaded_skills
                        .as_ref()
                        .map(|list| list.iter().any(|s| s == &name));
                    item["enabled"] = json!(enabled);
                    item["loaded"] = json!(loaded);
                    item["applies"] = json!("next_launch");
                    item
                })
                .collect();
            json!(skills)
        } else {
            Value::Null
        };
        let tools = registry::native_tools_json(provider, kind, params_opt);
        (skills_json, json!(tools))
    } else {
        (Value::Null, Value::Null)
    };
    Ok(json!({
        "agent": agent,
        "queued": show["queued"],
        "unknown": show["unknown"],
        "running": running,
        "events": events,
        "events_error": events_error,
        "fenced": fenced,
        "recovery": match fenced {
            Some(true) => agent["error"].clone(),
            _ => Value::Null,
        },
        "resume": registry::resume_command(
            provider, kind,
            agent["thread_id"].as_str().unwrap_or_default(),
            agent["session_id"].as_str().unwrap_or_default(),
            agent["endpoint"].as_str().unwrap_or_default(),
        ),
        "tasks": tasks,
        "on": issues,
        "stats": show["stats"],
        "native_skills": native_skills,
        "native_tools": native_tools,
    }))
}

/// The drawer's `tasks` (the alias's non-terminal task ids, as
/// `agent_list` lists them) and `on` (distinct issues its tasks bind to,
/// first-seen order) from an `agent show` `task_bindings` array.
fn task_binding_view(rows: &[Value]) -> (Value, Vec<String>) {
    let mut tasks: Vec<Value> = Vec::new();
    let mut issues: Vec<String> = Vec::new();
    for row in rows {
        if let Some(id) = row["id"].as_str() {
            tasks.push(json!(id));
        }
        if let Some(issue) = row["issue"].as_str().filter(|i| !i.is_empty()) {
            if !issues.iter().any(|known| known == issue) {
                issues.push(issue.to_string());
            }
        }
    }
    (Value::Array(tasks), issues)
}

/// Pre-CAD-1221 daemons answer `agent show` without `task_bindings`: the
/// alias's ids come from the fleet's `agent_list` row and the issues from
/// the fleet's `job_list`. Only that daemon pays for the fleet reads.
fn legacy_task_view(state_dir: &Path, alias: &str) -> (Value, Vec<String>) {
    let tasks = client::rpc(state_dir, "agent_list", json!({}))
        .ok()
        .and_then(|l| {
            l["agents"]
                .as_array()
                .cloned()
                .unwrap_or_default()
                .into_iter()
                .find(|a| a["alias"].as_str() == Some(alias))
        })
        .map(|a| a["tasks"].clone())
        .unwrap_or(json!([]));
    let task_map = task_issue_map(state_dir);
    let mut issues: Vec<String> = Vec::new();
    for t in tasks.as_array().cloned().unwrap_or_default() {
        if let Some(binding) = t.as_str().and_then(|tid| task_map.get(tid)) {
            if !issues.contains(&binding.issue) {
                issues.push(binding.issue.clone());
            }
        }
    }
    (tasks, issues)
}

/// A board read block's route, by whether it is a read at all.
///
/// One impl per module's `Route` enum (`read_route_enums!`), so a block
/// cannot be copied without the check: [`read_admit`] runs it before any
/// guard or handler.
trait ReadRoute {
    fn is_read_route(&self) -> bool;
}

macro_rules! read_route_enums {
    ($($t:ty),* $(,)?) => {$(
        impl ReadRoute for $t {
            fn is_read_route(&self) -> bool {
                <$t>::is_read(*self)
            }
        }
    )*};
}

read_route_enums!(
    app_assistant::Route<'_>,
    app_contexts::Route<'_>,
    agent_access::Route<'_>,
    app_audiences::Route<'_>,
    app_records::Route<'_>,
    app_content::Route<'_>,
    connections::Route<'_>,
    credential_entry::Route<'_>,
    crm_send::Route,
    app_release::Route<'_>,
    app_runs::Route<'_>,
    routines::Route<'_>,
    social_publish::Route<'_>,
);

/// [`operator::admit_screen_read`] as the unit refusal [`read_admit`] takes
/// — the screen blocks discard the admitted caller, as they always did.
fn screen_read_only(
    request: &Request,
    state_dir: &Path,
    opts: &ServeOpts,
) -> std::result::Result<(), HttpResp> {
    operator::admit_screen_read(request, state_dir, opts).map(|_| ())
}

/// The caller's project scope for a read that names a project (CAD-2212).
/// `Ok(None)` is the operator, served unfiltered; `Ok(Some(set))` is any
/// other caller's readable projects; `Err` is the response to send.
fn project_read_scope(
    read_admission: Option<&operator::ReadAdmission>,
    request: &Request,
    pm: &Pm,
    state_dir: &Path,
    opts: &ServeOpts,
) -> std::result::Result<Option<std::collections::BTreeSet<String>>, HttpResp> {
    let Some(admission) = read_admission else {
        return Err(err_response(503, "read admission is missing"));
    };
    let actor = operator::read_actor(admission, request, state_dir, opts)?;
    Ok((actor != "operator").then(|| crate::project_policy::readable(pm, &actor)))
}

/// A project outside a non-operator caller's scope — absent or refused —
/// answers as unknown, in words that name no project (CAD-2212). The
/// handlers' own unknown-project error lists every registered key, so it
/// is kept for the operator only.
fn hidden_project(
    scope: Option<&std::collections::BTreeSet<String>>,
    key: &str,
) -> Option<HttpResp> {
    scope
        .is_some_and(|readable| !readable.contains(key))
        .then(|| err_response(404, "unknown project"))
}

/// The one admit sequence for a board read block: a route that matched a
/// write surface is `405`, the guard runs before the handler, and only an
/// admitted caller reaches it. `None` means no route matched and the
/// caller's chain continues; `Some` is the response to send.
fn read_admit<R: ReadRoute>(
    request: &mut Request,
    state_dir: &Path,
    opts: &ServeOpts,
    matched: Option<R>,
    admit: fn(&Request, &Path, &ServeOpts) -> std::result::Result<(), HttpResp>,
    handle: impl FnOnce(&mut Request, R) -> HttpResp,
) -> Option<HttpResp> {
    let route = matched?;
    if !route.is_read_route() {
        return Some(err_response(405, "method not allowed"));
    }
    if let Err(response) = admit(request, state_dir, opts) {
        return Some(response);
    }
    Some(handle(request, route))
}

/// A table read row's admission, chosen by its class (CAD-1696).
///
/// The read and write guards differ beyond the class name: a read never runs
/// the browser write guard, and `ScreenRead` admits a member where
/// `OperatorOnly` refuses one. A class with no read rule is refused rather
/// than admitted, so a read row cannot be declared with a write-only class.
fn table_read_guard(
    class: operator::RouteClass,
    request: &Request,
    state_dir: &Path,
    opts: &ServeOpts,
) -> std::result::Result<(), HttpResp> {
    match class {
        operator::RouteClass::OperatorOnly => {
            operator::admit_operator_read(request, state_dir, opts)
        }
        operator::RouteClass::ScreenRead => {
            operator::admit_screen_read(request, state_dir, opts).map(|_| ())
        }
        operator::RouteClass::AgentAllowed => {
            operator::admit_read(request, state_dir, opts).map(|_| ())
        }
        // `CallerScoped` means "the generic read gate is the whole guard": it
        // already admitted this request, and a second `admit_read` would only
        // repeat it. `endpoints::tests::only_the_agent_detail_row_is_gate_only`
        // pins that meaning to the one read row that relies on it.
        operator::RouteClass::CallerScoped => Ok(()),
        operator::RouteClass::Session
        | operator::RouteClass::RecipientToken
        | operator::RouteClass::Refused => Err(err_response(
            500,
            "this endpoint table row cannot be served as a read",
        )),
    }
}

/// Run one table read row: guard by class, then the row's handler
/// (CAD-1696). `None` means no read row matched and the chain continues.
fn read_dispatch(
    request: &mut Request,
    state_dir: &Path,
    pm_dir: &Path,
    opts: &ServeOpts,
    admission: Option<&operator::ReadAdmission>,
    bound: endpoints::Bound<'_>,
) -> HttpResp {
    let row = bound.endpoint;
    if let Err(response) = table_read_guard(row.class, request, state_dir, opts) {
        return response;
    }
    // A bound value that fails its validator answers the row's own refusal,
    // exactly as the write dispatcher does — never the handler.
    if let Some(response) = bound.invalid() {
        return response;
    }
    match row.id {
        endpoints::RouteId::WorkspaceList => {
            apps::workspace(request, state_dir, "app_workspace_list", None)
        }
        endpoints::RouteId::WorkspaceShow => {
            apps::workspace(request, state_dir, "app_workspace_show", bound.get("id"))
        }
        endpoints::RouteId::AutomaticUpdatesGet => {
            app_explorer::automatic_updates_get(state_dir, bound.get("id").unwrap_or_default())
        }
        endpoints::RouteId::MemberAccessGet => app_explorer::member_access_get(
            request,
            bound.get("id").unwrap_or_default(),
            state_dir,
            opts,
        ),
        endpoints::RouteId::AgentDetail => {
            let alias = bound.get("alias").unwrap_or_default();
            // The viewer verdict the OperatorOnly reads use: only the
            // operator's session (with peer proof) gets the saved job text.
            let operator = operator::admit_operator_read(request, state_dir, opts).is_ok();
            let Some(admission) = admission else {
                return err_response(503, "read admission is missing");
            };
            let proof = admission.relay_proof();
            match agent_detail(
                state_dir,
                alias,
                operator,
                &proof,
                #[cfg(test)]
                opts.agent_detail_show_hook.as_deref(),
            ) {
                Ok(mut detail) => {
                    #[cfg(test)]
                    if let Some(hook) = opts.agent_detail_read_hook.as_ref() {
                        hook(alias);
                    }
                    if operator {
                        if let Err(response) =
                            operator::admit_operator_read(request, state_dir, opts)
                        {
                            return response;
                        }
                    } else {
                        let actor = match operator::read_actor(admission, request, state_dir, opts)
                        {
                            Ok(actor) => actor,
                            Err(response) => return response,
                        };
                        let pm = match Pm::at(pm_dir) {
                            Ok(pm) => pm,
                            Err(_) => {
                                return err_response(503, "project task scope is unavailable")
                            }
                        };
                        let jobs = match readable_job_state(state_dir, &pm, &actor, &proof) {
                            Ok(jobs) => jobs,
                            Err(_) => {
                                return err_response(503, "project task scope is unavailable")
                            }
                        };
                        let scope = match member_agent_scope(state_dir, &proof) {
                            Ok(scope) => scope,
                            Err(_) => return err_response(503, "agent read scope is unavailable"),
                        };
                        let current_jobs = readable_job_state(state_dir, &pm, &actor, &proof);
                        let current_scope = member_agent_scope(state_dir, &proof);
                        if current_jobs
                            .as_ref()
                            .map(|current| current.fingerprint)
                            .ok()
                            != Some(jobs.fingerprint)
                            || current_scope.as_ref().ok() != Some(&scope)
                        {
                            return err_response(503, "agent read scope changed");
                        }
                        if !detail["agent"]["alias"]
                            .as_str()
                            .is_some_and(|target| scope.has_alias(target))
                        {
                            return err_response(404, "Unknown managed agent");
                        }
                        scope_member_agent_detail(&mut detail, &jobs.bindings);
                    }
                    json_response(detail)
                }
                Err(AgentReadError::Unavailable) => {
                    err_response(503, "agent read scope is unavailable")
                }
                Err(AgentReadError::Daemon(error)) => err_response(404, &error),
            }
        }
        endpoints::RouteId::AgentRoles => match client::rpc(state_dir, "agent_roles", json!({})) {
            Ok(roles) => json_response(roles),
            Err(error) => home::rpc_err(&error, "agent_roles"),
        },
        endpoints::RouteId::ArtifactRead => artifacts::read(
            request,
            state_dir,
            bound.get("artifact").unwrap_or_default(),
            bound.get("version").unwrap_or_default(),
        ),
        endpoints::RouteId::ArtifactVersions => artifacts::versions(
            request,
            state_dir,
            bound.get("artifact").unwrap_or_default(),
        ),
        endpoints::RouteId::ConversationsRead => {
            let install = bound.get("id").unwrap_or_default();
            threads::conversations(state_dir, crate::master::ALIAS, &|key: &str| {
                (key == "install").then(|| install.to_string())
            })
        }
        endpoints::RouteId::ProjectLifecycle => {
            let key = bound.get("key").unwrap_or_default();
            match Pm::at(pm_dir) {
                Ok(pm) => {
                    match crate::issue::write::project_lifecycle_checked(&pm, state_dir, key) {
                        Ok(out) => json_response(out),
                        Err(Error::Rejected(m)) if m.starts_with("no project ") => {
                            err_response(404, "unknown project")
                        }
                        Err(e) => err_response(503, &e.to_string()),
                    }
                }
                Err(error) => err_response(503, &error.to_string()),
            }
        }
        endpoints::RouteId::ProjectFinancialsGet => {
            let key = bound.get("key").unwrap_or_default();
            let actor = match admission.map(|a| operator::read_actor(a, request, state_dir, opts)) {
                Some(Ok(actor)) => actor,
                Some(Err(resp)) => return resp,
                None => return err_response(503, "read admission is missing"),
            };
            let pm = match Pm::at(pm_dir) {
                Ok(pm) => pm,
                Err(error) => return err_response(503, &error.to_string()),
            };
            if crate::issue::project::get(&pm.dir, key)
                .ok()
                .flatten()
                .is_none()
                || super::project_policy::refused(&pm, key, &actor)
            {
                return err_response(404, "unknown project");
            }
            match client::rpc(
                state_dir,
                "project_financials_summary",
                json!({ "project": key }),
            ) {
                Ok(out) => json_response(out),
                Err(e) => err_response(503, &e.to_string()),
            }
        }
        _ => err_response(500, "a write row reached the read dispatcher"),
    }
}

/// A board write waits this long for the one writer before answering
/// `resource_busy`: long enough for an ordinary write queued behind
/// another, short enough that a stuck request never queues the board.
pub(super) const WRITE_LOCK_WAIT: Duration = Duration::from_secs(5);

/// [`WRITE_LOCK`] with a deadline. `None` means another write still holds
/// it after `within`, so the caller answers a retryable refusal instead of
/// blocking its thread for the holder's whole daemon call. A poisoned lock
/// is recovered exactly as the blocking `lock()` did.
pub(super) fn acquire_write_lock(within: Duration) -> Option<MutexGuard<'static, ()>> {
    let deadline = Instant::now() + within;
    loop {
        match WRITE_LOCK.try_lock() {
            Ok(guard) => return Some(guard),
            Err(TryLockError::Poisoned(poisoned)) => return Some(poisoned.into_inner()),
            Err(TryLockError::WouldBlock) if Instant::now() >= deadline => return None,
            Err(TryLockError::WouldBlock) => std::thread::sleep(Duration::from_millis(10)),
        }
    }
}

/// Whether this request takes the board's one writer. Every method
/// `handle` treats as a write is serialized — `PUT` included, because the
/// wiki serves PUT writes — except the device sign-in exchange (CAD-777),
/// frame mount minting, mount token teardown, and closed screen-service calls
/// (`app_screens::service` acquires [`WRITE_LOCK`] only for mutating ops so
/// read-only screen queries do not contend with board writes; CAD-2534).
fn serialized_write(method: &Method, url: &str) -> bool {
    if !matches!(
        method,
        Method::Post | Method::Patch | Method::Delete | Method::Put
    ) {
        return false;
    }
    let raw_path = url.split('?').next().unwrap_or("");
    // Match `handle`'s percent-decoded path so encoded equivalents never take
    // the outer lock and spin on `app_screens::service_with_lock_wait`; malformed
    // escapes fail closed as serialized.
    let Some(path) = pct_decode(raw_path) else {
        return true;
    };
    !(method == &Method::Post
        && (matches!(
            path.as_str(),
            "/api/session/device/code"
                | "/api/session/device/poll"
                | "/api/app-screen-services/call"
        ) || app_screens::tool_revoke_route(&path)
            || matches!(
                endpoints::resolve("POST", &path).map(|b| b.endpoint.id),
                Some(endpoints::RouteId::Mount)
            )))
}

/// Run one write under [`WRITE_LOCK`]. The guard is dropped only after
/// `handle` returns, so no write can dispatch without it. `Some(request)`
/// means the writer stayed busy for `within`: the request is unanswered
/// and the caller refuses it (CAD-1658).
fn run_serialized_write(
    request: Request,
    state_dir: &Path,
    pm_dir: &Path,
    opts: &ServeOpts,
    dedicated: Option<&str>,
    within: Duration,
) -> Option<Request> {
    let Some(_guard) = acquire_write_lock(within) else {
        return Some(request);
    };
    handle(request, state_dir, pm_dir, opts, dedicated);
    None
}

/// The board's writer is still busy: transient, like a daemon `busy`
/// refusal (`busy_response`), so the client retries instead of failing.
pub(super) fn board_busy_response() -> HttpResp {
    let mut resp = coded_response(
        503,
        "resource_busy",
        "the board is finishing another write — retry shortly",
        None,
    );
    resp.add_header(Header::from_bytes("Retry-After", BUSY_RETRY_AFTER_SECS.to_string()).unwrap());
    resp
}

fn handle(
    mut request: Request,
    state_dir: &Path,
    pm_dir: &Path,
    opts: &ServeOpts,
    dedicated: Option<&str>,
) {
    // CAD-482: a seam-armed board honors the assertion headers; the
    // scope makes the asserted identity visible to attribution and to
    // the daemon calls this request relays. Absent headers, or absent
    // the seam, the real peer checks run unchanged. A malformed or
    // forged assertion refuses the request outright.
    let _seam_scope = match crate::test_seam::scope_headers(
        opts.seam.as_ref(),
        header_value(&request, crate::test_seam::AS_HEADER).as_deref(),
        header_value(&request, crate::test_seam::TOKEN_HEADER).as_deref(),
    ) {
        Ok(scope) => scope,
        Err(why) => {
            let _ = request.respond(err_response(403, &why));
            return;
        }
    };
    let method = request.method().clone();
    let head_only = method == Method::Head;
    let is_write = matches!(
        method,
        Method::Post | Method::Patch | Method::Delete | Method::Put
    );
    if !matches!(method, Method::Get | Method::Head) && !is_write {
        let _ = request.respond(err_response(405, "method not allowed"));
        return;
    }
    let host = request
        .headers()
        .iter()
        .find(|h| h.field.equiv("Host"))
        .map(|h| h.value.as_str().to_string())
        .unwrap_or_default();
    let at_entry_origin = credential_entry::accepts_host(opts, &host);
    if !host_allowed(&host, opts.port, &opts.allow_hosts) && !at_entry_origin {
        let _ = request.respond(err_response(421, "misdirected request — Host not allowed"));
        return;
    }
    let raw_url = request.url().to_string();
    let (raw_path, raw_query) = raw_url.split_once('?').unwrap_or((&raw_url, ""));
    let Some(path) = pct_decode(raw_path) else {
        let _ = request.respond(err_response(400, "malformed path"));
        return;
    };
    if path.contains("..") || path.contains('\0') {
        let _ = request.respond(err_response(400, "bad path"));
        return;
    }
    let query = |key: &str| -> Option<String> {
        raw_query.split('&').find_map(|kv| {
            let (k, v) = kv.split_once('=').unwrap_or((kv, ""));
            if k == key {
                pct_decode(v)
            } else {
                None
            }
        })
    };

    // Every value of a repeatable key — `tag=a&tag=b` and `tag=a,b` agree.
    let query_all = |key: &str| -> Vec<String> {
        raw_query
            .split('&')
            .filter_map(|kv| {
                let (k, v) = kv.split_once('=').unwrap_or((kv, ""));
                (k == key).then(|| pct_decode(v)).flatten()
            })
            .flat_map(|v| {
                v.split(',')
                    .filter(|s| !s.is_empty())
                    .map(str::to_string)
                    .collect::<Vec<_>>()
            })
            .collect()
    };

    let send = |req: Request, resp: HttpResp| send(req, resp, head_only);

    // CAD-1085: the ONE auth-only cross-origin exception. It is exact
    // path+method on the pinned origin, accepts only a configured Board
    // Origin and a strict form body, and never applies to the secret
    // session/submit routes (which require the entry Origin). It runs
    // before the generic write guard so the board-origin form can reach it.
    if is_write && path == credential_entry::AUTH_PATH {
        let response = credential_entry::authenticate(&mut request, state_dir, opts);
        send(request, response);
        return;
    }

    // CAD-1085: the trusted credential origin gate runs before every
    // handler and every body read. The entry page and its secret-bearing
    // session/submit/cancel routes exist only on the root-pinned origin;
    // the ordinary board 404s the page and refuses those writes with a
    // closed refusal, so a credential body is never collected there. On a
    // protected profile the legacy directly-typed connection bodies are
    // refused here too, before `read_body`.
    if let Some(response) = credential_entry::gate(&request, opts, &path, is_write) {
        send(request, response);
        return;
    }

    // CAD-786: the recipient's unsubscribe confirmation page — the
    // token in the path is the credential, so the page is answered
    // before every session gate, on any host this board serves. The
    // matching POST is handled as a `RecipientToken` write.
    if matches!(method, Method::Get) && path.starts_with("/unsubscribe/") {
        let response = match crm_send::unsubscribe_token(&path) {
            Some(token) => crm_send::unsubscribe_page(&token),
            None => err_response(404, "not found"),
        };
        send(request, response);
        return;
    }

    // CAD-526: a request that names this board's public host is on the
    // platform sign-in surface. `/__platform/*` is the contract's
    // reserved prefix; every other request needs the
    // `__Host-aos-board-session` the session endpoint mints — never the
    // local login flow (`operator::open` refuses `Origin::Public` too).
    let public_host = opts
        .public
        .as_ref()
        .is_some_and(|p| host.trim().eq_ignore_ascii_case(&p.host));
    // CAD-747: a hosted agent shares this network namespace and can dial
    // the board's loopback port (or the image's blind TCP relay) itself.
    // Host is therefore a surface selector, never proof of the Worker.
    // In public-only mode a local Host still cannot reach the board.
    // The separately pinned entry host has already passed its own narrower
    // route/origin gate above; it never enters the public board dispatcher.
    if opts.board_public_only && !public_host && !at_entry_origin {
        if matches!(method, Method::Get | Method::Head)
            && raw_path == "/api/health"
            && raw_query.is_empty()
        {
            send(
                request,
                json_response(json!({
                    "ok": true,
                    "build": crate::overview::BUILD_COMMIT,
                })),
            );
        } else {
            send(
                request,
                err_response(421, "hosted board requires its public Host"),
            );
        }
        return;
    }
    // Closed screen services use the SAME admitted HTTP peer proof as the
    // ordinary write dispatcher, on local and public surfaces. CAD-1537:
    // `call` is `ScreenRead` — a member or `--read-only` board caller is
    // held to the read allowlist; the SLOT routes stay OperatorOnly.
    if let Some(rpc) = app_screens::service_route(&path) {
        if method != Method::Post {
            send(request, err_response(405, "method not allowed"));
            return;
        }
        let caller = match operator::admit(&request, method.as_str(), &path, state_dir, opts) {
            Ok(caller) => caller,
            Err(response) => {
                send(request, response);
                return;
            }
        };
        let read_only = opts.read_only
            || matches!(&caller, Some(operator::Caller::Named(named)) if !named.operator);
        let (response, mutated) =
            app_screens::service(&mut request, state_dir, opts, rpc, read_only);
        if mutated {
            read_model::get(state_dir, pm_dir).invalidate();
        }
        send(request, response);
        return;
    }
    if public_host {
        if path.starts_with("/__platform/") {
            let resp = match (method.as_str(), path.as_str()) {
                ("GET" | "HEAD", "/__platform/login") => {
                    operator::platform_login(opts, raw_query, dedicated)
                }
                ("GET" | "HEAD", _) => operator::platform_read(&path, dedicated),
                ("POST", "/__platform/session") => {
                    operator::platform_session(&mut request, state_dir, opts, dedicated)
                }
                _ => operator::platform_unknown(),
            };
            send(request, resp);
            return;
        }
        // CAD-1019: `POST /api/cli/<verb>` — the container end of the
        // remote CLI (AOS-128's `/__platform/cli/call` forwards here).
        // The `wikienv_` bearer is the credential — cookie sessions
        // never satisfy it and it satisfies no other route — so the
        // family is diverted ahead of the session gates and the write
        // path's guards (its content-type/origin marks are the
        // platform relay's, not a browser's). The verb's own checks
        // run inside `cli_route::post`, before any body or handler.
        if let Some(tail) = path.strip_prefix("/api/cli/") {
            let resp = cli_route::post(&mut request, &method, tail, state_dir, pm_dir, opts);
            send(request, resp);
            return;
        }
        // CAD-1401: a `wikienv_` bearer on `/api/wiki/<tail>` is the wiki
        // envelope credential (the proxy's translated routes). Only that
        // bearer diverts here, ahead of the session and write gates; a
        // browser request has no such bearer and takes the unchanged path.
        if let Some(tail) = path.strip_prefix("/api/wiki/") {
            if wiki_envelope::is_envelope_request(&request) {
                let resp = wiki_envelope::handle(
                    &mut request,
                    &method,
                    tail,
                    &query,
                    state_dir,
                    pm_dir,
                    opts,
                );
                send(request, resp);
                return;
            }
        }
        // CAD-1380/AOS-216: `POST /api/assist/<verb>` — the container end of
        // the member-assistant surface (`/__platform/assistant/call`
        // forwards here). Same diversion point as `/api/cli/`: the
        // `wikienv_` assistant-envelope bearer is the only credential, and
        // it satisfies no other route. Verified + jti-consumed inside
        // `assist_route::post` before any handler.
        if let Some(tail) = path.strip_prefix("/api/assist/") {
            let resp = assist_route::post(&mut request, &method, tail, state_dir, pm_dir, opts);
            send(request, resp);
            return;
        }
        // CAD-1423: the platform delivery service. Diverted ahead of the cookie
        // gates; the daemon RPC verifies the platform proof before any business
        // check. A browser session never satisfies it.
        if let Some(tail) = path.strip_prefix("/api/internal/notifications/") {
            let resp = notify_service::post(&mut request, &method, tail, state_dir, opts);
            send(request, resp);
            return;
        }
        // CAD-1485: `/api/member-assistant/<verb>` — the member's own
        // browser chat. Cookie-facing twin of `/api/assist`: the public
        // session cookie is the credential, and the route mints a fresh
        // assistant envelope server-side (the AOS `board-authorize`
        // issuer) before running the same member dispatch. Diverted ahead
        // of the cookie gates alongside the assist family; the route's
        // own write_guard + verified-session check run inside.
        if let Some(tail) = path.strip_prefix("/api/member-assistant/") {
            let resp = member_assist::post(&mut request, &method, tail, state_dir, pm_dir, opts);
            send(request, resp);
            return;
        }
        // CAD-1412: the human-rooms family owns its own guards. It runs
        // before the generic write route so POST/DELETE reach its CSRF
        // header check and member-role rules, and it does not widen the
        // generic write gate for any other path.
        if let Some(rest) = path.strip_prefix("/api/human-threads") {
            if rest.is_empty() || rest.starts_with('/') {
                let resp = human_threads::dispatch(
                    &mut request,
                    &method,
                    &path,
                    raw_query,
                    state_dir,
                    opts,
                );
                send(request, resp);
                return;
            }
        }
        if is_write {
            let send_write = |req: Request, resp: HttpResp| {
                read_model::get(state_dir, pm_dir).invalidate();
                send(req, resp)
            };
            write_route(
                request,
                &method,
                &path,
                &query,
                state_dir,
                pm_dir,
                opts,
                &send_write,
            );
            return;
        }
    }

    if is_write {
        // The writer's next read must see its write (CAD-325): drop the
        // read model's daemon-side caches before the answer goes out.
        let send_write = |req: Request, resp: HttpResp| {
            read_model::get(state_dir, pm_dir).invalidate();
            send(req, resp)
        };
        write_route(
            request,
            &method,
            &path,
            &query,
            state_dir,
            pm_dir,
            opts,
            &send_write,
        );
        return;
    }

    // Every private API read is admitted before dispatch, including future
    // routes and streams. Local bootstrap/static files are public. The
    // screen document instead owns a one-use, live-session-bound capability.
    let private_api = path.starts_with("/api/")
        && !matches!(
            path.as_str(),
            "/api/meta" | "/api/health" | "/api/version" | "/api/protected-entry"
        )
        && app_screens::frame_route(&path).is_none();
    let public_read = public_host && !matches!(path.as_str(), "/api/health" | "/api/version");
    let read_admission = if private_api || public_read {
        match operator::admit_read(&request, state_dir, opts) {
            Ok(admission) => Some(admission),
            Err(resp) => {
                let resp = if public_host && resp.status_code().0 == 401 {
                    operator::session_bounce(&request, &path, opts, dedicated)
                } else {
                    resp
                };
                send(request, resp);
                return;
            }
        }
    } else {
        None
    };

    // A multi-segment tail under `/api/agents/` was the old arm's invalid
    // alias (`a/b` carries `/`) and answered 400 before any handler. The
    // table's single-segment row cannot bind it, so the answer is kept here.
    if let Some(tail) = path.strip_prefix("/api/agents/") {
        // CAD-1085: `/api/agents/<alias>/access` is one real bounded
        // subresource; every other multi-segment tail stays the old 400.
        if tail.contains('/') && agent_access::route(&path).is_none() {
            send(request, err_response(400, "bad agent alias"));
            return;
        }
    }

    // CAD-1696: a table read row answers from its own declaration, so the
    // board's reads and writes share one route authority. It runs after the
    // generic read gate above — the same place the arms it replaces ran — so
    // an unsigned caller still sees that gate's 401 (and, on the public host,
    // its session bounce) before any per-row role guard. A path the table does
    // not own falls through to the chain below, unchanged.
    if let Some(bound) = endpoints::resolve(method.as_str(), &path) {
        let response = read_dispatch(
            &mut request,
            state_dir,
            pm_dir,
            opts,
            read_admission.as_ref(),
            bound,
        );
        send(request, response);
        return;
    }

    // The catalogue proxy is a signed-in read: the container no longer serves
    // an anonymous directory. The browser must not be sent at the catalog
    // origin; loopback is this board's machine, which a tunneled viewer
    // cannot reach.
    if super::public_directory::is_public_catalog_route(&path) {
        if !matches!(method, Method::Get | Method::Head) {
            send(request, err_response(405, "method not allowed"));
            return;
        }
        let resp = super::public_directory::proxy_public_catalog(&path, raw_query);
        send(request, resp);
        return;
    }

    match path.as_str() {
        "/api/my-work" => {
            let Some(admission) = read_admission.as_ref() else {
                send(request, err_response(503, "read admission is missing"));
                return;
            };
            let response = my_work::get(&request, state_dir, pm_dir, opts, admission, raw_query);
            send(request, response);
        }
        p if p.starts_with("/api/my-work/issues/") => {
            let id = &p["/api/my-work/issues/".len()..];
            let Some(admission) = read_admission.as_ref() else {
                send(request, err_response(503, "read admission is missing"));
                return;
            };
            let response =
                my_work::get_issue(&request, state_dir, pm_dir, opts, admission, id, raw_query);
            send(request, response);
        }
        "/api/locale" => {
            let response = locale::get(&request, state_dir, opts);
            send(request, response);
        }
        "/api/time-zone" => {
            let response = time_zone::get(&request, state_dir, opts);
            send(request, response);
        }
        // What the SPA needs to render itself correctly for this
        // client: read-only mode, the actor this request would write
        // as, and the tailnet URL when sharing is armed. Build identity
        // rides too — the serving binary's, plus the daemon's when
        // reachable (`daemon_info` carries the running build, which is
        // the one deploy drift measures).
        "/api/meta" => {
            // CAD-1193: one shared read budget for every daemon fact
            // this courtesy answer needs (target 5 s end to end). A
            // dependency that cannot answer in it produces `null` —
            // unknown — never a granted role or a manufactured
            // sign-out. Writes are untouched: their guards keep the
            // full RPC bound.
            let budget = client::MetaBudget::fresh(client::MetaBudget::LIMIT);
            let session = operator::meta(&request, state_dir, opts, &budget);
            let signed_in = session.signed_in == Some(true);
            let daemon = budget
                .read(state_dir, "daemon_info", json!({}))
                .ok()
                .map(|info| MetaDaemon {
                    build_commit: info["build_commit"].clone(),
                    build_time: info["build_time"].clone(),
                    started_at: info["started_at"].clone(),
                });
            let (actor, tailnet_proof) = request_identity(&request, opts);
            let actor = if signed_in {
                actor
            } else {
                super::UI_ACTOR.to_string()
            };
            // CAD-432: may this client make the operator's board
            // decisions — the same proof those writes run. It walks
            // /proc, so it is computed only when asked (`?operator=1`,
            // once per page load), never on the 30 s poll.
            // `Some(true|false)` is the proven answer; `None` — a
            // dependency could not answer in budget — serializes as
            // `operator: null`, which the UI shows as unavailable,
            // never as a resolved non-operator.
            let operator = (signed_in
                && matches!(query("operator").as_deref(), Some("1" | "true")))
            .then(|| home::operator_viewer(&request, state_dir, opts, &budget))
            .flatten();
            // Display the same verified identity that attributes public
            // board writes, never a name supplied by request fields.
            // Public-origin sessions carry a verified user; every other
            // session is the operator's, matching `held_of`'s
            // attribution exactly.
            let actor = if session.session["origin"].as_str() == Some("public") {
                serde_json::from_value::<crate::operator_auth::BoardUser>(
                    session.session["user"].clone(),
                )
                .map(|user| user.actor())
                .unwrap_or(actor)
            } else {
                actor
            };
            let anonymous_reads_allowed =
                operator::anonymous_reads_on(opts, operator::request_origin_kind(&request, opts));
            send(
                request,
                json_response(
                    serde_json::to_value(MetaResponse {
                        read_only: opts.read_only,
                        anonymous_reads: anonymous_reads_allowed,
                        signed_in: session.signed_in,
                        hosted: session.hosted,
                        session: session.session,
                        login_hint: session.login_hint.to_string(),
                        device_login: session.device_login,
                        tab_signed_out: session.tab_signed_out,
                        actor,
                        tailnet_proof,
                        operator,
                        platform_account_configured: opts
                            .public
                            .as_ref()
                            .is_some_and(|board| board.issuer == "http://api.internal"),
                        tailnet_url: opts
                            .tailnet
                            .as_ref()
                            .map(|(dns, port)| tailnet_url(dns, *port)),
                        version: crate::overview::BUILD_VERSION.to_string(),
                        build_commit: crate::overview::BUILD_COMMIT.to_string(),
                        build_time: crate::overview::BUILD_TIME.to_string(),
                        daemon,
                        // CAD-446: the `gh` this board's sync runs, fixed at
                        // start; `null` when the board runs no sync.
                        delivery_sync: signed_in
                            .then(|| opts.delivery_sync.as_ref().map(|s| s.meta()))
                            .flatten(),
                    })
                    .expect("meta serializes"),
                ),
            );
        }
        // CAD-1085: the SPA's origin gate — where the trusted credential
        // form lives (root-pinned) and where this board is. Metadata only:
        // no request, credential or capability.
        "/api/protected-entry" => send(request, json_response(credential_entry::config_json(opts))),
        // CAD-561: the Update card's view and the draining banner.
        "/api/update" => send(request, updates::get(state_dir)),
        "/api/update/banner" => send(request, updates::banner_get(state_dir)),
        "/api/settings/model-defaults" => {
            send(request, model_defaults_get(state_dir, opts.read_only));
        }
        "/api/settings/agents" => match operator::admit_operator_read(&request, state_dir, opts) {
            Ok(()) => send(request, agent_settings_get(state_dir, opts.read_only)),
            Err(resp) => send(request, resp),
        },
        "/api/platform-account" => send(request, platform_account::get(opts)),
        // CAD-1393: operator-only reads of company templates and drafts.
        "/api/templates/list"
        | "/api/templates/show"
        | "/api/documents/show"
        | "/api/documents/export"
        | "/api/templates/sample" => {
            let route = business_templates::route(&path).expect("route listed above");
            match operator::admit_operator_read(&request, state_dir, opts) {
                Ok(()) => send(
                    request,
                    business_templates::handle_read(state_dir, route, raw_query),
                ),
                Err(resp) => send(request, resp),
            }
        }
        // CAD-1218: whether the shown head has an approval (drawer state).
        "/api/approvals/state" => {
            let resp = approvals::state(&request, state_dir, opts, raw_query);
            send(request, resp);
        }
        // CAD-615: the operator's master permission rules and pending
        // requests. The board relays over its own daemon connection, so
        // the HTTP peer is admitted here — the same operator proof as
        // the decision writes.
        // CAD-1374: the owner activity trail. The operator proof gates the
        // local path; a public-host request also carries its server-held
        // session, which the daemon re-checks as the owner role.
        "/api/activity" | "/api/activity/export" => {
            let method = if path == "/api/activity" {
                "activity_query"
            } else {
                "activity_export"
            };
            let resp = match activity_get(&request, state_dir, opts, raw_query, method) {
                Ok(resp) => resp,
                Err(resp) => resp,
            };
            send(request, resp);
        }
        "/api/master/permissions" => {
            if let Err(resp) = operator::admit_operator_read(&request, state_dir, opts) {
                send(request, resp);
            } else {
                let resp = match client::rpc(state_dir, "master_permission_list", json!({})) {
                    Ok(out) => json_response(out),
                    Err(e) => home::rpc_err(&e, "master_permission_list"),
                };
                send(request, resp);
            }
        }
        // The serving binary's build id and nothing else — cheap, and
        // unauthenticated like `/api/health`, so a tab whose stream is
        // stuck reconnecting can compare it against its own bundle's.
        "/api/version" => {
            send(
                request,
                json_response(json!({"build": crate::overview::BUILD_ID})),
            );
        }
        "/api/health" => {
            // Health probes are public, but the workspace projection is
            // not. Keep authenticated status chips truthful without
            // leaking tracker paths/counts to an unsigned probe.
            let admission = match operator::admit_read(&request, state_dir, opts) {
                Ok(admission) => Some(admission),
                Err(resp) if resp.status_code().0 == 401 => None,
                Err(resp) => {
                    send(request, resp);
                    return;
                }
            };
            let mut health = json!({
                "ok": true,
                "embedded": cfg!(feature = "ui"),
                "build": crate::overview::BUILD_COMMIT,
            });
            if let Some(admission) = admission {
                let pm = Pm::at(pm_dir).ok();
                // CAD-2212: the tracker path and workspace-wide totals are
                // the operator's. Anyone else counts only the projects
                // their policy admits; an unresolved caller or an
                // unreadable tracker gets no counts at all.
                let actor = operator::read_actor(&admission, &request, state_dir, opts).ok();
                let operator = actor.as_deref() == Some("operator");
                let counts = match (&pm, actor.as_deref()) {
                    (Some(pm), Some("operator")) => {
                        match (
                            project::list_checked(&pm.dir),
                            board::load_all(&pm.dir, None),
                        ) {
                            (Ok(projects), Ok(issues)) => Some((projects.len(), issues.len())),
                            _ => None,
                        }
                    }
                    // `readable` fails closed to an empty set on an
                    // unreadable tracker; check the listing so that case
                    // omits the counts instead of reporting zeros.
                    (Some(pm), Some(actor)) if project::list_checked(&pm.dir).is_ok() => {
                        let readable = crate::project_policy::readable(pm, actor);
                        board::load_all(&pm.dir, None).ok().map(|issues| {
                            let issues = issues
                                .iter()
                                .filter(|i| readable.contains(&i.project))
                                .count();
                            (readable.len(), issues)
                        })
                    }
                    _ => None,
                };
                let budget = client::MetaBudget::fresh(client::MetaBudget::READ_CAP);
                let daemon = if budget.read(state_dir, "health", json!({})).is_ok() {
                    "reachable"
                } else {
                    "unreachable"
                };
                if operator {
                    health["pm_dir"] = json!(pm.as_ref().map(|pm| &pm.dir));
                }
                health["pm_present"] = json!(pm.is_some());
                if let Some((projects, issues)) = counts {
                    health["projects"] = json!(projects);
                    health["issues"] = json!(issues);
                }
                health["daemon"] = json!(daemon);
            }
            send(request, json_response(health));
        }
        "/api/setup" => {
            // Refused before anything runs: no probe for a viewer.
            let resp = match setup_refusal(&request, opts) {
                Some(refused) => refused,
                None => {
                    let fresh = matches!(query("fresh").as_deref(), Some("1" | "true"));
                    setup_get(state_dir, pm_dir, opts.port, fresh)
                }
            };
            send(request, resp);
        }
        "/api/overview" => {
            let mut overview = read_model::get(state_dir, pm_dir).overview();
            // CAD-446: a page view asks for a delivery sync (bounded,
            // never during a back-off) and shows the sync's problem.
            if let Some(sync) = &opts.delivery_sync {
                sync.nudge();
                let now = std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .map(|d| d.as_secs() as i64)
                    .unwrap_or(0);
                if let Some(needs) = overview["needs_me"].as_array_mut() {
                    needs.extend(sync.needs_rows(now));
                }
                // CAD-574: the sync rows are appended after the build —
                // the dismissal filter runs again over the union so a
                // sync row is suppressible like any other.
                let dismissed = crate::needs_dismiss::dismissed(state_dir);
                if !dismissed.is_empty() {
                    if let Some(needs) = overview["needs_me"].as_array_mut() {
                        let kept = crate::needs_dismiss::filter_rows(
                            std::mem::take(needs),
                            &dismissed,
                            now,
                        );
                        *needs = kept;
                    }
                }
            }
            let actor = match read_admission
                .as_ref()
                .map(|a| operator::read_actor(a, &request, state_dir, opts))
            {
                Some(Ok(actor)) => actor,
                Some(Err(resp)) => {
                    send(request, resp);
                    return;
                }
                None => {
                    send(request, err_response(503, "read admission is missing"));
                    return;
                }
            };
            match Pm::at(pm_dir) {
                Ok(pm) => {
                    let mut readable = super::project_policy::readable(&pm, &actor);
                    let list = match project::list(&pm.dir) {
                        Ok(list) => list,
                        Err(e) => {
                            send(request, err_response(503, &e.to_string()));
                            return;
                        }
                    };
                    for proj in list {
                        if proj.archived {
                            readable.remove(&proj.key);
                        }
                    }
                    super::project_policy::retain_overview(&mut overview, &readable);
                    if actor == "operator"
                        && operator::admit_operator_read(&request, state_dir, opts).is_ok()
                    {
                        if let Ok(res) = crate::client::rpc(state_dir, "routine_list", json!({})) {
                            let waiting: Vec<Value> = res["routines"]
                                .as_array()
                                .map(|rows| {
                                    rows.iter()
                                        .filter(|r| {
                                            matches!(
                                                r["status"].as_str(),
                                                Some("waiting_approval" | "repoint_required")
                                            )
                                        })
                                        .cloned()
                                        .collect()
                                })
                                .unwrap_or_default();
                            if !waiting.is_empty() {
                                overview["routine_needs"] = json!(waiting);
                            }
                            let proposals: Vec<Value> = res["staged_proposals"]
                                .as_array()
                                .map(|rows| {
                                    rows.iter()
                                        .filter(|p| p["state"].as_str() == Some("pending"))
                                        .cloned()
                                        .collect()
                                })
                                .unwrap_or_default();
                            if !proposals.is_empty() {
                                overview["routine_proposals"] = json!(proposals);
                            }
                            let step_holds: Vec<Value> =
                                res["waiting_runs"].as_array().cloned().unwrap_or_default();
                            if !step_holds.is_empty() {
                                overview["routine_step_holds"] = json!(step_holds);
                            }
                        }
                    } else if actor != "operator" {
                        let proof = read_admission
                            .as_ref()
                            .expect("private read admission")
                            .relay_proof();
                        overview["monitoring"] =
                            match readable_task_bindings(state_dir, &pm, &actor, &proof) {
                                Ok(bindings) => {
                                    let allowed = bindings.into_keys().collect::<HashSet<_>>();
                                    let mut relay = json!({});
                                    proof.attach(&mut relay);
                                    crate::overview::monitoring_for_tasks(
                                        state_dir, &allowed, &relay,
                                    )
                                }
                                Err(_) => crate::overview::monitoring_unavailable(
                                    "project task scope is unavailable",
                                ),
                            };
                    }
                    send(request, json_response(overview));
                }
                Err(e) => send(request, err_response(503, &e.to_string())),
            }
        }
        "/api/projects" => match Pm::at(pm_dir) {
            Ok(pm) => {
                let actor = match read_admission
                    .as_ref()
                    .map(|a| operator::read_actor(a, &request, state_dir, opts))
                {
                    Some(Ok(actor)) => actor,
                    Some(Err(resp)) => {
                        send(request, resp);
                        return;
                    }
                    None => {
                        send(request, err_response(503, "read admission is missing"));
                        return;
                    }
                };
                // AOS-274: a project this caller may not read contributes
                // no row, and no issue count, to the listing.
                let readable = super::project_policy::readable(&pm, &actor);
                let model = read_model::get(state_dir, pm_dir);
                let mut payload = if query("archived").as_deref() == Some("1") {
                    model.archived_projects(&pm)
                } else {
                    model.projects(&pm)
                };
                if let Some(rows) = payload.get_mut("projects").and_then(|v| v.as_array_mut()) {
                    rows.retain(|row| {
                        row.get("key")
                            .and_then(|k| k.as_str())
                            .is_some_and(|key| readable.contains(key))
                    });
                }
                send(request, json_response(payload));
            }
            Err(e) => send(request, err_response(503, &e.to_string())),
        },
        "/api/issues" => match Pm::at(pm_dir) {
            Ok(pm) => {
                let filter = query("project");
                if let Some(p) = &filter {
                    if !model::valid_key(p) {
                        send(request, err_response(400, "bad project key"));
                        return;
                    }
                }
                // The same slices as `issue ls`: tag (all of — the
                // grammar's exception), every other key any-of over
                // repeated/comma values, open=1.
                let slice = board::Filter {
                    tags: query_all("tag"),
                    epics: query_all("epic"),
                    owners: query_all("owner"),
                    statuses: query_all("status"),
                    components: query_all("component"),
                    priorities: query_all("priority"),
                    types: query_all("type"),
                    milestones: query_all("milestone"),
                    plans: query_all("plan"),
                    open: query("open").is_some_and(|v| v == "1" || v == "true"),
                };
                if let Err(e) = slice.validate() {
                    send(request, err_response(400, &e.to_string()));
                    return;
                }
                let actor = match read_admission
                    .as_ref()
                    .map(|a| operator::read_actor(a, &request, state_dir, opts))
                {
                    Some(Ok(actor)) => actor,
                    Some(Err(resp)) => {
                        send(request, resp);
                        return;
                    }
                    None => {
                        send(request, err_response(503, "read admission is missing"));
                        return;
                    }
                };
                // AOS-274: filter before the slice and the card, so a
                // restricted project contributes no row or count.
                let readable = super::project_policy::readable(&pm, &actor);
                let want_archived = query("archived").as_deref() == Some("1");
                let archived_keys: HashSet<String> = match project::list(&pm.dir) {
                    Ok(list) => list
                        .into_iter()
                        .filter(|p| p.archived)
                        .map(|p| p.key)
                        .collect(),
                    Err(e) => {
                        send(request, err_response(503, &e.to_string()));
                        return;
                    }
                };
                // Active project boards slice the same authorized view as the
                // workspace board. Deriving from one project first loses
                // cross-project blockers, parents, and children.
                let derivation_project = if want_archived {
                    filter.as_deref()
                } else {
                    None
                };
                let model = read_model::get(state_dir, pm_dir);
                let read = if actor == "operator" {
                    model.board(&pm, derivation_project)
                } else {
                    let Some(admission) = read_admission.as_ref() else {
                        send(request, err_response(503, "read admission is missing"));
                        return;
                    };
                    let proof = admission.relay_proof();
                    match readable_member_board(state_dir, &pm, &actor, &proof, derivation_project)
                    {
                        Ok(read) => read,
                        Err(_) => {
                            send(
                                request,
                                err_response(503, "member read scope is unavailable"),
                            );
                            return;
                        }
                    }
                };
                let show_archived = want_archived && filter.is_some();
                let selected = read.views.iter().filter(|v| {
                    filter.as_deref().is_none_or(|p| v.issue.project == p)
                        && readable.contains(&v.issue.project)
                        && archived_keys.contains(&v.issue.project) == show_archived
                        && slice.matches(v)
                });
                let by_id = if filter.is_some() && !want_archived {
                    // Card work fields look up their parent and direct children
                    // only. Avoid cloning every workspace ID on a scoped read.
                    let mut related = HashSet::new();
                    for view in selected.clone() {
                        related.extend(view.issue.front.parent.as_deref());
                        related.extend(view.children.iter().map(String::as_str));
                    }
                    if related.is_empty() {
                        HashMap::new()
                    } else {
                        read.views
                            .iter()
                            .filter(|v| related.contains(v.issue.front.id.as_str()))
                            .map(|v| (v.issue.front.id.clone(), v))
                            .collect()
                    }
                } else {
                    read.by_id()
                };
                let ctx = read.ctx(&by_id);
                let body = cadence_core::board_api::IssuesResponse {
                    issues: selected.map(|v| read.card_item(&ctx, v)).collect(),
                    freshness: read.freshness.clone(),
                };
                send(
                    request,
                    json_response(serde_json::to_value(body).expect("issues serialize")),
                );
            }
            Err(e) => send(request, err_response(503, &e.to_string())),
        },
        // `GET /api/epics?project=` — issues with children and their
        // children's progress; the payload `issue epic ls --json` prints.
        "/api/epics" => match Pm::at(pm_dir) {
            Ok(pm) => {
                let filter = query("project");
                if filter.as_ref().is_some_and(|p| !model::valid_key(p)) {
                    send(request, err_response(400, "bad project key"));
                    return;
                }
                // Every project loads so cross-project children count, so
                // the caller's readable set is applied to the view slice
                // first: a restricted project contributes no epic, child
                // or count.
                let actor = match read_admission
                    .as_ref()
                    .map(|a| operator::read_actor(a, &request, state_dir, opts))
                {
                    Some(Ok(actor)) => actor,
                    Some(Err(resp)) => {
                        send(request, resp);
                        return;
                    }
                    None => {
                        send(request, err_response(503, "read admission is missing"));
                        return;
                    }
                };
                let read = if actor == "operator" {
                    read_model::get(state_dir, pm_dir).board(&pm, None)
                } else {
                    let Some(admission) = read_admission.as_ref() else {
                        send(request, err_response(503, "read admission is missing"));
                        return;
                    };
                    match readable_member_board(
                        state_dir,
                        &pm,
                        &actor,
                        &admission.relay_proof(),
                        None,
                    ) {
                        Ok(read) => read,
                        Err(_) => {
                            send(
                                request,
                                err_response(503, "member read scope is unavailable"),
                            );
                            return;
                        }
                    }
                };
                let readable = super::project_policy::readable(&pm, &actor);
                let visible: Vec<&crate::issue::board::View> = read
                    .views
                    .iter()
                    .filter(|v| readable.contains(&v.issue.project))
                    .collect();
                send(
                    request,
                    json_response(json!({
                        "epics": crate::issue::work::epics_json(
                            &pm.dir,
                            &visible,
                            filter.as_deref(),
                            crate::issue::time::now_epoch(),
                            &read.approvals,
                        ),
                    })),
                );
            }
            Err(e) => send(request, err_response(503, &e.to_string())),
        },
        "/api/milestones" => {
            let Some(admission) = read_admission.as_ref() else {
                send(request, err_response(503, "read admission is missing"));
                return;
            };
            let actor = match operator::read_actor(admission, &request, state_dir, opts) {
                Ok(actor) => actor,
                Err(response) => {
                    send(request, response);
                    return;
                }
            };
            let response = stages::milestones(
                state_dir,
                pm_dir,
                query("project").as_deref(),
                &actor,
                &admission.relay_proof(),
            );
            send(request, response);
        }
        "/api/agents" => {
            // CAD-1767: running-message text is the operator's; anyone else
            // (fail closed) gets the allowlisted rows.
            let operator = operator::admit_operator_read(&request, state_dir, opts).is_ok();
            let mut payload = read_model::get(state_dir, pm_dir).agents();
            if !operator {
                let actor = match read_admission
                    .as_ref()
                    .map(|admission| operator::read_actor(admission, &request, state_dir, opts))
                {
                    Some(Ok(actor)) => actor,
                    Some(Err(response)) => {
                        send(request, response);
                        return;
                    }
                    None => {
                        send(request, err_response(503, "read admission is missing"));
                        return;
                    }
                };
                let proof = read_admission
                    .as_ref()
                    .expect("private read admission")
                    .relay_proof();
                let scope = match member_agent_scope(state_dir, &proof) {
                    Ok(scope) => scope,
                    Err(_) => {
                        send(
                            request,
                            err_response(503, "agent read scope is unavailable"),
                        );
                        return;
                    }
                };
                let bindings = match Pm::at(pm_dir)
                    .and_then(|pm| readable_task_bindings(state_dir, &pm, &actor, &proof))
                {
                    Ok(bindings) => bindings,
                    Err(_) => {
                        send(
                            request,
                            err_response(503, "project task scope is unavailable"),
                        );
                        return;
                    }
                };
                restrict_member_agent_rows(&mut payload, &scope);
                scope_member_agents(&mut payload, &bindings, &scope);
            }
            send(request, json_response(payload))
        }
        // CAD-546: the `local` platform's outbox — an operator-only
        // read, the same proof the board's operator write routes take.
        "/api/outbox" => {
            let resp = home::outbox(&request, state_dir, opts, query("effect_id"));
            send(request, resp);
        }
        "/api/memories" => match Pm::at(pm_dir) {
            Ok(pm) => {
                // The `memory ls` grammar: keys repeat and comma-join
                // (any-of), different keys AND.
                let project = query_all("project");
                let status = query_all("status");
                let kind = query_all("type");
                let component = query_all("component");
                let paths = query_all("path");
                if let Err(e) = crate::filter::check_set("status", &status, crate::memory::STATUSES)
                    .and_then(|_| crate::filter::check_set("type", &kind, crate::memory::TYPES))
                {
                    send(request, err_response(400, &e.to_string()));
                    return;
                }
                let actor = match read_admission
                    .as_ref()
                    .map(|a| operator::read_actor(a, &request, state_dir, opts))
                {
                    Some(Ok(actor)) => actor,
                    Some(Err(resp)) => {
                        send(request, resp);
                        return;
                    }
                    None => {
                        send(request, err_response(503, "read admission is missing"));
                        return;
                    }
                };
                let readable = super::project_policy::readable(&pm, &actor);
                let projects = project::list(&pm.dir).unwrap_or_default();
                let mut mems = Vec::new();
                let mut errors = Vec::new();
                for selected in projects.iter().filter(|p| readable.contains(&p.key)) {
                    let (project_memories, project_errors) =
                        crate::memory::load_project_report(&pm.dir, &selected.key);
                    mems.extend(project_memories);
                    errors.extend(project_errors);
                }
                let payload: Vec<Value> =
                    mems.iter()
                        .filter(|m| {
                            let scope = &m.front.scope;
                            crate::filter::any_of(&project, Some(m.project.as_str()))
                                && crate::filter::any_of(&status, Some(m.front.status.as_str()))
                                && crate::filter::any_of(&kind, Some(m.front.kind.as_str()))
                                && (component.is_empty()
                                    || scope.project
                                    || scope.components.iter().any(|c| component.contains(c)))
                                && (paths.is_empty()
                                    || scope.project
                                    || scope.paths.iter().any(|g| {
                                        paths.iter().any(|p| crate::memory::glob_match(g, p))
                                    }))
                        })
                        .map(|m| {
                            let fresh = crate::memory::Freshness::among(&projects, &m.project);
                            crate::memory::card_json(m, &fresh)
                        })
                        .collect();
                send(
                    request,
                    json_response(json!({
                        "memories": payload,
                        "memory_errors": errors,
                    })),
                );
            }
            Err(e) => send(request, err_response(503, &e.to_string())),
        },
        "/api/stream" => {
            if head_only {
                send(request, err_response(405, "stream is GET only"));
            } else {
                let admission = read_admission.expect("private stream admission");
                let actor = match operator::read_actor(&admission, &request, state_dir, opts) {
                    Ok(actor) => actor,
                    Err(resp) => {
                        send(request, resp);
                        return;
                    }
                };
                // A signed member's stream is projected per reader: every
                // caller the project policy can describe gets live updates for
                // what it may read, and a caller it cannot describe (or a
                // tracker that cannot be checked) is refused before the head.
                let operator = operator::admit_operator_read(&request, state_dir, opts).is_ok();
                if !operator && !super::stream::member_stream_available(pm_dir, &actor) {
                    send(
                        request,
                        err_response(403, "live updates are unavailable for this reader"),
                    );
                    return;
                }
                stream_events(
                    request,
                    state_dir,
                    pm_dir,
                    admission,
                    operator,
                    &actor,
                    #[cfg(test)]
                    opts.member_stream_batch_hook.as_deref(),
                );
            }
        }
        _ => {
            // The wiki reads (CAD-580): the request's caller — session,
            // named member, attributed agent — rides `wiki_as`; a caller
            // the board cannot attribute is refused before the daemon
            // sees it. Blob pages stream `.blobs/<sha>` with ranges.
            if let Some(tail) = path.strip_prefix("/api/wiki/") {
                let resp = wiki::read(&request, tail, &query, state_dir, pm_dir, opts);
                send(request, resp);
                return;
            }
            // A selected project's bounded, tracked-document context. The
            // project key is resolved through the PM registry before any repo
            // path is touched; no request value becomes a filesystem path.
            if let Some(tail) = path.strip_prefix("/api/projects/") {
                let mut segs = tail.split('/');
                let key = segs.next().unwrap_or_default();
                let sub = segs.next();
                // `/api/projects/<key>/policy` (CAD-1950) — the recorded
                // access policy the Settings section renders. Absent policy
                // and workspace-visible are different records, so `recorded`
                // says which this is; the page must not show one as the other.
                if sub == Some("policy") && segs.next().is_none() {
                    if !model::valid_key(key) {
                        send(request, err_response(400, "bad project key"));
                        return;
                    }
                    let actor = match read_admission
                        .as_ref()
                        .map(|a| operator::read_actor(a, &request, state_dir, opts))
                    {
                        Some(Ok(actor)) => actor,
                        Some(Err(resp)) => {
                            send(request, resp);
                            return;
                        }
                        None => {
                            send(request, err_response(503, "read admission is missing"));
                            return;
                        }
                    };
                    match Pm::at(pm_dir) {
                        Ok(pm) => match project::list(&pm.dir) {
                            Ok(projects) => match projects.iter().find(|p| p.key == key) {
                                Some(selected) => {
                                    // AOS-274: a restricted project answers
                                    // like an absent one, so the refusal does
                                    // not name what it is hiding.
                                    if super::project_policy::refused(&pm, &selected.key, &actor) {
                                        send(request, err_response(404, "unknown project"));
                                        return;
                                    }
                                    let policy = selected.policy.clone();
                                    send(
                                        request,
                                        json_response(json!({
                                            "project": selected.key,
                                            "recorded": policy.is_some(),
                                            "policy": policy,
                                            "private_available":
                                                crate::issue::write::private_available(),
                                        })),
                                    )
                                }
                                None => send(request, err_response(404, "unknown project")),
                            },
                            Err(error) => send(request, err_response(503, &error.to_string())),
                        },
                        Err(error) => send(request, err_response(503, &error.to_string())),
                    }
                    return;
                }
                if sub == Some("context") && segs.next().is_none() {
                    if !model::valid_key(key) {
                        send(request, err_response(400, "bad project key"));
                        return;
                    }
                    let (role, expected_revision) = match context_query(raw_query) {
                        Ok(query) => query,
                        Err(error) => {
                            send(request, err_response(400, error));
                            return;
                        }
                    };
                    match Pm::at(pm_dir) {
                        Ok(pm) => match project::list(&pm.dir) {
                            Ok(projects) => match projects.iter().find(|p| p.key == key) {
                                Some(selected) => {
                                    let actor = match read_admission
                                        .as_ref()
                                        .map(|a| operator::read_actor(a, &request, state_dir, opts))
                                    {
                                        Some(Ok(actor)) => actor,
                                        Some(Err(resp)) => {
                                            send(request, resp);
                                            return;
                                        }
                                        None => {
                                            send(
                                                request,
                                                err_response(503, "read admission is missing"),
                                            );
                                            return;
                                        }
                                    };
                                    // AOS-274: a restricted project answers
                                    // like an absent one, with no bundle.
                                    if super::project_policy::refused(&pm, &selected.key, &actor) {
                                        send(request, err_response(404, "unknown project"));
                                        return;
                                    }
                                    send(
                                        request,
                                        json_response(context::bundle(
                                            &pm,
                                            selected,
                                            role.as_deref(),
                                            expected_revision.as_deref(),
                                        )),
                                    )
                                }
                                None => send(request, err_response(404, "unknown project")),
                            },
                            Err(error) => send(request, err_response(503, &error.to_string())),
                        },
                        Err(error) => send(request, err_response(503, &error.to_string())),
                    }
                    return;
                }
                // `/api/projects/<key>/workflows[/<name>/preview]` — the
                // project's workflow templates beside PROJECT.md (CAD-496).
                if let Some(read) = workflows::read_route(&path) {
                    let pm = match Pm::at(pm_dir) {
                        Ok(pm) => pm,
                        Err(e) => {
                            send(request, err_response(503, &e.to_string()));
                            return;
                        }
                    };
                    let scope = match project_read_scope(
                        read_admission.as_ref(),
                        &request,
                        &pm,
                        state_dir,
                        opts,
                    ) {
                        Ok(scope) => scope,
                        Err(resp) => {
                            send(request, resp);
                            return;
                        }
                    };
                    let resp = hidden_project(scope.as_ref(), read.project())
                        .unwrap_or_else(|| workflows::read(&pm, state_dir, &query, read));
                    send(request, resp);
                    return;
                }
            }
            // CAD-1006: the nonce-consumed frame document — exact prefix,
            // ordered before every `/api/app-installations/` arm. The
            // nonce is the SOLE authority relayed to `app_screen_consume`
            // (peer guard + burned cap + stored-session liveness + digest/
            // approval re-proof), so it deliberately does NOT run
            // `admit_operator_read`.
            if let Some(nonce) = app_screens::frame_route(&path) {
                let response = app_screens::frame(&request, state_dir, opts, nonce);
                send(request, response);
                return;
            }
            // CAD-1110: the approved app's chat descriptor — the install
            // id is the path's only, the operator proof is the sibling
            // reads', and every non-found case is one 404.
            if let Some(install) = app_chat::route(&path) {
                if let Err(response) = operator::admit_operator_read(&request, state_dir, opts) {
                    send(request, response);
                    return;
                }
                send(request, app_chat::handle(state_dir, install));
                return;
            }
            if let Some(response) = read_admit(
                &mut request,
                state_dir,
                opts,
                app_assistant::route(&path),
                operator::admit_operator_read,
                |req, route| app_assistant::handle(req, state_dir, route, raw_query),
            ) {
                send(request, response);
                return;
            }
            // CAD-1177: operator read of retained standalone tool receipts
            // for one installation — same operator-read gate as app reads.
            if app_screens::tool_results_route(&path) {
                if method != Method::Get {
                    send(request, err_response(405, "method not allowed"));
                    return;
                }
                if let Err(response) = operator::admit_operator_read(&request, state_dir, opts) {
                    send(request, response);
                    return;
                }
                let response = app_screens::tool_results(&request, state_dir);
                send(request, response);
                return;
            }
            // CAD-1537: a member's screen needs the context receipt.
            if let Some(response) = read_admit(
                &mut request,
                state_dir,
                opts,
                app_contexts::route(&path),
                screen_read_only,
                |req, route| app_contexts::handle(req, state_dir, route, false),
            ) {
                send(request, response);
                return;
            }
            if let Some(response) = read_admit(
                &mut request,
                state_dir,
                opts,
                app_audiences::route(&path),
                operator::admit_operator_read,
                |req, route| app_audiences::handle(req, state_dir, route, false),
            ) {
                send(request, response);
                return;
            }
            if let Some(response) = read_admit(
                &mut request,
                state_dir,
                opts,
                app_records::route(&path),
                operator::admit_operator_read,
                |req, route| {
                    app_records::handle(
                        req,
                        state_dir,
                        route,
                        false,
                        operator::PublicRelay::NotPublic,
                    )
                },
            ) {
                send(request, response);
                return;
            }
            if let Some(response) = read_admit(
                &mut request,
                state_dir,
                opts,
                app_content::route(&path),
                operator::admit_operator_read,
                |req, route| {
                    app_content::handle(
                        req,
                        state_dir,
                        route,
                        false,
                        operator::PublicRelay::NotPublic,
                    )
                },
            ) {
                send(request, response);
                return;
            }
            if let Some(response) = read_admit(
                &mut request,
                state_dir,
                opts,
                connections::route(&path),
                operator::admit_operator_read,
                |req, route| connections::handle(req, state_dir, route, false),
            ) {
                send(request, response);
                return;
            }
            if let Some(response) = read_admit(
                &mut request,
                state_dir,
                opts,
                credential_entry::route(&path),
                operator::admit_operator_read,
                |req, route| credential_entry::handle_read(req, state_dir, opts, route),
            ) {
                send(request, response);
                return;
            }
            if let Some(response) = read_admit(
                &mut request,
                state_dir,
                opts,
                routines::route(&path),
                operator::admit_operator_read,
                |_req, route| routines::handle_read(state_dir, route, raw_query),
            ) {
                send(request, response);
                return;
            }
            if let Some(response) = read_admit(
                &mut request,
                state_dir,
                opts,
                agent_access::route(&path),
                operator::admit_operator_read,
                |_req, route| agent_access::handle(state_dir, route),
            ) {
                send(request, response);
                return;
            }
            if let Some(response) = read_admit(
                &mut request,
                state_dir,
                opts,
                crm_send::route(&path),
                operator::admit_operator_read,
                |_, route| crm_send::handle_read(state_dir, route, &query),
            ) {
                send(request, response);
                return;
            }
            if let Some(response) = read_admit(
                &mut request,
                state_dir,
                opts,
                app_release::route(&path),
                operator::admit_operator_read,
                |req, route| {
                    let relay = operator::public_relay(req, opts);
                    app_release::handle_with_relay(req, state_dir, route, false, relay, opts)
                },
            ) {
                send(request, response);
                return;
            }
            if let Some(response) = read_admit(
                &mut request,
                state_dir,
                opts,
                app_runs::route(&path),
                operator::admit_operator_read,
                |req, route| app_runs::handle(req, state_dir, route, false, opts),
            ) {
                send(request, response);
                return;
            }
            if let Some(response) = read_admit(
                &mut request,
                state_dir,
                opts,
                social_publish::route(&path),
                operator::admit_operator_read,
                |req, route| social_publish::handle(req, state_dir, route, false),
            ) {
                send(request, response);
                return;
            }
            // CAD-1129: the apps Explorer — `/api/app-catalog`,
            // `/api/app-home`, `/api/app-favorites`, `/api/app-requests`.
            // Member-capable reads ride `board_caller` like `/api/wiki`;
            // the daemon re-proves `member_as` before a member row leaves.
            if path == "/api/app-catalog"
                || path.starts_with("/api/app-catalog/")
                || path == "/api/app-home"
                || path == "/api/app-favorites"
                || path == "/api/app-requests"
            {
                let response = app_explorer::read(&request, &path, &query, state_dir, opts);
                send(request, response);
                return;
            }
            // `/api/apps[/<project>/<name>[/runs|/outputs]]` — installed
            // apps: the list, or one app's guide, workflows, rubrics,
            // bindings and doctor findings, its runs and its outputs
            // (CAD-557, CAD-563).
            if let Some(read) = apps::read_route(&path) {
                let pm = match Pm::at(pm_dir) {
                    Ok(pm) => pm,
                    Err(e) => {
                        send(request, err_response(503, &e.to_string()));
                        return;
                    }
                };
                let scope = match project_read_scope(
                    read_admission.as_ref(),
                    &request,
                    &pm,
                    state_dir,
                    opts,
                ) {
                    Ok(scope) => scope,
                    Err(resp) => {
                        send(request, resp);
                        return;
                    }
                };
                // `?project=` names a project on the list route too.
                let named = read
                    .project()
                    .map(str::to_string)
                    .or_else(|| query("project"));
                let resp = named
                    .and_then(|key| hidden_project(scope.as_ref(), &key))
                    .unwrap_or_else(|| {
                        apps::read(&request, &pm, state_dir, opts, &query, read, scope.as_ref())
                    });
                send(request, resp);
                return;
            }
            // `/api/memories/<project>/<slug>` — memory detail.
            if let Some(tail) = path.strip_prefix("/api/memories/") {
                let mut segs = tail.splitn(2, '/');
                let (key, slug) = (
                    segs.next().unwrap_or_default(),
                    segs.next().unwrap_or_default(),
                );
                if !crate::memory::valid_slug(slug) || key.is_empty() || slug.contains('/') {
                    send(request, err_response(400, "bad memory path"));
                    return;
                }
                let actor = match read_admission
                    .as_ref()
                    .map(|a| operator::read_actor(a, &request, state_dir, opts))
                {
                    Some(Ok(actor)) => actor,
                    Some(Err(resp)) => {
                        send(request, resp);
                        return;
                    }
                    None => {
                        send(request, err_response(503, "read admission is missing"));
                        return;
                    }
                };
                let pm = match Pm::at(pm_dir) {
                    Ok(pm) => pm,
                    Err(e) => {
                        send(request, err_response(503, &e.to_string()));
                        return;
                    }
                };
                if !super::project_policy::readable(&pm, &actor).contains(key) {
                    send(request, err_response(404, "Unknown memory"));
                    return;
                }
                let wiki_caller =
                    match operator::board_caller(&request, state_dir, opts, false, None) {
                        Ok(operator::Caller::Operator(_)) => crate::wiki::Caller::Operator,
                        Ok(operator::Caller::Named(named)) if named.operator => {
                            crate::wiki::Caller::Operator
                        }
                        Ok(operator::Caller::Named(named))
                            if crate::ident::is_handle(&named.sub, crate::ident::HANDLE_MAX)
                                && named.author == named.sub =>
                        {
                            crate::wiki::Caller::User(named.sub)
                        }
                        Ok(operator::Caller::Named(_)) => crate::wiki::Caller::Public,
                        Ok(operator::Caller::Agent(alias)) => crate::wiki::Caller::Agent {
                            alias,
                            project: None,
                        },
                        Err(response) => {
                            send(request, response);
                            return;
                        }
                    };
                match crate::memory::find(&pm, Some(key), slug) {
                    Ok((proj, m)) => {
                        let fresh = crate::memory::Freshness::for_project(Some(&proj));
                        send(
                            request,
                            json_response(crate::memory::detail_json_with_evidence(
                                &m,
                                &fresh,
                                Some(&pm),
                                Some(&wiki_caller),
                            )),
                        )
                    }
                    Err(_) => send(request, err_response(404, "Unknown memory")),
                }
                return;
            }
            // `/api/master/models` — the master's model-picker read
            // (CAD-575): operator-gated like the `master_models` RPC
            // it relays.
            if path == "/api/master/models" {
                let resp = home::master_models(&request, state_dir, opts);
                send(request, resp);
                return;
            }
            // `/api/master/summary?since=` — "since you left" (CAD-328).
            if path == "/api/master/summary" {
                let Some(admission) = read_admission.as_ref() else {
                    send(request, err_response(503, "read admission is missing"));
                    return;
                };
                let actor = match operator::read_actor(admission, &request, state_dir, opts) {
                    Ok(actor) => actor,
                    Err(resp) => {
                        send(request, resp);
                        return;
                    }
                };
                send(request, home::master_summary(state_dir, &query, &actor));
                return;
            }
            // `/api/master/state` — the header chips + turn state (CAD-551).
            if path == "/api/master/state" {
                // CAD-1767: only a proven operator reads the turn's text.
                let operator = operator::admit_operator_read(&request, state_dir, opts).is_ok();
                // CAD-2215: the reader's own proof goes to the daemon, which
                // re-proves it and answers only for that reader.
                let proof = read_admission
                    .as_ref()
                    .expect("private read admission")
                    .relay_proof();
                send(request, home::master_state(state_dir, operator, &proof));
                return;
            }
            // CAD-819: the cross-agent work conversation view (read-only).
            if let Some(id) = work_conversations::route(&path) {
                if let Err(response) = operator::admit_operator_read(&request, state_dir, opts) {
                    send(request, response);
                    return;
                }
                if id.is_empty() {
                    send(request, work_conversations::list(state_dir, &query));
                } else {
                    send(request, work_conversations::read(state_dir, id, &query));
                }
                return;
            }
            // CAD-810: a topic's transcript and per-subscriber receipts (read-only).
            if let Some((id, None)) = topics::route(&path) {
                if !id.is_empty() {
                    if let Err(response) = operator::admit_operator_read(&request, state_dir, opts)
                    {
                        send(request, response);
                        return;
                    }
                    send(request, topics::read(state_dir, id, &query));
                    return;
                }
            }
            // CAD-1853: cloud-agent connections. Operator-only reads; the
            // daemon projects identity/runtime/capabilities and the canonical
            // Threads link. No second conversation store is read here.
            if path == "/api/cloud-agents" {
                if let Err(response) = operator::admit_operator_read(&request, state_dir, opts) {
                    send(request, response);
                    return;
                }
                send(request, cloud_agents::list(state_dir));
                return;
            }
            if let Some(id) = path.strip_prefix("/api/cloud-agents/") {
                if !id.is_empty() && !id.contains('/') {
                    if let Err(response) = operator::admit_operator_read(&request, state_dir, opts)
                    {
                        send(request, response);
                        return;
                    }
                    send(request, cloud_agents::show(state_dir, id));
                    return;
                }
            }
            // `/api/threads/<alias>[/stream]` — an agent's chat (CAD-319).
            if let Some((alias, sub)) = threads::route(&path) {
                // CAD-1767: only a proven operator reads a thread whole; every
                // other reader gets the member view (fail closed).
                let operator = operator::admit_operator_read(&request, state_dir, opts).is_ok();
                match sub {
                    None => send(
                        request,
                        threads::read(
                            state_dir,
                            alias,
                            &query,
                            operator,
                            &read_admission
                                .as_ref()
                                .expect("private read admission")
                                .relay_proof(),
                        ),
                    ),
                    Some("stream") if head_only => {
                        send(request, err_response(405, "stream is GET only"))
                    }
                    Some("stream") => threads::stream(
                        request,
                        state_dir,
                        alias,
                        &query,
                        read_admission.expect("private stream admission"),
                        operator,
                    ),
                    Some(_) => send(request, err_response(404, "no such thread route")),
                }
                return;
            }
            // `/api/issues/<ID>[/file|/activity|/history|/artifacts/<name>]`
            // — id grammar checked before the id is ever a path component.
            if let Some(tail) = path.strip_prefix("/api/issues/") {
                let mut segs = tail.splitn(2, '/');
                let id_raw = segs.next().unwrap_or_default();
                let sub = segs.next();
                if sub.is_some_and(|s| {
                    !matches!(
                        s,
                        "file"
                            | "activity"
                            | "history"
                            | "kickoff"
                            | "lane"
                            | "lane/snapshots"
                            | "lane/snapshots/diff"
                    ) && !s.starts_with("artifacts/")
                }) {
                    send(request, err_response(404, "no such route"));
                    return;
                }
                let Ok(id) = model::check_id(id_raw) else {
                    send(request, err_response(400, "bad issue id"));
                    return;
                };
                match Pm::at(pm_dir) {
                    Ok(pm) => {
                        // AOS-274: a restricted project answers like an
                        // absent issue, without naming the project.
                        let actor = match read_admission
                            .as_ref()
                            .map(|a| operator::read_actor(a, &request, state_dir, opts))
                        {
                            Some(Ok(actor)) => actor,
                            Some(Err(resp)) => {
                                send(request, resp);
                                return;
                            }
                            None => {
                                send(request, err_response(503, "read admission is missing"));
                                return;
                            }
                        };
                        let read = if actor == "operator" {
                            read_model::get(state_dir, pm_dir).board(&pm, None)
                        } else {
                            let Some(admission) = read_admission.as_ref() else {
                                send(request, err_response(503, "read admission is missing"));
                                return;
                            };
                            match readable_member_board(
                                state_dir,
                                &pm,
                                &actor,
                                &admission.relay_proof(),
                                None,
                            ) {
                                Ok(read) => read,
                                Err(_) => {
                                    send(
                                        request,
                                        err_response(503, "member read scope is unavailable"),
                                    );
                                    return;
                                }
                            }
                        };
                        let by_id = read.by_id();
                        let Some(view) = by_id.get(&id) else {
                            send(request, err_response(404, "unknown issue"));
                            return;
                        };
                        if super::project_policy::refused(&pm, &view.issue.project, &actor) {
                            send(request, err_response(404, "unknown issue"));
                            return;
                        }
                        match sub {
                            Some("kickoff") => {
                                let resp = home::kickoff_options(&request, state_dir, opts, &id);
                                send(request, resp);
                            }
                            None => send(
                                request,
                                json_response(with_agents(
                                    crate::issue::work::detail(&pm.dir, &read.ctx(&by_id), view),
                                    &read.by_issue,
                                    &id,
                                )),
                            ),
                            Some("file") => {
                                let file = view.issue.dir.join("issue.md");
                                match std::fs::read(&file) {
                                    Ok(bytes) => {
                                        let mut resp = Response::from_data(bytes);
                                        resp.add_header(
                                            Header::from_bytes(
                                                "Content-Type",
                                                "text/markdown; charset=utf-8",
                                            )
                                            .unwrap(),
                                        );
                                        send(request, resp);
                                    }
                                    Err(_) => send(request, err_response(404, "no issue.md")),
                                }
                            }
                            Some("activity") => send(
                                request,
                                json_response(json!({
                                    "id": id,
                                    "activity": board::activity_json(&pm.dir, view),
                                })),
                            ),
                            // `GET /api/issues/<ID>/history?limit=N` —
                            // the same entries `issue log` prints.
                            Some("history") => {
                                let limit = match query("limit") {
                                    Some(raw) => match raw.parse::<usize>() {
                                        Ok(n) if n > 0 => n,
                                        _ => {
                                            send(request, err_response(400, "bad limit"));
                                            return;
                                        }
                                    },
                                    None => 50,
                                };
                                match history::log(&pm.dir, &view.issue, limit) {
                                    Ok(h) => send(
                                        request,
                                        json_response(json!({"id": id, "history": h})),
                                    ),
                                    Err(e) => send(request, err_response(503, &e.to_string())),
                                }
                            }
                            Some("lane") => send(request, lane::show(state_dir, &id)),
                            Some("lane/snapshots") => {
                                send(request, lane::snapshots(state_dir, &id))
                            }
                            Some("lane/snapshots/diff") => send(
                                request,
                                lane::snapshot_diff(
                                    state_dir,
                                    &id,
                                    query("from").as_deref(),
                                    query("to").as_deref(),
                                ),
                            ),
                            Some(s) if s.starts_with("artifacts/") => {
                                let name = s.strip_prefix("artifacts/").unwrap_or_default();
                                send(request, artifact_response(view, name));
                            }
                            Some(_) => unreachable!(),
                        }
                    }
                    Err(e) => send(request, err_response(503, &e.to_string())),
                }
                return;
            }
            if path.starts_with("/api/") {
                send(request, err_response(404, "no such route"));
                return;
            }
            // CAD-1085: every private entry document is the real SPA
            // shell with a server-owned memory-only marker (and, after the
            // auth POST, its one-use bootstrap). It must be uncompressed
            // so the marker can be injected.
            if at_entry_origin {
                if let Some(request_id) = credential_entry::entry_page_id(&path) {
                    send(
                        request,
                        credential_entry::handoff_document(opts, request_id),
                    );
                    return;
                }
                if path == "/login" || path == "/login/" {
                    let response = match credential_entry::entry_document(opts, None) {
                        Some(bytes) => credential_entry::document_response(bytes, 200),
                        None => err_response(
                            503,
                            "no SPA build — pass --dist or rebuild with --features ui",
                        ),
                    };
                    send(request, response);
                    return;
                }
            }
            // Static: a file of the build, the SPA shell for a client
            // route, or 404 for a file that is not there.
            match static_answer_for(
                opts.dist.as_deref(),
                &path,
                header_value(&request, "Accept").as_deref(),
                header_value(&request, "Accept-Encoding").as_deref(),
            ) {
                StaticAnswer::File(name, bytes, encoding) => {
                    let mut resp = Response::from_data(bytes);
                    resp.add_header(
                        Header::from_bytes("Content-Type", content_type(&name)).unwrap(),
                    );
                    resp.add_header(Header::from_bytes("Cache-Control", "no-store").unwrap());
                    // Raw and compressed answers differ on this header,
                    // so it varies every file answer, not only the coded one.
                    resp.add_header(Header::from_bytes("Vary", "Accept-Encoding").unwrap());
                    if let Some(encoding) = encoding {
                        resp.add_header(Header::from_bytes("Content-Encoding", encoding).unwrap());
                    }
                    send(request, resp);
                }
                StaticAnswer::Missing => send(request, err_response(404, "no such file")),
                StaticAnswer::NotAcceptable => {
                    send(request, err_response(406, "no acceptable content encoding"))
                }
                StaticAnswer::NoBuild => send(
                    request,
                    err_response(
                        503,
                        "no SPA build — pass --dist or rebuild with --features ui",
                    ),
                ),
            }
        }
    }
}
pub fn serve(state_dir: &Path, pm_dir: &Path, opts: &ServeOpts) -> Result<()> {
    let dedicated = operator::dedicated_config(opts)?.map(std::sync::Arc::<str>::from);
    if opts.board_public_only && opts.public.is_none() {
        return Err(Error::rejected(
            "board public-only mode requires a public board identity",
        ));
    }
    // CAD-526: a publicly-named board hands the daemon its trust root —
    // `operator/board-identity.json`, under the same uid-private rules
    // as the operator secret — before the first request can mint a
    // session against it.
    if let Some(public) = &opts.public {
        crate::board_identity::write_config(
            state_dir,
            &crate::board_identity::Config {
                host: public.host.clone(),
                issuer: public.issuer.clone(),
                company: public.company.clone(),
            },
        )?;
    }
    let mut opts = opts.clone();
    // The readiness nonce reaches a spawned board through its
    // environment (`ui start` sets it); an in-process fixture sets the
    // field. Either way it is consumed here — it never appears in a
    // response, and nothing after this point needs the env var.
    if let Ok(nonce) = std::env::var(READY_NONCE_ENV) {
        std::env::remove_var(READY_NONCE_ENV);
        if !nonce.is_empty() && opts.ready_nonce.is_none() {
            opts.ready_nonce = Some(nonce);
        }
    }
    // The tailnet proof's operator latch starts with this process: read
    // tailscaled's operator user now, never trust a caller-made latch.
    opts.agent_uid = board_boot_agent_uid(state_dir, opts.agent_uid)?;
    // CAD-1085: the root profile pins the credential-entry origin. It is
    // resolved from the daemon once (no agent or loaded guest needed), so
    // every later Host/Origin decision is the deployment's, not a request
    // field. A fixture may inject it; nothing else sets it. An absent or
    // non-separate origin disables trusted entry EXPLICITLY — it never
    // falls back to this board's own origin.
    if opts.credential_entry_origin.is_none() {
        let (installed, origin) = super::credential_entry_config(state_dir);
        // `installed` alone (even with the owner down, or with an origin
        // this deployment cannot use) blocks the legacy secret paths.
        opts.protected_profile = opts.protected_profile || installed;
        opts.credential_entry_origin = origin;
    }
    let entry = credential_entry::EntryOrigin::from_opts(&opts);
    let entry_hosts = entry
        .as_ref()
        .map(credential_entry::EntryOrigin::host_forms)
        .unwrap_or_default();
    if entry_hosts.is_empty() && opts.credential_entry_origin.is_some() {
        eprintln!(
            "warning: the protected profile's credential origin is not a separate https origin \
             — trusted credential entry is unsupported"
        );
        opts.credential_entry_origin = None;
    }
    // The entry host is NOT added to the ordinary board allowlist: it is
    // accepted only by the credential-entry gate, which serves just its own
    // page/API there. Its https Origin is a valid same-origin write Origin.
    if let Some(origin) = entry.as_ref().map(credential_entry::EntryOrigin::origin) {
        if !opts
            .allow_origins
            .iter()
            .any(|allowed| allowed.eq_ignore_ascii_case(origin))
        {
            opts.allow_origins.push(origin.to_string());
        }
    }
    opts.tailnet_latch = if opts.tailnet.is_some() {
        crate::tailnet_proof::OperatorLatch::at_startup(opts.tailscaled_socket.as_deref())
    } else {
        Default::default()
    };
    // CAD-1283 test seam: pause before the actual bind so a driver can
    // hold this start's port and reproduce a native AddrInUse collision.
    // Delays only `Server::http` below — nonce, identity, pid and
    // readiness proofs are unchanged, and no failure is fabricated.
    // Compiled only under the `test-seam` feature, which release builds
    // refuse (CAD-482). Valid range 1..=1000 ms.
    #[cfg(feature = "test-seam")]
    if let Ok(ms) = std::env::var("CADENCE_TEST_UI_BIND_DELAY_MS") {
        if let Ok(ms) = ms.parse::<u64>() {
            if (1..=1000).contains(&ms) {
                std::thread::sleep(Duration::from_millis(ms));
            }
        }
    }
    let server = Server::http(format!("{}:{}", opts.host, opts.port)).map_err(|e| {
        let kind = e
            .downcast_ref::<std::io::Error>()
            .map_or(std::io::ErrorKind::Other, std::io::Error::kind);
        if let Some(startup) = opts.startup.take() {
            let _ = startup.send(Err(kind));
        }
        // CAD-1283: an actual AddrInUse with this start's nonce writes
        // `ui.startup-failed-{pid}` — the only writer — so `ui start`
        // can classify its dead child's failure as typed evidence
        // rather than a log substring. The path is scoped to this
        // process's own pid: `create_new` refuses any existing path
        // (stale record under a reused pid, foreign file, symlink,
        // FIFO, dir) and leaves it untouched — no temp, no rename, no
        // overwrite, no unlink; O_NOFOLLOW refuses a planted symlink.
        // A partial or malformed frame reads as false to the consumer,
        // which only ever reads after its own child exited. Absent or
        // unwritable nonce/dir records nothing (a `ui run` with no
        // starter proves nothing to anyone).
        if kind == std::io::ErrorKind::AddrInUse {
            if let Some(nonce) = opts.ready_nonce.as_ref() {
                use std::io::Write;
                use std::os::unix::fs::OpenOptionsExt;
                let frame = json!({
                    "pid": std::process::id(),
                    "nonce": nonce,
                    "kind": "addr_in_use",
                });
                let path = startup_failed_file(state_dir, std::process::id());
                if let Ok(mut f) = std::fs::OpenOptions::new()
                    .write(true)
                    .create_new(true)
                    .mode(0o600)
                    .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
                    .open(path)
                {
                    let _ = f.write_all(frame.to_string().as_bytes());
                }
            }
        }
        Error::internal(format!("ui bind {}:{}: {e}", opts.host, opts.port))
    })?;
    // CAD-841: the daemon owns the device-login config — no pin file,
    // no lock, nothing else for a board process to write or clear. A
    // `ui run --device-login-*` push lands only now, bound port in
    // hand: a failed start never replaced the live settings other
    // boards of this state dir serve (review r1).
    if let Some(triple) = &opts.device_login_push {
        push_device_login_config(state_dir, triple)?;
    }
    // CAD-446: merge decisions appear without a terminal — this process
    // (the operator's, when it proves so) reads the loop's PRs with the
    // operator's `gh`. Started only once the port is ours; a read-only
    // board writes nothing, observations included.
    // `gh` is fixed to an absolute path once, here: neither the sync
    // nor Merge looks it up on PATH again.
    let gh = delivery_sync::resolve_gh(
        opts.gh.as_deref().unwrap_or(Path::new(crate::delivery::GH)),
        std::env::var_os("PATH").as_deref(),
    );
    if let Ok(abs) = &gh {
        opts.gh = Some(abs.clone());
    }
    // CAD-482: a seam-armed board attaches to the credential its
    // fixture daemon minted — refused loudly on other builds/dirs so a
    // fixture never silently falls back to ambient identity. A state
    // dir that still carries the minted token re-attaches: `daemon
    // restart --ui` respawns this process without the arming env.
    opts.seam = crate::test_seam::attach_if_requested(
        state_dir,
        opts.test_seam || crate::test_seam::armed(state_dir),
    )?;
    opts.delivery_sync = (!opts.read_only).then(|| {
        delivery_sync::start(
            state_dir,
            pm_dir,
            opts.delivery_sync_every,
            gh,
            opts.seam.is_some(),
        )
    });
    if let Some(startup) = opts.startup.take() {
        let _ = startup.send(Ok(()));
    }
    let opts = &opts;
    // Only now — the port is bound — prove readiness to the `ui start`
    // that spawned this board. A bind failure above never writes it, so
    // the waiting start sees the dead child plus its ui.log, not a
    // foreign board's health answer (CAD-817).
    // CAD-1207 test seam: a board that binds but never proves readiness,
    // so `ui start`'s timeout path can be exercised. Compiled only under
    // the `test-seam` feature, which release builds refuse (CAD-482).
    #[cfg(feature = "test-seam")]
    let withhold_ready = std::env::var_os("CADENCE_TEST_UI_WITHHOLD_READY").is_some();
    #[cfg(not(feature = "test-seam"))]
    let withhold_ready = false;
    // CAD-1251 test seam: a board whose readiness report comes late (a
    // loaded host's slow cold start), in milliseconds.
    #[cfg(feature = "test-seam")]
    if let Some(ms) = std::env::var("CADENCE_TEST_UI_READY_DELAY_MS")
        .ok()
        .and_then(|v| v.parse::<u64>().ok())
    {
        std::thread::sleep(Duration::from_millis(ms));
    }
    if let Some(nonce) = opts.ready_nonce.as_ref().filter(|_| !withhold_ready) {
        let marker = json!({"pid": std::process::id(), "nonce": nonce});
        // A `ui.json` save owns `ui.tmp`; keep the marker's sidecar apart.
        let tmp = ready_file(state_dir).with_extension("ready.tmp");
        if std::fs::write(&tmp, marker.to_string()).is_ok() {
            let _ = std::fs::rename(&tmp, ready_file(state_dir));
        }
    }
    eprintln!("cadence ui listening on http://{}:{}", opts.host, opts.port);
    loop {
        let request = match &opts.stop {
            None => match server.recv() {
                Ok(request) => request,
                Err(_) => break,
            },
            Some(stop) => {
                if stop.load(std::sync::atomic::Ordering::SeqCst) {
                    break;
                }
                match server.recv_timeout(Duration::from_millis(100)) {
                    Ok(Some(request)) => request,
                    Ok(None) => continue,
                    Err(_) => break,
                }
            }
        };
        // Thread per request: `/api/stream` holds its connection open
        // for the session's lifetime and must not starve the board.
        let (state_dir, pm_dir, opts, dedicated) = (
            state_dir.to_path_buf(),
            pm_dir.to_path_buf(),
            opts.clone(),
            dedicated.clone(),
        );
        std::thread::spawn(move || {
            // CAD-777: the device sign-in exchange is exempt — its
            // handlers make issuer HTTP calls (up to 20 s each), so a
            // slow issuer or a `/code` spammer would stall every
            // unrelated board write. Safe: their only shared state is
            // the pending map under its own mutex, and the daemon
            // serializes the mint itself.
            if serialized_write(request.method(), request.url()) {
                if let Some(busy) = run_serialized_write(
                    request,
                    &state_dir,
                    &pm_dir,
                    &opts,
                    dedicated.as_deref(),
                    WRITE_LOCK_WAIT,
                ) {
                    // A writer that never returns must not queue the board
                    // behind it: answer the retryable refusal the client
                    // already renders as busy (CAD-1653).
                    let _ = busy.respond(board_busy_response());
                }
            } else {
                handle(request, &state_dir, &pm_dir, &opts, dedicated.as_deref());
            }
        });
    }
    Ok(())
}

/// CAD-1374: the owner activity GET. Refuses before any RPC unless the
/// caller is the local operator or a live board owner. The params come only
/// from the allowlisted query fields; the public session is server-held.
fn activity_get(
    request: &Request,
    state_dir: &Path,
    opts: &ServeOpts,
    raw_query: &str,
    method: &str,
) -> std::result::Result<HttpResp, HttpResp> {
    // A live named session (owner or member) reaches the daemon, which
    // checks the owner role and records a member refusal. Missing, invalid
    // or stolen proofs still fail closed in `board_caller`.
    let what = format!(
        "GET {}",
        request.url().split('?').next().unwrap_or_default()
    );
    let caller = operator::board_caller(request, state_dir, opts, false, None)?;
    match &caller {
        operator::Caller::Agent(alias) => {
            return Err(super::write_path::guard_fail(
                "operator_only",
                &format!(
                    "{what} is the operator's decision — this request comes from agent '{alias}'"
                ),
            ))
        }
        operator::Caller::Operator(_) => {
            super::home::prove_operator_peer(request, state_dir, opts, &what, None)?
        }
        operator::Caller::Named(_) => {}
    }
    let mut params = activity_params(raw_query).map_err(|e| err_response(400, e))?;
    let relay = operator::public_relay(request, opts);
    operator::relay_owner_proof(&mut params, relay)?;
    match client::rpc(state_dir, method, params) {
        Ok(out) => Ok(json_response(out)),
        Err(e) => Err(home::rpc_err(&e, method)),
    }
}

/// The allowlisted activity query fields, decoded from the request query.
/// Unknown keys refuse, so nothing a browser names reaches the daemon.
fn activity_params(raw_query: &str) -> std::result::Result<Value, &'static str> {
    let mut out = serde_json::Map::new();
    for raw_pair in raw_query.split('&').filter(|pair| !pair.is_empty()) {
        let (raw_key, raw_value) = raw_pair
            .split_once('=')
            .ok_or("activity query values must use key=value")?;
        let key = pct_decode(raw_key).ok_or("malformed activity query")?;
        let value = pct_decode(raw_value).ok_or("malformed activity query")?;
        if out.contains_key(&key) {
            return Err("duplicate activity query field");
        }
        match key.as_str() {
            "sub" | "action" | "target" | "outcome" | "cursor" => {
                out.insert(key, Value::String(value));
            }
            "from" | "until" => {
                let n: f64 = value
                    .parse()
                    .map_err(|_| "activity time must be a UTC epoch")?;
                if !n.is_finite() {
                    return Err("activity time must be a UTC epoch");
                }
                out.insert(key, json!(n));
            }
            "limit" => {
                let n: u64 = value
                    .parse()
                    .map_err(|_| "activity limit must be an integer")?;
                out.insert(key, json!(n));
            }
            _ => return Err("unknown activity query field"),
        }
    }
    Ok(Value::Object(out))
}

#[cfg(test)]
mod read_admit_tests {
    use super::*;

    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    enum Probe {
        Read,
        Write,
    }

    impl ReadRoute for Probe {
        fn is_read_route(&self) -> bool {
            *self == Probe::Read
        }
    }

    fn admit(_: &Request, _: &Path, _: &ServeOpts) -> std::result::Result<(), HttpResp> {
        Ok(())
    }

    fn refuse(_: &Request, _: &Path, _: &ServeOpts) -> std::result::Result<(), HttpResp> {
        Err(err_response(403, "refused"))
    }

    fn request() -> Request {
        tiny_http::TestRequest::new().with_path("/api/probe").into()
    }

    #[test]
    fn no_matched_route_continues_the_chain() {
        let mut request = request();
        let response = read_admit::<Probe>(
            &mut request,
            Path::new("/nonexistent"),
            &ServeOpts::default(),
            None,
            admit,
            |_, _| panic!("handler must not run without a route"),
        );
        assert!(response.is_none());
    }

    #[test]
    fn a_write_route_is_405_before_any_guard_or_handler() {
        fn must_not_admit(
            _: &Request,
            _: &Path,
            _: &ServeOpts,
        ) -> std::result::Result<(), HttpResp> {
            panic!("admission ran before the 405")
        }

        let mut request = request();
        let response = read_admit(
            &mut request,
            Path::new("/nonexistent"),
            &ServeOpts::default(),
            Some(Probe::Write),
            must_not_admit,
            |_, _| panic!("handler must not run for a write route"),
        )
        .expect("a matched route answers");
        assert_eq!(response.status_code(), StatusCode(405));
    }

    #[test]
    fn a_refused_read_never_reaches_the_handler() {
        let mut request = request();
        let response = read_admit(
            &mut request,
            Path::new("/nonexistent"),
            &ServeOpts::default(),
            Some(Probe::Read),
            refuse,
            |_, _| panic!("handler must not run for a refused caller"),
        )
        .expect("a matched route answers");
        assert_eq!(response.status_code(), StatusCode(403));
    }

    #[test]
    fn the_real_operator_read_guard_refuses_an_anonymous_caller() {
        let state = tempfile::tempdir().expect("temporary state directory");
        let mut request = request();
        let response = read_admit(
            &mut request,
            state.path(),
            &ServeOpts::default(),
            Some(Probe::Read),
            operator::admit_operator_read,
            |_, _| panic!("handler must not run for an anonymous caller"),
        )
        .expect("a matched route answers");
        assert_ne!(response.status_code(), StatusCode(200));
        assert_ne!(response.status_code(), StatusCode(405));
    }

    #[test]
    fn an_admitted_read_reaches_its_handler_once() {
        let mut request = request();
        let mut calls = 0;
        let response = read_admit(
            &mut request,
            Path::new("/nonexistent"),
            &ServeOpts::default(),
            Some(Probe::Read),
            admit,
            |_, route| {
                calls += 1;
                assert_eq!(route, Probe::Read);
                json_response(json!({"ok": true}))
            },
        )
        .expect("a matched route answers");
        assert_eq!(calls, 1);
        assert_eq!(response.status_code(), StatusCode(200));
    }
}

#[cfg(test)]
mod write_lock_tests {
    use super::*;

    #[test]
    fn a_held_writer_answers_after_its_budget() {
        let held = WRITE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let started = Instant::now();
        assert!(acquire_write_lock(Duration::from_millis(50)).is_none());
        assert!(started.elapsed() >= Duration::from_millis(50));
        drop(held);
        assert!(acquire_write_lock(Duration::from_millis(50)).is_some());
    }

    #[test]
    fn a_busy_board_answers_a_retryable_refusal() {
        let response = board_busy_response();
        assert_eq!(response.status_code(), StatusCode(503));
        assert!(
            response
                .headers()
                .iter()
                .any(|h| h.field.equiv("Retry-After")),
            "a busy board must tell the client when to retry"
        );
    }

    #[test]
    fn every_write_method_is_serialized_including_put() {
        for method in [Method::Post, Method::Patch, Method::Delete, Method::Put] {
            assert!(
                serialized_write(&method, "/api/wiki/items/x/files/y"),
                "{method:?} writes and must take the one writer"
            );
        }
        for method in [Method::Get, Method::Head] {
            assert!(
                !serialized_write(&method, "/api/health"),
                "{method:?} is a read"
            );
        }
        for path in [
            "/api/session/device/code",
            "/api/session/device/poll",
            "/api/app-installations/inst-1/screens/main/mount",
            "/api/app-installations/inst-1/screens/main/m%6funt",
            "/api/app-screen-tools/revoke",
            "/api/app-screen-tools/%72evoke",
            "/api/app-screen-services/call",
            "/api/app-screen-services/%63all",
        ] {
            assert!(
                !serialized_write(&Method::Post, path),
                "{path} stays exempt from the global POST write lock"
            );
            assert!(
                !serialized_write(&Method::Post, &format!("{path}?retry=1")),
                "a query string does not bypass the exemption for {path}"
            );
        }
        assert!(
            serialized_write(&Method::Post, "/api/app-screen-services/%ZZcall"),
            "malformed percent encoding must fail closed under serialized_write"
        );
        for path in [
            "/api/app-screen-services/slot-prepare",
            "/api/app-screen-services/slot-confirm",
            "/api/app-screen-tools/invoke",
            "/api/app-installations/inst-1/upgrade",
        ] {
            assert!(
                serialized_write(&Method::Post, path),
                "{path} remains serialized under the global POST write lock"
            );
        }
        for method in [Method::Put, Method::Patch, Method::Delete] {
            assert!(
                serialized_write(&method, "/api/app-screen-services/call"),
                "non-POST {method:?} cannot claim the POST-only exemption"
            );
        }
        assert!(serialized_write(&Method::Post, "/api/session"));
    }

    #[test]
    fn cad2534_screen_service_write_lock_and_slot_prepare_guard() {
        let state = tempfile::tempdir().expect("state dir");
        let opts = ServeOpts::default();
        let host = operator::board_host(opts.port);
        let cookie = format!("cadence_operator_{}=tok-1", opts.port);
        const WRITE_BODY: &str =
            r#"{"action_token":"act-1","operation":"records.create","args":{}}"#;
        const READ_BODY: &str = r#"{"action_token":"act-1","operation":"records.list","args":{}}"#;
        let service_req = |body: &'static str| -> Request {
            tiny_http::TestRequest::new()
                .with_method(Method::Post)
                .with_path("/api/app-screen-services/call")
                .with_header(Header::from_bytes("Host", host.as_str()).unwrap())
                .with_header(Header::from_bytes("Cookie", cookie.as_str()).unwrap())
                .with_body(body)
                .into()
        };
        let _held = WRITE_LOCK.lock().unwrap_or_else(|e| e.into_inner());

        let body_json = |resp: HttpResp| -> Value {
            serde_json::from_reader(resp.into_reader()).expect("JSON response")
        };

        // Write screen service call must contend on WRITE_LOCK and fail closed with 503.
        let mut write_req = service_req(WRITE_BODY);
        let (write_resp, write_mutated) = app_screens::service_with_lock_wait(
            &mut write_req,
            state.path(),
            &opts,
            "app_screen_service_call",
            false,
            Duration::from_millis(30),
        );
        assert_eq!(write_resp.status_code(), StatusCode(503));
        assert!(
            !write_mutated,
            "busy refusal must not invalidate read_model"
        );
        assert!(
            write_resp
                .headers()
                .iter()
                .any(|h| h.field.equiv("Retry-After")),
            "503 response must include Retry-After"
        );
        assert_eq!(body_json(write_resp)["code"], "resource_busy");

        // Read screen service call bypasses WRITE_LOCK, reaches client::rpc, and does not
        // invalidate read_model.
        let mut read_req = service_req(READ_BODY);
        let (read_resp, read_mutated) = app_screens::service_with_lock_wait(
            &mut read_req,
            state.path(),
            &opts,
            "app_screen_service_call",
            false,
            Duration::from_millis(30),
        );
        assert!(
            !read_resp
                .headers()
                .iter()
                .any(|h| h.field.equiv("Retry-After")),
            "read-only screen service call must not hit WRITE_LOCK busy refusal"
        );
        assert_eq!(
            body_json(read_resp)["code"],
            "daemon_unavailable",
            "read-only screen service call must bypass WRITE_LOCK and reach client::rpc"
        );
        assert!(
            !read_mutated,
            "read-only screen service call must not invalidate read_model"
        );

        // Slot prepare keeps outer serialized_write WRITE_LOCK and must not re-lock/deadlock.
        let mut slot_req: Request = tiny_http::TestRequest::new()
            .with_method(Method::Post)
            .with_path("/api/app-screen-services/slot-prepare")
            .with_header(Header::from_bytes("Host", host.as_str()).unwrap())
            .with_header(Header::from_bytes("Cookie", cookie.as_str()).unwrap())
            .with_body(WRITE_BODY)
            .into();
        let (slot_resp, _) = app_screens::service_with_lock_wait(
            &mut slot_req,
            state.path(),
            &opts,
            "app_screen_service_slot_prepare",
            false,
            Duration::from_millis(30),
        );
        assert!(
            !slot_resp
                .headers()
                .iter()
                .any(|h| h.field.equiv("Retry-After")),
            "slot-prepare holds outer WRITE_LOCK and must not re-acquire or busy-refuse itself"
        );
        assert_eq!(
            body_json(slot_resp)["code"],
            "daemon_unavailable",
            "slot-prepare must proceed past the lock guard to client::rpc"
        );

        // Screen mount and tool revoke also execute without deadlocking while WRITE_LOCK is held.
        let mut mount_req: Request = tiny_http::TestRequest::new()
            .with_method(Method::Post)
            .with_path("/api/app-installations/inst-1/screens/main/mount")
            .with_header(Header::from_bytes("Host", host.as_str()).unwrap())
            .with_header(Header::from_bytes("Cookie", cookie.as_str()).unwrap())
            .with_body(r"{}")
            .into();
        let mount_resp = app_screens::mount(&mut mount_req, state.path(), &opts, "inst-1", "main");
        assert!(
            !mount_resp
                .headers()
                .iter()
                .any(|h| h.field.equiv("Retry-After")),
            "screen mount must not hit WRITE_LOCK busy refusal"
        );
        assert_eq!(body_json(mount_resp)["code"], "daemon_unavailable");

        let mut revoke_req: Request = tiny_http::TestRequest::new()
            .with_method(Method::Post)
            .with_path("/api/app-screen-tools/revoke")
            .with_header(Header::from_bytes("Host", host.as_str()).unwrap())
            .with_header(Header::from_bytes("Cookie", cookie.as_str()).unwrap())
            .with_body(r#"{"action_token":"act-1"}"#)
            .into();
        let revoke_resp = app_screens::tool_revoke(&mut revoke_req, state.path(), &opts);
        assert!(
            !revoke_resp
                .headers()
                .iter()
                .any(|h| h.field.equiv("Retry-After")),
            "screen tool revoke must not hit WRITE_LOCK busy refusal"
        );
        assert_eq!(body_json(revoke_resp)["code"], "daemon_unavailable");
    }

    #[test]
    fn a_busy_writer_returns_the_request_without_dispatching() {
        let state = tempfile::tempdir().expect("state dir");
        let pm = tempfile::tempdir().expect("pm dir");
        let request = || -> Request {
            tiny_http::TestRequest::new()
                .with_method(Method::Post)
                .with_path("/api/locale")
                .into()
        };

        let held = WRITE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let refused = run_serialized_write(
            request(),
            state.path(),
            pm.path(),
            &ServeOpts::default(),
            None,
            Duration::from_millis(50),
        );
        assert!(refused.is_some(), "a held writer must not dispatch");
        drop(held);

        assert!(
            run_serialized_write(
                request(),
                state.path(),
                pm.path(),
                &ServeOpts::default(),
                None,
                Duration::from_millis(50),
            )
            .is_none(),
            "a free writer dispatches and consumes the request"
        );
    }

    #[test]
    fn a_poisoned_lock_is_still_acquired() {
        let poisoned = std::thread::spawn(|| {
            let _guard = WRITE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
            panic!("poison the board's write lock");
        });
        assert!(poisoned.join().is_err());
        let guard = acquire_write_lock(Duration::from_millis(50));
        assert!(guard.is_some(), "a poisoned lock is recovered, as before");
    }
}

#[cfg(test)]
mod protected_entry_host_tests {
    use super::*;

    #[test]
    fn cad2487_public_only_board_serves_handoff_only_on_pinned_host() {
        let state = tempfile::tempdir().unwrap();
        let server = Server::http("127.0.0.1:0").unwrap();
        let port = server.server_addr().to_ip().unwrap().port();
        let board = "board.example.test";
        let entry = "entry.example.test";
        let opts = ServeOpts {
            port,
            allow_hosts: vec![board.into()],
            board_public_only: true,
            public: Some(crate::ui::PublicBoard {
                host: board.into(),
                issuer: "https://identity.example.test".into(),
                company: "co_test".into(),
                authorize_url: "https://identity.example.test/authorize".into(),
            }),
            credential_entry_origin: Some(format!("https://{entry}")),
            ..ServeOpts::default()
        };
        let id = "0b9c53a1-6f0e-4b7a-9a4e-1f4d7f4f1a2b";
        let handoff = format!("/connections/enroll/{id}");
        let scope = state.path();
        let local = format!("127.0.0.1:{port}");
        let cases = [
            (entry, handoff.as_str(), 200),
            (board, handoff.as_str(), 404),
            (entry, "/api/projects", 404),
            (entry, "/api/credential-requests", 404),
            (entry, "/api/session/device/code", 404),
            (local.as_str(), "/api/projects", 421),
        ];
        std::thread::scope(|threads| {
            threads.spawn(|| {
                for _ in 0..cases.len() {
                    let request = server
                        .recv_timeout(Duration::from_secs(5))
                        .unwrap()
                        .unwrap();
                    handle(request, scope, scope, &opts, None);
                }
            });
            for (host, path, status) in cases {
                let (actual, body) =
                    cadence_agent::ui::http_get("127.0.0.1", port, path, host, &[]).unwrap();
                assert_eq!(actual, status, "{host}{path}: {body}");
                if status == 200 {
                    assert!(body.contains(&format!("https://{board}/connections/authorize/{id}")));
                    assert!(!body.contains("<input"), "handoff cannot collect secrets");
                }
            }
        });
    }
}

#[cfg(test)]
mod read_dispatch_tests {
    use super::*;

    /// The table's own tests call `bound.invalid()` directly, which is how
    /// CAD-1696's validators stayed declared-but-unenforced until CAD-1718.
    /// This drives the dispatcher, so removing the call there fails here
    /// (mutation-checked: without it the response is 404 from `agent_detail`).
    #[test]
    fn a_failing_validator_answers_before_the_handler() {
        let state = tempfile::tempdir().expect("state dir");
        let mut request: Request = tiny_http::TestRequest::new()
            .with_path("/api/agents/")
            .into();
        let bound =
            endpoints::resolve("GET", "/api/agents/").expect("the row binds an empty alias");
        assert!(
            bound.invalid().is_some(),
            "precondition: the empty alias fails its validator"
        );

        let response = read_dispatch(
            &mut request,
            state.path(),
            state.path(),
            &ServeOpts::default(),
            None,
            bound,
        );

        // The row's own pair, not a generic status, and never `agent_detail`.
        assert_eq!(response.status_code(), StatusCode(400));
    }

    /// The fail-closed arm of the class mapping: a read row declared with a
    /// write-only class is refused, never admitted with no guard.
    #[test]
    fn a_read_row_with_a_write_only_class_is_refused() {
        let state = tempfile::tempdir().expect("state dir");
        let request: Request = tiny_http::TestRequest::new().with_path("/x").into();
        for class in [
            operator::RouteClass::Session,
            operator::RouteClass::RecipientToken,
            operator::RouteClass::Refused,
        ] {
            let response = table_read_guard(class, &request, state.path(), &ServeOpts::default())
                .expect_err("a write-only class cannot guard a read");
            assert_eq!(response.status_code(), StatusCode(500), "{class:?}");
        }
    }
}
