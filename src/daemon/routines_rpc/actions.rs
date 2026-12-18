use std::sync::Arc;

use serde_json::{json, Value};

use super::super::*;
use super::{parse_allowed_agents, parse_checklist};
use crate::error::{Error, Result};
use crate::store::routines::{ChecklistStep, ConnectionPolicyInput, RoutineCreate};

impl Shared {
    pub(in crate::daemon) fn rpc_routine_proposal_decide(
        self: &Arc<Self>,
        params: &Value,
        peer_pid: u32,
    ) -> Result<Value> {
        self.operator_connection("routine proposal decide", params, peer_pid)?;
        let proposal_id = params
            .get("proposal_id")
            .or_else(|| params.get("id"))
            .and_then(Value::as_str)
            .ok_or_else(|| Error::rejected("routine proposal decide requires 'proposal_id'"))?;
        let decision = required_str(params, "decision")?;
        let approve = match decision {
            "approve" | "approved" => true,
            "dismiss" | "dismissed" | "reject" | "rejected" => false,
            _ => {
                return Err(Error::rejected(
                    "proposal decision must be 'approve' or 'dismiss'",
                ))
            }
        };

        let existing = self.store.staged_proposal_get(proposal_id)?;
        if existing.state != "pending" {
            return Err(Error::rejected(format!(
                "staged proposal '{proposal_id}' is already '{}'",
                existing.state
            )));
        }

        if !approve {
            let decided = self.store.staged_proposal_decide(proposal_id, "dismiss")?;
            self.wake();
            return Ok(json!({
                "ok": true,
                "proposal": decided.to_json(),
            }));
        }

        match existing.kind.as_str() {
            "wiki_propose" => {
                let path = existing
                    .payload
                    .get("path")
                    .and_then(Value::as_str)
                    .ok_or_else(|| Error::rejected("wiki_propose payload is missing 'path'"))?;
                let text = existing
                    .payload
                    .get("text")
                    .and_then(Value::as_str)
                    .ok_or_else(|| Error::rejected("wiki_propose payload is missing 'text'"))?;
                let pm = self.pm()?;
                let write_out =
                    crate::wiki::write(&pm, &crate::wiki::Caller::Operator, path, text, None)?;
                if write_out["committed"] == true {
                    self.wiki_index.kick();
                }
                let decided = self.store.staged_proposal_decide(proposal_id, "approve")?;
                self.wake();
                Ok(json!({
                    "ok": true,
                    "proposal": decided.to_json(),
                    "wiki": write_out,
                }))
            }
            "routine_propose" => {
                let payload = &existing.payload;
                let name = payload
                    .get("name")
                    .and_then(Value::as_str)
                    .unwrap_or(&existing.title)
                    .to_string();
                let agent_alias = payload
                    .get("agent_alias")
                    .and_then(Value::as_str)
                    .ok_or_else(|| {
                        Error::rejected("routine_propose payload is missing 'agent_alias'")
                    })?
                    .to_string();
                let trigger_kind = payload
                    .get("trigger_kind")
                    .and_then(Value::as_str)
                    .unwrap_or("schedule")
                    .to_string();
                let cron = payload
                    .get("cron")
                    .and_then(Value::as_str)
                    .map(str::to_string);
                let interval_mins = payload.get("interval_mins").and_then(Value::as_i64);
                let timezone = payload
                    .get("timezone")
                    .and_then(Value::as_str)
                    .map(str::to_string);
                let event_source = payload
                    .get("event_source")
                    .and_then(Value::as_str)
                    .map(str::to_string);
                let target_kind = payload
                    .get("target_kind")
                    .and_then(Value::as_str)
                    .unwrap_or("markdown")
                    .to_string();
                let markdown_path = payload
                    .get("markdown_path")
                    .and_then(Value::as_str)
                    .map(str::to_string);
                let script_path = payload
                    .get("script_path")
                    .and_then(Value::as_str)
                    .map(str::to_string);
                let checklist: Vec<ChecklistStep> = payload
                    .get("checklist")
                    .cloned()
                    .map(serde_json::from_value)
                    .transpose()
                    .map_err(|e| Error::rejected(format!("invalid proposal checklist: {e}")))?
                    .unwrap_or_default();

                let mut approved_rev: Option<String> = None;
                let mut approved_sha: Option<String> = None;
                if matches!(target_kind.as_str(), "markdown" | "script_then_markdown") {
                    let md = markdown_path.as_deref().ok_or_else(|| {
                        Error::rejected("routine_propose requires 'markdown_path'")
                    })?;
                    let (_, live_rev) = self.resolve_routine_markdown(md)?;
                    approved_rev = Some(live_rev);
                }
                if matches!(target_kind.as_str(), "script" | "script_then_markdown") {
                    let sp = script_path
                        .as_deref()
                        .ok_or_else(|| Error::rejected("routine_propose requires 'script_path'"))?;
                    let (_, live_sha) = self.resolve_routine_script(sp)?;
                    approved_sha = Some(live_sha);
                }

                let now_epoch = crate::issue::time::now_epoch();
                let created = self.store.routine_create(RoutineCreate {
                    name,
                    agent_alias,
                    trigger_kind,
                    cron,
                    interval_mins,
                    timezone,
                    event_source,
                    target_kind,
                    markdown_path,
                    script_path,
                    destination_thread: None,
                    connection_account: None,
                    checklist,
                    inputs: json!({}),
                    now_epoch,
                })?;
                let activated = self.store.routine_approve(
                    &created.id,
                    approved_rev,
                    approved_sha,
                    now_epoch,
                )?;
                let decided = self.store.staged_proposal_decide(proposal_id, "approve")?;
                self.wake();
                Ok(json!({
                    "ok": true,
                    "proposal": decided.to_json(),
                    "routine": self.project_routine(&activated)?,
                }))
            }
            other => Err(Error::rejected(format!(
                "unsupported proposal kind '{other}'"
            ))),
        }
    }

