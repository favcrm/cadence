//! CAD-484 — the idle lane's one next action. The checkup's report
//! walk collects every `done` report ([`DoneMap`]); when it visits an
//! agent that holds no running or queued turn, the lane's open work
//! says what its one next step is:
//!
//! - **fix**: its open PR carries a REVISE verdict on the head under
//!   review, or the operator's `gh` observation saw red CI on that
//!   head — one fix turn to the lane, once per head
//!   (`checkup-fix-<issue>-<sha>`); if it is still idle after that
//!   turn, a person gets the Needs-you row instead of a second paste.
//! - **review**: the head has nobody reviewing it — the delivery
//!   loop's own routing runs now and assigns one free reviewer. A
//!   lane the master never dispatched is adopted into the loop from
//!   its done report (`sha:` + `pr:`), so a CLI dispatch gets the
//!   same review.
//! - **dispatch**: the PR waits on a person — the merge decision, an
//!   operator's acceptance, an escalated review — or nothing at all
//!   stands pending on the lane. One `ready` ticket whose declared
//!   `paths` share nothing with an open PR, an in-flight lane, or an
//!   operator-acceptance ticket goes to the lane through the ordinary
//!   dispatch path; the waiting PR is untouched.
//! - **needs-you**: nothing above is safe — one escalation row while
//!   the lane stays idle.
//!
//! What it never does: merge, restart a provider, or act on a busy
//! lane. A fix turn is a daemon `source: "review"` message like the
//! loop's own hand-backs; a dispatch reuses `issue::dispatch::run`
//! under `dispatch_lock`, so the ticket's `ready` check, its claim,
//! its refs and its kickoff are the ones every dispatch makes.

use std::collections::HashMap;
use std::path::Path;
use std::sync::Arc;

use serde_json::json;

use super::checkup::{Outcome, Pane, CHECKUP_EVENT};
use super::{agent_upstream, Shared, DAEMON_ALIAS};
use crate::delivery::{self, State};
use crate::error::{Error, Result};
use crate::issue::board::{self, Issue};
use crate::issue::{self, areas, Pm};
use crate::master;
use crate::store::Agent;

/// A `done` report one agent filed — the lane's claim on the issue —
/// collected by the checkup's report walk.
#[derive(Debug)]
pub(super) struct DoneRef {
    pub issue: String,
    pub project: String,
    /// The report's file name — a delivery record's `handled` key.
    pub name: String,
    /// When it was filed (epoch seconds).
    pub at: i64,
    pub sha: Option<String>,
    pub pr: Option<String>,
    /// The issue's tracker status at the walk.
    pub status: String,
}

/// Agent alias → the `done` reports it filed anywhere in the tracker.
pub(super) type DoneMap = HashMap<String, Vec<DoneRef>>;

impl Shared {
    /// An agent holding no running or queued turn is still visited
    /// when it has reported done: the lane's one next action — fix,
    /// review, dispatch or a Needs-you row — is the visit's outcome,
    /// written on the same `checkup` event as the turn-holding path.
    pub(super) fn checkup_idle_lane(
        self: &Arc<Self>,
        agent: &Agent,
        reports: &[DoneRef],
    ) -> Result<()> {
        let (outcome, reason) = self.idle_lane_decide(agent, reports)?;
        let _ = self.store.event_public(
            &agent.alias,
            CHECKUP_EVENT,
            json!({
                "outcome": outcome.as_str(),
                "running": false,
                "reason": reason,
            }),
        );
        Ok(())
    }

