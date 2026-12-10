//! Hosted merge-gate, audit, delivery, and managed-caller refusal dispatch.

#![forbid(unsafe_code)]
#![cfg_attr(not(test), deny(clippy::wildcard_imports, clippy::unwrap_used))]

use std::env;
use std::fs;
use std::io::{self, BufRead, Write};
use std::time::{Duration, Instant};

use cadence_agent::delivery::hosted_gate::{self, GateBinding};
use cadence_agent::issue::cli::{IssueAction, ProjectAction};
use cadence_agent::remote_cli::{saved_capabilities, RemoteTarget};
use cadence_agent::{Error, Result};
use cadence_ops::audit as core_audit;
use serde_json::Value;

use super::scope_hint;
use crate::cli::audit::{
    full_head, identity_pairs, reviewer_subjects, AuditAction, IdentitiesAction, ReviewersAction,
};
use crate::cli::delivery::DeliveryAction;
use crate::cli::{print_json, Commands};

/// The explicit project a hosted gate call is scoped to. CAD-2001: the review
/// evidence is project-scoped, so a missing project is an error — it is never
/// inferred from `--repo` or the cwd checkout's origin, and no repo's first
/// project is ever selected.
fn project_arg(project: &Option<String>) -> Result<&str> {
    project.as_deref().ok_or_else(|| {
        Error::rejected(
            "a hosted `audit` call needs an explicit --project <key>: the review evidence is \
             project-scoped, and the project is never inferred from the repo or the cwd. \
             Nothing was sent",
        )
    })
}

/// The explicit issue a hosted approval is about. An approval is unique per
/// issue in its project, so an approval recorded for another ticket can never
/// answer this one.
fn issue_arg(issue: &Option<String>) -> Result<&str> {
    issue.as_deref().ok_or_else(|| {
        Error::rejected(
            "a hosted `audit approval|approve` needs an explicit --issue <ID>: the approval is \
             that issue's, and one recorded for another ticket never answers it. Nothing was \
             sent",
        )
    })
}

/// The exact `{project, repo, issue, pr, head}` binding every project-scoped
/// gate call carries. Each part is validated before a request exists.
fn binding(
    project: &Option<String>,
    repo: &str,
    issue: &str,
    pr: u64,
    head: &str,
) -> Result<GateBinding> {
    GateBinding::new(project_arg(project)?, repo, issue, pr, head)
}

