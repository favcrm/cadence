#[allow(unused_imports)]
use super::*;

#[cfg(test)]
mod cad1247_tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt;

    /// CAD-1247: the resolver the daemon-start warning and
    /// `doctor --host` share — bare `pi` resolves on PATH, names the
    /// PATH when absent; `CADENCE_PI_COMMAND` names its own program.
    #[test]
    fn pi_launch_command_resolution() {
        let env = ProviderEnv::default();
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().to_str().unwrap().to_string();
        assert!(resolve_pi_launch_command(&env, Some(&path)).is_err());
        let pi = dir.path().join("pi");
        std::fs::write(&pi, "#!/bin/sh\n").unwrap();
        let mut mode = pi.metadata().unwrap().permissions();
        mode.set_mode(0o755);
        std::fs::set_permissions(&pi, mode).unwrap();
        assert_eq!(
            resolve_pi_launch_command(&env, Some(&path)).as_deref().ok(),
            Some(pi.as_path())
        );
        let relative_dir = tempfile::Builder::new()
            .prefix(".cad1247-resolution-")
            .tempdir_in(".")
            .unwrap();
        let relative_root = Path::new(".").join(relative_dir.path().file_name().unwrap());
        let relative_pi = relative_root.join("pi");
        std::fs::copy(&pi, &relative_pi).unwrap();
        let relative_path = relative_root.to_str().unwrap();
        assert!(!relative_pi.is_absolute());
        assert!(resolve_pi_launch_command(&env, Some(relative_path))
            .unwrap_err()
            .contains("indeterminate"));
        assert_eq!(
            resolve_pi_launch_command(&env, Some(&format!("{path}:{relative_path}"))).unwrap(),
            pi
        );
        assert!(
            resolve_pi_launch_command(&env, Some(&format!("{relative_path}:{path}")))
                .unwrap_err()
                .contains("indeterminate")
        );
        env.set("CADENCE_PI_COMMAND", relative_pi.to_str().unwrap());
        assert!(resolve_pi_launch_command(&env, Some(&path))
            .unwrap_err()
            .contains("indeterminate"));
        env.set("CADENCE_PI_COMMAND", "/missing/pi --flag");
        assert!(resolve_pi_launch_command(&env, Some(&path)).is_err());
        env.set("CADENCE_PI_COMMAND", "/bin/true --flag");
        assert_eq!(
            resolve_pi_launch_command(&env, Some(&path)).as_deref().ok(),
            Some(Path::new("/bin/true"))
        );
    }
}

#[cfg(test)]
mod cad1098_tests {
    use super::*;
    use crate::master::Profile::{App, Home};

    fn heads(rules: &[Value]) -> Vec<String> {
        rules
            .iter()
            .map(|r| r["argv"][0].as_str().unwrap_or_default().to_string())
            .collect()
    }

    /// CAD-1098 Gate 1 (acceptance): the Pi guard's rules are chosen by
    /// the session profile, and the file `open` writes for each session
    /// carries ONLY that profile's rules — an app session's guard, then a
    /// Home one over it, then an app one again: nothing carries over.
    ///
    /// Guard: `master::allowed_tools(profile)` in `pi_guard_rules`, and the
    /// `profile` threaded through `write_pi_guard`.
    #[test]
    fn cad1098_pi_guard_rules_follow_the_session_profile() {
        let (home, app) = (pi_guard_rules(Home), pi_guard_rules(App));
        assert!(heads(&home).iter().any(|h| h == "issue"));
        assert!(!app.is_empty());
        assert!(
            // CAD-1168: `attachment read` rides both profiles.
            heads(&app)
                .iter()
                .all(|h| h == "app" || h == "attachment" || h == "artifact"),
            "{app:?}"
        );
        assert!(app.iter().all(|r| home.contains(r)));
        let dir = tempfile::Builder::new().prefix("c98p").tempdir().unwrap();
        let rules_in = |path: &Path| -> String {
            let text = std::fs::read_to_string(path).unwrap();
            text.lines()
                .find(|l| l.contains("\"argv\""))
                .unwrap_or_default()
                .to_string()
        };
        let path = write_pi_guard(dir.path(), false, App).unwrap();
        let first = rules_in(&path);
        assert!(first.contains("\"argv\":[\"app\"") && !first.contains("\"argv\":[\"issue\""));
        write_pi_guard(dir.path(), false, Home).unwrap();
        assert!(rules_in(&path).contains("\"argv\":[\"issue\""));
        write_pi_guard(dir.path(), false, App).unwrap();
        assert_eq!(
            rules_in(&path),
            first,
            "the Home rules carried into the app guard"
        );
    }
}

