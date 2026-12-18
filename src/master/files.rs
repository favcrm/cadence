//! Agent file persistence, identity management, tamper verification,
//! escalation logging, and briefing composition for [`super`].

#![forbid(unsafe_code)]
#![cfg_attr(not(test), deny(clippy::wildcard_imports, clippy::unwrap_used))]

use std::path::{Path, PathBuf};

use serde_json::{json, Value};
use sha2::{Digest, Sha256};

use crate::error::{Error, Result};
use crate::issue::Pm;

use super::{
    AGENT_MAX_CHARS, AGENT_TEMPLATE, ALIAS, FILES, IDENTITY_MAX_CHARS, IDENTITY_TEMPLATE,
    SOUL_MAX_CHARS, SOUL_TEMPLATE,
};

/// The master's working directory: an empty folder under the state dir
/// (review round 1, I4). Never the tracker or a repo — Claude would load
/// a CLAUDE.md, `.mcp.json`, hooks or `.claude/settings*.json` any
/// agent can plant there.
pub fn workdir(state_dir: &Path) -> PathBuf {
    state_dir.join("master").join("cwd")
}

/// `<pm>/agents/<slug>` — the agent's folder.
pub fn agent_dir(pm_dir: &Path, slug: &str) -> PathBuf {
    pm_dir.join("agents").join(slug)
}

fn check_slug(slug: &str) -> Result<()> {
    if slug.is_empty()
        || slug.len() > 64
        || !slug
            .chars()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-')
    {
        return Err(Error::rejected(format!(
            "Bad agent slug '{slug}' — lowercase letters, digits and '-'"
        )));
    }
    Ok(())
}

/// Refuse a name outside [`FILES`] and text over its cap. Refused, never
/// truncated.
pub fn check_file(name: &str, text: &str) -> Result<()> {
    let cap = match name {
        "IDENTITY.md" => IDENTITY_MAX_CHARS,
        "SOUL.md" => SOUL_MAX_CHARS,
        "AGENT.md" => AGENT_MAX_CHARS,
        "permissions.yaml" => {
            return Err(Error::rejected(
                "agents/master/permissions.yaml is operator-owned — the master cannot write it, \
                 and `master edit` does not either. The operator saves rules with \
                 `cadence master always-allow` and removes them with `cadence master revoke-permission`",
            ))
        }
        other => {
            return Err(Error::rejected(format!(
                "'{other}' is not an agent file — one of {}",
                FILES.join(", ")
            )))
        }
    };
    if text.trim().is_empty() {
        return Err(Error::rejected(format!("{name} is empty")));
    }
    let chars = text.chars().count();
    if chars > cap {
        return Err(Error::rejected(format!(
            "{name} is {chars} characters — the cap is {cap}; shorten it"
        )));
    }
    Ok(())
}

/// The folder, refusing symlinks anywhere on `agents/<slug>` — the
/// writer never follows a link out of the tracker.
pub(super) fn real_dir(pm_dir: &Path, slug: &str) -> Result<PathBuf> {
    check_slug(slug)?;
    let agents = pm_dir.join("agents");
    let dir = agent_dir(pm_dir, slug);
    for p in [&agents, &dir] {
        if p.symlink_metadata().is_ok_and(|m| m.is_symlink()) {
            return Err(Error::rejected(format!(
                "{} is a symlink — agent files are never written through links",
                p.display()
            )));
        }
    }
    Ok(dir)
}

/// The file `install_defaults` writes when `name` is missing —
/// `master status` resolves would-be prefs against the same templates
/// without installing anything.
pub fn default_template(slug: &str, name: &str) -> Option<&'static str> {
    match (slug, name) {
        (ALIAS, "IDENTITY.md") => Some(IDENTITY_TEMPLATE),
        (ALIAS, "SOUL.md") => Some(SOUL_TEMPLATE),
        (ALIAS, "AGENT.md") => Some(AGENT_TEMPLATE),
        _ => None,
    }
}

