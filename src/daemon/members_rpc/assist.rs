use super::super::job_events_opaque;
use super::super::scoped_cursor::{CursorBinding, CursorDirection};
use super::super::*;
use super::{reject_unknown_fields, MemberCaller, MemberReprove};
use crate::board_identity;

impl Shared {
    /// CAD-1420: `platform_assistant_provision` — the daemon's dedicated
    /// platform-authority projection. The `/api/assist/<verb>` relay invokes
    /// it BEFORE the ordinary `member_assist_state|history|send` verb so a
    /// genuinely absent local binding can be projected from the platform's
    /// already-verified signed assistant envelope — never from a request
    /// field, a member self-claim or a SQLite seed.
    ///
    /// Closed params: `member_envelope` + `operation` only. `operation` is
    /// allowlisted to the read/write member ops (`assist_state`,
    /// `assist_history`, `assist_send`); every job operation and every other
    /// field is refused — a job's provenance still comes from
    /// `member_job_request` alone. The connection must be the proven
    /// operator/board relay (`proven_operator`), and the envelope is
    /// cryptographically re-verified (`member_envelope_actor`) exactly as
    /// `member_caller` does: issuer, JWKS, audience, company, time, kind,
    /// subject, assistant and scope pins all re-check here.
    ///
    /// An existing stored binding is NOT touched: a matching active tuple
    /// returns `{"provisioned": false}` without any mutation (no freshness,
    /// enrollment or runtime write — the existing member path keeps its
    /// current behavior), and a mismatched tuple or a revoked/archived
    /// binding is refused, never renamed, revived or reset.
    ///
    /// A genuinely ABSENT binding may be projected only when the board's own
    /// enrolled `hosted-board` service credential is present and loadable —
    /// the daemon's least-authority `assist.revalidate` custody — AND the
    /// live `member_authority_live` pull (EMPTY envelope, so the service
    /// bearer is the proof and the member-envelope fallback can never apply)
    /// answers `allow` for the exact operation + scope, re-proving the
    /// member's CURRENT issuing credential (`op_credential_id` = the verified
    /// incoming envelope's credential). Then `store.assistant_bind` writes
    /// the row inside its own transaction, which atomically refuses a
    /// conflicting tuple and a pre-existing `agents.alias` collision.
    /// Nothing here registers an agent, mints a runtime/thread/file, or
    /// starts an endpoint — the lazy `ensure_assistant_runtime` inside the
    /// subsequent member verb still owns that.
    pub(in crate::daemon) fn rpc_platform_assistant_provision(
        &self,
        params: &Value,
        peer_pid: u32,
    ) -> Result<Value> {
        let verb = "platform assistant provision";
        reject_unknown_fields(params, &["member_envelope", "operation"], verb)?;
        // The same trusted channel as every member_* verb — only the
        // board's proven relay may carry a signed member envelope.
        self.proven_operator(verb, peer_pid)?;
        let envelope = optional_str(params, "member_envelope").ok_or_else(|| {
            Error::rejected(format!(
                "{verb} refused: no member_envelope proof — \
                 projection requires a verified assistant envelope"
            ))
        })?;
        let operation = required_str(params, "operation")?;
        let want_scope = match operation {
            "assist_state" | "assist_history" => "assist.read",
            "assist_send" => "assist.write",
            _ => {
                return Err(Error::rejected(format!(
                    "{verb} refused: operation '{operation}' is not provisionable — \
                     only assist_state/assist_history/assist_send project a binding"
                )))
            }
        };
        let (org, sub, assistant_id, scopes, credential_id) =
            self.member_envelope_actor(envelope, verb)?;
        if !scopes.iter().any(|s| s == want_scope) {
            return Err(Error::rejected(format!(
                "{verb} refused: the member envelope's scopes do not cover {want_scope}"
            )));
        }
        // Re-read the stored binding. An existing row is left alone: a
        // matching active tuple is an idempotent no-op (the daemon does not
        // re-enroll, re-stamp or re-fresh what already holds), a mismatched
        // or dead tuple is refused.
        if let Some(existing) = self.store.assistant_binding(&org, &sub)? {
            if existing.assistant_id != assistant_id {
                return Err(Error::rejected(format!(
                    "{verb} refused: member envelope names assistant '{assistant_id}', not \
                     the stored binding's '{}' — a conflicting tuple is never rewritten",
                    existing.assistant_id
                )));
            }
            if existing.org != org {
                return Err(Error::rejected(format!(
                    "{verb} refused: member envelope org '{org}' does not match the binding"
                )));
            }
            if !existing.is_active() {
                return Err(Error::rejected(format!(
                    "{verb} refused: the member's assistant binding is {} — \
                     revoked/archived membership is never revived by a projection",
                    existing.state
                )));
            }
            return Ok(json!({
                "provisioned": false,
                "org": org,
                "sub": sub,
                "assistant_id": assistant_id,
                "alias": existing.alias,
                "note": "an active binding already exists — nothing was projected",
            }));
        }
        // Genuinely absent: project ONLY under the daemon's own enrolled
        // hosted-board service credential. A missing or unloadable record
        // refuses here — the member-envelope bearer fallback of
        // `member_authority_live` must never substitute for a service
        // credential at first projection (no token ingestion, no enrollment
        // shortcut, no borrowed custody).
        let config = board_identity::read_config(&self.state_dir).map_err(|_| {
            Error::rejected(format!(
                "{verb} refused: no board identity is configured for provisioning"
            ))
        })?;
        let host = config.host.trim_end_matches('/').to_string();
        match self.store.platform_credential("hosted-board", &host) {
            Err(e) => {
                return Err(Error::rejected(format!(
                    "{verb} refused: the hosted-board service credential record \
                     could not be read: {e}"
                )));
            }
            Ok(None) => {
                return Err(Error::rejected(format!(
                    "{verb} refused: no enrolled hosted-board service credential for \
                     '{host}' — projection requires the board's own enrolled authority"
                )));
            }
            Ok(Some(record)) => {
                let key = crate::platform::custody::Key {
                    platform: "hosted-board",
                    account: &host,
                };
                let loadable = self
                    .platform_custody
                    .load(&record.custody, &key)
                    .ok()
                    .and_then(|bytes| String::from_utf8(bytes).ok())
                    .map(|t| t.trim().to_string())
                    .filter(|t| !t.is_empty());
                if loadable.is_none() {
                    return Err(Error::rejected(format!(
                        "{verb} refused: the enrolled hosted-board service credential \
                         has no loadable custody material"
                    )));
                }
            }
        }
        // Live pull BEFORE the new binding: the platform re-derives `allow`
        // from the member's CURRENT role, membership, grants and active
        // upstream binding — with the service credential as bearer (empty
        // envelope) and the verified incoming credential as the re-proved
        // provenance. A revoked/stale/dead credential, or a member the
        // platform no longer serves, is refused before any row exists.
        let member = MemberCaller {
            org: org.clone(),
            sub: sub.clone(),
            assistant_id: assistant_id.clone(),
            alias: self.assistant_principal_alias(&org, &sub),
            conversation_id: None,
            state: "active".to_string(),
            credential_id: credential_id.clone(),
        };
        self.member_authority_live(
            "",
            &member,
            MemberReprove {
                operation,
                scope: want_scope,
                job_id: None,
                op_credential_id: Some(&credential_id),
            },
            verb,
        )?;
        // The daemon-minted binding: `assistant_bind`'s own transaction is
        // the CAS — a conflicting tuple or a colliding ordinary agent alias
        // refuses inside it, never silently adopts.
        let binding = self
            .store
            .assistant_bind(&org, &sub, &assistant_id, &member.alias, None)?;
        Ok(json!({
            "provisioned": true,
            "org": org,
            "sub": sub,
            "assistant_id": assistant_id,
            "alias": binding.alias,
        }))
    }

