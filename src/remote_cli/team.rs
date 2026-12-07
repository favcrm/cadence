//! Hosted workspace team requests and receipts.

use std::collections::HashSet;

use serde_json::{Map, Value};

use super::{nonempty_text, reject, trim_tenant_text};
use crate::error::Result;

/// A platform team mutation receipt names the entity this call changed, and
/// the tenant parses it with the membership wire schema before answering:
/// `{invite}` (id, email, role, status, createdAt, expiresAt), `{member}`
/// (userId, name, email, role, joinedAt) and `{removed}` (the removed
/// userId). The server normalizes an invite address to trimmed lowercase at
/// its boundary and answers `201` for a new invite (the requested role) or
/// `200` for an existing live pending invite, whose stored role may
/// legitimately differ from the requested one. A reply that does not name
/// the sent entity proves nothing about this write.
pub(super) fn team_receipt_correlates(
    verb: &str,
    status: u16,
    reply: &Value,
    arguments: &Map<String, Value>,
) -> bool {
    let invite = || reply.get("invite").filter(|value| value.is_object());
    match verb {
        "team_invite" => {
            let (Some(invite), Some(email), Some(requested)) = (
                invite(),
                argument_text(arguments, "email"),
                argument_text(arguments, "role"),
            ) else {
                return false;
            };
            let stored = membership_role(invite);
            nonempty_text(invite.get("id")).is_some()
                && nonempty_text(invite.get("email")).is_some()
                && stored.is_some()
                && nonempty_text(invite.get("createdAt")).is_some()
                && nonempty_text(invite.get("expiresAt")).is_some()
                && invite.get("status").and_then(Value::as_str) == Some("pending")
                // `201` created the invite for the requested role; `200` is
                // an existing live pending invite whose role is stored state.
                && matches!(status, 200 | 201)
                && (status != 201 || stored == Some(requested))
                && invite
                    .get("email")
                    .and_then(Value::as_str)
                    .is_some_and(|got| normalized_email_matches(email, got))
        }
        "team_revoke_invite" => {
            let (Some(invite), Some(id)) = (invite(), argument_text(arguments, "invite_id")) else {
                return false;
            };
            status == 200
                && nonempty_text(invite.get("email")).is_some()
                && membership_role(invite).is_some()
                && nonempty_text(invite.get("createdAt")).is_some()
                && nonempty_text(invite.get("expiresAt")).is_some()
                && invite.get("id").and_then(Value::as_str) == Some(id)
                && invite.get("status").and_then(Value::as_str) == Some("revoked")
        }
        "team_set_role" => {
            let (Some(member), Some(user), Some(requested)) = (
                reply.get("member").filter(|value| value.is_object()),
                argument_text(arguments, "user_id"),
                argument_text(arguments, "role"),
            ) else {
                return false;
            };
            status == 200
                && member.get("userId").and_then(Value::as_str) == Some(user)
                && member.get("role").and_then(Value::as_str) == Some(requested)
                && member.get("name").and_then(Value::as_str).is_some()
                && member.get("email").and_then(Value::as_str).is_some()
                && nonempty_text(member.get("joinedAt")).is_some()
        }
        "team_remove" => {
            status == 200
                && argument_text(arguments, "user_id")
                    .is_some_and(|id| reply.get("removed").and_then(Value::as_str) == Some(id))
        }
        _ => false,
    }
}

/// One sent argument, as the nonempty string the team argument shape
/// already required.
fn argument_text<'a>(arguments: &'a Map<String, Value>, key: &str) -> Option<&'a str> {
    arguments.get(key).and_then(Value::as_str)
}

/// The stored membership role, when the reply carries the schema's enum.
fn membership_role(value: &Value) -> Option<&str> {
    value
        .get("role")
        .and_then(Value::as_str)
        .filter(|role| matches!(*role, "owner" | "member"))
}

/// The tenant normalizes an invite address to trimmed lowercase
/// (`createInviteRequestSchema`), so the receipt carries that canonical
/// spelling; compare the sent address under the same normalization, without
/// allocating.
fn normalized_email_matches(sent: &str, received: &str) -> bool {
    let received = trim_tenant_text(received);
    !received.is_empty() && lowercase_chars(trim_tenant_text(sent)).eq(lowercase_chars(received))
}

