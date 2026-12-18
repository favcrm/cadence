use std::io::Write;
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};

use crate::daemon::supervisor_grant::{
    canonical_challenge_bytes, canonical_challenge_value, parse_challenge_bytes, parse_request,
    LaunchBinding, Lineage, Pins, Recipient, SupervisorChallenge,
};
use crate::error::{Error, Result};

use super::super::peer;
use super::super::profile::LocalProfile;
use super::super::proof;
use super::super::spec::{self, RuntimeSpec};
use super::super::store::Obligation;
use super::super::strict;
use super::super::MAX_FRAME_BYTES;
use super::RuntimeOwnerService;

/// One owner-launched installer child. The capsule is staged after the
/// allocating intent commits and is written only by `release_installer_v1`.
pub(super) struct InstallerChild {
    pub(super) child: Child,
    pub(super) pid: u32,
    pub(super) starttime: u64,
    pub(super) started_at: std::time::Instant,
    pub(super) capsule: Option<Vec<u8>>,
    pub(super) released: bool,
}

impl RuntimeOwnerService {
    /// Spawn only the fixed pinned installer entry, with a cleared environment
    /// and no caller-selected argv. The child's stdin stays open until
    /// `release_installer_v1` writes the staged capsule. The owner measures the
    /// actual child: root uid, pinned executable digest, stable starttime.
    #[allow(clippy::disallowed_methods)] // the pinned installer is launched with a fixed argv
    pub(super) fn launch_installer(
        &self,
        allocation: &super::super::store::Allocation,
    ) -> Result<(u32, u64)> {
        if self.profile.profile_path() != Path::new(super::super::PROFILE_PATH) {
            return Err(Error::rejected(
                "owner-launched installer requires the fixed production profile path",
            ));
        }
        let fresh = LocalProfile::load_production()?;
        if fresh.digest() != self.profile.digest() {
            return Err(Error::rejected(
                "fixed production profile bytes changed since the owner loaded them",
            ));
        }
        let path = Path::new(&self.profile.installer().path);
        let mut child = Command::new(path)
            .arg(super::super::INSTALLER_LAUNCH_ARG)
            .env_clear()
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .map_err(|_| Error::unknown("pinned installer could not be launched"))?;
        let pid = child.id();
        let starttime = match peer::starttime(pid) {
            Some(value) => value,
            None => {
                let _ = child.kill();
                let _ = child.wait();
                return Err(Error::unknown("installer starttime is unreadable"));
            }
        };
        if let Err(e) = proof::installer_measurement(&self.profile, pid, starttime) {
            let _ = child.kill();
            let _ = child.wait();
            return Err(e);
        }
        let mut guard = self
            .installers
            .lock()
            .map_err(|_| Error::internal("installer registry mutex is poisoned"))?;
        if guard.contains_key(&allocation.runtime_id) {
            drop(guard);
            let _ = child.kill();
            let _ = child.wait();
            return Err(Error::conflict_coded(
                "owner_installer_conflict",
                "an installer child is already enrolled for this runtime",
            ));
        }
        guard.insert(
            allocation.runtime_id.clone(),
            InstallerChild {
                child,
                pid,
                starttime,
                started_at: std::time::Instant::now(),
                capsule: None,
                released: false,
            },
        );
        Ok((pid, starttime))
    }

    /// Build and stage (but do not write) the exact capsule for this committed
    /// allocation. The challenge is the same `expected_challenge` derivation
    /// `enroll_pending` validates; the profile digest binds the exact bytes the
    /// installer will load.
    pub(super) fn stage_installer_capsule(&self, runtime_id: &str) -> Result<()> {
        let row = self.store.get(runtime_id)?;
        let challenge = self.expected_challenge(&row)?;
        let capsule = serde_json::json!({
            "v": 1,
            "kind": "owner_launched_install",
            "runtime_id": &row.runtime_id,
            "operation_id": &row.operation_id,
            "generation": row.generation,
            "installer_generation": row
                .installer_generation
                .as_deref()
                .ok_or_else(|| Error::internal("installer generation is not committed"))?,
            "recipient_generation": row
                .recipient_generation
                .as_deref()
                .ok_or_else(|| Error::internal("recipient generation is not committed"))?,
            "recipient_nonce": row
                .recipient_nonce
                .as_deref()
                .ok_or_else(|| Error::internal("recipient nonce is not committed"))?,
            "profile_digest": self.profile.digest(),
            "grant_socket": self.profile.supervisor_grant_socket().to_string_lossy(),
            "challenge": canonical_challenge_value(&challenge),
        });
        let mut bytes = serde_json::to_vec(&capsule)
            .map_err(|_| Error::internal("installer capsule cannot be encoded"))?;
        if bytes.len() + 1 > MAX_FRAME_BYTES {
            return Err(Error::internal("installer capsule exceeds the bound"));
        }
        bytes.push(b'\n');
        let mut guard = self
            .installers
            .lock()
            .map_err(|_| Error::internal("installer registry mutex is poisoned"))?;
        let entry = guard
            .get_mut(runtime_id)
            .ok_or_else(|| Error::internal("installer child is not enrolled"))?;
        if entry.released || entry.capsule.is_some() {
            return Err(Error::conflict_coded(
                "owner_installer_conflict",
                "installer capsule is already staged",
            ));
        }
        entry.capsule = Some(bytes);
        Ok(())
    }

