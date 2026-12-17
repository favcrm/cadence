//! Actor execution: reserve/start an alias, open its endpoint, serialize turns,
//! and retain ownership through outcome handling and final teardown.
//!
//! Shared control state and RPC/auth dispatch remain in the daemon root.

use super::{
    format_unknown_fence, required_str, AgentCtl, ContextDelivery, Lifecycle, Notify,
    ReviewAuthority, ReviewTurnGrant, Shared, StallWatch, AUTO_RESUME_EVENT,
    AUTO_STOP_MARKER_KINDS, UNKNOWN_GENERIC_REASON,
};
use crate::adapter::{self, registry, AdapterHooks, ProviderAdapter, SettledPoll};
use crate::error::{Error, Result};
use crate::store::{self, Agent, Message, Take};
use serde_json::{json, Value};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

#[path = "actor/outcome.rs"]
mod outcome;
#[path = "actor/snapshots.rs"]
pub(super) mod snapshots;

use outcome::TurnOutcomeCtx;
use snapshots::TurnSnapshots;

impl Shared {
    pub(super) fn is_gateway_review(&self, agent: &Agent) -> bool {
        agent
            .params
            .as_ref()
            .is_some_and(|p| p.get("omp_review_role").is_some())
    }

    pub(super) fn reserve_review_turn(
        &self,
        alias: &str,
        message: &str,
        text: &str,
        authority: Option<ReviewAuthority>,
    ) -> Result<()> {
        let mut lifecycle = self.lifecycle.lock().unwrap();
        match lifecycle.review_turns.get(alias) {
            Some(grant)
                if !grant.consumed
                    && grant.message == message
                    && grant.text == text
                    && grant.authority == authority =>
            {
                Ok(())
            }
            Some(_) => Err(Error::rejected(
                "OMP reviewer already has an assigned kickoff",
            )),
            None => {
                if self.store.message_exists(message)? {
                    return Err(Error::rejected(
                        "OMP reviewer kickoff message already exists",
                    ));
                }
                lifecycle.review_turns.insert(
                    alias.to_string(),
                    ReviewTurnGrant {
                        message: message.to_string(),
                        text: text.to_string(),
                        authority,
                        consumed: false,
                    },
                );
                Ok(())
            }
        }
    }

    pub(super) fn revoke_review_turn(&self, alias: &str) {
        self.lifecycle.lock().unwrap().review_turns.remove(alias);
    }

    pub(super) fn is_active_review_turn(&self, alias: &str, message: &str) -> bool {
        self.lifecycle
            .lock()
            .unwrap()
            .review_turns
            .get(alias)
            .is_some_and(|grant| grant.consumed && grant.message == message)
    }

    pub(super) fn active_review_authority(
        &self,
        alias: &str,
        message: &str,
    ) -> Option<ReviewAuthority> {
        self.lifecycle
            .lock()
            .unwrap()
            .review_turns
            .get(alias)
            .filter(|grant| grant.consumed && grant.message == message)
            .and_then(|grant| grant.authority.clone())
    }

    pub(super) fn check_review_turn(
        &self,
        alias: &str,
        message: &str,
        text: &str,
        consume: bool,
    ) -> Result<()> {
        let mut lifecycle = self.lifecycle.lock().unwrap();
        let grant = lifecycle
            .review_turns
            .get_mut(alias)
            .filter(|grant| !grant.consumed && grant.message == message && grant.text == text)
            .ok_or_else(|| Error::rejected("OMP reviewer kickoff is not authorized"))?;
        if consume {
            grant.consumed = true;
        }
        Ok(())
    }

    pub(super) fn send_hosted_review_kickoff(self: &Arc<Self>, params: &Value) -> Result<Value> {
        let alias = required_str(params, "alias")?;
        super::hosted_assignments::refuse_fenced_default(
            alias,
            &self.store.agent(alias)?.state,
            self.store.has_unknown(alias)?,
        )?;
        let sender = &|_: &str| Ok(store::Sender::Unattributed);
        let refuse_steering = &|_: &str| Err(Error::rejected("hosted kickoff cannot steer"));
        self.send_with_human_expected(
            params,
            sender,
            refuse_steering,
            None,
            None,
            Some(super::messages_rpc::SendBinding::HostedReview),
        )
    }

    /// Initial submissions and fresh-session retries use the same committed
    /// profile. A provider reset must not discard the actor's current identity.
    fn prompt_with_profile_for_turn(
        &self,
        alias: &str,
        message: &Message,
        force_full: bool,
        mut body: String,
    ) -> Result<(String, Option<super::members_rpc::MemberDeliveredContext>)> {
        let mut pending_member = None;
        let context = if crate::master::is_master(&message.alias) {
            Some(self.master_profile_context()?)
        } else {
            let thread_id = self
                .store
                .agent(alias)
                .ok()
                .and_then(|current| current.thread_id);
            match self.member_profile_context_for_turn(message, thread_id.as_deref(), force_full)? {
                Some((ctx, delivered)) => {
                    pending_member = delivered;
                    Some(ctx)
                }
                None => None,
            }
        };
        if let Some(context) = context {
            body.reserve(2 + context.len());
            body.push_str("\n\n");
            body.push_str(&context);
        }
        Ok((body, pending_member))
    }

