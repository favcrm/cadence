use super::super::*;
use super::{bounded_reason, intent_str, MemberCaller, MemberReprove, ASSIST_NOTICE_BATCH};

impl Shared {
    /// The member caller: a signed `member_envelope` re-verified at the
    /// daemon — the kickoff's "daemon-verifiable authority" rule. The
    /// member proof is the JWS itself, not a relayed field: the daemon
    /// re-checks the signature and every `iss`/`aud`/`org`/`actor`/
    /// `assistant`/`kind`/`scope` pin itself, so a forged or widened field
    /// can never mint or widen a member identity.
    ///
    /// Admission requires (a) a proven operator/board connection — the
    /// only channel allowed to carry a relayed member envelope — and (b) a
    /// member envelope that re-verifies cryptographically and re-binds to
    /// an `active` stored `assistants` row. The relayed envelope is the
    /// proof; the connection proves only that a trusted relay carried it.
    /// The bound alias is the STORED `assistants.alias` — mint-derived
    /// and member-bound, never a request field.
    ///
    /// Ensure the member's assistant exists as a REAL registered agent
    /// plus a bound private conversation. Idempotent: an existing active
    /// agent + thread is reused; a first provision registers a confined,
    /// read-only pi worker under `assist-<sub>` (a worker profile, never
    /// master, never operator authority) and binds its private home
    /// thread as the member's conversation. The daemon owns every field —
    /// nothing here reads a caller-supplied alias, install or authority.
    ///
    /// The registration records `params.confine=true` + `params.assist` so
    /// the launcher encloses it under the worker confinement policy and
    /// downstream surfaces can tell it is a member assistant, not an
    /// ordinary worker — the assistant never inherits the Master's global
    /// tool allowlist (that is profile-keyed on the master alias).
    /// The principal's dedicated confined cwd: `state_dir/assistants/<digest>`.
    /// The digest covers the canonical `(org, sub)` pair, length-prefixed so
    /// `("a|b", "c")` and `("a", "b|c")` can never encode alike. Distinct
    /// principals therefore never share one confined read/write directory.
    pub(in crate::daemon) fn assistant_principal_cwd(
        &self,
        org: &str,
        sub: &str,
    ) -> std::path::PathBuf {
        let canonical = format!("{}:{org}|{}:{sub}", org.len(), sub.len());
        self.state_dir
            .join("assistants")
            .join(crate::operator_auth::digest(&canonical))
    }

    /// CAD-1380 private-cwd invariant, shared by every path that can grant a
    /// bound runtime filesystem authority (provision, resume, open, admission).
    /// A registered runtime for an ACTIVE binding must sit exactly at its
    /// principal's dedicated root. Unsafe, missing or erroring rows refuse;
    /// nothing repoints, migrates or widens the grant. Ordinary aliases with no
    /// binding are untouched (the caller never invokes this for them).
    pub(in crate::daemon) fn assistant_runtime_cwd_guard(
        &self,
        binding: &crate::store::AssistantBinding,
    ) -> Result<()> {
        let live = self.store.agent_opt(&binding.alias)?;
        self.assistant_cwd_matches(binding, live.as_ref())
    }

    /// Start/resume gate for a bound alias: an ACTIVE bound binding must pass
    /// the cwd invariant before any state, enable or spawn write. Ordinary
    /// aliases (no binding) are untouched.
    pub(in crate::daemon) fn assistant_start_guard(&self, alias: &str) -> Result<()> {
        match self.store.assistant_for_alias(alias)? {
            Some(binding) => self.assistant_runtime_cwd_guard(&binding),
            None => Ok(()),
        }
    }

    /// The same invariant against one runtime snapshot (the row the actor is
    /// about to open). `None` means the bound runtime is missing: refuse.
    pub(in crate::daemon) fn assistant_cwd_matches(
        &self,
        binding: &crate::store::AssistantBinding,
        runtime: Option<&crate::store::Agent>,
    ) -> Result<()> {
        // An inactive or revoked binding never receives a filesystem grant.
        if !binding.is_active() {
            return Err(Error::rejected(format!(
                "member assist refused: runtime '{}' has an {} binding (CAD-1380)",
                binding.alias, binding.state
            )));
        }
        let expected = self.assistant_principal_cwd(&binding.org, &binding.sub);
        let Some(runtime) = runtime else {
            return Err(Error::rejected(format!(
                "member assist refused: bound runtime '{}' is not registered (CAD-1380)",
                binding.alias
            )));
        };
        if expected.to_str().is_none() || runtime.cwd != expected.to_string_lossy() {
            return Err(Error::rejected(format!(
                "member assist refused: registered runtime '{}' is not in its \
                 principal's dedicated cwd; repair it explicitly (CAD-1380)",
                binding.alias
            )));
        }
        Ok(())
    }

