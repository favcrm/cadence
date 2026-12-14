use std::io::Read as _;

use super::super::*;
use super::{MemberCaller, MemberReprove, MEMBER_JWKS};
use crate::board_identity;

impl Shared {
    /// CAD-1380: a member-bound personal assistant (`assist-*` alias)
    /// reaches only the member-assistant verb surface — its own
    /// conversation/thread reads, its own message report, the job
    /// records bound to it, and the assist plumbing. Every generic
    /// worker/operator verb — other agents, issues, wiki, dispatch,
    /// register, operator effects — is refused here, before the method
    /// runs, by the derived caller's alias class. This is the
    /// member-boundary complement to `master_policy`: it scopes the
    /// member's own runtime (a worker agent), never widens it.
    ///
    /// The check reads only the derived caller identity — never a
    /// request field. A connection that derives no agent identity
    /// (operator, unproven) is untouched: it takes its own rule.
    pub(in crate::daemon) fn member_assist_policy(
        &self,
        method: &str,
        params: &Value,
        peer_pid: u32,
    ) -> Result<()> {
        // `member_*` verbs themselves are gated by `member_caller` (the
        // proven relay + signed envelope), not by this agent-class gate —
        // an assist alias never calls them itself.
        if method.starts_with("member_") {
            return Ok(());
        }
        // CAD-1380 target-side privacy: a member-owned read is refused for an
        // ordinary or unproven caller BEFORE the handler runs, keyed on the
        // canonical target from the real store (never a raw prefix or request
        // claim). Operator and bound-owner access stay on their own rules.
        self.member_target_read_guard(method, params, peer_pid)?;
        let alias = match self.caller_identity(peer_pid) {
            Ok(Caller::Agent(v)) => v.agent.alias.clone(),
            _ => return Ok(()),
        };
        // The member boundary is SOURCE-VERIFIED and fail-CLOSED: the
        // caller is a member assistant iff the `assistants` table holds
        // a binding for this alias — the immutable (org, sub) record,
        // never a request field or a name prefix. A revoked/archived
        // binding KEEPS the alias inside the member boundary (it is
        // still a member assistant, just a dead one — the per-resource
        // checks below still refuse); it does NOT drop to generic
        // worker rules. A store read failure here is an error, not an
        // "unbound" answer — the member boundary never falls open on an
        // unreadable binding table.
        let binding = match self.store.assistant_for_alias(&alias) {
            Ok(Some(b)) => b,
            Ok(None) => return Ok(()), // not a member assistant — ordinary worker/operator rule
            Err(e) => {
                return Err(Error::rejected(format!(
                    "member assist refused: the assistant binding for '{alias}' could not be \
                     read ({e}) — the member boundary fails closed"
                )));
            }
        };
        // CAD-1380 R1: a revoked/archived binding never falls back to
        // generic rules; it is refused for every method, before the surface.
        if !binding.is_active() {
            return Err(Error::rejected(format!(
                "assist agent '{alias}' may not {method}: its assistant binding is {} — \
                 a revoked or archived member has no surface (CAD-1380)",
                binding.state
            )));
        }
        // The member-assistant verb surface — a bounded whitelist, each
        // entry carrying the per-resource check its handler needs. A
        // method absent here is refused before it runs; a method
        // present but naming a resource outside the member's own
        // surface is refused by the per-verb arm below.
        match method {
            // Own alias only: the agent reads/steers/interrupts itself.
            "agent_show" | "agent_events" | "agent_send" | "agent_ask" => {
                let target = params
                    .get("alias")
                    .or_else(|| params.get("to"))
                    .or_else(|| params.get("agent"))
                    .and_then(Value::as_str);
                // A missing target means the handler resolves to the
                // caller's own alias; a present one must equal it.
                if let Some(t) = target {
                    if t != alias {
                        return Err(Error::rejected(format!(
                            "assist agent '{alias}' may not {method} '{t}' — only its own \
                             principal surface (CAD-1380)"
                        )));
                    }
                }
            }
            // Own conversation thread only.
            "thread_read" => {
                let target = params
                    .get("alias")
                    .and_then(Value::as_str)
                    .unwrap_or(alias.as_str());
                if target != alias {
                    return Err(Error::rejected(format!(
                        "assist agent '{alias}' may not thread_read '{target}' — only its own \
                         conversation (CAD-1380)"
                    )));
                }
            }
            // Own messages only. `message_report` resolves its target through
            // the existing caller-bound resolver (its own held turn when no id
            // is named, or an explicit id/prefix limited to this alias), then
            // asserts the resolved message belongs to this alias. Downstream
            // token/generation/state gates still run in the handler.
            "message_report" => {
                // Every form resolves through the caller-bound resolver first
                // (exact id, unique own prefix, or the held turn), so ownership
                // is checked on the CANONICAL id, never a raw prefix.
                let id = match params.get("message").and_then(Value::as_str) {
                    Some(named) => self.resolve_message_id_for(peer_pid, named)?,
                    None => self.report_target(params, peer_pid)?.0,
                };
                let own = self
                    .store
                    .message(&id)
                    .ok()
                    .flatten()
                    .map(|m| m.alias == alias)
                    .unwrap_or(false);
                if !own {
                    return Err(Error::rejected(format!(
                        "assist agent '{alias}' may not {method} '{id}' — the message is not \
                         its own (CAD-1380)"
                    )));
                }
            }
            // Own recipient only. `to` is required; there is no implicit self.
            "message_list" => {
                let target = params.get("to").and_then(Value::as_str).unwrap_or("");
                if target != alias {
                    return Err(Error::rejected(format!(
                        "assist agent '{alias}' may not {method} '{target}' — only its own \
                         mail (CAD-1380)"
                    )));
                }
            }
            // `message_read` names an id; bound to this alias's message row.
            "message_read" => {
                let id = params
                    .get("message")
                    .and_then(Value::as_str)
                    .unwrap_or_default();
                let own = self
                    .store
                    .message(id)
                    .ok()
                    .flatten()
                    .map(|m| m.alias == alias)
                    .unwrap_or(false);
                if !own {
                    return Err(Error::rejected(format!(
                        "assist agent '{alias}' may not {method} '{id}' — the message is not \
                         its own (CAD-1380)"
                    )));
                }
            }
            // Own bound jobs only: `job_show`/`job_events` name a job
            // this member's assistant owns or subscribes.
            "job_show" | "job_events" => {
                let job = params
                    .get("job")
                    .and_then(Value::as_str)
                    .unwrap_or_default();
                let owns = self
                    .store
                    .assist_request_owns(&binding.org, &binding.sub, job)
                    .unwrap_or(false);
                let subscribes = self
                    .store
                    .job_is_subscriber(job, &binding.org, &binding.sub)
                    .unwrap_or(false);
                if !owns && !subscribes {
                    return Err(Error::rejected(format!(
                        "assist agent '{alias}' may not {method} '{job}' — the job is not \
                         bound to its principal (CAD-1380)"
                    )));
                }
            }
            // A task read is scoped through its job's ownership.
            "task_show" => {
                let task_id = params
                    .get("task")
                    .and_then(Value::as_str)
                    .unwrap_or_default();
                let job_id = self
                    .store
                    .task(task_id)
                    .ok()
                    .map(|t| t.job_id)
                    .unwrap_or_default();
                let owns = self
                    .store
                    .assist_request_owns(&binding.org, &binding.sub, &job_id)
                    .unwrap_or(false);
                let subscribes = self
                    .store
                    .job_is_subscriber(&job_id, &binding.org, &binding.sub)
                    .unwrap_or(false);
                if !owns && !subscribes {
                    return Err(Error::rejected(format!(
                        "assist agent '{alias}' may not task_show '{task_id}' — the task is \
                         not bound to its principal (CAD-1380)"
                    )));
                }
            }
            // Interrupt: own live turn only — the alias it names must be
            // itself and a turn must actually be running.
            "interrupt" => {
                let target = params
                    .get("alias")
                    .and_then(Value::as_str)
                    .unwrap_or_default();
                let running = self.store.running_message(&alias).ok().flatten().is_some();
                if target != alias || !running {
                    return Err(Error::rejected(format!(
                        "assist agent '{alias}' may not interrupt '{target}' — only its own \
                         live turn (CAD-1380)"
                    )));
                }
            }
            // CAD-2832: own personal SOUL.md / MEMORY.md / permitted skills.
            // Identity is derived strictly from the connection; caller-supplied
            // target/principal fields are refused.
            "assistant_context_update"
            | "assistant_memory_search"
            | "assistant_memory_read"
            | "assistant_memory_undo"
            | "assistant_skill_show" => {
                for field in ["alias", "to", "agent", "org", "sub", "user", "assistant_id"] {
                    if params.get(field).is_some() {
                        return Err(Error::rejected(format!(
                            "assist agent '{alias}' may not pass '{field}' to {method} — \
                             identity comes from the connection (CAD-2832)"
                        )));
                    }
                }
            }
            // Every other method — including broad reads like `health`,
            // `daemon_info`, `agent_list`, `job_list`, issues, wiki,
            // dispatch, register, plans and every operator effect — is
            // refused for a member assistant. Its surface is its own
            // conversation, its own mail and the jobs bound to it.
            _ => {
                return Err(Error::rejected(format!(
                    "assist agent '{alias}' may not call '{method}' — its surface is \
                     its own conversation and the jobs bound to it; fleet/issue/wiki/\
                     dispatch/operator effects are refused (member boundary, CAD-1380)"
                )));
            }
        }
        // CAD-1380 R1: every admitted member surface re-proves the member's
        // CURRENT platform authority via the live pull (enrolled hosted-board
        // custody). The provenance is the binding's recorded issuing
        // credential, because this connection carries no member envelope.
        let (operation, scope) = match method {
            "agent_show" | "agent_events" => ("assist_state", "assist.read"),
            "thread_read"
            | "message_read"
            | "message_report"
            | "message_list"
            | "assistant_memory_search"
            | "assistant_memory_read"
            | "assistant_skill_show" => ("assist_history", "assist.read"),
            "job_show" | "task_show" => ("job_evidence", "assist.jobs"),
            "job_events" => ("job_events", "assist.jobs"),
            _ => ("assist_send", "assist.write"),
        };
        let member = MemberCaller {
            org: binding.org.clone(),
            sub: binding.sub.clone(),
            assistant_id: binding.assistant_id.clone(),
            alias: binding.alias.clone(),
            conversation_id: binding.conversation_id.clone(),
            state: binding.state.clone(),
            credential_id: String::new(),
        };
        self.member_authority_live(
            "",
            &member,
            MemberReprove {
                operation,
                scope,
                job_id: None,
                op_credential_id: None,
            },
            method,
        )?;
        Ok(())
    }

