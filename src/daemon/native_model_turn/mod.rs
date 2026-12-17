//! CAD-1085: the bounded keyless native model broker.
//!
//! The broker is the only path from the enrolled Pi runtime to the configured
//! infrastructure model. It owns:
//!
//! - the durable server-owned task binding taken before a Pi prompt
//!   ([`NativeModelBroker::bind_task`]), so a message/actor/session change
//!   fences new preparation;
//! - the three strict runtime operations (`prepare`, `invoke`, `result`) and
//!   their typed receipts ([`NativeModelBroker::handle_runtime`]);
//! - whole-operation admission: typed transcript + approved tool
//!   declarations + current role/model/effort/route/source are validated, all
//!   local rate/concurrency dimensions are reserved, the credential-free
//!   input binding is frozen and the committed ledger head is checkpointed
//!   **before** any private SDK code that can mint a JWT or send inference;
//! - the one-shot private SDK child and the closed mapping of its outcome;
//! - the trusted human source link ([`NativeModelBroker::apply_human_attempt`])
//!   for a fixed native provider purpose.
//!
//! There is no generic `text.generate` replacement here, no fallback model or
//! provider, no ambient credential discovery and no tool/agent runtime: the
//! selected provider protocol is the only thing the private child may speak.

#![cfg_attr(
    not(all(target_os = "linux", target_arch = "x86_64")),
    allow(dead_code, unused_imports)
)]
mod agenticos_gateway;
mod authorization;
mod binding;
pub(crate) mod catalog;
pub(crate) mod dto;
pub(crate) mod sdk;

use self::authorization::{
    approved_tool_bindings, authorize_result, authorize_tools, commitment_digest, destination,
    is_canonical_uuid, operation_input_digest, receipt, require_source_account, role_of,
    runtime_binding_digest,
};
pub(crate) use self::binding::NativeModelTaskGuard;

use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex, Weak};
use std::time::{Duration, Instant};

use serde_json::{json, Value};

use cadence_core::connection_dispatch::{pi_model_decision, Digest, ModelId, Revision, RoleV1};

use crate::daemon::protected_runtime::{ManagementProfileEvidence, ProtectedRuntimeCoordinator};
use crate::daemon::Shared;
use crate::error::{Error, Result};
use crate::platform::encrypted_sqlite::ExpectedIdentity;
use crate::protected_runtime::ops::{OpsMethod, RuntimeCaller};
use crate::protected_runtime::strict;
use crate::store::native_model_turn as durable;

use self::catalog::{NativeModelProfile, RouteBackend, AGENTICOS};
use self::dto::{
    ClosedModelTurnErrorV1, InvokeArgsV1, NativeBillingProjectionV1, NativeMessageV1, NativeToolV1,
};

/// The absolute admitted-execution deadline for one private SDK child,
/// independent of the 10s frame budget.
const EXECUTION_DEADLINE: Duration = Duration::from_secs(60);
/// The vault `exchange` identity of a broker-private native model source.
pub(super) const SOURCE_EXCHANGE: &str = "native-model-v1";
/// Prepare is finite even though it is not inference admission.
const PREPARE_PER_MINUTE: usize = 60;
pub(super) const MAX_ARTIFACT_BYTES: usize = 1024 * 1024;

pub(super) fn refused(code: &'static str, message: &str) -> Error {
    Error::invalid(code, message)
}

/// The operator's Pi policy is keyed by the settings catalog model id, while
/// the stored launch/agent model is `provider/id`. Accept the exact id, or the
/// bare catalog id when the provider is this profile's native route. The
/// provider is checked separately against the resolved route and source, so
/// this never lets a caller pick a different provider.
fn native_model_allowed(
    role: RoleV1,
    model: &ModelId,
    policy: Option<&cadence_core::connection_dispatch::RoleModelPolicyV1>,
    route: &catalog::RouteFacts,
) -> bool {
    if route.provider == AGENTICOS && role != RoleV1::Master {
        return false;
    }
    if pi_model_decision(role, model, policy).is_ok() {
        return true;
    }
    let bare = catalog_model_id(model.as_str(), &route.provider);
    bare != model.as_str()
        && ModelId::try_from(bare.to_string())
            .map(|id| pi_model_decision(role, &id, policy).is_ok())
            .unwrap_or(false)
}

/// The settings catalog row is keyed by the bare model id; the launch/agent
/// model carries `provider/id`. The native route fixes the provider, so the
/// catalog lookup uses the bare id only when the prefix is this route's.
fn catalog_model_id<'a>(model: &'a str, expected_provider: &str) -> &'a str {
    match model.split_once('/') {
        Some((provider, bare)) if provider == expected_provider => bare,
        _ => model,
    }
}

pub(super) fn now_ms() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|duration| i64::try_from(duration.as_millis()).unwrap_or(i64::MAX))
        .unwrap_or(0)
}

/// Approved tool identity from the measured immutable registry. The broker
/// compares guest declarations through the exact observer schema-digest domain;
/// runtime qualification proves the implementation and loaded registry.
#[derive(Clone, Debug)]
pub(crate) struct NativeModelApprovedTool {
    pub name: String,
    pub schema_digest: String,
}

