//! Reconstruct private delivery evidence from native rows without ledger writes.

use super::{store, Error, Result, Shared};
use crate::delivery::private::{PrivateResult, VerifiedJobOrigin};
use serde_json::Value;

/// The settled identity of one member-private job, proven once per scan:
/// a unique request whose owner is the globally settled queue+ledger
/// owner, the job's bound issue, and the project that issue resolves to
/// right now. `None` from the prover means the job is not member-private.
pub(super) struct PrivateJobContext {
    job: store::Job,
    request: store::AssistRequest,
    issue: String,
    project: String,
}

/// One exact dispatch of a member-private job, proven from the native
/// `task_dispatched` row and the durable kickoff message. The task row is
/// never consulted for revision, assignee, dispatch pointer or `head_sha`,
/// so a reopened and re-dispatched task keeps its historical proof.
struct PrivateDispatchBinding {
    message: store::Message,
    revision: i64,
    assignee: String,
    project: String,
}

/// A binding plus the dispatch's durable completed result: the canonical
/// typed report SHA and the exact stored result body.
pub(super) struct PrivateDispatchProof {
    binding: PrivateDispatchBinding,
    sha: Option<String>,
    body: String,
}

impl PrivateDispatchProof {
    fn verified_origin(&self, ctx: &PrivateJobContext, task: &str) -> Result<VerifiedJobOrigin> {
        VerifiedJobOrigin::for_dispatch(
            &ctx.job,
            task,
            self.binding.revision,
            &self.binding.message.id,
            &ctx.issue,
            &ctx.request,
            &self.binding.project,
        )
    }

    pub(super) fn into_result(self, timestamp: impl FnOnce() -> i64) -> PrivateResult {
        let message = self.binding.message.id;
        let digest =
            crate::delivery::private::result_digest(&message, self.sha.as_deref(), &self.body);
        PrivateResult {
            message,
            revision: self.binding.revision,
            sha: self.sha,
            body: self.body,
            digest,
            at: timestamp(),
        }
    }
}

struct RecordedPrivateDispatch {
    ctx: PrivateJobContext,
    binding: PrivateDispatchBinding,
    events: Vec<store::TaskHistoryEvent>,
}

fn verify_stable_origin(
    ctx: &PrivateJobContext,
    binding: &PrivateDispatchBinding,
    origin: &VerifiedJobOrigin,
) -> Result<()> {
    let expected = VerifiedJobOrigin::for_dispatch(
        &ctx.job,
        &origin.task,
        binding.revision,
        &origin.dispatch,
        &ctx.issue,
        &ctx.request,
        &binding.project,
    )?;
    // The dispatch event did not record authority_rev. A later member job
    // reconcile may change the request's revision; compare only re-provable fields.
    if expected.job != origin.job
        || expected.task != origin.task
        || expected.revision != origin.revision
        || expected.dispatch != origin.dispatch
        || expected.issue != origin.issue
        || expected.project != origin.project
        || expected.owner_org != origin.owner_org
        || expected.owner_sub != origin.owner_sub
    {
        return Err(Error::rejected(
            "private delivery: the recorded origin drifted from native evidence",
        ));
    }
    Ok(())
}

impl Shared {
    fn recorded_private_dispatch(
        &self,
        origin: &VerifiedJobOrigin,
    ) -> Result<RecordedPrivateDispatch> {
        let ctx = self
            .private_job_context(&origin.job)?
            .ok_or_else(|| Error::rejected("private delivery: the job is not member-private"))?;
        let task = match self.store.task(&origin.task) {
            Ok(task) => task,
            Err(Error::Rejected(_)) => {
                return Err(Error::rejected(
                    "private delivery: the recorded task is missing",
                ))
            }
            Err(error) => return Err(error),
        };
        if task.job_id != origin.job {
            return Err(Error::rejected(
                "private delivery: the recorded task belongs to another job",
            ));
        }
        let events = self.store.task_history_events(&origin.job, &origin.task)?;
        let binding =
            self.private_dispatch_binding(&ctx, &origin.task, &origin.dispatch, &events)?;
        Ok(RecordedPrivateDispatch {
            ctx,
            binding,
            events,
        })
    }

