//! CAD-1365: the native workspace media catalog — metadata only.
//!
//! One row per retained logical asset the workspace's governed media
//! pipeline produced. The table is a bounded PROJECTION: it carries the
//! catalog fields a mounted `screen-media.v1` screen may list
//! (`id`/`title`/`kind`/`lifecycle`/`revision`/`creator`/timestamps) —
//! never original locators, custody paths, provider credentials,
//! prompts or bytes. Those stay behind their own admitted custody
//! doors.
//!
//! Boundary: the authenticated workspace's own daemon store is the
//! tenant — the caller's mount proves the workspace; no request field
//! selects one. `install_id` records which installation produced the
//! row as provenance, not a read partition: permitted collaborators in
//! the same workspace read the same catalog. `creator` is a bounded
//! tagged-JSON attribution (`{kind:"user",id:<verified native
//! BoardUser.sub>,label?}`, `{kind:"operator"}` or `{kind:"unknown"}`)
//! the producing writer records from verified identity — never a bare
//! user id, token, hash, UUID or email, and never read as authority.
//! `lifecycle` is the draft/published curation lifecycle, not a
//! private/shared vault boundary.
//!
//! Writes here are the catalog's own admitted steps, each in one sealed
//! tx: `app_media_publish_in`'s draft→published metadata move (lifecycle,
//! revision +1, `updated`) plus its frozen accepted receipt, and
//! `app_media_import`'s workspace-custody copy of an installation's
//! retained image (CAD-1962), which also creates the draft row. Generation
//! writes land with their own admitted acceptance. The row is re-validated
//! on read — a malformed stored row refuses the page rather than surfacing
//! forged fields to a frame.

use rusqlite::params;
use serde_json::{json, Value};

use super::{Store, StoreConn};
use crate::error::{Error, Result};

mod publish;

/// The schema (v45): one row per cataloged workspace media asset,
/// plus the accepted publish intents — one ACCEPTED request id, its
/// frozen `(asset_id, expected_revision)` terms and the exact accepted
/// result JSON. Metadata only — no locator, byte, secret or prompt
/// column exists. A refused attempt never reaches this table, so a
/// request id is never reserved by a failure.
pub(super) const SCHEMA: &str = "
CREATE TABLE IF NOT EXISTS app_media_assets(
    id TEXT PRIMARY KEY,
    install_id TEXT NOT NULL,
    title TEXT NOT NULL,
    kind TEXT NOT NULL CHECK(kind IN ('image','video')),
    lifecycle TEXT NOT NULL CHECK(lifecycle IN ('draft','published')),
    revision INTEGER NOT NULL CHECK(revision > 0),
    creator TEXT NOT NULL,
    created REAL NOT NULL,
    updated REAL NOT NULL);
CREATE INDEX IF NOT EXISTS app_media_assets_created
    ON app_media_assets(created, id);
CREATE TABLE IF NOT EXISTS app_media_publish_requests(
    request_id TEXT PRIMARY KEY,
    asset_id TEXT NOT NULL,
    expected_revision INTEGER NOT NULL,
    result TEXT NOT NULL,
    created REAL NOT NULL);
CREATE TABLE IF NOT EXISTS app_media_asset_origins(
    asset_id TEXT PRIMARY KEY REFERENCES app_media_assets(id),
    receipt_id TEXT NOT NULL UNIQUE REFERENCES app_capability_results(id));
";

/// Additive lineage belongs to a new migration, not the shipped v45 catalog.
pub(super) const SCHEMA_V50: &str = "
CREATE TABLE IF NOT EXISTS app_media_lineage(
    asset_id TEXT PRIMARY KEY REFERENCES app_media_assets(id),
    source_asset_id TEXT NOT NULL REFERENCES app_media_assets(id),
    source_sha256 TEXT NOT NULL);
";