/// The live, measured runtime facts the broker admits. The coordinator
/// produces these from the authenticated owner recheck and the loaded
/// registry; no caller JSON can create one.
#[derive(Clone, Debug)]
pub(crate) struct NativeModelRuntimeEvidence {
    pub workspace_id: String,
    pub agent_uid: String,
    pub agent_alias: String,
    pub session_binding: String,
    pub runtime_id: String,
    pub runtime_generation: u64,
    pub owner_epoch: u64,
    pub os_uid: u32,
    pub node_pid: u32,
    pub node_starttime: u64,
    pub container_id: String,
    pub image_digest: String,
    pub profile_digest: String,
    pub manifest_digest: String,
    pub sdk_graph_digest: String,
    pub approved_tools: Vec<NativeModelApprovedTool>,
    pub snapshot_id: String,
    pub snapshot_expires_ms: u64,
    pub loaded_receipt_id: String,
}

/// The broker. Holds only a `Weak` back-reference to the daemon, so there is
/// no `Arc` cycle and no second authority cache.
pub(crate) struct NativeModelBroker {
    pub(super) shared: Weak<Shared>,
    coordinator: Arc<ProtectedRuntimeCoordinator>,
    profile: Option<NativeModelProfile>,
    /// The one active task per exact runtime/session. A restart drops it,
    /// which denies preparation until the adapter re-binds from durable state.
    pub(super) active: Arc<Mutex<HashMap<String, durable::TaskRow>>>,
    /// Requests currently executing in this process. A second invoke is a
    /// status read, never a second provider call.
    inflight: Arc<Mutex<HashSet<String>>>,
    /// Finite prepare pacing. Prepare is not admission, so this is local.
    prepare_window: Mutex<HashMap<String, Vec<Instant>>>,
}

impl NativeModelBroker {
    pub(crate) fn new(
        shared: &Arc<Shared>,
        coordinator: Arc<ProtectedRuntimeCoordinator>,
    ) -> Result<Arc<Self>> {
        let profile = NativeModelProfile::load_default()?;
        Ok(Arc::new(Self {
            shared: Arc::downgrade(shared),
            coordinator,
            profile,
            active: Arc::new(Mutex::new(HashMap::new())),
            inflight: Arc::new(Mutex::new(HashSet::new())),
            prepare_window: Mutex::new(HashMap::new()),
        }))
    }

    pub(super) fn shared(&self) -> Result<Arc<Shared>> {
        self.shared
            .upgrade()
            .ok_or_else(|| Error::invalid("runtime_unqualified", "the daemon is shutting down"))
    }

    fn profile(&self) -> Result<&NativeModelProfile> {
        self.profile.as_ref().ok_or_else(|| {
            refused(
                "route_unavailable",
                "no native model route is provisioned on this daemon",
            )
        })
    }

    pub(super) fn route(&self) -> Result<&catalog::RouteFacts> {
        Ok(&self.profile()?.route)
    }

    pub(super) fn runtime_key(runtime_id: &str, session_binding: &str) -> String {
        format!("{runtime_id}\u{1f}{session_binding}")
    }

    /// Live authenticated profile facts and their typed owner epoch. Human
    /// attempts must also match these facts to their already-claimed context.
    pub(super) fn management_owner_evidence(
        &self,
        workspace_id: &str,
    ) -> Result<(ManagementProfileEvidence, Revision)> {
        let evidence = self.coordinator.management_profile_evidence()?;
        if evidence.workspace_id != workspace_id {
            return Err(refused(
                "request_changed",
                "the protected profile does not match the durable workspace",
            ));
        }
        if evidence.fenced {
            return Err(refused(
                "runtime_unqualified",
                "protected source writes are fenced",
            ));
        }
        let owner_epoch = Revision::new(evidence.owner_epoch)
            .map_err(|_| Error::internal("the authenticated owner epoch is not canonical"))?;
        Ok((evidence, owner_epoch))
    }

    pub(super) fn measured(&self, caller: &RuntimeCaller) -> Result<NativeModelRuntimeEvidence> {
        let evidence = self.coordinator.measure_native_model_caller(caller)?;
        if evidence.agent_uid != caller.agent_uid()
            || evidence.session_binding != caller.session_binding()
            || evidence.runtime_id != caller.runtime_id()
            || evidence.runtime_generation != caller.runtime_generation()
            || evidence.os_uid != caller.os_uid()
            || evidence.node_pid != caller.peer_pid()
            || evidence.node_starttime != caller.peer_starttime()
        {
            return Err(refused(
                "runtime_unqualified",
                "only the measured Pi process may open a native model turn",
            ));
        }
        if evidence.node_pid == 0 || evidence.node_starttime == 0 {
            return Err(refused(
                "runtime_unqualified",
                "the measured Pi process identity is unavailable",
            ));
        }
        if evidence.runtime_generation == 0 || evidence.owner_epoch == 0 || evidence.os_uid == 0 {
            return Err(refused(
                "runtime_unqualified",
                "the measured runtime identity is incomplete",
            ));
        }
        for (value, what) in [
            (&evidence.workspace_id, "workspace"),
            (&evidence.agent_uid, "agent"),
            (&evidence.session_binding, "session"),
            (&evidence.runtime_id, "runtime"),
        ] {
            if value.is_empty() || value.len() > 200 || value.bytes().any(|b| b.is_ascii_control())
            {
                return Err(refused(
                    "runtime_unqualified",
                    &format!("the measured {what} identity is malformed"),
                ));
            }
        }
        for digest in [
            &evidence.image_digest,
            &evidence.profile_digest,
            &evidence.manifest_digest,
            &evidence.sdk_graph_digest,
        ] {
            strict::digest(digest).map_err(|_| {
                refused(
                    "runtime_unqualified",
                    "the measured runtime digest is malformed",
                )
            })?;
        }
        if !is_canonical_uuid(&evidence.snapshot_id)
            || !is_canonical_uuid(&evidence.loaded_receipt_id)
        {
            return Err(refused(
                "loaded_state_mismatch",
                "the loaded protected state selector is malformed",
            ));
        }
        if evidence.snapshot_expires_ms == 0 || (evidence.snapshot_expires_ms as i64) <= now_ms() {
            return Err(refused(
                "stale_configuration",
                "the loaded protected snapshot has expired",
            ));
        }
        for tool in &evidence.approved_tools {
            if tool.name.is_empty()
                || tool.name.len() > 64
                || !tool
                    .name
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
            {
                return Err(refused(
                    "runtime_unqualified",
                    "an approved tool declaration is malformed",
                ));
            }
            strict::digest(&tool.schema_digest).map_err(|_| {
                refused(
                    "runtime_unqualified",
                    "an approved tool digest is malformed",
                )
            })?;
        }
        Ok(evidence)
    }

