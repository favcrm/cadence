use super::*;

impl Store {
    /// Capture native dispatch inputs before resolving task/project sources.
    /// A live or uncertain accepted kickoff returns its original identity;
    /// callers must not recapture source bytes for that retry.
    pub fn plan_task_dispatch(
        &self,
        task_id: &str,
        to: Option<&str>,
        requested_message_id: Option<&str>,
    ) -> Result<DispatchPlan> {
        let task = self.task(task_id)?;
        let job = self.job(&task.job_id)?;
        if job.state != "open" {
            return Err(Error::rejected(format!(
                "Job '{}' is '{}' — dispatch needs an open job",
                job.id, job.state
            )));
        }
        let assignee = to.or(task.assignee.as_deref()).ok_or_else(|| {
            Error::rejected(format!(
                "Task '{task_id}' has no assignee — \
                 `cadence job dispatch {task_id} --to <worker>`"
            ))
        })?;
        let worker = self.agent(assignee)?;
        self.check_group_member(&job, &worker)?;
        let mut revision = task.revision;
        match task.state.as_str() {
            "draft" | "revising" => revision += 1,
            "dispatched" | "running" => {
                let live = task
                    .dispatch_message
                    .as_deref()
                    .and_then(|id| self.message(id).ok().flatten())
                    .filter(|message| {
                        !is_terminal(&message.state)
                            || (message.state == "unknown" && message.source == "job_dispatch")
                    });
                if let Some(live) = live {
                    if to.is_some() && to != task.assignee.as_deref() {
                        return Err(Error::rejected(format!(
                            "Task '{task_id}' has a live kickoff — reassign \
                             after it finishes or is reconciled"
                        )));
                    }
                    let current_revision = task.revision;
                    return Ok(DispatchPlan {
                        task,
                        job,
                        worker,
                        revision: current_revision,
                        message_id: live.id,
                        duplicate: true,
                    });
                }
                revision += 1;
            }
            "blocked" => {
                if to.is_some() && to != task.assignee.as_deref() {
                    revision += 1;
                } else {
                    return Err(Error::rejected(format!(
                        "Task '{task_id}' is blocked — `cadence job task reopen \
                         {task_id}` re-scopes it, or `job dispatch {task_id} \
                         --to <worker>` reassigns"
                    )));
                }
            }
            state => {
                return Err(Error::rejected(format!(
                    "Task '{task_id}' is '{state}' — dispatch is legal from \
                     draft, revising, or after the live kickoff ended"
                )));
            }
        }
        let attempt: i64 = self.read_tx(|conn| {
            conn.query_row(
                "SELECT COUNT(*) FROM messages WHERE task_id=? AND source='job_dispatch'",
                [task_id],
                |row| row.get(0),
            )
            .map_err(Error::from)
        })?;
        let message_id = requested_message_id.map(str::to_string).unwrap_or_else(|| {
            Uuid::new_v5(
                &Uuid::NAMESPACE_URL,
                format!("cadence-dispatch:{task_id}:r{revision}:a{attempt}").as_bytes(),
            )
            .simple()
            .to_string()
        });
        Ok(DispatchPlan {
            task,
            job,
            worker,
            revision,
            message_id,
            duplicate: false,
        })
    }

    /// `job dispatch`: one transaction — task `dispatched` at a new (or
    /// retried) revision, the kickoff message enqueued, events scoped.
    ///
    /// Dispatch is legal from `draft`, `revising`, and — once the live
    /// kickoff is terminal for any reason other than normal completion
    /// — `dispatched`/`running`. A live kickoff makes re-dispatch an
    /// idempotent retry of the SAME revision (deterministic
    /// `cadence-dispatch:<task>:r<n>` id → `duplicate`, never a second
    /// paste). `blocked` requires `job task reopen`, unless `--to`
    /// reassigns — a new assignee is a fresh QA chain. `verified`,
    /// `done`, `failed`, `cancelled` reject.
    ///
    /// Returns `(task, kickoff_message_id, duplicate, queued_behind_dead)`.
    pub fn dispatch_task(
        &self,
        task_id: &str,
        to: Option<&str>,
        message_id: Option<&str>,
        by: &str,
    ) -> Result<(Task, String, bool, bool)> {
        self.dispatch_task_inner(task_id, to, message_id, by, None, None, None, None)
    }

