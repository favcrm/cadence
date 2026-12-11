//! CAD-914 resumable wiki copy.
//!
//! One job is a manifest plus staged bytes under `<state>/wiki-transfers/`.
//! Publication uses the existing wiki write, mkdir and put_blob calls, one
//! entry at a time. The folder is not an atomic transaction.
//!
//! Crash boundaries:
//! - staged bytes are fsynced before the Store `received` row moves forward;
//!   a later call trusts the regular file when the row lags;
//! - `unresolved` is written before `write`, `mkdir`, or `put_blob`. A crash
//!   in the writer is not a fresh `pending` entry. An unresolved attempt
//!   reconciles only an actually committed matching revision and hash; it
//!   does not publish again when the residue disappears;
//! - an empty manifest root is complete only after `committed_dir` proves
//!   it. An uncommitted root, or a crash after the root attempt marker, stays
//!   open and is not repair-committed;
//! - a wiki commit that lands without its final outcome row is recognized from
//!   the committed tree, not the worktree, and is not published again.
//!   Desired bytes that are absent or different in HEAD stay `unresolved`
//!   and keep their staged input; apply does not commit them itself;
//! - index coverage is computed from the live page revisions and the
//!   committed search snapshot. It is `pending` until those revisions are
//!   in the current tree's index, `superseded` when a later write replaced
//!   them, and never `covered` for a failed or conflicting extraction.
//! - a generated extraction page is recognized only by its header. Markers in
//!   the extracted body are not a source hash or extraction status.
//!
//! [`Manifest`] and [`ManifestEntry`] are the CLI wire types. [`manifest_digest`]
//! hashes the canonical JSON of a path-sorted manifest.

use std::fs::{self, File, OpenOptions};
use std::io::{Read, Seek, SeekFrom, Write};
use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt};
use std::path::{Path, PathBuf};

use base64::{engine::general_purpose::STANDARD, Engine};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};

use super::{allowed, ls, mkdir, read, vault_dir, Caller, Op};
use crate::error::{Error, Result};
use crate::issue::Pm;
use crate::store::wiki_transfers::{self, EntryOutcome, EntryRow, JobHead};
use crate::store::Store;

mod export_read;
mod manifest;
mod publish;

pub use manifest::{admit_manifest, canonical_manifest_json, manifest_digest};
use manifest::{full_path, pin_live, recheck_job_paths, refuse_special, sha_ok};
use publish::{
    blob_is_pdf, committed_dir, generated_extraction_status, page_matches, publish_entry,
    reconcile_fenced, Published,
};
#[cfg(test)]
use publish::{note_attempt, publication, reconcile_match, Publication};

/// Manifest schema this daemon accepts.
pub const MANIFEST_VERSION: u32 = 1;
/// Largest manifest, serialized.
pub const MAX_MANIFEST_BYTES: usize = 256 * 1024;
/// Largest entry list.
pub const MAX_ENTRIES: usize = 256;
/// Largest one file, before the configured wiki caps.
pub const MAX_FILE_BYTES: u64 = 100 * 1024 * 1024;
/// Largest sum of file sizes in one manifest.
pub const MAX_TOTAL_BYTES: u64 = 256 * 1024 * 1024;
/// Decoded chunk and export slice cap. Keeps a JSON reply under the native line bound.
pub const MAX_CHUNK_BYTES: usize = 16_384;
/// Entry id and job-relative path limits.
pub const MAX_ID_LEN: usize = 80;
pub const MAX_PATH_LEN: usize = 512;
pub const MAX_SOURCE_ID_LEN: usize = 128;
/// Status page size. Default and maximum are the same.
pub const STATUS_PAGE_MAX: u64 = 32;
/// Private staging directory under the daemon state dir.
pub const STAGING_DIR: &str = "wiki-transfers";
/// Implicit-root fence: mkdir has not been attempted.
const ROOT_FRESH: &str = "fresh";
/// Implicit-root fence: an uncommitted root was seen, or mkdir was attempted.
const ROOT_UNRESOLVED: &str = "unresolved";
/// Implicit-root fence: HEAD contains the directory.
const ROOT_PROVED: &str = "proved";

/// One file or directory in a transfer manifest.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct ManifestEntry {
    pub id: String,
    pub path: String,
    pub kind: String,
    pub size: u64,
    pub sha256: Option<String>,
    pub if_rev: String,
}

