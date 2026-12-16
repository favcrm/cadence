use super::super::Shared;
use super::now;
use crate::delivery::{self, Record};
use crate::error::{Error, Result};
use crate::store;

impl Shared {
    /// CAD-2215: a dispatch row is not ordinary merely because it has the
    /// dispatch shape. The actual invariants:
    ///
    /// - Job mode (`task_id` present): the task and its job must be
    ///   readable and the job bound to this ticket; then
    ///   [`store::Store::assist_job_has_request`] must be false — it is an
    ///   exact `EXISTS` over any `assist_requests` ledger row (including
    ///   duplicate/ambiguous owners) plus the durable planned-queue id —
    ///   and `job.pm_alias` must have no member-assistant binding in any
    ///   state (tombstoned rows are durable; the store never deletes
    ///   them). A read error refuses.
    /// - Taskless mode: the recorded sender must be the proven local
    ///   operator or an exact registered agent identity with a
    ///   `sender_uid` and no assistant binding. Member, `cli:`/remote-CLI
    ///   principal, unattributed and unknown senders are ambiguous or
    ///   member-private and refuse.
    ///
    /// Anything unprovable stays operator-only. Names and id prefixes are
    /// never authority.
    fn ordinary_job_binding(&self, message: &store::Message) -> Result<()> {
        let issue = message.issue.as_deref().unwrap_or("?");
        if let Some(task_id) = message.task_id.as_deref() {
            let task = self.store.task(task_id).map_err(|e| {
                Error::rejected(format!(
                    "{issue}'s dispatch task {task_id} cannot be read ({e}) — operator \
                     recovery only"
                ))
            })?;
            let job = self.store.job(&task.job_id).map_err(|e| {
                Error::rejected(format!(
                    "{issue}'s dispatch job {} cannot be read ({e}) — operator recovery only",
                    task.job_id
                ))
            })?;
            if job.issue_id.as_deref() != message.issue.as_deref() {
                return Err(Error::rejected(format!(
                    "dispatch task {task_id} belongs to a job not bound to this ticket — \
                     operator recovery only"
                )));
            }
            // Any ledger or durable-acceptance request row means the job
            // is member-private, including duplicate/ambiguous owners and
            // a queued promotion that never bound its ledger row.
            return match self.store.assist_job_has_request(&job.id) {
                Ok(true) => Err(Error::rejected(format!(
                    "dispatch task {task_id} belongs to member-private job {} — never ordinary",
                    job.id
                ))),
                Ok(false) => {
                    // Bindings are never deleted (only archived/revoked),
                    // so any row for the job's PM — active or tombstoned —
                    // is durable evidence of a member/assistant origin.
                    match self.store.assistant_for_alias(&job.pm_alias) {
                        Ok(Some(_)) => Err(Error::rejected(format!(
                            "dispatch task {task_id}'s job PM {} has a member-assistant binding \
                             (including tombstoned) — ambiguous provenance; operator recovery \
                             only",
                            job.pm_alias
                        ))),
                        Ok(None) => Ok(()),
                        Err(e) => Err(Error::rejected(format!(
                            "cannot prove dispatch job {}'s PM {} is not a member assistant \
                             ({e}) — operator recovery only",
                            job.id, job.pm_alias
                        ))),
                    }
                }
                Err(e) => Err(Error::rejected(format!(
                    "cannot prove dispatch job {} is not member-private ({e}) — operator \
                     recovery only",
                    job.id
                ))),
            };
        }
        // A taskless dispatch is not ordinary by absence of a task. Its
        // recorded sender must prove a non-member origin.
        let Some(label) = message.sender.as_deref().filter(|s| !s.is_empty()) else {
            return Err(Error::rejected(format!(
                "{issue}'s dispatch has no recorded sender — provenance unproven; operator \
                 recovery only"
            )));
        };
        if label == "member" {
            return Err(Error::rejected(format!(
                "{issue}'s dispatch was sent by a member/assistant principal — never ordinary"
            )));
        }
        // Only the proven local operator is ordinary without an agent
        // identity.
        if label == "operator" {
            return Ok(());
        }
        // `cli:<canonical>` is a remote CLI *principal* in the member
        // role, not the operator. Without an authoritative recorded
        // operator entitlement it is ambiguous/private and must never
        // mint ordinary provenance.
        if label.starts_with("cli:") {
            return Err(Error::rejected(format!(
                "{issue}'s dispatch was sent by the remote CLI principal {label} (member role) \
                 — no operator entitlement is recorded; operator recovery only"
            )));
        }
        if message.sender_uid.is_none() {
            return Err(Error::rejected(format!(
                "{issue}'s dispatch names sender {label} without an agent uid — provenance \
                 unproven; operator recovery only"
            )));
        }
        match self.store.assistant_for_alias(label) {
            Ok(Some(_)) => Err(Error::rejected(format!(
                "{issue}'s dispatch was sent by member assistant {label} — never ordinary"
            ))),
            Ok(None) => Ok(()),
            Err(e) => Err(Error::rejected(format!(
                "cannot prove {issue}'s dispatch sender {label} is not a member assistant \
                 ({e}) — operator recovery only"
            ))),
        }
    }

