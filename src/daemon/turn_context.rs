//! Thread continuity and context binding for delivered turns.

use super::*;

impl ContextDelivery {
    /// Record supply after a definite provider result for this turn. A
    /// pre-submission refusal, an uncertain outcome or a not-rendered paste
    /// writes nothing. A returned result — completed, failed or interrupted —
    /// confirms the local conversation append (the provider accepted and
    /// answered the request), not model success. The identity is re-read from
    /// the store, so the receipt names the session/generation that actually
    /// served it; no confirmation means no residency, and the next turn
    /// restores.
    pub(super) fn record(&self, store: &Store, message: &Message) -> Result<()> {
        let agent = store.agent(&message.alias)?;
        let receipt = crate::context_pack::Receipt {
            message: message.id.clone(),
            pin: self.pin.clone(),
            task: self.task.clone(),
            task_revision: self.task_revision.clone(),
            manifest: self.manifest.clone(),
            project_revision: self.project_revision.clone(),
            role: self.role.clone(),
            assigned_role: self.assigned_role.clone(),
            conversation: self.conversation.clone(),
            session: agent.thread_id,
            generation: agent.generation,
            appended_bytes: self.plan.bytes,
            body_bytes: self.body_bytes,
            adapter_reserved_bytes: self.reserved_bytes,
            limit: self.limit,
            mode: self.plan.mode.as_str().to_string(),
            sources: self.plan.included.clone(),
            withheld: self.plan.withheld.clone(),
        };
        store.event_public(
            &message.alias,
            crate::context_pack::SUPPLY_EVENT,
            serde_json::to_value(receipt)?,
        )
    }
}

/// The manifest a `context_pin` event recorded. A malformed pin reads as
/// `None`; delivery refuses rather than guessing a contract.
fn pinned_manifest(pin: &Value) -> Option<crate::context_pack::Manifest> {
    serde_json::from_value(pin.get("manifest")?.clone()).ok()
}

impl Shared {
    pub(super) fn turn_slot(&self, agent: &Agent, message: &Message) -> Option<String> {
        if agent.endpoint_kind == "pty"
            || registry::spec_opt(&agent.provider, &agent.endpoint_kind)
                .and_then(|spec| spec.turn_token)
                .is_none()
        {
            return None;
        }
        // The id rides inside a quoted prompt line: a grammar the daemon
        // already enforces on its own ids, re-checked here.
        if message.id.is_empty()
            || message.id.len() > 128
            || !message
                .id
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.' | ':'))
        {
            return None;
        }
        let hint = self.delivery_hint(message)?;
        app_hint_envelope(&hint, &Default::default())?;
        Some(format!("<<cadence-turn-slot:{}>>", Uuid::new_v4().simple()))
    }

    /// CAD-324: the prompt for `message` — its body, preceded by a
    /// continuity pack when one is due for `alias` and the endpoint takes
    /// one. Due-ness is consumed here, delivered or not: a pack goes with
    /// the first turn of a new or lost session, and with the first turn
    /// after a compaction. The pack is assembled by the daemon from the
    /// store, the tracker and USER.md; the thread records that it went
    /// (counts and digest, never the content). A pack that cannot be
    /// built never holds the turn back: the message goes alone and the
    /// failure is an event.
    /// CAD-565: for a pty endpoint the "body" the prompt carries is the
    /// one-line delivery notice (see [`Self::delivery_body`]); the full
    /// text is pulled, not pasted.
    #[cfg(all(test, feature = "test-seam"))]
    pub(super) fn continuity_prompt(
        &self,
        alias: &str,
        endpoint_kind: &str,
        message: &Message,
    ) -> String {
        self.continuity_prompt_slotted(alias, endpoint_kind, message, None)
    }

