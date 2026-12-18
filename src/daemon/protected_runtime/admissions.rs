//! Admission checks, trait implementations, `Shared` hooks, and
//! initialization for the supervisor-side protected runtime coordinator.

use std::path::Path;
use std::sync::Arc;

use serde_json::{json, Value};

use crate::daemon::protected_connections::{
    OwnerEligibility, ProfileRegistryManifest, ProtectedOwnerClient,
};
use crate::daemon::supervisor_grant::BrokerFenceTarget;
use crate::daemon::Shared;
use crate::error::{Error, Result};
use crate::protected_runtime::ops::RuntimeCaller;
use crate::protected_runtime::owner_link::OwnerBootAuthority as BootAuthority;
use crate::protected_runtime::RuntimeStatus;
use cadence_agent::daemon::console_port::{
    self, AttachedConsole, ConsoleSubject, NativeTaskGuard, ProtectedConsoleProvider,
};
use cadence_core::connection_dispatch::primitives::{Digest, Ident, Revision};

use super::{PreparedProtection, ProtectedRuntimeCoordinator};

impl ProtectedRuntimeCoordinator {
    /// The model broker's measured-subject evidence. Requires the caller to be
    /// the measured guest Node process (pid + starttime), not merely the uid,
    /// and a live recheck plus the currently issued snapshot/receipt material.
    pub(crate) fn measure_native_model_caller(
        &self,
        caller: &RuntimeCaller,
    ) -> Result<crate::daemon::native_model_turn::NativeModelRuntimeEvidence> {
        let handle = self.handle_for_caller(caller)?;
        if !handle.is_measured_node(caller) {
            return Err(Error::invalid(
                "principal_required",
                "only the measured Pi process may prepare a native model turn",
            ));
        }
        let utility = self.live_evidence(&handle)?;
        if utility.phase() != "ready" || utility.fenced() {
            return Err(Error::invalid(
                "runtime_unqualified",
                "the registered runtime is not currently ready",
            ));
        }
        let shared = self
            .shared
            .upgrade()
            .ok_or_else(|| Error::invalid("runtime_unqualified", "the daemon is shutting down"))?;
        let (snapshot, receipt) = shared.protected()?.current_material(caller)?;
        let approved_tools = self
            .profile
            .registry()
            .approved
            .iter()
            .map(
                |tool| crate::daemon::native_model_turn::NativeModelApprovedTool {
                    name: tool.name.clone(),
                    schema_digest: tool.schema_digest.clone(),
                },
            )
            .collect();
        let graph = self.profile.image().pi_graph.as_str();
        let graph = format!("sha256:{}", graph.strip_prefix("sha256:").unwrap_or(graph));
        Ok(
            crate::daemon::native_model_turn::NativeModelRuntimeEvidence {
                workspace_id: self.profile.workspace_id().to_string(),
                agent_uid: handle.agent_uid.clone(),
                agent_alias: handle.alias.clone(),
                session_binding: handle.session_binding.clone(),
                runtime_id: handle.runtime_id.clone(),
                runtime_generation: handle.generation,
                owner_epoch: utility.owner_epoch(),
                os_uid: handle.os_uid,
                node_pid: handle.node_pid,
                node_starttime: handle.node_starttime,
                container_id: handle.container_id.clone(),
                image_digest: self.profile.image().digest.clone(),
                profile_digest: self.profile.digest().to_string(),
                manifest_digest: self.profile.registry().registry_digest.clone(),
                sdk_graph_digest: graph,
                approved_tools,
                snapshot_id: snapshot.snapshot_id.as_str().to_string(),
                snapshot_expires_ms: snapshot.expires_at_ms.get(),
                loaded_receipt_id: receipt.loaded_receipt_id.as_str().to_string(),
            },
        )
    }

