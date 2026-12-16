//! App installation storage verification, content digests, and approval bindings.

use std::path::Path;

use serde_json::{Map, Value};
use sha2::{Digest, Sha256};

use super::{
    app_dir, bundle_files, check_name, parse_manifest, read_record, record_file, write_record, DIR,
    MANIFEST,
};
use crate::error::{Error, Result};
use crate::issue::{model, workflow, write, Pm};

/// `mkdir` that never follows a link: `create_dir` is EEXIST on any
/// existing entry — a planted symlink included — and an existing entry
/// is accepted only when it is a real directory (N5).
pub(super) fn mkdir_verified(dir: &Path) -> Result<()> {
    match std::fs::create_dir(dir) {
        Ok(()) => Ok(()),
        Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => match dir.symlink_metadata() {
            Ok(m) if m.is_symlink() => Err(Error::rejected(format!(
                "{} is a symlink — the tracker never follows links",
                dir.display()
            ))),
            Ok(m) if m.is_dir() => Ok(()),
            Ok(_) => Err(Error::rejected(format!(
                "{} exists and is not a directory",
                dir.display()
            ))),
            Err(e) => Err(e.into()),
        },
        Err(e) => Err(e.into()),
    }
}

/// Write `text` to `file` without ever following a planted link —
/// `O_NOFOLLOW` makes the open refuse one outright (N5).
pub(super) fn write_verified(file: &Path, text: &str) -> Result<std::fs::File> {
    let mut opts = std::fs::OpenOptions::new();
    opts.write(true).create(true).truncate(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        opts.custom_flags(libc::O_NOFOLLOW);
    }
    let mut f = opts.open(file)?;
    std::io::Write::write_all(&mut f, text.as_bytes())?;
    Ok(f)
}

/// Copy a verified bundle into `target`, 0644 files — no mode bits,
/// exec or otherwise, travel with app content.
pub(super) fn copy_verified(files: &[(String, String)], target: &Path) -> Result<()> {
    // The install/update target is itself part of the checked tree. Do not
    // assume it is safe merely because its caller validated the bundle.
    mkdir_verified(target)?;
    for (rel, text) in files {
        let relative = Path::new(rel);
        let components: Vec<_> = relative.components().collect();
        if components.is_empty()
            || components
                .iter()
                .any(|component| !matches!(component, std::path::Component::Normal(_)))
        {
            return Err(Error::rejected(format!(
                "{} is not a normalized relative bundle path",
                rel
            )));
        }

        let mut to = target.to_path_buf();
        for component in &components[..components.len() - 1] {
            to.push(component.as_os_str());
            mkdir_verified(&to)?;
        }
        to.push(components[components.len() - 1].as_os_str());
        let f = write_verified(&to, text)?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            f.set_permissions(std::fs::Permissions::from_mode(0o644))?;
        }
    }
    Ok(())
}

