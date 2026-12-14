use super::ledger::{normalize_assignment_rows, unbound_provisional};
use super::operations::explain_409;
use super::*;

impl<H: CoordHttp> Coordinator<H> {
    pub fn new(http: H, org_id: String, ledger: PathBuf) -> Result<Self> {
        Self::open(http, org_id, ledger, None, None, String::new())
    }

    pub(super) fn open(
        http: H,
        org_id: String,
        ledger: PathBuf,
        subject_id: Option<String>,
        issuer: Option<String>,
        audience: String,
    ) -> Result<Self> {
        if !hosted_id(&org_id) {
            return Err(Error::rejected("workspace id is not a hosted id"));
        }
        if let Some(subject) = &subject_id {
            if !hosted_id(subject) {
                return Err(Error::rejected(
                    "session subject is not a directory user id",
                ));
            }
        }
        let _lock = remote_cli::assignment_coordination_lock(
            &ledger,
            remote_cli::AssignmentCoordinationLock::Ledger,
            Instant::now() + Duration::from_secs(5),
        )?;
        Ok(Self {
            http,
            org_id,
            org_slug: None,
            ledger,
            subject_id,
            issuer,
            audience,
            delivery_guard: None,
            #[cfg(test)]
            before_reservation: None,
            #[cfg(test)]
            before_lane_open: None,
        })
    }

    pub(super) fn with_ledger<T>(&self, body: impl FnOnce(&mut Ledger) -> Result<T>) -> Result<T> {
        let _lock = remote_cli::assignment_coordination_lock(
            &self.ledger,
            remote_cli::AssignmentCoordinationLock::Ledger,
            Instant::now() + Duration::from_secs(5),
        )?;
        let mut ledger = Ledger::load(&self.ledger, &self.org_id)?;
        let out = body(&mut ledger)?;
        ledger.save(&self.ledger, &self.org_id)?;
        Ok(out)
    }
    pub(super) fn assignment_lock(
        &self,
        assignment: &str,
    ) -> Result<remote_cli::AssignmentCoordinationGuard> {
        remote_cli::assignment_coordination_lock(
            &self.ledger,
            remote_cli::AssignmentCoordinationLock::Assignment {
                organization: &self.org_id,
                assignment,
            },
            Instant::now() + Duration::from_secs(5),
        )
    }

    pub(super) fn base(&self) -> String {
        assignment_prefix(&self.org_id)
    }
    pub(super) fn ensure_active(&self) -> Result<()> {
        if self.delivery_guard.as_ref().is_some_and(|active| !active()) {
            return Err(Error::busy_coded(
                "binding_cancelled",
                "the original local workspace binding is no longer active",
            ));
        }
        Ok(())
    }

    pub(super) fn exchange(
        &mut self,
        method: &str,
        path: &str,
        body: Option<&Value>,
    ) -> Result<Value> {
        if method == "POST" {
            self.ensure_active()?;
        }
        let reply = self.http.send(method, path, body)?;
        if method == "POST" {
            let code = reply.body.get("code").and_then(Value::as_str);
            return match (reply.status, code) {
                (200 | 201, _) => Ok(reply.body),
                (400, Some("invalid_request")) => Err(Error::invalid(
                    "invalid_request",
                    "the board refused this request body as invalid; nothing was recorded",
                )),
                (404, Some("not_found")) => Err(Error::invalid(
                    "api_missing",
                    "the requested hosted assignment was not found",
                )),
                (413, Some("payload_too_large")) => Err(Error::invalid(
                    "payload_too_large",
                    "the board refused this request body as too large",
                )),
                (
                    409,
                    Some("idempotency_conflict" | "hosted_execution_unavailable" | "not_claimable"),
                ) => Err(explain_409(&reply.body)),
                (409, Some("fenced")) if path.ends_with("/report") => Err(Error::unknown_coded(
                    "fenced",
                    assignment_unknown(&self.org_id, path, body).to_string(),
                )),
                _ => Err(assignment_unknown(&self.org_id, path, body)),
            };
        }
        if (300..400).contains(&reply.status) {
            return Err(Error::invalid(
                "redirect",
                "remote redirect refused; nothing was followed and nothing ran locally",
            ));
        }
        match reply.status {
            200 | 201 => Ok(reply.body),
            401 | 403 => Err(Error::rejected(
                "the hosted org refused this session — run `cadence login` again; nothing ran locally",
            )),
            400 => Err(Error::invalid(
                "invalid_request",
                "the board refused this request body as invalid; a field it does not know is the usual cause, and nothing was recorded",
            )),
            404 => Err(Error::invalid(
                "api_missing",
                "hosted local-assignment routes are not on this board yet; nothing ran locally and no container verb was sent",
            )),
            409 => Err(explain_409(&reply.body)),
            _ => Err(Error::invalid(
                "unavailable",
                "hosted assignment coordination is unavailable; nothing ran locally",
            )),
        }
    }

