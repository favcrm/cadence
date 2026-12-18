//! CAD-580: the wiki v1 store — the knowledge layer's durable tree.
//!
//! Layout under the vault root ([`vault_dir`] — resolved by
//! [`crate::home::vault_for`]: `<home>/vault` under `CADENCE_HOME`,
//! the served tracker's `wiki/` under the legacy layout):
//!
//! ```text
//! global/                     shared knowledge (operator and members write)
//! projects/<key>/             a project team's pages (agents write
//!                             only their own project's)
//! agents/<alias>/knowledge/   the agent's own pages (self-written)
//! agents/<alias>/profile/     READ-ONLY view of <pm>/agents/<slug>/*
//!                             (writes go through agent_file_write)
//! agents/<alias>/memory/      READ-ONLY view of the memory store's
//!                             lessons, grouped by project
//! users/<handle>/             private to the named board user;
//!                             the operator administers
//! .trash/                     `wiki rm` landings (not API-addressable)
//! .blobs/                     content-addressed binary store
//! .knowledge/                 collection metadata sidecars (not API-addressable)
//! ```
//!
//! Text files live IN the tracker git: one commit per write with an
//! `Actor:` trailer and `if_rev` optimistic concurrency (the same
//! FNV-1a token [`crate::issue::write::issue_rev`] computes). Binary
//! files are content-addressed into `.blobs/` (gitignored); the
//! tracker carries a `<name>.blob` pointer file (`{sha256,size,mime,
//! name}`) so a blob page has history and shows in `ls`.
//!
//! The caller is never a request field — the daemon derives it from
//! the connection ([`Caller`]) and [`allowed`] — the ONE allowlist —
//! decides per path prefix. Every refusal names the rule.
//!
//! Path safety ([`normalize`]): NFC, then refuse absolute paths, `.`
//! and `..`, empty segments, `\`, control bytes, `%`, dot-prefixed
//! names (which also bars `.trash`/`.blobs`), and `.blob` suffixes
//! (pointer files are managed, never user-written). The filesystem
//! layer additionally refuses any symlinked component.

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{SystemTime, UNIX_EPOCH};

use serde_json::{json, Value};
use unicode_normalization::UnicodeNormalization;

use crate::error::{Error, Result};
use crate::issue::Pm;

mod access;
mod blob;
pub mod cli;
pub mod collection;
pub mod correction;
pub mod envelope;
pub mod index;
pub mod ingest;
mod mutate;
mod read;
pub mod revision;
pub mod transfer;
pub mod transfer_client;
pub mod trash;
pub mod upload;

use self::access::*;
pub(crate) use self::access::{admitted_for_export, allowed_by_table};
pub use self::access::{allowed, Caller, Op};
use self::mutate::*;
pub use self::mutate::{mkdir, mv, rm, write};
#[cfg(test)]
use blob::sha256_file;
pub(crate) use blob::sniff_mime;
use blob::{blob_view, read_blob_slice};
pub use blob::{put_blob, UPLOAD_DIR};
use read::{json_string_len, oversize};
pub use read::{json_u64, read, read_range, read_revision, read_revision_for_evidence, BodyRange};

/// `if_rev` value meaning "the page does not exist yet" — a
/// create-only write. Any real content rev is `fnv1a:<16 hex>`.
pub const ABSENT: &str = "none";

/// Largest accepted `search` answer.
const SEARCH_CAP: usize = 200;
/// Largest accepted `history` answer. Historical `at` resolution uses the
/// same bound and reports unavailable past it.
pub(crate) const HISTORY_CAP: usize = 50;
/// Longest single path segment (bytes) — the filesystem's own cap.
const SEG_CAP: usize = 255;
/// Longest normalized path (bytes).
const PATH_CAP: usize = 2048;
/// Deepest a normalized path may nest.
const DEPTH_CAP: usize = 32;
/// Largest text page `read`/`write` will touch (64 MiB — generous,
/// still bounded).
const TEXT_CAP: u64 = 64 * 1024 * 1024;
/// Largest profile view file (matches master's cap order).
const VIEW_CAP: u64 = 1_048_576;
/// Existing native tool line bound. A bounded read's compact JSON plus
/// its stdout newline stays strictly under this. It is not a new cap:
/// an unbounded `read` still returns the whole page.
pub const NATIVE_TOOL_LINE_BOUND: usize = 50_000;

