//! The root-owned `cadence-runtime-owner` service: the finite control socket,
//! the eight exact runtime methods plus the checkpoint/restore authority, the
//! deterministic Docker lifecycle and the post-start measurement/attestation
//! promotion.
//!
//! Every method measures its peer from the kernel (`SO_PEERCRED` + held
//! `/proc/<pid>/exe` digest + live starttime + enrolled generation) before it
//! reads authority out of the request. A request field can never name a
//! caller, epoch, image, mount, command or readiness. The service holds no
//! user credential key and never touches provider traffic.

mod host_cli;
mod installer_lifecycle;
mod runtime_ops;

use std::collections::HashMap;
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use crate::error::{Error, Result};

use super::attestation;
use super::docker::DockerClient;
use super::frame;
use super::keys::OwnerSigner;
use super::measure;
use super::peer;
use super::profile::LocalProfile;
use super::proof;
use super::qualified::{RuntimeIdentity, RuntimeStatus};
use super::spec;
use super::store::{AllocParams, ConsumeOutcome, Obligation, OwnerStore};
use super::strict;
use super::types::{PreparedRuntime, StartOutcome};
use super::{MAX_FRAME_BYTES, REQUEST_BUDGET, RESPONSE_BUDGET};

pub(crate) use self::host_cli::run_cli;
use self::host_cli::{is_agent_uid, peer_pid, spawn_observer};
use self::installer_lifecycle::InstallerChild;

/// How long the owner waits for the pinned observer's first verified registry.
pub(super) const OBSERVER_BUDGET: Duration = Duration::from_secs(120);

pub(crate) struct RuntimeOwnerService {
    pub(super) profile: LocalProfile,
    pub(super) store: Arc<OwnerStore>,
    pub(super) docker: DockerClient,
    /// The engine data root opened once from the fixed `/info` fact and held
    /// for the owner's lifetime. Replacing the path or bind mount later cannot
    /// redirect this trusted directory descriptor; every per-container proof
    /// still re-opens its container directory and metadata descriptors.
    pub(super) engine_mount_root: super::measure_mounts::EngineMountRoot,
    pub(super) signer: OwnerSigner,
    /// The exact owner-launched installer children, keyed by runtime id. Kept
    /// so the owner can reap/kill its own child and so a pid is never guessed.
    installers: Mutex<HashMap<String, InstallerChild>>,
}

impl RuntimeOwnerService {
    pub(crate) fn new(
        profile: LocalProfile,
        store: Arc<OwnerStore>,
        docker: DockerClient,
        signer: OwnerSigner,
    ) -> Result<Self> {
        let engine_mount_root = super::measure_mounts::EngineMountRoot::from_docker(&docker)?;
        Ok(Self {
            profile,
            store,
            docker,
            engine_mount_root,
            signer,
            installers: Mutex::new(HashMap::new()),
        })
    }

    /// Reconcile deterministic owned containers on startup. Only objects whose
    /// owner label, runtime id, nonce, profile digest and name match a stored
    /// obligation are ever stopped/removed. An unknown/foreign container is
    /// left alone; a failed retirement keeps the obligation non-executable.
    pub(crate) fn reconcile_owned(&self) -> Result<()> {
        let listed = self.docker.list_owned(spec::OWNER_LABEL)?;
        for container in listed {
            let labels = match container.get("Labels").and_then(|v| v.as_object()) {
                Some(labels) => labels,
                None => continue,
            };
            let runtime_id = match labels.get(spec::LABEL_RUNTIME).and_then(|v| v.as_str()) {
                Some(id) => id,
                None => continue,
            };
            let nonce = match labels.get(spec::LABEL_NONCE).and_then(|v| v.as_str()) {
                Some(nonce) => nonce,
                None => continue,
            };
            let profile_label = labels
                .get(spec::LABEL_PROFILE)
                .and_then(|v| v.as_str())
                .unwrap_or("");
            let name = container
                .get("Names")
                .and_then(|v| v.as_array())
                .and_then(|names| names.first())
                .and_then(|v| v.as_str())
                .map(|n| n.trim_start_matches('/').to_string())
                .unwrap_or_default();
            let row = match self.store.get(runtime_id) {
                Ok(row) => row,
                // Unknown runtime id: never stop an object we cannot prove.
                Err(_) => continue,
            };
            if row.operation_id != nonce
                || row.container_name != name
                || profile_label != self.profile.digest()
            {
                continue;
            }
            if matches!(row.phase.as_str(), "revoking" | "revoked") {
                if let Some(id) = container.get("Id").and_then(|v| v.as_str()) {
                    let _ = self.docker.stop(id);
                    let _ = self.docker.remove(id);
                }
            }
        }
        Ok(())
    }

