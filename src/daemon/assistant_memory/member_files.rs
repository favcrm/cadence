use std::path::Path;

use serde_json::{json, Value};

use super::{
    append_history, c_name, check_topic_slug, line_diff, load_history, next_history_id,
    open_memory_dir, open_root, read_child_text, replace_child_in_dir, sorted_md_entries,
    update_soul, valid_topic_slug, HistoryEntry, FILE_MAX, IDENTITY, MEMORY, MEMORY_FILE_MAX,
    MEMORY_INDEX_LINE_CAP, SOUL, TOPIC_FILES_MAX, TOPIC_FILE_MAX, USER,
};
use crate::delegation::sha256_hex;
use crate::error::{Error, Result};
use crate::fd_fs::DirFd;
use crate::issue::time;

/// Inspect `SOUL.md`, `USER.md`, `MEMORY.md`, `memory/*.md`, and recent `.memory-history.jsonl`
/// rows for the signed-in member's own assistant UI tab. Never reads `AGENTS.md` or `IDENTITY.md`.
pub fn inspect_member_memory(root: &Path) -> Result<Value> {
    let root_fd = open_root(root)?;
    let read_entry = |name: &str, cap: u64, line_cap: Option<usize>| -> Result<Value> {
        let text = read_child_text(&root_fd, name, cap)?.unwrap_or_default();
        let sha = sha256_hex(text.as_bytes());
        let line_count = if text.trim_end().is_empty() {
            0
        } else {
            text.trim_end().lines().count()
        };
        let mut obj = json!({
            "target": name,
            "text": text,
            "sha": sha,
            "line_count": line_count,
        });
        if let Some(c) = line_cap {
            obj["cap"] = json!(c);
        }
        Ok(obj)
    };
    let files = vec![
        read_entry(SOUL, FILE_MAX, None)?,
        read_entry(USER, FILE_MAX, None)?,
        read_entry(MEMORY, MEMORY_FILE_MAX, Some(MEMORY_INDEX_LINE_CAP))?,
    ];
    let mut topics = Vec::new();
    if let Some(mem_dir) = open_memory_dir(&root_fd, false)? {
        for name in sorted_md_entries(&mem_dir)?
            .into_iter()
            .take(TOPIC_FILES_MAX)
        {
            if let Some(slug) = name.strip_suffix(".md") {
                if valid_topic_slug(slug) {
                    if let Some(body) = read_child_text(&mem_dir, &name, TOPIC_FILE_MAX)? {
                        let sha = sha256_hex(body.as_bytes());
                        let line_count = if body.trim_end().is_empty() {
                            0
                        } else {
                            body.trim_end().lines().count()
                        };
                        topics.push(json!({
                            "slug": slug,
                            "target": format!("memory/{name}"),
                            "text": body,
                            "sha": sha,
                            "line_count": line_count,
                        }));
                    }
                }
            }
        }
    }
    let history: Vec<Value> = load_history(&root_fd)?
        .into_iter()
        .rev()
        .take(50)
        .map(|row| {
            json!({
                "id": row.id,
                "at": row.at,
                "op": row.op,
                "target": row.target,
                "actor": row.actor,
                "turn_id": row.turn_id,
                "before_exists": row.before_exists,
                "before_sha": row.before_sha,
                "after_sha": row.after_sha,
                "added": row.added,
                "removed": row.removed,
                "undone_by": row.undone_by,
            })
        })
        .collect();
    Ok(json!({
        "files": files,
        "topics": topics,
        "history": history,
        "applies": "next_turn",
    }))
}

