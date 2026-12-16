//! CAD-1085: the native protected-Connection backend.
//!
//! This module is where the trusted native adapter meets the shared planner
//! and the store authority:
//!
//! 1. the live root-owner recheck ([`ProtectedOwnerClient`]) supplies the
//!    current epoch/runtime/loaded-registry evidence — never a boolean, a
//!    caller field or a persisted row;
//! 2. [`Store::protected_commit`] re-reads every authorizing row inside one
//!    writer transaction, plans with the shared pure rule, appends the
//!    reservation to the real protected ledger, CAS-consumes the approval and
//!    inserts the immutable dispatch row;
//! 3. the complete ledger prefix is checkpointed to the external watermark
//!    and only its positive acknowledgement mints the private, non-cloneable,
//!    consuming [`ExecutionPermit`];
//! 4. the permit executes the one typed provider call with NO store lock held;
//! 5. a separate short CAS transaction settles the exact validated outcome.
//!
//! Nothing durable is an execution permit: a recovered `connection_dispatches`
//! row, a replayed invoke or an ambiguous acknowledgement can only produce a
//! status read, never another provider call.
//!
//! The bounded text operation here is the typed `text.generate@1` Connection
//! operation (fixed origin, non-streaming, no redirect/cookies/proxy/retry).
//! It is deliberately separate from the Pi model-turn/guest-bridge transport,
//! whose contract is still pending independent review.

use super::credential_entry_rpc::{
    AgentCredentialIntent, EntryContextV1, EntryTargetV1, VerifiedHumanAttemptV1, NOT_READY,
};
use super::Shared;
use crate::error::{Error, Result};
use crate::protected_runtime::ops::{OpsMethod, RuntimeCaller};
use crate::store::connection_dispatch::{
    AdmissionFactsV1, CommitOutcome, IssuedSnapshotV1, LoadedSnapshot, ProfileSnapshotIssueFactsV1,
    SnapshotIssueFactsV1,
};
use cadence_core::connection_dispatch::canonical::exact_byte_digest;
use cadence_core::connection_dispatch::dto::{
    validate_agenticos_read_policy_v1, AdmissionRequestV1, AgentOperationV1, ConnectionInvokeV1,
    CredentialRequestArgsV1, DispatchCommitV1, DispatchStateV1, FallbackPolicyV1, FenceStateV1,
    HumanSmtpVerifyAdmissionV1, HumanVerbV1, LoadedReceiptV1, ModelQuoteV1, OperationKindV1,
    ParameterPolicyV1, QuoteArgsV1, ResolvedDestinationV1, ResultArgsV1, RuntimeProfileV1,
    SendApprovalV1, SettlementV1, SnapshotArgsV1, SnapshotV1, StageSendArgsV1,
    SNAPSHOT_LIFETIME_MS,
};
use cadence_core::connection_dispatch::primitives::{
    AgentUid, Counter, Digest, EpochMs, HttpsUrl, Ident, Revision, UuidV1,
};
use cadence_core::connection_dispatch::{
    NativeBindingKindV1, NativeRuntimeBindingV1, NativeSessionV1, PrincipalBindingV1,
    PrincipalKindV1, RequesterV1, RuntimeBindingV1, RuntimeFactsV1,
};
use serde_json::{json, Value};
use std::sync::{Arc, Weak};

#[path = "protected_connections/enrollment.rs"]
mod enrollment;
#[path = "protected_connections/executors.rs"]
mod executors;
#[path = "protected_connections/support.rs"]
mod support;

use executors::{load_openrouter_key, ExecutionPermit};
#[allow(unused_imports)]
pub(crate) use executors::{DispatchPrincipal, InvokeOutcome, ProviderMaterial};
use support::{
    agent_uid_of, agenticos_provider_adapter, agenticos_read_destination,
    agenticos_read_request_body, digest, exactly_one_grant, fetch_openrouter_metadata,
    https_destination, human_principal, ident, invalid_request, invoke_response,
    message_from_effect, now_epoch_ms, operation_not_granted, parse_dto, principal_binding_digest,
    random_uuid, refused, require_agenticos_membership, runtime_binding_digest, text_request_body,
    unknown_outcome, MODEL_MAX_OUTPUT, OPENROUTER_ENDPOINT, OPENROUTER_PROVIDER,
    OPENROUTER_ROUTING, QUOTE_READS_PER_PRINCIPAL, QUOTE_READS_PER_WORKSPACE, SMTP_PROVIDER,
};

/// How long one provider call may take once the permit exists.
pub(super) const EXECUTION_DEADLINE: std::time::Duration = std::time::Duration::from_secs(60);
/// Hard cap on one model response body.
pub(super) const MODEL_RESPONSE_MAX: u64 = 1024 * 1024 + 8192;
/// The reviewed protected model origin. The exact endpoint path comes from
/// the frozen quote's fixed endpoint set; a caller never selects a transport.
pub(super) const OPENROUTER_BASE: &str = "https://openrouter.ai";

// ---------------------------------------------------------------------------
// Live owner evidence
// ---------------------------------------------------------------------------

/// The live protected runtime facts only the measured root owner can produce:
/// current owner/custody epoch, the enrolled runtime generation, the loaded
/// registry digest and the fence state. Constructed by the root-owner client
/// from authenticated owner RPCs; never from SQLite alone. It carries NO
/// snapshot/receipt ids or expiry — those are issued by this backend from the
/// real guarded evidence and the approved rows.
#[derive(Clone, Debug)]
pub(crate) struct OwnerEligibility {
    pub workspace_id: String,
    /// `local` for native custody.
    pub custody_domain: String,
    pub custody_epoch: Revision,
    pub owner_epoch: Revision,
    pub runtime_generation: Revision,
    pub enrollment_id: UuidV1,
    pub observed_registry_digest: Digest,
    pub fence: FenceStateV1,
    pub runtime_profile: RuntimeProfileV1,
}

impl OwnerEligibility {
    /// Construct the live evidence from one authenticated owner row set. The
    /// owner supplies no snapshot/receipt ids or expiry: issuance belongs to
    /// this backend, from the approved rows.
    pub(crate) fn from_owner_evidence(
        evidence: &crate::protected_runtime::OwnerEvidence,
    ) -> Result<Self> {
        let unreadable = || Error::invalid("runtime_unqualified", "owner evidence is unusable");
        Ok(Self {
            workspace_id: evidence.workspace_id().to_owned(),
            custody_domain: "local".to_string(),
            custody_epoch: Revision::new(evidence.custody_epoch()).map_err(|_| unreadable())?,
            owner_epoch: Revision::new(evidence.owner_epoch()).map_err(|_| unreadable())?,
            runtime_generation: Revision::new(evidence.runtime_generation())
                .map_err(|_| unreadable())?,
            enrollment_id: UuidV1::try_from(evidence.enrollment_id().to_owned())
                .map_err(|_| unreadable())?,
            observed_registry_digest: Digest::try_from(
                evidence.observed_registry_digest().to_owned(),
            )
            .map_err(|_| unreadable())?,
            fence: if evidence.fenced() {
                FenceStateV1::Revoking
            } else {
                FenceStateV1::Clear
            },
            runtime_profile: RuntimeProfileV1::NativeOciAgent1,
        })
    }
}

