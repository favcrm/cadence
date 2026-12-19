use std::io::Read;
use std::path::Path;
use std::process::{Command, Stdio};

use serde_json::{json, Value};
use uuid::Uuid;

use super::{
    actor_of, after, escape, matches, push_bounded, ActivityQuery, Row, PM_ACTIONS,
    PM_GIT_OUTPUT_CAP, RECEIPT_TEXT_MAX, RESOURCE_MAX, SCHEMA_VERSION, SESSION_DENIAL_REASONS,
    SESSION_MUTATIONS, SESSION_REVISION_AVAILABILITY,
};
use crate::error::{Error, Result};
use crate::store::issue_contract::InstallationId;

fn pm_action(raw: Option<&str>) -> Option<&'static str> {
    PM_ACTIONS.iter().copied().find(|a| Some(*a) == raw)
}

/// Non-empty, control-free text of at most `max` bytes.
fn bounded_text(raw: Option<&str>, max: usize) -> Option<&str> {
    raw.filter(|s| (1..=max).contains(&s.len()) && !s.chars().any(char::is_control))
}

/// A UUID, returned in canonical lowercase hyphenated form.
fn uuid_text(raw: Option<&str>) -> Option<String> {
    raw.and_then(|s| Uuid::parse_str(s).ok())
        .map(|u| u.to_string())
}

fn is_sha256_digest(text: &str) -> bool {
    text.strip_prefix("sha256:").is_some_and(|hex| {
        hex.len() == 64
            && hex
                .bytes()
                .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
    })
}

/// A claimed conversation or PM prepared row of this company. Every field
/// must be canonical; a malformed claimed row fails the page.
pub(super) fn pm_scoped_row(
    seq: i64,
    kind: &str,
    at: f64,
    alias: &str,
    value: &Value,
    q: &ActivityQuery,
) -> Result<Row> {
    let malformed = || Error::internal("activity scoped receipt is malformed");
    let str_of = |field: &str| value.get(field).and_then(Value::as_str);
    if value.get("schema_version").and_then(Value::as_i64) != Some(SCHEMA_VERSION)
        || value.get("causation_id") != Some(&Value::Null)
        || value
            .get("revision_or_digest")
            .is_some_and(|v| !v.is_null())
    {
        return Err(malformed());
    }
    let request = uuid_text(str_of("request_id")).ok_or_else(malformed)?;
    let correlation = uuid_text(str_of("correlation_id")).ok_or_else(malformed)?;
    if request != correlation {
        return Err(malformed());
    }
    let reason = bounded_text(str_of("reason"), RECEIPT_TEXT_MAX).ok_or_else(malformed)?;
    let human = actor_of(value.get("human"), &q.company)?;
    if human.is_null() {
        return Err(malformed());
    }
    let (action, outcome, target) = if kind == "conversation_created" {
        if str_of("action") != Some("conversation_created") || str_of("outcome") != Some("created")
        {
            return Err(malformed());
        }
        let thread = bounded_text(str_of("thread"), RECEIPT_TEXT_MAX).ok_or_else(malformed)?;
        (
            "conversation_created",
            "created",
            format!("alias:{}/conversation:{}", escape(alias), escape(thread)),
        )
    } else {
        if str_of("outcome") != Some("prepared")
            || value
                .get("at")
                .and_then(Value::as_f64)
                .is_none_or(|n| !n.is_finite())
        {
            return Err(malformed());
        }
        let action = pm_action(str_of("action")).ok_or_else(malformed)?;
        let resource = bounded_text(str_of("resource"), RESOURCE_MAX).ok_or_else(malformed)?;
        (action, "prepared", resource.to_string())
    };
    Ok(Row {
        at,
        event_id: format!("event-{seq:020}"),
        action: action.to_string(),
        target,
        outcome: outcome.to_string(),
        human,
        source: "core".to_string(),
        revision_or_digest: Value::Null,
        receipt: json!({
            "reason": reason,
            "request_id": request,
            "correlation_id": correlation,
            "causation_id": null,
        }),
    })
}

