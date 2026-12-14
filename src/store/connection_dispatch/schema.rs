use super::super::{StoreConn, WriteTxn};
use crate::error::{Error, Result};
use cadence_core::connection_dispatch::canonical::{exact_byte_digest, material_digest_for_domain};
use cadence_core::connection_dispatch::dto::DispatchError;
use cadence_core::connection_dispatch::ledger::{
    extend_ledger_v1, genesis_ledger_head_v1, LedgerHeadV1, LedgerMutationKindV1, LedgerMutationV1,
    LedgerRecordV1,
};
use cadence_core::connection_dispatch::primitives::{Counter, Digest, Revision};
use rusqlite::types::ValueRef;
use rusqlite::Connection;
use rusqlite::OptionalExtension;
use serde_json::{json, Map, Value};

/// The additive schema for the native protected authority. Folded into the
/// single forward `schema_version=57` step together with the credential-entry
/// tables; every statement is idempotent so a half-applied migration
/// converges on reopen.
pub(in crate::store) const SCHEMA_V57: &str = r#"
CREATE TABLE IF NOT EXISTS connection_dispatch_config(
 singleton INTEGER PRIMARY KEY CHECK(singleton=1),
 enabled INTEGER NOT NULL DEFAULT 0 CHECK(enabled IN(0,1)),
 ever_enabled INTEGER NOT NULL DEFAULT 0 CHECK(ever_enabled IN(0,1)),
 fenced INTEGER NOT NULL DEFAULT 0 CHECK(fenced IN(0,1)),
 protection_required INTEGER NOT NULL DEFAULT 0 CHECK(protection_required IN(0,1)),
 limits_json TEXT NOT NULL DEFAULT '{}',
 policy_digest TEXT NOT NULL DEFAULT '',
 CHECK(enabled=0 OR ever_enabled=1));
INSERT OR IGNORE INTO connection_dispatch_config(singleton) VALUES(1);
CREATE TRIGGER IF NOT EXISTS connection_config_no_reset
 BEFORE UPDATE OF ever_enabled,protection_required ON connection_dispatch_config
 WHEN (OLD.ever_enabled=1 AND NEW.ever_enabled<>1)
   OR (OLD.protection_required=1 AND NEW.protection_required<>1)
 BEGIN SELECT RAISE(ABORT,'protected history cannot be reset'); END;
CREATE TRIGGER IF NOT EXISTS connection_config_no_delete
 BEFORE DELETE ON connection_dispatch_config
 WHEN OLD.ever_enabled=1 OR OLD.protection_required=1
 BEGIN SELECT RAISE(ABORT,'protected history cannot be deleted'); END;
CREATE TABLE IF NOT EXISTS connection_operation_policies(
 connection_id TEXT PRIMARY KEY,
 credential_revision INTEGER NOT NULL CHECK(typeof(credential_revision)='integer' AND credential_revision>0),
 policy_revision INTEGER NOT NULL CHECK(typeof(policy_revision)='integer' AND policy_revision>0),
 policy_digest TEXT NOT NULL,
 policy_json TEXT NOT NULL,
 state TEXT NOT NULL CHECK(state IN('active','revoked')));
CREATE TABLE IF NOT EXISTS connection_manifests(
 manifest_id TEXT PRIMARY KEY,
 revision INTEGER NOT NULL CHECK(typeof(revision)='integer' AND revision>0),
 policy_digest TEXT NOT NULL,
 material_digest TEXT NOT NULL,
 manifest_json TEXT NOT NULL,
 state TEXT NOT NULL CHECK(state IN('approved','revoked')));
CREATE TRIGGER IF NOT EXISTS connection_manifest_immutable
 BEFORE UPDATE OF manifest_id,revision,policy_digest,material_digest,manifest_json ON connection_manifests
 BEGIN SELECT RAISE(ABORT,'approved manifest material is immutable'); END;
CREATE TABLE IF NOT EXISTS connection_send_approvals(
 approval_id TEXT PRIMARY KEY,
 principal_key TEXT NOT NULL,
 connection_id TEXT NOT NULL,
 credential_revision INTEGER NOT NULL CHECK(typeof(credential_revision)='integer' AND credential_revision>0),
 authorization_revision INTEGER NOT NULL CHECK(typeof(authorization_revision)='integer' AND authorization_revision>0),
 source_id TEXT NOT NULL,
 source_digest TEXT NOT NULL,
 recipient TEXT NOT NULL,
 body BLOB NOT NULL,
 approval_json TEXT NOT NULL,
 consumed_dispatch_id TEXT UNIQUE);
