use super::super::job_events_opaque;
use super::super::*;
use super::{
    reject_unknown_fields, AssistPromotion, MemberCaller, MemberReprove, ASSIST_REQUEST_BATCH,
    MEMBER_JOB_ISSUE_UNAVAILABLE,
};

impl Shared {
    /// `member_job_request` — durable, idempotent member job request on
    /// `(org, sub, request_key)`.
    ///
    /// Every valid request is ACCEPTED before any job publication: the
    /// `assist_request_queue` row is the single durable record, so an
    /// issue already held by another nonterminal job yields a pending
    /// request (promoted autonomously once the issue is free) rather than
    /// an occupancy-dependent refusal or a second job.
    ///
    /// The immediate receipt is occupancy-independent and identical on a
    /// replay: exactly `{request_id, status:"accepted"}`. It names no job,
    /// no holder and no pending/created state. Owner-scoped detail (the
    /// eventual authorized job id and whether it is pending/created) is
    /// read through `member_job_list.requests`.
    ///
    /// CAD-2215: a request names a tracker `issue` and must resolve —
    /// uniquely — to a project THIS member may read NOW. An unreadable,
    /// ambiguous or withdrawn issue refuses opaquely before any durable
    /// write. The canonical job, once promoted, is `open` with the
    /// member's bound assistant as `pm_alias` (it REQUESTS and follows,
    /// never approves/dispatches) and a draft task carrying the request's
    /// title/acceptance. Nothing auto-dispatches: operator/PM approval
    /// still gates the kickoff. One leaf issue still maps to one
    /// non-terminal job.
    pub(in crate::daemon) fn rpc_member_job_request(
        &self,
        params: &Value,
        peer_pid: u32,
    ) -> Result<Value> {
        reject_unknown_fields(
            params,
            &[
                "member_envelope",
                "title",
                "request_key",
                "issue",
                "body",
                "acceptance",
            ],
            "member job request",
        )?;
        // One publication section per daemon: authority is re-proven and
        // the request ledger re-read only after the lock, so a waiter sees
        // the committed winner. Poison fails closed.
        let _publication = self
            .app_screen
            .member_job_lock
            .write()
            .map_err(|_| Error::internal("member job publication lock poisoned"))?;
        let member = self.member_caller(
            params,
            peer_pid,
            "member job request",
            "job_request",
            crate::assistant_actor::AssistScope::Jobs,
            None,
        )?;
        let title = required_str(params, "title")?;
        let request_key = required_str(params, "request_key")?;
        if title.trim().is_empty() || request_key.trim().is_empty() {
            return Err(Error::rejected(
                "member job request needs a nonempty title and request_key",
            ));
        }
        if request_key.len() > 200
            || !request_key
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.' | ':'))
        {
            return Err(Error::rejected(
                "request_key must be <= 200 chars of the id grammar",
            ));
        }
        // CAD-2215: the tracker issue is the request's project scope. It is
        // required, and it must resolve to a project this member may read
        // NOW — before the acceptance row is written. An unreadable,
        // ambiguous or withdrawn issue refuses opaquely with no durable
        // effect.
        let issue = required_str(params, "issue")?;
        if issue.trim().is_empty() {
            return Err(Error::rejected("member job request needs a nonempty issue"));
        }
        let body = optional_str(params, "body").unwrap_or_default();
        let acceptance = optional_str(params, "acceptance").unwrap_or_default();
        // The member's own project scope: readable projects and the
        // issue→project map, read from the tracker + project policy. A
        // member never has the operator's unrestricted (`None`) scope.
        let scope = self.member_project_scope(&member)?;
        self.member_issue_readable(&scope, issue)?;
        // The one occupancy-independent receipt: a fresh request and a
        // replay answer identically, naming neither a job nor the issue's
        // current availability. Owner-scoped detail (`pending`/`created`,
        // the eventual authorized job id) is read through `job_list`.
        let receipt = json!({
            "request_id": store::assist_request_id(&member.org, &member.sub, request_key),
            "status": "accepted",
        });
        // A queued request owns its receipt even if a crash left a bound job
        // before all promotion effects completed. Do not expose or require
        // access to that internal job to replay the acceptance.
        let queued = self
            .store
            .assist_request_queued(&member.org, &member.sub, request_key)?;
        if queued.is_none() {
            // Legacy requests have no queue row. Their existing job still
            // must be readable and bound to the requested issue.
            if let Some(job) =
                self.store
                    .assist_request_job(&member.org, &member.sub, request_key)?
            {
                self.member_job_for_read(&member, &scope, &job)?;
                self.revalidate_member_job_read(params, &member, &scope, "job_request", None)?;
                let existing = self.member_job_for_read(&member, &scope, &job)?;
                if existing.issue_id.as_deref() != Some(issue) {
                    return Err(Error::rejected(
                        "member job request replay refused: this request_key is already \
                         recorded against a different issue",
                    ));
                }
                return Ok(receipt);
            }
        }
        // A queued replay revalidates its recorded issue. Promotion belongs
        // to the joined worker, never to request-time work.
        let _record = match queued {
            Some(record) => {
                if record.issue != issue {
                    return Err(Error::rejected(
                        "member job request replay refused: this request_key is already \
                         recorded against a different issue",
                    ));
                }
                // CAD-2215: a replay must not confirm a request whose job the
                // member can no longer reach. The job's OWN issue is what a
                // later read is admitted against, so re-prove it here. This
                // deliberately does not consult the ownership ledger: the
                // receipt never depended on the internal job, and the crash
                // window (queue row not yet completed, issue unchanged) still
                // replays. Only a job whose issue has become unreadable — the
                // reachable form of losing access — refuses.
                if let Ok(job) = self.store.job(&record.planned_job_id) {
                    if let Some(bound) = job.issue_id.as_deref() {
                        if self.member_issue_readable(&scope, bound).is_err() {
                            return Err(Error::rejected(
                                "member job request replay refused: the job recorded for this \
                                 request_key is no longer readable",
                            ));
                        }
                    }
                }
                record
            }
            None => {
                // Fresh acceptance: the durable row lands BEFORE any job
                // publication, so an occupied issue cannot turn a valid
                // request into a refusal. The enqueue transaction owns the
                // no-retarget rule for a concurrent second caller.
                self.store.assist_request_enqueue(
                    &member.org,
                    &member.sub,
                    request_key,
                    issue,
                    title,
                    body,
                    acceptance,
                    &member.credential_id,
                )?
            }
        };
        // The durable row already exists (fresh or an earlier acceptance).
        // No promotion is attempted here: the immediate receipt must not
        // depend on hidden occupancy, timing or the tracker. Wake the joined
        // worker so the accepted work is event-driven; this call is the
        // same admission path whether the issue is free or held.
        self.assist_requests_changed.notify_all();
        Ok(receipt)
    }