    /// `member_assist_state` — the member's own assistant surface state.
    ///
    /// The identity is a bounded read of the verified binding's private
    /// profile files plus the owning agent's pinned avatar look. A read failure
    /// (symlink, oversize, malformed block) propagates: an unreadable profile
    /// is never presented as an unnamed assistant. The private user address and
    /// preferences stay in USER.md and never enter this payload.
    pub(in crate::daemon) fn rpc_member_assist_state(
        &self,
        params: &Value,
        peer_pid: u32,
    ) -> Result<Value> {
        reject_unknown_fields(params, &["member_envelope"], "member assist state")?;
        let member = self.member_caller(
            params,
            peer_pid,
            "member assist state",
            "assist_state",
            crate::assistant_actor::AssistScope::Read,
            None,
        )?;
        let binding = self
            .store
            .assistant_binding(&member.org, &member.sub)?
            .ok_or_else(|| Error::rejected("assistant binding vanished"))?;
        let root = self.assistant_principal_cwd(&binding.org, &binding.sub);
        let identity = super::super::bootstrap_files::read_identity(&root)?;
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
        let look = crate::agent_roles::effective_look(&binding.alias, pinned.as_deref());
        let mut assistant = binding.to_json();
        assistant["identity"] = json!({
            "name": identity.name,
            "tone": identity.tone,
            "look": look,
            "revision": binding.bootstrap_revision,
        });
        Ok(json!({
            "assistant": assistant,
            "conversation_id": member.conversation_id,
        }))
    }

