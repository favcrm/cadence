//! Operator-owned local app lifecycle and turn-bound dependency artifacts.
use super::*;
use crate::app_run_workflow::LocalWorkflow;
use crate::issue::app_catalog::workspace;
use crate::store::app_runs::{self, LocalRunProvenance, LocalRunRequest};
use std::collections::BTreeMap;
#[path = "app_runs_rpc/host_exec.rs"]
mod host_exec;
#[path = "app_runs_rpc/local_rpc.rs"]
mod local_rpc;

/// Release live dispatch ownership on every exit, including provider failure.
/// The mutex protects only membership, never provider I/O.
struct HostRunInFlight<'a> {
    runs: &'a Mutex<HashSet<String>>,
    id: &'a str,
}

impl Drop for HostRunInFlight<'_> {
    fn drop(&mut self) {
        self.runs
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .remove(self.id);
    }
}

/// Resolve app, context and per-run content in that order. A blank prompt
/// field is a reset request, so it cannot erase a saved or app default.
fn freeze_content_inputs(
    template: &crate::issue::workflow::Template,
    supplied: BTreeMap<String, String>,
    context: Option<&crate::store::app_contexts::ContextConfig>,
) -> (BTreeMap<String, String>, BTreeMap<String, String>) {
    let mut effective: BTreeMap<String, String> = template
        .inputs
        .iter()
        .filter_map(|(key, spec)| {
            spec.default
                .as_ref()
                .map(|value| (key.clone(), value.clone()))
        })
        .collect();
    if let Some(context) = context {
        effective.extend(
            context
                .input_defaults
                .iter()
                .filter(|(key, _)| template.inputs.contains_key(*key))
                .filter(|(key, value)| !value.is_empty() || template.inputs[*key].default.is_none())
                .map(|(key, value)| (key.clone(), value.clone())),
        );
    }
    let origins = template
        .inputs
        .iter()
        .filter(|(_, spec)| spec.default.is_some())
        .map(|(key, _)| {
            let origin = if supplied.get(key).is_some_and(|value| !value.is_empty()) {
                "run_override"
            } else if context.is_some_and(|config| {
                config
                    .input_defaults
                    .get(key)
                    .is_some_and(|value| !value.is_empty())
            }) {
                "context_default"
            } else {
                "app_default"
            };
            (key.clone(), origin.to_string())
        })
        .collect();
    for (key, value) in supplied {
        if !value.is_empty()
            || template
                .inputs
                .get(&key)
                .is_none_or(|spec| spec.default.is_none())
        {
            effective.insert(key, value);
        }
    }
    (effective, origins)
}

/// The installed bundle checks an installation approval rests on: supported
/// host requirements, paired storage declarations, no legacy untyped connection
/// slots and at least one supported local workflow. Shared by explicit approval
/// and the consent an operator install or update records (CAD-1119).
pub(super) fn local_execution_contract(
    files: &BTreeMap<String, String>,
) -> Result<crate::issue::app::Manifest> {
    let manifest = crate::issue::app::parse_manifest(
        files
            .get("app.md")
            .ok_or_else(|| Error::rejected("installation manifest unavailable"))?,
    )?;
    crate::issue::app::validate_storage_members(&manifest, files.keys().map(String::as_str))?;
    manifest.requires.check(&cadence_core::app_compat::host(
        cadence_agent::HOST_VERSION,
    )?)?;
    if !manifest.connections.is_empty() {
        return Err(Error::rejected(
            "local text execution does not support connection capabilities",
        ));
    }
    let mut count = 0;
    for (name, text) in files {
        if name.starts_with("workflows/") {
            LocalWorkflow::validate_template(text)?;
            count += 1;
        }
    }
    if count == 0 {
        return Err(Error::rejected(
            "installed app has no supported local workflow",
        ));
    }
    Ok(manifest)
}

fn library_reference_inputs(inputs: &BTreeMap<String, String>) -> bool {
    inputs.len() == 4
        && [
            "library_asset_id",
            "library_revision",
            "library_sha256",
            "instructions",
        ]
        .iter()
        .all(|key| inputs.get(*key).is_some_and(|value| !value.is_empty()))
}

pub(super) fn library_reference_inputs_value(inputs: &Value) -> bool {
    let Some(object) = inputs.as_object() else {
        return false;
    };
    object.len() == 4
        && [
            "library_asset_id",
            "library_revision",
            "library_sha256",
            "instructions",
        ]
        .iter()
        .all(|key| {
            object
                .get(*key)
                .and_then(Value::as_str)
                .is_some_and(|value| !value.is_empty())
        })
}

