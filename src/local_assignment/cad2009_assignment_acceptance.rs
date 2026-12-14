use super::*;
use std::io::{BufRead, BufReader};
use std::net::{Shutdown, TcpListener, TcpStream};
use std::os::fd::AsRawFd;
use std::os::unix::net::UnixStream;
use std::sync::{Arc, Mutex};

const ORG: &str = "ws_synthetic";
const ID: &str = "hla_00000000-0000-4000-8000-000000000001";
const CLAIM: &str = "hlc_00000000-0000-4000-8000-000000000002";
const SHA: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
const TEXT: &str = "Independent synthetic result";

#[derive(Clone, Copy, Debug)]
enum Mutation {
    Report,
    Reassign,
    Cancel,
}
#[derive(Clone, Copy, Debug)]
enum Answer {
    Lost,
    Unauthorized,
    Forbidden,
    ReloadUnavailable,
    InvalidJson,
    Truncated,
}

fn original() -> Value {
    json!({
        "version": VERSION, "assignment_id": ID, "organization_id": ORG,
        "issue_id": "SYN-1", "action": "dispatch", "execution": "local",
        "state": "running", "generation": 1, "claim_id": CLAIM,
        "target": "user_target", "created_by_subject_id": "user_caller",
        "client_agent_id": "local_selected_actor", "guidance": null,
        "reported_head_sha": null, "text": null
    })
}

fn committed(mutation: Mutation) -> Value {
    let mut value = original();
    match mutation {
        Mutation::Report => {
            value["state"] = json!("result");
            value["text"] = json!(TEXT);
            value["reported_head_sha"] = json!(SHA);
        }
        Mutation::Reassign | Mutation::Cancel => {
            value["generation"] = json!(2);
            value["claim_id"] = Value::Null;
            value["client_agent_id"] = Value::Null;
            value["state"] = json!(if matches!(mutation, Mutation::Cancel) {
                "cancelled"
            } else {
                "queued"
            });
            if matches!(mutation, Mutation::Reassign) {
                value["target"] = json!("user_next");
            }
        }
    }
    value
}

#[derive(Debug)]
struct Request {
    method: String,
    path: String,
    body: Vec<u8>,
}

fn request(stream: &TcpStream) -> Request {
    stream
        .set_read_timeout(Some(Duration::from_secs(2)))
        .unwrap();
    stream
        .set_write_timeout(Some(Duration::from_secs(2)))
        .unwrap();
    let mut reader = BufReader::new(stream);
    let mut line = String::new();
    reader.read_line(&mut line).unwrap();
    let fields: Vec<_> = line.split_whitespace().collect();
    assert_eq!(fields.len(), 3, "invalid synthetic request line");
    let method = fields[0].to_owned();
    let path = fields[1].to_owned();
    let mut length = 0;
    let mut header_bytes = line.len();
    loop {
        line.clear();
        assert_ne!(
            reader.read_line(&mut line).unwrap(),
            0,
            "incomplete HTTP headers"
        );
        header_bytes += line.len();
        assert!(header_bytes <= 16_384, "unbounded HTTP headers");
        if line == "\r\n" {
            break;
        }
        let (name, value) = line.split_once(':').expect("HTTP header");
        if name.eq_ignore_ascii_case("content-length") {
            length = value.trim().parse::<usize>().unwrap();
        }
        assert!(
            !name.eq_ignore_ascii_case("transfer-encoding"),
            "fixture expects ureq's finite JSON body"
        );
    }
    assert!(length <= 8192, "producer request body bound");
    let mut body = vec![0; length];
    reader.read_exact(&mut body).unwrap();
    Request { method, path, body }
}

fn response(mut stream: &TcpStream, status: u16, body: &[u8], length: usize) {
    write!(stream, "HTTP/1.1 {status} Synthetic\r\nContent-Type: application/json\r\nContent-Length: {length}\r\nConnection: close\r\n\r\n").unwrap();
    stream.write_all(body).unwrap();
    stream.flush().unwrap();
}

