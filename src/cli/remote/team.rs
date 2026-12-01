//! Hosted workspace roster requests.

use serde_json::{json, Map};

use super::Built;
use crate::cli::commands::TeamAction;

pub(super) fn build(action: &TeamAction) -> Built {
    let mut args = Map::new();
    let verb = match action {
        TeamAction::List => "team_list",
        TeamAction::Invites => "team_invites",
        TeamAction::Invite { email, role } => {
            args.insert("email".into(), json!(email));
            args.insert("role".into(), json!(role.as_str()));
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
    (verb, args)
}
