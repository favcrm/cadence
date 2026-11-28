//! Prepare a job kickoff from its exact dispatch plan before admission.

use super::{sha256_file, store, Error, Result, Shared};

/// The issue read used to prepare a fresh job kickoff. The effective intake
/// revision and scope are re-proved under the tracker lock at admission.
pub(super) struct JobIssueSnapshot {
    pm: crate::issue::Pm,
    issue: String,
    gated: Option<crate::issue::dispatch::GatedIssue>,
    intake: Option<(String, String)>,
    lane_binding: Option<(std::path::PathBuf, String, String)>,
    cloud_lane: bool,
    spec_pin: Option<(std::path::PathBuf, String, bool)>,
    relative_spec_file: Option<std::path::PathBuf>,
}

impl JobIssueSnapshot {
    pub(super) fn has_intake(&self) -> bool {
        self.intake.is_some()
    }

    pub(super) fn lock(&self) -> Result<crate::issue::PmLock> {
        if self.intake.is_some() {
            crate::issue::lockseam::outside_lock("intake-pre-enqueue");
        }
        self.pm.lock()
    }

    pub(super) fn revalidate(&self, shared: &Shared) -> Result<()> {
        let live = crate::issue::dispatch::capture_issue(&self.pm, &self.issue)?;
        let live_intake = match &live {
            Some(issue) => {
                let (_, body) = crate::issue::parse::split_front(&issue.source)?;
                let revision = if let Some(binding) = &self.lane_binding {
                    let current = if self.cloud_lane {
                        cloud_intake_lane(
                            &issue.project,
                            &issue.front,
                            &binding.0,
                            &binding.1,
                            &binding.2,
                        )?
                    } else {
                        shared.intake_lane_base(&issue.project, &issue.front)?
                    };
                    if &current != binding {
                        return Err(Error::invalid(
                            "plan_evidence_stale",
                            "task dispatch refused: issue lane or base changed while preparing the kickoff",
                        ));
                    }
                    crate::issue::plan::gate_snapshot_at_base(
                        &self.pm.dir,
                        &issue.front,
                        body,
                        &binding.2,
                    )?
                } else {
                    crate::issue::plan::gate_snapshot(&self.pm.dir, &issue.front, body)?
                };
                revision
                    .map(|revision| {
                        Ok::<_, Error>((
                            revision,
                            crate::issue::plan::scope_digest(&issue.front, body)?,
                        ))
                    })
                    .transpose()?
            }
            None => None,
        };
        if live_intake != self.intake
            || (live_intake.is_some()
                && live.as_ref().map(|issue| (&issue.project.key, &issue.dir))
                    != self
                        .gated
                        .as_ref()
                        .map(|issue| (&issue.project.key, &issue.dir)))
        {
            return Err(Error::invalid(
                "plan_evidence_stale",
                "task dispatch refused: approved intake scope changed while the kickoff was being prepared",
            ));
        }
        if let Some((path, expected, relative)) = &self.spec_pin {
            let matches = if *relative {
                crate::issue::dispatch::intake_spec_matches(path, expected)
            } else {
                sha256_file(path).as_deref() == Some(expected.as_str())
            };
            if !matches {
                return Err(Error::rejected(
                    "task dispatch refused: independent spec changed while preparing the kickoff",
                ));
            }
        }
        Ok(())
    }
}

fn cloud_intake_lane(
    project: &crate::issue::project::Project,
    front: &crate::issue::model::Front,
    repo: &std::path::Path,
    branch: &str,
    base: &str,
) -> Result<(std::path::PathBuf, String, String)> {
    let root = crate::worktree::main_root(repo)?;
    if !crate::issue::start::declared_repos(project).contains(&root)
        || crate::issue::cloud::open_lane_branch(front).ok().flatten() != Some(branch)
        || base.is_empty()
    {
        return Err(Error::invalid(
            "plan_evidence_stale",
            "intake cloud task repository, branch or base cannot be proven",
        ));
    }
    Ok((root, branch.to_string(), base.to_string()))
}

/// Read-only preparation state. Accepted replays have no fresh state and
/// never recapture sources. A fresh standalone job may have no issue snapshot.
pub(super) struct JobKickoff<'plan> {
    fresh: Option<FreshKickoff<'plan>>,
}

