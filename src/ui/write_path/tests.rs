mod cad3395_deliverable;
mod cad3395_report;

use std::io::Read;

use cadence_core::board_api::AgentRegisterReq;
use serde_json::Value;
use tiny_http::{Method, Request};

use super::http::{busy_response, HttpResp};
use super::projects::{project_policy_write, resolve_location};
use super::settings::{agent_settings_rpc, settings_rpc_error};
#[cfg(all(test, feature = "test-seam", unix))]
use super::write_route;
use crate::error::Error;
use crate::issue::write as issue_write;

#[cfg(test)]
mod busy_tests {
    use super::*;

    fn header<'a>(resp: &'a HttpResp, name: &str) -> Option<&'a str> {
        resp.headers()
            .iter()
            .find(|h| h.field.as_str().as_str().eq_ignore_ascii_case(name))
            .map(|h| h.value.as_str())
    }

    #[test]
    fn busy_is_503_retry_after_with_code() {
        let resp = busy_response(&Error::busy("another live writer holds the lock")).unwrap();
        assert_eq!(resp.status_code().0, 503);
        assert_eq!(header(&resp, "Retry-After"), Some("2"));
        let mut body = String::new();
        resp.into_reader().read_to_string(&mut body).unwrap();
        assert!(body.contains("\"code\": \"resource_busy\""), "{body}");
    }

    #[test]
    fn every_settings_subpath_relays_its_own_method() {
        assert_eq!(agent_settings_rpc(None), "agent_settings_set");
        assert_eq!(
            agent_settings_rpc(Some("catalog")),
            "agent_settings_catalog"
        );
        assert_eq!(agent_settings_rpc(Some("sync")), "agent_settings_sync");
        assert_eq!(
            agent_settings_rpc(Some("preview")),
            "agent_settings_preview"
        );
    }

    #[test]
    fn other_errors_are_not_busy() {
        assert!(busy_response(&Error::Rejected("no".into())).is_none());
        assert!(busy_response(&Error::gate_coded("x", "standing")).is_none());
    }
}

#[cfg(test)]
mod agent_setup_tests {
    use super::*;

    fn req(location: &str, provider: Option<&str>, endpoint: Option<&str>) -> AgentRegisterReq {
        AgentRegisterReq {
            alias: "scout".into(),
            location: Some(location.into()),
            provider: provider.map(Into::into),
            endpoint_kind: endpoint.map(Into::into),
            role: None,
            team_role: None,
            model_policy: None,
            cwd: None,
            sandbox: None,
            instructions: None,
            params: None,
        }
    }

    #[test]
    fn cloud_pins_provider_and_endpoint_to_sandbox() {
        let pair = resolve_location(&req("cloud", None, None)).unwrap();
        assert_eq!(pair, ("sandbox".to_string(), "sandbox".to_string()));
    }

    #[test]
    fn cloud_refuses_a_caller_chosen_provider_or_endpoint() {
        assert!(resolve_location(&req("cloud", Some("claude"), None)).is_err());
        assert!(resolve_location(&req("cloud", None, Some("local"))).is_err());
    }

    #[test]
    fn local_needs_an_explicit_pair() {
        let pair = resolve_location(&req("local", Some("claude"), Some("pty"))).unwrap();
        assert_eq!(pair, ("claude".to_string(), "pty".to_string()));
        assert!(resolve_location(&req("local", Some("claude"), None)).is_err());
        assert!(resolve_location(&req("local", None, Some("pty"))).is_err());
    }

    #[test]
    fn local_refuses_sandbox_so_cloud_stays_the_only_sandbox_path() {
        assert!(resolve_location(&req("local", Some("sandbox"), Some("pty"))).is_err());
        assert!(resolve_location(&req("local", Some("claude"), Some("sandbox"))).is_err());
    }

    #[test]
    fn unknown_location_is_refused() {
        assert!(resolve_location(&req("remote", Some("claude"), Some("pty"))).is_err());
    }
}

// CAD-2009: independently authored by the fresh-context Standards reviewer.
// Implementers must not edit or weaken these acceptance assertions.
#[cfg(all(test, feature = "test-seam", unix))]
mod cad2009_status_authority_acceptance {
    use std::cell::RefCell;
    use std::io::{BufRead, BufReader, Read, Write};
    use std::os::fd::AsRawFd;
    use std::os::unix::ffi::OsStrExt;
    use std::os::unix::net::{UnixListener, UnixStream};
    use std::path::Path;
    use std::process::Command;
    use std::thread::JoinHandle;
    use std::time::{Duration, Instant};

