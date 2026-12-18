use std::sync::atomic::{AtomicU8, Ordering};

use rusqlite::{Connection, Transaction, TransactionBehavior};

use super::{owner, require_legacy_writer_tx};
use crate::error::{Error, Result};

/// Raw SQLite callers must distinguish a lease refusal from a closure
/// refusal or a callback rejection. Only this module can construct the
/// marker, at the actual lease check; classifiers may inspect its type.
#[derive(Debug)]
pub(in crate::store) struct LeaseFenceRefusal(Error);

impl std::fmt::Display for LeaseFenceRefusal {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        self.0.fmt(f)
    }
}

impl std::error::Error for LeaseFenceRefusal {}

pub(in crate::store) fn raw_lease_refusal(reason: String) -> rusqlite::Error {
    rusqlite::Error::ToSqlConversionFailure(Box::new(LeaseFenceRefusal(Error::rejected(format!(
        "store write refused — the daemon's hosted lease is lost: {reason}"
    )))))
}

/// Highest reviewed schema the guard understands. A newer/unknown
/// protected schema is `Unknown`, never default-open. v35 and v36 add only the
/// standalone `app_tool_claims`/`app_tool_results` tables and one retrofitted `app_run_failures` — they touch no
/// sealed/witnessed surface, so the guard's assumptions are unchanged.
/// v37 (CAD-1168) adds only the `chat_files` table, likewise. v38/v39
/// (CAD-818 threads) add participant identity, topics, subscriptions and the
/// shared transcript, touching no sealed surface. v40 (CAD-1393) adds only the
/// `business_template_*` tables and their triggers. v41-v43 (CAD-1380/AOS-216)
/// add member-assistant tables and provenance; v44 (CAD-1412) adds human room
/// tables; v45 (CAD-1365) adds only the metadata-only app_media_* tables.
/// v46 (CAD-1337) adds nullable upload ownership/location metadata,
/// the account registry and upload indexes. v47 (CAD-1423) adds notification
/// preferences, push devices and private intents. v48 (CAD-1420) adds only
/// the three `assistants` bootstrap lifecycle columns on the binding row.
/// v49 (CAD-914) adds wiki transfer job tables. v50 (CAD-1482) adds image
/// lineage. v51 (CAD-792) adds `app_run_artifact_fetches`, the worker
/// dependency-fetch receipt. v52 (CAD-1548) adds `settings_authority`.
/// v53 (CAD-804) adds `agents.gc_keep`; v54 (CAD-1239) adds the archive
/// marker and triggers; v55 (CAD-1353) adds `messages.stall_secs`; v56
/// (CAD-1726) adds the `artifacts` table; v57 (CAD-1853) adds the
/// cloud-agent connection, source, session and operation tables. v58 adds
/// `app_update_preferences`, the operator's per-install automatic-update
/// choice. v59 (CAD-1887) adds the operator disposition and selected-ticket
/// tables; v60 (CAD-1085) adds the connection-dispatch ledger tables; v61
/// (CAD-1962) adds the imported-media custody tables; v62 (CAD-2042) adds the
/// retained-source scope columns and page index plus a migration-progress
/// table; v63 (CAD-1857) adds `agent_endpoints`. v64 (CAD-2215) adds the
/// `assist_request_queue` table and an index on `assist_requests(job)`; v65
/// adds `app_member_grants`; v66 adds the nullable
/// `connection_metadata.cursor_keyring_fingerprint`; v67 adds and backfills
/// `app_member_grants.authorization_epoch`; v68 (CAD-2317) adds `routines`,
/// `routine_runs`, `connection_policies`, `staged_routine_proposals`, and
/// `credential_request_resolutions` (and their indexes). None changes a latch
/// or witness table or adds a trigger, so the bound extends to 68 (CAD-2310,
/// CAD-2317). v69 (CAD-2378) adds only `workspace_settings`, likewise; v70
/// (CAD-2019 / CAD-2316 / CAD-2022) adds only
/// `business_template_versions.source_format` and
/// `business_documents.has_unresolved_pricing`, likewise (bound extends to 70).
/// v71 (CAD-2711) adds only `human_room_state`, `human_room_post_requests`,
/// `human_room_post_meta`, and `human_room_events`, likewise (bound extends to 71).
/// v72 (CAD-2944) adds only `project_budget_lines`, `project_variations`,
/// `project_quotations`, `project_invoices_bills`, `project_vendors`, and
/// `project_share_links` (no latch/witness tables or triggers; bound extends to 72).
///
/// It stays a reviewed literal rather than `rollout::SCHEMA_VERSION`, so a
/// migration that does touch a latch or witness table is never accepted
/// unread; the assertion below fails the build when the two part.
pub(crate) const PROTECTED_SCHEMA_MAX: i64 = 72;
const _: () = assert!(
    PROTECTED_SCHEMA_MAX == crate::rollout::SCHEMA_VERSION,
    "review the new migrations for latch/witness tables, then raise PROTECTED_SCHEMA_MAX"
);

