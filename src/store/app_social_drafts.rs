//! Typed social drafts in the installation-witnessed RecordStore file.
//! This family is deliberately separate from customer/email records.
use super::app_records::RecordStore;
use super::*;
use rusqlite::{params, OptionalExtension};
use serde::{Deserialize, Serialize};
use serde_json::Value;

mod effects_and_sources;
mod image_jobs;
fn stable_social_effect_material(frozen: &Value) -> Value {
    json!({
        "install_id": frozen["install_id"],
        "context_id": frozen["context_id"],
        "draft_id": frozen["draft_id"],
        "revision": frozen["revision"],
        "caption_digest": frozen["caption_digest"],
        "image_digest": frozen["image_digest"],
        "binding_digest": frozen["binding"]["digest"],
        "toolkit": frozen["toolkit"],
        "destination_id": frozen["destination_id"],
    })
}

const DRAFT_SCHEMA: &str = "CREATE TABLE IF NOT EXISTS app_social_drafts(\
 install_id TEXT NOT NULL, context_id TEXT NOT NULL, draft_id TEXT NOT NULL,\
 revision INTEGER NOT NULL CHECK(revision>0), caption TEXT NOT NULL,\
 source_json TEXT NOT NULL, asset_id TEXT, created REAL NOT NULL, updated REAL NOT NULL,\
 discarded_at REAL,\
 PRIMARY KEY(context_id,draft_id));\
CREATE INDEX IF NOT EXISTS app_social_drafts_context ON app_social_drafts(context_id,updated,draft_id);\
CREATE TABLE IF NOT EXISTS app_social_draft_revisions(\
 install_id TEXT NOT NULL, context_id TEXT NOT NULL, draft_id TEXT NOT NULL,\
 revision INTEGER NOT NULL CHECK(revision>0), caption TEXT NOT NULL,\
 source_json TEXT NOT NULL, asset_id TEXT, actor TEXT NOT NULL, at REAL NOT NULL,\
 PRIMARY KEY(context_id,draft_id,revision));\
CREATE TABLE IF NOT EXISTS app_social_draft_requests(\
 request_id TEXT PRIMARY KEY, install_id TEXT NOT NULL, context_id TEXT NOT NULL,\
 draft_id TEXT NOT NULL, intent_digest TEXT NOT NULL, response_json TEXT NOT NULL, at REAL NOT NULL);\
CREATE TABLE IF NOT EXISTS app_social_sources(\
 install_id TEXT NOT NULL, context_id TEXT NOT NULL, revision INTEGER NOT NULL CHECK(revision>0),\
 handles_json TEXT NOT NULL, updated REAL NOT NULL, PRIMARY KEY(context_id));\
CREATE TABLE IF NOT EXISTS app_social_source_requests(\
 request_id TEXT PRIMARY KEY, install_id TEXT NOT NULL, context_id TEXT NOT NULL,\
 intent_digest TEXT NOT NULL, at REAL NOT NULL);\
CREATE TABLE IF NOT EXISTS app_social_tool_receipts(\
 install_id TEXT NOT NULL, context_id TEXT NOT NULL, receipt_id TEXT NOT NULL, completed_at REAL NOT NULL,\
 kind TEXT NOT NULL DEFAULT '',\
 PRIMARY KEY(context_id,receipt_id));\
CREATE TABLE IF NOT EXISTS app_social_freshness(\
 install_id TEXT NOT NULL, context_id TEXT NOT NULL, handle TEXT NOT NULL, receipt_id TEXT NOT NULL, completed_at REAL NOT NULL,\
 PRIMARY KEY(context_id,handle));\
CREATE TABLE IF NOT EXISTS app_social_generation_intents(\
 intent_digest TEXT NOT NULL, install_id TEXT NOT NULL, context_id TEXT NOT NULL, alias TEXT NOT NULL, tool TEXT NOT NULL, caller_input_digest TEXT NOT NULL DEFAULT '', input_digest TEXT NOT NULL, input_json TEXT NOT NULL, scope_json TEXT NOT NULL, request_id TEXT NOT NULL UNIQUE,\
 state TEXT NOT NULL CHECK(state IN ('pending','uncertain','completed','refused')), receipt_id TEXT, outcome TEXT, updated REAL NOT NULL,\
 PRIMARY KEY(context_id,intent_digest));\
CREATE TABLE IF NOT EXISTS app_social_image_jobs(\
 call_id TEXT PRIMARY KEY, install_id TEXT NOT NULL, context_id TEXT NOT NULL,\
 intent_digest TEXT NOT NULL, request_id TEXT NOT NULL UNIQUE,\
 state TEXT NOT NULL CHECK(state IN ('active','succeeded','uncertain','failed')),\
 reason TEXT, spec_json TEXT, created REAL NOT NULL, deadline REAL NOT NULL, updated REAL NOT NULL,\
 authority_epoch INTEGER NOT NULL DEFAULT 0);\
CREATE TABLE IF NOT EXISTS app_social_effects(\
 effect_id TEXT PRIMARY KEY, install_id TEXT NOT NULL, context_id TEXT NOT NULL,\
 draft_id TEXT NOT NULL, revision INTEGER NOT NULL, request_id TEXT NOT NULL UNIQUE,\
 digest TEXT NOT NULL, frozen_json TEXT NOT NULL, state TEXT NOT NULL \
 CHECK(state IN ('waiting','approved','scheduled','cancelled','declined','sending','posted','refused')) ,\
 approval_id TEXT NOT NULL, outcome_json TEXT, media_key TEXT, due_epoch INTEGER, timezone TEXT, created REAL NOT NULL, updated REAL NOT NULL);\
CREATE TABLE IF NOT EXISTS app_social_source_revision(\
 context_id TEXT PRIMARY KEY, revision INTEGER NOT NULL);";

