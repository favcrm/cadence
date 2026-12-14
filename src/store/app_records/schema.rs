use super::super::*;
use super::{RecordStore, FILE_SCHEMA, RECORDS_DIR};
use rusqlite::params;
use std::os::unix::fs::{DirBuilderExt, PermissionsExt};
use std::path::{Path, PathBuf};

const SCHEMA: &str = "
CREATE TABLE IF NOT EXISTS record_schema(version INTEGER NOT NULL);
INSERT INTO record_schema(version)
  SELECT 0 WHERE NOT EXISTS (SELECT 1 FROM record_schema);
CREATE TABLE IF NOT EXISTS record_identity(
 install_id TEXT PRIMARY KEY, created REAL NOT NULL);
CREATE TABLE IF NOT EXISTS app_records(
 context_id TEXT NOT NULL, id TEXT NOT NULL,
 kind TEXT NOT NULL CHECK(kind IN ('customer')),
 revision INTEGER NOT NULL CHECK(revision>0),
 body TEXT NOT NULL, body_digest TEXT NOT NULL,
 created REAL NOT NULL, updated REAL NOT NULL,
 PRIMARY KEY(context_id, id));
CREATE INDEX IF NOT EXISTS app_records_context ON app_records(context_id);
CREATE TABLE IF NOT EXISTS app_record_revisions(
 context_id TEXT NOT NULL, record_id TEXT NOT NULL,
 revision INTEGER NOT NULL CHECK(revision>0),
 body TEXT NOT NULL, body_digest TEXT NOT NULL,
 actor TEXT NOT NULL, at REAL NOT NULL, human TEXT,
 PRIMARY KEY(context_id, record_id, revision));
CREATE TABLE IF NOT EXISTS app_record_consent_provenance(
 context_id TEXT NOT NULL, record_id TEXT NOT NULL,
 revision INTEGER NOT NULL CHECK(revision>0),
 method TEXT NOT NULL, note TEXT,
 PRIMARY KEY(context_id, record_id, revision));
CREATE TABLE IF NOT EXISTS app_record_notes(
 context_id TEXT NOT NULL, record_id TEXT NOT NULL, note_id TEXT NOT NULL,
 body TEXT NOT NULL, actor TEXT NOT NULL, created REAL NOT NULL,
 deleted_at REAL, deleted_by TEXT,
 PRIMARY KEY(context_id, record_id, note_id));
CREATE INDEX IF NOT EXISTS app_record_notes_record
 ON app_record_notes(context_id, record_id, created);
CREATE TABLE IF NOT EXISTS app_record_csv_imports(
 request_id TEXT PRIMARY KEY, context_id TEXT NOT NULL,
 preview_token TEXT NOT NULL, result TEXT NOT NULL,
 decisions_digest TEXT NOT NULL DEFAULT '',
 state TEXT NOT NULL, at REAL NOT NULL, human TEXT);
CREATE TABLE IF NOT EXISTS app_segments(
 context_id TEXT NOT NULL, id TEXT NOT NULL,
 revision INTEGER NOT NULL CHECK(revision>0),
 name TEXT NOT NULL, definition TEXT NOT NULL, digest TEXT NOT NULL,
 created REAL NOT NULL, updated REAL NOT NULL,
 PRIMARY KEY(context_id, id));
CREATE TABLE IF NOT EXISTS app_segment_revisions(
 context_id TEXT NOT NULL, segment_id TEXT NOT NULL,
 revision INTEGER NOT NULL CHECK(revision>0),
 definition TEXT NOT NULL, digest TEXT NOT NULL,
 actor TEXT NOT NULL, at REAL NOT NULL,
 PRIMARY KEY(context_id, segment_id, revision));
CREATE TABLE IF NOT EXISTS app_exclusions(
 context_id TEXT NOT NULL, id TEXT NOT NULL,
 revision INTEGER NOT NULL CHECK(revision>0),
 name TEXT NOT NULL, member_ids TEXT NOT NULL, digest TEXT NOT NULL,
 created REAL NOT NULL, updated REAL NOT NULL,
 PRIMARY KEY(context_id, id));
CREATE TABLE IF NOT EXISTS app_exclusion_revisions(
 context_id TEXT NOT NULL, list_id TEXT NOT NULL,
 revision INTEGER NOT NULL CHECK(revision>0),
 member_ids TEXT NOT NULL, digest TEXT NOT NULL,
 actor TEXT NOT NULL, at REAL NOT NULL,
 PRIMARY KEY(context_id, list_id, revision));
CREATE TABLE IF NOT EXISTS app_suppressions(
 context_id TEXT NOT NULL, kind TEXT NOT NULL CHECK(kind IN ('email','customer')),
 key TEXT NOT NULL, reason TEXT NOT NULL, at REAL NOT NULL,
 PRIMARY KEY(context_id, kind, key));
CREATE TABLE IF NOT EXISTS app_audience_freezes(
 context_id TEXT NOT NULL, freeze_id TEXT NOT NULL,
 base TEXT NOT NULL, exclusion_list_id TEXT,
 member_ids TEXT NOT NULL, digest TEXT NOT NULL,
 max_recipients INTEGER NOT NULL, pins TEXT NOT NULL,
 created REAL NOT NULL, PRIMARY KEY(context_id, freeze_id));
CREATE TABLE IF NOT EXISTS app_content_docs(
 context_id TEXT NOT NULL, campaign_id TEXT NOT NULL,
 revision INTEGER NOT NULL CHECK(revision>0),
 subject TEXT NOT NULL, preheader TEXT NOT NULL,
 blocks TEXT NOT NULL, content_digest TEXT NOT NULL,
 approval_revision INTEGER, approval_digest TEXT,
 actor TEXT NOT NULL, created REAL NOT NULL, updated REAL NOT NULL,
 html TEXT, text_override TEXT, name TEXT, draft_segment_id TEXT,
 PRIMARY KEY(context_id, campaign_id));
CREATE TABLE IF NOT EXISTS app_content_revisions(
 context_id TEXT NOT NULL, campaign_id TEXT NOT NULL,
 revision INTEGER NOT NULL CHECK(revision>0),
 subject TEXT NOT NULL, preheader TEXT NOT NULL,
 blocks TEXT NOT NULL, content_digest TEXT NOT NULL,
 actor TEXT NOT NULL, origin TEXT NOT NULL CHECK(origin IN ('operator','proposal')),
 proposal_id TEXT, at REAL NOT NULL, html TEXT, text_override TEXT, human TEXT,
 PRIMARY KEY(context_id, campaign_id, revision));