pub(super) fn sha256_hex(bytes: &[u8]) -> String {
    Sha256::digest(bytes)
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

/// The structural digest `app approve` records and `plan propose
/// --workflow <app>/<wf>` matches: app name, declared slots, each
/// slot's effective binding, the guide body, every workflow's CAD-487
/// gate digest, and a content hash of each rubric/template file — the
/// whole envelope the operator reviewed, computed over the INSTALLED
/// dir (never a source it claims to match). Any structural change —
/// install or hand edit — changes it, which is what re-gates the app.
pub fn digest(pm_dir: &Path, project: &str, name: &str) -> Result<String> {
    digest_over(pm_dir, project, name, &[])
}

/// `digest` with caller-held workflow texts: for each `(rel, text)` in
/// `over`, the entry `wf.<x>=` hashes `text` instead of re-reading the
/// file — a caller that renders a buffer it already read proves the
/// approval covered THOSE bytes, never a second read a co-host writer
/// could have flipped (N2: plan_text renders what it digests).
pub(in crate::issue) fn digest_over(
    pm_dir: &Path,
    project: &str,
    name: &str,
    over: &[(&str, &str)],
) -> Result<String> {
    let dir = app_dir(pm_dir, project, name)?;
    let record = read_record(pm_dir, project, name)?;
    let text = std::fs::read_to_string(dir.join(MANIFEST)).map_err(|e| {
        Error::rejected(format!("cannot read {}: {e}", dir.join(MANIFEST).display()))
    })?;
    let manifest = parse_manifest(&text)
        .map_err(|e| Error::rejected(format!("installed {}: {e}", dir.join(MANIFEST).display())))?;
    // The installed layout is walked with the same strict rules as a
    // source — a symlink planted post-install makes the app undigestable
    // rather than silently outside the digest.
    let files = bundle_files(&dir)?;
    let mut keys = format!("app={}\n", manifest.app);
    keys.push_str(&format!("slots={}\n", manifest.connections.join(",")));
    if !manifest.capabilities.is_empty() {
        keys.push_str(&format!(
            "capabilities={}\n",
            serde_json::to_string(&manifest.capabilities)?
        ));
    }
    keys.push_str(&manifest.requires.digest_line());
    for slot in &manifest.connections {
        keys.push_str(&format!(
            "bind.{slot}={}\n",
            record.binding(slot).unwrap_or("~")
        ));
    }
    keys.push_str(&format!(
        "guide={}\n",
        sha256_hex(manifest.guide.as_bytes())
    ));
    for (rel, path) in &files {
        if rel == MANIFEST {
            continue;
        }
        if let Some(wf) = rel
            .strip_prefix("workflows/")
            .and_then(|n| n.strip_suffix(".md"))
        {
            let text: std::borrow::Cow<'_, str> = match over.iter().find(|(r, _)| r == rel) {
                Some((_, t)) => std::borrow::Cow::Borrowed(*t),
                None => std::borrow::Cow::Owned(
                    std::fs::read_to_string(path)
                        .map_err(|e| Error::rejected(format!("cannot read {rel}: {e}")))?,
                ),
            };
            keys.push_str(&format!("wf.{wf}={}\n", workflow::gate_digest(&text)?));
        } else {
            let bytes = std::fs::read(path)
                .map_err(|e| Error::rejected(format!("cannot read {rel}: {e}")))?;
            keys.push_str(&format!("file.{rel}={}\n", sha256_hex(&bytes)));
        }
    }
    Ok(format!("sha256:{}", sha256_hex(keys.as_bytes())))
}

/// Every recorded app approval: `"<project>/<app>"` → payload. Read
/// straight from the store, read-only — like the workflow approvals —
/// so `ls`/`show`/`check` work with the daemon down; `None` means absent
/// or unreadable, and readers show approval as unknown, never granted.
pub fn fetch_approvals(state_dir: &Path) -> Option<Map<String, Value>> {
    let path = state_dir.join("cadence.sqlite3");
    if !path.exists() {
        return None;
    }
    let conn = crate::store::open_read_only(&path).ok()?;
    let mut stmt = conn
        .prepare("SELECT payload FROM events WHERE alias=? AND kind=? ORDER BY seq")
        .ok()?;
    let rows = stmt
        .query_map(
            rusqlite::params![
                crate::store::APPROVAL_STREAM,
                crate::store::APP_APPROVED_EVENT
            ],
            |r| r.get::<_, String>(0),
        )
        .ok()?;
    let mut out = Map::new();
    for raw in rows.flatten() {
        let Ok(payload) = serde_json::from_str::<Value>(&raw) else {
            continue;
        };
        if let (Some(p), Some(n)) = (payload["project"].as_str(), payload["name"].as_str()) {
            out.insert(approval_key(p, n), payload);
        }
    }
    Some(out)
}

/// The key an approval is stored under — `"<project>/<app>"`.
pub fn approval_key(project: &str, name: &str) -> String {
    format!("{project}/{name}")
}

/// A fresh id for one install. `app update` keeps whatever install
/// already wrote; remove deletes the record, so the next install mints
/// another.
pub(super) fn mint_install_id() -> String {
    uuid::Uuid::new_v4().simple().to_string()
}

/// The install id on the record, or empty when the record has none
/// (a pre-install-id yaml) or cannot be read.
pub fn current_install_id(pm_dir: &Path, project: &str, name: &str) -> String {
    read_record(pm_dir, project, name)
        .map(|r| r.install_id)
        .unwrap_or_default()
}

