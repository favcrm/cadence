//! Extracted RPC handlers and archive-batch helpers for [`super`].

use super::super::*;

const BATCH_MAX: usize = 50;

/// Parse a 1..=50 element archive/restore batch array without duplicate aliases.
fn archive_batch<T>(
    params: &Value,
    field: &str,
    kind: &str,
    entry_err: &str,
    parse: impl Fn(&Value) -> Option<(String, T)>,
) -> Result<Vec<(String, T)>> {
    let raw = params
        .get(field)
        .and_then(Value::as_array)
        .ok_or_else(|| Error::rejected(format!("{field} must be an explicit array")))?;
    if raw.is_empty() || raw.len() > BATCH_MAX {
        return Err(Error::rejected(format!(
            "{kind} batch must contain 1-{BATCH_MAX} aliases"
        )));
    }
    let mut seen = HashSet::new();
    let mut out = Vec::with_capacity(raw.len());
    for value in raw {
        let (alias, item) = parse(value).ok_or_else(|| Error::rejected(entry_err))?;
        if !seen.insert(alias.clone()) {
            return Err(Error::rejected(format!("duplicate {kind} alias: {alias}")));
        }
        out.push((alias, item));
    }
    Ok(out)
}

/// CAD-1239: explicit archive aliases, at most 50, no duplicates.
fn archive_aliases(params: &Value) -> Result<Vec<String>> {
    let err = "each archive alias must be a string";
    archive_batch(params, "aliases", "archive", err, |v| {
        Some((v.as_str()?.into(), ()))
    })
    .map(|items| items.into_iter().map(|(alias, _)| alias).collect())
}

fn archive_expected_digests(params: &Value) -> Result<Vec<(String, String)>> {
    let err = "each expected entry needs alias and digest";
    archive_batch(params, "expected", "archive", err, |v| {
        Some((
            v.get("alias")?.as_str()?.into(),
            v.get("digest")?.as_str()?.into(),
        ))
    })
}

fn archive_expected_revs(params: &Value) -> Result<Vec<(String, i64)>> {
    let err = "each expected entry needs alias and lifecycle_rev";
    archive_batch(params, "expected", "restore", err, |v| {
        Some((
            v.get("alias")?.as_str()?.into(),
            v.get("lifecycle_rev")?.as_i64()?,
        ))
    })
}

impl Shared {
    fn cleanup_removed_agent(&self, alias: &str, endpoint_kind: &str) {
        // Kill any fenced PTY pane before dropping state so no orphan session remains.
        if endpoint_kind == "pty" {
            pty_kill::kill_pane(&self.state_dir, alias, &self.provider_env, self.agent_uid);
        }
        self.open_attach.lock().unwrap().remove(alias);
        self.loaded_skills.lock().unwrap().remove(alias);
        self.remove_provider_log(alias);
    }

    fn agent_gc_args(&self, params: &Value, peer_pid: u32) -> Result<(AgentCaller, Option<f64>)> {
        reject_identity_fields(params, "agent gc")?;
        let caller = self.agent_caller(peer_pid, "agent gc")?;
        let older_than = params["older_than"].as_f64();
        timers::require_agent_gc_floor(older_than, params["force"].as_bool().unwrap_or(false))?;
        Ok((caller, older_than))
    }

    fn archive_operator_preflight(&self, verb: &str, params: &Value, peer_pid: u32) -> Result<()> {
        self.operator_connection(verb, params, peer_pid)?;
        reject_identity_fields(params, verb)
    }

    fn pty_pane_alive(&self, alias: &str, endpoint_kind: &str) -> bool {
        endpoint_kind == "pty"
            && adapter::pty::pane_alive(&self.state_dir, alias, &self.provider_env)
    }

    fn with_idle_archive_lock<T, R>(
        &self,
        expected: &[(String, T)],
        check_pty: bool,
        run: impl FnOnce(&Value) -> Result<R>,
    ) -> Result<R> {
        let lc = self.lifecycle.lock().unwrap();
        for (alias, _) in expected {
            if lc.owned(alias) || lc.stopping.contains(alias) {
                return Err(Error::rejected(format!("{alias}: lifecycle_owned")));
            }
            if check_pty {
                if let Some(agent) = self.store.agent_opt(alias)? {
                    if self.pty_pane_alive(alias, &agent.endpoint_kind) {
                        return Err(Error::rejected(format!("{alias}: pane_alive")));
                    }
                }
            }
        }
        let by = json!({"by": "operator", "by_kind": "operator-connection"});
        let out = run(&by)?;
        drop(lc);
        self.wake();
        Ok(out)
    }

