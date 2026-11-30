//! Project metadata, frontmatter and acceptance helpers.

use super::*;

/// Resolve the tracker project roots without following a forged key or link.
#[doc(hidden)]
pub fn checked_project_dirs(pm: &Pm) -> Result<Vec<(project::Project, PathBuf)>> {
    let projects = project::list_checked(&pm.dir)?;
    let mut keys = std::collections::HashSet::with_capacity(projects.len());
    let mut dirs = Vec::with_capacity(projects.len());
    for project in projects {
        if !model::valid_key(&project.key) || !keys.insert(project.key.clone()) {
            return Err(Error::rejected(
                "tracker has an invalid or duplicate project key",
            ));
        }
        let dir = pm.dir.join(&project.key);
        let meta = std::fs::symlink_metadata(&dir)?;
        if !meta.is_dir() || meta.file_type().is_symlink() {
            return Err(Error::rejected(
                "tracker project directory is not a real directory",
            ));
        }
        dirs.push((project, dir));
    }
    Ok(dirs)
}

/// Locate an issue folder by id. The id's prefix must match the
/// project's prefix — ids cannot smuggle across projects. Symlinks are
/// never followed: a linked folder or issue.md does not exist as far
/// as the writer is concerned. An id found under two projects names no
/// single project, so it is refused rather than taken from the first.
#[doc(hidden)]
pub fn issue_dir(pm: &Pm, id: &str) -> Result<(project::Project, PathBuf)> {
    model::check_id(id)?;
    let mut found: Vec<(project::Project, PathBuf)> = Vec::new();
    for (project, root) in checked_project_dirs(pm)? {
        let dir = root.join(id);
        let meta = match std::fs::symlink_metadata(&dir) {
            Ok(meta) => meta,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => continue,
            Err(error) => return Err(error.into()),
        };
        if !meta.is_dir() || meta.file_type().is_symlink() {
            continue;
        }
        let file = match std::fs::symlink_metadata(dir.join("issue.md")) {
            Ok(meta) => meta,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => continue,
            Err(error) => return Err(error.into()),
        };
        if file.is_file() && !file.file_type().is_symlink() {
            found.push((project, dir));
        }
    }
    match found.len() {
        0 => Err(Error::rejected(format!(
            "Unknown issue '{id}' — `cadence issue ls` lists what exists"
        ))),
        1 => Ok(found.remove(0)),
        _ => Err(Error::rejected(format!(
            "Issue '{id}' exists in {} projects ({}) — refusing to pick one; \
             remove the duplicate folder",
            found.len(),
            found
                .iter()
                .map(|(project, _)| project.key.as_str())
                .collect::<Vec<_>>()
                .join(", ")
        ))),
    }
}

pub fn load_front(dir: &Path) -> Result<(Front, String)> {
    let text = std::fs::read_to_string(dir.join("issue.md"))?;
    parse::parse_issue(&text)
}

/// Lint parity for the component field on every write path (`new`,
/// `set`, HTTP PATCH): the value must be one the issue's project
/// declares — a project with no component list accepts any.
pub(super) fn check_component(project: &project::Project, component: &str) -> Result<()> {
    if !project.components.is_empty() && !project.components.iter().any(|c| c == component) {
        return Err(Error::rejected(format!(
            "Unknown component '{component}' — {} declares: {}",
            project.key,
            project.components.join(", ")
        )));
    }
    Ok(())
}

/// The same rule for tags: well-formed, sorted, de-duplicated, capped —
/// and, when the project declares a `tags:` list, drawn from it.
pub(crate) fn check_tags(project: &project::Project, tags: &[String]) -> Result<Vec<String>> {
    let tags = model::normalize_tags(tags)?;
    if !project.tags.is_empty() {
        if let Some(unknown) = tags
            .iter()
            .find(|t| !project.tags.contains(t) && !model::system_tag(t))
        {
            return Err(Error::rejected(format!(
                "Unknown tag '{unknown}' — {} declares: {}",
                project.key,
                project.tags.join(", ")
            )));
        }
    }
    Ok(tags)
}

/// `a,b` → `[a, b]`; blanks between commas are dropped, so `tags=`
/// clears.
pub(crate) fn split_tags(value: &str) -> Vec<String> {
    value
        .split(',')
        .map(str::trim)
        .filter(|t| !t.is_empty())
        .map(str::to_string)
        .collect()
}

