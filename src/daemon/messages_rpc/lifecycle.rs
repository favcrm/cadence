//! Submit recovery, reporting, reconciliation, cancel, and interrupt RPC handlers.

use super::super::bootstrap_files;
use super::*;
use crate::adapter::{InterruptOutcome, Probe};

impl Shared {
    /// `agent recover-submit` (CAD-152): a task message that was pasted
    /// into a pty pane but never submitted — `running` under its turn
    /// token, the draft still sitting in the input line (the AOS-11
    /// lost submit) — is submitted with exactly one Enter, never a
    /// re-paste, so its turn token and report path stay the ones minted
    /// at paste.
    ///
    /// Caller rule (CAD-149): only the operator or the target's own PM
    /// ([`crate::daemon::caller_rule::may_mutate_agent`], `Controlled`) — a pane must
    /// never submit its own input, and a peer never another's.
    ///
    /// Every precondition holds at action time or nothing is sent:
    /// the message checks ([`Self::recover_message_check`]) run first
    /// and again inside the adapter's critical section just before the
    /// Enter, with the agent re-read (same generation, same live
    /// adapter); the adapter checks the live generation, the pane, the
    /// probe and the draft ([`ProviderAdapter::recover_submit`]). Each
    /// refusal names its check. Recoveries are serialised daemon-wide.
    /// The `submit_recovered` record is reserved (result `sending`)
    /// together with the report-clock restart in one store write before
    /// the Enter, then completed with the after probe and result
    /// (`submitted` / `unconfirmed`); `submit_recover_refused` records an
    /// authorized caller's refusal. Both carry the caller, alias,
    /// generation, message id, before/after probe and result — never the
    /// message body, the draft or the turn token.
    pub(in crate::daemon) fn rpc_recover_submit(
        self: &Arc<Self>,
        params: &Value,
        peer_pid: u32,
    ) -> Result<Value> {
        const VERB: &str = "agent recover-submit";
        let alias = self.resolve_alias(required_str(params, "alias")?)?;
        let id = required_str(params, "message")?.to_string();
        let inspected = optional_str(params, "generation").map(str::to_string);
        let agent = self.store.agent(&alias)?;
        let caller = self.authorize_agent_mutation(
            params,
            peer_pid,
            VERB,
            &agent,
            AgentMutation::Controlled,
        )?;
        let _serial = self.recover_lock.lock().unwrap_or_else(|e| e.into_inner());
        // Re-read after the wait: a recovery that ran first may have
        // changed what this one sees.
        let agent = self.store.agent(&alias)?;
        let generation = agent.generation.clone().unwrap_or_default();
        let mut audit = caller_audit(&caller);
        audit["caller_pid"] = json!(peer_pid);
        audit["alias"] = json!(alias);
        audit["message"] = json!(id);
        audit["generation"] = json!(generation);
        let refuse = |check: &str, reason: &str, probe: Option<&Probe>| -> Result<Value> {
            let mut detail = audit.clone();
            detail["check"] = json!(check);
            detail["reason"] = json!(reason);
            detail["before"] = probe.map_or(Value::Null, Probe::to_json);
            detail["after"] = Value::Null;
            detail["result"] = json!("refused");
            let _ = self
                .store
                .event_public(&alias, "submit_recover_refused", detail);
            Err(Error::rejected(format!(
                "{VERB} refused ({check}): {reason}"
            )))
        };
        if agent.endpoint_kind != "pty" {
            return refuse(
                "unsupported_endpoint",
                &format!(
                    "agent '{alias}' is a {} endpoint — only a pty pane has a staged \
                     draft to submit",
                    agent.endpoint_kind
                ),
                None,
            );
        }
        let check = || self.recover_message_check(&agent, &id, inspected.as_deref());
        let message = match check() {
            Ok(message) => message,
            Err((c, reason)) => return refuse(&c, &reason, None),
        };
        let adapter = match self.adapter_for(&alias) {
            Ok(adapter) => adapter,
            Err(e) => return refuse("endpoint", &e.to_string(), None),
        };
        // Inside the adapter's critical section, just before the Enter:
        // re-read the agent (its generation and live adapter must be the
        // ones this recovery started on), re-run the message checks, and
        // durably reserve the recovery — the `submit_recovered` record
        // (result `sending`) and the report-clock restart land in one
        // store write BEFORE the key, so no later failure can admit a
        // second Enter.
        let reserved: std::cell::Cell<Option<i64>> = std::cell::Cell::new(None);
        let confirm = |before: &Probe| -> std::result::Result<(), (String, String)> {
            let fail = |check: &str, reason: String| Err((check.to_string(), reason));
            let now = match self.store.agent(&alias) {
                Ok(now) => now,
                Err(e) => return fail("message", format!("agent lookup failed: {e}")),
            };
            if now.generation.as_deref() != Some(generation.as_str()) {
                return fail(
                    "stale_generation",
                    "the endpoint was relaunched during the recovery".to_string(),
                );
            }
            let same_adapter = self
                .adapter_for(&alias)
                .is_ok_and(|live| std::ptr::addr_eq(Arc::as_ptr(&live), Arc::as_ptr(&adapter)));
            if !same_adapter {
                return fail(
                    "endpoint",
                    "the agent's endpoint was replaced during the recovery".to_string(),
                );
            }
            self.recover_message_check(&now, &id, inspected.as_deref())?;
            let mut detail = audit.clone();
            detail["before"] = before.to_json();
            detail["after"] = Value::Null;
            detail["result"] = json!("sending");
            match self.store.reserve_submit_recovery(&alias, &id, detail) {
                Ok(Some(seq)) => {
                    reserved.set(Some(seq));
                    Ok(())
                }
                Ok(None) => fail(
                    "already_submitted",
                    format!("recover-submit already sent its Enter for message {id}"),
                ),
                Err(e) => fail(
                    "record",
                    format!("the recovery could not be recorded before sending ({e})"),
                ),
            }
        };
        // CAD-565: the recovery re-sends the same delivery the pane got
        // — the bounded notice, not the full body (endpoint_kind is
        // already proven `pty` above).
        let delivery = self.delivery_body(&alias, "pty", &message, None);
        let outcome = adapter.recover_submit(&generation, &delivery, &confirm);
        let (before, after, confirmed, send_error) = match outcome {
            Ok(adapter::RecoverSubmit::Sent {
                before,
                after,
                confirmed,
                send_error,
            }) => (before, after, confirmed, send_error),
            Ok(adapter::RecoverSubmit::Refused {
                check,
                reason,
                probe,
            }) => return refuse(&check, &reason, probe.as_ref()),
            // Nothing was sent: every failure before the Enter is a
            // refusal of this action, recorded like one.
            Err(e) => return refuse("endpoint", &format!("pane read failed: {e}"), None),
        };
        let result = if confirmed {
            "submitted"
        } else {
            "unconfirmed"
        };
        let mut outcome = json!({"after": after.to_json(), "result": result});
        if let Some(e) = &send_error {
            outcome["send_error"] = json!(e);
        }
        // The reservation already stands — a failed outcome write leaves
        // `sending` on record (a second recovery still refuses) and is
        // reported as uncertain, never as a silent success.
        let seq = reserved.get().ok_or_else(|| {
            Error::internal(format!("{VERB}: an Enter was sent without its reservation"))
        })?;
        self.store
            .finish_submit_recovery(seq, &outcome)
            .map_err(|e| {
                Error::unknown(format!(
                    "{VERB}: the Enter was sent but its outcome could not be recorded \
                     ({e}) — inspect with `cadence agent capture {alias}`"
                ))
            })?;
        // The turn really starts now: the stall watch's clock and the
        // delivery loop should see it.
        self.bump_activity(&alias);
        self.notify_agent(&alias);
        self.wake();
        let mut out = json!({
            "alias": alias,
            "message": id,
            "state": result,
            "generation": generation,
            "before": before.to_json(),
            "after": after.to_json(),
        });
        if !confirmed {
            out["note"] = json!(
                "one Enter was sent but the TUI's empty prompt line did not come back \
                 within the bound — the outcome is unconfirmed and is never retried; \
                 inspect with `cadence agent capture`"
            );
        }
        Ok(out)
    }

