//! Hosted `issue` verbs: request building only.

use cadence_agent::issue::cli::IssueAction;
use cadence_agent::{Error, Result};
use serde_json::{json, Map};

use super::{
    atty_remote_stdin, issue_query, issue_text, link_args, read_body_capped, read_stdin_remote,
    review_assignments, ticket_message_id, ticket_role, ticket_seq, unavailable, unsupported,
    Built, Ctx, TICKET_MESSAGE_BYTES,
};

fn validate_review_id(id: &str) -> Result<()> {
    let valid = id.strip_prefix("revjob_").is_some_and(|token| {
        !token.is_empty()
            && token.len() <= 200
            && token
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
    });
    if !valid {
        return Err(Error::rejected("invalid review job id — nothing was sent"));
    }
    Ok(())
}

/// The kinds a hosted project timeline entry can carry (CAD-2240).
const TIMELINE_KINDS: [&str; 7] = [
    "created", "status", "owner", "claim", "comment", "message", "review",
];

pub(super) fn build(action: &IssueAction, ctx: &Ctx<'_>) -> Result<Built> {
    if let Some(args) = issue_text::edit_args(action)? {
        return Ok(("issue_set", args));
    }
    if let Some(args) = issue_query::args(action)? {
        return Ok((issue_query::VERB, args));
    }
    let mut args = Map::new();
    let verb = match action {
        IssueAction::Show { id, json: _ } => {
            args.insert("id".into(), json!(id));
            "issue_show"
        }
        IssueAction::Bundle {
            id,
            profile,
            json: _,
        } => {
            args.insert("id".into(), json!(id));
            if let Some(profile) = profile {
                let trimmed = profile.trim();
                if !trimmed.starts_with("ap_")
                    || trimmed.len() <= 3
                    || trimmed.len() > 128
                    || trimmed
                        .bytes()
                        .any(|b| b.is_ascii_control() || b.is_ascii_whitespace())
                {
                    return Err(Error::rejected(
                        "--profile must be a hosted profile id (ap_…)",
                    ));
                }
                args.insert("profile_id".into(), json!(trimmed));
            }
            "issue_bundle"
        }
        IssueAction::Log { id, limit } => {
            args.insert("id".into(), json!(id));
            if *limit != 50 {
                args.insert("limit".into(), json!(limit));
            }
            "issue_history"
        }
        IssueAction::New {
            title,
            project,
            priority,
            parent,
            epic,
            tags,
            blocked_by,
            owner,
            component,
            id,
            file,
            status,
            request_id,
            start_date,
            due_date,
            work_type,
            checks,
        } => {
            // Every flag the hosted `issue_new` cannot honour is refused
            // here — never silently dropped onto the wire. The hosted
            // tracker has no cwd to derive a project from, so `--project`
            // is required; `--id` would mint a caller-chosen id the
            // remote never agreed to, and `--status` is a local
            // master-only surface.
            let mut unsupported = Vec::new();
            if project.is_none() {
                return Err(Error::rejected(
                    "remote `issue new` needs an explicit --project — the hosted \
                     tracker has no cwd to derive one from",
                ));
            }
            if id.is_some() {
                unsupported.push("--id");
            }
            if start_date.is_some() {
                unsupported.push("--start-date");
            }
            if due_date.is_some() {
                unsupported.push("--due-date");
            }
            if work_type.is_some() {
                unsupported.push("--work-type");
            }
            if !checks.is_empty() {
                unsupported.push("--check");
            }
            if status.is_some() {
                unsupported.push("--status");
            }
            if !unsupported.is_empty() {
                return Err(Error::rejected(format!(
                    "remote `issue new` does not support {} — nothing was sent",
                    unsupported.join(" ")
                )));
            }
            if request_id
                .as_ref()
                .is_some_and(|key| key.trim().is_empty() || key.len() > 128)
            {
                return Err(Error::rejected(
                    "--request-id must be nonblank and at most 128 UTF-8 bytes — nothing was sent",
                ));
            }
            // `--file` is read client-side (an unmanaged remote caller
            // has no master confinement); `-` reads stdin — never a
            // remote path.
            let body = match file {
                Some(f) if f.as_os_str() == "-" => Some(read_stdin_remote("issue new --file")?),
                Some(f) => Some(std::fs::read_to_string(f).map_err(|e| {
                    Error::rejected(format!(
                        "issue new --file {}: cannot read it locally: {e}",
                        f.display()
                    ))
                })?),
                None => None,
            };
            if body
                .as_deref()
                .is_some_and(|b| b.len() > cadence_agent::issue::report::BODY_MAX)
            {
                return Err(Error::rejected(
                    "issue body exceeds the 32 KB cap — trim it; nothing was sent",
                ));
            }
            args.insert("project".into(), json!(project));
            args.insert("title".into(), json!(title));
            if let Some(p) = priority {
                args.insert("priority".into(), json!(p));
            }
            // `--epic` is the local alias of `--parent`; they conflict
            // at parse time, so one slot carries both.
            if let Some(p) = parent.as_ref().or(epic.as_ref()) {
                args.insert("parent".into(), json!(p));
            }
            if !tags.is_empty() {
                args.insert("tags".into(), json!(tags));
            }
            if !blocked_by.is_empty() {
                args.insert("blocked_by".into(), json!(blocked_by));
            }
            if let Some(o) = owner {
                args.insert("owner".into(), json!(o));
            }
            if let Some(c) = component {
                args.insert("component".into(), json!(c));
            }
            if let Some(b) = body {
                args.insert("body".into(), json!(b));
            }
            if let Some(key) = request_id {
                args.insert("request_id".into(), json!(key));
            }
            "issue_new"
        }
        IssueAction::Attach { id, file } => {
            use base64::Engine;
            use std::io::Read;
            use std::os::unix::fs::OpenOptionsExt;

            const LIMIT: u64 = 1_048_576;
            let name = file
                .file_name()
                .and_then(|name| name.to_str())
                .filter(|name| cadence_agent::issue::model::valid_artifact_name(name))
                .filter(|name| !cadence_agent::issue::model::reserved_artifact_name(name))
                .ok_or_else(|| Error::rejected("invalid artifact name — nothing was sent"))?;
            let opened = if cadence_agent::master::caller_is_master() {
                let state = cadence_agent::client::state_dir()?;
                cadence_agent::master::open_command_file(&state, file)?
            } else {
                std::fs::OpenOptions::new()
                    .read(true)
                    .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
                    .open(file)?
            };
            let meta = opened.metadata()?;
            if !meta.is_file() || meta.len() > LIMIT {
                return Err(Error::rejected(
                    "artifact must be a regular file of at most 1 MiB — nothing was sent",
                ));
            }
            let mut bytes = Vec::with_capacity(meta.len() as usize);
            opened.take(LIMIT + 1).read_to_end(&mut bytes)?;
            if bytes.len() as u64 > LIMIT {
                return Err(Error::rejected("artifact exceeds 1 MiB — nothing was sent"));
            }
            args.insert("id".into(), json!(id));
            args.insert("name".into(), json!(name));
            args.insert(
                "data".into(),
                json!(base64::engine::general_purpose::STANDARD.encode(bytes)),
            );
            "issue_attach"
        }
        IssueAction::Artifact { id, name } => {
            if !name
                .strip_prefix("hosted:")
                .is_some_and(cadence_agent::issue::model::valid_artifact_name)
            {
                return Err(Error::rejected("invalid artifact name — nothing was sent"));
            }
            args.insert("id".into(), json!(id));
            args.insert("name".into(), json!(name));
            "issue_artifact"
        }
        IssueAction::Review {
            action: Some(action),
            ..
        } => {
            use cadence_agent::issue::cli::WorkflowReviewAction;
            args.insert("version".into(), json!("hosted-cadence-review-workflow.v1"));
            match action {
                WorkflowReviewAction::Request {
                    issue,
                    target,
                    slot,
                    agent,
                    text,
                    file,
                } => {
                    if slot.is_some() != agent.is_some() {
                        return Err(Error::rejected(
                            "--slot and --agent must be supplied together",
                        ));
                    }
                    args.insert("issue".into(), json!(issue));
                    for (key, value) in [("target", target), ("slot", slot), ("agent", agent)] {
                        if let Some(value) = value {
                            args.insert(key.into(), json!(value));
                        }
                    }
                    if text.is_some() || file.is_some() {
                        if slot.is_none() {
                            return Err(Error::rejected(
                                "a review brief requires --slot and --agent",
                            ));
                        }
                        let body = read_body_capped(text.clone(), file.clone(), 16 * 1024)?;
                        if body.trim().is_empty() || body.len() > 16 * 1024 {
                            return Err(Error::rejected(
                                "review brief must be nonblank and at most 16 KiB",
                            ));
                        }
                        args.insert("text".into(), json!(body));
                    }
                    "review_request"
                }
                WorkflowReviewAction::Diff { review_id, cursor } => {
                    validate_review_id(review_id)?;
                    args.insert("review_id".into(), json!(review_id));
                    if let Some(cursor) = cursor {
                        // The pinned reader's own grammar: page 1-300 with no
                        // leading zero, then a 1-9 digit offset.
                        let valid = {
                            let mut parts = cursor.split(':');
                            match (parts.next(), parts.next(), parts.next()) {
                                (Some(page), Some(offset), None) => {
                                    let digits = |value: &str| {
                                        !value.is_empty()
                                            && value.bytes().all(|byte| byte.is_ascii_digit())
                                    };
                                    digits(page)
                                        && !page.starts_with('0')
                                        && page.len() <= 4
                                        && page
                                            .parse::<u32>()
                                            .is_ok_and(|page| (1..=300).contains(&page))
                                        && digits(offset)
                                        && offset.len() <= 9
                                        && cursor.len() <= 64
                                }
                                _ => false,
                            }
                        };
                        if !valid {
                            return Err(Error::rejected(
                                "a review diff cursor must be `page:offset` from the previous page",
                            ));
                        }
                        args.insert("cursor".into(), json!(cursor));
                    }
                    "review_diff"
                }
                WorkflowReviewAction::Submit {
                    review_id,
                    decision,
                    text,
                    file,
                } => {
                    validate_review_id(review_id)?;
                    let report = read_body_capped(text.clone(), file.clone(), 256 * 1024)?;
                    if report.trim().is_empty() || report.len() > 256 * 1024 {
                        return Err(Error::rejected(
                            "a review report must be nonblank and at most 256 KiB",
                        ));
                    }
                    args.insert("review_id".into(), json!(review_id));
                    args.insert("decision".into(), json!(decision));
                    args.insert("report".into(), json!(report));
                    "review_submit"
                }
            }
        }
        IssueAction::Claim {
            id,
            by,
            note,
            take_over,
            harness,
            session_id,
        } if id.starts_with("revjob_") => {
            validate_review_id(id)?;
            if by.is_some() || note.is_some() || take_over.is_some() {
                return Err(Error::rejected(
                    "review claims do not accept authoring claim options",
                ));
            }
            args.insert("version".into(), json!("hosted-cadence-review-workflow.v1"));
            args.insert("review_id".into(), json!(id));
            if let Some(raw_harness) = harness {
                let h = raw_harness.trim();
                if h.is_empty() || h.len() > 80 || h.bytes().any(|b| b.is_ascii_control()) {
                    return Err(Error::rejected(
                        "--harness must be 1..=80 non-control characters — nothing was sent",
                    ));
                }
                args.insert("harness".into(), json!(h));
            }
            if let Some(raw_session) = session_id {
                let s = raw_session.trim();
                if s.is_empty() || s.len() > 200 || s.bytes().any(|b| b.is_ascii_control()) {
                    return Err(Error::rejected(
                        "--session-id must be 1..=200 non-control characters — nothing was sent",
                    ));
                }
                args.insert("session_id".into(), json!(s));
            }
            "review_claim"
        }
        IssueAction::Review {
            id,
            artifact,
            digest,
            decision,
            text,
            file,
            ..
        } => {
            let (Some(id), Some(artifact), Some(digest), Some(decision)) =
                (id, artifact, digest, decision)
            else {
                return Err(Error::usage(
                    "issue review requires an issue, artifact, digest and decision",
                ));
            };
            if !artifact
                .strip_prefix("hosted:")
                .is_some_and(cadence_agent::issue::model::valid_artifact_name)
            {
                return Err(Error::rejected(
                    "invalid artifact identifier — nothing was sent",
                ));
            }
            if digest.len() != 64
                || !digest
                    .bytes()
                    .all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase())
            {
                return Err(Error::rejected(
                    "digest must be the lowercase hex sha256 you read — nothing was sent",
                ));
            }
            if !matches!(decision.as_str(), "pass" | "revise" | "blocked") {
                return Err(Error::rejected(
                    "decision must be pass, revise or blocked — nothing was sent",
                ));
            }
            let body = match (text, file) {
                (Some(text), None) => text.clone(),
                (None, Some(path)) if path.as_os_str() == "-" => {
                    read_stdin_remote("issue review --file")?
                }
                (None, Some(path)) => std::fs::read_to_string(path).map_err(|e| {
                    Error::rejected(format!(
                        "issue review --file {}: cannot read it locally: {e}",
                        path.display()
                    ))
                })?,
                _ => {
                    return Err(Error::rejected(
                        "one of -m or --file is required — nothing was sent",
                    ));
                }
            };
            if body.trim().is_empty() {
                return Err(Error::rejected(
                    "a verdict needs its findings — nothing was sent",
                ));
            }
            if body.len() > 16 * 1024 {
                return Err(Error::rejected(
                    "verdict text exceeds the 16 KB cap — trim it; nothing was sent",
                ));
            }
            args.insert("id".into(), json!(id));
            args.insert("artifact".into(), json!(artifact));
            args.insert("digest".into(), json!(digest));
            args.insert("decision".into(), json!(decision));
            args.insert("text".into(), json!(body));
            "issue_review"
        }
        IssueAction::RequestReview {
            id,
            project,
            pr,
            head,
            repo,
        } => {
            args = review_assignments::selector(id, project, repo.as_deref(), *pr, head)?;
            args.insert("action".into(), json!("dispatch"));
            "review_assignments_write"
        }
        IssueAction::RetryReview {
            id,
            project,
            repo,
            pr,
            head,
            assignment_id,
            generation,
        } => {
            args = review_assignments::retry_args(
                id,
                project,
                repo,
                *pr,
                head,
                assignment_id,
                *generation,
            )?;
            "review_assignments_write"
        }
        IssueAction::Say {
            id,
            to,
            from,
            message,
            text,
            file,
        } => {
            let body = read_body_capped(text.clone(), file.clone(), TICKET_MESSAGE_BYTES as u64)?;
            if body.trim().is_empty() {
                return Err(Error::rejected(
                    "a ticket message needs text — nothing was sent",
                ));
            }
            if body.len() > TICKET_MESSAGE_BYTES {
                return Err(Error::rejected(
                    "ticket message exceeds the 16,000 byte cap — trim it; nothing was sent",
                ));
            }
            args.insert("id".into(), json!(id));
            args.insert("to".into(), json!(ticket_role(to, "--to")?));
            if let Some(from) = from {
                args.insert("from".into(), json!(ticket_role(from, "--from")?));
            }
            args.insert("message".into(), json!(ticket_message_id(message)?));
            args.insert("text".into(), json!(body));
            "issue_message_send"
        }
        IssueAction::Messages { id, to, after } => {
            args.insert("id".into(), json!(id));
            if let Some(to) = to {
                args.insert("to".into(), json!(ticket_role(to, "--to")?));
            }
            if let Some(after) = after {
                args.insert("after".into(), json!(ticket_seq(*after, "--after")?));
            }
            "issue_messages"
        }
        IssueAction::MessagesRead { id, role, through } => {
            args.insert("id".into(), json!(id));
            args.insert("role".into(), json!(ticket_role(role, "--role")?));
            args.insert("through".into(), json!(ticket_seq(*through, "--through")?));
            "issue_messages_read"
        }
        IssueAction::Comment {
            id,
            text,
            file,
            author,
            kind,
        } => {
            // The stored author is the envelope-derived actor the hosted
            // route stamps — a caller-picked `--author` is never sent.
            let mut unsupported = Vec::new();
            if author.is_some() {
                unsupported.push("--author (the author is your enrolled identity)");
            }
            if kind.is_some() {
                unsupported.push("--kind");
            }
            if !unsupported.is_empty() {
                return Err(Error::rejected(format!(
                    "remote `issue comment` does not support {} — nothing was sent",
                    unsupported.join(" ")
                )));
            }
            let body = match (text, file) {
                (Some(t), _) => Some(t.clone()),
                (None, Some(f)) if f.as_os_str() == "-" => {
                    Some(read_stdin_remote("issue comment --file")?)
                }
                (None, Some(f)) => Some(std::fs::read_to_string(f).map_err(|e| {
                    Error::rejected(format!(
                        "issue comment --file {}: cannot read it locally: {e}",
                        f.display()
                    ))
                })?),
                (None, None) => {
                    if atty_remote_stdin() {
                        return Err(Error::rejected("Provide -m or --file"));
                    }
                    Some(read_stdin_remote("issue comment")?)
                }
            };
            let Some(body) = body else {
                return Err(Error::rejected("Provide -m or --file"));
            };
            if body.trim().is_empty() {
                return Err(Error::rejected("Comment body is empty — pass -m or --file"));
            }
            if body.len() > cadence_agent::issue::report::BODY_MAX {
                return Err(Error::rejected(
                    "comment body exceeds the 32 KB cap — trim it; nothing was sent",
                ));
            }
            args.insert("id".into(), json!(id));
            args.insert("body".into(), json!(body));
            "issue_comment"
        }
        IssueAction::Set {
            args: items,
            if_rev,
            force,
        } => {
            // Revisions are per-ticket, so a remote field edit names
            // exactly one issue, and `--if-rev` (the `rev` `issue show`
            // reports) is mandatory — never a hidden pre-read, never
            // last-writer-wins. The hosted route also refuses an
            // `issue_set` without `if_rev`; this refusal keeps the
            // bytes off the wire.
            let split = items
                .iter()
                .position(|a| a.contains('='))
                .unwrap_or(items.len());
            let (ids, pairs) = items.split_at(split);
            if let Some(stray) = pairs.iter().find(|p| !p.contains('=')) {
                return Err(Error::rejected(format!(
                    "'{stray}' after a key=value pair — ids come first: \
                     `cadence issue set CAD-16 key=value`"
                )));
            }
            if ids.len() != 1 {
                return Err(Error::rejected(
                    "remote `issue set` edits exactly one ticket — revisions are \
                     per-ticket; run one call per id",
                ));
            }
            if pairs.is_empty() {
                return Err(Error::rejected(
                    "remote `issue set` needs key=value pairs — e.g. \
                     `issue set CAD-16 status=doing`",
                ));
            }
            // `--force` overrides the local `status=done` evidence
            // gate — the hosted route does not accept a force field,
            // and an override must never ride silently.
            if force.is_some() {
                return Err(Error::rejected(
                    "remote `issue set` does not support --force — nothing was sent",
                ));
            }
            let Some(rev) = if_rev.as_deref().map(str::trim) else {
                return Err(Error::rejected(
                    "remote `issue set` needs --if-rev <rev> — take the `rev` \
                     field from `issue show <id>` so a stale read refuses \
                     instead of overwriting",
                ));
            };
            if rev.is_empty() {
                return Err(Error::rejected(
                    "remote `issue set` needs a nonempty --if-rev <rev>",
                ));
            }
            args.insert("ids".into(), json!(ids));
            args.insert("set".into(), json!(pairs));
            args.insert("if_rev".into(), json!(rev));
            "issue_set"
        }
        IssueAction::Link { id, kind, target } => {
            link_args(&mut args, id, kind, target, "link")?;
            "issue_link"
        }
        IssueAction::Unlink { id, kind, target } => {
            link_args(&mut args, id, kind, target, "unlink")?;
            "issue_unlink"
        }
        IssueAction::Project {
            action:
                cadence_agent::issue::cli::ProjectAction::Policy {
                    key,
                    visibility,
                    grants,
                    clear_grants,
                    json: _,
                },
        } => {
            match cadence_agent::issue::cli::resolve_project_policy_request(
                key,
                *visibility,
                grants,
                *clear_grants,
            )
            .map_err(|err| {
                let msg = format!("{err}; nothing was sent");
                if err.kind() == "rejected" {
                    Error::rejected(msg)
                } else {
                    Error::usage(msg)
                }
            })? {
                None => {
                    args.insert("project".into(), json!(key));
                    "project_policy_read"
                }
                Some(visibility) => {
                    // Exact shared arguments. Visibility is the canonical spelling
                    // (`workspace-visible` | `private`), never the serde rename of
                    // the tracker enum; `wire()` is that one spelling, shared with the
                    // daemon's parser. Grants replace the recorded list; an empty
                    // list is sent as `[]`, not omitted. No role, actor, or org.
                    args.insert("project".into(), json!(key));
                    args.insert("visibility".into(), json!(visibility.wire()));
                    args.insert("grants".into(), json!(grants));
                    "project_policy"
                }
            }
        }
        IssueAction::Project {
            action:
                cadence_agent::issue::cli::ProjectAction::Ls {
                    sort,
                    limit,
                    fields,
                    archived,
                    json: _,
                },
        } => {
            for (flag, present) in [
                ("--sort", sort.is_some()),
                ("--limit", limit.is_some()),
                ("--fields", !fields.is_empty()),
                ("--archived", *archived),
            ] {
                if present {
                    return Err(unsupported(
                        "issue project ls",
                        flag,
                        "the hosted project read returns the active registry as it is; \
                         sorting, truncating, field selection and archived filters are local transforms",
                    ));
                }
            }
            "project_ls"
        }
        IssueAction::Project {
            action:
                cadence_agent::issue::cli::ProjectAction::Archive { .. }
                | cadence_agent::issue::cli::ProjectAction::Restore { .. },
        } => {
            return Err(unsupported(
                "issue project archive/restore",
                "remote org",
                "project archive and restore on a hosted org run via the hosted board or /api/projects/<key>/{archive,restore}",
            ));
        }
        IssueAction::Project {
            action:
                cadence_agent::issue::cli::ProjectAction::Timeline {
                    key,
                    since,
                    kinds,
                    open,
                    limit,
                    before,
                    json: _,
                },
        } => {
            let key_ok = key.len() <= 32
                && key.starts_with(|c: char| c.is_ascii_lowercase() || c.is_ascii_digit())
                && key
                    .chars()
                    .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-');
            if !key_ok {
                return Err(Error::rejected(format!(
                    "'{key}' is not a project key (lower-case letters, digits and hyphens, \
                     at most 32) — nothing was sent"
                )));
            }
            args.insert("project".into(), json!(key));
            if let Some(n) = limit {
                if !(1..=100).contains(n) {
                    return Err(Error::rejected(
                        "--limit must be 1 to 100 — nothing was sent",
                    ));
                }
                args.insert("limit".into(), json!(n));
            }
            if let Some(cursor) = before {
                args.insert("before".into(), json!(cursor));
            }
            if let Some(bad) = kinds.iter().find(|k| !TIMELINE_KINDS.contains(&k.as_str())) {
                return Err(Error::rejected(format!(
                    "--kind '{bad}' is not a timeline kind ({}) — nothing was sent",
                    TIMELINE_KINDS.join(", ")
                )));
            }
            if !kinds.is_empty() {
                let mut unique: Vec<&String> = Vec::new();
                for kind in kinds {
                    if !unique.contains(&kind) {
                        unique.push(kind);
                    }
                }
                args.insert("kinds".into(), json!(unique));
            }
            if let Some(spec) = since {
                let at = cadence_agent::filter::parse_time(
                    "since",
                    spec,
                    cadence_agent::issue::time::now_epoch(),
                )?;
                // An instant past year 9999 has no ISO form the board can read; its
                // 400 would read as an older board (see `timeline_board_too_old`).
                if !(0..=253_402_300_799).contains(&at) {
                    return Err(Error::rejected(
                        "--since is outside years 0000 to 9999 (an epoch is in seconds) — nothing was sent",
                    ));
                }
                args.insert("since".into(), json!(cadence_agent::issue::time::iso(at)));
            }
            if *open {
                args.insert("open_only".into(), json!(true));
            }
            "project_timeline"
        }
        _ => return Err(unavailable(ctx.command_path)),
    };
    Ok((verb, args))
}