    /// The assembled continuity pack and the base delivery body, without
    /// recording delivery. Due-ness is consumed here exactly as a delivery
    /// would. The actor splits them so the mandatory task contract and
    /// required sources keep budget priority; [`Self::continuity_prompt_slotted`]
    /// retains the combined shape for existing callers.
    pub(super) fn continuity_parts(
        &self,
        alias: &str,
        endpoint_kind: &str,
        message: &Message,
        slot: Option<&str>,
    ) -> (String, Option<crate::continuity::Pack>) {
        self.continuity_parts_with_budget(alias, endpoint_kind, message, slot, None)
    }

    pub(super) fn continuity_parts_with_budget(
        &self,
        alias: &str,
        endpoint_kind: &str,
        message: &Message,
        slot: Option<&str>,
        budget: Option<crate::continuity::TurnBudget>,
    ) -> (String, Option<crate::continuity::Pack>) {
        let body = self.delivery_body(alias, endpoint_kind, message, slot);
        // A new or lost session is decided at open (in memory: the next
        // open decides again); a compaction is a thread note, pending
        // until a pack note follows it.
        // CAD-1098 I7: the pack, its notes and the compaction marker all
        // belong to the MESSAGE's conversation (home when it has none).
        let thread = self
            .store
            .message_conversation(alias, &message.id)
            .ok()
            .flatten()
            .or_else(|| self.store.thread(alias).ok().flatten());
        let due = self
            .continuity_due
            .lock()
            .unwrap()
            .remove(alias)
            .or_else(|| {
                thread
                    .as_ref()
                    .is_some_and(|t| self.store.compaction_pending_of(&t.id).unwrap_or(false))
                    .then_some(crate::continuity::Reason::Compacted)
            });
        let Some(reason) = due else {
            return (body, None);
        };
        if !crate::continuity::endpoint_takes_packs(endpoint_kind) {
            return (body, None);
        }
        let pm_dir = self.pm_dir().ok().filter(|d| d.is_dir());
        let built = crate::continuity::assemble_with_budget(
            &self.store,
            pm_dir.as_deref(),
            alias,
            reason,
            &message.id,
            thread.as_ref(),
            budget,
        );
        let pack = match built {
            Ok(Some(pack)) => pack,
            Ok(None) => {
                // Nothing to carry. A pending compaction is settled so
                // later turns do not rebuild it.
                if reason == crate::continuity::Reason::Compacted {
                    self.continuity_settle(
                        alias,
                        thread.as_ref(),
                        reason,
                        &message.id,
                        "skipped",
                        None,
                    );
                }
                return (body, None);
            }
            Err(e) => {
                // One failure per trigger: the note settles it, so a
                // pack that cannot be built is not rebuilt (and its
                // failure not re-reported) on every later turn.
                let error = e.to_string();
                let _ = self.store.event_public(
                    alias,
                    "continuity_pack_failed",
                    json!({"reason": reason.as_str(), "message": message.id,
                           "error": error}),
                );
                self.continuity_settle(
                    alias,
                    thread.as_ref(),
                    reason,
                    &message.id,
                    "failed",
                    Some(&error),
                );
                return (body, None);
            }
        };
        (body, Some(pack))
    }

    /// CAD-1009: the combined prompt existing callers use — the due pack (if
    /// any) wrapped ahead of the delivery body. The actor calls
    /// [`Self::continuity_parts`] directly so mandatory task context is
    /// planned before optional history.
    #[cfg(all(test, feature = "test-seam"))]
    pub(super) fn continuity_prompt_slotted(
        &self,
        alias: &str,
        endpoint_kind: &str,
        message: &Message,
        slot: Option<&str>,
    ) -> String {
        let (body, pack) = self.continuity_parts(alias, endpoint_kind, message, slot);
        let Some(pack) = pack else {
            return body;
        };
        self.record_continuity(alias, message, &pack);
        pack.wrap(&body)
    }

    /// The native conversation a message belongs to, home when it has none.
    pub(super) fn message_thread(&self, alias: &str, message: &Message) -> Option<store::Thread> {
        self.store
            .message_conversation(alias, &message.id)
            .ok()
            .flatten()
            .or_else(|| self.store.thread(alias).ok().flatten())
    }

