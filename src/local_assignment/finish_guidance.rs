use super::*;

#[cfg(test)]
thread_local! {
    static BEFORE_FINAL_LOCK: std::cell::RefCell<Option<Box<dyn FnOnce()>>> =
        const { std::cell::RefCell::new(None) };
}

/// Why a hosted lane was not released when no release was attempted: the
/// observation is guidance only and never authorizes cleanup.
pub fn refusal<H: CoordHttp>(
    coordinator: &Coordinator<H>,
    issue: Option<&str>,
    selected: Option<&Path>,
) -> Error {
    let observation = issue.and_then(|id| observe(coordinator, id, selected).ok().flatten());
    let detail = match observation {
        Some(LaneState::Dirty) => "the lane has uncommitted work",
        Some(LaneState::CleanMerged) => "the lane was observed clean and its work has evidence of being merged",
        Some(LaneState::CleanUnverified) => {
            "the lane was observed clean but its merge state cannot be confirmed; it may contain work"
        }
        None => "the lane state cannot be confirmed",
    };
    Error::rejected(format!(
        "Hosted issue finish did not release the lane; {detail}. Nothing was removed. \
         Release needs this machine's recorded lane for the issue, a finished assignment, \
         a clean idle worktree and a merged branch (pushing alone does not release it). If \
         the lane cannot be bound, verify yourself that it is merged, that nothing is using \
         it and that you do not need its ignored files (removal deletes them), then run \
         `git worktree remove <path>` and `git branch -d <branch>` from the repository; a \
         squash-merged branch needs `-D`, only after you have verified the merge"
    ))
}

/// How hosted release asks GitHub for merged PRs: `(owner/repo, head branch)`
/// to the `gh pr list --json number,headRefOid,baseRefName,mergedAt` array, or
/// `None` when it could not ask. Tests pass a fake through [`release_with`].
pub type PrLookup<'a> = &'a dyn Fn(&str, &str) -> Option<Value>;

/// `issue finish <ID>` on a hosted org (CAD-2178): release this machine's
/// lane for the issue through the native finish guard, with no `--force`.
/// The lane is bound from the coordinator ledger exactly as [`refusal`]
/// observes it, and the assignment must have ended — a running or blocked
/// assignment is a turn inside the lane.
pub fn release<H: CoordHttp>(
    coordinator: &Coordinator<H>,
    issue: &str,
    selected: Option<&Path>,
    state_dir: &Path,
) -> Result<Value> {
    release_with(
        coordinator,
        issue,
        selected,
        state_dir,
        &crate::issue::finish::gh_merged_prs,
    )
}

/// [`release`] with the merged-PR lookup supplied (the test seam).
pub fn release_with<H: CoordHttp>(
    coordinator: &Coordinator<H>,
    issue: &str,
    selected: Option<&Path>,
    state_dir: &Path,
    prs: PrLookup<'_>,
) -> Result<Value> {
    release_bound(coordinator, issue, selected, None, state_dir, prs)
}

/// Release only the lane bound to this exact confirmed cancellation.
pub fn release_cancelled<H: CoordHttp>(
    coordinator: &Coordinator<H>,
    assignment: &str,
    state_dir: &Path,
) -> Result<Value> {
    let lock = remote_cli::assignment_coordination_lock(
        &coordinator.ledger,
        remote_cli::AssignmentCoordinationLock::Ledger,
        Instant::now() + Duration::from_secs(5),
    )?;
    let ledger = Ledger::load(&coordinator.ledger, &coordinator.org_id)?;
    let mut matches = ledger
        .attempts
        .values()
        .filter(|attempt| attempt.assignment_id.as_deref() == Some(assignment));
    let Some(attempt) = matches.next() else {
        return Err(Error::rejected(
            "the cancelled assignment has no local lane record",
        ));
    };
    if matches.next().is_some()
        || attempt.state != "cancelled"
        || !attempt.fenced
        || attempt.reassign_operation_id.is_some()
        || attempt.reassign_fingerprint.is_some()
        || attempt.reassign_expected_generation.is_some()
    {
        return Err(Error::rejected(
            "the assignment is not uniquely recorded as cancelled",
        ));
    }
    let issue = attempt.issue_id.clone();
    drop(lock);
    release_bound(
        coordinator,
        &issue,
        None,
        Some(assignment),
        state_dir,
        &crate::issue::finish::gh_merged_prs,
    )
}