/// Apply a direct member edit to `SOUL.md`, `USER.md`, `MEMORY.md`, or `memory/<topic>.md`.
/// Enforces CAS `expected_sha` (when supplied), secret scanning, size caps, and history logging.
pub fn edit_member_file(
    root: &Path,
    target: &str,
    content: &str,
    expected_sha: Option<&str>,
    actor: &str,
) -> Result<Value> {
    let target = target.trim();
    crate::secret::guard("assistant member file edit", content)?;
    let root_fd = open_root(root)?;

    let check_cas = |before_exists: bool, before_sha: &str| -> Result<()> {
        if let Some(expected) = expected_sha {
            let matches = if before_exists {
                expected == before_sha
            } else {
                expected.is_empty() || expected == before_sha
            };
            if !matches {
                return Err(Error::conflict_coded(
                    "revision_conflict",
                    format!("{target} changed since it was loaded"),
                ));
            }
        }
        Ok(())
    };

    if target == SOUL {
        let before_opt = read_child_text(&root_fd, SOUL, FILE_MAX)?;
        let before_text = before_opt
            .as_ref()
            .ok_or_else(|| Error::rejected("SOUL.md is missing"))?;
        let before_sha = sha256_hex(before_text.as_bytes());
        check_cas(true, &before_sha)?;
        if !content.contains("cadence:managed-") {
            let res = update_soul(root, content, None, Some(&before_sha), actor, "member-ui")?;
            return Ok(json!({
                "target": SOUL,
                "sha": res["revision_sha"],
                "history_id": res["history_id"],
                "applies": "next_turn",
            }));
        }
        let mut normalized = content.replace("\r\n", "\n");
        if !normalized.is_empty() && !normalized.ends_with('\n') {
            normalized.push('\n');
        }
        if normalized.len() as u64 > FILE_MAX {
            return Err(Error::invalid(
                "validation_failed",
                "SOUL.md exceeds maximum size",
            ));
        }
        let _ = crate::managed_section::value(&normalized, "tone")?;
        let _ = crate::managed_section::read_multiline(&normalized, "soul_body")?;
        let after_sha = sha256_hex(normalized.as_bytes());
        let cname = c_name(SOUL)?;
        replace_child_in_dir(&root_fd, SOUL, &cname, &normalized)?;
        let (added, removed) = line_diff(before_text, &normalized);
        let rows = load_history(&root_fd)?;
        let history_id = next_history_id(&rows, "member_edit", &after_sha);
        append_history(
            &root_fd,
            HistoryEntry {
                id: history_id.clone(),
                at: time::iso(time::now_epoch()),
                op: "member_edit".to_string(),
                target: SOUL.to_string(),
                actor: actor.to_string(),
                turn_id: "member-ui".to_string(),
                before_exists: true,
                before_sha,
                after_sha: after_sha.clone(),
                before_text: before_text.clone(),
                added,
                removed,
                companion_snapshots: Vec::new(),
                undone_by: None,
            },
        )?;
        return Ok(json!({
            "target": SOUL,
            "sha": after_sha,
            "history_id": history_id,
            "applies": "next_turn",
        }));
    }

    if target == USER || target == MEMORY {
        let cap = if target == USER {
            FILE_MAX
        } else {
            MEMORY_FILE_MAX
        };
        let before_opt = read_child_text(&root_fd, target, cap)?;
        let before_exists = before_opt.is_some();
        let before_text = before_opt.unwrap_or_default();
        let before_sha = sha256_hex(before_text.as_bytes());
        check_cas(before_exists, &before_sha)?;
        let mut normalized = content.replace("\r\n", "\n");
        if !normalized.is_empty() && !normalized.ends_with('\n') {
            normalized.push('\n');
        }
        if normalized.len() as u64 > cap {
            return Err(Error::invalid(
                "validation_failed",
                format!("{target} exceeds maximum size"),
            ));
        }
        if target == USER && normalized.contains("cadence:managed-") {
            let _ = crate::managed_section::value(&normalized, "user_name")?;
            let _ = crate::managed_section::value(&normalized, "preferences")?;
        }
        let after_sha = sha256_hex(normalized.as_bytes());
        let cname = c_name(target)?;
        replace_child_in_dir(&root_fd, target, &cname, &normalized)?;
        let (added, removed) = line_diff(&before_text, &normalized);
        let rows = load_history(&root_fd)?;
        let history_id = next_history_id(&rows, "member_edit", &after_sha);
        append_history(
            &root_fd,
            HistoryEntry {
                id: history_id.clone(),
                at: time::iso(time::now_epoch()),
                op: "member_edit".to_string(),
                target: target.to_string(),
                actor: actor.to_string(),
                turn_id: "member-ui".to_string(),
                before_exists,
                before_sha,
                after_sha: after_sha.clone(),
                before_text,
                added,
                removed,
                companion_snapshots: Vec::new(),
                undone_by: None,
            },
        )?;
        return Ok(json!({
            "target": target,
            "sha": after_sha,
            "history_id": history_id,
            "applies": "next_turn",
        }));
    }

    if let Some(rest) = target.strip_prefix("memory/") {
        let slug = rest
            .strip_suffix(".md")
            .ok_or_else(|| Error::invalid("invalid_target", "memory topic path must end in .md"))?;
        check_topic_slug(slug)?;
        let filename = format!("{slug}.md");
        let mem_dir = open_memory_dir(&root_fd, true)?
            .ok_or_else(|| Error::internal("memory directory missing after create"))?;
        let before_opt = read_child_text(&mem_dir, &filename, TOPIC_FILE_MAX)?;
        if before_opt.is_none() && sorted_md_entries(&mem_dir)?.len() >= TOPIC_FILES_MAX {
            return Err(Error::invalid(
                "validation_failed",
                format!("cannot exceed {TOPIC_FILES_MAX} topic files in memory/"),
            ));
        }
        let before_exists = before_opt.is_some();
        let before_text = before_opt.unwrap_or_default();
        let before_sha = sha256_hex(before_text.as_bytes());
        check_cas(before_exists, &before_sha)?;
        let mut normalized = content.replace("\r\n", "\n");
        if !normalized.is_empty() && !normalized.ends_with('\n') {
            normalized.push('\n');
        }
        if normalized.len() as u64 > TOPIC_FILE_MAX {
            return Err(Error::invalid(
                "validation_failed",
                format!("topic note exceeds {TOPIC_FILE_MAX} bytes"),
            ));
        }
        let after_sha = sha256_hex(normalized.as_bytes());
        let cname = c_name(&filename)?;
        replace_child_in_dir(&mem_dir, &filename, &cname, &normalized)?;
        let (added, removed) = line_diff(&before_text, &normalized);
        let rows = load_history(&root_fd)?;
        let history_id = next_history_id(&rows, "member_edit", &after_sha);
        let rel_path = format!("memory/{filename}");
        append_history(
            &root_fd,
            HistoryEntry {
                id: history_id.clone(),
                at: time::iso(time::now_epoch()),
                op: "member_edit".to_string(),
                target: rel_path.clone(),
                actor: actor.to_string(),
                turn_id: "member-ui".to_string(),
                before_exists,
                before_sha,
                after_sha: after_sha.clone(),
                before_text,
                added,
                removed,
                companion_snapshots: Vec::new(),
                undone_by: None,
            },
        )?;
        return Ok(json!({
            "target": rel_path,
            "sha": after_sha,
            "history_id": history_id,
            "applies": "next_turn",
        }));
    }

    Err(Error::invalid(
        "invalid_target",
        format!("target '{target}' is outside the editable personal assistant files"),
    ))
}

