use super::*;
use std::path::PathBuf;
use tempfile::TempDir;

#[derive(Default)]
struct MockApi {
    issues: Vec<GithubIssue>,
    comments: BTreeMap<u64, Vec<GithubComment>>,
    create_calls: usize,
    timeout_after_create: bool,
    fail_reads: bool,
    /// Every page is a full page, including the last allowed page.
    force_full_pages: bool,
    fail_comments: bool,
    saw_since: Vec<Option<String>>,
}

impl GithubApi for MockApi {
    fn list_issues(
        &mut self,
        _repo: &str,
        page: u32,
        since: Option<&str>,
    ) -> std::result::Result<Vec<GithubIssue>, String> {
        self.saw_since.push(since.map(str::to_string));
        if self.fail_reads {
            return Err("auth unavailable".to_string());
        }
        if self.force_full_pages {
            return Ok((0..PAGE_SIZE)
                .map(|index| GithubIssue {
                    number: u64::from(page) * 1_000 + index as u64,
                    html_url: String::new(),
                    title: "unrelated".to_string(),
                    body: None,
                    updated_at: Some("2026-09-20T00:00:00Z".to_string()),
                    labels: vec![],
                    pull_request: None,
                })
                .collect());
        }
        if page > 1 {
            return Ok(Vec::new());
        }
        let mut issues = self.issues.clone();
        if let Some(since) = since {
            issues.retain(|issue| {
                issue
                    .updated_at
                    .as_deref()
                    .is_some_and(|updated| updated >= since)
            });
        }
        Ok(issues)
    }
    fn list_comments(
        &mut self,
        _repo: &str,
        issue: u64,
        _page: u32,
    ) -> std::result::Result<Vec<GithubComment>, String> {
        if self.fail_reads || self.fail_comments {
            Err("comments unavailable".to_string())
        } else {
            Ok(self.comments.get(&issue).cloned().unwrap_or_default())
        }
    }
    fn create_issue(
        &mut self,
        _repo: &str,
        title: &str,
        body: &str,
    ) -> std::result::Result<GithubIssue, String> {
        self.create_calls += 1;
        let issue = GithubIssue {
            number: self.create_calls as u64,
            html_url: format!("https://github.com/fake/{}", self.create_calls),
            title: title.to_string(),
            body: Some(body.to_string()),
            updated_at: Some("2026-09-20T00:00:00Z".to_string()),
            labels: vec![GithubLabel {
                name: RELAY_LABEL.to_string(),
            }],
            pull_request: None,
        };
        self.issues.push(issue.clone());
        if self.timeout_after_create {
            self.timeout_after_create = false;
            Err("request timed out after create".to_string())
        } else {
            Ok(issue)
        }
    }
}

fn temp_state() -> (TempDir, PathBuf) {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().join("state");
    fs::create_dir_all(&root).unwrap();
    (temp, root)
}

fn intake_pm(temp: &TempDir) -> crate::issue::Pm {
    let pm = crate::issue::Pm::init(temp.path()).unwrap();
    crate::issue::write::project_add(
        &pm,
        "cadence",
        "CAD",
        &[],
        &[],
        &["intake".to_string(), "question".to_string()],
        None,
    )
    .unwrap();
    crate::issue::write::new_issue(
        &pm,
        temp.path(),
        Some("cadence"),
        "A report",
        None,
        None,
        &[],
        None,
        None,
        &["intake".to_string()],
        Some("CAD-1"),
        None,
        "",
    )
    .unwrap();
    // Simulate the post-CAD136 frontmatter field while compiling this
    // test against the current board model.
    let path = temp.path().join("cadence/CAD-1/issue.md");
    let text = fs::read_to_string(&path).unwrap();
    fs::write(&path, text.replacen("---\n", "---\nkind: question\n", 1)).unwrap();
    pm
}

fn add_intake_project(
    pm: &crate::issue::Pm,
    temp: &TempDir,
    project_key: &str,
    prefix: &str,
    issue_id: &str,
    title: &str,
) {
    crate::issue::write::project_add(
        pm,
        project_key,
        prefix,
        &[],
        &[],
        &["intake".to_string(), "question".to_string()],
        None,
    )
    .unwrap();
    crate::issue::write::new_issue(
        pm,
        temp.path(),
        Some(project_key),
        title,
        None,
        None,
        &[],
        None,
        None,
        &["intake".to_string()],
        Some(issue_id),
        None,
        "",
    )
    .unwrap();
    let path = temp
        .path()
        .join(project_key)
        .join(issue_id)
        .join("issue.md");
    let text = fs::read_to_string(&path).unwrap();
    fs::write(&path, text.replacen("---\n", "---\nkind: question\n", 1)).unwrap();
}