    /// `member_assist_memory_get` — the signed-in member's own editable
    /// `SOUL.md`, `USER.md`, `MEMORY.md`, topic notes, and history diffs.
    pub(in crate::daemon) fn rpc_member_assist_memory_get(
        &self,
        params: &Value,
        peer_pid: u32,
    ) -> Result<Value> {
        reject_unknown_fields(params, &["member_envelope"], "member assist memory get")?;
        let member = self.member_caller(
            params,
            peer_pid,
            "member assist memory get",
            "assist_state",
            crate::assistant_actor::AssistScope::Read,
            None,
        )?;
        let root = self.assistant_principal_cwd(&member.org, &member.sub);
        super::super::assistant_memory::inspect_member_memory(&root)
    }

    /// `member_assist_memory_edit` — apply a direct member edit to `SOUL.md`,
    /// `USER.md`, `MEMORY.md`, or `memory/<topic>.md` without advancing
    /// `MemberContextTracker.delivered`, so the assistant receives a delta on its next turn.
    pub(in crate::daemon) fn rpc_member_assist_memory_edit(
        &self,
        params: &Value,
        peer_pid: u32,
    ) -> Result<Value> {
        reject_unknown_fields(
            params,
            &["member_envelope", "target", "content", "expected_sha"],
            "member assist memory edit",
        )?;
        let member = self.member_caller(
            params,
            peer_pid,
            "member assist memory edit",
            "assist_send",
            crate::assistant_actor::AssistScope::Write,
            None,
        )?;
        let target = required_str(params, "target")?;
        let content = params
            .get("content")
            .and_then(Value::as_str)
            .ok_or_else(|| Error::rejected("member assist memory edit requires content"))?;
        let expected_sha = optional_str(params, "expected_sha");
        let root = self.assistant_principal_cwd(&member.org, &member.sub);
        let actor = format!("users/{}", member.sub);
        let out = super::super::assistant_memory::edit_member_file(
            &root,
            target,
            content,
            expected_sha,
            &actor,
        )?;
        let _ = self.store.event_public(
            &member.alias,
            "assistant_context_updated",
            json!({
                "op": "member_edit",
                "history_id": out.get("history_id"),
                "target": out.get("target"),
            }),
        );
        Ok(out)
    }

    /// `member_assist_memory_undo` — undo one `.memory-history.jsonl` entry on
    /// behalf of the signed-in member without advancing `MemberContextTracker.delivered`.
    pub(in crate::daemon) fn rpc_member_assist_memory_undo(
        &self,
        params: &Value,
        peer_pid: u32,
    ) -> Result<Value> {
        reject_unknown_fields(
            params,
            &["member_envelope", "history_id"],
            "member assist memory undo",
        )?;
        let member = self.member_caller(
            params,
            peer_pid,
            "member assist memory undo",
            "assist_send",
            crate::assistant_actor::AssistScope::Write,
            None,
        )?;
        let history_id = required_str(params, "history_id")?;
        let root = self.assistant_principal_cwd(&member.org, &member.sub);
        let actor = format!("users/{}", member.sub);
        let out = super::super::assistant_memory::undo(&root, history_id, &actor, "member-ui")?;
        let _ = self.store.event_public(
            &member.alias,
            "assistant_context_updated",
            json!({
                "op": "undo",
                "history_id": out.get("undo_history_id"),
                "target": out.get("target"),
            }),
        );
        Ok(out)
    }