fn verify_mutation(request: &Request, mutation: Mutation) {
    assert_eq!(request.method, "POST");
    let suffix = if matches!(mutation, Mutation::Report) {
        "report"
    } else {
        "reassign"
    };
    assert_eq!(
        request.path,
        format!("{}/{ID}/{suffix}", assignment_prefix(ORG))
    );
    let body: Value = serde_json::from_slice(&request.body).unwrap();
    // Exact current producer keys, not a source-text or error-echo check.
    let expected = match mutation {
        Mutation::Report => json!({"version": VERSION, "organization_id": ORG,
                "expected_generation": 1, "claim_id": CLAIM, "state": "result",
                "text": TEXT, "reported_head_sha": SHA}),
        Mutation::Reassign | Mutation::Cancel => {
            let operation = body["operation_id"].as_str().expect("durable operation id");
            assert!(!operation.is_empty() && operation.encode_utf16().count() <= 120);
            let mut expected = json!({"version": VERSION, "organization_id": ORG,
                    "expected_generation": 1, "operation_id": operation});
            if matches!(mutation, Mutation::Cancel) {
                expected["cancel"] = json!(true);
            } else {
                expected["target"] = json!("user_next");
            }
            expected
        }
    };
    assert_eq!(body, expected);
}

struct Fixture {
    endpoint: String,
    done: UnixStream,
    worker: std::thread::JoinHandle<(usize, usize)>,
}

impl Fixture {
    fn start(mutation: Mutation, answer: Answer, read_only: bool) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        listener.set_nonblocking(true).unwrap();
        let endpoint = format!("http://{}", listener.local_addr().unwrap());
        let (done, completion) = UnixStream::pair().unwrap();
        let worker = std::thread::spawn(move || {
            let deadline = Instant::now() + Duration::from_secs(30);
            let mut posts = 0;
            let mut gets = 0;
            let mut state = original();
            loop {
                let remaining = deadline.saturating_duration_since(Instant::now());
                assert!(
                    !remaining.is_zero(),
                    "client did not complete bounded fixture work"
                );
                let mut fds = [
                    libc::pollfd {
                        fd: listener.as_raw_fd(),
                        events: libc::POLLIN,
                        revents: 0,
                    },
                    libc::pollfd {
                        fd: completion.as_raw_fd(),
                        events: libc::POLLIN,
                        revents: 0,
                    },
                ];
                // SAFETY: both descriptors are live and the array is writable for poll.
                let ready = unsafe {
                    libc::poll(
                        fds.as_mut_ptr(),
                        2,
                        remaining.as_millis().clamp(1, i32::MAX as u128) as i32,
                    )
                };
                if ready < 0 {
                    assert_eq!(
                        std::io::Error::last_os_error().kind(),
                        std::io::ErrorKind::Interrupted
                    );
                    continue;
                }
                assert!(ready > 0, "fixture deadline elapsed");
                // Drain queued requests before honoring completion: a replay is not hidden
                // by a racing client return. Every connection closes; there is no pool race.
                if fds[0].revents & libc::POLLIN != 0 {
                    let (stream, _) = listener.accept().unwrap();
                    let req = request(&stream);
                    assert!(posts + gets < 8, "automatic replay exceeded fixture budget");
                    if req.method == "POST" {
                        posts += 1;
                        verify_mutation(&req, mutation);
                        // The independent synthetic producer commits before choosing its
                        // response. GET below reads this state, not the submitted JSON.
                        state = committed(mutation);
                        match answer {
                            Answer::Lost => {}
                            Answer::Unauthorized => {
                                response(&stream, 401, br#"{"ok":false,"code":"unauthorized"}"#, 34)
                            }
                            Answer::Forbidden => {
                                let bytes = br#"{"ok":false,"code":"forbidden"}"#;
                                response(&stream, 403, bytes, bytes.len());
                            }
                            Answer::ReloadUnavailable => {
                                let bytes = br#"{"ok":false,"code":"capability_unavailable"}"#;
                                response(&stream, 503, bytes, bytes.len());
                            }
                            Answer::InvalidJson => response(&stream, 200, b"{", 1),
                            Answer::Truncated => response(&stream, 200, b"{", 100),
                        }
                    } else {
                        gets += 1;
                        assert_eq!(req.method, "GET");
                        assert_eq!(req.path, assignment_prefix(ORG));
                        assert!(req.body.is_empty());
                        if read_only {
                            let bytes = br#"{"ok":false,"code":"unauthorized"}"#;
                            response(&stream, 401, bytes, bytes.len());
                        } else {
                            let bytes = serde_json::to_vec(
                                &json!({"version": VERSION, "assignments": [state.clone()]}),
                            )
                            .unwrap();
                            response(&stream, 200, &bytes, bytes.len());
                        }
                    }
                    stream.shutdown(Shutdown::Both).unwrap();
                } else if fds[1].revents & (libc::POLLIN | libc::POLLHUP) != 0 {
                    return (posts, gets);
                } else {
                    panic!("unexpected fixture poll events");
                }
            }
        });
        Self {
            endpoint,
            done,
            worker,
        }
    }

