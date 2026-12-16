use super::{args, call, check_receipt, refuse, row_text, short, text, valid_login};
use crate::error::Result;
use crate::remote_cli::RemoteTarget;
use serde_json::{json, Map, Value};

// ---- project eligibility and identity attestations (AOS-473, CAD-2001) -----

/// A project key: the tenant's `projectKeySchema`. The key is the scope, so it
/// is validated before a request rather than after a refusal.
pub fn valid_project_key(key: &str) -> bool {
    let bytes = key.as_bytes();
    (1..=32).contains(&bytes.len())
        && bytes[0] != b'-'
        && bytes
            .iter()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || *b == b'-')
}

/// A workspace principal id: the tenant's `HOSTED_ID_PATTERN`.
fn valid_subject_id(id: &str) -> bool {
    (1..=200).contains(&id.len())
        && id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
}

/// One eligibility row of a project: the principal the owner admitted, the
/// GitHub login the workspace attests for it (null until the owner attests
/// one), and when the eligibility was recorded. The join is the point: an
/// unbound principal stays visible as `github_login: null` instead of
/// disappearing, because its verdicts cannot count yet.
fn eligibility_row(row: &Value, project: &str, verb: &str) -> Result<Value> {
    if let Some(named) = row.get("project").and_then(Value::as_str) {
        if named != project {
            return Err(refuse(format!(
                "`{verb}` row names project {named:?}, not {project:?}"
            )));
        }
    }
    let subject = row_text(row, "subject_id", verb)?;
    if !valid_subject_id(subject) {
        return Err(refuse(format!(
            "`{verb}` row names subject_id {subject:?}, which is not a principal id"
        )));
    }
    let login = match row.get("github_login") {
        None | Some(Value::Null) => Value::Null,
        Some(login) => {
            let login = login.as_str().filter(|l| valid_login(l)).ok_or_else(|| {
                refuse(format!(
                    "`{verb}` row names github_login {login:?}, which is not a GitHub login"
                ))
            })?;
            json!(login.to_ascii_lowercase())
        }
    };
    Ok(json!({
        "project": project,
        "subject_id": subject,
        "github_login": login,
        "recorded_at": row_text(row, "recorded_at", verb)?,
    }))
}

/// `cadence audit reviewers` for a hosted org: one project's eligibility map
/// joined to the workspace identity attestation. `audit_reviewers_project`
/// takes exactly the project, so the caller must name it — a repo never picks
/// one, and a project with no proven policy is refused rather than answered
/// empty.
pub fn reviewers(target: &RemoteTarget, wake_timeout: u64, project: &str) -> Result<(Value, i32)> {
    let body = call(
        target,
        wake_timeout,
        "audit_reviewers_project",
        args(&[("project", json!(project))]),
    )?;
    reviewers_answer(&body, project)
}

pub(crate) fn reviewers_answer(body: &Value, project: &str) -> Result<(Value, i32)> {
    let verb = "audit_reviewers_project";
    let state = text(body, "state", verb)?;
    if state != "ok" {
        // A refusal carries no evidence, but it must not be another project's.
        if let Some(named) = body.get("project").and_then(Value::as_str) {
            if named != project {
                return Err(refuse(format!(
                    "`{verb}` answered for another project than {project}: {named:?}"
                )));
            }
        }
        let reason = body["reason"].as_str().unwrap_or(state);
        return Ok((json!({"state": state, "reason": reason}), 1));
    }
    if body["project"].as_str() != Some(project) {
        return Err(refuse(format!(
            "`{verb}` answered for another project than {project}"
        )));
    }
    let rows = body["reviewers"]
        .as_array()
        .ok_or_else(|| refuse(format!("`{verb}` answer has no reviewers list")))?
        .iter()
        .map(|row| eligibility_row(row, project, verb))
        .collect::<Result<Vec<_>>>()?;
    Ok((
        json!({"state": "ok", "project": project, "reviewers": rows}),
        0,
    ))
}

/// `cadence audit reviewers set` for a hosted org: replace one project's whole
/// eligibility map. The tenant checks the live owner and the `audit.approve`
/// scope; the receipt must name exactly the project and principals sent, or
/// the outcome is unknown and the caller re-reads the map before repeating the
/// write — an eligibility change that was not recorded must never read as
/// recorded. Zero principals is a real replacement (it clears
/// the project), not a no-op.
pub fn set_reviewers(
    target: &RemoteTarget,
    wake_timeout: u64,
    project: &str,
    subjects: &[String],
) -> Result<Value> {
    let rows: Vec<Value> = subjects
        .iter()
        .map(|subject| json!({"subject_id": subject}))
        .collect();
    let body = call(
        target,
        wake_timeout,
        "audit_reviewers_project_set",
        args(&[("project", json!(project)), ("reviewers", json!(rows))]),
    )?;
    set_reviewers_answer(&body, project, subjects)
}