/// Boot-time protected management evidence: the profile/owner epoch and the
/// enrolled supervisor generation. It is NOT a runtime readiness claim and
/// carries no agent subject or receipt.
#[derive(Clone, Debug)]
pub(crate) struct ManagementEvidence {
    pub workspace_id: String,
    pub custody_domain: String,
    pub database_epoch: Revision,
    pub owner_epoch: Revision,
    pub profile_digest: Digest,
    pub supervisor_generation: String,
    pub fenced: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct ProfileRegistryManifest {
    pub manifest_id: Ident,
    pub manifest_revision: Revision,
    pub manifest_digest: Digest,
    pub policy_digest: Digest,
}

/// The measured coordinator's runtime and guest-independent management
/// evidence. Restore-watermark transport is installed once on the Store.
/// A transport failure is an `Err`, never an epoch value.
pub(crate) trait ProtectedOwnerClient: Send + Sync {
    /// Current eligibility for one EXACT runtime subject, resolved from the
    /// kernel-verified caller. A daemon with several agents cannot reuse one
    /// agent's evidence for another.
    fn current_eligibility(&self, subject: &RuntimeCaller) -> Result<OwnerEligibility>;
    /// Boot-time profile/owner evidence for initialize/unlock/lock and
    /// manifest/policy/grant management. It needs no agent runtime.
    fn management_evidence(&self) -> Result<ManagementEvidence>;
    /// Profile-level pinned registry manifest for native-model turns when no
    /// business Connection policy exists yet.
    fn profile_registry_manifest(&self) -> Result<Option<ProfileRegistryManifest>> {
        Ok(None)
    }
}

// ---------------------------------------------------------------------------
// The backend
// ---------------------------------------------------------------------------

/// The native protected-Connection backend. Held once per daemon through
/// `Shared::protected` (`OnceLock<Arc<ProtectedConnections>>`); it keeps only a
/// `Weak` back-reference, so there is no `Arc` cycle and no duplicate
/// authority cache. All authority still lives in the store and the root owner.
pub(crate) struct ProtectedConnections {
    shared: Weak<Shared>,
    owner: Option<Arc<dyn ProtectedOwnerClient>>,
    /// Per-process quote activation. A restart mints a new value, so a quote
    /// observed before the restart can never authorize inference afterwards.
    process_activation: String,
}

impl ProtectedConnections {
    pub(crate) fn new(shared: &Arc<Shared>, owner: Option<Arc<dyn ProtectedOwnerClient>>) -> Self {
        Self {
            shared: Arc::downgrade(shared),
            owner,
            process_activation: uuid::Uuid::new_v4().simple().to_string(),
        }
    }

    pub(super) fn shared(&self) -> Result<Arc<Shared>> {
        self.shared
            .upgrade()
            .ok_or_else(|| Error::invalid("outcome_unknown", "the daemon is shutting down"))
    }

    /// The live owner recheck for one EXACT runtime subject plus the durable
    /// authority gate. No store lock is held across the owner RPC: the store
    /// read acquires and releases the writer mutex on its own.
    pub(crate) fn eligibility_for(&self, caller: &RuntimeCaller) -> Result<OwnerEligibility> {
        let owner = self.owner.as_ref().ok_or_else(|| {
            Error::invalid(
                "runtime_unqualified",
                "no qualified protected runtime is current on this daemon",
            )
        })?;
        let eligibility = owner.current_eligibility(caller)?;
        self.check_eligibility(eligibility)
    }

    /// Boot-time management evidence, independent of any agent runtime.
    pub(crate) fn management_evidence(&self) -> Result<ManagementEvidence> {
        let owner = self.owner.as_ref().ok_or_else(|| {
            Error::invalid(
                "runtime_unqualified",
                "no qualified protected runtime is current on this daemon",
            )
        })?;
        let evidence = owner.management_evidence()?;
        if evidence.custody_domain != "local" || evidence.fenced {
            return Err(Error::invalid(
                "runtime_revoked",
                "the protected profile is fenced or revoked",
            ));
        }
        let shared = self.shared()?;
        let authority = shared.store.protected_authority()?;
        if authority.workspace_id != evidence.workspace_id
            || authority.database_epoch != evidence.database_epoch
        {
            return Err(Error::invalid(
                "placement_changed",
                "the protected workspace or database epoch changed",
            ));
        }
        Ok(evidence)
    }

    fn manifest_is_current(&self, shared: &Shared, loaded: &LoadedSnapshot) -> Result<bool> {
        if let Some(manifest) = shared
            .store
            .protected_manifest(loaded.snapshot.manifest_id.as_str())?
        {
            return Ok(manifest.material_digest == loaded.snapshot.manifest_digest
                && manifest.revision == loaded.snapshot.manifest_revision);
        }
        if loaded.snapshot.connection_bindings.is_empty()
            && loaded.snapshot.capabilities.is_empty()
            && !shared.store.protected_has_active_policy()?
        {
            if let Some(profile) = self
                .owner
                .as_ref()
                .and_then(|owner| owner.profile_registry_manifest().transpose())
                .transpose()?
            {
                return Ok(loaded.snapshot.manifest_id == profile.manifest_id
                    && loaded.snapshot.manifest_revision == profile.manifest_revision
                    && loaded.snapshot.manifest_digest == profile.manifest_digest
                    && loaded.snapshot.policy_digest == profile.policy_digest);
            }
        }
        Ok(false)
    }

    /// The current immutable material held for one stable agent, without a
    /// live socket caller. Used only to revalidate an already-issued bundle;
    /// it refuses rather than issuing without live owner evidence.
    pub(crate) fn current_material_for_agent(
        &self,
        agent_uid: &str,
    ) -> Result<(SnapshotV1, LoadedReceiptV1)> {
        AgentUid::try_from(agent_uid.to_string()).map_err(|_| {
            Error::invalid("runtime_unqualified", "the agent identity is not current")
        })?;
        let shared = self.shared()?;
        let now = now_epoch_ms()?;
        let loaded = shared
            .store
            .protected_current_snapshot_for_agent(agent_uid, now.get())?
            .ok_or_else(|| {
                Error::invalid(
                    "runtime_unqualified",
                    "no current issued material is held for this agent",
                )
            })?;
        let authority = shared.store.protected_authority()?;
        if !authority.enabled || authority.fenced {
            return Err(Error::invalid(
                "runtime_unqualified",
                "protected Connections are not enabled on this store",
            ));
        }
        if loaded.authorization_revision != authority.authorization_revision {
            return Err(Error::invalid(
                "stale_revision",
                "the protected authorization changed",
            ));
        }
        if !self.manifest_is_current(&shared, &loaded)? {
            return Err(Error::invalid(
                "loaded_state_mismatch",
                "the approved manifest changed",
            ));
        }
        Ok((loaded.snapshot, loaded.receipt))
    }

    fn check_eligibility(&self, eligibility: OwnerEligibility) -> Result<OwnerEligibility> {
        if eligibility.custody_domain != "local" || eligibility.fence != FenceStateV1::Clear {
            return Err(Error::invalid(
                "runtime_revoked",
                "the protected runtime is fenced or revoked",
            ));
        }
        let shared = self.shared()?;
        let authority = shared.store.protected_authority()?;
        if !authority.enabled || authority.fenced || !authority.ever_enabled {
            return Err(Error::invalid(
                "runtime_unqualified",
                "protected Connections are not enabled on this store",
            ));
        }
        if authority.workspace_id != eligibility.workspace_id
            || authority.database_epoch != eligibility.custody_epoch
        {
            return Err(Error::invalid(
                "placement_changed",
                "the protected workspace or database epoch changed",
            ));
        }
        Ok(eligibility)
    }

