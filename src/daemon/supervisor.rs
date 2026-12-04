//! Actor supervision, provider updates, and daemon lifecycle state.

use super::*;

/// Separates a preserved unknown reason from the operator hint. Older
/// rows used ` — reconcile:`; both markers are stripped on restamp.
const UNKNOWN_FENCE_MARK: &str = " — inspect:";

/// Same character cap `current_message_summary` uses for operator-facing text.
const UNKNOWN_DETAIL_CHARS: usize = 512;

/// `job show` attention while the kickoff is still `unknown`. Dispatch is
/// described as a later paste, not as the next command.
pub fn unknown_kickoff_attention(message_id: &str, assignee: &str) -> String {
    format!(
        "kickoff {message_id} went unknown — the worker {assignee} is fenced. \
         {} {} Dispatch is a new paste and another revision only after that \
         reconciliation and a decision that continuation is safe.",
        unknown_inspect_lead(),
        unknown_recovery_note()
    )
}

/// Attention for an ordinary interrupted or failed kickoff. Dispatch stays
/// the named next revision; unknown kickoffs do not use this sentence.
pub fn ordinary_terminal_kickoff_attention(
    message_id: &str,
    state: &str,
    task_id: &str,
    next_revision: i64,
) -> String {
    format!(
        "kickoff {message_id} ended '{state}' — `cadence job dispatch {task_id}` \
         starts revision {next_revision}"
    )
}

/// Detail stored ahead of the hint. Accepts the current ` — inspect:`
/// form and the previous ` — reconcile:` form so a restamp does not
/// swallow the provider account into the hint.
pub fn unknown_fence_detail(stored: &str) -> &str {
    let head = stored.split(" — reconcile:").next().unwrap_or(stored);
    head.split(UNKNOWN_FENCE_MARK).next().unwrap_or(head).trim()
}

/// Operator-facing fence text. The detail is bounded and passed through
/// the argv scrubber; screen tails and raw argv are never appended.
pub fn format_unknown_fence(detail: &str) -> String {
    let bounded = bound_unknown_detail(detail);
    let detail = if bounded.is_empty() {
        UNKNOWN_GENERIC_REASON
    } else {
        bounded.as_str()
    };
    format!(
        "{detail}{UNKNOWN_FENCE_MARK} {} {}",
        unknown_inspect_lead(),
        unknown_recovery_note()
    )
}

fn bound_unknown_detail(detail: &str) -> String {
    let flat: String = detail
        .chars()
        .map(|c| if c.is_control() { ' ' } else { c })
        .collect();
    let words: Vec<String> = flat.split_whitespace().map(str::to_string).collect();
    if words.is_empty() {
        return String::new();
    }
    let safe = crate::doctor::host::redact_argv(&words);
    let count = safe.chars().count();
    if count <= UNKNOWN_DETAIL_CHARS {
        return safe;
    }
    let mut out: String = safe.chars().take(UNKNOWN_DETAIL_CHARS).collect();
    out.push('…');
    out
}

impl Shared {
    /// CAD-1249: drop an agent's provider log after its registry row is
    /// removed. Best effort: a missing file is fine, and a cleanup error
    /// is reported but never fails an already-committed removal.
    pub(super) fn remove_provider_log(&self, alias: &str) {
        let path = self.provider_log_dir.join(format!("{alias}.provider.log"));
        match std::fs::remove_file(&path) {
            Ok(()) => {}
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(error) => eprintln!("agent log cleanup: {}: {error}", path.display()),
        }
    }

