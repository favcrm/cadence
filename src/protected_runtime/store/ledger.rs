use rusqlite::{params, Connection, OptionalExtension};

use cadence_core::connection_dispatch::ledger::LedgerError;
use cadence_core::connection_dispatch::primitives::{Counter, Digest, Revision};

use crate::error::{Error, Result};

use super::{
    conflicts, db, now_ms, CheckpointAck, CheckpointV1, LedgerRecordV1, LedgerWatermarkV1,
    Obligation, OwnerStore, PHASE_REVOKING,
};

impl OwnerStore {
    /// Advance the external watermark monotonically. Equal sequence/different
    /// digest refuses; a stale sequence cannot lower it.
    pub(crate) fn checkpoint(
        &self,
        cp: &CheckpointV1,
        prefix: &[LedgerRecordV1],
    ) -> Result<CheckpointAck> {
        cp.validate().map_err(ledger_error)?;
        if cp.ledger_head.sequence.get() == 0 {
            return Err(Error::rejected(
                "checkpoint names the genesis sequence — no mutation to acknowledge",
            ));
        }
        if cp.workspace_id.as_str() != self.workspace_id {
            return Err(Error::rejected("checkpoint workspace does not match"));
        }
        // r3: the native plane selector is `local` (the data custody domain is
        // a separate field and is never conflated with this one).
        if cp.custody_domain.as_str() != "local" {
            return Err(Error::rejected("checkpoint custody domain does not match"));
        }
        if cp.custody_epoch.is_some() {
            return Err(Error::rejected(
                "native owner checkpoint may not carry a hosted custody epoch",
            ));
        }
        let now = now_ms();
        let mut guard = self.lock()?;
        let tx = guard
            .transaction()
            .map_err(|e| Error::internal(format!("checkpoint transaction: {e}")))?;
        let (epoch, db_epoch): (i64, i64) = tx
            .query_row(
                "SELECT owner_epoch, database_epoch FROM owner_meta WHERE id = 1",
                [],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .map_err(|e| Error::internal(format!("checkpoint meta read: {e}")))?;
        let owner = cp
            .owner_epoch
            .ok_or_else(|| Error::rejected("checkpoint has no owner epoch"))?;
        if owner.get() != epoch as u64 || cp.database_epoch.get() != db_epoch as u64 {
            return Err(conflicts(
                "checkpoint database/owner epoch does not match the live authority",
            ));
        }
        // The shared watermark is the only comparison implementation: equal
        // sequence with a different digest and stale sequences refuse; a jump
        // requires the immutable prefix.
        let mut watermark = load_watermark(&tx)?;
        let before_minimum = watermark.minimum_sequence;
        watermark
            .accept_checkpoint(cp, prefix)
            .map_err(ledger_error)?;
        // Equal-head accept_checkpoint does not examine the prefix. Only an
        // empty suffix may accompany it; never persist unexamined rows.
        if cp.ledger_head.sequence == before_minimum && !prefix.is_empty() {
            return Err(Error::rejected(
                "equal-head checkpoint must not carry ledger records",
            ));
        }
        persist_watermark(&tx, &watermark)?;
        // Persist every record head the shared chain just verified, so a later
        // older-before-newer writer can obtain an exact read-only receipt.
        for record in prefix {
            verify_or_insert_checkpoint_row(
                &tx,
                &record.sequence,
                &record.digest,
                &record.database_epoch,
                &cp.runtime_binding_digest,
                now,
            )?;
        }
        verify_or_insert_checkpoint_row(
            &tx,
            &cp.ledger_head.sequence,
            &cp.ledger_head.digest,
            &cp.database_epoch,
            &cp.runtime_binding_digest,
            now,
        )?;
        tx.commit()
            .map_err(|e| Error::internal(format!("checkpoint commit: {e}")))?;
        Ok(CheckpointAck {
            v: cadence_core::connection_dispatch::ledger::LEDGER_CONTRACT_VERSION,
            workspace_id: cp.workspace_id.clone(),
            custody_domain: cp.custody_domain,
            database_epoch: cp.database_epoch,
            sequence: cp.ledger_head.sequence,
            digest: cp.ledger_head.digest.clone(),
        })
    }

    /// Read-only receipt for an exact ledger head the owner has already
    /// verified through the shared chain. Never writes the watermark, never
    /// inserts a checkpoint, and never lowers/raises either. Used only for the
    /// older-before-newer concurrent case where the authenticated watermark
    /// already advanced past this head.
    pub(crate) fn checkpoint_receipt(&self, cp: &CheckpointV1) -> Result<CheckpointAck> {
        // A receipt refusal is never a mutation-kind "conflict": malformed,
        // absent or conflicting receipt evidence is a definite rejection.
        cp.validate()
            .map_err(|_| Error::rejected("receipt checkpoint is malformed"))?;
        if cp.workspace_id.as_str() != self.workspace_id {
            return Err(Error::rejected("receipt workspace does not match"));
        }
        if cp.custody_domain.as_str() != "local" {
            return Err(Error::rejected("receipt custody domain does not match"));
        }
        if cp.custody_epoch.is_some() {
            return Err(Error::rejected(
                "native owner receipt may not carry a hosted custody epoch",
            ));
        }
        if cp.ledger_head.sequence.get() == 0 {
            return Err(Error::rejected(
                "receipt names the genesis sequence — no mutation to acknowledge",
            ));
        }
        let mut guard = self.lock()?;
        let tx = guard
            .transaction()
            .map_err(|e| Error::internal(format!("receipt transaction: {e}")))?;
        let (live_owner_epoch, live_database_epoch, restore_state): (i64, i64, String) = tx
            .query_row(
                "SELECT owner_epoch, database_epoch, restore_state FROM owner_meta WHERE id = 1",
                [],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
            )
            .map_err(|e| Error::internal(format!("receipt meta read: {e}")))?;
        let owner_epoch = cp
            .owner_epoch
            .ok_or_else(|| Error::rejected("receipt has no owner epoch"))?;
        if owner_epoch.get() != live_owner_epoch as u64
            || cp.database_epoch.get() != live_database_epoch as u64
        {
            return Err(Error::rejected(
                "receipt database/owner epoch does not match the live authority",
            ));
        }
        if restore_state != "stable" {
            return Err(Error::rejected(
                "receipt requires a stable owner restore state",
            ));
        }
        let watermark = load_watermark(&tx)?;
        if cp.ledger_head.sequence > watermark.minimum_sequence {
            return Err(Error::rejected(
                "receipt head is newer than the owner watermark",
            ));
        }
        let row: Option<(String, i64)> = tx
            .query_row(
                "SELECT digest, database_epoch FROM owner_checkpoints WHERE sequence = ?1",
                params![cp.ledger_head.sequence.to_string()],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()
            .map_err(|e| Error::internal(format!("receipt read: {e}")))?;
        let Some((digest, database_epoch)) = row else {
            return Err(Error::rejected(
                "no owner receipt exists for this exact ledger head",
            ));
        };
        if digest != cp.ledger_head.digest.as_str()
            || database_epoch != cp.database_epoch.get() as i64
        {
            return Err(Error::rejected(
                "owner receipt does not match the exact ledger head",
            ));
        }
        let ack = CheckpointAck {
            v: cadence_core::connection_dispatch::ledger::LEDGER_CONTRACT_VERSION,
            workspace_id: cp.workspace_id.clone(),
            custody_domain: cp.custody_domain,
            database_epoch: cp.database_epoch,
            sequence: cp.ledger_head.sequence,
            digest: cp.ledger_head.digest.clone(),
        };
        tx.commit()
            .map_err(|e| Error::internal(format!("receipt commit: {e}")))?;
        Ok(ack)
    }

    /// `restore_begin` — only the measured installer. Records the checkpoint,
    /// fences the current epoch, preserves all history and requires a new
    /// epoch before readiness.
    pub(crate) fn restore_begin(
        &self,
        cp: &CheckpointV1,
        prefix: &[LedgerRecordV1],
        reason: &str,
    ) -> Result<u64> {
        self.checkpoint(cp, prefix)?;
        let now = now_ms();
        let mut guard = self.lock()?;
        let tx = guard
            .transaction()
            .map_err(|e| Error::internal(format!("restore_begin transaction: {e}")))?;
        let epoch: i64 = tx
            .query_row("SELECT owner_epoch FROM owner_meta WHERE id = 1", [], |r| {
                r.get(0)
            })
            .map_err(|e| Error::internal(format!("restore_begin epoch: {e}")))?;
        let next = epoch as u64 + 1;
        if next > super::super::MAX_SAFE_INT {
            return Err(Error::rejected("owner epoch exhausted"));
        }
        fence_every_runtime(&tx, reason, now)?;
        tx.execute(
            "UPDATE owner_meta SET restore_state = 'restoring', owner_epoch = ?1 WHERE id = 1",
            params![next as i64],
        )
        .map_err(|e| Error::internal(format!("restore_begin meta: {e}")))?;
        tx.execute(
            "INSERT INTO restore_log (action, owner_epoch, database_epoch, at_ms) VALUES ('begin', ?1, ?2, ?3)",
            params![next as i64, cp.database_epoch.get() as i64, now as i64],
        )
        .map_err(|e| Error::internal(format!("restore_begin log: {e}")))?;
        tx.commit()
            .map_err(|e| Error::internal(format!("restore_begin commit: {e}")))?;
        Ok(next)
    }

    /// `restore_complete` — requires the preserved history to satisfy the
    /// external watermark and a strictly newer epoch; leaves all grants and
    /// runtimes revoked, never restores admission.
    pub(crate) fn restore_complete(&self, expected_epoch: u64) -> Result<()> {
        let now = now_ms();
        let mut guard = self.lock()?;
        let tx = guard
            .transaction()
            .map_err(|e| Error::internal(format!("restore_complete transaction: {e}")))?;
        let (epoch, state): (i64, String) = tx
            .query_row(
                "SELECT owner_epoch, restore_state FROM owner_meta WHERE id = 1",
                [],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .map_err(|e| Error::internal(format!("restore_complete read: {e}")))?;
        if state != "restoring" {
            return Err(Error::rejected("owner is not restoring"));
        }
        if epoch as u64 != expected_epoch {
            return Err(conflicts("restore epoch does not match"));
        }
        // The preserved history must still contain the exact watermark head;
        // a missing/forked prefix refuses recovery instead of resetting the
        // external floor.
        let watermark = load_watermark(&tx)?;
        if watermark.minimum_sequence.get() > 0 {
            let recorded: Option<String> = tx
                .query_row(
                    "SELECT digest FROM owner_checkpoints WHERE sequence = ?1",
                    params![watermark.minimum_sequence.to_string()],
                    |r| r.get(0),
                )
                .optional()
                .map_err(|e| Error::internal(format!("restore checkpoint read: {e}")))?;
            if recorded.as_deref() != Some(watermark.minimum_digest.as_str()) {
                return Err(Error::rejected(
                    "preserved history does not satisfy the external watermark",
                ));
            }
        }
        tx.execute(
            "UPDATE owner_meta SET restore_state = 'stable' WHERE id = 1",
            [],
        )
        .map_err(|e| Error::internal(format!("restore_complete meta: {e}")))?;
        tx.execute(
            "INSERT INTO restore_log (action, owner_epoch, database_epoch, at_ms) \
             SELECT 'complete', owner_epoch, database_epoch, ?1 FROM owner_meta WHERE id = 1",
            params![now as i64],
        )
        .map_err(|e| Error::internal(format!("restore_complete log: {e}")))?;
        tx.commit()
            .map_err(|e| Error::internal(format!("restore_complete commit: {e}")))?;
        Ok(())
    }

    pub(crate) fn record_peer(
        &self,
        role: &str,
        generation: &str,
        peer: &super::super::peer::Peer,
    ) -> Result<()> {
        let now = now_ms();
        let guard = self.lock()?;
        db(guard.execute(
            "INSERT OR REPLACE INTO peer_enrollments (role, generation, pid, starttime, exe_digest, enrolled_at_ms) \
             VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
            params![
                role,
                generation,
                peer.pid as i64,
                peer.starttime as i64,
                super::super::peer::hex(&peer.exe_digest),
                now as i64
            ],
        ))?;
        Ok(())
    }

    /// The pinned generation for a live peer identity, if enrolled.
    pub(crate) fn peer_generation(
        &self,
        role: &str,
        pid: u32,
        starttime: u64,
    ) -> Result<Option<String>> {
        let guard = self.lock()?;
        guard
            .query_row(
                "SELECT generation FROM peer_enrollments WHERE role = ?1 AND pid = ?2 AND starttime = ?3",
                params![role, pid as i64, starttime as i64],
                |r| r.get(0),
            )
            .optional()
            .map_err(|e| Error::internal(format!("peer enrollment read: {e}")))
    }

    /// Every obligation that may still own a container, for reconciliation.
    pub(crate) fn live_obligations(&self) -> Result<Vec<Obligation>> {
        let guard = self.lock()?;
        let mut stmt = db(guard.prepare(&format!(
            "SELECT {OBLIGATION_COLUMNS} FROM runtime_obligations \
             WHERE phase NOT IN ('revoked') ORDER BY created_at_ms ASC"
        )))?;
        let rows = db(stmt.query_map([], row_to_obligation))?;
        let mut out = Vec::new();
        for row in rows {
            out.push(db(row)?);
        }
        Ok(out)
    }

    pub(super) fn cas(
        &self,
        runtime_id: &str,
        from: &str,
        to: &str,
        challenge_digest: Option<&str>,
    ) -> Result<()> {
        let now = now_ms();
        let mut guard = self.lock()?;
        let tx = guard
            .transaction()
            .map_err(|e| Error::internal(format!("transition transaction: {e}")))?;
        let changed = match challenge_digest {
            Some(digest) => tx
                .execute(
                    "UPDATE runtime_obligations SET phase = ?3, updated_at_ms = ?4 \
                     WHERE runtime_id = ?1 AND phase = ?2 AND challenge_digest = ?5",
                    params![runtime_id, from, to, now as i64, digest],
                )
                .map_err(|e| Error::internal(format!("transition update: {e}")))?,
            None => tx
                .execute(
                    "UPDATE runtime_obligations SET phase = ?3, updated_at_ms = ?4 \
                     WHERE runtime_id = ?1 AND phase = ?2",
                    params![runtime_id, from, to, now as i64],
                )
                .map_err(|e| Error::internal(format!("transition update: {e}")))?,
        };
        if changed != 1 {
            return Err(conflicts(format!(
                "runtime is not {from} for the requested transition"
            )));
        }
        append_transition(&tx, runtime_id, from, to, now)?;
        tx.commit()
            .map_err(|e| Error::internal(format!("transition commit: {e}")))?;
        Ok(())
    }

    pub(super) fn cas_generation(
        &self,
        runtime_id: &str,
        from: &str,
        to: &str,
        generation: u64,
    ) -> Result<()> {
        let now = now_ms();
        let mut guard = self.lock()?;
        let tx = guard
            .transaction()
            .map_err(|e| Error::internal(format!("transition transaction: {e}")))?;
        let changed = tx
            .execute(
                "UPDATE runtime_obligations SET phase = ?3, updated_at_ms = ?4 \
                 WHERE runtime_id = ?1 AND phase = ?2 AND generation = ?5",
                params![runtime_id, from, to, now as i64, generation as i64],
            )
            .map_err(|e| Error::internal(format!("transition update: {e}")))?;
        if changed != 1 {
            return Err(conflicts(format!(
                "runtime is not {from} at the requested generation"
            )));
        }
        append_transition(&tx, runtime_id, from, to, now)?;
        tx.commit()
            .map_err(|e| Error::internal(format!("transition commit: {e}")))?;
        Ok(())
    }
}

pub(super) fn append_transition(
    tx: &rusqlite::Transaction<'_>,
    runtime_id: &str,
    from: &str,
    to: &str,
    now: u64,
) -> Result<()> {
    tx.execute(
        "INSERT INTO obligation_transitions (runtime_id, from_phase, to_phase, at_ms) \
         VALUES (?1, ?2, ?3, ?4)",
        params![runtime_id, from, to, now as i64],
    )
    .map_err(|e| Error::internal(format!("transition append: {e}")))?;
    Ok(())
}

/// Fence every runtime that is not already revoking/revoked, appending one
/// transition per row (the phase it was actually in). Restart/restore retain
/// quarantine and capacity until broker ACK and retirement are confirmed;
/// epoch advancement never frees a UID/name or manufactures retirement.
pub(super) fn fence_every_runtime(
    tx: &rusqlite::Transaction<'_>,
    reason: &str,
    now: u64,
) -> Result<()> {
    let mut fences: Vec<(String, String)> = Vec::new();
    {
        let mut stmt = tx
            .prepare(
                "SELECT runtime_id, phase FROM runtime_obligations \
                 WHERE phase NOT IN ('revoking','revoked')",
            )
            .map_err(|e| Error::internal(format!("fence scan: {e}")))?;
        let rows = stmt
            .query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)))
            .map_err(|e| Error::internal(format!("fence scan: {e}")))?;
        for row in rows {
            fences.push(row.map_err(|e| Error::internal(format!("fence row: {e}")))?);
        }
    }
    for (runtime_id, phase) in fences {
        tx.execute(
            "UPDATE runtime_obligations SET phase = 'revoking', fenced_reason = ?2, \
             updated_at_ms = ?3 WHERE runtime_id = ?1",
            params![runtime_id, reason, now as i64],
        )
        .map_err(|e| Error::internal(format!("fence update: {e}")))?;
        append_transition(tx, &runtime_id, &phase, PHASE_REVOKING, now)?;
    }
    Ok(())
}