    /// The exact evidence window one issued snapshot/receipt pair supplies.
    fn loaded_runtime_facts(
        eligibility: &OwnerEligibility,
        loaded: &LoadedSnapshot,
    ) -> RuntimeFactsV1 {
        RuntimeFactsV1 {
            profile: eligibility.runtime_profile,
            runtime_generation: loaded.receipt.runtime_generation,
            enrollment_id: loaded.receipt.enrollment_id.clone(),
            loaded_receipt_id: loaded.receipt.loaded_receipt_id.clone(),
            observed_registry_digest: loaded.receipt.observed_registry_digest.clone(),
            owner_epoch: eligibility.owner_epoch,
            custody_epoch: None,
            fence: eligibility.fence,
            snapshot_issued_ms: loaded.snapshot.issued_at_ms,
            snapshot_expires_ms: loaded.snapshot.expires_at_ms,
            receipt_issued_ms: loaded.receipt.issued_at_ms,
            receipt_expires_ms: loaded.receipt.expires_at_ms,
        }
    }

    /// The evidence window of the human `smtp.verify@1` action. There is no
    /// agent runtime subject: the human entry session is the actual native
    /// session (generation 1), the observed digest is the measured profile
    /// digest from the authenticated management evidence, and the owner epoch
    /// is the live authenticated owner epoch. No guest receipt, guest
    /// generation or synthesized time is borrowed.
    fn human_runtime_facts(
        evidence: &ManagementEvidence,
        now_ms: u64,
        enrollment_id: UuidV1,
        session_id: UuidV1,
    ) -> Result<RuntimeFactsV1> {
        let expires = now_ms
            .checked_add(SNAPSHOT_LIFETIME_MS)
            .ok_or_else(|| Error::invalid("clock_regression", "the clock is unusable"))?;
        Ok(RuntimeFactsV1 {
            profile: RuntimeProfileV1::NativeOciAgent1,
            runtime_generation: Self::human_session_generation()?,
            enrollment_id,
            loaded_receipt_id: session_id,
            observed_registry_digest: evidence.profile_digest.clone(),
            owner_epoch: evidence.owner_epoch,
            custody_epoch: None,
            fence: FenceStateV1::Clear,
            snapshot_issued_ms: EpochMs::new(now_ms)
                .map_err(|_| Error::invalid("clock_regression", "the clock is unusable"))?,
            snapshot_expires_ms: EpochMs::new(expires)
                .map_err(|_| Error::invalid("clock_regression", "the clock is unusable"))?,
            receipt_issued_ms: EpochMs::new(now_ms)
                .map_err(|_| Error::invalid("clock_regression", "the clock is unusable"))?,
            receipt_expires_ms: EpochMs::new(expires)
                .map_err(|_| Error::invalid("clock_regression", "the clock is unusable"))?,
        })
    }

    /// A human entry session is created fresh and is generation 1. It is an
    /// actual native-session fact, not a borrowed guest generation.
    pub(super) fn human_session_generation() -> Result<Revision> {
        Revision::new(1).map_err(|_| Error::invalid("request_changed", "the session changed"))
    }

    // -- entry context -----------------------------------------------------

    /// The live protected context a human credential request binds. Derived
    /// from the authenticated profile/supervisor/core management evidence and
    /// the durable workspace, never from a live agent runtime or a persisted
    /// readiness flag. This is why the FIRST credential can be enrolled on a
    /// daemon with zero agents/guests; metadata reads stay available while
    /// custody is locked because this only needs the owner evidence and the
    /// store row.
    pub(crate) fn entry_context(&self, target: &EntryTargetV1) -> Result<EntryContextV1> {
        let evidence = self.management_evidence().map_err(|error| {
            if error.code().is_some() {
                error
            } else {
                Error::invalid("request_not_ready", NOT_READY)
            }
        })?;
        let shared = self.shared()?;
        let workspace_id = shared.store.connection_workspace_id()?;
        if workspace_id != evidence.workspace_id {
            return Err(Error::invalid("request_not_ready", NOT_READY));
        }
        let target_agent_uid = match target.agent_alias.as_deref() {
            Some(alias) => Some(
                shared
                    .store
                    .agent_uid_for_alias(alias)?
                    .ok_or_else(|| Error::invalid("request_not_ready", NOT_READY))?,
            ),
            None => target.participant_uid.clone(),
        };
        let not_ready = || Error::invalid("request_not_ready", NOT_READY);
        Ok(EntryContextV1 {
            workspace_id,
            custody_domain: evidence.custody_domain,
            custody_epoch: i64::try_from(evidence.database_epoch.get()).map_err(|_| not_ready())?,
            owner_epoch: i64::try_from(evidence.owner_epoch.get()).map_err(|_| not_ready())?,
            supervisor_generation: evidence.supervisor_generation,
            // No agent registry is loaded for the human management profile.
            loaded_registry_digest: None,
            target_agent_uid,
        })
    }

    // -- runtime operations ------------------------------------------------

    /// The single entry the per-runtime router calls. `caller` is server-derived
    /// from the kernel peer; no field of `args` can name an actor, runtime,
    /// workspace, revision or management authority.
    pub(crate) fn handle_runtime(
        &self,
        caller: &RuntimeCaller,
        method: OpsMethod,
        args: &Value,
    ) -> Result<Value> {
        match method {
            OpsMethod::ConnectionSnapshotV1 => self.op_snapshot(caller, args),
            OpsMethod::ConnectionModelQuoteV1 => self.op_quote(caller, args),
            OpsMethod::ConnectionStageSendV1 => self.op_stage_send(caller, args),
            OpsMethod::ConnectionInvokeV1 => self.op_invoke(caller, args),
            OpsMethod::ConnectionResultV1 => self.op_result(caller, args),
            OpsMethod::ConnectionRequestV1 => self.op_request(caller, args),
            _ => Err(Error::rejected(
                "the protected backend does not serve this operation",
            )),
        }
    }

    /// The CURRENT immutable snapshot/receipt for one exact runtime subject.
    /// Reuses a still-current issued pair, otherwise issues from the single
    /// approved manifest reachable by that agent (or from the pinned profile
    /// registry when no active business policy exists). Never accepts a caller id.
    pub(crate) fn current_material(
        &self,
        caller: &RuntimeCaller,
    ) -> Result<(SnapshotV1, LoadedReceiptV1)> {
        let eligibility = self.eligibility_for(caller)?;
        let shared = self.shared()?;
        let now = now_epoch_ms()?;
        if let Some(loaded) = shared.store.protected_current_snapshot(
            caller.agent_uid(),
            eligibility.runtime_generation.get(),
            now.get(),
        )? {
            let authority = shared.store.protected_authority()?;
            if loaded.authorization_revision == authority.authorization_revision
                && self.manifest_is_current(&shared, &loaded)?
            {
                return Ok((loaded.snapshot, loaded.receipt));
            }
        }
        let issued = match shared.store.protected_single_approved_manifest()? {
            Some(manifest_id) => self.issue_material(caller, &eligibility, manifest_id)?,
            None => {
                let profile = self
                    .owner
                    .as_ref()
                    .and_then(|owner| owner.profile_registry_manifest().transpose())
                    .transpose()?
                    .ok_or_else(|| {
                        Error::invalid("capability_unavailable", "the capability is not available")
                    })?;
                self.issue_profile_material(caller, &eligibility, profile)?
            }
        };
        Ok((issued.snapshot, issued.receipt))
    }

    fn issue_material(
        &self,
        caller: &RuntimeCaller,
        eligibility: &OwnerEligibility,
        manifest_id: Ident,
    ) -> Result<IssuedSnapshotV1> {
        let shared = self.shared()?;
        shared.store.protected_issue_snapshot(SnapshotIssueFactsV1 {
            snapshot_id: random_uuid()?,
            loaded_receipt_id: random_uuid()?,
            now_ms: now_epoch_ms()?,
            agent_uid: agent_uid_of(caller)?,
            session_binding_id: random_uuid()?,
            runtime_generation: eligibility.runtime_generation,
            enrollment_id: eligibility.enrollment_id.clone(),
            observed_registry_digest: eligibility.observed_registry_digest.clone(),
            manifest_id,
        })
    }