    /// Record that a pack was delivered: the thread note (counts, never
    /// content) and the public event.
    pub(super) fn record_continuity(
        &self,
        alias: &str,
        message: &Message,
        pack: &crate::continuity::Pack,
    ) {
        let thread = self.message_thread(alias, message);
        let payload = pack.payload(&message.id);
        if let Err(e) = self.note_in(
            alias,
            thread.as_ref(),
            store::NewEntry {
                role: store::ROLE_SYSTEM,
                kind: store::KIND_MESSAGE,
                text: &pack.note(),
                payload: Some(payload.clone()),
                message_id: None,
            },
        ) {
            eprintln!("continuity note for '{alias}' failed: {e}");
        }
        let _ = self
            .store
            .event_public(alias, crate::continuity::PACK_EVENT, payload);
        self.wake();
    }

    /// An assembled optional continuity pack cannot fit beside the mandatory
    /// task context. Record the omission with its reason and settle the
    /// trigger (the note is a pack note), so later turns do not retry it.
    pub(super) fn omit_continuity(
        &self,
        alias: &str,
        message: &Message,
        pack: &crate::continuity::Pack,
        combined: usize,
    ) {
        let thread = self.message_thread(alias, message);
        let reason = format!(
            "optional continuity history needs {combined} combined bytes, over the \
             {}-byte cap; it was omitted whole so the mandatory task contract and \
             required sources stay intact",
            crate::context_pack::MAX_COMBINED_BYTES
        );
        let _ = self.store.event_public(
            alias,
            crate::context_pack::GAP_EVENT,
            json!({
                "message": message.id,
                "state": "continuity-omitted",
                "reason": reason,
                "pack_bytes": pack.text.len(),
                "combined_bytes": combined,
                "limit": crate::context_pack::MAX_COMBINED_BYTES,
            }),
        );
        self.continuity_settle(
            alias,
            thread.as_ref(),
            pack.reason,
            &message.id,
            "omitted",
            Some(&reason),
        );
    }

    pub(super) fn context_refusal(
        &self,
        alias: &str,
        message: &Message,
        refusal: crate::context_pack::Refusal,
    ) -> Error {
        let _ = self.store.event_public(
            alias,
            "context_refused",
            json!({
                "message": message.id,
                "task": message.issue,
                "code": refusal.code(),
                "reason": refusal.detail(),
            }),
        );
        Error::pre_write(format!(
            "context refused: {}: {}",
            refusal.code(),
            refusal.detail()
        ))
    }

    /// Whether this turn's conversation has an observed provider compaction
    /// pending. Read before the continuity prompt consumes the marker, so the
    /// mandatory task contract is restored on the compaction turn too.
    pub(super) fn context_compacted(&self, message: &Message) -> bool {
        self.store
            .message_conversation(&message.alias, &message.id)
            .ok()
            .flatten()
            .or_else(|| self.store.thread(&message.alias).ok().flatten())
            .is_some_and(|thread| {
                self.store
                    .compaction_pending_of(&thread.id)
                    .unwrap_or(false)
            })
    }

