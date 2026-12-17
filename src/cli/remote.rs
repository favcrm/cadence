//! CAD-1019 slice 2: dispatch for a `Remote` org selection — maps the
//! allowlisted local commands to AOS-128 verbs and runs them through
//! [`cadence_agent::remote_cli`]. Anything outside the allowlist is refused
//! *here*, before a request is ever built. Operator-only daemon verbs never
//! map.
//! `issue project policy` is `project_policy_read` (bare) or `project_policy`
//! (with `--visibility`); `project new` is `project_new` and `issue project ls`
//! is `project_ls` on a hosted org, while `issue project add`/`set-remote` stay local.

mod agent;
mod answer;
mod app;
mod artifact_upload;
mod blob_cat;
mod connection;
mod delivery;
mod document_template;
mod endpoint;
mod issue;
pub(super) mod issue_query;
mod issue_text;
mod master;
mod media_artifact;
mod merge_gate;
mod message;
mod platform;
mod project;
mod restore;
mod review_assignments;
mod support;
mod team;
mod utility;

use super::*;
use artifact_upload::{artifact, upload, wiki_for};
#[cfg(test)]
use blob_cat::collect_remote_blob;
use cadence_agent::remote_cli::{RemoteTarget, REMOTE_CREDENTIAL_UNCERTAIN};
use cadence_agent::wiki::cli::WikiAction;
use document_template::{remote_document, remote_template};
#[cfg(test)]
use endpoint::endpoint_request_plan;
use endpoint::remote_endpoint;
use media_artifact::remote_platform_artifact;
#[cfg(test)]
use media_artifact::{
    collect_platform_artifact, PLATFORM_MEDIA_ARTIFACT_MAX_BYTES, PLATFORM_VIDEO_ARTIFACT_MAX_BYTES,
};
use merge_gate::{merge_gate, refuse_managed};
use restore::remote_restore;
use support::support;

/// The hosted request a family builder produces.
pub(super) type Built = (&'static str, serde_json::Map<String, Value>);

/// Inputs a family builder needs from the dispatcher.
pub(super) struct Ctx<'a> {
    pub command_path: Option<&'a str>,
}

pub(super) fn unsupported(verb: &str, flag: &str, why: &str) -> Error {
    Error::rejected(format!("remote `{verb}` cannot {flag} — {why}"))
}

/// `cadence <verb>` → AOS-128 `(verb, arguments)`. Every returned verb is
/// in `remote_cli::REMOTE_VERBS` or `remote_cli::WIKI_ACTIONS`; every argument value is a primitive the
/// server's `arguments` object accepts. A command outside the set — or a
/// flag that cannot cross the wire faithfully — refuses locally; nothing
/// is sent (contract I2: an allowlist, not a tunnel).
fn verb_for(command: &Commands, command_path: Option<&str>) -> Result<Built> {
    let ctx = Ctx { command_path };
    match command {
        Commands::Agent { action } => agent::build(action, &ctx),
        Commands::App { action } => app::build(action, &ctx),
        Commands::Channel { action } => message::channel(action),
        Commands::Connection { action } => connection::build(action, &ctx),
        Commands::Delivery { action } => delivery::build(action, &ctx),
        Commands::Issue { action } => issue::build(action, &ctx),
        Commands::Master { action } => master::build(action, &ctx),
        Commands::Message { action } => message::build(action, &ctx),
        Commands::MyWork => Ok(("my_work", serde_json::Map::new())),
        Commands::Platform { action } => platform::build(action, &ctx),
        Commands::Project { action } => project::build(action),
        Commands::Routine { action } => utility::routine(action, &ctx),
        Commands::Status {
            group, all, watch, ..
        } => utility::status(group.as_deref(), *all, *watch),
        Commands::Team { action } => team::build(action),
        Commands::Wiki { action } => wiki_for(action, command_path),
        Commands::WorkspaceSkill { action } => super::workspace_skill::request(action),
        Commands::Send {
            alias,
            to,
            text,
            file,
            message,
            reply_to,
            task,
            ready,
            force,
            nudge,
            steer,
            wait,
            mode,
            context_app,
        } => message::send(message::SendArgs {
            alias,
            to,
            text,
            file,
            message,
            reply_to,
            task,
            ready,
            force,
            nudge,
            steer,
            wait,
            mode,
            context_app,
        }),
        Commands::Inbox {
            alias,
            action,
            peek,
            after,
            wait,
            follow,
            reader,
            exec,
            exec_retry_ms,
            exec_timeout_ms,
            exec_max_failures,
        } => message::inbox(message::InboxArgs {
            alias,
            action,
            peek,
            after,
            wait,
            follow,
            reader,
            exec,
            exec_retry_ms,
            exec_timeout_ms,
            exec_max_failures,
        }),
        _ => Err(unavailable(command_path)),
    }
}

/// The hosted reply-token grammar (`[A-Za-z0-9_.:-]{1,128}`), checked here so
/// a bad `--request` never reaches a paid call.
fn valid_platform_handle(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= 128
        && value
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b'.' | b':' | b'-'))
}