CREATE TRIGGER IF NOT EXISTS connection_approval_immutable
 BEFORE UPDATE OF approval_id,principal_key,connection_id,credential_revision,
 authorization_revision,source_id,source_digest,approval_json ON connection_send_approvals
 BEGIN SELECT RAISE(ABORT,'approved material is immutable'); END;
CREATE TRIGGER IF NOT EXISTS connection_approval_once
 BEFORE UPDATE OF consumed_dispatch_id ON connection_send_approvals
 WHEN OLD.consumed_dispatch_id IS NOT NULL AND NEW.consumed_dispatch_id IS NOT OLD.consumed_dispatch_id
 BEGIN SELECT RAISE(ABORT,'approval already consumed'); END;
CREATE TABLE IF NOT EXISTS connection_model_quotes(
 quote_id TEXT PRIMARY KEY,
 connection_id TEXT NOT NULL,
 credential_revision INTEGER NOT NULL CHECK(typeof(credential_revision)='integer' AND credential_revision>0),
 authorization_revision INTEGER NOT NULL CHECK(typeof(authorization_revision)='integer' AND authorization_revision>0),
 principal_key TEXT NOT NULL,
 process_activation TEXT NOT NULL,
 quote_digest TEXT NOT NULL,
 quote_json TEXT NOT NULL,
 observed_ms INTEGER NOT NULL CHECK(typeof(observed_ms)='integer' AND observed_ms>=0),
 expires_ms INTEGER NOT NULL CHECK(typeof(expires_ms)='integer' AND expires_ms>observed_ms));
CREATE INDEX IF NOT EXISTS connection_quotes_expiry ON connection_model_quotes(expires_ms);
CREATE TABLE IF NOT EXISTS connection_snapshots(
 snapshot_id TEXT PRIMARY KEY,
 workspace_id TEXT NOT NULL,
 custody_domain TEXT NOT NULL CHECK(custody_domain IN('local','hosted')),
 agent_uid TEXT NOT NULL,
 session_binding_id TEXT NOT NULL,
 runtime_generation INTEGER NOT NULL CHECK(typeof(runtime_generation)='integer' AND runtime_generation>0),
 authorization_revision INTEGER NOT NULL CHECK(typeof(authorization_revision)='integer' AND authorization_revision>0),
 manifest_id TEXT NOT NULL,
 manifest_revision INTEGER NOT NULL CHECK(typeof(manifest_revision)='integer' AND manifest_revision>0),
 manifest_digest TEXT NOT NULL,
 policy_digest TEXT NOT NULL,
 observed_registry_digest TEXT NOT NULL,
 enrollment_id TEXT NOT NULL,
 snapshot_json TEXT NOT NULL,
 issued_ms INTEGER NOT NULL CHECK(typeof(issued_ms)='integer' AND issued_ms>=0),
 expires_ms INTEGER NOT NULL CHECK(typeof(expires_ms)='integer' AND expires_ms>issued_ms));
CREATE INDEX IF NOT EXISTS connection_snapshots_agent ON connection_snapshots(agent_uid,issued_ms);
CREATE TRIGGER IF NOT EXISTS connection_snapshot_immutable
 BEFORE UPDATE ON connection_snapshots
 BEGIN SELECT RAISE(ABORT,'issued snapshot material is immutable'); END;
CREATE TRIGGER IF NOT EXISTS connection_snapshot_no_delete
 BEFORE DELETE ON connection_snapshots
 BEGIN SELECT RAISE(ABORT,'issued snapshot history is retained'); END;
CREATE TABLE IF NOT EXISTS connection_loaded_receipts(
 loaded_receipt_id TEXT PRIMARY KEY,
 snapshot_id TEXT NOT NULL,
 workspace_id TEXT NOT NULL,
 manifest_digest TEXT NOT NULL,
 observed_registry_digest TEXT NOT NULL,
 runtime_generation INTEGER NOT NULL CHECK(typeof(runtime_generation)='integer' AND runtime_generation>0),
 enrollment_id TEXT NOT NULL,
 receipt_json TEXT NOT NULL,
 issued_ms INTEGER NOT NULL CHECK(typeof(issued_ms)='integer' AND issued_ms>=0),
 expires_ms INTEGER NOT NULL CHECK(typeof(expires_ms)='integer' AND expires_ms>issued_ms));
CREATE INDEX IF NOT EXISTS connection_loaded_receipts_snapshot
 ON connection_loaded_receipts(snapshot_id);
CREATE TRIGGER IF NOT EXISTS connection_receipt_immutable
 BEFORE UPDATE ON connection_loaded_receipts
 BEGIN SELECT RAISE(ABORT,'issued loaded receipt is immutable'); END;