    fn finish(mut self) -> (usize, usize) {
        self.done.write_all(b"done").unwrap();
        self.worker.join().expect("bounded synthetic producer")
    }
}

struct ObservedHttp {
    inner: http::BoardHttp,
    calls: Arc<Mutex<Vec<String>>>,
}
impl CoordHttp for ObservedHttp {
    fn send(&mut self, method: &str, path: &str, body: Option<&Value>) -> Result<Reply> {
        self.calls.lock().unwrap().push(method.to_owned());
        self.inner.send(method, path, body)
    }
}

fn coordinator(
    endpoint: &str,
    dir: &Path,
    bearer: String,
) -> (Coordinator<ObservedHttp>, Arc<Mutex<Vec<String>>>) {
    fs::set_permissions(dir, fs::Permissions::from_mode(0o700)).unwrap();
    let calls = Arc::new(Mutex::new(Vec::new()));
    let http = http::BoardHttp::from_parts(
        endpoint.to_owned(),
        ORG.to_owned(),
        bearer,
        dir.to_path_buf(),
        Some("user_target".into()),
        Some("https://issuer.board.localhost".into()),
    );
    let coord = Coordinator::open(
        ObservedHttp {
            inner: http,
            calls: calls.clone(),
        },
        ORG.to_owned(),
        dir.to_path_buf(),
        Some("user_target".into()),
        Some("https://issuer.board.localhost".into()),
        endpoint.to_owned(),
    )
    .unwrap();
    let assignment = parse_assignment(&original()).unwrap();
    coord.remember_discovered(&assignment).unwrap();
    coord.reserve_kickoff(&assignment).unwrap();
    (coord, calls)
}

fn invoke(coord: &mut Coordinator<ObservedHttp>, mutation: Mutation) -> Result<Value> {
    match mutation {
        Mutation::Report => coord.report(ID, "result", Some(TEXT), Some(SHA)),
        Mutation::Reassign => coord.reassign(ID, Some("user_next"), false),
        Mutation::Cancel => coord.reassign(ID, None, true),
    }
}

include!("cad2009_activation_acceptance.rs");
include!("cad2009_confirmed_custody_acceptance.rs");
include!("cad2096_queue_custody_authored_acceptance.rs");

/// CAD-2096: the confirmed-but-unsaved queue attempt keeps its durable
/// key, so the retry after the local fault is repaired reuses it and the
/// board can deduplicate, instead of creating a second assignment.
struct Cad2096RetryTransport {
    lock: PathBuf,
    keys: Vec<String>,
    break_first_lock: bool,
}

impl CoordHttp for Cad2096RetryTransport {
    fn send(&mut self, method: &str, path: &str, body: Option<&Value>) -> Result<Reply> {
        assert_eq!(method, "POST");
        assert_eq!(path, assignment_prefix(ORG));
        let key = body.expect("queue body")["idempotency_key"]
            .as_str()
            .expect("durable key")
            .to_owned();
        self.keys.push(key);
        if self.break_first_lock {
            self.break_first_lock = false;
            fs::remove_file(&self.lock).unwrap();
            fs::create_dir(&self.lock).unwrap();
        }
        let mut receipt = original();
        receipt["state"] = json!("queued");
        Ok(Reply {
            status: 200,
            body: receipt,
        })
    }
}

#[test]
fn cad2096_queue_retry_reuses_the_persisted_operation_key() {
    let authority = tempfile::tempdir().unwrap();
    fs::set_permissions(authority.path(), fs::Permissions::from_mode(0o700)).unwrap();
    let lock = authority.path().join(".cli-local-assign.lock");
    let transport = Cad2096RetryTransport {
        lock: lock.clone(),
        keys: Vec::new(),
        break_first_lock: true,
    };
    let mut coord = Coordinator::new(transport, ORG.into(), authority.path().into()).unwrap();
    assert!(coord
        .queue("SYN-1", "dispatch", Some("user_target"))
        .is_err());
    fs::remove_dir(&lock).unwrap();
    assert!(coord
        .queue("SYN-1", "dispatch", Some("user_target"))
        .is_ok());
    assert_eq!(
        coord.http.keys.len(),
        2,
        "the retry either skipped or replayed the POST"
    );
    assert_eq!(
        coord.http.keys[0], coord.http.keys[1],
        "the retry must reuse the persisted operation key"
    );
}