fn platform_request_key(
    tool: &str,
    query: Option<&Value>,
    body: Option<&Value>,
    connection: Option<&str>,
    request: Option<&str>,
) -> Result<String> {
    match request {
        Some(request) if valid_platform_handle(request) => Ok(request.to_owned()),
        Some(_) => Err(Error::invalid(
            "platform_call",
            "request must be 1-128 of A-Z a-z 0-9 _ . : -",
        )),
        None => Ok(platform_replay_key(tool, query, body, connection)),
    }
}

fn valid_media_job_id(value: &str) -> bool {
    value.strip_prefix("med_").is_some_and(|rest| {
        !rest.is_empty()
            && rest.len() <= 80
            && rest
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-'))
    })
}

fn valid_media_artifact_ref(value: &str) -> bool {
    let Some((job_id, digest)) = value.split_once('.') else {
        return false;
    };
    valid_media_job_id(job_id)
        && digest.len() == 64
        && digest
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

fn valid_platform_tool_slug(value: &str) -> bool {
    let mut bytes = value.bytes();
    value.len() <= 128
        && bytes
            .next()
            .is_some_and(|b| b.is_ascii_lowercase() || b.is_ascii_digit())
        && bytes.all(|b| {
            b.is_ascii_lowercase() || b.is_ascii_digit() || matches!(b, b'_' | b'.' | b'-')
        })
}

/// CAD-1678: the reply key a hosted tool call replays under. The relay body
/// has no header channel, so the token rides in the arguments; deriving it
/// from the tool and its input means a resubmitted identical call reads the
/// door's recorded outcome instead of charging a second time, while a
/// different input is a different call.
fn platform_replay_key(
    tool: &str,
    query: Option<&Value>,
    body: Option<&Value>,
    connection: Option<&str>,
) -> String {
    use sha2::{Digest, Sha256};
    #[derive(serde::Serialize)]
    struct Material<'a> {
        // The field order preserves the existing BTreeMap serialization.
        body: Option<&'a Value>,
        #[serde(skip_serializing_if = "Option::is_none")]
        connection: Option<&'a str>,
        query: Option<&'a Value>,
        tool: &'a str,
    }
    struct HashWriter(Sha256);
    impl std::io::Write for HashWriter {
        fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
            self.0.update(bytes);
            Ok(bytes.len())
        }
        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }
    let mut writer = HashWriter(Sha256::new());
    serde_json::to_writer(
        &mut writer,
        &Material {
            body,
            connection,
            query,
            tool,
        },
    )
    .expect("JSON values serialize to the hash writer");
    format!("pcli_{:x}", writer.0.finalize())
}

/// The tenant's own cap on a ticket message, so an oversized one stays off the wire.
const TICKET_MESSAGE_BYTES: usize = 16_000;

/// A role on a ticket: a free label, in the tenant's grammar.
/// One link request, validated where the answer is already known: the four
/// kinds are fixed, an id must satisfy the shared grammar, and a self-link is
/// always refused. All three cost a round trip otherwise, and each says
/// nothing was sent. Nothing is trimmed: a value the board would refuse must
/// be refused here rather than quietly repaired into a different write.
fn link_args(
    args: &mut serde_json::Map<String, Value>,
    id: &str,
    kind: &str,
    target: &str,
    action: &str,
) -> Result<()> {
    if !matches!(kind, "blocked_by" | "relates" | "parent" | "duplicate_of") {
        return Err(Error::rejected(format!(
            "unknown link kind '{kind}' — use blocked_by, relates, parent or \
             duplicate_of; nothing was sent"
        )));
    }
    for (label, value) in [("issue", id), ("target", target)] {
        if !cadence_core::issue::valid_id(value) {
            return Err(Error::rejected(format!(
                "invalid {label} id '{value}' — expected <PREFIX>-<n> like CAD-16; \
                 nothing was sent"
            )));
        }
    }
    if id == target {
        return Err(Error::rejected(format!(
            "a ticket cannot {action} itself ({id}); nothing was sent"
        )));
    }
    args.insert("id".into(), json!(id));
    args.insert("kind".into(), json!(kind));
    args.insert("target".into(), json!(target));
    Ok(())
}

fn ticket_role<'a>(value: &'a str, flag: &str) -> Result<&'a str> {
    let mut chars = value.chars();
    let shaped = chars.next().is_some_and(|c| c.is_ascii_lowercase())
        && chars.all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-')
        && value.len() <= 32;
    if shaped {
        Ok(value)
    } else {
        Err(Error::rejected(format!(
            "{flag} must be a role of 1-32 lowercase letters, digits or hyphens, starting \
             with a letter — nothing was sent"
        )))
    }
}

/// A ticket message's stable id, in the tenant's grammar.
fn ticket_message_id(value: &str) -> Result<&str> {
    let mut chars = value.chars();
    let shaped = chars
        .next()
        .is_some_and(|c| c.is_ascii_lowercase() || c.is_ascii_digit())
        && chars.all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-')
        && value.len() <= 64
        && !value.starts_with(cadence_agent::proto::DAEMON_MESSAGE_PREFIX);
    if shaped {
        Ok(value)
    } else {
        Err(Error::rejected(
            "--message must be 1-64 lowercase letters, digits or hyphens, not starting with \
             '-', never `sys-*` — nothing was sent",
        ))
    }
}

