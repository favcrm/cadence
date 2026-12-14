use super::super::{StoreConn, WriteTxn};
use crate::error::{Error, Result};
use cadence_core::connection_dispatch::dto::{
    checkpoint_matches_commit, ConnectionBindingV1, DispatchCommitV1, LoadedReceiptV1,
    OperationPolicyV1, RequesterV1, SnapshotV1, SNAPSHOT_LIFETIME_MS,
};
use cadence_core::connection_dispatch::ledger::{
    genesis_ledger_head_v1, verify_ledger_chain_v1, CheckpointAckV1, CheckpointV1, CustodyDomainV1,
    LedgerHeadV1, LedgerRecordV1,
};
use cadence_core::connection_dispatch::primitives::{
    AgentUid, Counter, Digest, EpochMs, Ident, Revision, UuidV1,
};

use super::commit::{ident, provider_kind_of};
use super::reads::{authority_in, manifest_row_in};
use super::schema::{
    coded, int_refusal, refused, require_clean_journal_in, seal_authority_changes_in, sql_error,
};

// ---------------------------------------------------------------------------
// Checkpoint support
// ---------------------------------------------------------------------------

/// The owner's fixed control frame admits at most 64 prefix records and 32 KiB
/// of JSON. One checkpoint exchange is one BOUNDED suffix, never the whole
/// immutable history, so retained ledger length can never exhaust transport.
/// Local validation still covers the complete chain.
pub(super) const CHECKPOINT_MAX_RECORDS: usize = 64;
/// Conservative share of the 32-KiB frame for the record array itself; the
/// checkpoint envelope and transport fields fit in the remainder.
const CHECKPOINT_MAX_RECORD_BYTES: usize = 24 * 1024;
/// One initial plan plus ONE read-only re-plan after a positively received
/// stale-watermark conflict. Uncertainty never re-plans; the same authenticated
/// watermark refusing twice is terminal.
pub(super) const CHECKPOINT_MAX_ATTEMPTS: usize = 2;

pub(super) fn ledger_mismatch() -> Error {
    Error::invalid("ledger_mismatch", "the protected ledger does not verify")
}

pub(crate) fn ledger_prefix_in(
    conn: &impl StoreConn,
    after: u64,
    through: u64,
) -> Result<Vec<LedgerRecordV1>> {
    if after > through {
        return Err(refused());
    }
    let raw: Vec<String> = conn
        .query_vec(
            "SELECT record_json FROM connection_ledger WHERE sequence>?1 AND sequence<=?2 \
             ORDER BY sequence",
            rusqlite::params![after as i64, through as i64],
            |row| row.get(0),
        )
        .map_err(sql_error)?;
    let mut records = Vec::with_capacity(raw.len());
    for record in raw {
        records.push(serde_json::from_str::<LedgerRecordV1>(&record).map_err(|_| int_refusal())?);
    }
    Ok(records)
}

/// Resolve the authenticated owner watermark to a local anchor and prove it is
/// an exact point on the retained chain. The whole history is validated at
/// boot/preflight; a per-write checkpoint only re-reads this one record plus
/// the hash-linked suffix, so retained history length never makes a normal
/// write O(n). A watermark this store cannot locate is a divergence, never a
/// reason to lower or re-anchor the external floor.
pub(super) fn owner_anchor_in(
    conn: &impl StoreConn,
    context: &ProtectedCheckpointContext,
    database_epoch: Revision,
) -> Result<Digest> {
    let minimum = context.minimum_sequence.get();
    if minimum == 0 {
        // The authenticated zero-sequence watermark is the epoch-bound
        // genesis anchor, not permission to accept an arbitrary chain.
        let genesis = genesis_ledger_head_v1(database_epoch);
        if genesis.digest != context.minimum_digest {
            return Err(ledger_mismatch());
        }
        return Ok(genesis.digest);
    }
    let record = ledger_record_in(conn, minimum)?;
    match record {
        Some(record)
            if record.sequence.get() == minimum && record.digest == context.minimum_digest =>
        {
            Ok(context.minimum_digest.clone())
        }
        _ => Err(ledger_mismatch()),
    }
}