    /// The message-side preconditions of `agent recover-submit` —
    /// `Err((check, reason))` names the first that fails, and no reason
    /// quotes the body. Run before the adapter is touched and again
    /// inside its critical section, just before the Enter.
    fn recover_message_check(
        &self,
        agent: &Agent,
        id: &str,
        inspected: Option<&str>,
    ) -> std::result::Result<Message, (String, String)> {
        let fail = |check: &str, reason: String| Err((check.to_string(), reason));
        let alias = agent.alias.as_str();
        let message = match self.store.message(id) {
            Ok(Some(m)) if m.alias == alias => m,
            Ok(_) => return fail("message", format!("agent '{alias}' has no message '{id}'")),
            Err(e) => return fail("message", format!("message lookup failed: {e}")),
        };
        match self.store.submit_recovered(alias, id) {
            Ok(None) => {}
            Ok(Some(prior)) => {
                return fail(
                    "already_submitted",
                    format!(
                        "recover-submit already sent its Enter for message {id} (result: {}, \
                         by {}) — it is never sent twice",
                        prior["result"].as_str().unwrap_or("unknown"),
                        prior["by"].as_str().unwrap_or("unknown"),
                    ),
                );
            }
            Err(e) => return fail("message", format!("recovery record lookup failed: {e}")),
        }
        let held = match self.store.held_turns(alias) {
            Ok(held) => held,
            Err(e) => return fail("message", format!("held-turn lookup failed: {e}")),
        };
        if let Some(other) = held.iter().find(|m| m.id != id) {
            return fail(
                "other_message_pending",
                format!(
                    "message {id} is {} — the pasted message agent '{alias}' holds is {}",
                    message.state, other.id
                ),
            );
        }
        if message.state != "running" {
            return fail(
                "not_running",
                format!(
                    "message {id} is {} — only a pasted, unreported turn (running) can \
                     be recovered",
                    message.state
                ),
            );
        }
        if !message.holds_turn() {
            return fail(
                "not_a_turn",
                format!(
                    "message {id} is a routed notice or nudge — it completes at paste, \
                     there is no turn to recover"
                ),
            );
        }
        let acked = message
            .result
            .as_ref()
            .is_some_and(|r| r.get("ack").is_some_and(|a| !a.is_null()));
        if acked {
            return fail(
                "acknowledged",
                format!("agent '{alias}' already acknowledged message {id} — it was submitted"),
            );
        }
        let Some(generation) = agent.generation.as_deref() else {
            return fail(
                "stale_generation",
                format!("agent '{alias}' has no live endpoint generation"),
            );
        };
        if inspected.is_some_and(|g| g != generation) {
            return fail(
                "stale_generation",
                "the endpoint generation changed since it was inspected".to_string(),
            );
        }
        let current = message.turn_id.as_deref().is_some_and(|token| {
            registry::turn_token_current(
                &agent.provider,
                &agent.endpoint_kind,
                Some(generation),
                token,
            )
        });
        if !current {
            return fail(
                "stale_generation",
                format!(
                    "message {id} was pasted under an earlier endpoint generation — its \
                     turn token is not the live endpoint's"
                ),
            );
        }
        Ok(message)
    }

