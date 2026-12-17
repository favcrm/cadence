//! Durable producer-closure latch + owner witness barrier (CAD-1011).
//!
//! One `cadence.sqlite3` writer gate: every mutation runs inside
//! `BEGIN IMMEDIATE` after a durable `closure_state` check evaluated *in*
//! the same transaction, so a queued writer either commits before the
//! barrier or sees `closed` and rolls back — no check-then-act gap, and the
//! check serializes at the file level against every connection (the
//! daemon's `Store`, `open_side`, and `rollout` writers).
//!
//! Callers get a `WriteTxn` facade — never the `Transaction`/`Connection` —
//! so a business callback cannot run `COMMIT`/`BEGIN`/`SAVEPOINT`/DDL,
//! cannot touch the latch/witness rows (those need the `Owner` arm), and
//! cannot return a borrowed `Statement`. The authorizer is the structural
//! deny that a prepared statement can never bypass (it fires at PREPARE);
//! the facade + `'t`/`R: 'static` bounds keep a prepared write inside the
//! armed window.
//!
//! `OpenMode::Protected` remains a refusal-only selector. Positive protected
//! opening requires an authenticated, externally consumed Store owner grant
//! before file creation, recovery or WAL mutation. Fresh init and externally
//! validated restore are distinct; no snapshot marker elects an incarnation.

use crate::error::{Error, Result};
use rusqlite::{Connection, OpenFlags, Transaction, TransactionBehavior};
use std::path::Path;
#[cfg(test)]
use std::sync::atomic::Ordering;
#[cfg(test)]
use std::sync::Arc;

#[cfg(test)]
use rusqlite::hooks::{AuthAction, Authorization};

use super::Store;

#[path = "owner.rs"]
pub(crate) mod owner;

#[cfg(any(
    test,
    all(
        debug_assertions,
        feature = "test-seam",
        target_os = "linux",
        target_arch = "x86_64"
    )
))]
#[path = "owner_guard.rs"]
pub(crate) mod owner_guard;

mod authorizer;
pub use self::conn::{StoreConn, WriteTxn};
mod conn;
mod guard;

pub(super) use self::authorizer::install_authorizer;
#[cfg(test)]
use self::authorizer::{ALLOWED_FUNCTIONS, DENIED_FUNCTIONS};
#[cfg(test)]
pub(super) use self::guard::with_legacy_migration_tx;
pub(crate) use self::guard::PROTECTED_SCHEMA_MAX;
pub(super) use self::guard::{
    begin_legacy_migration_tx, raw_lease_refusal, with_owner_tx_control, GuardState,
    LeaseFenceRefusal, OwnerMaintenancePermit, OwnerOp,
};
use self::guard::{ArmGuard, ControlPhase};

/// The durable latch + witness schema — owner-maintenance writes only.
/// `closure_state` is one row (`id=1`); `owner_witness.seq` is the owner
/// barrier sequence, distinct from any business last-commit highwater.
#[allow(dead_code)]
pub(super) const SEAL_SCHEMA: &str = "
CREATE TABLE IF NOT EXISTS closure_state(
    id INTEGER PRIMARY KEY CHECK(id=1),
    closed INTEGER NOT NULL,
    reason TEXT,
    challenge BLOB,
    attempt TEXT,
    artifact TEXT,
    epoch INTEGER,
    witness_done INTEGER NOT NULL DEFAULT 0,
    closed_at REAL);
CREATE TABLE IF NOT EXISTS owner_witness(
    seq INTEGER PRIMARY KEY AUTOINCREMENT,
    challenge BLOB NOT NULL,
    attempt TEXT NOT NULL,
    artifact_identity TEXT NOT NULL,
    epoch INTEGER NOT NULL,
    db_schema INTEGER NOT NULL,
    committed_at REAL NOT NULL);
";

/// What the read-only preflight sees. The latch is refusal evidence, never
/// authority to *be* protected.
#[derive(Debug, PartialEq, Clone, Copy)]
pub(super) enum Preflight {
    /// No `closure_state` table — a pre-mechanism db.
    LatchAbsent,
    /// `closed=0`, well-formed — a protected-latch db, still open.
    LatchOpen,
    /// `closed=1` — sealed; refuse writable open in every mode.
    Sealed,
    /// `closure_state` present but unreadable/`closed`∉{0,1}/bad shape.
    Malformed,
}

fn table_exists(conn: &Connection, name: &str) -> rusqlite::Result<bool> {
    conn.query_row(
        "SELECT COUNT(*) FROM sqlite_schema WHERE type='table' AND name=?1",
        [name],
        |r| r.get::<_, i64>(0),
    )
    .map(|n| n > 0)
}

pub(super) fn preflight_read(conn: &Connection) -> rusqlite::Result<Preflight> {
    if !table_exists(conn, "closure_state")? {
        return Ok(Preflight::LatchAbsent);
    }
    match conn.query_row("SELECT closed FROM closure_state WHERE id=1", [], |r| {
        r.get::<_, i64>(0)
    }) {
        Ok(0) => Ok(Preflight::LatchOpen),
        Ok(1) => Ok(Preflight::Sealed),
        // Table present but no id=1 latch row yet — unsealed, treat as
        // open so a fixture-created schema stays writable.
        Err(rusqlite::Error::QueryReturnedNoRows) => Ok(Preflight::LatchOpen),
        Ok(_) | Err(_) => Ok(Preflight::Malformed),
    }
}

/// Deployment mode — chosen only inside authenticated daemon startup.
/// `Protected` is a *request*, not external authority.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum OpenMode {
    /// Non-protected deployment — today's behavior minus protected
    /// downgrade paths.
    Legacy,
    /// Requested protected operation: forces every strict refusal; the
    /// production constructor is unreachable, so a real protected open
    /// yields `Unknown`.
    Protected,
}

/// What `Store::verified_rollback` proved about the conn after a
/// poisoned panic — distinguishes a conn that was *already clean*
/// (autocommit, no rollback needed) from one whose live tx was actually
/// rolled back, and both from an *unverified* state (rollback attempted
/// but the conn never returned to autocommit, so it may still be inside
/// a tx). Recovery writes and `rolled_back` telemetry must only claim a
/// rollback that actually happened.
pub(super) enum PoisonRecovery {
    /// The conn was already in autocommit — nothing was rolled back.
    CleanAutocommit,
    /// A live tx existed and the ROLLBACK verifiably returned the conn
    /// to autocommit.
    RolledBack,
    /// A tx was open but the ROLLBACK was denied/failed or the conn is
    /// still not autocommit — rollback is UNVERIFIED; record no
    /// `rolled_back` event and run no recovery write.
    Unverified,
}