    pub(super) fn on_provider_event(&self, alias: &str, method: &str, params: Value) {
        // Every adapter event is proof of life for the stall watch —
        // provider lifecycle traffic and the explicit `cadence/*`
        // channel (ack, tool_use, message_report) alike.
        self.bump_activity(alias);
        self.thread_on_provider_event(alias, method, &params);
        // CAD-324: the provider compacted the session — its next turn
        // carries a continuity pack. The due-ness is a thread note, so it
        // survives a daemon restart; the event itself is recorded below
        // like every `cadence/<kind>`.
        if method == "cadence/session_compacted" {
            // The compacting session serves the running message's
            // conversation (CAD-1098 I7): the note and its pending pack
            // belong to that thread.
            let thread = self
                .store
                .running_message(alias)
                .ok()
                .flatten()
                .and_then(|m| self.store.message_conversation(alias, &m.id).ok().flatten());
            if let Err(e) = self.note_in(
                alias,
                thread.as_ref(),
                store::NewEntry {
                    role: store::ROLE_SYSTEM,
                    kind: store::KIND_MESSAGE,
                    text: "The provider compacted this session's context; the next turn \
                           carries a continuity pack.",
                    payload: Some(json!({"event": crate::continuity::COMPACTED_EVENT,
                                         "trigger": if self.store.app_material_endpoint(alias).unwrap_or(true) { None } else { params.get("trigger") }})),
                    message_id: None,
                },
            ) {
                eprintln!("compaction note for '{alias}' failed: {e}");
            }
        }
        if method == "cadence/codex_quota" {
            let thread_id = params.get("thread_id").and_then(Value::as_str);
            if let Some(thread_id) = thread_id {
                match self
                    .store
                    .update_provider_quota(alias, "codex", thread_id, &params)
                {
                    Ok(true) => {}
                    Ok(false) => {
                        let _ = self.store.event_public(
                            alias,
                            "quota_update_ignored",
                            json!({"reason": "provider thread no longer current"}),
                        );
                    }
                    Err(error) => {
                        eprintln!("codex quota update for '{alias}' failed: {error}");
                    }
                }
            }
            self.wake();
            return;
        }
        // Assistant prose belongs to the thread (above), never the
        // event log — `events` stays a lifecycle envelope (CAD-320).
        if method == "cadence/assistant_text" {
            self.wake();
            return;
        }
        // `cadence/<kind>` is the adapter's own bookkeeping channel —
        // recorded verbatim, not provider traffic.
        if let Some(kind) = method.strip_prefix("cadence/") {
            if kind == "claude_init" {
                if let Some(model) = params.get("model").and_then(Value::as_str) {
                    let _ = self.store.set_model_reported(alias, model);
                }
            }
            if kind == "agy_init" {
                if let Some(conv_id) = params
                    .get("conversation_id")
                    .and_then(Value::as_str)
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                {
                    if let Err(e) = self.store.set_native_session_id(alias, conv_id) {
                        eprintln!("agy_init: persist conversation_id failed for '{alias}': {e}");
                    }
                }
                if let Some(model) = params.get("model").and_then(Value::as_str) {
                    let _ = self.store.set_model_reported(alias, model);
                }
            }
            if kind == "skills_loaded" {
                if let Some(skills) = params.get("skills").and_then(Value::as_array) {
                    let loaded: Vec<String> = skills
                        .iter()
                        .filter_map(Value::as_str)
                        .filter(|s| !s.is_empty())
                        .map(str::to_string)
                        .collect();
                    self.loaded_skills
                        .lock()
                        .unwrap()
                        .insert(alias.to_string(), loaded);
                }
            }
            if kind == "session_minted" {
                // A pty profile minted its native session id before
                // spawning — persist it so the next open resumes it
                // even if this launch dies before session proof. A
                // lost persist must be loud: without it the next open
                // silently re-mints, churning a new session per retry.
                if let Some(session) = params.get("session").and_then(Value::as_str) {
                    if let Err(e) = self.store.set_params(alias, &json!({"session": session})) {
                        eprintln!("session_minted: persist failed for '{alias}': {e}");
                        let _ = self.store.event_public(
                            alias,
                            "session_persist_failed",
                            json!({"session": session, "error": e.to_string()}),
                        );
                    }
                }
            }
            if kind == "session_resume_failed" {
                // The stored native session failed to prove after the
                // pane ran — the chat/session is unresumable. Clearing
                // it lets the next open mint a fresh one instead of
                // wedging the alias on the same dead id forever. The
                // adapter only emits for profiles that opt in, and the
                // daemon refuses independently for every endpoint that
                // did not declare disposable sessions — a misbehaving
                // profile must never drop an operator's Claude/Devin
                // session on a transient proof failure.
                let disposable = self
                    .store
                    .agent(alias)
                    .ok()
                    .and_then(|a| {
                        registry::spec_opt(&a.provider, &a.endpoint_kind)
                            .map(|s| s.session_disposable)
                    })
                    .unwrap_or(false);
                if disposable {
                    // params.session AND thread_id both feed
                    // desired_session — clear both in one write or the
                    // dead id keeps resuming through the fallback.
                    if let Err(e) = self.store.clear_native_session(alias) {
                        eprintln!("session_resume_failed: clear failed for '{alias}': {e}");
                        let _ = self.store.event_public(
                            alias,
                            "session_persist_failed",
                            json!({"error": e.to_string()}),
                        );
                    }
                }
            }
            let visible = if self.store.app_material_endpoint(alias).unwrap_or(true) {
                json!({"app_owned":true,"diagnostic":"provider lifecycle event; inspect authorized app surfaces"})
            } else {
                params
            };
            let _ = self.store.event_public(alias, kind, visible);
            self.wake();
            return;
        }
        // Token streams and tool details stay in the provider transcript;
        // we record the lifecycle envelope only.
        let _ = self.store.event_public(
            alias,
            "provider_event",
            json!({
                "method": method, "data": if self.store.app_material_endpoint(alias).unwrap_or(true) { json!({"app_owned":true}) } else { params.clone() },
            }),
        );
        if method == "serverRequest/resolved" {
            self.resolve_external(alias, &params);
        }
        self.wake();
    }