/// CAD-1962 v61: workspace custody for an image an installation
/// imported into the shared library. The bytes live HERE, in the
/// workspace store — not in the importing installation's record store —
/// so the asset outlives that installation and any other app in the
/// workspace can read it. One accepted import intent per request id,
/// exactly like the publish ledger: a refused attempt reserves nothing.
pub(super) const SCHEMA_V61: &str = "
CREATE TABLE IF NOT EXISTS app_media_imports(
    asset_id TEXT PRIMARY KEY REFERENCES app_media_assets(id),
    context_id TEXT NOT NULL,
    source_receipt_id TEXT NOT NULL,
    media_type TEXT NOT NULL CHECK(media_type IN ('image/png','image/jpeg','image/webp')),
    sha256 TEXT NOT NULL,
    size_bytes INTEGER NOT NULL CHECK(size_bytes > 0),
    bytes BLOB NOT NULL,
    created REAL NOT NULL);
CREATE TABLE IF NOT EXISTS app_media_import_requests(
    request_id TEXT PRIMARY KEY,
    asset_id TEXT NOT NULL,
    source_receipt_id TEXT NOT NULL,
    sha256 TEXT NOT NULL,
    result TEXT NOT NULL,
    created REAL NOT NULL);
";

/// The custody bound for one imported image: the same 2 MiB the
/// capability and tool custody doors use.
pub const IMPORT_BYTES: usize = 2 * 1024 * 1024;

/// One import intent, exactly as the daemon proved it. A struct rather
/// than seven positional arguments: the fields are all identity or
/// custody material and are easy to transpose.
#[doc(hidden)]
pub struct MediaImport<'a> {
    pub install: &'a str,
    pub context: &'a str,
    pub creator: &'a str,
    pub media_type: &'a str,
    pub bytes: &'a [u8],
    pub source_receipt_id: &'a str,
    pub request_id: &'a str,
}

/// The closed set of image types the catalog serves, as a static so the
/// adapter's `TurnImage` can carry it without copying.
fn static_media_type(value: &str) -> Result<&'static str> {
    match value {
        "image/png" => Ok("image/png"),
        "image/jpeg" => Ok("image/jpeg"),
        "image/webp" => Ok("image/webp"),
        _ => Err(Error::rejected(
            "media asset carries an unsupported image type",
        )),
    }
}

/// Display material for one catalog asset, whichever provenance it has:
/// imported workspace custody or a provider-produced original, together
/// with the original proof when one exists. `media_type` describes
/// `bytes`; the proof keeps the producer-declared type separately, as the
/// provider path always has.
#[doc(hidden)]
pub struct DisplayImage {
    pub asset: MediaAsset,
    pub media_type: &'static str,
    pub sha256: String,
    pub bytes: Vec<u8>,
    /// The provider-produced original, when the bytes are provider bytes.
    /// Imported custody carries no producing run, so this is `None` there.
    pub original: Option<crate::store::app_media::MediaOriginalProof>,
}

/// One imported workspace image: the catalog row plus the verified
/// custody bytes. Only the store's own readers see this shape; the
/// frame still receives metadata only.
pub struct ImportedImage {
    pub asset: MediaAsset,
    /// The verified receipt this image was promoted from — kept with the
    /// bytes so the provenance survives the producing installation.
    pub source_receipt_id: String,
    pub media_type: String,
    pub sha256: String,
    pub bytes: Vec<u8>,
}

/// The daemon-minted id grammar — `med-` + 32 lowercase hex. A stored
/// row carrying anything else is refused rather than projected.
pub fn valid_id(id: &str) -> bool {
    id.len() == 36
        && id.starts_with("med-")
        && id[4..]
            .chars()
            .all(|c| c.is_ascii_hexdigit() && !c.is_ascii_uppercase())
}

/// One cataloged asset row (metadata projection only).
pub struct MediaAsset {
    pub id: String,
    pub install_id: String,
    pub title: String,
    pub kind: String,
    pub lifecycle: String,
    pub revision: i64,
    pub creator: String,
    pub created: f64,
    pub updated: f64,
    pub source_asset_id: Option<String>,
}

const TITLE_MAX: usize = 200;
/// Bounds on a claimed `original_artifact` descriptor's `ref` and the
/// native media job id — bounded control-free text, never a locator a
/// reader may dereference.
pub(super) const ORIGINAL_REF_MAX: usize = 256;
const MEDIA_JOB_ID_MAX: usize = 128;
/// Bound on the serialized tagged creator JSON a stored row may carry —
/// a small metadata cap, not an identity grammar: a real native
/// `BoardUser.sub` fits comfortably inside it, so canonical ids are
/// never truncated.
const CREATOR_JSON_MAX: usize = 4 * 1024;
const CREATOR_LABEL_MAX: usize = 200;
const INSTALL_MAX: usize = 128;