    fn issue_profile_material(
        &self,
        caller: &RuntimeCaller,
        eligibility: &OwnerEligibility,
        profile: ProfileRegistryManifest,
    ) -> Result<IssuedSnapshotV1> {
        let shared = self.shared()?;
        shared
            .store
            .protected_issue_profile_snapshot(ProfileSnapshotIssueFactsV1 {
                snapshot_id: random_uuid()?,
                loaded_receipt_id: random_uuid()?,
                now_ms: now_epoch_ms()?,
                agent_uid: agent_uid_of(caller)?,
                session_binding_id: random_uuid()?,
                runtime_generation: eligibility.runtime_generation,
                enrollment_id: eligibility.enrollment_id.clone(),
                observed_registry_digest: eligibility.observed_registry_digest.clone(),
                manifest_id: profile.manifest_id,
                manifest_revision: profile.manifest_revision,
                manifest_digest: profile.manifest_digest,
                policy_digest: profile.policy_digest,
            })
    }

    /// Load EXACTLY the issued selector pair the caller named and require it to
    /// describe this live subject and the current authorization revision.
    fn load_for_operation(
        &self,
        caller: &RuntimeCaller,
        eligibility: &OwnerEligibility,
        snapshot_id: &UuidV1,
        receipt_id: &UuidV1,
    ) -> Result<LoadedSnapshot> {
        if eligibility.runtime_generation.get() != caller.runtime_generation() {
            return Err(Error::invalid(
                "placement_changed",
                "the loaded runtime changed since the snapshot was issued",
            ));
        }
        let shared = self.shared()?;
        let loaded = shared
            .store
            .protected_load_snapshot(snapshot_id.as_str(), receipt_id.as_str())?
            .ok_or_else(|| {
                Error::invalid(
                    "loaded_state_mismatch",
                    "the named snapshot or loaded receipt was not issued",
                )
            })?;
        if loaded.snapshot.requester.agent_uid.as_str() != caller.agent_uid()
            || loaded.snapshot.requester.runtime_generation != eligibility.runtime_generation
            || loaded.receipt.runtime_generation != eligibility.runtime_generation
            || loaded.receipt.enrollment_id != eligibility.enrollment_id
            || loaded.receipt.observed_registry_digest != eligibility.observed_registry_digest
        {
            return Err(Error::invalid(
                "loaded_state_mismatch",
                "the loaded runtime does not match the issued receipt",
            ));
        }
        if now_epoch_ms()?.get() >= loaded.snapshot.expires_at_ms.get() {
            return Err(Error::invalid(
                "session_expired",
                "the issued snapshot has expired",
            ));
        }
        if loaded.authorization_revision
            != shared.store.protected_authority()?.authorization_revision
        {
            return Err(Error::invalid(
                "stale_revision",
                "the protected authorization changed after the snapshot was issued",
            ));
        }
        Ok(loaded)
    }

    fn agent_principal(
        &self,
        caller: &RuntimeCaller,
        eligibility: &OwnerEligibility,
        loaded: &LoadedSnapshot,
        key_id: &Ident,
    ) -> Result<DispatchPrincipal> {
        let shared = self.shared()?;
        let authority = shared.store.protected_authority()?;
        let uid = agent_uid_of(caller)?;
        let session_id = ident(caller.session_binding())?;
        let requester = RequesterV1 {
            agent_uid: uid.clone(),
            session_binding_id: loaded.snapshot.requester.session_binding_id.clone(),
            runtime_generation: loaded.snapshot.requester.runtime_generation,
        };
        let principal = PrincipalBindingV1 {
            custody_domain: ident("local")?,
            workspace_id: ident(&authority.workspace_id)?,
            kind: PrincipalKindV1::Agent,
            principal_id: session_id.clone(),
            agent_uid: uid,
            alias: None,
            native_session: Some(NativeSessionV1 {
                session_id,
                generation: eligibility.runtime_generation,
            }),
            session_authority_ref: None,
            session_generation: Some(eligibility.runtime_generation),
            conversation_generation: None,
            enrollment_generation: Revision::new(1).map_err(|_| refused())?,
            binding: RuntimeBindingV1::Native(NativeRuntimeBindingV1 {
                kind: NativeBindingKindV1::Native,
                launch_digest: digest(
                    "cadence-protected-agent-launch-v1",
                    &json!({
                        "workspace_id": authority.workspace_id,
                        "runtime_id": caller.runtime_id(),
                        "runtime_generation": eligibility.runtime_generation.get(),
                        "enrollment_id": eligibility.enrollment_id.as_str(),
                    }),
                )?,
                continuity_digest: digest(
                    "cadence-protected-agent-continuity-v1",
                    &json!({
                        "session": caller.session_binding(),
                        "loaded_receipt_id": loaded.receipt.loaded_receipt_id.as_str(),
                        "runtime_generation": loaded.receipt.runtime_generation.get(),
                    }),
                )?,
                agent_generation: eligibility.runtime_generation,
                owner_generation: eligibility.owner_epoch,
            }),
        };
        Ok(DispatchPrincipal::new(
            caller.clone(),
            requester,
            principal,
            Self::loaded_runtime_facts(eligibility, loaded),
            key_id.clone(),
            loaded.snapshot.manifest_id.clone(),
        ))
    }

    fn op_snapshot(&self, caller: &RuntimeCaller, args: &Value) -> Result<Value> {
        let args: SnapshotArgsV1 = parse_dto(args)?;
        if args.v != 1 {
            return Err(invalid_request());
        }
        let eligibility = self.eligibility_for(caller)?;
        let issued = self.issue_material(caller, &eligibility, args.manifest_id)?;
        Ok(json!({
            "snapshot": issued.snapshot,
            "loaded_receipt": issued.receipt,
        }))
    }