/// NFC-normalize and validate an API path. Returned form is
/// `a/b/c` (no leading or trailing `/`); the empty path is the root
/// and valid only for reads.
///
/// Refuses (each names its guard): absolute paths, `.`/`..` and empty
/// segments, `\`, NUL and control bytes, `%` (encoded-traversal bait —
/// a `%2F` here is a literal name, never a decoded slash), segments
/// starting `.` (which bars `.trash`, `.blobs`, `.git`, and dotfiles),
/// `.blob` suffixes (managed pointer files), and over-long/over-deep
/// paths.
pub fn normalize(path: &str) -> Result<String> {
    let bad = |why: &str| -> Result<String> {
        Err(Error::rejected(format!(
            "wiki path '{path}' refused: {why}"
        )))
    };
    if path.len() > PATH_CAP {
        return bad("path is too long");
    }
    if path.starts_with('/') {
        return bad("absolute paths are not allowed");
    }
    // NFC first so a decomposed `..` look-alike cannot slip past the
    // segment grammar, and a name stored NFC compares equal to the
    // same name typed NFD.
    let path: String = path.nfc().collect();
    if path.is_empty() {
        return Ok(String::new());
    }
    let mut segs = Vec::new();
    for seg in path.split('/') {
        if seg.is_empty() {
            return bad("empty segment ('//' or a trailing '/')");
        }
        if seg == "." || seg == ".." {
            return bad("'.' and '..' segments are not allowed");
        }
        if seg.starts_with('.') {
            return bad("dot-prefixed names are not allowed");
        }
        if seg.ends_with(".blob") {
            return bad("'.blob' pointer files are managed, never addressed");
        }
        if seg.len() > SEG_CAP {
            return bad("a path segment is over 255 bytes");
        }
        if seg
            .chars()
            .any(|c| c == '\\' || c == '%' || c.is_control() || c == '\u{7f}' || c == '\u{202e}')
        {
            return bad("segments carry no '\\', '%', control or bidi-override bytes");
        }
        segs.push(seg);
    }
    if segs.len() > DEPTH_CAP {
        return bad("path is too deep");
    }
    Ok(segs.join("/"))
}

/// A directory address as the board prints it (`global/`). One trailing
/// slash names that directory. File writes and uploads stay on
/// [`normalize`], so `a/b/` is still refused there. `//` still refuses.
pub fn normalize_dir(path: &str) -> Result<String> {
    let trimmed = if !path.starts_with('/') && path.len() > 1 && path.ends_with('/') {
        &path[..path.len() - 1]
    } else {
        path
    };
    normalize(trimmed)
}

/// The vault this tracker serves — [`crate::home::vault_for`]:
/// `<home>/vault` under `CADENCE_HOME` or when the served tracker sits
/// inside the home, the tracker's own `wiki/` otherwise (the daemon's
/// tracker is instance-bound, so the vault follows `pm.dir`, not the
/// process env).
pub fn vault_dir(pm: &Pm) -> Result<PathBuf> {
    crate::home::vault_for(&pm.dir)
}

/// Where blobs live under the vault.
pub fn blobs_dir(vault: &Path) -> PathBuf {
    crate::home::blobs_dir(vault)
}

/// `.trash/` under the vault — `rm` landings, never API-addressable.
fn trash_dir(vault: &Path) -> PathBuf {
    vault.join(".trash")
}

/// The tracker-relative form of a vault path — for git commits and
/// `git log`. `None` when the vault is not inside the tracker
/// (CAD-584's `<home>/vault`; commits then refuse — the tracker git
/// cannot see them — and the caller reports why).
pub(crate) fn git_rel(pm: &Pm, abs: &Path) -> Result<PathBuf> {
    abs.strip_prefix(&pm.dir).map(PathBuf::from).map_err(|_| {
        Error::internal(format!(
            "wiki path {} is outside tracker {}",
            abs.display(),
            pm.dir.display()
        ))
    })
}

/// Resolve a normalized path inside the vault, refusing symlinked
/// components — every existing ancestor and the leaf itself must be
/// a real directory entry. A missing leaf is fine (a write creates
/// it); a missing ancestor is fine (mkdir -p at write).
pub(crate) fn resolve(vault: &Path, norm: &str) -> Result<PathBuf> {
    if vault
        .symlink_metadata()
        .is_ok_and(|m| m.file_type().is_symlink())
    {
        return Err(Error::rejected(format!(
            "wiki vault {} is a symlink — refusing to resolve through it",
            vault.display()
        )));
    }
    let abs = vault.join(norm);
    // Walk the existing ancestors from the vault down; any symlinked
    // component — including a planted `projects/x` pointing out —
    // refuses before the path is touched.
    let mut cur = vault.to_path_buf();
    for seg in Path::new(norm).components() {
        cur = cur.join(seg.as_os_str());
        match cur.symlink_metadata() {
            Ok(m) if m.file_type().is_symlink() => {
                return Err(Error::rejected(format!(
                    "wiki path '{norm}' resolves through a symlink — refused"
                )));
            }
            _ => {}
        }
    }
    Ok(abs)
}