    /// CAD-1380 target-side guard for the reachable member-owned READS. A
    /// member-private target (an assistant alias, its thread/events, or a job
    /// or task bound to a member) is refused for every caller except the
    /// operator and the bound owner. Jobs and tasks additionally admit their
    /// canonical PM and assigned task author through existing explicit
    /// assignment. Ordinary nonmember targets are untouched.
    fn member_target_read_guard(&self, method: &str, params: &Value, peer_pid: u32) -> Result<()> {
        let (alias_arg, job_arg, task_arg) = match method {
            "thread_read" | "agent_show" | "agent_events" | "agent_wait" => {
                (params.get("alias").and_then(Value::as_str), None, None)
            }
            "message_list" => (params.get("to").and_then(Value::as_str), None, None),
            "job_show" | "job_events" => (None, params.get("job").and_then(Value::as_str), None),
            "task_show" => (None, None, params.get("task").and_then(Value::as_str)),
            _ => return Ok(()),
        };
        // Resolve the CANONICAL target before any ownership decision, so an
        // alias prefix, conversation or task form cannot dodge the check.
        if let Some(raw) = alias_arg {
            let Ok(canonical) = self.resolve_alias(raw) else {
                return Ok(());
            };
            let Some(binding) = self.store.assistant_for_alias(&canonical)? else {
                return Ok(());
            };
            return self.member_owner_or_operator(peer_pid, Some(&binding), &binding.org, None);
        }
        // A job or task read names its job through the real store. An
        // unknown id is not member-private (the handler errors for it); any
        // real store error propagates (fail closed), never a silent Ok.
        let (job, task) = match (job_arg, task_arg) {
            (Some(job), _) => (job.to_string(), None),
            (None, Some(task)) => match self.store.task(task) {
                Ok(t) => (t.job_id, Some(task.to_string())),
                Err(crate::Error::Rejected(_)) => return Ok(()),
                Err(e) => return Err(e),
            },
            (None, None) => return Ok(()),
        };
        if !self.store.assist_job_has_request(&job)? {
            return Ok(());
        }
        // Queue-only, incomplete or ambiguous provenance is still private,
        // but it has no owner we can safely authorize. The operator retains
        // recovery access; no agent may treat it as an ordinary project job.
        let Some((owner_org, owner_sub)) = self.store.assist_job_owner(&job)? else {
            return match self.connection_caller(peer_pid)? {
                caller_rule::Who::Operator => Ok(()),
                _ => match task.as_deref() {
                    Some(task) => Err(Error::rejected(format!("No such task '{task}'"))),
                    None => Err(Error::rejected(format!("No such job '{job}'"))),
                },
            };
        };
        let binding = self.store.assistant_binding(&owner_org, &owner_sub)?;
        self.member_owner_or_operator(
            peer_pid,
            binding.as_ref(),
            &owner_org,
            Some((&job, task.as_deref())),
        )
    }

