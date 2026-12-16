//! App install, update, removal, connection binding, and team grant lifecycle.

use std::collections::{BTreeMap, HashSet};
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};

use serde_json::{json, Map, Value};

use super::approval::{
    approval_key, approved, copy_verified, current_install_id, digest, fetch_approvals,
    mint_install_id, mkdir_verified, split_ref,
};
use super::inspect::{daemon_aliases, known_connections};
use super::{
    app_dir, bundle_files, check_name, dir_of, read_manifest, read_record, record_file, validate,
    write_record, Record, Source, Validated, DIR, TOP_DIRS,
};
use crate::error::{Error, Result};
use crate::issue::{board, model, parse, project, workflow, write, Pm};

/// The git source resolved and pinned: clone into a private temp dir
/// (never executed, never trusted past the SHA we record), answer the
/// clone root and the commit SHA `rev-parse HEAD` reads.
fn clone_git(url: &str, into: &Path) -> Result<String> {
    let out = crate::reaper::output(
        std::process::Command::new("timeout")
            .arg("120")
            .arg("git")
            .args(["clone", "--quiet", "--no-tags", "--depth", "1", "--"])
            .arg(url)
            .arg(into)
            .env("GIT_TERMINAL_PROMPT", "0")
            // `--` keeps a dash-led source a repository name, never a
            // switch; transports are pinned to https/ssh/file (a local
            // dir installs as a path, never through clone) — no `ext::`
            // or other transport ever runs (N3).
            .env("GIT_ALLOW_PROTOCOL", "https:ssh:file"),
    )
    .map_err(|e| Error::rejected(format!("git clone of '{url}' failed to run: {e}")))?;
    if !out.status.success() {
        return Err(Error::rejected(format!(
            "git clone of '{url}' failed ({}): {}",
            out.status,
            String::from_utf8_lossy(&out.stderr).trim()
        )));
    }
    let head = crate::reaper::output(
        std::process::Command::new("git")
            .arg("-C")
            .arg(into)
            .args(["rev-parse", "HEAD"]),
    )
    .map_err(|e| Error::rejected(format!("git rev-parse in the clone failed: {e}")))?;
    let sha = String::from_utf8_lossy(&head.stdout).trim().to_string();
    if !head.status.success()
        || sha.len() != 40
        || !sha
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
    {
        return Err(Error::rejected(format!(
            "git clone of '{url}' gave no commit SHA — the install pins one; \
             the clone may be empty"
        )));
    }
    Ok(sha)
}

/// Resolve `<path|git-url>` to `(dir to scan, source record)`. An
/// existing directory is a path install; anything else is tried as a
/// git URL (a mistyped path fails the clone with a clear error). The
/// returned TempDir, when `Some`, owns the clone — keep it alive until
/// the copy has landed.
pub(crate) fn resolve_source(source: &str) -> Result<(PathBuf, Source, Option<tempfile::TempDir>)> {
    let path = Path::new(source);
    if path.symlink_metadata().is_ok_and(|m| m.is_symlink()) {
        return Err(Error::rejected(format!(
            "app source {source} is a symlink — an app is a real folder"
        )));
    }
    if path.is_dir() {
        let canon = path
            .canonicalize()
            .map_err(|e| Error::rejected(format!("cannot resolve app source {source}: {e}")))?;
        return Ok((
            canon.clone(),
            Source::Path {
                path: canon.display().to_string(),
            },
            None,
        ));
    }
    if path.exists() {
        return Err(Error::rejected(format!(
            "app source {source} is a file — it names a folder or a git url"
        )));
    }
    let tmp = tempfile::Builder::new()
        .permissions(std::fs::Permissions::from_mode(0o700))
        .tempdir()?;
    let clone_dir = tmp.path().join("clone");
    let sha = clone_git(source, &clone_dir)?;
    Ok((
        clone_dir,
        Source::Git {
            url: source.to_string(),
            sha,
            dir: None,
        },
        Some(tmp),
    ))
}

