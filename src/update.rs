//! `cadence update` (CAD-561) — the everyday path: one command that
//! wraps lease, backup, attested install, bounded drain, restart,
//! health check and auto-rollback.
//!
//! `upgrade` and `rollout` stay the low-level layer; this module
//! orchestrates them:
//!
//! 1. **check** — newest green `main` build ([`crate::upgrade`]), the
//!    merged PR titles between it and the linked release, whether the
//!    new build's schema crosses the store's, and what would block
//!    (a lease another identity holds, in-flight turns);
//! 2. **lease** — auto-claimed for the target and auto-released at the
//!    end. A lease another identity holds is reported as "update in
//!    progress by X since T", never as a raw lease error;
//! 3. **backup** — `cadence backup` into a directory *outside* the
//!    state dir by default, recorded as the lease's backup receipt, so
//!    a schema crossing is authorized and a restore has a manifest;
//! 4. **install** — the attested CI build, side by side under
//!    `<releases>/<sha>` (the link is not moved yet);
//! 5. **drain** — the daemon stops starting new turns
//!    ([`crate::daemon`]'s `update_drain`), the command shows exactly
//!    what it waits on ("waiting for 3 turns: swe-554 (12m), …") and
//!    waits at most `--drain` (default 10m). `--now` switches at once;
//! 6. **switch** — the new binary's `daemon restart --ui` (running
//!    turns are interrupted only when the drain timed out; the
//!    existing resume/adoption path brings them back);
//! 7. **health** — the daemon and the board must answer health on the
//!    new build within [`HEALTH_TIMEOUT`]; otherwise the link is
//!    repointed back to the previous release, restarted, and the
//!    failure is reported;
//! 8. **commit** — the previous [`DEFAULT_KEEP`] releases are kept,
//!    older ones pruned; the drain is lifted and the lease released.
//!
//! Operator-only throughout: the CLI path is refused inside a pane and
//! outside one it needs `--as <identity>` with the same process proof
//! as `rollout claim --as`; the board path is the operator's session
//! plus peer proof. Agents can never trigger an update.
//!
//! **One run per state dir.** [`RunLock`] takes an exclusive `flock` on
//! `<state>/update.lock` for the whole run, so two `update --as X` runs
//! (or two boards) can never both proceed on an identity-only lease
//! reuse; the second refuses at once.
//!
//! **The board never runs the pipeline in-process** (CAD-561 r2). The
//! switch restarts the board, so a pipeline inside it would SIGTERM its
//! own process before `ui start` — leaving the daemon switched, the
//! board down and the lease held. Instead the board spawns a detached
//! `cadence update` helper ([`PROGRESS_FILE`] carries its progress and
//! its result); the helper outlives the board, and the restarted board
//! keeps reading the same file until the run ends.

use std::fs::OpenOptions;
use std::io::Write;
use std::os::fd::AsRawFd;
use std::os::unix::fs::{MetadataExt, OpenOptionsExt};
use std::path::{Path, PathBuf};
use std::time::Duration;

use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use crate::error::{Error, Result};
use crate::rollout;
use crate::upgrade::{self, Current, Layout, ReleaseSource};

/// How long the drain waits for in-flight turns before switching anyway.
pub const DEFAULT_DRAIN: Duration = Duration::from_secs(600);
/// How many previous releases stay under the releases dir.
pub const DEFAULT_KEEP: usize = 3;
/// The daemon (and board) must answer health on the new build within this.
pub const HEALTH_TIMEOUT: Duration = Duration::from_secs(90);
/// The lease an update takes; long enough for a slow drain and a restart.
pub const LEASE_TTL: Duration = Duration::from_secs(3600);
/// The `reason` of the pre-update backup and the lease's claim.
pub const BACKUP_REASON: &str = "pre-update";
/// Backups kept in the update backup directory (the same `--reason`).
pub const BACKUP_KEEP: usize = 5;
/// The state-dir file naming a pending update, read by the daemon at
/// boot (so a restart mid-update stays drained) and by the board (the
/// draining banner). Written and removed by the update itself.
pub const UPDATE_FILE: &str = "update.json";
/// A pending-update file not written for this long is stale — an update
/// that died without cleaning up — and the daemon ignores it. The file's
/// mtime is the update's heartbeat: the pipeline rewrites the marker on
/// every phase change and every minute of the drain, so a live update is
/// never older than this, and a dead one stops draining the fleet within
/// minutes instead of wedging it.
pub const UPDATE_STALE_SECS: f64 = 300.0;
/// The re-entry lock: an exclusive `flock` held for the whole run, so
/// one update per state dir at a time whatever the identity.
pub const LOCK_FILE: &str = "update.lock";
/// The board's Update card reads this while a detached helper runs: one
/// progress line per step, then one terminal JSON record. Written 0600.
pub const PROGRESS_FILE: &str = "update-progress.jsonl";

/// The default backup directory for an update: a sibling of the state
/// dir, so the copy survives a state-dir mishap and needs no manual
/// copy for `rollout backup` (CAD-561 acceptance 3).
pub fn default_backup_dir(state_dir: &Path) -> PathBuf {
    state_dir
        .parent()
        .unwrap_or(state_dir)
        .join("cadence-backups")
}

/// `<state dir>/update.json`.
pub fn update_file(state_dir: &Path) -> PathBuf {
    state_dir.join(UPDATE_FILE)
}

/// `<state dir>/update.lock`.
pub fn lock_file(state_dir: &Path) -> PathBuf {
    state_dir.join(LOCK_FILE)
}

/// `<state dir>/update-progress.jsonl`.
pub fn progress_file(state_dir: &Path) -> PathBuf {
    state_dir.join(PROGRESS_FILE)
}

/// Open one of the state dir's private files for writing — 0600 when it
/// is created, and refusing what a same-uid process could have planted
/// (CAD-561 r3): `O_NOFOLLOW` (a symlink fails the open instead of
/// redirecting the write), only a regular file, only one this uid owns,
/// and no group/other access (a pre-planted file keeps its mode —
/// `mode(0o600)` applies only at creation). The lock, the marker and
/// the progress log all go through here.
///
/// `truncate` shortens the file only after every check has passed —
/// never `O_TRUNC` at open, which cut the target through a planted
/// hardlink before the refusal could fire (CAD-561 r4). A file with a
/// second name (`nlink > 1`) is refused outright: whatever shares the
/// inode must not be shortened or written through this path.
pub fn open_private(path: &Path, append: bool, truncate: bool) -> Result<std::fs::File> {
    let file = OpenOptions::new()
        .create(true)
        .write(true)
        .append(append)
        .mode(0o600)
        // O_NONBLOCK keeps a planted FIFO from blocking the open (it
        // fails ENXIO with no reader, and the checks below refuse it
        // when one is there).
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(path)
        .map_err(|e| {
            Error::rejected(format!(
                "{}: {e} — refusing to write the update state through it",
                path.display()
            ))
        })?;
    let meta = file.metadata()?;
    if !meta.file_type().is_file() {
        return Err(Error::rejected(format!(
            "{} is not a regular file — refusing to write the update state",
            path.display()
        )));
    }
    // SAFETY: geteuid takes no arguments and cannot fail.
    let uid = unsafe { libc::geteuid() };
    if meta.uid() != uid {
        return Err(Error::rejected(format!(
            "{} is owned by uid {}, not this run's uid {uid} — refusing to write it",
            path.display(),
            meta.uid()
        )));
    }
    if meta.mode() & 0o077 != 0 {
        return Err(Error::rejected(format!(
            "{} is group/other-accessible (mode {:o}) — refusing to write it; remove it \
             and rerun",
            path.display(),
            meta.mode() & 0o777
        )));
    }
    if meta.nlink() != 1 {
        return Err(Error::rejected(format!(
            "{} has {} names — a shared file is not a private state file; refusing to \
             write it",
            path.display(),
            meta.nlink()
        )));
    }
    if truncate {
        file.set_len(0)?;
    }
    Ok(file)
}

/// The run's exclusive hold on `<state>/update.lock` — released when it
/// drops, or by the kernel when the process exits. Non-blocking: a
/// second update refuses at once instead of queueing behind the first.
#[derive(Debug)]
pub struct RunLock {
    _file: std::fs::File,
}

impl RunLock {
    /// Take the re-entry lock, or refuse naming the file. The lock is
    /// the authority for "one update at a time": the lease alone cannot
    /// tell a crashed predecessor of the same identity from a live one.
    pub fn acquire(state_dir: &Path) -> Result<RunLock> {
        let path = lock_file(state_dir);
        let file = open_private(&path, false, false)?;
        // SAFETY: plain syscall on a descriptor this function owns.
        if unsafe { libc::flock(file.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) } != 0 {
            return Err(Error::rejected(format!(
                "an update is already running on this state dir ({} is held) — wait \
                 for it to finish; `cadence update status` shows what it is doing",
                path.display()
            )));
        }
        Ok(RunLock { _file: file })
    }
}

/// `run` and `rollback` keep this alive until the caller drops it.
/// Guidance sync has to happen before the lock drops, or a later update
/// can switch builds and then be overwritten by the earlier post-step.
#[derive(Debug)]
pub struct LockedReport {
    pub report: RunReport,
    _lock: RunLock,
}

impl std::ops::Deref for LockedReport {
    type Target = RunReport;

    fn deref(&self) -> &Self::Target {
        &self.report
    }
}

/// One record of the run log. `Running` opens it (after the re-entry
/// lock); `Finished`/`Failed` close it. Plain progress lines sit between.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(tag = "update_run", rename_all = "snake_case")]
enum RunRecord {
    /// The helper started; its pid lets a reader tell a run that is
    /// still going from one that died without a terminal record.
    Running {
        pid: u32,
        by: String,
        at: f64,
    },
    Finished {
        at: f64,
        report: Value,
    },
    Failed {
        at: f64,
        error: String,
    },
}

