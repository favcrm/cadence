use super::super::{Store, StoreConn, WriteTxn};
use crate::error::{Error, Result};
use cadence_core::connection_dispatch::canonical::{
    material_digest_for_domain, material_digest_value,
};
use cadence_core::connection_dispatch::dto::{
    AdmissionRequestV1, DispatchCommitV1, ManifestV1, ModelQuoteV1, OperationPolicyV1,
    OwnerLimitsV1, SendApprovalV1, SettlementV1, UidGrantV1, ValidatedOutcomeV1,
};
use cadence_core::connection_dispatch::ledger::{LedgerHeadV1, LedgerMutationKindV1};
use cadence_core::connection_dispatch::primitives::{Digest, Ident, Revision};
use serde_json::json;
use std::sync::Arc;

use super::checkpoint::{
    boot_preflight_in, checkpoint_chunks, checkpoint_for_head, current_snapshot_in,
    issue_profile_snapshot_in, issue_snapshot_in, ledger_mismatch, load_snapshot_in,
    owner_anchor_in, require_local_record_in, verified_suffix_in, verify_ack_for,
    verify_checkpoint_head_in, BootAuthority, ExternalFloorV1, IssuedSnapshotV1, LoadedSnapshot,
    ProfileSnapshotIssueFactsV1, ProtectedCheckpointContext, ProtectedCheckpointWriter,
    SnapshotIssueFactsV1, CHECKPOINT_MAX_ATTEMPTS,
};
use super::commit::{
    commit_dispatch_in, dispatch_row_in, settle_dispatch_in, AdmissionFactsV1, CommitOutcome,
    DispatchRow,
};
use super::reads::{
    approved_manifest_id_in, authority_in, connection_row_in, grants_in, manifest_row_in,
    policy_row_in, quote_row_in, role_model_policy_in, Authority, ConnectionRow, PolicyRow,
};
use super::schema::{
    append_record_in, int_refusal, ledger_head_in, refused, require_clean_journal_in,
    seal_authority_changes_in, sql_error,
};

// ---------------------------------------------------------------------------
// Management writers (the daemon proves operator/human authority first)
// ---------------------------------------------------------------------------

#[cfg(all(debug_assertions, feature = "test-seam"))]
#[doc(hidden)]
pub fn set_config_in(tx: &WriteTxn<'_>, enabled: bool, limits: &OwnerLimitsV1) -> Result<()> {
    set_config_in_impl(tx, enabled, limits)
}
#[cfg(not(all(debug_assertions, feature = "test-seam")))]
pub(crate) fn set_config_in(
    tx: &WriteTxn<'_>,
    enabled: bool,
    limits: &OwnerLimitsV1,
) -> Result<()> {
    set_config_in_impl(tx, enabled, limits)
}
fn set_config_in_impl(tx: &WriteTxn<'_>, enabled: bool, limits: &OwnerLimitsV1) -> Result<()> {
    let raw = serde_json::to_string(limits).map_err(|_| refused())?;
    tx.execute_raw(
        "UPDATE connection_dispatch_config SET enabled=?1,ever_enabled=(ever_enabled OR ?1),\
         limits_json=?2 WHERE singleton=1",
        rusqlite::params![i64::from(enabled), raw],
    )
    .map_err(sql_error)?;
    Ok(())
}

#[cfg(all(debug_assertions, feature = "test-seam"))]
#[doc(hidden)]
pub fn set_manifest_in(tx: &WriteTxn<'_>, manifest: &ManifestV1) -> Result<()> {
    set_manifest_in_impl(tx, manifest)
}
#[cfg(not(all(debug_assertions, feature = "test-seam")))]
pub(crate) fn set_manifest_in(tx: &WriteTxn<'_>, manifest: &ManifestV1) -> Result<()> {
    set_manifest_in_impl(tx, manifest)
}
fn set_manifest_in_impl(tx: &WriteTxn<'_>, manifest: &ManifestV1) -> Result<()> {
    let raw = serde_json::to_string(manifest).map_err(|_| refused())?;
    let existing: Option<(i64, String)> = tx
        .query_opt(
            "SELECT revision,material_digest FROM connection_manifests WHERE manifest_id=?1",
            [manifest.manifest_id.as_str()],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .map_err(sql_error)?;
    if let Some((revision, digest)) = existing {
        if revision == manifest.revision.get() as i64 && digest == manifest.material_digest.as_str()
        {
            return Ok(());
        }
        return Err(Error::invalid(
            "state_conflict",
            "approved manifest material is immutable",
        ));
    }
    tx.execute_raw(
        "INSERT INTO connection_manifests(
           manifest_id,revision,policy_digest,material_digest,manifest_json,state)
         VALUES(?1,?2,?3,?4,?5,'approved')",
        rusqlite::params![
            manifest.manifest_id.as_str(),
            manifest.revision.get() as i64,
            manifest.policy_digest.as_str(),
            manifest.material_digest.as_str(),
            raw,
        ],
    )
    .map_err(sql_error)?;
    Ok(())
}