    /// Reap exited children and kill only a child that exceeded its absolute
    /// outer lifetime. A live installer is never killed by a normal start.
    pub(super) fn reap_installers(&self) {
        let Ok(mut guard) = self.installers.lock() else {
            return;
        };
        let mut gone = Vec::new();
        for (id, entry) in guard.iter_mut() {
            match entry.child.try_wait() {
                Ok(Some(_)) => gone.push(id.clone()),
                Ok(None) if entry.started_at.elapsed() > std::time::Duration::from_secs(120) => {
                    let _ = entry.child.kill();
                    let _ = entry.child.wait();
                    gone.push(id.clone());
                }
                _ => {}
            }
        }
        for id in gone {
            let _ = guard.remove(&id);
        }
    }

    pub(super) fn kill_installer(&self, runtime_id: &str) {
        if let Ok(mut guard) = self.installers.lock() {
            if let Some(mut entry) = guard.remove(runtime_id) {
                let _ = entry.child.kill();
                let _ = entry.child.wait();
            }
        }
    }

    pub(super) fn kill_all_installers(&self) {
        if let Ok(mut guard) = self.installers.lock() {
            for (_, mut entry) in guard.drain() {
                let _ = entry.child.kill();
                let _ = entry.child.wait();
            }
        }
    }

    pub(super) fn challenge_pins(&self) -> Pins {
        Pins {
            source: self.profile.image().source.clone(),
            image: self.profile.image().reference.clone(),
            helper: self.profile.image().helper.clone(),
            node: self.profile.image().node.clone(),
            pi_graph: self.profile.image().pi_graph.clone(),
            policy: self.profile.image().policy.clone(),
        }
    }

    pub(super) fn challenge_lineage(&self) -> Lineage {
        Lineage {
            reference: self.profile.lineage_reference().to_string(),
            database_epoch: self.profile.database_epoch(),
        }
    }

    /// Build dirs and create the deterministic owned container. The canonical
    /// challenge does not exist yet; it is bound once by `enroll_pending`.
    pub(super) fn prepare_container(
        &self,
        allocation: &super::super::store::Allocation,
    ) -> Result<()> {
        spec::prepare_runtime_dir(
            self.profile.run_dir(),
            &allocation.runtime_id,
            self.profile.supervisor().gid,
            Path::new(&allocation.ops_socket),
            Path::new(&allocation.attest_socket),
        )?;
        let runtime_spec = RuntimeSpec {
            runtime_id: allocation.runtime_id.clone(),
            generation: allocation.generation,
            owner_epoch: allocation.owner_epoch,
            nonce: allocation.operation_id.clone(),
            os_uid: allocation.os_uid,
            os_gid: allocation.os_gid,
            container_name: allocation.container_name.clone(),
            ops_socket: PathBuf::from(&allocation.ops_socket),
            attest_socket: PathBuf::from(&allocation.attest_socket),
        };
        let body = spec::create_body(&self.profile, &runtime_spec)?;
        let created = self
            .docker
            .create(&allocation.container_name, &body)
            .map_err(|_| {
                Error::unknown(
                    "owned container create was not positively acknowledged; the obligation is fenced",
                )
            })?;
        self.store
            .record_container(&allocation.runtime_id, &created.id)
    }

    pub(super) fn spec_for(&self, row: &Obligation) -> RuntimeSpec {
        RuntimeSpec {
            runtime_id: row.runtime_id.clone(),
            generation: row.generation,
            owner_epoch: row.owner_epoch,
            nonce: row.operation_id.clone(),
            os_uid: row.os_uid,
            os_gid: row.os_gid,
            container_name: row.container_name.clone(),
            ops_socket: PathBuf::from(&row.ops_socket),
            attest_socket: PathBuf::from(&row.attest_socket),
        }
    }

