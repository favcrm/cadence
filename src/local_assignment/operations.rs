use super::ledger::{
    claim_still_active, normalize_assignment_rows, unbound_provisional, CancellationGuardSnapshot,
};
use super::*;

impl<H: CoordHttp> Coordinator<H> {
    pub fn dispatch(
        &mut self,
        issue: &str,
        target: Option<&str>,
        profile: Option<&str>,
    ) -> Result<Value> {
        let target = match target {
            Some(target) => Some(target.to_string()),
            None => self.default_target()?,
        };
        let assignment = self.queue_profile(issue, "dispatch", target.as_deref(), profile)?;
        let mut value = assignment.to_json();
        if assignment.state == "waiting" {
            value["guidance"] = json!({
                "code": "connect_local_agent",
                "text": "Connect a local agent alias for this workspace. This assignment is waiting and was not sent to a hosted runner.",
            });
        }
        Ok(value)
    }

    pub(super) fn live_for_issue(&mut self, issue: &str) -> Result<Option<Assignment>> {
        Ok(self.live_assignments(true)?.into_iter().find(|row| {
            row.issue_id == issue
                && !matches!(row.state.as_str(), "result" | "failed" | "cancelled")
        }))
    }

    /// Waiting work this user created is reassigned to them. Another
    /// member's target is refused before a worktree exists.
    pub(super) fn prepare_owned(&mut self, row: Assignment, subject: &str) -> Result<Assignment> {
        // Before any reassign, and for rows already held, which skip the claim.
        if let Some(refusal) = row.work_kind_refusal() {
            return Err(refusal);
        }
        if row.state == "waiting" && row.target.is_none() {
            if row.created_by_subject_id != subject {
                return Err(Error::invalid(
                    "assignment_live",
                    "this issue is waiting for another member; nothing was claimed",
                ));
            }
            self.remember_discovered(&row)?;
            return self.reassign_owned(&row.assignment_id, Some(subject), false);
        }
        if row.target.as_deref() != Some(subject) {
            return Err(Error::invalid(
                "assignment_live",
                "this issue is assigned to another member; reassign it or start on that machine. No worktree was created",
            ));
        }
        if !matches!(row.state.as_str(), "queued" | "running" | "blocked") {
            return Err(Error::invalid(
                "terminal",
                "that assignment already ended; it was not reopened",
            ));
        }
        self.remember_discovered(&row)?;
        Ok(row)
    }

    pub fn start_here<F>(
        &mut self,
        issue: &str,
        repo: &Path,
        name: Option<&str>,
        deliver: &mut F,
    ) -> Result<Value>
    where
        F: FnMut(&Kickoff) -> Result<Value>,
    {
        let root = worktree::main_root(repo)?;
        slug(name)?;
        let alias = self.stored_alias()?;
        let Some(alias) = alias else {
            let queued = self.queue(issue, "start", None)?;
            let mut value = queued.to_json();
            value["actor"] = Value::Null;
            value["guidance"] = json!({
                "code": "connect_local_agent",
                "text": "This assignment is waiting for your local agent. Run `cadence agent connect --alias <alias> --repo <checkout>`. It was not sent to a hosted runner.",
            });
            return Ok(value);
        };
        let subject = self.subject_id.clone().ok_or_else(|| {
            Error::invalid(
                "config_required",
                "this workspace login has no directory subject; nothing was started",
            )
        })?;
        if let Some(existing) = self.live_for_issue(issue)? {
            let ready = self.prepare_owned(existing, &subject)?;
            return self.activate(&ready, &root, name, &alias, deliver);
        }
        let queued = self.queue(issue, "start", Some(&subject))?;
        let ready = self.prepare_owned(queued, &subject)?;
        self.activate(&ready, &root, name, &alias, deliver)
    }

