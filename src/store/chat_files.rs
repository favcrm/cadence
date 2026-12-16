//! CAD-1168 slice 2: host-custodied chat attachments.
//!
//! A retained file the operator attaches to a `thread_send` message.
//! Bytes live content-addressed under `<workspace>/.cadence/chat-files/<sha256>`,
//! opened and written only through directory descriptors (Linux; other
//! platforms refuse the upload). This table is the metadata index — the daemon-minted `id` is the
//! only handle any caller ever sees, so no path, name or hash is a
//! reference the client supplies at read or send time.
//!
//! The caller's staging path is only a name under the server-owned
//! `<state>/wiki-uploads/` directory: the source is read through that
//! directory's own descriptor (never through the caller's alias), and
//! the private custody stage is an anonymous `O_TMPFILE` inode that
//! only this call can see.
//!
//! Scope rules:
//! - upload is the operator's alone (the board route is OperatorOnly and
//!   the RPC re-proves `operator_chat`). A home upload stays `home`/``;
//!   an app upload names a verified installation, context and existing
//!   conversation and is stored as `app:<install>@<conversation>` with
//!   the proven context — the one encoding in [`ChatFile::app_scope`];
//! - send-time resolution carries the metadata rows onto the entry's
//!   payload — a home send references genuine `home` rows only, and an
//!   app-bound send must match the exact stored app scope of its
//!   verified binding (see `thread_attachments`);
//! - read for the master is bound to the running turn's own persisted
//!   `payload.attachments` envelope and re-proves the stored scope
//!   against `message_app` + `message_conversation`
//!   (daemon/chat_files_rpc.rs); the operator path re-proves the stored
//!   scope too, never bypassing it because the caller is the operator.
//!   A `home` row is never relabeled as an app row, and a stored label
//!   that is neither `home` nor a well-formed app scope refuses.

use std::path::Path;

use rusqlite::{params, OptionalExtension};
use serde_json::{json, Value};

use super::{now, Store, StoreConn};
use crate::error::{Error, Result};

mod fs_quota;

pub use fs_quota::CHAT_QUOTA_CODE;
use fs_quota::*;

/// The schema (v37): one row per retained logical attachment.
pub(crate) const SCHEMA: &str = "
CREATE TABLE IF NOT EXISTS chat_files(
    id TEXT PRIMARY KEY,
    sha256 TEXT NOT NULL,
    size INTEGER NOT NULL,
    mime TEXT NOT NULL,
    name TEXT NOT NULL,
    scope TEXT NOT NULL,
    context_id TEXT NOT NULL DEFAULT '',
    uploader TEXT NOT NULL,
    created REAL NOT NULL);
CREATE UNIQUE INDEX IF NOT EXISTS chat_files_sha_scope
    ON chat_files(sha256, scope, context_id);
";

/// The account registry introduced in schema v38, separate from the shipped v37 DDL.
pub(crate) const ACCOUNT_SCHEMA: &str = "
CREATE TABLE IF NOT EXISTS chat_upload_accounts(
    id TEXT PRIMARY KEY,
    principal_hash TEXT NOT NULL UNIQUE,
    authority TEXT NOT NULL,
    created REAL NOT NULL);
";

/// Custody leaf under `<workspace>/.cadence/`: `chat-files/`.
pub const CHAT_FILES_DIR: &str = "chat-files";

/// One file is at most 10 MiB (the mock's ceiling; the multipart
/// envelope rides above it at the board). A raster image is additionally
/// capped at [`crate::attachment_image::IMAGE_MAX_BYTES`] because that is
/// the native image prompt bound; a larger image refuses rather than
/// being retained as an attachment no turn can deliver.
pub const CHAT_FILE_MAX_BYTES: u64 = 10 * 1024 * 1024;
/// A text read returns at most this many bytes (the thread's own cap).
pub const CHAT_FILE_TEXT_CAP: usize = 64_000;
/// At most this many attachments ride one message.
pub const CHAT_FILE_MAX_PER_MESSAGE: usize = 5;
/// The reserved Home scope label — the operator's own chat, no
/// installation provenance. Legacy rows all carry it.
pub const CHAT_FILE_SCOPE_HOME: &str = "home";

/// One retained attachment row.
#[derive(Debug, Clone)]
pub struct ChatFile {
    pub id: String,
    pub sha256: String,
    pub size: u64,
    pub mime: String,
    pub name: String,
    pub scope: String,
    pub context_id: String,
    pub uploader: String,
    /// New-format authenticated owner; `None` on immutable legacy rows.
    pub user_id: Option<String>,
    /// Verified native conversation id; `None` on legacy rows.
    pub thread_id: Option<String>,
    /// Custody layout version; `None` selects the checked legacy roots only.
    pub location_version: Option<i64>,
    pub created: f64,
}

impl ChatFile {
    /// The one encoding of trusted app provenance in `chat_files.scope`:
    /// `app:<install>@<conversation>`. Both id grammars exclude `:` and
    /// `@`, so the tuple is unambiguous; the proven context rides
    /// `chat_files.context_id`. Callers never build this string by hand.
    pub fn app_scope(install: &str, conversation: &str) -> Result<String> {
        if install.is_empty()
            || install.len() > 128
            || !install
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'))
        {
            return Err(Error::rejected("bad app scope: installation id"));
        }
        if conversation.is_empty()
            || conversation.len() > 64
            || !conversation
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'))
        {
            return Err(Error::rejected("bad app scope: conversation id"));
        }
        Ok(format!("app:{install}@{conversation}"))
    }

    /// Decode a stored `scope` value: `Ok(None)` for the legacy Home
    /// label, `Ok(Some((install, conversation)))` for a well-formed app
    /// scope, and a refusal for anything else — an unknown or malformed
    /// stored label is never silently treated as Home, and app ownership
    /// is never inferred from an id.
    pub fn parse_scope(scope: &str) -> Result<Option<(&str, &str)>> {
        if scope == CHAT_FILE_SCOPE_HOME {
            return Ok(None);
        }
        let rest = scope
            .strip_prefix("app:")
            .ok_or_else(|| Error::rejected("the retained row carries an unknown scope label"))?;
        let (install, conversation) = rest
            .split_once('@')
            .ok_or_else(|| Error::rejected("the retained row carries a malformed app scope"))?;
        if Self::app_scope(install, conversation).is_err() {
            return Err(Error::rejected(
                "the retained row carries a malformed app scope",
            ));
        }
        Ok(Some((install, conversation)))
    }

