use std::io::{Read, Write};
use std::net::{Shutdown, TcpListener, TcpStream};
use std::path::Path;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::Duration;

use serde_json::{json, Value};

use super::*;
use crate::adapter::{build, AdapterHooks, ProviderEnv, ProviderRequest};
use crate::store::{AdoptEntry, Agent};

const KEY: &str = "cog_test_secret_value";
const ORG: &str = "org-test";
const SHA: &str = "0123456789abcdef0123456789abcdef01234567";
const CWD: &str = "/secret/host/path";

fn must_err<T>(result: std::result::Result<T, crate::error::Error>) -> crate::error::Error {
    match result {
        Err(err) => err,
        Ok(_) => panic!("expected an error"),
    }
}

trait PipeErr<T> {
    fn pipe_err(self) -> crate::error::Error;
}

impl<T> PipeErr<T> for std::result::Result<T, crate::error::Error> {
    fn pipe_err(self) -> crate::error::Error {
        must_err(self)
    }
}

#[derive(Clone, Copy)]
enum Script {
    Happy,
    MissingRepo,
    Wait,
    ErrorDetail,
    Interrupted,
    RateLimit,
    Poll500,
    Create500,
    AdoptOk,
    AdoptMismatch,
    Adopt404,
    Preflight429,
    Create429,
    Create429Forever,
    StaleSha,
    ErrorQuiet,
    StaleWait,
    ShaWait,
    Paged,
    MarkerMiss,
    CursorTail,
    DeepTail,
    Straddle,
    OldSha,
    SyncFail,
}

struct Hit {
    method: String,
    path: String,
    body: String,
    auth: String,
}

struct Mock {
    hits: Arc<Mutex<Vec<Hit>>>,
    stop: Arc<AtomicBool>,
    thread: Option<thread::JoinHandle<()>>,
}