/// The closed wire form of a stored creator tag: exactly the app port's
/// `Creator` union — `{kind:"user",id,label?}`, `{kind:"operator"}`
/// or `{kind:"unknown"}`. `deny_unknown_fields` keeps the set closed,
/// so a stored row carrying anything else refuses rather than coerces.
#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct CreatorWire {
    kind: String,
    id: Option<String>,
    label: Option<String>,
}

/// A validated stored creator attribution. `User.id` is the verified
/// native board subject (`BoardUser.sub`) the producing writer
/// recorded — the reader never invents, derives or truncates it, and a
/// legacy or malformed attribution stays `unknown`, never a person.
pub(super) enum Creator {
    User { id: String, label: Option<String> },
    Operator,
    Unknown,
}

impl Creator {
    /// Parse the stored tagged-JSON creator under the closed grammar.
    /// Anything outside it — a bare user id, an unknown kind, an extra
    /// field — is malformed stored data, not a person.
    fn parse(stored: &str) -> Result<Self> {
        let malformed = || {
            Error::rejected("the media catalog holds a malformed creator — refusing to project it")
        };
        let wire: CreatorWire = serde_json::from_str(stored).map_err(|_| malformed())?;
        match wire.kind.as_str() {
            "user" => {
                let id = wire.id.ok_or_else(malformed)?;
                if id.is_empty()
                    || id.chars().any(char::is_control)
                    || wire.label.as_deref().is_some_and(|l| {
                        l.is_empty()
                            || l.chars().count() > CREATOR_LABEL_MAX
                            || l.chars().any(char::is_control)
                    })
                {
                    return Err(malformed());
                }
                Ok(Creator::User {
                    id,
                    label: wire.label,
                })
            }
            "operator" if wire.id.is_none() && wire.label.is_none() => Ok(Creator::Operator),
            "unknown" if wire.id.is_none() && wire.label.is_none() => Ok(Creator::Unknown),
            _ => Err(malformed()),
        }
    }

    /// The structured projection — the exact shape the app port's
    /// `Creator` union carries, never a serialized string.
    fn to_json(&self) -> Value {
        match self {
            Creator::User { id, label } => match label {
                Some(l) => json!({"kind": "user", "id": id, "label": l}),
                None => json!({"kind": "user", "id": id}),
            },
            Creator::Operator => json!({"kind": "operator"}),
            Creator::Unknown => json!({"kind": "unknown"}),
        }
    }

    /// The stored tagged-JSON column form — a validated attribution
    /// re-serialized under the same closed grammar `parse` enforces, so
    /// the row re-validates on every read.
    pub(super) fn stored(&self) -> String {
        self.to_json().to_string()
    }

    /// The creator a frozen run snapshot declares. Any shape outside the
    /// closed union is malformed frozen data — the record refuses rather
    /// than cataloging a forged attribution. Absent is honest `unknown`.
    pub(super) fn from_snapshot(snapshot: &Value) -> Result<Self> {
        match snapshot.get("creator") {
            None | Some(Value::Null) => Ok(Creator::Unknown),
            Some(creator) => Creator::parse(
                &serde_json::to_string(creator)
                    .map_err(|_| Error::rejected("run snapshot creator is malformed"))?,
            )
            .map_err(|_| Error::rejected("run snapshot creator is malformed")),
        }
    }
}

/// The closed wire form of a claimed `original_artifact` provenance
/// descriptor (schema 1). `deny_unknown_fields` keeps the set closed —
/// a descriptor carrying anything else refuses rather than coerces.
/// These five fields are metadata the receipt already freezes; they
/// never become a locator, a download authority or custody bytes.
#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct OriginalDescriptor {
    pub(super) schema: u64,
    #[serde(rename = "ref")]
    pub(super) reference: String,
    pub(super) sha256: String,
    pub(super) bytes: u64,
    pub(super) media_type: String,
}

