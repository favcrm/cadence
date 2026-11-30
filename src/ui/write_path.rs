//! The I2 write path: the four cross-site guards (`write_guard`), the
//! write-route dispatcher (`write_route`) and every mutating handler it
//! fans out to, plus the shared response plumbing (`send`, `coded_response`,
//! `write_reply`) the read side reuses.

use std::collections::{BTreeMap, HashMap};
use std::io::Read;
use std::path::Path;

use cadence_core::board_api::{
    AgentProfileReq, AgentRegisterReq, CardAgent, CommentReq, IssueDetail, LinkReq, NewIssueReq,
    PatchReq, RefReq, ReportReq,
};
use serde::Deserialize;
use serde_json::{json, Value};
use tiny_http::{Header, Method, Request, Response, StatusCode};

use super::endpoints::RouteId;
use super::operator::RouteClass;
use super::serve::{add_security_headers, err_response, json_response};
use super::ServeOpts;
use super::{
    app_assistant, app_audiences, app_content, app_contexts, app_explorer, app_media, app_records,
    app_release, app_runs, app_screens, app_social_drafts, approvals, apps, business_templates,
    connections, credential_entry, crm_send, crm_smtp, endpoints, home, lane, operator, read_model,
    routines, social_publish, stages, threads, updates, whatsapp, wiki, workflows,
};
use crate::adapter::registry;
use crate::client;
use crate::error::{Error, Result};
use crate::issue::{board, model, report, write as issue_write, Pm};

// ---------- write path (I2) ----------

/// JSON write bodies are small — fields, links, a comment, a body
/// replace. Artifact bytes go through the octet-stream route, capped at
/// `artifact_max_bytes` while reading.
pub(crate) const JSON_CAP: u64 = 256 * 1024;

/// The actor an operator write commits as — visible in `git log`
/// subjects. A pane's write commits as its alias
/// ([`operator::board_caller`]).
pub(crate) use super::UI_ACTOR;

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
        if let Ok((card, _)) = issue_payloads(pm, state_dir, id) {
            body["card"] = card;
        }
        let bytes = serde_json::to_vec_pretty(&body).unwrap_or_default();
        let mut resp = Response::from_data(bytes).with_status_code(StatusCode(409));
        resp.add_header(Header::from_bytes("Content-Type", "application/json").unwrap());
        return resp;
    }
    match issue_payloads(pm, state_dir, id) {
        Ok((card, detail)) => {
            let warnings = out.get("warnings").cloned().unwrap_or(json!([]));
            let mut body = json!({"issue": detail, "card": card, "warnings": warnings});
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

/// CAD-140: `POST /api/reports` — the board's report/idea composer.
/// This is `cadence report`'s write path (`report::file`), not a bare
/// issue create: bodies pass the secret scan and prose scrub, the
/// context block is captured, intake kind/tags take their canonical
/// shape, and the PM inbox gets its heads-up line. Routing is
/// `report::file`'s: an idea files into `project` (the viewed board),
/// every other kind files into the `cadence` project. Answers the
/// filed report's `{issue, card}` plus the filing record, 201.
pub(crate) fn post_report(
    request: &mut Request,
    state_dir: &Path,
    pm_dir: &Path,
    actor: &str,
) -> HttpResp {
    let bytes = match read_body(request, JSON_CAP) {
        Ok(b) => b,
        Err(resp) => return resp,
    };
    let req: ReportReq = match parse_json(&bytes) {
        Ok(r) => r,
        Err(resp) => return resp,
    };
    let kind = match req.kind.trim() {
        "question" => report::Kind::Question,
        "feedback" => report::Kind::Feedback,
        "idea" => report::Kind::Idea,
        "bug" => report::Kind::Bug,
        other => {
            return err_response(
                400,
                &format!("report kind is question, feedback, idea or bug — not '{other}'"),
            );
        }
    };
    let title = req.title.trim();
    if title.is_empty() {
        return err_response(400, "a report needs a title");
    }
    if title.chars().count() > 200 {
        return err_response(400, "report title exceeds 200 characters");
    }
    let pm = match Pm::at(pm_dir) {
        Ok(pm) => pm,
        Err(e) => return err_response(503, &e.to_string()),
    };
    // Ideas file into the viewed board; the project flag always wins
    // in `report::file`. Every other kind is about cadence itself and
    // files into the `cadence` project from wherever it is filed.
    let project_flag = match kind {
        report::Kind::Idea => Some(req.project.as_str()),
        _ => None,
    };
    let text = match req.body.as_deref().map(str::trim).filter(|b| !b.is_empty()) {
        Some(details) => format!("{title}\n\n{details}"),
        None => title.to_string(),
    };
    // No shell cwd answers for a browser file: the state dir stands
    // in, so the context block names the board service honestly and
    // no tracker checkout is claimed as the reporter's repo.
    let out = match report::file(
        &pm,
        kind,
        project_flag,
        None,
        req.priority.as_deref(),
        &text,
        actor,
        state_dir,
        state_dir,
    ) {
        Ok(out) => out,
        // The intake path refuses bad input (oversize bodies, the
        // secret scan) as rejections — 400 with the reason, never a
        // 500: nothing was written and the caller can fix the text.
        Err(e) if e.kind() == "rejected" => return err_response(400, &e.to_string()),
        Err(e) => return write_err(&e),
    };
    let id = out["id"].as_str().unwrap_or_default().to_string();
    match issue_payloads(&pm, state_dir, &id) {
        Ok((card, detail)) => {
            let body = json!({
                "issue": detail, "card": card,
                "warnings": out.get("secret_warnings").cloned().unwrap_or(json!([])),
                "report": out,
            });
            let bytes = serde_json::to_vec_pretty(&body).unwrap_or_default();
            let mut resp = Response::from_data(bytes).with_status_code(StatusCode(201));
            resp.add_header(Header::from_bytes("Content-Type", "application/json").unwrap());
            resp
        }
        Err(e) => err_response(500, &format!("report filed but reload failed: {e}")),
    }
}

/// Maps a setup location to the `(provider, endpoint_kind)` pair the daemon
/// registers. `cloud` pins both to `sandbox`; `local` needs the explicit
/// pair and refuses `sandbox`, which only Cloud may set.
fn resolve_location(req: &AgentRegisterReq) -> std::result::Result<(String, String), String> {
    match req.location.as_deref().map(str::trim).unwrap_or_default() {
        "local" => {
            let provider = req.provider.as_deref().map(str::trim).unwrap_or_default();
            let endpoint = req
                .endpoint_kind
                .as_deref()
                .map(str::trim)
                .unwrap_or_default();
            if provider.is_empty() || endpoint.is_empty() {
                return Err("a local agent needs a provider and endpoint kind".into());
            }
            if provider == "sandbox" || endpoint == "sandbox" {
                return Err("sandbox is a cloud location - choose Cloud".into());
            }
            Ok((provider.to_string(), endpoint.to_string()))
        }
        "cloud" => {
            if req.provider.is_some() || req.endpoint_kind.is_some() {
                return Err("cloud sets provider and endpoint kind itself".into());
            }
            Ok(("sandbox".to_string(), "sandbox".to_string()))
        }
        other => Err(format!("location is local or cloud - not '{other}'")),
    }
}

/// `POST /api/agent-profiles` (CAD-1989): a hire saves a profile and launches
/// nothing. The operator gate ran in `admit`; the daemon proves it again.
pub(crate) fn post_agent_profile(request: &mut Request, state_dir: &Path) -> HttpResp {
    let bytes = match read_body(request, JSON_CAP) {
        Ok(b) => b,
        Err(resp) => return resp,
    };
    let req: AgentProfileReq = match parse_json(&bytes) {
        Ok(r) => r,
        Err(resp) => return resp,
    };
    let params = json!({
        "alias": req.alias.trim(),
        "catalogue": req.catalogue,
        "job": req.job,
        "model": req.model,
    });
    match client::rpc(state_dir, "agent_profile_create", params) {
        Ok(profile) => {
            let bytes = serde_json::to_vec_pretty(&json!({"profile": profile})).unwrap_or_default();
            let mut resp = Response::from_data(bytes).with_status_code(StatusCode(201));
            resp.add_header(Header::from_bytes("Content-Type", "application/json").unwrap());
            resp
        }
        Err(err) => super::home::rpc_err(&err, "agent_profile_create"),
    }
}

/// `POST /api/agents`: register one agent through the daemon's
/// `agent_register` (`rpc_register`). The operator gate ran in `admit`;
/// the daemon applies the same validation a CLI registration does.
pub(crate) fn post_agent(request: &mut Request, state_dir: &Path) -> HttpResp {
    let bytes = match read_body(request, JSON_CAP) {
        Ok(b) => b,
        Err(resp) => return resp,
    };
    let req: AgentRegisterReq = match parse_json(&bytes) {
        Ok(r) => r,
        Err(resp) => return resp,
    };
    let (provider, endpoint_kind) = match resolve_location(&req) {
        Ok(pair) => pair,
        Err(message) => return err_response(400, &message),
    };
    let params = json!({
        "alias": req.alias.trim(),
        "provider": provider,
        "endpoint_kind": endpoint_kind,
        "role": req.role,
        "team_role": req.team_role,
        "model_policy": req.model_policy,
        "cwd": req.cwd,
        "sandbox": req.sandbox,
        "instructions": req.instructions,
        "params": req.params,
    });
    match client::rpc(state_dir, "agent_register", params) {
        Ok(mut out) => {
            // CAD-1752: brief a board-registered agent as `join` does.
            crate::briefing::brief_registered(
                state_dir,
                req.alias.trim(),
                req.instructions.as_deref(),
                &mut out,
            );
            json_response(out)
        }
        Err(err) => super::home::rpc_err(&err, "agent_register"),
    }
}

/// Fresh card + detail payloads for one id after a write.
pub(crate) fn issue_payloads(pm: &Pm, state_dir: &Path, id: &str) -> Result<(Value, Value)> {
    let read = read_model::get(state_dir, &pm.dir).board(pm, None);
    let by_id: HashMap<String, &board::View> = read
        .views
        .iter()
        .map(|v| (v.issue.front.id.clone(), v))
        .collect();
    let view = by_id
        .get(id)
        .ok_or_else(|| Error::rejected(format!("unknown issue '{id}'")))?;
    let ctx = read.ctx(&by_id);
    Ok((
        read.card(&ctx, view),
        with_agents(
            crate::issue::work::detail(&pm.dir, &ctx, view),
            &read.by_issue,
            id,
        ),
    ))
}

/// `POST /api/projects`: create a project through the daemon's `project_new`
/// RPC. The operator gate ran in `admit`; the daemon verifies the operator
/// connection again before writing `project.yaml`.
pub(crate) fn post_project(request: &mut Request, state_dir: &Path) -> HttpResp {
    #[derive(Deserialize)]
    #[serde(deny_unknown_fields)]
    struct ProjectCreateReq {
        name: Option<String>,
        key: Option<String>,
        prefix: Option<String>,
        goal: Option<String>,
        preset: Option<String>,
        client: Option<String>,
        target_date: Option<String>,
        financials_enabled: Option<bool>,
        visibility: Option<String>,
        repo: Option<String>,
    }

    const PRESETS: &[&str] = cadence_core::issue::PRESETS;

    let bytes = match read_body(request, JSON_CAP) {
        Ok(b) => b,
        Err(resp) => return resp,
    };
    let req: ProjectCreateReq = match parse_json(&bytes) {
        Ok(r) => r,
        Err(resp) => return resp,
    };

    let name = match req.name {
        Some(raw) => {
            let trimmed = raw.trim();
            if trimmed.is_empty() {
                return coded_response(
                    400,
                    "validation_failed",
                    "project name cannot be blank",
                    None,
                );
            }
            if trimmed.chars().count() > 120 {
                return coded_response(
                    400,
                    "validation_failed",
                    "project name exceeds 120 characters",
                    None,
                );
            }
            Some(trimmed.to_string())
        }
        None => None,
    };

    let key = match req.key {
        Some(raw) => raw.trim().to_string(),
        None => match name.as_deref() {
            Some(n) => slugify_project_key(n),
            None => {
                return coded_response(
                    400,
                    "validation_failed",
                    "project name or key is required",
                    None,
                );
            }
        },
    };
    if let Err(err) = crate::issue::project_new::check_key(&key) {
        return coded_response(400, "validation_failed", &err.to_string(), None);
    }

    let preset = match req.preset {
        Some(raw) => {
            let trimmed = raw.trim();
            if !PRESETS.contains(&trimmed) {
                return coded_response(
                    400,
                    "validation_failed",
                    &format!(
                        "'preset' must be one of {} (got '{trimmed}')",
                        PRESETS.join(", ")
                    ),
                    None,
                );
            }
            Some(trimmed.to_string())
        }
        None => None,
    };

    let visibility = match req.visibility {
        Some(raw) => match crate::issue::cli::PolicyVisibility::from_wire(raw.trim()) {
            Some(v) => Some(v),
            None => {
                return coded_response(
                    400,
                    "validation_failed",
                    "'visibility' must be workspace-visible or private",
                    None,
                );
            }
        },
        None => None,
    };

    let prefix = match req.prefix {
        Some(raw) => {
            let trimmed = raw.trim();
            if let Err(err) = cadence_core::issue::check_prefix(trimmed) {
                return coded_response(400, "validation_failed", &err.to_string(), None);
            }
            Some(trimmed.to_string())
        }
        None => None,
    };

    let goal = req
        .goal
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string);
    let client_name = req
        .client
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string);
    let target_date = match req
        .target_date
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        Some(raw) => match cadence_core::issue::check_iso_date(raw) {
            Ok(d) => Some(d),
            Err(err) => return coded_response(400, "validation_failed", &err.to_string(), None),
        },
        None => None,
    };
    let repo = req
        .repo
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string);

    let mut params = serde_json::Map::new();
    params.insert("key".to_string(), json!(key));
    if let Some(name) = &name {
        params.insert("name".to_string(), json!(name));
    }
    if let Some(prefix) = &prefix {
        params.insert("prefix".to_string(), json!(prefix));
    }
    if let Some(goal) = &goal {
        params.insert("goal".to_string(), json!(goal));
    }
    if let Some(preset) = &preset {
        params.insert("preset".to_string(), json!(preset));
    }
    if let Some(client_name) = &client_name {
        params.insert("client".to_string(), json!(client_name));
    }
    if let Some(target_date) = &target_date {
        params.insert("target_date".to_string(), json!(target_date));
    }
    if let Some(fin) = req.financials_enabled {
        params.insert("financials_enabled".to_string(), json!(fin));
    }
    if let Some(repo) = &repo {
        params.insert("repo".to_string(), json!(repo));
    }
    if let Some(vis) = visibility {
        params.insert("visibility".to_string(), json!(vis.wire()));
    }

    match client::rpc(state_dir, "project_new", Value::Object(params)) {
        Ok(out) => {
            let changed = out.get("changed").and_then(Value::as_bool).unwrap_or(false);
            let out_prefix = out
                .get("prefix")
                .and_then(Value::as_str)
                .map(str::to_string)
                .or(prefix)
                .unwrap_or_default();
            let repos = if let Some(arr) = out.get("repos").and_then(Value::as_array) {
                Value::Array(arr.clone())
            } else if let Some(repo_path) = out.get("repo").and_then(Value::as_str) {
                json!([{
                    "path": repo_path,
                    "remote": out.get("remote").and_then(Value::as_str),
                }])
            } else {
                json!([])
            };
            let fin_enabled = out
                .get("financials_enabled")
                .and_then(Value::as_bool)
                .or(req.financials_enabled);
            let body = json!({
                "project": {
                    "key": key,
                    "name": name.as_deref().unwrap_or(&key),
                    "prefix": out_prefix,
                    "goal": goal,
                    "preset": preset,
                    "client": client_name,
                    "target_date": target_date,
                    "financials_enabled": fin_enabled,
                    "components": [],
                    "repos": repos,
                },
                "visibility": visibility.map(|v| v.wire()).unwrap_or("workspace-visible"),
                "duplicate": !changed,
            });
            let bytes = serde_json::to_vec_pretty(&body).unwrap_or_default();
            let mut resp = Response::from_data(bytes).with_status_code(StatusCode(if changed {
                201
            } else {
                200
            }));
            resp.add_header(Header::from_bytes("Content-Type", "application/json").unwrap());
            resp
        }
        Err(err) => project_create_rpc_err(&err),
    }
}

