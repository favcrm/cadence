//! Explicit operator configuration and daemon-owned workspace event workers.
use super::*;
use crate::local_assignment::{events, reporting::ReportDriver, ResumeSpec, SpawnSpec};
use crate::remote_cli::RemoteTarget;

impl Shared {
    fn hosted_review_confined(&self) -> Result<bool> {
        Ok(crate::doctor::host::read_host_overrides(&self.pm_dir()?)
            .map_err(Error::rejected)?
            .and_then(|o| o.confine_pi_workers)
            == Some(true))
    }

    fn spawn_hosted_worker(
        self: &Arc<Self>,
        org: &str,
        spec: &SpawnSpec,
        worktree: &Path,
    ) -> Result<(String, String)> {
        let provider = spec.provider.as_str();
        let kind = crate::adapter::registry::default_kind(provider)?;
        let is_review = spec.review_id.is_some();
        let role = if is_review { "reviewer" } else { "worker" };
        crate::adapter::registry::refuse_reviewer_pane(provider, kind, role)?;
        if is_review && !(matches!(provider, "agy" | "omp" | "pi") && kind == "managed") {
            return Err(Error::invalid(
                "unsupported_reviewer_harness",
                format!(
                    "local staged review spawn requires agy/managed, omp/managed, or pi/managed; got {provider}/{kind}"
                ),
            ));
        }
        let reviewer_auth_dir = if is_review && spec.review_role.is_none() {
            let profile_id = spec.profile_id.as_deref().ok_or_else(|| {
                Error::invalid(
                    "reviewer_profile_missing",
                    "local staged review spawn requires a profile_id",
                )
            })?;
            events::optional_reviewer_auth_dir(&self.state_dir, org, profile_id)?
        } else {
            None
        };
        let resolved = spec
            .review_role
            .as_deref()
            .map(|role| crate::adapter::pi::resolve_omp_review_role(&self.provider_env, role))
            .transpose()?;
        let (model, effort) = match &resolved {
            Some((model, effort)) => (Some(model.as_str()), effort.as_deref()),
            None => (spec.model.as_deref(), spec.effort.as_deref()),
        };
        self.kickoff_launch_policy(provider, kind, model, effort)
            .map_err(|error| {
                if resolved.is_some() {
                    Error::rejected("OMP review launch policy refused the configured role")
                } else {
                    error
                }
            })?;

        let mut alias = String::new();
        for _ in 0..8 {
            let suffix = &Uuid::new_v4().simple().to_string()[..6];
            let cand = format!("{provider}-{suffix}");
            if self.store.agent_opt(&cand)?.is_none()
                && crate::master::refuse_reserved_alias(&cand).is_ok()
                && crate::agent_settings::refuse_profile_alias(&self.store, &cand).is_ok()
            {
                alias = cand;
                break;
            }
        }
        if alias.is_empty() {
            return Err(Error::rejected(
                "hosted spawn: could not mint a free worker alias",
            ));
        }

        let mut launch = serde_json::Map::new();
        if let Some(model) = model {
            launch.insert("model".to_string(), json!(model));
        }
        if let Some(effort) = effort {
            launch.insert("effort".to_string(), json!(effort));
        }
        if is_review && crate::adapter::registry::pi_family_managed(provider, kind) {
            launch.insert("disabled_tools".to_string(), json!(["edit", "write"]));
        }
        // A relaunched actor must still match the operator's role binding.
        if let Some(role) = &spec.review_role {
            launch.insert("omp_review_role".to_string(), json!(role));
            // Direct registration must not bypass the managed Pi host policy.
            if self.hosted_review_confined()? {
                launch.insert("confine".to_string(), json!(true));
            }
        }
        if let Some(auth_dir) = reviewer_auth_dir.as_ref() {
            launch.insert(
                "cadence_auth_dir".to_string(),
                json!(auth_dir.to_string_lossy().as_ref()),
            );
        }
        let params_str = if launch.is_empty() {
            None
        } else {
            let params = Value::Object(launch);
            crate::adapter::registry::validate_launch_params(provider, kind, &params)?;
            Some(params.to_string())
        };
        let profile_instructions = spawn_agent_instructions(spec.profile_id.as_deref());
        let cwd = std::fs::canonicalize(worktree)
            .map_err(|_| Error::rejected("Working directory must exist"))?;
        self.store.register_agent(&crate::store::NewAgent {
            alias: &alias,
            provider,
            endpoint_kind: kind,
            role,
            cwd: &cwd.to_string_lossy(),
            sandbox: "read-only",
            instructions: profile_instructions.as_deref(),
            params: params_str.as_deref(),
            team_role: None,
            model_policy: None,
        })?;
        let gateway =
            resolved.is_some() && self.provider_env.var("CADENCE_OMP_REVIEW_NODE").is_some();
        if gateway {
            // The new actor takes this grant under the same lock, once. A
            // persistent alias is not authority to reopen the provider.
            let mut lc = self.lifecycle.lock().unwrap();
            if lc.owned(&alias) || !self.start_actor_locked(&mut lc, &alias, false)? {
                return Err(Error::rejected("OMP reviewer could not start"));
            }
            lc.review_starts.insert(alias.clone());
        } else {
            self.launch_actor(&alias)?;
        }
        // Starting the actor is asynchronous. A queued kickoff would otherwise
        // count as delivered even when OMP rejects the requested model or effort.
        if resolved.is_some() {
            let ready = self.wait_open_outcome(&alias).0;
            if gateway {
                self.lifecycle.lock().unwrap().review_starts.remove(&alias);
            }
            if !ready {
                self.rpc_stop(&json!({ "alias": alias }))?;
                return Err(Error::rejected("OMP reviewer startup was not verified"));
            }
        }
        Ok((alias, format!("{provider}/{kind}")))
    }

    pub(super) fn resume_hosted_worker(
        self: &Arc<Self>,
        spec: &ResumeSpec,
        alias: &str,
        worktree: &Path,
        is_seat: bool,
    ) -> Result<String> {
        let agent = self.store.agent_opt(alias)?.ok_or_else(|| {
            Error::invalid(
                "resume_agent_not_found",
                format!("local agent '{alias}' is no longer registered"),
            )
        })?;
        if agent.archived_at.is_some() {
            return Err(Error::invalid(
                "resume_agent_not_found",
                format!("local agent '{alias}' is archived"),
            ));
        }
        if agent
            .params
            .as_ref()
            .is_some_and(|p| p.get("omp_review_role").is_some())
        {
            return Err(Error::invalid(
                "review_resume_refused",
                "a review worker cannot resume an ordinary assignment",
            ));
        }
        let agent_cwd = std::fs::canonicalize(Path::new(&agent.cwd)).map_err(|_| {
            Error::invalid(
                "resume_worktree_missing",
                format!("working directory for local agent '{alias}' no longer exists"),
            )
        })?;
        let expected_wt = std::fs::canonicalize(worktree).map_err(|_| {
            Error::invalid(
                "resume_worktree_missing",
                "recorded lane worktree directory no longer exists",
            )
        })?;
        if is_seat {
            let agent_root = crate::worktree::main_root(&agent_cwd).map_err(|_| {
                Error::invalid(
                    "resume_worktree_mismatch",
                    format!("seat agent '{alias}' cwd is not a git repository"),
                )
            })?;
            let expected_root = crate::worktree::main_root(&expected_wt).map_err(|_| {
                Error::invalid(
                    "resume_worktree_mismatch",
                    "recorded lane worktree is not inside a git repository",
                )
            })?;
            if agent_root != expected_root {
                return Err(Error::invalid(
                    "resume_worktree_mismatch",
                    format!("seat agent '{alias}' repository does not match the recorded lane"),
                ));
            }
        } else if agent_cwd != expected_wt {
            return Err(Error::invalid(
                "resume_worktree_mismatch",
                format!("spawned worker '{alias}' cwd does not match the recorded worktree"),
            ));
        }
        refuse_fenced_default(alias, &agent.state, self.store.has_unknown(alias)?)?;

        let mut launch = serde_json::Map::new();
        if spec.model.is_some() || spec.effort.is_some() {
            self.kickoff_launch_policy(
                &agent.provider,
                &agent.endpoint_kind,
                spec.model.as_deref(),
                spec.effort.as_deref(),
            )?;
            if let Some(model) = spec.model.as_deref() {
                launch.insert("model".to_string(), json!(model));
            }
            if let Some(effort) = spec.effort.as_deref() {
                launch.insert("effort".to_string(), json!(effort));
            }
            crate::adapter::registry::validate_launch_params(
                &agent.provider,
                &agent.endpoint_kind,
                &Value::Object(launch.clone()),
            )?;
        }

        let owned = self.lifecycle.lock().unwrap().owned(alias);
        if owned {
            let live = agent.endpoint.is_some()
                || matches!(agent.state.as_str(), "idle" | "running" | "waiting_input");
            if !live {
                return Err(Error::busy_coded(
                    "agent_transitioning",
                    format!("local agent '{alias}' is still starting or stopping; retry shortly"),
                ));
            }
            let current_model = agent
                .params
                .as_ref()
                .and_then(|p| p.get("model"))
                .and_then(Value::as_str);
            let current_effort = agent
                .params
                .as_ref()
                .and_then(|p| p.get("effort"))
                .and_then(Value::as_str);
            let model_changed = spec
                .model
                .as_deref()
                .is_some_and(|m| Some(m) != current_model);
            let effort_changed = spec
                .effort
                .as_deref()
                .is_some_and(|e| Some(e) != current_effort);
            if model_changed || effort_changed {
                return Err(Error::invalid(
                    "agent_live_override_refused",
                    format!(
                        "local agent '{alias}' is currently live; stop it or omit model/effort changes to resume its active session"
                    ),
                ));
            }
        } else {
            if !launch.is_empty() {
                self.store.set_params(alias, &Value::Object(launch))?;
            }
            let started = self.try_resume(alias)?;
            if !started {
                return Err(Error::invalid(
                    "resume_failed",
                    format!("local agent '{alias}' could not be resumed"),
                ));
            }
        }
        Ok(format!("{}/{}", agent.provider, agent.endpoint_kind))
    }