/// PM receipts: the single `Activity-Receipt` trailer in each commit's closing
/// trailer block, for commits reachable from the configured PM repo's HEAD.
/// Only trailer values are read; commit bodies and paths are never projected.
pub(super) fn pm_git_rows(
    pm_dir: &Path,
    q: &ActivityQuery,
    last: Option<&(f64, String)>,
    fetch: usize,
    out: &mut Vec<Row>,
) -> Result<()> {
    let unreadable = || Error::internal("activity PM history is unreadable");
    let mut cmd = Command::new("git");
    cmd.arg("-C")
        .arg(pm_dir)
        .args([
            "log",
            "--no-color",
            "--format=%H%x1f%(trailers:key=Activity-Receipt,valueonly,separator=%x1e)%x00",
        ])
        .arg("HEAD")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    let mut child = crate::reaper::spawn(&mut cmd).map_err(|_| unreadable())?;
    let mut stdout = child.stdout.take().ok_or_else(unreadable)?;
    let mut bytes = Vec::new();
    let read = stdout
        .by_ref()
        .take((PM_GIT_OUTPUT_CAP + 1) as u64)
        .read_to_end(&mut bytes);
    if read.is_err() || bytes.len() > PM_GIT_OUTPUT_CAP {
        let _ = child.kill();
        let _ = child.wait();
        return Err(unreadable());
    }
    if !child.wait().map_err(|_| unreadable())?.success() {
        return Err(unreadable());
    }
    let text = std::str::from_utf8(&bytes).map_err(|_| unreadable())?;
    for record in text.split('\0') {
        let record = record.trim_start_matches('\n');
        if record.is_empty() {
            continue;
        }
        let (sha, trailers) = record.split_once('\x1f').ok_or_else(unreadable)?;
        let claims: Vec<&str> = trailers.split('\x1e').filter(|v| !v.is_empty()).collect();
        if claims.is_empty() {
            continue;
        }
        if claims.len() != 1 {
            return Err(Error::internal(
                "activity PM receipt is duplicated or malformed",
            ));
        }
        let receipt: Value = serde_json::from_str(claims[0])
            .map_err(|_| Error::internal("activity PM receipt is malformed"))?;
        if !receipt.is_object() {
            return Err(Error::internal("activity PM receipt is malformed"));
        }
        // Unscoped and foreign receipts are skipped, never assigned a tenant.
        match receipt.get("company").and_then(Value::as_str) {
            Some(company) if company == q.company.as_str() => {}
            _ => continue,
        }
        let row = pm_receipt_row(sha, &receipt, q)?;
        if matches(&row, q) && after(&row, last) {
            push_bounded(out, row, fetch);
        }
    }
    Ok(())
}

