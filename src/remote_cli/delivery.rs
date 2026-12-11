//! Hosted delivery policy and review evidence replies and compatibility checks.

use serde_json::{Map, Value};

use super::protocol::mutating_cli_verb;
use super::reply::{
    board_gate_refused, decode_refusal, explicit_mutation_uncertainty, is_object_body,
    post_forward_failure, refusal_fields, refusal_message, Refusal,
};
use crate::delivery::hosted_gate::valid_repo;
use crate::error::Error;

/// AOS-777: `review_claim` answers `{review:{reviewId,…}}` for the job it
/// claimed. Any other 2xx body cannot prove the claim landed under this call.
pub(super) fn review_claim_receipt_correlates(
    reply: &Value,
    arguments: &Map<String, Value>,
) -> bool {
    let Some(want) = arguments.get("review_id").and_then(Value::as_str) else {
        return false;
    };
    reply
        .pointer("/review/reviewId")
        .and_then(Value::as_str)
        .is_some_and(|got| !got.is_empty() && got == want)
}

/// AOS-777: `review_submit` answers the recorded decision for the job it
/// filed. The job, the decision and the report must be the ones sent.
pub(super) fn review_submit_receipt_correlates(
    reply: &Value,
    arguments: &Map<String, Value>,
) -> bool {
    let (Some(id), Some(decision), Some(report)) = (
        arguments.get("review_id").and_then(Value::as_str),
        arguments.get("decision").and_then(Value::as_str),
        arguments.get("report").and_then(Value::as_str),
    ) else {
        return false;
    };
    let Some(review) = reply.get("review").and_then(Value::as_object) else {
        return false;
    };
    review.get("reviewId").and_then(Value::as_str) == Some(id)
        && review.get("decision").and_then(Value::as_str) == Some(decision)
        && review.get("report").and_then(Value::as_str) == Some(report)
}

/// AOS-777: one diff page carries the pinned revisions it was read at. A
/// `{}`, `null` or foreign page is a refusal, never a silent end of paging.
pub(super) fn review_diff_page_usable(reply: &Value) -> bool {
    reply
        .get("review")
        .and_then(Value::as_object)
        .is_some_and(|page| {
            page.get("head_sha")
                .and_then(Value::as_str)
                .is_some_and(|sha| !sha.is_empty())
                && page
                    .get("base_sha")
                    .and_then(Value::as_str)
                    .is_some_and(|sha| !sha.is_empty())
        })
}

/// `project_policy` answers one of two proven success shapes: the tenant's
/// `{state:"recorded", project, visibility, grants, revision}` and the native
/// receipt must match the project, visibility and grants that were sent.
pub(super) fn policy_receipt_correlates(reply: &Value, arguments: &Map<String, Value>) -> bool {
    let Some(project) = arguments.get("project").and_then(Value::as_str) else {
        return false;
    };
    let Some(visibility) = arguments.get("visibility").and_then(Value::as_str) else {
        return false;
    };
    let Some(grants) = arguments.get("grants").and_then(Value::as_array) else {
        return false;
    };
    if reply["project"].as_str() != Some(project) {
        return false;
    }
    let tenant = reply["state"].as_str() == Some("recorded")
        && reply["revision"].as_u64().is_some()
        && reply["visibility"].as_str() == Some(visibility)
        && reply["grants"].as_array() == Some(grants);
    let native_visibility = match visibility {
        "workspace-visible" => "workspace_visible",
        "private" => "private",
        _ => return false,
    };
    let members = reply.pointer("/policy/members");
    let native = reply["committed"].as_bool() == Some(true)
        && reply
            .pointer("/policy/version")
            .and_then(Value::as_u64)
            .is_some()
        && reply.pointer("/policy/visibility").and_then(Value::as_str) == Some(native_visibility)
        && members.map_or(grants.is_empty(), |value| value.as_array() == Some(grants));
    tenant || native
}

fn shell_selector(value: &str) -> bool {
    value
        .as_bytes()
        .first()
        .is_some_and(u8::is_ascii_alphanumeric)
        && value
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-' | b'/'))
}

