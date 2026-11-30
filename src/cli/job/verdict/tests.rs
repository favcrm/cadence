use std::cell::RefCell;
use std::path::Path;
use std::process::Command;

use serde_json::json;

#[test]
fn status_post_requires_a_supported_github_origin() {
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
        assert!(!reason.contains(origin));
        assert!(!reason.contains(secret));
        assert!(!reason.contains("example/widgets"));
    }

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
}