pub const CAPTION_MAX_SCALARS: usize =
    crate::platform::agenticos_external::publish::DEVICE_PUBLISH_MAX_CAPTION_SCALARS;

/// Arguments of one draft edit (a new revision of the same draft).
#[derive(Clone, Copy)]
pub struct SocialDraftEdit<'a> {
    pub expected: i64,
    pub caption: &'a str,
    pub asset_id: Option<Option<&'a str>>,
    pub request_id: &'a str,
    pub actor: &'a str,
}

/// Arguments of one scoped generation intent.
#[derive(Clone, Copy)]
pub struct GenerationStart<'a> {
    pub alias: &'a str,
    pub tool: &'a str,
    pub caller_input_digest: &'a str,
    pub input: &'a Value,
    pub scope: &'a Value,
    pub request: &'a str,
}

/// CAD-1315: one standalone image job (the AgenticOS call behind an intent).
/// `spec` is the frozen authority the worker replays under the same key; it is
/// dropped once the job is terminal.
#[derive(Clone, Debug, PartialEq)]
pub struct ImageJob {
    pub call_id: String,
    pub context_id: String,
    pub intent_digest: String,
    pub request_id: String,
    pub state: String,
    pub reason: Option<String>,
    pub spec: Option<Value>,
    pub deadline: f64,
}

/// An active image job re-proved from this installation's record file.
/// Its fields are private so a caller-built `ImageJob` is never authority.
#[doc(hidden)]
pub struct ImageJobAuthority {
    install: String,
    job: ImageJob,
    epoch: i64,
}

impl ImageJobAuthority {
    #[doc(hidden)]
    pub fn job(&self) -> &ImageJob {
        &self.job
    }
}

/// How a worker ends an active image job.
#[derive(Clone, Copy)]
#[doc(hidden)]
pub enum ImageSettlement<'a> {
    Succeeded { receipt: &'a str },
    Failed { reason: &'a str },
    Uncertain { reason: &'a str },
}

/// Arguments of one staged social draft effect.
#[derive(Clone, Copy)]
pub struct EffectStage<'a> {
    pub draft: &'a str,
    pub revision: i64,
    pub request: &'a str,
    pub effect_id: &'a str,
    pub frozen: &'a Value,
    pub approval: &'a str,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum DraftSource {
    ToolReceipt {
        receipt_id: String,
        post_id: Option<String>,
    },
    Run {
        run_id: String,
        receipt_id: String,
        post_id: Option<String>,
    },
    /// A post composed from the owner's own caption and image. No fetched
    /// profile post or run receipt exists; the provenance is explicit.
    Manual,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SocialDraft {
    pub draft_id: String,
    pub revision: i64,
    pub caption: String,
    pub source: DraftSource,
    pub asset_id: Option<String>,
    pub created_at: f64,
    pub updated_at: f64,
}

/// SOC-55: one retained receipt the paged source library may read. The caller
/// re-proves the receipt itself, so a legacy row is either a real source read
/// or honestly unverifiable — never guessed.
#[derive(Clone, Debug, PartialEq)]
pub struct SourceCandidate {
    pub receipt_id: String,
    pub completed_at: f64,
}

/// SOC-55: the keyset position of the next retained source item. `post` is
/// the index of the next post to emit from `receipt_id` (0 when the receipt
/// itself is the next thing to examine). The encoded cursor carries the
/// host's verified install and context, so a cursor minted for another scope
/// can never silently skip this one's retained material.
#[derive(Clone, Debug, PartialEq)]
pub struct SourceCursor {
    /// The context's candidate-set revision when the scan started. A page
    /// whose cursor names a different revision is refused, so a concurrent
    /// insert (equal timestamp, backdated or head) can never join a scan that
    /// already began.
    pub revision: u64,
    pub completed_at: f64,
    pub receipt_id: String,
    pub post: usize,
    /// The `app_capability_results` rowid upper bound when the scan started.
    /// Run receipts are immutable and never deleted, so this insertion
    /// watermark fixes the run-bound snapshot even when a later row carries an
    /// equal or backdated `created` or a lexically smaller id.
    pub run_fence: Option<i64>,
}

/// A cursor is a bounded opaque string; the encoded scope digest plus a
/// receipt id and a post index fit well inside this.
const SOURCE_CURSOR_MAX: usize = 560;
/// A retained source read holds at most the provider's page of posts; the
/// index is bounded so a forged cursor cannot name an unbounded position.
const SOURCE_POST_INDEX_MAX: usize = 256;

fn source_scope(install: &str, context: &str) -> String {
    let material = json!(["social.sources.page", install, context]);
    let digest = crate::store::app_runs::material_digest(&material);
    digest
        .strip_prefix("sha256:")
        .unwrap_or(digest.as_str())
        .to_owned()
}

pub fn source_receipt_id_valid(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 128
        && id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'.' | b'-'))
}