pub(super) fn ledger_record_in(
    conn: &impl StoreConn,
    sequence: u64,
) -> Result<Option<LedgerRecordV1>> {
    let raw: Option<String> = conn
        .query_opt(
            "SELECT record_json FROM connection_ledger WHERE sequence=?1",
            [sequence as i64],
            |row| row.get(0),
        )
        .map_err(sql_error)?;
    match raw {
        Some(raw) => Ok(Some(
            serde_json::from_str::<LedgerRecordV1>(&raw).map_err(|_| int_refusal())?,
        )),
        None => Ok(None),
    }
}

/// The records strictly after the authenticated watermark through exactly
/// `committed`, verified as one contiguous segment anchored at `anchor`.
pub(super) fn verified_suffix_in(
    conn: &impl StoreConn,
    minimum: u64,
    committed: &LedgerHeadV1,
    anchor: &Digest,
) -> Result<Vec<LedgerRecordV1>> {
    let suffix = ledger_prefix_in(conn, minimum, committed.sequence.get())?;
    let first = suffix.first().ok_or_else(ledger_mismatch)?;
    if first.previous_digest != *anchor {
        return Err(ledger_mismatch());
    }
    let head = verify_ledger_chain_v1(&suffix).map_err(|_| ledger_mismatch())?;
    if head.sequence != committed.sequence
        || head.digest != committed.digest
        || head.database_epoch != committed.database_epoch
    {
        return Err(ledger_mismatch());
    }
    Ok(suffix)
}

/// The exact committed record must still exist locally when the owner
/// watermark is already past it (the receipt path).
pub(super) fn require_local_record_in(conn: &impl StoreConn, head: &LedgerHeadV1) -> Result<()> {
    if head.sequence.get() == 0 {
        return Err(ledger_mismatch());
    }
    match ledger_record_in(conn, head.sequence.get())? {
        Some(record)
            if record.sequence == head.sequence
                && record.digest == head.digest
                && record.database_epoch == head.database_epoch =>
        {
            Ok(())
        }
        _ => Err(ledger_mismatch()),
    }
}

/// The checkpoint for one exact head. The equal-watermark exchange carries no
/// records at all, so the checkpoint is built from the head itself.
pub(super) fn checkpoint_for_head(
    head: &LedgerHeadV1,
    workspace_id: &str,
    owner_epoch: Revision,
    runtime_binding_digest: &Digest,
) -> Result<CheckpointV1> {
    let checkpoint = CheckpointV1 {
        v: 1,
        workspace_id: ident(workspace_id)?,
        custody_domain: CustodyDomainV1::Local,
        database_epoch: head.database_epoch,
        owner_epoch: Some(owner_epoch),
        custody_epoch: None,
        ledger_head: head.clone(),
        runtime_binding_digest: runtime_binding_digest.clone(),
    };
    checkpoint.validate().map_err(|_| ledger_mismatch())?;
    Ok(checkpoint)
}

/// One bounded authenticated extension over a contiguous record slice. The
/// checkpoint names the slice's own last record so the owner advances its
/// watermark chunk by chunk; only the FINAL chunk names the actual committed
/// head and its acknowledgement is the one commit success binds.
fn checkpoint_chunk(
    records: &[LedgerRecordV1],
    workspace_id: &str,
    owner_epoch: Revision,
    runtime_binding_digest: &Digest,
) -> Result<CheckpointV1> {
    let last = records.last().ok_or_else(refused)?;
    checkpoint_for_head(
        &LedgerHeadV1 {
            sequence: last.sequence,
            database_epoch: last.database_epoch,
            digest: last.digest.clone(),
        },
        workspace_id,
        owner_epoch,
        runtime_binding_digest,
    )
}

/// An ACK for a dispatch commit must satisfy the unchanged shared
/// `checkpoint_matches_commit` binding; an ACK for a management head must bind
/// that exact head.
pub(super) fn verify_ack_for(
    commit: Option<&DispatchCommitV1>,
    head: &LedgerHeadV1,
    ack: &CheckpointAckV1,
) -> Result<()> {
    match commit {
        Some(commit) => verify_checkpoint_ack_in(commit, ack),
        None => verify_checkpoint_head_in(head, ack),
    }
}