impl Shared {
    /// CAD-1123 HP2: create, approve and dispatch in one operator call. The
    /// operator proof was taken by the caller. The approval is the daemon's
    /// own: it binds exactly the snapshot digest this call just created.
    fn start_app_run(self: &Arc<Self>, params: &Value, human: Option<&Value>) -> Result<Value> {
        let install = required_str(params, "install_id")?;
        // CAD-1171: a host-execution run has no owner, so it needs no
        // default team. `create_app_run` applies the floor only when the
        // installed workflow actually declares `execution: agent`.
        let team = super::app_team_state::team_of(&self.state_dir, install)?;
        let expected = params
            .get("expected_quotes")
            .filter(|value| value.is_object())
            .ok_or_else(|| Error::rejected("expected_quotes is required"))?;
        if params.get("inputs").is_some_and(|inputs| {
            inputs
                .as_object()
                .is_none_or(|map| map.values().any(|v| !v.is_string()))
        }) {
            return Err(Error::rejected("inputs must be a string map"));
        }
        let created =
            self.create_app_run_as(params, team.as_ref(), Some(expected), human, false)?;
        let id = created["id"]
            .as_str()
            .ok_or_else(|| Error::internal("created run has no id"))?
            .to_string();
        let mut run = created;
        let mut replayed = run["state"] != "awaiting_approval";
        if !replayed {
            let digest = required_str(&run, "snapshot_digest")?.to_string();
            let approved = self.with_app_run_current(&id, |bundle| {
                self.store
                    .app_run_decide_as(&id, Some(&digest), false, Some(bundle), human)
            });
            // A concurrent start of the same request may have approved first.
            run = match approved {
                Ok(value) => value,
                Err(error) => {
                    let shown = self.store.app_run_show(&id)?;
                    if !matches!(shown["state"].as_str(), Some("approved" | "running")) {
                        return Err(error);
                    }
                    replayed = true;
                    shown
                }
            };
        }
        if matches!(run["state"].as_str(), Some("approved" | "running")) {
            run = self.dispatch_started_run_as(&id, replayed, human)?;
            self.auto_resume_tick();
        }
        Ok(run)
    }

    /// Dispatch the run `app_run_start` just created or approved. A replay
    /// found the run already approved or running, so a worker (or a cancel)
    /// may finish it between that read and this dispatch; the dispatch then
    /// sees a terminal run and refuses it as "approval absent or stale".
    /// For a replay that is the answer the caller would have got a moment
    /// later, so return the run as it now stands. A first start that is
    /// refused still fails.
    #[cfg(test)]
    fn dispatch_started_run(&self, id: &str, replayed: bool) -> Result<Value> {
        self.dispatch_started_run_as(id, replayed, None)
    }

    fn dispatch_started_run_as(
        &self,
        id: &str,
        replayed: bool,
        human: Option<&Value>,
    ) -> Result<Value> {
        match self.dispatch_app_run_as(id, human) {
            Err(error) if replayed => {
                let shown = self.store.app_run_show(id)?;
                match shown["state"].as_str() {
                    Some("succeeded" | "failed" | "cancelled") => Ok(shown),
                    _ => Err(error),
                }
            }
            other => other,
        }
    }