    pub(super) fn parse_owned(&self, value: &Value) -> Result<Assignment> {
        let assignment = parse_assignment(value)?;
        if assignment.organization_id != self.org_id {
            return Err(Error::invalid(
                "cross_workspace",
                "the board returned another workspace; nothing ran locally",
            ));
        }
        Ok(assignment)
    }

    pub(super) fn client_agent_id(&self) -> Result<String> {
        self.with_ledger(|ledger| Ok(ledger.client_agent_id.clone()))
    }

    pub(super) fn stored_alias(&self) -> Result<Option<String>> {
        self.with_ledger(|ledger| Ok(ledger.alias.clone()))
    }
    pub fn configured_alias(&self) -> Result<Option<String>> {
        self.stored_alias()
    }

    pub fn bind_alias(&self, alias: &str) -> Result<String> {
        let alias = alias_name(alias)?;
        self.with_ledger(|ledger| {
            ledger.alias = Some(alias.clone());
            Ok(alias)
        })
    }

    pub(super) fn default_target(&self) -> Result<Option<String>> {
        if self.stored_alias()?.is_none() {
            return Ok(None);
        }
        self.subject_id.clone().map(Some).ok_or_else(|| {
            Error::invalid(
                "config_required",
                "this workspace login has no directory subject, so dispatch cannot select you; nothing was sent",
            )
        })
    }

    pub(super) fn queue(
        &mut self,
        issue: &str,
        action: &str,
        target: Option<&str>,
    ) -> Result<Assignment> {
        self.queue_profile(issue, action, target, None)
    }

    pub(super) fn queue_profile(
        &mut self,
        issue: &str,
        action: &str,
        target: Option<&str>,
        profile: Option<&str>,
    ) -> Result<Assignment> {
        if !hosted_id(issue) {
            return Err(Error::rejected("issue id is not a hosted id"));
        }
        // Both start modes reserve their creation intent under the same issue lock.
        let _issue_lock = self.assignment_lock(issue)?;
        if self.repo_free_pending(issue)? {
            return Err(Error::rejected(
                "an unresolved repo-free creation exists for this issue; reconcile it first",
            ));
        }
        self.queue_kind_profile(issue, action, target, None, profile, false)
    }

    pub(super) fn queue_kind(
        &mut self,
        issue: &str,
        action: &str,
        target: Option<&str>,
        kind: Option<&str>,
        first_create: bool,
    ) -> Result<Assignment> {
        self.queue_kind_profile(issue, action, target, kind, None, first_create)
    }

