use super::{CoordHttp, Coordinator, Reply, Result, VERSION};
use serde_json::{json, Value};
use std::fs;
use std::os::unix::fs::PermissionsExt;

struct WrongWorkKind {
    echoed_kind: Option<&'static str>,
    creates: usize,
}

impl CoordHttp for WrongWorkKind {
    fn send(&mut self, method: &str, path: &str, body: Option<&Value>) -> Result<Reply> {
        match method {
            "GET" => Ok(Reply {
                status: 200,
                body: json!({"version": VERSION, "assignments": []}),
            }),
            "POST" if path.ends_with("/local-assignments") => {
                self.creates += 1;
                let request = body.expect("assignment create needs a request");
                assert_eq!(request["issue_id"], "QA-3");
                assert_eq!(request["target"], "usr_test");
                assert_eq!(request["work_kind"], "business");
                let mut assignment = json!({
                    "version": VERSION,
                    "assignment_id": "hla_00000000-0000-4000-8000-000000000001",
                    "organization_id": "ws_test",
                    "issue_id": "QA-3",
                    "action": "start",
                    "execution": "local",
                    "state": "queued",
                    "generation": 1,
                    "claim_id": null,
                    "target": "usr_test",
                    "created_by_subject_id": "usr_test",
                    "client_agent_id": null,
                    "guidance": null,
                    "reported_head_sha": null,
                    "text": null
                });
                if let Some(kind) = self.echoed_kind {
                    assignment["kind"] = json!(kind);
                }
                Ok(Reply {
                    status: 201,
                    body: assignment,
                })
            }
            _ => panic!("the wrong work kind must not reach {method} {path}"),
        }
    }
}

#[test]
fn explicit_repo_free_start_never_claims_a_different_work_kind() {
    for echoed_kind in [None, Some("dev"), Some("manual")] {
        let state = tempfile::tempdir().unwrap();
        fs::set_permissions(state.path(), fs::Permissions::from_mode(0o700)).unwrap();
        let peer = WrongWorkKind {
            echoed_kind,
            creates: 0,
        };
        let mut coord = Coordinator::new(peer, "ws_test".into(), state.path().into()).unwrap();
        coord.subject_id = Some("usr_test".into());

        let outcome = coord.start_repo_free(
            "QA-3",
            "ap_00000000-0000-4000-8000-000000000599",
            "business",
        );
        assert!(
            outcome.is_err(),
            "a {echoed_kind:?} response produced {outcome:?}"
        );
        assert_eq!(coord.http.creates, 1, "no retry as a different kind");
    }
}

#[test]
fn a_matching_profile_does_not_grant_custody_of_another_repo_free_session() {
    const PROFILE: &str = "ap_00000000-0000-4000-8000-000000000599";

    struct OtherSession;

    impl CoordHttp for OtherSession {
        fn send(&mut self, method: &str, path: &str, _body: Option<&Value>) -> Result<Reply> {
            assert_eq!(method, "GET", "the foreign claim must not be mutated");
            let assignments = if path.ends_with("?state=running") {
                json!([{
                    "version": VERSION,
                    "assignment_id": "hla_00000000-0000-4000-8000-000000000001",
                    "organization_id": "ws_test",
                    "issue_id": "QA-3",
                    "action": "start",
                    "execution": "local",
                    "state": "running",
                    "generation": 1,
                    "claim_id": "hlc_00000000-0000-4000-8000-000000000002",
                    "target": "usr_test",
                    "created_by_subject_id": "usr_test",
                    "client_agent_id": super::session_client_agent_id(PROFILE),
                    "profile_id": PROFILE,
                    "session_key": "00000000-0000-4000-8000-000000000003",
                    "kind": "business",
                    "guidance": null,
                    "reported_head_sha": null,
                    "text": null
                }])
            } else {
                json!([])
            };
            Ok(Reply {
                status: 200,
                body: json!({"version": VERSION, "assignments": assignments}),
            })
        }
    }

    let state = tempfile::tempdir().unwrap();
    fs::set_permissions(state.path(), fs::Permissions::from_mode(0o700)).unwrap();
    let mut coord = Coordinator::new(OtherSession, "ws_test".into(), state.path().into()).unwrap();
    coord.subject_id = Some("usr_test".into());

    assert!(coord.start_repo_free("QA-3", PROFILE, "business").is_err());
}