    /// CAD-1365: the verified native creator of this run, frozen into
    /// the immutable snapshot. The trusted host relays the request's
    /// real session credential on `token`/`key`/`origin`; a
    /// credential-less operator connection is honestly
    /// `{kind:"operator"}`. If ANY credential field is present the
    /// complete proof must classify and verify through the existing
    /// `tool_session` seam — a partial, malformed or dead credential
    /// refuses, never an operator fallback. A verified named public
    /// session freezes `{kind:"user", id:<BoardUser.sub>}` and must
    /// carry the operator role, the same public-surface floor
    /// `app_screen_mint` and the media verbs keep. A supplied `key`
    /// must be a string when present; on the public surface the
    /// session check ignores it (`tool_session`'s contract), on
    /// loopback/tailnet a wrong or absent key fails the session proof.
    /// Body-selected creator/user/actor fields never reach here — the
    /// closed field list refuses them.
    fn run_creator(&self, params: &Value) -> Result<Value> {
        let relayed = ["token", "key", "origin"]
            .iter()
            .any(|field| params.get(field).is_some());
        if !relayed {
            return Ok(json!({"kind": "operator"}));
        }
        let token = params
            .get("token")
            .and_then(Value::as_str)
            .ok_or_else(|| Error::rejected("run creation needs a session credential token"))?;
        let key = match params.get("key") {
            None => "",
            Some(value) => value
                .as_str()
                .ok_or_else(|| Error::rejected("run session credential key must be a string"))?,
        };
        let origin = params
            .get("origin")
            .and_then(Value::as_str)
            .and_then(crate::operator_auth::Origin::parse)
            .ok_or_else(|| Error::rejected("run creation needs a classified session origin"))?;
        let (_session, view) = self.tool_session(token, key, origin).ok_or_else(|| {
            Error::rejected("run creation needs a live operator session credential")
        })?;
        if origin == crate::operator_auth::Origin::Public {
            let operator = view
                .user
                .as_ref()
                .is_some_and(crate::operator_auth::BoardUser::is_operator);
            if !operator {
                return Err(Error::rejected(
                    "run creation needs an operator-role public session",
                ));
            }
        }
        Ok(match &view.user {
            Some(user) => json!({"kind": "user", "id": user.sub}),
            None => json!({"kind": "operator"}),
        })
    }

    /// CAD-1868: who a run acts as. Without `sealed_grant` it is the relayed
    /// browser credential (`run_creator`, `account_image_actor`). With it, the
    /// run belongs to a refine standing grant and acts as the grant's sealed
    /// owner `human`: re-proven fresh (`fresh_run_human`), its live public
    /// row read by session reference, the account actor taken from that row's
    /// current hash (`account_image_actor_for_session`) and required to be
    /// that same owner. Any refusal refuses the run; there is no operator
    /// fallback, and a relayed credential cannot ride along.
    fn run_actors(
        &self,
        params: &Value,
        human: Option<&Value>,
        sealed_grant: bool,
    ) -> Result<(Value, Value)> {
        if !sealed_grant {
            return Ok((self.run_creator(params)?, self.account_image_actor(params)?));
        }
        if ["token", "key", "origin", "public_session"]
            .iter()
            .any(|field| params.get(field).is_some())
        {
            return Err(Error::rejected(
                "a standing-grant run carries no session credential",
            ));
        }
        let lapsed = || {
            Error::gate_coded(
                "human_authority_revoked",
                "the board session that allowed this is no longer current; the run is refused",
            )
        };
        let human = human.ok_or_else(lapsed)?;
        self.fresh_run_human(human)?;
        let (Some(sub), Some(company), Some(session)) = (
            human["sub"].as_str(),
            human["company"].as_str(),
            human["session"].as_str(),
        ) else {
            return Err(lapsed());
        };
        let hash = self
            .operator_auth()
            .public_snapshot_by_session_id(session, self.operator_now())
            .map(|snapshot| snapshot.hash)
            .ok_or_else(lapsed)?;
        let actor = self.account_image_actor_for_session(&hash)?;
        if actor["kind"] != "user" || actor["id"] != sub || actor["workspace_id"] != company {
            return Err(lapsed());
        }
        Ok((json!({"kind": "user", "id": sub}), actor))
    }