/// CAD-1946: the merge gate's commands against a hosted org — the reads
/// `scripts/enqueue-reviewed` makes and the operator's merge approval.
/// `None` for every other command. Output and exit codes match the local
/// commands; the checks live in [`cadence_agent::delivery::hosted_gate`].
///
/// CAD-2001: every read and the approval are project-scoped. `--project` and
/// `--issue` are required here (a hosted call without them refuses rather
/// than guessing), and the tenant serves the project-scoped verbs. An older
/// tenant refuses those names, which
/// [`cadence_agent::remote_cli::PROJECT_SCOPED_GATE_VERBS`] reports as the
/// release-order problem it is — never as "no evidence".
pub(super) fn merge_gate(
    target: &RemoteTarget,
    command: &Commands,
    wake_timeout: u64,
) -> Result<Option<i32>> {
    let repo_or_origin = |repo: &Option<String>| -> Result<String> {
        match repo {
            Some(r) => Ok(r.clone()),
            None => core_audit::origin_slug(&env::current_dir()?).ok_or_else(|| {
                Error::rejected("no github.com origin remote in the cwd — pass --repo owner/name")
            }),
        }
    };
    let printed = |(doc, code): (Value, i32)| {
        print_json(&doc);
        Some(code)
    };
    Ok(match command {
        Commands::Delivery {
            action: DeliveryAction::Requirements {
                issue, pr, head, ..
            },
        } => printed((
            hosted_gate::requirements(target, wake_timeout, issue, pr, head)?,
            0,
        )),
        Commands::Delivery {
            action:
                DeliveryAction::Check {
                    project,
                    issue,
                    repo,
                    pr,
                    head,
                    browser_qa,
                },
        } => {
            let repo = repo_or_origin(repo)?;
            let head = head.as_deref().map(full_head).transpose()?;
            printed(hosted_gate::delivery_check(
                target,
                wake_timeout,
                project.as_deref(),
                issue.as_deref().map(str::trim),
                &repo,
                *pr,
                head.as_deref(),
                *browser_qa,
            )?)
        }
        Commands::Delivery {
            action:
                DeliveryAction::Enqueue {
                    project,
                    issue,
                    repo,
                    pr,
                    head,
                    browser_qa,
                    approve,
                },
        } => {
            refuse_managed(target, "delivery enqueue")?;
            let repo = repo_or_origin(repo)?;
            let head = full_head(head)?;
            let receipt = hosted_gate::delivery_enqueue(
                target,
                wake_timeout,
                project.as_deref(),
                issue.as_deref().map(str::trim),
                &repo,
                *pr,
                &head,
                *browser_qa,
                approve.as_deref(),
            )
            .map_err(|error| {
                scope_hint(
                    error,
                    &saved_capabilities(target),
                    "audit.approve",
                    "cadence login --audit-approve",
                )
            })?;
            printed((receipt, 0))
        }
        Commands::Audit {
            action:
                Some(AuditAction::Producer {
                    project,
                    repo,
                    issue,
                    pr,
                    head,
                    source,
                    human_only,
                    profile,
                }),
            ..
        } => {
            if source.is_some() {
                refuse_managed(target, "audit producer --source")?;
            }
            let binding = GateBinding::new(project, repo, issue, *pr, &full_head(head)?)?;
            let result = hosted_gate::review_producer(
                target,
                wake_timeout,
                &binding,
                source.as_deref(),
                *human_only,
                profile,
            )
            .map_err(|error| {
                if source.is_none() {
                    return error;
                }
                scope_hint(
                    error,
                    &saved_capabilities(target),
                    "audit.approve",
                    "cadence login --audit-approve",
                )
            })?;
            printed((result, 0))
        }
        Commands::Audit {
            action:
                Some(AuditAction::Approval {
                    pr,
                    head,
                    issue,
                    project,
                    repo,
                }),
            ..
        } => {
            let head = full_head(head)?;
            let repo = repo_or_origin(repo)?;
            printed(hosted_gate::approval(
                target,
                wake_timeout,
                &binding(project, &repo, issue_arg(issue)?, *pr, &head)?,
            )?)
        }
        Commands::Audit {
            action:
                Some(AuditAction::Verdict {
                    issue,
                    pr,
                    head,
                    kind,
                    outcome,
                    title_outcome,
                    section_outcome,
                    risk,
                    file,
                    text,
                    repo,
                    project,
                }),
            ..
        } => {
            let head = full_head(head)?;
            // AOS-473: the kinds the merge gate counts. `spec` is retired: the
            // service refuses it, and a hosted Spec verdict under a name the
            // gate never counts would refuse every two-review hosted PR.
            if !["standards", "spec-security", "combined", "browser-qa"].contains(&kind.as_str()) {
                return Err(Error::usage(
                    "audit verdict --kind is `standards`, `spec-security`, `combined` or \
                     `browser-qa`; nothing was sent",
                ));
            }
            if outcome != "pass" && outcome != "revise" {
                return Err(Error::usage(
                    "audit verdict --outcome is `pass` or `revise`; nothing was sent",
                ));
            }
            let title_outcome = title_outcome.as_deref().unwrap_or(outcome);
            let section_outcome = section_outcome.as_deref().unwrap_or(outcome);
            for value in [title_outcome, section_outcome] {
                if value != "pass" && value != "revise" {
                    return Err(Error::usage(
                        "audit verdict title/section outcome is `pass` or `revise`; nothing was sent",
                    ));
                }
            }
            // The findings are read client-side; `-` is stdin. A verdict
            // without findings is refused before send.
            let body =
                match (text, file) {
                    (Some(t), _) => t.clone(),
                    (None, Some(f)) if f.as_os_str() == "-" => io::read_to_string(io::stdin())?,
                    (None, Some(f)) => fs::read_to_string(f).map_err(|e| {
                        Error::rejected(format!(
                            "audit verdict --file {}: cannot read it locally: {e}",
                            f.display()
                        ))
                    })?,
                    (None, None) => return Err(Error::usage(
                        "a verdict needs its findings — pass --text or --file; nothing was sent",
                    )),
                };
            if body.trim().is_empty() {
                return Err(Error::usage(
                    "a verdict needs its findings — nothing was sent",
                ));
            }
            if body.len() > 16 * 1024 {
                return Err(Error::usage(
                    "verdict text exceeds the 16 KB cap — trim it; nothing was sent",
                ));
            }
            let repo = repo_or_origin(repo)?;
            let recorded = hosted_gate::verdict(
                target,
                wake_timeout,
                &binding(project, &repo, issue, *pr, &head)?,
                kind,
                outcome,
                title_outcome,
                section_outcome,
                risk,
                &body,
            )?;
            printed((recorded, 0))
        }
        Commands::Audit {
            action:
                Some(AuditAction::Verdicts {
                    issue,
                    pr,
                    head,
                    repo,
                    project,
                    body,
                    ..
                }),
            ..
        } => {
            let head = full_head(head)?;
            let repo = repo_or_origin(repo)?;
            printed(hosted_gate::verdicts(
                target,
                wake_timeout,
                &binding(project, &repo, issue, *pr, &head)?,
                *body,
            )?)
        }
        Commands::Audit {
            action: Some(AuditAction::Reviewers { project, action }),
            ..
        } => match action {
            None => {
                let project = project
                    .as_deref()
                    .ok_or_else(|| Error::rejected("audit reviewers needs --project"))?;
                printed(hosted_gate::reviewers(target, wake_timeout, project)?)
            }
            Some(ReviewersAction::Set { project, reviewer }) => {
                // The eligibility map is the workspace owner's own act: the
                // stored login is not an agent's to spend (the CAD-1586 rule).
                refuse_managed(target, "audit reviewers set")?;
                let subjects = reviewer_subjects(reviewer)?;
                printed((
                    hosted_gate::set_reviewers(target, wake_timeout, project, &subjects)?,
                    0,
                ))
            }
        },
        Commands::Audit {
            action: Some(AuditAction::Identities { action }),
            ..
        } => match action {
            None => printed(hosted_gate::identities(target, wake_timeout)?),
            Some(IdentitiesAction::Set { identity }) => {
                // Attesting a login decides whose verdicts count, so it is the
                // owner's own act exactly like the merge approval.
                refuse_managed(target, "audit identities set")?;
                let pairs = identity_pairs(identity)?;
                printed((
                    hosted_gate::set_identities(target, wake_timeout, &pairs)?,
                    0,
                ))
            }
        },
        Commands::Audit {
            action: Some(AuditAction::Scope { issue, project }),
            ..
        } => match project {
            Some(project) => printed(hosted_gate::scope_project(
                target,
                wake_timeout,
                project,
                issue.trim(),
            )?),
            None => printed(hosted_gate::scope(target, wake_timeout, issue.trim())?),
        },
        Commands::Audit {
            action:
                Some(AuditAction::Approve {
                    pr,
                    head,
                    issue,
                    delegated,
                    scope,
                    source,
                    standing,
                    repo,
                    action,
                    id,
                    project,
                }),
            ..
        } => {
            if action == "scope" {
                refuse_managed(target, "audit approve --action scope")?;
                if *delegated || scope.is_some() || pr.is_some() || head.is_some() || *standing {
                    return Err(Error::usage(
                        "remote `audit approve --action scope` names `--issue <ID> --project <KEY>` \
                         and never `--pr`, `--head`, `--delegated`, `--scope` or `--standing`. \
                         Nothing was sent.",
                    ));
                }
                let project = project_arg(project)?;
                let issue = issue_arg(issue)?.trim();
                let receipt = hosted_gate::approve_scope_project(
                    target,
                    wake_timeout,
                    project,
                    issue,
                    source,
                    id.as_deref(),
                )
                .map_err(|error| {
                    scope_hint(
                        error,
                        &saved_capabilities(target),
                        "audit.approve",
                        "cadence login --audit-approve",
                    )
                })?;
                printed((receipt, 0))
            } else if *delegated {
                // CAD-1946: designated agents record delegated approvals using their own
                // `cli.write` identity; never refuse managed callers or require `audit.approve`.
                if action != "merge" || id.is_some() {
                    return Err(Error::usage(
                        "remote `audit approve --delegated` approves a merge and does not take \
                         `--id` or non-`merge` `--action`. Nothing was sent.",
                    ));
                }
                let pr = pr.ok_or_else(|| Error::rejected("--pr is required"))?;
                let head = full_head(head.as_deref().unwrap_or_default())?;
                let repo = repo_or_origin(repo)?;
                let receipt = hosted_gate::approve_delegated_project(
                    target,
                    wake_timeout,
                    project.as_deref(),
                    issue.as_deref().map(str::trim),
                    &repo,
                    pr,
                    &head,
                    scope.as_deref(),
                    source,
                )?;
                printed((receipt, 0))
            } else {
                refuse_managed(target, "audit approve")?;
                if scope.is_some() || id.is_some() || action != "merge" {
                    return Err(Error::usage(
                        "remote `audit approve` records a merge approval (`--action merge` or \
                         `--action scope`) only; `--scope` requires `--delegated` and `--id` \
                         is only accepted for `--action scope`. Nothing was sent.",
                    ));
                }
                let pr = pr.ok_or_else(|| Error::rejected("--pr is required"))?;
                let head = full_head(head.as_deref().unwrap_or_default())?;
                let repo = repo_or_origin(repo)?;
                let receipt = hosted_gate::approve(
                    target,
                    wake_timeout,
                    &binding(project, &repo, issue_arg(issue)?, pr, &head)?,
                    source,
                    *standing,
                )
                .map_err(|error| {
                    scope_hint(
                        error,
                        &saved_capabilities(target),
                        "audit.approve",
                        "cadence login --audit-approve",
                    )
                })?;
                printed((receipt, 0))
            }
        }
        Commands::Audit {
            action:
                Some(AuditAction::Designate {
                    alias,
                    project,
                    source,
                    revoke,
                }),
            ..
        } => {
            refuse_managed(target, "audit designate")?;
            let receipt = hosted_gate::designate_project(
                target,
                wake_timeout,
                alias,
                project,
                source,
                *revoke,
            )
            .map_err(|error| {
                scope_hint(
                    error,
                    &saved_capabilities(target),
                    "audit.approve",
                    "cadence login --audit-approve",
                )
            })?;
            printed((receipt, 0))
        }
        Commands::Audit {
            action: Some(AuditAction::Designations { project }),
            ..
        } => {
            let doc = hosted_gate::designations_project(target, wake_timeout, project.as_deref())?;
            printed((doc, 0))
        }
        Commands::Audit {
            action: Some(AuditAction::Digest { since, project }),
            ..
        } => {
            let doc = hosted_gate::digest_project(
                target,
                wake_timeout,
                project.as_deref(),
                since.as_deref(),
            )?;
            printed((doc, 0))
        }
        Commands::Audit {
            action:
                Some(AuditAction::Revoke {
                    id,
                    project,
                    source,
                    reason,
                }),
            ..
        } => {
            refuse_managed(target, "audit revoke")?;
            if source.is_some() {
                return Err(Error::rejected(
                    "`--source` is not supported on a hosted org; the authenticated owner session is recorded automatically.",
                ));
            }
            let receipt =
                hosted_gate::revoke_project(target, wake_timeout, project.as_deref(), id, reason)
                    .map_err(|error| {
                    scope_hint(
                        error,
                        &saved_capabilities(target),
                        "audit.approve",
                        "cadence login --audit-approve",
                    )
                })?;
            printed((receipt, 0))
        }
        Commands::Audit {
            action:
                Some(AuditAction::AcceptRevise {
                    pr,
                    head,
                    issue,
                    project,
                    source,
                    repo,
                }),
            ..
        } => {
            refuse_managed(target, "audit accept-revise")?;
            let head = full_head(head)?;
            let repo = repo_or_origin(repo)?;
            let project = Some(project.clone());
            let receipt = hosted_gate::accept_revise(
                target,
                wake_timeout,
                &binding(&project, &repo, issue.trim(), *pr, &head)?,
                source,
            )
            .map_err(|error| {
                scope_hint(
                    error,
                    &saved_capabilities(target),
                    "audit.approve",
                    "cadence login --audit-approve",
                )
            })?;
            printed((receipt, 0))
        }
        Commands::Audit {
            action:
                Some(AuditAction::Findings {
                    pr,
                    head,
                    issue,
                    project,
                    kind,
                    repo,
                }),
            ..
        } => {
            let head = full_head(head)?;
            let repo = repo_or_origin(repo)?;
            let project = Some(project.clone());
            let doc = hosted_gate::findings(
                target,
                wake_timeout,
                &binding(&project, &repo, issue.trim(), *pr, &head)?,
                kind.as_deref(),
            )?;
            printed((doc, 0))
        }
        Commands::Issue {
            action:
                IssueAction::Project {
                    action:
                        ProjectAction::Delivery {
                            key,
                            repos,
                            delivery_file,
                            show,
                            preview,
                            expect_rev,
                            preview_digest,
                        },
                },
        } => {
            if *show {
                return Ok(printed((
                    hosted_gate::show_delivery(target, wake_timeout, key)?,
                    0,
                )));
            }
            if !*preview {
                refuse_managed(target, "issue project delivery")?;
            }
            let delivery = delivery_file
                .as_ref()
                .map(|path| {
                    fs::read_to_string(path).map_err(|e| {
                        Error::rejected(format!("--delivery-file {}: {e}", path.display()))
                    })
                })
                .transpose()?;
            let receipt = if *preview {
                hosted_gate::preview_delivery(
                    target,
                    wake_timeout,
                    key,
                    repos,
                    delivery.as_deref(),
                )?
            } else {
                hosted_gate::set_delivery(
                    target,
                    wake_timeout,
                    key,
                    repos,
                    delivery.as_deref(),
                    expect_rev.zip(preview_digest.as_deref()),
                )?
            };
            printed((receipt, 0))
        }
        Commands::Delivery {
            action:
                DeliveryAction::RequestEnqueue {
                    project,
                    issue,
                    repo,
                    pr,
                    head,
                    accept_revise,
                    no_approve,
                    summary,
                    wait,
                    timeout,
                    json,
                },
        } => {
            if *wait && (*timeout == 0 || *timeout > 86_400) {
                return Err(Error::usage(
                    "`delivery request-enqueue --wait` requires `--timeout` between 1 and 86400 seconds; nothing was sent",
                ));
            }
            if let Some(raw_summary) = summary {
                let trimmed = raw_summary.trim();
                if !hosted_gate::valid_delivery_text(trimmed) {
                    return Err(Error::usage(
                        "`--summary` must be 1..=200 UTF-8 bytes with no control characters and not `user` or `daemon`; nothing was sent",
                    ));
                }
            }
            let repo = repo_or_origin(repo)?;
            let head = full_head(head)?;
            let binding = GateBinding::new(project, &repo, issue, *pr, &head)?;
            let mut actions: Vec<&str> = Vec::new();
            if *accept_revise {
                actions.push("accept-revise");
            }
            if !*no_approve {
                actions.push("approve");
            }
            actions.push("enqueue");
            let summary_text = summary
                .clone()
                .map(|s| s.trim().to_string())
                .unwrap_or_else(|| {
                    let prefix = if *no_approve {
                        "Enqueue"
                    } else {
                        "Approve & enqueue"
                    };
                    hosted_gate::truncate_utf8_bytes(
                        &format!(
                            "{prefix} {}#{} ({}) for {}",
                            binding.repo,
                            binding.pr,
                            &binding.head[..12],
                            binding.issue
                        ),
                        200,
                    )
                });
            let mut doc = hosted_gate::approval_request_create(
                target,
                wake_timeout,
                &binding.project,
                &binding.issue,
                &binding.repo,
                binding.pr,
                &binding.head,
                &actions,
                &summary_text,
            )?;
            let req = &doc["request"];
            let id = req["id"].as_str().unwrap_or_default().to_string();
            let short_code = req["short_code"].as_str().unwrap_or_default().to_string();
            let url = req["url"].as_str().unwrap_or_default().to_string();
            let clean_short_code = sanitize_terminal_line(&short_code);
            let clean_id = sanitize_terminal_line(&id);
            let clean_url = sanitize_terminal_line(&url);
            if *wait && req["state"].as_str() == Some("pending") {
                if !*json {
                    eprintln!(
                        "Waiting for operator decision on {clean_short_code} ({clean_id})\n  Board: {clean_url}\n  CLI:   cadence --org {} approve {clean_short_code}",
                        target.org
                    );
                }
                let deadline = Instant::now()
                    .checked_add(Duration::from_secs(*timeout))
                    .ok_or_else(|| Error::rejected("invalid `--timeout` duration"))?;
                loop {
                    let now = Instant::now();
                    if now >= deadline {
                        return Err(Error::rejected(format!(
                            "timed out after {timeout}s waiting for operator approval on {clean_short_code} ({clean_id})"
                        )));
                    }
                    std::thread::sleep(
                        deadline
                            .saturating_duration_since(now)
                            .min(Duration::from_secs(3)),
                    );
                    let current = hosted_gate::approval_request_read(target, wake_timeout, &id)?;
                    if current["request"]["id"].as_str() != Some(id.as_str())
                        || !current["request"]["head"]
                            .as_str()
                            .is_some_and(|h| h.eq_ignore_ascii_case(&binding.head))
                    {
                        return Err(Error::rejected(format!(
                            "`approval_request_read` receipt no longer matches {clean_id} at {}",
                            binding.head
                        )));
                    }
                    if current["request"]["state"].as_str() != Some("pending") {
                        doc = current;
                        break;
                    }
                }
            }
            let final_state =
                sanitize_terminal_line(doc["request"]["state"].as_str().unwrap_or("pending"));
            let exit_code = if *wait && final_state != "approved" {
                1
            } else {
                0
            };
            if *json {
                return Ok(printed((doc, exit_code)));
            }
            println!(
                "Approval request {clean_short_code} ({clean_id}): {final_state}\n  Project/Issue: {} / {}\n  PR/Head:       {}#{} @ {}\n  Actions:       {}\n  Board URL:     {clean_url}\n  Approve CLI:   cadence --org {} approve {clean_short_code}",
                binding.project,
                binding.issue,
                binding.repo,
                binding.pr,
                binding.head,
                actions.join(", "),
                target.org
            );
            Some(exit_code)
        }
        Commands::Approve {
            id,
            pending,
            project,
            reject,
            source,
            yes,
        } => {
            refuse_managed(target, "approve")?;
            if *pending && (id.is_some() || *reject || *yes || source.is_some()) {
                return Err(Error::usage(
                    "`--pending` lists open requests and cannot be combined with `<ID_OR_CODE>`, `--reject`, `--yes`, or `--source`",
                ));
            } else if id.is_some() && project.is_some() {
                return Err(Error::usage(
                    "`--project` only filters `--pending` lists and cannot be combined with `<ID_OR_CODE>`",
                ));
            } else if !*pending && id.is_none() && (*reject || *yes || source.is_some()) {
                return Err(Error::usage(
                    "pass `<ID_OR_CODE>` with `--reject`, `--yes`, or `--source`, or pass `--pending` to list requests",
                ));
            }
            if let Some(raw_source) = source {
                if !hosted_gate::valid_delivery_text(raw_source.trim()) {
                    return Err(Error::usage(
                        "`--source` must be 1..=200 UTF-8 bytes with no control characters and not `user` or `daemon`; nothing was sent",
                    ));
                }
            }
            if *pending || id.is_none() {
                let list = hosted_gate::approval_request_list(
                    target,
                    wake_timeout,
                    project.as_deref(),
                    Some("pending"),
                )?;
                let rows = list["requests"]
                    .as_array()
                    .map(Vec::as_slice)
                    .unwrap_or(&[]);
                if rows.is_empty() {
                    println!("No pending approval requests on org `{}`.", target.org);
                } else {
                    for row in rows {
                        let code =
                            sanitize_terminal_line(row["short_code"].as_str().unwrap_or("-"));
                        let rid = sanitize_terminal_line(row["id"].as_str().unwrap_or("-"));
                        let rproj = sanitize_terminal_line(row["project"].as_str().unwrap_or("-"));
                        let rissue = sanitize_terminal_line(row["issue"].as_str().unwrap_or("-"));
                        let rrepo = sanitize_terminal_line(row["repo"].as_str().unwrap_or("-"));
                        let rpr = row["pr"].as_u64().unwrap_or(0);
                        let rhead = sanitize_terminal_line(row["head"].as_str().unwrap_or("-"));
                        let rhead_short = rhead.get(..12).unwrap_or(&rhead);
                        let rsummary =
                            sanitize_terminal_line(row["summary"].as_str().unwrap_or(""));
                        println!(
                            "{code} ({rid})  {rproj}/{rissue}  {rrepo}#{rpr}@{rhead_short}  {rsummary}"
                        );
                    }
                }
                return Ok(Some(0));
            }
            let target_id = id.as_deref().unwrap_or_default().trim();
            if target_id.is_empty() {
                return Err(Error::usage(
                    "pass an approval request id (`apr_*` or `APR-*`) or `--pending`",
                ));
            }
            let read = hosted_gate::approval_request_read(target, wake_timeout, target_id)?;
            let req = &read["request"];
            let state = sanitize_terminal_line(req["state"].as_str().unwrap_or("unknown"));
            let raw_canon_id = req["id"].as_str().unwrap_or(target_id);
            let canon_id = sanitize_terminal_line(raw_canon_id);
            let short_code =
                sanitize_terminal_line(req["short_code"].as_str().unwrap_or(target_id));
            if state != "pending" {
                return Err(Error::rejected(format!(
                    "approval request {short_code} ({canon_id}) is already `{state}`; nothing was sent"
                )));
            }
            let rproj = sanitize_terminal_line(req["project"].as_str().unwrap_or("-"));
            let rissue = sanitize_terminal_line(req["issue"].as_str().unwrap_or("-"));
            let rrepo = sanitize_terminal_line(req["repo"].as_str().unwrap_or("-"));
            let rpr = req["pr"].as_u64().unwrap_or(0);
            let rhead = sanitize_terminal_line(req["head"].as_str().unwrap_or("-"));
            let rsummary = sanitize_terminal_line(req["summary"].as_str().unwrap_or(""));
            let rurl = sanitize_terminal_line(req["url"].as_str().unwrap_or(""));
            let ractions = sanitize_terminal_line(
                &req["actions"]
                    .as_array()
                    .map(|arr| {
                        arr.iter()
                            .filter_map(Value::as_str)
                            .collect::<Vec<_>>()
                            .join(", ")
                    })
                    .unwrap_or_default(),
            );
            println!(
                "Request:   {short_code} ({canon_id})\nProject:   {rproj} / {rissue}\nTarget:    {rrepo}#{rpr} @ {rhead}\nActions:   {ractions}\nSummary:   {rsummary}\nBoard URL: {rurl}"
            );
            if !*yes {
                if !crate::cli::atty_stdin() {
                    return Err(Error::rejected(
                        "non-interactive `cadence approve` requires `--yes` after reviewing the request; nothing was sent",
                    ));
                }
                let prompt = if *reject {
                    "Reject this approval request? [y/N]: "
                } else {
                    "Approve and execute this exact-head request? [y/N]: "
                };
                eprint!("{prompt}");
                let _ = io::stderr().flush();
                let mut answer = String::new();
                io::stdin()
                    .lock()
                    .read_line(&mut answer)
                    .map_err(|e| Error::internal(e.to_string()))?;
                let trimmed = answer.trim();
                if !trimmed.eq_ignore_ascii_case("y") && !trimmed.eq_ignore_ascii_case("yes") {
                    return Err(Error::rejected("cancelled; nothing was sent"));
                }
            }
            let decision = if *reject { "reject" } else { "approve" };
            let effective_source = match source.as_deref() {
                Some(raw) => Some(raw.trim().to_string()),
                None if decision == "approve" => Some(hosted_gate::truncate_utf8_bytes(
                    &format!("operator approved {short_code} ({canon_id}) via cadence approve"),
                    200,
                )),
                None => None,
            };
            let decided = hosted_gate::approval_request_decide(
                target,
                wake_timeout,
                raw_canon_id,
                decision,
                effective_source.as_deref(),
            )
            .map_err(|error| {
                scope_hint(
                    error,
                    &saved_capabilities(target),
                    "audit.approve",
                    "cadence login --audit-approve",
                )
            })?;
            let outcome_state =
                sanitize_terminal_line(decided["state"].as_str().unwrap_or(decision));
            println!("Decision recorded for {short_code} ({canon_id}): {outcome_state}");
            Some(0)
        }
        _ => None,
    })
}

/// The stored login is the human owner's; a managed caller spending it
/// would act as the owner (the CAD-1586 rule in [`super::run`]). It covers the merge
/// approval, the project eligibility map and the workspace identity
/// attestation: each decides whose verdicts count.
pub(super) fn refuse_managed(target: &RemoteTarget, command: &str) -> Result<()> {
    if target.identity.is_some()
        || env::var_os("CADENCE_ALIAS").is_some()
        || env::var_os("CADENCE_GRANT_TOKEN").is_some()
    {
        return Err(Error::rejected(format!(
            "remote `{command}` refused for a managed caller: it is the workspace \
             owner's own act and the stored login is not an agent's to spend. \
             Nothing was sent."
        )));
    }
    cadence_agent::remote_cli::refuse_non_human_actor(Some(target), command)?;
    Ok(())
}

pub(super) fn sanitize_terminal_line(value: &str) -> String {
    value
        .chars()
        .map(|c| if c.is_control() { ' ' } else { c })
        .collect()
}