    /// Revalidate one model evidence bundle against the live owner before a
    /// later stage uses it. Any changed generation/epoch/snapshot/fence refuses.
    pub(crate) fn revalidate_native_model_caller(
        &self,
        evidence: &crate::daemon::native_model_turn::NativeModelRuntimeEvidence,
    ) -> Result<()> {
        let caller_handle = self
            .registry
            .lock()
            .map_err(|_| Error::internal("runtime registry lock poisoned"))?
            .get(&evidence.agent_uid)
            .cloned()
            .ok_or_else(|| {
                Error::invalid("runtime_unqualified", "the runtime is no longer registered")
            })?;
        if caller_handle.runtime_id != evidence.runtime_id
            || caller_handle.generation != evidence.runtime_generation
            || caller_handle.node_pid != evidence.node_pid
            || caller_handle.node_starttime != evidence.node_starttime
        {
            return Err(Error::invalid(
                "runtime_revoked",
                "the model evidence names a superseded runtime",
            ));
        }
        let qualified = self
            .owner
            .recheck(&caller_handle.runtime_id, caller_handle.generation)?;
        let live = qualified.identity();
        if live.owner_epoch != evidence.owner_epoch
            || live.runtime_generation != evidence.runtime_generation
            || live.loaded_registry_digest != caller_handle.observed_registry_digest
        {
            return Err(Error::invalid(
                "runtime_revoked",
                "the runtime changed since the model turn was measured",
            ));
        }
        let shared = self
            .shared
            .upgrade()
            .ok_or_else(|| Error::invalid("runtime_unqualified", "the daemon is shutting down"))?;
        let protected = shared.protected()?;
        let (snapshot, receipt) = protected.current_material_for_agent(&evidence.agent_uid)?;
        if snapshot.snapshot_id.as_str() != evidence.snapshot_id
            || snapshot.expires_at_ms.get() != evidence.snapshot_expires_ms
            || receipt.loaded_receipt_id.as_str() != evidence.loaded_receipt_id
        {
            return Err(Error::invalid(
                "stale_configuration",
                "the issued snapshot/receipt changed since measurement",
            ));
        }
        self.eligibility.refresh(qualified)?;
        Ok(())
    }

    /// The actual generation reader, held only across native admission and its
    /// owner ACK, never across private SDK/provider I/O.
    pub(crate) fn native_model_admission_reader(
        &self,
        evidence: &crate::daemon::native_model_turn::NativeModelRuntimeEvidence,
    ) -> Result<crate::protected_runtime::qualified::CurrentReader<'_>> {
        self.revalidate_native_model_caller(evidence)?;
        let reader = self.eligibility.reader()?;
        let identity = reader.require()?.identity();
        if identity.workspace_id != evidence.workspace_id
            || identity.agent_uid != evidence.agent_uid
            || identity.session_binding != evidence.session_binding
            || identity.runtime_id != evidence.runtime_id
            || identity.runtime_generation != evidence.runtime_generation
            || identity.owner_epoch != evidence.owner_epoch
            || identity.node_pid != evidence.node_pid
            || identity.node_starttime != evidence.node_starttime
        {
            return Err(Error::invalid(
                "runtime_revoked",
                "the admission generation changed",
            ));
        }
        Ok(reader)
    }
}

// The coordinator itself is the broker-fence target: the owner calls it while
// this supervisor is blocked in `owner.fence`, on the listener's own thread.
impl BrokerFenceTarget for ProtectedRuntimeCoordinator {
    #[cfg(target_os = "linux")]
    fn verify_owner_callback(
        &self,
        stream: &std::os::unix::net::UnixStream,
        owner_epoch: u64,
    ) -> Result<()> {
        let client = self.owner.connected_client()?;
        client.verify_owner_callback(stream, owner_epoch)
    }

    fn fence_generation(
        &self,
        runtime_id: &str,
        owner_epoch: u64,
        generation: u64,
        reason: &str,
    ) -> Result<()> {
        let nonce = random_hex32()?;
        let _ = self
            .eligibility
            .fence_generation(runtime_id, owner_epoch, generation, &nonce)?;
        // Never deadlock an installer holding GrantCore while it waits for the
        // owner: a busy marker fence is refused, so the owner stays revoking.
        let mut slot = self
            .grant
            .try_lock()
            .map_err(|_| Error::rejected("grant marker fencing is busy"))?;
        if let Some(grant) = slot.as_mut() {
            grant.remove_runtime_installed(runtime_id, generation);
        }
        let _ = reason;
        Ok(())
    }
}