fn relay_config() -> RelayProjectConfig {
    RelayProjectConfig {
        enabled: true,
        repo: "fake/repo".to_string(),
        poll_seconds: 300,
        dispatch: false,
        pm_alias: None,
        actor: None,
    }
}

fn sample_issue(temp: &TempDir) -> board::Issue {
    let dir = temp.path().join("issue");
    fs::create_dir_all(&dir).unwrap();
    fs::write(dir.join("issue.md"), "---\nkind: question\n---\n").unwrap();
    board::Issue {
        project: "cadence".to_string(),
        dir,
        front: crate::issue::model::Front {
            id: "CAD-1".to_string(),
            title: "A report".to_string(),
            status: "backlog".to_string(),
            priority: "P2".to_string(),
            owner: None,
            claim: None,
            component: None,
            tags: vec!["intake".to_string(), "feedback".to_string()],
            paths: vec![],
            kind: Some("feedback".to_string()),
            plan: None,
            plan_epic: None,
            item_type: None,
            stage: None,
            stage_at: None,
            milestone: None,
            size: None,
            last_groomed_at: None,
            parent: None,
            blocked_by: vec![],
            relates: vec![],
            duplicate_of: None,
            refs: vec![],
            start_date: None,
            due_date: None,
            work_type: None,
            custom_fields: std::collections::BTreeMap::new(),
            deliverable: None,
            commercial: None,
            created: "2026-09-20T00:00:00Z".to_string(),
        },
        body: "A report\n\npassword: TEST_ONLY_REDACTION_SENTINEL_12345\nnormal detail".to_string(),
        comments: vec![],
        artifacts: vec![],
    }
}

#[test]
fn safe_summary_does_not_publish_secret_or_context() {
    let temp = tempfile::tempdir().unwrap();
    let issue = sample_issue(&temp);
    let (_, summary) = report_summary(&issue);
    assert!(!summary.contains("TEST_ONLY_REDACTION_SENTINEL_12345"));
    assert!(summary.contains("[REDACTED]"));
    assert!(summary.contains("normal detail"));
    assert!(!summary.contains("Report context"));
    assert!(summary.starts_with("kind: question"));
}

#[test]
fn offline_receipt_survives_restart() {
    let (_temp, state_dir) = temp_state();
    let mut state = RelayState {
        schema: STATE_SCHEMA,
        ..Default::default()
    };
    let p = state.projects.entry("cadence".to_string()).or_default();
    receipt(p, "CAD-1");
    save_state(&state_dir, &state).unwrap();
    let reopened = load_state(&state_dir).unwrap();
    assert_eq!(
        reopened.projects["cadence"].reports["CAD-1"].state,
        "pending"
    );
}

/// CAD-109: a credential shape the summary scrubber lets through —
/// a GitLab deploy token, whose `gldt-` prefix the scrubber's shared
/// list does not know — is refused by the secret scan. Nothing
/// reaches GitHub, the receipt names the rule and not the value, and
/// an edit that removes the value publishes.
#[test]
fn credential_shaped_report_is_blocked_not_published() {
    use sha2::{Digest, Sha256};
    let pm_temp = tempfile::tempdir().unwrap();
    let pm = intake_pm(&pm_temp);
    let config = RelayProjectConfig {
        enabled: true,
        repo: "fake/repo".to_string(),
        poll_seconds: 300,
        dispatch: false,
        pm_alias: None,
        actor: None,
    };
    let digest: String = Sha256::digest(b"relay-fixture")
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect();
    let token = ["gl", "dt-", &digest[..20]].concat();
    let path = pm_temp.path().join("cadence/CAD-1/issue.md");
    let clean = fs::read_to_string(&path).unwrap();
    fs::write(&path, format!("{clean}\nDeploy with\n{token}\n")).unwrap();

    let mut api = MockApi::default();
    let mut state = RelayProjectState::default();
    let (published, pending, errors) =
        publish_local_reports(&pm.dir, "cadence", &config, &mut state, &mut api);
    assert_eq!((published, pending, api.create_calls), (0, 0, 0));
    let r = &state.reports["CAD-1"];
    assert_eq!(r.state, "blocked");
    let reason = r.reason.clone().unwrap();
    assert!(reason.contains("rule gitlab-deploy-token"), "{reason}");
    assert!(!reason.contains(&token[5..]), "{reason}");
    assert_eq!(errors, vec![reason]);

    // A later pass re-checks without repeating the error.
    let (_, _, errors) = publish_local_reports(&pm.dir, "cadence", &config, &mut state, &mut api);
    assert!(errors.is_empty(), "{errors:?}");
    assert_eq!(api.create_calls, 0);

    fs::write(&path, clean).unwrap();
    let (published, _, errors) =
        publish_local_reports(&pm.dir, "cadence", &config, &mut state, &mut api);
    assert_eq!(published, 1, "{errors:?}");
    assert_eq!(state.reports["CAD-1"].state, "published");
}

