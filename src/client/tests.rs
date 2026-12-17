use super::*;
use std::os::unix::process::ExitStatusExt;
use std::process::{Command, Stdio};
use std::time::Instant;

fn serve_later(
    socket: PathBuf,
    delay: Duration,
    replies: Vec<Value>,
) -> std::thread::JoinHandle<usize> {
    use std::os::unix::net::UnixListener;
    std::thread::spawn(move || {
        std::thread::sleep(delay);
        let listener = UnixListener::bind(socket).unwrap();
        let mut served = 0;
        for reply in replies {
            let Ok((stream, _)) = listener.accept() else {
                break;
            };
            served += 1;
            let mut request = String::new();
            let _ = BufReader::new(&stream).read_line(&mut request);
            let _ = writeln!(&stream, "{reply}");
        }
        served
    })
}

#[test]
fn the_deadline_transport_refuses_a_stalled_peer() {
    use std::os::unix::net::UnixListener;
    let dir = tempfile::tempdir().unwrap();
    let socket = dir.path().join("cadence.sock");
    let listener = UnixListener::bind(&socket).unwrap();
    // Accept the connection and never answer: only an absolute deadline
    // can end this wait.
    let server = std::thread::spawn(move || {
        let Ok((stream, _)) = listener.accept() else {
            return;
        };
        std::thread::sleep(Duration::from_millis(900));
        drop(stream);
    });
    let started = Instant::now();
    let error = rpc_deadline(
        dir.path(),
        "platform_tools",
        serde_json::json!({}),
        Duration::from_millis(120),
    )
    .expect_err("a stalled peer must not satisfy the deadline");
    assert!(
        started.elapsed() < Duration::from_millis(700),
        "deadline not honored: {error}"
    );
    let _ = server.join();
}

#[test]
fn relay_retries_only_absent_or_refused_connects() {
    assert!(retryable_connect_error(std::io::ErrorKind::NotFound));
    assert!(retryable_connect_error(
        std::io::ErrorKind::ConnectionRefused
    ));
    assert!(!retryable_connect_error(
        std::io::ErrorKind::PermissionDenied
    ));
    assert!(!retryable_connect_error(std::io::ErrorKind::InvalidInput));
}

#[test]
fn relay_waits_for_late_socket_and_sends_once() {
    let dir = tempfile::tempdir().unwrap();
    let server = serve_later(
        dir.path().join("cadence.sock"),
        Duration::from_millis(180),
        vec![proto::ok(serde_json::json!("ok"))],
    );
    let started = Instant::now();
    let out = rpc_frame_relay(
        dir.path(),
        "agent_send",
        Value::Null,
        Duration::from_secs(2),
        Duration::from_secs(2),
    )
    .unwrap();
    assert_eq!(out["ok"], true);
    assert!(started.elapsed() >= Duration::from_millis(180));
    assert_eq!(server.join().unwrap(), 1);
}

#[test]
fn relay_retries_refused_stale_socket_then_accepts_once() {
    use std::os::unix::net::UnixListener;
    let dir = tempfile::tempdir().unwrap();
    let socket = dir.path().join("cadence.sock");
    drop(UnixListener::bind(&socket).unwrap());
    let stale = socket.clone();
    let server = std::thread::spawn(move || {
        std::thread::sleep(Duration::from_millis(150));
        std::fs::remove_file(&stale).unwrap();
        let listener = UnixListener::bind(&stale).unwrap();
        let (stream, _) = listener.accept().unwrap();
        let mut request = String::new();
        let _ = BufReader::new(&stream).read_line(&mut request);
        writeln!(&stream, "{}", proto::ok(Value::Null)).unwrap();
    });
    rpc_frame_relay(
        dir.path(),
        "message_read",
        Value::Null,
        Duration::from_secs(2),
        Duration::from_secs(2),
    )
    .unwrap();
    server.join().unwrap();
}

#[test]
fn relay_does_not_replay_after_server_accepts_and_refuses() {
    let dir = tempfile::tempdir().unwrap();
    let refusal = serde_json::json!({"ok": false, "error": {"kind": "rejected", "message": "no"}});
    let server = serve_later(
        dir.path().join("cadence.sock"),
        Duration::ZERO,
        vec![refusal.clone()],
    );
    let started = Instant::now();
    assert_eq!(
        rpc_frame_relay(
            dir.path(),
            "message_report",
            Value::Null,
            Duration::from_secs(2),
            Duration::from_secs(2),
        )
        .unwrap(),
        refusal
    );
    assert!(started.elapsed() < Duration::from_secs(1));
    assert_eq!(server.join().unwrap(), 1);
}