CREATE TABLE IF NOT EXISTS app_content_proposals(
 context_id TEXT NOT NULL, proposal_id TEXT NOT NULL,
 campaign_id TEXT NOT NULL, source_revision INTEGER NOT NULL CHECK(source_revision>=0),
 subject TEXT NOT NULL, preheader TEXT NOT NULL,
 blocks TEXT NOT NULL, content_digest TEXT NOT NULL,
 actor TEXT NOT NULL, origin TEXT NOT NULL CHECK(origin IN ('operator-direct','assistant-receipt')),
 receipt_message TEXT, receipt_agent TEXT, receipt_request TEXT,
 state TEXT NOT NULL CHECK(state IN ('pending','applied','discarded')),
 created REAL NOT NULL, decided REAL,
 PRIMARY KEY(context_id, proposal_id));
CREATE INDEX IF NOT EXISTS app_content_proposals_campaign ON app_content_proposals(context_id,campaign_id);
CREATE UNIQUE INDEX IF NOT EXISTS app_content_proposal_claim ON app_content_proposals(context_id, receipt_message);
CREATE TABLE IF NOT EXISTS app_content_proposal_requests(
 context_id TEXT NOT NULL, request_id TEXT NOT NULL,
 campaign_id TEXT NOT NULL, source_revision INTEGER NOT NULL CHECK(source_revision>=0),
 message_id TEXT NOT NULL,
 state TEXT NOT NULL CHECK(state IN ('open','used')),
 used_by TEXT, created REAL NOT NULL, decided REAL,
 PRIMARY KEY(context_id, request_id));
CREATE TABLE IF NOT EXISTS app_sender_bindings(
 context_id TEXT NOT NULL, binding_id TEXT NOT NULL,
 revision INTEGER NOT NULL CHECK(revision>0),
 sender_name TEXT NOT NULL, sender_address TEXT NOT NULL,
 unsubscribe_base TEXT NOT NULL, connection_id TEXT,
 binding_digest TEXT NOT NULL,
 created REAL NOT NULL, updated REAL NOT NULL,
 PRIMARY KEY(context_id, binding_id));
CREATE TABLE IF NOT EXISTS app_sender_binding_revisions(
 context_id TEXT NOT NULL, binding_id TEXT NOT NULL,
 revision INTEGER NOT NULL CHECK(revision>0),
 sender_name TEXT NOT NULL, sender_address TEXT NOT NULL,
 unsubscribe_base TEXT NOT NULL, connection_id TEXT,
 binding_digest TEXT NOT NULL, actor TEXT NOT NULL, at REAL NOT NULL,
 PRIMARY KEY(context_id, binding_id, revision));
CREATE TABLE IF NOT EXISTS app_works_items(
 context_id TEXT NOT NULL, id TEXT NOT NULL, kind TEXT NOT NULL,
 title TEXT NOT NULL, tags TEXT NOT NULL, owner TEXT NOT NULL,
 revision INTEGER NOT NULL CHECK(revision>0),
 reviewed_revision INTEGER NOT NULL DEFAULT 0 CHECK(reviewed_revision>=0),
 review_status TEXT NOT NULL, pending_revision INTEGER,
 trashed INTEGER NOT NULL DEFAULT 0, updated REAL NOT NULL,
 PRIMARY KEY(context_id, id));
CREATE TABLE IF NOT EXISTS app_works_revisions(
 context_id TEXT NOT NULL, id TEXT NOT NULL, revision INTEGER NOT NULL CHECK(revision>0),
 kind TEXT NOT NULL, title TEXT NOT NULL, content_json TEXT NOT NULL,
 content_digest TEXT NOT NULL, author TEXT NOT NULL, at REAL NOT NULL,
 PRIMARY KEY(context_id, id, revision));
CREATE TABLE IF NOT EXISTS app_works_idempotency(
 context_id TEXT NOT NULL, key TEXT NOT NULL, actor TEXT NOT NULL,
 op TEXT NOT NULL, payload_digest TEXT NOT NULL, result_json TEXT NOT NULL,
 at REAL NOT NULL, PRIMARY KEY(context_id, key));
CREATE TABLE IF NOT EXISTS app_works_audit(
 context_id TEXT NOT NULL, at REAL NOT NULL, actor TEXT NOT NULL,
 on_behalf_of TEXT, action TEXT NOT NULL, id TEXT NOT NULL, revision INTEGER NOT NULL);
CREATE INDEX IF NOT EXISTS app_works_items_updated ON app_works_items(context_id, updated);
CREATE TABLE IF NOT EXISTS app_campaign_test_sends(
 context_id TEXT NOT NULL, campaign_id TEXT NOT NULL,
 content_digest TEXT NOT NULL, link_digest TEXT NOT NULL,
 accepted INTEGER NOT NULL, at REAL NOT NULL,
 PRIMARY KEY(context_id,campaign_id,content_digest,link_digest));
CREATE TABLE IF NOT EXISTS app_campaign_sends(
 context_id TEXT NOT NULL, send_id TEXT NOT NULL,
 campaign_id TEXT NOT NULL, request_id TEXT NOT NULL,
 content_revision INTEGER NOT NULL, content_digest TEXT NOT NULL,
 audience_freeze_id TEXT NOT NULL, audience_digest TEXT NOT NULL,
 connection_id TEXT NOT NULL, auth_revision INTEGER NOT NULL,
 link_revision INTEGER NOT NULL, link_digest TEXT NOT NULL,
 max_recipients INTEGER NOT NULL, send_digest TEXT NOT NULL,
 unsubscribe_origin TEXT NOT NULL,
 state TEXT NOT NULL CHECK(state IN ('prepared','sending','completed','closed')),
 close_reason TEXT, created REAL NOT NULL, updated REAL NOT NULL,
 approved_at REAL,
 PRIMARY KEY(context_id,send_id),
 UNIQUE(context_id,request_id));
CREATE TABLE IF NOT EXISTS app_campaign_deliveries(
 context_id TEXT NOT NULL, send_id TEXT NOT NULL,
 customer_id TEXT NOT NULL, email TEXT NOT NULL,
 idempotency_key TEXT NOT NULL,
 state TEXT NOT NULL CHECK(state IN ('queued','submitting','accepted','failed','uncertain','suppressed','closed')),
 attempts INTEGER NOT NULL DEFAULT 0,
 smtp_code INTEGER, smtp_message TEXT, reason TEXT, resolved_by TEXT,
 updated REAL NOT NULL,
 PRIMARY KEY(context_id,send_id,customer_id),
 UNIQUE(idempotency_key));