    fn supervisor_exe_hex(&self) -> String {
        self.profile
            .supervisor()
            .exe_digest
            .strip_prefix("sha256:")
            .unwrap_or("")
            .to_string()
    }

    /// Measure the enrolled supervisor and require the generation that was
    /// enrolled for this exact live process. The first successful hello enrolls
    /// the presented generation against the measured pid/starttime; any later
    /// presentation must equal it.
    pub(super) fn admit_supervisor(
        &self,
        stream: &UnixStream,
        presented: &str,
    ) -> Result<peer::Peer> {
        if !strict::is_lower_hex(presented, 32) {
            return Err(Error::rejected(
                "supervisor generation must be 32 lowercase hex",
            ));
        }
        let (uid, gid, _pid) = peer::credentials_full(stream)?;
        if uid != self.profile.supervisor().uid || gid != self.profile.supervisor().gid {
            return Err(Error::rejected(
                "socket peer is not the configured supervisor uid/gid",
            ));
        }
        let measured = peer::admit_exe(
            stream,
            self.profile.supervisor().uid,
            &self.supervisor_exe_hex(),
        )?;
        match self
            .store
            .peer_generation("supervisor", measured.pid, measured.starttime)?
        {
            Some(enrolled) if enrolled != presented => Err(Error::rejected(
                "presented supervisor generation is not the enrolled one",
            )),
            Some(_) => Ok(measured),
            None => {
                self.store.record_peer("supervisor", presented, &measured)?;
                Ok(measured)
            }
        }
    }

    /// Require an already-enrolled supervisor process (no new enrollment).
    /// The presented generation must equal the one enrolled for this exact
    /// live pid/starttime.
    pub(super) fn require_supervisor(
        &self,
        stream: &UnixStream,
        presented: &str,
    ) -> Result<peer::Peer> {
        if !strict::is_lower_hex(presented, 32) {
            return Err(Error::rejected(
                "supervisor generation must be 32 lowercase hex",
            ));
        }
        let (uid, gid, _pid) = peer::credentials_full(stream)?;
        if uid != self.profile.supervisor().uid || gid != self.profile.supervisor().gid {
            return Err(Error::rejected(
                "socket peer is not the configured supervisor uid/gid",
            ));
        }
        let measured = peer::admit_exe(
            stream,
            self.profile.supervisor().uid,
            &self.supervisor_exe_hex(),
        )?;
        match self
            .store
            .peer_generation("supervisor", measured.pid, measured.starttime)?
        {
            Some(enrolled) if enrolled == presented => Ok(measured),
            Some(_) => Err(Error::rejected(
                "presented supervisor generation is not the enrolled one",
            )),
            None => Err(Error::rejected(
                "supervisor peer is not enrolled — a fresh hello is required",
            )),
        }
    }

    pub(super) fn require_installer_generation(&self, presented: &str) -> Result<()> {
        if presented != self.profile.installer().generation.as_str() {
            return Err(Error::rejected(
                "installer generation is not the pinned enrollment",
            ));
        }
        Ok(())
    }

    fn begin_wire(&self) -> Result<()> {
        super::store::verify_private_file(self.store.path())
    }
}

/// One control connection handled on its own thread.
pub(super) fn handle_control(service: Arc<RuntimeOwnerService>, stream: UnixStream) {
    let _ = handle_control_inner(&service, &stream);
}