    /// Refuse unless this is a genuine Home row — the legacy rows and
    /// every operator upload that named no app. App data is never
    /// relabeled Home, and a Home row never carries a context.
    /// New-format ownership must match both the authenticated account and
    /// the exact verified native conversation. Legacy rows never match.
    pub fn operational_scope_matches(&self, user_id: &str, thread_id: &str) -> Result<()> {
        if self.user_id.as_deref() != Some(user_id)
            || self.thread_id.as_deref() != Some(thread_id)
            || self.location_version != Some(1)
            || !valid_upload_account_id(user_id)
            || !valid_native_thread_id(thread_id)
        {
            return Err(Error::rejected(
                "attachment is not bound to this authenticated account and conversation",
            ));
        }
        Ok(())
    }

    pub fn home_scope(&self) -> Result<()> {
        if self.scope != CHAT_FILE_SCOPE_HOME || !self.context_id.is_empty() {
            return Err(Error::rejected(format!(
                "attachment '{}' is not a home-scope file — an app-scoped row cannot \
                 ride the home thread",
                self.id
            )));
        }
        Ok(())
    }

    /// Refuse unless this is exactly the row of that trusted app binding:
    /// its scope decodes to this installation and conversation, and its
    /// context is exactly the proven one — never defaulted, never the
    /// conversation's creation context standing in for a missing one.
    pub fn scope_matches(&self, install: &str, context: &str, conversation: &str) -> Result<()> {
        let scope = Self::app_scope(install, conversation)?;
        if self.scope != scope || self.context_id != context {
            return Err(Error::rejected(format!(
                "attachment '{}' is not scoped to this installation, context and \
                 conversation",
                self.id
            )));
        }
        Ok(())
    }

    /// What a thread entry's `payload.attachments` row carries — the
    /// metadata the board renders and the master resolves; never a path.
    pub fn ref_json(&self) -> Value {
        json!({
            "id": self.id,
            "name": self.name,
            "size": self.size,
            "mime": self.mime,
            "sha256": self.sha256,
        })
    }

    /// The full row for `chat_file_read` metadata / upload receipts.
    pub fn to_json(&self) -> Value {
        json!({
            "id": self.id,
            "sha256": self.sha256,
            "size": self.size,
            "mime": self.mime,
            "name": self.name,
            "scope": self.scope,
            "context_id": self.context_id,
            "uploader": self.uploader,
            "user_id": self.user_id,
            "thread_id": self.thread_id,
            "location_version": self.location_version,
            "created": self.created,
        })
    }

    /// The read projection of one row from the exact bytes whose size
    /// and digest were verified against it: bounded secret-scanned UTF-8
    /// text for text/SVG/PDF, or an explicit no-text-projection receipt
    /// for a raster image. The caller passes the checked bytes; this
    /// helper never
    /// opens a path, so a completed scope or capability proof is not
    /// undone by a second read.
    pub fn read_projection(&self, bytes: Vec<u8>) -> Result<Value> {
        if visual_kind(&self.mime) && !text_kind(&self.mime) {
            // A raster image has no text projection. The model observes
            // it as native pixels through the turn image path; the read
            // verb reports exactly that instead of inventing a
            // description or returning encoded bytes.
            prove_declared_kind(&self.name, &self.mime, &bytes)?;
            checked_attachment_body(&self.name, &self.mime, &bytes)
                .map_err(|e| Error::rejected(format!("attachment '{}': {e}", self.id)))?;
            return Ok(json!({
                "id": self.id,
                "name": self.name,
                "size": self.size,
                "mime": self.mime,
                "sha256": self.sha256,
                "extractable": false,
                "visual": true,
                "delivery": "this image is delivered to an image-capable model as native image pixels; it has no text projection",
            }));
        }
        if !text_kind(&self.mime) {
            return Err(Error::rejected(format!(
                "attachment '{}' is not a text attachment",
                self.id
            )));
        }
        prove_declared_kind(&self.name, &self.mime, &bytes)?;
        let text = checked_attachment_text(&self.name, &self.mime, &bytes)?;
        let (text, truncated) = if text.len() > CHAT_FILE_TEXT_CAP {
            let mut cut = super::take_bytes(&text, CHAT_FILE_TEXT_CAP.saturating_sub(16));
            cut.push_str(" …[truncated]");
            (cut, true)
        } else {
            (text, false)
        };
        Ok(json!({
            "id": self.id,
            "name": self.name,
            "size": self.size,
            "mime": self.mime,
            "sha256": self.sha256,
            "extractable": true,
            "truncated": truncated,
            "text": text,
        }))
    }
}

/// Explicit storage authority passed by native callers. Grouping the two
/// roots keeps daemon adapter signatures clear without hiding authority in a flag.
pub struct ChatFileStorageRoots<'a> {
    pub state_dir: &'a Path,
    /// Legacy PM-rooted custody used only by compatibility APIs.
    pub workspace_dir: &'a Path,
}

/// Explicit versioned custody roots for new writes and checked reads. Legacy
/// bytes remain rooted at the daemon's PM directory; new bytes are rooted at
/// the resolved operational workspace.
pub struct ChatFileOperationalRoots<'a> {
    pub state_dir: &'a Path,
    pub legacy_workspace_dir: &'a Path,
    pub workspace_dir: &'a Path,
}