/// One canonical PM receipt of this company, committed at `sha`.
fn pm_receipt_row(sha: &str, receipt: &Value, q: &ActivityQuery) -> Result<Row> {
    let malformed = || Error::internal("activity PM receipt is malformed");
    let str_of = |field: &str| receipt.get(field).and_then(Value::as_str);
    if receipt.get("schema_version").and_then(Value::as_i64) != Some(SCHEMA_VERSION)
        || str_of("outcome") != Some("committed")
        || receipt.get("causation_id") != Some(&Value::Null)
        || !str_of("digest").is_some_and(is_sha256_digest)
    {
        return Err(malformed());
    }
    let action = pm_action(str_of("action")).ok_or_else(malformed)?;
    let resource = bounded_text(str_of("resource"), RESOURCE_MAX).ok_or_else(malformed)?;
    let reason = bounded_text(str_of("reason"), RECEIPT_TEXT_MAX).ok_or_else(malformed)?;
    let event_id = uuid_text(str_of("event_id")).ok_or_else(malformed)?;
    let request = uuid_text(str_of("request_id")).ok_or_else(malformed)?;
    let correlation = uuid_text(str_of("correlation_id")).ok_or_else(malformed)?;
    if request != correlation {
        return Err(malformed());
    }
    let at = receipt
        .get("at")
        .and_then(Value::as_f64)
        .filter(|n| n.is_finite())
        .ok_or_else(malformed)?;
    // A human without a role is not a canonical receipt human.
    let human = actor_of(
        receipt
            .get("human")
            .filter(|h| h.get("role").and_then(Value::as_str).is_some()),
        &q.company,
    )?;
    if human.is_null() {
        return Err(malformed());
    }
    Ok(Row {
        at,
        event_id: format!("pm-git:{event_id}"),
        action: action.to_string(),
        target: resource.to_string(),
        outcome: "committed".to_string(),
        human,
        source: "pm_git".to_string(),
        revision_or_digest: json!(sha),
        receipt: json!({
            "reason": reason,
            "request_id": request,
            "correlation_id": correlation,
            "causation_id": null,
        }),
    })
}

/// The exact (action, outcome, resource prefix) a producer writes for `kind`,
/// with its reason. Anything else is malformed, never a generic action.
fn family_matches(kind: &str, action: &str, outcome: &str, resource: &str, reason: &str) -> bool {
    let (outcomes, prefix): (&[&str], &str) = match (kind, action) {
        ("app_install_capability_approved", "app_install_capability_approved") => {
            (&["approved"], "install:")
        }
        ("app_install_capability_revoked", "app_install_capability_revoked") => {
            (&["revoked"], "install:")
        }
        ("app_run_created", "app_run_created") => (&["created"], "app-run:"),
        ("app_run_execution_approved", "app_run_approved") => (&["approved"], "app-run:"),
        ("app_run_cancelled", "app_run_cancelled") => (&["cancelled"], "app-run:"),
        ("app_run_step_dispatched", "app_run_step_dispatched") => {
            (&["prepared", "dispatched"], "app-run:")
        }
        ("public_authority_revoked", "public_authority_revoked") => (&["prepared"], "session:"),
        ("app_workspace_mutation_prepared", "app_workspace_installed") => {
            (&["prepared"], "catalog:")
        }
        ("app_workspace_mutation_prepared", "app_workspace_removed" | "app_workspace_restored") => {
            (&["prepared"], "install:")
        }
        ("app_workspace_mutation_finished", "app_workspace_installed") => {
            (&["installed", "uncertain", "refused"], "catalog:")
        }
        ("app_workspace_mutation_finished", "app_workspace_removed") => (
            &["removed", "already_removed", "uncertain", "refused"],
            "install:",
        ),
        ("app_workspace_mutation_finished", "app_workspace_restored") => (
            &[
                "restored",
                "already_live",
                "already_live_consent_recorded",
                "uncertain",
                "refused",
            ],
            "install:",
        ),
        _ => return false,
    };
    let reason_ok = if kind == "public_authority_revoked" {
        reason == "membership_withdrawn"
    } else {
        reason == action
    };
    outcomes.contains(&outcome) && resource.starts_with(prefix) && reason_ok
}