/// `cadence app install <path|git-url> --project <key>`: verify the
/// bundle (every workflow through the same `workflow check`), copy it
/// to `<pm>/<key>/apps/<name>/`, write `apps/<name>.yaml`, and land it
/// UNAPPROVED — one tracker commit, `Actor:` recorded. Nothing in the
/// bundle executes; a git source pins its HEAD SHA into the record.
pub fn install(
    pm: &Pm,
    project_key: &str,
    source: &str,
    state_dir: &Path,
    actor: &str,
) -> Result<Value> {
    model::check_key(project_key)?;
    if !project::list(&pm.dir)?.iter().any(|p| p.key == project_key) {
        return Err(project::unknown_project(project_key, &pm.dir));
    }
    let (src_dir, src, _tmp) = resolve_source(source)?;
    // The tracker is never its own source — `apps/` inside it included.
    let canon_pm = pm.dir.canonicalize().unwrap_or_else(|_| pm.dir.clone());
    if src_dir.starts_with(&canon_pm) {
        return Err(Error::rejected(format!(
            "app source {source} is inside the tracker {} — install a copy \
             from outside it",
            pm.dir.display()
        )));
    }
    let daemon_agents = daemon_aliases(state_dir);
    let (agents, agent_sources) =
        workflow::known_agents(&pm.dir, Some(project_key), &daemon_agents);
    let Validated {
        manifest,
        files,
        secret_warnings,
        notes,
        ..
    } = validate(&src_dir, &agents, &agent_sources)?;
    let name = manifest.app.clone();
    let apps = dir_of(&pm.dir, project_key)?;
    let target = apps.join(&name);
    let record_path = apps.join(format!("{name}.yaml"));
    let _lock = pm.lock()?;
    let _legacy = pm.begin_legacy_write()?;
    for path in [&target, &record_path] {
        match path.symlink_metadata() {
            Ok(m) if m.is_symlink() => {
                return Err(Error::rejected(format!(
                    "{} is a symlink — the tracker never follows links",
                    path.display()
                )));
            }
            Ok(_) => {
                return Err(Error::rejected(format!(
                    "app '{name}' is already installed in {project_key} — `cadence \
                     app update {name} --project {project_key}` replaces it"
                )));
            }
            Err(_) => {}
        }
    }
    // mkdir, never create_dir_all: a leaf planted between the check and
    // here — a symlink included — is EEXIST, not a dir the copy writes
    // into; then what exists is verified a real directory (N5).
    mkdir_verified(&apps)?;
    mkdir_verified(&target)?;
    match target.symlink_metadata() {
        Ok(m) if m.is_dir() && !m.is_symlink() => {}
        _ => {
            let _ = std::fs::remove_dir_all(&target);
            return Err(Error::rejected(format!(
                "{} was moved or replaced during install — refusing",
                target.display()
            )));
        }
    }
    let rollback = |keep_record: bool| {
        let _ = std::fs::remove_dir_all(&target);
        if !keep_record {
            let _ = std::fs::remove_file(&record_path);
        }
    };
    if let Err(e) = copy_verified(&files, &target) {
        rollback(false);
        return Err(e);
    }
    let now = crate::issue::time::iso(crate::issue::time::now_epoch());
    let record = Record {
        schema: 1,
        app: name.clone(),
        install_id: mint_install_id(),
        source: src.clone(),
        bindings: BTreeMap::new(),
        team: BTreeMap::new(),
        installed_at: now,
        installed_by: write::actor_who(actor, None),
        updated_at: None,
        removed: None,
        restore_after: None,
        purge_after: None,
        catalogue: None,
    };
    if let Err(e) = write_record(&record_path, &record) {
        rollback(false);
        return Err(e);
    }
    let label = match &src {
        Source::Path { path } => format!("path {path}"),
        Source::Git { url, sha, .. } => format!("git {url} @ {}", &sha[..12]),
        Source::Builtin { id, .. } => format!("builtin {id}"),
    };
    let foreign = match write::commit(
        pm,
        &[target.clone(), record_path.clone()],
        &format!("{project_key}/{DIR}/{name}: app installed ({label})"),
        &[],
        actor,
    ) {
        Ok(foreign) => foreign,
        Err(e) => {
            rollback(false);
            return Err(e);
        }
    };
    let digest = digest(&pm.dir, project_key, &name)?;
    let mut out = json!({
        "project": project_key,
        "name": name,
        "path": target,
        "title": manifest.title,
        "version": manifest.version,
        "connections": manifest.connections,
        "workflows": files.iter().filter_map(|(rel, _)| rel
            .strip_prefix("workflows/").and_then(|n| n.strip_suffix(".md"))
            .map(str::to_string)).collect::<Vec<_>>(),
        "digest": digest,
        "install_id": record.install_id,
        "approved": false,
        "note": "unapproved — nothing in the app runs until the operator's \
                 `cadence app approve`",
        "source": serde_json::to_value(&src).unwrap_or(Value::Null),
        "committed": true,
        "notes": notes,
    });
    if !secret_warnings.is_empty() {
        out["secret_warnings"] = crate::secret::warnings_json(&secret_warnings);
    }
    write::attach_foreign(&mut out, &foreign);
    Ok(out)
}