#[cfg(all(debug_assertions, feature = "test-seam"))]
#[doc(hidden)]
pub fn set_policy_in(
    tx: &WriteTxn<'_>,
    connection_id: &str,
    credential_revision: u64,
    policy: &OperationPolicyV1,
    policy_digest: &str,
) -> Result<()> {
    set_policy_in_impl(
        tx,
        connection_id,
        credential_revision,
        policy,
        policy_digest,
    )
}
#[cfg(not(all(debug_assertions, feature = "test-seam")))]
pub(crate) fn set_policy_in(
    tx: &WriteTxn<'_>,
    connection_id: &str,
    credential_revision: u64,
    policy: &OperationPolicyV1,
    policy_digest: &str,
) -> Result<()> {
    set_policy_in_impl(
        tx,
        connection_id,
        credential_revision,
        policy,
        policy_digest,
    )
}
fn set_policy_in_impl(
    tx: &WriteTxn<'_>,
    connection_id: &str,
    credential_revision: u64,
    policy: &OperationPolicyV1,
    policy_digest: &str,
) -> Result<()> {
    let raw = serde_json::to_string(policy).map_err(|_| refused())?;
    tx.execute_raw(
        "INSERT INTO connection_operation_policies(
           connection_id,credential_revision,policy_revision,policy_digest,policy_json,state)
         VALUES(?1,?2,?3,?4,?5,?6)
         ON CONFLICT(connection_id) DO UPDATE SET
           credential_revision=excluded.credential_revision,
           policy_revision=excluded.policy_revision,
           policy_digest=excluded.policy_digest,
           policy_json=excluded.policy_json,
           state=excluded.state",
        rusqlite::params![
            connection_id,
            credential_revision as i64,
            policy.policy_revision.get() as i64,
            policy_digest,
            raw,
            if policy.active { "active" } else { "revoked" },
        ],
    )
    .map_err(sql_error)?;
    Ok(())
}

pub(crate) fn put_quote_in(
    tx: &WriteTxn<'_>,
    quote: &ModelQuoteV1,
    principal_key: &str,
    process_activation: &str,
) -> Result<()> {
    let raw = serde_json::to_string(quote).map_err(|_| refused())?;
    let digest = material_digest_value(
        "cadence-connection-model-quote-v1",
        &serde_json::to_value(quote).map_err(|_| refused())?,
    );
    tx.execute_raw(
        "INSERT OR REPLACE INTO connection_model_quotes(
           quote_id,connection_id,credential_revision,authorization_revision,principal_key,
           process_activation,quote_digest,quote_json,observed_ms,expires_ms)
         VALUES(?1,?2,?3,?4,?5,?6,?7,?8,?9,?10)",
        rusqlite::params![
            quote.quote_id.as_str(),
            quote.connection_id.as_str(),
            quote.credential_revision.get() as i64,
            quote.authorization_revision.get() as i64,
            principal_key,
            process_activation,
            digest.as_str(),
            raw,
            quote.metadata_observed_ms.get() as i64,
            quote.metadata_expires_ms.get() as i64,
        ],
    )
    .map_err(sql_error)?;
    Ok(())
}

/// The single canonical private binding between one human-decided effect and
/// one protected SMTP dispatch. Stage stamps it; the final transaction
/// recomputes and requires it. Not an approval and not a permit.
#[allow(clippy::too_many_arguments)] // the binding mirrors the frozen operation schema
pub(crate) fn effect_operation_binding(
    workspace_id: &str,
    principal_digest: &Digest,
    connection_id: &str,
    credential_revision: Revision,
    authorization_revision: Revision,
    policy_revision: Revision,
    source_id: &str,
    source_digest: &Digest,
    body_digest: &Digest,
) -> Digest {
    Digest::try_from(material_digest_for_domain(
        "cadence-protected-effect-binding-v1",
        &json!({
            "v": 1,
            "workspace_id": workspace_id,
            "principal_digest": principal_digest.as_str(),
            "connection_id": connection_id,
            "credential_revision": credential_revision.get(),
            "authorization_revision": authorization_revision.get(),
            "policy_revision": policy_revision.get(),
            "source_id": source_id,
            "source_digest": source_digest.as_str(),
            "body_digest": body_digest.as_str(),
        }),
    ))
    .unwrap_or_else(|_| Digest::try_from(format!("sha256:{}", "0".repeat(64))).expect("canonical"))
}

pub(crate) fn put_approval_in(
    tx: &WriteTxn<'_>,
    approval: &SendApprovalV1,
    principal_key: &str,
    recipient: &str,
    body: &[u8],
) -> Result<()> {
    let raw = serde_json::to_string(approval).map_err(|_| refused())?;
    tx.execute_raw(
        "INSERT INTO connection_send_approvals(
           approval_id,principal_key,connection_id,credential_revision,authorization_revision,
           source_id,source_digest,recipient,body,approval_json,consumed_dispatch_id)
         VALUES(?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,NULL)
         ON CONFLICT(approval_id) DO NOTHING",
        rusqlite::params![
            approval.approval_id.as_str(),
            principal_key,
            approval.connection_id.as_str(),
            approval.credential_revision.get() as i64,
            approval.authorization_revision.get() as i64,
            approval.source_id.as_str(),
            approval.source_digest.as_str(),
            recipient,
            body,
            raw,
        ],
    )
    .map_err(sql_error)?;
    Ok(())
}

/// The frozen recipient and EXACT committed message bytes one approval binds.
/// Read only inside the trusted adapter; never a public projection.
/// The frozen approval payload plus its consumed dispatch, recipient and body.
#[doc(hidden)]
pub type ApprovalMaterialV1 = (SendApprovalV1, Option<String>, String, Vec<u8>);