/// Partition the verified suffix into bounded chunks. Every chunk is a real
/// contiguous segment; the last one ends at the committed head. A non-empty
/// suffix always yields at least one chunk.
pub(super) fn checkpoint_chunks(
    records: &[LedgerRecordV1],
    workspace_id: &str,
    owner_epoch: Revision,
    runtime_binding_digest: &Digest,
) -> Result<Vec<(CheckpointV1, Vec<LedgerRecordV1>)>> {
    let mut chunks = Vec::new();
    let mut current: Vec<LedgerRecordV1> = Vec::new();
    let mut bytes = 0usize;
    for record in records {
        let record_bytes = serde_json::to_vec(record).map_err(|_| refused())?.len();
        if record_bytes > CHECKPOINT_MAX_RECORD_BYTES {
            // A single record that cannot fit one authenticated frame could
            // never be acknowledged; refuse instead of truncating history.
            return Err(ledger_mismatch());
        }
        if !current.is_empty()
            && (current.len() >= CHECKPOINT_MAX_RECORDS
                || bytes + record_bytes > CHECKPOINT_MAX_RECORD_BYTES)
        {
            let checkpoint =
                checkpoint_chunk(&current, workspace_id, owner_epoch, runtime_binding_digest)?;
            chunks.push((checkpoint, std::mem::take(&mut current)));
            bytes = 0;
        }
        bytes += record_bytes;
        current.push(record.clone());
    }
    if records.is_empty() {
        return Err(ledger_mismatch());
    }
    let checkpoint = checkpoint_chunk(&current, workspace_id, owner_epoch, runtime_binding_digest)?;
    chunks.push((checkpoint, current));
    Ok(chunks)
}

/// Compare the authenticated external acknowledgement with the committed
/// dispatch row. Only a positive match may promote a prepared permit.
pub(crate) fn verify_checkpoint_ack_in(
    commit: &DispatchCommitV1,
    ack: &CheckpointAckV1,
) -> Result<()> {
    checkpoint_matches_commit(commit, ack).map_err(coded)
}

/// The acknowledgement must bind exactly the head this store checkpointed.
pub(crate) fn verify_checkpoint_head_in(head: &LedgerHeadV1, ack: &CheckpointAckV1) -> Result<()> {
    ack.validate()
        .map_err(|_| Error::invalid("ledger_mismatch", "the acknowledgement is malformed"))?;
    if ack.sequence != head.sequence
        || ack.digest != head.digest
        || ack.database_epoch != head.database_epoch
    {
        return Err(Error::invalid(
            "ledger_mismatch",
            "the external watermark acknowledgement does not match the protected head",
        ));
    }
    Ok(())
}

// ---------------------------------------------------------------------------
// External restore-watermark transport
// ---------------------------------------------------------------------------

/// The authenticated owner context one bounded checkpoint exchange needs. The
/// owner epoch is never the ledger's `database_epoch`; the minimum is the
/// owner's CURRENT external watermark, which the next suffix must follow
/// exactly.
#[derive(Clone, Debug)]
#[doc(hidden)]
pub struct ProtectedCheckpointContext {
    pub owner_epoch: Revision,
    pub minimum_sequence: Counter,
    pub minimum_digest: Digest,
}

/// The daemon-installed external checkpoint transport. `prepare_store`
/// installs it before boot-time authorizing writes; the store uses it only
/// AFTER a writer transaction committed and released the database lock. It
/// carries no credential and cannot construct readiness.
#[doc(hidden)]
pub trait ProtectedCheckpointWriter: Send + Sync {
    /// Live authenticated owner witness: workspace/database lineage, a stable
    /// restore state, the live owner epoch and the current external watermark.
    fn context(
        &self,
        workspace_id: &str,
        database_epoch: Revision,
    ) -> Result<ProtectedCheckpointContext>;

