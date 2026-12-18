//! Worktree lane setup, ref recording, slot env, and start finalization
//! helpers for `issue start`.

#![forbid(unsafe_code)]
#![cfg_attr(not(test), deny(clippy::wildcard_imports, clippy::unwrap_used))]

use std::io::Write;
use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
use std::path::{Path, PathBuf};

use serde_json::{json, Value};

use super::{
    with_lane_refs, InitialBaseContext, LockedLaneState, PreClaimContext, StartActors,
    StartOutputParams, StartRequest,
};
use crate::client;
use crate::error::{Error, Result};
use crate::issue::model::Front;
use crate::issue::{claim, git, parse, write};
use crate::worktree;

pub(super) struct WorktreeOutcome {
    pub(super) cargo_target: Option<PathBuf>,
    pub(super) created: bool,
}

fn build_checkout_record(root: &Path, state: &LockedLaneState) -> worktree::lifecycle::Checkout {
    let mut record = worktree::lifecycle::new_record(worktree::lifecycle::CheckoutSpec {
        repo: root,
        purpose: "development",
        tool: "cadence issue start",
        owner: &state.checkout_owner,
        path: &state.wt_dir,
        branch: Some(&state.branch),
        pinned_sha: &state.pinned_base,
        issue: Some(&state.front_id),
    });
    record.base_sha = Some(state.pinned_base.clone());
    record
}

fn fail_setup(root: &Path, wt_dir: &Path, err: Error) -> Error {
    let _ = worktree::lifecycle::transition(root, wt_dir, "setup-failed", Some(&err.to_string()));
    err
}

pub(super) fn setup_worktree_lane(
    init: &InitialBaseContext<'_>,
    state: &LockedLaneState,
) -> Result<WorktreeOutcome> {
    let root = &init.root;
    // Unlocked: worktree creation and setup (cargo target, hooks). The
    // lifecycle ledger records the intent first, so a crash here leaves
    // an inventoried `preparing` checkout that a re-run reuses.
    crate::issue::lockseam::outside_lock("start-worktree");
    // Clear registrations whose dirs are gone — a deleted worktree
    // must not block its own re-creation.
    let _ = git(root, &["worktree", "prune"]);
    let mut created = false;
    let cargo_target: Option<PathBuf>;
    if state.reuse {
        let reattached = !state.dir_exists;
        if reattached {
            // Refs still accurate — record the interrupted recovery before
            // re-attaching the surviving branch.
            worktree::ensure_cadence_ignored(root)?;
            worktree::lifecycle::begin(root, build_checkout_record(root, state))?;
            worktree::add(root, &state.wt_dir, None, &state.branch)
                .map_err(|e| fail_setup(root, &state.wt_dir, e))?;
        } else {
            worktree::validate_registered_branch(root, &state.wt_dir, &state.branch)?;
        }
        cargo_target = worktree::setup_development(&state.wt_dir, root, init.shared_deps)
            .map_err(|e| fail_setup(root, &state.wt_dir, e))?;
        // Reused lanes re-heal shared cargo setup and the per-worktree hook.
        worktree::lifecycle::activate(root, build_checkout_record(root, state))
            .map_err(|e| fail_setup(root, &state.wt_dir, e))?;
    } else {
        // Persist intent first: if the process stops during setup, inventory
        // reports an interrupted checkout instead of inferring ownership from
        // its directory name.
        worktree::ensure_cadence_ignored(root)?;
        worktree::lifecycle::begin(root, build_checkout_record(root, state))?;
        worktree::add(root, &state.wt_dir, Some(&state.branch), &init.base_sha)
            .map_err(|e| fail_setup(root, &state.wt_dir, e))?;
        // Existing build-target and pre-push setup must succeed before the
        // checkout becomes active in the tracker.
        cargo_target = worktree::setup_development(&state.wt_dir, root, init.shared_deps)
            .map_err(|e| fail_setup(root, &state.wt_dir, e))?;
        worktree::lifecycle::activate(root, build_checkout_record(root, state))
            .map_err(|e| fail_setup(root, &state.wt_dir, e))?;
        created = true;
    }
    Ok(WorktreeOutcome {
        cargo_target,
        created,
    })
}