    /// Spawn the actor for `alias` unless it is already owned (running or
    /// stopping) or fenced by an unknown outcome.
    pub fn launch_actor(self: &Arc<Self>, alias: &str) -> Result<()> {
        let mut lc = self.lifecycle.lock().unwrap();
        if lc.owned(alias) {
            return Err(Error::rejected("Agent is still running or stopping"));
        }
        self.start_actor_locked(&mut lc, alias, false)?;
        Ok(())
    }

    /// Fence check, enable, state write, spawn and insert — all while the
    /// lifecycle lock is held, so a concurrent stop/resume cannot
    /// interleave. The map entry is the ownership record: it is inserted
    /// before the actor becomes visible and removed only by the actor
    /// itself after full termination, so a present entry always means
    /// "still owned". Returns false when the alias is fenced.
    pub(super) fn start_actor_locked(
        self: &Arc<Self>,
        lc: &mut Lifecycle,
        alias: &str,
        enable: bool,
    ) -> Result<bool> {
        if self.execution_mode.fenced() {
            return Err(crate::backup::portable_fence::fence_refusal("agent start"));
        }
        // CAD-1380: a bound runtime with a foreign or unsafe cwd refuses before
        // any enable/state write or spawn. Ordinary aliases are unchanged.
        self.assistant_start_guard(alias)?;
        // A mailbox never gets an actor — regardless of who asked.
        let a = self.store.agent(alias)?;
        if a.archived_at.is_some() {
            return Err(Error::rejected(format!(
                "Agent '{alias}' is archived — restore it before starting"
            )));
        }
        if !registry::has_actor(&a.provider, &a.endpoint_kind) {
            return Err(Error::rejected(format!(
                "Agent '{alias}' is an inbox — it has no actor to start"
            )));
        }
        if self.store.has_unknown(alias)? {
            // One write: the fence lands with the runtime fields
            // cleared — no `attention` + live endpoint window.
            self.store.set_state_detached(
                alias,
                "attention",
                Some(&self.uncertain_fence_text(alias)),
            )?;
            let _ = self.store.event_public(
                alias,
                "attention",
                json!({"reason": "uncertain_turn_preserved"}),
            );
            self.wake();
            return Ok(false);
        }
        if crate::master::is_master(alias) {
            crate::home::validate_workspace_isolated(
                &self.upload_workspace_dir,
                &self.state_dir,
                &self.provider_env,
            )?;
        }
        if enable {
            self.store.set_enabled(alias, true)?;
        }
        self.store.set_agent_state(alias, "starting", None)?;
        let ctl = Arc::new(AgentCtl {
            adapter: Mutex::new(None),
            wake: Notify::new(),
            thread: Mutex::new(None),
            stall: Mutex::new(StallWatch::default()),
            cloud_held: AtomicBool::new(false),
        });
        let shared = Arc::clone(self);
        let owned = alias.to_string();
        let spawned = Arc::clone(&ctl);
        let handle = crate::thread_budget::spawn(move || shared.run_actor(&owned, spawned))
            .map_err(|e| Error::internal(format!("actor thread not started: {e}")))?;
        *ctl.thread.lock().unwrap() = Some(handle);
        lc.agents.insert(alias.to_string(), ctl);
        Ok(true)
    }