    /// Claim repo-free work for this external profile session without opening a lane.
    pub fn start_repo_free(&mut self, issue: &str, profile: &str, kind: &str) -> Result<Value> {
        self.ensure_active()?;
        if !hosted_id(issue)
            || !prefixed_id(profile, "ap_")
            || !matches!(kind, "research" | "design" | "business" | "manual")
        {
            return Err(Error::rejected(
                "repo-free start requires an issue, hosted profile, and supported kind",
            ));
        }
        let subject = self.subject_id.clone().ok_or_else(|| {
            Error::invalid(
                "config_required",
                "this workspace login has no directory subject; nothing was started",
            )
        })?;
        let _issue_lock = self.assignment_lock(issue)?;
        let live = self.live_for_issue(issue)?;
        let mut prior = self.repo_free_issue(issue)?;
        if let Some(record) = &prior {
            if record.subject != subject
                || record.issuer != self.issuer
                || record.audience != self.audience
            {
                return Err(Error::invalid(
                    "fenced",
                    "repo-free intent belongs to another login",
                ));
            }
            // Absence from the live list is not terminal evidence. Read the
            // exact saved assignment before retiring an uncertain report.
            if let Some(id) = record
                .assignment
                .as_deref()
                .filter(|id| live.as_ref().is_none_or(|row| row.assignment_id != *id))
            {
                let path = format!("{}/{id}", self.base());
                let value = self.exchange("GET", &path, None)?;
                let ended = self.parse_owned(&value)?;
                if ended.assignment_id != id
                    || ended.issue_id != issue
                    || ended.action != "start"
                    || ended.unsupported_kind.as_deref() != Some(record.kind.as_str())
                    || record
                        .generation
                        .is_none_or(|generation| ended.generation < generation)
                    || !attempt_ended(&ended.state)
                {
                    return Err(Error::unknown(
                        "the previous repo-free assignment is not confirmed terminal; no new start was sent",
                    ));
                }
                self.remember_discovered(&ended)?;
                self.repo_free_retire(record)?;
                prior = None;
            } else if record.profile != profile || record.kind != kind {
                return Err(Error::invalid(
                    "fenced",
                    "repo-free intent belongs to another session or kind",
                ));
            }
        }
        if prior.is_none() && live.as_ref().is_some_and(|row| row.state != "queued") {
            return Err(Error::invalid("fenced", "another session holds this claim"));
        }
        if prior.is_none() {
            let pending = self.with_ledger(|ledger| {
                Ok(ledger
                    .attempts
                    .values()
                    .any(|a| a.issue_id == issue && unbound_provisional(a)))
            })?;
            if pending {
                return Err(Error::invalid(
                    "fenced",
                    "an unresolved creation already exists for this issue",
                ));
            }
        }
        let mut custody = prior.unwrap_or_else(|| repo_free::Custody {
            issue: issue.to_string(),
            subject: subject.clone(),
            issuer: self.issuer.clone(),
            audience: self.audience.clone(),
            profile: profile.to_string(),
            kind: kind.to_string(),
            key: operation_id(),
            create_pending: live.is_none(),
            create_sent: false,
            assignment: None,
            generation: None,
            claim: None,
        });
        if let Some(row) = live.as_ref() {
            if !custody.create_pending
                && (row.unsupported_kind.as_deref() != Some(kind)
                    || row.target.as_deref() != Some(subject.as_str())
                    || row.action != "start")
            {
                return Err(Error::invalid(
                    "assignment_live",
                    "the live assignment has a different kind or owner",
                ));
            }
        }
        let first_create = !custody.create_sent;
        if custody.create_pending {
            custody.create_sent = true;
        }
        self.repo_free_store(&custody)?;
        // An uncertain create is replayed with the existing ledger idempotency key,
        // never replaced by a fresh operation even if the list already shows a row.
        let ready = if custody.create_pending {
            self.queue_kind(issue, "start", Some(&subject), Some(kind), first_create)?
        } else {
            live.ok_or_else(|| Error::unknown("the recorded repo-free assignment is not visible; reconcile it before retrying"))?
        };
        if ready.unsupported_kind.as_deref() != Some(kind)
            || ready.target.as_deref() != Some(subject.as_str())
            || ready.issue_id != issue
            || ready.action != "start"
            || ready.reported_head_sha.is_some()
            || !matches!(ready.state.as_str(), "queued" | "running")
        {
            return Err(Error::invalid(
                "assignment_live",
                "the live assignment does not match the requested repo-free start",
            ));
        }
        let _lock = self.assignment_lock(&ready.assignment_id)?;
        if custody
            .assignment
            .as_deref()
            .is_some_and(|id| id != ready.assignment_id)
            || custody
                .generation
                .is_some_and(|generation| generation != ready.generation)
        {
            return Err(Error::invalid(
                "fenced",
                "assignment identity or generation changed",
            ));
        }
        let client = session_client_agent_id(profile);
        if ready.state == "running"
            && (custody.assignment.as_deref() != Some(ready.assignment_id.as_str())
                || custody.generation != Some(ready.generation)
                || ready.claim_id.is_none()
                || custody
                    .claim
                    .as_ref()
                    .is_some_and(|id| Some(id) != ready.claim_id.as_ref())
                || ready.client_agent_id.as_deref() != Some(client.as_str())
                || ready.profile_id.as_deref() != Some(profile)
                || ready.session_key.as_deref() != Some(custody.key.as_str()))
        {
            return Err(Error::invalid("fenced", "another session holds this claim"));
        }
        if ready.state == "queued" && (ready.claim_id.is_some() || custody.claim.is_some()) {
            return Err(Error::invalid(
                "fenced",
                "the saved claim no longer matches the board",
            ));
        }
        custody.create_pending = false;
        custody.assignment = Some(ready.assignment_id.clone());
        custody.generation = Some(ready.generation);
        self.repo_free_store(&custody)?;
        self.remember_discovered(&ready)?;
        let claimed = if ready.state == "queued" {
            self.claim_profile_kind(
                &ready,
                &client,
                Some(profile),
                Some(kind),
                Some(&custody.key),
            )?
        } else {
            ready
        };
        if self.claim_already_ended(&claimed)? {
            return Err(Error::invalid("terminal", "that assignment already ended"));
        }
        let active = self.with_ledger(|ledger| {
            Ok(ledger
                .attempts
                .values()
                .any(|a| claim_still_active(a, &claimed)))
        })?;
        if !active {
            return Err(Error::invalid(
                "fenced",
                "claim custody changed before the start receipt",
            ));
        }
        let claim = claimed
            .claim_id
            .as_ref()
            .ok_or_else(|| Error::rejected("claim receipt is missing"))?;
        custody.claim = Some(claim.clone());
        self.repo_free_store(&custody).map_err(|error| Error::unknown(format!(
            "claim was confirmed but its local custody could not be saved: {error}; inspect before retrying")))?;
        Ok(json!({
            "version": VERSION, "assignment_id": claimed.assignment_id,
            "issue_id": claimed.issue_id, "organization_id": claimed.organization_id,
            "state": claimed.state, "claim_id": claim, "generation": claimed.generation,
            "client_agent_id": client, "profile": profile, "kind": kind, "actor": "external_session",
            "guidance": {"code": "report_from_this_session", "text": "Report the result with cadence agent report <assignment> --state result --artifact <qualified-ref>."}
        }))
    }

