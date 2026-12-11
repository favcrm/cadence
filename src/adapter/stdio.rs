//! JSON-RPC over a child's stdio pipes — one newline-delimited message per
//! line, matching the Codex app-server / ACP wire style.
//!
//! `new_lines` selects a raw event-stream mode for providers whose wire
//! is newline-delimited JSON but not JSON-RPC (Claude `stream-json`):
//! every parsed line is dispatched as a notification whose method is the
//! line's `type` field, and there is no request/response correlation.
//!
//! The adapter owns only the process group it creates. A dead transport
//! flips `disconnected` and resolves every pending request with
//! `OutcomeUnknown` — callers must not retry blindly.

use std::io::{BufRead, BufReader, Read, Write};
use std::os::unix::process::CommandExt;
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::Duration;

use serde_json::{json, Value};

use super::link::{DisconnectHook, Incoming, MessageHandler, Pending};
use crate::error::{Error, Result};

const REQUEST_TIMEOUT: Duration = Duration::from_secs(35);

/// Environment scrubbing applied to the child at launch. `names` are
/// removed verbatim; every inherited variable whose name starts with a
/// `prefixes` entry is removed unless it appears in `keep` — the
/// keep-list is operator-set configuration that must survive (e.g.
/// `CLAUDE_CONFIG_DIR`). Prefix scrubbing enumerates the daemon's own
/// environment at spawn, so new leak names are caught by rule rather
/// than by list. `clear` is the allowlist posture (CAD-322 round 2):
/// the whole inherited environment is dropped and only `keep` names
/// are re-read from it — a credential cannot leak however it is
/// spelled.
pub struct EnvScrub {
    names: Vec<String>,
    prefixes: Vec<String>,
    keep: Vec<String>,
    clear: bool,
}

impl EnvScrub {
    /// Exact-name scrubbing (the codex transport's list).
    pub fn names(names: &[&str]) -> Self {
        Self {
            names: names.iter().map(|s| s.to_string()).collect(),
            prefixes: Vec::new(),
            keep: Vec::new(),
            clear: false,
        }
    }

    /// Prefix scrubbing: every inherited `PREFIX*` is removed except the
    /// `keep` names, which the operator sets on purpose.
    pub fn prefixes(prefixes: &[&str], keep: &[&str]) -> Self {
        Self {
            names: Vec::new(),
            prefixes: prefixes.iter().map(|s| s.to_string()).collect(),
            keep: keep.iter().map(|s| s.to_string()).collect(),
            clear: false,
        }
    }

    /// Allowlist scrubbing: the child starts with an empty environment,
    /// then re-inherits only the `keep` names from the daemon's own
    /// environment. `names`/`prefixes` still apply afterwards, so a
    /// caller can subtract inside the allowlist.
    pub fn cleared_except(keep: &[&str]) -> Self {
        Self {
            names: Vec::new(),
            prefixes: Vec::new(),
            keep: keep.iter().map(|s| s.to_string()).collect(),
            clear: true,
        }
    }

    /// Exact names removed in addition to any prefix rule.
    pub fn and_names(mut self, names: &[&str]) -> Self {
        self.names
            .extend(names.iter().map(|name| (*name).to_string()));
        self
    }

    pub fn removes_name(&self, name: &str) -> bool {
        self.names.iter().any(|have| have == name)
            || (self
                .prefixes
                .iter()
                .any(|prefix| name.starts_with(prefix.as_str()))
                && !self.keep.iter().any(|keep| keep == name))
    }

    /// Apply this scrub policy to a `Command` environment.
    pub(crate) fn apply(&self, command: &mut Command) {
        if self.clear {
            command.env_clear();
            for name in &self.keep {
                if let Some(value) = std::env::var_os(name) {
                    command.env(name, value);
                }
            }
        }
        for name in &self.names {
            command.env_remove(name);
        }
        if !self.prefixes.is_empty() {
            for (key, _) in std::env::vars_os() {
                let Some(key) = key.to_str() else { continue };
                if self.keep.iter().any(|k| k == key) {
                    continue;
                }
                if self.prefixes.iter().any(|p| key.starts_with(p.as_str())) {
                    command.env_remove(key);
                }
            }
        }
    }
}