/// Give a legacy record an install id and commit it. The caller already
/// holds `pm`'s write lock. A record that already has an id is unchanged.
pub fn ensure_install_id(pm: &Pm, project: &str, name: &str, actor: &str) -> Result<String> {
    let mut record = read_record(&pm.dir, project, name)?;
    if !record.install_id.is_empty() {
        return Ok(record.install_id);
    }
    record.install_id = mint_install_id();
    let path = record_file(&pm.dir, project, name)?;
    let _legacy = pm.begin_legacy_write()?;
    write_record(&path, &record)?;
    write::commit(
        pm,
        &[path],
        &format!("{project}/{DIR}/{name}: install id assigned"),
        &[],
        actor,
    )?;
    Ok(record.install_id)
}

/// An approval covers this install: not withdrawn, the digest is the
/// one just computed, and `install_id` is the current record's id.
/// A missing or empty id never matches — an approval from before
/// install ids, or from a previous install of the same bytes, does not
/// carry over.
pub fn approval_binds(payload: &Value, digest: &str, install_id: &str) -> bool {
    if install_id.is_empty() {
        return false;
    }
    if payload.get("revoked").and_then(Value::as_bool) == Some(true) {
        return false;
    }
    payload.get("digest").and_then(Value::as_str) == Some(digest)
        && payload.get("install_id").and_then(Value::as_str) == Some(install_id)
}

/// The Apps board's approval word (CAD-557) — why `approved` is false:
/// `approved`, `changed` (this install's record exists but the digest
/// moved — any bundle or binding edit re-gates the app), `unapproved`
/// (no record, or the record belongs to another install), or `unknown`
/// (the approval store did not read — never shown granted).
pub(in crate::issue) fn approval_state(
    approvals: Option<&Map<String, Value>>,
    key: &str,
    digest: &str,
    install_id: &str,
) -> &'static str {
    let Some(approvals) = approvals else {
        return "unknown";
    };
    match approvals.get(key) {
        Some(p) if approval_binds(p, digest, install_id) => "approved",
        Some(p)
            if !install_id.is_empty()
                && p.get("revoked").and_then(Value::as_bool) != Some(true)
                && p.get("install_id").and_then(Value::as_str) == Some(install_id) =>
        {
            "changed"
        }
        Some(_) => "unapproved",
        None => "unapproved",
    }
}

/// Is `digest` the approved digest for this install of `project/app`?
/// An unreachable daemon is no approval — fail closed, like `plan
/// propose` refusing. A missing install id is not a match.
pub fn approved(
    project: &str,
    name: &str,
    digest: &str,
    install_id: &str,
    approvals: Option<&Map<String, Value>>,
) -> bool {
    approvals
        .and_then(|a| a.get(&approval_key(project, name)))
        .is_some_and(|p| approval_binds(p, digest, install_id))
}

/// `<app>/<workflow>` → both parts, tag-shaped; `None` for a bare name
/// or a malformed ref (a second `/`, an empty half).
pub fn split_ref(name: &str) -> Option<(&str, &str)> {
    let (app, wf) = name.split_once('/')?;
    if model::valid_tag(app) && model::valid_tag(wf) && !wf.contains('/') {
        Some((app, wf))
    } else {
        None
    }
}

/// The installed `apps/<app>/workflows/<wf>.md` — real file only.
pub fn read_workflow(pm_dir: &Path, project: &str, app: &str, wf: &str) -> Result<String> {
    check_name(wf, "workflow name")?;
    let file = app_dir(pm_dir, project, app)?
        .join("workflows")
        .join(format!("{wf}.md"));
    if file.symlink_metadata().is_ok_and(|m| m.is_symlink()) {
        return Err(Error::rejected(format!(
            "{} is a symlink — the tracker never follows links",
            file.display()
        )));
    }
    std::fs::read_to_string(&file).map_err(|_| {
        Error::rejected(format!(
            "no workflow '{wf}' in app '{app}' ({project}) — `cadence app show {app} \
             --project {project}` lists its workflows"
        ))
    })
}