    /// CAD-880: the (message id, submission token) a report acts on (I1,
    /// I4). Both fields present: the explicit path, with git-style prefix
    /// resolution on the id. Both absent: the caller's single held turn,
    /// resolved from the connection caller. Exactly one of the two is a
    /// refusal — a token without its message names nothing, and a message
    /// without its token proves nothing.
    pub(in crate::daemon) fn report_target(
        &self,
        params: &Value,
        peer_pid: u32,
    ) -> Result<(String, String)> {
        let id = optional_str(params, "message");
        let token = optional_str(params, "token");
        match (id, token) {
            (Some(id), Some(token)) => Ok((
                self.resolve_message_id_for(peer_pid, id)?,
                token.to_string(),
            )),
            (None, None) => self.caller_turn(peer_pid),
            (Some(_), None) => Err(Error::rejected(
                "message report needs both the message id and its --token, or neither \
                 (neither reports your own single running turn)",
            )),
            (None, Some(_)) => Err(Error::rejected(
                "message report needs both the message id and its --token, or neither \
                 (a token without its message names nothing)",
            )),
        }
    }

    /// CAD-880 (F1): explicit-id resolution. An exact id resolves globally
    /// — bearer possession, unchanged for every caller. A prefix
    /// enumerates only the caller's own alias for agent callers (an
    /// ambiguity refusal names only their own ids), globally for the
    /// operator, and not at all for unproven callers (exact id only —
    /// possession still works, prefix fishing does not). Resolution never
    /// bypasses the token/generation/state gates below (I4).
    pub(in crate::daemon) fn resolve_message_id_for(
        &self,
        peer_pid: u32,
        id: &str,
    ) -> Result<String> {
        if self.store.message(id)?.is_some() {
            return Ok(id.to_string());
        }
        if id.len() < 8 {
            return Err(Error::rejected(format!(
                "No such message '{id}' — pass the full id or a unique prefix of \
                 at least 8 chars"
            )));
        }
        let matches = match self.connection_caller(peer_pid)? {
            caller_rule::Who::Agent(alias) => self.store.message_id_prefix_for(id, &alias)?,
            caller_rule::Who::Operator => self.store.message_id_prefix(id)?,
            caller_rule::Who::Unproven(_) => {
                return Err(Error::rejected(format!("No such message '{id}'")));
            }
        };
        Self::pick_prefix_match(id, matches)
    }

    /// CAD-880: one candidate from a prefix pool — unique wins, none or
    /// several are refused, the latter listing the matches.
    fn pick_prefix_match(id: &str, mut matches: Vec<String>) -> Result<String> {
        matches.retain(|m| m != id);
        if matches.is_empty() {
            return Err(Error::rejected(format!("No such message '{id}'")));
        }
        if matches.len() > 1 {
            matches.sort();
            let shown = matches
                .iter()
                .take(10)
                .cloned()
                .collect::<Vec<_>>()
                .join(", ");
            let count = if matches.len() > 10 {
                "more than 10".to_string()
            } else {
                matches.len().to_string()
            };
            return Err(Error::rejected(format!(
                "Ambiguous message prefix '{id}' ({count} matches): {shown}"
            )));
        }
        Ok(matches.into_iter().next().unwrap())
    }