/// Open the run log: truncate it (each run's log is its own), then
/// record the running process. 0600 — the log names the operator's run.
pub fn run_log_start(path: &Path, pid: u32, by: &str, at: f64) -> Result<()> {
    open_private(path, false, true)?;
    append_record(
        path,
        &RunRecord::Running {
            pid,
            by: by.to_string(),
            at,
        },
    )
}

/// Append one progress line. Best-effort: a run whose log cannot be
/// written still runs (the line is on stdout/stderr too).
pub fn run_log_line(path: &Path, line: &str) {
    if let Ok(mut file) = open_private(path, true, false) {
        let _ = writeln!(file, "{line}");
    }
}

/// Record the finished run and its report.
pub fn run_log_finish(path: &Path, report: &RunReport, at: f64) {
    let _ = append_record(
        path,
        &RunRecord::Finished {
            at,
            report: report.to_json(),
        },
    );
}

/// Record the failure that ended the run.
pub fn run_log_fail(path: &Path, error: &str, at: f64) {
    let _ = append_record(
        path,
        &RunRecord::Failed {
            at,
            error: error.to_string(),
        },
    );
}

/// A helper that exited before its run log recorded anything: the board
/// already answered `started`, but the helper died before
/// [`run_log_start`] (the CLI gate or the re-entry lock refused it), so
/// the card would show neither a result nor an error. Write the terminal
/// record it reads; the helper's stderr is the log, so its last line is
/// the reason when it left one (CAD-561 r3).
pub fn run_log_never_started(state_dir: &Path, status: std::process::ExitStatus) {
    let view = read_run_log(state_dir);
    if view.pid.is_some() || view.result.is_some() || view.error.is_some() {
        return;
    }
    let reason = match view.lines.last() {
        Some(line) if !line.trim().is_empty() => line.clone(),
        _ => match status.code() {
            Some(code) => format!("exit {code}"),
            None => "killed by a signal".to_string(),
        },
    };
    run_log_fail(
        &progress_file(state_dir),
        &format!("never started ({reason})"),
        crate::rollout::unix_now(),
    );
}

fn append_record(path: &Path, record: &RunRecord) -> Result<()> {
    let text = serde_json::to_string(record)
        .map_err(|e| Error::internal(format!("{}: {e}", path.display())))?;
    let mut file = open_private(path, true, false)?;
    writeln!(file, "{text}")?;
    Ok(())
}

/// What the board's Update card reads back: the run's state, its
/// progress lines, and its result or failure.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct RunLogView {
    /// A run started, has not recorded an end, and its process is alive.
    pub running: bool,
    /// The running process, when a run started.
    pub pid: Option<u32>,
    /// The identity the run recorded.
    pub by: Option<String>,
    /// The progress lines — everything that is not a record.
    pub lines: Vec<String>,
    /// The finished run's report.
    pub result: Option<Value>,
    /// The failure the run recorded; a run whose process died without a
    /// terminal record gets the fact stated here.
    pub error: Option<String>,
    /// When the run started / ended.
    pub started_at: Option<f64>,
    pub finished_at: Option<f64>,
}

/// Read `<state>/update-progress.jsonl`. A missing file is an empty
/// view; a run that started and whose process is gone without a
/// terminal record is not `running` and carries the fact as its error.
pub fn read_run_log(state_dir: &Path) -> RunLogView {
    let Ok(text) = std::fs::read_to_string(progress_file(state_dir)) else {
        return RunLogView::default();
    };
    let mut view = RunLogView::default();
    let mut ended = false;
    for line in text.lines() {
        match serde_json::from_str::<RunRecord>(line) {
            Ok(RunRecord::Running { pid, by, at }) => {
                view.pid = Some(pid);
                view.by = Some(by);
                view.started_at = Some(at);
            }
            Ok(RunRecord::Finished { at, report }) => {
                view.result = Some(report);
                view.finished_at = Some(at);
                ended = true;
            }
            Ok(RunRecord::Failed { at, error }) => {
                view.error = Some(error);
                view.finished_at = Some(at);
                ended = true;
            }
            Err(_) => {
                if !line.trim().is_empty() {
                    view.lines.push(line.to_string());
                }
            }
        }
    }
    view.running = view.pid.is_some_and(pid_alive) && !ended;
    if !view.running && !ended && view.pid.is_some() {
        let pid = view.pid.unwrap_or_default();
        view.error = Some(format!(
            "the update process (pid {pid}) stopped before it finished — see the log"
        ));
    }
    view
}

/// Is `pid` a live process — not gone, not a zombie? A helper that
/// exited but was not reaped must not read as running.
pub fn pid_alive(pid: u32) -> bool {
    match std::fs::read_to_string(format!("/proc/{pid}/stat")) {
        Ok(stat) => stat
            .rsplit_once(')')
            .is_some_and(|(_, rest)| !rest.trim_start().starts_with('Z')),
        Err(_) => false,
    }
}

/// What a pending update looks like to another process.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct PendingUpdate {
    /// `draining`, `switching`, `verifying` — the phase the update is in.
    pub phase: String,
    pub target: String,
    pub from: Option<String>,
    pub by: String,
    pub since: f64,
}

impl PendingUpdate {
    pub fn to_json(&self) -> Value {
        serde_json::to_value(self).unwrap_or(Value::Null)
    }
}

/// Read `<state>/update.json` — `None` when absent, unreadable, or not
/// written for [`UPDATE_STALE_SECS`] (its mtime is the heartbeat).
pub fn pending_update(state_dir: &Path) -> Option<PendingUpdate> {
    let path = update_file(state_dir);
    let text = std::fs::read_to_string(&path).ok()?;
    let pending: PendingUpdate = serde_json::from_str(&text).ok()?;
    let written = std::fs::metadata(&path)
        .and_then(|m| m.modified())
        .ok()?
        .duration_since(std::time::UNIX_EPOCH)
        .ok()?
        .as_secs_f64();
    (pending.since > 0.0 && rollout::unix_now() - written < UPDATE_STALE_SECS).then_some(pending)
}

/// Write the pending-update marker (the daemon and the board read it).
/// 0600: the daemon only trusts it from the live lease holder anyway
/// (CAD-561 r2), and the file should not be world-readable regardless.
pub fn write_pending(state_dir: &Path, pending: &PendingUpdate) -> Result<()> {
    let path = update_file(state_dir);
    let text = serde_json::to_string_pretty(pending)
        .map_err(|e| Error::internal(format!("update.json: {e}")))?;
    let mut file = open_private(&path, false, true)?;
    file.write_all(text.as_bytes())?;
    Ok(())
}

/// Remove the marker. Missing is fine.
pub fn clear_pending(state_dir: &Path) {
    let _ = std::fs::remove_file(update_file(state_dir));
}

/// One in-flight turn — what the drain waits on.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Waiter {
    pub alias: String,
    pub message: String,
    pub state: String,
    pub age_secs: u64,
}

impl Waiter {
    /// `swe-554 (12m)` — minutes once past a minute, else seconds.
    pub fn render(&self) -> String {
        if self.age_secs >= 60 {
            format!("{} ({}m)", self.alias, self.age_secs / 60)
        } else {
            format!("{} ({}s)", self.alias, self.age_secs)
        }
    }
}

/// `waiting for 3 turns: swe-554 (12m), …`
pub fn render_waiting(waiters: &[Waiter]) -> String {
    let list = waiters
        .iter()
        .map(Waiter::render)
        .collect::<Vec<_>>()
        .join(", ");
    format!(
        "waiting for {} turn{}: {list}",
        waiters.len(),
        if waiters.len() == 1 { "" } else { "s" }
    )
}

/// What `cadence update --check` reports, changing nothing.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CheckReport {
    pub current: Option<String>,
    pub current_version: Option<String>,
    pub target: String,
    pub target_version: Option<String>,
    pub up_to_date: bool,
    /// Merged PR titles, or `None` when the source cannot provide them.
    pub changes: Option<Vec<String>>,
    /// The store's schema, when a database exists.
    pub schema_current: Option<i64>,
    /// The target build's `SCHEMA_VERSION`, read from the repository at
    /// that sha — `None` when it cannot be read.
    pub schema_target: Option<i64>,
    /// The target build's schema is newer than the store's.
    pub migration: bool,
    /// The active lease, when one is held.
    pub lease: Option<Value>,
    /// In-flight turns right now.
    pub waiters: Vec<Waiter>,
    /// What would block an update, in operator words.
    pub blockers: Vec<String>,
    /// CAD-1235: why `update` refuses this target outright (a downgrade,
    /// an older schema, or ancestry that cannot be proven). Also listed
    /// in `blockers`; `run` stops on these, never on a lease or a drain.
    pub refusals: Vec<String>,
    /// The target is older than the running build or the store.
    pub older: bool,
}