    /// CAD-1822: the task contract and pinned project sources for this turn.
    ///
    /// The pin belongs to one exact kickoff message — never to an alias's
    /// latest event — so two queued dispatches cannot borrow each other's
    /// contract. An unbound message (an ordinary follow-up) may continue only
    /// the active task of its own native conversation: recovery reads that
    /// conversation's last confirmed receipt and restores its exact pin. A
    /// confirmed retained session with the same task and contract appends
    /// nothing; a new, lost or compacted session restores the complete
    /// mandatory payload. `force_restore` is the session-reset retry's proof
    /// that the session it will use is fresh.
    pub(super) fn context_delivery(
        &self,
        agent: &Agent,
        message: &Message,
        body: &str,
        force_restore: bool,
        compacted: bool,
    ) -> Result<Option<ContextDelivery>> {
        if message.is_nudge() || !crate::continuity::endpoint_takes_packs(&agent.endpoint_kind) {
            return Ok(None);
        }
        // The identity that will serve this turn — re-read after the
        // conversation switch, which opens a new provider session and
        // rewrites thread_id/generation in the store.
        let current = self.store.agent(&agent.alias)?;
        // CAD-1846: which native task identity this exact message carries.
        // Derived only from immutable message provenance — never from the
        // task's current assignee, which a native reassignment can change
        // while an ad-hoc follow-up is already queued.
        let expected_task = match message.task_id.as_deref() {
            // Native `job_dispatch` kickoff: the message itself owns the
            // task identity its pin and report contract are pinned to.
            Some(task) if message.source == "job_dispatch" => Some(task),
            // Passive internal deliveries ABOUT a task never become the
            // recipient's assignment: routed worker_result/worker_notice/
            // job_event, assist job events, and the daemon effect outcome.
            // Their sources are reserved at enqueue: caller sources reject
            // `_` (proto::identifier) and the daemon source set — which
            // includes `effect` — is refused for non-daemon enqueues
            // (proto::caller_message), so a caller cannot forge them.
            Some(_)
                if message.is_routed()
                    || message.source == "assist_job_event"
                    || message.source == "effect" =>
            {
                message.issue.as_deref()
            }
            // Every other explicit task tag is a caller-composed ad-hoc
            // execution follow-up under any allowed caller source tag. Its
            // queued intent is immutable, so it stays task-scoped even after
            // the task is reassigned.
            Some(task) => Some(task),
            // No task tag: existing issue/followup identity.
            None => message.issue.as_deref(),
        };
        // A task-bound kickoff's own pin proves opt-in. Its delivery shares
        // the alias's native home conversation, so the enqueue note, provider
        // compaction notes and this receipt all name one real thread id
        // rather than a synthetic sentinel.
        let task_pin = match expected_task {
            Some(_) => self.store.context_pin(&agent.alias, &message.id)?,
            None => None,
        };
        if task_pin.is_some() {
            self.store.ensure_thread(&agent.alias)?;
        }
        let thread = self
            .store
            .message_conversation(&agent.alias, &message.id)
            .ok()
            .flatten()
            .or_else(|| self.store.thread(&agent.alias).ok().flatten());
        let conversation = thread
            .as_ref()
            .map(|thread| thread.id.clone())
            .unwrap_or_else(|| "home".to_string());
        let previous: Option<crate::context_pack::Receipt> = self
            .store
            .last_context_supply(&agent.alias, &conversation)?
            .and_then(|value| serde_json::from_value(value).ok());
        // The conversation's durable active-task binding. It is task identity,
        // not residency: the latest activation in THIS native conversation
        // names the exact pin a follow-up restores, even when the first turn's
        // supply receipt was lost. An alias-wide "latest" pin is never used.
        let activation = self
            .store
            .last_context_activation(&agent.alias, &conversation)?;
        // A native assignment whose scope is not opted in carries an
        // exact-mid disabled marker. Clear any previous task binding before
        // delivering it; a clear that cannot be persisted fails the turn
        // before the provider, never leaving the old task authoritative.
        if self
            .store
            .context_disabled(&agent.alias, &message.id)?
            .is_some()
        {
            self.clear_context_binding(&agent.alias, &conversation, message, activation.as_ref())?;
            return Ok(None);
        }
        let pin_message = match expected_task {
            Some(_) if task_pin.is_some() => message.id.clone(),
            Some(task) => match activation.as_ref() {
                // Nothing is bound in this conversation: an ad-hoc task
                // message has no pin to restore and adopts nothing.
                None => return Ok(None),
                Some(active) => {
                    let active_task = active.get("task").and_then(Value::as_str);
                    let active_pin = active.get("pin").and_then(Value::as_str);
                    // A different task's binding must never be adopted for
                    // this message, and silently dropping the requirement is
                    // just as wrong: fail closed before activation/supply.
                    if active_task != Some(task) {
                        return Err(self.context_refusal(
                            &agent.alias,
                            message,
                            crate::context_pack::Refusal::ScopeConflict {
                                detail: format!(
                                    "the conversation's active task binding belongs to task \
                                     '{}' (pin {}), not the message's task '{task}'",
                                    active_task.unwrap_or("unknown"),
                                    active_pin.unwrap_or("unavailable")
                                ),
                            },
                        ));
                    }
                    match active_pin {
                        Some(pin) => pin.to_string(),
                        None => {
                            return Err(self.context_refusal(
                                &agent.alias,
                                message,
                                crate::context_pack::Refusal::MissingRequiredSource {
                                    id: "active-task-pin".to_string(),
                                    state: "unavailable".to_string(),
                                    reason: "the active task's durable pin is unavailable"
                                        .to_string(),
                                },
                            ))
                        }
                    }
                }
            },
            None => match activation
                .as_ref()
                .and_then(|activation| activation.get("pin").and_then(Value::as_str))
            {
                Some(pin) => pin.to_string(),
                None => return Ok(None),
            },
        };
        let pin = match task_pin {
            Some(pin) => pin,
            None => {
                let Some(pin) = self.store.context_pin(&agent.alias, &pin_message)? else {
                    // The conversation's active task cannot be restored; never
                    // fall back to an older task or deliver without it.
                    return Err(self.context_refusal(
                        &agent.alias,
                        message,
                        crate::context_pack::Refusal::MissingRequiredSource {
                            id: "active-task-pin".to_string(),
                            state: "unavailable".to_string(),
                            reason: "the active task's durable pin is unavailable".to_string(),
                        },
                    ));
                };
                pin
            }
        };
        let Some(manifest) = pinned_manifest(&pin) else {
            return Err(self.context_refusal(
                &agent.alias,
                message,
                crate::context_pack::Refusal::ScopeConflict {
                    detail: "the pinned manifest is malformed or predates complete task contracts; reconcile outstanding work, then explicitly reassign the task".to_string(),
                },
            ));
        };
        // The pin record and its manifest must name the same task and parent
        // issue; a disagreement is corruption, never a contract to guess.
        if pin.get("task").and_then(Value::as_str) != Some(manifest.task.task.as_str())
            || pin.get("issue").and_then(Value::as_str) != Some(manifest.task.issue.as_str())
        {
            return Err(self.context_refusal(
                &agent.alias,
                message,
                crate::context_pack::Refusal::ScopeConflict {
                    detail: "the pinned task/issue identity disagrees with its manifest"
                        .to_string(),
                },
            ));
        }
        if let Some(issue) = message.issue.as_deref() {
            if manifest.task.issue != issue {
                return Err(self.context_refusal(
                    &agent.alias,
                    message,
                    crate::context_pack::Refusal::ScopeConflict {
                        detail: format!(
                            "pin {pin_message} belongs to parent issue '{}', not the \
                             message's issue '{issue}'",
                            manifest.task.issue
                        ),
                    },
                ));
            }
        }
        if let Some(task) = expected_task {
            if manifest.task.task != task {
                return Err(self.context_refusal(
                    &agent.alias,
                    message,
                    crate::context_pack::Refusal::CrossTaskBinding {
                        pin: pin_message,
                        expected: task.to_string(),
                        found: manifest.task.task.clone(),
                    },
                ));
            }
        }
        // Record the durable active-task binding for this exact pin before
        // anything is delivered. One event per pin change; a write failure
        // refuses the turn before the provider so a follow-up cannot silently
        // lose the task.
        self.activate_context(
            &agent.alias,
            &conversation,
            &pin_message,
            &manifest,
            message,
            activation.as_ref(),
        )?;
        let session = current.thread_id.clone();
        let generation = current.generation.clone();
        let provable = session.as_deref().is_some_and(|value| !value.is_empty())
            || generation.as_deref().is_some_and(|value| !value.is_empty());
        let compacted = compacted
            || thread.as_ref().is_some_and(|thread| {
                self.store
                    .compaction_pending_of(&thread.id)
                    .unwrap_or(false)
            });
        let resident = !force_restore
            && !compacted
            && provable
            && previous.as_ref().is_some_and(|previous| {
                previous.conversation == conversation
                    && previous.task == manifest.task.task
                    && previous.session == session
                    && previous.generation == generation
            });
        let pm = self.pm()?;
        let (project, _) =
            crate::issue::write::issue_dir(&pm, &manifest.task.issue).map_err(|_| {
                self.context_refusal(
                    &agent.alias,
                    message,
                    crate::context_pack::Refusal::UnavailableProject {
                        state: "missing_issue".to_string(),
                        detail: "the pinned task's issue is unavailable".to_string(),
                    },
                )
            })?;
        let root =
            crate::issue::context::repository_root(&project).map_err(|(state, detail)| {
                self.context_refusal(
                    &agent.alias,
                    message,
                    crate::context_pack::Refusal::UnavailableProject { state, detail },
                )
            })?;
        let mut reader = |document: &crate::context_pack::Source| {
            crate::issue::context::read_pinned_blob(
                &root,
                &document.revision,
                &document.path,
                &document.digest,
            )
        };
        let reserved_bytes = crate::context_pack::adapter_reserved_bytes(&agent.provider);
        let plan = crate::context_pack::plan(
            &manifest,
            previous.as_ref(),
            resident,
            body,
            reserved_bytes,
            &mut reader,
        )
        .map_err(|refusal| self.context_refusal(&agent.alias, message, refusal))?;
        Ok(Some(ContextDelivery {
            plan,
            pin: pin_message,
            task: manifest.task.task.clone(),
            task_revision: manifest.task.revision.clone(),
            manifest: manifest.digest.clone(),
            project_revision: manifest.project_revision.clone(),
            role: manifest.role.clone(),
            assigned_role: manifest.assigned_role.clone(),
            conversation,
            body_bytes: body.len(),
            reserved_bytes,
            limit: crate::context_pack::MAX_COMBINED_BYTES,
        }))
    }