fn release_bound<H: CoordHttp>(
    coordinator: &Coordinator<H>,
    issue: &str,
    selected: Option<&Path>,
    assignment: Option<&str>,
    state_dir: &Path,
    prs: PrLookup<'_>,
) -> Result<Value> {
    let Some(lane) = bound_lane(coordinator, issue, selected, assignment)
        .ok()
        .flatten()
    else {
        if assignment.is_some() {
            return Err(Error::rejected(
                "the cancelled assignment does not have a uniquely bound local lane; nothing was removed",
            ));
        }
        return Err(refusal(coordinator, Some(issue), selected));
    };
    if !lane.ended {
        let assignment_id = lane.unfinished.as_deref().unwrap_or("<assignment>");
        if lane.unfinished_external {
            return Err(Error::rejected(format!(
                "Hosted issue finish did not release the lane for {issue}; its session \
                 assignment has not ended. From the owning session, report completion with \
                 `cadence --org <workspace> agent report {assignment_id} --state result \
                 --head <sha> --text \"...\"` (or `--state failed`), then re-run `issue \
                 finish`. If the session is gone, `cadence --org <workspace> agent reassign \
                 {assignment_id} --cancel` only fences the board claim and cannot \
                 auto-release an external session lane; inspect the worktree yourself and \
                 remove it with `git worktree remove <path>` and `git branch -d <branch>` \
                 (`-D` for a squash-merged branch, after verifying the merge). Nothing was \
                 removed"
            )));
        }
        return Err(Error::rejected(format!(
            "Hosted issue finish did not release the lane for {issue}; its assignment has not \
             ended. If the actor is gone, cancel it with \
             `cadence --org <workspace> agent reassign {assignment_id} --cancel --release-lane`; \
             cancellation does not stop the actor. Nothing was removed"
        )));
    }
    if lane
        .guarded
        .as_ref()
        .is_some_and(|guard| !guard.handoff_proven)
    {
        return Err(Error::rejected(format!(
            "Hosted issue finish did not release the lane for {issue}; this client cannot prove \
             that the cancelled assignment never handed control to an actor. Cancellation only \
             fences the board claim, so an actor, an external session or an older client may \
             still be using the lane. Nothing was removed. Inspect the actor and the worktree \
             yourself; only then remove it with `git worktree remove <path>` and \
             `git branch -d <branch>` (`-D` for a squash-merged branch, after verifying the merge)"
        )));
    }
    let _assignment_locks = lane
        .assignments
        .iter()
        .map(|id| coordinator.assignment_lock(id))
        .collect::<Result<Vec<_>>>()?;
    let lock_and_validate = || {
        #[cfg(test)]
        BEFORE_FINAL_LOCK.with(|hook| {
            if let Some(hook) = hook.borrow_mut().take() {
                hook();
            }
        });
        let lock = remote_cli::assignment_coordination_lock(
            &coordinator.ledger,
            remote_cli::AssignmentCoordinationLock::Ledger,
            Instant::now() + Duration::from_secs(5),
        )?;
        let ledger = Ledger::load(&coordinator.ledger, &coordinator.org_id)?;
        if bound_lane_from_ledger(&ledger, issue, selected, assignment)?.as_ref() != Some(&lane) {
            return Err(Error::rejected(
                "the hosted lane binding changed before release; nothing was removed",
            ));
        }
        Ok(lock)
    };
    let mut result = crate::issue::finish::release_hosted_lane(
        issue,
        &lane.root,
        &lane.path,
        &lane.branch,
        state_dir,
        prs,
        &lock_and_validate,
    )?;
    if let Some(guard) = lane.guarded.as_ref() {
        if let Err(error) = clear_released_guard(coordinator, issue, &lane.path, guard) {
            let previous = result["warning"].as_str().unwrap_or("");
            let separator = if previous.is_empty() { "" } else { "; " };
            result["warning"] = json!(format!(
                "{previous}{separator}the lane was removed, but its local compatibility guard \
                 could not be cleared: {error}; inspect it, then run \
                 `cadence --org <workspace> agent reconcile-release {}`",
                guard.assignment
            ));
        }
    }
    Ok(result)
}