    /// Start one named issue for the calling session under a reusable
    /// hosted profile (CAD-1964).
    ///
    /// The caller is the actor, so no local alias is needed: nothing is
    /// messaged to a daemon and no other waiting assignment is touched. The
    /// claim is bound to a client id derived from the profile, which the
    /// board re-checks on every report. A profile is configuration, not a
    /// credential — the authenticated login still carries the authority.
    pub fn start_session(
        &mut self,
        issue: &str,
        repo: &Path,
        name: Option<&str>,
        profile: &str,
        base_ref: Option<&str>,
    ) -> Result<Value> {
        self.ensure_active()?;
        if !prefixed_id(profile, "ap_") {
            return Err(Error::rejected(
                "--profile must be a hosted profile id (ap_…)",
            ));
        }
        let root = worktree::main_root(repo)?;
        slug(name)?;
        let subject = self.subject_id.clone().ok_or_else(|| {
            Error::invalid(
                "config_required",
                "this workspace login has no directory subject; nothing was started",
            )
        })?;
        let client = session_client_agent_id(profile);
        let ready = match self.live_for_issue(issue)? {
            Some(row) => self.prepare_owned(row, &subject)?,
            None => {
                let queued = self.queue(issue, "start", Some(&subject))?;
                self.prepare_owned(queued, &subject)?
            }
        };
        let claimed = if matches!(ready.state.as_str(), "running" | "blocked") {
            if ready.client_agent_id.as_deref() != Some(client.as_str()) {
                return Err(Error::invalid(
                    "fenced",
                    "another worker of this member already holds the claim; this session did not start a second one",
                ));
            }
            ready.clone()
        } else {
            self.claim_with_profile(&ready, &client, Some(profile))?
        };
        if self.claim_already_ended(&claimed)? {
            return Err(Error::invalid(
                "terminal",
                "that assignment already ended; it was not reopened",
            ));
        }
        let claim_id = claimed
            .claim_id
            .clone()
            .ok_or_else(|| Error::rejected("the claim has no id; no worktree was created"))?;
        let _assignment_lock = self.assignment_lock(&claimed.assignment_id)?;
        // The claim is reportable from the moment it exists: a lane that
        // cannot be opened still leaves this session holding the work.
        self.with_ledger(|ledger| {
            for attempt in ledger.attempts.values_mut() {
                if attempt.assignment_id.as_deref() == Some(claimed.assignment_id.as_str())
                    && attempt.claim_id.as_deref() == Some(claim_id.as_str())
                {
                    attempt.session_profile = Some(profile.to_string());
                }
            }
            Ok(())
        })?;
        let lane = self.lane_for(&claimed, name, &root)?;
        #[cfg(test)]
        if let Some(wait) = self.before_lane_open.clone() {
            wait();
        }
        let dir = ensure_lane(&root, &lane, base_ref)?;
        let path = dir.display().to_string();
        self.with_ledger(|ledger| {
            for attempt in ledger.attempts.values_mut() {
                if attempt.assignment_id.as_deref() == Some(claimed.assignment_id.as_str())
                    && attempt.claim_id.as_deref() == Some(claim_id.as_str())
                {
                    attempt.worktree = Some(path.clone());
                }
            }
            Ok(())
        })?;
        let mut receipt = json!({
            "version": VERSION,
            "assignment_id": claimed.assignment_id,
            "issue_id": claimed.issue_id,
            "organization_id": claimed.organization_id,
            "state": claimed.state,
            "claim_id": claim_id,
            "generation": claimed.generation,
            "client_agent_id": client,
            "profile": profile,
            "profile_recorded": claimed.profile_id.is_some(),
            "lane": lane,
            "worktree": path,
            "branch": git_line(Path::new(&path), &["rev-parse", "--abbrev-ref", "HEAD"]),
            "head": git_line(Path::new(&path), &["rev-parse", "HEAD"]),
            "actor": "external_session",
            "guidance": {
                "code": "report_from_this_session",
                "text": "This session holds the claim. Report with `cadence agent report <assignment> --state running|blocked|failed|result`; no local agent was connected.",
            },
        });
        if let Some(base) = base_ref {
            receipt["base"] = json!(base);
        }
        if let Some(bundle) = claimed.task_bundle.as_ref() {
            let org_label = self.org_slug.as_deref().unwrap_or(&self.org_id);
            let saved = delivery::write_session_task_bundle(
                &self.ledger,
                org_label,
                &claimed.assignment_id,
                bundle,
            )?;
            receipt["task_bundle_path"] = json!(saved.path);
            if let Some(skills_dir) = saved.skills_dir {
                receipt["task_bundle_skills_dir"] = json!(skills_dir);
            }
            if let Some(context_dir) = saved.context_dir {
                receipt["task_bundle_context_dir"] = json!(context_dir);
            }
            receipt["task_bundle_summary"] = saved.summary;
        }
        Ok(receipt)
    }