pub(super) fn rollback_failed_claim(
    req: &StartRequest<'_>,
    actors: &StartActors,
    dir: &Path,
    state: &LockedLaneState,
) -> Result<()> {
    // A refused new lane leaves the issue as it was: give the
    // claim back (only if it is still the one lock 1 recorded).
    if let (Some((status, owner, prev_claim)), Some(at)) = (&state.pre_claim, &state.claim_at) {
        let _lock = req.pm.lock()?;
        let (mut cur, cur_body) = write::load_front(dir)?;
        if cur
            .claim
            .as_ref()
            .is_some_and(|c| c.by == actors.requester && &c.at == at)
        {
            cur.status = status.clone();
            cur.owner = owner.clone();
            cur.claim = prev_claim.clone();
            let undone = write::save_front(dir, &cur, &cur_body).and_then(|_| {
                write::commit_who(
                    req.pm,
                    &[dir.join("issue.md")],
                    &format!(
                        "{}: start {} (claim released: setup failed)",
                        cur.id, state.branch
                    ),
                    &[cur.id.as_str()],
                    req.actor,
                    Some(&actors.requester),
                )
            });
            if undone.is_err() {
                let _ = write::save_front(dir, &state.front, &cur_body);
            }
        }
    }
    Ok(())
}

pub(super) fn verify_and_record_lane_refs(
    req: &StartRequest<'_>,
    actors: &StartActors,
    pre: &PreClaimContext,
    init: &InitialBaseContext<'_>,
    state: &LockedLaneState,
    outcome: &WorktreeOutcome,
) -> Result<(Front, String)> {
    // Lock 2 (short): re-load the issue and prove the claim is still
    // ours before recording the lane. The refs are merged onto the fresh
    // front, so an unrelated edit made meanwhile (a comment, a priority
    // change) is kept, never overwritten and never a reason to refuse.
    let lock = req.pm.lock()?;
    let (cur, cur_body) = write::load_front(&pre.dir)?;
    let claim_lost = |why: String| {
        Error::rejected(format!(
            "{}: {why} while the lane was being set up — refs for {} were not \
             recorded. The worktree {} and its lifecycle record are left in place; \
             re-run `cadence issue start {}` to reuse the lane once the claim is yours",
            cur.id,
            state.branch,
            state.wt_dir.display(),
            cur.id
        ))
    };
    if outcome.created || state.claim_at.is_some() {
        // A new lane: the claim lock 1 recorded must still be ours.
        let ours = cur
            .claim
            .as_ref()
            .is_some_and(|c| c.by == actors.requester && Some(&c.at) == state.claim_at.as_ref());
        if !ours {
            return Err(claim_lost(format!(
                "the claim on it changed (now held by {})",
                claim::holders(&cur).join(", ")
            )));
        }
    } else {
        // A reused lane: the same claim check lock 1 ran, with no
        // take-over available — only a holder that is not us refuses.
        let mut asking = vec![actors.requester.as_str()];
        asking.extend(actors.new_owner.as_deref());
        match claim::check(&cur, &asking, None, "issue start", || None) {
            Ok(c) if c.take_over.is_none() => {}
            _ => {
                return Err(claim_lost(format!(
                    "it was claimed by {}",
                    claim::holders(&cur).join(", ")
                )))
            }
        }
    }
    let body = cur_body;
    // Refs already recorded (a front saved-but-never-committed on a
    // crash, or a closed pair of the same names) are re-opened, never
    // duplicated. Idempotent: the same lane commits nothing, unless its
    // refs need a fix (a stale cargo target, a closed pair re-opened, a
    // missing half of the pair).
    let refreshed = with_lane_refs(
        &cur,
        &state.branch,
        &state.wt_str,
        &state.repo_label,
        &outcome.cargo_target,
    );
    let mut front = cur;
    if refreshed.refs != front.refs {
        // `Actor:` is the requester (the dispatching PM), so the lane's
        // advisory code-area PM is bound to this record and not to live
        // frontmatter an agent can rewrite.
        let subject = if outcome.created {
            format!("{}: start {}", front.id, state.branch)
        } else {
            format!("{}: start {} (refs refreshed)", front.id, state.branch)
        };
        let committed = write::save_front(&pre.dir, &refreshed, &body).and_then(|_| {
            write::commit_who(
                req.pm,
                &[pre.dir.join("issue.md")],
                &subject,
                &[front.id.as_str()],
                req.actor,
                Some(&actors.requester),
            )
        });
        if let Err(e) = committed {
            let _ = write::save_front(&pre.dir, &front, &body);
            if outcome.created {
                // The managed checkout stays in setup-failed state for an
                // explicit retry.
                return Err(fail_setup(&init.root, &state.wt_dir, e));
            }
            return Err(e);
        }
        front = refreshed;
    }
    drop(lock);
    Ok((front, body))
}