/// The diff `app update` prints — `added`/`removed`/`changed` rel-paths
/// plus a unified `patch` (`git diff --no-index`, `<app>` as both roots)
/// capped at 64 KiB.
fn diff_report(name: &str, old_dir: &Path, new_files: &[(String, String)]) -> Result<Value> {
    let old: BTreeMap<String, String> = bundle_files(old_dir)?
        .into_iter()
        .filter_map(|(rel, path)| std::fs::read_to_string(&path).ok().map(|t| (rel, t)))
        .collect();
    let new: BTreeMap<String, String> = new_files.iter().cloned().collect();
    let added: Vec<&String> = new.keys().filter(|k| !old.contains_key(*k)).collect();
    let removed: Vec<&String> = old.keys().filter(|k| !new.contains_key(*k)).collect();
    let changed: Vec<&String> = new
        .iter()
        .filter(|(k, v)| old.get(*k).is_some_and(|o| o != *v))
        .map(|(k, _)| k)
        .collect();
    let tmp = tempfile::Builder::new()
        .permissions(std::fs::Permissions::from_mode(0o700))
        .tempdir()?;
    let (old_root, new_root) = (tmp.path().join("old"), tmp.path().join("new"));
    for (rel, text) in &old {
        let to = old_root.join(rel);
        std::fs::create_dir_all(to.parent().unwrap())?;
        std::fs::write(to, text)?;
    }
    for (rel, text) in &new {
        let to = new_root.join(rel);
        std::fs::create_dir_all(to.parent().unwrap())?;
        std::fs::write(to, text)?;
    }
    let out = crate::reaper::output(
        std::process::Command::new("git")
            .arg("-C")
            .arg(tmp.path())
            .args(["diff", "--no-index", "--", "old", "new"]),
    )?;
    // --no-index exits 1 on differences, 2+ on a real failure.
    if !matches!(out.status.code(), Some(0) | Some(1)) {
        return Err(Error::internal(format!(
            "git diff --no-index failed ({}): {}",
            out.status,
            String::from_utf8_lossy(&out.stderr).trim()
        )));
    }
    let mut patch = String::from_utf8_lossy(&out.stdout).to_string();
    patch = patch.replace("a/old/", &format!("a/{name}/"));
    patch = patch.replace("b/new/", &format!("b/{name}/"));
    const CAP: usize = 64 * 1024;
    if patch.len() > CAP {
        let mut cap = CAP;
        while !patch.is_char_boundary(cap) {
            cap -= 1;
        }
        patch.truncate(cap);
        patch.push_str("\n… patch truncated at 64 KiB");
    }
    Ok(json!({
        "added": added,
        "removed": removed,
        "changed": changed,
        "patch": patch,
    }))
}