struct FreshKickoff<'plan> {
    plan: &'plan store::DispatchPlan,
    issue_snapshot: Option<JobIssueSnapshot>,
}

impl<'plan> JobKickoff<'plan> {
    pub(super) fn capture(shared: &Shared, plan: &'plan store::DispatchPlan) -> Result<Self> {
        let fresh = if plan.duplicate {
            None
        } else {
            Some(FreshKickoff {
                plan,
                issue_snapshot: shared.capture_job_issue(plan)?,
            })
        };
        Ok(Self { fresh })
    }

    pub(super) fn is_fresh(&self) -> bool {
        self.fresh.is_some()
    }

    pub(super) fn issue_snapshot(&self) -> Option<&JobIssueSnapshot> {
        self.fresh.as_ref()?.issue_snapshot.as_ref()
    }

    /// Call after any caller-specific checks on the captured issue. The
    /// app-author proof runs before building the fresh kickoff or writing it.
    pub(super) fn prepare_delivery(
        &self,
        shared: &Shared,
        caller: Option<&str>,
        no_lessons: bool,
    ) -> Result<Option<store::PreparedJobKickoff>> {
        let Some(fresh) = &self.fresh else {
            return Ok(None);
        };
        let snapshot = fresh.issue_snapshot.as_ref();
        shared.native_app_guard(fresh.plan, caller, snapshot)?;
        shared
            .prepare_job_delivery(fresh.plan, no_lessons, snapshot)
            .map(Some)
    }
}

impl Shared {
    fn capture_job_issue(&self, plan: &store::DispatchPlan) -> Result<Option<JobIssueSnapshot>> {
        let Some(issue) = plan.job.issue_id.as_deref() else {
            return Ok(None);
        };
        let pm = self.pm()?;
        let gated = crate::issue::dispatch::capture_issue(&pm, issue)?;
        let intake = match &gated {
            Some(gated) => {
                let (_, body) = crate::issue::parse::split_front(&gated.source)?;
                crate::issue::plan::gate_snapshot(&pm.dir, &gated.front, body)?
                    .map(|revision| {
                        Ok::<_, Error>((
                            revision,
                            crate::issue::plan::scope_digest(&gated.front, body)?,
                        ))
                    })
                    .transpose()?
            }
            None => None,
        };
        let cloud_lane = plan.worker.endpoint_kind == "sandbox" && intake.is_some();
        let lane_binding = if intake.is_some() {
            let gated = gated
                .as_ref()
                .ok_or_else(|| Error::internal("approved intake has no issue snapshot"))?;
            if cloud_lane {
                let repo = plan.job.repo.as_deref().ok_or_else(|| {
                    Error::invalid("plan_evidence_stale", "intake cloud job has no repository")
                })?;
                let branch = plan.task.branch.as_deref().ok_or_else(|| {
                    Error::invalid("plan_evidence_stale", "intake cloud task has no branch")
                })?;
                let base = plan.task.base_sha.as_deref().ok_or_else(|| {
                    Error::invalid("plan_evidence_stale", "intake cloud task has no base")
                })?;
                let repo = std::path::Path::new(repo);
                let binding = cloud_intake_lane(&gated.project, &gated.front, repo, branch, base)?;
                if plan.job.base_ref.as_deref() != Some(base)
                    || plan
                        .task
                        .worktree
                        .as_deref()
                        .and_then(|path| std::path::Path::new(path).canonicalize().ok())
                        .as_ref()
                        != Some(&binding.0)
                {
                    return Err(Error::invalid(
                        "plan_evidence_stale",
                        "intake cloud task and job bindings differ",
                    ));
                }
                Some(binding)
            } else {
                let binding = self.intake_lane_base(&gated.project, &gated.front)?;
                let root = crate::worktree::main_root(&binding.0)?;
                let worktree = plan.task.worktree.as_deref().ok_or_else(|| {
                    Error::invalid("plan_evidence_stale", "intake task has no bound worktree")
                })?;
                let task_lane = crate::worktree::layout::worktree_dir(&root, worktree)
                    .canonicalize()
                    .map_err(|e| {
                        Error::invalid(
                            "plan_evidence_stale",
                            format!("intake task worktree cannot be resolved: {e}"),
                        )
                    })?;
                if task_lane != binding.0
                    || plan.task.branch.as_deref() != Some(binding.1.as_str())
                    || plan.task.base_sha.as_deref() != Some(binding.2.as_str())
                {
                    return Err(Error::invalid(
                        "plan_evidence_stale",
                        "intake task worktree, branch or base does not match the issue's bound lane",
                    ));
                }
                if let Some(repo) = plan.job.repo.as_deref() {
                    let job_root = crate::worktree::main_root(std::path::Path::new(repo))?;
                    if job_root != root {
                        return Err(Error::invalid(
                            "plan_evidence_stale",
                            "intake job repository does not match the issue's bound lane",
                        ));
                    }
                }
                Some(binding)
            }
        } else {
            None
        };
        let mut relative_spec_file = None;
        let spec_pin = if intake.is_some() && plan.task.spec_path.is_none() {
            if let Some(digest) = &plan.job.spec_sha256 {
                let issue = gated
                    .as_ref()
                    .ok_or_else(|| Error::internal("approved intake has no issue snapshot"))?;
                let raw = std::path::Path::new(&plan.job.spec_path);
                let relative = !raw.is_absolute();
                let spec = if relative {
                    let path = crate::issue::dispatch::intake_spec_pin(
                        &issue.project,
                        &plan.task,
                        &plan.job,
                    )?;
                    relative_spec_file = Some(path.clone());
                    path
                } else {
                    raw.to_path_buf()
                };
                let canonical = spec
                    .canonicalize()
                    .ok()
                    .zip(issue.dir.join("issue.md").canonicalize().ok())
                    .is_some_and(|(spec, issue)| spec == issue);
                if canonical {
                    None
                } else {
                    Some((spec, digest.clone(), relative))
                }
            } else {
                None
            }
        } else {
            None
        };
        Ok(Some(JobIssueSnapshot {
            pm,
            issue: issue.to_string(),
            gated,
            intake,
            lane_binding,
            cloud_lane,
            spec_pin,
            relative_spec_file,
        }))
    }