    /// `dispatch_task` for a caller that selected the backend from the
    /// pre-transaction assignee. The transaction refuses if the task's
    /// assignee changed before this write, so a local/cloud choice can
    /// never be applied to a different worker.
    pub fn dispatch_task_for(
        &self,
        task_id: &str,
        to: Option<&str>,
        message_id: Option<&str>,
        by: &str,
        expected_worker: Option<&Agent>,
    ) -> Result<(Task, String, bool, bool)> {
        self.dispatch_task_inner(
            task_id,
            to,
            message_id,
            by,
            expected_worker,
            None,
            None,
            None,
        )
    }

    /// `dispatch_task` with the caller's per-dispatch stall budget. The
    /// budget is written inside the same guarded transaction as the
    /// kickoff, before it is visible or notified; a duplicate writes
    /// nothing.
    pub fn dispatch_task_with_stall(
        &self,
        task_id: &str,
        to: Option<&str>,
        message_id: Option<&str>,
        by: &str,
        stall_secs: Option<i64>,
    ) -> Result<(Task, String, bool, bool)> {
        self.dispatch_task_inner(task_id, to, message_id, by, None, None, stall_secs, None)
    }

    /// Admit a daemon-prepared delivery with the existing native job guards.
    /// The optional delivery is consumed only for a genuinely new kickoff;
    /// an accepted duplicate retains its original message and selection.
    #[doc(hidden)]
    pub fn dispatch_task_planned(
        &self,
        plan: &DispatchPlan,
        delivery: Option<PreparedJobKickoff>,
        by: &str,
        expect: Option<&AssistDispatchExpect>,
        stall_secs: Option<i64>,
        project: Option<&str>,
    ) -> Result<(Task, String, bool, bool)> {
        self.dispatch_task_inner(
            &plan.task.id,
            Some(&plan.worker.alias),
            Some(&plan.message_id),
            by,
            Some(&plan.worker),
            expect,
            stall_secs,
            Some(DispatchPreparation {
                plan,
                delivery,
                project,
            }),
        )
    }

    /// `dispatch_task` for an assist-bound job: the fenced transaction first
    /// re-reads the local provenance the caller's preflight captured. A changed,
    /// revoked, deleted or missing row refuses before any task, enqueue or event
    /// write. The remote authority proof stays outside this lock.
    pub fn dispatch_task_expecting(
        &self,
        task_id: &str,
        to: Option<&str>,
        message_id: Option<&str>,
        by: &str,
        expect: &AssistDispatchExpect,
    ) -> Result<(Task, String, bool, bool)> {
        self.dispatch_task_inner(task_id, to, message_id, by, None, Some(expect), None, None)
    }

    /// `dispatch_task_expecting` with the pre-transaction assignee pinned
    /// in the same fenced write.
    #[allow(clippy::too_many_arguments)]
    pub fn dispatch_task_expecting_for(
        &self,
        task_id: &str,
        to: Option<&str>,
        message_id: Option<&str>,
        by: &str,
        expect: &AssistDispatchExpect,
        expected_worker: Option<&Agent>,
    ) -> Result<(Task, String, bool, bool)> {
        self.dispatch_task_inner(
            task_id,
            to,
            message_id,
            by,
            expected_worker,
            Some(expect),
            None,
            None,
        )
    }

    /// `dispatch_task_expecting` with the per-dispatch stall budget.
    pub fn dispatch_task_expecting_with_stall(
        &self,
        task_id: &str,
        to: Option<&str>,
        message_id: Option<&str>,
        by: &str,
        expect: &AssistDispatchExpect,
        stall_secs: Option<i64>,
    ) -> Result<(Task, String, bool, bool)> {
        self.dispatch_task_inner(
            task_id,
            to,
            message_id,
            by,
            None,
            Some(expect),
            stall_secs,
            None,
        )
    }

