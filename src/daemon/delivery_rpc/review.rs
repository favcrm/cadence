use std::sync::Arc;

use serde_json::{json, Value};

use super::super::caller_rule::AgentCaller;
use super::super::delivery_requirements_rpc::{self, RoutineReadiness};
use super::super::{required_str, Shared, DAEMON_ALIAS};
use super::{hash, not_in_loop, now};
use crate::delivery::{self, Candidate, Record, State, VerdictRec};
use crate::error::{Error, Result};
use crate::issue::{self, task_report, Pm};
use crate::master;
use crate::store;
use crate::task_acceptance;

impl Shared {
    /// Route a review of `rec.head` to an independent reviewer, or mark
    /// the record unstaffed when nobody qualifies. CAD-362: an
    /// oversized diff is flagged for splitting instead — no reviewer
    /// reads a diff too big to verify.
    pub(super) fn start_review(
        self: &Arc<Self>,
        pm: &Pm,
        rec: &mut Record,
        hist: &[&Record],
    ) -> Result<()> {
        let (Some(sha), Some(pr)) = (rec.head.clone(), rec.pr.clone()) else {
            return Ok(());
        };
        // CAD-622: every entry into review or readiness — a done report,
        // an observed head change, a retry, a recovery — re-authorizes
        // the worker against exactly this head. A head the worker pushed
        // after admission is a new diff: if it touches an app the worker
        // is on, the review is refused (the operator decides), and
        // unreadable evidence holds the record instead of routing it.
        // The roster is read first: a candidate that is on an app's team
        // makes the app question real even when the worker is not.
        let agents = self.store.agents()?;
        let roster: Vec<&str> = agents.iter().map(|a| a.alias.as_str()).collect();
        let Some(evidence) = self.head_app_evidence(pm, rec, &roster)? else {
            if rec.state != State::Unstaffed {
                rec.enter(State::Unstaffed, now());
                rec.note = Some(format!(
                    "{sha} held from review: the PR's changed files could not be read, so \
                     the app-team check cannot be made"
                ));
                let _ = self.store.event_public(
                    DAEMON_ALIAS,
                    "review_app_guard_held",
                    json!({"issue": rec.issue, "sha": sha, "pr": pr}),
                );
            }
            return Ok(());
        };
        for app in &evidence.apps {
            let touched = if evidence.from_git.contains(app) {
                "its pinned git source".to_string()
            } else {
                format!("{}/{app}/", crate::issue::app::DIR)
            };
            let refusal = crate::issue::app_guard::refusal(
                crate::issue::app_guard::Ctx {
                    pm_dir: &pm.dir,
                    state_dir: Some(&self.state_dir),
                    store: Some(&self.store),
                },
                app,
                &touched,
                &rec.worker,
            )?;
            let Some(why) = refusal else { continue };
            // An own-team author cannot be repaired by routing the review
            // elsewhere: the head itself must change. The record is held
            // for the operator rather than entering review or readiness.
            if rec.state != State::Escalated || rec.note.as_deref() != Some(why.as_str()) {
                let _ = self.store.event_public(
                    DAEMON_ALIAS,
                    "review_app_author_refused",
                    json!({"issue": rec.issue, "sha": sha, "pr": pr, "app": app, "why": why}),
                );
            }
            rec.enter(State::Escalated, now());
            rec.unattended_hold = true;
            rec.note = Some(why);
            return Ok(());
        }
        rec.unattended_turn = None;
        let unattended = match self.unattended_authorization_for_issue(&rec.issue) {
            Ok(run) => run.is_some(),
            Err(error) => {
                rec.enter(State::Escalated, now());
                rec.unattended_hold = true;
                rec.note = Some(format!("Automatic review held: {error}"));
                return Ok(());
            }
        };
        if rec.unattended_hold {
            rec.unattended_hold = false;
            rec.note = None;
        }
        if unattended {
            match self.unattended_worker_complete(
                &rec.issue,
                &rec.worker,
                &mut rec.unattended_turn,
                &sha,
            ) {
                Ok(true) => {}
                Ok(false) => {
                    rec.enter(State::Working, now());
                    return Ok(());
                }
                Err(error) => {
                    rec.enter(State::Escalated, now());
                    rec.unattended_hold = true;
                    rec.note = Some(format!("Correlated completion held: {error}"));
                    return Ok(());
                }
            }
        }
        // Ordinary routine work retains its lean readiness path. A workflow
        // grant requires independent QA even when the diff is routine.
        if let Some(report) = rec.outcome_report.as_deref().filter(|_| !unattended) {
            match delivery_requirements_rpc::routine_readiness(self, &rec.issue, &pr, &sha, report)
                .unwrap_or(RoutineReadiness::NotRoutine)
            {
                RoutineReadiness::Ready(evidence) => {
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
                    rec.ready_evidence = Some(evidence);
                    rec.ready_binding = Some(binding);
                    rec.reviewer = None;
                    rec.enter(State::Ready, now());
                    return Ok(());
                }
                RoutineReadiness::Waiting => {
                    rec.ready_evidence = None;
                    rec.ready_binding = None;
                    rec.reviewer = None;
                    rec.enter(State::Working, now());
                    return Ok(());
                }
                RoutineReadiness::NotRoutine => {
                    rec.ready_evidence = None;
                    rec.ready_binding = None;
                }
            }
        }
        // Risk is measured once per head — `on_done`/`review_moved_head`
        // clear it when the head moves.
        if rec.risk.is_none() {
            rec.risk = self
                .review_stats(rec)
                .map(|(files, adds, dels)| delivery::risk_class(adds, dels, files).as_str())
                .map(str::to_string);
        }
        if rec.risk.as_deref() == Some(delivery::Risk::Oversized.as_str()) {
            let why = "the diff is oversized for a single review — split it into \
                       reviewable pieces (smaller PRs), then file a new done report";
            rec.note = Some(format!("{sha} held from review: {why}"));
            // The flag is raised once — an Unstaffed record retries the
            // route every pass and must not re-comment each time.
            if rec.state != State::Unstaffed {
                rec.enter(State::Unstaffed, now());
                let _ = issue::write::add_comment(
                    pm,
                    &rec.issue,
                    &format!("Held from review at {sha}: {why}."),
                    Some(DAEMON_ALIAS),
                    Some("review"),
                    None,
                    DAEMON_ALIAS,
                );
                let _ = self.store.event_public(
                    DAEMON_ALIAS,
                    "review_oversized",
                    json!({"issue": rec.issue, "sha": sha, "pr": pr}),
                );
            }
            return Ok(());
        }
        // Profile-backed classification comes from the daemon's trusted
        // GitHub/base evidence and current approved policy, never record risk
        // or report metadata. Unavailable classification retains the strict
        // existing review route.
        let classification = delivery_requirements_rpc::classify(
            self,
            &json!({"issue": rec.issue, "pr": pr, "head": sha}),
        )
        .ok();
        let requirement = classification.as_ref().map(|v| &v["requirements"]);
        let profile_review = requirement
            .is_some_and(|r| r["activation"] == "active" && r["class"] == "consequential");
        let worker_vendor = agents
            .iter()
            .find(|a| a.alias == rec.worker)
            .map(|a| delivery::vendor(&a.provider, a.model.as_deref()));
        let candidates: Vec<Candidate> = agents
            .iter()
            .map(|a| Candidate {
                alias: a.alias.clone(),
                provider: a.provider.clone(),
                model: a.model.clone(),
                state: a.state.clone(),
                enabled: a.enabled,
                upstream: super::super::agent_upstream(a).map(str::to_string),
                role: a.role.clone(),
            })
            .collect();
        // CAD-622: an app's own team agent never reviews a change to that
        // app. The evidence is the one `head_app_evidence` already bound
        // to this exact PR/head above (or a fresh read of the same head).
        let barred = self.app_barred(pm, &evidence, &candidates)?;
        let mut excluded = rec.excluded.clone();
        excluded.extend(barred.iter().cloned());
        let Some(pick) = delivery::pick_reviewer(
            &rec.worker,
            worker_vendor.as_deref(),
            rec.reviewer.as_deref(),
            &excluded,
            &candidates,
            &pm.config.review,
            hist,
        ) else {
            if rec.state != State::Unstaffed {
                rec.enter(State::Unstaffed, now());
                let mut note = format!(
                    "no idle reviewer can take {sha}: a fresh review goes only to an idle \
                     agent registered with --role reviewer, never to a busy reviewer, an \
                     implementer, the author, or another PM's group"
                );
                if !barred.is_empty() {
                    note.push_str(&format!(
                        "; excluded as members of the app's own team: {}",
                        barred.iter().cloned().collect::<Vec<_>>().join(", ")
                    ));
                }
                rec.note = Some(note);
                let _ = self.store.event_public(
                    DAEMON_ALIAS,
                    "review_unstaffed",
                    json!({"issue": rec.issue, "sha": sha}),
                );
            }
            return Ok(());
        };
        let reviewer = pick.alias.clone();
        let agent = agents
            .iter()
            .find(|a| a.alias == reviewer)
            .ok_or_else(|| Error::internal("reviewer vanished"))?;
        let ticket = issue::board::find_issue(&pm.dir, &rec.issue)?;
        let items = issue::parse::acceptance_items(&ticket.body);
        let listing = task_acceptance::acceptance_listing(&items);
        let round = rec.rounds + 1;
        let risk_note = if unattended {
            "\n\nUnattended grant: include `risk: auto` in the verdict frontmatter only if this exact head needs no sensitive/operator-only treatment. The path list is a floor: declare human/unknown risk for auth, identity, secrets or other consequential uncertainty; never label those auto."
        } else {
            ""
        };
        let mut text = delivery::review_kickoff(
            &rec.issue,
            round,
            &pr,
            &sha,
            &rec.worker,
            rec.risk.as_deref(),
            listing.as_deref(),
            &ticket.dir.join("issue.md"),
            store::kickoff_ceiling(&agent.provider, &agent.endpoint_kind)
                .saturating_sub(risk_note.len()),
        );
        if profile_review {
            text.push_str("\n\nRequired coverage: one combined Standards + Spec/security review of this exact PR head. Address both axes explicitly in the review.");
        }
        text.push_str(risk_note);
        let mid = format!("review-{}", hash(&format!("{}/{sha}/{round}", rec.issue)));
        self.send_as(
            &json!({"alias": reviewer, "text": text, "message": mid, "source": "review"}),
            &|_| Ok(store::Sender::Unattributed),
        )?;
        rec.rounds = round;
        rec.reviewer = Some(reviewer.clone());
        rec.note = if pick.reason.is_fallback() {
            Some(format!("reviewer {reviewer}: {}", pick.reason.describe()))
        } else {
            None
        };
        rec.enter(State::Reviewing, now());
        let mut cmt = format!("Review round {round} routed to {reviewer}: {pr} at {sha}");
        cmt.push_str(&format!(" [{}]", pick.reason.describe()));
        if let Some(risk) = rec.risk.as_deref() {
            cmt.push_str(&format!(" Risk: {risk}."));
        } else {
            cmt.push('.');
        }
        let _ = issue::write::add_comment(
            pm,
            &rec.issue,
            &cmt,
            Some(DAEMON_ALIAS),
            Some("review"),
            None,
            DAEMON_ALIAS,
        );
        let _ = self.store.event_public(
            DAEMON_ALIAS,
            "review_routed",
            json!({"issue": rec.issue, "reviewer": reviewer, "sha": sha, "pr": pr,
                   "round": round, "message": mid,
                   "reason": pick.reason.as_str(), "risk": rec.risk}),
        );
        Ok(())
    }