#[cfg(all(debug_assertions, feature = "test-seam"))]
#[doc(hidden)]
pub fn save_front(dir: &Path, front: &Front, body: &str) -> Result<()> {
    atomic_write(&dir.join("issue.md"), &parse::render(front, body)?)
}
#[cfg(not(all(debug_assertions, feature = "test-seam")))]
pub(crate) fn save_front(dir: &Path, front: &Front, body: &str) -> Result<()> {
    atomic_write(&dir.join("issue.md"), &parse::render(front, body)?)
}

/// issue acceptance <ID> --from <file> — replace the issue's unique
/// level-two Acceptance section, or append one when it is absent.
/// Validation happens before the PM lock and the body is saved atomically
/// under that lock, so malformed input and duplicate sections leave the
/// tracker unchanged.
#[track_caller]
pub fn set_acceptance(pm: &Pm, id: &str, source: &Path, actor: &str) -> Result<Value> {
    let input = std::fs::read_to_string(source).map_err(|e| {
        Error::rejected(format!(
            "Cannot read acceptance input {}: {e}",
            source.display()
        ))
    })?;
    let items = parse::parse_acceptance_input(&input)?;
    let (_project, dir) = issue_dir(pm, id)?;
    require_project_active(&_project)?;
    let file = dir.join("issue.md");
    let lock = pm.lock_for_paths(std::slice::from_ref(&file))?;
    let (front, body) = load_front(&dir)?;
    let body = parse::replace_acceptance(&body, &items)?;
    let prev = file_preimage(&file);
    save_front(&dir, &front, &body)?;
    let foreign = match commit_scoped(
        pm,
        &lock,
        std::slice::from_ref(&file),
        &format!("{id}: acceptance replaced"),
        &[id],
        actor,
    ) {
        Ok(f) => f,
        Err(e) => {
            restore_preimage(&file, prev);
            return Err(e);
        }
    };
    let mut out = json!({
        "id": id,
        "acceptance": items
            .iter()
            .map(parse::AcceptanceItem::to_json)
            .collect::<Vec<_>>(),
        "committed": true,
    });
    attach_foreign(&mut out, &foreign);
    Ok(out)
}

/// `<key>/` inside the PM dir, refusing a symlinked project directory: a
/// tracker edit must never land outside it.
pub(super) fn project_dir(pm: &Pm, key: &str) -> Result<PathBuf> {
    let dir = pm.dir.join(key);
    if dir.symlink_metadata().is_ok_and(|m| m.is_symlink()) {
        return Err(Error::rejected(format!(
            "{key}/ is a symlink — refusing to write outside the PM dir"
        )));
    }
    Ok(dir)
}

/// Serialize `project` to `path` — the one place a project record is
/// written, so `project add` and a policy write produce the same file.
pub(super) fn write_project_yaml(path: &Path, project: &project::Project) -> Result<()> {
    let yaml = serde_yaml::to_string(project)
        .map_err(|e| Error::internal(format!("project.yaml: {e}")))?;
    std::fs::write(path, yaml)?;
    Ok(())
}

/// CAD-2942: update project display metadata (`name`, `goal`, `preset`,
/// `client`, `target_date`, `financials_enabled`) in `project.yaml`.
#[derive(Default)]
pub struct ProjectPatch {
    pub name: Option<String>,
    pub goal: Option<String>,
    pub preset: Option<String>,
    pub client: Option<String>,
    pub target_date: Option<String>,
    pub financials_enabled: Option<bool>,
}