#[cfg(test)]
mod cad1457_tests {
    use super::*;
    use super::{AdapterHooks, ProviderAdapter};
    use std::io::Write;
    use std::os::unix::fs::PermissionsExt;
    use std::sync::{Arc, Mutex};

    const USER: &str = "keep this user input";
    const GENERIC_BODY: &str =
        "400: {\"message\":\"Request body exceeds 100 bytes.\",\"code\":\"invalid_request\"}";
    const TOKEN: &str = "400: {\"message\":\"maximum context length is 262144 tokens\",\"code\":\"invalid_request\"}";

    struct Stop {
        adapter: Option<PiAdapter>,
        dir: Option<tempfile::TempDir>,
    }

    type ObservedEvents = Arc<Mutex<Vec<(String, Value)>>>;
    type Launch = (Stop, std::path::PathBuf, ObservedEvents);

    impl Drop for Stop {
        fn drop(&mut self) {
            if let Some(adapter) = self.adapter.take() {
                adapter.close();
            }
            self.dir.take();
        }
    }

    fn hooks(events: Arc<Mutex<Vec<(String, Value)>>>) -> AdapterHooks {
        AdapterHooks {
            on_event: Box::new(move |method, params| {
                events
                    .lock()
                    .unwrap()
                    .push((method.to_string(), params.clone()));
            }),
            on_request: Box::new(|_| {}),
        }
    }

    fn script(dir: &std::path::Path) -> std::path::PathBuf {
        let path = dir.join("pi-rpc");
        let mut file = std::fs::File::create(&path).unwrap();
        write!(
            file,
            r#"#!/usr/bin/python3
import json, os, sys
mode = os.environ.get("CAD1457_MODE", "after")
error = os.environ.get("CAD1457_ERROR", "")
log_path = os.environ["CAD1457_LOG"]

def record(req):
    with open(log_path, "a", encoding="utf-8") as handle:
        handle.write(json.dumps(req, separators=(",", ":")) + "\n")

def emit(obj):
    sys.stdout.write(json.dumps(obj, separators=(",", ":")) + "\n")
    sys.stdout.flush()

def respond(req):
    emit({{"id": req.get("id"), "type": "response", "command": req.get("type"), "success": True}})

def fail_turn(stop):
    emit({{
        "type": "message_end",
        "message": {{
            "role": "assistant",
            "content": [{{"type": "text", "text": "partial answer"}}],
            "stopReason": stop,
            "errorMessage": error,
        }},
    }})
    emit({{"type": "agent_settled"}})

for raw in sys.stdin:
    raw = raw.strip()
    if not raw:
        continue
    try:
        req = json.loads(raw)
    except json.JSONDecodeError:
        continue
    record(req)
    kind = req.get("type")
    if kind == "prompt":
        if mode == "refuse":
            emit({{"id": req.get("id"), "type": "response", "command": kind, "success": False, "error": "refused"}})
            continue
        respond(req)
        if mode == "cancel":
            continue
        if mode == "after":
            emit({{
                "type": "tool_execution_start",
                "toolName": "bash",
                "toolCallId": "tool-1",
                "args": {{"command": "cadence wiki put agents/master/knowledge/note.md --file /tmp/note"}},
            }})
            emit({{
                "type": "tool_execution_end",
                "toolCallId": "tool-1",
                "isError": False,
                "result": {{"content": [{{"type": "text", "text": "wrote"}}]}},
            }})
        fail_turn("stop" if mode == "success" else "error")
    elif kind == "abort":
        fail_turn("aborted")
    else:
        respond(req)
"#
        )
        .unwrap();
        let mut mode = file.metadata().unwrap().permissions();
        mode.set_mode(0o755);
        std::fs::set_permissions(&path, mode).unwrap();
        path
    }