fn write_atomic(path: &Path, text: &str) -> Result<()> {
    if path.symlink_metadata().is_ok_and(|m| m.is_symlink()) {
        return Err(Error::rejected(format!(
            "{} is a symlink — refusing to write through it",
            path.display()
        )));
    }
    let tmp = path.with_extension("md.tmp");
    std::fs::write(&tmp, text)?;
    std::fs::rename(&tmp, path).inspect_err(|_| {
        let _ = std::fs::remove_file(&tmp);
    })?;
    Ok(())
}

/// Install the repo's default templates for every missing file of the
/// master, in one tracker commit. Existing files are never touched.
/// Returns the names installed (empty when nothing was missing).
pub fn install_defaults(pm: &Pm, actor: &str) -> Result<Vec<String>> {
    let dir = real_dir(&pm.dir, ALIAS)?;
    let _lock = pm.lock()?;
    let missing: Vec<&str> = FILES
        .iter()
        .copied()
        .filter(|name| dir.join(name).symlink_metadata().is_err())
        .collect();
    if missing.is_empty() {
        return Ok(vec![]);
    }
    std::fs::create_dir_all(&dir)?;
    let mut written = Vec::new();
    let undo = |written: &[PathBuf]| {
        for p in written {
            let _ = std::fs::remove_file(p);
        }
    };
    for name in &missing {
        let text = default_template(ALIAS, name).unwrap_or_default();
        let path = dir.join(name);
        if let Err(e) = write_atomic(&path, text) {
            undo(&written);
            return Err(e);
        }
        written.push(path);
    }
    if let Err(e) = crate::issue::write::commit(
        pm,
        &written,
        &format!("agents/{ALIAS}: install default {}", missing.join(", ")),
        &[],
        actor,
    ) {
        undo(&written);
        return Err(e);
    }
    Ok(missing.iter().map(|s| s.to_string()).collect())
}

/// Replace one agent file — the only writer of IDENTITY.md, SOUL.md and
/// AGENT.md. The daemon calls it for the proven operator only. Validated and
/// secret-scanned before anything is written; one tracker commit.
pub fn write_file(pm: &Pm, slug: &str, name: &str, text: &str, actor: &str) -> Result<Value> {
    check_file(name, text)?;
    let warnings = crate::secret::guard(&format!("agents/{slug}/{name}"), text)?;
    let dir = real_dir(&pm.dir, slug)?;
    let _lock = pm.lock()?;
    std::fs::create_dir_all(&dir)?;
    let path = dir.join(name);
    let before = std::fs::read(&path).ok();
    write_atomic(&path, text)?;
    if let Err(e) = crate::issue::write::commit(
        pm,
        std::slice::from_ref(&path),
        &format!("agents/{slug}: write {name}"),
        &[],
        actor,
    ) {
        // Put the old file back — a refused commit leaves no write.
        match &before {
            Some(old) => {
                let _ = std::fs::write(&path, old);
            }
            None => {
                let _ = std::fs::remove_file(&path);
            }
        }
        return Err(e);
    }
    let mut out = json!({
        "agent": slug,
        "file": name,
        "path": path,
        "changed": before.as_deref() != Some(text.as_bytes()),
    });
    if !warnings.is_empty() {
        out["secret_warnings"] = crate::secret::warnings_json(&warnings);
    }
    Ok(out)
}