    /// The shared decision for a member-owned target: the operator and the
    /// bound assistant that owns it pass; an explicitly assigned job PM or
    /// task author passes for a job (never for member-private chat); anyone
    /// else (ordinary worker, unproven) is refused.
    /// `binding` is the owner's live binding, or `None` when the ledger row
    /// names an owner with no binding (never dropped to ordinary rules).
    /// `job` is `Some((job_id, requested_task))` for a job or task read.
    fn member_owner_or_operator(
        &self,
        peer_pid: u32,
        binding: Option<&crate::store::AssistantBinding>,
        org: &str,
        job: Option<(&str, Option<&str>)>,
    ) -> Result<()> {
        let refuse = || match job {
            Some((_, Some(task))) => Err(Error::rejected(format!("No such task '{task}'"))),
            Some((id, None)) => Err(Error::rejected(format!("No such job '{id}'"))),
            None => Err(Error::rejected("Unknown managed agent")),
        };
        match self.connection_caller(peer_pid)? {
            caller_rule::Who::Operator => Ok(()),
            caller_rule::Who::Agent(caller) => {
                if binding.is_some_and(|b| caller == b.alias) {
                    return Ok(());
                }
                if let Some((job, task)) = job {
                    if self.caller_holds_job_authority(&caller, job, task)? {
                        return Ok(());
                    }
                    // A subscribing member's bound assistant may read a shared
                    // job's record and events. The caller must be its own active
                    // binding in the same org with a live subscriber row for this
                    // job, and the owner must still share it. Never private chat.
                    if self.caller_is_active_subscriber(&caller, job, org)? {
                        return Ok(());
                    }
                }
                refuse()
            }
            caller_rule::Who::Unproven(_) => refuse(),
        }
    }

