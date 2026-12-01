//! `cadence project new`: create a project, optionally register a repo and
//! seed its `PROJECT.md` — goal, staffing, default stages and empty
//! milestones — in one tracker commit.
//!
//! The write runs in the daemon (`project_new` RPC), which decides who
//! the caller is; this module is the tracker side and trusts the actor
//! it is handed.
//!
//! `project.yaml` is `deny_unknown_fields`. A new project therefore now
//! records `id` and `policy` (AOS-274): an older Cadence refuses to parse
//! such a project rather than silently ignoring a policy that hides its
//! content. That refusal is the intended fail-closed behavior, not a
//! regression. New projects are created workspace-visible only; the
//! explicit visibility choice (and any private policy) is set by the
//! visibility verb once the isolation gate passes.
//!
//! The seeded gate keys equal
//! the defaults, so no `approve-work` step is needed.
//!
//! Idempotent: a second run with the same key and mode changes nothing.
//! Repo-less projects cannot seed repository-local goal or staffing values.
//! Refusals happen before anything is written.
//!
//! A checkout may be registered by several projects (CAD-2001): each one
//! records its own `repos` row and gets its own `<pm>/<key>/PROJECT.md`,
//! and a run never writes inside another project's key directory.

use std::path::{Path, PathBuf};

use serde_json::{json, Value};

use crate::error::{Error, Result};
use crate::issue::{model, project, work, write, Pm};
use cadence_core::issue::{check_new_key, check_prefix, derive_prefix};

/// Staffing seeded when the caller names none: one session each.
pub const DEFAULT_AGENTS: &[(&str, u32)] = &[("pm", 1), ("dev", 1), ("qa", 1)];

/// Most concurrent sessions one agent may be staffed with.
pub const MAX_SESSIONS: u32 = 16;

/// What `project new` was asked for.
#[derive(Clone, Debug, Default)]
pub struct Request {
    pub key: String,
    /// Absolute path inside the repo's checkout (the CLI resolves it), if registered.
    pub repo: Option<PathBuf>,
    /// Issue id prefix; derived from the key when absent.
    pub prefix: Option<String>,
    /// The goal paragraph seeded into PROJECT.md.
    pub goal: Option<String>,
    /// `slug=n` staffing; [`DEFAULT_AGENTS`] when empty.
    pub agents: Vec<String>,
    /// The issue the project is created for — its `Issue:` trailer.
    pub issue: Option<String>,
    /// Visibility recorded in the project's first `project.yaml` (CAD-1950).
    /// Absent is workspace-visible, the same default the type carries.
    pub visibility: project::Visibility,
    /// Grants recorded with a private policy; refused with any other
    /// visibility, because a stored grant list that never applies is a
    /// policy the caller cannot see the effect of.
    pub grants: Vec<String>,
    /// CAD-2942: optional display name, domain preset, client, target date, and financials flag.
    pub name: Option<String>,
    pub preset: Option<String>,
    pub client: Option<String>,
    pub target_date: Option<String>,
    pub financials_enabled: Option<bool>,
}

/// A project key `project new` accepts: well formed and not reserved.
pub fn check_key(key: &str) -> Result<()> {
    Ok(check_new_key(key)?)
}

/// `pm=1,dev=4` or repeated `slug=n` → an ordered, de-duplicated map.
fn parse_agents(specs: &[String]) -> Result<Vec<(String, u32)>> {
    if specs.is_empty() {
        return Ok(DEFAULT_AGENTS
            .iter()
            .map(|(s, n)| (s.to_string(), *n))
            .collect());
    }
    let mut out: Vec<(String, u32)> = Vec::new();
    for spec in specs.iter().flat_map(|s| s.split(',')) {
        let spec = spec.trim();
        let parsed = spec
            .split_once('=')
            .and_then(|(slug, n)| Some((slug.trim(), n.trim().parse::<u32>().ok()?)));
        let Some((slug, n)) = parsed else {
            return Err(Error::rejected(format!(
                "Invalid --agent '{spec}' — <agent>=<sessions>, e.g. dev=2"
            )));
        };
        if !model::valid_tag(slug) || slug == "operator" {
            return Err(Error::rejected(format!(
                "Invalid agent '{slug}' — 1-32 lowercase letters, digits or hyphens"
            )));
        }
        if n == 0 || n > MAX_SESSIONS {
            return Err(Error::rejected(format!(
                "Agent '{slug}' staffed with {n} sessions — 1-{MAX_SESSIONS}"
            )));
        }
        if out.iter().any(|(s, _)| s == slug) {
            return Err(Error::rejected(format!("Agent '{slug}' is staffed twice")));
        }
        out.push((slug.to_string(), n));
    }
    Ok(out)
}