    /// CAD-622: the app-team admission every fresh native kickoff shares.
    /// `task_dispatch` and both monitor paths commit their kickoff through
    /// `dispatch_task_planned`, never through `dispatch_send`, so they
    /// need the same store-backed guard here: the caller's claim, the
    /// job's own PM and the planned worker are all authors of the work
    /// the kickoff opens; the ticket's planned paths and the repository
    /// the kickoff actually writes to are the evidence. A refusal leaves
    /// the task, the job and the queue untouched.
    ///
    /// The tracker is opened only once the job proves it is bound to an
    /// issue: a standalone job keeps working without one.
    fn native_app_guard(
        &self,
        plan: &crate::store::DispatchPlan,
        caller: Option<&str>,
        issue_snapshot: Option<&JobIssueSnapshot>,
    ) -> Result<()> {
        let Some(snapshot) = issue_snapshot else {
            return Ok(());
        };
        let Some(gated) = &snapshot.gated else {
            return Ok(());
        };
        let issue_id = &snapshot.issue;
        let app_paths =
            crate::issue::app_guard::apps_in_paths(gated.front().paths.iter().map(String::as_str));
        let mut authors: Vec<&str> = vec![plan.worker.alias.as_str(), plan.job.pm_alias.as_str()];
        authors.extend(caller.filter(|c| !c.is_empty()));
        let guard = crate::issue::app_guard::Ctx {
            pm_dir: &snapshot.pm.dir,
            state_dir: Some(&self.state_dir),
            store: Some(&self.store),
        };
        // Nothing to check is not the same answer as "could not check":
        // only a change that names an app, or whose author is on an app's
        // team, pays for — and demands — the repository proof below.
        if !crate::issue::app_guard::app_question_live(guard, &app_paths, &authors)? {
            return Ok(());
        }
        // The repository the kickoff writes to is the task's own worktree —
        // the place the kickoff tells the worker to work — normalized to
        // its main checkout, so a linked worktree names the same
        // repository as its main checkout. `job.repo` is separate,
        // optional metadata: a claim that disagrees is unprovable, never
        // an empty app set.
        let worktree_root = match plan.task.worktree.as_deref() {
            Some(worktree) => {
                let dir = std::path::Path::new(worktree);
                Some(crate::worktree::main_root(dir).map_err(|e| {
                    Error::rejected(format!(
                        "task dispatch refused: task '{}' binds worktree {} whose \
                         repository cannot be proven ({e}) — the app-team check cannot \
                         be made",
                        plan.task.id,
                        dir.display()
                    ))
                })?)
            }
            None => None,
        };
        let job_root = plan.job.repo.as_deref().map(|repo| {
            let dir = std::path::Path::new(repo);
            crate::worktree::main_root(dir)
                .or_else(|_| dir.canonicalize())
                .unwrap_or_else(|_| dir.to_path_buf())
        });
        let root = match (worktree_root, job_root) {
            (Some(worktree), Some(job)) if worktree != job => {
                return Err(Error::rejected(format!(
                    "task dispatch refused: job '{}' names repository {}, but task '{}' \
                     binds worktree {} in {} — the app-team check cannot be made on two \
                     repositories",
                    plan.job.id,
                    job.display(),
                    plan.task.id,
                    plan.task.worktree.as_deref().unwrap_or_default(),
                    worktree.display()
                )));
            }
            (Some(root), _) => Some(root),
            (None, job) => job,
        };
        let Some(root) = root else {
            return Err(Error::rejected(format!(
                "task dispatch refused: job '{}' names no repository and task '{}' binds \
                 no worktree, so which repository this kickoff writes to cannot be proven \
                 — the app-team check for {issue_id} cannot be made",
                plan.job.id, plan.task.id
            )));
        };
        // The checkout's own source identity, not only the project's
        // registered paths: a task bound to another local checkout of the
        // app's pinned git source is matched by its own origin, and an
        // unprovable checkout refuses instead of becoming an empty app
        // set.
        let remotes =
            crate::issue::app_guard::checkout_remotes(gated.project(), &root).map_err(|e| {
                Error::rejected(format!(
                    "task dispatch refused: job '{}' / task '{}' — {}",
                    plan.job.id, plan.task.id, e
                ))
            })?;
        match crate::issue::app_guard::refusals(guard, &app_paths, &authors, &remotes)? {
            Some(why) => Err(Error::rejected(why)),
            None => Ok(()),
        }
    }