    /// Is the caller an ACTIVE bound assistant in `org` whose principal is a
    /// live subscriber of `job`, while the owner still shares the job?
    fn caller_is_active_subscriber(&self, caller: &str, job: &str, org: &str) -> Result<bool> {
        let Some(me) = self.store.assistant_for_alias(caller)? else {
            return Ok(false);
        };
        Ok(me.is_active()
            && me.org == org
            && self.store.job_is_subscriber(job, org, &me.sub)?
            && self.store.assist_job_is_shared(job, org)?)
    }

    /// CAD-1380 list filter for `agent_list`. Returns `true` when the row must
    /// be withheld from this caller because it is a member-private assistant
    /// row the caller is not the owner of. The operator sees every row, a bound
    /// assistant sees its own row, and nonmember rows are never withheld.
    pub(in crate::daemon) fn member_agent_row_withheld(
        &self,
        alias: &str,
        peer_pid: u32,
    ) -> Result<bool> {
        let Some(binding) = self.store.assistant_for_alias(alias)? else {
            return Ok(false);
        };
        Ok(match self.connection_caller(peer_pid)? {
            caller_rule::Who::Operator => false,
            caller_rule::Who::Agent(caller) => caller != binding.alias,
            caller_rule::Who::Unproven(_) => true,
        })
    }

