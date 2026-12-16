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
#[path = "hosted_assignments/tests.rs"]
mod tests;
