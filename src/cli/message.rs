//! CAD-535: `cadence message` — moved verbatim from src/main.rs.

use super::*;

#[derive(Subcommand)]
pub(crate) enum MessageAction {
    /// Enqueue a message; returns once it is durable.
    ///
    /// `cadence message send <ALIAS> --text <body>`: the recipient is
    /// the positional alias and the body is `--text`, `-m` or `--file`.
    /// There are no email-style `--to`, `--subject`, `--body` or `--cc`
    /// flags.
    ///
    /// On a remote org (`--org <slug>`) the supported form is the durable
    /// enqueue only: `--message <id>` is required, and `--ready`/`--force`,
    /// `--nudge`, `--priority`/`--supersedes`, `--reply-to` and `--task`
    /// refuse. Read the outcome with `cadence message read <id> --org <slug>`.
    ///
    /// Multi-topic reports: open the body with a `SUBJECT: <topic>`
    /// line (a single-line pty body leads with `SUBJECT: <topic> —`)
    /// so the recipient can scan topics; there is no subject field.
    ///
    /// `cadence send` is the canonical spelling; this stays as a hidden
    /// alias for one release.
    #[command(hide = true)]
    Send {
        /// Agent alias or provider-native id.
        alias: String,
        /// Literal body.
        #[arg(short = 'm', long, conflicts_with = "file")]
        text: Option<String>,
        /// Read the body from a file.
        #[arg(long)]
        file: Option<PathBuf>,
        /// Idempotency key; retries with the same id+content dedupe.
        #[arg(long)]
        message: Option<String>,
        /// Route the result to another agent when the turn finishes.
        #[arg(long)]
        reply_to: Option<String>,
        /// Attach this delivery to a task — ad-hoc follow-up inside a
        /// job's delivery record.
        #[arg(long)]
        task: Option<String>,
        /// Claim `agent ready` for the target first — the flag IS the
        /// operator's explicit claim, fused with the send; the claim
        /// probes the pane and refuses a visibly busy one.
        /// No-op on non-pty endpoints.
        #[arg(long)]
        ready: bool,
        /// Force the ready claim past a busy probe verdict.
        #[arg(long, requires = "ready")]
        force: bool,
        /// Exact-current-turn guidance: verified PTY paste or native
        /// Codex/Pi input (requires a runtime turn guard). Owes no report;
        /// native acceptance is not application or kickoff completion.
        /// Idle/stale input is skipped, never replayed on the next turn.
        /// Live endpoint only; at most 500 chars;
        /// takes no `--reply-to` or `--task`.
        #[arg(long, conflicts_with_all = ["ready", "reply_to", "task", "priority", "supersedes"])]
        nudge: bool,
        #[command(flatten)]
        steer: SteerArgs,
        /// Hosted specialist delegation mode (`--org` only; refused for `master`).
        #[arg(long, value_enum)]
        mode: Option<RemoteSendMode>,
        /// Narrow a multi-app hosted specialist to one allowed app slug (`--org` only; refused for `master`).
        #[arg(long, value_name = "APP")]
        context_app: Option<String>,
    },
    /// Send and wait for the turn's terminal state. `cadence send --wait`
    /// is the canonical spelling; this stays as a hidden alias.
    #[command(hide = true)]
    Ask {
        alias: String,
        #[arg(long, conflicts_with = "file")]
        text: Option<String>,
        #[arg(long)]
        file: Option<PathBuf>,
        #[arg(long)]
        message: Option<String>,
        /// Route the result to another agent when the turn finishes.
        #[arg(long)]
        reply_to: Option<String>,
        /// Attach this delivery to a task — ad-hoc follow-up inside a
        /// job's delivery record.
        #[arg(long)]
        task: Option<String>,
        /// Claim `agent ready` for the target first — same operator
        /// claim as `send --ready`; no-op on non-pty endpoints.
        #[arg(long)]
        ready: bool,
        /// Force the ready claim past a busy probe verdict.
        #[arg(long, requires = "ready")]
        force: bool,
        /// Seconds to wait (max 600).
        #[arg(long, default_value_t = 120)]
        wait: u64,
    },
    /// Pull the stored body of a message in bounded windows of Unicode
    /// scalars — the read half of push/pull delivery (CAD-565). The
    /// pane notice names the message; this returns the text itself,
    /// `--offset` scalars in and at most `--limit` scalars per call
    /// (server-capped). Offsets count scalars, never bytes.
    Read {
        /// Message id.
        message: String,
        /// Start at this Unicode-scalar offset (0-based).
        #[arg(long, default_value_t = 0)]
        offset: u64,
        /// At most this many Unicode scalars per call.
        #[arg(long)]
        limit: Option<u64>,
    },
    /// Record an explicit acknowledgement for a submitted PTY message.
    /// The token is the `turn_id` `cadence self` prints — shown only
    /// to the agent's own pane or endpoint (CAD-375). With no message id
    /// and no `--token`, the daemon acks the caller's single running
    /// turn (CAD-880).
    Ack {
        /// Message id (a unique prefix of 8+ chars works); omit it and
        /// `--token` together to ack your single running turn.
        message: Option<String>,
        /// Submission token (pty-<generation>-<uuid>).
        #[arg(long)]
        token: Option<String>,
        /// Optional acknowledgement note.
        #[arg(long, conflicts_with = "file")]
        text: Option<String>,
        /// Read the note from a file (`-` reads stdin, capped at 4 MiB).
        #[arg(long)]
        file: Option<PathBuf>,
        /// CAD-1420: a bounded bootstrap JSON object read from a file
        /// (`-` reads stdin). Never passed as an argv value.
        #[arg(long = "bootstrap-file")]
        bootstrap_file: Option<PathBuf>,
    },
    /// Report the result of a submitted PTY message; completes it and
    /// routes to `reply_to` when set. With no message id and no `--token`,
    /// the daemon reports the caller's single running turn (CAD-880).
    Result {
        /// Message id (a unique prefix of 8+ chars works); omit it and
        /// `--token` together to report your single running turn.
        message: Option<String>,
        /// Submission token (pty-<generation>-<uuid>).
        #[arg(long)]
        token: Option<String>,
        /// Result text reported for the message.
        #[arg(long, conflicts_with = "file")]
        text: Option<String>,
        /// Read the result text from a file (`-` reads stdin, capped at
        /// 4 MiB).
        #[arg(long)]
        file: Option<PathBuf>,
        /// The commit this report produced — binds the message to an
        /// exact revision for `job verdict`.
        #[arg(long)]
        sha: Option<String>,
        /// A task report file (`cadence.report/2`, see `cadence report
        /// file`) whose frontmatter names kind and task. It is filed on
        /// the ticket first — a malformed report refuses the result —
        /// and the result text gains a `Report: <ID>/reports/<file>`
        /// line. A retry with the same file reuses the stored report.
        #[arg(long)]
        report: Option<PathBuf>,
    },
    /// Operator reconcile of an `unknown` message — the exit that keeps
    /// history. No turn token: `unknown` means the submission token is
    /// stale by definition. `interrupted` records that the outcome was
    /// never learned and routes nothing; `completed`/`failed` route
    /// `reply_to` exactly like a normal finish. Refused for any other
    /// current state.
    Reconcile {
        /// Message id (must currently be `unknown`).
        message: String,
        /// Terminal state to record: interrupted|completed|failed.
        #[arg(long, value_enum)]
        status: ReconcileStatus,
        /// Single-line note recorded with the reconcile event.
        #[arg(long)]
        note: Option<String>,
        /// Commit the operator states for a `completed` reconcile —
        /// bound exactly like a worker's `--sha`.
        #[arg(long)]
        sha: Option<String>,
    },
    /// List one recipient's messages. No body and no turn token —
    /// `message read` fetches the text. Unfinished rows are always
    /// included unless `--state` says otherwise; `--limit` caps the
    /// newest terminal rows (1–50, default 20). An agent may name only
    /// its own alias. `ls` is the same command.
    #[command(visible_alias = "ls")]
    List {
        /// Recipient alias. Same as `--to`.
        #[arg(value_name = "ALIAS", conflicts_with = "to")]
        alias: Option<String>,
        /// Recipient alias.
        #[arg(long)]
        to: Option<String>,
        /// Sender label: `operator`, or the sending agent's alias.
        #[arg(long)]
        from: Option<String>,
        /// Delivery source, such as `user`, `worker_result`, or `nudge`.
        #[arg(long)]
        source: Option<String>,
        /// Message state. Repeatable, or comma-separated.
        #[arg(long, value_delimiter = ',')]
        state: Vec<String>,
        /// Newest terminal rows to include (default 20, maximum 50).
        #[arg(long)]
        limit: Option<u64>,
        /// Terminal rows after this message id or unix timestamp.
        #[arg(long)]
        since: Option<String>,
        /// Accepted for list-grammar parity. Output is always JSON.
        #[arg(long)]
        json: bool,
    },
    /// Cancel a still-`queued` message — it is never delivered. A
    /// `reply_to` gets one `worker_notice` so a waiter isn't left
    /// hanging. Refused once a turn is claimed or terminal — a running
    /// turn is interrupted at the provider. Task-bound deliveries are
    /// refused: `job task cancel` owns that lifecycle.
    Cancel {
        /// Message id (must currently be `queued`).
        message: String,
        /// Who cancelled — recorded on the event and result.
        #[arg(long)]
        by: Option<String>,
        /// Why — recorded on the event, result and the routed notice.
        #[arg(long)]
        reason: Option<String>,
    },
}