    fn ensure_assistant_runtime(
        &self,
        binding: &crate::store::AssistantBinding,
    ) -> Result<crate::store::AssistantBinding> {
        // Register the assistant agent lazily. Its cwd is a DEDICATED
        // principal-owned subdirectory, `state_dir/assistants/<digest>`, where
        // the digest is a collision-resistant hash of the canonical (org, sub)
        // pair. The hash keeps raw subjects out of the path, is stable across
        // credential rotation, and never truncates or lossily maps characters.
        let principal_cwd = self.assistant_principal_cwd(&binding.org, &binding.sub);
        let bootstrap_kind = if self
            .member_company_context()
            .ok()
            .is_some_and(|c| c.company_summary.is_some())
        {
            super::super::bootstrap_files::BootstrapKind::Member
        } else {
            super::super::bootstrap_files::BootstrapKind::Owner
        };
        if self.store.agent_opt(&binding.alias)?.is_some() {
            self.assistant_runtime_cwd_guard(binding)?;
            // CAD-1420: seed missing files; BOOTSTRAP only while pending.
            super::super::bootstrap_files::seed_for(
                &principal_cwd,
                binding.bootstrap_state == "pending",
                Some(bootstrap_kind),
            )?;
        } else {
            // The registered alias is the STORED binding alias — derived
            // at mint from the member, never a caller field. The agent-
            // class gate (`member_assist_policy`) keys on that alias
            // family, so a registered member assistant is always caught
            // by the member boundary.
            let cwd = principal_cwd;
            std::fs::create_dir_all(&cwd).map_err(|e| {
                Error::rejected(format!(
                    "member assist refused: the assistant's principal cwd cannot be created: {e}"
                ))
            })?;
            super::super::bootstrap_files::seed_for(
                &cwd,
                binding.bootstrap_state == "pending",
                Some(bootstrap_kind),
            )?;
            let params = json!({"confine": true, "assist": binding.sub});
            self.store.register_agent(&crate::store::NewAgent {
                alias: &binding.alias,
                provider: "pi",
                endpoint_kind: "managed",
                role: "worker",
                cwd: cwd.to_str().unwrap_or_default(),
                sandbox: "read-only",
                instructions: Some(
                    "You are a member's personal assistant bound to ONE principal. Read, \
                     research and explain THAT member's authorized work; propose jobs for \
                     the operator/PM to approve. You cannot approve, dispatch, merge, or \
                     touch any other member's state, credentials or files.",
                ),
                params: Some(&params.to_string()),
                team_role: None,
                model_policy: None,
            })?;
        }
        // REQ-011: pin the initial avatar look once, from the IMMUTABLE
        // registered alias (never the display name), so a later catalogue
        // addition cannot reroll it. An existing pin is preserved untouched.
        let pinned = self
            .store
            .agent_opt(&binding.alias)?
            .and_then(|agent| agent.params)
            .and_then(|params| {
                params
                    .get("look")
                    .and_then(Value::as_str)
                    .map(str::to_string)
            });
        if pinned.is_none() {
            let look = crate::agent_roles::look_for_alias(&binding.alias);
            self.store
                .set_params(&binding.alias, &json!({ "look": look }))?;
        }
        // Bind the private conversation: the alias's home thread is the
        // member's own principal-private conversation. Never a shared app
        // installation or a cloned `install_id` — that would leak other
        // principals' context.
        if binding.conversation_id.is_none() {
            let thread = self.store.ensure_thread(&binding.alias)?;
            self.store
                .assistant_set_conversation(&binding.org, &binding.sub, &thread.id)?;
            return self
                .store
                .assistant_binding(&binding.org, &binding.sub)?
                .ok_or_else(|| Error::rejected("assistant binding vanished after provisioning"));
        }
        Ok(binding.clone())
    }