    /// The one run-creation path: `app_run_create` (owner and workers named by
    /// the caller) and `app_run_start` (owner and workers from the install's
    /// default team, quotes checked against `expected`). Operator proof is the
    /// caller's job.
    pub(super) fn create_app_run_as(
        &self,
        params: &Value,
        team: Option<&super::app_team_state::Team>,
        expected: Option<&Value>,
        human: Option<&Value>,
        sealed_grant: bool,
    ) -> Result<Value> {
        // CAD-1171: a host-execution run names no owner PM — the operator's
        // own click executes its capability steps. An agent run still needs
        // one, from the caller or the install's default team.
        // CAD-1365: resolve the native creator BEFORE any workflow,
        // quote or provider work. A credential-less operator
        // connection (the caller gate already ran) is honestly
        // `{kind:"operator"}`; a relayed credential must fully verify
        // through `tool_session` — partial or invalid proofs refuse,
        // never an operator fallback.
        let (creator, account_actor) = self.run_actors(params, human, sealed_grant)?;
        // Owner resolution needs the installed template's declared
        // execution, so it happens inside the runtime snapshot below.
        if params.get("source_receipt_id").is_some() != params.get("selected_post_id").is_some() {
            return Err(Error::rejected(
                "source receipt and selected post must be supplied together",
            ));
        }
        let id = required_str(params, "install_id")?;
        let name = required_str(params, "workflow")?;
        if !crate::issue::model::valid_tag(name) {
            return Err(Error::rejected("invalid installed workflow name"));
        }
        let mut inputs: BTreeMap<String, String> =
            serde_json::from_value(params.get("inputs").cloned().unwrap_or(json!({})))
                .map_err(|_| Error::rejected("inputs must be a string map"))?;
        let supplied_source = inputs.get("source").cloned();
        if serde_json::to_vec(&inputs)
            .map_err(|e| Error::internal(e.to_string()))?
            .len()
            > 32 * 1024
        {
            return Err(Error::rejected("inputs exceed encoded byte limit"));
        }
        let pm = self.pm_at(&self.pm_dir()?)?;
        let (
            bundle_digest,
            workflow,
            inputs,
            input_origins,
            team_roles,
            owner_pm,
            context,
            binding,
            capabilities,
            requests,
        ) = workspace::with_runtime_snapshot(&pm, id, |row, files| {
            let _custody = self.custody_operation()?;
            let _release = self
                .app_screen
                .app_release_lock
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            let text = files
                .get(&format!("workflows/{name}.md"))
                .ok_or_else(|| Error::rejected("workflow is not in this installed bundle"))?;
            let manifest = crate::issue::app::parse_manifest(
                files
                    .get("app.md")
                    .ok_or_else(|| Error::rejected("installation manifest unavailable"))?,
            )?;
            if manifest.app == "social-content" {
                if name == "image-instagram" && params.get("source_receipt_id").is_none() {
                    return Err(Error::rejected(
                        "Instagram image run needs a selected source receipt",
                    ));
                }
                if name == "image-manual" && params.get("source_receipt_id").is_some() {
                    return Err(Error::rejected(
                        "manual image run takes operator-pasted facts, not a receipt",
                    ));
                }
            }
            let template = crate::issue::workflow::parse_template(text)
                .map_err(|_| Error::rejected("installed workflow declarations refused"))?;
            // CAD-1171/CAD-1365: only an agent workflow needs a team and
            // an owner PM. A host-execution run names no owner — the
            // operator's own click executes the capability — so its
            // effective team is none: `app_run_start` on a host workflow
            // must not require or apply an installation default team,
            // and any supplied `owner_pm` (rejected by the store's
            // host-forbids-owner rule) must not be silently adopted.
            let effective_team = match template.execution {
                crate::issue::workflow::Execution::Host => None,
                crate::issue::workflow::Execution::Agent => {
                    if expected.is_some() && team.is_none() {
                        return Err(Error::rejected(
                            "installation has no default team; set one in Settings",
                        ));
                    }
                    team
                }
            };
            let owner_pm = match effective_team {
                Some(team) => Some(team.owner_pm.clone()),
                None => optional_str(params, "owner_pm").map(str::to_string),
            };
            let mut team_roles: BTreeMap<String, String> = BTreeMap::new();
            if let Some(team) = effective_team {
                // The team is the only source of worker aliases: a
                // caller-supplied value for a team role is a forgery.
                for (role, alias) in &team.roles {
                    if !template.inputs.contains_key(role) {
                        continue;
                    }
                    if inputs.contains_key(role) {
                        return Err(Error::rejected(
                            "team roles come from the installation team, not the request",
                        ));
                    }
                    inputs.insert(role.clone(), alias.clone());
                    // CAD-622: the same pair is frozen as team-role
                    // provenance, so the app-team guard never has to
                    // infer role names from the merged input map.
                    team_roles.insert(role.clone(), alias.clone());
                }
            }
            let context = optional_str(params, "context_id")
                .map(|context| self.store.app_context_proof(id, context))
                .transpose()?;
            if let Some((config, _)) = &context {
                super::app_contexts_rpc::validate_defaults(files, &config.input_defaults)?;
                let defaults: BTreeMap<_, _> = config
                    .input_defaults
                    .iter()
                    .filter(|(key, _)| template.inputs.contains_key(*key))
                    .map(|(key, value)| (key.clone(), value.clone()))
                    .collect();
                crate::issue::workflow::check_context_defaults(text, &defaults)?;
            }
            let (resolved_inputs, input_origins) = freeze_content_inputs(
                &template,
                inputs,
                context.as_ref().map(|(config, _)| config),
            );
            inputs = resolved_inputs;
            if serde_json::to_vec(&inputs)
                .map_err(|e| Error::internal(e.to_string()))?
                .len()
                > 32 * 1024
            {
                return Err(Error::rejected(
                    "effective inputs exceed encoded byte limit",
                ));
            }
            if let (Some(receipt), Some(post)) = (
                optional_str(params, "source_receipt_id"),
                optional_str(params, "selected_post_id"),
            ) {
                let line = self.store.app_selected_source_input(
                    id,
                    context.as_ref().map(|(_, proof)| proof.id.as_str()),
                    receipt,
                    post,
                )?;
                if supplied_source.as_ref().is_some_and(|value| value != &line) {
                    return Err(Error::rejected(
                        "supplied source differs from selected provider post",
                    ));
                }
                inputs.insert("source".into(), line);
            }
            if manifest.app == "social-content"
                && matches!(name, "image-instagram" | "image-manual")
            {
                crate::platform::agenticos_external::image_plan_preflight(
                    &inputs,
                    name == "image-manual",
                )
                .map_err(Error::rejected)?;
            }
            // CAD-1867: a step's `skill: <tag>` is resolved from THIS
            // installed bundle's own file map — the same validator install
            // ran — and frozen into the step, so the snapshot digest covers
            // it. Nothing is written to disk and the live bundle is never
            // consulted again.
            let workflow = LocalWorkflow::parse_installed(text, &inputs, &|tag: &str| {
                crate::issue::app::skill_package(files, tag)
            })
            .map_err(|error| {
                if context.is_some() {
                    Error::rejected("contextual workflow inputs refused")
                } else {
                    error
                }
            })?;
            let binding = workflow
                .publication_slot
                .as_deref()
                .map(|slot| {
                    let manifest =
                        crate::issue::app::parse_manifest(files.get("app.md").ok_or_else(
                            || Error::rejected("installation manifest unavailable"),
                        )?)?;
                    if !manifest.capabilities.contains_key(slot) {
                        return Err(Error::rejected(
                            "workflow publication slot is not declared by this app",
                        ));
                    }
                    self.app_binding_live(
                        id,
                        context.as_ref().map(|(_, proof)| proof.id.as_str()),
                        slot,
                        row,
                        files,
                    )
                })
                .transpose()?
                .flatten();
            let mut capabilities = BTreeMap::new();
            let mut requests = BTreeMap::new();
            for slot in &workflow.capability_slots {
                let manifest = crate::issue::app::parse_manifest(
                    files
                        .get("app.md")
                        .ok_or_else(|| Error::rejected("installation manifest unavailable"))?,
                )?;
                let declared = manifest.capabilities.get(slot).ok_or_else(|| {
                    Error::rejected("run capability slot is not declared by installation")
                })?;
                if !matches!(declared.effect.as_str(), "read" | "draft") {
                    return Err(Error::rejected("run capability slot must be read or draft"));
                }
                let proof = self
                    .app_binding_auto_image(
                        id,
                        context.as_ref().map(|(_, proof)| proof.id.as_str()),
                        slot,
                        &account_actor,
                        row,
                        files,
                    )?
                    .ok_or_else(|| Error::rejected("run capability binding is absent"))?;
                self.app_account_binding_owned(&account_actor, &proof)?;
                let mut request = self.prepare_app_capability_quote(&proof)?;
                if library_reference_inputs(&inputs)
                    && declared.capability == "media.generate"
                    && declared.effect == "draft"
                {
                    request = request.reference_edit();
                }
                requests.insert(slot.clone(), request);
                capabilities.insert(slot.clone(), proof);
            }
            Ok((
                required_str(row, "digest")?.to_owned(),
                workflow,
                inputs,
                input_origins,
                team_roles,
                owner_pm,
                context,
                binding,
                capabilities,
                requests,
            ))
        })?;
        let quotes = requests
            .into_iter()
            .map(|(slot, request)| Ok((slot, request.fetch()?)))
            .collect::<Result<BTreeMap<_, _>>>()?;
        let (creator_now, actor_now) = self.run_actors(params, human, sealed_grant)?;
        if creator_now != creator || actor_now != account_actor {
            return Err(Error::rejected(
                "native run creator changed during price discovery",
            ));
        }
        workspace::with_runtime_snapshot(&pm, id, |row, files| {
            let _custody = self.custody_operation()?;
            let _release = self
                .app_screen
                .app_release_lock
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            self.account_image_actor_live(&account_actor)?;
            if row["digest"] != bundle_digest {
                return Err(Error::rejected(
                    "installation changed during price discovery",
                ));
            }
            let context_id = context.as_ref().map(|(_, proof)| proof.id.as_str());
            if let (Some(slot), Some(proof)) =
                (workflow.publication_slot.as_deref(), binding.as_ref())
            {
                // Custody may have changed while prices were fetched without locks.
                self.refuse_encrypted_binding(&proof.config)?;
                self.app_binding_receipt_current(id, context_id, slot, proof, row, files)?;
            }
            for (slot, proof) in &capabilities {
                self.app_binding_receipt_current(id, context_id, slot, proof, row, files)?;
                self.app_account_binding_owned(&account_actor, proof)?;
                let quote = quotes
                    .get(slot)
                    .ok_or_else(|| Error::rejected("run capability quote is absent"))?;
                self.recheck_app_capability_quote(proof, quote)?;
            }
            if let Some(expected) = expected {
                // CAD-1141: price drift is accepted; the run freezes the live
                // quotes taken above. Only a host request drawn for another
                // slot set (a missing or extra slot) is refused.
                let same_slots = expected.as_object().is_some_and(|map| {
                    map.len() == quotes.len() && map.keys().all(|slot| quotes.contains_key(slot))
                });
                if !same_slots {
                    return Err(Error::rejected(
                        "stale capability slot set: the host quoted different slots",
                    ));
                }
            }
            self.store.app_run_create_attributed(
                LocalRunRequest {
                    install_id: id,
                    bundle_digest: row["digest"].as_str().unwrap(),
                    workflow: &workflow,
                    inputs: &inputs,
                    request_id: required_str(params, "request_id")?,
                    owner_pm: owner_pm.as_deref(),
                    project_link: optional_str(params, "project_link"),
                },
                context.as_ref().map(|(_, proof)| proof),
                binding.as_ref(),
                &capabilities,
                &quotes,
                LocalRunProvenance {
                    selected_source: optional_str(params, "source_receipt_id")
                        .zip(optional_str(params, "selected_post_id")),
                    input_origins: &input_origins,
                    team_roles: &team_roles,
                    human,
                },
                Some(&creator),
            )
        })
    }
}