    /// Clear the conversation's durable active-task binding because a later
    /// native assignment carries no opted-in pin. Written only when a binding
    /// was actually active; failure refuses the turn before the provider.
    pub(super) fn clear_context_binding(
        &self,
        alias: &str,
        conversation: &str,
        message: &Message,
        active: Option<&Value>,
    ) -> Result<()> {
        let Some(active) = active else {
            return Ok(());
        };
        self.store
            .event_public(
                alias,
                crate::context_pack::DEACTIVATED_EVENT,
                json!({
                    "message": message.id,
                    "conversation": conversation,
                    "prior_pin": active.get("pin").and_then(Value::as_str),
                    "prior_task": active.get("task").and_then(Value::as_str),
                    "task": message.issue,
                    "reason": "a native assignment without an opted-in context pin \
                               cleared the previous task binding",
                }),
            )
            .map_err(|error| {
                Error::pre_write(format!(
                    "context refused: activation-failed: the previous task binding \
                     could not be cleared: {error}"
                ))
            })
    }

    /// Record the conversation's durable active-task binding for
    /// `pin_message` before any provider delivery. One event per pin change,
    /// never per turn; failure refuses the turn so a follow-up cannot silently
    /// lose its task. This is task identity, not proof of residency.
    pub(super) fn activate_context(
        &self,
        alias: &str,
        conversation: &str,
        pin_message: &str,
        manifest: &crate::context_pack::Manifest,
        message: &Message,
        current: Option<&Value>,
    ) -> Result<()> {
        if current.and_then(|value| value.get("pin").and_then(Value::as_str)) == Some(pin_message) {
            return Ok(());
        }
        self.store
            .event_public(
                alias,
                crate::context_pack::ACTIVATED_EVENT,
                json!({
                    "message": message.id,
                    "conversation": conversation,
                    "pin": pin_message,
                    "task": manifest.task.task,
                    "task_revision": manifest.task.revision,
                    "manifest": manifest.digest,
                    "role": manifest.role,
                    "assigned_role": manifest.assigned_role,
                }),
            )
            .map_err(|error| {
                Error::pre_write(format!(
                    "context refused: activation-failed: the active task binding \
                     could not be recorded: {error}"
                ))
            })
    }

