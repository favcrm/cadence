use super::operations::{ensure_lane, git_line};
use super::*;

impl<H: CoordHttp> Coordinator<H> {
    /// Persist the kickoff message id before the actor is messaged.
    /// A retry returns the same id and does not replace its origin.
    pub(super) fn reserve_kickoff(&self, claimed: &Assignment) -> Result<String> {
        let claim_id = claimed.claim_id.clone().ok_or_else(|| {
            Error::rejected("the local claim has no id; the actor was not messaged")
        })?;
        if !prefixed_id(&claim_id, "hlc_") {
            return Err(Error::rejected(
                "the local claim has no id; the actor was not messaged",
            ));
        }
        let organization_id = self.org_id.clone();
        let audience = self.audience.clone();
        self.with_ledger(|ledger| {
            let (id, fresh) = {
                let recorded = ledger.attempts.values().any(|attempt| {
                    attempt.assignment_id.as_deref() == Some(claimed.assignment_id.as_str())
                });
                let Some(attempt) = ledger
                    .attempts
                    .values_mut()
                    .find(|attempt| claim_still_active(attempt, claimed))
                else {
                    return Err(if recorded {
                        Error::rejected(
                            "this claim is no longer active; a later generation was not messaged with its kickoff",
                        )
                    } else {
                        Error::rejected(
                            "the assignment was not recorded before the actor was messaged",
                        )
                    });
                };
                if let Some(id) = attempt
                    .kickoff_reserved
                    .clone()
                    .or_else(|| attempt.kickoff_message.clone())
                {
                    (id, false)
                } else {
                    let id = message_id();
                    attempt.kickoff_reserved = Some(id.clone());
                    attempt.origin_claim_id = Some(claim_id.clone());
                    attempt.origin_generation = Some(claimed.generation);
                    (id, true)
                }
            };
            if let Some(origin) = ledger.origins.get(&id) {
                if origin.assignment_id != claimed.assignment_id
                    || origin.claim_id != claim_id
                    || origin.generation != claimed.generation
                    || origin.organization_id != self.org_id || origin.audience != self.audience
                    || origin.subject_id != self.subject_id || origin.issuer != self.issuer
                {
                    return Err(Error::rejected(
                        "this claim is no longer active; a later generation was not messaged with its kickoff",
                    ));
                }
                return Ok(id);
            }
            if !fresh && self.subject_id.is_some() {
                return Err(Error::rejected("reserved kickoff has no original member pin; it cannot inherit the current login"));
            }
            let (origin_claim, origin_generation) = if fresh {
                (claim_id.clone(), claimed.generation)
            } else {
                ledger
                    .attempts
                    .values()
                    .find(|attempt| claim_still_active(attempt, claimed))
                    .and_then(|attempt| {
                        attempt.origin_claim_id.clone().zip(attempt.origin_generation)
                    })
                    .ok_or_else(|| {
                        Error::rejected(
                            "that kickoff has no originating claim; a later claim is not authority to report it",
                        )
                    })?
            };
            if origin_claim != claim_id || origin_generation != claimed.generation {
                return Err(Error::rejected(
                    "this claim is no longer active; a later generation was not messaged with its kickoff",
                ));
            }
            let lane = ledger
                .attempts
                .values()
                .find(|attempt| claim_still_active(attempt, claimed))
                .and_then(|attempt| attempt.lane.clone());
            ledger.origins.insert(
                id.clone(),
                Origin {
                    message_id: id.clone(),
                    organization_id: organization_id.clone(),
                    audience: audience.clone(),
                    subject_id: self.subject_id.clone(),
                    issuer: self.issuer.clone(),
                    assignment_id: claimed.assignment_id.clone(),
                    claim_id: origin_claim,
                    generation: origin_generation,
                    lane,
                    settled: false,
                },
            );
            Ok(id)
        })
    }

    pub(super) fn mark_kickoff_delivered(&self, assignment: &str, message: &str) -> Result<()> {
        self.with_ledger(|ledger| {
            let settled = ledger
                .origins
                .get(message)
                .is_some_and(|origin| origin.assignment_id == assignment && origin.settled);
            if settled {
                return Ok(());
            }
            if !ledger.origins.contains_key(message) {
                return Err(Error::rejected(
                    "the actor receipt is not the reserved kickoff; nothing was recorded as delivered",
                ));
            }
            let reserved = ledger.attempts.values().any(|attempt| {
                attempt.assignment_id.as_deref() == Some(assignment)
                    && (attempt.kickoff_reserved.as_deref() == Some(message)
                        || attempt.kickoff_message.as_deref() == Some(message))
            });
            if !reserved {
                return Err(Error::rejected(
                    "the actor receipt is not the reserved kickoff; nothing was recorded as delivered",
                ));
            }
            for attempt in ledger.attempts.values_mut() {
                if attempt.assignment_id.as_deref() == Some(assignment) {
                    attempt.kickoff_message = Some(message.to_string());
                }
            }
            Ok(())
        })
    }

    /// Delivered kickoff for this claim only. A newer generation's message
    /// is not already delivered for the checkout this activation opened.
    pub(super) fn delivered_kickoff(&self, claimed: &Assignment) -> Result<Option<String>> {
        self.with_ledger(|ledger| {
            Ok(ledger.attempts.values().find_map(|attempt| {
                claim_still_active(attempt, claimed)
                    .then(|| attempt.kickoff_message.clone())
                    .flatten()
            }))
        })
    }