pub(super) fn list_params(
    alias: Option<String>,
    to: Option<String>,
    from: Option<String>,
    source: Option<String>,
    state: Vec<String>,
    limit: Option<u64>,
    since: Option<String>,
) -> Result<Value> {
    let to = match (alias, to) {
        (Some(alias), None) | (None, Some(alias)) => alias,
        (None, None) => {
            return Err(Error::usage(
                "message list needs a recipient — `message ls <alias>` or \
                 `message ls --to <alias>`",
            ))
        }
        (Some(_), Some(_)) => {
            return Err(Error::usage(
                "message list takes the recipient once, as `<alias>` or `--to`",
            ))
        }
    };
    if to.is_empty() {
        return Err(Error::usage("message list needs a nonempty recipient"));
    }
    const STATES: &[&str] = &[
        "queued",
        "submitting",
        "running",
        "completed",
        "failed",
        "interrupted",
        "cancelled",
        "unknown",
        "available",
        "refused",
    ];
    for name in &state {
        if !STATES.contains(&name.as_str()) {
            return Err(Error::usage(format!(
                "message list --state '{name}' is unknown — one of {}",
                STATES.join(", ")
            )));
        }
    }
    if let Some(n) = limit {
        if !(1..=50).contains(&n) {
            return Err(Error::usage("message list --limit must be from 1 to 50"));
        }
    }
    let mut params = json!({"to": to, "limit": limit.unwrap_or(20)});
    if let Some(from) = from {
        if from.is_empty() {
            return Err(Error::usage("message list --from must be nonempty"));
        }
        params["from"] = json!(from);
    }
    if let Some(source) = source {
        if source.is_empty() {
            return Err(Error::usage("message list --source must be nonempty"));
        }
        params["source"] = json!(source);
    }
    if !state.is_empty() {
        params["state"] = json!(state);
    }
    if let Some(since) = since {
        params["since"] = json!(since);
    }
    Ok(params)
}