fn ledger_error(e: LedgerError) -> Error {
    match e {
        LedgerError::Stale => Error::conflict_coded(
            "owner_watermark_stale",
            "checkpoint is older than the recorded external watermark",
        ),
        LedgerError::Mismatch => Error::conflict_coded(
            "owner_watermark_mismatch",
            "checkpoint does not match the authoritative ledger prefix",
        ),
        LedgerError::EpochRegression => {
            Error::rejected("checkpoint database epoch moved backwards")
        }
        LedgerError::SequenceExhausted => Error::rejected("ledger sequence exhausted"),
        LedgerError::Malformed => Error::rejected("checkpoint is malformed"),
    }
}

fn load_watermark(conn: &Connection) -> Result<LedgerWatermarkV1> {
    let (seq, digest, db): (String, String, i64) = conn
        .query_row(
            "SELECT minimum_sequence, minimum_digest, database_epoch FROM owner_watermark WHERE id = 1",
            [],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )
        .map_err(|e| Error::internal(format!("watermark read: {e}")))?;
    Ok(LedgerWatermarkV1 {
        minimum_sequence: Counter::try_from(seq)
            .map_err(|_| Error::rejected("watermark sequence is malformed"))?,
        minimum_digest: Digest::try_from(digest)
            .map_err(|_| Error::rejected("watermark digest is malformed"))?,
        database_epoch: Revision::new(db as u64)
            .map_err(|_| Error::rejected("watermark database epoch is malformed"))?,
    })
}