/// Versioned manifest. `entries` are relative to `root` and sorted by `path`
/// before the digest is taken.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct Manifest {
    pub version: u32,
    pub source_id: String,
    pub root: String,
    pub entries: Vec<ManifestEntry>,
}

/// Caller, owner, and target for an operation on a job that already exists.
/// `begin` and `export` do not use this shape.
pub struct JobRequest<'a> {
    pub caller: &'a Caller,
    pub owner: &'a str,
    pub job_id: &'a str,
    pub root: &'a str,
}

fn reject(why: impl Into<String>) -> Error {
    Error::rejected(why.into())
}

enum RootStatus {
    Ready {
        created: bool,
    },
    /// The root is not a committed directory. Finish stays open.
    Unproved,
}

/// Prove the manifest root is a committed directory. An existing uncommitted
/// directory is fenced and left uncommitted. A missing directory is fenced
/// before `mkdir` and is not created again when that attempt is still
/// unproved, including when the residue has disappeared.
fn ensure_root(
    store: &Store,
    pm: &Pm,
    caller: &Caller,
    job_id: &str,
    root: &str,
) -> Result<RootStatus> {
    let segs: Vec<&str> = root.split('/').collect();
    allowed(pm, caller, Op::Write, &segs)?;
    if committed_dir(pm, root)? {
        store.wiki_transfer_note_root_attempt(job_id, ROOT_PROVED)?;
        return Ok(RootStatus::Ready { created: false });
    }
    let job = store.wiki_transfer_job(job_id)?.ok_or_else(not_found)?;
    if job.root_attempt != ROOT_FRESH {
        return Ok(RootStatus::Unproved);
    }
    match read(pm, caller, root) {
        Ok(page) if page["kind"] == "dir" => {
            store.wiki_transfer_note_root_attempt(job_id, ROOT_UNRESOLVED)?;
            Ok(RootStatus::Unproved)
        }
        Ok(_) => Err(reject(format!(
            "wiki transfer finish refused: '{root}' is a file and was not overwritten"
        ))),
        Err(error) if missing(&error) => {
            store.wiki_transfer_note_root_attempt(job_id, ROOT_UNRESOLVED)?;
            match mkdir(pm, caller, root) {
                Ok(_) => match committed_dir(pm, root) {
                    Ok(true) => {
                        store.wiki_transfer_note_root_attempt(job_id, ROOT_PROVED)?;
                        Ok(RootStatus::Ready { created: true })
                    }
                    Ok(false) => Ok(RootStatus::Unproved),
                    Err(_) => Ok(RootStatus::Unproved),
                },
                Err(_) => Ok(RootStatus::Unproved),
            }
        }
        Err(error) => Err(error),
    }
}

fn missing(error: &Error) -> bool {
    let text = error.to_string();
    text.contains("no such") || text.contains("not found")
}

fn not_found() -> Error {
    reject("wiki transfer job not found")
}

fn require_job(store: &Store, request: &JobRequest<'_>) -> Result<JobHead> {
    let Some(job) = store.wiki_transfer_job(request.job_id)? else {
        return Err(not_found());
    };
    if job.owner_key != request.owner || job.root != request.root {
        return Err(not_found());
    }
    Ok(job)
}

fn stage_path(state_dir: &Path, job_id: &str, entry_id: &str) -> PathBuf {
    state_dir.join(STAGING_DIR).join(job_id).join(entry_id)
}

pub(crate) fn sha256_bytes(bytes: &[u8]) -> String {
    format!("{:x}", Sha256::digest(bytes))
}

pub(crate) fn sha256_file(path: &Path) -> Result<String> {
    let mut file = open_nofollow(path)?;
    let mut hasher = Sha256::new();
    let mut buf = [0u8; 8192];
    loop {
        let n = file.read(&mut buf)?;
        if n == 0 {
            break;
        }
        hasher.update(&buf[..n]);
    }
    Ok(format!("{:x}", hasher.finalize()))
}

fn open_nofollow(path: &Path) -> Result<File> {
    OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(path)
        .map_err(|error| {
            if error.raw_os_error() == Some(libc::ELOOP) {
                reject(format!(
                    "wiki transfer refused: {} is a symlink",
                    path.display()
                ))
            } else {
                Error::from(error)
            }
        })
}