    /// CAD-1380 R1: re-prove a queued or admitted turn against the member
    /// authority it runs under. The immutable binding for `message.alias` is
    /// read for EVERY message, so a revoked bound assistant cannot execute any
    /// source (notifications included).
    /// - No binding and no stamp: a genuine nonmember alias, ordinary behavior.
    /// - No binding but a stamp: fail closed.
    /// - Binding not active: refuse.
    /// - Stamped member send: the stamp must match the binding tuple, then the
    ///   ORIGINAL recorded credential is re-proven for `assist_send`.
    /// - Bound, unstamped, `member-` source: fail closed (no member provenance).
    /// - Bound, unstamped, other source: the current binding is re-proven for
    ///   `assist_state` under the enrolled service. No latest CID is borrowed.
    pub(in crate::daemon) fn member_message_reprove(&self, message: &store::Message) -> Result<()> {
        let stamp = self.store.message_member_authority(&message.id)?;
        let binding = self.store.assistant_for_alias(&message.alias)?;
        // CAD-1380 R4: a queued assist-job notice re-proves the subscriber's
        // live jobs scope for the job its task names. Its original member
        // credential is never reused. The private-cwd invariant runs first, on
        // the bound runtime that would receive the notice.
        if message.source == "assist_job_event" {
            if let Some(b) = binding.as_ref() {
                self.assistant_runtime_cwd_guard(b)?;
            }
            return self.assist_notice_reprove(message);
        }
        let Some(binding) = binding else {
            if stamp.is_some() || message.source.starts_with("member-") {
                return Err(Error::rejected(format!(
                    "member message '{}' refused: its assistant binding is absent or its \
                     member provenance is unverified",
                    message.id
                )));
            }
            return Ok(());
        };
        if !binding.is_active() {
            return Err(Error::rejected(format!(
                "message '{}' refused: the assistant binding is {}",
                message.id, binding.state
            )));
        }
        self.assistant_runtime_cwd_guard(&binding)?;
        let member_lineage = message.source.starts_with("member-");
        match stamp {
            Some(auth) => {
                if binding.org != auth.org
                    || binding.sub != auth.sub
                    || binding.assistant_id != auth.assistant_id
                {
                    return Err(Error::rejected(format!(
                        "member message '{}' refused: its recorded provenance does not match the binding",
                        message.id
                    )));
                }
                let member = MemberCaller {
                    org: auth.org,
                    sub: auth.sub,
                    assistant_id: auth.assistant_id,
                    alias: binding.alias.clone(),
                    conversation_id: None,
                    state: binding.state.clone(),
                    credential_id: auth.credential_id.clone(),
                };
                self.member_authority_live(
                    "",
                    &member,
                    MemberReprove {
                        operation: "assist_send",
                        scope: "assist.write",
                        job_id: None,
                        op_credential_id: Some(&auth.credential_id),
                    },
                    "member message",
                )
            }
            None if member_lineage => Err(Error::rejected(format!(
                "member message '{}' has no verified member provenance — it cannot run as \
                 ordinary work",
                message.id
            ))),
            None => {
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
                        operation: "assist_state",
                        scope: "assist.read",
                        job_id: None,
                        op_credential_id: None,
                    },
                    "member message",
                )
            }
        }
    }

    /// CAD-1380 R4: drain pending assist-job intents (oldest first, bounded).
    /// Runs from the watch loop OUTSIDE any store transaction or connection
    /// lock. Returns the count of notices newly queued. With the rollout flag
    /// off it returns `Ok(0)` before any read, write, HTTP call or notice, so
    /// pending intents are retained. A terminal outcome is recorded once with
    /// `finish_assist_job_notification`; a store failure returns an error and
    /// the intent stays pending (never silently claimed).
    pub(in crate::daemon) fn route_assist_job_notifications(self: &Arc<Self>) -> Result<usize> {
        let pending = self
            .store
            .pending_assist_job_notifications(ASSIST_NOTICE_BATCH)?;
        let mut queued = 0;
        for (seq, payload) in pending {
            match self.route_assist_intent(seq, &payload) {
                Ok(Some(alias)) => {
                    queued += 1;
                    self.notify_agent(&alias);
                }
                Ok(None) => {}
                Err(error) => {
                    // An expected refusal (`Rejected`: confinement, transport
                    // denial, a changed tuple) is terminal and truthful. Any
                    // other error is a store/internal failure: it propagates
                    // and the intent stays pending, never silently claimed.
                    let Error::Rejected(reason) = &error else {
                        return Err(error);
                    };
                    let reason = bounded_reason(reason);
                    self.store
                        .finish_assist_job_notification(seq, "unresolved")?;
                    eprintln!("assist notice {seq} unresolved: {reason}");
                }
            }
        }
        Ok(queued)
    }

    /// One intent: resolve the canonical job and its owner ledger, then route
    /// by target. Returns the terminal outcome and the alias to wake after
    /// commit. Every missing or mismatched field refuses; nothing is inferred.
    fn route_assist_intent(self: &Arc<Self>, seq: i64, p: &Value) -> Result<Option<String>> {
        let refuse = |store: &Store| store.finish_assist_job_notification(seq, "refused");
        let (Some(target), Some(job), Some(task_id), Some(key), Some(state)) = (
            intent_str(p, "target"),
            intent_str(p, "job"),
            intent_str(p, "task"),
            intent_str(p, "key"),
            intent_str(p, "state"),
        ) else {
            refuse(&self.store)?;
            return Ok(None);
        };
        let Some(revision) = p.get("revision").and_then(Value::as_i64) else {
            refuse(&self.store)?;
            return Ok(None);
        };
        let note = intent_str(p, "note").unwrap_or_default();
        let body =
            format!("Cadence job {job}: task {task_id} r{revision} is now {state}. Next: {note}");
        // A domain-separated 64-hex digest keeps the message id within the
        // 64-char id limit and stays deterministic per intent key.
        let id = crate::operator_auth::digest(&format!("assist-notice:{key}"));
        let task = match self.store.task(&task_id) {
            Ok(t) if t.job_id == job => t,
            _ => {
                self.store
                    .finish_assist_job_notification(seq, "unresolved")?;
                return Ok(None);
            }
        };
        let Some(owner) = self.store.assist_request_for_job(&job)? else {
            refuse(&self.store)?;
            return Ok(None);
        };
        match target.as_str() {
            "master" => {
                if intent_str(p, "alias").as_deref() != Some(crate::master::ALIAS) {
                    refuse(&self.store)?;
                    return Ok(None);
                }
                if self.store.agent_opt(crate::master::ALIAS)?.is_none() {
                    self.store
                        .finish_assist_job_notification(seq, "unresolved")?;
                    return Ok(None);
                }
                // Master uses the normal Home report path (`send_as`), which
                // already applies the confined-Devin refusal for non-master.
                self.send_as(
                    &json!({"alias": crate::master::ALIAS, "text": body, "message": id, "source": "report"}),
                    &|_| Ok(store::Sender::Unattributed),
                )?;
                self.store
                    .finish_assist_job_notification(seq, "delivered")?;
                Ok(None)
            }
            "author" => {
                let Some(alias) = intent_str(p, "alias") else {
                    refuse(&self.store)?;
                    return Ok(None);
                };
                if state != "revising" || task.assignee.as_deref() != Some(alias.as_str()) {
                    self.store
                        .finish_assist_job_notification(seq, "unresolved")?;
                    return Ok(None);
                }
                let Some(agent) = self.store.agent_opt(&alias)? else {
                    self.store
                        .finish_assist_job_notification(seq, "unresolved")?;
                    return Ok(None);
                };
                let Some(kickoff) = self.store.task_kickoff_created(&task_id, &alias)? else {
                    self.store
                        .finish_assist_job_notification(seq, "unresolved")?;
                    return Ok(None);
                };
                if agent.created > kickoff {
                    self.store
                        .finish_assist_job_notification(seq, "unresolved")?;
                    return Ok(None);
                }
                crate::adapter::pi::refuse_confined_devin_agent(&agent)?;
                // The author is an assigned worker, not a subscriber: after
                // the checks above its notice is queued directly, and the
                // intent is finished as delivered in the same guarded step.
                let (duplicate, _) = self.store.enqueue_task(
                    &alias,
                    &body,
                    None,
                    &id,
                    "job_event",
                    Some(&task_id),
                )?;
                self.store
                    .finish_assist_job_notification(seq, "delivered")?;
                Ok((!duplicate).then_some(alias))
            }
            "subscriber" => {
                let (Some(org), Some(sub), Some(assistant_id)) = (
                    intent_str(p, "org"),
                    intent_str(p, "sub"),
                    intent_str(p, "assistant_id"),
                ) else {
                    refuse(&self.store)?;
                    return Ok(None);
                };
                if owner.org != org {
                    refuse(&self.store)?;
                    return Ok(None);
                }
                let Some(binding) = self.store.assistant_by_id(&org, &assistant_id)? else {
                    refuse(&self.store)?;
                    return Ok(None);
                };
                if !binding.is_active() || binding.sub != sub {
                    refuse(&self.store)?;
                    return Ok(None);
                }
                // Live jobs-scope proof, outside any store transaction. The
                // member's original credential is never borrowed.
                let member = MemberCaller {
                    org: org.clone(),
                    sub: sub.clone(),
                    assistant_id: binding.assistant_id.clone(),
                    alias: binding.alias.clone(),
                    conversation_id: binding.conversation_id.clone(),
                    state: binding.state.clone(),
                    credential_id: String::new(),
                };
                let proof = self.member_authority_live(
                    "",
                    &member,
                    MemberReprove {
                        operation: "job_events",
                        scope: "assist.jobs",
                        job_id: Some(&job),
                        op_credential_id: None,
                    },
                    "assist notice",
                );
                if proof.is_err() {
                    refuse(&self.store)?;
                    return Ok(None);
                }
                crate::adapter::pi::refuse_confined_devin_agent(
                    &self.agent_for_binding(&binding)?,
                )?;
                self.store.commit_assist_intent(
                    seq,
                    &self.intent_recipient(&job, &binding.alias, p)?,
                    &body,
                    &id,
                    "assist_job_event",
                    &task_id,
                )
            }
            _ => {
                refuse(&self.store)?;
                Ok(None)
            }
        }
    }

    /// The immutable recipient tuple of an intent, as the final commit checks it.
    fn intent_recipient(
        &self,
        job: &str,
        alias: &str,
        p: &Value,
    ) -> Result<store::AssistRecipient> {
        let (Some(org), Some(sub), Some(assistant_id)) = (
            intent_str(p, "org"),
            intent_str(p, "sub"),
            intent_str(p, "assistant_id"),
        ) else {
            return Err(Error::rejected("assist intent has no recipient tuple"));
        };
        Ok(store::AssistRecipient {
            alias: alias.to_string(),
            job: job.to_string(),
            org,
            sub,
            assistant_id,
        })
    }

    /// The agent row of an active binding, for the confinement refusal.
    fn agent_for_binding(&self, binding: &store::AssistantBinding) -> Result<store::Agent> {
        self.store
            .agent_opt(&binding.alias)?
            .ok_or_else(|| Error::rejected("assist notice: assistant alias is not registered"))
    }

    fn assist_notice_reprove(&self, message: &store::Message) -> Result<()> {
        let refused =
            |why: &str| Error::rejected(format!("assist notice '{}' refused: {why}", message.id));
        let task_id = message
            .task_id
            .as_deref()
            .ok_or_else(|| refused("no task"))?;
        let job = self
            .store
            .task(task_id)
            .map_err(|_| refused("task unknown"))?
            .job_id;
        let binding = self
            .store
            .assistant_for_alias(&message.alias)?
            .filter(|b| b.is_active())
            .ok_or_else(|| refused("binding inactive"))?;
        let owner_ok = self
            .store
            .assist_request_for_job(&job)?
            .is_some_and(|o| o.org == binding.org);
        let member_ok = self
            .store
            .job_is_subscriber(&job, &binding.org, &binding.sub)?
            || self
                .store
                .assist_request_owns(&binding.org, &binding.sub, &job)?;
        if !owner_ok || !member_ok {
            return Err(refused("not a subscriber of this job"));
        }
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
                operation: "job_events",
                scope: "assist.jobs",
                job_id: Some(&job),
                op_credential_id: None,
            },
            "member message",
        )
    }

    /// `member_caller` — admission for every `member_*` verb: proven
    /// operator relay, signed member envelope re-verify, per-verb scope
    /// gate, live binding re-bind, and the §4 live-authority pull bound
    /// to `operation` + its required scope.
    /// `operation`/`need` are the server-bound operation + scope the verb
    /// requires — passed to `member_authority_live` so the platform
    /// re-derives `allow` from CURRENT role + live issuing-credential
    /// state + grant ceiling + active binding, not just membership.
    pub(in crate::daemon) fn member_caller(
        &self,
        params: &Value,
        peer_pid: u32,
        verb: &str,
        operation: &str,
        need: crate::assistant_actor::AssistScope,
        job_id: Option<&str>,
    ) -> Result<MemberCaller> {
        // The connection itself must be the operator/board relay — the
        // only channel allowed to carry a relayed member envelope. An
        // agent or unproven connection is refused outright, before the
        // envelope is read.
        self.proven_operator(verb, peer_pid)?;
        let envelope = optional_str(params, "member_envelope").ok_or_else(|| {
            Error::rejected(format!(
                "{verb} refused: no member_envelope proof — \
                 a member operation requires a verified assistant envelope"
            ))
        })?;
        let (org, sub, assistant_id, scopes, credential_id) =
            self.member_envelope_actor(envelope, verb)?;
        // Per-verb scope gate BEFORE the live pull — an `assist.read`-
        // only envelope never reaches the commit-path authority check for
        // a write/jobs verb.
        let member_scopes = scopes.clone();
        let want_scope = match need {
            crate::assistant_actor::AssistScope::Read => "assist.read",
            crate::assistant_actor::AssistScope::Write => "assist.write",
            crate::assistant_actor::AssistScope::Jobs => "assist.jobs",
        };
        if !member_scopes.iter().any(|s| s == want_scope) {
            return Err(Error::rejected(format!(
                "{verb} refused: the member envelope's scopes do not cover {want_scope}"
            )));
        }
        let binding = self.store.assistant_binding(&org, &sub)?.ok_or_else(|| {
            Error::rejected(format!(
                "{verb} refused: no assistant binding for this member — \
                 provisioning happens through the platform mint, not a request"
            ))
        })?;
        if binding.assistant_id != assistant_id {
            return Err(Error::rejected(format!(
                "{verb} refused: member envelope names assistant '{assistant_id}', not the \
                 member's bound assistant '{}'",
                binding.assistant_id
            )));
        }
        if binding.org != org {
            return Err(Error::rejected(format!(
                "{verb} refused: member envelope org '{org}' does not match the binding"
            )));
        }
        if !binding.is_active() {
            return Err(Error::rejected(format!(
                "{verb} refused: the member's assistant binding is {} — revoked/\
                 archived membership admits no effect",
                binding.state
            )));
        }
        // §4 live pull: re-prove the member's platform authority at THIS
        // effect/commit, bound to the exact `operation`+`scope` — the
        // stored binding and the ≤300 s envelope are not revocation proof,
        // and the platform re-derives `allow` from CURRENT role + live
        // issuing-credential state + grant ceiling + active binding, not
        // just membership existence.
        let member_call = MemberCaller {
            org,
            sub,
            assistant_id,
            alias: binding.alias.clone(),
            conversation_id: binding.conversation_id.clone(),
            state: binding.state.clone(),
            credential_id,
        };
        // Member-initiated ops re-prove the VERIFIED incoming envelope's
        // credential (`member_call.credential_id`), even when a service bearer
        // is preferred. A binding's latest CID is never borrowed for this call.
        self.member_authority_live(
            envelope,
            &member_call,
            MemberReprove {
                operation,
                scope: want_scope,
                job_id,
                op_credential_id: Some(&member_call.credential_id),
            },
            verb,
        )?;
        // Lazily provision the assistant runtime + private conversation
        // once the member is proven live — a member's first verb brings up
        // their real agent and binds its private thread.
        let binding = self.ensure_assistant_runtime(&binding)?;
        let member_call = MemberCaller {
            conversation_id: binding.conversation_id,
            ..member_call
        };
        Ok(member_call)
    }

    /// The member assistant's daemon-owned alias, derived server-side from
    /// the canonical `(org, sub)` principal — the same length-prefixed digest
    /// `assistant_principal_cwd` uses, so the alias and the confined cwd key
    /// the same unambiguous principal. `assist-` + first 48 hex chars of the
    /// digest is 55 chars, inside the 64-char identifier grammar, and is
    /// deterministic across credential rotation. A request never names it.
    pub(in crate::daemon) fn assistant_principal_alias(&self, org: &str, sub: &str) -> String {
        let canonical = format!("{}:{org}|{}:{sub}", org.len(), sub.len());
        let digest = crate::operator_auth::digest(&canonical);
        format!("assist-{}", &digest[..48])
    }
}