    /// Submit ONE bounded suffix. `records` is either empty (only when the
    /// owner watermark equals this checkpoint's head) or a contiguous segment
    /// of at most [`CHECKPOINT_MAX_RECORDS`] records whose first sequence is
    /// the owner's watermark + 1 and whose last record is exactly
    /// `checkpoint.ledger_head`. The reply must acknowledge that exact head.
    fn checkpoint(
        &self,
        checkpoint: &CheckpointV1,
        records: &[LedgerRecordV1],
    ) -> Result<CheckpointAckV1>;

    /// Read-only authenticated receipt for a checkpoint the owner ALREADY
    /// verified and persisted in a previously accepted suffix. Used only when
    /// a concurrent later checkpoint advanced the watermark past an older
    /// committed head. The checkpoint carries the PENDING commit's expected
    /// owner epoch, workspace, database epoch, local domain, exact target head
    /// and runtime binding; the owner requires its CURRENT epoch to match, so a
    /// reconnect after an owner restart cannot acknowledge a stale pending
    /// epoch. It never lowers the watermark and never inserts a checkpoint.
    fn acknowledged_head(&self, checkpoint: &CheckpointV1) -> Result<CheckpointAckV1>;
}

// ---------------------------------------------------------------------------
// Broker-issued snapshot and loaded receipt
// ---------------------------------------------------------------------------

/// Trusted-adapter facts for one issuance. Everything else — approved
/// manifest, active Connection policies, credential revisions, the durable
/// clock floor and the authorization revision — is read from the actual rows
/// inside the issuing transaction; ids and times are minted here.
#[doc(hidden)]
pub struct SnapshotIssueFactsV1 {
    pub snapshot_id: UuidV1,
    pub loaded_receipt_id: UuidV1,
    pub now_ms: EpochMs,
    pub agent_uid: AgentUid,
    pub session_binding_id: UuidV1,
    pub runtime_generation: Revision,
    pub enrollment_id: UuidV1,
    pub observed_registry_digest: Digest,
    pub manifest_id: Ident,
}

#[derive(Clone, Debug)]
#[doc(hidden)]
pub struct IssuedSnapshotV1 {
    pub snapshot: SnapshotV1,
    pub receipt: LoadedReceiptV1,
}

/// The exact issued rows one final admission re-loads. It is evidence, not a
/// permit: the dispatcher still crosses the full planner and commit.
#[derive(Clone, Debug)]
#[doc(hidden)]
pub struct LoadedSnapshot {
    pub snapshot: SnapshotV1,
    pub receipt: LoadedReceiptV1,
    pub authorization_revision: Revision,
}

#[doc(hidden)]
pub struct ProfileSnapshotIssueFactsV1 {
    pub snapshot_id: UuidV1,
    pub loaded_receipt_id: UuidV1,
    pub now_ms: EpochMs,
    pub agent_uid: AgentUid,
    pub session_binding_id: UuidV1,
    pub runtime_generation: Revision,
    pub enrollment_id: UuidV1,
    pub observed_registry_digest: Digest,
    pub manifest_id: Ident,
    pub manifest_revision: Revision,
    pub manifest_digest: Digest,
    pub policy_digest: Digest,
}