/// The native media job id grammar — the trusted adapter's `med_`
/// family, bounded control-free. A claimed job id outside it is
/// malformed provenance, never normalized.
pub(super) fn valid_media_job_id(id: &str) -> bool {
    id.len() >= 4
        && id.len() <= MEDIA_JOB_ID_MAX
        && id.starts_with("med_")
        && id[4..]
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-'))
}

/// Canonical `sha256:` + 64 lowercase hex.
pub(super) fn canonical_sha256(digest: &str) -> Option<&str> {
    let hex = digest.strip_prefix("sha256:")?;
    (hex.len() == 64
        && hex
            .bytes()
            .all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase()))
    .then_some(hex)
}

pub(super) fn shown_sha256(digest: &str) -> &str {
    if canonical_sha256(digest).is_some() {
        digest
    } else {
        "unrecognized"
    }
}

/// Names the pinned digest, the stored custody digest, and the original
/// producer digest the pin is required to use.
pub(super) fn media_pin_digest_refusal(pin: &str, original: &str, custody: &str) -> String {
    let pin_shown = shown_sha256(pin);
    let original_shown = shown_sha256(original);
    let custody_shown = shown_sha256(custody);
    if pin == custody && canonical_sha256(pin).is_some() {
        format!(
            "media reference does not match the retained original: pin {pin_shown} is the stored custody digest {custody_shown}; the required digest is the original producer digest {original_shown}"
        )
    } else {
        format!(
            "media reference does not match the retained original: pin {pin_shown} matches neither digest; the required digest is the original producer digest {original_shown} (stored custody digest is {custody_shown})"
        )
    }
}

/// The validated provenance behind one eligible `media.generated.image`
/// receipt: the derivative descriptor agrees with the retained custody
/// BLOB the record carries, and the closed original descriptor's ref
/// agrees with the result's job id and original digest.
pub(super) fn checked_image_origin(
    record: &super::app_capabilities::AppCapabilityRecord<'_>,
) -> Result<Option<()>> {
    let malformed = || {
        Error::rejected(
            "media.generated.image original provenance is malformed — \
             refusing the receipt",
        )
    };
    let result = record.result;
    if result["kind"] != "media.generated.image" {
        return Ok(None);
    }
    if result.get("original_artifact").is_none() {
        return Ok(None);
    }
    // Eligible: the claimed original descriptor must check end to end —
    // a present-but-null or malformed descriptor refuses, it is never
    // silently dropped.
    let descriptor: OriginalDescriptor =
        serde_json::from_value(result["original_artifact"].clone()).map_err(|_| malformed())?;
    let digest = canonical_sha256(&descriptor.sha256).ok_or_else(malformed)?;
    let Some((ref_job, ref_digest)) = descriptor.reference.split_once('.') else {
        return Err(malformed());
    };
    let job_id = result["job_id"].as_str().ok_or_else(malformed)?;
    let (asset_mime, asset_bytes) = record.asset.ok_or_else(malformed)?;
    if descriptor.schema != 1
        || descriptor.bytes == 0
        || descriptor.reference.is_empty()
        || descriptor.reference.len() > ORIGINAL_REF_MAX
        || descriptor.reference.chars().any(char::is_control)
        || !matches!(
            descriptor.media_type.as_str(),
            "image/png" | "image/jpeg" | "image/webp"
        )
        || !valid_media_job_id(job_id)
        || ref_job != job_id
        || ref_digest != digest
        || descriptor.reference != format!("{job_id}.{digest}")
        // The derivative the receipt describes must be the retained one.
        || result["asset_media_type"] != json!(asset_mime)
        || !matches!(
            asset_mime,
            "image/png" | "image/jpeg" | "image/webp"
        )
        || result["asset_sha256"]
            != json!(super::app_runs::artifact_digest(asset_bytes))
    {
        return Err(malformed());
    }
    Ok(Some(()))
}