/// A `seq` the tenant can compare exactly: it is a JavaScript safe integer there.
fn ticket_seq(value: u64, flag: &str) -> Result<u64> {
    if value < (1 << 53) {
        Ok(value)
    } else {
        Err(Error::rejected(format!(
            "{flag} is too large to be a message seq — nothing was sent"
        )))
    }
}

/// Explain a refusal that a narrowed consent caused (CAD-2213): the credential
/// is valid, it simply never asked for `scope`. Only the uncertain 401 is
/// enriched — an authorization, availability or mutation-uncertain refusal
/// already says something true and is left alone.
fn scope_hint(error: Error, capabilities: &[String], scope: &str, hint: &str) -> Error {
    if capabilities.iter().any(|c| c == scope) || error.code() != Some(REMOTE_CREDENTIAL_UNCERTAIN)
    {
        return error;
    }
    let carried = if capabilities.is_empty() {
        "none recorded".to_string()
    } else {
        capabilities.join(", ")
    };
    // Replace, never append: a scope gap is a known cause, so leaving the
    // "uncertain 401" text in front would still read as an auth outage.
    Error::rejected(format!(
        "the remote refused this action because this login does not carry `{scope}` \
         (it has: {carried}); run `{hint}` once, then repeat the command. Nothing was sent"
    ))
}
pub(super) fn unavailable(command_path: Option<&str>) -> Error {
    let path = command_path.unwrap_or("<command>");
    let listed = "`cadence commands --all` lists every verb this client offers.";
    Error::rejected(format!(
        "`cadence {path}` is not available on a remote org in this build; nothing was sent. {listed}"
    ))
}

/// stdin → the body string for `--file -` on a remote verb — bounded by
/// the same 32 KB cap the hosted route enforces, so an oversized body
/// is refused before a byte crosses.
fn read_stdin_remote(flag: &str) -> Result<String> {
    use std::io::Read;
    let mut buf = Vec::new();
    let cap = cadence_agent::issue::report::BODY_MAX as u64 + 1;
    std::io::stdin()
        .take(cap)
        .read_to_end(&mut buf)
        .map_err(|e| Error::rejected(format!("{flag}: cannot read stdin: {e}")))?;
    if buf.len() as u64 > cap - 1 {
        return Err(Error::rejected(format!(
            "{flag}: body exceeds the 32 KB cap — trim it"
        )));
    }
    String::from_utf8(buf).map_err(|_| Error::rejected(format!("{flag}: body is not UTF-8")))
}

pub(super) fn atty_remote_stdin() -> bool {
    unsafe { libc::isatty(libc::STDIN_FILENO) == 1 }
}

/// A stable command name for authorization refusals — never a trust decision.
fn name(command: &Commands) -> &'static str {
    match command {
        Commands::Issue { .. } => "issue <verb>",
        Commands::Agent { .. } => "agent <verb>",
        Commands::Message { .. } => "message <verb>",
        Commands::Send { .. } => "send",
        Commands::Inbox { .. } => "inbox",
        Commands::Status { .. } => "status",
        Commands::Team { .. } => "team <verb>",
        Commands::Channel { .. } => "channel <verb>",
        Commands::Settings { .. } => "settings agents <verb>",
        Commands::Master { .. } => "master <verb>",
        _ => "<command>",
    }
}

/// Entry point for a `Remote` resolution (called by `action_dispatch`
/// instead of the local `dispatch`). `Org` stays local — it edits the
/// registry, not a daemon — so `org switch local` still gets you home.
/// Everything else maps through [`verb_for`] or refuses before a request
/// exists; a remote command never opens local state or a socket.
pub(super) fn run(
    target: cadence_agent::remote_cli::RemoteTarget,
    command: Commands,
    wake_timeout: u64,
    local_state: Option<std::path::PathBuf>,
    command_path: Option<String>,
) -> Result<i32> {
    run_with_finish(
        target,
        command,
        wake_timeout,
        local_state,
        command_path,
        local_agent::hosted_finish,
        eprint_line,
    )
}