    /// Read only the member's bound assistant conversation. Positions are
    /// opaque and member-bound; operator-only rows are excluded before paging.
    pub(in crate::daemon) fn rpc_member_assist_history(
        &self,
        params: &Value,
        peer_pid: u32,
    ) -> Result<Value> {
        use cadence_core::board_api::{
            MEMBER_ASSIST_HISTORY_CURSOR_FORMAT, MEMBER_ASSIST_HISTORY_SCOPE_ACK,
            READER_SCOPE_FIELD,
        };

        reject_unknown_fields(
            params,
            &[
                "member_envelope",
                "cursor_format",
                "after",
                "before",
                "tail",
                "limit",
            ],
            "member assist history",
        )?;
        let member = self.member_caller(
            params,
            peer_pid,
            "member assist history",
            "assist_history",
            crate::assistant_actor::AssistScope::Read,
            None,
        )?;
        if params.get("cursor_format").and_then(Value::as_str)
            != Some(MEMBER_ASSIST_HISTORY_CURSOR_FORMAT)
        {
            return Err(Error::invalid(
                "member_assist_history_cursor_format",
                "member assist history requires opaque-v1 cursors",
            ));
        }
        let cursor = |field: &str| -> Result<Option<&str>> {
            match params.get(field) {
                None => Ok(None),
                Some(Value::String(token)) => Ok(Some(token)),
                Some(Value::Number(_)) => Err(Error::invalid(
                    "member_assist_history_cursor_numeric",
                    "member assist history requires an opaque cursor",
                )),
                Some(_) => Err(Error::invalid(
                    "member_assist_history_cursor_invalid",
                    "member assist history cursor is invalid",
                )),
            }
        };
        let after = cursor("after")?;
        let before = cursor("before")?;
        let tail = match params.get("tail") {
            None => false,
            Some(Value::Bool(tail)) => *tail,
            Some(_) => {
                return Err(Error::invalid(
                    "member_assist_history_cursor_invalid",
                    "member assist history direction is invalid",
                ));
            }
        };
        if (after.is_some() && before.is_some()) || (tail && (after.is_some() || before.is_some()))
        {
            return Err(Error::invalid(
                "member_assist_history_cursor_invalid",
                "member assist history takes one paging direction",
            ));
        }
        let conv = member.conversation_id.as_deref().ok_or_else(|| {
            Error::rejected("the member's assistant has no bound conversation yet")
        })?;
        let thread = self
            .store
            .thread_by_id(conv)?
            .filter(|thread| thread.alias == member.alias && !thread.archived)
            .ok_or_else(|| Error::rejected("the bound conversation is not this assistant's"))?;
        let codec = self.scoped_cursor_codec()?;
        let principal = job_events_opaque::member_principal(&member.org, &member.sub);
        let created = format!("{:016x}", thread.created.to_bits());
        let resource = job_events_opaque::framed(&[
            "member-assist-history",
            &member.assistant_id,
            &thread.id,
            &created,
        ]);
        let binding = |direction| CursorBinding {
            domain: "member-assist-history",
            direction,
            principal: &principal,
            resource: &resource,
            filters: "",
        };
        let open = |token: &str, direction| {
            codec.open(token, &binding(direction)).map_err(|_| {
                Error::invalid(
                    "member_assist_history_cursor_invalid",
                    "member assist history cursor is invalid",
                )
            })
        };
        let seal = |position: i64, direction| {
            codec
                .seal(position, &binding(direction))
                .map_err(|_| super::super::scoped_cursor_config::unavailable())
        };
        let limit = optional_i64(params, "limit")
            .unwrap_or(100)
            .clamp(1, store::THREAD_PAGE_MAX);
        let backwards = tail || before.is_some();
        let (entries, more) = if backwards {
            let position = before
                .map(|token| open(token, CursorDirection::Backward))
                .transpose()?;
            self.store
                .member_thread_entries_before(&thread.id, position, limit)?
        } else {
            let position = after
                .map(|token| open(token, CursorDirection::Forward))
                .transpose()?
                .unwrap_or(0);
            self.store
                .member_thread_entries_after(&thread.id, position, limit)?
        };
        let forward = entries
            .last()
            .map(|entry| seal(entry.seq, CursorDirection::Forward))
            .transpose()?
            .or_else(|| (!backwards).then(|| after.map(str::to_owned)).flatten());
        let backward = entries
            .first()
            .map(|entry| seal(entry.seq, CursorDirection::Backward))
            .transpose()?
            .or_else(|| backwards.then(|| before.map(str::to_owned)).flatten());
        let rows = entries
            .iter()
            .map(|entry| {
                let id = codec
                    .stable_row_id(
                        "member-assist-history-entry",
                        &resource,
                        &entry.seq.to_be_bytes(),
                    )
                    .map_err(|_| super::super::scoped_cursor_config::unavailable())?;
                let mut row = entry.to_json();
                let fields = row
                    .as_object_mut()
                    .expect("thread entry serializes as an object");
                fields.remove("seq");
                fields.insert("id".to_string(), json!(id));
                Ok(row)
            })
            .collect::<Result<Vec<_>>>()?;
        let mut page = json!({
            "conversation": {"id": thread.id, "alias": thread.alias},
            "entries": rows,
            "cursor": forward,
            "before_cursor": backward,
            "more_before": backwards.then_some(more),
            "more_after": (!backwards).then_some(more),
        });
        page[READER_SCOPE_FIELD] = json!(MEMBER_ASSIST_HISTORY_SCOPE_ACK);
        #[cfg(any(test, feature = "test-seam"))]
        if let Some(fault) = &self.test_hooks.member_history_page_fault {
            match fault.load(std::sync::atomic::Ordering::Acquire) {
                1 => {
                    page.as_object_mut()
                        .expect("page object")
                        .remove(READER_SCOPE_FIELD);
                }
                2 => page["cursor"] = json!(1),
                3 => page[READER_SCOPE_FIELD] = json!("wrong-scope"),
                4 => page["conversation"]["updated"] = json!(123.0),
                _ => {}
            }
        }
        Ok(page)
    }