    fn launch(mode: &str, error: &str, master: bool) -> Launch {
        let dir = tempfile::tempdir().unwrap();
        let script = script(dir.path());
        let log = dir.path().join("stderr.log");
        let commands = dir.path().join("commands.jsonl");
        let events = Arc::new(Mutex::new(Vec::new()));
        let env = ProviderEnv::default();
        let adapter = PiAdapter::new(hooks(Arc::clone(&events)), &log, &env, None);
        let generation = "cad1457".to_string();
        *adapter.shared.generation.lock().unwrap() = generation.clone();
        adapter.shared.master.store(master, Ordering::SeqCst);
        adapter.shared.dead.store(false, Ordering::SeqCst);
        adapter.shared.guard_ready.store(false, Ordering::SeqCst);
        *adapter.shared.idle_window.lock().unwrap() = Duration::from_secs(5);
        let transport =
            adapter.transport_for(&[script.to_string_lossy().to_string()], master, &generation);
        transport
            .launch(
                dir.path().to_str().unwrap(),
                &log,
                &[
                    ("CAD1457_MODE".to_string(), mode.to_string()),
                    ("CAD1457_ERROR".to_string(), error.to_string()),
                    (
                        "CAD1457_LOG".to_string(),
                        commands.to_string_lossy().to_string(),
                    ),
                ],
                &crate::adapter::reviewer_gh_env(&env, "worker", dir.path()).unwrap(),
            )
            .unwrap();
        *adapter.transport.write().unwrap() = transport;
        (
            Stop {
                adapter: Some(adapter),
                dir: Some(dir),
            },
            commands,
            events,
        )
    }

    fn commands(path: &std::path::Path) -> Vec<Value> {
        std::fs::read_to_string(path)
            .unwrap()
            .lines()
            .map(|line| serde_json::from_str(line).unwrap())
            .collect()
    }

    fn count(frames: &[Value], kind: &str) -> usize {
        frames
            .iter()
            .filter(|frame| frame.get("type").and_then(Value::as_str) == Some(kind))
            .count()
    }

    #[test]
    fn after_tool_body_rejection_does_not_submit_the_tool_again() {
        let (stop, log, events) = launch("after", GENERIC_BODY, true);
        let adapter = stop.adapter.as_ref().unwrap();
        let result = adapter.run_turn(USER, "m1", &|_| {}).unwrap();
        assert_eq!(result.status, "failed");
        assert_eq!(result.text, "partial answer");
        let error = result.error.as_deref().unwrap();
        assert!(error.contains(GENERIC_BODY));
        assert!(!error.contains("256"));
        assert!(!error.contains("KiB"));
        assert!(!adapter.reset_rejected_session(&result).unwrap());
        let frames = commands(&log);
        assert_eq!(count(&frames, "prompt"), 1);
        assert_eq!(count(&frames, "new_session"), 0);
        assert!(frames.iter().any(|frame| {
            frame.get("type").and_then(Value::as_str) == Some("prompt")
                && frame
                    .get("message")
                    .and_then(Value::as_str)
                    .is_some_and(|message| message.contains(USER))
        }));
        let seen = events.lock().unwrap();
        assert!(seen.iter().any(|(method, _)| method == "cadence/tool_use"));
        assert!(seen
            .iter()
            .any(|(method, _)| method == "cadence/tool_result"));
        assert!(seen.iter().any(|(method, params)| {
            method == "cadence/serialized_body_limited"
                && params.get("replayed").and_then(Value::as_bool) == Some(false)
        }));
        assert!(adapter.shared.master.load(Ordering::SeqCst));
    }

