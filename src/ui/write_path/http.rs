use std::collections::BTreeMap;
use std::io::Read;
use std::path::Path;

use cadence_core::board_api::{CardAgent, IssueDetail};
use serde::Deserialize;
use serde_json::{json, Value};
use tiny_http::{Header, Method, Request, Response, StatusCode};

use super::super::serve::{add_security_headers, err_response};
use super::super::{app_explorer, operator, ServeOpts};
use super::projects::issue_payloads;
use crate::adapter::registry;
use crate::client;
use crate::error::Error;
use crate::issue::{board, model, Pm};

/// JSON write bodies are small — fields, links, a comment, a body
/// replace. Artifact bytes go through the octet-stream route, capped at
/// `artifact_max_bytes` while reading.
pub(crate) const JSON_CAP: u64 = 256 * 1024;

/// The actor an operator write commits as — visible in `git log`
/// subjects. A pane's write commits as its alias
/// ([`operator::board_caller`]).
pub(crate) use super::super::UI_ACTOR;

pub(crate) type HttpResp = Response<std::io::Cursor<Vec<u8>>>;

pub(crate) fn header_value(request: &Request, name: &'static str) -> Option<String> {
    request
        .headers()
        .iter()
        .find(|h| h.field.as_str().as_str().eq_ignore_ascii_case(name))
        .map(|h| h.value.as_str().to_string())
}

pub(crate) fn guard_fail(check: &str, msg: &str) -> HttpResp {
    let body =
        serde_json::to_vec_pretty(&json!({"error": msg, "check": check})).unwrap_or_default();
    let mut resp = Response::from_data(body).with_status_code(StatusCode(403));
    resp.add_header(Header::from_bytes("Content-Type", "application/json").unwrap());
    resp
}

/// Allowed write origins: the allowlisted hosts over http plus the
/// explicit `--allow-origin` entries (the tailnet https origin lands
/// there). A same-origin browser page sends `Origin: <scheme>://<host>`
/// — anything else, or a cross-site `Sec-Fetch-Site`, is not our board.
pub(crate) fn origin_allowed(
    origin: &str,
    port: u16,
    hosts: &[String],
    origins: &[String],
) -> bool {
    let origin = origin.trim().to_ascii_lowercase();
    let mut allowed = vec![
        "http://cadence.localhost".to_string(),
        "http://cadence.localhost:18000".to_string(),
        format!("http://{}", operator::board_host(port)),
        format!("http://127.0.0.1:{port}"),
        format!("http://localhost:{port}"),
        format!("http://[::1]:{port}"),
    ];
    allowed.extend(
        hosts
            .iter()
            .map(|h| format!("http://{}", h.trim().to_ascii_lowercase())),
    );
    allowed.extend(origins.iter().map(|o| o.trim().to_ascii_lowercase()));
    allowed.contains(&origin)
}

/// The three header guards every write request must pass, checked
/// before any work: exact content type (never a "simple" form type), the
/// custom `X-Cadence-Board: 1` marker, and same-origin Origin /
/// Sec-Fetch-Site when the browser sends them. A cross-site page cannot
/// satisfy any of the three without a preflight this server never
/// answers (OPTIONS is 405; no `Access-Control-*` header is ever sent).
pub(crate) fn write_guard(
    request: &Request,
    want_ct: &str,
    opts: &ServeOpts,
) -> std::result::Result<(), HttpResp> {
    let ct = header_value(request, "Content-Type").unwrap_or_default();
    // `multipart/form-data` is the one non-exact rule (CAD-580 wiki
    // upload): the boundary parameter must ride the type, so the check
    // is a bounded prefix — never a bare "simple" form type.
    let ct_ok = if want_ct == "multipart/form-data" {
        let v = ct.trim();
        v.starts_with("multipart/form-data; boundary=") && v.len() <= 200
    } else {
        ct.trim() == want_ct
    };
    if !ct_ok {
        return Err(guard_fail(
            "content_type",
            &format!("content-type must be exactly '{want_ct}'"),
        ));
    }
    if header_value(request, "X-Cadence-Board").as_deref() != Some("1") {
        return Err(guard_fail("x_cadence_board", "missing X-Cadence-Board: 1"));
    }
    if let Some(origin) = header_value(request, "Origin") {
        if !origin_allowed(&origin, opts.port, &opts.allow_hosts, &opts.allow_origins) {
            return Err(guard_fail(
                "origin",
                &format!("origin '{origin}' is not a board origin"),
            ));
        }
    }
    if let Some(sfs) = header_value(request, "Sec-Fetch-Site") {
        if !sfs.eq_ignore_ascii_case("same-origin") {
            return Err(guard_fail(
                "sec_fetch_site",
                &format!("sec-fetch-site '{sfs}' must be 'same-origin'"),
            ));
        }
    }
    Ok(())
}