CREATE TRIGGER IF NOT EXISTS connection_receipt_no_delete
 BEFORE DELETE ON connection_loaded_receipts
 BEGIN SELECT RAISE(ABORT,'issued loaded receipt history is retained'); END;
CREATE TABLE IF NOT EXISTS connection_dispatches(
 dispatch_id TEXT PRIMARY KEY,
 request_id TEXT NOT NULL,
 workspace_id TEXT NOT NULL,
 custody_domain TEXT NOT NULL CHECK(custody_domain IN('local','hosted')),
 principal_key TEXT NOT NULL,
 agent_uid TEXT,
 connection_id TEXT NOT NULL,
 credential_revision INTEGER NOT NULL CHECK(typeof(credential_revision)='integer' AND credential_revision>0),
 authorization_revision INTEGER NOT NULL CHECK(typeof(authorization_revision)='integer' AND authorization_revision>0),
 idempotency_key TEXT NOT NULL,
 idempotency_digest TEXT NOT NULL,
 payload_digest TEXT NOT NULL,
 body_digest TEXT NOT NULL,
 destination_digest TEXT NOT NULL,
 commitment_digest TEXT NOT NULL,
 commit_json TEXT NOT NULL,
 committed_ms INTEGER NOT NULL CHECK(typeof(committed_ms)='integer' AND committed_ms>=0),
 reserved_micros INTEGER NOT NULL CHECK(typeof(reserved_micros)='integer' AND reserved_micros>=0),
 state TEXT NOT NULL CHECK(state IN('committed','done','refused','unknown','overrun')),
 actual_micros INTEGER CHECK(actual_micros IS NULL OR (typeof(actual_micros)='integer' AND actual_micros>=0)),
 usage_json TEXT,
 result_json TEXT,
 error_code TEXT,
 receipt_json TEXT,
 settled_ms INTEGER CHECK(settled_ms IS NULL OR (typeof(settled_ms)='integer' AND settled_ms>=0)),
 UNIQUE(workspace_id,custody_domain,principal_key,idempotency_key));
CREATE INDEX IF NOT EXISTS connection_dispatch_principal ON connection_dispatches(principal_key,committed_ms);
CREATE INDEX IF NOT EXISTS connection_dispatch_account ON connection_dispatches(connection_id,committed_ms);
CREATE INDEX IF NOT EXISTS connection_dispatch_workspace ON connection_dispatches(workspace_id,committed_ms);
CREATE INDEX IF NOT EXISTS connection_dispatch_time ON connection_dispatches(committed_ms);
CREATE TRIGGER IF NOT EXISTS connection_dispatch_immutable
 BEFORE UPDATE OF dispatch_id,request_id,workspace_id,custody_domain,principal_key,
 agent_uid,connection_id,credential_revision,authorization_revision,idempotency_key,
 idempotency_digest,payload_digest,body_digest,destination_digest,commitment_digest,
 commit_json,committed_ms,reserved_micros ON connection_dispatches
 BEGIN SELECT RAISE(ABORT,'dispatch binding is immutable'); END;
CREATE TRIGGER IF NOT EXISTS connection_dispatch_no_delete
 BEFORE DELETE ON connection_dispatches
 BEGIN SELECT RAISE(ABORT,'dispatch history is retained'); END;
CREATE TABLE IF NOT EXISTS connection_ledger(
 sequence INTEGER PRIMARY KEY CHECK(typeof(sequence)='integer' AND sequence>0),
 database_epoch INTEGER NOT NULL CHECK(typeof(database_epoch)='integer' AND database_epoch>0),
 digest TEXT NOT NULL UNIQUE,
 record_json TEXT NOT NULL);
CREATE TRIGGER IF NOT EXISTS connection_ledger_no_update
 BEFORE UPDATE ON connection_ledger BEGIN SELECT RAISE(ABORT,'ledger is immutable'); END;
CREATE TRIGGER IF NOT EXISTS connection_ledger_no_delete
 BEFORE DELETE ON connection_ledger BEGIN SELECT RAISE(ABORT,'ledger history is retained'); END;
CREATE TABLE IF NOT EXISTS connection_authority_changes(
 id INTEGER PRIMARY KEY AUTOINCREMENT,
 table_name TEXT NOT NULL,
 key_json TEXT NOT NULL);
CREATE TABLE IF NOT EXISTS connection_authority_rows(
 table_name TEXT NOT NULL,
 key_json TEXT NOT NULL,
 digest TEXT NOT NULL,
 PRIMARY KEY(table_name,key_json));
"#;

/// One watched table: the primary-key columns that identify a row, and the
/// *authorizing* columns whose change invalidates an admission. Execution
/// progress, timestamps and provider results are deliberately absent: a row
/// that only recorded progress must not invalidate the commitment it belongs
/// to.
struct Watch {
    table: &'static str,
    keys: &'static [&'static str],
    fields: &'static [&'static str],
}