    /// CAD-880: the caller's single held turn (I1, I2) — the daemon-side
    /// counterpart of `cadence self`. The caller comes ONLY from
    /// `connection_caller`: a peer resolves only its own turns, the
    /// operator (which runs no turn) and an unproven or detached caller
    /// are refused before any write.
    fn caller_turn(&self, peer_pid: u32) -> Result<(String, String)> {
        let alias = match self.connection_caller(peer_pid)? {
            caller_rule::Who::Agent(alias) => alias,
            caller_rule::Who::Operator => {
                return Err(Error::rejected(
                    "message report with no id reports the caller's own running turn — \
                     this connection is provably the operator, which runs no turn; \
                     pass an explicit message id and token",
                ));
            }
            caller_rule::Who::Unproven(why) => {
                return Err(Error::rejected(format!(
                    "message report with no id reports the caller's own running turn — \
                     this connection derives no agent identity and is not provably \
                     the operator: {why}"
                )));
            }
        };
        let held = self.store.held_turns(&alias)?;
        match held.len() {
            0 => Err(Error::rejected(format!(
                "agent '{alias}' has no running turn — pass an explicit message id \
                 and token"
            ))),
            1 => {
                let m = held.into_iter().next().unwrap();
                let token = m.turn_id.clone().ok_or_else(|| {
                    Error::rejected(format!(
                        "message {} holds a turn with no submission token — report it \
                         explicitly",
                        m.id
                    ))
                })?;
                Ok((m.id, token))
            }
            _ => {
                let ids = held
                    .iter()
                    .map(|m| m.id.clone())
                    .collect::<Vec<_>>()
                    .join(", ");
                Err(Error::rejected(format!(
                    "agent '{alias}' holds {} running turns — report one explicitly: {ids}",
                    held.len()
                )))
            }
        }
    }

