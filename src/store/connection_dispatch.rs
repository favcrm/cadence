//! Protected Connection authority and the metadata-only restore journal.
//!
//! This module is the native half of the r5 contract's *authority* layer:
//!
//! - `connection_dispatch_config`, the reviewed per-Connection operation
//!   policy, the approved manifest, the one-use human approval and the
//!   hashed model quote are the durable inputs;
//! - the shared, pure [`cadence_core::connection_dispatch`] planner decides
//!   admission from those ACTUAL rows — never from a caller assertion;
//! - one `WriteTxn` appends the reservation to the protected ledger, binds
//!   the immutable [`DispatchCommitV1`] to that real head, CAS-consumes the
//!   approval, and inserts the dispatch row; and
//! - a settlement is a separate short CAS transaction.
//!
//! Two independent guarantees live here:
//!
//! 1. **No durable row is an execution permit.** The store hands back data
//!    ([`DispatchCommitV1`] and receipts) and never a handle that a restart
//!    could recover into provider access. Only the daemon's private,
//!    in-memory, consuming permit — minted after a positively NEW commit plus
//!    an authenticated external watermark acknowledgement — can reach a
//!    provider.
//! 2. **Authorization changes are journalled.** SQL triggers queue the
//!    primary key of every row whose *authorizing* columns changed. The
//!    normal writer tail seals that queue into one aggregate protected
//!    ledger record in the same transaction, and bumps
//!    `connection_metadata.authorization_revision`, so a stale admission
//!    cannot survive a credential/grant/policy/binding change.
//!
//! Provider I/O never runs here, and no journal helper takes a lock the
//! caller did not already own.

mod checkpoint;
mod commit;
mod reads;
mod schema;
mod store_api;

pub use checkpoint::{
    BootAuthority, ExternalFloorV1, IssuedSnapshotV1, LoadedSnapshot, ProfileSnapshotIssueFactsV1,
    ProtectedCheckpointContext, ProtectedCheckpointWriter, SnapshotIssueFactsV1,
};
pub use commit::{AdmissionFactsV1, CommitOutcome, DispatchRow};
pub use reads::{Authority, ConnectionRow, PolicyRow};
pub use schema::now_ms;
pub use store_api::ApprovalMaterialV1;

#[cfg(all(debug_assertions, feature = "test-seam"))]
pub use reads::authority_in;
#[cfg(not(all(debug_assertions, feature = "test-seam")))]
pub(crate) use reads::authority_in;
#[cfg(all(debug_assertions, feature = "test-seam"))]
pub use store_api::{set_config_in, set_manifest_in, set_policy_in};

pub(super) use reads::protection_required_in;
pub(super) use schema::{
    ledger_head_in, migrate_v60, require_clean_journal_in, seal_authority_changes_in,
};

pub(crate) use checkpoint::current_snapshot_in;
#[cfg(test)]
pub(crate) use reads::require_model_provider_in;
pub(crate) use reads::{require_native_model_provider_in, role_model_policy_in};

#[cfg(test)]
use super::Store;
#[cfg(test)]
use cadence_core::connection_dispatch::ledger::LedgerRecordV1;
#[cfg(test)]
use cadence_core::connection_dispatch::primitives::{
    AgentUid, Digest, EpochMs, Ident, Revision, UuidV1,
};
#[cfg(test)]
use checkpoint::{checkpoint_chunks, ledger_record_in, CHECKPOINT_MAX_RECORDS};
#[cfg(test)]
use schema::append_record_in;

#[cfg(test)]
#[path = "checkpoint_chunks_acceptance_20261027.rs"]
mod checkpoint_chunks_acceptance_20261027;

#[cfg(test)]
#[path = "checkpoint_ordering_acceptance_20261027.rs"]
mod checkpoint_ordering_acceptance_20261027;

#[cfg(test)]
#[path = "protected_side_store_acceptance_20261027.rs"]
mod protected_side_store_acceptance_20261027;