/// Lazily create `.blobs/` and `.trash/`, and extend the tracker's
/// `.gitignore` with `wiki/.blobs/` when the vault lives inside the
/// tracker. Returns `Some(gitignore)` when this call modified it —
/// the caller folds the file into this write's commit.
fn ensure_layout(pm: &Pm) -> Result<Option<PathBuf>> {
    let vault = vault_dir(pm)?;
    std::fs::create_dir_all(blobs_dir(&vault))?;
    std::fs::create_dir_all(trash_dir(&vault))?;
    let gitignore = pm.dir.join(".gitignore");
    let want = vault
        .strip_prefix(&pm.dir)
        .ok()
        .map(|rel| format!("{}/.blobs/", rel.display()));
    let Some(line) = want else {
        return Ok(None);
    };
    let text = std::fs::read_to_string(&gitignore).unwrap_or_default();
    if text.lines().any(|l| l.trim() == line) {
        return Ok(None);
    }
    let mut next = text;
    if !next.is_empty() && !next.ends_with('\n') {
        next.push('\n');
    }
    next.push_str(&line);
    next.push('\n');
    std::fs::write(&gitignore, next)?;
    Ok(Some(gitignore))
}

/// Content rev of the file at `abs` — `fnv1a:<16 hex>` like
/// [`crate::issue::write::issue_rev`], or [`ABSENT`] when missing.
fn rev_of(abs: &Path) -> Result<String> {
    match std::fs::read(abs) {
        Ok(bytes) => Ok(rev_bytes(&bytes)),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(ABSENT.to_string()),
        Err(e) => Err(e.into()),
    }
}

/// What a logical wiki name currently is on disk.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Kind {
    None,
    Text,
    Dir,
    Blob,
}

/// The logical entry at `abs`: a text page `x`, a directory `x/` or a
/// blob pointer `x.blob`. Call it only while holding `pm.lock()`.
/// Two spellings present at once is ambiguous and refused.
fn entry_kind(abs: &Path, norm: &str) -> Result<Kind> {
    let mut ptr = abs.as_os_str().to_owned();
    ptr.push(".blob");
    let text = match abs.symlink_metadata() {
        Ok(m) if m.is_dir() => Some(Kind::Dir),
        Ok(_) => Some(Kind::Text),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => None,
        Err(e) => return Err(e.into()),
    };
    let blob = match Path::new(&ptr).symlink_metadata() {
        Ok(_) => true,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => false,
        Err(e) => return Err(e.into()),
    };
    match (text, blob) {
        (Some(_), true) => Err(Error::rejected(format!(
            "wiki '{norm}' refused: ambiguous — both '{norm}' and '{norm}.blob' exist"
        ))),
        (Some(k), false) => Ok(k),
        (None, true) => Ok(Kind::Blob),
        (None, false) => Ok(Kind::None),
    }
}

/// The logical entry kind at `norm`, after refusing a parent that is a
/// page: creating a missing parent directory beside `p.blob` (or over a
/// text page `p`) would hide it. Call it only while holding `pm.lock()`.
fn logical_kind(vault: &Path, norm: &str) -> Result<Kind> {
    let segs: Vec<&str> = norm.split('/').collect();
    for i in 1..segs.len() {
        let parent = segs[..i].join("/");
        match entry_kind(&resolve(vault, &parent)?, &parent)? {
            Kind::Dir | Kind::None => {}
            Kind::Text | Kind::Blob => {
                return Err(Error::rejected(format!(
                    "wiki '{norm}' refused: '{parent}' is a page, not a directory"
                )))
            }
        }
    }
    entry_kind(&resolve(vault, norm)?, norm)
}

pub fn rev_bytes(bytes: &[u8]) -> String {
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for b in bytes {
        h ^= u64::from(*b);
        h = h.wrapping_mul(0x0000_0100_0000_01b3);
    }
    format!("fnv1a:{h:016x}")
}

/// The path shape: a real vault path, or one of the two read-only
/// views. Checked after `normalize`+`allowed` — `agents/<a>/x/` never
/// reaches here with `x` outside the three areas.
#[derive(Debug, Clone, PartialEq, Eq)]
enum View {
    Real,
    Profile { alias: String },
    Memory { alias: String },
}

fn classify(segs: &[&str]) -> View {
    if segs.len() >= 3 && segs[0] == "agents" {
        match segs[2] {
            "profile" => {
                return View::Profile {
                    alias: segs[1].to_string(),
                }
            }
            "memory" => {
                return View::Memory {
                    alias: segs[1].to_string(),
                }
            }
            _ => {}
        }
    }
    View::Real
}

/// One `ls` entry.
#[derive(Debug, Clone)]
struct Entry {
    name: String,
    path: String,
    kind: &'static str,
    size: Option<u64>,
    mime: Option<String>,
}

impl Entry {
    fn json(&self) -> Value {
        json!({
            "name": self.name,
            "path": self.path,
            "kind": self.kind,
            "size": self.size,
            "mime": self.mime,
        })
    }
}