    pub(super) fn queue_kind_profile(
        &mut self,
        issue: &str,
        action: &str,
        target: Option<&str>,
        kind: Option<&str>,
        profile: Option<&str>,
        first_create: bool,
    ) -> Result<Assignment> {
        if let Some(profile) = profile {
            if !prefixed_id(profile, "ap_") {
                return Err(Error::rejected(
                    "--profile must be a hosted profile id (ap_…)",
                ));
            }
        }
        let body = self.with_ledger(|ledger| {
            if !hosted_id(issue) {
                return Err(Error::rejected("issue id is not a hosted id"));
            }
            if let Some(target) = target {
                if !hosted_id(target) {
                    return Err(Error::rejected("--to must be a directory user id"));
                }
            }
            let key = attempt_key(issue, action, target);
            if ledger.attempts.values().any(|attempt| {
                attempt.issue_id == issue
                    && (attempt.retired_lane_guard
                        || attempt.reassign_fingerprint.as_deref() == Some("cancel"))
            }) {
                return Err(Error::rejected(format!(
                    "the previous cancellation for {issue} is not released or reconciled; \
                     inspect its original operation and lane before starting another assignment"
                )));
            }
            let assignment_id = ledger
                .create_aliases
                .get(&key)
                .map(|alias| alias.assignment_id.clone())
                .or_else(|| {
                    ledger
                        .attempts
                        .get(&key)
                        .and_then(|attempt| attempt.assignment_id.clone())
                });
            if let Some(id) = &assignment_id {
                normalize_assignment_rows(ledger, id)?;
            }
            if ledger.create_aliases.contains_key(&key) && ledger.attempts.contains_key(&key) {
                return Err(Error::rejected(
                    "the assignment creation receipt is ambiguous",
                ));
            }
            let custody_key = if let Some(alias) = ledger.create_aliases.get(&key) {
                ledger
                    .attempts
                    .iter()
                    .find(|(_, attempt)| {
                        attempt.assignment_id.as_deref() == Some(alias.assignment_id.as_str())
                            && attempt.issue_id == issue
                    })
                    .map(|(key, _)| key.clone())
                    .ok_or_else(|| Error::rejected("the assignment creation custody is missing"))?
            } else {
                key.clone()
            };
            let finished = ledger.attempts.get(&custody_key).is_some_and(|attempt| {
                matches!(attempt.state.as_str(), "result" | "failed" | "cancelled")
            });
            if finished {
                let previous_lane = ledger
                    .attempts
                    .get(&custody_key)
                    .and_then(|attempt| attempt.worktree.as_deref());
                if let Some(path) = previous_lane {
                    if recorded_lane_present(path) {
                        return Err(Error::rejected(format!(
                            "the previous finished lane for {issue} at {path:?} is not released; \
                             inspect it and use `cadence --org <workspace> issue finish \
                             {issue} --worktree <path>` before starting another assignment"
                        )));
                    }
                }
                if let Some(attempt) = ledger.attempts.remove(&custody_key) {
                    if let Some(id) = attempt.assignment_id {
                        ledger
                            .create_aliases
                            .retain(|_, alias| alias.assignment_id != id);
                    }
                }
            }
            let create_id = if let Some(alias) = ledger.create_aliases.get(&key) {
                alias.operation_id.clone()
            } else {
                ledger
                    .attempts
                    .entry(key)
                    .or_insert_with(|| Attempt {
                        operation_id: operation_id(),
                        issue_id: issue.to_string(),
                        action: action.to_string(),
                        target: target.map(str::to_string),
                        assignment_id: None,
                        generation: None,
                        claim_id: None,
                        state: "preparing".to_string(),
                        fenced: false,
                        reassign_operation_id: None,
                        reassign_fingerprint: None,
                        reassign_expected_generation: None,
                        worktree: None,
                        lane: None,
                        lane_claim: None,
                        lane_generation: None,
                        retired_lane_guard: false,
                        kickoff_message: None,
                        kickoff_reserved: None,
                        origin_claim_id: None,
                        origin_generation: None,
                        session_profile: None,
                        handoff: None,
                        lane_repo: None,
                        lane_alias: None,
                        lane_runner_id: None,
                        retry_lane: None,
                        retry_worktree: None,
                        retry_repo: None,
                    })
                    .operation_id
                    .clone()
            };
            let mut body = json!({
                "version": VERSION,
                "organization_id": self.org_id,
                "idempotency_key": create_id,
                "issue_id": issue,
                "action": action,
                "execution": "local",
                "identity_kind": "local_worker",
            });
            if let Some(target) = target {
                body["target"] = json!(target);
            }
            if let Some(kind) = kind {
                body["work_kind"] = json!(kind);
            }
            if let Some(profile) = profile {
                body["profile_id"] = json!(profile);
            }
            Ok(body)
        })?;
        let path = self.base();
        let value = match self.exchange("POST", &path, Some(&body)) {
            Ok(value) => value,
            Err(error)
                if kind.is_some() && first_create && error.code() == Some("invalid_request") =>
            {
                let key = attempt_key(issue, action, target);
                let removed = self.with_ledger(|ledger| {
                    if ledger.attempts.get(&key).is_some_and(|attempt| {
                        unbound_provisional(attempt)
                            && body["idempotency_key"].as_str()
                                == Some(attempt.operation_id.as_str())
                    }) {
                        ledger.attempts.remove(&key);
                        return Ok(true);
                    }
                    Ok(false)
                })?;
                if removed {
                    self.repo_free_remove(issue)?;
                }
                return Err(error);
            }
            Err(error) => return Err(error),
        };
        let assignment = self
            .parse_owned(&value)
            .map_err(|_| assignment_unknown(&self.org_id, &path, Some(&body)))?;
        if assignment.issue_id != issue
            || assignment.target.as_deref() != target
            || (kind.is_some()
                && (assignment.action != action || assignment.unsupported_kind.as_deref() != kind))
        {
            return Err(assignment_unknown(&self.org_id, &path, Some(&body)));
        }
        let key = attempt_key(issue, action, target);
        let creation_id = body["idempotency_key"]
            .as_str()
            .ok_or_else(|| Error::rejected("assignment creation receipt is missing"))?;
        self.with_ledger(|ledger| {
            let discovered_key = format!("discovered:{}", assignment.assignment_id);
            if let Some(discovered) = ledger.attempts.get(&discovered_key) {
                if discovered.assignment_id.as_deref() != Some(assignment.assignment_id.as_str())
                    || discovered.issue_id != issue
                    || discovered.action != assignment.action
                {
                    return Err(Error::rejected("the discovered assignment conflicts"));
                }
            }
            normalize_assignment_rows(ledger, &assignment.assignment_id)?;
            if let Some(alias) = ledger.create_aliases.get(&key) {
                if alias.operation_id != creation_id
                    || alias.assignment_id != assignment.assignment_id
                    || ledger.attempts.contains_key(&key)
                {
                    return Err(Error::rejected("the assignment creation receipt changed"));
                }
            } else {
                let attempt = ledger
                    .attempts
                    .get(&key)
                    .filter(|attempt| attempt.operation_id == creation_id)
                    .ok_or_else(|| Error::rejected("the assignment creation record changed"))?;
                if attempt.issue_id != issue
                    || attempt.action != action
                    || (attempt.assignment_id.is_none()
                        && (attempt.target.as_deref() != target || !unbound_provisional(attempt)))
                    || attempt
                        .assignment_id
                        .as_ref()
                        .is_some_and(|id| id != &assignment.assignment_id)
                {
                    return Err(Error::rejected(
                        "the provisional assignment custody changed",
                    ));
                }
                if attempt.assignment_id.is_none() {
                    let existing = ledger.attempts.iter().find_map(|(existing_key, existing)| {
                        (existing.assignment_id.as_deref()
                            == Some(assignment.assignment_id.as_str()))
                        .then(|| (existing_key.clone(), existing.issue_id == issue))
                    });
                    if let Some((existing_key, same_issue)) = existing {
                        if !same_issue {
                            return Err(Error::rejected("the existing assignment conflicts"));
                        }
                        if existing_key == discovered_key {
                            let mut discovered =
                                ledger.attempts.remove(&existing_key).ok_or_else(|| {
                                    Error::rejected("the discovered assignment disappeared")
                                })?;
                            discovered.operation_id = creation_id.to_string();
                            discovered.action = action.to_string();
                            ledger.attempts.insert(key.clone(), discovered);
                        } else {
                            ledger.attempts.remove(&key);
                            ledger.create_aliases.insert(
                                key.clone(),
                                CreateAlias {
                                    operation_id: creation_id.to_string(),
                                    assignment_id: assignment.assignment_id.clone(),
                                },
                            );
                        }
                    }
                }
            }
            let attempt = if ledger.create_aliases.contains_key(&key) {
                ledger.attempts.values_mut().find(|attempt| {
                    attempt.assignment_id.as_deref() == Some(assignment.assignment_id.as_str())
                        && attempt.issue_id == issue
                })
            } else {
                ledger.attempts.get_mut(&key)
            }
            .ok_or_else(|| Error::rejected("the assignment creation custody disappeared"))?;
            stamp(attempt, &assignment);
            Ok(())
        })
        .map_err(|error| {
            assignment_custody_failed(&self.org_id, "queue", &assignment, &body, error)
        })?;
        Ok(assignment)
    }