impl CheckReport {
    /// The plain progress lines (the `--json` form keeps the struct).
    pub fn lines(&self) -> Vec<String> {
        let mut out = Vec::new();
        match (&self.current, &self.current_version) {
            (Some(sha), Some(version)) => out.push(format!("current: {sha} ({version})")),
            (Some(sha), None) => out.push(format!("current: {sha}")),
            (None, _) => out.push("current: no cadence link installed".to_string()),
        }
        let mut target = format!("available: {}", self.target);
        if let Some(version) = &self.target_version {
            target.push_str(&format!(" ({version})"));
        }
        if self.up_to_date {
            out.push(format!("{target} — already installed"));
        } else {
            out.push(target);
        }
        if self.older {
            out.push("changes: the target is older than current — no changes list".to_string());
        } else if let Some(changes) = &self.changes {
            if !changes.is_empty() {
                out.push(format!("changes: {} merged PR(s)", changes.len()));
                for change in changes {
                    out.push(format!("  - {change}"));
                }
            } else if !self.up_to_date {
                out.push(
                    "changes: no merged PR titles recorded between the two builds".to_string(),
                );
            }
        } else if !self.up_to_date {
            out.push("changes: unavailable from this release source".to_string());
        }
        out.push(match (self.schema_current, self.schema_target) {
            (Some(from), Some(to)) if to > from => format!(
                "schema: migration {from} → {to} (covered by the pre-update backup receipt)"
            ),
            (Some(from), Some(to)) if to == from => format!("schema: no change ({from})"),
            (Some(from), Some(to)) => format!("schema: target {to} is older than the store {from}"),
            (Some(from), None) => {
                format!("schema: store {from}; the target build's schema could not be read")
            }
            (None, Some(to)) => format!("schema: fresh store; target build is {to}"),
            (None, None) => "schema: no database yet".to_string(),
        });
        if let Some(lease) = &self.lease {
            out.push(format!(
                "lease: held by {} since {}",
                lease["holder"].as_str().unwrap_or("?"),
                fmt_epoch(lease["claimed_at"].as_f64().unwrap_or(0.0))
            ));
        } else {
            out.push("lease: free".to_string());
        }
        if self.waiters.is_empty() {
            out.push("busy: no turns in flight".to_string());
        } else {
            out.push(format!("busy: {}", render_waiting(&self.waiters)));
        }
        for blocker in &self.blockers {
            out.push(format!("blocked: {blocker}"));
        }
        out
    }

    pub fn to_json(&self) -> Value {
        json!({
            "current": self.current,
            "current_version": self.current_version,
            "target": self.target,
            "target_version": self.target_version,
            "up_to_date": self.up_to_date,
            "changes_available": self.changes.is_some(),
            "changes": self.changes,
            "change_count": self.changes.as_ref().map(Vec::len),
            "schema": {"current": self.schema_current, "target": self.schema_target,
                       "migration": self.migration},
            "lease": self.lease,
            "waiters": self.waiters.iter().map(|w| json!({
                "alias": w.alias, "message": w.message, "state": w.state,
                "age_secs": w.age_secs,
            })).collect::<Vec<_>>(),
            "blockers": self.blockers,
            "refusals": self.refusals,
            "older": self.older,
        })
    }
}

/// `cadence update`'s options.
#[derive(Debug, Clone)]
pub struct Options {
    /// Wait at most this long for in-flight turns before switching.
    pub drain: Duration,
    /// Switch immediately: no drain wait (interrupted turns resume).
    pub now: bool,
    /// Previous releases kept under the releases dir.
    pub keep: usize,
    /// Where the pre-update backup goes [default: [`default_backup_dir`]].
    pub backup_dir: Option<PathBuf>,
}

impl Default for Options {
    fn default() -> Self {
        Self {
            drain: DEFAULT_DRAIN,
            now: false,
            keep: DEFAULT_KEEP,
            backup_dir: None,
        }
    }
}

/// What the switch's restart reported. A restart that exits non-zero —
/// or that cannot be run at all — is not fatal (CAD-561 r3): the daemon
/// and the board may still be up on the new build (a fenced turn makes
/// `daemon restart` exit non-zero), or the daemon may be down (a failed
/// `daemon start`), and only the health check can tell. The pipeline
/// always proceeds to [`health_wait`], which repoints when the new build
/// does not answer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RestartOutcome {
    /// The restart command exited 0.
    Clean,
    /// The restart command exited non-zero, or could not be run: the
    /// complaint to report as a warning line.
    Unclean(String),
}

/// The host the pipeline runs against: production talks to the daemon
/// and the filesystem; tests pass a fake. Every step the acceptance
/// names is behind this seam.
pub trait UpdateHost {
    fn state_dir(&self) -> &Path;
    fn layout(&self) -> &Layout;
    fn source(&self) -> &dyn ReleaseSource;
    /// The proven operator identity the lease is claimed under.
    fn identity(&self) -> &str;
    /// One plain progress line.
    fn progress(&self, line: &str);
    /// In-flight turns right now (the drain's waiters).
    fn waiters(&self) -> Result<Vec<Waiter>>;
    /// Record the pending-update phase, or clear it with `None`.
    fn set_pending(&self, pending: Option<&PendingUpdate>) -> Result<()>;
    /// The marker this process last recorded — the drain re-assertion
    /// re-writes it so its `since` stays the update's own start.
    fn pending(&self) -> Option<PendingUpdate>;
    /// Ask the daemon to stop starting new turns (`true`) or lift it.
    fn set_drain(&self, on: bool) -> Result<()>;
    /// Restart the daemon on `binary` (the new release), blocking until
    /// the restart command returns. A non-clean restart is
    /// [`RestartOutcome::Unclean`], not an error: the health check that
    /// always follows decides (CAD-561 r3).
    fn restart(&self, binary: &Path) -> Result<RestartOutcome>;
    /// The answering daemon's build commit (`None`: no daemon).
    fn daemon_build(&self) -> Result<Option<String>>;
    /// The answering board's build commit (`None`: no board running).
    fn board_build(&self) -> Result<Option<String>>;
    /// Was a board running before the switch? [`health_wait`] requires
    /// one that was to answer on the new build: a board that never comes
    /// back is not health, and the pipeline rolls back.
    fn board_running(&self) -> bool;
    /// Start the board on `binary` (the build just restored by a
    /// rollback). Blocks until a start succeeds or the host gives up.
    /// CAD-1251: the restart stops the board by pid and its own start
    /// can lose to a loaded host, so the rollback starts it itself.
    fn start_board(&self, binary: &Path) -> Result<()>;
    /// The run's progress log, when the caller asked for one — the
    /// board's detached helper does (`--progress`). `run` truncates it,
    /// records the start and the end; the host appends each progress
    /// line to it. `None`: no log (the plain CLI, the tests' fake).
    fn progress_log(&self) -> Option<PathBuf> {
        None
    }
    fn now(&self) -> f64;
    fn sleep(&self, duration: Duration);
    /// CAD-1187: `--to <full-sha>` — the commit the operator pinned
    /// instead of the approved production candidate. The install still
    /// goes through [`upgrade::run`]'s checks (on main, CI green on that
    /// sha, sha256, manifest, build-provenance attestation).
    fn pin(&self) -> Option<&str> {
        None
    }
}

/// What `cadence update` did, for `--json` and the report.
#[derive(Debug, Clone)]
pub struct RunReport {
    pub check: CheckReport,
    pub lease: Option<Value>,
    pub backup: Option<Value>,
    pub install: Option<Value>,
    pub drain: Value,
    pub restart: Value,
    pub health: Value,
    pub rolled_back: bool,
    pub pruned: Vec<String>,
    pub lines: Vec<String>,
}

impl RunReport {
    pub fn to_json(&self) -> Value {
        json!({
            "check": self.check.to_json(),
            "lease": self.lease,
            "backup": self.backup,
            "install": self.install,
            "drain": self.drain,
            "restart": self.restart,
            "health": self.health,
            "rolled_back": self.rolled_back,
            "pruned": self.pruned,
            "lines": self.lines,
        })
    }
}

fn fmt_epoch(secs: f64) -> String {
    if secs <= 0.0 {
        return "unknown".to_string();
    }
    crate::issue::time::basic(secs as i64)
}

/// A release's version string, known only when `sha` is this running
/// process: a manifest records no version, and the running build's version
/// says nothing about another commit (CAD-2007). `None`: the caller prints
/// the sha alone.
fn version_of(layout: &Layout, sha: &str) -> Option<String> {
    let binary = layout.binary(sha);
    let me = std::fs::canonicalize(std::env::current_exe().ok()?).ok()?;
    (std::fs::canonicalize(&binary).ok()? == me).then(|| {
        format!(
            "{}+{}",
            cadence_agent::HOST_VERSION,
            crate::overview::BUILD_COMMIT
        )
    })
}