const WATCHES: &[Watch] = &[
    Watch {
        table: "platform_credentials",
        keys: &["platform", "account"],
        fields: &[
            "connection_id",
            "credential_revision",
            "custody",
            "scopes",
            "exchange",
            "fingerprint",
        ],
    },
    Watch {
        table: "platform_grants",
        keys: &["agent", "platform", "account"],
        fields: &["agent_uid", "scopes"],
    },
    Watch {
        table: "app_grants",
        keys: &["app", "agent", "platform", "account"],
        fields: &["agent_uid", "scopes", "install_id"],
    },
    Watch {
        table: "platform_defaults",
        keys: &["project", "platform"],
        fields: &["account"],
    },
    Watch {
        table: "settings_authority",
        keys: &["id"],
        fields: &["pi", "profiles", "legacy_imported"],
    },
    Watch {
        table: "model_defaults",
        keys: &["id"],
        fields: &["document"],
    },
    Watch {
        table: "agents",
        keys: &["alias"],
        fields: &[
            "uid",
            "provider",
            "endpoint_kind",
            "role",
            "team_role",
            "session_id",
            "model",
            "params",
            "generation",
            "enabled",
            "archived_at",
        ],
    },
    Watch {
        table: "crm_smtp_links",
        keys: &["install_id", "context_id"],
        fields: &[
            "connection_id",
            "auth_revision",
            "link_revision",
            "state",
            "digest",
            "request_id",
        ],
    },
    Watch {
        table: "app_bindings",
        keys: &["id"],
        fields: &[
            "install_id",
            "context_id",
            "scope_key",
            "slot",
            "revision",
            "state",
            "config",
            "digest",
            "request_id",
        ],
    },
    Watch {
        table: "platform_effects",
        keys: &["effect_id"],
        fields: &[
            "authorization_kind",
            "decision",
            "source_name",
            "source_hash",
            "input",
            "scopes",
            "connection_operation_binding",
        ],
    },
    Watch {
        table: "connection_dispatch_config",
        keys: &["singleton"],
        fields: &[
            "enabled",
            "ever_enabled",
            "fenced",
            "protection_required",
            "limits_json",
            "policy_digest",
        ],
    },
    Watch {
        table: "connection_operation_policies",
        keys: &["connection_id"],
        fields: &[
            "credential_revision",
            "policy_revision",
            "policy_digest",
            "policy_json",
            "state",
        ],
    },
    Watch {
        table: "connection_manifests",
        keys: &["manifest_id"],
        fields: &[
            "revision",
            "policy_digest",
            "material_digest",
            "manifest_json",
            "state",
        ],
    },
    Watch {
        table: "native_model_sources",
        keys: &["workspace_id", "source_id"],
        fields: &[
            "revision",
            "state",
            "origin",
            "origin_kind",
            "account",
            "vault_reference",
            "key_id",
            "catalog_revision",
            "model_uid_map",
        ],
    },
    Watch {
        table: "native_model_source_history",
        keys: &["source_id", "seq"],
        fields: &["revision", "action"],
    },
    Watch {
        table: "native_model_tasks",
        keys: &["durable_task_id"],
        fields: &["state", "fenced_ms"],
    },
    Watch {
        table: "native_model_configurations",
        keys: &["configuration_id"],
        fields: &[
            "revision",
            "model",
            "model_uid",
            "effort",
            "source_id",
            "source_revision",
            "runtime_generation",
            "snapshot_id",
            "loaded_receipt_id",
        ],
    },
    Watch {
        table: "native_model_requests",
        keys: &["request_id"],
        fields: &[
            "state",
            "input_digest",
            "committed_ms",
            "settled_ms",
            "auth_requests",
            "inference_requests",
        ],
    },
    // Approval-stream decision rows are authority, not progress: an
    // `app_approved` record (including its `revoked` invalidation) authorizes
    // app-plan use and grant reconciliation. Only the authorizing kinds queued
    // by [`install_authorizing_event_trigger`] are journaled; this entry only
    // supplies the digest shape for them. A generic trigger on `events` would
    // journal every ordinary progress event, which is deliberately excluded.
    Watch {
        table: "events",
        keys: &["seq"],
        fields: &["alias", "kind", "payload"],
    },
];

/// Current wall-clock epoch milliseconds.
#[doc(hidden)]
pub fn now_ms() -> Result<i64> {
    let elapsed = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_err(|_| Error::internal("the system clock is ahead of the epoch"))?;
    i64::try_from(elapsed.as_millis()).map_err(|_| Error::internal("the clock is out of range"))
}