    fn active_task(&self, evidence: &NativeModelRuntimeEvidence) -> Result<durable::TaskRow> {
        let key = Self::runtime_key(&evidence.runtime_id, &evidence.session_binding);
        let active = self
            .active
            .lock()
            .map_err(|_| Error::internal("native model task lock poisoned"))?;
        let task = active.get(&key).ok_or_else(|| {
            refused(
                "principal_required",
                "no server-owned model task is bound to this runtime turn",
            )
        })?;
        if task.state != durable::TASK_ACTIVE
            || task.agent_uid != evidence.agent_uid
            || task.session_binding != evidence.session_binding
        {
            return Err(refused("runtime_revoked", "the bound model task is fenced"));
        }
        Ok(task.clone())
    }

    /// The durable chat conversation this live runtime turn was started from.
    ///
    /// Every input is server-owned: the measured runtime, the active bound
    /// task and its durable client message. A private-room Ask resolves to
    /// the room its source post was written in; otherwise the message's own
    /// enqueue note names the conversation. An unbound turn refuses here —
    /// the random runtime session binding is never a chat.
    pub(crate) fn conversation_for_turn(&self, caller: &RuntimeCaller) -> Result<String> {
        let evidence = self.measured(caller)?;
        let task = self.active_task(&evidence)?;
        let shared = self.shared()?;
        if let Some(room) = shared
            .store
            .human_room_for_request(&task.client_message_id)?
        {
            return Ok(room);
        }
        shared
            .store
            .message_conversation(&evidence.agent_alias, &task.client_message_id)?
            .map(|thread| thread.id)
            .ok_or_else(|| {
                refused(
                    "request_not_ready",
                    "the bound model task has no durable chat conversation",
                )
            })
    }

    fn pace_prepare(&self, agent_uid: &str) -> Result<()> {
        let mut windows = self
            .prepare_window
            .lock()
            .map_err(|_| Error::internal("native model prepare lock poisoned"))?;
        let now = Instant::now();
        let entry = windows.entry(agent_uid.to_string()).or_default();
        entry.retain(|at| now.duration_since(*at) < Duration::from_secs(60));
        if entry.len() >= PREPARE_PER_MINUTE {
            return Err(refused(
                "rate_limit",
                "the native model preparation rate limit is exhausted",
            ));
        }
        entry.push(now);
        Ok(())
    }

    // -- runtime operations -------------------------------------------------

    pub(crate) fn handle_runtime(
        &self,
        caller: &RuntimeCaller,
        method: OpsMethod,
        args: &Value,
    ) -> Result<Value> {
        match method {
            OpsMethod::NativeModelTurnPrepareV1 => self.prepare(caller, args),
            OpsMethod::NativeModelTurnV1 => self.invoke(caller, args),
            OpsMethod::NativeModelTurnResultV1 => self.result(caller, args),
            _ => Err(refused(
                "operation_not_granted",
                "the runtime operation is not a native model turn",
            )),
        }
    }