#[test]
fn timeout_after_create_reconciles_by_marker() {
    let pm_temp = tempfile::tempdir().unwrap();
    let pm = intake_pm(&pm_temp);
    let config = RelayProjectConfig {
        enabled: true,
        repo: "fake/repo".to_string(),
        poll_seconds: 300,
        dispatch: false,
        pm_alias: None,
        actor: None,
    };
    let mut api = MockApi {
        timeout_after_create: true,
        ..Default::default()
    };
    let mut state = RelayProjectState::default();
    let (published, pending, errors) =
        publish_local_reports(&pm.dir, "cadence", &config, &mut state, &mut api);
    assert_eq!(published, 1);
    assert_eq!(pending, 0);
    assert!(errors.is_empty());
    assert_eq!(state.reports["CAD-1"].state, "published");
    assert_eq!(api.create_calls, 1);
}

#[test]
fn shared_repo_projects_publish_and_ingest_only_owned_comments() {
    let pm_temp = tempfile::tempdir().unwrap();
    let pm = intake_pm(&pm_temp);
    add_intake_project(&pm, &pm_temp, "other", "OTH", "OTH-1", "Other report");
    let config = relay_config();
    let mut api = MockApi::default();
    let mut cadence_state = RelayProjectState::default();
    let mut other_state = RelayProjectState::default();

    let (published, pending, errors) =
        publish_local_reports(&pm.dir, "cadence", &config, &mut cadence_state, &mut api);
    assert_eq!((published, pending), (1, 0));
    assert!(errors.is_empty());
    let (published, pending, errors) =
        publish_local_reports(&pm.dir, "other", &config, &mut other_state, &mut api);
    assert_eq!((published, pending), (1, 0));
    assert!(errors.is_empty());
    assert_eq!(api.create_calls, 2);
    assert_eq!(cadence_state.reports["CAD-1"].state, "published");
    assert_eq!(other_state.reports["OTH-1"].state, "published");

    let cadence_issue = api
        .issues
        .iter()
        .find(|issue| {
            issue
                .body
                .as_deref()
                .is_some_and(|body| project_key_from_body(body) == Some("cadence"))
        })
        .unwrap()
        .number;
    let other_issue = api
        .issues
        .iter()
        .find(|issue| {
            issue
                .body
                .as_deref()
                .is_some_and(|body| project_key_from_body(body) == Some("other"))
        })
        .unwrap()
        .number;
    api.issues.push(GithubIssue {
        number: 99,
        html_url: String::new(),
        title: "legacy report-only issue".to_string(),
        body: Some("<!-- cadence-relay:report=LEG-1 -->".to_string()),
        updated_at: Some("2026-09-20T00:00:03Z".to_string()),
        labels: vec![GithubLabel {
            name: RELAY_LABEL.to_string(),
        }],
        pull_request: None,
    });
    api.comments.insert(
        cadence_issue,
        vec![GithubComment {
            id: 1,
            body: "cadence action".to_string(),
            user: None,
            created_at: None,
            updated_at: None,
        }],
    );
    api.comments.insert(
        other_issue,
        vec![GithubComment {
            id: 2,
            body: "other action".to_string(),
            user: None,
            created_at: None,
            updated_at: None,
        }],
    );
    api.comments.insert(
        99,
        vec![GithubComment {
            id: 3,
            body: "unowned action".to_string(),
            user: None,
            created_at: None,
            updated_at: None,
        }],
    );

    let (_state_temp, state_dir) = temp_state();
    let mut state = RelayState::default();
    state.projects.insert("cadence".to_string(), cadence_state);
    state.projects.insert("other".to_string(), other_state);
    let cadence = sync_project(
        &pm.dir, &state_dir, "cadence", &config, &mut state, &mut api, false,
    )
    .unwrap();
    let other = sync_project(
        &pm.dir, &state_dir, "other", &config, &mut state, &mut api, false,
    )
    .unwrap();

    assert_eq!(cadence["published"], 0);
    assert_eq!(cadence["queued_comments"], 1);
    assert_eq!(cadence["dispatched"], 0);
    assert_eq!(other["published"], 0);
    assert_eq!(other["queued_comments"], 1);
    assert_eq!(other["dispatched"], 0);
    assert_eq!(state.projects["cadence"].actions.len(), 1);
    assert_eq!(state.projects["other"].actions.len(), 1);
    assert_eq!(
        state.projects["cadence"]
            .actions
            .values()
            .next()
            .unwrap()
            .report_id,
        "CAD-1"
    );
    assert_eq!(
        state.projects["other"]
            .actions
            .values()
            .next()
            .unwrap()
            .report_id,
        "OTH-1"
    );
    assert!(!state.projects["cadence"]
        .actions
        .values()
        .any(|action| action.report_id == "LEG-1"));
    assert!(!state.projects["other"]
        .actions
        .values()
        .any(|action| action.report_id == "LEG-1"));
}