/// SOC-55: every mutation of this context's source-candidate set bumps one
/// counter in the same transaction. A paged scan carries the counter it began
/// with, so any concurrent insert or replacement — including an equal
/// timestamp with a lexicographically earlier or later id, or a backdated
/// receipt — makes the next page refuse instead of silently joining the scan.
fn bump_source_revision(tx: &rusqlite::Connection, context: &str) -> Result<()> {
    tx.execute(
        "INSERT INTO app_social_source_revision(context_id,revision) VALUES(?,1)
         ON CONFLICT(context_id) DO UPDATE SET revision=revision+1",
        [context],
    )?;
    Ok(())
}

/// Encode the next-item position as the opaque cursor the app echoes back.
/// It is not a credential: the daemon re-validates it and the scope digest
/// makes a cross-scope cursor a refusal rather than a silent skip.
pub fn source_cursor_encode(install: &str, context: &str, cursor: &SourceCursor) -> String {
    use base64::Engine;
    let run_at = match cursor.run_fence {
        Some(rowid) => rowid.to_string(),
        None => "-".to_owned(),
    };
    let payload = format!(
        "v1:{}:{}:{:016x}:{}:{}:{}",
        source_scope(install, context),
        cursor.revision,
        cursor.completed_at.to_bits(),
        cursor.receipt_id,
        cursor.post,
        run_at
    );
    base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(payload.as_bytes())
}

/// Decode a cursor for exactly this verified scope. Anything malformed, out
/// of bounds or minted for another install/context is refused: a cursor that
/// cannot be proven to belong to this scan must not advance it.
pub fn source_cursor_decode(install: &str, context: &str, raw: &str) -> Result<SourceCursor> {
    use base64::Engine;
    let invalid = || {
        Error::invalid(
            "invalid_cursor",
            "social source cursor is not valid for this scan",
        )
    };
    if raw.is_empty() || raw.len() > SOURCE_CURSOR_MAX {
        return Err(invalid());
    }
    let bytes = base64::engine::general_purpose::URL_SAFE_NO_PAD
        .decode(raw.as_bytes())
        .map_err(|_| invalid())?;
    let text = String::from_utf8(bytes).map_err(|_| invalid())?;
    let mut parts = text.split(':');
    let (
        Some("v1"),
        Some(scope),
        Some(revision),
        Some(bits),
        Some(receipt_id),
        Some(post),
        Some(run_fence),
        None,
    ) = (
        parts.next(),
        parts.next(),
        parts.next(),
        parts.next(),
        parts.next(),
        parts.next(),
        parts.next(),
        parts.next(),
    )
    else {
        return Err(invalid());
    };
    let expected_scope = source_scope(install, context);
    if scope != expected_scope.as_str() || !source_receipt_id_valid(receipt_id) {
        return Err(invalid());
    }
    let revision: u64 = revision.parse().map_err(|_| invalid())?;
    let bits = u64::from_str_radix(bits, 16).map_err(|_| invalid())?;
    let completed_at = f64::from_bits(bits);
    if !completed_at.is_finite() || completed_at < 0.0 {
        return Err(invalid());
    }
    let post: usize = post.parse().map_err(|_| invalid())?;
    if post > SOURCE_POST_INDEX_MAX {
        return Err(invalid());
    }
    let run_fence = match run_fence {
        "-" => None,
        rowid => Some(rowid.parse::<i64>().map_err(|_| invalid())?),
    };
    if run_fence.is_some_and(|rowid| rowid < 0) {
        return Err(invalid());
    }
    Ok(SourceCursor {
        revision,
        completed_at,
        receipt_id: receipt_id.to_owned(),
        post,
        run_fence,
    })
}

fn valid_caption(caption: &str) -> Result<()> {
    if caption.is_empty() || caption.chars().count() > CAPTION_MAX_SCALARS || caption.contains('\0')
    {
        return Err(Error::rejected(
            "social caption is empty or exceeds the publish limit",
        ));
    }
    Ok(())
}

fn normalized_social_effect_ddl(sql: &str) -> String {
    let mut normalized = String::with_capacity(sql.len());
    let mut quoted = false;
    for ch in sql.chars() {
        if ch == '\'' {
            quoted = !quoted;
            normalized.push(ch);
        } else if !quoted && ch.is_ascii_whitespace() {
            continue;
        } else {
            normalized.push(if quoted { ch } else { ch.to_ascii_lowercase() });
        }
    }
    normalized
}