/// `agents/` dir names across both stores: the vault's `agents/`
/// (knowledge) plus `<pm>/agents/` (profile/memory sources).
fn agent_dirs(pm: &Pm, vault: &Path) -> Result<BTreeSet<String>> {
    let mut out = BTreeSet::new();
    for dir in [vault.join("agents"), pm.dir.join("agents")] {
        let entries = match std::fs::read_dir(&dir) {
            Ok(e) => e,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => continue,
            Err(e) => return Err(e.into()),
        };
        for e in entries.flatten() {
            if e.file_type().is_ok_and(|t| t.is_dir() && !t.is_symlink()) {
                if let Some(name) = e.file_name().to_str() {
                    if !name.starts_with('.') {
                        out.insert(name.to_string());
                    }
                }
            }
        }
    }
    Ok(out)
}

/// Real-dir listing of `dir` (a vault dir): files, dirs and blob
/// pointers (collapsed to their logical names).
fn read_dir_entries(dir: &Path, base: &str) -> Result<Vec<Entry>> {
    let mut out = Vec::new();
    let mut seen = BTreeSet::new();
    let entries = match std::fs::read_dir(dir) {
        Ok(e) => e,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(out),
        Err(e) => return Err(e.into()),
    };
    for e in entries.flatten() {
        let Some(name) = e.file_name().to_str().map(str::to_string) else {
            continue;
        };
        if name.starts_with('.') {
            continue;
        }
        let ft = match e.file_type() {
            Ok(ft) => ft,
            Err(_) => continue,
        };
        if ft.is_symlink() {
            continue;
        }
        let path = if base.is_empty() {
            name.clone()
        } else {
            format!("{base}/{name}")
        };
        if ft.is_dir() {
            seen.insert(name.clone());
            out.push(Entry {
                name,
                path,
                kind: "dir",
                size: None,
                mime: None,
            });
        } else if let Some(logical) = name.strip_suffix(".blob") {
            // A blob pointer file: the entry is the logical name.
            if logical.is_empty() || !seen.insert(logical.to_string()) {
                continue;
            }
            let meta = blob_meta(&e.path()).unwrap_or_default();
            out.push(Entry {
                name: logical.to_string(),
                path: if base.is_empty() {
                    logical.to_string()
                } else {
                    format!("{base}/{logical}")
                },
                kind: "blob",
                size: meta.get("size").and_then(Value::as_u64),
                mime: meta.get("mime").and_then(Value::as_str).map(str::to_string),
            });
        } else if ft.is_file() {
            seen.insert(name.clone());
            let size = e.metadata().ok().map(|m| m.len());
            out.push(Entry {
                name,
                path,
                kind: "text",
                size,
                mime: None,
            });
        }
    }
    out.sort_by(|a, b| a.name.cmp(&b.name));
    Ok(out)
}

/// The JSON a `<name>.blob` pointer file carries.
fn blob_meta(pointer: &Path) -> Result<Value> {
    let text = std::fs::read_to_string(pointer)?;
    Ok(serde_json::from_str(&text).unwrap_or_else(|_| json!({})))
}

