use super::{CoordHttp, Coordinator, Reply, Result, VERSION};
use serde_json::{json, Value};
use std::fs;
use std::os::unix::fs::PermissionsExt;

const ID: &str = "hla_00000000-0000-4000-8000-000000000001";
const CLAIM: &str = "hlc_00000000-0000-4000-8000-000000000002";
const PROFILE: &str = "ap_00000000-0000-4000-8000-000000000003";
const ARTIFACT: &str = "hosted:brief--art-123-v1.md";

struct Flow {
    row: Option<Value>,
    posts: usize,
    lose_claim: bool,
    malformed_report: bool,
    lose_create: bool,
    create_key: Option<String>,
}

impl CoordHttp for Flow {
    fn send(&mut self, method: &str, path: &str, body: Option<&Value>) -> Result<Reply> {
        if method == "GET" {
            let rows: Vec<Value> = self
                .row
                .iter()
                .filter(|row| path.contains(&format!("state={}", row["state"].as_str().unwrap())))
                .cloned()
                .collect();
            return Ok(Reply {
                status: 200,
                body: json!({"version": VERSION, "assignments": rows}),
            });
        }
        let request = body.unwrap();
        self.posts += 1;
        if path.ends_with("/local-assignments") {
            assert_eq!(request["work_kind"], "business");
            assert_eq!(request["issue_id"], "QA-3");
            assert_eq!(request["target"], "usr_test");
            let key = request["idempotency_key"].as_str().unwrap().to_string();
            if let Some(previous) = &self.create_key {
                assert_eq!(previous, &key);
            }
            self.create_key = Some(key);
            let row = json!({"version":VERSION,"assignment_id":ID,"organization_id":"ws_test",
                "issue_id":"QA-3","action":"start","execution":"local","state":"queued",
                "generation":1,"claim_id":null,"target":"usr_test","created_by_subject_id":"usr_test",
                "client_agent_id":null,"guidance":null,"reported_head_sha":null,"text":null,"kind":"business"});
            self.row = Some(row.clone());
            if self.lose_create {
                self.lose_create = false;
                return Err(super::Error::unknown("create response lost"));
            }
            return Ok(Reply {
                status: 201,
                body: row,
            });
        }
        let row = self.row.as_mut().unwrap();
        if path.ends_with("/claim") {
            assert_eq!(request["work_kind"], "business");
            assert_eq!(request["profile_id"], PROFILE);
            assert!(request["session_key"].as_str().is_some());
            row["state"] = json!("running");
            row["claim_id"] = json!(CLAIM);
            row["client_agent_id"] = request["client_agent_id"].clone();
            row["profile_id"] = json!(PROFILE);
            row["session_key"] = request["session_key"].clone();
            let mut receipt = row.clone();
            receipt["references"] = json!({"issue_id":"QA-3"});
            if self.lose_claim {
                self.lose_claim = false;
                return Err(super::Error::unknown("claim response lost"));
            }
            return Ok(Reply {
                status: 200,
                body: receipt,
            });
        }
        assert!(path.ends_with("/report"));
        assert_eq!(request["claim_id"], CLAIM);
        assert_eq!(request["expected_generation"], 1);
        assert_eq!(request["work_kind"], "business");
        assert_eq!(
            request["deliverable"],
            json!({"type":"artifact", "ref":ARTIFACT})
        );
        assert!(request.get("reported_head_sha").is_none());
        row["state"] = json!("result");
        row["text"] = request["text"].clone();
        row["deliverable"] = request["deliverable"].clone();
        if self.malformed_report {
            row["issue_id"] = json!("QA-4");
        }
        Ok(Reply {
            status: 200,
            body: row.clone(),
        })
    }
}

#[test]
fn repo_free_business_claim_and_artifact_result() {
    let state = tempfile::tempdir().unwrap();
    fs::set_permissions(state.path(), fs::Permissions::from_mode(0o700)).unwrap();
    let mut coord = Coordinator::new(
        Flow {
            row: None,
            posts: 0,
            lose_claim: false,
            malformed_report: false,
            lose_create: false,
            create_key: None,
        },
        "ws_test".into(),
        state.path().into(),
    )
    .unwrap();
    coord.subject_id = Some("usr_test".into());
    let receipt = coord.start_repo_free("QA-3", PROFILE, "business").unwrap();
    assert_eq!(receipt["assignment_id"], ID);
    assert_eq!(receipt["claim_id"], CLAIM);
    assert_eq!(receipt["state"], "running");
    assert!(receipt.get("worktree").is_none());
    assert!(receipt.get("head").is_none());
    let result = coord
        .report_with_artifact(
            ID,
            "result",
            None,
            None,
            Some(ARTIFACT),
            |issue, reference| {
                assert_eq!((issue, reference), ("QA-3", ARTIFACT));
                Ok(())
            },
        )
        .unwrap();
    assert_eq!(result["state"], "result");
    assert_eq!(result["deliverable"]["ref"], ARTIFACT);
    assert_eq!(coord.http.posts, 3);
}

#[test]
fn discovers_queued_row_and_recovers_lost_claim_response() {
    let state = tempfile::tempdir().unwrap();
    fs::set_permissions(state.path(), fs::Permissions::from_mode(0o700)).unwrap();
    let row = json!({"version":VERSION,"assignment_id":ID,"organization_id":"ws_test",
        "issue_id":"QA-3","action":"start","execution":"local","state":"queued",
        "generation":1,"claim_id":null,"target":"usr_test","created_by_subject_id":"usr_test",
        "client_agent_id":null,"guidance":null,"reported_head_sha":null,"text":null,"kind":"business"});
    let mut coord = Coordinator::new(
        Flow {
            row: Some(row),
            posts: 0,
            lose_claim: true,
            malformed_report: false,
            lose_create: false,
            create_key: None,
        },
        "ws_test".into(),
        state.path().into(),
    )
    .unwrap();
    coord.subject_id = Some("usr_test".into());
    assert!(coord.start_repo_free("QA-3", PROFILE, "business").is_err());
    let receipt = coord.start_repo_free("QA-3", PROFILE, "business").unwrap();
    assert_eq!(receipt["claim_id"], CLAIM);
    assert_eq!(coord.http.posts, 1);
    let absent = coord.report_with_artifact(ID, "result", None, None, Some(ARTIFACT), |_, _| {
        Err(super::Error::rejected("artifact not found"))
    });
    assert!(absent.is_err());
    assert_eq!(coord.http.posts, 1);
    coord.http.malformed_report = true;
    let invalid =
        coord.report_with_artifact(ID, "result", None, None, Some(ARTIFACT), |_, _| Ok(()));
    assert!(invalid.is_err());
}

#[test]
fn lost_create_replays_the_same_operation() {
    let state = tempfile::tempdir().unwrap();
    fs::set_permissions(state.path(), fs::Permissions::from_mode(0o700)).unwrap();
    let mut coord = Coordinator::new(
        Flow {
            row: None,
            posts: 0,
            lose_claim: false,
            malformed_report: false,
            lose_create: true,
            create_key: None,
        },
        "ws_test".into(),
        state.path().into(),
    )
    .unwrap();
    coord.subject_id = Some("usr_test".into());
    assert!(coord.start_repo_free("QA-3", PROFILE, "business").is_err());
    let receipt = coord.start_repo_free("QA-3", PROFILE, "business").unwrap();
    assert_eq!(receipt["claim_id"], CLAIM);
    assert_eq!(coord.http.posts, 3);
}