fn lock_exclusive(file: &File) -> Result<()> {
    if crate::fd_fs::flock_exclusive(file).is_err() {
        return Err(Error::internal("wiki transfer could not lock staged bytes"));
    }
    Ok(())
}

/// `{op:begin}`.
pub fn begin(
    store: &Store,
    pm: &Pm,
    caller: &Caller,
    owner: &str,
    job_id: Option<&str>,
    manifest: &Manifest,
    raw_len: usize,
) -> Result<Value> {
    let (manifest, canonical, digest) = admit_manifest(pm, caller, manifest, raw_len)?;
    let job_id = match job_id {
        Some(id) => {
            uuid::Uuid::parse_str(id)
                .map_err(|_| reject("wiki transfer refused: job_id must be a UUID"))?;
            id.to_string()
        }
        None => uuid::Uuid::new_v4().to_string(),
    };
    if let Some(existing) = store.wiki_transfer_job(&job_id)? {
        if existing.owner_key == owner
            && existing.root == manifest.root
            && existing.digest == digest
            && existing.manifest_json == canonical
        {
            return Ok(receipt(&existing, manifest.entries.len()));
        }
        return Err(reject(
            "wiki transfer refused: job_id is bound to a different manifest, actor or target",
        ));
    }
    pin_live(pm, caller, &manifest)?;
    let job = JobHead {
        job_id: job_id.clone(),
        digest: digest.clone(),
        manifest_json: canonical,
        source_id: manifest.source_id.clone(),
        root: manifest.root.clone(),
        owner_key: owner.to_string(),
        state: "open".into(),
        root_attempt: ROOT_FRESH.into(),
    };
    let entries = manifest
        .entries
        .iter()
        .enumerate()
        .map(|(ordinal, entry)| EntryRow {
            entry_id: entry.id.clone(),
            ordinal: ordinal as i64,
            path: full_path(&manifest.root, &entry.path),
            rel_path: entry.path.clone(),
            kind: entry.kind.clone(),
            size: entry.size,
            sha256: entry.sha256.clone(),
            if_rev: entry.if_rev.clone(),
            received: 0,
            outcome: "pending".into(),
            rev: None,
            extraction: None,
            extraction_rev: None,
            source_hash: None,
            detail: None,
        })
        .collect::<Vec<_>>();
    store.wiki_transfer_insert(&job, &entries)?;
    Ok(receipt(&job, entries.len()))
}

fn receipt(job: &JobHead, entries: usize) -> Value {
    json!({
        "job_id": job.job_id,
        "digest": job.digest,
        "root": job.root,
        "source_id": job.source_id,
        "state": job.state,
        "entries": entries,
    })
}

/// `{op:chunk}`.
pub fn chunk(
    store: &Store,
    pm: &Pm,
    state_dir: &Path,
    request: &JobRequest<'_>,
    entry_id: &str,
    offset: u64,
    data_base64: &str,
) -> Result<Value> {
    let caller = request.caller;
    let job_id = request.job_id;
    let root = request.root;
    let job = require_job(store, request)?;
    if job.state != "open" {
        return Err(reject(
            "wiki transfer chunk refused: the job is already finished",
        ));
    }
    let entry = store
        .wiki_transfer_entry(job_id, entry_id)?
        .ok_or_else(not_found)?;
    recheck_job_paths(pm, caller, root, std::slice::from_ref(&entry), true)?;
    if entry.kind == "dir" {
        return Err(reject(
            "wiki transfer chunk refused: directories have no bytes",
        ));
    }
    if matches!(
        entry.outcome.as_str(),
        "applied" | "skipped" | "conflict" | "failed"
    ) {
        return Err(reject(
            "wiki transfer chunk refused: the entry is already decided",
        ));
    }
    if data_base64.len() > MAX_CHUNK_BYTES.div_ceil(3) * 4 {
        return Err(reject("wiki transfer chunk exceeds its encoded byte bound"));
    }
    let data = STANDARD
        .decode(data_base64)
        .map_err(|_| reject("wiki transfer chunk refused: invalid base64"))?;
    if data.len() > MAX_CHUNK_BYTES {
        return Err(reject("wiki transfer chunk exceeds its decoded byte bound"));
    }
    let end = offset
        .checked_add(data.len() as u64)
        .filter(|end| *end <= entry.size)
        .ok_or_else(|| reject("wiki transfer chunk passes the declared size"))?;
    let path = stage_path(state_dir, job_id, entry_id);
    refuse_special(state_dir, &format!("{STAGING_DIR}/{job_id}"), true)?;
    let parent = path
        .parent()
        .ok_or_else(|| reject("invalid transfer stage path"))?;
    fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(parent)?;
    let mut file = OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .mode(0o600)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(&path)?;
    lock_exclusive(&file)?;
    let meta = file.metadata()?;
    if !meta.is_file() || meta.len() > entry.size {
        return Err(reject("wiki transfer stage is not a bounded regular file"));
    }
    if offset > meta.len() {
        return Err(reject("wiki transfer chunk offset leaves a gap"));
    }
    let overlap = meta.len().saturating_sub(offset).min(data.len() as u64) as usize;
    if overlap != 0 {
        let mut staged = [0u8; MAX_CHUNK_BYTES];
        file.seek(SeekFrom::Start(offset))?;
        file.read_exact(&mut staged[..overlap])?;
        if staged[..overlap] != data[..overlap] {
            return Err(reject("wiki transfer retry bytes differ from staged bytes"));
        }
    }
    if overlap < data.len() {
        file.seek(SeekFrom::End(0))?;
        file.write_all(&data[overlap..])?;
    }
    file.sync_all()?;
    File::open(parent)?.sync_all()?;
    let received = meta.len().max(end);
    store.wiki_transfer_note_received(job_id, entry_id, received)?;
    Ok(json!({"job_id": job_id, "entry_id": entry_id, "received": received, "size": entry.size}))
}