/// `wiki ls` — `path` a dir (or "" for the root). Entries are the
/// caller-visible names: blob pointer files appear once, under the
/// logical name.
pub fn ls(pm: &Pm, caller: &Caller, path: &str) -> Result<Value> {
    let norm = normalize_dir(path)?;
    // Normalized first, and the check reads the same spelling: a project
    // recorded in NFC must not be refused because the caller typed NFD.
    if !admitted(pm, caller, &norm) {
        return Err(no_such_directory(&norm));
    }
    let segs: Vec<&str> = if norm.is_empty() {
        Vec::new()
    } else {
        norm.split('/').collect()
    };
    allowed(pm, caller, Op::Read, &segs)?;
    let vault = vault_dir(pm)?;

    // The root: the fixed top-level folders.
    if segs.is_empty() {
        let entries: Vec<Value> = ["agents", "global", "projects", "users"]
            .iter()
            .map(|name| {
                Entry {
                    name: name.to_string(),
                    path: name.to_string(),
                    kind: "dir",
                    size: None,
                    mime: None,
                }
                .json()
            })
            .collect();
        return Ok(json!({"path": "", "entries": entries}));
    }

    match classify(&segs) {
        View::Profile { alias } => {
            // `agents/<a>/profile` → the live agent dir's files, including
            // permissions.yaml once the operator has saved a rule (CAD-615).
            // The view is read-only; writes go through a permission decision.
            let dir = pm.dir.join("agents").join(&alias);
            if segs.len() == 3 {
                let mut out = Vec::new();
                if let Ok(entries) = std::fs::read_dir(&dir) {
                    for e in entries.flatten() {
                        let Some(name) = e.file_name().to_str().map(str::to_string) else {
                            continue;
                        };
                        if name.starts_with('.') {
                            continue;
                        }
                        let Ok(meta) = e.path().symlink_metadata() else {
                            continue;
                        };
                        if meta.file_type().is_symlink() || !meta.is_file() {
                            continue;
                        }
                        let base = format!("agents/{alias}/profile");
                        out.push(
                            Entry {
                                name: name.clone(),
                                path: format!("{base}/{name}"),
                                kind: "text",
                                size: Some(meta.len()),
                                mime: None,
                            }
                            .json(),
                        );
                    }
                }
                return Ok(json!({"path": norm, "entries": out}));
            }
            return Err(Error::rejected(format!(
                "wiki ls '{norm}' refused: profile/ is flat — read the file itself"
            )));
        }
        View::Memory { alias } => {
            let base = format!("agents/{alias}/memory");
            if segs.len() == 3 {
                // Project dirs holding lessons this agent authored.
                let mut out = Vec::new();
                let readable = crate::project_policy::readable(pm, &policy_spelling(caller));
                for p in memory_projects(pm, &alias)? {
                    if !readable.contains(&p) {
                        continue;
                    }
                    out.push(
                        Entry {
                            path: format!("{base}/{p}"),
                            name: p,
                            kind: "dir",
                            size: None,
                            mime: None,
                        }
                        .json(),
                    );
                }
                return Ok(json!({"path": norm, "entries": out}));
            }
            if segs.len() == 4 {
                let project = segs[3];
                let mut out = Vec::new();
                for slug in memory_slugs(pm, &alias, project)? {
                    out.push(
                        Entry {
                            path: format!("{base}/{project}/{slug}.md"),
                            name: format!("{slug}.md"),
                            kind: "text",
                            size: None,
                            mime: None,
                        }
                        .json(),
                    );
                }
                return Ok(json!({"path": norm, "entries": out}));
            }
            return Err(Error::rejected(format!(
                "wiki ls '{norm}' refused: memory/ is <project>/<lesson>.md deep"
            )));
        }
        View::Real => {}
    }

    match segs[..] {
        ["agents"] => {
            let mut out = Vec::new();
            for alias in agent_dirs(pm, &vault)? {
                out.push(
                    Entry {
                        path: format!("agents/{alias}"),
                        name: alias,
                        kind: "dir",
                        size: None,
                        mime: None,
                    }
                    .json(),
                );
            }
            return Ok(json!({"path": norm, "entries": out}));
        }
        ["agents", alias] => {
            // The three layout areas always show — knowledge/ may not
            // exist in the vault yet but is part of the contract.
            let out: Vec<Value> = ["knowledge", "memory", "profile"]
                .iter()
                .map(|name| {
                    Entry {
                        name: name.to_string(),
                        path: format!("agents/{alias}/{name}"),
                        kind: "dir",
                        size: None,
                        mime: None,
                    }
                    .json()
                })
                .collect();
            return Ok(json!({"path": norm, "entries": out}));
        }
        ["users"] => {
            // Operator sees every member dir; a member sees only own;
            // allowed() already refused agents/public.
            let mut names = Vec::new();
            if let Ok(entries) = std::fs::read_dir(vault.join("users")) {
                for e in entries.flatten() {
                    if e.file_type().is_ok_and(|t| t.is_dir() && !t.is_symlink()) {
                        if let Some(name) = e.file_name().to_str() {
                            if !name.starts_with('.') {
                                names.push(name.to_string());
                            }
                        }
                    }
                }
            }
            if let Caller::User(u) = caller {
                names.retain(|n| n == u);
            }
            names.sort();
            let entries: Vec<Value> = names
                .into_iter()
                .map(|name| {
                    Entry {
                        path: format!("users/{name}"),
                        name,
                        kind: "dir",
                        size: None,
                        mime: None,
                    }
                    .json()
                })
                .collect();
            return Ok(json!({"path": norm, "entries": entries}));
        }
        _ => {}
    }

    let abs = resolve(&vault, &norm)?;
    match abs.symlink_metadata() {
        Ok(m) if m.is_dir() => {
            let mut entries = read_dir_entries(&abs, &norm)?;
            // `projects/` names no single project, so the gate above admits it
            // — but listing it would name every project, including the ones
            // this caller cannot read. A child they cannot read is dropped, not
            // marked: a listing must not enumerate what a page cannot show.
            if norm == "projects" {
                entries.retain(|entry| admitted(pm, caller, &entry.path));
            }
            let entries = entries.iter().map(Entry::json).collect::<Vec<_>>();
            Ok(json!({"path": norm, "entries": entries}))
        }
        Ok(m) if m.is_file() => Err(Error::rejected(format!(
            "wiki ls '{norm}' refused: a file, not a directory"
        ))),
        Ok(_) => Err(Error::rejected(format!(
            "wiki ls '{norm}' refused: not a directory"
        ))),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            // The root always advertises these folders, and `users/`
            // already lists as empty when the directory has not been
            // created. `global/` and `projects/` must do the same, or
            // an assistant copies the root listing, gets a tool error,
            // and cannot tell "nothing filed here" from a broken wiki.
            // `agents/<alias>` likewise always advertises `knowledge`,
            // which may not exist in the vault yet.
            if matches!(
                segs[..],
                ["global"] | ["projects"] | ["agents", _, "knowledge"]
            ) {
                return Ok(json!({"path": norm, "entries": []}));
            }
            Err(Error::rejected(format!(
                "wiki ls '{norm}': no such directory"
            )))
        }
        Err(e) => Err(e.into()),
    }
}