#[test]
fn reordered_events_and_self_echo_are_deduplicated() {
    let (_temp, state_dir) = temp_state();
    let config = RelayProjectConfig {
        enabled: true,
        repo: "fake/repo".to_string(),
        poll_seconds: 300,
        dispatch: false,
        pm_alias: None,
        actor: Some("relay-bot".to_string()),
    };
    let mut api = MockApi {
        issues: vec![GithubIssue {
            number: 7,
            html_url: String::new(),
            title: "report".to_string(),
            body: Some(marker("cadence", "CAD-1")),
            updated_at: Some("2026-09-20T00:00:02Z".to_string()),
            labels: vec![GithubLabel {
                name: RELAY_LABEL.to_string(),
            }],
            pull_request: None,
        }],
        comments: [(
            7,
            vec![
                GithubComment {
                    id: 2,
                    body: "real action".to_string(),
                    user: None,
                    created_at: None,
                    updated_at: None,
                },
                GithubComment {
                    id: 1,
                    body: "ack".to_string(),
                    user: None,
                    created_at: None,
                    updated_at: None,
                },
                GithubComment {
                    id: 2,
                    body: "real action".to_string(),
                    user: None,
                    created_at: None,
                    updated_at: None,
                },
                GithubComment {
                    id: 3,
                    body: format!("{}\nreceipt", event_marker("old")),
                    user: None,
                    created_at: None,
                    updated_at: None,
                },
            ],
        )]
        .into_iter()
        .collect(),
        ..Default::default()
    };
    let mut project_state = RelayProjectState::default();
    let remote = api.issues.clone();
    let (queued, errors) = ingest_comments(
        &mut api,
        "fake/repo",
        "cadence",
        &config,
        &mut project_state,
        &remote,
    );
    assert_eq!(queued, 1);
    assert!(errors.is_empty());
    assert_eq!(project_state.actions.len(), 1);
    assert_eq!(project_state.seen_events.len(), 3);
    let _ = state_dir;
}

#[test]
fn claim_expiry_requeues_without_two_owners() {
    let mut state = RelayProjectState::default();
    state.actions.insert(
        "comment:x".to_string(),
        PendingAction {
            event_id: "comment:x".to_string(),
            report_id: "CAD-1".to_string(),
            issue_number: 1,
            summary: "action".to_string(),
            state: "claimed".to_string(),
            attempts: 0,
            reason: None,
            claim_owner: Some("dead-process".to_string()),
            claim_until: Some(1),
            updated_at: iso_now(),
        },
    );
    recover_claims(&mut state);
    assert_eq!(state.actions["comment:x"].state, "queued");
    assert!(state.actions["comment:x"].claim_owner.is_none());
}