    use serde_json::{json, Value};
    use tiny_http::{Header, Method, Request, TestRequest};

    use super::{write_route, HttpResp};
    use crate::issue::{board, write as issue_write, Pm};
    use crate::test_seam::{self, Asserted};
    use crate::ui::ServeOpts;

    const CHILD: &str = "CAD2009_HTTP_STATUS_AUTHORITY_CHILD";
    const COMPLETE: &str = "CAD2009 HTTP STATUS AUTHORITY ACCEPTANCE COMPLETE";
    const PATH: &str = "/api/issues/SYN-1";
    const BODY: &str = "{\"status\":\"dropped\"}";

    #[derive(Clone, Copy, Debug)]
    enum JobReply {
        Unavailable,
        Malformed,
        KnownEmpty,
    }

    // Only the runtime read dependency is synthetic. HTTP admission,
    // dispatch, status authorization, persistence and reload are production
    // functions, called directly without starting a board or daemon.
    struct RuntimePeer {
        completion: Option<UnixStream>,
        worker: Option<JoinHandle<Vec<Value>>>,
    }

    impl RuntimePeer {
        fn start(state: &Path, reply: JobReply) -> Self {
            let socket = crate::client::socket_path(state);
            assert!(
                socket.as_os_str().as_bytes().len() < 100,
                "acceptance needs a short isolated TMPDIR: {}",
                socket.display()
            );
            let listener = UnixListener::bind(&socket).unwrap();
            listener.set_nonblocking(true).unwrap();
            let (completion, completed) = UnixStream::pair().unwrap();
            let worker = std::thread::spawn(move || {
                let deadline = Instant::now() + Duration::from_secs(20);
                let mut requests = Vec::new();
                loop {
                    let remaining = deadline.saturating_duration_since(Instant::now());
                    assert!(
                        !remaining.is_zero(),
                        "HTTP acceptance did not complete its runtime exchange: {requests:?}"
                    );
                    let mut descriptors = [
                        libc::pollfd {
                            fd: listener.as_raw_fd(),
                            events: libc::POLLIN,
                            revents: 0,
                        },
                        libc::pollfd {
                            fd: completed.as_raw_fd(),
                            events: libc::POLLIN,
                            revents: 0,
                        },
                    ];
                    let timeout = remaining.as_millis().clamp(1, i32::MAX as u128) as i32;
                    // SAFETY: these are two initialized pollfd values whose
                    // owning listener/stream remain live for this call.
                    let ready = unsafe {
                        libc::poll(
                            descriptors.as_mut_ptr(),
                            descriptors.len() as libc::nfds_t,
                            timeout,
                        )
                    };
                    if ready < 0 {
                        let error = std::io::Error::last_os_error();
                        assert_eq!(error.kind(), std::io::ErrorKind::Interrupted, "{error}");
                        continue;
                    }
                    assert!(
                        ready > 0,
                        "synthetic runtime deadline expired: {requests:?}"
                    );
                    // Drain an already queued request before honoring completion.
                    if descriptors[0].revents & libc::POLLIN != 0 {
                        let (mut stream, _) = listener.accept().unwrap();
                        stream
                            .set_read_timeout(Some(Duration::from_secs(5)))
                            .unwrap();
                        stream
                            .set_write_timeout(Some(Duration::from_secs(5)))
                            .unwrap();
                        let mut line = String::new();
                        BufReader::new(stream.try_clone().unwrap())
                            .read_line(&mut line)
                            .unwrap();
                        let request: Value = serde_json::from_str(&line).unwrap();
                        let method = request["method"].as_str().unwrap().to_string();
                        requests.push(request);
                        let result = match method.as_str() {
                            "job_list" => {
                                if matches!(reply, JobReply::Unavailable) {
                                    // Read the actual request, then close before
                                    // any reply: transport loss, not an empty table.
                                    drop(stream);
                                    continue;
                                }
                                let jobs = match reply {
                                    JobReply::KnownEmpty => json!([]),
                                    JobReply::Malformed => json!([{
                                        "id": "synthetic-job",
                                        "issue": "SYN-1",
                                        "state": "open",
                                        "created": 1,
                                        "tasks": "not-a-task-summary"
                                    }]),
                                    JobReply::Unavailable => unreachable!(),
                                };
                                json!({"jobs": jobs})
                            }
                            // A successful PATCH reloads through the real read
                            // model, which fetches these read-only dependencies
                            // concurrently. Neither can manufacture a mutation.
                            "agent_list" => json!({"agents": [], "profiles": []}),
                            "project_work_approvals" => json!({"approvals": {}}),
                            other => panic!("unexpected runtime operation: {other}"),
                        };
                        writeln!(stream, "{}", json!({"ok": true, "result": result})).unwrap();
                    } else if descriptors[1].revents & (libc::POLLIN | libc::POLLHUP) != 0 {
                        return requests;
                    } else {
                        panic!("unexpected synthetic runtime poll events");
                    }
                }
            });
            Self {
                completion: Some(completion),
                worker: Some(worker),
            }
        }