    pub(super) fn thread_on_provider_event(&self, alias: &str, method: &str, params: &Value) {
        if self.store.app_material_endpoint(alias).unwrap_or(true) {
            return;
        }
        // CAD-551: a permission denial is a refused step, not a failed
        // one — one `tool_result` entry per denied call, paired with its
        // `tool_use` by `tool_use_id`. The denial arrives on the result
        // event, after the call's own entries, so the board shows the
        // refusal where the step already rendered.
        if method == "cadence/permission_denied" {
            for denial in params
                .get("denials")
                .and_then(Value::as_array)
                .cloned()
                .unwrap_or_default()
            {
                let summary = denial
                    .get("summary")
                    .and_then(Value::as_str)
                    .unwrap_or("tool call");
                if let Err(e) = self.store.thread_append_running(
                    alias,
                    store::ROLE_AGENT,
                    store::KIND_TOOL_RESULT,
                    summary,
                    Some(json!({
                        "is_error": true,
                        "refused": true,
                        "tool_use_id": denial.get("tool_use_id"),
                    })),
                ) {
                    eprintln!("refused-step note for '{alias}' failed: {e}");
                }
            }
            return;
        }
        let (kind, text, payload) = match method {
            "item/completed" => {
                let item = &params["item"];
                if item.get("type").and_then(Value::as_str) != Some("agentMessage") {
                    return;
                }
                let text = item.get("text").and_then(Value::as_str).unwrap_or("");
                let payload = json!({"provider_item": item.get("id"), "phase": item.get("phase")});
                let phase = item.get("phase").and_then(Value::as_str);
                if matches!(phase, None | Some("final_answer")) {
                    // Codex builds the turn result from these; the
                    // finish keeps whichever the result does not carry.
                    if let Err(e) = self.store.thread_hold_running(alias, text, payload) {
                        eprintln!("thread hold for '{alias}' failed: {e}");
                    }
                    return;
                }
                (store::KIND_ASSISTANT_TEXT, text.to_string(), payload)
            }
            "cadence/tool_use" => {
                let tool = params.get("tool").and_then(Value::as_str).unwrap_or("tool");
                // The adapter already summarized and redacted; the store
                // redacts again. A summary-less event records the name.
                let summary = params
                    .get("summary")
                    .and_then(Value::as_str)
                    .map(str::to_string)
                    .unwrap_or_else(|| tool.to_string());
                (
                    store::KIND_TOOL_CALL,
                    summary,
                    json!({"tool": tool, "tool_use_id": params.get("tool_use_id")}),
                )
            }
            "cadence/assistant_text" => (
                store::KIND_ASSISTANT_TEXT,
                params["text"].as_str().unwrap_or("").to_string(),
                // Never the final answer — that is the turn result.
                json!({"phase": "commentary"}),
            ),
            "cadence/tool_result" => (
                store::KIND_TOOL_RESULT,
                params["summary"].as_str().unwrap_or("").to_string(),
                json!({
                    "is_error": params["is_error"].as_bool().unwrap_or(false),
                    // The adapter asserts `refused` only when the provider's
                    // own refusal channel named it (the master's guard, a
                    // permission denial) — an erroring tool stays a failure.
                    "refused": params["refused"].as_bool().unwrap_or(false),
                    "tool_use_id": params.get("tool_use_id"),
                }),
            ),
            _ => return,
        };
        if let Err(e) =
            self.store
                .thread_append_running(alias, store::ROLE_AGENT, kind, &text, Some(payload))
        {
            eprintln!("thread append for '{alias}' failed: {e}");
        }
    }