CREATE TABLE IF NOT EXISTS app_unsubscribe_tokens(
 token_hash TEXT PRIMARY KEY,
 context_id TEXT NOT NULL, customer_id TEXT NOT NULL, send_id TEXT NOT NULL,
 created REAL NOT NULL);
CREATE TABLE IF NOT EXISTS app_assistant_claims(
 context_id TEXT NOT NULL, message_id TEXT NOT NULL,
 action TEXT NOT NULL, request_id TEXT, payload_digest TEXT NOT NULL,
 agent TEXT NOT NULL,
 created REAL NOT NULL,
 PRIMARY KEY(context_id, message_id));
CREATE TABLE IF NOT EXISTS app_assistant_operations(
 operation_id TEXT PRIMARY KEY, context_id TEXT NOT NULL, action_id TEXT NOT NULL,
 operation_digest TEXT NOT NULL, revision INTEGER NOT NULL CHECK(revision>0),
 status TEXT NOT NULL, payload TEXT NOT NULL, created REAL NOT NULL, updated REAL NOT NULL);
CREATE INDEX IF NOT EXISTS app_assistant_operations_context ON app_assistant_operations(context_id, created);
CREATE TABLE IF NOT EXISTS app_assistant_permissions(
 permission_id TEXT PRIMARY KEY, context_id TEXT NOT NULL, action_id TEXT NOT NULL,
 resource_id TEXT NOT NULL, effect TEXT NOT NULL CHECK(effect IN ('allow','deny')),
 semantics_digest TEXT NOT NULL, revision INTEGER NOT NULL CHECK(revision>0),
 state TEXT NOT NULL CHECK(state IN ('active','revoked')), scope_label TEXT NOT NULL,
 created REAL NOT NULL, updated REAL NOT NULL, sealed_human TEXT,
 UNIQUE(context_id, action_id, resource_id, effect));
CREATE TABLE IF NOT EXISTS app_csv_confirms(
 context_id TEXT NOT NULL, request_id TEXT NOT NULL,
 preview_token TEXT NOT NULL, decisions_digest TEXT NOT NULL,
 csv_text TEXT NOT NULL DEFAULT '', decisions TEXT NOT NULL DEFAULT '',
 nonce TEXT NOT NULL,
 state TEXT NOT NULL CHECK(state IN ('open','used')),
 created REAL NOT NULL, decided REAL,
 PRIMARY KEY(context_id, request_id));
";

/// The record file for an installation. The identifier grammar
/// (`[a-z0-9-]`, no separators) makes traversal impossible by
/// construction; anything else is refused before the path is built.
pub fn record_db_path(state_dir: &Path, install_id: &str) -> Result<PathBuf> {
    crate::proto::identifier(install_id, "installation ID")?;
    Ok(state_dir
        .join(RECORDS_DIR)
        .join(format!("{install_id}.sqlite3")))
}

/// Lock contention at open time, classified by SQLite error code
/// — never by human-readable text. `DatabaseBusy`/`DatabaseLocked`
/// at any first-open point becomes the bounded-retry signal; every
/// other failure keeps its existing immediate refusal.
pub(super) fn is_contention(error: &rusqlite::Error) -> bool {
    matches!(
        error.sqlite_error_code(),
        Some(rusqlite::ffi::ErrorCode::DatabaseBusy | rusqlite::ffi::ErrorCode::DatabaseLocked)
    )
}

/// The bounded-retry signals for `open`, matched exactly. A lost
/// init race, a half-committed file, and coded lock contention may
/// retry; every other refusal (corruption, identity, schema,
/// permissions) fails closed on the first attempt.
pub(super) fn is_transient_open_error(error: &Error) -> bool {
    matches!(
        error.to_string().as_str(),
        "record file initialization diverged"
            | "record file initialization in progress"
            | "record file is busy"
    )
}

/// A lost fresh-init race, classified by typed SQLite extended
/// code: only a PRIMARYKEY violation on the identity insert means
/// a sibling won between our version check and the insert — the
/// identity schema declares install_id TEXT PRIMARY KEY, so a
/// duplicate insert reports SQLITE_CONSTRAINT_PRIMARYKEY (verified
/// against a live duplicate insert, not assumed). Any other
/// failure — including one whose message happens to mention
/// uniqueness — fails closed through the caller's refusal.
pub(super) fn is_lost_init(error: &rusqlite::Error) -> bool {
    error
        .sqlite_error()
        .is_some_and(|detail| detail.extended_code == rusqlite::ffi::SQLITE_CONSTRAINT_PRIMARYKEY)
}

/// Map a rusqlite failure at open time: coded contention becomes
/// the retry signal, everything else keeps its existing refusal.
pub(super) fn busy_or(error: &rusqlite::Error, otherwise: Error) -> Error {
    if is_contention(error) {
        Error::internal("record file is busy")
    } else {
        otherwise
    }
}

/// Fail-closed diagnosis for a foreign, corrupt, downgraded, or
/// never-initialized record file. Shared by every refusal site so
/// the operator-facing text stays identical.
const CORRUPT_RECORD_FILE: &str = "record file is corrupt or foreign; restore the installation backup or remove the file after inspection";

impl RecordStore {
    /// Open (creating and initializing when missing) the
    /// installation's record file. A present file whose schema or
    /// identity row does not match is refused with an explicit
    /// recovery error — user data is never deleted or rewritten.
    pub fn open(state_dir: &Path, install_id: &str) -> Result<Self> {
        // Concurrent first opens race the fresh initialization and
        // SQLite locking. The three transient signals above retry
        // through one single bounded wait (40 x 50ms of sleep here;
        // each attempt's own SQLite busy handler may additionally
        // wait up to BUSY_TIMEOUT under sustained contention). A
        // file still table-less when the wait expires is refused as
        // corrupt — never reported as still initializing. Genuine
        // corruption, identity mismatch, unsupported schema or an
        // unwritable directory never match and refuse immediately.
        let mut attempt = 0;
        loop {
            match Self::open_once(state_dir, install_id) {
                Err(error) if is_transient_open_error(&error) && attempt < 40 => {
                    #[cfg(test)]
                    super::super::wait_probe::waiting();
                    attempt += 1;
                    std::thread::sleep(std::time::Duration::from_millis(50));
                }
                Err(error) if error.to_string() == "record file initialization in progress" => {
                    return Err(Error::rejected(CORRUPT_RECORD_FILE));
                }
                settled => return settled,
            }
        }
    }

