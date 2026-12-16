use std::sync::Arc;

use serde_json::{json, Value};

use super::super::{Shared, DAEMON_ALIAS};
use super::{hash, now, report_follows_receipt, PrAdmission};
use crate::delivery::{self, Candidate, Record, State};
use crate::error::{Error, Result};
use crate::issue::{self, task_report, Pm};
use crate::store;

impl Shared {
    /// CAD-484/CAD-2215: the checkup no longer promotes a lane's done
    /// report into the loop. A report's `agent` front matter and file
    /// name are not provenance, so adoption lands in
    /// [`Self::delivery_adopt`] as an operator-recovery record instead.
    ///
    /// One router pass over the loop (CAD-431): the worker's newest
    /// unconsumed `done` report goes to review; an unstaffed review is
    /// retried. Returns how many records moved.
    pub(in crate::daemon) fn route_delivery(self: &Arc<Self>) -> Result<usize> {
        if let Err(e) = self.settle_ticket_done() {
            tracing::warn!("delivery router, merged tickets: {e}");
        }
        let _grant = self
            .unattended_lock
            .read()
            .unwrap_or_else(|e| e.into_inner());
        let _g = self.delivery_lock.lock().unwrap_or_else(|e| e.into_inner());
        let mut all = delivery::load(&self.state_dir)?;
        if all.values().all(|r| r.state.terminal()) {
            return Ok(0);
        }
        let pm = self.pm()?;
        // CAD-362: pair-precision history, snapshot before the mutable
        // pass — `pick_reviewer` reads every record for the pair. Only
        // verified ordinary records count as history (CAD-2215).
        let history: Vec<delivery::Record> = all
            .values()
            .filter(|r| r.origin.is_verified_ordinary())
            .cloned()
            .collect();
        let hist: Vec<&delivery::Record> = history.iter().collect();
        // The PRs live ordinary records hold — one PR belongs to one
        // ticket. A legacy candidate owns nothing.
        let held: Vec<(String, String)> = all
            .values()
            .filter(|r| !r.state.terminal() && r.origin.is_verified_ordinary())
            .filter_map(|r| Some((r.issue.clone(), delivery::pr_ref(r.pr.as_deref()?)?)))
            .collect();
        let mut moved = 0;
        for rec in all.values_mut() {
            // One ticket's failure (a message the queue refuses, an
            // unreadable ticket) never holds up the others; it is
            // retried next pass.
            match self.route_record(&pm, rec, &held, &hist) {
                Ok(true) => moved += 1,
                Ok(false) => {}
                Err(e) => tracing::warn!("delivery router, {}: {e}", rec.issue),
            }
        }
        if moved > 0 {
            delivery::save(&self.state_dir, &all)?;
            self.wake();
        }
        Ok(moved)
    }