    fn prepare(&self, caller: &RuntimeCaller, args: &Value) -> Result<Value> {
        let parsed = dto::parse_prepare_args(args)?;
        let evidence = self.measured(caller)?;
        let task = self.active_task(&evidence)?;
        self.pace_prepare(&evidence.agent_uid)?;
        let shared = self.shared()?;
        let route = self.route()?.clone();

        let workspace = evidence.workspace_id.clone();
        let agent_uid = evidence.agent_uid.clone();
        let task_id = task.durable_task_id.clone();
        let index = i64::try_from(parsed.request_index)
            .map_err(|_| Error::invalid("invalid_request", "the request index is out of range"))?;
        let evidence_for_cfg = evidence.clone();
        let prepared =
            shared.store.prepare_native_model_request(
                &workspace,
                &agent_uid,
                &task_id,
                index,
                &route.provider,
                now_ms,
                |agent, role_policy| {
                    let model = agent.model.as_deref().ok_or_else(|| {
                        refused("route_unavailable", "no native model is configured")
                    })?;
                    let role = role_of(&agent.role);
                    let model_id = ModelId::try_from(model.to_string()).map_err(|_| {
                        refused(
                            "route_unavailable",
                            "the configured native model is malformed",
                        )
                    })?;
                    if !native_model_allowed(role, &model_id, role_policy, &route) {
                        return Err(refused(
                            "operation_not_granted",
                            "the configured native model is not allowed for this role",
                        ));
                    }
                    let bare = catalog_model_id(model_id.as_str(), &route.provider).to_string();
                    Ok((model_id.as_str().to_string(), bare))
                },
                |agent, source, revision| {
                    let model = agent.model.as_deref().ok_or_else(|| {
                        refused("route_unavailable", "no native model is configured")
                    })?;
                    require_source_account(&route, &source.account)?;
                    let resolved = route
                        .resolve(model, agent.effort.as_deref(), Some(source.origin.as_str()))
                        .map_err(|_| {
                            refused(
                                "route_unavailable",
                                "the configured native model route is unavailable",
                            )
                        })?;
                    let configuration_id = uuid::Uuid::new_v4().to_string();
                    let approved_tools = approved_tool_bindings(&route)?;
                    let configuration = durable::ConfigurationRow {
                        configuration_id,
                        revision,
                        workspace_id: evidence_for_cfg.workspace_id.clone(),
                        agent_uid: evidence_for_cfg.agent_uid.clone(),
                        session_binding: evidence_for_cfg.session_binding.clone(),
                        runtime_id: evidence_for_cfg.runtime_id.clone(),
                        runtime_generation: i64::try_from(evidence_for_cfg.runtime_generation)
                            .map_err(|_| Error::internal("runtime generation out of range"))?,
                        owner_epoch: i64::try_from(evidence_for_cfg.owner_epoch)
                            .map_err(|_| Error::internal("owner epoch out of range"))?,
                        role: agent.role.clone(),
                        model: model.to_string(),
                        model_uid: resolved.model_uid.clone(),
                        effort: resolved.effort.clone(),
                        provider: route.provider.clone(),
                        source_id: source.source_id.clone(),
                        source_revision: source.revision,
                        account: source.account.clone(),
                        origin: resolved.origin.clone(),
                        destination: destination(&route, &resolved.origin),
                        billing_route: match route.backend {
                            RouteBackend::Devin(_) => "subscription",
                            RouteBackend::AgenticOs { .. } => "gateway",
                        }
                        .to_string(),
                        sdk_graph_digest: evidence_for_cfg.sdk_graph_digest.clone(),
                        approved_tools_json: approved_tools,
                        manifest_digest: evidence_for_cfg.manifest_digest.clone(),
                        snapshot_id: evidence_for_cfg.snapshot_id.clone(),
                        snapshot_expires_ms: i64::try_from(evidence_for_cfg.snapshot_expires_ms)
                            .map_err(|_| Error::internal("snapshot expiry out of range"))?,
                        loaded_receipt_id: evidence_for_cfg.loaded_receipt_id.clone(),
                        max_output_tokens: resolved.max_output_tokens as i64,
                        created_ms: now_ms(),
                    };
                    Ok((
                        configuration,
                        NativeBillingProjectionV1::NOT_DISPATCHED
                            .to_json()
                            .to_string(),
                    ))
                },
            )?;
        Ok(json!({
            "v": 1,
            "request_id": prepared.request_id,
            "request_index": prepared.request_index.to_string(),
            "configuration_id": prepared.configuration_id,
            "configuration_revision": prepared.configuration_revision.to_string(),
            "snapshot_id": prepared.snapshot_id,
            "loaded_receipt_id": prepared.loaded_receipt_id,
        }))
    }

    /// A bound request may only be re-read as a duplicate when the guest
    /// supplies exactly the selectors and input that were frozen. The frozen
    /// configuration is loaded by the row's own id, not by the parsed one, so
    /// a later configuration revision cannot turn a changed duplicate into a
    /// status read.
    fn verify_bound_duplicate(
        &self,
        parsed: &dto::InvokeArgsV1,
        row: &durable::RequestRow,
        evidence: &NativeModelRuntimeEvidence,
    ) -> Result<()> {
        let Some(existing) = row.input_digest.as_deref() else {
            return Ok(());
        };
        let shared = self.shared()?;
        let configuration = shared
            .store
            .native_model_configuration(&row.configuration_id)?
            .ok_or_else(|| refused("invalid_request", "the frozen configuration is unknown"))?;
        if parsed.configuration_id != row.configuration_id
            || parsed.expected_configuration_revision
                != u64::try_from(row.configuration_revision).unwrap_or(u64::MAX)
            || parsed.snapshot_id != row.snapshot_id
            || parsed.loaded_receipt_id != row.loaded_receipt_id
        {
            return Err(refused(
                "idempotency_conflict",
                "the model request was already bound to different selectors",
            ));
        }
        let route = self.route()?;
        if configuration.provider != route.provider {
            return Err(refused(
                "route_unavailable",
                "the recorded model provider is not configured",
            ));
        }
        let active = authorize_tools(&parsed.messages, evidence, route)?;
        let binding = dto::operation_binding(parsed, &active)?;
        let digest = operation_input_digest(
            &binding,
            &configuration,
            parsed.max_output_tokens,
            parsed.tool_choice.as_str(),
        )?;
        if existing != digest {
            return Err(refused(
                "idempotency_conflict",
                "the model request was already bound to different input",
            ));
        }
        Ok(())
    }

