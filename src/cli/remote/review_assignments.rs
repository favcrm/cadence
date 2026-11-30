//! Hosted assigned review dispatch and retry share an exact PR selector.

use super::{Error, Result};
use cadence_agent::delivery::hosted_gate::{valid_project_key, valid_repo};
use cadence_agent::remote_cli::RemoteAnswer;
use serde_json::{json, Map, Value};

const SELECTOR_KEYS: [&str; 5] = ["project", "issue", "repo", "pr", "head"];
const MAX_SAFE_INTEGER: u64 = 9_007_199_254_740_991;

pub(super) fn selector(
    issue: &str,
    project: &str,
    repo: Option<&str>,
    pr: u64,
    head: &str,
) -> Result<Map<String, Value>> {
    if !valid_project_key(project) || project.ends_with('-') {
        return Err(Error::rejected(
            "--project must be a lowercase project key without leading or trailing hyphens — nothing was sent",
        ));
    }
    if pr == 0 {
        return Err(Error::rejected("--pr must be positive — nothing was sent"));
    }
    if head.len() != 40
        || !head
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
    {
        return Err(Error::rejected(
            "--head must be a full 40-character lowercase hex SHA — nothing was sent",
        ));
    }
    let origin;
    let repo = match repo {
        Some(repo) => repo,
        None => {
            origin = cadence_ops::audit::origin_slug(&std::env::current_dir()?).ok_or_else(|| {
                Error::rejected(
                    "no github.com origin remote in the cwd — pass --repo owner/name; nothing was sent",
                )
            })?;
            &origin
        }
    };
    if !valid_repo(repo) {
        return Err(Error::rejected(
            "--repo must be owner/name — nothing was sent",
        ));
    }
    Ok(Map::from_iter([
        ("project".into(), json!(project)),
        ("issue".into(), json!(issue)),
        ("repo".into(), json!(repo)),
        ("pr".into(), json!(pr)),
        ("head".into(), json!(head)),
    ]))
}

pub(super) fn retry_args(
    issue: &str,
    project: &str,
    repo: &str,
    pr: u64,
    head: &str,
    assignment_id: &str,
    generation: u64,
) -> Result<Map<String, Value>> {
    if issue.len() > 64 || !cadence_core::issue::valid_id(issue) {
        return Err(Error::rejected(
            "invalid issue id — expected <PREFIX>-<n> like CAD-16; nothing was sent",
        ));
    }
    if assignment_id.trim().is_empty() || assignment_id.len() > 200 {
        return Err(Error::rejected(
            "--assignment-id must be nonblank and at most 200 bytes — nothing was sent",
        ));
    }
    if !(1..=MAX_SAFE_INTEGER).contains(&generation) {
        return Err(Error::rejected(
            "--generation must be a positive safe integer — nothing was sent",
        ));
    }
    if pr > MAX_SAFE_INTEGER {
        return Err(Error::rejected(
            "--pr exceeds the hosted integer range — nothing was sent",
        ));
    }
    let mut args = selector(issue, project, Some(repo), pr, head)?;
    args.insert("action".into(), json!("retry"));
    args.insert("assignment_id".into(), json!(assignment_id));
    args.insert("generation".into(), json!(generation));
    Ok(args)
}

pub(super) fn retry(
    args: Map<String, Value>,
    mut call: impl FnMut(&str, Map<String, Value>) -> Result<RemoteAnswer>,
) -> Result<RemoteAnswer> {
    let read_args = SELECTOR_KEYS
        .into_iter()
        .map(|key| (key.into(), args[key].clone()))
        .collect();
    let inspection = match call("review_assignments", read_args)? {
        conflict @ RemoteAnswer::Conflict(_) => return Ok(conflict),
        RemoteAnswer::Ok(body) => body,
    };
    let Some(inspected_scope) = inspection
        .as_object()
        .filter(|_| receipt_matches_scope(&inspection, &args))
    else {
        return Err(Error::rejected(
            "hosted review assignment preflight returned an unsupported or mismatched receipt — nothing was retried",
        ));
    };
    let Some(previous) = attempts(&inspection).find(|row| {
        row["assignment_id"] == args["assignment_id"] && row["generation"] == args["generation"]
    }) else {
        return Err(Error::rejected(
            "the assignment id and generation were not on this exact PR head — nothing was retried",
        ));
    };
    let generation = args["generation"].as_u64().expect("validated generation");
    let Some(slot) = previous["name"].as_str().filter(|name| !name.is_empty()) else {
        return Err(Error::rejected(
            "preflight did not name the assignment's slot — nothing was retried",
        ));
    };

    // The tenant still fences the current generation and dispatch state.
    let reply = call("review_assignments_write", args)?;
    if let RemoteAnswer::Ok(body) = &reply {
        let replacement = receipt_matches_scope(body, inspected_scope)
            && attempts(body).any(|next| {
                next["name"] == slot
                    && next["assignment_id"] != previous["assignment_id"]
                    && next["assignment_id"]
                        .as_str()
                        .is_some_and(|id| !id.is_empty())
                    && next["generation"].as_u64().is_some_and(|n| n > generation)
                    && next["state"].is_string()
            });
        if !replacement {
            return Err(Error::unknown(
                "hosted review retry returned no correlated replacement attempt — outcome is unknown; inspect the assignments before retrying",
            ));
        }
    }
    Ok(reply)
}