#[test]
fn unsupported_auth_leaves_report_retrying() {
    let pm_temp = tempfile::tempdir().unwrap();
    let pm = intake_pm(&pm_temp);
    let config = RelayProjectConfig {
        enabled: true,
        repo: "fake/repo".to_string(),
        poll_seconds: 300,
        dispatch: false,
        pm_alias: None,
        actor: None,
    };
    let mut api = MockApi {
        fail_reads: true,
        ..Default::default()
    };
    let mut state = RelayProjectState::default();
    let (_, _, errors) = publish_local_reports(&pm.dir, "cadence", &config, &mut state, &mut api);
    assert!(errors
        .iter()
        .any(|error| error.contains("auth unavailable")));
    let receipt = &state.reports["CAD-1"];
    assert_eq!(receipt.state, "retrying");
    assert!(receipt
        .last_error
        .as_deref()
        .unwrap()
        .contains("auth unavailable"));
}

#[test]
fn config_is_disabled_until_explicit_enable() {
    let (_temp, state_dir) = temp_state();
    let out = configure(
        &state_dir,
        "cadence",
        "favcrm/cadence",
        false,
        300,
        false,
        None,
        None,
    )
    .unwrap();
    assert_eq!(out["enabled"], false);
    assert!(!load_config(&state_dir).unwrap().projects["cadence"].enabled);
}

#[test]
fn receipt_only_ack_is_not_actionable() {
    assert!(!actionable_comment("ack"));
    assert!(!actionable_comment("  /ack  "));
    assert!(!actionable_comment(
        "<!-- cadence-relay:event=x -->\nreceipt"
    ));
    assert!(actionable_comment("please investigate this regression"));
}

#[test]
fn stale_lock_file_does_not_block_and_a_live_holder_does() {
    let (_temp, state_dir) = temp_state();
    fs::write(state_dir.join("intake-relay.lock"), b"dead").unwrap();
    let held = acquire_lock(&state_dir).expect("a leftover lock file is not a holder");
    let blocked = acquire_lock(&state_dir).expect_err("the live holder excludes a second sync");
    assert!(blocked.to_string().contains("already running"));
    drop(held);
    acquire_lock(&state_dir).expect("dropping the holder releases the lock");
}

#[test]
fn detached_holder_blocks_until_it_exits() {
    let (_temp, state_dir) = temp_state();
    let script = state_dir.join("hold.py");
    let lock = state_dir.join("intake-relay.lock");
    fs::write(
        &script,
        format!(
            "import fcntl, os, time, sys\nos.setsid()\nf = open({lock:?}, 'a+')\nfcntl.flock(f.fileno(), fcntl.LOCK_EX | fcntl.LOCK_NB)\nsys.stdout.write('held\\n')\nsys.stdout.flush()\ntime.sleep(60)\n"
        ),
    )
    .unwrap();
    let child = Command::new("python3")
        .arg(&script)
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::null())
        .spawn()
        .unwrap();
    struct Kill(Option<std::process::Child>);
    impl Drop for Kill {
        fn drop(&mut self) {
            if let Some(child) = self.0.as_mut() {
                let _ = child.kill();
                let _ = child.wait();
            }
        }
    }
    let mut child = Kill(Some(child));
    let mut line = String::new();
    std::io::BufRead::read_line(
        &mut std::io::BufReader::new(child.0.as_mut().unwrap().stdout.take().unwrap()),
        &mut line,
    )
    .unwrap();
    assert_eq!(line.trim(), "held");
    let blocked = acquire_lock(&state_dir).expect_err("a live detached holder blocks");
    assert!(blocked.to_string().contains("already running"));
    let held = child.0.take().unwrap();
    drop(Kill(Some(held)));
    acquire_lock(&state_dir).expect("a dead holder must not wedge the consumer");
    assert!(lock.is_file());
}

#[test]
fn truncated_issue_list_does_not_publish() {
    let pm_temp = tempfile::tempdir().unwrap();
    let pm = intake_pm(&pm_temp);
    let config = relay_config();
    let mut api = MockApi {
        force_full_pages: true,
        ..Default::default()
    };
    let mut state = RelayProjectState::default();
    let (published, _, errors) =
        publish_local_reports(&pm.dir, "cadence", &config, &mut state, &mut api);
    assert_eq!(published, 0);
    assert_eq!(api.create_calls, 0);
    assert!(errors.iter().any(|error| error.contains("truncated")));
    assert_eq!(state.reports["CAD-1"].state, "retrying");
    assert!(state.reports["CAD-1"]
        .reason
        .as_deref()
        .unwrap()
        .contains("not attempted"));
}