    /// The actor loop: own the adapter, serialize turns, preserve unknown
    /// outcomes, and stop cleanly on disable/shutdown.
    fn run_actor(self: &Arc<Self>, alias: &str, ctl: Arc<AgentCtl>) {
        let outcome = self.actor_inner(alias, &ctl);
        // Also settles candidates when adapter construction or another
        // pre-proof step fails before `open_adopted` can be reached.
        self.adoptions_settle(alias);
        // Cleanup always runs: release the adapter, clear ctl, final
        // state. Detach — never kill — on daemon shutdown and on any
        // error exit (a fence): owned endpoints like a tmux pane
        // outlive the controller so the operator can inspect the screen
        // a failure left behind and `agent resume` re-adopt it. Explicit
        // stops keep `close()`, except while a Devin cloud turn is held.
        // `detach` defaults to `close` for adapters that own their
        // provider process, so managed endpoints are still reaped on
        // every exit.
        if let Some(adapter) = ctl.adapter.lock().unwrap().take() {
            if self.closing.load(Ordering::SeqCst)
                || outcome.is_err()
                || ctl.cloud_held.load(Ordering::SeqCst)
            {
                adapter.detach();
            } else {
                adapter.close();
            }
        }
        // The endpoint is gone: its build-slot enrollment admits no
        // more work (holds stay accounted until released or dead).
        self.revoke_endpoint(alias, "endpoint closed");
        self.clear_member_delivered(alias);
        {
            let mut pending = self.pending.lock().unwrap();
            pending.retain(|_, req| req.alias != alias);
            // Uncollected brokered answers die with the actor too — a
            // `request_wait` still blocked sees the handle gone and
            // reports `closed` to its caller.
            self.answered.lock().unwrap().retain(|_, (a, _)| a != alias);
        }
        // CAD-250 N2: a nudge never outlives the actor it was aimed at —
        // whatever ended it (stop, fence, shutdown), queued nudges close
        // here with `nudge_cancelled`, never pasted into a later pane.
        let nudge_reason = if self.closing.load(Ordering::SeqCst) {
            "shutdown"
        } else if outcome.is_err() {
            "fence"
        } else {
            "stop"
        };
        let _ = self.store.cancel_nudges_for(alias, nudge_reason);
        self.wake();
        let closing = self.closing.load(Ordering::SeqCst);
        match outcome {
            Err(ref error) => {
                // When unreconciled unknowns outlive the actor, keep the
                // provider's own account. The returned error is often the
                // generic review sentence; restamping from that alone would
                // hide the reason the operator has to inspect.
                let reason = if self.store.has_unknown(alias).unwrap_or(false) {
                    format_unknown_fence(&self.preserved_unknown_detail(alias, &error.to_string()))
                } else {
                    Self::public_actor_fatal_reason(error)
                };
                // One write: `attention` must never be observable with
                // the dead actor's endpoint still attached.
                let _ = self
                    .store
                    .set_state_detached(alias, "attention", Some(&reason));
                let _ = self
                    .store
                    .event_public(alias, "attention", json!({"reason": reason}));
                // CAD-413: an auto-resume whose open never reached
                // `ready` is still the newest marker — name it.
                let marker = self.store.last_event_of(alias, AUTO_STOP_MARKER_KINDS);
                if marker.is_ok_and(|m| m.is_some_and(|e| e.kind == AUTO_RESUME_EVENT)) {
                    self.auto_resume_failed(alias, &reason);
                }
            }
            Ok(()) => {
                let agent = self.store.agent(alias);
                let enabled = agent.as_ref().map(|a| a.enabled).unwrap_or(false);
                let state = if !enabled {
                    "stopped"
                } else if closing {
                    "offline"
                } else {
                    "idle"
                };
                // One write: the terminal state lands together with the
                // cleared endpoint fields.
                let _ = self.store.set_state_detached(alias, state, None);
            }
        }
        // Release the alias only after cleanup and the final state write:
        // until this removal, lifecycle callers still see the agent owned.
        let mut lc = self.lifecycle.lock().unwrap();
        let removed = if lc.agents.get(alias).is_some_and(|c| Arc::ptr_eq(c, &ctl)) {
            lc.agents.remove(alias);
            true
        } else {
            false
        };
        drop(lc);
        if removed {
            // The actor cannot join itself. Hand its budget unit to the reaper,
            // which joins after this thread exits and only then releases it.
            // `try_lock` keeps teardown from blocking on a handle someone else
            // is joining; a contended lock leaks the unit (fail closed).
            if let Ok(mut thread) = ctl.thread.try_lock() {
                if let Some(thread) = thread.take() {
                    thread.detach();
                }
            }
        }
        self.wake();
    }

    /// A hot-restart adoption that cannot proceed: the in-flight message goes
    /// `unknown` and `turn_adopt_refused` names why.
    fn settle_refused_adoption(
        &self,
        alias: &str,
        entries: &[crate::store::AdoptEntry],
        error: &Error,
    ) {
        let reason = error.to_string();
        let _ = self
            .store
            .orphan_running(alias, &format!("hot-restart adoption refused: {reason}"));
        for e in entries {
            let _ = self.store.event_public(
                alias,
                "turn_adopt_refused",
                json!({"message": e.message_id,
                       "turn_id": e.turn_id,
                       "reason": reason}),
            );
        }
        self.adoptions_settle(alias);
    }