    pub(super) fn origin_for_message(&self, message: &str) -> Result<(String, String, u64)> {
        self.with_ledger(|ledger| {
            let origin = ledger.origins.get(message).ok_or_else(|| {
                Error::rejected(
                    "that kickoff has no originating claim; a later claim is not authority to report it",
                )
            })?;
            if origin.organization_id != self.org_id || origin.audience != self.audience
                || origin.subject_id != self.subject_id || origin.issuer != self.issuer {
                return Err(Error::rejected("kickoff belongs to its original workspace member and issuer"));
            }
            Ok((
                origin.assignment_id.clone(),
                origin.claim_id.clone(),
                origin.generation,
            ))
        })
    }

    /// The claim reserved with this assignment's current kickoff.
    /// The mutable ledger claim is not authority.
    pub(super) fn origin_for_assignment(&self, assignment: &str) -> Result<(String, u64)> {
        self.with_ledger(|ledger| {
            let attempt = ledger
                .attempts
                .values()
                .find(|attempt| {
                    attempt.assignment_id.as_deref() == Some(assignment) && !attempt.fenced
                })
                .ok_or_else(|| {
                    Error::rejected(
                        "no local claim for that assignment; connect again to recover it rather than inventing a report",
                    )
                })?;
            let message = match attempt
                .kickoff_message
                .clone()
                .or_else(|| attempt.kickoff_reserved.clone())
            {
                Some(message) => message,
                // CAD-1964: a profile-scoped session has no local actor to
                // message, so the claim it made in this ledger is its only
                // authority. The board still re-checks the claim, its
                // generation and the client id on every report.
                None if attempt.session_profile.is_some() => {
                    return match (attempt.claim_id.clone(), attempt.generation) {
                        (Some(claim), Some(generation)) => Ok((claim, generation)),
                        _ => Err(Error::rejected(
                            "that assignment has no claim this session made; a report needs one",
                        )),
                    };
                }
                None => {
                    return Err(Error::rejected(
                        "that assignment has no kickoff identity; a later claim is not authority to report it",
                    ));
                }
            };
            let origin = ledger.origins.get(&message).ok_or_else(|| {
                Error::rejected(
                    "that assignment has no originating claim; a later claim is not authority to report it",
                )
            })?;
            if origin.assignment_id != assignment || origin.organization_id != self.org_id
                || origin.audience != self.audience || origin.subject_id != self.subject_id || origin.issuer != self.issuer {
                return Err(Error::rejected(
                    "kickoff identity does not match that assignment",
                ));
            }
            Ok((origin.claim_id.clone(), origin.generation))
        })
    }

    pub(super) fn block_claim(&mut self, claimed: &Assignment, text: &str) -> Result<bool> {
        if self.ensure_active().is_err() {
            return Ok(false);
        }
        let Some(claim_id) = claimed.claim_id.as_deref() else {
            return Ok(false);
        };
        let kind = claimed.is_pinned_review().then_some("review");
        let Ok(text) = wire::bounded_report_text_kind(
            &wire::ReportIdentity {
                organization_id: &claimed.organization_id,
                claim_id,
                generation: claimed.generation,
            },
            "blocked",
            None,
            kind,
            &claimed.assignment_id,
            text,
        ) else {
            return Ok(false);
        };
        self.report_claimed_kind(
            &claimed.assignment_id,
            claim_id,
            claimed.generation,
            "blocked",
            Some(&text),
            None,
            kind,
            None,
            None,
        )
        .map(|_| true)
    }

    pub(super) fn activation_failure(&mut self, claimed: &Assignment, error: Error) -> Error {
        if let Err(cancelled) = self.ensure_active() {
            return cancelled;
        }
        if error.code() == Some("binding_cancelled") {
            return error;
        }
        // Adapter errors can name local models and worker allowlists. Keep the
        // detail local rather than copying operator configuration to the board.
        let blocked = if claimed
            .spawn
            .as_ref()
            .is_some_and(|spec| spec.review_role.is_some())
        {
            self.block_claim(claimed, "Local OMP reviewer could not start. Check the runner's role configuration and launch policy.")
        } else {
            self.block_claim(claimed, &error.to_string())
        };
        let blocked = match blocked {
            Ok(blocked) => blocked,
            Err(report) if report.kind() == "unknown" => {
                return Error::unknown(format!("local activation failed: {error}; {report}"));
            }
            Err(report) if report.kind() == "internal" => {
                return Error::internal(format!("local activation failed: {error}; {report}"));
            }
            Err(report) if report.code() == Some("unsupported_work_kind") => {
                return Error::invalid(
                    "unsupported_work_kind",
                    format!("local activation failed: {error}; {report}"),
                );
            }
            Err(_) => false,
        };
        if let Err(cancelled) = self.ensure_active() {
            return cancelled;
        }
        if blocked {
            Error::invalid("assignment_blocked", error.to_string())
        } else {
            error
        }
    }