/// The truthful profile/core management context. Managerial actions have no
/// agent runtime subject, so this deliberately carries no runtime generation,
/// enrollment or loaded receipt: activation cannot depend on the activation it
/// is trying to create. `database_epoch`/`owner_epoch` are live authoritative
/// values (profile lineage + authenticated owner epoch), not synthesized times.
#[derive(Clone, Debug)]
pub(crate) struct ManagementProfileEvidence {
    pub workspace_id: String,
    pub custody_domain: &'static str,
    pub database_epoch: u64,
    pub owner_epoch: u64,
    pub profile_digest: String,
    pub supervisor_generation: String,
    pub fenced: bool,
}

impl ProtectedRuntimeCoordinator {
    pub(crate) fn management_profile_evidence(&self) -> Result<ManagementProfileEvidence> {
        let shared = self
            .shared
            .upgrade()
            .ok_or_else(|| Error::invalid("runtime_unqualified", "the daemon is shutting down"))?;
        let (witness, current) = self.owner.current_authority(&shared.store, false)?;
        if let BootAuthority::MetadataOnly(code) = current {
            return Err(Error::invalid(
                code,
                "protected management history is unavailable",
            ));
        }
        let authority = shared.store.protected_authority()?;
        if !authority.workspace_id.is_empty()
            && authority.workspace_id != self.profile.workspace_id()
        {
            return Err(Error::rejected(
                "durable core identity does not match the protected profile",
            ));
        }
        let owner_epoch = witness.owner_epoch();
        Ok(ManagementProfileEvidence {
            workspace_id: self.profile.workspace_id().to_string(),
            custody_domain: "local",
            database_epoch: self.profile.database_epoch(),
            owner_epoch,
            profile_digest: self.profile.digest().to_string(),
            supervisor_generation: self.supervisor_generation.clone(),
            fenced: authority.fenced,
        })
    }
}

impl ProtectedOwnerClient for ProtectedRuntimeCoordinator {
    /// Live, subject-specific owner evidence for one operations caller.
    fn current_eligibility(&self, subject: &RuntimeCaller) -> Result<OwnerEligibility> {
        let handle = self.handle_for_caller(subject)?;
        self.owner_eligibility(&handle)
    }

    /// Truthful profile-level management evidence (no agent runtime subject,
    /// no fabricated receipt). The backend uses this for bootstrap management.
    fn management_evidence(
        &self,
    ) -> Result<crate::daemon::protected_connections::ManagementEvidence> {
        let evidence = self.management_profile_evidence()?;
        Ok(crate::daemon::protected_connections::ManagementEvidence {
            workspace_id: evidence.workspace_id,
            custody_domain: evidence.custody_domain.to_string(),
            database_epoch: Revision::new(evidence.database_epoch)
                .map_err(|_| Error::internal("profile database epoch is not canonical"))?,
            owner_epoch: Revision::new(evidence.owner_epoch)
                .map_err(|_| Error::internal("owner epoch is not canonical"))?,
            profile_digest: Digest::try_from(evidence.profile_digest)
                .map_err(|_| Error::internal("profile digest is not canonical"))?,
            supervisor_generation: evidence.supervisor_generation,
            fenced: evidence.fenced,
        })
    }

    fn profile_registry_manifest(&self) -> Result<Option<ProfileRegistryManifest>> {
        let registry = self.profile.registry();
        Ok(Some(ProfileRegistryManifest {
            manifest_id: Ident::try_from(registry.manifest_id.clone())
                .map_err(|_| Error::internal("profile manifest id is not canonical"))?,
            manifest_revision: Revision::new(registry.manifest_revision)
                .map_err(|_| Error::internal("profile manifest revision is not canonical"))?,
            manifest_digest: Digest::try_from(registry.registry_digest.clone())
                .map_err(|_| Error::internal("profile registry digest is not canonical"))?,
            policy_digest: Digest::try_from(registry.policy_digest.clone())
                .map_err(|_| Error::internal("profile policy digest is not canonical"))?,
        }))
    }
}