pub(crate) fn set_reviewers_answer(
    body: &Value,
    project: &str,
    subjects: &[String],
) -> Result<Value> {
    let verb = "audit_reviewers_project_set";
    check_receipt(verb, || {
        if body["state"].as_str() != Some("recorded") {
            return Err(refuse(format!(
                "`{verb}` did not record the eligibility map: {}",
                short(body)
            )));
        }
        if body["project"].as_str() != Some(project) {
            return Err(refuse(format!(
                "`{verb}` receipt names another project than {project}"
            )));
        }
        let rows = body["reviewers"]
            .as_array()
            .ok_or_else(|| refuse(format!("`{verb}` receipt has no reviewers list")))?
            .iter()
            .map(|row| eligibility_row(row, project, verb))
            .collect::<Result<Vec<_>>>()?;
        // The receipt proves the map that now stands: exactly the principals sent.
        let mut recorded: Vec<&str> = rows
            .iter()
            .filter_map(|row| row["subject_id"].as_str())
            .collect();
        let mut sent: Vec<&str> = subjects.iter().map(String::as_str).collect();
        recorded.sort_unstable();
        sent.sort_unstable();
        if recorded != sent {
            return Err(refuse(format!(
                "`{verb}` receipt does not echo the {} principal(s) sent",
                subjects.len()
            )));
        }
        Ok(json!({"state": "recorded", "project": project, "reviewers": rows}))
    })
}

/// One workspace identity attestation: the principal, the GitHub login the
/// owner attested for it, and when. This is an attestation the gate counts
/// against the PR author — never a claim of OAuth verification.
fn identity_row(row: &Value, verb: &str) -> Result<Value> {
    let subject = row_text(row, "subject_id", verb)?;
    if !valid_subject_id(subject) {
        return Err(refuse(format!(
            "`{verb}` row names subject_id {subject:?}, which is not a principal id"
        )));
    }
    let login = row_text(row, "github_login", verb)?;
    if !valid_login(login) {
        return Err(refuse(format!(
            "`{verb}` row names github_login {login:?}, which is not a GitHub login"
        )));
    }
    if row["identity_source"].as_str() != Some("owner-attested") {
        return Err(refuse(format!(
            "`{verb}` row is not an owner-attested identity"
        )));
    }
    Ok(json!({
        "subject_id": subject,
        "github_login": login.to_ascii_lowercase(),
        "attested_by": row.get("attested_by").and_then(Value::as_str),
        "attested_at": row_text(row, "attested_at", verb)?,
    }))
}

/// `cadence audit identities` for a hosted org: the workspace owner's
/// principal→GitHub-login attestation map. The tenant admits it for the live
/// human owner only, so an agent's answer is a refusal, never an empty map.
pub fn identities(target: &RemoteTarget, wake_timeout: u64) -> Result<(Value, i32)> {
    let body = call(target, wake_timeout, "audit_identities", Map::new())?;
    identities_answer(&body)
}

pub(crate) fn identities_answer(body: &Value) -> Result<(Value, i32)> {
    let verb = "audit_identities";
    let state = text(body, "state", verb)?;
    if state != "ok" {
        let reason = body["reason"].as_str().unwrap_or(state);
        return Ok((json!({"state": state, "reason": reason}), 1));
    }
    let rows = body["identities"]
        .as_array()
        .ok_or_else(|| refuse(format!("`{verb}` answer has no identities list")))?
        .iter()
        .map(|row| identity_row(row, verb))
        .collect::<Result<Vec<_>>>()?;
    Ok((json!({"state": "ok", "identities": rows}), 0))
}

/// `cadence audit identities set` for a hosted org: replace the workspace's
/// owner-attested identity map. The receipt must echo exactly the rows sent
/// (the tenant lowercases each login) or the outcome is unknown: the caller
/// re-reads the map before repeating the write, because an attestation that
/// was not recorded must never read as recorded.
pub fn set_identities(
    target: &RemoteTarget,
    wake_timeout: u64,
    identities: &[(String, String)],
) -> Result<Value> {
    let rows: Vec<Value> = identities
        .iter()
        .map(|(subject, login)| json!({"subject_id": subject, "github_login": login}))
        .collect();
    let body = call(
        target,
        wake_timeout,
        "audit_identities_set",
        args(&[("identities", json!(rows))]),
    )?;
    set_identities_answer(&body, identities)
}

pub(crate) fn set_identities_answer(
    body: &Value,
    identities: &[(String, String)],
) -> Result<Value> {
    let verb = "audit_identities_set";
    check_receipt(verb, || {
        if body["state"].as_str() != Some("recorded") {
            return Err(refuse(format!(
                "`{verb}` did not record the identities: {}",
                short(body)
            )));
        }
        let rows = body["identities"]
            .as_array()
            .ok_or_else(|| refuse(format!("`{verb}` receipt has no identities list")))?
            .iter()
            .map(|row| identity_row(row, verb))
            .collect::<Result<Vec<_>>>()?;
        let key = |row: &Value| {
            (
                row["subject_id"].as_str().unwrap_or_default().to_string(),
                row["github_login"]
                    .as_str()
                    .unwrap_or_default()
                    .to_ascii_lowercase(),
            )
        };
        let mut recorded: Vec<(String, String)> = rows.iter().map(key).collect();
        let mut sent: Vec<(String, String)> = identities
            .iter()
            .map(|(subject, login)| (subject.clone(), login.to_ascii_lowercase()))
            .collect();
        recorded.sort();
        sent.sort();
        if recorded != sent {
            return Err(refuse(format!(
                "`{verb}` receipt does not echo the {} identity row(s) sent",
                identities.len()
            )));
        }
        Ok(json!({"state": "recorded", "identities": rows}))
    })
}