/// CAD-1374: one app-run, install-capability, workspace or public revocation
/// receipt of this company. A row with no company is legacy and is skipped,
/// never assigned a tenant or a later owner. A claimed row of this company that
/// fails validation fails the page. A dispatch names its performer (`human`,
/// or `system` with a null human); the sealed approver stays a separate
/// `initiating_human` and is never the performing human.
pub(super) fn app_family_row(
    seq: i64,
    kind: &str,
    at: f64,
    value: &Value,
    q: &ActivityQuery,
) -> Result<Option<Row>> {
    let malformed = || Error::internal("activity app receipt is malformed");
    let str_of = |field: &str| value.get(field).and_then(Value::as_str);
    if str_of("company") != Some(q.company.as_str()) {
        return Ok(None);
    }
    if value.get("schema_version").and_then(Value::as_i64) != Some(SCHEMA_VERSION)
        || value.get("causation_id") != Some(&Value::Null)
        || value
            .get("at")
            .is_some_and(|v| v.as_f64().is_none_or(|n| !n.is_finite()))
    {
        return Err(malformed());
    }
    let request = uuid_text(str_of("request_id")).ok_or_else(malformed)?;
    if uuid_text(str_of("correlation_id")).as_deref() != Some(request.as_str()) {
        return Err(malformed());
    }
    let action = str_of("action").ok_or_else(malformed)?;
    let outcome = str_of("outcome").ok_or_else(malformed)?;
    let resource = bounded_text(str_of("resource"), RESOURCE_MAX).ok_or_else(malformed)?;
    let reason = bounded_text(str_of("reason"), RECEIPT_TEXT_MAX).ok_or_else(malformed)?;
    if !family_matches(kind, action, outcome, resource, reason) {
        return Err(malformed());
    }
    let workspace = kind.starts_with("app_workspace_");
    let revision_or_digest = match value.get("revision_or_digest") {
        None if workspace => return Err(malformed()),
        None | Some(Value::Null) => Value::Null,
        Some(Value::String(d)) if is_sha256_digest(d) => json!(d),
        Some(_) => return Err(malformed()),
    };
    // A workspace receipt states why it has no digest. A valid digest states
    // none; a null digest must carry the exact literal for its outcome. The
    // literal is validated and projected, never a copied payload value.
    let unavailable = if workspace {
        match (
            revision_or_digest.is_null(),
            value.get("revision_or_digest_unavailable_reason"),
        ) {
            (false, Some(Value::Null)) => None,
            (true, Some(Value::String(stated))) => {
                let expected = match outcome {
                    "prepared" => "not_available_before_effect",
                    "refused" | "uncertain" => "outcome_not_confirmed",
                    "installed"
                    | "removed"
                    | "already_removed"
                    | "restored"
                    | "already_live"
                    | "already_live_consent_recorded" => "operation_result_has_no_digest",
                    _ => return Err(malformed()),
                };
                if stated.as_str() != expected {
                    return Err(malformed());
                }
                Some(expected)
            }
            _ => return Err(malformed()),
        }
    } else {
        None
    };
    // Only dispatch and revocation name an actor kind. A human is never
    // inferred for a system actor, and an initiator is never the performer.
    let explicit = matches!(kind, "app_run_step_dispatched" | "public_authority_revoked");
    let actor_kind = str_of("actor_kind");
    let human = actor_of(value.get("human"), &q.company)?;
    let actor_ok = match actor_kind {
        None => !explicit && !human.is_null(),
        Some("human") => kind == "app_run_step_dispatched" && !human.is_null(),
        Some("system") => explicit && human.is_null(),
        Some(_) => false,
    };
    if !actor_ok {
        return Err(malformed());
    }
    let mut receipt = json!({
        "reason": reason,
        "request_id": request,
        "correlation_id": request,
        "causation_id": null,
    });
    if let Some(kind_text) = actor_kind {
        receipt["actor_kind"] = json!(kind_text);
    }
    if kind == "app_run_step_dispatched" {
        receipt["initiating_human"] = actor_of(value.get("initiating_human"), &q.company)?;
    }
    if kind == "public_authority_revoked" {
        let target = bounded_text(str_of("target_user"), RECEIPT_TEXT_MAX).ok_or_else(malformed)?;
        receipt["target_user"] = json!(target);
    }
    if let Some(reason) = unavailable {
        receipt["unavailable_reason"] = json!(reason);
    }
    if kind.starts_with("app_workspace_") {
        if let Some(install) = str_of("install_id") {
            InstallationId::parse(install).map_err(|_| malformed())?;
            receipt["install_id"] = json!(install);
        }
    }
    Ok(Some(Row {
        at,
        event_id: format!("event-{seq:020}"),
        action: action.to_string(),
        target: resource.to_string(),
        outcome: outcome.to_string(),
        human,
        source: "core".to_string(),
        revision_or_digest,
        receipt,
    }))
}

