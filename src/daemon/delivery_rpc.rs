//! The daemon side of the worker loop (CAD-431): every transition of
//! [`crate::delivery::Record`], under `delivery_lock`.
//!
//! - `master_dispatch` opens a record for the ticket it dispatched.
//! - The report router's pass ([`Shared::route_delivery`]) takes the
//!   worker's newest `done` report (`sha:` + `pr:`) and routes a review
//!   to an independent reviewer ([`crate::delivery::pick_reviewer`]) with
//!   a kickoff the daemon composes.
//! - `report_verdict` is the only way a `verdict` report is filed: the
//!   caller must be the ticket's assigned reviewer by its verified
//!   connection, and the sha the head under review. REVISE goes back to
//!   the worker, at most [`crate::delivery::MAX_REVISE`] times; PASS
//!   waits for green CI.
//! - `delivery_observe`, `delivery_merge` and `delivery_decline` are the
//!   proven operator's: GitHub facts come only from the operator's own
//!   process (`cadence delivery sync|merge`), and a head that moved after
//!   review re-enters review and asks that process to disable auto-merge.
//! - The observation that moves a record into `merged` marks the ticket
//!   `done` (CAD-449) — once, and only for the reviewed merge
//!   ([`Shared::merge_done_refusal`]); the router pass retries a
//!   tracker write that failed ([`Shared::settle_ticket_done`]).
//!
//! Every refusal happens before anything is written — the tracker, the
//! record and the message queue alike.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use serde_json::{json, Value};
use sha2::{Digest, Sha256};

use super::caller_rule::AgentCaller;
use super::delivery_requirements_rpc::{self, RoutineReadiness};
use super::identity::scope_allows_delivery;
use super::{
    check_values, optional_str, optional_strs, request_actor, required_str, Shared,
    APPROVAL_RECORDED_VIA, DAEMON_ALIAS,
};
use crate::delivery::{self, private, publication, Observed, Record, State, TicketDone};
use crate::error::{Error, Result};
use crate::issue::{self, task_report, Pm};
use crate::store;

#[path = "delivery_rpc/dispatch.rs"]
mod dispatch;
#[path = "delivery_rpc/review.rs"]
mod review;
#[path = "delivery_rpc/routing.rs"]
mod routing;

/// Longest decline reason.
const REASON_MAX: usize = 2_000;

pub(super) fn now() -> i64 {
    crate::issue::time::now_epoch()
}

/// CAD-622: the verdict on one proposed PR/head — the refusal that keeps
/// it out of the loop, or the tentative app evidence that the accepted
/// head may commit. Nothing is written to the record for a refusal.
pub(super) enum PrAdmission {
    Refused(String),
    Admitted(Option<delivery::AppEvidence>),
}

fn apply_routine_ready_observation(
    rec: &mut Record,
    evidence: delivery::ReadyEvidence,
    was_disable: bool,
    now: i64,
) {
    let prior_state = rec.state;
    let prior_binding = rec.ready_binding.clone();
    let prior_evidence = rec.ready_evidence.clone();
    let expected_head = evidence.head.clone();
    let binding = delivery::ReadyBinding {
        repo: evidence.repo.clone(),
        pr: evidence.pr,
        head: evidence.head.clone(),
        base: evidence.base.clone(),
        base_ref: evidence.base_ref.clone(),
        policy_digest: evidence.policy_digest.clone(),
        ci_run_id: evidence.ci_run_id,
        ci_run_url: evidence.ci_run_url.clone(),
        outcome_report: evidence.outcome_report.clone(),
    };
    let unchanged =
        prior_binding.as_ref() == Some(&binding) && prior_evidence.as_ref() == Some(&evidence);
    if prior_state == State::Enqueued && !unchanged {
        // A changed base, policy, CI run or report invalidates the
        // old enqueue intent even when HEAD did not move. Do not install
        // the changed read as replacement proof in this observation.
        rec.ready_evidence = Some(evidence);
        rec.enter(State::Ready, now);
    } else {
        rec.ready_binding = Some(binding);
        rec.ready_evidence = Some(evidence);
    }
    if prior_state == State::Ready
        && unchanged
        && !was_disable
        && rec.observed.as_ref().is_some_and(|o| {
            rec.head.as_deref() == Some(expected_head.as_str())
                && o.head == expected_head
                && o.ci_green
                && o.pr_state == "OPEN"
                && o.auto_merge
        })
    {
        // The reviewed-script enqueue is external to this daemon.
        rec.enter(State::Enqueued, now);
    }
}

pub(super) fn hash(text: &str) -> String {
    Sha256::digest(text.as_bytes())
        .iter()
        .take(8)
        .map(|b| format!("{b:02x}"))
        .collect()
}

pub(super) fn not_in_loop(id: &str) -> Error {
    Error::rejected(format!(
        "{id} is not in the review loop — only tickets the master dispatched are \
         (`cadence delivery ls`)"
    ))
}

/// CAD-2215: strict local payload for the private/legacy verbs. Only the
/// documented fields are accepted; any other key — a public session, a
/// relay envelope, an asserted actor or read-as identity — is refused so
/// it cannot ride along with the local socket operator's authority.
fn reject_delivery_fields(params: &Value, allowed: &[&str], verb: &str) -> Result<()> {
    let Some(map) = params.as_object() else {
        return Err(Error::rejected(format!(
            "{verb}: payload must be an object"
        )));
    };
    for key in map.keys() {
        if !allowed.contains(&key.as_str()) {
            return Err(Error::rejected(format!(
                "{verb}: unknown field '{key}' is not accepted"
            )));
        }
    }
    Ok(())
}

/// CAD-2215: a done report is the worker's only if the record's exact
/// native dispatch receipt completed with a stored result that names that
/// same report and the same head. Alias, ticket and file time are never
/// enough to establish provenance.
pub(super) fn report_follows_receipt(
    receipt: &store::Message,
    report_path: &str,
    sha: Option<&str>,
) -> bool {
    if receipt.state != "completed" {
        return false;
    }
    let Some(result) = receipt.result.as_ref() else {
        return false;
    };
    let Some(text) = result.get("text").and_then(Value::as_str) else {
        return false;
    };
    let want = format!("Report: {report_path}");
    if !text.lines().any(|line| line.trim() == want) {
        return false;
    }
    let recorded = result
        .get("sha")
        .and_then(Value::as_str)
        .filter(|sha| !sha.is_empty())
        .or_else(|| {
            text.lines().rev().find_map(|line| {
                line.trim()
                    .strip_prefix("SHA:")
                    .map(str::trim)
                    .filter(|sha| !sha.is_empty())
            })
        });
    recorded.is_some_and(|recorded| Some(recorded) == sha)
}

impl Shared {
    /// `delivery_list` — the ordinary records this native caller may
    /// read, oldest dispatch first.
    ///
    /// Strict native inputs only: a board/hosted relay proof is refused
    /// here (this method has no acknowledged relay contract). The
    /// caller's current project scope and private-job denials are applied
    /// before any filter or valid-value decision, and re-proved before the
    /// answer is returned. A proven operator keeps full ordinary access.
    pub(super) fn rpc_delivery_list(&self, params: &Value, peer_pid: u32) -> Result<Value> {
        reject_delivery_fields(
            params,
            &["issues", "issue", "states", "projects", "open"],
            "delivery_list",
        )?;
        let scope = self.project_scope(peer_pid, "delivery list")?;
        let denials = if scope.is_some() {
            Some(self.private_job_denials_for_read(params, None, None, peer_pid)?)
        } else {
            None
        };
        let answer = self.delivery_list_answer(params, false, &scope, denials.as_ref())?;
        if self.project_scope(peer_pid, "delivery list")? != scope {
            return Err(Error::rejected(
                "delivery list refused: reader access changed",
            ));
        }
        if let Some(previous) = denials.as_ref() {
            if self.private_job_denials_for_read(params, None, None, peer_pid)? != *previous {
                return Err(Error::rejected(
                    "delivery list refused: reader access changed",
                ));
            }
        }
        Ok(answer)
    }