fn staged_len(state_dir: &Path, job_id: &str, entry_id: &str) -> Result<Option<(PathBuf, u64)>> {
    let path = stage_path(state_dir, job_id, entry_id);
    match path.symlink_metadata() {
        Ok(meta) if meta.file_type().is_symlink() => {
            Err(reject("wiki transfer refused: staged path is a symlink"))
        }
        Ok(meta) if meta.is_file() => Ok(Some((path, meta.len()))),
        Ok(_) => Err(reject(
            "wiki transfer refused: staged path is not a regular file",
        )),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(error.into()),
    }
}

/// `{op:apply}`.
pub fn apply(
    store: &Store,
    pm: &Pm,
    state_dir: &Path,
    request: &JobRequest<'_>,
    entry_id: &str,
) -> Result<Value> {
    let caller = request.caller;
    let job_id = request.job_id;
    let root = request.root;
    let job = require_job(store, request)?;
    let entry = store
        .wiki_transfer_entry(job_id, entry_id)?
        .ok_or_else(not_found)?;
    recheck_job_paths(pm, caller, root, std::slice::from_ref(&entry), true)?;
    if job.state != "open"
        || matches!(
            entry.outcome.as_str(),
            "applied" | "skipped" | "conflict" | "failed"
        )
    {
        discard_stage(state_dir, job_id, entry_id)?;
        return Ok(entry_value(&entry));
    }
    // An attempt that is already unresolved never becomes a new publication,
    // even when the staged bytes are gone or the original if_rev still matches.
    if entry.outcome == "unresolved" {
        return record_publish(
            store,
            state_dir,
            job_id,
            &entry,
            reconcile_fenced(pm, caller, &entry)?,
        );
    }
    if entry.kind != "dir" {
        let Some((path, len)) = staged_len(state_dir, job_id, entry_id)? else {
            return Err(reject(
                "wiki transfer apply refused: the entry has no staged bytes",
            ));
        };
        if len != entry.received {
            store.wiki_transfer_note_received(job_id, entry_id, len)?;
        }
        if len != entry.size {
            return Err(reject(
                "wiki transfer apply refused: staged bytes do not cover the declared size",
            ));
        }
        let actual = sha256_file(&path)?;
        if entry.sha256.as_deref() != Some(actual.as_str()) {
            store.wiki_transfer_record_outcome(
                job_id,
                &entry.entry_id,
                &EntryOutcome {
                    outcome: "failed",
                    rev: None,
                    extraction: Some("not_applicable"),
                    extraction_rev: None,
                    source_hash: None,
                    detail: Some("staged bytes do not match the manifest hash"),
                },
            )?;
            discard_stage(state_dir, job_id, entry_id)?;
            return Ok(json!({
                "job_id": job_id,
                "entry_id": entry_id,
                "path": entry.path,
                "outcome": "failed",
                "extraction": "not_applicable",
                "error": "staged bytes do not match the manifest hash",
            }));
        }
    }
    record_publish(
        store,
        state_dir,
        job_id,
        &entry,
        publish_entry(store, pm, state_dir, caller, job_id, &entry)?,
    )
}