    /// The lane's one next step. It earns an act only when it is
    /// provably at rest: state `idle`, enabled, and — for a pty lane —
    /// not visibly busy. Anything else is left alone.
    fn idle_lane_decide(
        self: &Arc<Self>,
        agent: &Agent,
        reports: &[DoneRef],
    ) -> Result<(Outcome, String)> {
        if agent.state != "idle" {
            return Ok((Outcome::Leave, format!("not idle — it is {}", agent.state)));
        }
        if !agent.enabled {
            return Ok((Outcome::Leave, "agent disabled".to_string()));
        }
        if agent.endpoint_kind == "pty" && self.pane_state(agent) == Pane::Busy {
            return Ok((
                Outcome::Leave,
                "pane busy — the lane is left alone".to_string(),
            ));
        }
        let records = delivery::load(&self.state_dir)?;
        // One subject per issue: the lane's newest done report on it.
        let mut latest: HashMap<&str, &DoneRef> = HashMap::new();
        for rep in reports {
            let slot = latest.entry(rep.issue.as_str()).or_insert(rep);
            if rep.at >= slot.at {
                *slot = rep;
            }
        }
        let mut subjects: Vec<&DoneRef> = latest.into_values().collect();
        subjects.sort_by(|a, b| {
            b.at.cmp(&a.at).then_with(|| {
                delivery::filing_order(&b.name, &agent.alias)
                    .cmp(&delivery::filing_order(&a.name, &agent.alias))
            })
        });
        // A subject whose PR waits on a person licenses the dispatch;
        // one still in the loop's flight does not.
        let mut waiting = false;
        let mut pending = false;
        for rep in &subjects {
            if rep.status == "dropped" {
                continue;
            }
            match records.get(&rep.issue) {
                // The loop already judged it — the lane is free.
                Some(r) if r.state.terminal() => {}
                // Another worker holds the record — not this lane's
                // report to act on.
                Some(r) if r.worker != agent.alias => {}
                Some(r) => {
                    if let Some(done) = self.subject_action(agent, rep, r)? {
                        return Ok(done);
                    }
                    if matches!(r.state, State::Passed | State::Enqueued | State::Escalated) {
                        waiting = true;
                    } else {
                        pending = true;
                    }
                }
                // Never in the loop: adopt it when the report names a
                // reviewable head and the ticket still stands open.
                // A `done` issue's unrecorded PR is the operator's to
                // wonder at, not a lane to staff.
                None if rep.pr.is_some() && rep.sha.is_some() && rep.status != "done" => {
                    // CAD-2215: no exact native dispatch receipt names
                    // this report, so it cannot be promoted to ordinary.
                    // A legacy candidate is admitted once as operator
                    // recovery evidence; alias and file name prove nothing.
                    if delivery::legacy_for_issue(&records, &rep.issue).is_some() {
                        return Ok((
                            Outcome::Leave,
                            "an unverified delivery candidate waits on the operator — \
                             nothing was routed"
                                .to_string(),
                        ));
                    }
                    return self.adopt_and_route(agent, rep);
                }
                None => {}
            }
        }
        if pending && !waiting {
            return Ok((
                Outcome::Leave,
                "its work is in flight — the review loop owns it".to_string(),
            ));
        }
        self.dispatch_or_flag(agent, subjects.first().map(|r| r.issue.as_str()))
    }

    /// One live subject: act and answer its outcome, or `None` when
    /// nothing on it is due.
    fn subject_action(
        self: &Arc<Self>,
        agent: &Agent,
        rep: &DoneRef,
        r: &delivery::Record,
    ) -> Result<Option<(Outcome, String)>> {
        let head = r.head.as_deref().unwrap_or_default();
        let revise = r
            .verdict
            .as_ref()
            .is_some_and(|v| v.verdict == "revise" && v.sha == head);
        let red_ci = r.observed.as_ref().is_some_and(|o| {
            o.pr_state == "OPEN" && !o.ci_green && !head.is_empty() && o.head == head
        });
        if (revise || red_ci) && !head.is_empty() {
            return Ok(Some(self.fix_turn(agent, r, revise)?));
        }
        // The lane's newest done report is unconsumed, or a review is
        // due and nobody holds it — the loop's own routing runs now.
        // An unparseable report routes too: the router's refusal tell
        // is how the worker learns `sha:`/`pr:` were missing.
        let fresh = !r.handled.iter().any(|h| h == &rep.name);
        if fresh || (r.state == State::Unstaffed && r.pr.is_some()) {
            return Ok(Some(self.route_now(&rep.issue)?));
        }
        // A record that consumed every done report but never staffed a
        // review cannot re-enter the loop on its own — a person looks.
        if r.state == State::Working && r.reviewer.is_none() && r.head.is_some() && !fresh {
            self.flag_lane(
                agent,
                &rep.issue,
                "the done report was handled but no review stands — the loop lost it",
            )?;
            return Ok(Some((
                Outcome::Escalate,
                "record stuck mid-route — Needs-you row".to_string(),
            )));
        }
        Ok(None)
    }

