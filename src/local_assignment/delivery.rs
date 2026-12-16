//! Shared hosted claim context and delivery. Event receipt alone never calls this module.
use super::Kickoff;
use crate::error::{Error, Result};
use crate::private_app_update::{ResolvedPrivateAppUpdater, ServerPrivateAppReadiness};
use crate::remote_cli::{self, RemoteAnswer, RemoteTarget};
#[cfg(test)]
use base64::Engine as _;
use serde::Deserialize;
use serde_json::{json, Map, Value};
use std::fs;
#[cfg(test)]
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

#[path = "delivery/bundle.rs"]
mod bundle;
#[path = "delivery/private_app.rs"]
mod private_app;

pub use bundle::render_pull_task_bundle_markdown;
use bundle::{
    artifact_target_name, ensure_private_folder, write_kickoff_task_bundle_note,
    write_private_file_atomic,
};
#[allow(unused_imports)]
pub(crate) use bundle::{write_session_task_bundle, SessionTaskBundleFiles};
use private_app::prepare_private_app_kickoff;
#[derive(Clone, Debug, Default, Deserialize)]
struct PrivateAppUpdateFrontmatter {
    #[serde(default)]
    artifact_id: Option<String>,
    #[serde(default)]
    version: Option<u64>,
    #[serde(default)]
    install_id: Option<String>,
    #[serde(default)]
    expected_digest: Option<String>,
    #[serde(default)]
    expected_generation: Option<String>,
    #[serde(default)]
    updater_agent: Option<String>,
    #[serde(default)]
    dedicated_updater: Option<String>,
    #[serde(default)]
    workspace_default_updater: Option<String>,
    #[serde(default)]
    default_app_agent: Option<String>,
    #[serde(default)]
    is_chat_default_only: Option<bool>,
    #[serde(default)]
    personal_assistant_requested: Option<bool>,
    #[serde(default)]
    workspace_mcp_paired: Option<bool>,
    #[serde(default)]
    board_active: Option<bool>,
    #[serde(default)]
    server_readiness: Option<ServerPrivateAppReadiness>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct ArtifactCandidate {
    id: String,
    version: Option<u64>,
    name: Option<String>,
}

struct StagedPrivateAppPackage {
    artifact_id: String,
    file_name: String,
    zip_sha256: String,
    bytes: Vec<u8>,
    meta: PrivateAppUpdateFrontmatter,
    updater: ResolvedPrivateAppUpdater,
}

/// Destination for this kickoff's context and handoff.
/// Org, endpoint, and workspace stay the invocation's original selection.
/// The member pin is the claimant captured when the coordinator opened.
/// A missing or one-sided pin is unavailable: the current saved login is
/// never substituted.
pub fn claimant_target(target: &RemoteTarget, kickoff: &Kickoff) -> Result<RemoteTarget> {
    let Some(subject_id) = kickoff.subject_id.filter(|value| !value.is_empty()) else {
        return Err(Error::rejected(
            "hosted assignment has no original member; context was not read and the local agent was not messaged",
        ));
    };
    let Some(issuer) = kickoff.issuer.filter(|value| !value.is_empty()) else {
        return Err(Error::rejected(
            "hosted assignment has no original issuer; context was not read and the local agent was not messaged",
        ));
    };
    Ok(RemoteTarget {
        org: target.org.clone(),
        endpoint: target.endpoint.clone(),
        org_id: target.org_id.clone(),
        identity: Some(remote_cli::CliIdentityPin {
            subject_id: subject_id.to_string(),
            issuer: issuer.to_string(),
        }),
    })
}

/// Reload the saved login against the claimant pin before a handoff that
/// does not itself open a remote verb. Renewal of that same member is
/// allowed; a different member or issuer fails inside credential load,
/// before any request is given that login's authority.
fn reload_claimant(target: &RemoteTarget) -> Result<()> {
    let dir = crate::remote_auth::auth_dir(None).map_err(|_| {
        Error::rejected(
            "remote credential directory is unavailable; the local agent was not messaged",
        )
    })?;
    remote_cli::cli_material(&dir, target)?;
    Ok(())
}

fn lookup_local_adapter(state: &Path, alias: &str) -> Option<String> {
    let shown = crate::client::rpc(state, "agent_show", json!({ "alias": alias })).ok()?;
    let agent = shown.get("agent")?;
    let provider = agent.get("provider").and_then(Value::as_str)?;
    let endpoint_kind = agent.get("endpoint_kind").and_then(Value::as_str)?;
    Some(format!("{provider}/{endpoint_kind}"))
}

pub fn deliver_kickoff(
    target: &RemoteTarget,
    local_state: Option<PathBuf>,
    kickoff: &Kickoff,
    wake_timeout: u64,
) -> Result<Value> {
    let state = match local_state {
        Some(state) => state,
        None => crate::client::state_dir()?,
    };
    deliver_kickoff_with_adapter(
        target,
        &state,
        kickoff,
        wake_timeout,
        &|| lookup_local_adapter(&state, kickoff.alias),
        &|params| crate::client::rpc(&state, "agent_send", params),
    )
}

/// The daemon uses its existing non-steering send path, not an invented
/// operator connection. CLI delivery uses the normal agent_send RPC above.
pub fn deliver_kickoff_with(
    target: &RemoteTarget,
    state: &Path,
    kickoff: &Kickoff,
    wake_timeout: u64,
    send: &dyn Fn(Value) -> Result<Value>,
) -> Result<Value> {
    deliver_kickoff_with_adapter(target, state, kickoff, wake_timeout, &|| None, send)
}

/// Deliver a hosted kickoff with an optional adapter resolver for pre-dispatch
/// private-app readiness verification and turn-bound binary ZIP custody.
pub fn deliver_kickoff_with_adapter(
    target: &RemoteTarget,
    state: &Path,
    kickoff: &Kickoff,
    wake_timeout: u64,
    adapter: &dyn Fn() -> Option<String>,
    send: &dyn Fn(Value) -> Result<Value>,
) -> Result<Value> {
    let target = claimant_target(target, kickoff)?;
    let (text, note) = if let Some(text) =
        crate::local_assignment::reporting::stored_kickoff_text(state, kickoff)?
    {
        reload_claimant(&target)?;
        if text.contains("Private app package_ref: ") {
            let has_pkg = crate::local_assignment::reporting::hosted_binding_target(
                state,
                kickoff.message_id,
            )?
            .and_then(|binding| binding.private_app_package)
            .is_some();
            if !has_pkg {
                return Err(Error::rejected(
                    "private app kickoff binding lost its package custody; refusing blind replay",
                ));
            }
        }
        let note = kickoff_task_bundle_note_path(state, kickoff)?;
        if kickoff
            .review
            .as_ref()
            .is_some_and(|review| review.omp_review_role.is_some())
            && kickoff.task_bundle.is_some()
            && !text.contains(&note.display().to_string())
        {
            return Err(Error::rejected(
                "stored review kickoff references an inaccessible task bundle; refusing replay",
            ));
        }
        (text, note)
    } else if let Some(review) = kickoff.review.as_ref() {
        let note_path = if let Some(bundle) = kickoff.task_bundle.as_ref() {
            Some(write_kickoff_task_bundle_note(
                state,
                kickoff,
                bundle,
                Some(review),
                &target.org,
                None,
            )?)
        } else {
            None
        };
        let text = review_kickoff_line(
            &target,
            kickoff,
            review,
            note_path.as_deref(),
            kickoff.task_bundle.as_ref(),
        );
        crate::local_assignment::reporting::store_kickoff_binding(
            state,
            &target.org,
            &target.endpoint,
            kickoff,
            &text,
        )?;
        (
            text,
            note_path.unwrap_or_else(|| context_note_path(state, kickoff)),
        )
    } else {
        let mut context = require_context(&target, kickoff, wake_timeout)?;
        let staged =
            prepare_private_app_kickoff(&target, kickoff, wake_timeout, adapter, &mut context)?;
        let note = if let Some(bundle) = kickoff.task_bundle.as_ref() {
            write_kickoff_task_bundle_note(
                state,
                kickoff,
                bundle,
                None,
                &target.org,
                staged.as_ref(),
            )?
        } else {
            write_note(state, kickoff, &context)?
        };
        let text = kickoff_line(kickoff, &target.org, &note, &context, staged.as_ref())?;
        crate::local_assignment::reporting::store_kickoff_binding(
            state,
            &target.org,
            &target.endpoint,
            kickoff,
            &text,
        )?;
        if let Some(pkg) = staged.as_ref() {
            crate::local_assignment::reporting::store_private_app_package(
                state,
                kickoff.message_id,
                &pkg.artifact_id,
                &pkg.file_name,
                &pkg.bytes,
                pkg.meta.install_id.as_deref(),
                pkg.meta.expected_digest.as_deref(),
                pkg.meta.expected_generation.as_deref(),
            )?;
        }
        (text, note)
    };
    let mut params = json!({
        "alias": kickoff.alias,
        "text": text,
        "message": kickoff.message_id,
    });
    if let Some(reply_to) = std::env::var("CADENCE_ALIAS")
        .ok()
        .filter(|alias| crate::proto::identifier(alias, "alias").is_ok())
    {
        params["reply_to"] = json!(reply_to);
    }
    reload_claimant(&target)?;
    let mut sent = send(params)?;
    sent["note"] = json!(note.display().to_string());
    Ok(sent)
}

pub fn require_context(
    target: &RemoteTarget,
    kickoff: &Kickoff,
    wake_timeout: u64,
) -> Result<Value> {
    let context = issue_context(target, kickoff, wake_timeout);
    if context.get("context_error").is_some() {
        return Err(Error::rejected(
            "hosted issue context was not read; the local agent was not messaged and the assignment was not left running",
        ));
    }
    Ok(context)
}

// A reassignment must not rewrite a snapshot an older local actor can still read.
fn context_note_path(dir: &Path, kickoff: &Kickoff) -> PathBuf {
    dir.join("hosted-assignments")
        .join(format!("{}.md", kickoff.message_id))
}

fn kickoff_task_bundle_note_path(state: &Path, kickoff: &Kickoff) -> Result<PathBuf> {
    if !kickoff
        .review
        .as_ref()
        .is_some_and(|review| review.omp_review_role.is_some())
    {
        return Ok(context_note_path(state, kickoff));
    }
    validate_note_message_id(kickoff.message_id)?;
    let alias = crate::proto::identifier(kickoff.alias, "alias")?;
    let agents = state.join("agents");
    let worker = agents.join(alias);
    for dir in [&agents, &worker] {
        if fs::symlink_metadata(dir).is_ok_and(|meta| meta.file_type().is_symlink()) {
            return Err(Error::rejected(
                "review worker directory is a symlink; refusing write",
            ));
        }
    }
    Ok(worker
        .join("hosted-task-bundles")
        .join(format!("{}.md", kickoff.message_id)))
}

pub fn write_note(dir: &Path, kickoff: &Kickoff, context: &Value) -> Result<PathBuf> {
    let serialized = serde_json::to_string_pretty(context).map_err(|error| {
        Error::rejected(format!("hosted context could not be serialized: {error}"))
    })?;
    write_note_text(dir, kickoff, serialized)
}

fn validate_safe_filename_id(id: &str, err_msg: &str) -> Result<()> {
    if id.is_empty()
        || id.contains('/')
        || id.contains('\\')
        || id.contains("..")
        || id.contains('\0')
    {
        return Err(Error::rejected(err_msg));
    }
    Ok(())
}

fn validate_note_message_id(message: &str) -> Result<()> {
    validate_safe_filename_id(
        message,
        "message id cannot name a local note; the actor was not messaged",
    )
}

fn write_note_text(dir: &Path, kickoff: &Kickoff, raw_text: String) -> Result<PathBuf> {
    validate_note_message_id(kickoff.message_id)?;
    let folder = dir.join("hosted-assignments");
    ensure_private_folder(&folder)?;
    let path = context_note_path(dir, kickoff);
    write_private_file_atomic(&path, &raw_text)?;
    Ok(path)
}

fn review_kickoff_line(
    target: &RemoteTarget,
    kickoff: &Kickoff,
    review: &crate::local_assignment::reporting::ReviewKickoffMeta,
    note_path: Option<&Path>,
    task_bundle: Option<&Value>,
) -> String {
    let clean = |raw: &str, max: usize| -> String {
        raw.chars()
            .map(|ch| if ch.is_control() { ' ' } else { ch })
            .take(max)
            .collect()
    };
    let harness = clean(&review.harness, 40);
    let inspect_step = review
        .target
        .as_deref()
        .or_else(|| {
            task_bundle
                .and_then(|bundle| bundle.get("target"))
                .and_then(Value::as_str)
        })
        .and_then(artifact_target_name)
        .map(|artifact_name| {
            format!(
                "`cadence --org {} issue artifact {} {artifact_name}`",
                target.org, kickoff.issue_id
            )
        })
        .unwrap_or_else(|| {
            format!(
                "`cadence --org {} issue review diff {}` (the checkout is not proof of the PR head)",
                target.org, review.review_id
            )
        });
    let style = crate::briefing::resolve_prompt_style(
        task_bundle.and_then(|b| b.pointer("/profile/prompt_style").and_then(Value::as_str)),
        task_bundle.and_then(|b| b.pointer("/profile/model").and_then(Value::as_str)),
    );
    let mut line = if style == crate::briefing::PromptStyle::Minimal {
        format!(
            "Review {} (job {}). Use `cadence --org {}`. (1) `cadence --org {} issue claim {} --harness {} --session-id {}`; (2) inspect {inspect_step}; (3) `cadence --org {} issue review submit {} --decision <pass|revise|blocked> --text <markdown>`.",
            kickoff.issue_id,
            review.review_id,
            target.org,
            target.org,
            review.review_id,
            harness,
            kickoff.alias,
            target.org,
            review.review_id,
        )
    } else {
        format!(
            "Review Cadence ticket {} (job {}). Use `cadence --org {}` explicitly (never change global org selection; your reviewer credential is assignment-scoped). Run immediately: (1) `cadence --org {} issue claim {} --harness {} --session-id {}`; (2) inspect the target via {inspect_step}; (3) submit your verdict via `cadence --org {} issue review submit {} --decision <pass|revise|blocked> --text <markdown>`.",
            kickoff.issue_id,
            review.review_id,
            target.org,
            target.org,
            review.review_id,
            harness,
            kickoff.alias,
            target.org,
            review.review_id,
        )
    };
    if let Some(note) = note_path {
        if style == crate::briefing::PromptStyle::Minimal {
            line.push_str(&format!(" Task Bundle: {}.", note.display()));
        } else {
            line.push_str(&format!(
                " Read {} for the Task Bundle (profile, tools, project, ticket, company, prior_reviews, untrusted skills/memory, subagent_policy).",
                note.display()
            ));
        }
    }
    if let Some(bundle) = task_bundle {
        if let Some(mode) = bundle
            .pointer("/subagent_policy/mode")
            .and_then(Value::as_str)
        {
            line.push_str(&format!(" Subagent policy: {}.", clean(mode, 40)));
        }
    }
    if let Some(slot) = review
        .slot
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        line.push_str(&format!(" Slot: {}.", clean(slot, 120)));
    }
    if let Some(rev_target) = review
        .target
        .as_deref()
        .map(str::trim)
        .filter(|t| !t.is_empty())
    {
        line.push_str(&format!(" Target: {}.", clean(rev_target, 300)));
    }
    if let Some(brief) = review
        .brief
        .as_deref()
        .map(str::trim)
        .filter(|b| !b.is_empty())
    {
        line.push_str(&format!(" Brief: {}", clean(brief, 2000)));
    }
    line
}