    #[test]
    fn before_tool_body_rejection_still_resets_once() {
        let (stop, log, events) = launch("before", GENERIC_BODY, true);
        let adapter = stop.adapter.as_ref().unwrap();
        let result = adapter.run_turn(USER, "m1", &|_| {}).unwrap();
        assert_eq!(result.status, "failed");
        assert_eq!(result.error.as_deref(), Some(GENERIC_BODY));
        assert!(adapter.reset_rejected_session(&result).unwrap());
        let frames = commands(&log);
        assert_eq!(count(&frames, "prompt"), 1);
        assert_eq!(count(&frames, "new_session"), 1);
        assert!(!events
            .lock()
            .unwrap()
            .iter()
            .any(|(method, _)| { method == "cadence/serialized_body_limited" }));
        let (worker, worker_log, _) = launch("before", GENERIC_BODY, false);
        let worker_adapter = worker.adapter.as_ref().unwrap();
        let worker_result = worker_adapter.run_turn(USER, "m2", &|_| {}).unwrap();
        assert_eq!(worker_result.error.as_deref(), Some(GENERIC_BODY));
        assert!(!worker_adapter
            .reset_rejected_session(&worker_result)
            .unwrap());
        assert!(!worker_adapter.shared.master.load(Ordering::SeqCst));
        assert_eq!(count(&commands(&worker_log), "new_session"), 0);
    }

    #[test]
    fn token_refusal_is_not_treated_as_a_body_limitation() {
        let (stop, _, _) = launch("before", TOKEN, true);
        let adapter = stop.adapter.as_ref().unwrap();
        let before = adapter.run_turn(USER, "m1", &|_| {}).unwrap();
        assert_eq!(before.status, "failed");
        assert_eq!(before.error.as_deref(), Some(TOKEN));
        assert!(adapter.reset_rejected_session(&before).unwrap());

        let (stop, log, events) = launch("after", TOKEN, true);
        let adapter = stop.adapter.as_ref().unwrap();
        let after = adapter.run_turn(USER, "m2", &|_| {}).unwrap();
        assert_eq!(after.status, "failed");
        assert_eq!(after.error.as_deref(), Some(TOKEN));
        assert!(!adapter.reset_rejected_session(&after).unwrap());
        assert_eq!(count(&commands(&log), "prompt"), 1);
        assert_eq!(count(&commands(&log), "new_session"), 0);
        assert!(!events
            .lock()
            .unwrap()
            .iter()
            .any(|(method, _)| { method == "cadence/serialized_body_limited" }));
    }

    #[test]
    fn cad3199_gateway_retires_before_remote_ack_on_all_turn_exits() {
        use std::io::{BufRead, BufReader};
        use std::net::TcpStream;
        use std::os::unix::process::CommandExt;
        use std::process::{Command, Stdio};

        for mode in ["success", "after", "cancel", "preflight", "refuse"] {
            let (stop, _, _) = launch(mode, GENERIC_BODY, false);
            let adapter = stop.adapter.as_ref().unwrap();
            let home = tempfile::tempdir().unwrap();
            let mut child = Command::new("/usr/bin/python3")
                .args([
                    "-u",
                    "-c",
                    r#"
import http.server
server = http.server.HTTPServer(("127.0.0.1", 0), http.server.BaseHTTPRequestHandler)
print(server.server_port, flush=True)
server.serve_forever()
"#,
                ])
                .process_group(0)
                .stdout(Stdio::piped())
                .stderr(Stdio::null())
                .spawn()
                .unwrap();
            let mut line = String::new();
            BufReader::new(child.stdout.take().unwrap())
                .read_line(&mut line)
                .unwrap();
            let addr = format!("127.0.0.1:{}", line.trim());
            assert!(TcpStream::connect(&addr).is_ok());
            *adapter.shared.review_gateway.lock().unwrap() =
                Some(pi_review_gateway::ReviewGateway::test_process(
                    child,
                    home,
                    format!("http://{addr}"),
                ));

            if mode == "preflight" {
                adapter
                    .shared
                    .turn_images
                    .lock()
                    .unwrap()
                    .push(json!({"type": "image"}));
            }
            let (ack_tx, ack_rx) = std::sync::mpsc::channel::<()>();
            let ack = std::thread::spawn(move || ack_rx.recv().unwrap());
            let result = adapter.run_turn(USER, "m1", &|_| {
                if mode == "cancel" {
                    adapter.interrupt();
                }
            });
            if mode == "preflight" || mode == "refuse" {
                assert!(result.is_err());
            } else {
                assert!(result.is_ok());
            }
            assert!(
                TcpStream::connect(&addr).is_err(),
                "{mode}: gateway remained reachable before acknowledgement"
            );
            assert!(adapter.shared.review_gateway.lock().unwrap().is_none());
            ack_tx.send(()).unwrap();
            ack.join().unwrap();
        }
    }