impl Drop for Mock {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

fn session_body(id: &str, detail: &str, _text: &str) -> String {
    let (status, detail) = match detail {
        "error" => ("error", "error"),
        "interrupted" => ("suspended", "user_request"),
        "finished" => ("running", "finished"),
        "waiting_for_user" => ("running", "waiting_for_user"),
        other => ("running", other),
    };
    session_state(id, status, detail, false)
}

/// Session GET shape from the live v3 API: no `messages` field.
fn session_state(id: &str, status: &str, detail: &str, with_pr: bool) -> String {
    let prs = if with_pr {
        json!([{"pr_url": "https://github.com/favcrm/cadence/pull/9", "pr_state": "open"}])
    } else {
        json!([])
    };
    let body = json!({
        "session_id": id,
        "status": status,
        "status_detail": detail,
        "url": format!("https://app.devin.ai/sessions/{id}"),
        "tags": [],
        "org_id": ORG,
        "acus_consumed": 1.25,
        "pull_requests": prs,
    });
    assert!(body.get("messages").is_none());
    body.to_string()
}

fn devin_msg(event_id: &str, text: &str) -> Value {
    json!({
        "event_id": event_id,
        "source": "devin",
        "message": text,
        "created_at": 1,
        "origin": "api",
        "user_id": null,
        "username": null,
    })
}

fn message_page(items: &[Value], has_next: bool, cursor: Option<&str>, total: i64) -> String {
    json!({
        "items": items,
        "has_next_page": has_next,
        "end_cursor": cursor,
        "total": total,
    })
    .to_string()
}

struct Scene {
    id: &'static str,
    status: &'static str,
    detail: &'static str,
    items: Vec<Value>,
    with_pr: bool,
    split: Option<usize>,
}

fn working(id: &'static str) -> Scene {
    Scene {
        id,
        status: "running",
        detail: "working",
        items: Vec::new(),
        with_pr: false,
        split: None,
    }
}

fn scene(script: Script, hits: &[Hit]) -> Scene {
    let posts = message_posts(hits);
    let sha = format!("SHA: {SHA}");
    match script {
        Script::AdoptMismatch => working("devin-other"),
        Script::AdoptOk => working("devin-keep"),
        Script::Wait => {
            if posts == 0 {
                working("devin-created")
            } else if posts == 1 {
                Scene {
                    id: "devin-created",
                    status: "running",
                    detail: "waiting_for_user",
                    items: vec![devin_msg("evt-q", "which approach?")],
                    with_pr: false,
                    split: None,
                }
            } else {
                Scene {
                    id: "devin-created",
                    status: "running",
                    detail: "finished",
                    items: vec![
                        devin_msg("evt-q", "which approach?"),
                        devin_msg("evt-sha", &sha),
                    ],
                    with_pr: false,
                    split: None,
                }
            }
        }
        Script::ErrorDetail => {
            if posts == 0 {
                working("devin-created")
            } else {
                Scene {
                    id: "devin-created",
                    status: "error",
                    detail: "error",
                    items: vec![devin_msg("evt-boom", "boom")],
                    with_pr: false,
                    split: None,
                }
            }
        }
        Script::ErrorQuiet => {
            if posts == 0 {
                working("devin-created")
            } else {
                Scene {
                    id: "devin-created",
                    status: "error",
                    detail: "error",
                    items: Vec::new(),
                    with_pr: false,
                    split: None,
                }
            }
        }
        Script::StaleWait => Scene {
            id: "devin-created",
            status: "running",
            detail: "waiting_for_user",
            items: vec![devin_msg("evt-old", "previous question")],
            with_pr: false,
            split: None,
        },
        Script::ShaWait => {
            if posts == 0 {
                working("devin-created")
            } else {
                Scene {
                    id: "devin-created",
                    status: "running",
                    detail: "waiting_for_user",
                    items: vec![devin_msg("evt-sha", &sha)],
                    with_pr: false,
                    split: None,
                }
            }
        }
        Script::Interrupted => {
            if posts == 0 {
                working("devin-created")
            } else {
                Scene {
                    id: "devin-created",
                    status: "suspended",
                    detail: "user_request",
                    items: Vec::new(),
                    with_pr: false,
                    split: None,
                }
            }
        }
        Script::StaleSha => {
            if posts == 0 {
                working("devin-created")
            } else if posts == 1 {
                Scene {
                    id: "devin-created",
                    status: "running",
                    detail: "finished",
                    items: vec![devin_msg("evt-1", &sha)],
                    with_pr: false,
                    split: None,
                }
            } else {
                Scene {
                    id: "devin-created",
                    status: "running",
                    detail: "finished",
                    items: vec![
                        devin_msg("evt-1", &sha),
                        devin_msg("evt-2", "revision two has no trailer"),
                    ],
                    with_pr: false,
                    split: None,
                }
            }
        }
        Script::Paged => {
            if posts == 0 {
                working("devin-created")
            } else {
                Scene {
                    id: "devin-created",
                    status: "running",
                    detail: "finished",
                    items: vec![
                        devin_msg("evt-1", "still working"),
                        devin_msg("evt-2", &sha),
                    ],
                    with_pr: true,
                    split: Some(1),
                }
            }
        }
        Script::MarkerMiss => {
            if posts == 0 {
                working("devin-created")
            } else {
                Scene {
                    id: "devin-created",
                    status: "running",
                    detail: "finished",
                    items: vec![devin_msg("evt-old", &sha)],
                    with_pr: false,
                    split: None,
                }
            }
        }
        Script::CursorTail => {
            if posts == 0 {
                working("devin-created")
            } else {
                Scene {
                    id: "devin-created",
                    status: "running",
                    detail: "finished",
                    items: vec![devin_msg("evt-old", "earlier"), devin_msg("evt-sha", &sha)],
                    with_pr: false,
                    split: None,
                }
            }
        }
        _ => {
            if posts == 0 {
                working("devin-created")
            } else {
                Scene {
                    id: "devin-created",
                    status: "running",
                    detail: "finished",
                    items: vec![devin_msg("evt-sha", &sha)],
                    with_pr: true,
                    split: None,
                }
            }
        }
    }
}

fn created_body(id: &str) -> String {
    json!({
        "session_id": id,
        "status": "running",
        "status_detail": "working",
        "url": format!("https://app.devin.ai/sessions/{id}"),
    })
    .to_string()
}

fn message_posts(hits: &[Hit]) -> usize {
    hits.iter()
        .filter(|hit| hit.method == "POST" && hit.path.contains("/messages"))
        .count()
}

fn marker_miss_messages(hits: &[Hit]) -> (u16, String) {
    let n = hits
        .iter()
        .filter(|hit| hit.method == "GET" && hit.path.contains("/messages"))
        .count();
    let posts = message_posts(hits);
    // Turn 2's refresh starts at the third messages GET, before its
    // POST, and keeps failing for the whole budget.
    if posts == 1 && n >= 3 {
        return (429, json!({"error": KEY}).to_string());
    }
    if posts == 0 {
        return (200, message_page(&[], false, None, 0));
    }
    let sha = format!("SHA: {SHA}");
    (
        200,
        message_page(&[devin_msg("evt-old", &sha)], false, Some("cur-a"), 1),
    )
}

fn cursor_tail_messages(path: &str, hits: &[Hit]) -> (u16, String) {
    let sha = format!("SHA: {SHA}");
    if message_posts(hits) == 0 {
        return (200, message_page(&[], false, None, 0));
    }
    if path.contains("after=") {
        return (
            200,
            message_page(&[devin_msg("evt-sha", &sha)], false, None, 2),
        );
    }
    (
        200,
        message_page(
            &[devin_msg("evt-old", "earlier")],
            true,
            Some("cur-stored"),
            2,
        ),
    )
}

fn deep_page(path: &str) -> String {
    let sha = format!("SHA: {SHA}");
    let page = path
        .split("after=p")
        .nth(1)
        .and_then(|rest| rest.split(['&', ' ']).next())
        .and_then(|text| text.parse::<usize>().ok())
        .unwrap_or(0);
    if page >= 20 {
        return message_page(&[devin_msg("evt-sha", &sha)], false, None, 2001);
    }
    let items: Vec<Value> = (0..100)
        .map(|index| devin_msg(&format!("p{page}-{index}"), "older"))
        .collect();
    let cursor = format!("p{}", page + 1);
    message_page(&items, true, Some(&cursor), 2001)
}

fn cursor_end(path: &str) -> usize {
    path.split("after=c")
        .nth(1)
        .and_then(|rest| rest.split(['&', ' ']).next())
        .and_then(|text| text.parse().ok())
        .unwrap_or(0)
}

/// 195 messages at post time, cursor after message 100. The next
/// poll re-reads 101–201, including a SHA at 200, while the session
/// is still working. The page after that is 201+ and the session
/// is waiting. The SHA has to survive in the accumulated turn.
fn straddle_reply(path: &str, hits: &[Hit]) -> (u16, String) {
    const SHA_X: &str = "abcdef0123456789abcdef0123456789abcdef01";
    let posts = message_posts(hits);
    if !path.contains("/messages") {
        let waiting = hits.iter().any(|hit| hit.path.contains("after=c200"));
        let detail = if waiting {
            "waiting_for_user"
        } else {
            "working"
        };
        return (
            200,
            session_state("devin-created", "running", detail, false),
        );
    }
    if posts == 0 {
        if path.contains("after=") {
            let items: Vec<Value> = (101..=195)
                .map(|n| devin_msg(&format!("m{n}"), "older"))
                .collect();
            return (200, message_page(&items, false, None, 195));
        }
        let items: Vec<Value> = (1..=100)
            .map(|n| devin_msg(&format!("m{n}"), "older"))
            .collect();
        return (200, message_page(&items, true, Some("c100"), 195));
    }
    if path.contains("after=c200") {
        let items: Vec<Value> = (201..=205)
            .map(|n| devin_msg(&format!("m{n}"), "later"))
            .collect();
        return (200, message_page(&items, false, None, 205));
    }
    let sha = format!("done\nSHA: {SHA_X}");
    let items: Vec<Value> = (101..=201)
        .map(|n| {
            let text = if n == 200 { sha.as_str() } else { "older" };
            devin_msg(&format!("m{n}"), text)
        })
        .collect();
    (200, message_page(&items, true, Some("c200"), 205))
}

/// 900 pre-existing messages. Message 850 carries an old SHA, past
/// the old 800-message poll cap. Catch-up has to read all nine
/// pages before the post.
fn old_sha_reply(path: &str) -> (u16, String) {
    if !path.contains("/messages") {
        return (
            200,
            session_state("devin-created", "running", "waiting_for_user", false),
        );
    }
    let start = cursor_end(path) + 1;
    let end = (start + 99).min(900);
    let has_next = end < 900;
    let cursor = has_next.then(|| format!("c{end}"));
    let sha = format!("SHA: {SHA}");
    let items: Vec<Value> = (start..=end)
        .map(|n| {
            let text = if n == 850 {
                sha.clone()
            } else {
                format!("older {n}")
            };
            devin_msg(&format!("m{n}"), &text)
        })
        .collect();
    (200, message_page(&items, has_next, cursor.as_deref(), 900))
}

fn deep_tail_reply(path: &str, hits: &[Hit]) -> (u16, String) {
    if path.contains("/messages") {
        if message_posts(hits) == 0 {
            return (200, message_page(&[], false, None, 0));
        }
        return (200, deep_page(path));
    }
    let tail = hits.iter().any(|hit| hit.path.contains("after=p20"));
    let (status, detail) = if tail {
        ("running", "finished")
    } else {
        ("running", "working")
    };
    (200, session_state("devin-created", status, detail, false))
}

fn reply(script: Script, method: &str, path: &str, hits: &[Hit]) -> Option<(u16, String)> {
    if path.contains("/repositories") {
        if matches!(script, Script::Preflight429) {
            let checks = hits
                .iter()
                .filter(|hit| hit.path.contains("/repositories"))
                .count();
            if checks <= 1 {
                return Some((429, json!({"error": KEY}).to_string()));
            }
        }
        let missing = matches!(script, Script::MissingRepo) && path.contains("filter_name=missing");
        let body = if missing {
            json!({"repositories": []}).to_string()
        } else {
            json!({"repositories": [{"name": "cadence", "owner": "favcrm"}]}).to_string()
        };
        return Some((200, body));
    }
    if method == "POST" && path.ends_with("/sessions") {
        if matches!(script, Script::Create500) {
            return Some((500, json!({"error": KEY}).to_string()));
        }
        if matches!(script, Script::Create429 | Script::Create429Forever) {
            let posts = hits
                .iter()
                .filter(|hit| hit.method == "POST" && hit.path.ends_with("/sessions"))
                .count();
            if matches!(script, Script::Create429Forever) || posts <= 2 {
                return Some((429, json!({"error": KEY}).to_string()));
            }
        }
        return Some((200, created_body("devin-created")));
    }
    if method == "POST" && path.contains("/messages") {
        return Some((200, json!({"ok": true}).to_string()));
    }
    if method == "DELETE" {
        return Some((200, json!({"ok": true}).to_string()));
    }
    if method == "POST" && path.ends_with("/archive") {
        return Some((200, json!({"ok": true}).to_string()));
    }
    if method == "GET" && path.contains("/sessions/") {
        // A pre-post catch-up has to succeed. Rate limits and 5xx
        // after the message is posted are held polls, not PreWrite.
        if matches!(script, Script::RateLimit) && message_posts(hits) > 0 {
            return Some((429, json!({"error": KEY}).to_string()));
        }
        if matches!(script, Script::Poll500) && message_posts(hits) > 0 {
            return Some((500, json!({"error": KEY}).to_string()));
        }
        if matches!(script, Script::SyncFail) && path.contains("/messages") {
            return Some((429, json!({"error": KEY}).to_string()));
        }
        if matches!(script, Script::Straddle) {
            return Some(straddle_reply(path, hits));
        }
        if matches!(script, Script::OldSha) {
            return Some(old_sha_reply(path));
        }
        if matches!(script, Script::Adopt404) {
            return Some((404, json!({"error": "not found"}).to_string()));
        }
        if matches!(script, Script::DeepTail) {
            return Some(deep_tail_reply(path, hits));
        }
        if matches!(script, Script::MarkerMiss) && path.contains("/messages") {
            return Some(marker_miss_messages(hits));
        }
        if matches!(script, Script::CursorTail) && path.contains("/messages") {
            return Some(cursor_tail_messages(path, hits));
        }
        let view = scene(script, hits);
        if path.contains("/messages") {
            let total = view.items.len() as i64;
            if path.contains("after=") {
                let rest = view
                    .split
                    .map(|index| view.items[index..].to_vec())
                    .unwrap_or_default();
                return Some((200, message_page(&rest, false, None, total)));
            }
            if let Some(index) = view.split {
                return Some((
                    200,
                    message_page(&view.items[..index], true, Some("page2"), total),
                ));
            }
            return Some((200, message_page(&view.items, false, None, total)));
        }
        return Some((
            200,
            session_state(view.id, view.status, view.detail, view.with_pr),
        ));
    }
    Some((500, json!({"error": "unexpected"}).to_string()))
}

fn start_mock(script: Script) -> (String, Mock) {
    let server = tiny_http::Server::http("127.0.0.1:0").expect("bind mock");
    let addr = server.server_addr().to_ip().expect("ip listen");
    let hits = Arc::new(Mutex::new(Vec::new()));
    let stop = Arc::new(AtomicBool::new(false));
    let hits_t = Arc::clone(&hits);
    let stop_t = Arc::clone(&stop);
    let thread = thread::spawn(move || {
        while !stop_t.load(Ordering::SeqCst) {
            let mut req = match server.recv_timeout(Duration::from_millis(50)) {
                Ok(Some(req)) => req,
                _ => continue,
            };
            let path = req.url().to_string();
            let method = req.method().as_str().to_string();
            let mut body = String::new();
            let _ = req.as_reader().read_to_string(&mut body);
            let auth = req
                .headers()
                .iter()
                .find(|header| header.field.equiv("Authorization"))
                .map(|header| header.value.as_str().trim().to_string())
                .unwrap_or_default();
            let response = {
                let mut guard = hits_t.lock().unwrap();
                guard.push(Hit {
                    method: method.clone(),
                    path: path.clone(),
                    body,
                    auth,
                });
                reply(script, &method, &path, &guard)
            };
            if let Some((status, payload)) = response {
                let _ =
                    req.respond(tiny_http::Response::from_string(payload).with_status_code(status));
            }
        }
    });
    (
        format!("http://{addr}"),
        Mock {
            hits,
            stop,
            thread: Some(thread),
        },
    )
}

fn env_at(base: &str) -> ProviderEnv {
    let env = ProviderEnv::default();
    env.set("CADENCE_DEVIN_API_KEY", KEY);
    env.set("CADENCE_DEVIN_ORG_ID", ORG);
    env.set("CADENCE_DAEMON_ID", "daemon-1");
    env.set("CADENCE_DEVIN_API_BASE", base);
    env.set("CADENCE_DEVIN_POLL_INTERVAL_MS", "40");
    env.set("CADENCE_DEVIN_POLL_BUDGET_MS", "400");
    env
}

fn hooks(
    events: &Arc<Mutex<Vec<Value>>>,
    requests: &Arc<Mutex<Vec<ProviderRequest>>>,
) -> AdapterHooks {
    let events = Arc::clone(events);
    let requests = Arc::clone(requests);
    AdapterHooks {
        on_event: Box::new(move |_method, params| events.lock().unwrap().push(params)),
        on_request: Box::new(move |request| requests.lock().unwrap().push(request)),
    }
}

fn agent(params: Value) -> Agent {
    Agent {
        alias: "cloud-1".into(),
        uid: "agt-cloud-1".into(),
        provider: "devin".into(),
        endpoint_kind: "cloud".into(),
        role: "worker".into(),
        team_role: None,
        cwd: CWD.into(),
        sandbox: "read-only".into(),
        instructions: Some(format!("work in {CWD}")),
        thread_id: None,
        session_id: None,
        model: None,
        effort: None,
        pid: None,
        pid_start: None,
        endpoint: None,
        params: Some(params),
        model_selection: None,
        quota: None,
        generation: None,
        state: "starting".into(),
        enabled: true,
        gc_keep: false,
        archived_at: None,
        archived_by: None,
        archive_reason: None,
        lifecycle_rev: 0,
        error: None,
        created: 0.0,
        updated: 0.0,
    }
}

struct Harness {
    adapter: DevinCloudAdapter,
    mock: Mock,
    events: Arc<Mutex<Vec<Value>>>,
    requests: Arc<Mutex<Vec<ProviderRequest>>>,
}

fn adapter_for(script: Script) -> Harness {
    adapter_for_timed(script, "40", "400")
}

fn adapter_for_timed(script: Script, interval_ms: &str, budget_ms: &str) -> Harness {
    let (base, mock) = start_mock(script);
    let events = Arc::new(Mutex::new(Vec::new()));
    let requests = Arc::new(Mutex::new(Vec::new()));
    let env = env_at(&base);
    env.set("CADENCE_DEVIN_POLL_INTERVAL_MS", interval_ms);
    env.set("CADENCE_DEVIN_POLL_BUDGET_MS", budget_ms);
    let adapter = DevinCloudAdapter::new(hooks(&events, &requests), &env);
    Harness {
        adapter,
        mock,
        events,
        requests,
    }
}

fn assert_hygiene(adapter: &DevinCloudAdapter, hits: &[Hit], events: &[Value], params: &Value) {
    let log = adapter.log.lock().unwrap().clone();
    assert!(!log.contains(KEY), "provider log contained the api key");
    assert!(
        log.len() <= LOG_LIMIT + 8,
        "provider log grew without a bound"
    );
    assert!(
        !events.iter().any(|event| event.to_string().contains(KEY)),
        "event contained the api key"
    );
    assert!(
        !params.to_string().contains(KEY),
        "launch params contained the api key"
    );
    assert!(!hits.is_empty(), "expected at least one http call");
    for hit in hits {
        assert!(
            !hit.path.contains(KEY),
            "request path contained the api key"
        );
        assert!(
            !hit.body.contains(KEY),
            "request body contained the api key"
        );
        assert_eq!(hit.auth, format!("Bearer {KEY}"));
    }
}

fn hits_of(mock: &Mock) -> Vec<Hit> {
    mock.hits.lock().unwrap().drain(..).collect()
}

#[test]
fn create_binds_identity_default_limit_and_scrubs_the_host_path() {
    let Harness {
        adapter,
        mock,
        events,
        ..
    } = adapter_for(Script::Happy);
    let worker = agent(json!({
        "repos": ["favcrm/cadence"],
        "devin_mode": "fast",
        "tags": ["team"],
    }));
    let ident = adapter.open(&worker).unwrap();
    assert_eq!(ident.session_id, "devin-created");
    assert_eq!(ident.thread_id, "devin-created");
    assert_eq!(ident.generation.as_deref(), Some("devin-created"));
    assert_eq!(ident.pid, 0);
    assert_eq!(
        ident.endpoint.as_deref(),
        Some("https://app.devin.ai/sessions/devin-created")
    );
    let turn = adapter
        .run_turn(&format!("continue {CWD}"), "turn-1", &|_| {})
        .unwrap();
    assert_eq!(turn.status, "completed");
    assert!(turn.text.contains(&format!("SHA: {SHA}")));
    assert!(turn
        .text
        .contains("https://github.com/favcrm/cadence/pull/9"));
    let hits = hits_of(&mock);
    assert_hygiene(
        &adapter,
        &hits,
        &events.lock().unwrap(),
        worker.params.as_ref().unwrap(),
    );
    let create = hits
        .iter()
        .find(|hit| hit.method == "POST" && hit.path.ends_with("/sessions"))
        .expect("create");
    let body: Value = serde_json::from_str(&create.body).unwrap();
    assert_eq!(body["max_acu_limit"], json!(DEFAULT_MAX_ACU_LIMIT));
    assert_eq!(body["devin_mode"], "fast");
    assert_eq!(body["repos"], json!(["favcrm/cadence"]));
    assert!(body["prompt"].as_str().unwrap().contains("(session repo)"));
    assert!(!body["prompt"].as_str().unwrap().contains(CWD));
    let tags = body["tags"].as_array().unwrap();
    assert!(tags.iter().any(|tag| tag == "cadence:daemon-1"));
    assert!(tags.iter().any(|tag| tag == "team"));
    let message = hits
        .iter()
        .find(|hit| hit.method == "POST" && hit.path.contains("/messages"))
        .expect("message");
    assert!(message.body.contains("(session repo)"));
    assert!(!message.body.contains(CWD));
    let quota = adapter.quota_snapshot().unwrap();
    assert_eq!(quota["source"], "devin/session");
    assert_eq!(quota["data"]["accountId"], ORG);
    assert_eq!(quota["data"]["acus_consumed"], json!(1.25));
    assert!(!quota.to_string().contains(KEY));
    assert!(hits.iter().any(|hit| hit.path.contains("/repositories")));
    assert!(hits.iter().all(|hit| hit.method != "DELETE"));
}

#[test]
fn explicit_acu_limit_overrides_the_default() {
    let Harness { adapter, mock, .. } = adapter_for(Script::Happy);
    let worker = agent(json!({"repos": ["favcrm/cadence"], "max_acu_limit": 4}));
    adapter.open(&worker).unwrap();
    let hits = hits_of(&mock);
    let create = hits
        .iter()
        .find(|hit| hit.method == "POST" && hit.path.ends_with("/sessions"))
        .unwrap();
    let body: Value = serde_json::from_str(&create.body).unwrap();
    assert_eq!(body["max_acu_limit"], json!(4));
}

#[test]
fn missing_repo_is_refused_before_create() {
    let Harness { adapter, mock, .. } = adapter_for(Script::MissingRepo);
    let worker = agent(json!({"repos": ["favcrm/cadence", "favcrm/missing"]}));
    let err = adapter.open(&worker).pipe_err();
    assert_eq!(err.kind(), "rejected");
    let text = err.to_string();
    assert!(
        text.contains("not enabled in Devin git connection"),
        "{text}"
    );
    assert!(text.contains("favcrm/missing"), "{text}");
    let hits = hits_of(&mock);
    assert!(hits
        .iter()
        .any(|hit| hit.path.contains("filter_name=missing")));
    assert!(hits
        .iter()
        .all(|hit| !(hit.method == "POST" && hit.path.ends_with("/sessions"))));
}

#[test]
fn waiting_for_user_emits_one_request_and_respond_posts_the_answer() {
    let Harness {
        adapter,
        mock,
        requests,
        ..
    } = adapter_for(Script::Wait);
    let worker = agent(json!({"repos": ["favcrm/cadence"]}));
    adapter.open(&worker).unwrap();
    let turn = thread::scope(|scope| {
        let handle = scope.spawn(|| adapter.run_turn("do the task", "turn-1", &|_| {}));
        let start = std::time::Instant::now();
        while requests.lock().unwrap().is_empty() {
            assert!(
                start.elapsed() < Duration::from_secs(3),
                "no user-input request"
            );
            thread::sleep(Duration::from_millis(10));
        }
        let request = requests.lock().unwrap()[0].clone();
        assert_eq!(request.method, "devin/user_input");
        assert_eq!(request.params["text"], "which approach?");
        adapter
            .respond(&request.id, json!({"message": "ship it"}))
            .unwrap();
        handle.join().unwrap()
    })
    .unwrap();
    assert_eq!(turn.status, "completed");
    assert!(turn.text.contains(&format!("SHA: {SHA}")));
    assert_eq!(requests.lock().unwrap().len(), 1);
    let hits = hits_of(&mock);
    assert!(hits.iter().any(|hit| hit.body.contains("ship it")));
    assert_hygiene(&adapter, &hits, &[], worker.params.as_ref().unwrap());
}

#[test]
fn error_without_a_new_message_settles_failed() {
    let Harness {
        adapter,
        mock,
        requests,
        ..
    } = adapter_for(Script::ErrorQuiet);
    adapter
        .open(&agent(json!({"repos": ["favcrm/cadence"]})))
        .unwrap();
    let started = Instant::now();
    let turn = adapter.run_turn("do the task", "turn-1", &|_| {}).unwrap();
    assert_eq!(turn.status, "failed");
    assert!(
        started.elapsed() < Duration::from_millis(350),
        "error with no new message kept polling for {:?}",
        started.elapsed()
    );
    assert!(requests.lock().unwrap().is_empty());
    assert!(hits_of(&mock).iter().all(|hit| hit.method != "DELETE"));
    assert!(!adapter.disconnected());
}

#[test]
fn stale_terminal_state_does_not_settle_but_a_new_one_does() {
    for (status, detail) in [
        ("error", "error"),
        ("suspended", "out_of_quota"),
        ("suspended", "usage_limit_exceeded"),
    ] {
        let body = json!({"status": status, "status_detail": detail});
        assert!(
            matches!(phase_of(&body, false, ""), Phase::Failed),
            "{status}/{detail} should fail"
        );
        assert!(
            matches!(phase_of(&body, true, ""), Phase::Running),
            "{status}/{detail} leftover should not settle"
        );
    }
    let suspended = json!({"status": "suspended", "status_detail": "user_request"});
    assert!(matches!(
        phase_of(&suspended, false, ""),
        Phase::Interrupted
    ));
    let finished = json!({"status": "exit", "status_detail": "finished"});
    assert!(matches!(phase_of(&finished, false, ""), Phase::Done));
    let blocked = json!({"status": "running", "status_detail": "blocked"});
    assert!(
        matches!(phase_of(&blocked, false, ""), Phase::Wait),
        "blocked is a wait, not a failure"
    );
    let waiting = json!({"status": "running", "status_detail": "waiting_for_user"});
    assert!(matches!(
        phase_of(&waiting, true, "previous question"),
        Phase::Running
    ));
    assert!(matches!(
        phase_of(&waiting, false, "previous question"),
        Phase::Wait
    ));
    let sha = format!("done\nSHA: {SHA}");
    assert!(matches!(phase_of(&waiting, false, &sha), Phase::Done));
}

#[test]
fn waiting_for_user_with_a_sha_line_completes() {
    let Harness {
        adapter,
        requests,
        mock: _mock,
        ..
    } = adapter_for(Script::ShaWait);
    adapter
        .open(&agent(json!({"repos": ["favcrm/cadence"]})))
        .unwrap();
    let turn = adapter.run_turn("do the task", "turn-1", &|_| {}).unwrap();
    assert_eq!(turn.status, "completed");
    assert!(turn.text.contains(&format!("SHA: {SHA}")), "{}", turn.text);
    assert!(requests.lock().unwrap().is_empty());
}

#[test]
fn messages_follow_the_cursor_and_the_session_has_no_messages_field() {
    let raw = session_state("devin-created", "running", "finished", true);
    let parsed: Value = serde_json::from_str(&raw).unwrap();
    assert!(parsed.get("messages").is_none(), "{raw}");
    assert!(parsed.get("pull_requests").is_some());
    let Harness { adapter, mock, .. } = adapter_for(Script::Paged);
    adapter
        .open(&agent(json!({"repos": ["favcrm/cadence"]})))
        .unwrap();
    let turn = adapter.run_turn("do the task", "turn-1", &|_| {}).unwrap();
    assert_eq!(turn.status, "completed");
    assert!(turn.text.contains(&format!("SHA: {SHA}")), "{}", turn.text);
    assert!(turn
        .text
        .contains("https://github.com/favcrm/cadence/pull/9"));
    let hits = hits_of(&mock);
    assert!(hits.iter().any(|hit| {
        hit.method == "GET" && hit.path.contains("/messages") && hit.path.contains("after=")
    }));
    assert!(hits.iter().any(|hit| {
        hit.method == "GET" && hit.path.contains("/sessions/") && !hit.path.contains("/messages")
    }));
}

#[test]
fn marker_capture_miss_does_not_bind_an_older_sha() {
    let Harness { adapter, mock, .. } = adapter_for(Script::MarkerMiss);
    adapter
        .open(&agent(json!({"repos": ["favcrm/cadence"]})))
        .unwrap();
    let first = adapter.run_turn("revision one", "turn-1", &|_| {}).unwrap();
    assert!(first.text.contains(SHA), "{}", first.text);
    // The log was complete after turn 1, but turn 2's own refresh
    // failed. That older baseline is not enough to post on.
    let Err(err) = adapter.run_turn("revision two", "turn-2", &|_| {}) else {
        panic!("turn 2 posted on a stale baseline");
    };
    assert!(matches!(err, crate::error::Error::PreWrite(_)), "{err}");
    assert!(!err.to_string().contains(SHA), "{err}");
    let posts = message_posts(&mock.hits.lock().unwrap());
    assert_eq!(posts, 1, "turn 2 posted without a fresh complete log");
}

#[test]
fn poll_uses_the_stored_messages_cursor() {
    let Harness { adapter, mock, .. } = adapter_for(Script::CursorTail);
    adapter
        .open(&agent(json!({"repos": ["favcrm/cadence"]})))
        .unwrap();
    let turn = adapter.run_turn("do the task", "turn-1", &|_| {}).unwrap();
    assert!(turn.text.contains(SHA), "{}", turn.text);
    let before = mock.hits.lock().unwrap().len();
    adapter.poll_settled().unwrap();
    let hits = mock.hits.lock().unwrap();
    let messages: Vec<_> = hits[before..]
        .iter()
        .filter(|hit| hit.method == "GET" && hit.path.contains("/messages"))
        .collect();
    assert_eq!(messages.len(), 1, "poll refetched message history");
    assert!(
        messages[0].path.contains("after=cur-stored"),
        "{}",
        messages[0].path
    );
}

#[test]
fn messages_past_two_thousand_are_seen() {
    let Harness { adapter, mock, .. } = adapter_for_timed(Script::DeepTail, "10", "3000");
    adapter
        .open(&agent(json!({"repos": ["favcrm/cadence"]})))
        .unwrap();
    let turn = adapter.run_turn("do the task", "turn-1", &|_| {}).unwrap();
    assert_eq!(turn.status, "completed");
    assert!(turn.text.contains(SHA), "{}", turn.text);
    let hits = hits_of(&mock);
    assert!(
        hits.iter().any(|hit| hit.path.contains("after=p20")),
        "the page after 2,000 messages was never requested"
    );
}

#[test]
fn turn_text_accumulates_across_a_page_boundary() {
    const SHA_X: &str = "abcdef0123456789abcdef0123456789abcdef01";
    let Harness {
        adapter,
        requests,
        mock: _mock,
        ..
    } = adapter_for(Script::Straddle);
    adapter
        .open(&agent(json!({"repos": ["favcrm/cadence"]})))
        .unwrap();
    let turn = adapter.run_turn("do the task", "turn-1", &|_| {}).unwrap();
    assert_eq!(turn.status, "completed");
    assert!(
        turn.text.contains(SHA_X),
        "page boundary dropped the SHA: {}",
        turn.text
    );
    assert!(
        requests.lock().unwrap().is_empty(),
        "straddle raised user_input instead of completing"
    );
}

#[test]
fn catch_up_past_eight_hundred_does_not_bind_an_old_sha() {
    let Harness { adapter, mock, .. } = adapter_for_timed(Script::OldSha, "10", "3000");
    adapter
        .open(&agent(json!({"repos": ["favcrm/cadence"]})))
        .unwrap();
    let result = adapter.run_turn("do the task", "turn-1", &|_| {});
    match &result {
        Ok(turn) => assert!(
            !turn.text.contains(SHA),
            "turn completed with a pre-post SHA: {}",
            turn.text
        ),
        Err(err) => assert!(!err.to_string().contains(SHA), "{err}"),
    }
    let hits = hits_of(&mock);
    let posted = hits
        .iter()
        .position(|hit| hit.method == "POST" && hit.path.contains("/messages"))
        .expect("catch-up completed, so the message was posted");
    let pages = hits[..posted]
        .iter()
        .filter(|hit| hit.method == "GET" && hit.path.contains("/messages"))
        .count();
    assert!(
        pages >= 9,
        "catch-up posted after {pages} pages; message 850 must be in the baseline"
    );
}

#[test]
fn marker_sync_failure_is_prewrite_and_posts_nothing() {
    let Harness { adapter, mock, .. } = adapter_for_timed(Script::SyncFail, "10", "200");
    adapter
        .open(&agent(json!({"repos": ["favcrm/cadence"]})))
        .unwrap();
    let err = adapter
        .run_turn("do the task", "turn-1", &|_| {})
        .pipe_err();
    assert_eq!(err.kind(), "rejected", "{err}");
    assert!(matches!(err, crate::error::Error::PreWrite(_)), "{err}");
    assert!(err.to_string().contains("nothing posted"), "{err}");
    let posts = hits_of(&mock)
        .iter()
        .filter(|hit| hit.method == "POST" && hit.path.contains("/messages"))
        .count();
    assert_eq!(posts, 0);
}

#[test]
fn leftover_waiting_for_user_does_not_raise_the_previous_message() {
    let Harness {
        adapter,
        requests,
        mock: _mock,
        ..
    } = adapter_for(Script::StaleWait);
    adapter
        .open(&agent(json!({"repos": ["favcrm/cadence"]})))
        .unwrap();
    let err = adapter
        .run_turn("do the task", "turn-1", &|_| {})
        .pipe_err();
    assert_eq!(err.kind(), "unknown", "{err}");
    let raised = requests.lock().unwrap().clone();
    assert!(
        raised.is_empty(),
        "stale waiting_for_user raised {:?}",
        raised
            .iter()
            .map(|request| request.params.clone())
            .collect::<Vec<_>>()
    );
}

#[test]
fn error_detail_fails_the_turn_without_killing_the_session() {
    let Harness { adapter, mock, .. } = adapter_for(Script::ErrorDetail);
    adapter
        .open(&agent(json!({"repos": ["favcrm/cadence"]})))
        .unwrap();
    let turn = adapter.run_turn("do the task", "turn-1", &|_| {}).unwrap();
    assert_eq!(turn.status, "failed");
    assert!(turn.text.contains("boom"));
    assert!(hits_of(&mock).iter().all(|hit| hit.method != "DELETE"));
    assert!(!adapter.disconnected());
}

#[test]
fn interrupted_detail_returns_an_interrupted_turn() {
    let Harness { adapter, mock, .. } = adapter_for(Script::Interrupted);
    adapter
        .open(&agent(json!({"repos": ["favcrm/cadence"]})))
        .unwrap();
    let turn = adapter.run_turn("do the task", "turn-1", &|_| {}).unwrap();
    assert_eq!(turn.status, "interrupted");
    assert!(hits_of(&mock).iter().all(|hit| hit.method != "DELETE"));
}

#[test]
fn rate_limit_during_poll_holds_state_and_does_not_terminate() {
    let Harness { adapter, mock, .. } = adapter_for(Script::RateLimit);
    adapter
        .open(&agent(json!({"repos": ["favcrm/cadence"]})))
        .unwrap();
    let err = adapter
        .run_turn("do the task", "turn-1", &|_| {})
        .pipe_err();
    assert_eq!(err.kind(), "unknown");
    let text = err.to_string();
    assert!(text.contains("held last state (working)"), "{text}");
    assert!(text.contains("[redacted]"), "{text}");
    assert!(!text.contains(KEY), "poll error leaked the api key");
    assert!(!adapter.disconnected());
    let hits = hits_of(&mock);
    assert!(hits.iter().all(|hit| hit.method != "DELETE"));
    assert!(!adapter.log.lock().unwrap().contains(KEY));
}

#[test]
fn poll_server_error_is_held_and_scrubbed() {
    let Harness { adapter, mock, .. } = adapter_for(Script::Poll500);
    adapter
        .open(&agent(json!({"repos": ["favcrm/cadence"]})))
        .unwrap();
    let err = adapter
        .run_turn("do the task", "turn-1", &|_| {})
        .pipe_err();
    assert_eq!(err.kind(), "unknown");
    assert!(!err.to_string().contains(KEY));
    assert!(err.to_string().contains("[redacted]"));
    assert!(hits_of(&mock).iter().all(|hit| hit.method != "DELETE"));
    assert!(!adapter.disconnected());
}

#[test]
fn create_server_error_is_scrubbed_and_does_not_bind_a_session() {
    let Harness {
        adapter,
        mock,
        events,
        ..
    } = adapter_for(Script::Create500);
    let worker = agent(json!({"repos": ["favcrm/cadence"]}));
    let err = adapter.open(&worker).pipe_err();
    assert_eq!(err.kind(), "provider");
    assert!(
        !err.to_string().contains(KEY),
        "create error leaked the api key"
    );
    assert!(err.to_string().contains("[redacted]"));
    assert!(adapter.quota_snapshot().is_none());
    let hits = hits_of(&mock);
    assert!(hits.iter().all(|hit| hit.method != "DELETE"));
    assert!(hits
        .iter()
        .all(|hit| !hit.path.contains("/sessions/devin-")));
    assert_hygiene(
        &adapter,
        &hits,
        &events.lock().unwrap(),
        worker.params.as_ref().unwrap(),
    );
}

#[test]
fn missing_credentials_refuse_before_http() {
    let env = ProviderEnv::default();
    env.set("CADENCE_DEVIN_API_KEY", "");
    env.set("CADENCE_DEVIN_ORG_ID", " ");
    env.set("CADENCE_DEVIN_API_BASE", "http://127.0.0.1:9");
    let adapter = DevinCloudAdapter::new(
        hooks(
            &Arc::new(Mutex::new(Vec::new())),
            &Arc::new(Mutex::new(Vec::new())),
        ),
        &env,
    );
    let err = adapter.open(&agent(json!({}))).pipe_err();
    assert_eq!(err.kind(), "rejected");
    let text = err.to_string();
    assert!(text.contains("DEVIN_API_KEY"), "{text}");
    assert!(text.contains("DEVIN_ORG_ID"), "{text}");
    assert!(!text.contains(KEY));
}

#[test]
fn adopt_gets_the_recorded_session_and_refuses_a_mismatch() {
    let Harness { adapter, mock, .. } = adapter_for(Script::AdoptMismatch);
    let err = adapter
        .open(&agent(json!({"session": "devin-want"})))
        .pipe_err();
    assert!(err.to_string().contains("GenerationMismatch"), "{}", err);
    assert!(err.to_string().contains("devin-want"));
    assert!(err.to_string().contains("devin-other"));
    let hits = hits_of(&mock);
    assert!(hits
        .iter()
        .any(|hit| hit.method == "GET" && hit.path.contains("devin-want")));
    assert!(hits.iter().all(|hit| hit.method != "POST"));
}

#[test]
fn adopt_404_is_a_mismatch_not_a_new_session() {
    let Harness { adapter, mock, .. } = adapter_for(Script::Adopt404);
    let err = adapter
        .open(&agent(json!({"session": "devin-gone"})))
        .pipe_err();
    assert!(err.to_string().contains("GenerationMismatch"));
    assert!(err.to_string().contains("absent"));
    assert!(hits_of(&mock).iter().all(|hit| hit.method != "POST"));
}

#[test]
fn adopt_match_reuses_the_session_without_creating() {
    let Harness { adapter, mock, .. } = adapter_for(Script::AdoptOk);
    let ident = adapter
        .open(&agent(json!({"session": "devin-keep"})))
        .unwrap();
    assert_eq!(ident.session_id, "devin-keep");
    assert_eq!(ident.generation.as_deref(), Some("devin-keep"));
    assert_eq!(
        ident.endpoint.as_deref(),
        Some("https://app.devin.ai/sessions/devin-keep")
    );
    let hits = hits_of(&mock);
    assert!(hits
        .iter()
        .any(|hit| hit.method == "GET" && hit.path.contains("devin-keep")));
    assert!(hits.iter().all(|hit| hit.method != "POST"));
}

#[test]
fn open_adopted_refuses_a_generation_mismatch_without_http() {
    let Harness { adapter, mock, .. } = adapter_for(Script::AdoptOk);
    let err = adapter
        .open_adopted(
            &agent(json!({})),
            &AdoptEntry {
                alias: "cloud-1".into(),
                message_id: "m1".into(),
                turn_id: "t1".into(),
                generation: "devin-a".into(),
                pane_pid: 0,
                native_session: "devin-b".into(),
            },
        )
        .pipe_err();
    assert!(err.to_string().contains("GenerationMismatch"));
    assert!(hits_of(&mock).is_empty(), "mismatch must not call the api");
}

#[test]
fn open_adopted_binds_the_recorded_session() {
    let Harness { adapter, mock, .. } = adapter_for(Script::AdoptOk);
    let ident = adapter
        .open_adopted(
            &agent(json!({})),
            &AdoptEntry {
                alias: "cloud-1".into(),
                message_id: "m1".into(),
                turn_id: "t1".into(),
                generation: "devin-keep".into(),
                pane_pid: 0,
                native_session: "devin-keep".into(),
            },
        )
        .unwrap();
    assert_eq!(ident.generation.as_deref(), Some("devin-keep"));
    assert!(hits_of(&mock).iter().all(|hit| hit.method != "POST"));
}

#[test]
fn interrupt_deletes_close_archives_and_detach_is_silent() {
    let Harness { adapter, mock, .. } = adapter_for(Script::Happy);
    adapter
        .open(&agent(json!({"repos": ["favcrm/cadence"]})))
        .unwrap();
    let before = mock.hits.lock().unwrap().len();
    adapter.detach();
    assert_eq!(mock.hits.lock().unwrap().len(), before);
    adapter.release.store(false, Ordering::SeqCst);
    adapter.close();
    assert!(mock
        .hits
        .lock()
        .unwrap()
        .iter()
        .any(|hit| hit.path.ends_with("/archive")));
    assert!(mock
        .hits
        .lock()
        .unwrap()
        .iter()
        .all(|hit| hit.method != "DELETE"));
}

#[test]
fn interrupt_terminates_the_remote_session() {
    let Harness { adapter, mock, .. } = adapter_for(Script::Happy);
    adapter
        .open(&agent(json!({"repos": ["favcrm/cadence"]})))
        .unwrap();
    adapter.interrupt();
    assert!(mock
        .hits
        .lock()
        .unwrap()
        .iter()
        .any(|hit| hit.method == "DELETE"));
    let before = mock.hits.lock().unwrap().len();
    adapter.close();
    assert_eq!(
        mock.hits.lock().unwrap().len(),
        before,
        "archive must not follow a terminate"
    );
}

#[test]
fn factory_builds_devin_cloud_and_rejects_other_providers() {
    let (base, mock) = start_mock(Script::Happy);
    let events = Arc::new(Mutex::new(Vec::new()));
    let requests = Arc::new(Mutex::new(Vec::new()));
    let env = env_at(&base);
    let mut worker = agent(json!({"repos": ["favcrm/cadence"]}));
    let log = std::env::temp_dir().join(format!("cad243-cloud-{}.log", std::process::id()));
    let _ = std::fs::remove_file(&log);
    let built = build(&worker, hooks(&events, &requests), &log, &env, None).unwrap();
    let ident = built.open(&worker).unwrap();
    assert_eq!(ident.session_id, "devin-created");
    assert!(
        !log.exists(),
        "cloud adapter must not write the provider log file"
    );
    worker.provider = "claude".into();
    let err = build(
        &worker,
        hooks(&events, &requests),
        Path::new("unused.log"),
        &env,
        None,
    )
    .pipe_err()
    .to_string();
    assert!(err.contains("cloud"), "{err}");
    assert!(err.contains("claude"), "{err}");
    drop(mock);
}

#[test]
fn poll_transport_reset_holds_without_deleting() {
    let hits = Arc::new(Mutex::new(Vec::new()));
    let session_gets = Arc::new(AtomicUsize::new(0));
    let stop = Arc::new(AtomicBool::new(false));
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    listener.set_nonblocking(true).unwrap();
    let addr = listener.local_addr().unwrap();
    let hits_t = Arc::clone(&hits);
    let gets_t = Arc::clone(&session_gets);
    let stop_t = Arc::clone(&stop);
    let thread = thread::spawn(move || {
        while !stop_t.load(Ordering::SeqCst) {
            let mut stream = match listener.accept() {
                Ok((stream, _)) => stream,
                Err(err) if err.kind() == std::io::ErrorKind::WouldBlock => {
                    thread::sleep(Duration::from_millis(10));
                    continue;
                }
                Err(_) => break,
            };
            stream.set_read_timeout(Some(Duration::from_secs(2))).ok();
            let Ok((method, path, auth, body)) = read_http(&mut stream) else {
                continue;
            };
            let session_get = method == "GET" && path.contains("/sessions/");
            let n = if session_get {
                gets_t.fetch_add(1, Ordering::SeqCst)
            } else {
                0
            };
            // The pre-post session GET and its messages page succeed.
            // Later session reads reset, which is a held poll.
            let reset = session_get && n >= 2;
            hits_t.lock().unwrap().push(Hit {
                method,
                path: path.clone(),
                body,
                auth,
            });
            if reset {
                let _ = stream.shutdown(Shutdown::Both);
                continue;
            }
            let payload = if path.contains("/repositories") {
                json!({"repositories": [{"name": "cadence", "owner": "favcrm"}]}).to_string()
            } else if path.ends_with("/sessions") {
                created_body("devin-created")
            } else if path.contains("/messages") {
                message_page(&[], false, None, 0)
            } else if path.contains("/sessions/") {
                session_state("devin-created", "running", "working", false)
            } else {
                json!({"ok": true}).to_string()
            };
            let _ = write_http(&mut stream, 200, "OK", &payload);
        }
    });
    let adapter = DevinCloudAdapter::new(
        hooks(
            &Arc::new(Mutex::new(Vec::new())),
            &Arc::new(Mutex::new(Vec::new())),
        ),
        &env_at(&format!("http://{addr}")),
    );
    adapter
        .open(&agent(json!({"repos": ["favcrm/cadence"]})))
        .unwrap();
    let err = adapter
        .run_turn("do the task", "turn-1", &|_| {})
        .pipe_err();
    assert_eq!(err.kind(), "unknown");
    let text = err.to_string();
    assert!(text.contains("held last state"), "{text}");
    assert!(!text.contains(KEY), "transport error leaked the api key");
    assert!(!adapter.disconnected());
    let recorded = hits.lock().unwrap();
    assert!(recorded.iter().all(|hit| hit.method != "DELETE"));
    assert!(recorded
        .iter()
        .all(|hit| !hit.body.contains(KEY) && !hit.path.contains(KEY)));
    assert!(recorded
        .iter()
        .all(|hit| hit.auth == format!("Bearer {KEY}")));
    drop(recorded);
    stop.store(true, Ordering::SeqCst);
    let _ = thread.join();
}

#[test]
fn bounded_cuts_on_a_char_boundary() {
    let text = format!("{}你tail", "a".repeat(179));
    let out = bounded(&text);
    assert!(out.contains('你'), "{out}");
    assert!(out.ends_with('…'), "{out}");
    assert!(std::str::from_utf8(out.as_bytes()).is_ok());
    assert!(out.chars().count() <= 181, "{}", out.chars().count());
}

#[test]
fn log_note_is_scrubbed_and_bounded() {
    let Harness {
        adapter,
        mock: _mock,
        ..
    } = adapter_for(Script::Happy);
    for _ in 0..400 {
        adapter.note(&format!("provider said {KEY}"));
    }
    let log = adapter.log.lock().unwrap().clone();
    assert!(log.contains("[redacted]"), "{log}");
    assert!(!log.contains(KEY), "{log}");
    assert!(log.len() <= LOG_LIMIT + 8, "{}", log.len());
}

#[test]
fn later_turn_does_not_bind_an_earlier_sha() {
    let Harness {
        adapter,
        mock: _mock,
        ..
    } = adapter_for(Script::StaleSha);
    adapter
        .open(&agent(json!({"repos": ["favcrm/cadence"]})))
        .unwrap();
    let first = adapter.run_turn("revision one", "turn-1", &|_| {}).unwrap();
    assert!(first.text.contains(SHA), "{}", first.text);
    let second = adapter.run_turn("revision two", "turn-2", &|_| {}).unwrap();
    assert!(
        !second.text.contains(SHA),
        "revision 2 bound revision 1's SHA: {}",
        second.text
    );
    assert!(
        second.text.contains("revision two has no trailer"),
        "{}",
        second.text
    );
}

#[test]
fn preflight_429_retries_and_does_not_reject() {
    let Harness { adapter, mock, .. } = adapter_for(Script::Preflight429);
    let ident = adapter
        .open(&agent(json!({"repos": ["favcrm/cadence"]})))
        .unwrap();
    assert_eq!(ident.session_id, "devin-created");
    let checks = mock
        .hits
        .lock()
        .unwrap()
        .iter()
        .filter(|hit| hit.path.contains("/repositories"))
        .count();
    assert!(checks >= 2, "expected a retried preflight, saw {checks}");
}

#[test]
fn create_429_is_not_unknown() {
    let Harness {
        adapter,
        mock: _mock,
        ..
    } = adapter_for(Script::Create429);
    let ident = adapter
        .open(&agent(json!({"repos": ["favcrm/cadence"]})))
        .unwrap();
    assert_eq!(ident.session_id, "devin-created");
    let Harness {
        adapter,
        mock: _mock,
        ..
    } = adapter_for(Script::Create429Forever);
    let err = adapter
        .open(&agent(json!({"repos": ["favcrm/cadence"]})))
        .pipe_err();
    assert_ne!(err.kind(), "unknown", "{err}");
    let text = err.to_string();
    assert!(text.contains("nothing created"), "{text}");
    assert!(!text.contains(KEY), "{text}");
}

#[test]
fn create_timeout_adopts_the_owned_tag() {
    let hits = Arc::new(Mutex::new(Vec::new()));
    let stop = Arc::new(AtomicBool::new(false));
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    listener.set_nonblocking(true).unwrap();
    let addr = listener.local_addr().unwrap();
    let hits_t = Arc::clone(&hits);
    let stop_t = Arc::clone(&stop);
    let thread = thread::spawn(move || {
        while !stop_t.load(Ordering::SeqCst) {
            let mut stream = match listener.accept() {
                Ok((stream, _)) => stream,
                Err(err) if err.kind() == std::io::ErrorKind::WouldBlock => {
                    thread::sleep(Duration::from_millis(10));
                    continue;
                }
                Err(_) => break,
            };
            stream.set_read_timeout(Some(Duration::from_secs(2))).ok();
            let Ok((method, path, auth, body)) = read_http(&mut stream) else {
                continue;
            };
            let posts = {
                let mut guard = hits_t.lock().unwrap();
                guard.push(Hit {
                    method: method.clone(),
                    path: path.clone(),
                    body,
                    auth,
                });
                guard
                    .iter()
                    .filter(|hit| hit.method == "POST" && hit.path.ends_with("/sessions"))
                    .count()
            };
            if method == "POST" && path.ends_with("/sessions") && posts == 1 {
                let _ = stream.shutdown(Shutdown::Both);
                continue;
            }
            let claim = {
                let guard = hits_t.lock().unwrap();
                guard
                    .iter()
                    .rev()
                    .find(|hit| hit.method == "POST" && hit.path.ends_with("/sessions"))
                    .and_then(|hit| serde_json::from_str::<Value>(&hit.body).ok())
                    .and_then(|body| {
                        body.get("tags").and_then(Value::as_array).and_then(|tags| {
                            tags.iter().find_map(|tag| {
                                tag.as_str()
                                    .filter(|text| text.starts_with("cadence-agent:"))
                                    .map(str::to_string)
                            })
                        })
                    })
                    .unwrap_or_default()
            };
            let payload = if path.contains("/repositories") {
                json!({"repositories": [{"name": "cadence", "owner": "favcrm"}]}).to_string()
            } else if path.contains("filter_tag=") {
                json!({"sessions": [
                    {
                        "session_id": "devin-other",
                        "tags": ["cadence:daemon-1", "cadence-agent:other-worker:ffff"]
                    },
                    {
                        "session_id": "devin-recovered",
                        "tags": ["cadence:daemon-1", claim]
                    }
                ]})
                .to_string()
            } else if path.contains("/sessions/devin-other") {
                session_body("devin-other", "working", "")
            } else if path.contains("/sessions/devin-recovered") {
                session_body("devin-recovered", "working", "")
            } else {
                created_body("devin-created")
            };
            let _ = write_http(&mut stream, 200, "OK", &payload);
        }
    });
    let adapter = DevinCloudAdapter::new(
        hooks(
            &Arc::new(Mutex::new(Vec::new())),
            &Arc::new(Mutex::new(Vec::new())),
        ),
        &env_at(&format!("http://{addr}")),
    );
    let ident = adapter
        .open(&agent(json!({"repos": ["favcrm/cadence"]})))
        .unwrap();
    assert_eq!(ident.session_id, "devin-recovered");
    let recorded = hits.lock().unwrap();
    let create = recorded
        .iter()
        .find(|hit| hit.method == "POST" && hit.path.ends_with("/sessions"))
        .expect("create post");
    assert!(
        create.body.contains("cadence-agent:cloud-1:"),
        "create tag was not agent-specific: {}",
        create.body
    );
    let lookup = recorded
        .iter()
        .find(|hit| hit.path.contains("filter_tag="))
        .expect("owner lookup");
    assert!(
        lookup.path.contains("cadence-agent"),
        "lookup did not search the agent tag: {}",
        lookup.path
    );
    assert!(
        !lookup.path.contains("other-worker"),
        "lookup searched another agent's tag: {}",
        lookup.path
    );
    assert_eq!(
        recorded
            .iter()
            .filter(|hit| hit.method == "POST" && hit.path.ends_with("/sessions"))
            .count(),
        1,
        "a timed-out create must not start a second session"
    );
    assert!(recorded
        .iter()
        .all(|hit| !hit.path.contains("/sessions/devin-other")));
    drop(recorded);
    stop.store(true, Ordering::SeqCst);
    let _ = thread.join();
}

#[test]
fn create_timeout_does_not_adopt_another_agents_session() {
    let stop = Arc::new(AtomicBool::new(false));
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    listener.set_nonblocking(true).unwrap();
    let addr = listener.local_addr().unwrap();
    let stop_t = Arc::clone(&stop);
    let thread = thread::spawn(move || {
        while !stop_t.load(Ordering::SeqCst) {
            let mut stream = match listener.accept() {
                Ok((stream, _)) => stream,
                Err(err) if err.kind() == std::io::ErrorKind::WouldBlock => {
                    thread::sleep(Duration::from_millis(10));
                    continue;
                }
                Err(_) => break,
            };
            stream.set_read_timeout(Some(Duration::from_secs(2))).ok();
            let Ok((method, path, _, _)) = read_http(&mut stream) else {
                continue;
            };
            if method == "POST" && path.ends_with("/sessions") {
                let _ = stream.shutdown(Shutdown::Both);
                continue;
            }
            let payload = if path.contains("/repositories") {
                json!({"repositories": [{"name": "cadence", "owner": "favcrm"}]}).to_string()
            } else if path.contains("filter_tag=") {
                json!({"sessions": [{
                    "session_id": "devin-other",
                    "tags": ["cadence:daemon-1", "cadence-agent:other-worker:ffff"]
                }]})
                .to_string()
            } else if path.contains("/sessions/devin-other") {
                session_body("devin-other", "working", "")
            } else {
                created_body("devin-created")
            };
            let _ = write_http(&mut stream, 200, "OK", &payload);
        }
    });
    let adapter = DevinCloudAdapter::new(
        hooks(
            &Arc::new(Mutex::new(Vec::new())),
            &Arc::new(Mutex::new(Vec::new())),
        ),
        &env_at(&format!("http://{addr}")),
    );
    let err = adapter
        .open(&agent(json!({"repos": ["favcrm/cadence"]})))
        .pipe_err();
    assert_eq!(err.kind(), "provider", "{err}");
    let text = err.to_string();
    assert!(text.contains("no owned session"), "{text}");
    assert!(!text.contains("devin-other"), "{text}");
    stop.store(true, Ordering::SeqCst);
    let _ = thread.join();
}

fn read_http(stream: &mut TcpStream) -> std::io::Result<(String, String, String, String)> {
    let mut buf = Vec::new();
    let mut tmp = [0u8; 1024];
    let header_end = loop {
        let n = stream.read(&mut tmp)?;
        if n == 0 {
            return Err(std::io::Error::new(
                std::io::ErrorKind::UnexpectedEof,
                "eof",
            ));
        }
        buf.extend_from_slice(&tmp[..n]);
        if let Some(pos) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
            break pos;
        }
        if buf.len() > 64 * 1024 {
            return Err(std::io::Error::new(
                std::io::ErrorKind::InvalidData,
                "headers",
            ));
        }
    };
    let header = String::from_utf8_lossy(&buf[..header_end]).to_string();
    let mut rest = buf[header_end + 4..].to_vec();
    let content_len = header
        .lines()
        .find_map(|line| {
            let (name, value) = line.split_once(':')?;
            if name.eq_ignore_ascii_case("content-length") {
                value.trim().parse::<usize>().ok()
            } else {
                None
            }
        })
        .unwrap_or(0);
    while rest.len() < content_len {
        let n = stream.read(&mut tmp)?;
        if n == 0 {
            break;
        }
        rest.extend_from_slice(&tmp[..n]);
    }
    let body = String::from_utf8_lossy(&rest[..content_len.min(rest.len())]).into_owned();
    let request = header.lines().next().unwrap_or("");
    let mut parts = request.split_whitespace();
    let method = parts.next().unwrap_or("").to_string();
    let path = parts.next().unwrap_or("").to_string();
    let auth = header
        .lines()
        .find_map(|line| {
            let (name, value) = line.split_once(':')?;
            name.eq_ignore_ascii_case("authorization")
                .then(|| value.trim().to_string())
        })
        .unwrap_or_default();
    Ok((method, path, auth, body))
}

fn write_http(
    stream: &mut TcpStream,
    status: u16,
    reason: &str,
    body: &str,
) -> std::io::Result<()> {
    let payload = format!(
        "HTTP/1.1 {status} {reason}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
        body.len()
    );
    stream.write_all(payload.as_bytes())
}
