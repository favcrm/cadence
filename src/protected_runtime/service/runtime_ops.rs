use std::os::unix::fs::{FileTypeExt, MetadataExt};
use std::os::unix::net::UnixStream;

use crate::error::{Error, Result};

use super::super::frame;
use super::super::peer;
use super::super::qualified::FenceAck;
use super::super::spec;
use super::super::store::{CheckpointAck, CheckpointV1, LedgerRecordV1, Obligation};
use super::super::strict;
use super::super::{MAX_FRAME_BYTES, REQUEST_BUDGET, RESPONSE_BUDGET};
use super::RuntimeOwnerService;

impl RuntimeOwnerService {
    /// `prestart_eligibility_v1` — the authenticated root-owner witness a
    /// protected store open/restore may validate against: workspace, owner and
    /// database epochs, restore state and the retained ledger watermark floor.
    /// Read-only; no caller field selects it.
    pub(super) fn prestart_eligibility(
        &self,
        stream: &UnixStream,
        args: &serde_json::Value,
    ) -> Result<serde_json::Value> {
        let m = strict::object(args, &["supervisor_generation"])?;
        let supervisor_generation = strict::string(m, "supervisor_generation")?;
        self.require_supervisor(stream, supervisor_generation)?;
        let witness = self.store.prestart_eligibility()?;
        Ok(serde_json::json!({
            "v": 1,
            "workspace_id": witness.workspace_id,
            "owner_epoch": witness.owner_epoch,
            "database_epoch": witness.database_epoch,
            "restore_state": witness.restore_state,
            "min_sequence": witness.min_sequence,
            "min_digest": witness.min_digest
        }))
    }

    /// `open_console_v1` — attach exactly this owned runtime's Pi console.
    ///
    /// The caller must be the currently enrolled supervisor process (kernel
    /// peer re-measured), the runtime must be currently executable in this
    /// owner epoch, and the presented `recipient_nonce` must be the one the
    /// owner itself minted for this launch obligation. No container name,
    /// command, mount, URL or Docker flag is accepted; the container id comes
    /// from the owner's own row.
    pub(super) fn open_console(
        &self,
        stream: &UnixStream,
        args: &serde_json::Value,
    ) -> Result<serde_json::Value> {
        let m = strict::object(
            args,
            &[
                "v",
                "runtime_id",
                "expected_generation",
                "recipient_nonce",
                "supervisor_generation",
            ],
        )?;
        if strict::safe_u64(m, "v")? != 1 {
            return Err(Error::rejected("open_console v must be exactly 1"));
        }
        let supervisor_generation = strict::string(m, "supervisor_generation")?;
        let measured = self.require_supervisor(stream, supervisor_generation)?;
        let runtime_id = strict::string(m, "runtime_id")?;
        let expected = strict::positive_u64(m, "expected_generation")?;
        let nonce = strict::string(m, "recipient_nonce")?;
        let row = self.store.get(runtime_id)?;
        if row.generation != expected {
            return Err(Error::conflict_coded(
                "owner_generation_changed",
                "expected generation is not current",
            ));
        }
        if !row.executable() {
            return Err(Error::rejected(
                "runtime is not ready — no console attachment",
            ));
        }
        if row.owner_epoch != self.store.owner_epoch()? {
            return Err(Error::rejected("runtime owner epoch is not current"));
        }
        if row.recipient_pid != Some(measured.pid)
            || row.recipient_starttime != Some(measured.starttime)
            || row.recipient_generation.as_deref() != Some(supervisor_generation)
        {
            return Err(Error::rejected(
                "console peer is not this runtime's enrolled recipient",
            ));
        }
        if row.recipient_nonce.as_deref() != Some(nonce) {
            return Err(Error::rejected(
                "console recipient nonce is not the enrolled launch nonce",
            ));
        }
        let container_id = row
            .container_id
            .clone()
            .ok_or_else(|| Error::rejected("runtime has no owned container"))?;
        let node_pid = row
            .node_pid
            .ok_or_else(|| Error::rejected("runtime has no measured init"))?;
        let node_starttime = row
            .node_starttime
            .ok_or_else(|| Error::rejected("runtime has no measured starttime"))?;
        let attach = self.docker.attach(&container_id)?;
        let token = super::attestation::hex32(&super::attestation::random32()?);
        let path = super::super::console::socket_path(self.profile.run_dir(), runtime_id);
        super::super::console::validate_path(self.profile.run_dir(), runtime_id, &path)?;
        super::super::console::spawn_owner(
            &path,
            self.profile.supervisor().gid,
            super::super::console::ConsoleGrant {
                supervisor_uid: self.profile.supervisor().uid,
                supervisor_pid: measured.pid,
                supervisor_starttime: measured.starttime,
                runtime_id: runtime_id.to_string(),
                generation: expected,
                token: token.clone(),
            },
            attach,
        )?;
        Ok(serde_json::json!({
            "v": 1,
            "runtime_id": runtime_id,
            "generation": expected,
            "console_path": path.to_string_lossy(),
            "token": token,
            "node_pid": node_pid,
            "node_starttime": node_starttime
        }))
    }