/// Why a writable open was refused.
#[derive(Debug)]
pub enum SealError {
    /// Durable latch set — the file was sealed; refuse writable.
    Closed(String),
    /// Missing/uninitialized/malformed/non-WAL/foreign — never default-open.
    Unknown(String),
}
/// Read-only latch check for sibling writers that open `cadence.sqlite3`
/// outside the `Store` (rollout `connect`/`immediate`, backup
/// copy-transform sources). Refuses when the file carries a closure
/// latch — sealed *or* open-latch — or when it can't be read. A
/// latch-absent legacy db and a non-existent path pass outside the fixed
/// protected enclave. Inside it, even absent/partial/shadow paths refuse;
/// only authentic owner startup can initialize the protected database.
pub(crate) fn preflight_writer_guard(path: &std::path::Path) -> Result<()> {
    owner::refuse_legacy_path(path)?;
    if !path.exists() {
        return Ok(());
    }
    let ro = Connection::open_with_flags(path, OpenFlags::SQLITE_OPEN_READ_ONLY)
        .map_err(|e| SealError::Unknown(format!("writer-guard open: {e}")))?;
    ro.busy_timeout(super::BUSY_TIMEOUT)
        .map_err(|e| SealError::Unknown(format!("writer-guard busy_timeout: {e}")))?;
    match preflight_read(&ro).map_err(|e| SealError::Unknown(format!("writer-guard read: {e}")))? {
        Preflight::LatchAbsent => Ok(()),
        Preflight::Sealed => {
            Err(SealError::Closed("producer closure latch is set — writes refused".into()).into())
        }
        Preflight::LatchOpen | Preflight::Malformed => Err(SealError::Unknown(
            "closure latch present on a sibling-writer path — refusing the write".into(),
        )
        .into()),
    }
}

impl From<SealError> for Error {
    fn from(e: SealError) -> Self {
        match e {
            SealError::Closed(why) => Error::rejected(format!("store sealed: {why}")),
            SealError::Unknown(why) => {
                Error::rejected(format!("store protected open unknown: {why}"))
            }
        }
    }
}

/// Recheck a legacy sibling writer after it has acquired BEGIN IMMEDIATE.
/// Only latch-absent databases qualify; this grants no protected authority.
/// Private callers must hold that transaction through their complete mutation.
pub(crate) fn require_legacy_writer_tx(tx: &Transaction<'_>) -> Result<()> {
    if tx.is_autocommit() {
        return Err(SealError::Unknown("sibling writer has no held transaction".into()).into());
    }
    let (name, filename): (String, String) =
        tx.query_row("PRAGMA database_list", [], |r| Ok((r.get(1)?, r.get(2)?)))?;
    if name != "main" {
        return Err(SealError::Unknown("sibling writer has no actual main database".into()).into());
    }
    owner::refuse_legacy_path(Path::new(&filename))?;
    match preflight_read(tx)
        .map_err(|e| SealError::Unknown(format!("held writer-guard read: {e}")))?
    {
        Preflight::LatchAbsent => Ok(()),
        Preflight::Sealed => {
            Err(SealError::Closed("producer closure latch is set — writes refused".into()).into())
        }
        Preflight::LatchOpen | Preflight::Malformed => Err(SealError::Unknown(
            "closure latch present on a sibling-writer path — refusing the write".into(),
        )
        .into()),
    }
}

/// What `preflight` decided for the open path.
#[derive(Debug)]
#[allow(clippy::enum_variant_names)]
pub(super) enum PreflightDecision {
    /// Legacy, file absent or table-less — today's compatible open.
    LegacyFresh,
    /// Legacy, present non-WAL db — autocommit `journal_mode=WAL` allowed.
    LegacyConvertWal,
    /// Legacy, present WAL db — compatible open.
    LegacyOpen,
}

