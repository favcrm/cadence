use std::cell::RefCell;
use std::path::Path;
use std::process::Command;

use serde_json::json;

#[test]
fn status_post_requires_a_supported_github_origin() {
    const CHILD: &str = "CAD2935_ORIGIN_BOUNDARY_CHILD";
    const DONE: &str = "CAD2935_ORIGIN_BOUNDARY_EXERCISED";
    const TEST: &str = "cli::job::verdict::tests::status_post_requires_a_supported_github_origin";

    if std::env::var_os(CHILD).is_none() {
        let home = tempfile::tempdir().unwrap();
        let mut command = Command::new(std::env::current_exe().unwrap());
        command
            .args(["--exact", TEST, "--nocapture", "--test-threads=1"])
            .env_clear()
            .env(CHILD, "1")
            .env("HOME", home.path())
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .env("PATH", "/usr/bin:/bin")
            .current_dir(home.path())
            .stdin(std::process::Stdio::null());
        let output = cadence_agent::reaper::output(&mut command).unwrap();
        assert!(
            output.status.success(),
            "child failed: stdout={} stderr={}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        );
        assert!(
            String::from_utf8_lossy(&output.stdout).contains(DONE),
            "exact child acceptance did not execute"
        );
        return;
    }

    let checkout = tempfile::tempdir().unwrap();
    let repo = checkout.path();
    let git = |args: &[&str]| {
        let output = Command::new("git")
            .current_dir(repo)
            .args(args)
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "git command failed: {}",
            String::from_utf8_lossy(&output.stderr)
        );
    };
    git(&["init", "--quiet"]);
    git(&[
        "remote",
        "add",
        "origin",
        "http://github.com/example/widgets",
    ]);

    let job = json!({"repo": repo});
    let task = json!({"id": "task-1", "branch": "topic"});
    let sha = "0123456789abcdef0123456789abcdef01234567";
    let secret = "fixture-secret";
    let origins = [
        "http://github.com/example/widgets",
        "http://fixture-user:fixture-secret@github.com/example/widgets",
        "https://github.com:443/../fixture-repo",
        "https://github.com:443/fixture-owner/.",
        "https://fixture-user?fixture-secret@github.com/fixture-owner/fixture-repo",
        "https://fixture-user@fixture.invalid@github.com/fixture-owner/fixture-repo",
        "ssh://user%2f@github.com/example/widgets",
        "ssh://a%40b@github.com/example/widgets",
    ];
    for origin in origins {
        git(&["remote", "set-url", "origin", origin]);
        assert_eq!(cadence_ops::audit::origin_slug(repo), None);
        let refused = super::verdict_status_post(
            &job,
            &task,
            sha,
            "pass",
            2,
            Some(42),
            |_: &Path, _: &[String]| -> Result<String, String> {
                panic!("unsupported origin must not reach gh")
            },
        );
        assert_eq!(refused["posted"], false);
        let reason = refused["reason"].as_str().unwrap();
        assert!(reason.contains("origin"));
        assert!(reason.contains("not"));
        assert!(reason.contains("GitHub"));
        assert!(!reason.contains("fixture-user"));
        assert!(!reason.contains(origin));
        assert!(!reason.contains(secret));
        assert!(!reason.contains("example/widgets"));
    }

    assert_eq!(
        cadence_core::github::origin_slug("ssh://g%69t@github.com/example/widgets.git"),
        Some("example/widgets")
    );

    git(&[
        "remote",
        "set-url",
        "origin",
        "git@github.com:Example/Widgets.git",
    ]);
    assert_eq!(
        cadence_ops::audit::origin_slug(repo).as_deref(),
        Some("Example/Widgets")
    );
    let calls = RefCell::new(Vec::<Vec<String>>::new());
    let posted = super::verdict_status_post(
        &job,
        &task,
        sha,
        "pass",
        2,
        Some(42),
        |cwd: &Path, args: &[String]| -> Result<String, String> {
            assert_eq!(cwd, repo);
            let mut calls = calls.borrow_mut();
            calls.push(args.to_vec());
            match calls.len() {
                1 => Ok(format!(r#"{{"number":42,"headRefOid":"{sha}"}}"#)),
                2 => Ok(String::new()),
                _ => panic!("unexpected gh invocation: {args:?}"),
            }
        },
    );
    assert_eq!(posted, json!({"posted": true, "pr": 42, "sha": sha}));
    assert_eq!(
        calls.into_inner(),
        vec![
            vec![
                "pr".to_string(),
                "view".to_string(),
                "42".to_string(),
                "--repo".to_string(),
                "Example/Widgets".to_string(),
                "--json".to_string(),
                "number,headRefOid".to_string(),
            ],
            vec![
                "api".to_string(),
                "--method".to_string(),
                "POST".to_string(),
                format!("repos/Example/Widgets/statuses/{sha}"),
                "-f".to_string(),
                "context=qa-verdict".to_string(),
                "-f".to_string(),
                "state=success".to_string(),
                "-f".to_string(),
                "description=pass — task-1 r2".to_string(),
            ],
        ]
    );
    println!("{DONE}");
}