    pub fn connect<F>(
        &mut self,
        repo: Option<&Path>,
        name: Option<&str>,
        alias: Option<&str>,
        deliver: &mut F,
    ) -> Result<Value>
    where
        F: FnMut(&Kickoff) -> Result<Value>,
    {
        self.configure(repo, name, alias)?;
        self.pickup(name, true, deliver)
    }

    /// Persist explicit configuration without a second pickup owner.
    pub fn configure(
        &self,
        repo: Option<&Path>,
        name: Option<&str>,
        alias: Option<&str>,
    ) -> Result<()> {
        slug(name)?;
        let alias = alias.map(alias_name).transpose()?;
        let repo = repo
            .map(worktree::main_root)
            .transpose()?
            .map(|root| root.display().to_string());
        self.with_ledger(|ledger| {
            if let Some(alias) = alias {
                ledger.alias = Some(alias);
            }
            if let Some(repo) = repo {
                ledger.repo = Some(repo);
            }
            Ok(())
        })
    }

    /// Consume configured local work. Background pickup leaves blocked work
    /// for an explicit connect/start retry rather than silently resuming it.
    pub fn pickup<F>(
        &mut self,
        name: Option<&str>,
        resume_blocked: bool,
        deliver: &mut F,
    ) -> Result<Value>
    where
        F: FnMut(&Kickoff) -> Result<Value>,
    {
        let rows = self.live_assignments(resume_blocked)?;
        self.pickup_rows(rows, name, resume_blocked, None, deliver)
    }

    pub(super) fn pickup_rows<F>(
        &mut self,
        rows: Vec<Assignment>,
        name: Option<&str>,
        resume_blocked: bool,
        bound_alias: Option<&str>,
        deliver: &mut F,
    ) -> Result<Value>
    where
        F: FnMut(&Kickoff) -> Result<Value>,
    {
        let alias = match bound_alias {
            Some(alias) => alias_name(alias)?,
            None => self.stored_alias()?.ok_or_else(|| {
                Error::invalid(
                    "config_required",
                    "connect an explicit local assignment alias first",
                )
            })?,
        };
        let subject = self.subject_id.clone().ok_or_else(|| {
            Error::invalid(
                "config_required",
                "this workspace login has no directory subject",
            )
        })?;
        let client_agent_id = self.client_agent_id()?;
        let stored = self.with_ledger(|ledger| Ok(ledger.repo.clone()))?;
        let Some(stored) = stored else {
            return Ok(json!({
                "configured": true,
                "target": subject,
                "alias": alias,
                "client_agent_id": client_agent_id,
                "assignments": rows.iter().map(Assignment::to_json).collect::<Vec<_>>(),
                "guidance": {
                    "code": "repo_required",
                    "text": "Pass --repo to claim queued work into a local worktree and deliver it to the local agent. Nothing was claimed.",
                },
            }));
        };
        let root = worktree::main_root(Path::new(&stored))?;
        let mut no_spawn = |_: &SpawnSpec, _: &Path, _: &str| -> Result<(String, String)> {
            Err(Error::rejected("spawn target is not enabled in this mode"))
        };
        let mut no_resume =
            |_: &ResumeSpec, _: &str, _: &Path, _: &str, _: bool| -> Result<String> {
                Err(Error::rejected("resume target is not enabled in this mode"))
            };
        let mut resolve = |_row: &Assignment| -> Result<Option<PickupTarget>> {
            Ok(Some(PickupTarget::Seat {
                alias: alias.clone(),
                repo_root: root.clone(),
            }))
        };
        self.pickup_rows_routed(
            rows,
            name,
            resume_blocked,
            Some(&alias),
            None,
            &mut resolve,
            &mut no_spawn,
            &mut no_resume,
            deliver,
        )
    }

