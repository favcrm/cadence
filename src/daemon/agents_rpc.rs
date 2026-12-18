//! CAD-534: `cadence daemon` agents RPC handlers — moved verbatim from src/daemon.rs.

use super::*;

#[path = "agents_rpc/lifecycle.rs"]
mod lifecycle;

impl Shared {
    pub(super) fn rpc_register(self: &Arc<Self>, params: &Value, peer_pid: u32) -> Result<Value> {
        let alias = required_str(params, "alias")?;
        crate::agent_settings::refuse_profile_alias(&self.store, alias)?;
        let provider = required_str(params, "provider")?;
        let endpoint =
            optional_str(params, "endpoint_kind").unwrap_or(registry::DEFAULT_ENDPOINT_KIND);
        let role = optional_str(params, "role").unwrap_or("worker");
        registry::refuse_reviewer_pane(provider, endpoint, role)?;
        let caller_team_role = optional_text(params, "team_role")?;
        let model_policy = optional_text(params, "model_policy")?;
        let cwd = optional_str(params, "cwd");
        let sandbox = optional_str(params, "sandbox").unwrap_or("read-only");
        let caller_instructions = optional_str(params, "instructions");
        let agent_params = optional_str(params, "params");
        if registry::is_inbox_kind(endpoint) != registry::is_inbox_provider(provider) {
            return Err(Error::rejected(
                "Provider 'inbox' and endpoint kind 'inbox' must be used together",
            ));
        }
        // `cadence inbox ack <alias>` is the consume verb: an inbox
        // literally named 'ack' would be unreachable through the CLI.
        if registry::is_inbox_kind(endpoint) && alias == "ack" {
            return Err(Error::rejected(
                "the alias 'ack' is reserved for `cadence inbox ack` — \
                 pick another name for the inbox",
            ));
        }
        // A mailbox never runs a process — its cwd is bookkeeping only,
        // so direct socket callers may omit it (the CLI defaults cwd).
        let cwd = match (cwd, endpoint) {
            (Some(cwd), _) => std::fs::canonicalize(cwd)
                .map_err(|_| Error::rejected("Working directory must exist"))?,
            (None, e) if !registry::has_actor(provider, e) => self.state_dir.clone(),
            (None, _) => return Err(Error::rejected("Missing 'cwd'")),
        };
        // Enumerated launch params are validated at the door — a bad
        // value rejected here never lands on the agent row to be
        // replayed into a provider argv on every resume.
        let mut parsed = match agent_params {
            Some(raw) => {
                let parsed: Value = serde_json::from_str(raw)
                    .map_err(|_| Error::rejected("'params' must be a JSON object"))?;
                registry::validate_launch_params(provider, endpoint, &parsed)?;
                parsed
            }
            None => Value::Null,
        };
        // The launch workdir (and so a confined agent's grant) is the
        // daemon's to set when it relaunches for a ticket, never a caller's.
        if parsed.get("launch_workdir").is_some() {
            return Err(Error::rejected(
                "params 'launch_workdir' is set by the daemon, not the caller",
            ));
        }
        for key in ["cadence_auth_dir", "omp_review_role"] {
            if parsed.get(key).is_some() {
                return Err(Error::rejected(format!(
                    "params '{key}' is set by the daemon, not the caller"
                )));
            }
        }
        let mut defaulted = false;
        // CAD-556: `pm.yaml [host] confine_pi_workers` is the pm-level
        // default a bare `join … pi` picks up — an explicit `confine`
        // param (`--confine`/`--no-confine`, or a caller's own params)
        // always wins. A [host] table that cannot be parsed refuses
        // the register rather than silently landing unconfined.
        let requested_profile = optional_str(params, "profile");
        if requested_profile.is_none()
            && ["profile", "profile_digest", "profile_revision"]
                .iter()
                .any(|key| parsed.get(*key).is_some())
        {
            return Err(Error::rejected(
                "profile provenance is assigned from the settings row, not the caller",
            ));
        }
        if requested_profile.is_some() && caller_instructions.is_some() {
            return Err(Error::rejected(
                "profile and instructions are mutually exclusive",
            ));
        }
        let mut profile_job: Option<String> = None;
        let mut profile_team: Option<String> = None;
        for key in ["profile", "profile_revision", "profile_digest"] {
            if parsed.get(key).is_some() {
                return Err(Error::rejected(
                    "profile provenance is taken from the settings row, not caller params",
                ));
            }
        }
        if let Some(profile_id) = requested_profile {
            // Join sends the profile id and, when briefing, FilesAndMessage.
            // It does not put a bootstrap flag in params. Only an instructions
            // file or an explicit skip conflicts with the saved profile body.
            if parsed.get("instructions_file").is_some()
                || parsed.get("instructions").is_some()
                || parsed.get("no_bootstrap").and_then(Value::as_bool) == Some(true)
            {
                return Err(Error::rejected(
                    "a profile launch cannot combine an instructions file or skip bootstrap",
                ));
            }
            let requested_model = parsed
                .get("model")
                .and_then(Value::as_str)
                .filter(|model| !model.is_empty());
            let provider_default = model_policy == Some("provider_default");
            let explicit_model = requested_model.is_some() || provider_default;
            let launched = crate::agent_settings::launch_profile(
                &self.store,
                profile_id,
                provider,
                endpoint,
                requested_model,
                provider_default,
            )?;
            let mut obj = match parsed {
                Value::Object(obj) => obj,
                _ => serde_json::Map::new(),
            };
            obj.insert("profile".to_string(), json!(launched.id));
            obj.insert("profile_revision".to_string(), json!(launched.revision));
            obj.insert("profile_digest".to_string(), json!(launched.digest));
            obj.remove("instructions");
            if !explicit_model
                && launched.model != "inherit"
                && registry::supports_model(provider, endpoint)
            {
                obj.insert("model".to_string(), json!(launched.model));
            }
            parsed = Value::Object(obj);
            profile_job = Some(launched.job);
            profile_team = Some(launched.role);
        }
        let team_role = if let Some(profile_role) = profile_team.as_deref() {
            if !crate::model_defaults::canonical_team_role(profile_role) {
                return Err(Error::rejected(
                    "profile role is a team-role lookup, not runtime authority, and it is not a team role",
                ));
            }
            if let Some(caller) = caller_team_role {
                let normalized = crate::model_defaults::normalize_team_role(caller)?;
                if normalized != profile_role {
                    return Err(Error::rejected(
                        "profile role is the team-role lookup and does not match the requested team role",
                    ));
                }
            }
            Some(profile_role)
        } else {
            caller_team_role
        };
        let instructions = profile_job.as_deref().or(caller_instructions);
        defaulted |= requested_profile.is_some();
        let pm_dir = self.pm_dir().ok().filter(|d| d.is_dir());
        // The host default `confine_pi_workers` is the Pi adapter's policy, so
        // every managed Pi-family worker (pi, omp) obeys it — a family
        // registration must never launch unconfined by name mismatch.
        if crate::adapter::registry::pi_family_managed(provider, endpoint)
            && parsed.get("confine").is_none()
        {
            if let Some(pm_dir) = &pm_dir {
                let overrides =
                    crate::doctor::host::read_host_overrides(pm_dir).map_err(Error::rejected)?;
                if overrides.and_then(|o| o.confine_pi_workers) == Some(true) {
                    let mut obj = parsed.as_object().cloned().unwrap_or_default();
                    obj.insert("confine".to_string(), json!(true));
                    parsed = Value::Object(obj);
                    defaulted = true;
                }
            }
        }
        // Only re-serialize when the default actually changed the set —
        // the caller's raw `params` string is stored verbatim otherwise.
        let defaulted_params;
        let agent_params = if defaulted {
            defaulted_params = serde_json::to_string(&parsed)
                .map_err(|e| Error::internal(format!("params reserialize: {e}")))?;
            Some(defaulted_params.as_str())
        } else {
            agent_params
        };
        // CAD-559: a pi agent registers with its launch model already
        // decided — explicit `--model`, else whatever `model_defaults`
        // resolves (role/provider entries; `provider_default` leaves the
        // slot empty for pi), else `[pi].models.default.worker`, else
        // refuse. Whatever lands must be on `[pi].models.allow`; the
        // adapter re-checks the stored value at every open. The gate
        // sees the EFFECTIVE params — a [host]-defaulted `confine`
        // survives into the stored row.
        let mut pi_params: Option<String> = None;
        let mut pi_selection: Option<Value> = None;
        let parsed = if crate::adapter::registry::pi_family_managed(provider, endpoint) {
            // `provider_default` means "whatever the provider picks" —
            // the exact silent fallback this gate removes, so pi
            // refuses it outright rather than collide downstream.
            if crate::model_defaults::parse_model_policy(model_policy)?
                == crate::model_defaults::ModelPolicy::ProviderDefault
            {
                return Err(Error::rejected(
                    "pi has no provider default — pass --model <provider/id> or \
                     set the Pi role default in Settings > Agents (CAD-559)",
                ));
            }
            let defaults = self.store.model_defaults()?;
            let resolved = crate::model_defaults::resolve(crate::model_defaults::ResolveRequest {
                provider,
                endpoint_kind: endpoint,
                runtime_role: role,
                team_role,
                model_policy,
                params: agent_params,
                config: &defaults.config,
                revision: defaults.revision,
            })?;
            let picked = resolved
                .model_selection
                .as_ref()
                .and_then(|sel| sel.get("model"))
                .and_then(Value::as_str)
                .map(str::to_string);
            if resolved.model_selection.is_none() {
                // An endpoint that cannot carry a model (inbox) has no
                // launch model to gate.
                parsed
            } else {
                // No tracker dir means no policy — an absent `[pi]`
                // allows nothing either way.
                let policy = self.stored_pi_policy()?;
                // CAD-575: the allowlist the gate checks is the role's
                // own when pm.yaml carries one (master_allow /
                // worker_allow), else `allow`.
                let role_key = if crate::master::is_master(alias) {
                    "master"
                } else {
                    "worker"
                };
                match picked {
                    // The defaults layer resolved a model — run the
                    // gate on it and pass the caller's params through
                    // so `register_agent` re-derives that provenance
                    // (explicit, role_default, provider_baseline)
                    // instead of naming it explicit.
                    Some(model) => {
                        crate::pi_policy::require_allowed(policy.as_ref(), role_key, &model)?;
                        crate::adapter::pi::refuse_confined_devin(
                            alias,
                            parsed.get("confine").and_then(Value::as_bool) == Some(true)
                                && role_key == "worker",
                            &model,
                        )?;
                        parsed
                    }
                    // Nothing resolved — `[pi].models.default` fills
                    // the slot. The row stores the launch model (the
                    // adapter replays params at open) and the
                    // provenance names the operator's policy, not a
                    // caller flag.
                    None => {
                        let model =
                            crate::pi_policy::resolve_model(policy.as_ref(), role_key, None)?;
                        crate::adapter::pi::refuse_confined_devin(
                            alias,
                            parsed.get("confine").and_then(Value::as_bool) == Some(true)
                                && role_key == "worker",
                            &model,
                        )?;
                        let mut merged = match resolved.params.as_deref() {
                            Some(raw) => serde_json::from_str::<Value>(raw)?
                                .as_object()
                                .cloned()
                                .unwrap_or_default(),
                            None => serde_json::Map::new(),
                        };
                        merged.insert("model".to_string(), json!(model));
                        let text = Value::Object(merged).to_string();
                        pi_params = Some(text.clone());
                        pi_selection = Some(crate::model_defaults::pi_policy_default_selection(
                            resolved.team_role.as_deref().unwrap_or(role),
                            &model,
                        ));
                        serde_json::from_str::<Value>(&text)?
                    }
                }
            }
        } else {
            parsed
        };
        self.authorize_register(alias, &parsed, peer_pid)?;
        let registered = self.store.register_agent(&crate::store::NewAgent {
            alias,
            provider,
            endpoint_kind: endpoint,
            role,
            cwd: &cwd.to_string_lossy(),
            sandbox,
            instructions,
            params: pi_params.as_deref().or(agent_params),
            team_role,
            model_policy,
        });
        registered?;
        // CAD-559: when `[pi].models.default` filled the launch model,
        // `register_agent` labeled it `explicit` — restamp the real
        // provenance before the row can be read or launched.
        if let Some(selection) = &pi_selection {
            self.store.set_model_selection(alias, selection)?;
        }
        // A mailbox has no actor — it is `idle` with its pseudo-endpoint
        // from registration and simply accrues queued messages.
        if !registry::has_actor(provider, endpoint) {
            return Ok(json!({
                "alias": alias, "state": "idle", "provider": provider,
                "endpoint": format!("inbox://{alias}"),
            }));
        }
        self.launch_actor(alias)?;
        Ok(json!({"alias": alias, "state": "starting", "provider": provider}))
    }