    #[test]
    fn cancellation_does_not_reset_or_continue() {
        let (stop, log, events) = launch("cancel", GENERIC_BODY, true);
        let adapter = stop.adapter.as_ref().unwrap();
        let result = adapter
            .run_turn(USER, "m1", &|_| adapter.interrupt())
            .unwrap();
        assert_eq!(result.status, "interrupted");
        assert!(result.error.is_none());
        assert!(!adapter.reset_rejected_session(&result).unwrap());
        let frames = commands(&log);
        assert_eq!(count(&frames, "prompt"), 1);
        assert_eq!(count(&frames, "abort"), 1);
        assert_eq!(count(&frames, "new_session"), 0);
        assert!(!events
            .lock()
            .unwrap()
            .iter()
            .any(|(method, _)| { method == "cadence/serialized_body_limited" }));
    }
}

#[cfg(test)]
mod cad1814_tests {
    use super::*;

    fn adapter(root: &Path) -> PiAdapter {
        let adapter = PiAdapter::new(
            AdapterHooks {
                on_event: Box::new(|_, _| {}),
                on_request: Box::new(|_| {}),
            },
            &root.join("provider.log"),
            &ProviderEnv::refusing_providers(),
            None,
        );
        adapter.shared.omp.store(true, Ordering::SeqCst);
        *adapter.shared.omp_prompt.lock().unwrap() = Some(OmpPrompt {
            id: "current".to_string(),
            yielded: false,
        });
        adapter
    }

    fn event(shared: &Shared, method: &str, params: Value) {
        shared.dispatch(Incoming::Notification {
            method: method.to_string(),
            params,
        });
    }

    #[test]
    fn omp_late_prompt_rejection_fails_only_its_matching_turn() {
        let root = tempfile::tempdir().unwrap();
        let adapter = adapter(root.path());
        let shared = &adapter.shared;
        let mut rejection = json!({
            "id": "previous",
            "status": "error",
            "agentInvoked": false,
            "sessionSettled": true,
            "error": {"message": "No API key found", "retryable": false}
        });
        event(shared, "prompt_result", rejection.clone());
        assert!(shared.outcomes.lock().unwrap().is_empty());
        rejection["id"] = json!("current");
        event(shared, "prompt_result", rejection.clone());
        let mut result = shared.outcomes.lock().unwrap().pop_front().unwrap();
        assert_eq!(settle_pi_turn(&mut result, false, false).status, "failed");
        event(shared, "prompt_result", rejection);
        event(shared, "session_settled", json!({}));
        assert!(shared.outcomes.lock().unwrap().is_empty());
    }

    #[test]
    fn omp_yield_keeps_the_turn_open_until_background_work_settles() {
        let root = tempfile::tempdir().unwrap();
        let adapter = adapter(root.path());
        let shared = &adapter.shared;
        event(shared, "session_settled", json!({}));
        event(
            shared,
            "prompt_result",
            json!({"id": "current", "status": "completed", "sessionSettled": false}),
        );
        event(shared, "agent_end", json!({}));
        event(shared, "agent_settled", json!({}));
        assert!(shared.outcomes.lock().unwrap().is_empty());
        event(shared, "session_settled", json!({}));
        let mut result = shared.outcomes.lock().unwrap().pop_front().unwrap();
        assert_eq!(
            settle_pi_turn(&mut result, false, false).status,
            "completed"
        );
        event(shared, "session_settled", json!({}));
        assert!(shared.outcomes.lock().unwrap().is_empty());
    }