    /// A board relay is not the member-private owner merely because its
    /// connection is operator-proven. A CLI envelope carries the verified
    /// workspace and subject; a plain read_as claim can name only an agent's
    /// own alias, never a human member's private assistant.
    pub(in crate::daemon) fn member_agent_row_withheld_for_relay(
        &self,
        alias: &str,
        params: &Value,
        principal: Option<&super::super::cli_rpc::CliPrincipal>,
        public: Option<&super::super::identity::PublicReadPrincipal>,
        peer_pid: u32,
    ) -> Result<bool> {
        if principal.is_none() && public.is_none() && params.get("read_as").is_none() {
            return self.member_agent_row_withheld(alias, peer_pid);
        }
        let Some(binding) = self.store.assistant_for_alias(alias)? else {
            return Ok(false);
        };
        if let Some(reader) = public {
            return Ok(!reader.operator
                && (!binding.is_active()
                    || reader.company != binding.org
                    || reader.subject != binding.sub));
        }
        if let Some(principal) = principal {
            let actor = &principal.actor;
            return Ok(actor.actor != "operator"
                && (actor.principal_kind != "user"
                    || !binding.is_active()
                    || principal.config.company != binding.org
                    || actor.sub != binding.sub));
        }
        if let Some(claim) = params.get("read_as").and_then(Value::as_str) {
            return Ok(claim != "operator"
                && claim.strip_prefix("agents/") != Some(binding.alias.as_str()));
        }
        Ok(true)
    }

    /// Resolve private job exclusions from verified reader identity, never
    /// from a member string asserted by an operator-connected relay.
    pub(in crate::daemon) fn private_job_denials_for_read(
        &self,
        params: &Value,
        cli: Option<&super::super::cli_rpc::CliPrincipal>,
        public: Option<&super::super::identity::PublicReadPrincipal>,
        peer_pid: u32,
    ) -> Result<store::PrivateJobDenials> {
        let (mut denied, exclude_cloud) = if let Some(reader) = public {
            if reader.operator {
                (Default::default(), false)
            } else {
                (
                    self.store
                        .private_job_denials(store::PrivateJobReader::User {
                            org: &reader.company,
                            sub: &reader.subject,
                        })?,
                    true,
                )
            }
        } else if let Some(reader) = cli {
            if reader.actor.actor == "operator" {
                (Default::default(), false)
            } else {
                let principal = if reader.actor.principal_kind == "user" {
                    store::PrivateJobReader::User {
                        org: &reader.config.company,
                        sub: &reader.actor.sub,
                    }
                } else {
                    store::PrivateJobReader::Unproven
                };
                (self.store.private_job_denials(principal)?, true)
            }
        } else if params.get("read_as").is_some() {
            (
                self.store
                    .private_job_denials(store::PrivateJobReader::Unproven)?,
                true,
            )
        } else {
            match self.connection_caller(peer_pid)? {
                caller_rule::Who::Operator => (Default::default(), false),
                caller_rule::Who::Agent(alias) => (
                    self.store
                        .private_job_denials(store::PrivateJobReader::Agent(&alias))?,
                    false,
                ),
                caller_rule::Who::Unproven(_) => (
                    self.store
                        .private_job_denials(store::PrivateJobReader::Unproven)?,
                    true,
                ),
            }
        };
        denied.exclude_cloud = exclude_cloud;
        Ok(denied)
    }

    /// Job-level authority: the canonical job PM (the whole job context), or
    /// the assignee of the single task the caller asked for. Another task's
    /// assignee, and any generic worker, gets nothing here.
    fn caller_holds_job_authority(
        &self,
        caller: &str,
        job: &str,
        requested_task: Option<&str>,
    ) -> Result<bool> {
        if self.store.job(job)?.pm_alias == caller {
            return Ok(true);
        }
        match requested_task {
            Some(task) => Ok(self.store.task(task)?.assignee.as_deref() == Some(caller)),
            None => Ok(false),
        }
    }