pub struct StdioAdapter {
    command: Vec<String>,
    env_scrub: EnvScrub,
    on_message: MessageHandler,
    on_disconnect: DisconnectHook,
    inner: Mutex<Inner>,
    /// The child's stdin, locked apart from [`Inner`]: a write blocked
    /// on a full pipe must never hold up a signal, an exit poll or the
    /// close that would unblock it (CAD-323).
    stdin: Mutex<Option<ChildStdin>>,
    /// CAD-1085 protected console attachment: when present the transport
    /// speaks to an owned OCI runtime's console instead of a spawned child.
    /// Exactly one of `stdin`/`console_stdin` is ever armed.
    console_stdin: Mutex<Option<std::os::unix::net::UnixStream>>,
    /// The measured guest pid for a console attachment (0 when a child).
    console_pid: std::sync::atomic::AtomicU32,
    pending: Pending,
    disconnected: AtomicBool,
    /// Raw newline-delimited event stream (no JSON-RPC framing).
    raw_lines: bool,
}

struct Inner {
    child: Option<Child>,
}

impl StdioAdapter {
    pub fn new(
        command: &[String],
        env_scrub: EnvScrub,
        on_message: MessageHandler,
        on_disconnect: DisconnectHook,
    ) -> Arc<Self> {
        Self::with_mode(command, env_scrub, on_message, on_disconnect, false)
    }

    /// Raw newline-delimited mode: each parsed line arrives as a
    /// notification whose `method` is the line's `type` field and whose
    /// `params` is the whole event object. Used by Claude `stream-json`.
    pub fn new_lines(
        command: &[String],
        env_scrub: EnvScrub,
        on_message: MessageHandler,
        on_disconnect: DisconnectHook,
    ) -> Arc<Self> {
        Self::with_mode(command, env_scrub, on_message, on_disconnect, true)
    }

    fn with_mode(
        command: &[String],
        env_scrub: EnvScrub,
        on_message: MessageHandler,
        on_disconnect: DisconnectHook,
        raw_lines: bool,
    ) -> Arc<Self> {
        Arc::new(Self {
            command: command.to_vec(),
            env_scrub,
            on_message,
            on_disconnect,
            inner: Mutex::new(Inner { child: None }),
            stdin: Mutex::new(None),
            console_stdin: Mutex::new(None),
            console_pid: std::sync::atomic::AtomicU32::new(0),
            pending: Pending::new(),
            disconnected: AtomicBool::new(false),
            raw_lines,
        })
    }