/// `cadence app update <app> [path|git-url] --project <key>` — replace
/// the installed bundle from the recorded (or a given) source, after
/// the same verification install runs. Prints the diff; bindings that
/// still name declared slots survive, the rest are dropped (named in
/// the output). Any structural change — a slot, a binding carried over
/// or not, a workflow gate key, a guide/rubric/template byte — changes
/// the digest, which is what re-requires approval: nothing extra to
/// revoke.
pub fn update(
    pm: &Pm,
    project_key: &str,
    name: &str,
    source_arg: Option<&str>,
    state_dir: &Path,
    actor: &str,
) -> Result<Value> {
    model::check_key(project_key)?;
    check_name(name, "app name")?;
    let dir = app_dir(&pm.dir, project_key, name)?;
    let record = read_record(&pm.dir, project_key, name)?;
    let old_digest = digest(&pm.dir, project_key, name)?;
    let old_version = read_manifest(&pm.dir, project_key, name)
        .map(|m| m.version)
        .unwrap_or_default();
    let (src_dir, src, _tmp) = match source_arg {
        Some(arg) => resolve_source(arg)?,
        None => match &record.source {
            Source::Path { path } => resolve_source(path)?,
            Source::Git { url, .. } => resolve_source(url)?,
            Source::Builtin { .. } => {
                return Err(Error::rejected(
                    "a built-in app updates from the catalog's Check update, not a CLI path",
                ))
            }
        },
    };
    if src_dir.starts_with(pm.dir.canonicalize().unwrap_or_else(|_| pm.dir.clone())) {
        return Err(Error::rejected(format!(
            "app source {} is inside the tracker — update from outside it",
            src_dir.display()
        )));
    }
    let daemon_agents = daemon_aliases(state_dir);
    let (agents, agent_sources) =
        workflow::known_agents(&pm.dir, Some(project_key), &daemon_agents);
    let Validated {
        manifest,
        files,
        secret_warnings,
        notes,
        ..
    } = validate(&src_dir, &agents, &agent_sources)?;
    if manifest.app != name {
        return Err(Error::rejected(format!(
            "the bundle names app '{}' — `app update {name}` replaces '{name}' \
             only; install '{}' separately",
            manifest.app, manifest.app
        )));
    }
    let diff = diff_report(name, &dir, &files)?;
    // Slot bindings carry over only where the new manifest still
    // declares the slot; dropped ones are named, not silently kept.
    let mut bindings = record.bindings.clone();
    let dropped: Vec<String> = bindings
        .keys()
        .filter(|k| !manifest.connections.iter().any(|s| s == *k))
        .cloned()
        .collect();
    for slot in &dropped {
        bindings.remove(slot);
    }
    let _lock = pm.lock()?;
    let _legacy = pm.begin_legacy_write()?;
    // Replace: the dir is our own verified layout — remove the files
    // the diff says are gone, then write the new set. A failure mid-way
    // leaves a partially-updated dir that fails digest — unusable until
    // the operator re-runs update or remove, never silently approved.
    for rel in diff["removed"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|v| v.as_str())
    {
        let _ = std::fs::remove_file(dir.join(rel));
    }
    // A top dir the update emptied is removed too — an empty rubrics/
    // is lint-clean but dead weight.
    for top in TOP_DIRS {
        let sub = dir.join(top);
        if sub.is_dir()
            && std::fs::read_dir(&sub)
                .map(|mut e| e.next().is_none())
                .unwrap_or(false)
            && !files
                .iter()
                .any(|(rel, _)| rel.starts_with(&format!("{top}/")))
        {
            let _ = std::fs::remove_dir(&sub);
        }
    }
    copy_verified(&files, &dir)?;
    let mut record = record;
    record.source = src;
    record.bindings = bindings;
    // A legacy record has no id. Mint once here so later updates keep
    // it; an approval that predates install ids still does not match.
    if record.install_id.is_empty() {
        record.install_id = mint_install_id();
    }
    record.updated_at = Some(crate::issue::time::iso(crate::issue::time::now_epoch()));
    let record_path = record_file(&pm.dir, project_key, name)?;
    write_record(&record_path, &record)?;
    let label = match &record.source {
        Source::Path { path } => format!("path {path}"),
        Source::Git { url, sha, .. } => format!("git {url} @ {}", &sha[..12]),
        Source::Builtin { id, .. } => format!("builtin {id}"),
    };
    let foreign = write::commit(
        pm,
        &[dir.clone(), record_path],
        &format!("{project_key}/{DIR}/{name}: app updated ({label})"),
        &[],
        actor,
    )?;
    let digest = digest(&pm.dir, project_key, name)?;
    let approvals = fetch_approvals(state_dir);
    let approved = approved(
        project_key,
        name,
        &digest,
        &record.install_id,
        approvals.as_ref(),
    );
    let mut out = json!({
        "project": project_key,
        "name": name,
        "version": {"from": old_version, "to": manifest.version},
        "diff": diff,
        "dropped_bindings": dropped,
        "digest": digest,
        "approved": approved,
        "gate_changed": old_digest != digest,
        "committed": true,
        "notes": notes,
    });
    if old_digest != digest {
        out["unapproved"] = json!(
            "structural change — `cadence app approve {name} --project {project_key}` \
             before anything in the app runs"
        );
    }
    if !secret_warnings.is_empty() {
        out["secret_warnings"] = crate::secret::warnings_json(&secret_warnings);
    }
    write::attach_foreign(&mut out, &foreign);
    Ok(out)
}