    /// Re-verify the member's signed envelope at the daemon. The config is
    /// the daemon's own `board-identity.json` (issuer/audience/company the
    /// operator configured), never a request field. Returns the verified
    /// actor's `(org, sub, assistant_id, scopes)` — the scopes come from
    /// the verified claims and feed the daemon-side per-verb scope check.
    pub(super) fn member_envelope_actor(
        &self,
        envelope: &str,
        verb: &str,
    ) -> Result<(String, String, String, Vec<String>, String)> {
        let config = board_identity::read_config(&self.state_dir).map_err(|_| {
            Error::rejected(format!(
                "{verb} refused: no board identity is configured to verify member authority"
            ))
        })?;
        let kid = crate::assistant_actor::peek_kid(envelope).ok_or_else(|| {
            Error::rejected(format!(
                "{verb} refused: member envelope header is not the shape"
            ))
        })?;
        let now = crate::issue::time::now_epoch();
        let key = {
            let mut cache = MEMBER_JWKS.lock().unwrap_or_else(|e| e.into_inner());
            cache.key(&config.issuer, &kid, now).map_err(|e| {
                Error::rejected(format!(
                    "{verb} refused: member envelope key check failed: {e}"
                ))
            })?
        };
        let actor = crate::assistant_actor::verify(envelope, &config, &key, now).map_err(|r| {
            Error::rejected(format!("{verb} refused: member envelope: {}", r.message))
        })?;
        Ok((
            actor.org,
            actor.sub,
            actor.assistant,
            actor.scopes,
            actor.credential_id,
        ))
    }