    /// A lane the master never dispatched used to be adopted into the
    /// review loop from its done report. CAD-2215 removed that: a report
    /// file's `agent:` and name are not provenance, so the candidate is
    /// recorded for operator recovery and nothing is routed.
    fn adopt_and_route(
        self: &Arc<Self>,
        agent: &Agent,
        rep: &DoneRef,
    ) -> Result<(Outcome, String)> {
        self.delivery_adopt(&rep.issue, &rep.project, &agent.alias, rep.at, &rep.name)?;
        Ok((
            Outcome::Leave,
            "no exact native dispatch receipt — recorded for operator recovery only".to_string(),
        ))
    }

    /// Route the record's outstanding done report now and answer with
    /// the state it landed in.
    fn route_now(self: &Arc<Self>, issue: &str) -> Result<(Outcome, String)> {
        self.route_delivery()?;
        let Some(rec) = delivery::load(&self.state_dir)?.remove(issue) else {
            return Ok((Outcome::Leave, "the record vanished mid-route".to_string()));
        };
        Ok(match rec.state {
            State::Reviewing => (
                Outcome::Review,
                format!(
                    "review round {} routed to {}",
                    rec.rounds,
                    rec.reviewer.as_deref().unwrap_or("?")
                ),
            ),
            State::Unstaffed => (
                Outcome::Escalate,
                "no free reviewer — the unstaffed row stands".to_string(),
            ),
            _ => (
                Outcome::Leave,
                "the done report was refused — the lane was told".to_string(),
            ),
        })
    }

    /// One fix turn on the lane's PR: the REVISE hand-back again, or a
    /// red-CI note — once per head. Still idle after it, the lane is a
    /// person's, not a second paste's.
    fn fix_turn(
        self: &Arc<Self>,
        agent: &Agent,
        r: &delivery::Record,
        revise: bool,
    ) -> Result<(Outcome, String)> {
        let _grant = self
            .unattended_lock
            .read()
            .unwrap_or_else(|e| e.into_inner());
        let _serial = self.delivery_lock.lock().unwrap_or_else(|e| e.into_inner());
        let mut all = delivery::load(&self.state_dir)?;
        let expected = r;
        let r = all
            .get_mut(&expected.issue)
            .ok_or_else(|| Error::rejected("the delivery binding disappeared before repair"))?;
        if r.worker != agent.alias
            || r.head != expected.head
            || r.pr != expected.pr
            || r.state != expected.state
            || r.verdict != expected.verdict
            || r.dispatched_at != expected.dispatched_at
        {
            return Ok((
                Outcome::Leave,
                "delivery changed before repair; recheck its current state".to_string(),
            ));
        }
        if let Err(error) = self.require_ordinary(&*r, "a fix turn") {
            return Ok((Outcome::Leave, error.to_string()));
        }
        let head = r.head.as_deref().unwrap_or_default();
        let applicable = if revise {
            r.verdict
                .as_ref()
                .is_some_and(|v| v.verdict == "revise" && v.sha == head)
        } else {
            r.observed
                .as_ref()
                .is_some_and(|view| view.pr_state == "OPEN" && !view.ci_green && view.head == head)
        };
        if !applicable || head.is_empty() {
            return Ok((
                Outcome::Leave,
                "the repair is no longer applicable".to_string(),
            ));
        }
        // Message ids are lowercase-only — the issue id is not.
        let mid = format!(
            "checkup-fix-{}-{}",
            r.issue.to_lowercase(),
            &head[..head.len().min(12)]
        );
        if self.store.message(&mid)?.is_some() {
            self.flag_lane(
                agent,
                &r.issue,
                &format!("a fix turn for {head} already went out and the lane is idle again"),
            )?;
            return Ok((
                Outcome::Escalate,
                "fix already sent — the lane did not move".to_string(),
            ));
        }
        let pr = r.pr.as_deref().unwrap_or_default();
        let text = match r.verdict.as_ref().filter(|_| revise) {
            Some(v) => delivery::revise_message(
                &r.issue,
                &v.reviewer,
                &v.sha,
                r.revisions,
                &v.report,
                &v.summary,
                pr,
            ),
            None => format!(
                "[fix] {}: CI is failing on {} at {} — read the checks (`gh pr checks`), \
                 fix it on the same branch and push, then file `cadence report file \
                 --task {} --kind done` with `sha: <new head>` and `pr: {}`; the new \
                 head goes back to review.",
                r.issue, pr, head, r.issue, pr
            ),
        };
        // Keep grant→delivery locks through clearance proof, native queue
        // write and state save. The enqueuer independently checks the latest
        // owned turn, so a crash before this save cannot reuse the old PASS.
        let bound = match self.send_issue_followup(r, &mid, &text) {
            Ok(bound) => bound,
            Err(e) => {
                let reason = format!("the fix turn was refused — {e}");
                if !matches!(self.unattended_authorization_for_issue(&r.issue), Ok(None)) {
                    // One operator-owned ticket hold, not a second PM
                    // escalation for the same blocked follow-up.
                    r.unattended_hold = true;
                    r.note = Some(reason.clone());
                    delivery::save(&self.state_dir, &all)?;
                } else {
                    self.flag_lane(agent, &r.issue, &reason)?;
                }
                return Ok((Outcome::Escalate, reason));
            }
        };
        if bound {
            r.verdict = None;
            r.ready_evidence = None;
            r.ready_binding = None;
            r.unattended_hold = false;
            r.unattended_pending = false;
            r.unattended_turn = None;
            r.note = None;
            r.enter(State::Working, issue::time::now_epoch());
        }
        let why = match (revise, r.observed.as_ref().is_some_and(|o| !o.ci_green)) {
            (true, true) => "a revise verdict and red CI on the head",
            (true, false) => "a revise verdict on the head",
            _ => "red CI on the head",
        };
        if bound {
            delivery::save(&self.state_dir, &all)?;
        }
        Ok((Outcome::Fix, format!("one fix turn sent — {why}")))
    }