/// The memory store's project keys whose lessons `alias` authored.
fn memory_projects(pm: &Pm, alias: &str) -> Result<Vec<String>> {
    let mut out = BTreeSet::new();
    for m in crate::memory::load_all(&pm.dir)? {
        if m.front.author.as_deref() == Some(alias) {
            out.insert(m.project.clone());
        }
    }
    Ok(out.into_iter().collect())
}

/// Lesson slugs `alias` authored in `project`.
fn memory_slugs(pm: &Pm, alias: &str, project: &str) -> Result<Vec<String>> {
    let mut out = Vec::new();
    for m in crate::memory::load_all(&pm.dir)? {
        if m.project == project && m.front.author.as_deref() == Some(alias) {
            out.push(m.front.id.clone());
        }
    }
    out.sort();
    Ok(out)
}

/// The memory record for `agents/<a>/memory/<proj>/<slug>.md`.
fn memory_file(pm: &Pm, alias: &str, project: &str, slug: &str) -> Result<PathBuf> {
    let slug = slug.strip_suffix(".md").unwrap_or(slug);
    for m in crate::memory::load_all(&pm.dir)? {
        if m.project == project && m.front.id == slug {
            if m.front.author.as_deref() != Some(alias) {
                return Err(Error::rejected(format!(
                    "wiki read 'agents/{alias}/memory/{project}/{slug}.md' refused: \
                     lesson '{slug}' is not {alias}'s (author: {})",
                    m.front.author.as_deref().unwrap_or("unknown")
                )));
            }
            return Ok(m.path.clone());
        }
    }
    Err(Error::rejected(format!(
        "wiki read 'agents/{alias}/memory/{project}/{slug}.md': no such lesson"
    )))
}

/// A profile view file's real path — `<pm>/agents/<alias>/<name>`,
/// symlink-refused, cap-checked.
fn profile_file(pm: &Pm, alias: &str, name: &str) -> Result<PathBuf> {
    let path = pm.dir.join("agents").join(alias).join(name);
    match path.symlink_metadata() {
        Ok(m) if m.file_type().is_symlink() => Err(Error::rejected(format!(
            "wiki profile '{alias}/{name}' is a symlink — agent files are never read \
             through links"
        ))),
        Ok(m) if m.is_file() => Ok(path),
        Ok(_) => Err(Error::rejected(format!(
            "wiki profile 'agents/{alias}/profile/{name}': not a file"
        ))),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Err(Error::rejected(format!(
            "wiki read 'agents/{alias}/profile/{name}': no such file"
        ))),
        Err(e) => Err(e.into()),
    }
}

#[cfg(test)]
mod before_mv_lock {
    use std::cell::RefCell;
    type Hook = Box<dyn FnOnce()>;
    thread_local! {
        static HOOK: RefCell<Option<Hook>> = const { RefCell::new(None) };
    }
    pub(super) fn set(f: impl FnOnce() + 'static) {
        HOOK.with(|h| *h.borrow_mut() = Some(Box::new(f)));
    }
    pub(super) fn run() {
        if let Some(f) = HOOK.with(|h| h.borrow_mut().take()) {
            f();
        }
    }
}

/// The daemon's name for an accepted upload's staging dir —
/// CAD-911 — TEST-ONLY synchronization hooks for the `put_blob`
/// unit tests; `cfg(test)` keeps every byte of this module out of
/// shipped binaries and libraries. It is NOT a production hook: no
/// request field, env var or exported API reaches it — a test arms a
/// per-thread, one-shot [`Pause`] on the thread that will run
/// `put_blob`, and only that thread's next call parks, exactly once,
/// at the publication↔pointer-lock seam. Ordering is established by
/// channels, never sleeps; every wait is bounded so a panicking
/// controller cannot strand a thread.
#[cfg(test)]
mod test_pause {
    use std::cell::RefCell;
    use std::sync::mpsc::{channel, Receiver, Sender};
    use std::time::Duration;

    /// The half parked inside `put_blob` — installed by [`arm`] on the
    /// calling thread, consumed by [`at_publish_seam`].
    pub(super) struct Pause {
        reached: Sender<()>,
        release: Receiver<()>,
    }

    /// The controlling half a test holds: [`Control::arrived`] resolves
    /// once the armed call has published its blob; [`Control::release`]
    /// lets it run on to the pointer lock.
    pub(super) struct Control {
        arrived: Receiver<()>,
        release: Sender<()>,
    }

