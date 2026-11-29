//! Record and recover private deliveries from verified native dispatches.

use super::private_delivery_proof::PrivateDispatchProof;
use super::{store, Error, Result, Shared};
use crate::delivery::private::{self, VerifiedJobOrigin};
use serde_json::{json, Value};
use std::collections::BTreeSet;

impl Shared {
    /// Open (idempotently) and return the canonical id for a proven origin.
    /// Preserve the dispatch-time authority revision on reopen: explicit
    /// member job reconciliation may change the request's current revision.
    /// Every other field is still checked by [`private::open`].
    fn open_private_ledger(&self, mut origin: VerifiedJobOrigin) -> Result<String> {
        let id = origin.delivery_id();
        if let Some(existing) = private::load(&self.state_dir)?.get(&id) {
            origin.authority_rev = existing.origin.authority_rev.clone();
        }
        private::open(&self.state_dir, origin, crate::issue::time::now_epoch())?;
        Ok(id)
    }

    fn append_private_completion(
        &self,
        origin: VerifiedJobOrigin,
        proof: PrivateDispatchProof,
    ) -> Result<()> {
        let id = self.open_private_ledger(origin)?;
        let result = proof.into_result(crate::issue::time::now_epoch);
        private::append_result(&self.state_dir, &id, result)?;
        Ok(())
    }

    /// Open (idempotently) the private ledger entry for a task. `Ok(None)`
    /// means no dispatch or a non-private job; ledger I/O errors surface.
    pub(super) fn open_private_delivery(&self, task: &store::Task) -> Result<Option<()>> {
        let Some(origin) = self.private_origin(task)? else {
            return Ok(None);
        };
        self.open_private_ledger(origin)?;
        Ok(Some(()))
    }

    /// Bind the task's durable dispatch result to its private delivery.
    /// A missing ledger entry (transient open failure, a crash after the
    /// dispatch committed, or a restart) is re-opened from the same
    /// native rows before the exact result is appended. Repeated calls
    /// are idempotent and the task is never rerun.
    ///
    /// `Ok(false)` means not member-private or no durable result yet;
    /// `Err` is an unavailable/unknown private ledger and must never be
    /// reported as success.
    pub(super) fn record_private_result(&self, task: &store::Task) -> Result<bool> {
        let Some((origin, proof)) = self.prove_live_private_completion(task)? else {
            return Ok(false);
        };
        self.append_private_completion(origin, proof)?;
        Ok(true)
    }

    /// Settle a private delivery that produced no result. Opens a missing
    /// entry first so the persisted failure is not lost.
    pub(super) fn fail_private_delivery(&self, task: &store::Task) -> Result<bool> {
        let Some(dispatch) = task
            .dispatch_message
            .as_deref()
            .filter(|dispatch| !dispatch.is_empty())
        else {
            return Ok(false);
        };
        let Some(origin) = self.private_origin(task)? else {
            return Ok(false);
        };
        if origin.dispatch != dispatch {
            return Ok(false);
        }
        let id = self.open_private_ledger(origin)?;
        crate::delivery::private::set_state(
            &self.state_dir,
            &id,
            crate::delivery::private::PrivateState::Failed,
        )?;
        Ok(true)
    }

    /// Recover completed dispatches that predate the ledger's last write
    /// for one private task, from durable native evidence only. The current
    /// task pointer is never used: each dispatch message must be matched to
    /// exactly one `task_dispatched` and one `task_reported` event with the
    /// same task/job/worker/revision/message, and the dispatch event must
    /// name the project bound at dispatch. Anything missing, duplicated,
    /// malformed or disagreeing is reported as unavailable, never recovered.
    ///
    /// `only_dispatch` scopes the pass to one exact kickoff: the daemon's
    /// completion paths use it to record a just-committed result whose
    /// task pointer has since moved to another revision, through the same
    /// canonical evidence as a full recovery scan.
    fn record_historical_private_results(
        &self,
        job_id: &str,
        task: &store::Task,
        unavailable: &mut Vec<Value>,
        only_dispatch: Option<&str>,
    ) -> Result<usize> {
        let events = self.store.task_history_events(job_id, &task.id)?;
        let messages = self.store.task_dispatch_messages(&task.id)?;
        if messages.is_empty() && events.is_empty() {
            return Ok(0);
        }
        let Some(ctx) = self.private_job_context(job_id)? else {
            return Ok(0);
        };
        let current = task.dispatch_message.as_deref().filter(|dispatch| {
            task.state != "draft" && task.revision > 0 && !dispatch.trim().is_empty()
        });
        // Completeness signals of the full scan: an unreadable event or a
        // dispatch event with no durable message is reported, never
        // silently skipped.
        let mut dispatch_events: BTreeSet<&str> = BTreeSet::new();
        for event in &events {
            match event
                .message
                .as_deref()
                .filter(|message| !message.is_empty())
            {
                Some(message) if event.kind == "task_dispatched" => {
                    dispatch_events.insert(message);
                }
                Some(_) => {}
                None => {
                    if only_dispatch.is_none() {
                        unavailable.push(json!({
                            "job": job_id, "task": task.id,
                            "error": format!("an unreadable {} event cannot prove a dispatch", event.kind),
                        }));
                    }
                }
            }
        }
        let durable: BTreeSet<&str> = messages.iter().map(|message| message.id.as_str()).collect();
        match only_dispatch {
            Some(dispatch) => {
                if !durable.contains(dispatch) {
                    unavailable.push(json!({
                        "job": job_id, "task": task.id, "message": dispatch,
                        "error": "completed dispatch message is missing from the store",
                    }));
                }
            }
            None => {
                for message in &dispatch_events {
                    if !durable.contains(message) {
                        unavailable.push(json!({
                            "job": job_id, "task": task.id, "message": message,
                            "error": "task_dispatched event has no durable job_dispatch message",
                        }));
                    }
                }
            }
        }
        let mut reconciled = 0;
        for message in &messages {
            if only_dispatch.is_some_and(|dispatch| dispatch != message.id.as_str()) {
                continue;
            }
            if message.state != "completed"
                || (only_dispatch.is_none() && current == Some(message.id.as_str()))
            {
                continue;
            }
            let completion =
                self.prove_historical_private_completion(&ctx, &task.id, &message.id, &events);
            let (origin, proof) = match completion {
                Ok(completion) => completion,
                Err(error) => {
                    unavailable.push(json!({
                        "job": job_id, "task": task.id, "message": message.id,
                        "error": error.to_string(),
                    }));
                    continue;
                }
            };
            self.append_private_completion(origin, proof)?;
            reconciled += 1;
        }
        Ok(reconciled)
    }