pub(crate) fn approval_material_in(
    conn: &impl StoreConn,
    approval_id: &str,
) -> Result<Option<ApprovalMaterialV1>> {
    let row: Option<(String, Option<String>, String, Vec<u8>)> = conn
        .query_opt(
            "SELECT approval_json,consumed_dispatch_id,recipient,body \
             FROM connection_send_approvals WHERE approval_id=?1",
            [approval_id],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?)),
        )
        .map_err(sql_error)?;
    let Some((raw, consumed, recipient, body)) = row else {
        return Ok(None);
    };
    let approval = serde_json::from_str::<SendApprovalV1>(&raw).map_err(|_| int_refusal())?;
    Ok(Some((approval, consumed, recipient, body)))
}

// ---------------------------------------------------------------------------
// Store-level entry points
// ---------------------------------------------------------------------------

impl Store {
    /// The authoritative protected state, read from actual rows. The monotone
    /// PROCESS admission fence is always reflected in `fenced`, even when the
    /// durable fence row could not be written.
    #[doc(hidden)]
    pub fn protected_authority(&self) -> Result<Authority> {
        let mut authority = self.read_tx(|conn| authority_in(&*conn))?;
        if self.admission_fenced() {
            authority.fenced = true;
        }
        Ok(authority)
    }

    /// The authoritative commit transaction. This is the ONLY place a
    /// dispatch becomes durable, and it returns data — never a permit. The
    /// process admission fence is re-checked INSIDE the writer transaction so
    /// an unacknowledged earlier authorizing outcome can never be followed by
    /// a new admission.
    #[doc(hidden)]
    pub fn protected_commit(
        &self,
        facts: AdmissionFactsV1,
        request: AdmissionRequestV1,
    ) -> Result<CommitOutcome> {
        self.require_admission_open()?;
        self.write_tx_pending_checkpoint(move |tx| {
            self.require_admission_open()?;
            commit_dispatch_in(tx, &facts, request)
        })
    }

    /// Settle one dispatch in its own short CAS transaction.
    #[doc(hidden)]
    pub fn protected_settle(
        &self,
        commit: DispatchCommitV1,
        outcome: ValidatedOutcomeV1,
    ) -> Result<SettlementV1> {
        self.write_tx(move |tx| settle_dispatch_in(tx, &commit, outcome))
    }

    /// The commit and receipt of an already-committed dispatch belonging to
    /// this requester, for reconciliation and re-authorization by the caller.
    #[doc(hidden)]
    pub fn protected_reconcile(
        &self,
        dispatch_id: &str,
        request_id: &str,
        principal_key: &str,
    ) -> Result<Option<DispatchRow>> {
        self.read_tx(|conn| dispatch_row_in(&*conn, dispatch_id, request_id, principal_key))
    }

    /// Acknowledge the EXACT committed dispatch head through the authenticated
    /// owner transport and prove the external floor covers it. Bounded
    /// suffixes keep the exchange inside the owner's frame no matter how long
    /// the retained ledger is; a concurrent later checkpoint is answered with
    /// a real owner receipt for this older head, never a fabricated ACK.
    #[doc(hidden)]
    pub fn protected_acknowledge_commit(
        &self,
        commit: &DispatchCommitV1,
        owner_epoch: Revision,
        runtime_binding_digest: Digest,
    ) -> Result<()> {
        self.require_admission_open()?;
        let committed = LedgerHeadV1 {
            sequence: commit.ledger_sequence,
            database_epoch: commit.database_epoch,
            digest: commit.ledger_digest.clone(),
        };
        self.checkpoint_committed_head(
            commit.workspace_id.as_str(),
            Some(owner_epoch),
            &runtime_binding_digest,
            &committed,
            Some(commit),
        )
        .map_err(|error| self.unacknowledged_authority(error))
    }

    /// Install the external watermark transport exactly once. Called by the
    /// daemon's pre-boot `prepare_store`, before any authorizing write. It also
    /// durably selects protected authority journaling (`protection_required`),
    /// independently of dispatch enablement, so first-secret/source enrollment
    /// and rotation before the first enable are still journaled.
    ///
    /// The marker write is sealed but deliberately not acknowledged on its own:
    /// the boot authority (owner floor) is decided immediately afterwards, and
    /// the normal guarded-recovery/authorizing checkpoint carries this record.
    /// A store that cannot record the selection refuses installation rather
    /// than running half-gated.
    #[doc(hidden)]
    pub fn install_protected_checkpoint(
        &self,
        writer: Arc<dyn ProtectedCheckpointWriter>,
    ) -> Result<()> {
        self.protected_checkpoint.set(writer).map_err(|_| {
            Error::invalid(
                "state_conflict",
                "the protected checkpoint transport is already installed",
            )
        })?;
        self.write_tx_pending_checkpoint(|tx| {
            tx.execute_raw(
                "UPDATE connection_dispatch_config SET protection_required=1 \
                 WHERE singleton=1 AND protection_required=0",
                [],
            )
            .map_err(sql_error)?;
            Ok(())
        })
    }

    #[doc(hidden)]
    pub fn protected_checkpoint_installed(&self) -> bool {
        self.protected_checkpoint.get().is_some()
    }

    /// Issue one immutable snapshot plus its contained loaded receipt from the
    /// actual approved rows. Server UUIDs and times only. This is execution
    /// material, so a process admission fence refuses it.
    #[doc(hidden)]
    pub fn protected_issue_snapshot(
        &self,
        facts: SnapshotIssueFactsV1,
    ) -> Result<IssuedSnapshotV1> {
        self.require_admission_open()?;
        self.write_tx(move |tx| {
            self.require_admission_open()?;
            issue_snapshot_in(tx, &facts)
        })
    }

