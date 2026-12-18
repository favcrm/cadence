use super::super::*;
use super::{epoch_secs, fmt_duration};
use crate::adapter::Probe;

impl Shared {
    /// `turn_stalled`: record the event and send the one notice this
    /// episode gets. Fires once per silence episode.
    pub(super) fn stall_fired(
        &self,
        agent: &Agent,
        message: &Message,
        silent: Duration,
        episode: u64,
        budget: u64,
    ) {
        let silent_secs = silent.as_secs();
        let (job_id, task_id) = self.message_scope(message);
        let mut payload = json!({
            "message": message.id,
            "silent_secs": silent_secs,
            "budget_secs": budget,
            "last_activity": epoch_secs() - silent_secs as f64,
        });
        if let Some(t) = task_id {
            payload["task"] = json!(t);
        }
        let _ = self.store.event_public_scoped(
            &agent.alias,
            "turn_stalled",
            payload,
            job_id.as_deref(),
            task_id,
        );
        self.wake();
        self.stall_notice(agent, message, episode, true, silent_secs, budget);
    }

    /// `turn_resumed`: the first activity after a stall closes the
    /// episode — same event/notice pair to the same recipients.
    pub(super) fn stall_resumed(
        &self,
        agent: &Agent,
        message: &Message,
        silent: Duration,
        episode: u64,
        budget: u64,
    ) {
        let silent_secs = silent.as_secs();
        let (job_id, task_id) = self.message_scope(message);
        let mut payload = json!({
            "message": message.id,
            "silent_secs": silent_secs,
            "budget_secs": budget,
        });
        if let Some(t) = task_id {
            payload["task"] = json!(t);
        }
        let _ = self.store.event_public_scoped(
            &agent.alias,
            "turn_resumed",
            payload,
            job_id.as_deref(),
            task_id,
        );
        self.wake();
        self.stall_notice(agent, message, episode, false, silent_secs, budget);
    }

    /// `approval_menu`: the sampled pane just showed an approval menu
    /// — recorded once per distinct menu line, carrying the line so
    /// the row names what's being asked. `tracked` is the message it
    /// blocks: `queued` marks it still-waiting rather than mid-turn,
    /// and `None` means the pane is idle — the event fires as
    /// `idle: true` and never attributes a message that does not
    /// exist.
    pub(super) fn approval_menu_fired(
        &self,
        agent: &Agent,
        tracked: Option<&Message>,
        line: &str,
        queued: bool,
    ) {
        let mut payload = json!({"line": line});
        let (mut job_id, mut task_id) = (None, None);
        if let Some(m) = tracked {
            payload["message"] = json!(m.id);
            let (j, t) = self.message_scope(m);
            job_id = j;
            task_id = t;
            if queued {
                payload["queued"] = json!(true);
            }
            if let Some(t) = task_id {
                payload["task"] = json!(t);
            }
        } else {
            payload["idle"] = json!(true);
        }
        let _ = self.store.event_public_scoped(
            &agent.alias,
            "approval_menu",
            payload,
            job_id.as_deref(),
            task_id,
        );
        self.wake();
    }

    /// `turn_silent_end`: the durable message still runs but the pane
    /// has probed idle for `silent_end_secs` — the provider ended
    /// without reporting. Records the age and the admitting probe as
    /// evidence; the message is flagged, never auto-resolved.
    pub(super) fn silent_end_fired(
        &self,
        agent: &Agent,
        message: &Message,
        age_secs: u64,
        last_activity: f64,
        probe: &Probe,
    ) {
        let (job_id, task_id) = self.message_scope(message);
        let mut payload = json!({
            "message": message.id,
            "age_secs": age_secs,
            "last_activity": last_activity,
            "probe": probe.to_json(),
        });
        if let Some(t) = task_id {
            payload["task"] = json!(t);
        }
        let _ = self.store.event_public_scoped(
            &agent.alias,
            "turn_silent_end",
            payload,
            job_id.as_deref(),
            task_id,
        );
        self.wake();
    }

    /// `delivery_stalled` (CAD-520): the queued head has outlived
    /// `delivery_watch_secs` while the pane keeps probing ready —
    /// evidence the delivery path wedged (a dead actor, a gate that
    /// can never admit). One event per tracked message; the probe
    /// verdict rides along as the "ready" proof.
    pub(super) fn delivery_stalled_fired(
        &self,
        agent: &Agent,
        tracked: Option<&Message>,
        msg_id: &str,
        queued_secs: u64,
        probe: &Probe,
    ) {
        let (job_id, task_id) = tracked
            .map(|m| self.message_scope(m))
            .unwrap_or((None, None));
        let _ = self.store.event_public_scoped(
            &agent.alias,
            "delivery_stalled",
            json!({
                "message": msg_id,
                "queued_secs": queued_secs,
                "bound_secs": self.delivery_watch_budget(agent),
                "probe": probe.to_json(),
            }),
            job_id.as_deref(),
            task_id,
        );
        self.wake();
    }