impl MediaAsset {
    /// Refuse a stored row that could not have been written by the
    /// catalog's own rules — the projection never surfaces malformed
    /// persisted data to a frame.
    pub(super) fn checked(self) -> Result<Self> {
        if !valid_id(&self.id) {
            return Err(Error::rejected(
                "the media catalog holds a malformed asset id — refusing to project it",
            ));
        }
        if self.title.is_empty()
            || self.title.chars().count() > TITLE_MAX
            || self.title.chars().any(|c| c.is_control())
            || self.install_id.is_empty()
            || self.install_id.len() > INSTALL_MAX
            || self.creator.len() > CREATOR_JSON_MAX
            || !matches!(self.kind.as_str(), "image" | "video")
            || !matches!(self.lifecycle.as_str(), "draft" | "published")
            || self.revision <= 0
            || self
                .source_asset_id
                .as_deref()
                .is_some_and(|id| !valid_id(id))
            || !self.created.is_finite()
            || !self.updated.is_finite()
        {
            return Err(Error::rejected(
                "the media catalog holds a malformed asset row — refusing to project it",
            ));
        }
        Creator::parse(&self.creator)?;
        Ok(self)
    }

    /// The bounded catalog projection — the fields `app_media_read` may
    /// emit. No locator, secret, prompt or byte ever appears here.
    pub fn projection(&self) -> Value {
        let mut out = json!({
            "id": self.id,
            "title": self.title,
            "kind": self.kind,
            "lifecycle": self.lifecycle,
            "revision": self.revision,
            "creator": Creator::parse(&self.creator)
                .map(|c| c.to_json())
                .unwrap_or_else(|_| json!({"kind": "unknown"})),
            "created": self.created,
            "updated": self.updated,
        });
        if let Some(source) = &self.source_asset_id {
            out["lineage"] = json!([source]);
        }
        out
    }
}

/// The catalog pagination cursor: an opaque, bounded encoding of the
/// last emitted row's `(created, id)` keyset position. Callers treat it
/// as opaque; the daemon re-validates it on every page.
const CURSOR_MAX: usize = 160;

fn cursor_encode(created: f64, id: &str) -> String {
    use base64::Engine;
    base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(format!("{created}:{id}").as_bytes())
}

fn cursor_decode(cursor: &str) -> Result<(f64, String)> {
    use base64::Engine;
    if cursor.is_empty() || cursor.len() > CURSOR_MAX {
        return Err(Error::rejected(
            "media catalog cursor is not a valid cursor",
        ));
    }
    let raw = base64::engine::general_purpose::URL_SAFE_NO_PAD
        .decode(cursor.as_bytes())
        .map_err(|_| Error::rejected("media catalog cursor is not a valid cursor"))?;
    let text = String::from_utf8(raw)
        .map_err(|_| Error::rejected("media catalog cursor is not a valid cursor"))?;
    let (created, id) = text
        .split_once(':')
        .ok_or_else(|| Error::rejected("media catalog cursor is not a valid cursor"))?;
    let created: f64 = created
        .parse()
        .map_err(|_| Error::rejected("media catalog cursor is not a valid cursor"))?;
    if !created.is_finite() || !valid_id(id) {
        return Err(Error::rejected(
            "media catalog cursor is not a valid cursor",
        ));
    }
    Ok((created, id.to_string()))
}

impl Store {
    /// One bounded page of the workspace media catalog, newest first —
    /// keyset-paginated on `(created DESC, id ASC)`. `limit` is already
    /// contract-bounded by the caller (1..=20); a `cursor` resumes after
    /// the last emitted row. Returns the checked page and the opaque
    /// `next_cursor` (`None` when the page is the last). An empty
    /// catalog is a valid result, never a refusal.
    ///
    /// The store is the workspace: permitted collaborators read the same
    /// rows regardless of which installation produced them, and
    /// `install_id` is provenance, not a read partition. Draft/published
    /// is the curation lifecycle, not a visibility boundary.
    pub fn app_media_catalog(
        &self,
        limit: i64,
        cursor: Option<&str>,
    ) -> Result<(Vec<MediaAsset>, Option<String>)> {
        let after = match cursor {
            Some(c) => Some(cursor_decode(c)?),
            None => None,
        };
        let conn = self.conn();
        let rows = match after {
            Some((created, id)) => conn.query_vec(
                "SELECT a.id,a.install_id,a.title,a.kind,a.lifecycle,a.revision,a.creator,a.created,a.updated,l.source_asset_id
                 FROM app_media_assets a LEFT JOIN app_media_lineage l ON l.asset_id=a.id
                 WHERE a.created < ?1 OR (a.created = ?1 AND a.id > ?2)
                 ORDER BY a.created DESC, a.id ASC LIMIT ?3",
                params![created, id, limit + 1],
                row_media_catalog,
            )?,
            None => conn.query_vec(
                "SELECT a.id,a.install_id,a.title,a.kind,a.lifecycle,a.revision,a.creator,a.created,a.updated,l.source_asset_id
                 FROM app_media_assets a LEFT JOIN app_media_lineage l ON l.asset_id=a.id
                 ORDER BY a.created DESC, a.id ASC LIMIT ?1",
                params![limit + 1],
                row_media_catalog,
            )?,
        };
        let mut page = Vec::new();
        for row in rows {
            page.push(row.checked()?);
        }
        let next = if page.len() as i64 > limit {
            page.pop(); // the extra probe row, not emitted
            let edge = &page[page.len() - 1];
            Some(cursor_encode(edge.created, &edge.id))
        } else {
            None
        };
        Ok((page, next))
    }