fn run_with_finish<F>(
    target: cadence_agent::remote_cli::RemoteTarget,
    command: Commands,
    wake_timeout: u64,
    local_state: Option<std::path::PathBuf>,
    command_path: Option<String>,
    finish: F,
    recovery_note: impl Fn(&str),
) -> Result<i32>
where
    F: FnOnce(
        &RemoteTarget,
        &str,
        Option<&std::path::Path>,
        Option<&std::path::Path>,
    ) -> Result<serde_json::Value>,
{
    if let Commands::Org { action } = command {
        return org::run(action);
    }
    if let Commands::Support { action } = &command {
        return support(target, action, wake_timeout);
    }
    // CAD-1586: remote settings authority is the stored LOGIN credential —
    // the gateway mints an envelope from it, and a `user`+`owner` envelope
    // lands as RemoteOwner: blanket settings authority with no agent
    // grant binding. A managed caller (CADENCE_ALIAS — worker, master or
    // a daemon-approved argv child under CADENCE_GRANT_TOKEN) spending it
    // would impersonate the human owner. Since CAD-2149 a managed session
    // does hold an agent credential, but that one is deliberately not
    // owner-class and binds no settings grant, so settings and master
    // diagnostics are still refused for managed callers outright — never
    // narrowed to "no grant" and never silently allowed. Operators on their
    // own shell are unaffected.
    if matches!(&command, Commands::Settings { .. })
        || matches!(
            &command,
            Commands::Master {
                action: MasterAction::Status { .. } | MasterAction::Resume { .. },
            }
        )
    {
        if target.identity.is_some()
            || std::env::var_os("CADENCE_ALIAS").is_some()
            || std::env::var_os("CADENCE_GRANT_TOKEN").is_some()
        {
            return Err(Error::invalid(
                "settings_agent_session_required",
                format!(
                    "remote `{}` refused for a managed caller: the call would spend the \
                 stored owner login, and owner-class settings authority is never \
                 delegated to an agent credential; the operator runs this from a plain \
                 shell, or grant-bound ops run on the local daemon (`cadence \
                 settings agents grant request …`)",
                    name(&command)
                ),
            ));
        }
        cadence_agent::remote_cli::refuse_non_human_actor(Some(&target), name(&command))?;
    }
    // CAD-1586: resource commands carry their payloads directly through the
    // explicit `settings_agents` verb before the generic
    // verb map; nothing settings-shaped ever falls back to local state.
    if let Commands::Settings {
        action: settings::SettingsAction::Agents { action, grant },
    } = &command
    {
        return settings::run_remote(&target, action, grant, wake_timeout, local_state.as_deref());
    }
    if let Commands::Agent { action } = &command {
        // `--cloud` and `agent cloud` talk to the local daemon. A saved
        // remote org must not send them over the hosted pickup path:
        // `agent connect` without `--cloud` is that path.
        match action {
            AgentAction::Connect {
                cloud: true,
                workspace,
                alias,
                ..
            } => {
                let state = local_state
                    .clone()
                    .map(Ok)
                    .unwrap_or_else(cadence_agent::client::state_dir)?;
                return cloud_agent::connect(state, workspace.clone(), alias.clone());
            }
            AgentAction::Cloud { action } => {
                let state = local_state
                    .clone()
                    .map(Ok)
                    .unwrap_or_else(cadence_agent::client::state_dir)?;
                return cloud_agent::run(state, action.clone());
            }
            _ => {}
        }
        if let Some(bridge) = action.bridge() {
            return local_agent::run(&target, &bridge, wake_timeout, local_state);
        }
    }
    if let Commands::App { action } = &command {
        if !action.is_hosted_action() {
            return super::hosted_app::run(&target, action);
        }
    }
    if let Commands::Restore {
        source,
        repos,
        force,
        portable,
        preflight,
        replace,
        controller_state,
        expected_package_digest,
        expected_destination_digest,
        expected_generation,
        activate,
        activate_disabled,
        activate_preflight,
        reconciliation,
        request_id,
        status,
        rollback,
    } = command
    {
        return remote_restore(
            target,
            portable,
            preflight,
            replace,
            source,
            repos,
            force,
            controller_state,
            expected_package_digest,
            expected_destination_digest,
            expected_generation,
            activate,
            activate_disabled,
            activate_preflight,
            reconciliation,
            request_id,
            status,
            rollback,
            local_state,
        );
    }
    if let Commands::Dispatch {
        issue,
        to,
        job,
        profile,
        ..
    } = &command
    {
        if *job {
            return Err(Error::usage(
                "hosted dispatch does not open a job. Nothing was sent.",
            ));
        }
        let Some(to) = to.as_deref() else {
            return Err(Error::usage("hosted dispatch requires --to <alias>"));
        };
        return local_agent::dispatch(&target, issue, to, profile.as_deref());
    }
    if let Commands::Issue {
        action:
            cadence_agent::issue::cli::IssueAction::Finish {
                id,
                worktree,
                force,
                keep_branch,
                remote,
                merged,
                dry_run,
                ..
            },
    } = &command
    {
        // CAD-2178: hosted finish releases one merged, clean, idle lane and
        // nothing else. An option that would widen or soften that is refused
        // rather than ignored — `--keep-branch` ignored would delete a branch
        // the caller asked to keep.
        for (set, flag) in [
            (*force, "--force"),
            (*keep_branch, "--keep-branch"),
            (*remote, "--remote"),
            (*merged, "--merged"),
            (*dry_run, "--dry-run"),
        ] {
            if set {
                return Err(Error::rejected(format!(
                    "`issue finish {flag}` is not available on a hosted org; hosted finish \
                     takes only <ID> [--worktree <path>] and releases a merged, clean, idle \
                     lane. Nothing was removed"
                )));
            }
        }
        let Some(id) = id.as_deref() else {
            return Err(Error::usage("hosted issue finish requires an issue id"));
        };
        let value = finish(&target, id, worktree.as_deref(), local_state.as_deref())?;
        print_json(&value);
        return Ok(0);
    }
    if let Commands::Issue {
        action:
            cadence_agent::issue::cli::IssueAction::Start {
                id,
                repo,
                name,
                base,
                owner,
                job,
                pm,
                spec,
                assignee,
                force,
                by,
                take_over,
                profile,
                kind,
            },
    } = &command
    {
        if *job
            || owner.is_some()
            || pm.is_some()
            || spec.is_some()
            || assignee.is_some()
            || *force
            || by.is_some()
            || take_over.is_some()
            || (base.is_some() && profile.is_none())
        {
            return Err(Error::usage(
                "hosted issue start accepts --repo, --name, --profile and --base (with --profile). It claims this issue for this session and does not open a job. Nothing was sent.",
            ));
        }
        return local_agent::start(
            &target,
            id,
            repo.as_deref(),
            name.as_deref(),
            profile.as_deref(),
            base.as_deref(),
            kind.as_deref(),
            wake_timeout,
            local_state,
        );
    }
    if let Commands::Wiki {
        action:
            WikiAction::Upload {
                file,
                path,
                overwrite,
            },
    } = &command
    {
        return upload(&target, file, path, *overwrite, wake_timeout);
    }
    if let Commands::Artifact { action } = &command {
        return artifact(&target, action, wake_timeout);
    }
    if let Commands::Template { action } = &command {
        return remote_template(&target, action, wake_timeout);
    }
    if let Commands::Document { action } = &command {
        return remote_document(&target, action, wake_timeout);
    }
    if let Commands::Endpoint { action } = &command {
        return remote_endpoint(&target, action, wake_timeout);
    }
    if let Commands::Platform {
        action: PlatformAction::Artifact { reference, out },
    } = &command
    {
        return remote_platform_artifact(
            &target,
            reference,
            out,
            wake_timeout,
            eprint_line,
            print_json,
        );
    }
    if let Commands::Wiki {
        action:
            WikiAction::Cp {
                source,
                dest,
                recursive,
                update,
                resume,
                wait_index,
            },
    } = &command
    {
        return cadence_agent::wiki::transfer_client::copy_remote(
            &target,
            wake_timeout,
            &cadence_agent::wiki::transfer_client::CopyRequest {
                source,
                dest,
                recursive: *recursive,
                update: *update,
                resume: resume.as_deref(),
                wait_index: *wait_index,
            },
        );
    }
    if let Some(code) = merge_gate(&target, &command, wake_timeout)? {
        return Ok(code);
    }
    // CAD-1999: a hosted project create is the live human workspace owner's
    // own act — the same CAD-1586 rule the merge approval and Settings
    // follow. A managed caller (worker, master, grant-bound argv child)
    // spending the stored login would act as that owner, so it refuses
    // before a request exists; the board's own owner check would otherwise
    // be satisfied by the owner's credential, not by the caller.
    if matches!(
        &command,
        Commands::Project {
            action: ProjectCmd::New { .. }
        }
    ) {
        refuse_managed(&target, "project new")?;
    }
    // CAD-2226: provider enrollment and the reads around it are the live human
    // owner's own acts — the same CAD-1586 rule the merge approval and Settings
    // follow. A managed caller spending the stored login would act as that
    // owner, so it refuses before a request exists; the board independently
    // requires a live human owner for the same three operations.
    if let Some(verb) = connection_owner_verb(&command) {
        refuse_managed(&target, verb)?;
    }
    // Owner-only workspace app governance acts: managed callers must never
    // spend a stored owner login to mutate autonomy, manage standing grants,
    // or approve/reject staged writes.
    let app_owner_verb = match &command {
        Commands::App {
            action: AppAction::Autonomy { .. },
        } => Some("app autonomy"),
        Commands::App {
            action: AppAction::Approvals { .. },
        } => Some("app approvals"),
        Commands::App {
            action:
                AppAction::Pending {
                    action: Some(crate::cli::app::PendingAction::Approve { .. }),
                    ..
                },
        } => Some("app pending approve"),
        Commands::App {
            action:
                AppAction::Pending {
                    action: Some(crate::cli::app::PendingAction::Reject { .. }),
                    ..
                },
        } => Some("app pending reject"),
        _ => None,
    };
    if let Some(verb) = app_owner_verb {
        refuse_managed(&target, verb)?;
    }
    let non_human_actor = target.identity.is_some()
        || cadence_agent::remote_cli::cli_actor_is_non_human()
        || cadence_agent::remote_cli::saved_login_is_assistant_only(&target);
    let mut command = command;
    if let Commands::Agent {
        action: AgentAction::Profile { action },
    } = &mut command
    {
        // CAD-2101: refused in the client before any request exists; the
        // board cannot tell a managed agent on its owner's login from the
        // owner (docs/guides/hosted-workspace.md).
        super::agent_profile::refuse_managed_write(action, non_human_actor)?;
        super::agent_profile::resolve_latest(&target, action, wake_timeout)?;
    }
    if let Commands::Agent {
        action: AgentAction::Enroll { action },
    } = &command
    {
        // CAD-2758: managed daemon panes are refused for all enroll verbs;
        // owner verbs require human/owner authority; start/status stay allowed
        // for an unmanaged coding harness on a normal login.
        super::agent_enroll::refuse_disallowed_caller(action, &target)?;
    }
    if let Commands::WorkspaceSkill { action } = &command {
        // CAD-2396: approve and revoke are an owner's decision, refused for a
        // managed caller before any request exists; the board cannot tell a
        // managed agent on its owner's login from the owner.
        super::workspace_skill::refuse_managed_decision(action, non_human_actor)?;
    }
    if let Commands::Issue { action } = &command {
        if issue_text::needs_human(action) {
            refuse_managed(&target, "hosted issue text editing")?;
        }
    }
    let (verb, mut args) = verb_for(&command, command_path.as_deref())?;
    // `review_claim`, `review_diff` and `review_submit` are decided by the
    // tenant: only an enrolled agent credential whose subject names the job's
    // profile may claim, and the server refuses a person, an MCP assistant or
    // an unenrolled session. The client never supplies a review identity.
    if verb == "delivery_ship" {
        refuse_managed(&target, "delivery ship")?;
    }
    let keyed_issue_create = verb == "issue_new" && args.contains_key("request_id");
    // CAD-1568: a remote send keeps its caller-chosen `--message` id for
    // reconciliation. An `unknown` outcome — the response was lost after
    // the call was attempted — may have recorded the message anyway; the
    // note names the id and the readback so the caller reconciles by id
    // instead of resubmitting a possible duplicate. Definite refusals
    // (`rejected`) and pre-forward `busy` verdicts name their own remedy.
    let send_key = (verb == "message_send")
        .then(|| {
            args.get("message")
                .and_then(Value::as_str)
                .map(str::to_string)
        })
        .flatten();
    let channel_post_key = (verb == "channel_post")
        .then(|| {
            args.get("room")
                .and_then(Value::as_str)
                .map(str::to_string)
                .zip(
                    args.get("client_id")
                        .and_then(Value::as_str)
                        .map(str::to_string),
                )
        })
        .flatten();
    let stage_operation = args.get("operation") == Some(&json!("connected_effect"));
    let platform_key = (verb == "platform_call")
        .then(|| args.get("key").and_then(Value::as_str).map(str::to_string))
        .flatten();
    let app_action = matches!(
        args.get("tool").and_then(Value::as_str),
        Some("app_call" | "app_describe" | "app_skill" | "board_pending_actions")
    );
    let private_review_apply = verb == "platform_call"
        && args.get("operation").and_then(Value::as_str) == Some("call")
        && args.get("tool").and_then(Value::as_str) == Some("private_app_review_apply");
    // Retain only a validated caller-supplied ID after moving the request to
    // transport. Never build a pasteable command from a server error's text.
    let private_review_id = if private_review_apply {
        args.get("body")
            .and_then(|body| body.get("id"))
            .and_then(Value::as_str)
            .filter(|id| {
                id.strip_prefix("par_").is_some_and(|hex| {
                    hex.len() == 32 && hex.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
                })
            })
            .and_then(|id| <[u8; 36]>::try_from(id.as_bytes()).ok())
    } else {
        None
    };
    if verb == "platform_call" {
        use std::fmt::Write as _;

        let op = args
            .get("operation")
            .and_then(Value::as_str)
            .unwrap_or("call");
        let (mut line, show_tool) = match &command {
            Commands::App {
                action: AppAction::Describe { app: Some(app) },
            } => (
                format!(
                    "cadence app org={} operation=describe app={app:?}",
                    target.org
                ),
                false,
            ),
            Commands::App {
                action: AppAction::Describe { app: None },
            } => (
                format!("cadence app org={} operation=describe", target.org),
                false,
            ),
            Commands::App {
                action: AppAction::Call { app, operation, .. },
            } => (
                format!(
                    "cadence app org={} operation=call app={app:?} action={operation:?}",
                    target.org
                ),
                false,
            ),
            Commands::App {
                action: AppAction::Skill { app, skill },
            } => (
                format!(
                    "cadence app org={} operation=skill app={app:?} skill={skill:?}",
                    target.org
                ),
                false,
            ),
            Commands::App {
                action:
                    AppAction::Pending {
                        action: pending_sub,
                        status,
                        id,
                        conversation,
                    },
            } => {
                let (status, id, conversation) = match pending_sub {
                    Some(crate::cli::app::PendingAction::List {
                        status: s2,
                        id: i2,
                        conversation: c2,
                    }) => (
                        s2.or(*status),
                        i2.as_ref().or(id.as_ref()),
                        c2.as_ref().or(conversation.as_ref()),
                    ),
                    _ => (*status, id.as_ref(), conversation.as_ref()),
                };
                let mut summary = format!("cadence app org={} operation=pending", target.org);
                if let Some(status) = status {
                    write!(&mut summary, " status={}", status.as_str())
                        .expect("writing to a string cannot fail");
                }
                if let Some(id) = id {
                    write!(&mut summary, " id={id:?}").expect("writing to a string cannot fail");
                }
                if let Some(conversation) = conversation {
                    write!(&mut summary, " conversation={conversation:?}")
                        .expect("writing to a string cannot fail");
                }
                (summary, false)
            }
            _ => (
                format!("cadence platform org={} operation={op}", target.org),
                true,
            ),
        };
        if show_tool {
            if let Some(tool) = args.get("tool").and_then(Value::as_str) {
                write!(&mut line, " tool={tool}").expect("writing to a string cannot fail");
            }
        }
        if let Some(key) = platform_key.as_deref() {
            write!(&mut line, " request={key}").expect("writing to a string cannot fail");
        }
        if let Some(job_id) = args.get("jobId").and_then(Value::as_str) {
            write!(&mut line, " job={job_id}").expect("writing to a string cannot fail");
        }
        eprint_line(&line);
    }
    let deadline = std::time::Instant::now()
        .checked_add(std::time::Duration::from_secs(wake_timeout))
        .ok_or_else(|| Error::rejected("invalid wake timeout"))?;
    let edits_issue_text =
        verb == "issue_set" && issue_text::resolve(&target, &mut args, deadline, wake_timeout)?;
    let call = |verb: &str, args| {
        cadence_agent::remote_cli::call_verb(
            &target,
            verb,
            args,
            deadline,
            wake_timeout,
            eprint_line,
        )
    };
    let send = |args| call(verb, args);
    let result = match &command {
        Commands::Issue { action } if verb == issue_query::VERB => {
            issue_query::call(action, args, &target.org, send)
        }
        Commands::Issue {
            action: cadence_agent::issue::cli::IssueAction::ReviewAssignments(_),
        } => review_assignments::inspect(&args, call),
        Commands::Issue {
            action: cadence_agent::issue::cli::IssueAction::CancelReview(_),
        } => review_assignments::change(review_assignments::Change::Cancel, args, call),
        Commands::Issue {
            action: cadence_agent::issue::cli::IssueAction::RetryReview(_),
        } => review_assignments::change(review_assignments::Change::Retry, args, call),
        _ => send(args),
    };
    let out = match result {
        Ok(out) => out,
        Err(error) => {
            if edits_issue_text && error.code() == Some("invalid_request") {
                eprint_line(
                    "The server refused this edit. If this board predates CLI body editing, \
                     use the issue page's description editor or upgrade the board.",
                );
            }
            if verb == "issue_new" && error.kind() == "unknown" {
                if keyed_issue_create {
                    eprint_line(
                        "Issue creation was not confirmed. If the board supports retry IDs, \
                         repeat the same command with the same --request-id, unchanged \
                         arguments, and the same user and acting agent or human identity. \
                         If that identity is unavailable, inspect the board instead. \
                         Do not remove the ID after an unknown outcome.",
                    );
                } else {
                    eprint_line(
                        "Issue creation was not confirmed. Inspect the board before \
                         repeating the create; it may already have succeeded.",
                    );
                }
            }
            if let Some(id) = send_key.filter(|_| error.kind() == "unknown") {
                eprint_line(&format!(
                    "remote send `{id}` was not confirmed — it may or may not have \
                     been recorded. Reconcile before resubmitting: `cadence message \
                     read {id} --org {}` returns your durable message and its state. \
                     If nothing is recorded, retry `send` with the same --message {id} \
                     — the same id and content does not enqueue another message.",
                    target.org
                ));
            }
            if let Some((room, id)) = channel_post_key.filter(|_| error.kind() == "unknown") {
                eprint_line(&format!(
                    "remote channel post `{id}` to `{room}` was not confirmed — it may or \
                     may not have been recorded. Reconcile before resubmitting: `cadence \
                     channel read {room} --org {}` checks recent messages, or retry `channel \
                     post` with the same --id {id}, room and text — an identical retry \
                     deduplicates without double-posting.",
                    target.org
                ));
            }
            if let Some(key) = platform_key
                .as_deref()
                .filter(|_| error.kind() == "unknown")
                .filter(|_| stage_operation)
            {
                recovery_note(&format!(
                    "remote stage `{key}` on org `{}` was not confirmed — nothing runs \
                     without an owner's approval, and repeating the same `platform stage` \
                     with `--request {key}` replays the same staged action instead of \
                     staging a second one.",
                    target.org
                ));
            }
            if private_review_apply {
                if let Some(line) = private_review_id
                    .as_ref()
                    .and_then(|id| std::str::from_utf8(id).ok())
                    .filter(|_| error.kind() == "unknown")
                    .and_then(|id| {
                        let actor = cadence_agent::remote_cli::cli_actor();
                        private_review_reconcile_line(&target.org, id, actor.as_ref())
                    })
                {
                    recovery_note(&line);
                }
            } else if let Some(key) = platform_key
                .filter(|_| error.kind() == "unknown" && !stage_operation && !app_action)
            {
                recovery_note(&format!(
                    "remote platform call `{key}` on org `{}` was not confirmed — \
                     reconcile read-only with `cadence --org {} platform status --request {key}` \
                     before repeating; replaying `platform call` returns a recorded outcome, \
                     or starts and charges a new call if `{key}` was not recorded.",
                    target.org, target.org
                ));
            }
            let error = if matches!(
                verb,
                "agent_enroll_list" | "agent_enroll_approve" | "agent_enroll_revoke"
            ) {
                scope_hint(
                    error,
                    &cadence_agent::remote_cli::saved_capabilities(&target),
                    "audit.approve",
                    "cadence login --audit-approve",
                )
            } else {
                error
            };
            return remote_failure(error);
        }
    };
    answer::render(&command, &target, out, deadline, wake_timeout)
}

