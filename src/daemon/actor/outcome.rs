//! Turn outcome settlement, nudge confirmation, completion recording,
//! report-timeout fencing, and unknown-outcome fencing for `daemon::actor`.

use super::super::{
    epoch_secs, fmt_duration, format_unknown_fence, gate_backoff,
    members_rpc::MemberDeliveredContext, AgentCtl, ContextDelivery, Shared, UNKNOWN_GENERIC_REASON,
};
use super::ActorLoopState;
use crate::adapter::{ProviderAdapter, TurnResult};
use crate::error::{Error, RenderMiss, Result};
use crate::store::{self, Message};
use serde_json::{json, Value};
use std::sync::atomic::Ordering;
use std::sync::Arc;
use std::time::{Duration, Instant};

pub(super) struct TurnOutcomeCtx<'a> {
    pub(super) message: &'a Message,
    pub(super) pending_context: Option<ContextDelivery>,
    pub(super) pending_member: Option<MemberDeliveredContext>,
}

impl Shared {
    pub(super) fn settle_turn_outcome(
        &self,
        alias: &str,
        ctl: &Arc<AgentCtl>,
        adapter: &Arc<dyn ProviderAdapter>,
        turn: &mut TurnOutcomeCtx<'_>,
        loop_state: &mut ActorLoopState,
        outcome: Result<TurnResult>,
    ) -> Result<()> {
        let message = turn.message;
        let mut pending_context = turn.pending_context.take();
        if outcome.is_err() {
            turn.pending_member.take();
            self.discard_member_turn_state(alias, &message.id);
        }
        match outcome {
            Ok(result) => {
                let status = result.status.clone();
                if let Err(error) = self.complete(message, result) {
                    turn.pending_member.take();
                    self.discard_member_turn_state(alias, &message.id);
                    // The provider reported an outcome we could
                    // not persist or classify — ambiguous
                    // post-submission, fence rather than replay.
                    return self.unknown(
                        alias,
                        message,
                        &format!("reported outcome could not be applied: {error}"),
                    );
                }
                // CAD-1822: only a definite provider result
                // confirms supply. The receipt names the actual
                // session/generation and newly appended bytes.
                if let Some(delivery) = pending_context.take() {
                    if let Err(error) = delivery.record(&self.store, message) {
                        let _ = self.store.event_public(
                            alias,
                            "context_supply_failed",
                            json!({"message": message.id, "error": error.to_string()}),
                        );
                    }
                }
                if status == "submitted" {
                    if let Some(delivered) = turn.pending_member.take() {
                        self.stage_pending_member_delivered(alias, &message.id, delivered);
                    }
                } else if status == "completed" {
                    self.commit_member_delivered(alias, &message.id, turn.pending_member.take());
                } else {
                    turn.pending_member.take();
                    self.discard_member_turn_state(alias, &message.id);
                }
                loop_state.gate_notice = None;
                loop_state.gate_waits = 0;
                loop_state.unrendered = 0;
                loop_state.unrendered_message = None;
                loop_state.turns_completed += 1;
                Ok(())
            }
            // The paste did not render within the deadline:
            // evidence of a dropped or unsubmitted delivery.
            // Routed notifications are informational — requeue
            // for at-least-once delivery, bounded; on exhaustion
            // the delivery is *parked*, not fenced: a
            // notification must never kill the recipient's pane
            // and in-flight work. The worker's result stays
            // durable on the worker's own message, so nothing
            // is lost. Task messages keep the uncertainty
            // discipline: `unknown` + fence, never a blind
            // replay.
            Err(Error::NotRendered(miss)) => {
                loop_state.unrendered += 1;
                let routed = message.is_routed();
                let retry = routed && loop_state.unrendered <= 3;
                let RenderMiss {
                    reason,
                    before_tail,
                    after_tail,
                    claim_probe,
                    reprobe,
                } = *miss;
                let _ = self.store.event_public(
                    alias,
                    "paste_not_rendered",
                    if message.source == "app_run_dispatch" {
                        json!({"message":message.id,"app_owned":true,"reason":"app paste not rendered","attempt":loop_state.unrendered,"retry":retry})
                    } else {
                        json!({"message": message.id,
                               "reason": reason,
                               "attempt": loop_state.unrendered,
                               "retry": retry,
                               "before": before_tail,
                               "after": after_tail,
                               "claim_probe": claim_probe,
                               "reprobe": reprobe})
                    },
                );
                if retry {
                    let retry_ticket = ctl.wake.ticket();
                    let _ = self.store.requeue(&message.id);
                    let _ = self.store.set_agent_state_if(alias, "idle", "busy");
                    loop_state.gate_notice = None;
                    ctl.wake
                        .wait_if_unchanged(retry_ticket, Instant::now() + loop_state.retry_base);
                } else if routed {
                    let _ = self.store.event_public(
                        alias,
                        "delivery_parked",
                        json!({"message": message.id,
                               "reason": reason,
                               "attempts": loop_state.unrendered}),
                    );
                    let parked = json!({"status": "failed",
                                "via": "pty_render_miss",
                                "error": reason});
                    self.store
                        .finish(message, "failed", &parked, Some(&reason))?;
                    self.notify_routed_target(message, &parked);
                    let _ = self.store.set_agent_state_if(alias, "idle", "busy");
                    loop_state.unrendered = 0;
                    loop_state.unrendered_message = None;
                    self.wake();
                } else {
                    return self.unknown(
                        alias,
                        message,
                        "submission accepted but never rendered on the endpoint",
                    );
                }
                Ok(())
            }
            // The submission gate refused before any paste:
            // safe to retry — back to the queue with a
            // bounded backoff, never a silent drop.
            Err(Error::GateRefused(reason)) => {
                let retry_ticket = ctl.wake.ticket();
                let _ = self.store.requeue(&message.id);
                let _ = self.store.set_agent_state_if(alias, "idle", "busy");
                if loop_state.gate_notice.as_deref() != Some(reason.as_str()) {
                    let _ = self.store.event_public(
                        alias,
                        "gate_wait",
                        json!({"message": message.id, "reason": reason}),
                    );
                    #[cfg(all(test, feature = "test-seam"))]
                    super::super::test_events::completed(
                        &self.state_dir,
                        super::super::test_events::Event::TurnGateDeferred,
                    );
                    loop_state.gate_notice = Some(reason);
                }
                // 5s → 10 → 20 → 30s cap (`gate_backoff`):
                // claims and inbox arrivals wake the wait
                // early, so the poll is only the fallback for
                // a busy pane.
                let wait = gate_backoff(loop_state.retry_base, loop_state.gate_waits);
                loop_state.gate_waits = loop_state.gate_waits.saturating_add(1);
                ctl.wake
                    .wait_if_unchanged(retry_ticket, Instant::now() + wait);
                Ok(())
            }
            Err(Error::OutcomeUnknown(error)) => {
                if loop_state.hold_cloud {
                    let held = json!({
                        "status": "unknown",
                        "text": "",
                        "error": error,
                        "held": true,
                    });
                    ctl.cloud_held.store(true, Ordering::SeqCst);
                    self.store.finish(message, "unknown", &held, Some(&error))?;
                    let _ = self.store.event_public(
                        alias,
                        "cloud_hold",
                        json!({"reason": error, "fenced": false}),
                    );
                    loop_state.hold.held = Some(Box::new(message.clone()));
                    loop_state.hold.delay = adapter.poll_interval().max(Duration::from_millis(1));
                    loop_state.hold.started = Some(Instant::now());
                    loop_state.hold.escalated = false;
                    loop_state.hold.failures = 0;
                    self.wake();
                    Ok(())
                } else {
                    self.unknown(alias, message, &error)
                }
            }
            // Deterministic pre-submission rejection: zero
            // bytes reached the provider, so nothing is
            // unknown — fail the message, keep the endpoint
            // live and keep draining the queue.
            Err(Error::PreWrite(reason)) => {
                self.fail_pre_write_message(message, &reason)?;
                loop_state.gate_notice = None;
                Ok(())
            }
            // A provider/adapter error is actor-fatal: record
            // the failed attempt, then land in `attention`.
            Err(error) => {
                self.fail_pre_write_message(message, &error.to_string())?;
                // Other submitted PTY messages are now
                // orphaned by the dead endpoint.
                let _ = self
                    .store
                    .orphan_running(alias, "endpoint lost after submission");
                // CAD-1142: stamp the claimed turn's proven
                // source onto the fatal error so `run_actor`
                // can classify its public fence text without
                // reading provider prose. The stamped text is
                // unchanged — only the public writes differ.
                let error = if message.source == "app_run_dispatch" {
                    error.into_app_owned_fatal()
                } else {
                    error
                };
                Err(error)
            }
        }
    }