/// Epic ids of plans a `plan propose --workflow <name>/…` created that
/// are still open — `state` not `rejected` and the epic not
/// done/dropped. The tracker provenance (`plan.workflow`) is the record;
/// the daemon's `plan_proposed` events are the fallback for epics whose
/// frontmatter lost the field to an older binary's rewrite.
fn open_plan_epics(pm_dir: &Path, project_key: &str, name: &str, state_dir: &Path) -> Vec<String> {
    let mut open: Vec<String> = Vec::new();
    let is_open = |front: &model::Front| -> bool {
        let Some(plan) = &front.plan else {
            return false;
        };
        plan.state != "rejected" && !matches!(front.status.as_str(), "done" | "dropped")
    };
    // `<app>/<wf>` only — a stored workflow that happens to share the
    // app's name (`plan.workflow = "studio"`, no slash) is not its plan.
    let from_app = |wf: &str| split_ref(wf).is_some_and(|(app, _)| app == name);
    if let Ok(issues) = board::load_all(pm_dir, Some(project_key)) {
        for issue in &issues {
            if let Some(wf) = issue
                .front
                .plan
                .as_ref()
                .and_then(|p| p.workflow.as_deref())
            {
                if from_app(wf) && is_open(&issue.front) {
                    open.push(issue.front.id.clone());
                }
            }
        }
    }
    // Fallback provenance: `plan_proposed` payloads carry `app`.
    let db = state_dir.join("cadence.sqlite3");
    if db.exists() {
        if let Ok(conn) = crate::store::open_read_only(&db) {
            if let Ok(mut stmt) =
                conn.prepare("SELECT payload FROM events WHERE alias=? AND kind=? ORDER BY seq")
            {
                if let Ok(rows) = stmt.query_map(
                    rusqlite::params![crate::store::Store::DAEMON_STREAM, "plan_proposed"],
                    |r| r.get::<_, String>(0),
                ) {
                    for raw in rows.flatten() {
                        let Ok(payload) = serde_json::from_str::<Value>(&raw) else {
                            continue;
                        };
                        if payload["app"].as_str() != Some(name)
                            || payload["project"].as_str() != Some(project_key)
                        {
                            continue;
                        }
                        let Some(epic) = payload["epic"].as_str() else {
                            continue;
                        };
                        if model::check_id(epic).is_err() || open.iter().any(|id| id == epic) {
                            continue;
                        }
                        // Only an epic that still exists and is still
                        // open blocks removal.
                        if let Ok((front, _)) = parse::parse_issue(
                            &std::fs::read_to_string(
                                pm_dir.join(project_key).join(epic).join("issue.md"),
                            )
                            .unwrap_or_default(),
                        ) {
                            if is_open(&front) {
                                open.push(epic.to_string());
                            }
                        }
                    }
                }
            }
        }
    }
    open.sort();
    open.dedup();
    open
}

/// The agents holding a grant this app's approval derived, read from
/// the daemon's store read-only (CAD-577). Empty when there is no
/// store yet — no daemon, no derived grant. A store that exists but
/// cannot be read refuses: "no holders" would let removal delete the
/// folder and leave the grant behind.
fn derived_grant_holders(project_key: &str, name: &str, state_dir: &Path) -> Result<Vec<String>> {
    let db = state_dir.join("cadence.sqlite3");
    if !db.exists() {
        return Ok(Vec::new());
    }
    let refuse = |why: String| {
        Error::rejected(format!(
            "app '{name}' cannot be removed — its derived grants could not be read \
             ({why}). Fix the store, or revoke first (`cadence app revoke {name} \
             --project {project_key}`)"
        ))
    };
    let conn = crate::store::open_read_only(&db).map_err(|e| refuse(e.to_string()))?;
    let mut stmt = conn
        .prepare("SELECT DISTINCT agent FROM app_grants WHERE app=? ORDER BY agent")
        .map_err(|e| refuse(e.to_string()))?;
    let key = approval_key(project_key, name);
    let rows = stmt
        .query_map(rusqlite::params![key], |r| r.get::<_, String>(0))
        .map_err(|e| refuse(e.to_string()))?;
    let mut holders = Vec::new();
    for row in rows {
        holders.push(row.map_err(|e| refuse(e.to_string()))?);
    }
    Ok(holders)
}

/// Withdraw the approval and its derived grants before the folder goes
/// (CAD-577). The caller holds the tracker write lock across this read,
/// the side write, and the folder delete — tracker lock, then sqlite,
/// the same order as approve. A missing store means there is nothing to
/// revoke. The withdrawal is by `install_id` and happens even when the
/// approval derived no grant rows — an empty holder list used to leave
/// the approval in place. If the store exists but cannot be read,
/// removal refuses.
fn revoke_derived_on_remove(
    project_key: &str,
    name: &str,
    install_id: &str,
    state_dir: &Path,
    actor: &str,
) -> Result<()> {
    let db = state_dir.join("cadence.sqlite3");
    if !db.exists() {
        return Ok(());
    }
    // Fail closed: a store that exists but cannot be read is not "no
    // holders". The read runs even when it returns an empty list.
    let holders = derived_grant_holders(project_key, name, state_dir)?;
    let refuse = |why: &str| {
        let what = if holders.is_empty() {
            "its approval".to_string()
        } else {
            format!("the grants its approval derived ({})", holders.join(", "))
        };
        Error::rejected(format!(
            "app '{name}' still holds {what} — revoke them first \
             (`cadence app revoke {name} --project {project_key}`): {why}"
        ))
    };
    let store = crate::store::Store::open_side(&db).map_err(|e| refuse(&e.to_string()))?;
    let by = if actor.is_empty() { "cli" } else { actor };
    let payload = json!({
        "project": project_key,
        "name": name,
        "install_id": install_id,
        "digest": Value::Null,
        "revoked": true,
        "by": by,
        "at": crate::issue::time::iso(crate::issue::time::now_epoch()),
        "reason": "removed",
    });
    store
        .app_revoke_with_record(payload, &approval_key(project_key, name), by)
        .map_err(|e| refuse(&e.to_string()))?;
    Ok(())
}