    /// Explicit ack/result report for a running message. The `token` is
    /// the `turn_id` minted at submission; it embeds the endpoint
    /// generation under the endpoint's own scheme (CAD-162:
    /// `registry::turn_token_current`), so a report aimed at a previous
    /// endpoint life — or carrying another endpoint kind's token — is
    /// rejected as stale, and an endpoint with no checkable scheme
    /// refuses every report. Callers are identified by possession of
    /// the token, which is self-asserted — not an authentication.
    ///
    /// On an endpoint whose adapter turn result completes the message
    /// (managed), only `ack` is accepted: the turn result is the one
    /// writer of the outcome, so a reported `result` would race it.
    pub(in crate::daemon) fn rpc_message_report(
        self: &Arc<Self>,
        params: &Value,
        peer_pid: u32,
    ) -> Result<Value> {
        // CAD-880 (I3): caller identity is connection-bound — an `alias`
        // field would name whose turn a default resolves, so it is
        // refused outright rather than ignored.
        if params.get("alias").is_some() {
            return Err(Error::rejected(
                "message report: caller identity is connection-bound; request field \
                 'alias' is not accepted",
            ));
        }
        reject_identity_fields(params, "message report")?;
        let kind = required_str(params, "kind")?;
        let text = optional_str(params, "text");
        // CAD-1420: a bootstrap object is an ACK-only field; the caller is
        // derived from the connection, never from the request.
        if params.get("bootstrap").is_some() && kind != "ack" {
            return Err(Error::rejected(
                "bootstrap is accepted only on a message ack",
            ));
        }
        let (id, token) = self.report_target(params, peer_pid)?;
        let mut message = self
            .store
            .message(&id)?
            .ok_or_else(|| Error::rejected("Unknown message"))?;
        if message.source == "app_run_dispatch" {
            let caller = self.agent_caller(peer_pid, "app material report")?;
            if !matches!(caller, AgentCaller::Agent(ref alias) if alias == &message.alias) {
                return Err(Error::rejected(
                    "app result requires its assigned native worker, not token possession",
                ));
            }
        }
        let mut agent = self.store.agent(&message.alias)?;
        if message.turn_id.as_deref() != Some(token.as_str()) {
            return Err(Error::rejected(
                "Token does not match the message's submission token",
            ));
        }
        // A recovered turn is neither stale nor valid until the actor
        // has proved (or refused) its pane. Park only the exact recovered
        // message/token, after all caller and identity checks, without
        // holding the store lock or mutating message state.
        if self.adoption_pending(&message.alias, &id, &token) {
            if !self.wait_for_adoption(
                &message.alias,
                &id,
                &token,
                Instant::now() + Duration::from_secs(20),
            ) {
                return Err(Error::rejected(
                    "Timed out waiting for running-turn re-adoption",
                ));
            }
            message = self
                .store
                .message(&id)?
                .ok_or_else(|| Error::rejected("Unknown message"))?;
            if message.turn_id.as_deref() != Some(token.as_str()) {
                return Err(Error::rejected(
                    "Token does not match the message's submission token",
                ));
            }
            agent = self.store.agent(&message.alias)?;
        }
        if !registry::turn_token_current(
            &agent.provider,
            &agent.endpoint_kind,
            agent.generation.as_deref(),
            &token,
        ) {
            return Err(Error::rejected(
                "Submission token belongs to a stale endpoint generation",
            ));
        }
        if kind == "result" && registry::reports_turn_result(&agent.provider, &agent.endpoint_kind)
        {
            return Err(Error::rejected(
                "This endpoint's turn result completes the message — report `ack` only",
            ));
        }
        // CAD-341: `check` runs the token/generation/state gates of a
        // result report and changes nothing — `message result --report`
        // files its report only once the daemon would take the result.
        // It also names the board issue the message's task is bound to.
        if params
            .get("check")
            .and_then(Value::as_bool)
            .unwrap_or(false)
        {
            if kind != "result" {
                return Err(Error::rejected("`check` applies to result reports only"));
            }
            if !matches!(message.state.as_str(), "running" | "completed") {
                return Err(Error::rejected(format!(
                    "Message is not awaiting a report (state {})",
                    message.state
                )));
            }
            let issue = message
                .task_id
                .as_deref()
                .and_then(|t| self.store.task(t).ok())
                .and_then(|t| self.store.job(&t.job_id).ok())
                .and_then(|j| j.issue_id);
            let result_text = message.result.as_ref().and_then(|r| r.get("text")).cloned();
            return Ok(json!({"state": message.state, "task": message.task_id,
                             "issue": issue, "result_text": result_text}));
        }
        // CAD-1420: a bootstrap ACK validates and applies BEFORE any activity
        // bump, so a refused profile mutation changes neither activity nor the
        // ack. An ordinary ACK (no `bootstrap`) takes the unchanged path below.
        if kind == "ack" {
            if let Some(bootstrap) = params.get("bootstrap") {
                let AgentCaller::Agent(alias) = self.agent_caller(peer_pid, "bootstrap ack")?
                else {
                    return Err(Error::rejected(
                        "bootstrap ack refused: it needs the assistant's own connection",
                    ));
                };
                if alias != message.alias {
                    return Err(Error::rejected(
                        "bootstrap ack refused: the connection is not the message's assistant",
                    ));
                }
                self.bootstrap_ack(&message, &token, bootstrap)?;
            }
        }
        // A valid ack/result report is explicit agent activity — it
        // feeds the stall clock for every endpoint kind.
        self.bump_activity(&message.alias);
        match kind {
            "ack" => {
                self.store.mark_ack(&message, text)?;
            }
            "result" => {
                let text = text.ok_or_else(|| Error::rejected("A result report requires text"))?;
                // `--sha` binds the report to an exact commit — the
                // verdict protocol requires it on task-attached work.
                let sha = optional_str(params, "sha")
                    .map(store::check_commit_sha)
                    .transpose()?;
                // CAD-250 F1: the `running` check and the finish are one
                // transaction — a report racing the report bound (or a
                // reconcile) either wins outright or is judged against
                // the row as it now stands, never both.
                let message = if message.state == "running" {
                    let stored = json!({
                        "status": "completed", "text": text,
                        "turn_id": token, "via": store::PTY_REPORT_VIA,
                        "sha": sha,
                    });
                    let completion = if message.source == "app_run_dispatch" {
                        let (run, _) = self
                            .store
                            .app_message_installation(&message.id)?
                            .ok_or_else(|| {
                                Error::rejected("app completion association is absent")
                            })?;
                        self.with_app_run_current(&run, |digest| {
                            self.store.app_message_admit(&message, digest)?;
                            self.store
                                .finish_running(&message.id, "completed", &stored, None)
                        })?
                    } else {
                        self.store
                            .finish_running(&message.id, "completed", &stored, None)?
                    };
                    match completion {
                        Ok(finished) => {
                            self.commit_member_delivered(&finished.alias, &finished.id, None);
                            self.notify_routed_target(&finished, &stored);
                            // CAD-2215: the durable completion is the
                            // private ledger's trigger — a member-owned
                            // kickoff's result is recorded now, not on a
                            // later verdict or manual reconcile.
                            let private_delivery = if finished.source == "job_dispatch" {
                                self.settle_private_completion(&finished.id)
                            } else {
                                json!({"state": "not_private"})
                            };
                            // The report frees the actor's one turn — wake
                            // it so the next queued delivery is claimed
                            // now, not on the idle poll.
                            self.notify_agent(&finished.alias);
                            self.wake();
                            return Ok(json!({"state": "reported", "kind": kind,
                                             "private_delivery": private_delivery}));
                        }
                        Err(current) => {
                            current.ok_or_else(|| Error::rejected("Unknown message"))?
                        }
                    }
                } else {
                    message
                };
                if message.state == "completed" {
                    // Idempotent retry vs conflicting duplicate.
                    let same = message
                        .result
                        .as_ref()
                        .and_then(|r| r.get("text"))
                        .and_then(Value::as_str)
                        == Some(text);
                    if !same {
                        return Err(Error::rejected(
                            "Message already completed with a different result",
                        ));
                    }
                    // The completion is already durable (another writer
                    // or a retried report): settle its private delivery
                    // here too, idempotently, so the owner is not left
                    // waiting for a verdict.
                    let private_delivery = if message.source == "job_dispatch" {
                        self.settle_private_completion(&message.id)
                    } else {
                        json!({"state": "not_private"})
                    };
                    return Ok(json!({"state": "completed", "duplicate": true,
                                     "private_delivery": private_delivery}));
                } else {
                    return Err(Error::rejected(format!(
                        "Message is not awaiting a report (state {})",
                        message.state
                    )));
                }
            }
            other => {
                return Err(Error::rejected(format!(
                    "Report kind must be ack or result, not '{other}'"
                )));
            }
        }
        self.wake();
        Ok(json!({"state": "reported", "kind": kind}))
    }

