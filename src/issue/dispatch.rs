//! `cadence dispatch <ISSUE>` — the one-step dispatch: `issue start`
//! (idempotent) then exactly one templated kickoff message to the
//! worker, a tracker comment and a `message` ref on the issue. With
//! `--job` the kickoff goes through `job dispatch` instead, so the
//! task and the message are bound. Everything is validated before
//! anything is created — a refused dispatch leaves no worktree,
//! branch, commit or queued message behind.

use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::Duration;

use serde_json::{json, Value};
use uuid::Uuid;

use crate::client;
use crate::error::{Error, Result};
use crate::issue::model::Front;
use crate::issue::parse::AcceptanceItem;
use crate::issue::{board, parse, start, write, Pm};

mod context;
mod early_kickoff;
mod job_spec;
mod kickoff;
mod preflight;
mod record;

use self::preflight::{preflight, Preflight};
use self::record::{duplicate, record, RecordCtx};

#[doc(hidden)]
pub use self::context::JobContext;
use self::context::{
    content_digest, lessons, redacted_fact, Lessons, LESSON_KIND, LESSON_OMITTED_ID, LESSON_PATH,
};
pub use self::context::{context_guard, ContextTarget, PreparedContext};
#[doc(hidden)]
pub use self::job_spec::{
    canonical_issue_spec_digest, capture_intake_cloud_spec, dispatch_lane, intake_spec_matches,
    intake_spec_pin, job_context,
};
use self::kickoff::{check_body, plain_kickoff};
#[doc(hidden)]
pub use self::kickoff::{intake_acceptance, with_independent_acceptance};

/// Message states that mean a dispatch is still in flight — a second
/// dispatch must not queue a duplicate while one is live.
pub(super) const LIVE_MESSAGE_STATES: &[&str] = &["queued", "submitting", "running"];

/// Automatic provenance is authenticated at the daemon's final send.
/// Explicit dispatch and repair retain the connection-bound caller's authority.
pub enum DispatchOrigin {
    Automatic,
    Explicit,
}

pub struct DispatchArgs {
    pub to: String,
    /// The kickoff note; `None` points the worker at the ticket's own
    /// `issue.md` (CAD-339 — a plan ticket already carries its brief).
    pub note: Option<PathBuf>,
    pub name: Option<String>,
    pub base: Option<String>,
    pub repo: Option<PathBuf>,
    pub reply_to: Option<String>,
    pub summary: Option<String>,
    /// `--job` — the spec file `job_new` hashes; the kickoff then goes
    /// through `task_dispatch` rather than `agent_send`.
    pub job_spec: Option<PathBuf>,
    /// `--no-lessons` — skip project-memory injection for this send.
    pub no_lessons: bool,
    /// `--force` — dispatch even when the worker's pty pane cwd is
    /// outside the project's repos (CAD-202); recorded on the issue.
    pub force: bool,
    /// CAD-383 `--take-over <reason>` — dispatch an issue another PM or
    /// lane holds in doing/review; recorded on the issue.
    pub take_over: Option<String>,
}