    /// CAD-1752: `cadence agent instructions` — replace an agent's
    /// standing instructions. Operator only, by the connection: an agent
    /// (the target itself and its PM included) is refused, so this is
    /// stricter than `agent set`'s `authorize_agent_mutation`.
    pub(super) fn rpc_instructions_set(
        self: &Arc<Self>,
        params: &Value,
        peer_pid: u32,
    ) -> Result<Value> {
        self.operator_connection_on_agent("agent instructions", params, peer_pid)?;
        let alias = self.resolve_alias(required_str(params, "alias")?)?;
        let text = required_str(params, "instructions")?;
        if crate::master::is_master(&alias) {
            return Err(Error::rejected(
                "the master's instructions are its SOUL and AGENT files, not this verb",
            ));
        }
        let agent = self.store.agent(&alias)?;
        if agent
            .params
            .as_ref()
            .is_some_and(|p| p.get("profile").is_some())
        {
            return Err(Error::rejected(
                "a profile agent's job comes from its settings profile, not from instructions",
            ));
        }
        let audit = json!({"by": "operator", "by_kind": "operator", "caller_pid": peer_pid});
        let (old, new) = self.store.set_instructions_by(&alias, text, &audit)?;
        // `applies` here is what the DAEMON alone does: only codex and Devin
        // cloud read the stored row, and only when a session opens
        // (`next_launch`); every other provider is `not_delivered` by this RPC.
        // The CLI verb and the board route then rewrite the agent's briefing and
        // queue a re-read notice (`briefing::deliver_job_update`) and, on
        // success, report `next_turn` instead - the two-step split is
        // deliberate, so the raw RPC never promises what only a wrapper does.
        // Nothing here restarts the agent.
        let applies = match (agent.provider.as_str(), agent.endpoint_kind.as_str()) {
            ("codex", _) | ("devin", "cloud") => "next_launch",
            _ => "not_delivered",
        };
        Ok(json!({
            "alias": alias, "state": "updated", "applies": applies,
            "old_sha256": old, "new_sha256": new,
        }))
    }