/// The seeded `PROJECT.md`: the staffing map and the work keys in the
/// frontmatter (the work keys spelled from the defaults, so its gate
/// digest is the default one), the goal in the body.
pub fn seed(key: &str, goal: Option<&str>, agents: &[(String, u32)]) -> String {
    let agents = agents
        .iter()
        .map(|(s, n)| format!("{s}: {n}"))
        .collect::<Vec<_>>()
        .join(", ");
    let stages = work::DEFAULT_STAGES
        .iter()
        .map(|(id, _)| *id)
        .collect::<Vec<_>>()
        .join(", ");
    let goal = goal
        .map(str::trim)
        .filter(|g| !g.is_empty())
        .unwrap_or("TODO — one paragraph: what this project is for and how we know it worked.");
    format!(
        "---\n\
         project: {key}\n\
         agents: {{{agents}}}      # max concurrent sessions per agent\n\
         stages: [{stages}]\n\
         stage_limit_days: {limit}\n\
         operator_stages: [{ops}]\n\
         milestones: []\n\
         ---\n\
         # {key}\n\
         \n\
         ## Goal\n\
         \n\
         {goal}\n\
         \n\
         ## Non-goals\n\
         \n\
         ## Context\n\
         \n\
         Architecture, ADRs and runbooks — links. Repos are registered in project.yaml.\n",
        limit = work::DEFAULT_STAGE_LIMIT_DAYS,
        ops = work::DEFAULT_OPERATOR_STAGES.join(", "),
    )
}

/// Does `repo` (a project.yaml entry) name the checkout at `root` or
/// the same origin remote.
fn same_repo(repo: &project::Repo, root: &Path, remote: Option<&str>) -> bool {
    let by_path = repo.path.as_deref().is_some_and(|p| {
        let path = project::expand_home(p);
        path.canonicalize().unwrap_or(path) == root
    });
    let by_remote = match (repo.remote.as_deref(), remote) {
        (Some(a), Some(b)) => project::normalize_remote(a) == b,
        _ => false,
    };
    by_path || by_remote
}