    /// CAD-1420: apply the closed bootstrap object on a stamped assistant ACK.
    /// Validation and the HTTP-capable reprove run BEFORE any SQLite lock. The
    /// store then re-checks message/turn/stamp/binding/revision in one fenced
    /// transaction and only then runs the local profile-file effect. Any
    /// refusal changes neither profile files nor lifecycle state.
    fn bootstrap_ack(
        self: &Arc<Self>,
        message: &store::Message,
        token: &str,
        bootstrap: &Value,
    ) -> Result<()> {
        let object = bootstrap
            .as_object()
            .ok_or_else(|| Error::rejected("bootstrap must be a JSON object"))?;
        const FIELDS: [&str; 3] = ["action", "expected_revision", "profile"];
        if let Some(field) = object.keys().find(|k| !FIELDS.contains(&k.as_str())) {
            return Err(Error::rejected(format!(
                "bootstrap refused: field '{field}' is not accepted"
            )));
        }
        let action = required_str(bootstrap, "action")?;
        if !matches!(action, "update" | "complete" | "skip" | "defer" | "resume") {
            return Err(Error::rejected("bootstrap action is not recognized"));
        }
        let expected_revision = bootstrap
            .get("expected_revision")
            .and_then(Value::as_i64)
            .filter(|r| *r >= 0)
            .ok_or_else(|| Error::rejected("bootstrap needs a nonnegative expected_revision"))?;
        let profile = match bootstrap.get("profile") {
            None => None,
            Some(value) => Some(bootstrap_files::Profile::parse(
                value
                    .as_object()
                    .ok_or_else(|| Error::rejected("bootstrap profile must be an object"))?,
            )?),
        };
        let stamp = self
            .store
            .message_member_authority(&message.id)?
            .ok_or_else(|| {
                Error::rejected("bootstrap refused: the message has no member authority")
            })?;
        if message.source == "assist_job_event" {
            return Err(Error::rejected(
                "bootstrap refused: a job notice cannot update the assistant profile",
            ));
        }
        // HTTP-capable revalidation of the ORIGINAL queued credential, outside
        // every SQLite lock.
        self.member_message_reprove(message)?;
        let expect = store::AssistDispatchExpect {
            org: stamp.org.clone(),
            sub: stamp.sub.clone(),
            assistant_id: stamp.assistant_id.clone(),
            alias: message.alias.clone(),
            credential_id: Some(stamp.credential_id.clone()),
            job: String::new(),
        };
        let root = self.assistant_principal_cwd(&stamp.org, &stamp.sub);
        self.store.assistant_bootstrap_apply(
            &expect,
            &message.id,
            token,
            store::AssistantBootstrapUpdate {
                action,
                expected_revision,
                look: profile.as_ref().and_then(|p| p.look.as_deref()),
            },
            || {
                if let Some(p) = profile.as_ref() {
                    bootstrap_files::write_profile(&root, p)?;
                }
                Ok(())
            },
        )?;
        // Completion is committed; cleanup is best-effort and never reopens setup.
        if action == "complete" {
            if let Err(error) = bootstrap_files::remove_bootstrap(&root) {
                eprintln!("bootstrap cleanup for {}: {error}", message.alias);
            }
        }
        let mut targets = vec![crate::daemon::members_rpc::MemberRefreshTarget::BootstrapState];
        if let Some(p) = profile.as_ref() {
            if p.name.is_some() {
                targets.push(crate::daemon::members_rpc::MemberRefreshTarget::Identity);
            }
            if p.tone.is_some() || p.soul.is_some() {
                targets.push(crate::daemon::members_rpc::MemberRefreshTarget::Soul);
            }
            if p.user_name.is_some() || p.preferences.is_some() {
                targets.push(crate::daemon::members_rpc::MemberRefreshTarget::User);
            }
        }
        self.record_member_self_refresh(&message.alias, &message.id, &root, &targets);
        Ok(())
    }

    /// Operator reconcile of an `unknown` message — no turn token, the
    /// token is stale by definition when a message is `unknown`. The
    /// store transaction enforces unknown-only; `completed`/`failed`
    /// route `reply_to`, `interrupted` routes nothing.
    ///
    /// Operator only, by the connection (CAD-374): settling an outcome
    /// nobody could prove routes a result upstream as real, so an
    /// agent — the fenced one, a peer or its PM — is refused, and `by`
    /// is refused rather than read: the record says `operator`, the one
    /// caller this accepts.
    pub(in crate::daemon) fn rpc_reconcile(
        self: &Arc<Self>,
        params: &Value,
        peer_pid: u32,
    ) -> Result<Value> {
        self.operator_connection("message reconcile", params, peer_pid)?;
        self.reconcile_message(params)
    }