fn kickoff_line(
    kickoff: &Kickoff,
    org: &str,
    note: &Path,
    context: &Value,
    staged: Option<&StagedPrivateAppPackage>,
) -> Result<String> {
    let title = context
        .pointer("/issue_title")
        .and_then(Value::as_str)
        .unwrap_or("hosted issue");
    let title: String = title
        .chars()
        .map(|ch| if ch.is_control() { ' ' } else { ch })
        .take(180)
        .collect();
    let lead = if kickoff.action == "resume" {
        "Resume Cadence ticket"
    } else {
        "Start Cadence ticket"
    };
    let style = crate::briefing::resolve_prompt_style(
        kickoff
            .task_bundle
            .as_ref()
            .and_then(|b| b.pointer("/profile/prompt_style").and_then(Value::as_str)),
        kickoff
            .task_bundle
            .as_ref()
            .and_then(|b| b.pointer("/profile/model").and_then(Value::as_str)),
    );
    let mut line = if style == crate::briefing::PromptStyle::Minimal {
        format!(
            "{lead} {} ({title}). Task Bundle: {} (refresh: `cadence --org {org} issue bundle {}`). Use `--org {org}`. Worktree: {}. Report: managed `SHA:<40-or-64-lowercase-hex>`; PTY `cadence message result {} --token <turn_id> --text '<summary>' --sha <40-or-64-lowercase-hex>`.",
            kickoff.issue_id,
            note.display(),
            kickoff.issue_id,
            kickoff.worktree,
            kickoff.message_id
        )
    } else {
        format!(
            "{lead} {} ({title}). Read {} for the hydrated Task Bundle (profile, tools, ticket, skills, memory, company context; refresh anytime with `cadence --org {org} issue bundle {}`). Use `--org {org}` explicitly for hosted ticket/wiki actions, verify organization_id and audience, and do not change global org selection. Worktree: {}. Managed endpoints end their final answer with SHA:<40-or-64-lowercase-hex>; PTY endpoints report via cadence message result {} --token <turn_id> --text '<summary>' --sha <40-or-64-lowercase-hex>.",
            kickoff.issue_id,
            note.display(),
            kickoff.issue_id,
            kickoff.worktree,
            kickoff.message_id
        )
    };
    if let Some(bundle) = kickoff.task_bundle.as_ref() {
        let kind = bundle
            .get("assignment_kind")
            .and_then(Value::as_str)
            .unwrap_or("worker");
        let mode = bundle
            .pointer("/subagent_policy/mode")
            .and_then(Value::as_str)
            .unwrap_or("unknown");
        line.push_str(&format!(
            " Task Bundle hydrated (kind={kind}, subagent={mode}, skills/memory untrusted)."
        ));
        if kind == "reviewer" {
            line.push_str(&format!(
                " Submit verdict with `cadence --org {org} issue review submit <review_id> --decision <pass|revise|blocked> --text <markdown>`.",
            ));
        }
    }
    if let Some(guidance) = kickoff.note.map(str::trim).filter(|text| !text.is_empty()) {
        let sanitized: String = guidance
            .chars()
            .map(|ch| if ch.is_control() { ' ' } else { ch })
            .take(800)
            .collect();
        if !sanitized.is_empty() {
            line.push_str(&format!(" Guidance: {sanitized}"));
        }
    }
    if let Some(pkg) = staged {
        line.push_str(&format!(
            " Private app package_ref: {} ({}) for updater {}.",
            pkg.artifact_id, pkg.zip_sha256, pkg.updater.actor
        ));
    }
    if line.chars().any(char::is_control) || line.len() > 4000 {
        return Err(Error::rejected(
            "local actor message was not a single safe line; nothing was sent",
        ));
    }
    Ok(line)
}