    /// Issue one immutable profile snapshot plus its contained loaded receipt
    /// for native-model turns when no active business policy exists yet.
    #[doc(hidden)]
    pub fn protected_issue_profile_snapshot(
        &self,
        facts: ProfileSnapshotIssueFactsV1,
    ) -> Result<IssuedSnapshotV1> {
        self.require_admission_open()?;
        self.write_tx(move |tx| {
            self.require_admission_open()?;
            issue_profile_snapshot_in(tx, &facts)
        })
    }

    /// Load exactly the issued selector pair a caller named.
    #[doc(hidden)]
    pub fn protected_load_snapshot(
        &self,
        snapshot_id: &str,
        receipt_id: &str,
    ) -> Result<Option<LoadedSnapshot>> {
        self.read_tx(|conn| load_snapshot_in(&*conn, snapshot_id, receipt_id))
    }

    /// The newest still-live issued pair for one exact runtime subject. Used
    /// only to reuse current immutable material; it never mints authority.
    #[doc(hidden)]
    pub fn protected_current_snapshot(
        &self,
        agent_uid: &str,
        runtime_generation: u64,
        now_ms: u64,
    ) -> Result<Option<LoadedSnapshot>> {
        self.read_tx(|conn| current_snapshot_in(&*conn, agent_uid, runtime_generation, now_ms))
    }

    /// The newest still-live issued pair for one stable agent, without a
    /// runtime generation. Used only to revalidate held material.
    #[doc(hidden)]
    pub fn protected_current_snapshot_for_agent(
        &self,
        agent_uid: &str,
        now_ms: u64,
    ) -> Result<Option<LoadedSnapshot>> {
        self.read_tx(|conn| {
            let id: Option<(String, String)> = conn
                .query_opt(
                    "SELECT s.snapshot_id,r.loaded_receipt_id \
                     FROM connection_snapshots s \
                     JOIN connection_loaded_receipts r ON r.snapshot_id=s.snapshot_id \
                     WHERE s.agent_uid=?1 AND s.expires_ms>?2 \
                     ORDER BY s.issued_ms DESC,s.rowid DESC,r.rowid DESC LIMIT 1",
                    rusqlite::params![agent_uid, now_ms as i64],
                    |row| Ok((row.get(0)?, row.get(1)?)),
                )
                .map_err(sql_error)?;
            match id {
                Some((snapshot_id, receipt_id)) => {
                    load_snapshot_in(&*conn, &snapshot_id, &receipt_id)
                }
                None => Ok(None),
            }
        })
    }

    /// The single approved manifest bound to an active reviewed policy. An
    /// ambiguous or absent answer is a refusal, never a guess.
    #[doc(hidden)]
    pub fn protected_single_approved_manifest(&self) -> Result<Option<Ident>> {
        self.read_tx(|conn| {
            let digest: Option<String> = conn
                .query_opt(
                    "SELECT policy_digest FROM connection_operation_policies \
                     WHERE state='active' ORDER BY connection_id LIMIT 1",
                    [],
                    |row| row.get(0),
                )
                .map_err(sql_error)?;
            match digest {
                Some(digest) => Ok(Some(approved_manifest_id_in(&*conn, &digest)?)),
                None => Ok(None),
            }
        })
    }

    #[doc(hidden)]
    pub fn protected_has_active_policy(&self) -> Result<bool> {
        self.read_tx(|conn| {
            let active: i64 = conn
                .query_row(
                    "SELECT EXISTS(SELECT 1 FROM connection_operation_policies WHERE state='active')",
                    [],
                    |row| row.get(0),
                )
                .map_err(sql_error)?;
            Ok(active != 0)
        })
    }

    /// The frozen recipient and exact committed bytes of one approval.
    #[doc(hidden)]
    pub fn protected_approval_material(
        &self,
        approval_id: &str,
    ) -> Result<Option<ApprovalMaterialV1>> {
        self.read_tx(|conn| approval_material_in(&*conn, approval_id))
    }

    /// Requests in the sliding quote-read window for one principal and the
    /// whole workspace. Counted from the durable quote rows; no cached
    /// counter can drift.
    #[doc(hidden)]
    pub fn protected_quote_counts(&self, principal_key: &str, now_ms: u64) -> Result<(u64, u64)> {
        self.read_tx(|conn| {
            let lower = now_ms.saturating_sub(60_000) as i64;
            let now = now_ms as i64;
            let principal: i64 = conn
                .query_row(
                    "SELECT COUNT(*) FROM connection_model_quotes \
                     WHERE principal_key=?1 AND observed_ms>?2 AND observed_ms<=?3",
                    rusqlite::params![principal_key, lower, now],
                    |row| row.get(0),
                )
                .map_err(sql_error)?;
            let workspace: i64 = conn
                .query_row(
                    "SELECT COUNT(*) FROM connection_model_quotes \
                     WHERE observed_ms>?1 AND observed_ms<=?2",
                    rusqlite::params![lower, now],
                    |row| row.get(0),
                )
                .map_err(sql_error)?;
            if principal < 0 || workspace < 0 {
                return Err(int_refusal());
            }
            Ok((principal as u64, workspace as u64))
        })
    }