fn record_publish(
    store: &Store,
    state_dir: &Path,
    job_id: &str,
    entry: &EntryRow,
    outcome: Published,
) -> Result<Value> {
    store.wiki_transfer_record_outcome(
        job_id,
        &entry.entry_id,
        &EntryOutcome {
            outcome: outcome.outcome,
            rev: outcome.rev.as_deref(),
            extraction: Some(outcome.extraction),
            extraction_rev: outcome.extraction_rev.as_deref(),
            source_hash: outcome.source_hash.as_deref(),
            detail: outcome.detail.as_deref(),
        },
    )?;
    // An unproved publication stays restartable. Known terminal outcomes
    // have already consumed the staged input.
    if outcome.outcome != "unresolved" {
        discard_stage(state_dir, job_id, &entry.entry_id)?;
    }
    let mut body = json!({
        "job_id": job_id,
        "entry_id": entry.entry_id,
        "path": entry.path,
        "outcome": outcome.outcome,
        "extraction": outcome.extraction,
    });
    if let Some(rev) = outcome.rev {
        body["rev"] = json!(rev);
    }
    if let Some(detail) = outcome.detail {
        body["error"] = json!(detail);
    }
    Ok(body)
}

/// Progress is durable before private transfer input is discarded. Canonical
/// originals and Git revisions are never removed by transfer cleanup.
fn discard_stage(state_dir: &Path, job_id: &str, entry_id: &str) -> Result<()> {
    let path = stage_path(state_dir, job_id, entry_id);
    match fs::remove_file(&path) {
        Ok(()) => {}
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
        Err(error) => return Err(error.into()),
    }
    if let Some(parent) = path.parent() {
        match fs::remove_dir(parent) {
            Ok(()) => {}
            Err(error)
                if matches!(
                    error.kind(),
                    std::io::ErrorKind::NotFound | std::io::ErrorKind::DirectoryNotEmpty
                ) => {}
            Err(error) => return Err(error.into()),
        }
    }
    Ok(())
}

fn entry_value(entry: &EntryRow) -> Value {
    let mut body = json!({
        "entry_id": entry.entry_id,
        "path": entry.rel_path,
        "full_path": entry.path,
        "kind": entry.kind,
        "size": entry.size,
        "sha256": entry.sha256,
        "received": entry.received,
        "outcome": entry.outcome,
        "manifest_entry": manifest_entry(entry),
        "extraction": entry.extraction.clone().unwrap_or_else(|| "not_applicable".into()),
    });
    if let Some(rev) = &entry.rev {
        body["rev"] = json!(rev);
    }
    if let Some(detail) = &entry.detail {
        body["error"] = json!(detail);
    }
    body
}

struct JsonByteCount(usize);