    fn op_quote(&self, caller: &RuntimeCaller, args: &Value) -> Result<Value> {
        let args: QuoteArgsV1 = parse_dto(args)?;
        if args.v != 1 {
            return Err(invalid_request());
        }
        let eligibility = self.eligibility_for(caller)?;
        let loaded = self.load_for_operation(
            caller,
            &eligibility,
            &args.snapshot_id,
            &args.loaded_receipt_id,
        )?;
        let shared = self.shared()?;
        let authority = shared.store.protected_authority()?;
        let connection = shared
            .store
            .protected_connection_row(args.connection_id.as_str())?
            .ok_or_else(|| Error::invalid("not_found", "the selector is unavailable"))?;
        if connection.platform != OPENROUTER_PROVIDER {
            return Err(Error::invalid(
                "operation_not_granted",
                "the Connection does not grant this operation",
            ));
        }
        let binding = loaded
            .snapshot
            .connection_bindings
            .iter()
            .find(|binding| binding.connection_id == args.connection_id)
            .ok_or_else(|| {
                Error::invalid(
                    "loaded_state_mismatch",
                    "the Connection is not bound to the issued snapshot",
                )
            })?;
        if binding.credential_revision != args.expected_credential_revision
            || binding.authorization_revision != args.expected_authorization_revision
            || binding.credential_revision.get() as i64 != connection.credential_revision
        {
            return Err(Error::invalid(
                "stale_revision",
                "the credential or authorization revision changed",
            ));
        }
        let policy_row = shared
            .store
            .protected_policy_row(args.connection_id.as_str())?
            .ok_or_else(|| {
                Error::invalid(
                    "operation_not_granted",
                    "the Connection has no reviewed protected policy",
                )
            })?;
        if policy_row.state != "active"
            || !policy_row.policy.active
            || policy_row.credential_revision != connection.credential_revision
            || !policy_row
                .policy
                .allowed_operations
                .contains(&OperationKindV1::TextGenerate)
        {
            return Err(Error::invalid(
                "operation_not_granted",
                "the Connection does not grant this operation",
            ));
        }
        if !policy_row.policy.allowed_models.contains(&args.model) {
            return Err(Error::invalid(
                "operation_not_granted",
                "the Connection does not grant this model",
            ));
        }
        let capability = loaded
            .snapshot
            .capabilities
            .iter()
            .find(|capability| capability.capability_id == args.capability_id)
            .ok_or_else(|| {
                Error::invalid("capability_unavailable", "the capability is not available")
            })?;
        if capability.operation != OperationKindV1::TextGenerate
            || capability.connection_scope != args.connection_id
        {
            return Err(Error::invalid(
                "capability_unavailable",
                "the capability is not available",
            ));
        }
        let grants = shared.store.protected_grants(
            caller.agent_uid(),
            &connection.platform,
            &connection.account,
        )?;
        let grant = exactly_one_grant(&grants, caller.agent_uid())?;
        let role_policy = shared.store.protected_role_model_policy()?;
        cadence_core::connection_dispatch::pi_model_decision(
            grant.role,
            &args.model,
            role_policy.as_ref(),
        )
        .map_err(|_| {
            Error::invalid(
                "operation_not_granted",
                "the model is not allowed for this agent role",
            )
        })?;
        let scope = policy_row
            .policy
            .data_scope(&args.data_scope_id)
            .ok_or_else(|| {
                Error::invalid("data_policy_refused", "the data scope is not approved")
            })?;
        if scope.source == cadence_core::connection_dispatch::dto::DataScopeSourceV1::CallerText
            && !scope.allow_caller_text
        {
            return Err(Error::invalid(
                "data_policy_refused",
                "the data scope is not approved",
            ));
        }
        // The metadata read has its OWN finite allowance, checked before any
        // network I/O.
        let now = now_epoch_ms()?.get();
        let (principal_reads, workspace_reads) = shared
            .store
            .protected_quote_counts(caller.session_binding(), now)?;
        if principal_reads >= QUOTE_READS_PER_PRINCIPAL
            || workspace_reads >= QUOTE_READS_PER_WORKSPACE
        {
            return Err(Error::invalid(
                "rate_limit",
                "the metadata read rate limit is reached",
            ));
        }
        let metadata = fetch_openrouter_metadata(args.model.as_str())?;
        let observed = std::cmp::max(now, authority.clock_floor_ms.get());
        let expires = observed
            .checked_add(SNAPSHOT_LIFETIME_MS)
            .ok_or_else(|| Error::invalid("clock_regression", "the clock is unusable"))?;
        let quote = ModelQuoteV1 {
            v: 1,
            quote_id: random_uuid()?,
            connection_id: args.connection_id.clone(),
            credential_revision: binding.credential_revision,
            authorization_revision: binding.authorization_revision,
            policy_revision: Revision::new(policy_row.policy_revision as u64)
                .map_err(|_| refused())?,
            provider_profile: policy_row.policy.provider_profile.clone(),
            routing_profile: ident(OPENROUTER_ROUTING)?,
            model: args.model.clone(),
            endpoints: vec![
                HttpsUrl::try_from(OPENROUTER_ENDPOINT.to_string()).map_err(|_| refused())?
            ],
            fallback: FallbackPolicyV1::Disallowed,
            parameters: ParameterPolicyV1::Required,
            service_tier: ident("default")?,
            metadata_digest: Digest::try_from(exact_byte_digest(&metadata.entry_bytes))
                .map_err(|_| refused())?,
            metadata_observed_ms: EpochMs::new(observed)
                .map_err(|_| Error::invalid("clock_regression", "the clock is unusable"))?,
            metadata_expires_ms: EpochMs::new(expires)
                .map_err(|_| Error::invalid("clock_regression", "the clock is unusable"))?,
            context_bound: Counter::new(metadata.context_bound).map_err(|_| {
                Error::invalid("pricing_unavailable", "the model bound is unusable")
            })?,
            max_output_bound: Counter::new(MODEL_MAX_OUTPUT as u64).map_err(|_| refused())?,
            price: metadata.price,
            privacy_policy: ident("provider-published")?,
            max_cost_micros: args.max_cost_micros,
        };
        cadence_core::connection_dispatch::dto::validate_model_quote_v1(&quote)
            .map_err(|_| Error::invalid("pricing_unavailable", "the quote is unusable"))?;
        shared.store.protected_put_quote(
            quote.clone(),
            caller.session_binding().to_string(),
            self.process_activation.clone(),
        )?;
        Ok(json!({"quote": quote}))
    }

    fn op_stage_send(&self, caller: &RuntimeCaller, args: &Value) -> Result<Value> {
        let args: StageSendArgsV1 = parse_dto(args)?;
        if args.v != 1 {
            return Err(invalid_request());
        }
        let eligibility = self.eligibility_for(caller)?;
        let loaded = self.load_for_operation(
            caller,
            &eligibility,
            &args.snapshot_id,
            &args.loaded_receipt_id,
        )?;
        let shared = self.shared()?;
        let authority = shared.store.protected_authority()?;
        let connection = shared
            .store
            .protected_connection_row(args.connection_id.as_str())?
            .ok_or_else(|| Error::invalid("not_found", "the selector is unavailable"))?;
        if connection.platform != SMTP_PROVIDER {
            return Err(Error::invalid(
                "operation_not_granted",
                "the Connection does not grant this operation",
            ));
        }
        let binding = loaded
            .snapshot
            .connection_bindings
            .iter()
            .find(|binding| binding.connection_id == args.connection_id)
            .ok_or_else(|| {
                Error::invalid(
                    "loaded_state_mismatch",
                    "the Connection is not bound to the issued snapshot",
                )
            })?;
        if binding.credential_revision.get() as i64 != connection.credential_revision {
            return Err(Error::invalid(
                "stale_revision",
                "the credential revision changed",
            ));
        }
        let policy_row = shared
            .store
            .protected_policy_row(args.connection_id.as_str())?
            .ok_or_else(|| {
                Error::invalid(
                    "operation_not_granted",
                    "the Connection has no reviewed protected policy",
                )
            })?;
        if policy_row.state != "active"
            || !policy_row.policy.active
            || !policy_row
                .policy
                .allowed_operations
                .contains(&OperationKindV1::SmtpSend)
        {
            return Err(Error::invalid(
                "operation_not_granted",
                "the Connection does not grant this operation",
            ));
        }
        let capability = loaded
            .snapshot
            .capabilities
            .iter()
            .find(|capability| capability.capability_id == args.capability_id)
            .ok_or_else(|| {
                Error::invalid("capability_unavailable", "the capability is not available")
            })?;
        if capability.operation != OperationKindV1::SmtpSend
            || capability.connection_scope != args.connection_id
        {
            return Err(Error::invalid(
                "capability_unavailable",
                "the capability is not available",
            ));
        }
        let grants = shared.store.protected_grants(
            caller.agent_uid(),
            &connection.platform,
            &connection.account,
        )?;
        exactly_one_grant(&grants, caller.agent_uid())?;
        // The source is the EXISTING human-decided effect. Model text can
        // never approve it; a missing/declined/wrong row refuses.
        let effect = shared
            .store
            .effect_by_id(args.source_id.as_str())?
            .ok_or_else(|| {
                Error::invalid("approval_required", "a current human approval is required")
            })?;
        if effect.state != "decided"
            || effect.decision.is_none()
            || effect.platform != connection.platform
            || effect.account != connection.account
            || effect.source_hash.as_deref() != Some(args.expected_source_digest.as_str())
        {
            return Err(Error::invalid(
                "approval_required",
                "a current human approval is required",
            ));
        }
        let message = message_from_effect(&effect)?;
        let projection = self.smtp_projection(&connection)?;
        let content_digest = effect
            .source_hash
            .clone()
            .unwrap_or_else(|| exact_byte_digest(effect.input.to_string().as_bytes()));
        let body = crate::platform::smtp::assemble_frozen(
            &projection.sender_name,
            &projection.sender,
            &projection.host,
            &message,
            &content_digest,
        )?;
        let body_digest =
            Digest::try_from(exact_byte_digest(body.as_bytes())).map_err(|_| refused())?;
        let destination = ResolvedDestinationV1 {
            kind: cadence_core::connection_dispatch::dto::DestinationKindV1::Smtp,
            host: ident(&projection.host)?,
            port: Some(projection.port),
            path: None,
        };
        let destination_digest =
            cadence_core::connection_dispatch::dto::destination_digest_for(&destination);
        let key_id = ident(&connection.custody)?;
        let principal = self.agent_principal(caller, &eligibility, &loaded, &key_id)?;
        let principal_digest = principal_binding_digest(&principal.principal)?;
        let approval_id = ident(&format!(
            "apr-{}",
            exact_byte_digest(
                format!(
                    "{}|{}|{}|{}|{}",
                    caller.session_binding(),
                    args.source_id.as_str(),
                    args.connection_id.as_str(),
                    binding.credential_revision.get(),
                    binding.authorization_revision.get(),
                )
                .as_bytes()
            )
            .trim_start_matches("sha256:")
        ))?;
        let approval = SendApprovalV1 {
            approval_id: approval_id.clone(),
            connection_id: args.connection_id.clone(),
            source_id: args.source_id.clone(),
            source_digest: args.expected_source_digest.clone(),
            action: ident("smtp.send")?,
            principal_digest,
            credential_revision: binding.credential_revision,
            authorization_revision: binding.authorization_revision,
            policy_revision: Revision::new(policy_row.policy_revision as u64)
                .map_err(|_| refused())?,
            body_digest,
            destination_digest,
            policy_digest: Digest::try_from(policy_row.policy_digest.clone())
                .map_err(|_| refused())?,
            human_decision_ref: args.source_id.clone(),
            consumed_dispatch_id: None,
        };
        let principal_key = caller.session_binding().to_string();
        let source_id = args.source_id.clone();
        let staged = shared.store.protected_stage_send_approval(
            &authority.workspace_id,
            eligibility.owner_epoch,
            digest(
                "cadence-protected-management-binding-v1",
                &json!({
                    "kind": "stage_send",
                    "connection_id": args.connection_id.as_str(),
                    "source_id": args.source_id.as_str(),
                    "runtime_generation": eligibility.runtime_generation.get(),
                }),
            )?,
            approval,
            principal_key,
            message.to,
            body.into_bytes(),
            source_id.as_str().to_string(),
            args.connection_id.as_str().to_string(),
            binding.credential_revision,
            binding.authorization_revision,
        )?;
        Ok(json!({"approval": staged}))
    }