/// The daemon-minted id grammar — `chf-` + 32 lowercase hex. Checked at
/// every caller-supplied boundary so a forged id never reaches a path.
pub fn valid_upload_account_id(id: &str) -> bool {
    id.len() == 36
        && id.starts_with("acu-")
        && id[4..]
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

pub fn valid_native_thread_id(id: &str) -> bool {
    crate::proto::identifier(id, "conversation ID").is_ok()
}

pub fn valid_id(id: &str) -> bool {
    id.len() == 36
        && id.starts_with("chf-")
        && id[4..]
            .chars()
            .all(|c| c.is_ascii_hexdigit() && !c.is_ascii_uppercase())
}

/// Display basename: no path segments, no control characters, bounded.
/// The client's `name` is a hint only — this is the name that is stored
/// and shown; anything unsafe is rewritten, never trusted.
pub fn sanitize_name(name: &str) -> Result<String> {
    let base = name.rsplit(['/', '\\']).next().unwrap_or_default().trim();
    let clean: String = base
        .chars()
        .map(|c| if c.is_control() { ' ' } else { c })
        .collect::<String>()
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ");
    let cut: String = clean.chars().take(120).collect();
    if cut.is_empty() || cut == "." || cut == ".." {
        return Err(Error::rejected(
            "chat_file_upload: the file needs a usable name",
        ));
    }
    Ok(cut)
}

/// Extension (lowercase, without the dot) the name implies — "" when
/// none. Only the allowlisted set may be claimed.
fn claimed_ext(name: &str) -> String {
    name.rsplit_once('.')
        .map(|(_, e)| e.to_ascii_lowercase())
        .unwrap_or_default()
}

/// The first 8192 bytes, trimmed back to a UTF-8 boundary when the cut
/// falls inside a multibyte character (`error_len() == None`: the head
/// merely ends mid-char). Genuinely invalid bytes are left in, so the
/// sniff still calls them binary; the full-file decode stays the check.
fn sniff_head(bytes: &[u8]) -> &[u8] {
    let head = &bytes[..bytes.len().min(8192)];
    match std::str::from_utf8(head) {
        Err(e) if e.error_len().is_none() => &head[..e.valid_up_to()],
        _ => head,
    }
}

/// What the real bytes sniff as: text (including readable HTML and script
/// source), PDF, SVG, PNG/JPEG/WebP, or the refusal classes (executables,
/// archives, zip). A NUL in the head marks binary content even when the
/// bytes are valid UTF-8. `sniff_mime` is the wiki's magic-byte table.
fn sniffed_kind(bytes: &[u8]) -> &'static str {
    // A UTF-8 BOM is legal in an SVG/XML document and is not whitespace
    // to the wiki sniff; strip it for the shape check only.
    let bytes = bytes.strip_prefix(b"\xEF\xBB\xBF").unwrap_or(bytes);
    let sniffed = crate::wiki::sniff_mime(bytes);
    if let Some((_, kind)) = RASTER_KIND.iter().find(|(mime, _)| *mime == sniffed) {
        return kind;
    }
    match sniffed {
        "application/pdf" => "pdf",
        "image/svg+xml" => "svg",
        // `sniff_mime` folds UTF-8 text to text/plain and readable HTML to
        // text/html. Both are inert UTF-8 source here; a NUL in the head
        // still marks binary content.
        "text/plain" | "text/html" if !bytes.contains(&0) => "text",
        "text/plain" | "text/html" => "binary",
        other => other,
    }
}

/// The structured-text extensions, mapped to the MIME the board records.
/// All of them are UTF-8 text, so the write-time decode and secret scan are
/// the whole validation; nothing here is parsed by format.
const TEXT_EXTS: [(&str, &str); 10] = [
    ("txt", "text/plain"),
    ("md", "text/markdown"),
    ("markdown", "text/markdown"),
    ("csv", "text/csv"),
    ("tsv", "text/tab-separated-values"),
    ("json", "application/json"),
    ("jsonl", "application/x-ndjson"),
    ("yaml", "application/yaml"),
    ("yml", "application/yaml"),
    ("xml", "application/xml"),
];

/// The raster kinds delivered as native image pixels, keyed by the
/// extension a name may claim. The bytes must still sniff as the same
/// kind; an image with no recognised extension is accepted from its
/// bytes alone (the composer has no extension prefilter).
const IMAGE_EXTS: [(&str, &str); 4] = [
    ("png", "image/png"),
    ("jpg", "image/jpeg"),
    ("jpeg", "image/jpeg"),
    ("webp", "image/webp"),
];

/// The sniffed kind each delivered raster MIME is recorded as. This is the one
/// place the MIME↔kind relation lives; `sniffed_kind` and `check_kind` both
/// read it, so an extension and the bytes it must match cannot drift apart.
const RASTER_KIND: [(&str, &str); 3] = [
    ("image/png", "png"),
    ("image/jpeg", "jpeg"),
    ("image/webp", "webp"),
];

fn raster_kind_name(mime: &str) -> &'static str {
    RASTER_KIND
        .iter()
        .find(|(candidate, _)| *candidate == mime)
        .map(|(_, kind)| *kind)
        .unwrap_or("")
}

/// Extensions that are never attachable even when their bytes happen to
/// be valid UTF-8: executables, archives and media containers. The
/// composer has no prefilter, so this is the daemon's honest minimum —
/// the full-byte UTF-8/kind check remains the enforcement boundary for
/// everything else.
const REFUSED_EXTS: [&str; 30] = [
    "exe", "dll", "so", "dylib", "bin", "com", "msi", "msp", "wasm", "class", "jar", "zip", "tar",
    "gz", "tgz", "bz2", "xz", "zst", "7z", "rar", "iso", "dmg", "deb", "rpm", "apk", "aab", "bmp",
    "ico", "tif", "tiff",
];

/// Media/container extensions the daemon refuses by name even after the
/// visual kinds above were considered (the image decoder cannot speak
/// them, and retaining them would imply a delivery it cannot make).
const REFUSED_MEDIA_EXTS: [&str; 13] = [
    "heic", "heif", "avif", "mp4", "m4v", "mov", "avi", "mkv", "webm", "mp3", "wav", "flac", "ogg",
];