/// `cadence update --check`: resolve the newest green main build, the
/// linked release, the changes between them, the schema crossing and
/// the blockers — changing nothing.
pub fn check(host: &dyn UpdateHost) -> Result<CheckReport> {
    let layout = host.layout();
    let src = host.source();
    let state_dir = host.state_dir();
    let current = upgrade::current(layout)?;
    if current == Current::NotSymlink {
        return Err(Error::rejected(format!(
            "{} exists and is not a symlink — refusing to replace it. Move it aside \
             (or into {}/<sha>/cadence), then rerun",
            layout.link.display(),
            layout.releases.display()
        )));
    }
    let current_sha = match &current {
        Current::Link { sha, .. } => sha.clone(),
        _ => None,
    };
    if let Some(pin) = host.pin().filter(|p| !upgrade::is_full_sha(p)) {
        return Err(Error::rejected(format!(
            "--to must be a full 40-character lowercase commit id, got `{pin}` \
             (copy it from `git rev-parse` or `gh run list`)"
        )));
    }
    src.check_auth()?;
    let target = match host.pin() {
        Some(pin) => pin.to_string(),
        None => {
            // CAD-1455: a published release source selects the latest
            // published subject explicitly — a catalogue fact, never a
            // fabricated live run status.
            if src.published() {
                let sha = src.published_source()?.ok_or_else(|| {
                    Error::rejected(format!(
                        "the configured release source publishes no release in {} yet — \
                         refusing",
                        src.repo()
                    ))
                })?;
                if !upgrade::is_full_sha(&sha) {
                    return Err(Error::rejected(format!(
                        "the published release names source `{sha}`, not a full commit id \
                         — refusing the configured source"
                    )));
                }
                sha
            } else {
                let run = src.latest_green_main()?.ok_or_else(|| {
                    Error::rejected(format!(
                        "no approved production candidate in {} — stage a successful main CI artifact \
                         and approve the production job in `{}`",
                        src.repo(),
                        upgrade::STAGING_WORKFLOW
                    ))
                })?;
                if !upgrade::is_full_sha(&run.head_sha) {
                    return Err(Error::internal(format!(
                        "run {} reports head sha `{}`, not a full commit id",
                        run.id, run.head_sha
                    )));
                }
                run.head_sha
            }
        }
    };
    let up_to_date = current_sha.as_deref() == Some(target.as_str());
    // A target that is not on main can never be installed; refuse here,
    // before the lease and the backup, not deep inside the install.
    if !up_to_date {
        match src.on_main(&target)? {
            upgrade::OnMain::Yes => {}
            upgrade::OnMain::No(status) => {
                return Err(Error::rejected(format!(
                    "{target} is not on {} in {} (compare status: {status}) — only builds of \
                     merged commits are installable",
                    upgrade::MAIN,
                    src.repo()
                )))
            }
            upgrade::OnMain::Unknown => {
                return Err(Error::rejected(format!(
                    "{target} is not a commit {} knows — not on {}",
                    src.repo(),
                    upgrade::MAIN
                )))
            }
        }
    }
    let schema_current = rollout::store_schema(state_dir)?;
    let schema_target = src.schema_version(&target).unwrap_or(None);
    // CAD-1235: `update` only moves forward. With target as base and
    // current as head, "behind" means the target is newer; "ahead" means
    // it is older. Unproven ancestry fails closed when current is known.
    // `--rollback` is the one way back.
    let mut refusals = Vec::new();
    let mut older = false;
    if let (Some(from), false) = (&current_sha, up_to_date) {
        let builds = format!(
            "target {target} (schema {}) vs running build {from} (store schema {})",
            schema_target.map_or("unknown".to_string(), |v| v.to_string()),
            schema_current.map_or("unknown".to_string(), |v| v.to_string()),
        );
        match src.compare(&target, from) {
            Ok(Some(status)) if status == "behind" => {}
            Ok(Some(status)) if status == "ahead" => {
                older = true;
                refusals.push(format!(
                    "{builds}: target is older than current — `cadence update` only moves \
                     forward. Approve a newer staging candidate, or use `cadence update \
                     --rollback` for an intended rollback"
                ));
            }
            Ok(Some(status)) => refusals.push(format!(
                "{builds}: target is not a descendant of current (compare status: {status}) \
                 — `cadence update` only moves forward. Approve a newer staging candidate, \
                 or use `cadence update --rollback` for an intended rollback"
            )),
            Ok(None) | Err(_) => refusals.push(format!(
                "{builds}: cannot prove target is newer than current: the release source gave no \
                 ancestry answer. Refusing rather than guessing — retry or approve a newer staging \
                 candidate, or use `cadence update --rollback` for an intended rollback"
            )),
        }
    }
    if let (Some(from), Some(to)) = (schema_current, schema_target) {
        if to < from {
            older = true;
            refusals.push(format!(
                "{target} has schema {to}, older than the store's {from} (running build {}) \
                 — `cadence update` only moves forward. Approve a newer staging candidate, \
                 or use `cadence update --rollback` for an intended rollback",
                current_sha.as_deref().unwrap_or("none")
            ));
        }
    }
    let changes = match (&current_sha, up_to_date, older) {
        (Some(_), true, _) => Some(Vec::new()),
        (Some(from), false, false) => src.merged_titles(from, &target).unwrap_or(None),
        _ => None,
    };
    let migration = matches!((schema_current, schema_target), (Some(from), Some(to)) if to > from);
    let lease = rollout::status(state_dir)?;
    let lease = (lease["held"].as_bool() == Some(true) && lease["expired"].as_bool() != Some(true))
        .then_some(lease);
    let waiters = host.waiters()?;
    let mut blockers = refusals.clone();
    if let Some(lease) = &lease {
        let holder = lease["holder"].as_str().unwrap_or("?");
        if holder != host.identity() {
            blockers.push(format!(
                "update in progress by {holder} since {}",
                fmt_epoch(lease["claimed_at"].as_f64().unwrap_or(0.0))
            ));
        }
    }
    if !waiters.is_empty() {
        blockers.push(format!(
            "{} in flight (the drain waits up to {} before switching)",
            render_waiting(&waiters),
            fmt_duration(host, DEFAULT_DRAIN)
        ));
    }
    Ok(CheckReport {
        current: current_sha.clone(),
        current_version: current_sha.as_deref().and_then(|s| version_of(layout, s)),
        target: target.clone(),
        target_version: version_of(layout, &target),
        up_to_date,
        changes,
        schema_current,
        schema_target,
        migration,
        lease,
        waiters,
        blockers,
        refusals,
        older,
    })
}

/// CAD-1187: `update --check --to <sha>` also proves the pinned build is
/// installable: [`upgrade::run`] as a dry run verifies main, the green CI
/// `test` job on that sha, the sha256, the manifest and the attestation,
/// and installs nothing. Its refusal sentence is the reason.
/// CAD-1455: a published release source proves the pinned sha through
/// its own verified package instead — the same dry-run, nothing
/// installed.
pub fn verify_pinned(host: &dyn UpdateHost, sha: &str) -> Result<Value> {
    upgrade::run(
        host.source(),
        host.layout(),
        &upgrade::Request {
            target: upgrade::Target::Sha(sha.to_string()),
            dry_run: true,
            allow_unattested: false,
            backup_state_dir: None,
        },
    )
}

fn fmt_duration(_host: &dyn UpdateHost, d: Duration) -> String {
    let secs = d.as_secs();
    if secs.is_multiple_of(60) && secs >= 60 {
        format!("{}m", secs / 60)
    } else {
        format!("{secs}s")
    }
}

/// Claim the lease for `target`, or reuse the identity's own live lease
/// — a crashed predecessor's, since [`RunLock`] proves no other run of
/// this state dir is live. A lease another identity holds refuses with
/// the operator-facing sentence, never a raw lease error.
fn take_lease(host: &dyn UpdateHost, target: &str) -> Result<rollout::Caller> {
    let state_dir = host.state_dir();
    let caller = rollout::Caller {
        identity: host.identity().to_string(),
        source: "as",
    };
    let status = rollout::status(state_dir)?;
    if status["held"].as_bool() == Some(true) && status["expired"].as_bool() != Some(true) {
        let holder = status["holder"].as_str().unwrap_or("?");
        if holder != host.identity() {
            return Err(Error::rejected(format!(
                "update in progress by {holder} since {} — wait for it to finish, or \
                 `cadence rollout status` to see the lease",
                fmt_epoch(status["claimed_at"].as_f64().unwrap_or(0.0))
            )));
        }
        // Reuse renews the TTL: the run may outlive what remains of a
        // predecessor's lease, and a lease that lapses mid-run stops the
        // daemon adopting the marker and refuses the drain re-assert
        // (CAD-561 r3). The renewal also carries this run's reason and
        // target onto the reused row, so `rollout status` does not keep
        // reporting the predecessor's (CAD-561 r4).
        rollout::renew(
            state_dir,
            &caller,
            "cadence update",
            Some(target),
            LEASE_TTL,
            host.now(),
        )?;
        return Ok(caller);
    }
    rollout::claim(
        state_dir,
        &rollout::ClaimRequest {
            caller: &caller,
            reason: "cadence update",
            target: Some(target),
            ttl: LEASE_TTL,
            takeover: false,
            now: host.now(),
        },
    )?;
    Ok(caller)
}

/// Release the lease this run holds — reused or freshly claimed alike:
/// the re-entry lock proves this run is the only update for the state
/// dir, so a live same-identity lease is this run's own to end.
fn release_lease(host: &dyn UpdateHost, caller: &rollout::Caller) -> Result<()> {
    rollout::release(host.state_dir(), caller).map(|_| ())
}

/// Take the pre-update backup (outside the state dir by default) and
/// record it as the lease's receipt — no manual copy step.
fn take_backup(host: &dyn UpdateHost, opts: &Options) -> Result<Value> {
    let state_dir = host.state_dir();
    let dir = opts
        .backup_dir
        .clone()
        .unwrap_or_else(|| default_backup_dir(state_dir));
    let backup =
        crate::backup::backup(state_dir, &dir, BACKUP_KEEP, BACKUP_REASON).map_err(|e| {
            Error::rejected(format!(
                "update refused before installing: the pre-update backup into {} failed: {e}",
                dir.display()
            ))
        })?;
    let db = backup["db"].as_str().unwrap_or_default().to_string();
    if db.is_empty() {
        return Err(Error::rejected(
            "update refused before installing: the pre-update backup reported no db path",
        ));
    }
    // CAD-314's lesson: the copy must still be on disk and verify when
    // the install starts. Retention in the backup dir runs before this.
    crate::backup::verify(Path::new(backup["manifest"].as_str().unwrap_or_default()))?;
    let receipt = rollout::record_backup(state_dir, &lease_caller(host), Path::new(&db))?;
    Ok(json!({"backup": backup, "receipt": receipt}))
}

/// The lease caller for `record_backup` (the identity the lease is under).
fn lease_caller(host: &dyn UpdateHost) -> rollout::Caller {
    rollout::Caller {
        identity: host.identity().to_string(),
        source: "as",
    }
}

