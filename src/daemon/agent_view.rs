//! Scoped read views for the daemon’s agent list and show operations.

use super::*;

impl Shared {
    pub(super) fn rpc_agent_list(self: &Arc<Self>, params: &Value, peer_pid: u32) -> Result<Value> {
        // CAD-437: repeatable any-of filters, daemon-side.
        let states = optional_strs(params, "states")?;
        let providers = optional_strs(params, "providers")?;
        let kinds = optional_strs(params, "kinds")?;
        check_values("states", &states, crate::store::AGENT_STATES)?;
        check_values("providers", &providers, &registry::provider_ids())?;
        check_values("kinds", &kinds, &registry::endpoint_kind_ids())?;
        let mut agents = Vec::new();
        // CAD-1266: one pass over `tasks` for the whole fleet, not
        // one query per agent.
        let mut open_tasks = self.store.open_task_ids_by_assignee()?;
        // Keep each task's issue binding alongside the fleet ids.
        let task_issues = self.store.open_task_issue_bindings()?;
        let listed_agents = self.store.agents()?;
        // CAD-2215: an agent row carries the issues its tasks serve.
        // A project the caller's policy does not admit contributes no
        // issue id, and one that resolves to no project is withheld.
        let (scope, cli_principal, public_principal) =
            self.agent_read_scope(params, peer_pid, "agent list")?;
        let private_denials = if scope.is_some() {
            Some(self.private_job_denials_for_read(
                params,
                cli_principal.as_ref(),
                public_principal.as_ref(),
                peer_pid,
            )?)
        } else {
            None
        };
        // CAD-2215: the stable reader principal this page is built
        // for, re-derived before the response — the exact verified
        // CLI identity, board session, relayed actor, or the native
        // caller's alias + durable uid. Never a handle spelling and
        // never a request claim.
        let reader_principal = if private_denials.is_some() || public_principal.is_some() {
            job_events_opaque::agent_read_principal(
                self,
                params,
                peer_pid,
                cli_principal.as_ref(),
                public_principal.as_ref(),
                "agent list",
            )?
        } else {
            None
        };
        // CAD-2215: a scoped row carries no stored state, so every
        // predicate but the documented visible-running derivation
        // would evaluate nothing and look like an empty fleet. Refuse
        // it as unavailable instead; `busy` keeps its meaning.
        if let Some(unsupported) = states
            .iter()
            .find(|state| scope.is_some() && state.as_str() != "busy")
        {
            return Err(Error::rejected(format!(
                "agent list refused: state filter '{unsupported}' is unavailable to a \
                         scoped reader — only 'busy' (work this reader can see running) can be \
                         filtered"
            )));
        }
        let board = params.get("board").and_then(Value::as_bool) == Some(true);
        // CAD-2323: the briefing roster (`briefing::roster_read`)
        // asks for each group row's `params`, whose upstream names
        // the group.
        let include_group = match params.get("include_group") {
            None | Some(Value::Null) => false,
            Some(Value::Bool(include)) => *include,
            Some(_) => return Err(Error::rejected("include_group must be a boolean")),
        };
        let member_access = match public_principal.as_ref() {
            Some(principal) if board && scope.is_some() && !principal.operator => {
                self.member_app_access(principal)?
            }
            _ => app_explorer_rpc::MemberAppAccess::default(),
        };
        let app_conversations = member_access.conversations();
        // CAD-2215: the reader's own running rows, grouped once for
        // the whole fleet. Board rows carry the ids; every scoped row
        // derives its status from them (see `scoped_agent_state`), so
        // a hidden turn can never move a row.
        let scoped_running = match (&scope, &private_denials) {
            (Some((readable, issues)), Some(denied)) => {
                let allowed = issues
                    .iter()
                    .filter(|(_, project)| readable.contains(*project))
                    .map(|(issue, _)| issue.as_str())
                    .collect::<Vec<_>>();
                Some(if app_conversations.is_empty() {
                    self.store.scoped_running_message_ids(&allowed, denied)?
                } else {
                    self.store.scoped_running_message_ids_with_conversations(
                        &allowed,
                        denied,
                        &app_conversations,
                    )?
                })
            }
            _ => None,
        };
        // CAD-96/CAD-1239: one grouped read for the operational
        // aliases only; archived rows are never enriched. CAD-2215:
        // both views observe delivery and auto-stop timing, which a
        // scoped row never carries, so a scoped read does not take
        // them at all.
        let (deliveries, markers) = if scope.is_none() {
            let aliases: Vec<String> = listed_agents.iter().map(|a| a.alias.clone()).collect();
            (
                self.store.open_delivery_summary()?,
                self.store
                    .last_events_of(&aliases, AUTO_STOP_MARKER_KINDS)
                    .unwrap_or_default(),
            )
        } else {
            (Default::default(), Default::default())
        };
        for agent in listed_agents {
            // CAD-2215: a scoped row's status is derived from work the
            // reader may see, so the filter reads that projection —
            // never the stored column, which moves on a hidden turn.
            let visible_running = scoped_running
                .as_ref()
                .and_then(|running| running.get(&agent.alias));
            let projected_state = identity::scoped_agent_state(visible_running);
            if !states.is_empty() {
                let row_state = if scope.is_some() {
                    projected_state.as_str()
                } else {
                    Some(agent.state.as_str())
                };
                if !row_state.is_some_and(|state| states.iter().any(|want| want.as_str() == state))
                {
                    continue;
                }
            }
            // CAD-1380: a member-private assistant row is withheld from
            // every caller but its owner and the operator, before it is
            // serialized or counted into `live`.
            if self.member_agent_row_withheld_for_relay(
                &agent.alias,
                params,
                cli_principal.as_ref(),
                public_principal.as_ref(),
                peer_pid,
            )? {
                continue;
            }
            if !providers.is_empty() && !providers.contains(&agent.provider) {
                continue;
            }
            if !kinds.is_empty() && !kinds.contains(&agent.endpoint_kind) {
                continue;
            }
            let mut j = agent.to_json();
            if self.store.assistant_for_alias(&agent.alias)?.is_some() {
                j["personal_assistant"] = json!(true);
            }
            let mut tasks = open_tasks.remove(&agent.alias).unwrap_or_default();
            tasks.retain(|task| {
                identity::scope_allows_issue(
                    &scope,
                    task_issues.get(task).and_then(Option::as_deref),
                ) && private_denials
                    .as_ref()
                    .is_none_or(|denied| !denied.tasks.contains(task))
            });
            let issues = tasks
                .iter()
                .filter_map(|task| task_issues.get(task).and_then(Option::as_deref))
                .collect::<Vec<_>>();
            j["lane_issues"] = json!(issues);
            j["tasks"] = json!(tasks);
            j["capabilities"] = registry::capabilities_json(&agent.provider, &agent.endpoint_kind);
            // CAD-2215: everything below observes either the stored
            // state (which a hidden turn moves), endpoint liveness or
            // delivery/auto-stop timing. A scoped row carries none of
            // it, so it is never computed for a scoped reader — that
            // keeps operator behaviour exact and avoids probing
            // endpoints the reader has no authority over.
            if scope.is_none() {
                j["native_turn_steering_enabled"] = json!(
                    agent.enabled
                        && matches!(agent.state.as_str(), "idle" | "busy")
                        && self
                            .adapter_for(&agent.alias)
                            .is_ok_and(|adapter| adapter.native_turn_steering())
                );
                let (dead, resumable) = self.agent_liveness(&agent);
                j["dead"] = json!(dead);
                j["resumable"] = json!(resumable);
                // Only queue placement is a mailbox. A hosted runtime
                // intentionally has no local actor, but is not an inbox.
                let inbox = if registry::placement(&agent.provider, &agent.endpoint_kind)
                    == registry::Placement::Queue
                {
                    self.store.inbox_status(&agent.alias)?
                } else {
                    None
                };
                if let Some(inbox) = inbox {
                    j["inbox"] = inbox;
                    // CAD-251: stale-consumer evidence + owner.
                    j["inbox_health"] = self.inbox_health(&agent).unwrap_or(Value::Null);
                }
                if let Some(view) = self.stall_view(&agent.alias) {
                    view.apply(&mut j);
                }
                apply_auto_stop_view(&mut j, &agent, markers.get(&agent.alias));
                let (queued, oldest) = deliveries.get(&agent.alias).copied().unwrap_or((0, None));
                apply_delivery_view(&mut j, &agent, queued, oldest);
                if let Some(awaiting) = self.awaiting_report_view(&agent) {
                    j["awaiting_report"] = awaiting;
                }
                // CAD-325: `board: true` folds what the board read
                // per agent through `agent_show` into this one pass.
                if board && registry::has_actor(&agent.provider, &agent.endpoint_kind) {
                    j["board"] = self.board_view(&agent.alias, peer_pid)?;
                }
            }
            if scope.is_some() {
                identity::retain_scoped_agent_fields(&mut j, visible_running);
                // CAD-2323: per row, only for the agent itself or its
                // group root on its own connection (as `agent show`).
                if include_group && self.owner_read(params, peer_pid, "agent list", &agent) {
                    j["params"] = json!(agent.params);
                }
            }
            if board {
                if let Some(running) = &scoped_running {
                    j["visible_running_messages"] =
                        json!(running.get(&agent.alias).cloned().unwrap_or_default());
                }
            }
            agents.push(j);
        }
        // CAD-755: live capacity — rows neither dead nor in a
        // terminal/fenced state. Summing non-"stopped" states
        // overcounts: fenced rows are `attention`, and dead
        // rows can sit in any state.
        //
        // CAD-2215: a scoped row has neither the stored state nor
        // `dead`, so this reader's capacity is not knowable — it is
        // reported as unavailable (`null`), never as a count of the
        // rows it happens to see.
        let live = if scope.is_some() {
            Value::Null
        } else {
            json!(agents
                .iter()
                .filter(|a| {
                    a["dead"].as_bool() != Some(true)
                        && !matches!(
                            a["state"].as_str().unwrap_or_default(),
                            "stopping" | "stopped" | "attention" | "offline"
                        )
                })
                .count())
        };
        let mut profile_agents = self.store.agents()?;
        if scope.is_some() {
            let visible = agents
                .iter()
                .filter_map(|agent| agent["alias"].as_str())
                .collect::<std::collections::HashSet<_>>();
            profile_agents.retain(|candidate| visible.contains(candidate.alias.as_str()));
        }
        let profiles =
            crate::agent_settings::profile_list(&self.store, &profile_agents, scope.is_none())?;
        if private_denials.is_some() || public_principal.is_some() {
            // The scoped page is complete; a test may now commit a real
            // authority change that the reproof below must observe.
            #[cfg(any(test, feature = "test-seam"))]
            if let Some(hook) = &self.test_hooks.agent_list_selected_hook {
                hook();
            }
            let (current_scope, current_cli, current_public) =
                self.agent_read_scope(params, peer_pid, "agent list")?;
            let current_access = match current_public.as_ref() {
                Some(principal) if board && current_scope.is_some() && !principal.operator => {
                    self.member_app_access(principal)?
                }
                _ => app_explorer_rpc::MemberAppAccess::default(),
            };
            // CAD-2215: re-prove the AUTHORITY this page was built
            // under — the reader's identity and its readable project
            // set — never the whole issue→project map or the denial
            // sets. An unrelated hidden issue or private job created
            // meanwhile changes those sets without touching one row
            // this reader was shown, and refusing for it would be an
            // oracle on hidden activity. The rows this page actually
            // selected are re-proved one by one below.
            let same_projects = match (&current_scope, &scope) {
                (Some((current, _)), Some((previous, _))) => current == previous,
                (None, None) => true,
                _ => false,
            };
            let current_principal = job_events_opaque::agent_read_principal(
                self,
                params,
                peer_pid,
                current_cli.as_ref(),
                current_public.as_ref(),
                "agent list",
            )?;
            let current_denied = match &private_denials {
                Some(_) => Some(self.private_job_denials_for_read(
                    params,
                    current_cli.as_ref(),
                    current_public.as_ref(),
                    peer_pid,
                )?),
                None => None,
            };
            if !same_projects
                || current_principal != reader_principal
                || current_public != public_principal
                || current_access != member_access
                || current_denied.as_ref().map(|denied| denied.exclude_cloud)
                    != private_denials.as_ref().map(|denied| denied.exclude_cloud)
            {
                return Err(Error::rejected("agent list refused: reader access changed"));
            }
            // Only what this page shows is re-proved: every selected
            // row is still this reader's, every selected task still
            // resolves to a readable, non-private project, and every
            // emitted alias' visible running set is unchanged. Work
            // appearing on a row (or alias) this page does not show —
            // visible or hidden — moves nothing.
            for agent in &agents {
                let alias = agent["alias"]
                    .as_str()
                    .ok_or_else(|| Error::rejected("agent list scope unavailable"))?;
                if self.member_agent_row_withheld_for_relay(
                    alias,
                    params,
                    current_cli.as_ref(),
                    current_public.as_ref(),
                    peer_pid,
                )? {
                    return Err(Error::rejected("agent list refused: reader access changed"));
                }
                let tasks: Vec<&str> = agent["tasks"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter_map(Value::as_str)
                    .collect();
                if !tasks.is_empty() {
                    let bindings = self.store.task_issue_bindings(&tasks)?;
                    for task in tasks {
                        // CAD-2215: compare against the binding this row
                        // was SELECTED under, not just the current one.
                        // A task moved from issue A to readable issue B
                        // while A became private would otherwise pass and
                        // leave A in the stale `lane_issues`.
                        let selected = task_issues.get(task).and_then(Option::as_deref);
                        let current = bindings.get(task).and_then(Option::as_deref);
                        let still_visible = current == selected
                            && identity::scope_allows_issue(&current_scope, selected)
                            && current_denied
                                .as_ref()
                                .is_none_or(|denied| !denied.tasks.contains(task));
                        if !still_visible {
                            return Err(Error::rejected(
                                "agent list refused: reader access changed",
                            ));
                        }
                    }
                }
            }
            if let (Some((readable, issues)), Some(denied)) = (&current_scope, &current_denied) {
                let allowed = issues
                    .iter()
                    .filter(|(_, project)| readable.contains(*project))
                    .map(|(issue, _)| issue.as_str())
                    .collect::<Vec<_>>();
                let current_running = if app_conversations.is_empty() {
                    self.store.scoped_running_message_ids(&allowed, denied)?
                } else {
                    self.store.scoped_running_message_ids_with_conversations(
                        &allowed,
                        denied,
                        &app_conversations,
                    )?
                };
                let none: std::collections::BTreeSet<String> = Default::default();
                for agent in &agents {
                    let alias = agent["alias"].as_str().unwrap_or_default();
                    let selected = scoped_running
                        .as_ref()
                        .and_then(|running| running.get(alias));
                    if current_running.get(alias).unwrap_or(&none) != selected.unwrap_or(&none) {
                        return Err(Error::rejected("agent list refused: running work changed"));
                    }
                }
            }
        }
        let mut out = json!({"agents": agents, "live": live, "profiles": profiles});
        if scope.is_some()
            && ["public_session", "read_as", "cli_envelope"]
                .iter()
                .any(|name| params.get(*name).is_some())
        {
            out[cadence_core::board_api::READER_SCOPE_FIELD] =
                json!(cadence_core::board_api::AGENT_LIST_SCOPE_ACK);
        }
        Ok(out)
    }

    pub(super) fn rpc_agent_show(self: &Arc<Self>, params: &Value, peer_pid: u32) -> Result<Value> {
        let (scope, cli_principal, public_principal) =
            self.agent_read_scope(params, peer_pid, "agent show")?;
        let private_denials = if scope.is_some() {
            Some(self.private_job_denials_for_read(
                params,
                cli_principal.as_ref(),
                public_principal.as_ref(),
                peer_pid,
            )?)
        } else {
            None
        };
        // CAD-2215: the stable reader principal this page is built
        // for, re-derived before the response — exact verified
        // identity, never a handle spelling or a request claim.
        let reader_principal = if private_denials.is_some() || public_principal.is_some() {
            job_events_opaque::agent_read_principal(
                self,
                params,
                peer_pid,
                cli_principal.as_ref(),
                public_principal.as_ref(),
                "agent show",
            )?
        } else {
            None
        };
        let alias = self.resolve_alias(required_str(params, "alias")?)?;
        if self.member_agent_row_withheld_for_relay(
            &alias,
            params,
            cli_principal.as_ref(),
            public_principal.as_ref(),
            peer_pid,
        )? {
            return Err(Error::rejected("Unknown managed agent"));
        }
        let agent = self.store.agent(&alias)?;
        // CAD-1853 review: this projection serialises the alias'
        // messages (cloud requests and their reply text), so it takes
        // the same source/owner decision as the dedicated cloud read:
        // current READ authority for the caller's own source, and
        // only that source's messages.
        let mut projection = self.admit_cloud_projection(&alias, peer_pid, "agent show")?;
        let include_profile_instructions = match params.get("include_profile_instructions") {
            None | Some(Value::Null) => false,
            Some(Value::Bool(include)) => *include,
            Some(_) => {
                return Err(Error::rejected(
                    "include_profile_instructions must be a boolean",
                ))
            }
        };
        let profile_snapshot = include_profile_instructions
            && agent
                .params
                .as_ref()
                .and_then(|params| params.get("profile"))
                .and_then(Value::as_str)
                .is_some();
        // CAD-1752: a catalogue agent's stored job (a hire without a
        // profile) has its own flag, so `include_profile_instructions`
        // keeps exactly its meaning. Same caller rule as a profile's.
        let include_catalogue_instructions = match params.get("include_catalogue_instructions") {
            None | Some(Value::Null) => false,
            Some(Value::Bool(include)) => *include,
            Some(_) => {
                return Err(Error::rejected(
                    "include_catalogue_instructions must be a boolean",
                ))
            }
        };
        let catalogue_snapshot = include_catalogue_instructions
            && crate::agent_roles::is_catalogue_hire(agent.params.as_ref())
            && agent
                .params
                .as_ref()
                .is_some_and(|params| params.get("profile").is_none());
        if profile_snapshot || catalogue_snapshot {
            self.authorize_agent_mutation(
                params,
                peer_pid,
                "profile launch instructions",
                &agent,
                AgentMutation::SelfService,
            )?;
        }
        // CAD-2323: the launch/join poll (`briefing::launch_poll_read`)
        // asks for the stored `state` and `endpoint` it waits on.
        let include_launch_state = match params.get("include_launch_state") {
            None | Some(Value::Null) => false,
            Some(Value::Bool(include)) => *include,
            Some(_) => return Err(Error::rejected("include_launch_state must be a boolean")),
        };
        let briefing_fields = include_profile_instructions || include_catalogue_instructions;
        // CAD-2310: the briefing read (`briefing::briefing_read`) by
        // the agent itself or its group root keeps what the briefing
        // is built from past the scoped filter below; CAD-2323: the
        // launch poll keeps its state and endpoint. Each flag keeps
        // only its own fields.
        let owner_read = scope.is_some()
            && (briefing_fields || include_launch_state)
            && self.owner_read(params, peer_pid, "agent show", &agent);
        // CAD-879: absent `limit`/`since` keeps the full history
        // (the board and in-process consumers rely on it); the
        // CLI sends them to bound what an agent reads.
        let limit = match params.get("limit") {
            None | Some(Value::Null) => None,
            Some(v) => Some(
                v.as_u64()
                    .ok_or_else(|| Error::rejected("limit must be a non-negative integer"))?,
            ),
        };
        let since = {
            match params.get("since") {
                Some(Value::String(s)) => Some(s.clone()),
                Some(Value::Number(n)) => Some(n.to_string()),
                Some(Value::Null) | None => None,
                Some(_) => return Err(Error::rejected("since must be a string or number")),
            }
        };
        let mut omitted: Option<usize> = None;
        let messages = if params.get("active_only").and_then(Value::as_bool) == Some(true) {
            self.store.active_messages(&alias)?
        } else if limit.is_some() || since.is_some() {
            let allowed_issues = scope.as_ref().map(|(readable, issues)| {
                issues
                    .iter()
                    .filter(|(_, project)| readable.contains(*project))
                    .map(|(issue, _)| issue.as_str())
                    .collect::<Vec<_>>()
            });
            let (rows, left_out) = self.store.messages_window(
                &alias,
                limit.map(|n| n as usize),
                since.as_deref(),
                allowed_issues.as_deref(),
                private_denials.as_ref().map(|denied| &denied.tasks),
                private_denials.as_ref().map(|denied| &denied.issues),
                private_denials
                    .as_ref()
                    .is_some_and(|denied| denied.exclude_cloud),
            )?;
            omitted = Some(left_out);
            rows
        } else {
            self.store.messages(&alias)?
        };
        // This read observes rows, then projects them: anything the
        // admission snapshot does not cover — a routed cloud result
        // that resolved since, or mail that arrived meanwhile — is
        // outside what authority was proven for, so re-resolve the
        // page once before deciding. Only rows the fresh admission
        // names are projected; the rest is withheld, never rendered
        // as ordinary.
        if projection.needs_readmission(
            &self.store,
            messages.iter().map(|message| message.id.as_str()),
        )? {
            projection = self.admit_cloud_projection(&alias, peer_pid, "agent show")?;
        }
        let messages = projection.messages(&self.store, messages)?;
        let messages = if scope.is_some() {
            let task_ids = messages
                .iter()
                .filter_map(|message| message.task_id.as_deref())
                .collect::<Vec<_>>();
            let task_issues = self.store.task_issue_bindings(&task_ids)?;
            messages
                .into_iter()
                .filter(|message| {
                    identity::scope_allows_message(&scope, message, &task_issues)
                        && private_denials
                            .as_ref()
                            .is_none_or(|denied| !denied.hides_message(message))
                        && private_denials.as_ref().is_none_or(|denied| {
                            !denied.exclude_cloud || projection.member_ordinary_message(&message.id)
                        })
                })
                .collect::<Vec<_>>()
        } else {
            messages
        };
        // CAD-2215: this reader's own running rows — the only work
        // whose occupancy it may be told about (see
        // `retain_scoped_agent_fields`). Derived from the page it was
        // just handed, so the row's status and its messages cannot
        // disagree.
        let visible_running: std::collections::BTreeSet<String> = if scope.is_some() {
            messages
                .iter()
                .filter(|message| message.state == "running")
                .map(|message| message.id.clone())
                .collect()
        } else {
            std::collections::BTreeSet::new()
        };
        let mut agent_json = agent.to_json();
        // CAD-1752: the project of the task this agent is running
        // (else its cwd's); the briefing's memory section reads it.
        // CAD-2215: that derivation reads raw running/queued work, so a
        // scoped reader is never told it — hidden work would otherwise
        // make the readable cwd fallback disappear from the row.
        if scope.is_none() {
            agent_json["turn_project"] = json!(self.turn_project(&agent).map(|turn| turn.key));
            let loaded = if matches!(agent.state.as_str(), "idle" | "busy") {
                self.loaded_skills
                    .lock()
                    .unwrap()
                    .get(&agent.alias)
                    .cloned()
            } else {
                None
            };
            agent_json["loaded_skills"] = json!(loaded);
        }
        agent_json["capabilities"] =
            registry::capabilities_json(&agent.provider, &agent.endpoint_kind);
        // CAD-1853: a cloud agent's truthful projection. Its remote
        // identity, runtime, model label, capability ceiling and
        // canonical Threads links are distinct from local runtime
        // capabilities; `agent show` never invents a remote PID,
        // read receipt, stop or execution authority.
        if agent.provider == crate::cloud_agent::PROVIDER {
            let rows = self.store.cloud_agents_for_alias(&agent.alias)?;
            let mut views = Vec::new();
            for row in &rows {
                views.push(crate::cloud_agent::agent_view(&self.store, row)?);
            }
            agent_json["cloud_agents"] = json!(views);
            // Truthful placement/endpoint: a cloud agent has no local
            // process and no inbox; the daemon field must not imply
            // either just because the adapter registry is unknown.
            agent_json["placement"] = json!("cloud");
            agent_json["endpoint"] = Value::Null;
            agent_json["pid"] = Value::Null;
            agent_json["pid_start"] = Value::Null;
        }
        agent_json["native_turn_steering_enabled"] = json!(
            agent.enabled
                && matches!(agent.state.as_str(), "idle" | "busy")
                && self
                    .adapter_for(&agent.alias)
                    .is_ok_and(|adapter| adapter.native_turn_steering())
        );
        let (dead, resumable) = self.agent_liveness(&agent);
        agent_json["dead"] = json!(dead);
        agent_json["resumable"] = json!(resumable);
        if let Some(view) = self.stall_view(&alias) {
            view.apply(&mut agent_json);
        }
        let marker = self.store.last_event_of(&alias, AUTO_STOP_MARKER_KINDS)?;
        apply_auto_stop_view(&mut agent_json, &agent, marker.as_ref());
        let active = self.store.active_messages(&alias)?;
        let waiting: Vec<_> = active
            .into_iter()
            .filter(|message| message.state != "running")
            .collect();
        let queued = waiting.len() as i64;
        let oldest = waiting.iter().map(|m| m.created).reduce(f64::min);
        apply_delivery_view(&mut agent_json, &agent, queued, oldest);
        if let Some(awaiting) = self.awaiting_report_view(&agent) {
            agent_json["awaiting_report"] = awaiting;
        }
        if agent.endpoint_kind == "pty" {
            self.pty_lane_facts(&agent, &mut agent_json);
        }
        // In split mode the operator copy remains private in
        // state; the agent receives a separate copy inside its
        // lane, written by the drop helper after briefing.
        if registry::has_actor(&agent.provider, &agent.endpoint_kind) {
            let file = client::briefing_path(
                &self.state_dir,
                agent.params.as_ref().unwrap_or(&Value::Null),
                &agent.alias,
            );
            let exposed = if self.agent_uid.is_some() && agent.endpoint_kind == "pty" {
                client::lane_briefing_path(
                    std::path::Path::new(&agent.cwd),
                    agent.params.as_ref().unwrap_or(&Value::Null),
                    &agent.alias,
                )
            } else {
                file.clone()
            };
            let helper = (self.agent_uid.is_some() && agent.endpoint_kind == "pty")
                .then(|| adapter::pty::agent_exec_path(&self.state_dir, &self.provider_env));
            if adapter::pty::briefing_available(&file, &exposed, helper.as_deref()) {
                agent_json["briefing"] = json!(exposed);
            } else {
                agent_json["briefing"] = Value::Null;
                agent_json["briefing_missing"] = json!(exposed);
            }
        }
        // CAD-556: the emitted Landlock policy for a confined
        // Pi-family worker — recomputed from the same inputs `open`
        // uses, like `master confinement` prints the master's.
        // `confined` reports the launch intent on every family row
        // so `agent show` answers "is it sandboxed" without parsing
        // the argv.
        if crate::adapter::registry::pi_family_managed(&agent.provider, &agent.endpoint_kind) {
            if crate::master::is_master(&agent.alias) {
                agent_json["confined"] = json!(crate::master::is_confined(
                    agent.params.as_ref(),
                    crate::confine::available().is_ok()
                ));
            } else {
                let confined = adapter::pi::worker_confined(&agent);
                agent_json["confined"] = json!(confined);
                if confined {
                    // The policy must be built with the environment
                    // the adapter would launch with (omp's own
                    // program), not the daemon's defaults.
                    let env = adapter::provider_env_for(&agent.provider, &self.provider_env);
                    let (_exe, policy) =
                        adapter::pi::pi_worker_confinement(&env, &self.state_dir, &agent);
                    agent_json["confinement"] = json!({"read": policy.read, "write": policy.write});
                }
            }
        }
        if scope.is_some() {
            // The row's own values, so a cloud agent's null endpoint
            // stays null.
            let launch_state = (owner_read && include_launch_state)
                .then(|| (agent_json["state"].clone(), agent_json["endpoint"].clone()));
            identity::retain_scoped_agent_fields(&mut agent_json, Some(&visible_running));
            if owner_read && briefing_fields {
                agent_json["params"] = json!(agent.params);
                agent_json["cwd"] = json!(agent.cwd);
            }
            if let Some((state, endpoint)) = launch_state {
                agent_json["state"] = state;
                agent_json["endpoint"] = endpoint;
            }
        }
        // After the scoped filter, so a job the caller rule admitted
        // is not stripped (CAD-2310); a relayed reader still never
        // gets it.
        if (profile_snapshot || catalogue_snapshot) && (scope.is_none() || owner_read) {
            agent_json["instructions"] = json!(agent.instructions);
        }
        let projected_messages = messages
            .iter()
            .map(|message| identity::message_json_for_scope(message, &scope))
            .collect::<Vec<_>>();
        let mut out = json!({
            "agent": agent_json,
            "messages": projected_messages,
        });
        if scope.is_none() {
            out["event_cursor"] = json!(self.store.event_cursor(&alias)?);
            out["queued"] = json!(self.store.queued_count(&alias)?);
            out["inbox"] = json!(self.store.inbox_status(&alias)?);
            out["unknown"] = json!(self.store.unknown_messages(&alias)?.len());
        }
        if scope.is_none() {
            if let Some(reason) = &projection.withheld {
                out["cloud_withheld"] = json!(reason);
            }
        }
        // Exact stored task semantics for a reported-dispatch retry.
        // Same read authority as this alias's existing event history;
        // return no source body and never recapture a source file.
        if let Some(mid) = optional_str(params, "context_message") {
            let visible = if scope.is_none() {
                true
            } else if let Some(message) = self.store.message(mid)? {
                let task_ids = message.task_id.as_deref().into_iter().collect::<Vec<_>>();
                let task_issues = self.store.task_issue_bindings(&task_ids)?;
                if projection.needs_readmission(&self.store, std::iter::once(mid))? {
                    projection = self.admit_cloud_projection(&alias, peer_pid, "agent show")?;
                }
                message.alias == alias
                    && identity::scope_allows_message(&scope, &message, &task_issues)
                    && private_denials
                        .as_ref()
                        .is_none_or(|denied| !denied.hides_message(&message))
                    && !projection.messages(&self.store, vec![message])?.is_empty()
                    && private_denials.as_ref().is_none_or(|denied| {
                        !denied.exclude_cloud || projection.member_ordinary_message(mid)
                    })
            } else {
                false
            };
            let pin = if visible {
                self.store.context_pin(&alias, mid)?
            } else {
                None
            };
            let contract = pin.and_then(|mut pin| {
                let manifest: crate::context_pack::Manifest =
                    serde_json::from_value(pin.get_mut("manifest")?.take()).ok()?;
                (manifest.schema == crate::context_pack::SCHEMA
                    && pin["message"].as_str() == Some(mid)
                    && pin["task"].as_str() == Some(manifest.task.task.as_str())
                    && pin["project"].as_str() == Some(manifest.project.as_str())
                    && pin["task_revision"].as_str() == Some(manifest.task.revision.as_str())
                    && scope
                        .as_ref()
                        .is_none_or(|(readable, _)| readable.contains(&manifest.project))
                    && manifest.task.task == manifest.task.issue)
                    .then(|| manifest.task.semantic_digest())
            });
            out["context_contract_digest"] = json!(contract);
        }
        // CAD-1752: the agent page's figures, only when asked.
        if scope.is_none() && params.get("include_stats").and_then(Value::as_bool) == Some(true) {
            out["stats"] = self.store.agent_stats(&alias)?;
        }
        // CAD-1221: this alias's non-terminal tasks and their
        // job's issue, in one agent-scoped join. The board's
        // detail reads it instead of the fleet's agent and job lists.
        out["task_bindings"] = json!(self
            .store
            .assignee_tasks_bound(&alias)?
            .iter()
            .filter(|b| identity::scope_allows_issue(&scope, b.issue.as_deref())
                && private_denials
                    .as_ref()
                    .is_none_or(|denied| !denied.tasks.contains(&b.task.id)))
            .map(|b| json!({
                "id": b.task.id, "job": b.task.job_id, "title": b.task.title,
                "state": b.task.state, "issue": b.issue,
                "job_title": b.job_title, "job_state": b.job_state,
            }))
            .collect::<Vec<_>>());
        // CAD-879: how many older rows a `limit`/`since` read
        // left out; absent when the history was not windowed.
        if let (None, Some(n)) = (&scope, omitted) {
            out["messages_omitted"] = json!(n);
        }
        if private_denials.is_some() || public_principal.is_some() {
            // The scoped page is complete; a test may now commit a real
            // authority change that the reproof below must observe.
            #[cfg(any(test, feature = "test-seam"))]
            if let Some(hook) = &self.test_hooks.agent_show_selected_hook {
                hook(&alias);
            }
            let (current_scope, current_cli, current_public) =
                self.agent_read_scope(params, peer_pid, "agent show")?;
            // CAD-2215: the same stable-authority rule as `agent list`
            // — reader identity and readable project set, never the
            // whole issue map or denial sets — plus a re-proof of
            // exactly the page this response carries.
            let same_projects = match (&current_scope, &scope) {
                (Some((current, _)), Some((previous, _))) => current == previous,
                (None, None) => true,
                _ => false,
            };
            let current_principal = job_events_opaque::agent_read_principal(
                self,
                params,
                peer_pid,
                current_cli.as_ref(),
                current_public.as_ref(),
                "agent show",
            )?;
            let current_denied = match &private_denials {
                Some(_) => Some(self.private_job_denials_for_read(
                    params,
                    current_cli.as_ref(),
                    current_public.as_ref(),
                    peer_pid,
                )?),
                None => None,
            };
            if !same_projects
                || current_principal != reader_principal
                || current_public != public_principal
                || current_denied.as_ref().map(|denied| denied.exclude_cloud)
                    != private_denials.as_ref().map(|denied| denied.exclude_cloud)
                || self.member_agent_row_withheld_for_relay(
                    &alias,
                    params,
                    current_cli.as_ref(),
                    current_public.as_ref(),
                    peer_pid,
                )?
            {
                return Err(Error::rejected("agent show refused: reader access changed"));
            }
            // Re-prove what this response returns, never the cloud
            // operation set: every selected message must still be
            // readable and un-denied under the current authority, and
            // every selected task binding must still resolve to a
            // readable, non-private project. A hidden message or task
            // inserted meanwhile was never selected, so it revokes
            // nothing.
            let task_ids: Vec<&str> = messages
                .iter()
                .filter_map(|message| message.task_id.as_deref())
                .collect();
            let bindings = self.store.task_issue_bindings(&task_ids)?;
            for message in &messages {
                let still_visible =
                    identity::scope_allows_message(&current_scope, message, &bindings)
                        && current_denied
                            .as_ref()
                            .is_none_or(|denied| !denied.hides_message(message));
                if !still_visible {
                    return Err(Error::rejected("agent show refused: reader access changed"));
                }
            }
            // A selected task's row carries its job and issue: re-read
            // the alias' CURRENT bindings and require each selected
            // task to still resolve to the same job and issue. A task
            // that moved to a hidden project — with no selected
            // message to catch it — therefore refuses, and no full-map
            // comparison is involved.
            let selected_bindings = out["task_bindings"]
                .as_array()
                .filter(|rows| !rows.is_empty())
                .map(|_| self.store.assignee_tasks_bound(&alias))
                .transpose()?
                .unwrap_or_default();
            for binding in out["task_bindings"].as_array().into_iter().flatten() {
                let task = binding["id"].as_str().unwrap_or_default();
                let job = binding["job"].as_str();
                let issue = binding["issue"].as_str();
                let same_binding = selected_bindings
                    .iter()
                    .find(|current| current.task.id == task)
                    .is_some_and(|current| {
                        Some(current.task.job_id.as_str()) == job
                            && current.issue.as_deref() == issue
                    });
                let still_visible = same_binding
                    && identity::scope_allows_issue(&current_scope, issue)
                    && current_denied
                        .as_ref()
                        .is_none_or(|denied| !denied.tasks.contains(task));
                if !still_visible {
                    return Err(Error::rejected("agent show refused: reader access changed"));
                }
            }
            if current_scope.is_some() {
                // The page was projected under the cloud admission
                // taken when the read began. A fresh admission must
                // still admit every returned row with at least the
                // content the page carries: an unadmitted row, or a
                // Full→Request downgrade of a shown result/error,
                // refuses. Nothing is copied — the predicate reads the
                // same rule `messages()` applies.
                let admitted = self.admit_cloud_projection(&alias, peer_pid, "agent show")?;
                for kept in &messages {
                    if !admitted.admits_projected_row(kept) {
                        return Err(Error::rejected("agent show refused: reader access changed"));
                    }
                }
                // The digest path may name a message outside the
                // selected page; re-prove that pin's authority too.
                if out["context_contract_digest"].as_str().is_some() {
                    let mid = optional_str(params, "context_message").unwrap_or_default();
                    let Some(message) = self.store.message(mid)? else {
                        return Err(Error::rejected("agent show refused: reader access changed"));
                    };
                    let task_ids = message.task_id.as_deref().into_iter().collect::<Vec<_>>();
                    let bindings = self.store.task_issue_bindings(&task_ids)?;
                    let pin_project = self
                        .store
                        .context_pin(&alias, mid)?
                        .and_then(|pin| pin["project"].as_str().map(str::to_string));
                    let pin_readable = pin_project.is_some_and(|project| {
                        current_scope
                            .as_ref()
                            .is_none_or(|(readable, _)| readable.contains(&project))
                    });
                    let still_visible = message.alias == alias
                        && identity::scope_allows_message(&current_scope, &message, &bindings)
                        && current_denied.as_ref().is_none_or(|denied| {
                            !denied.hides_message(&message)
                                && (!denied.exclude_cloud
                                    || admitted.member_ordinary_message(&message.id))
                        })
                        && admitted.admits_row(&message.id)
                        && pin_readable;
                    if !still_visible {
                        return Err(Error::rejected("agent show refused: reader access changed"));
                    }
                }
            }
        }
        if scope.is_some()
            && ["public_session", "read_as", "cli_envelope"]
                .iter()
                .any(|name| params.get(*name).is_some())
        {
            out[cadence_core::board_api::READER_SCOPE_FIELD] =
                json!(cadence_core::board_api::AGENT_SHOW_SCOPE_ACK);
        }
        Ok(out)
    }
}