/// The claimed extension must match the real bytes; `mime` is the
/// stored content type. Refuses binary/off-list content (GIF, archives,
/// executables, corrupt/empty magic). HTML and script source are inert UTF-8
/// text, never rendered or executed. A name with no recognised
/// extension is classified from its bytes alone, so the composer needs
/// no extension prefilter: ordinary UTF-8 text, SVG source, PDF, PNG,
/// JPEG and WebP are attachable, and everything else refuses.
fn check_kind(name: &str, bytes: &[u8]) -> Result<&'static str> {
    let ext = claimed_ext(name);
    let ext = ext.as_str();
    let sniffed = sniffed_kind(bytes);
    if ext == "gif" || sniffed == "image/gif" {
        return Err(Error::rejected(format!(
            "chat_file_upload refused '{name}': GIF is not a supported visual kind — \
             use PNG, JPEG, WebP or SVG"
        )));
    }
    if REFUSED_EXTS.contains(&ext) || REFUSED_MEDIA_EXTS.contains(&ext) {
        return Err(Error::rejected(format!(
            "chat_file_upload refused '{name}': '.{ext}' is not an attachable kind — \
             expected UTF-8 text, SVG, PDF, PNG, JPEG or WebP"
        )));
    }
    if let Some((_, mime)) = IMAGE_EXTS.iter().find(|(candidate, _)| *candidate == ext) {
        if sniffed != raster_kind_name(mime) {
            return Err(Error::rejected(format!(
                "chat_file_upload refused '{name}': a '.{ext}' file must sniff as \
                 its declared kind — the bytes did not (extension and client MIME \
                 are never the enforcement boundary)"
            )));
        }
        return Ok(mime);
    }
    if ext == "svg" {
        if sniffed != "svg" {
            return Err(Error::rejected(format!(
                "chat_file_upload refused '{name}': a '.svg' file must sniff as \
                 its declared kind — the bytes did not (extension and client MIME \
                 are never the enforcement boundary)"
            )));
        }
        return Ok("image/svg+xml");
    }
    if ext == "pdf" {
        if sniffed != "pdf" {
            return Err(Error::rejected(format!(
                "chat_file_upload refused '{name}': a '.pdf' file must sniff as \
                 its declared kind — the bytes did not (extension and client MIME \
                 are never the enforcement boundary)"
            )));
        }
        return Ok("application/pdf");
    }
    if let Some((_, mime)) = TEXT_EXTS.iter().find(|(candidate, _)| *candidate == ext) {
        if sniffed != "text" {
            return Err(Error::rejected(format!(
                "chat_file_upload refused '{name}': a '.{ext}' file must sniff as \
                 its declared kind — the bytes did not (extension and client MIME \
                 are never the enforcement boundary)"
            )));
        }
        return Ok(mime);
    }
    // No recognised extension: the bytes decide. This is what lets the
    // operator pick any file and have the daemon classify it.
    match sniffed {
        "text" => Ok("text/plain"),
        "svg" => Ok("image/svg+xml"),
        "png" => Ok("image/png"),
        "jpeg" => Ok("image/jpeg"),
        "webp" => Ok("image/webp"),
        "pdf" => Ok("application/pdf"),
        other => Err(Error::rejected(format!(
            "chat_file_upload refused '{name}': the bytes sniff as '{other}', which \
             is not an attachable kind — expected UTF-8 text, SVG, PDF, PNG, JPEG \
             or WebP"
        ))),
    }
}

/// The extracted text of one retained attachment, from the exact bytes the
/// caller already verified against the row's size and digest. Text kinds are
/// their own text; a PDF is read through the same bounded `pdftotext` seam the
/// wiki ingest uses, so an unreadable or text-free PDF refuses instead of
/// becoming an attachment the assistant cannot read.
fn attachment_text(name: &str, mime: &str, bytes: &[u8]) -> Result<String> {
    if mime != "application/pdf" {
        if !text_kind(mime) {
            return Err(Error::rejected(format!(
                "attachment '{name}' is not a text source"
            )));
        }
        if bytes.contains(&0) {
            return Err(Error::rejected(format!(
                "chat_file_upload '{name}': the bytes contain NUL — that is binary \
                 content, not text"
            )));
        }
        let text = std::str::from_utf8(bytes)
            .map_err(|e| {
                Error::rejected(format!("chat_file_upload '{name}': not UTF-8 text: {e}"))
            })?
            .to_string();
        // SVG source is retained and read as inert text. Rendering it is a
        // separate proof: `attachment_image::rasterize_svg` parses the source
        // with the linked XML parser and refuses it before any renderer runs
        // when it carries script, markup, animation or an external reference.
        return Ok(text);
    }
    pdf_attachment_text(PDFTOTEXT, name, bytes)
}

/// The one content gate every retained kind passes at upload and at
/// every readiness check: text/SVG extract and scan; raster images prove
/// their signature and decode within the delivery bound. Only those
/// kinds are reachable here — `check_kind` has already classified the
/// bytes.
fn checked_attachment_body(name: &str, mime: &str, bytes: &[u8]) -> Result<()> {
    if text_kind(mime) {
        checked_attachment_text(name, mime, bytes)?;
        return Ok(());
    }
    if crate::attachment_image::raster_mime(mime) {
        return crate::attachment_image::validate_raster(bytes, mime)
            .map_err(|e| Error::rejected(format!("chat_file_upload refused '{name}': {e}")));
    }
    Err(Error::rejected(format!(
        "chat_file_upload refused '{name}': '{mime}' is not a supported attachment kind"
    )))
}

/// The converter a PDF attachment is read through (poppler-utils).
const PDFTOTEXT: &str = "pdftotext";

/// Read a PDF through `program`. A converter that cannot start is a missing
/// install, said as such with its remedy — never reported as a bad PDF.
fn pdf_attachment_text(program: &str, name: &str, bytes: &[u8]) -> Result<String> {
    use std::io::Write;
    let mut staged = tempfile::NamedTempFile::new().map_err(|e| {
        Error::rejected(format!(
            "chat_file_upload '{name}': staging the PDF failed: {e}"
        ))
    })?;
    staged
        .write_all(bytes)
        .and_then(|()| staged.flush())
        .map_err(|e| {
            Error::rejected(format!(
                "chat_file_upload '{name}': staging the PDF failed: {e}"
            ))
        })?;
    let (output, bounds) = crate::proc::run_bounded_limited(
        std::process::Command::new(program)
            .args(["-enc", "UTF-8", "-nopgbrk"])
            .arg(staged.path())
            .arg("-"),
        std::time::Duration::from_secs(20),
        CHAT_FILE_TEXT_CAP,
    )
    .map_err(|e| match e {
        crate::proc::BoundedError::Spawn(ref io) if io.kind() == std::io::ErrorKind::NotFound => {
            Error::rejected(format!(
                "chat_file_upload refused '{name}': PDF text extraction is unavailable on \
                 this host because `{program}` is not installed (install poppler-utils); \
                 the PDF itself was not judged"
            ))
        }
        e => Error::rejected(format!(
            "chat_file_upload refused '{name}': the PDF could not be read: {e}"
        )),
    })?;
    if bounds.stdout_exceeded {
        return Err(Error::rejected(format!(
            "chat_file_upload refused '{name}': the PDF's text exceeds the {CHAT_FILE_TEXT_CAP}-byte cap"
        )));
    }
    if !output.status.success() {
        return Err(Error::rejected(format!(
            "chat_file_upload refused '{name}': the PDF is corrupt, encrypted or \
             otherwise unreadable"
        )));
    }
    let text = String::from_utf8(output.stdout).map_err(|_| {
        Error::rejected(format!(
            "chat_file_upload refused '{name}': the PDF's text is not UTF-8"
        ))
    })?;
    if text.trim().is_empty() {
        return Err(Error::rejected(format!(
            "chat_file_upload refused '{name}': the PDF has no extractable text — \
             a scanned or image-only PDF needs OCR, which is not available yet"
        )));
    }
    Ok(text)
}