    /// CAD-1846: the complete issue-linked job kickoff selected from the
    /// issue's own server-derived project and pinned context, or the legacy
    /// daemon-templated kickoff paired with an honest `Disabled` selection
    /// when the job has no issue binding or its project is not opted in to
    /// context delivery.
    ///
    /// Runs entirely outside the dispatch write transaction: callers prepare
    /// the delivery first and hand it to `dispatch_task_planned`, which writes
    /// the message, the pin/disabled marker and the task transition
    /// atomically. The caller has already run `plan_gate_task` for this task;
    /// this helper adds no broader parent-policy gate. An accepted live retry
    /// must never call this — its original selection already committed, and
    /// recapturing moved sources would retarget it.
    fn prepare_job_delivery(
        &self,
        plan: &crate::store::DispatchPlan,
        no_lessons: bool,
        issue_snapshot: Option<&JobIssueSnapshot>,
    ) -> Result<store::PreparedJobKickoff> {
        let approved_items = issue_snapshot
            .filter(|snapshot| snapshot.intake.is_some())
            .and_then(|snapshot| snapshot.gated.as_ref())
            .map(|issue| issue.items.as_slice());
        let approved_scope = if let Some(snapshot) = issue_snapshot.filter(|s| s.intake.is_some()) {
            let issue = snapshot
                .gated
                .as_ref()
                .ok_or_else(|| Error::internal("approved intake has no issue snapshot"))?;
            let (_, body) = crate::issue::parse::split_front(&issue.source)?;
            Some(
                crate::issue::parse::acceptance_scope(body)
                    .ok_or_else(|| Error::internal("approved intake has no acceptance scope"))?,
            )
        } else {
            None
        };
        let intake_acceptance = approved_scope
            .map(crate::issue::dispatch::intake_acceptance)
            .transpose()?;
        let legacy = |reason: String| -> Result<store::PreparedJobKickoff> {
            let mut effective;
            let task = if approved_items.is_some() {
                effective = plan.task.clone();
                let approved = intake_acceptance
                    .clone()
                    .ok_or_else(|| Error::internal("approved intake has no scope"))?;
                effective.acceptance = Some(crate::issue::dispatch::with_independent_acceptance(
                    approved,
                    plan.task.acceptance.as_deref(),
                )?);
                &effective
            } else {
                &plan.task
            };
            let scoped_cloud = issue_snapshot.filter(|snapshot| {
                snapshot.intake.is_some()
                    && plan.task.spec_path.is_none()
                    && !std::path::Path::new(&plan.job.spec_path).is_absolute()
                    && matches!(
                        (
                            plan.worker.provider.as_str(),
                            plan.worker.endpoint_kind.as_str()
                        ),
                        ("devin", "cloud") | ("sandbox", "sandbox")
                    )
            });
            let body = if let Some(snapshot) = scoped_cloud {
                let gated = snapshot
                    .gated
                    .as_ref()
                    .ok_or_else(|| Error::internal("approved intake has no issue snapshot"))?;
                let spec = crate::issue::dispatch::capture_intake_cloud_spec(
                    gated,
                    &plan.task,
                    &plan.job,
                    snapshot.relative_spec_file.as_deref(),
                )?;
                store::captured_cloud_kickoff(
                    &plan.job,
                    task,
                    plan.revision,
                    &plan.worker.provider,
                    &plan.worker.endpoint_kind,
                    &spec,
                )?
            } else {
                store::job_kickoff(
                    &plan.job,
                    task,
                    plan.revision,
                    &plan.message_id,
                    &plan.worker.provider,
                    &plan.worker.endpoint_kind,
                    false,
                )?
            };
            Ok(store::PreparedJobKickoff {
                body,
                selection: store::IssueSelection::Disabled {
                    task: plan.task.id.clone(),
                    reason,
                },
                intake_acceptance: intake_acceptance.clone(),
            })
        };
        if plan.job.issue_id.is_none() {
            return legacy("the job is not bound to a tracker issue".to_string());
        }
        let snapshot = issue_snapshot.ok_or_else(|| {
            Error::internal("issue-linked job delivery has no captured issue snapshot")
        })?;
        let pm = &snapshot.pm;
        let Some(gated) = &snapshot.gated else {
            self.refuse_known_opted_in_unheld(pm, plan)?;
            return legacy(
                "no native issue context binding: the job's tracker issue is not \
                 held by a project"
                    .to_string(),
            );
        };
        let target = crate::issue::dispatch::ContextTarget {
            team_role: plan.worker.team_role.as_deref(),
            provider: &plan.worker.provider,
            endpoint_kind: &plan.worker.endpoint_kind,
        };
        // CAD-1846: the native scope proof, run only after the project is
        // confirmed opted in and its endpoint can receive context, and before
        // any spec byte is read. The job's declared repository must be exactly
        // the checkout of this issue's single verified open lane, and the
        // task's worktree must be that same lane — not merely another
        // worktree in the same repository. Canonicalization failures fail
        // closed rather than falling back to a textual comparison.
        let scope = |project: &crate::issue::project::Project,
                     front: &crate::issue::model::Front|
         -> Result<()> {
            if snapshot.cloud_lane {
                let binding = snapshot
                    .lane_binding
                    .as_ref()
                    .ok_or_else(|| Error::internal("approved cloud intake has no lane binding"))?;
                cloud_intake_lane(project, front, &binding.0, &binding.1, &binding.2)?;
                return Ok(());
            }
            let lane = self.dispatch_lane("job dispatch", project, front)?;
            let lane_root = crate::worktree::main_root(&lane).map_err(|error| {
                crate::context_pack::Refusal::ScopeConflict {
                    detail: format!(
                        "issue {}'s lane {} has no proven repository: {error}",
                        front.id,
                        lane.display()
                    ),
                }
                .error()
            })?;
            let repo = plan.job.repo.as_deref().ok_or_else(|| {
                crate::context_pack::Refusal::ScopeConflict {
                    detail: format!("issue-linked job '{}' names no repository", plan.job.id),
                }
                .error()
            })?;
            let repo = std::path::Path::new(repo).canonicalize().map_err(|error| {
                crate::context_pack::Refusal::ScopeConflict {
                    detail: format!(
                        "job '{}' repository {repo} cannot be resolved: {error}",
                        plan.job.id
                    ),
                }
                .error()
            })?;
            if repo != lane_root {
                return Err(crate::context_pack::Refusal::ScopeConflict {
                    detail: format!(
                        "job '{}' names repository {}, but issue {}'s lane {} is in {}",
                        plan.job.id,
                        repo.display(),
                        front.id,
                        lane.display(),
                        lane_root.display()
                    ),
                }
                .error());
            }
            let worktree = plan.task.worktree.as_deref().ok_or_else(|| {
                crate::context_pack::Refusal::ScopeConflict {
                    detail: format!("issue-linked task '{}' binds no worktree", plan.task.id),
                }
                .error()
            })?;
            let task_lane = crate::worktree::layout::worktree_dir(&lane_root, worktree);
            let task_lane = task_lane.canonicalize().map_err(|error| {
                crate::context_pack::Refusal::ScopeConflict {
                    detail: format!(
                        "task '{}' worktree {} cannot be resolved: {error}",
                        plan.task.id,
                        task_lane.display()
                    ),
                }
                .error()
            })?;
            if task_lane != lane {
                return Err(crate::context_pack::Refusal::ScopeConflict {
                    detail: format!(
                        "task '{}' binds worktree {}, not issue {}'s verified lane {}",
                        plan.task.id,
                        task_lane.display(),
                        front.id,
                        lane.display()
                    ),
                }
                .error());
            }
            Ok(())
        };
        let prepared = crate::issue::dispatch::job_context(
            pm,
            gated,
            crate::issue::dispatch::JobContext {
                job: &plan.job,
                task: &plan.task,
                revision: plan.revision,
                message: &plan.message_id,
                target,
                admission_scope: Some(&scope),
            },
            no_lessons,
            approved_items,
            snapshot.relative_spec_file.as_deref(),
        )?;
        let Some(prepared) = prepared else {
            return legacy("the assigned project is not opted in to agent delivery".to_string());
        };
        Ok(store::PreparedJobKickoff {
            body: prepared.body.into_owned(),
            selection: store::IssueSelection::Pin(prepared.manifest.pin_payload(&plan.message_id)),
            intake_acceptance,
        })
    }