/// A raw stderr line, not part of the JSON error: its input must survive
/// copy/paste. The review ID has already been validated from the request.
fn private_review_reconcile_line(
    org: &str,
    id: &str,
    actor: Option<&cadence_agent::remote_cli::CliActor>,
) -> Option<String> {
    use cadence_agent::remote_cli::{valid_profile_id, CliActorMode};

    if org.is_empty()
        || !org
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"_-".contains(&b))
    {
        return None;
    }
    let (prefix, flag, profile) = match actor.map(|actor| (&actor.mode, actor.implicit_harness)) {
        Some((CliActorMode::Agent(profile), _)) if valid_profile_id(profile) => {
            ("", " --agent ", profile.as_str())
        }
        Some((CliActorMode::Agent(_), _)) => return None,
        Some((CliActorMode::Human, _)) => ("", " --as-human", ""),
        Some((CliActorMode::Assistant, false)) => ("CADENCE_CLI_ACTOR=assistant ", "", ""),
        // Turning an implicit harness into an explicit assistant would refuse
        // an enrolled CLI login that was allowed to send the original apply.
        Some((CliActorMode::Assistant, true)) | None => ("", "", ""),
    };
    Some(format!(
        "printf '%s\\n' '{{\"id\":\"{id}\"}}' | {prefix}cadence --org '{org}'{flag}{profile} \
         platform call private_app_review_reconcile --input -"
    ))
}