    /// CAD-1962: one catalog row by id, with its lineage pointer — the
    /// detail read the `asset` input kind returns. Same store-wide
    /// boundary as the page: `install_id` is provenance, not a read
    /// partition. An absent id is `None` (the caller refuses it as
    /// unknown), and a stored row that could not have been written by
    /// this module refuses rather than projecting.
    pub fn app_media_asset(&self, id: &str) -> Result<Option<MediaAsset>> {
        if !valid_id(id) {
            return Ok(None);
        }
        let conn = self.conn();
        let row = conn.query_opt(
            "SELECT a.id,a.install_id,a.title,a.kind,a.lifecycle,a.revision,a.creator,a.created,a.updated,l.source_asset_id
             FROM app_media_assets a LEFT JOIN app_media_lineage l ON l.asset_id=a.id
             WHERE a.id=?1",
            params![id],
            row_media_catalog,
        )?;
        row.map(MediaAsset::checked).transpose()
    }

    /// CAD-1962: import ONE image an approved installation holds into
    /// workspace custody and the shared catalog, as a draft.
    ///
    /// The bytes are copied into this store, so the asset survives the
    /// importing installation's removal and any other app in the same
    /// workspace can read it — the library is the workspace, not the
    /// app. Idempotent by `request_id`: an identical replay returns the
    /// accepted result, a different digest under the same id refuses,
    /// and a refused attempt reserves nothing. `creator` is the
    /// caller-proven attribution, already in the catalog's closed
    /// tagged form.
    #[doc(hidden)]
    pub fn app_media_import(&self, intent: MediaImport<'_>) -> Result<Value> {
        let MediaImport {
            install,
            context,
            creator,
            media_type,
            bytes,
            source_receipt_id,
            request_id,
        } = intent;
        Creator::parse(creator)?;
        if !matches!(media_type, "image/png" | "image/jpeg" | "image/webp") {
            return Err(Error::rejected(
                "imported media must be a supported image type",
            ));
        }
        if bytes.is_empty() || bytes.len() > IMPORT_BYTES {
            return Err(Error::rejected(
                "imported image is outside the custody size",
            ));
        }
        let digest = super::app_runs::artifact_digest(bytes);
        self.write_tx(|tx| {
            if let Some((stored_digest, stored_source, result)) = tx.query_opt(
                "SELECT sha256,source_receipt_id,result FROM app_media_import_requests WHERE request_id=?1",
                params![request_id],
                |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?, r.get::<_, String>(2)?)),
            )? {
                // Equal bytes are not equal provenance: a replay names the
                // SAME accepted intent only when it selects the same source
                // receipt. A different receipt under this id refuses.
                if stored_digest != digest || stored_source != source_receipt_id {
                    return Err(Error::rejected(
                        "media import request id is already used by a different source",
                    ));
                }
                return serde_json::from_str(&result)
                    .map_err(|_| Error::rejected("media import receipt is malformed"));
            }
            let at = super::now();
            let asset = MediaAsset {
                id: format!("med-{}", uuid::Uuid::new_v4().simple()),
                install_id: install.to_string(),
                title: "Imported image".to_string(),
                kind: "image".to_string(),
                lifecycle: "draft".to_string(),
                revision: 1,
                creator: creator.to_string(),
                created: at,
                updated: at,
                source_asset_id: None,
            }
            .checked()?;
            tx.execute(
                "INSERT INTO app_media_assets(
                    id,install_id,title,kind,lifecycle,revision,creator,created,updated)
                 VALUES(?1,?2,?3,?4,?5,?6,?7,?8,?9)",
                params![
                    asset.id,
                    asset.install_id,
                    asset.title,
                    asset.kind,
                    asset.lifecycle,
                    asset.revision,
                    asset.creator,
                    asset.created,
                    asset.updated,
                ],
            )?;
            tx.execute(
                "INSERT INTO app_media_imports(
                    asset_id,context_id,source_receipt_id,media_type,sha256,size_bytes,bytes,created)
                 VALUES(?1,?2,?3,?4,?5,?6,?7,?8)",
                params![
                    asset.id,
                    context,
                    source_receipt_id,
                    media_type,
                    digest,
                    bytes.len() as i64,
                    bytes,
                    at
                ],
            )?;
            let result = json!({
                "receipt": {
                    "request_id": request_id,
                    "asset_id": asset.id,
                    "revision": asset.revision,
                    "lifecycle": asset.lifecycle,
                }
            });
            tx.execute(
                "INSERT INTO app_media_import_requests(
                    request_id,asset_id,source_receipt_id,sha256,result,created)
                 VALUES(?1,?2,?3,?4,?5,?6)",
                params![
                    request_id,
                    asset.id,
                    source_receipt_id,
                    digest,
                    result.to_string(),
                    at
                ],
            )?;
            Ok(result)
        })
    }

    /// CAD-2051: display material for one catalog asset, imported or
    /// provider-produced. An absent id is `None`; a stored row that fails
    /// its own checks refuses rather than projecting.
    #[doc(hidden)]
    pub fn app_media_display_image(&self, asset_id: &str) -> Result<Option<DisplayImage>> {
        if let Some(imported) = self.app_media_imported_image(asset_id)? {
            return Ok(Some(DisplayImage {
                asset: imported.asset,
                media_type: static_media_type(&imported.media_type)?,
                sha256: imported.sha256,
                bytes: imported.bytes,
                original: None,
            }));
        }
        if self.app_media_asset(asset_id)?.is_none() {
            return Ok(None);
        }
        let image = self.app_media_context_image(asset_id)?;
        Ok(Some(DisplayImage {
            asset: image.asset,
            media_type: image.media_type,
            sha256: image.original.sha256.clone(),
            bytes: image.bytes,
            original: Some(image.original),
        }))
    }

    /// CAD-2078: display material for a pinned library image. The pin
    /// names the revision and the digest of the bytes themselves, so the
    /// check is provenance-neutral: an imported workspace asset and a
    /// provider-produced one pass or refuse on the same terms, and
    /// `None` means the pin no longer names these bytes, or the id names no
    /// catalog asset, so each caller words its own refusal. A row that is
    /// present but cannot be read as a verified asset — unsupported stored
    /// type, custody digest mismatch — keeps its store error, because that
    /// is a broken catalog row rather than a stale pin.
    #[doc(hidden)]
    pub fn app_media_pinned_display(
        &self,
        asset_id: &str,
        revision: i64,
        sha256: &str,
    ) -> Result<Option<DisplayImage>> {
        let Some(image) = self.app_media_display_image(asset_id)? else {
            return Ok(None);
        };
        if image.asset.revision != revision || image.sha256 != sha256 {
            return Ok(None);
        }
        Ok(Some(image))
    }

    /// CAD-1962: the verified custody bytes behind one imported asset.
    /// `None` for a provider-produced asset (its original lives behind
    /// the provider proof door), and a stored row that fails its digest,
    /// size or MIME check refuses rather than serving bytes.
    #[doc(hidden)]
    pub fn app_media_imported_image(&self, asset_id: &str) -> Result<Option<ImportedImage>> {
        if !valid_id(asset_id) {
            return Ok(None);
        }
        let conn = self.conn();
        let row = conn.query_opt(
            "SELECT a.id,a.install_id,a.title,a.kind,a.lifecycle,a.revision,a.creator,a.created,a.updated,
                    i.media_type,i.sha256,i.bytes,i.source_receipt_id
             FROM app_media_assets a JOIN app_media_imports i ON i.asset_id=a.id
             WHERE a.id=?1",
            params![asset_id],
            |r| {
                Ok((
                    row_media_asset(r)?,
                    r.get::<_, String>(9)?,
                    r.get::<_, String>(10)?,
                    r.get::<_, Vec<u8>>(11)?,
                    r.get::<_, String>(12)?,
                ))
            },
        )?;
        let Some((asset, media_type, sha256, bytes, source_receipt_id)) = row else {
            return Ok(None);
        };
        let asset = asset.checked()?;
        if !matches!(
            media_type.as_str(),
            "image/png" | "image/jpeg" | "image/webp"
        ) || bytes.is_empty()
            || bytes.len() > IMPORT_BYTES
            || super::app_runs::artifact_digest(&bytes) != sha256
        {
            return Err(Error::rejected("imported media custody is invalid"));
        }
        Ok(Some(ImportedImage {
            asset,
            source_receipt_id,
            media_type,
            sha256,
            bytes,
        }))
    }
}