fn verify_or_insert_checkpoint_row(
    conn: &Connection,
    sequence: &Counter,
    digest: &Digest,
    database_epoch: &Revision,
    runtime_binding_digest: &Digest,
    at_ms: u64,
) -> Result<()> {
    let sequence_text = sequence.to_string();
    let existing: Option<(String, i64)> = conn
        .query_row(
            "SELECT digest, database_epoch FROM owner_checkpoints WHERE sequence = ?1",
            params![&sequence_text],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .optional()
        .map_err(|e| Error::internal(format!("checkpoint row read: {e}")))?;
    if let Some((existing_digest, existing_epoch)) = existing {
        if existing_digest != digest.as_str() || existing_epoch != database_epoch.get() as i64 {
            return Err(conflicts(
                "owner checkpoint history conflicts for this sequence",
            ));
        }
        return Ok(());
    }
    conn.execute(
        "INSERT INTO owner_checkpoints (sequence, digest, database_epoch, \
         runtime_binding_digest, at_ms) VALUES (?1, ?2, ?3, ?4, ?5)",
        params![
            sequence_text,
            digest.as_str(),
            database_epoch.get() as i64,
            runtime_binding_digest.as_str(),
            at_ms as i64
        ],
    )
    .map_err(|e| Error::internal(format!("checkpoint row insert: {e}")))?;
    Ok(())
}

pub(super) fn persist_watermark(conn: &Connection, watermark: &LedgerWatermarkV1) -> Result<()> {
    conn.execute(
        "INSERT INTO owner_watermark (id, minimum_sequence, minimum_digest, database_epoch) \
         VALUES (1, ?1, ?2, ?3) ON CONFLICT(id) DO UPDATE SET \
         minimum_sequence = excluded.minimum_sequence, \
         minimum_digest = excluded.minimum_digest, \
         database_epoch = excluded.database_epoch",
        params![
            watermark.minimum_sequence.to_string(),
            watermark.minimum_digest.as_str(),
            watermark.database_epoch.get() as i64
        ],
    )
    .map_err(|e| Error::internal(format!("watermark write: {e}")))?;
    Ok(())
}

pub(super) const OBLIGATION_COLUMNS: &str = "runtime_id, operation_id, generation, challenge_json, challenge_digest, \
 profile_digest, owner_epoch, phase, agent_uid, session_binding, server_generation, os_uid, os_gid, \
 container_name, container_id, ops_socket, attest_socket, observation_counter, observed_registry_digest, \
 observed_registry_json, loaded_receipt_id, node_pid, node_starttime, qualified_at_ms, fenced_reason, \
 created_at_ms, updated_at_ms, launch_request_json, launch_request_digest, recipient_pid, \
 recipient_starttime, recipient_generation, recipient_nonce, installer_pid, installer_starttime, \
 installer_generation";

pub(super) fn row_to_obligation(row: &rusqlite::Row<'_>) -> rusqlite::Result<Obligation> {
    Ok(Obligation {
        runtime_id: row.get(0)?,
        operation_id: row.get(1)?,
        generation: row.get::<_, i64>(2)? as u64,
        challenge_json: row.get(3)?,
        challenge_digest: row.get(4)?,
        profile_digest: row.get(5)?,
        owner_epoch: row.get::<_, i64>(6)? as u64,
        phase: row.get(7)?,
        agent_uid: row.get(8)?,
        session_binding: row.get(9)?,
        server_generation: row.get::<_, i64>(10)? as u64,
        os_uid: row.get::<_, i64>(11)? as u32,
        os_gid: row.get::<_, i64>(12)? as u32,
        container_name: row.get(13)?,
        container_id: row.get(14)?,
        ops_socket: row.get(15)?,
        attest_socket: row.get(16)?,
        observation_counter: row.get::<_, i64>(17)? as u64,
        observed_registry_digest: row.get(18)?,
        observed_registry_json: row.get(19)?,
        loaded_receipt_id: row.get(20)?,
        node_pid: row.get::<_, Option<i64>>(21)?.map(|v| v as u32),
        node_starttime: row.get::<_, Option<i64>>(22)?.map(|v| v as u64),
        qualified_at_ms: row.get::<_, Option<i64>>(23)?.map(|v| v as u64),
        fenced_reason: row.get(24)?,
        created_at_ms: row.get::<_, i64>(25)? as u64,
        updated_at_ms: row.get::<_, i64>(26)? as u64,
        launch_request_json: row.get(27)?,
        launch_request_digest: row.get(28)?,
        recipient_pid: row.get::<_, Option<i64>>(29)?.map(|v| v as u32),
        recipient_starttime: row.get::<_, Option<i64>>(30)?.map(|v| v as u64),
        recipient_generation: row.get(31)?,
        recipient_nonce: row.get(32)?,
        installer_pid: row.get::<_, Option<i64>>(33)?.map(|v| v as u32),
        installer_starttime: row.get::<_, Option<i64>>(34)?.map(|v| v as u64),
        installer_generation: row.get(35)?,
    })
}