    /// How a parked call's bounded release wait ended.
    ///
    /// The three outcomes are deliberately distinct because they license
    /// different choreography conclusions:
    /// - `Released`: the controller explicitly released the parked call —
    ///   the intended sequence ran.
    /// - `Timeout`: the controller NEVER released within the bound while
    ///   still connected — the parked call did not wait for its partner,
    ///   so the strict ordering the test set up did not happen. Failing
    ///   loudly (rather than resuming as if success) is what keeps a
    ///   controller stall past the bound from silently re-sequencing
    ///   the race into a passing-by-accident sequential run.
    /// - `Disconnected`: the controller was dropped — the test's
    ///   controller thread panicked or finished early — so the parked
    ///   call resumes for bounded teardown rather than stranding.
    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    pub(super) enum WaitOutcome {
        Released,
        Timeout,
        Disconnected,
    }

    /// No parked call outlives this bound and no controller wait
    /// exceeds it: a test that panics drops its channel end, and a
    /// stuck call fails the test instead of hanging the suite.
    const BOUND: Duration = Duration::from_secs(60);

    thread_local! {
        static ARMED: RefCell<Option<Pause>> = const { RefCell::new(None) };
        /// A private cfg(test) bound override. `None` means the real
        /// 60s `BOUND`; a lifecycle test sets a tiny per-test value so
        /// the timeout path is exercised without a 60s-per-run cost.
        /// Scoped to the arming thread and consumed by `arm`/`wait` —
        /// never a production knob and never visible to other tests.
        static WAIT_BOUND: RefCell<Option<Duration>> = const { RefCell::new(None) };
    }

    /// Arm the NEXT `put_blob` call made by THIS thread — one shot,
    /// consumed when it fires; other threads and later calls see
    /// nothing. Re-arming replaces a stale pause, whose `Control`
    /// then times out rather than deadlocking.
    pub(super) fn arm() -> Control {
        let (reached, arrived) = channel();
        let (release, hold) = channel();
        ARMED.with(|armed| {
            *armed.borrow_mut() = Some(Pause {
                reached,
                release: hold,
            });
        });
        Control { arrived, release }
    }

    /// Set a private cfg(test) release-wait bound for THIS thread's
    /// next parked call — the lifecycle tests' per-test bound, so a
    /// `Timeout` outcome is provable without a real 60s wait. `None`
    /// restores the default `BOUND`. Test-only; consumed by the same
    /// thread's `arm`/`wait`, cleared on `drop`/`clear`.
    pub(super) fn set_wait_bound(bound: Option<Duration>) {
        WAIT_BOUND.with(|b| {
            *b.borrow_mut() = bound;
        });
    }

    /// The bounded release wait, separated so the outcome is
    /// inspectable: `Timeout` and `Disconnected` are different
    /// failure geometries and must not be conflated.
    ///
    /// - `Released` → the controller released the parked call.
    /// - `Timeout` → the bound elapsed with the controller still
    ///   connected: it never released. The parked call did NOT
    ///   synchronize — treat this as loud failure, never a resume.
    /// - `Disconnected` → the controller's `Control` was dropped while
    ///   the call was parked: the test orchestrator is gone, so the
    ///   call resumes for bounded teardown rather than stranding.
    pub(super) fn wait_for_release(release: &Receiver<()>, bound: Duration) -> WaitOutcome {
        match release.recv_timeout(bound) {
            Ok(()) => WaitOutcome::Released,
            Err(std::sync::mpsc::RecvTimeoutError::Timeout) => WaitOutcome::Timeout,
            Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => WaitOutcome::Disconnected,
        }
    }

    /// The seam inside `put_blob`: blob bytes published, pointer lock
    /// not yet taken, no lock held. Fires once on the armed thread
    /// only; unarmed it is a no-op, so unrelated parallel tests are
    /// untouched.
    ///
    /// A `Timeout` outcome FAILS the test: the parked call did not wait
    /// for its partner, so the strict choreography did not happen and
    /// continuing would let a later assertion pass on a silently
    /// degraded schedule. `Disconnected` resumes — the controller
    /// already dropped, so the call unwinds for bounded teardown.
    pub(super) fn at_publish_seam() {
        let pause = ARMED.with(|armed| armed.borrow_mut().take());
        if let Some(pause) = pause {
            let bound = WAIT_BOUND.with(|b| b.borrow().unwrap_or(BOUND));
            let _ = pause.reached.send(());
            match wait_for_release(&pause.release, bound) {
                WaitOutcome::Released | WaitOutcome::Disconnected => {}
                WaitOutcome::Timeout => {
                    panic!(
                        "the armed put_blob's controller never released it \
                         within {bound:?} — the strict publish/pointer-lock \
                         choreography did not run, so the test must not \
                         resume it as if it had"
                    );
                }
            }
        }
    }