fn persist_issued_snapshot_in(
    tx: &WriteTxn<'_>,
    workspace_id: &str,
    authorization_revision: Revision,
    snapshot: &SnapshotV1,
    receipt: &LoadedReceiptV1,
) -> Result<()> {
    let runtime_generation = snapshot.requester.runtime_generation.get() as i64;
    let issued = snapshot.issued_at_ms.get() as i64;
    let expires = snapshot.expires_at_ms.get() as i64;
    tx.execute_raw(
        "INSERT INTO connection_snapshots(
           snapshot_id,workspace_id,custody_domain,agent_uid,session_binding_id,
           runtime_generation,authorization_revision,manifest_id,manifest_revision,
           manifest_digest,policy_digest,observed_registry_digest,enrollment_id,
           snapshot_json,issued_ms,expires_ms)
         VALUES(?1,?2,'local',?3,?4,?5,?6,?7,?8,?9,?10,?11,?12,?13,?14,?15)",
        rusqlite::params![
            snapshot.snapshot_id.as_str(),
            workspace_id,
            snapshot.requester.agent_uid.as_str(),
            snapshot.requester.session_binding_id.as_str(),
            runtime_generation,
            authorization_revision.get() as i64,
            snapshot.manifest_id.as_str(),
            snapshot.manifest_revision.get() as i64,
            snapshot.manifest_digest.as_str(),
            snapshot.policy_digest.as_str(),
            receipt.observed_registry_digest.as_str(),
            receipt.enrollment_id.as_str(),
            serde_json::to_string(snapshot).map_err(|_| refused())?,
            issued,
            expires,
        ],
    )
    .map_err(sql_error)?;
    tx.execute_raw(
        "INSERT INTO connection_loaded_receipts(
           loaded_receipt_id,snapshot_id,workspace_id,manifest_digest,
           observed_registry_digest,runtime_generation,enrollment_id,receipt_json,
           issued_ms,expires_ms)
         VALUES(?1,?2,?3,?4,?5,?6,?7,?8,?9,?10)",
        rusqlite::params![
            receipt.loaded_receipt_id.as_str(),
            receipt.snapshot_id.as_str(),
            workspace_id,
            receipt.manifest_digest.as_str(),
            receipt.observed_registry_digest.as_str(),
            runtime_generation,
            receipt.enrollment_id.as_str(),
            serde_json::to_string(receipt).map_err(|_| refused())?,
            issued,
            expires,
        ],
    )
    .map_err(sql_error)?;
    tx.execute_raw(
        "UPDATE connection_metadata SET admission_clock_ms=?1 \
         WHERE singleton=1 AND admission_clock_ms<?1",
        rusqlite::params![issued],
    )
    .map_err(sql_error)?;
    Ok(())
}

/// Issue an empty-capability profile snapshot for native-model turns when the
/// workspace has no active business Connection policies yet.
pub(crate) fn issue_profile_snapshot_in(
    tx: &WriteTxn<'_>,
    facts: &ProfileSnapshotIssueFactsV1,
) -> Result<IssuedSnapshotV1> {
    require_clean_journal_in(tx)?;
    let _ = seal_authority_changes_in(tx)?;
    let authority = authority_in(tx)?;
    if !authority.enabled || !authority.ever_enabled || authority.fenced {
        return Err(Error::invalid(
            "runtime_unqualified",
            "protected Connections are not enabled on this store",
        ));
    }
    if facts.now_ms.get() < authority.clock_floor_ms.get() {
        return Err(Error::invalid(
            "clock_regression",
            "the durable admission clock floor is ahead of the request",
        ));
    }
    let has_active_policy: i64 = tx.query_row(
        "SELECT EXISTS(SELECT 1 FROM connection_operation_policies WHERE state='active')",
        [],
        |row| row.get(0),
    )?;
    if has_active_policy != 0 {
        return Err(Error::invalid(
            "capability_unavailable",
            "the capability is not available",
        ));
    }
    let issued = std::cmp::max(facts.now_ms.get(), authority.clock_floor_ms.get());
    let expires = issued
        .checked_add(SNAPSHOT_LIFETIME_MS)
        .ok_or_else(|| Error::invalid("clock_regression", "the clock is unusable"))?;
    let snapshot = SnapshotV1 {
        v: 1,
        snapshot_id: facts.snapshot_id.clone(),
        requester: RequesterV1 {
            agent_uid: facts.agent_uid.clone(),
            session_binding_id: facts.session_binding_id.clone(),
            runtime_generation: facts.runtime_generation,
        },
        manifest_id: facts.manifest_id.clone(),
        manifest_revision: facts.manifest_revision,
        manifest_digest: facts.manifest_digest.clone(),
        policy_digest: facts.policy_digest.clone(),
        connection_bindings: Vec::new(),
        capabilities: Vec::new(),
        issued_at_ms: EpochMs::new(issued).map_err(|_| int_refusal())?,
        expires_at_ms: EpochMs::new(expires).map_err(|_| int_refusal())?,
    };
    cadence_core::connection_dispatch::dto::validate_snapshot_v1(&snapshot).map_err(coded)?;
    let receipt = LoadedReceiptV1 {
        v: 1,
        loaded_receipt_id: facts.loaded_receipt_id.clone(),
        snapshot_id: snapshot.snapshot_id.clone(),
        manifest_digest: snapshot.manifest_digest.clone(),
        observed_registry_digest: facts.observed_registry_digest.clone(),
        runtime_generation: facts.runtime_generation,
        enrollment_id: facts.enrollment_id.clone(),
        issued_at_ms: snapshot.issued_at_ms,
        expires_at_ms: snapshot.expires_at_ms,
    };
    cadence_core::connection_dispatch::dto::validate_loaded_receipt_v1(&receipt, &snapshot)
        .map_err(coded)?;
    persist_issued_snapshot_in(
        tx,
        &authority.workspace_id,
        authority.authorization_revision,
        &snapshot,
        &receipt,
    )?;
    Ok(IssuedSnapshotV1 { snapshot, receipt })
}