#[track_caller]
pub fn patch_project(pm: &Pm, key: &str, patch: &ProjectPatch, actor: &str) -> Result<Value> {
    let dir = project_dir(pm, key)?;
    let yaml_path = dir.join("project.yaml");
    let lock = pm.lock_for_paths(std::slice::from_ref(&yaml_path))?;
    let mut proj = project::get(&pm.dir, key)?
        .ok_or_else(|| Error::rejected(format!("unknown project '{key}'")))?;
    if proj.archived {
        return Err(Error::rejected(format!("project '{key}' is archived")));
    }
    let mut changed = Vec::new();
    if let Some(v) = &patch.name {
        let t = v.trim();
        proj.name = (!t.is_empty()).then(|| t.to_string());
        changed.push("name");
    }
    if let Some(v) = &patch.goal {
        let t = v.trim();
        proj.goal = (!t.is_empty()).then(|| t.to_string());
        changed.push("goal");
    }
    if let Some(v) = &patch.preset {
        let t = v.trim();
        if !t.is_empty() {
            model::check_preset(t)?;
        }
        proj.preset = (!t.is_empty()).then(|| t.to_string());
        changed.push("preset");
    }
    if let Some(v) = &patch.client {
        let t = v.trim();
        proj.client = (!t.is_empty()).then(|| t.to_string());
        changed.push("client");
    }
    if let Some(v) = &patch.target_date {
        let t = v.trim();
        if !t.is_empty() {
            model::check_iso_date(t)?;
        }
        proj.target_date = (!t.is_empty()).then(|| t.to_string());
        changed.push("target_date");
    }
    if let Some(v) = patch.financials_enabled {
        proj.financials_enabled = Some(v);
        changed.push("financials_enabled");
    }
    if changed.is_empty() {
        return Err(Error::rejected("nothing to update on project"));
    }
    let prev = file_preimage(&yaml_path);
    write_project_yaml(&yaml_path, &proj)?;
    let foreign = match commit_scoped(
        pm,
        &lock,
        std::slice::from_ref(&yaml_path),
        &format!("project {key}: update {}", changed.join(", ")),
        &[],
        actor,
    ) {
        Ok(f) => f,
        Err(e) => {
            restore_preimage(&yaml_path, prev);
            return Err(e);
        }
    };
    let mut out = json!({
        "project": {
            "key": proj.key,
            "name": proj.name,
            "prefix": proj.prefix,
            "goal": proj.goal,
            "preset": proj.preset,
            "client": proj.client,
            "target_date": proj.target_date,
            "financials_enabled": proj.financials_enabled,
            "components": proj.components,
            "tags": proj.tags,
            "default_owner": proj.default_owner,
            "repos": proj.repos.iter().map(|r| json!({"path": r.path, "remote": r.remote})).collect::<Vec<_>>(),
        },
        "committed": true,
    });
    attach_foreign(&mut out, &foreign);
    Ok(out)
}

/// `project add` — create `<pm>/<key>/project.yaml`.
#[allow(clippy::too_many_arguments)]
pub fn project_add(
    pm: &Pm,
    key: &str,
    prefix: &str,
    repos: &[String],
    components: &[String],
    tags: &[String],
    owner: Option<&str>,
) -> Result<Value> {
    // `agents` is reserved for the agent files (CAD-358).
    crate::issue::project_new::check_key(key)?;
    let tags = model::normalize_tags(tags)?;
    let prefix = prefix.to_ascii_uppercase();
    cadence_core::issue::check_prefix(&prefix)?;
    let lock = pm.lock_for_paths(std::slice::from_ref(&pm.dir.join(key)))?;
    let projects = project::list(&pm.dir)?;
    if projects.iter().any(|p| p.key == key) {
        return Err(Error::rejected(format!(
            "Project '{key}' already exists — update a registered remote with \
             `cadence issue project set-remote {key} --from <old> --to <new>`"
        )));
    }
    if let Some(other) = projects.iter().find(|p| p.prefix == prefix) {
        return Err(Error::rejected(format!(
            "Prefix {prefix} is project '{}''s — pass another --prefix",
            other.key
        )));
    }
    let mut repo_entries: Vec<project::Repo> = Vec::new();
    for repo in repos {
        let path = project::expand_home(repo);
        let canonical = path.canonicalize().unwrap_or(path.clone());
        // One row per repo: a second `--repo` naming the same checkout
        // would make `repos[].base` and the cwd match ambiguous inside
        // this project (CAD-2001). Another *project* registering it is
        // fine — a repo may be shared.
        if let Some(prior) = repo_entries.iter().find(|entry| {
            let prior = project::expand_home(entry.path.as_deref().unwrap_or_default());
            prior.canonicalize().unwrap_or(prior) == canonical
        }) {
            return Err(Error::rejected(format!(
                "Repo {repo} is listed twice (also as {}) — one repos[] row per repo",
                prior.path.as_deref().unwrap_or_default()
            )));
        }
        // Store the path as given (~/ keeps it portable); remote is
        // discovered from the repo's own config.
        let remote = crate::reaper::output(
            std::process::Command::new("git")
                .arg("-C")
                .arg(&canonical)
                .args(["config", "--get", "remote.origin.url"]),
        )
        .ok()
        .filter(|o| o.status.success())
        .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string())
        .filter(|r| !r.is_empty())
        .map(|r| project::normalize_remote(&r));
        repo_entries.push(project::Repo {
            path: Some(repo.clone()),
            remote,
            base: None,
        });
    }
    let project = project::Project {
        key: key.to_string(),
        prefix,
        repos: repo_entries,
        components: components.to_vec(),
        tags,
        default_owner: owner.map(str::to_string),
        build: None,
        memory: None,
        intake: None,
        // AOS-274: identity is minted once, and every project records an
        // explicit policy. Only workspace-visible is written until the
        // isolation gate passes.
        id: Some(project::new_id()),
        policy: Some(project::ProjectPolicy::workspace_visible()),
        archived: false,
        archived_at: None,
        archived_by: None,
        archive_revision: 0,
        archive_changed_at: None,
        archive_changed_by: None,
        name: None,
        goal: None,
        preset: None,
        client: None,
        target_date: None,
        financials_enabled: None,
    };
    let dir = project_dir(pm, key)?;
    std::fs::create_dir_all(&dir)?;
    let yaml_path = dir.join("project.yaml");
    let prev = file_preimage(&yaml_path);
    write_project_yaml(&yaml_path, &project)?;
    let foreign = match commit_scoped(
        pm,
        &lock,
        std::slice::from_ref(&yaml_path),
        &format!("project {key} added"),
        &[],
        "",
    ) {
        Ok(f) => f,
        Err(e) => {
            restore_preimage(&yaml_path, prev);
            return Err(e);
        }
    };
    let mut out = json!({"project": key, "prefix": project.prefix,
              "path": dir, "committed": true});
    attach_foreign(&mut out, &foreign);
    Ok(out)
}