    pub(in crate::daemon) fn rpc_routine_pause(
        self: &Arc<Self>,
        params: &Value,
        peer_pid: u32,
    ) -> Result<Value> {
        self.operator_connection("routine pause", params, peer_pid)?;
        let id = required_str(params, "id")?;
        let reason = optional_str(params, "reason");
        let paused = self.store.routine_pause(id, reason)?;
        self.wake();
        Ok(json!({
            "ok": true,
            "routine": self.project_routine(&paused)?,
        }))
    }

    pub(in crate::daemon) fn rpc_routine_resume(
        self: &Arc<Self>,
        params: &Value,
        peer_pid: u32,
    ) -> Result<Value> {
        self.operator_connection("routine resume", params, peer_pid)?;
        let id = required_str(params, "id")?;
        let resumed = self
            .store
            .routine_resume(id, crate::issue::time::now_epoch())?;
        self.wake();
        Ok(json!({
            "ok": true,
            "routine": self.project_routine(&resumed)?,
        }))
    }

    pub(in crate::daemon) fn rpc_routine_remove(
        self: &Arc<Self>,
        params: &Value,
        peer_pid: u32,
    ) -> Result<Value> {
        self.operator_connection("routine remove", params, peer_pid)?;
        let id = required_str(params, "id")?;
        let removed = self.store.routine_remove(id)?;
        self.wake();
        Ok(json!({
            "ok": true,
            "removed": removed.id,
        }))
    }