    fn op_invoke(&self, caller: &RuntimeCaller, args: &Value) -> Result<Value> {
        let invoke: ConnectionInvokeV1 = parse_dto(args)?;
        if invoke.v != 1 {
            return Err(invalid_request());
        }
        let eligibility = self.eligibility_for(caller)?;
        let loaded = self.load_for_operation(
            caller,
            &eligibility,
            &invoke.snapshot_id,
            &invoke.loaded_receipt_id,
        )?;
        let shared = self.shared()?;
        let connection = shared
            .store
            .protected_connection_row(invoke.connection_id.as_str())?
            .ok_or_else(|| Error::invalid("not_found", "the selector is unavailable"))?;
        let binding = loaded
            .snapshot
            .connection_bindings
            .iter()
            .find(|binding| binding.connection_id == invoke.connection_id)
            .ok_or_else(|| {
                Error::invalid(
                    "loaded_state_mismatch",
                    "the Connection is not bound to the issued snapshot",
                )
            })?;
        if binding.credential_revision != invoke.expected_credential_revision
            || binding.authorization_revision != invoke.expected_authorization_revision
            || binding.credential_revision.get() as i64 != connection.credential_revision
        {
            return Err(Error::invalid(
                "stale_revision",
                "the credential or authorization revision changed",
            ));
        }
        let policy_row = shared
            .store
            .protected_policy_row(invoke.connection_id.as_str())?
            .ok_or_else(|| {
                Error::invalid(
                    "operation_not_granted",
                    "the Connection has no reviewed protected policy",
                )
            })?;
        let key_id = ident(&connection.custody)?;
        let principal = self.agent_principal(caller, &eligibility, &loaded, &key_id)?;
        let principal_digest = principal_binding_digest(&principal.principal)?;
        let material = match &invoke.operation {
            AgentOperationV1::TextGenerate(operation) => {
                let quote = shared
                    .store
                    .protected_quote(operation.quote_id.as_str())?
                    .ok_or_else(|| {
                        Error::invalid("pricing_unavailable", "the quote is unavailable")
                    })?;
                if shared
                    .store
                    .protected_quote_activation(operation.quote_id.as_str())?
                    .as_deref()
                    != Some(self.process_activation.as_str())
                {
                    return Err(Error::invalid(
                        "price_changed",
                        "the quote was observed by a previous process",
                    ));
                }
                if quote.connection_id != invoke.connection_id
                    || quote.credential_revision != binding.credential_revision
                    || quote.authorization_revision != binding.authorization_revision
                    || quote.policy_revision.get() as i64 != policy_row.policy_revision
                    || quote.model != operation.model
                    || quote.max_cost_micros != operation.max_cost_micros
                {
                    return Err(Error::invalid("price_changed", "the quote is stale"));
                }
                let endpoint = quote
                    .endpoints
                    .first()
                    .ok_or_else(|| Error::invalid("pricing_unavailable", "the quote is unusable"))?
                    .as_str();
                ProviderMaterial {
                    destination: https_destination(endpoint)?,
                    body: text_request_body(operation)?,
                    recipient: None,
                    approval_id: None,
                    key_id: key_id.clone(),
                    smtp_test_ca: None,
                }
            }
            AgentOperationV1::SmtpSend(operation) => {
                if connection.platform != SMTP_PROVIDER {
                    return Err(Error::invalid(
                        "operation_not_granted",
                        "the Connection does not grant this operation",
                    ));
                }
                let (approval, consumed, recipient, body) = shared
                    .store
                    .protected_approval_material(operation.approved_send_id.as_str())?
                    .ok_or_else(|| {
                        Error::invalid("approval_required", "a current human approval is required")
                    })?;
                if consumed.is_some()
                    || approval.connection_id != invoke.connection_id
                    || approval.credential_revision != binding.credential_revision
                    || approval.authorization_revision != binding.authorization_revision
                    || approval.policy_revision.get() as i64 != policy_row.policy_revision
                    || approval.principal_digest != principal_digest
                {
                    return Err(Error::invalid(
                        "approval_required",
                        "a current human approval is required",
                    ));
                }
                let projection = self.smtp_projection(&connection)?;
                ProviderMaterial {
                    destination: ResolvedDestinationV1 {
                        kind: cadence_core::connection_dispatch::dto::DestinationKindV1::Smtp,
                        host: ident(&projection.host)?,
                        port: Some(projection.port),
                        path: None,
                    },
                    body,
                    recipient: Some(recipient),
                    approval_id: Some(approval.approval_id.clone()),
                    key_id: key_id.clone(),
                    smtp_test_ca: shared.smtp_test_ca.clone(),
                }
            }
            // No reviewed human test-send record producer exists in this
            // profile, so the tag refuses truthfully rather than inventing a
            // record or running a second approval UI.
            AgentOperationV1::SmtpTestSend(_) => {
                return Err(Error::invalid(
                    "unsupported_verification",
                    "this profile has no reviewed human test-send record",
                ))
            }
            AgentOperationV1::AgenticosSearchConsoleReport(operation) => {
                if connection.platform != crate::platform::agenticos_provider::PLATFORM
                    || connection.scopes
                        != [crate::platform::agenticos_provider::SCOPE_DEDICATED_READ]
                {
                    return Err(operation_not_granted());
                }
                validate_agenticos_read_policy_v1(&policy_row.policy)
                    .map_err(|e| Error::invalid(e.code.as_str(), e.message))?;
                let read_policy = policy_row
                    .policy
                    .agenticos_read
                    .as_ref()
                    .ok_or_else(operation_not_granted)?;
                require_agenticos_membership(&shared, read_policy, &eligibility.workspace_id)?;
                if operation.site_url != read_policy.site_url {
                    return Err(Error::invalid(
                        "data_policy_refused",
                        "the requested site_url does not match the approved policy",
                    ));
                }
                ProviderMaterial {
                    destination: agenticos_read_destination()?,
                    body: agenticos_read_request_body(read_policy, operation)?,
                    recipient: None,
                    approval_id: None,
                    key_id: key_id.clone(),
                    smtp_test_ca: None,
                }
            }
        };
        Ok(invoke_response(
            self.dispatch(principal, invoke, loaded, material)?,
        ))
    }