/// Clear only a compatibility guard for an already absent, unregistered lane.
/// This does not remove a branch or establish that the work was merged.
pub fn reconcile_absent_guard<H: CoordHttp>(
    coordinator: &Coordinator<H>,
    assignment: &str,
) -> Result<Value> {
    coordinator.with_ledger(|ledger| {
        let keys: Vec<String> = ledger
            .attempts
            .iter()
            .filter(|(_, attempt)| attempt.assignment_id.as_deref() == Some(assignment))
            .map(|(key, _)| key.clone())
            .collect();
        let [key] = keys.as_slice() else {
            return Err(Error::rejected(if keys.is_empty() {
                "the assignment has no local lane record"
            } else {
                "the assignment does not have one confirmed terminal lane guard"
            }));
        };
        let proved = {
            let attempt = ledger
                .attempts
                .get(key)
                .ok_or_else(|| Error::rejected("the assignment record disappeared"))?;
            if !attempt.retired_lane_guard
                || !attempt_ended(&attempt.state)
                || attempt.reassign_operation_id.is_some()
                || attempt.reassign_fingerprint.is_some()
                || attempt.reassign_expected_generation.is_some()
            {
                return Err(Error::rejected(
                    "the assignment does not have one confirmed terminal lane guard",
                ));
            }
            let (Some(_), Some(lane_claim), Some(lane_generation)) = (
                attempt.lane.as_deref(),
                attempt.lane_claim.as_deref(),
                attempt.lane_generation,
            ) else {
                return Err(Error::rejected("the recorded lane binding is incomplete"));
            };
            let current_binding = attempt.claim_id.as_deref() == Some(lane_claim)
                && attempt.generation == Some(lane_generation);
            let cancelled_binding = attempt.state == "cancelled"
                && attempt.fenced
                && attempt.claim_id.is_none()
                && lane_generation.checked_add(1) == attempt.generation;
            if !(current_binding || cancelled_binding) {
                return Err(Error::rejected("the recorded lane binding is inconsistent"));
            }
            no_actor_handoff(attempt, &ledger.origins)
        };
        if !proved {
            return Err(Error::rejected(
                "this client cannot prove that the cancelled assignment never handed control to \
                 an actor; cancellation only fences the board claim. The guard is kept. Inspect \
                 the actor and the worktree yourself; only then remove the lane with \
                 `git worktree remove <path>` and `git branch -d <branch>` (`-D` for a \
                 squash-merged branch, after verifying the merge)",
            ));
        }
        let attempt = ledger
            .attempts
            .get_mut(key)
            .ok_or_else(|| Error::rejected("the assignment record disappeared"))?;
        let lane = attempt
            .lane
            .clone()
            .ok_or_else(|| Error::rejected("the recorded lane binding is incomplete"))?;
        let (root, path) = match attempt.worktree.as_deref() {
            Some(worktree) => {
                let path = Path::new(worktree).to_path_buf();
                let Some(repo) = path.parent().and_then(Path::parent).and_then(Path::parent) else {
                    return Err(Error::rejected("the recorded lane path has no repository root"));
                };
                if layout::worktree_dir(repo, &lane) != path {
                    return Err(Error::rejected(
                        "the recorded lane is outside the expected layout",
                    ));
                }
                (worktree::main_root(repo)?, path)
            }
            None => {
                // A reservation interrupted before its path was recorded still
                // names exactly one expected checkout; prove that one absent.
                // Only the root recorded *with* the reservation is safe here.
                let Some(repo) = attempt.lane_repo.clone() else {
                    return Err(Error::rejected(
                        "the reservation records no repository, so the partial lane cannot be \
                         identified; inspect it by hand",
                    ));
                };
                let root = worktree::main_root(Path::new(&repo))?;
                (root.clone(), layout::worktree_dir(&root, &lane))
            }
        };
        let expected = layout::worktree_dir(&root, &lane);
        let recorded = path.to_string_lossy().into_owned();
        let listing = crate::issue::finish::git(&root, &["worktree", "list", "--porcelain", "-z"])?;
        if listing
            .split('\0')
            .filter_map(|entry| entry.strip_prefix("worktree "))
            .any(|entry| {
                let registered = Path::new(entry);
                crate::issue::finish::same_path(registered, &path)
                    || crate::issue::finish::same_path(registered, &expected)
            })
            || recorded_lane_present(&recorded)
        {
            return Err(Error::rejected("the lane is still present or registered"));
        }
        let issue = attempt.issue_id.clone();
        attempt.worktree = None;
        attempt.lane = None;
        attempt.lane_claim = None;
        attempt.lane_generation = None;
        attempt.retired_lane_guard = false;
        Ok(json!({
            "assignment_id": assignment,
            "issue": issue,
            "worktree": recorded,
            "guard_reconciled": true,
            "removed_worktree": false,
            "deleted_branch": false,
            "merge_evidence_verified": false,
            "warning": "The worktree was already absent; no deletion or merge verification was performed."
        }))
    })
}

