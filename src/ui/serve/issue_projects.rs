use std::collections::{BTreeSet, HashMap};
use std::io::ErrorKind;
use std::path::Path;

use serde_json::{json, Value};

use crate::error::Result;
use crate::issue::{model, parse, write, Pm};

use super::pct_decode;

const LIMIT: usize = 64;

// Hosted IDs need not be native file names. resolve filters those before path lookup.
fn valid_wire_id(id: &str) -> bool {
    if id.len() > 64 {
        return false;
    }
    let Some((prefix, suffix)) = id.split_once('-') else {
        return false;
    };
    !prefix.is_empty()
        && prefix
            .bytes()
            .all(|b| b.is_ascii_uppercase() || b.is_ascii_digit())
        && !suffix.is_empty()
        && suffix.bytes().all(|b| b.is_ascii_digit())
}

pub(super) fn query(raw: &str) -> Option<Vec<String>> {
    let mut ids = Vec::new();
    for part in raw.split('&') {
        if ids.len() == LIMIT {
            return None;
        }
        let (key, value) = part.split_once('=')?;
        if pct_decode(key)?.as_str() != "id" {
            return None;
        }
        let id = pct_decode(value)?;
        if !valid_wire_id(&id) {
            return None;
        }
        ids.push(id);
    }
    (!ids.is_empty()).then_some(ids)
}

fn real_kind(path: &Path, directory: bool) -> Result<bool> {
    match std::fs::symlink_metadata(path) {
        Ok(meta) => Ok(!meta.file_type().is_symlink()
            && if directory {
                meta.is_dir()
            } else {
                meta.is_file()
            }),
        Err(error) if error.kind() == ErrorKind::NotFound => Ok(false),
        Err(error) => Err(error.into()),
    }
}

fn active_readable(pm: &Pm, actor: &str) -> Result<BTreeSet<String>> {
    let readable = crate::ui::project_policy::readable(pm, actor);
    Ok(write::checked_project_dirs(pm)?
        .into_iter()
        .filter(|(project, _)| !project.archived && readable.contains(&project.key))
        .map(|(project, _)| project.key)
        .collect())
}

/// Resolve only requested, native-valid names under checked, readable active roots.
pub(super) fn resolve(pm: &Pm, actor: &str, ids: &[String]) -> Result<Value> {
    let readable = active_readable(pm, actor)?;
    let mut matches: HashMap<&str, Option<&str>> = ids
        .iter()
        .map(String::as_str)
        .filter(|id| model::valid_id(id))
        .map(|id| (id, None))
        .collect();
    for project in &readable {
        let root = pm.dir.join(project);
        if !real_kind(&root, true)? {
            continue;
        }
        for (&id, found) in &mut matches {
            let dir = root.join(id);
            if !real_kind(&dir, true)? {
                continue;
            }
            let file = dir.join("issue.md");
            if !real_kind(&file, false)? {
                continue;
            }
            let text = match std::fs::read_to_string(file) {
                Ok(text) => text,
                Err(error) if error.kind() == ErrorKind::NotFound => continue,
                Err(error) => return Err(error.into()),
            };
            // A duplicated ID has no unambiguous navigation target.
            if parse::parse_issue(&text).is_ok_and(|(front, _)| front.id == id)
                && found.replace(project.as_str()).is_some()
            {
                return Err(crate::error::Error::rejected("ambiguous issue project"));
            }
        }
    }
    if active_readable(pm, actor)? != readable {
        return Err(crate::error::Error::rejected("project read scope changed"));
    }
    let mut issues = Vec::new();
    for id in ids {
        if let Some(Some(project)) = matches.remove(id.as_str()) {
            issues.push(json!({"id": id, "project": project}));
        }
    }
    Ok(json!({"issues": issues}))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn query_enforces_wire_grammar_and_counts_duplicates() {
        for invalid in [
            "",
            "id",
            "id=",
            "id=-1",
            "id=CAD-",
            "id=CAD-1-2",
            "id=CAD-%C2%B2",
            "id=cad-1",
            "id=CAD-1&extra=x",
            "id=CAD-1&",
            "id=CAD-%",
            "id=CAD-1,OPS-2",
        ] {
            assert!(query(invalid).is_none(), "{invalid}");
        }
        assert!(query(&format!("id={}-1", "A".repeat(63))).is_none());
        assert!(query(&format!("id={}-1", "A".repeat(62))).is_some());
        assert!(query(&vec!["id=CAD-1"; 64].join("&")).is_some());
        assert!(query(&vec!["id=CAD-1"; 65].join("&")).is_none());
        assert_eq!(
            query("%69d=CAD%2D00&id=CAD-1234567890&id=1-0").unwrap(),
            vec!["CAD-00", "CAD-1234567890", "1-0"]
        );
    }
}