    /// CAD-1846: a job whose tracker id no project holds is normally legacy
    /// (jobs need not name a tracker issue). But when the job's declared
    /// repository belongs to a registered project that explicitly opted in to
    /// agent delivery, the missing canonical issue context is a known
    /// requirement and must fail closed instead of being mislabeled as an
    /// opt-out. One bounded pin over the registered projects, only on this
    /// exceptional resolution path; no default or current-screen project is
    /// ever guessed.
    fn refuse_known_opted_in_unheld(
        &self,
        pm: &crate::issue::Pm,
        plan: &crate::store::DispatchPlan,
    ) -> Result<()> {
        let Some(repo) = plan.job.repo.as_deref() else {
            return Ok(());
        };
        let Ok(repo) = std::path::Path::new(repo).canonicalize() else {
            return Ok(());
        };
        let (role, _) = crate::context_pack::selection_role(plan.worker.team_role.as_deref());
        for project in crate::issue::project::list(&pm.dir)? {
            if !crate::issue::start::declared_repos(&project)
                .iter()
                .any(|root| root == &repo)
            {
                continue;
            }
            if crate::issue::context::pin(&project, Some(role)).state != "unconfigured" {
                return Err(crate::context_pack::Refusal::ScopeConflict {
                    detail: format!(
                        "job '{}' names issue '{}' that no project holds, while its \
                         repository {} is declared by opted-in project '{}'; the \
                         canonical issue context cannot be resolved",
                        plan.job.id,
                        plan.job.issue_id.as_deref().unwrap_or_default(),
                        repo.display(),
                        project.key
                    ),
                }
                .error());
            }
        }
        Ok(())
    }
}