/// CAD-1374: one board-session mutation or pre-auth denial frame of this
/// company, from the daemon stream. A frame with no company or another company
/// is skipped, never assigned a tenant. A claimed frame of this company that
/// fails validation fails the page.
pub(super) fn session_row(
    seq: i64,
    kind: &str,
    at: f64,
    value: &Value,
    q: &ActivityQuery,
) -> Result<Option<Row>> {
    let malformed = || Error::internal("activity session receipt is malformed");
    let str_of = |field: &str| value.get(field).and_then(Value::as_str);
    if str_of("company") != Some(q.company.as_str()) {
        return Ok(None);
    }
    if value.get("schema_version").and_then(Value::as_i64) != Some(SCHEMA_VERSION)
        || value.get("causation_id") != Some(&Value::Null)
        || value.get("revision_or_digest") != Some(&Value::Null)
        || str_of("revision_availability") != Some(SESSION_REVISION_AVAILABILITY)
        || !value
            .get("at")
            .and_then(Value::as_f64)
            .is_some_and(f64::is_finite)
    {
        return Err(malformed());
    }
    let request = uuid_text(str_of("request_id")).ok_or_else(malformed)?;
    if uuid_text(str_of("correlation_id")).as_deref() != Some(request.as_str()) {
        return Err(malformed());
    }
    let action = str_of("action").ok_or_else(malformed)?;
    let outcome = str_of("outcome").ok_or_else(malformed)?;
    let resource = bounded_text(str_of("resource"), RESOURCE_MAX).ok_or_else(malformed)?;
    let reason = bounded_text(str_of("reason"), RECEIPT_TEXT_MAX).ok_or_else(malformed)?;
    let actor_kind = str_of("actor_kind").ok_or_else(malformed)?;
    let agent = match value.get("agent") {
        None | Some(Value::Null) => None,
        Some(Value::String(a)) => {
            Some(bounded_text(Some(a.as_str()), RECEIPT_TEXT_MAX).ok_or_else(malformed)?)
        }
        Some(_) => return Err(malformed()),
    };

    let denied = kind == "board_session_security_denied";
    let frame_ok = if denied {
        action == "board_session_security_denied"
            && outcome == "refused"
            && resource == "board:session_exchange"
            && SESSION_DENIAL_REASONS.contains(&reason)
    } else {
        SESSION_MUTATIONS.contains(&action)
            && session_reason_ok(action, reason)
            && match kind {
                "board_session_mutation_prepared" => outcome == "prepared",
                _ => matches!(outcome, "completed" | "uncertain"),
            }
    };
    if !frame_ok {
        return Err(malformed());
    }

    let raw_targets = value
        .get("targets")
        .and_then(Value::as_array)
        .ok_or_else(malformed)?;
    let mut sessions = Vec::with_capacity(raw_targets.len());
    let mut projected = Vec::with_capacity(raw_targets.len());
    for raw in raw_targets {
        let (session, target) = session_target(raw, &q.company)?;
        sessions.push(session);
        projected.push(target);
    }
    if denied {
        if !raw_targets.is_empty() {
            return Err(malformed());
        }
    } else {
        let expected = match sessions.as_slice() {
            [one] => format!("session:{one}"),
            _ => "board:sessions".to_string(),
        };
        let single = matches!(action, "board_session_opened" | "board_session_logged_out");
        if sessions.is_empty() || resource != expected || (single && sessions.len() != 1) {
            return Err(malformed());
        }
    }

    // The acting human is the verified human only; `role_basis` is kept as
    // receipt metadata so a snapshot is never read as fresh privilege.
    if value.get("human").is_none() {
        return Err(malformed());
    }
    let mut human = actor_of(value.get("human"), &q.company)?;
    let role_basis = if human.is_null() {
        Value::Null
    } else if human["role"].is_null()
        || value["human"]["role_basis"].as_str() != Some("signed_session_snapshot")
    {
        return Err(malformed());
    } else {
        json!("signed_session_snapshot")
    };
    let by_agent = action == "board_session_revoked" && reason == "presented_by_agent";
    let revoke = action == "board_session_revoked";
    let actor_ok = match actor_kind {
        "human" => {
            !denied
                && !revoke
                && !human.is_null()
                && agent.is_none()
                && projected.len() == 1
                && human["sub"] == projected[0]["sub"]
                && human["session"] == projected[0]["session"]
                && human["role"] == projected[0]["role"]
        }
        "agent" => {
            agent.is_some()
                && human.is_null()
                && (denied || by_agent || action == "board_session_logged_out")
        }
        "operator" => {
            revoke
                && reason != "upload_account_setup_compensation"
                && !by_agent
                && agent.is_none()
                && human.is_null()
        }
        "system" => {
            action == "board_session_revoked"
                && reason == "upload_account_setup_compensation"
                && agent.is_none()
                && human.is_null()
        }
        "unknown" => {
            agent.is_none()
                && human.is_null()
                && (denied || by_agent || action == "board_session_logged_out")
        }
        _ => false,
    };
    if !actor_ok {
        return Err(malformed());
    }
    if !human.is_null() {
        human["display"] = json!("");
    }

    Ok(Some(Row {
        at,
        event_id: format!("event-{seq:020}"),
        action: action.to_string(),
        target: resource.to_string(),
        outcome: outcome.to_string(),
        human,
        source: "core".to_string(),
        revision_or_digest: Value::Null,
        receipt: json!({
            "reason": reason,
            "request_id": request,
            "correlation_id": request,
            "causation_id": null,
            "actor_kind": actor_kind,
            "agent": agent,
            "role_basis": role_basis,
            "targets": projected,
            "revision_availability": SESSION_REVISION_AVAILABILITY,
        }),
    }))
}

