//! Hosted workspace roster requests.

use std::collections::HashSet;

use serde_json::{json, Map, Value};

use super::{Built, Error, Result};
use crate::cli::commands::TeamAction;

const MAX_PROJECT_GRANTS: usize = 50;
const MAX_PROJECT_SLUG_LEN: usize = 64;

fn is_valid_project_slug(slug: &str) -> bool {
    let bytes = slug.as_bytes();
    !bytes.is_empty()
        && bytes.len() <= MAX_PROJECT_SLUG_LEN
        && (bytes[0].is_ascii_lowercase() || bytes[0].is_ascii_digit())
        && bytes[1..]
            .iter()
            .all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit() || *byte == b'-')
}

fn parse_project_grants(specs: &[String]) -> Result<Vec<Value>> {
    if specs.len() > MAX_PROJECT_GRANTS {
        return Err(Error::rejected(format!(
            "remote `team invite` accepts at most {MAX_PROJECT_GRANTS} --project grants"
        )));
    }
    let mut seen = HashSet::with_capacity(specs.len());
    let mut grants = Vec::with_capacity(specs.len());
    for raw in specs {
        let (project_raw, role) = match raw.split_once(':') {
            Some((key, role)) => (key.trim(), role.trim()),
            None => (raw.trim(), "member"),
        };
        if !is_valid_project_slug(project_raw) {
            return Err(Error::rejected(format!(
                "invalid --project key '{raw}' — expected 1..=64 lowercase alphanumeric/hyphen characters"
            )));
        }
        if !matches!(role, "owner" | "member" | "viewer") {
            return Err(Error::rejected(format!(
                "invalid --project role '{role}' for '{project_raw}' — expected owner, member, or viewer"
            )));
        }
        if !seen.insert(project_raw.to_string()) {
            return Err(Error::rejected(format!(
                "duplicate --project key '{project_raw}'"
            )));
        }
        grants.push(json!({ "project": project_raw, "role": role }));
    }
    Ok(grants)
}

pub(super) fn build(action: &TeamAction) -> Result<Built> {
    let mut args = Map::new();
    let verb = match action {
        TeamAction::List => "team_list",
        TeamAction::Invites => "team_invites",
        TeamAction::Invite {
            email,
            role,
            project,
        } => {
            args.insert("email".into(), json!(email));
            args.insert("role".into(), json!(role.as_str()));
            let grants = parse_project_grants(project)?;
            if !grants.is_empty() {
                args.insert("project_grants".into(), Value::Array(grants));
            }
            "team_invite"
        }
        TeamAction::RevokeInvite { invite_id } => {
            args.insert("invite_id".into(), json!(invite_id));
            "team_revoke_invite"
        }
        TeamAction::SetRole { user_id, role } => {
            args.insert("user_id".into(), json!(user_id));
            args.insert("role".into(), json!(role.as_str()));
            "team_set_role"
        }
        TeamAction::Remove { user_id } => {
            args.insert("user_id".into(), json!(user_id));
            "team_remove"
        }
    };
    Ok((verb, args))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cli::commands::TeamRole;

    #[test]
    fn team_invite_omits_project_grants_when_empty() {
        let (verb, args) = build(&TeamAction::Invite {
            email: "dev@example.test".into(),
            role: TeamRole::Member,
            project: vec![],
        })
        .unwrap();
        assert_eq!(verb, "team_invite");
        assert!(!args.contains_key("project_grants"));
    }

    #[test]
    fn team_invite_parses_project_grants_with_default_and_explicit_roles() {
        let (verb, args) = build(&TeamAction::Invite {
            email: "dev@example.test".into(),
            role: TeamRole::Owner,
            project: vec![
                "alpha".into(),
                "docs:viewer".into(),
                "ops-core:owner".into(),
            ],
        })
        .unwrap();
        assert_eq!(verb, "team_invite");
        assert_eq!(
            args.get("project_grants"),
            Some(&json!([
                {"project": "alpha", "role": "member"},
                {"project": "docs", "role": "viewer"},
                {"project": "ops-core", "role": "owner"}
            ]))
        );
    }

    #[test]
    fn team_invite_rejects_invalid_or_duplicate_project_grants() {
        for bad in [
            vec!["alpha:admin".into()],
            vec!["BadSlug".into()],
            vec!["alpha".into(), "alpha:viewer".into()],
            vec![":owner".into()],
        ] {
            let err = build(&TeamAction::Invite {
                email: "dev@example.test".into(),
                role: TeamRole::Member,
                project: bad.clone(),
            })
            .unwrap_err();
            assert_eq!(err.kind(), "rejected", "{bad:?}: {err}");
        }
    }
}