    #[allow(clippy::too_many_arguments)]
    fn dispatch_task_inner(
        &self,
        task_id: &str,
        to: Option<&str>,
        message_id: Option<&str>,
        by: &str,
        expected_worker: Option<&Agent>,
        expect: Option<&AssistDispatchExpect>,
        stall_secs: Option<i64>,
        prepared: Option<DispatchPreparation<'_>>,
    ) -> Result<(Task, String, bool, bool)> {
        self.write_tx(|conn| {
            let tx = &mut *conn;
            Self::refuse_app_task(&tx, task_id)?;
            let task = self.task_in(&tx, task_id)?;
            let job = self.job_in(&tx, &task.job_id)?;
            let private = tx.query_row(
                "SELECT EXISTS(SELECT 1 FROM assist_requests WHERE job=?)",
                [job.id.as_str()],
                |r| r.get::<_, bool>(0),
            )?;
            if private {
                let project = prepared.as_ref().and_then(|prepared| prepared.project);
                if project.is_none_or(|project| project.trim().is_empty()) {
                    return Err(Error::rejected(format!(
                        "task dispatch refused: private job '{}' has no proven \
                         dispatch-time project",
                        job.id
                    )));
                }
            }
            self.task_dispatch_authority_in(&tx, &task, expect)?;
            if job.state != "open" {
                return Err(Error::rejected(format!(
                    "Job '{}' is '{}' — dispatch needs an open job",
                    job.id, job.state
                )));
            }
            let assignee = to.or(task.assignee.as_deref()).ok_or_else(|| {
                Error::rejected(format!(
                    "Task '{task_id}' has no assignee — \
                             `cadence job dispatch {task_id} --to <worker>`"
                ))
            })?;
            let worker = self.agent_in(&tx, assignee)?;
            if let Some(expected) = expected_worker {
                if worker.alias != expected.alias
                    || worker.uid != expected.uid
                    || worker.provider != expected.provider
                    || worker.endpoint_kind != expected.endpoint_kind
                {
                    return Err(Error::rejected(format!(
                        "Task '{task_id}' worker identity changed to '{}' while \
                         dispatching — retry so the local/cloud choice follows the \
                         final registered agent",
                        worker.alias
                    )));
                }
            }
            refuse_archived_assignee(&worker)?;
            if !worker.enabled {
                return Err(Error::rejected(format!(
                    "Agent '{}' is disabled — resume it before dispatching",
                    worker.alias
                )));
            }
            self.check_group_member(&job, &worker)?;

            // Same-revision retry vs new revision.
            let mut revision = task.revision;
            match task.state.as_str() {
                "draft" | "revising" => revision += 1,
                "dispatched" | "running" => {
                    let live_id = task
                        .dispatch_message
                        .as_deref()
                        .and_then(|m| self.message_in(&tx, m).ok().flatten())
                        .filter(|m| {
                            !is_terminal(&m.state)
                                || (m.state == "unknown" && m.source == "job_dispatch")
                        })
                        .map(|m| m.id);
                    if let Some(live_id) = live_id {
                        // Kickoff still in flight — a second dispatch is a
                        // retry of this revision, not a new attempt: the
                        // live kickoff id IS the dedupe key. Reassigning
                        // under a live kickoff is refused — the pane may
                        // already hold the paste.
                        if to.is_some() && to != task.assignee.as_deref() {
                            return Err(Error::rejected(format!(
                                "Task '{task_id}' has a live kickoff — reassign \
                                         after it finishes or is reconciled"
                            )));
                        }
                        return Ok((task, live_id, true, false));
                    }
                    revision += 1;
                }
                "blocked" => {
                    if to.is_some() && to != task.assignee.as_deref() {
                        revision += 1;
                    } else {
                        return Err(Error::rejected(format!(
                            "Task '{task_id}' is blocked — `cadence job task reopen \
                                     {task_id}` re-scopes it, or `job dispatch {task_id} \
                                     --to <worker>` reassigns"
                        )));
                    }
                }
                state => {
                    return Err(Error::rejected(format!(
                        "Task '{task_id}' is '{state}' — dispatch is legal from \
                                 draft, revising, or after the live kickoff ended"
                    )))
                }
            }

            // Deterministic kickoff id for a fresh mint: (task, revision,
            // attempt). Live-kickoff retries never reach here — they return
            // the live id above — so this only needs uniqueness across
            // re-scopes: `job task reopen` resets revision to 0, and
            // `attempt` (kickoffs already written) keeps the id fresh.
            let attempt: i64 = tx.query_row(
                "SELECT COUNT(*) FROM messages WHERE task_id=? AND source='job_dispatch'",
                [task_id],
                |r| r.get(0),
            )?;
            let kickoff = message_id.map(str::to_string).unwrap_or_else(|| {
                Uuid::new_v5(
                    &Uuid::NAMESPACE_URL,
                    format!("cadence-dispatch:{task_id}:r{revision}:a{attempt}").as_bytes(),
                )
                .simple()
                .to_string()
            });
            let project = prepared.as_ref().and_then(|prepared| prepared.project);
            if let Some(prepared) = prepared.as_ref() {
                prepared
                    .plan
                    .verify_current(&task, &job, &worker, revision, &kickoff)?;
            }
            let (body, selection, intake_acceptance) = match prepared {
                Some(prepared) => {
                    let delivery = prepared.delivery.ok_or_else(|| {
                        Error::rejected(format!(
                            "Task '{}' no longer has the captured live kickoff — retry to \
                             select its new task context before dispatch",
                            prepared.plan.task.id
                        ))
                    })?;
                    (
                        delivery.body,
                        Some(delivery.selection),
                        delivery.intake_acceptance,
                    )
                }
                None => (
                    kickoff_body(&job, &task, revision, &kickoff, &worker)?,
                    None,
                    None,
                ),
            };
            // PM self-task: the PM's own turn IS the report path — a
            // reply_to to itself would fail enqueue's self-reply rule.
            let reply_to = (assignee != job.pm_alias).then_some(job.pm_alias.as_str());
            if matches!(
                &selection,
                Some(super::super::messages::IssueSelection::Pin(_))
            ) {
                Self::ensure_thread_in(&tx, assignee)?;
            }
            let (duplicate, _state) = self.enqueue_tx_with_conversation(
                &tx,
                assignee,
                &body,
                reply_to,
                &kickoff,
                "job_dispatch",
                Some(task_id),
                job.issue_id.as_deref(),
                task.worktree.as_deref(),
                &Sender::Unattributed,
                Priority::Normal,
                false,
                None,
                None,
                None,
                None,
                None,
                None,
                selection,
            )?;
            if !duplicate {
                if let Some(secs) = stall_secs {
                    if secs < 0 {
                        return Err(Error::rejected("stall_secs must be non-negative"));
                    }
                    tx.execute(
                        "UPDATE messages SET stall_secs=? WHERE id=?",
                        params![secs, &kickoff],
                    )?;
                }
            }
            if duplicate {
                return Ok((task, kickoff, true, false));
            }
            tx.execute(
                "UPDATE tasks SET state='dispatched',revision=?,assignee=?,
                         dispatch_message=?,head_sha=NULL,error=NULL,updated=? WHERE id=?",
                params![revision, assignee, kickoff, now(), task_id],
            )?;
            let mut payload = json!({"task": task_id, "job": job.id, "assignee": assignee,
                                     "revision": revision, "message": kickoff, "by": by,
                                     "project": project});
            if let Some(scope) = intake_acceptance {
                payload["intake_acceptance"] = json!(scope);
            }
            Self::event_scoped(
                &tx,
                &job.pm_alias,
                "task_dispatched",
                payload,
                Some(&job.id),
                Some(task_id),
            )?;
            let behind_dead = worker.endpoint.is_none()
                && registry::has_actor(&worker.provider, &worker.endpoint_kind);
            Ok((self.task_in(&conn, task_id)?, kickoff, false, behind_dead))
        })
    }