    /// The lane is free: dispatch one ready ticket that shares no
    /// declared or committed path with an open PR, an in-flight lane,
    /// or a ticket done-but-open-for-acceptance. No safe candidate is
    /// one Needs-you row.
    fn dispatch_or_flag(
        self: &Arc<Self>,
        agent: &Agent,
        subject: Option<&str>,
    ) -> Result<(Outcome, String)> {
        let pm = self.pm()?;
        let issues = board::load_all(&pm.dir, None)?;
        let records = delivery::load(&self.state_dir)?;
        let lanes = areas::dispatches(&self.state_dir);
        // What every standing lane already touches: its declared
        // `paths` plus what its worktree actually committed. A lane the
        // dispatch record binds is probed at its recorded branch; an
        // unbound lane at its open frontmatter worktree.
        let mut claimed: Vec<(String, Vec<String>)> = Vec::new();
        for i in &issues {
            let f = &i.front;
            let open_pr = f
                .refs
                .iter()
                .any(|r| r.kind == "pr" && r.closed != Some(true))
                || records
                    .get(&f.id)
                    .is_some_and(|r| !r.state.terminal() && r.pr.is_some());
            let in_flight = matches!(f.status.as_str(), "doing" | "review")
                || f.refs
                    .iter()
                    .any(|r| r.kind == "worktree" && r.closed != Some(true));
            // `open_pr` covers a `done` issue whose PR is still open —
            // the operator-acceptance lane.
            if !(open_pr || in_flight) {
                continue;
            }
            // Planted frontmatter bypasses `issue set`'s check — take
            // only paths a write would accept, as `open_lanes` does.
            let mut files: Vec<String> = f
                .paths
                .iter()
                .filter(|p| areas::check_path(p).is_ok())
                .cloned()
                .collect();
            let probe = lanes
                .get(&f.id)
                .map(|r| {
                    (
                        r["worktree"].as_str().unwrap_or_default().to_string(),
                        r["branch"].as_str().unwrap_or("HEAD").to_string(),
                    )
                })
                .or_else(|| {
                    f.refs
                        .iter()
                        .find(|r| r.kind == "worktree" && r.closed != Some(true))
                        .and_then(|r| r.path.clone())
                        .map(|wt| (wt, "HEAD".to_string()))
                });
            if let Some((dir, rev)) = probe {
                if !dir.is_empty() {
                    if let Ok(changed) = areas::changed_files(Path::new(&dir), &rev) {
                        files.extend(changed);
                    }
                }
            }
            claimed.push((f.id.clone(), files));
        }
        // The safe pick: ready, unblocked, unowned or ours, gated the
        // way `cadence dispatch` gates it, with declared paths that
        // reach nothing a standing lane touches.
        let mut candidates: Vec<&Issue> = issues
            .iter()
            .filter(|i| {
                let f = &i.front;
                // The pick must carry declared paths — without them no
                // overlap check can prove the dispatch safe — and every
                // one of them must parse.
                f.status == "ready"
                    && f.owner.as_deref().is_none_or(|o| o == agent.alias)
                    && !f.paths.is_empty()
                    && f.paths.iter().all(|p| areas::check_path(p).is_ok())
            })
            .collect();
        let rank = |i: &Issue| {
            crate::issue::model::PRIORITIES
                .iter()
                .position(|p| *p == i.front.priority)
                .unwrap_or(usize::MAX)
        };
        candidates.sort_by(|a, b| {
            rank(a)
                .cmp(&rank(b))
                .then_with(|| a.front.created.cmp(&b.front.created))
                .then_with(|| a.front.id.cmp(&b.front.id))
        });
        for cand in candidates {
            let blocked = cand.front.blocked_by.iter().any(|b| {
                !issues
                    .iter()
                    .find(|i| &i.front.id == b)
                    .is_some_and(|t| matches!(t.front.status.as_str(), "done" | "dropped"))
            });
            if blocked {
                continue;
            }
            let overlap = claimed.iter().any(|(id, files)| {
                id != &cand.front.id
                    && cand
                        .front
                        .paths
                        .iter()
                        .any(|p| files.iter().any(|f| areas::overlaps(p, f)))
            });
            if overlap {
                continue;
            }
            // A goal-intake gate may re-read tracked source evidence. Only
            // prove it for candidates that passed the existing cheap guards.
            if issue::plan::gate(&pm.dir, &cand.front, &cand.body).is_err() {
                continue;
            }
            // The pick was safe; the dispatch itself may still refuse —
            // a pane parked outside the project, a raced claim. That is
            // one Needs-you row too, keyed on the candidate, and the
            // next pass retries the pick anyway.
            return match self.dispatch_one(&pm, agent, &cand.front.id, &cand.project) {
                Ok(done) => Ok(done),
                Err(e) => {
                    self.flag_lane(
                        agent,
                        &cand.front.id,
                        &format!("the safe pick would not dispatch — {e}"),
                    )?;
                    Ok((
                        Outcome::Escalate,
                        format!(
                            "{} refused to dispatch — Needs-you row ({e})",
                            cand.front.id
                        ),
                    ))
                }
            };
        }
        self.flag_lane(
            agent,
            subject.unwrap_or("?"),
            "no ready ticket shares no files with the standing lanes — a person picks the next step",
        )?;
        Ok((
            Outcome::Escalate,
            "no safe candidate — Needs-you row; the lane stays idle".to_string(),
        ))
    }