/// `cadence app remove <app> --project <key>` — delete the content
/// folder and its install record in one tracker commit. Refuses while a
/// plan proposed from the app is still open — an open plan's tickets
/// keep their provenance readable. Revokes the approval's derived
/// grants first (CAD-577): deleting the folder is a tracker write the
/// daemon does not see, so the grants are withdrawn here, on a side
/// connection that does not run restart recovery. The tracker write
/// lock is taken before that read and held through the folder delete,
/// so an approve already inside the lock cannot commit a grant afterwards.
pub fn remove(
    pm: &Pm,
    project_key: &str,
    name: &str,
    state_dir: &Path,
    actor: &str,
) -> Result<Value> {
    model::check_key(project_key)?;
    let dir = app_dir(&pm.dir, project_key, name)?;
    let record_path = record_file(&pm.dir, project_key, name)?;
    let open = open_plan_epics(&pm.dir, project_key, name, state_dir);
    if !open.is_empty() {
        return Err(Error::rejected(format!(
            "app '{name}' has open plans ({}) — decide or finish them first \
             (`cadence plan ls --project {project_key}`)",
            open.join(", ")
        )));
    }
    // Before the holder read, and held through the revoke and the
    // folder delete. Approve takes this lock and then writes sqlite;
    // reading holders first lets that approve commit into the gap.
    let _lock = pm.lock()?;
    let _legacy = pm.begin_legacy_write()?;
    let install_id = current_install_id(&pm.dir, project_key, name);
    revoke_derived_on_remove(project_key, name, &install_id, state_dir, actor)?;
    std::fs::remove_dir_all(&dir)?;
    if record_path.exists() {
        std::fs::remove_file(&record_path)?;
    }
    let foreign = write::commit(
        pm,
        &[dir, record_path],
        &format!("{project_key}/{DIR}/{name}: app removed"),
        &[],
        actor,
    )?;
    let mut out = json!({
        "project": project_key,
        "name": name,
        "removed": true,
        "committed": true,
    });
    write::attach_foreign(&mut out, &foreign);
    Ok(out)
}

/// `cadence app set <app> <slot>=<connection> […] --project <key>` —
/// record slot bindings in the install record; `<slot>=` unbinds
/// explicitly (neither bound nor defaulted — `doctor` reports it). A
/// slot the manifest does not declare refuses; a connection name the
/// daemon does not register lands with a warning (it may not exist yet
/// — `doctor` reports it as unknown). Because bindings are in the gate
/// digest, every `set` re-gates the app.
pub fn set(
    pm: &Pm,
    project_key: &str,
    name: &str,
    bindings: &[String],
    state_dir: &Path,
    actor: &str,
) -> Result<Value> {
    if bindings.is_empty() {
        return Err(Error::rejected(
            "app set needs <slot>=<connection> — `cadence app show` lists the slots",
        ));
    }
    model::check_key(project_key)?;
    let _ = app_dir(&pm.dir, project_key, name)?;
    let manifest = read_manifest(&pm.dir, project_key, name)?;
    let mut record = read_record(&pm.dir, project_key, name)?;
    let known = known_connections(state_dir);
    let mut warnings = Vec::new();
    for binding in bindings {
        let Some((slot, conn)) = binding.split_once('=') else {
            return Err(Error::rejected(format!(
                "app set takes <slot>=<connection> — got '{binding}'"
            )));
        };
        check_name(slot, "connection slot")?;
        if !manifest.connections.iter().any(|s| s == slot) {
            return Err(Error::rejected(format!(
                "app '{name}' declares no slot '{slot}' — `needs.connections` has: {}",
                if manifest.connections.is_empty() {
                    "none".to_string()
                } else {
                    manifest.connections.join(", ")
                }
            )));
        }
        if conn.is_empty() {
            record.bindings.insert(slot.to_string(), None);
            continue;
        }
        crate::proto::identifier(conn, "connection name")?;
        if let Some(known) = &known {
            if !known.contains(conn) {
                warnings.push(format!(
                    "connection '{conn}' is not registered — the daemon knows: {}; \
                     `cadence doctor` reports slots bound to connections that do \
                     not exist",
                    known.iter().cloned().collect::<Vec<_>>().join(", ")
                ));
            }
        }
        record
            .bindings
            .insert(slot.to_string(), Some(conn.to_string()));
    }
    let _lock = pm.lock()?;
    let _legacy = pm.begin_legacy_write()?;
    let record_path = record_file(&pm.dir, project_key, name)?;
    write_record(&record_path, &record)?;
    let foreign = write::commit(
        pm,
        &[record_path],
        &format!("{project_key}/{DIR}/{name}: connection bindings set"),
        &[],
        actor,
    )?;
    let digest = digest(&pm.dir, project_key, name)?;
    let approvals = fetch_approvals(state_dir);
    let effective: Map<String, Value> = manifest
        .connections
        .iter()
        .map(|slot| {
            (
                slot.clone(),
                record.binding(slot).map_or(Value::Null, |c| json!(c)),
            )
        })
        .collect();
    let mut out = json!({
        "project": project_key,
        "name": name,
        "bindings": effective,
        "digest": digest,
        "approved": approved(
            project_key,
            name,
            &digest,
            &record.install_id,
            approvals.as_ref(),
        ),
        "committed": true,
        "warnings": warnings,
    });
    write::attach_foreign(&mut out, &foreign);
    Ok(out)
}

