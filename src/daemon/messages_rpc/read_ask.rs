//! Read, list, ask, and answer RPC handlers split out from `messages_rpc`.

use super::{known_message_state, *};
use crate::adapter::ProviderAdapter;
use crate::peer::PeerTies;

impl Shared {
    /// `message read` — the pull half of CAD-565's push/pull delivery:
    /// the stored body in bounded windows of Unicode scalars, never
    /// bytes. An agent caller reads only its own mail (the caller
    /// rule); the operator and unattributed readers pass, exactly as
    /// on the inbox drain (CAD-480).
    pub(in crate::daemon) fn rpc_message_read(
        self: &Arc<Self>,
        params: &Value,
        peer_pid: u32,
    ) -> Result<Value> {
        reject_identity_fields(params, "message_read")?;
        let id = required_str(params, "message")?;
        let scope = self.project_scope(peer_pid, "message read")?;
        let private_denials = if scope.is_some() {
            Some(self.private_job_denials_for_read(params, None, None, peer_pid)?)
        } else {
            None
        };
        let message = self
            .store
            .message(id)?
            .ok_or_else(|| Error::rejected(format!("No such message '{id}'")))?;
        if scope.is_some() {
            let task_issues = match message.task_id.as_deref() {
                Some(task) => self.store.task_issue_bindings(&[task])?,
                None => Default::default(),
            };
            if !crate::daemon::identity::scope_allows_message(&scope, &message, &task_issues)
                || private_denials
                    .as_ref()
                    .is_some_and(|denied| denied.hides_message(&message))
            {
                return Err(Error::rejected(format!("No such message '{id}'")));
            }
        }
        if message.source == "app_run_dispatch" {
            match self.connection_caller(peer_pid)? {
                caller_rule::Who::Operator => {}
                _ => {
                    return Err(Error::rejected(format!("No such message '{id}'")));
                }
            }
        }
        // CAD-1853: a routed cloud reply lives in the body of a
        // `worker_result` on the invoker's ordinary alias. The projection
        // binds those rows to the UIDs the delivery carried; the body reader
        // asks the same policy, or it reads what `agent_show` withholds.
        if !self.may_read_cloud_row(
            peer_pid,
            &message.alias,
            &message.id,
            message.sender_uid.as_deref(),
            message.recipient_uid.as_deref(),
        )? {
            if scope.is_some() {
                return Err(Error::rejected(format!("No such message '{id}'")));
            }
            return Err(Error::rejected(
                "message_read refused: this message carries another source's cloud \
                 result and is readable only by its sender, its recipient or the \
                 operator",
            ));
        }
        if let caller_rule::Who::Agent(caller) = self.connection_caller(peer_pid)? {
            if !self.store.agent_reads_message(&message, &caller)? {
                return Err(Error::rejected(format!("No such message '{id}'")));
            }
        }
        // CAD-1380 target-side privacy: a member assistant's stored message is
        // readable only by the operator or that assistant itself. An unproven
        // caller is refused, never served the body.
        if self.store.assistant_for_alias(&message.alias)?.is_some() {
            match self.connection_caller(peer_pid)? {
                caller_rule::Who::Operator => {}
                caller_rule::Who::Agent(caller) if caller == message.alias => {}
                _ => {
                    return Err(Error::rejected(format!("No such message '{id}'")));
                }
            }
        }
        let offset = optional_u64(params, "offset").unwrap_or(0) as usize;
        let limit = optional_u64(params, "limit")
            .unwrap_or(MESSAGE_READ_LIMIT as u64)
            .min(MESSAGE_READ_LIMIT as u64) as usize;
        let total = message.body.chars().count();
        let text: String = message.body.chars().skip(offset).take(limit).collect();
        // CAD-802: the verified App hint as receipt metadata — the
        // pulled text stays exactly the stored body (offsets stable).
        // A hint that cannot be re-proved is null, never an error.
        let app_context = self
            .store
            .message_app(&message.id)
            .ok()
            .flatten()
            .unwrap_or(Value::Null);
        if let Some(previous) = &private_denials {
            if self.project_scope(peer_pid, "message read")? != scope
                || self.private_job_denials_for_read(params, None, None, peer_pid)? != *previous
            {
                return Err(Error::rejected(
                    "message read refused: reader access changed",
                ));
            }
        }
        Ok(json!({
            "message": message.id,
            "text": text,
            "offset": offset,
            "limit": limit,
            "chars_total": total,
            "truncated": offset + text.chars().count() < total,
            "app_context": app_context,
        }))
    }