fn handle_control_inner(service: &RuntimeOwnerService, stream: &UnixStream) -> Result<()> {
    let response = (|| -> Result<serde_json::Value> {
        service.begin_wire()?;
        service.reap_installers();
        let body = frame::read_frame(stream, REQUEST_BUDGET, MAX_FRAME_BYTES)?;
        let value = strict::parse(&body)?;
        let envelope = strict::object(&value, &["v", "request_id", "method"])?;
        if strict::safe_u64(envelope, "v")? != 1 {
            return Err(Error::rejected("owner frame v must be exactly 1"));
        }
        let request_id = strict::string(envelope, "request_id")?;
        if !strict::is_uuid(request_id) {
            return Err(Error::rejected("request_id must be a UUID"));
        }
        let method = strict::object(
            envelope
                .get("method")
                .ok_or_else(|| Error::rejected("method missing"))?,
            &["kind", "args"],
        )?;
        let kind = strict::string(method, "kind")?;
        let args = method
            .get("args")
            .ok_or_else(|| Error::rejected("method args missing"))?;
        match kind {
            "hello_v1" => service.hello_v1(stream, args),
            "prepare_runtime" => service.prepare(stream, args),
            "release_installer_v1" => service.release_installer(stream, args),
            "measure_challenge_installer_v1" => service.measure_challenge_installer(stream, args),
            "measure_installer_v1" => service.measure_installer(stream, args),
            "enroll_pending" => service.enroll_pending(stream, args),
            "enrolled" => service.grant_enrollment_status(stream, args, false),
            "recheck_grant" => service.grant_enrollment_status(stream, args, true),
            "consume" => service.consume(stream, args),
            "start_runtime" => service.start_runtime(stream, args),
            "recheck" => service.recheck(stream, args),
            "fence" => service.fence(stream, args),
            "observe" => service.observe(stream, args),
            "prestart_eligibility_v1" => service.prestart_eligibility(stream, args),
            "open_console_v1" => service.open_console(stream, args),
            "checkpoint" => service.checkpoint(stream, args),
            "checkpoint_receipt_v1" => service.checkpoint_receipt_v1(stream, args),
            "restore_begin" => service.restore_begin(stream, args),
            "restore_complete" => service.restore_complete(stream, args),
            _ => Err(Error::rejected("unknown owner method")),
        }
    })();
    let payload = match response {
        Ok(data) => {
            // Every success reply echoes the owner's current epoch. The
            // supervisor's authenticated client requires it on each exchange;
            // a changed/missing value invalidates the channel. The reply is
            // delivered over the socket whose kernel peer was already measured.
            let epoch = service.store.owner_epoch().unwrap_or(0);
            frame::ok_with_epoch(data, epoch)
        }
        Err(e) => frame::err(error_code(e.kind()), fixed_message(e.kind())),
    };
    frame::write_frame(stream, &payload, RESPONSE_BUDGET)
}

fn error_code(kind: &str) -> &'static str {
    match kind {
        "rejected" => "management_forbidden",
        "conflict" => "stale_revision",
        "busy" => "rate_limit",
        _ => "unavailable",
    }
}

fn fixed_message(kind: &str) -> &'static str {
    match kind {
        "rejected" => "owner refused the request",
        "conflict" => "owner state conflicted",
        "busy" => "owner is busy",
        _ => "owner authority unavailable",
    }
}

impl RuntimeOwnerService {
    /// `hello_v1` — the supervisor supplies a fresh 256-bit nonce and its
    /// stable per-process generation. The owner measures the caller from the
    /// accepted socket (uid/gid/pid/starttime + pinned supervisor executable),
    /// measures its own held executable and returns the exactly-typed
    /// `OwnerPeerProofV1`. A first hello records the process enrollment once;
    /// an existing same pid/starttime cannot change its generation.
    fn hello_v1(&self, stream: &UnixStream, args: &serde_json::Value) -> Result<serde_json::Value> {
        let m = strict::object(args, &["request_nonce", "supervisor_generation"])?;
        let nonce = strict::string(m, "request_nonce")?;
        proof::validate_nonce(nonce)?;
        let supervisor_generation = strict::string(m, "supervisor_generation")?;
        proof::validate_generation(supervisor_generation)?;
        let measured = self.admit_supervisor(stream, supervisor_generation)?;
        let owner = proof::measure_owner_self(&self.profile)?;
        let epoch = self.store.owner_epoch()?;
        proof::sign_peer_proof(
            &self.signer,
            &self.profile,
            epoch,
            nonce,
            &owner,
            &measured,
            supervisor_generation,
        )
    }