    fn invoke(&self, caller: &RuntimeCaller, args: &Value) -> Result<Value> {
        let parsed = dto::parse_invoke_args(args)?;
        let evidence = self.measured(caller)?;
        let task = self.active_task(&evidence)?;
        let shared = self.shared()?;
        let route = self.route()?;

        let row = shared
            .store
            .native_model_request(&parsed.request_id)?
            .ok_or_else(|| refused("invalid_request", "the model request selector is unknown"))?;
        if row.workspace_id != evidence.workspace_id
            || row.agent_uid != evidence.agent_uid
            || row.durable_task_id != task.durable_task_id
        {
            return Err(refused(
                "principal_required",
                "the model request does not belong to this principal",
            ));
        }
        // A duplicate or settled request is a status read only when its
        // immutable selectors and input digest still match; a changed
        // duplicate is an idempotency conflict, never a second provider call.
        if row.state != durable::STATE_PREPARED || row.input_digest.is_some() {
            self.verify_bound_duplicate(&parsed, &row, &evidence)?;
            return receipt(&row);
        }
        let configuration = shared
            .store
            .native_model_configuration(&parsed.configuration_id)?
            .ok_or_else(|| {
                refused(
                    "stale_configuration",
                    "the model configuration is not current",
                )
            })?;
        if configuration.configuration_id != row.configuration_id
            || configuration.revision != row.configuration_revision
        {
            return Err(refused(
                "stale_configuration",
                "the model configuration changed",
            ));
        }
        if parsed.expected_configuration_revision
            != u64::try_from(configuration.revision).unwrap_or(u64::MAX)
        {
            return Err(refused(
                "stale_configuration",
                "the model configuration revision changed",
            ));
        }
        if parsed.snapshot_id != configuration.snapshot_id
            || parsed.loaded_receipt_id != configuration.loaded_receipt_id
        {
            return Err(refused(
                "loaded_state_mismatch",
                "the loaded protected state changed",
            ));
        }
        if configuration.snapshot_expires_ms <= now_ms() {
            return Err(refused(
                "stale_configuration",
                "the loaded protected snapshot has expired",
            ));
        }
        if configuration.runtime_generation
            != i64::try_from(evidence.runtime_generation).unwrap_or(-1)
            || configuration.owner_epoch != i64::try_from(evidence.owner_epoch).unwrap_or(-1)
            || configuration.runtime_id != evidence.runtime_id
            || configuration.session_binding != evidence.session_binding
            || configuration.workspace_id != evidence.workspace_id
            || configuration.manifest_digest != evidence.manifest_digest
            || configuration.sdk_graph_digest != evidence.sdk_graph_digest
            || configuration.snapshot_id != evidence.snapshot_id
            || configuration.loaded_receipt_id != evidence.loaded_receipt_id
            || u64::try_from(configuration.snapshot_expires_ms).ok()
                != Some(evidence.snapshot_expires_ms)
        {
            return Err(refused(
                "stale_configuration",
                "the protected runtime configuration changed",
            ));
        }
        if parsed.max_output_tokens == 0
            || i64::from(parsed.max_output_tokens) > configuration.max_output_tokens
        {
            return Err(refused(
                "payload_too_large",
                "the model output bound exceeds the frozen configuration",
            ));
        }

        // Current server authority: the agent settings, source and route must
        // still be exactly what the configuration froze.
        let agent = shared
            .store
            .native_model_agent(&evidence.agent_uid)?
            .ok_or_else(|| refused("principal_required", "the agent is unknown"))?;
        if agent.role != configuration.role
            || agent.model.as_deref() != Some(configuration.model.as_str())
        {
            return Err(refused(
                "stale_configuration",
                "the agent role, model or effort changed",
            ));
        }
        let source = shared
            .store
            .native_model_source(&evidence.workspace_id, &configuration.source_id)?
            .ok_or_else(|| refused("auth_unavailable", "the model source is unknown"))?;
        if source.state != durable::SOURCE_ACTIVE
            || source.revision != configuration.source_revision
            || source.account != configuration.account
            || source.origin != configuration.origin
        {
            return Err(refused(
                "auth_unavailable",
                "the model source changed or is not active",
            ));
        }
        require_source_account(route, &configuration.account)?;
        if configuration.approved_tools_json != approved_tool_bindings(route)? {
            return Err(refused(
                "stale_configuration",
                "the approved tool declarations changed",
            ));
        }
        let resolved = route
            .resolve(
                &configuration.model,
                agent.effort.as_deref(),
                Some(source.origin.as_str()),
            )
            .map_err(|_| refused("route_unavailable", "the model route is unavailable"))?;
        if resolved.model_uid != configuration.model_uid
            || resolved.origin != configuration.origin
            || resolved.effort != configuration.effort
            || resolved.provider != configuration.provider
            || i64::from(resolved.max_output_tokens) != configuration.max_output_tokens
        {
            return Err(refused(
                "route_unavailable",
                "the model route no longer matches the frozen configuration",
            ));
        }

        let active = authorize_tools(&parsed.messages, &evidence, route)?;
        let binding = dto::operation_binding(&parsed, &active)?;
        let input_digest = operation_input_digest(
            &binding,
            &configuration,
            parsed.max_output_tokens,
            parsed.tool_choice.as_str(),
        )?;
        if let Some(existing) = &row.input_digest {
            if existing != &input_digest {
                return Err(refused(
                    "idempotency_conflict",
                    "the model request was already bound to different input",
                ));
            }
        }

        // One in-process executor per request. A concurrent duplicate sees the
        // status row and returns without provider traffic.
        {
            let mut inflight = self
                .inflight
                .lock()
                .map_err(|_| Error::internal("native model inflight lock poisoned"))?;
            if !inflight.insert(row.request_id.clone()) {
                let current = shared
                    .store
                    .native_model_request(&row.request_id)?
                    .unwrap_or(row.clone());
                // A concurrent duplicate is still a status read only for the
                // frozen selectors and input.
                self.verify_bound_duplicate(&parsed, &current, &evidence)?;
                return receipt(&current);
            }
        }
        let guard = InflightGuard {
            inflight: Arc::clone(&self.inflight),
            request_id: row.request_id.clone(),
        };

        let outcome = self.admit_and_execute(
            &shared,
            &evidence,
            &task,
            route,
            &source,
            &configuration,
            &parsed,
            &input_digest,
        );
        drop(guard);
        outcome
    }