struct BoundModelTask {
    guard: crate::daemon::native_model_turn::NativeModelTaskGuard,
}

impl NativeTaskGuard for BoundModelTask {
    fn fence(&self, reason: &str) {
        self.guard.fence(reason);
    }
}

impl ProtectedConsoleProvider for ProtectedRuntimeCoordinator {
    fn open_console(
        &self,
        subject: ConsoleSubject<'_>,
        stderr_log: &Path,
    ) -> Result<AttachedConsole> {
        self.open_console_subject(
            subject.alias,
            subject.agent_uid,
            subject.created,
            stderr_log,
        )
    }

    fn bind_native_task(
        &self,
        caller: &RuntimeCaller,
        client_message_id: &str,
        claim: &crate::store::NativeTurnClaim,
        turn_token: &str,
    ) -> Result<Box<dyn NativeTaskGuard>> {
        let shared = self
            .shared
            .upgrade()
            .ok_or_else(|| Error::invalid("runtime_unqualified", "the daemon is shutting down"))?;
        let broker = shared.native_model()?;
        let guard = broker.bind_task(caller, client_message_id, claim, turn_token)?;
        Ok(Box::new(BoundModelTask { guard }))
    }

    fn stop_agent(&self, agent_uid: &str, reason: &str) {
        // The owner dance is blocking; never hold the adapter's close path on
        // it, and never pretend success.
        if let Err(e) = self.stop_agent_now(agent_uid, reason) {
            self.emit_error("owned runtime stop was not confirmed", Some(e.to_string()));
        }
    }
}

// ---------------------------------------------------------------------------
// Parent hooks / Shared accessors
// ---------------------------------------------------------------------------

impl Shared {
    /// The protected runtime coordinator, when this daemon runs the reviewed
    /// `native-oci-agent/1` profile. An absent value means either the labeled
    /// ordinary daemon or a startup that failed before installation (which
    /// never falls back to a host process).
    pub(crate) fn protected_runtime(&self) -> Result<&Arc<ProtectedRuntimeCoordinator>> {
        self.protected_runtime
            .get()
            .ok_or_else(|| Error::invalid("runtime_unqualified", "protected runtime not installed"))
    }

    /// The protected profile accepts authority changes only through its
    /// one-use, checkpointed management paths. Legacy writers stay available
    /// to ordinary deployments; they cannot acknowledge rollbackable changes
    /// to protected credentials or grants.
    pub(in crate::daemon) fn refuse_legacy_protected_authority(
        &self,
        method: &str,
        params: &Value,
        peer_pid: u32,
    ) -> Result<()> {
        if self.protected_runtime.get().is_none()
            || !matches!(
                method,
                "platform_enroll"
                    | "platform_rotate"
                    | "platform_revoke"
                    | "platform_grant"
                    | "platform_ungrant"
                    | "platform_default_set"
                    | "connection_create"
                    | "connection_rotate"
                    | "connection_revoke"
                    | "connection_test"
                    | "connection_custody_initialize"
                    | "connection_custody_unlock"
                    | "connection_custody_lock"
            )
        {
            return Ok(());
        }
        self.operator_connection("protected credential management", params, peer_pid)?;
        Err(Error::invalid(
            "protected_management_required",
            "use cadence connection manage for one-use checkpointed human management",
        ))
    }

    /// The loaded root-pinned entry origin, not an execution-readiness claim.
    pub(crate) fn protected_entry_origin(&self) -> Option<&str> {
        #[cfg(all(feature = "test-seam", target_os = "linux"))]
        if let Some(fixture) = &self.test_hooks.credential_entry_fixture {
            return Some(&fixture.origin);
        }
        self.protected_runtime
            .get()
            .map(|coordinator| coordinator.profile.operator_origin())
    }