    pub(super) fn rpc_hosted_local_agent(
        self: &Arc<Self>,
        method: &str,
        params: &Value,
        peer_pid: u32,
    ) -> Result<Value> {
        self.operator_connection_on_agent("hosted local agent binding", params, peer_pid)?;
        let org_id = required_str(params, "organization_id")?;
        let value = match method {
            "hosted_local_agent_connect" => {
                let alias = self.resolve_alias(required_str(params, "alias")?)?;
                let agent = self.store.agent(&alias)?;
                let target = RemoteTarget {
                    org: required_str(params, "org")?.to_string(),
                    org_id: org_id.to_string(),
                    endpoint: required_str(params, "endpoint")?.to_string(),
                    identity: None,
                };
                let fyi_only = params
                    .get("fyi_only")
                    .and_then(Value::as_bool)
                    .unwrap_or(false);
                let spawn_policy = match params.get("allow_spawn").and_then(Value::as_bool) {
                    Some(true) => {
                        let repos = params
                            .get("spawn_repos")
                            .and_then(Value::as_array)
                            .map(|rows| {
                                rows.iter()
                                    .filter_map(|row| {
                                        let name = row.get("name").and_then(Value::as_str)?;
                                        let path = row.get("path").and_then(Value::as_str)?;
                                        Some(events::SpawnRepoBinding {
                                            name: name.to_string(),
                                            path: path.to_string(),
                                        })
                                    })
                                    .collect::<Vec<_>>()
                            })
                            .unwrap_or_default();
                        let harnesses = params
                            .get("harnesses")
                            .and_then(Value::as_array)
                            .map(|items| {
                                items
                                    .iter()
                                    .filter_map(Value::as_str)
                                    .map(str::to_string)
                                    .collect::<Vec<_>>()
                            })
                            .filter(|h| !h.is_empty())
                            .unwrap_or_else(|| {
                                vec![
                                    "agy".to_string(),
                                    "omp".to_string(),
                                    "pi".to_string(),
                                    "claude".to_string(),
                                    "codex".to_string(),
                                ]
                            });
                        let max_concurrent = params
                            .get("max_concurrent")
                            .and_then(Value::as_u64)
                            .and_then(|n| u32::try_from(n).ok())
                            .unwrap_or(2);
                        Some(events::SpawnPolicy {
                            spawn_allowed: true,
                            repos,
                            harnesses,
                            max_concurrent,
                        })
                    }
                    Some(false) => Some(events::SpawnPolicy {
                        spawn_allowed: false,
                        repos: Vec::new(),
                        harnesses: Vec::new(),
                        max_concurrent: 0,
                    }),
                    None => None,
                };
                events::connect(
                    &self.state_dir,
                    &target,
                    &agent,
                    fyi_only,
                    optional_str(params, "name"),
                    optional_str(params, "repo").map(Path::new),
                    spawn_policy,
                )?
            }
            "hosted_local_agent_disconnect" => events::disconnect(&self.state_dir, org_id)?,
            "hosted_local_agent_observe" => {
                let ticket = self.changed.ticket();
                let mut value = events::observe(
                    &self.state_dir,
                    org_id,
                    params
                        .get("clear")
                        .and_then(Value::as_bool)
                        .unwrap_or(false),
                )?;
                if params.get("wait").and_then(Value::as_bool) == Some(true)
                    && value["cursor"].as_u64() == params.get("after").and_then(Value::as_u64)
                {
                    self.changed
                        .wait_if_unchanged(ticket, Instant::now() + Duration::from_secs(30));
                    value = events::observe(&self.state_dir, org_id, false)?;
                }
                return Ok(value);
            }
            _ => return Err(Error::rejected("unknown hosted local agent method")),
        };
        self.wake();
        Ok(value)
    }