    pub(super) fn checkpoint(
        &self,
        stream: &UnixStream,
        args: &serde_json::Value,
    ) -> Result<serde_json::Value> {
        let m = strict::object(
            args,
            &[
                "checkpoint",
                "prefix",
                "runtime_generation",
                "supervisor_generation",
            ],
        )?;
        let supervisor_generation = strict::string(m, "supervisor_generation")?;
        self.require_supervisor(stream, supervisor_generation)?;
        let _ = strict::positive_u64(m, "runtime_generation")?;
        let checkpoint: CheckpointV1 = serde_json::from_value(
            m.get("checkpoint")
                .ok_or_else(|| Error::rejected("checkpoint missing"))?
                .clone(),
        )
        .map_err(|_| Error::rejected("checkpoint is malformed"))?;
        let prefix: Vec<LedgerRecordV1> = serde_json::from_value(
            m.get("prefix")
                .ok_or_else(|| Error::rejected("prefix missing"))?
                .clone(),
        )
        .map_err(|_| Error::rejected("ledger prefix is malformed"))?;
        if prefix.len() > 64 {
            return Err(Error::rejected("ledger prefix exceeds the bound"));
        }
        let ack: CheckpointAck = self.store.checkpoint(&checkpoint, &prefix)?;
        serde_json::to_value(ack).map_err(|_| Error::internal("checkpoint ack cannot be encoded"))
    }

    /// Read-only receipt for an exact ledger head the owner already verified.
    /// No prefix, no watermark write, no checkpoint insert. Only the
    /// authenticated supervisor's current owner epoch/watermark can satisfy it.
    pub(super) fn checkpoint_receipt_v1(
        &self,
        stream: &UnixStream,
        args: &serde_json::Value,
    ) -> Result<serde_json::Value> {
        let m = strict::object(args, &["checkpoint", "supervisor_generation"])?;
        let supervisor_generation = strict::string(m, "supervisor_generation")?;
        self.require_supervisor(stream, supervisor_generation)?;
        let checkpoint: CheckpointV1 = serde_json::from_value(
            m.get("checkpoint")
                .ok_or_else(|| Error::rejected("checkpoint missing"))?
                .clone(),
        )
        .map_err(|_| Error::rejected("checkpoint is malformed"))?;
        let ack = self.store.checkpoint_receipt(&checkpoint)?;
        serde_json::to_value(ack)
            .map_err(|_| Error::internal("checkpoint receipt cannot be encoded"))
    }

    pub(super) fn restore_begin(
        &self,
        stream: &UnixStream,
        args: &serde_json::Value,
    ) -> Result<serde_json::Value> {
        let m = strict::object(
            args,
            &["checkpoint", "prefix", "reason", "supervisor_generation"],
        )?;
        let supervisor_generation = strict::string(m, "supervisor_generation")?;
        self.require_supervisor(stream, supervisor_generation)?;
        let reason = strict::string(m, "reason")?;
        if reason.is_empty() || reason.len() > 200 {
            return Err(Error::rejected("restore reason is malformed"));
        }
        let checkpoint: CheckpointV1 = serde_json::from_value(
            m.get("checkpoint")
                .ok_or_else(|| Error::rejected("checkpoint missing"))?
                .clone(),
        )
        .map_err(|_| Error::rejected("checkpoint is malformed"))?;
        let prefix: Vec<LedgerRecordV1> = serde_json::from_value(
            m.get("prefix")
                .ok_or_else(|| Error::rejected("prefix missing"))?
                .clone(),
        )
        .map_err(|_| Error::rejected("ledger prefix is malformed"))?;
        if prefix.len() > 64 {
            return Err(Error::rejected("ledger prefix exceeds the bound"));
        }
        let epoch = self.store.restore_begin(&checkpoint, &prefix, reason)?;
        self.kill_all_installers();
        Ok(serde_json::json!({"owner_epoch": epoch, "restore_state": "restoring"}))
    }

    pub(super) fn restore_complete(
        &self,
        stream: &UnixStream,
        args: &serde_json::Value,
    ) -> Result<serde_json::Value> {
        let m = strict::object(args, &["expected_epoch", "supervisor_generation"])?;
        let supervisor_generation = strict::string(m, "supervisor_generation")?;
        self.require_supervisor(stream, supervisor_generation)?;
        let expected = strict::positive_u64(m, "expected_epoch")?;
        self.store.restore_complete(expected)?;
        Ok(serde_json::json!({"ok": true, "restore_state": "stable"}))
    }