fn enqueue_read_back(org: &str, args: &Map<String, Value>) -> String {
    let flag = |name| {
        args.get(name)
            .and_then(Value::as_str)
            .filter(|s| shell_selector(s))
    };
    let (true, Some(repo), Some(pr), Some(head)) = (
        shell_selector(org),
        flag("repo").filter(|s| valid_repo(s)),
        args.get("pr").and_then(Value::as_u64).filter(|p| *p > 0),
        flag("head").filter(|h| h.len() == 40 && h.bytes().all(|b| b.is_ascii_hexdigit())),
    ) else {
        return "Run read-only `audit approval` and `delivery check` in the same workspace \
                for the requested PR and full head"
            .into();
    };
    let (project, issue) = (flag("project"), flag("issue"));
    let mut flags = format!("--repo {repo} --pr {pr} --head {head}");
    if let Some(project) = project {
        flags.push_str(&format!(" --project {project}"));
    }
    if let Some(issue) = issue {
        flags.push_str(&format!(" --issue {issue}"));
    }
    let qa = if args.get("browser_qa").and_then(Value::as_bool) == Some(true) {
        " --browser-qa"
    } else {
        ""
    };
    let check = format!("`cadence --org {org} delivery check {flags}{qa}`");
    if project.is_some() && issue.is_some() {
        format!("Read back with `cadence --org {org} audit approval {flags}` and {check}")
    } else {
        format!(
            "Read back with {check}, then fill in any missing --project and --issue from that read \
             for `cadence --org {org} audit approval {flags}`"
        )
    }
}

/// The evaluator's reason strings can include GitHub data, paths and reviewer
/// names. Recognize blocker families without displaying any of that detail.
fn gate_blocker(reason: &str) -> Option<&'static str> {
    if reason.starts_with("required check ")
        || reason.starts_with("trusted base does not declare workflow ")
        || reason == "the base branch declares no required checks (fail closed)"
    {
        Some("Required CI checks are not proven for this head")
    } else if reason.starts_with("missing passing assigned review for slot ")
        || reason.starts_with("missing passing review for ")
        || (reason.starts_with("assigned review slot ")
            && reason.ends_with(" has a revise verdict"))
    {
        Some("A required review has not passed on this head")
    } else if reason.starts_with("author_self_review:")
        || reason.starts_with("ui/ change needs Browser QA:")
        || reason.starts_with("Browser QA comment was edited;")
    {
        Some("Browser QA is not satisfied for this head")
    } else if reason.starts_with("operator merge approval required for this head") {
        Some("This head needs operator merge approval")
    } else {
        None
    }
}

/// Render only the gateway's canonical enqueue failure, never a board refusal.
pub(super) fn enqueue_failed_message(status: u16, body: Option<&Value>) -> Option<String> {
    let body = body?;
    if status != 409
        || board_gate_refused(Some(body))
        || body.get("ok").and_then(Value::as_bool) != Some(false)
        || body.pointer("/error/code").and_then(Value::as_str) != Some("enqueue_failed")
    {
        return None;
    }

    // Match the bridge's fixed diagnostics exactly. Never echo a free-form
    // provider message, even if it starts with one of these known reasons.
    const SAFE_DETAILS: &[&str] = &[
        "Repository does not allow squash, merge commit, or rebase merges.",
        "GitHub refused enqueueing the pull request.",
        "Auto-merge refused.",
        "GitHub GraphQL enqueue returned no data.",
        "GitHub enqueuePullRequest returned no merge queue entry.",
        "GitHub mergePullRequest did not confirm the merge.",
        "GitHub did not confirm auto-merge or merge queue enrollment.",
        "Could not post signed delivery-gate comment on GitHub.",
    ];
    let upstream = body.pointer("/error/message").and_then(Value::as_str);
    let detail = SAFE_DETAILS
        .iter()
        .copied()
        .find(|&safe| upstream == Some(safe));

    let prefix = "the remote refused enqueue (HTTP 409, enqueue_failed)";
    let message = match detail {
        Some(detail) => format!("{prefix}: {detail} — Nothing was retried"),
        None => format!("{prefix}. Nothing was retried"),
    };
    Some(message)
}