/// Wait for the fleet to quiesce, bounded. `Ok(waiters_left)` — the
/// turns still running when the bound was reached (empty: quiet).
pub fn drain_wait(
    host: &dyn UpdateHost,
    deadline_secs: u64,
    on_tick: &mut dyn FnMut(&[Waiter]),
) -> Result<Vec<Waiter>> {
    let started = host.now();
    let mut polls = 0u64;
    loop {
        let waiters = host.waiters()?;
        if waiters.is_empty() {
            return Ok(Vec::new());
        }
        on_tick(&waiters);
        if host.now() - started >= deadline_secs as f64 {
            return Ok(waiters);
        }
        host.sleep(Duration::from_secs(2));
        // Re-assert the gate every minute: a daemon that restarts during
        // a long drain must read a marker that is provably live (the
        // staleness bound is measured from `since`).
        polls += 1;
        if polls.is_multiple_of(30) {
            host.set_pending(host_pending(host).as_ref())?;
            host.set_drain(true)?;
        }
    }
}

/// The marker as the host last recorded it (`None`: no update in flight
/// in this process). The drain re-assertion uses it so the `since` it
/// re-writes is the update's own start, not "now".
fn host_pending(host: &dyn UpdateHost) -> Option<PendingUpdate> {
    host.pending()
}

fn finish_auto_rollback_health(
    host: &dyn UpdateHost,
    target: &str,
    previous: &str,
    target_failure: &Error,
    backup: &Value,
    timeout: Duration,
) -> Result<()> {
    let health = health_wait(host, previous, timeout, false, || host.board_build());
    let backup = &backup["backup"];
    let schemas = rollout::store_schema(host.state_dir())
        .ok()
        .flatten()
        .zip(backup["schema_version"].as_i64());
    let crossing = schemas.filter(|&(store, saved)| store > saved);
    let previous_schema =
        crossing.and_then(|_| host.source().schema_version(previous).ok().flatten());

    let mut message = match health {
        Err(failure) => format!(
            "health check failed on {target} ({target_failure}); the rollback to {previous} did \
             not come up either ({failure}) — the daemon and board need an operator"
        ),
        Ok(()) => {
            if schemas.is_none() {
                return Err(Error::rejected(format!(
                    "health check failed on {target} ({target_failure}); {previous} answered \
                     health, but rollback could not verify the live store schema and backup schema"
                )));
            }
            if crossing
                .is_none_or(|(store, _)| previous_schema.is_some_and(|schema| schema >= store))
            {
                return Ok(());
            }
            format!(
                "health check failed on {target} ({target_failure}); {previous} answered health, \
                 but rollback is not healthy: compatibility with the current store is not proved"
            )
        }
    };
    if let Some((store, saved)) = crossing {
        use crate::printed_command::shown;
        message.push_str(&format!(
            "; the store schema ({store}) exceeds the verified pre-update backup schema \
             ({saved}). Stop the daemon before restoring."
        ));
        let manifest = backup["manifest"]
            .as_str()
            .filter(|s| !s.is_empty())
            .map(Path::new);
        let restore = previous_schema
            .filter(|&schema| saved <= schema && schema < store)
            .and_then(|_| offline_restore_command(host, target, manifest?));
        if let Some(restore) = restore {
            message.push_str(&format!(
                " Restore offline with {restore}. The recovered store omits later writes; \
                 forced restore retains a separate pre-restore backup. Then start the previous binary."
            ));
        } else {
            message.push_str(
                " Do not replace the current store until you have verified the pre-update \
                 manifest, its compatibility with the previous build, and the absolute recovery paths."
            );
            if let Some(manifest) = manifest {
                message.push_str(&format!(" The pre-update manifest is {}.", shown(manifest)));
            }
        }
    }
    Err(Error::rejected(message))
}

fn offline_restore_command(host: &dyn UpdateHost, target: &str, manifest: &Path) -> Option<String> {
    use crate::printed_command::{command, Part};
    let binary = std::path::absolute(host.layout().binary(target)).ok()?;
    let state = std::path::absolute(host.state_dir()).ok()?;
    let manifest = std::path::absolute(manifest).ok()?;
    Some(command(&[
        Part::Path(&binary),
        Part::Fixed(" --state-dir "),
        Part::Path(&state),
        Part::Fixed(" restore --force "),
        Part::Path(&manifest),
    ]))
}

/// Poll `build` until it reports `want`, or the deadline passes.
/// `require_board` is the pre-switch snapshot ([`UpdateHost::board_running`]):
/// when a board was running, only a board that answers on the new build
/// is health — `None` ("no board") is not.
///
/// A probe that ERRORS (a daemon restarting mid-poll, a refused frame,
/// a read timeout) is one more transient "not healthy yet", never a
/// stop (CAD-598 r4/N1): the wait retries it until the deadline and
/// the last error only surfaces when time runs out — the #325 r4 fix
/// made the FIRST such error end the wait and roll a healthy update
/// back. An unreachable daemon still answers `Ok(None)` through
/// [`daemon_build_or_absent`]; only real failures land here.
pub fn health_wait(
    host: &dyn UpdateHost,
    want: &str,
    timeout: Duration,
    require_board: bool,
    mut board: impl FnMut() -> Result<Option<String>>,
) -> Result<()> {
    let deadline = host.now() + timeout.as_secs_f64();
    let mut last_err: Option<String> = None;
    loop {
        let daemon = match host.daemon_build() {
            Ok(build) => build,
            Err(e) => {
                last_err = Some(e.to_string());
                if host.now() >= deadline {
                    break;
                }
                host.sleep(Duration::from_secs(1));
                continue;
            }
        };
        let board_build = match board() {
            Ok(build) => build,
            Err(e) => {
                last_err = Some(e.to_string());
                if host.now() >= deadline {
                    break;
                }
                host.sleep(Duration::from_secs(1));
                continue;
            }
        };
        let daemon_ok = daemon.as_deref() == Some(want);
        let board_ok =
            board_build.as_deref() == Some(want) || (!require_board && board_build.is_none());
        if daemon_ok && board_ok {
            return Ok(());
        }
        if host.now() >= deadline {
            return Err(Error::rejected(format!(
                "health check failed after {}s: daemon answered {}, board answered {}; \
                 expected the new build {want}{}",
                timeout.as_secs(),
                daemon.as_deref().unwrap_or("nothing"),
                board_build.as_deref().unwrap_or("nothing"),
                last_err
                    .as_deref()
                    .map(|e| format!(" (last probe error: {e})"))
                    .unwrap_or_default()
            )));
        }
        host.sleep(Duration::from_secs(1));
    }
    Err(Error::rejected(format!(
        "health check failed after {}s: the last probe errored ({}) — \
         expected the new build {want}",
        timeout.as_secs(),
        last_err.as_deref().unwrap_or("unknown")
    )))
}

/// The switch: restart the daemon on the already-installed `sha`. The
/// install itself is [`upgrade::run`]'s (attested, hash-matched, side
/// by side — it also moves the link). A non-clean restart is a warning,
/// never a stop: the health check that always follows is what decides
/// (CAD-561 r3).
fn restart_on(host: &dyn UpdateHost, sha: &str) -> (Value, Option<String>) {
    let binary = host.layout().binary(sha);
    host.progress(&format!("switching: restarting the daemon on {sha}"));
    let complaint = restart_warning(host.restart(&binary));
    (
        json!({"binary": binary, "sha": sha, "warning": complaint}),
        complaint,
    )
}

/// The warning a restart's outcome deserves (`None`: clean).
fn restart_warning(outcome: Result<RestartOutcome>) -> Option<String> {
    match outcome {
        Ok(RestartOutcome::Clean) => None,
        Ok(RestartOutcome::Unclean(reason)) => Some(reason),
        Err(e) => Some(e.to_string()),
    }
}

/// CAD-1251: after a rollback restored the daemon, a board that was
/// running must be running on the restored build before the rollback
/// is declared done. The rollback's own restart may have lost its
/// board start to a loaded host, so start it here and wait (bounded by
/// [`HEALTH_TIMEOUT`]) for it to answer on `previous`.
fn restore_board(
    host: &dyn UpdateHost,
    binary: &Path,
    previous: &str,
    board_before: bool,
) -> Result<()> {
    if !board_before || host.board_build()?.as_deref() == Some(previous) {
        return Ok(());
    }
    host.progress(&format!("rollback: starting the board on {previous}"));
    let started = host.now();
    if let Err(e) = host.start_board(binary) {
        host.progress(&format!("warning: board start on {previous}: {e}"));
    }
    let deadline = started + HEALTH_TIMEOUT.as_secs_f64();
    loop {
        if host.board_build()?.as_deref() == Some(previous) {
            host.progress(&format!(
                "rollback: board answers on {previous} after {:.1}s",
                host.now() - started
            ));
            return Ok(());
        }
        if host.now() >= deadline {
            return Err(Error::rejected(format!(
                "rolled the daemon back to {previous}, but the board does not answer on it \
                 after {}s — start it with `cadence ui start` (see ui.log)",
                HEALTH_TIMEOUT.as_secs()
            )));
        }
        host.sleep(Duration::from_secs(1));
    }
}

/// Run the update. `--check`/`status` never reach here.
///
/// Takes the re-entry lock for the whole run and, when the host asked
/// for a progress log, opens it and records the run's start and end —
/// so the board's detached helper leaves a record that outlives the
/// board reading it.
pub fn run(host: &dyn UpdateHost, opts: &Options) -> Result<LockedReport> {
    let lock = RunLock::acquire(host.state_dir())?;
    let log = host.progress_log();
    if let Some(path) = &log {
        run_log_start(path, std::process::id(), host.identity(), host.now())?;
    }
    let outcome = run_locked(host, opts);
    if let Some(path) = &log {
        match &outcome {
            Ok(report) => run_log_finish(path, report, host.now()),
            Err(error) => run_log_fail(path, &error.to_string(), host.now()),
        }
    }
    outcome.map(|report| LockedReport {
        report,
        _lock: lock,
    })
}