    pub(in crate::daemon) fn rpc_credential_entry_config(
        &self,
        params: &Value,
        peer_pid: u32,
    ) -> Result<Value> {
        self.operator_connection("credential entry configuration", params, peer_pid)?;
        if !matches!(params, Value::Object(object) if object.is_empty()) {
            return Err(Error::invalid(
                "invalid_request",
                "expected an empty metadata request",
            ));
        }
        #[cfg(all(feature = "test-seam", target_os = "linux"))]
        if let Some(fixture) = &self.test_hooks.credential_entry_fixture {
            let evidence = fixture.evidence()?;
            return Ok(json!({"entry": {
                "configured": true,
                "protected": true,
                "origin": fixture.origin,
                "profile_digest": evidence.profile_digest,
                "supervisor_generation": evidence.supervisor_generation,
            }}));
        }
        let Some(coordinator) = self.protected_runtime.get() else {
            return Ok(json!({"entry": {"configured": false, "protected": false}}));
        };
        Ok(json!({"entry": {
            "configured": true,
            "protected": true,
            "origin": coordinator.profile.operator_origin(),
            "profile_digest": coordinator.profile.digest(),
            "supervisor_generation": coordinator.supervisor_generation,
        }}))
    }
}

/// Install the coordinator after the `Arc<Shared>` exists. This replaces the
/// parent's unconditional `install_protected(None)` call: exactly one of the
/// two installs runs, and an active profile can never remain owner-less.
pub(crate) fn initialize(shared: &Arc<Shared>, prepared: Option<PreparedProtection>) -> Result<()> {
    let Some(prepared) = prepared else {
        return shared.install_protected(None);
    };
    let coordinator = ProtectedRuntimeCoordinator::start(shared, prepared)?;
    let provider: Arc<dyn ProtectedConsoleProvider> = coordinator.clone();
    console_port::install_console_provider(&coordinator.owner, &provider)?;
    shared.install_protected(Some(
        Arc::clone(&coordinator) as Arc<dyn ProtectedOwnerClient>
    ))?;
    shared
        .protected_runtime
        .set(Arc::clone(&coordinator))
        .map_err(|_| Error::internal("the protected runtime coordinator is already installed"))?;
    // The bounded native model broker is constructed only after the
    // coordinator is ready, and before any model operation can be routed.
    // `new` fails closed on a present-but-invalid/non-root-owned model config.
    let broker =
        crate::daemon::native_model_turn::NativeModelBroker::new(shared, Arc::clone(&coordinator))?;
    shared
        .native_model
        .set(broker)
        .map_err(|_| Error::internal("the native model broker is already installed"))?;
    Ok(())
}

// ---------------------------------------------------------------------------
// Small helpers
// ---------------------------------------------------------------------------

pub(super) fn reserved_supervisor_process() -> bool {
    (unsafe { libc::geteuid() }) == crate::daemon::supervisor_grant::SUPERVISOR_UID
}

pub(super) fn is_stable_agent_uid(value: &str) -> bool {
    let Some(rest) = value.strip_prefix("agt-") else {
        return false;
    };
    rest.len() == 32
        && rest
            .bytes()
            .all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase())
}

pub(super) fn random_hex32() -> Result<String> {
    let raw = crate::protected_runtime::random32()?;
    Ok(crate::protected_runtime::hex32(&raw))
}

/// The durable server generation for one agent registration. The registration
/// instant is a real server fact: a re-registered alias gets a new row, a new
/// stable uid and a new value. It is never a caller field.
pub(super) fn server_generation_for(created: f64) -> Result<u64> {
    let millis = created * 1000.0;
    if !millis.is_finite() || millis < 1.0 || millis >= u64::MAX as f64 {
        return Err(Error::rejected(
            "the agent registration has no durable server generation",
        ));
    }
    Ok(millis.round() as u64)
}

/// The live status of one registered runtime (diagnostics/readiness display).
pub(crate) fn runtime_status(
    coordinator: &ProtectedRuntimeCoordinator,
    runtime_id: &str,
) -> Result<RuntimeStatus> {
    coordinator.owner.observe(runtime_id)
}