/// Only the enqueue verb interprets the approval receipt on an error reply.
/// It neither replays the write nor reads another project to fill in blanks.
pub(super) fn delivery_enqueue_failure(
    org: &str,
    args: &Map<String, Value>,
    response: Option<(u16, Option<&Value>)>,
) -> Option<Error> {
    let (status, body) = response.unwrap_or((0, None));
    let unknown = response.is_none()
        || explicit_mutation_uncertainty(body).is_some()
        || post_forward_failure(status, body, true)
        || ((200..300).contains(&status) && !is_object_body(body));
    if status == 501 && !unknown {
        // Keep the release-order diagnosis without echoing an older tenant's
        // arbitrary error code.
        return tenant_cannot_serve("delivery_enqueue", status, None).map(Error::rejected);
    }
    if !unknown && (!(400..500).contains(&status) || board_gate_refused(body)) {
        return None;
    }
    let envelope = body.filter(|reply| {
        reply["ok"].as_bool() == Some(false)
            && refusal_fields(Some(reply))
                .0
                .is_some_and(|code| !code.is_empty())
            && ["project", "issue", "repo", "pr", "head"]
                .iter()
                .all(|&key| match (args.get(key), reply.get(key)) {
                    (Some(Value::String(a)), Some(Value::String(b))) => a.eq_ignore_ascii_case(b),
                    (Some(a), Some(b)) => a == b,
                    _ => true,
                })
    });
    // v2 includes both fields only after the approval write answered. A
    // missing or mismatched receipt says nothing about the approval store.
    let approval = envelope
        .filter(|reply| {
            args.contains_key("approve_source")
                && reply["approval_id"].as_str().is_some_and(|id| {
                    id.len() > "merge-".len() && id.starts_with("merge-") && shell_selector(id)
                })
        })
        .and_then(|reply| reply["approval_recorded"].as_bool());
    if !unknown && approval.is_none() {
        if let Some(why) = tenant_cannot_serve("delivery_enqueue", status, body) {
            return Some(Error::rejected(why));
        }
    }
    let code = refusal_fields(body).0;
    let (refusal, reason) = if unknown {
        (Refusal::MutationUncertain, None)
    } else {
        decode_refusal(status, body)
    };
    let message = if unknown {
        if response.is_some() {
            format!("the hosted enqueue outcome is unknown (outcome_unknown, HTTP {status}). Nothing was retried")
        } else {
            "the hosted enqueue did not return a usable receipt. Nothing was retried".into()
        }
    } else if status == 409 && code == Some("gate_refused") {
        let blocker = envelope
            .and_then(|reply| reply["reasons"].as_array())
            .into_iter()
            .flatten()
            .filter_map(Value::as_str)
            .find_map(gate_blocker)
            .unwrap_or("The PR did not pass the delivery gate; inspect the current rules");
        format!("the remote refused enqueue (HTTP 409, reason gate_refused) — {blocker}. Nothing was retried")
    } else if let Some(message) = enqueue_failed_message(status, envelope) {
        message
    } else {
        let safe_reason = reason.as_deref().filter(|code| {
            refusal != Refusal::Unknown
                || matches!(
                    *code,
                    "head_moved" | "enqueue_in_progress" | "approval_revoked" | "project_archived"
                )
        });
        refusal_message(refusal, safe_reason, status)
    };
    let approval = match approval {
        Some(true) => "The server confirms this request recorded an approval",
        Some(false) => "The server confirms this request did not record a new approval",
        None => "This response does not confirm the approval outcome",
    };
    let text = format!(
        "{message}. {approval}. {}. Check the actual GitHub queue entry before repeating the write",
        enqueue_read_back(org, args)
    );
    Some(if status == 409 && code == Some("enqueue_failed") {
        Error::invalid("enqueue_failed", text)
    } else {
        refusal.with_message(text)
    })
}

/// Stable code for a board that refused `include_body` on the verdict read.
pub const VERDICT_BODY_UNSUPPORTED: &str = "verdict_body_unsupported";

/// Stable code for a board that refused `include_agent_reviews` on the
/// verdict read (AOS-727): it predates agent reviewers, so it has no such rows.
pub const VERDICT_AGENT_REVIEWS_UNSUPPORTED: &str = "verdict_agent_reviews_unsupported";

/// CAD-2001: the project-scoped review-evidence verbs. Every one carries an
/// explicit `project` — plus `issue` for the two approvals — so the answer is
/// that project's evidence and no other's. They are newer than the tenant
/// that must serve them, so a refusal meaning "this tenant does not know that
/// verb" is reported as a release-order problem (see
/// [`tenant_cannot_serve`]): never a pass, and never a fallback to the older
/// repo-scoped verbs, which stay served for old clients only.
pub const PROJECT_SCOPED_GATE_VERBS: &[&str] = &[
    "audit_approval_project",
    "audit_verdicts_project",
    "audit_verdict_project",
    "audit_approve_project",
    "audit_reviewers_project",
    "audit_reviewers_project_set",
    "audit_identities",
    "audit_identities_set",
];

/// CAD-1946: hosted merge gate evaluator, enqueue, scope/designate/digest/
/// revoke and delegated-approval verbs. Unlike [`PROJECT_SCOPED_GATE_VERBS`],
/// these can return real domain `409` refusals (`gate_refused`, `head_moved`,
/// `already_revoked`, `approval_id_conflict`, `not_delegable`,
/// `scope_approval_required`, `approval_revoked`, `project_archived`), so
/// only `409 container_required` counts as "tenant cannot serve this verb".
pub const HOSTED_MERGE_GATE_VERBS: &[&str] = &[
    "delivery_check",
    "delivery_enqueue",
    "approval_request_create",
    "approval_request_read",
    "approval_request_list",
    "approval_request_decide",
    "review_producer",
    "review_producer_attest",
    "audit_revoke_project",
    "audit_approve_scope_project",
    "audit_scope_project",
    "audit_designate_project",
    "audit_designations_project",
    "audit_digest_project",
    "audit_approve_delegated_project",
];

