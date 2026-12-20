use std::path::Path;

use cadence_core::board_api::{AgentProfileReq, AgentRegisterReq, ReportReq};
use serde::Deserialize;
use serde_json::{json, Value};
use tiny_http::{Header, Request, Response, StatusCode};

use super::super::serve::{err_response, json_response};
use super::super::{operator, read_model};
use super::http::{
    busy_response, coded_response, parse_json, read_body, with_agents, write_err, write_reply,
    HttpResp, JSON_CAP,
};
use crate::client;
use crate::error::{Error, Result};
use crate::issue::{report, write as issue_write, Pm};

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
    caller: &operator::Caller,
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
    let destination = match kind {
        report::Kind::Idea => req.project.as_str(),
        _ => "cadence",
    };
    // Authorize the exact project passed to intake, before filing or notifying
    // the PM. A scoped reload cannot undo a write into a private project.
    let spelling = operator::policy_caller(caller);
    if !super::super::project_policy::readable(&pm, &spelling).contains(destination) {
        return err_response(404, "unknown project");
    }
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
        Some(destination),
        None,
        req.priority.as_deref(),
        &text,
        caller.actor(),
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
    match issue_payloads(&pm, state_dir, &id, &spelling) {
        Ok((card, detail)) => {
            let mut body = json!({
                "issue": detail, "card": card,
                "warnings": out.get("secret_warnings").cloned().unwrap_or(json!([])),
                "report": out,
            });
            if spelling != "operator" {
                body["tracker_only"] = json!(true);
            }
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
pub(super) fn resolve_location(
    req: &AgentRegisterReq,
) -> std::result::Result<(String, String), String> {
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
pub(crate) fn issue_payloads(
    pm: &Pm,
    state_dir: &Path,
    id: &str,
    policy_actor: &str,
) -> Result<(Value, Value)> {
    let read = read_model::get(state_dir, &pm.dir).reply_board(pm, policy_actor);
    let by_id = read.by_id();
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

pub(super) fn relay_business_rpc(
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

pub(super) fn relay_agent_project_rpc(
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
        || super::super::project_policy::refused(&pm, key, caller.actor())
    {
        return err_response(404, "unknown project");
    }
    relay_business_rpc(request, state_dir, method, &[("project", key)], created)
}

pub(super) fn post_deliverable_submit(
    request: &mut Request,
    state_dir: &Path,
    pm_dir: &Path,
    id: &str,
    caller: &operator::Caller,
) -> HttpResp {
    let spelling = operator::policy_caller(caller);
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
    match crate::issue::board::find_issue(&pm.dir, id) {
        Ok(issue) => {
            if super::super::project_policy::refused(&pm, &issue.project, &spelling) {
                return err_response(404, "unknown issue");
            }
        }
        Err(Error::Rejected(_)) => return err_response(404, "unknown issue"),
        Err(e) => return err_response(503, &e.to_string()),
    }
    match issue_write::submit_deliverable(
        &pm,
        id,
        &req.summary,
        req.artifact.as_deref(),
        caller.actor(),
    ) {
        Ok(out) => write_reply(&pm, state_dir, id, out, false, &spelling),
        Err(e) => write_err(&e),
    }
}

pub(super) fn post_deliverable_decide(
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
            Ok(pm) => write_reply(&pm, state_dir, id, out, false, "operator"),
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
pub(super) fn project_policy_write(
    request: &mut Request,
    pm_dir: &Path,
    key: &str,
    actor: &str,
) -> HttpResp {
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

pub(super) fn project_archive_write(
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
