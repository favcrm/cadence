//! CAD-3395: the deliverable HTTP handler must authorize the verified subject,
//! not a caller's display actor or author handle.

use std::io::Read;
use std::process::Command;

use crate::ui::operator::{Caller, Named};
use crate::ui::write_path::projects::post_deliverable_submit;
use tiny_http::{Method, Request};

fn submit(pm: &std::path::Path, state: &std::path::Path, caller: &Caller) -> (u16, String) {
    let mut request: Request = tiny_http::TestRequest::new()
        .with_method(Method::Post)
        .with_body(r#"{"summary":"Submitted work"}"#)
        .into();
    let response = post_deliverable_submit(&mut request, state, pm, "SEC-1", caller);
    let status = response.status_code().0;
    let mut body = String::new();
    response.into_reader().read_to_string(&mut body).unwrap();
    (status, body)
}

#[test]
fn cad3395_deliverable_private_project_uses_verified_subject() {
    let tmp = tempfile::TempDir::new().unwrap();
    let pm = tmp.path().join("pm");
    let state = tmp.path().join("state");
    let issue = pm.join("secret/SEC-1/issue.md");
    std::fs::create_dir_all(issue.parent().unwrap()).unwrap();
    std::fs::create_dir(&state).unwrap();
    for args in [
        vec!["init", "-q"],
        vec!["config", "user.email", "test@example.com"],
        vec!["config", "user.name", "Test"],
    ] {
        assert!(Command::new("git")
            .args(args)
            .current_dir(&pm)
            .status()
            .unwrap()
            .success());
    }
    std::fs::write(pm.join("pm.yaml"), "schema: 1\n").unwrap();
    std::fs::write(
        pm.join("secret/project.yaml"),
        "key: secret\nprefix: SEC\npolicy:\n  version: 1\n  visibility: private\n  members:\n  - users/granted\n",
    )
    .unwrap();
    std::fs::write(
        &issue,
        "---\nid: SEC-1\ntitle: Private work\nstatus: backlog\npriority: P2\ncreated: '2026-01-01T00:00:00Z'\n---\n",
    )
    .unwrap();
    let before = std::fs::read(&issue).unwrap();

    // Both less-trusted spellings resemble the grant; the subject does not.
    let denied = Caller::Named(Named {
        actor: "users/granted".into(),
        author: "granted".into(),
        sub: "not_granted".into(),
        operator: false,
    });
    let (status, body) = submit(&pm, &state, &denied);
    assert_eq!(status, 404, "ungranted subject: {body}");
    assert_eq!(
        std::fs::read(&issue).unwrap(),
        before,
        "refused write mutated the issue"
    );

    // The inverse proves that only the verified subject needs the grant.
    let granted = Caller::Named(Named {
        actor: "Different display actor".into(),
        author: "different_handle".into(),
        sub: "granted".into(),
        operator: false,
    });
    let (status, body) = submit(&pm, &state, &granted);
    assert_eq!(status, 200, "granted subject: {body}");
    let reply: serde_json::Value = serde_json::from_str(&body).unwrap();
    assert_eq!(reply["tracker_only"], true);
    for item in [&reply["issue"], &reply["card"]] {
        assert_eq!(item["id"], "SEC-1");
        assert!(item.get("agents").is_none());
        assert_eq!(item["ready"], false);
    }
    let after = std::fs::read_to_string(&issue).unwrap();
    assert!(
        after.contains("Submitted work"),
        "successful submission was not stored"
    );
}