    pub(super) fn rpc_update_drain(&self, params: &Value, peer_pid: u32) -> Result<Value> {
        self.operator_connection("update_drain", params, peer_pid)?;
        if params["on"].as_bool() == Some(true) {
            // Label is for reporting only; authority comes from the operator connection.
            let label = optional_str(params, "label").unwrap_or("operator");
            if label.is_empty()
                || label.len() > 200
                || label
                    .chars()
                    .any(|c| c.is_control() || c == '\n' || c == '\r')
            {
                return Err(Error::rejected(
                    "update_drain: label must be 1..=200 characters with no control characters",
                ));
            }
            let pending = crate::update::PendingUpdate {
                phase: optional_str(params, "phase")
                    .unwrap_or("draining")
                    .to_string(),
                target: required_str(params, "target")?.to_string(),
                from: optional_str(params, "from").map(str::to_string),
                by: label.to_string(),
                since: params["since"]
                    .as_f64()
                    .unwrap_or_else(crate::rollout::unix_now),
            };
            // CAD-561 r2: only the live rollout lease holder may drain the fleet.
            if !self.marker_is_the_lease_holders(&pending) {
                return Err(Error::rejected(format!(
                    "update_drain: the rollout lease is not held by '{label}' — \
                     the drain belongs to the live lease holder; claim the lease, then drain"
                )));
            }
            crate::update::write_pending(&self.state_dir, &pending)?;
            *self.draining.lock().unwrap() = Some(pending);
        } else {
            crate::update::clear_pending(&self.state_dir);
            *self.draining.lock().unwrap() = None;
        }
        self.wake();
        Ok(json!({
            "draining": self.draining(),
            "pending_update": self.pending_update().map(|p| p.to_json()),
        }))
    }

    pub(super) fn rpc_update_status(&self) -> Result<Value> {
        let pending = self.pending_update().map(|p| p.to_json());
        let waiting = self.inflight_turns()?;
        Ok(json!({
            "pending_update": pending,
            "waiting": waiting,
            "waiting_count": waiting.len(),
        }))
    }

    pub(super) fn rpc_agent_identity(&self, params: &Value, peer_pid: u32) -> Result<Value> {
        if !params.as_object().is_some_and(|fields| fields.is_empty()) {
            return Err(Error::rejected("agent identity accepts no fields"));
        }
        let Caller::Agent(verified) = self.caller_identity(peer_pid)? else {
            return Err(Error::rejected(
                "agent identity requires a verified agent endpoint",
            ));
        };
        // CAD-792: disclose only held turns readable by this registration's UID.
        let alias = verified.agent.alias.clone();
        let held = self.store.held_turns(&alias)?;
        let task_ids: Vec<_> = held.iter().filter_map(|m| m.task_id.as_deref()).collect();
        let scope = self.project_scope_for_caller(&AgentCaller::Agent(alias.clone()));
        let task_issues = self.store.task_issue_bindings(&task_ids);
        let private_denials = self.private_job_denials_for_read(params, None, None, peer_pid);
        let scope_ctx = match (&scope, &task_issues, &private_denials) {
            (Ok(s @ Some(_)), Ok(i), Ok(d)) => Some((s, i, d)),
            _ => None,
        };
        let mut running = Vec::new();
        for message in held {
            if !self.store.agent_reads_message(&message, &alias)? {
                continue;
            }
            let mut entry = json!({ "id": message.id, "turn_id": message.turn_id });
            let task_readable = scope_ctx.is_some_and(|(s, i, d)| {
                identity::scope_allows_message(s, &message, i) && !d.hides_message(&message)
            });
            if message.task_id.is_none() || task_readable {
                entry["task"] = json!(message.task_id);
            }
            // CAD-1641: derive app install/context only from the turn's verified stamp.
            if let Some(stamp) = self.store.message_app(&message.id)? {
                if let Some(v) = stamp.get("install_id") {
                    entry["app_install_id"] = v.clone();
                }
                if let Some(v) = stamp.get("context_id") {
                    entry["app_context_id"] = v.clone();
                }
            }
            running.push(entry);
        }
        let mut out = json!({"alias": alias, "running": running});
        let a = &verified.agent;
        if a.role == "reviewer"
            && a.provider == "omp"
            && a.endpoint_kind == "managed"
            && self.is_gateway_review(a)
        {
            out["hosted_review_role"] = json!(true);
        }
        if scope_ctx.is_none() {
            out["task_scope_unavailable"] = json!(true);
        }
        Ok(out)
    }