    /// Open/adopt and enroll the endpoint before any queued turn can run.
    pub(super) fn open_actor_adapter(
        self: &Arc<Self>,
        alias: &str,
        ctl: &Arc<AgentCtl>,
        agent: &Agent,
    ) -> Result<Arc<dyn ProviderAdapter>> {
        if agent
            .params
            .as_ref()
            .is_some_and(|p| p.get("omp_review_role").is_some())
            && self.provider_env.var("CADENCE_OMP_REVIEW_NODE").is_some()
            && !self.lifecycle.lock().unwrap().review_starts.remove(alias)
        {
            return Err(Error::rejected(
                "OMP review gateway requires a fresh assigned launch",
            ));
        }
        let log_path = self.provider_log_dir.join(format!("{alias}.provider.log"));
        let shared = Arc::clone(self);
        let owned = alias.to_string();
        let hooks = AdapterHooks {
            on_event: Box::new(move |method, params| {
                shared.on_provider_event(&owned, method, params)
            }),
            on_request: {
                let shared = Arc::clone(self);
                let owned = alias.to_string();
                Box::new(move |request| shared.on_provider_request(&owned, request))
            },
        };
        // Taken before `build`: an agent refused at build (CAD-2239: a reviewer
        // pane row) must settle its in-flight adoption like a refused adoption,
        // not leave the message `running`.
        let adoption = self.store.take_adoption(alias);
        let adapter =
            match adapter::build(agent, hooks, &log_path, &self.provider_env, self.agent_uid) {
                Ok(adapter) => adapter,
                Err(error) => {
                    if let Some(entries) = &adoption {
                        self.settle_refused_adoption(alias, entries, &error);
                    }
                    return Err(error);
                }
            };
        let adapter: Arc<dyn ProviderAdapter> = Arc::from(adapter);
        // Publish before `open` so stop/shutdown can force-close the
        // transport while initialization RPCs are still in flight.
        *ctl.adapter.lock().unwrap() = Some(Arc::clone(&adapter));
        // A failed open returns Err — run_actor's cleanup detaches on
        // any error, which still closes owned provider processes
        // (detach defaults to close) while leaving a pty pane visible
        // for inspection.
        //
        // Hot restart: a candidate the shutdown marker recorded is
        // opened in adopt mode — the pane is re-validated against the
        // record (same pid, same native session) and the recorded
        // generation is reused so the turn's token stays valid. A
        // refused adoption falls back to the plain fence for this
        // agent only: the message goes `unknown`, the actor exits into
        // `attention`, and `turn_adopt_refused` names the check that
        // failed.
        let identity = match &adoption {
            // One pane proof covers the whole list — every entry for
            // an alias shares the marker's generation/pane/session.
            Some(entries) => match adapter.open_adopted(agent, &entries[0]) {
                Ok(identity) => identity,
                Err(error) => {
                    self.settle_refused_adoption(alias, entries, &error);
                    return Err(error);
                }
            },
            None => adapter.open(agent)?,
        };
        // Record how the endpoint came up *before* set_identity makes
        // it visible — a resume report polling the agent row must find
        // the outcome already written.
        if let Some(attach) = identity.attach {
            self.open_attach
                .lock()
                .unwrap()
                .insert(alias.to_string(), attach);
        }
        match &adoption {
            Some(entries) => {
                self.store.set_identity_adopted_with_quota(
                    alias,
                    &identity,
                    entries,
                    adapter.quota_snapshot(),
                )?;
                self.adoptions_settle(alias);
            }
            None => {
                self.store
                    .set_identity_with_quota(alias, &identity, adapter.quota_snapshot())?;
                // CAD-324: a session the provider did not carry over — a
                // new one, or a reopen whose last turn was lost — starts
                // its next turn with a continuity pack. An adopted
                // endpoint is the same live session: nothing is due.
                let reason = if agent.thread_id.as_deref() != Some(identity.thread_id.as_str()) {
                    Some(crate::continuity::Reason::New)
                } else if self.store.last_turn_lost(alias)? {
                    Some(crate::continuity::Reason::Lost)
                } else {
                    None
                };
                if let Some(reason) = reason {
                    self.continuity_due
                        .lock()
                        .unwrap()
                        .insert(alias.to_string(), reason);
                    self.clear_member_delivered(alias);
                }
            }
        }
        // CAD-230: a managed provider's process is enrolled for build
        // slots from the pid just recorded — the daemon's own record,
        // never a caller's claim.
        self.enroll_endpoint(alias);
        // A provider's own local tools can only authenticate after this
        // enrollment is visible to the daemon's peer-ancestry verifier.
        // Keep dispatch gated until that proof succeeds.
        adapter.post_enrollment_ready(agent)?;
        self.wake();
        Ok(adapter)
    }

    fn fail_pre_write_message(&self, message: &Message, reason: &str) -> Result<()> {
        let failed = json!({"status": "failed", "text": "", "error": reason});
        self.store
            .finish(message, "failed", &failed, Some(reason))?;
        self.notify_routed_target(message, &failed);
        self.wake();
        Ok(())
    }

    fn clear_cloud_hold(
        cloud_held: &mut Option<Box<store::Message>>,
        ctl: &AgentCtl,
        recover_started: &mut Option<Instant>,
        recover_escalated: &mut bool,
        recover_failures: &mut u32,
    ) {
        *cloud_held = None;
        ctl.cloud_held.store(false, Ordering::SeqCst);
        *recover_started = None;
        *recover_escalated = false;
        *recover_failures = 0;
    }