fn clear_released_guard<H: CoordHttp>(
    coordinator: &Coordinator<H>,
    issue: &str,
    path: &Path,
    guard: &GuardedLane,
) -> Result<()> {
    coordinator.with_ledger(|ledger| {
        let mut matches = ledger.attempts.values_mut().filter(|attempt| {
            attempt.assignment_id.as_deref() == Some(guard.assignment.as_str())
                && attempt.issue_id == issue
        });
        let Some(attempt) = matches.next() else {
            return Err(Error::rejected("the recorded assignment disappeared"));
        };
        if matches.next().is_some()
            || !attempt.retired_lane_guard
            || !attempt.fenced
            || attempt.generation != Some(guard.generation)
            || attempt.state != guard.state
            || attempt.claim_id != guard.claim
            || attempt.lane_claim.as_deref() != Some(guard.lane_claim.as_str())
            || attempt.lane_generation != Some(guard.lane_generation)
            || attempt.lane.as_deref() != Some(guard.lane.as_str())
            || attempt.worktree.as_deref().map(Path::new) != Some(path)
            || attempt.reassign_operation_id.is_some()
            || attempt.reassign_fingerprint.is_some()
            || attempt.reassign_expected_generation.is_some()
        {
            return Err(Error::rejected("the recorded lane binding changed"));
        }
        if !matches!(fs::symlink_metadata(path), Err(error) if error.kind() == std::io::ErrorKind::NotFound) {
            return Err(Error::rejected("the released path exists or cannot be inspected"));
        }
        attempt.worktree = None;
        attempt.lane = None;
        attempt.lane_claim = None;
        attempt.lane_generation = None;
        attempt.retired_lane_guard = false;
        Ok(())
    })
}

#[derive(PartialEq, Eq)]
struct BoundLane {
    root: PathBuf,
    path: PathBuf,
    branch: String,
    ended: bool,
    unfinished: Option<String>,
    unfinished_external: bool,
    assignments: Vec<String>,
    guarded: Option<GuardedLane>,
}