    /// CAD-2092: replace an agent's per-agent bundled skill allowlist
    /// (`params.skills`). Operator only, by connection — no agent (neither
    /// the target nor its PM) may change its own skills. Never restarts a
    /// running session; changes apply on the next launch.
    pub(super) fn rpc_skills_set(self: &Arc<Self>, params: &Value, peer_pid: u32) -> Result<Value> {
        self.operator_connection_on_agent("agent skills", params, peer_pid)?;
        let alias = self.resolve_alias(required_str(params, "alias")?)?;
        if crate::master::is_master(&alias) {
            return Err(Error::rejected(
                "the master's skills are fixed by its runtime posture",
            ));
        }
        let raw = params
            .get("skills")
            .ok_or_else(|| Error::rejected("missing 'skills' array"))?;
        let agent = self.store.agent(&alias)?;
        if !registry::supports_per_agent_skills(&agent.provider, &agent.endpoint_kind) {
            return Err(Error::rejected(format!(
                "per-agent skills are only enforced on managed Pi/OMP runtimes, not {}/{}",
                agent.provider, agent.endpoint_kind
            )));
        }
        let selected = crate::skill::validate_skills_param(raw)?;
        let audit = json!({"by": "operator", "by_kind": "operator", "caller_pid": peer_pid});
        self.store
            .set_params_by(&alias, &json!({"skills": selected}), &audit)?;
        self.wake();
        Ok(json!({
            "alias": alias,
            "state": "updated",
            "applies": "next_launch",
            "skills": selected,
        }))
    }