    /// Queue the recorded revision with its stable correlation id. A router
    /// retry after renewal/restart can never create a second revision turn.
    pub(super) fn queue_revision(self: &Arc<Self>, rec: &mut Record, at: i64) -> Result<()> {
        let verdict = rec
            .verdict
            .as_ref()
            .ok_or_else(|| Error::rejected("a revision needs its recorded independent verdict"))?;
        let text = delivery::revise_message(
            &rec.issue,
            &verdict.reviewer,
            &verdict.sha,
            rec.revisions,
            &verdict.report,
            &verdict.summary,
            rec.pr.as_deref().unwrap_or_default(),
        );
        self.send_issue_followup(rec, &format!("revise-{}", hash(&verdict.report)), &text)?;
        rec.enter(State::Working, at);
        Ok(())
    }

    /// `report_verdict` — the reviewer's PASS/REVISE on the head under
    /// review. The caller is derived from the connection (never a field
    /// or `CADENCE_ALIAS`) and must be the assigned reviewer: not the
    /// worker, not the master, not the operator. The verdict's sha must
    /// be the head under review. Every refusal writes nothing.
    pub(in crate::daemon) fn rpc_report_verdict(
        self: &Arc<Self>,
        params: &Value,
        peer_pid: u32,
    ) -> Result<Value> {
        super::super::reject_identity_fields(params, "verdict")?;
        let id = required_str(params, "issue")?;
        let text = required_str(params, "text")?;
        let who = match self.agent_caller(peer_pid, "verdict")? {
            AgentCaller::Agent(alias) => alias,
            AgentCaller::Operator => {
                return Err(Error::rejected(format!(
                    "a verdict comes from {id}'s assigned reviewer — the operator decides at \
                     the merge (`cadence delivery merge|decline {id}`), not by verdict"
                )));
            }
        };
        if master::is_master(&who) {
            return Err(Error::rejected(
                "the master never reviews — a verdict comes from the assigned reviewer",
            ));
        }
        let pm = self.pm()?;
        let prepared = task_report::prepare_verdict(&pm, text, id, &who)?;
        let sha = prepared.front.sha.clone().unwrap_or_default();
        let verdict = prepared
            .front
            .verdict
            .ok_or_else(|| Error::rejected("a verdict names pass or revise"))?;
        let _grant = self
            .unattended_lock
            .read()
            .unwrap_or_else(|e| e.into_inner());
        let _g = self.delivery_lock.lock().unwrap_or_else(|e| e.into_inner());
        let mut all = delivery::load(&self.state_dir)?;
        let rec = all.get_mut(id).ok_or_else(|| not_in_loop(id))?;
        self.require_ordinary(rec, "a verdict")?;
        if rec.worker == who {
            return Err(Error::rejected(format!(
                "{who} is {id}'s worker — a worker never judges its own work"
            )));
        }
        if rec.state != State::Reviewing {
            return Err(Error::rejected(format!(
                "{id} is not under review (it is {}) — no verdict is due",
                rec.state.as_str()
            )));
        }
        if rec.reviewer.as_deref() != Some(who.as_str()) {
            return Err(Error::rejected(format!(
                "{id}'s review is assigned to {}, not {who}",
                rec.reviewer.as_deref().unwrap_or("nobody")
            )));
        }
        // CAD-622: an app's own team agent never reviews a change to that
        // app. The head's app set is resolved now when routing did not
        // persist one, membership is read fresh (an alias can join a team
        // while a review is outstanding), and unavailable evidence holds
        // the verdict rather than admitting it.
        {
            use crate::issue::app_guard::{review_refusal, Evidence};
            let guard = crate::issue::app_guard::Ctx {
                pm_dir: &pm.dir,
                state_dir: Some(&self.state_dir),
                store: Some(&self.store),
            };
            // The cached apps count only when they are bound to the very
            // PR and head under review; anything else is re-resolved, so
            // a list left by another PR can never admit this head.
            let evidence = match rec.app_evidence.as_ref().filter(|ev| {
                Some(ev.pr.as_str()) == rec.pr.as_deref()
                    && Some(ev.head.as_str()) == rec.head.as_deref()
            }) {
                Some(ev) => Evidence::Known {
                    apps: ev.apps.iter().cloned().collect(),
                    from_git: ev.from_git.iter().cloned().collect(),
                },
                None => match (rec.pr.as_deref(), rec.head.as_deref()) {
                    (Some(pr), Some(head)) => {
                        self.resolve_apps(&pm, id, pr, head, &[who.as_str(), rec.worker.as_str()])?
                    }
                    _ => Evidence::NotApplicable,
                },
            };
            match evidence {
                Evidence::Unavailable(why) => {
                    return Err(Error::rejected(format!(
                        "{id}'s verdict is held: the PR's changed files could not be read \
                         ({why}) — the app-team check is never skipped; file it again when \
                         GitHub answers"
                    )));
                }
                Evidence::Known { apps, .. } => {
                    for app in apps {
                        if let Some(why) = review_refusal(guard, &app, &who)? {
                            return Err(Error::rejected(why));
                        }
                    }
                }
                Evidence::NotApplicable => {}
            }
        }
        let head = rec.head.clone().unwrap_or_default();
        if sha != head {
            return Err(Error::rejected(format!(
                "stale verdict: it judges {sha}, but the head under review is {head} — \
                 review {head} and file the verdict for it"
            )));
        }
        let authorization = self.unattended_authorization_for_issue(id);
        if matches!(&authorization, Ok(Some(_)))
            && verdict == task_report::Verdict::Pass
            && prepared.front.risk.is_none()
        {
            return Err(Error::rejected(
                "an unattended PASS needs an explicit verdict-frontmatter risk declaration",
            ));
        }
        let filed = task_report::store(&pm, &prepared, &who)?;
        let at = now();
        let summary = task_report::summary_line(prepared.body(), delivery::SUMMARY_MAX);
        let report = filed["path"].as_str().unwrap_or_default().to_string();
        rec.verdict = Some(VerdictRec {
            verdict: verdict.as_str().to_string(),
            sha: sha.clone(),
            reviewer: who.clone(),
            summary: summary.clone(),
            report: report.clone(),
            at,
        });
        let comment = match (authorization, verdict) {
            (Err(error), _) => {
                if matches!(verdict, task_report::Verdict::Revise) {
                    rec.revisions += 1;
                }
                rec.enter(State::Escalated, at);
                rec.unattended_hold = true;
                rec.note = Some(format!("Automatic continuation held: {error}"));
                format!(
                    "{} by {who} at {sha}: {summary} — held for workflow authorization",
                    verdict.as_str()
                )
            }
            (Ok(_), task_report::Verdict::Pass) => {
                rec.enter(State::Passed, at);
                format!("PASS by {who} at {sha}: {summary}")
            }
            (Ok(_), task_report::Verdict::Revise) => {
                rec.revisions += 1;
                if rec.revisions >= delivery::MAX_REVISE {
                    rec.enter(State::Escalated, at);
                    rec.note = Some(format!(
                        "{} REVISE verdicts — the review did not converge; the operator decides",
                        rec.revisions
                    ));
                    format!(
                        "REVISE {} of {} by {who} at {sha}: {summary} — escalated to the \
                         operator",
                        rec.revisions,
                        delivery::MAX_REVISE
                    )
                } else {
                    self.queue_revision(rec, at)?;
                    format!(
                        "REVISE {} of {} by {who} at {sha}: {summary} — back to {}",
                        rec.revisions,
                        delivery::MAX_REVISE,
                        rec.worker
                    )
                }
            }
        };
        let review_receipt = json!({
            "issue": id, "verdict": verdict.as_str(), "sha": sha, "reviewer": who,
            "report": report, "pr": rec.pr, "project": rec.project, "worker": rec.worker,
            "risk": prepared.front.risk,
        });
        let out = rec.to_json();
        delivery::save(&self.state_dir, &all)?;
        // CAD-449: the daemon's own statement of this verdict — what a
        // merge must match to mark the ticket done.
        if let Err(e) = self.store.record_review_verdict(review_receipt) {
            tracing::warn!("verdict evidence for {id}: {e}");
        }
        let _ = issue::write::add_comment(
            &pm,
            id,
            &comment,
            Some(DAEMON_ALIAS),
            Some("review"),
            None,
            DAEMON_ALIAS,
        );
        // The master hears of the verdict from here, never from a file
        // under reports/.
        if self.store.agent_opt(master::ALIAS).ok().flatten().is_some() {
            let text = format!(
                "[report] {id} verdict {} by {who} at {sha}\nReport: {report}\n\n{comment}",
                verdict.as_str()
            );
            let _ = self.send_as(
                &json!({"alias": master::ALIAS, "text": text,
                        "message": format!("verdict-{}", hash(&report)), "source": "report"}),
                &|_| Ok(store::Sender::Unattributed),
            );
        }
        let _ = self.store.event_public(
            DAEMON_ALIAS,
            "review_verdict",
            json!({"issue": id, "verdict": verdict.as_str(), "sha": sha, "reviewer": who,
                   "report": report}),
        );
        self.wake();
        let mut filed = filed;
        filed["delivery"] = out;
        Ok(filed)
    }
}