pub(super) fn refused() -> Error {
    Error::invalid(
        "storage_unavailable",
        "protected authority journal is unavailable",
    )
}

pub(super) fn int_refusal() -> Error {
    Error::invalid(
        "storage_unavailable",
        "protected authority state is not readable",
    )
}

/// Preserve the caller-retryable classification of a SQLite failure instead
/// of flattening every error into one opaque storage fault. A writer that
/// lost the race for the write lock is [`Error::busy`]; anything else is a
/// standing storage refusal.
pub(super) fn sql_error(err: rusqlite::Error) -> Error {
    match &err {
        rusqlite::Error::SqliteFailure(code, _)
            if code.code == rusqlite::ErrorCode::DatabaseBusy
                || code.code == rusqlite::ErrorCode::DatabaseLocked =>
        {
            Error::busy_coded("store_busy", "the protected authority writer is busy")
        }
        _ => Error::invalid(
            "storage_unavailable",
            "protected authority storage refused the operation",
        ),
    }
}

pub(super) fn coded(err: DispatchError) -> Error {
    Error::invalid(err.code_str(), err.message)
}

fn columns(conn: &Connection, table: &str) -> Result<Vec<String>> {
    let mut stmt = conn.prepare(&format!("PRAGMA table_info({table})"))?;
    let rows = stmt.query_map([], |row| row.get(1))?;
    rows.collect::<rusqlite::Result<Vec<_>>>()
        .map_err(sql_error)
}

fn has_column(conn: &Connection, table: &str, column: &str) -> Result<bool> {
    Ok(columns(conn, table)?.iter().any(|name| name == column))
}

/// Forward schema 57 for the native protected authority. Runs inside the one
/// legacy-migration transaction; request handlers never execute DDL.
pub(in crate::store) fn migrate_v60(conn: &Connection) -> Result<()> {
    for (name, definition) in [
        (
            "authorization_revision",
            "authorization_revision INTEGER NOT NULL DEFAULT 1 CHECK(typeof(authorization_revision)='integer' AND authorization_revision>0)",
        ),
        (
            "admission_clock_ms",
            "admission_clock_ms INTEGER NOT NULL DEFAULT 0 CHECK(typeof(admission_clock_ms)='integer' AND admission_clock_ms>=0)",
        ),
        (
            "database_epoch",
            "database_epoch INTEGER NOT NULL DEFAULT 1 CHECK(typeof(database_epoch)='integer' AND database_epoch>0)",
        ),
        (
            "ledger_sequence",
            "ledger_sequence INTEGER NOT NULL DEFAULT 0 CHECK(typeof(ledger_sequence)='integer' AND ledger_sequence>=0)",
        ),
        ("ledger_digest", "ledger_digest TEXT NOT NULL DEFAULT ''"),
    ] {
        if !has_column(conn, "connection_metadata", name)? {
            conn.execute_batch(&format!(
                "ALTER TABLE connection_metadata ADD COLUMN {definition}"
            ))?;
        }
    }
    for table in ["platform_grants", "app_grants"] {
        if !has_column(conn, table, "agent_uid")? {
            conn.execute_batch(&format!("ALTER TABLE {table} ADD COLUMN agent_uid TEXT"))?;
        }
    }
    if !has_column(conn, "platform_effects", "connection_operation_binding")? {
        conn.execute_batch(
            "ALTER TABLE platform_effects ADD COLUMN connection_operation_binding TEXT",
        )?;
    }
    // A half-applied step may already have created the config table without
    // `protection_required`. The new trigger definitions below reference that
    // column, so converge it BEFORE the batch; drop the two config triggers so
    // a half-applied older definition cannot silently survive.
    if table_exists(conn, "connection_dispatch_config")?
        && !has_column(conn, "connection_dispatch_config", "protection_required")?
    {
        conn.execute_batch(
            "ALTER TABLE connection_dispatch_config ADD COLUMN \
             protection_required INTEGER NOT NULL DEFAULT 0 \
             CHECK(protection_required IN(0,1))",
        )?;
    }
    conn.execute_batch(
        "DROP TRIGGER IF EXISTS connection_config_no_reset; \
         DROP TRIGGER IF EXISTS connection_config_no_delete;",
    )?;
    conn.execute_batch(SCHEMA_V57)?;
    conn.execute_batch(super::super::credential_requests::SCHEMA)?;
    conn.execute_batch(super::super::native_model_turn::SCHEMA_V57)?;
    let epoch = Revision::new(1).map_err(|_| refused())?;
    let genesis = genesis_ledger_head_v1(epoch);
    conn.execute(
        "UPDATE connection_metadata SET ledger_digest=?1 \
         WHERE singleton=1 AND ledger_sequence=0 AND ledger_digest=''",
        [genesis.digest.as_str()],
    )?;
    for watch in WATCHES {
        // `events` is append-only authority only for the narrow decision
        // kinds; a generic watch would journal every progress event.
        if watch.table == "events" {
            validate_watch(conn, watch)?;
            continue;
        }
        install_watch(conn, watch)?;
    }
    install_authorizing_event_trigger(conn)?;
    Ok(())
}