    /// CAD-1076: the provider refused this session's history and the
    /// adapter started a fresh session. Record why, and answer the retry with
    /// the base body plus the due continuity pack; the actor plans the
    /// mandatory task context against the base first and includes the pack
    /// only when it fits the combined cap (otherwise it is omitted whole).
    ///
    /// This is only the pre-tool continuation. A serialized-body refusal
    /// after a tool does not reach here: the adapter leaves the turn
    /// failed instead of replaying work that already ran.
    pub(super) fn after_session_reset_parts(
        &self,
        agent: &store::Agent,
        message: &Message,
        slot: Option<&str>,
        refused: &TurnResult,
    ) -> (String, Option<crate::continuity::Pack>) {
        let alias = agent.alias.as_str();
        let error = refused
            .error
            .as_deref()
            .unwrap_or("provider refused the request");
        if let Err(e) = self.store.event_public(
            alias,
            "provider_session_reset",
            json!({"message": message.id, "turn": refused.turn_id, "error": error}),
        ) {
            eprintln!("provider_session_reset event for '{alias}' failed: {e}");
        }
        let thread = self
            .store
            .message_conversation(alias, &message.id)
            .ok()
            .flatten();
        if let Err(e) = self.note_in(
            alias,
            thread.as_ref(),
            store::NewEntry {
                role: store::ROLE_SYSTEM,
                kind: store::KIND_MESSAGE,
                text: &format!(
                    "The provider refused this session's history ({error}). Started a new provider session and retried the turn once with the mandatory task context; optional continuity history is included only when it fits."
                ),
                payload: Some(json!({"event": "provider_session_reset", "message": message.id})),
                message_id: None,
            },
        ) {
            eprintln!("provider_session_reset note for '{alias}' failed: {e}");
        }
        self.continuity_due
            .lock()
            .unwrap()
            .insert(alias.to_string(), crate::continuity::Reason::New);
        self.continuity_parts(alias, &agent.endpoint_kind, message, slot)
    }