#[test]
fn comment_failure_does_not_advance_the_cursor() {
    let mut api = MockApi {
        fail_comments: true,
        issues: vec![managed_remote("CAD-9", "2026-09-20T01:02:03Z")],
        ..Default::default()
    };
    let mut project_state = RelayProjectState::default();
    let remote = api.issues.clone();
    let (queued, errors) = ingest_comments(
        &mut api,
        "fake/repo",
        "cadence",
        &relay_config(),
        &mut project_state,
        &remote,
    );
    assert_eq!(queued, 0);
    assert!(errors
        .iter()
        .any(|error| error.contains("comments unavailable")));
    assert!(project_state.cursor.is_none());
    assert!(project_state.actions.is_empty());
}

#[test]
fn comment_poll_passes_the_cursor_as_since() {
    let pm_temp = tempfile::tempdir().unwrap();
    let pm = crate::issue::Pm::init(pm_temp.path()).unwrap();
    let (_temp, state_dir) = temp_state();
    let mut api = MockApi {
        issues: vec![managed_remote("CAD-9", "2026-09-20T01:02:03Z")],
        comments: [(
            4,
            vec![GithubComment {
                id: 8,
                body: "please look at this".to_string(),
                user: None,
                created_at: None,
                updated_at: None,
            }],
        )]
        .into_iter()
        .collect(),
        ..Default::default()
    };
    let mut state = RelayState::default();
    sync_project(
        &pm.dir,
        &state_dir,
        "cadence",
        &relay_config(),
        &mut state,
        &mut api,
        false,
    )
    .unwrap();
    assert_eq!(
        state.projects["cadence"].cursor.as_deref(),
        Some("2026-09-20T01:02:03Z")
    );
    api.saw_since.clear();
    sync_project(
        &pm.dir,
        &state_dir,
        "cadence",
        &relay_config(),
        &mut state,
        &mut api,
        false,
    )
    .unwrap();
    assert!(
        api.saw_since
            .iter()
            .any(|since| since.as_deref() == Some("2026-09-20T01:02:03Z")),
        "second poll since values: {:?}",
        api.saw_since
    );
}

#[test]
fn eviction_drops_the_oldest_event_not_the_lexicographic_first() {
    let mut state = RelayProjectState::default();
    for index in 0..SEEN_EVENT_CAP {
        state.seen_events.push(SeenEvent {
            id: format!("comment:z:{index:04}"),
            at: i64::try_from(index).unwrap(),
        });
    }
    state.remember("comment:a:newest".to_string());
    assert!(state.has_seen("comment:a:newest"));
    assert!(!state.has_seen("comment:z:0000"));
    assert_eq!(state.seen_events.len(), SEEN_EVENT_CAP);
    let stamped = state
        .seen_events
        .iter()
        .find(|event| event.id == "comment:a:newest")
        .unwrap()
        .at;
    assert!(stamped > 1_000_000, "newest stamp was {stamped}");
    let (_temp, state_dir) = temp_state();
    let mut saved = RelayState::default();
    saved.projects.insert("cadence".to_string(), state);
    save_state(&state_dir, &saved).unwrap();
    let loaded = load_state(&state_dir).unwrap();
    let mut project = loaded.projects["cadence"].clone();
    assert_eq!(
        project
            .seen_events
            .iter()
            .find(|event| event.id == "comment:a:newest")
            .map(|event| event.at),
        Some(stamped),
        "a reload must not zero the stamp"
    );
    project.remember("comment:z:extra".to_string());
    assert!(project.has_seen("comment:a:newest"));
    assert!(!project.has_seen("comment:z:0001"));
}