    pub(super) fn list_state(&mut self, state: Option<&str>) -> Result<Vec<Assignment>> {
        let mut path = self.base();
        if let Some(state) = state {
            path.reserve(7 + state.len());
            path.push_str("?state=");
            path.push_str(state);
        }
        let value = self.exchange("GET", &path, None)?;
        if value.get("version").and_then(Value::as_str) != Some(VERSION) {
            return Err(Error::rejected(
                "assignment list is not the assignment contract",
            ));
        }
        let rows = value
            .get("assignments")
            .and_then(Value::as_array)
            .ok_or_else(|| Error::rejected("assignment list is missing"))?;
        rows.iter().map(|row| self.parse_owned(row)).collect()
    }
    /// Exhaust recovery before adopting its watermark. The ledger's original
    /// generation and claim fences also apply to every snapshot observation.
    pub(super) fn snapshot(&mut self) -> Result<(u64, Vec<Assignment>)> {
        let mut watermark = None;
        let mut after: Option<String> = None;
        let mut rows = Vec::new();
        loop {
            let mut path = format!("{}/snapshot", self.base());
            if let (Some(after), Some(watermark)) = (&after, watermark) {
                path.push_str(&format!("?after_id={after}&watermark={watermark}"));
            }
            let value = self.exchange("GET", &path, None)?;
            let page_watermark = value["watermark"]
                .as_u64()
                .ok_or_else(|| Error::rejected("snapshot watermark is missing"))?;
            if value["version"].as_str() != Some(events::VERSION)
                || watermark.is_some_and(|prior| prior != page_watermark)
            {
                return Err(Error::rejected("snapshot contract or watermark changed"));
            }
            watermark = Some(page_watermark);
            let page = value["assignments"]
                .as_array()
                .filter(|page| page.len() <= 50)
                .ok_or_else(|| Error::rejected("snapshot page is invalid"))?;
            for item in page {
                let row = self.parse_owned(item)?;
                if after
                    .as_ref()
                    .is_some_and(|after| row.assignment_id <= *after)
                    || rows
                        .last()
                        .is_some_and(|prior: &Assignment| prior.assignment_id >= row.assignment_id)
                {
                    return Err(Error::rejected("snapshot did not advance"));
                }
                self.remember_discovered(&row)?;
                rows.push(row);
            }
            match &value["after_id"] {
                Value::Null => return Ok((page_watermark, rows)),
                Value::String(next)
                    if prefixed_id(next, "hla_")
                        && after.as_ref().is_none_or(|prior| next > prior)
                        && rows.last().is_some_and(|row| &row.assignment_id == next) =>
                {
                    after = Some(next.clone());
                }
                _ => return Err(Error::rejected("snapshot continuation is invalid")),
            }
        }
    }