    pub(super) fn run_hosted_assignments(self: Arc<Self>) {
        let reporter = ReportDriver::new(&self.state_dir);
        let mut workers: Vec<(events::WorkspaceBinding, Arc<AtomicBool>)> = Vec::new();
        while !self.closing.load(Ordering::SeqCst) {
            // Capture before examining state: a concurrent outcome/config change
            // cannot be lost between the scan and the condition-variable wait.
            let ticket = self.changed.ticket();
            if !self.execution_mode.fenced() {
                if let Ok(bindings) = events::bindings(&self.state_dir) {
                    workers.retain(|(binding, stop)| {
                        let keep = bindings.iter().any(|current| current == binding);
                        if !keep {
                            stop.store(true, Ordering::SeqCst);
                        }
                        keep
                    });
                    for binding in bindings {
                        if workers.iter().any(|(current, _)| current == &binding) {
                            continue;
                        }
                        let stop = Arc::new(AtomicBool::new(false));
                        workers.push((binding.clone(), stop.clone()));
                        let state = self.state_dir.clone();
                        let active_lanes =
                            Arc::new(std::sync::Mutex::new(std::collections::BTreeMap::<
                                String,
                                ActiveHostedLane,
                            >::new()));

                        let shared_send = self.clone();
                        let send_stop = stop.clone();
                        let send_binding = binding.clone();
                        let default_alias = binding.default_alias().map(str::to_string);
                        let active_for_send = Arc::clone(&active_lanes);
                        let send: events::SendKickoffFn = Arc::new(move |kickoff, params| {
                            let target_alias = params["alias"].as_str();
                            let allowed_alias = target_alias.is_some_and(|alias| {
                                default_alias.as_deref() == Some(alias)
                                    || send_binding.agents().iter().any(|a| a.alias == alias)
                                    || active_for_send
                                        .lock()
                                        .unwrap_or_else(|e| e.into_inner())
                                        .values()
                                        .any(|lane| lane.alias == alias)
                            });
                            if send_stop.load(Ordering::SeqCst)
                                || shared_send.closing.load(Ordering::SeqCst)
                                || shared_send.execution_mode.fenced()
                                || !allowed_alias
                            {
                                return Err(Error::busy_coded(
                                    "binding_cancelled",
                                    "hosted assignment binding is no longer active",
                                ));
                            }
                            // Validate the persisted selection again immediately before send.
                            if !events::bindings(&shared_send.state_dir)?
                                .iter()
                                .any(|current| current == &send_binding)
                            {
                                return Err(Error::busy_coded(
                                    "binding_cancelled",
                                    "hosted workspace was disconnected or rebound",
                                ));
                            }
                            if let Some(role) = kickoff
                                .review
                                .as_ref()
                                .and_then(|review| review.omp_review_role.as_deref())
                            {
                                let bound =
                                    crate::local_assignment::reporting::hosted_binding_target(
                                        &shared_send.state_dir,
                                        kickoff.message_id,
                                    )?
                                    .ok_or_else(|| {
                                        Error::rejected("missing hosted review binding")
                                    })?;
                                let text = required_str(&params, "text")?;
                                let workspace = serde_json::to_value(&send_binding)
                                    .map_err(|error| Error::internal(error.to_string()))?;
                                let review = kickoff
                                    .review
                                    .as_ref()
                                    .ok_or_else(|| Error::rejected("missing review metadata"))?;
                                let profile_id = review
                                    .profile_id
                                    .as_deref()
                                    .filter(|id| !id.is_empty())
                                    .ok_or_else(|| Error::rejected("missing reviewer profile"))?;
                                let review_target = review
                                    .target
                                    .as_deref()
                                    .filter(|target| !target.is_empty())
                                    .ok_or_else(|| Error::rejected("missing review target"))?;
                                if target_alias != Some(kickoff.alias)
                                    || params["message"] != kickoff.message_id
                                    || bound.assignment_id != kickoff.assignment_id
                                    || bound.claim_id != kickoff.claim_id
                                    || bound.generation != kickoff.generation
                                    || bound.org != send_binding.org()
                                    || bound.organization_id != send_binding.organization_id()
                                    || workspace["endpoint"].as_str()
                                        != Some(bound.endpoint.as_str())
                                    || workspace["subject_id"].as_str()
                                        != Some(bound.subject_id.as_str())
                                    || workspace["issuer"].as_str() != Some(bound.issuer.as_str())
                                    || kickoff.subject_id != Some(bound.subject_id.as_str())
                                    || kickoff.issuer != Some(bound.issuer.as_str())
                                    || kickoff.profile_id != Some(profile_id)
                                    || bound.work_kind.as_deref() != Some("review")
                                    || bound.omp_review_role.as_deref() != Some(role)
                                    || crate::local_assignment::reporting::stored_kickoff_text(
                                        &shared_send.state_dir,
                                        kickoff,
                                    )?
                                    .as_deref()
                                        != Some(text)
                                {
                                    return Err(Error::rejected("hosted review binding changed"));
                                }
                                // Reserve and enqueue under the same custody as cancellation.
                                let lanes =
                                    active_for_send.lock().unwrap_or_else(|e| e.into_inner());
                                if !lanes.get(kickoff.assignment_id).is_some_and(|lane| {
                                    lane.alias == kickoff.alias
                                        && lane.claim.as_ref().is_some_and(|claim| {
                                            claim.claim_id == kickoff.claim_id
                                                && claim.generation == kickoff.generation
                                        })
                                }) {
                                    return Err(Error::rejected("hosted review claim ended"));
                                }
                                shared_send.reserve_review_turn(
                                    kickoff.alias,
                                    kickoff.message_id,
                                    text,
                                    Some(ReviewAuthority {
                                        binding: bound,
                                        issue_id: kickoff.issue_id.to_string(),
                                        profile_id: profile_id.to_string(),
                                        review_id: review.review_id.clone(),
                                        review_target: review_target.to_string(),
                                    }),
                                )?;
                                let result = shared_send.send_hosted_review_kickoff(&params);
                                if result.is_err() {
                                    shared_send.revoke_review_turn(kickoff.alias);
                                }
                                return result;
                            }
                            shared_send.send_hosted_kickoff(&params)
                        });

                        let shared_snap = self.clone();
                        let active_for_snap = Arc::clone(&active_lanes);
                        let snapshot = Arc::new(move |b: &events::WorkspaceBinding| {
                            let mut agents = std::collections::BTreeMap::new();
                            let now = chrono::Utc::now().format("%Y-%m-%dT%H:%M:%SZ").to_string();
                            let lanes = active_for_snap.lock().unwrap_or_else(|e| e.into_inner());
                            for item in b.agents() {
                                let row_state = shared_snap
                                    .store
                                    .agent_opt(&item.alias)
                                    .ok()
                                    .flatten()
                                    .map(|row| row.state);
                                let issue_id = active_issue_for_alias(&lanes, &item.alias);
                                agents.insert(
                                    item.alias.clone(),
                                    build_agent_activity_snapshot(
                                        row_state.as_deref(),
                                        issue_id,
                                        &now,
                                    ),
                                );
                            }
                            let active_spawn_lanes =
                                lanes.values().filter(|lane| lane.spawned).count() as u32;
                            let reviews = lanes
                                .iter()
                                .filter_map(|(id, lane)| {
                                    lane.claim.as_ref().map(|claim| (id.clone(), claim.clone()))
                                })
                                .collect();
                            events::RunnerRuntimeSnapshot {
                                agents,
                                active_spawn_lanes,
                                reviews,
                            }
                        });

                        let shared_spawn = self.clone();
                        let active_for_spawn = Arc::clone(&active_lanes);
                        let spawn_org = binding.org().to_string();
                        let max_spawn_lanes = binding
                            .spawn_policy()
                            .filter(|policy| policy.spawn_allowed)
                            .map(|policy| policy.max_concurrent)
                            .unwrap_or(0);
                        let spawn_worker = Arc::new(
                            move |spec: &SpawnSpec,
                                  worktree: &Path,
                                  claim: &events::SpawnClaim<'_>| {
                                let assignment_id = claim.assignment_id;
                                {
                                    let mut lanes =
                                        active_for_spawn.lock().unwrap_or_else(|e| e.into_inner());
                                    if let Some(review) = &claim.review {
                                        reserve_review_slot(
                                            &mut lanes,
                                            assignment_id,
                                            max_spawn_lanes,
                                            review.clone(),
                                        )?;
                                    } else {
                                        reserve_spawn_slot(
                                            &mut lanes,
                                            assignment_id,
                                            max_spawn_lanes,
                                        )?;
                                    }
                                }
                                let spawned =
                                    shared_spawn.spawn_hosted_worker(&spawn_org, spec, worktree);
                                let mut lanes =
                                    active_for_spawn.lock().unwrap_or_else(|e| e.into_inner());
                                match spawned {
                                    Ok((alias, adapter)) => {
                                        let review =
                                            spec.review_role.as_ref().map(|_| ReviewOwner {
                                                shared: Arc::clone(&shared_spawn),
                                                alias: alias.clone(),
                                            });
                                        if let Some(entry) = lanes
                                            .get_mut(assignment_id)
                                            .filter(|lane| lane.claim == claim.review)
                                        {
                                            entry.alias = alias.clone();
                                            entry.review = review;
                                        } else if review.is_some() {
                                            drop(lanes);
                                            return Err(Error::rejected(
                                                "hosted spawn reservation expired",
                                            ));
                                        }
                                        Ok((alias, adapter))
                                    }
                                    Err(err) => {
                                        release_hosted_lane(
                                            &mut lanes,
                                            assignment_id,
                                            claim.review.as_ref(),
                                        );
                                        Err(err)
                                    }
                                }
                            },
                        );

                        let shared_resume = self.clone();
                        let active_for_resume = Arc::clone(&active_lanes);
                        let resume_worker: events::ResumeWorkerFn = Arc::new(
                            move |spec: &ResumeSpec,
                                  alias: &str,
                                  worktree: &Path,
                                  assignment_id: &str,
                                  is_seat: bool| {
                                if !is_seat {
                                    let mut lanes =
                                        active_for_resume.lock().unwrap_or_else(|e| e.into_inner());
                                    reserve_spawn_slot(&mut lanes, assignment_id, max_spawn_lanes)?;
                                    if let Some(entry) = lanes.get_mut(assignment_id) {
                                        entry.alias = alias.to_string();
                                    }
                                }
                                match shared_resume
                                    .resume_hosted_worker(spec, alias, worktree, is_seat)
                                {
                                    Ok(adapter) => Ok(adapter),
                                    Err(err) => {
                                        if !is_seat {
                                            active_for_resume
                                                .lock()
                                                .unwrap_or_else(|e| e.into_inner())
                                                .remove(assignment_id);
                                        }
                                        Err(err)
                                    }
                                }
                            },
                        );

                        let active_for_kickoff = Arc::clone(&active_lanes);
                        let on_kickoff: events::KickoffFn = Arc::new(move |kickoff| {
                            let mut lanes =
                                active_for_kickoff.lock().unwrap_or_else(|e| e.into_inner());
                            if kickoff.review.is_some()
                                && !lanes
                                    .get(kickoff.assignment_id)
                                    .is_some_and(|lane| lane.alias == kickoff.alias)
                            {
                                return; // Cancelled or replaced while the receipt was in flight.
                            }
                            record_hosted_kickoff(
                                &mut lanes,
                                kickoff.alias,
                                kickoff.assignment_id,
                                kickoff.issue_id,
                            );
                        });

                        let active_for_term = Arc::clone(&active_lanes);
                        let on_terminal: events::TerminalFn = Arc::new(move |id, expected| {
                            let mut lanes =
                                active_for_term.lock().unwrap_or_else(|e| e.into_inner());
                            let finished = release_hosted_lane(&mut lanes, id, expected);
                            drop(lanes);
                            drop(finished); // Stop a review outside the lanes lock.
                        });

                        let notifier = self.clone();
                        let notify = Arc::new(move || notifier.wake());
                        let runtime = events::EventRuntime {
                            send,
                            snapshot,
                            spawn_worker,
                            resume_worker,
                            on_kickoff,
                            on_terminal,
                            notify,
                        };
                        thread::spawn(move || events::run(state, binding, stop, runtime));
                    }
                }
                let _ = reporter.tick(&self.store, Instant::now() + Duration::from_secs(5));
            }
            let pending = reporter.has_pending().unwrap_or(false);
            let deadline = Instant::now()
                + if pending {
                    Duration::from_secs(5)
                } else {
                    Duration::from_secs(24 * 60 * 60)
                };
            self.changed.wait_if_unchanged(ticket, deadline);
        }
        for (_, stop) in workers {
            stop.store(true, Ordering::SeqCst);
        }
    }

    /// The send a workspace worker makes for a hosted kickoff to the bound
    /// default agent, after its binding checks. A fenced default is refused
    /// first (CAD-2259); otherwise this is the existing agent_send, without
    /// operator or steering authority.
    pub(super) fn send_hosted_kickoff(self: &Arc<Self>, params: &Value) -> Result<Value> {
        let alias = required_str(params, "alias")?;
        refuse_fenced_default(
            alias,
            &self.store.agent(alias)?.state,
            self.store.has_unknown(alias)?,
        )?;
        self.send_as(params, &|_| Ok(store::Sender::Unattributed))
    }
}

/// CAD-2259: a fenced default agent (`attention`, or holding an unknown
/// message) runs nothing until the operator resumes or unfences it, so a
/// kickoff sent to it would only queue while the board shows the assignment
/// `running`. This refusal is not `binding_cancelled`, so the coordinator
/// reports the claim `blocked` with this text instead. Only these persisted
/// states count: right after a daemon start every enabled managed agent
/// still reads as dead until relaunch, and an idle-stopped agent is
/// auto-resumed for queued work (CAD-413), so neither is refused here.
pub(super) fn refuse_fenced_default(alias: &str, state: &str, has_unknown: bool) -> Result<()> {
    if state != "attention" && !has_unknown {
        return Ok(());
    }
    Err(Error::invalid(
        "default_agent_unavailable",
        format!(
            "The local agent {alias} is fenced and needs the operator, so this kickoff was \
             not queued. Resume or unfence it, or connect another default agent, then \
             connect again to pick this assignment up."
        ),
    ))
}

// A fresh alias belongs to this assignment only. Failed handoff, terminal
// event and teardown of the workspace binding all release the same owner.
struct ReviewOwner {
    shared: Arc<Shared>,
    alias: String,
}

impl Drop for ReviewOwner {
    fn drop(&mut self) {
        self.shared.revoke_review_turn(&self.alias);
        if self.shared.rpc_stop(&json!({"alias": self.alias})).is_err() {
            tracing::warn!(alias = %self.alias, "failed to stop hosted OMP reviewer");
        }
    }
}