pub(super) fn run(state_dir: PathBuf, action: MessageAction) -> Result<i32> {
    let (result, pending) = match action {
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
            if mode.is_some() || context_app.is_some() {
                return Err(Error::usage(
                    "--mode and --context-app apply only to hosted specialist sends (`--org <slug>`); nothing was sent",
                ));
            }
            send_message(
                &state_dir, &alias, text, file, message, reply_to, ready, force, task, nudge, steer,
            )?
        }
        MessageAction::List {
            alias,
            to,
            from,
            source,
            state,
            limit,
            since,
            json: _,
        } => (
            client::rpc_relay(
                &state_dir,
                "message_list",
                list_params(alias, to, from, source, state, limit, since)?,
            )?,
            false,
        ),
        MessageAction::Read {
            message,
            offset,
            limit,
        } => (
            client::rpc_relay(
                &state_dir,
                "message_read",
                json!({"message": message, "offset": offset, "limit": limit}),
            )?,
            false,
        ),
        MessageAction::Ack {
            message,
            token,
            text,
            file,
            bootstrap_file,
        } => {
            if message.is_some() != token.is_some() {
                return Err(Error::rejected(
                    "message ack needs both the message id and its --token, or neither \
                     (neither acks your own single running turn)",
                ));
            }
            let text = read_result_body(text, file, false)?;
            let mut params = json!({"kind": "ack", "text": text});
            if let Some(path) = bootstrap_file {
                let raw = read_body_capped(None, Some(path), 64 << 10)?;
                let object: Value = serde_json::from_str(&raw)
                    .map_err(|_| Error::rejected("bootstrap file must be a JSON object"))?;
                params["bootstrap"] = object;
            }
            if let Some(m) = message {
                params["message"] = json!(m);
            }
            if let Some(t) = token {
                params["token"] = json!(t);
            }
            (
                client::rpc_relay(&state_dir, "message_report", params)?,
                false,
            )
        }
        MessageAction::Result {
            message,
            token,
            text,
            file,
            sha,
            report,
        } => run_result(&state_dir, message, token, text, file, sha, report)?,
        MessageAction::Reconcile {
            message,
            status,
            note,
            sha,
        } => (
            client::rpc_relay(
                &state_dir,
                "message_reconcile",
                json!({"message": message, "status": status.as_str(),
                       "note": note, "sha": sha}),
            )?,
            false,
        ),
        // Same `by` convention as reconcile: the cadence alias
        // when an agent cancels, "operator" otherwise.
        MessageAction::Cancel {
            message,
            by,
            reason,
        } => (
            client::rpc_relay(
                &state_dir,
                "message_cancel",
                json!({"message": message, "reason": reason,
                       "by": by.or_else(|| std::env::var("CADENCE_ALIAS").ok())}),
            )?,
            false,
        ),
        MessageAction::Ask {
            alias,
            text,
            file,
            message,
            reply_to,
            task,
            ready,
            force,
            wait,
        } => {
            let body = read_body(text, file)?;
            // Same flag semantics as send: --ready IS the claim,
            // and the claim probes the pane unless --force.
            if ready {
                let show = client::rpc(&state_dir, "agent_show", json!({"alias": alias}))?;
                let agent = &show["agent"];
                if registry::ready_gate(
                    agent["provider"].as_str().unwrap_or_default(),
                    agent["endpoint_kind"].as_str().unwrap_or_default(),
                ) {
                    let by = std::env::var("CADENCE_ALIAS").ok();
                    client::rpc_relay(
                        &state_dir,
                        "agent_ready",
                        json!({"alias": alias, "by": by, "force": force}),
                    )?;
                }
            }
            let result = client::rpc_relay(
                &state_dir,
                "agent_ask",
                json!({"alias": alias, "text": body,
                       "message": message, "reply_to": reply_to,
                       "task": task, "wait": wait}),
            )?;
            let state = result
                .get("state")
                .and_then(Value::as_str)
                .unwrap_or_default();
            let pending = matches!(state, "queued" | "submitting" | "running");
            (result, pending)
        }
    };
    print_json(&result);
    Ok(if pending { 2 } else { 0 })
}