    /// The exact measured supervisor the allocation is bound to.
    pub(super) fn require_allocation_recipient(
        &self,
        row: &Obligation,
        measured: &peer::Peer,
    ) -> Result<()> {
        if row.recipient_pid != Some(measured.pid)
            || row.recipient_starttime != Some(measured.starttime)
        {
            return Err(Error::rejected(
                "allocation is bound to a different measured supervisor instance",
            ));
        }
        Ok(())
    }

    /// Only the owner-launched/enrolled installer of this exact allocation is
    /// accepted — never an arbitrary pid or a caller-created enrollment.
    pub(super) fn require_enrolled_installer(
        &self,
        row: &Obligation,
        installer_pid: u32,
        installer_starttime: u64,
    ) -> Result<String> {
        if row.installer_pid != Some(installer_pid)
            || row.installer_starttime != Some(installer_starttime)
        {
            return Err(Error::rejected(
                "installer peer is not the owner-launched/enrolled installer for this allocation",
            ));
        }
        let generation = row
            .installer_generation
            .clone()
            .ok_or_else(|| Error::rejected("allocation has no enrolled installer generation"))?;
        self.require_installer_generation(&generation)?;
        Ok(generation)
    }

    /// `measure_challenge_installer_v1` — challenge-only measurement of the
    /// actual enrolled installer for the exact allocating intent. The signed
    /// proof is usable only by `GrantCore::challenge`; it conveys no install,
    /// consume, start or custody authority.
    pub(super) fn measure_challenge_installer(
        &self,
        stream: &UnixStream,
        args: &serde_json::Value,
    ) -> Result<serde_json::Value> {
        let m = strict::object(
            args,
            &[
                "allocation_id",
                "launch_request_digest",
                "installer_pid",
                "installer_starttime",
                "request_nonce",
                "supervisor_generation",
            ],
        )?;
        let supervisor_generation = strict::string(m, "supervisor_generation")?;
        let measured = self.require_supervisor(stream, supervisor_generation)?;
        let allocation_id = strict::string(m, "allocation_id")?;
        if !strict::is_uuid(allocation_id) {
            return Err(Error::rejected("allocation_id must be a UUID"));
        }
        let launch_request_digest = strict::string(m, "launch_request_digest")?;
        strict::digest(launch_request_digest)?;
        let installer_pid = peer_pid(m, "installer_pid")?;
        let installer_starttime = strict::positive_u64(m, "installer_starttime")?;
        let nonce = strict::string(m, "request_nonce")?;
        proof::validate_nonce(nonce)?;

        let row = self.store.get(allocation_id)?;
        if row.phase != super::store::PHASE_ALLOCATING {
            return Err(Error::conflict_coded(
                "owner_phase_conflict",
                "runtime is not allocating",
            ));
        }
        if row.launch_request_digest.as_deref() != Some(launch_request_digest) {
            return Err(Error::conflict_coded(
                "owner_launch_mismatch",
                "launch request digest is not the committed intent",
            ));
        }
        self.require_allocation_recipient(&row, &measured)?;
        let installer_generation =
            self.require_enrolled_installer(&row, installer_pid, installer_starttime)?;
        if row.owner_epoch != self.store.owner_epoch()? {
            return Err(Error::conflict_coded(
                "owner_epoch_changed",
                "allocation belongs to a previous owner epoch",
            ));
        }
        proof::sign_challenge_peer_proof(
            &self.signer,
            &self.profile,
            row.owner_epoch,
            nonce,
            allocation_id,
            launch_request_digest,
            &measured,
            supervisor_generation,
            installer_pid,
            installer_starttime,
            &installer_generation,
        )
    }