const LEGACY_SOCIAL_EFFECT_DDL: &str = "CREATE TABLE app_social_effects( effect_id TEXT PRIMARY KEY, install_id TEXT NOT NULL, context_id TEXT NOT NULL, draft_id TEXT NOT NULL, revision INTEGER NOT NULL, request_id TEXT NOT NULL UNIQUE, digest TEXT NOT NULL, frozen_json TEXT NOT NULL, state TEXT NOT NULL CHECK(state IN ('waiting','approved','declined','sending','posted','refused')), approval_id TEXT NOT NULL, outcome_json TEXT, media_key TEXT, created REAL NOT NULL, updated REAL NOT NULL)";
const LEGACY_SOCIAL_EFFECT_WITHOUT_MEDIA_DDL: &str = "CREATE TABLE app_social_effects( effect_id TEXT PRIMARY KEY, install_id TEXT NOT NULL, context_id TEXT NOT NULL, draft_id TEXT NOT NULL, revision INTEGER NOT NULL, request_id TEXT NOT NULL UNIQUE, digest TEXT NOT NULL, frozen_json TEXT NOT NULL, state TEXT NOT NULL CHECK(state IN ('waiting','approved','declined','sending','posted','refused')), approval_id TEXT NOT NULL, outcome_json TEXT, created REAL NOT NULL, updated REAL NOT NULL)";
const LEGACY_SOCIAL_EFFECT_MEDIA_LAST_DDL: &str = "CREATE TABLE app_social_effects( effect_id TEXT PRIMARY KEY, install_id TEXT NOT NULL, context_id TEXT NOT NULL, draft_id TEXT NOT NULL, revision INTEGER NOT NULL, request_id TEXT NOT NULL UNIQUE, digest TEXT NOT NULL, frozen_json TEXT NOT NULL, state TEXT NOT NULL CHECK(state IN ('waiting','approved','declined','sending','posted','refused')), approval_id TEXT NOT NULL, outcome_json TEXT, created REAL NOT NULL, updated REAL NOT NULL, media_key TEXT)";
const CURRENT_SOCIAL_EFFECT_DDL: &str = "CREATE TABLE app_social_effects( effect_id TEXT PRIMARY KEY, install_id TEXT NOT NULL, context_id TEXT NOT NULL, draft_id TEXT NOT NULL, revision INTEGER NOT NULL, request_id TEXT NOT NULL UNIQUE, digest TEXT NOT NULL, frozen_json TEXT NOT NULL, state TEXT NOT NULL CHECK(state IN ('waiting','approved','scheduled','cancelled','declined','sending','posted','refused')), approval_id TEXT NOT NULL, outcome_json TEXT, media_key TEXT, due_epoch INTEGER, timezone TEXT, created REAL NOT NULL, updated REAL NOT NULL)";

fn supported_social_effect_ddl(sql: &str) -> bool {
    let actual = normalized_social_effect_ddl(sql);
    let quoted_current = CURRENT_SOCIAL_EFFECT_DDL.replacen(
        "TABLE app_social_effects(",
        "TABLE \"app_social_effects\"(",
        1,
    );
    [
        LEGACY_SOCIAL_EFFECT_DDL,
        LEGACY_SOCIAL_EFFECT_WITHOUT_MEDIA_DDL,
        LEGACY_SOCIAL_EFFECT_MEDIA_LAST_DDL,
        CURRENT_SOCIAL_EFFECT_DDL,
    ]
    .iter()
    .any(|ddl| actual == normalized_social_effect_ddl(ddl))
        || actual == normalized_social_effect_ddl(&quoted_current)
}

fn social_effect_table_supported(conn: &impl StoreConn) -> Result<bool> {
    let sql: String = conn.query_row(
        "SELECT sql FROM sqlite_master WHERE type='table' AND name='app_social_effects'",
        [],
        |row| row.get(0),
    )?;
    Ok(supported_social_effect_ddl(&sql))
}

