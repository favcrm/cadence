//! Hosted send, message, inbox and channel requests.

use std::path::PathBuf;

use serde_json::{json, Map, Value};

use super::{
    read_body_capped, unavailable, unsupported, Built, ChannelAction, Ctx, Error, InboxAction,
    MessageAction, RemoteSendMode, Result, SteerArgs, Uuid,
};

pub(super) fn build(action: &MessageAction, ctx: &Ctx<'_>) -> Result<Built> {
    let mut args = Map::new();
    let verb = match action {
        MessageAction::Read {
            message,
            offset,
            limit,
        } => {
            args.insert("message".into(), json!(message));
            if *offset != 0 {
                args.insert("offset".into(), json!(offset));
            }
            if let Some(n) = limit {
                args.insert("limit".into(), json!(n));
            }
            "message_read"
        }
        MessageAction::Send {
            alias,
            text,
            file,
            message,
            reply_to,
            task,
            ready,
            force,
            nudge,
            steer,
            mode,
            context_app,
        } => {
            return remote_send_args(
                alias,
                text,
                file,
                message,
                reply_to,
                task,
                *ready,
                *force,
                *nudge,
                steer,
                *mode,
                context_app,
            )
            .map(|args| ("message_send", args));
        }
        _ => return Err(unavailable(ctx.command_path)),
    };
    Ok((verb, args))
}

pub(super) struct SendArgs<'a> {
    pub(super) alias: &'a Option<String>,
    pub(super) to: &'a Option<String>,
    pub(super) text: &'a Option<String>,
    pub(super) file: &'a Option<PathBuf>,
    pub(super) message: &'a Option<String>,
    pub(super) reply_to: &'a Option<String>,
    pub(super) task: &'a Option<String>,
    pub(super) ready: &'a bool,
    pub(super) force: &'a bool,
    pub(super) nudge: &'a bool,
    pub(super) steer: &'a SteerArgs,
    pub(super) wait: &'a Option<u64>,
    pub(super) mode: &'a Option<RemoteSendMode>,
    pub(super) context_app: &'a Option<String>,
}

// CAD-1568: `cadence send` and `cadence message send` map to
// `message_send`. The remote send is a durable hosted enqueue:
// `--message` (the caller-chosen stable id) is REQUIRED so a lost
// reply can be reconciled by id instead of re-delivering blindly.
// The local-endpoint surfaces (`--ready`/`--force`/`--nudge`),
// local routing (`--reply-to`, `--task`) and the steering flags
// (`--priority`/`--supersedes`, an operator-or-PM gate the remote
// caller cannot satisfy) are refused before a request exists —
// never silently dropped onto the wire.
pub(super) fn send(input: SendArgs<'_>) -> Result<Built> {
    let SendArgs {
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
    } = input;
    if wait.is_some() {
        return Err(unsupported(
            "send",
            "--wait",
            "a remote send is a durable enqueue; read the outcome with `message read`",
        ));
    }
    let recipient = alias.as_deref().or(to.as_deref()).unwrap_or_default();
    remote_send_args(
        recipient,
        text,
        file,
        message,
        reply_to,
        task,
        *ready,
        *force,
        *nudge,
        steer,
        *mode,
        context_app,
    )
    .map(|args| ("message_send", args))
}

pub(super) struct InboxArgs<'a> {
    pub(super) alias: &'a Option<String>,
    pub(super) action: &'a Option<InboxAction>,
    pub(super) peek: &'a bool,
    pub(super) after: &'a Option<i64>,
    pub(super) wait: &'a u64,
    pub(super) follow: &'a bool,
    pub(super) reader: &'a Option<String>,
    pub(super) exec: &'a Option<Vec<String>>,
    pub(super) exec_retry_ms: &'a u64,
    pub(super) exec_timeout_ms: &'a u64,
    pub(super) exec_max_failures: &'a u32,
}