    #[allow(clippy::too_many_arguments)]
    pub(super) fn pickup_rows_routed<F>(
        &mut self,
        rows: Vec<Assignment>,
        name: Option<&str>,
        resume_blocked: bool,
        summary_alias: Option<&str>,
        runner_id: Option<&str>,
        resolve: &mut dyn FnMut(&Assignment) -> Result<Option<PickupTarget>>,
        spawn_actor: SpawnActorMut<'_>,
        resume_actor: ResumeActorMut<'_>,
        deliver: &mut F,
    ) -> Result<Value>
    where
        F: FnMut(&Kickoff) -> Result<Value>,
    {
        let subject = self.subject_id.clone().ok_or_else(|| {
            Error::invalid(
                "config_required",
                "this workspace login has no directory subject",
            )
        })?;
        let client_agent_id = self.client_agent_id()?;
        let mut claimed = Vec::new();
        let mut refused = Vec::new();
        for row in rows {
            if !row.is_pinned_review() {
                if let Some(refusal) = row.work_kind_refusal() {
                    refused.push(json!({
                        "assignment_id": row.assignment_id,
                        "error": refusal.to_string(),
                        "code": refusal.code(),
                    }));
                    continue;
                }
            }
            if row.state == "blocked" && !resume_blocked {
                continue;
            }
            let mut row = row;
            if !row.is_pinned_review()
                && row.state == "waiting"
                && row.target.is_none()
                && row.created_by_subject_id == subject
            {
                if let Err(error) = self.remember_discovered(&row) {
                    refused.push(json!({
                        "assignment_id": row.assignment_id,
                        "error": error.to_string(),
                        "code": error.code(),
                    }));
                    continue;
                }
                match self.reassign_owned(&row.assignment_id, Some(&subject), false) {
                    Ok(updated) => row = updated,
                    Err(error) => {
                        refused.push(json!({
                            "assignment_id": row.assignment_id,
                            "error": error.to_string(),
                            "code": error.code(),
                        }));
                        continue;
                    }
                }
            }
            if row.target.as_deref() != Some(subject.as_str()) {
                continue;
            }
            if !matches!(row.state.as_str(), "queued" | "running" | "blocked") {
                continue;
            }
            if row
                .client_agent_id
                .as_ref()
                .is_some_and(|id| id != &client_agent_id)
            {
                refused.push(json!({
                    "assignment_id": row.assignment_id,
                    "code": "fenced",
                    "error": "another local worker of this member already holds the claim",
                }));
                continue;
            }
            let target = match resolve(&row) {
                Ok(Some(target)) => target,
                Ok(None) => continue,
                Err(error) => {
                    refused.push(json!({
                        "assignment_id": row.assignment_id,
                        "error": error.to_string(),
                        "code": error.code(),
                    }));
                    continue;
                }
            };
            let result = self.activate_target(
                &row,
                name,
                target,
                runner_id,
                spawn_actor,
                resume_actor,
                deliver,
            );
            match result {
                Ok(value) => claimed.push(value),
                Err(error) => refused.push(json!({
                    "assignment_id": row.assignment_id,
                    "error": error.to_string(),
                    "code": error.code(),
                })),
            }
        }
        Ok(json!({
            "configured": true,
            "target": subject,
            "alias": summary_alias,
            "client_agent_id": client_agent_id,
            "claimed": claimed,
            "refused": refused,
        }))
    }

    pub fn disconnect(&self) -> Result<Value> {
        self.with_ledger(|ledger| {
            ledger.alias = None;
            Ok(())
        })?;
        Ok(json!({
            "configured": false,
            "stopped": false,
            "reported": false,
            "text": "Local pickup disconnected. Existing actors continue and retain their original claims.",
        }))
    }

    pub fn status(&mut self) -> Result<Value> {
        let alias = self.stored_alias()?;
        let client_agent_id = self.client_agent_id()?;
        let assignments = self.list_state(None)?;
        Ok(json!({
            "configured": alias.is_some(),
            "target": self.subject_id,
            "alias": alias,
            "client_agent_id": client_agent_id,
            "assignments": assignments.iter().map(Assignment::to_json).collect::<Vec<_>>(),
        }))
    }

    pub fn report(
        &mut self,
        assignment: &str,
        state: &str,
        text: Option<&str>,
        head: Option<&str>,
    ) -> Result<Value> {
        if !matches!(state, "running" | "blocked" | "failed" | "result") {
            return Err(Error::rejected(
                "report state must be running, blocked, failed, or result",
            ));
        }
        if state == "result" && !head_sha(head.unwrap_or("")) {
            return Err(Error::rejected(
                "result requires --head of 40 or 64 lowercase hex characters",
            ));
        }
        if matches!(state, "blocked" | "failed" | "result") && text.unwrap_or("").is_empty() {
            return Err(Error::rejected("this report requires --text"));
        }
        let (claim_id, generation) = self.origin_for_assignment(assignment)?;
        Ok(self
            .report_claimed(assignment, &claim_id, generation, state, text, head)?
            .to_json())
    }