/// Register the repo and seed PROJECT.md in one tracker commit, as
/// `actor` (the daemon's verdict on the caller). `guarded` names the
/// caller's own directories that are never a project's repo — the
/// daemon passes its state dir; the tracker is always guarded. Returns
/// what was done; `changed: false` when the project was already this
/// repo's.
pub fn run(pm: &Pm, req: &Request, actor: &str, guarded: &[(&str, &Path)]) -> Result<Value> {
    let key = req.key.as_str();
    check_key(key)?;
    let prefix = match &req.prefix {
        Some(p) => {
            let p = p.to_ascii_uppercase();
            check_prefix(&p)?;
            Some(p)
        }
        None => None,
    };
    if req.repo.is_none() && !req.agents.is_empty() {
        return Err(Error::rejected(
            "--agent requires --repo; it seeds repository-local PROJECT.md",
        ));
    }
    let preset = match req
        .preset
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        Some(p) => {
            model::check_preset(p)?;
            Some(p.to_string())
        }
        None => None,
    };
    let target_date = match req
        .target_date
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        Some(d) => {
            model::check_iso_date(d)?;
            Some(d.to_string())
        }
        None => None,
    };
    let display_name = req
        .name
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string);
    let client = req
        .client
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string);
    let financials_enabled = req.financials_enabled.or_else(|| {
        preset.as_deref().map(|p| {
            matches!(
                p,
                "construction" | "client_delivery" | "marketing" | "design"
            )
        })
    });
    // CAD-1950: the visibility choice is part of creating the project, so it
    // is validated here — before the lock and before anything is written.
    if req.visibility == project::Visibility::Private && !write::private_available() {
        return Err(Error::invalid(
            "private_unavailable",
            write::PRIVATE_UNAVAILABLE,
        ));
    }
    if !req.grants.is_empty() && req.visibility != project::Visibility::Private {
        return Err(Error::rejected(
            "--grant needs --visibility private; a grant stored on a \
             workspace-visible project would never apply",
        ));
    }
    let grants = req
        .grants
        .iter()
        .map(|raw| project::Grant::parse(raw))
        .collect::<Result<Vec<_>>>()?;
    let agents = if req.repo.is_some() {
        parse_agents(&req.agents)?
    } else {
        Vec::new()
    };
    if let Some(goal) = &req.goal {
        crate::secret::guard_with(
            &format!("project {key}: goal"),
            goal,
            &crate::secret::Allowlist::default(),
        )?;
    }
    let identity = if let Some(repo) = &req.repo {
        if !repo.is_absolute() {
            return Err(Error::rejected(format!(
                "Repo path '{}' must be absolute",
                repo.display()
            )));
        }
        let not_git = || {
            Error::rejected(format!(
                "{} is not a git repo with a checkout — `git init` it first",
                repo.display()
            ))
        };
        let canonical = repo.canonicalize().map_err(|_| not_git())?;
        // cadence's own directories are never a project's repo. The tracker:
        // cwd resolution would read it as that project and its lanes would
        // be worktrees of the tracker. The daemon's state dir: its database,
        // sockets and agent homes. Compared canonically, so a symlink cannot
        // hide either, and checked on the path before git is asked.
        let mut own: Vec<(&str, PathBuf)> = vec![("the tracker", pm.dir.clone())];
        own.extend(guarded.iter().map(|(n, p)| (*n, p.to_path_buf())));
        let own: Vec<(&str, PathBuf)> = own
            .into_iter()
            .map(|(n, p)| (n, p.canonicalize().unwrap_or(p)))
            .collect();
        let refuse_own = |name: &str, dir: &Path| {
            Err(Error::rejected(format!(
                "{} is {name} ({}), inside it or contains it — a project's repo \
             must be its own checkout; nothing written",
                repo.display(),
                dir.display()
            )))
        };
        if let Some((name, dir)) = own.iter().find(|(_, d)| canonical.starts_with(d)) {
            return refuse_own(name, dir);
        }
        let (root, remote) = project::repo_identity(&canonical).ok_or_else(not_git)?;
        if let Some((name, dir)) = own
            .iter()
            .find(|(_, d)| root.starts_with(d) || d.starts_with(&root))
        {
            return refuse_own(name, dir);
        }
        Some((root, remote))
    } else {
        None
    };

    let _lock = pm.lock()?;
    let projects = project::list(&pm.dir)?;
    // CAD-2001: a repo may be registered by several projects. A project
    // registering a checkout another project already records is a shared
    // repo, not a conflict — this call still writes only `<pm>/<key>/`,
    // so no other project's project.yaml or PROJECT.md is touched.
    let existing = projects.iter().find(|p| p.key == key);
    if let Some(p) = existing {
        let same_mode = match &identity {
            Some((root, remote)) => p
                .repos
                .iter()
                .any(|r| same_repo(r, root, remote.as_deref())),
            None => p.repos.is_empty(),
        };
        if !same_mode {
            let known: Vec<&str> = p.repos.iter().filter_map(|r| r.path.as_deref()).collect();
            return Err(Error::rejected(format!(
                "Project '{key}' exists with a different repo mode ({}) — nothing written",
                if known.is_empty() {
                    "no repo".to_string()
                } else {
                    known.join(", ")
                }
            )));
        }
        if prefix.as_deref().is_some_and(|want| want != p.prefix) {
            return Err(Error::rejected(format!(
                "Project '{key}' exists with prefix {} — nothing written",
                p.prefix
            )));
        }
        // CAD-1950: `project new` stays idempotent for the same request. A
        // second run that would change access is a policy edit, and there is
        // one verb for that (`issue project policy`) with its own version
        // bump — so it is refused here rather than quietly rewritten.
        let recorded_matches = match &p.policy {
            // A grant list the caller did not name is not a request to change
            // it: `project new` is idempotent, and a project that already
            // carries grants (stored while visible, or recorded private) must
            // still be a no-op for a plain re-run. Only a named list is
            // compared, and naming one is already refused unless the request
            // is private.
            Some(recorded) => {
                recorded.visibility == req.visibility
                    && (grants.is_empty() || recorded.members == grants)
            }
            // No recorded policy keeps everyone's access (REQ-007), which is
            // what a workspace-visible request asks for and nothing else is.
            None => req.visibility == project::Visibility::WorkspaceVisible,
        };
        if !recorded_matches {
            return Err(Error::rejected(format!(
                "Project '{key}' already exists with a different access policy — \
                 change it with `cadence issue project policy {key}`; nothing written"
            )));
        }
    }
    let prefix = match (existing, prefix) {
        (Some(p), _) => p.prefix.clone(),
        (None, Some(p)) => p,
        (None, None) => derive_prefix(key)?,
    };
    if let Some(other) = projects.iter().find(|p| p.key != key && p.prefix == prefix) {
        return Err(Error::rejected(format!(
            "Prefix {prefix} is project '{}''s — pass another --prefix",
            other.key
        )));
    }
    if let Some(id) = &req.issue {
        write::issue_dir(pm, id)?;
    }

    let dir = pm.dir.join(key);
    if dir.symlink_metadata().is_ok_and(|m| m.is_symlink()) {
        return Err(Error::rejected(format!(
            "{key}/ is a symlink — refusing to write outside the PM dir"
        )));
    }
    let manifest = work::config_file(&pm.dir, key);
    // A PROJECT.md already there is the project's own — never replaced.
    let write_manifest = if identity.is_some() {
        match manifest.symlink_metadata() {
            Ok(m) if m.is_file() => false,
            Ok(_) => {
                return Err(Error::rejected(format!(
                    "{} is not a regular file — nothing written",
                    manifest.display()
                )));
            }
            Err(_) => true,
        }
    } else {
        false
    };
    let write_yaml = existing.is_none();
    if !write_yaml && !write_manifest {
        if let Some((root, _)) = &identity {
            return Ok(json!({
                "project": key, "prefix": prefix, "path": dir,
                "repo": root, "changed": false, "committed": false,
            }));
        }
        return Ok(json!({
            "project": key, "prefix": prefix, "path": dir, "repo": null,
            "manifest": null, "agents": {}, "seeded": false,
            "changed": false, "committed": false,
        }));
    }

    // Everything checked — write, then commit; a failed commit removes
    // what this call created, so a refusal leaves nothing behind.
    let created_dir = !dir.exists();
    let mut created: Vec<PathBuf> = Vec::new();
    let result = (|| -> Result<Vec<String>> {
        std::fs::create_dir_all(&dir)?;
        if write_yaml {
            let yaml = serde_yaml::to_string(&project::Project {
                key: key.to_string(),
                prefix: prefix.clone(),
                repos: identity
                    .as_ref()
                    .map(|(root, remote)| {
                        vec![project::Repo {
                            path: Some(root.to_string_lossy().to_string()),
                            remote: remote.clone(),
                            base: None,
                        }]
                    })
                    .unwrap_or_default(),
                components: vec![],
                tags: vec![],
                default_owner: None,
                build: None,
                memory: None,
                intake: None,
                // AOS-274 / CAD-1950: identity is minted once, and every
                // project records an explicit policy. The visibility is the
                // caller's choice at creation; the gate above already refused
                // private when this build cannot record it.
                id: Some(project::new_id()),
                policy: Some(project::ProjectPolicy {
                    version: 1,
                    visibility: req.visibility,
                    members: grants.clone(),
                }),
                archived: false,
                archived_at: None,
                archived_by: None,
                archive_revision: 0,
                archive_changed_at: None,
                archive_changed_by: None,
                name: display_name.clone(),
                goal: req
                    .goal
                    .as_deref()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(str::to_string),
                preset: preset.clone(),
                client: client.clone(),
                target_date: target_date.clone(),
                financials_enabled,
            })
            .map_err(|e| Error::internal(format!("project.yaml: {e}")))?;
            let file = dir.join("project.yaml");
            create_new(&file, &yaml)?;
            created.push(file);
        }
        if write_manifest {
            create_new(&manifest, &seed(key, req.goal.as_deref(), &agents))?;
            created.push(manifest.clone());
        }
        let what = if write_yaml {
            "registered"
        } else {
            "PROJECT.md seeded"
        };
        let ids: Vec<&str> = req.issue.iter().map(String::as_str).collect();
        write::commit(pm, &created, &format!("project {key} {what}"), &ids, actor)
    })();
    let foreign = match result {
        Err(e) => {
            // The commit unstaged its own paths already; remove the
            // files too — a failed call leaves neither index entries
            // nor files.
            for file in created.iter().rev() {
                let _ = std::fs::remove_file(file);
            }
            if created_dir {
                let _ = std::fs::remove_dir(&dir);
            }
            // `e` carries git's stderr (a refusing hook's output included).
            return Err(Error::rejected(format!(
                "project {key}: the tracker commit failed, nothing kept — {e}"
            )));
        }
        Ok(foreign) => foreign,
    };
    let mut out = json!({
        "project": key, "prefix": prefix, "path": dir,
        "repo": identity.as_ref().map(|(root, _)| root),
        "remote": identity.as_ref().and_then(|(_, remote)| remote.as_ref()),
        "manifest": identity.as_ref().map(|_| manifest),
        "agents": agents.iter().map(|(s, n)| (s.clone(), json!(n))).collect::<serde_json::Map<_, _>>(),
        "seeded": write_manifest, "changed": true, "committed": true, "actor": actor,
    });
    if !foreign.is_empty() {
        out["foreign_files"] = json!(foreign);
    }
    Ok(out)
}

