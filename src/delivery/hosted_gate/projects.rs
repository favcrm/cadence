use super::{args, call, check_receipt, refuse, short, text};
use crate::error::Result;
use crate::remote_cli::RemoteTarget;
use serde_json::{json, Map, Value};

/// `cadence audit revoke` (CAD-1946): owner revokes a hosted approval (and dequeues if merging).
pub fn revoke_project(
    target: &RemoteTarget,
    wake_timeout: u64,
    project: Option<&str>,
    approval_id: &str,
    reason: &str,
) -> Result<Value> {
    let mut call_args = args(&[
        ("approval_id", json!(approval_id)),
        ("reason", json!(reason)),
    ]);
    if let Some(p) = project {
        call_args.insert("project".into(), json!(p));
    }
    let body = call(target, wake_timeout, "audit_revoke_project", call_args)?;
    revoke_project_answer(&body, project, approval_id)
}

pub(crate) fn revoke_project_answer(
    body: &Value,
    project: Option<&str>,
    approval_id: &str,
) -> Result<Value> {
    let verb = "audit_revoke_project";
    check_receipt(verb, || {
        if body["state"].as_str() != Some("revoked") {
            return Err(refuse(format!(
                "`{verb}` did not revoke the approval: {}",
                short(body)
            )));
        }
        if body["approval_id"].as_str() != Some(approval_id) {
            return Err(refuse(format!(
                "`{verb}` receipt names another approval than {approval_id}"
            )));
        }
        if let Some(p) = project {
            if body["project"].as_str() != Some(p) {
                return Err(refuse(format!(
                    "`{verb}` receipt names another project than {p}"
                )));
            }
        }
        text(body, "revoked_at", verb)?;
        Ok(body.clone())
    })
}

/// `cadence audit approve --action scope --issue X --project P` (CAD-1946).
pub fn approve_scope_project(
    target: &RemoteTarget,
    wake_timeout: u64,
    project: &str,
    issue: &str,
    source: &str,
    id: Option<&str>,
) -> Result<Value> {
    let mut call_args = args(&[
        ("project", json!(project)),
        ("issue", json!(issue)),
        ("source", json!(source)),
    ]);
    if let Some(id) = id {
        call_args.insert("id".into(), json!(id));
    }
    let body = call(
        target,
        wake_timeout,
        "audit_approve_scope_project",
        call_args,
    )?;
    approve_scope_project_answer(&body, project, issue, source, id)
}

pub(crate) fn approve_scope_project_answer(
    body: &Value,
    project: &str,
    issue: &str,
    source: &str,
    id: Option<&str>,
) -> Result<Value> {
    let verb = "audit_approve_scope_project";
    check_receipt(verb, || {
        if body["state"].as_str() != Some("recorded") {
            return Err(refuse(format!(
                "`{verb}` did not record a scope approval: {}",
                short(body)
            )));
        }
        if !body["duplicate"].is_boolean() {
            return Err(refuse(format!("`{verb}` receipt has no duplicate flag")));
        }
        if body["project"].as_str() != Some(project)
            || !body["issue"]
                .as_str()
                .is_some_and(|i| i.eq_ignore_ascii_case(issue))
        {
            return Err(refuse(format!(
                "`{verb}` receipt does not name {project}/{issue}"
            )));
        }
        if body["source"].as_str() != Some(source) {
            return Err(refuse(format!("`{verb}` receipt names another source")));
        }
        let recorded_id = text(body, "approval_id", verb)?;
        if let Some(req_id) = id {
            if recorded_id != req_id {
                return Err(refuse(format!(
                    "`{verb}` receipt names approval_id {recorded_id:?}, expected {req_id:?}"
                )));
            }
        }
        text(body, "scope_digest", verb)?;
        text(body, "recorded_via", verb)?;
        Ok(body.clone())
    })
}

/// `cadence audit scope --issue X --project P` (CAD-1946): project-scoped readback.
pub fn scope_project(
    target: &RemoteTarget,
    wake_timeout: u64,
    project: &str,
    issue: &str,
) -> Result<(Value, i32)> {
    let body = call(
        target,
        wake_timeout,
        "audit_scope_project",
        args(&[("project", json!(project)), ("issue", json!(issue))]),
    )?;
    scope_project_answer(&body, project, issue)
}