    /// `measure_installer_v1` — the prepared installer proof. Only the exact
    /// prepared obligation, its enrolled supervisor recipient and its enrolled
    /// installer are accepted for the exact canonical challenge digest.
    pub(super) fn measure_installer(
        &self,
        stream: &UnixStream,
        args: &serde_json::Value,
    ) -> Result<serde_json::Value> {
        let m = strict::object(
            args,
            &[
                "challenge_digest",
                "installer_pid",
                "installer_starttime",
                "request_nonce",
                "supervisor_generation",
            ],
        )?;
        let supervisor_generation = strict::string(m, "supervisor_generation")?;
        let measured = self.require_supervisor(stream, supervisor_generation)?;
        let challenge_digest = strict::string(m, "challenge_digest")?;
        strict::digest(challenge_digest)?;
        let installer_pid = peer_pid(m, "installer_pid")?;
        let installer_starttime = strict::positive_u64(m, "installer_starttime")?;
        let nonce = strict::string(m, "request_nonce")?;
        proof::validate_nonce(nonce)?;

        let row = self
            .store
            .by_challenge(challenge_digest)?
            .ok_or_else(|| Error::rejected("no prepared obligation for this challenge"))?;
        if row.phase != super::store::PHASE_PREPARED {
            return Err(Error::rejected(
                "obligation is not prepared — the installer proof refuses",
            ));
        }
        if row.owner_epoch != self.store.owner_epoch()? {
            return Err(Error::conflict_coded(
                "owner_epoch_changed",
                "obligation belongs to a previous owner epoch",
            ));
        }
        self.require_allocation_recipient(&row, &measured)?;
        let installer_generation =
            self.require_enrolled_installer(&row, installer_pid, installer_starttime)?;
        proof::sign_installer_proof(
            &self.signer,
            &self.profile,
            row.owner_epoch,
            nonce,
            challenge_digest,
            &measured,
            installer_pid,
            installer_starttime,
            &installer_generation,
        )
    }

    /// `prepare_runtime` — authenticated allocating intent. The owner
    /// allocates the runtime, commits the exact canonical LaunchRequest/digest,
    /// the measured supervisor recipient and the actual owner-launched pinned
    /// installer; the canonical challenge stays null until `enroll_pending`.
    fn prepare(&self, stream: &UnixStream, args: &serde_json::Value) -> Result<serde_json::Value> {
        let m = strict::object(
            args,
            &[
                "stable_agent_uid",
                "session_binding",
                "server_generation",
                "profile_digest",
                "expected_owner_epoch",
                "supervisor_generation",
            ],
        )?;
        let agent_uid = strict::string(m, "stable_agent_uid")?;
        if !is_agent_uid(agent_uid) {
            return Err(Error::rejected("stable_agent_uid is not agt-<32 hex>"));
        }
        let session_binding = strict::string(m, "session_binding")?;
        if session_binding.is_empty()
            || session_binding.len() > 200
            || session_binding.bytes().any(|b| b.is_ascii_control())
        {
            return Err(Error::rejected("session_binding is malformed"));
        }
        let server_generation = strict::positive_u64(m, "server_generation")?;
        let profile_digest = strict::string(m, "profile_digest")?;
        strict::digest(profile_digest)?;
        if profile_digest != self.profile.digest() {
            return Err(Error::rejected(
                "requested profile digest is not this deployment's profile",
            ));
        }
        let expected_epoch = strict::positive_u64(m, "expected_owner_epoch")?;
        let supervisor_generation = strict::string(m, "supervisor_generation")?;
        // The cold order is hello/enrollment → prepare. A process that has not
        // completed `hello_v1` cannot earn enrollment through `prepare`.
        let measured = self.require_supervisor(stream, supervisor_generation)?;

        let epoch = self.store.owner_epoch()?;
        if expected_epoch != epoch {
            return Err(Error::conflict_coded(
                "owner_epoch_changed",
                "expected owner epoch is not current",
            ));
        }
        let (uid_start, uid_end) = self.profile.uid_range();
        let allocation = self.store.allocate(AllocParams {
            workspace_id: self.profile.workspace_id(),
            agent_uid,
            session_binding,
            server_generation,
            expected_owner_epoch: epoch,
            database_epoch: self.profile.database_epoch(),
            profile_digest: self.profile.digest(),
            max_runtimes: self.profile.max_runtimes(),
            uid_start,
            uid_end,
            run_dir: self.profile.run_dir(),
        })?;
        let launch_bytes = proof::launch_request_bytes(
            &self.profile,
            &allocation.runtime_id,
            allocation.generation,
            &allocation.operation_id,
        )?;
        let launch_request_digest = proof::launch_request_digest(&launch_bytes);
        let launch_request_json = String::from_utf8(launch_bytes)
            .map_err(|_| Error::internal("launch request is not UTF-8"))?;
        let recipient_nonce = uuid::Uuid::new_v4().to_string();
        // The pinned installer is launched by the owner itself. Its capsule is
        // withheld until the allocating intent is committed, so the installer
        // cannot race the challenge handshake.
        let (installer_pid, installer_starttime) = match self.launch_installer(&allocation) {
            Ok(launched) => launched,
            Err(e) => {
                let _ = self.store.fence(
                    &allocation.runtime_id,
                    allocation.generation,
                    "prepare did not complete",
                );
                return Err(e);
            }
        };
        if let Err(e) = self.store.set_launch_intent(
            &allocation.runtime_id,
            &launch_request_json,
            &launch_request_digest,
            measured.pid,
            measured.starttime,
            supervisor_generation,
            &recipient_nonce,
            installer_pid,
            installer_starttime,
            &self.profile.installer().generation,
        ) {
            self.kill_installer(&allocation.runtime_id);
            let _ = self.store.fence(
                &allocation.runtime_id,
                allocation.generation,
                "launch intent was not committed",
            );
            return Err(e);
        }
        if let Err(e) = self
            .stage_installer_capsule(&allocation.runtime_id)
            .and_then(|()| self.prepare_container(&allocation))
        {
            self.kill_installer(&allocation.runtime_id);
            let _ = self.store.fence(
                &allocation.runtime_id,
                allocation.generation,
                "prepare did not complete",
            );
            return Err(e);
        }
        let launch_request: serde_json::Value = serde_json::from_str(&launch_request_json)
            .map_err(|_| Error::internal("launch request is not valid JSON"))?;
        Ok(PreparedRuntime {
            listener_enrollment: std::sync::Mutex::new(None),
            runtime_id: allocation.runtime_id.clone(),
            operation_id: allocation.operation_id.clone(),
            generation: allocation.generation,
            owner_epoch: allocation.owner_epoch,
            os_uid: allocation.os_uid,
            os_gid: allocation.os_gid,
            container_name: allocation.container_name.clone(),
            ops_socket: PathBuf::from(&allocation.ops_socket),
            attest_socket: PathBuf::from(&allocation.attest_socket),
            launch_request,
            launch_request_digest,
            recipient_pid: measured.pid,
            recipient_starttime: measured.starttime,
            recipient_generation: supervisor_generation.to_string(),
            recipient_nonce,
            installer_pid,
            installer_starttime,
            installer_generation: self.profile.installer().generation.clone(),
            challenge: None,
            challenge_digest: None,
            agent_uid: agent_uid.to_string(),
            session_binding: session_binding.to_string(),
            server_generation,
            profile_digest: self.profile.digest().to_string(),
        }
        .to_json())
    }