    /// The provider resolved a request outside Cadence — e.g. an
    /// attached official TUI answered the approval. Drop the matching
    /// pending handle so a late `agent respond` is rejected rather than
    /// double-answering; other pending requests survive, and the agent
    /// stays `waiting_input` while any remain.
    pub(super) fn resolve_external(&self, alias: &str, params: &Value) {
        let request_id = params.get("requestId").cloned().unwrap_or(Value::Null);
        let mut pending = self.pending.lock().unwrap();
        let resolved: Vec<String> = pending
            .iter()
            .filter(|(_, req)| req.alias == alias && req.id == request_id)
            .map(|(handle, _)| handle.clone())
            .collect();
        if resolved.is_empty() {
            return;
        }
        for handle in &resolved {
            pending.remove(handle);
            let _ = self
                .store
                .event_public(alias, "input_resolved", json!({"request": handle}));
        }
        drop(pending);
        self.relax_waiting(alias);
    }

    /// Relax `waiting_input` → `busy` only if no pending requests remain
    /// for the alias AND the agent is still waiting. The pending mutex
    /// is held across the conditional update, so a request arriving in
    /// between cannot have its `waiting_input` clobbered, and the SQL
    /// `WHERE state='waiting_input'` can never overwrite a concurrently
    /// finished/fenced/stopped state. Lock order is pending → store
    /// conn everywhere; nothing takes conn → pending.
    pub(super) fn relax_waiting(&self, alias: &str) {
        let pending = self.pending.lock().unwrap();
        if pending.values().any(|req| req.alias == alias) {
            return;
        }
        let _ = self
            .store
            .set_agent_state_if(alias, "busy", "waiting_input");
    }

    pub(super) fn on_provider_request(self: &Arc<Self>, alias: &str, request: ProviderRequest) {
        let handle = Uuid::new_v4().simple().to_string();
        self.pending.lock().unwrap().insert(
            handle.clone(),
            PendingRequest {
                alias: alias.to_string(),
                id: request.id,
                method: request.method.clone(),
                params: request.params.clone(),
            },
        );
        // Requests only arrive mid-turn; relax/stop may have moved the
        // agent on already — never clobber a non-busy state.
        let _ = self
            .store
            .set_agent_state_if(alias, "waiting_input", "busy");
        // Same lane, same rule (CAD-542): `params` is the provider's
        // input verbatim — a codex `requestApproval` carries the
        // command — so the event keeps routing fields only. The
        // pending row retains the params `agent_requests` discloses to
        // the authorised answerer.
        let _ = self.store.event_public(
            alias,
            "input_required",
            json!({"request": handle, "method": request.method}),
        );
        self.wake();
    }

    /// Whether the exact recovered turn is still awaiting its actor's
    /// adoption decision.
    pub(crate) fn adoption_pending(&self, alias: &str, message: &str, token: &str) -> bool {
        self.adoptions_pending
            .lock()
            .unwrap()
            .get(alias)
            .is_some_and(|entries| entries.iter().any(|(m, t)| m == message && t == token))
    }

    /// Resolve every recovered turn for an alias and wake reports to
    /// re-judge their message against the now-settled store state.
    pub(crate) fn adoptions_settle(&self, alias: &str) {
        if self
            .adoptions_pending
            .lock()
            .unwrap()
            .remove(alias)
            .is_some()
        {
            self.adoptions_notify.notify_all();
        }
    }

    /// Wait at most the supplied deadline for this exact adoption to
    /// settle. The pending map lock is never held while sleeping.
    pub(crate) fn wait_for_adoption(
        &self,
        alias: &str,
        message: &str,
        token: &str,
        deadline: Instant,
    ) -> bool {
        while self.adoption_pending(alias, message, token) {
            let ticket = self.adoptions_notify.ticket();
            if !self.adoption_pending(alias, message, token) {
                return true;
            }
            #[cfg(feature = "test-seam")]
            if let Some(path) = std::env::var_os("CADENCE_TEST_ADOPTION_WAIT_ENTERED") {
                std::fs::write(path, message).expect("write adoption-wait test witness");
            }
            if !self.adoptions_notify.wait_if_unchanged(ticket, deadline) {
                return !self.adoption_pending(alias, message, token);
            }
        }
        true
    }