pub(crate) fn scope_project_answer(
    body: &Value,
    project: &str,
    issue: &str,
) -> Result<(Value, i32)> {
    let verb = "audit_scope_project";
    let state = text(body, "state", verb)?;
    if state != "ok" {
        if let Some(p) = body.get("project").filter(|v| !v.is_null()) {
            if p.as_str() != Some(project) {
                return Err(refuse(format!(
                    "`{verb}` answered for another project than {project}"
                )));
            }
        }
        if let Some(i) = body.get("issue").filter(|v| !v.is_null()) {
            if !i
                .as_str()
                .is_some_and(|got| got.eq_ignore_ascii_case(issue))
            {
                return Err(refuse(format!(
                    "`{verb}` answered for another issue than {issue}"
                )));
            }
        }
        let reason = body["reason"].as_str().unwrap_or(state);
        return Ok((json!({"state": state, "reason": reason}), 1));
    }
    if body["project"].as_str() != Some(project)
        || !body["issue"]
            .as_str()
            .is_some_and(|i| i.eq_ignore_ascii_case(issue))
    {
        return Err(refuse(format!(
            "`{verb}` answered for another project/issue than {project}/{issue}"
        )));
    }
    let rows = body["approvals"]
        .as_array()
        .ok_or_else(|| refuse(format!("`{verb}` answer has no approvals list")))?;
    let mut normalized = Vec::with_capacity(rows.len());
    for row in rows {
        let approval_id = text(row, "approval_id", verb)?;
        let scope_digest = text(row, "scope_digest", verb)?;
        text(row, "source", verb)?;
        text(row, "recorded_via", verb)?;
        let revoked = match row.get("revoked") {
            Some(Value::Bool(b)) => *b,
            Some(_) => {
                return Err(refuse(format!("`{verb}` row has non-boolean revoked flag")));
            }
            None => match row.get("revoked_at") {
                Some(Value::Null) => false,
                Some(Value::String(s)) if !s.trim().is_empty() => true,
                _ => {
                    return Err(refuse(format!(
                        "`{verb}` row has missing or invalid revoked_at field"
                    )));
                }
            },
        };
        let mut obj = row
            .as_object()
            .cloned()
            .ok_or_else(|| refuse(format!("`{verb}` row is not an object")))?;
        obj.insert("approval_id".into(), json!(approval_id));
        obj.insert("digest".into(), json!(scope_digest));
        obj.insert("revoked".into(), json!(revoked));
        normalized.push(Value::Object(obj));
    }
    let mut out = body
        .as_object()
        .cloned()
        .ok_or_else(|| refuse(format!("`{verb}` answer is not an object")))?;
    out.insert("approvals".into(), Value::Array(normalized));
    Ok((Value::Object(out), 0))
}

/// `cadence audit designate <alias> --project P --source S [--revoke]` (CAD-1946).
pub fn designate_project(
    target: &RemoteTarget,
    wake_timeout: u64,
    alias: &str,
    project: &str,
    source: &str,
    revoke: bool,
) -> Result<Value> {
    let mut call_args = args(&[
        ("alias", json!(alias)),
        ("project", json!(project)),
        ("source", json!(source)),
    ]);
    if revoke {
        call_args.insert("revoke".into(), json!(true));
    }
    let body = call(target, wake_timeout, "audit_designate_project", call_args)?;
    designate_project_answer(&body, alias, project, revoke)
}

pub(crate) fn designate_project_answer(
    body: &Value,
    alias: &str,
    project: &str,
    revoke: bool,
) -> Result<Value> {
    let verb = "audit_designate_project";
    check_receipt(verb, || {
        if body["project"].as_str() != Some(project) {
            return Err(refuse(format!(
                "`{verb}` receipt names another project than {project}"
            )));
        }
        if revoke {
            if body["state"].as_str() != Some("revoked")
                || !body["alias"]
                    .as_str()
                    .is_some_and(|a| a.eq_ignore_ascii_case(alias))
                || !body["revoked"].is_boolean()
            {
                return Err(refuse(format!(
                    "`{verb}` revoke receipt mismatch: {}",
                    short(body)
                )));
            }
        } else {
            let designation = body
                .get("designation")
                .filter(|d| d.is_object())
                .ok_or_else(|| refuse(format!("`{verb}` receipt has no designation object")))?;
            if body["state"].as_str() != Some("recorded")
                || !designation["alias"]
                    .as_str()
                    .is_some_and(|a| a.eq_ignore_ascii_case(alias))
                || designation
                    .get("project")
                    .and_then(Value::as_str)
                    .is_some_and(|p| p != project)
            {
                return Err(refuse(format!(
                    "`{verb}` receipt mismatch: {}",
                    short(body)
                )));
            }
        }
        Ok(body.clone())
    })
}

/// `cadence audit designations [--project P]` (CAD-1946).
pub fn designations_project(
    target: &RemoteTarget,
    wake_timeout: u64,
    project: Option<&str>,
) -> Result<Value> {
    let mut call_args = Map::new();
    if let Some(p) = project {
        call_args.insert("project".into(), json!(p));
    }
    let body = call(
        target,
        wake_timeout,
        "audit_designations_project",
        call_args,
    )?;
    designations_project_answer(&body, project)
}