fn attempts(body: &Value) -> impl Iterator<Item = &Value> {
    body["assignments"].as_array().into_iter().flatten()
}

fn receipt_matches_scope(body: &Value, selector: &Map<String, Value>) -> bool {
    body["protocol"] == "review-assignments.v1"
        && body["state"] == "ok"
        && SELECTOR_KEYS.into_iter().all(|key| {
            if key == "repo" {
                // The tenant returns GitHub repository names lowercased.
                body[key]
                    .as_str()
                    .zip(selector[key].as_str())
                    .is_some_and(|(actual, expected)| actual.eq_ignore_ascii_case(expected))
            } else {
                body[key] == selector[key]
            }
        })
}

#[cfg(test)]
mod tests {
    use super::*;
    use clap::Parser;

    const HEAD: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";

    fn command_args(issue: &str, generation: &str) -> Result<(&'static str, Map<String, Value>)> {
        let cli = crate::cli::Cli::try_parse_from([
            "cadence",
            "issue",
            "retry-review",
            issue,
            "--project",
            "app",
            "--repo",
            "Org/App",
            "--pr",
            "7",
            "--head",
            HEAD,
            "--assignment-id",
            "rva_fixture",
            "--generation",
            generation,
        ])
        .unwrap();
        super::super::verb_for(&cli.command, None)
    }

    #[test]
    fn review_retry_only_writes_after_a_matching_versioned_read() {
        let (verb, args) = command_args("APP-1", "1").unwrap();
        assert_eq!(verb, "review_assignments_write");
        assert!(command_args("APP-0", "1").is_err());
        assert!(command_args("APP-1", "0").is_err());
        assert!(command_args("APP-1", "9007199254740992").is_err());

        // AOS-744's shared review-assignments.v1 selector and receipt.
        let read = json!({"project":"app", "issue":"APP-1", "repo":"Org/App", "pr":7, "head":HEAD});
        let write = json!({"project":"app", "issue":"APP-1", "repo":"Org/App", "pr":7, "head":HEAD,
            "action":"retry", "assignment_id":"rva_fixture", "generation":1});
        let probe = json!({"protocol":"review-assignments.v1", "state":"ok", "project":"app",
            "issue":"APP-1", "repo":"org/app", "pr":7, "head":HEAD,
            "assignments":[{"assignment_id":"rva_fixture", "generation":1, "name":"standards",
                "state":"dispatch_refused"}]});
        let mut dispatched = probe.clone();
        dispatched["assignments"][0]["state"] = json!("revoked");
        dispatched["assignments"]
            .as_array_mut()
            .unwrap()
            .push(json!({
                "assignment_id":"rva_next", "generation":2, "name":"standards",
                "run_id":"123", "state":"running"
            }));
        let mut expected = [
            ("review_assignments", read, probe.clone()),
            ("review_assignments_write", write, dispatched.clone()),
        ]
        .into_iter();
        let reply = retry(args.clone(), |verb, args| {
            let (expected_verb, expected_args, reply) = expected.next().expect("unexpected call");
            assert_eq!(verb, expected_verb);
            assert_eq!(Value::Object(args), expected_args);
            Ok(RemoteAnswer::Ok(reply))
        })
        .unwrap();
        assert!(expected.next().is_none());
        assert!(matches!(reply, RemoteAnswer::Ok(body) if body == dispatched));

        for (key, value) in [
            ("protocol", json!("review-assignments.v0")),
            ("state", json!("refused")),
            ("project", json!("other")),
            ("issue", json!("APP-2")),
            ("repo", json!("other/app")),
            ("pr", json!(8)),
            ("head", json!("bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb")),
        ] {
            let mut foreign = probe.clone();
            foreign[key] = value;
            let result = retry(args.clone(), |verb, _| {
                assert_eq!(verb, "review_assignments", "{key} must fence the retry");
                Ok(RemoteAnswer::Ok(foreign.clone()))
            });
            assert!(result.is_err(), "{key} must fence the retry");
        }

        let mut wrong_slot = dispatched.clone();
        wrong_slot["assignments"][1]["name"] = json!("spec");
        for unusable in [json!({}), probe.clone(), wrong_slot] {
            let mut writes = 0;
            let result = retry(args.clone(), |verb, _| {
                if verb == "review_assignments" {
                    Ok(RemoteAnswer::Ok(probe.clone()))
                } else {
                    writes += 1;
                    Ok(RemoteAnswer::Ok(unusable.clone()))
                }
            });
            assert_eq!(result.unwrap_err().kind(), "unknown");
            assert_eq!(writes, 1, "an unusable receipt must not replay the write");
        }
    }
}