#[cfg(test)]
mod cad2576_profile_snapshot_tests {
    use super::*;

    fn profile_facts() -> ProfileSnapshotIssueFactsV1 {
        let sha =
            |c: char| Digest::try_from(format!("sha256:{}", c.to_string().repeat(64))).unwrap();
        ProfileSnapshotIssueFactsV1 {
            snapshot_id: UuidV1::try_from(uuid::Uuid::new_v4().to_string()).unwrap(),
            loaded_receipt_id: UuidV1::try_from(uuid::Uuid::new_v4().to_string()).unwrap(),
            now_ms: EpochMs::new(now_ms().unwrap() as u64).unwrap(),
            agent_uid: AgentUid::try_from(format!("agt-{}", "a".repeat(32))).unwrap(),
            session_binding_id: UuidV1::try_from(uuid::Uuid::new_v4().to_string()).unwrap(),
            runtime_generation: Revision::new(1).unwrap(),
            enrollment_id: UuidV1::try_from(uuid::Uuid::new_v4().to_string()).unwrap(),
            observed_registry_digest: sha('1'),
            manifest_id: Ident::try_from("protected-local-1".to_string()).unwrap(),
            manifest_revision: Revision::new(1).unwrap(),
            manifest_digest: sha('2'),
            policy_digest: sha('3'),
        }
    }

    #[test]
    fn profile_snapshot_issues_without_policies_and_refuses_when_disabled_or_policy_active() {
        let dir = tempfile::tempdir().expect("tempdir");
        let store = Store::open(&dir.path().join("cadence.sqlite3")).expect("open store");

        // Disabled store refuses.
        let disabled = store
            .protected_issue_profile_snapshot(profile_facts())
            .expect_err("disabled store must refuse profile snapshot");
        assert_eq!(disabled.code(), Some("runtime_unqualified"));

        // Enable protected Connections with zero business policies/credentials.
        store
            .write_tx(|tx| {
                tx.execute(
                    "UPDATE connection_dispatch_config SET enabled=1,ever_enabled=1,fenced=0 WHERE singleton=1",
                    [],
                )?;
                Ok(())
            })
            .expect("enable dispatch config");
        assert!(!store.protected_has_active_policy().unwrap());

        let facts = profile_facts();
        let agent_uid = facts.agent_uid.as_str().to_string();
        let issued = store
            .protected_issue_profile_snapshot(facts)
            .expect("empty-policy store must issue profile snapshot");
        assert!(issued.snapshot.connection_bindings.is_empty());
        assert!(issued.snapshot.capabilities.is_empty());
        assert_eq!(issued.snapshot.manifest_id.as_str(), "protected-local-1");

        let loaded = store
            .protected_current_snapshot(&agent_uid, 1, issued.snapshot.issued_at_ms.get() + 1)
            .expect("read current snapshot")
            .expect("snapshot must be stored");
        assert_eq!(loaded.snapshot.snapshot_id, issued.snapshot.snapshot_id);
        assert_eq!(
            loaded.receipt.loaded_receipt_id,
            issued.receipt.loaded_receipt_id
        );

        // Once an active business policy exists, profile snapshot issuance refuses fail-closed.
        let policy_digest = format!("sha256:{}", "9".repeat(64));
        store
            .write_tx(|tx| {
                tx.execute(
                    "INSERT INTO connection_operation_policies(\
                     connection_id,credential_revision,policy_revision,policy_digest,policy_json,state) \
                     VALUES('conn-fixture',1,1,?1,'{}','active')",
                    [&policy_digest],
                )?;
                Ok(())
            })
            .expect("insert active policy row");
        assert!(store.protected_has_active_policy().unwrap());
        let blocked = store
            .protected_issue_profile_snapshot(profile_facts())
            .expect_err("active business policy must refuse profile snapshot fallback");
        assert_eq!(blocked.code(), Some("capability_unavailable"));
    }
}