fn create_new(path: &Path, text: &str) -> Result<()> {
    use std::io::Write;
    let mut file = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(path)?;
    file.write_all(text.as_bytes())?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn git(dir: &Path, args: &[&str]) {
        let out = std::process::Command::new("git")
            .arg("-C")
            .arg(dir)
            .args(["-c", "user.name=t", "-c", "user.email=t@t"])
            .args(args)
            .output()
            .unwrap();
        assert!(out.status.success(), "git {args:?}: {out:?}");
    }

    fn repo(dir: &Path, name: &str) -> PathBuf {
        let repo = dir.join(name);
        std::fs::create_dir_all(&repo).unwrap();
        git(&repo, &["init", "-q", "-b", "main"]);
        repo.canonicalize().unwrap()
    }

    fn pm(dir: &Path) -> Pm {
        Pm::init(&dir.join("pm")).unwrap()
    }

    fn commits(pm: &Pm) -> String {
        let out = std::process::Command::new("git")
            .arg("-C")
            .arg(&pm.dir)
            .args(["log", "--format=%H"])
            .output()
            .unwrap();
        String::from_utf8_lossy(&out.stdout).to_string()
    }

    fn req(key: &str, repo: &Path) -> Request {
        Request {
            key: key.into(),
            repo: Some(repo.to_path_buf()),
            ..Request::default()
        }
    }

    #[test]
    fn seed_parses_to_default_gates_and_empty_milestones() {
        let text = seed("demo", Some("Ship it."), &parse_agents(&[]).unwrap());
        let cfg = work::parse_config(&text).unwrap();
        assert!(work::gates_default(&cfg), "{text}");
        assert_eq!(cfg, work::WorkConfig::default());
        let (yaml, body) = crate::issue::parse::split_front(&text).unwrap();
        let front: serde_yaml::Value = serde_yaml::from_str(yaml).unwrap();
        assert_eq!(front["agents"]["dev"], 1);
        assert_eq!(front["milestones"].as_sequence().map(Vec::len), Some(0));
        assert!(body.contains("## Goal\n\nShip it."), "{body}");
    }

    #[test]
    fn agents_are_checked() {
        let got = parse_agents(&["pm=1,dev=4".into(), "qa=1".into()]).unwrap();
        assert_eq!(got, [("pm".into(), 1), ("dev".into(), 4), ("qa".into(), 1)]);
        for bad in [
            "dev",
            "dev=0",
            "dev=17",
            "Dev=1",
            "dev=1,dev=2",
            "operator=1",
        ] {
            assert!(parse_agents(&[bad.into()]).is_err(), "{bad}");
        }
    }

    #[test]
    fn prefix_is_derived_or_refused() {
        assert_eq!(derive_prefix("reminders").unwrap(), "REM");
        assert_eq!(derive_prefix("a-b").unwrap(), "AB");
        assert!(derive_prefix("3d").is_err());
    }

    #[test]
    fn registers_once_and_refuses_with_nothing_written() {
        let tmp = tempfile::TempDir::new().unwrap();
        let pm = pm(tmp.path());
        let a = repo(tmp.path(), "a");
        let b = repo(tmp.path(), "b");
        let plain = tmp.path().join("plain");
        std::fs::create_dir_all(&plain).unwrap();
        let tracker_link = tmp.path().join("tracker-link");
        std::os::unix::fs::symlink(&pm.dir, &tracker_link).unwrap();
        let out = run(&pm, &req("demo", &a), "operator", &[]).unwrap();
        assert_eq!(out["changed"], true, "{out}");
        assert_eq!(out["prefix"], "DEM");
        let yaml = project::load(&pm.dir.join("demo/project.yaml")).unwrap();
        assert_eq!(yaml.repos[0].path.as_deref(), a.to_str());
        let after = commits(&pm);

        // Same key and repo (even through a subdirectory): no change.
        std::fs::create_dir_all(a.join("sub")).unwrap();
        for path in [a.clone(), a.join("sub")] {
            let out = run(&pm, &req("demo", &path), "operator", &[]).unwrap();
            assert_eq!(out["changed"], false, "{out}");
        }
        assert_eq!(commits(&pm), after);

        let refusals = [
            (req("demo", &b), "different repo"),
            (req("agents", &b), "reserved"),
            (req("Bad_Key", &b), "Invalid project key"),
            (req("fresh", &plain), "not a git repo"),
            (req("fresh", &tmp.path().join("missing")), "not a git repo"),
            (req("fresh", Path::new("rel")), "must be absolute"),
            (req("fresh", &pm.dir), "is the tracker"),
            (req("fresh", &pm.dir.join("demo")), "is the tracker"),
            (req("fresh", &tracker_link), "is the tracker"),
            (
                Request {
                    prefix: Some("DEM".into()),
                    ..req("fresh", &b)
                },
                "Prefix DEM",
            ),
            (
                Request {
                    prefix: Some("XYZ".into()),
                    ..req("demo", &a)
                },
                "prefix DEM",
            ),
            (
                Request {
                    issue: Some("DEM-9".into()),
                    ..req("fresh", &b)
                },
                "Unknown issue",
            ),
        ];
        for (r, want) in refusals {
            let err = run(&pm, &r, "operator", &[]).unwrap_err().to_string();
            assert!(err.contains(want), "{want}: {err}");
        }
        assert_eq!(commits(&pm), after, "a refusal commits nothing");
        for key in ["agents", "fresh"] {
            assert!(!pm.dir.join(key).exists(), "{key}");
        }

        // CAD-2001: a repo may be registered by several projects. The
        // second registration writes only its own key dir, so `demo`'s
        // record and PROJECT.md are left exactly as they were.
        let demo_yaml = std::fs::read(pm.dir.join("demo/project.yaml")).unwrap();
        let demo_manifest = std::fs::read(work::config_file(&pm.dir, "demo")).unwrap();
        let shared = run(&pm, &req("other", &a), "operator", &[]).unwrap();
        assert_eq!(shared["changed"], true, "{shared}");
        assert_eq!(shared["repo"].as_str(), a.to_str(), "{shared}");
        assert_eq!(
            std::fs::read(pm.dir.join("demo/project.yaml")).unwrap(),
            demo_yaml
        );
        assert_eq!(
            std::fs::read(work::config_file(&pm.dir, "demo")).unwrap(),
            demo_manifest
        );
        let other = project::load(&pm.dir.join("other/project.yaml")).unwrap();
        assert_eq!(other.repos[0].path.as_deref(), a.to_str());
        assert_eq!(other.prefix, "OTH");
        assert!(work::config_file(&pm.dir, "other").is_file());
    }

    #[test]
    fn seeds_the_manifest_of_a_project_added_without_one() {
        let tmp = tempfile::TempDir::new().unwrap();
        let pm = pm(tmp.path());
        let a = repo(tmp.path(), "a");
        write::project_add(
            &pm,
            "demo",
            "D",
            &[a.to_string_lossy().to_string()],
            &[],
            &[],
            None,
        )
        .unwrap();
        let out = run(&pm, &req("demo", &a), "master", &[]).unwrap();
        assert_eq!(out["changed"], true, "{out}");
        assert_eq!(out["prefix"], "D");
        assert!(work::config_file(&pm.dir, "demo").is_file());
        let out = run(&pm, &req("demo", &a), "master", &[]).unwrap();
        assert_eq!(out["changed"], false, "{out}");
    }

    /// A repo that contains the tracker is refused too (the tracker
    /// nested in a product checkout).
    #[test]
    fn a_repo_containing_the_tracker_is_refused() {
        let tmp = tempfile::TempDir::new().unwrap();
        let outer = repo(tmp.path(), "outer");
        let pm = Pm::init(&outer.join("pm")).unwrap();
        let err = run(&pm, &req("outer", &outer), "operator", &[])
            .unwrap_err()
            .to_string();
        assert!(err.contains("is the tracker"), "{err}");
        assert!(!pm.dir.join("outer").exists());
    }

    /// A refused tracker commit (here a pre-commit hook) leaves nothing
    /// staged and nothing on disk, and the error carries git's stderr.
    #[test]
    fn a_failed_commit_unstages_and_removes_what_it_created() {
        use std::os::unix::fs::PermissionsExt;
        let tmp = tempfile::TempDir::new().unwrap();
        let pm = pm(tmp.path());
        let a = repo(tmp.path(), "a");
        let hook = pm.dir.join(".git/hooks/pre-commit");
        std::fs::create_dir_all(hook.parent().unwrap()).unwrap();
        std::fs::write(&hook, "#!/bin/sh\necho 'lint says no' >&2\nexit 1\n").unwrap();
        std::fs::set_permissions(&hook, std::fs::Permissions::from_mode(0o755)).unwrap();
        let before = commits(&pm);
        let err = run(&pm, &req("demo", &a), "operator", &[])
            .unwrap_err()
            .to_string();
        assert!(
            err.contains("lint says no") && err.contains("nothing kept"),
            "{err}"
        );
        assert_eq!(commits(&pm), before);
        assert!(!pm.dir.join("demo").exists());
        let status = std::process::Command::new("git")
            .arg("-C")
            .arg(&pm.dir)
            .args(["status", "--porcelain"])
            .output()
            .unwrap();
        assert!(status.stdout.is_empty(), "{status:?}");
    }

    /// Concurrent runs for one key serialize on the tracker lock:
    /// exactly one registers and commits, the rest see it done.
    #[test]
    fn concurrent_runs_commit_once() {
        let tmp = tempfile::TempDir::new().unwrap();
        let pm_dir = pm(tmp.path()).dir;
        let a = repo(tmp.path(), "a");
        let before = commits(&Pm::at(&pm_dir).unwrap()).lines().count();
        let barrier = std::sync::Arc::new(std::sync::Barrier::new(6));
        let handles: Vec<_> = (0..6)
            .map(|_| {
                let (pm_dir, a, barrier) = (pm_dir.clone(), a.clone(), barrier.clone());
                std::thread::spawn(move || {
                    let pm = Pm::at(&pm_dir).unwrap();
                    barrier.wait();
                    run(&pm, &req("demo", &a), "operator", &[])
                })
            })
            .collect();
        let outs: Vec<Value> = handles
            .into_iter()
            .map(|h| h.join().unwrap().unwrap())
            .collect();
        let changed = outs.iter().filter(|o| o["changed"] == true).count();
        assert_eq!(changed, 1, "{outs:?}");
        let pm = Pm::at(&pm_dir).unwrap();
        assert_eq!(commits(&pm).lines().count(), before + 1);
    }

    #[test]
    fn project_add_refuses_the_reserved_key() {
        let tmp = tempfile::TempDir::new().unwrap();
        let pm = pm(tmp.path());
        let err = write::project_add(&pm, "agents", "AG", &[], &[], &[], None)
            .unwrap_err()
            .to_string();
        assert!(err.contains("reserved"), "{err}");
        assert!(!pm.dir.join("agents").exists());
    }

    /// The caller's guarded dirs (the daemon's state dir) are refused
    /// like the tracker: a repo inside one, one containing it, or a
    /// symlink to it.
    #[test]
    fn a_guarded_dir_is_refused() {
        let tmp = tempfile::TempDir::new().unwrap();
        let pm = pm(tmp.path());
        let state = tmp.path().join("state");
        std::fs::create_dir_all(&state).unwrap();
        let inside = repo(&state, "nested");
        let outer = repo(tmp.path(), "outer");
        std::fs::create_dir_all(outer.join("state")).unwrap();
        let link = tmp.path().join("state-link");
        std::os::unix::fs::symlink(&state, &link).unwrap();
        let before = commits(&pm);
        for (path, guard) in [
            (inside.clone(), state.clone()),
            (link.join("nested"), state.clone()),
            (outer.clone(), outer.join("state")),
        ] {
            let err = run(
                &pm,
                &req("x", &path),
                "master",
                &[("the daemon state dir", &guard)],
            )
            .unwrap_err()
            .to_string();
            assert!(err.contains("is the daemon state dir"), "{path:?}: {err}");
        }
        assert_eq!(commits(&pm), before);
        assert!(!pm.dir.join("x").exists());
        // Without the guard the same repo registers.
        run(&pm, &req("x", &inside), "operator", &[]).unwrap();
    }

    /// CAD-1950: creation records the policy it was asked for, in the first
    /// commit, and the default is still workspace-visible.
    #[test]
    fn creation_records_workspace_visible_by_default() {
        let tmp = tempfile::TempDir::new().unwrap();
        let pm = pm(tmp.path());
        let a = repo(tmp.path(), "a");
        let out = run(&pm, &req("demo", &a), "operator", &[]).unwrap();
        assert_eq!(out["changed"], true, "{out}");
        let project = project::load(&pm.dir.join("demo/project.yaml")).unwrap();
        let policy = project.policy.expect("creation records a policy");
        assert_eq!(policy.visibility, project::Visibility::WorkspaceVisible);
        assert_eq!(policy.version, 1);
        assert!(policy.members.is_empty());
    }

    /// The gate is one answer: what the policy verb refuses, creation refuses
    /// too, with the same sentence, and nothing is written.
    #[test]
    fn private_at_creation_is_refused_until_the_gate_passes() {
        let tmp = tempfile::TempDir::new().unwrap();
        let pm = pm(tmp.path());
        let a = repo(tmp.path(), "a");
        let before = commits(&pm);
        let err = run(
            &pm,
            &Request {
                visibility: project::Visibility::Private,
                grants: vec!["users/alex".into()],
                ..req("pay", &a)
            },
            "operator",
            &[],
        )
        .unwrap_err();
        assert_eq!(err.code(), Some("private_unavailable"), "{err}");
        assert_eq!(err.to_string(), write::PRIVATE_UNAVAILABLE, "{err}");
        assert_eq!(commits(&pm), before, "a refusal commits nothing");
        assert!(!pm.dir.join("pay").exists());
    }

    /// A grant stored on a workspace-visible project would never apply, so
    /// the combination is refused rather than recorded.
    #[test]
    fn grants_are_refused_unless_the_project_is_private() {
        let tmp = tempfile::TempDir::new().unwrap();
        let pm = pm(tmp.path());
        let a = repo(tmp.path(), "a");
        let err = run(
            &pm,
            &Request {
                grants: vec!["users/alex".into()],
                ..req("pay", &a)
            },
            "operator",
            &[],
        )
        .unwrap_err()
        .to_string();
        assert!(err.contains("--grant needs --visibility private"), "{err}");
        assert!(!pm.dir.join("pay").exists());
    }

    /// A project that already carries grants is still a no-op for a plain
    /// re-run: an unmentioned grant list is not a request to change it, and
    /// `project new` is used idempotently by the daemon's own callers.
    #[test]
    fn a_rerun_leaves_a_stored_grant_list_alone() {
        let tmp = tempfile::TempDir::new().unwrap();
        let pm = pm(tmp.path());
        let a = repo(tmp.path(), "a");
        run(&pm, &req("legal", &a), "operator", &[]).unwrap();

        // Record a grant list the way `issue project policy` would, then
        // re-run creation with no grant named.
        let path = pm.dir.join("legal/project.yaml");
        let mut project = project::load(&path).unwrap();
        let mut policy = project.policy.clone().unwrap();
        policy.members = vec![project::Grant::parse("users/alex").unwrap()];
        project.policy = Some(policy);
        std::fs::write(&path, serde_yaml::to_string(&project).unwrap()).unwrap();

        let out = run(&pm, &req("legal", &a), "operator", &[]).unwrap();
        assert_eq!(out["changed"], false, "{out}");
        let after = project::load(&path).unwrap().policy.unwrap();
        assert_eq!(after.members.len(), 1, "a re-run dropped the stored grant");
        assert_eq!(after.members[0].as_str(), "users/alex");
    }

    /// `project new` stays idempotent for the same request. A second run that
    /// would rewrite access is refused — that is `issue project policy`'s job,
    /// with its own version bump.
    #[test]
    fn a_second_run_cannot_change_a_recorded_policy() {
        let tmp = tempfile::TempDir::new().unwrap();
        let pm = pm(tmp.path());
        let a = repo(tmp.path(), "a");
        run(&pm, &req("demo", &a), "operator", &[]).unwrap();

        // Same request: a no-op.
        let out = run(&pm, &req("demo", &a), "operator", &[]).unwrap();
        assert_eq!(out["changed"], false, "{out}");

        // A record that is already private (written before the gate, or by a
        // later build) cannot be widened by re-running creation.
        let path = pm.dir.join("demo/project.yaml");
        let mut project = project::load(&path).unwrap();
        project.policy = Some(project::ProjectPolicy {
            version: 4,
            visibility: project::Visibility::Private,
            members: Vec::new(),
        });
        std::fs::write(&path, serde_yaml::to_string(&project).unwrap()).unwrap();
        let before = commits(&pm);
        let err = run(&pm, &req("demo", &a), "operator", &[])
            .unwrap_err()
            .to_string();
        assert!(err.contains("different access policy"), "{err}");
        assert_eq!(commits(&pm), before);
        assert_eq!(
            project::load(&path).unwrap().policy.unwrap().version,
            4,
            "a refused creation left the recorded policy alone"
        );
    }
}