    /// `message list` — ids and state for one recipient. No body, result,
    /// error, or turn token. An agent lists only its own alias. An
    /// unproven caller is refused. App-owned rows are included only for
    /// an operator, and still without their body.
    pub(in crate::daemon) fn rpc_message_list(
        self: &Arc<Self>,
        params: &Value,
        peer_pid: u32,
    ) -> Result<Value> {
        reject_identity_fields(params, "message_list")?;
        let to = required_str(params, "to")?;
        let alias = self.resolve_alias(to)?;
        let who = self.connection_caller(peer_pid)?;
        admit_message_list(&who, &alias)?;
        let scope = self.project_scope(peer_pid, "message list")?;
        let private_denials = if scope.is_some() {
            Some(self.private_job_denials_for_read(params, None, None, peer_pid)?)
        } else {
            None
        };
        let allowed_issues = scope.as_ref().map(|(readable, issues)| {
            issues
                .iter()
                .filter(|(_, project)| readable.contains(*project))
                .map(|(issue, _)| issue.as_str())
                .collect::<Vec<_>>()
        });
        let states = match params.get("state") {
            None | Some(Value::Null) => Vec::new(),
            Some(Value::Array(items)) => items
                .iter()
                .map(|item| {
                    item.as_str()
                        .filter(|state| known_message_state(state))
                        .map(str::to_string)
                        .ok_or_else(|| {
                            Error::rejected(format!(
                                "state must be one of {}",
                                KNOWN_MESSAGE_STATES.join(", ")
                            ))
                        })
                })
                .collect::<Result<Vec<_>>>()?,
            Some(_) => return Err(Error::rejected("state must be an array of message states")),
        };
        let from = optional_str(params, "from");
        let source = optional_str(params, "source");
        if from.is_some_and(|value| value.is_empty())
            || source.is_some_and(|value| value.is_empty())
        {
            return Err(Error::rejected(
                "from and source, when set, must be nonempty",
            ));
        }
        let since = optional_str(params, "since").map(str::to_string);
        let limit = match optional_u64(params, "limit") {
            None => MESSAGE_LIST_LIMIT_DEFAULT,
            Some(n) if (1..=MESSAGE_LIST_LIMIT_MAX).contains(&n) => n as usize,
            Some(_) => {
                return Err(Error::rejected(format!(
                    "limit must be 1 to {MESSAGE_LIST_LIMIT_MAX}"
                )))
            }
        };
        let include_app = matches!(who, caller_rule::Who::Operator);
        let page = self.store.message_index(
            &alias,
            &store::MessageIndexQuery {
                states: &states,
                from,
                source,
                since: since.as_deref(),
                limit,
                include_app,
                allowed_issues: allowed_issues.as_deref(),
                denied_tasks: private_denials.as_ref().map(|denied| &denied.tasks),
                denied_issues: private_denials.as_ref().map(|denied| &denied.issues),
                exclude_cloud: private_denials
                    .as_ref()
                    .is_some_and(|denied| denied.exclude_cloud),
            },
        )?;
        let messages = page
            .rows
            .iter()
            .map(|row| {
                let mut value = row.to_json();
                if scope.is_some() {
                    let fields = value.as_object_mut().expect("message index is an object");
                    // `id` is the continuation handle. The table-global sequence
                    // exposes activity in unrelated mailboxes and is not needed.
                    fields.remove("seq");
                    fields.remove("reply_to");
                }
                value
            })
            .collect::<Vec<_>>();
        if let Some(previous) = &private_denials {
            if self.project_scope(peer_pid, "message list")? != scope
                || self.private_job_denials_for_read(params, None, None, peer_pid)? != *previous
            {
                return Err(Error::rejected(
                    "message list refused: reader access changed",
                ));
            }
        }
        Ok(json!({
            "alias": alias,
            "messages": messages,
            "limit": limit,
            "omitted": page.omitted,
            "truncated": page.omitted > 0,
        }))
    }

    /// Send and wait for the message's terminal state, bounded by `wait`.
    pub(in crate::daemon) fn rpc_ask(
        self: &Arc<Self>,
        params: &Value,
        peer_pid: u32,
    ) -> Result<Value> {
        let wait = optional_u64(params, "wait").unwrap_or(120).min(600);
        let result = self.rpc_send_from(params, peer_pid)?;
        let message = result["message"].as_str().unwrap_or_default().to_string();
        let deadline = Instant::now() + Duration::from_secs(wait);
        loop {
            let stored = self
                .store
                .message(&message)?
                .ok_or_else(|| Error::internal("Message vanished"))?;
            if is_terminal(&stored.state) || Instant::now() >= deadline {
                return Ok(stored.to_json());
            }
            self.changed
                .wait_until(Instant::now() + Duration::from_millis(250));
        }
    }

    /// The live adapter for an alias, when an actor owns one.
    pub(in crate::daemon) fn adapter_for(&self, alias: &str) -> Result<Arc<dyn ProviderAdapter>> {
        self.lifecycle
            .lock()
            .unwrap()
            .agents
            .get(alias)
            .and_then(|ctl| ctl.adapter.lock().unwrap().clone())
            .ok_or_else(|| {
                // A mailbox never has an adapter — name its real verb.
                if self
                    .store
                    .agent(alias)
                    .map(|a| !registry::has_actor(&a.provider, &a.endpoint_kind))
                    .unwrap_or(false)
                {
                    Error::rejected(format!(
                        "Agent '{alias}' is an inbox — no live endpoint; \
                         `cadence inbox {alias}` drains the queue"
                    ))
                } else {
                    Error::rejected("Agent has no live endpoint (not running?)")
                }
            })
    }