fn build_start_output(
    init: &InitialBaseContext<'_>,
    state: &LockedLaneState,
    cloud: bool,
    params: &StartOutputParams<'_>,
) -> Value {
    let mut claim_out = claim::json(params.front, crate::issue::time::now_epoch());
    claim_out["warning"] = json!(state.checked.warning);
    claim_out["take_over"] = json!(state
        .checked
        .take_over
        .as_ref()
        .map(|t| json!({"from": t.from, "reason": t.reason})));
    let mut out = json!({
        "issue": params.front.id,
        "repo": init.root,
        "worktree": params.worktree_path,
        "branch": state.branch,
        "base": {"ref": init.base, "sha": state.lane_base_sha},
        "trailer": format!("Issue: {}", params.front.id),
        "created": params.created,
        "target_dir": params.target_dir,
        "slot_env": params.slot_env,
        "claim": claim_out,
    });
    if cloud {
        out["cloud"] = json!(true);
    }
    if let Some(warning) = &init.base_warning {
        eprintln!("cadence: {warning}");
        out["base"]["warning"] = json!(warning);
    }
    out
}

pub(super) fn build_and_finalize_start(
    req: &StartRequest<'_>,
    actors: &StartActors,
    pre: &PreClaimContext,
    init: &InitialBaseContext<'_>,
    state: &LockedLaneState,
    params: &StartOutputParams<'_>,
) -> Result<Value> {
    let mut out = build_start_output(init, state, pre.cloud, params);
    if let (Some(job), Some((job_state_dir, spec, spec_sha256))) = (&req.args.job, &pre.job_probe) {
        let task_acceptance = if pre.initial_intake.is_some() {
            None
        } else {
            crate::task_acceptance::acceptance_listing(&parse::acceptance_items(params.body))
        };
        let created_job = if let Some(job) = req.verified_job {
            json!({"job": {"id": job["id"]}})
        } else {
            let mut payload = json!({
                "pm": job.pm,
                "spec": spec,
                "spec_sha256": spec_sha256,
                "title": params.front.title,
                "issue": params.front.id,
                "repo": init.root,
                "base_ref": state.lane_base_sha,
                "task_worktree": params.task_worktree,
                "task_branch": state.branch,
                "task_base_sha": state.lane_base_sha,
                "task_assignee": job.assignee,
                "task_acceptance": task_acceptance,
            });
            if params.include_job_id_field {
                payload["job"] = json!(job.id);
            }
            client::rpc(job_state_dir, "job_new", payload)?
        };
        let job_id = created_job["job"]["id"]
            .as_str()
            .unwrap_or_default()
            .to_string();
        out["job"] = json!(job_id.clone());
        // `job_new` mints exactly one task — `<job>-t1` — scoped above.
        out["task"] = json!(format!("{job_id}-t1"));
    }
    if let Some(note) = &pre.cwd_override {
        // The override is part of the issue's record, not just output.
        write::add_comment(
            req.pm,
            req.id,
            note,
            None,
            Some("dispatch"),
            None,
            req.actor,
        )?;
        out["cwd_override"] = json!(note);
    }
    // CAD-378: advisory path leases — the ticket's planned paths
    // against the project's code areas and the other open lanes. Never
    // refuses: the warnings ride the output, and a start that minted
    // the lane records them on the issue as a `lease` comment (the
    // event). A failure to record is reported, not raised.
    let mut leases = crate::issue::areas::check_start(
        &req.pm.dir,
        req.state_dir,
        &pre.project.key,
        params.front,
        &actors.requester,
    );
    let lines = crate::issue::areas::warning_lines(&leases);
    if params.record_lease_warnings && !lines.is_empty() {
        let text = format!("Lease warnings at start:\n- {}", lines.join("\n- "));
        if let Err(e) =
            write::add_comment(req.pm, req.id, &text, None, Some("lease"), None, req.actor)
        {
            leases["record_error"] = json!(e.to_string());
        }
    }
    out["leases"] = leases;
    Ok(out)
}