    /// CAD-250: the agent's `awaiting_report` view — the oldest
    /// delivered-unreported turn, how long it has waited, the bound and
    /// what is queued behind it. `None` when no turn awaits a report.
    pub(super) fn awaiting_report_view(&self, agent: &Agent) -> Option<Value> {
        if agent.endpoint_kind != "pty" {
            return None;
        }
        let awaiting = self.store.held_turns(&agent.alias).ok()?;
        let head = awaiting.first()?;
        let bound = store::report_timeout_secs(agent.params.as_ref());
        let waited = head
            .report_clock()
            .map_or(0, |c| (epoch_secs() - c).max(0.0) as u64);
        let acked = head
            .result
            .as_ref()
            .is_some_and(|r| r.get("ack").is_some_and(|a| !a.is_null()));
        Some(json!({
            "message": head.id,
            "turn_id": head.turn_id,
            "task_id": head.task_id,
            "since_secs": waited,
            "acked": acked,
            "report_timeout_secs": bound,
            // `null` when the bound is disabled (`0`).
            "remaining_secs": (bound > 0).then(|| bound.saturating_sub(waited)),
            "count": awaiting.len(),
            "queued_behind": self.store.queued_turns(&agent.alias).unwrap_or(0),
        }))
    }

    /// The attention text for an unknown-outcome fence. A re-stamp on
    /// actor exit or relaunch-skip keeps the provider account already
    /// stored on the unknown row (or, failing that, the previous
    /// `agent.error` detail). It does not replace that account with
    /// only the generic review sentence.
    pub(super) fn uncertain_fence_text(&self, alias: &str) -> String {
        format_unknown_fence(&self.preserved_unknown_detail(alias, ""))
    }

    /// CAD-1142: when the fencing unknown is app-owned its stored
    /// account is operator-private (provider text, possibly carrying
    /// credentials) — restamps of the public `agents.error` field
    /// publish only the bounded app class. The raw detail still lives
    /// on the message row, which `message read` gates to the operator.
    ///
    /// The ownership read fails closed: a transient `has_app_unknown`
    /// error means ownership is undetermined, not established non-app,
    /// so the restamp publishes the safe class rather than the stored
    /// provider text a second read might then return.
    pub(super) fn preserved_unknown_detail(&self, alias: &str, actor_error: &str) -> String {
        match self.store.has_app_unknown(alias) {
            Ok(false) => {}
            // App-owned, or ownership undetermined (read error): publish
            // the bounded class, never raw provider text.
            Ok(true) | Err(_) => return store::app_runs::app_uncertain_turn_reason(),
        }
        let from_agent = self
            .store
            .agent(alias)
            .ok()
            .and_then(|agent| agent.error)
            .map(|stored| bound_unknown_detail(unknown_fence_detail(&stored)))
            .filter(|detail| !detail.is_empty() && detail != UNKNOWN_GENERIC_REASON);
        // CAD-1353: the public fence set by `unknown` carries the
        // dispatch budget and last provider activity. A restamp must keep
        // that evidence instead of falling back to the now-verbatim
        // operator-private message row.
        if let Some(detail) = from_agent
            .as_ref()
            .filter(|detail| detail.contains("dispatch stall budget"))
        {
            return detail.clone();
        }
        if let Some(detail) = self.store.preferred_unknown_error(alias).ok().flatten() {
            let bounded = bound_unknown_detail(&detail);
            if !bounded.is_empty() && bounded != UNKNOWN_GENERIC_REASON {
                return bounded;
            }
        }
        let from_actor = bound_unknown_detail(actor_error);
        if !from_actor.is_empty() && from_actor != UNKNOWN_GENERIC_REASON {
            return from_actor;
        }
        if let Some(detail) = from_agent {
            return detail;
        }
        UNKNOWN_GENERIC_REASON.to_string()
    }

    /// CAD-1142: the public fence text for an actor-fatal exit. When the
    /// returned error was provably raised on an app-owned turn (the actor
    /// stamped `AppOwnedFatal` from the claimed message's source — never
    /// inferred from the error text), the reason is the bounded
    /// Cadence-authored class: the provider's prose stays on the
    /// message row, whose `message read` for an app source already
    /// requires operator proof. Any other actor error — and any turn
    /// that is not app-owned — publishes the error verbatim, exactly as
    /// before.
    pub(super) fn public_actor_fatal_reason(error: &Error) -> String {
        if error.is_app_owned_fatal() {
            return store::app_runs::app_worker_turn_reason("failed", true);
        }
        error.to_string()
    }