    #[allow(clippy::too_many_arguments)]
    fn admit_and_execute(
        &self,
        shared: &Arc<Shared>,
        evidence: &NativeModelRuntimeEvidence,
        task: &durable::TaskRow,
        route: &catalog::RouteFacts,
        source: &durable::SourceRow,
        configuration: &durable::ConfigurationRow,
        parsed: &InvokeArgsV1,
        input_digest: &str,
    ) -> Result<Value> {
        let vault = shared
            .platform_custody
            .encrypted()
            .cloned()
            .ok_or_else(|| {
                refused(
                    "auth_unavailable",
                    "the daemon has no protected encrypted custody",
                )
            })?;
        if vault.key_id().is_none() {
            return Err(refused("auth_unavailable", "protected custody is locked"));
        }

        let workspace = evidence.workspace_id.clone();
        let agent_uid = evidence.agent_uid.clone();
        let task_id = task.durable_task_id.clone();
        let request_id = parsed.request_id.clone();
        let configuration_id = configuration.configuration_id.clone();
        let configuration_revision = configuration.revision;
        let source_id = source.source_id.clone();
        let source_revision = source.revision;
        let digest = input_digest.to_string();
        let limits = route.limits;

        let admission = self
            .coordinator
            .native_model_admission_reader(evidence)
            .map_err(|_| {
                refused(
                    "runtime_revoked",
                    "the protected runtime is not current for admission",
                )
            })?;
        let admission_reader = &admission;
        let committed = shared.store.commit_native_model_request(
            &workspace,
            &agent_uid,
            evidence.runtime_generation,
            &task_id,
            &configuration_id,
            configuration_revision,
            &source_id,
            source_revision,
            &request_id,
            &digest,
            &route.provider,
            now_ms(),
            || {
                admission_reader.require().map(|_| ()).map_err(|_| {
                    refused(
                        "runtime_revoked",
                        "the runtime witness expired before commitment",
                    )
                })
            },
            |agent, role_policy, current| {
                let model_id = ModelId::try_from(current.model.clone()).map_err(|_| {
                    refused("stale_configuration", "the configured model is malformed")
                })?;
                if !native_model_allowed(role_of(&agent.role), &model_id, role_policy, route) {
                    return Err(refused(
                        "operation_not_granted",
                        "the configured model is not allowed for this role",
                    ));
                }
                let bare = catalog_model_id(model_id.as_str(), &route.provider).to_string();
                Ok((model_id.as_str().to_string(), bare))
            },
            |agent, current| {
                let resolved = route.resolve(
                    current.model.as_str(),
                    agent.effort.as_deref(),
                    Some(current.origin.as_str()),
                )?;
                if resolved.model_uid != current.model_uid
                    || resolved.origin != current.origin
                    || resolved.effort != current.effort
                    || resolved.provider != current.provider
                    || destination(route, &resolved.origin) != current.destination
                    || i64::from(resolved.max_output_tokens) != current.max_output_tokens
                {
                    return Err(refused(
                        "stale_configuration",
                        "the effective model route changed before commitment",
                    ));
                }
                require_source_account(route, &current.account)?;
                Ok(resolved)
            },
            |usage| {
                if usage.agent_requests >= i64::from(limits.agent.requests_per_minute)
                    || usage.account_requests >= i64::from(limits.account.requests_per_minute)
                    || usage.workspace_requests >= i64::from(limits.workspace.requests_per_minute)
                {
                    return Err(refused(
                        "rate_limit",
                        "the native model request rate limit is exhausted",
                    ));
                }
                if usage.agent_unresolved >= i64::from(limits.agent.unresolved)
                    || usage.account_unresolved >= i64::from(limits.account.unresolved)
                    || usage.workspace_unresolved >= i64::from(limits.workspace.unresolved)
                {
                    return Err(refused(
                        "concurrency_limit",
                        "the native model concurrency limit is exhausted",
                    ));
                }
                Ok(())
            },
        )?;
        let Some(resolved) = committed else {
            let current = shared
                .store
                .native_model_request(&parsed.request_id)?
                .ok_or_else(|| refused("invalid_request", "the request is unknown"))?;
            // A concurrent commit won: the loser is a status read only for the
            // exact frozen input, never for a changed duplicate.
            self.verify_bound_duplicate(parsed, &current, evidence)?;
            return receipt(&current);
        };

        // The whole operation is reserved and committed; the private child may
        // run only after the external rollback floor holds this head.
        let digest_typed = Digest::try_from(runtime_binding_digest(
            evidence,
            &configuration.snapshot_id,
            &configuration.loaded_receipt_id,
        ))
        .map_err(|_| Error::internal("runtime binding digest is malformed"))?;
        let epoch = Revision::try_from(evidence.owner_epoch.to_string())
            .map_err(|_| Error::internal("owner epoch is malformed"))?;
        if let Err(_error) =
            shared
                .store
                .protected_checkpoint_head(&evidence.workspace_id, epoch, digest_typed)
        {
            drop(admission);
            let current = self.mark_unknown(shared, &parsed.request_id, 0, 0, 0)?;
            return receipt(&current);
        }
        drop(admission);

        // The secret is read only after admission and only into a zeroizing
        // buffer; it is never stored, logged or projected.
        let key_id: [u8; 16] = source
            .key_id
            .as_slice()
            .try_into()
            .map_err(|_| Error::internal("the native model source key id is malformed"))?;
        let identity = ExpectedIdentity {
            workspace_id: source.workspace_id.clone(),
            connection_id: source.source_id.clone(),
            provider: source.provider.clone(),
            account: source.account.clone(),
            credential_revision: u64::try_from(source.revision)
                .map_err(|_| Error::internal("the source revision is out of range"))?,
            exchange: SOURCE_EXCHANGE.to_string(),
            key_id,
        };
        let secret = match vault.read_exact(&source.vault_reference, &identity) {
            Ok(secret) => secret,
            Err(_) => {
                let current = self.mark_unknown(shared, &parsed.request_id, 0, 0, 0)?;
                return receipt(&current);
            }
        };
        if secret.is_empty() {
            let current = self.mark_unknown(shared, &parsed.request_id, 0, 0, 0)?;
            return receipt(&current);
        }

        let active = dto::active_tools(&parsed.messages)?;
        let outcome = match &route.backend {
            RouteBackend::AgenticOs { tls, workspace_id } => {
                agenticos_gateway::invoke(agenticos_gateway::GatewayTurn {
                    origin: &configuration.origin,
                    tls,
                    workspace_id,
                    configured_model: &configuration.model,
                    model_id: &configuration.model_uid,
                    effort: &configuration.effort,
                    request_id: &parsed.request_id,
                    max_output_tokens: parsed.max_output_tokens,
                    tool_choice: parsed.tool_choice.as_str(),
                    messages: &parsed.messages,
                    tools: &active,
                    bearer: &secret,
                    deadline: EXECUTION_DEADLINE,
                })
            }
            RouteBackend::Devin(pins) => {
                let commitment = commitment_digest(
                    input_digest,
                    source,
                    configuration,
                    parsed.max_output_tokens,
                    parsed.tool_choice.as_str(),
                    evidence,
                )?;
                let messages = Value::Array(
                    parsed
                        .messages
                        .iter()
                        .map(NativeMessageV1::to_pi_json)
                        .collect(),
                );
                let tools = Value::Array(active.iter().map(NativeToolV1::to_json).collect());
                let plan = sdk::child_plan(
                    pins,
                    &route.provider,
                    &configuration.origin,
                    &configuration.model,
                    &resolved.model_id,
                    &configuration.model_uid,
                    resolved.reasoning,
                    &configuration.effort,
                    &resolved.thinking_level_map,
                    parsed.max_output_tokens,
                    parsed.tool_choice.as_str(),
                    &messages,
                    &tools,
                    &commitment,
                    input_digest,
                    &evidence.sdk_graph_digest,
                    &source.source_id,
                    &source.account,
                    u64::try_from(source.revision).unwrap_or(0),
                    &configuration.configuration_id,
                    u64::try_from(configuration.revision).unwrap_or(0),
                    &configuration.snapshot_id,
                    &configuration.loaded_receipt_id,
                    evidence.runtime_generation,
                    evidence.owner_epoch,
                );
                sdk::run_child(sdk::ChildRequest {
                    pins,
                    plan: &plan,
                    api_key: &secret,
                    deadline: EXECUTION_DEADLINE,
                })
            }
        };
        let child = match outcome {
            Ok(child) => child,
            Err(error) => {
                let refusal = match error.code() {
                    Some("route_unavailable") => Some(ClosedModelTurnErrorV1::route_unavailable()),
                    Some("payload_too_large") => Some(ClosedModelTurnErrorV1::payload_too_large()),
                    Some("unsupported_content") if route.provider == AGENTICOS => {
                        Some(ClosedModelTurnErrorV1::unsupported_content())
                    }
                    Some("auth_unavailable") if route.provider == AGENTICOS => {
                        Some(ClosedModelTurnErrorV1::auth_unavailable())
                    }
                    _ => None,
                };
                if let Some(refusal) = refusal {
                    return self
                        .settle_refused(shared, &parsed.request_id, refusal)
                        .and_then(|row| receipt(&row));
                }
                let current = self.mark_unknown(shared, &parsed.request_id, 0, 0, 0)?;
                return receipt(&current);
            }
        };
        self.settle_child(
            shared,
            evidence,
            configuration,
            route,
            parsed,
            &child,
            input_digest,
            &secret,
        )
    }