    /// CAD-2215: the exact native dispatch row a provenance reference
    /// must name. The store is the authority; the reference string is
    /// never trusted on its own.
    fn dispatch_row(
        &self,
        issue: &str,
        project: &str,
        worker: &str,
        dispatch: &str,
    ) -> Result<store::Message> {
        let message = self.store.message(dispatch)?.ok_or_else(|| {
            Error::rejected(format!(
                "{issue}'s delivery receipt {dispatch} is not a native message — operator \
                 recovery only"
            ))
        })?;
        // The authoritative ordinary shapes: a plain issue dispatch has
        // `source=dispatch` and no task; a real task dispatch has
        // `source=job_dispatch` and a task. Any other pairing (including
        // a task on a plain dispatch) is not ordinary.
        let shape_ok = matches!(
            (message.source.as_str(), message.task_id.as_deref()),
            ("dispatch", None) | ("job_dispatch", Some(_))
        );
        if !shape_ok
            || message.issue.as_deref() != Some(issue)
            || message.alias != worker
            || message
                .worktree
                .as_deref()
                .is_none_or(|lane| lane.trim().is_empty())
        {
            return Err(Error::rejected(format!(
                "{issue}'s delivery receipt {dispatch} is not one of the two ordinary dispatch \
                 shapes binding this ticket, worker and lane — operator recovery only"
            )));
        }
        if matches!(message.state.as_str(), "unknown" | "failed") {
            return Err(Error::rejected(format!(
                "{issue}'s delivery receipt {dispatch} is {} — its outcome must be reconciled \
                 by the operator before any ordinary effect",
                message.state
            )));
        }
        // The stored project must be the exact project that holds this
        // ticket — a matching issue id with a different project is not
        // ordinary either.
        let pm = self.pm()?;
        let ticket = crate::issue::board::find_issue(&pm.dir, issue).map_err(|_| {
            Error::rejected(format!(
                "{issue}'s delivery receipt {dispatch} names no ticket the tracker holds — \
                 operator recovery only"
            ))
        })?;
        if ticket.project != project {
            return Err(Error::rejected(format!(
                "{issue}'s delivery receipt {dispatch} names project {project}, but the \
                 ticket belongs to {} — operator recovery only",
                ticket.project
            )));
        }
        // A dispatch row is not ordinary by shape: a promoted member-private
        // job can produce one too.
        self.ordinary_job_binding(&message)?;
        Ok(message)
    }

    /// The native receipt behind a record's origin.
    fn dispatch_receipt(&self, rec: &Record) -> Result<store::Message> {
        let Some(dispatch) = rec.origin.verified_ordinary() else {
            return Err(Error::rejected(format!(
                "{}'s delivery record has no exact native dispatch receipt — operator \
                 recovery only",
                rec.issue
            )));
        };
        self.dispatch_row(&rec.issue, &rec.project, &rec.worker, dispatch)
    }

    /// Revalidate the exact receipt before an ordinary transition.
    /// Unknown or unverifiable is refused, never treated as ordinary.
    pub(in crate::daemon) fn require_ordinary(
        &self,
        rec: &Record,
        verb: &str,
    ) -> Result<store::Message> {
        self.dispatch_receipt(rec)
            .map_err(|error| Error::rejected(format!("{verb} refused: {error}")))
    }