    pub(super) fn notify_agent(&self, alias: &str) {
        if let Some(ctl) = self.lifecycle.lock().unwrap().agents.get(alias) {
            ctl.wake.notify_all();
        }
    }

    /// Wake `reply_to` after a route of `worker_result` or
    /// `worker_notice`. `wake()` still releases socket long-polls;
    /// this is the actor parked in the empty-queue wait. An
    /// `inbox_read` receipt does not route. A missing `reply_to`, or
    /// an alias with no actor, does nothing.
    pub(super) fn notify_routed_target(&self, message: &Message, result: &Value) {
        if result.get("via").and_then(Value::as_str) == Some("inbox_read") {
            return;
        }
        if let Some(reply_to) = message.reply_to.as_deref() {
            self.notify_agent(reply_to);
        }
    }

    /// Provider-side proof of life for the stall watch — any adapter
    /// event or request channel activity refreshes the agent's clock.
    pub(super) fn bump_activity(&self, alias: &str) {
        if let Some(ctl) = self.lifecycle.lock().unwrap().agents.get(alias) {
            ctl.bump_activity();
        }
    }

    /// Request shutdown. Capture PTY adoption facts first, then set
    /// `closing` and wake actors. Both the shutdown RPC and the signal
    /// handler come through here: an idle actor parked in `wait_until`
    /// returns as soon as it is woken and `set_state_detached` clears
    /// `pid`/`generation` before `serve` reaches [`Shared::shutdown`].
    /// Snapshotting inside `shutdown` loses that race and
    /// `shutdown_entries` then omits the alias.
    pub(super) fn begin_closing(&self) {
        {
            let mut slot = self.shutdown_facts.lock().unwrap();
            if slot.is_none() {
                *slot = Some(self.store.pty_endpoint_facts().unwrap_or_default());
            }
        }
        self.closing.store(true, Ordering::SeqCst);
        self.assist_requests_changed.notify_all();
        self.wake();
        if let Ok(coordinator) = self.protected_runtime() {
            coordinator.stop_all("daemon shutdown");
        }
    }

    /// CAD-561: is a `cadence update` draining the fleet right now?
    /// Every actor consults this before claiming its next turn. The
    /// marker file is the truth (its mtime is the heartbeat), so a
    /// marker that disappeared, or stopped being rewritten, lifts the
    /// gate without anyone calling `update_drain off`.
    pub(super) fn draining(&self) -> bool {
        self.pending_update().is_some()
    }

    /// The pending update, refreshed from disk so a marker written by
    /// the update itself is seen; a file that disappeared or went stale
    /// clears the gate. A fresh marker is only adopted while its writer
    /// is the live rollout lease holder ([`Self::marker_is_the_lease_holders`]):
    /// the file is a plain same-uid file anyone can write, so on its own
    /// it would be a way to quiet the whole fleet (CAD-561 r2).
    pub(super) fn pending_update(&self) -> Option<crate::update::PendingUpdate> {
        let on_disk = crate::update::pending_update(&self.state_dir)
            .filter(|pending| self.marker_is_the_lease_holders(pending));
        let mut held = self.draining.lock().unwrap();
        *held = on_disk.clone();
        on_disk
    }

    /// Is this marker the live lease holder's? The update claims the
    /// lease before it drains and releases it when it is done, so the
    /// lease row is the proof the marker file cannot carry.
    pub(super) fn marker_is_the_lease_holders(
        &self,
        pending: &crate::update::PendingUpdate,
    ) -> bool {
        match crate::rollout::status(&self.state_dir) {
            Ok(status) => {
                status["held"].as_bool() == Some(true)
                    && status["expired"].as_bool() != Some(true)
                    && status["holder"].as_str() == Some(pending.by.as_str())
            }
            Err(_) => false,
        }
    }