pub(super) fn inbox(input: InboxArgs<'_>) -> Result<Built> {
    let mut args = Map::new();
    let verb = match input {
        InboxArgs {
            alias,
            action: None,
            peek,
            after,
            wait,
            follow,
            reader,
            exec,
            exec_retry_ms,
            exec_timeout_ms,
            exec_max_failures,
        } => {
            // A remote inbox read is one bounded peek/drain. `--follow`
            // and `--exec` are local streaming/exec surfaces — never sent.
            if *follow || exec.is_some() {
                return Err(unsupported(
                    "inbox",
                    "--follow or --exec",
                    "the remote read is one bounded peek, not a stream or a runner",
                ));
            }
            if !*peek {
                return Err(unsupported(
                    "inbox",
                    "drain a mailbox",
                    "a remote inbox read never consumes — pass --peek explicitly",
                ));
            }
            if *wait != 0 {
                return Err(unsupported(
                    "inbox",
                    "--wait",
                    "the remote peek returns immediately",
                ));
            }
            for (flag, present) in [
                ("--exec-retry-ms", *exec_retry_ms != 1000),
                ("--exec-timeout-ms", *exec_timeout_ms != 120_000),
                ("--exec-max-failures", *exec_max_failures != 5),
            ] {
                if present {
                    return Err(unsupported(
                        "inbox",
                        flag,
                        "it tunes the local --exec runner that never runs remotely",
                    ));
                }
            }
            let Some(alias) = alias else {
                return Err(unsupported(
                    "inbox",
                    "omit the alias",
                    "the remote route needs arguments.alias",
                ));
            };
            args.insert("alias".into(), json!(alias));
            if let Some(n) = after {
                args.insert("after".into(), json!(n));
            }
            if let Some(r) = reader {
                args.insert("reader".into(), json!(r));
            }
            "message_inbox"
        }
        InboxArgs {
            alias,
            action:
                Some(InboxAction::Ack {
                    alias: ack_alias,
                    seqs,
                    through,
                    reader,
                    reset,
                }),
            peek,
            after,
            wait,
            follow,
            reader: outer_reader,
            exec,
            exec_retry_ms,
            exec_timeout_ms,
            exec_max_failures,
        } => {
            if alias.is_some()
                || *peek
                || after.is_some()
                || *wait != 0
                || *follow
                || outer_reader.is_some()
                || exec.is_some()
                || *exec_retry_ms != 1000
                || *exec_timeout_ms != 120_000
                || *exec_max_failures != 5
            {
                return Err(unsupported(
                    "inbox ack",
                    "streaming, polling, or outer inbox flags",
                    "remote `inbox ack` only accepts the target alias, seqs / --through, and --reader",
                ));
            }
            if *reset {
                return Err(unsupported(
                    "inbox ack",
                    "--reset",
                    "remote inbox ack cannot reset a local daemon reader cursor",
                ));
            }
            let ack_alias = ack_alias.trim();
            if ack_alias.is_empty() {
                return Err(Error::rejected(
                    "remote `inbox ack` needs a non-empty recipient alias — nothing was sent",
                ));
            }
            if seqs.is_empty() && through.is_none() {
                return Err(Error::rejected(
                    "`cadence inbox ack` needs at least one seq — `inbox ack <alias> <seq>...` or `--through <seq>`",
                ));
            }
            if seqs.len() > 100 || seqs.iter().any(|&seq| seq <= 0) {
                return Err(Error::rejected(
                    "remote `inbox ack` seqs must be 1..=100 positive sequence numbers — nothing was sent",
                ));
            }
            if let Some(t) = through {
                if *t <= 0 {
                    return Err(Error::rejected(
                        "remote `inbox ack` `--through` must be a positive sequence number — nothing was sent",
                    ));
                }
                args.insert("through".into(), json!(t));
            }
            if !seqs.is_empty() {
                args.insert("seqs".into(), json!(seqs));
            }
            if let Some(r) = reader {
                let trimmed = r.trim();
                if trimmed.is_empty() || r.len() > 64 {
                    return Err(Error::rejected(
                        "remote `inbox ack` `--reader` must be 1..=64 bytes — nothing was sent",
                    ));
                }
                args.insert("reader".into(), json!(trimmed));
            }
            args.insert("alias".into(), json!(ack_alias));
            "message_ack"
        }
    };
    Ok((verb, args))
}