    /// Record the private delivery of a kickoff whose durable completion
    /// was just committed — by `finish`/`finish_running`, `message
    /// report`, an operator reconcile or the cloud runner. The durable
    /// message is read back, so a stale pre-completion row decides
    /// nothing. No shared effect, no task replay, never ordinary work: a
    /// non-member job and an incomplete message answer `Ok(false)`.
    ///
    /// The unique `task_reported` event supplies the canonical SHA. Verdict,
    /// reopen and recovery therefore compute the same digest. An unprovable
    /// message is reported as unavailable without undoing the completion;
    /// its native rows remain recoverable.
    fn record_private_completion(&self, message_id: &str) -> Result<bool> {
        let Some(message) = self.store.message(message_id)? else {
            return Ok(false);
        };
        if message.source != "job_dispatch" || message.state != "completed" {
            return Ok(false);
        }
        let Some(task_id) = message.task_id.as_deref() else {
            return Ok(false);
        };
        let task = match self.store.task(task_id) {
            Ok(task) => task,
            Err(Error::Rejected(_)) => return Ok(false),
            Err(error) => return Err(error),
        };
        if !self.store.assist_job_has_request(&task.job_id)? {
            return Ok(false);
        }
        if task.dispatch_message.as_deref() == Some(message.id.as_str())
            && task.state != "draft"
            && task.revision > 0
        {
            return self.record_private_result(&task);
        }
        // A reopen and a fresh kickoff moved the task pointer while this
        // older message was still running: its own durable dispatch/report
        // pair proves the delivery, exactly as historical recovery does.
        let mut unavailable = Vec::new();
        let recorded = self.record_historical_private_results(
            &task.job_id,
            &task,
            &mut unavailable,
            Some(message.id.as_str()),
        )?;
        if let Some(row) = unavailable.into_iter().next() {
            let reason = row
                .get("error")
                .and_then(Value::as_str)
                .unwrap_or("native evidence is unavailable");
            return Err(Error::rejected(format!(
                "private delivery: dispatch {message_id}: {reason}"
            )));
        }
        Ok(recorded > 0)
    }

    /// The RPC-visible settlement of a just-committed completion. A ledger
    /// failure is logged and reported as `unavailable`, never hidden and
    /// never turned into a failure of the already-committed completion.
    pub(super) fn settle_private_completion(&self, message_id: &str) -> Value {
        match self.record_private_completion(message_id) {
            Ok(true) => json!({"state": "recorded"}),
            Ok(false) => json!({"state": "not_private"}),
            Err(error) => {
                tracing::error!("private delivery for message {message_id}: {error}");
                json!({"state": "unavailable", "error": error.to_string()})
            }
        }
    }

    /// Retry private-ledger recovery strictly from native rows. Opens a
    /// missing entry and appends the exact completed result; never reruns
    /// a task and never writes a shared effect. `unavailable` lists the
    /// identities whose ledger could not be written, so a failure is
    /// reported rather than hidden.
    pub(super) fn reconcile_private_deliveries(&self, only_job: Option<&str>) -> Result<Value> {
        let summary = self.store.job_task_summary(Some(false))?;
        let mut reconciled = 0usize;
        let mut unavailable = Vec::new();
        for (job_id, tasks) in &summary.lists {
            if only_job.is_some_and(|job| job != job_id.as_str()) {
                continue;
            }
            match self.store.assist_job_has_request(job_id) {
                Ok(true) => {}
                Ok(false) => continue,
                Err(error) => {
                    unavailable.push(json!({"job": job_id, "error": error.to_string()}));
                    continue;
                }
            }
            for task in tasks {
                match self.record_private_result(task) {
                    Ok(true) => reconciled += 1,
                    Ok(false) => {}
                    Err(error) => unavailable.push(json!({
                        "job": job_id,
                        "task": task.id,
                        "error": error.to_string(),
                    })),
                }
                match self.record_historical_private_results(job_id, task, &mut unavailable, None) {
                    Ok(count) => reconciled += count,
                    Err(error) => unavailable.push(json!({
                        "job": job_id,
                        "task": task.id,
                        "error": error.to_string(),
                    })),
                }
            }
        }
        let rows: Vec<Value> = crate::delivery::private::load(&self.state_dir)?
            .values()
            .filter(|delivery| only_job.is_none_or(|job| delivery.origin.job == job))
            .map(|delivery| delivery.to_json())
            .collect();
        Ok(json!({
            "reconciled": reconciled,
            "unavailable": unavailable,
            "deliveries": rows,
        }))
    }
}