    /// Lane already stored for this claim, or a new one that does not
    /// sit on an unsettled earlier actor's branch.
    pub(super) fn lane_for(
        &self,
        claimed: &Assignment,
        name: Option<&str>,
        root: &Path,
    ) -> Result<String> {
        let claim_id = claimed
            .claim_id
            .clone()
            .ok_or_else(|| Error::rejected("the local claim has no id; no worktree was created"))?;
        self.with_ledger(|ledger| {
            if !ledger.attempts.values().any(|attempt| claim_still_active(attempt, claimed)) {
                return Err(Error::invalid(
                    "fenced",
                    "the claim is no longer active; no worktree was created",
                ));
            }
            if ledger.attempts.values().any(|attempt| {
                attempt.assignment_id.as_deref() == Some(claimed.assignment_id.as_str())
                    && (attempt.retired_lane_guard
                        || attempt.reassign_fingerprint.as_deref() == Some("cancel"))
            }) {
                return Err(Error::rejected(format!(
                    "the earlier lane for {} is not released or reconciled; \
                     no worktree was created",
                    claimed.issue_id
                )));
            }
            if let Some(path) = ledger.attempts.values().find_map(|attempt| {
                (attempt.assignment_id.as_deref() == Some(claimed.assignment_id.as_str())
                    && (attempt.lane_claim.as_deref() != Some(claim_id.as_str())
                        || attempt.lane_generation != Some(claimed.generation)))
                .then_some(attempt.worktree.as_deref())
                .flatten()
                .filter(|path| recorded_lane_present(path))
            }) {
                return Err(Error::rejected(format!(
                    "an earlier lane for {} at {path:?} is not released; inspect it and \
                     reconcile its assignment before opening another worktree",
                    claimed.issue_id
                )));
            }
            if let Some(lane) = ledger.attempts.values().find_map(|attempt| {
                (claim_still_active(attempt, claimed)
                    && attempt.lane_claim.as_deref() == Some(claim_id.as_str())
                    && attempt.lane_generation == Some(claimed.generation))
                .then(|| attempt.lane.clone())
                .flatten()
            }) {
                return Ok(lane);
            }
            let root_str = root.to_string_lossy().into_owned();
            if let Some((retry_lane, retry_wt)) = ledger.attempts.values().find_map(|attempt| {
                (claim_still_active(attempt, claimed) && !attempt.retired_lane_guard)
                    .then(|| {
                        let lane = attempt.retry_lane.clone()?;
                        let wt = attempt.retry_worktree.clone()?;
                        let repo_ok = attempt
                            .retry_repo
                            .as_deref()
                            .is_some_and(|repo| repo == root_str)
                            || worktree::main_root(Path::new(&wt)).ok().as_deref() == Some(root);
                        let dir_ok = fs::symlink_metadata(&wt)
                            .is_ok_and(|m| m.is_dir() && !m.file_type().is_symlink());
                        (repo_ok && dir_ok).then_some((lane, wt))
                    })
                    .flatten()
            }) {
                for origin in ledger.origins.values_mut() {
                    if origin.assignment_id == claimed.assignment_id
                        && origin.generation < claimed.generation
                        && origin.lane.as_deref() == Some(retry_lane.as_str())
                    {
                        origin.settled = true;
                    }
                }
                let occupied = ledger.origins.values().any(|origin| {
                    origin.assignment_id == claimed.assignment_id
                        && !origin.settled
                        && (origin.claim_id != claim_id || origin.generation != claimed.generation)
                        && origin.lane.as_deref() == Some(retry_lane.as_str())
                });
                if occupied {
                    return Err(Error::rejected(
                        "that worktree still belongs to an unsettled actor; a new generation was not checked out there",
                    ));
                }
                for attempt in ledger.attempts.values_mut() {
                    if claim_still_active(attempt, claimed) {
                        attempt.lane = Some(retry_lane.clone());
                        attempt.worktree = Some(retry_wt.clone());
                        attempt.lane_claim = Some(claim_id.clone());
                        attempt.lane_generation = Some(claimed.generation);
                        attempt.lane_repo = Some(root_str.clone());
                        attempt.retry_lane = None;
                        attempt.retry_worktree = None;
                        attempt.retry_repo = None;
                    }
                }
                return Ok(retry_lane);
            }
            let lane = bounded_lane(
                &claimed.issue_id,
                name,
                &claimed.assignment_id,
                claimed.generation,
            )?;
            let occupied = ledger.origins.values().any(|origin| {
                origin.assignment_id == claimed.assignment_id
                    && !origin.settled
                    && (origin.claim_id != claim_id || origin.generation != claimed.generation)
                    && origin.lane.as_deref() == Some(lane.as_str())
            });
            if occupied {
                return Err(Error::rejected(
                    "that worktree still belongs to an unsettled actor; a new generation was not checked out there",
                ));
            }
            for attempt in ledger.attempts.values_mut() {
                if claim_still_active(attempt, claimed) {
                    attempt.lane = Some(lane.clone());
                    attempt.lane_claim = Some(claim_id.clone());
                    attempt.lane_generation = Some(claimed.generation);
                    attempt.lane_repo = Some(root.to_string_lossy().into_owned());
                    attempt.worktree = None;
                }
            }
            Ok(lane)
        })
    }

    /// True when this claim generation was already reported terminal.
    /// A later running or queued snapshot must not reserve another message.
    pub(super) fn claim_already_ended(&self, claimed: &Assignment) -> Result<bool> {
        let Some(claim_id) = claimed.claim_id.as_deref() else {
            return Ok(false);
        };
        self.with_ledger(|ledger| {
            let settled = ledger.origins.values().any(|origin| {
                origin.assignment_id == claimed.assignment_id
                    && origin.claim_id == claim_id
                    && origin.generation == claimed.generation
                    && origin.settled
            });
            let ended = ledger.attempts.values().any(|attempt| {
                attempt.assignment_id.as_deref() == Some(claimed.assignment_id.as_str())
                    && attempt.claim_id.as_deref() == Some(claim_id)
                    && attempt.generation == Some(claimed.generation)
                    && attempt_ended(&attempt.state)
            });
            Ok(settled || ended)
        })
    }