    pub fn report_with_artifact(
        &mut self,
        assignment: &str,
        state: &str,
        text: Option<&str>,
        head: Option<&str>,
        artifact: Option<&str>,
        verify: impl FnOnce(&str, &str) -> Result<()>,
    ) -> Result<Value> {
        let Some(custody) = self.repo_free_for_assignment(assignment)? else {
            if artifact.is_some() {
                return Err(Error::rejected(
                    "--artifact requires a repo-free claim held by this session",
                ));
            }
            return self.report(assignment, state, text, head);
        };
        if self.subject_id.as_deref() != Some(custody.subject.as_str())
            || self.issuer != custody.issuer
            || self.audience != custody.audience
        {
            return Err(Error::invalid(
                "fenced",
                "repo-free custody belongs to another login",
            ));
        }
        if !matches!(state, "running" | "blocked" | "failed" | "result") {
            return Err(Error::rejected(
                "report state must be running, blocked, failed, or result",
            ));
        }
        if head.is_some() || (state != "result" && artifact.is_some()) {
            return Err(Error::rejected(
                "repo-free reports never accept --head; --artifact is only for result",
            ));
        }
        if state == "result"
            && !artifact.is_some_and(|value| {
                value.starts_with("hosted:") && value.len() > 7 && value.chars().count() <= 200
            })
        {
            return Err(Error::rejected(
                "repo-free result requires a qualified --artifact reference",
            ));
        }
        if matches!(state, "blocked" | "failed") && text.unwrap_or("").is_empty() {
            return Err(Error::rejected("this report requires --text"));
        }
        let claim = custody
            .claim
            .as_deref()
            .ok_or_else(|| Error::invalid("fenced", "claim receipt is missing"))?;
        let generation = custody
            .generation
            .ok_or_else(|| Error::invalid("fenced", "claim generation is missing"))?;
        let _lock = self.assignment_lock(assignment)?;
        let active = self.with_ledger(|ledger| {
            Ok(ledger.attempts.values().any(|a| {
                a.assignment_id.as_deref() == Some(assignment)
                    && a.claim_id.as_deref() == Some(claim)
                    && a.generation == Some(generation)
                    && !a.fenced
                    && !attempt_ended(&a.state)
            }))
        })?;
        if !active {
            return Err(Error::invalid(
                "fenced",
                "this session no longer holds the repo-free claim",
            ));
        }
        if let Some(reference) = artifact {
            verify(&custody.issue, reference)?;
        }
        let summary = artifact.map(|reference| format!("Artifact: {reference}"));
        let text = if state == "result" && text.is_none() {
            summary.as_deref()
        } else {
            text
        };
        let reported = self.report_claimed_kind(
            assignment,
            claim,
            generation,
            state,
            text,
            None,
            Some(&custody.kind),
            artifact,
            Some(&custody),
        )?;
        if attempt_ended(&reported.state) {
            self.repo_free_retire(&custody).map_err(|error| {
                Error::unknown(format!(
                    "the board confirmed {assignment} as {state}, but local custody could not be retired: {error}; inspect before retrying"
                ))
            })?;
        }
        Ok(reported.to_json())
    }

    pub fn reassign(
        &mut self,
        assignment: &str,
        target: Option<&str>,
        cancel: bool,
    ) -> Result<Value> {
        let updated = self.reassign_owned(assignment, target, cancel)?;
        let mut value = updated.to_json();
        if cancel {
            value["stopped"] = json!(false);
        }
        Ok(value)
    }