/// Why a project-scoped verb could not be served, when the answer means "this
/// tenant cannot serve that call". Two shapes say it:
///
/// - the verb is unknown — the tenant board answers `501 not_implemented`, an
///   older relay rejects the name in its strict request schema
///   (`400 invalid_request`), and `409 container_required` marks a verb the
///   tenant routes to a runtime it does not have here;
/// - the tenant's own store cannot answer (`503 capability_unavailable`).
///
/// The release order is the tenant server first, then this client. The
/// message names that order and says what was not read or recorded; it never
/// lets the caller read the refusal as "no evidence was filed" or as a reason
/// to fall back to repo-scoped evidence.
pub(super) fn tenant_cannot_serve(verb: &str, status: u16, body: Option<&Value>) -> Option<String> {
    let state = body.and_then(|b| b["state"].as_str()).unwrap_or_default();
    if state == "waking" || state == "wake_failed" {
        return None;
    }
    let code = body
        .and_then(|b| b.pointer("/error/code"))
        .and_then(Value::as_str);
    let nothing = if mutating_cli_verb(verb) {
        "Nothing was recorded"
    } else {
        "Nothing was read"
    };
    // A project the tenant has no proven policy for is a real refusal, not a
    // version problem: name the remedy instead of the release order.
    if status == 409 && code == Some("project_policy_unavailable") {
        return Some(format!(
            "the tenant stores no access policy for that project, so `{verb}` was refused \
             before it ran — the owner records the project's policy first. {nothing}"
        ));
    }
    let is_v2_gate = HOSTED_MERGE_GATE_VERBS.contains(&verb);
    let cannot_serve = match status {
        501 => true,
        400 => matches!(code, Some("invalid_request" | "unknown_verb")),
        404 => matches!(code, Some("unknown_verb" | "not_implemented")),
        409 => {
            if is_v2_gate {
                code == Some("container_required")
            } else {
                true
            }
        }
        // A tenant that predates the verb answers 503 for a capability it does
        // not have. For a *mutation* the same code is not proof the verb never
        // ran: the tenant wraps a hub RPC that threw *after* the write in
        // `503 capability_unavailable` (`apps/api/src/tenant-board/cli.ts`,
        // `setProjectAccess`/`setProjectEligibility` catches). A read keeps the
        // release-order refusal; a write is left to the mutation classifier,
        // which reports an unknown outcome.
        503 => {
            !mutating_cli_verb(verb)
                && matches!(
                    code,
                    Some("capability_unavailable" | "not_implemented" | "unknown_verb")
                )
        }
        _ => false,
    };
    if !cannot_serve {
        return None;
    }
    Some(format!(
        "the tenant could not serve `{verb}` (HTTP {status}{}) — CAD-2001 moved the merge \
         gate's review evidence to the project scope, and the tenant must serve these verbs. \
         Release order: update the tenant server first, then this Cadence client; a tenant \
         that predates them refuses the name, and this client never falls back to the older \
         repo-scoped evidence. {nothing}",
        code.map_or(String::new(), |c| format!(", {c}"))
    ))
}

/// AOS-777: a board that predates the staged-review verbs answers `501
/// not_implemented` before it reads anything. Name the verb and the
/// server-first rollout order; never an outage, never a retry.
pub(super) fn review_job_board_too_old(verb: &str, status: u16) -> Option<Error> {
    if !matches!(verb, "review_claim" | "review_diff" | "review_submit") || status != 501 {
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

/// AOS-777: the tenant admits these verbs only for an owner-approved enrolled
/// login. A human login or an unenrolled agent gets `403 not_permitted`; say
/// so instead of the generic refusal, and never fall back to the human bearer.
pub(super) fn review_job_not_enrolled(
    verb: &str,
    status: u16,
    code: Option<&str>,
) -> Option<Error> {
    if !matches!(verb, "review_claim" | "review_diff" | "review_submit")
        || status != 403
        || code != Some("not_permitted")
    {
        return None;
    }
    Some(Error::rejected(
        "this login is not an owner-approved reviewer enrollment for this job; the tenant \
         refused it, and the client never falls back to a human login. Ask the owner to approve \
         `cadence agent enroll` for the job's profile. Nothing was changed",
    ))
}