    /// Route one record; `true` when it changed.
    fn route_record(
        self: &Arc<Self>,
        pm: &Pm,
        rec: &mut Record,
        held: &[(String, String)],
        hist: &[&Record],
    ) -> Result<bool> {
        if rec.state.terminal() {
            return Ok(false);
        }
        // CAD-2215: only a record whose exact native dispatch receipt is
        // still a real dispatch for this ticket, worker and lane may
        // route. Unknown or unverifiable is refused, never inferred.
        let receipt = match self.require_ordinary(rec, "routing") {
            Ok(receipt) => receipt,
            Err(error) => {
                tracing::warn!("delivery router, {}: {error}", rec.issue);
                return Ok(false);
            }
        };
        if rec.state == State::Escalated
            && (!rec.unattended_hold
                || !matches!(
                    self.unattended_authorization_for_issue(&rec.issue),
                    Ok(Some(_))
                ))
        {
            return Ok(false);
        }
        if rec.state == State::Escalated && rec.unattended_turn.is_some() {
            // A recorded REVISE is not permission to replay its failed or
            // unknown turn. Reconciliation may resume the existing report;
            // a new revision needs its own fresh done report below.
            if self
                .store
                .worker_issue_turn(&rec.issue, &rec.worker)?
                .is_some_and(|turn| {
                    turn.state == "completed"
                        && turn.sha.is_some()
                        && turn.sha.as_deref() == rec.head.as_deref()
                })
            {
                self.start_review(pm, rec, hist)?;
                return Ok(true);
            }
        }
        if rec.state == State::Escalated && rec.unattended_turn.is_none() {
            if let Some(verdict) = rec.verdict.as_ref().filter(|v| {
                rec.head.as_deref() == Some(v.sha.as_str())
                    && rec.reviewer.as_deref() == Some(v.reviewer.as_str())
                    && v.reviewer != rec.worker
            }) {
                if verdict.verdict == "pass" && self.store.review_export_recorded(rec)? {
                    rec.enter(State::Passed, now());
                    rec.unattended_hold = false;
                    rec.note = None;
                    return Ok(true);
                }
                if verdict.verdict == "revise"
                    && self.store.verdict_recorded(
                        &rec.issue,
                        "revise",
                        &verdict.sha,
                        &verdict.reviewer,
                        &verdict.report,
                    )?
                {
                    if rec.revisions >= delivery::MAX_REVISE {
                        rec.note = Some(format!(
                            "{} REVISE verdicts — the review did not converge; the operator decides",
                            rec.revisions
                        ));
                    } else {
                        self.queue_revision(rec, now())?;
                        rec.note = None;
                    }
                    rec.unattended_hold = false;
                    return Ok(true);
                }
            }
            let note = rec.note.take();
            if let Err(error) = self.start_review(pm, rec, hist) {
                rec.unattended_hold = true;
                rec.note = note;
                return Err(error);
            }
            return Ok(rec.state != State::Escalated || !rec.unattended_hold || rec.note != note);
        }
        let dir = pm.dir.join(&rec.project).join(&rec.issue);
        let mut fresh: Vec<Value> = task_report::list(&dir, &rec.issue)
            .into_iter()
            .filter(|r| {
                r["kind"] == "done"
                    && r["error"].is_null()
                    && r["agent"].as_str() == Some(rec.worker.as_str())
                    && r["at"]
                        .as_str()
                        .and_then(issue::time::parse_iso)
                        .is_some_and(|at| at >= rec.dispatched_at)
                    && !rec
                        .handled
                        .iter()
                        .any(|h| Some(h.as_str()) == r["name"].as_str())
            })
            .collect();
        // Newest last by filing order, not by name: a same-second report
        // (`…-w1-1.md`) sorts before the first by name, and a refused one
        // must never hide a valid one filed after it.
        fresh.sort_by_key(|r| {
            delivery::filing_order(r["name"].as_str().unwrap_or_default(), &rec.worker)
        });
        let Some(latest) = fresh.last().cloned() else {
            if rec.state == State::Unstaffed
                || (rec.state == State::Working && rec.outcome_report.is_some())
            {
                // A retained outcome report is only usable while the
                // exact receipt still names it and its head.
                if let Some(report) = rec.outcome_report.as_deref() {
                    if !report_follows_receipt(&receipt, report, rec.head.as_deref()) {
                        tracing::warn!(
                            "delivery router, {}: retained outcome report {report} is not \
                             named by its exact dispatch receipt {} — left for operator recovery",
                            rec.issue,
                            receipt.id
                        );
                        return Ok(false);
                    }
                }
                let before = rec.state;
                self.start_review(pm, rec, hist)?;
                return Ok(rec.state != before || rec.ready_evidence.is_some());
            }
            return Ok(false);
        };
        let name = latest["name"].as_str().unwrap_or_default();
        // The report must be the one the exact dispatch receipt completed
        // with: the store's stored result names this report path and the
        // same head. A file that merely sits in the folder (or names the
        // alias) is not the worker's result.
        if !report_follows_receipt(
            &receipt,
            latest["path"].as_str().unwrap_or_default(),
            latest["sha"].as_str(),
        ) {
            tracing::warn!(
                "delivery router, {}: done report {name} is not named by its exact dispatch \
                 receipt {} — left for operator recovery",
                rec.issue,
                receipt.id
            );
            return Ok(false);
        }
        let refusal = match (latest["sha"].as_str(), latest["pr"].as_str()) {
            (Some(sha), Some(pr)) => match self.pr_admission(pm, rec, pr, sha, held)? {
                PrAdmission::Admitted(evidence) => {
                    self.on_done(
                        pm,
                        rec,
                        sha,
                        pr,
                        latest["path"].as_str().unwrap_or(""),
                        hist,
                        evidence,
                    )?;
                    None
                }
                PrAdmission::Refused(why) => Some(why),
            },
            _ => Some(
                "has no `sha:` and `pr:` — the review loop needs both. File a new done \
                 report with `sha: <head>` and `pr: https://github.com/<owner>/<repo>/pull/<n>`"
                    .to_string(),
            ),
        };
        // A refused done report changes nothing in the record: the worker
        // is told once (the message id is the report's), and the next
        // done report is judged afresh.
        if let Some(why) = refusal {
            let text = format!(
                "[review] {id}: your done report {name} {why}.",
                id = rec.issue
            );
            let mid = format!("done-refused-{}", hash(&format!("{}/{name}", rec.issue)));
            self.send_as(
                &json!({"alias": rec.worker, "text": text, "message": mid,
                        "source": "review"}),
                &|_| Ok(store::Sender::Unattributed),
            )?;
            let _ = self.store.event_public(
                DAEMON_ALIAS,
                "review_done_refused",
                json!({"issue": rec.issue, "report": name, "why": why}),
            );
            return Ok(false);
        }
        rec.handled.extend(
            fresh
                .iter()
                .filter_map(|r| r["name"].as_str().map(str::to_string)),
        );
        Ok(true)
    }