    pub(super) fn rpc_agent_requests(&self, params: &Value, peer_pid: u32) -> Result<Value> {
        let alias = self.resolve_alias(required_str(params, "alias")?)?;
        if self.store.app_material_endpoint(&alias)? {
            self.operator_connection_on_agent("app pending request inspection", params, peer_pid)?;
        }
        // CAD-506 / CAD-886: share `may_see_requests` with `agent_wait`.
        if !self.may_see_requests(&alias, peer_pid) {
            return Err(Error::rejected(format!(
                "agent requests refused: '{alias}'s pending rows disclose \
                 only to the operator, '{alias}' itself and its PM (caller rule, CAD-506)"
            )));
        }
        let mut requests: Vec<Value> = self
            .pending
            .lock()
            .unwrap()
            .iter()
            .filter(|(_, req)| req.alias == alias)
            .map(|(handle, req)| {
                json!({"request": handle, "method": req.method, "params": req.params})
            })
            .collect();
        // Durable staged-send effect rows survive restarts alongside in-memory requests.
        for row in self.store.platform_effects(Some(&alias))? {
            if row.state == "waiting" {
                requests.push(json!({
                    "request": row.request,
                    "method": "cadence/effect",
                    "params": row.to_record(),
                }));
            }
        }
        Ok(json!({"requests": requests}))
    }

    pub(super) fn rpc_job_list_dispatch(
        self: &Arc<Self>,
        params: &Value,
        peer_pid: u32,
    ) -> Result<Value> {
        // CAD-2215 test-only seam simulating a daemon that ignores relayed proofs.
        #[cfg(any(test, feature = "test-seam"))]
        if self.test_hooks.job_list_ignore_relay {
            let keys = ["public_session", "read_as", "cli_envelope"];
            if keys.iter().any(|k| params.get(*k).is_some()) {
                let mut stripped = params.clone();
                if let Some(fields) = stripped.as_object_mut() {
                    keys.iter().for_each(|k| {
                        fields.remove(*k);
                    });
                }
                return self.rpc_job_list(&stripped, peer_pid);
            }
        }
        self.rpc_job_list(params, peer_pid)
    }

    pub(super) fn rpc_agent_remove(&self, params: &Value, peer_pid: u32) -> Result<Value> {
        let alias = self.resolve_alias(required_str(params, "alias")?)?;
        let agent = self.store.agent(&alias)?;
        // CAD-304 S3: authorize before probing live endpoint/ownership state.
        let caller = self.authorize_agent_mutation(
            params,
            peer_pid,
            "agent remove",
            &agent,
            AgentMutation::Controlled,
        )?;
        let stop_err = |state| {
            Error::rejected(format!(
                "Agent '{alias}' {state} — run `cadence agent stop {alias}` first"
            ))
        };
        if agent.endpoint.is_some() && registry::has_actor(&agent.provider, &agent.endpoint_kind) {
            return Err(stop_err("still has a live endpoint"));
        }
        let notify = {
            let lc = self.lifecycle.lock().unwrap();
            if lc.owned(&alias) {
                return Err(stop_err("is still owned by a live actor"));
            }
            let force = params["force"].as_bool().unwrap_or(false);
            let notify = self
                .store
                .remove_agent(&alias, force, &caller_audit(&caller))?;
            // Lifecycle lock stays held across log removal against concurrent re-registration.
            self.cleanup_removed_agent(&alias, &agent.endpoint_kind);
            notify
        };
        for target in &notify {
            self.notify_agent(target);
        }
        self.wake();
        Ok(json!({"alias": alias, "state": "removed"}))
    }