    /// The reconcile itself, once [`Self::rpc_reconcile`]'s gate passed.
    pub(in crate::daemon) fn reconcile_message(self: &Arc<Self>, params: &Value) -> Result<Value> {
        let message_id = required_str(params, "message")?;
        let status = required_str(params, "status")?;
        let note = optional_str(params, "note");
        let by = "operator";
        // An operator-stated SHA on a `completed` reconcile is bound
        // like a worker's `--sha` — explicit, never inferred.
        let sha = optional_str(params, "sha");
        let message = self.store.reconcile(message_id, status, note, by, sha)?;
        if let Some(result) = message.result.clone() {
            self.notify_routed_target(&message, &result);
        }
        // CAD-2215: an operator reconcile to `completed` is a real
        // completion of the kickoff, so the private ledger settles here
        // through the same canonical evidence — still no shared effect.
        let private_delivery = if message.source == "job_dispatch" {
            self.settle_private_completion(&message.id)
        } else {
            json!({"state": "not_private"})
        };
        // A live actor holding this cloud turn stops polling it now.
        self.notify_agent(&message.alias);
        self.wake();
        Ok(json!({"state": "reconciled", "message": message.to_json(),
                  "private_delivery": private_delivery}))
    }

    /// Cancel a still-`queued` message — never delivered. The store's
    /// state-guarded UPDATE makes the cancel atomic against an actor's
    /// `take_queued` claim; a `reply_to` gets one `worker_notice` so a
    /// waiter isn't left hanging. `wake()` so a pending ask waiter sees
    /// the terminal state promptly.
    pub(in crate::daemon) fn rpc_cancel(self: &Arc<Self>, params: &Value) -> Result<Value> {
        let message_id = required_str(params, "message")?;
        let by = required_str(params, "by")?;
        let reason = optional_str(params, "reason");
        let message = self.store.cancel(message_id, by, reason)?;
        if let Some(result) = message.result.clone() {
            self.notify_routed_target(&message, &result);
        }
        self.wake();
        Ok(json!({"state": "cancelled", "message": message.to_json()}))
    }

    /// `interrupt` (CAD-323) — stop the agent's running provider turn with
    /// the provider's own interrupt ([`ProviderAdapter::interrupt_turn`]:
    /// Claude's stream-json interrupt control request, Codex
    /// `turn/interrupt`, a pty's interrupt keys), never a kill.
    ///
    /// Caller rule: the operator, or the agent's own dispatcher — its PM,
    /// via the one agent-mutation policy ([`crate::daemon::caller_rule::may_mutate_agent`],
    /// `Controlled`), or the master for a turn it dispatched
    /// (`master_dispatched`) — an agent interrupts neither a peer nor
    /// itself.
    ///
    /// Reconciliation is the ordinary turn path: a managed turn's own
    /// result finishes the message `interrupted` (held text flushed and
    /// partial tool results recorded first, CAD-320), which leaves the
    /// agent idle for its next message; nothing is requeued, so no
    /// kickoff is replayed. A pane has no result wire, so its running
    /// message is finished `interrupted` here, guarded against a report
    /// that lands first. No running turn — or a turn that ended before
    /// the interrupt reached it — is a recorded no-op. `wait` (seconds,
    /// default 30, max 120) bounds how long the answer waits for the
    /// message to settle.
    pub(in crate::daemon) fn rpc_interrupt(
        self: &Arc<Self>,
        params: &Value,
        peer_pid: u32,
    ) -> Result<Value> {
        self.rpc_interrupt_bound(params, peer_pid, None)
    }

