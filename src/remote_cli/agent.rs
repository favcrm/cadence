//! Hosted agent profile, enrollment, and workspace-skill replies.

use serde_json::{Map, Value};

use super::protocol::mutating_cli_verb;
use crate::error::Error;

/// CAD-2101: a profile write's 2xx must carry a `profile` object with a
/// profile id (the named one, for an update) and a numeric revision.
pub(super) fn profile_receipt_correlates(
    verb: &str,
    receipt: &Value,
    arguments: &Map<String, Value>,
) -> bool {
    let Some(profile) = receipt.get("profile") else {
        return false;
    };
    let id = profile.get("id").and_then(Value::as_str);
    let named = if verb == "agent_profile_update" {
        id.is_some() && id == arguments.get("id").and_then(Value::as_str)
    } else {
        id.is_some_and(|id| !id.is_empty())
    };
    named && profile.get("revision").is_some_and(Value::is_u64)
}

/// CAD-2396: the board names why it refused a package, and the reason is the
/// fix, so it is shown. `refusal_fields` keeps only a safe lowercase code; no
/// package text is ever echoed.
pub(super) fn skill_refusal(
    verb: &str,
    status: u16,
    code: Option<&str>,
    reason: Option<&str>,
) -> Option<Error> {
    if !matches!(verb, "workspace_skill_check" | "workspace_skill_draft")
        || code != Some("skill_refused")
    {
        return None;
    }
    let reason = reason.unwrap_or("unnamed");
    Some(Error::invalid(
        "skill_refused",
        format!(
            "the board refused the package: {reason} (skill_refused, HTTP {status}). Fix the \
             package and run `workspace-skill check` again. Nothing was written"
        ),
    ))
}

/// CAD-2396: a workspace-skill write's 2xx names the skill it wrote. A draft
/// carries the revision it saved; an approve carries exactly the approved
/// revision and digest that were asked for; a revoke carries no approval.
pub(super) fn skill_receipt_correlates(
    verb: &str,
    reply: &Value,
    arguments: &Map<String, Value>,
) -> bool {
    // A delete answers `{name, deleted: true}` for exactly the skill it removed.
    if verb == "workspace_skill_delete" {
        return arguments.get("name").and_then(Value::as_str).is_some()
            && reply.get("name") == arguments.get("name")
            && reply.get("deleted") == Some(&Value::Bool(true));
    }
    let Some(skill) = reply.get("skill") else {
        return false;
    };
    let name = arguments.get("name").and_then(Value::as_str);
    if name.is_none() || skill.get("name").and_then(Value::as_str) != name {
        return false;
    }
    match verb {
        "workspace_skill_draft" => reply.get("revision").is_some_and(Value::is_u64),
        "workspace_skill_approve" => {
            let approved = skill.get("approved");
            approved.and_then(|a| a.get("revision")) == arguments.get("revision")
                && approved.and_then(|a| a.get("digest")) == arguments.get("digest")
                && arguments.contains_key("revision")
        }
        "workspace_skill_revoke" => skill.get("approved").is_some_and(Value::is_null),
        _ => false,
    }
}

pub(super) fn enroll_receipt_correlates(
    verb: &str,
    reply: &Value,
    arguments: &Map<String, Value>,
) -> bool {
    if reply.get("ok").and_then(Value::as_bool) != Some(true) {
        return false;
    }
    let Some(data) = reply.get("data").and_then(Value::as_object) else {
        return false;
    };
    let non_empty_str = |obj: &Map<String, Value>, key: &str| {
        obj.get(key)
            .and_then(Value::as_str)
            .is_some_and(|s| !s.is_empty())
    };
    match verb {
        "agent_enroll_start" => match data.get("state").and_then(Value::as_str) {
            Some("pending") => {
                non_empty_str(data, "request_id") && non_empty_str(data, "approval_url")
            }
            Some("active") => {
                non_empty_str(data, "enrollment_id") && non_empty_str(data, "profile_id")
            }
            _ => false,
        },
        "agent_enroll_approve" => {
            let Some(enrollment) = data.get("enrollment").and_then(Value::as_object) else {
                return false;
            };
            let req_id = arguments.get("request_id").and_then(Value::as_str);
            let prof_id = arguments.get("profile_id").and_then(Value::as_str);
            req_id.is_some()
                && prof_id.is_some()
                && enrollment.get("id").and_then(Value::as_str) == req_id
                && enrollment.get("profile_id").and_then(Value::as_str) == prof_id
                && enrollment.get("state").and_then(Value::as_str) == Some("active")
        }
        "agent_enroll_revoke" => {
            let Some(enrollment) = data.get("enrollment").and_then(Value::as_object) else {
                return false;
            };
            let req_id = arguments.get("request_id").and_then(Value::as_str);
            req_id.is_some()
                && enrollment.get("id").and_then(Value::as_str) == req_id
                && enrollment.get("state").and_then(Value::as_str) == Some("revoked")
        }
        _ => false,
    }
}

/// CAD-2101: a tenant board that predates the profile verbs answers
/// `501 not_implemented` before it reads anything. Say to update the board,
/// never that coordination is unavailable. A newer tenant behind an older
/// control answers a bare `400 invalid_request`, which a bad value gets too,
/// so that case is left to the verb's own refusal text.
pub(super) fn profile_board_too_old(verb: &str, status: u16) -> Option<Error> {
    if !(verb.starts_with("agent_profile_") || verb.starts_with("workspace_skill_"))
        || status != 501
    {
        return None;
    }
    let nothing = if mutating_cli_verb(verb) {
        "Nothing was written"
    } else {
        "Nothing was read"
    };
    Some(Error::invalid(
        "not_implemented",
        format!(
            "this workspace's board predates `{verb}` (HTTP {status}, not_implemented) — update \
             the board first, then use this client. {nothing}"
        ),
    ))
}