fn lowercase_chars(text: &str) -> impl Iterator<Item = char> + '_ {
    text.chars().flat_map(char::to_lowercase)
}

/// Argument keys a platform team verb may carry. Other verbs keep their
/// existing grammar. An unknown key, a missing key, or a role other than
/// `owner`/`member` is refused before a credential is loaded. `role` here
/// is the requested target role, never caller authority.
pub(super) fn team_argument_shape(verb: &str, arguments: &Map<String, Value>) -> Result<()> {
    let required: &[&str] = match verb {
        "team_list" | "team_invites" => &[],
        "team_invite" => &["email", "role"],
        "team_revoke_invite" => &["invite_id"],
        "team_set_role" => &["user_id", "role"],
        "team_remove" => &["user_id"],
        _ => return Ok(()),
    };
    let optional: &[&str] = match verb {
        "team_invite" => &["project_grants"],
        _ => &[],
    };
    if let Some(key) = arguments
        .keys()
        .find(|key| !required.contains(&key.as_str()) && !optional.contains(&key.as_str()))
    {
        return Err(reject(format!(
            "team {verb} argument '{key}' is not allowed - never sent"
        )));
    }
    for key in required {
        let Some(value) = arguments.get(*key) else {
            return Err(reject(format!("team {verb} requires {key} - never sent")));
        };
        let Some(text) = value
            .as_str()
            .filter(|text| !text.is_empty() && !text.chars().any(|c| c.is_control()))
        else {
            return Err(reject(format!(
                "team {verb} {key} must be a nonempty string - never sent"
            )));
        };
        if *key == "role" && text != "owner" && text != "member" {
            return Err(reject("team role must be owner or member - never sent"));
        }
    }
    if verb == "team_invite" {
        if let Some(grants_value) = arguments.get("project_grants") {
            validate_project_grants(grants_value)?;
        }
    }
    Ok(())
}

fn is_valid_project_slug(slug: &str) -> bool {
    let bytes = slug.as_bytes();
    !bytes.is_empty()
        && bytes.len() <= 64
        && (bytes[0].is_ascii_lowercase() || bytes[0].is_ascii_digit())
        && bytes[1..]
            .iter()
            .all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit() || *byte == b'-')
}

fn validate_project_grants(value: &Value) -> Result<()> {
    let Some(items) = value.as_array() else {
        return Err(reject(
            "team team_invite project_grants must be an array - never sent",
        ));
    };
    if items.is_empty() || items.len() > 50 {
        return Err(reject(
            "team team_invite project_grants must contain 1..=50 entries - never sent",
        ));
    }
    let mut seen = HashSet::with_capacity(items.len());
    for entry in items {
        let Some(obj) = entry.as_object() else {
            return Err(reject(
                "team team_invite project_grants entry must be an object - never sent",
            ));
        };
        if obj.len() != 2 || !obj.contains_key("project") || !obj.contains_key("role") {
            return Err(reject(
                "team team_invite project_grants entry must contain only project and role - never sent",
            ));
        }
        let Some(project) = obj.get("project").and_then(Value::as_str) else {
            return Err(reject(
                "team team_invite project_grants project must be a string - never sent",
            ));
        };
        if project.chars().any(|c| c.is_control()) || !is_valid_project_slug(project) {
            return Err(reject(
                "team team_invite project_grants project must be a valid project slug - never sent",
            ));
        }
        if !seen.insert(project) {
            return Err(reject(
                "team team_invite project_grants must not repeat a project - never sent",
            ));
        }
        let Some(role) = obj.get("role").and_then(Value::as_str) else {
            return Err(reject(
                "team team_invite project_grants role must be a string - never sent",
            ));
        };
        if !matches!(role, "owner" | "member" | "viewer") {
            return Err(reject(
                "team team_invite project_grants role must be owner, member, or viewer - never sent",
            ));
        }
    }
    Ok(())
}