    /// The single owner-side derivation of the exact canonical challenge for a
    /// committed allocation. `enroll_pending` compares the supervisor's bytes
    /// to this value; the release capsule carries the same value to the
    /// installer. It adds no second challenge grammar.
    pub(super) fn expected_challenge(&self, row: &Obligation) -> Result<SupervisorChallenge> {
        let launch_json = row
            .launch_request_json
            .as_deref()
            .ok_or_else(|| Error::rejected("allocation has no committed launch request"))?;
        let launch_value: serde_json::Value = serde_json::from_str(launch_json)
            .map_err(|_| Error::internal("stored launch request is not JSON"))?;
        let launch_request = parse_request(&launch_value)?;
        let recipient_pid = row
            .recipient_pid
            .ok_or_else(|| Error::rejected("allocation has no measured supervisor recipient"))?;
        let recipient_starttime = row
            .recipient_starttime
            .ok_or_else(|| Error::rejected("allocation has no measured supervisor recipient"))?;
        let recipient_generation = row
            .recipient_generation
            .clone()
            .ok_or_else(|| Error::rejected("allocation has no measured supervisor recipient"))?;
        let recipient_nonce = row
            .recipient_nonce
            .clone()
            .ok_or_else(|| Error::rejected("allocation has no recipient nonce"))?;
        Ok(SupervisorChallenge {
            launch: LaunchBinding {
                epoch: row.owner_epoch,
                request: launch_request,
            },
            recipient: Recipient {
                pid: recipient_pid,
                starttime: recipient_starttime.to_string(),
                generation: recipient_generation,
                nonce: recipient_nonce,
            },
            pins: self.challenge_pins(),
            lineage: self.challenge_lineage(),
        })
    }

    pub(super) fn enroll_pending(
        &self,
        stream: &UnixStream,
        args: &serde_json::Value,
    ) -> Result<serde_json::Value> {
        let m = strict::object(args, &["runtime_id", "challenge", "supervisor_generation"])?;
        let runtime_id = strict::string(m, "runtime_id")?;
        let supervisor_generation = strict::string(m, "supervisor_generation")?;
        let measured = self.require_supervisor(stream, supervisor_generation)?;
        let challenge_value = m
            .get("challenge")
            .ok_or_else(|| Error::rejected("challenge missing"))?;
        let provided = parse_challenge_bytes(
            &serde_json::to_vec(challenge_value)
                .map_err(|_| Error::rejected("challenge is not encodable"))?,
        )?;
        let row = self.store.get(runtime_id)?;
        self.require_allocation_recipient(&row, &measured)?;
        if row.recipient_generation.as_deref() != Some(supervisor_generation) {
            return Err(Error::rejected(
                "allocation recipient generation is not this supervisor",
            ));
        }
        if row.phase != super::super::store::PHASE_ALLOCATING {
            return Err(Error::conflict_coded(
                "owner_phase_conflict",
                "runtime is not allocating",
            ));
        }
        let expected = self.expected_challenge(&row)?;
        let expected_bytes = canonical_challenge_bytes(&expected)?;
        if canonical_challenge_bytes(&provided)? != expected_bytes {
            return Err(Error::conflict_coded(
                "owner_challenge_mismatch",
                "enrolled challenge is not the exactly allocated launch request/recipient",
            ));
        }
        let digest = super::super::store::challenge_digest(&expected_bytes);
        let challenge_json = String::from_utf8(expected_bytes)
            .map_err(|_| Error::internal("challenge is not UTF-8"))?;
        self.store
            .set_challenge(runtime_id, &challenge_json, &digest)?;
        self.store.mark_prepared(runtime_id, &digest)?;
        Ok(serde_json::json!({
            "runtime_id": runtime_id,
            "phase": "prepared",
            "challenge_digest": digest,
        }))
    }

