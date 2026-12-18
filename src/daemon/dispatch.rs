//! RPC caller admission and the single daemon verb dispatch table.

use super::*;

/// CAD-1239: explicit archive aliases, at most 50, no duplicates.
fn archive_aliases(params: &Value) -> Result<Vec<String>> {
    let raw = params
        .get("aliases")
        .and_then(Value::as_array)
        .ok_or_else(|| Error::rejected("aliases must be an explicit array"))?;
    if raw.is_empty() || raw.len() > 50 {
        return Err(Error::rejected("archive batch must contain 1-50 aliases"));
    }
    let mut seen = std::collections::HashSet::new();
    let mut out = Vec::new();
    for value in raw {
        let alias = value
            .as_str()
            .ok_or_else(|| Error::rejected("each archive alias must be a string"))?
            .to_string();
        if !seen.insert(alias.clone()) {
            return Err(Error::rejected(format!("duplicate archive alias: {alias}")));
        }
        out.push(alias);
    }
    Ok(out)
}

fn archive_expected_digests(params: &Value) -> Result<Vec<(String, String)>> {
    let raw = params
        .get("expected")
        .and_then(Value::as_array)
        .ok_or_else(|| Error::rejected("expected must be an explicit array"))?;
    if raw.is_empty() || raw.len() > 50 {
        return Err(Error::rejected("archive batch must contain 1-50 aliases"));
    }
    let mut seen = std::collections::HashSet::new();
    let mut out = Vec::new();
    for value in raw {
        let alias = value
            .get("alias")
            .and_then(Value::as_str)
            .ok_or_else(|| Error::rejected("each expected entry needs alias and digest"))?
            .to_string();
        let digest = value
            .get("digest")
            .and_then(Value::as_str)
            .ok_or_else(|| Error::rejected("each expected entry needs alias and digest"))?
            .to_string();
        if !seen.insert(alias.clone()) {
            return Err(Error::rejected(format!("duplicate archive alias: {alias}")));
        }
        out.push((alias, digest));
    }
    Ok(out)
}

fn archive_expected_revs(params: &Value) -> Result<Vec<(String, i64)>> {
    let raw = params
        .get("expected")
        .and_then(Value::as_array)
        .ok_or_else(|| Error::rejected("expected must be an explicit array"))?;
    if raw.is_empty() || raw.len() > 50 {
        return Err(Error::rejected("restore batch must contain 1-50 aliases"));
    }
    let mut seen = std::collections::HashSet::new();
    let mut out = Vec::new();
    for value in raw {
        let alias = value
            .get("alias")
            .and_then(Value::as_str)
            .ok_or_else(|| Error::rejected("each expected entry needs alias and lifecycle_rev"))?
            .to_string();
        let rev = value
            .get("lifecycle_rev")
            .and_then(Value::as_i64)
            .ok_or_else(|| Error::rejected("each expected entry needs alias and lifecycle_rev"))?;
        if !seen.insert(alias.clone()) {
            return Err(Error::rejected(format!("duplicate restore alias: {alias}")));
        }
        out.push((alias, rev));
    }
    Ok(out)
}

pub(super) fn verify_review_binding(
    state_dir: &std::path::Path,
    message_id: &str,
    org: &str,
    role: &str,
    bound: &crate::local_assignment::reporting::HostedBindingTarget,
) -> Result<()> {
    if bound.org != org
        || bound.work_kind.as_deref() != Some("review")
        || bound.omp_review_role.as_deref() != Some(role)
        || crate::local_assignment::reporting::hosted_binding_target(state_dir, message_id)?
            .as_ref()
            != Some(bound)
    {
        return Err(Error::rejected("a live assigned OMP reviewer is required"));
    }
    Ok(())
}

impl Shared {
    // ---- dispatch ----

    // Refresh only a daemon-issued slot. The caller chooses neither the
    // message nor the claim and never receives the member's login.
    fn rpc_hosted_review_refresh(&self, params: &Value, peer_pid: u32) -> Result<Value> {
        let refused = || Error::rejected("a live assigned OMP reviewer is required");
        if !params.as_object().is_some_and(|fields| {
            fields.len() == 2 && fields.contains_key("org") && fields.contains_key("turn_id")
        }) {
            return Err(Error::rejected(
                "hosted review refresh accepts only org and turn_id",
            ));
        }
        let org = required_str(params, "org")?;
        let turn_id = required_str(params, "turn_id")?;
        let Caller::Agent(verified) = self.caller_identity(peer_pid)? else {
            return Err(refused());
        };
        let agent = &verified.agent;
        let role = agent
            .params
            .as_ref()
            .and_then(|p| p["omp_review_role"].as_str())
            .ok_or_else(refused)?;
        if agent.role != "reviewer" || agent.provider != "omp" || agent.endpoint_kind != "managed" {
            return Err(refused());
        }
        let held = self.store.held_turns(&agent.alias)?;
        let [message] = held.as_slice() else {
            return Err(refused());
        };
        if !self.store.agent_reads_message(message, &agent.alias)?
            || message.turn_id.as_deref() != Some(turn_id)
        {
            return Err(refused());
        }
        let authority = self
            .active_review_authority(&agent.alias, &message.id)
            .ok_or_else(refused)?;
        let bound = &authority.binding;
        verify_review_binding(&self.state_dir, &message.id, org, role, bound)?;
        let credential = crate::local_assignment::reporting::refresh_review_credential(
            bound,
            &authority.issue_id,
            &authority.profile_id,
            &authority.review_id,
            &authority.review_target,
        )?;
        if self
            .active_review_authority(&agent.alias, &message.id)
            .as_ref()
            != Some(&authority)
            || crate::local_assignment::reporting::hosted_binding_target(
                &self.state_dir,
                &message.id,
            )?
            .as_ref()
                != Some(bound)
        {
            return Err(refused());
        }
        Ok(json!({
            "org": bound.org, "endpoint": bound.endpoint, "organization_id": bound.organization_id,
            "subject_id": bound.subject_id, "issuer": bound.issuer,
            "assignment_id": bound.assignment_id, "claim_id": bound.claim_id, "generation": bound.generation,
            "review_id": authority.review_id, "reviewer_role": role, "credential": credential
        }))
    }

    /// The socket peer's `SO_PEERCRED` pid binds slot and approval-answer
    /// caller identity; clients cannot supply this identity. Every
    /// answer leaves through [`Self::withhold_turn_tokens`] (CAD-375).
    pub fn dispatch(
        self: &Arc<Self>,
        method: &str,
        params: &Value,
        peer_pid: u32,
    ) -> Result<Value> {
        // CAD-339: what the master may never do is refused here, before
        // any method runs — a refusal leaves no write.
        self.master_policy(method, params, peer_pid)?;
        if self.execution_mode.fenced() && !crate::backup::portable_fence::allows(method) {
            return Err(crate::backup::portable_fence::fence_refusal(method));
        }
        // CAD-1380: a member-bound assistant alias (`assist-*`) is
        // likewise refused anything outside its own scoped surface —
        // before any method runs — so a member agent never widens into
        // generic worker verbs (other agents, issues, wiki, dispatch,
        // operator effects).
        self.member_assist_policy(method, params, peer_pid)?;
        // Simulate a rolling-version daemon that ignores this read's relay
        // proof. The actual request has already passed the test daemon's
        // caller/target guard; only the chosen response is made unscoped.
        #[cfg(any(test, feature = "test-seam"))]
        let legacy_params = {
            let bit = match method {
                "agent_list" => 1,
                "agent_show" => 2,
                "agent_events" => 4,
                _ => 0,
            };
            if bit != 0
                && self
                    .test_hooks
                    .agent_reads_ignore_relay
                    .as_ref()
                    .is_some_and(|flag| flag.load(Ordering::Acquire) & bit != 0)
                && ["public_session", "read_as", "cli_envelope"]
                    .iter()
                    .any(|name| params.get(*name).is_some())
            {
                let mut unscoped = params.clone();
                if let Some(fields) = unscoped.as_object_mut() {
                    for name in ["public_session", "read_as", "cli_envelope"] {
                        fields.remove(name);
                    }
                }
                Some(unscoped)
            } else {
                None
            }
        };
        #[cfg(any(test, feature = "test-seam"))]
        let params = legacy_params.as_ref().unwrap_or(params);
        let answer = self.dispatch_method(method, params, peer_pid)?;
        Ok(self.withhold_turn_tokens(answer, peer_pid))
    }

