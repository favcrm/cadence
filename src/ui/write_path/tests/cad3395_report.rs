//! CAD-3395: report routing must authorize the actual destination before filing.

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

use tiny_http::{Method, Request, TestRequest};

use crate::issue::{write as issue_write, Pm};
use crate::ui::operator::{Caller, Named};
use crate::ui::write_path::projects::post_report;

fn issues(dir: &Path) -> BTreeSet<PathBuf> {
    fn visit(dir: &Path, found: &mut BTreeSet<PathBuf>) {
        for entry in std::fs::read_dir(dir).unwrap() {
            let path = entry.unwrap().path();
            if path.is_dir() {
                visit(&path, found);
            } else if path.file_name().is_some_and(|name| name == "issue.md") {
                found.insert(path);
            }
        }
    }
    let mut found = BTreeSet::new();
    visit(dir, &mut found);
    found
}

fn file_report(pm: &Path, state: &Path, caller: &Caller, kind: &str, project: &str) -> u16 {
    let body = match (kind, project) {
        ("feedback", "public") => {
            r#"{"kind":"feedback","project":"public","title":"CAD3395 feedback acceptance","body":"Synthetic report details","priority":"P2"}"#
        }
        ("bug", "public") => {
            r#"{"kind":"bug","project":"public","title":"CAD3395 bug acceptance","body":"Synthetic report details","priority":"P2"}"#
        }
        ("question", "public") => {
            r#"{"kind":"question","project":"public","title":"CAD3395 question acceptance","body":"Synthetic report details","priority":"P2"}"#
        }
        ("idea", "secret") => {
            r#"{"kind":"idea","project":"secret","title":"CAD3395 private idea acceptance","body":"Synthetic report details","priority":"P2"}"#
        }
        ("idea", "public") => {
            r#"{"kind":"idea","project":"public","title":"CAD3395 public idea acceptance","body":"Synthetic report details","priority":"P2"}"#
        }
        _ => panic!("unexpected report fixture"),
    };
    let mut request: Request = TestRequest::new()
        .with_method(Method::Post)
        .with_path("/api/reports")
        .with_body(body)
        .into();
    post_report(&mut request, state, pm, caller).status_code().0
}

#[test]
fn cad3395_report_checks_destination_before_any_issue_is_written() {
    let root = tempfile::TempDir::new().unwrap();
    let pm_dir = root.path().join("pm");
    let notes = root.path().join("notes");
    let state = root.path().join("state");
    std::fs::create_dir_all(&pm_dir).unwrap();
    std::fs::create_dir(&notes).unwrap();
    std::fs::create_dir(&state).unwrap();
    std::fs::write(
        pm_dir.join("pm.yaml"),
        format!("schema: 1\nnotes_dir: '{}'\n", notes.display()),
    )
    .unwrap();
    let pm = Pm::init(&pm_dir).unwrap();
    for (key, prefix) in [("cadence", "CAD"), ("secret", "SEC"), ("public", "PUB")] {
        issue_write::project_add(&pm, key, prefix, &[], &[], &[], None).unwrap();
    }
    for (key, prefix) in [("cadence", "CAD"), ("secret", "SEC")] {
        std::fs::write(
            pm_dir.join(key).join("project.yaml"),
            format!("key: {key}\nprefix: {prefix}\npolicy:\n  version: 1\n  visibility: private\n  members:\n  - users/allowed\n"),
        )
        .unwrap();
    }
    // The display actor and handle match the grant; only the verified sub
    // determines this caller's project access.
    let stranger = Caller::Named(Named {
        actor: "allowed".into(),
        author: "allowed".into(),
        sub: "stranger".into(),
        operator: false,
    });
    let before = issues(&pm_dir);
    for kind in ["feedback", "bug", "question"] {
        assert_eq!(
            file_report(&pm_dir, &state, &stranger, kind, "public"),
            404,
            "{kind} must authorize its cadence destination"
        );
        assert_eq!(issues(&pm_dir), before, "{kind} committed despite refusal");
    }
    assert_eq!(
        file_report(&pm_dir, &state, &stranger, "idea", "secret"),
        404
    );
    assert_eq!(
        issues(&pm_dir),
        before,
        "private idea committed despite refusal"
    );

    assert_eq!(
        file_report(&pm_dir, &state, &stranger, "idea", "public"),
        201
    );
    let after = issues(&pm_dir);
    assert_eq!(after.len(), before.len() + 1, "public idea was not filed");
    assert!(after
        .difference(&before)
        .next()
        .unwrap()
        .starts_with(pm_dir.join("public")));
}