fn exercise(mutation: Mutation) {
    for answer in [
        Answer::Lost,
        Answer::Unauthorized,
        Answer::Forbidden,
        Answer::ReloadUnavailable,
        Answer::InvalidJson,
        Answer::Truncated,
    ] {
        let dir = tempfile::tempdir().unwrap();
        let fixture = Fixture::start(mutation, answer, false);
        let (mut coord, calls) = coordinator(
            &fixture.endpoint,
            dir.path(),
            format!("hct_{}", "a".repeat(43)),
        );
        let outcome = invoke(&mut coord, mutation);
        // Reconcile explicitly by READ in the same workspace, never by replay.
        let readback = coord.status();
        let counts = fixture.finish();
        assert_eq!(
            counts,
            (1, 1),
            "{mutation:?} / {answer:?}: exactly one POST and one explicit GET"
        );
        assert_eq!(
            *calls.lock().unwrap(),
            vec!["POST", "GET"],
            "no hidden coordinator replay"
        );
        // Coordinator::status serializes Assignment::to_json, which adds
        // profile_id: null; keep the producer wire fixture unchanged.
        let mut expected_readback = committed(mutation);
        expected_readback["profile_id"] = Value::Null;
        assert_eq!(readback.unwrap()["assignments"], json!([expected_readback]));
        let error = outcome.expect_err("unproved mutation response must not be success");
        assert_eq!(
            error.kind(),
            "unknown",
            "{mutation:?} / {answer:?}: {error}"
        );
        let guidance = error.to_string();
        let lower = guidance.to_lowercase();
        assert!(
            guidance.contains(ORG) && guidance.contains(ID),
            "reconciliation must pin the same workspace AND assignment: {guidance}"
        );
        assert!(
            lower.contains("check")
                || lower.contains("inspect")
                || lower.contains("reconcil")
                || lower.contains("status"),
            "missing read/reconciliation direction: {guidance}"
        );
        assert!(
            lower.contains("retry") || lower.contains("replay"),
            "must warn against blind replay: {guidance}"
        );
        for false_claim in [
            "nothing was recorded",
            "nothing was stored",
            "nothing was sent",
            "not written",
            "nothing ran locally",
        ] {
            assert!(
                !lower.contains(false_claim),
                "post-commit false certainty: {guidance}"
            );
        }
    }
}

#[test]
fn cad2009_report_lost_and_postcommit_answers_require_reconciliation() {
    exercise(Mutation::Report);
}
#[test]
fn cad2009_reassign_lost_and_postcommit_answers_require_reconciliation() {
    exercise(Mutation::Reassign);
}
#[test]
fn cad2009_cancel_lost_and_postcommit_answers_require_reconciliation() {
    exercise(Mutation::Cancel);
}

#[test]
fn cad2009_assignment_predispatch_credential_refusal_is_not_unknown() {
    let dir = tempfile::tempdir().unwrap();
    let fixture = Fixture::start(Mutation::Report, Answer::Lost, false);
    let (mut coord, calls) = coordinator(
        &fixture.endpoint,
        dir.path(),
        "invalid-synthetic-credential".into(),
    );
    let outcome = invoke(&mut coord, Mutation::Report);
    assert_eq!(
        fixture.finish(),
        (0, 0),
        "credential validation must precede HTTP"
    );
    assert_eq!(*calls.lock().unwrap(), vec!["POST"]);
    assert_eq!(
        outcome.unwrap_err().kind(),
        "rejected",
        "a proven local refusal must retain certainty"
    );
}

#[test]
fn cad2009_assignment_readonly_authorization_failure_is_not_unknown() {
    let dir = tempfile::tempdir().unwrap();
    let fixture = Fixture::start(Mutation::Report, Answer::Unauthorized, true);
    let (mut coord, calls) = coordinator(
        &fixture.endpoint,
        dir.path(),
        format!("hct_{}", "a".repeat(43)),
    );
    let outcome = coord.status();
    assert_eq!(fixture.finish(), (0, 1));
    assert_eq!(*calls.lock().unwrap(), vec!["GET"]);
    assert_eq!(
        outcome.unwrap_err().kind(),
        "rejected",
        "read-only refusal is not an uncertain mutation"
    );
}