    /// Why a done report's PR cannot enter review, if it cannot: the PR
    /// must be in one of the ticket's project repos (`repos[].remote`,
    /// compared normalized), and no other live ticket may hold it —
    /// otherwise the operator's `gh` would enqueue a PR nobody
    /// dispatched. CAD-622: and an app's own team agent never authors a
    /// change to that app's source — the PR's own changed files (or its
    /// repository, when an installation pinned it as the app's git
    /// source) name the app.
    ///
    /// The app evidence is resolved as a *tentative* local value: a
    /// refused report leaves the record's accepted PR/head and their
    /// evidence untouched, and only an admitted report hands its evidence
    /// to `on_done` to commit against that exact PR and head.
    pub(super) fn pr_admission(
        &self,
        pm: &Pm,
        rec: &Record,
        pr: &str,
        sha: &str,
        held: &[(String, String)],
    ) -> Result<PrAdmission> {
        if let Some(why) = delivery::project_pr_refusal(&pm.dir, &rec.project, pr)? {
            return Ok(PrAdmission::Refused(why));
        }
        let key = delivery::pr_ref(pr).unwrap_or_default();
        if let Some((other, _)) = held.iter().find(|(i, k)| *k == key && *i != rec.issue) {
            return Ok(PrAdmission::Refused(format!(
                "names {key}, which ticket {other} already holds in the review loop"
            )));
        }
        // CAD-622: the apps this PR touches, and whether their teams name
        // the worker. Unreadable evidence holds the report — it never
        // admits an own-team author, and a known git source counts even
        // when the diff cannot be read.
        let evidence = self.resolve_apps(pm, &rec.issue, pr, sha, &[rec.worker.as_str()])?;
        let evidence = match evidence {
            crate::issue::app_guard::Evidence::Unavailable(why) => {
                return Ok(PrAdmission::Refused(format!(
                    "could not be checked against its app's team: {why} — the report is \
                     held until the PR's own changed files can be read; re-file it once \
                     GitHub answers"
                )));
            }
            crate::issue::app_guard::Evidence::NotApplicable => None,
            crate::issue::app_guard::Evidence::Known { apps, from_git } => {
                for app in &apps {
                    let touched = if from_git.contains(app) {
                        "its pinned git source".to_string()
                    } else {
                        format!("{}/{app}/", crate::issue::app::DIR)
                    };
                    if let Some(why) = crate::issue::app_guard::refusal(
                        crate::issue::app_guard::Ctx {
                            pm_dir: &pm.dir,
                            state_dir: Some(&self.state_dir),
                            store: Some(&self.store),
                        },
                        app,
                        &touched,
                        &rec.worker,
                    )? {
                        return Ok(PrAdmission::Refused(why));
                    }
                }
                Some(delivery::AppEvidence {
                    pr: pr.to_string(),
                    head: sha.to_string(),
                    apps: apps.into_iter().collect(),
                    from_git: from_git.into_iter().collect(),
                })
            }
        };
        Ok(PrAdmission::Admitted(evidence))
    }