    pub(super) fn prove_live_private_completion(
        &self,
        task: &store::Task,
    ) -> Result<Option<(VerifiedJobOrigin, PrivateDispatchProof)>> {
        if task.state == "draft" && task.revision == 0 {
            return Ok(None);
        }
        // An undispatched draft has no private delivery and no result.
        let Some(dispatch) = task
            .dispatch_message
            .as_deref()
            .filter(|dispatch| !dispatch.is_empty())
        else {
            return Ok(None);
        };
        let Some(ctx) = self.private_job_context(&task.job_id)? else {
            return Ok(None);
        };
        let events = self.store.task_history_events(&task.job_id, &task.id)?;
        let binding = self.private_dispatch_binding(&ctx, &task.id, dispatch, &events)?;
        self.private_live_binding_checks(task, dispatch, &binding)?;
        if binding.message.state != "completed" {
            return Ok(None);
        }
        self.prove_private_completion(&ctx, &task.id, binding, &events)
            .map(Some)
    }

    pub(super) fn prove_historical_private_completion(
        &self,
        ctx: &PrivateJobContext,
        task: &str,
        dispatch: &str,
        events: &[store::TaskHistoryEvent],
    ) -> Result<(VerifiedJobOrigin, PrivateDispatchProof)> {
        let binding = self.private_dispatch_binding(ctx, task, dispatch, events)?;
        self.prove_private_completion(ctx, task, binding, events)
    }

    fn prove_private_completion(
        &self,
        ctx: &PrivateJobContext,
        task: &str,
        binding: PrivateDispatchBinding,
        events: &[store::TaskHistoryEvent],
    ) -> Result<(VerifiedJobOrigin, PrivateDispatchProof)> {
        let proof = self.private_dispatch_proof(ctx, task, binding, events)?;
        let origin = proof.verified_origin(ctx, task)?;
        Ok((origin, proof))
    }

    /// The settled identity of one member-private job. `Ok(None)` means
    /// the job is not member-private. A member-private job whose owner is
    /// not the globally settled queue+ledger provenance, whose ticket does
    /// not resolve uniquely, or whose project is unreadable is surfaced —
    /// never read as "not private".
    pub(super) fn private_job_context(&self, job_id: &str) -> Result<Option<PrivateJobContext>> {
        let job = self.store.job(job_id).map_err(|e| {
            Error::rejected(format!(
                "private delivery: job {job_id} cannot be read ({e})"
            ))
        })?;
        if !self.store.assist_job_has_request(job_id)? {
            return Ok(None);
        }
        let request = self.store.assist_request_for_job(job_id)?.ok_or_else(|| {
            Error::rejected(format!(
                "private delivery: job {job_id} is member-private but has no unique request \
                 owner — operator reconciliation is required"
            ))
        })?;
        // The owner must be the GLOBALLY settled queue+ledger provenance,
        // not merely one ledger row: a second principal's queue claim, a
        // half-completed bind or a mismatched planned job makes the owner
        // ambiguous and is a refusal.
        let Some((owner_org, owner_sub)) = self.store.assist_job_owner(job_id)? else {
            return Err(Error::rejected(format!(
                "private delivery: job {job_id} has no settled single owner — operator \
                 reconciliation is required"
            )));
        };
        if owner_org != request.org || owner_sub != request.sub {
            return Err(Error::rejected(format!(
                "private delivery: job {job_id}'s settled owner disagrees with its request"
            )));
        }
        let issue = job
            .issue_id
            .clone()
            .filter(|issue| !issue.is_empty())
            .ok_or_else(|| {
                Error::rejected(format!(
                    "private delivery: job {job_id} is member-private but not bound to a ticket"
                ))
            })?;
        let pm = self.pm()?;
        let (project, _) = crate::issue::write::issue_dir(&pm, &issue).map_err(|_| {
            Error::rejected(format!(
                "private delivery: job {job_id}'s ticket {issue} is not uniquely resolvable"
            ))
        })?;
        Ok(Some(PrivateJobContext {
            job,
            request,
            issue,
            project: project.key,
        }))
    }