    fn consume(&self, stream: &UnixStream, args: &serde_json::Value) -> Result<serde_json::Value> {
        let m = strict::object(args, &["challenge", "supervisor_generation"])?;
        let supervisor_generation = strict::string(m, "supervisor_generation")?;
        let measured = self.require_supervisor(stream, supervisor_generation)?;
        let challenge = m
            .get("challenge")
            .ok_or_else(|| Error::rejected("challenge missing"))?;
        let digest = self.digest_from_challenge(challenge)?;
        if let Some(row) = self.store.by_challenge(&digest)? {
            self.require_allocation_recipient(&row, &measured)?;
        }
        let outcome = self.store.consume_by_challenge(&digest)?;
        Ok(serde_json::json!({"consumed": outcome == ConsumeOutcome::Consumed}))
    }

    fn start_runtime(
        &self,
        stream: &UnixStream,
        args: &serde_json::Value,
    ) -> Result<serde_json::Value> {
        let m = strict::object(
            args,
            &["runtime_id", "expected_generation", "supervisor_generation"],
        )?;
        let supervisor_generation = strict::string(m, "supervisor_generation")?;
        self.require_supervisor(stream, supervisor_generation)?;
        let runtime_id = strict::string(m, "runtime_id")?;
        let expected = strict::positive_u64(m, "expected_generation")?;
        let row = self.store.get(runtime_id)?;
        if row.generation != expected {
            return Err(Error::conflict_coded(
                "owner_generation_changed",
                "expected generation is not current",
            ));
        }
        if row.phase != super::store::PHASE_CONSUMED {
            return Err(Error::rejected(
                "runtime is not positively consumed — start refuses",
            ));
        }
        let epoch = self.store.owner_epoch()?;
        if row.owner_epoch != epoch {
            return Err(Error::conflict_coded(
                "owner_epoch_changed",
                "runtime was authorized under a different owner epoch",
            ));
        }
        spec::seal_socket_path(Path::new(&row.ops_socket), row.os_uid, row.os_gid)?;
        let key = attestation::random32()?;
        let challenge_bytes = attestation::random32()?;
        let challenge_hex = attestation::hex32(&challenge_bytes);
        let listener =
            attestation::bind_attestation(Path::new(&row.attest_socket), row.os_uid, row.os_gid)?;
        self.store.mark_starting(runtime_id, expected)?;
        let started = self
            .docker
            .start(&row.container_name)
            .and_then(|()| {
                // Reconcile a lost start acknowledgement by exact owned name.
                self.docker.inspect(&row.container_name)
            })
            .map_err(|_| Error::unknown("container start was not positively acknowledged"));
        if started.is_err() {
            let _ = self
                .store
                .fence(runtime_id, expected, "container start unconfirmed");
            return Err(Error::unknown(
                "container start unconfirmed — obligation kept non-executable",
            ));
        }
        let spec = self.spec_for(&row);
        let measurement = match measure::measure_started(
            &self.profile,
            &spec,
            &self.docker,
            &self.engine_mount_root,
        ) {
            Ok(m) => m,
            Err(_) => {
                let _ = self
                    .store
                    .fence(runtime_id, expected, "post-start measurement failed");
                return Err(Error::unknown("post-start measurement refused readiness"));
            }
        };
        self.store.mark_observing(
            runtime_id,
            expected,
            &key,
            measurement.node_pid,
            measurement.node_starttime,
        )?;
        let expectation = attestation::AttestationExpectation {
            runtime_id: runtime_id.to_string(),
            generation: expected,
            os_uid: row.os_uid,
            node_pid: measurement.node_pid,
            node_starttime: measurement.node_starttime,
            key,
            challenge_hex,
            argv_digest: measurement.argv_digest.clone(),
            env_digest: measurement.env_digest.clone(),
        };
        spawn_observer(
            listener,
            expectation,
            Arc::clone(&self.store),
            self.profile.clone(),
            runtime_id.to_string(),
            expected,
        );
        Ok(StartOutcome {
            runtime_id: runtime_id.to_string(),
            generation: expected,
            owner_epoch: row.owner_epoch,
            phase: super::store::PHASE_OBSERVING.to_string(),
            node_pid: measurement.node_pid,
            node_starttime: measurement.node_starttime,
            container_id: measurement.container_id,
        }
        .to_json())
    }