pub(crate) fn issue_snapshot_in(
    tx: &WriteTxn<'_>,
    facts: &SnapshotIssueFactsV1,
) -> Result<IssuedSnapshotV1> {
    require_clean_journal_in(tx)?;
    let _ = seal_authority_changes_in(tx)?;
    let authority = authority_in(tx)?;
    if !authority.enabled || !authority.ever_enabled || authority.fenced {
        return Err(Error::invalid(
            "runtime_unqualified",
            "protected Connections are not enabled on this store",
        ));
    }
    if facts.now_ms.get() < authority.clock_floor_ms.get() {
        return Err(Error::invalid(
            "clock_regression",
            "the durable admission clock floor is ahead of the request",
        ));
    }
    let (manifest, manifest_state) =
        manifest_row_in(tx, facts.manifest_id.as_str())?.ok_or_else(|| {
            Error::invalid("capability_unavailable", "the capability is not available")
        })?;
    if manifest_state != "approved"
        || manifest.manifest_id != facts.manifest_id
        || manifest.policy_digest.as_str().is_empty()
    {
        return Err(Error::invalid(
            "capability_unavailable",
            "the capability is not available",
        ));
    }
    cadence_core::connection_dispatch::dto::validate_manifest_v1(&manifest).map_err(coded)?;
    let policy_digest = manifest.policy_digest.clone();
    let rows: Vec<(String, String, i64, String)> = tx
        .query_vec(
            "SELECT p.connection_id,c.platform,c.credential_revision,p.policy_json \
             FROM connection_operation_policies p \
             JOIN platform_credentials c ON c.connection_id=p.connection_id \
             WHERE p.state='active' AND p.policy_digest=?1 ORDER BY p.connection_id",
            [policy_digest.as_str()],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?)),
        )
        .map_err(sql_error)?;
    let mut connection_bindings = Vec::with_capacity(rows.len());
    let mut capability_connections = std::collections::BTreeSet::new();
    for (connection_id, platform, credential_revision, policy_json) in rows {
        if credential_revision <= 0 {
            return Err(int_refusal());
        }
        let provider_kind = provider_kind_of(&platform)?;
        let policy =
            serde_json::from_str::<OperationPolicyV1>(&policy_json).map_err(|_| int_refusal())?;
        if !policy.active || policy.allowed_operations.is_empty() {
            continue;
        }
        capability_connections.insert(connection_id.clone());
        connection_bindings.push(ConnectionBindingV1 {
            connection_id: ident(&connection_id)?,
            provider_kind,
            credential_revision: Revision::new(credential_revision as u64)
                .map_err(|_| int_refusal())?,
            authorization_revision: authority.authorization_revision,
            allowed_operations: policy.allowed_operations,
        });
    }
    let mut capabilities = Vec::with_capacity(manifest.capabilities.len());
    for capability in &manifest.capabilities {
        if capability_connections.contains(capability.connection_scope.as_str()) {
            capabilities.push(capability.clone());
        }
    }
    if connection_bindings.is_empty() || capabilities.is_empty() {
        return Err(Error::invalid(
            "capability_unavailable",
            "the capability is not available",
        ));
    }
    let issued = std::cmp::max(facts.now_ms.get(), authority.clock_floor_ms.get());
    let expires = issued
        .checked_add(SNAPSHOT_LIFETIME_MS)
        .ok_or_else(|| Error::invalid("clock_regression", "the clock is unusable"))?;
    let snapshot = SnapshotV1 {
        v: 1,
        snapshot_id: facts.snapshot_id.clone(),
        requester: RequesterV1 {
            agent_uid: facts.agent_uid.clone(),
            session_binding_id: facts.session_binding_id.clone(),
            runtime_generation: facts.runtime_generation,
        },
        manifest_id: manifest.manifest_id.clone(),
        manifest_revision: manifest.revision,
        manifest_digest: manifest.material_digest.clone(),
        policy_digest: policy_digest.clone(),
        connection_bindings,
        capabilities,
        issued_at_ms: EpochMs::new(issued).map_err(|_| int_refusal())?,
        expires_at_ms: EpochMs::new(expires).map_err(|_| int_refusal())?,
    };
    cadence_core::connection_dispatch::dto::validate_snapshot_v1(&snapshot).map_err(coded)?;
    let receipt = LoadedReceiptV1 {
        v: 1,
        loaded_receipt_id: facts.loaded_receipt_id.clone(),
        snapshot_id: snapshot.snapshot_id.clone(),
        manifest_digest: snapshot.manifest_digest.clone(),
        observed_registry_digest: facts.observed_registry_digest.clone(),
        runtime_generation: facts.runtime_generation,
        enrollment_id: facts.enrollment_id.clone(),
        issued_at_ms: snapshot.issued_at_ms,
        expires_at_ms: snapshot.expires_at_ms,
    };
    cadence_core::connection_dispatch::dto::validate_loaded_receipt_v1(&receipt, &snapshot)
        .map_err(coded)?;
    persist_issued_snapshot_in(
        tx,
        &authority.workspace_id,
        authority.authorization_revision,
        &snapshot,
        &receipt,
    )?;
    Ok(IssuedSnapshotV1 { snapshot, receipt })
}