    /// `member_assist_send` — the member sends to their own assistant's
    /// bound conversation only; the target alias + conversation are the
    /// stored binding's, never a request field.
    pub(in crate::daemon) fn rpc_member_assist_send(
        self: &Arc<Self>,
        params: &Value,
        peer_pid: u32,
    ) -> Result<Value> {
        reject_unknown_fields(
            params,
            &["member_envelope", "text", "message"],
            "member assist send",
        )?;
        let member = self.member_caller(
            params,
            peer_pid,
            "member assist send",
            "assist_send",
            crate::assistant_actor::AssistScope::Write,
            None,
        )?;
        let text = required_str(params, "text")?;
        if text.trim().is_empty() {
            return Err(Error::rejected("member assist send text is empty"));
        }
        // An optional client-supplied message id — the board's pending
        // chat row carries it so the stored entry retires the pending
        // bubble, and a retried send dedupes on the same id (the store's
        // enqueue is idempotent: same id + same body is a duplicate,
        // same id + different body a conflict). The id is validated to
        // the identifier grammar; a caller never names a `sys-` id.
        let message = match optional_str(params, "message") {
            Some(id) => {
                let id = proto::identifier(id, "Message ID")?;
                if id.starts_with(proto::DAEMON_MESSAGE_PREFIX) {
                    return Err(Error::rejected(
                        "a member send may not name a daemon-owned message id",
                    ));
                }
                id
            }
            None => Uuid::new_v4().simple().to_string(),
        };
        // The send lands in the assistant alias's own thread, attributed to
        // the MEMBER (`Sender::Member(sub)`) — never `Sender::OperatorChat`,
        // which would launder the member's text into operator authority and
        // could carry an app binding. The conversation is the bound thread;
        // a member supplies no `app`/`conversation` selector.
        let send = json!({
            "alias": member.alias,
            "text": text,
            "message": message,
            "source": format!("member-{}", member.sub),
        });
        let mut receipt = self.send_as(&send, &|_| {
            Ok(store::Sender::VerifiedMember(store::MemberAuthority {
                org: member.org.clone(),
                sub: member.sub.clone(),
                assistant_id: member.assistant_id.clone(),
                credential_id: member.credential_id.clone(),
            }))
        })?;
        // The send is accepted and queued. Now bring up the assistant's
        // own managed endpoint so a real confined turn drains it — the
        // ONLY member verb that may launch, for the ONE bound alias the
        // verified envelope + live authority just proved. A launch
        // refusal never fails the send: the row stays queued and the
        // receipt names the truthful cause.
        if let Err(e) = self.member_assist_launch(&member) {
            receipt["queued"] = json!(true);
            receipt["attention"] = json!(format!("assistant endpoint did not start: {e}"));
        }
        Ok(receipt)
    }