/// Arm level + transaction-control phase, shared between the `Store` and
/// the connection's authorizer. Atomic because the authorizer callback must
/// be `Send`; the conn mutex already serializes every transition, so the
/// atomics are only for `Send`-safety, never a second writer.
#[derive(Default)]
pub(in crate::store) struct GuardState {
    /// 0 = Disarmed (default; all writes denied), 1 = Business, 2 = Owner.
    pub(in crate::store) arm: AtomicU8,
    /// 0 = Callback (deny tx-boundary), 1 = TxControl (guard's own
    /// BEGIN/COMMIT/ROLLBACK/SAVEPOINT window).
    pub(in crate::store) phase: AtomicU8,
    pub(in crate::store) owner: std::sync::Mutex<Option<owner::CurrentDatabase>>,
}
impl GuardState {
    pub(in crate::store) const DISARMED: u8 = 0;
    pub(in crate::store) const BUSINESS: u8 = 1;
    pub(in crate::store) const OWNER: u8 = 2;
    pub(in crate::store) const CALLBACK: u8 = 0;
    pub(in crate::store) const TX_CONTROL: u8 = 1;
}

/// The finite owner-maintenance operation a permit authorizes. A permit
/// minted for `Close` can never authorize `Witness` and vice versa — the
/// discriminant is a private field checked at the barrier, so separate
/// one-use permits cannot be repurposed across operations.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(in crate::store) enum OwnerOp {
    /// `propose_close` — flip the durable closure latch.
    Close,
    /// `witness_commit` — the sealed-store witness barrier.
    Witness,
}

/// A single-use, externally-issued authority to run ONE owner
/// maintenance operation on *this* database. The permit is bound to the
/// database's identity, the closure challenge, the operator's close
/// attempt, the produced artifact identity, the latch epoch and a
/// wall-clock deadline — every field is read back and compared against
/// the durable latch inside the sealed tx before the write commits.
///
/// Forgery resistance: the type is opaque — its fields are private and
/// there is no setter, `Default`, `Clone` or `Debug` deriving that would
/// let a caller reshape a permit mid-flight. `consumed` makes the
/// barrier one-use: `take()` flips the flag once; a second maintenance
/// call on the same permit refuses. A caller can never mint one — only
/// `OwnerMaintenancePermit::issue` (opaque authenticated private owner grant)
/// and the `#[cfg(test)]` synthetic factory produce one.
pub(in crate::store) struct OwnerMaintenancePermit {
    /// The operation this permit authorizes — `Close` vs `Witness`; a
    /// permit issued for one operation refuses the other.
    op: OwnerOp,
    /// The database this permit authorizes — bound to the *recorded local
    /// identity* (the canonicalized path at open), so a permit minted for
    /// one store cannot authorize maintenance on another. Real grants ALSO
    /// compare the external database id/incarnation/epoch under the writer lock.
    database_id: String,
    /// The closure challenge the sealed latch recorded.
    pub(in crate::store) challenge: Vec<u8>,
    /// The operator's close-attempt identifier.
    pub(in crate::store) attempt: String,
    /// The produced artifact identity the witness attests to.
    pub(in crate::store) artifact: String,
    /// The latch epoch the closure was issued under.
    pub(in crate::store) epoch: u64,
    /// Unix-deadline the permit expires at — a stale permit refuses.
    pub(in crate::store) deadline_unix: i64,
    /// One-use barrier — flipped by `take()`; a spent permit refuses.
    consumed: std::sync::atomic::AtomicBool,
    pub(in crate::store) grant: Option<owner::StoreOwnerGrant>,
}

impl OwnerMaintenancePermit {
    /// Only the authenticated constructor relay supplies this opaque grant.
    /// Binding selectors alone, a hosted lease or a launch grant cannot.
    #[cfg(all(target_os = "linux", target_arch = "x86_64"))]
    pub(in crate::store) fn issue(grant: owner::StoreOwnerGrant) -> Result<Self> {
        let b = grant.binding();
        b.validate()?;
        let op = match b.purpose {
            owner::Purpose::Close => OwnerOp::Close,
            owner::Purpose::Witness => OwnerOp::Witness,
            _ => return Err(Error::rejected("not a Store maintenance grant")),
        };
        grant.recheck()?;
        Ok(Self {
            op,
            database_id: b.path.clone(),
            challenge: b.challenge.clone(),
            attempt: b.attempt.clone(),
            artifact: b.artifact.clone(),
            epoch: b.database_epoch,
            deadline_unix: b.deadline_unix,
            consumed: std::sync::atomic::AtomicBool::new(false),
            grant: Some(grant),
        })
    }

    /// Test-only synthetic factory — `#[cfg(test)]` so a release build
    /// can never mint one even under `test-seam`. Exists purely so unit
    /// tests exercise the owner-maintenance barrier.
    #[cfg(test)]
    pub(in crate::store) fn synthetic(
        database_id: &str,
        op: OwnerOp,
        challenge: &[u8],
        attempt: &str,
        artifact: &str,
        epoch: u64,
        deadline_unix: i64,
    ) -> Self {
        Self {
            op,
            database_id: database_id.to_string(),
            challenge: challenge.to_vec(),
            attempt: attempt.to_string(),
            artifact: artifact.to_string(),
            epoch,
            deadline_unix,
            consumed: std::sync::atomic::AtomicBool::new(false),
            grant: None,
        }
    }