    pub(super) fn live_assignments(&mut self, resume_blocked: bool) -> Result<Vec<Assignment>> {
        let states = ["waiting", "queued", "running", "blocked"];
        let count = if resume_blocked { 4 } else { 3 };
        let mut rows = Vec::new();
        for &state in states.iter().take(count) {
            rows.extend(self.list_state(Some(state))?);
        }
        // A row can move between state queries. Keep the newest generation
        // and latest observation without copying assignment identities.
        let query_order = |state: &str| {
            states
                .iter()
                .position(|candidate| *candidate == state)
                .unwrap_or(0)
        };
        rows.sort_unstable_by(|left, right| {
            left.assignment_id
                .cmp(&right.assignment_id)
                .then_with(|| right.generation.cmp(&left.generation))
                .then_with(|| query_order(&right.state).cmp(&query_order(&left.state)))
        });
        rows.dedup_by(|next, prior| next.assignment_id == prior.assignment_id);
        Ok(rows)
    }

    pub(super) fn claim(&mut self, assignment: &Assignment) -> Result<Assignment> {
        let client_agent_id = self.client_agent_id()?;
        self.claim_as(assignment, &client_agent_id)
    }

    /// Claim as an explicit client. A bound local alias uses its own stored
    /// id; a profile-scoped session (CAD-1964) uses one derived from the
    /// profile, so the board can tell the two apart and refuse a report from
    /// the wrong holder.
    pub(super) fn claim_as(
        &mut self,
        assignment: &Assignment,
        client_agent_id: &str,
    ) -> Result<Assignment> {
        self.claim_with_profile(assignment, client_agent_id, None)
    }

