use std::sync::atomic::Ordering;
use std::sync::Arc;

use rusqlite::hooks::{AuthAction, Authorization};
use rusqlite::Connection;

use super::GuardState;

/// SQLite built-ins the store's business SQL actually uses — enumerated
/// from `src/store/**`. Everything else, and `load_extension`, is denied.
pub(super) const ALLOWED_FUNCTIONS: &[&str] = &[
    "coalesce",
    "ifnull",
    "nullif",
    "count",
    "max",
    "min",
    "sum",
    "total",
    "abs",
    "length",
    "substr",
    "replace",
    "lower",
    "upper",
    "hex",
    "typeof",
    "instr",
    "strftime",
    "datetime",
    "date",
    "time",
    "julianday",
    "unixepoch",
    "round",
    "printf",
    "glob",
    "like",
    "group_concat",
    "json_extract",
    "json_array",
    "json_object",
    "json_array_length",
    "json_type",
    "json_valid",
    "json_quote",
    "json_remove",
    "json_set",
    "json_insert",
    "changes",
    "last_insert_rowid",
    "random",
    "randomblob",
    "trim",
    "ltrim",
    "rtrim",
    "char",
    "unicode",
    "avg",
];

/// Functions that must never be reachable from a business or owner
/// statement — extension-load, filesystem, tokenizer and sqlite-version
/// introspection surface. The Function arm already denies anything not in
/// `ALLOWED_FUNCTIONS`; this list makes the dangerous set explicit so the
/// adversarial test can assert each name is refused.
pub(super) const DENIED_FUNCTIONS: &[&str] = &[
    "load_extension",
    "fts3_tokenizer",
    "fts5_api",
    "readfile",
    "writefile",
    "sqlite_compileoption_get",
    "sqlite_compileoption_used",
    "sqlite_offset",
    "sqlite_source_id",
    "sqlite_version",
    "zipfile",
];

/// PRAGMAs that read schema metadata and legitimately take a table
/// argument — `PRAGMA table_info(x)` is a read, not a mutation. Allowed
/// in the business lane with or without the argument.
const QUERY_PRAGMAS: &[&str] = &[
    "table_info",
    "table_xinfo",
    "index_list",
    "index_info",
    "index_xinfo",
    "foreign_key_list",
    "integrity_check",
    "quick_check",
    "compile_options",
    "data_version",
];

/// PRAGMAs allowed in the business lane ONLY in their argument-free read
/// form (`PRAGMA name` — `pragma_value: None`). A value form is a write
/// (`journal_mode=WAL`, `user_version=9`, `application_id=…`) and must
/// not pass. `wal_checkpoint`, `optimize`, `busy_timeout`, `synchronous`,
/// `foreign_keys=`, `cache_size=` and every other connection-state or
/// mutating pragma are in neither list — a business statement never
/// alters connection state, checkpoints or schema; a checkpoint is an
/// explicit owner-lane operation.
const READ_PRAGMAS: &[&str] = &[
    "journal_mode",
    "user_version",
    "schema_version",
    "page_count",
    "page_size",
    "application_id",
    "database_list",
    "foreign_key_check",
    "busy_timeout",
    "synchronous",
    "foreign_keys",
    "recursive_triggers",
    "cache_size",
    "mmap_size",
    "auto_vacuum",
    "encoding",
    "locking_mode",
    "max_page_count",
    "defer_foreign_keys",
    "query_only",
];