    pub(super) fn rpc_agent_gc(&self, params: &Value, peer_pid: u32) -> Result<Value> {
        // CAD-304 S3: per-candidate caller rule matching `agent_remove`.
        let (caller, older_than) = self.agent_gc_args(params, peer_pid)?;
        let audit = caller_audit(&caller);
        let (candidates, not_permitted) = self.gc_partition(&caller, older_than)?;
        let mut removed = Vec::new();
        {
            let lc = self.lifecycle.lock().unwrap();
            for agent in candidates {
                if lc.owned(&agent.alias) {
                    continue;
                }
                // Open work refuses (CAD-284): skip, never force.
                if self.store.gc_remove_agent(&agent.alias, &audit).is_ok() {
                    self.cleanup_removed_agent(&agent.alias, &agent.endpoint_kind);
                    removed.push(agent.alias);
                }
            }
        }
        self.wake();
        let mut out = json!({"removed": removed});
        if !not_permitted.is_empty() {
            out["not_permitted"] = json!(not_permitted);
        }
        Ok(out)
    }

    pub(super) fn rpc_agent_gc_plan(&self, params: &Value, peer_pid: u32) -> Result<Value> {
        let (caller, older_than) = self.agent_gc_args(params, peer_pid)?;
        let (candidates, not_permitted, kept) = self.gc_plan(&caller, older_than)?;
        Ok(json!({
            "candidates": candidates,
            "not_permitted": not_permitted,
            "kept": kept,
        }))
    }

    pub(super) fn rpc_agent_archive_plan(&self, params: &Value, peer_pid: u32) -> Result<Value> {
        self.archive_operator_preflight("agent archive plan", params, peer_pid)?;
        let aliases = archive_aliases(params)?;
        let lc = self.lifecycle.lock().unwrap();
        let mut rows = Vec::new();
        for alias in &aliases {
            let plan = self.store.archive_plan(alias)?;
            let a = &plan.agent;
            let mut reasons = plan.reasons.clone();
            if lc.owned(alias) || lc.stopping.contains(alias) {
                reasons.push("lifecycle_owned".to_string());
            }
            if self.pty_pane_alive(alias, &a.endpoint_kind) {
                reasons.push("pane_alive".to_string());
            }
            rows.push(json!({
                "alias": a.alias,
                "eligible": reasons.is_empty(),
                "reasons": reasons,
                "lifecycle_rev": a.lifecycle_rev,
                "digest": plan.digest,
                "state": a.state,
                "enabled": a.enabled,
                "gc_keep": a.gc_keep,
                "archived": a.archived_at.is_some(),
                "open_messages": plan.open_messages,
                "open_tasks": plan.open_tasks,
            }));
        }
        Ok(json!({"aliases": rows}))
    }

    pub(super) fn rpc_agent_archive(&self, params: &Value, peer_pid: u32) -> Result<Value> {
        self.archive_operator_preflight("agent archive", params, peer_pid)?;
        let reason = required_str(params, "reason")?.to_string();
        let expected = archive_expected_digests(params)?;
        let plans = self.with_idle_archive_lock(&expected, true, |by| {
            self.store.archive_agents(&expected, &reason, by)
        })?;
        Ok(json!({
            "archived": plans.iter().map(|p| &p.agent.alias).collect::<Vec<_>>(),
        }))
    }

    pub(super) fn rpc_agent_restore(&self, params: &Value, peer_pid: u32) -> Result<Value> {
        self.archive_operator_preflight("agent restore", params, peer_pid)?;
        let expected = archive_expected_revs(params)?;
        let agents = self.with_idle_archive_lock(&expected, false, |by| {
            self.store.restore_agents(&expected, by)
        })?;
        Ok(json!({
            "restored": agents.iter().map(|a| &a.alias).collect::<Vec<_>>(),
        }))
    }

    pub(super) fn rpc_agent_resume(self: &Arc<Self>, params: &Value) -> Result<Value> {
        let alias = self.resolve_alias(required_str(params, "alias")?)?;
        let started = self.try_resume(&alias)?;
        let state = if started { "starting" } else { "attention" };
        Ok(json!({"alias": alias, "state": state}))
    }

    pub(super) fn rpc_project_work_approvals(&self, peer_pid: u32) -> Result<Value> {
        // CAD-2215: omit entries for unadmitted projects.
        let readable = self.readable_projects(peer_pid, "project_work_approvals")?;
        let mut approvals = self.store.work_approvals()?;
        approvals.retain(|key, _| readable.contains(key));
        Ok(json!({ "approvals": approvals }))
    }
}