        fn finish(mut self) -> Vec<Value> {
            self.completion.take().unwrap().write_all(b"done").unwrap();
            self.worker.take().unwrap().join().unwrap()
        }
    }

    impl Drop for RuntimePeer {
        fn drop(&mut self) {
            // HUP wakes the peer even if an assertion unwinds this fixture.
            drop(self.completion.take());
            if let Some(worker) = self.worker.take() {
                let _ = worker.join();
            }
        }
    }

    fn fixture(root: &Path) -> Pm {
        let pm_dir = root.join("pm");
        let notes = root.join("notes");
        std::fs::create_dir_all(&pm_dir).unwrap();
        std::fs::create_dir(&notes).unwrap();
        std::fs::write(
            pm_dir.join("pm.yaml"),
            format!("schema: 1\nnotes_dir: '{}'\n", notes.display()),
        )
        .unwrap();
        let pm = Pm::init(&pm_dir).unwrap();
        issue_write::project_add(&pm, "synthetic", "SYN", &[], &[], &[], None).unwrap();
        let created = issue_write::new_issue(
            &pm,
            root,
            Some("synthetic"),
            "Synthetic HTTP status-authority acceptance",
            None,
            None,
            &[],
            None,
            None,
            &[],
            None,
            None,
            "synthetic fixture",
        )
        .unwrap();
        assert_eq!(created["id"], "SYN-1");
        assert_eq!(
            board::load_issue(&pm.dir, "synthetic", "SYN-1")
                .unwrap()
                .front
                .status,
            "backlog"
        );
        pm
    }

    fn patch(state: &Path, pm: &Pm) -> (u16, Value) {
        // TestRequest supplies a genuine tiny_http Request to the production
        // write dispatcher; this does not bind a board port or mock its guard.
        let opts = ServeOpts {
            host: "127.0.0.1".to_string(),
            port: 3110,
            ..ServeOpts::default()
        };
        let request: Request = TestRequest::new()
            .with_method(Method::Patch)
            .with_path(PATH)
            .with_body(BODY)
            .with_header(Header::from_bytes("Content-Type", "application/json").unwrap())
            .with_header(Header::from_bytes("X-Cadence-Board", "1").unwrap())
            .with_header(Header::from_bytes("Host", "cadence-3110.localhost:3110").unwrap())
            .with_header(
                Header::from_bytes("Origin", "http://cadence-3110.localhost:3110").unwrap(),
            )
            .with_header(Header::from_bytes("Sec-Fetch-Site", "same-origin").unwrap())
            .into();
        let response: RefCell<Option<HttpResp>> = RefCell::new(None);
        test_seam::scoped(Asserted::Agent("cad2009-acceptance".to_string()), || {
            write_route(
                request,
                &Method::Patch,
                PATH,
                &|_| None,
                state,
                &pm.dir,
                &opts,
                &|request, reply| {
                    drop(request);
                    assert!(
                        response.borrow_mut().replace(reply).is_none(),
                        "one HTTP response only"
                    );
                },
            );
        });
        let response = response
            .into_inner()
            .expect("PATCH dispatcher emitted no response");
        let status = response.status_code().0;
        let mut body = String::new();
        response.into_reader().read_to_string(&mut body).unwrap();
        (
            status,
            serde_json::from_str(&body).expect("PATCH response must be JSON"),
        )
    }

    fn committed_issue(pm: &Pm) -> Vec<u8> {
        // issue::git trims its String result, so observe this byte contract
        // through Git's unmodified stdout instead.
        let mut command = Command::new("git");
        command
            .arg("-C")
            .arg(&pm.dir)
            .args(["show", "HEAD:synthetic/SYN-1/issue.md"]);
        let output = crate::reaper::output(&mut command).unwrap();
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
        output.stdout
    }