    /// CAD-2092: replace an agent's disabled built-in tools list
    /// (`params.disabled_tools`). Operator only, by connection — no agent
    /// may change its own tools. Required `cadence` cannot be turned off.
    /// Never restarts a running session; changes apply on the next launch.
    pub(super) fn rpc_tools_set(self: &Arc<Self>, params: &Value, peer_pid: u32) -> Result<Value> {
        self.operator_connection_on_agent("agent tools", params, peer_pid)?;
        let alias = self.resolve_alias(required_str(params, "alias")?)?;
        if crate::master::is_master(&alias) {
            return Err(Error::rejected(
                "the master's tools are fixed by its runtime posture",
            ));
        }
        let agent = self.store.agent(&alias)?;
        let raw = params
            .get("disabled_tools")
            .ok_or_else(|| Error::rejected("missing 'disabled_tools' array"))?;
        let disabled =
            registry::validate_disabled_tools_param(&agent.provider, &agent.endpoint_kind, raw)?;
        let audit = json!({"by": "operator", "by_kind": "operator", "caller_pid": peer_pid});
        self.store
            .set_params_by(&alias, &json!({"disabled_tools": disabled}), &audit)?;
        self.wake();
        Ok(json!({
            "alias": alias,
            "state": "updated",
            "applies": "next_launch",
            "disabled_tools": disabled,
        }))
    }

    /// CAD-1989: `POST /api/agent-profiles` - a catalogue hire saves a settings
    /// profile and launches nothing. Operator only, by the connection.
    pub(super) fn rpc_agent_profile_create(
        self: &Arc<Self>,
        params: &Value,
        peer_pid: u32,
    ) -> Result<Value> {
        self.operator_connection_on_agent("agent profile create", params, peer_pid)
            .map_err(|e| {
                Error::rejected(format!(
                    "agent profile create refused: a hire is the operator's act ({e})"
                ))
            })?;
        let alias = required_str(params, "alias")?;
        let id = required_str(params, "catalogue")?;
        let role = crate::agent_roles::find(id).ok_or_else(|| {
            Error::rejected(format!(
                "Unknown catalogue role '{id}' - one of: {}",
                crate::agent_roles::ids()
            ))
        })?;
        crate::agent_settings::create_catalogue_profile(
            &self.store,
            alias,
            role,
            role.look,
            optional_text(params, "job")?,
            optional_text(params, "model")?,
        )
    }

    /// CAD-1989: the hosted `agent_profile_context` envelope for a settings
    /// profile. The job is the operator's: the operator, or an agent whose
    /// own runtime row is registered against this profile, may read it;
    /// every other caller is refused.
    pub(super) fn rpc_agent_profile_context(
        self: &Arc<Self>,
        params: &Value,
        peer_pid: u32,
    ) -> Result<Value> {
        let id = required_str(params, "id")?;
        if self.operator_evidence(peer_pid).is_err() {
            let own = match self.caller_identity(peer_pid)? {
                Caller::Agent(verified) => {
                    verified
                        .agent
                        .params
                        .as_ref()
                        .and_then(|p| p.get("profile"))
                        .and_then(Value::as_str)
                        == Some(id)
                }
                Caller::NoAgentIdentity => false,
            };
            if !own {
                return Err(Error::rejected(
                    "agent profile context is the operator's, or the context of a runtime \
                     registered against that profile",
                ));
            }
        }
        crate::agent_settings::profile_context(&self.store, &self.store.agents()?, id)
    }

    /// CAD-1752: the role catalogue and what this install registers on. A
    /// read: the catalogue is static and carries no model (CAD-1989).
    pub(super) fn rpc_agent_roles(self: &Arc<Self>) -> Result<Value> {
        let provider = "pi";
        let endpoint = registry::default_kind(provider)?;
        let roles: Vec<Value> = crate::agent_roles::ROLES
            .iter()
            .map(|role| role.to_json())
            .collect();
        Ok(json!({
            "categories": crate::agent_roles::CATEGORIES
                .iter()
                .map(|(id, label)| json!({"id": id, "label": label}))
                .collect::<Vec<_>>(),
            "roles": roles,
            "install": {
                "hosted": crate::issue::cloud::hosted_company(|key| std::env::var(key).ok()).is_ok(),
                "provider": provider,
                "endpoint_kind": endpoint,
            },
        }))
    }

    /// The visible agent-event page size. An operator's numeric page keeps its
    /// existing bound; a scoped page is filled with visible rows only.
    const EVENTS_PAGE: usize = 100;
    /// The newest scoped tail page.
    const EVENTS_TAIL_PAGE: usize = 50;
    /// One raw store window of a scoped scan. A page continues past rows the
    /// reader may not see, so a window may contribute nothing.
    const EVENTS_SCAN_CHUNK: i64 = 100;