    impl Control {
        /// Block until the armed call parks at the seam — bounded, so
        /// a call that never arrives fails the test, not the suite.
        pub(super) fn arrived(&self) {
            self.arrived
                .recv_timeout(BOUND)
                .expect("the armed put_blob never reached the publish seam");
        }
        /// Release the parked call toward the pointer lock.
        pub(super) fn release(&self) {
            let _ = self.release.send(());
        }
    }
}

/// Search the derived index. The caller and path checks remain the wiki's
/// existing allowlist; the index is only a candidate finder.
pub fn search(pm: &Pm, state_dir: &Path, caller: &Caller, q: &str, base: &str) -> Result<Value> {
    if !admitted(pm, caller, base) {
        return Err(no_such_page(base));
    }
    let mut found = index::search(pm, state_dir, caller, q, base)?;
    // A base inside the caller's tree is not enough: an index search can return
    // a hit from anywhere, so every hit is asked the same question the page
    // itself would be.
    if let Some(hits) = found.get_mut("matches").and_then(|m| m.as_array_mut()) {
        hits.retain(|hit| {
            hit["path"]
                .as_str()
                .is_some_and(|path| admitted(pm, caller, path))
        });
    }
    Ok(found)
}

/// `wiki history` — `git log` for a page, mapped to its tracker
/// path: real pages `wiki/<path>` (plus a blob's pointer), profile
/// views `agents/<a>/<file>`, memory views `<proj>/memory/<slug>.md`.
pub fn history(pm: &Pm, caller: &Caller, path: &str, limit: usize) -> Result<Value> {
    let norm = normalize(path)?;
    // A page that does not exist has an empty history, not an error, so a page
    // the caller may not see answers exactly that.
    if !admitted(pm, caller, path) {
        return Ok(json!({"path": norm, "commits": []}));
    }
    if norm.is_empty() {
        return Err(Error::rejected(
            "wiki history '' refused: the root has no file log",
        ));
    }
    let segs: Vec<&str> = norm.split('/').collect();
    allowed(pm, caller, Op::Read, &segs)?;
    let vault = vault_dir(pm)?;
    let rels: Vec<PathBuf> = match classify(&segs) {
        View::Profile { alias } => {
            if segs.len() != 4 {
                return Err(Error::rejected(format!(
                    "wiki history '{norm}' refused: profile logs are profile/<file>"
                )));
            }
            vec![PathBuf::from("agents").join(&alias).join(segs[3])]
        }
        View::Memory { alias } => {
            if segs.len() != 5 {
                return Err(Error::rejected(format!(
                    "wiki history '{norm}' refused: memory logs are \
                     memory/<project>/<lesson>.md"
                )));
            }
            let file = memory_file(pm, &alias, segs[3], segs[4])?;
            vec![file.strip_prefix(&pm.dir).unwrap_or(&file).to_path_buf()]
        }
        View::Real => {
            // The page and its pointer: a blob's log rides the pointer
            // file; a text page's rides the file itself. Either or both
            // may exist — `git log` over both keeps a rm'd page's story.
            vec![
                git_rel(pm, &resolve(&vault, &norm)?)?,
                git_rel(pm, &vault.join(format!("{norm}.blob")))?,
            ]
        }
    };
    let mut args: Vec<std::ffi::OsString> = vec![
        "-C".into(),
        pm.dir.clone().into_os_string(),
        "log".into(),
        format!("-{}", limit.min(HISTORY_CAP)).into(),
        "-z".into(),
        "--format=%H%x1f%at%x1f%B%x1e".into(),
        "--".into(),
    ];
    for rel in &rels {
        args.push(rel.clone().into_os_string());
    }
    let out = crate::reaper::output(Command::new("git").args(&args))?;
    if !out.status.success() {
        return Err(Error::internal(format!(
            "git log failed: {}",
            String::from_utf8_lossy(&out.stderr)
        )));
    }
    let text = String::from_utf8_lossy(&out.stdout);
    let mut commits = Vec::new();
    for rec in text.split('\u{1e}') {
        let rec = rec.trim_start_matches('\0');
        if rec.is_empty() {
            continue;
        }
        let mut parts = rec.splitn(3, '\u{1f}');
        let (sha, at, body) = (
            parts.next().unwrap_or("").to_string(),
            parts.next().unwrap_or("0").to_string(),
            parts.next().unwrap_or(""),
        );
        let actor = body
            .lines()
            .find_map(|l| l.strip_prefix("Actor: "))
            .unwrap_or("")
            .to_string();
        let subject = body.lines().next().unwrap_or("").to_string();
        commits.push(json!({
            "sha": sha,
            "at": at.parse::<u64>().unwrap_or(0),
            "subject": subject,
            "actor": actor,
        }));
    }
    Ok(json!({"path": norm, "commits": commits}))
}

#[cfg(test)]
mod tests;