    fn exercise(reply: JobReply) {
        let root = tempfile::Builder::new().prefix("p-").tempdir().unwrap();
        let pm = fixture(root.path());
        let state = root.path().join("s");
        // The supported debug seam alone mints this fixture's credential;
        // no daemon, hand-written identity proof or ambient caller is used.
        let _seam = test_seam::arm_if_requested(&state, true).unwrap().unwrap();
        let issue_dir = pm.dir.join("synthetic/SYN-1");
        let issue_file = issue_dir.join("issue.md");
        let before_bytes = std::fs::read(&issue_file).unwrap();
        let before_head = crate::issue::git(&pm.dir, &["rev-parse", "HEAD"]).unwrap();
        let before_status = crate::issue::git(
            &pm.dir,
            &["status", "--porcelain=v1", "--untracked-files=all"],
        )
        .unwrap();
        assert!(
            before_status.is_empty(),
            "fixture must start clean: {before_status}"
        );

        let peer = RuntimePeer::start(&state, reply);
        let (status, body) = patch(&state, &pm);
        let requests = peer.finish();
        assert!(
            !requests.is_empty(),
            "PATCH never reached the job-authority read"
        );
        assert_eq!(requests[0]["method"], "job_list");
        assert_eq!(requests[0]["params"], json!({"all": true}));
        assert_eq!(requests[0]["test_caller"]["as"], "agent:cad2009-acceptance");

        let after_head = crate::issue::git(&pm.dir, &["rev-parse", "HEAD"]).unwrap();
        match reply {
            JobReply::Unavailable | JobReply::Malformed => {
                assert_eq!(status, 500, "{reply:?}: {body}");
                let error = body["error"]
                    .as_str()
                    .expect("refusal must explain the failed authority read");
                assert!(
                    error.contains("needs authoritative job state"),
                    "{reply:?}: {body}"
                );
                if matches!(reply, JobReply::Malformed) {
                    assert!(error.contains("malformed"), "{body}");
                } else {
                    assert!(error.contains("closed the connection"), "{body}");
                    assert!(
                        !error.contains("malformed"),
                        "transport loss is not malformed data: {body}"
                    );
                }
                assert_eq!(
                    requests.len(),
                    1,
                    "refusal must precede post-commit/reload work: {requests:?}"
                );
                assert_eq!(
                    std::fs::read(&issue_file).unwrap(),
                    before_bytes,
                    "refused PATCH changed issue bytes"
                );
                assert_eq!(
                    after_head, before_head,
                    "refused PATCH created a tracker commit"
                );
                assert_eq!(
                    crate::issue::git(
                        &pm.dir,
                        &["status", "--porcelain=v1", "--untracked-files=all"]
                    )
                    .unwrap(),
                    before_status,
                    "refused PATCH staged or left tracker edits"
                );
            }
            JobReply::KnownEmpty => {
                assert_eq!(
                    status, 200,
                    "authoritative empty job state must admit this file-owned edit: {body}"
                );
                assert_eq!(body["issue"]["id"], "SYN-1");
                assert_eq!(body["card"]["id"], "SYN-1");
                assert_eq!(body["card"]["status"], "dropped");
                assert_eq!(
                    board::load_issue(&pm.dir, "synthetic", "SYN-1")
                        .unwrap()
                        .front
                        .status,
                    "dropped"
                );
                assert_ne!(
                    after_head, before_head,
                    "successful PATCH must commit the status change"
                );
                assert_eq!(
                    committed_issue(&pm),
                    std::fs::read(&issue_file).unwrap(),
                    "successful PATCH must publish its exact bytes in the tracker commit"
                );
                assert!(crate::issue::git(
                    &pm.dir,
                    &["status", "--porcelain=v1", "--untracked-files=all"]
                )
                .unwrap()
                .is_empty());
            }
        }
        // Both outcomes must unwind the production scoped writer guard.
        let lock = pm.try_lock_for_paths(&[issue_dir]).unwrap();
        assert!(
            lock.is_some(),
            "HTTP PATCH left the tracker writer lock held"
        );
        drop(lock);
    }