    #[test]
    fn omp_local_completion_does_not_wait_for_a_nonexistent_model_turn() {
        let root = tempfile::tempdir().unwrap();
        let adapter = adapter(root.path());
        let shared = &adapter.shared;
        let mut response = json!({
            "id": "previous",
            "command": "prompt",
            "success": true,
            "data": {"agentInvoked": false}
        });
        event(shared, "response", response.clone());
        assert!(shared.outcomes.lock().unwrap().is_empty());
        response["id"] = json!("current");
        event(shared, "response", response.clone());
        let mut result = shared.outcomes.lock().unwrap().pop_front().unwrap();
        assert_eq!(
            settle_pi_turn(&mut result, false, false).status,
            "completed"
        );
        event(shared, "response", response);
        event(shared, "session_settled", json!({}));
        assert!(shared.outcomes.lock().unwrap().is_empty());
    }

    #[test]
    fn cad2092_pi_worker_command_exposes_only_selected_skills_and_filters_disabled_tools() {
        let root = tempfile::tempdir().unwrap();
        let state = root.path().join("s");
        let tracker = root.path().join("pm");
        std::fs::create_dir_all(&state).unwrap();
        crate::issue::Pm::init(&tracker).unwrap();
        let store = Arc::new(crate::store::Store::open(&state.join("cadence.sqlite3")).unwrap());
        store.import_legacy_settings(&tracker).unwrap();
        let env = ProviderEnv::refusing_providers().with_settings_store(store);
        env.set("HOME", root.path().to_str().unwrap());
        env.set("CADENCE_PI_COMMAND", "/bin/false");
        let agent = Agent {
            alias: "worker-skills".into(),
            uid: "agt-cad2092".into(),
            provider: "pi".into(),
            endpoint_kind: "managed".into(),
            role: "worker".into(),
            team_role: None,
            cwd: root.path().to_string_lossy().to_string(),
            sandbox: "workspace-write".into(),
            instructions: None,
            thread_id: None,
            session_id: None,
            model: None,
            effort: None,
            pid: None,
            pid_start: None,
            endpoint: None,
            params: Some(json!({
                "skills": ["cadence", "deliverable-qa"],
                "disabled_tools": ["write", "edit"],
            })),
            model_selection: None,
            quota: None,
            generation: None,
            state: "idle".into(),
            enabled: true,
            gc_keep: false,
            archived_at: None,
            archived_by: None,
            archive_reason: None,
            lifecycle_rev: 0,
            error: None,
            created: 0.0,
            updated: 0.0,
        };
        let cmd = build_command(&env, &agent, &state).unwrap();
        assert!(cmd.iter().any(|a| a == "--no-skills"));
        let skills: Vec<&str> = cmd
            .windows(2)
            .filter(|w| w[0] == "--skill")
            .map(|w| w[1].as_str())
            .collect();
        assert_eq!(skills.len(), 2, "only selected skills passed: {skills:?}");
        assert!(skills[0].ends_with("agents/worker-skills/skills/cadence"));
        assert!(skills[1].ends_with("agents/worker-skills/skills/deliverable-qa"));
        let tools = cmd
            .windows(2)
            .find(|w| w[0] == "--tools")
            .map(|w| w[1].as_str())
            .expect("--tools present");
        assert!(tools.contains("read") && tools.contains("bash"));
        assert!(!tools.contains("write") && !tools.contains("edit"));
    }

