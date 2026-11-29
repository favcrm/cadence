//! Kickoff body rendering and pre-dispatch validation.

#![forbid(unsafe_code)]
#![cfg_attr(not(test), deny(clippy::wildcard_imports, clippy::unwrap_used))]

use std::path::Path;

use crate::error::{Error, Result};
use crate::issue::parse::AcceptanceItem;
use crate::task_acceptance::acceptance_listing;

mod jobs;

pub(super) use jobs::{check_body, check_job_kickoff, job_prototype, plain_body, plain_kickoff};

/// The fixed single-line kickoff body — note path, issue id, summary
/// or title, the worktree/branch/base, the trailer and the return
/// address. Built verbatim: a title or `--summary` carrying control
/// chars produces a violating body and `check_body` refuses rather
/// than laundering it into something the operator didn't write.
///
/// CAD-468: an explicitly-reported endpoint's kickoff also carries the
/// exact `cadence message result` command — the worker that missed or
/// never read its briefing still has the contract in the message that
/// opened its turn. Turn-result endpoints finish by their result text
/// and never run it, so theirs is omitted.
#[allow(clippy::too_many_arguments)]
pub(super) fn kickoff_body(
    issue: &str,
    title: &str,
    note: &Path,
    wt_dir: &Path,
    branch: &str,
    base_sha: &str,
    reply_to: &str,
    provider: &str,
    endpoint_kind: &str,
) -> String {
    let guidance = crate::briefing::TASK_GUIDANCE;
    let sha7: String = base_sha.chars().take(7).collect();
    let explicit = crate::adapter::registry::report_hint(provider, endpoint_kind)
        == crate::adapter::registry::Reporting::Explicit;
    let report = if explicit {
        " Report: `cadence message result <id> --token <turn_id> --report <done-report-file> \
         --text '<summary>'` (`cadence self` prints the id and token). That one call files the \
         done report once, records the `Report:` link the review loop follows, and completes the \
         turn — do not also run `cadence report file` for it."
    } else {
        ""
    };
    let completion = if explicit {
        " End its text with a final `SHA: <full committed head>` line; that text is the contract."
            .to_string()
    } else {
        format!(
            " For implementation completion, file `cadence report file --task {issue} --kind done \
             --file <f>` once with frontmatter `sha: <full committed head>` and `pr: <PR URL>`, \
             then include the exact `Report: {issue}/reports/<name>` line the CLI printed in your \
             final answer, ending it with `SHA: <same full head>`."
        )
    };
    format!(
        "read {} — {issue}: {title}. Your worktree exists: {} (branch \
         {branch}, base {sha7}). Commit trailer: Issue: {issue}. Follow the repo's \
         integration and review rules; reply to {reply_to}.{guidance}{report}{completion}",
        note.display(),
        wt_dir.display()
    )
}

/// Render the approved Markdown as one anchored, unambiguous scope.
#[doc(hidden)]
pub fn intake_acceptance(scope: &str) -> Result<String> {
    let scope = serde_json::to_string(scope).map_err(|e| Error::internal(e.to_string()))?;
    Ok(format!(
        "Approved issue acceptance Markdown (including qualifiers): {scope}"
    ))
}

#[doc(hidden)]
pub fn with_independent_acceptance(
    mut rendered: String,
    independent: Option<&str>,
) -> Result<String> {
    if let Some(recorded) = independent.filter(|s| !s.trim().is_empty()) {
        rendered.push_str(". Independent task acceptance (where compatible): ");
        rendered.push_str(
            &serde_json::to_string(recorded).map_err(|e| Error::internal(e.to_string()))?,
        );
    }
    Ok(rendered)
}

/// CAD-159: the warning for an issue with no acceptance items. The PM
/// decided (2026-09-23, ADR-0002 §8.3) to warn and still dispatch
/// until live issues are backfilled; refusal is a later ticket.
pub(super) fn acceptance_warning(issue: &str, dispatched: bool) -> String {
    let outcome = if dispatched {
        "Dispatched anyway."
    } else {
        "Not re-sent: this issue's kickoff is already in flight."
    };
    format!(
        "{issue} has no acceptance criteria (its ## Acceptance section has no \
         checklist items; a bare `- [ ]` does not count) — add them with \
         `cadence issue acceptance {issue} --from <file>`. {outcome}"
    )
}

/// The plain-path kickoff with every one of the issue's acceptance
/// items appended as ` Acceptance: <listing>.` — never a pointer, never
/// cut (CAD-160). [`plain_kickoff`] fits the result to the pty ceiling.
pub(super) fn with_acceptance(body: String, items: &[AcceptanceItem]) -> String {
    match acceptance_listing(items) {
        Some(listing) => format!("{body} Acceptance: {listing}."),
        None => body,
    }
}