fn table_exists(conn: &Connection, table: &str) -> Result<bool> {
    let exists: i64 = conn.query_row(
        "SELECT COUNT(*) FROM sqlite_master WHERE type='table' AND name=?1",
        [table],
        |row| row.get(0),
    )?;
    Ok(exists > 0)
}

fn key_sql(watch: &Watch, prefix: &str) -> String {
    let mut parts = Vec::with_capacity(watch.keys.len() * 2);
    for key in watch.keys {
        parts.push(format!("'{key}'"));
        parts.push(format!("{prefix}.{key}"));
    }
    format!("json_object({})", parts.join(","))
}

fn validate_watch(conn: &Connection, watch: &Watch) -> Result<()> {
    for field in watch.keys.iter().chain(watch.fields) {
        if !has_column(conn, watch.table, field)? {
            return Err(refused());
        }
    }
    Ok(())
}

fn install_watch(conn: &Connection, watch: &Watch) -> Result<()> {
    validate_watch(conn, watch)?;
    // Acceptance is gated by the durable selection of protected authority,
    // NOT by execution enablement: first-secret/native-source enrollment and
    // rotation are authorized before dispatch is ever enabled. The selection
    // is monotone and is written only by the authenticated protected boot
    // path (`install_protected_checkpoint`), so an ordinary store keeps its
    // unchanged unprotected behavior.
    let enabled = "EXISTS(SELECT 1 FROM connection_dispatch_config WHERE singleton=1 \
                   AND (ever_enabled=1 OR protection_required=1))";
    // Derived model lifecycle rows still enter the journal and require the
    // owner checkpoint. They do not change the permissions frozen in an issued
    // snapshot: final model admission checks their current state separately.
    // Every source, settings, grant, policy and key input still invalidates it.
    let invalidate_snapshot = match watch.table {
        "native_model_tasks" | "native_model_configurations" | "native_model_requests" => "",
        _ => "UPDATE connection_metadata SET authorization_revision = authorization_revision + 1 WHERE singleton=1;",
    };
    let changed = watch
        .keys
        .iter()
        .chain(watch.fields)
        .map(|field| format!("OLD.{field} IS NOT NEW.{field}"))
        .collect::<Vec<_>>()
        .join(" OR ");
    for (event, prefix) in [("INSERT", "NEW"), ("DELETE", "OLD"), ("UPDATE", "NEW")] {
        let condition = if event == "UPDATE" {
            format!("{enabled} AND ({changed})")
        } else {
            enabled.to_owned()
        };
        let old_key = if event == "UPDATE" {
            format!(
                "INSERT INTO connection_authority_changes(table_name,key_json) VALUES('{}',{});",
                watch.table,
                key_sql(watch, "OLD")
            )
        } else {
            String::new()
        };
        // Drop-then-create so a half-applied earlier definition (same trigger
        // name, different gate) converges instead of being silently kept.
        conn.execute_batch(&format!(
            "DROP TRIGGER IF EXISTS cad1085_{table}_{event}; \
             CREATE TRIGGER cad1085_{table}_{event} AFTER {event} ON {table} WHEN {condition} BEGIN \
             {old_key} INSERT INTO connection_authority_changes(table_name,key_json) VALUES('{table}',{key}); \
             {invalidate_snapshot} END;",
            table = watch.table,
            event = event.to_ascii_lowercase(),
            condition = condition,
            old_key = old_key,
            key = key_sql(watch, prefix),
            invalidate_snapshot = invalidate_snapshot,
        ))?;
    }
    Ok(())
}

/// The ONE narrow event trigger: an approval-stream `app_approved` row (the
/// approval itself and its `revoked` invalidation) authorizes app-plan use and
/// grant reconciliation. Every other event kind is ordinary progress and stays
/// out of the restore journal.
fn install_authorizing_event_trigger(conn: &Connection) -> Result<()> {
    let enabled = "EXISTS(SELECT 1 FROM connection_dispatch_config WHERE singleton=1 \
                   AND (ever_enabled=1 OR protection_required=1))";
    conn.execute_batch(&format!(
        "DROP TRIGGER IF EXISTS cad1085_events_authorizing_insert; \
         CREATE TRIGGER cad1085_events_authorizing_insert AFTER INSERT ON events \
         WHEN NEW.alias='{stream}' AND NEW.kind='{kind}' AND {enabled} BEGIN \
         INSERT INTO connection_authority_changes(table_name,key_json) \
           VALUES('events',json_object('seq',NEW.seq)); \
         UPDATE connection_metadata SET authorization_revision = authorization_revision + 1 WHERE singleton=1; END;",
        stream = super::super::events::APPROVAL_STREAM,
        kind = super::super::events::APP_APPROVED_EVENT,
    ))?;
    Ok(())
}