    #[allow(clippy::too_many_arguments)]
    fn settle_child(
        &self,
        shared: &Arc<Shared>,
        evidence: &NativeModelRuntimeEvidence,
        configuration: &durable::ConfigurationRow,
        route: &catalog::RouteFacts,
        parsed: &InvokeArgsV1,
        child: &sdk::ChildOutcome,
        input_digest: &str,
        secret: &[u8],
    ) -> Result<Value> {
        let (auth_requests, inference_requests) = child.counts();
        let billing = child.billing();
        let now = now_ms();
        let request_id = parsed.request_id.clone();
        match child {
            sdk::ChildOutcome::Done {
                assistant, usage, ..
            } => {
                let usage_json = usage.as_ref().map(|usage| usage.to_json().to_string());
                let leaks = crate::platform::refuse_leak(
                    "native model result",
                    &assistant.to_json().to_string(),
                    secret,
                )
                .is_err();
                if leaks
                    || authorize_result(
                        assistant,
                        &parsed.messages,
                        evidence,
                        configuration,
                        route,
                        parsed,
                    )
                    .is_err()
                {
                    // The upstream turn completed; a result refusal retains
                    // the usage observation if the provider supplied one.
                    let row = shared.store.settle_native_model_request(
                        &request_id,
                        durable::STATE_RESULT_REFUSED,
                        // A screened/unauthorised assistant is never
                        // persisted: the credential echo must not reach
                        // core SQLite or WAL.
                        None,
                        usage_json.as_deref(),
                        Some(
                            ClosedModelTurnErrorV1::result_refused()
                                .to_json()
                                .to_string()
                                .as_str(),
                        ),
                        &billing.to_json().to_string(),
                        auth_requests,
                        inference_requests,
                        now,
                    )?;
                    return receipt(&row);
                }
                let row = shared.store.settle_native_model_request(
                    &request_id,
                    durable::STATE_DONE,
                    Some(assistant.to_json().to_string().as_str()),
                    usage_json.as_deref(),
                    None,
                    &billing.to_json().to_string(),
                    auth_requests,
                    inference_requests,
                    now,
                )?;
                let _ = input_digest;
                let _ = configuration;
                receipt(&row)
            }
            sdk::ChildOutcome::ResultRefused { usage, error, .. } => {
                // The child screened its own output against the minted token:
                // the inference really ran and consumed usage, but no
                // assistant content is persisted or projected.
                let row = shared.store.settle_native_model_request(
                    &request_id,
                    durable::STATE_RESULT_REFUSED,
                    None,
                    Some(usage.to_json().to_string().as_str()),
                    Some(error.to_json().to_string().as_str()),
                    &billing.to_json().to_string(),
                    auth_requests,
                    inference_requests,
                    now,
                )?;
                receipt(&row)
            }
            sdk::ChildOutcome::Refused { error, .. } => {
                let row = if auth_requests > 0 {
                    // A known, complete authentication failure is not a
                    // pre-admission refusal: the operation was already
                    // admitted. Keep the real (empty) usage and refuse the
                    // result.
                    shared.store.settle_native_model_request(
                        &request_id,
                        durable::STATE_RESULT_REFUSED,
                        None,
                        None,
                        Some(error.to_json().to_string().as_str()),
                        &billing.to_json().to_string(),
                        auth_requests,
                        inference_requests,
                        now,
                    )?
                } else {
                    self.settle_refused(shared, &request_id, *error)?
                };
                receipt(&row)
            }
            sdk::ChildOutcome::Unknown { error, .. } => {
                let row = shared.store.settle_native_model_request(
                    &request_id,
                    durable::STATE_UNKNOWN,
                    None,
                    None,
                    Some(error.to_json().to_string().as_str()),
                    &billing.to_json().to_string(),
                    auth_requests,
                    inference_requests,
                    now,
                )?;
                let _ = evidence;
                receipt(&row)
            }
        }
    }