    /// Read-only open for inventory commands: a missing record file is
    /// absent social state, not an invitation to create or migrate one.
    pub fn open_readonly(state_dir: &Path, install_id: &str) -> Result<Option<Self>> {
        let path = record_db_path(state_dir, install_id)?;
        match std::fs::metadata(&path) {
            Ok(meta) if meta.is_file() => {}
            Ok(_) => return Err(Error::rejected(CORRUPT_RECORD_FILE)),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
            Err(error) => {
                return Err(Error::internal(format!(
                    "record file cannot be checked: {error}"
                )))
            }
        }
        let conn = Connection::open_with_flags(
            &path,
            rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY | rusqlite::OpenFlags::SQLITE_OPEN_NO_MUTEX,
        )
        .map_err(|_| Error::rejected(CORRUPT_RECORD_FILE))?;
        conn.busy_timeout(BUSY_TIMEOUT)
            .map_err(|e| Error::internal(e.to_string()))?;
        let stored: String = conn
            .query_row("SELECT install_id FROM record_identity", [], |row| {
                row.get(0)
            })
            .map_err(|_| Error::rejected(CORRUPT_RECORD_FILE))?;
        if stored != install_id {
            return Err(Error::rejected(CORRUPT_RECORD_FILE));
        }
        let version: i64 = conn
            .query_row("SELECT version FROM record_schema", [], |row| row.get(0))
            .map_err(|_| Error::rejected(CORRUPT_RECORD_FILE))?;
        if version != FILE_SCHEMA {
            return Err(Error::rejected("record file schema is not current"));
        }
        Ok(Some(Self {
            install_id: install_id.to_owned(),
            conn: Mutex::new(conn),
        }))
    }