    /// CAD-250: a nudge whose paste could not be confirmed — `unknown`,
    /// recorded with a `nudge_unconfirmed` event, and nothing else: no
    /// fence, no retry, no notice (a nudge has no `reply_to`).
    pub(super) fn nudge_unconfirmed(&self, message: &Message, reason: &str) -> Result<()> {
        let stored = json!({"status": "unknown", "text": "", "error": reason,
                            "via": "pty_nudge"});
        self.store
            .finish(message, "unknown", &stored, Some(reason))?;
        let _ = self.store.event_public(
            &message.alias,
            "nudge_unconfirmed",
            json!({"message": message.id, "reason": reason}),
        );
        // `finish` idles the agent; a turn still held keeps it busy.
        if !self.store.held_turns(&message.alias)?.is_empty() {
            let _ = self
                .store
                .set_agent_state_if(&message.alias, "busy", "idle");
        }
        self.wake();
        Ok(())
    }

    /// CAD-250: a nudge completes at its confirmed paste — no report
    /// is owed, and the held turn (if any) is untouched.
    pub(in crate::daemon) fn complete(&self, message: &Message, result: TurnResult) -> Result<()> {
        if message.is_nudge() {
            let delivered = json!({"status": "completed", "via": "pty_nudge",
                        "turn_id": result.turn_id});
            self.store.finish(message, "completed", &delivered, None)?;
            if !self.store.held_turns(&message.alias)?.is_empty() {
                let _ = self
                    .store
                    .set_agent_state_if(&message.alias, "busy", "idle");
            }
            self.wake();
            return Ok(());
        }
        // PTY endpoints report "submitted": the paste reached the
        // terminal, but only an explicit ack/result report may finish
        // the message — it stays `running` meanwhile.
        if result.status == "submitted" {
            self.store.mark_submitted(message)?;
            // A routed notification's delivery IS its completion — the
            // receiving PM is not expected to report a result on it.
            if message.is_routed() {
                let delivered = json!({"status": "completed", "via": "pty_deliver",
                            "turn_id": result.turn_id});
                self.store.finish(message, "completed", &delivered, None)?;
                self.notify_routed_target(message, &delivered);
            }
            self.wake();
            return Ok(());
        }
        let status = match result.status.as_str() {
            "completed" | "failed" | "interrupted" => result.status.clone(),
            other => {
                return Err(Error::unknown(format!(
                    "Unexpected provider completion status: {other}"
                )))
            }
        };
        let stored = json!({
            "turn_id": result.turn_id,
            "status": status,
            "text": result.text,
            "stop_reason": result.stop_reason,
            "error": result.error,
        });
        if message.source == "app_run_dispatch" && status == "completed" {
            let (run, _) = self
                .store
                .app_message_installation(&message.id)?
                .ok_or_else(|| Error::rejected("app completion association is absent"))?;
            let recorded = self.with_app_run_current(&run, |digest| {
                self.store.app_message_admit(message, digest)?;
                self.store
                    .finish(message, &status, &stored, result.error.as_deref())
            });
            if recorded.is_err() {
                // Preserve transport evidence without accepting stale material.
                self.store.finish(message, "failed", &json!({"status":"failed","turn_id":stored["turn_id"],"reason":"app authority changed before material acceptance"}), Some("app authority changed before material acceptance"))?;
            }
        } else {
            self.store
                .finish(message, &status, &stored, result.error.as_deref())?;
            // CAD-2215: the adapter's own completion is the private
            // ledger's trigger. A ledger failure is reported beside the
            // committed completion, never folded into it. Only a kickoff
            // can own a private delivery, so ordinary turns do no work.
            if status == "completed" && message.source == "job_dispatch" {
                let _ = self.settle_private_completion(&message.id);
            }
        }
        self.notify_routed_target(message, &stored);
        self.wake();
        Ok(())
    }