    /// CAD-324: record in the thread that a due pack was not delivered
    /// (`outcome`: `skipped` — nothing to carry — or `failed`). The note
    /// is a pack note, so it settles a pending compaction.
    /// A daemon note (pack, settle, session reset) in the conversation it
    /// is about — home when `thread` is `None` or home (CAD-1098).
    pub(super) fn note_in(
        &self,
        alias: &str,
        thread: Option<&store::Thread>,
        entry: store::NewEntry,
    ) -> Result<Option<i64>> {
        match thread {
            // The Recruit conversation appends to its own thread, like an app.
            Some(t) if !t.is_home() => self.store.thread_append_to(&t.id, entry),
            _ => self.store.thread_append(alias, entry),
        }
    }

    pub(super) fn continuity_settle(
        &self,
        alias: &str,
        thread: Option<&store::Thread>,
        reason: crate::continuity::Reason,
        message: &str,
        outcome: &str,
        error: Option<&str>,
    ) {
        let text = match error {
            Some(e) => format!("Continuity pack not delivered ({}): {e}", reason.as_str()),
            None => format!(
                "Continuity pack not delivered ({}): nothing to carry.",
                reason.as_str()
            ),
        };
        if let Err(e) = self.note_in(
            alias,
            thread,
            store::NewEntry {
                role: store::ROLE_SYSTEM,
                kind: store::KIND_MESSAGE,
                text: &text,
                payload: Some(json!({"event": crate::continuity::PACK_EVENT,
                                     "reason": reason.as_str(), "message": message,
                                     "outcome": outcome, "error": error})),
                message_id: None,
            },
        ) {
            eprintln!("continuity note for '{alias}' failed: {e}");
        }
    }
}