    fn dispatch_method(
        self: &Arc<Self>,
        method: &str,
        params: &Value,
        peer_pid: u32,
    ) -> Result<Value> {
        // CAD-384: the one caller rule, before any method runs — a
        // refusal leaves no write. An admitted request may come back
        // with its attribution field stamped to the caller.
        let stamped = self.caller_gate(method, params, peer_pid)?;
        let params = stamped.as_ref().unwrap_or(params);
        self.refuse_legacy_protected_authority(method, params, peer_pid)?;
        match method {
            // `pid` is the singleton-lock holder: `daemon start` tells
            // the child it spawned from a daemon that already ran.
            "health" => self.rpc_health(peer_pid),
            // Build identity + process start — the deploy-drift check
            // measures merged commits against *this* binary's commit.
            "daemon_info" => self.rpc_daemon_info(),
            // CAD-2215: the one explicit operator bind of the fixed
            // scoped-cursor keyring record. The handler proves the operator
            // connection before any key file is opened; the request carries
            // no path, identity or key material.
            "scoped_cursor_initialize" => self.rpc_scoped_cursor_initialize(params, peer_pid),
            "shutdown" => {
                self.begin_closing();
                Ok(json!({"state": "stopping"}))
            }
            // CAD-561: the update's drain gate. Operator-only, like
            // every other action that stops the fleet's work: `on`
            // records the pending update (also on disk, so a restart
            // mid-update stays drained) and stops actors claiming new
            // turns; `off` lifts both.
            "update_drain" => {
                self.operator_connection("update_drain", params, peer_pid)?;
                if params["on"].as_bool() == Some(true) {
                    // `label` names the update's owner for the report and
                    // the banner. It is a label, not authority: the
                    // connection is the authority (and this verb only
                    // admits the operator), so no caller can become
                    // another by writing it.
                    let label = optional_str(params, "label").unwrap_or("operator");
                    if label.is_empty()
                        || label.len() > 200
                        || label
                            .chars()
                            .any(|c| c.is_control() || c == '\n' || c == '\r')
                    {
                        return Err(Error::rejected(
                            "update_drain: label must be 1..=200 characters with no control \
                             characters",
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
                    // CAD-561 r2: the drain is the lease holder's. The
                    // label is caller-chosen, so without this a drain
                    // could name anyone — and the fleet would stop for a
                    // run that holds nothing.
                    if !self.marker_is_the_lease_holders(&pending) {
                        return Err(Error::rejected(format!(
                            "update_drain: the rollout lease is not held by '{label}' — \
                             the drain belongs to the live lease holder; claim the \
                             lease, then drain"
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
            "update_status" => {
                let pending = self.pending_update();
                let waiting = self.inflight_turns()?;
                Ok(json!({
                    "pending_update": pending.as_ref().map(|p| p.to_json()),
                    "waiting": waiting,
                    "waiting_count": waiting.len(),
                }))
            }
            "agent_register" => self.rpc_register(params, peer_pid),
            "agent_roles" => self.rpc_agent_roles(),
            "agent_profile_create" => self.rpc_agent_profile_create(params, peer_pid),
            "agent_profile_context" => self.rpc_agent_profile_context(params, peer_pid),
            "agent_instructions_set" => self.rpc_instructions_set(params, peer_pid),
            "agent_skills_set" => self.rpc_skills_set(params, peer_pid),
            "agent_tools_set" => self.rpc_tools_set(params, peer_pid),
            "model_defaults_get" => self.rpc_model_defaults_get(),
            "model_defaults_set" => self.rpc_model_defaults_set(params, peer_pid),
            "agent_settings_get" => {
                self.operator_connection("agent settings get", params, peer_pid)?;
                self.rpc_agent_settings_get()
            }
            "agent_settings_set" => self.rpc_agent_settings_set(params, peer_pid),
            "agent_settings_catalog" => self.rpc_agent_settings_catalog(params, peer_pid),
            "agent_settings_sync" => self.rpc_agent_settings_sync(params, peer_pid),
            "agent_settings_preview" => self.rpc_agent_settings_preview(params, peer_pid),
            "agent_settings_command" => self.rpc_agent_settings_command(params, peer_pid),
            "cli_settings_command" => self.rpc_cli_settings_command(params, peer_pid),
            "agent_list" => self.rpc_agent_list(params, peer_pid),
            "agent_identity" => {
                if !params.as_object().is_some_and(|fields| fields.is_empty()) {
                    return Err(Error::rejected("agent identity accepts no fields"));
                }
                match self.caller_identity(peer_pid)? {
                    Caller::Agent(verified) => {
                        // CAD-792: disclose only held turns this
                        // registration can read. `agent_reads_message`
                        // requires the current recipient UID (a legacy
                        // NULL UID counts only from this registration
                        // on). A same-alias re-registration must not see
                        // the previous registration's turn token.
                        // CAD-375 redaction does not replace that check.
                        let alias = verified.agent.alias.clone();
                        let held = self.store.held_turns(&alias)?;
                        let task_ids = held
                            .iter()
                            .filter_map(|message| message.task_id.as_deref())
                            .collect::<Vec<_>>();
                        let scope =
                            self.project_scope_for_caller(&AgentCaller::Agent(alias.clone()));
                        let task_issues = self.store.task_issue_bindings(&task_ids);
                        let private_denials =
                            self.private_job_denials_for_read(params, None, None, peer_pid);
                        let task_scope_available = scope.as_ref().is_ok_and(Option::is_some)
                            && task_issues.is_ok()
                            && private_denials.is_ok();
                        let mut running = Vec::new();
                        for message in held {
                            if self.store.agent_reads_message(&message, &alias)? {
                                let mut entry = json!({
                                    "id": message.id,
                                    "turn_id": message.turn_id,
                                });
                                let task_readable = match (&scope, &task_issues, &private_denials) {
                                    (Ok(scope @ Some(_)), Ok(issues), Ok(denied)) => {
                                        identity::scope_allows_message(scope, &message, issues)
                                            && !denied.hides_message(&message)
                                    }
                                    _ => false,
                                };
                                if message.task_id.is_none() || task_readable {
                                    entry["task"] = json!(message.task_id);
                                }
                                // CAD-1641: the turn's own verified App stamp
                                // is the only install/context a caller may
                                // derive, read under the same proof as the
                                // turn itself.
                                if let Some(stamp) = self.store.message_app(&message.id)? {
                                    for (key, field) in [
                                        ("app_install_id", "install_id"),
                                        ("app_context_id", "context_id"),
                                    ] {
                                        if let Some(value) = stamp.get(field) {
                                            entry[key] = value.clone();
                                        }
                                    }
                                }
                                running.push(entry);
                            }
                        }
                        let mut out = json!({"alias": alias, "running": running});
                        if verified.agent.role == "reviewer"
                            && verified.agent.provider == "omp"
                            && verified.agent.endpoint_kind == "managed"
                            && self.is_gateway_review(&verified.agent)
                        {
                            out["hosted_review_role"] = json!(true);
                        }
                        if !task_scope_available {
                            out["task_scope_unavailable"] = json!(true);
                        }
                        Ok(out)
                    }
                    Caller::NoAgentIdentity => Err(Error::rejected(
                        "agent identity requires a verified agent endpoint",
                    )),
                }
            }
            "hosted_review_refresh" => self.rpc_hosted_review_refresh(params, peer_pid),
            "hosted_local_agent_connect"
            | "hosted_local_agent_disconnect"
            | "hosted_local_agent_observe" => self.rpc_hosted_local_agent(method, params, peer_pid),
            "agent_show" => self.rpc_agent_show(params, peer_pid),
            // CAD-1853: the explicit cloud-agent connection and its durable
            // operation correlation. Admission is the caller rule inside.
            method if method.starts_with("cloud_agent_") => {
                self.rpc_cloud_agent(method, params, peer_pid)
            }
            "agent_send" => self.rpc_send_from(params, peer_pid),
            "agent_ask" => self.rpc_ask(params, peer_pid),
            "thread_read" => self.rpc_thread_read(params, peer_pid),
            "thread_search" => self.rpc_thread_search(params, peer_pid),
            "activity_query" => self.rpc_activity_query(params, peer_pid),
            "activity_export" => self.rpc_activity_export(params, peer_pid),
            "pm_activity_prepare" => self.rpc_pm_activity_prepare(params, peer_pid),
            "thread_send" => self.rpc_thread_send(params, peer_pid),
            "chat_file_upload" => self.rpc_chat_file_upload(params, peer_pid),
            "chat_file_read" => self.rpc_chat_file_read(params, peer_pid),
            "artifact_put" => self.rpc_artifact_put(params, peer_pid),
            "hire_propose" => self.rpc_hire_propose(params, peer_pid),
            "master_ask_form" => self.rpc_master_ask_form(params, peer_pid),
            "artifact_read" => self.rpc_artifact_read(params, peer_pid),
            "artifact_versions" => self.rpc_artifact_versions(params, peer_pid),
            "conversation_list" => self.rpc_conversation_list(params, peer_pid),
            "work_conversation_list" => self.rpc_work_conversation_list(params, peer_pid),
            "topic_create" => self.rpc_topic_create(params, peer_pid),
            "topic_subscribe" => self.rpc_topic_membership(params, peer_pid, true),
            "topic_unsubscribe" => self.rpc_topic_membership(params, peer_pid, false),
            "topic_publish" => self.rpc_topic_publish(params, peer_pid),
            "topic_read" => self.rpc_topic_read(params, peer_pid),
            "topic_request" => self.rpc_topic_request(params, peer_pid),
            "threads_stamp" => self.rpc_threads_stamp(params, peer_pid),
            "master_stamp" => self.rpc_master_stamp(params, peer_pid),
            "work_conversation_read" => self.rpc_work_conversation_read(params, peer_pid),
            "conversation_create" => self.rpc_conversation_create(params, peer_pid),
            "agent_events" => self.rpc_events(params, peer_pid),
            // CAD-886: read-only wait with `agent_show` visibility.
            "agent_wait" => self.rpc_wait(params, peer_pid),
            "agent_requests" => {
                let alias = self.resolve_alias(required_str(params, "alias")?)?;
                // A retained app endpoint can hold private run inputs in
                // pending provider requests. Routing metadata grants no
                // material access, including to the worker or its PM.
                if self.store.app_material_endpoint(&alias)? {
                    self.operator_connection_on_agent(
                        "app pending request inspection",
                        params,
                        peer_pid,
                    )?;
                }
                // CAD-506: a pending row carries the caller-declared
                // input — it discloses to the operator, to the owning
                // agent, and to the owner's PM (CAD-370's authorised
                // reviewer; the open notice sends it here for the full
                // input). A peer agent or an unproven caller is refused;
                // before this, Rule::Read exposed every agent's pending
                // input to any caller (the CAD-366 review flag).
                // CAD-886 shares the predicate (`may_see_requests`) so
                // `agent_wait`'s `approval_pending` cause cannot drift
                // from this gate.
                let may_see = self.may_see_requests(&alias, peer_pid);
                if !may_see {
                    return Err(Error::rejected(format!(
                        "agent requests refused: '{alias}'s pending rows disclose \
                         only to the operator, '{alias}' itself and its PM \
                         (caller rule, CAD-506)"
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
                // A staged send is a brokered `kind:"effect"` request
                // whose authority is the durable row — it joins the
                // listing from the table, so a restart never drops an
                // unanswered press.
                for row in self.store.platform_effects(Some(&alias))? {
                    if row.state == "waiting" {
                        requests.push(json!({"request": row.request,
                            "method": "cadence/effect",
                            "params": row.to_record()}));
                    }
                }
                Ok(json!({"requests": requests}))
            }
            "agent_respond" => self.rpc_respond(params, peer_pid),
            "request_open" => self.rpc_request_open(params, peer_pid),
            "request_wait" => self.rpc_request_wait(params, peer_pid),
            "request_close" => self.rpc_request_close(params, peer_pid),
            "agent_ready" => self.rpc_ready(params),
            "agent_capture" => self.rpc_capture(params, peer_pid),
            "agent_probe" => self.rpc_probe(params, peer_pid),
            "agent_answer" => self.rpc_answer(params, peer_pid),
            "agent_recover_submit" => self.rpc_recover_submit(params, peer_pid),
            "agent_set" => self.rpc_set(params, peer_pid),
            "agent_inbox" => self.rpc_inbox(params, peer_pid),
            "agent_inbox_ack" => self.rpc_inbox_ack(params, peer_pid),
            "message_read" => self.rpc_message_read(params, peer_pid),
            "message_list" => self.rpc_message_list(params, peer_pid),
            "message_report" => self.rpc_message_report(params, peer_pid),
            "message_reconcile" => self.rpc_reconcile(params, peer_pid),
            "message_cancel" => self.rpc_cancel(params),
            "interrupt" => self.rpc_interrupt(params, peer_pid),
            "job_new" => self.rpc_job_new(params, peer_pid),
            // CAD-1420: the dedicated platform-authority projection the
            // trusted assist relay runs BEFORE member_assist_state|history|
            // send — never a member entry point of its own.
            "platform_assistant_provision" => {
                self.rpc_platform_assistant_provision(params, peer_pid)
            }
            // CAD-1568: the remote CLI's principal-bound surface — the
            // board's `/api/cli/<verb>` route relays the re-verifiable
            // signed cli actor envelope as `cli_envelope`; the handler
            // honors it only on this proven operator/board channel and
            // re-verifies it against `board-identity.json` + the JWKS.
            "cli_message_send" => self.rpc_cli_message_send(params, peer_pid),
            "cli_message_read" => self.rpc_cli_message_read(params, peer_pid),
            "cli_message_inbox" => self.rpc_cli_message_inbox(params, peer_pid),
            "member_assist_state" => self.rpc_member_assist_state(params, peer_pid),
            "member_assist_history" => self.rpc_member_assist_history(params, peer_pid),
            "member_assist_send" => self.rpc_member_assist_send(params, peer_pid),
            "member_assist_memory_get" => self.rpc_member_assist_memory_get(params, peer_pid),
            "member_assist_memory_edit" => self.rpc_member_assist_memory_edit(params, peer_pid),
            "member_assist_memory_undo" => self.rpc_member_assist_memory_undo(params, peer_pid),
            "member_job_request" => self.rpc_member_job_request(params, peer_pid),
            "member_job_list" => self.rpc_member_job_list(params, peer_pid),
            "member_job_evidence" => self.rpc_member_job_evidence(params, peer_pid),
            "member_job_events" => self.rpc_member_job_events(params, peer_pid),
            "member_job_subscribe" => self.rpc_member_job_subscribe(params, peer_pid),
            "member_job_share" => self.rpc_member_job_share(params, peer_pid),
            "member_job_reconcile" => self.rpc_member_job_reconcile(params, peer_pid),
            "assistant_context_update" => self.rpc_assistant_context_update(params, peer_pid),
            "assistant_memory_search" => self.rpc_assistant_memory_search(params, peer_pid),
            "assistant_memory_read" => self.rpc_assistant_memory_read(params, peer_pid),
            "assistant_memory_undo" => self.rpc_assistant_memory_undo(params, peer_pid),
            "assistant_skill_show" => self.rpc_assistant_skill_show(params, peer_pid),
            "job_list" => {
                // CAD-2215 acceptance scaffolding: the real handler, with the
                // relayed proof removed, exactly as a pre-CAD-2215 daemon that
                // ignored relayed proofs would answer. Nothing else changes,
                // and production has no such switch.
                #[cfg(any(test, feature = "test-seam"))]
                if self.test_hooks.job_list_ignore_relay
                    && (params.get("public_session").is_some()
                        || params.get("read_as").is_some()
                        || params.get("cli_envelope").is_some())
                {
                    let mut stripped = params.clone();
                    if let Some(fields) = stripped.as_object_mut() {
                        fields.remove("public_session");
                        fields.remove("read_as");
                        fields.remove("cli_envelope");
                    }
                    return self.rpc_job_list(&stripped, peer_pid);
                }
                self.rpc_job_list(params, peer_pid)
            }
            "job_show" => self.rpc_job_show(params, peer_pid),
            "job_events" => self.rpc_job_events(params, peer_pid),
            "job_cancel" => self.rpc_job_cancel(params),
            "job_close" => self.rpc_job_close(params),
            "task_new" => self.rpc_task_new(params),
            "task_show" => self.rpc_task_show(params, peer_pid),
            "task_dispatch" => self.rpc_task_dispatch(params),
            "cloud_probe" => self.rpc_cloud_probe(params),
            "task_verdict" => self.rpc_task_verdict(params, peer_pid),
            "task_accept" => self.rpc_task_accept(params),
            "task_sha" => self.rpc_task_sha(params),
            "task_fail" => self.rpc_task_fail(params),
            "task_reopen" => self.rpc_task_reopen(params, peer_pid),
            "task_cancel" => self.rpc_task_cancel(params),
            "memory_propose" => self.rpc_memory_propose(params, peer_pid),
            "memory_review" => self.rpc_memory_review(params, peer_pid),
            "memory_finalize" => self.rpc_memory_finalize(params, peer_pid),
            "memory_classify" => self.rpc_memory_classify(params, peer_pid),
            "memory_feedback" => self.rpc_memory_feedback(params, peer_pid),
            "memory_match" => self.rpc_memory_match(params, peer_pid),
            "monitor_register" => self.rpc_monitor_register(params, peer_pid),
            "monitor_list" => self.rpc_monitor_list(params, peer_pid),
            "monitor_show" => self.rpc_monitor_show(params, peer_pid),
            "monitor_heartbeat" => self.rpc_monitor_heartbeat(params, peer_pid),
            "monitor_alerts" => self.rpc_monitor_alerts(params, peer_pid),
            "monitor_alert_ack" => self.rpc_monitor_alert_ack(params, peer_pid),
            "monitor_stop" => self.rpc_monitor_stop(params, peer_pid),
            "monitor_dispatch" => self.rpc_monitor_dispatch(params, peer_pid),
            "endpoint_add" => self.rpc_endpoint_add(params, peer_pid),
            "endpoint_list" => self.rpc_endpoint_list(params),
            "endpoint_show" => self.rpc_endpoint_show(params),
            "endpoint_verify" => self.rpc_endpoint_verify(params, peer_pid),
            "endpoint_enable" => self.rpc_endpoint_set_enabled(params, true, peer_pid),
            "endpoint_disable" => self.rpc_endpoint_set_enabled(params, false, peer_pid),
            "endpoint_remove" => self.rpc_endpoint_remove(params, peer_pid),
            "company_zone_get" => self.rpc_company_zone_get(),
            "company_zone_set" => self.rpc_company_zone_set(params, peer_pid),
            "routine_list" => self.rpc_routine_list(params, peer_pid),
            "routine_show" => self.rpc_routine_show(params, peer_pid),
            "routine_create" => self.rpc_routine_create(params, peer_pid),
            "routine_update" => self.rpc_routine_update(params, peer_pid),
            "routine_approve" => self.rpc_routine_approve(params, peer_pid),
            "routine_run" => self.rpc_routine_run(params, peer_pid),
            "routine_run_decide" => self.rpc_routine_run_decide(params, peer_pid),
            "routine_pause" => self.rpc_routine_pause(params, peer_pid),
            "routine_resume" => self.rpc_routine_resume(params, peer_pid),
            "routine_remove" => self.rpc_routine_remove(params, peer_pid),
            "wiki_propose" => self.rpc_wiki_propose(params),
            "routine_propose" => self.rpc_routine_propose(params),
            "routine_proposal_decide" => self.rpc_routine_proposal_decide(params, peer_pid),
            "connection_policy_get" => self.rpc_connection_policy_get(params, peer_pid),
            "connection_policy_set" => self.rpc_connection_policy_set(params, peer_pid),
            "credential_request_continue" => self.rpc_credential_request_continue(params, peer_pid),
            "agent_unfence" => self.rpc_unfence(params, peer_pid),
            "agent_stop" => self.rpc_stop(params),
            "agent_remove" => {
                let alias = self.resolve_alias(required_str(params, "alias")?)?;
                let agent = self.store.agent(&alias)?;
                // CAD-304 S3: removal deletes the agent's history — the
                // operator's or its own PM's call, never a peer's or its
                // own (see `authorize_agent_mutation`). Checked before
                // anything else so a refused caller learns nothing more.
                let caller = self.authorize_agent_mutation(
                    params,
                    peer_pid,
                    "agent remove",
                    &agent,
                    AgentMutation::Controlled,
                )?;
                // A live endpoint means an actor is serving it — the
                // operator must stop it first. Endpoint is checked
                // before ownership so the error suggests the remedy.
                // Inbox pseudo-endpoints are permanent mailboxes, not
                // processes — removal is the only lifecycle they have.
                if agent.endpoint.is_some()
                    && registry::has_actor(&agent.provider, &agent.endpoint_kind)
                {
                    return Err(Error::rejected(format!(
                        "Agent '{alias}' still has a live endpoint — \
                         run `cadence agent stop {alias}` first"
                    )));
                }
                let notify = {
                    let lc = self.lifecycle.lock().unwrap();
                    if lc.owned(&alias) {
                        return Err(Error::rejected(format!(
                            "Agent '{alias}' is still owned by a live actor — \
                             run `cadence agent stop {alias}` first"
                        )));
                    }
                    // Re-checks endpoint/state and refuses open work
                    // (unless `force`) inside its transaction — before
                    // any kill, so a refusal leaves the pane alone.
                    let force = params
                        .get("force")
                        .and_then(Value::as_bool)
                        .unwrap_or(false);
                    let notify = self
                        .store
                        .remove_agent(&alias, force, &caller_audit(&caller))?;
                    // A fenced pty pane may still be alive — remove is
                    // the explicit kill; never leave an orphan session
                    // on the private socket behind a dropped row.
                    if agent.endpoint_kind == "pty" {
                        pty_kill::kill_pane(
                            &self.state_dir,
                            &alias,
                            &self.provider_env,
                            self.agent_uid,
                        );
                    }
                    self.open_attach.lock().unwrap().remove(&alias);
                    self.loaded_skills.lock().unwrap().remove(&alias);
                    // The lifecycle lock is still held: a re-registration
                    // under this alias cannot have opened a replacement log.
                    self.remove_provider_log(&alias);
                    notify
                };
                // A forced finish routed notices: wake their actors.
                for target in &notify {
                    self.notify_agent(target);
                }
                self.wake();
                Ok(json!({"alias": alias, "state": "removed"}))
            }
            "agent_gc" => {
                // CAD-304 S3: a sweep removes agents, so each candidate
                // passes the same caller rule as `agent remove` — the
                // operator sweeps everything, an agent only the agents
                // it is PM of; the rest are listed as not permitted.
                reject_identity_fields(params, "agent gc")?;
                let caller = self.agent_caller(peer_pid, "agent gc")?;
                let audit = caller_audit(&caller);
                let older_than = params.get("older_than").and_then(Value::as_f64);
                let force = params
                    .get("force")
                    .and_then(Value::as_bool)
                    .unwrap_or(false);
                timers::require_agent_gc_floor(older_than, force)?;
                let (candidates, not_permitted) = self.gc_partition(&caller, older_than)?;
                let mut removed = Vec::new();
                {
                    let lc = self.lifecycle.lock().unwrap();
                    for agent in candidates {
                        // Skip an alias owned mid-transition rather than
                        // failing the whole sweep.
                        if lc.owned(&agent.alias) {
                            continue;
                        }
                        // Open work refuses (CAD-284): skip, never force.
                        if self.store.gc_remove_agent(&agent.alias, &audit).is_ok() {
                            // A fenced pty pane may still be alive — gc is
                            // the explicit kill; no orphan sessions behind
                            // dropped rows.
                            if agent.endpoint_kind == "pty" {
                                pty_kill::kill_pane(
                                    &self.state_dir,
                                    &agent.alias,
                                    &self.provider_env,
                                    self.agent_uid,
                                );
                            }
                            self.open_attach.lock().unwrap().remove(&agent.alias);
                            self.loaded_skills.lock().unwrap().remove(&agent.alias);
                            self.remove_provider_log(&agent.alias);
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
            "agent_gc_plan" => {
                // Read-only: what `agent gc` would sweep for THIS caller
                // and what the caller rule keeps it from sweeping —
                // `session end --dry-run` renders it.
                reject_identity_fields(params, "agent gc")?;
                let caller = self.agent_caller(peer_pid, "agent gc")?;
                let older_than = params.get("older_than").and_then(Value::as_f64);
                let force = params
                    .get("force")
                    .and_then(Value::as_bool)
                    .unwrap_or(false);
                timers::require_agent_gc_floor(older_than, force)?;
                let (candidates, not_permitted, kept) = self.gc_plan(&caller, older_than)?;
                Ok(json!({
                    "candidates": candidates,
                    "not_permitted": not_permitted,
                    "kept": kept,
                }))
            }
            "agent_archive_plan" => {
                self.operator_connection("agent archive plan", params, peer_pid)?;
                reject_identity_fields(params, "agent archive plan")?;
                let aliases = archive_aliases(params)?;
                let lc = self.lifecycle.lock().unwrap();
                let mut rows = Vec::new();
                for alias in &aliases {
                    let plan = self.store.archive_plan(alias)?;
                    let mut reasons = plan.reasons.clone();
                    if lc.owned(alias) || lc.stopping.contains(alias) {
                        reasons.push("lifecycle_owned".to_string());
                    }
                    if plan.agent.endpoint_kind == "pty"
                        && adapter::pty::pane_alive(&self.state_dir, alias, &self.provider_env)
                    {
                        reasons.push("pane_alive".to_string());
                    }
                    rows.push(json!({
                        "alias": plan.agent.alias,
                        "eligible": reasons.is_empty(),
                        "reasons": reasons,
                        "lifecycle_rev": plan.agent.lifecycle_rev,
                        "digest": plan.digest,
                        "state": plan.agent.state,
                        "enabled": plan.agent.enabled,
                        "gc_keep": plan.agent.gc_keep,
                        "archived": plan.agent.archived_at.is_some(),
                        "open_messages": plan.open_messages,
                        "open_tasks": plan.open_tasks,
                    }));
                }
                Ok(json!({"aliases": rows}))
            }
            "agent_archive" => {
                self.operator_connection("agent archive", params, peer_pid)?;
                reject_identity_fields(params, "agent archive")?;
                let reason = required_str(params, "reason")?.to_string();
                let expected = archive_expected_digests(params)?;
                let lc = self.lifecycle.lock().unwrap();
                for (alias, _) in &expected {
                    if lc.owned(alias) || lc.stopping.contains(alias) {
                        return Err(Error::rejected(format!("{alias}: lifecycle_owned")));
                    }
                    if let Some(agent) = self.store.agent_opt(alias)? {
                        if agent.endpoint_kind == "pty"
                            && adapter::pty::pane_alive(&self.state_dir, alias, &self.provider_env)
                        {
                            return Err(Error::rejected(format!("{alias}: pane_alive")));
                        }
                    }
                }
                let by = json!({"by": "operator", "by_kind": "operator-connection"});
                let plans = self.store.archive_agents(&expected, &reason, &by)?;
                drop(lc);
                self.wake();
                Ok(json!({
                    "archived": plans.iter().map(|p| p.agent.alias.clone()).collect::<Vec<_>>(),
                }))
            }
            "agent_restore" => {
                self.operator_connection("agent restore", params, peer_pid)?;
                reject_identity_fields(params, "agent restore")?;
                let expected = archive_expected_revs(params)?;
                let lc = self.lifecycle.lock().unwrap();
                for (alias, _) in &expected {
                    if lc.owned(alias) || lc.stopping.contains(alias) {
                        return Err(Error::rejected(format!("{alias}: lifecycle_owned")));
                    }
                }
                let by = json!({"by": "operator", "by_kind": "operator-connection"});
                let agents = self.store.restore_agents(&expected, &by)?;
                drop(lc);
                self.wake();
                Ok(json!({
                    "restored": agents.iter().map(|a| a.alias.clone()).collect::<Vec<_>>(),
                }))
            }
            "agent_resume" => {
                let alias = self.resolve_alias(required_str(params, "alias")?)?;
                let started = self.try_resume(&alias)?;
                let state = if started { "starting" } else { "attention" };
                Ok(json!({"alias": alias, "state": state}))
            }
            "slot_acquire" => self.rpc_slot_acquire(params, peer_pid),
            "slot_release" => self.rpc_slot_release(params, peer_pid),
            "slot_status" => self.rpc_slot_status(params, peer_pid),
            "slot_reconcile" => self.rpc_slot_reconcile(params, peer_pid),
            "slot_launch" => self.rpc_slot_launch(params, peer_pid),
            "slot_runner" => self.rpc_slot_runner(params, peer_pid),
            "approval_record" => self.rpc_approval_record(params, peer_pid),
            "tracker_recovery_review" => self.rpc_tracker_recovery_review(params, peer_pid),
            "tracker_recovery_decide" => self.rpc_tracker_recovery_decide(params, peer_pid),
            "tracker_recovery_execute" => self.rpc_tracker_recovery_execute(params, peer_pid),
            "tracker_recovery_status" => self.rpc_tracker_recovery_status(params, peer_pid),
            "approval_revoke" => self.rpc_approval_revoke(params, peer_pid),
            "approval_state" => self.rpc_approval_state(params, peer_pid),
            "approval_revoke_shown" => self.rpc_approval_revoke_shown(params, peer_pid),
            "approval_record_shown" => self.rpc_approval_record_shown(params, peer_pid),
            "approval_designate" => self.rpc_approval_designate(params, peer_pid),
            "approval_designations" => self.rpc_approval_designations(),
            "approval_scope" => self.rpc_approval_scope(params, peer_pid),
            "approval_delegate" => self.rpc_approval_delegate(params, peer_pid),
            "plan_propose" => self.rpc_plan_propose(params, peer_pid),
            "plan_approve" => self.rpc_plan_decide(params, peer_pid, true),
            "idea_decide" => self.rpc_idea_decide(params, peer_pid),
            "plan_reject" => self.rpc_plan_decide(params, peer_pid, false),
            "epic_stage" => self.rpc_epic_stage(params, peer_pid),
            "project_work_approve" => self.rpc_project_work_approve(params, peer_pid),
            "project_new" => self.rpc_project_new(params, peer_pid),
            "project_patch" => self.rpc_project_patch(params, peer_pid),
            "milestone_upsert" => self.rpc_milestone_upsert(params, peer_pid),
            "issue_deliverable_submit" => self.rpc_issue_deliverable_submit(params, peer_pid),
            "issue_deliverable_decide" => self.rpc_issue_deliverable_decide(params, peer_pid),
            "issue_set_fields" => self.rpc_issue_set_fields(params, peer_pid),
            "project_schema" => self.rpc_project_schema(params, peer_pid),
            "project_financials_summary" => self.rpc_project_financials_summary(params, peer_pid),
            "project_budget_upsert" => self.rpc_project_budget_upsert(params, peer_pid),
            "project_variation_propose" => self.rpc_project_variation_propose(params, peer_pid),
            "project_variation_approve" => self.rpc_project_variation_approve(params, peer_pid),
            "project_quotation_draft" => self.rpc_project_quotation_draft(params, peer_pid),
            "project_vendor_quote_award" => self.rpc_project_vendor_quote_award(params, peer_pid),
            "project_client_quote_advance" => {
                self.rpc_project_client_quote_advance(params, peer_pid)
            }
            "project_bill_submit" => self.rpc_project_bill_submit(params, peer_pid),
            "project_client_invoice_draft" => {
                self.rpc_project_client_invoice_draft(params, peer_pid)
            }
            "project_vendor_bill_approve" => self.rpc_project_vendor_bill_approve(params, peer_pid),
            "project_vendor_assign" => self.rpc_project_vendor_assign(params, peer_pid),
            "project_share_link_create" => self.rpc_project_share_link_create(params, peer_pid),
            "project_share_link_revoke" => self.rpc_project_share_link_revoke(params, peer_pid),
            "area_ack" => self.rpc_area_ack(params, peer_pid),
            "dispatch_record" => self.rpc_dispatch_record(params, peer_pid),
            "dispatch_send" => self.rpc_dispatch_send(params, peer_pid),
            // CAD-606: operator-only board kickoff — join a worker, then
            // dispatch. Options is the form catalog for the same gate.
            "issue_kickoff" => self.rpc_issue_kickoff(params, peer_pid),
            "issue_kickoff_options" => self.rpc_issue_kickoff_options(params, peer_pid),
            "lane_show" => self.rpc_lane_show(params, peer_pid),
            "lane_ask" => self.rpc_lane_ask(params, peer_pid),
            "lane_instruct" => self.rpc_lane_instruct(params, peer_pid),
            "lane_interrupt" => self.rpc_lane_interrupt(params, peer_pid),
            "lane_stop" => self.rpc_lane_stop(params, peer_pid),
            "lane_unfence" => self.rpc_lane_unfence(params, peer_pid),
            "lane_reassign" => self.rpc_lane_reassign(params, peer_pid),
            "lane_snapshots" => self.rpc_lane_snapshots(params, peer_pid),
            "lane_snapshot_diff" => self.rpc_lane_snapshot_diff(params, peer_pid),
            "lane_snapshot_undo" => self.rpc_lane_snapshot_undo(params, peer_pid),
            "rollout_grant" => self.rpc_rollout_grant(params, peer_pid),
            "rollout_revoke" => self.rpc_rollout_revoke(params, peer_pid),
            // CAD-1163: native-authorized replacement of an offline portable
            // root. Preflight is a read-only digest report, not authority.
            "portable_replace" => self.rpc_portable_replace(params, peer_pid),
            "portable_replace_preflight" => self.rpc_portable_replace_preflight(params, peer_pid),
            "portable_activate" => self.rpc_portable_activate(params, peer_pid),
            "portable_activate_preflight" => self.rpc_portable_activate_preflight(params, peer_pid),
            // CAD-1024: the staging allowlist and grant store. Register and
            // delegate/revoke are operator-only; delegations is a read.
            "staging_register" => self.rpc_staging_register(params, peer_pid),
            "staging_delegate" => self.rpc_staging_delegate(params, peer_pid),
            "staging_revoke" => self.rpc_staging_revoke(params, peer_pid),
            "staging_delegations" => self.rpc_staging_delegations(),
            "project_work_approvals" => {
                // CAD-2215: the map is keyed by project, so an unadmitted
                // project contributes no entry and no approval payload.
                let readable = self.readable_projects(peer_pid, "project_work_approvals")?;
                let mut approvals = self.store.work_approvals()?;
                approvals.retain(|key, _| readable.contains(key));
                Ok(json!({ "approvals": approvals }))
            }
            "workflow_approve" => self.rpc_workflow_approve(params, peer_pid),
            "app_local_install_approve" => self.rpc_app_local(method, params, peer_pid),
            "app_local_install_revoke" => self.rpc_app_local(method, params, peer_pid),
            "app_run_create" => self.rpc_app_local(method, params, peer_pid),
            "app_run_start" => self.rpc_app_local(method, params, peer_pid),
            "app_install_team_set" => self.rpc_app_team(method, params, peer_pid),
            "app_install_team_show" => self.rpc_app_team(method, params, peer_pid),
            "app_run_approve" => self.rpc_app_local(method, params, peer_pid),
            "app_run_cancel" => self.rpc_app_local(method, params, peer_pid),
            "app_run_retire_legacy" => self.rpc_app_local(method, params, peer_pid),
            "app_run_dispatch" => self.rpc_app_local(method, params, peer_pid),
            "app_run_show" => self.rpc_app_local(method, params, peer_pid),
            "app_run_list" => self.rpc_app_local(method, params, peer_pid),
            "app_run_artifact" => self.rpc_app_local(method, params, peer_pid),
            "app_run_disposition" => self.rpc_app_local(method, params, peer_pid),
            "app_run_ticket_reserve" => self.rpc_app_local(method, params, peer_pid),
            "app_run_ticket_bind" => self.rpc_app_local(method, params, peer_pid),
            "app_binding_quote" => self.rpc_app_capability(method, params, peer_pid),
            "app_social_draft_create"
            | "app_social_image_upload"
            | "app_social_upload_asset"
            | "app_social_draft_list"
            | "app_social_draft_show"
            | "app_social_draft_update"
            | "app_social_draft_discard"
            | "app_social_draft_asset"
            | "app_social_sources_show"
            | "app_social_sources_page"
            | "app_social_sources_get"
            | "app_social_sources_save" => self.rpc_app_social_draft(method, params, peer_pid),
            "business_template_list"
            | "business_template_create"
            | "business_template_revise"
            | "business_template_show"
            | "business_template_intake"
            | "business_template_sample"
            | "business_template_approve"
            | "business_document_create"
            | "business_document_export"
            | "business_document_show" => self.rpc_business_template(method, params, peer_pid),
            "app_tool_invoke" => self.rpc_app_tool_invoke(params, peer_pid),
            "app_media_read" => self.rpc_app_media_read(params, peer_pid),
            "app_media_chat_attach" => self.rpc_app_media_chat_attach(params, peer_pid),
            "app_media_publish" => self.rpc_app_media_publish(params, peer_pid),
            "app_media_import" => self.rpc_app_media_import(params, peer_pid),
            "app_tool_revoke" => self.rpc_app_tool_revoke(params, peer_pid),
            "app_tool_result" | "app_tool_results" => self.rpc_app_tool_result(params, peer_pid),
            "app_run_capability_call" => self.rpc_app_capability(method, params, peer_pid),
            "app_run_capability_results" => self.rpc_app_capability(method, params, peer_pid),
            "app_run_capability_result" => self.rpc_app_capability(method, params, peer_pid),
            "app_run_capability_asset" => self.rpc_app_capability(method, params, peer_pid),
            "app_binding_create" => self.rpc_app_binding(method, params, peer_pid),
            "app_binding_update" => self.rpc_app_binding(method, params, peer_pid),
            "app_binding_revoke" => self.rpc_app_binding(method, params, peer_pid),
            "app_binding_show" => self.rpc_app_binding(method, params, peer_pid),
            "app_binding_list" => self.rpc_app_binding(method, params, peer_pid),
            "app_binding_publish_set" => self.rpc_app_binding(method, params, peer_pid),
            "social_connect_link" | "social_destinations" | "app_binding_use_destination" => {
                self.rpc_social_connect(method, params, peer_pid)
            }
            "app_effect_stage" => self.rpc_app_effect(method, params, peer_pid),
            "app_effect_show" => self.rpc_app_effect(method, params, peer_pid),
            "app_effect_list" => self.rpc_app_effect(method, params, peer_pid),
            "app_effect_decide" => self.rpc_app_effect(method, params, peer_pid),
            "app_effect_publish_now" => self.rpc_app_effect(method, params, peer_pid),
            "app_effect_confirm_publish" => self.rpc_app_effect(method, params, peer_pid),
            "app_effect_schedule" => self.rpc_app_effect(method, params, peer_pid),
            "app_effect_reschedule" => self.rpc_app_effect(method, params, peer_pid),
            "app_effect_cancel" => self.rpc_app_effect(method, params, peer_pid),
            "app_social_effect_confirm"
            | "app_social_effect_schedule"
            | "app_social_effect_reschedule"
            | "app_social_effect_cancel" => self.rpc_app_effect(method, params, peer_pid),
            "app_effect_resolve" => self.rpc_app_effect(method, params, peer_pid),
            "social_publish_media_import" => self.rpc_social_publish(method, params, peer_pid),
            "social_publish_schedule" => self.rpc_social_publish(method, params, peer_pid),
            "social_publish_cancel" => self.rpc_social_publish(method, params, peer_pid),
            "social_publish_show" => self.rpc_social_publish(method, params, peer_pid),
            "social_publish_list" => self.rpc_social_publish(method, params, peer_pid),
            "social_publish_claim_due" => self.rpc_social_publish(method, params, peer_pid),
            "social_publish_send_now" => self.rpc_social_publish(method, params, peer_pid),
            "social_publish_reconcile" => self.rpc_social_publish(method, params, peer_pid),
            "social_publish_report" => self.rpc_social_publish(method, params, peer_pid),
            "social_publish_start" => self.rpc_social_publish(method, params, peer_pid),
            "social_publish_reschedule" => self.rpc_social_publish(method, params, peer_pid),
            "app_context_create" => self.rpc_app_context(method, params, peer_pid),
            "app_context_list" => self.rpc_app_context(method, params, peer_pid),
            "app_context_show" => self.rpc_app_context(method, params, peer_pid),
            "app_context_update" => self.rpc_app_context(method, params, peer_pid),
            "app_context_archive" => self.rpc_app_context(method, params, peer_pid),
            "app_record_create" => self.rpc_app_record(method, params, peer_pid),
            "app_record_list" => self.rpc_app_record(method, params, peer_pid),
            "app_record_show" => self.rpc_app_record(method, params, peer_pid),
            "app_record_update" => self.rpc_app_record(method, params, peer_pid),
            "app_record_csv_preview" => self.rpc_app_record(method, params, peer_pid),
            "app_record_csv_import" => self.rpc_app_record(method, params, peer_pid),
            "app_record_csv_confirm" => self.rpc_app_record(method, params, peer_pid),
            "app_segment_save" => self.rpc_app_audience(method, params, peer_pid),
            "app_segment_delete" => self.rpc_app_audience(method, params, peer_pid),
            "app_record_csv_assistant_import" => {
                self.rpc_app_record_csv_assistant_import(params, peer_pid)
            }
            "app_segment_assistant_save" => self.rpc_app_segment_assistant_save(params, peer_pid),
            // Scoped-chat reads — data exposes, never mutations; the
            // same verified-turn gate, no claim (a read doesn't spend).
            // One handler routes each to its store call. Each method is
            // its own `=>` arm on ONE line: the caller-rule method-table
            // parser scans per-arm lines for the `"name" =>` shape.
            "app_segment_assistant_list" => self.rpc_app_assistant_read(method, params, peer_pid),
            "app_segment_assistant_show" => self.rpc_app_assistant_read(method, params, peer_pid),
            "app_record_csv_assistant_preview" => {
                self.rpc_app_assistant_read(method, params, peer_pid)
            }
            "app_segment_assistant_preview" => {
                self.rpc_app_assistant_read(method, params, peer_pid)
            }
            "app_content_assistant_proposals" => {
                self.rpc_app_assistant_read(method, params, peer_pid)
            }
            "app_content_assistant_proposal_show" => {
                self.rpc_app_assistant_read(method, params, peer_pid)
            }
            "app_segment_show" => self.rpc_app_audience(method, params, peer_pid),
            "app_segment_list" => self.rpc_app_audience(method, params, peer_pid),
            "app_exclusion_save" => self.rpc_app_audience(method, params, peer_pid),
            "app_exclusion_show" => self.rpc_app_audience(method, params, peer_pid),
            "app_exclusion_list" => self.rpc_app_audience(method, params, peer_pid),
            "app_suppression_add" => self.rpc_app_audience(method, params, peer_pid),
            "app_suppression_remove" => self.rpc_app_audience(method, params, peer_pid),
            "app_suppression_list" => self.rpc_app_audience(method, params, peer_pid),
            "app_audience_preview" => self.rpc_app_audience(method, params, peer_pid),
            "app_audience_prepare" => self.rpc_app_audience(method, params, peer_pid),
            "app_audience_show" => self.rpc_app_audience(method, params, peer_pid),
            "app_sender_binding_save" => self.rpc_app_content(method, params, peer_pid),
            "app_sender_binding_show" => self.rpc_app_content(method, params, peer_pid),
            "app_sender_binding_list" => self.rpc_app_content(method, params, peer_pid),
            "app_content_save" => self.rpc_app_content(method, params, peer_pid),
            "app_content_show" => self.rpc_app_content(method, params, peer_pid),
            "app_content_clone" => self.rpc_app_content(method, params, peer_pid),
            "app_content_list" => self.rpc_app_content(method, params, peer_pid),
            "app_content_render" => self.rpc_app_content(method, params, peer_pid),
            "app_works_create" => self.rpc_app_works(method, params, peer_pid, None),
            "app_works_get" => self.rpc_app_works(method, params, peer_pid, None),
            "app_works_query" => self.rpc_app_works(method, params, peer_pid, None),
            "app_works_patch" => self.rpc_app_works(method, params, peer_pid, None),
            "app_works_trash" => self.rpc_app_works(method, params, peer_pid, None),
            "app_works_restore" => self.rpc_app_works(method, params, peer_pid, None),
            "app_works_request_review" => self.rpc_app_works(method, params, peer_pid, None),
            "app_works_review" => self.rpc_app_works(method, params, peer_pid, None),
            "app_works_export" => self.rpc_app_works(method, params, peer_pid, None),
            // CAD-1827: the paired campaign-work contract's core-facing read
            // and its declarative source discovery.
            "crm_campaign_work_read" => self.rpc_crm_campaign_work_read(params, peer_pid),
            "crm_campaign_work_sources" => self.rpc_crm_campaign_work_sources(params, peer_pid),
            "app_content_propose" => self.rpc_app_content(method, params, peer_pid),
            "app_content_proposal_request" => self.rpc_app_content(method, params, peer_pid),
            "app_content_assistant_propose" => {
                self.rpc_app_content_assistant_propose(params, peer_pid)
            }
            "app_content_assistant_draft" => self.rpc_app_content_assistant_draft(params, peer_pid),
            "app_content_proposal_show" => self.rpc_app_content(method, params, peer_pid),
            "app_content_proposal_render" => self.rpc_app_content(method, params, peer_pid),
            "app_content_proposal_list" => self.rpc_app_content(method, params, peer_pid),
            "app_content_proposal_apply" => self.rpc_app_content(method, params, peer_pid),
            "app_content_proposal_discard" => self.rpc_app_content(method, params, peer_pid),
            "app_content_approve" => self.rpc_app_content(method, params, peer_pid),
            "app_content_test_prepare" => self.rpc_app_content(method, params, peer_pid),
            "app_content_send_prepare" => self.rpc_app_content(method, params, peer_pid),
            "app_workspace_install" => self.rpc_app_workspace(method, params, peer_pid),
            "app_workspace_upgrade" => self.rpc_app_workspace(method, params, peer_pid),
            "app_workspace_install_check" => self.rpc_app_workspace(method, params, peer_pid),
            "app_workspace_upgrade_check" => self.rpc_app_workspace(method, params, peer_pid),
            "app_workspace_upgrade_recover" => self.rpc_app_workspace(method, params, peer_pid),
            "app_workspace_list" => self.rpc_app_workspace(method, params, peer_pid),
            "app_workspace_show" => self.rpc_app_workspace(method, params, peer_pid),
            "app_workspace_migrate" => self.rpc_app_workspace(method, params, peer_pid),
            "app_workspace_recover" => self.rpc_app_workspace(method, params, peer_pid),
            "app_workspace_migration_recover" => self.rpc_app_workspace(method, params, peer_pid),
            "app_catalog_list"
            | "app_catalog_show"
            | "app_catalog_git_check"
            | "app_home"
            | "app_favorites_get"
            | "app_favorites_put"
            | "app_favorites_put_default"
            | "app_favorites_opened"
            | "app_install_request"
            | "app_install_requests_list"
            | "app_install_request_dismiss"
            | "app_workspace_install_entry"
            | "app_workspace_update_check"
            | "app_workspace_remove_preview"
            | "app_workspace_remove"
            | "app_workspace_restore"
            | "app_member_access_list"
            | "app_member_access_grant"
            | "app_member_access_revoke"
            | "app_automatic_updates_get"
            | "app_automatic_updates_set" => self.rpc_app_explorer(method, params, peer_pid),
            "app_chat_descriptor" => self.rpc_app_chat_descriptor(params, peer_pid),
            "app_assistant_actions" => self.rpc_app_assistant_agent(method, params, peer_pid),
            "app_assistant_invoke" => self.rpc_app_assistant_agent(method, params, peer_pid),
            "app_assistant_operation_show" => {
                self.rpc_app_assistant_agent(method, params, peer_pid)
            }
            "app_assistant_actions_operator" => {
                self.rpc_app_assistant_operator(method, params, peer_pid)
            }
            "app_assistant_operations" => self.rpc_app_assistant_operator(method, params, peer_pid),
            "app_assistant_operation_operator_show" => {
                self.rpc_app_assistant_operator(method, params, peer_pid)
            }
            "app_assistant_decision" => self.rpc_app_assistant_operator(method, params, peer_pid),
            "app_assistant_permissions" => {
                self.rpc_app_assistant_operator(method, params, peer_pid)
            }
            "app_assistant_permission_revoke" => {
                self.rpc_app_assistant_operator(method, params, peer_pid)
            }
            "app_assistant_permission_block" => {
                self.rpc_app_assistant_operator(method, params, peer_pid)
            }
            "app_screen_service_call" => self.rpc_app_screen_service_call(params, peer_pid),
            "app_screen_service_slot_prepare" => {
                self.rpc_app_screen_service_slot_prepare(params, peer_pid)
            }
            "app_screen_service_slot_confirm" => {
                self.rpc_app_screen_service_slot_confirm(params, peer_pid)
            }
            "app_screen_mint" => self.rpc_app_screen_mint(params, peer_pid),
            "app_screen_consume" => self.rpc_app_screen_consume(params, peer_pid),
            "app_approve" => self.rpc_app_approve(params, peer_pid),
            "app_revoke" => self.rpc_app_revoke(params, peer_pid),
            "app_set_team" => self.rpc_app_set_team(params, peer_pid),
            "app_add_worker" => self.rpc_app_add_worker(params, peer_pid),
            "master_dispatch" => self.rpc_master_dispatch(params, peer_pid),
            "question_escalate" => self.rpc_question_escalate(params, peer_pid),
            "agent_file_write" => self.rpc_agent_file_write(params, peer_pid),
            "master_identity_set" => self.rpc_master_identity_set(params, peer_pid),
            "master_start" => self.rpc_master_start(params, peer_pid),
            "master_summary" => self.rpc_master_summary(params, peer_pid),
            "master_state" => self.rpc_master_state(params, peer_pid),
            "master_models" => self.rpc_master_models(params, peer_pid),
            "master_command" => self.rpc_master_command(params, peer_pid),
            // CAD-615: permission requests. The master files and uses
            // them; only the operator decides or revokes.
            "master_ask_permission" => self.rpc_master_ask_permission(params, peer_pid),
            "master_peek_grant" => self.rpc_master_peek_grant(params, peer_pid),
            "master_permission_use" => self.rpc_master_permission_use(params, peer_pid),
            "master_permission_allow_once" => {
                self.rpc_master_permission_allow_once(params, peer_pid)
            }
            "master_permission_always" => self.rpc_master_permission_always(params, peer_pid),
            "master_permission_reject" => self.rpc_master_permission_reject(params, peer_pid),
            "master_permission_revoke" => self.rpc_master_permission_revoke(params, peer_pid),
            "master_permission_list" => self.rpc_master_permission_list(params, peer_pid),
            // CAD-574: the operator's Needs-you snooze/dismiss — a row
            // suppression is the operator's call alone.
            "needs_dismiss" => self.rpc_needs_dismiss(params, peer_pid),
            "reports_changed" => self.rpc_reports_changed(peer_pid),
            "report_verdict" => self.rpc_report_verdict(params, peer_pid),
            "answer_route" => self.rpc_answer_route(params, peer_pid),
            "delivery_list" => self.rpc_delivery_list(params, peer_pid),
            "delivery_private_list" => self.rpc_delivery_private_list(params, peer_pid),
            "delivery_private_reconcile" => self.rpc_delivery_private_reconcile(params, peer_pid),
            "delivery_legacy_list" => self.rpc_delivery_legacy_list(params, peer_pid),
            "delivery_publish" => self.rpc_delivery_publish(params, peer_pid),
            "delivery_publish_reconcile" => self.rpc_delivery_publish_reconcile(params, peer_pid),
            "delivery_requirements" => self.rpc_delivery_requirements(params),
            "delivery_review_evidence" => self.rpc_delivery_review_evidence(params, peer_pid),
            "delivery_observe" => self.rpc_delivery_observe(params, peer_pid),
            "delivery_merge" => self.rpc_delivery_merge(params, peer_pid),
            "delivery_approve" => self.rpc_delivery_approve(params, peer_pid),
            "delivery_decline" => self.rpc_delivery_decline(params, peer_pid),
            "operator_link_mint" => self.rpc_operator_link_mint(params, peer_pid),
            "operator_session_open" => self.rpc_operator_session_open(params, peer_pid),
            "operator_session_open_device" => {
                self.rpc_operator_session_open_device(params, peer_pid)
            }
            "operator_session_check" => self.rpc_operator_session_check(params),
            #[cfg(all(target_os = "linux", target_arch = "x86_64"))]
            "credential_entry_session_check" => self.rpc_credential_entry_session_check(params),
            "credential_entry_config" => self.rpc_credential_entry_config(params, peer_pid),
            #[cfg(all(target_os = "linux", target_arch = "x86_64"))]
            "credential_entry_continue_mint" => {
                self.rpc_credential_entry_continue_mint(params, peer_pid)
            }
            "credential_entry_continue_open" => {
                self.rpc_credential_entry_continue_open(params, peer_pid)
            }
            "board_session_open" => self.rpc_board_session_open(params, peer_pid),
            "board_session_check" => self.rpc_board_session_check(params),
            "human_actor_check" => self.rpc_human_actor_check(params, peer_pid),
            "human_roster_scope" => self.rpc_human_roster_scope(params, peer_pid),
            "human_people_search" => self.rpc_human_people_search(params, peer_pid),
            "human_rooms_list" => self.rpc_human_rooms_list(params, peer_pid),
            "human_dm_open" => self.rpc_human_dm_open(params, peer_pid),
            "human_group_create" => self.rpc_human_group_create(params, peer_pid),
            "human_room_read" => self.rpc_human_room_read(params, peer_pid),
            "human_room_post" => self.rpc_human_room_post(params, peer_pid),
            "human_room_mark_read" => self.rpc_human_room_mark_read(params, peer_pid),
            "human_notification_delivery_prepare" => {
                self.rpc_human_notification_delivery_prepare(params, peer_pid)
            }
            "human_notification_delivery_finish" => {
                self.rpc_human_notification_delivery_finish(params, peer_pid)
            }
            "human_push_presence" => self.rpc_human_push_presence(params, peer_pid),
            "human_notifications" => self.rpc_human_notifications(params, peer_pid),
            "human_notifications_read" => self.rpc_human_notifications_read(params, peer_pid),
            "human_notification_prefs_set" => {
                self.rpc_human_notification_prefs_set(params, peer_pid)
            }
            "human_room_mute" => self.rpc_human_room_mute(params, peer_pid),
            "human_push_subscribe" => self.rpc_human_push_subscribe(params, peer_pid),
            "human_push_rebind" => self.rpc_human_push_rebind(params, peer_pid),
            "human_push_unsubscribe" => self.rpc_human_push_unsubscribe(params, peer_pid),
            "human_room_add" => self.rpc_human_room_add(params, peer_pid),
            "human_room_remove" => self.rpc_human_room_remove(params, peer_pid),
            "human_agents_list" => self.rpc_human_agents_list(params, peer_pid),
            "human_room_ask" => self.rpc_human_room_ask(params, peer_pid),
            "issue_comment_mentions" => self.rpc_issue_comment_mentions(params, peer_pid),
            "board_session_member" => self.rpc_board_session_member(params, peer_pid),
            "operator_session_logout" => self.rpc_operator_session_logout(params, peer_pid),
            "operator_session_stolen" => self.rpc_operator_session_stolen(params, peer_pid),
            "device_login_config" => self.rpc_device_login_config(),
            "operator_device_login_set" => self.rpc_operator_device_login_set(params, peer_pid),
            "operator_device_login_clear" => self.rpc_operator_device_login_clear(params, peer_pid),
            "operator_device_login_show" => self.rpc_operator_device_login_show(params, peer_pid),
            "operator_sessions" => self.rpc_operator_sessions(params, peer_pid),
            "operator_secret_rotate" => self.rpc_operator_secret_rotate(params, peer_pid),
            "connection_providers" => self.rpc_connection(method, params, peer_pid),
            "connection_list" => self.rpc_connection(method, params, peer_pid),
            "connection_show" => self.rpc_connection(method, params, peer_pid),
            "connection_check" => self.rpc_connection(method, params, peer_pid),
            "connection_create" => self.rpc_connection(method, params, peer_pid),
            "connection_rotate" => self.rpc_connection(method, params, peer_pid),
            "connection_revoke" => self.rpc_connection(method, params, peer_pid),
            "connection_test" => self.rpc_connection(method, params, peer_pid),
            "connection_custody_initialize" => {
                self.rpc_connection_custody(method, params, peer_pid)
            }
            "connection_custody_unlock" => self.rpc_connection_custody(method, params, peer_pid),
            "connection_custody_lock" => self.rpc_connection_custody(method, params, peer_pid),
            "connection_custody_status" => self.rpc_connection_custody(method, params, peer_pid),
            #[cfg(all(target_os = "linux", target_arch = "x86_64"))]
            "credential_request_create" => credential_entry_rpc::rpc_credential_entry(
                self,
                method,
                params,
                peer_pid,
                |attempt, input| self.apply_human_credential_attempt(attempt, input),
            ),
            #[cfg(all(target_os = "linux", target_arch = "x86_64"))]
            "credential_request_show" => credential_entry_rpc::rpc_credential_entry(
                self,
                method,
                params,
                peer_pid,
                |attempt, input| self.apply_human_credential_attempt(attempt, input),
            ),
            #[cfg(all(target_os = "linux", target_arch = "x86_64"))]
            "credential_request_list" => credential_entry_rpc::rpc_credential_entry(
                self,
                method,
                params,
                peer_pid,
                |attempt, input| self.apply_human_credential_attempt(attempt, input),
            ),
            #[cfg(all(target_os = "linux", target_arch = "x86_64"))]
            "credential_request_status" => credential_entry_rpc::rpc_credential_entry(
                self,
                method,
                params,
                peer_pid,
                |attempt, input| self.apply_human_credential_attempt(attempt, input),
            ),
            #[cfg(all(target_os = "linux", target_arch = "x86_64"))]
            "credential_request_cancel" => credential_entry_rpc::rpc_credential_entry(
                self,
                method,
                params,
                peer_pid,
                |attempt, input| self.apply_human_credential_attempt(attempt, input),
            ),
            #[cfg(all(target_os = "linux", target_arch = "x86_64"))]
            "credential_entry_session" => credential_entry_rpc::rpc_credential_entry(
                self,
                method,
                params,
                peer_pid,
                |attempt, input| self.apply_human_credential_attempt(attempt, input),
            ),
            #[cfg(all(target_os = "linux", target_arch = "x86_64"))]
            "credential_request_submit" => credential_entry_rpc::rpc_credential_entry(
                self,
                method,
                params,
                peer_pid,
                |attempt, input| self.apply_human_credential_attempt(attempt, input),
            ),
            #[cfg(all(target_os = "linux", target_arch = "x86_64"))]
            "protected_management_session" => {
                protected_management_rpc::rpc_protected_management(self, method, params, peer_pid)
            }
            #[cfg(all(target_os = "linux", target_arch = "x86_64"))]
            "protected_management_status" => {
                protected_management_rpc::rpc_protected_management(self, method, params, peer_pid)
            }
            #[cfg(all(target_os = "linux", target_arch = "x86_64"))]
            "protected_management_action" => {
                protected_management_rpc::rpc_protected_management(self, method, params, peer_pid)
            }
            "crm_smtp_bind" => self.rpc_crm_smtp(method, params, peer_pid),
            "crm_smtp_rebind" => self.rpc_crm_smtp(method, params, peer_pid),
            "crm_smtp_revoke" => self.rpc_crm_smtp(method, params, peer_pid),
            "crm_smtp_show" => self.rpc_crm_smtp(method, params, peer_pid),
            "crm_smtp_test_send" => self.rpc_crm_smtp(method, params, peer_pid),
            "whatsapp_status" => self.rpc_whatsapp(method, params, peer_pid),
            "whatsapp_connect_session" => self.rpc_whatsapp(method, params, peer_pid),
            "whatsapp_conversations_list" => self.rpc_whatsapp(method, params, peer_pid),
            "whatsapp_conversations_show" => self.rpc_whatsapp(method, params, peer_pid),
            "whatsapp_messages" => self.rpc_whatsapp(method, params, peer_pid),
            "whatsapp_reply_prepare" => self.rpc_whatsapp(method, params, peer_pid),
            "whatsapp_reply_send" => self.rpc_whatsapp(method, params, peer_pid),
            "whatsapp_reply_status" => self.rpc_whatsapp(method, params, peer_pid),
            "whatsapp_templates_list" => self.rpc_whatsapp(method, params, peer_pid),
            "whatsapp_template_show" => self.rpc_whatsapp(method, params, peer_pid),
            "whatsapp_template_prepare" => self.rpc_whatsapp(method, params, peer_pid),
            "whatsapp_template_send" => self.rpc_whatsapp(method, params, peer_pid),
            "whatsapp_template_status" => self.rpc_whatsapp(method, params, peer_pid),
            "whatsapp_broadcasts_list" => self.rpc_whatsapp(method, params, peer_pid),
            "whatsapp_broadcast_show" => self.rpc_whatsapp(method, params, peer_pid),
            "whatsapp_broadcast_estimate" => self.rpc_whatsapp(method, params, peer_pid),
            "whatsapp_broadcast_results" => self.rpc_whatsapp(method, params, peer_pid),
            "whatsapp_broadcast_draft" => self.rpc_whatsapp(method, params, peer_pid),
            "whatsapp_broadcast_test_prepare" => self.rpc_whatsapp(method, params, peer_pid),
            "whatsapp_broadcast_test_send" => self.rpc_whatsapp(method, params, peer_pid),
            "whatsapp_broadcast_prepare" => self.rpc_whatsapp(method, params, peer_pid),
            "whatsapp_broadcast_send" => self.rpc_whatsapp(method, params, peer_pid),
            "whatsapp_broadcast_stop" => self.rpc_whatsapp(method, params, peer_pid),
            "whatsapp_handoff_set" => self.rpc_whatsapp(method, params, peer_pid),
            "whatsapp_handoff_release" => self.rpc_whatsapp(method, params, peer_pid),
            "crm_send_prepare" => self.rpc_crm_send(method, params, peer_pid),
            "crm_send_approve" => self.rpc_crm_send(method, params, peer_pid),
            "crm_send_show" => self.rpc_crm_send(method, params, peer_pid),
            "crm_send_list" => self.rpc_crm_send(method, params, peer_pid),
            "crm_send_resolve" => self.rpc_crm_send(method, params, peer_pid),
            "crm_send_origin_set" => self.rpc_crm_send(method, params, peer_pid),
            "crm_send_origin_show" => self.rpc_crm_send(method, params, peer_pid),
            "crm_autonomy_set" => self.rpc_crm_send(method, params, peer_pid),
            "crm_autonomy_show" => self.rpc_crm_send(method, params, peer_pid),
            // CAD-786: the token is the credential — deliberately NOT
            // operator-gated, and the answer reveals nothing.
            "crm_unsubscribe_redeem" => self.rpc_crm_unsubscribe_redeem(params),
            "platform_enroll" => self.rpc_platform_enroll(params, peer_pid),
            "platform_rotate" => self.rpc_platform_rotate(params, peer_pid),
            "platform_revoke" => self.rpc_platform_revoke(params, peer_pid),
            "platform_accounts" => self.rpc_platform_accounts(params),
            "platform_grant" => self.rpc_platform_grant(params, peer_pid),
            "platform_ungrant" => self.rpc_platform_ungrant(params, peer_pid),
            "platform_grants" => self.rpc_platform_grants(params, peer_pid),
            "platform_check" => self.rpc_platform_check(params, peer_pid),
            "platform_defaults" => self.rpc_platform_defaults(params),
            "platform_default_set" => self.rpc_platform_default_set(params, peer_pid),
            "platform_tools" => self.rpc_platform_tools(params, peer_pid),
            "platform_call" => self.rpc_platform_call(params, peer_pid),
            "platform_effects" => self.rpc_platform_effects(params, peer_pid),
            "platform_effect_close" => self.rpc_platform_effect_close(params, peer_pid),
            "platform_outbox" => self.rpc_platform_outbox(params, peer_pid),
            // CAD-580: the wiki v1 store — caller derived by
            // `wiki_caller`; `wiki_as` binds only on an operator
            // connection.
            "wiki_ls" => self.rpc_wiki_ls(params, peer_pid),
            "wiki_read" => self.rpc_wiki_read(params, peer_pid),
            "wiki_write" => self.rpc_wiki_write(params, peer_pid),
            "wiki_put_blob" => self.rpc_wiki_put_blob(params, peer_pid),
            "wiki_transfer" => self.rpc_wiki_transfer(params, peer_pid),
            "wiki_mkdir" => self.rpc_wiki_mkdir(params, peer_pid),
            "wiki_mv" => self.rpc_wiki_mv(params, peer_pid),
            "wiki_rm" => self.rpc_wiki_rm(params, peer_pid),
            "wiki_search" => self.rpc_wiki_search(params, peer_pid),
            "wiki_history" => self.rpc_wiki_history(params, peer_pid),
            "wiki_collection_get" => self.rpc_wiki_collection_get(params, peer_pid),
            "wiki_collection_put" => self.rpc_wiki_collection_put(params, peer_pid),
            "wiki_read_revision" => self.rpc_wiki_read_revision(params, peer_pid),
            "wiki_corrections_list" => self.rpc_wiki_corrections_list(params, peer_pid),
            "wiki_corrections_submit" => self.rpc_wiki_corrections_submit(params, peer_pid),
            "wiki_corrections_review" => self.rpc_wiki_corrections_review(params, peer_pid),
            // CAD-719: operator-scoped index health + the explicit
            // refresh; the wiki allowlist does not apply — these gate
            // on `operator_connection`, never `wiki_caller`/`wiki_as`.
            "wiki_index_status" => self.rpc_wiki_index_status(params, peer_pid),
            "wiki_index_refresh" => self.rpc_wiki_index_refresh(params, peer_pid),
            // CAD-2018: the native trash browser — operator-only,
            // connection-bound like the index reads above; the field
            // allowlist refuses any identity claim.
            "wiki_trash_list" => self.rpc_wiki_trash_list(params, peer_pid),
            "wiki_trash_items" => self.rpc_wiki_trash_items(params, peer_pid),
            // CAD-129: the deterministic test queue. Submit is attributed
            // to the caller; status, log and the queue summary are reads.
            "test_submit" => self.rpc_test_submit(params),
            "test_status" => self.rpc_test_status(params),
            "test_log" => self.rpc_test_log(params),
            "test_queue" => self.rpc_test_queue(),
            other => Err(Error::rejected(format!("Unknown method '{other}'"))),
        }
    }

    /// CAD-2215: the one scoped-reader cursor codec every current handler
    /// uses. It is loaded from the fixed `<state>/scoped-cursors.json`
    /// keyring record on every call and proven against the persisted
    /// workspace fingerprint, so a changed record, workspace or keyring is
    /// never silently accepted. Missing configuration, an uninitialized
    /// store, unsafe material or a mismatch is one generic unavailable
    /// refusal — never a fallback or an empty success.
    pub(crate) fn scoped_cursor_codec(&self) -> Result<scoped_cursor::ScopedCursorCodec> {
        let tracker = self
            .pm_dir()
            .map_err(|_| scoped_cursor_config::unavailable())?;
        scoped_cursor_config::load_codec(&self.state_dir, &tracker, &self.store)
    }

    /// CAD-2215: `cadence daemon cursor-key-init` — the only writer of the
    /// scoped-cursor keyring bind. The caller must be the proven operator
    /// connection BEFORE any key file is read; the request carries no path,
    /// identity or key material.
    pub(super) fn rpc_scoped_cursor_initialize(
        &self,
        params: &Value,
        peer_pid: u32,
    ) -> Result<Value> {
        self.operator_connection("scoped_cursor_initialize", params, peer_pid)?;
        if !params.as_object().is_some_and(|object| object.is_empty()) {
            return Err(Error::rejected(
                "scoped_cursor_initialize takes no parameters",
            ));
        }
        let tracker = self
            .pm_dir()
            .map_err(|_| scoped_cursor_config::unavailable())?;
        scoped_cursor_config::initialize(&self.state_dir, &tracker, &self.store)
    }
}