/// Remove one agent file through the same lock and tracker commit as
/// [`write_file`]. The master slug is refused: those files are the
/// running master's briefing, not a settings profile.
pub fn remove_file(pm: &Pm, slug: &str, name: &str, actor: &str) -> Result<Value> {
    if slug == ALIAS {
        return Err(Error::rejected(
            "agents/master is the master briefing — settings cannot remove it",
        ));
    }
    if !FILES.contains(&name) {
        return Err(Error::rejected(format!(
            "'{name}' is not an agent file — one of {}",
            FILES.join(", ")
        )));
    }
    let dir = real_dir(&pm.dir, slug)?;
    let _lock = pm.lock()?;
    let path = dir.join(name);
    if path.symlink_metadata().is_ok_and(|m| m.is_symlink()) {
        return Err(Error::rejected(format!(
            "{} is a symlink — refusing to remove through it",
            path.display()
        )));
    }
    let before = match std::fs::read(&path) {
        Ok(bytes) => bytes,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            return Ok(json!({"agent": slug, "file": name, "removed": false}));
        }
        Err(e) => {
            return Err(Error::rejected(format!(
                "cannot read {}: {e}",
                path.display()
            )))
        }
    };
    std::fs::remove_file(&path)?;
    if let Err(e) = crate::issue::write::commit(
        pm,
        std::slice::from_ref(&path),
        &format!("agents/{slug}: remove {name}"),
        &[],
        actor,
    ) {
        let _ = std::fs::write(&path, &before);
        return Err(e);
    }
    Ok(json!({"agent": slug, "file": name, "removed": true}))
}

/// Read the agent's files in [`FILES`] order, refusing symlinks and
/// files over their caps. `all` requires every file; otherwise a
/// missing one is skipped.
pub fn read_files(pm_dir: &Path, slug: &str, all: bool) -> Result<Vec<(String, String)>> {
    let dir = real_dir(pm_dir, slug)?;
    let mut out = Vec::new();
    for name in FILES {
        let path = dir.join(name);
        let meta = path.symlink_metadata();
        if meta.as_ref().is_ok_and(|m| m.is_symlink()) {
            return Err(Error::rejected(format!(
                "{} is a symlink — agent files are never read through links",
                path.display()
            )));
        }
        if meta.is_err() && !all {
            continue;
        }
        let text = std::fs::read_to_string(&path)
            .map_err(|e| Error::rejected(format!("cannot read {}: {e}", path.display())))?;
        check_file(name, &text)?;
        out.push((name.to_string(), text));
    }
    Ok(out)
}

/// The workspace coordinator's committed identity: its display name and agreed
/// tone from the protected files, plus the content revision a write fences on.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Identity {
    pub name: Option<String>,
    pub tone: Option<String>,
    /// sha256 over IDENTITY.md+SOUL.md; opaque, changes on every applied write.
    pub revision: String,
}

/// Read one master file, refusing a symlink and a file over its cap. `None`
/// only when the file is genuinely absent (an install from before
/// IDENTITY.md existed, or a never-installed `agents/master`).
fn read_one(pm_dir: &Path, slug: &str, name: &str) -> Result<Option<String>> {
    let dir = real_dir(pm_dir, slug)?;
    let path = dir.join(name);
    let meta = path.symlink_metadata();
    if meta.as_ref().is_ok_and(|m| m.is_symlink()) {
        return Err(Error::rejected(format!(
            "{} is a symlink — agent files are never read through links",
            path.display()
        )));
    }
    match meta {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(e) => {
            return Err(Error::rejected(format!(
                "cannot read {}: {e}",
                path.display()
            )))
        }
        Ok(_) => {}
    }
    let text = std::fs::read_to_string(&path)
        .map_err(|e| Error::rejected(format!("cannot read {}: {e}", path.display())))?;
    check_file(name, &text)?;
    Ok(Some(text))
}

/// The revision of the identity files and effective avatar: length-prefixed
/// so no distinct set of values can concatenate alike.
pub fn identity_revision(identity_text: &str, soul_text: &str, look: &str) -> String {
    digest(&format!(
        "{}:{identity_text}|{}:{soul_text}|{}:{look}",
        identity_text.len(),
        soul_text.len(),
        look.len()
    ))
}