struct ActiveHostedLane {
    alias: String,
    issue_id: String,
    spawned: bool,
    review: Option<ReviewOwner>,
    claim: Option<events::ReviewClaim>,
}

fn spawn_agent_instructions(profile_id: Option<&str>) -> Option<String> {
    profile_id.map(|id| format!("Hosted agent profile: {id}"))
}

// Publish claim custody before opening OMP. Snapshot and inbox processing
// can overlap; a cancellation during startup must invalidate this exact slot.
fn reserve_review_slot(
    lanes: &mut std::collections::BTreeMap<String, ActiveHostedLane>,
    assignment_id: &str,
    max_concurrent: u32,
    claim: events::ReviewClaim,
) -> Result<()> {
    reserve_spawn_slot(lanes, assignment_id, max_concurrent)?;
    lanes.get_mut(assignment_id).expect("reserved slot").claim = Some(claim);
    Ok(())
}

fn release_hosted_lane(
    lanes: &mut std::collections::BTreeMap<String, ActiveHostedLane>,
    id: &str,
    expected: Option<&events::ReviewClaim>,
) -> Option<ActiveHostedLane> {
    if lanes.get(id)?.claim.as_ref() != expected {
        return None;
    }
    lanes.remove(id)
}

fn reserve_spawn_slot(
    lanes: &mut std::collections::BTreeMap<String, ActiveHostedLane>,
    assignment_id: &str,
    max_concurrent: u32,
) -> Result<()> {
    let active = lanes
        .values()
        .enumerate()
        .filter(|(_, lane)| lane.spawned)
        .count() as u32;
    if lanes
        .get(assignment_id)
        .is_some_and(|lane| lane.claim.is_some())
    {
        return Err(Error::busy_coded("fenced", "review claim already reserved"));
    }
    let already_reserved = lanes.get(assignment_id).is_some_and(|lane| lane.spawned);
    if !already_reserved && active >= max_concurrent {
        return Err(Error::busy_coded(
            "runner_at_capacity",
            "local runner reached max concurrent spawned lanes",
        ));
    }
    lanes
        .entry(assignment_id.to_string())
        .or_insert_with(|| ActiveHostedLane {
            alias: String::new(),
            issue_id: String::new(),
            spawned: true,
            review: None,
            claim: None,
        })
        .spawned = true;
    Ok(())
}

fn record_hosted_kickoff(
    lanes: &mut std::collections::BTreeMap<String, ActiveHostedLane>,
    alias: &str,
    assignment_id: &str,
    issue_id: &str,
) {
    match lanes.get_mut(assignment_id) {
        Some(existing) => {
            existing.alias = alias.to_string();
            existing.issue_id = issue_id.to_string();
        }
        None => {
            lanes.insert(
                assignment_id.to_string(),
                ActiveHostedLane {
                    alias: alias.to_string(),
                    issue_id: issue_id.to_string(),
                    spawned: false,
                    review: None,
                    claim: None,
                },
            );
        }
    }
}

fn active_issue_for_alias(
    lanes: &std::collections::BTreeMap<String, ActiveHostedLane>,
    alias: &str,
) -> Option<String> {
    lanes
        .values()
        .rev()
        .find(|lane| lane.alias == alias && !lane.issue_id.is_empty())
        .map(|lane| lane.issue_id.clone())
}

fn build_agent_activity_snapshot(
    row_state: Option<&str>,
    issue_id: Option<String>,
    now: &str,
) -> events::AgentActivitySnapshot {
    let status = match row_state {
        Some("busy" | "starting") => "busy",
        Some("attention") => "blocked",
        Some("idle") => "idle",
        _ => "offline",
    };
    let summary = match (status, issue_id.as_deref()) {
        ("busy", Some(id)) => format!("Working on {id}"),
        ("busy", None) => "Busy".to_string(),
        ("blocked", Some(id)) => format!("Needs attention on {id}"),
        ("blocked", None) => "Needs attention".to_string(),
        ("idle", Some(id)) => format!("Assigned to {id}"),
        ("idle", None) => "Idle".to_string(),
        (_, Some(id)) => format!("Offline ({id})"),
        (_, None) => "Offline".to_string(),
    };
    events::AgentActivitySnapshot {
        status: status.to_string(),
        summary: Some(summary),
        issue_id,
        updated_at: Some(now.to_string()),
    }
}

#[cfg(test)]
mod tests {
    use super::{
        active_issue_for_alias, build_agent_activity_snapshot, record_hosted_kickoff,
        refuse_fenced_default, reserve_spawn_slot, spawn_agent_instructions, ActiveHostedLane,
        ServeOptions, Shared,
    };
    use std::collections::BTreeMap;

    #[test]
    fn review_reservation_cancel_requires_exact_claim_before_kickoff() {
        let mut lanes = BTreeMap::new();
        let claim = super::events::ReviewClaim {
            generation: 2,
            claim_id: "claim-current".into(),
        };
        let stale = super::events::ReviewClaim {
            generation: 1,
            claim_id: "claim-old".into(),
        };
        super::reserve_review_slot(&mut lanes, "assignment", 1, claim.clone()).unwrap();
        let lane = lanes.get("assignment").unwrap();
        assert!(lane.spawned);
        assert!(lane.alias.is_empty());
        assert!(lane.issue_id.is_empty());
        assert!(lane.claim.as_ref() == Some(&claim));

        assert!(super::release_hosted_lane(&mut lanes, "assignment", None).is_none());
        assert!(super::release_hosted_lane(&mut lanes, "assignment", Some(&stale)).is_none());
        assert!(reserve_spawn_slot(&mut lanes, "assignment", 1).is_err());
        assert!(lanes.get("assignment").unwrap().claim.as_ref() == Some(&claim));
        assert!(lanes.get("assignment").unwrap().alias.is_empty());

        let released = super::release_hosted_lane(&mut lanes, "assignment", Some(&claim))
            .expect("the matching cancellation releases its reservation");
        assert!(released.claim.as_ref() == Some(&claim));
        assert!(!lanes.contains_key("assignment"));
        assert!(reserve_spawn_slot(&mut lanes, "new-assignment", 1).is_ok());
    }

    #[test]
    fn cad2259_a_fenced_default_refuses_the_kickoff_with_its_reason() {
        for (state, unknown) in [("attention", false), ("attention", true), ("idle", true)] {
            let error = refuse_fenced_default("roster-a", state, unknown).unwrap_err();
            assert_eq!(error.kind(), "rejected", "{state}/{unknown}");
            assert_eq!(error.code(), Some("default_agent_unavailable"));
            let text = error.to_string();
            assert!(
                text.contains("roster-a") && text.contains("not queued"),
                "{text}"
            );
        }
    }

    #[test]
    fn cad2259_a_live_or_stopped_default_still_takes_the_kickoff() {
        for state in ["idle", "busy", "starting", "stopped", "offline"] {
            assert!(
                refuse_fenced_default("roster-a", state, false).is_ok(),
                "{state}"
            );
        }
    }

    #[test]
    fn cad2746_spawn_agent_instructions_carries_profile_id_when_present() {
        assert_eq!(
            spawn_agent_instructions(Some("ap_123")).as_deref(),
            Some("Hosted agent profile: ap_123")
        );
        assert_eq!(spawn_agent_instructions(None), None);
    }

    #[test]
    fn cad2746_activity_snapshot_tracks_issue_and_clears_on_terminal() {
        let mut lanes = BTreeMap::new();
        record_hosted_kickoff(&mut lanes, "seat-a", "hla_seat", "CAD-2746");
        lanes.insert(
            "hla_spawn".to_string(),
            ActiveHostedLane {
                alias: "omp-123".to_string(),
                issue_id: String::new(),
                spawned: true,
                review: None,
                claim: None,
            },
        );
        record_hosted_kickoff(&mut lanes, "omp-123", "hla_spawn", "CAD-2747");

        assert_eq!(
            active_issue_for_alias(&lanes, "seat-a").as_deref(),
            Some("CAD-2746")
        );
        assert_eq!(
            active_issue_for_alias(&lanes, "omp-123").as_deref(),
            Some("CAD-2747")
        );
        assert_eq!(lanes.values().filter(|l| l.spawned).count(), 1);

        let busy = build_agent_activity_snapshot(
            Some("busy"),
            active_issue_for_alias(&lanes, "seat-a"),
            "2026-11-24T08:00:00Z",
        );
        assert_eq!(busy.status, "busy");
        assert_eq!(busy.issue_id.as_deref(), Some("CAD-2746"));
        assert_eq!(busy.summary.as_deref(), Some("Working on CAD-2746"));

        lanes.remove("hla_seat");
        let idle = build_agent_activity_snapshot(
            Some("idle"),
            active_issue_for_alias(&lanes, "seat-a"),
            "2026-11-24T08:05:00Z",
        );
        assert_eq!(idle.status, "idle");
        assert_eq!(idle.issue_id, None);
        assert_eq!(idle.summary.as_deref(), Some("Idle"));
    }

    #[test]
    fn cad2746_reserve_spawn_slot_enforces_cap_and_releases() {
        let mut lanes = BTreeMap::new();
        assert!(reserve_spawn_slot(&mut lanes, "hla_1", 1).is_ok());
        // Duplicate retry on same assignment stays idempotent; second distinct assignment is refused.
        assert!(reserve_spawn_slot(&mut lanes, "hla_1", 1).is_ok());
        let err = reserve_spawn_slot(&mut lanes, "hla_2", 1).unwrap_err();
        assert_eq!(err.code(), Some("runner_at_capacity"));
        lanes.remove("hla_1");
        assert!(reserve_spawn_slot(&mut lanes, "hla_2", 1).is_ok());
    }

