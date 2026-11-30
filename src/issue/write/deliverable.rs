//! CAD-2941: structured deliverable submission and version-pinned owner sign-off.
//!
//! Agents call `submit_deliverable` (which bumps `version` and advances
//! `backlog|ready|doing` -> `review`); only an operator/owner connection may
//! call `decide_deliverable` (enforced by daemon `operator_connection` and
//! HTTP `RouteClass::OperatorOnly`).

use super::*;

/// Record a structured deliverable submission on an issue.
#[track_caller]
pub fn submit_deliverable(
    pm: &Pm,
    id: &str,
    summary: &str,
    artifact: Option<&str>,
    actor: &str,
) -> Result<Value> {
    let summary = summary.trim();
    if summary.is_empty() {
        return Err(Error::rejected("deliverable summary cannot be empty"));
    }
    if summary.len() > 8 * 1024 {
        return Err(Error::rejected("deliverable summary exceeds 8 KiB"));
    }
    let artifact = artifact
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string);
    if let Some(ref name) = artifact {
        if name.contains('/') || name.contains('\\') || name.contains("..") {
            return Err(Error::rejected(format!(
                "Invalid artifact name '{name}' — must be a plain filename"
            )));
        }
    }

    let (project, dir) = issue_dir(pm, id)?;
    require_project_active(&project)?;
    let lock = pm.lock_for_paths(std::slice::from_ref(&dir))?;
    let (mut front, body) = load_front(&dir)?;

    let next_version = front
        .deliverable
        .as_ref()
        .map(|d| d.version.saturating_add(1))
        .unwrap_or(1);
    let now = time::iso(time::now_epoch());
    front.deliverable = Some(model::DeliverableRecord {
        summary: summary.to_string(),
        artifact: artifact.clone(),
        version: next_version,
        submitted_by: actor.to_string(),
        submitted_at: now.clone(),
        status: "submitted".to_string(),
        decided_by: None,
        decided_at: None,
        decision_note: None,
        decision_source: None,
    });
    if matches!(front.status.as_str(), "backlog" | "ready" | "doing") {
        front.status = "review".to_string();
    }
    if let Some(ref name) = artifact {
        let has_ref = front
            .refs
            .iter()
            .any(|r| r.kind == "artifact" && r.path.as_deref() == Some(name.as_str()));
        if !has_ref {
            front.refs.push(Ref {
                kind: "artifact".to_string(),
                url: None,
                path: Some(name.clone()),
                label: Some(format!("deliverable v{next_version}")),
                closed: None,
                worktree: None,
                cargo_target: None,
                agent: None,
            });
        }
    }

    let file = dir.join("issue.md");
    let prev = file_preimage(&file);
    save_front(&dir, &front, &body)?;
    let foreign = match commit_scoped(
        pm,
        &lock,
        std::slice::from_ref(&file),
        &format!("{id}: deliverable v{next_version} submitted"),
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
        "status": front.status,
        "deliverable": front.deliverable,
        "committed": true,
    });
    attach_foreign(&mut out, &foreign);
    Ok(out)
}