/// Read the effective workspace identity. A missing file is unset; a
/// malformed managed section or a refused read is an error, never a silent
/// unset.
pub fn read_identity(pm_dir: &Path, look: &str) -> Result<Identity> {
    let identity = read_one(pm_dir, ALIAS, "IDENTITY.md")?.unwrap_or_default();
    let soul = read_one(pm_dir, ALIAS, "SOUL.md")?.unwrap_or_default();
    identity_from_sources(&identity, &soul, look)
}

/// Read only verified source bytes for UI and per-turn context. Unlike the
/// launch check, this never trusts-once or updates the protected baseline.
pub fn read_verified_identity(state_dir: &Path, pm_dir: &Path, look: &str) -> Result<Identity> {
    let identity = read_one(pm_dir, ALIAS, "IDENTITY.md")?.unwrap_or_default();
    let soul = read_one(pm_dir, ALIAS, "SOUL.md")?.unwrap_or_default();
    let agent = read_one(pm_dir, ALIAS, "AGENT.md")?.unwrap_or_default();
    if let Some(reason) = tampered_sources(
        state_dir,
        ALIAS,
        [
            ("IDENTITY.md", identity.as_str()),
            ("SOUL.md", soul.as_str()),
            ("AGENT.md", agent.as_str()),
        ],
    ) {
        return Err(Error::invalid("agent_files_changed", reason));
    }
    identity_from_sources(&identity, &soul, look)
}

fn identity_from_sources(identity: &str, soul: &str, look: &str) -> Result<Identity> {
    Ok(Identity {
        name: crate::managed_section::value(identity, "name")?,
        tone: crate::managed_section::value(soul, "tone")?,
        revision: identity_revision(identity, soul, look),
    })
}

/// Write the workspace identity through the same protected-writer path as
/// [`write_file`]: bounded managed sections, secret scan, one tracker commit
/// for both files, rollback on a failed commit. `expected_revision` is
/// re-checked under the writer lock, so a stale editor never overwrites a
/// newer identity. `None` leaves a field untouched; an empty value clears it.
pub fn write_identity(
    pm: &Pm,
    expected_revision: &str,
    look: &str,
    name: Option<&str>,
    tone: Option<&str>,
    actor: &str,
) -> Result<Identity> {
    let dir = real_dir(&pm.dir, ALIAS)?;
    let _lock = pm.lock()?;
    std::fs::create_dir_all(&dir)?;
    // Fence on what `read_identity` reports — the RAW files, where a missing
    // file is empty — then seed a missing target from its template only for
    // the new text. Substituting the template before the comparison would
    // make a never-installed IDENTITY.md look stale to its own projection.
    let identity_raw = read_one(&pm.dir, ALIAS, "IDENTITY.md")?;
    let soul_raw = read_one(&pm.dir, ALIAS, "SOUL.md")?;
    let current = identity_revision(
        identity_raw.as_deref().unwrap_or(""),
        soul_raw.as_deref().unwrap_or(""),
        look,
    );
    if current != expected_revision {
        return Err(Error::rejected(format!(
            "master identity revision is stale (current {current}) — reload the \
             identity and retry"
        )));
    }
    let identity_before = identity_raw.unwrap_or_else(|| IDENTITY_TEMPLATE.to_string());
    let soul_before = soul_raw.unwrap_or_else(|| SOUL_TEMPLATE.to_string());
    let mut staged: Vec<(PathBuf, Option<Vec<u8>>)> = Vec::new();
    let apply = (|| -> Result<()> {
        let mut stage = |next: String, file: &str| -> Result<()> {
            check_file(file, &next)?;
            crate::secret::guard(&format!("agents/{ALIAS}/{file}"), &next)?;
            let path = dir.join(file);
            let before = std::fs::read(&path).ok();
            write_atomic(&path, &next)?;
            staged.push((path, before));
            Ok(())
        };
        if let Some(name) = name {
            let next = crate::managed_section::set(
                &identity_before,
                "name",
                &crate::managed_section::line("name", name),
            )?;
            stage(next, "IDENTITY.md")?;
        }
        if let Some(tone) = tone {
            let next = crate::managed_section::set(
                &soul_before,
                "tone",
                &crate::managed_section::line("tone", tone),
            )?;
            stage(next, "SOUL.md")?;
        }
        if !staged.is_empty() {
            let paths: Vec<PathBuf> = staged.iter().map(|(path, _)| path.clone()).collect();
            crate::issue::write::commit(
                pm,
                &paths,
                &format!("agents/{ALIAS}: set identity"),
                &[],
                actor,
            )?;
        }
        Ok(())
    })();
    if let Err(e) = apply {
        for (path, before) in staged {
            match before {
                Some(old) => {
                    let _ = std::fs::write(&path, old);
                }
                None => {
                    let _ = std::fs::remove_file(&path);
                }
            }
        }
        return Err(e);
    }
    read_identity(&pm.dir, look)
}