    /// Prove one exact dispatch of a member-private job from the durable
    /// `task_dispatched` row and the kickoff message. The project is the
    /// one bound at dispatch and must still be the ticket's project: a
    /// moved ticket refuses rather than rebinding.
    fn private_dispatch_binding(
        &self,
        ctx: &PrivateJobContext,
        task_id: &str,
        dispatch: &str,
        events: &[store::TaskHistoryEvent],
    ) -> Result<PrivateDispatchBinding> {
        let mut dispatches = events.iter().filter(|event| {
            event.kind == "task_dispatched" && event.message.as_deref() == Some(dispatch)
        });
        let Some(event) = dispatches.next() else {
            return Err(Error::rejected(format!(
                "private delivery: dispatch {dispatch} has no task_dispatched event"
            )));
        };
        if dispatches.next().is_some() {
            return Err(Error::rejected(format!(
                "private delivery: dispatch {dispatch} has duplicate task_dispatched events"
            )));
        }
        let (Some(revision), Some(assignee), Some(project)) = (
            event.revision,
            event
                .assignee
                .as_deref()
                .filter(|alias| !alias.trim().is_empty()),
            event
                .project
                .as_deref()
                .filter(|key| !key.trim().is_empty()),
        ) else {
            return Err(Error::rejected(format!(
                "private delivery: dispatch {dispatch}'s task_dispatched event is incomplete"
            )));
        };
        if event.task.as_deref() != Some(task_id)
            || event.job.as_deref() != Some(ctx.job.id.as_str())
        {
            return Err(Error::rejected(format!(
                "private delivery: dispatch {dispatch}'s event names another task or job"
            )));
        }
        if project != ctx.project.as_str() {
            return Err(Error::rejected(format!(
                "private delivery: dispatch {dispatch}'s project differs from the ticket's"
            )));
        }
        let message = self.store.message(dispatch)?.ok_or_else(|| {
            Error::rejected(format!(
                "private delivery: the recorded dispatch message {dispatch} is missing"
            ))
        })?;
        if message.source != "job_dispatch"
            || message.task_id.as_deref() != Some(task_id)
            || message.alias != assignee
            || message.issue.as_deref() != Some(ctx.issue.as_str())
        {
            return Err(Error::rejected(format!(
                "private delivery: the dispatch message {dispatch} does not bind the task, \
                 worker and issue"
            )));
        }
        Ok(PrivateDispatchBinding {
            message,
            revision,
            assignee: assignee.to_string(),
            project: project.to_string(),
        })
    }

    /// A binding plus the canonical typed report SHA and the exact stored
    /// result body. Any missing, duplicated or mismatched report evidence
    /// is a refusal — the mutable `task.head_sha` is never consulted.
    fn private_dispatch_proof(
        &self,
        ctx: &PrivateJobContext,
        task_id: &str,
        binding: PrivateDispatchBinding,
        events: &[store::TaskHistoryEvent],
    ) -> Result<PrivateDispatchProof> {
        let dispatch = binding.message.id.clone();
        if binding.message.state != "completed" {
            return Err(Error::rejected(format!(
                "private delivery: dispatch {dispatch} is not complete"
            )));
        }
        let Some(result) = binding.message.result.as_ref() else {
            return Err(Error::rejected(format!(
                "private delivery: dispatch {dispatch} carries no durable result"
            )));
        };
        let sha = Self::recorded_report_sha(
            events,
            &ctx.job.id,
            task_id,
            binding.revision,
            &dispatch,
            &binding.assignee,
        )?;
        if let Some(result_sha) = result.get("sha").and_then(Value::as_str) {
            if Some(result_sha) != sha.as_deref() {
                return Err(Error::rejected(format!(
                    "private delivery: dispatch {dispatch}'s result sha disagrees with the \
                     recorded task_reported evidence"
                )));
            }
        }
        let body = Self::private_result_body(result);
        if body.is_empty() {
            return Err(Error::rejected(format!(
                "private delivery: dispatch {dispatch} carries no durable result text"
            )));
        }
        Ok(PrivateDispatchProof { binding, sha, body })
    }

    /// The live-path checks that use the mutable task row: the dispatch
    /// evidence must still describe this task's current revision, worker
    /// and worktree. Historical recovery never calls this — an old
    /// dispatch proves entirely from its own rows.
    fn private_live_binding_checks(
        &self,
        task: &store::Task,
        dispatch: &str,
        binding: &PrivateDispatchBinding,
    ) -> Result<()> {
        if binding.revision != task.revision {
            return Err(Error::rejected(format!(
                "private delivery: task {}'s revision changed while reading",
                task.id
            )));
        }
        if binding.assignee != task.assignee.as_deref().unwrap_or_default() {
            return Err(Error::rejected(format!(
                "private delivery: dispatch {dispatch}'s worker is not the task's assignee"
            )));
        }
        if binding.message.worktree.as_deref() != task.worktree.as_deref() {
            return Err(Error::rejected(format!(
                "private delivery: dispatch {dispatch} does not bind the task's worktree"
            )));
        }
        Ok(())
    }

