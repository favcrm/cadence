//! Host-managed per-installation app record files (CAD-753).
//!
//! Each installation owns one physical SQLite file,
//! `<state_dir>/app-records/<install_id>.sqlite3`. Contexts share
//! their installation's file; rows are scoped by `(context_id, id)`
//! inside it. Core Cadence keeps the catalog, caller identity,
//! grants, run and effect state — record data and history never land
//! in core SQLite or the tracker Git tree.
//!
//! App code, frames, chat and workers never see a path or SQL — only
//! the typed operator actions in `daemon::app_records_rpc` open these
//! files, after proving the operator connection, the installation and
//! (for writes) the live context. The daemon coordinates with core
//! without a cross-file transaction: the context proof is checked on
//! core first, then the record write commits entirely inside the
//! installation file. Backup/export of the record directory is
//! follow-up CAD-753-F2; initialization here is recoverable (missing
//! files are created, corrupt or foreign files are refused, never
//! deleted).

mod assistant;
mod csv;
#[cfg(test)]
mod open_tests;
mod profile;
mod records;
mod schema;

pub use assistant::{AssistantOperationUpdate, AssistantPermissionWrite};
#[cfg(test)]
pub(crate) use csv::{capacity_split, refusal_reason};
pub use csv::{csv_decisions_digest, CsvAction, CsvDecision, CSV_ROWS_MAX, CSV_TEXT_BYTES};
pub use profile::{
    display_name_valid, email_shape_valid, phone_shape_valid, record_actor_valid,
    source_shape_valid, tag_valid, ConsentMethod, ConsentProvenance, ConsentState, CustomerConsent,
    CustomerProfile, ProfileRefused, CONSENT_NOTE_MAX,
};
pub use schema::record_db_path;
#[cfg(test)]
use schema::{busy_or, is_contention, is_lost_init, is_transient_open_error};

use super::*;

pub const RECORDS_DIR: &str = "app-records";
/// Schema version of each per-installation record file. Backup manifests
/// bind this per file; restore refuses a newer version than this binary.
pub const FILE_SCHEMA: i64 = 1;

pub const RECORD_BODY_BYTES: usize = 16 * 1024;
/// The per-context customer ceiling (CAD-1172). The pilot's 100 refused
/// real customer lists — a 340-row import dropped 240 rows at commit.
/// 100_000 fits any SME list while still bounding the workspace database
/// and its snapshots; the CSV preview marks rows beyond the remaining
/// capacity and the commit refusal names the cause.
pub const RECORD_LIMIT: i64 = 100_000;
/// The list page bound — `limit`'s default and maximum. Independent of
/// the record ceiling so one page never returns a whole large context.
pub const RECORD_PAGE_MAX: i64 = 100;
/// A customer note is plain text on the record timeline, never part of
/// the profile digest.
pub const NOTE_BODY_BYTES: usize = 4000;
pub const NOTE_PAGE_MAX: i64 = 50;

/// One installation's record file. Opened per operator action and
/// closed after it — persistence is the file itself, shared through
/// SQLite locking, never daemon memory.
pub struct RecordStore {
    install_id: String,
    conn: Mutex<Connection>,
}

impl RecordStore {
    #[doc(hidden)]
    pub fn install(&self) -> &str {
        &self.install_id
    }

    #[cfg(all(debug_assertions, feature = "test-seam"))]
    #[doc(hidden)]
    pub fn conn(&self) -> MutexGuard<'_, Connection> {
        match self.conn.lock() {
            Ok(guard) => guard,
            Err(poisoned) => {
                let guard = poisoned.into_inner();
                self.conn.clear_poison();
                if !guard.is_autocommit() {
                    let _ = guard.execute_batch("ROLLBACK");
                }
                eprintln!("record store: connection lock poisoned; recovered");
                guard
            }
        }
    }

    #[cfg(not(all(debug_assertions, feature = "test-seam")))]
    pub(crate) fn conn(&self) -> MutexGuard<'_, Connection> {
        match self.conn.lock() {
            Ok(guard) => guard,
            Err(poisoned) => {
                let guard = poisoned.into_inner();
                self.conn.clear_poison();
                if !guard.is_autocommit() {
                    let _ = guard.execute_batch("ROLLBACK");
                }
                eprintln!("record store: connection lock poisoned; recovered");
                guard
            }
        }
    }

    /// One `BEGIN IMMEDIATE` write against this record file: guard held,
    /// `f` runs on the live `Transaction`, commit on `Ok`, rollback on
    /// `Err`/panic (the `Transaction` drops). The record-file DB is a
    /// separate file from `cadence.sqlite3` — it is NOT under `Store`'s
    /// producer seal; this is `RecordStore`'s own write shape, not the
    /// daemon witness.
    pub(crate) fn write_tx<R>(
        &self,
        f: impl FnOnce(&rusqlite::Transaction<'_>) -> Result<R>,
    ) -> Result<R> {
        let conn = self.conn();
        let tx =
            rusqlite::Transaction::new_unchecked(&conn, rusqlite::TransactionBehavior::Immediate)
                .map_err(|e| Error::internal(e.to_string()))?;
        let out = f(&tx)?;
        tx.commit().map_err(|e| Error::internal(e.to_string()))?;
        drop(conn);
        Ok(out)
    }
}