/// The one refusal sentence for private, shared by every writer so the CLI,
/// the daemon and the board cannot describe the gate differently.
pub const PRIVATE_UNAVAILABLE: &str =
    "private projects are not available on this install: local agents can \
     read every project's files on disk, so only workspace-visible can be recorded";

/// May this build record `private` (AOS-274 / SEC-006)?
///
/// Stays `false` until (a) every board, daemon and hosted-CLI read path has a
/// test proving a non-granted caller is served nothing (CAD-2187), and (b)
/// local agents cannot read the tracker except through policy-gated daemon
/// reads (CAD-2216, the open design decision). The board's live stream
/// already filters by `project_policy::readable` (CAD-2215).
///
/// It is one function on purpose: `set_project_policy`, `project new` and
/// the board's Settings page read the same answer, so flipping it is one
/// place and the UI cannot offer a write the tracker will refuse.
pub fn private_available() -> bool {
    false
}

/// Read a project's recorded access policy without locking or mutating
/// `project.yaml` (CAD-2650).
pub fn read_project_policy(pm: &Pm, key: &str) -> Result<Value> {
    let key = crate::issue::model::check_key(key)?;
    let dir = project_dir(pm, &key)?;
    let yaml_path = dir.join("project.yaml");
    if !crate::issue::board::is_real_file(&yaml_path) {
        return Err(Error::rejected(format!(
            "no project '{key}' — register it with `cadence issue project add`"
        )));
    }
    let project = project::load(&yaml_path)?;
    match project.policy {
        None => Ok(json!({
            "state": "not_stored",
            "project": key,
            "visibility": null,
            "grants": [],
            "version": null,
        })),
        Some(policy) => Ok(json!({
            "state": "ok",
            "project": key,
            "visibility": policy.visibility.as_str(),
            "grants": policy.members,
            "version": policy.version,
        })),
    }
}

