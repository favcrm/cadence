//! Hosted `delivery` verbs: request building only.

use std::io::Read;

use cadence_agent::delivery::hosted_gate::valid_project_key;
use cadence_agent::{Error, Result};
use serde_json::{json, Map, Value};

use super::{unavailable, Built, Ctx, DeliveryAction};

pub(super) fn build(action: &DeliveryAction, ctx: &Ctx<'_>) -> Result<Built> {
    let mut args = Map::new();
    let verb = match action {
        DeliveryAction::Policy {
            project,
            file,
            apply,
            expected_revision,
            preview_digest,
        } => {
            if !valid_project_key(project) {
                return Err(Error::rejected(
                    "project must be a lowercase project key without a leading hyphen — nothing was sent",
                ));
            }
            args.insert("project".into(), json!(project));
            if let Some(path) = file {
                let input = std::fs::File::open(path).map_err(|e| {
                    Error::rejected(format!(
                        "delivery policy --file {}: cannot read it locally: {e}; nothing was sent",
                        path.display()
                    ))
                })?;
                let mut bytes = Vec::new();
                input
                    .take(64 * 1024 + 1)
                    .read_to_end(&mut bytes)
                    .map_err(|e| {
                        Error::rejected(format!(
                            "delivery policy --file: cannot read it locally: {e}; nothing was sent"
                        ))
                    })?;
                if bytes.len() > 64 * 1024 {
                    return Err(Error::rejected(
                        "delivery policy --file exceeds 64 KiB — nothing was sent",
                    ));
                }
                let proposal: Value = serde_json::from_slice(&bytes).map_err(|e| {
                    Error::rejected(format!(
                        "delivery policy --file must be valid JSON: {e}; nothing was sent"
                    ))
                })?;
                let proposal = proposal.as_object().ok_or_else(|| {
                    Error::rejected(
                        "delivery policy --file must contain a JSON object — nothing was sent",
                    )
                })?;
                if *apply {
                    if proposal.contains_key("assigned_reviews") && preview_digest.is_none() {
                        return Err(Error::rejected("delivery policy assigned_reviews requires --preview-digest — nothing was sent"));
                    }
                    if proposal.contains_key("review_workflow") && preview_digest.is_none() {
                        return Err(Error::rejected("delivery policy review_workflow requires --preview-digest — nothing was sent"));
                    }
                    args.extend(proposal.clone());
                    args.insert("project".into(), json!(project));
                    args.insert("expected_revision".into(), json!(expected_revision));
                    if let Some(digest) = preview_digest {
                        args.insert("preview_digest".into(), json!(digest));
                    } else {
                        args.remove("preview_digest");
                    }
                    "delivery_policy_set"
                } else {
                    args.insert("proposal".into(), Value::Object(proposal.clone()));
                    "delivery_policy"
                }
            } else {
                "delivery_policy"
            }
        }
        DeliveryAction::Ship {
            issue,
            target,
            r#override,
            reason,
        } => {
            args.insert("version".into(), json!("hosted-cadence-review-workflow.v1"));
            args.insert("issue".into(), json!(issue));
            args.insert("target".into(), json!(target));
            if *r#override {
                args.insert("override".into(), json!(true));
            }
            if let Some(reason) = reason {
                args.insert("reason".into(), json!(reason));
            }
            "delivery_ship"
        }
        _ => return Err(unavailable(ctx.command_path)),
    };
    Ok((verb, args))
}