    /// CAD-1700: `rpc_interrupt`, optionally bound to one message. With
    /// `expected`, the turn must still be that exact running message when
    /// the interrupt is about to reach the adapter; otherwise the call is
    /// refused, so a stale click never stops a newer turn.
    pub(in crate::daemon) fn rpc_interrupt_bound(
        self: &Arc<Self>,
        params: &Value,
        peer_pid: u32,
        expected: Option<&str>,
    ) -> Result<Value> {
        let alias = self.resolve_alias(required_str(params, "alias")?)?;
        let agent = self.store.agent(&alias)?;
        // Read once: the turn the caller is authorized for is the one
        // interrupted — a later turn is never reached by this call.
        let running = self.store.running_message(&alias)?;
        let caller = if self.caller_is_master(peer_pid) {
            // The master dispatches tickets but is no agent's PM: it may
            // interrupt exactly a turn the daemon's own record says it
            // dispatched (`master_dispatched`, written only for a real
            // send) AND whose results route back to it (`reply_to:
            // master`) — both, so neither record alone grants it.
            reject_identity_fields(params, "interrupt")?;
            let dispatched = match &running {
                Some(m) => {
                    m.reply_to.as_deref() == Some(crate::master::ALIAS)
                        && self.store.event_names_message(
                            DAEMON_ALIAS,
                            "master_dispatched",
                            &m.id,
                        )?
                }
                None => false,
            };
            if !dispatched {
                return Err(Error::invalid(
                    "master_refused",
                    format!(
                        "the master interrupts only a turn it dispatched — {alias} is \
                         not running one; ask the operator"
                    ),
                ));
            }
            AgentCaller::Agent(crate::master::ALIAS.to_string())
        } else {
            self.authorize_agent_mutation(
                params,
                peer_pid,
                "interrupt",
                &agent,
                AgentMutation::Controlled,
            )?
        };
        let wait = optional_u64(params, "wait").unwrap_or(30).min(120);
        let audit = caller_audit(&caller);
        let noop = |reason: &str, message: Option<&Message>| -> Result<Value> {
            let mut payload = json!({"outcome": "noop", "reason": reason,
                                     "message": message.map(|m| m.id.clone())});
            payload["by"] = audit["by"].clone();
            payload["by_kind"] = audit["by_kind"].clone();
            self.store
                .event_public(&alias, "interrupt_requested", payload)?;
            Ok(
                json!({"alias": alias, "interrupted": false, "reason": reason,
                      "message": message.map(|m| m.id.clone()),
                      "state": message.map(|m| m.state.clone())}),
            )
        };
        let Some(message) = running else {
            return noop("no running turn", None);
        };
        let Some(turn_id) = message.turn_id.clone() else {
            return noop("no running turn", None);
        };
        // Test seam: widen the gap between reading the running turn and
        // reaching the adapter, so a suite can land the next turn inside
        // it. Set only on an in-process test daemon (`ProviderEnv::own`
        // never reads the process environment).
        if let Some(ms) = self
            .provider_env
            .own("CADENCE_TEST_INTERRUPT_PAUSE_MS")
            .and_then(|v| v.parse::<u64>().ok())
        {
            let _ = self.store.event_public(
                &alias,
                "interrupt_paused",
                json!({"message": message.id, "ms": ms}),
            );
            thread::sleep(Duration::from_millis(ms));
        }
        // Every call past the caller rule leaves one `interrupt_requested`
        // — a refusal included.
        let record = |outcome: &str, error: Option<&str>| -> Result<()> {
            let mut payload = json!({"outcome": outcome, "message": message.id,
                                     "turn_id": turn_id});
            payload["by"] = audit["by"].clone();
            payload["by_kind"] = audit["by_kind"].clone();
            if let Some(error) = error {
                payload["error"] = json!(error);
            }
            self.store
                .event_public(&alias, "interrupt_requested", payload)
        };
        // CAD-1700: a bound stop re-checks the running turn after every point
        // it could wait (including the test pause above) and before the
        // adapter is asked, so a turn that changed since the caller named it
        // is refused and the newer turn is never interrupted.
        if let Some(expected) = expected {
            let still = self.store.running_message(&alias)?;
            if still.as_ref().map(|m| m.id.as_str()) != Some(expected) {
                let error = format!(
                    "message {expected} is no longer the master's running turn — nothing was stopped"
                );
                record("refused", Some(&error))?;
                return Err(Error::invalid("turn_not_running", error));
            }
        }
        let adapter = self
            .lifecycle
            .lock()
            .unwrap()
            .agents
            .get(&alias)
            .and_then(|ctl| ctl.adapter.lock().unwrap().clone());
        let Some(adapter) = adapter else {
            let error = format!(
                "Agent '{alias}' has no live endpoint to interrupt — its running \
                 message {} is the reconcile's (`cadence message reconcile {} \
                 --status interrupted`)",
                message.id, message.id
            );
            record("refused", Some(&error))?;
            return Err(Error::rejected(error));
        };
        // The pane's settle: the guarded `interrupted` finish, run by the
        // adapter under its paste lock before any key is sent. A managed
        // endpoint never calls it — its turn result finishes the message.
        let stored = json!({"status": "interrupted", "text": "", "turn_id": turn_id,
                            "via": "interrupt", "by": audit["by"]});
        let reason = format!(
            "interrupted by {}",
            audit["by"].as_str().unwrap_or("operator")
        );
        let finished: std::cell::RefCell<Option<Message>> = std::cell::RefCell::new(None);
        let settle = || -> Result<bool> {
            match self
                .store
                .finish_running(&message.id, "interrupted", &stored, Some(&reason))?
            {
                Ok(done) => {
                    *finished.borrow_mut() = Some(done);
                    Ok(true)
                }
                Err(_) => Ok(false),
            }
        };
        let outcome = match adapter.interrupt_turn(&turn_id, &settle) {
            Ok(outcome) => outcome,
            // The provider refused — most often because the turn ended
            // on its own in the gap. A settled message is a no-op; a
            // still-running one surfaces the provider's answer.
            Err(error) => {
                let current = self.store.message(&message.id)?;
                if current.as_ref().is_some_and(|m| m.state != "running") {
                    return noop("turn already ended", current.as_ref());
                }
                record("refused", Some(&error.to_string()))?;
                return Err(error);
            }
        };
        if outcome == InterruptOutcome::NotRunning {
            let current = self.store.message(&message.id)?;
            return noop("turn already ended", current.as_ref().or(Some(&message)));
        }
        record("delivered", None)?;
        if let Some(done) = finished.into_inner() {
            self.notify_routed_target(&done, &stored);
            self.wake();
        }
        let deadline = Instant::now() + Duration::from_secs(wait);
        let settled = loop {
            let current = self.store.message(&message.id)?;
            let running = current.as_ref().is_some_and(|m| m.state == "running");
            if !running || Instant::now() >= deadline || self.closing.load(Ordering::SeqCst) {
                break current;
            }
            self.changed
                .wait_until(deadline.min(Instant::now() + Duration::from_millis(250)));
        };
        Ok(json!({
            "alias": alias,
            "interrupted": true,
            "message": message.id,
            "turn_id": turn_id,
            "state": settled.map(|m| m.state),
        }))
    }
}