    /// The protected boot decision for an already-open, unrecovered store.
    /// Reads only; never repairs or advances the chain.
    #[doc(hidden)]
    pub fn protected_boot_preflight(&self, floor: &ExternalFloorV1) -> Result<BootAuthority> {
        if self.admission_fenced() {
            // A process admission fence outlives any durable row that failed to
            // persist; execution must never be authorized afterwards.
            return Ok(BootAuthority::MetadataOnly("protected_fenced"));
        }
        if !self.protected_checkpoint_installed() {
            return Ok(BootAuthority::MetadataOnly("checkpoint_uninstalled"));
        }
        self.read_tx(|conn| boot_preflight_in(&*conn, floor, true))
    }

    /// Human management and unrecovered startup still require the complete
    /// authentic history, but do not depend on the enablement they create.
    /// This never grants runtime or provider execution authority, and it stays
    /// available after a process admission fence so an operator can reconcile;
    /// [`Self::protected_authority`] reports that fence truthfully.
    #[doc(hidden)]
    pub fn protected_history_preflight(&self, floor: &ExternalFloorV1) -> Result<BootAuthority> {
        if !self.protected_checkpoint_installed() {
            return Ok(BootAuthority::MetadataOnly("checkpoint_uninstalled"));
        }
        self.read_tx(|conn| boot_preflight_in(&*conn, floor, false))
    }

    /// Append one explicit management journal record — used by key
    /// activation/unlock/lock, which change no authorizing row — and require
    /// its external acknowledgement.
    #[doc(hidden)]
    pub fn protected_record_management(
        &self,
        workspace_id: &str,
        owner_epoch: Revision,
        action_digest: Digest,
    ) -> Result<()> {
        let binding = action_digest.clone();
        self.protected_management_commit(workspace_id, owner_epoch, binding, move |tx| {
            let head = ledger_head_in(tx)?;
            let _ = append_record_in(
                tx,
                &head,
                LedgerMutationKindV1::Authorization,
                vec![action_digest],
            )?;
            Ok(())
        })
    }

    /// Checkpoint the CURRENT head and require the authenticated
    /// acknowledgement. Called after an authorizing management mutation has
    /// committed and released the lock.
    #[doc(hidden)]
    pub fn protected_checkpoint_head(
        &self,
        workspace_id: &str,
        owner_epoch: Revision,
        runtime_binding_digest: Digest,
    ) -> Result<()> {
        self.require_admission_open()?;
        let head = self.read_tx(|conn| ledger_head_in(&*conn))?;
        self.checkpoint_committed_head(
            workspace_id,
            Some(owner_epoch),
            &runtime_binding_digest,
            &head,
            None,
        )
        .map_err(|error| self.unacknowledged_authority(error))
    }

