//! CAD-2942: write/upsert project milestones in `<pm>/<key>/PROJECT.md`
//! without disturbing `stages` or `operator_stages` (gate keys).

use std::path::Path;

use serde_json::{json, Value};

use crate::error::{Error, Result};
use crate::issue::work::config::{check_config, parse_config, Milestone, MilestoneStatus};
use crate::issue::{project, write, Pm};

pub struct UpsertMilestoneInput {
    pub id: String,
    pub title: String,
    pub exit: Option<String>,
    pub description: Option<String>,
    pub owner: Option<String>,
    pub start_date: Option<String>,
    pub target_date: Option<String>,
    pub status: Option<MilestoneStatus>,
}

/// Insert or update one milestone in `<pm>/<key>/PROJECT.md` frontmatter.
/// Preserves existing non-milestone frontmatter keys and Markdown body.
pub fn upsert_milestone(
    pm: &Pm,
    project_key: &str,
    input: UpsertMilestoneInput,
    actor: &str,
) -> Result<Value> {
    let proj = project::get(&pm.dir, project_key)?
        .ok_or_else(|| Error::rejected(format!("unknown project '{project_key}'")))?;
    if proj.archived {
        return Err(Error::rejected(format!(
            "project '{project_key}' is archived"
        )));
    }
    let id = input.id.trim().to_string();
    let title = input.title.trim().to_string();
    if title.is_empty() {
        return Err(Error::rejected("milestone title cannot be empty"));
    }
    let dir = pm.dir.join(&proj.key);
    let manifest = dir.join("PROJECT.md");
    let lock = pm.lock_for_paths(std::slice::from_ref(&manifest))?;

    let (mut front_map, body) = read_manifest_parts(&manifest, &proj.key)?;
    let mut cfg = parse_config_from_map(&front_map)?;
    let entry = Milestone {
        id: id.clone(),
        title: Some(title.clone()),
        exit: input
            .exit
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string),
        description: input
            .description
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string),
        owner: input
            .owner
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string),
        start_date: input
            .start_date
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string),
        target_date: input
            .target_date
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string),
        status: input.status.unwrap_or(MilestoneStatus::Planned),
        completed_date: None,
        evidence: Vec::new(),
        depends_on: Vec::new(),
    };
    if let Some(pos) = cfg.milestones.iter().position(|m| m.id == id) {
        cfg.milestones[pos] = entry.clone();
    } else {
        cfg.milestones.push(entry.clone());
    }
    check_config(&cfg)?;

    let milestones_yaml = serde_yaml::to_value(&cfg.milestones)
        .map_err(|e| Error::internal(format!("milestones yaml: {e}")))?;
    front_map.insert(
        serde_yaml::Value::String("milestones".to_string()),
        milestones_yaml,
    );
    let yaml_text = serde_yaml::to_string(&serde_yaml::Value::Mapping(front_map))
        .map_err(|e| Error::internal(format!("PROJECT.md yaml: {e}")))?;
    let next_content = format!("---\n{yaml_text}---\n{body}");

    // Validate the resulting manifest before committing.
    let _ = parse_config(&next_content)?;
    std::fs::create_dir_all(&dir)?;
    let prev = std::fs::read(&manifest).ok();
    std::fs::write(&manifest, &next_content)?;
    if let Err(err) = write::commit_scoped(
        pm,
        &lock,
        std::slice::from_ref(&manifest),
        &format!("project {project_key}: milestone {id}"),
        &[],
        actor,
    ) {
        match prev {
            Some(bytes) => {
                let _ = std::fs::write(&manifest, bytes);
            }
            None => {
                let _ = std::fs::remove_file(&manifest);
            }
        }
        return Err(err);
    }

    Ok(json!({
        "project": project_key,
        "milestone": entry,
        "committed": true,
    }))
}

fn read_manifest_parts(
    manifest: &Path,
    project_key: &str,
) -> Result<(serde_yaml::Mapping, String)> {
    if !manifest.exists() {
        let mut map = serde_yaml::Mapping::new();
        map.insert(
            serde_yaml::Value::String("project".to_string()),
            serde_yaml::Value::String(project_key.to_string()),
        );
        return Ok((map, format!("\n# {project_key}\n")));
    }
    let raw = std::fs::read_to_string(manifest)?;
    let trimmed = raw.strip_prefix('\u{feff}').unwrap_or(&raw);
    if let Some(rest) = trimmed.strip_prefix("---\n") {
        if let Some((front_str, body)) = rest.split_once("\n---\n") {
            let val: serde_yaml::Value = serde_yaml::from_str(front_str)
                .map_err(|e| Error::rejected(format!("PROJECT.md frontmatter: {e}")))?;
            let map = val.as_mapping().cloned().unwrap_or_default();
            return Ok((map, body.to_string()));
        }
    }
    let mut map = serde_yaml::Mapping::new();
    map.insert(
        serde_yaml::Value::String("project".to_string()),
        serde_yaml::Value::String(project_key.to_string()),
    );
    Ok((map, raw))
}

fn parse_config_from_map(
    map: &serde_yaml::Mapping,
) -> Result<crate::issue::work::config::WorkConfig> {
    let yaml = serde_yaml::to_string(&serde_yaml::Value::Mapping(map.clone()))
        .map_err(|e| Error::internal(format!("yaml: {e}")))?;
    parse_config(&format!("---\n{yaml}---\n"))
}