    pub(in crate::daemon) fn rpc_wiki_propose(&self, params: &Value) -> Result<Value> {
        let proposed_by = optional_str(params, "by").unwrap_or("operator");
        let path = required_str(params, "path")?;
        let norm = crate::wiki::normalize(path)?;
        if norm.is_empty() || !norm.ends_with(".md") {
            return Err(Error::rejected(
                "wiki_propose requires a normalized '.md' wiki path",
            ));
        }
        let text = required_str(params, "text")?;
        let title = optional_str(params, "title")
            .map(str::to_string)
            .unwrap_or_else(|| format!("Playbook draft: wiki:{norm}"));
        let rev = crate::wiki::rev_bytes(text.as_bytes());
        let proposal = self.store.staged_proposal_create(
            "wiki_propose",
            proposed_by,
            &title,
            &json!({
                "path": norm,
                "markdown_path": format!("wiki:{norm}"),
                "text": text,
                "proposed_rev": rev,
            }),
        )?;
        self.wake();
        Ok(json!({
            "ok": true,
            "proposal": proposal.to_json(),
        }))
    }

    pub(in crate::daemon) fn rpc_routine_propose(&self, params: &Value) -> Result<Value> {
        let proposed_by = optional_str(params, "by").unwrap_or("operator");
        let name = required_str(params, "name")?;
        let agent_alias = params
            .get("agent_alias")
            .or_else(|| params.get("agent"))
            .and_then(Value::as_str)
            .ok_or_else(|| Error::rejected("routine_propose requires 'agent_alias'"))?;
        crate::proto::identifier(agent_alias, "Agent alias")?;
        let trigger_kind = optional_str(params, "trigger_kind").unwrap_or("schedule");
        if trigger_kind == "schedule" {
            let tz = optional_str(params, "timezone").ok_or_else(|| {
                Error::rejected("routine_propose schedule requires explicit IANA 'timezone'")
            })?;
            crate::store::routines::parse_iana_timezone(tz)?;
            let _ = crate::store::routines::next_due_instant(
                optional_str(params, "cron"),
                params.get("interval_mins").and_then(Value::as_i64),
                tz,
                crate::issue::time::now_epoch(),
            )?;
        }
        let proposal = self.store.staged_proposal_create(
            "routine_propose",
            proposed_by,
            name,
            &json!({
                "name": name,
                "agent_alias": agent_alias,
                "trigger_kind": trigger_kind,
                "cron": params.get("cron").cloned().unwrap_or(Value::Null),
                "interval_mins": params.get("interval_mins").cloned().unwrap_or(Value::Null),
                "timezone": params.get("timezone").cloned().unwrap_or(Value::Null),
                "event_source": params.get("event_source").cloned().unwrap_or(Value::Null),
                "target_kind": optional_str(params, "target_kind").unwrap_or("markdown"),
                "markdown_path": params.get("markdown_path").cloned().unwrap_or(Value::Null),
                "script_path": params.get("script_path").cloned().unwrap_or(Value::Null),
                "checklist": parse_checklist(params)?,
            }),
        )?;
        self.wake();
        Ok(json!({
            "ok": true,
            "proposal": proposal.to_json(),
        }))
    }

    pub(in crate::daemon) fn rpc_connection_policy_get(
        &self,
        params: &Value,
        peer_pid: u32,
    ) -> Result<Value> {
        self.operator_connection("connection policy get", params, peer_pid)?;
        let id = params
            .get("connection_id")
            .or_else(|| params.get("id"))
            .and_then(Value::as_str)
            .ok_or_else(|| Error::rejected("connection policy get requires 'connection_id'"))?;
        let cred = self.store.connection_credential(id)?;
        let fallback_provider = cred.as_ref().map(|r| r.platform.as_str()).unwrap_or("");
        let account = cred.as_ref().map(|r| r.account.as_str()).unwrap_or("");
        let policy = self
            .store
            .connection_policy_resolve(id, fallback_provider, account)?;
        Ok(json!({ "policy": policy.to_json() }))
    }