fn valid_journal_month_file(name: &str) -> bool {
    name.len() == 10
        && name.ends_with(".md")
        && name.as_bytes()[..4].iter().all(u8::is_ascii_digit)
        && name.as_bytes()[4] == b'-'
        && name.as_bytes()[5..7].iter().all(u8::is_ascii_digit)
}

pub(super) fn resolve_target_dir(root_fd: &DirFd, rel_path: &str) -> Result<(DirFd, String, u64)> {
    let rel = rel_path.trim();
    if matches!(rel, IDENTITY | SOUL | USER) {
        return Ok((root_fd.try_clone()?, rel.to_string(), FILE_MAX));
    }
    if rel == MEMORY {
        return Ok((root_fd.try_clone()?, rel.to_string(), MEMORY_FILE_MAX));
    }
    if let Some(rest) = rel.strip_prefix("memory/journal/") {
        if !valid_journal_month_file(rest) {
            return Err(Error::rejected(format!("invalid journal path '{rel}'")));
        }
        let mem_dir = open_memory_dir(root_fd, false)?
            .ok_or_else(|| Error::rejected("memory directory does not exist"))?;
        let journal = mem_dir
            .open_child_dir(c"journal")
            .map_err(|_| Error::rejected("memory/journal directory does not exist"))?;
        return Ok((journal, rest.to_string(), TOPIC_FILE_MAX));
    }
    if let Some(rest) = rel.strip_prefix("memory/") {
        let slug = rest
            .strip_suffix(".md")
            .ok_or_else(|| Error::rejected(format!("memory topic path '{rel}' must end in .md")))?;
        check_topic_slug(slug)?;
        let mem_dir = open_memory_dir(root_fd, false)?
            .ok_or_else(|| Error::rejected("memory directory does not exist"))?;
        return Ok((mem_dir, format!("{slug}.md"), TOPIC_FILE_MAX));
    }
    Err(Error::rejected(format!(
        "path '{rel}' is outside the allowed personal memory files"
    )))
}

/// Read an allowed personal memory/profile file (`IDENTITY.md`, `SOUL.md`, `USER.md`,
/// `MEMORY.md`, `memory/<topic>.md`, or `memory/journal/YYYY-MM.md`).
pub fn read_allowed_file(root: &Path, rel_path: &str) -> Result<Value> {
    let root_fd = open_root(root)?;
    let (dir, filename, cap) = resolve_target_dir(&root_fd, rel_path)?;
    let text = read_child_text(&dir, &filename, cap)?
        .ok_or_else(|| Error::rejected(format!("file '{rel_path}' does not exist")))?;
    let revision_sha = sha256_hex(text.as_bytes());
    Ok(json!({
        "file": rel_path.trim(),
        "revision_sha": revision_sha,
        "text": text,
    }))
}