    fn open_once(state_dir: &Path, install_id: &str) -> Result<Self> {
        let path = record_db_path(state_dir, install_id)?;
        if let Some(parent) = path.parent() {
            if !parent.is_dir() {
                std::fs::DirBuilder::new()
                    .recursive(true)
                    .mode(0o700)
                    .create(parent)
                    .map_err(|e| {
                        Error::internal(format!("record store directory unavailable: {e}"))
                    })?;
            }
        }
        // A present file whose bytes SQLite cannot read is corruption,
        // not an internal error; a missing file takes the init path.
        // Coded lock contention retries through the single bounded
        // wait in `open`; every other failure refuses immediately.
        let fresh = !path.is_file();
        let conn = Connection::open(&path).map_err(|e| {
            busy_or(
                &e,
                if fresh {
                    Error::internal("record file unavailable".to_string())
                } else {
                    Error::rejected(CORRUPT_RECORD_FILE)
                },
            )
        })?;
        conn.busy_timeout(BUSY_TIMEOUT)
            .map_err(|e| Error::internal(e.to_string()))?;
        #[cfg(test)]
        super::super::wait_probe::configure(&conn).map_err(|e| Error::internal(e.to_string()))?;
        conn.pragma_update(None, "journal_mode", "WAL")
            .map_err(|e| {
                busy_or(
                    &e,
                    if fresh {
                        Error::internal("record file unavailable".to_string())
                    } else {
                        Error::rejected(CORRUPT_RECORD_FILE)
                    },
                )
            })?;
        if fresh {
            let tx = conn
                .unchecked_transaction()
                .map_err(|e| busy_or(&e, Error::internal(e.to_string())))?;
            tx.execute_batch(SCHEMA)
                .map_err(|e| busy_or(&e, Error::internal(e.to_string())))?;
            let version: i64 = tx
                .query_row("SELECT version FROM record_schema", [], |r| r.get(0))
                .map_err(|e| busy_or(&e, Error::internal(e.to_string())))?;
            if version != 0 {
                return Err(Error::internal("record file initialization diverged"));
            }
            tx.execute(
                "INSERT INTO record_identity(install_id, created) VALUES(?, ?)",
                params![install_id, now()],
            )
            .map_err(|e| {
                // A sibling won the fresh initialization between our
                // version check and this insert — classified by the
                // typed UNIQUE extended code, never by message text.
                if is_lost_init(&e) {
                    Error::internal("record file initialization diverged")
                } else {
                    busy_or(&e, Error::internal(e.to_string()))
                }
            })?;
            tx.execute("UPDATE record_schema SET version=?", [FILE_SCHEMA])
                .map_err(|e| busy_or(&e, Error::internal(e.to_string())))?;
            tx.commit()
                .map_err(|e| busy_or(&e, Error::internal(e.to_string())))?;
            std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600))
                .map_err(|e| Error::internal(format!("record file permissions refused: {e}")))?;
        } else {
            // A foreign, downgraded or corrupt file refuses here; the
            // operator recovers explicitly (restore from backup, remove
            // after inspection) — the daemon never heals it in place.
            // Table presence is decided by a typed sqlite_master
            // query — sqlite_master itself always exists in a valid
            // database, so an absent record_schema means a sibling is
            // mid-initialization, never a corrupt read. That returns
            // the in-progress signal for the single bounded wait in
            // `open`; a still-table-less file after the wait refuses
            // as corrupt. Coded contention at any read below rides
            // the same wait; anything else refuses at once.
            let schema_present: bool = match conn.query_row(
                "SELECT count(*) FROM sqlite_master WHERE type='table' AND name='record_schema'",
                [],
                |r| r.get::<_, i64>(0),
            ) {
                Ok(count) => count > 0,
                Err(error) => {
                    return Err(busy_or(&error, Error::rejected(CORRUPT_RECORD_FILE)));
                }
            };
            if !schema_present {
                return Err(Error::internal("record file initialization in progress"));
            }
            let version: i64 = conn
                .query_row("SELECT version FROM record_schema", [], |r| {
                    r.get::<_, i64>(0)
                })
                .map_err(|e| busy_or(&e, Error::rejected(CORRUPT_RECORD_FILE)))?;
            if version != FILE_SCHEMA {
                return Err(Error::rejected(
                    "record file schema is unsupported; restore the installation backup or remove the file after inspection",
                ));
            }
            let identity: String = conn
                .query_row("SELECT install_id FROM record_identity", [], |r| r.get(0))
                .map_err(|e| busy_or(&e, Error::rejected(CORRUPT_RECORD_FILE)))?;
            if identity != install_id {
                return Err(Error::rejected(
                    "record file identity differs from the installation; restore the installation backup or remove the file after inspection",
                ));
            }
            // Tighten permissions drifted open by operator handling.
            if let Ok(metadata) = std::fs::metadata(&path) {
                if metadata.permissions().mode() & 0o077 != 0 {
                    let _ = std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600));
                }
            }
            // CAD-779 CSV import receipts: a table added after FILE_SCHEMA
            // 1 files already exist. The version stays 1 — backup manifests
            // bind it per file — and this idempotent create migrates older
            // files forward without touching their rows. The pending/completed
            // state arrived later still: files whose receipts predate it keep
            // working, with every pre-existing row treated as completed —
            // only the current binary ever wrote those rows, and it wrote
            // final receipts exclusively.
            conn.execute_batch(
                "CREATE TABLE IF NOT EXISTS app_record_csv_imports(\
                 request_id TEXT PRIMARY KEY, context_id TEXT NOT NULL,\
                 preview_token TEXT NOT NULL, result TEXT NOT NULL,\
                 decisions_digest TEXT NOT NULL DEFAULT '',\
                 state TEXT NOT NULL, at REAL NOT NULL)",
            )
            .map_err(|e| busy_or(&e, Error::internal(e.to_string())))?;
            // CAD-1374: the revision table the human column joins. Its
            // columns match the base SCHEMA exactly; it is created only
            // when absent, so an existing file's rows are untouched.
            conn.execute_batch(
                "CREATE TABLE IF NOT EXISTS app_record_revisions(\
                 context_id TEXT NOT NULL, record_id TEXT NOT NULL,\
                 revision INTEGER NOT NULL CHECK(revision>0),\
                 body TEXT NOT NULL, body_digest TEXT NOT NULL,\
                 actor TEXT NOT NULL, at REAL NOT NULL,\
                 PRIMARY KEY(context_id, record_id, revision))",
            )
            .map_err(|e| busy_or(&e, Error::internal(e.to_string())))?;
            // The probe classifies by code: contention retries
            // through the bounded wait instead of misreading BUSY as
            // a missing column and dying on a duplicate-column ALTER.
            let needs_state = match conn.prepare("SELECT state FROM app_record_csv_imports LIMIT 0")
            {
                Ok(_) => false,
                Err(error) if is_contention(&error) => {
                    return Err(Error::internal("record file is busy"));
                }
                Err(_) => true,
            };
            if needs_state {
                conn.execute_batch(
                    "ALTER TABLE app_record_csv_imports ADD COLUMN state TEXT NOT NULL DEFAULT 'complete'",
                )
                .map_err(|e| busy_or(&e, Error::internal(e.to_string())))?;
            }
            // CAD-1014: the confirm-bound decisions digest joins the
            // receipt so a replay re-proves the row plan, not just the
            // bytes. Pre-column receipts carry '' — they were written
            // before this gate existed and their empty digest never
            // equals a real one, so they settle bytes-only as before.
            let needs_decisions_digest =
                match conn.prepare("SELECT decisions_digest FROM app_record_csv_imports LIMIT 0") {
                    Ok(_) => false,
                    Err(error) if is_contention(&error) => {
                        return Err(Error::internal("record file is busy"));
                    }
                    Err(_) => true,
                };
            // CAD-1868: the human a refine standing grant is sealed to. A
            // nullable column, version stays 1: an older binary names its
            // columns explicitly and never reads it, and a NULL always
            // refuses a refine grant. A file without the table is left as is.
            let has_permissions = match conn.query_row(
                "SELECT count(*) FROM sqlite_master WHERE type='table' AND name='app_assistant_permissions'",
                [],
                |r| r.get::<_, i64>(0),
            ) {
                Ok(count) => count > 0,
                Err(error) => return Err(busy_or(&error, Error::rejected(CORRUPT_RECORD_FILE))),
            };
            let needs_sealed_human = has_permissions
                && match conn.prepare("SELECT sealed_human FROM app_assistant_permissions LIMIT 0")
                {
                    Ok(_) => false,
                    Err(error) if is_contention(&error) => {
                        return Err(Error::internal("record file is busy"));
                    }
                    Err(_) => true,
                };
            if needs_sealed_human {
                conn.execute_batch(
                    "ALTER TABLE app_assistant_permissions ADD COLUMN sealed_human TEXT",
                )
                .map_err(|e| busy_or(&e, Error::internal(e.to_string())))?;
            }
            if needs_decisions_digest {
                conn.execute_batch(
                    "ALTER TABLE app_record_csv_imports ADD COLUMN decisions_digest TEXT NOT NULL DEFAULT ''",
                )
                .map_err(|e| busy_or(&e, Error::internal(e.to_string())))?;
            }
            // CAD-780 audience tables: segments, exclusion lists,
            // suppressions and frozen audiences. Idempotent forward
            // migration like the CSV receipts above; the version
            // stays 1 and older files gain empty tables.
            conn.execute_batch(
                "CREATE TABLE IF NOT EXISTS app_record_notes(
                 context_id TEXT NOT NULL, record_id TEXT NOT NULL, note_id TEXT NOT NULL,
                 body TEXT NOT NULL, actor TEXT NOT NULL, created REAL NOT NULL,
                 deleted_at REAL, deleted_by TEXT,
                 PRIMARY KEY(context_id, record_id, note_id));
                 CREATE INDEX IF NOT EXISTS app_record_notes_record
                 ON app_record_notes(context_id, record_id, created);
                 CREATE TABLE IF NOT EXISTS app_segments(
                 context_id TEXT NOT NULL, id TEXT NOT NULL,
                 revision INTEGER NOT NULL CHECK(revision>0),
                 name TEXT NOT NULL, definition TEXT NOT NULL, digest TEXT NOT NULL,
                 created REAL NOT NULL, updated REAL NOT NULL,
                 PRIMARY KEY(context_id, id));
                 CREATE TABLE IF NOT EXISTS app_segment_revisions(
                 context_id TEXT NOT NULL, segment_id TEXT NOT NULL,
                 revision INTEGER NOT NULL CHECK(revision>0),
                 definition TEXT NOT NULL, digest TEXT NOT NULL,
                 actor TEXT NOT NULL, at REAL NOT NULL,
                 PRIMARY KEY(context_id, segment_id, revision));
                 CREATE TABLE IF NOT EXISTS app_exclusions(
                 context_id TEXT NOT NULL, id TEXT NOT NULL,
                 revision INTEGER NOT NULL CHECK(revision>0),
                 name TEXT NOT NULL, member_ids TEXT NOT NULL, digest TEXT NOT NULL,
                 created REAL NOT NULL, updated REAL NOT NULL,
                 PRIMARY KEY(context_id, id));
                 CREATE TABLE IF NOT EXISTS app_exclusion_revisions(
                 context_id TEXT NOT NULL, list_id TEXT NOT NULL,
                 revision INTEGER NOT NULL CHECK(revision>0),
                 member_ids TEXT NOT NULL, digest TEXT NOT NULL,
                 actor TEXT NOT NULL, at REAL NOT NULL,
                 PRIMARY KEY(context_id, list_id, revision));
                 CREATE TABLE IF NOT EXISTS app_suppressions(
                 context_id TEXT NOT NULL, kind TEXT NOT NULL CHECK(kind IN ('email','customer')),
                 key TEXT NOT NULL, reason TEXT NOT NULL, at REAL NOT NULL,
                 PRIMARY KEY(context_id, kind, key));
                 CREATE TABLE IF NOT EXISTS app_audience_freezes(
                 context_id TEXT NOT NULL, freeze_id TEXT NOT NULL,
                 base TEXT NOT NULL, exclusion_list_id TEXT,
                 member_ids TEXT NOT NULL, digest TEXT NOT NULL,
                 max_recipients INTEGER NOT NULL, pins TEXT NOT NULL,
                 created REAL NOT NULL, PRIMARY KEY(context_id, freeze_id))",
            )
            .map_err(|e| busy_or(&e, Error::internal(e.to_string())))?;
            // CAD-1053 consent provenance: one idempotent forward
            // migration; older files gain an empty table, version stays 1.
            conn.execute_batch(
                "CREATE TABLE IF NOT EXISTS app_record_consent_provenance(
                 context_id TEXT NOT NULL, record_id TEXT NOT NULL,
                 revision INTEGER NOT NULL CHECK(revision>0),
                 method TEXT NOT NULL, note TEXT,
                 PRIMARY KEY(context_id, record_id, revision))",
            )
            .map_err(|e| busy_or(&e, Error::internal(e.to_string())))?;
            // CAD-782 versioned email content: docs, immutable
            // revisions and assistant proposals. Idempotent forward
            // migration like the audience tables above; the version
            // stays 1 and older files gain empty tables.
            conn.execute_batch(
                "CREATE TABLE IF NOT EXISTS app_content_docs(
                 context_id TEXT NOT NULL, campaign_id TEXT NOT NULL,
                 revision INTEGER NOT NULL CHECK(revision>0),
                 subject TEXT NOT NULL, preheader TEXT NOT NULL,
                 blocks TEXT NOT NULL, content_digest TEXT NOT NULL,
                 approval_revision INTEGER, approval_digest TEXT,
                 actor TEXT NOT NULL, created REAL NOT NULL, updated REAL NOT NULL,
                 html TEXT, text_override TEXT, name TEXT, draft_segment_id TEXT,
                 PRIMARY KEY(context_id, campaign_id));
                 CREATE TABLE IF NOT EXISTS app_content_revisions(
                 context_id TEXT NOT NULL, campaign_id TEXT NOT NULL,
                 revision INTEGER NOT NULL CHECK(revision>0),
                 subject TEXT NOT NULL, preheader TEXT NOT NULL,
                 blocks TEXT NOT NULL, content_digest TEXT NOT NULL,
                 actor TEXT NOT NULL, origin TEXT NOT NULL CHECK(origin IN ('operator','proposal')),
                 proposal_id TEXT, at REAL NOT NULL, html TEXT, text_override TEXT,
                 PRIMARY KEY(context_id, campaign_id, revision));
                 CREATE TABLE IF NOT EXISTS app_content_proposals(
                 context_id TEXT NOT NULL, proposal_id TEXT NOT NULL,
                 campaign_id TEXT NOT NULL, source_revision INTEGER NOT NULL CHECK(source_revision>=0),
                 subject TEXT NOT NULL, preheader TEXT NOT NULL,
                 blocks TEXT NOT NULL, content_digest TEXT NOT NULL,
                 actor TEXT NOT NULL, origin TEXT NOT NULL DEFAULT 'operator-direct' CHECK(origin IN ('operator-direct','assistant-receipt')),
                 receipt_message TEXT, receipt_agent TEXT, receipt_request TEXT,
                 state TEXT NOT NULL CHECK(state IN ('pending','applied','discarded')),
                 created REAL NOT NULL, decided REAL,
                 PRIMARY KEY(context_id, proposal_id));
                 CREATE INDEX IF NOT EXISTS app_content_proposals_campaign ON app_content_proposals(context_id,campaign_id);
                 CREATE UNIQUE INDEX IF NOT EXISTS app_content_proposal_claim ON app_content_proposals(context_id, receipt_message);
                 CREATE TABLE IF NOT EXISTS app_content_proposal_requests(
                 context_id TEXT NOT NULL, request_id TEXT NOT NULL,
                 campaign_id TEXT NOT NULL, source_revision INTEGER NOT NULL CHECK(source_revision>=0),
                 message_id TEXT NOT NULL,
                 state TEXT NOT NULL CHECK(state IN ('open','used')),
                 used_by TEXT, created REAL NOT NULL, decided REAL,
                 PRIMARY KEY(context_id, request_id));
                 CREATE TABLE IF NOT EXISTS app_sender_bindings(
                 context_id TEXT NOT NULL, binding_id TEXT NOT NULL,
                 revision INTEGER NOT NULL CHECK(revision>0),
                 sender_name TEXT NOT NULL, sender_address TEXT NOT NULL,
                 unsubscribe_base TEXT NOT NULL, connection_id TEXT,
                 binding_digest TEXT NOT NULL,
                 created REAL NOT NULL, updated REAL NOT NULL,
                 PRIMARY KEY(context_id, binding_id));
                 CREATE TABLE IF NOT EXISTS app_sender_binding_revisions(
                 context_id TEXT NOT NULL, binding_id TEXT NOT NULL,
                 revision INTEGER NOT NULL CHECK(revision>0),
                 sender_name TEXT NOT NULL, sender_address TEXT NOT NULL,
                 unsubscribe_base TEXT NOT NULL, connection_id TEXT,
                 binding_digest TEXT NOT NULL, actor TEXT NOT NULL, at REAL NOT NULL,
                 PRIMARY KEY(context_id, binding_id, revision));
                 CREATE TABLE IF NOT EXISTS app_works_items(
                 context_id TEXT NOT NULL, id TEXT NOT NULL, kind TEXT NOT NULL,
                 title TEXT NOT NULL, tags TEXT NOT NULL, owner TEXT NOT NULL,
                 revision INTEGER NOT NULL CHECK(revision>0),
                 reviewed_revision INTEGER NOT NULL DEFAULT 0 CHECK(reviewed_revision>=0),
                 review_status TEXT NOT NULL, pending_revision INTEGER,
                 trashed INTEGER NOT NULL DEFAULT 0, updated REAL NOT NULL,
                 PRIMARY KEY(context_id, id));
                 CREATE TABLE IF NOT EXISTS app_works_revisions(
                 context_id TEXT NOT NULL, id TEXT NOT NULL, revision INTEGER NOT NULL CHECK(revision>0),
                 kind TEXT NOT NULL, title TEXT NOT NULL, content_json TEXT NOT NULL,
                 content_digest TEXT NOT NULL, author TEXT NOT NULL, at REAL NOT NULL,
                 PRIMARY KEY(context_id, id, revision));
                 CREATE TABLE IF NOT EXISTS app_works_idempotency(
                 context_id TEXT NOT NULL, key TEXT NOT NULL, actor TEXT NOT NULL,
                 op TEXT NOT NULL, payload_digest TEXT NOT NULL, result_json TEXT NOT NULL,
                 at REAL NOT NULL, PRIMARY KEY(context_id, key));
                 CREATE TABLE IF NOT EXISTS app_works_audit(
                 context_id TEXT NOT NULL, at REAL NOT NULL, actor TEXT NOT NULL,
                 on_behalf_of TEXT, action TEXT NOT NULL, id TEXT NOT NULL, revision INTEGER NOT NULL);
                 CREATE INDEX IF NOT EXISTS app_works_items_updated ON app_works_items(context_id, updated)",
            )
            .map_err(|e| busy_or(&e, Error::internal(e.to_string())))?;
            // CAD-782 revision 2: proposals record their origin
            // (`operator-direct`; `assistant-receipt` arrived with
            // the CAD-813 verified handoff). Files created between
            // the two landings gain the column with the only value
            // their rows can carry.
            // The probe classifies by code: contention retries
            // through the bounded wait instead of misreading BUSY as
            // a missing column and dying on a duplicate-column ALTER.
            let needs_origin =
                match conn.prepare("SELECT origin FROM app_content_proposals LIMIT 0") {
                    Ok(_) => false,
                    Err(error) if is_contention(&error) => {
                        return Err(Error::internal("record file is busy"));
                    }
                    Err(_) => true,
                };
            if needs_origin {
                conn.execute_batch(
                    "ALTER TABLE app_content_proposals ADD COLUMN origin TEXT NOT NULL DEFAULT 'operator-direct'",
                )
                .map_err(|e| busy_or(&e, Error::internal(e.to_string())))?;
            }
            // CAD-813: verified assistant proposals carry their
            // turn receipt identity (`receipt_message`,
            // `receipt_agent`, `receipt_request`) beside the origin,
            // one chat message claims one proposal across all ids
            // (unique index; NULL receipts exempt), and operator
            // mints one-time proposal requests (campaign + source
            // stamped per chat message). Older files gain nullable
            // columns; operator-direct rows keep NULLs.
            for column in ["receipt_message", "receipt_agent", "receipt_request"] {
                let probe = format!("SELECT {column} FROM app_content_proposals LIMIT 0");
                let missing = match conn.prepare(&probe) {
                    Ok(_) => false,
                    Err(error) if is_contention(&error) => {
                        return Err(Error::internal("record file is busy"));
                    }
                    Err(_) => true,
                };
                if missing {
                    conn.execute_batch(&format!(
                        "ALTER TABLE app_content_proposals ADD COLUMN {column} TEXT"
                    ))
                    .map_err(|e| busy_or(&e, Error::internal(e.to_string())))?;
                }
            }
            // CAD-1056: operator HTML body and plain-text override
            // ride the doc and its immutable revisions. Older files
            // gain nullable columns; blocks-mode rows keep NULLs.
            for table in ["app_content_docs", "app_content_revisions"] {
                for column in ["html", "text_override"] {
                    let probe = format!("SELECT {column} FROM {table} LIMIT 0");
                    let missing = match conn.prepare(&probe) {
                        Ok(_) => false,
                        Err(error) if is_contention(&error) => {
                            return Err(Error::internal("record file is busy"));
                        }
                        Err(_) => true,
                    };
                    if missing {
                        conn.execute_batch(&format!(
                            "ALTER TABLE {table} ADD COLUMN {column} TEXT"
                        ))
                        .map_err(|e| busy_or(&e, Error::internal(e.to_string())))?;
                    }
                }
            }
            // CAD-1058: the optional human campaign name lives on the
            // doc only (not in revisions or the digest). Older files
            // gain a nullable column; unnamed campaigns keep NULL.
            let needs_name = match conn.prepare("SELECT name FROM app_content_docs LIMIT 0") {
                Ok(_) => false,
                Err(error) if is_contention(&error) => {
                    return Err(Error::internal("record file is busy"));
                }
                Err(_) => true,
            };
            if needs_name {
                conn.execute_batch("ALTER TABLE app_content_docs ADD COLUMN name TEXT")
                    .map_err(|e| busy_or(&e, Error::internal(e.to_string())))?;
            }
            // CAD-1184: an unsent assistant-created draft may retain a
            // bounded segment selection. Existing docs migrate to NULL;
            // content saves and proposal application leave this column untouched.
            let needs_draft_segment =
                match conn.prepare("SELECT draft_segment_id FROM app_content_docs LIMIT 0") {
                    Ok(_) => false,
                    Err(error) if is_contention(&error) => {
                        return Err(Error::internal("record file is busy"));
                    }
                    Err(_) => true,
                };
            if needs_draft_segment {
                conn.execute_batch("ALTER TABLE app_content_docs ADD COLUMN draft_segment_id TEXT")
                    .map_err(|e| busy_or(&e, Error::internal(e.to_string())))?;
            }
            conn.execute_batch(
                "CREATE UNIQUE INDEX IF NOT EXISTS app_content_proposal_claim ON app_content_proposals(context_id, receipt_message);
                 CREATE TABLE IF NOT EXISTS app_content_proposal_requests(
                 context_id TEXT NOT NULL, request_id TEXT NOT NULL,
                 campaign_id TEXT NOT NULL, source_revision INTEGER NOT NULL CHECK(source_revision>=0),
                 message_id TEXT NOT NULL,
                 state TEXT NOT NULL CHECK(state IN ('open','used')),
                 used_by TEXT, created REAL NOT NULL, decided REAL,
                 PRIMARY KEY(context_id, request_id))",
            )
            .map_err(|e| busy_or(&e, Error::internal(e.to_string())))?;
            // CAD-786 campaign delivery: test-send evidence, the
            // approved send rows, per-recipient deliveries and the
            // hash-only unsubscribe-token index. Idempotent forward
            // migration like the content tables above; the version
            // stays 1 and older files gain empty tables.
            conn.execute_batch(
                "CREATE TABLE IF NOT EXISTS app_campaign_test_sends(
                 context_id TEXT NOT NULL, campaign_id TEXT NOT NULL,
                 content_digest TEXT NOT NULL, link_digest TEXT NOT NULL,
                 accepted INTEGER NOT NULL, at REAL NOT NULL,
                 PRIMARY KEY(context_id,campaign_id,content_digest,link_digest));
                 CREATE TABLE IF NOT EXISTS app_campaign_sends(
                 context_id TEXT NOT NULL, send_id TEXT NOT NULL,
                 campaign_id TEXT NOT NULL, request_id TEXT NOT NULL,
                 content_revision INTEGER NOT NULL, content_digest TEXT NOT NULL,
                 audience_freeze_id TEXT NOT NULL, audience_digest TEXT NOT NULL,
                 connection_id TEXT NOT NULL, auth_revision INTEGER NOT NULL,
                 link_revision INTEGER NOT NULL, link_digest TEXT NOT NULL,
                 max_recipients INTEGER NOT NULL, send_digest TEXT NOT NULL,
 unsubscribe_origin TEXT NOT NULL,
                 state TEXT NOT NULL CHECK(state IN ('prepared','sending','completed','closed')),
                 close_reason TEXT, created REAL NOT NULL, updated REAL NOT NULL,
                 approved_at REAL,
                 PRIMARY KEY(context_id,send_id),
                 UNIQUE(context_id,request_id));
                 CREATE TABLE IF NOT EXISTS app_campaign_deliveries(
                 context_id TEXT NOT NULL, send_id TEXT NOT NULL,
                 customer_id TEXT NOT NULL, email TEXT NOT NULL,
                 idempotency_key TEXT NOT NULL,
                 state TEXT NOT NULL CHECK(state IN ('queued','submitting','accepted','failed','uncertain','suppressed','closed')),
                 attempts INTEGER NOT NULL DEFAULT 0,
                 smtp_code INTEGER, smtp_message TEXT, reason TEXT, resolved_by TEXT,
                 updated REAL NOT NULL,
                 PRIMARY KEY(context_id,send_id,customer_id),
                 UNIQUE(idempotency_key));
                 CREATE TABLE IF NOT EXISTS app_unsubscribe_tokens(
                 token_hash TEXT PRIMARY KEY,
                 context_id TEXT NOT NULL, customer_id TEXT NOT NULL, send_id TEXT NOT NULL,
                 created REAL NOT NULL)",
            )
            .map_err(|e| busy_or(&e, Error::internal(e.to_string())))?;
            // CAD-1014: one scoped chat message redeems exactly one
            // delegated assistant action in an installation's context.
            // Idempotent forward migration like the tables above —
            // older files gain the empty claim table; the version
            // stays 1. `action` names the redeemed verb for audit;
            // the claim is the authorization and is spent whether or
            // not the action lands.
            conn.execute_batch(
                "CREATE TABLE IF NOT EXISTS app_assistant_claims(\
                 context_id TEXT NOT NULL, message_id TEXT NOT NULL,\
                 action TEXT NOT NULL, request_id TEXT, payload_digest TEXT NOT NULL,\
                 agent TEXT NOT NULL,\
                 created REAL NOT NULL,\
                 PRIMARY KEY(context_id, message_id));\
                 CREATE TABLE IF NOT EXISTS app_csv_confirms(\
                 context_id TEXT NOT NULL, request_id TEXT NOT NULL,\
                 preview_token TEXT NOT NULL, decisions_digest TEXT NOT NULL,\
                 csv_text TEXT NOT NULL DEFAULT '', decisions TEXT NOT NULL DEFAULT '',\
                 nonce TEXT NOT NULL,\
                 state TEXT NOT NULL CHECK(state IN ('open','used')),\
                 created REAL NOT NULL, decided REAL,\
                 PRIMARY KEY(context_id, request_id))",
            )
            .map_err(|e| busy_or(&e, Error::internal(e.to_string())))?;
            // CAD-1014 payload binding: files whose claim table predates
            // the column gain it empty (a pre-column claim can only have
            // come from an earlier build of this same lane, never a
            // release — the column never silently appears on a foreign
            // file because every other write would have failed first).
            let needs_payload_digest =
                match conn.prepare("SELECT payload_digest FROM app_assistant_claims LIMIT 0") {
                    Ok(_) => false,
                    Err(error) if is_contention(&error) => {
                        return Err(Error::internal("record file is busy"));
                    }
                    Err(_) => true,
                };
            if needs_payload_digest {
                conn.execute_batch(
                    "ALTER TABLE app_assistant_claims ADD COLUMN payload_digest TEXT NOT NULL DEFAULT ''",
                )
                .map_err(|e| busy_or(&e, Error::internal(e.to_string())))?;
            }
            // CAD-1014 plan carry: files whose confirm table predates
            // the csv_text/decisions columns gain them empty — a
            // pre-column confirm minted no plan bytes, so it can only
            // serve a replay by request id, never a fresh import.
            for column in ["csv_text", "decisions"] {
                let needs =
                    match conn.prepare(&format!("SELECT {column} FROM app_csv_confirms LIMIT 0")) {
                        Ok(_) => false,
                        Err(error) if is_contention(&error) => {
                            return Err(Error::internal("record file is busy"));
                        }
                        Err(_) => true,
                    };
                if needs {
                    conn.execute_batch(&format!(
                        "ALTER TABLE app_csv_confirms ADD COLUMN {column} TEXT NOT NULL DEFAULT ''"
                    ))
                    .map_err(|e| busy_or(&e, Error::internal(e.to_string())))?;
                }
            }
            // CAD-1374: the verified human behind an owner write, stored
            // on the receipt it names. Older files gain the nullable
            // column; their rows stay NULL, honestly unknown.
            for table in [
                "app_content_revisions",
                "app_record_revisions",
                "app_record_csv_imports",
            ] {
                let probe = format!("SELECT human FROM {table} LIMIT 0");
                let missing = match conn.prepare(&probe) {
                    Ok(_) => false,
                    Err(error) if is_contention(&error) => {
                        return Err(Error::internal("record file is busy"));
                    }
                    Err(_) => true,
                };
                if missing {
                    conn.execute_batch(&format!("ALTER TABLE {table} ADD COLUMN human TEXT"))
                        .map_err(|e| busy_or(&e, Error::internal(e.to_string())))?;
                }
            }
        }
        super::super::app_social_drafts::ensure_schema(&conn)?;
        // CAD-1827: additive campaign work table; the file schema is unchanged.
        super::super::app_campaign_work::ensure_schema(&conn)?;
        Ok(Self {
            install_id: install_id.to_string(),
            conn: Mutex::new(conn),
        })
    }
}