/// CAD-113: the worktree's build-slot environment — `CARGO_BUILD_JOBS`
/// from `[host] jobs_per_lane` (default 2) and the `build-slot` helper
/// path, so a worker never has to remember flags. Idempotent: lines we
/// own are rewritten, everything else in an existing `.env` survives.
/// Atomic (tmp + rename — a reader never sees a torn file), refuses to
/// write through a symlink, keeps an existing file's mode and creates
/// 0600.
pub(super) fn write_slot_env(wt_dir: &Path, pm_dir: &Path) -> Result<PathBuf> {
    // The generated env must never dirty the worktree — `issue
    // finish`'s clean-tree guard reads `git status`. `.git/info/
    // exclude` covers untracked `.env` without touching tracked files
    // (a linked worktree resolves this to the COMMON git dir, so the
    // anchored `/.env` entry applies at every worktree's root and the
    // main checkout's — permanently; see docs/BOARD.md). The flock
    // serializes concurrent `issue start`s: check-and-append under
    // LOCK_EX can never double-write.
    let mut exclude = PathBuf::from(git(wt_dir, &["rev-parse", "--git-path", "info/exclude"])?);
    if exclude.is_relative() {
        exclude = wt_dir.join(exclude);
    }
    if let Some(dir) = exclude.parent() {
        std::fs::create_dir_all(dir)?;
    }
    let mut f = std::fs::OpenOptions::new()
        .read(true)
        .append(true)
        .create(true)
        .open(&exclude)?;
    {
        use std::io::Read;
        if let Err(e) = crate::fd_fs::flock_exclusive(&f) {
            return Err(Error::internal(format!(
                "flock {}: {}",
                exclude.display(),
                e
            )));
        }
        let mut text = String::new();
        f.read_to_string(&mut text)?;
        let covered: Vec<&str> = text.lines().map(|l| l.trim()).collect();
        // Anchored to the worktree root — a bare `.env` would hide
        // `.env` at ANY depth in EVERY worktree forever. An existing
        // unanchored entry still counts as coverage (superset), so a
        // host that ran the older writer never gains a duplicate.
        for p in ["/.env", "/.env.tmp"] {
            let bare = &p[1..];
            if !covered.iter().any(|l| *l == p || *l == bare) {
                writeln!(f, "{p}")?;
            }
        }
        // flock releases with the fd on drop.
    }
    let jobs = crate::doctor::host::host_overrides(pm_dir)
        .and_then(|o| o.jobs_per_lane)
        .unwrap_or(2);
    let helper = std::env::current_exe().unwrap_or_else(|_| PathBuf::from("cadence"));
    let file = wt_dir.join(".env");
    let owned = [
        "CARGO_BUILD_JOBS=",
        "CADENCE_BUILD_SLOT=",
        "export CADENCE_BUILD_SLOT=",
    ];
    let mut text = String::new();
    let mut mode = 0o600;
    if let Ok(meta) = std::fs::symlink_metadata(&file) {
        if meta.file_type().is_symlink() {
            return Err(Error::rejected(format!(
                "{} is a symlink — refusing to write the slot env through it",
                file.display()
            )));
        }
        mode = meta.permissions().mode() & 0o777;
        if let Ok(existing) = std::fs::read_to_string(&file) {
            for line in existing.lines() {
                if !owned.iter().any(|p| line.starts_with(p)) {
                    text.push_str(line);
                    text.push('\n');
                }
            }
        }
    }
    text.push_str(&format!("CARGO_BUILD_JOBS={jobs}\n"));
    text.push_str(&format!(
        "export CADENCE_BUILD_SLOT='{}'\n",
        helper.display().to_string().replace('\'', "'\\''")
    ));
    // `.env.tmp` sits beside the target and is excluded above too, so
    // even a SIGKILL mid-write can never leave a dirty worktree.
    let tmp = wt_dir.join(".env.tmp");
    let write = || -> Result<()> {
        let mut f = std::fs::OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(true)
            .mode(0o600)
            .open(&tmp)?;
        f.write_all(text.as_bytes())?;
        std::fs::set_permissions(&tmp, std::fs::Permissions::from_mode(mode))?;
        std::fs::rename(&tmp, &file)?;
        Ok(())
    };
    if let Err(e) = write() {
        let _ = std::fs::remove_file(&tmp);
        return Err(e);
    }
    crate::worktree::record_lane_env(wt_dir, &text);
    Ok(file)
}