    /// Commit one authorizing management mutation, then checkpoint its actual
    /// immutable head before acknowledging success. A missing/lost
    /// acknowledgement fences further protected admission and answers
    /// `outcome_unknown`; the callback is never re-run.
    #[cfg(all(debug_assertions, feature = "test-seam"))]
    #[doc(hidden)]
    pub fn protected_management_commit<F, R: 'static>(
        &self,
        workspace_id: &str,
        owner_epoch: Revision,
        runtime_binding_digest: Digest,
        mutation: F,
    ) -> Result<R>
    where
        F: FnOnce(&WriteTxn<'_>) -> Result<R>,
    {
        self.protected_management_commit_impl(
            workspace_id,
            owner_epoch,
            runtime_binding_digest,
            mutation,
        )
    }

    #[cfg(not(all(debug_assertions, feature = "test-seam")))]
    pub(crate) fn protected_management_commit<F, R: 'static>(
        &self,
        workspace_id: &str,
        owner_epoch: Revision,
        runtime_binding_digest: Digest,
        mutation: F,
    ) -> Result<R>
    where
        F: FnOnce(&WriteTxn<'_>) -> Result<R>,
    {
        self.protected_management_commit_impl(
            workspace_id,
            owner_epoch,
            runtime_binding_digest,
            mutation,
        )
    }

    fn protected_management_commit_impl<F, R: 'static>(
        &self,
        workspace_id: &str,
        owner_epoch: Revision,
        runtime_binding_digest: Digest,
        mutation: F,
    ) -> Result<R>
    where
        F: FnOnce(&WriteTxn<'_>) -> Result<R>,
    {
        let (head, value) = self.write_tx_pending_checkpoint(move |tx| {
            let value = mutation(tx)?;
            // Seal inside this transaction so the returned head is the one
            // that actually committed (the generic wrapper's second seal is a
            // no-op).
            let _ = seal_authority_changes_in(tx)?;
            Ok((ledger_head_in(tx)?, value))
        })?;
        self.checkpoint_authority_head(workspace_id, owner_epoch, runtime_binding_digest, head)?;
        Ok(value)
    }

    /// Sealed management commit helpers — keep raw `WriteTxn` and SQL helpers
    /// inside `cadence-agent` while preserving the single checkpointed transaction.
    #[doc(hidden)]
    pub fn protected_commit_config(
        &self,
        workspace_id: &str,
        owner_epoch: Revision,
        binding: Digest,
        enabled: bool,
        limits: OwnerLimitsV1,
    ) -> Result<()> {
        self.protected_management_commit(workspace_id, owner_epoch, binding, move |tx| {
            set_config_in(tx, enabled, &limits)
        })
    }

    #[doc(hidden)]
    pub fn protected_commit_manifest(
        &self,
        workspace_id: &str,
        owner_epoch: Revision,
        binding: Digest,
        manifest: ManifestV1,
    ) -> Result<()> {
        self.protected_management_commit(workspace_id, owner_epoch, binding, move |tx| {
            set_manifest_in(tx, &manifest)
        })
    }

    #[doc(hidden)]
    #[allow(clippy::too_many_arguments)]
    pub fn protected_commit_policy(
        &self,
        workspace_id: &str,
        owner_epoch: Revision,
        binding: Digest,
        connection_id: String,
        credential_revision: u64,
        policy: OperationPolicyV1,
        policy_digest: String,
    ) -> Result<()> {
        self.protected_management_commit(workspace_id, owner_epoch, binding, move |tx| {
            set_policy_in(
                tx,
                &connection_id,
                credential_revision,
                &policy,
                &policy_digest,
            )
        })
    }

    #[doc(hidden)]
    pub fn protected_commit_checkpoint(
        &self,
        workspace_id: &str,
        owner_epoch: Revision,
        binding: Digest,
    ) -> Result<()> {
        self.protected_management_commit(workspace_id, owner_epoch, binding, |_tx| Ok(()))
    }

    #[doc(hidden)]
    #[allow(clippy::too_many_arguments)]
    pub fn protected_stage_send_approval(
        &self,
        workspace_id: &str,
        owner_epoch: Revision,
        binding: Digest,
        approval: SendApprovalV1,
        principal_key: String,
        recipient: String,
        body: Vec<u8>,
        source_id: String,
        connection_id: String,
        credential_revision: Revision,
        authorization_revision: Revision,
    ) -> Result<SendApprovalV1> {
        let workspace = workspace_id.to_string();
        self.protected_management_commit(workspace_id, owner_epoch, binding, move |tx| {
            put_approval_in(tx, &approval, &principal_key, &recipient, &body)?;
            let stored =
                approval_material_in(tx, approval.approval_id.as_str())?.ok_or_else(|| {
                    Error::invalid("approval_required", "a current human approval is required")
                })?;
            let operation_binding = effect_operation_binding(
                &workspace,
                &approval.principal_digest,
                &connection_id,
                credential_revision,
                authorization_revision,
                approval.policy_revision,
                &source_id,
                &stored.0.source_digest,
                &stored.0.body_digest,
            );
            super::super::effects::effect_bind_in(tx, &source_id, operation_binding.as_str())?;
            Ok(stored.0)
        })
    }

    /// Ordinary app/grant/settings/background writers use the same external
    /// restore floor as explicit management and dispatch, before returning.
    pub(in crate::store) fn checkpoint_authority_write(&self, head: LedgerHeadV1) -> Result<()> {
        let checkpointed = (|| -> Result<()> {
            let workspace = self.connection_workspace_id()?;
            let binding = Digest::try_from(material_digest_for_domain(
                "cadence-protected-authority-checkpoint-v1",
                &serde_json::json!({"v": 1, "workspace_id": workspace, "head": head}),
            ))
            .map_err(|_| refused())?;
            self.checkpoint_committed_head(&workspace, None, &binding, &head, None)
        })();
        checkpointed.map_err(|error| self.unacknowledged_authority(error))
    }

    fn checkpoint_authority_head(
        &self,
        workspace_id: &str,
        owner_epoch: Revision,
        runtime_binding_digest: Digest,
        head: LedgerHeadV1,
    ) -> Result<()> {
        self.checkpoint_committed_head(
            workspace_id,
            Some(owner_epoch),
            &runtime_binding_digest,
            &head,
            None,
        )
        .map_err(|error| self.unacknowledged_authority(error))
    }

    /// Advance the authenticated external watermark to `committed`, or prove
    /// the owner already acknowledged that exact head. The full retained
    /// history is validated by boot/preflight; here the authenticated anchor
    /// record plus the hash-linked suffix and the exact committed record are
    /// checked, so the per-write cost does not grow with retained history.
    /// Nothing is retried after an uncertain reply, and any failure after the
    /// mutation committed is `outcome_unknown` plus a monotone admission fence.
    ///
    /// A POSITIVELY received owner conflict (stale watermark) may be re-planned
    /// from a fresh read-only context, without re-running the authorizing
    /// callback: the committed history is genuine and the next plan is
    /// suffix/equal/receipt again. A transport failure, malformed ACK or any
    /// other uncertainty never enters that path and is never satisfied by a
    /// later receipt.
    ///
    /// - watermark below the head: authenticated contiguous suffixes, each a
    ///   real checkpoint the owner verifies; only the final one names the
    ///   committed head and its ACK is accepted;
    /// - watermark equal: the equal-head checkpoint with an empty suffix is
    ///   the real owner ACK;
    /// - watermark above (a concurrent later checkpoint won): only the
    ///   owner's own authenticated receipt for this EXACT pending checkpoint
    ///   acknowledges it. Inclusion alone is not an ACK and is refused.
    fn checkpoint_committed_head(
        &self,
        workspace_id: &str,
        expected_owner_epoch: Option<Revision>,
        runtime_binding_digest: &Digest,
        committed: &LedgerHeadV1,
        commit: Option<&DispatchCommitV1>,
    ) -> Result<()> {
        if self.connection_workspace_id()? != workspace_id {
            return Err(ledger_mismatch());
        }
        let writer = self.protected_checkpoint.get().ok_or_else(|| {
            Error::invalid(
                "runtime_unqualified",
                "no protected checkpoint transport is installed",
            )
        })?;
        let mut refused_at: Option<(u64, Digest)> = None;
        for _ in 0..CHECKPOINT_MAX_ATTEMPTS {
            let context = writer.context(workspace_id, committed.database_epoch)?;
            if let Some(expected) = expected_owner_epoch {
                if context.owner_epoch != expected {
                    return Err(Error::invalid(
                        "runtime_unqualified",
                        "the authenticated owner epoch changed under the protected commit",
                    ));
                }
            }
            match self.exchange_committed_head(
                workspace_id,
                &context,
                runtime_binding_digest,
                committed,
                commit,
                writer.as_ref(),
            ) {
                Ok(()) => return Ok(()),
                Err(error) if error.kind() == "conflict" => {
                    // Definite refusal on the owner's watermark: re-plan from
                    // a fresh read-only context. The same authenticated
                    // watermark refusing again cannot be helped by another
                    // read.
                    let key = (
                        context.minimum_sequence.get(),
                        context.minimum_digest.clone(),
                    );
                    if refused_at.as_ref() == Some(&key) {
                        return Err(error);
                    }
                    refused_at = Some(key);
                }
                // Transport loss, malformed reply, busy/refused or any other
                // uncertainty: never retried.
                Err(error) => return Err(error),
            }
        }
        Err(Error::invalid(
            "runtime_unqualified",
            "the owner watermark kept moving; the protected outcome is unacknowledged",
        ))
    }

    /// One plan against one authenticated context: bounded suffix, exact equal
    /// head, or read-only historical receipt.
    fn exchange_committed_head(
        &self,
        workspace_id: &str,
        context: &ProtectedCheckpointContext,
        runtime_binding_digest: &Digest,
        committed: &LedgerHeadV1,
        commit: Option<&DispatchCommitV1>,
        writer: &dyn ProtectedCheckpointWriter,
    ) -> Result<()> {
        let minimum = context.minimum_sequence.get();
        if minimum > committed.sequence.get() {
            // A concurrent later checkpoint advanced the owner past this
            // committed head. Only a real owner receipt for this EXACT pending
            // checkpoint can acknowledge it. A receipt refusal is definitive
            // (no proven row), not a watermark race, so it is reported as
            // non-conflict and never re-planned.
            self.read_tx(|conn| require_local_record_in(&*conn, committed))?;
            let checkpoint = checkpoint_for_head(
                committed,
                workspace_id,
                context.owner_epoch,
                runtime_binding_digest,
            )?;
            let ack = match writer.acknowledged_head(&checkpoint) {
                Ok(ack) => ack,
                Err(error) if error.kind() == "conflict" => {
                    return Err(Error::invalid(
                        "runtime_unqualified",
                        "the owner holds no proven receipt for this committed head",
                    ))
                }
                Err(error) => return Err(error),
            };
            return verify_ack_for(commit, committed, &ack);
        }
        let anchor =
            self.read_tx(|conn| owner_anchor_in(&*conn, context, committed.database_epoch))?;
        if minimum == committed.sequence.get() {
            // Nothing to extend. The owner's equal-head acceptance is a real
            // ACK; a zero head has no mutation to acknowledge.
            if committed.sequence.get() == 0 {
                return Ok(());
            }
            if anchor != committed.digest {
                return Err(ledger_mismatch());
            }
            let checkpoint = checkpoint_for_head(
                committed,
                workspace_id,
                context.owner_epoch,
                runtime_binding_digest,
            )?;
            let ack = writer.checkpoint(&checkpoint, &[])?;
            return verify_ack_for(commit, committed, &ack);
        }
        let records =
            self.read_tx(|conn| verified_suffix_in(&*conn, minimum, committed, &anchor))?;
        let chunks = checkpoint_chunks(
            &records,
            workspace_id,
            context.owner_epoch,
            runtime_binding_digest,
        )?;
        let total = chunks.len();
        for (index, (checkpoint, records)) in chunks.into_iter().enumerate() {
            let ack = writer.checkpoint(&checkpoint, &records)?;
            verify_checkpoint_head_in(&checkpoint.ledger_head, &ack)?;
            if index + 1 == total {
                // The final exchange names the actual committed head; its ACK
                // is the only one commit success binds.
                verify_ack_for(commit, committed, &ack)?;
            }
        }
        Ok(())
    }

    /// The monotone PROCESS admission fence (NWAR-6). Set the instant a
    /// protected authorizing outcome becomes unknown; it is never cleared in
    /// this process, so later eligibility/admission cannot rely on a durable
    /// fence row that failed to persist.
    fn fence_admission(&self) {
        self.admission_fence
            .store(true, std::sync::atomic::Ordering::SeqCst);
    }

    #[doc(hidden)]
    pub fn admission_fenced(&self) -> bool {
        self.admission_fence
            .load(std::sync::atomic::Ordering::SeqCst)
    }

    /// Execution-admission gate. Metadata/status bookkeeping deliberately
    /// stays available after a fence so the operator can reconcile.
    fn require_admission_open(&self) -> Result<()> {
        if self.admission_fenced() {
            Err(Error::invalid(
                "runtime_revoked",
                "protected admission is fenced: the previous authorizing outcome is unacknowledged",
            ))
        } else {
            Ok(())
        }
    }

    pub(in crate::store) fn unacknowledged_authority(&self, error: Error) -> Error {
        // Retain the monotone process admission fence BEFORE the durable
        // attempt: the guarded local fence below may itself fail (BUSY or I/O),
        // and that must never re-permit admission of unacknowledged authority.
        self.fence_admission();
        // The last-resort local fence retains the closure/lease guards and
        // journal, but cannot recurse into the failed checkpoint path.
        let _ = self.with_sealed_tx_fenced(
            || self.write_fence.get().and_then(|f| f.check()),
            |tx| {
                require_clean_journal_in(tx)?;
                tx.execute_raw(
                    "UPDATE connection_dispatch_config SET fenced=1 WHERE singleton=1",
                    [],
                )
                .map_err(sql_error)?;
                let _ = seal_authority_changes_in(tx)?;
                Ok(())
            },
        );
        Error::OutcomeUnknown(format!(
            "the protected authorizing outcome is unknown; its external checkpoint is unacknowledged: {}",
            error.code().unwrap_or("storage_unavailable")
        ))
    }

    #[doc(hidden)]
    pub fn protected_quote(&self, quote_id: &str) -> Result<Option<ModelQuoteV1>> {
        self.read_tx(|conn| quote_row_in(&*conn, quote_id))
    }

    /// The process activation a quote was observed under. A restart mints a
    /// new activation, so a pre-restart quote is never usable.
    #[doc(hidden)]
    pub fn protected_quote_activation(&self, quote_id: &str) -> Result<Option<String>> {
        self.read_tx(|conn| {
            Ok(conn
                .query_opt(
                    "SELECT process_activation FROM connection_model_quotes WHERE quote_id=?1",
                    [quote_id],
                    |row| row.get(0),
                )?
                .flatten())
        })
    }

    #[doc(hidden)]
    pub fn protected_connection_row(&self, connection_id: &str) -> Result<Option<ConnectionRow>> {
        self.read_tx(|conn| connection_row_in(&*conn, connection_id))
    }

    #[doc(hidden)]
    pub fn protected_policy_row(&self, connection_id: &str) -> Result<Option<PolicyRow>> {
        self.read_tx(|conn| policy_row_in(&*conn, connection_id))
    }

    #[doc(hidden)]
    pub fn protected_grants(
        &self,
        agent_uid: &str,
        platform: &str,
        account: &str,
    ) -> Result<Vec<UidGrantV1>> {
        self.read_tx(|conn| grants_in(&*conn, agent_uid, platform, account))
    }

    #[doc(hidden)]
    pub fn protected_role_model_policy(
        &self,
    ) -> Result<Option<cadence_core::connection_dispatch::RoleModelPolicyV1>> {
        self.read_tx(|conn| role_model_policy_in(&*conn))
    }

    #[doc(hidden)]
    pub fn protected_put_quote(
        &self,
        quote: ModelQuoteV1,
        principal_key: String,
        process_activation: String,
    ) -> Result<()> {
        self.write_tx(move |tx| put_quote_in(tx, &quote, &principal_key, &process_activation))
    }

    #[doc(hidden)]
    pub fn protected_manifest(&self, manifest_id: &str) -> Result<Option<ManifestV1>> {
        self.read_tx(|conn| Ok(manifest_row_in(&*conn, manifest_id)?.map(|(row, _)| row)))
    }

    /// The stable agent UID recorded for one alias, if any. An absent/legacy
    /// row answers `None` and never authorizes protected use.
    #[doc(hidden)]
    pub fn agent_uid_for_alias(&self, alias: &str) -> Result<Option<String>> {
        self.read_tx(|conn| {
            Ok(conn
                .query_opt("SELECT uid FROM agents WHERE alias=?1", [alias], |row| {
                    row.get::<_, Option<String>>(0)
                })?
                .flatten())
        })
    }

    /// Re-prove the CURRENT authority before a cached protected result is
    /// returned: enabled/unfenced store, an active reviewed policy and — for
    /// an agent operation — exactly one stamped grant for this stable UID on
    /// this exact Connection account. Reads only; never mints a permit.
    #[doc(hidden)]
    pub fn protected_read_authorized(
        &self,
        principal_key: &str,
        agent_uid: Option<&str>,
        connection_id: &str,
    ) -> Result<()> {
        let _ = principal_key;
        self.read_tx(|conn| {
            let authority = authority_in(&*conn)?;
            if self.admission_fenced() || !authority.enabled || authority.fenced {
                return Err(Error::invalid(
                    "runtime_revoked",
                    "the runtime is fenced or revoked",
                ));
            }
            let connection = connection_row_in(&*conn, connection_id)?
                .ok_or_else(|| Error::invalid("not_found", "the selector is unavailable"))?;
            let policy = policy_row_in(&*conn, connection_id)?.ok_or_else(|| {
                Error::invalid(
                    "operation_not_granted",
                    "the Connection has no reviewed protected policy",
                )
            })?;
            if policy.state != "active" || !policy.policy.active {
                return Err(Error::invalid(
                    "operation_not_granted",
                    "the Connection does not grant this operation",
                ));
            }
            if let Some(uid) = agent_uid {
                let grants = grants_in(&*conn, uid, &connection.platform, &connection.account)?;
                if grants.len() != 1 {
                    return Err(Error::invalid(
                        "operation_not_granted",
                        "the Connection does not grant this operation",
                    ));
                }
            }
            Ok(())
        })
    }
}