/// CAD-1568 / CAD-3188: `send`/`message send` → `message_send` arguments.
/// Passes `{alias, text, message}` plus optional hosted specialist controls
/// `{mode, context_app}`, minus every local-only surface that cannot ride the
/// remote envelope faithfully. Sender identity lives only in the verified
/// envelope; no flag in this build may name a sender or a role.
#[allow(clippy::too_many_arguments)]
fn remote_send_args(
    recipient: &str,
    text: &Option<String>,
    file: &Option<std::path::PathBuf>,
    message: &Option<String>,
    reply_to: &Option<String>,
    task: &Option<String>,
    ready: bool,
    force: bool,
    nudge: bool,
    steer: &SteerArgs,
    mode: Option<RemoteSendMode>,
    context_app: &Option<String>,
) -> Result<serde_json::Map<String, Value>> {
    if ready || force {
        return Err(unsupported(
            "send",
            "--ready/--force",
            "they claim a local pane — the remote send is a durable hosted enqueue",
        ));
    }
    if nudge {
        return Err(unsupported(
            "send",
            "--nudge",
            "mid-turn steering pastes into a local endpoint; a remote send is a queued message",
        ));
    }
    if steer.priority.is_some() || !steer.supersedes.is_empty() {
        return Err(unsupported(
            "send",
            "--priority/--supersedes",
            "steering ranks need the local operator-or-PM gate, which a remote call never carries",
        ));
    }
    if reply_to.is_some() {
        return Err(unsupported(
            "send",
            "--reply-to",
            "the remote send has no result-routing surface — read the outcome with \
             `cadence message read <id> --org <org>`",
        ));
    }
    if task.is_some() {
        return Err(unsupported(
            "send",
            "--task",
            "a remote send cannot bind to a local job task",
        ));
    }
    let Some(id) = message.as_deref().map(str::trim).filter(|m| !m.is_empty()) else {
        return Err(Error::rejected(
            "remote `send` needs an explicit --message <id> — a stable caller-chosen id is \
             the reconciliation key if the reply is lost. Pick one (1-64 lowercase letters, \
             digits or hyphens, not starting with '-', never `sys-*`) and reuse it to retry \
             this exact send; nothing was sent",
        ));
    };
    let id = cadence_agent::proto::identifier(id, "--message")?;
    if id.starts_with(cadence_agent::proto::DAEMON_MESSAGE_PREFIX) {
        return Err(Error::rejected(
            "--message may not start with `sys-` — that prefix is daemon-reserved; \
             pick another id",
        ));
    }
    if recipient.trim().is_empty() {
        return Err(Error::rejected(
            "remote `send` needs a recipient alias — nothing was sent",
        ));
    }
    if recipient.trim().eq_ignore_ascii_case("master") && (mode.is_some() || context_app.is_some())
    {
        return Err(Error::rejected(
            "remote `send` `--mode` and `--context-app` apply only to hired specialist aliases, not `master` — nothing was sent",
        ));
    }
    let normalized_context_app = match context_app.as_deref() {
        Some(raw) => {
            let trimmed = raw.trim();
            if trimmed.is_empty()
                || trimmed.len() > 128
                || trimmed.bytes().any(|b| b.is_ascii_control())
            {
                return Err(Error::rejected(
                    "remote `send` `--context-app` must be 1..=128 non-control bytes — nothing was sent",
                ));
            }
            Some(trimmed.to_string())
        }
        None => None,
    };
    // Body: `--text` verbatim, or a client-side file/stdin read bounded by
    // the daemon's enqueue cap — a hosted caller has no file access, and an
    // oversized body is refused whole rather than truncated (no silent cut).
    let body = read_body_capped(
        text.clone(),
        file.clone(),
        cadence_agent::store::ENQUEUE_BYTES as u64,
    )?;
    if body.len() > cadence_agent::store::ENQUEUE_BYTES {
        return Err(Error::rejected(
            "message body exceeds the enqueue cap — trim it; nothing was sent",
        ));
    }
    if body.trim().is_empty() {
        return Err(Error::rejected(
            "message body is empty — pass --text or --file; nothing was sent",
        ));
    }
    let mut args = serde_json::Map::new();
    args.insert("alias".into(), json!(recipient));
    args.insert("text".into(), json!(body));
    args.insert("message".into(), json!(id));
    if let Some(m) = mode {
        args.insert("mode".into(), json!(m.as_str()));
    }
    if let Some(app) = normalized_context_app {
        args.insert("context_app".into(), json!(app));
    }
    Ok(args)
}

pub(super) fn channel(action: &ChannelAction) -> Result<Built> {
    fn bounded(value: &str, max: usize, label: &str) -> Result<String> {
        let trimmed = value.trim();
        if trimmed.is_empty()
            || trimmed.len() > max
            || trimmed.bytes().any(|b| b.is_ascii_control())
        {
            return Err(Error::rejected(format!(
                "remote `channel` {label} must be 1..={max} non-control bytes — nothing was sent"
            )));
        }
        Ok(trimmed.to_string())
    }
    let mut args = Map::new();
    let verb = match action {
        ChannelAction::Ls => "channel_list",
        ChannelAction::Read {
            room,
            before,
            limit,
        } => {
            args.insert("room".into(), json!(bounded(room, 128, "room id")?));
            if let Some(cursor) = before {
                args.insert(
                    "before".into(),
                    json!(bounded(cursor, 512, "`--before` cursor")?),
                );
            }
            if let Some(n) = limit {
                if !(1..=100).contains(n) {
                    return Err(Error::rejected(
                        "remote `channel read` `--limit` must be 1 to 100 — nothing was sent",
                    ));
                }
                args.insert("limit".into(), json!(n));
            }
            "channel_read"
        }
        ChannelAction::Post {
            room,
            text,
            client_id,
        } => {
            args.insert("room".into(), json!(bounded(room, 128, "room id")?));
            if text.trim().is_empty() {
                return Err(Error::rejected(
                    "remote `channel post` body cannot be empty — nothing was sent",
                ));
            }
            if text.len() > 16_000 {
                return Err(Error::rejected(
                    "remote `channel post` body exceeds the 16000 byte limit — nothing was sent",
                ));
            }
            let id = match client_id.as_deref() {
                Some(raw) => bounded(raw, 128, "`--id`")?,
                None => format!("chn-{}", Uuid::new_v4()),
            };
            args.insert("body".into(), json!(text));
            args.insert("client_id".into(), json!(id));
            "channel_post"
        }
    };
    Ok((verb, args))
}