    /// CAD-2215: the exact private origin of one assist-bound task,
    /// derived only from the settled job/request owner and the native
    /// dispatch evidence. `Ok(None)` means no dispatch or a non-private job.
    pub(super) fn private_origin(&self, task: &store::Task) -> Result<Option<VerifiedJobOrigin>> {
        let Some(dispatch) = task
            .dispatch_message
            .as_deref()
            .filter(|dispatch| !dispatch.is_empty())
        else {
            return Ok(None);
        };
        let Some(ctx) = self.private_job_context(&task.job_id)? else {
            return Ok(None);
        };
        let events = self.store.task_history_events(&task.job_id, &task.id)?;
        let binding = self.private_dispatch_binding(&ctx, &task.id, dispatch, &events)?;
        self.private_live_binding_checks(task, dispatch, &binding)?;
        let origin = crate::delivery::private::VerifiedJobOrigin::for_dispatch(
            &ctx.job,
            &task.id,
            binding.revision,
            dispatch,
            &ctx.issue,
            &ctx.request,
            &binding.project,
        )?;
        Ok(Some(origin))
    }

    /// Re-prove one recorded private delivery from native rows before any
    /// shared publication: the settled single owner, the job's current
    /// issue/project, the exact historical dispatch message with its
    /// unique dispatch/report evidence, and the stored result's canonical
    /// SHA, exact body and digest. A reopened/re-dispatched task proves
    /// through its own dispatch rows, never the mutable task pointer.
    /// Read-only; missing, duplicated or drifted evidence is a refusal.
    pub(super) fn verify_private_delivery_origin(
        &self,
        delivery: &crate::delivery::private::PrivateDelivery,
    ) -> Result<()> {
        let origin = &delivery.origin;
        if delivery.id != origin.delivery_id() {
            return Err(Error::rejected(
                "private delivery: the recorded id does not name its own origin",
            ));
        }
        let RecordedPrivateDispatch {
            ctx,
            binding,
            events,
        } = self.recorded_private_dispatch(origin)?;
        let proof = self.private_dispatch_proof(&ctx, &origin.task, binding, &events)?;
        verify_stable_origin(&ctx, &proof.binding, origin)?;
        if delivery.state != crate::delivery::private::PrivateState::Completed
            || delivery.results.len() != 1
        {
            return Err(Error::rejected(
                "private delivery: exactly one completed result is required to authorize sharing",
            ));
        }
        let result = &delivery.results[0];
        if result.message != origin.dispatch
            || result.revision != origin.revision
            || result.sha != proof.sha
            || result.body != proof.body
            || result.digest
                != crate::delivery::private::result_digest(
                    &result.message,
                    proof.sha.as_deref(),
                    &result.body,
                )
        {
            return Err(Error::rejected(
                "private delivery: the recorded result drifted from native evidence",
            ));
        }
        Ok(())
    }

    /// Re-prove one still-Running private delivery from native rows before
    /// any projection shows it: the settled single owner, the exact
    /// dispatch/job/task/revision/worker/issue/project binding, and a
    /// message that is genuinely pre-completion. A moved or deleted task,
    /// a moved/malformed dispatch message, a completed/failed/fenced
    /// message, or a row that already holds a result is a refusal — so a
    /// stale readable Running row can never evade native-completion
    /// enumeration. Read-only. As with the completed verifier, the
    /// captured `authority_rev` is preserved and never compared against a
    /// later mutable revision.
    pub(super) fn verify_private_running_origin(
        &self,
        delivery: &crate::delivery::private::PrivateDelivery,
    ) -> Result<()> {
        let origin = &delivery.origin;
        if delivery.id != origin.delivery_id() {
            return Err(Error::rejected(
                "private delivery: the recorded id does not name its own origin",
            ));
        }
        if delivery.state != crate::delivery::private::PrivateState::Running
            || !delivery.results.is_empty()
        {
            return Err(Error::rejected(
                "private delivery: a running delivery must hold no completed result",
            ));
        }
        let RecordedPrivateDispatch { ctx, binding, .. } =
            self.recorded_private_dispatch(origin)?;
        verify_stable_origin(&ctx, &binding, origin)?;
        if !matches!(
            binding.message.state.as_str(),
            "queued" | "submitting" | "running"
        ) {
            return Err(Error::rejected(format!(
                "private delivery: dispatch {} is '{}', not a running kickoff",
                origin.dispatch, binding.message.state
            )));
        }
        Ok(())
    }