/// A row's declared MIME must still match what its bytes sniff as. Upload
/// proves it once; readiness and every read prove it again, because a row is
/// reached through paths that do not share the readiness helper — the Home
/// operator read goes straight from the digest check to `read_projection`.
fn prove_declared_kind(name: &str, mime: &str, bytes: &[u8]) -> Result<()> {
    let declared = check_kind(name, sniff_head(bytes)).map_err(|e| {
        Error::rejected(format!(
            "the '{name}' attachment's bytes do not match its declared kind: {e}"
        ))
    })?;
    if declared != mime {
        return Err(Error::rejected(format!(
            "the '{name}' attachment declares '{mime}' but its bytes sniff as '{declared}'"
        )));
    }
    Ok(())
}

/// The one gate an attachment's text passes before it is retained, before a
/// send references it, and before a read returns it: extract, then scan for
/// credentials. The same bytes therefore produce the same verdict at every
/// boundary.
fn checked_attachment_text(name: &str, mime: &str, bytes: &[u8]) -> Result<String> {
    let text = attachment_text(name, mime, bytes)?;
    crate::secret::guard(&format!("chat-file/{name}"), &text)?;
    Ok(text)
}

/// `true` for the kinds `chat_file_read` returns text for: the structured text
/// kinds, SVG source, and a PDF, whose text is extracted under the same cap.
pub fn text_kind(mime: &str) -> bool {
    mime == "application/pdf"
        || mime == "image/svg+xml"
        || matches!(
            mime,
            "text/plain"
                | "text/markdown"
                | "text/csv"
                | "text/tab-separated-values"
                | "application/json"
                | "application/x-ndjson"
                | "application/yaml"
                | "application/xml"
        )
}

/// `true` for every kind that can be delivered to an image-capable
/// model as native image pixels (SVG through the bounded rasterizer).
pub fn visual_kind(mime: &str) -> bool {
    crate::attachment_image::visual_mime(mime)
}

/// One `chat_file_put_for_user` call: the scope it lands in, the owner it binds
/// to, and the caller's own delivery proof for the exact bytes about to be
/// published. Grouped so the retention call keeps a readable signature.
pub struct ChatFileUpload<'a, F> {
    pub scope: &'a str,
    pub context_id: &'a str,
    pub owner: (&'a str, &'a str),
    pub deliverable: F,
}

impl Store {
    /// Resolve a durable account for a server-verified principal. The principal
    /// is hashed before storage; display names and caller-supplied labels must
    /// never be passed here. Concurrent registration converges on one ID.
    pub fn chat_upload_account(&self, principal_hash: &str, authority: &str) -> Result<String> {
        if principal_hash.len() != 64
            || !principal_hash
                .bytes()
                .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
            || authority.is_empty()
            || authority.len() > 48
            || !authority
                .bytes()
                .all(|b| b.is_ascii_lowercase() || b == b'-')
        {
            return Err(Error::rejected("upload account principal is malformed"));
        }
        self.write_tx(|conn| {
            conn.execute(
                "INSERT INTO chat_upload_accounts(id, principal_hash, authority, created) \
                 VALUES(?,?,?,?) ON CONFLICT(principal_hash) DO NOTHING",
                params![
                    format!("acu-{}", uuid::Uuid::new_v4().simple()),
                    principal_hash,
                    authority,
                    now()
                ],
            )?;
            conn.query_row(
                "SELECT id FROM chat_upload_accounts WHERE principal_hash=?",
                [principal_hash],
                |row| row.get(0),
            )
            .map_err(Into::into)
        })
    }

    /// Whether a canonical account ID names a durable registered principal.
    pub fn chat_upload_account_registered(&self, id: &str) -> Result<bool> {
        if id.len() != 36
            || !id.starts_with("acu-")
            || !id[4..]
                .bytes()
                .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
        {
            return Ok(false);
        }
        let conn = self.conn();
        Ok(conn.query_row(
            "SELECT EXISTS(SELECT 1 FROM chat_upload_accounts WHERE id=?)",
            [id],
            |row| row.get(0),
        )?)
    }

    /// Look up an account already established by an authenticated native
    /// operation. Unlike registration this never creates authority.
    pub fn existing_chat_upload_account(&self, principal_hash: &str) -> Result<Option<String>> {
        let conn = self.conn();
        conn.query_row(
            "SELECT id FROM chat_upload_accounts WHERE principal_hash=?",
            [principal_hash],
            |row| row.get(0),
        )
        .optional()
        .map_err(Into::into)
    }