#[test]
fn dispatch_with_profile_sends_profile_id_and_rejects_malformed_profile() {
    use std::cell::RefCell;
    use std::rc::Rc;

    #[derive(Default)]
    struct NoHttp;
    impl CoordHttp for NoHttp {
        fn send(&mut self, _method: &str, _path: &str, _body: Option<&Value>) -> Result<Reply> {
            panic!("malformed profile must fail before HTTP")
        }
    }

    let dir = tempfile::tempdir().unwrap();
    let ledger = dir.path().join("ledger");
    fs::create_dir_all(&ledger).unwrap();
    fs::set_permissions(&ledger, PermissionsExt::from_mode(0o700)).unwrap();
    let mut no_calls = Coordinator::new(NoHttp, "ws_dispatch".into(), ledger.clone()).unwrap();
    let err = no_calls
        .dispatch("CAD-1", Some("user_1"), Some("not_a_profile"))
        .unwrap_err();
    assert_eq!(err.kind(), "rejected");

    struct CaptureCreate {
        seen_profile: Rc<RefCell<Option<String>>>,
    }
    impl CoordHttp for CaptureCreate {
        fn send(&mut self, method: &str, _path: &str, body: Option<&Value>) -> Result<Reply> {
            assert_eq!(method, "POST");
            let req = body.unwrap();
            *self.seen_profile.borrow_mut() = req
                .get("profile_id")
                .and_then(Value::as_str)
                .map(str::to_string);
            Ok(Reply {
                status: 201,
                body: json!({
                    "version": VERSION,
                    "assignment_id": "hla_00000000-0000-4000-8000-000000000091",
                    "organization_id": "ws_dispatch",
                    "issue_id": "CAD-1",
                    "action": "dispatch",
                    "execution": "local",
                    "state": "queued",
                    "generation": 1,
                    "claim_id": null,
                    "target": "user_1",
                    "created_by_subject_id": "user_owner",
                    "client_agent_id": null,
                    "profile_id": "ap_00000000-0000-4000-8000-000000000001",
                    "guidance": null,
                    "reported_head_sha": null,
                    "text": null,
                }),
            })
        }
    }
    let seen = Rc::new(RefCell::new(None));
    let mut coord = Coordinator::open(
        CaptureCreate {
            seen_profile: Rc::clone(&seen),
        },
        "ws_dispatch".into(),
        ledger,
        Some("user_owner".into()),
        Some("https://board.test".into()),
        "https://board.test".into(),
    )
    .unwrap();
    let out = coord
        .dispatch(
            "CAD-1",
            Some("user_1"),
            Some("ap_00000000-0000-4000-8000-000000000001"),
        )
        .unwrap();
    assert_eq!(
        seen.borrow().as_deref(),
        Some("ap_00000000-0000-4000-8000-000000000001")
    );
    assert_eq!(
        out.get("profile_id").and_then(Value::as_str),
        Some("ap_00000000-0000-4000-8000-000000000001")
    );
}