/// The exact reason each session mutation action may carry.
fn session_reason_ok(action: &str, reason: &str) -> bool {
    match action {
        "board_session_opened" => reason == "platform_sign_in",
        "board_session_logged_out" => reason == "session_logout",
        "board_session_revoked" => matches!(
            reason,
            "presented_by_agent"
                | "operator_revoke"
                | "operator_revoke_all"
                | "operator_secret_rotate"
                | "operator_device_login_retired"
                | "upload_account_setup_compensation"
        ),
        _ => false,
    }
}

/// One projected target of a board-session frame: a public session reference,
/// its bounded subject, role and signed-snapshot basis, all of the frame's
/// company. Anything else (a foreign company, a local origin) is malformed.
fn session_target(raw: &Value, company: &str) -> Result<(String, Value)> {
    let malformed = || Error::internal("activity session receipt is malformed");
    let str_of = |field: &str| raw.get(field).and_then(Value::as_str);
    let session = str_of("session")
        .filter(|s| {
            s.len() == 8
                && s.bytes()
                    .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
        })
        .ok_or_else(malformed)?;
    let role = match str_of("role") {
        Some(r) if r == "operator" || r == "member" => r,
        _ => return Err(malformed()),
    };
    let sub = bounded_text(str_of("sub"), 128).ok_or_else(malformed)?;
    if str_of("origin") != Some("public")
        || str_of("role_basis") != Some("signed_session_snapshot")
        || str_of("company") != Some(company)
    {
        return Err(malformed());
    }
    Ok((
        session.to_string(),
        json!({
            "session": session,
            "origin": "public",
            "sub": sub,
            "role": role,
            "role_basis": "signed_session_snapshot",
            "company": company,
        }),
    ))
}