    #[test]
    fn cad2777_resume_hosted_worker_enforces_worktree_and_resumes_stopped_worker() {
        let dir = tempfile::Builder::new().prefix("c2777").tempdir().unwrap();
        let pm = dir.path().join("pm");
        crate::issue::Pm::init(&pm).unwrap();
        let wt_a = dir.path().join("wt-a");
        let wt_b = dir.path().join("wt-b");
        std::fs::create_dir_all(&wt_a).unwrap();
        std::fs::create_dir_all(&wt_b).unwrap();
        let opts = ServeOptions::default();
        opts.provider_env
            .set("CADENCE_PM_DIR", pm.to_str().unwrap());
        let shared = Shared::new(dir.path(), &opts).unwrap();
        let cwd_a = wt_a.to_string_lossy().into_owned();
        shared
            .store
            .register_agent(&crate::store::NewAgent {
                alias: "fake-abc123",
                provider: "fake",
                endpoint_kind: "fake",
                role: "worker",
                cwd: &cwd_a,
                sandbox: "read-only",
                instructions: None,
                params: None,
                team_role: None,
                model_policy: None,
            })
            .unwrap();
        shared.store.set_enabled("fake-abc123", false).unwrap();

        let spec = crate::local_assignment::ResumeSpec {
            runner_id: "lri_00000000-0000-4000-8000-000000000001".into(),
            prior_assignment_id: Some("hla_00000000-0000-4000-8000-000000000001".into()),
            lane_alias: Some("fake-abc123".into()),
            target_agent_id: None,
            model: None,
            effort: None,
        };

        // Cross-worktree mismatch fails closed
        let mismatch = shared
            .resume_hosted_worker(&spec, "fake-abc123", &wt_b, false)
            .unwrap_err();
        assert_eq!(mismatch.code(), Some("resume_worktree_mismatch"));

        // Matching worktree invokes try_resume and enables the stopped worker
        let adapter = shared
            .resume_hosted_worker(&spec, "fake-abc123", &wt_a, false)
            .unwrap();
        assert_eq!(adapter, "fake/fake");
        assert!(shared.store.agent("fake-abc123").unwrap().enabled);

        // Shut down spawned actor thread cleanly before tempdir cleanup
        shared
            .closing
            .store(true, std::sync::atomic::Ordering::SeqCst);
        shared.wake();
        let ctls: Vec<_> = shared
            .lifecycle
            .lock()
            .unwrap()
            .agents
            .values()
            .cloned()
            .collect();
        shared.stop_ctls(&ctls);
    }

    #[test]
    fn cad3010_resolve_reviewer_auth_dir_fails_closed_when_missing_or_insecure() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::Builder::new().prefix("c3010").tempdir().unwrap();
        let state = dir.path();
        let profile = "ap_1d02f4ed-601b-4439-8572-27e6d5b7e5ba";
        let org = "fav-limited";

        // Invalid profile_id fails closed.
        let bad_prof =
            super::events::resolve_reviewer_auth_dir(state, org, "../escape").unwrap_err();
        assert_eq!(bad_prof.code(), Some("reviewer_auth_missing"));

        // Missing directory fails closed.
        let err = super::events::resolve_reviewer_auth_dir(state, org, profile).unwrap_err();
        assert_eq!(err.code(), Some("reviewer_auth_missing"));

        let auth = state.join("reviewers").join(profile).join("auth");
        std::fs::create_dir_all(&auth).unwrap();
        std::fs::set_permissions(&auth, std::fs::Permissions::from_mode(0o700)).unwrap();

        // Legacy credential.json alone is NOT enough for hosted CLI commands.
        std::fs::write(auth.join("credential.json"), b"{}").unwrap();
        std::fs::set_permissions(
            auth.join("credential.json"),
            std::fs::Permissions::from_mode(0o600),
        )
        .unwrap();
        assert_eq!(
            super::events::resolve_reviewer_auth_dir(state, org, profile)
                .unwrap_err()
                .code(),
            Some("reviewer_auth_missing")
        );

        // Non-private dir fails closed even with cli-<org>.json.
        let cred = auth.join(format!("cli-{org}.json"));
        std::fs::write(&cred, b"{}").unwrap();
        std::fs::set_permissions(&cred, std::fs::Permissions::from_mode(0o600)).unwrap();
        std::fs::set_permissions(&auth, std::fs::Permissions::from_mode(0o755)).unwrap();
        assert_eq!(
            super::events::resolve_reviewer_auth_dir(state, org, profile)
                .unwrap_err()
                .code(),
            Some("reviewer_auth_missing")
        );

        // Non-private file fails closed.
        std::fs::set_permissions(&auth, std::fs::Permissions::from_mode(0o700)).unwrap();
        std::fs::set_permissions(&cred, std::fs::Permissions::from_mode(0o644)).unwrap();
        assert_eq!(
            super::events::resolve_reviewer_auth_dir(state, org, profile)
                .unwrap_err()
                .code(),
            Some("reviewer_auth_missing")
        );