    /// The staged upload lands as a retained attachment. `tmp` must be
    /// a regular file directly under `<state>/wiki-uploads/` (the
    /// shared staging dir the board writes): the caller's parent is
    /// canonicalized so `..`/symlinked ancestors cannot escape, and the
    /// bytes are then read through the server-owned staging directory
    /// opened once (no-follow) with the leaf opened relative to that
    /// descriptor (no-follow, non-blocking) — a caller-controlled
    /// ancestor alias substituted after the check cannot redirect the
    /// read, and a symlink/FIFO/device leaf is refused. The
    /// store never deletes the caller's source `tmp` — it does not
    /// create it and cannot prove it owns it; the caller (the board
    /// route, or a direct RPC caller) owns that cleanup.
    ///
    /// The source is read with a bounded no-follow/nonblocking open
    /// (at most [`CHAT_FILE_MAX_BYTES`] + 1 bytes), the exact bytes
    /// read are written to an anonymous custody stage, and only those
    /// bytes are published — the checked bytes are the published bytes.
    /// The digest, kind, UTF-8 and secret checks run before publication.
    /// Retained bytes are workspace custody only; there is no state-dir
    /// fallback.
    ///
    /// `scope` is the stored provenance label the daemon derived, never
    /// a request field: `home` for the operator's own chat, or
    /// [`ChatFile::app_scope`]'s encoding of the verified installation
    /// and conversation with the proven context in `context_id`.
    /// Idempotent by (sha256, scope, context_id): same bytes in the same
    /// scope return the same row; different scope is a different row.
    pub fn chat_file_put_in_workspace(
        &self,
        roots: ChatFileStorageRoots<'_>,
        tmp: &Path,
        name: &str,
        scope: &str,
        context_id: &str,
        uploader: &str,
    ) -> Result<ChatFile> {
        let state_dir = roots.state_dir;
        let root = workspace_blob_dir(roots.workspace_dir, true)?
            .ok_or_else(|| Error::rejected("workspace custody directory is unavailable"))?;
        let name = sanitize_name(name)?;
        // The caller's path names a leaf under the staging dir and
        // proves (by canonicalized parent) that it claims that dir; the
        // bytes are then read through the server-owned staging
        // directory itself, never through the caller's alias, so a
        // substituted ancestor cannot redirect the read after the check.
        let Some(src) = open_upload_source(state_dir, tmp)? else {
            return Err(Error::rejected(format!(
                "chat_file_upload refused: the staged upload {} vanished",
                tmp.display()
            )));
        };
        let meta = src
            .metadata()
            .map_err(|e| Error::rejected(format!("chat_file_upload tmp {}: {e}", tmp.display())))?;
        if !meta.is_file() {
            return Err(Error::rejected(
                "chat_file_upload refused: tmp is not a regular file",
            ));
        }
        if meta.len() == 0 {
            return Err(Error::rejected(
                "chat_file_upload refused: the file is empty",
            ));
        }
        if meta.len() > CHAT_FILE_MAX_BYTES {
            return Err(Error::rejected(format!(
                "chat_file_upload refused: {} bytes over the {}-byte cap",
                meta.len(),
                CHAT_FILE_MAX_BYTES
            )));
        }

        // Serialize accounting, publication, and metadata commit across
        // processes. Acquire only after the confined source and its size
        // are validated, but before allocating the bounded upload buffer.
        // Replays remain protected by the same lock and do not allocate
        // another custody object.
        let _quota_lock = acquire_workspace_quota_lock(&root)?;

        // Read the source through the opened descriptor with a hard cap
        // — never an unbounded `fs::copy` — so a source growing after
        // the metadata check cannot consume unbounded disk. The bytes
        // read are the bytes checked and the bytes published.
        let bytes = read_bounded_file(&src, CHAT_FILE_MAX_BYTES)?;
        if bytes.len() as u64 != meta.len() {
            return Err(Error::rejected(
                "chat_file_upload refused: the staged upload changed while it was read",
            ));
        }
        let sha256 = sha256_hex(&bytes);
        let head = sniff_head(&bytes);
        let mime = check_kind(&name, head)?.to_string();
        // Every kind carries its read gate before retention: text/SVG is
        // extracted and scanned for credentials, a PDF through the
        // bounded converter, and a raster image decodes within the
        // delivery bound — the same check a read runs.
        checked_attachment_body(&name, &mime, &bytes)?;

        let existing = {
            let conn = self.conn();
            Self::chat_file_by_sha_in(&*conn, &sha256, scope, context_id)?
        };
        if let Some(existing) = existing {
            if let Some(stored) = open_blob_at(&root, &existing.sha256)? {
                let actual = read_bounded_file(&stored, CHAT_FILE_MAX_BYTES)?;
                if actual.len() as u64 != existing.size || sha256_hex(&actual) != existing.sha256 {
                    return Err(Error::rejected(
                        "existing workspace attachment bytes failed digest verification",
                    ));
                }
                return Ok(existing);
            }
        }
        enforce_workspace_quota(self, &root, roots.workspace_dir, scope, bytes.len() as u64)?;

        // Anonymous custody stage: write exactly the checked bytes and
        // re-read them bounded, so what is published is provably what
        // was checked. The stage has no name, so nothing is left behind
        // on any return path.
        let stage = write_stage_at(&root, &bytes)?;
        if stage.read_back(CHAT_FILE_MAX_BYTES)? != bytes {
            return Err(Error::rejected(
                "chat_file_upload refused: the custody stage did not match the checked bytes",
            ));
        }

        // Publish content-addressed, never overwriting and never
        // directly at the final name: a link of the stage's own inode is
        // atomic, and a racing writer that landed the same digest first
        // wins — the existing blob is then verified and a mismatch
        // refuses the upload rather than replacing it.
        publish_blob_at(&stage, &sha256, bytes.len() as u64)?;

        // The row: idempotent on (sha256, scope, context_id) — a retry
        // reads the row it already made.
        self.write_tx(|conn| {
            let tx = &mut *conn;
            if let Some(existing) = Self::chat_file_by_sha_in(tx, &sha256, scope, context_id)? {
                return Ok(existing);
            }
            let file = ChatFile {
                id: format!("chf-{}", uuid::Uuid::new_v4().simple()),
                sha256,
                size: bytes.len() as u64,
                mime,
                name,
                scope: scope.to_string(),
                context_id: context_id.to_string(),
                uploader: uploader.to_string(),
                user_id: None,
                thread_id: None,
                location_version: None,
                created: now(),
            };
            tx.execute(
                "INSERT INTO chat_files(id,sha256,size,mime,name,scope,context_id,uploader,created)
                 VALUES(?,?,?,?,?,?,?,?,?)",
                params![
                    file.id,
                    file.sha256,
                    file.size as i64,
                    file.mime,
                    file.name,
                    file.scope,
                    file.context_id,
                    file.uploader,
                    file.created
                ],
            )?;
            Ok(file)
        })
    }