    /// Open the loop's record for a ticket the daemon's own dispatch just
    /// sent to `worker`. `dispatch` is the accepted kickoff message id —
    /// the exact native receipt the record stands on; this constructor is
    /// the only way ordinary work enters the loop.
    ///
    /// A live verified record is kept (a duplicate dispatch is not a new
    /// loop). A finished one is replaced. A pre-provenance record that
    /// happens to sit on the ticket key is moved to its own legacy key
    /// first, so the upgrade never destroys recovery evidence.
    pub(in crate::daemon) fn delivery_start(
        &self,
        id: &str,
        project: &str,
        worker: &str,
        dispatch: &str,
    ) -> Result<()> {
        if dispatch.trim().is_empty() {
            return Err(Error::rejected(
                "a delivery record needs the accepted dispatch receipt it follows",
            ));
        }
        // The reference must resolve to the exact native dispatch row for
        // this ticket, project, worker and lane — an arbitrary string is
        // never provenance.
        let receipt = self.dispatch_row(id, project, worker, dispatch)?;
        // The recorded clock is this receipt's own `created`, never the
        // latest issue/worker turn (which may be unrelated private work).
        let dispatched_at = if receipt.created > 0.0 {
            receipt.created.floor() as i64
        } else {
            now()
        };
        let _g = self.delivery_lock.lock().unwrap_or_else(|e| e.into_inner());
        let mut all = delivery::load(&self.state_dir)?;
        if all
            .get(id)
            .is_some_and(|r| !r.state.terminal() && r.origin.is_verified_ordinary())
        {
            return Ok(());
        }
        if let Some(prior) = all.get(id).filter(|r| !r.origin.is_verified_ordinary()) {
            let legacy = delivery::legacy_key(id, "pre-2215");
            let candidate = prior.clone();
            all.insert(legacy, candidate);
        }
        let mut rec = Record::new_ordinary(id, project, worker, now(), dispatch);
        rec.dispatched_at = dispatched_at;
        all.insert(id.to_string(), rec);
        delivery::save(&self.state_dir, &all)
    }

    /// CAD-484: admit a report's ticket for operator recovery when no
    /// exact native dispatch receipt proves it ordinary. The record is
    /// stored under its own legacy key — it never takes the ticket key an
    /// ordinary loop owns, and the router never routes it. `report` names
    /// the file purely to make the legacy key stable, never as evidence.
    pub(in crate::daemon) fn delivery_adopt(
        &self,
        id: &str,
        project: &str,
        worker: &str,
        dispatched_at: i64,
        report: &str,
    ) -> Result<()> {
        let _g = self.delivery_lock.lock().unwrap_or_else(|e| e.into_inner());
        let mut all = delivery::load(&self.state_dir)?;
        if all
            .get(id)
            .is_some_and(|r| r.origin.is_verified_ordinary() && !r.state.terminal())
        {
            return Ok(());
        }
        let key = delivery::legacy_key(id, report);
        if all.contains_key(&key) {
            return Ok(());
        }
        let mut rec = Record::new(id, project, worker, now());
        rec.dispatched_at = dispatched_at;
        rec.note = Some(
            "delivery candidate with no exact native dispatch receipt — operator recovery \
             only; nothing was routed, published or merged"
                .to_string(),
        );
        // Operator recovery reference only: the report this candidate was
        // adopted from, never provenance.
        rec.legacy_recovery = Some(delivery::LegacyRecovery {
            report: report.to_string(),
            unverified: true,
        });
        all.insert(key, rec);
        delivery::save(&self.state_dir, &all)
    }

    pub(in crate::daemon) fn unattended_worker_complete(
        &self,
        issue: &str,
        worker: &str,
        marker: &mut Option<String>,
        head: &str,
    ) -> Result<bool> {
        let turn = self.store.worker_issue_turn(issue, worker)?;
        let turn = turn.ok_or_else(|| {
            Error::invalid(
            "unattended_completion_missing",
            "the done report has no native owned worker turn; operator must inspect the dispatch",
        )
        })?;
        match turn.state.as_str() {
            "queued" | "running" => Ok(false),
            "completed" if turn.sha.as_deref() == Some(head) => Ok(true),
            "completed" => {
                let error = Error::invalid(
                    "unattended_completion_revision",
                    format!(
                        "worker turn {} completed without the done report's exact revision {head}; operator must inspect its durable result",
                        turn.id
                    ),
                );
                *marker = Some(turn.id);
                Err(error)
            }
            "failed" => {
                let error = Error::invalid(
                    "unattended_completion_failed",
                    format!(
                        "worker turn {} definitively failed; inspect its durable failure, restore provider availability, resume the lane with `cadence agent resume {}` and explicitly start a new owned turn — do not relabel the failed result as completed",
                        turn.id, worker
                    ),
                );
                *marker = Some(turn.id);
                Err(error)
            }
            _ => {
                let error = Error::invalid(
                    "unattended_completion_unresolved",
                    format!(
                        "worker turn {} is {}; reconcile its owned outcome before continuing, never replay it",
                        turn.id, turn.state
                    ),
                );
                *marker = Some(turn.id);
                Err(error)
            }
        }
    }
}