impl Store {
    /// Closed native diagnostic on the SAME genuinely opened Store. Root must
    /// establish healthy original consumed/current custody and a writer-free
    /// window outside this local probe; its result is not remote CAS evidence.
    #[cfg(all(
        debug_assertions,
        feature = "test-seam",
        target_os = "linux",
        target_arch = "x86_64"
    ))]
    #[allow(dead_code)] // CAD-1085: retained-opening replay belongs to the superseded split launch.
    pub(crate) fn reconsume_owned_opening(&self) -> Result<()> {
        let owner = self
            .seal_state
            .owner
            .lock()
            .map_err(|_| Error::rejected("retained opening replay Store owner is poisoned"))?;
        owner
            .as_ref()
            .ok_or_else(|| {
                Error::rejected("retained opening replay has no authenticated Store owner")
            })?
            .reconsume_opening()
    }

    /// Read-only preflight on the file — zero business writes before the
    /// decision. Runs *before* the writable `Connection::open`/WAL flip.
    pub(super) fn preflight(path: &Path, mode: OpenMode) -> Result<PreflightDecision> {
        if mode == OpenMode::Legacy {
            owner::refuse_legacy_path(path)?;
        }
        if !path.exists() {
            return match mode {
                OpenMode::Protected => Err(SealError::Unknown(
                    "protected open requires an existing initialized database".into(),
                )
                .into()),
                OpenMode::Legacy => Ok(PreflightDecision::LegacyFresh),
            };
        }
        let ro = Connection::open_with_flags(path, OpenFlags::SQLITE_OPEN_READ_ONLY)
            .map_err(|e| SealError::Unknown(format!("read-only open failed: {e}")))?;
        ro.busy_timeout(super::BUSY_TIMEOUT)
            .map_err(|e| SealError::Unknown(format!("busy_timeout: {e}")))?;
        let jmode: String = ro
            .query_row("PRAGMA journal_mode", [], |r| r.get(0))
            .map_err(|e| SealError::Unknown(format!("journal_mode read: {e}")))?;
        let has_schema = table_exists(&ro, "schema_version")
            .map_err(|e| SealError::Unknown(format!("schema_version read: {e}")))?;
        let latch =
            preflight_read(&ro).map_err(|e| SealError::Unknown(format!("latch read: {e}")))?;
        drop(ro);
        match mode {
            OpenMode::Protected => match latch {
                Preflight::Malformed => {
                    Err(SealError::Unknown("malformed protected latch".into()).into())
                }
                Preflight::Sealed => Err(SealError::Closed("database is sealed".into()).into()),
                Preflight::LatchAbsent => Err(SealError::Unknown(
                    "protected database carries no closure latch".into(),
                )
                .into()),
                Preflight::LatchOpen if jmode != "wal" => {
                    Err(SealError::Unknown("protected database is not WAL".into()).into())
                }
                // closed=0 exists, but no external init/restore factory — a
                // real production protected open is unreachable here.
                Preflight::LatchOpen => Err(SealError::Unknown(
                    "production protected open has no proven provenance — \
                     only synthetic test fixtures reach a guarded protected store"
                        .into(),
                )
                .into()),
            },
            OpenMode::Legacy => match latch {
                Preflight::Malformed => {
                    Err(SealError::Unknown("malformed closure latch".into()).into())
                }
                Preflight::Sealed | Preflight::LatchOpen => Err(SealError::Closed(
                    "database carries a protected closure latch".into(),
                )
                .into()),
                Preflight::LatchAbsent if !has_schema => Ok(PreflightDecision::LegacyFresh),
                Preflight::LatchAbsent if jmode != "wal" => Ok(PreflightDecision::LegacyConvertWal),
                Preflight::LatchAbsent => Ok(PreflightDecision::LegacyOpen),
            },
        }
    }

    fn advance_business_highwater(&self, conn: &Connection) -> Result<()> {
        if !self.protected_open {
            return Ok(());
        }
        // A private owner-only row counts successful guarded business commits,
        // not messages/events and never the distinct owner_witness sequence.
        let _armed = ArmGuard::enter(&self.seal_state, GuardState::OWNER);
        if conn.execute(
            "UPDATE store_business_highwater SET sequence=sequence+1
             WHERE id=1 AND sequence>=0 AND sequence<9007199254740991",
            [],
        )? != 1
        {
            return Err(Error::rejected(
                "protected business highwater absent/malformed/exhausted",
            ));
        }
        Ok(())
    }

    fn check_owner_writer(&self, conn: &Connection) -> Result<()> {
        let owner = self
            .seal_state
            .owner
            .lock()
            .map_err(|_| Error::rejected("Store owner binding is poisoned"))?;
        if let Some(current) = owner.as_ref() {
            current.recheck()?;
            current.check_identity(conn)?;
        } else if self.protected_open {
            return Err(Error::rejected(
                "protected Store has no authenticated incarnation",
            ));
        }
        Ok(())
    }

    /// The durable closure check, evaluated inside the held
    /// `BEGIN IMMEDIATE` so it serializes with the writer.
    pub(super) fn check_closed_tx(tx: &Connection) -> Result<()> {
        match preflight_read(tx) {
            Ok(Preflight::LatchAbsent) | Ok(Preflight::LatchOpen) => Ok(()),
            Ok(Preflight::Sealed) => Err(SealError::Closed(
                "producer closure latch is set — writes refused".into(),
            )
            .into()),
            Err(e) => Err(SealError::Unknown(format!(
                "cannot read the closure latch — refusing the write: {e}"
            ))
            .into()),
            Ok(other) => Err(SealError::Unknown(format!(
                "cannot read the closure latch — refusing the write: {other:?}"
            ))
            .into()),
        }
    }

    /// The ONLY producer write entry point. Takes the conn mutex, opens
    /// `BEGIN IMMEDIATE`, re-checks the durable closure latch *inside*
    /// that tx, then hands the callback a restricted [`WriteTxn`] —
    /// closure-check and every DML are one SQLite writer critical
    /// section. A sealed store refuses before `f` runs; a callback error
    /// or panic rolls back inside the guard's private `TxControl` window
    /// (a bare `Transaction` drop would be denied by the authorizer).
    #[cfg(test)]
    pub(crate) fn with_sealed_tx<R>(
        &self,
        f: impl for<'t> FnOnce(&mut WriteTxn<'t>) -> Result<R>,
    ) -> Result<R>
    where
        R: 'static,
    {
        self.sealed_tx(GuardState::BUSINESS, false, f)
    }

    /// A consistent read snapshot remains available after lease loss or
    /// closure. The authorizer stays Disarmed, so even facade DML verbs
    /// refuse; only the guard opens/finishes the deferred read transaction.
    /// Owned results cannot carry a prepared statement outside the snapshot.
    #[cfg(all(debug_assertions, feature = "test-seam"))]
    #[doc(hidden)]
    pub fn read_tx<R>(&self, f: impl for<'t> FnOnce(&mut WriteTxn<'t>) -> Result<R>) -> Result<R>
    where
        R: 'static,
    {
        self.sealed_tx(GuardState::DISARMED, true, f)
    }

    /// A consistent read snapshot remains available after lease loss or
    /// closure. The authorizer stays Disarmed, so even facade DML verbs
    /// refuse; only the guard opens/finishes the deferred read transaction.
    /// Owned results cannot carry a prepared statement outside the snapshot.
    #[cfg(not(all(debug_assertions, feature = "test-seam")))]
    pub(crate) fn read_tx<R>(
        &self,
        f: impl for<'t> FnOnce(&mut WriteTxn<'t>) -> Result<R>,
    ) -> Result<R>
    where
        R: 'static,
    {
        self.sealed_tx(GuardState::DISARMED, true, f)
    }

    /// [`Self::with_sealed_tx`] plus a fence re-check inside the held
    /// conn mutex — a writer fenced while waiting on the lock is refused
    /// before the arm and before `BEGIN`, so the fence/latch/DML decision
    /// is one serialized critical section. `fence` yields the refusal
    /// reason when the lease is lost; `|| None` passes always-armed.
    pub(crate) fn with_sealed_tx_fenced<R>(
        &self,
        fence: impl Fn() -> Option<String>,
        f: impl for<'t> FnOnce(&mut WriteTxn<'t>) -> Result<R>,
    ) -> Result<R>
    where
        R: 'static,
    {
        self.sealed_tx_fenced(GuardState::BUSINESS, false, Some(fence), f)
    }

    /// Raw-error variant of [`Self::with_sealed_tx_fenced`].
    pub(crate) fn with_sealed_tx_fenced_raw<T>(
        &self,
        fence: impl Fn() -> Option<String>,
        f: impl for<'t> FnOnce(&mut WriteTxn<'t>) -> rusqlite::Result<T>,
    ) -> rusqlite::Result<T>
    where
        T: 'static,
    {
        self.sealed_tx_fenced_raw(GuardState::BUSINESS, false, Some(fence), f)
    }

    fn sealed_tx<R>(
        &self,
        arm: u8,
        on_sealed: bool,
        f: impl for<'t> FnOnce(&mut WriteTxn<'t>) -> Result<R>,
    ) -> Result<R>
    where
        R: 'static,
    {
        self.sealed_tx_fenced(arm, on_sealed, None::<fn() -> Option<String>>, f)
    }

    fn sealed_tx_fenced<R>(
        &self,
        arm: u8,
        on_sealed: bool,
        fence: Option<impl Fn() -> Option<String>>,
        f: impl for<'t> FnOnce(&mut WriteTxn<'t>) -> Result<R>,
    ) -> Result<R>
    where
        R: 'static,
    {
        let guard = self.conn();
        let state = &*self.seal_state;
        // Re-check the hosted-lease fence INSIDE the held mutex — a
        // writer fenced while waiting on the lock is refused before the
        // arm and before `BEGIN`, so fence/latch/DML serialize together.
        if let Some(fence) = fence.as_ref() {
            if let Some(reason) = fence() {
                return Err(Error::rejected(format!(
                    "store write refused — the daemon's hosted lease is lost: {reason}"
                )));
            }
        }
        let _armed = ArmGuard::enter(state, arm);
        // `begin` runs in the guard's TxControl window so the authorizer
        // permits the tx boundary.
        let tx = {
            let _ctrl = ControlPhase::enter(state);
            let behavior = if arm == GuardState::DISARMED {
                TransactionBehavior::Deferred
            } else {
                TransactionBehavior::Immediate
            };
            Transaction::new_unchecked(&guard, behavior).map_err(|e| {
                // BEGIN has admitted no callback/DML: known nonpublication.
                if matches!(e, rusqlite::Error::SqliteFailure(ref code, _) if code.code == rusqlite::ErrorCode::DatabaseBusy || code.code == rusqlite::ErrorCode::DatabaseLocked) {
                    Error::busy_coded("busy", "guarded core writer is busy")
                } else {
                    Error::invalid("storage_unavailable", "guarded core writer could not begin")
                }
            })?
        };
        // BEGIN may have waited on another connection after the first check.
        // Refuse a lease lost during that wait before any callback begins.
        if let Some(reason) = fence.as_ref().and_then(|check| check()) {
            Self::rollback_tx(state, &guard, tx)?;
            return Err(Error::rejected(format!(
                "store write refused — the daemon's hosted lease is lost: {reason}"
            )));
        }
        if arm == GuardState::BUSINESS {
            if let Err(e) = self.check_owner_writer(&tx) {
                Self::rollback_tx(state, &guard, tx)?;
                return Err(e);
            }
        }
        // Producer/business writes refuse a sealed latch. `witness_commit`
        // is the owner barrier that legitimately writes *after* seal — it
        // passes `on_sealed` and verifies the latch itself inside `f`.
        if !on_sealed {
            if let Err(e) = Self::check_closed_tx(&tx) {
                // A rollback failure is reported alongside the latch
                // refusal — never silently swallowed.
                Self::rollback_tx(state, &guard, tx)?;
                return Err(e);
            }
        }
        // (fall through) `f` runs with phase=Callback — the facade can
        // issue DML/read but no tx boundary; a panic is caught so the
        // rollback runs under TxControl, not a denied Transaction drop.
        // The facade borrow is scoped to the closure call so `tx` is
        // free to move/rollback/commit once it ends.
        let outcome = {
            let mut facade = WriteTxn { tx: &tx };
            std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| f(&mut facade)))
        };
        match outcome {
            Ok(Ok(v)) => {
                if let Some(reason) = fence.as_ref().and_then(|check| check()) {
                    Self::rollback_tx(state, &guard, tx)?;
                    return Err(Error::rejected(format!(
                        "store write refused — the daemon's hosted lease is lost: {reason}"
                    )));
                }
                if arm == GuardState::BUSINESS {
                    if let Err(e) = self
                        .advance_business_highwater(&tx)
                        .and_then(|()| self.check_owner_writer(&tx))
                    {
                        Self::rollback_tx(state, &guard, tx)?;
                        return Err(e);
                    }
                }
                let _ctrl = ControlPhase::enter(state);
                // Never infer nonpublication from autocommit after COMMIT error.
                tx.commit().map_err(|_| {
                    Error::invalid("outcome_unknown", "guarded core commit outcome unknown")
                })?;
                Ok(v)
            }
            Ok(Err(e)) => {
                // Propagate a rollback failure over the callback error —
                // a still-open tx is a worse fault than the abort itself.
                Self::rollback_tx(state, &guard, tx)?;
                Err(e)
            }
            Err(payload) => {
                // On unwind we still must not leave the conn inside a
                // tx; log a rollback failure, then resume the panic.
                if let Err(rb) = Self::rollback_tx(state, &guard, tx) {
                    eprintln!("store: sealed-tx panic rollback failed: {rb}");
                }
                std::panic::resume_unwind(payload);
            }
        }
    }

    /// `sealed_tx` with the rusqlite error channel preserved end-to-end —
    /// the callback and the boundary calls return `rusqlite::Result` so a
    /// caller classifies BUSY/constraint at the source.
    fn sealed_tx_fenced_raw<T>(
        &self,
        arm: u8,
        on_sealed: bool,
        fence: Option<impl Fn() -> Option<String>>,
        f: impl for<'t> FnOnce(&mut WriteTxn<'t>) -> rusqlite::Result<T>,
    ) -> rusqlite::Result<T>
    where
        T: 'static,
    {
        let guard = self.conn();
        let state = &*self.seal_state;
        if let Some(fence) = fence.as_ref() {
            if let Some(reason) = fence() {
                return Err(raw_lease_refusal(reason));
            }
        }
        let _armed = ArmGuard::enter(state, arm);
        let tx = {
            let _ctrl = ControlPhase::enter(state);
            Transaction::new_unchecked(&guard, TransactionBehavior::Immediate)?
        };
        if let Some(reason) = fence.as_ref().and_then(|check| check()) {
            if let Err(rb) = Self::rollback_tx(state, &guard, tx) {
                return Err(rusqlite::Error::ToSqlConversionFailure(Box::new(rb)));
            }
            return Err(raw_lease_refusal(reason));
        }
        if arm == GuardState::BUSINESS {
            if let Err(e) = self.check_owner_writer(&tx) {
                Self::rollback_tx(state, &guard, tx)
                    .map_err(|rb| rusqlite::Error::ToSqlConversionFailure(Box::new(rb)))?;
                return Err(rusqlite::Error::ToSqlConversionFailure(Box::new(e)));
            }
        }
        if !on_sealed {
            if let Err(e) = Self::check_closed_tx(&tx) {
                if let Err(rb) = Self::rollback_tx(state, &guard, tx) {
                    return Err(rusqlite::Error::ToSqlConversionFailure(Box::new(rb)));
                }
                return Err(rusqlite::Error::ToSqlConversionFailure(Box::new(e)));
            }
        }
        let outcome = {
            let mut facade = WriteTxn { tx: &tx };
            std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| f(&mut facade)))
        };
        match outcome {
            Ok(Ok(v)) => {
                if let Some(reason) = fence.as_ref().and_then(|check| check()) {
                    if let Err(rb) = Self::rollback_tx(state, &guard, tx) {
                        return Err(rusqlite::Error::ToSqlConversionFailure(Box::new(rb)));
                    }
                    return Err(raw_lease_refusal(reason));
                }
                if arm == GuardState::BUSINESS {
                    if let Err(e) = self
                        .advance_business_highwater(&tx)
                        .and_then(|()| self.check_owner_writer(&tx))
                    {
                        Self::rollback_tx(state, &guard, tx)
                            .map_err(|rb| rusqlite::Error::ToSqlConversionFailure(Box::new(rb)))?;
                        return Err(rusqlite::Error::ToSqlConversionFailure(Box::new(e)));
                    }
                }
                let _ctrl = ControlPhase::enter(state);
                tx.commit()?;
                Ok(v)
            }
            Ok(Err(e)) => {
                if let Err(rb) = Self::rollback_tx(state, &guard, tx) {
                    return Err(rusqlite::Error::ToSqlConversionFailure(Box::new(rb)));
                }
                Err(e)
            }
            Err(payload) => {
                if let Err(rb) = Self::rollback_tx(state, &guard, tx) {
                    eprintln!("store: sealed-tx panic rollback failed: {rb}");
                }
                std::panic::resume_unwind(payload);
            }
        }
    }

    /// Roll the live `BEGIN IMMEDIATE` back inside the guard's private
    /// `TxControl` window — the authorizer denies a `ROLLBACK` issued at
    /// `phase=Callback`, so the owner performs it here, never the
    /// callback's own `Transaction` drop (which would be refused and
    /// leave the connection inside a tx).
    ///
    /// Verified, not assumed: `tx.rollback()` runs `ROLLBACK` under
    /// TxControl, then we check the *actual* `conn.is_autocommit()` — the
    /// connection is passed in explicitly precisely so the verification
    /// reads live state, not the `rollback()` return value. `Ok` only
    /// when the conn is genuinely back in autocommit; a `rollback()`
    /// error, or a conn still inside a tx afterwards, is a reported
    /// failure — never a silent `Ok`.
    fn rollback_tx(state: &GuardState, conn: &Connection, tx: Transaction<'_>) -> Result<()> {
        let rb_err = {
            let _ctrl = ControlPhase::enter(state);
            tx.rollback().err()
        };
        if let Some(e) = rb_err {
            let _ = e;
            return Err(Error::invalid(
                "outcome_unknown",
                "guarded core rollback outcome unknown",
            ));
        }
        if !conn.is_autocommit() {
            return Err(Error::invalid(
                "outcome_unknown",
                "guarded core rollback unverified",
            ));
        }
        Ok(())
    }

    /// Verified rollback for the *guard's* connection after a panic while
    /// the conn mutex was held — used by `conn()` poison recovery.
    /// Distinguishes clean-autocommit from an actual rollback, and both
    /// from `Unverified`: a `ROLLBACK` the disarmed authorizer refuses,
    /// or one that errors, or one after which the conn is still inside a
    /// tx, is **not** ignored — it returns `Unverified` so the caller
    /// never mislabels a still-open tx as `rolled_back`.
    pub(super) fn verified_rollback(state: &GuardState, conn: &Connection) -> PoisonRecovery {
        if conn.is_autocommit() {
            return PoisonRecovery::CleanAutocommit; // nothing to roll back
        }
        let rb = {
            let _ctrl = ControlPhase::enter(state);
            conn.execute_batch("ROLLBACK")
        };
        // Verify against live state, not the return value alone: a
        // denied or failed ROLLBACK — or one that left the conn inside a
        // tx — is unverified, never `RolledBack`.
        if rb.is_ok() && conn.is_autocommit() {
            PoisonRecovery::RolledBack
        } else {
            PoisonRecovery::Unverified
        }
    }

    /// Owner-maintenance write scope: takes the conn mutex, opens a held
    /// `BEGIN IMMEDIATE`, re-checks the durable latch *inside* that tx,
    /// then runs `f(&Connection)` armed `Owner`+`TxControl` — the latch
    /// check and every DDL/migration/DML commit atomically, so a second
    /// connection cannot seal between the check and the write. `f` sees
    /// the live tx's `&Connection` (a `Transaction` derefs to it) — never
    /// a business facade. Private: only the finite owner-maintenance ops
    /// below call it; the authorizer still denies the latch tables unless
    /// `Owner`. A sealed store refuses inside the tx before `f` runs.
    fn with_owner_tx<R>(&self, f: impl FnOnce(&Connection) -> Result<R>) -> Result<R> {
        let guard = self.conn();
        self.check_owner_write_fence()?;
        let state = &*self.seal_state;
        let _armed = ArmGuard::enter(state, GuardState::OWNER);
        // BEGIN IMMEDIATE in the tx-control window; the authorizer
        // permits the boundary only here.
        let tx = {
            let _ctrl = ControlPhase::enter(state);
            Transaction::new_unchecked(&guard, TransactionBehavior::Immediate)
                .map_err(|e| Error::internal(e.to_string()))?
        };
        if let Err(error) = self.check_owner_write_fence() {
            Self::rollback_tx(state, &guard, tx)?;
            return Err(error);
        }
        // Latch check INSIDE the held tx — serializes the check+write
        // against any other writer on the file.
        if let Err(e) = Self::check_closed_tx(&tx) {
            Self::rollback_tx(state, &guard, tx)?;
            return Err(e);
        }
        // Catch a panic in `f` — a `Transaction` dropped on unwind would
        // run its auto-rollback *without* TxControl armed (the authorizer
        // denies it) and leave the conn inside a tx. Catch, then the
        // verified `rollback_tx` runs under the guard's own TxControl
        // window before resuming the unwind. Mirrors `sealed_tx`.
        let outcome = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| f(&tx)));
        match outcome {
            Ok(Ok(v)) => {
                if let Err(error) = self.check_owner_write_fence() {
                    Self::rollback_tx(state, &guard, tx)?;
                    return Err(error);
                }
                let _ctrl = ControlPhase::enter(state);
                tx.commit().map_err(|e| Error::internal(e.to_string()))?;
                Ok(v)
            }
            Ok(Err(e)) => {
                Self::rollback_tx(state, &guard, tx)?;
                Err(e)
            }
            Err(payload) => {
                if let Err(rb) = Self::rollback_tx(state, &guard, tx) {
                    eprintln!("store: owner-tx panic rollback failed: {rb}");
                }
                std::panic::resume_unwind(payload);
            }
        }
    }

    fn check_owner_write_fence(&self) -> Result<()> {
        if let Some(reason) = self.write_fence.get().and_then(|fence| fence.check()) {
            return Err(Error::rejected(format!(
                "store owner write refused — the daemon's hosted lease is lost: {reason}"
            )));
        }
        Ok(())
    }

    /// Finite legacy shutdown maintenance: folding already committed WAL
    /// pages introduces no business rows and may complete after lease loss.
    /// SQLite forbids checkpointing inside a transaction. No callback gets
    /// this owner arm; latch-bearing/protected stores refuse. This is neither
    /// physical retirement nor protected closure/FINAL evidence.
    pub(super) fn owner_checkpoint(&self) -> Result<bool> {
        let conn = self.conn();
        if self.protected_open || preflight_read(&conn)? != Preflight::LatchAbsent {
            return Err(SealError::Unknown(
                "checkpoint unavailable for a protected or latch-bearing store".into(),
            )
            .into());
        }
        let _armed = ArmGuard::enter(&self.seal_state, GuardState::OWNER);
        let _ctrl = ControlPhase::enter(&self.seal_state);
        conn.query_row("PRAGMA wal_checkpoint(PASSIVE)", [], |_| Ok(()))?;
        match conn.query_row("PRAGMA wal_checkpoint(TRUNCATE)", [], |row| {
            Ok((row.get::<_, i64>(0)?, row.get::<_, i64>(1)?))
        }) {
            Ok((0, log)) => Ok(log >= 0),
            Ok(_) => Ok(false),
            Err(error) => Err(error.into()),
        }
    }

    /// Owner maintenance: record the running daemon build in the rollout
    /// guard table (DDL + upsert). Finite operation — no caller callback.
    pub(crate) fn owner_record_running_build(&self, commit: &str) -> Result<()> {
        self.with_owner_tx(|conn| {
            crate::rollout::upsert_daemon_build(conn, commit, crate::rollout::unix_now())
        })
    }

    /// Owner maintenance: enforce that this binary's commit is the one
    /// the daemon last recorded unless the caller holds the lease.
    pub(crate) fn owner_enforce_running_build(&self) -> Result<()> {
        self.with_owner_tx(crate::rollout::enforce_running_build)
    }

    /// Owner maintenance: fold a refused migration's side log into the
    /// daemon event stream (the refusal cannot be written into the db it
    /// is refusing to modify).
    pub(crate) fn owner_ingest_rollout_gate(&self, state_dir: &Path) -> Result<()> {
        self.with_owner_tx(|conn| crate::rollout::ingest_gate_log(state_dir, conn))
            .map(|_| ())
    }

    /// Test/fixture write scope: seeds schema or fixture rows on the
    /// restricted [`WriteTxn`] facade under the owner arm — fixture
    /// DDL/DML are authorized, the latch is still honored (a sealed
    /// store refuses), and the callback never reaches a `Connection`/
    /// `Statement`/tx-boundary. Test/seam only — never a production
    /// writer.
    #[cfg(any(
        test,
        feature = "test-seam",
        all(debug_assertions, feature = "test-seam")
    ))]
    #[allow(dead_code)]
    #[doc(hidden)]
    pub fn fixture_write<R>(
        &self,
        f: impl for<'t> FnOnce(&mut WriteTxn<'t>) -> Result<R>,
    ) -> Result<R>
    where
        R: 'static,
    {
        if self.protected_open {
            return Err(Error::rejected(
                "fixture writes cannot mutate a protected Store",
            ));
        }
        // Owner arm so fixture DDL (CREATE/ALTER) is authorized; the
        // restricted WriteTxn facade still forbids a tx boundary. This
        // test-only owner scope may seed latch/witness rows; it is never
        // production owner authority and cannot write after closure.
        self.sealed_tx(GuardState::OWNER, false, f)
    }

    /// The conn-`lock()` poison recovery: write the `store_poisoned`
    /// forensic row in ONE held `BEGIN IMMEDIATE` whose critical section
    /// covers the closure-latch re-check and the insert — never a
    /// process-local preflight read then an unrestricted owner write.
    /// Only an explicit safe unsealed outcome (`LatchAbsent`/`LatchOpen`)
    /// may write; a `Sealed`, `Malformed` or unreadable latch records
    /// nothing (a sealed or Protected-unknown store never produces a
    /// false `rolled_back`/`store_poisoned` row). `conn` is the held
    /// guard — this never re-locks `self.conn()`. `pub(super)` — the
    /// private `GuardState`/`&Connection` it takes is never a pub(crate)
    /// authority escape.
    pub(super) fn forensic_poison_event(
        state: &GuardState,
        conn: &Connection,
        rolled_back: bool,
        state_label: &'static str,
    ) -> bool {
        let _armed = ArmGuard::enter(state, GuardState::OWNER);
        let tx = {
            let _ctrl = ControlPhase::enter(state);
            match Transaction::new_unchecked(conn, TransactionBehavior::Immediate) {
                Ok(t) => t,
                Err(e) => {
                    eprintln!("store: forensic tx begin failed: {e}");
                    return !matches!(
                        Self::verified_rollback(state, conn),
                        PoisonRecovery::Unverified
                    );
                }
            }
        };
        // Latch check INSIDE the held tx — serializes with the DML.
        let safe = matches!(
            preflight_read(&tx),
            Ok(Preflight::LatchAbsent) | Ok(Preflight::LatchOpen)
        ) && state.owner.lock().is_ok_and(|owner| {
            owner.as_ref().is_none_or(|current| {
                current
                    .recheck()
                    .and_then(|()| current.check_identity(&tx))
                    .is_ok()
            })
        });
        if !safe {
            // Transaction::drop ignores a denied rollback in Callback.
            // Refusal must explicitly relinquish the writer under the
            // owner's transaction-control window, just like other errors.
            if let Err(e) = Self::rollback_tx(state, conn, tx) {
                eprintln!("store: forensic refusal rollback failed: {e}");
            }
        } else {
            let out = Store::event(
                &tx,
                Store::DAEMON_STREAM,
                "store_poisoned",
                serde_json::json!({"rolled_back": rolled_back, "state": state_label}),
            );
            match out {
                Ok(()) => {
                    let _ctrl = ControlPhase::enter(state);
                    if let Err(e) = tx.commit() {
                        eprintln!("store: forensic commit failed: {e}");
                    }
                }
                Err(e) => {
                    eprintln!("store: could not record store_poisoned: {e}");
                    if let Err(e) = Self::rollback_tx(state, conn, tx) {
                        eprintln!("store: forensic event rollback failed: {e}");
                    }
                }
            }
        }
        // Commit/rollback errors can leave a transaction outstanding.
        // Reuse is permitted only after the actual connection is clean.
        !matches!(
            Self::verified_rollback(state, conn),
            PoisonRecovery::Unverified
        )
    }

    /// `propose_close` — flip the durable latch (owner lane), authorized
    /// by an [`OwnerMaintenancePermit`]. The permit is consumed one-use
    /// and its `challenge`/`attempt`/`epoch` are bound into the latch row
    /// so a later `witness_commit` must present the *same* permit binding.
    /// A caller cannot mint the owner arm or a permit from selectors. Real
    /// permits retain the private authenticated owner channel.
    #[allow(dead_code)]
    pub(super) fn propose_close(
        &self,
        permit: &OwnerMaintenancePermit,
        reason: &str,
    ) -> Result<()> {
        // A Close permit only — a Witness permit cannot propose the latch.
        permit.take(OwnerOp::Close)?;
        // The permit must be bound to THIS store's recorded local
        // identity — a permit minted for another database refuses.
        if permit.database_id() != self.db_identity {
            return Err(Error::rejected(
                "owner-maintenance permit is bound to a different database",
            ));
        }
        // Reject an epoch that cannot fit the latch's INTEGER column —
        // `as i64` would silently wrap a u64 > i64::MAX into a negative.
        let epoch = i64::try_from(permit.epoch)
            .map_err(|_| Error::rejected("owner-maintenance permit epoch overflows the latch"))?;
        // Closure authority is independent of the producer's hosted lease:
        // losing that lease must not prevent an externally authorized owner
        // from closing the producer. A Fence never grants this permit.
        // The external grant is already consumed; ACK loss never permits replay.
        self.sealed_tx(GuardState::OWNER, false, |wtx| {
            // Re-check the deadline + one-use inside the held tx — the
            // DML below must not outlive the permit's authority window.
            if permit.deadline_unix <= super::now() as i64 {
                return Err(Error::rejected(
                    "owner-maintenance permit is past its deadline",
                ));
            }
            permit.recheck(wtx.tx)?;
            wtx.execute_batch(SEAL_SCHEMA)?;
            if permit.grant.is_some() {
                let (closed, epoch, done): (i64, i64, i64) = wtx.query_row(
                    "SELECT closed,epoch,witness_done FROM closure_state WHERE id=1", [],
                    |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
                )?;
                if closed != 0 || epoch != permit.epoch as i64 || done != 0 {
                    return Err(Error::rejected("close permit does not match the current open epoch"));
                }
            }
            // The latch binds challenge + attempt + the exact artifact +
            // epoch — a later witness must present the same binding.
            wtx.execute(
                "INSERT INTO closure_state(id,closed,reason,challenge,attempt,artifact,epoch,witness_done,closed_at)
                 VALUES(1,1,?,?,?,?,?,0,?)
                 ON CONFLICT(id) DO UPDATE SET closed=1,reason=excluded.reason,
                   challenge=excluded.challenge,attempt=excluded.attempt,artifact=excluded.artifact,
                   epoch=excluded.epoch,closed_at=excluded.closed_at
                   WHERE closure_state.closed=0 AND closure_state.witness_done=0",
                rusqlite::params![
                    reason,
                    permit.challenge.as_slice(),
                    permit.attempt.as_str(),
                    permit.artifact.as_str(),
                    epoch,
                    super::now()
                ],
            )?;
            permit.recheck(wtx.tx)?;
            Ok(())
        })
    }

    /// `witness_commit` — the single owner-maintenance write allowed on a
    /// sealed store: one `owner_witness` row + `witness_done=1` in one tx,
    /// authorized by an [`OwnerMaintenancePermit`]. The permit is consumed
    /// one-use and *every* binding — database identity, challenge, close
    /// attempt, artifact identity, epoch and deadline — must equal the
    /// durable latch sealed by `propose_close`; a mismatch refuses before
    /// a single row writes. Authentic permits bind the external incarnation;
    /// only cfg(test) fixtures can use a synthetic permit.
    #[allow(dead_code)]
    pub(super) fn witness_commit(&self, permit: &OwnerMaintenancePermit) -> Result<u64> {
        // A Witness permit only — a Close permit cannot commit a witness.
        permit.take(OwnerOp::Witness)?;
        // The permit must be bound to THIS store's recorded local
        // identity.
        if permit.database_id() != self.db_identity {
            return Err(Error::rejected(
                "owner-maintenance permit is bound to a different database",
            ));
        }
        let epoch = i64::try_from(permit.epoch)
            .map_err(|_| Error::rejected("owner-maintenance permit epoch overflows the latch"))?;
        // The witness is the owner barrier that commits *after* the latch
        // is sealed — it runs `on_sealed` and verifies the latch in `f`.
        // As with close, independent owner authority may complete after a
        // producer lease loss; it cannot authorize further business writes.
        self.sealed_tx(GuardState::OWNER, true, |wtx| {
            // Deadline re-check inside the held tx before any DML.
            if permit.deadline_unix <= super::now() as i64 {
                return Err(Error::rejected(
                    "owner-maintenance permit is past its deadline",
                ));
            }
            permit.recheck(wtx.tx)?;
            let (closed, wdone, schallenge, sattempt, sartifact, sepoch): (
                i64,
                i64,
                Vec<u8>,
                String,
                Option<String>,
                i64,
            ) = wtx
                .query_row(
                    "SELECT closed,witness_done,challenge,attempt,artifact,epoch FROM closure_state WHERE id=1",
                    [],
                    |r| {
                        Ok((
                            r.get(0)?,
                            r.get(1)?,
                            r.get(2)?,
                            r.get(3)?,
                            r.get(4)?,
                            r.get(5)?,
                        ))
                    },
                )
                .map_err(|_| Error::rejected("no sealed latch for the witness"))?;
            if closed != 1 {
                return Err(Error::rejected("store is not sealed"));
            }
            if wdone != 0 {
                return Err(Error::rejected("owner witness already committed"));
            }
            // Every permit binding must equal the sealed latch —
            // challenge, close attempt, the exact artifact AND the epoch.
            // A witness for a different binding than the one that sealed
            // refuses.
            if schallenge != permit.challenge
                || sattempt != permit.attempt
                || sartifact.as_deref() != Some(permit.artifact.as_str())
                || sepoch != epoch
            {
                return Err(Error::rejected(
                    "witness permit does not match the sealed latch",
                ));
            }
            let schemas: Vec<i64> = wtx.query_vec("SELECT version FROM schema_version", [], |r| r.get(0))?;
            let [db_schema] = schemas.as_slice() else {
                return Err(Error::rejected("owner witness requires one actual schema version"));
            };
            if !(1..=PROTECTED_SCHEMA_MAX).contains(db_schema) {
                return Err(Error::rejected("owner witness database schema is unsupported"));
            }
            if *db_schema >= 45 {
                let media_tables: i64 = wtx.query_row(
                    "SELECT COUNT(*) FROM sqlite_master WHERE type='table' AND name IN ('app_media_assets','app_media_publish_requests','app_media_asset_origins')",
                    [],
                    |r| r.get(0),
                )?;
                if media_tables != 3 {
                    return Err(Error::rejected("owner witness database schema is unsupported"));
                }
            }
            if *db_schema >= 48 {
                let bootstrap_columns: i64 = wtx.query_row(
                    "SELECT COUNT(*) FROM pragma_table_info('assistants') WHERE name IN ('bootstrap_state','bootstrap_template_version','bootstrap_revision')",
                    [],
                    |r| r.get(0),
                )?;
                if bootstrap_columns != 3 {
                    return Err(Error::rejected("owner witness database schema is unsupported"));
                }
            }
            if *db_schema >= 50 {
                let lineage_tables: i64 = wtx.query_row(
                    "SELECT COUNT(*) FROM sqlite_master WHERE type='table' AND name='app_media_lineage'",
                    [], |row| row.get(0),
                )?;
                if lineage_tables != 1 {
                    return Err(Error::rejected("owner witness database schema is unsupported"));
                }
            }
            if *db_schema >= 51 {
                let fetch_tables: i64 = wtx.query_row(
                    "SELECT COUNT(*) FROM sqlite_master WHERE type='table' AND name='app_run_artifact_fetches'",
                    [],
                    |row| row.get(0),
                )?;
                if fetch_tables != 1 {
                    return Err(Error::rejected("owner witness database schema is unsupported"));
                }
            }
            if *db_schema >= 52 {
                let settings_tables: i64 = wtx.query_row(
                    "SELECT COUNT(*) FROM sqlite_master WHERE type='table' AND name='settings_authority'",
                    [],
                    |row| row.get(0),
                )?;
                if settings_tables != 1 {
                    return Err(Error::rejected("owner witness database schema is unsupported"));
                }
            }
            if *db_schema >= 57 {
                // The v57 migration creates exactly these four cloud-agent
                // tables: a hand-made 57 database without them is not the
                // schema this witness accepts.
                let cloud_tables: i64 = wtx.query_row(
                    "SELECT COUNT(*) FROM sqlite_master WHERE type='table' AND name IN ('cloud_agents','cloud_agent_sources','cloud_agent_sessions','cloud_agent_operations')",
                    [],
                    |row| row.get(0),
                )?;
                if cloud_tables != 4 {
                    return Err(Error::rejected("owner witness database schema is unsupported"));
                }
                // The v57 operation receipt carries both admission witnesses:
                // the consent lineage it was admitted under and the durable
                // submission claim. A v57 database without them is not the
                // schema this witness accepts.
                let cloud_columns: i64 = wtx.query_row(
                    "SELECT COUNT(*) FROM pragma_table_info('cloud_agent_operations') WHERE name IN ('grant_admitted_at','claimed_at')",
                    [],
                    |row| row.get(0),
                )?;
                if cloud_columns != 2 {
                    return Err(Error::rejected("owner witness database schema is unsupported"));
                }
            }
            if *db_schema >= 58 {
                // v58 is the automatic-update preference only. A database
                // stamped 58 without that table and its two columns is not
                // the schema this witness accepts.
                let preference_tables: i64 = wtx.query_row(
                    "SELECT COUNT(*) FROM sqlite_master WHERE type='table' AND name='app_update_preferences'",
                    [],
                    |row| row.get(0),
                )?;
                if preference_tables != 1 {
                    return Err(Error::rejected("owner witness database schema is unsupported"));
                }
                let preference_columns: i64 = wtx.query_row(
                    "SELECT COUNT(*) FROM pragma_table_info('app_update_preferences') WHERE name IN ('install_id','automatic')",
                    [],
                    |row| row.get(0),
                )?;
                if preference_columns != 2 {
                    return Err(Error::rejected("owner witness database schema is unsupported"));
                }
            }
            if *db_schema >= 59 {
                // v59 is the operator disposition and the one selected
                // ticket. A hand-made 59 database without both tables is
                // not the schema this witness accepts.
                let decision_tables: i64 = wtx.query_row(
                    "SELECT COUNT(*) FROM sqlite_master WHERE type='table' AND name IN ('app_run_dispositions','app_run_tickets')",
                    [],
                    |row| row.get(0),
                )?;
                if decision_tables != 2 {
                    return Err(Error::rejected("owner witness database schema is unsupported"));
                }
            }
            if *db_schema >= 63 {
                // v63 adds only the endpoint registry. A hand-made 63
                // database without it is not the schema this witness accepts.
                let endpoint_tables: i64 = wtx.query_row(
                    "SELECT COUNT(*) FROM sqlite_master WHERE type='table' AND name='agent_endpoints'",
                    [],
                    |row| row.get(0),
                )?;
                if endpoint_tables != 1 {
                    return Err(Error::rejected("owner witness database schema is unsupported"));
                }
            }
            wtx.execute(
                "INSERT INTO owner_witness(challenge,attempt,artifact_identity,epoch,db_schema,committed_at)
                 VALUES(?,?,?,?,?,?)",
                rusqlite::params![
                    permit.challenge.as_slice(),
                    permit.attempt.as_str(),
                    permit.artifact.as_str(),
                    epoch,
                    db_schema,
                    super::now()
                ],
            )?;
            let seq = wtx.query_row("SELECT last_insert_rowid()", [], |r| r.get::<_, i64>(0))?;
            if permit.grant.is_some() && !(1..=owner::MAX_OWNER_INTEGER).contains(&seq) {
                return Err(Error::rejected("owner witness sequence cannot cross the external exact-integer boundary"));
            }
            wtx.execute("UPDATE closure_state SET witness_done=1 WHERE id=1", [])?;
            if permit.grant.is_some() && wtx.execute(
                "INSERT INTO store_witness_capture(witness_seq,business_highwater,captured_at)
                 SELECT ?1,sequence,?2 FROM store_business_highwater WHERE id=1
                   AND sequence>=0 AND sequence<=9007199254740991",
                rusqlite::params![seq, super::now()],
            )? != 1 {
                return Err(Error::rejected("witness has no exact business highwater"));
            }
            permit.recheck(wtx.tx)?;
            Ok(seq as u64)
        })
    }
}

#[cfg(test)]
mod tests;