/// `cadence app set-team <app> --role <input>=<agent> … --project <key>`
/// (CAD-577) — record the app's default team: one agent alias per
/// workflow input role. The team lives with the install record and is
/// NOT part of the gate digest, so setting it never re-requires
/// approval. Each role must be an input some workflow's step names as
/// its agent (the team inputs the drawer fills); each agent must be a
/// registered alias. An empty `--role <input>=` clears that role.
/// Operator-only at the daemon (the board relays it through
/// `operator_connection`); this function itself is the write.
pub fn set_team(
    pm: &Pm,
    project_key: &str,
    name: &str,
    roles: &[String],
    state_dir: &Path,
    actor: &str,
) -> Result<Value> {
    if roles.is_empty() {
        return Err(Error::rejected(
            "app set-team needs <input>=<agent> — `cadence app show` lists the roles",
        ));
    }
    model::check_key(project_key)?;
    let _ = app_dir(&pm.dir, project_key, name)?;
    let mut record = read_record(&pm.dir, project_key, name)?;
    let roles_declared = team_roles(&pm.dir, project_key, name)?;
    let known = daemon_aliases(state_dir);
    let known: Option<HashSet<String>> = if known.is_empty() {
        None
    } else {
        Some(known.into_iter().collect())
    };
    for role in roles {
        let Some((input, agent)) = role.split_once('=') else {
            return Err(Error::rejected(format!(
                "app set-team takes <input>=<agent> — got '{role}'"
            )));
        };
        if !roles_declared.iter().any(|r| r == input) {
            return Err(Error::rejected(format!(
                "app '{name}' has no team role '{input}' — its workflows name: {}",
                if roles_declared.is_empty() {
                    "none".to_string()
                } else {
                    roles_declared.join(", ")
                }
            )));
        }
        if agent.is_empty() {
            record.team.remove(input);
            continue;
        }
        crate::proto::identifier(agent, "agent alias")?;
        if let Some(known) = &known {
            if !known.contains(agent) {
                return Err(Error::rejected(format!(
                    "agent '{agent}' is not registered — `cadence agent list` lists them"
                )));
            }
        }
        record.team.insert(input.to_string(), agent.to_string());
    }
    let _lock = pm.lock()?;
    let _legacy = pm.begin_legacy_write()?;
    let record_path = record_file(&pm.dir, project_key, name)?;
    write_record(&record_path, &record)?;
    let foreign = write::commit(
        pm,
        &[record_path],
        &format!("{project_key}/{DIR}/{name}: default team set"),
        &[],
        actor,
    )?;
    let mut out = json!({
        "project": project_key,
        "name": name,
        "team": record.team,
        "committed": true,
    });
    write::attach_foreign(&mut out, &foreign);
    Ok(out)
}

/// The team roles an app's workflows declare: every input some step
/// names as its `agent:` (the same set the board's drawer fills by
/// role). Sorted, deterministic. Public so the daemon's "Add worker"
/// can check the role it is asked to fill (CAD-577).
pub fn team_roles(pm_dir: &Path, project_key: &str, name: &str) -> Result<Vec<String>> {
    let dir = app_dir(pm_dir, project_key, name)?;
    let mut roles: Vec<String> = Vec::new();
    for (rel, path) in bundle_files(&dir)? {
        let Some(_wf) = rel
            .strip_prefix("workflows/")
            .and_then(|n| n.strip_suffix(".md"))
        else {
            continue;
        };
        let text = std::fs::read_to_string(&path).unwrap_or_default();
        let Ok(tpl) = workflow::parse_template(&text) else {
            continue;
        };
        let declared: HashSet<&String> = tpl.inputs.keys().collect();
        let (_, body) = parse::split_front(&text).unwrap_or(("", ""));
        for meta in workflow::ticket_meta(body).unwrap_or_default() {
            for (key, value) in meta {
                if key != "agent" {
                    continue;
                }
                // The role is the input name whether the step names it
                // literally or as `{{role}}`.
                let role = value
                    .trim()
                    .strip_prefix("{{")
                    .and_then(|v| v.strip_suffix("}}"))
                    .map(str::trim)
                    .unwrap_or(value.trim());
                if declared.contains(&role.to_string()) && !roles.contains(&role.to_string()) {
                    roles.push(role.to_string());
                }
            }
        }
    }
    roles.sort();
    Ok(roles)
}