/// Record an owner decision (`approved` or `changes_requested`) pinned to an
/// exact deliverable version.
#[track_caller]
pub fn decide_deliverable(
    pm: &Pm,
    id: &str,
    decision: &str,
    expected_version: u32,
    source: &str,
    note: Option<&str>,
    actor: &str,
) -> Result<Value> {
    if decision != "approved" && decision != "changes_requested" {
        return Err(Error::rejected(format!(
            "Invalid deliverable decision '{decision}' — expected 'approved' or 'changes_requested'"
        )));
    }
    let source = source.trim();
    if source.is_empty() {
        return Err(Error::rejected(
            "deliverable decision requires a non-empty source",
        ));
    }
    let note = note
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string);
    if decision == "changes_requested" && note.is_none() {
        return Err(Error::rejected(
            "changes_requested requires a short revision note",
        ));
    }

    let (project, dir) = issue_dir(pm, id)?;
    require_project_active(&project)?;
    let lock = pm.lock_for_paths(std::slice::from_ref(&dir))?;
    let (mut front, body) = load_front(&dir)?;

    let current = front
        .deliverable
        .as_mut()
        .ok_or_else(|| Error::rejected(format!("{id} has no submitted deliverable to decide")))?;
    if current.version != expected_version {
        return Err(Error::rejected(format!(
            "{id}: deliverable version mismatch (expected v{expected_version}, current v{}) — inspect the latest version before deciding",
            current.version
        )));
    }

    current.status = decision.to_string();
    current.decided_by = Some(actor.to_string());
    current.decided_at = Some(time::iso(time::now_epoch()));
    current.decision_source = Some(source.to_string());
    current.decision_note = note;

    let has_open_pr = front
        .refs
        .iter()
        .any(|r| r.kind == "pr" && r.closed != Some(true));
    if decision == "approved" && !has_open_pr {
        front.status = "done".to_string();
    } else if decision == "changes_requested" && front.status == "review" {
        front.status = "doing".to_string();
    }

    let file = dir.join("issue.md");
    let prev = file_preimage(&file);
    save_front(&dir, &front, &body)?;
    let foreign = match commit_scoped(
        pm,
        &lock,
        std::slice::from_ref(&file),
        &format!("{id}: deliverable v{expected_version} {decision}"),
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
        "status": front.status,
        "deliverable": front.deliverable,
        "committed": true,
    });
    attach_foreign(&mut out, &foreign);
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::issue::project_new;
    use tempfile::TempDir;

    fn init_repoless_pm() -> (TempDir, Pm) {
        let dir = TempDir::new().unwrap();
        std::process::Command::new("git")
            .args(["init", "-q"])
            .current_dir(dir.path())
            .status()
            .unwrap();
        std::process::Command::new("git")
            .args(["config", "user.email", "test@example.com"])
            .current_dir(dir.path())
            .status()
            .unwrap();
        std::process::Command::new("git")
            .args(["config", "user.name", "Test"])
            .current_dir(dir.path())
            .status()
            .unwrap();
        std::fs::write(dir.path().join("pm.yaml"), "schema: 1\n").unwrap();
        let pm = Pm::at(dir.path()).unwrap();
        project_new::run(
            &pm,
            &project_new::Request {
                key: "brand".into(),
                name: Some("Brand Refresh".into()),
                prefix: Some("MKT".into()),
                goal: Some("Launch Q3 campaign".into()),
                preset: Some("marketing".into()),
                client: Some("Acme".into()),
                target_date: Some("2026-12-31".into()),
                financials_enabled: Some(true),
                repo: None,
                agents: vec![],
                issue: None,
                visibility: project::Visibility::WorkspaceVisible,
                grants: vec![],
            },
            "operator",
            &[],
        )
        .unwrap();
        (dir, pm)
    }

    #[test]
    fn deliverable_submit_and_version_pinned_decide_and_repoless_start() {
        let (tmp, pm) = init_repoless_pm();
        let created = new_issue(
            &pm,
            tmp.path(),
            Some("brand"),
            "Draft hero copy",
            Some("P1"),
            None,
            &[],
            None,
            None,
            &[],
            None,
            None,
            "operator",
        )
        .unwrap();
        let id = created["id"].as_str().unwrap();

        // Repo-less issue start creates workspace dir and moves to doing.
        let started = crate::issue::start::run(
            &pm,
            id,
            &crate::issue::start::StartArgs {
                repo: None,
                name: None,
                base: None,
                owner: Some("agents/copywriter".into()),
                job: None,
                by: None,
                take_over: None,
            },
            "operator",
            tmp.path(),
        )
        .unwrap();
        assert_eq!(started["mode"], "workspace");
        assert_eq!(started["status"], "doing");
        assert!(std::path::Path::new(started["workspace"].as_str().unwrap()).is_dir());

        // Agent submits deliverable v1 -> auto-moves to review.
        let sub = submit_deliverable(
            &pm,
            id,
            "3 hero variants ready",
            Some("hero.md"),
            "agents/copywriter",
        )
        .unwrap();
        assert_eq!(sub["status"], "review");
        assert_eq!(sub["deliverable"]["version"], 1);

        // Stale version is refused.
        let stale = decide_deliverable(&pm, id, "approved", 2, "board", None, "operator");
        assert!(stale.is_err());

        // changes_requested without note is refused.
        let no_note =
            decide_deliverable(&pm, id, "changes_requested", 1, "board", None, "operator");
        assert!(no_note.is_err());

        // Valid changes_requested moves back to doing.
        let rev = decide_deliverable(
            &pm,
            id,
            "changes_requested",
            1,
            "board",
            Some("Shorten headline"),
            "operator",
        )
        .unwrap();
        assert_eq!(rev["status"], "doing");

        // Agent resubmits v2, owner approves v2 -> moves to done.
        let sub2 =
            submit_deliverable(&pm, id, "Shortened headlines", None, "agents/copywriter").unwrap();
        assert_eq!(sub2["deliverable"]["version"], 2);
        let ok = decide_deliverable(&pm, id, "approved", 2, "board", None, "operator").unwrap();
        assert_eq!(ok["status"], "done");
        assert_eq!(ok["deliverable"]["status"], "approved");
    }
}