fn migrate_social_effect_schedule_schema(conn: &rusqlite::Connection) -> Result<()> {
    let columns = conn
        .prepare("PRAGMA table_info(app_social_effects)")?
        .query_map([], |r| r.get::<_, String>(1))?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    let old_without_media = [
        "effect_id",
        "install_id",
        "context_id",
        "draft_id",
        "revision",
        "request_id",
        "digest",
        "frozen_json",
        "state",
        "approval_id",
        "outcome_json",
        "created",
        "updated",
    ];
    let old = [
        "effect_id",
        "install_id",
        "context_id",
        "draft_id",
        "revision",
        "request_id",
        "digest",
        "frozen_json",
        "state",
        "approval_id",
        "outcome_json",
        "media_key",
        "created",
        "updated",
    ];
    let old_media_last = [
        "effect_id",
        "install_id",
        "context_id",
        "draft_id",
        "revision",
        "request_id",
        "digest",
        "frozen_json",
        "state",
        "approval_id",
        "outcome_json",
        "created",
        "updated",
        "media_key",
    ];
    let new = [
        "effect_id",
        "install_id",
        "context_id",
        "draft_id",
        "revision",
        "request_id",
        "digest",
        "frozen_json",
        "state",
        "approval_id",
        "outcome_json",
        "media_key",
        "due_epoch",
        "timezone",
        "created",
        "updated",
    ];
    let old_sql: String = conn.query_row(
        "SELECT sql FROM sqlite_master WHERE type='table' AND name='app_social_effects'",
        [],
        |r| r.get(0),
    )?;
    if !supported_social_effect_ddl(&old_sql) {
        return Err(Error::rejected(
            "social effect table definition is unknown; refusing a lossy scheduling migration",
        ));
    }
    if columns.iter().map(String::as_str).eq(new) {
        return Ok(());
    }
    if !columns.iter().map(String::as_str).eq(old)
        && !columns.iter().map(String::as_str).eq(old_media_last)
        && !columns.iter().map(String::as_str).eq(old_without_media)
    {
        return Err(Error::rejected(
            "social effect schema is unknown; refusing a lossy scheduling migration",
        ));
    }
    let indexes = conn
        .prepare("SELECT sql FROM sqlite_master WHERE type='index' AND tbl_name='app_social_effects' AND sql IS NOT NULL ORDER BY name")?
        .query_map([], |r| r.get::<_, String>(0))?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    let triggers = conn
        .prepare("SELECT sql FROM sqlite_master WHERE type='trigger' AND tbl_name='app_social_effects' AND sql IS NOT NULL ORDER BY name")?
        .query_map([], |r| r.get::<_, String>(0))?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    let unknown_state: bool = conn.query_row(
        "SELECT EXISTS(SELECT 1 FROM app_social_effects WHERE state NOT IN ('waiting','approved','declined','sending','posted','refused'))",
        [],
        |r| r.get(0),
    )?;
    if unknown_state {
        return Err(Error::rejected(
            "social effect rows contain an unknown state; refusing a lossy scheduling migration",
        ));
    }
    conn.execute_batch("BEGIN IMMEDIATE")?;
    let migrated = (|| -> rusqlite::Result<()> {
        if columns.iter().map(String::as_str).eq(old_without_media) {
            conn.execute_batch("ALTER TABLE app_social_effects ADD COLUMN media_key TEXT")?;
        }
        conn.execute_batch("CREATE TABLE app_social_effects_schedule_new(\
 effect_id TEXT PRIMARY KEY, install_id TEXT NOT NULL, context_id TEXT NOT NULL,\
 draft_id TEXT NOT NULL, revision INTEGER NOT NULL, request_id TEXT NOT NULL UNIQUE,\
 digest TEXT NOT NULL, frozen_json TEXT NOT NULL, state TEXT NOT NULL \
 CHECK(state IN ('waiting','approved','scheduled','cancelled','declined','sending','posted','refused')),\
 approval_id TEXT NOT NULL, outcome_json TEXT, media_key TEXT, due_epoch INTEGER, timezone TEXT,\
 created REAL NOT NULL, updated REAL NOT NULL);
INSERT INTO app_social_effects_schedule_new(effect_id,install_id,context_id,draft_id,revision,request_id,digest,frozen_json,state,approval_id,outcome_json,media_key,due_epoch,timezone,created,updated)
 SELECT effect_id,install_id,context_id,draft_id,revision,request_id,digest,frozen_json,state,approval_id,outcome_json,media_key,NULL,NULL,created,updated FROM app_social_effects;
DROP TABLE app_social_effects;
ALTER TABLE app_social_effects_schedule_new RENAME TO app_social_effects;")?;
        for sql in indexes.iter().chain(triggers.iter()) {
            conn.execute_batch(sql)?;
        }
        Ok(())
    })();
    match migrated {
        Ok(()) => conn.execute_batch("COMMIT")?,
        Err(error) => {
            let _ = conn.execute_batch("ROLLBACK");
            return Err(Error::internal(format!(
                "social effect scheduling migration failed: {error}"
            )));
        }
    }
    Ok(())
}

pub(crate) fn ensure_schema(conn: &rusqlite::Connection) -> Result<()> {
    conn.execute_batch(DRAFT_SCHEMA)
        .map_err(|e| Error::internal(format!("social draft schema unavailable: {e}")))?;
    migrate_social_effect_schedule_schema(conn)?;
    // SOC-54: the retained-receipt kind selects the screen library window.
    // Additive: rows written before it stay '' (unknown) and remain eligible.
    let receipt_columns = conn
        .prepare("PRAGMA table_info(app_social_tool_receipts)")?
        .query_map([], |r| r.get::<_, String>(1))?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    if !receipt_columns.iter().any(|c| c == "kind") {
        conn.execute(
            "ALTER TABLE app_social_tool_receipts ADD COLUMN kind TEXT NOT NULL DEFAULT ''",
            [],
        )?;
    }
    // Only now: the index names the column the migration above guarantees.
    conn.execute_batch(
        "CREATE INDEX IF NOT EXISTS app_social_tool_receipts_source_order
          ON app_social_tool_receipts(install_id,context_id,kind,completed_at DESC,receipt_id DESC);
         CREATE INDEX IF NOT EXISTS app_social_freshness_source_order
          ON app_social_freshness(install_id,context_id,completed_at DESC,handle);
         -- SOC-55: the paged library resolves each freshness candidate's
         -- receipt against this context, so that membership probe is a lookup.
         CREATE INDEX IF NOT EXISTS app_social_freshness_receipt
          ON app_social_freshness(install_id,context_id,receipt_id);",
    )?;
    // CAD-1303: soft discard marker. Additive; the file schema version stays.
    let draft_columns = conn
        .prepare("PRAGMA table_info(app_social_drafts)")?
        .query_map([], |r| r.get::<_, String>(1))?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    if !draft_columns.iter().any(|c| c == "discarded_at") {
        conn.execute(
            "ALTER TABLE app_social_drafts ADD COLUMN discarded_at REAL",
            [],
        )?;
    }
    let generation_columns = conn
        .prepare("PRAGMA table_info(app_social_generation_intents)")?
        .query_map([], |r| r.get::<_, String>(1))?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    if !generation_columns.iter().any(|c| c == "input_json") {
        conn.execute("ALTER TABLE app_social_generation_intents ADD COLUMN input_json TEXT NOT NULL DEFAULT '{}'",[])?;
    }
    if !generation_columns
        .iter()
        .any(|c| c == "caller_input_digest")
    {
        conn.execute("ALTER TABLE app_social_generation_intents ADD COLUMN caller_input_digest TEXT NOT NULL DEFAULT ''",[])?;
        // Before frozen plans existed, input_digest was the caller-input digest.
        // Only rows from that pre-column schema can be migrated this way.
        conn.execute("UPDATE app_social_generation_intents SET caller_input_digest=input_digest WHERE caller_input_digest=''",[])?;
    }
    let image_columns = conn
        .prepare("PRAGMA table_info(app_social_image_jobs)")?
        .query_map([], |r| r.get::<_, String>(1))?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    if !image_columns.iter().any(|c| c == "authority_epoch") {
        conn.execute(
            "ALTER TABLE app_social_image_jobs ADD COLUMN authority_epoch INTEGER NOT NULL DEFAULT 0",
            [],
        )?;
    }
    Ok(())
}

impl RecordStore {
    fn social_draft_in(
        conn: &impl StoreConn,
        install: &str,
        context: &str,
        id: &str,
    ) -> Result<Value> {
        let row = conn.query_row(
            "SELECT draft_id,revision,caption,source_json,asset_id,created,updated FROM app_social_drafts WHERE install_id=? AND context_id=? AND draft_id=? AND discarded_at IS NULL",
            params![install, context, id],
            |r| Ok((r.get::<_,String>(0)?,r.get::<_,i64>(1)?,r.get::<_,String>(2)?,r.get::<_,String>(3)?,r.get::<_,Option<String>>(4)?,r.get::<_,f64>(5)?,r.get::<_,f64>(6)?)),
        ).optional()?.ok_or_else(|| Error::rejected("social draft not found in this context"))?;
        let source: DraftSource = serde_json::from_str(&row.3)
            .map_err(|_| Error::rejected("social draft provenance is corrupt"))?;
        Ok(
            json!({"draft_id":row.0,"revision":row.1,"caption":row.2,"source":source,"asset_id":row.4,"created_at":row.5,"updated_at":row.6}),
        )
    }

    pub fn app_social_draft_show(&self, context: &str, id: &str) -> Result<Value> {
        Self::social_draft_in(&*self.conn(), self.install(), context, id)
    }

    pub fn app_social_draft_list(&self, context: &str) -> Result<Value> {
        let conn = self.conn();
        let mut stmt = conn.prepare("SELECT draft_id FROM app_social_drafts WHERE install_id=? AND context_id=? AND discarded_at IS NULL ORDER BY updated DESC,draft_id LIMIT 101")?;
        let ids = stmt
            .query_map(params![self.install(), context], |r| r.get::<_, String>(0))?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        if ids.len() > 100 {
            return Err(Error::rejected(
                "social draft inventory exceeds its supported bound",
            ));
        }
        Ok(
            json!({"drafts":ids.iter().map(|id| Self::social_draft_in(&*conn,self.install(),context,id)).collect::<Result<Vec<_>>>()?}),
        )
    }

    pub fn app_social_draft_create(
        &self,
        context: &str,
        caption: &str,
        source: &DraftSource,
        asset_id: Option<&str>,
        request_id: &str,
        actor: &str,
    ) -> Result<Value> {
        valid_caption(caption)?;
        crate::proto::identifier(context, "context ID")?;
        crate::proto::identifier(request_id, "social draft request ID")?;
        if let Some(id) = asset_id {
            crate::proto::identifier(id, "social draft asset ID")?;
        }
        let source_json =
            serde_json::to_string(source).map_err(|e| Error::internal(e.to_string()))?;
        let intent = crate::store::app_runs::material_digest(
            &json!({"context":context,"caption":caption,"source":source,"asset_id":asset_id}),
        );
        self.write_tx(|tx| {
            if let Some((saved,))=tx.query_row("SELECT intent_digest FROM app_social_draft_requests WHERE request_id=?",[request_id],|r|Ok((r.get::<_,String>(0)?,))).optional()? {
                if saved!=intent { return Err(Error::rejected("social draft request ID was reused for a different intent")); }
                let id:String=tx.query_row("SELECT draft_id FROM app_social_draft_requests WHERE request_id=?",[request_id],|r|r.get(0))?;
                return Self::social_draft_in(tx,self.install(),context,&id);
            }
            let id=format!("sdr-{}",uuid::Uuid::new_v4().simple()); let at=now();
            tx.execute("INSERT INTO app_social_drafts(install_id,context_id,draft_id,revision,caption,source_json,asset_id,created,updated) VALUES(?,?,?,1,?,?,?,?,?)",params![self.install(),context,id,caption,source_json,asset_id,at,at])?;
            tx.execute("INSERT INTO app_social_draft_revisions(install_id,context_id,draft_id,revision,caption,source_json,asset_id,actor,at) VALUES(?,?,?,1,?,?,?,?,?)",params![self.install(),context,id,caption,source_json,asset_id,actor,at])?;
            tx.execute("INSERT INTO app_social_draft_requests(request_id,install_id,context_id,draft_id,intent_digest,response_json,at) VALUES(?,?,?,?,?,?,?)",params![request_id,self.install(),context,id,intent,"{}",at])?;
            Self::social_draft_in(tx,self.install(),context,&id)
        })
    }

    pub fn app_social_draft_update(
        &self,
        context: &str,
        id: &str,
        edit: &SocialDraftEdit<'_>,
    ) -> Result<Value> {
        let SocialDraftEdit {
            expected,
            caption,
            asset_id,
            request_id,
            actor,
        } = *edit;
        valid_caption(caption)?;
        crate::proto::identifier(context, "context ID")?;
        crate::proto::identifier(id, "social draft ID")?;
        crate::proto::identifier(request_id, "social draft request ID")?;
        if let Some(Some(asset)) = asset_id {
            crate::proto::identifier(asset, "social draft asset ID")?;
        }
        if expected <= 0 {
            return Err(Error::rejected(
                "expected social draft revision must be positive",
            ));
        }
        let intent = crate::store::app_runs::material_digest(
            &json!({"context":context,"draft_id":id,"expected_revision":expected,"caption":caption,"asset_id":asset_id}),
        );
        self.write_tx(|tx| {
            if let Some((saved,draft))=tx.query_row("SELECT intent_digest,draft_id FROM app_social_draft_requests WHERE request_id=?",[request_id],|r|Ok((r.get::<_,String>(0)?,r.get::<_,String>(1)?))).optional()? {
                if saved!=intent || draft!=id { return Err(Error::rejected("social draft request ID was reused for a different intent")); }
                return Self::social_draft_in(tx,self.install(),context,id);
            }
            let (revision,old_source,old_asset):(i64,String,Option<String>)=tx.query_row("SELECT revision,source_json,asset_id FROM app_social_drafts WHERE install_id=? AND context_id=? AND draft_id=? AND discarded_at IS NULL",params![self.install(),context,id],|r|Ok((r.get(0)?,r.get(1)?,r.get(2)?))).optional()?.ok_or_else(||Error::rejected("social draft not found in this context"))?;
            if revision!=expected { return Err(Error::conflict(expected,"social draft revision is stale")); }
            let newasset=asset_id.unwrap_or(old_asset.as_deref()).map(str::to_owned); let next=revision+1; let at=now();
            tx.execute("UPDATE app_social_drafts SET revision=?,caption=?,asset_id=?,updated=? WHERE install_id=? AND context_id=? AND draft_id=? AND revision=?",params![next,caption,newasset,at,self.install(),context,id,expected])?;
            tx.execute("INSERT INTO app_social_draft_revisions(install_id,context_id,draft_id,revision,caption,source_json,asset_id,actor,at) VALUES(?,?,?,?,?,?,?,?,?)",params![self.install(),context,id,next,caption,old_source,newasset,actor,at])?;
            tx.execute("INSERT INTO app_social_draft_requests(request_id,install_id,context_id,draft_id,intent_digest,response_json,at) VALUES(?,?,?,?,?,?,?)",params![request_id,self.install(),context,id,intent,"{}",at])?;
            Self::social_draft_in(tx,self.install(),context,id)
        })
    }

    /// CAD-1303: soft discard. The record, its revisions and its effects stay
    /// for audit and cost history; it only leaves list/show/update. Refused
    /// while any effect of the draft is approved, sending or posted. Waiting
    /// effects are declined so a hidden draft can never be approved later.
    pub fn app_social_draft_discard(
        &self,
        context: &str,
        id: &str,
        revision: i64,
    ) -> Result<Value> {
        crate::proto::identifier(context, "context ID")?;
        crate::proto::identifier(id, "social draft ID")?;
        self.write_tx(|tx| {
            let current: Option<i64> = tx
                .query_row(
                    "SELECT revision FROM app_social_drafts WHERE install_id=? AND context_id=? AND draft_id=? AND discarded_at IS NULL",
                    params![self.install(), context, id],
                    |r| r.get(0),
                )
                .optional()?;
            let current = current.ok_or_else(|| {
                Error::invalid("draft_not_found", "That draft is no longer here.")
            })?;
            if current != revision {
                return Err(Error::Structured(crate::error::Structured {
                    kind: "conflict",
                    code: "stale_revision".into(),
                    message: "social draft revision is stale".into(),
                    revision: Some(current),
                }));
            }
            let live: i64 = tx.query_row(
                "SELECT COUNT(*) FROM app_social_effects WHERE install_id=? AND context_id=? AND draft_id=? AND state IN ('approved','scheduled','sending','posted')",
                params![self.install(), context, id],
                |r| r.get(0),
            )?;
            if live > 0 {
                return Err(Error::gate_coded(
                    "draft_in_use",
                    "This draft is approved or published, so it cannot be discarded.",
                ));
            }
            let at = now();
            tx.execute(
                "UPDATE app_social_effects SET state='declined',updated=? WHERE install_id=? AND context_id=? AND draft_id=? AND state='waiting'",
                params![at, self.install(), context, id],
            )?;
            tx.execute(
                "UPDATE app_social_drafts SET discarded_at=? WHERE install_id=? AND context_id=? AND draft_id=? AND revision=? AND discarded_at IS NULL",
                params![at, self.install(), context, id, revision],
            )?;
            Ok(json!({"draft_id":id,"state":"discarded","revision":revision}))
        })
    }

    pub fn app_social_draft_revision(
        &self,
        context: &str,
        id: &str,
        revision: i64,
    ) -> Result<Value> {
        let conn = self.conn();
        let (caption,source,asset,at):(String,String,Option<String>,f64)=conn.query_row("SELECT caption,source_json,asset_id,at FROM app_social_draft_revisions WHERE install_id=? AND context_id=? AND draft_id=? AND revision=?",params![self.install(),context,id,revision],|r|Ok((r.get(0)?,r.get(1)?,r.get(2)?,r.get(3)?))).optional()?.ok_or_else(||Error::rejected("social draft revision not found"))?;
        Ok(
            json!({"draft_id":id,"context_id":context,"install_id":self.install(),"revision":revision,"caption":caption,"source":serde_json::from_str::<DraftSource>(&source).map_err(|_|Error::rejected("social draft provenance is corrupt"))?,"asset_id":asset,"at":at}),
        )
    }

    pub fn app_social_freshness_save(
        &self,
        context: &str,
        handle: &str,
        receipt: &str,
        completed: f64,
    ) -> Result<()> {
        let current = self.app_social_sources_show(context)?;
        if !current["handles"]
            .as_array()
            .is_some_and(|hs| hs.iter().any(|h| h.as_str() == Some(handle)))
        {
            return Err(Error::rejected(
                "source handle is not saved in this context",
            ));
        }
        self.write_tx(|tx| {
            let changed = tx.execute("INSERT INTO app_social_freshness(install_id,context_id,handle,receipt_id,completed_at) VALUES(?,?,?,?,?) ON CONFLICT(context_id,handle) DO UPDATE SET receipt_id=excluded.receipt_id,completed_at=excluded.completed_at WHERE excluded.completed_at>app_social_freshness.completed_at OR (excluded.completed_at=app_social_freshness.completed_at AND excluded.receipt_id>app_social_freshness.receipt_id)", params![self.install(), context, handle, receipt, completed])?;
            // A replaced or new freshness read is a new candidate row.
            if changed == 1 {
                bump_source_revision(tx, context)?;
            }
            Ok(())
        })
    }

    /// Positional form of [`Self::app_social_generation_begin_with`], kept
    /// for the independently owned acceptance check's call shape.
    #[allow(clippy::too_many_arguments)]
    pub fn app_social_generation_begin(
        &self,
        context: &str,
        intent: &str,
        alias: &str,
        tool: &str,
        caller_input_digest: &str,
        input: &Value,
        scope: &Value,
        request: &str,
    ) -> Result<Value> {
        self.app_social_generation_begin_with(
            context,
            intent,
            &GenerationStart {
                alias,
                tool,
                caller_input_digest,
                input,
                scope,
                request,
            },
        )
    }

    pub fn app_social_generation_begin_with(
        &self,
        context: &str,
        intent: &str,
        generation: &GenerationStart<'_>,
    ) -> Result<Value> {
        let GenerationStart {
            alias,
            tool,
            caller_input_digest,
            input,
            scope,
            request,
        } = *generation;
        let packed = serde_json::to_string(scope).map_err(|e| Error::internal(e.to_string()))?;
        let input_json =
            serde_json::to_string(input).map_err(|e| Error::internal(e.to_string()))?;
        self.write_tx(|tx|{
            let old=tx.query_row("SELECT request_id,state,receipt_id,outcome,updated,caller_input_digest,input_digest,input_json FROM app_social_generation_intents WHERE install_id=? AND context_id=? AND intent_digest=?",params![self.install(),context,intent],|r|Ok((r.get::<_,String>(0)?,r.get::<_,String>(1)?,r.get::<_,Option<String>>(2)?,r.get::<_,Option<String>>(3)?,r.get::<_,f64>(4)?,r.get::<_,String>(5)?,r.get::<_,String>(6)?,r.get::<_,String>(7)?))).optional()?;
            if let Some((old_request,state,receipt,outcome,updated,old_caller_digest,old_plan_digest,old_json))=old {
                if matches!(state.as_str(),"pending"|"uncertain") {
                    if old_caller_digest!=caller_input_digest{return Err(Error::rejected("generation intent is unresolved; changed caller input requires terminal settlement first"));}
                    return Ok(json!({"mode":if old_request==request{"retry"}else{"existing"},"intent":{"request_id":old_request,"alias":alias,"tool":tool,"caller_input_digest":old_caller_digest,"input_digest":old_plan_digest,"input":serde_json::from_str::<Value>(&old_json).map_err(|_|Error::rejected("generation input is corrupt"))?,"scope":scope,"state":state,"receipt_id":receipt,"outcome":outcome,"updated_at":updated}}));
                }
                if old_request==request{return Ok(json!({"mode":"terminal","intent":{"request_id":old_request,"state":state,"receipt_id":receipt,"outcome":outcome,"updated_at":updated}}));}
                tx.execute("UPDATE app_social_generation_intents SET alias=?,tool=?,caller_input_digest=?,input_digest=?,input_json=?,scope_json=?,request_id=?,state='pending',receipt_id=NULL,outcome=NULL,updated=? WHERE install_id=? AND context_id=? AND intent_digest=?",params![alias,tool,caller_input_digest,crate::store::app_runs::material_digest(input),input_json,packed,request,now(),self.install(),context,intent])?;
                return Ok(json!({"mode":"start","intent":{"request_id":request,"state":"pending"}}));
            }
            tx.execute("INSERT INTO app_social_generation_intents(intent_digest,install_id,context_id,alias,tool,caller_input_digest,input_digest,input_json,scope_json,request_id,state,updated) VALUES(?,?,?,?,?,?,?,?,?,?,?,?)",params![intent,self.install(),context,alias,tool,caller_input_digest,crate::store::app_runs::material_digest(input),input_json,packed,request,"pending",now()])?;
            Ok(json!({"mode":"start","intent":{"request_id":request,"state":"pending"}}))
        })
    }
    pub fn app_social_generation_finish(
        &self,
        context: &str,
        intent: &str,
        request: &str,
        state: &str,
        receipt: Option<&str>,
        outcome: Option<&str>,
    ) -> Result<()> {
        if !matches!(state, "pending" | "uncertain" | "completed" | "refused") {
            return Err(Error::rejected(
                "generation intent outcome state is invalid",
            ));
        }
        self.write_tx(|tx|{let changed=tx.execute("UPDATE app_social_generation_intents SET state=?,receipt_id=?,outcome=?,updated=? WHERE install_id=? AND context_id=? AND intent_digest=? AND request_id=? AND state IN ('pending','uncertain')",params![state,receipt,outcome,now(),self.install(),context,intent,request])?;if changed!=1{return Err(Error::rejected("generation intent key changed"));}Ok(())})
    }
}