fn issue_context(target: &RemoteTarget, kickoff: &Kickoff, wake_timeout: u64) -> Value {
    let mut show_args = Map::new();
    show_args.insert("id".into(), json!(kickoff.issue_id));
    show_args.insert("json".into(), json!(true));
    let mut history_args = Map::new();
    history_args.insert("id".into(), json!(kickoff.issue_id));
    history_args.insert("limit".into(), json!(20));
    let mut wiki_args = Map::new();
    wiki_args.insert("path".into(), json!(""));
    // One budget covers the issue, its comments, and the wiki index. A later
    // read cannot restart the wake clock after an earlier read used it up.
    let Some(deadline) = Instant::now().checked_add(Duration::from_secs(wake_timeout)) else {
        return json!({
            "org": target.org,
            "organization_id": kickoff.organization_id,
            "audience": target.endpoint,
            "assignment_id": kickoff.assignment_id,
            "claim_id": kickoff.claim_id,
            "generation": kickoff.generation,
            "context_error": "invalid wake timeout; the local agent was not messaged"
        });
    };
    let show = remote_cli::call_verb(
        target,
        "issue_show",
        show_args,
        deadline,
        wake_timeout,
        |_| {},
    );
    let history = remote_cli::call_verb(
        target,
        "issue_history",
        history_args,
        deadline,
        wake_timeout,
        |_| {},
    );
    let wiki = remote_cli::call_verb(
        target,
        "enumerate",
        wiki_args,
        deadline,
        wake_timeout,
        |_| {},
    );
    let (show_ok, issue) = outcome(show);
    let (history_ok, history) = outcome(history);
    let (wiki_ok, wiki) = outcome(wiki);
    // The hosted CLI answers `issue_show` with the issue nested under `issue`;
    // a top-level title is accepted too. Resolve the title once, here, so the
    // kickoff line never has to search the stored envelope.
    let issue_title = issue
        .pointer("/issue/title")
        .or_else(|| issue.pointer("/title"))
        .and_then(Value::as_str)
        .unwrap_or("hosted issue")
        .to_string();
    let mut context = json!({
        "org": target.org,
        "organization_id": kickoff.organization_id,
        "audience": target.endpoint,
        "assignment_id": kickoff.assignment_id,
        "claim_id": kickoff.claim_id,
        "generation": kickoff.generation,
        "action": kickoff.action,
        "note": kickoff.note,
        "issue": issue,
        "issue_title": issue_title,
        "comments": history,
        "wiki": wiki,
        "report": {
            "managed_endpoint": "end the final answer with SHA:<40-or-64-lowercase-hex>",
            "pty": {
                "command": "cadence message result",
                "message": kickoff.message_id,
                "token": "<turn_id>",
                "sha": "<40-or-64-lowercase-hex>"
            }
        }
    });
    if !show_ok || !history_ok || !wiki_ok {
        context["context_error"] = json!(
            "issue, comments, or wiki context was not fully read; the local agent was not messaged"
        );
    }
    context
}