    /// CAD-2215: attempt to turn one accepted request into its canonical
    /// draft job. `Ok(Some(job))` means the job now exists (created by this
    /// attempt or adopted after a crash); `Ok(None)` means the issue is
    /// still held or the tracker is busy, so the request stays pending.
    ///
    /// Only the joined autonomous worker calls this. The request's ORIGINAL
    /// recorded credential is re-proven live before any publication — never
    /// the member's latest — through the daemon's enrolled `hosted-board`
    /// `assist.revalidate` service bearer. A missing original credential or
    /// a missing service binding fails closed. Current project/issue
    /// authority is re-read under the tracker lock immediately before the
    /// job row is written.
    fn assist_request_promote(
        &self,
        member: &MemberCaller,
        record: &store::AssistRequestQueued,
        scope: &Option<super::super::identity::ProjectScope>,
    ) -> Result<Option<String>> {
        if record.credential_id.trim().is_empty() {
            return Err(Error::rejected(
                "member job request promotion refused: the request has no recorded \
                 original credential",
            ));
        }
        // Use the id persisted at acceptance — never a fresh derivation —
        // so a replay/crash-adoption targets exactly the queued request's
        // own canonical job and delivery provenance matches before the
        // ledger exists.
        let job_id = record.planned_job_id.clone();
        // Re-prove the request's ORIGINAL credential and current issue
        // binding BEFORE any branch decision, including the occupancy check.
        // An unavailable authority/service therefore reports the same
        // truthful outcome whether the issue is free or held; it can never
        // become a side channel for a hidden occupant. Each effect path then
        // rechecks the current issue scope again immediately before writing.
        self.reprove_member_job_promotion(member, record, scope)?;
        if !self.store.assist_queue_promotion_unambiguous(record)? {
            return Err(Error::rejected(
                "member job request promotion refused: provenance unavailable",
            ));
        }
        // An already-bound ledger is authoritative: never mint a second job.
        // The idempotent recovery (subscription + notice) is still an
        // effect, and the top reproof above covers it.
        if let Some(job) =
            self.store
                .assist_request_job(&member.org, &member.sub, &record.request_key)?
        {
            let Some(row) = self.store.job_opt(&job)? else {
                return Err(Error::rejected(MEMBER_JOB_ISSUE_UNAVAILABLE));
            };
            if row.issue_id.as_deref() != Some(record.issue.as_str()) {
                return Err(Error::rejected(MEMBER_JOB_ISSUE_UNAVAILABLE));
            }
            self.member_issue_readable(&self.member_project_scope(member)?, &record.issue)?;
            self.finish_assist_promotion(member, record, &job)?;
            return Ok(Some(job));
        }
        let spec_path = self.assist_job_spec_path(&job_id);
        // A job row without its ledger is a partial publication from a
        // crashed attempt. Distinguish "absent" from a store failure — a
        // failed read is never treated as an absent job — then adopt only
        // when every immutable field and artifact byte matches this request.
        match self.store.job_opt(&job_id)? {
            Some(existing) => {
                let expected =
                    Self::assist_job_spec_text(&record.title, &record.body, &record.acceptance);
                let artifact_matches = std::fs::read(&spec_path)
                    .ok()
                    .is_some_and(|bytes| bytes == expected.as_bytes());
                if existing.pm_alias != member.alias
                    || existing.issue_id.as_deref() != Some(record.issue.as_str())
                    || existing.spec_path != spec_path.to_string_lossy().as_ref()
                    || !artifact_matches
                {
                    return Err(Error::rejected(MEMBER_JOB_ISSUE_UNAVAILABLE));
                }
                // Adoption binds the ownership ledger and completes the
                // idempotent effects; the top reproof covers the original
                // credential, and the current issue scope is rechecked here
                // immediately before the write.
                self.member_issue_readable(&self.member_project_scope(member)?, &record.issue)?;
                let bound = self.store.assist_request_bind(
                    &member.org,
                    &member.sub,
                    &record.request_key,
                    &existing.id,
                    &record.title,
                    &record.body,
                    &record.acceptance,
                    &record.credential_id,
                )?;
                self.finish_assist_promotion(member, record, &bound)?;
                Ok(Some(bound))
            }
            None => {
                // An ordinary nonterminal job holds the issue: nothing to
                // prove or publish yet. `create_job` re-checks inside its
                // own transaction.
                if self.store.has_open_job_for_issue(&record.issue)? {
                    return Ok(None);
                }
                // The top reproof already proved the original credential;
                // nothing to repeat before the occupancy check.
                // Serialize the final scope proof with supported tracker
                // writes. The caller may already hold `member_job_lock`;
                // never wait for the tracker writer and risk a lock-order
                // deadlock.
                let pm = self.pm()?;
                let Some(_tracker_guard) = pm.try_lock()? else {
                    return Ok(None); // tracker busy: the next sweep retries
                };
                // Re-read the issue binding immediately before publishing. A
                // revoked grant or a withdrawn issue fails closed; nothing is
                // created.
                self.member_issue_readable(&self.member_project_scope(member)?, &record.issue)?;
                if self.store.has_open_job_for_issue(&record.issue)? {
                    return Ok(None);
                }
                let (spec_path, spec_created) =
                    self.assist_job_spec(&job_id, &record.title, &record.body, &record.acceptance)?;
                let spec_sha = match sha256_file(std::path::Path::new(&spec_path)) {
                    Some(sha) => sha,
                    None => {
                        if spec_created {
                            std::fs::remove_file(&spec_path)?;
                        }
                        return Err(Error::internal("assist job spec could not be hashed"));
                    }
                };
                // Create the real job bound to the assistant alias as its PM
                // (the assistant tracks, never auto-dispatches) and to the
                // requested tracker issue. Nothing here approves, promotes or
                // dispatches.
                let created = self.store.create_job(
                    &job_id,
                    Some(&record.title),
                    &spec_path,
                    &spec_sha,
                    &member.alias,
                    Some(&record.issue),
                    None,
                    None,
                    2,
                    None,
                    Some(&record.title),
                    None,
                    None,
                    None,
                    None, // no assignee: a draft task awaits the operator's dispatch
                    if record.acceptance.is_empty() {
                        None
                    } else {
                        Some(record.acceptance.as_str())
                    },
                );
                let (_dup, job) = match created {
                    Ok(created) => created,
                    Err(error) => {
                        if spec_created {
                            // The no-clobber spec belongs to this attempt.
                            std::fs::remove_file(&spec_path)?;
                        }
                        return match error {
                            // A lane that claimed the issue in the race is a
                            // contention outcome, not a request failure: the
                            // accepted request stays pending. Every rejection
                            // is answered without naming a holder.
                            Error::Rejected(_) => Ok(None),
                            other => Err(other),
                        };
                    }
                };
                let bound = self.store.assist_request_bind(
                    &member.org,
                    &member.sub,
                    &record.request_key,
                    &job.id,
                    &record.title,
                    &record.body,
                    &record.acceptance,
                    &record.credential_id,
                )?;
                self.finish_assist_promotion(member, record, &bound)?;
                Ok(Some(bound))
            }
        }
    }