/// The fail-closed SQLite authorizer, installed on every writable
/// `cadence.sqlite3` connection. Fires at PREPARE; combined with the
/// no-escape bounds it makes a prepared write unable to survive the armed
/// window. `Arc<GuardState>` is shared with the `Store`, so the same cells
/// the conn mutex drives feed the callback.
pub(in crate::store) fn install_authorizer(conn: &Connection, state: Arc<GuardState>) {
    conn.set_prepared_statement_cache_capacity(0);
    conn.authorizer(Some(move |ctx: rusqlite::hooks::AuthContext<'_>| {
        let armed = state.arm.load(Ordering::SeqCst);
        let tx_ctrl = state.phase.load(Ordering::SeqCst) == GuardState::TX_CONTROL;
        match ctx.action {
            // Transaction-boundary/savepoint actions are allowed ONLY in
            // the guard's private `TxControl` window — the WriteTxn facade
            // can't reach them, and a business or owner callback that issues
            // `COMMIT`/`BEGIN`/`SAVEPOINT`/`ROLLBACK` while the phase is
            // `Callback` is denied. This is the early-commit / tx-escape
            // denial; the name of a savepoint is never consulted.
            AuthAction::Transaction { .. } | AuthAction::Savepoint { .. } => {
                if tx_ctrl {
                    Authorization::Allow
                } else {
                    Authorization::Deny
                }
            }
            // DDL / attach / schema escape / analysis — owner-maintenance
            // (migrations) only, and only inside the guard's tx-control
            // window; never the business lane.
            AuthAction::CreateIndex { .. }
            | AuthAction::CreateTable { .. }
            | AuthAction::CreateTempIndex { .. }
            | AuthAction::CreateTempTable { .. }
            | AuthAction::CreateTempTrigger { .. }
            | AuthAction::CreateTempView { .. }
            | AuthAction::CreateTrigger { .. }
            | AuthAction::CreateView { .. }
            | AuthAction::DropIndex { .. }
            | AuthAction::DropTable { .. }
            | AuthAction::DropTempIndex { .. }
            | AuthAction::DropTempTable { .. }
            | AuthAction::DropTempTrigger { .. }
            | AuthAction::DropTempView { .. }
            | AuthAction::DropTrigger { .. }
            | AuthAction::DropView { .. }
            | AuthAction::AlterTable { .. }
            | AuthAction::Reindex { .. }
            | AuthAction::Analyze { .. }
            | AuthAction::CreateVtable { .. }
            | AuthAction::DropVtable { .. }
            | AuthAction::Attach { .. }
            | AuthAction::Detach { .. } => {
                // Owner-maintenance only; the owner arm is the authority,
                // not the tx-control phase (which gates BEGIN/COMMIT/
                // SAVEPOINT, not the DML/DDL inside the tx).
                if armed == GuardState::OWNER {
                    Authorization::Allow
                } else {
                    Authorization::Deny
                }
            }
            // The latch/witness rows are owner-maintenance only — a
            // business writer can never un-seal or forge a witness.
            AuthAction::Insert { table_name }
            | AuthAction::Update { table_name, .. }
            | AuthAction::Delete { table_name }
                if table_name == "closure_state"
                    || table_name == "owner_witness"
                    || table_name == "store_incarnation"
                    || table_name == "store_business_highwater"
                    || table_name == "store_witness_capture"
                    || table_name == "schema_version" =>
            {
                if armed == GuardState::OWNER {
                    Authorization::Allow
                } else {
                    Authorization::Deny
                }
            }
            AuthAction::Insert { .. } | AuthAction::Update { .. } | AuthAction::Delete { .. } => {
                if armed == GuardState::DISARMED {
                    Authorization::Deny
                } else {
                    Authorization::Allow
                }
            }
            AuthAction::Pragma {
                pragma_name,
                pragma_value,
            } => {
                // Business lane: only an argument-free read of a named
                // read-pragma passes. `PRAGMA optimize` (value-less but
                // mutating), `wal_checkpoint(TRUNCATE)`, `journal_mode=WAL`,
                // `busy_timeout`, `synchronous`, `foreign_keys=` and every
                // other value/arg form are denied — a business statement
                // never alters connection state, checkpoints or schema.
                // The owner lane may run pragma reads/writes for
                // maintenance (a checkpoint is its explicit operation).
                if armed == GuardState::OWNER
                    || QUERY_PRAGMAS.contains(&pragma_name)
                    || (pragma_value.is_none() && READ_PRAGMAS.contains(&pragma_name))
                {
                    Authorization::Allow
                } else {
                    Authorization::Deny
                }
            }
            AuthAction::Function { function_name } => {
                // Function names arrive in the caller's case; compare
                // case-insensitively. Dangerous extension/load/fs functions
                // are denied in every lane (owner included); the business
                // lane is restricted to the finite allowlist.
                let fname = function_name.to_ascii_lowercase();
                if DENIED_FUNCTIONS.contains(&fname.as_str()) {
                    Authorization::Deny
                } else if armed == GuardState::OWNER || ALLOWED_FUNCTIONS.contains(&fname.as_str())
                {
                    Authorization::Allow
                } else {
                    Authorization::Deny
                }
            }
            // Explicitly safe read actions — nothing else falls through.
            AuthAction::Read { .. } | AuthAction::Select | AuthAction::Recursive => {
                Authorization::Allow
            }
            // Deny-default: any current or future AuthAction variant not
            // named above is refused.
            _ => Authorization::Deny,
        }
    }));
}