/// CAD-202: a pty worker's live pane cwd must be a directory that
/// still exists and lies inside one of the issue project's repos (a
/// linked worktree under `<repo>/.cadence/wt/` counts) — otherwise the
/// issue's work would run nowhere, or in another project. Reads the
/// `pane_cwd` fact `agent show` reports; a worker with no live pane
/// (or a non-pty endpoint) is not checked here. A deleted cwd always
/// refuses (`cwd_deleted` — delivery would refuse anyway); a foreign
/// one refuses (`cwd_outside_project`) unless `force`, which returns
/// the override note the caller records.
pub(crate) fn check_lane_cwd(
    project: &crate::issue::project::Project,
    worker: &str,
    agent: &Value,
    force: bool,
) -> Result<Option<String>> {
    if agent["endpoint_kind"].as_str() != Some("pty") {
        return Ok(None);
    }
    let Some(path) = agent["pane_cwd"]["path"].as_str() else {
        return Ok(None);
    };
    if agent["pane_cwd"]["deleted"].as_bool() == Some(true) {
        return Err(Error::invalid(
            "cwd_deleted",
            format!(
                "cwd_deleted: worker '{worker}' has a deleted working directory ({path}) — its \
                 pane cannot run this work; re-home the lane (`cadence agent stop \
                 {worker}`, fix its cwd, resume) before dispatching"
            ),
        ));
    }
    let repos = start::declared_repos(project);
    if repos.is_empty() {
        return Ok(None);
    }
    let cwd = Path::new(path)
        .canonicalize()
        .unwrap_or_else(|_| PathBuf::from(path));
    if repos.iter().any(|repo| cwd.starts_with(repo)) {
        return Ok(None);
    }
    let listed = repos
        .iter()
        .map(|r| r.display().to_string())
        .collect::<Vec<_>>()
        .join(", ");
    if !force {
        return Err(Error::invalid(
            "cwd_outside_project",
            format!(
                "cwd_outside_project: worker '{worker}' pane cwd {} is outside every repo of project \
                 {} ({listed}) — its work would run in the wrong repo; re-home the \
                 lane, or pass --force to dispatch anyway (recorded on the issue)",
                cwd.display(),
                project.key
            ),
        ));
    }
    Ok(Some(format!(
        "Dispatch override (--force, cwd_outside_project): {worker}'s pane cwd {} \
         is outside every repo of project {} ({listed})",
        cwd.display(),
        project.key
    )))
}

/// The lane worktree's current HEAD — best-effort evidence carried on
/// a reported-duplicate record; `None` when git cannot answer (a lane
/// deleted mid-dispatch reads as unknown, never as a match).
pub(super) fn lane_head(worktree: &Path) -> Option<String> {
    let mut cmd = Command::new("git");
    cmd.arg("-C").arg(worktree).args(["rev-parse", "HEAD"]);
    let out = crate::proc::run_bounded(&mut cmd, Duration::from_secs(30)).ok()?;
    (out.status.success())
        .then(|| String::from_utf8_lossy(&out.stdout).trim().to_string())
        .filter(|s| !s.is_empty())
}

/// Lesson facts the pinned context carries, read back from the manifest it
/// produced. The legacy `<message>-lessons.md` sidecar is not written when
/// context is active, so the dispatch comment and its JSON report the same
/// selection from the pinned record instead of a second memory match.
pub(super) struct ContextFacts {
    lessons: Vec<String>,
    lessons_withheld: Vec<(String, String)>,
    lessons_omitted: Vec<(String, String)>,
    lessons_error: Option<String>,
}

impl ContextFacts {
    fn from_manifest(manifest: &crate::context_pack::Manifest) -> Self {
        let mut lessons = Vec::new();
        for document in &manifest.documents {
            if document.kind == LESSON_KIND {
                lessons.extend(document.lesson_ids.iter().cloned());
            }
        }
        let mut lessons_withheld = Vec::new();
        let mut lessons_omitted = Vec::new();
        let mut lessons_error = None;
        for gap in &manifest.withheld {
            if gap.path != LESSON_PATH {
                continue;
            }
            // The aggregate gap reason keeps the complete count; bounded
            // detail names the exact lessons with their own reasons. A pin
            // written before detail existed still reports its aggregate fact.
            let detail = |notes: &[crate::context_pack::LessonNote]| {
                notes
                    .iter()
                    .map(|note| (note.id.clone(), note.reason.clone()))
                    .collect::<Vec<_>>()
            };
            match gap.state.as_str() {
                "withheld" => {
                    // The aggregate fact keeps the complete count and the
                    // truncation disclosure; bounded detail names the
                    // individual lessons after it. A pre-detail pin has an
                    // empty list, so the extend is a no-op there.
                    lessons_withheld.push((gap.id.clone(), gap.reason.clone()));
                    lessons_withheld.extend(detail(&gap.lessons));
                }
                "overflow" if gap.id == LESSON_OMITTED_ID => {
                    lessons_omitted.push((gap.id.clone(), gap.reason.clone()));
                    lessons_omitted.extend(detail(&gap.lessons));
                }
                "unreadable" | "unavailable" => {
                    // A pin written before the redaction boundary can still
                    // carry a raw load-error line; redact before reporting.
                    lessons_error = Some(redacted_fact(&gap.reason));
                }
                _ => {}
            }
        }
        ContextFacts {
            lessons,
            lessons_withheld,
            lessons_omitted,
            lessons_error,
        }
    }
}