/// An already pending queue cannot be a prior crashed Store transaction:
/// queue, digest shadows and the ledger record commit atomically. Never bless
/// a foreign partial write — refuse it and let the caller reconcile.
pub(in crate::store) fn require_clean_journal_in(tx: &WriteTxn<'_>) -> Result<()> {
    let dirty = tx
        .query_row_raw(
            "SELECT EXISTS(SELECT 1 FROM connection_authority_changes)",
            [],
            |row| row.get::<_, i64>(0),
        )
        .map_err(sql_error)?;
    if dirty != 0 {
        return Err(Error::invalid(
            "storage_unavailable",
            "the protected authority journal has an unsealed queue",
        ));
    }
    Ok(())
}

pub(in crate::store) fn ledger_head_in(conn: &impl StoreConn) -> Result<LedgerHeadV1> {
    let (sequence, epoch, digest): (i64, i64, String) = conn
        .query_row(
            "SELECT ledger_sequence,database_epoch,ledger_digest FROM connection_metadata WHERE singleton=1",
            [],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
        )
        .map_err(sql_error)?;
    if sequence < 0 || epoch <= 0 {
        return Err(int_refusal());
    }
    // The genesis head is sequence 0 with its epoch-bound canonical digest;
    // only the first record makes the sequence positive.
    let sequence_is_zero = sequence == 0;
    let sequence = if sequence_is_zero {
        Counter::zero()
    } else {
        Counter::new(sequence as u64).map_err(|_| int_refusal())?
    };
    Ok(LedgerHeadV1 {
        sequence,
        database_epoch: Revision::new(epoch as u64).map_err(|_| int_refusal())?,
        digest: if digest.is_empty() && sequence_is_zero {
            genesis_ledger_head_v1(Revision::new(epoch as u64).map_err(|_| int_refusal())?).digest
        } else {
            Digest::try_from(digest).map_err(|_| int_refusal())?
        },
    })
}

fn field_value(row: &rusqlite::Row<'_>, index: usize) -> rusqlite::Result<Value> {
    Ok(match row.get_ref(index)? {
        ValueRef::Null => json!({"type":"null"}),
        ValueRef::Integer(value) => json!({"type":"integer","value":value}),
        // `f64::to_bits` keeps the exact durable value without a decimal
        // formatting dependency or a NaN/Infinity JSON edge.
        ValueRef::Real(value) => json!({"type":"real","bits":format!("{:016x}", value.to_bits())}),
        ValueRef::Text(bytes) => json!({"type":"text","digest":exact_byte_digest(bytes)}),
        ValueRef::Blob(bytes) => json!({"type":"blob","digest":exact_byte_digest(bytes)}),
    })
}

/// Hash exactly the watched authorizing columns of one row. Text and blob
/// values are hashed in place through their borrowed bytes, so a large
/// profile document is never copied just to journal it.
fn row_digest(
    conn: &impl StoreConn,
    watch: &Watch,
    key: &Map<String, Value>,
) -> Result<Option<String>> {
    if key.len() != watch.keys.len() {
        return Err(int_refusal());
    }
    let mut values = Vec::with_capacity(watch.keys.len());
    for column in watch.keys {
        let value = key.get(*column).ok_or_else(int_refusal)?;
        values.push(match value {
            Value::String(value) => rusqlite::types::Value::Text(value.clone()),
            Value::Number(value) => {
                rusqlite::types::Value::Integer(value.as_i64().ok_or_else(int_refusal)?)
            }
            _ => return Err(int_refusal()),
        });
    }
    let predicate = watch
        .keys
        .iter()
        .enumerate()
        .map(|(index, column)| format!("{column}=?{}", index + 1))
        .collect::<Vec<_>>()
        .join(" AND ");
    // Only the authorizing columns are selected: an execution-progress write
    // must never change the digest it inherits from its own commitment.
    let select = watch.fields.join(",");
    let sql = format!("SELECT {select} FROM {} WHERE {predicate}", watch.table);
    let result = conn
        .query_opt(&sql, rusqlite::params_from_iter(values), |row| {
            let mut fields = Map::new();
            for (index, name) in watch.fields.iter().enumerate() {
                fields.insert((*name).to_owned(), field_value(row, index)?);
            }
            Ok(material_digest_for_domain(
                "cadence-protected-authority-row-v1",
                &Value::Object(fields),
            ))
        })
        .map_err(sql_error)?;
    Ok(result)
}