    pub(super) fn reassign_owned(
        &mut self,
        assignment: &str,
        target: Option<&str>,
        cancel: bool,
    ) -> Result<Assignment> {
        if cancel && target.is_some() {
            return Err(Error::rejected("cancel and --to cannot be combined"));
        }
        if !cancel && target.is_none() {
            return Err(Error::rejected("reassign requires --to or --cancel"));
        }
        if let Some(target) = target {
            if !hosted_id(target) {
                return Err(Error::rejected("--to must be a directory user id"));
            }
        }
        // Keep reassignment and lane creation for this assignment serialized
        // without holding the ledger lock across the network.
        let _request_lock = self.assignment_lock(assignment)?;
        let fingerprint = if cancel {
            "cancel".to_string()
        } else {
            format!("to:{}", target.unwrap_or(""))
        };
        let (operation_id, generation, issue, fresh_guard, fresh) = self.with_ledger(|ledger| {
            normalize_assignment_rows(ledger, assignment)?;
            let attempt = ledger
                .attempts
                .values_mut()
                .find(|attempt| attempt.assignment_id.as_deref() == Some(assignment))
                .ok_or_else(|| Error::rejected("no local assignment to reassign"))?;
            let pending = attempt.reassign_operation_id.is_some()
                || attempt.reassign_fingerprint.is_some()
                || attempt.reassign_expected_generation.is_some();
            if pending
                && (attempt.reassign_operation_id.is_none()
                    || attempt.reassign_expected_generation.is_none()
                    || attempt.reassign_fingerprint.as_deref() != Some(fingerprint.as_str()))
            {
                return Err(Error::unknown(format!(
                    "assignment {assignment} has an unresolved or incomplete reassignment \
                         operation {}; reconcile the original operation before changing intent. \
                         No new request was sent",
                    attempt
                        .reassign_operation_id
                        .as_deref()
                        .unwrap_or("<missing>")
                )));
            }
            if !pending && attempt.retired_lane_guard {
                return Err(Error::rejected(format!(
                    "assignment {assignment} has an unreleased lane guard; inspect the lane \
                         and use `issue finish` or `agent reconcile-release` before another \
                         reassignment. No new request was sent"
                )));
            }
            if !pending && attempt_ended(&attempt.state) {
                return Err(Error::rejected(format!(
                    "assignment {assignment} has already ended; no reassignment was sent"
                )));
            }
            let fresh_guard =
                (cancel && !pending).then(|| CancellationGuardSnapshot::capture(attempt));
            // Older clients must not start or reuse a lane while cancellation
            // is pending, even before a checkout has been recorded.
            if cancel {
                attempt.retired_lane_guard = true;
            }
            if !pending {
                attempt.reassign_operation_id = Some(operation_id());
                attempt.reassign_fingerprint = Some(fingerprint.clone());
                attempt.reassign_expected_generation = attempt.generation;
            }
            let operation_id = attempt
                .reassign_operation_id
                .clone()
                .ok_or_else(|| Error::rejected("reassign operation was not saved"))?;
            let generation = attempt
                .reassign_expected_generation
                .ok_or_else(|| Error::rejected("assignment has no generation"))?;
            Ok((
                operation_id,
                generation,
                attempt.issue_id.clone(),
                fresh_guard,
                !pending,
            ))
        })?;
        let mut body = json!({
            "version": VERSION,
            "organization_id": self.org_id,
            "operation_id": operation_id,
            "expected_generation": generation,
        });
        if cancel {
            body["cancel"] = json!(true);
        } else {
            body["target"] = json!(target);
        }
        let path = format!("{}/{assignment}/reassign", self.base());
        let value = match self.exchange("POST", &path, Some(&body)) {
            Ok(value) => value,
            Err(error)
                if matches!(
                    error.code(),
                    Some("invalid_request" | "api_missing" | "payload_too_large")
                ) =>
            {
                if !fresh {
                    return Err(Error::unknown(format!(
                        "The retry was refused ({error}), but the original reassignment outcome \
                         remains unknown; inspect the assignment and reconcile operation {operation_id}"
                    )));
                }
                let cleared = self.with_ledger(|ledger| {
                    let mut rows = ledger.attempts.values_mut().filter(|attempt| {
                        attempt.assignment_id.as_deref() == Some(assignment)
                            && attempt.issue_id == issue
                    });
                    let Some(attempt) = rows.next() else {
                        return Err(Error::rejected("the assignment record disappeared"));
                    };
                    if rows.next().is_some()
                        || attempt.reassign_operation_id.as_deref() != Some(operation_id.as_str())
                        || attempt.reassign_fingerprint.as_deref() != Some(fingerprint.as_str())
                        || attempt.reassign_expected_generation != Some(generation)
                    {
                        return Err(Error::rejected("the reassignment receipt changed"));
                    }
                    if let Some(snapshot) = fresh_guard {
                        if !attempt.retired_lane_guard || !snapshot.matches(attempt) {
                            return Err(Error::rejected("the local lane binding changed"));
                        }
                        attempt.retired_lane_guard = false;
                    } else if attempt.retired_lane_guard {
                        return Err(Error::rejected("a local safety guard appeared"));
                    }
                    attempt.reassign_operation_id = None;
                    attempt.reassign_fingerprint = None;
                    attempt.reassign_expected_generation = None;
                    Ok(())
                });
                if let Err(local) = cleared {
                    return Err(Error::unknown(format!(
                        "The reassignment was refused ({error}), but its local receipt could \
                         not be reconciled ({local}); inspect the assignment before retrying"
                    )));
                }
                return Err(error);
            }
            Err(error) => return Err(error),
        };
        let updated = self
            .parse_owned(&value)
            .map_err(|_| assignment_unknown(&self.org_id, &path, Some(&body)))?;
        if updated.assignment_id != assignment
            || updated.issue_id != issue
            || generation.checked_add(1) != Some(updated.generation)
            || target.is_some_and(|target| updated.target.as_deref() != Some(target))
            || (cancel && updated.state != "cancelled")
        {
            return Err(assignment_unknown(&self.org_id, &path, Some(&body)));
        }
        self.with_ledger(|ledger| {
            for attempt in ledger.attempts.values_mut() {
                if attempt.assignment_id.as_deref() != Some(assignment) || attempt.issue_id != issue
                {
                    continue;
                }
                let current_operation = attempt.reassign_operation_id.as_deref()
                    == Some(operation_id.as_str())
                    && attempt.reassign_expected_generation == Some(generation);
                // Preserve a pending cancellation lane while stamp retires the
                // old claim. Clear only the operation this response confirms.
                stamp(attempt, &updated);
                if current_operation {
                    attempt.reassign_operation_id = None;
                    attempt.reassign_fingerprint = None;
                    attempt.reassign_expected_generation = None;
                }
                if current_operation
                    && attempt.generation == Some(updated.generation)
                    && attempt.state == updated.state
                    && attempt.claim_id == updated.claim_id
                    && attempt.target == updated.target
                {
                    attempt.fenced = true;
                    if cancel
                        && attempt.worktree.is_none()
                        && attempt.lane.is_none()
                        && attempt.lane_claim.is_none()
                        && attempt.lane_generation.is_none()
                    {
                        attempt.retired_lane_guard = false;
                    }
                }
            }
            Ok(())
        })
        .map_err(|error| {
            assignment_custody_failed(&self.org_id, "reassignment", &updated, &body, error)
        })?;
        if let Some(refusal) = updated.confirmed_kind_refusal("reassignment") {
            return Err(refusal);
        }
        Ok(updated)
    }