/// The lane's creation base, never the current branch tip. A lifecycle
/// record is authoritative when present; legacy lanes need a surviving
/// branch-creation reflog entry.
#[doc(hidden)]
pub fn original_lane_base(
    root: &Path,
    lane: &Path,
    branch: &str,
    issue: &str,
) -> Result<Option<String>> {
    let managed = crate::worktree::lifecycle::managed_record(root, lane)?;
    if managed.is_some() {
        let record = crate::worktree::lifecycle::recoverable_record(
            root,
            lane,
            "development",
            "cadence issue start",
            Some(branch),
            Some(issue),
        )?
        .ok_or_else(|| Error::rejected("the lane's lifecycle binding does not match this issue"))?;
        if record.base_sha.is_some() {
            return Ok(record.base_sha);
        }
    }
    Ok(Some(start::intake_branch_creation_base(root, branch)?))
}

/// Attach the complete approved acceptance section to an intake request.
#[doc(hidden)]
pub fn intake_request(request: &str, source: &str) -> Result<String> {
    let (_, body) = parse::split_front(source)?;
    let scope = parse::acceptance_scope(body)
        .ok_or_else(|| Error::internal("approved intake has no acceptance scope"))?;
    Ok(format!(
        "{request}\n\n## Approved issue acceptance (including qualifiers)\n\n{scope}\n"
    ))
}

#[cfg(all(debug_assertions, feature = "test-seam"))]
#[doc(hidden)]
pub fn intake_scope_marker(revision: &str, digest: &str) -> String {
    format!(" [Cadence intake scope: revision={revision} digest={digest}]")
}
#[cfg(not(all(debug_assertions, feature = "test-seam")))]
pub(crate) fn intake_scope_marker(revision: &str, digest: &str) -> String {
    format!(" [Cadence intake scope: revision={revision} digest={digest}]")
}

pub(super) fn intake_legacy_acceptance(source: &str) -> Result<String> {
    let (_, body) = parse::split_front(source)?;
    let scope = parse::acceptance_scope(body)
        .ok_or_else(|| Error::internal("approved intake has no acceptance scope"))?;
    intake_acceptance(scope)
}

#[doc(hidden)]
pub fn intake_legacy_suffix(source: &str, revision: &str, digest: &str) -> Result<String> {
    let mut acceptance = intake_legacy_acceptance(source)?;
    acceptance.push_str(&intake_scope_marker(revision, digest));
    Ok(acceptance)
}

#[doc(hidden)]
pub fn body_has_intake_scope(text: &str, suffix: &str) -> bool {
    text.rsplit_once(suffix).is_some_and(|(_, tail)| {
        tail.is_empty()
            || tail
                .strip_prefix(" Lessons: ")
                .is_some_and(|path| !path.is_empty() && path.ends_with('.') && !path.contains('\n'))
    })
}

/// The one pre-dispatch gate every caller shares: resolve the issue, read
/// it, require acceptance when the caller does, and apply the plan gate.
/// Authority, claim and target checks stay with the caller — this only
/// removes the duplicated load/acceptance/plan sequence.
#[derive(Clone)]
pub struct GatedIssue {
    #[doc(hidden)]
    pub project: crate::issue::project::Project,
    #[doc(hidden)]
    pub dir: PathBuf,
    #[doc(hidden)]
    pub front: Front,
    #[doc(hidden)]
    pub items: Vec<AcceptanceItem>,
    /// Exact source from which `front` and `items` were parsed.
    #[doc(hidden)]
    pub source: String,
    /// Complete canonical prose from that same parse, without criteria copies.
    pub(crate) request: String,
}