    /// CAD-250: the agent's delivered-unreported turns and their bound
    /// when at least one has run out — `None` while every one is within
    /// it (or the bound is `0`, disabled).
    pub(super) fn report_overdue(&self, alias: &str) -> Option<(Vec<Message>, u64)> {
        // Every turn-holding row, marked `awaiting_report` or not (F2): the
        // hold and the bound share one predicate.
        let awaiting = self.store.held_turns(alias).ok()?;
        if awaiting.is_empty() {
            return None;
        }
        let agent = self.store.agent(alias).ok()?;
        if agent.endpoint_kind != "pty" {
            return None;
        }
        let bound = store::report_timeout_secs(agent.params.as_ref());
        let now = epoch_secs();
        awaiting
            .iter()
            .any(|m| m.report_overdue(bound, now))
            .then_some((awaiting, bound))
    }

    /// CAD-250: retire overdue unreported turns to `unknown` and fence
    /// the actor — the standard uncertain-outcome path, never a
    /// completion and never a replay. Each overdue row gets one
    /// `report_timeout` event and, through the `unknown` finish, exactly
    /// one `worker_notice` to its `reply_to` (a job kickoff's is the PM;
    /// `send` defaults it to the upstream). Siblings still within the
    /// bound — only rows that accumulated before one-turn-per-actor —
    /// go `unknown` with it, since the endpoint they ran on is being
    /// detached. Every write is guarded: a report that lands first wins.
    /// `Ok(true)` when anything went `unknown` (the caller exits fenced).
    pub(super) fn report_timeout(
        &self,
        alias: &str,
        (awaiting, bound): (Vec<Message>, u64),
    ) -> Result<bool> {
        let now = epoch_secs();
        let (overdue, siblings): (Vec<&Message>, Vec<&Message>) =
            awaiting.iter().partition(|m| m.report_overdue(bound, now));
        let mut expired: Vec<String> = Vec::new();
        for m in overdue {
            let waited = m.report_clock().map_or(0, |c| (now - c).max(0.0) as u64);
            let reason = format!(
                "no report within report_timeout_secs={bound} ({}) of delivery \
                 — outcome unknown; not completed, not replayed",
                fmt_duration(bound)
            );
            if self
                .store
                .expire_awaiting_report(&m.id, Some((bound, now)), &reason)?
            {
                let (job_id, task_id) = self.message_scope(m);
                let _ = self.store.event_public_scoped(
                    alias,
                    "report_timeout",
                    json!({"message": m.id, "turn_id": m.turn_id,
                           "waited_secs": waited, "report_timeout_secs": bound}),
                    job_id.as_deref(),
                    task_id,
                );
                self.notify_routed_target(m, &Value::Null);
                expired.push(m.id.clone());
            }
        }
        let Some(first) = expired.first().cloned() else {
            return Ok(false);
        };
        for m in siblings {
            let reason = format!(
                "fenced with {first}, whose report bound ran out — outcome \
                 unknown; not completed, not replayed"
            );
            if self.store.expire_awaiting_report(&m.id, None, &reason)? {
                self.notify_routed_target(m, &Value::Null);
                expired.push(m.id.clone());
            }
        }
        let reason = format!(
            "no report within report_timeout_secs={bound} ({}) — {} turn(s) went unknown: {}",
            fmt_duration(bound),
            expired.len(),
            expired.join(", ")
        );
        // One write, as in `unknown`: the fence lands with the cleared
        // endpoint.
        self.store
            .set_state_detached(alias, "attention", Some(&format_unknown_fence(&reason)))?;
        let _ = self
            .store
            .event_public(alias, "attention", json!({"reason": reason}));
        self.wake();
        Ok(true)
    }