/// [`run`]'s body, under the re-entry lock and with the log started.
fn run_locked(host: &dyn UpdateHost, opts: &Options) -> Result<RunReport> {
    let state_dir = host.state_dir();
    let mut lines: Vec<String> = Vec::new();
    let report = check(host)?;
    for line in report.lines() {
        host.progress(&line);
        lines.push(line);
    }
    // CAD-1235: refuse before the lease, the backup or the install.
    if !report.refusals.is_empty() {
        return Err(Error::rejected(report.refusals.join("; ")));
    }
    // The release is already linked when a previous run installed it;
    // if the daemon still answers with another build — or with nothing
    // (a restart that did not happen, a daemon that is down) — the run
    // finishes that update instead of stopping at "already up to date".
    let daemon = host.daemon_build()?;
    let finish_restart = report.up_to_date && daemon.as_deref() != Some(report.target.as_str());
    if report.up_to_date && !finish_restart {
        let version = report
            .target_version
            .clone()
            .unwrap_or_else(|| report.target.clone());
        let line = format!("already up to date ({version})");
        host.progress(&line);
        lines.push(line);
        return Ok(RunReport {
            check: report,
            lease: None,
            backup: None,
            install: None,
            drain: json!({"waited": false}),
            restart: Value::Null,
            health: Value::Null,
            rolled_back: false,
            pruned: Vec::new(),
            lines,
        });
    }
    if finish_restart {
        let line = match daemon.as_deref() {
            Some(build) => format!(
                "{} is installed, but the daemon still runs {build} — finishing the update",
                report.target
            ),
            None => format!(
                "{} is installed, but no daemon answers — finishing the update (starting it)",
                report.target
            ),
        };
        host.progress(&line);
        lines.push(line);
    }
    // A lease another identity holds refuses here (never a raw error).
    let lease = take_lease(host, &report.target)?;
    let outcome = run_inner(host, opts, &report, &mut lines, !report.up_to_date);
    // Auto-release: the lease never outlives the update that took it.
    let released = release_lease(host, &lease);
    let _ = host.set_drain(false);
    clear_pending(state_dir);
    let mut report = outcome?;
    report.lines = lines;
    if let Err(e) = released {
        report
            .lines
            .push(format!("warning: the lease was not released: {e}"));
    }
    Ok(report)
}

/// `install`: false when the release is already linked but activation
/// did not finish. A fresh backup receipt is still required for the
/// new lease before switching; only installation is skipped.
fn run_inner(
    host: &dyn UpdateHost,
    opts: &Options,
    report: &CheckReport,
    lines: &mut Vec<String>,
    install: bool,
) -> Result<RunReport> {
    let target = report.target.clone();
    let mut progress = |host: &dyn UpdateHost, text: String| {
        host.progress(&text);
        lines.push(text);
    };
    let pending = |phase: &str| PendingUpdate {
        phase: phase.to_string(),
        target: target.clone(),
        from: report.current.clone(),
        by: host.identity().to_string(),
        since: host.now(),
    };
    // 1. The marker and the drain gate go up before the backup, so a
    //    crash leaves the fleet quiet, not mid-install.
    host.set_pending(Some(&pending("draining")))?;
    host.set_drain(true)?;
    // 2. The backup (outside the state dir by default), recorded as the
    //    lease receipt, then the install: `upgrade::run` stages the
    //    attested build side by side and moves the link. The daemon
    //    keeps running the old build until the switch below.
    let backup = take_backup(host, opts)?;
    progress(
        host,
        format!(
            "backup: {} (recorded as the lease receipt)",
            backup["backup"]["db"].as_str().unwrap_or("?")
        ),
    );
    let mut install_report = Value::Null;
    if install {
        install_report = upgrade::run(
            host.source(),
            host.layout(),
            &upgrade::Request {
                target: upgrade::Target::Sha(target.clone()),
                dry_run: false,
                allow_unattested: false,
                // The update took its own backup outside the state dir
                // and recorded it as the lease receipt; upgrade's
                // in-state-dir copy would be a second, weaker one.
                backup_state_dir: None,
            },
        )?;
        progress(
            host,
            format!(
                "install: {target} installed ({}) — the daemon still runs the old build \
                 until the switch",
                install_report["trust"].as_str().unwrap_or("?")
            ),
        );
    }
    // 3. Bounded drain.
    let mut last = String::new();
    let waited = host.now();
    let left = if opts.now {
        host.waiters()?
    } else {
        drain_wait(host, opts.drain.as_secs(), &mut |waiters| {
            let text = render_waiting(waiters);
            if text != last {
                last = text.clone();
                host.progress(&format!("draining: {text}"));
            }
        })?
    };
    let waited_secs = (host.now() - waited).round() as u64;
    let drain = json!({
        "waiters": left.iter().map(|w| json!({
            "alias": w.alias, "message": w.message, "state": w.state, "age_secs": w.age_secs,
        })).collect::<Vec<_>>(),
        "waited_secs": waited_secs,
        "timed_out": !left.is_empty(),
        "now": opts.now,
    });
    if left.is_empty() {
        progress(host, format!("drained: quiet after {waited_secs}s"));
    } else if opts.now {
        progress(
            host,
            format!(
                "--now: switching with {}; interrupted turns resume after the restart",
                render_waiting(&left)
            ),
        );
    } else {
        progress(
            host,
            format!(
                "drain timeout after {waited_secs}s: {} still running; switching anyway, \
                 they resume after the restart",
                render_waiting(&left)
            ),
        );
    }
    host.set_pending(Some(&pending("switching")))?;
    // 4. Switch: the new binary restarts the daemon (and the board).
    //    Snapshot the board first: a board that was running and does not
    //    answer on the new build is not health (CAD-561 r2). A non-clean
    //    restart is a warning, not a stop (CAD-561 r3): the daemon and
    //    the board may be up on the new build with complaints (fenced
    //    turns), or the daemon may be down — the health check below is
    //    what decides, and it rolls back when the new build does not
    //    answer.
    let board_before = host.board_running();
    let (restart, complaint) = restart_on(host, &target);
    if let Some(complaint) = &complaint {
        progress(host, format!("warning: {complaint}"));
    }
    // 5. Health check, with auto-rollback to the previous release.
    let previous = if install {
        report.current.clone()
    } else {
        previous_release(host)?
    };
    let health = match health_wait(host, &target, HEALTH_TIMEOUT, board_before, || {
        host.board_build()
    }) {
        Ok(()) => json!({"ok": true, "build": target}),
        Err(e) => {
            progress(host, format!("health: {e}"));
            let Some(previous) = previous.clone() else {
                return Err(Error::rejected(format!(
                    "health check failed and there is no previous release to roll back to \
                     ({e}); fix the install by hand, then `cadence update --check`"
                )));
            };
            host.set_pending(Some(&pending("rolling_back")))?;
            progress(host, format!("rollback: repointing to {previous}"));
            upgrade::run(
                host.source(),
                host.layout(),
                &upgrade::Request {
                    target: upgrade::Target::Sha(previous.clone()),
                    dry_run: false,
                    allow_unattested: false,
                    backup_state_dir: None,
                },
            )?;
            let binary = host.layout().binary(&previous);
            if let Some(complaint) = restart_warning(host.restart(&binary)) {
                progress(host, format!("warning: {complaint}"));
            }
            // The rollback needs the DAEMON on the previous build; the
            // restart above already stops the board by pid, so a board
            // that was running is only expected when the restart's
            // `ui start` found it. A board that stays down is named for
            // the operator (with the command) instead of failing the
            // rollback the daemon survived.
            finish_auto_rollback_health(host, &target, &previous, &e, &backup, HEALTH_TIMEOUT)?;
            restore_board(host, &binary, &previous, board_before)?;
            progress(
                host,
                format!("rolled back: {previous} is answering health again"),
            );
            let pruned = prune_releases(host, opts.keep)?;
            return Ok(RunReport {
                check: report.clone(),
                lease: Some(json!({"holder": host.identity(), "released": true})),
                backup: Some(backup),
                install: Some(install_report),
                drain,
                restart,
                health: json!({"ok": false, "build": target, "rolled_back_to": previous,
                               "error": e.to_string()}),
                rolled_back: true,
                pruned,
                lines: Vec::new(),
            });
        }
    };
    let healthy = if board_before {
        "local daemon and board answer"
    } else {
        "local daemon answers"
    };
    progress(host, format!("health: {healthy} on {target}"));
    host.set_pending(Some(&pending("verifying")))?;
    let pruned = prune_releases(host, opts.keep)?;
    if !pruned.is_empty() {
        progress(host, format!("releases: pruned {}", pruned.join(", ")));
    }
    let version = version_of(host.layout(), &target).unwrap_or_else(|| target.clone());
    progress(host, format!("done: {version}"));
    Ok(RunReport {
        check: report.clone(),
        lease: Some(json!({"holder": host.identity(), "released": true})),
        backup: Some(backup),
        install: Some(install_report),
        drain,
        restart,
        health,
        rolled_back: false,
        pruned,
        lines: Vec::new(),
    })
}

/// Keep the linked release plus the newest `keep` previous ones; remove
/// the rest. Returns the shas removed. Never touches anything but
/// `<releases>/<40-hex>` directories.
pub fn prune_releases(host: &dyn UpdateHost, keep: usize) -> Result<Vec<String>> {
    let layout = host.layout();
    let linked = match upgrade::current(layout)? {
        Current::Link { sha, .. } => sha,
        _ => None,
    };
    let mut releases = release_dirs(layout)?;
    // Newest first: the linked one is never a prune candidate.
    releases.sort_by_key(|a| std::cmp::Reverse(a.1));
    let mut kept = 0usize;
    let mut removed = Vec::new();
    for (sha, _) in releases {
        if Some(&sha) == linked.as_ref() {
            continue;
        }
        if kept < keep {
            kept += 1;
            continue;
        }
        let dir = layout.release_dir(&sha);
        if std::fs::remove_dir_all(&dir).is_ok() {
            removed.push(sha);
        }
    }
    Ok(removed)
}