    pub fn authorize_tool(&self, lane: &str) -> Result<Value> {
        let Some(issuer) = self.issuer.as_deref() else {
            return Err(Error::invalid(
                "config_required",
                "this workspace login has no issuer origin, so the existing device grant cannot run; no lane credential was saved",
            ));
        };
        if lane == "provider.draft" {
            crate::platform::connections::provider_account_identifier(
                crate::platform::agenticos_external::PLATFORM,
                &self.org_id,
            )
            .map_err(|_| {
                Error::invalid(
                    "config_required",
                    "the legacy draft adapter requires a canonical workspace account; CLI/wiki collaboration is unaffected and no financial grant was requested",
                )
            })?;
        }
        let path =
            crate::remote_auth::authorize_lane(issuer, &self.org_id, lane, &self.ledger, false)?;
        Ok(json!({
            "lane": lane,
            "status": "credential_saved",
            "activation": "not_checked",
            "credential_file": path.display().to_string(),
            "enrollment": if lane == "provider.draft" {
                Some(json!({
                    "caller": "local_operator",
                    "argv": ["cadence", "--org", "local", "connection", "create",
                        "agenticos_external", "--account", self.org_id,
                        "--scope", "provider.draft", "--token-stdin"],
                    "stdin_file": path.display().to_string(),
                }))
            } else {
                None
            },
            "guidance": if lane == "publish.send" {
                "Credential saved only. If not already configured, configure the existing publisher door URL and credential file; this did not register a sender, restart the daemon, send, or spend. Standing authorization and budgets still apply."
            } else {
                "Credential saved only. The local operator can enroll or rotate its raw token through the existing custody command, configure the external provider door for this issuer, and select that enrolled account in the authorized app connection. Existing custody policy, app authority and budgets still apply. Normal signed-in funded-account images do not require this legacy provider.draft lane."
            },
        }))
    }
}

pub(super) fn coded_conflict(code: &'static str, generation: i64, message: &str) -> Error {
    Error::Structured(crate::error::Structured {
        kind: "conflict",
        code: code.to_string(),
        message: message.to_string(),
        revision: Some(generation),
    })
}

pub(super) fn explain_409(body: &Value) -> Error {
    let code = safe_code(body);
    let generation = body
        .get("generation")
        .and_then(Value::as_u64)
        .and_then(|generation| i64::try_from(generation).ok())
        .unwrap_or(0);
    match code.as_str() {
        "fenced" => coded_conflict(
            "fenced",
            generation,
            "stale assignment report was fenced; current state was not changed",
        ),
        "assignment_live" => coded_conflict(
            "assignment_live",
            generation,
            "this issue already has a live local assignment; reassign it instead of starting another",
        ),
        "idempotency_conflict" => coded_conflict(
            "idempotency_conflict",
            generation,
            "that operation id was already used with a different body; nothing was written",
        ),
        "terminal" => coded_conflict(
            "terminal",
            generation,
            "that assignment already ended; it was not reopened",
        ),
        "hosted_execution_unavailable" => Error::invalid(
            "hosted_execution_unavailable",
            "hosted container execution is not available; the assignment was not rewritten to local",
        ),
        "not_claimable" => Error::invalid(
            "not_claimable",
            "the assignment has no target member to claim yet",
        ),
        "target_unavailable" => Error::invalid(
            "target_unavailable",
            "that directory user cannot take this assignment; nothing was written",
        ),
        _ => Error::invalid(
            "conflict",
            "the hosted assignment refused the request; nothing ran locally",
        ),
    }
}

/// One line of `git -C <dir> <args>`, or an empty string when git refuses.
pub(super) fn git_line(dir: &Path, args: &[&str]) -> String {
    let mut command = Command::new("git");
    command.arg("-C").arg(dir).args(args);
    match crate::reaper::output(&mut command) {
        Ok(output) if output.status.success() => {
            String::from_utf8_lossy(&output.stdout).trim().to_string()
        }
        _ => String::new(),
    }
}

pub(super) fn ensure_lane(root: &Path, lane: &str, base_ref: Option<&str>) -> Result<PathBuf> {
    let dir = layout::worktree_dir(root, lane);
    if fs::symlink_metadata(&dir).is_ok_and(|meta| meta.file_type().is_symlink()) {
        return Err(Error::rejected(
            "local lane path is a symlink; refusing to use it",
        ));
    }
    if dir.is_dir() {
        let mut command = Command::new("git");
        command
            .arg("-C")
            .arg(&dir)
            .args(["rev-parse", "--abbrev-ref", "HEAD"]);
        let output = crate::reaper::output(&mut command)
            .map_err(|error| Error::internal(error.to_string()))?;
        let branch = String::from_utf8(output.stdout).unwrap_or_default();
        if output.status.success() && branch.trim() == layout::branch(lane) {
            return Ok(dir);
        }
        return Err(Error::rejected(
            "a local lane directory exists on a different branch; no second checkout was created",
        ));
    }
    match worktree::create_worktree_on(root, lane, base_ref) {
        Ok(dir) => Ok(dir),
        Err(error) => {
            if dir.is_dir() {
                let mut command = Command::new("git");
                command
                    .arg("-C")
                    .arg(&dir)
                    .args(["rev-parse", "--abbrev-ref", "HEAD"]);
                if let Ok(output) = crate::reaper::output(&mut command) {
                    let branch = String::from_utf8(output.stdout).unwrap_or_default();
                    if output.status.success() && branch.trim() == layout::branch(lane) {
                        return Ok(dir);
                    }
                }
            }
            Err(error)
        }
    }
}