    /// `job verdict`: validate + record + transition + notify in one
    /// transaction. The verdict names the exact reported commit —
    /// `sha == tasks.head_sha` and `state == 'review'` or it is
    /// rejected. `revise` past `max_revisions` records the verdict and
    /// escalates to `blocked` instead of looping.
    ///
    /// `reviewer` is the verified caller the RPC layer derived from the
    /// connection (an agent alias, or `operator` — CAD-372); `pane` is
    /// the agent's alias when the caller is one. Reviewer independence
    /// is enforced again here: reviewer == assignee is rejected.
    ///
    /// `verify` is the CLI's worktree-verification result as JSON text
    /// (`{checked, skipped}`) — stored verbatim with the verdict and
    /// echoed on the `verdict_recorded` event.
    #[allow(clippy::too_many_arguments)]
    pub fn record_verdict(
        &self,
        task_id: &str,
        sha: &str,
        verdict: &str,
        reviewer: &str,
        pane: Option<&str>,
        evidence: Option<&str>,
        message: Option<&str>,
        expect_revision: Option<i64>,
        verify: Option<&str>,
    ) -> Result<(Task, Verdict)> {
        if !matches!(verdict, "pass" | "revise" | "blocked") {
            return Err(Error::rejected(format!(
                "Verdict must be pass|revise|blocked, not '{verdict}'"
            )));
        }
        let sha = check_commit_sha(sha)?;
        self.write_tx(|conn| {
            let tx = &mut *conn;
            Self::refuse_app_task(&tx, task_id)?;
            let task = self.task_in(&tx, task_id)?;
            let job = self.job_in(&tx, &task.job_id)?;
            if task.state != "review" {
                return Err(Error::rejected(format!(
                    "Task '{task_id}' is '{}', not 'review' — a verdict lands \
                             only on a reported revision",
                    task.state
                )));
            }
            if let Some(r) = expect_revision {
                if r != task.revision {
                    return Err(Error::rejected(format!(
                        "Verdict names revision {r} but task '{task_id}' is at \
                                 revision {} — stale verdict",
                        task.revision
                    )));
                }
            }
            let head = task.head_sha.clone().ok_or_else(|| {
                Error::rejected(format!(
                    "Task '{task_id}' reported no SHA — record it first with \
                             `cadence job task sha {task_id} <sha>`"
                ))
            })?;
            if sha != head {
                return Err(Error::rejected(format!(
                    "Verdict SHA {sha} does not match the task's reported \
                             head_sha {head} — verify the exact reported commit"
                )));
            }
            if task.assignee.as_deref() == Some(reviewer) {
                return Err(Error::rejected(format!(
                    "Reviewer '{reviewer}' is the task's assignee — a worker \
                             cannot verdict its own revision"
                )));
            }
            // An unassigned task (its assignee was force-removed, CAD-304)
            // still names its author through the kickoff that produced the
            // revision under review.
            if task.assignee.is_none() {
                if let Some(kickoff) = task.dispatch_message.as_deref() {
                    if let Some(m) = self.message_in(&tx, kickoff)? {
                        if m.alias == reviewer {
                            return Err(Error::rejected(format!(
                                "Reviewer '{reviewer}' ran this revision's kickoff — \
                                         a worker cannot verdict its own revision"
                            )));
                        }
                    }
                }
            }
            let evidence_json: Option<String> = evidence.map(|e| {
                serde_json::from_str::<Value>(e)
                    .map(|v| v.to_string())
                    .unwrap_or_else(|_| json!({"text": e}).to_string())
            });
            let verify_json: Option<String> = verify.map(|v| {
                serde_json::from_str::<Value>(v)
                    .map(|j| j.to_string())
                    .unwrap_or_else(|_| json!({"text": v}).to_string())
            });
            let verify_val = verify_json
                .as_deref()
                .and_then(|v| serde_json::from_str::<Value>(v).ok());
            tx.execute(
                "INSERT INTO verdicts(task_id,revision,sha,verdict,reviewer,evidence,
                         message,verify,created) VALUES(?,?,?,?,?,?,?,?,?)",
                params![
                    task_id,
                    task.revision,
                    sha,
                    verdict,
                    reviewer,
                    evidence_json,
                    message,
                    verify_json,
                    now()
                ],
            )?;
            let seq = tx.last_insert_rowid();
            let next = match verdict {
                "pass" => "verified",
                "revise" if task.revision < job.max_revisions => "revising",
                _ => "blocked",
            };
            let error = match (verdict, next) {
                ("revise", "blocked") => Some("revision cap reached".to_string()),
                ("blocked", _) => Some("verdict: blocked".to_string()),
                _ => None,
            };
            tx.execute(
                "UPDATE tasks SET state=?,error=?,updated=? WHERE id=?",
                params![next, error, now(), task_id],
            )?;
            Self::event_scoped(
                &tx,
                &job.pm_alias,
                "verdict_recorded",
                json!({"task": task_id, "job": job.id, "revision": task.revision,
                               "sha": sha, "verdict": verdict, "reviewer": reviewer,
                               "pane": pane, "state": next, "verify": verify_val}),
                Some(&job.id),
                Some(task_id),
            )?;
            if next != "verified" {
                Self::event_scoped(
                    &tx,
                    &job.pm_alias,
                    if next == "blocked" {
                        "task_blocked"
                    } else {
                        "task_revising"
                    },
                    json!({"task": task_id, "revision": task.revision,
                                   "verdict": verdict}),
                    Some(&job.id),
                    Some(task_id),
                )?;
            }
            let note = match next {
                "verified" => format!(
                    "verdict pass on task {task_id} r{} — verified (sha {sha}, \
                             reviewer {reviewer}). Accept: `cadence job accept {task_id}`.",
                    task.revision
                ),
                "revising" => format!(
                    "verdict revise on task {task_id} r{} — re-dispatch: \
                             `cadence job dispatch {task_id}`.",
                    task.revision
                ),
                _ => format!(
                    "task {task_id} blocked at r{} (verdict {verdict}, \
                             reviewer {reviewer}) — `cadence job task reopen {task_id}` \
                             re-scopes it.",
                    task.revision
                ),
            };
            self.route_job_event(&tx, &job, &task, next, &format!("verdict:{seq}"), &note)?;
            let verdict_row = self.verdict_in(&conn, seq)?;
            Ok((self.task_in(&conn, task_id)?, verdict_row))
        })
    }

    /// `job accept`: verified → done, the acceptance edge. `--merged-sha`
    /// is recorded as evidence on the event/notification — cadence never
    /// runs git merges itself.
    pub fn accept_task(&self, task_id: &str, merged_sha: Option<&str>, by: &str) -> Result<Task> {
        if let Some(s) = merged_sha {
            check_commit_sha(s)?;
        }
        self.write_tx(|conn| {
            let tx = &mut *conn;
            Self::refuse_app_task(&tx, task_id)?;
            let task = self.task_in(&tx, task_id)?;
            let job = self.job_in(&tx, &task.job_id)?;
            if task.state != "verified" {
                return Err(Error::rejected(format!(
                    "Task '{task_id}' is '{}', not 'verified' — \
                             `cadence job verdict {task_id} --sha <sha> --pass` first",
                    task.state
                )));
            }
            tx.execute(
                "UPDATE tasks SET state='done',updated=? WHERE id=?",
                params![now(), task_id],
            )?;
            Self::event_scoped(
                &tx,
                &job.pm_alias,
                "task_done",
                json!({"task": task_id, "job": job.id, "revision": task.revision,
                               "merged_sha": merged_sha, "by": by}),
                Some(&job.id),
                Some(task_id),
            )?;
            self.route_job_event(
                &tx,
                &job,
                &task,
                "done",
                "accept",
                &format!(
                    "task {task_id} done at r{} — job '{}'.",
                    task.revision, job.id
                ),
            )?;
            self.task_in(&conn, task_id)
        })
    }

    /// `job task reopen`: blocked/verified/failed → draft, revision
    /// resets to 0 — a re-scope, not a continuation. Operator intent.
    pub fn reopen_task(&self, task_id: &str, by: &str) -> Result<Task> {
        self.write_tx(|conn| {
            let tx = &mut *conn;
            Self::refuse_app_task(&tx, task_id)?;
            let task = self.task_in(&tx, task_id)?;
            if !matches!(task.state.as_str(), "blocked" | "verified" | "failed") {
                return Err(Error::rejected(format!(
                    "Task '{task_id}' is '{}' — reopen is legal from \
                             blocked, verified or failed",
                    task.state
                )));
            }
            self.refuse_active_cloud(tx, &task, "reopening the task")?;
            if let Some(assignee) = task.assignee.as_deref() {
                let worker = self.agent_in(&tx, assignee)?;
                refuse_archived_assignee(&worker)?;
            }
            tx.execute(
                "UPDATE tasks SET state='draft',revision=0,head_sha=NULL,
                         error=NULL,updated=? WHERE id=?",
                params![now(), task_id],
            )?;
            Self::event_scoped(
                &tx,
                &self.job_in(&tx, &task.job_id)?.pm_alias,
                "task_reopened",
                json!({"task": task_id, "by": by}),
                Some(&task.job_id),
                Some(task_id),
            )?;
            self.task_in(&conn, task_id)
        })
    }

    /// `job task fail`: PM marks a task unrecoverable. Terminal.
    pub fn fail_task(&self, task_id: &str, reason: &str, by: &str) -> Result<Task> {
        self.write_tx(|conn| {
            let tx = &mut *conn;
            Self::refuse_app_task(&tx, task_id)?;
            let task = self.task_in(&tx, task_id)?;
            if is_task_terminal(&task.state) {
                return Err(Error::rejected(format!(
                    "Task '{task_id}' is already '{}'",
                    task.state
                )));
            }
            self.refuse_active_cloud(tx, &task, "failing the task")?;
            tx.execute(
                "UPDATE tasks SET state='failed',error=?,updated=? WHERE id=?",
                params![reason, now(), task_id],
            )?;
            Self::event_scoped(
                &tx,
                &self.job_in(&tx, &task.job_id)?.pm_alias,
                "task_failed",
                json!({"task": task_id, "reason": reason, "by": by}),
                Some(&task.job_id),
                Some(task_id),
            )?;
            self.task_in(&conn, task_id)
        })
    }

    /// `job task cancel`: task → cancelled; its kickoff is cancelled in
    /// the same transaction when still `queued`/`submitting` — a
    /// `running` kickoff cannot be unpasted and finishes on its own.
    /// Agents are never stopped by a job.
    pub fn cancel_task(&self, task_id: &str, by: &str) -> Result<Task> {
        self.write_tx(|conn| {
            let tx = &mut *conn;
            Self::refuse_app_task(&tx, task_id)?;
            let task = self.task_in(&tx, task_id)?;
            if is_task_terminal(&task.state) {
                return Err(Error::rejected(format!(
                    "Task '{task_id}' is already '{}'",
                    task.state
                )));
            }
            self.cancel_task_tx(&tx, &task, by)?;
            self.task_in(&conn, task_id)
        })
    }

    /// The sandbox alias holding an active cloud kickoff for this task.
    fn active_cloud_alias(&self, tx: &impl StoreConn, task: &Task) -> Result<Option<String>> {
        let Some(kickoff) = &task.dispatch_message else {
            return Ok(None);
        };
        let Some(alias) = tx.query_opt(
            "SELECT alias FROM messages WHERE id=? AND source='job_dispatch' \
             AND state IN ('queued','running','unknown')",
            [kickoff.as_str()],
            |r| r.get::<_, String>(0),
        )?
        else {
            return Ok(None);
        };
        let agent = self.agent_in(tx, &alias)?;
        Ok((agent.provider == "sandbox" && agent.endpoint_kind == "sandbox").then_some(alias))
    }

    fn refuse_active_cloud(&self, tx: &impl StoreConn, task: &Task, verb: &str) -> Result<()> {
        if let Some(alias) = self.active_cloud_alias(tx, task)? {
            return Err(Error::rejected(format!(
                "Task '{}' has an active cloud dispatch on '{alias}' — \
                 run `cadence agent stop {alias}` and reconcile the remote \
                 before {verb}",
                task.id
            )));
        }
        Ok(())
    }

    fn cancel_task_tx(&self, tx: &impl StoreConn, task: &Task, by: &str) -> Result<()> {
        self.refuse_active_cloud(tx, task, "cancelling the task")?;
        if let Some(kickoff) = &task.dispatch_message {
            tx.execute(
                "UPDATE messages SET state='cancelled',completed=?
                 WHERE id=? AND state IN ('queued','submitting')",
                params![now(), kickoff],
            )?;
        }
        tx.execute(
            "UPDATE tasks SET state='cancelled',updated=? WHERE id=?",
            params![now(), task.id],
        )?;
        Self::event_scoped(
            tx,
            &self.job_in(tx, &task.job_id)?.pm_alias,
            "task_cancelled",
            json!({"task": task.id, "by": by}),
            Some(&task.job_id),
            Some(&task.id),
        )?;
        Ok(())
    }

    /// `job cancel`: job → cancelled, every non-terminal task cancelled
    /// in one transaction (queued kickoffs included). Running kickoffs
    /// are left alone — agents are never stopped by a job.
    pub fn cancel_job(&self, job_id: &str, by: &str) -> Result<Job> {
        self.write_tx(|conn| {
            let tx = &mut *conn;
            Self::refuse_app_job(&tx, job_id)?;
            let job = self.job_in(&tx, job_id)?;
            if matches!(job.state.as_str(), "done" | "cancelled" | "failed") {
                return Err(Error::rejected(format!(
                    "Job '{job_id}' is already '{}'",
                    job.state
                )));
            }
            let tasks: Vec<Task> = tx.query_vec(
                "SELECT * FROM tasks WHERE job_id=? AND state NOT IN
                         ('verified','done','cancelled','failed')",
                [job_id],
                row_task,
            )?;
            for task in &tasks {
                self.cancel_task_tx(&tx, task, by)?;
            }
            tx.execute(
                "UPDATE jobs SET state='cancelled',updated=? WHERE id=?",
                params![now(), job_id],
            )?;
            Self::event_scoped(
                &tx,
                &job.pm_alias,
                "job_cancelled",
                json!({"job": job_id, "tasks": tasks.len(), "by": by}),
                Some(job_id),
                None,
            )?;
            self.job_in(&conn, job_id)
        })
    }

    /// `job close`: legal only when every task is `done`.
    pub fn close_job(&self, job_id: &str, by: &str) -> Result<Job> {
        self.write_tx(|conn| {
            let tx = &mut *conn;
            Self::refuse_app_job(&tx, job_id)?;
            let job = self.job_in(&tx, job_id)?;
            if job.state != "open" {
                return Err(Error::rejected(format!(
                    "Job '{job_id}' is '{}' — only an open job closes",
                    job.state
                )));
            }
            let open: Vec<String> = tx.query_vec(
                "SELECT id FROM tasks WHERE job_id=? AND state != 'done'",
                [job_id],
                |r| r.get(0),
            )?;
            if !open.is_empty() {
                return Err(Error::rejected(format!(
                    "Job '{job_id}' has tasks not done: {} — \
                             `cadence job cancel {job_id}` abandons the job instead",
                    open.join(", ")
                )));
            }
            tx.execute(
                "UPDATE jobs SET state='done',updated=? WHERE id=?",
                params![now(), job_id],
            )?;
            Self::event_scoped(
                &tx,
                &job.pm_alias,
                "job_closed",
                json!({"job": job_id, "by": by}),
                Some(job_id),
                None,
            )?;
            self.job_in(&conn, job_id)
        })
    }

    /// `job task sha`: record the reported commit manually — the repair
    /// path when a kickoff completed without `SHA:` or `--sha`. Never
    /// infers: the caller names the SHA explicitly. Recording is an
    /// event; overwriting a different SHA is rejected.
    pub fn set_task_sha(&self, task_id: &str, sha: &str, by: &str) -> Result<Task> {
        let sha = check_commit_sha(sha)?;
        self.write_tx(|conn| {
            let tx = &mut *conn;
            Self::refuse_app_task(&tx, task_id)?;
            let task = self.task_in(&tx, task_id)?;
            if task.state != "review" {
                return Err(Error::rejected(format!(
                    "Task '{task_id}' is '{}' — `job task sha` repairs a \
                             reported revision awaiting verdict",
                    task.state
                )));
            }
            if let Some(head) = &task.head_sha {
                if *head == sha {
                    return Ok(task);
                }
                return Err(Error::rejected(format!(
                    "Task '{task_id}' already reports head_sha {head} — \
                             SHA is bound at report time, not edited"
                )));
            }
            tx.execute(
                "UPDATE tasks SET head_sha=?,updated=? WHERE id=?",
                params![sha, now(), task_id],
            )?;
            Self::event_scoped(
                &tx,
                &self.job_in(&tx, &task.job_id)?.pm_alias,
                "task_sha_recorded",
                json!({"task": task_id, "sha": sha, "by": by}),
                Some(&task.job_id),
                Some(task_id),
            )?;
            self.task_in(&conn, task_id)
        })
    }

    fn verdict_in(&self, conn: &impl StoreConn, seq: i64) -> Result<Verdict> {
        conn.query_row("SELECT * FROM verdicts WHERE seq=?", [seq], row_verdict)
            .map_err(Into::into)
    }
}