#[test]
fn relay_does_not_replay_when_an_accepted_connection_loses_its_reply() {
    use std::os::unix::net::UnixListener;
    let dir = tempfile::tempdir().unwrap();
    let listener = UnixListener::bind(dir.path().join("cadence.sock")).unwrap();
    let server = std::thread::spawn(move || {
        let (stream, _) = listener.accept().unwrap();
        let mut request = String::new();
        let _ = BufReader::new(&stream).read_line(&mut request);
        drop(stream);
        1
    });
    let error = rpc_frame_relay(
        dir.path(),
        "message_report",
        Value::Null,
        Duration::from_millis(100),
        Duration::from_secs(1),
    )
    .unwrap_err();
    assert!(!error.to_string().contains("Daemon is not reachable"));
    assert_eq!(server.join().unwrap(), 1);
}

#[test]
fn concurrent_relays_connect_once_each_after_the_socket_appears() {
    let dir = tempfile::tempdir().unwrap();
    let server = serve_later(
        dir.path().join("cadence.sock"),
        Duration::from_millis(120),
        vec![proto::ok(Value::Null); 4],
    );
    let calls: Vec<_> = (0..4)
        .map(|_| {
            let state = dir.path().to_path_buf();
            std::thread::spawn(move || {
                rpc_frame_relay(
                    &state,
                    "agent_send",
                    Value::Null,
                    Duration::from_secs(2),
                    Duration::from_secs(2),
                )
            })
        })
        .collect();
    for call in calls {
        assert_eq!(call.join().unwrap().unwrap()["ok"], true);
    }
    assert_eq!(server.join().unwrap(), 4);
}

#[test]
fn relay_budget_exhaustion_uses_existing_unreachable_error() {
    let dir = tempfile::tempdir().unwrap();
    let started = Instant::now();
    let error = rpc_frame_relay(
        dir.path(),
        "agent_inbox",
        Value::Null,
        Duration::from_secs(2),
        Duration::from_millis(120),
    )
    .unwrap_err();
    assert!(error.to_string().contains("Daemon is not reachable"));
    assert!(started.elapsed() >= Duration::from_millis(120));
    assert!(started.elapsed() < Duration::from_secs(2));
}

#[test]
fn end_child_waits_for_a_child_that_exits_by_itself() {
    let mut child = Command::new("sh").args(["-c", "exit 7"]).spawn().unwrap();
    end_child(&mut child, Duration::from_secs(10), Duration::from_secs(10));
    let status = child.try_wait().unwrap().expect("reaped");
    assert_eq!(status.code(), Some(7), "{status:?}");
}

#[test]
fn end_child_terms_a_child_still_running_after_the_grace() {
    let mut child = Command::new("sleep").arg("30").spawn().unwrap();
    let begin = Instant::now();
    end_child(
        &mut child,
        Duration::from_millis(200),
        Duration::from_secs(10),
    );
    let status = child.try_wait().unwrap().expect("reaped");
    assert_eq!(status.signal(), Some(libc::SIGTERM), "{status:?}");
    assert!(begin.elapsed() < Duration::from_secs(10));
}

#[test]
fn end_child_kills_a_child_that_ignores_sigterm() {
    let mut child = Command::new("sh")
        .args(["-c", "trap '' TERM; echo ready; exec sleep 30"])
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let mut ready = String::new();
    BufReader::new(child.stdout.take().unwrap())
        .read_line(&mut ready)
        .unwrap();
    assert_eq!(ready.trim(), "ready");
    end_child(
        &mut child,
        Duration::from_millis(100),
        Duration::from_millis(300),
    );
    let status = child.try_wait().unwrap().expect("reaped");
    assert_eq!(status.signal(), Some(libc::SIGKILL), "{status:?}");
}

#[test]
fn a_kept_spawned_daemon_is_left_running() {
    let mut spawned = SpawnedDaemon::new(Command::new("sleep").arg("30").spawn().unwrap());
    spawned.keep();
    let pid = libc::pid_t::try_from(spawned.id()).unwrap();
    let begin = Instant::now();
    drop(spawned);
    assert!(begin.elapsed() < CHILD_EXIT_GRACE);
    // Still ours and unreaped: signal 0 finds it, and it is no zombie.
    let alive = crate::fd_fs::signal_pid(pid, 0).is_ok();
    let stat = std::fs::read_to_string(format!("/proc/{pid}/stat")).unwrap_or_default();
    let running = stat
        .rsplit(')')
        .next()
        .is_some_and(|rest| !rest.trim_start().starts_with('Z'));
    let _ = crate::fd_fs::signal_pid(pid, libc::SIGKILL);
    unsafe {
        libc::waitpid(pid, std::ptr::null_mut(), 0);
    }
    assert!(
        alive && running,
        "kept child {pid} should still run: {stat}"
    );
}