/// CAD-1365: the verified provenance behind one catalog asset's retained
/// original — resolved from the private `app_media_asset_origins` link,
/// never from a request field. The daemon layer re-proves the CURRENT
/// binding/connection material against `proof` before any provider
/// access; this value is the frozen record it is checked against.
#[doc(hidden)]
pub struct MediaOriginalProof {
    /// The install that produced the asset — bound to the receipt's run,
    /// never to the caller's mount install (the catalog is store-wide).
    pub(crate) install_id: String,
    /// The producing run's context, for binding re-proof.
    pub(crate) context_id: Option<String>,
    /// The capability slot the producing binding occupies.
    pub(crate) slot: String,
    /// The run-frozen binding proof the CURRENT binding must still match.
    pub(crate) proof: crate::store::app_bindings::BindingProof,
    /// The closed set `original_artifact` descriptor — resolved inside Store.
    #[doc(hidden)]
    pub reference: String,
    /// Canonical `sha256:<64 lowercase hex>` of the original.
    pub(crate) sha256: String,
    /// The declared original byte count.
    pub(crate) bytes: u64,
    /// The declared original MIME — validated bytes, allowlisted image.
    pub(crate) media_type: String,
}

impl MediaOriginalProof {
    pub fn install_id(&self) -> &str {
        &self.install_id
    }