pub(crate) fn designations_project_answer(body: &Value, project: Option<&str>) -> Result<Value> {
    let verb = "audit_designations_project";
    if body["state"].as_str() != Some("ok") {
        return Err(refuse(format!(
            "`{verb}` did not return designations: {}",
            short(body)
        )));
    }
    if let Some(p) = project {
        if body["project"].as_str() != Some(p) {
            return Err(refuse(format!(
                "`{verb}` answered for another project than {p}"
            )));
        }
    }
    if !body["designations"].is_array() {
        return Err(refuse(format!("`{verb}` answer has no designations array")));
    }
    Ok(body.clone())
}

/// `cadence audit digest [--project P] [--since W]` (CAD-1946).
pub fn digest_project(
    target: &RemoteTarget,
    wake_timeout: u64,
    project: Option<&str>,
    since: Option<&str>,
) -> Result<Value> {
    let mut call_args = Map::new();
    if let Some(p) = project {
        call_args.insert("project".into(), json!(p));
    }
    if let Some(s) = since {
        call_args.insert("since".into(), json!(s));
    }
    let body = call(target, wake_timeout, "audit_digest_project", call_args)?;
    digest_project_answer(&body, project)
}

pub(crate) fn digest_project_answer(body: &Value, project: Option<&str>) -> Result<Value> {
    let verb = "audit_digest_project";
    if body["state"].as_str() != Some("ok") {
        return Err(refuse(format!(
            "`{verb}` did not return digest: {}",
            short(body)
        )));
    }
    if let Some(p) = project {
        if body["project"].as_str() != Some(p) {
            return Err(refuse(format!(
                "`{verb}` answered for another project than {p}"
            )));
        }
    }
    if !body["approvals"].is_array() {
        return Err(refuse(format!("`{verb}` answer has no approvals array")));
    }
    Ok(body.clone())
}

/// `cadence audit approve --delegated --pr N --head SHA --source S` (CAD-1946):
/// recorded by a designated agent with `cli.write`, never spending `audit.approve`.
#[allow(clippy::too_many_arguments)]
pub fn approve_delegated_project(
    target: &RemoteTarget,
    wake_timeout: u64,
    project: Option<&str>,
    issue: Option<&str>,
    repo: &str,
    pr: u64,
    head: &str,
    scope: Option<&str>,
    source: &str,
) -> Result<Value> {
    let mut call_args = args(&[
        ("repo", json!(repo)),
        ("pr", json!(pr)),
        ("head", json!(head)),
        ("source", json!(source)),
    ]);
    if let Some(p) = project {
        call_args.insert("project".into(), json!(p));
    }
    if let Some(i) = issue {
        call_args.insert("issue".into(), json!(i));
    }
    if let Some(s) = scope {
        call_args.insert("scope".into(), json!(s));
    }
    let body = call(
        target,
        wake_timeout,
        "audit_approve_delegated_project",
        call_args,
    )?;
    approve_delegated_project_answer(&body, project, issue, repo, pr, head)
}

pub(crate) fn approve_delegated_project_answer(
    body: &Value,
    project: Option<&str>,
    issue: Option<&str>,
    repo: &str,
    pr: u64,
    head: &str,
) -> Result<Value> {
    let verb = "audit_approve_delegated_project";
    check_receipt(verb, || {
        let state = body["state"].as_str().unwrap_or_default();
        if !matches!(state, "recorded" | "already_approved") {
            return Err(refuse(format!(
                "`{verb}` did not record a delegated approval: {}",
                short(body)
            )));
        }
        if !body["duplicate"].is_boolean() {
            return Err(refuse(format!("`{verb}` receipt has no duplicate flag")));
        }
        let approval = body
            .get("approval")
            .filter(|a| a.is_object())
            .ok_or_else(|| refuse(format!("`{verb}` receipt has no approval object")))?;
        text(approval, "approval_id", verb)?;
        if !approval["head_sha"]
            .as_str()
            .is_some_and(|h| h.eq_ignore_ascii_case(head))
            || approval["scope"]["pr"].as_u64() != Some(pr)
            || !approval["scope"]["repo"]
                .as_str()
                .is_some_and(|r| r.eq_ignore_ascii_case(repo))
        {
            return Err(refuse(format!(
                "`{verb}` receipt does not name {repo}#{pr} at {head}"
            )));
        }
        if let Some(p) = project {
            if approval["project"].as_str() != Some(p) {
                return Err(refuse(format!(
                    "`{verb}` receipt names another project than {p}"
                )));
            }
        }
        if let Some(i) = issue {
            if !approval["issue"]
                .as_str()
                .is_some_and(|got| got.eq_ignore_ascii_case(i))
            {
                return Err(refuse(format!(
                    "`{verb}` receipt names another issue than {i}"
                )));
            }
        }
        Ok(body.clone())
    })
}