fn slugify_project_key(name: &str) -> String {
    let mut out = String::new();
    let mut prev_hyphen = true;
    for ch in name.chars() {
        if ch.is_ascii_alphanumeric() {
            out.push(ch.to_ascii_lowercase());
            prev_hyphen = false;
        } else if !prev_hyphen {
            out.push('-');
            prev_hyphen = true;
        }
    }
    while out.ends_with('-') {
        out.pop();
    }
    if out.len() > 32 {
        out.truncate(32);
        while out.ends_with('-') {
            out.pop();
        }
    }
    out
}

fn project_create_rpc_err(err: &Error) -> HttpResp {
    let text = err.to_string();
    if text.starts_with("Daemon is not reachable")
        || text.contains("Unknown method 'project_new'")
        || busy_response(err).is_some()
        || matches!(err, Error::Internal(_))
    {
        return super::home::rpc_err(err, "project_new");
    }
    if err.code() == Some("private_unavailable") {
        return coded_response(400, "private_unavailable", &text, None);
    }
    if text.contains("operator action")
        || text.contains("not provably the operator")
        || matches!(
            err.code(),
            Some("not_permitted" | "operator_only" | "member_role" | "approver_not_allowed")
        )
    {
        return coded_response(403, "not_permitted", &text, None);
    }
    if err.code() == Some("project_exists")
        || (text.starts_with("Project '")
            && (text.contains("exists with ") || text.contains("already exists with ")))
    {
        return coded_response(409, "project_exists", &text, None);
    }
    if err.code() == Some("prefix_conflict")
        || (text.starts_with("Prefix ") && text.contains("is project "))
    {
        return coded_response(409, "prefix_conflict", &text, None);
    }
    if matches!(err, Error::Rejected(_)) || err.kind() == "rejected" {
        return coded_response(400, "validation_failed", &text, None);
    }
    super::home::rpc_err(err, "project_new")
}

fn relay_business_rpc(
    request: &mut Request,
    state_dir: &Path,
    method: &str,
    inject: &[(&str, &str)],
    created: bool,
) -> HttpResp {
    let bytes = match read_body(request, JSON_CAP) {
        Ok(b) => b,
        Err(resp) => return resp,
    };
    let mut map = if bytes.iter().all(|b| b.is_ascii_whitespace()) {
        serde_json::Map::new()
    } else {
        match parse_json::<Value>(&bytes) {
            Ok(Value::Object(m)) => m,
            Ok(_) => return err_response(400, "request body must be a JSON object"),
            Err(resp) => return resp,
        }
    };
    for (k, v) in inject {
        map.insert((*k).to_string(), json!(v));
    }
    match client::rpc(state_dir, method, Value::Object(map)) {
        Ok(out) => {
            let body = serde_json::to_vec_pretty(&out).unwrap_or_default();
            let mut resp = Response::from_data(body).with_status_code(StatusCode(if created {
                201
            } else {
                200
            }));
            resp.add_header(Header::from_bytes("Content-Type", "application/json").unwrap());
            resp
        }
        Err(err) if matches!(err, Error::Rejected(_)) || err.kind() == "rejected" => {
            err_response(400, &err.to_string())
        }
        Err(err) => super::home::rpc_err(&err, method),
    }
}

fn relay_agent_project_rpc(
    request: &mut Request,
    state_dir: &Path,
    pm_dir: &Path,
    key: &str,
    caller: Option<&operator::Caller>,
    method: &str,
    created: bool,
) -> HttpResp {
    let Some(caller) = caller else {
        return err_response(500, "unadmitted write");
    };
    let pm = match Pm::at(pm_dir) {
        Ok(pm) => pm,
        Err(e) => return err_response(503, &e.to_string()),
    };
    if crate::issue::project::get(&pm.dir, key)
        .ok()
        .flatten()
        .is_none()
        || super::project_policy::refused(&pm, key, caller.actor())
    {
        return err_response(404, "unknown project");
    }
    relay_business_rpc(request, state_dir, method, &[("project", key)], created)
}

fn post_deliverable_submit(
    request: &mut Request,
    state_dir: &Path,
    pm_dir: &Path,
    id: &str,
    actor: &str,
) -> HttpResp {
    #[derive(Deserialize)]
    #[serde(deny_unknown_fields)]
    struct DeliverableSubmitReq {
        summary: String,
        artifact: Option<String>,
    }
    let bytes = match read_body(request, JSON_CAP) {
        Ok(b) => b,
        Err(resp) => return resp,
    };
    let req: DeliverableSubmitReq = match parse_json(&bytes) {
        Ok(r) => r,
        Err(resp) => return resp,
    };
    let pm = match Pm::at(pm_dir) {
        Ok(pm) => pm,
        Err(e) => return err_response(503, &e.to_string()),
    };
    if let Ok(issue) = crate::issue::board::find_issue(&pm.dir, id) {
        if super::project_policy::refused(&pm, &issue.project, actor) {
            return err_response(404, "unknown issue");
        }
    }
    match issue_write::submit_deliverable(&pm, id, &req.summary, req.artifact.as_deref(), actor) {
        Ok(out) => write_reply(&pm, state_dir, id, out, false),
        Err(e) => write_err(&e),
    }
}

fn post_deliverable_decide(
    request: &mut Request,
    state_dir: &Path,
    pm_dir: &Path,
    id: &str,
) -> HttpResp {
    let bytes = match read_body(request, JSON_CAP) {
        Ok(b) => b,
        Err(resp) => return resp,
    };
    let mut map = match parse_json::<Value>(&bytes) {
        Ok(Value::Object(m)) => m,
        Ok(_) => return err_response(400, "request body must be a JSON object"),
        Err(resp) => return resp,
    };
    map.insert("id".to_string(), json!(id));
    match client::rpc(state_dir, "issue_deliverable_decide", Value::Object(map)) {
        Ok(out) => match Pm::at(pm_dir) {
            Ok(pm) => write_reply(&pm, state_dir, id, out, false),
            Err(_) => json_response(out),
        },
        Err(err) if matches!(err, Error::Rejected(_)) || err.kind() == "rejected" => {
            err_response(400, &err.to_string())
        }
        Err(err) => super::home::rpc_err(&err, "issue_deliverable_decide"),
    }
}

/// `POST /api/projects/<key>/policy` (CAD-1950): replace a project's
/// recorded access policy.
///
/// The board is a second entry point, not a second writer: this calls the
/// same [`issue_write::set_project_policy`] the CLI does, so the version
/// bump, grant validation, the gate refusal and the tracker commit cannot
/// diverge. The body is `{visibility, members}` in the recorded spelling;
/// `members` is the full grant list and replaces what was there, exactly
/// like `issue project policy --grant`.
///
/// `actor` is the admitted caller's own spelling: the tracker trailer names
/// whoever pressed Save, and a named owner's write must not be attributed to
/// the shared `operator` identity.
fn project_policy_write(request: &mut Request, pm_dir: &Path, key: &str, actor: &str) -> HttpResp {
    #[derive(Deserialize)]
    struct PolicyReq {
        visibility: String,
        #[serde(default)]
        members: Vec<String>,
    }
    let bytes = match read_body(request, JSON_CAP) {
        Ok(b) => b,
        Err(resp) => return resp,
    };
    let req: PolicyReq = match parse_json(&bytes) {
        Ok(r) => r,
        Err(resp) => return resp,
    };
    // An unknown spelling is a refusal, never the default visibility.
    let visibility = match crate::issue::cli::PolicyVisibility::from_wire(&req.visibility) {
        Some(v) => v.recorded(),
        None => return err_response(400, "'visibility' must be workspace-visible or private"),
    };
    let pm = match Pm::at(pm_dir) {
        Ok(pm) => pm,
        Err(e) => return err_response(503, &e.to_string()),
    };
    match issue_write::set_project_policy(&pm, key, visibility, &req.members, actor) {
        Ok(out) => json_response(out),
        // A key with no project answers like an absent one, the same way the
        // read arms do.
        Err(Error::Rejected(m)) if m.starts_with("no project ") => err_response(404, &m),
        Err(e) => write_err(&e),
    }
}