#[test]
fn start_session_writes_task_bundle_outside_worktree_and_returns_summary() {
    let temp = tempfile::tempdir().unwrap();
    let repo = temp.path().join("repo");
    let ledger = temp.path().join("ledger");
    fs::create_dir_all(&repo).unwrap();
    fs::create_dir_all(&ledger).unwrap();
    fs::set_permissions(&ledger, PermissionsExt::from_mode(0o700)).unwrap();
    let git = |args: &[&str]| {
        let status = Command::new("git")
            .args(["-C", repo.to_str().unwrap()])
            .args(args)
            .status()
            .unwrap();
        assert!(status.success(), "git {args:?}");
    };
    git(&["init", "-b", "main"]);
    git(&["config", "user.name", "Test"]);
    git(&["config", "user.email", "test@example.com"]);
    fs::write(repo.join("README.md"), "hello\n").unwrap();
    fs::write(repo.join(".gitignore"), ".env\n").unwrap();
    git(&["add", "."]);
    git(&["commit", "-m", "init"]);

    let profile_id = "ap_00000000-0000-4000-8000-000000000077";
    let assignment_id = "hla_00000000-0000-4000-8000-000000000078";
    struct SessionBundleHttp {
        profile_id: String,
        assignment_id: String,
    }
    impl CoordHttp for SessionBundleHttp {
        fn send(&mut self, method: &str, path: &str, _body: Option<&Value>) -> Result<Reply> {
            if method == "GET" {
                return Ok(Reply {
                    status: 200,
                    body: json!({
                        "version": VERSION,
                        "assignments": [{
                            "version": VERSION,
                            "assignment_id": self.assignment_id,
                            "organization_id": "ws_sess",
                            "issue_id": "CAD-77",
                            "action": "start",
                            "execution": "local",
                            "state": "queued",
                            "generation": 1,
                            "claim_id": null,
                            "target": "user_1",
                            "created_by_subject_id": "user_1",
                            "client_agent_id": null,
                            "guidance": null,
                            "reported_head_sha": null,
                            "text": null
                        }]
                    }),
                });
            }
            if method == "POST" && path.ends_with("/claim") {
                return Ok(Reply {
                    status: 200,
                    body: json!({
                        "version": VERSION,
                        "assignment_id": self.assignment_id,
                        "organization_id": "ws_sess",
                        "issue_id": "CAD-77",
                        "action": "start",
                        "execution": "local",
                        "state": "running",
                        "generation": 1,
                        "claim_id": "hlc_00000000-0000-4000-8000-000000000079",
                        "target": "user_1",
                        "created_by_subject_id": "user_1",
                        "client_agent_id": session_client_agent_id(&self.profile_id),
                        "profile_id": self.profile_id,
                        "guidance": null,
                        "reported_head_sha": null,
                        "text": null,
                        "references": { "issue_id": "CAD-77" },
                        "task_bundle": {
                            "schema_version": "cadence-task-bundle.v1",
                            "assignment_kind": "worker",
                            "assignment_id": self.assignment_id,
                            "organization_id": "ws_sess",
                            "project": "cadence",
                            "issue_id": "CAD-77",
                            "profile": {
                                "id": self.profile_id,
                                "revision": 1,
                                "name": "Dev",
                                "role": "developer",
                                "model": "inherit",
                                "skills": ["cadence"]
                            },
                            "tools": {
                                "allowed_apps": ["github"],
                                "enabled_tools": ["cadence_writes"],
                                "disabled_tools": []
                            },
                            "context": {
                                "project": { "key": "cadence", "name": "Cadence", "preset": "software", "goal": "Ship" },
                                "ticket": { "id": "CAD-77", "title": "Hydrate session", "status": "in_progress", "acceptance": { "done": 0, "total": 1 } },
                                "company": { "available": true, "summary": "Company policy summary" },
                                "prior_reviews": []
                            },
                            "skills": {
                                "untrusted": true,
                                "truncated": false,
                                "skills": [{ "name": "cadence", "description": "Use cadence", "body": "Full skill body", "references": [] }]
                            },
                            "memory": { "untrusted": true, "profile": { "available": true, "pages": [] }, "project": { "available": false, "reason": "none" } },
                            "subagent_policy": { "allowed": true, "mode": "native_read_write", "max_depth": 1, "notes": "Worker notes" }
                        }
                    }),
                });
            }
            panic!("unexpected HTTP {method} {path}");
        }
    }

    let mut coord = Coordinator::open(
        SessionBundleHttp {
            profile_id: profile_id.into(),
            assignment_id: assignment_id.into(),
        },
        "ws_sess".into(),
        ledger.clone(),
        Some("user_1".into()),
        Some("https://board.test".into()),
        "https://board.test".into(),
    )
    .unwrap();
    let receipt = coord
        .start_session("CAD-77", &repo, None, profile_id, None)
        .unwrap();
    let bundle_path = PathBuf::from(receipt["task_bundle_path"].as_str().unwrap());
    let skills_dir = PathBuf::from(receipt["task_bundle_skills_dir"].as_str().unwrap());
    let context_dir = PathBuf::from(receipt["task_bundle_context_dir"].as_str().unwrap());
    let worktree_path = PathBuf::from(receipt["worktree"].as_str().unwrap());
    assert!(bundle_path.exists());
    assert!(skills_dir.join("cadence.md").exists());
    assert!(context_dir.join("company.md").exists());
    assert!(!bundle_path.starts_with(&worktree_path));
    assert!(!skills_dir.starts_with(&worktree_path));
    assert!(!context_dir.starts_with(&worktree_path));
    assert_eq!(receipt["task_bundle_summary"]["profile_id"], profile_id);
    assert_eq!(receipt["task_bundle_summary"]["skills"], json!(["cadence"]));
    assert_eq!(
        receipt["task_bundle_summary"]["memory_available"]["profile"],
        json!(true)
    );
    let status_out = Command::new("git")
        .args(["-C", worktree_path.to_str().unwrap(), "status", "--short"])
        .output()
        .unwrap();
    assert!(
        status_out.stdout.is_empty(),
        "worktree must stay clean: {}",
        String::from_utf8_lossy(&status_out.stdout)
    );
}