/// Shared `message result` / `done` report path (CAD-880): exactly one
/// of `--text`/`--file` carries the body; the id and token travel only
/// when both are given, otherwise the daemon resolves the caller's
/// single running turn from the connection itself.
#[allow(clippy::too_many_arguments)]
pub(super) fn run_result(
    state_dir: &Path,
    message: Option<String>,
    token: Option<String>,
    text: Option<String>,
    file: Option<PathBuf>,
    sha: Option<String>,
    report: Option<PathBuf>,
) -> Result<(Value, bool)> {
    if message.is_some() != token.is_some() {
        return Err(Error::rejected(
            "message result needs both the message id and its --token, or neither \
             (neither reports your own single running turn)",
        ));
    }
    let text = read_result_body(text, file, true)?.unwrap();
    let text = match report {
        Some(path) => match report_result_text(
            state_dir,
            message.as_deref(),
            token.as_deref(),
            text,
            sha.as_deref(),
            path,
        )? {
            ReportReady::Send(text) => text,
            // An already-reported turn resolves no default — the stored
            // outcome is the retry's answer; nothing more is sent.
            ReportReady::Done(out) => return Ok((out, false)),
        },
        None => text,
    };
    let mut params = json!({"kind": "result", "text": text, "sha": sha});
    if let Some(m) = message {
        params["message"] = json!(m);
    }
    if let Some(t) = token {
        params["token"] = json!(t);
    }
    Ok((
        client::rpc_relay(state_dir, "message_report", params)?,
        false,
    ))
}