    pub(in crate::daemon) fn rpc_connection_policy_set(
        self: &Arc<Self>,
        params: &Value,
        peer_pid: u32,
    ) -> Result<Value> {
        self.operator_connection("connection policy set", params, peer_pid)?;
        let id = params
            .get("connection_id")
            .or_else(|| params.get("id"))
            .and_then(Value::as_str)
            .ok_or_else(|| Error::rejected("connection policy set requires 'connection_id'"))?;
        if id.is_empty()
            || id.len() > 128
            || !id
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'))
        {
            return Err(Error::rejected("connection ID is invalid"));
        }

        let visibility = required_str(params, "visibility")?.to_string();
        let write_mode = optional_str(params, "write_mode")
            .unwrap_or("ask_approval")
            .to_string();
        let allow_external_triggers = params
            .get("allow_external_triggers")
            .and_then(Value::as_bool)
            .unwrap_or(false);
        let is_default = params
            .get("is_default")
            .and_then(Value::as_bool)
            .unwrap_or(false);
        let owner_user_id = optional_str(params, "owner_user_id").map(str::to_string);
        let allowed_agents = parse_allowed_agents(params)?;
        let expected_policy_revision = params
            .get("expected_policy_revision")
            .and_then(Value::as_i64);

        let existing_cred = self.store.connection_credential(id)?;
        let provider = existing_cred
            .as_ref()
            .map(|r| r.platform.clone())
            .or_else(|| optional_str(params, "provider").map(str::to_string))
            .unwrap_or_default();
        let account = existing_cred
            .as_ref()
            .map(|r| r.account.as_str())
            .unwrap_or("");
        let existing_policy = self
            .store
            .connection_policy_resolve(id, &provider, account)?;

        // CAD-2317 Acceptance #4: Switching a shared connection to Personal
        // MUST clear/revoke the shared credential first before applying personal mode.
        let mut shared_credential_cleared = false;
        if existing_policy.visibility == "shared" && visibility == "personal" {
            if let Some(ref record) = existing_cred {
                self.revoke_inner_expected(
                    &json!({
                        "platform": record.platform,
                        "account": record.account,
                    }),
                    Some(id),
                    Some(record.credential_revision),
                )?;
                shared_credential_cleared = true;
            }
        }

        let saved = self.store.connection_policy_set(ConnectionPolicyInput {
            connection_id: id.to_string(),
            provider: provider.clone(),
            visibility: visibility.clone(),
            owner_user_id: owner_user_id.clone(),
            is_default,
            write_mode: write_mode.clone(),
            allow_external_triggers,
            allowed_agents: allowed_agents.clone(),
            expected_policy_revision,
        })?;

        if let Some(ref record) = existing_cred {
            if shared_credential_cleared || visibility == "shared" {
                let _ = self.store.connection_policy_set(ConnectionPolicyInput {
                    connection_id: format!("acct:{}:{}", record.platform, record.account),
                    provider,
                    visibility,
                    owner_user_id,
                    is_default,
                    write_mode,
                    allow_external_triggers,
                    allowed_agents,
                    expected_policy_revision: None,
                });
            }
        }
        self.wake();
        Ok(json!({
            "ok": true,
            "policy": saved.to_json(),
            "shared_credential_cleared": shared_credential_cleared,
        }))
    }