    pub(super) fn resolve_resume_lane(
        &self,
        claimed: &Assignment,
        spec: &ResumeSpec,
        seat_aliases: &std::collections::BTreeMap<String, String>,
    ) -> Result<(String, String, String, bool)> {
        let claim_id = claimed
            .claim_id
            .clone()
            .ok_or_else(|| Error::rejected("the local claim has no id; resume refused"))?;
        let seat_alias_from_id = spec
            .target_agent_id
            .as_deref()
            .and_then(|id| seat_aliases.get(id).map(String::as_str));
        if spec.target_agent_id.is_some() && seat_alias_from_id.is_none() {
            return Err(Error::invalid(
                "resume_agent_not_found",
                "the targeted local seat agent is not connected on this runner",
            ));
        }
        let (lane, wt_str, lane_repo, target_alias, is_seat) = self.with_ledger(|ledger| {
            if !ledger
                .attempts
                .values()
                .any(|attempt| claim_still_active(attempt, claimed))
            {
                return Err(Error::invalid(
                    "fenced",
                    "the claim is no longer active; resume refused",
                ));
            }
            if let Some((lane, wt, repo, alias)) = ledger.attempts.values().find_map(|attempt| {
                (claim_still_active(attempt, claimed)
                    && attempt.lane_claim.as_deref() == Some(claim_id.as_str())
                    && attempt.lane_generation == Some(claimed.generation)
                    && !attempt.retired_lane_guard)
                    .then(|| {
                        Some((
                            attempt.lane.clone()?,
                            attempt.worktree.clone()?,
                            attempt.lane_repo.clone(),
                            attempt.lane_alias.clone()?,
                        ))
                    })
                    .flatten()
            }) {
                let is_seat = spec.target_agent_id.is_some()
                    || seat_aliases.values().any(|candidate| candidate == &alias);
                return Ok((lane, wt, repo, alias, is_seat));
            }

            let prior = if let Some(prior_id) = spec.prior_assignment_id.as_deref() {
                ledger
                    .attempts
                    .values()
                    .find(|attempt| attempt.assignment_id.as_deref() == Some(prior_id))
                    .ok_or_else(|| {
                        Error::invalid(
                            "resume_lane_not_found",
                            format!("no local lane is recorded for assignment {prior_id}"),
                        )
                    })?
                    .clone()
            } else {
                let expected_alias = spec.lane_alias.as_deref().or(seat_alias_from_id);
                let mut same_issue: Vec<&Attempt> = ledger
                    .attempts
                    .values()
                    .filter(|attempt| {
                        attempt.assignment_id.as_deref() != Some(claimed.assignment_id.as_str())
                            && attempt.issue_id == claimed.issue_id
                            && attempt.worktree.is_some()
                            && expected_alias
                                .is_none_or(|alias| attempt.lane_alias.as_deref() == Some(alias))
                    })
                    .collect();
                same_issue.sort_by_key(|attempt| attempt.generation.unwrap_or(0));
                if let Some(found) = same_issue.pop() {
                    found.clone()
                } else if let Some(alias) = expected_alias {
                    let on_other_issue = ledger.attempts.values().any(|attempt| {
                        attempt.issue_id != claimed.issue_id
                            && attempt.lane_alias.as_deref() == Some(alias)
                    });
                    if on_other_issue {
                        return Err(Error::invalid(
                            "resume_issue_mismatch",
                            format!(
                                "local lane '{alias}' belongs to another issue, not {}",
                                claimed.issue_id
                            ),
                        ));
                    }
                    return Err(Error::invalid(
                        "resume_lane_not_found",
                        format!("no resumable local lane was found for {}", claimed.issue_id),
                    ));
                } else {
                    return Err(Error::invalid(
                        "resume_lane_not_found",
                        format!("no resumable local lane was found for {}", claimed.issue_id),
                    ));
                }
            };

            if prior.issue_id != claimed.issue_id {
                return Err(Error::invalid(
                    "resume_issue_mismatch",
                    format!(
                        "recorded lane belongs to {} rather than {}",
                        prior.issue_id, claimed.issue_id
                    ),
                ));
            }
            if prior.retired_lane_guard || prior.reassign_fingerprint.as_deref() == Some("cancel") {
                return Err(Error::invalid(
                    "resume_lane_retired",
                    "that local lane was cancelled or retired and cannot be resumed",
                ));
            }
            if let Some(recorded_runner) = prior.lane_runner_id.as_deref() {
                if recorded_runner != spec.runner_id {
                    return Err(Error::invalid(
                        "resume_runner_mismatch",
                        format!(
                            "recorded lane belongs to runner {recorded_runner}, not {}",
                            spec.runner_id
                        ),
                    ));
                }
            }
            if let (Some(recorded_alias), Some(req_alias)) =
                (prior.lane_alias.as_deref(), spec.lane_alias.as_deref())
            {
                if recorded_alias != req_alias {
                    return Err(Error::invalid(
                        "resume_alias_mismatch",
                        format!("recorded lane alias '{recorded_alias}' does not match '{req_alias}'"),
                    ));
                }
            }
            if let (Some(recorded_alias), Some(seat_alias)) =
                (prior.lane_alias.as_deref(), seat_alias_from_id)
            {
                if recorded_alias != seat_alias {
                    return Err(Error::invalid(
                        "resume_alias_mismatch",
                        format!(
                            "recorded lane alias '{recorded_alias}' does not match seat '{seat_alias}'"
                        ),
                    ));
                }
            }
            if let (Some(req_alias), Some(seat_alias)) =
                (spec.lane_alias.as_deref(), seat_alias_from_id)
            {
                if req_alias != seat_alias {
                    return Err(Error::invalid(
                        "resume_alias_mismatch",
                        format!("lane_alias '{req_alias}' does not match seat '{seat_alias}'"),
                    ));
                }
            }
            let target_alias = prior
                .lane_alias
                .clone()
                .or_else(|| spec.lane_alias.clone())
                .or_else(|| seat_alias_from_id.map(str::to_string))
                .ok_or_else(|| {
                    Error::invalid(
                        "resume_lane_not_found",
                        "recorded assignment has no local agent alias to resume",
                    )
                })?;
            let (Some(lane), Some(wt_str)) = (prior.lane.clone(), prior.worktree.clone()) else {
                return Err(Error::invalid(
                    "resume_worktree_missing",
                    "recorded assignment has no worktree directory on disk",
                ));
            };
            let is_seat = spec.target_agent_id.is_some()
                || seat_aliases.values().any(|candidate| candidate == &target_alias);
            Ok((lane, wt_str, prior.lane_repo.clone(), target_alias, is_seat))
        })?;

        let wt_path = Path::new(&wt_str);
        let wt_meta = fs::symlink_metadata(wt_path).map_err(|_| {
            Error::invalid(
                "resume_worktree_missing",
                format!("recorded worktree {wt_str} no longer exists on disk"),
            )
        })?;
        if wt_meta.file_type().is_symlink() || !wt_meta.is_dir() {
            return Err(Error::invalid(
                "resume_worktree_missing",
                "recorded worktree path is not a regular directory",
            ));
        }
        if git_line(wt_path, &["rev-parse", "--is-inside-work-tree"]) != "true" {
            return Err(Error::invalid(
                "resume_worktree_missing",
                format!("recorded worktree {wt_str} is not an active git checkout"),
            ));
        }
        let repo_root = lane_repo.or_else(|| {
            worktree::main_root(wt_path)
                .ok()
                .map(|p| p.to_string_lossy().into_owned())
        });
        self.with_ledger(|ledger| {
            for attempt in ledger.attempts.values_mut() {
                if claim_still_active(attempt, claimed) {
                    attempt.lane = Some(lane.clone());
                    attempt.worktree = Some(wt_str.clone());
                    attempt.lane_claim = Some(claim_id.clone());
                    attempt.lane_generation = Some(claimed.generation);
                    attempt.lane_repo = repo_root.clone();
                    attempt.lane_alias = Some(target_alias.clone());
                    attempt.lane_runner_id = Some(spec.runner_id.clone());
                }
            }
            Ok(())
        })?;
        Ok((lane, wt_str, target_alias, is_seat))
    }