#[test]
fn restart_keeps_a_seen_comment_deduped() {
    let (_temp, state_dir) = temp_state();
    let mut api = MockApi {
        issues: vec![managed_remote("CAD-9", "2026-09-20T01:02:03Z")],
        comments: [(
            4,
            vec![GithubComment {
                id: 8,
                body: "please look at this".to_string(),
                user: None,
                created_at: None,
                updated_at: None,
            }],
        )]
        .into_iter()
        .collect(),
        ..Default::default()
    };
    let remote = api.issues.clone();
    let mut project = RelayProjectState::default();
    let (queued, errors) = ingest_comments(
        &mut api,
        "fake/repo",
        "cadence",
        &relay_config(),
        &mut project,
        &remote,
    );
    assert_eq!(queued, 1);
    assert!(errors.is_empty());
    let mut saved = RelayState::default();
    saved.projects.insert("cadence".to_string(), project);
    save_state(&state_dir, &saved).unwrap();
    let loaded = load_state(&state_dir).unwrap();
    let mut project = loaded.projects["cadence"].clone();
    let (queued, errors) = ingest_comments(
        &mut api,
        "fake/repo",
        "cadence",
        &relay_config(),
        &mut project,
        &remote,
    );
    assert_eq!(queued, 0, "a reloaded comment id must not queue again");
    assert!(errors.is_empty());
    assert_eq!(project.actions.len(), 1);
    assert!(project.has_seen("comment:fake/repo:4:8"));
}

#[test]
fn legacy_seen_event_strings_stay_seen_after_load() {
    let (_temp, state_dir) = temp_state();
    fs::write(
        state_dir.join(STATE_FILE),
        r#"{"schema":1,"projects":{"cadence":{"seen_events":["comment:fake/repo:4:8","comment:fake/repo:4:9"]}}}"#,
    )
    .unwrap();
    let loaded = load_state(&state_dir).unwrap();
    let mut project = loaded.projects["cadence"].clone();
    assert!(project.has_seen("comment:fake/repo:4:8"));
    assert!(project.has_seen("comment:fake/repo:4:9"));
    let mut api = MockApi {
        issues: vec![managed_remote("CAD-9", "2026-09-20T01:02:03Z")],
        comments: [(
            4,
            vec![GithubComment {
                id: 8,
                body: "please look at this".to_string(),
                user: None,
                created_at: None,
                updated_at: None,
            }],
        )]
        .into_iter()
        .collect(),
        ..Default::default()
    };
    let remote = api.issues.clone();
    let (queued, errors) = ingest_comments(
        &mut api,
        "fake/repo",
        "cadence",
        &relay_config(),
        &mut project,
        &remote,
    );
    assert_eq!(queued, 0);
    assert!(errors.is_empty());
    assert!(project.actions.is_empty());
}

fn canonical_pm(used_percent: u64, observed_at: &str) -> Value {
    json!({
        "alias": "cc13-pm",
        "provider": "codex",
        "state": "idle",
        "thread_id": "thread",
        "quota": {
            "provider": "codex",
            "assignee": "cc13-pm",
            "account_id": "acct",
            "thread_id": "thread",
            "state": "available",
            "source": "account/rateLimits/read",
            "observed_at": observed_at,
            "data": {
                "accountId": "acct",
                "rateLimits": {"primary": {"usedPercent": used_percent}}
            }
        }
    })
}

#[test]
fn canonical_quota_allows_only_fresh_headroom() {
    let fresh = time::iso(now());
    assert!(quota_decision(&canonical_pm(10, &fresh)).is_ok());
    let exhausted = quota_decision(&canonical_pm(100, &fresh)).unwrap_err();
    assert!(exhausted.contains("exhausted"), "{exhausted}");
    let stale = quota_decision(&canonical_pm(10, "2020-01-01T00:00:00Z")).unwrap_err();
    assert!(stale.contains("stale"), "{stale}");
    let mut unbound = canonical_pm(10, &fresh);
    unbound["quota"]["assignee"] = json!("someone-else");
    let unbound = quota_decision(&unbound).unwrap_err();
    assert!(unbound.contains("not bound"), "{unbound}");
    let mut bare = canonical_pm(100, &fresh);
    bare["quota"] = json!({"state": "available", "remaining": 0, "used_percent": 100});
    let bare = quota_decision(&bare).unwrap_err();
    assert!(bare.contains("quota unknown"), "{bare}");
    assert!(quota_decision(&json!({"state": "stopped"}))
        .unwrap_err()
        .contains("stopped"));
    assert!(quota_decision(&json!({"state": "idle"}))
        .unwrap_err()
        .contains("quota unknown"));
}