    #[test]
    fn unavailable_and_malformed_job_state_refuse_http_status_patch() {
        // Re-exec only this direct-function acceptance to isolate HOME/XDG,
        // caller/socket routing and Git without changing another test's env.
        // This starts no CLI, board process or daemon.
        if std::env::var_os(CHILD).is_none() {
            let root = tempfile::Builder::new()
                .prefix("c2-")
                .tempdir_in("/tmp")
                .unwrap();
            for name in ["home", "tmp", "config", "cache", "state", "data"] {
                std::fs::create_dir(root.path().join(name)).unwrap();
            }
            let full_name = format!(
                "{}::unavailable_and_malformed_job_state_refuse_http_status_patch",
                module_path!()
            );
            let test_name = full_name.split_once("::").unwrap().1;
            let mut child = Command::new(std::env::current_exe().unwrap());
            child
                .args(["--exact", test_name, "--nocapture", "--test-threads", "1"])
                .env_clear()
                .env(CHILD, "1")
                .env("HOME", root.path().join("home"))
                .env("TMPDIR", root.path().join("tmp"))
                .env("XDG_CONFIG_HOME", root.path().join("config"))
                .env("XDG_CACHE_HOME", root.path().join("cache"))
                .env("XDG_STATE_HOME", root.path().join("state"))
                .env("XDG_DATA_HOME", root.path().join("data"))
                .env("PATH", "/usr/bin:/bin")
                .env("GIT_CONFIG_NOSYSTEM", "1")
                .env("GIT_CONFIG_GLOBAL", "/dev/null")
                .env("GIT_CONFIG_COUNT", "2")
                .env("GIT_CONFIG_KEY_0", "commit.gpgsign")
                .env("GIT_CONFIG_VALUE_0", "false")
                .env("GIT_CONFIG_KEY_1", "core.hooksPath")
                .env("GIT_CONFIG_VALUE_1", "/dev/null");
            for key in ["RUSTUP_HOME", "CARGO_HOME"] {
                if let Some(value) = std::env::var_os(key) {
                    child.env(key, value);
                }
            }
            let output = crate::reaper::output(&mut child).unwrap();
            assert!(
                output.status.success(),
                "HTTP status-authority acceptance child failed:\n{}\n{}",
                String::from_utf8_lossy(&output.stdout),
                String::from_utf8_lossy(&output.stderr)
            );
            assert!(
                String::from_utf8_lossy(&output.stdout).contains(COMPLETE),
                "the exact child acceptance must actually run"
            );
            return;
        }
        exercise(JobReply::Unavailable);
        exercise(JobReply::Malformed);
        exercise(JobReply::KnownEmpty);
        println!("{COMPLETE}");
    }
}

#[cfg(test)]
mod cad2009_settings_rpc_error_tests {
    use super::*;
    use std::io::Read;

    #[test]
    fn cad2009_settings_rpc_error_preserves_unknown_sync_and_definite_refusal() {
        let partial_sync = "profile sync may have updated the Pi export before the Claude export failed; read settings agents show and settings agents history with the same explicit --org before repeating it";
        let rejected = "unknown profile 'missing'";
        for (error, expected_status, expected_code, expected_message) in [
            (
                Error::unknown(partial_sync),
                409,
                "outcome_unknown",
                partial_sync,
            ),
            (Error::rejected(rejected), 400, "invalid_request", rejected),
        ] {
            let response = settings_rpc_error(error);
            assert_eq!(response.status_code().0, expected_status, "{expected_code}");
            let mut body = String::new();
            response.into_reader().read_to_string(&mut body).unwrap();
            let body: Value = serde_json::from_str(&body).expect("settings error must be JSON");
            assert_eq!(body["code"], expected_code);
            assert_eq!(body["error"], expected_message);
        }
    }
}

#[cfg(test)]
mod cad2376_private_refusal_tests {
    use super::*;
    use std::io::Read;

    /// The board's policy write answers a private request with 400 and the
    /// stable `private_unavailable` code, and writes nothing.
    #[test]
    fn policy_put_private_answers_private_unavailable() {
        let tmp = tempfile::TempDir::new().unwrap();
        let pm_dir = tmp.path().join("pm");
        let notes = tmp.path().join("notes");
        std::fs::create_dir_all(&pm_dir).unwrap();
        std::fs::create_dir(&notes).unwrap();
        std::fs::write(
            pm_dir.join("pm.yaml"),
            format!("schema: 1\nnotes_dir: '{}'\n", notes.display()),
        )
        .unwrap();
        crate::issue::Pm::init(&pm_dir).unwrap();
        let before = std::fs::read_dir(&pm_dir).unwrap().count();
        let mut request: Request = tiny_http::TestRequest::new()
            .with_method(Method::Post)
            .with_body(r#"{"visibility":"private","members":[]}"#)
            .into();
        let resp = project_policy_write(&mut request, &pm_dir, "pay", "operator");
        assert_eq!(resp.status_code().0, 400);
        let mut body = String::new();
        resp.into_reader().read_to_string(&mut body).unwrap();
        let body: Value = serde_json::from_str(&body).expect("JSON body");
        assert_eq!(body["code"], "private_unavailable", "{body}");
        assert_eq!(body["error"], issue_write::PRIVATE_UNAVAILABLE);
        assert_eq!(std::fs::read_dir(&pm_dir).unwrap().count(), before);
    }
}
