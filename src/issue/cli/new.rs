//! The new actions of the issue CLI.

use super::*;
use std::path::Path;

pub(crate) fn run(action: &IssueAction, state_dir: &Path) -> Result<i32> {
    match action {
        IssueAction::New {
            title,
            project,
            priority,
            parent,
            epic,
            tags,
            blocked_by,
            owner,
            component,
            id,
            file,
            status,
            request_id,
            start_date,
            due_date,
            work_type,
            checks,
        } => {
            crate::master::refuse_in_app_conversation("issue new")?;
            if request_id.is_some() {
                return Err(Error::rejected(
                    "--request-id is supported only for hosted issue creation — nothing written",
                ));
            }
            let caller_is_master = crate::master::caller_is_master();
            write::master_issue_new_limits(
                caller_is_master,
                owner.as_deref(),
                id.as_deref(),
                status.as_deref(),
            )?;
            let mut body = match file {
                // The refusal is the master's confinement (CAD-614): its
                // body must be a file under master/tmp. Everyone else
                // may pipe it.
                Some(ref f) if f.as_os_str() == "-" && caller_is_master => {
                    return Err(Error::rejected(crate::master::NO_STDIN));
                }
                Some(ref f) if f.as_os_str() == "-" => Some(read_stdin_body("issue new --file")?),
                Some(ref f) => Some(crate::master::read_command_file(state_dir, f, u64::MAX).map_err(
                    |e| {
                        Error::rejected(format!(
                            "issue new --file {}: {e} — write it with the write tool into master/tmp, then --file",
                            f.display()
                        ))
                    },
                )?),
                None => None,
            };
            let clean_checks: Vec<&str> = checks
                .iter()
                .map(|s| s.trim())
                .filter(|s| !s.is_empty())
                .collect();
            if !clean_checks.is_empty() {
                let mut block = String::from("## Acceptance\n");
                for item in clean_checks {
                    block.push_str(&format!("- [ ] {item}\n"));
                }
                body = Some(match body {
                    Some(existing) if !existing.trim().is_empty() => {
                        format!("{existing}\n\n{block}")
                    }
                    _ => block,
                });
            }
            let pm = open_pm()?;
            let cwd = std::env::current_dir()?;
            let actor = if caller_is_master {
                crate::master::ALIAS
            } else {
                ""
            };
            let out = write::new_issue(
                &pm,
                &cwd,
                project.as_deref(),
                title,
                priority.as_deref(),
                parent.as_deref().or(epic.as_deref()),
                blocked_by,
                owner.as_deref(),
                component.as_deref(),
                tags,
                id.as_deref(),
                body.as_deref(),
                actor,
            )?;
            if start_date.is_some() || due_date.is_some() || work_type.is_some() {
                if let Some(new_id) = out["id"].as_str() {
                    write::patch_issue(
                        &pm,
                        new_id,
                        &write::IssuePatch {
                            start_date: start_date.clone(),
                            due_date: due_date.clone(),
                            work_type: work_type.clone(),
                            ..Default::default()
                        },
                        None,
                        actor,
                        Some(state_dir),
                    )?;
                }
            }
            print_json(&out);
            Ok(0)
        }
        _ => unreachable!("new"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn local_issue_new_refuses_hosted_retry_id_before_writing() {
        let action = IssueAction::New {
            title: "Synthetic issue".into(),
            project: Some("demo".into()),
            priority: None,
            parent: None,
            epic: None,
            tags: vec![],
            blocked_by: vec![],
            owner: None,
            component: None,
            id: None,
            file: None,
            status: None,
            request_id: Some("retry-1".into()),
            start_date: None,
            due_date: None,
            work_type: None,
            checks: vec![],
        };
        let error = run(&action, Path::new("/unused")).unwrap_err();
        assert!(error.to_string().contains("--request-id"), "{error}");
        assert!(error.to_string().contains("nothing written"), "{error}");
    }
}