/// The connection acts a hosted org serves, named as the stable command a
/// refusal quotes. Every other `connection` action keeps the local custody
/// path and refuses on a hosted org rather than half-mapping to a relay
/// operation that does not exist.
fn connection_owner_verb(command: &Commands) -> Option<&'static str> {
    match command {
        Commands::Connection {
            action: ConnectionAction::Providers,
        } => Some("connection providers"),
        Commands::Connection {
            action: ConnectionAction::Ls,
        } => Some("connection ls"),
        Commands::Connection {
            action: ConnectionAction::Enroll { .. },
        } => Some("connection enroll"),
        Commands::Connection {
            action: ConnectionAction::Whatsapp { action },
        } => Some(match action {
            super::connection::WhatsappAction::Status { .. } => "connection whatsapp status",
            super::connection::WhatsappAction::Connect { .. } => "connection whatsapp connect",
            super::connection::WhatsappAction::Start { .. } => "connection whatsapp start",
            super::connection::WhatsappAction::Stop { .. } => "connection whatsapp stop",
            super::connection::WhatsappAction::Disconnect { .. } => {
                "connection whatsapp disconnect"
            }
            super::connection::WhatsappAction::Rescope { .. } => "connection whatsapp rescope",
        }),
        _ => None,
    }
}

pub(super) fn remote_failure(error: Error) -> Result<i32> {
    if error.kind() == "busy" && error.code() == Some("waking") {
        // The wake verdict is a nonzero status (75): print it through the
        // closed-consumer-tolerant writer so a closed stderr cannot turn
        // it into a panic that exits 0.
        eprint_line(&json!({"kind": "busy", "state": "waking"}).to_string());
        Ok(75)
    } else {
        Err(error)
    }
}

#[cfg(test)]
mod cad1946_hosted_gate_refusal_tests;
#[cfg(test)]
mod hosted_finish_acceptance;

#[cfg(test)]
mod tests;

#[cfg(test)]
mod read_contract_tests;

#[cfg(test)]
mod blob_download_tests;

#[cfg(test)]
mod support_tests {
    use super::support::support_receipt;
    use super::*;

    #[test]
    fn support_receipt_requires_complete_public_case() {
        let fixture: serde_json::Value = serde_json::from_str(include_str!(
            "../../tests/fixtures/agenticos/hosted-technical-support.json"
        ))
        .unwrap();
        let mut receipt = fixture["receipt"].clone();
        assert!(support_receipt(&receipt));
        receipt["id"] = json!("SUP-0123456789abcdef");
        assert!(!support_receipt(&receipt));
        receipt["id"] = json!("SUP-0123456789ABCDEF");
        receipt.as_object_mut().unwrap().remove("updatedAt");
        assert!(!support_receipt(&receipt));
    }
}