    /// Re-prove the request's ORIGINAL recorded credential (never the
    /// member's latest) and the member's CURRENT issue binding before every
    /// promotion or crash-recovery effect. An empty envelope selects the
    /// daemon's enrolled `hosted-board` `assist.revalidate` service bearer;
    /// a missing service binding fails closed.
    fn reprove_member_job_promotion(
        &self,
        member: &MemberCaller,
        record: &store::AssistRequestQueued,
        scope: &Option<super::super::identity::ProjectScope>,
    ) -> Result<()> {
        self.member_authority_live(
            "",
            member,
            MemberReprove {
                operation: "job_request",
                scope: "assist.jobs",
                job_id: None,
                op_credential_id: Some(&record.credential_id),
            },
            "member job request promotion",
        )?;
        self.member_issue_readable(scope, &record.issue)
    }

    /// Finish the exact queued request only while its queue and ledger
    /// provenance remain unique. The subscription and notice are idempotent;
    /// a crash before completion can safely retry them.
    fn finish_assist_promotion(
        &self,
        member: &MemberCaller,
        record: &store::AssistRequestQueued,
        job: &str,
    ) -> Result<()> {
        if job != record.planned_job_id || !self.store.assist_queue_promotion_unambiguous(record)? {
            return Err(Error::rejected(
                "member job request promotion refused: provenance unavailable",
            ));
        }
        self.store
            .job_subscribe(job, &member.org, &member.sub, &member.assistant_id)?;
        self.store.assist_request_notice(job)?;
        if !self.store.assist_queue_promotion_unambiguous(record)? {
            return Err(Error::rejected(
                "member job request promotion refused: provenance unavailable",
            ));
        }
        self.store
            .assist_request_complete(&member.org, &member.sub, &record.request_key)
    }

    /// CAD-2215: autonomous promotion sweep — the daemon watch calls this
    /// on its own cadence. Pending accepted requests progress without the
    /// requester being connected: each is re-proven with its ORIGINAL
    /// recorded credential through the daemon's enrolled `hosted-board`
    /// `assist.revalidate` service bearer, its current project/issue
    /// binding is re-read, and it is promoted only while the issue is
    /// free. A revoked member, a withdrawn grant or an inaccessible issue
    /// is refused (no job), never bypassed.
    ///
    /// Returns one outcome per visited request so the watch log and an
    /// independent test can witness each attempt without elapsed-time
    /// assumptions: `created`, `pending` (issue held / tracker busy),
    /// `refused` (authority, binding or issue no longer admits), `failed`
    /// (an unexpected store/effect error).
    pub(crate) fn route_member_job_requests(&self) -> Result<Vec<AssistPromotion>> {
        // Never publish durable job/spec state while the daemon is closing
        // for shutdown or sits in the operator's manual execution fence.
        if self.closing.load(std::sync::atomic::Ordering::SeqCst) || self.execution_mode.fenced() {
            return Ok(Vec::new());
        }
        let pending = self.store.assist_requests_pending(ASSIST_REQUEST_BATCH)?;
        let mut outcomes = Vec::with_capacity(pending.len());
        for record in pending {
            // Bounded and shutdown-responsive: never start another store or
            // external revalidation step once the daemon is closing. An
            // in-flight request finishes within its single bounded pull.
            if self.closing.load(std::sync::atomic::Ordering::SeqCst) {
                break;
            }
            let outcome = match self.app_screen.member_job_lock.write() {
                Ok(_publication) => self.promote_autonomous(&record),
                Err(_) => "failed",
            };
            if outcome != "created" {
                // Persist the truthful reason and rotate this row to the
                // back so a permanently blocked request cannot starve the
                // bound's tail.
                self.store.assist_request_attempted(
                    &record.org,
                    &record.sub,
                    &record.request_key,
                    outcome,
                )?;
            }
            outcomes.push(AssistPromotion {
                request_id: record.request_id.clone(),
                outcome,
            });
        }
        Ok(outcomes)
    }

    /// Test-only driver: invoke the SAME promotion sweep the daemon watch
    /// runs, so a fixture that never starts the watch can still exercise
    /// the real guard and receive the per-request `(request_id, outcome)`
    /// witness. It fabricates no job, skips no re-proof and changes no
    /// authority — it is a call into the production sweep.
    #[cfg(feature = "test-seam")]
    #[doc(hidden)]
    pub fn sweep_member_job_requests_for_test(&self) -> Result<Vec<AssistPromotion>> {
        self.route_member_job_requests()
    }