#[derive(PartialEq, Eq)]
struct GuardedLane {
    assignment: String,
    generation: u64,
    state: String,
    claim: Option<String>,
    lane_claim: String,
    lane_generation: u64,
    lane: String,
    /// The claim was provably never handed to an actor by this ledger's own
    /// protocol; anything else must not authorize deletion.
    handoff_proven: bool,
}

enum LaneState {
    Dirty,
    CleanMerged,
    CleanUnverified,
}

fn bound_lane<H: CoordHttp>(
    coordinator: &Coordinator<H>,
    issue: &str,
    selected: Option<&Path>,
    assignment: Option<&str>,
) -> Result<Option<BoundLane>> {
    let lock = remote_cli::assignment_coordination_lock(
        &coordinator.ledger,
        remote_cli::AssignmentCoordinationLock::Ledger,
        Instant::now() + Duration::from_secs(5),
    )?;
    let ledger = Ledger::load(&coordinator.ledger, &coordinator.org_id)?;
    drop(lock);
    bound_lane_from_ledger(&ledger, issue, selected, assignment)
}

fn bound_lane_from_ledger(
    ledger: &Ledger,
    issue: &str,
    selected: Option<&Path>,
    assignment: Option<&str>,
) -> Result<Option<BoundLane>> {
    let requested = if let Some(id) = assignment {
        let Some(attempt) = ledger.attempts.values().find(|attempt| {
            attempt.issue_id == issue && attempt.assignment_id.as_deref() == Some(id)
        }) else {
            return Ok(None);
        };
        let Some(path) = attempt.worktree.as_deref() else {
            return Ok(None);
        };
        let path = Path::new(path);
        if selected.is_some_and(|selected| !crate::issue::finish::same_path(path, selected)) {
            return Ok(None);
        }
        Some(path)
    } else {
        selected
    };
    let mut lane = None;
    let mut ended = true;
    let mut unfinished = None;
    let mut unfinished_external = false;
    let mut guarded = None;
    let mut matched_assignment = assignment.is_none();
    let mut assignments = Vec::new();
    for attempt in ledger.attempts.values().filter(|a| a.issue_id == issue) {
        if attempt.worktree.is_none() && attempt.claim_id.is_none() {
            if attempt.retired_lane_guard && attempt.lane.is_some() {
                return Ok(None);
            }
            continue;
        }
        if let Some(requested) = requested {
            let Some(path) = attempt.worktree.as_deref() else {
                return Ok(None);
            };
            if !crate::issue::finish::same_path(Path::new(path), requested) {
                continue;
            }
        }
        let Some(id) = attempt.assignment_id.as_ref() else {
            return Ok(None);
        };
        if !assignments.contains(id) {
            assignments.push(id.clone());
        }
        // A confirmed cancellation advances the generation and clears the
        // active claim. Only its retained immediately preceding lane binding
        // is usable for cleanup; it never becomes execution authority.
        let row_ended = matches!(attempt.state.as_str(), "result" | "failed" | "cancelled");
        let current_binding = attempt.claim_id.is_some()
            && attempt.lane_claim == attempt.claim_id
            && attempt.generation.is_some()
            && attempt.lane_generation == attempt.generation;
        let cancelled_binding = attempt.state == "cancelled"
            && attempt.retired_lane_guard
            && attempt.fenced
            && attempt.claim_id.is_none()
            && attempt.lane_claim.is_some()
            && attempt.generation.is_some()
            && attempt
                .lane_generation
                .and_then(|generation| generation.checked_add(1))
                == attempt.generation;
        if (attempt.fenced && !row_ended)
            || (row_ended
                && (attempt.reassign_operation_id.is_some()
                    || attempt.reassign_fingerprint.is_some()
                    || attempt.reassign_expected_generation.is_some()))
            || !(current_binding || cancelled_binding)
        {
            return Ok(None);
        }
        let Some(candidate) = attempt.worktree.as_ref().zip(attempt.lane.as_ref()) else {
            return Ok(None);
        };
        if lane.is_some_and(|previous| previous != candidate) {
            return Ok(None);
        }
        if attempt.retired_lane_guard {
            let (Some(id), Some(generation), Some(lane_claim), Some(lane_generation)) = (
                attempt.assignment_id.as_ref(),
                attempt.generation,
                attempt.lane_claim.as_ref(),
                attempt.lane_generation,
            ) else {
                return Ok(None);
            };
            if guarded.is_some() {
                return Ok(None);
            }
            guarded = Some(GuardedLane {
                assignment: id.clone(),
                generation,
                state: attempt.state.clone(),
                claim: attempt.claim_id.clone(),
                lane_claim: lane_claim.clone(),
                lane_generation,
                lane: candidate.1.clone(),
                handoff_proven: no_actor_handoff(attempt, &ledger.origins),
            });
        }
        if assignment.is_some_and(|id| attempt.assignment_id.as_deref() == Some(id)) {
            if matched_assignment || attempt.state != "cancelled" || !attempt.fenced {
                return Ok(None);
            }
            matched_assignment = true;
        }
        if !row_ended {
            let Some(id) = attempt.assignment_id.as_ref() else {
                return Ok(None);
            };
            if unfinished.as_ref().is_some_and(|previous| previous != id) {
                return Ok(None);
            }
            unfinished = Some(id.clone());
            unfinished_external |= attempt.handoff.as_ref().is_some_and(|h| h.external)
                || attempt.session_profile.is_some();
        }
        lane = Some(candidate);
        ended &= matches!(attempt.state.as_str(), "result" | "failed" | "cancelled");
    }
    if !matched_assignment {
        return Ok(None);
    }
    let Some((path, lane)) = lane else {
        return Ok(None);
    };
    assignments.sort_unstable();
    let path = Path::new(path);
    if selected.is_some_and(|requested| !crate::issue::finish::same_path(path, requested)) {
        return Ok(None);
    }
    let root = worktree::main_root(path)?;
    if layout::worktree_dir(&root, lane) != path {
        return Ok(None);
    }
    let branch = layout::branch(lane);
    worktree::validate_registered_branch(&root, path, &branch)?;
    Ok(Some(BoundLane {
        root,
        path: path.to_path_buf(),
        branch,
        ended,
        unfinished,
        unfinished_external,
        assignments,
        guarded,
    }))
}