/// Read a request body, stopping at `cap + 1` — an oversized upload is
/// refused without ever buffering it whole.
pub(crate) fn read_body(request: &mut Request, cap: u64) -> std::result::Result<Vec<u8>, HttpResp> {
    let mut buf = Vec::new();
    let mut limited = request.as_reader().take(cap + 1);
    if let Err(e) = limited.read_to_end(&mut buf) {
        return Err(err_response(400, &format!("body read failed: {e}")));
    }
    if buf.len() as u64 > cap {
        return Err(err_response(
            413,
            &format!("body is over the {cap}-byte cap"),
        ));
    }
    Ok(buf)
}

pub(crate) fn parse_json<T: for<'de> Deserialize<'de>>(
    bytes: &[u8],
) -> std::result::Result<T, HttpResp> {
    serde_json::from_slice(bytes).map_err(|e| err_response(400, &format!("bad request json: {e}")))
}

/// A write op's outcome → HTTP response. Conflicts are 409 with the
/// reason; success re-reads the issue and returns the fresh card and
/// detail payloads so the UI needs no second fetch.
pub(crate) fn write_reply(
    pm: &Pm,
    state_dir: &Path,
    id: &str,
    out: Value,
    created: bool,
    policy_actor: &str,
) -> HttpResp {
    if out.get("conflict").is_some() {
        let mut body = out.clone();
        let msg = match out["conflict"].as_str() {
            Some("if_rev") => "if_rev does not match issue.md — re-read and retry".to_string(),
            Some("status_derived") => out["reason"]
                .as_str()
                .unwrap_or("status is derived")
                .to_string(),
            Some("exists") => format!(
                "artifact '{}' already exists",
                out["artifact"].as_str().unwrap_or_default()
            ),
            _ => "conflict".to_string(),
        };
        body["error"] = json!(msg);
        // The fresh card lets the caller resync on the spot.
        if let Ok((card, _)) = issue_payloads(pm, state_dir, id, policy_actor) {
            body["card"] = card;
        }
        let bytes = serde_json::to_vec_pretty(&body).unwrap_or_default();
        let mut resp = Response::from_data(bytes).with_status_code(StatusCode(409));
        resp.add_header(Header::from_bytes("Content-Type", "application/json").unwrap());
        return resp;
    }
    match issue_payloads(pm, state_dir, id, policy_actor) {
        Ok((card, detail)) => {
            let warnings = out.get("warnings").cloned().unwrap_or(json!([]));
            let mut body = json!({"issue": detail, "card": card, "warnings": warnings});
            if policy_actor != "operator" {
                body["tracker_only"] = json!(true);
            }
            // CAD-447: an answer's delivery to the asker.
            if let Some(route) = out.get("route") {
                body["route"] = route.clone();
            }
            if let Some(silent) = out.get("silent") {
                body["silent"] = silent.clone();
            }
            if let Some(outcomes) = out.get("mention_outcomes") {
                body["mention_outcomes"] = outcomes.clone();
            }
            let body = serde_json::to_vec_pretty(&body).unwrap_or_default();
            let mut resp = Response::from_data(body).with_status_code(StatusCode(if created {
                201
            } else {
                200
            }));
            resp.add_header(Header::from_bytes("Content-Type", "application/json").unwrap());
            resp
        }
        Err(e) => err_response(500, &format!("write committed but reload failed: {e}")),
    }
}