/// Record only the identity sources explicitly changed by the protected writer;
/// an unrelated source must retain its baseline for the post-write check.
pub fn record_identity(
    state_dir: &Path,
    pm_dir: &Path,
    name_changed: bool,
    tone_changed: bool,
) -> Result<()> {
    for (name, changed) in [("IDENTITY.md", name_changed), ("SOUL.md", tone_changed)] {
        if !changed {
            continue;
        }
        if let Some(text) = read_one(pm_dir, ALIAS, name)? {
            record(state_dir, ALIAS, name, &digest(&text))?;
        }
    }
    Ok(())
}

/// sha256 of one file's text.
pub fn digest(text: &str) -> String {
    Sha256::digest(text.as_bytes())
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

fn record_path(state_dir: &Path) -> PathBuf {
    state_dir.join("agent-files.json")
}

pub(super) fn load_records(state_dir: &Path) -> Value {
    std::fs::read_to_string(record_path(state_dir))
        .ok()
        .and_then(|t| serde_json::from_str(&t).ok())
        .filter(Value::is_object)
        .unwrap_or_else(|| json!({}))
}

/// Remember the digest of `name` the operator's writer (or the
/// installer) left.
pub fn record(state_dir: &Path, slug: &str, name: &str, digest: &str) -> Result<()> {
    let mut all = load_records(state_dir);
    if !all[slug].is_object() {
        all[slug] = json!({});
    }
    all[slug][name] = json!({"digest": digest, "at": crate::issue::time::now_epoch()});
    let path = record_path(state_dir);
    let tmp = path.with_extension("json.tmp");
    std::fs::write(&tmp, serde_json::to_vec_pretty(&all)?)?;
    std::fs::rename(&tmp, &path)?;
    Ok(())
}

/// The launch check: each file must be the one the operator's writer
/// (or the installer) last recorded. It checks every file before it
/// records anything, so a refusal writes nothing. A file with no record
/// yet (placed before this check existed, or just installed) is
/// trusted once and recorded.
pub fn verify(state_dir: &Path, slug: &str, files: &[(String, String)]) -> Result<()> {
    let all = load_records(state_dir);
    let mut unrecorded = Vec::new();
    for (name, text) in files {
        let now = digest(text);
        match all[slug][name]["digest"].as_str() {
            None => unrecorded.push((name, now)),
            Some(known) if known == now => {}
            Some(_) => {
                return Err(Error::invalid(
                    "agent_files_changed",
                    format!(
                        "agents/{slug}/{name} changed outside `cadence master edit` — refusing \
                         to brief the master from it. Review it, then re-save it as the \
                         operator: `cadence master edit {name} --file <path>`"
                    ),
                ))
            }
        }
    }
    for (name, d) in unrecorded {
        record(state_dir, slug, name, &d)?;
    }
    Ok(())
}

/// The read-only half of [`verify`] (CAD-1586): `Some(reason)` when a
/// file's current digest contradicts the recorded baseline — the same
/// refusal `verify` raises — without the trust-once recording `verify`
/// performs. `master status` reports drift; it never records.
pub fn tampered_file(state_dir: &Path, slug: &str, files: &[(String, String)]) -> Option<String> {
    tampered_sources(
        state_dir,
        slug,
        files
            .iter()
            .map(|(name, text)| (name.as_str(), text.as_str())),
    )
}

fn tampered_sources<'a>(
    state_dir: &Path,
    slug: &str,
    files: impl IntoIterator<Item = (&'a str, &'a str)>,
) -> Option<String> {
    let all = load_records(state_dir);
    for (name, text) in files {
        match all[slug][name]["digest"].as_str() {
            Some(known) if known != digest(text) => {
                return Some(format!(
                    "agents/{slug}/{name} changed outside `cadence master edit` — \
                     `master start` refuses to brief the master from it. Review it, \
                     then re-save it as the operator: `cadence master edit {name} --file <path>`"
                ));
            }
            _ => {}
        }
    }
    None
}