        // Valid private directory + private cli-<org>.json succeeds.
        std::fs::set_permissions(&cred, std::fs::Permissions::from_mode(0o600)).unwrap();
        assert_eq!(
            super::events::resolve_reviewer_auth_dir(state, org, profile).unwrap(),
            auth
        );
    }

    #[test]
    fn cad3010_rpc_register_refuses_caller_cadence_auth_dir() {
        let dir = tempfile::Builder::new()
            .prefix("c3010rpc")
            .tempdir()
            .unwrap();
        let pm = dir.path().join("pm");
        let wt = dir.path().join("wt");
        std::fs::create_dir_all(&wt).unwrap();
        crate::issue::Pm::init(&pm).unwrap();
        let opts = ServeOptions::default();
        opts.provider_env
            .set("CADENCE_PM_DIR", pm.to_str().unwrap());
        let shared = std::sync::Arc::new(Shared::new(dir.path(), &opts).unwrap());
        for (key, value) in [
            ("cadence_auth_dir", "/tmp/evil"),
            ("omp_review_role", "reviewer"),
        ] {
            let err = shared
                .rpc_register(
                    &serde_json::json!({
                        "alias": "rev-injected",
                        "provider": "omp",
                        "endpoint_kind": "managed",
                        "role": "reviewer",
                        "cwd": wt.to_str().unwrap(),
                        "params": serde_json::json!({ (key): value }).to_string(),
                    }),
                    std::process::id(),
                )
                .unwrap_err();
            assert!(err.to_string().contains(key), "{err}");
        }
    }

    #[test]
    fn omp_review_role_rejects_denied_model_before_registration() {
        let dir = tempfile::tempdir().unwrap();
        let pm = dir.path().join("pm");
        let wt = dir.path().join("wt");
        std::fs::create_dir_all(&wt).unwrap();
        crate::issue::Pm::init(&pm).unwrap();

        let denied = format!("synthetic-{}/model-{}", "provider", 1);
        let allowed = format!("synthetic-{}/model-{}", "provider", 2);
        let yaml = pm.join("pm.yaml");
        let mut contents = std::fs::read_to_string(&yaml).unwrap();
        contents.push_str(&format!(
            "\npi:\n  models:\n    allow: ['{allowed}']\n    worker_allow: ['{allowed}']\n"
        ));
        std::fs::write(&yaml, contents).unwrap();

        let script = dir.path().join("omp-stub.sh");
        let calls = dir.path().join("calls");
        let response = serde_json::json!({
            "key": "task.agentModelOverrides",
            "value": {"security-reviewer": denied},
            "type": "object",
            "description": "synthetic"
        });
        std::fs::write(
            &script,
            format!(
                "[ \"$PWD\" = / ] && [ \"$*\" = 'config get task.agentModelOverrides --json' ] || exit 7\nprintf 'config\\n' >> '{}'\nprintf '%s' '{}'\n",
                calls.display(),
                response
            ),
        )
        .unwrap();
        let opts = ServeOptions {
            provider_env: crate::adapter::ProviderEnv::refusing_providers(),
            ..ServeOptions::default()
        };
        opts.provider_env
            .set("CADENCE_PM_DIR", pm.to_str().unwrap());
        opts.provider_env.set(
            "CADENCE_PI_COMMAND",
            format!("/bin/sh {}", script.display()),
        );
        let shared = std::sync::Arc::new(Shared::new(dir.path(), &opts).unwrap());
        shared.store.import_legacy_settings(&pm).unwrap();
        let policy = shared.stored_pi_policy().unwrap().unwrap();
        assert!(crate::pi_policy::require_allowed(Some(&policy), "worker", &allowed).is_ok());
        assert!(crate::pi_policy::require_allowed(Some(&policy), "worker", &denied).is_err());
        let before = shared.store.agents().unwrap().len();

        let spec = crate::local_assignment::SpawnSpec {
            runner_id: "lri_00000000-0000-4000-8000-000000000001".into(),
            provider: "omp".into(),
            model: None,
            effort: None,
            review_role: Some("security-reviewer".into()),
            repo: "example/repository".into(),
            profile_id: Some("ap_1d02f4ed-601b-4439-8572-27e6d5b7e5ba".into()),
            review_id: Some("revjob_00000000-0000-4000-8000-000000000001".into()),
            slot: Some("spec".into()),
            target: Some("pr:example/repository#1@aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa".into()),
            brief: Some("Review the change".into()),
        };
        let error = shared
            .spawn_hosted_worker("test-org", &spec, &wt)
            .unwrap_err();
        let text = error.to_string();
        assert!(
            text.contains("OMP review launch policy refused the configured role"),
            "{text}"
        );
        assert!(!text.contains(&denied), "{text}");
        assert!(!text.contains(&allowed), "{text}");
        assert!(!text.contains("worker_allow"), "{text}");
        assert_eq!(std::fs::read_to_string(calls).unwrap(), "config\n");
        assert_eq!(shared.store.agents().unwrap().len(), before);
        assert!(shared.lifecycle.lock().unwrap().agents.is_empty());
    }

    #[test]
    fn omp_hosted_review_honors_host_confinement() {
        let dir = tempfile::tempdir().unwrap();
        let pm = dir.path().join("pm");
        crate::issue::Pm::init(&pm).unwrap();
        let opts = ServeOptions {
            provider_env: crate::adapter::ProviderEnv::refusing_providers(),
            ..ServeOptions::default()
        };
        opts.provider_env
            .set("CADENCE_PM_DIR", pm.to_str().unwrap());
        let shared = Shared::new(dir.path(), &opts).unwrap();
        assert!(!shared.hosted_review_confined().unwrap());
        let yaml = pm.join("pm.yaml");
        std::fs::write(&yaml, "schema: 1\nhost:\n  confine_pi_workers: true\n").unwrap();
        assert!(shared.hosted_review_confined().unwrap());
        std::fs::write(&yaml, "schema: 1\nhost:\n  confine_pi_workers: invalid\n").unwrap();
        assert!(shared.hosted_review_confined().is_err());
    }

    #[test]
    fn omp_review_role_rejects_unverified_startup_before_prompt() {
        check_omp_review_startup("wrong-model");
        check_omp_review_startup("wrong-effort");
        check_omp_review_startup("effort-changed");
        check_omp_review_startup("effort-missing");
        check_omp_review_startup("verified");
        check_omp_review_startup("gateway-wrong-transport");
        check_omp_review_startup("gateway-wrong-url");
        check_omp_review_startup("gateway-verified");
    }

    // Independent acceptance: forbidden routing must stop the real launch before
    // either the gateway or the reviewer process can start.
    #[test]
    fn cad3199_omp_gateway_refuses_account_pools_and_fallbacks_before_start() {
        for scenario in [
            "gateway-pool",
            "gateway-chain-exact",
            "gateway-chain-wildcard",
            "gateway-chain-default",
        ] {
            check_omp_review_startup(scenario);
        }
    }

    #[cfg(feature = "test-seam")]
    #[test]
    fn cad3199_agent_set_cannot_change_daemon_review_bindings() {
        use crate::test_seam::{scoped, Asserted};

        let dir = tempfile::tempdir().unwrap();
        let pm = dir.path().join("pm");
        crate::issue::Pm::init(&pm).unwrap();
        let opts = ServeOptions {
            test_seam: true,
            ..ServeOptions::default()
        };
        opts.provider_env
            .set("CADENCE_PM_DIR", pm.to_str().unwrap());
        let shared = Shared::new(dir.path(), &opts).unwrap();
        let original = serde_json::json!({
            "cadence_auth_dir": "/synthetic/private/auth",
            "omp_review_role": "security-reviewer"
        });
        shared
            .store
            .register_agent(&crate::store::NewAgent {
                alias: "reviewer",
                provider: "omp",
                endpoint_kind: "managed",
                role: "reviewer",
                cwd: dir.path().to_str().unwrap(),
                sandbox: "read-only",
                instructions: None,
                params: Some(&original.to_string()),
                team_role: None,
                model_policy: None,
            })
            .unwrap();

        let pid = std::process::id();
        // The same operator and endpoint can make an otherwise permitted change.
        scoped(Asserted::Operator, || {
            shared.dispatch(
                "agent_set",
                &serde_json::json!({"alias": "reviewer", "patch": {"gc_keep": true}}),
                pid,
            )
        })
        .expect("operator must be authorized to set an ordinary field");
        let before = shared.store.agent("reviewer").unwrap().params;
        assert_eq!(before, Some(original));
        for key in ["cadence_auth_dir", "omp_review_role"] {
            for value in [serde_json::Value::Null, serde_json::json!("replacement")] {
                for next_launch in [false, true] {
                    let request = serde_json::json!({
                        "alias": "reviewer",
                        "patch": {(key): value.clone()},
                        "next_launch": next_launch,
                    });
                    let error = scoped(Asserted::Operator, || {
                        shared.dispatch("agent_set", &request, pid)
                    })
                    .expect_err("daemon-owned binding must not be mutable");
                    assert!(error.to_string().contains(key), "{error}");
                    assert_eq!(shared.store.agent("reviewer").unwrap().params, before);
                }
            }
        }
    }

    #[cfg(feature = "test-seam")]
    #[test]
    fn cad3199_review_refresh_rejects_forgery_and_non_review_callers() {
        use crate::test_seam::{scoped, Asserted};
        let dir = tempfile::tempdir().unwrap();
        let pm = dir.path().join("pm");
        crate::issue::Pm::init(&pm).unwrap();
        let opts = ServeOptions {
            test_seam: true,
            provider_env: crate::adapter::ProviderEnv::refusing_providers(),
            ..ServeOptions::default()
        };
        opts.provider_env
            .set("CADENCE_PM_DIR", pm.to_str().unwrap());
        let shared = Shared::new(dir.path(), &opts).unwrap();
        for (alias, role) in [("worker", "worker"), ("reviewer", "reviewer")] {
            shared
                .store
                .register_agent(&crate::store::NewAgent {
                    alias,
                    provider: "omp",
                    endpoint_kind: "managed",
                    role,
                    cwd: dir.path().to_str().unwrap(),
                    sandbox: "read-only",
                    instructions: None,
                    params: None,
                    team_role: None,
                    model_policy: None,
                })
                .unwrap();
        }
        let pid = std::process::id();
        for (caller, request, expected) in [
            (
                Asserted::Operator,
                serde_json::json!({"org": "example", "turn_id": "turn"}),
                "a live assigned OMP reviewer is required",
            ),
            (
                Asserted::Agent("worker".into()),
                serde_json::json!({"org": "example", "turn_id": "turn"}),
                "a live assigned OMP reviewer is required",
            ),
            (
                Asserted::Agent("reviewer".into()),
                serde_json::json!({"org": "example", "alias": "worker"}),
                "hosted review refresh accepts only org and turn_id",
            ),
            (
                Asserted::Agent("reviewer".into()),
                serde_json::json!({"org": "example", "assignment_id": "forged"}),
                "hosted review refresh accepts only org and turn_id",
            ),
        ] {
            let error = scoped(caller, || {
                shared.dispatch("hosted_review_refresh", &request, pid)
            })
            .expect_err("untrusted refresh must be refused before self-login");
            assert!(error.to_string().contains(expected), "{error}");
        }
    }

    #[cfg(feature = "test-seam")]
    #[test]
    fn cad3199_review_refresh_rejects_tampered_binding_and_revoked_turn() {
        use crate::daemon::ReviewAuthority;
        use crate::local_assignment::{
            reporting::{self, ReviewKickoffMeta},
            Kickoff,
        };
        use crate::test_seam::{scoped, Asserted};
        use serde_json::{json, Value};

        let dir = tempfile::tempdir().unwrap();
        let pm = dir.path().join("pm");
        crate::issue::Pm::init(&pm).unwrap();
        let opts = ServeOptions {
            test_seam: true,
            ..ServeOptions::default()
        };
        opts.provider_env
            .set("CADENCE_PM_DIR", pm.to_str().unwrap());
        let shared = Shared::new(dir.path(), &opts).unwrap();
        shared
            .store
            .register_agent(&crate::store::NewAgent {
                alias: "reviewer",
                provider: "omp",
                endpoint_kind: "managed",
                role: "reviewer",
                cwd: dir.path().to_str().unwrap(),
                sandbox: "read-only",
                instructions: None,
                params: Some(r#"{"omp_review_role":"reviewer"}"#),
                team_role: None,
                model_policy: None,
            })
            .unwrap();
        let kickoff = Kickoff {
            alias: "reviewer",
            issue_id: "CAD-1",
            assignment_id: "hla_00000000-0000-4000-8000-000000000001",
            claim_id: "hlc_00000000-0000-4000-8000-000000000001",
            generation: 1,
            worktree: "/tmp/review",
            message_id: "review-msg",
            organization_id: "ws_1",
            audience: "https://example.test",
            subject_id: Some("usr_1"),
            issuer: Some("https://issuer.test"),
            profile_id: Some("ap_1"),
            action: "start",
            note: None,
            task_bundle: None,
            review: Some(ReviewKickoffMeta {
                review_id: "rev_1".into(),
                harness: "omp".into(),
                slot: None,
                target: Some("pr:example/repo#1@aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa".into()),
                brief: None,
                profile_id: Some("ap_1".into()),
                omp_review_role: Some("reviewer".into()),
            }),
        };
        reporting::store_kickoff_binding(
            dir.path(),
            "example",
            "https://example.test",
            &kickoff,
            "body",
        )
        .unwrap();
        let binding = reporting::hosted_binding_target(dir.path(), "review-msg")
            .unwrap()
            .unwrap();
        let authority = ReviewAuthority {
            binding: binding.clone(),
            issue_id: kickoff.issue_id.into(),
            profile_id: "ap_1".into(),
            review_id: "rev_1".into(),
            review_target: kickoff.review.as_ref().unwrap().target.clone().unwrap(),
        };
        shared
            .reserve_review_turn("reviewer", "review-msg", "body", Some(authority.clone()))
            .unwrap();
        let mut changed = authority.clone();
        changed.binding.claim_id = "hlc_other".into();
        assert!(shared
            .reserve_review_turn("reviewer", "review-msg", "body", Some(changed))
            .is_err());
        shared
            .check_review_turn("reviewer", "review-msg", "body", true)
            .unwrap();
        assert!(
            shared
                .active_review_authority("reviewer", "review-msg")
                .as_ref()
                == Some(&authority)
        );
        shared
            .store
            .enqueue("reviewer", "body", None, "review-msg", "user")
            .unwrap();
        shared
            .store
            .mark_running("review-msg", "turn-secret")
            .unwrap();
        let pid = std::process::id();
        let call = |turn: &str| {
            scoped(Asserted::Agent("reviewer".into()), || {
                shared.dispatch(
                    "hosted_review_refresh",
                    &json!({"org":"example", "turn_id":turn}),
                    pid,
                )
            })
        };
        let identity = scoped(Asserted::Agent("reviewer".into()), || {
            shared.dispatch("agent_identity", &json!({}), pid)
        })
        .unwrap();
        assert_eq!(identity["hosted_review_role"], true);
        assert_eq!(identity["running"][0]["turn_id"], "turn-secret");
        assert!(call("other-turn").is_err());

        let path = dir.path().join("hosted-assignments/review-msg.bind");
        let original = std::fs::read(&path).unwrap();
        // This is the same gate immediately preceding mint; test its success
        // without consulting the daemon operator's actual login.
        super::super::dispatch::verify_review_binding(
            dir.path(),
            "review-msg",
            "example",
            "reviewer",
            &binding,
        )
        .unwrap();
        for field in [
            "org",
            "endpoint",
            "organization_id",
            "subject_id",
            "issuer",
            "assignment_id",
            "claim_id",
            "generation",
            "work_kind",
            "omp_review_role",
        ] {
            let mut altered: Value = serde_json::from_slice(&original).unwrap();
            altered[field] = if field == "generation" {
                json!(2)
            } else {
                json!("forged")
            };
            std::fs::write(&path, serde_json::to_vec(&altered).unwrap()).unwrap();
            let gate_error = super::super::dispatch::verify_review_binding(
                dir.path(),
                "review-msg",
                "example",
                "reviewer",
                &binding,
            )
            .expect_err("changed binding must fail the mint gate");
            assert!(
                gate_error
                    .to_string()
                    .contains("a live assigned OMP reviewer is required"),
                "changed {field} gate returned {gate_error}"
            );
            let error = call("turn-secret").expect_err("changed binding must be refused");
            assert!(
                error
                    .to_string()
                    .contains("a live assigned OMP reviewer is required"),
                "changed {field} returned {error}"
            );
        }
        std::fs::write(&path, original).unwrap();
        shared.revoke_review_turn("reviewer");
        assert!(call("turn-secret").is_err());
        assert!(shared
            .active_review_authority("reviewer", "review-msg")
            .is_none());
    }

    fn check_omp_review_startup(scenario: &str) {
        let dir = tempfile::tempdir().unwrap();
        let pm = dir.path().join("pm");
        let wt = dir.path().join("wt");
        std::fs::create_dir_all(&wt).unwrap();
        crate::issue::Pm::init(&pm).unwrap();

        let provider = format!("synthetic-{}", "provider");
        let requested = format!("{provider}/model-{}", 1);
        let fallback = format!("model-{}", 2);
        let yaml = pm.join("pm.yaml");
        let mut contents = std::fs::read_to_string(&yaml).unwrap();
        contents.push_str(&format!(
            "\npi:\n  models:\n    allow: ['{requested}']\n    worker_allow: ['{requested}']\n"
        ));
        std::fs::write(&yaml, contents).unwrap();

        let script = dir.path().join("omp-rpc.py");
        let calls = dir.path().join("calls");
        let gateway_scenario = scenario.starts_with("gateway-");
        let gateway_node = dir.path().join("fake-node");
        let gateway_pid = dir.path().join("gateway-pid");
        let gateway_home = dir.path().join("gateway-home");
        if gateway_scenario {
            use std::os::unix::fs::PermissionsExt;
            let node_body = r#"#!/usr/bin/python3
import json, os, socket, sys
assert sys.argv[1:3] == ["--input-type=module", "-e"]
assert sys.argv[4] == "--"
with open(PIDFILE, "w", encoding="utf-8") as f:
    f.write(str(os.getpid()))
server = socket.socket()
server.bind(("127.0.0.1", 0))
server.listen()
print(json.dumps({"port": server.getsockname()[1], "token": "a" * 64}), flush=True)
while True:
    conn, _ = server.accept()
    with conn:
        request = conn.recv(4096)
        if b"Bearer " + b"a" * 64 in request:
            conn.sendall(b"HTTP/1.0 200 OK\r\nContent-Length: 2\r\n\r\nOK")
"#
            .replace(
                "PIDFILE",
                &serde_json::to_string(&gateway_pid.to_string_lossy()).unwrap(),
            );
            std::fs::write(&gateway_node, node_body).unwrap();
            std::fs::set_permissions(&gateway_node, std::fs::Permissions::from_mode(0o700))
                .unwrap();
        }
        let config = serde_json::json!({
            "key": "task.agentModelOverrides",
            "value": {"security-reviewer": format!("{requested}:high")},
            "type": "object",
            "description": "synthetic"
        });
        let pools = if scenario == "gateway-pool" {
            serde_json::json!({"security-reviewer": ["synthetic-account"]})
        } else {
            serde_json::json!({})
        };
        let chains = match scenario {
            "gateway-chain-exact" => serde_json::json!({(requested.clone()): ["synthetic/other"]}),
            "gateway-chain-wildcard" => {
                serde_json::json!({(format!("{provider}/*")): ["synthetic/other"]})
            }
            "gateway-chain-default" => serde_json::json!({"default": ["synthetic/other"]}),
            _ => serde_json::json!({}),
        };
        let script_body = r#"
import json, os, socket, sys, urllib.parse
calls = CALLS
if len(sys.argv) == 5 and sys.argv[1:3] == ["config", "get"] and sys.argv[4] == "--json":
    key = sys.argv[3]
    if key == "task.agentModelOverrides":
        config = json.loads(CONFIG)
        if os.path.exists(calls + ".revoked"):
            config["value"].clear()
    elif key in ("task.agentAccountPools", "retry.fallbackChains"):
        value = json.loads(POOLS if key == "task.agentAccountPools" else CHAINS)
        config = {"key": key, "value": value, "type": "object", "description": "synthetic"}
    else:
        sys.exit(7)
    print(json.dumps(config))
    sys.exit(0)
with open(calls + ".worker", "w", encoding="utf-8") as f:
    f.write("started")
assert os.environ["PI_CODING_AGENT_DIR"].endswith("/pi")
model = sys.argv[sys.argv.index("--model") + 1]
assert model == EXPECTED
scenario = SCENARIO
gateway = scenario.startswith("gateway-")
if gateway:
    config_dir = os.environ["PI_CODING_AGENT_DIR"]
    with open(os.path.join(config_dir, "models.yml"), encoding="utf-8") as f:
        private = json.load(f)["providers"][PROVIDER]
    assert private["transport"] == "pi-native"
    assert private["apiKey"] == "a" * 64
    endpoint = urllib.parse.urlparse(private["baseUrl"])
    assert endpoint.scheme == "http" and endpoint.hostname == "127.0.0.1"
    with socket.create_connection((endpoint.hostname, endpoint.port), timeout=2) as conn:
        conn.sendall(("GET / HTTP/1.0\r\nAuthorization: Bearer " + private["apiKey"] + "\r\n\r\n").encode())
        assert conn.recv(4096).endswith(b"\r\n\r\nOK")
    with open(GATEWAY_HOME, "w", encoding="utf-8") as f:
        f.write(os.path.dirname(config_dir))
observations = 0
for line in sys.stdin:
    request = json.loads(line)
    kind = request.get("type")
    with open(calls, "a", encoding="utf-8") as log:
        log.write(kind + "\n")
    data = {}
    if kind == "get_commands":
        data = {"commands": []}
    elif kind == "get_state":
        observations += 1
        data = {"sessionId": "synthetic-session",
                "thinkingLevel": "low" if scenario == "wrong-effort" else "high",
                "model": {"provider": PROVIDER, "id": FALLBACK if scenario == "wrong-model" else model.split("/", 1)[1]}}
        if gateway:
            data["model"]["transport"] = "wrong" if scenario == "gateway-wrong-transport" else private["transport"]
            data["model"]["baseUrl"] = "http://127.0.0.1:1" if scenario == "gateway-wrong-url" else private["baseUrl"]
        if observations > 1 and scenario == "effort-changed":
            data["thinkingLevel"] = "low"
        if observations > 1 and scenario == "effort-missing":
            del data["thinkingLevel"]
    elif kind != "set_thinking_level":
        sys.exit(9)
    print(json.dumps({"id": request.get("id"), "type": "response",
                      "command": kind, "success": True, "data": data}), flush=True)
"#
        .replace("CALLS", &serde_json::to_string(&calls.to_string_lossy()).unwrap())
        .replace("CONFIG", &serde_json::to_string(&config.to_string()).unwrap())
        .replace("POOLS", &serde_json::to_string(&pools.to_string()).unwrap())
        .replace("CHAINS", &serde_json::to_string(&chains.to_string()).unwrap())
        .replace("EXPECTED", &serde_json::to_string(&requested).unwrap())
        .replace("SCENARIO", &serde_json::to_string(&scenario).unwrap())
        .replace("GATEWAY_HOME", &serde_json::to_string(&gateway_home.to_string_lossy()).unwrap())
        .replace("PROVIDER", &serde_json::to_string(&provider).unwrap())
        .replace("FALLBACK", &serde_json::to_string(&fallback).unwrap());
        std::fs::write(&script, script_body).unwrap();

        let opts = ServeOptions {
            provider_env: crate::adapter::ProviderEnv::refusing_providers(),
            ..ServeOptions::default()
        };
        opts.provider_env
            .set("CADENCE_PM_DIR", pm.to_str().unwrap());
        opts.provider_env.set(
            "CADENCE_PI_COMMAND",
            format!("/usr/bin/python3 {}", script.display()),
        );
        if gateway_scenario {
            opts.provider_env
                .set("CADENCE_OMP_REVIEW_NODE", gateway_node.to_str().unwrap());
        }
        let shared = std::sync::Arc::new(Shared::new(dir.path(), &opts).unwrap());
        shared.store.import_legacy_settings(&pm).unwrap();
        let policy = shared.stored_pi_policy().unwrap().unwrap();
        assert!(crate::pi_policy::require_allowed(Some(&policy), "worker", &requested).is_ok());

        let spec = crate::local_assignment::SpawnSpec {
            runner_id: "lri_00000000-0000-4000-8000-000000000001".into(),
            provider: "omp".into(),
            model: None,
            effort: None,
            review_role: Some("security-reviewer".into()),
            repo: "example/repository".into(),
            profile_id: Some("ap_1d02f4ed-601b-4439-8572-27e6d5b7e5ba".into()),
            review_id: Some("revjob_00000000-0000-4000-8000-000000000001".into()),
            slot: Some("spec".into()),
            target: Some("pr:example/repository#1@aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa".into()),
            brief: Some("Review the change".into()),
        };
        let result = shared.spawn_hosted_worker("test-org", &spec, &wt);
        let agents = shared.store.agents().unwrap();
        let reviewer = agents.iter().find(|agent| agent.provider == "omp").unwrap();
        if matches!(
            scenario,
            "gateway-pool"
                | "gateway-chain-exact"
                | "gateway-chain-wildcard"
                | "gateway-chain-default"
        ) {
            let error = result.expect_err("unsafe route must refuse startup");
            assert!(
                error.to_string().contains("startup was not verified"),
                "{error}"
            );
            assert!(!reviewer.enabled);
            assert!(
                !gateway_pid.exists(),
                "gateway must not start for {scenario}"
            );
            assert!(
                !calls.with_extension("worker").exists(),
                "worker must not start for {scenario}"
            );
            assert!(shared.store.messages(&reviewer.alias).unwrap().is_empty());
            return;
        }
        if scenario == "verified" || scenario == "gateway-verified" {
            let (alias, _) = result.unwrap();
            if gateway_scenario {
                let home = std::fs::read_to_string(&gateway_home).unwrap();
                assert!(std::path::Path::new(&home).is_dir());
                let resume = crate::local_assignment::ResumeSpec {
                    runner_id: spec.runner_id.clone(),
                    prior_assignment_id: Some("hla_00000000-0000-4000-8000-000000000001".into()),
                    lane_alias: Some(alias.clone()),
                    target_agent_id: None,
                    model: None,
                    effort: None,
                };
                let error = shared
                    .resume_hosted_worker(&resume, &alias, &wt, false)
                    .unwrap_err();
                assert_eq!(error.code(), Some("review_resume_refused"));
            }
            if gateway_scenario {
                drop(super::ReviewOwner {
                    shared: std::sync::Arc::clone(&shared),
                    alias: alias.clone(),
                });
                assert!(!shared.store.agent(&alias).unwrap().enabled);
            } else {
                shared
                    .rpc_stop(&serde_json::json!({"alias": alias}))
                    .unwrap();
            }
            assert_eq!(reviewer.model.as_deref(), Some(requested.as_str()));
            assert_eq!(reviewer.effort.as_deref(), Some("high"));
            if !gateway_scenario {
                std::fs::write(calls.with_extension("revoked"), "").unwrap();
                assert!(shared.try_resume(&alias).unwrap());
                let (live, state) = shared.wait_open_outcome(&alias);
                let reopened = shared.store.agent(&alias).unwrap();
                shared
                    .rpc_stop(&serde_json::json!({"alias": alias}))
                    .unwrap();
                assert!(!live);
                assert_eq!(state, "attention");
                assert!(
                    reopened
                        .error
                        .as_deref()
                        .is_some_and(|e| e.contains("no configured model")),
                    "{:?}",
                    reopened.error
                );
            } else {
                assert!(shared.try_resume(&alias).unwrap());
                let (live, state) = shared.wait_open_outcome(&alias);
                let reopened = shared.store.agent(&alias).unwrap();
                shared
                    .rpc_stop(&serde_json::json!({"alias": alias}))
                    .unwrap();
                assert!(!live);
                assert_eq!(state, "attention");
                assert!(
                    reopened
                        .error
                        .as_deref()
                        .is_some_and(|e| e.contains("assigned")),
                    "{:?}",
                    reopened.error
                );
            }
        } else {
            let text = result.unwrap_err().to_string();
            assert!(
                text.contains("OMP reviewer startup was not verified"),
                "{text}"
            );
            assert!(!reviewer.enabled);
        }
        let calls = std::fs::read_to_string(calls)
            .unwrap_or_else(|_| panic!("worker did not open: {:?}", reviewer.error));
        assert!(
            calls.lines().any(|call| call == "set_thinking_level"),
            "{calls}"
        );
        assert!(calls.lines().any(|call| call == "get_state"), "{calls}");
        assert!(!calls.lines().any(|call| call == "prompt"), "{calls}");
        assert!(shared.store.messages(&reviewer.alias).unwrap().is_empty());
        if gateway_scenario {
            let home = std::fs::read_to_string(gateway_home).unwrap();
            assert!(!std::path::Path::new(&home).exists());
            let pid: libc::pid_t = std::fs::read_to_string(gateway_pid)
                .unwrap()
                .parse()
                .unwrap();
            // SAFETY: signal 0 only checks process existence and sends no signal.
            assert_eq!(unsafe { libc::kill(pid, 0) }, -1);
            assert_eq!(
                std::io::Error::last_os_error().raw_os_error(),
                Some(libc::ESRCH)
            );
        }
    }

    #[test]
    fn cad3030_review_spawn_allows_agy_without_per_profile_enrollment_and_enforces_reviewer_role() {
        let dir = tempfile::Builder::new()
            .prefix("c3030rev")
            .tempdir()
            .unwrap();
        let pm = dir.path().join("pm");
        let wt = dir.path().join("wt");
        std::fs::create_dir_all(&wt).unwrap();
        crate::issue::Pm::init(&pm).unwrap();
        let opts = ServeOptions::default();
        opts.provider_env
            .set("CADENCE_PM_DIR", pm.to_str().unwrap());
        opts.provider_env.set("CADENCE_AGY_COMMAND", "/bin/false");
        let shared = std::sync::Arc::new(Shared::new(dir.path(), &opts).unwrap());

        let spec = crate::local_assignment::SpawnSpec {
            runner_id: "lri_00000000-0000-4000-8000-000000000001".into(),
            provider: "agy".into(),
            model: None,
            effort: None,
            review_role: None,
            repo: "favcrm/cadence".into(),
            profile_id: Some("ap_1d02f4ed-601b-4439-8572-27e6d5b7e5ba".into()),
            review_id: Some("revjob_00000000-0000-4000-8000-000000000001".into()),
            slot: Some("spec".into()),
            target: Some("pr:favcrm/cadence#1@aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa".into()),
            brief: Some("Check spec".into()),
        };

        // Zero-enrollment: no reviewers/<ap_id>/auth on disk -> succeeds and registers reviewer/read-only.
        let (alias, adapter) = shared
            .spawn_hosted_worker("fav-limited", &spec, &wt)
            .expect("agy review spawn succeeds without per-profile enrollment");
        assert_eq!(adapter, "agy/managed");
        let agent = shared.store.agent(&alias).unwrap();
        assert_eq!(agent.role, "reviewer");
        assert_eq!(agent.sandbox, "read-only");
        assert!(agent
            .params
            .as_ref()
            .and_then(|p| p.get("cadence_auth_dir"))
            .is_none());

        // PTY harness and managed harnesses without reviewer auth/plan isolation are refused.
        for (unsupported_provider, want_fragment) in [
            ("cursor", "terminal pane"),
            ("claude", "agy/managed, omp/managed, or pi/managed"),
            ("codex", "agy/managed, omp/managed, or pi/managed"),
        ] {
            let mut bad_spec = spec.clone();
            bad_spec.provider = unsupported_provider.into();
            let bad_err = shared
                .spawn_hosted_worker("fav-limited", &bad_spec, &wt)
                .unwrap_err();
            assert!(
                bad_err.to_string().contains(want_fragment),
                "{unsupported_provider}: {bad_err}"
            );
        }

        shared
            .closing
            .store(true, std::sync::atomic::Ordering::SeqCst);
        shared.wake();
        let ctls: Vec<_> = shared
            .lifecycle
            .lock()
            .unwrap()
            .agents
            .values()
            .cloned()
            .collect();
        shared.stop_ctls(&ctls);
    }
}