/// Replace a project's recorded access policy (AOS-274).
///
/// Takes the tracker lock, re-reads the project, keeps its identity, bumps
/// the policy version and commits `project.yaml` only. `Private` is refused
/// until [`private_available`] answers yes — `workspace-visible` is the only
/// visibility this build may record.
pub fn set_project_policy(
    pm: &Pm,
    key: &str,
    visibility: project::Visibility,
    members: &[String],
    actor: &str,
) -> Result<Value> {
    // Validate before any join. A remote key is caller input; `../…` or a
    // slash must never become a path outside the tracker.
    let key = crate::issue::model::check_key(key)?;
    if visibility == project::Visibility::Private && !private_available() {
        return Err(Error::invalid("private_unavailable", PRIVATE_UNAVAILABLE));
    }
    let dir = project_dir(pm, &key)?;
    let lock = pm.lock_for_paths(std::slice::from_ref(&dir))?;
    let yaml_path = dir.join("project.yaml");
    if !crate::issue::board::is_real_file(&yaml_path) {
        return Err(Error::rejected(format!(
            "no project '{key}' — register it with `cadence issue project add`"
        )));
    }
    let mut project = project::load(&yaml_path)?;
    require_project_active(&project)?;
    let grants = members
        .iter()
        .map(|member| project::Grant::parse(member))
        .collect::<Result<Vec<_>>>()?;
    let mut policy = project.policy.clone().unwrap_or_default();
    policy.version = policy.version.saturating_add(1);
    policy.visibility = visibility;
    policy.members = grants;
    project.policy = Some(policy.clone());
    if project.id.is_none() {
        project.id = Some(project::new_id());
    }
    let prev = file_preimage(&yaml_path);
    write_project_yaml(&yaml_path, &project)?;
    let foreign = match commit_scoped(
        pm,
        &lock,
        std::slice::from_ref(&yaml_path),
        &format!("project {key} policy version {}", policy.version),
        &[],
        actor,
    ) {
        Ok(f) => f,
        Err(e) => {
            // A refused commit leaves the record exactly as it was — the
            // rule every other write in this module follows, and the one
            // this verb was missing.
            restore_preimage(&yaml_path, prev);
            return Err(e);
        }
    };
    let mut out = json!({
        "project": key,
        "policy": serde_json::to_value(&policy)
            .map_err(|e| Error::internal(format!("policy: {e}")))?,
        "committed": true,
    });
    attach_foreign(&mut out, &foreign);
    Ok(out)
}

/// `host/owner/repo` after [`project::normalize_remote`]. A git URL is
/// fine; extra path segments, empty parts and `.` / `..` are not.
fn parse_remote(raw: &str) -> Result<String> {
    let norm = project::normalize_remote(raw);
    let parts: Vec<&str> = norm.split('/').collect();
    let ok = parts.len() == 3
        && parts
            .iter()
            .all(|p| !p.is_empty() && *p != "." && *p != ".." && !p.contains(char::is_whitespace));
    if !ok {
        return Err(Error::rejected(format!(
            "malformed repository remote '{raw}' — expected host/owner/repo (a git URL is fine)"
        )));
    }
    Ok(norm)
}

fn remotes_equal(a: &str, b: &str) -> bool {
    a.eq_ignore_ascii_case(b)
}