    /// CAD-468: at the silent-end edge, prompt the worker in band — one
    /// daemon-originated nudge per turn carrying the exact
    /// `cadence message result` command. It is turnless like any nudge;
    /// CAD-565 binds it to this turn at claim, so it delivers only if
    /// the pane regains a steerable input while the turn still lives —
    /// on an idle pane it gate-waits and is skipped when the turn ends,
    /// never landing as a later turn's input. The
    /// `(nudge, "report-reminder:<message>:<turn>")` id dedupes a
    /// restart, a re-probe or a second edge: once per turn, never twice.
    /// A report that already landed skips it; the reminder itself never
    /// resolves the turn and never fences — the unchanged
    /// `report_timeout_secs` bound still decides `unknown`.
    ///
    /// The reminder never carries the live turn token: the body lands
    /// in pane scrollback and the durable row, readable by any same-uid
    /// peer — a pasted token would let one forge the report. The worker
    /// fetches it itself: `cadence self` prints id and token.
    pub(in super::super) fn report_reminder(&self, agent: &Agent, message: &Message) {
        // Re-read: a report can land between the probe's verdict and
        // this write — only a still-running turn is reminded.
        let Ok(Some(m)) = self.store.message(&message.id) else {
            return;
        };
        if m.state != "running" {
            return;
        }
        let bound = store::report_timeout_secs(agent.params.as_ref());
        let mut text = format!(
            "Pane idle with a turn still open — report it: \
             `cadence message result {} --token <token from `cadence self`> \
             --text '<summary>'`.",
            m.id
        );
        if bound > 0 {
            text.push_str(&format!(
                " No report inside report_timeout_secs={bound} leaves the \
                 turn `unknown` for the operator to judge."
            ));
        }
        // The token still keys the dedupe (hashed into the `sys-nudge-`
        // id, never pasted): one reminder per TURN, so a turn that ends
        // and a new one that stalls each get their own.
        let token = m.turn_id.as_deref().unwrap_or("no-turn");
        let key = format!("report-reminder:{}:{token}", m.id);
        if let Err(e) = self.daemon_message(&agent.alias, store::NUDGE_SOURCE, &key, &text) {
            tracing::warn!(
                event = "report_reminder_failed",
                alias = agent.alias.as_str(),
                message = m.id.as_str(),
                error = e.to_string()
            );
        }
    }

    /// The one notice an episode sends: a `job_event` to the PM for a
    /// job kickoff, a `worker_notice` to `reply_to` for any other
    /// delivery, nothing when the turn answers to nobody.
    fn stall_notice(
        &self,
        agent: &Agent,
        message: &Message,
        episode: u64,
        stalled: bool,
        silent_secs: u64,
        budget: u64,
    ) {
        let what = message.task_id.as_deref().unwrap_or(&message.id);
        let body = if stalled {
            let cursor = self.store.event_cursor(&agent.alias).unwrap_or(0);
            format!(
                "Worker {} has shown no activity for {} (stall budget {}) on {} — \
                 this is informational; nothing was changed or interrupted. \
                 Look with: `cadence agent capture {}`, \
                 `cadence agent probe {}`, `cadence events {} --after {}`.",
                agent.alias,
                fmt_duration(silent_secs),
                fmt_duration(budget),
                what,
                agent.alias,
                agent.alias,
                agent.alias,
                cursor
            )
        } else {
            format!(
                "Worker {} is active again on {} after {} of silence \
                 (stall budget {}) — the earlier stall notice is resolved; \
                 nothing was changed.",
                agent.alias,
                what,
                fmt_duration(silent_secs),
                fmt_duration(budget)
            )
        };
        let kind = if stalled { "stalled" } else { "resumed" };
        if message.source == "job_dispatch" && message.task_id.is_some() {
            let task_id = message.task_id.as_deref().unwrap();
            let state = if stalled { "stalled" } else { "running" };
            if self
                .store
                .job_notice(
                    task_id,
                    state,
                    &format!("turn_{kind}:{}:{episode}", message.id),
                    &body,
                )
                .is_ok()
            {
                if let Ok(task) = self.store.task(task_id) {
                    if let Ok(job) = self.store.job(&task.job_id) {
                        self.notify_agent(&job.pm_alias);
                    }
                }
            }
            return;
        }
        if let Some(reply_to) = &message.reply_to {
            let delivery = Uuid::new_v5(
                &Uuid::NAMESPACE_URL,
                format!("cadence-notice:{kind}:{}:{episode}", message.id).as_bytes(),
            )
            .simple()
            .to_string();
            if self
                .store
                .enqueue_task(
                    reply_to,
                    &body,
                    None,
                    &delivery,
                    "worker_notice",
                    message.task_id.as_deref(),
                )
                .is_ok()
            {
                self.notify_agent(reply_to);
            }
        }
    }
}