    /// Claim naming the profile the session runs under. The profile is
    /// descriptive: the board still authorizes the human subject, the target
    /// and this generation, and a claim made without one keeps the existing
    /// registered-agent rule.
    pub(super) fn claim_with_profile(
        &mut self,
        assignment: &Assignment,
        client_agent_id: &str,
        profile: Option<&str>,
    ) -> Result<Assignment> {
        self.claim_profile_kind(assignment, client_agent_id, profile, None, None)
    }

    pub(super) fn claim_profile_kind(
        &mut self,
        assignment: &Assignment,
        client_agent_id: &str,
        profile: Option<&str>,
        kind: Option<&str>,
        session_key: Option<&str>,
    ) -> Result<Assignment> {
        if kind.is_none() {
            if let Some(refusal) = assignment.work_kind_refusal() {
                return Err(refusal);
            }
        } else if assignment.unsupported_kind.as_deref() != kind {
            return Err(Error::rejected(
                "assignment work kind does not match the requested kind",
            ));
        }
        self.remember_discovered(assignment)?;
        let mut body = json!({
            "version": VERSION,
            "organization_id": self.org_id,
            "expected_generation": assignment.generation,
            "client_agent_id": client_agent_id,
        });
        let mut expected_profile = profile.is_some();
        if let Some(profile) = profile {
            body["profile_id"] = json!(profile);
        }
        if let Some(kind) = kind {
            body["work_kind"] = json!(kind);
        }
        if let Some(key) = session_key {
            body["session_key"] = json!(key);
        }
        let fresh_claim = assignment.claim_id.is_none();
        let path = format!("{}/{}/claim", self.base(), assignment.assignment_id);
        let value = match self.exchange("POST", &path, Some(&body)) {
            Ok(value) => value,
            // A board that predates profile claims refuses the extra field as
            // an invalid body before any effect. The profile is descriptive,
            // never authority, so claiming without it is the same claim under
            // the same client id — say so, and keep the fence.
            Err(error)
                if kind.is_none()
                    && profile.is_some()
                    && error.code() == Some("invalid_request") =>
            {
                eprintln!(
                    "cadence: this board does not accept a profile on a claim; claiming without \
                     it — the profile is not recorded here"
                );
                expected_profile = false;
                let retry = json!({
                    "version": VERSION,
                    "organization_id": self.org_id,
                    "expected_generation": assignment.generation,
                    "client_agent_id": client_agent_id,
                });
                self.exchange("POST", &path, Some(&retry))?
            }
            Err(error) => return Err(error),
        };
        let claimed = self
            .parse_owned(&value)
            .map_err(|_| assignment_unknown(&self.org_id, &path, Some(&body)))?;
        if expected_profile
            && profile.is_some_and(|profile| {
                value.get("profile_id").and_then(Value::as_str) != Some(profile)
            })
        {
            return Err(assignment_unknown(&self.org_id, &path, Some(&body)));
        }
        if claimed.assignment_id != assignment.assignment_id
            || claimed.generation != assignment.generation
            || claimed.issue_id != assignment.issue_id
            || claimed.client_agent_id.as_deref() != Some(client_agent_id)
            || claimed.claim_id.is_none()
            || claimed.state != "running"
            || kind.is_some_and(|kind| claimed.unsupported_kind.as_deref() != Some(kind))
            || session_key.is_some_and(|key| claimed.session_key.as_deref() != Some(key))
            || (kind.is_some() && claimed.reported_head_sha.is_some())
            || (kind.is_some()
                && (claimed.action != assignment.action || claimed.target != assignment.target))
        {
            return Err(assignment_unknown(&self.org_id, &path, Some(&body)));
        }
        self.with_ledger(|ledger| {
            let mut found = false;
            for attempt in ledger.attempts.values_mut() {
                if attempt.assignment_id.as_deref() == Some(claimed.assignment_id.as_str())
                    || (attempt.assignment_id.is_none()
                        && attempt.issue_id == claimed.issue_id
                        && attempt.action == claimed.action
                        && attempt.target == claimed.target)
                {
                    stamp(attempt, &claimed);
                    found = true;
                }
            }
            if !found {
                let mut attempt = Attempt {
                    operation_id: operation_id(),
                    issue_id: claimed.issue_id.clone(),
                    action: claimed.action.clone(),
                    target: None,
                    assignment_id: None,
                    generation: None,
                    claim_id: None,
                    state: "discovered".to_string(),
                    fenced: false,
                    reassign_operation_id: None,
                    reassign_fingerprint: None,
                    reassign_expected_generation: None,
                    worktree: None,
                    lane: None,
                    lane_claim: None,
                    lane_generation: None,
                    retired_lane_guard: false,
                    kickoff_message: None,
                    kickoff_reserved: None,
                    origin_claim_id: None,
                    origin_generation: None,
                    session_profile: None,
                    handoff: None,
                    lane_repo: None,
                    lane_alias: None,
                    lane_runner_id: None,
                    retry_lane: None,
                    retry_worktree: None,
                    retry_repo: None,
                };
                stamp(&mut attempt, &claimed);
                ledger
                    .attempts
                    .insert(format!("discovered:{}", claimed.assignment_id), attempt);
            }
            // Only a claim this client just acquired can be proven never to
            // have been handed off. A replay of a claim already on the board —
            // legacy, another ledger or a restart — leaves the marker absent.
            if fresh_claim {
                let claim = claimed.claim_id.as_deref().ok_or_else(|| {
                    Error::rejected("the claim has no id; provenance was not recorded")
                })?;
                for attempt in ledger.attempts.values_mut() {
                    if attempt.assignment_id.as_deref() == Some(claimed.assignment_id.as_str())
                        && attempt.claim_id.as_deref() == Some(claim)
                    {
                        attempt.handoff = Some(Handoff {
                            claim_id: claim.to_string(),
                            generation: claimed.generation,
                            external: profile.is_some(),
                        });
                    }
                }
            }
            Ok(())
        })
        .map_err(|error| {
            assignment_custody_failed(&self.org_id, "claim", &claimed, &body, error)
        })?;
        // The confirmed row is authoritative, but must never start unsupported work.
        if kind.is_none() {
            if let Some(refusal) = claimed.confirmed_kind_refusal("claim") {
                return Err(refusal);
            }
        }
        Ok(claimed)
    }