    fn recheck(&self, stream: &UnixStream, args: &serde_json::Value) -> Result<serde_json::Value> {
        let m = strict::object(
            args,
            &["runtime_id", "expected_generation", "supervisor_generation"],
        )?;
        let supervisor_generation = strict::string(m, "supervisor_generation")?;
        self.require_supervisor(stream, supervisor_generation)?;
        let runtime_id = strict::string(m, "runtime_id")?;
        let expected = strict::positive_u64(m, "expected_generation")?;
        let row = self.store.get(runtime_id)?;
        if row.generation != expected {
            return Err(Error::conflict_coded(
                "owner_generation_changed",
                "expected generation is not current",
            ));
        }
        if !row.executable() {
            return Err(Error::rejected("runtime is not ready"));
        }
        let epoch = self.store.owner_epoch()?;
        if row.owner_epoch != epoch {
            return Err(Error::rejected("runtime owner epoch is not current"));
        }
        let observed = row
            .observed_registry_digest
            .as_deref()
            .ok_or_else(|| Error::rejected("runtime has no verified registry"))?;
        let registry_json = row
            .observed_registry_json
            .as_deref()
            .ok_or_else(|| Error::rejected("runtime has no verified registry payload"))?;
        let payload: serde_json::Value = serde_json::from_str(registry_json)
            .map_err(|_| Error::internal("stored registry payload is not JSON"))?;
        let verified = super::registry::verify_payload(&payload, &self.profile, row.generation)?;
        if verified.dynamic_digest() != observed
            || verified.stable_digest() != self.profile.registry().registry_digest
        {
            return Err(Error::rejected(
                "runtime registry is not the approved registry",
            ));
        }
        let container_id = row
            .container_id
            .clone()
            .ok_or_else(|| Error::rejected("runtime has no owned container"))?;
        let spec = self.spec_for(&row);
        let pid = row
            .node_pid
            .ok_or_else(|| Error::rejected("runtime has no measured init"))?;
        let starttime = row
            .node_starttime
            .ok_or_else(|| Error::rejected("runtime has no measured starttime"))?;
        measure::verify_live(
            &self.profile,
            &spec,
            &self.docker,
            &self.engine_mount_root,
            pid,
            starttime,
        )?;
        let identity = RuntimeIdentity {
            workspace_id: self.profile.workspace_id().to_string(),
            runtime_id: row.runtime_id.clone(),
            agent_uid: row.agent_uid.clone(),
            session_binding: row.session_binding.clone(),
            server_generation: row.server_generation,
            runtime_generation: row.generation,
            owner_epoch: row.owner_epoch,
            os_uid: row.os_uid,
            container_id,
            image_digest: self.profile.image().digest.clone(),
            profile_digest: self.profile.digest().to_string(),
            loaded_registry_digest: observed.to_string(),
            loaded_receipt_id: row
                .loaded_receipt_id
                .clone()
                .ok_or_else(|| Error::rejected("runtime has no loaded receipt"))?,
            node_pid: pid,
            node_starttime: starttime,
        };
        Ok(identity.to_json())
    }