pub(super) fn append_record_in(
    tx: &WriteTxn<'_>,
    head: &LedgerHeadV1,
    kind: LedgerMutationKindV1,
    refs: Vec<Digest>,
) -> Result<LedgerHeadV1> {
    let mutation = LedgerMutationV1 {
        v: 1,
        database_epoch: head.database_epoch,
        kind,
        refs,
    };
    let next = extend_ledger_v1(head, &mutation).map_err(|_| refused())?;
    let record = LedgerRecordV1 {
        v: 1,
        sequence: next.sequence,
        database_epoch: next.database_epoch,
        previous_digest: head.digest.clone(),
        kind: mutation.kind,
        refs: mutation.refs,
        digest: next.digest.clone(),
    };
    tx.execute_raw(
        "INSERT INTO connection_ledger(sequence,database_epoch,digest,record_json) VALUES(?1,?2,?3,?4)",
        rusqlite::params![
            record.sequence.get(),
            record.database_epoch.get(),
            record.digest.as_str(),
            serde_json::to_string(&record).map_err(|_| refused())?,
        ],
    )
    .map_err(sql_error)?;
    tx.execute_raw(
        "UPDATE connection_metadata SET ledger_sequence=?1,ledger_digest=?2 WHERE singleton=1",
        rusqlite::params![next.sequence.get(), next.digest.as_str()],
    )
    .map_err(sql_error)?;
    Ok(next)
}

/// Seal the queued authority changes into ONE aggregate ledger record before
/// the same writer commits. One aggregate ref keeps a checkpoint bounded no
/// matter how many rows changed; the per-row digest shadows stay durable in
/// `connection_authority_rows` so the next change still binds before/after.
pub(in crate::store) fn seal_authority_changes_in(tx: &WriteTxn<'_>) -> Result<LedgerHeadV1> {
    let changed: Vec<(String, String)> = tx.query_map(
        "SELECT DISTINCT table_name,key_json FROM connection_authority_changes \
         ORDER BY table_name,key_json",
        [],
        |row| Ok((row.get(0)?, row.get(1)?)),
    )?;
    let mut head = ledger_head_in(tx)?;
    if changed.is_empty() {
        return Ok(head);
    }
    let mut per_row = Vec::with_capacity(changed.len());
    for (table, key_json) in changed {
        let watch = WATCHES
            .iter()
            .find(|watch| watch.table == table)
            .ok_or_else(refused)?;
        let key: Map<String, Value> = match serde_json::from_str::<Value>(&key_json) {
            Ok(Value::Object(key)) => key,
            _ => return Err(refused()),
        };
        let before: Option<String> = tx
            .query_row_raw(
                "SELECT digest FROM connection_authority_rows WHERE table_name=?1 AND key_json=?2",
                rusqlite::params![table, key_json],
                |row| row.get(0),
            )
            .optional()
            .map_err(sql_error)?;
        let after = row_digest(tx, watch, &key)?;
        let digest = material_digest_for_domain(
            "cadence-protected-authority-change-v1",
            &json!({"table":table,"key":Value::Object(key),"before":before,"after":after}),
        );
        per_row.push(Digest::try_from(digest).map_err(|_| refused())?);
        match after {
            Some(digest) => {
                tx.execute_raw(
                    "INSERT INTO connection_authority_rows(table_name,key_json,digest) VALUES(?1,?2,?3) \
                     ON CONFLICT(table_name,key_json) DO UPDATE SET digest=excluded.digest",
                    rusqlite::params![table, key_json, digest],
                )
                .map_err(sql_error)?;
            }
            None => {
                tx.execute_raw(
                    "DELETE FROM connection_authority_rows WHERE table_name=?1 AND key_json=?2",
                    rusqlite::params![table, key_json],
                )
                .map_err(sql_error)?;
            }
        }
    }
    // Sorted inputs make the aggregate deterministic for the same batch.
    let aggregate = Digest::try_from(material_digest_for_domain(
        "cadence-protected-authority-batch-v1",
        &json!({"v":1,"rows":per_row}),
    ))
    .map_err(|_| refused())?;
    head = append_record_in(
        tx,
        &head,
        LedgerMutationKindV1::Authorization,
        vec![aggregate],
    )?;
    tx.execute_raw("DELETE FROM connection_authority_changes", [])
        .map_err(sql_error)?;
    Ok(head)
}