    pub(super) fn rpc_events(self: &Arc<Self>, params: &Value, peer_pid: u32) -> Result<Value> {
        // CAD-2215: the request shape is settled BEFORE any agent is named or
        // any event is read, so a downgrade attempt learns nothing.
        let format = agent_events_opaque::requested_format(params, "agent events")?;
        if format.is_some_and(|format| format != agent_events_opaque::FORMAT) {
            return Err(agent_events_opaque::format_required("agent events"));
        }
        let after = agent_events_opaque::supplied_after(params);
        let raw = required_str(params, "alias")?;
        // The daemon stream has no agents row — read-only, so a plain
        // match suffices; every other RPC keeps resolving to an agent.
        let daemon = raw == DAEMON_ALIAS;
        let alias = if daemon {
            raw.to_string()
        } else {
            self.resolve_alias(raw)?
        };
        let reader = self.verified_agent_event_reader(params, peer_pid, "agent events")?;
        if !daemon
            && self.member_agent_row_withheld_for_relay(
                &alias,
                params,
                reader.cli.as_ref(),
                reader.public.as_ref(),
                peer_pid,
            )?
        {
            return Err(Error::rejected("Unknown managed agent"));
        }
        // CAD-2215: a scoped reader must continue with a token and must name
        // the opaque format. A number is a downgrade, and an unknown/absent
        // format is refused — never coerced and never served as numeric
        // positions. A proven operator keeps the legacy numeric document.
        let scoped = reader.principal.is_some();
        // CAD-2215: a scoped cursor is bound to the reader's readable project
        // set (length-framed and sorted), not to the dynamic issue map or the
        // private-job denial rows. A withdrawal or grant changes the
        // authorization set, so a token minted under the old set refuses and
        // resumes when the same set is restored; ordinary work and hidden
        // event/issue insertion never move it. A genuinely projectless reader
        // still gets an empty page.
        let filters = if scoped {
            Some(reader.readable_filters())
        } else {
            None
        };
        let supplied = if scoped {
            if format.is_none() {
                return Err(agent_events_opaque::format_required("agent events"));
            }
            match after {
                agent_events_opaque::SuppliedAfter::Absent => None,
                agent_events_opaque::SuppliedAfter::Text(token) => Some(token),
                agent_events_opaque::SuppliedAfter::Number => {
                    return Err(agent_events_opaque::numeric_cursor("agent events"))
                }
                agent_events_opaque::SuppliedAfter::Unsupported => {
                    return Err(agent_events_opaque::invalid_after("agent events"))
                }
            }
        } else {
            // The legacy numeric continuation, preserved exactly for the
            // operator. An opaque token, a non-integer number or any other
            // shape is not a position, and is never coerced to zero.
            match after {
                agent_events_opaque::SuppliedAfter::Absent => {}
                agent_events_opaque::SuppliedAfter::Number => {
                    if params.get("after").and_then(Value::as_i64).is_none() {
                        return Err(agent_events_opaque::invalid_after("agent events"));
                    }
                }
                agent_events_opaque::SuppliedAfter::Text(_)
                | agent_events_opaque::SuppliedAfter::Unsupported => {
                    return Err(agent_events_opaque::invalid_after("agent events"))
                }
            }
            None
        };
        let numeric_after = params.get("after").and_then(Value::as_i64).unwrap_or(0);
        if numeric_after < 0 {
            return Err(Error::rejected("Event cursor must be nonnegative"));
        }
        let wait = optional_u64(params, "wait").unwrap_or(0).min(30);
        // Missing key material refuses a scoped read before any content; it
        // never downgrades to numeric positions. The stream identity (durable
        // `uid` for a registered agent, a fixed resource for the daemon) is
        // bound into every token.
        let token_material = if scoped {
            Some((
                self.scoped_cursor_codec()?,
                reader.principal.clone().ok_or_else(|| {
                    Error::rejected("agent events refused: reader access changed")
                })?,
                self.agent_event_stream(&alias, daemon, "agent events")?,
            ))
        } else {
            None
        };
        let position = match (token_material.as_ref(), supplied) {
            (Some((codec, principal, stream)), Some(token)) => Some(agent_events_opaque::open(
                codec,
                principal,
                stream,
                filters.as_deref().unwrap_or_default(),
                token,
                "agent events",
            )?),
            _ => None,
        };
        let private_denials = if reader.scope.is_some() {
            self.private_job_denials_for_read(
                params,
                reader.cli.as_ref(),
                reader.public.as_ref(),
                peer_pid,
            )?
        } else {
            Default::default()
        };
        let allowed_issues = reader.scope.as_ref().map(|(readable, issues)| {
            issues
                .iter()
                .filter(|(_, project)| readable.contains(*project))
                .map(|(issue, _)| issue.as_str())
                .collect::<Vec<_>>()
        });
        // CAD-2215: the alias each row's `message` binding resolved to when
        // that row was SELECTED. The post-selection cloud reproof re-uses that
        // attribution instead of re-reading the message table, so a row is
        // always judged against the alias its admission was proven for and a
        // message that disappears after selection cannot re-point it.
        let selected_message_alias: std::cell::RefCell<std::collections::HashMap<String, String>> =
            std::cell::RefCell::new(std::collections::HashMap::new());
        let revalidate = |selected: &[crate::store::Event]| -> Result<()> {
            let current = self.verified_agent_event_reader(params, peer_pid, "agent events")?;
            let changed = || Error::rejected("agent events refused: reader access changed");
            if !reader.same_authority(&current) {
                return Err(changed());
            }
            // The durable stream identity is re-read after selection: a
            // re-registered alias (new uid) can never inherit this page.
            if let Some((_, _, stream)) = token_material.as_ref() {
                let current_stream = self
                    .agent_event_stream(&alias, daemon, "agent events")
                    .map_err(|_| changed())?;
                if !stream.same_identity(&current_stream) {
                    return Err(changed());
                }
            }
            if !daemon
                && self.member_agent_row_withheld_for_relay(
                    &alias,
                    params,
                    current.cli.as_ref(),
                    current.public.as_ref(),
                    peer_pid,
                )?
            {
                return Err(changed());
            }
            // CAD-2215: re-admit exactly the rows this page returns against
            // the CURRENT task/job/message -> issue/project/denial bindings.
            // An issue can move, or a row's task/job can become denied, while
            // the readable project set stays the same. Comparing whole
            // issue/denial sets instead would make an unrelated hidden
            // insertion refuse the read (an activity oracle).
            if current.scope.is_some() {
                self.reprove_selected_agent_rows(&alias, selected, &current, params, peer_pid)?;
                // CAD-2215: the project/SQL reproof above cannot see a cloud
                // grant revocation: the snapshot this page was selected under
                // still looks current for an already-KNOWN message, so the
                // stale projection would release cloud content whose
                // authority was withdrawn. Re-prove the same admission
                // predicate now, per alias the page actually returns.
                self.reprove_selected_cloud_rows(selected, &selected_message_alias, peer_pid)?;
            }
            Ok(())
        };
        // CAD-1853 review: the alias' event stream carries cloud request and
        // result detail, so it applies the same source/owner decision as the
        // dedicated cloud read before projecting anything — current READ
        // authority, and only the caller's own source's rows.
        let mut projection = self.admit_cloud_projection(&alias, peer_pid, "agent events")?;
        // CAD-1380: daemon `assist_intent` rows are member-private routing. Only
        // the operator reads them from the shared stream; every other caller gets
        // the same page with those rows removed, cursors unchanged.
        let hide_intents = daemon && scoped;
        let visible = |projection: &cloud_agent_rpc::CloudProjection,
                       events: Vec<crate::store::Event>|
         -> Result<Vec<crate::store::Event>> {
            let mut foreign = std::collections::HashMap::new();
            let mut visible = Vec::with_capacity(events.len());
            for mut event in events {
                if hide_intents && event.kind == "assist_intent" {
                    continue;
                }
                // A dispatch event can name a message delivered to a different
                // agent. Prove cloud authority against that message's actual
                // alias rather than treating absence from this alias as proof.
                let selected: &cloud_agent_rpc::CloudProjection = if let Some(id) =
                    event.payload.get("message").and_then(Value::as_str)
                {
                    let Some(message) = self.store.message(id)? else {
                        continue;
                    };
                    // CAD-2215: remember the attribution this row was
                    // admitted under, so the post-selection reproof judges the
                    // same alias instead of re-deriving one.
                    selected_message_alias
                        .borrow_mut()
                        .insert(id.to_string(), message.alias.clone());
                    if message.alias != alias {
                        match foreign.entry(message.alias) {
                            std::collections::hash_map::Entry::Occupied(entry) => entry.into_mut(),
                            std::collections::hash_map::Entry::Vacant(entry) => {
                                let proof = self.admit_cloud_projection(
                                    entry.key(),
                                    peer_pid,
                                    "agent events",
                                )?;
                                entry.insert(proof)
                            }
                        }
                    } else {
                        projection
                    }
                } else {
                    projection
                };
                if !selected.admits_event(&event) {
                    continue;
                }
                if scoped {
                    agent_events_opaque::project_scoped_event(&mut event);
                }
                visible.push(event);
            }
            Ok(visible)
        };
        // `tail` is the newest-first default `cadence events` uses
        // when no --after cursor is given: one bounded page ending at
        // the latest seq, oldest first within it, plus the forward
        // cursor and whether older history exists below the page.
        if params.get("tail").and_then(Value::as_bool).unwrap_or(false) {
            // A scoped tail is the newest VISIBLE page: scan newest-first past
            // rows this reader may not see, with a real exclusive `before`
            // bound so the scan makes progress instead of re-reading the same
            // rows, and count `has_older` from visible rows only.
            let (mut events, has_older, operator_cursor) = if scoped {
                let issues = allowed_issues.as_deref().unwrap_or(&[]);
                let mut before = i64::MAX;
                let mut collected: Vec<crate::store::Event> = Vec::new();
                loop {
                    let rows = self.store.events_scoped_before(
                        &alias,
                        before,
                        Self::EVENTS_SCAN_CHUNK,
                        issues,
                        &private_denials,
                    )?;
                    if rows.is_empty() {
                        break;
                    }
                    let full = rows.len() as i64 == Self::EVENTS_SCAN_CHUNK;
                    let oldest = rows.first().map(|e| e.seq).unwrap_or(before);
                    if projection.needs_readmission(
                        &self.store,
                        rows.iter().filter_map(|event| {
                            event.payload.get("message").and_then(Value::as_str)
                        }),
                    )? {
                        projection =
                            self.admit_cloud_projection(&alias, peer_pid, "agent events")?;
                    }
                    collected.extend(visible(&projection, rows)?);
                    if collected.len() > Self::EVENTS_TAIL_PAGE {
                        break;
                    }
                    if !full {
                        break;
                    }
                    before = oldest;
                }
                collected.sort_by_key(|event| event.seq);
                let has_older = collected.len() > Self::EVENTS_TAIL_PAGE;
                if has_older {
                    // Keep one older visible row until reproof: it is the
                    // witness for has_older, even though it is not returned.
                    let page_start = collected.len() - Self::EVENTS_TAIL_PAGE - 1;
                    collected.drain(..page_start);
                }
                (collected, has_older, None)
            } else {
                let mut events = match allowed_issues.as_deref() {
                    Some(issues) => {
                        self.store
                            .events_scoped(&alias, 0, 51, issues, &private_denials, true)?
                    }
                    None => self.store.events_tail(&alias, 51)?,
                };
                let has_older = events.len() > 50;
                // The store returns oldest first; discard the extra oldest row.
                if has_older {
                    events.remove(0);
                }
                // Observed before it is projected: an event naming a row the
                // admission snapshot does not cover — a routed cloud result that
                // resolved since, or a turn that settled meanwhile — re-resolves
                // this page's admission once, exactly as the waiting path does.
                if projection.needs_readmission(
                    &self.store,
                    events
                        .iter()
                        .filter_map(|event| event.payload.get("message").and_then(Value::as_str)),
                )? {
                    projection = self.admit_cloud_projection(&alias, peer_pid, "agent events")?;
                }
                let cursor = events.last().map(|e| e.seq).unwrap_or(0);
                let events = visible(&projection, events)?;
                (events, has_older, Some(cursor))
            };
            #[cfg(any(test, feature = "test-seam"))]
            if scoped {
                if let Some(hook) = &self.test_hooks.agent_events_selected_hook {
                    hook(&alias, &events);
                }
            }
            revalidate(&events)?;
            if scoped && has_older {
                events.remove(0);
            }
            let mut page = match token_material.as_ref() {
                Some((codec, principal, stream)) => agent_events_opaque::scoped_page(
                    codec,
                    principal,
                    stream,
                    filters.as_deref().unwrap_or_default(),
                    &events,
                    // A tail page ignores `after`; its cursor is the last
                    // visible row or null, never a re-echoed token.
                    None,
                    Some(has_older),
                    "agent events",
                )?,
                None => json!({
                    "events": events.iter().map(crate::store::Event::to_json).collect::<Vec<_>>(),
                    "cursor": operator_cursor.unwrap_or(0),
                    "has_older": has_older,
                }),
            };
            if let Some(reason) = projection
                .withheld
                .filter(|_| !private_denials.exclude_cloud)
            {
                page["cloud_withheld"] = json!(reason);
            }
            Self::mark_agent_event_reader_scope(&mut page, &reader, format.is_some());
            return Ok(page);
        }
        let deadline = Instant::now() + Duration::from_secs(wait);
        loop {
            if scoped {
                // Forward scan: keep reading windows until the page is full of
                // VISIBLE rows or the stream ends. Hidden rows shorten neither
                // the page nor its continuation.
                // The attribution map describes the rows of THIS attempt: an
                // earlier attempt's ids are not among the rows this page can
                // return, so keeping them would only grow the map.
                selected_message_alias.borrow_mut().clear();
                let mut scan = position.unwrap_or(0);
                let mut collected: Vec<crate::store::Event> = Vec::with_capacity(Self::EVENTS_PAGE);
                let issues = allowed_issues.as_deref().unwrap_or(&[]);
                loop {
                    let rows = self.store.events_scoped(
                        &alias,
                        scan,
                        Self::EVENTS_SCAN_CHUNK,
                        issues,
                        &private_denials,
                        false,
                    )?;
                    if rows.is_empty() {
                        break;
                    }
                    let full = rows.len() as i64 == Self::EVENTS_SCAN_CHUNK;
                    scan = rows.last().map(|e| e.seq).unwrap_or(scan);
                    if projection.needs_readmission(
                        &self.store,
                        rows.iter().filter_map(|event| {
                            event.payload.get("message").and_then(Value::as_str)
                        }),
                    )? {
                        projection =
                            self.admit_cloud_projection(&alias, peer_pid, "agent events")?;
                    }
                    let mut chunk = visible(&projection, rows)?;
                    let need = Self::EVENTS_PAGE.saturating_sub(collected.len());
                    if need == 0 || chunk.len() >= need {
                        collected.extend(chunk.drain(..need));
                        break;
                    }
                    collected.extend(chunk);
                    if !full {
                        break;
                    }
                }
                if !collected.is_empty()
                    || self.closing.load(Ordering::SeqCst)
                    || Instant::now() >= deadline
                {
                    #[cfg(any(test, feature = "test-seam"))]
                    if let Some(hook) = &self.test_hooks.agent_events_selected_hook {
                        hook(&alias, &collected);
                    }
                    revalidate(&collected)?;
                    let mut page = match token_material.as_ref() {
                        Some((codec, principal, stream)) => agent_events_opaque::scoped_page(
                            codec,
                            principal,
                            stream,
                            filters.as_deref().unwrap_or_default(),
                            &collected,
                            supplied,
                            None,
                            "agent events",
                        )?,
                        None => {
                            return Err(Error::rejected(
                                "agent events refused: reader access changed",
                            ))
                        }
                    };
                    if let Some(reason) = projection
                        .withheld
                        .filter(|_| !private_denials.exclude_cloud)
                    {
                        page["cloud_withheld"] = json!(reason);
                    }
                    Self::mark_agent_event_reader_scope(&mut page, &reader, format.is_some());
                    return Ok(page);
                }
            } else {
                let events = self.store.events(&alias, numeric_after, 100)?;
                if !events.is_empty()
                    || self.closing.load(Ordering::SeqCst)
                    || Instant::now() >= deadline
                {
                    // A waiting read can observe an event about a turn that
                    // settled after this admission was taken — or, on an ordinary
                    // alias, an event naming a routed cloud result that resolved
                    // since. Re-resolve the page's whole admission before
                    // projecting it, exactly as `thread_read` does: the old
                    // admission never covered those rows. This page is returned
                    // either way, so one re-resolution is the bound.
                    let cursor = events.last().map(|e| e.seq).unwrap_or(numeric_after);
                    let events = if events.is_empty() {
                        events
                    } else if projection.needs_readmission(
                        &self.store,
                        events.iter().filter_map(|event| {
                            event.payload.get("message").and_then(Value::as_str)
                        }),
                    )? {
                        projection =
                            self.admit_cloud_projection(&alias, peer_pid, "agent events")?;
                        visible(&projection, events)?
                    } else {
                        visible(&projection, events)?
                    };
                    revalidate(&events)?;
                    let mut page = json!({
                        "events": events.iter().map(crate::store::Event::to_json).collect::<Vec<_>>(),
                        "cursor": cursor,
                    });
                    if let Some(reason) = projection
                        .withheld
                        .filter(|_| !private_denials.exclude_cloud)
                    {
                        page["cloud_withheld"] = json!(reason);
                    }
                    Self::mark_agent_event_reader_scope(&mut page, &reader, format.is_some());
                    return Ok(page);
                }
            }
            let step = deadline.min(Instant::now() + Duration::from_secs(1));
            self.changed.wait_until(step);
        }
    }