    fn settle_refused(
        &self,
        shared: &Arc<Shared>,
        request_id: &str,
        error: ClosedModelTurnErrorV1,
    ) -> Result<durable::RequestRow> {
        shared.store.settle_native_model_request(
            request_id,
            durable::STATE_REFUSED,
            None,
            None,
            Some(error.to_json().to_string().as_str()),
            &NativeBillingProjectionV1::NOT_DISPATCHED
                .to_json()
                .to_string(),
            0,
            0,
            now_ms(),
        )
    }

    fn mark_unknown(
        &self,
        shared: &Arc<Shared>,
        request_id: &str,
        auth_requests: i64,
        inference_requests: i64,
        _usage: i64,
    ) -> Result<durable::RequestRow> {
        shared.store.mark_native_model_request_unknown(
            request_id,
            auth_requests,
            inference_requests,
            &ClosedModelTurnErrorV1::outcome_unknown()
                .to_json()
                .to_string(),
            &NativeBillingProjectionV1::UNKNOWN.to_json().to_string(),
            now_ms(),
        )
    }

    fn result(&self, caller: &RuntimeCaller, args: &Value) -> Result<Value> {
        let parsed = dto::parse_result_args(args)?;
        let evidence = self.measured(caller)?;
        let shared = self.shared()?;
        let row = shared
            .store
            .native_model_request(&parsed.request_id)?
            .ok_or_else(|| refused("invalid_request", "the model request selector is unknown"))?;
        if row.workspace_id != evidence.workspace_id || row.agent_uid != evidence.agent_uid {
            return Err(refused(
                "principal_required",
                "the model request does not belong to this principal",
            ));
        }
        let task = shared
            .store
            .native_model_task_by_id(&row.durable_task_id)?
            .ok_or_else(|| refused("runtime_revoked", "the model task is unknown"))?;
        if task.session_binding != evidence.session_binding || task.agent_uid != evidence.agent_uid
        {
            return Err(refused(
                "runtime_revoked",
                "the model task does not belong to this runtime",
            ));
        }
        receipt(&row)
    }
}

/// Remove the in-flight marker on every exit path.
struct InflightGuard {
    inflight: Arc<Mutex<HashSet<String>>>,
    request_id: String,
}

impl Drop for InflightGuard {
    fn drop(&mut self) {
        if let Ok(mut inflight) = self.inflight.lock() {
            inflight.remove(&self.request_id);
        }
    }
}

// ---------------------------------------------------------------------------
// Shared accessors
// ---------------------------------------------------------------------------

impl Shared {
    /// The installed native model broker, if this daemon runs the protected
    /// native model route. Absent is a truthful refusal: no unprotected or
    /// substitute backend answers in its place.
    pub(crate) fn native_model(&self) -> Result<&Arc<NativeModelBroker>> {
        self.native_model.get().ok_or_else(|| {
            refused(
                "runtime_unqualified",
                "the native model broker is not installed on this daemon",
            )
        })
    }
}

#[cfg(test)]
mod agenticos_authorization_acceptance;
