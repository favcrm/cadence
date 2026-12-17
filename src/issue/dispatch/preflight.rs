use std::path::{Path, PathBuf};
use std::time::Duration;

use serde_json::{json, Value};

use crate::error::{Error, Result};
use crate::issue::model::Front;
use crate::issue::parse::AcceptanceItem;
use crate::issue::{claim, parse, start, Pm};
use crate::task_acceptance::acceptance_listing;

use super::context::{content_digest, context_guard, ContextTarget, JobContext};
use super::early_kickoff::{
    early_kickoff, spec_locator, DispatchMode, EarlyDispatch, EarlyKickoff,
};
use super::job_spec::{canonical_issue_spec_digest, job_context};
use super::kickoff::{
    acceptance_warning, check_body, check_job_kickoff, job_prototype, plain_body,
    with_independent_acceptance,
};
use super::{
    capture_issue, check_seat, intake_legacy_acceptance, intake_legacy_suffix, intake_request,
    original_lane_base, ContextFacts, DispatchArgs, GatedIssue, SeatCheck,
};

/// `dispatch <ISSUE> --to <worker> --note <path> [--job --spec f]`.
///
/// `dispatch_pm`: `Some(alias)` when the daemon itself dispatches
/// (master_dispatch) — it writes the dispatch record directly, pm =
/// its own alias; `None` for the CLI, whose `dispatch_record` RPC
/// derives the pm from the caller's connection.
///
/// Native automatic callers preserve their origin through the self-RPC so
/// live authority is checked after blocking setup, at the final enqueue gate.
pub(super) struct Preflight {
    pub(super) project: crate::issue::project::Project,
    pub(super) dir: PathBuf,
    pub(super) front: Front,
    pub(super) intake_scope: Option<(String, String)>,
    pub(super) items: Vec<AcceptanceItem>,
    pub(super) acceptance: Value,
    pub(super) intake_plain: Option<String>,
    pub(super) acceptance_warning: Option<String>,
    pub(super) reply_to: String,
    pub(super) note: PathBuf,
    pub(super) show: Value,
    pub(super) provider: String,
    pub(super) endpoint_kind: String,
    pub(super) cwd_override: Option<String>,
    pub(super) body: Option<String>,
    /// CAD-1822: this plain dispatch's assigned project is opted in to task
    /// context delivery. Only then may a changed kickoff body supersede a
    /// reported duplicate; non-opted projects keep the legacy duplicate
    /// behavior.
    pub(super) context_active: bool,
    /// Stable actionable plain contract, excluding tracker bookkeeping.
    pub(super) context_contract_digest: Option<String>,
    /// CAD-1846: the lesson facts the pinned context carries for the plain
    /// kickoff. Present exactly when this dispatch's own plain context was
    /// prepared, so the legacy lesson sidecar is skipped instead of injected
    /// twice; a `--job` kickoff carries its selection in the task pin.
    pub(super) context_lessons: Option<ContextFacts>,
    /// CAD-1846: the issue's open native job whose default task was created
    /// but never accepted, verified against every material scope/spec input.
    /// `start` reuses this binding instead of minting another job; the store's
    /// own idempotency and one-open-job guard still decide.
    pub(super) reuse_job: Option<(Value, Value)>,
}

/// The repository this dispatch selects — `resolve_repo`'s own rule
/// (explicit `--repo`, then the cwd's declared repo, then the project's
/// only repo), answered without its refusal so the app guard can run
/// before any daemon call. `None` when the selection is ambiguous: the
/// dispatch refuses that itself, and no git source is claimed either.
fn selected_repo_root(
    project: &crate::issue::project::Project,
    flag: Option<&Path>,
    cwd: &Path,
) -> Option<PathBuf> {
    let candidates = start::declared_repos(project);
    if let Some(dir) = flag {
        return crate::worktree::main_root(dir)
            .ok()
            .filter(|root| candidates.contains(root));
    }
    if let Some((root, _)) = crate::issue::project::repo_identity(cwd) {
        if candidates.contains(&root) {
            return Some(root);
        }
    }
    if candidates.len() == 1 {
        return crate::worktree::main_root(&candidates[0]).ok();
    }
    None
}