impl GatedIssue {
    pub fn project(&self) -> &crate::issue::project::Project {
        &self.project
    }

    pub fn front(&self) -> &Front {
        &self.front
    }

    #[doc(hidden)]
    pub fn dir(&self) -> &Path {
        &self.dir
    }

    #[doc(hidden)]
    pub fn source(&self) -> &str {
        &self.source
    }
}

/// One issue read: the project and folder that hold it, its frontmatter, its
/// complete body and the exact `issue.md` source. Callers apply their own
/// policy to this one snapshot, so a gate and a context capture never
/// disagree about what the issue said.
struct IssueSnapshot {
    project: crate::issue::project::Project,
    dir: PathBuf,
    front: Front,
    body: String,
    source: String,
}

impl IssueSnapshot {
    /// The same lookup rule as `write::issue_dir`: `None` only when no
    /// project holds a real folder with a real `issue.md` for `id`. A
    /// tracker that cannot be listed, or a held issue that cannot be read or
    /// parsed, is an error — never "not ours".
    fn read(pm: &Pm, id: &str) -> Result<Option<Self>> {
        crate::issue::model::check_id(id)?;
        for project in crate::issue::project::list(&pm.dir)? {
            let dir = pm.dir.join(&project.key).join(id);
            if !board::is_real_dir(&dir) || !board::is_real_file(&dir.join("issue.md")) {
                continue;
            }
            let source = std::fs::read_to_string(dir.join("issue.md"))?;
            let (front, body) = parse::parse_issue(&source)?;
            return Ok(Some(IssueSnapshot {
                project,
                dir,
                front,
                body,
                source,
            }));
        }
        Ok(None)
    }

    /// The dispatch snapshot from this one read. `gate` adds the plain
    /// dispatch plan policy; `require_acceptance` adds the plain kickoff's
    /// acceptance requirement. A context capture opts out of both.
    fn into_gated(
        self,
        pm_dir: &Path,
        id: &str,
        gate: bool,
        require_acceptance: bool,
    ) -> Result<GatedIssue> {
        let IssueSnapshot {
            project,
            dir,
            front,
            body,
            source,
        } = self;
        if gate {
            crate::issue::plan::gate(pm_dir, &front, &body)?;
        }
        let (request, items) = parse::task_request(body);
        if require_acceptance && items.is_empty() {
            return Err(Error::rejected(format!(
                "{id} has no acceptance criteria — add them with \
                 `cadence issue acceptance {id} --from <file>` before kickoff"
            )));
        }
        Ok(GatedIssue {
            project,
            dir,
            front,
            items,
            source,
            request,
        })
    }
}

/// CAD-1846: the one-read parent capture a native job's context needs, with
/// no plain-dispatch policy of its own. `None` means no project holds an
/// issue of that id — a job may legitimately name one (`plan_gate_task`
/// allows it: jobs need not name a tracker issue), and such a job keeps its
/// legacy kickoff instead of gaining a new refusal merely because context
/// capture was attempted. A held issue that cannot be read, and a tracker
/// that cannot be listed, still fail closed.
pub fn capture_issue(pm: &Pm, id: &str) -> Result<Option<GatedIssue>> {
    let Some(snapshot) = IssueSnapshot::read(pm, id)? else {
        return Ok(None);
    };
    snapshot.into_gated(&pm.dir, id, false, false).map(Some)
}

/// The one plain pre-dispatch gate every caller shares: resolve the issue,
/// read it, apply the plan gate and require acceptance when the caller does.
/// Authority, claim and target checks stay with the caller — this only
/// removes the duplicated load/acceptance/plan sequence.
pub fn gate_issue(pm: &Pm, id: &str, require_acceptance: bool) -> Result<GatedIssue> {
    let Some(snapshot) = IssueSnapshot::read(pm, id)? else {
        return Err(Error::rejected(format!(
            "Unknown issue '{id}' — `cadence issue ls` lists what exists"
        )));
    };
    snapshot.into_gated(&pm.dir, id, true, require_acceptance)
}