fn project_archive_write(
    request: &mut Request,
    state_dir: &Path,
    pm_dir: &Path,
    key: &str,
    actor: &str,
    archive: bool,
) -> HttpResp {
    #[derive(Deserialize)]
    #[serde(deny_unknown_fields)]
    struct ArchiveReq {
        confirmation: String,
        expected_revision: u64,
    }
    let bytes = match read_body(request, JSON_CAP) {
        Ok(b) => b,
        Err(resp) => return resp,
    };
    let req: ArchiveReq = match parse_json(&bytes) {
        Ok(r) => r,
        Err(resp) => return resp,
    };
    let pm = match Pm::at(pm_dir) {
        Ok(pm) => pm,
        Err(e) => return err_response(503, &e.to_string()),
    };
    let result = if archive {
        match issue_write::project_blockers(&pm, state_dir, key) {
            Ok(blockers) => issue_write::archive_project(
                &pm,
                key,
                &req.confirmation,
                Some(req.expected_revision),
                &blockers,
                actor,
            ),
            Err(e) => Err(e),
        }
    } else {
        issue_write::restore_project(
            &pm,
            key,
            &req.confirmation,
            Some(req.expected_revision),
            actor,
        )
    };
    match result {
        Ok(out) => json_response(out),
        Err(Error::Rejected(m)) if m.starts_with("no project ") => err_response(404, &m),
        Err(e) => write_err(&e),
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
fn explorer_write(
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

pub(crate) fn health_supports_model_defaults(health: &Value) -> bool {
    health["capabilities"].as_array().is_some_and(|caps| {
        caps.iter()
            .any(|cap| cap.as_str() == Some(registry::MODEL_DEFAULTS_CAPABILITY))
    })
}

pub(crate) fn daemon_unavailable(err: &Error) -> bool {
    err.to_string().starts_with("Daemon is not reachable")
}

/// Health capability is the compatibility gate. An older daemon stays
/// reachable and answers `health` without `model_defaults`.
pub(crate) fn require_model_defaults(state_dir: &Path) -> std::result::Result<(), HttpResp> {
    match client::rpc(state_dir, "health", json!({})) {
        Err(err) => Err(coded_response(
            503,
            "daemon_unavailable",
            &err.to_string(),
            None,
        )),
        Ok(health) => {
            if health_supports_model_defaults(&health) {
                Ok(())
            } else {
                Err(coded_response(
                    501,
                    "unsupported_daemon",
                    "this daemon does not support model defaults",
                    None,
                ))
            }
        }
    }
}

pub(crate) fn settings_rpc_error(err: Error) -> HttpResp {
    if err.kind() == "unknown" {
        return coded_response(409, "outcome_unknown", &err.to_string(), None);
    }
    if daemon_unavailable(&err) {
        return coded_response(503, "daemon_unavailable", &err.to_string(), None);
    }
    if err.kind() == "conflict" {
        return coded_response(409, "revision_conflict", &err.to_string(), err.revision());
    }
    if err.kind() == "internal" {
        return err_response(500, &err.to_string());
    }
    let code = err.code().unwrap_or("invalid_request");
    coded_response(400, code, &err.to_string(), err.revision())
}

pub(crate) fn model_defaults_get(state_dir: &Path, read_only: bool) -> HttpResp {
    if let Err(resp) = require_model_defaults(state_dir) {
        return resp;
    }
    match client::rpc(state_dir, "model_defaults_get", json!({})) {
        Ok(mut snapshot) => {
            if let Some(obj) = snapshot.as_object_mut() {
                obj.insert("read_only".to_string(), json!(read_only));
            }
            json_response(snapshot)
        }
        Err(err) => settings_rpc_error(err),
    }
}

pub(crate) fn read_settings_body(request: &mut Request) -> std::result::Result<Vec<u8>, HttpResp> {
    let cap = crate::model_defaults::MAX_HTTP_BODY_BYTES as u64;
    let mut buf = Vec::new();
    let mut limited = request.as_reader().take(cap + 1);
    if let Err(e) = limited.read_to_end(&mut buf) {
        return Err(coded_response(
            400,
            "invalid_request",
            &format!("body read failed: {e}"),
            None,
        ));
    }
    if buf.len() as u64 > cap {
        return Err(coded_response(
            400,
            "invalid_request",
            &format!("settings body exceeds {cap} bytes"),
            None,
        ));
    }
    Ok(buf)
}

pub(crate) fn agent_settings_get(state_dir: &Path, read_only: bool) -> HttpResp {
    match client::rpc(state_dir, "agent_settings_get", json!({})) {
        Ok(mut snapshot) => {
            if let Some(obj) = snapshot.as_object_mut() {
                obj.insert("read_only".to_string(), json!(read_only));
            }
            json_response(snapshot)
        }
        Err(err) => settings_rpc_error(err),
    }
}

fn agent_settings_body(request: &mut Request) -> std::result::Result<Value, HttpResp> {
    const CAP: u64 = 256 * 1024;
    let mut buf = Vec::new();
    let mut limited = request.as_reader().take(CAP + 1);
    if let Err(e) = limited.read_to_end(&mut buf) {
        return Err(coded_response(
            400,
            "invalid_request",
            &format!("body read failed: {e}"),
            None,
        ));
    }
    if buf.len() as u64 > CAP {
        return Err(coded_response(
            400,
            "invalid_request",
            "settings body exceeds 256 KiB",
            None,
        ));
    }
    let text = std::str::from_utf8(&buf).map_err(|_| {
        coded_response(
            400,
            "invalid_request",
            "settings body must be UTF-8 JSON",
            None,
        )
    })?;
    serde_json::from_str(text).map_err(|_| {
        coded_response(
            400,
            "invalid_request",
            "settings body must be a JSON object",
            None,
        )
    })
}

fn agent_settings_error(err: Error) -> HttpResp {
    if err.kind() == "conflict" {
        let message = err.to_string();
        let revision = message
            .split_once("settings revision is ")
            .map(|(_, token)| token.trim().to_string());
        let body = serde_json::to_vec_pretty(&json!({
            "error": message,
            "code": "revision_conflict",
            "revision": revision,
        }))
        .unwrap_or_default();
        let mut resp = Response::from_data(body).with_status_code(StatusCode(409));
        resp.add_header(Header::from_bytes("Content-Type", "application/json").unwrap());
        return resp;
    }
    settings_rpc_error(err)
}

/// The daemon method one settings subpath relays. The path is parsed by the
/// endpoint table; this is the only place the four operations are named.
fn agent_settings_rpc(op: Option<&str>) -> &'static str {
    match op {
        Some("catalog") => "agent_settings_catalog",
        Some("sync") => "agent_settings_sync",
        Some("preview") => "agent_settings_preview",
        _ => "agent_settings_set",
    }
}

pub(crate) fn agent_settings_post(
    request: &mut Request,
    state_dir: &Path,
    op: Option<&'static str>,
) -> HttpResp {
    let body = match agent_settings_body(request) {
        Ok(body) => body,
        Err(resp) => return resp,
    };
    let (method, params) = if op == Some("catalog") {
        (
            "agent_settings_catalog",
            json!({"provider": body.get("provider").cloned().unwrap_or(Value::Null)}),
        )
    } else if op == Some("sync") {
        (
            "agent_settings_sync",
            json!({
                "expected_revision": body.get("expected_revision").cloned().unwrap_or(Value::Null),
                "profile": body.get("profile").cloned().unwrap_or(Value::Null),
            }),
        )
    } else if op == Some("preview") {
        (
            "agent_settings_preview",
            json!({
                "expected_revision": body.get("expected_revision").cloned().unwrap_or(Value::Null),
                "profile": body.get("profile").cloned().unwrap_or(Value::Null),
                "harness": body.get("harness").cloned().unwrap_or(Value::Null),
            }),
        )
    } else {
        (
            agent_settings_rpc(op),
            json!({
                "expected_revision": body.get("expected_revision").cloned().unwrap_or(Value::Null),
                "config": body.get("config").cloned().unwrap_or(Value::Null),
            }),
        )
    };
    match client::rpc(state_dir, method, params) {
        Ok(mut snapshot) => {
            if method == "agent_settings_set" {
                if let Some(obj) = snapshot.as_object_mut() {
                    obj.insert("read_only".to_string(), json!(false));
                }
            }
            json_response(snapshot)
        }
        Err(err) => agent_settings_error(err),
    }
}

/// `POST /api/settings/model-defaults` — operator-only, admitted by
/// `operator::admit` (session plus process proof) before this runs.
pub(crate) fn model_defaults_post(request: &mut Request, state_dir: &Path) -> HttpResp {
    if let Err(resp) = require_model_defaults(state_dir) {
        return resp;
    }
    let bytes = match read_settings_body(request) {
        Ok(bytes) => bytes,
        Err(resp) => return resp,
    };
    let document = match std::str::from_utf8(&bytes) {
        Ok(text) => text,
        Err(_) => {
            return coded_response(
                400,
                "invalid_request",
                "settings body must be UTF-8 JSON",
                None,
            )
        }
    };
    match client::rpc(
        state_dir,
        "model_defaults_set",
        json!({"document": document}),
    ) {
        Ok(mut snapshot) => {
            if let Some(obj) = snapshot.as_object_mut() {
                obj.insert("read_only".to_string(), json!(false));
            }
            json_response(snapshot)
        }
        Err(err) => settings_rpc_error(err),
    }
}

/// CAD-1374: attach the human-attributed activity receipt to the PM for one
/// mutation. The daemon proves the server-held public session bearer (read
/// from the cookie, never a body field), persists the prepared receipt and
/// returns its canonical context, which the PM carries into the commit. A
/// local (non-public) write passes through unchanged. A public-host write
/// with no bearer is refused as 401, never an anonymous fallback.
pub(crate) fn activity_pm(
    pm: Pm,
    request: &Request,
    opts: &ServeOpts,
    state_dir: &Path,
    action: &str,
    resource: &str,
) -> std::result::Result<Pm, HttpResp> {
    let proof = match operator::public_relay(request, opts) {
        operator::PublicRelay::NotPublic => return Ok(pm),
        operator::PublicRelay::Proven(proof) => proof,
        operator::PublicRelay::Missing => {
            return Err(err_response(401, "board session required for this write"));
        }
    };
    let params = json!({
        "action": action,
        "resource": resource,
        "public_session": proof.token(),
    });
    let receipt =
        client::rpc(state_dir, "pm_activity_prepare", params).map_err(|e| write_err(&e))?;
    pm.with_activity_receipt(&receipt)
        .map_err(|e| write_err(&e))
}

/// Dispatch POST/PATCH/DELETE on the write routes. Every route passes
/// `write_guard` before reading a body or touching the PM dir, and every
/// op goes through `issue::write` — one write path for CLI and API.
#[allow(clippy::too_many_arguments)]
pub(crate) fn write_route(
    mut request: Request,
    method: &Method,
    path: &str,
    query: &dyn Fn(&str) -> Option<String>,
    state_dir: &Path,
    pm_dir: &Path,
    opts: &ServeOpts,
    send: &dyn Fn(Request, HttpResp),
) {
    // CAD-1664: every route the endpoint table owns dispatches from its row —
    // method, admission class and bound parameters in one declaration, so the
    // dispatcher and `route_class` cannot disagree. A path no row owns falls
    // through to the remaining chain below, unchanged.
    if let Some(bound) = endpoints::resolve_or_path(method.as_str(), path) {
        let endpoint = bound.endpoint;
        // Admission runs before the method check for every non-Session row:
        // a read-only board or an unauthenticated caller used to refuse these
        // paths before the arm's own 405, and must still.
        let caller = if endpoint.class == RouteClass::Session {
            None
        } else {
            match operator::admit(&request, method.as_str(), path, state_dir, opts) {
                Ok(caller) => caller,
                Err(resp) => {
                    send(request, resp);
                    return;
                }
            }
        };
        if endpoint.method != method.as_str() {
            send(request, err_response(405, "method not allowed"));
            return;
        }
        // Validators run after admission, so an unauthenticated caller still
        // sees the same refusal it saw before the migration.
        if let Some(resp) = bound.invalid() {
            send(request, resp);
            return;
        }
        let resp = match endpoint.id {
            // The read rows never reach this dispatcher: `read_dispatch`
            // answers them from `handle` before a write is considered.
            RouteId::WorkspaceList
            | RouteId::WorkspaceShow
            | RouteId::ConversationsRead
            | RouteId::ArtifactRead
            | RouteId::ArtifactVersions
            | RouteId::AgentDetail
            | RouteId::AgentRoles
            | RouteId::AutomaticUpdatesGet
            | RouteId::MemberAccessGet
            | RouteId::ProjectLifecycle
            | RouteId::ProjectFinancialsGet => {
                err_response(500, "a read row reached the write dispatcher")
            }
            RouteId::SessionOpen => operator::open(&mut request, state_dir, opts),
            RouteId::SessionLogout => operator::logout(&request, state_dir, opts),
            RouteId::SessionDeviceCode => operator::device_code(&mut request, state_dir, opts),
            RouteId::SessionDevicePoll => operator::device_poll(&mut request, state_dir, opts),
            RouteId::WorkspaceInstall => {
                apps::workspace(&mut request, state_dir, "app_workspace_install", None)
            }
            RouteId::WorkspaceCheck => {
                apps::workspace(&mut request, state_dir, "app_workspace_install_check", None)
            }
            RouteId::WorkspaceUpload => apps::workspace_upload(&mut request, state_dir),
            RouteId::WorkspaceUploadCheck => apps::workspace_upload_check(&mut request, state_dir),
            RouteId::WorkspaceMigrate => {
                apps::workspace(&mut request, state_dir, "app_workspace_migrate", None)
            }
            RouteId::CatalogRecover => apps::workspace(
                &mut request,
                state_dir,
                "app_workspace_migration_recover",
                bound.get("id"),
            ),
            RouteId::WorkspaceRecover => apps::workspace(
                &mut request,
                state_dir,
                "app_workspace_recover",
                bound.get("id"),
            ),
            RouteId::WorkspaceUpgrade => apps::workspace(
                &mut request,
                state_dir,
                "app_workspace_upgrade",
                bound.get("id"),
            ),
            RouteId::WorkspaceUpgradeCheck => apps::workspace(
                &mut request,
                state_dir,
                "app_workspace_upgrade_check",
                bound.get("id"),
            ),
            RouteId::WorkspaceUpgradeRecover => apps::workspace(
                &mut request,
                state_dir,
                "app_workspace_upgrade_recover",
                bound.get("id"),
            ),
            RouteId::Conversations => {
                let relay = operator::public_relay(&request, opts);
                threads::post_conversation(
                    &mut request,
                    state_dir,
                    crate::master::ALIAS,
                    bound.get("id"),
                    relay,
                )
            }
            RouteId::ExplorerUpdateCheck => explorer_write(
                &mut request,
                state_dir,
                opts,
                caller.as_ref(),
                app_explorer::WriteAction::UpdateCheck,
                bound.get("id"),
            ),
            RouteId::AutomaticUpdatesSet => explorer_write(
                &mut request,
                state_dir,
                opts,
                caller.as_ref(),
                app_explorer::WriteAction::AutomaticUpdatesSet,
                bound.get("id"),
            ),
            RouteId::ExplorerRemovePreview => explorer_write(
                &mut request,
                state_dir,
                opts,
                caller.as_ref(),
                app_explorer::WriteAction::RemovePreview,
                bound.get("id"),
            ),
            RouteId::ExplorerRemove => explorer_write(
                &mut request,
                state_dir,
                opts,
                caller.as_ref(),
                app_explorer::WriteAction::Remove,
                bound.get("id"),
            ),
            RouteId::ExplorerRestore => explorer_write(
                &mut request,
                state_dir,
                opts,
                caller.as_ref(),
                app_explorer::WriteAction::Restore,
                bound.get("id"),
            ),
            RouteId::MemberAccessGrant => explorer_write(
                &mut request,
                state_dir,
                opts,
                caller.as_ref(),
                app_explorer::WriteAction::MemberAccessGrant,
                bound.get("id"),
            ),
            RouteId::MemberAccessRevoke => explorer_write(
                &mut request,
                state_dir,
                opts,
                caller.as_ref(),
                app_explorer::WriteAction::MemberAccessRevoke,
                bound.get("id"),
            ),
            RouteId::Mount => app_screens::mount(
                &mut request,
                state_dir,
                opts,
                bound.get("id").unwrap_or_default(),
                bound.get("tag").unwrap_or_default(),
            ),
            RouteId::UpdateStart => updates::start(state_dir, opts),
            RouteId::UpdateCheck => updates::check_now(state_dir),
            RouteId::SettingsAgents => agent_settings_post(&mut request, state_dir, None),
            RouteId::SettingsAgentsCatalog => {
                agent_settings_post(&mut request, state_dir, Some("catalog"))
            }
            RouteId::SettingsAgentsSync => {
                agent_settings_post(&mut request, state_dir, Some("sync"))
            }
            RouteId::SettingsAgentsPreview => {
                agent_settings_post(&mut request, state_dir, Some("preview"))
            }
            RouteId::ModelDefaults => model_defaults_post(&mut request, state_dir),
            RouteId::Locale => super::locale::post(&mut request, state_dir, opts),
            RouteId::TimeZone => super::time_zone::post(&mut request, state_dir, opts),
            RouteId::Reports => match caller.as_ref() {
                Some(caller) => post_report(&mut request, state_dir, pm_dir, caller.actor()),
                None => err_response(500, "unadmitted write"),
            },
            RouteId::AgentRegister => post_agent(&mut request, state_dir),
            RouteId::AgentProfileCreate => post_agent_profile(&mut request, state_dir),
            RouteId::ProjectCreate => post_project(&mut request, state_dir),
            // CAD-1950: the one writer for a project's access policy — the
            // same `set_project_policy` the CLI calls, so version bumping,
            // grant validation and the commit cannot diverge.
            RouteId::ProjectPolicy => match caller.as_ref() {
                Some(caller) => project_policy_write(
                    &mut request,
                    pm_dir,
                    bound.get("key").unwrap_or_default(),
                    caller.actor(),
                ),
                None => err_response(500, "unadmitted write"),
            },
            RouteId::ProjectArchive | RouteId::ProjectRestore => match caller.as_ref() {
                Some(caller) => project_archive_write(
                    &mut request,
                    state_dir,
                    pm_dir,
                    bound.get("key").unwrap_or_default(),
                    caller.actor(),
                    bound.endpoint.id == RouteId::ProjectArchive,
                ),
                None => err_response(500, "unadmitted write"),
            },
            RouteId::ProjectPatch => relay_business_rpc(
                &mut request,
                state_dir,
                "project_patch",
                &[("key", bound.get("key").unwrap_or_default())],
                false,
            ),
            RouteId::MilestoneCreate => relay_business_rpc(
                &mut request,
                state_dir,
                "milestone_upsert",
                &[("project", bound.get("key").unwrap_or_default())],
                true,
            ),
            RouteId::IssueDeliverableSubmit => match caller.as_ref() {
                Some(caller) => post_deliverable_submit(
                    &mut request,
                    state_dir,
                    pm_dir,
                    bound.get("issue").unwrap_or_default(),
                    caller.actor(),
                ),
                None => err_response(500, "unadmitted write"),
            },
            RouteId::IssueDeliverableDecide => post_deliverable_decide(
                &mut request,
                state_dir,
                pm_dir,
                bound.get("issue").unwrap_or_default(),
            ),
            RouteId::ProjectBudgetUpsert => relay_business_rpc(
                &mut request,
                state_dir,
                "project_budget_upsert",
                &[("project", bound.get("key").unwrap_or_default())],
                false,
            ),
            RouteId::ProjectVariationPropose => relay_agent_project_rpc(
                &mut request,
                state_dir,
                pm_dir,
                bound.get("key").unwrap_or_default(),
                caller.as_ref(),
                "project_variation_propose",
                true,
            ),
            RouteId::ProjectVariationApprove => relay_business_rpc(
                &mut request,
                state_dir,
                "project_variation_approve",
                &[
                    ("project", bound.get("key").unwrap_or_default()),
                    ("id", bound.get("item").unwrap_or_default()),
                ],
                false,
            ),
            RouteId::ProjectQuotationDraft => relay_agent_project_rpc(
                &mut request,
                state_dir,
                pm_dir,
                bound.get("key").unwrap_or_default(),
                caller.as_ref(),
                "project_quotation_draft",
                true,
            ),
            RouteId::ProjectVendorQuoteAward => relay_business_rpc(
                &mut request,
                state_dir,
                "project_vendor_quote_award",
                &[
                    ("project", bound.get("key").unwrap_or_default()),
                    ("id", bound.get("item").unwrap_or_default()),
                ],
                false,
            ),
            RouteId::ProjectClientQuoteAdvance => relay_business_rpc(
                &mut request,
                state_dir,
                "project_client_quote_advance",
                &[
                    ("project", bound.get("key").unwrap_or_default()),
                    ("id", bound.get("item").unwrap_or_default()),
                ],
                false,
            ),
            RouteId::ProjectBillSubmit => relay_agent_project_rpc(
                &mut request,
                state_dir,
                pm_dir,
                bound.get("key").unwrap_or_default(),
                caller.as_ref(),
                "project_bill_submit",
                true,
            ),
            RouteId::ProjectClientInvoiceDraft => relay_business_rpc(
                &mut request,
                state_dir,
                "project_client_invoice_draft",
                &[
                    ("project", bound.get("key").unwrap_or_default()),
                    ("id", bound.get("item").unwrap_or_default()),
                ],
                false,
            ),
            RouteId::ProjectVendorBillApprove => relay_business_rpc(
                &mut request,
                state_dir,
                "project_vendor_bill_approve",
                &[
                    ("project", bound.get("key").unwrap_or_default()),
                    ("id", bound.get("item").unwrap_or_default()),
                ],
                false,
            ),
            RouteId::ProjectVendorAssign => relay_business_rpc(
                &mut request,
                state_dir,
                "project_vendor_assign",
                &[("project", bound.get("key").unwrap_or_default())],
                true,
            ),
            RouteId::ProjectShareLinkCreate => relay_business_rpc(
                &mut request,
                state_dir,
                "project_share_link_create",
                &[("project", bound.get("key").unwrap_or_default())],
                true,
            ),
            RouteId::ProjectShareLinkRevoke => relay_business_rpc(
                &mut request,
                state_dir,
                "project_share_link_revoke",
                &[
                    ("project", bound.get("key").unwrap_or_default()),
                    ("id", bound.get("item").unwrap_or_default()),
                ],
                false,
            ),
            RouteId::CatalogInstall => explorer_write(
                &mut request,
                state_dir,
                opts,
                caller.as_ref(),
                app_explorer::WriteAction::CatalogInstall,
                None,
            ),
            RouteId::CatalogGitCheck => explorer_write(
                &mut request,
                state_dir,
                opts,
                caller.as_ref(),
                app_explorer::WriteAction::CatalogGitCheck,
                None,
            ),
            RouteId::CatalogRequest => explorer_write(
                &mut request,
                state_dir,
                opts,
                caller.as_ref(),
                app_explorer::WriteAction::CatalogRequest,
                None,
            ),
            RouteId::FavoriteSet => explorer_write(
                &mut request,
                state_dir,
                opts,
                caller.as_ref(),
                app_explorer::WriteAction::FavoriteSet,
                None,
            ),
            RouteId::FavoriteDefault => explorer_write(
                &mut request,
                state_dir,
                opts,
                caller.as_ref(),
                app_explorer::WriteAction::FavoriteDefault,
                None,
            ),
            RouteId::FavoriteOpened => explorer_write(
                &mut request,
                state_dir,
                opts,
                caller.as_ref(),
                app_explorer::WriteAction::FavoriteOpened,
                None,
            ),
            RouteId::RequestDismiss => explorer_write(
                &mut request,
                state_dir,
                opts,
                caller.as_ref(),
                app_explorer::WriteAction::RequestDismiss,
                None,
            ),
        };
        send(request, resp);
        return;
    }
    // Setup is detect only in the board: applying a fix is the
    // operator's command to run (CAD-327).
    if path == "/api/setup" {
        send(
            request,
            err_response(405, "setup is read-only here — GET only"),
        );
        return;
    }
    // CAD-786: the recipient's one-click unsubscribe — the token in
    // the path is the credential, so the write bypasses the board's
    // session gate entirely (classified `RecipientToken` in
    // `operator::WRITE_ROUTES`). Only the exact 43-char minted shape
    // reaches the daemon; anything else is a plain 404.
    if path.starts_with("/unsubscribe/") {
        match (crm_send::unsubscribe_token(path), *method == Method::Post) {
            (Some(token), true) => {
                let response = crm_send::unsubscribe_redeem(&token, state_dir);
                send(request, response);
            }
            (Some(_), false) => send(request, err_response(405, "method not allowed")),
            (None, _) => send(request, err_response(404, "not found")),
        }
        return;
    }
    // CAD-313: every other write is admitted HERE by its class in
    // `operator::WRITE_ROUTES` (unlisted: operator-only) before any
    // handler runs; the handlers below check no caller themselves.
    let caller = match operator::admit(&request, method.as_str(), path, state_dir, opts) {
        Ok(caller) => caller,
        Err(resp) => {
            send(request, resp);
            return;
        }
    };
    // Monitor acknowledgement: this is a daemon-owned durable write, kept
    // beside (and behind the same browser write guards as) tracker writes.
    // The UI never mutates the monitor SQLite store directly, which keeps a
    // board built from a newer binary compatible with an older live daemon.
    if let Some(tail) = path.strip_prefix("/api/monitors/") {
        let mut segs = tail.split('/');
        let monitor = segs.next().unwrap_or_default();
        let alerts = segs.next().unwrap_or_default();
        let seq = segs.next().unwrap_or_default();
        let ack = segs.next().unwrap_or_default();
        let shape_ok = *method == Method::Post
            && !monitor.is_empty()
            && alerts == "alerts"
            && seq.parse::<i64>().is_ok_and(|n| n > 0)
            && ack == "ack"
            && segs.next().is_none();
        if !shape_ok {
            send(request, err_response(404, "no such monitor write route"));
            return;
        }
        let Some(caller) = caller else {
            send(request, err_response(500, "unadmitted write"));
            return;
        };
        // `MonitorAlert` uses the protocol identifier grammar for its audit
        // actor.  The browser actor includes a display suffix, so record
        // the derived author — `operator`, or the pane's alias — rather
        // than passing an invalid or user-controlled value to the daemon.
        let seq = seq.parse::<i64>().unwrap_or_default();
        match client::rpc(
            state_dir,
            "monitor_alert_ack",
            json!({"monitor": monitor, "alert": seq, "by": caller.author()}),
        ) {
            Ok(value) => send(
                request,
                json_response(json!({"ok": true, "alert": value["alert"]})),
            ),
            Err(error) => send(request, err_response(400, &error.to_string())),
        }
        return;
    }

    // Memory curation: POST /api/memories/<project>/<slug>/accept|reject.
    // The CSRF/write guards still run first, but HTTP cannot prove the
    // native socket/PTY identity required by the memory daemon. Refuse
    // explicitly instead of proxying the UI server's peer as a PM.
    if let Some(tail) = path.strip_prefix("/api/memories/") {
        let mut segs = tail.splitn(3, '/');
        let (key, slug, verb) = (
            segs.next().unwrap_or_default(),
            segs.next().unwrap_or_default(),
            segs.next(),
        );
        let shape_ok = matches!(verb, Some("accept" | "reject"))
            && *method == Method::Post
            && !key.is_empty()
            && crate::memory::valid_slug(slug);
        if !shape_ok {
            send(request, err_response(404, "no such write route"));
            return;
        }
        if opts.read_only {
            send(
                request,
                guard_fail("read_only", "board is read-only — writes are disabled"),
            );
            return;
        }
        if let Err(resp) = write_guard(&request, "application/json", opts) {
            send(request, resp);
            return;
        }
        let _ = (key, slug, verb);
        send(
            request,
            write_err(&Error::rejected(
                "memory curation through HTTP is unsupported — use an authenticated native agent endpoint",
            )),
        );
        return;
    }
    // The operator's plan decision (CAD-328 → CAD-360 RPCs) and answer
    // to a question report (CAD-341) — guarded, operator-only, inside
    // `home`.
    if let Some(id) = home::idea_route(path) {
        if *method != Method::Post {
            send(request, err_response(405, "method not allowed"));
            return;
        }
        let Some(caller) = &caller else {
            send(request, err_response(500, "unadmitted write"));
            return;
        };
        let resp = home::decide_idea(&mut request, state_dir, pm_dir, caller.actor(), id);
        send(request, resp);
        return;
    }
    if let Some((epic, verb)) = home::plan_route(path) {
        if *method != Method::Post {
            send(request, err_response(405, "method not allowed"));
            return;
        }
        let resp = home::decide_plan(&mut request, state_dir, epic, verb);
        send(request, resp);
        return;
    }
    // CAD-1393: company template and draft writes — OperatorOnly in
    // `WRITE_ROUTES`, admitted above; the handler relays the daemon RPC.
    if let Some(route) = business_templates::route(path) {
        // Intake is a POST that stores nothing, admitted as OperatorOnly like
        // every other template write (WRITE_ROUTES); the daemon reads it only.
        if *method != Method::Post
            || !(business_templates::is_write(&route)
                || matches!(
                    route,
                    business_templates::Route::Intake | business_templates::Route::DocumentExport
                ))
        {
            send(request, err_response(405, "method not allowed"));
            return;
        }
        let Some(caller) = &caller else {
            send(request, err_response(500, "unadmitted write"));
            return;
        };
        let resp = business_templates::handle_write(&mut request, state_dir, caller, route);
        send(request, resp);
        return;
    }
    // CAD-1218: the operator's PR-head approval and its revoke — guarded,
    // operator-only, and only a `Caller::Operator` inside `approvals`.
    if let Some(route) = approvals::route(path) {
        if *method != Method::Post {
            send(request, err_response(405, "method not allowed"));
            return;
        }
        let Some(caller) = &caller else {
            send(request, err_response(500, "unadmitted write"));
            return;
        };
        let resp = approvals::handle(&mut request, state_dir, caller, route);
        send(request, resp);
        return;
    }
    // CAD-431: the operator's merge decision — guarded, operator-only,
    // inside `home`.
    if let Some((id, verb)) = home::delivery_route(path) {
        if *method != Method::Post {
            send(request, err_response(405, "method not allowed"));
            return;
        }
        let Some(caller) = &caller else {
            send(request, err_response(500, "unadmitted write"));
            return;
        };
        let resp = home::decide_delivery(&mut request, state_dir, caller.actor(), id, verb);
        send(request, resp);
        return;
    }
    // An epic stage move (CAD-432) — relayed to the daemon's
    // `epic_stage`, operator-only on the board (see `stages`).
    if let Some(epic) = stages::stage_route(path) {
        if *method != Method::Post {
            send(request, err_response(405, "method not allowed"));
            return;
        }
        let resp = stages::move_stage(&mut request, state_dir, epic);
        send(request, resp);
        return;
    }
    // A workflow run (CAD-496) — relayed to the daemon's
    // `plan_propose`, operator-only on the board (see `workflows`).
    if let Some((key, name)) = workflows::propose_route(path) {
        if *method != Method::Post {
            send(request, err_response(405, "method not allowed"));
            return;
        }
        let resp = workflows::propose(&mut request, state_dir, key, name);
        send(request, resp);
        return;
    }
    if let Some(route) = app_assistant::route(path) {
        if route.is_read() {
            send(request, err_response(405, "method not allowed"));
            return;
        }
        let context = query("context_id")
            .map(|value| format!("context_id={value}"))
            .unwrap_or_default();
        let relay = operator::public_relay(&request, opts);
        let response =
            app_assistant::handle_with_relay(&mut request, state_dir, route, &context, relay);
        send(request, response);
        return;
    }
    if let Some(route) = app_contexts::route(path) {
        let writable = matches!(route, app_contexts::Route::List(_)) || !route.is_read();
        if *method != Method::Post || !writable {
            send(request, err_response(405, "method not allowed"));
            return;
        }
        let response = app_contexts::handle(&mut request, state_dir, route, true);
        send(request, response);
        return;
    }
    if let Some(route) = app_audiences::route(path) {
        let writable = !route.is_read();
        if *method != Method::Post || !writable {
            send(request, err_response(405, "method not allowed"));
            return;
        }
        let response = app_audiences::handle(&mut request, state_dir, route, true);
        send(request, response);
        return;
    }
    if let Some(route) = app_records::route(path) {
        let writable = matches!(route, app_records::Route::List(..)) || !route.is_read();
        if *method != Method::Post || !writable {
            send(request, err_response(405, "method not allowed"));
            return;
        }
        let relay = operator::public_relay(&request, opts);
        let response = app_records::handle(&mut request, state_dir, route, true, relay);
        send(request, response);
        return;
    }
    if let Some(route) = app_content::route(path) {
        let writable = !route.is_read();
        if *method != Method::Post || !writable {
            send(request, err_response(405, "method not allowed"));
            return;
        }
        let relay = operator::public_relay(&request, opts);
        let response = app_content::handle(&mut request, state_dir, route, true, relay);
        send(request, response);
        return;
    }
    if let Some(route) = routines::route(path) {
        if *method != Method::Post || !route.is_writable() {
            send(request, err_response(405, "method not allowed"));
            return;
        }
        let response = routines::handle_write(&mut request, state_dir, route);
        send(request, response);
        return;
    }
    if let Some(route) = connections::route(path) {
        let writable = matches!(route, connections::Route::List) || !route.is_read();
        if *method != Method::Post || !writable {
            send(request, err_response(405, "method not allowed"));
            return;
        }
        let response = connections::handle(&mut request, state_dir, route, true);
        send(request, response);
        return;
    }
    // CAD-1085: the trusted credential-entry writes. `admit` ran above as
    // OperatorOnly; these relays then re-prove the operator in the daemon
    // and bind the form nonce to the live browser session.
    if let Some(route) = credential_entry::route(path) {
        if *method != Method::Post
            || matches!(
                route,
                credential_entry::Route::Show(_) | credential_entry::Route::ManagementStatus
            )
        {
            send(request, err_response(405, "method not allowed"));
            return;
        }
        let response = credential_entry::handle_write(&mut request, state_dir, opts, route);
        send(request, response);
        return;
    }
    // CAD-785: every CRM SMTP route is operator-proof POST-only —
    // there is no read section, so even `show` requires the full
    // operator session, exactly like the daemon RPC it relays.
    if let Some(route) = crm_smtp::route(path) {
        if *method != Method::Post {
            send(request, err_response(405, "method not allowed"));
            return;
        }
        let response = crm_smtp::handle(&mut request, state_dir, route);
        send(request, response);
        return;
    }
    // CAD-1562: every WhatsApp route is operator-proof POST-only, reads
    // included, exactly like the daemon RPCs it relays.
    if let Some(route) = whatsapp::route(path) {
        if *method != Method::Post {
            send(request, err_response(405, "method not allowed"));
            return;
        }
        let response = whatsapp::handle(&mut request, state_dir, route);
        send(request, response);
        return;
    }
    // CAD-786: the send verbs — operator-proof POST-only writes,
    // exactly like the daemon RPCs they relay.
    if let Some(route) = crm_send::route(path) {
        // Origin is both: POST writes it, GET reads it (read
        // dispatch below takes the GET).
        let write = !route.is_read() || route.is_origin();
        if *method != Method::Post || !write {
            send(request, err_response(405, "method not allowed"));
            return;
        }
        let response = crm_send::handle_write(&mut request, state_dir, route);
        send(request, response);
        return;
    }
    if let Some(route) = app_release::route(path) {
        if *method != Method::Post || !route.is_write() {
            send(request, err_response(405, "method not allowed"));
            return;
        }
        let response = app_release::handle(&mut request, state_dir, route, true);
        send(request, response);
        return;
    }
    if let Some(route) = app_runs::route(path) {
        let writable =
            matches!(route, app_runs::Route::List | app_runs::Route::Team(_)) || !route.is_read();
        if *method != Method::Post || !writable {
            send(request, err_response(405, "method not allowed"));
            return;
        }
        let relay = operator::public_relay(&request, opts);
        let response =
            app_runs::handle_with_relay(&mut request, state_dir, route, true, relay, opts);
        send(request, response);
        return;
    }
    if let Some(route) = social_publish::route(path) {
        let writable = matches!(route, social_publish::Route::List) || !route.is_read();
        if *method != Method::Post || !writable {
            send(request, err_response(405, "method not allowed"));
            return;
        }
        let response = social_publish::handle(&mut request, state_dir, route, true);
        send(request, response);
        return;
    }
    // CAD-1177: the standalone tool invoke — OperatorOnly write route,
    // relays the live session + mount action context to `app_tool_invoke`.
    if app_screens::tool_route(path) {
        if *method != Method::Post {
            send(request, err_response(405, "method not allowed"));
            return;
        }
        let response = app_screens::tool_invoke(&mut request, state_dir, opts);
        send(request, response);
        return;
    }
    // CAD-1177: the host's mount-teardown revoke — OperatorOnly write
    // route, relays the live session + the mount's action token.
    if app_screens::tool_revoke_route(path) {
        if *method != Method::Post {
            send(request, err_response(405, "method not allowed"));
            return;
        }
        let response = app_screens::tool_revoke(&mut request, state_dir, opts);
        send(request, response);
        return;
    }
    // CAD-1365: the media catalog read — OperatorOnly write route (the
    // unlisted fail-closed default), relays the request's proven session
    // + mount action token to `app_media_read`. Closed body
    // `{action_token, input}`; a body credential/scope field is 400.
    if app_media::read_route(path) {
        if *method != Method::Post {
            send(request, err_response(405, "method not allowed"));
            return;
        }
        let response = app_media::media_read(&mut request, state_dir, opts);
        send(request, response);
        return;
    }
    if app_media::chat_attach_route(path) {
        if *method != Method::Post {
            send(request, err_response(405, "method not allowed"));
            return;
        }
        let response = app_media::media_chat_attach(&mut request, state_dir, opts);
        send(request, response);
        return;
    }
    // CAD-1365: the media catalog publish — the same unlisted
    // OperatorOnly write-route fallback, relays the request's proven
    // session + mount action token to `app_media_publish`. Closed body
    // `{action_token, asset_id, expected_revision, request_id}`; a body
    // credential/scope field is 400.
    if app_media::publish_route(path) {
        if *method != Method::Post {
            send(request, err_response(405, "method not allowed"));
            return;
        }
        let response = app_media::media_publish(&mut request, state_dir, opts);
        send(request, response);
        return;
    }
    // CAD-1365: the original download — the same unlisted OperatorOnly
    // write-route fallback, relays the request's proven session + mount
    // action token to `app_media_original` and streams the verified
    // bytes back. Closed body `{action_token, asset_id}`; a body
    // credential/ref/scope field is 400 before dispatch.
    // CAD-1962: copy one retained image into the shared workspace
    // library. Closed body `{action_token, receipt_id, request_id}`; a
    // body credential/scope field is 400 before dispatch.
    if app_media::import_route(path) {
        if *method != Method::Post {
            send(request, err_response(405, "method not allowed"));
            return;
        }
        let response = app_media::media_import(&mut request, state_dir, opts);
        send(request, response);
        return;
    }
    if app_media::original_route(path) {
        if *method != Method::Post {
            send(request, err_response(405, "method not allowed"));
            return;
        }
        let response = app_media::media_original(&mut request, state_dir, opts);
        send(request, response);
        return;
    }
    if let Some(action) = app_social_drafts::route(path) {
        let response = app_social_drafts::handle(&mut request, state_dir, opts, action);
        send(request, response);
        return;
    }
    // CAD-996: operator-only bounded manual bundle upload — a `{files}` map
    // staged to a server-derived external temp dir (NOT under pm.dir, which
    // the installer refuses as a source), then installed via the unchanged
    // source-path installer. OperatorOnly in WRITE_ROUTES.
    // An app approval (CAD-557) — relayed to the daemon's
    // `app_approve`, operator-only on the board (see `apps`).
    if let Some((key, name)) = apps::approve_route(path) {
        if *method != Method::Post {
            send(request, err_response(405, "method not allowed"));
            return;
        }
        let resp = apps::approve(&mut request, state_dir, key, name);
        send(request, resp);
        return;
    }
    // An app revocation (CAD-577) — relayed to the daemon's
    // `app_revoke`, operator-only on the board (see `apps`).
    if let Some((key, name)) = apps::revoke_route(path) {
        if *method != Method::Post {
            send(request, err_response(405, "method not allowed"));
            return;
        }
        let resp = apps::revoke(&mut request, state_dir, key, name);
        send(request, resp);
        return;
    }
    // The app's default team (CAD-577) — relayed to the daemon's
    // `app_set_team`, operator-only on the board (see `apps`).
    if let Some((key, name)) = apps::team_route(path) {
        if *method != Method::Post {
            send(request, err_response(405, "method not allowed"));
            return;
        }
        let resp = apps::set_team(&mut request, state_dir, key, name);
        send(request, resp);
        return;
    }
    // "Add worker" (CAD-577) — relayed to the daemon's `app_add_worker`,
    // operator-only on the board (see `apps`).
    if let Some((key, name)) = apps::worker_route(path) {
        if *method != Method::Post {
            send(request, err_response(405, "method not allowed"));
            return;
        }
        let resp = apps::add_worker(&mut request, state_dir, key, name);
        send(request, resp);
        return;
    }
    if let Some(id) = home::answer_route(path) {
        if *method != Method::Post {
            send(request, err_response(405, "method not allowed"));
            return;
        }
        let Some(caller) = &caller else {
            send(request, err_response(500, "unadmitted write"));
            return;
        };
        let resp = home::answer(&mut request, state_dir, pm_dir, caller.actor(), id);
        send(request, resp);
        return;
    }
    // CAD-606: operator Kick off. `admit` already required an operator
    // session; the handler relays `issue_kickoff`, which checks the
    // connection again.
    if let Some(id) = home::kickoff_route(path) {
        if *method != Method::Post {
            send(request, err_response(405, "method not allowed"));
            return;
        }
        if let Ok(pm) = Pm::at(pm_dir) {
            if let Ok((proj, _)) = crate::issue::write::issue_dir(&pm, id) {
                if let Err(e) = crate::issue::write::require_project_active(&proj) {
                    send(request, write_err(&e));
                    return;
                }
            }
        }
        let resp = home::post_kickoff(&mut request, state_dir, pm_dir, id);
        send(request, resp);
        return;
    }
    // The composer's slash commands and Stop (CAD-551) — operator-only,
    // relayed to the daemon's `master_command`; `home::master_command`
    // refuses every verb outside its own allowlist before the relay.
    if path == "/api/master/command" {
        if *method != Method::Post {
            send(request, err_response(405, "method not allowed"));
            return;
        }
        let resp = home::master_command(&mut request, state_dir);
        send(request, resp);
        return;
    }
    // CAD-1817: the workspace coordinator's identity write. OperatorOnly in
    // `WRITE_ROUTES` (admitted above); the handler narrows the body and the
    // daemon proves the operator connection again.
    if path == "/api/master/identity" {
        if *method != Method::Post {
            send(request, err_response(405, "method not allowed"));
            return;
        }
        let resp = home::master_identity(&mut request, state_dir);
        send(request, resp);
        return;
    }
    // CAD-1168: the chat attachment upload — OperatorOnly in
    // `WRITE_ROUTES` (admitted above with the multipart carve-out);
    // the handler streams the part into staging and relays
    // `chat_file_upload` over the board's operator connection.
    if path == "/api/chat/upload" {
        if *method != Method::Post {
            send(request, err_response(405, "method not allowed"));
            return;
        }
        let proof = operator::chat_upload_session_proof(&request, opts);
        let resp = threads::post_upload(&mut request, state_dir, proof);
        send(request, resp);
        return;
    }
    // CAD-1853: cloud-agent writes. `WRITE_ROUTES` classifies them
    // OperatorOnly and `admit` ran before this handler, so a peer or
    // forged-identity caller never reaches the daemon relay.
    if let Some(tail) = path.strip_prefix("/api/cloud-agents/") {
        if *method != Method::Post {
            send(request, err_response(405, "method not allowed"));
            return;
        }
        let mut segments = tail.split('/');
        let id = segments.next().unwrap_or_default();
        let handled = if id.is_empty() || id.contains('?') {
            err_response(400, "bad cloud agent id")
        } else {
            match (segments.next(), segments.next(), segments.next()) {
                (Some("messages"), None, None) => {
                    super::cloud_agents::post_message(&mut request, state_dir, id)
                }
                (Some("operations"), Some(operation), Some("read"))
                    if segments.next().is_none() =>
                {
                    super::cloud_agents::post_read(&mut request, state_dir, id, operation)
                }
                _ => err_response(404, "no such cloud agent write route"),
            }
        };
        send(request, handled);
        return;
    }
    // The operator's chat message to an agent (CAD-319) — guarded and
    // caller-attributed inside `threads::post_message`.
    if let Some((alias, sub)) = threads::route(path) {
        if *method != Method::Post || !matches!(sub, Some("messages" | "conversations")) {
            send(request, err_response(404, "no such thread write route"));
            return;
        }
        let resp = if sub == Some("conversations") {
            let relay = operator::public_relay(&request, opts);
            threads::post_conversation(&mut request, state_dir, alias, None, relay)
        } else {
            match operator::public_relay(&request, opts) {
                operator::PublicRelay::Missing => {
                    send(
                        request,
                        err_response(401, "board session required for this chat"),
                    );
                    return;
                }
                relay => {
                    let proof = operator::chat_upload_session_proof(&request, opts);
                    threads::post_message(&mut request, state_dir, alias, proof, relay)
                }
            }
        };
        send(request, resp);
        return;
    }
    // CAD-810 / CAD-821: the topic writes — operator-only (the admit gate
    // above classifies each as `OperatorOnly`), relayed to the daemon's
    // topic verbs, which re-prove the connection.
    if path == "/api/topics" {
        if *method != Method::Post {
            send(request, err_response(405, "method not allowed"));
            return;
        }
        let resp = super::topics::create(state_dir, &mut request);
        send(request, resp);
        return;
    }
    if let Some((id, sub)) = super::topics::route(path) {
        if *method != Method::Post {
            send(request, err_response(405, "method not allowed"));
            return;
        }
        let resp = match sub {
            Some("subscribers") => super::topics::membership(state_dir, id, &mut request),
            Some("posts") => super::topics::publish(state_dir, id, &mut request),
            Some("requests") => super::topics::request(state_dir, id, &mut request),
            _ => err_response(404, "no such topic write route"),
        };
        send(request, resp);
        return;
    }
    // The Needs-you rail's snooze/dismiss (CAD-574) — operator-only,
    // relayed to the daemon's `needs_dismiss`.
    if let Some((id, verb)) = home::permission_route(path) {
        if *method != Method::Post {
            send(request, err_response(405, "method not allowed"));
            return;
        }
        let resp = home::decide_permission(&mut request, state_dir, id, verb);
        send(request, resp);
        return;
    }
    if let Some(verb) = home::needs_route(path) {
        if *method != Method::Post {
            send(request, err_response(405, "method not allowed"));
            return;
        }
        let resp = home::decide_need(&mut request, state_dir, verb);
        send(request, resp);
        return;
    }
    // The rail's agent resume/unfence (CAD-574) — operator-only on the
    // board; the daemon's own rules for each verb still apply.
    if let Some((alias, verb)) = home::agent_action_route(path) {
        if *method != Method::Post {
            send(request, err_response(405, "method not allowed"));
            return;
        }
        let resp = home::agent_action(&mut request, state_dir, alias, verb);
        send(request, resp);
        return;
    }
    // CAD-608: the issue page's lane. Admitted above (operator-only);
    // the handler then relays on an operator assertion so an in-process
    // board test reaches the daemon's operator gate. Production builds
    // leave that assertion as a no-op — the board process is the proof.
    if let Some(tail) = path.strip_prefix("/api/issues/") {
        if let Some((id, verb)) = lane::write_target(tail) {
            if *method != Method::Post {
                send(request, err_response(405, "method not allowed"));
                return;
            }
            if let Ok(pm) = Pm::at(pm_dir) {
                if let Ok((proj, _)) = crate::issue::write::issue_dir(&pm, id) {
                    if let Err(e) = crate::issue::write::require_project_active(&proj) {
                        send(request, write_err(&e));
                        return;
                    }
                }
            }
            let resp = lane::post(&mut request, state_dir, id, verb);
            send(request, resp);
            return;
        }
    }
    // The wiki routes (CAD-580): the caller `admit` derived rides
    // `wiki_as` to the daemon — writes and uploads relay, paths and
    // ACLs are the daemon's, the board only ever shrinks a caller.
    if let Some(tail) = path.strip_prefix("/api/wiki/") {
        let Some(caller) = caller else {
            send(request, err_response(500, "unadmitted write"));
            return;
        };
        let relay = operator::public_relay(&request, opts);
        let resp = wiki::write(
            &mut request,
            method,
            tail,
            &caller,
            query,
            (state_dir, pm_dir),
            relay,
        );
        send(request, resp);
        return;
    }
    let Some(rest) = path.strip_prefix("/api/issues") else {
        send(request, err_response(404, "no such write route"));
        return;
    };
    let (id, sub) = if rest.is_empty() {
        (None, None)
    } else if let Some(tail) = rest.strip_prefix('/') {
        let mut segs = tail.splitn(2, '/');
        (Some(segs.next().unwrap_or_default()), segs.next())
    } else {
        send(request, err_response(404, "no such write route"));
        return;
    };
    // Route shape → expected method. A known shape with the wrong
    // method is 405; an unknown shape is 404.
    let known_sub = matches!(sub, Some("links" | "refs" | "comments" | "artifacts"));
    let shape_ok = matches!(
        (id.is_some(), sub, method),
        (false, None, &Method::Post)
            | (true, None, &Method::Patch)
            | (true, Some("links"), &Method::Post | &Method::Delete)
            | (true, Some("refs" | "comments" | "artifacts"), &Method::Post)
    );
    if !shape_ok {
        let code = if id.is_none() && sub.is_none() || known_sub || (id.is_some() && sub.is_none())
        {
            405
        } else {
            404
        };
        send(request, err_response(code, "no such write route"));
        return;
    }
    let Some(caller) = caller else {
        send(request, err_response(500, "unadmitted write"));
        return;
    };
    let actor = caller.actor().to_string();
    // Project authorization uses the verified subject, not the attribution
    // handle, which can collide after sanitization.
    let spelling = operator::policy_caller(&caller);
    let pm = match Pm::at(pm_dir) {
        Ok(pm) => pm,
        Err(e) => {
            send(request, err_response(503, &e.to_string()));
            return;
        }
    };

    if id.is_none() {
        // POST /api/issues — create.
        let bytes = match read_body(&mut request, JSON_CAP) {
            Ok(b) => b,
            Err(resp) => {
                send(request, resp);
                return;
            }
        };
        let req: NewIssueReq = match parse_json(&bytes) {
            Ok(r) => r,
            Err(resp) => {
                send(request, resp);
                return;
            }
        };
        let blocked_by = req.blocked_by.unwrap_or_default();
        // CAD-140: a blank body keeps `new_issue`'s default; a real one
        // is capped like `cadence report`'s (BODY_MAX) so a paste cannot
        // stuff the tracker through the board in one call.
        let mut composed_body = req
            .body
            .as_deref()
            .map(str::trim)
            .filter(|b| !b.is_empty())
            .map(str::to_string);
        if let Some(items) = req.checklist.as_ref() {
            let clean: Vec<&str> = items
                .iter()
                .map(|s| s.trim())
                .filter(|s| !s.is_empty())
                .collect();
            if !clean.is_empty() {
                let mut block = String::from("## Acceptance\n");
                for item in clean {
                    block.push_str(&format!("- [ ] {item}\n"));
                }
                composed_body = Some(match composed_body {
                    Some(existing) => format!("{existing}\n\n{block}"),
                    None => block,
                });
            }
        }
        let body = composed_body.as_deref();
        if body.is_some_and(|b| b.len() > crate::issue::report::BODY_MAX) {
            send(
                request,
                err_response(400, "issue body exceeds the 32 KB cap — trim it"),
            );
            return;
        }
        let Ok(project) = model::check_key(&req.project) else {
            send(request, err_response(400, "bad project key"));
            return;
        };
        // AOS-274: a caller may only file work into a project it can use;
        // a restricted project answers exactly like an absent one.
        if super::project_policy::refused(&pm, &project, &spelling) {
            send(request, err_response(404, "unknown project"));
            return;
        }
        let pm = match activity_pm(
            pm,
            &request,
            opts,
            state_dir,
            "issue_created",
            &format!("project:{project}"),
        ) {
            Ok(pm) => pm,
            Err(resp) => {
                send(request, resp);
                return;
            }
        };
        match issue_write::new_issue(
            &pm,
            &pm.dir,
            Some(&req.project),
            &req.title,
            req.priority.as_deref(),
            req.parent.as_deref(),
            &blocked_by,
            req.owner.as_deref(),
            req.component.as_deref(),
            &req.tags.unwrap_or_default(),
            None,
            body,
            &actor,
        ) {
            Ok(out) => {
                let new_id = out["id"].as_str().unwrap_or_default().to_string();
                let has_extra = req.start_date.is_some()
                    || req.due_date.is_some()
                    || req.work_type.is_some()
                    || req.milestone.is_some()
                    || req.custom_fields.is_some()
                    || req.commercial.is_some();
                if has_extra {
                    if let Err(e) = issue_write::patch_issue(
                        &pm,
                        &new_id,
                        &issue_write::IssuePatch {
                            start_date: req.start_date,
                            due_date: req.due_date,
                            work_type: req.work_type,
                            milestone: req.milestone,
                            custom_fields: req.custom_fields,
                            commercial: req.commercial,
                            ..Default::default()
                        },
                        None,
                        &actor,
                        Some(state_dir),
                    ) {
                        send(request, write_err(&e));
                        return;
                    }
                }
                send(request, write_reply(&pm, state_dir, &new_id, out, true));
            }
            Err(e) => send(request, write_err(&e)),
        }
        return;
    }

    let id_raw = id.unwrap_or_default();
    let Ok(id) = model::check_id(id_raw) else {
        send(request, err_response(400, "bad issue id"));
        return;
    };
    // AOS-274: every write against an existing issue must pass the same
    // project decision, and a restricted project answers like an absent
    // issue. An unknown id keeps each verb's own not-found answer.
    if let Ok(issue) = crate::issue::board::find_issue(&pm.dir, &id) {
        if super::project_policy::refused(&pm, &issue.project, &spelling) {
            send(request, err_response(404, "unknown issue"));
            return;
        }
    }
    if sub == Some("artifacts") {
        // POST /api/issues/:id/artifacts?name=<basename> — raw bytes.
        let name = query("name").unwrap_or_default();
        if !model::valid_artifact_name(&name) {
            send(
                request,
                err_response(
                    400,
                    "bad artifact name — [A-Za-z0-9._-]{1,120}, no leading dot",
                ),
            );
            return;
        }
        let cap = pm.config.artifact_max_bytes;
        let bytes = match read_body(&mut request, cap) {
            Ok(b) => b,
            Err(resp) => {
                send(request, resp);
                return;
            }
        };
        let pm = match activity_pm(
            pm,
            &request,
            opts,
            state_dir,
            "issue_artifact_added",
            &format!("issue:{id}"),
        ) {
            Ok(pm) => pm,
            Err(resp) => {
                send(request, resp);
                return;
            }
        };
        match issue_write::attach_bytes(&pm, &id, &name, &bytes, false, &actor) {
            Ok(out) => send(request, write_reply(&pm, state_dir, &id, out, false)),
            Err(e) => send(request, write_err(&e)),
        }
        return;
    }

    let bytes = match read_body(&mut request, JSON_CAP) {
        Ok(b) => b,
        Err(resp) => {
            send(request, resp);
            return;
        }
    };
    let resource = format!("issue:{id}");
    // Each arm parses and validates its body first, then prepares the
    // activity receipt, then writes. The prepared PM feeds the reply too.
    let (pm, out) = match (sub, method) {
        (None, &Method::Patch) => match parse_json::<PatchReq>(&bytes) {
            Ok(req) => match activity_pm(pm, &request, opts, state_dir, "issue_updated", &resource)
            {
                Ok(pm) => {
                    let out = issue_write::patch_issue(
                        &pm,
                        &id,
                        &issue_write::IssuePatch {
                            status: req.status,
                            priority: req.priority,
                            owner: req.owner,
                            component: req.component,
                            title: req.title,
                            body: req.body,
                            tags: req.tags,
                            start_date: req.start_date,
                            due_date: req.due_date,
                            work_type: req.work_type,
                            milestone: req.milestone,
                            custom_fields: req.custom_fields,
                            commercial: req.commercial,
                        },
                        req.if_rev.as_deref(),
                        &actor,
                        Some(state_dir),
                    );
                    (pm, out)
                }
                Err(resp) => {
                    send(request, resp);
                    return;
                }
            },
            Err(resp) => {
                send(request, resp);
                return;
            }
        },
        (Some("links"), m) => match parse_json::<LinkReq>(&bytes) {
            Ok(req) => match activity_pm(
                pm,
                &request,
                opts,
                state_dir,
                "issue_link_changed",
                &resource,
            ) {
                Ok(pm) => {
                    let out = issue_write::link(
                        &pm,
                        &id,
                        &req.kind,
                        &req.target,
                        m == &Method::Delete,
                        req.if_rev.as_deref(),
                        &actor,
                        Some(state_dir),
                    );
                    (pm, out)
                }
                Err(resp) => {
                    send(request, resp);
                    return;
                }
            },
            Err(resp) => {
                send(request, resp);
                return;
            }
        },
        (Some("refs"), _) => match parse_json::<RefReq>(&bytes) {
            Ok(req) => {
                let target = match (req.url, req.path) {
                    (Some(u), None) | (None, Some(u)) => u,
                    _ => {
                        send(
                            request,
                            err_response(400, "send exactly one of url or path"),
                        );
                        return;
                    }
                };
                match activity_pm(pm, &request, opts, state_dir, "issue_ref_added", &resource) {
                    Ok(pm) => {
                        let out = issue_write::add_ref(
                            &pm,
                            &id,
                            &req.kind,
                            &target,
                            req.label.as_deref(),
                            None,
                            None,
                            req.if_rev.as_deref(),
                            &actor,
                        );
                        (pm, out)
                    }
                    Err(resp) => {
                        send(request, resp);
                        return;
                    }
                }
            }
            Err(resp) => {
                send(request, resp);
                return;
            }
        },
        (Some("comments"), _) => match parse_json::<CommentReq>(&bytes) {
            Ok(req) => match activity_pm(
                pm,
                &request,
                opts,
                state_dir,
                "issue_comment_added",
                &resource,
            ) {
                Ok(pm) => {
                    let out = issue_write::add_comment(
                        &pm,
                        &id,
                        &req.body,
                        Some(caller.author()),
                        Some("ui"),
                        req.if_rev.as_deref(),
                        &actor,
                    );
                    let out = match out {
                        Ok(mut reply)
                            if reply.get("committed").and_then(Value::as_bool) == Some(true)
                                && matches!(
                                    caller,
                                    operator::Caller::Operator(_) | operator::Caller::Named(_)
                                ) =>
                        {
                            let parsed = crate::store::mentions::parse_mentions(&req.body, false);
                            if (parsed.silent || !parsed.handles.is_empty())
                                && client::socket_path(state_dir).exists()
                            {
                                let comment_key = reply["comment"].as_str().unwrap_or("comment");
                                let mut params = json!({
                                    "issue_id": id,
                                    "comment_key": comment_key,
                                    "body": req.body,
                                });
                                let public_tok = operator::session_token_for(
                                    &request,
                                    opts,
                                    crate::operator_auth::Origin::Public,
                                );
                                let can_dispatch = match (&caller, public_tok) {
                                    (operator::Caller::Named(_), Some(tok))
                                    | (operator::Caller::Operator(_), Some(tok)) => {
                                        params["token"] = json!(tok);
                                        true
                                    }
                                    (operator::Caller::Operator(_), None) => {
                                        params["local_operator"] = json!(true);
                                        true
                                    }
                                    (operator::Caller::Named(_), None)
                                    | (operator::Caller::Agent(_), _) => false,
                                };
                                if can_dispatch {
                                    match client::rpc(state_dir, "issue_comment_mentions", params) {
                                        Ok(res) => {
                                            reply["silent"] = res["silent"].clone();
                                            reply["mention_outcomes"] = res["outcomes"].clone();
                                        }
                                        Err(err) => {
                                            let note = Value::String(format!(
                                                "mention dispatch skipped: {err}"
                                            ));
                                            if let Some(arr) = reply
                                                .get_mut("warnings")
                                                .and_then(Value::as_array_mut)
                                            {
                                                arr.push(note);
                                            } else {
                                                reply["warnings"] = json!([note]);
                                            }
                                        }
                                    }
                                }
                            }
                            Ok(reply)
                        }
                        other => other,
                    };
                    (pm, out)
                }
                Err(resp) => {
                    send(request, resp);
                    return;
                }
            },
            Err(resp) => {
                send(request, resp);
                return;
            }
        },
        _ => unreachable!("shape_ok gated"),
    };
    match out {
        Ok(out) => send(request, write_reply(&pm, state_dir, &id, out, false)),
        Err(e) => send(request, write_err(&e)),
    }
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

#[cfg(test)]
mod busy_tests {
    use super::*;

    fn header<'a>(resp: &'a HttpResp, name: &str) -> Option<&'a str> {
        resp.headers()
            .iter()
            .find(|h| h.field.as_str().as_str().eq_ignore_ascii_case(name))
            .map(|h| h.value.as_str())
    }

    #[test]
    fn busy_is_503_retry_after_with_code() {
        let resp = busy_response(&Error::busy("another live writer holds the lock")).unwrap();
        assert_eq!(resp.status_code().0, 503);
        assert_eq!(header(&resp, "Retry-After"), Some("2"));
        let mut body = String::new();
        resp.into_reader().read_to_string(&mut body).unwrap();
        assert!(body.contains("\"code\": \"resource_busy\""), "{body}");
    }

    #[test]
    fn every_settings_subpath_relays_its_own_method() {
        assert_eq!(agent_settings_rpc(None), "agent_settings_set");
        assert_eq!(
            agent_settings_rpc(Some("catalog")),
            "agent_settings_catalog"
        );
        assert_eq!(agent_settings_rpc(Some("sync")), "agent_settings_sync");
        assert_eq!(
            agent_settings_rpc(Some("preview")),
            "agent_settings_preview"
        );
    }

    #[test]
    fn other_errors_are_not_busy() {
        assert!(busy_response(&Error::Rejected("no".into())).is_none());
        assert!(busy_response(&Error::gate_coded("x", "standing")).is_none());
    }
}

#[cfg(test)]
mod agent_setup_tests {
    use super::*;

    fn req(location: &str, provider: Option<&str>, endpoint: Option<&str>) -> AgentRegisterReq {
        AgentRegisterReq {
            alias: "scout".into(),
            location: Some(location.into()),
            provider: provider.map(Into::into),
            endpoint_kind: endpoint.map(Into::into),
            role: None,
            team_role: None,
            model_policy: None,
            cwd: None,
            sandbox: None,
            instructions: None,
            params: None,
        }
    }

    #[test]
    fn cloud_pins_provider_and_endpoint_to_sandbox() {
        let pair = resolve_location(&req("cloud", None, None)).unwrap();
        assert_eq!(pair, ("sandbox".to_string(), "sandbox".to_string()));
    }

    #[test]
    fn cloud_refuses_a_caller_chosen_provider_or_endpoint() {
        assert!(resolve_location(&req("cloud", Some("claude"), None)).is_err());
        assert!(resolve_location(&req("cloud", None, Some("local"))).is_err());
    }

    #[test]
    fn local_needs_an_explicit_pair() {
        let pair = resolve_location(&req("local", Some("claude"), Some("pty"))).unwrap();
        assert_eq!(pair, ("claude".to_string(), "pty".to_string()));
        assert!(resolve_location(&req("local", Some("claude"), None)).is_err());
        assert!(resolve_location(&req("local", None, Some("pty"))).is_err());
    }

    #[test]
    fn local_refuses_sandbox_so_cloud_stays_the_only_sandbox_path() {
        assert!(resolve_location(&req("local", Some("sandbox"), Some("pty"))).is_err());
        assert!(resolve_location(&req("local", Some("claude"), Some("sandbox"))).is_err());
    }

    #[test]
    fn unknown_location_is_refused() {
        assert!(resolve_location(&req("remote", Some("claude"), Some("pty"))).is_err());
    }
}

// CAD-2009: independently authored by the fresh-context Standards reviewer.
// Implementers must not edit or weaken these acceptance assertions.
#[cfg(all(test, feature = "test-seam", unix))]
mod cad2009_status_authority_acceptance {
    use std::cell::RefCell;
    use std::io::{BufRead, BufReader, Read, Write};
    use std::os::fd::AsRawFd;
    use std::os::unix::ffi::OsStrExt;
    use std::os::unix::net::{UnixListener, UnixStream};
    use std::path::Path;
    use std::process::Command;
    use std::thread::JoinHandle;
    use std::time::{Duration, Instant};

    use serde_json::{json, Value};
    use tiny_http::{Header, Method, Request, TestRequest};

    use super::{write_route, HttpResp};
    use crate::issue::{board, write as issue_write, Pm};
    use crate::test_seam::{self, Asserted};
    use crate::ui::ServeOpts;

    const CHILD: &str = "CAD2009_HTTP_STATUS_AUTHORITY_CHILD";
    const COMPLETE: &str = "CAD2009 HTTP STATUS AUTHORITY ACCEPTANCE COMPLETE";
    const PATH: &str = "/api/issues/SYN-1";
    const BODY: &str = "{\"status\":\"dropped\"}";

    #[derive(Clone, Copy, Debug)]
    enum JobReply {
        Unavailable,
        Malformed,
        KnownEmpty,
    }

    // Only the runtime read dependency is synthetic. HTTP admission,
    // dispatch, status authorization, persistence and reload are production
    // functions, called directly without starting a board or daemon.
    struct RuntimePeer {
        completion: Option<UnixStream>,
        worker: Option<JoinHandle<Vec<Value>>>,
    }

    impl RuntimePeer {
        fn start(state: &Path, reply: JobReply) -> Self {
            let socket = crate::client::socket_path(state);
            assert!(
                socket.as_os_str().as_bytes().len() < 100,
                "acceptance needs a short isolated TMPDIR: {}",
                socket.display()
            );
            let listener = UnixListener::bind(&socket).unwrap();
            listener.set_nonblocking(true).unwrap();
            let (completion, completed) = UnixStream::pair().unwrap();
            let worker = std::thread::spawn(move || {
                let deadline = Instant::now() + Duration::from_secs(20);
                let mut requests = Vec::new();
                loop {
                    let remaining = deadline.saturating_duration_since(Instant::now());
                    assert!(
                        !remaining.is_zero(),
                        "HTTP acceptance did not complete its runtime exchange: {requests:?}"
                    );
                    let mut descriptors = [
                        libc::pollfd {
                            fd: listener.as_raw_fd(),
                            events: libc::POLLIN,
                            revents: 0,
                        },
                        libc::pollfd {
                            fd: completed.as_raw_fd(),
                            events: libc::POLLIN,
                            revents: 0,
                        },
                    ];
                    let timeout = remaining.as_millis().clamp(1, i32::MAX as u128) as i32;
                    // SAFETY: these are two initialized pollfd values whose
                    // owning listener/stream remain live for this call.
                    let ready = unsafe {
                        libc::poll(
                            descriptors.as_mut_ptr(),
                            descriptors.len() as libc::nfds_t,
                            timeout,
                        )
                    };
                    if ready < 0 {
                        let error = std::io::Error::last_os_error();
                        assert_eq!(error.kind(), std::io::ErrorKind::Interrupted, "{error}");
                        continue;
                    }
                    assert!(
                        ready > 0,
                        "synthetic runtime deadline expired: {requests:?}"
                    );
                    // Drain an already queued request before honoring completion.
                    if descriptors[0].revents & libc::POLLIN != 0 {
                        let (mut stream, _) = listener.accept().unwrap();
                        stream
                            .set_read_timeout(Some(Duration::from_secs(5)))
                            .unwrap();
                        stream
                            .set_write_timeout(Some(Duration::from_secs(5)))
                            .unwrap();
                        let mut line = String::new();
                        BufReader::new(stream.try_clone().unwrap())
                            .read_line(&mut line)
                            .unwrap();
                        let request: Value = serde_json::from_str(&line).unwrap();
                        let method = request["method"].as_str().unwrap().to_string();
                        requests.push(request);
                        let result = match method.as_str() {
                            "job_list" => {
                                if matches!(reply, JobReply::Unavailable) {
                                    // Read the actual request, then close before
                                    // any reply: transport loss, not an empty table.
                                    drop(stream);
                                    continue;
                                }
                                let jobs = match reply {
                                    JobReply::KnownEmpty => json!([]),
                                    JobReply::Malformed => json!([{
                                        "id": "synthetic-job",
                                        "issue": "SYN-1",
                                        "state": "open",
                                        "created": 1,
                                        "tasks": "not-a-task-summary"
                                    }]),
                                    JobReply::Unavailable => unreachable!(),
                                };
                                json!({"jobs": jobs})
                            }
                            // A successful PATCH reloads through the real read
                            // model, which fetches these read-only dependencies
                            // concurrently. Neither can manufacture a mutation.
                            "agent_list" => json!({"agents": [], "profiles": []}),
                            "project_work_approvals" => json!({"approvals": {}}),
                            other => panic!("unexpected runtime operation: {other}"),
                        };
                        writeln!(stream, "{}", json!({"ok": true, "result": result})).unwrap();
                    } else if descriptors[1].revents & (libc::POLLIN | libc::POLLHUP) != 0 {
                        return requests;
                    } else {
                        panic!("unexpected synthetic runtime poll events");
                    }
                }
            });
            Self {
                completion: Some(completion),
                worker: Some(worker),
            }
        }

        fn finish(mut self) -> Vec<Value> {
            self.completion.take().unwrap().write_all(b"done").unwrap();
            self.worker.take().unwrap().join().unwrap()
        }
    }

    impl Drop for RuntimePeer {
        fn drop(&mut self) {
            // HUP wakes the peer even if an assertion unwinds this fixture.
            drop(self.completion.take());
            if let Some(worker) = self.worker.take() {
                let _ = worker.join();
            }
        }
    }

    fn fixture(root: &Path) -> Pm {
        let pm_dir = root.join("pm");
        let notes = root.join("notes");
        std::fs::create_dir_all(&pm_dir).unwrap();
        std::fs::create_dir(&notes).unwrap();
        std::fs::write(
            pm_dir.join("pm.yaml"),
            format!("schema: 1\nnotes_dir: '{}'\n", notes.display()),
        )
        .unwrap();
        let pm = Pm::init(&pm_dir).unwrap();
        issue_write::project_add(&pm, "synthetic", "SYN", &[], &[], &[], None).unwrap();
        let created = issue_write::new_issue(
            &pm,
            root,
            Some("synthetic"),
            "Synthetic HTTP status-authority acceptance",
            None,
            None,
            &[],
            None,
            None,
            &[],
            None,
            None,
            "synthetic fixture",
        )
        .unwrap();
        assert_eq!(created["id"], "SYN-1");
        assert_eq!(
            board::load_issue(&pm.dir, "synthetic", "SYN-1")
                .unwrap()
                .front
                .status,
            "backlog"
        );
        pm
    }

    fn patch(state: &Path, pm: &Pm) -> (u16, Value) {
        // TestRequest supplies a genuine tiny_http Request to the production
        // write dispatcher; this does not bind a board port or mock its guard.
        let opts = ServeOpts {
            host: "127.0.0.1".to_string(),
            port: 3110,
            ..ServeOpts::default()
        };
        let request: Request = TestRequest::new()
            .with_method(Method::Patch)
            .with_path(PATH)
            .with_body(BODY)
            .with_header(Header::from_bytes("Content-Type", "application/json").unwrap())
            .with_header(Header::from_bytes("X-Cadence-Board", "1").unwrap())
            .with_header(Header::from_bytes("Host", "cadence-3110.localhost:3110").unwrap())
            .with_header(
                Header::from_bytes("Origin", "http://cadence-3110.localhost:3110").unwrap(),
            )
            .with_header(Header::from_bytes("Sec-Fetch-Site", "same-origin").unwrap())
            .into();
        let response: RefCell<Option<HttpResp>> = RefCell::new(None);
        test_seam::scoped(Asserted::Agent("cad2009-acceptance".to_string()), || {
            write_route(
                request,
                &Method::Patch,
                PATH,
                &|_| None,
                state,
                &pm.dir,
                &opts,
                &|request, reply| {
                    drop(request);
                    assert!(
                        response.borrow_mut().replace(reply).is_none(),
                        "one HTTP response only"
                    );
                },
            );
        });
        let response = response
            .into_inner()
            .expect("PATCH dispatcher emitted no response");
        let status = response.status_code().0;
        let mut body = String::new();
        response.into_reader().read_to_string(&mut body).unwrap();
        (
            status,
            serde_json::from_str(&body).expect("PATCH response must be JSON"),
        )
    }

    fn committed_issue(pm: &Pm) -> Vec<u8> {
        // issue::git trims its String result, so observe this byte contract
        // through Git's unmodified stdout instead.
        let mut command = Command::new("git");
        command
            .arg("-C")
            .arg(&pm.dir)
            .args(["show", "HEAD:synthetic/SYN-1/issue.md"]);
        let output = crate::reaper::output(&mut command).unwrap();
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
        output.stdout
    }

    fn exercise(reply: JobReply) {
        let root = tempfile::Builder::new().prefix("p-").tempdir().unwrap();
        let pm = fixture(root.path());
        let state = root.path().join("s");
        // The supported debug seam alone mints this fixture's credential;
        // no daemon, hand-written identity proof or ambient caller is used.
        let _seam = test_seam::arm_if_requested(&state, true).unwrap().unwrap();
        let issue_dir = pm.dir.join("synthetic/SYN-1");
        let issue_file = issue_dir.join("issue.md");
        let before_bytes = std::fs::read(&issue_file).unwrap();
        let before_head = crate::issue::git(&pm.dir, &["rev-parse", "HEAD"]).unwrap();
        let before_status = crate::issue::git(
            &pm.dir,
            &["status", "--porcelain=v1", "--untracked-files=all"],
        )
        .unwrap();
        assert!(
            before_status.is_empty(),
            "fixture must start clean: {before_status}"
        );

        let peer = RuntimePeer::start(&state, reply);
        let (status, body) = patch(&state, &pm);
        let requests = peer.finish();
        assert!(
            !requests.is_empty(),
            "PATCH never reached the job-authority read"
        );
        assert_eq!(requests[0]["method"], "job_list");
        assert_eq!(requests[0]["params"], json!({"all": true}));
        assert_eq!(requests[0]["test_caller"]["as"], "agent:cad2009-acceptance");

        let after_head = crate::issue::git(&pm.dir, &["rev-parse", "HEAD"]).unwrap();
        match reply {
            JobReply::Unavailable | JobReply::Malformed => {
                assert_eq!(status, 500, "{reply:?}: {body}");
                let error = body["error"]
                    .as_str()
                    .expect("refusal must explain the failed authority read");
                assert!(
                    error.contains("needs authoritative job state"),
                    "{reply:?}: {body}"
                );
                if matches!(reply, JobReply::Malformed) {
                    assert!(error.contains("malformed"), "{body}");
                } else {
                    assert!(error.contains("closed the connection"), "{body}");
                    assert!(
                        !error.contains("malformed"),
                        "transport loss is not malformed data: {body}"
                    );
                }
                assert_eq!(
                    requests.len(),
                    1,
                    "refusal must precede post-commit/reload work: {requests:?}"
                );
                assert_eq!(
                    std::fs::read(&issue_file).unwrap(),
                    before_bytes,
                    "refused PATCH changed issue bytes"
                );
                assert_eq!(
                    after_head, before_head,
                    "refused PATCH created a tracker commit"
                );
                assert_eq!(
                    crate::issue::git(
                        &pm.dir,
                        &["status", "--porcelain=v1", "--untracked-files=all"]
                    )
                    .unwrap(),
                    before_status,
                    "refused PATCH staged or left tracker edits"
                );
            }
            JobReply::KnownEmpty => {
                assert_eq!(
                    status, 200,
                    "authoritative empty job state must admit this file-owned edit: {body}"
                );
                assert_eq!(body["issue"]["id"], "SYN-1");
                assert_eq!(body["card"]["id"], "SYN-1");
                assert_eq!(body["card"]["status"], "dropped");
                assert_eq!(
                    board::load_issue(&pm.dir, "synthetic", "SYN-1")
                        .unwrap()
                        .front
                        .status,
                    "dropped"
                );
                assert_ne!(
                    after_head, before_head,
                    "successful PATCH must commit the status change"
                );
                assert_eq!(
                    committed_issue(&pm),
                    std::fs::read(&issue_file).unwrap(),
                    "successful PATCH must publish its exact bytes in the tracker commit"
                );
                assert!(crate::issue::git(
                    &pm.dir,
                    &["status", "--porcelain=v1", "--untracked-files=all"]
                )
                .unwrap()
                .is_empty());
            }
        }
        // Both outcomes must unwind the production scoped writer guard.
        let lock = pm.try_lock_for_paths(&[issue_dir]).unwrap();
        assert!(
            lock.is_some(),
            "HTTP PATCH left the tracker writer lock held"
        );
        drop(lock);
    }

    #[test]
    fn unavailable_and_malformed_job_state_refuse_http_status_patch() {
        // Re-exec only this direct-function acceptance to isolate HOME/XDG,
        // caller/socket routing and Git without changing another test's env.
        // This starts no CLI, board process or daemon.
        if std::env::var_os(CHILD).is_none() {
            let root = tempfile::Builder::new()
                .prefix("c2-")
                .tempdir_in("/tmp")
                .unwrap();
            for name in ["home", "tmp", "config", "cache", "state", "data"] {
                std::fs::create_dir(root.path().join(name)).unwrap();
            }
            let full_name = format!(
                "{}::unavailable_and_malformed_job_state_refuse_http_status_patch",
                module_path!()
            );
            let test_name = full_name.split_once("::").unwrap().1;
            let mut child = Command::new(std::env::current_exe().unwrap());
            child
                .args(["--exact", test_name, "--nocapture", "--test-threads", "1"])
                .env_clear()
                .env(CHILD, "1")
                .env("HOME", root.path().join("home"))
                .env("TMPDIR", root.path().join("tmp"))
                .env("XDG_CONFIG_HOME", root.path().join("config"))
                .env("XDG_CACHE_HOME", root.path().join("cache"))
                .env("XDG_STATE_HOME", root.path().join("state"))
                .env("XDG_DATA_HOME", root.path().join("data"))
                .env("PATH", "/usr/bin:/bin")
                .env("GIT_CONFIG_NOSYSTEM", "1")
                .env("GIT_CONFIG_GLOBAL", "/dev/null")
                .env("GIT_CONFIG_COUNT", "2")
                .env("GIT_CONFIG_KEY_0", "commit.gpgsign")
                .env("GIT_CONFIG_VALUE_0", "false")
                .env("GIT_CONFIG_KEY_1", "core.hooksPath")
                .env("GIT_CONFIG_VALUE_1", "/dev/null");
            for key in ["RUSTUP_HOME", "CARGO_HOME"] {
                if let Some(value) = std::env::var_os(key) {
                    child.env(key, value);
                }
            }
            let output = crate::reaper::output(&mut child).unwrap();
            assert!(
                output.status.success(),
                "HTTP status-authority acceptance child failed:\n{}\n{}",
                String::from_utf8_lossy(&output.stdout),
                String::from_utf8_lossy(&output.stderr)
            );
            assert!(
                String::from_utf8_lossy(&output.stdout).contains(COMPLETE),
                "the exact child acceptance must actually run"
            );
            return;
        }
        exercise(JobReply::Unavailable);
        exercise(JobReply::Malformed);
        exercise(JobReply::KnownEmpty);
        println!("{COMPLETE}");
    }
}

#[cfg(test)]
mod cad2009_settings_rpc_error_tests {
    use super::*;
    use std::io::Read;

    #[test]
    fn cad2009_settings_rpc_error_preserves_unknown_sync_and_definite_refusal() {
        let partial_sync = "profile sync may have updated the Pi export before the Claude export failed; read settings agents show and settings agents history with the same explicit --org before repeating it";
        let rejected = "unknown profile 'missing'";
        for (error, expected_status, expected_code, expected_message) in [
            (
                Error::unknown(partial_sync),
                409,
                "outcome_unknown",
                partial_sync,
            ),
            (Error::rejected(rejected), 400, "invalid_request", rejected),
        ] {
            let response = settings_rpc_error(error);
            assert_eq!(response.status_code().0, expected_status, "{expected_code}");
            let mut body = String::new();
            response.into_reader().read_to_string(&mut body).unwrap();
            let body: Value = serde_json::from_str(&body).expect("settings error must be JSON");
            assert_eq!(body["code"], expected_code);
            assert_eq!(body["error"], expected_message);
        }
    }
}

#[cfg(test)]
mod cad2376_private_refusal_tests {
    use super::*;
    use std::io::Read;

    /// The board's policy write answers a private request with 400 and the
    /// stable `private_unavailable` code, and writes nothing.
    #[test]
    fn policy_put_private_answers_private_unavailable() {
        let tmp = tempfile::TempDir::new().unwrap();
        let pm_dir = tmp.path().join("pm");
        let notes = tmp.path().join("notes");
        std::fs::create_dir_all(&pm_dir).unwrap();
        std::fs::create_dir(&notes).unwrap();
        std::fs::write(
            pm_dir.join("pm.yaml"),
            format!("schema: 1\nnotes_dir: '{}'\n", notes.display()),
        )
        .unwrap();
        crate::issue::Pm::init(&pm_dir).unwrap();
        let before = std::fs::read_dir(&pm_dir).unwrap().count();
        let mut request: Request = tiny_http::TestRequest::new()
            .with_method(Method::Post)
            .with_body(r#"{"visibility":"private","members":[]}"#)
            .into();
        let resp = project_policy_write(&mut request, &pm_dir, "pay", "operator");
        assert_eq!(resp.status_code().0, 400);
        let mut body = String::new();
        resp.into_reader().read_to_string(&mut body).unwrap();
        let body: Value = serde_json::from_str(&body).expect("JSON body");
        assert_eq!(body["code"], "private_unavailable", "{body}");
        assert_eq!(body["error"], issue_write::PRIVATE_UNAVAILABLE);
        assert_eq!(std::fs::read_dir(&pm_dir).unwrap().count(), before);
    }
}