/// `<releases>/<40-hex>` directories with their mtimes, newest first.
fn release_dirs(layout: &Layout) -> Result<Vec<(String, std::time::SystemTime)>> {
    let entries = match std::fs::read_dir(&layout.releases) {
        Ok(entries) => entries,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(e) => return Err(e.into()),
    };
    let mut out = Vec::new();
    for entry in entries {
        let entry = entry?;
        let name = entry.file_name().to_string_lossy().into_owned();
        if !upgrade::is_full_sha(&name) || !entry.file_type()?.is_dir() {
            continue;
        }
        let mtime = entry
            .metadata()
            .and_then(|m| m.modified())
            .unwrap_or(std::time::UNIX_EPOCH);
        out.push((name, mtime));
    }
    Ok(out)
}

/// The previous release `--rollback` returns to: the newest release
/// directory that is not the linked one.
pub fn previous_release(host: &dyn UpdateHost) -> Result<Option<String>> {
    let linked = match upgrade::current(host.layout())? {
        Current::Link { sha, .. } => sha,
        _ => None,
    };
    let mut releases = release_dirs(host.layout())?;
    releases.sort_by_key(|a| std::cmp::Reverse(a.1));
    Ok(releases
        .into_iter()
        .map(|(sha, _)| sha)
        .find(|sha| Some(sha) != linked.as_ref()))
}

/// `cadence update --rollback`: return to the previous release, restart,
/// health check — and offer the backup restore when the schema changed.
pub fn rollback(host: &dyn UpdateHost) -> Result<LockedReport> {
    // One mutation per state dir: the lock serialises a rollback against
    // a running update, and the lease it takes is what lets the daemon
    // trust the marker this rollback writes (CAD-561 r2). The same lock
    // stays held until the caller drops the report, which is after
    // guidance sync.
    let lock = RunLock::acquire(host.state_dir())?;
    let layout = host.layout();
    let current = match upgrade::current(layout)? {
        Current::Link { sha, .. } => sha,
        Current::Absent => {
            return Err(Error::rejected(
                "no cadence link is installed — nothing to roll back",
            ))
        }
        Current::NotSymlink => {
            return Err(Error::rejected(format!(
                "{} exists and is not a symlink — refusing to replace it",
                layout.link.display()
            )))
        }
    };
    let Some(previous) = previous_release(host)? else {
        return Err(Error::rejected(format!(
            "no previous release under {} to roll back to",
            layout.releases.display()
        )));
    };
    let lease = take_lease(host, &previous)?;
    let outcome = rollback_body(host, current, &previous);
    let _ = release_lease(host, &lease);
    outcome.map(|report| LockedReport {
        report,
        _lock: lock,
    })
}

/// [`rollback`]'s body, under the lock and the lease.
fn rollback_body(
    host: &dyn UpdateHost,
    current: Option<String>,
    previous: &str,
) -> Result<RunReport> {
    let layout = host.layout();
    host.progress(&format!(
        "rolling back: {} → {previous}",
        current.as_deref().unwrap_or("nothing")
    ));
    host.set_pending(Some(&PendingUpdate {
        phase: "rolling_back".to_string(),
        target: previous.to_string(),
        from: current.clone(),
        by: host.identity().to_string(),
        since: host.now(),
    }))?;
    let install = upgrade::run(
        host.source(),
        layout,
        &upgrade::Request {
            target: upgrade::Target::Sha(previous.to_string()),
            dry_run: false,
            allow_unattested: false,
            backup_state_dir: None,
        },
    )?;
    // The same snapshot the update takes: a board that was running must
    // answer on the rolled-back build too.
    let board_before = host.board_running();
    let binary = layout.binary(previous);
    if let Some(complaint) = restart_warning(host.restart(&binary)) {
        host.progress(&format!("warning: {complaint}"));
    }
    let schema_current = rollout::store_schema(host.state_dir())?;
    let schema_target = host.source().schema_version(previous).unwrap_or(None);
    let restore = match (schema_current, schema_target) {
        (Some(store), Some(target)) if target < store => {
            use crate::printed_command::shown;
            let state = std::path::absolute(host.state_dir())
                .ok()
                .map_or_else(|| "the affected instance".into(), |p| shown(&p));
            let default = default_backup_dir(host.state_dir());
            let backups = std::path::absolute(&default).unwrap_or(default);
            Some(format!(
                "the store schema ({store}) is newer than {previous}'s ({target}) — stop the \
                 daemon. Choose this instance's verified pre-update manifest from the original \
                 update's backup directory (default {}). Check its schema is at most {target}. \
                 Use a binary supporting schema {store} with `restore --force` and explicit \
                 `--state-dir` for {state}. Forced restore retains a pre-restore backup.",
                shown(&backups)
            ))
        }
        _ => None,
    };
    // The daemon must answer on the previous build; a board that answers
    // must answer on it too. A board that was running and stays down is
    // named for the operator — the restart stops it by pid, so only a
    // restart that found it (ui.pid still live) starts it again.
    match health_wait(host, previous, HEALTH_TIMEOUT, false, || host.board_build()) {
        Ok(()) => {
            restore_board(host, &binary, previous, board_before)?;
            let board_up = host.board_build()?.is_some();
            host.progress(&format!(
                "health: daemon{} answer on {previous}",
                if board_up { " and board" } else { "" }
            ));
            if let Some(restore) = &restore {
                host.progress(restore);
            }
            clear_pending(host.state_dir());
            Ok(RunReport {
                check: check_after_rollback(host, previous),
                lease: None,
                backup: None,
                install: Some(install),
                drain: json!({"waited": false}),
                restart: json!({"binary": binary, "sha": previous}),
                health: json!({"ok": true, "build": previous, "restore": restore}),
                rolled_back: true,
                pruned: Vec::new(),
                lines: Vec::new(),
            })
        }
        Err(e) => Err(Error::rejected(format!(
            "the rollback to {previous} did not come up: {e}{}",
            restore
                .as_deref()
                .map(|r| format!("; {r}"))
                .unwrap_or_default()
        ))),
    }
}

fn check_after_rollback(host: &dyn UpdateHost, sha: &str) -> CheckReport {
    CheckReport {
        current: Some(sha.to_string()),
        current_version: version_of(host.layout(), sha),
        target: sha.to_string(),
        target_version: None,
        up_to_date: true,
        changes: Some(Vec::new()),
        schema_current: None,
        schema_target: None,
        migration: false,
        lease: None,
        waiters: Vec::new(),
        blockers: Vec::new(),
        refusals: Vec::new(),
        older: false,
    }
}

#[cfg(test)]
mod tests {
    //! CAD-1235: `update` and `--check` never move to an older build.
    //! A fake host and source, an isolated state dir, no network.
    use super::*;
    use crate::upgrade::{ArtifactState, Job, OnMain, Run};
    use std::cell::RefCell;

    include!("update/schema_recovery_acceptance.rs");

    const CUR: &str = "2b7df4c27a4257fc8762428faf5cea73fee1d044";
    const OLD: &str = "daa8c7b64b609479d595204734e1149d7ac62df2";
    const NEW: &str = "3c3c3c3c3c3c3c3c3c3c3c3c3c3c3c3c3c3c3c3c";

    struct Src {
        target: String,
        /// What `compare(target, current)` answers.
        compare: Result<Option<String>>,
        schema: Option<i64>,
    }

    impl crate::upgrade::ReleaseSource for Src {
        fn repo(&self) -> &str {
            "o/r"
        }
        fn check_auth(&self) -> Result<()> {
            Ok(())
        }
        fn latest_green_main(&self) -> Result<Option<Run>> {
            Ok(Some(Run {
                id: 1,
                attempt: 1,
                head_sha: self.target.clone(),
                head_branch: "main".into(),
                event: "push".into(),
                status: "completed".into(),
                conclusion: "success".into(),
            }))
        }
        fn on_main(&self, _: &str) -> Result<OnMain> {
            Ok(OnMain::Yes)
        }
        fn compare(&self, base: &str, head: &str) -> Result<Option<String>> {
            assert_eq!(base, self.target);
            assert_eq!(head, CUR);
            match &self.compare {
                Ok(v) => Ok(v.clone()),
                Err(e) => Err(Error::internal(e.to_string())),
            }
        }
        fn main_runs(&self, _: &str) -> Result<Vec<Run>> {
            Ok(Vec::new())
        }
        fn merge_group_runs(&self, _: &str) -> Result<Vec<Run>> {
            Ok(Vec::new())
        }
        fn jobs(&self, _: u64) -> Result<Vec<Job>> {
            Ok(Vec::new())
        }
        fn artifact(&self, _: u64, _: &str) -> Result<ArtifactState> {
            Ok(ArtifactState::Missing)
        }
        fn download(&self, _: u64, _: &str, _: &Path) -> Result<()> {
            Err(Error::internal("no network in tests"))
        }
        fn verify_attestation(&self, _: &Path, _: &str) -> Result<String> {
            Err(Error::internal("no network in tests"))
        }
        fn merged_titles(&self, _: &str, _: &str) -> Result<Option<Vec<String>>> {
            Ok(Some(Vec::new()))
        }
        fn schema_version(&self, _: &str) -> Result<Option<i64>> {
            Ok(self.schema)
        }
    }

    struct Host {
        _dir: tempfile::TempDir,
        state: PathBuf,
        layout: Layout,
        src: Src,
        pin: Option<String>,
        lines: RefCell<Vec<String>>,
    }