    pub fn context_id(&self) -> Option<&str> {
        self.context_id.as_deref()
    }

    pub fn slot(&self) -> &str {
        &self.slot
    }

    pub fn proof(&self) -> &crate::store::app_bindings::BindingProof {
        &self.proof
    }

    pub fn reference(&self) -> &str {
        &self.reference
    }

    pub fn sha256(&self) -> &str {
        &self.sha256
    }

    pub fn bytes(&self) -> u64 {
        self.bytes
    }

    pub fn media_type(&self) -> &str {
        &self.media_type
    }
}

/// Authorized display material and its immutable original provenance.
#[doc(hidden)]
pub struct MediaContextImage {
    pub original: MediaOriginalProof,
    pub asset: MediaAsset,
    pub media_type: &'static str,
    pub bytes: Vec<u8>,
    pub digest: String,
}

pub(super) fn row_media_asset(r: &rusqlite::Row<'_>) -> rusqlite::Result<MediaAsset> {
    Ok(MediaAsset {
        id: r.get(0)?,
        install_id: r.get(1)?,
        title: r.get(2)?,
        kind: r.get(3)?,
        lifecycle: r.get(4)?,
        revision: r.get(5)?,
        creator: r.get(6)?,
        created: r.get(7)?,
        updated: r.get(8)?,
        source_asset_id: None,
    })
}

fn row_media_catalog(r: &rusqlite::Row<'_>) -> rusqlite::Result<MediaAsset> {
    let mut asset = row_media_asset(r)?;
    asset.source_asset_id = r.get(9)?;
    Ok(asset)
}