    /// Spawn the provider in its own process group and start the reader
    /// thread. Environment identity variables are scrubbed so the child
    /// cannot inherit a parent conversation's identity; `env` then
    /// injects this agent's own variables (CADENCE_ALIAS, …). Returns
    /// the pid.
    pub fn launch(
        self: &Arc<Self>,
        cwd: &str,
        stderr_log: &std::path::Path,
        env: &[(String, String)],
        role: &super::RoleEnv,
    ) -> Result<u32> {
        let log = super::open_provider_log(stderr_log)?;
        let mut command = Command::new(&self.command[0]);
        command
            .args(&self.command[1..])
            .current_dir(cwd)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::from(log));
        self.env_scrub.apply(&mut command);
        for (key, value) in env {
            command.env(key, value);
        }
        // The role's environment goes last so nothing above can override it.
        role.apply(&mut command);
        // Own process group: signals reach only this provider.
        unsafe {
            command.pre_exec(|| {
                if libc::setsid() == -1 {
                    return Err(std::io::Error::last_os_error());
                }
                Ok(())
            });
        }
        self.adopt_child(crate::reaper::spawn(&mut command)?)
    }

    /// Typed protected transport. No command/env/cwd from agent params enters
    /// this path; only the owned context can yield a bound helper exec plan.
    #[cfg(all(unix, target_os = "linux", target_arch = "x86_64"))]
    pub(crate) fn launch_protected(
        self: &Arc<Self>,
        context: super::pi_guest::GuestCtx,
        routing: &crate::protected_pi_profile::Routing,
        stderr_log: &std::path::Path,
    ) -> Result<u32> {
        let plan = context.spawn_plan(routing)?;
        {
            let log = super::open_provider_log(stderr_log)?;
            // Not a pathname fallback: pre_exec must consume the verified fd.
            // This deliberately nonexistent target refuses if fd-exec cannot run.
            let mut command = Command::new("/cadence-protected-fd-exec-only");
            command
                .env_clear()
                .current_dir("/")
                .stdin(Stdio::piped())
                .stdout(Stdio::piped())
                .stderr(Stdio::from(log));
            plan.attach(&mut command);
            self.adopt_child(crate::reaper::spawn(&mut command)?)
        }
    }

    fn adopt_child(self: &Arc<Self>, mut child: std::process::Child) -> Result<u32> {
        let pid = child.id();
        let stdin = child
            .stdin
            .take()
            .ok_or_else(|| Error::internal("provider stdin unavailable"))?;
        let stdout = child
            .stdout
            .take()
            .ok_or_else(|| Error::internal("provider stdout unavailable"))?;
        {
            *self.stdin.lock().unwrap() = Some(stdin);
            self.inner.lock().unwrap().child = Some(child);
        }
        let adapter = Arc::clone(self);
        thread::spawn(move || adapter.read_loop(stdout));
        Ok(pid)
    }

    fn read_loop<R: Read + Send + 'static>(self: Arc<Self>, stdout: R) {
        for line in BufReader::new(stdout).lines() {
            let Ok(line) = line else { break };
            let Ok(message) = serde_json::from_str::<Value>(&line) else {
                continue;
            };
            if self.raw_lines {
                let method = message
                    .get("type")
                    .and_then(Value::as_str)
                    .unwrap_or("line")
                    .to_string();
                (self.on_message)(Incoming::Notification {
                    method,
                    params: message,
                });
                continue;
            }
            if message.get("method").is_none() {
                // Response to one of our requests.
                self.pending.resolve(&message);
                continue;
            }
            let method = message["method"].as_str().unwrap_or_default().to_string();
            let params = message.get("params").cloned().unwrap_or(Value::Null);
            if let Some(id) = message.get("id").cloned() {
                (self.on_message)(Incoming::Request { id, method, params });
            } else {
                (self.on_message)(Incoming::Notification { method, params });
            }
        }
        self.disconnected.store(true, Ordering::SeqCst);
        self.pending.fail_all("Provider process disconnected");
        // Wake protocol-level waiters (e.g. a turn-completion wait) that
        // do not sit on a pending RPC channel.
        (self.on_disconnect)();
    }

    /// CAD-1085: adopt an already-opened owned-console attachment. No
    /// command, environment or working directory is involved: the guest Pi
    /// process runs inside the measured OCI runtime, and this transport only
    /// carries its stdin/stdout. The reader thread demultiplexes stdout; a
    /// console EOF marks the endpoint disconnected exactly like a child exit.
    #[cfg_attr(
        not(all(target_os = "linux", target_arch = "x86_64")),
        allow(dead_code)
    )]
    pub(crate) fn adopt_console(
        self: &Arc<Self>,
        console: crate::protected_runtime::console::OwnerConsole,
    ) -> Result<u32> {
        if self.disconnected.load(Ordering::SeqCst) {
            return Err(Error::provider("Provider connection is closed"));
        }
        let parts = console.into_parts()?;
        {
            let mut guard = self
                .console_stdin
                .lock()
                .map_err(|_| Error::internal("console stdin lock poisoned"))?;
            if guard.is_some() {
                return Err(Error::internal("console stdin is already armed"));
            }
            *guard = Some(parts.stdin);
        }
        self.console_pid.store(parts.pid, Ordering::SeqCst);
        let adapter = Arc::clone(self);
        thread::spawn(move || adapter.read_loop(parts.stdout));
        Ok(parts.pid)
    }

    fn console_attached(&self) -> bool {
        self.console_pid.load(Ordering::SeqCst) != 0
    }

    /// Write one outbound frame. When the transport is already
    /// disconnected or stdin is already gone, provably no bytes left —
    /// a provider error, not `OutcomeUnknown`. Only a failed
    /// `write_all`/`flush` is genuinely uncertain: the request may or
    /// may not have reached the provider.
    pub fn send(&self, message: Value) -> Result<()> {
        if self.disconnected.load(Ordering::SeqCst) {
            return Err(Error::provider("Provider connection is closed"));
        }
        if self.console_attached() {
            let mut payload = message.to_string();
            payload.push('\n');
            let mut guard = self
                .console_stdin
                .lock()
                .map_err(|_| Error::internal("console stdin lock poisoned"))?;
            let stream = guard
                .as_mut()
                .ok_or_else(|| Error::provider("Provider connection is closed"))?;
            return stream
                .write_all(payload.as_bytes())
                .and_then(|()| stream.flush())
                .map_err(|e| {
                    Error::unknown(format!("Provider connection closed while writing: {e}"))
                });
        }
        let mut guard = self.stdin.lock().unwrap();
        let stdin = guard
            .as_mut()
            .ok_or_else(|| Error::provider("Provider connection is closed"))?;
        let mut payload = message.to_string();
        payload.push('\n');
        stdin
            .write_all(payload.as_bytes())
            .and_then(|()| stdin.flush())
            .map_err(|e| Error::unknown(format!("Provider connection closed while writing: {e}")))
    }

    /// [`Self::send`] that never blocks (CAD-323): a frame of at most
    /// `PIPE_BUF` bytes is written with `O_NONBLOCK` — all or nothing,
    /// by the pipe's atomicity guarantee — or not at all. A busy writer
    /// (another frame mid-write) or a full pipe is an `Err` with provably
    /// no bytes sent, so the caller can fall back (a signal) instead of
    /// hanging an interrupt, a stop or a shutdown behind the pipe.
    pub fn try_send(&self, message: Value) -> Result<()> {
        use std::os::unix::io::AsRawFd;
        if self.disconnected.load(Ordering::SeqCst) {
            return Err(Error::provider("Provider connection is closed"));
        }
        let mut payload = message.to_string();
        payload.push('\n');
        if payload.len() > libc::PIPE_BUF {
            return Err(Error::provider("frame too large for a non-blocking write"));
        }
        if self.console_attached() {
            let Ok(guard) = self.console_stdin.try_lock() else {
                return Err(Error::provider("provider stdin is busy with another write"));
            };
            let stream = guard
                .as_ref()
                .ok_or_else(|| Error::provider("Provider connection is closed"))?;
            let fd = stream.as_raw_fd();
            return write_nonblocking(fd, payload.as_bytes());
        }
        let Ok(guard) = self.stdin.try_lock() else {
            return Err(Error::provider("provider stdin is busy with another write"));
        };
        let stdin = guard
            .as_ref()
            .ok_or_else(|| Error::provider("Provider connection is closed"))?;
        let fd = stdin.as_raw_fd();
        write_nonblocking(fd, payload.as_bytes())
    }

    /// [`Self::request_timeout`] whose frame goes out through
    /// [`Self::try_send`] — the whole call is bounded by `timeout`.
    pub fn request_bounded(&self, method: &str, params: Value, timeout: Duration) -> Result<Value> {
        self.pending
            .request(|msg| self.try_send(msg), method, params, timeout)
    }

    /// JSON-RPC request/response with a bounded wait. A timeout is
    /// `OutcomeUnknown`: the request may have been delivered.
    pub fn request(&self, method: &str, params: Value) -> Result<Value> {
        self.request_timeout(method, params, REQUEST_TIMEOUT)
    }

    pub fn request_timeout(&self, method: &str, params: Value, timeout: Duration) -> Result<Value> {
        self.pending
            .request(|msg| self.send(msg), method, params, timeout)
    }

    /// Respond to a provider-initiated request (approval, user input).
    pub fn respond(&self, request_id: &Value, result: Value) -> Result<()> {
        self.send(json!({"id": request_id, "result": result}))
    }

    pub fn pid(&self) -> Option<u32> {
        let console = self.console_pid.load(Ordering::SeqCst);
        if console != 0 {
            return Some(console);
        }
        self.inner.lock().unwrap().child.as_ref().map(Child::id)
    }

    pub fn disconnected(&self) -> bool {
        self.disconnected.load(Ordering::SeqCst)
    }

    /// Signal the process group with `sig` (SIGINT interrupts a turn,
    /// SIGTERM ends the process). No-op once the child has exited.
    fn signal_group(&self, sig: libc::c_int) {
        if self.console_attached() {
            // A console attachment has no process group here: the Pi RPC
            // `abort` frame is the primary interrupt, and signalling would
            // reach some unrelated host process group.
            return;
        }
        let mut inner = self.inner.lock().unwrap();
        if let Some(child) = inner.child.as_mut() {
            if child.try_wait().ok().flatten().is_none() {
                if let Ok(pgid) = libc::pid_t::try_from(child.id()) {
                    let _ = crate::fd_fs::signal_process_group(pgid, sig);
                }
            }
        }
    }

    /// Interrupt the running turn without killing the process (SIGINT
    /// to the provider's own process group).
    pub fn interrupt(&self) {
        self.signal_group(libc::SIGINT);
    }

    /// Drop the stdin pipe — a stream-json provider treats EOF as a
    /// clean shutdown request and exits on its own.
    /// A writer blocked on a full pipe keeps the pipe; [`Self::close`]'s
    /// signals end the child and so unblock it.
    pub fn close_stdin(&self) {
        if let Ok(mut guard) = self.console_stdin.try_lock() {
            if let Some(stream) = guard.take() {
                let _ = stream.shutdown(std::net::Shutdown::Write);
                return;
            }
        }
        // A short frame in flight lets go at once; wait briefly for it.
        let deadline = std::time::Instant::now() + Duration::from_millis(200);
        loop {
            if let Ok(mut stdin) = self.stdin.try_lock() {
                stdin.take();
                return;
            }
            if std::time::Instant::now() >= deadline {
                return;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
    }

    /// Poll for child exit up to `timeout`; true when the process ended.
    pub fn wait_exit(&self, timeout: Duration) -> bool {
        if self.console_attached() {
            let deadline = std::time::Instant::now() + timeout;
            while std::time::Instant::now() < deadline {
                if self.disconnected.load(Ordering::SeqCst) {
                    return true;
                }
                std::thread::sleep(Duration::from_millis(50));
            }
            return self.disconnected.load(Ordering::SeqCst);
        }
        let deadline = std::time::Instant::now() + timeout;
        loop {
            {
                let mut inner = self.inner.lock().unwrap();
                match inner.child.as_mut().map(|c| c.try_wait()) {
                    Some(Ok(Some(_))) => return true,
                    Some(Ok(None)) => {}
                    _ => return true, // no child (or reaped) -> treat as exited
                }
            }
            if std::time::Instant::now() >= deadline {
                return false;
            }
            std::thread::sleep(Duration::from_millis(50));
        }
    }

    /// Graceful terminate, then kill — scoped to this adapter's own process
    /// group only.
    pub fn close(&self) {
        if let Ok(mut guard) = self.console_stdin.try_lock() {
            if let Some(stream) = guard.take() {
                let _ = stream.shutdown(std::net::Shutdown::Both);
            }
        }
        self.console_pid.store(0, Ordering::SeqCst);
        let mut inner = self.inner.lock().unwrap();
        if let Some(mut child) = inner.child.take() {
            if child.try_wait().ok().flatten().is_none() {
                let pgid = libc::pid_t::try_from(child.id()).ok();
                if let Some(pgid) = pgid {
                    let _ = crate::fd_fs::signal_process_group(pgid, libc::SIGTERM);
                }
                for _ in 0..50 {
                    if child.try_wait().ok().flatten().is_some() {
                        break;
                    }
                    std::thread::sleep(Duration::from_millis(100));
                }
                if child.try_wait().ok().flatten().is_none() {
                    if let Some(pgid) = pgid {
                        let _ = crate::fd_fs::signal_process_group(pgid, libc::SIGKILL);
                    }
                    let _ = child.wait();
                }
            }
        }
        drop(inner);
        // A writer still blocked (a descendant outside the group keeps
        // the pipe open) holds its own lock; never wait on it here.
        if let Ok(mut stdin) = self.stdin.try_lock() {
            stdin.take();
        }
    }
}

/// One non-blocking all-or-nothing write of a bounded frame.
fn write_nonblocking(fd: std::os::unix::io::RawFd, payload: &[u8]) -> Result<()> {
    // SAFETY: fcntl/write on a fd this adapter owns and holds locked; the
    // original flags are restored before returning.
    unsafe {
        let flags = libc::fcntl(fd, libc::F_GETFL);
        if flags < 0 {
            return Err(Error::provider("provider stdin flags unreadable"));
        }
        libc::fcntl(fd, libc::F_SETFL, flags | libc::O_NONBLOCK);
        let n = libc::write(fd, payload.as_ptr().cast(), payload.len());
        let err = std::io::Error::last_os_error();
        libc::fcntl(fd, libc::F_SETFL, flags);
        if n == payload.len() as isize {
            Ok(())
        } else if n < 0 && err.kind() == std::io::ErrorKind::WouldBlock {
            Err(Error::provider(
                "provider stdin is full — the write would block",
            ))
        } else {
            Err(Error::unknown(format!(
                "Provider connection closed while writing: {err}"
            )))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Instant;

    /// A provider that never reads its stdin.
    fn deaf(dir: &std::path::Path) -> Arc<StdioAdapter> {
        let adapter = StdioAdapter::new_lines(
            &["sleep".to_string(), "60".to_string()],
            EnvScrub::names(&[]),
            Box::new(|_| {}),
            Box::new(|| {}),
        );
        adapter
            .launch(
                dir.to_str().unwrap(),
                &dir.join("stderr.log"),
                &[],
                &crate::adapter::reviewer_gh_env(
                    &crate::adapter::ProviderEnv::default(),
                    "worker",
                    dir,
                )
                .unwrap(),
            )
            .unwrap();
        adapter
    }

    /// CAD-323 review N1: a full stdin pipe makes `try_send` fail at
    /// once instead of blocking; a `send` blocked on that pipe never
    /// holds up `try_send`, the signal fallback or `close`.
    #[test]
    fn try_send_never_blocks_on_a_full_or_busy_pipe() {
        let dir = tempfile::TempDir::new().unwrap();
        let adapter = deaf(dir.path());
        let frame = json!({"type": "control_request", "request": {"subtype": "interrupt"}});
        let started = Instant::now();
        let mut sent = 0;
        while adapter.try_send(frame.clone()).is_ok() {
            sent += 1;
            assert!(sent < 100_000, "the pipe never filled");
        }
        assert!(sent > 0);
        assert!(started.elapsed() < Duration::from_secs(5));

        // A blocking writer parked on the full pipe.
        let writer = Arc::clone(&adapter);
        let blocked = std::thread::spawn(move || writer.send(json!({"big": "x".repeat(1 << 16)})));
        let deadline = Instant::now() + Duration::from_secs(5);
        while adapter.stdin.try_lock().is_ok() {
            assert!(
                Instant::now() < deadline,
                "writer never acquired the full pipe"
            );
            std::thread::sleep(Duration::from_millis(10));
        }
        let t = Instant::now();
        assert!(adapter.try_send(frame.clone()).is_err());
        adapter.interrupt(); // the SIGINT fallback: child lock only
        adapter.close_stdin();
        adapter.close();
        assert!(t.elapsed() < Duration::from_secs(8), "{:?}", t.elapsed());
        assert!(
            blocked.join().unwrap().is_err(),
            "the writer failed once the child died"
        );
    }
}
