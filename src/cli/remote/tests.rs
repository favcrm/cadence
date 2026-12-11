use super::*;

#[test]
fn accept_revise_is_refused_before_any_request_for_a_managed_caller() {
    let target = cadence_agent::remote_cli::RemoteTarget {
        org: "fav-limited".into(),
        endpoint: "https://example.invalid".into(),
        org_id: "org_synthetic".into(),
        identity: Some(cadence_agent::remote_cli::CliIdentityPin {
            subject_id: "usr_agent".into(),
            issuer: "iss_synthetic".into(),
        }),
    };
    let err = refuse_managed(&target, "audit accept-revise").unwrap_err();
    assert!(err.to_string().contains("managed caller"), "{err}");
    assert!(err.to_string().contains("Nothing was sent"), "{err}");
}

/// Through the real hosted call site: the endpoint is unreachable and the
/// credential directory is absent, so a missing gate would answer a
/// transport error instead of the managed-caller refusal.
#[test]
fn hosted_owner_enrollment_is_refused_to_a_managed_caller_before_any_request() {
    let _lock = crate::cli::org::tests::RESOLVE_ENV
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    std::env::set_var("CADENCE_ALIAS", "synthetic-worker");
    let target = || cadence_agent::remote_cli::RemoteTarget {
        org: "acme".into(),
        endpoint: "https://127.0.0.1:1".into(),
        org_id: "ws_synthetic".into(),
        identity: None,
    };
    let enroll = || Commands::Connection {
        action: ConnectionAction::Enroll {
            provider: "google_search_console".into(),
            scopes: Vec::new(),
            shape: None,
            agent: None,
            no_open: true,
        },
    };
    let out = [
        run(
            target(),
            Commands::Connection {
                action: ConnectionAction::Providers,
            },
            1,
            None,
            Some("connection providers".into()),
        ),
        run(
            target(),
            Commands::Connection {
                action: ConnectionAction::Ls,
            },
            1,
            None,
            Some("connection ls".into()),
        ),
        run(
            target(),
            enroll(),
            1,
            None,
            Some("connection enroll".into()),
        ),
    ];
    std::env::remove_var("CADENCE_ALIAS");
    for result in out {
        let err = result.unwrap_err();
        assert!(err.to_string().contains("managed caller"), "{err}");
        assert!(err.to_string().contains("Nothing was sent"), "{err}");
    }
}

// CAD-2165: the managed refusal for owner-class settings names the reason
// and refuses before any request, including `master resume`.
#[test]
fn hosted_settings_is_refused_to_a_managed_caller_before_any_request() {
    let _lock = crate::cli::org::tests::RESOLVE_ENV
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    std::env::set_var("CADENCE_ALIAS", "synthetic-worker");
    let target = || cadence_agent::remote_cli::RemoteTarget {
        org: "acme".into(),
        endpoint: "https://127.0.0.1:1".into(),
        org_id: "ws_synthetic".into(),
        identity: None,
    };
    let out = [
        run(
            target(),
            Commands::Settings {
                action: settings::SettingsAction::Agents {
                    grant: None,
                    action: settings::AgentsAction::Show,
                },
            },
            1,
            None,
            Some("settings agents show".into()),
        ),
        run(
            target(),
            Commands::Master {
                action: MasterAction::Resume { grant: None },
            },
            1,
            None,
            Some("master resume".into()),
        ),
    ];
    std::env::remove_var("CADENCE_ALIAS");
    for result in out {
        let error = result.unwrap_err();
        assert!(error.to_string().contains("managed caller"), "{error}");
        assert!(error.to_string().contains("never delegated"), "{error}");
    }
}

#[test]
fn hosted_finish_refuses_through_remote_dispatch_without_tracker_access() {
    use cadence_agent::issue::cli::IssueAction;
    use cadence_ops::local_assignment::{CoordHttp, Coordinator, Reply};
    use std::{cell::Cell, os::unix::fs::PermissionsExt, rc::Rc};

    struct FakeRemote(Rc<Cell<usize>>);
    impl CoordHttp for FakeRemote {
        fn send(&mut self, _: &str, _: &str, _: Option<&Value>) -> Result<Reply> {
            self.0.set(self.0.get() + 1);
            Err(Error::rejected("unexpected remote call"))
        }
    }
    let dir = tempfile::tempdir().unwrap();
    std::fs::set_permissions(dir.path(), std::fs::Permissions::from_mode(0o700)).unwrap();
    let calls = Rc::new(Cell::new(0));
    let coordinator = Coordinator::new(
        FakeRemote(calls.clone()),
        "ws_synthetic".into(),
        dir.path().to_path_buf(),
    )
    .unwrap();
    let tracker = dir.path().join("local-tracker");
    let command = Commands::Issue {
        action: IssueAction::Finish {
            id: Some("CAD-42".into()),
            worktree: None,
            force: false,
            keep_branch: false,
            remote: false,
            merged: false,
            project: None,
            dry_run: false,
            json: false,
        },
    };
    let target = RemoteTarget {
        org: "synthetic".into(),
        endpoint: "https://synthetic.cadencecloud.app".into(),
        org_id: "ws_synthetic".into(),
        identity: None,
    };
    let error = run_with_finish(
        target,
        command,
        1,
        Some(tracker.clone()),
        Some("issue finish".into()),
        |_, issue, worktree, state| {
            cadence_ops::local_assignment::finish_guidance::release(
                &coordinator,
                issue,
                worktree,
                state.unwrap(),
            )
        },
        eprint_line,
    )
    .unwrap_err();
    assert_eq!(error.kind(), "rejected");
    assert!(error.to_string().contains("cannot be confirmed"), "{error}");
    assert!(!error.to_string().contains("reconcile"), "{error}");
    assert_eq!(calls.get(), 0, "no remote tracker call");
    assert!(!tracker.exists(), "no local tracker operation");
}