/// Longest escalation summary the operator is shown.
pub const ESCALATION_SUMMARY_MAX: usize = 4_000;

fn escalations_path(state_dir: &Path) -> PathBuf {
    state_dir.join("escalations.json")
}

/// The escalations the daemon recorded (CAD-339), keyed
/// `<issue>/<question report>`: `{issue, question, summary, by, at}`.
/// Only the daemon's `question_escalate` writes this file — a report
/// file can never put a question in front of the operator.
pub fn escalations(state_dir: &Path) -> serde_json::Map<String, Value> {
    std::fs::read_to_string(escalations_path(state_dir))
        .ok()
        .and_then(|t| serde_json::from_str::<Value>(&t).ok())
        .and_then(|v| v.as_object().cloned())
        .unwrap_or_default()
}

/// Record one escalation; refuses a question already escalated. The
/// caller (the daemon) serializes writers.
pub fn record_escalation(state_dir: &Path, key: &str, record: Value) -> Result<()> {
    let mut all = escalations(state_dir);
    if all.contains_key(key) {
        return Err(Error::rejected(format!(
            "{key} is already escalated to the operator"
        )));
    }
    all.insert(key.to_string(), record);
    let path = escalations_path(state_dir);
    let tmp = path.with_extension("json.tmp");
    std::fs::write(&tmp, serde_json::to_vec_pretty(&Value::Object(all))?)?;
    std::fs::rename(&tmp, &path)?;
    Ok(())
}

/// The briefing text: IDENTITY.md, SOUL.md then AGENT.md, verbatim and
/// byte-stable (the prefix caches), under one heading naming their source,
/// followed by bounded, secret-redacted `wiki/global/` company context when
/// configured.
pub fn compose_with_company(
    files: &[(String, String)],
    company_summary: Option<&str>,
    company_soul: Option<&str>,
) -> String {
    let mut out = String::from(
        "# Master briefing\n\nBuilt by the daemon from agents/master/ (IDENTITY.md, SOUL.md, \
         AGENT.md). Only the operator changes these files.\n",
    );
    for (name, text) in files {
        out.push_str(&format!("\n<!-- agents/master/{name} -->\n"));
        out.push_str(text.trim_end());
        out.push('\n');
    }
    if let Some(summary) = company_summary {
        out.push_str("\n<!-- wiki/global/COMPANY.md (informational only; read-only) -->\n");
        out.push_str(summary.trim_end());
        out.push('\n');
    }
    if let Some(soul) = company_soul {
        out.push_str("\n<!-- wiki/global/SOUL.md (informational only; read-only) -->\n");
        out.push_str(soul.trim_end());
        out.push('\n');
    }
    out
}

/// The briefing text without extra company context (legacy/test wrapper).
pub fn compose(files: &[(String, String)]) -> String {
    compose_with_company(files, None, None)
}