#[test]
fn unknown_or_exhausted_quota_does_not_dispatch() {
    assert!(quota_decision(&json!({"state": "idle"}))
        .unwrap_err()
        .contains("quota unknown"));

    let (_temp, state_dir) = temp_state();
    let config = RelayProjectConfig {
        enabled: true,
        repo: "fake/repo".to_string(),
        poll_seconds: 300,
        dispatch: true,
        pm_alias: Some("cc13-pm".to_string()),
        actor: None,
    };
    let mut relay_state = RelayState::default();
    relay_state
        .projects
        .entry("cadence".to_string())
        .or_default()
        .actions
        .insert(
            "comment:fake:4:8".to_string(),
            PendingAction {
                event_id: "comment:fake:4:8".to_string(),
                report_id: "CAD-9".to_string(),
                issue_number: 4,
                summary: "please look".to_string(),
                state: "queued".to_string(),
                attempts: 0,
                reason: None,
                claim_owner: None,
                claim_until: None,
                updated_at: "2026-09-20T00:00:00Z".to_string(),
            },
        );
    let sent = dispatch_pending(
        &state_dir,
        Path::new("/tmp"),
        "cadence",
        &config,
        &mut relay_state,
        true,
    );
    assert_eq!(sent, 0);
    let action = &relay_state.projects["cadence"].actions["comment:fake:4:8"];
    assert_eq!(action.state, "queued");
    assert!(action.reason.as_deref().unwrap().contains("quota unknown"));
    assert!(action.claim_owner.is_none());
}

#[test]
fn attention_surfaces_quota_blocked_and_retrying_work() {
    let (_temp, state_dir) = temp_state();
    let mut config = RelayConfig::default();
    config.projects.insert(
        "cadence".to_string(),
        RelayProjectConfig {
            enabled: true,
            repo: "fake/repo".to_string(),
            poll_seconds: 300,
            dispatch: true,
            pm_alias: Some("cc13-pm".to_string()),
            actor: None,
        },
    );
    save_config(&state_dir, &config).unwrap();
    let mut state = RelayState::default();
    let project = state.projects.entry("cadence".to_string()).or_default();
    project.reports.insert(
        "CAD-9".to_string(),
        ReportReceipt {
            report_id: "CAD-9".to_string(),
            state: "retrying".to_string(),
            attempts: 1,
            github_number: None,
            github_url: None,
            source_rev: None,
            reason: Some("publication is pending; no blind duplicate was created".to_string()),
            last_error: Some("timed out".to_string()),
            next_retry_at: None,
            updated_at: "2026-09-20T00:00:00Z".to_string(),
        },
    );
    project.actions.insert(
        "comment:fake:4:8".to_string(),
        PendingAction {
            event_id: "comment:fake:4:8".to_string(),
            report_id: "CAD-9".to_string(),
            issue_number: 4,
            summary: "please look".to_string(),
            state: "queued".to_string(),
            attempts: 0,
            reason: Some("quota exhausted".to_string()),
            claim_owner: None,
            claim_until: None,
            updated_at: "2026-09-20T00:00:00Z".to_string(),
        },
    );
    project.actions.insert(
        "comment:fake:4:9".to_string(),
        PendingAction {
            event_id: "comment:fake:4:9".to_string(),
            report_id: "CAD-9".to_string(),
            issue_number: 4,
            summary: "done".to_string(),
            state: "dispatched".to_string(),
            attempts: 1,
            reason: None,
            claim_owner: None,
            claim_until: None,
            updated_at: "2026-09-20T00:00:00Z".to_string(),
        },
    );
    save_state(&state_dir, &state).unwrap();
    let rows = attention(&state_dir, 1_800_000_000);
    assert!(rows.iter().any(|row| {
        row.subject_id == "CAD-9"
            && row.title.contains("retrying")
            && row.owner.as_deref() == Some("cc13-pm")
    }));
    assert!(rows.iter().any(|row| {
        row.subject_id == "comment:fake:4:8" && row.title.contains("quota exhausted")
    }));
    assert!(rows.iter().all(|row| row.subject_id != "comment:fake:4:9"));
}

fn managed_remote(report_id: &str, updated_at: &str) -> GithubIssue {
    GithubIssue {
        number: 4,
        html_url: String::new(),
        title: "report".to_string(),
        body: Some(marker("cadence", report_id)),
        updated_at: Some(updated_at.to_string()),
        labels: vec![GithubLabel {
            name: RELAY_LABEL.to_string(),
        }],
        pull_request: None,
    }
}