/// Map a writer error to an HTTP status: unknown ids are 404, rejections
/// are 400, internals are 500.
pub(crate) fn write_err(e: &Error) -> HttpResp {
    match e {
        Error::Rejected(m) if m.starts_with("Unknown issue") => err_response(404, m),
        Error::Rejected(m) => err_response(400, m),
        // A coded refusal (`Error::invalid`) keeps its stable code on the wire
        // so the board can branch on it instead of showing raw text.
        Error::Structured(_) if e.kind() == "rejected" && e.code().is_some() => {
            let code = e.code().unwrap_or_default();
            let status = if matches!(
                code,
                "project_archived"
                    | "blocked"
                    | "revision_conflict"
                    | "already_archived"
                    | "not_archived"
            ) {
                409
            } else {
                400
            };
            coded_response(status, code, &e.to_string(), None)
        }
        other => err_response(500, &other.to_string()),
    }
}

/// `needle`'s first offset in `hay`.
pub(crate) fn find_sub(hay: &[u8], needle: &[u8]) -> Option<usize> {
    if needle.is_empty() || hay.len() < needle.len() {
        return None;
    }
    hay.windows(needle.len()).position(|w| w == needle)
}

pub(crate) type Multipart = (std::collections::BTreeMap<String, String>, Option<Vec<u8>>);

/// The simplest multipart reader that is still strict — and byte-safe:
/// file payloads never pass through a UTF-8 decode. The body must be
/// `--b\r\n<part-headers>\r\n\r\n<payload>\r\n--b\r\n…\r\n--b--`.
/// Named fields land in `fields`; the FIRST `file` part's raw payload
/// is the upload. A payload containing `\r\n--b` truncates early —
/// the boundary is the client's own random marker, as the format
/// intends.
pub(crate) fn parse_multipart(
    body: &[u8],
    boundary: &str,
) -> std::result::Result<Multipart, String> {
    let delim = format!("--{boundary}").into_bytes();
    let crlf_delim = {
        let mut v = b"\r\n".to_vec();
        v.extend_from_slice(&delim);
        v
    };
    let mut fields = std::collections::BTreeMap::new();
    let mut file = None;
    let mut pos = 0;
    loop {
        if !body[pos..].starts_with(&delim) {
            return Err("multipart part does not start with the boundary".to_string());
        }
        pos += delim.len();
        if body[pos..].starts_with(b"--") {
            break; // the final delimiter
        }
        if body[pos..].starts_with(b"\r\n") {
            pos += 2;
        } else {
            return Err("multipart boundary is not followed by a part".to_string());
        }
        let rest = &body[pos..];
        let Some(hdr_len) = find_sub(rest, b"\r\n\r\n") else {
            return Err("multipart part with no header/body split".to_string());
        };
        let headers = String::from_utf8_lossy(&rest[..hdr_len]);
        let content_start = pos + hdr_len + 4;
        let Some(rel_end) = find_sub(&body[content_start..], &crlf_delim) else {
            return Err("multipart part never terminates".to_string());
        };
        let payload = &body[content_start..content_start + rel_end];
        let mut name = None;
        let mut filename = None;
        for line in headers.lines() {
            if line
                .to_ascii_lowercase()
                .starts_with("content-disposition:")
            {
                for seg in line.split(';') {
                    let seg = seg.trim();
                    if let Some(v) = seg.strip_prefix("name=") {
                        name = Some(v.trim_matches('"').to_string());
                    } else if let Some(v) = seg.strip_prefix("filename=") {
                        filename = Some(v.trim_matches('"').to_string());
                    }
                }
            }
        }
        match name.as_deref() {
            Some("file") => {
                if file.is_none() {
                    file = Some(payload.to_vec());
                    // The part's own filename rides as `filename` — a
                    // display hint only; the daemon sanitizes it.
                    if let Some(f) = filename {
                        fields.entry("filename".to_string()).or_insert(f);
                    }
                }
            }
            Some(n) => {
                fields.insert(n.to_string(), String::from_utf8_lossy(payload).to_string());
            }
            None => {}
        }
        pos = content_start + rel_end + 2;
    }
    Ok((fields, file))
}