    /// An `OutcomeUnknown` never becomes a retry: mark the attempt and
    /// fence the actor for review. `reason` is the provider's own account
    /// of the uncertainty (idle window, EOF, cap exceeded, …) — the
    /// operator needs it to reconcile.
    ///
    /// CAD-1142 reason privacy: for an app-owned turn (`app_run_dispatch`)
    /// the provider's account may carry credentials or prose, so it is
    /// never published on surfaces any `agent_events`/`agent_show` reader
    /// can see — the public `attention` event and the agent row's `error`
    /// carry the bounded Cadence-authored class instead. The raw account
    /// stays on the message row, whose `message read` for an app source
    /// already requires operator proof (`rpc_message_read`), so the
    /// operator still reconciles from the full detail.
    pub(in crate::daemon) fn unknown(
        &self,
        alias: &str,
        message: &Message,
        reason: &str,
    ) -> Result<()> {
        // CAD-1353: the provider's idle fence is the real unknown-outcome
        // diagnostic. Name the budget this dispatch was given and the
        // last provider event we can point at, not only the idle window.
        let budget = self.store.message_stall_budget(message).or_else(|| {
            self.store.agent(alias).ok().and_then(|agent| {
                agent
                    .params
                    .as_ref()
                    .and_then(|params| params.get("stall_secs"))
                    .and_then(|value| {
                        value
                            .as_i64()
                            .or_else(|| value.as_str().and_then(|text| text.parse().ok()))
                    })
            })
        });
        let budget = budget
            .map(|secs| format!("{secs}s"))
            .unwrap_or_else(|| "default".to_string());
        let last_event = self
            .provider_activity_epoch(alias)
            .or_else(|| self.last_activity_epoch(alias))
            .or_else(|| {
                self.store
                    .message(&message.id)
                    .ok()
                    .flatten()
                    .and_then(|current| current.started)
            })
            .or(message.started)
            .map(|at| format!("last observed activity at {at:.0}"))
            .unwrap_or_else(|| "none recorded".to_string());
        // Lead with the Cadence-authored evidence: the fence formatter
        // bounds the detail, and a long provider account must not push
        // the required budget/activity out of the bounded text.
        let fence_reason =
            format!("dispatch stall budget {budget}; last provider event: {last_event}; {reason}");
        // The operator-private row keeps the provider's own account
        // verbatim; the budget/activity evidence is fence text.
        let stored = json!({"status": "unknown", "text": "", "error": reason});
        self.store
            .finish(message, "unknown", &stored, Some(reason))?;
        self.notify_routed_target(message, &stored);
        let public_reason = if message.source == "app_run_dispatch" {
            store::app_runs::app_uncertain_turn_reason()
        } else {
            fence_reason
        };
        // One write: the fence is visible immediately, so the cleared
        // endpoint must land with it — a reader in between must never
        // see `attention` plus a live endpoint.
        self.store.set_state_detached(
            alias,
            "attention",
            Some(&format_unknown_fence(&public_reason)),
        )?;
        let _ = self
            .store
            .event_public(alias, "attention", json!({"reason": public_reason}));
        self.wake();
        Err(Error::unknown(UNKNOWN_GENERIC_REASON))
    }
}