    /// CAD-622: what this PR's head touches — its changed files under
    /// `apps/<name>/`, plus every app whose install record pins this
    /// PR's repository as its git source. `NotApplicable` when nobody in
    /// `aliases` is on any app's team and no app takes its source from
    /// this repository (nothing was read); `Unavailable` when the app
    /// question was asked and the diff could not answer — the caller
    /// holds, never admits.
    pub(super) fn resolve_apps(
        &self,
        pm: &Pm,
        issue: &str,
        pr: &str,
        sha: &str,
        aliases: &[&str],
    ) -> Result<crate::issue::app_guard::Evidence> {
        use crate::issue::app_guard::{
            apps_from_git_source, apps_in_paths, teams, unproven_teams, Evidence,
        };
        let guard = crate::issue::app_guard::Ctx {
            pm_dir: &pm.dir,
            state_dir: Some(&self.state_dir),
            store: Some(&self.store),
        };
        let (slug, _) = crate::issue::task_report::parse_pr_url(pr)?;
        let from_git = apps_from_git_source(guard, &slug)?;
        // A legacy snapshot that leaves one of these aliases possibly on
        // an app's team makes the app question real too: the PR's own
        // files decide whether that app is touched, and the per-app
        // check then holds instead of reading the alias as independent.
        let unproven = unproven_teams(guard)?;
        let interested = !from_git.is_empty()
            || aliases
                .iter()
                .any(|alias| unproven.values().any(|set| set.contains(*alias)))
            || aliases.iter().any(|alias| {
                teams(guard).is_ok_and(|t| t.values().any(|team| team.contains(*alias)))
            });
        if !interested {
            return Ok(Evidence::NotApplicable);
        }
        let unavailable = |why: &str| {
            let _ = self.store.event_public(
                DAEMON_ALIAS,
                "review_app_guard_unavailable",
                json!({"issue": issue, "pr": pr, "head": sha, "why": why}),
            );
            Evidence::Unavailable(why.to_string())
        };
        let Ok(text) = delivery::gh(
            &self.delivery_gh.to_string_lossy(),
            &["pr", "view", pr, "--json", "files,headRefOid"],
        ) else {
            return Ok(unavailable("the PR's changed files could not be read"));
        };
        let view: Value = serde_json::from_str(&text)
            .map_err(|e| Error::rejected(format!("gh pr view: unreadable ({e})")))?;
        if view["headRefOid"].as_str() != Some(sha) {
            return Ok(unavailable("the PR tip moved while its files were read"));
        }
        let Some(files) = view["files"].as_array() else {
            return Ok(unavailable("the PR read returned no file list"));
        };
        let mut apps = from_git.clone();
        apps.extend(apps_in_paths(
            files.iter().filter_map(|f| f["path"].as_str()),
        ));
        Ok(Evidence::Known { apps, from_git })
    }

    /// The worker reported `sha` done on `pr`. `evidence` is the app
    /// evidence `pr_admission` resolved for exactly this PR/head; it is
    /// committed here, with the head, so a later reader can never pair a
    /// list with a different diff.
    #[allow(clippy::too_many_arguments)]
    fn on_done(
        self: &Arc<Self>,
        pm: &Pm,
        rec: &mut Record,
        sha: &str,
        pr: &str,
        outcome_report: &str,
        hist: &[&Record],
        evidence: Option<delivery::AppEvidence>,
    ) -> Result<()> {
        let same_head = rec.head.as_deref() == Some(sha) && rec.pr.as_deref() == Some(pr);
        if same_head
            && matches!(
                rec.state,
                State::Reviewing | State::Passed | State::Ready | State::Enqueued
            )
        {
            return Ok(());
        }
        // A new head after review: whatever auto-merge is on was set for
        // the old head.
        if matches!(rec.state, State::Passed | State::Ready | State::Enqueued)
            && (rec.state == State::Enqueued || rec.observed.as_ref().is_some_and(|o| o.auto_merge))
        {
            rec.disable_auto = true;
        }
        rec.pr = Some(pr.to_string());
        rec.app_evidence = evidence;
        rec.ready_evidence = None;
        rec.ready_binding = None;
        rec.outcome_report = (!outcome_report.is_empty()).then(|| outcome_report.to_string());
        if rec.head.as_deref() != Some(sha) {
            // A new head is a new diff — the risk tier is re-measured.
            rec.risk = None;
        }
        rec.head = Some(sha.to_string());
        rec.head_at = now();
        self.start_review(pm, rec, hist)
    }