/// One derived grant the app's approval records: `agent` may call
/// `platform`/`account` at `scopes` (CAD-577). The scope is the slot
/// name — the local adapter's `publish` tool declares exactly that
/// scope — so a grant can never exceed what a step declared.
#[derive(Clone, Debug, PartialEq)]
pub struct DerivedGrant {
    pub agent: String,
    pub platform: String,
    pub account: String,
    pub scopes: Vec<String>,
}

/// The grants an app's approval derives (CAD-577): for every workflow
/// step that declares `uses: <slot>` and an `agent: {{role}}`, the
/// agent the app's default team assigns to that role gets the slot's
/// scope on the slot's bound connection. The operator sets the team
/// (an operator-only write), so an agent can never widen its own grant
/// by naming itself at propose. A slot with no effective binding, or a
/// role with no team entry, derives nothing — a grant never names a
/// connection the operator did not choose.
pub fn derive_grants(pm_dir: &Path, project_key: &str, name: &str) -> Result<Vec<DerivedGrant>> {
    let dir = app_dir(pm_dir, project_key, name)?;
    let record = read_record(pm_dir, project_key, name)?;
    let manifest = read_manifest(pm_dir, project_key, name)?;
    let mut out: Vec<DerivedGrant> = Vec::new();
    for (rel, path) in bundle_files(&dir)? {
        if rel
            .strip_prefix("workflows/")
            .and_then(|n| n.strip_suffix(".md"))
            .is_none()
        {
            continue;
        }
        let text = std::fs::read_to_string(&path).unwrap_or_default();
        let Ok((_, body)) = parse::split_front(&text) else {
            continue;
        };
        let Ok(metas) = workflow::ticket_meta(body) else {
            continue;
        };
        for meta in metas {
            let mut role: Option<String> = None;
            let mut slots: Vec<String> = Vec::new();
            for (key, value) in meta {
                match key.as_str() {
                    "agent" => {
                        // The role placeholder `{{role}}` names an input;
                        // a literal alias is the app's own fixed choice.
                        let inner = value
                            .trim()
                            .strip_prefix("{{")
                            .and_then(|v| v.strip_suffix("}}"))
                            .map(str::trim)
                            .map(str::to_string);
                        role = inner.or(Some(value));
                    }
                    "uses" => {
                        for tok in value
                            .trim_start_matches('[')
                            .trim_end_matches(']')
                            .split(',')
                            .map(str::trim)
                            .filter(|t| !t.is_empty())
                        {
                            slots.push(tok.to_string());
                        }
                    }
                    _ => {}
                }
            }
            let Some(role) = role else { continue };
            // The agent the team assigns to this role — the operator's
            // choice, never a proposer input. A literal alias the
            // template hard-codes is used as-is (the app author's own
            // reviewed choice).
            let agent = if workflow::parse_template(&text)
                .ok()
                .is_some_and(|t| t.inputs.contains_key(&role))
            {
                match record.team.get(&role) {
                    Some(a) => a.clone(),
                    None => continue,
                }
            } else {
                role.clone()
            };
            for slot in &slots {
                if !manifest.connections.iter().any(|s| s == slot) {
                    continue;
                }
                let Some(conn) = record.binding(slot) else {
                    continue;
                };
                // CAD-577 derives grants for the built-in `local`
                // connection (account `local`). The generic
                // connection→account mapping lands with CAD-585; until
                // then a slot bound to any other connection derives no
                // grant rather than guessing an account.
                if conn != crate::platform::local::PLATFORM {
                    continue;
                }
                match out
                    .iter_mut()
                    .find(|g| g.agent == agent && g.platform == conn)
                {
                    Some(g) => {
                        if !g.scopes.contains(slot) {
                            g.scopes.push(slot.clone());
                        }
                    }
                    None => out.push(DerivedGrant {
                        agent: agent.clone(),
                        platform: conn.to_string(),
                        account: crate::platform::BUILTIN_LOCAL_ACCOUNT.to_string(),
                        scopes: vec![slot.clone()],
                    }),
                }
            }
        }
    }
    out.sort_by(|a, b| (&a.agent, &a.platform).cmp(&(&b.agent, &b.platform)));
    for g in &mut out {
        g.scopes.sort();
        g.scopes.dedup();
    }
    Ok(out)
}