/// CAD-1870: update one registered `repos[].remote` after a transfer or
/// rename. `--from` must uniquely match the current recorded remote;
/// `--to` must not already be on another row of *this* project (another
/// project recording the same repo is a shared repo, CAD-2001). A no-op
/// (`--from` equals `--to` equals the record) writes nothing.
pub fn set_project_remote(pm: &Pm, key: &str, from: &str, to: &str, actor: &str) -> Result<Value> {
    let key = crate::issue::model::check_key(key)?;
    let from_norm = parse_remote(from)?;
    let to_norm = parse_remote(to)?;
    let dir = project_dir(pm, &key)?;
    let lock = pm.lock_for_paths(std::slice::from_ref(&dir))?;
    let yaml_path = dir.join("project.yaml");
    if !crate::issue::board::is_real_file(&yaml_path) {
        return Err(Error::rejected(format!(
            "no project '{key}' — register it with `cadence issue project add`"
        )));
    }
    let mut project = project::load(&yaml_path)?;
    require_project_active(&project)?;
    let matches: Vec<usize> = project
        .repos
        .iter()
        .enumerate()
        .filter_map(|(i, r)| {
            let remote = r.remote.as_deref()?;
            remotes_equal(&project::normalize_remote(remote), &from_norm).then_some(i)
        })
        .collect();
    let idx = match matches.as_slice() {
        [] => {
            return Err(Error::rejected(format!(
                "project '{key}' has no registered remote {from_norm} — \
                 pass --from matching one recorded repos[].remote"
            )));
        }
        [idx] => *idx,
        _ => {
            return Err(Error::rejected(format!(
                "project '{key}' has more than one repository recorded as {from_norm} — \
                 refusing an ambiguous update"
            )));
        }
    };
    if remotes_equal(&from_norm, &to_norm) {
        return Ok(json!({
            "project": key,
            "from": from_norm,
            "to": to_norm,
            "changed": false,
            "committed": false,
        }));
    }
    // CAD-2001: several projects may register the same repo, so another
    // project recording `to` is not a conflict — a shared repo must be
    // able to follow a transfer. What still refuses is *this* project
    // recording it twice: two rows for one repo make `repos[].base` and
    // the cwd match ambiguous inside the project.
    if project.repos.iter().enumerate().any(|(i, r)| {
        i != idx
            && r.remote
                .as_deref()
                .is_some_and(|remote| remotes_equal(&project::normalize_remote(remote), &to_norm))
    }) {
        return Err(Error::rejected(format!(
            "project '{key}' already records {to_norm} on another repos[] row — \
             one row per repo per project"
        )));
    }
    project.repos[idx].remote = Some(to_norm.clone());
    let prev = file_preimage(&yaml_path);
    write_project_yaml(&yaml_path, &project)?;
    let foreign = match commit_scoped(
        pm,
        &lock,
        std::slice::from_ref(&yaml_path),
        &format!("project {key} remote {from_norm} -> {to_norm}"),
        &[],
        actor,
    ) {
        Ok(f) => f,
        Err(e) => {
            restore_preimage(&yaml_path, prev);
            return Err(e);
        }
    };
    let mut out = json!({
        "project": key,
        "from": from_norm,
        "to": to_norm,
        "changed": true,
        "committed": true,
    });
    attach_foreign(&mut out, &foreign);
    Ok(out)
}

/// CAD-2830: refuse mutations targeting an archived project with a stable
/// coded error (`project_archived`, mapped to HTTP 409 on the board).
pub fn require_project_active(project: &project::Project) -> Result<()> {
    if project.archived {
        return Err(Error::invalid(
            "project_archived",
            format!(
                "Project '{}' is archived — restore it before making changes.",
                project.key
            ),
        ));
    }
    Ok(())
}

fn lifecycle_payload(project: &project::Project, blockers: &[String]) -> Value {
    json!({
        "archive_capability": "cad2255.project-archive.v1",
        "project": project.key,
        "archived": project.archived,
        "revision": project.archive_revision,
        "archived_at": project.archived_at,
        "archived_by": project.archived_by,
        "changed_at": project.archive_changed_at,
        "changed_by": project.archive_changed_by,
        "blockers": blockers,
    })
}

/// CAD-2830: active or queued daemon jobs bound to issues in `key`, failing closed
/// if project issues cannot be loaded or the daemon job ledger cannot be queried.
pub fn project_blockers(pm: &Pm, state_dir: &Path, key: &str) -> Result<Vec<String>> {
    let key = crate::issue::model::check_key(key)?;
    let issues = crate::issue::board::load_all(&pm.dir, Some(&key))?;
    let project_ids: std::collections::HashSet<&str> =
        issues.iter().map(|i| i.front.id.as_str()).collect();
    if project_ids.is_empty() {
        return Ok(Vec::new());
    }
    let reply = crate::client::rpc_deadline(
        state_dir,
        "job_list",
        json!({"all": true}),
        std::time::Duration::from_secs(2),
    )
    .map_err(|e| {
        Error::invalid(
            "blocked",
            format!("Cannot verify active daemon jobs before archiving '{key}': {e}"),
        )
    })?;
    let Some(jobs) = reply["jobs"].as_array() else {
        return Err(Error::invalid(
            "blocked",
            format!("Malformed daemon job_list reply while checking blockers for '{key}'."),
        ));
    };
    Ok(jobs
        .iter()
        .filter_map(|job| {
            let issue_id = job.get("issue").and_then(Value::as_str)?;
            if !project_ids.contains(issue_id) {
                return None;
            }
            let state = job.get("state").and_then(Value::as_str).unwrap_or_default();
            if matches!(state, "done" | "failed" | "cancelled" | "completed") {
                return None;
            }
            let job_id = job.get("id").and_then(Value::as_str).unwrap_or("job");
            Some(format!("{issue_id}: {job_id} ({state})"))
        })
        .collect())
}