    /// LIVE-PULL authority revalidation (kickoff §4 — the contract
    /// requirement that a ≤300 s JWT, a provisioning-time check, or a
    /// locally-cached/stored binding is NOT revocation proof). At every
    /// protected member read/effect/resume the daemon re-asks the
    /// platform whether the member is STILL live, over the board's pinned
    /// `POST {issuer}/__platform/assistant/revalidate` (the configured
    /// issuer origin, not a host-derived destination), presenting
    /// the member's signed envelope as the bearer (the member re-proves
    /// their own `(org, sub, assistant)` — no service credential, no
    /// repurposed `results.submit` enrollment, no user impersonation) and
    /// the `{organization_id, sub, assistant_id}` triple. The platform
    /// re-reads `workspace_members` + `personalAssistants` live and
    /// answers `{allow: bool}`.
    ///
    /// FAIL CLOSED: an unreachable board, a non-200, a malformed body, or
    /// `allow:false` all refuse — a removed member's envelope still
    /// verifies (the signature is valid) but `revalidate` answers
    /// `allow:false` because the live membership row is gone.
    ///
    /// `state_dir` is the daemon's own; `board_identity::Config` supplies
    /// the board's public `host` (the audience and the hosted-board
    /// custody account) and the pinned `issuer` (the network
    /// destination). The pull is bounded (small timeout, bounded body,
    /// no redirect follow) and never logs the envelope.
    pub(in crate::daemon) fn member_authority_live(
        &self,
        envelope: &str,
        member: &MemberCaller,
        revalidate: MemberReprove,
        verb: &str,
    ) -> Result<()> {
        let MemberReprove {
            operation,
            scope,
            job_id,
            op_credential_id,
        } = revalidate;
        let org = member.org.as_str();
        let sub = member.sub.as_str();
        let assistant_id = member.assistant_id.as_str();
        let config = board_identity::read_config(&self.state_dir).map_err(|_| {
            Error::rejected(format!(
                "{verb} refused: no board identity configured for member authority revalidation"
            ))
        })?;
        // The wire goes to the CONFIGURED pinned issuer origin — the
        // platform that minted the session, not a destination derived
        // from the public audience host (which may not serve the
        // `__platform/*` worker directly). `config.host` remains the
        // audience/custody key only; the network destination is
        // `config.issuer`, pinned by the same `board-identity.json`
        // trust root the signature check reads. The exact contract path
        // is appended unchanged.
        let host = config.host.trim_end_matches('/');
        let issuer = config.issuer.trim_end_matches('/');
        let url = format!("{issuer}/__platform/assistant/revalidate");
        let agent = crate::issuer_transport::agent(
            ureq::Agent::config_builder()
                .timeout_global(Some(std::time::Duration::from_secs(8)))
                .http_status_as_error(false)
                .max_redirects(0),
        );
        // The daemon binds the operation + its required scope to the
        // protected verb itself — never caller-supplied — so the platform
        // re-derives `allow` from the member's CURRENT role, the live
        // issuing-credential state and grant ceiling, and the active
        // assistant binding. `resource` is server-bound to the member's
        // own assistant (`kind:"assistant"`).
        let mut resource = serde_json::Map::new();
        resource.insert("kind".to_string(), json!("assistant"));
        // Job-bound verbs propagate the actual job id so the platform
        // re-checks the resource the effect names, not a generic
        // assistant resource. `None` for the others.
        if let Some(job_id) = job_id {
            resource.insert("job_id".to_string(), json!(job_id));
        }
        // `job_dispatch` carries the queued request's own
        // `assist_requests.credential_id` — the platform re-proves
        // THIS recorded credential live, never the binding's latest pin,
        // so a stale queued effect denied after revocation does NOT
        // ride a renewal reconcile. `None` for every other op.
        if let Some(credential_id) = op_credential_id {
            resource.insert("credential_id".to_string(), json!(credential_id));
        }
        let body = serde_json::json!({
            "version": "hosted-cadence-assistant.v1",
            "organization_id": org,
            "sub": sub,
            "assistant_id": assistant_id,
            "operation": operation,
            "scope": scope,
            "resource": resource,
        });
        // Bearer: prefer the daemon's own enrolled `hosted-board` service
        // credential (least-authority `assist.revalidate` deferred-commit
        // authority, operator-enrolled via `platform_enroll`); fall back to
        // the member's signed envelope for member-initiated re-proving.
        // FAIL-CLOSED on custody: when a `hosted-board` record EXISTS but
        // its custody bytes cannot be loaded/validated, the request
        // refuses — a configured-but-unloadable service binding must never
        // silently degrade to the member path (no custody-corruption
        // fallback). Only a genuinely ABSENT record uses the member
        // envelope path.
        let bearer: String;
        match self.store.platform_credential("hosted-board", host) {
            Err(e) => {
                return Err(Error::rejected(format!(
                    "{verb} refused: the hosted-board service credential record \
                     could not be read: {e}"
                )));
            }
            Ok(Some(record)) => {
                let key = crate::platform::custody::Key {
                    platform: "hosted-board",
                    account: host,
                };
                let token = self
                    .platform_custody
                    .load(&record.custody, &key)
                    .ok()
                    .and_then(|bytes| String::from_utf8(bytes).ok())
                    .map(|t| t.trim().to_string())
                    .filter(|t| !t.is_empty());
                match token {
                    Some(t) => bearer = t,
                    None => {
                        return Err(Error::rejected(format!(
                            "{verb} refused: the configured hosted-board service \
                             credential has no loadable custody material"
                        )));
                    }
                }
            }
            Ok(None) => bearer = format!("wikienv_{envelope}"),
        }
        let mut resp = agent
            .post(&url)
            .header("content-type", "application/json")
            // Bearer selection — the daemon prefers its OWN dedicated
            // `assist.revalidate` board-service credential when the
            // operator has enrolled one into `platform_credentials`
            // custody under `platform="hosted-board"` (the least-authority
            // deferred-commit path — a stored job resuming with no fresh
            // member envelope). Absent that record, the member's signed
            // envelope is the bearer (member-initiated re-proving). Both
            // land `allow` only when the TARGET member's live role +
            // live issuing-credential + active binding all still hold.
            .header("authorization", &format!("Bearer {}", bearer))
            .send_json(body)
            .map_err(|e| {
                Error::rejected(format!(
                    "{verb} refused: member authority revalidation unreachable: {e}"
                ))
            })?;
        if resp.status() != 200 {
            return Err(Error::rejected(format!(
                "{verb} refused: member authority revalidation answered HTTP {}",
                resp.status().as_u16()
            )));
        }
        let mut bytes = Vec::new();
        resp.body_mut()
            .as_reader()
            .take(64 * 1024)
            .read_to_end(&mut bytes)
            .map_err(|e| {
                Error::rejected(format!("{verb} refused: revalidation body unreadable: {e}"))
            })?;
        let value: Value = serde_json::from_slice(&bytes).map_err(|_| {
            Error::rejected(format!(
                "{verb} refused: revalidation body is not the contract shape"
            ))
        })?;
        if value.get("allow").and_then(Value::as_bool) != Some(true) {
            return Err(Error::rejected(format!(
                "{verb} refused: member authority is not live at commit — \
                 the platform revalidation did not allow"
            )));
        }
        Ok(())
    }
}