    /// Lazily start the verified member's own assistant endpoint after a
    /// live `assist_send` admission. The alias is the stored binding's —
    /// never a caller field; the agent row is the confined `pi`/`managed`
    /// record the daemon's own `ensure_assistant_runtime` wrote, so no
    /// request picks the provider, cwd, or launch params.
    ///
    /// Launch posture (daemon-derived only):
    /// - the model is resolved from the operator's `[pi]` policy for the
    ///   `worker` role — `[pi].models.default.worker`, strictly gated by
    ///   `require_allowed` (no platform-fallback bypass), stamped onto
    ///   the row only when the agent still carries none. A confined
    ///   `devin/*` pick refuses at `refuse_confined_devin` — the same
    ///   precondition `agent_register` enforces.
    /// - an operator-stopped assistant stays stopped (CAD-1380): refused
    ///   before the model stamp, and again under the lifecycle lock inside
    ///   `try_resume_assistant` before the start claim. A timer stop stays
    ///   eligible; a fresh registration is enabled. The lifecycle lock makes
    ///   concurrent sends launch at most once; an unreconciled `unknown`
    ///   fence refuses — a fenced assistant stays fenced, the queued row
    ///   waiting for the operator reconcile.
    ///
    /// Returns `Err` (truthful, bounded — never a fabricated reply) when
    /// the endpoint could not start; the caller reports it on the
    /// receipt while the message remains queued. `Ok(())` means an
    /// actor now owns the alias (it may still fence on `open` — that
    /// lands `attention` like every managed launch).
    fn member_assist_launch(self: &Arc<Self>, member: &MemberCaller) -> Result<()> {
        let alias = &member.alias;
        // Fail closed on the fence first — an unreconciled unknown means
        // the endpoint may hold an uncertain turn; never relaunch it.
        if self.store.has_unknown(alias)? {
            return Err(Error::rejected(format!(
                "assistant '{alias}' is fenced by an unreconciled unknown outcome — \
                 the operator reconciles before it runs again"
            )));
        }
        // An operator-stopped assistant stays stopped: refuse before any
        // model stamp, so a paused row is never relaunched by a send.
        if self.assistant_stopped_by_operator(alias)? {
            return Err(Error::rejected(format!(
                "assistant '{alias}' was stopped by an operator and stays stopped — \
                 the operator resumes it; the message stays queued"
            )));
        }
        // At most one launch across concurrent sends: an owned alias is
        // success, not a refusal — its live actor drains the queue.
        if self.lifecycle.lock().unwrap().owned(alias) {
            return Ok(());
        }
        // Stamp the launch model if the agent still carries none — the
        // registration writes no model so this first write happens here,
        // before `open` (which refuses an empty pi model). Daemon-
        // resolved, operator-allowlisted, `set_params` re-derives the
        // model_selection provenance honestly. A caller can never name
        // it: `member_assist_send` carries only `member_envelope`+`text`.
        let agent = self.store.agent(alias)?;
        let has_model = agent
            .params
            .as_ref()
            .and_then(|p| p.get("model"))
            .and_then(Value::as_str)
            .is_some_and(|m| !m.trim().is_empty());
        if !has_model {
            let pi_policy = self.stored_pi_policy()?;
            let model = crate::pi_policy::resolve_model(pi_policy.as_ref(), "worker", None)
                .map_err(|e| {
                    Error::rejected(format!(
                        "assistant endpoint has no permitted pi worker model configured \
                         ([pi].models): {e}"
                    ))
                })?;
            // A confined assistant may not run a Devin model — pi-devin
            // needs the operator's credential Landlock cannot grant.
            crate::adapter::pi::refuse_confined_devin(alias, true, &model)?;
            self.store
                .set_params(alias, &json!({"model": model}))
                .map_err(|e| {
                    Error::rejected(format!("assistant launch model could not be recorded: {e}"))
                })?;
        }
        // Start the real managed actor under the lifecycle lock. A refusal
        // surfaces truthfully; a concurrent send that won the launch shows
        // up as the owned case there, not as a failure.
        self.try_resume_assistant(alias)
    }
}
