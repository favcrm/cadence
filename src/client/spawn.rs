use std::path::Path;
use std::time::Duration;

use serde_json::Value;

use super::{rpc_timeout, socket_path};
use crate::error::{Error, Result};

/// `cadence daemon start`: spawn `<this binary> --state-dir <dir>
/// daemon run` detached (own session, output to `daemon.log`) and wait
/// for the socket to answer. Reports `already_running` when another
/// process holds the singleton lock, `started` only when the process
/// this call spawned became the daemon.
pub fn daemon_start(state_dir: &Path) -> Result<Value> {
    daemon_start_as(state_dir, None)
}

/// Read bound for one `health` probe while starting — a wedged
/// daemon must not hang `daemon start` for the full rpc timeout.
const START_HEALTH_TIMEOUT: Duration = Duration::from_secs(5);

/// How long `daemon start` waits for the child it spawned to answer
/// `health`. CAD-1251: a cold start on a loaded host took over the old
/// 10 s, and the failed restart rolled a healthy build back. Still
/// bounded below the update's 90 s health wait; a child that exits
/// (lost the singleton lock, crashed) ends the wait at once.
const DAEMON_START_BUDGET: Duration = Duration::from_secs(60);

/// `daemon_start`, forwarding a rollout identity to the child so
/// `daemon run` can prove the caller holds the lease when the binary
/// commit differs from the one last recorded.
///
/// The verdict comes from the singleton lock, never from "the socket
/// answered": only the process holding `cadence.lock` binds the socket,
/// and `health` reports that process's pid. So:
/// - a daemon already answers before we spawn → `already_running`,
///   nothing spawned;
/// - we spawned, and `health` reports our child's pid → `started`;
/// - we spawned, and `health` reports another pid → our child lost the
///   lock (a concurrent start won the race between our check and our
///   spawn). We wait for the child to exit on the lock, then report
///   `already_running`. If the other daemon exits first and our child
///   takes the lock after all, its pid answers and we report `started`.
///
/// Every return other than `started` — `already_running` or an error —
/// first makes sure the child this call spawned is gone (see
/// [`SpawnedDaemon`]): a child still alive then has not reached the
/// lock yet and would take it later, once the daemon we reported exits.
/// Only that child is ever signalled, by its `Child` handle.
///
/// The pre-spawn check is a `health` call, not a lock probe: a
/// try-lock-and-release would itself hold the lock for an instant and
/// can make a concurrent start's child fail its non-blocking lock with
/// no daemon left running.
pub fn daemon_start_as(state_dir: &Path, as_identity: Option<&str>) -> Result<Value> {
    use std::time::Instant;
    let forward = crate::rollout::authorize_daemon_spawn(state_dir, as_identity)?;
    if !precheck_forced_to_fail() {
        if let Ok(health) = rpc_timeout(
            state_dir,
            "health",
            serde_json::json!({}),
            START_HEALTH_TIMEOUT,
        ) {
            return Ok(already_running(state_dir, health));
        }
    }
    let mut child = SpawnedDaemon::new(spawn_daemon_run(
        state_dir,
        forward.as_deref().or(as_identity),
    )?);
    let child_pid = u64::from(child.id());
    let mut last_error = None;
    let began = Instant::now();
    let deadline = began + DAEMON_START_BUDGET;
    loop {
        // This round's `health` answer, when it came from a daemon that
        // is not our child.
        let foreign = match rpc_timeout(
            state_dir,
            "health",
            serde_json::json!({}),
            START_HEALTH_TIMEOUT,
        ) {
            Ok(health) if health["pid"].as_u64() == Some(child_pid) => {
                child.keep();
                // CAD-1251: log the cold start so the window can be sized.
                eprintln!(
                    "daemon: answered health {:.1}s after start (budget {}s)",
                    began.elapsed().as_secs_f64(),
                    DAEMON_START_BUDGET.as_secs()
                );
                return Ok(serde_json::json!({
                    "state": "started",
                    "pid": child.id(),
                    "socket": socket_path(state_dir),
                    "health": health,
                }));
            }
            Ok(health) => Some(health),
            Err(e) => {
                last_error = Some(e);
                None
            }
        };
        // Our child exiting means it never became the daemon; the
        // lock holder that answered is the one running. Until one
        // answers, the holder may still be binding the socket.
        let child_exited = child.try_wait()?.is_some();
        let timed_out = Instant::now() >= deadline;
        if child_exited || timed_out {
            if let Some(health) = foreign {
                return Ok(already_running(state_dir, health));
            }
        }
        if timed_out {
            // A probe that timed out reads as `io: Resource temporarily
            // unavailable (os error 11)` — the socket's read timeout,
            // not a lock — so name what happened.
            return Err(Error::internal(format!(
                "daemon did not answer health within {}s (last probe: {})",
                DAEMON_START_BUDGET.as_secs(),
                last_error.map_or_else(|| "none".to_string(), |e| e.to_string())
            )));
        }
        std::thread::sleep(Duration::from_millis(100));
    }
}