/// The actor a request would write as, header-wise, and the tailnet
/// proof behind it — `/api/meta`'s `actor` and `tailnet_proof`. A
/// request [`tailnet_proxy`] proves came through `tailscale serve`
/// writes as its `Tailscale-User-Login` ([`proxied_actor`]) — or not at
/// all when it carries none; any other request as the plain operator,
/// and the header is never considered. `tailnet_proof` is `null` for a
/// request that is not tailnet-shaped, `{"proven": true, "login"}`, or
/// `{"proven": false, "check", "why"}` naming the check that refused.
pub(crate) fn request_identity(request: &Request, opts: &ServeOpts) -> (String, Value) {
    match tailnet_proxy(request, opts) {
        None => (UI_ACTOR.to_string(), Value::Null),
        Some(Ok(())) => {
            match proxied_actor(header_value(request, "Tailscale-User-Login").as_deref()) {
                Ok(actor) => (actor, json!({"proven": true, "login": true})),
                Err(_) => (
                    NO_TAILNET_LOGIN.to_string(),
                    json!({"proven": true, "login": false}),
                ),
            }
        }
        Some(Err(r)) => (
            UI_ACTOR.to_string(),
            json!({"proven": false, "check": r.check.as_str(), "why": r.why}),
        ),
    }
}

/// `/api/meta`'s actor for a proven proxy request without a login.
pub(crate) const NO_TAILNET_LOGIN: &str = "none (tailnet request without a login — writes refused)";

/// The actor of a request proven to come through the serve proxy:
/// `<login> (tailscale)` from its `Tailscale-User-Login`. A proven
/// request with no usable login — a Funnel client from the internet, a
/// tagged node — names nobody, so it is refused rather than written as
/// `operator (ui)`.
pub(crate) fn proxied_actor(login: Option<&str>) -> std::result::Result<String, String> {
    login
        .and_then(sanitize_actor)
        .map(|l| format!("{l} (tailscale)"))
        .ok_or_else(|| {
            "the tailscale proxy sent no usable Tailscale-User-Login — a Funnel or \
             tagged-node client names nobody to write as"
                .to_string()
        })
}

/// Is this request from the `tailscale serve` proxy (CAD-336)? `None`
/// — not tailnet-shaped at all (tailscale mode off, or the Host is not
/// the tailnet name). `Some(Ok)` — tailnet-shaped and proven by
/// [`crate::tailnet_proof::prove`]. `Some(Err)` — tailnet-shaped but
/// unproven: Host and loopback are caller-controlled, so the identity
/// headers are not trusted.
/// Does the request name the tailnet host — did it come (or claim to
/// come) through `tailscale serve`? Proof aside.
pub(crate) fn tailnet_host(request: &Request, opts: &ServeOpts) -> bool {
    let Some((dns, _)) = opts.tailnet.as_ref() else {
        return false;
    };
    let host = header_value(request, "Host").unwrap_or_default();
    let name = host.split(':').next().unwrap_or_default();
    name.eq_ignore_ascii_case(dns)
}

pub(crate) fn tailnet_proxy(
    request: &Request,
    opts: &ServeOpts,
) -> Option<std::result::Result<(), crate::tailnet_proof::Refusal>> {
    if !tailnet_host(request, opts) {
        return None;
    }
    // CAD-760: the proxy's socket is matched on the full four-tuple.
    let server = super::operator::concrete_board_server(opts);
    Some(match (request.remote_addr(), server) {
        (Some(peer), Ok(server)) => crate::tailnet_proof::prove(
            opts.tailscaled_socket.as_deref(),
            &opts.tailnet_latch,
            server,
            *peer,
        ),
        (None, _) => Err(crate::tailnet_proof::Refusal {
            check: crate::tailnet_proof::Check::ClientSocket,
            why: "the request has no peer address".to_string(),
        }),
        (_, Err(why)) => Err(crate::tailnet_proof::Refusal {
            check: crate::tailnet_proof::Check::ClientSocket,
            why,
        }),
    })
}