    fn poll_cloud_hold(
        &self,
        alias: &str,
        ctl: &AgentCtl,
        adapter: &Arc<dyn ProviderAdapter>,
        state: &mut CloudHoldState,
    ) -> Result<bool> {
        let Some(pending) = state.held.clone() else {
            return Ok(false);
        };
        if !self.store.agent(alias)?.enabled {
            return Ok(true);
        }
        // An operator reconcile settled the held message: stop
        // polling and take the next queued message.
        if self
            .store
            .message(&pending.id)?
            .is_none_or(|message| message.state != "unknown")
        {
            Self::clear_cloud_hold(
                &mut state.held,
                ctl,
                &mut state.started,
                &mut state.escalated,
                &mut state.failures,
            );
            return Ok(false);
        }
        // After the budget, one escalation and no further polls.
        // The agent stays enabled and the held message is not replayed.
        if state.escalated {
            ctl.wake.wait_if_unchanged(
                ctl.wake.ticket(),
                Instant::now() + Duration::from_secs(3600),
            );
            return Ok(false);
        }
        let transient = match adapter.poll_settled() {
            // A stop or shutdown released the adapter, which then
            // reports interrupted. That is not the session's
            // outcome: leave the message for the reconcile.
            Ok(SettledPoll::Ready(_))
                if self.closing.load(Ordering::SeqCst) || !self.store.agent(alias)?.enabled =>
            {
                return Ok(true);
            }
            Ok(SettledPoll::Ready(turn)) => {
                let status = match turn.status.as_str() {
                    "failed" => "failed",
                    "interrupted" => "interrupted",
                    _ => "completed",
                };
                let note = if turn.text.is_empty() {
                    None
                } else {
                    Some(turn.text.as_str())
                };
                if let Err(error) =
                    self.store
                        .reconcile(&pending.id, status, note, "cloud_poll", None)
                {
                    // The operator reconciled it first; theirs stands.
                    let settled = self
                        .store
                        .message(&pending.id)?
                        .is_none_or(|message| message.state != "unknown");
                    if !settled {
                        return Err(error);
                    }
                }
                // CAD-2215: a polled kickoff completing here is the
                // private ledger's trigger, exactly like the other
                // completion paths. Never a shared effect.
                if status == "completed" && pending.source == "job_dispatch" {
                    let _ = self.settle_private_completion(&pending.id);
                }
                Self::clear_cloud_hold(
                    &mut state.held,
                    ctl,
                    &mut state.started,
                    &mut state.escalated,
                    &mut state.failures,
                );
                self.wake();
                return Ok(false);
            }
            Ok(SettledPoll::Pending { transient }) => transient,
            Err(_) => true,
        };
        let interval = adapter.poll_interval().max(Duration::from_millis(1));
        if transient {
            state.failures = state.failures.saturating_add(1);
            state.delay = state
                .delay
                .saturating_mul(2)
                .clamp(interval, Duration::from_secs(60));
        } else {
            state.delay = interval;
        }
        let started = state.started.get_or_insert_with(Instant::now);
        if state.failures >= 8 || started.elapsed() >= adapter.recover_budget() {
            self.store.escalate_cloud_hold(
                &pending,
                "devin cloud recovery stopped after repeated poll failures",
            )?;
            state.escalated = true;
            self.wake();
            return Ok(false);
        }
        let ready_at = Instant::now() + state.delay;
        while Instant::now() < ready_at {
            if self.closing.load(Ordering::SeqCst) {
                return Ok(true);
            }
            ctl.wake.wait_if_unchanged(ctl.wake.ticket(), ready_at);
        }
        Ok(false)
    }

    fn prepare_lane_for_message(
        self: &Arc<Self>,
        alias: &str,
        ctl: &Arc<AgentCtl>,
        lane: &mut LaneRuntime,
        message: &Message,
    ) -> Result<bool> {
        // CAD-1752: a confined catalogue agent runs each ticket
        // in that ticket's lane worktree, by relaunching between
        // turns - never mid-turn, never unconfined. The message
        // goes back to the queue while the endpoint is swapped.
        match self.lane_workdir_needed(&lane.agent, message) {
            Ok(None) => Ok(false),
            Ok(Some(workdir)) => {
                let _ = self.store.requeue(&message.id);
                let _ = self.store.set_agent_state_if(alias, "idle", "busy");
                if let Err(error) = self.relaunch_for_lane(
                    ctl,
                    &mut lane.agent,
                    &mut lane.adapter,
                    &workdir,
                    message,
                ) {
                    // The endpoint could not be reopened in the
                    // lane: settle this message once, with the
                    // reason, and fence the agent on the error.
                    // No second attempt, no fresh session, no
                    // wider grant.
                    let reason = format!(
                        "relaunch for {} failed: {error}",
                        message.issue.as_deref().unwrap_or("the task")
                    );
                    self.fail_pre_write_message(message, &reason)?;
                    // The fence carries the stated reason, not
                    // the closed-connection error underneath.
                    return Err(Error::provider(reason));
                }
                Ok(true)
            }
            Err(Error::PreWrite(reason)) => {
                self.fail_pre_write_message(message, &reason)?;
                Ok(true)
            }
            Err(error) => Err(error),
        }
    }