impl Shared {
    pub(super) fn dispatch_app_run(&self, id: &str) -> Result<Value> {
        self.dispatch_app_run_as(id, None)
    }
    /// CAD-1374: dispatch under the approving human's fence. The human's
    /// freshness is re-proven BEFORE any new privileged step is enqueued, and
    /// the transaction re-checks that the approval is still the one proven.
    /// An owner-less (legacy/local) approval skips the fence; a human-attributed
    /// run whose approver is no longer a live owner refuses here.
    pub(super) fn dispatch_app_run_as(&self, id: &str, human: Option<&Value>) -> Result<Value> {
        let run = self.store.app_run_show(id)?;
        // Check and take ownership atomically BEFORE dispatch can publish a
        // running host step. A monitor/replay observing that commit must leave
        // the live executor alone, not mistake its claim for a crashed call.
        let _host_run = if run["snapshot"]["workflow"]["execution"] == "host" {
            let mut runs = self
                .app_screen
                .host_runs_in_flight
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            if !runs.insert(id.to_string()) {
                return self.store.app_run_show(id);
            }
            Some(HostRunInFlight {
                runs: &self.app_screen.host_runs_in_flight,
                id,
            })
        } else {
            None
        };
        let approved_by = run["approval"]["human"]
            .as_object()
            .map(|_| run["approval"]["human"].clone());
        if let Some(sealed) = &approved_by {
            self.fresh_run_human(sealed)?;
        }
        let account_run = run["snapshot"]["capabilities"]
            .as_object()
            .is_some_and(|slots| {
                slots.values().any(|proof| {
                    proof["config"]["provider"] == crate::platform::account_media::PLATFORM
                })
            });
        let result = if account_run {
            self.account_frozen_lineage(&run)?;
            self.probe_app_run_prices(&run)?;
            if let Some(sealed) = &approved_by {
                self.fresh_run_human(sealed)?;
            }
            let pm = self.pm_at(&self.pm_dir()?)?;
            workspace::with_runtime_snapshot(
                &pm,
                required_str(&run, "install_id")?,
                |bundle, files| {
                    let _custody = self.custody_operation()?;
                    let _release = self
                        .app_screen
                        .app_release_lock
                        .lock()
                        .unwrap_or_else(|e| e.into_inner());
                    let current = self.store.app_run_show(id)?;
                    if current["snapshot"] != run["snapshot"]
                        || current["approval"]["human"] != run["approval"]["human"]
                    {
                        return Err(Error::rejected(
                            "account run authority changed before dispatch",
                        ));
                    }
                    self.app_run_binding_current(&current, bundle, files)?;
                    self.store.app_run_dispatch_as(
                        id,
                        required_str(bundle, "digest")?,
                        approved_by.as_ref(),
                        human,
                    )
                },
            )?
        } else {
            self.with_app_run_current(id, |digest| {
                if let Some(sealed) = &approved_by {
                    self.fresh_run_human(sealed)?;
                }
                self.store
                    .app_run_dispatch_as(id, digest, approved_by.as_ref(), human)
            })?
        };
        if result["snapshot"]["workflow"]["execution"].as_str() == Some("host") {
            // CAD-1171: the operator's own click executes the capability;
            // no worker is kicked and no message is created.
            self.execute_host_run(&result)?;
            return self.store.app_run_show(id);
        }
        for step in result["snapshot"]["workflow"]["steps"].as_array().unwrap() {
            self.notify_agent(step["assignee"].as_str().unwrap());
        }
        self.wake();
        Ok(result)
    }
}