pub(super) fn preflight(
    pm: &Pm,
    id: &str,
    args: &DispatchArgs,
    state_dir: &Path,
) -> Result<std::ops::ControlFlow<Value, Preflight>> {
    let GatedIssue {
        project,
        dir,
        front,
        items,
        source,
        request,
    } = capture_issue(pm, id)?.ok_or_else(|| {
        Error::rejected(format!(
            "Unknown issue '{id}' — `cadence issue ls` lists what exists"
        ))
    })?;
    // CAD-159: the CAD-238 section-scoped readback. No items warns;
    // it never refuses (PM decision, ADR-0002 §8.3).
    let acceptance_warning = items
        .is_empty()
        .then(|| acceptance_warning(&front.id, true));
    let acceptance = json!({
        "items": items.len(),
        "criteria": items.iter().map(AcceptanceItem::to_json).collect::<Vec<_>>(),
        "warning": acceptance_warning,
    });
    let reply_to = args
        .reply_to
        .clone()
        .or_else(|| std::env::var("CADENCE_ALIAS").ok())
        .filter(|a| !a.is_empty())
        .ok_or_else(|| {
            Error::rejected("Dispatch needs a return address — pass --reply-to <alias>")
        })?;
    // CAD-622: an app's own team agents never author changes to that
    // app's source. The ticket's planned paths are the earliest place a
    // change is named, and this runs before anything is created — the
    // worker and the PM asking for the work are both authors. The saved
    // team is read here (no store on this side); the run's role inputs
    // are applied by the daemon's plan and review seams. The repository
    // is the one this dispatch selects, resolved by `resolve_repo`'s own
    // rule below without its refusal, so the guard can run before any
    // daemon call.
    let app_paths = crate::issue::app_guard::apps_in_paths(front.paths.iter().map(String::as_str));
    let guard = crate::issue::app_guard::Ctx {
        pm_dir: &pm.dir,
        state_dir: Some(state_dir),
        store: None,
    };
    let selected_root = selected_repo_root(
        &project,
        args.repo.as_deref(),
        &std::env::current_dir().unwrap_or_else(|_| PathBuf::from(".")),
    );
    if let Some(why) = crate::issue::app_guard::refusals(
        guard,
        &app_paths,
        &[reply_to.as_str(), args.to.as_str()],
        &selected_root
            .map(|root| crate::issue::app_guard::selected_remotes(&project, &root))
            .unwrap_or_default(),
    )? {
        return Err(Error::rejected(why));
    }
    let note_arg = args.note.clone().unwrap_or_else(|| dir.join("issue.md"));
    let note = note_arg
        .canonicalize()
        .map_err(|_| Error::rejected(format!("Note {} is unreadable", note_arg.display())))?;
    std::fs::metadata(&note)
        .map_err(|_| Error::rejected(format!("Note {} is unreadable", note_arg.display())))?;
    // CAD-383: an issue someone else holds in doing/review refuses here,
    // before the daemon is asked anything. The requester is the PM
    // (`--reply-to`) and the worker; `issue start` re-checks under the
    // tracker lock and records a take-over.
    claim::check(
        &front,
        &[reply_to.as_str(), args.to.as_str()],
        args.take_over.as_deref(),
        "dispatch",
        || claim::since(&pm.dir, &project.key, &front, Duration::from_secs(2)),
    )?;

    // Pre-flight, before ANYTHING is created: the worker exists and is
    // not fenced. A caller that starts a lane itself (the board) runs
    // this same check before `issue start`, so a refusal leaves nothing.
    let SeatCheck {
        show,
        agent,
        cwd_override,
        provider,
        endpoint_kind,
    } = check_seat(&project, &args.to, args.force, state_dir)?;
    if args.job_spec.is_none() && endpoint_kind == "sandbox" {
        return Err(Error::rejected(format!(
            "Worker '{}' is a cloud sandbox agent — cloud execution is only available \
             through `dispatch --job` with the job's spec; nothing was created",
            args.to
        )));
    }
    if args.job_spec.is_some() {
        let member = agent["alias"].as_str() == Some(reply_to.as_str())
            || agent["params"]["upstream"].as_str() == Some(reply_to.as_str());
        if !member {
            return Err(Error::rejected(format!(
                "'{}' is not in '{reply_to}'s group — the job's tasks can \
                 only bind the PM or a member of its group",
                args.to
            )));
        }
    }

    // The body is fully determined before `issue start`:
    // `resolve_repo`, `resolve_base` and `resolve_lane` are the calls
    // start makes, so the lane checked here — the issue's open lane
    // when it has one (CAD-274), else a fresh one named from
    // `--name`/the title — is the lane start binds (CAD-388 R2-1). A
    // lane start would refuse (a `--name` for another slug, several
    // open lanes, another repo) refuses here, before anything is
    // created. Plain dispatch checks the template body; `--job` checks
    // the daemon's own kickoff (`check_job_kickoff`).
    let cwd = std::env::current_dir().unwrap_or_else(|_| PathBuf::from("."));
    let root = start::resolve_repo(&project, args.repo.as_deref(), &cwd)?;
    let cloud_job = endpoint_kind == "sandbox" && args.job_spec.is_some();
    let (wt_dir, branch) = if cloud_job {
        (
            root.clone(),
            start::resolve_cloud_branch(&front, args.name.as_deref())?.0,
        )
    } else {
        start::resolve_lane(&front, args.name.as_deref(), &root)?
    };
    // CAD-1846: an accepted kickoff is answered from the daemon's own rows
    // before any source capture, contract render, lane setup or job creation.
    // Only a fresh dispatch pays for sources, and only the native guards
    // decide whether it is admitted.
    let mode = if args.job_spec.is_some() {
        DispatchMode::Job
    } else {
        DispatchMode::Plain
    };
    let job_locator = args.job_spec.as_deref().map(spec_locator);
    let mut reuse_job: Option<(Value, Value)> = None;
    match early_kickoff(&EarlyDispatch {
        state_dir,
        front: &front,
        mode,
        worker: &args.to,
        reply_to: &reply_to,
        show: &show,
        repo_root: &root,
        lane: &wt_dir,
        branch: &branch,
        job_locator: job_locator.as_deref(),
    })? {
        EarlyKickoff::None => {}
        EarlyKickoff::Duplicate {
            row,
            job,
            task,
            kind,
        } => {
            // An accepted row must not fetch, or depend on integration
            // configuration remaining available. These are receipt facts,
            // not a new base selection; an unprovable fact stays null.
            let existing_base = if endpoint_kind == "sandbox" {
                task.as_ref()
                    .and_then(|task| task["base_sha"].as_str())
                    .map(str::to_string)
            } else {
                original_lane_base(&root, &wt_dir, &branch, &front.id)
                    .ok()
                    .flatten()
            };
            let mut out = json!({
                "issue": front.id,
                "worker": args.to,
                "reply_to": reply_to,
                "note": note,
                "worktree": wt_dir,
                "branch": branch,
                "base": {
                    "ref": Value::Null,
                    "sha": existing_base.as_deref().filter(|base| {
                        task.as_ref()
                            .is_none_or(|task| task["base_sha"].as_str() == Some(*base))
                    }),
                },
                "acceptance": acceptance,
                "claim": claim::json(&front, crate::issue::time::now_epoch()),
                "dispatched": false,
                "duplicate": true,
                "duplicate_kind": kind,
                "message": row["id"],
                "message_state": row["state"],
            });
            if let Some(job) = job {
                out["job"] = job["id"].clone();
            }
            if let Some(task) = task {
                out["task"] = task["id"].clone();
                out["task_revision"] = task["revision"].clone();
            }
            if items.is_empty() {
                out["acceptance"]["warning"] = json!(self::acceptance_warning(&front.id, false));
            }
            return Ok(std::ops::ControlFlow::Break(out));
        }
        EarlyKickoff::ReuseJob { job, task } => {
            reuse_job = Some((job, task));
        }
    }
    // Accepted duplicates are settled by their existing provenance above.
    // Fresh work binds the rendered text to this exact approved scope.
    let (_, scope_body) = parse::split_front(&source)?;
    let intake_scope = crate::issue::plan::gate_snapshot(&pm.dir, &front, scope_body)?
        .map(|revision| {
            Ok::<_, Error>((
                revision,
                crate::issue::plan::scope_digest(&front, scope_body)?,
            ))
        })
        .transpose()?;
    if let Some((job, task)) = &reuse_job {
        if intake_scope.is_none()
            && task["acceptance"].as_str() != acceptance_listing(&items).as_deref()
        {
            return Err(Error::rejected(
                "draft job acceptance differs from this request",
            ));
        }
        let spec = args
            .job_spec
            .as_deref()
            .ok_or_else(|| Error::internal("draft job has no spec"))?;
        let canonical = spec
            .canonicalize()
            .ok()
            .zip(dir.join("issue.md").canonicalize().ok())
            .is_some_and(|(spec, issue)| spec == issue);
        if !(canonical && intake_scope.is_some()) {
            let bytes = std::fs::read(spec)
                .map_err(|e| Error::rejected(format!("draft spec unavailable: {e}")))?;
            let digest = canonical_issue_spec_digest(pm, &front.id, spec, true)?
                .unwrap_or_else(|| content_digest(&bytes));
            if job["spec_sha256"].as_str() != Some(digest.as_str()) {
                return Err(Error::rejected(
                    "draft job spec changed; reopen or restore the pinned spec",
                ));
            }
        }
    }
    let branch = branch.as_str();
    let intake_plain = if args.job_spec.is_none() {
        intake_scope
            .as_ref()
            .map(|(revision, digest)| intake_legacy_suffix(&source, revision, digest))
            .transpose()?
    } else {
        None
    };
    let base_sha = if cloud_job && reuse_job.is_some() {
        reuse_job
            .as_ref()
            .and_then(|(job, _)| job["base_ref"].as_str())
            .ok_or_else(|| Error::rejected("verified cloud draft has no base"))?
            .to_string()
    } else {
        start::resolve_base(
            &root,
            args.base.as_deref(),
            start::configured_integration(&project, &root)?,
        )?
        .sha
    };
    // CAD-1822/CAD-1846: both entry points run the same mandatory pipeline.
    // The task contract and the project's required sources are validated
    // before `issue start`, so a refusal leaves no lane, branch, job or
    // queued message behind. The guard pins first, so its factory — the only
    // place a contract, spec or body is captured — never runs on opt-out.
    let mut context_active = false;
    let mut context_contract_digest = None;
    let mut context_lessons: Option<ContextFacts> = None;
    let body = if args.job_spec.is_none() {
        let summary = args.summary.as_deref().unwrap_or(&front.title);
        let prepared = context_guard(
            pm,
            &project,
            &front,
            ContextTarget {
                team_role: agent["team_role"].as_str(),
                provider: &provider,
                endpoint_kind: &endpoint_kind,
            },
            args.no_lessons,
            || {
                let body = plain_body(
                    &front,
                    summary,
                    &note,
                    &wt_dir,
                    branch,
                    &base_sha,
                    &reply_to,
                    &items,
                    &provider,
                    &endpoint_kind,
                )?;
                let contract = crate::context_pack::TaskContract::new(
                    &front.id,
                    &front.title,
                    source.as_bytes(),
                    &items,
                    if intake_scope.is_some() {
                        intake_request(&request, &source)?
                    } else {
                        request.clone()
                    },
                );
                Ok((contract, std::borrow::Cow::Owned(body)))
            },
        )?;
        match prepared {
            Some(prepared) => {
                context_active = true;
                context_contract_digest = Some(prepared.manifest.task.semantic_digest());
                context_lessons = Some(ContextFacts::from_manifest(&prepared.manifest));
                Some(prepared.body.into_owned())
            }
            None => {
                let mut body = plain_body(
                    &front,
                    summary,
                    &note,
                    &wt_dir,
                    branch,
                    &base_sha,
                    &reply_to,
                    &items,
                    &provider,
                    &endpoint_kind,
                )?;
                if let Some(scope) = &intake_plain {
                    body.push(' ');
                    body.push_str(scope);
                    check_body(&body, &provider)?;
                }
                Some(body)
            }
        }
    } else {
        if let Some(spec) = &args.job_spec {
            // Sandboxes record the repository root, not a host worktree.
            let wt_name = if endpoint_kind == "sandbox" {
                root.to_string_lossy().into_owned()
            } else {
                wt_dir
                    .file_name()
                    .map(|n| n.to_string_lossy().into_owned())
                    .unwrap_or_default()
            };
            let (prototype_job, mut prototype_task) =
                job_prototype(&front.id, &items, spec, &wt_name, branch, &base_sha);
            if intake_scope.is_some() {
                prototype_task.acceptance = reuse_job
                    .as_ref()
                    .and_then(|(_, task)| task["acceptance"].as_str().map(str::to_string));
            }
            let placeholder = "0".repeat(32);
            let prepared = job_context(
                pm,
                &GatedIssue {
                    project: project.clone(),
                    dir: dir.clone(),
                    front: front.clone(),
                    items: items.clone(),
                    source: source.clone(),
                    request: request.clone(),
                },
                JobContext {
                    job: &prototype_job,
                    task: &prototype_task,
                    revision: 1,
                    message: &placeholder,
                    target: ContextTarget {
                        team_role: agent["team_role"].as_str(),
                        provider: &provider,
                        endpoint_kind: &endpoint_kind,
                    },
                    // Preview only: `issue start` has not created this lane
                    // yet, so there is no admission proof to make.
                    admission_scope: None,
                },
                args.no_lessons,
                intake_scope.as_ref().map(|_| items.as_slice()),
                None,
            )?;
            if prepared.is_some() {
                // The daemon re-selects and pins the same mandatory contract
                // for the real task and message; the combined cap was checked
                // here against exact-length placeholders.
                context_active = true;
            } else {
                if intake_scope.is_some() {
                    let mut task = prototype_task;
                    task.acceptance = Some(with_independent_acceptance(
                        intake_legacy_acceptance(&source)?,
                        task.acceptance.as_deref(),
                    )?);
                    crate::store::job_kickoff(
                        &prototype_job,
                        &task,
                        1,
                        &placeholder,
                        &provider,
                        &endpoint_kind,
                        false,
                    )?;
                } else {
                    check_job_kickoff(
                        &front.id, &items, spec, &wt_name, branch, &base_sha, &agent,
                    )?;
                }
            }
        }
        None
    };

    // `issue start` — idempotent; --owner <worker>, and for --job the
    // PM is the return address and the worker the assignee.
    Ok(std::ops::ControlFlow::Continue(Preflight {
        project,
        dir,
        front,
        intake_scope,
        items,
        intake_plain,
        acceptance,
        acceptance_warning,
        reply_to,
        note,
        show,
        provider,
        endpoint_kind,
        cwd_override,
        body,
        context_active,
        context_contract_digest,
        context_lessons,
        reuse_job,
    }))
}