    fn compose_context_prompt(
        &self,
        alias: &str,
        agent: &Agent,
        message: &Message,
        input: PromptInput,
    ) -> Result<(
        String,
        Option<ContextDelivery>,
        Option<super::members_rpc::MemberDeliveredContext>,
    )> {
        let PromptInput {
            base,
            pack,
            after_reset,
            compacted,
        } = input;
        // The committed actor profile follows the request on every real
        // turn, including after provider `/new`. Missing or unreadable
        // profiles fail closed.
        let (base, pending_member) =
            self.prompt_with_profile_for_turn(alias, message, after_reset || compacted, base)?;
        // CAD-1822: mandatory task context is planned against
        // the delivery body and actor profile first; optional
        // continuity history is budgeted from what remains.
        let mut pending_context = None;
        let mut text = match self.context_delivery(agent, message, &base, after_reset, compacted)? {
            Some(delivery) => {
                let text = if delivery.plan.text.is_empty() {
                    base
                } else {
                    format!("{base}\n\n{}", delivery.plan.text)
                };
                pending_context = Some(delivery);
                text
            }
            None => base,
        };
        // CAD-1822: the optional continuity prefix yields
        // first. Include it whole only when it still fits;
        // otherwise omit it whole with a recorded reason and
        // keep the mandatory task contract and sources.
        if let Some(pack) = pack {
            let reserved = pending_context
                .as_ref()
                .map(|delivery| delivery.reserved_bytes)
                .unwrap_or(0);
            let combined = text.len() + pack.text.len() + 2 + reserved;
            if pending_context.is_some() && combined > crate::context_pack::MAX_COMBINED_BYTES {
                self.omit_continuity(alias, message, &pack, combined);
            } else {
                self.record_continuity(alias, message, &pack);
                text = pack.wrap(&text);
            }
        }
        Ok((text, pending_context, pending_member))
    }

    fn actor_inner(self: &Arc<Self>, alias: &str, ctl: &Arc<AgentCtl>) -> Result<()> {
        let agent = self.store.agent(alias)?;
        // CAD-1380: the exact snapshot about to open must be the principal's
        // canonical root before any adapter grant is built.
        if let Some(binding) = self.store.assistant_for_alias(alias)? {
            self.assistant_cwd_matches(&binding, Some(&agent))?;
        }
        let adapter = self.open_actor_adapter(alias, ctl, &agent)?;
        self.run_actor_queue(alias, ctl, agent, adapter)
    }