    /// CAD-622: the app evidence for the record's current `pr`/`head` —
    /// the one the accepted head committed, or a fresh resolution when
    /// the cached list is not bound to exactly this PR and head (a moved
    /// head, a retry, a recovery). `None` is unavailable evidence: the
    /// caller holds the review rather than routing it unchecked.
    pub(super) fn head_app_evidence(
        &self,
        pm: &Pm,
        rec: &mut Record,
        aliases: &[&str],
    ) -> Result<Option<delivery::AppEvidence>> {
        let (Some(pr), Some(head)) = (rec.pr.clone(), rec.head.clone()) else {
            return Ok(Some(delivery::AppEvidence::default()));
        };
        if let Some(cached) = rec
            .app_evidence
            .as_ref()
            .filter(|ev| ev.pr == pr && ev.head == head)
        {
            return Ok(Some(cached.clone()));
        }
        match self.resolve_apps(pm, &rec.issue, &pr, &head, aliases)? {
            crate::issue::app_guard::Evidence::Unavailable(_) => Ok(None),
            crate::issue::app_guard::Evidence::NotApplicable => {
                Ok(Some(delivery::AppEvidence::default()))
            }
            crate::issue::app_guard::Evidence::Known { apps, from_git } => {
                let evidence = delivery::AppEvidence {
                    pr,
                    head,
                    apps: apps.into_iter().collect(),
                    from_git: from_git.into_iter().collect(),
                };
                // Committed only with the head it describes: every reader
                // re-checks the binding before trusting it.
                rec.app_evidence = Some(evidence.clone());
                Ok(Some(evidence))
            }
        }
    }

    /// The candidates that are on the team of an app this head's PR
    /// touches — they never review a change to that app.
    pub(super) fn app_barred(
        &self,
        pm: &Pm,
        evidence: &delivery::AppEvidence,
        candidates: &[Candidate],
    ) -> Result<std::collections::BTreeSet<String>> {
        use crate::issue::app_guard::{teams, unproven_teams};
        let guard = crate::issue::app_guard::Ctx {
            pm_dir: &pm.dir,
            state_dir: Some(&self.state_dir),
            store: Some(&self.store),
        };
        let teams = teams(guard)?;
        // A legacy snapshot that leaves a candidate possibly on an app's
        // team excludes that candidate too: an unproven member never
        // reviews the app it might belong to.
        let unproven = unproven_teams(guard)?;
        let mut barred = std::collections::BTreeSet::new();
        for app in &evidence.apps {
            for candidate in candidates {
                let member = teams
                    .get(app)
                    .is_some_and(|team| team.contains(&candidate.alias));
                let maybe = unproven
                    .get(app)
                    .is_some_and(|set| set.contains(&candidate.alias));
                if member || maybe {
                    barred.insert(candidate.alias.clone());
                }
            }
        }
        Ok(barred)
    }

    /// The head moved without a done report from the worker: whoever
    /// reviewed it may have pushed it, so that reviewer is barred from
    /// this ticket and the review goes to someone else.
    pub(super) fn review_moved_head(
        self: &Arc<Self>,
        pm: &Pm,
        rec: &mut Record,
        hist: &[&Record],
    ) -> Result<()> {
        if let Some(prev) = rec.reviewer.take() {
            if !rec.excluded.contains(&prev) {
                rec.excluded.push(prev);
            }
        }
        // The head that was measured is gone — re-measure the new one.
        rec.risk = None;
        rec.ready_evidence = None;
        rec.ready_binding = None;
        rec.outcome_report = None;
        // CAD-622: the old head's changed files say nothing about this one.
        rec.app_evidence = None;
        self.start_review(pm, rec, hist)
    }

    /// `(files, additions, deletions)` for the head under review —
    /// the record's own observation when it names this head, else one
    /// bounded `gh pr view`. `None` means the diff could not be sized
    /// (offline, the head moved mid-read): the review proceeds without
    /// a tier rather than blocking on a stat fetch.
    pub(super) fn review_stats(&self, rec: &Record) -> Option<(u64, u64, u64)> {
        let head = rec.head.as_deref()?;
        if let Some(o) = &rec.observed {
            if o.head == head {
                return Some((o.files, o.additions, o.deletions));
            }
        }
        let pr = rec.pr.as_deref()?;
        let text = delivery::gh(
            &self.delivery_gh.to_string_lossy(),
            &[
                "pr",
                "view",
                pr,
                "--json",
                "additions,deletions,changedFiles,headRefOid",
            ],
        )
        .ok()?;
        let v: Value = serde_json::from_str(&text).ok()?;
        // The PR tip moved since `head` was recorded — the size read
        // belongs to a different diff; the observe path re-routes.
        if v["headRefOid"].as_str()? != head {
            return None;
        }
        Some((
            v["changedFiles"].as_u64()?,
            v["additions"].as_u64()?,
            v["deletions"].as_u64()?,
        ))
    }
}