    #[test]
    fn cad3010_reviewer_worker_isolates_cadence_auth_dir_and_fails_closed() {
        let root = tempfile::tempdir().unwrap();
        let state = root.path().join("s");
        let tracker = root.path().join("pm");
        std::fs::create_dir_all(&state).unwrap();
        crate::issue::Pm::init(&tracker).unwrap();
        let store = Arc::new(crate::store::Store::open(&state.join("cadence.sqlite3")).unwrap());
        store.import_legacy_settings(&tracker).unwrap();
        let env = ProviderEnv::refusing_providers().with_settings_store(store);
        env.set("HOME", root.path().to_str().unwrap());
        let adapter_inst = PiAdapter::new(
            AdapterHooks {
                on_event: Box::new(|_, _| {}),
                on_request: Box::new(|_| {}),
            },
            &state.join("logs/provider.log"),
            &env,
            None,
        );
        let isolated = root.path().join("reviewer-auth");
        std::fs::create_dir_all(&isolated).unwrap();

        let base_agent = |params: Option<Value>| Agent {
            alias: "rev-omp".into(),
            uid: "agt-cad3010".into(),
            provider: "omp".into(),
            endpoint_kind: "managed".into(),
            role: "reviewer".into(),
            team_role: None,
            cwd: root.path().to_string_lossy().to_string(),
            sandbox: "read-only".into(),
            instructions: None,
            thread_id: None,
            session_id: None,
            model: None,
            effort: None,
            pid: None,
            pid_start: None,
            endpoint: None,
            params,
            model_selection: None,
            quota: None,
            generation: None,
            state: "idle".into(),
            enabled: true,
            gc_keep: false,
            archived_at: None,
            archived_by: None,
            archive_reason: None,
            lifecycle_rev: 0,
            error: None,
            created: 0.0,
            updated: 0.0,
        };

        // A reviewer's native OMP login is not the operator's config lookup
        // or the Cadence workspace credential, even for the same provider.
        let operator = root.path().join("operator");
        std::fs::create_dir(&operator).unwrap();
        std::fs::write(operator.join("agent.db"), b"operator-only").unwrap();
        env.set("PI_CODING_AGENT_DIR", operator.to_str().unwrap());
        env.set("OMP_PROFILE", "operator-only");
        let model = format!("fixture/{}", base_agent(None).alias);
        let (launch_env, _) = adapter_inst
            .build_launch_env(
                &base_agent(Some(
                    json!({ "cadence_auth_dir": isolated.to_str().unwrap() }),
                )),
                false,
                &model,
                false,
            )
            .unwrap();
        assert!(launch_env
            .iter()
            .any(|(k, v)| k == "CADENCE_AUTH_DIR" && v == isolated.to_str().unwrap()));
        let private = launch_env
            .iter()
            .find(|(k, _)| k == "PI_CODING_AGENT_DIR")
            .unwrap();
        assert_eq!(Path::new(&private.1), state.join("agents/rev-omp/pi"));
        assert!(!Path::new(&private.1).join("agent.db").exists());
        assert!(!launch_env.iter().any(|(k, _)| k == "OMP_PROFILE"));

        // Relative cadence_auth_dir fails closed.
        let err = adapter_inst
            .build_launch_env(
                &base_agent(Some(json!({ "cadence_auth_dir": "relative/auth" }))),
                false,
                &model,
                false,
            )
            .unwrap_err();
        assert_eq!(err.code(), Some("reviewer_auth_missing"));

        // Unset cadence_auth_dir falls back to private empty-auth dir (never operator remote-auth).
        let (fallback_env, _) = adapter_inst
            .build_launch_env(&base_agent(None), false, &model, false)
            .unwrap();
        let injected = fallback_env
            .iter()
            .find(|(k, _)| k == "CADENCE_AUTH_DIR")
            .map(|(_, v)| v.clone())
            .expect("CADENCE_AUTH_DIR always injected for reviewer");
        assert!(injected.ends_with("/empty-auth"), "{injected}");
    }

    #[test]
    fn cad3084_parses_422_and_allows_empty_reply_retry_only_before_tools() {
        let parsed =
            provider_error_body(r#"422: {"code":"invalid_request","message":"malformed block"}"#)
                .expect("422 error body parses");
        assert!(history_rejected(&parsed));

        let mut empty_master = TurnAcc {
            text: Some("   ".into()),
            stop: Some("stop".into()),
            error: None,
            tools: false,
        };
        assert!(empty_reply_retryable(&empty_master, true));
        assert!(!empty_reply_retryable(&empty_master, false));
        let settled = settle_pi_turn(&mut empty_master, true, false);
        assert!(settled.reset_session);

        let mut after_tool = TurnAcc {
            text: None,
            stop: Some("stop".into()),
            error: None,
            tools: true,
        };
        assert!(!empty_reply_retryable(&after_tool, true));
        assert!(!settle_pi_turn(&mut after_tool, true, false).reset_session);

        let no_stop = TurnAcc::default();
        assert!(!empty_reply_retryable(&no_stop, true));
    }
}