impl Shared {
    pub(super) fn take_app_aware(&self, alias: &str) -> Result<store::ActorTake> {
        let head = self.store.queued_head(alias)?;
        // CAD-1380 R1: a queued member turn re-proves its ORIGINAL credential
        // before the generic take. A refused row is failed and retained, never
        // dropped, with a bounded event naming the refusal.
        if let Some(message) = head.as_ref().filter(|m| m.source != "app_run_dispatch") {
            if let Err(error) = self.member_message_reprove(message) {
                let reason = error.to_string();
                let refused = json!({"status": "failed", "text": "", "error": reason});
                self.store
                    .finish(message, "failed", &refused, Some(&reason))?;
                self.store.event_public(
                    alias,
                    "member_turn_refused",
                    json!({"message": message.id, "reason": reason}),
                )?;
                return Ok((Take::Empty, None));
            }
        }
        if let Some(message) = head.filter(|m| m.source == "app_run_dispatch") {
            // CAD-1374: a queued app step is a new execution, so its sealed
            // approver is re-proven first, with no store or auth lock held. A
            // refusal or outage only defers the take: nothing is rejected or
            // cancelled, and no external success is reported.
            let Some((run_id, _)) = self.store.app_message_installation(&message.id)? else {
                self.store.reject_app_submission(&message.id)?;
                return Ok((Take::Empty, None));
            };
            let checked = self.store.app_run_show(&run_id)?;
            if let Some(sealed) = checked["approval"]["human"]
                .as_object()
                .map(|_| &checked["approval"]["human"])
            {
                if self.fresh_run_human(sealed).is_err() {
                    return Ok((Take::Empty, None));
                }
            }
            let admission = (|| {
                let (run_id, install) = self
                    .store
                    .app_message_installation(&message.id)?
                    .ok_or_else(|| Error::rejected("app message association is absent"))?;
                self.probe_app_run_prices(&checked)?;
                let pm = self.pm_at(&self.pm_dir()?)?;
                workspace::with_runtime_snapshot(&pm, &install, |row, files| {
                    let _custody = self.custody_operation()?;
                    let _release = self
                        .app_screen
                        .app_release_lock
                        .lock()
                        .unwrap_or_else(|e| e.into_inner());
                    let run = self.store.app_run_show(&run_id)?;
                    self.app_run_binding_current(&run, row, files)?;
                    // CAD-1374: the approval must still be the one freshly checked
                    // above. A changed binding refuses without laundering it.
                    if run["approval"]["human"] != checked["approval"]["human"] {
                        return Err(Error::gate_coded("approval_changed", "the run approval changed since its owner was checked; the queued step is refused"));
                    }
                    self.store.take_queued_for_actor(
                        alias,
                        Some((&message.id, row["digest"].as_str().unwrap())),
                    )
                })
            })();
            match admission {
                Ok(take) => Ok(take),
                Err(_) => {
                    self.store.reject_app_submission(&message.id)?;
                    Ok((Take::Empty, None))
                }
            }
        } else {
            self.store.take_queued_for_actor(alias, None)
        }
    }
    pub(super) fn admit_app_submission(&self, message: &Message) -> Result<()> {
        if message.source != "app_run_dispatch" {
            // CAD-1380 R1: a member turn re-proves at the admission gate, so a
            // revoke after claim cannot reach the adapter. A refusal is a
            // pre-write rejection: the row fails and the endpoint stays live.
            return self
                .member_message_reprove(message)
                .map_err(|e| Error::PreWrite(e.to_string()));
        }
        let (run_id, install) = self
            .store
            .app_message_installation(&message.id)?
            .ok_or_else(|| Error::rejected("app association is absent"))?;
        self.probe_app_run_prices(&self.store.app_run_show(&run_id)?)?;
        let pm = self.pm_at(&self.pm_dir()?)?;
        workspace::with_runtime_snapshot(&pm, &install, |row, files| {
            let _custody = self.custody_operation()?;
            let _release = self
                .app_screen
                .app_release_lock
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            self.app_run_binding_current(&self.store.app_run_show(&run_id)?, row, files)?;
            self.store
                .app_message_admit(message, row["digest"].as_str().unwrap())
        })
    }
}