    fn op_result(&self, caller: &RuntimeCaller, args: &Value) -> Result<Value> {
        let args: ResultArgsV1 = parse_dto(args)?;
        if args.v != 1 {
            return Err(invalid_request());
        }
        let eligibility = self.eligibility_for(caller)?;
        let shared = self.shared()?;
        let principal_key = caller.session_binding().to_string();
        let row = shared.store.protected_reconcile(
            args.dispatch_id.as_str(),
            args.request_id.as_str(),
            &principal_key,
        )?;
        let Some(row) = row else {
            return Err(Error::invalid("not_found", "the selector is unavailable"));
        };
        if row.commit.runtime_generation != eligibility.runtime_generation {
            return Err(Error::invalid(
                "placement_changed",
                "the loaded runtime changed since the dispatch",
            ));
        }
        // Cached results are re-authorized against the CURRENT grant/policy.
        shared.store.protected_read_authorized(
            &principal_key,
            Some(caller.agent_uid()),
            row.commit.connection_id.as_str(),
        )?;
        let mut response = json!({
            "dispatch_id": row.commit.dispatch_id,
            "request_id": row.commit.request_id,
            "state": row.state,
            "receipt": row.receipt,
        });
        if row.state == DispatchStateV1::Unknown
            && row.commit.operation_kind == OperationKindV1::AgenticosSearchConsoleReport
        {
            let platform_lookup = match (
                load_openrouter_key(&shared, &row.commit),
                agenticos_provider_adapter(&shared),
            ) {
                (Ok(token), Ok(adapter)) => match adapter.lookup_dedicated_read(
                    token.as_bytes(),
                    row.commit.idempotency_key.as_str(),
                    crate::platform::agenticos_provider::SLUG_SEARCH_CONSOLE_REPORT,
                ) {
                    Ok(lookup) => json!({
                        "outcome": lookup.outcome,
                        "recorded": lookup.recorded,
                        "status": lookup.status,
                        "billing": lookup.billing,
                    }),
                    Err(_) => json!({"outcome": "unknown", "recorded": false}),
                },
                _ => json!({"outcome": "unknown", "recorded": false}),
            };
            response["platform_lookup"] = platform_lookup;
        }
        Ok(response)
    }

    fn op_request(&self, caller: &RuntimeCaller, args: &Value) -> Result<Value> {
        let args: CredentialRequestArgsV1 = parse_dto(args)?;
        if args.v != 1 {
            return Err(invalid_request());
        }
        let eligibility = self.eligibility_for(caller)?;
        if eligibility.runtime_generation.get() != caller.runtime_generation() {
            return Err(Error::invalid(
                "placement_changed",
                "the loaded runtime changed",
            ));
        }
        let provider =
            crate::platform::connections::provider_identifier(&args.provider, "Provider")?;
        let verb = match args.verb {
            HumanVerbV1::Enroll => crate::store::credential_requests::CredentialVerb::Enroll,
            HumanVerbV1::Rotate => crate::store::credential_requests::CredentialVerb::Rotate,
            HumanVerbV1::Verify => crate::store::credential_requests::CredentialVerb::Verify,
        };
        if args.scopes.len() > 16
            || args.scopes.iter().any(|scope| {
                scope.is_empty()
                    || scope.len() > 64
                    || scope.bytes().any(|b| !(0x21..=0x7e).contains(&b))
            })
        {
            return Err(invalid_request());
        }
        let shape = match verb {
            crate::store::credential_requests::CredentialVerb::Enroll => Some(
                self.shared()?
                    .connection_descriptor(&provider)?
                    .enrollment_shapes
                    .first()
                    .cloned()
                    .ok_or_else(|| {
                        Error::invalid(
                            "capability_unavailable",
                            "the provider has no reviewed enrollment shape",
                        )
                    })?,
            ),
            _ => None,
        };
        let intent = AgentCredentialIntent {
            provider,
            verb,
            connection_id: args.connection_id,
            shape,
            scopes: args.scopes,
            expected_credential_revision: None,
            expected_authorization_revision: None,
        };
        let now = now_epoch_ms()?.get() as i64;
        let shared = self.shared()?;
        // The card must land in the chat this turn actually came from, so the
        // conversation is the broker's measured live task and its durable
        // message. The random runtime session binding is never a chat, and no
        // caller field can name one.
        let conversation = shared.native_model()?.conversation_for_turn(caller)?;
        let request = super::credential_entry_rpc::create_agent_credential_request(
            shared.as_ref(),
            caller.agent_uid(),
            &conversation,
            intent,
            now,
        )?;
        Ok(json!({
            "request": request.to_json(now),
            "status": request.status,
        }))
    }

    fn smtp_projection(
        &self,
        connection: &crate::store::connection_dispatch::ConnectionRow,
    ) -> Result<crate::platform::smtp::SmtpProjection> {
        let shared = self.shared()?;
        let record = shared
            .store
            .connection_credential(&connection.connection_id)?
            .ok_or_else(|| Error::invalid("not_found", "the credential is unavailable"))?;
        self.decode_smtp_projection(&record)
    }

    /// Decode the non-secret SMTP projection from exactly this credential
    /// record. The custody witness binds the record's own credential revision,
    /// key id and AAD, so a rotation cannot open its replacement ciphertext as
    /// the current record (or vice versa).
    pub(super) fn decode_smtp_projection(
        &self,
        record: &crate::store::CredentialRecord,
    ) -> Result<crate::platform::smtp::SmtpProjection> {
        let shared = self.shared()?;
        let operation = shared.custody_operation()?;
        let witness = operation.witness(super::custody_rpc::CustodyUse::Connections, record)?;
        let bytes = shared.platform_custody.load_encrypted(&witness)?;
        let (_, projection) = crate::platform::smtp::custody_decode(&bytes)?;
        Ok(projection)
    }

    // -- the dispatch path -------------------------------------------------