    /// The projection shared by the native list and operator recovery.
    /// Scope is applied to the loaded records before any user filter, so
    /// a filter cannot probe a project the reader may not see.
    fn delivery_list_answer(
        &self,
        params: &Value,
        include_legacy: bool,
        scope: &Option<super::identity::ProjectScope>,
        denials: Option<&store::PrivateJobDenials>,
    ) -> Result<Value> {
        let mut issues = optional_strs(params, "issues")?;
        if let Some(one) = optional_str(params, "issue") {
            issues.push(one.to_string());
        }
        let states = optional_strs(params, "states")?;
        check_values("states", &states, &State::all_str())?;
        let projects = optional_strs(params, "projects")?;
        let open = params.get("open").and_then(Value::as_bool) == Some(true);
        let mut rows: Vec<Record> = delivery::load(&self.state_dir)?
            .into_values()
            .filter(|r| include_legacy || r.origin.is_verified_ordinary())
            // A record names the project it belongs to, so that exact
            // project must be readable: an issue id alone is not enough when
            // the tracker holds the id in more than one project.
            .filter(|r| scope_allows_delivery(scope, &r.issue, &r.project))
            .filter(|r| denials.is_none_or(|denied| !denied.issues.contains(&r.issue)))
            .filter(|r| issues.is_empty() || issues.contains(&r.issue))
            .collect();
        if !projects.is_empty() {
            // The valid set: the tracker's project keys plus whatever
            // projects live records carry — a project deleted from the
            // tracker still names its rows, and a name in neither is
            // an unknown value (the grammar's error), not an empty page.
            // A scoped reader sees only the projects of rows it may read,
            // so the refusal cannot list a hidden project.
            let mut valid: std::collections::BTreeSet<String> =
                rows.iter().map(|r| r.project.clone()).collect();
            if scope.is_none() {
                if let Ok(dir) = self.pm_dir() {
                    if let Ok(list) = issue::project::list(&dir) {
                        valid.extend(list.into_iter().map(|p| p.key));
                    }
                }
            }
            let refs: Vec<&str> = valid.iter().map(String::as_str).collect();
            check_values("projects", &projects, &refs)?;
        }
        rows.retain(|r| projects.is_empty() || projects.contains(&r.project));
        rows.retain(|r| states.is_empty() || states.iter().any(|s| s == r.state.as_str()));
        rows.retain(|r| !open || !r.state.terminal());
        rows.sort_by_key(|r| r.dispatched_at);
        // CAD-446: the tracker whose project remotes this daemon checks
        // PRs against — the board's unattended sync checks the same one.
        Ok(json!({
            "records": rows.iter().map(Record::to_json).collect::<Vec<_>>(),
            "pm_dir": self.pm_dir().ok(),
        }))
    }
    /// Compare completed native dispatches with their exact private ledger
    /// results. This is read-only: an absent or stale sidecar must not be
    /// mistaken for a running delivery, and a read never retries publication.
    pub(super) fn unavailable_private_completions<'a>(
        &self,
        jobs: impl IntoIterator<Item = &'a str>,
        all: &BTreeMap<String, private::PrivateDelivery>,
    ) -> Result<BTreeSet<String>> {
        let mut unavailable = BTreeSet::new();
        for job in jobs {
            for task in self.store.tasks_for_job(job)? {
                for message in self.store.task_dispatch_messages(&task.id)? {
                    if message.state != "completed" {
                        continue;
                    }
                    let verified = self
                        .expected_private_dispatch_result(job, &task, &message)
                        .ok()
                        .and_then(|(origin, expected)| {
                            all.get(&origin.delivery_id()).map(|delivery| {
                                let recorded = &delivery.origin;
                                let same_origin = recorded.job == origin.job
                                    && recorded.task == origin.task
                                    && recorded.revision == origin.revision
                                    && recorded.dispatch == origin.dispatch
                                    && recorded.issue == origin.issue
                                    && recorded.project == origin.project
                                    && recorded.owner_org == origin.owner_org
                                    && recorded.owner_sub == origin.owner_sub;
                                same_origin
                                    && delivery.state == private::PrivateState::Completed
                                    && delivery.results.len() == 1
                                    && delivery.result(&message.id).is_some_and(|result| {
                                        result.message == expected.message
                                            && result.revision == expected.revision
                                            && result.sha == expected.sha
                                            && result.body == expected.body
                                            && result.digest == expected.digest
                                    })
                            })
                        })
                        .unwrap_or(false);
                    if !verified {
                        unavailable.insert(message.id);
                    }
                }
            }
        }
        Ok(unavailable)
    }

    /// `delivery_private_list` — the private job deliveries the proven
    /// operator may see. An agent connection sees nothing. A member reads
    /// their own private deliveries through the additive
    /// `member_job_list.private_deliveries` projection after its signed
    /// envelope, live authority and project proofs; there is no owner
    /// delivery RPC over a board relay.
    pub(super) fn rpc_delivery_private_list(&self, params: &Value, peer_pid: u32) -> Result<Value> {
        reject_delivery_fields(params, &["issue"], "delivery_private_list")?;
        let reader = match self.agent_caller(peer_pid, "private delivery list")? {
            AgentCaller::Operator => private::Reader::Operator,
            AgentCaller::Agent(_) => private::Reader::Other,
        };
        self.private_delivery_list(params, reader)
    }

    /// The scoped private projection. A reader that is neither the exact
    /// owner nor the operator receives an empty list — no row, count or
    /// id.
    pub(super) fn private_delivery_list(
        &self,
        params: &Value,
        reader: private::Reader<'_>,
    ) -> Result<Value> {
        if reader == private::Reader::Other {
            // Nonowners cannot observe whether the private sidecar exists,
            // parses, or is writable.
            return Ok(json!({"deliveries": []}));
        }
        let issue = optional_str(params, "issue");
        let all = private::load(&self.state_dir)?;
        let mut jobs = Vec::new();
        for job in self.store.job_task_summary(Some(false))?.lists.into_keys() {
            if !self.store.assist_job_has_request(&job)? {
                continue;
            }
            if let private::Reader::Owner { org, sub } = reader {
                if !self
                    .store
                    .assist_job_owner(&job)?
                    .is_some_and(|owner| owner.0 == org && owner.1 == sub)
                {
                    continue;
                }
            }
            if let Some(wanted) = issue {
                if self.store.job(&job)?.issue_id.as_deref() != Some(wanted) {
                    continue;
                }
            }
            jobs.push(job);
        }
        let mut unavailable =
            self.unavailable_private_completions(jobs.iter().map(String::as_str), &all)?;
        let readable = private::readable(&all, reader);
        for delivery in &readable {
            if issue.is_some_and(|i| delivery.origin.issue != i) {
                continue;
            }
            let unproved = match delivery.state {
                private::PrivateState::Completed => {
                    self.verify_private_delivery_origin(delivery).is_err()
                }
                private::PrivateState::Running => {
                    self.verify_private_running_origin(delivery).is_err()
                }
                _ => false,
            };
            if unproved {
                unavailable.insert(delivery.origin.dispatch.clone());
            }
        }
        let rows: Vec<Value> = readable
            .into_iter()
            .filter(|d| issue.is_none_or(|i| d.origin.issue == i))
            // An operator may inspect an unproved completed record for
            // recovery; a stale running row must not masquerade as progress.
            .filter(|d| {
                !unavailable.contains(&d.origin.dispatch)
                    || (reader == private::Reader::Operator
                        && d.state == private::PrivateState::Completed)
            })
            .map(|d| d.to_json())
            .collect();
        Ok(json!({
            "deliveries": rows,
            "private_deliveries_state": if unavailable.is_empty() { "available" } else { "unavailable" },
        }))
    }

    /// `delivery_legacy_list` — the proven local operator's recovery view
    /// of records whose provenance is not verified. Strict local payload;
    /// a board process cannot reach it, and the shared `delivery_list`
    /// never serves legacy rows.
    pub(super) fn rpc_delivery_legacy_list(&self, params: &Value, peer_pid: u32) -> Result<Value> {
        reject_delivery_fields(
            params,
            &["issues", "issue", "states", "projects", "open"],
            "delivery_legacy_list",
        )?;
        self.operator_connection("delivery legacy list", params, peer_pid)?;
        // A proven operator has full scope (`None`) and needs no private
        // denials; legacy recovery is its own strictly local read.
        self.delivery_list_answer(params, true, &None, None)
    }

    /// `delivery_private_reconcile` — retry private-ledger recovery from
    /// native rows only. Proven local operator; strict payload. Re-opens
    /// a missing entry and appends the exact completed result; never
    /// reruns a task or writes a shared effect.
    pub(super) fn rpc_delivery_private_reconcile(
        &self,
        params: &Value,
        peer_pid: u32,
    ) -> Result<Value> {
        reject_delivery_fields(params, &["job"], "delivery_private_reconcile")?;
        self.operator_connection("delivery private reconcile", params, peer_pid)?;
        self.reconcile_private_deliveries(optional_str(params, "job"))
    }

    /// `delivery_publish_reconcile` — operator recovery for one pending
    /// publication attempt. Strict payload; proven local operator only.
    pub(super) fn rpc_delivery_publish_reconcile(
        &self,
        params: &Value,
        peer_pid: u32,
    ) -> Result<Value> {
        reject_delivery_fields(
            params,
            &["delivery", "attempt"],
            "delivery_publish_reconcile",
        )?;
        self.operator_connection("delivery publish reconcile", params, peer_pid)?;
        // Serialize the native ownership proof with supported request
        // promotion/binding changes until the shared tracker effect settles.
        let _provenance = self
            .app_screen
            .member_job_lock
            .read()
            .map_err(|_| Error::internal("publication provenance lock poisoned"))?;
        let delivery_id = required_str(params, "delivery")?;
        let all = private::load(&self.state_dir)?;
        let delivery = all.get(delivery_id).ok_or_else(|| {
            Error::rejected("publication reconcile refused: private delivery is not recorded")
        })?;
        self.verify_private_delivery_origin(delivery)?;
        let pm = self.pm()?;
        publication::reconcile(
            &pm,
            &self.state_dir,
            delivery_id,
            required_str(params, "attempt")?,
        )
    }

    /// `delivery_publish` — the proven local operator publishes selected
    /// results of one private job delivery to its bound shared ticket as
    /// one board comment. No board relay or member path inherits this
    /// identity: they have no typed publication principal and are
    /// refused, and a PR target is not representable.
    pub(super) fn rpc_delivery_publish(&self, params: &Value, peer_pid: u32) -> Result<Value> {
        reject_delivery_fields(
            params,
            &["delivery", "issue", "project", "results"],
            "delivery_publish",
        )?;
        self.operator_connection("delivery publish", params, peer_pid)?;
        // Keep the settled owner/request binding stable from reproof through
        // the shared write; promotion takes the same lock before its effects.
        let _provenance = self
            .app_screen
            .member_job_lock
            .read()
            .map_err(|_| Error::internal("publication provenance lock poisoned"))?;
        let delivery_id = required_str(params, "delivery")?;
        let issue = required_str(params, "issue")?;
        let project = required_str(params, "project")?;
        let results = optional_strs(params, "results")?;
        let all = private::load(&self.state_dir)?;
        let delivery = all.get(delivery_id).ok_or_else(|| {
            Error::rejected("publication refused: private delivery is not recorded")
        })?;
        self.verify_private_delivery_origin(delivery)?;
        let pm = self.pm()?;
        let request = publication::PublicationRequest {
            delivery_id: delivery_id.to_string(),
            issue: issue.to_string(),
            project: project.to_string(),
            results,
        };
        let grant = publication::authorize(
            &pm,
            delivery,
            &request,
            &publication::VerifiedPublisher::operator(),
        )?;
        let receipt = publication::publish(&pm, &self.state_dir, &grant)?;
        Ok(json!({"delivery": grant.delivery_id, "published": receipt}))
    }

    /// `delivery_observe` — the operator's process reports what GitHub
    /// shows for a ticket's PR. A head that moved after review re-enters
    /// review; the answer's `disable_auto` asks the process to turn off
    /// auto-merge set for a head nobody approved.
    pub(super) fn rpc_delivery_observe(
        self: &Arc<Self>,
        params: &Value,
        peer_pid: u32,
    ) -> Result<Value> {
        self.operator_connection("delivery observe", params, peer_pid)?;
        let id = required_str(params, "issue")?;
        let head = store::check_commit_sha(required_str(params, "head")?)?;
        let pr_state = required_str(params, "pr_state")?;
        if !matches!(pr_state, "OPEN" | "MERGED" | "CLOSED") {
            return Err(Error::rejected(format!(
                "pr_state is OPEN, MERGED or CLOSED, not '{pr_state}'"
            )));
        }
        let flag = |f: &str| params.get(f).and_then(Value::as_bool).unwrap_or(false);
        let count = |f: &str| params.get(f).and_then(Value::as_u64).unwrap_or(0);
        let obs = Observed {
            head: head.clone(),
            pr_state: pr_state.to_string(),
            ci_green: flag("ci_green"),
            auto_merge: flag("auto_merge"),
            additions: count("additions"),
            deletions: count("deletions"),
            files: count("files"),
            at: now(),
            // CAD-564: absent means "the caller did not stamp it" —
            // treat the read as fresh (now), so an older cadence's
            // sync still sees post-review head moves; only a read
            // demonstrably begun before `head_at` is stale.
            read_at: params["read_at"].as_i64().unwrap_or_else(now),
        };
        let pm = self.pm()?;
        let grant_guard = self
            .unattended_lock
            .read()
            .unwrap_or_else(|e| e.into_inner());
        let guard = self.delivery_lock.lock().unwrap_or_else(|e| e.into_inner());
        let mut all = delivery::load(&self.state_dir)?;
        // CAD-362: pair-precision history for any re-route below — only
        // verified ordinary records (CAD-2215).
        let history: Vec<Record> = all
            .values()
            .filter(|r| r.origin.is_verified_ordinary())
            .cloned()
            .collect();
        let hist: Vec<&Record> = history.iter().collect();
        let rec = all.get_mut(id).ok_or_else(|| not_in_loop(id))?;
        self.require_ordinary(rec, "an observation")?;
        let before = rec.state;
        // CAD-776: readiness before this observation — the wake fires
        // on the transition into merge-ready, never on merely being
        // there.
        let was_ready = rec.merge_ready();
        let mut moved = rec.head.as_deref() != Some(head.as_str());
        // CAD-564: an observation whose read began before the record's
        // last head change (the done report's `head_at`) saw the head
        // that change recorded — applied after it, it is not a
        // post-review move and never rewinds the review.
        if moved && obs.read_at < rec.head_at {
            moved = false;
        }
        if !rec.state.terminal() {
            match pr_state {
                "MERGED" => rec.enter(State::Merged, obs.at),
                "CLOSED" => rec.enter(State::Closed, obs.at),
                _ if moved
                    && matches!(
                        rec.state,
                        State::Reviewing | State::Passed | State::Ready | State::Enqueued
                    ) =>
                {
                    rec.head = Some(head.clone());
                    rec.head_at = now();
                    self.review_moved_head(&pm, rec, &hist)?;
                    let _ = issue::write::add_comment(
                        &pm,
                        id,
                        &format!(
                            "The PR head moved to {head} after review ({}) — back to review.",
                            before.as_str()
                        ),
                        Some(DAEMON_ALIAS),
                        Some("review"),
                        None,
                        DAEMON_ALIAS,
                    );
                }
                _ => {}
            }
        }
        let was_disable = rec.disable_auto;
        rec.observed = Some(obs);
        if matches!(rec.state, State::Ready | State::Enqueued)
            && (rec.ready_evidence.is_some() || rec.state == State::Ready)
        {
            let readiness = match (rec.pr.as_deref(), rec.outcome_report.as_deref()) {
                (Some(pr), Some(report)) => {
                    delivery_requirements_rpc::routine_readiness(self, id, pr, &head, report)
                        .unwrap_or(RoutineReadiness::NotRoutine)
                }
                _ => RoutineReadiness::NotRoutine,
            };
            match readiness {
                RoutineReadiness::Ready(evidence) => {
                    apply_routine_ready_observation(rec, evidence, was_disable, now());
                }
                RoutineReadiness::Waiting => {
                    rec.ready_binding = None;
                    rec.ready_evidence = None;
                    rec.enter(State::Working, now());
                }
                RoutineReadiness::NotRoutine => {
                    rec.ready_binding = None;
                    rec.ready_evidence = None;
                    rec.enter(State::Working, now());
                    self.start_review(&pm, rec, &hist)?;
                }
            }
        }
        let (unattended_authorized, unattended_refusal) =
            match self.try_unattended_enqueue(&pm, rec) {
                Ok(authorized) => (authorized, None),
                Err(error) => {
                    let reason = error.to_string();
                    if !rec.unattended_hold || rec.note.as_deref() != Some(reason.as_str()) {
                        self.store.event_public(
                            store::APPROVAL_STREAM,
                            "unattended_landing_held",
                            json!({"issue": id, "head": rec.head, "reason": reason}),
                        )?;
                    }
                    rec.unattended_hold = true;
                    rec.note = Some(reason.clone());
                    (false, Some(reason))
                }
            };
        // Preserve an authorized pending request without calling it Enqueued.
        let routine_approved = rec.state == State::Enqueued
            && rec
                .ready_evidence
                .as_ref()
                .zip(rec.ready_binding.as_ref())
                .is_some_and(|(e, b)| {
                    e.repo == b.repo
                        && e.pr == b.pr
                        && e.head == b.head
                        && e.base == b.base
                        && e.policy_digest == b.policy_digest
                        && e.ci_run_id == b.ci_run_id
                        && e.ci_run_url == b.ci_run_url
                        && e.outcome_report == b.outcome_report
                        && e.head == head
                });
        let approved = (rec.state == State::Enqueued
            && (rec.passed_sha() == Some(head.as_str()) || routine_approved))
            || (unattended_authorized && rec.passed_sha() == Some(head.as_str()));
        rec.disable_auto = rec.observed.as_ref().is_some_and(|o| o.auto_merge)
            && !approved
            && rec.state != State::Merged;
        // CAD-776: count the transition into merge-ready here, under
        // `delivery_lock`, so the epoch persists atomically with the
        // observation that caused it — every later wake attempt reads
        // the same saved key.
        rec.advance_ready_epoch(was_ready);
        let mut out = json!({
            "issue": id, "state": rec.state.as_str(), "was": before.as_str(),
            "disable_auto": rec.disable_auto, "merge_ready": rec.merge_ready(),
        });
        if let Some(reason) = unattended_refusal {
            out["unattended_refusal"] = json!(reason);
        }
        // CAD-449: only the transition into `merged` settles the ticket's
        // status. The record's `merged` is the once-guard: a replay, a
        // second sync or a ticket reopened after its merge finds it
        // merged already and writes nothing. The tracker write comes
        // first — if the save then fails, the next sync transitions
        // again and finds the ticket done (`kept`).
        let mut notices = Vec::new();
        // CAD-445 + CAD-449: `wake_lock` is held from before the done
        // write until the loop-end wake records the dependents it named,
        // so the router's blocker-done pass cannot wake them a second time.
        let merging = before != State::Merged && rec.state == State::Merged;
        let wake_guard = merging.then(|| self.wake_lock.lock().unwrap_or_else(|e| e.into_inner()));
        if merging {
            let done = self.settle_merge(&pm, rec, before, &head, &mut notices);
            out["ticket"] = serde_json::to_value(&done).unwrap_or(Value::Null);
            rec.ticket_done = Some(done);
        }
        // CAD-445: a loop that just ended wakes the master once — after
        // the ticket's status is settled, so the wake reads it done.
        let ended = (before != rec.state).then(|| rec.clone());
        delivery::save(&self.state_dir, &all)?;
        drop(guard);
        drop(grant_guard);
        // The wake first: it releases `wake_lock`, which a comment waiting
        // on the tracker lock must not hold.
        if let Some(rec) = ended {
            self.wake_on_delivery_end(&rec, wake_guard);
        } else {
            drop(wake_guard);
        }
        // CAD-776: the observation made the delivery merge-ready — one
        // durable hint to the master per readiness streak. A loop that
        // just ended is terminal, never merge-ready, so the two wakes
        // cannot fire together. The key comes from the saved record
        // alone, so concurrent observers converge on it.
        if let Some(ready) = all
            .get(id)
            .filter(|r| r.merge_ready() && r.state != State::Enqueued && !r.unattended_hold)
        {
            self.wake_on_merge_ready(ready);
        }
        self.post_notices(&pm, notices);
        if rec_state_changed(&out, was_disable) {
            let _ = self
                .store
                .event_public(DAEMON_ALIAS, "delivery_observed", out.clone());
            self.wake();
        }
        Ok(out)
    }

    /// CAD-449, the router pass: a merged loop whose ticket is not
    /// settled — `pending` (the tracker write failed: busy, a failing
    /// hook) gets two retries, with a retained known status; `refused`
    /// becomes `kept` once the
    /// operator set the status by hand. Answers how many records moved.
    pub(super) fn settle_ticket_done(&self) -> Result<usize> {
        let _grant = self
            .unattended_lock
            .read()
            .unwrap_or_else(|e| e.into_inner());
        let (moved, notices, pm) = {
            let _g = self.delivery_lock.lock().unwrap_or_else(|e| e.into_inner());
            let mut all = delivery::load(&self.state_dir)?;
            let open: Vec<String> = all
                .values()
                .filter(|r| r.state == State::Merged)
                .filter(|r| r.ticket_done.as_ref().is_some_and(|d| d.open().is_some()))
                .map(|r| r.issue.clone())
                .collect();
            if open.is_empty() {
                return Ok(0);
            }
            let pm = self.pm()?;
            let mut notices = Vec::new();
            let mut moved = 0;
            #[cfg(feature = "test-seam")]
            let mut saved_second_retries = Vec::new();
            for id in open {
                let Some(rec) = all.get_mut(&id) else {
                    continue;
                };
                if let Err(error) = self.require_ordinary(rec, "a merged-ticket settlement") {
                    tracing::warn!("delivery settlement, {id}: {error}");
                    continue;
                }
                let next = match rec.ticket_done.clone() {
                    Some(TicketDone::Pending {
                        why,
                        from,
                        attempts,
                    }) => {
                        // Only while the status is still what it was at
                        // the merge: a status set by hand since (the
                        // `merged_not_done` row sends the operator here)
                        // is the operator's decision, never overwritten.
                        let Some(from) = from else {
                            notices.push(Notice {
                                issue: id.clone(),
                                comment: None,
                                kind: "ticket_done_refused",
                                payload: json!({"issue": id, "why": "status at merge unknown"}),
                            });
                            rec.ticket_done = Some(TicketDone::Refused {
                                why: format!(
                                    "the done write failed ({why}) and the status at the \
                                     merge is unknown — the operator sets it"
                                ),
                            });
                            moved += 1;
                            continue;
                        };
                        if attempts >= delivery::MAX_DONE_ATTEMPTS {
                            rec.ticket_done = Some(TicketDone::Refused {
                                why: format!(
                                    "the done write failed after {} attempts ({why}) — the operator sets it",
                                    delivery::MAX_DONE_ATTEMPTS
                                ),
                            });
                            moved += 1;
                            continue;
                        }
                        let head = rec.observed.as_ref().map(|o| o.head.clone());
                        let refusal = match self
                            .unattended_merge_done_refusal(rec, head.as_deref().unwrap_or_default())
                        {
                            Ok(refusal) => refusal,
                            Err(error) => Some(format!(
                                "the unattended merge could not be checked: {error}"
                            )),
                        };
                        if let Some(why) = refusal {
                            notices.push(Notice {
                                issue: id.clone(),
                                comment: None,
                                kind: "ticket_done_refused",
                                payload: json!({"issue": id, "why": why}),
                            });
                            rec.ticket_done = Some(TicketDone::Refused { why });
                            moved += 1;
                            continue;
                        }
                        let mut mine = Vec::new();
                        let mut next = self.mark_ticket_done(
                            &pm,
                            rec,
                            &head.unwrap_or_default(),
                            Some(&from),
                            &mut mine,
                        );
                        // Persist the failure count even when its reason
                        // is unchanged; do not repeat the same notice.
                        if let TicketDone::Pending {
                            attempts: next_attempts,
                            ..
                        } = &mut next
                        {
                            *next_attempts = attempts.max(1).saturating_add(1);
                            if matches!(&next, TicketDone::Pending { why: now, .. } if *now == why)
                            {
                                mine.clear();
                            }
                            if attempts.max(1).saturating_add(1) >= delivery::MAX_DONE_ATTEMPTS {
                                let failure = next.open().unwrap_or_default();
                                let reason = format!(
                                    "the done write failed after {} attempts ({failure}) — the operator sets it",
                                    delivery::MAX_DONE_ATTEMPTS
                                );
                                mine.push(Notice {
                                    issue: id.clone(),
                                    comment: Some(reason.clone()),
                                    kind: "ticket_done_refused",
                                    payload: json!({"issue": id, "why": reason}),
                                });
                                next = TicketDone::Refused { why: reason };
                            }
                        }
                        let comment = match &next {
                            TicketDone::Marked { .. } => Some(format!(
                                "{id} marked done after a retry (the first write failed: {why})."
                            )),
                            TicketDone::Kept { status }
                                if status != "done" && status != "dropped" =>
                            {
                                Some(format!(
                                    "{id} was not marked done: its status was set to {status} \
                                     by hand after the merge (it was {from}); left as it is."
                                ))
                            }
                            _ => None,
                        };
                        if let Some(text) = comment {
                            notices.push(Notice {
                                issue: id.clone(),
                                comment: Some(text),
                                kind: "ticket_done_retried",
                                payload: json!({"issue": id, "why": why, "outcome": next}),
                            });
                        }
                        notices.extend(mine);
                        next
                    }
                    Some(TicketDone::Refused { .. }) => {
                        match issue::board::find_issue(&pm.dir, &id) {
                            Ok(t) if matches!(t.front.status.as_str(), "done" | "dropped") => {
                                TicketDone::Kept {
                                    status: t.front.status.clone(),
                                }
                            }
                            _ => continue,
                        }
                    }
                    _ => continue,
                };
                rec.ticket_done = Some(next);
                #[cfg(feature = "test-seam")]
                if matches!(
                    rec.ticket_done.as_ref(),
                    Some(TicketDone::Pending { attempts: 2, .. })
                ) {
                    saved_second_retries.push(id.clone());
                }
                moved += 1;
            }
            if moved > 0 {
                delivery::save(&self.state_dir, &all)?;
            }
            #[cfg(feature = "test-seam")]
            if let Some(pause) = &self.test_hooks.after_done_retry_saved {
                for id in saved_second_retries {
                    pause(&id);
                }
            }
            (moved, notices, pm)
        };
        self.post_notices(&pm, notices);
        if moved > 0 {
            self.wake();
        }
        Ok(moved)
    }

    /// CAD-449: the operator's process just saw `rec`'s PR merged at
    /// `head` (the record left `before` for `merged`). The ticket becomes
    /// `done` when the merge is the reviewed one — see
    /// [`Self::merge_done_refusal`] — else it is `refused` and a ticket
    /// comment says why. Runs under `delivery_lock`; what to tell goes to
    /// `notices`, posted after the lock is released.
    fn settle_merge(
        &self,
        pm: &Pm,
        rec: &Record,
        before: State,
        head: &str,
        notices: &mut Vec<Notice>,
    ) -> TicketDone {
        let refused = match self.merge_done_refusal(pm, rec, before, head) {
            Ok(r) => r,
            Err(e) => Some(format!("the merge could not be checked: {e}")),
        };
        let Some(why) = refused else {
            return self.mark_ticket_done(pm, rec, head, None, notices);
        };
        let pr_ref = rec_pr_ref(rec);
        let id = &rec.issue;
        notices.push(Notice {
            issue: id.clone(),
            comment: Some(format!(
                "{pr_ref} merged at {head}, but {id} was not marked done: {why}. \
                 The operator sets its status."
            )),
            kind: "ticket_done_refused",
            payload: json!({"issue": id, "pr": pr_ref, "head": head, "why": why}),
        });
        TicketDone::Refused { why }
    }

    /// The tracker write for a reviewed merge: `marked`, `kept` (already
    /// done or dropped, or — with `expect` — no longer that status) or
    /// `pending` (the write failed; retried by the router pass while the
    /// status is still what it was). The commit's `Actor:` names the observer and the
    /// delivery. Never waits for the tracker lock.
    fn mark_ticket_done(
        &self,
        pm: &Pm,
        rec: &Record,
        head: &str,
        expect: Option<&str>,
        notices: &mut Vec<Notice>,
    ) -> TicketDone {
        let id = &rec.issue;
        let pr_ref = rec_pr_ref(rec);
        let actor = format!("operator (delivery {pr_ref})");
        let why = format!("{pr_ref} merged at {head}");
        // CAD-1609: the close writes ONE issue.md, so the lock is
        // scoped to it. A crashed writer's leftovers on OTHER paths no
        // longer refuse the close, while leftovers on this ticket still
        // do. The daemon never waits for the lock either way.
        let scoped = crate::issue::write::issue_dir(pm, id)
            .ok()
            .map(|(_, dir)| dir.join("issue.md"));
        let lock = match &scoped {
            Some(path) => pm.try_lock_for_paths(std::slice::from_ref(path)),
            // The ticket's folder is gone: the write below says so.
            None => pm.try_lock(),
        }
        .and_then(|lock| {
            lock.ok_or_else(|| {
                Error::rejected("the tracker is locked by another writer (write lock)")
            })
        });
        let result = match lock {
            Ok(tracker) => {
                // Remote collection has finished. Grant→delivery→tracker:
                // revalidate locally inside the actual status-write snapshot.
                let authority = self.unattended_authorization_for_issue(id).and_then(|run| {
                    if run.is_some_and(|run| now() as f64 >= run.expires_at) {
                        Err(Error::rejected("the bound grant expired before settlement"))
                    } else {
                        Ok(())
                    }
                });
                if let Err(error) = authority {
                    let why = format!(
                        "unattended postmerge verification held: {error}; operator verification is required"
                    );
                    notices.push(Notice {
                        issue: id.clone(),
                        comment: None,
                        kind: "ticket_done_refused",
                        payload: json!({"issue": id, "why": why}),
                    });
                    return TicketDone::Refused { why };
                }
                issue::write::mark_done_on_merge_locked(pm, &tracker, id, &why, &actor, expect)
            }
            Err(error) => Err(issue::write::DoneWriteFailure { error, from: None }),
        };
        match result {
            Ok(None) => {
                notices.push(Notice {
                    issue: id.clone(),
                    comment: None,
                    kind: "ticket_done_on_merge",
                    payload: json!({"issue": id, "pr": pr_ref, "head": head, "actor": actor}),
                });
                TicketDone::Marked { at: now() }
            }
            Ok(Some(status)) => TicketDone::Kept { status },
            Err(e) => {
                #[cfg(feature = "test-seam")]
                if let Some(pause) = &self.test_hooks.after_done_write_failure {
                    pause();
                }
                let why = e.to_string();
                notices.push(Notice {
                    issue: id.clone(),
                    comment: Some(format!(
                        "{pr_ref} merged at {head}, but marking {id} done failed: {why}. \
                         The daemon allows two retries; the operator can set its status."
                    )),
                    kind: "ticket_done_pending",
                    payload: json!({"issue": id, "pr": pr_ref, "head": head, "why": why}),
                });
                // Never re-read after releasing the transaction lock:
                // that would adopt an intervening writer's decision.
                // A busy retry may retain its already captured expect.
                let from = e.from.or_else(|| expect.map(str::to_string));
                if from.is_none() {
                    let reason = format!(
                        "the done write failed ({why}) before its status was read under lock — the operator sets it"
                    );
                    notices.pop();
                    notices.push(Notice {
                        issue: id.clone(),
                        comment: None,
                        kind: "ticket_done_refused",
                        payload: json!({"issue": id, "why": reason}),
                    });
                    TicketDone::Refused { why: reason }
                } else {
                    TicketDone::Pending {
                        why,
                        from,
                        attempts: 1,
                    }
                }
            }
        }
    }

    /// Post what [`Self::settle_merge`] had to tell, outside
    /// `delivery_lock`: a comment waits for the tracker lock like any
    /// writer, and must not hold the loop up while it does.
    fn post_notices(&self, pm: &Pm, notices: Vec<Notice>) {
        for n in notices {
            // A write that failed on a busy tracker would wait out the
            // same lock here; the Needs-you row and the event carry it,
            // and the retry that settles it comments then.
            let busy = matches!(n.kind, "ticket_done_pending" | "ticket_done_refused")
                && !matches!(pm.lock_state(), issue::LockState::Free);
            if let Some(text) = n.comment.as_ref().filter(|_| !busy) {
                let _ = issue::write::add_comment(
                    pm,
                    &n.issue,
                    text,
                    Some(DAEMON_ALIAS),
                    Some("review"),
                    None,
                    DAEMON_ALIAS,
                );
            }
            let _ = self.store.event_public(DAEMON_ALIAS, n.kind, n.payload);
        }
    }

    /// Why a merge observed for `rec` does not mark its ticket done, if
    /// it does not. Allowlist: the loop stood on a PASS (`passed` or
    /// `enqueued` before the merge — never a review in progress, an
    /// escalation or an unstaffed review); the merged head is the
    /// PASSed sha; the PR is in the project's own repos (the check a
    /// done report passes, run again now); and the PASS is one
    /// `report_verdict` recorded — the store's [`store::VERDICT_STREAM`]
    /// holds that verdict, sha, reviewer and report, written from the
    /// identity the daemon derived from the reviewer's connection. The
    /// record is never trusted on its own: `delivery.json` and the
    /// tracker are files, and neither carries the daemon's statement.
    fn merge_done_refusal(
        &self,
        pm: &Pm,
        rec: &Record,
        before: State,
        head: &str,
    ) -> Result<Option<String>> {
        if !matches!(before, State::Passed | State::Enqueued) {
            return Ok(Some(format!(
                "the loop was {} when it merged, not passed or enqueued",
                before.as_str()
            )));
        }
        let Some(v) = rec.verdict.as_ref().filter(|v| v.verdict == "pass") else {
            return Ok(Some("no PASS verdict stands".to_string()));
        };
        if v.sha != head {
            return Ok(Some(format!(
                "the merged head {head} is not the reviewed {}",
                v.sha
            )));
        }
        let Some(pr) = rec.pr.as_deref() else {
            return Ok(Some("the loop records no PR".to_string()));
        };
        match self.pr_admission(pm, rec, pr, head, &[])? {
            PrAdmission::Refused(why) => return Ok(Some(format!("the PR {why}"))),
            PrAdmission::Admitted(_) => {}
        }
        if !self
            .store
            .verdict_recorded(&rec.issue, "pass", head, &v.reviewer, &v.report)?
        {
            return Ok(Some(format!(
                "the daemon recorded no PASS by {} for {head} ({})",
                v.reviewer, v.report
            )));
        }
        if let Some(why) = self.unattended_merge_done_refusal(rec, head)? {
            return Ok(Some(why));
        }
        Ok(None)
    }

    /// `delivery_merge` — the operator's merge decision, in phases run
    /// by `cadence delivery merge` from the operator's process:
    /// `authorize` (a PASS stands), `check` (and GitHub shows that head
    /// open and green — answers the PR and the sha to pin), `enqueued`
    /// (the operator's `gh` enqueued it pinned to `sha`).
    pub(super) fn rpc_delivery_merge(&self, params: &Value, peer_pid: u32) -> Result<Value> {
        self.operator_connection("delivery merge", params, peer_pid)?;
        let id = required_str(params, "issue")?;
        let phase = required_str(params, "phase")?;
        let _g = self.delivery_lock.lock().unwrap_or_else(|e| e.into_inner());
        let mut all = delivery::load(&self.state_dir)?;
        let rec = all.get_mut(id).ok_or_else(|| not_in_loop(id))?;
        self.require_ordinary(rec, "a merge decision")?;
        if !matches!(rec.state, State::Passed | State::Ready) {
            return Err(Error::rejected(format!(
                "{id} has no standing PASS or routine readiness to merge (it is {})",
                rec.state.as_str()
            )));
        }
        let sha = if rec.state == State::Ready {
            if !rec.merge_ready() {
                return Err(Error::rejected(format!(
                    "{id} routine readiness is stale; sync and retry"
                )));
            }
            rec.ready_evidence
                .as_ref()
                .map(|e| e.head.clone())
                .unwrap_or_default()
        } else {
            rec.passed_sha().unwrap_or_default().to_string()
        };
        let pr = rec.pr.clone().unwrap_or_default();
        if rec.state == State::Ready && phase != "authorize" {
            return Err(Error::rejected(format!(
                "{id} routine readiness must be revalidated by delivery_approve"
            )));
        }
        match phase {
            "authorize" => Ok(json!({"issue": id, "sha": sha, "pr": pr})),
            "check" | "enqueued" => {
                if !rec.merge_ready() {
                    let why = match &rec.observed {
                        None => "GitHub has not been read for it yet".to_string(),
                        Some(o) if o.head != sha => {
                            format!("the PR head is {}, not the reviewed {sha}", o.head)
                        }
                        Some(o) if o.pr_state != "OPEN" => format!("the PR is {}", o.pr_state),
                        Some(_) => "its CI is not green".to_string(),
                    };
                    return Err(Error::rejected(format!(
                        "{id} is not ready to merge: {why}"
                    )));
                }
                // CAD-1561: the retained check/enqueued phases share the
                // requirements classifier's authoritative current-target
                // admission — a standing PASS on a base that is neither
                // the repository default nor the approved
                // `integration_branch` refuses here exactly as
                // `delivery_approve` refuses it.
                delivery_requirements_rpc::classify(
                    self,
                    &json!({"issue": id, "pr": pr, "head": sha}),
                )
                .map_err(|_| {
                    Error::rejected(
                        "current profile requirements could not be verified; the merge was not enqueued",
                    )
                })?;
                if phase == "check" {
                    return Ok(json!({"issue": id, "sha": sha, "pr": pr}));
                }
                if optional_str(params, "sha") != Some(sha.as_str()) {
                    return Err(Error::rejected(format!(
                        "{id}'s reviewed head is {sha} — the enqueue must be pinned to it"
                    )));
                }
                rec.enter(State::Enqueued, now());
                rec.unattended_hold = false;
                let out = rec.to_json();
                delivery::save(&self.state_dir, &all)?;
                if let Ok(pm) = self.pm() {
                    let _ = issue::write::add_comment(
                        &pm,
                        id,
                        &format!("Merge enqueued by the operator: {pr}, pinned to {sha}."),
                        Some("operator"),
                        Some("review"),
                        None,
                        "operator",
                    );
                }
                let _ = self.store.event_public(
                    DAEMON_ALIAS,
                    "merge_enqueued",
                    json!({"issue": id, "sha": sha, "pr": pr}),
                );
                self.wake();
                Ok(out)
            }
            other => Err(Error::rejected(format!(
                "phase is authorize, check or enqueued, not '{other}'"
            ))),
        }
    }

    /// `delivery_approve` (CAD-140) — the operator's merge approval as
    /// one single-writer transaction under `delivery_lock`: re-read the
    /// PR, compare-and-swap the shown head against the live one,
    /// record the approval object, and enqueue pinned to it. `sha` is
    /// REQUIRED — the head the approval was made against; a moved head
    /// voids the decision (`head_moved`) before anything is recorded.
    /// The approval carries the deciding actor (`request_actor`,
    /// attribution only — authority is this connection). Neither the
    /// board nor the CLI shells `gh` for a merge anymore; the daemon
    /// shells it only here, bound to the recorded approval. A refused
    /// approval writes nothing: no record, no observation, no enqueue.
    pub(super) fn rpc_delivery_approve(
        self: &Arc<Self>,
        params: &Value,
        peer_pid: u32,
    ) -> Result<Value> {
        self.operator_connection("delivery approve", params, peer_pid)?;
        let id = required_str(params, "issue")?;
        let want = params
            .get("sha")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .ok_or_else(|| {
                Error::rejected("delivery approve names the approved head: {\"sha\"} is required")
            })?;
        if want.len() != 40
            || !want
                .bytes()
                .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
        {
            return Err(Error::rejected(
                "approved head must be the full 40-character lowercase hexadecimal SHA",
            ));
        }
        let actor = request_actor(params)?;
        // CAD-1218: a board-relayed approval (Publish) answers to the same
        // approver rule as the drawer's Approve, before anything is
        // recorded. The CLI sends no `request_actor` and keeps `operator`.
        let source = if params.get("request_actor").is_some() {
            super::approvals_rpc::approver_source(&self.pm()?.config, &actor)?
        } else {
            actor.clone()
        };
        let _g = self.delivery_lock.lock().unwrap_or_else(|e| e.into_inner());
        let mut all = delivery::load(&self.state_dir)?;
        let rec = all.get_mut(id).ok_or_else(|| not_in_loop(id))?;
        self.require_ordinary(rec, "an approval")?;
        if !matches!(rec.state, State::Passed | State::Ready) {
            return Err(Error::rejected(format!(
                "{id} has no standing PASS or fresh routine readiness to approve (it is {})",
                rec.state.as_str()
            )));
        }
        let routine = rec.state == State::Ready;
        let pr_url = rec.pr.clone().unwrap_or_default();
        let (slug, number) = task_report::parse_pr_url(&pr_url)
            .map_err(|e| Error::rejected(format!("{id} links no pull request ({e})")))?;
        // The compare basis is read fresh, under the lock — whatever
        // this call returns was true now, not at the last sync.
        let read_at = now();
        let gh_bin = self.delivery_gh.to_string_lossy().to_string();
        let view = delivery::pr_view(&gh_bin, &slug, number).map_err(|e| {
            Error::rejected(format!(
                "{id}: reading the PR failed, nothing was approved — {e}"
            ))
        })?;
        let rollup = view["statusCheckRollup"]
            .as_array()
            .cloned()
            .unwrap_or_default();
        let live = view["headRefOid"].as_str().unwrap_or_default().to_string();
        if want != live {
            return Err(Error::invalid(
                "head_moved",
                format!(
                    "{id}: the PR head moved since it was shown (shown {}…, now {}…) — re-review before approving",
                    &want[..12],
                    live.chars().take(12).collect::<String>(),
                ),
            ));
        }
        rec.observed = Some(Observed {
            head: live.clone(),
            pr_state: view["state"].as_str().unwrap_or_default().to_string(),
            ci_green: crate::overview::checks_green_pub(&rollup),
            auto_merge: !view["autoMergeRequest"].is_null(),
            additions: view["additions"].as_u64().unwrap_or(0),
            deletions: view["deletions"].as_u64().unwrap_or(0),
            files: view["changedFiles"].as_u64().unwrap_or(0),
            at: now(),
            read_at,
        });
        if routine {
            let report = rec.outcome_report.as_deref().unwrap_or_default();
            match delivery_requirements_rpc::routine_readiness(self, id, &pr_url, &live, report) {
                Ok(RoutineReadiness::Ready(evidence)) => {
                    let binding = delivery::ReadyBinding {
                        repo: evidence.repo.clone(),
                        pr: evidence.pr,
                        head: evidence.head.clone(),
                        base: evidence.base.clone(),
                        base_ref: evidence.base_ref.clone(),
                        policy_digest: evidence.policy_digest.clone(),
                        ci_run_id: evidence.ci_run_id,
                        ci_run_url: evidence.ci_run_url.clone(),
                        outcome_report: evidence.outcome_report.clone(),
                    };
                    if rec.ready_binding.as_ref() != Some(&binding) {
                        rec.ready_binding = None;
                        rec.ready_evidence = None;
                        rec.enter(State::Working, now());
                        rec.disable_auto = rec.observed.as_ref().is_some_and(|o| o.auto_merge);
                        delivery::save(&self.state_dir, &all)?;
                        self.wake();
                        return Err(Error::rejected(format!(
                            "{id} routine readiness binding changed; refresh and re-authorize"
                        )));
                    }
                    rec.ready_binding = Some(binding);
                    rec.ready_evidence = Some(evidence);
                }
                Ok(RoutineReadiness::Waiting | RoutineReadiness::NotRoutine) | Err(_) => {
                    rec.ready_binding = None;
                    rec.ready_evidence = None;
                    rec.enter(State::Working, now());
                    rec.disable_auto = rec.observed.as_ref().is_some_and(|o| o.auto_merge);
                    delivery::save(&self.state_dir, &all)?;
                    self.wake();
                    return Err(Error::rejected(format!(
                        "{id} routine readiness is stale or incomplete; no merge was approved"
                    )));
                }
            }
        }
        if !routine {
            // CAD-1561: the requirements classifier is the authoritative
            // admission of the CURRENT target under the CURRENT approved
            // policy. It runs for EVERY activation here — an
            // unapproved/removed/malformed policy or a base that is
            // neither the repository default nor the approved
            // `integration_branch` refuses even when no profile floor
            // applies — before the approval is recorded and before `gh`
            // enqueues.
            let request = json!({"issue": id, "pr": pr_url, "head": live});
            let current = delivery_requirements_rpc::classify(self, &request).map_err(|_| {
                Error::rejected(
                    "current profile requirements could not be verified; no merge was approved",
                )
            })?;
            let requirements = &current["requirements"];
            if requirements["activation"] == "active" {
                if requirements["reviews"]
                    .as_u64()
                    .is_none_or(|count| count > 1)
                    || requirements["browser_qa"] == true
                {
                    return Err(Error::rejected(
                        "native approval cannot satisfy current review or Browser QA requirements; use the reviewed-enqueue",
                    ));
                }
                if requirements["full_checks"] == true {
                    let base = current["base"].as_str().ok_or_else(|| {
                        Error::rejected("current profile requirements have no base SHA")
                    })?;
                    let base_ref = current["base_ref"].as_str().ok_or_else(|| {
                        Error::rejected("current profile requirements have no base branch name")
                    })?;
                    if !delivery_requirements_rpc::full_ci_green(self, &slug, number, &live, base, base_ref, false)
                        .map_err(|_| Error::rejected("current required checks or canonical ci.yml run could not be verified; no merge was approved"))?
                    {
                        return Err(Error::rejected("current required checks or canonical ci.yml run are not green; no merge was approved"));
                    }
                }
            }
            // Freshness through the side effects below: the same
            // classification is re-collected and every admission input —
            // head, base commit, base branch, policy digest,
            // requirements — must be identical, so a target or policy
            // that changed while the floors ran still refuses.
            let confirmed = delivery_requirements_rpc::classify(self, &request).map_err(|_| {
                Error::rejected(
                    "profile requirements changed during approval; no merge was approved",
                )
            })?;
            if confirmed["head"] != current["head"]
                || confirmed["base"] != current["base"]
                || confirmed["base_ref"] != current["base_ref"]
                || confirmed["policy_digest"] != current["policy_digest"]
                || confirmed["requirements"] != current["requirements"]
            {
                return Err(Error::rejected(
                    "profile requirements changed during approval; no merge was approved",
                ));
            }
        }
        if !rec.merge_ready() {
            let why = match &rec.observed {
                None => "GitHub has not been read for it yet".to_string(),
                Some(o) if o.pr_state != "OPEN" => format!("the PR is {}", o.pr_state),
                Some(_) => "its CI is not green".to_string(),
            };
            return Err(Error::rejected(format!(
                "{id} is not ready to merge: {why}"
            )));
        }
        let sha = live;
        // The approval object first: a failed enqueue retries cleanly
        // (same evidence dedupes to the same id), and audit never sees
        // a merge without its approval.
        // Approvals are scoped by the lowercase slug (what the board's
        // Approve stores); `gh` keeps the PR link's own case.
        let approval_repo = slug.to_ascii_lowercase();
        let approval = store::NewApproval {
            id: None,
            source: &source,
            action: "merge",
            head_sha: &sha,
            repo: &approval_repo,
            pr: number,
        };
        // CAD-1300: a board Publish (it relays `request_actor`) follows the
        // one-record-per-head rule; the CLI keeps `record_approval`.
        let approval_id = if params.get("request_actor").is_some() {
            self.store
                .record_or_reuse_board_approval(&approval, APPROVAL_RECORDED_VIA, id)?
        } else {
            self.store
                .record_approval(&approval, APPROVAL_RECORDED_VIA)?
                .1
        };
        if let Err(e) = delivery::gh(
            &gh_bin,
            &[
                "pr",
                "merge",
                &number.to_string(),
                "-R",
                &slug,
                "--auto",
                "--squash",
                "--match-head-commit",
                &sha,
            ],
        ) {
            return Err(Error::rejected(format!(
                "{id}: the merge did not enqueue ({e}) — approval {approval_id} stands; retry the approval"
            )));
        }
        rec.enter(State::Enqueued, now());
        rec.unattended_hold = false;
        let mut out = rec.to_json();
        out["approval_id"] = serde_json::json!(approval_id);
        out["approved_by"] = serde_json::json!(actor);
        delivery::save(&self.state_dir, &all)?;
        if let Ok(pm) = self.pm() {
            let _ = issue::write::add_comment(
                &pm,
                id,
                &format!(
                    "Merge approved by {actor} and enqueued: {pr_url}, pinned to {sha} (approval {approval_id})."
                ),
                Some("operator"),
                Some("review"),
                None,
                "operator",
            );
        }
        let _ = self.store.event_public(
            DAEMON_ALIAS,
            "merge_enqueued",
            serde_json::json!({"issue": id, "sha": sha, "pr": pr_url, "approval_id": approval_id}),
        );
        self.wake();
        Ok(out)
    }

    /// `delivery_decline` — the operator declines the merge decision
    /// (or an escalated or unstaffed review) with a reason.
    pub(super) fn rpc_delivery_decline(
        self: &Arc<Self>,
        params: &Value,
        peer_pid: u32,
    ) -> Result<Value> {
        self.operator_connection("delivery decline", params, peer_pid)?;
        let id = required_str(params, "issue")?;
        let reason = required_str(params, "reason")?.trim();
        if reason.is_empty() || reason.len() > REASON_MAX {
            return Err(Error::rejected(format!(
                "a decline states its reason (1-{REASON_MAX} bytes)"
            )));
        }
        crate::secret::guard(&format!("{id}: decline"), reason)?;
        // CAD-140: who declined — the record, the comment and the
        // event carry the deciding actor (attribution only; authority
        // is this connection, gated above).
        let actor = request_actor(params)?;
        let _g = self.delivery_lock.lock().unwrap_or_else(|e| e.into_inner());
        let mut all = delivery::load(&self.state_dir)?;
        let rec = all.get_mut(id).ok_or_else(|| not_in_loop(id))?;
        self.require_ordinary(rec, "a decline")?;
        if rec.state.terminal() {
            return Err(Error::rejected(format!(
                "{id} is already {}",
                rec.state.as_str()
            )));
        }
        if rec.state == State::Enqueued || rec.observed.as_ref().is_some_and(|o| o.auto_merge) {
            rec.disable_auto = true;
        }
        rec.note = Some(reason.to_string());
        rec.declined_by = Some(actor.clone());
        rec.enter(State::Declined, now());
        rec.unattended_hold = false;
        let out = rec.to_json();
        let ended = rec.clone();
        delivery::save(&self.state_dir, &all)?;
        self.wake_on_delivery_end(&ended, None);
        if let Ok(pm) = self.pm() {
            let _ = issue::write::add_comment(
                &pm,
                id,
                &format!("Merge declined by {actor}: {reason}"),
                Some("operator"),
                Some("review"),
                None,
                "operator",
            );
        }
        let _ = self.store.event_public(
            DAEMON_ALIAS,
            "merge_declined",
            json!({"issue": id, "reason": reason, "actor": actor}),
        );
        self.wake();
        Ok(out)
    }
}

/// An observation worth an event and a wake: the state moved, or
/// auto-merge newly needs turning off. A `disable_auto` that stays
/// true (the operator's `gh` keeps failing to turn it off) wakes once,
/// not on every observation (CAD-446: the board observes every minute).
fn rec_state_changed(out: &Value, was_disable: bool) -> bool {
    out["state"] != out["was"] || (out["disable_auto"] == true && !was_disable)
}

/// Something the loop tells after `delivery_lock` is released: an
/// optional ticket comment and one event.
struct Notice {
    issue: String,
    comment: Option<String>,
    kind: &'static str,
    payload: Value,
}

fn rec_pr_ref(rec: &Record) -> String {
    rec.pr
        .as_deref()
        .and_then(delivery::pr_ref)
        .unwrap_or_default()
}