#[cfg(all(test, unix, feature = "test-seam"))]
#[path = "app_runs_rpc/cad1156_boundary_tests.rs"]
mod cad1156_boundary_tests;
#[cfg(all(test, unix, feature = "test-seam"))]
#[path = "app_runs_rpc/cad1156_downstream_tests.rs"]
mod cad1156_downstream_tests;
#[cfg(all(test, unix, feature = "test-seam"))]
#[path = "app_runs_rpc/cad1156_escaped_result_tests.rs"]
mod cad1156_escaped_result_tests;
#[cfg(all(test, unix, feature = "test-seam"))]
#[path = "app_runs_rpc/cad1156_summary_tests.rs"]
mod cad1156_summary_tests;
#[cfg(all(test, unix, feature = "test-seam"))]
#[path = "app_runs_rpc/cad1156_tests.rs"]
mod cad1156_tests;

#[cfg(test)]
#[path = "app_runs_rpc/cad1120_tests.rs"]
mod cad1120_tests;
#[cfg(test)]
#[path = "app_runs_rpc/cad1123_tests.rs"]
mod cad1123_tests;
#[cfg(test)]
mod cad742_tests {
    use super::*;

    #[test]
    fn frozen_prompt_resolution_records_origin_and_ignores_later_context_edits() {
        let template = crate::issue::workflow::parse_template(include_str!(
            "../../tests/fixtures/apps/social-content/workflows/image-manual.md"
        ))
        .unwrap();
        let saved = crate::store::app_contexts::ContextConfig::new(
            "Fav Limited",
            BTreeMap::from([
                ("content_prompt".into(), "Explain a customer benefit".into()),
                ("image_prompt".into(), "Show a quiet desk".into()),
            ]),
        )
        .unwrap();
        let supplied = BTreeMap::from([
            ("content_prompt".into(), "".into()),
            ("image_prompt".into(), "Use a blue background".into()),
            ("source".into(), "Operator supplied product facts".into()),
        ]);
        let (frozen, origins) = freeze_content_inputs(&template, supplied, Some(&saved));
        assert_eq!(frozen["content_prompt"], "Explain a customer benefit");
        assert_eq!(frozen["image_prompt"], "Use a blue background");
        assert_eq!(frozen["source"], "Operator supplied product facts");
        assert_eq!(origins["content_prompt"], "context_default");
        assert_eq!(origins["image_prompt"], "run_override");

        let changed = crate::store::app_contexts::ContextConfig::new(
            "Fav Limited",
            BTreeMap::from([("content_prompt".into(), "A changed default".into())]),
        )
        .unwrap();
        let (next, next_origins) =
            freeze_content_inputs(&template, BTreeMap::new(), Some(&changed));
        assert_eq!(frozen["content_prompt"], "Explain a customer benefit");
        assert_eq!(next["content_prompt"], "A changed default");
        assert_eq!(next_origins["image_prompt"], "app_default");
        assert_eq!(
            next["image_prompt"],
            "Create one editorial image grounded only in the source facts."
        );
    }
}