    /// Retain a new original in the operational `users/<id>/threads/<id>/uploads`
    /// tree. The legacy PM root is used only for the shared quota lock; the
    /// anonymous custody stage and final hard link are on the destination
    /// operational filesystem, and ownership is versioned in SQLite.
    pub fn chat_file_put_for_user<F>(
        &self,
        roots: ChatFileOperationalRoots<'_>,
        tmp: &Path,
        name: &str,
        plan: ChatFileUpload<'_, F>,
    ) -> Result<ChatFile>
    where
        F: Fn(&str, &[u8]) -> Result<()>,
    {
        let ChatFileUpload {
            scope,
            context_id,
            owner,
            deliverable,
        } = plan;
        let (user_id, thread_id) = owner;
        if !valid_upload_account_id(user_id) || !valid_native_thread_id(thread_id) {
            return Err(Error::rejected(
                "chat upload requires a registered account and verified native conversation",
            ));
        }
        let legacy_root = workspace_blob_dir(roots.legacy_workspace_dir, true)?
            .ok_or_else(|| Error::rejected("legacy quota-lock directory is unavailable"))?;
        let name = sanitize_name(name)?;
        let Some(src) = open_upload_source(roots.state_dir, tmp)? else {
            return Err(Error::rejected("chat upload staging file is missing"));
        };
        let meta = src.metadata()?;
        if !meta.is_file() || meta.len() == 0 || meta.len() > CHAT_FILE_MAX_BYTES {
            return Err(Error::rejected(
                "chat upload must be a nonempty regular file within the size cap",
            ));
        }
        let _quota_lock = acquire_workspace_quota_lock(&legacy_root)?;
        let bytes = read_bounded_file(&src, CHAT_FILE_MAX_BYTES)?;
        if bytes.len() as u64 != meta.len() {
            return Err(Error::rejected(
                "chat upload staging changed while it was read",
            ));
        }
        let sha256 = sha256_hex(&bytes);
        let mime = check_kind(&name, sniff_head(&bytes))?.to_string();
        checked_attachment_body(&name, &mime, &bytes)?;
        // The caller's own delivery proof runs on the exact bytes it is about
        // to report, before dedup can return an older row and before any
        // custody or quota is committed: a visual kind that cannot be
        // screened, rendered or admitted by the selected model is refused
        // here, so nothing is retained, charged, or reported ready — including
        // a re-upload of a file whose model or renderer has since changed.
        deliverable(&mime, &bytes)?;
        if let Some(existing) =
            self.chat_file_by_user_sha(&sha256, scope, context_id, user_id, thread_id)?
        {
            let actual = read_user_attachment(roots.workspace_dir, &existing)?;
            self.chat_file_ready_checked_bytes(&existing, actual)?;
            return Ok(existing);
        }
        enforce_workspace_quota(
            self,
            &legacy_root,
            roots.workspace_dir,
            scope,
            bytes.len() as u64,
        )?;
        let id = format!("chf-{}", uuid::Uuid::new_v4().simple());
        let users = workspace_users_dir(roots.workspace_dir, true)?
            .ok_or_else(|| Error::rejected("operational users directory is unavailable"))?;
        let target = open_user_attachment_dir(&users, user_id, thread_id, &id, true)?
            .ok_or_else(|| Error::rejected("operational attachment directory is unavailable"))?;
        // Stage on the destination filesystem: immutable linkat publication
        // must not depend on the tracker and operational workspace sharing a
        // device. The legacy root remains only the shared quota lock/census.
        let stage = write_stage_at(&target, &bytes)?;
        if stage.read_back(CHAT_FILE_MAX_BYTES)? != bytes {
            return Err(Error::rejected(
                "chat upload custody stage changed before publication",
            ));
        }
        publish_attachment_at(&stage, &target, &name)?;
        self.write_tx(|conn| {
            if let Some(existing) = Self::chat_file_by_user_sha_in(
                conn, &sha256, scope, context_id, user_id, thread_id,
            )? {
                return Ok(existing);
            }
            let file = ChatFile {
                id,
                sha256,
                size: bytes.len() as u64,
                mime,
                name,
                scope: scope.to_string(),
                context_id: context_id.to_string(),
                uploader: user_id.to_string(),
                user_id: Some(user_id.to_string()),
                thread_id: Some(thread_id.to_string()),
                location_version: Some(1),
                created: now(),
            };
            conn.execute(
                "INSERT INTO chat_files(
                   id,sha256,size,mime,name,scope,context_id,uploader,created,
                   user_id,thread_id,location_version)
                 VALUES(?,?,?,?,?,?,?,?,?,?,?,?)",
                params![
                    file.id,
                    file.sha256,
                    file.size as i64,
                    file.mime,
                    file.name,
                    file.scope,
                    file.context_id,
                    file.uploader,
                    file.created,
                    file.user_id,
                    file.thread_id,
                    file.location_version,
                ],
            )?;
            Ok(file)
        })
    }

    fn chat_file_by_user_sha(
        &self,
        sha256: &str,
        scope: &str,
        context_id: &str,
        user_id: &str,
        thread_id: &str,
    ) -> Result<Option<ChatFile>> {
        let conn = self.conn();
        Self::chat_file_by_user_sha_in(&*conn, sha256, scope, context_id, user_id, thread_id)
    }

    fn chat_file_by_user_sha_in(
        tx: &impl super::StoreConn,
        sha256: &str,
        scope: &str,
        context_id: &str,
        user_id: &str,
        thread_id: &str,
    ) -> Result<Option<ChatFile>> {
        Ok(tx
            .query_row(
                "SELECT id,sha256,size,mime,name,scope,context_id,uploader,created,
                        user_id,thread_id,location_version
                 FROM chat_files WHERE sha256=? AND scope=? AND context_id=?
                   AND user_id=? AND thread_id=? AND location_version=1",
                params![sha256, scope, context_id, user_id, thread_id],
                row_chat_file,
            )
            .optional()?)
    }

    fn chat_file_by_sha_in(
        tx: &impl super::StoreConn,
        sha256: &str,
        scope: &str,
        context_id: &str,
    ) -> Result<Option<ChatFile>> {
        Ok(tx
            .query_row(
                "SELECT id,sha256,size,mime,name,scope,context_id,uploader,created,
                        user_id,thread_id,location_version
                 FROM chat_files WHERE sha256=? AND scope=? AND context_id=?
                   AND user_id IS NULL AND thread_id IS NULL",
                params![sha256, scope, context_id],
                row_chat_file,
            )
            .optional()?)
    }

    /// The retained row for `id`, `None` when unknown.
    pub fn chat_file(&self, id: &str) -> Result<Option<ChatFile>> {
        let conn = self.conn();
        Ok(conn
            .query_row(
                "SELECT id,sha256,size,mime,name,scope,context_id,uploader,created,
                        user_id,thread_id,location_version
                 FROM chat_files WHERE id=?",
                [id],
                row_chat_file,
            )
            .optional()?)
    }

    /// The raw persisted app stamp of `message_id`'s enqueue entry —
    /// exactly what was stored at send time, without the live re-proof
    /// [`Store::message_app`] adds. The stamp is provenance, never
    /// authority: a caller that needs the binding to still hold must
    /// re-prove the context through [`Store::message_app`] or the
    /// context proof. Lives here, beside the scoped-file guard, because
    /// the scoped read needs to tell an installation-only binding
    /// (absent context) apart from a stale stamped context.
    pub fn message_app_stamp(&self, message_id: &str) -> Result<Option<Value>> {
        let conn = self.conn();
        Self::entry_app_in(&conn, message_id)
    }

    /// Workspace-rooted read of a row the caller already resolved and
    /// proved: the digest-verified bytes projected as bounded text. An
    /// existing symlink, FIFO, directory or corrupt blob refuses, and a
    /// missing blob refuses — there is no other custody to fall back to.
    pub fn chat_file_read_row_in_workspace(
        &self,
        workspace_dir: &Path,
        file: &ChatFile,
    ) -> Result<Value> {
        file.read_projection(read_workspace_blob(workspace_dir, file)?)
    }

    /// Read versioned custody without crossing between the legacy PM
    /// root and the operational account tree.
    pub fn chat_file_read_row_in_roots(
        &self,
        legacy_workspace: &Path,
        workspace: &Path,
        file: &ChatFile,
    ) -> Result<Value> {
        match file.location_version {
            Some(1) => {
                validate_operational_row(file)?;
                file.read_projection(read_user_attachment(workspace, file)?)
            }
            None | Some(0) => {
                validate_legacy_row(file)?;
                self.chat_file_read_row_in_workspace(legacy_workspace, file)
            }
            _ => Err(Error::rejected(
                "attachment location version is unsupported",
            )),
        }
    }

    /// Checked readiness for one retained row against the bytes on disk:
    /// the row must be an attachable kind within `cap` (clamped to
    /// [`CHAT_FILE_MAX_BYTES`]; a larger row refuses, never truncates),
    /// the workspace blob must exist as a regular file and its bounded
    /// content must still match the declared size and digest, sniff as
    /// its declared kind, pass the text/secret gate (or decode as a
    /// bounded raster image). Returns the exact checked bytes. This proves bytes only — scope,
    /// provenance and capability stay the caller's proof, and a caller
    /// holding an authorized operation must call this while that
    /// operation is still open.
    pub fn chat_file_ready_checked_in_workspace(
        &self,
        workspace_dir: &Path,
        file: &ChatFile,
        cap: u64,
    ) -> Result<Vec<u8>> {
        let cap = cap.min(CHAT_FILE_MAX_BYTES);
        if !text_kind(&file.mime) && !visual_kind(&file.mime) {
            return Err(Error::rejected(format!(
                "attachment '{}' is not a ready attachment — it is neither text/PDF \
                 nor a supported visual kind",
                file.id
            )));
        }
        if file.size > cap {
            return Err(Error::rejected(format!(
                "attachment '{}' is {} bytes — over the {cap}-byte read cap",
                file.id, file.size
            )));
        }
        let bytes = read_workspace_blob(workspace_dir, file)?;
        self.chat_file_ready_checked_bytes(file, bytes)
    }

    pub fn chat_file_ready_checked_in_roots(
        &self,
        legacy_workspace: &Path,
        workspace: &Path,
        file: &ChatFile,
        cap: u64,
    ) -> Result<Vec<u8>> {
        let cap = cap.min(CHAT_FILE_MAX_BYTES);
        if !text_kind(&file.mime) && !visual_kind(&file.mime) {
            return Err(Error::rejected(format!(
                "attachment '{}' is not a ready attachment — it is neither text/PDF \
                 nor a supported visual kind",
                file.id
            )));
        }
        if file.size > cap {
            return Err(Error::rejected(format!(
                "attachment '{}' is {} bytes — over the {cap}-byte read cap",
                file.id, file.size
            )));
        }
        match file.location_version {
            Some(1) => {
                validate_operational_row(file)?;
                self.chat_file_ready_checked_bytes(file, read_user_attachment(workspace, file)?)
            }
            None | Some(0) => {
                validate_legacy_row(file)?;
                self.chat_file_ready_checked_in_workspace(legacy_workspace, file, cap)
            }
            _ => Err(Error::rejected(
                "attachment location version is unsupported",
            )),
        }
    }

    fn chat_file_ready_checked_bytes(&self, file: &ChatFile, bytes: Vec<u8>) -> Result<Vec<u8>> {
        if bytes.is_empty() {
            return Err(Error::rejected(format!(
                "attachment '{}' is not ready — the retained file is empty",
                file.id
            )));
        }
        // The same kind proof the upload and every read run.
        prove_declared_kind(&file.name, &file.mime, &bytes)
            .map_err(|e| Error::rejected(format!("attachment '{}' is not ready — {e}", file.id)))?;
        // Readiness is the read gate: text/SVG must still extract and
        // pass the secret scan (a PDF through the bounded converter), and
        // a raster image must still decode within the delivery bound.
        checked_attachment_body(&file.name, &file.mime, &bytes)
            .map_err(|e| Error::rejected(format!("attachment '{}' is not ready — {e}", file.id)))?;
        Ok(bytes)
    }
}