    /// The native expectation of one completed private kickoff, computed
    /// exactly as recording does but without writing: the proven origin
    /// and the `PrivateResult` with the exact body, the canonical typed
    /// report SHA and its digest. Valid for the current dispatch and for
    /// an older dispatch after a reopen/re-dispatch, because it proves
    /// from the dispatch's own rows and never the task pointer.
    ///
    /// `PrivateResult::at` is a placeholder `0`: this is an expectation,
    /// not a recorded row, so callers comparing against a ledger entry
    /// must ignore the timestamp. The origin carries the request's CURRENT
    /// `authority_rev`; a later member job reconcile may legitimately
    /// change it, so a consumer must compare the stable provenance fields
    /// (job/task/revision/dispatch/issue/project/owners), not
    /// `authority_rev`.
    pub(super) fn expected_private_dispatch_result(
        &self,
        job_id: &str,
        task: &store::Task,
        message: &store::Message,
    ) -> Result<(VerifiedJobOrigin, PrivateResult)> {
        if task.job_id != job_id {
            return Err(Error::rejected(
                "private delivery: the task does not belong to the named job",
            ));
        }
        let ctx = self
            .private_job_context(job_id)?
            .ok_or_else(|| Error::rejected("private delivery: the job is not member-private"))?;
        let events = self.store.task_history_events(job_id, &task.id)?;
        let (origin, proof) =
            self.prove_historical_private_completion(&ctx, &task.id, &message.id, &events)?;
        Ok((origin, proof.into_result(|| 0)))
    }

    /// The one canonical SHA of a dispatch's durable result: the exact
    /// typed `sha` the producer wrote in the matching `task_reported`
    /// event. `None` is the explicit null a SHA-less completion records;
    /// a missing, duplicated, malformed or mismatched event is a refusal.
    /// The task's `head_sha` is mutable (`job task sha` repairs it after
    /// the report) and is never substituted for report evidence.
    fn recorded_report_sha(
        events: &[store::TaskHistoryEvent],
        job: &str,
        task: &str,
        revision: i64,
        dispatch: &str,
        assignee: &str,
    ) -> Result<Option<String>> {
        let mut reports = events.iter().filter(|event| {
            event.kind == "task_reported" && event.message.as_deref() == Some(dispatch)
        });
        let Some(report) = reports.next() else {
            return Err(Error::rejected(format!(
                "private delivery: dispatch {dispatch} has no task_reported event"
            )));
        };
        if reports.next().is_some() {
            return Err(Error::rejected(format!(
                "private delivery: dispatch {dispatch} has duplicate task_reported events"
            )));
        }
        if report.sha_bad {
            return Err(Error::rejected(format!(
                "private delivery: dispatch {dispatch}'s task_reported sha is malformed"
            )));
        }
        if report.task.as_deref() != Some(task)
            || report.job.as_deref() != Some(job)
            || report.revision != Some(revision)
            || report.alias != assignee
        {
            return Err(Error::rejected(format!(
                "private delivery: dispatch {dispatch}'s task_reported event disagrees on \
                 task/job/worker/revision"
            )));
        }
        match report.sha.as_ref().map(|sha| sha.as_deref()) {
            None => Err(Error::rejected(format!(
                "private delivery: dispatch {dispatch}'s task_reported event has no sha field"
            ))),
            Some(None) => Ok(None),
            Some(Some(sha)) if sha.trim().is_empty() => Err(Error::rejected(format!(
                "private delivery: dispatch {dispatch}'s task_reported sha is empty"
            ))),
            Some(Some(sha)) => Ok(Some(sha.to_string())),
        }
    }

    /// The durable result text of one completed message. A reported turn
    /// records `text`; an operator reconcile records the same evidence
    /// under `note` (the field the store's own SHA parsing reads). The
    /// first field with non-blank content wins, but the value recorded
    /// and digested is the EXACT stored string — trimming is used only to
    /// decide that the field carries a body, never to alter its bytes.
    /// Live recording and historical recovery therefore agree exactly.
    fn private_result_body(result: &Value) -> String {
        ["text", "note"]
            .iter()
            .filter_map(|field| result.get(*field).and_then(Value::as_str))
            .find(|body| !body.trim().is_empty())
            .unwrap_or_default()
            .to_string()
    }
}