impl Write for JsonByteCount {
    fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
        self.0 = self.0.saturating_add(bytes.len());
        Ok(bytes.len())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

/// Bound metadata by serialized bytes as well as entry count. Long paths and
/// escaped failure details must not turn a status/export page into an oversized
/// native response. Reserve room for the enclosing receipt and RPC envelope.
fn bounded_metadata_page(values: impl Iterator<Item = Value>) -> Result<Vec<Value>> {
    const BUDGET: usize = super::NATIVE_TOOL_LINE_BOUND - 4096;
    let capacity = values
        .size_hint()
        .1
        .unwrap_or(0)
        .min(STATUS_PAGE_MAX as usize);
    let mut page = Vec::with_capacity(capacity);
    let mut used = 2usize;
    for value in values {
        let mut count = JsonByteCount(0);
        serde_json::to_writer(&mut count, &value)
            .map_err(|error| Error::internal(format!("wiki transfer metadata: {error}")))?;
        let bytes = count.0.saturating_add(1);
        if used.saturating_add(bytes) > BUDGET {
            if page.is_empty() {
                return Err(reject(
                    "wiki transfer metadata exceeds the native response bound",
                ));
            }
            break;
        }
        used += bytes;
        page.push(value);
    }
    Ok(page)
}

/// Original admitted fields. These do not change after publication, so a
/// resumed `--update` reuses `if_rev` instead of discovering a new digest.
fn manifest_entry(entry: &EntryRow) -> Value {
    json!({
        "id": entry.entry_id,
        "path": entry.rel_path,
        "kind": entry.kind,
        "size": entry.size,
        "sha256": entry.sha256,
        "if_rev": entry.if_rev,
    })
}

/// `{op:finish}`. The index kick flag is true only the first time a closed
/// job still needs the coalesced rebuild.
pub fn finish(
    store: &Store,
    pm: &Pm,
    state_dir: &Path,
    request: &JobRequest<'_>,
) -> Result<(Value, bool)> {
    let caller = request.caller;
    let job_id = request.job_id;
    let root = request.root;
    let job = require_job(store, request)?;
    let entries = store.wiki_transfer_entries(job_id)?;
    recheck_job_paths(pm, caller, root, &entries, true)?;
    if entries.iter().any(|entry| entry.outcome == "unresolved") {
        return Err(reject(
            "wiki transfer finish refused: publication is not committed",
        ));
    }
    if entries.iter().any(|entry| entry.outcome == "pending") {
        return Err(reject(
            "wiki transfer finish refused: entries are still pending",
        ));
    }
    let root_created = match ensure_root(store, pm, caller, job_id, root) {
        Ok(RootStatus::Ready { created }) => created,
        Ok(RootStatus::Unproved) => {
            return Err(reject(
                "wiki transfer finish refused: root publication is not committed",
            ));
        }
        Err(error) => {
            let kick = store.wiki_transfer_finish(job_id, "failed", false)?;
            return Ok((
                json!({
                    "job_id": job.job_id,
                    "digest": job.digest,
                    "root": job.root,
                    "state": "failed",
                    "index": "pending",
                    "error": error.to_string(),
                }),
                kick,
            ));
        }
    };
    let applied = entries
        .iter()
        .filter(|entry| matches!(entry.outcome.as_str(), "applied" | "skipped"))
        .count();
    let state = if applied == entries.len() {
        "complete"
    } else if applied == 0 {
        "failed"
    } else {
        "partial"
    };
    let wants_index = root_created
        || state != "failed"
        || entries.iter().any(|entry| {
            matches!(entry.outcome.as_str(), "applied" | "skipped") && indexes_entry(entry)
        });
    let kick = store.wiki_transfer_finish(job_id, state, wants_index)?;
    let index = index_label(pm, state_dir, caller, root, &entries);
    Ok((
        json!({
            "job_id": job.job_id,
            "digest": job.digest,
            "root": job.root,
            "state": state,
            "index": index,
        }),
        kick,
    ))
}

/// `{op:status}` pages this caller's entries. Another owner gets the same
/// not-found refusal as a missing job.
pub fn status(
    store: &Store,
    pm: &Pm,
    state_dir: &Path,
    request: &JobRequest<'_>,
    offset: u64,
    limit: u64,
) -> Result<Value> {
    if limit == 0 || limit > STATUS_PAGE_MAX {
        return Err(reject(format!(
            "wiki transfer status refused: limit must be 1 to {STATUS_PAGE_MAX}"
        )));
    }
    let caller = request.caller;
    let job_id = request.job_id;
    let root = request.root;
    let job = require_job(store, request)?;
    let entries = store.wiki_transfer_entries(job_id)?;
    recheck_job_paths(pm, caller, root, &entries, false)?;
    let start = usize::try_from(offset).unwrap_or(usize::MAX);
    let page = bounded_metadata_page(
        entries
            .iter()
            .skip(start)
            .take(limit as usize)
            .map(entry_value),
    )?;
    let next = start.saturating_add(page.len());
    let next_offset = if next < entries.len() {
        Some(next as u64)
    } else {
        None
    };
    let index = if job.state == "open" {
        "pending".to_string()
    } else {
        index_label(pm, state_dir, caller, root, &entries)
    };
    Ok(json!({
        "job_id": job.job_id,
        "digest": job.digest,
        "source_id": job.source_id,
        "root": job.root,
        "state": job.state,
        "index": index,
        "entries": page,
        "next_offset": next_offset,
    }))
}

fn indexes_entry(entry: &EntryRow) -> bool {
    entry.kind == "text" || (entry.kind == "blob" && blob_extraction_recorded(entry))
}

fn blob_extraction_recorded(entry: &EntryRow) -> bool {
    entry
        .extraction
        .as_deref()
        .is_some_and(|status| status != "not_applicable")
}

/// Pointer MIME is the detected format. A stored extraction other than
/// `not_applicable` is the same fact kept for the receipt.
fn blob_needs_extraction(entry: &EntryRow, page: &Value) -> bool {
    blob_is_pdf(page) || blob_extraction_recorded(entry)
}

/// Live index receipt. Failed extraction is never `covered`. A later
/// overwrite of a recorded revision is `superseded`. An intact revision
/// set is `covered` only when the current committed index tree contains
/// those revisions. The tree id and index counts stay out of the value.
fn index_label(
    pm: &Pm,
    state_dir: &Path,
    caller: &Caller,
    root: &str,
    entries: &[EntryRow],
) -> String {
    if entries.is_empty() {
        let live_root = super::vault_dir(pm)
            .and_then(|vault| super::resolve(&vault, root))
            .ok()
            .and_then(|path| path.symlink_metadata().ok())
            .is_some_and(|meta| meta.is_dir());
        if !live_root || !committed_dir(pm, root).unwrap_or(false) {
            return "superseded".into();
        }
    }
    let mut needed = Vec::new();
    for entry in entries {
        if !matches!(entry.outcome.as_str(), "applied" | "skipped") {
            return "pending".into();
        }
        if entry.kind == "dir" {
            if !read(pm, caller, &entry.path).is_ok_and(|page| page["kind"] == "dir") {
                return "superseded".into();
            }
            continue;
        }
        let Some(recorded) = entry.rev.as_deref() else {
            return "pending".into();
        };
        let page = match read(pm, caller, &entry.path) {
            Ok(page) => page,
            Err(_) => return "superseded".into(),
        };
        if page["rev"].as_str() != Some(recorded) {
            return "superseded".into();
        }
        if entry.kind == "blob" && !blob_needs_extraction(entry, &page) {
            continue;
        }
        if entry.kind == "blob" {
            if entry.extraction.as_deref() != Some("indexed") {
                return "pending".into();
            }
            let sidecar = format!("{}.extracted.md", entry.path);
            let Some(extracted_rev) = entry.extraction_rev.as_deref() else {
                return "pending".into();
            };
            let matches = read(pm, caller, &sidecar).is_ok_and(|page| {
                page["rev"].as_str() == Some(extracted_rev)
                    && page["text"].as_str().is_some_and(|text| {
                        entry.source_hash.as_deref().is_some_and(|hash| {
                            generated_extraction_status(text, &entry.path, hash) == Some("indexed")
                        })
                    })
            });
            if !matches {
                return "superseded".into();
            }
            needed.push((sidecar, extracted_rev.to_string(), false));
        } else {
            needed.push((entry.path.clone(), recorded.to_string(), entry.size == 0));
        }
    }
    if needed.is_empty() {
        return "covered".into();
    }
    let Some(tree) = committed_tree(pm) else {
        return "pending".into();
    };
    if index_tree(state_dir).as_deref() != Some(tree.as_str()) {
        return "pending".into();
    }
    for (path, rev, empty) in needed {
        if !empty && indexed_page_rev(state_dir, &path).as_deref() != Some(rev.as_str()) {
            return "pending".into();
        }
    }
    "covered".into()
}

fn export_dir_entry(pm: &Pm, caller: &Caller, item: &Value) -> Value {
    let path = item["path"].as_str().unwrap_or("");
    let name = item["name"].as_str().unwrap_or("");
    let listed = item["kind"].as_str().unwrap_or("");
    let meta = export_read::file_metadata(pm, caller, path).ok().flatten();
    json!({
        "path": meta.as_ref().and_then(|page| page["path"].as_str()).unwrap_or(path),
        "name": name,
        "kind": meta.as_ref().and_then(|page| page["kind"].as_str()).unwrap_or(listed),
        "rev": meta.as_ref().and_then(|page| page.get("rev")).cloned().unwrap_or(Value::Null),
        "size": meta.as_ref().and_then(|page| page.get("size")).cloned().unwrap_or(Value::Null),
        "sha256": meta.as_ref().and_then(|page| page.get("sha256")).cloned().unwrap_or(Value::Null),
    })
}

fn committed_tree(pm: &Pm) -> Option<String> {
    let vault = vault_dir(pm).ok()?;
    let rel = vault.strip_prefix(&pm.dir).ok()?;
    let rel = rel.to_str()?.replace('\\', "/");
    let tree = format!("HEAD:{rel}");
    crate::issue::git(&pm.dir, &["rev-parse", "--verify", &tree]).ok()
}

fn index_tree(state_dir: &Path) -> Option<String> {
    let conn = rusqlite::Connection::open_with_flags(
        super::index::db_path(state_dir),
        rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY,
    )
    .ok()?;
    conn.query_row(
        "SELECT value FROM wiki_index_meta WHERE key='revision'",
        [],
        |row| row.get(0),
    )
    .ok()
}

fn indexed_page_rev(state_dir: &Path, path: &str) -> Option<String> {
    let conn = rusqlite::Connection::open_with_flags(
        super::index::db_path(state_dir),
        rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY,
    )
    .ok()?;
    let table = super::index::table_for(path);
    conn.query_row(
        &format!("SELECT rev FROM {table} WHERE path=?1 LIMIT 1"),
        [path],
        |row| row.get(0),
    )
    .ok()
}

/// `{op:export}` reads one caller-visible path. `rev` pins a file across slices.
pub fn export(
    pm: &Pm,
    caller: &Caller,
    path: &str,
    offset: u64,
    bytes: Option<u64>,
    rev: Option<&str>,
    at: Option<&str>,
) -> Result<Value> {
    super::admitted_for_export(pm, caller, path)?;
    let want = bytes.unwrap_or(MAX_CHUNK_BYTES as u64);
    if want == 0 || want > MAX_CHUNK_BYTES as u64 {
        return Err(reject(format!(
            "wiki transfer export refused: bytes must be 1 to {MAX_CHUNK_BYTES}"
        )));
    }
    if let Some(selector) = at {
        if selector.is_empty() {
            return Err(reject(
                "wiki transfer export refused: at must be a non-empty revision",
            ));
        }
        if rev.is_some_and(|pinned| pinned != selector) {
            return Err(reject(
                "wiki transfer export refused: rev does not match the historical selector",
            ));
        }
        return super::revision::export_slice(pm, caller, path, selector, offset, want);
    }
    if let Some(file) = export_read::file_export(pm, caller, path, offset, want, rev)? {
        return Ok(file);
    }
    let listing = ls(pm, caller, path)?;
    let entries = listing["entries"].as_array().cloned().unwrap_or_default();
    let start = usize::try_from(offset).unwrap_or(usize::MAX);
    let slice = bounded_metadata_page(
        entries
            .iter()
            .skip(start)
            .take(STATUS_PAGE_MAX as usize)
            .map(|item| export_dir_entry(pm, caller, item)),
    )?;
    let next = start.saturating_add(slice.len());
    let next_offset = if next < entries.len() {
        Some(next as u64)
    } else {
        None
    };
    Ok(json!({
        "path": listing["path"].as_str().unwrap_or(path),
        "kind": "dir",
        "entries": slice,
        "next_offset": next_offset,
    }))
}

/// Owner key for a daemon caller. `binding` is accepted only after the RPC
/// layer has proved it came from the operator connection.
pub fn owner_for(actor: &str, binding: Option<&Value>) -> Result<String> {
    let checked = match binding {
        None => None,
        Some(value) => Some(checked_binding(value)?),
    };
    Ok(wiki_transfers::owner_key(actor, checked.as_ref()))
}

fn checked_binding(value: &Value) -> Result<Value> {
    let Some(obj) = value.as_object() else {
        return Err(reject(
            "wiki transfer refused: authority binding is not an object",
        ));
    };
    if obj.len() != 4 {
        return Err(reject(
            "wiki transfer refused: authority binding has unexpected fields",
        ));
    }
    let mut out = serde_json::Map::new();
    for key in ["issuer", "organization_id", "audience", "subject"] {
        let Some(text) = obj.get(key).and_then(Value::as_str) else {
            return Err(reject(format!(
                "wiki transfer refused: authority binding lacks {key}"
            )));
        };
        if text.is_empty() || text.len() > 256 || text.chars().any(|c| c.is_control()) {
            return Err(reject(format!(
                "wiki transfer refused: authority binding {key} is empty or too long"
            )));
        }
        out.insert(key.to_string(), json!(text));
    }
    Ok(Value::Object(out))
}

#[cfg(test)]
mod tests;
