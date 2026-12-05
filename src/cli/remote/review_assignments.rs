//! Hosted assigned reviews use a shared exact-head selector and versioned receipt.

use super::{Error, Result};
use cadence_agent::delivery::hosted_gate::{valid_project_key, valid_repo};
use cadence_agent::issue::cli::{ReviewAssignmentAttempt, ReviewAssignmentTarget};
use cadence_agent::remote_cli::RemoteAnswer;
use serde_json::{json, Map, Value};

const SELECTOR_KEYS: [&str; 5] = ["project", "issue", "repo", "pr", "head"];
const MAX_SAFE_INTEGER: u64 = 9_007_199_254_740_991;

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Change {
    Cancel,
    Retry,
}

impl Change {
    fn action(self) -> &'static str {
        match self {
            Self::Cancel => "cancel",
            Self::Retry => "retry",
        }
    }
}

pub(super) fn selector(
    issue: &str,
    project: &str,
    repo: Option<&str>,
    pr: u64,
    head: &str,
) -> Result<Map<String, Value>> {
    if issue.len() > 64 || !cadence_core::issue::valid_id(issue) {
        return Err(Error::rejected(
            "invalid issue id — expected <PREFIX>-<n> like CAD-16; nothing was sent",
        ));
    }
    if !valid_project_key(project) || project.ends_with('-') {
        return Err(Error::rejected(
            "--project must be a lowercase project key without leading or trailing hyphens — nothing was sent",
        ));
    }
    if pr == 0 {
        return Err(Error::rejected("--pr must be positive — nothing was sent"));
    }
    if pr > MAX_SAFE_INTEGER {
        return Err(Error::rejected(
            "--pr exceeds the hosted integer range — nothing was sent",
        ));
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

pub(super) fn target_args(target: &ReviewAssignmentTarget) -> Result<Map<String, Value>> {
    selector(
        &target.id,
        &target.project,
        Some(&target.repo),
        target.pr,
        &target.head,
    )
}

pub(super) fn attempt_args(
    attempt: &ReviewAssignmentAttempt,
    change: Change,
) -> Result<Map<String, Value>> {
    if attempt.assignment_id.trim().is_empty() || attempt.assignment_id.len() > 200 {
        return Err(Error::rejected(
            "--assignment-id must be nonblank and at most 200 bytes — nothing was sent",
        ));
    }
    if !(1..=MAX_SAFE_INTEGER).contains(&attempt.generation) {
        return Err(Error::rejected(
            "--generation must be a positive safe integer — nothing was sent",
        ));
    }
    let mut args = target_args(&attempt.target)?;
    args.insert("action".into(), json!(change.action()));
    args.insert("assignment_id".into(), json!(attempt.assignment_id));
    args.insert("generation".into(), json!(attempt.generation));
    Ok(args)
}

pub(super) fn inspect(
    scope: &Map<String, Value>,
    mut call: impl FnMut(&str, Map<String, Value>) -> Result<RemoteAnswer>,
) -> Result<RemoteAnswer> {
    let read_args = SELECTOR_KEYS
        .into_iter()
        .map(|key| (key.into(), scope[key].clone()))
        .collect();
    let reply = call("review_assignments", read_args)?;
    if let RemoteAnswer::Ok(body) = &reply {
        if !receipt_matches_scope(body, scope) {
            return Err(Error::rejected(
                "hosted review assignment read returned an unsupported or mismatched receipt — nothing was written",
            ));
        }
    }
    Ok(reply)
}

pub(super) fn change(
    change: Change,
    args: Map<String, Value>,
    mut call: impl FnMut(&str, Map<String, Value>) -> Result<RemoteAnswer>,
) -> Result<RemoteAnswer> {
    let inspection = match inspect(&args, &mut call)? {
        conflict @ RemoteAnswer::Conflict(_) => return Ok(conflict),
        RemoteAnswer::Ok(body) => body,
    };
    let Some(previous) = attempts(&inspection).find(|row| {
        row["assignment_id"] == args["assignment_id"] && row["generation"] == args["generation"]
    }) else {
        return Err(Error::rejected(
            "the assignment id and generation were not on this exact PR head — nothing was written",
        ));
    };
    let Some(slot) = previous["name"].as_str().filter(|name| !name.is_empty()) else {
        return Err(Error::rejected(
            "preflight did not name the assignment's slot — nothing was written",
        ));
    };
    if change == Change::Cancel && previous["state"] == "revoked" {
        return Ok(RemoteAnswer::Ok(inspection));
    }
    let scope = inspection
        .as_object()
        .expect("validated assignment receipt");
    let generation = previous["generation"]
        .as_u64()
        .expect("validated generation");

    // The tenant still fences the current generation and checks state at write time.
    let reply = call("review_assignments_write", args)?;
    if let RemoteAnswer::Ok(body) = &reply {
        let confirmed = receipt_matches_scope(body, scope)
            && attempts(body).any(|next| {
                next["name"] == slot
                    && match change {
                        Change::Cancel => {
                            next["assignment_id"] == previous["assignment_id"]
                                && next["generation"].as_u64() == Some(generation)
                                && next["state"] == "revoked"
                        }
                        Change::Retry => {
                            next["assignment_id"] != previous["assignment_id"]
                                && next["assignment_id"]
                                    .as_str()
                                    .is_some_and(|id| !id.is_empty())
                                && next["generation"].as_u64().is_some_and(|n| n > generation)
                                && next["state"].is_string()
                        }
                    }
            });
        if !confirmed {
            return Err(Error::unknown(format!(
                "hosted review {} was not confirmed — outcome is unknown; run `cadence issue review-assignments` on the same head before repeating the command",
                change.action()
            )));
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
        && body["assignments"].is_array()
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

    fn command(command: &str, issue: &str, generation: &str) -> crate::cli::Cli {
        let mut args = vec![
            "cadence",
            "issue",
            command,
            issue,
            "--project",
            "app",
            "--repo",
            "Org/App",
            "--pr",
            "7",
            "--head",
            HEAD,
        ];
        if command != "review-assignments" {
            args.extend(["--assignment-id", "rva_fixture", "--generation", generation]);
        }
        crate::cli::Cli::try_parse_from(args).unwrap()
    }

    fn command_args(
        name: &str,
        issue: &str,
        generation: &str,
    ) -> Result<(&'static str, Map<String, Value>)> {
        super::super::verb_for(&command(name, issue, generation).command, None)
    }

    #[test]
    fn review_retry_only_writes_after_a_matching_versioned_read() {
        let (verb, args) = command_args("retry-review", "APP-1", "1").unwrap();
        assert_eq!(verb, "review_assignments_write");
        assert!(command_args("retry-review", "APP-0", "1").is_err());
        assert!(command_args("retry-review", "APP-1", "0").is_err());
        assert!(command_args("retry-review", "APP-1", "9007199254740992").is_err());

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
        let reply = change(Change::Retry, args.clone(), |verb, args| {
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
            let result = change(Change::Retry, args.clone(), |verb, _| {
                assert_eq!(verb, "review_assignments", "{key} must fence the retry");
                Ok(RemoteAnswer::Ok(foreign.clone()))
            });
            assert!(result.is_err(), "{key} must fence the retry");
        }

        let mut wrong_slot = dispatched.clone();
        wrong_slot["assignments"][1]["name"] = json!("spec");
        for unusable in [json!({}), probe.clone(), wrong_slot] {
            let mut writes = 0;
            let result = change(Change::Retry, args.clone(), |verb, _| {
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

    #[test]
    fn review_cancel_confirms_only_the_exact_revoked_attempt() {
        let (verb, args) = command_args("cancel-review", "APP-1", "1").unwrap();
        assert_eq!(verb, "review_assignments_write");
        let (read_verb, read_args) = command_args("review-assignments", "APP-1", "").unwrap();
        assert_eq!(read_verb, "review_assignments");
        let write = json!({"project":"app", "issue":"APP-1", "repo":"Org/App", "pr":7,
            "head":HEAD, "action":"cancel", "assignment_id":"rva_fixture", "generation":1});
        let running = json!({"protocol":"review-assignments.v1", "state":"ok", "project":"app",
            "issue":"APP-1", "repo":"org/app", "pr":7, "head":HEAD,
            "assignments":[{"assignment_id":"rva_fixture", "generation":1, "name":"standards",
                "state":"running", "run_id":"123"}]});
        let mut revoked = running.clone();
        revoked["assignments"][0]["state"] = json!("revoked");
        let mut wrong_attempt = revoked.clone();
        wrong_attempt["assignments"][0]["generation"] = json!(2);
        let mut foreign = revoked.clone();
        foreign["head"] = json!("bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb");

        for (receipt, confirmed) in [
            (revoked.clone(), true),
            (running.clone(), false),
            (wrong_attempt, false),
            (foreign, false),
        ] {
            let mut calls = [
                (
                    "review_assignments",
                    Value::Object(read_args.clone()),
                    running.clone(),
                ),
                ("review_assignments_write", write.clone(), receipt.clone()),
            ]
            .into_iter();
            let answer = change(Change::Cancel, args.clone(), |verb, args| {
                let (expected_verb, expected_args, reply) = calls.next().expect("unexpected call");
                assert_eq!(verb, expected_verb);
                assert_eq!(Value::Object(args), expected_args);
                Ok(RemoteAnswer::Ok(reply))
            });
            assert!(calls.next().is_none());
            if confirmed {
                assert!(matches!(answer.unwrap(), RemoteAnswer::Ok(body) if body == receipt));
            } else {
                assert_eq!(answer.unwrap_err().kind(), "unknown");
            }
        }
        let answer = change(Change::Cancel, args.clone(), |verb, _| {
            assert_eq!(
                verb, "review_assignments",
                "already revoked: no second write"
            );
            Ok(RemoteAnswer::Ok(revoked.clone()))
        });
        assert!(matches!(answer.unwrap(), RemoteAnswer::Ok(body) if body == revoked));

        let mut missing = running.clone();
        missing["assignments"] = json!([]);
        let error = change(Change::Cancel, args, |verb, _| {
            assert_eq!(
                verb, "review_assignments",
                "a missing generation must not write"
            );
            Ok(RemoteAnswer::Ok(missing.clone()))
        })
        .unwrap_err();
        assert!(error.to_string().contains("id and generation"));
    }

    #[test]
    fn review_assignment_read_refuses_legacy_or_mismatched_receipts() {
        let (_, args) = command_args("review-assignments", "APP-1", "").unwrap();
        let mut receipt = json!({"protocol":"review-assignments.v1", "state":"ok", "project":"app",
            "issue":"APP-1", "repo":"org/app", "pr":7, "head":HEAD, "assignments":[]});
        let result = inspect(&args, |verb, sent| {
            assert_eq!(verb, "review_assignments");
            assert_eq!(sent, args);
            Ok(RemoteAnswer::Ok(receipt.clone()))
        });
        assert!(matches!(result.unwrap(), RemoteAnswer::Ok(body) if body == receipt));
        receipt["protocol"] = json!("review-assignments.v0");
        let error = inspect(&args, |verb, _| {
            assert_eq!(verb, "review_assignments");
            Ok(RemoteAnswer::Ok(receipt.clone()))
        })
        .unwrap_err();
        assert!(error.to_string().contains("unsupported or mismatched"));
    }

    #[test]
    fn review_recovery_has_no_local_tracker_fallback() {
        let state = tempfile::tempdir().unwrap();
        for name in ["review-assignments", "cancel-review", "retry-review"] {
            let crate::cli::Commands::Issue { action } = command(name, "APP-1", "1").command else {
                panic!("expected an issue command");
            };
            let error = cadence_agent::issue::cli::run(&action, state.path()).unwrap_err();
            assert!(error.to_string().contains("needs a hosted org"));
        }
        assert!(state.path().read_dir().unwrap().next().is_none());
    }
}