/// The worker-only checks every dispatch runs before it creates a lane:
/// the agent exists and is not fenced, its pane is inside this project,
/// and a confined pi worker is not on a Devin model. Split out so a
/// caller that runs `issue start` itself (the board kickoff) can refuse
/// before the first mutation.
pub struct SeatCheck {
    pub show: Value,
    pub agent: Value,
    pub cwd_override: Option<String>,
    pub provider: String,
    pub endpoint_kind: String,
}

pub fn check_seat(
    project: &crate::issue::project::Project,
    alias: &str,
    force: bool,
    state_dir: &Path,
) -> Result<SeatCheck> {
    let show = client::rpc(state_dir, "agent_show", json!({"alias": alias}))?;
    let agent = show["agent"].clone();
    if agent["state"].as_str() == Some("attention") {
        return Err(Error::rejected(format!(
            "Worker '{alias}' is fenced ({}) — reconcile it before dispatching",
            agent["error"].as_str().unwrap_or("attention")
        )));
    }
    if agent["enabled"].as_bool() == Some(false) {
        return Err(Error::rejected(format!(
            "Worker '{alias}' is disabled — resume it before dispatching"
        )));
    }
    // CAD-202: the lane's pane must still be inside this project.
    let cwd_override = check_lane_cwd(project, alias, &agent, force)?;
    let provider = agent["provider"].as_str().unwrap_or_default().to_string();
    let endpoint_kind = agent["endpoint_kind"]
        .as_str()
        .unwrap_or_default()
        .to_string();
    if crate::adapter::registry::pi_family_managed(&provider, &endpoint_kind) {
        crate::adapter::pi::refuse_confined_devin(
            alias,
            agent["params"]["confine"].as_bool() == Some(true),
            agent["params"]["model"].as_str().unwrap_or_default(),
        )?;
    }
    Ok(SeatCheck {
        show,
        agent,
        cwd_override,
        provider,
        endpoint_kind,
    })
}