    /// The caller's derived identity for pane-attention verbs
    /// (`answer`), from three signals: `/proc` ancestry from the
    /// `SO_PEERCRED` pid (a pid that descends from an agent's pane root
    /// IS that agent — the one unforgeable signal), the pane's own
    /// `CADENCE_ALIAS` env the peer still carries (a `setsid` detach
    /// keeps it), and a shared pty via fd targets (detach keeps stdio).
    /// The last two are caller-choosable, which is safe here because
    /// they only narrow (see `src/peer.rs`, CAD-276). The signals are
    /// [`PeerTies`] — the one rule the
    /// board's write identity shares (CAD-263). A pane must never act
    /// on its own pane state: a worker that can reach the socket could
    /// otherwise self-sanction the very decision the menu exists to
    /// gate.
    ///
    /// Deterministic: the target's pane is checked first — self-refusal
    /// never loses to map order — then the others sorted by alias.
    /// Fails closed: the fleet map itself must load (a store error is
    /// a refusal, never an empty map that skips the self-check), and a
    /// caller whose ancestry cannot be fully walked is never stamped
    /// `operator` — while the target's pane is alive the ambiguity is
    /// a refusal, after it is gone the stamp is `unknown`. `operator`
    /// requires positive terminal evidence — the peer holding a pty
    /// that is no pane's; a fully detached caller (no ancestry hit, no
    /// env alias, no tty) matches nothing and is honestly `unknown`.
    /// Returns `(by, by_kind)`; callers record `claimed_by` separately
    /// when the supplied `by` disagrees.
    pub(in crate::daemon) fn derived_caller(
        &self,
        alias: &str,
        peer_pid: u32,
        verb: &str,
    ) -> Result<(String, &'static str)> {
        // Pane rows checked against their recorded start (CAD-385): a
        // reused pid is dropped — no tie, no stamp — and an unproven
        // row still narrows (the self-check) but never stamps.
        let panes = crate::peer::AgentPids::classify(self.store.pty_pane_pids()?);
        let peer = PeerTies::probe(peer_pid);
        if let Some(target) = panes.get(alias) {
            if peer.tied_to(alias, target.pid()) {
                return Err(Error::rejected(format!(
                    "a pane cannot {verb} its own pane — the caller is tied \
                     to the target's pane process",
                )));
            }
        }
        if let Some(row) = panes
            .unproven()
            .find(|row| row.alias() != alias && peer.tied_to(row.alias(), row.pid()))
        {
            return Err(Error::rejected(format!(
                "cannot derive the caller for `{verb}`: {}",
                crate::peer::unproven_row(row.alias(), row.pid())
            )));
        }
        let live = panes.live();
        let others = live
            .iter()
            .filter(|(_, a)| a.as_str() != alias)
            .map(|(pane_pid, a)| (a.as_str(), *pane_pid));
        if let Some(agent) = peer.agents(others).into_iter().next() {
            return Ok((agent, "agent"));
        }
        // `/proc/<pid>` is a directory — `read_link` on it is always
        // EINVAL, so liveness is a `metadata` existence check.
        let target_alive = panes
            .get(alias)
            .is_some_and(|row| std::fs::metadata(format!("/proc/{}", row.pid())).is_ok());
        unmatched_caller(peer.walked(), target_alive, peer.on_tty(), verb)
    }

    /// `agent answer`: one menu-choice keystroke to a pane currently
    /// probing `approval_menu` — the adapter re-probes and refuses
    /// anything else, so the key can never land in a prompt or a
    /// running turn. Records `approval_answered` with who answered
    /// and the menu line the answer went to.
    pub(in crate::daemon) fn rpc_answer(
        self: &Arc<Self>,
        params: &Value,
        peer_pid: u32,
    ) -> Result<Value> {
        let alias = self.resolve_alias(required_str(params, "alias")?)?;
        let choice = required_str(params, "choice")?;
        let claimed_by = optional_str(params, "by");
        let note = optional_str(params, "note");
        // The answerer's identity is DERIVED, never claimed — see
        // `derived_caller` for the signals and the fail-closed rule.
        let (by, by_kind) = self.derived_caller(&alias, peer_pid, "answer")?;
        let probe = self.adapter_for(&alias)?.answer_approval(choice)?;
        let mut detail = json!({
            "by": by,
            "by_kind": by_kind,
            "caller_pid": peer_pid,
            "choice": choice,
            "line": probe.reason.clone(),
            "probe": probe.to_json(),
        });
        // A supplied `by` that disagrees with the derived identity is
        // preserved as a claim, not an attribution.
        if let Some(c) = claimed_by {
            if c != by {
                detail["claimed_by"] = json!(c);
            }
        }
        if let Some(n) = note {
            detail["note"] = json!(n);
        }
        let _ = self.store.event_public(&alias, "approval_answered", detail);
        self.wake();
        // An answered menu may be exactly what a queued head waits
        // behind — wake the delivery loop rather than leaving it to
        // sit out the gate backoff.
        self.notify_agent(&alias);
        Ok(json!({"alias": alias, "state": "answered", "choice": choice}))
    }
}