    pub(in crate::daemon) fn rpc_credential_request_continue(
        self: &Arc<Self>,
        params: &Value,
        peer_pid: u32,
    ) -> Result<Value> {
        self.operator_connection("credential request continue", params, peer_pid)?;
        let request_id = required_str(params, "request_id")?;
        if self
            .store
            .credential_request_resolution(request_id)?
            .is_some()
        {
            return Err(Error::rejected(
                "credential_request_already_resumed: paused reply was already continued",
            ));
        }

        let request = self
            .store
            .credential_request(request_id)?
            .ok_or_else(|| Error::rejected("credential request is unavailable"))?;

        let chosen_connection_id = optional_str(params, "connection_id")
            .map(str::to_string)
            .or_else(|| request.result_connection_id.clone())
            .or_else(|| request.connection_id.clone())
            .ok_or_else(|| {
                Error::rejected(
                    "credential request has no active connection account to resume with",
                )
            })?;

        let override_supplied = optional_str(params, "connection_id").is_some();
        let request_ready =
            request.state == "done" && matches!(request.status.as_str(), "saved" | "verified");
        if !override_supplied && !request_ready {
            return Err(Error::rejected(
                "reconnect is not complete yet; complete sign-in or choose another connected account",
            ));
        }

        // Verify live enrolled credential + unlocked custody readiness (`CAD-1085`).
        let cred = self
            .store
            .connection_credential(&chosen_connection_id)?
            .ok_or_else(|| Error::rejected("selected connection is unavailable or revoked"))?;
        if cred.platform != request.provider {
            return Err(Error::rejected(
                "selected connection belongs to a different provider",
            ));
        }
        if !override_supplied
            && cred
                .custody
                .starts_with(crate::platform::encrypted_sqlite::TAG_PREFIX)
            && !self.protected_credential_request_ready(&request)
        {
            return Err(Error::rejected(
                "custody_not_ready: credential custody key is locked or protected context changed",
            ));
        }
        {
            let _admission = self.custody_operation()?;
            crate::platform::load_credential(
                &self.store,
                &self.platform_custody,
                &cred.platform,
                &cred.account,
            )
            .map_err(|_| {
                Error::rejected("custody_not_ready: credential custody is locked or unavailable")
            })?;
        }

        let agents = self.store.agents()?;
        let target_agent = agents
            .iter()
            .find(|a| {
                a.archived_at.is_none()
                    && (Some(a.uid.as_str()) == request.target_agent_uid.as_deref()
                        || Some(a.uid.as_str()) == request.requester_participant.as_deref())
            })
            .cloned()
            .or_else(|| {
                self.store
                    .agent("master")
                    .ok()
                    .filter(|a| a.archived_at.is_none())
            })
            .ok_or_else(|| {
                Error::rejected(
                    "target agent for paused conversation is unavailable; cannot continue reply",
                )
            })?;

        let mid = format!("msg-resume-{}", uuid::Uuid::new_v4().simple());
        let body = format!(
            "Connection '{}' ({} / {}) is ready. Continue your paused reply.",
            request.provider, cred.account, chosen_connection_id
        );
        let conv = request.conversation_id.as_deref();
        self.store.enqueue_steered_for_with_conversation(
            &target_agent.alias,
            Some(&target_agent.uid),
            &body,
            None,
            &mid,
            "user",
            None,
            None,
            None,
            &crate::store::Sender::Operator,
            &crate::store::Steer::NONE,
            None,
            None,
            None,
            conv,
            None,
            None,
            None,
            None,
            None,
        )?;
        self.notify_agent(&target_agent.alias);
        let resolution = self.store.record_credential_request_resolution(
            request_id,
            &chosen_connection_id,
            &mid,
            conv,
        )?;
        self.wake();
        Ok(json!({
            "ok": true,
            "request_id": resolution.request_id,
            "connection_id": resolution.connection_id,
            "resumed": true,
            "message_id": resolution.message_id,
            "conversation_id": resolution.conversation_id,
        }))
    }

    pub(in crate::daemon) fn run_due_routines_tick(self: &Arc<Self>) {
        let now_epoch = crate::issue::time::now_epoch();
        let Ok(due) = self.store.routines_due(now_epoch) else {
            return;
        };
        for routine in due {
            let Some(slot) = routine.next_due_at else {
                continue;
            };
            let _ = self.execute_routine_gated(&routine.id, slot, now_epoch, "schedule");
        }
    }

    #[cfg(all(target_os = "linux", target_arch = "x86_64"))]
    fn protected_credential_request_ready(
        &self,
        request: &crate::store::credential_requests::CredentialRequest,
    ) -> bool {
        super::super::credential_entry_rpc::credential_request_ready(self, request)
    }

    #[cfg(not(all(target_os = "linux", target_arch = "x86_64")))]
    fn protected_credential_request_ready(
        &self,
        _request: &crate::store::credential_requests::CredentialRequest,
    ) -> bool {
        false
    }
}