/// CAD-2830: read one project's archive lifecycle state with fail-closed blocker
/// verification against the live daemon when the project is active.
pub fn project_lifecycle_checked(pm: &Pm, state_dir: &Path, key: &str) -> Result<Value> {
    let key = crate::issue::model::check_key(key)?;
    let dir = project_dir(pm, &key)?;
    let yaml_path = dir.join("project.yaml");
    if !crate::issue::board::is_real_file(&yaml_path) {
        return Err(Error::rejected(format!(
            "no project '{key}' — register it with `cadence issue project add`"
        )));
    }
    let project = project::load(&yaml_path)?;
    let blockers = if project.archived {
        Vec::new()
    } else {
        project_blockers(pm, state_dir, &key)?
    };
    Ok(lifecycle_payload(&project, &blockers))
}

fn transition_project_archive(
    pm: &Pm,
    key: &str,
    archive: bool,
    confirmation: &str,
    expected_revision: Option<u64>,
    blockers: &[String],
    actor: &str,
) -> Result<Value> {
    let key = crate::issue::model::check_key(key)?;
    let dir = project_dir(pm, &key)?;
    let lock = pm.lock_for_paths(std::slice::from_ref(&dir))?;
    let yaml_path = dir.join("project.yaml");
    if !crate::issue::board::is_real_file(&yaml_path) {
        return Err(Error::rejected(format!(
            "no project '{key}' — register it with `cadence issue project add`"
        )));
    }
    let mut project = project::load(&yaml_path)?;
    if confirmation != key {
        return Err(Error::invalid(
            "confirmation_mismatch",
            "Type the exact project key to confirm.",
        ));
    }
    if let Some(expected) = expected_revision {
        if expected != project.archive_revision {
            return Err(Error::invalid(
                "revision_conflict",
                "The project state changed; reload before trying again.",
            ));
        }
    }
    if archive {
        if project.archived {
            return Err(Error::invalid(
                "already_archived",
                "The project state changed; reload before trying again.",
            ));
        }
        if !blockers.is_empty() {
            return Err(Error::invalid(
                "blocked",
                "Work is active, queued, or unverified; nothing was archived.",
            ));
        }
    } else if !project.archived {
        return Err(Error::invalid(
            "not_archived",
            "The project state changed; reload before trying again.",
        ));
    }
    let now = time::iso(time::now_epoch());
    let who = if actor.trim().is_empty() {
        "operator"
    } else {
        actor.trim()
    };
    project.archived = archive;
    project.archive_revision = project.archive_revision.saturating_add(1);
    if archive {
        project.archived_at = Some(now.clone());
        project.archived_by = Some(who.to_string());
    }
    project.archive_changed_at = Some(now);
    project.archive_changed_by = Some(who.to_string());
    let prev = file_preimage(&yaml_path);
    write_project_yaml(&yaml_path, &project)?;
    let verb = if archive { "archived" } else { "restored" };
    let foreign = match commit_scoped(
        pm,
        &lock,
        std::slice::from_ref(&yaml_path),
        &format!(
            "project {key} {verb} (revision {})",
            project.archive_revision
        ),
        &[],
        actor,
    ) {
        Ok(f) => f,
        Err(e) => {
            restore_preimage(&yaml_path, prev);
            return Err(e);
        }
    };
    let mut out = lifecycle_payload(&project, &[]);
    out["committed"] = json!(true);
    attach_foreign(&mut out, &foreign);
    Ok(out)
}

/// CAD-2830: archive a project behind exact-key confirmation and CAS revision.
pub fn archive_project(
    pm: &Pm,
    key: &str,
    confirmation: &str,
    expected_revision: Option<u64>,
    blockers: &[String],
    actor: &str,
) -> Result<Value> {
    transition_project_archive(
        pm,
        key,
        true,
        confirmation,
        expected_revision,
        blockers,
        actor,
    )
}

/// CAD-2830: restore an archived project without restarting prior jobs.
pub fn restore_project(
    pm: &Pm,
    key: &str,
    confirmation: &str,
    expected_revision: Option<u64>,
    actor: &str,
) -> Result<Value> {
    transition_project_archive(pm, key, false, confirmation, expected_revision, &[], actor)
}