    /// `release_installer_v1` — deliver the staged capsule to the exact
    /// owner-launched installer for the committed allocation. Authenticated by
    /// the measured/enrolled supervisor and the exact row/profile/epoch. This
    /// only writes bytes to the owner's own child; it grants no install,
    /// consume, start or launch evidence.
    pub(super) fn release_installer(
        &self,
        stream: &UnixStream,
        args: &serde_json::Value,
    ) -> Result<serde_json::Value> {
        let m = strict::object(
            args,
            &[
                "runtime_id",
                "operation_id",
                "generation",
                "supervisor_generation",
            ],
        )?;
        let supervisor_generation = strict::string(m, "supervisor_generation")?;
        let measured = self.require_supervisor(stream, supervisor_generation)?;
        let runtime_id = strict::string(m, "runtime_id")?;
        if !strict::is_uuid(runtime_id) {
            return Err(Error::rejected("runtime_id must be a UUID"));
        }
        let operation_id = strict::string(m, "operation_id")?;
        if !strict::is_uuid(operation_id) {
            return Err(Error::rejected("operation_id must be a UUID"));
        }
        let generation = strict::positive_u64(m, "generation")?;
        let row = self.store.get(runtime_id)?;
        if row.phase != super::super::store::PHASE_ALLOCATING {
            return Err(Error::conflict_coded(
                "owner_phase_conflict",
                "runtime is not allocating",
            ));
        }
        if row.operation_id != operation_id || row.generation != generation {
            return Err(Error::conflict_coded(
                "owner_launch_mismatch",
                "release does not name the committed allocation",
            ));
        }
        if row.profile_digest != self.profile.digest() {
            return Err(Error::rejected(
                "allocation profile is not this owner profile",
            ));
        }
        if row.owner_epoch != self.store.owner_epoch()? {
            return Err(Error::conflict_coded(
                "owner_epoch_changed",
                "allocation belongs to a previous owner epoch",
            ));
        }
        self.require_allocation_recipient(&row, &measured)?;
        if row.recipient_generation.as_deref() != Some(supervisor_generation) {
            return Err(Error::rejected(
                "allocation recipient generation is not this supervisor",
            ));
        }
        let installer_pid = row
            .installer_pid
            .ok_or_else(|| Error::rejected("allocation has no enrolled installer"))?;
        let installer_starttime = row
            .installer_starttime
            .ok_or_else(|| Error::rejected("allocation has no enrolled installer"))?;
        let installer_generation = row
            .installer_generation
            .clone()
            .ok_or_else(|| Error::rejected("allocation has no enrolled installer generation"))?;
        if installer_generation != self.profile.installer().generation {
            return Err(Error::rejected(
                "allocation installer generation is not the pinned one",
            ));
        }
        let fresh = LocalProfile::load_production()?;
        if fresh.digest() != self.profile.digest() {
            return Err(Error::rejected(
                "fixed production profile bytes changed before delivery",
            ));
        }

        let mut remove = false;
        let outcome: Result<()> =
            {
                let mut guard = self
                    .installers
                    .lock()
                    .map_err(|_| Error::internal("installer registry mutex is poisoned"))?;
                let Some(entry) = guard.get_mut(runtime_id) else {
                    return Err(Error::rejected("installer child is not enrolled"));
                };
                if entry.released {
                    return Err(Error::conflict_coded(
                        "owner_installer_conflict",
                        "installer capsule was already released",
                    ));
                }
                if entry.pid != installer_pid || entry.starttime != installer_starttime {
                    return Err(Error::rejected("installer child is not the enrolled one"));
                }
                if entry.capsule.is_none() {
                    return Err(Error::internal("installer capsule is not staged"));
                }
                match entry.child.try_wait() {
                    Ok(Some(_)) => {
                        remove = true;
                        Err(Error::unknown("installer exited before capsule delivery"))
                    }
                    Ok(None) => {
                        if let Err(e) =
                            proof::installer_measurement(&self.profile, entry.pid, entry.starttime)
                        {
                            remove = true;
                            Err(e)
                        } else {
                            let bytes = entry.capsule.take().ok_or_else(|| {
                                Error::internal("installer capsule is not staged")
                            })?;
                            let write = (|| -> Result<()> {
                                let stdin = entry.child.stdin.as_mut().ok_or_else(|| {
                                    Error::internal("installer stdin is not held")
                                })?;
                                stdin.write_all(&bytes).map_err(|_| {
                                    Error::unknown("installer capsule could not be delivered")
                                })?;
                                stdin.flush().map_err(|_| {
                                    Error::unknown("installer capsule could not be delivered")
                                })?;
                                entry.child.stdin.take();
                                entry.released = true;
                                Ok(())
                            })();
                            if write.is_err() {
                                remove = true;
                            }
                            write
                        }
                    }
                    Err(_) => {
                        remove = true;
                        Err(Error::unknown("installer child state is unreadable"))
                    }
                }
            };
        if remove {
            if let Ok(mut guard) = self.installers.lock() {
                if let Some(mut entry) = guard.remove(runtime_id) {
                    let _ = entry.child.kill();
                    let _ = entry.child.wait();
                }
            }
        }
        if let Err(e) = outcome {
            let _ = self
                .store
                .fence(runtime_id, generation, "installer capsule delivery failed");
            return Err(e);
        }
        Ok(serde_json::json!({"v": 1, "released": true}))
    }

    pub(super) fn digest_from_challenge(&self, challenge: &serde_json::Value) -> Result<String> {
        let canonical = canonical_challenge_bytes(&parse_challenge_bytes(
            &serde_json::to_vec(challenge)
                .map_err(|_| Error::rejected("challenge is not encodable"))?,
        )?)?;
        Ok(super::super::store::challenge_digest(&canonical))
    }

    pub(super) fn grant_enrollment_status(
        &self,
        stream: &UnixStream,
        args: &serde_json::Value,
        allow_consumed: bool,
    ) -> Result<serde_json::Value> {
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
        let epoch = self.store.owner_epoch()?;
        let enrolled = if allow_consumed {
            self.store.recheck_grant(&digest, epoch)?
        } else {
            self.store.enrolled(&digest, epoch)?
        };
        Ok(serde_json::json!({"enrolled": enrolled, "owner_epoch": epoch}))
    }
}