    pub(in crate::store) fn recheck(&self, conn: &Connection) -> Result<()> {
        if self.deadline_unix <= super::super::now() as i64 {
            return Err(Error::rejected(
                "owner-maintenance permit is past its deadline",
            ));
        }
        if let Some(grant) = &self.grant {
            grant.recheck()?;
            owner::check_identity(conn, grant.binding(), false)?;
        }
        Ok(())
    }

    /// Consume the one-use barrier for `expected` operation — refuses a
    /// permit minted for a different operation, a stale deadline, or a
    /// second use. `Ok` flips `consumed` exactly once.
    pub(in crate::store) fn take(&self, expected: OwnerOp) -> Result<()> {
        if self.op != expected {
            return Err(Error::rejected(
                "owner-maintenance permit authorizes a different operation",
            ));
        }
        if self.deadline_unix <= super::super::now() as i64 {
            return Err(Error::rejected(
                "owner-maintenance permit is past its deadline",
            ));
        }
        if self
            .consumed
            .swap(true, std::sync::atomic::Ordering::SeqCst)
        {
            return Err(Error::rejected(
                "owner-maintenance permit is already consumed",
            ));
        }
        if let Some(grant) = &self.grant {
            // Burn before dispatch; missing external ACK is UNKNOWN, never retry.
            grant.consume()?;
        }
        Ok(())
    }

    /// The recorded local identity this permit is bound to.
    pub(in crate::store) fn database_id(&self) -> &str {
        &self.database_id
    }
}

/// RAII: set the arm level for the duration of one guarded tx; `Drop`
/// restores `Disarmed`. The write window cannot outlive its tx.
pub(super) struct ArmGuard<'a> {
    state: &'a GuardState,
    previous: u8,
}
impl<'a> ArmGuard<'a> {
    pub(super) fn enter(state: &'a GuardState, level: u8) -> Self {
        let previous = state.arm.swap(level, Ordering::SeqCst);
        Self { state, previous }
    }
}
impl Drop for ArmGuard<'_> {
    fn drop(&mut self) {
        self.state.arm.store(self.previous, Ordering::SeqCst);
    }
}

/// RAII: set `TxControl` only around the guard's own boundary statements;
/// `Drop` restores `Callback`. Always `Callback` while `f` runs.
pub(super) struct ControlPhase<'a> {
    state: &'a GuardState,
}
impl<'a> ControlPhase<'a> {
    pub(super) fn enter(state: &'a GuardState) -> Self {
        state.phase.store(GuardState::TX_CONTROL, Ordering::SeqCst);
        Self { state }
    }
}
impl Drop for ControlPhase<'_> {
    fn drop(&mut self) {
        self.state
            .phase
            .store(GuardState::CALLBACK, Ordering::SeqCst);
    }
}

/// Constructor/maintenance scope: run `f` with `arm=Owner` +
/// `phase=TxControl` for the duration — the only scope in which DDL,
/// migration DML and tx-boundary statements are authorized. Internal to
/// `open_inner`/`propose_close`/`witness_commit`; a caller can never mint
/// `Owner`. RAII restores both on drop (panic-safe).
/// The owner arming window — `store`-module-internal (pub(in crate::store)) so the
/// finite owner-maintenance ops (schema bootstrap, WAL conversion,
/// record/enforce/ingest, propose_close, witness_commit) and the conn()
/// poison-recovery write may arm `Owner`+`TxControl` — never a business
/// caller surface, never `pub(crate)`.
pub(in crate::store) fn with_owner_tx_control<R>(state: &GuardState, f: impl FnOnce() -> R) -> R {
    let _a = ArmGuard::enter(state, GuardState::OWNER);
    let _c = ControlPhase::enter(state);
    f()
}

/// Each migration step checks the latch under its own writer lock, preserving
/// completed earlier steps if a later migration fails. Call only inside the
/// constructor's private owner/control window so refusal can roll back.
pub(in crate::store) fn begin_legacy_migration_tx(conn: &Connection) -> Result<Transaction<'_>> {
    let tx = Transaction::new_unchecked(conn, TransactionBehavior::Immediate)?;
    require_legacy_writer_tx(&tx)?;
    Ok(tx)
}

/// One finite migration step; callback failure or panic rolls it back before
/// the owner/control window closes. A sibling latch refuses before DDL.
#[cfg(test)]
pub(in crate::store) fn with_legacy_migration_tx<R>(
    conn: &Connection,
    state: &GuardState,
    f: impl FnOnce(&Connection) -> Result<R>,
) -> Result<R> {
    with_owner_tx_control(state, || {
        let tx = begin_legacy_migration_tx(conn)?;
        match f(&tx) {
            Ok(value) => {
                tx.commit()?;
                Ok(value)
            }
            Err(error) => {
                tx.rollback()?;
                Err(error)
            }
        }
    })
}