/// Debug/test builds only: `CADENCE_TEST_START_PRECHECK_FAILS=1` makes
/// `daemon start` treat its pre-spawn `health` check as failed — as when
/// it times out under load while a daemon is live — so it spawns a child
/// anyway. Release builds never read it.
fn precheck_forced_to_fail() -> bool {
    cfg!(debug_assertions)
        && std::env::var_os("CADENCE_TEST_START_PRECHECK_FAILS").is_some_and(|v| v == "1")
}

/// How long a spawned child that did not become the daemon gets to
/// exit on the singleton lock by itself before it is sent SIGTERM.
#[cfg(test)]
pub(super) const CHILD_EXIT_GRACE: Duration = Duration::from_secs(3);
#[cfg(not(test))]
const CHILD_EXIT_GRACE: Duration = Duration::from_secs(3);
/// How long after SIGTERM before SIGKILL.
const CHILD_TERM_WAIT: Duration = Duration::from_secs(2);

/// The `daemon run` child one `daemon start` spawned. Unless [`keep`]
/// was called (the `started` path), dropping it ends the child and
/// reaps it: wait for it to exit on the lock, else SIGTERM, else
/// SIGKILL — all bounded. It signals only this child, through its
/// handle; the child is unreaped until then, so its pid cannot be
/// reused.
///
/// [`keep`]: SpawnedDaemon::keep
pub(super) struct SpawnedDaemon {
    child: std::process::Child,
    keep: bool,
}

impl SpawnedDaemon {
    pub(super) fn new(child: std::process::Child) -> Self {
        Self { child, keep: false }
    }

    pub(super) fn id(&self) -> u32 {
        self.child.id()
    }

    fn try_wait(&mut self) -> std::io::Result<Option<std::process::ExitStatus>> {
        self.child.try_wait()
    }

    /// The child became the daemon: leave it running.
    pub(super) fn keep(&mut self) {
        self.keep = true;
    }
}

impl Drop for SpawnedDaemon {
    fn drop(&mut self) {
        if !self.keep {
            end_child(&mut self.child, CHILD_EXIT_GRACE, CHILD_TERM_WAIT);
        }
    }
}

/// Make sure `child` has exited and is reaped: wait up to `grace` for
/// it to exit by itself, then SIGTERM it and wait up to `term_wait`,
/// then SIGKILL it and wait.
pub(super) fn end_child(child: &mut std::process::Child, grace: Duration, term_wait: Duration) {
    if exited_within(child, grace) {
        return;
    }
    if let Ok(pid) = libc::pid_t::try_from(child.id()) {
        let _ = crate::fd_fs::signal_pid(pid, libc::SIGTERM);
    }
    if exited_within(child, term_wait) {
        return;
    }
    let _ = child.kill();
    let _ = child.wait();
}

/// Poll `child` until it has exited (reaping it) or `bound` passes.
fn exited_within(child: &mut std::process::Child, bound: Duration) -> bool {
    let deadline = std::time::Instant::now() + bound;
    loop {
        match child.try_wait() {
            Ok(Some(_)) => return true,
            Ok(None) => {}
            // Not waitable: there is nothing left of it to end.
            Err(_) => return true,
        }
        if std::time::Instant::now() >= deadline {
            return false;
        }
        std::thread::sleep(Duration::from_millis(50));
    }
}

fn already_running(state_dir: &Path, health: Value) -> Value {
    serde_json::json!({
        "state": "already_running",
        "socket": socket_path(state_dir),
        "health": health,
    })
}

/// Spawn `daemon run` detached: its own session, output to
/// `daemon.log`, and the rollout identity only as an argument.
fn spawn_daemon_run(state_dir: &Path, identity: Option<&str>) -> Result<std::process::Child> {
    use std::os::unix::process::CommandExt;
    use std::process::Stdio;
    let exe = std::env::current_exe()?;
    let log = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(state_dir.join("daemon.log"))?;
    let mut command = std::process::Command::new(exe);
    command.env_remove("CADENCE_ROLLOUT_AS");
    // CAD-482: a daemon is never a caller — a restart under
    // `CADENCE_TEST_AS` must not let the child assert on its own
    // outbound RPCs. The child's `daemon run` re-arms from the state
    // dir's minted token instead.
    command.env_remove(crate::test_seam::AS_ENV);
    for marker in crate::peer::AGENT_RUNTIME_MARKERS {
        command.env_remove(marker);
    }
    command
        .args(["--state-dir"])
        .arg(state_dir)
        .args(["daemon", "run"]);
    if let Some(identity) = identity {
        command.arg("--rollout-as").arg(identity);
    }
    command
        .stdin(Stdio::null())
        .stdout(Stdio::from(log.try_clone()?))
        .stderr(Stdio::from(log));
    unsafe {
        command.pre_exec(|| {
            if libc::setsid() == -1 {
                return Err(std::io::Error::last_os_error());
            }
            Ok(())
        });
    }
    Ok(crate::reaper::spawn(&mut command)?)
}