    /// CAD-2215: the per-response reader acknowledgement. A scoped page always
    /// names the opaque reader scope. A relayed operator page keeps the
    /// acknowledgement it has always carried; a proven operator that asked for
    /// the opaque format gets the additive operator acknowledgement instead, so
    /// no client mistakes numeric positions for opaque ones.
    fn mark_agent_event_reader_scope(
        out: &mut Value,
        reader: &agent_events_opaque::VerifiedAgentEventReader,
        format_requested: bool,
    ) {
        let field = cadence_core::board_api::READER_SCOPE_FIELD;
        if reader.principal.is_some() {
            out[field] = json!(cadence_core::board_api::AGENT_EVENTS_SCOPE_ACK);
        } else if format_requested {
            out[field] = json!(cadence_core::board_api::AGENT_EVENTS_OPERATOR_SCOPE_ACK);
        } else if reader.relayed {
            out[field] = json!(cadence_core::board_api::AGENT_EVENTS_SCOPE_ACK);
        }
    }

    /// CAD-2215: re-admit exactly the rows a scoped page is about to return.
    ///
    /// The page was selected under an earlier snapshot. An issue can be
    /// reassigned to a non-readable project (or a row's task/job can become
    /// private) while the reader's readable project SET stays the same, so a
    /// set comparison is not enough. Re-running the same authorization
    /// predicate over exactly the selected seqs (one JSON-array query), with
    /// the CURRENT issue map and denial rows, is: a selected row that is no
    /// longer admitted refuses the page, while an unrelated hidden job/issue
    /// arriving meanwhile is not selected and cannot turn the read into a
    /// refusal.
    ///
    /// This covers project/job/task/denial bindings only. Cloud admission is
    /// re-proved separately by [`Self::reprove_selected_cloud_rows`], because
    /// neither this query nor the readable project set can see a withdrawn
    /// cloud grant, credential or owner.
    fn reprove_selected_agent_rows(
        &self,
        alias: &str,
        selected: &[crate::store::Event],
        current: &agent_events_opaque::VerifiedAgentEventReader,
        params: &Value,
        peer_pid: u32,
    ) -> Result<()> {
        let Some((readable, issues)) = current.scope.as_ref() else {
            return Ok(());
        };
        if selected.is_empty() {
            return Ok(());
        }
        let changed = || Error::rejected("agent events refused: reader access changed");
        let allowed = issues
            .iter()
            .filter(|(_, project)| readable.contains(*project))
            .map(|(issue, _)| issue.as_str())
            .collect::<Vec<_>>();
        let denied = self
            .private_job_denials_for_read(
                params,
                current.cli.as_ref(),
                current.public.as_ref(),
                peer_pid,
            )
            .map_err(|_| changed())?;
        let seqs = selected.iter().map(|event| event.seq).collect::<Vec<_>>();
        // One exact selected-set read (a JSON array of at most one page of
        // seqs), not a numeric span: global seq gaps never widen the work, and
        // only `seq` is projected, so no event payload is copied.
        let admitted = self
            .store
            .events_scoped_admitted_seqs(alias, &seqs, &allowed, &denied)
            .map_err(|_| changed())?;
        let present = admitted
            .into_iter()
            .collect::<std::collections::HashSet<_>>();
        for seq in &seqs {
            if !present.contains(seq) {
                return Err(changed());
            }
        }
        Ok(())
    }