    /// Admit, commit, checkpoint, execute once and settle one typed agent
    /// operation. The permit lives only on this stack frame.
    pub(crate) fn dispatch(
        &self,
        principal: DispatchPrincipal,
        invoke: ConnectionInvokeV1,
        loaded: LoadedSnapshot,
        material: ProviderMaterial,
    ) -> Result<InvokeOutcome> {
        let eligibility = self.eligibility_for(&principal.caller)?;
        Self::cross_check_runtime(&principal, &eligibility)?;
        let shared = self.shared()?;
        let request = AdmissionRequestV1::Agent(invoke.clone());
        let resolved = material.resolved()?;
        let facts = AdmissionFactsV1 {
            dispatch_id: random_uuid()?,
            request_id: random_uuid()?,
            now_ms: now_epoch_ms()?,
            requester: principal.requester.clone(),
            principal: principal.principal.clone(),
            runtime: principal.runtime.clone(),
            resolved,
            manifest_id: principal.manifest_id.clone(),
            key_id: principal.key_id.clone(),
            approval_id: material.approval_id.clone(),
            loaded_snapshot: Some(loaded),
        };
        let commit = match shared.store.protected_commit(facts, request)? {
            CommitOutcome::Duplicate(status) => {
                let row = shared.store.protected_reconcile(
                    status.dispatch_id.as_str(),
                    status.request_id.as_str(),
                    principal.principal_key(),
                )?;
                return Ok(InvokeOutcome::Duplicate {
                    dispatch_id: status.dispatch_id.as_str().to_string(),
                    request_id: status.request_id.as_str().to_string(),
                    state: status.state,
                    receipt: row.and_then(|row| row.receipt),
                });
            }
            CommitOutcome::Committed(commit) => commit,
        };
        self.finish(shared, eligibility, commit, invoke, material)
    }

    /// Human verification runs the same admission/checkpoint/execute/settle
    /// path, but the request is `smtp.verify@1` and the principal is the
    /// claimed human attempt. It authenticates once and sends no mail.
    pub(crate) fn verify(
        &self,
        attempt: &VerifiedHumanAttemptV1,
        material: ProviderMaterial,
        evidence: ManagementEvidence,
    ) -> Result<SettlementV1> {
        let verification_request_id = attempt
            .verification_request_id()
            .ok_or_else(|| Error::invalid("request_changed", "the verification record changed"))?;
        let connection_id = attempt
            .connection_id()
            .ok_or_else(|| Error::invalid("request_changed", "the verification target changed"))?;
        let credential_revision = Revision::new(
            attempt
                .expected_credential_revision()
                .ok_or_else(|| Error::invalid("request_changed", "the revision changed"))?
                as u64,
        )
        .map_err(|_| Error::invalid("request_changed", "the revision changed"))?;
        let authorization_revision = Revision::new(
            attempt
                .expected_authorization_revision()
                .ok_or_else(|| Error::invalid("request_changed", "the revision changed"))?
                as u64,
        )
        .map_err(|_| Error::invalid("request_changed", "the revision changed"))?;
        let shared = self.shared()?;
        let (requester, principal) =
            human_principal(attempt, evidence.owner_epoch, &evidence.workspace_id)?;
        let now = now_epoch_ms()?;
        let verification_uuid = UuidV1::try_from(verification_request_id.to_string())
            .map_err(|_| Error::invalid("request_changed", "the request id changed"))?;
        // The claimed human attempt and the server verification id are the
        // actual, non-authorizing selectors this verification binds.
        let enrollment_id = UuidV1::try_from(attempt.attempt_id().to_string())
            .map_err(|_| Error::invalid("request_changed", "the attempt id changed"))?;
        let request = AdmissionRequestV1::HumanSmtpVerify(HumanSmtpVerifyAdmissionV1 {
            v: 1,
            connection_id: ident(connection_id)?,
            expected_credential_revision: credential_revision,
            expected_authorization_revision: authorization_revision,
            verification_request_id: verification_uuid.clone(),
        });
        let facts = AdmissionFactsV1 {
            dispatch_id: random_uuid()?,
            request_id: verification_uuid.clone(),
            now_ms: now,
            requester,
            principal,
            runtime: Self::human_runtime_facts(
                &evidence,
                now.get(),
                enrollment_id,
                verification_uuid,
            )?,
            resolved: material.resolved()?,
            manifest_id: None,
            key_id: material.key_id.clone(),
            approval_id: None,
            loaded_snapshot: None,
        };
        let commit = match shared.store.protected_commit(facts, request)? {
            CommitOutcome::Duplicate(status) => {
                return Err(Error::invalid(
                    if status.state == DispatchStateV1::Committed {
                        "request_not_ready"
                    } else {
                        "already_submitted"
                    },
                    "the verification request was already used",
                ))
            }
            CommitOutcome::Committed(commit) => commit,
        };
        self.finish_human(shared, evidence.owner_epoch, commit, material)
    }

    fn cross_check_runtime(
        principal: &DispatchPrincipal,
        eligibility: &OwnerEligibility,
    ) -> Result<()> {
        if principal.runtime.owner_epoch != eligibility.owner_epoch
            || principal.runtime.runtime_generation != eligibility.runtime_generation
            || principal.runtime.observed_registry_digest != eligibility.observed_registry_digest
            || principal.runtime.enrollment_id != eligibility.enrollment_id
            || principal.runtime.fence != FenceStateV1::Clear
        {
            return Err(Error::invalid(
                "placement_changed",
                "the loaded runtime changed since the snapshot was issued",
            ));
        }
        Ok(())
    }

    // -- commit → checkpoint → permit → execute → settle --------------------

    fn finish(
        &self,
        shared: Arc<Shared>,
        eligibility: OwnerEligibility,
        commit: DispatchCommitV1,
        invoke: ConnectionInvokeV1,
        material: ProviderMaterial,
    ) -> Result<InvokeOutcome> {
        let permit = match self.permit(&shared, eligibility.owner_epoch, &commit, material) {
            Ok(permit) => permit,
            Err(error) => {
                // No acknowledgement means no provider I/O. The reservation
                // stays held and the durable row is readable as `unknown`.
                let _ = shared.store.protected_settle(commit, unknown_outcome());
                return Err(error);
            }
        };
        let outcome = permit.execute(&shared, &invoke);
        let settlement = shared.store.protected_settle(commit, outcome)?;
        Ok(InvokeOutcome::Settled(settlement))
    }

    fn finish_human(
        &self,
        shared: Arc<Shared>,
        owner_epoch: Revision,
        commit: DispatchCommitV1,
        material: ProviderMaterial,
    ) -> Result<SettlementV1> {
        let mut permit = match self.permit(&shared, owner_epoch, &commit, material) {
            Ok(permit) => permit,
            Err(error) => {
                let _ = shared.store.protected_settle(commit, unknown_outcome());
                return Err(error);
            }
        };
        let outcome = permit.execute_human_verify(&shared);
        shared.store.protected_settle(commit, outcome)
    }

    /// Acknowledge the committed head and mint the one-shot permit.
    /// Nothing durable can reconstruct this value.
    ///
    /// A verification call has zero metered cost, so its checkpoint binds the
    /// same committed head but measures no spend.
    fn permit(
        &self,
        shared: &Arc<Shared>,
        owner_epoch: Revision,
        commit: &DispatchCommitV1,
        material: ProviderMaterial,
    ) -> Result<ExecutionPermit> {
        shared.store.protected_acknowledge_commit(
            commit,
            owner_epoch,
            runtime_binding_digest(commit),
        )?;
        Ok(ExecutionPermit {
            commit: commit.clone(),
            material,
            consumed: false,
        })
    }
}

#[cfg(all(test, feature = "test-seam"))]
#[path = "protected_connections_epoch_acceptance_20261027.rs"]
mod protected_connections_epoch_acceptance_20261027;

#[cfg(all(test, feature = "test-seam"))]
#[path = "protected_connections_agenticos_read_acceptance.rs"]
mod protected_connections_agenticos_read_acceptance;