    /// One pending request's autonomous attempt. A missing/revoked binding
    /// and an inaccessible issue refuse before any effect; the promotion
    /// itself re-proves the recorded original credential.
    fn promote_autonomous(&self, record: &store::AssistRequestQueued) -> &'static str {
        let binding = match self.store.assistant_binding(&record.org, &record.sub) {
            Ok(Some(binding)) if binding.is_active() => binding,
            Ok(_) => return "refused",
            Err(_) => return "failed",
        };
        let member = MemberCaller {
            org: record.org.clone(),
            sub: record.sub.clone(),
            assistant_id: binding.assistant_id.clone(),
            alias: binding.alias.clone(),
            conversation_id: binding.conversation_id.clone(),
            state: binding.state.clone(),
            credential_id: record.credential_id.clone(),
        };
        let scope = match self.member_project_scope(&member) {
            Ok(scope) => scope,
            Err(_) => return "failed",
        };
        if self.member_issue_readable(&scope, &record.issue).is_err() {
            return "refused";
        }
        match self.assist_request_promote(&member, record, &scope) {
            Ok(Some(_)) => "created",
            Ok(None) => "pending",
            Err(Error::Rejected(_)) => "refused",
            Err(_) => "failed",
        }
    }

    /// Write the member's job request to a bounded spec file the job
    /// records — daemon-owned storage, never a caller path. The spec
    /// carries the title/body/acceptance verbatim so the kickoff reads
    /// exactly what the member asked for.
    ///
    /// The text lands through a private temp file and is published without
    /// replacing a prior artifact. `Ok((path, true))` means this call
    /// published it; `Ok((path, false))` means an identical spec from an
    /// earlier crashed attempt is reused — a differing artifact fails
    /// closed and is never overwritten.
    fn assist_job_spec(
        &self,
        job_id: &str,
        title: &str,
        body: &str,
        acceptance: &str,
    ) -> Result<(String, bool)> {
        let path = self.assist_job_spec_path(job_id);
        let dir = path
            .parent()
            .ok_or_else(|| Error::internal("assist job spec path has no directory"))?;
        std::fs::create_dir_all(dir)?;
        let bounded = Self::assist_job_spec_text(title, body, acceptance);
        use std::io::Write;
        let mut temp = tempfile::NamedTempFile::new_in(dir)?;
        if let Err(error) = temp.write_all(bounded.as_bytes()) {
            temp.close()?;
            return Err(error.into());
        }
        match temp.persist_noclobber(&path) {
            Ok(_) => Ok((path.to_string_lossy().to_string(), true)),
            Err(error) => {
                let tempfile::PersistError { error, file } = error;
                file.close()?;
                if error.kind() != std::io::ErrorKind::AlreadyExists {
                    return Err(error.into());
                }
                // A crash after publishing the spec but before the job row
                // leaves this request's own bytes; reuse only an exact
                // match, never overwrite.
                let existing = std::fs::read(&path)?;
                if existing == bounded.as_bytes() {
                    Ok((path.to_string_lossy().to_string(), false))
                } else {
                    Err(Error::rejected(
                        "member job request is partially recorded; no artifact was changed",
                    ))
                }
            }
        }
    }

    /// The exact redacted/bounded spec bytes a request publishes — shared by
    /// publication and by crash-adoption verification, so the two can never
    /// disagree.
    fn assist_job_spec_text(title: &str, body: &str, acceptance: &str) -> String {
        let text = format!("# {title}\n\n{body}\n\n## Acceptance\n\n{acceptance}\n");
        // Same redaction a stored chat body gets — a member's free text is
        // scanned before it becomes a job spec.
        let redacted = match crate::secret::redact_text(&text) {
            Ok(r) => r,
            Err(_) => "[withheld: secret scan unavailable]".to_string(),
        };
        let mut bounded = redacted;
        if bounded.len() > 48_000 {
            let mut cut = 48_000;
            while cut > 0 && !bounded.is_char_boundary(cut) {
                cut -= 1;
            }
            bounded.truncate(cut);
        }
        bounded
    }

    /// The daemon-owned spec path a canonical job records. Deterministic so
    /// a crashed request can verify and adopt its own artifact.
    fn assist_job_spec_path(&self, job_id: &str) -> std::path::PathBuf {
        self.state_dir
            .join("assist_jobs")
            .join(format!("{job_id}.md"))
    }

    fn member_project_scope(
        &self,
        member: &MemberCaller,
    ) -> Result<Option<super::super::identity::ProjectScope>> {
        self.project_scope_for_actor(&crate::project_policy::policy_user_actor(&member.sub))
    }

    /// The owner's accepted request rows. Recomputed for the final
    /// reproof so a status advance between projections refuses/retries
    /// instead of mixing snapshots.
    fn member_request_rows(
        &self,
        member: &MemberCaller,
        readable: &std::collections::BTreeSet<String>,
        projects: &std::collections::HashMap<String, String>,
        jobs: &[String],
        worker_running: bool,
    ) -> Result<Vec<Value>> {
        Ok(self
            .store
            .assist_requests_queued(&member.org, &member.sub)?
            .into_iter()
            .filter(|request| {
                projects
                    .get(&request.issue)
                    .is_some_and(|project| readable.contains(project))
            })
            .map(|request| {
                // A bound job is only owner-visible once every required
                // effect (ledger, subscription, inert notice) is durable.
                // Until then the row reads `pending` with no job id, so a
                // crash-interrupted bind can never masquerade as complete.
                // `jobs` is sorted by the scoped store query. A completed
                // flag alone cannot prove that a corrupted queue/ledger
                // binding still names this owner's readable planned job.
                let complete = request.completed
                    && request.job.as_ref().is_some_and(|job| {
                        job == &request.planned_job_id && jobs.binary_search(job).is_ok()
                    });
                let reason = if complete {
                    None
                } else if request.completed {
                    // A completed but unprovable binding cannot be retried by
                    // the worker as a pending request.
                    Some("promotion_attempt_failed")
                } else if !worker_running {
                    // No joined autonomous worker is running: this accepted
                    // request cannot progress and must not read as merely
                    // waiting on a free issue.
                    Some("promotion_worker_unavailable")
                } else {
                    match request.last_outcome.as_deref() {
                        // The sweep could not re-prove the request's original
                        // credential (or the daemon's service bearer is
                        // absent/unauthorized). No occupancy is disclosed.
                        Some("refused") => Some("promotion_unavailable"),
                        Some("failed") => Some("promotion_attempt_failed"),
                        _ => None,
                    }
                };
                json!({
                    "request_id": request.request_id,
                    "issue": request.issue,
                    "status": if complete { "created" } else { "pending" },
                    "job": if complete { request.job } else { None },
                    "reason": reason,
                })
            })
            .collect())
    }

    /// The owner's own private delivery rows, filtered by the current
    /// readable project and re-proved against the unique original assist
    /// request, its job and the job's issue. Subscribers and other members
    /// never match; storage errors fail closed; anything unproved is
    /// omitted.
    fn member_private_deliveries(
        &self,
        member: &MemberCaller,
        readable: &std::collections::BTreeSet<String>,
        projects: &std::collections::HashMap<String, String>,
        jobs: &[String],
    ) -> Result<(Vec<Value>, bool)> {
        let all = crate::delivery::private::load(&self.state_dir)?;
        let mut owner_jobs = Vec::new();
        for job in jobs {
            if self
                .store
                .assist_job_owner(job)?
                .is_some_and(|owner| owner.0 == member.org && owner.1 == member.sub)
            {
                owner_jobs.push(job.as_str());
            }
        }
        let mut unavailable = self.unavailable_private_completions(owner_jobs, &all)?;
        let mut rows = Vec::new();
        for delivery in crate::delivery::private::readable(
            &all,
            crate::delivery::private::Reader::Owner {
                org: &member.org,
                sub: &member.sub,
            },
        ) {
            let Some(project) = projects.get(&delivery.origin.issue) else {
                continue;
            };
            if !readable.contains(project) || project.as_str() != delivery.origin.project {
                continue;
            }
            if unavailable.contains(&delivery.origin.dispatch) {
                continue;
            }
            // Use the same global settled-provenance rule as job reads. An
            // owner-only queue scan misses another principal claiming this
            // job, and must not authorize an ambiguous delivery.
            let Some((owner_org, owner_sub)) = self.store.assist_job_owner(&delivery.origin.job)?
            else {
                continue;
            };
            if owner_org != member.org || owner_sub != member.sub {
                continue;
            }
            let job = self.store.job(&delivery.origin.job)?;
            if job.issue_id.as_deref() != Some(delivery.origin.issue.as_str()) {
                continue;
            }
            if (delivery.state == crate::delivery::private::PrivateState::Completed
                && self.verify_private_delivery_origin(delivery).is_err())
                || (delivery.state == crate::delivery::private::PrivateState::Running
                    && self.verify_private_running_origin(delivery).is_err())
            {
                unavailable.insert(delivery.origin.dispatch.clone());
                continue;
            }
            rows.push(delivery.to_json());
        }
        Ok((rows, unavailable.is_empty()))
    }

    /// The requested tracker issue must resolve — UNIQUELY — to exactly one
    /// project the member may read right now. A missing issue, an id present
    /// in several projects, a project without a member grant and an absent
    /// member project scope all answer the same opaque text: the caller
    /// cannot tell them apart, and no tracker id is echoed back.
    fn member_issue_readable(
        &self,
        scope: &Option<super::super::identity::ProjectScope>,
        issue: &str,
    ) -> Result<()> {
        let Some((readable, projects)) = scope.as_ref() else {
            return Err(Error::rejected(MEMBER_JOB_ISSUE_UNAVAILABLE));
        };
        match projects.get(issue) {
            Some(project) if readable.contains(project) => Ok(()),
            _ => Err(Error::rejected(MEMBER_JOB_ISSUE_UNAVAILABLE)),
        }
    }

    /// An owning or subscribed member still needs a resolvable, readable
    /// project binding. A withdrawn share does not authorize a subscriber.
    fn member_job_for_read(
        &self,
        member: &MemberCaller,
        scope: &Option<super::super::identity::ProjectScope>,
        job: &str,
    ) -> Result<store::Job> {
        let unavailable = || Error::rejected("Unknown member job");
        let row = self.store.job(job).map_err(|_| unavailable())?;
        if !super::super::identity::scope_allows_issue(scope, row.issue_id.as_deref()) {
            return Err(unavailable());
        }
        let Some((owner_org, owner_sub)) = self.store.assist_job_owner(job)? else {
            return Err(unavailable());
        };
        if owner_org != member.org {
            return Err(unavailable());
        }
        let owns = owner_sub == member.sub;
        let subscribed = !owns
            && self
                .store
                .job_is_subscriber(job, &member.org, &member.sub)?
            && self.store.assist_job_is_shared(job, &member.org)?;
        if !owns && !subscribed {
            return Err(unavailable());
        }
        Ok(row)
    }

    fn revalidate_member_job_read(
        &self,
        params: &Value,
        member: &MemberCaller,
        scope: &Option<super::super::identity::ProjectScope>,
        operation: &str,
        job: Option<&str>,
    ) -> Result<()> {
        self.member_authority_live(
            required_str(params, "member_envelope")?,
            member,
            MemberReprove {
                operation,
                scope: "assist.jobs",
                job_id: job,
                op_credential_id: Some(&member.credential_id),
            },
            "member job read",
        )?;
        if self.member_project_scope(member)? != *scope {
            return Err(Error::rejected(
                "member job read refused: project access changed",
            ));
        }
        if let Some(job) = job {
            self.member_job_for_read(member, scope, job)?;
        }
        Ok(())
    }

    /// `member_job_list` — the jobs this member owns or is subscribed to,
    /// plus this owner's accepted request records. `requests` is additive
    /// and owner-only: each row carries `request_id`, its readable
    /// `issue`, `status` (`pending` while the issue is held,
    /// `created` once the canonical job exists), `job` (`null` until
    /// created) and a truthful pending `reason` (`null` while waiting,
    /// `promotion_unavailable` when the original credential or service
    /// bearer cannot be re-proven, `promotion_attempt_failed` for an
    /// unexpected failure). It is the observation surface — promotion
    /// itself is the joined autonomous worker, never this read.
    pub(in crate::daemon) fn rpc_member_job_list(
        &self,
        params: &Value,
        peer_pid: u32,
    ) -> Result<Value> {
        reject_unknown_fields(params, &["member_envelope"], "member job list")?;
        let member = self.member_caller(
            params,
            peer_pid,
            "member job list",
            "job_list",
            crate::assistant_actor::AssistScope::Jobs,
            None,
        )?;
        let scope = self.member_project_scope(&member)?;
        let Some((readable, projects)) = scope.as_ref() else {
            return Err(Error::rejected("member job list requires a project scope"));
        };
        let issues = projects
            .iter()
            .filter(|(_, project)| readable.contains(*project))
            .map(|(issue, _)| issue.as_str())
            .collect::<Vec<_>>();
        let jobs = self
            .store
            .assist_member_jobs_scoped(&member.org, &member.sub, &issues)?;
        // The owner's accepted requests, filtered by the CURRENT readable
        // issue binding. An inaccessible or revoked issue contributes no
        // row and no job detail.
        let worker_running = self
            .assist_request_worker_running
            .load(std::sync::atomic::Ordering::SeqCst);
        let requests =
            self.member_request_rows(&member, readable, projects, &jobs, worker_running)?;
        // CAD-2215: the owner's own private job deliveries. Only the exact
        // verified owner, a current readable project, the unique original
        // assist request and the exact job/issue binding admit a row;
        // subscribers and other members never see this ledger.
        let private_deliveries =
            self.member_private_deliveries(&member, readable, projects, &jobs)?;
        // Test-only observation point: rows projected, no lock held, final
        // authority/project reproof not yet run.
        #[cfg(feature = "test-seam")]
        crate::delivery::publication::member_delivery_seam_fire(&self.state_dir);
        // Re-prove the current caller credential, project and ownership
        // after projection: a revocation between the two reads
        // refuses instead of leaking stale results.
        self.revalidate_member_job_read(params, &member, &scope, "job_list", None)?;
        if self
            .store
            .assist_member_jobs_scoped(&member.org, &member.sub, &issues)?
            != jobs
            || self.member_request_rows(&member, readable, projects, &jobs, worker_running)?
                != requests
            || self.member_private_deliveries(&member, readable, projects, &jobs)?
                != private_deliveries
            || self
                .assist_request_worker_running
                .load(std::sync::atomic::Ordering::SeqCst)
                != worker_running
        {
            return Err(Error::rejected("member job list refused: access changed"));
        }
        let mut out = json!({
            "jobs": jobs,
            "requests": requests,
            "private_deliveries": private_deliveries.0,
            "private_deliveries_state": if private_deliveries.1 { "available" } else { "unavailable" },
            "promotion_worker": if worker_running { "running" } else { "unavailable" },
        });
        out[cadence_core::board_api::READER_SCOPE_FIELD] =
            json!(cadence_core::board_api::MEMBER_JOB_SCOPE_ACK);
        // Test-only: observe/mutate the real response after the handler ran.
        #[cfg(feature = "test-seam")]
        crate::delivery::publication::member_job_list_seam_fire(&self.state_dir, &mut out);
        Ok(out)
    }

    /// `member_job_evidence` — revision-bound evidence for a bound job,
    /// only for the owner or a subscriber. Evidence states
    /// `reported`/`inspected`/`independently_verified`/`unverified`/
    /// `unavailable` stay distinct and bind to the actual submitted
    /// revision, never self-report.
    pub(in crate::daemon) fn rpc_member_job_evidence(
        &self,
        params: &Value,
        peer_pid: u32,
    ) -> Result<Value> {
        reject_unknown_fields(params, &["member_envelope", "job"], "member job evidence")?;
        let member = self.member_caller(
            params,
            peer_pid,
            "member job evidence",
            "job_evidence",
            crate::assistant_actor::AssistScope::Jobs,
            params.get("job").and_then(Value::as_str),
        )?;
        let job = required_str(params, "job")?;
        let scope = self.member_project_scope(&member)?;
        let job_row = self.member_job_for_read(&member, &scope, job)?;
        // REAL evidence, revision-bound. A task's state derives only from its
        // server-recorded `head_sha` and the verdict current for its revision;
        // a verdict counts only when it names that exact head. `reported` =
        // no submitted head, or a head with no matching verdict. `unavailable`
        // = the submitted commit is not present in the recorded worktree, even
        // when a matching verdict exists (the verdict stays in `verdict` as
        // audit data only). `inspected` = a revise/blocked verdict on a present
        // artifact; `independently_verified` = a pass on a present artifact.
        // Nothing here fabricates a pass.
        // Artifact custody: the submitted commit must be an object in the
        // task's server-recorded worktree (objects are shared with the repo).
        // Fixed argv, no shell; the sha is re-validated, and a relative
        // worktree resolves only against the job's recorded repo, as the CLI
        // verifier does. Any missing piece counts as not present.
        let commit_present = |repo: Option<&str>, worktree: Option<&str>, head: &str| -> bool {
            let Ok(sha) = store::check_commit_sha(head) else {
                return false;
            };
            let Some(recorded) = worktree else {
                return false;
            };
            let dir = if std::path::Path::new(recorded).is_absolute() {
                std::path::PathBuf::from(recorded)
            } else {
                match repo {
                    Some(repo) => {
                        crate::worktree::layout::worktree_dir(std::path::Path::new(repo), recorded)
                    }
                    None => return false,
                }
            };
            if !dir.is_dir() {
                return false;
            }
            let mut cmd = std::process::Command::new("git");
            // Local, read-only presence only: never lazily fetch a missing
            // object from a promisor remote, and never prompt for credentials.
            cmd.args(["cat-file", "-e", &format!("{sha}^{{commit}}")])
                .current_dir(&dir)
                .env("GIT_NO_LAZY_FETCH", "1")
                .env("GIT_TERMINAL_PROMPT", "0");
            matches!(
                crate::proc::run_bounded(&mut cmd, std::time::Duration::from_secs(10)),
                Ok(out) if out.status.success()
            )
        };
        let tasks = self.store.tasks_for_job(job)?;
        // The job's evidence is the WEAKEST of its tasks, so one unsubmitted
        // or unavailable task keeps the whole job from reading as verified.
        // A job with no tasks is request-only evidence (`reported`).
        const ORDER: [&str; 4] = [
            "unavailable",
            "reported",
            "inspected",
            "independently_verified",
        ];
        let rank = |s: &str| ORDER.iter().position(|o| *o == s).unwrap_or(0);
        let mut any_state = if tasks.is_empty() {
            "reported"
        } else {
            "independently_verified"
        };
        let mut task_evidence = Vec::new();
        for task in &tasks {
            let verdicts = self.store.verdicts_for_task(&task.id)?;
            let current = store::current_verdict(task.revision, &verdicts);
            let artifact = task.head_sha.as_deref().map(|head| {
                commit_present(job_row.repo.as_deref(), task.worktree.as_deref(), head)
            });
            let (state, sha, reviewer) = match (task.head_sha.as_deref(), artifact, current) {
                (None, _, _) => ("reported", None, None),
                (Some(head), Some(false), _) => ("unavailable", Some(head.to_string()), None),
                (Some(head), _, Some(v)) if v.sha == head => (
                    match v.verdict.as_str() {
                        "pass" => "independently_verified",
                        _ => "inspected",
                    },
                    Some(head.to_string()),
                    Some(v.reviewer.clone()),
                ),
                (Some(head), _, _) => ("reported", Some(head.to_string()), None),
            };
            if rank(state) < rank(any_state) {
                any_state = state;
            }
            task_evidence.push(json!({
                "task": task.id,
                "state": task.state,
                "revision": task.revision,
                "head_sha": task.head_sha,
                "evidence_state": state,
                "artifact_available": artifact,
                "verdict": current.map(|v| super::super::identity::verdict_json_for_scope(v, true)),
                "reviewer": reviewer,
                "sha": sha,
            }));
        }
        let revision = tasks.iter().map(|t| t.revision).max().unwrap_or(0);
        // The current pinned authority revision — the value a
        // `member_job_reconcile` must name. It is re-derived from the
        // job's CURRENT `updated` watermark on every read, so a member
        // always sees the revision covering the queued effect as it
        // stands NOW (a moved job yields a different rev; a stale-viewed
        // reconcile then refuses).
        let authority_rev = self
            .store
            .assist_job_authority_rev(job)?
            .unwrap_or_default();
        self.revalidate_member_job_read(params, &member, &scope, "job_evidence", Some(job))?;
        Ok(json!({
            "job": job,
            "job_state": job_row.state,
            "job_title": job_row.title,
            "evidence_state": any_state,
            "authority_rev": authority_rev,
            "revision": revision,
            "tasks": task_evidence,
            "note": "evidence binds to the actual submitted revision and verdict; \
                     a member read never fabricates verification",
        }))
    }

    /// `member_job_events` — the subscriber-visible event feed for a bound
    /// job: the job's own event stream (plan/task/dispatch/verdict events),
    /// never private chat text. Same ACL as `member_job_evidence`.
    ///
    /// CAD-2215: a signed member read is ALWAYS scoped — the owner's own
    /// session included, because a member principal is never a proven
    /// operator. Each visible event carries a stable keyed `id` and a
    /// purpose-bound forward `cursor` instead of the global `seq`, and the
    /// page continues from its last visible row's token.
    pub(in crate::daemon) fn rpc_member_job_events(
        &self,
        params: &Value,
        peer_pid: u32,
    ) -> Result<Value> {
        reject_unknown_fields(
            params,
            &["member_envelope", "job", "after", "tail", "cursor_format"],
            "member job events",
        )?;
        // The opaque format is the ONLY format this read speaks: a missing,
        // unknown or numeric continuation is refused, never coerced.
        if job_events_opaque::requested_format(params, "member job events")?
            != Some(job_events_opaque::FORMAT)
        {
            return Err(job_events_opaque::format_required("member job events"));
        }
        let supplied = match job_events_opaque::supplied_after(params) {
            job_events_opaque::SuppliedAfter::Absent => None,
            job_events_opaque::SuppliedAfter::Text(token) => Some(token),
            job_events_opaque::SuppliedAfter::Number => {
                return Err(job_events_opaque::numeric_cursor("member job events"))
            }
            job_events_opaque::SuppliedAfter::Unsupported => {
                return Err(job_events_opaque::invalid_after("member job events"))
            }
        };
        let member = self.member_caller(
            params,
            peer_pid,
            "member job events",
            "job_events",
            crate::assistant_actor::AssistScope::Jobs,
            params.get("job").and_then(Value::as_str),
        )?;
        let job = required_str(params, "job")?;
        let scope = self.member_project_scope(&member)?;
        // The member's current project binding, the stored job and the
        // owner/subscriber policy, from the store, before any event is read.
        let row = self.member_job_for_read(&member, &scope, job)?;
        // Missing key material refuses before any content; it never
        // downgrades to numeric positions.
        let codec = self.scoped_cursor_codec()?;
        let principal = job_events_opaque::member_principal(&member.org, &member.sub);
        let position = match supplied {
            Some(token) => Some(job_events_opaque::open(
                &codec,
                &principal,
                &row,
                token,
                "member job events",
            )?),
            None => None,
        };
        let tail = params.get("tail").and_then(Value::as_bool).unwrap_or(false);
        let events = if tail {
            self.store.job_events_tail(job, 51)?
        } else {
            self.store.job_events(job, position.unwrap_or(0), 200)?
        };
        let has_older = tail.then_some(events.len() > 50);
        let events = &events[usize::from(has_older == Some(true))..];
        // Re-prove the live credential, the project scope, the owner or
        // subscriber grant and the exact stored job AFTER selection: a
        // revocation or a job-identity change refuses instead of returning a
        // stale page.
        self.revalidate_member_job_read(params, &member, &scope, "job_events", Some(job))?;
        let current = self.store.job(job)?;
        if current.issue_id != row.issue_id
            || job_events_opaque::job_resource(&current) != job_events_opaque::job_resource(&row)
        {
            return Err(Error::rejected(
                "member job events refused: reader access changed",
            ));
        }
        let mut page = job_events_opaque::scoped_page(
            &codec,
            &principal,
            &row,
            events,
            // A tail page ignores `after`; its cursor is the last visible row
            // or null, never a re-echoed token. A forward page echoes the
            // exact supplied token when it has no rows.
            if tail { None } else { supplied },
            has_older,
            "member job events",
        )?;
        page["job"] = json!(job);
        page[cadence_core::board_api::READER_SCOPE_FIELD] =
            json!(cadence_core::board_api::JOB_EVENTS_SCOPE_ACK);
        Ok(page)
    }

    /// `member_job_share` — the OWNING member enables or disables
    /// sharing of their own assist-bound job inside their org (the
    /// entitlement a second member's `member_job_subscribe` requires).
    /// Only the member who created the job through `member_job_request`
    /// (`assist_request_owns`) may share it — a second member can never
    /// mark someone else's job shared, and a share on a job bound to a
    /// different org is impossible because `owns` is org+sub-bound.
    /// `enabled` (default true) writes or clears the
    /// `assist_job_shares(job, org)` row.
    pub(in crate::daemon) fn rpc_member_job_share(
        &self,
        params: &Value,
        peer_pid: u32,
    ) -> Result<Value> {
        reject_unknown_fields(
            params,
            &["member_envelope", "job", "enabled"],
            "member job share",
        )?;
        let job = required_str(params, "job")?;
        let enabled = params
            .get("enabled")
            .and_then(Value::as_bool)
            .unwrap_or(true);
        let member = self.member_caller(
            params,
            peer_pid,
            "member job share",
            "job_share",
            crate::assistant_actor::AssistScope::Jobs,
            Some(job),
        )?;
        let scope = self.member_project_scope(&member)?;
        self.member_job_for_read(&member, &scope, job)?;
        if !self
            .store
            .assist_request_owns(&member.org, &member.sub, job)?
        {
            return Err(Error::rejected(format!(
                "member job share refused: '{job}' is not a job this member owns"
            )));
        }
        self.store
            .assist_job_share(job, &member.org, &member.sub, enabled)?;
        Ok(json!({
            "job": job,
            "shared": enabled,
            "shared_by": member.sub,
            "note": if enabled {
                "the job is now shareable inside the member's organization — \
                 a second member may subscribe"
            } else {
                "sharing is off — subscribers cannot read the job until sharing resumes"
            },
        }))
    }

    /// `member_job_reconcile {job, expected_authority_rev}` — the
    /// OWNING member's explicit job-specific authorized reconciliation:
    /// re-pin a deferred assist job's recorded provenance
    /// (`assist_requests.credential_id`) to the member's CURRENT live
    /// credential (the signed envelope's `credential_id` claim —
    /// `member_caller` has already re-proven that credential live for
    /// THIS call). Only the member who owns the job
    /// (`assist_request_owns`) may reconcile it — the recorded
    /// provenance NEVER migrates silently at mint or dispatch.
    ///
    /// `expected_authority_rev` is a REQUIRED pin — the exact revision
    /// the member observed for this canonical request (`member_job_
    /// evidence` reports it as `authority_rev`, bound to the job's
    /// current `updated` watermark so it covers the queued effect's
    /// operation/task revision). The compare-and-update runs in ONE
    /// store transaction: a stale rev, a wrong-owner rev, or a
    /// mismatched job refuses with NO change — an old viewed decision
    /// can never reauthorize a new queued effect, and a replayed or
    /// out-of-order reconcile never silently re-pins.
    ///
    /// After a reconcile the deferred dispatch carries the NEW
    /// `credential_id` — `member_authority_live`'s `job_dispatch`
    /// re-prove then re-checks THAT credential live. A queued effect
    /// whose own credential is dead stays denied until THIS verb runs.
    pub(in crate::daemon) fn rpc_member_job_reconcile(
        &self,
        params: &Value,
        peer_pid: u32,
    ) -> Result<Value> {
        reject_unknown_fields(
            params,
            &["member_envelope", "job", "expected_authority_rev"],
            "member job reconcile",
        )?;
        let job = required_str(params, "job")?;
        let member = self.member_caller(
            params,
            peer_pid,
            "member job reconcile",
            "job_reconcile",
            crate::assistant_actor::AssistScope::Jobs,
            Some(job),
        )?;
        let scope = self.member_project_scope(&member)?;
        self.member_job_for_read(&member, &scope, job)?;
        if !self
            .store
            .assist_request_owns(&member.org, &member.sub, job)?
        {
            return Err(Error::rejected(format!(
                "member job reconcile refused: '{job}' is not a job this member owns"
            )));
        }
        // The REQUIRED revision pin is checked only after ownership — a
        // non-owner learns nothing about the rev grammar, and an owner
        // without the current rev is refused before any write.
        let expected_rev = required_str(params, "expected_authority_rev").map_err(|_| {
            Error::rejected(
                "member job reconcile refused: expected_authority_rev is required — \
                 pin the job's current committed revision",
            )
        })?;
        if expected_rev.len() > 64
            || !expected_rev
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_'))
        {
            return Err(Error::rejected(
                "expected_authority_rev must be a short revision token",
            ));
        }
        // Re-pin the recorded provenance to the member's CURRENT live
        // credential (the envelope this call carried) — bound to the
        // exact revision the member named, compared inside the same
        // transaction that writes: a stale or wrong rev refuses with no
        // change. The deferred dispatch re-prove names this exact
        // credential — a queued effect that was denied under the old
        // credential now commits under the member's proven CURRENT
        // authority, explicitly authorized by the owner.
        let new_rev = self.store.assist_request_reconcile(
            &member.org,
            &member.sub,
            job,
            &member.credential_id,
            expected_rev,
        )?;
        Ok(json!({
            "job": job,
            "reconciled": member.sub,
            "credential_id": member.credential_id,
            "authority_rev": new_rev,
            "note": "the job's deferred effect now carries the member's \
                     current provenance — the deferred dispatch re-prove \
                     names this credential",
        }))
    }

    /// `member_job_subscribe` — a SECOND member subscribes to a shared
    /// assist-bound job in their own org (AOS-216 #3 / CAD-1380 #3):
    /// "an authorized second member can subscribe to the same shared job
    /// without obtaining the first member's private conversation or
    /// creating duplicate execution". The subscription is the read-ACL
    /// grant — after it, `member_job_evidence`/`member_job_events` admit
    /// the member for THIS job (and the supervisor's `assist_stall`
    /// fan-out reaches their bound assistant alias).
    ///
    /// Entitlement (SEC-002): org membership + `assist.jobs` scope is
    /// NOT enough — the job's OWNING member must have explicitly shared
    /// it via `member_job_share` (an `assist_job_shares` row in the
    /// member's org). A member can never mint the entitlement by naming
    /// a job id; the `job` is a resource selector, never an authority.
    ///
    /// Refusals: a job that is NOT assist-bound (no `assist_requests`
    /// row — an ordinary/foreign lane can never become a member-visible
    /// share), an assist job bound to a DIFFERENT org (cross-org leak),
    /// or a same-org assist job the owner has NOT shared.
    pub(in crate::daemon) fn rpc_member_job_subscribe(
        &self,
        params: &Value,
        peer_pid: u32,
    ) -> Result<Value> {
        reject_unknown_fields(params, &["member_envelope", "job"], "member job subscribe")?;
        let job = required_str(params, "job")?;
        let member = self.member_caller(
            params,
            peer_pid,
            "member job subscribe",
            "job_subscribe",
            crate::assistant_actor::AssistScope::Jobs,
            Some(job),
        )?;
        // Sharing is not a project grant. The selected job must already
        // resolve to a project this member may read before subscribing.
        let scope = self.member_project_scope(&member)?;
        let record = self
            .store
            .job(job)
            .map_err(|_| Error::rejected("Unknown member job"))?;
        if !super::super::identity::scope_allows_issue(&scope, record.issue_id.as_deref()) {
            return Err(Error::rejected("Unknown member job"));
        }
        // The job must be an assist-bound job in THIS member's org. A
        // missing `assist_requests` row (not assist-bound) refuses; a row
        // naming a different org refuses — a member can only subscribe
        // inside their own organization's shared work.
        let assist = self.store.assist_request_for_job(job)?.ok_or_else(|| {
            Error::rejected(format!(
                "member job subscribe refused: '{job}' is not an assist-bound job"
            ))
        })?;
        if assist.org != member.org {
            return Err(Error::rejected(format!(
                "member job subscribe refused: '{job}' is bound to another organization"
            )));
        }
        // The entitlement: the job's owner must have explicitly shared
        // it inside THIS member's org. Org membership + `assist.jobs`
        // never substitutes for the owner's authenticated grant.
        if !self.store.assist_job_is_shared(job, &member.org)? {
            return Err(Error::rejected(format!(
                "member job subscribe refused: '{job}' is not shared by its owner"
            )));
        }
        self.store
            .job_subscribe(job, &member.org, &member.sub, &member.assistant_id)?;
        Ok(json!({
            "job": job,
            "subscribed": member.sub,
            "assistant": member.assistant_id,
            "job_record": record.to_json(),
            "note": "the member now follows this shared job — evidence and \
                     events bind to it; no private conversation is shared",
        }))
    }
}