fn row_chat_file(r: &rusqlite::Row<'_>) -> rusqlite::Result<ChatFile> {
    Ok(ChatFile {
        id: r.get(0)?,
        sha256: r.get(1)?,
        size: r.get::<_, i64>(2)? as u64,
        mime: r.get(3)?,
        name: r.get(4)?,
        scope: r.get(5)?,
        context_id: r.get(6)?,
        uploader: r.get(7)?,
        created: r.get(8)?,
        user_id: r.get(9)?,
        thread_id: r.get(10)?,
        location_version: r.get(11)?,
    })
}

/// sha256 of a byte slice, lowercase hex.
fn sha256_hex(bytes: &[u8]) -> String {
    use sha2::Digest;
    sha2::Sha256::digest(bytes)
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

/// The digest grammar a stored row must carry: 64 lowercase hex chars.
fn valid_digest(sha256: &str) -> bool {
    sha256.len() == 64
        && sha256
            .chars()
            .all(|c| c.is_ascii_hexdigit() && !c.is_ascii_uppercase())
}

/// A digest to name a custody entry — validated stored data, never
/// request data. A malformed digest refuses before any name is built.
fn validated_digest(sha256: &str) -> Result<&str> {
    if !valid_digest(sha256) {
        return Err(Error::rejected(
            "the retained row carries a malformed digest — refusing to derive a path from it",
        ));
    }
    Ok(sha256)
}

/// Open the workspace custody and read the row's blob, digest-verified.
/// A genuinely absent custody directory or blob refuses (the retained
/// bytes are missing); an aliased, non-regular or corrupt entry refuses.
fn validate_operational_row(file: &ChatFile) -> Result<()> {
    let user_id = file.user_id.as_deref().unwrap_or_default();
    let thread_id = file.thread_id.as_deref().unwrap_or_default();
    if !valid_upload_account_id(user_id)
        || !valid_native_thread_id(thread_id)
        || !valid_id(&file.id)
    {
        return Err(Error::rejected(
            "new-format attachment has malformed account, conversation or attachment ownership",
        ));
    }
    match ChatFile::parse_scope(&file.scope)? {
        None => file.home_scope()?,
        Some((_, conversation)) if conversation == thread_id => {}
        Some(_) => {
            return Err(Error::rejected(
                "new-format app attachment location does not match its conversation scope",
            ));
        }
    }
    Ok(())
}

fn validate_legacy_row(file: &ChatFile) -> Result<()> {
    if file.user_id.is_some() || file.thread_id.is_some() {
        return Err(Error::rejected(
            "legacy attachment unexpectedly carries new-format ownership metadata",
        ));
    }
    Ok(())
}

#[cfg(all(test, target_os = "linux"))]
mod tests;