    /// Record a board row before claim, reassign, or delivery. A known row
    /// is stamped again, including when another process already claimed the
    /// replacement, so the old kickoff is not treated as delivered.
    pub(super) fn remember_discovered(&self, assignment: &Assignment) -> Result<()> {
        self.with_ledger(|ledger| {
            let mut found = false;
            for attempt in ledger.attempts.values_mut() {
                if attempt.assignment_id.as_deref() == Some(assignment.assignment_id.as_str()) {
                    stamp(attempt, assignment);
                    found = true;
                }
            }
            if found {
                return Ok(());
            }
            let mut attempt = Attempt {
                operation_id: operation_id(),
                issue_id: assignment.issue_id.clone(),
                action: assignment.action.clone(),
                target: assignment.target.clone(),
                assignment_id: None,
                generation: None,
                claim_id: None,
                state: "discovered".to_string(),
                fenced: false,
                reassign_operation_id: None,
                reassign_fingerprint: None,
                reassign_expected_generation: None,
                worktree: None,
                lane: None,
                lane_claim: None,
                lane_generation: None,
                retired_lane_guard: false,
                kickoff_message: None,
                kickoff_reserved: None,
                origin_claim_id: None,
                origin_generation: None,
                session_profile: None,
                handoff: None,
                lane_repo: None,
                lane_alias: None,
                lane_runner_id: None,
                retry_lane: None,
                retry_worktree: None,
                retry_repo: None,
            };
            stamp(&mut attempt, assignment);
            ledger
                .attempts
                .insert(format!("discovered:{}", assignment.assignment_id), attempt);
            Ok(())
        })
    }
}