    fn observe(&self, stream: &UnixStream, args: &serde_json::Value) -> Result<serde_json::Value> {
        let m = strict::object(args, &["runtime_id", "supervisor_generation"])?;
        let supervisor_generation = strict::string(m, "supervisor_generation")?;
        self.require_supervisor(stream, supervisor_generation)?;
        let runtime_id = strict::string(m, "runtime_id")?;
        let row = self.store.get(runtime_id)?;
        let qualified = row.executable();
        let status = RuntimeStatus {
            v: 1,
            runtime_id: row.runtime_id,
            generation: row.generation,
            owner_epoch: row.owner_epoch,
            database_epoch: self.store.database_epoch()?,
            phase: row.phase,
            agent_uid: row.agent_uid,
            session_binding: row.session_binding,
            os_uid: row.os_uid,
            qualified,
            node_pid: row.node_pid,
            loaded_registry_digest: row.observed_registry_digest,
            fenced_reason: row.fenced_reason,
        };
        serde_json::to_value(status).map_err(|_| Error::internal("status cannot be encoded"))
    }

    fn fence(&self, stream: &UnixStream, args: &serde_json::Value) -> Result<serde_json::Value> {
        let m = strict::object(
            args,
            &[
                "runtime_id",
                "expected_generation",
                "reason",
                "supervisor_generation",
            ],
        )?;
        let runtime_id = strict::string(m, "runtime_id")?;
        let expected = strict::positive_u64(m, "expected_generation")?;
        let reason = strict::string(m, "reason")?;
        let supervisor_generation = strict::string(m, "supervisor_generation")?;
        if reason.is_empty() || reason.len() > 200 {
            return Err(Error::rejected("fence reason is malformed"));
        }
        self.require_supervisor(stream, supervisor_generation)?;
        let row = self.store.get(runtime_id)?;
        if row.generation != expected {
            return Err(Error::conflict_coded(
                "owner_generation_changed",
                "expected generation is not current",
            ));
        }
        // 1. Owner fence first: stop new attestation/admission.
        self.store.fence(runtime_id, expected, reason)?;
        // 2. Take the broker generation writer fence and require its ack.
        let ack = self
            .broker_fence(runtime_id, row.owner_epoch, expected, reason)
            .map_err(|_| {
                Error::unknown(
                    "broker fence was not acknowledged — runtime remains revoking, never executable",
                )
            })?;
        // 3. Deterministically retire the owned container, then acknowledge.
        self.retire_owned(&row)
            .map_err(|_| Error::unknown("owned container retirement unconfirmed"))?;
        self.store.mark_revoked(runtime_id)?;
        self.kill_installer(runtime_id);
        serde_json::to_value(ack)
            .map_err(|_| Error::internal("fence acknowledgement cannot be encoded"))
    }
}