    /// The owner→broker writer fence. The owner validates the supervisor-owned
    /// listening socket (inode uid/mode/accepting) and the connecting server's
    /// kernel identity, then sends a signed request and requires an exact ack.
    pub(super) fn broker_fence(
        &self,
        runtime_id: &str,
        owner_epoch: u64,
        generation: u64,
        reason: &str,
    ) -> Result<FenceAck> {
        let path = self.profile.broker_fence_socket();
        let meta = std::fs::symlink_metadata(&path).map_err(|_| {
            Error::rejected("broker fence socket is missing — start the daemon listener")
        })?;
        if !meta.file_type().is_socket() {
            return Err(Error::rejected("broker fence path is not a socket"));
        }
        if meta.uid() != self.profile.supervisor().uid {
            return Err(Error::rejected(
                "broker fence socket is not owned by the supervisor account",
            ));
        }
        if meta.mode() & 0o077 != 0 {
            return Err(Error::rejected(
                "broker fence socket is accessible to group/other",
            ));
        }
        if !spec::is_listening(&path)? {
            return Err(Error::rejected("broker fence socket is not listening"));
        }
        let stream = UnixStream::connect(&path)
            .map_err(|_| Error::unknown("broker fence connect failed"))?;
        // The server is the supervisor account running the pinned binary; the
        // owner (root) can read its held exe fd.
        let supervisor = peer::admit_exe(
            &stream,
            self.profile.supervisor().uid,
            &self.supervisor_exe_hex(),
        )
        .map_err(|_| Error::unknown("broker fence peer is not the measured supervisor"))?;
        let _ = supervisor;
        let nonce = uuid::Uuid::new_v4().to_string();
        let signature = super::super::keys::sign_fence(
            &self.signer,
            runtime_id,
            owner_epoch,
            generation,
            reason,
            &nonce,
        )?;
        let request = serde_json::json!({
            "v": 1,
            "kind": "broker_fence",
            "runtime_id": runtime_id,
            "owner_epoch": owner_epoch,
            "expected_generation": generation,
            "reason": reason,
            "nonce": nonce,
            "signature": super::super::keys::b64(&signature),
        });
        let body = serde_json::to_vec(&request)
            .map_err(|_| Error::internal("fence request cannot be encoded"))?;
        frame::write_frame(&stream, &body, RESPONSE_BUDGET)?;
        let reply = frame::read_frame(&stream, REQUEST_BUDGET, MAX_FRAME_BYTES)?;
        let value = strict::parse(&reply)?;
        let envelope = strict::object(&value, &["ok", "data"])?;
        if !strict::boolean(envelope, "ok")? {
            return Err(Error::unknown("broker fence was refused"));
        }
        let data = envelope
            .get("data")
            .ok_or_else(|| Error::unknown("broker fence ack missing"))?;
        let m = strict::object(
            data,
            &[
                "v",
                "runtime_id",
                "owner_epoch",
                "generation",
                "nonce",
                "fenced_at_ms",
            ],
        )?;
        let ack_nonce = strict::string(m, "nonce")?;
        if strict::safe_u64(m, "v")? != 1
            || strict::string(m, "runtime_id")? != runtime_id
            || strict::safe_u64(m, "owner_epoch")? != owner_epoch
            || strict::safe_u64(m, "generation")? != generation
            || ack_nonce != nonce
        {
            return Err(Error::unknown(
                "broker fence ack does not bind the exact request",
            ));
        }
        Ok(FenceAck {
            v: 1,
            runtime_id: runtime_id.to_string(),
            owner_epoch,
            generation,
            nonce,
            fenced_at_ms: strict::safe_u64(m, "fenced_at_ms")?,
        })
    }

    /// Stop and remove only the exact owned container. A missing container is
    /// already retired; a label/name mismatch refuses (never stop a foreign
    /// object); an unconfirmed Docker failure keeps the obligation revoking.
    pub(super) fn retire_owned(&self, row: &Obligation) -> Result<()> {
        let inspect = match self.docker.inspect(&row.container_name) {
            Ok(value) => value,
            Err(e) if e.kind() == "rejected" => return Ok(()),
            Err(_) => return Err(Error::unknown("container inspect unconfirmed")),
        };
        let labels = inspect
            .get("Config")
            .and_then(|c| c.get("Labels"))
            .and_then(|l| l.as_object())
            .ok_or_else(|| Error::unknown("owned container labels missing"))?;
        let label = |key: &str| labels.get(key).and_then(|v| v.as_str()).unwrap_or("");
        if label(spec::LABEL_RUNTIME) != row.runtime_id
            || label(spec::LABEL_NONCE) != row.operation_id
            || label(spec::LABEL_PROFILE) != self.profile.digest()
            || label(spec::LABEL_GENERATION) != row.generation.to_string()
        {
            return Err(Error::rejected(
                "container labels do not match the owned obligation",
            ));
        }
        let id = inspect
            .get("Id")
            .and_then(|v| v.as_str())
            .ok_or_else(|| Error::unknown("container id missing"))?;
        self.docker
            .stop(id)
            .map_err(|_| Error::unknown("container stop unconfirmed"))?;
        self.docker
            .remove(id)
            .map_err(|_| Error::unknown("container remove unconfirmed"))?;
        // The per-runtime console socket is owner-created state for this
        // runtime only; a retired runtime must not leave it attached.
        let console = super::super::console::socket_path(self.profile.run_dir(), &row.runtime_id);
        if let Ok(meta) = std::fs::symlink_metadata(&console) {
            use std::os::unix::fs::FileTypeExt;
            if meta.file_type().is_socket() && meta.uid() == 0 {
                let _ = std::fs::remove_file(&console);
            }
        }
        Ok(())
    }
}