/// The live agents a write can be attributed to, read over the
/// daemon's `agent_list` RPC:
///
/// - registered panes, pane pid → alias — the same rows the daemon's
///   slot identity resolves against (`pty` endpoints with a pid and a
///   generation);
/// - managed endpoints (CAD-335), provider pid → alias — a claude or
///   codex `managed`/`managed-ws` endpoint with a pid: the provider
///   process the daemon launched, the same pid its build-slot
///   enrollment roots at. The daemon clears the pid when the endpoint
///   closes, stops or errors.
///
/// Each pid comes with the process start time the daemon recorded
/// with it (`pid_start`, CAD-385) and is classified against `/proc`
/// now ([`crate::peer::AgentPids`]): a reused pid attributes nothing,
/// and a row without one — an older daemon's list — refuses a write
/// tied to it.
///
/// No store file means no agent was ever registered here: provably no
/// agents. A store the daemon cannot answer for is an error.
///
/// `budget` bounds this one required identity read when the caller is a
/// courtesy metadata read (CAD-1193); every guard caller passes
/// `None` and keeps the full RPC bound. Either way the answer comes
/// only from the daemon — a failed read maps nothing, so a stalled
/// `agent_list` denies attribution, it never skips the check.
pub(crate) fn agent_roots(
    state_dir: &Path,
    budget: Option<client::MetaBudget>,
) -> std::result::Result<crate::peer::AgentRoots, String> {
    if !state_dir.join("cadence.sqlite3").exists() {
        return Ok(crate::peer::AgentRoots::default());
    }
    let listed = match budget {
        Some(b) => b.read(state_dir, "agent_list", json!({})),
        None => client::rpc(state_dir, "agent_list", json!({})),
    };
    let list = listed.map_err(|e| format!("the daemon cannot list registered agents ({e})"))?;
    let agents = list["agents"]
        .as_array()
        .ok_or_else(|| "the daemon's agent list is malformed".to_string())?;
    let mut panes = Vec::new();
    let mut managed = Vec::new();
    for a in agents {
        let (Some(pid), Some(alias)) = (
            a["pid"].as_u64().and_then(|p| u32::try_from(p).ok()),
            a["alias"].as_str(),
        ) else {
            continue;
        };
        let row = (alias.to_string(), pid, a["pid_start"].as_u64());
        let kind = a["endpoint_kind"].as_str().unwrap_or_default();
        if kind == "pty" && !a["generation"].is_null() {
            panes.push(row);
        } else if pid > 1
            && registry::enrolls_build_slots(a["provider"].as_str().unwrap_or_default(), kind)
        {
            managed.push(row);
        }
    }
    Ok(crate::peer::AgentRoots {
        panes: crate::peer::AgentPids::classify(panes),
        managed: crate::peer::AgentPids::classify(managed),
    })
}

/// The login lands in a commit `Actor:` trailer — take the first
/// whitespace-free token of printable ASCII, bounded, else no trust.
pub(crate) fn sanitize_actor(raw: &str) -> Option<String> {
    let tok = raw.split_whitespace().next().unwrap_or_default();
    if tok.is_empty()
        || tok.len() > 120
        || !tok.chars().all(|c| c.is_ascii() && !c.is_ascii_control())
    {
        return None;
    }
    Some(tok.to_string())
}

pub(crate) fn coded_response(
    status: u16,
    code: &str,
    message: &str,
    revision: Option<i64>,
) -> HttpResp {
    let body = serde_json::to_vec_pretty(&json!({
        "error": message,
        "code": code,
        "revision": revision,
    }))
    .unwrap_or_default();
    let mut resp = Response::from_data(body).with_status_code(StatusCode(status));
    resp.add_header(Header::from_bytes("Content-Type", "application/json").unwrap());
    resp
}

/// One explorer write: the row's action and bound id, relayed with the
/// board's public proof — the same call the chain made after parsing the
/// path (CAD-1682).
pub(super) fn explorer_write(
    request: &mut Request,
    state_dir: &Path,
    opts: &ServeOpts,
    caller: Option<&operator::Caller>,
    action: app_explorer::WriteAction,
    install: Option<&str>,
) -> HttpResp {
    let relay = operator::public_relay(request, opts);
    app_explorer::write(request, action, install, caller, relay, state_dir, opts)
}

/// Seconds a client should wait before retrying a busy daemon.
pub(crate) const BUSY_RETRY_AFTER_SECS: u32 = 2;