    pub(super) fn run_actor_queue(
        self: &Arc<Self>,
        alias: &str,
        ctl: &Arc<AgentCtl>,
        agent: Agent,
        adapter: Arc<dyn ProviderAdapter>,
    ) -> Result<()> {
        // A lost poll on a live Devin Cloud session is not a dead
        // process. Finish the message unknown and keep the actor and
        // endpoint; do not fence.
        let hold_cloud = agent.provider == "devin" && agent.endpoint_kind == "cloud";
        let mut lane = LaneRuntime { agent, adapter };
        let mut loop_state = ActorLoopState {
            retry_base: self.pty_retry_base(),
            gate_notice: None,
            gate_waits: 0,
            unrendered: 0,
            unrendered_message: None,
            turns_completed: 0,
            compactions: 0,
            session_started_at: Instant::now(),
            hold_cloud,
            hold: CloudHoldState {
                held: None,
                delay: Duration::from_secs(1),
                started: None,
                escalated: false,
                failures: 0,
            },
        };
        let mut snapshots = TurnSnapshots::default();
        // A hold lives only in this actor. A daemon restart or a stop
        // during a hold leaves the message `unknown`, and start, resume
        // and relaunch fence the agent on it: the operator inspects the
        // Devin session and reconciles. Nothing rebuilds the turn.
        loop {
            if self.closing.load(Ordering::SeqCst) {
                // Keep results accepted before shutdown; an outstanding
                // report still loses its in-memory before-image here.
                snapshots.observe(&self.store);
                return Ok(());
            }
            // CAD-250: a delivered turn whose report never came is
            // bounded here, on the actor that owns the endpoint — it goes
            // `unknown` and fences exactly like any other uncertain
            // outcome. Checked every pass: the queue wait below is
            // bounded (5s idle, 30s gate backoff), so the bound fires
            // within seconds of running out.
            if let Some(awaiting) = self.report_overdue(alias) {
                if self.report_timeout(alias, awaiting)? {
                    snapshots.observe(&self.store);
                    return Err(Error::unknown(UNKNOWN_GENERIC_REASON));
                }
            }
            if loop_state.hold.held.is_some() {
                if self.poll_cloud_hold(alias, ctl, &lane.adapter, &mut loop_state.hold)? {
                    return Ok(());
                }
                continue;
            }
            // Sample before the empty check. `disconnected` probes the
            // pane before the wait; a `notify_agent` in that gap must
            // still wake the actor or a routed reply sits until the
            // 5s poll.
            let ticket = ctl.wake.ticket();
            // CAD-561: while an update drains, no actor starts a new
            // turn — queued deliveries stay in the inbox and are claimed
            // after the restart (or when the drain is lifted). The
            // in-flight turn this actor already runs is untouched.
            if self.draining() {
                snapshots.observe(&self.store);
                if !self.store.agent(alias)?.enabled {
                    return Ok(());
                }
                ctl.wake
                    .wait_if_unchanged(ticket, Instant::now() + self.idle_poll);
                continue;
            }
            let next = self.take_app_aware(alias);
            // A report can land during the claim. Observe after the durable
            // take, before any next delivery can change the checkout.
            snapshots.observe(&self.store);
            match next? {
                (Take::Stop, _) => return Ok(()),
                (Take::Empty, _) => {
                    if lane.adapter.disconnected() {
                        // Submitted PTY messages may have reached the
                        // provider; fence them rather than replay.
                        let _ = self
                            .store
                            .orphan_running(alias, "endpoint lost after submission");
                        snapshots.observe(&self.store);
                        return Err(Error::unknown("Provider process disconnected while idle"));
                    }
                    ctl.wake
                        .wait_if_unchanged(ticket, Instant::now() + self.idle_poll);
                }
                (Take::Message(message), claim) => {
                    if self.is_gateway_review(&lane.agent)
                        && self
                            .check_review_turn(alias, &message.id, &message.body, false)
                            .is_err()
                    {
                        self.fail_pre_write_message(
                            &message,
                            "OMP reviewer kickoff is not authorized",
                        )?;
                        continue;
                    }
                    // A gate refusal requeues the same message, so its
                    // proven render-miss budget must survive the wait. If a
                    // queued row was cancelled while waiting, start the next
                    // row with a fresh budget instead of inheriting its count.
                    if loop_state.unrendered_message.as_deref() != Some(message.id.as_str()) {
                        loop_state.unrendered = 0;
                        loop_state.unrendered_message = Some(message.id.clone());
                    }
                    if !message.is_nudge()
                        && self.prepare_lane_for_message(alias, ctl, &mut lane, &message)?
                    {
                        continue;
                    }
                    let started_id = message.id.clone();
                    let shared = Arc::clone(self);
                    let watch = Arc::clone(ctl);
                    // Routed mail and nudges may pass the pty claim gate
                    // while a turn runs. Clear on return, including errors,
                    // so a later user message cannot inherit the flag.
                    let nudge = message.is_nudge();
                    // CAD-324: a nudge owns no turn and carries no pack.
                    // CAD-1009: a scoped App turn's token slot (None for
                    // a nudge, a plain message or an endpoint that
                    // cannot redeem).
                    // CAD-1098 I7: a session serves one conversation — switch
                    // (new provider session, profile and pack) before the
                    // prompt is built, so the pack is this conversation's.
                    if !nudge {
                        self.switch_session_if_needed(alias, &lane.adapter, &message)?;
                    }
                    let slot = if nudge {
                        None
                    } else {
                        self.turn_slot(&lane.agent, &message)
                    };
                    let mut pending_context: Option<ContextDelivery> = None;
                    let mut pending_member: Option<super::members_rpc::MemberDeliveredContext> =
                        None;
                    let prompt = if nudge {
                        message.body.clone()
                    } else {
                        let compacted = self.context_compacted(&message);
                        if compacted {
                            loop_state.compactions += 1;
                        }
                        let budget = Some(crate::continuity::TurnBudget {
                            turns: loop_state.turns_completed,
                            elapsed_secs: loop_state.session_started_at.elapsed().as_secs(),
                            compactions: loop_state.compactions,
                            recover_failures: loop_state.hold.failures as u64,
                        });
                        let (base, pack) = self.continuity_parts_with_budget(
                            alias,
                            &lane.agent.endpoint_kind,
                            &message,
                            slot.as_deref(),
                            budget,
                        );
                        match self.compose_context_prompt(
                            alias,
                            &lane.agent,
                            &message,
                            PromptInput {
                                base,
                                pack,
                                after_reset: false,
                                compacted,
                            },
                        ) {
                            Ok((text, context, member_ctx)) => {
                                pending_context = context;
                                pending_member = member_ctx;
                                text
                            }
                            Err(Error::PreWrite(reason)) => {
                                self.fail_pre_write_message(&message, &reason)?;
                                loop_state.gate_notice = None;
                                continue;
                            }
                            Err(error) => return Err(error),
                        }
                    };
                    lane.adapter.set_unclaimed_ok(message.is_routed() || nudge);
                    // CAD-520: a nudge may also enter through a busy
                    // pane's steering input (Devin's guide box). Cleared
                    // with `unclaimed_ok` so a later message cannot
                    // inherit either flag.
                    lane.adapter.set_steer_ok(nudge);
                    // CAD-565: the pane may receive only a bounded
                    // notice — the stored body still faces the
                    // endpoint's own screen (a pty profile's
                    // literal-only checks) before it may deliver.
                    let mut snapshot_before = None;
                    let outcome =
                        self.admit_app_submission(&message)
                            .and_then(|()| lane.adapter.check_body(&message.body))
                            .and_then(|()| {
                                snapshot_before =
                                    snapshots.begin(&self.state_dir, &lane.agent, &message)?;
                                if !nudge {
                                    let images = self.turn_images_for(&message).map_err(
                                        |error| match error {
                                            Error::Rejected(reason) => Error::PreWrite(reason),
                                            error => error,
                                        },
                                    )?;
                                    lane.adapter.bind_turn_images(&images)?;
                                }
                                let on_started = move |turn: &str| {
                                    // CAD-250: a nudge owns no turn — it never
                                    // becomes `running`, and its paste is not the
                                    // held turn's proof of life.
                                    if !nudge {
                                        let _ = shared.store.mark_running(&started_id, turn);
                                        watch.bump_activity();
                                    }
                                    shared.wake();
                                };
                                if self.is_gateway_review(&lane.agent) {
                                    self.check_review_turn(alias, &message.id, &message.body, true)
                                        .map_err(|_| {
                                            Error::PreWrite(
                                                "OMP reviewer kickoff is not authorized".into(),
                                            )
                                        })?;
                                }
                                let first = lane.adapter.run_turn_slotted(
                                    &prompt,
                                    slot.as_deref(),
                                    adapter::TurnMessage::from_actor(&message.id, claim.as_ref()),
                                    &on_started,
                                )?;
                                let reset = if nudge {
                                    false
                                } else {
                                    lane.adapter.reset_rejected_session(&first)?
                                };
                                if !reset {
                                    return Ok(first);
                                }
                                // A reset retry replaces the visible outcome.
                                // Record fixed metadata only: the adapter's error
                                // text can carry raw provider JSON, so the event
                                // never copies it. The refusal category is
                                // observable through the adapter's own fixed events.
                                let _ = self.store.event_public(
                                    alias,
                                    "turn_retry",
                                    json!({
                                        "message": message.id,
                                        "first_status": first.status,
                                    }),
                                );
                                // CAD-1076: one retry on a fresh session.
                                // Offered only for a master history refusal
                                // before any tool. A serialized-body refusal
                                // after a tool is not offered — retrying
                                // would replay work that already ran, and
                                // that turn stays failed with its limitation.
                                let (base, pack) = self.after_session_reset_parts(
                                    &lane.agent,
                                    &message,
                                    slot.as_deref(),
                                    &first,
                                );
                                let (prompt, context, member_ctx) = self.compose_context_prompt(
                                    alias,
                                    &lane.agent,
                                    &message,
                                    PromptInput {
                                        base,
                                        pack,
                                        after_reset: true,
                                        compacted: false,
                                    },
                                )?;
                                pending_context = context;
                                pending_member = member_ctx;
                                if self.is_gateway_review(&lane.agent)
                                    && !self.is_active_review_turn(alias, &message.id)
                                {
                                    return Err(Error::PreWrite(
                                        "OMP reviewer kickoff is not authorized".into(),
                                    ));
                                }
                                lane.adapter.run_turn_slotted(
                                    &prompt,
                                    slot.as_deref(),
                                    adapter::TurnMessage::from_actor(&message.id, claim.as_ref()),
                                    &on_started,
                                )
                            });
                    if self.is_gateway_review(&lane.agent) {
                        self.revoke_review_turn(alias);
                    }
                    lane.adapter.set_unclaimed_ok(false);
                    lane.adapter.set_steer_ok(false);
                    snapshots.after_adapter(
                        &self.store,
                        &lane.agent,
                        &message,
                        &outcome,
                        snapshot_before,
                    );
                    // CAD-250: an unconfirmed nudge paste ends `unknown`,
                    // but a nudge belongs to no turn — it never fences the
                    // agent, never retries, never touches the held turn.
                    let outcome = match outcome {
                        Err(Error::NotRendered(miss)) if nudge => {
                            let _ = self.store.event_public(
                                alias,
                                "paste_not_rendered",
                                json!({"message": message.id,
                                       "reason": miss.reason,
                                       "attempt": 1,
                                       "retry": false,
                                       "before": miss.before_tail,
                                       "after": miss.after_tail,
                                       "claim_probe": miss.claim_probe,
                                       "reprobe": miss.reprobe}),
                            );
                            self.nudge_unconfirmed(&message, &miss.reason)?;
                            continue;
                        }
                        Err(Error::OutcomeUnknown(reason)) if nudge => {
                            self.nudge_unconfirmed(&message, &reason)?;
                            continue;
                        }
                        other => other,
                    };
                    let mut turn_ctx = TurnOutcomeCtx {
                        message: &message,
                        pending_context,
                        pending_member,
                    };
                    self.settle_turn_outcome(
                        alias,
                        ctl,
                        &lane.adapter,
                        &mut turn_ctx,
                        &mut loop_state,
                        outcome,
                    )?;
                }
            }
        }
    }
}

struct LaneRuntime {
    agent: Agent,
    adapter: Arc<dyn ProviderAdapter>,
}

struct CloudHoldState {
    held: Option<Box<Message>>,
    delay: Duration,
    started: Option<Instant>,
    escalated: bool,
    failures: u32,
}

struct ActorLoopState {
    retry_base: Duration,
    gate_notice: Option<String>,
    gate_waits: u32,
    unrendered: u32,
    unrendered_message: Option<String>,
    turns_completed: u64,
    compactions: u64,
    session_started_at: Instant,
    hold_cloud: bool,
    hold: CloudHoldState,
}

struct PromptInput {
    base: String,
    pack: Option<crate::continuity::Pack>,
    after_reset: bool,
    compacted: bool,
}