pub fn run(
    pm: &Pm,
    id: &str,
    args: &DispatchArgs,
    actor: &str,
    state_dir: &Path,
    dispatch_pm: Option<&str>,
    origin: DispatchOrigin,
) -> Result<Value> {
    let preflight = match preflight(pm, id, args, state_dir)? {
        std::ops::ControlFlow::Break(accepted) => return Ok(accepted),
        std::ops::ControlFlow::Continue(preflight) => preflight,
    };
    let Preflight {
        project,
        dir,
        front,
        intake_scope,
        intake_plain,
        items,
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
    } = preflight;
    let agent = &show["agent"];
    let start_args = start::StartArgs {
        repo: args.repo.clone(),
        name: args.name.clone(),
        base: args.base.clone(),
        owner: Some(args.to.clone()),
        job: args.job_spec.as_ref().map(|spec| start::JobArgs {
            id: reuse_job
                .as_ref()
                .and_then(|(job, _)| job["id"].as_str().map(str::to_string)),
            pm: reply_to.clone(),
            spec: spec.clone(),
            assignee: Some(args.to.clone()),
            force: args.force,
        }),
        by: Some(reply_to.clone()),
        take_over: args.take_over.clone(),
    };
    let started = start::run_with_verified_job(
        pm,
        id,
        &start_args,
        actor,
        state_dir,
        reuse_job.as_ref().map(|(job, task)| (job, task)),
    )?;

    // The body actually sent is rebuilt from start's returned refs and
    // re-checked: identical inputs make this a no-op, but nothing
    // unchecked ever reaches the pane.
    let body = body
        .map(|_| {
            let summary = args.summary.as_deref().unwrap_or(&front.title);
            let body = plain_kickoff(
                &front.id,
                summary,
                &note,
                Path::new(started["worktree"].as_str().unwrap_or_default()),
                started["branch"].as_str().unwrap_or_default(),
                started["base"]["sha"].as_str().unwrap_or_default(),
                &reply_to,
                &items,
                &provider,
                &endpoint_kind,
            )?;
            let mut body = body;
            if let Some(scope) = intake_plain.as_ref().filter(|_| !context_active) {
                body.push(' ');
                body.push_str(scope);
            }
            check_body(&body, &provider).map(|_| body)
        })
        .transpose()?;

    // Duplicate dispatch: a previously recorded `message` ref still
    // live means a kickoff is in flight — reuse the worktree, queue
    // nothing, say so. The ref names the worker it went to, so a
    // re-dispatch to a DIFFERENT worker is still caught.
    // CAD-467: a ref whose kickoff was already REPORTED is the late
    // duplicate: the work it kicks off is done, so nothing re-sends and
    // the detection is recorded on the issue.
    //
    // Review round: the tracker is forgeable — a planted
    // `refs: [{kind: message, path: <id>}]` must never suppress a real
    // kickoff. The ref only LOCATES the candidate message; the proof is
    // on the message row itself, recorded by the daemon at send:
    // `issue` must be this issue and `worktree` must be this lane's —
    // both present, both equal. A row missing either (an old kickoff,
    // or any unrelated completed message a ref was pointed at) never
    // matches. A kickoff whose recorded worktree is a different lane is
    // that lane's history, not this dispatch's.
    let mut out = json!({
        "issue": front.id,
        "worker": args.to,
        "reply_to": reply_to,
        "note": note,
        "worktree": started["worktree"],
        "branch": started["branch"],
        "base": started["base"],
        "created": started["created"],
        "target_dir": started["target_dir"],
        "slot_env": started["slot_env"],
        "acceptance": acceptance,
        "claim": started["claim"],
        "leases": started["leases"],
    });
    // A fresh read on the target — `show` predates `issue start`, and
    // a launch finishing mid-dispatch can have enqueued a bootstrap.
    let show_now = client::rpc(state_dir, "agent_show", json!({"alias": args.to}))
        .unwrap_or_else(|_| show.clone());
    if duplicate(
        pm,
        id,
        args,
        actor,
        state_dir,
        &front,
        &started,
        &show_now,
        &items,
        body.as_deref(),
        context_active || intake_scope.is_some(),
        context_contract_digest.as_deref(),
        intake_plain.as_deref(),
        &mut out,
    )? {
        return Ok(out);
    }

    // The message id is minted up front so the `message` ref commits BEFORE
    // the send: a finish racing the dispatch sees the binding the moment the
    // ref lands (CAD-107).
    let mid = Uuid::new_v4().simple().to_string();
    // Project-memory lessons: accepted memories matching the issue's
    // component/tags/recorded-commit paths and the worker's provider render
    // into `<state>/dispatch/<message>-lessons.md`, written before the send
    // so the kickoff can name it. An opted-in dispatch already carries that
    // same selection inside its pinned context, so the legacy sidecar and
    // its `Lessons:` suffix are skipped there — never injected twice — and
    // `--job`'s kickoff likewise carries it in the pinned task context.
    // Memory failures never sink the dispatch — the worktree already exists
    // by now. A malformed file, an unwritable lessons file or a suffix that
    // pushes the body over the cap degrades to no lessons with
    // `lessons_error` naming the reason.
    let Lessons {
        lessons,
        lessons_file,
        lessons_error,
        lessons_withheld,
        lessons_omitted,
        body,
    } = match context_lessons {
        Some(facts) => Lessons {
            lessons: facts.lessons,
            lessons_file: None,
            lessons_error: facts.lessons_error,
            lessons_withheld: facts.lessons_withheld,
            lessons_omitted: facts.lessons_omitted,
            body,
        },
        None => lessons(
            &mid,
            pm,
            &project,
            &dir,
            &front,
            args,
            state_dir,
            &provider,
            agent["team_role"].as_str(),
            body,
        ),
    };

    // CAD-467: a freshly joined worker's `bootstrap-<alias>` still
    // `queued` would deliver as a bare onboarding turn AHEAD of this
    // kickoff — and a worker that treated it as the task would then
    // meet the kickoff as a second statement of the same work. Fold it
    // instead: carry its body verbatim ahead of the kickoff, then —
    // once the kickoff is safely queued — cancel the bootstrap row, so
    // the lane's first turn is the task and still teaches identity,
    // briefing path and the report command. A bootstrap already
    // `running` keeps its turn — this kickoff queues behind it — and a
    // folded body that outgrows the pty ceiling leaves the bootstrap
    // to deliver on its own. `--job` kickoffs are daemon-templated and
    // cannot carry it, so the fold is plain-path only.
    //
    // Ordering (review): the cancel is the LAST step. The fallible
    // writes — the ref and the send — run while the bootstrap is still
    // queued, so a failure on either leaves onboarding untouched
    // rather than stranding a cancelled row (a cancelled
    // `bootstrap-<alias>` cannot be re-issued — the deterministic id
    // dedupes the restore). The cancel itself is state-guarded: a
    // bootstrap claimed in the meantime refuses it, the folded kickoff
    // still carries the onboarding, and the kickoff queues behind —
    // at worst the worker sees the same text twice, never zero times.
    let bootstrap_id = format!("bootstrap-{}", args.to);
    let mut send_body = body;
    let mut bootstrap_state: Option<String> = None;
    let mut fold = false;
    if let Some(boot) = send_body.as_ref().and_then(|_| {
        show_now["messages"].as_array().and_then(|ms| {
            ms.iter()
                .find(|m| m["id"].as_str() == Some(bootstrap_id.as_str()))
        })
    }) {
        bootstrap_state = boot["state"].as_str().map(str::to_string);
        if bootstrap_state.as_deref() == Some("queued") {
            if let (Some(boot_body), Some(b)) = (boot["body"].as_str(), send_body.as_deref()) {
                let folded = format!("{boot_body} {b}");
                if check_body(&folded, &provider).is_ok() {
                    send_body = Some(folded);
                    fold = true;
                }
            }
        }
    }

    // The ref lands before the send, naming the worktree the kickoff
    // runs against — a re-start under `--name` must not inherit it.
    // If the send then fails the ref stays as the attempt's history
    // (a ref id no live message ever matches blocks nothing) and the
    // failure comment below records it.
    let add_ref_failed = |e: Error| -> Error {
        if fold {
            let _ = write::add_comment(
                pm,
                id,
                &format!(
                    "Dispatch to {} failed recording the kickoff ref: {e} — \
                     bootstrap {bootstrap_id} was never touched; it still \
                     delivers as onboarding.",
                    args.to
                ),
                None,
                Some("dispatch"),
                None,
                actor,
            );
        }
        e
    };
    write::add_ref(
        pm,
        id,
        "message",
        &mid,
        Some(&format!("dispatch → {}", args.to)),
        started["worktree"].as_str(),
        Some(&args.to),
        None,
        actor,
    )
    .map_err(add_ref_failed)?;
    let send_failed = |e: Error| -> Error {
        // The ref recorded pre-send is an orphan — no live message
        // will ever carry `mid`. Close it so it stays history without
        // counting as a binding (or a mid-finish "dispatch recorded"
        // stale reason) for a concurrent finish; best-effort — the
        // send error is the one that matters.
        let _ = write::close_ref(pm, id, "message", &mid, actor);
        // CAD-467: with the cancel moved behind the send, a failed
        // send leaves a fold-intended bootstrap still queued — say so,
        // so nobody goes looking for a restore that is not needed.
        let folded = if fold {
            format!(
                " (bootstrap {bootstrap_id} was left queued — it still \
                 delivers as onboarding)"
            )
        } else {
            String::new()
        };
        let _ = write::add_comment(
            pm,
            id,
            &format!("Dispatch send to {} failed: {e}{folded}", args.to),
            None,
            Some("dispatch"),
            None,
            actor,
        );
        e
    };

    // Exactly one send — plain text kickoff, or `job dispatch`'s
    // spec-bound kickoff for --job (its state lives on the task). Both
    // record the lane on the message row — `issue`/`worktree` via
    // `dispatch_send`, which resolves the lane itself and only checks
    // the worktree this dispatch started (CAD-378 R6: no caller field
    // can set them), the job's own fields in `task_dispatch` — so a
    // later re-dispatch can prove this kickoff's report belongs to
    // THIS issue and lane (CAD-467).
    let (message, sent_state) = if let Some(body) = send_body {
        // `no_lessons` is the caller's existing opt-out, carried to the
        // daemon so its own context selection honors it too.
        let mut send = json!({"alias": args.to, "text": body, "reply_to": reply_to,
                              "message": mid, "no_lessons": args.no_lessons,
                              "issue": front.id, "worktree": started["worktree"]});
        if let Some((revision, scope)) = &intake_scope {
            send["intake_revision"] = json!(revision);
            send["intake_scope"] = json!(scope);
        }
        if matches!(origin, DispatchOrigin::Automatic) {
            send["unattended"] = json!(true);
        }
        let sent = client::rpc(state_dir, "dispatch_send", send).map_err(send_failed)?;
        (
            sent["message"].as_str().unwrap_or_default().to_string(),
            ("message_state", sent["state"].clone()),
        )
    } else {
        let task = started["task"].as_str().unwrap_or_default().to_string();
        let sent = client::rpc(
            state_dir,
            "task_dispatch",
            json!({"task": task, "by": reply_to, "message": mid,
                   "no_lessons": args.no_lessons}),
        )
        .map_err(send_failed)?;
        (
            sent["message"].as_str().unwrap_or_default().to_string(),
            ("task_state", sent["task"]["state"].clone()),
        )
    };
    // A same-revision `task_dispatch` retry ignores the minted id and
    // returns the still-live kickoff's id — bind THAT message too so
    // the live one is never unbound. The pre-send ref stays as the
    // attempt's history. An absent `message` in the reply is `""` —
    // never a ref target.
    if !message.is_empty() && message != mid {
        write::add_ref(
            pm,
            id,
            "message",
            &message,
            Some(&format!("dispatch → {}", args.to)),
            started["worktree"].as_str(),
            Some(&args.to),
            None,
            actor,
        )?;
    }

    // The kickoff is safely queued — now the fold's cleanup: cancel
    // the still-queued bootstrap so onboarding does not deliver twice.
    // The guard refuses a bootstrap claimed in the meantime; report the
    // row's actual state (best-effort re-read — a claimed bootstrap
    // reads `running`, the common case) so `bootstrap` never claims a
    // fold that did not happen.
    if fold {
        match client::rpc_relay(
            state_dir,
            "message_cancel",
            json!({"message": bootstrap_id, "by": reply_to,
                   "reason": format!("folded into kickoff {mid} for {}", front.id)}),
        ) {
            Ok(_) => bootstrap_state = Some("folded".to_string()),
            Err(_) => {
                bootstrap_state = client::rpc(state_dir, "agent_show", json!({"alias": args.to}))
                    .ok()
                    .and_then(|s| {
                        s["messages"].as_array()?.iter().find_map(|m| {
                            if m["id"].as_str() == Some(bootstrap_id.as_str()) {
                                m["state"].as_str().map(str::to_string)
                            } else {
                                None
                            }
                        })
                    })
                    .or(Some("running".to_string()));
            }
        }
    }

    // CAD-378: the daemon records what this dispatch bound — worktree,
    // branch, worker and pm — in dispatches.json, derived from the
    // kickoff message the daemon just delivered (never request fields).
    // That record, not anything the tracker carries, binds the lane's
    // area-owner rows. A failure is reported, never silent: the kickoff
    // already went out, and an unbound lane's rows stay up (fail loud).
    record(RecordCtx {
        pm,
        id,
        args,
        actor,
        state_dir,
        front: &front,
        started: &started,
        message: &message,
        bootstrap_id: &bootstrap_id,
        bootstrap_state,
        fold,
        lessons,
        lessons_file,
        lessons_error,
        lessons_withheld,
        lessons_omitted,
        acceptance_warning,
        cwd_override,
        agent,
        note: &note,
        dispatch_pm,
        sent_state,
        out,
    })
}

#[cfg(test)]
mod tests;