    /// The ordinary dispatch under `dispatch_lock`, rechecked inside
    /// it: the ticket may have left `ready` since the pick, and the
    /// loop's record must be writable before anything goes out — the
    /// same guard `master_dispatch` runs.
    fn dispatch_one(
        self: &Arc<Self>,
        pm: &Pm,
        agent: &Agent,
        id: &str,
        project: &str,
    ) -> Result<(Outcome, String)> {
        let _grant = self
            .unattended_lock
            .read()
            .unwrap_or_else(|e| e.into_inner());
        let _serial = self.dispatch_lock.lock().unwrap_or_else(|e| e.into_inner());
        delivery::load(&self.state_dir).map_err(|e| {
            Error::invalid(
                "delivery_unreadable",
                format!("{e} — the operator repairs it before anything dispatches"),
            )
        })?;
        let ticket = board::find_issue(&pm.dir, id)?;
        let front = &ticket.front;
        if front.status != "ready" {
            return Ok((
                Outcome::Leave,
                format!("{id} left ready before the dispatch — next checkup re-picks"),
            ));
        }
        for blocker in &front.blocked_by {
            let b = board::find_issue(&pm.dir, blocker)?;
            if !matches!(b.front.status.as_str(), "done" | "dropped") {
                return Ok((
                    Outcome::Leave,
                    format!(
                        "{id}'s blocker {blocker} is {} — next checkup re-picks",
                        b.front.status
                    ),
                ));
            }
        }
        if let Some(owner) = front.owner.as_deref() {
            if owner != agent.alias {
                return Ok((
                    Outcome::Leave,
                    format!(
                        "{id} is assigned to {owner} — not {}'s to take",
                        agent.alias
                    ),
                ));
            }
        }
        let target = self.store.agent(&agent.alias)?;
        if target.state == "attention" {
            return Ok((
                Outcome::Leave,
                format!("{} is fenced — nothing goes to it", agent.alias),
            ));
        }
        // The lane picked up work between the visit and the lock —
        // its ticket waits for a free lane, not for this one.
        if target.state != "idle"
            || self.store.running_message(&agent.alias)?.is_some()
            || self.store.queued_head(&agent.alias)?.is_some()
        {
            return Ok((
                Outcome::Leave,
                format!("{} went busy between the check and the lock", agent.alias),
            ));
        }
        let repo = self
            .unattended_dispatch_authority(id)?
            .map(|authority| authority.checkout);
        let upstream = agent_upstream(agent).unwrap_or(DAEMON_ALIAS);
        let out = match &self.stall_watch.checkup_dispatch {
            Some(dispatch) => dispatch(self, &pm.dir, id, &agent.alias)?,
            None => issue::dispatch::run(
                pm,
                id,
                &issue::dispatch::DispatchArgs {
                    to: agent.alias.clone(),
                    note: None,
                    name: None,
                    base: None,
                    repo: repo.map(Into::into),
                    reply_to: Some(upstream.to_string()),
                    summary: None,
                    job_spec: None,
                    no_lessons: false,
                    force: false,
                    take_over: None,
                },
                DAEMON_ALIAS,
                &self.state_dir,
                Some(upstream),
                issue::dispatch::DispatchOrigin::Automatic,
            )?,
        };
        // A duplicate answers with the live kickoff somebody else sent.
        if out["dispatched"] == json!(false) {
            return Ok((
                Outcome::Leave,
                format!("{id}'s kickoff is already in flight — nothing sent twice"),
            ));
        }
        match out["message"].as_str().filter(|m| !m.is_empty()) {
            Some(message) => {
                if let Err(e) = self.delivery_start(id, project, &agent.alias, message) {
                    tracing::warn!("delivery record for {id}: {e}");
                }
            }
            None => tracing::warn!(
                "delivery record for {id}: the dispatch answered no accepted message id"
            ),
        }
        let _ = self.store.event_public(
            DAEMON_ALIAS,
            "checkup_dispatched",
            json!({"issue": id, "to": agent.alias, "message": out["message"]}),
        );
        Ok((
            Outcome::Dispatch,
            format!("dispatched {id} — the lane takes it"),
        ))
    }

    /// One Needs-you row for the lane: the escalation record keyed
    /// `next-action` on its subject issue, written once — a pass that
    /// finds it there already records the same outcome, not a second
    /// row.
    fn flag_lane(&self, agent: &Agent, issue: &str, note: &str) -> Result<()> {
        let key = format!("{issue}/next-action");
        {
            let _guard = self
                .escalation_lock
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            if !master::escalations(&self.state_dir).contains_key(&key) {
                master::record_escalation(
                    &self.state_dir,
                    &key,
                    json!({
                        "issue": issue, "kind": "next_action",
                        "agent": agent.alias, "summary": note,
                        "by": "checkup",
                        "at": crate::issue::time::iso(crate::issue::time::now_epoch()),
                    }),
                )?;
            }
        }
        self.wake();
        Ok(())
    }
}

#[cfg(all(test, feature = "test-seam"))]
#[path = "next_action/tests.rs"]
mod tests;