    /// The turns an update waits on: every `running`/`submitted`
    /// message on a live actor, with its age. The message row is the
    /// authoritative in-flight signal (the pane probe can read idle
    /// between paste and render).
    pub(super) fn inflight_turns(&self) -> Result<Vec<Value>> {
        let now = crate::rollout::unix_now();
        // CAD-1266: one indexed read of the in-flight rows, filtered to
        // agents that own an actor — not every agent's full history.
        let with_actor: std::collections::HashSet<String> = self
            .store
            .agents()?
            .into_iter()
            .filter(|a| registry::has_actor(&a.provider, &a.endpoint_kind))
            .map(|a| a.alias)
            .collect();
        let mut rows = Vec::new();
        for (alias, message, state, since) in self.store.inflight_messages()? {
            if !with_actor.contains(&alias) {
                continue;
            }
            rows.push(json!({
                "alias": alias,
                "message": message,
                "state": state,
                "age_secs": (now - since).max(0.0).round() as u64,
            }));
        }
        rows.sort_by(|a, b| {
            b["age_secs"]
                .as_u64()
                .cmp(&a["age_secs"].as_u64())
                .then_with(|| a["alias"].as_str().cmp(&b["alias"].as_str()))
        });
        Ok(rows)
    }

    /// Graceful daemon stop: the only path that may write the
    /// hot-restart marker. Pty actors are never interrupted here —
    /// `interrupt()` sends C-c into the pane, which could cancel the
    /// provider work a clean restart is meant to re-adopt; waking the
    /// idle loop is enough. A mid-`submitting` paste finishes its
    /// render check inside the actor's own deadline and the join waits
    /// it out — a rendered paste is recorded `running` (adoptable), an
    /// unrendered one falls back to `queued`/`unknown`, never
    /// `running` without proof. Managed endpoints keep the
    /// interrupt-and-grace path: their provider process dies with the
    /// daemon either way.
    ///
    /// `Err` is the drain's own failure: no refusal events were
    /// committed — the marker records the failure instead, so the next
    /// start's `recover` fences every in-flight row the sweep finds and
    /// a restart cannot read the stop as clean.
    pub(super) fn shutdown(&self) -> Result<()> {
        // Facts come from `begin_closing`, taken before the wake that
        // lets an idle actor detach. Re-reading the agent rows here is
        // the former snapshot and is empty once that detach has run.
        // The marker's message rows are still read last, after the drain.
        let captured = self.shutdown_facts.lock().unwrap().clone();
        let facts = match captured {
            Some(facts) => facts,
            None => self.store.pty_endpoint_facts().unwrap_or_default(),
        };
        let owned: Vec<(String, Arc<AgentCtl>)> = self
            .lifecycle
            .lock()
            .unwrap()
            .agents
            .iter()
            .map(|(alias, ctl)| (alias.clone(), Arc::clone(ctl)))
            .collect();
        let (pty, rest): (Vec<_>, Vec<_>) = owned.into_iter().partition(|(alias, _)| {
            self.store
                .agent(alias)
                .map(|a| a.endpoint_kind == "pty")
                .unwrap_or(false)
        });
        for (_, ctl) in &pty {
            ctl.wake.notify_all();
        }
        let rest: Vec<Arc<AgentCtl>> = rest.into_iter().map(|(_, ctl)| ctl).collect();
        self.stop_ctls(&rest);
        // The pty join is the bounded `submitting` wait (decision 4):
        // the render check's own deadline caps it — no extra timer.
        for (_, ctl) in pty {
            if let Some(handle) = ctl.thread.lock().unwrap().take() {
                let _ = handle.join();
            }
        }
        // LAST: every actor has detached and written its final state,
        // so the message rows are settled — and a marker written here
        // can only ever describe a clean stop. A failed sweep commits
        // no refusals, so the file becomes the evidence channel: the
        // next start's recover() fences every unproven row it finds and
        // the restart verdict stays loud.
        let entries = match self.store.shutdown_entries(&facts) {
            Ok(entries) => entries,
            Err(e) => {
                eprintln!(
                    "cadence: shutdown entries failed — in-flight turns fence without evidence: {e}"
                );
                write_failed_shutdown_marker(&self.state_dir, &self.instance, &e.to_string());
                // A drain the lease fence itself refused is the fence's
                // consequence, not a new fault: writes have been
                // refused since the trip and the fence reason already
                // reports why. The marker still carries the evidence;
                // the stop exits cleanly (CAD-538). The cause is the
                // typed refusal on THIS error — never the fence's
                // later state, which a real fault followed by a trip
                // or TTL expiry would also satisfy.
                if e.is_fenced() {
                    return Ok(());
                }
                return Err(Error::internal(format!("shutdown entries failed: {e}")));
            }
        };
        write_shutdown_marker(&self.state_dir, &self.instance, entries);
        Ok(())
    }
}