    pub(super) fn activate<F>(
        &mut self,
        assignment: &Assignment,
        root: &Path,
        name: Option<&str>,
        alias: &str,
        deliver: &mut F,
    ) -> Result<Value>
    where
        F: FnMut(&Kickoff) -> Result<Value>,
    {
        let mut no_spawn =
            |_: &SpawnSpec, _: &Path, _: &events::SpawnClaim<'_>| -> Result<(String, String)> {
                Err(Error::rejected("spawn target is not enabled in this mode"))
            };
        let mut no_resume =
            |_: &ResumeSpec, _: &str, _: &Path, _: &str, _: bool| -> Result<String> {
                Err(Error::rejected("resume target is not enabled in this mode"))
            };
        self.activate_target(
            assignment,
            name,
            PickupTarget::Seat {
                alias: alias.to_string(),
                repo_root: root.to_path_buf(),
            },
            None,
            &mut no_spawn,
            &mut no_resume,
            deliver,
        )
    }

    #[allow(clippy::too_many_arguments)]
    pub(super) fn activate_target<F>(
        &mut self,
        assignment: &Assignment,
        name: Option<&str>,
        target: PickupTarget,
        runner_id: Option<&str>,
        spawn_actor: SpawnActorMut<'_>,
        resume_actor: ResumeActorMut<'_>,
        deliver: &mut F,
    ) -> Result<Value>
    where
        F: FnMut(&Kickoff) -> Result<Value>,
    {
        self.ensure_active()?;
        if assignment.is_pinned_review() && !matches!(target, PickupTarget::Spawn { .. }) {
            return Err(Error::invalid(
                "unsupported_work_kind",
                "staged reviews require dedicated managed spawn pickup",
            ));
        }
        let client_agent_id = self.client_agent_id()?;
        let claimed = if assignment.state == "blocked" {
            self.remember_discovered(assignment)?;
            if assignment.claim_id.is_none()
                || assignment.client_agent_id.as_deref() != Some(client_agent_id.as_str())
            {
                return Err(Error::invalid(
                    "fenced",
                    "this blocked assignment is not this machine's claim; nothing was started",
                ));
            }
            assignment.clone()
        } else if assignment.state == "running"
            && assignment.client_agent_id.as_deref() != Some(client_agent_id.as_str())
        {
            return Err(Error::invalid(
                "fenced",
                "another local worker of this member already holds the claim; this machine did not start a second one",
            ));
        } else if assignment.is_pinned_review() {
            let profile_id = assignment
                .spawn
                .as_ref()
                .and_then(|spec| spec.profile_id.as_deref());
            self.claim_profile_kind(
                assignment,
                &client_agent_id,
                profile_id,
                Some("review"),
                None,
            )?
        } else {
            // Lists are observations, not execution authority. Replay the
            // live claim even for this machine before any local handoff.
            self.claim(assignment)?
        };
        if self.claim_already_ended(&claimed)? {
            return Err(Error::invalid(
                "terminal",
                "that assignment already ended; it was not reopened",
            ));
        }
        // A blocked row is already this claim. Mark it running before the
        // actor is messaged so a fast completion cannot land first and
        // then be downgraded. A fresh claim is already running.
        let mut current = claimed.clone();
        if assignment.state == "blocked" {
            let (claim_id, generation) = self.resume_binding(&claimed)?;
            let kind = claimed.is_pinned_review().then_some("review");
            current = self.report_claimed_kind(
                &claimed.assignment_id,
                &claim_id,
                generation,
                "running",
                None,
                None,
                kind,
                None,
                None,
            )?;
        }
        if let PickupTarget::Spawn { spec, .. } = &target {
            if (spec.review_role.is_some()
                || current
                    .spawn
                    .as_ref()
                    .is_some_and(|s| s.review_role.is_some()))
                && current.spawn.as_ref() != Some(spec)
            {
                return Err(self.activation_failure(
                    &current,
                    Error::rejected("OMP review spawn changed during claim"),
                ));
            }
        }
        // A cancellation must not retire this claim between lane reservation
        // and the checkout/actor handoff being recorded.
        let _assignment_lock = self.assignment_lock(&current.assignment_id)?;
        let (lane, path, resume_resolved) = match &target {
            PickupTarget::Resume { spec, seat_aliases } => {
                match self.resolve_resume_lane(&current, spec, seat_aliases) {
                    Ok((lane, wt, target_alias, is_seat)) => {
                        (lane, wt, Some((spec, target_alias, is_seat)))
                    }
                    Err(error) => return Err(self.activation_failure(&current, error)),
                }
            }
            PickupTarget::Seat { repo_root, .. } | PickupTarget::Spawn { repo_root, .. } => {
                let root = repo_root.as_path();
                let lane = match self.lane_for(&current, name, root) {
                    Ok(lane) => lane,
                    Err(error) => {
                        return Err(self.activation_failure(&current, error));
                    }
                };
                #[cfg(test)]
                if let Some(wait) = self.before_lane_open.clone() {
                    wait();
                }
                let pinned = self.with_ledger(|ledger| {
                    Ok(ledger.attempts.values().find_map(|attempt| {
                        (attempt.assignment_id.as_deref() == Some(current.assignment_id.as_str())
                            && attempt.lane_claim.as_deref() == current.claim_id.as_deref()
                            && attempt.lane_generation == Some(current.generation))
                        .then(|| attempt.worktree.clone())
                        .flatten()
                    }))
                })?;
                let opened = match pinned {
                    Some(path) => worktree::main_root(Path::new(&path))
                        .and_then(|original_root| ensure_lane(&original_root, &lane, None)),
                    None => ensure_lane(root, &lane, None),
                };
                let dir = match opened {
                    Ok(dir) => dir,
                    Err(error) => {
                        return Err(self.activation_failure(&current, error));
                    }
                };
                let path = dir.display().to_string();
                self.with_ledger(|ledger| {
                    for attempt in ledger.attempts.values_mut() {
                        if attempt.assignment_id.as_deref() == Some(current.assignment_id.as_str())
                            && attempt.lane_claim.as_deref() == current.claim_id.as_deref()
                            && attempt.lane_generation == Some(current.generation)
                        {
                            attempt.worktree = Some(path.clone());
                        }
                    }
                    Ok(())
                })?;
                (lane, path, None)
            }
        };
        let dir = PathBuf::from(&path);
        let actor = if let Some(message) = self.delivered_kickoff(&current)? {
            json!({"message": message, "state": "already_delivered"})
        } else {
            #[cfg(test)]
            if let Some(wait) = self.before_reservation.clone() {
                wait();
            }
            let message_id = self.reserve_kickoff(&current)?;
            let (_origin_assignment, origin_claim, origin_generation) =
                self.origin_for_message(&message_id)?;
            let (target_alias, spawned_adapter, resumed_adapter, eff_runner_id) =
                if let Some((spec, alias, is_seat)) = resume_resolved {
                    match resume_actor(spec, &alias, &dir, &current.assignment_id, is_seat) {
                        Ok(adapter) => (alias, None, Some(adapter), Some(spec.runner_id.clone())),
                        Err(error) => return Err(self.activation_failure(&current, error)),
                    }
                } else if let PickupTarget::Spawn { spec, .. } = &target {
                    let claim = events::SpawnClaim {
                        assignment_id: &current.assignment_id,
                        review: spec.review_role.as_ref().map(|_| events::ReviewClaim {
                            claim_id: origin_claim.clone(),
                            generation: origin_generation,
                        }),
                    };
                    match spawn_actor(spec, &dir, &claim) {
                        Ok((alias, adapter)) => {
                            (alias, Some(adapter), None, Some(spec.runner_id.clone()))
                        }
                        Err(error) => return Err(self.activation_failure(&current, error)),
                    }
                } else if let PickupTarget::Seat { alias, .. } = &target {
                    (alias.clone(), None, None, runner_id.map(str::to_string))
                } else {
                    return Err(self.activation_failure(
                        &current,
                        Error::rejected("local target alias is missing"),
                    ));
                };
            // Opening OMP can take longer than a board-side cancellation.
            // A local reservation is not authority to start a stale review.
            if current
                .spawn
                .as_ref()
                .is_some_and(|s| s.review_role.is_some())
            {
                let path = format!("{}/{}", self.base(), current.assignment_id);
                let reply = self.exchange("GET", &path, None)?;
                let live = self.parse_owned(&reply)?;
                if !live.is_pinned_review()
                    || live.assignment_id != current.assignment_id
                    || live.issue_id != current.issue_id
                    || live.spawn != current.spawn
                    || live.state != "running"
                    || live.target != current.target
                    || live.generation != current.generation
                    || live.claim_id != current.claim_id
                    || live.client_agent_id != current.client_agent_id
                    || live.profile_id != current.profile_id
                {
                    return Err(Error::invalid(
                        "fenced",
                        "OMP review changed during startup",
                    ));
                }
            }
            self.with_ledger(|ledger| {
                guard_review_handoff(ledger, &current, &message_id)?;
                for attempt in ledger.attempts.values_mut() {
                    if attempt.assignment_id.as_deref() == Some(current.assignment_id.as_str())
                        && attempt.lane_claim.as_deref() == current.claim_id.as_deref()
                        && attempt.lane_generation == Some(current.generation)
                    {
                        attempt.lane_alias = Some(target_alias.clone());
                        if let Some(ref rid) = eff_runner_id {
                            attempt.lane_runner_id = Some(rid.clone());
                        }
                    }
                }
                Ok(())
            })?;
            let review = if current.is_pinned_review() {
                current.spawn.as_ref().and_then(|spec| {
                    spec.review_id
                        .as_deref()
                        .map(|review_id| reporting::ReviewKickoffMeta {
                            review_id: review_id.to_string(),
                            omp_review_role: spec.review_role.clone(),
                            harness: spec.provider.clone(),
                            slot: spec.slot.clone(),
                            target: spec.target.clone(),
                            brief: spec.brief.clone(),
                            profile_id: spec.profile_id.clone(),
                        })
                })
            } else {
                None
            };
            let kickoff = Kickoff {
                alias: &target_alias,
                issue_id: &current.issue_id,
                assignment_id: &current.assignment_id,
                worktree: &path,
                message_id: &message_id,
                claim_id: &origin_claim,
                generation: origin_generation,
                organization_id: &current.organization_id,
                audience: self.audience.as_str(),
                subject_id: self.subject_id.as_deref(),
                issuer: self.issuer.as_deref(),
                profile_id: current.profile_id.as_deref(),
                action: &current.action,
                note: current.text.as_deref(),
                review,
                task_bundle: current.task_bundle.clone(),
            };
            match deliver(&kickoff) {
                Ok(value) => {
                    let message = value
                        .get("message")
                        .and_then(Value::as_str)
                        .unwrap_or(message_id.as_str())
                        .to_string();
                    if message != message_id
                        || crate::proto::identifier(&message, "actor message").is_err()
                    {
                        return Err(self.activation_failure(
                            &current,
                            Error::rejected(
                                "the local actor receipt did not match the reserved message id",
                            ),
                        ));
                    }
                    self.mark_kickoff_delivered(&current.assignment_id, &message)?;
                    let mut receipt = if value.is_object() {
                        value
                    } else {
                        json!({"receipt": value})
                    };
                    receipt["alias"] = json!(&target_alias);
                    receipt["message"] = json!(message);
                    if let Some(adapter) = spawned_adapter {
                        receipt["spawned_adapter"] = json!(adapter);
                    }
                    if let Some(adapter) = resumed_adapter {
                        receipt["resumed_adapter"] = json!(adapter);
                    }
                    receipt
                }
                Err(error) => {
                    return Err(self.activation_failure(&current, error));
                }
            }
        };
        let mut value = current.to_json();
        value["worktree"] = json!(path);
        value["lane"] = json!(lane);
        value["actor"] = actor;
        Ok(value)
    }

    /// Claim recorded for this blocked row. Prefer the kickoff origin so
    /// a later ledger claim cannot resume a different generation.
    pub(super) fn resume_binding(&self, claimed: &Assignment) -> Result<(String, u64)> {
        let reserved = self.with_ledger(|ledger| {
            Ok(ledger
                .attempts
                .values()
                .find(|attempt| {
                    attempt.assignment_id.as_deref() == Some(claimed.assignment_id.as_str())
                        && !attempt.fenced
                })
                .and_then(|attempt| {
                    attempt
                        .kickoff_message
                        .clone()
                        .or_else(|| attempt.kickoff_reserved.clone())
                }))
        })?;
        if let Some(message) = reserved {
            let (_assignment, claim_id, generation) = self.origin_for_message(&message)?;
            return Ok((claim_id, generation));
        }
        let claim_id = claimed
            .claim_id
            .clone()
            .ok_or_else(|| Error::rejected("this blocked assignment has no claim to resume"))?;
        Ok((claim_id, claimed.generation))
    }

    pub(super) fn report_claimed(
        &mut self,
        assignment: &str,
        claim_id: &str,
        generation: u64,
        state: &str,
        text: Option<&str>,
        head: Option<&str>,
    ) -> Result<Assignment> {
        self.report_claimed_kind(
            assignment, claim_id, generation, state, text, head, None, None, None,
        )
    }

    #[allow(clippy::too_many_arguments)]
    pub(super) fn report_claimed_kind(
        &mut self,
        assignment: &str,
        claim_id: &str,
        generation: u64,
        state: &str,
        text: Option<&str>,
        head: Option<&str>,
        kind: Option<&str>,
        artifact: Option<&str>,
        custody: Option<&repo_free::Custody>,
    ) -> Result<Assignment> {
        if !prefixed_id(assignment, "hla_") || !prefixed_id(claim_id, "hlc_") {
            return Err(Error::rejected("report is missing its claim"));
        }
        let mut body = wire::report_body(
            &wire::ReportIdentity {
                organization_id: &self.org_id,
                claim_id,
                generation,
            },
            state,
            text,
            head,
        )?;
        if let Some(kind) = kind {
            body["work_kind"] = json!(kind);
        }
        if let Some(artifact) = artifact {
            body["deliverable"] = json!({"type": "artifact", "ref": artifact});
        }
        if kind.is_some()
            && serde_json::to_vec_pretty(&body)
                .map_err(|_| Error::rejected("invalid report"))?
                .len()
                > 8192
        {
            return Err(Error::invalid(
                "payload_too_large",
                "hosted report exceeds the body limit",
            ));
        }
        let path = format!("{}/{assignment}/report", self.base());
        match self.exchange("POST", &path, Some(&body)) {
            Ok(value) => {
                let reported = self
                    .parse_owned(&value)
                    .map_err(|_| assignment_unknown(&self.org_id, &path, Some(&body)))?;
                if reported.assignment_id != assignment
                    || reported.claim_id.as_deref() != Some(claim_id)
                    || reported.generation != generation
                    || reported.state != state
                    || text.is_some_and(|text| reported.text.as_deref() != Some(text))
                    || head.is_some_and(|head| reported.reported_head_sha.as_deref() != Some(head))
                    || kind.is_some_and(|kind| reported.unsupported_kind.as_deref() != Some(kind))
                    || artifact.is_some_and(|artifact| {
                        reported.deliverable.as_ref()
                            != Some(&json!({"type":"artifact","ref":artifact}))
                    })
                    || custody.is_some_and(|c| {
                        reported.issue_id != c.issue
                            || reported.action != "start"
                            || reported.target.as_deref() != Some(c.subject.as_str())
                            || reported.client_agent_id.as_deref()
                                != Some(session_client_agent_id(&c.profile).as_str())
                            || reported.profile_id.as_deref() != Some(c.profile.as_str())
                            || reported.session_key.as_deref() != Some(c.key.as_str())
                            || reported.reported_head_sha.is_some()
                    })
                {
                    return Err(assignment_unknown(&self.org_id, &path, Some(&body)));
                }
                self.with_ledger(|ledger| {
                    let mut matched = false;
                    for attempt in ledger.attempts.values_mut() {
                        if attempt.assignment_id.as_deref() != Some(reported.assignment_id.as_str())
                        {
                            continue;
                        }
                        if attempt.claim_id.as_deref() != Some(claim_id)
                            || attempt.generation != Some(generation)
                            || (kind.is_some() && (attempt.fenced || attempt_ended(&attempt.state)))
                        {
                            continue;
                        }
                        matched = true;
                        stamp(attempt, &reported);
                        if matches!(reported.state.as_str(), "failed" | "result" | "cancelled") {
                            attempt.kickoff_message = None;
                            attempt.kickoff_reserved = None;
                        }
                    }
                    if matches!(reported.state.as_str(), "failed" | "result" | "cancelled") {
                        for origin in ledger.origins.values_mut() {
                            if origin.assignment_id == assignment
                                && origin.claim_id == claim_id
                                && origin.generation == generation
                            {
                                origin.settled = true;
                            }
                        }
                    }
                    if kind.is_some() && !matched {
                        return Err(Error::rejected(
                            "claim custody changed while the report was in flight",
                        ));
                    }
                    Ok(())
                })
                .map_err(|error| {
                    assignment_custody_failed(
                        &self.org_id,
                        &format!("report ({state})"),
                        &reported,
                        &body,
                        error,
                    )
                })?;
                if kind.is_none() {
                    if let Some(refusal) = reported.confirmed_kind_refusal("report") {
                        return Err(refusal);
                    }
                }
                Ok(reported)
            }
            Err(error) if error.code() == Some("fenced") => {
                self.with_ledger(|ledger| {
                    let protected: Vec<String> = ledger
                        .origins
                        .iter()
                        .filter(|(_, origin)| {
                            origin.assignment_id == assignment
                                && origin.claim_id == claim_id
                                && origin.generation == generation
                        })
                        .map(|(id, _)| id.clone())
                        .collect();
                    for attempt in ledger.attempts.values_mut() {
                        if attempt.assignment_id.as_deref() != Some(assignment) {
                            continue;
                        }
                        let current = attempt
                            .kickoff_message
                            .clone()
                            .or_else(|| attempt.kickoff_reserved.clone());
                        if current
                            .as_ref()
                            .is_some_and(|id| protected.iter().any(|item| item == id))
                        {
                            attempt.fenced = true;
                            attempt.claim_id = None;
                            attempt.kickoff_message = None;
                            attempt.kickoff_reserved = None;
                        }
                    }
                    Ok(())
                })
                .map_err(|local| {
                    Error::unknown(format!(
                        "{error}; local fencing could not be recorded: {local}"
                    ))
                })?;
                Err(error)
            }
            Err(error) => Err(error),
        }
    }
}