    impl Host {
        /// A store at `store_schema` whose link points at `CUR`.
        fn new(src: Src, store_schema: i64) -> Self {
            let dir = tempfile::Builder::new()
                .prefix("c1235-")
                .tempdir_in("/tmp")
                .unwrap();
            let releases = dir.path().join("releases");
            let bin = releases.join(CUR).join("cadence");
            std::fs::create_dir_all(bin.parent().unwrap()).unwrap();
            std::fs::write(&bin, "x").unwrap();
            let link = dir.path().join("bin-cadence");
            std::os::unix::fs::symlink(&bin, &link).unwrap();
            let state = dir.path().join("state");
            std::fs::create_dir(&state).unwrap();
            let conn = rusqlite::Connection::open(crate::rollout::db_file(&state)).unwrap();
            conn.execute_batch(&format!(
                "CREATE TABLE schema_version (version INTEGER); \
                 INSERT INTO schema_version VALUES ({store_schema});"
            ))
            .unwrap();
            drop(conn);
            Self {
                state,
                _dir: dir,
                layout: Layout { releases, link },
                src,
                pin: None,
                lines: RefCell::new(Vec::new()),
            }
        }
        fn installed(&self, sha: &str) -> bool {
            self.layout.release_dir(sha).exists()
        }
    }

    impl UpdateHost for Host {
        fn state_dir(&self) -> &Path {
            &self.state
        }
        fn layout(&self) -> &Layout {
            &self.layout
        }
        fn source(&self) -> &dyn crate::upgrade::ReleaseSource {
            &self.src
        }
        fn identity(&self) -> &str {
            "operator:test"
        }
        fn progress(&self, line: &str) {
            self.lines.borrow_mut().push(line.to_string());
        }
        fn waiters(&self) -> Result<Vec<Waiter>> {
            Ok(Vec::new())
        }
        fn set_pending(&self, _: Option<&PendingUpdate>) -> Result<()> {
            Ok(())
        }
        fn pending(&self) -> Option<PendingUpdate> {
            None
        }
        fn set_drain(&self, _: bool) -> Result<()> {
            Ok(())
        }
        fn restart(&self, _: &Path) -> Result<RestartOutcome> {
            Ok(RestartOutcome::Clean)
        }
        fn daemon_build(&self) -> Result<Option<String>> {
            Ok(Some(CUR.to_string()))
        }
        fn board_build(&self) -> Result<Option<String>> {
            Ok(None)
        }
        fn board_running(&self) -> bool {
            false
        }
        fn start_board(&self, _: &Path) -> Result<()> {
            panic!("a refused update or no-op must not start the board")
        }
        fn pin(&self) -> Option<&str> {
            self.pin.as_deref()
        }
        fn now(&self) -> f64 {
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map_or(1.0, |d| d.as_secs_f64())
        }
        fn sleep(&self, _: Duration) {}
    }

    fn src(target: &str, compare: &str, schema: i64) -> Src {
        Src {
            target: target.to_string(),
            compare: Ok(Some(compare.to_string())),
            schema: Some(schema),
        }
    }

    fn refused(host: &Host) -> Vec<String> {
        let report = check(host).unwrap();
        report
            .lines()
            .into_iter()
            .filter(|l| l.starts_with("blocked:"))
            .collect()
    }

    fn assert_named(blocked: &[String], target: &str, tgt_schema: &str) {
        let text = blocked.join("\n");
        for needle in [
            CUR,
            target,
            tgt_schema,
            "33",
            "--rollback",
            "staging candidate",
        ] {
            assert!(text.contains(needle), "{needle} missing from: {text}");
        }
    }

    #[test]
    fn an_ancestor_target_is_blocked_and_update_refuses_to_install_it() {
        // Seen live: approved candidate daa8c7b6 is behind running 2b7df4c2.
        let host = Host::new(src(OLD, "ahead", 32), 33);
        assert_named(&refused(&host), OLD, "32");
        let text = check(&host).unwrap().lines().join("\n");
        assert!(text.contains("older than current"), "{text}");
        assert!(!text.contains("none recorded"), "{text}");
        let err = run(&host, &Options::default()).unwrap_err().to_string();
        assert!(err.contains("--rollback") && err.contains(OLD), "{err}");
        assert!(!host.installed(OLD), "nothing may be installed");
        assert!(matches!(
            upgrade::current(&host.layout).unwrap(),
            Current::Link { sha: Some(ref s), .. } if s == CUR
        ));
    }

    #[test]
    fn an_older_schema_target_is_blocked_even_when_target_is_newer() {
        let host = Host::new(src(NEW, "behind", 32), 33);
        assert_named(&refused(&host), NEW, "32");
        let err = run(&host, &Options::default()).unwrap_err().to_string();
        assert!(err.contains("schema"), "{err}");
        assert!(!host.installed(NEW));
    }

    /// CAD-2007: a retained manifest proves which commit a binary came
    /// from, not its version. The running build's own version must never
    /// be attached to another commit: v0.3.12 printed `0.3.12+059448e7`
    /// for a commit whose binary reports 0.3.11.
    #[test]
    fn a_target_version_is_never_borrowed_from_the_running_build() {
        let borrowed = format!("{}+{NEW}", cadence_agent::HOST_VERSION);
        let retained = |manifest: Option<&str>| {
            let host = Host::new(src(NEW, "behind", 33), 33);
            let dir = host.layout.release_dir(NEW);
            std::fs::create_dir_all(&dir).unwrap();
            if let Some(body) = manifest {
                std::fs::write(dir.join(upgrade::MANIFEST), body).unwrap();
            }
            host
        };
        let matching = format!(r#"{{"source_sha":"{NEW}"}}"#);
        let other = format!(r#"{{"source_sha":"{OLD}"}}"#);
        for manifest in [
            Some(matching.as_str()),
            Some(other.as_str()),
            Some("not json"),
            None,
        ] {
            let report = check(&retained(manifest)).unwrap();
            assert_eq!(report.target_version, None, "manifest {manifest:?}");
            let text = report.lines().join("\n");
            assert!(!text.contains(&borrowed), "{text}");
            assert!(
                report
                    .lines()
                    .iter()
                    .any(|line| line == &format!("available: {NEW}")),
                "the target must print as its sha alone: {text}"
            );
        }
    }

    /// CAD-2007: the default source is the owned catalogue, which never asks
    /// GitHub, so a refusal must not name GitHub as the one that failed. A
    /// build outside the candidate's recorded history reaches this arm.
    #[test]
    fn an_unproven_ancestry_refusal_does_not_blame_github() {
        let mut source = src(NEW, "behind", 33);
        source.compare = Ok(None);
        let text = check(&Host::new(source, 33)).unwrap().lines().join("\n");
        assert!(text.contains("cannot prove target is newer"), "{text}");
        assert!(!text.contains("GitHub"), "{text}");
    }

    #[test]
    fn ancestry_that_cannot_be_determined_fails_closed() {
        for compare in [
            Ok(None),
            Err(Error::internal("gh down")),
            Ok(Some("diverged".into())),
            Ok(Some("identical".into())),
            Ok(Some("unknown".into())),
        ] {
            let host = Host::new(
                Src {
                    target: NEW.into(),
                    compare,
                    schema: Some(33),
                },
                33,
            );
            let blocked = refused(&host).join("\n");
            assert!(
                (blocked.contains("ancestry") || blocked.contains("not a descendant"))
                    && blocked.contains(NEW),
                "{blocked}"
            );
            assert!(run(&host, &Options::default()).is_err());
            assert!(!host.installed(NEW));
        }
    }

    #[test]
    fn pinned_targets_have_the_same_downgrade_refusals() {
        for (target, compare) in [(OLD, "ahead"), (NEW, "behind")] {
            let mut host = Host::new(src(target, compare, 32), 33);
            host.pin = Some(target.into());
            assert_named(&refused(&host), target, "32");
            assert!(run(&host, &Options::default()).is_err());
            assert!(!host.installed(target));
        }
    }

    #[test]
    fn already_linked_target_still_reports_its_schema_crossing() {
        let host = Host::new(src(CUR, "unknown", 52), 51);
        let report = check(&host).unwrap();
        assert!(report.up_to_date);
        assert_eq!(report.schema_current, Some(51));
        assert_eq!(report.schema_target, Some(52));
        assert!(report.migration);
    }

    #[test]
    fn current_target_is_a_noop_without_ancestry() {
        let host = Host::new(src(CUR, "unknown", 33), 33);
        let report = run(&host, &Options::default()).unwrap();
        assert!(report.check.up_to_date);
        assert!(report.check.refusals.is_empty());
        assert!(report.install.is_none());
        assert!(report.lease.is_none());
        assert!(report.backup.is_none());
    }

    #[test]
    fn the_update_lock_is_held_until_the_report_is_dropped() {
        let host = Host::new(src(CUR, "unknown", 33), 33);
        let report = run(&host, &Options::default()).unwrap();
        assert!(report.report.check.up_to_date);
        let held = RunLock::acquire(host.state_dir()).unwrap_err().to_string();
        assert!(
            held.contains("already running"),
            "guidance sync has to run before this lock drops: {held}"
        );
        drop(report);
        RunLock::acquire(host.state_dir()).unwrap();
    }

    #[test]
    fn no_known_current_build_does_not_require_ancestry() {
        let host = Host::new(src(NEW, "unknown", 33), 33);
        std::fs::remove_file(&host.layout.link).unwrap();
        let report = check(&host).unwrap();
        assert!(report.current.is_none());
        assert!(report.refusals.is_empty());
    }

    #[test]
    fn a_newer_descendant_is_not_blocked() {
        let host = Host::new(src(NEW, "behind", 34), 33);
        let report = check(&host).unwrap();
        assert!(
            !report.lines().iter().any(|l| l.starts_with("blocked:")),
            "{:?}",
            report.lines()
        );
    }
}