/// Re-load exactly the selector pair a caller named. It answers the issued
/// rows only; the final transaction still re-reads every authorizing row.
pub(crate) fn load_snapshot_in(
    conn: &impl StoreConn,
    snapshot_id: &str,
    receipt_id: &str,
) -> Result<Option<LoadedSnapshot>> {
    let row: Option<(String, i64)> = conn
        .query_opt(
            "SELECT snapshot_json,authorization_revision FROM connection_snapshots \
             WHERE snapshot_id=?1",
            [snapshot_id],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .map_err(sql_error)?;
    let Some((snapshot_json, authorization_revision)) = row else {
        return Ok(None);
    };
    let receipt_json: Option<String> = conn
        .query_opt(
            "SELECT receipt_json FROM connection_loaded_receipts \
             WHERE loaded_receipt_id=?1 AND snapshot_id=?2",
            rusqlite::params![receipt_id, snapshot_id],
            |row| row.get(0),
        )
        .map_err(sql_error)?;
    let Some(receipt_json) = receipt_json else {
        return Ok(None);
    };
    let snapshot = serde_json::from_str::<SnapshotV1>(&snapshot_json).map_err(|_| int_refusal())?;
    let receipt =
        serde_json::from_str::<LoadedReceiptV1>(&receipt_json).map_err(|_| int_refusal())?;
    if snapshot.snapshot_id.as_str() != snapshot_id
        || receipt.loaded_receipt_id.as_str() != receipt_id
        || receipt.snapshot_id != snapshot.snapshot_id
        || authorization_revision <= 0
    {
        return Err(int_refusal());
    }
    cadence_core::connection_dispatch::dto::validate_snapshot_v1(&snapshot).map_err(coded)?;
    cadence_core::connection_dispatch::dto::validate_loaded_receipt_v1(&receipt, &snapshot)
        .map_err(coded)?;
    Ok(Some(LoadedSnapshot {
        snapshot,
        receipt,
        authorization_revision: Revision::new(authorization_revision as u64)
            .map_err(|_| int_refusal())?,
    }))
}

/// The newest still-live issued pair in the caller's transaction.
pub(crate) fn current_snapshot_in(
    conn: &impl StoreConn,
    agent_uid: &str,
    runtime_generation: u64,
    now_ms: u64,
) -> Result<Option<LoadedSnapshot>> {
    let id: Option<(String, String)> = conn
        .query_opt(
            "SELECT s.snapshot_id,r.loaded_receipt_id \
             FROM connection_snapshots s \
             JOIN connection_loaded_receipts r ON r.snapshot_id=s.snapshot_id \
             WHERE s.agent_uid=?1 AND s.runtime_generation=?2 AND s.expires_ms>?3 \
             ORDER BY s.issued_ms DESC,s.rowid DESC,r.rowid DESC LIMIT 1",
            rusqlite::params![agent_uid, runtime_generation as i64, now_ms as i64],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .map_err(sql_error)?;
    match id {
        Some((snapshot_id, receipt_id)) => load_snapshot_in(conn, &snapshot_id, &receipt_id),
        None => Ok(None),
    }
}

/// The external restore watermark a protected boot must satisfy. Supplied by
/// the measured owner/control authority; never by a local file or flag.
#[derive(Clone, Debug)]
#[doc(hidden)]
pub struct ExternalFloorV1 {
    pub workspace_id: String,
    pub min_sequence: u64,
    pub min_digest: Digest,
}

/// What a protected boot may do with this store. `MetadataOnly` keeps the
/// database readable while withholding protected execution; it is never a
/// fallback to legacy protected custody.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[doc(hidden)]
pub enum BootAuthority {
    Ready,
    MetadataOnly(&'static str),
}

/// Compare the ACTUAL local full ledger chain with the external minimum.
/// Reads only: it never repairs, resets, imports or advances anything.
pub(super) fn boot_preflight_in(
    conn: &impl StoreConn,
    floor: &ExternalFloorV1,
    require_enabled: bool,
) -> Result<BootAuthority> {
    let authority = match authority_in(conn) {
        Ok(authority) => authority,
        Err(_) => return Ok(BootAuthority::MetadataOnly("ledger_mismatch")),
    };
    if authority.fenced {
        return Ok(BootAuthority::MetadataOnly("protected_fenced"));
    }
    if authority.workspace_id != floor.workspace_id {
        return Ok(BootAuthority::MetadataOnly("restore_floor_mismatch"));
    }
    let head = authority.ledger_head;
    if head.sequence.get() < floor.min_sequence {
        return Ok(BootAuthority::MetadataOnly("restore_floor_missing"));
    }
    let prefix = ledger_prefix_in(conn, 0, head.sequence.get())?;
    let verified = if let Some(first) = prefix.first() {
        let genesis = genesis_ledger_head_v1(first.database_epoch);
        if first.sequence.get() != 1 || first.previous_digest != genesis.digest {
            return Ok(BootAuthority::MetadataOnly("ledger_mismatch"));
        }
        match verify_ledger_chain_v1(&prefix) {
            Ok(verified) => verified,
            Err(_) => return Ok(BootAuthority::MetadataOnly("ledger_mismatch")),
        }
    } else {
        genesis_ledger_head_v1(authority.database_epoch)
    };
    if verified.sequence != head.sequence
        || verified.digest != head.digest
        || verified.database_epoch != authority.database_epoch
    {
        return Ok(BootAuthority::MetadataOnly("ledger_mismatch"));
    }
    let included = if floor.min_sequence == 0 {
        // The authenticated zero-sequence watermark is the epoch-bound
        // genesis anchor, not permission to accept an arbitrary chain.
        let anchor = prefix
            .first()
            .map(|record| &record.previous_digest)
            .unwrap_or(&head.digest);
        anchor == &floor.min_digest
    } else {
        prefix
            .iter()
            .find(|record| record.sequence.get() == floor.min_sequence)
            .is_some_and(|record| record.digest == floor.min_digest)
    };
    if !included {
        return Ok(BootAuthority::MetadataOnly("restore_floor_mismatch"));
    }
    if require_enabled && (!authority.enabled || !authority.ever_enabled) {
        return Ok(BootAuthority::MetadataOnly("protected_disabled"));
    }
    Ok(BootAuthority::Ready)
}