fn observe<H: CoordHttp>(
    coordinator: &Coordinator<H>,
    issue: &str,
    selected: Option<&Path>,
) -> Result<Option<LaneState>> {
    let Some(BoundLane {
        root, path, branch, ..
    }) = bound_lane(coordinator, issue, selected, None)?
    else {
        return Ok(None);
    };
    let path = path.as_path();
    use crate::issue::finish::{git, merge_rule};
    if !git(
        path,
        &["status", "--porcelain=v1", "--untracked-files=normal"],
    )?
    .is_empty()
    {
        return Ok(Some(LaneState::Dirty));
    }
    let tip = git(path, &["rev-parse", "--verify", "HEAD^{commit}"])?;
    let into = match git(
        &root,
        &["symbolic-ref", "--short", "refs/remotes/origin/HEAD"],
    ) {
        Ok(into) => into,
        Err(_) => return Ok(Some(LaneState::CleanUnverified)),
    };
    git(
        &root,
        &["rev-parse", "--verify", &format!("{into}^{{commit}}")],
    )?;
    let evidence = merge_rule(&root, &branch, &tip, &into);
    Ok(Some(if evidence.is_some() {
        LaneState::CleanMerged
    } else {
        LaneState::CleanUnverified
    }))
}

#[cfg(test)]
#[path = "finish_guidance/tests.rs"]
mod tests;