/// A daemon `busy` refusal (`resource_busy`: another writer holds the PM
/// lock) is transient, not a bad request: 503 with `Retry-After`, the
/// daemon's own code kept in the body. `None` for every other error.
pub(crate) fn busy_response(e: &Error) -> Option<HttpResp> {
    if e.kind() != "busy" {
        return None;
    }
    let mut resp = coded_response(
        503,
        e.code().unwrap_or("resource_busy"),
        &e.to_string(),
        None,
    );
    resp.add_header(Header::from_bytes("Retry-After", BUSY_RETRY_AFTER_SECS.to_string()).unwrap());
    Some(resp)
}

/// `GET /api/issues/:id/artifacts/:name` — the constrained read. The
/// name must satisfy the write grammar, resolve to a real regular file
/// inside that issue's `artifacts/` (symlinks refused), and is served
/// inline only for a small allowlist; everything else — and always html,
/// svg, xml, js, pdf — downloads as an octet-stream attachment so a
/// rendered report can never drive the write API.
pub(crate) fn artifact_response(view: &board::View, name: &str) -> HttpResp {
    if !model::valid_artifact_name(name) {
        return err_response(400, "bad artifact name");
    }
    let dir = view.issue.dir.join("artifacts");
    let path = dir.join(name);
    if !board::is_real_dir(&dir) || !board::is_real_file(&path) {
        return err_response(404, "no such artifact");
    }
    let Ok(bytes) = std::fs::read(&path) else {
        return err_response(500, "artifact read failed");
    };
    let ext = name
        .rsplit('.')
        .next()
        .unwrap_or_default()
        .to_ascii_lowercase();
    let (mime, inline) = match ext.as_str() {
        "txt" | "md" | "log" | "json" | "jsonl" | "yaml" | "yml" | "toml" | "rs" | "ts" | "tsx"
        | "css" | "diff" | "patch" => ("text/plain; charset=utf-8", true),
        "png" => ("image/png", true),
        "jpg" | "jpeg" => ("image/jpeg", true),
        "gif" => ("image/gif", true),
        "webp" => ("image/webp", true),
        _ => ("application/octet-stream", false),
    };
    let mut resp = Response::from_data(bytes);
    resp.add_header(Header::from_bytes("Content-Type", mime).unwrap());
    resp.add_header(
        Header::from_bytes("Content-Security-Policy", "sandbox; default-src 'none'").unwrap(),
    );
    resp.add_header(Header::from_bytes("Cache-Control", "no-store").unwrap());
    if !inline {
        resp.add_header(
            Header::from_bytes(
                "Content-Disposition",
                format!("attachment; filename=\"{name}\""),
            )
            .unwrap(),
        );
    }
    resp
}

pub(crate) fn send(request: Request, mut resp: HttpResp, head_only: bool) {
    add_security_headers(&mut resp);
    // Only after the route has run its authorization and validation. A
    // validator can never turn an operator-only refusal into a 304.
    let not_modified = request.method() == &Method::Get
        && resp.status_code() == StatusCode(200)
        && resp
            .headers()
            .iter()
            .find(|h| h.field.equiv("ETag"))
            .is_some_and(|etag| {
                header_value(&request, "If-None-Match").is_some_and(|values| {
                    values.split(',').any(|v| v.trim() == etag.value.as_str())
                })
            });
    if not_modified {
        let mut bare = Response::empty(StatusCode(304));
        for h in resp.headers() {
            bare.add_header(h.clone());
        }
        let _ = request.respond(bare);
    } else if head_only {
        // tiny_http does not strip bodies on HEAD — answer with the
        // same headers as GET, minus the body.
        let mut bare = Response::empty(resp.status_code());
        for h in resp.headers() {
            bare.add_header(h.clone());
        }
        let _ = request.respond(bare);
    } else {
        let _ = request.respond(resp);
    }
}

/// Merge the `by_issue` runtime strip into an issue detail — it gets
/// `agents: [{alias, task, task_state, state, message, resume}]` only when
/// a job actually binds agents to the issue.
pub(crate) fn with_agents(
    mut payload: IssueDetail,
    by_issue: &BTreeMap<String, Vec<CardAgent>>,
    id: &str,
) -> Value {
    payload.agents = by_issue.get(id).cloned();
    serde_json::to_value(payload).expect("issue detail serializes")
}