    /// CAD-2215: re-prove CURRENT cloud admission for exactly the rows a
    /// scoped page is about to return — including a tail's older `has_older`
    /// witness, which is still among the selected rows at this point — and,
    /// for a dispatch row naming a message delivered elsewhere, against that
    /// message's own alias rather than this stream's.
    ///
    /// The projection a page was selected under is a snapshot, and
    /// [`cloud_agent_rpc::CloudProjection::needs_readmission`] only notices
    /// ids that snapshot never named, or a request-only operation that has
    /// since settled. A cloud grant — or the credential, enrollment scope or
    /// logical owner behind it — revoked for an ALREADY KNOWN message leaves
    /// that snapshot looking current, so the row would be released from it.
    /// Re-resolving the same admission predicate now, once per alias this page
    /// actually returns rows from, closes that window: a selected row the
    /// fresh admission no longer admits refuses the page instead of being
    /// returned.
    ///
    /// Only selected rows and their aliases are re-proved. An unrelated
    /// hidden insertion, a revocation on an alias the page does not name, and
    /// a row that was already withheld at selection time cannot turn this read
    /// into a refusal, so the refusal never reports work the reader may not
    /// see.
    fn reprove_selected_cloud_rows(
        &self,
        selected: &[crate::store::Event],
        selected_message_alias: &std::cell::RefCell<std::collections::HashMap<String, String>>,
        peer_pid: u32,
    ) -> Result<()> {
        if selected.is_empty() {
            return Ok(());
        }
        let changed = || Error::rejected("agent events refused: reader access changed");
        let attribution = selected_message_alias.borrow();
        // At most one fresh admission per alias, and only for aliases this
        // page returns rows from.
        let mut proofs: std::collections::HashMap<String, cloud_agent_rpc::CloudProjection> =
            std::collections::HashMap::new();
        for event in selected {
            let Some(id) = event.payload.get("message").and_then(Value::as_str) else {
                // Alias-level metadata carries no request or result text, so
                // `admits_event` admits it under every admission.
                continue;
            };
            // The row was admitted through this message's alias. Without that
            // attribution it cannot be re-proved at all, so it is not served.
            let Some(row_alias) = attribution.get(id).cloned() else {
                return Err(changed());
            };
            let projection = match proofs.entry(row_alias) {
                std::collections::hash_map::Entry::Occupied(entry) => entry.into_mut(),
                std::collections::hash_map::Entry::Vacant(entry) => {
                    let proof = self
                        .admit_cloud_projection(entry.key(), peer_pid, "agent events")
                        .map_err(|_| changed())?;
                    entry.insert(proof)
                }
            };
            if !projection.admits_event(event) {
                return Err(changed());
            }
        }
        Ok(())
    }
}