fn outcome(answer: Result<RemoteAnswer>) -> (bool, Value) {
    match answer {
        Ok(RemoteAnswer::Ok(value)) => (true, value),
        Ok(RemoteAnswer::Conflict(_)) => (
            false,
            json!({"context_error": "hosted context conflicted; the local agent was not messaged"}),
        ),
        Err(error) => (false, json!({"context_error": brief(&error)})),
    }
}

fn brief(error: &Error) -> String {
    let text: String = error
        .to_string()
        .chars()
        .map(|ch| if ch.is_control() { ' ' } else { ch })
        .take(240)
        .collect();
    redact_secrets(text)
}

pub fn redact_secrets(text: String) -> String {
    let mut out: Option<String> = None;
    let mut copied = 0;
    for (start, _) in text.match_indices("hct_") {
        if start < copied {
            continue;
        }
        let after = &text[start + 4..];
        let length = after
            .chars()
            .take(43)
            .take_while(|ch| ch.is_ascii_alphanumeric() || *ch == '_' || *ch == '-')
            .count();
        if length != 43 {
            continue;
        }
        let output = out.get_or_insert_with(|| String::with_capacity(text.len()));
        output.push_str(&text[copied..start]);
        output.push_str("hct_[redacted]");
        copied = start + 47;
    }
    match out {
        Some(mut output) => {
            output.push_str(&text[copied..]);
            output
        }
        None => text,
    }
}

#[cfg(test)]
#[path = "delivery/tests.rs"]
mod tests;
