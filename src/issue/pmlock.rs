//! CAD-852: the tracker write lock.
//!
//! The lock is a kernel advisory lock (`flock(2)`, `LOCK_EX`) on one
//! stable regular file, `.git/cadence-write.flock`. The kernel drops it
//! the moment the holding process dies — SIGKILL, a `timeout` wrapper's
//! SIGTERM, `process::exit`, a panic under `abort` — so no crash can
//! leave the tracker locked. The file is never unlinked (a delayed
//! cleanup has no path to steal), is opened `O_CLOEXEC | O_NOFOLLOW`
//! (a spawned git hook cannot inherit the lock and a symlink is
//! refused) and must be a regular file.
//!
//! Older cadence binaries (production ran one when this landed) still
//! use the path-existence protocol: `create_new(".write.lock")`, held
//! until the guard unlinks it. They cannot see the flock, so a new
//! writer also holds `.write.lock` for its whole write. That fences
//! both directions: an old writer meets the file and waits; a new
//! writer that meets a `.write.lock` it did not write fails closed.
//! The new writer's file carries [`MARKER`] plus an optional diagnostic
//! trailer naming the holder (`pid`, `host`, `version`, `started_at`,
//! `cmd`); an empty or foreign file — or MARKER with a malformed tail —
//! is a legacy lock of unknown owner and is never removed, aged out or
//! guessed at. A marker file left under a flock we now hold was written
//! by a new writer that is gone (the kernel proved it) — so it can be
//! reused, but only after the tracker's git state is shown to hold
//! nothing the crashed writer left: a write touching the leftovers is
//! refused, never replayed. A write that declares paths disjoint from
//! the leftovers ([`Pm::lock_for_paths`]) is admitted with a scope that
//! its commit must stay inside.
//!
//! "Nothing the crashed writer left" is measured against a snapshot.
//! Every writer records the untracked and modified paths that already
//! existed when it took the lock (`.git/cadence-write.dirty`). A
//! long-lived foreign file therefore stays foreign after a crash; only
//! an `index.lock`, a merge/rebase/cherry-pick marker, a staged entry
//! or a path that was not in the snapshot counts as interrupted.
//!
//! A `.write.lock` whose content is exactly [`MARKER`] — or MARKER plus
//! a strictly well-formed trailer — is taken for a dead new-protocol
//! writer's marker once the flock is ours; liveness comes from the
//! flock alone, the trailer is diagnostic only and never proof of
//! death.
//!
//! `flock` belongs to the open file description, which a `fork` copies,
//! and `close` of one descriptor does not release it while a forked
//! child still holds a copy (until it execs and `O_CLOEXEC` closes it).
//! So every holder here is an [`Unlock`]: dropping it calls
//! `flock(LOCK_UN)`, which releases the lock for every descriptor that
//! shares the description, a forked child's included. Without that, the
//! lock read as held for tens of milliseconds after its guard dropped
//! whenever another thread spawned a process in between (CAD-948,
//! `lock_tests::a_forked_child_does_not_keep_the_lock_after_the_guard_drops`).
//!
//! CAD-1190: a waiter does not poll. It parks a helper thread in a
//! blocking `flock(LOCK_EX)` (the kernel queues blocked lockers) and
//! takes the lock the helper wins, bounded by the same deadline; a
//! helper whose waiter gave up releases at once. The dirty snapshot
//! lists untracked directories as one `dir/` entry (`git status
//! --untracked-files=normal`) instead of one line per file; a crashed
//! writer's file inside a directory that was already untracked is found
//! by modification time when a crash needs classifying. A guard held
//! longer than a second reports `held_ms`, pid, command and declared
//! paths on stderr when it drops.
//!
//! A tracker whose `.git` is a gitfile
//! (`--separate-git-dir`, a worktree) keeps its coordination files in
//! the git dir `git rev-parse --git-dir` names.

use std::collections::BTreeMap;
use std::fs::{File, OpenOptions};
use std::io::Read;
use std::os::unix::fs::{MetadataExt, OpenOptionsExt};
use std::panic::Location;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::mpsc;
use std::sync::Mutex;
use std::time::{Duration, Instant};

use super::{Pm, MARKER_LOCK_FILE};
use crate::error::{Error, Result};

mod marker;
mod reporting;
mod snapshot;

#[cfg(test)]
pub(super) use self::marker::MARKER;
use self::marker::{
    cmd_name, describe_holder, marker_content, parse_marker, scan_holders, MarkerClass,
};
pub use self::marker::{HolderScan, MarkerMeta};
pub use self::reporting::LockState;
#[cfg(test)]
use self::reporting::{interrupted_entry, interrupted_text};
use snapshot::{
    classify, files_since, read_snapshot, snapshot_protects, snapshot_time, sweep_tmp,
    write_snapshot,
};

const FLOCK_FILE: &str = "cadence-write.flock";
/// The snapshot's file name carries its format. Builds before CAD-1190
/// wrote a per-file list to `cadence-write.dirty`; this format (an
/// untracked directory is one `dir/` entry) lives in `.v2` so neither
/// side ever classifies against the other's format (CAD-1208). Never
/// read, rewrite or delete the old name: an older binary still owns it.
pub(super) const DIRTY_FILE: &str = "cadence-write.dirty.v2";
pub(super) const TMP_PREFIX: &str = "cadence-write.tmp-";
const WAIT: Duration = Duration::from_secs(15);
/// A waiter parked in a blocking `flock` re-checks the lease and actor
/// fences this often.
const WAIT_SLICE: Duration = Duration::from_millis(250);
/// Most helper threads parked in a blocking `flock` at once, in this
/// process. A helper cannot be cancelled: one whose waiter gave up at
/// the deadline stays parked until the holder releases, then drops the
/// lock at once. Past this many, a waiter polls instead (the pre-CAD-1190
/// behaviour), so a long hold cannot pile up threads.
const MAX_PARKED: usize = 32;
static PARKED: AtomicUsize = AtomicUsize::new(0);
/// A hold longer than this is reported when the guard drops.
const HOLD_REPORT: Duration = Duration::from_secs(1);
/// A non-waiting acquire retries this often when it sees the kernel
/// lock taken, so a state probe's instant of ownership is not "busy".
const PROBE_RETRIES: u32 = 3;
const PROBE_RETRY_GAP: Duration = Duration::from_millis(2);

/// What a [`PmLock`] may commit. `Full` is the unscoped lock: the
/// whole tracker was clean when it was taken, or the caller asked for
/// no scope. `Paths` admits only writes disjoint from a crashed
/// writer's leftovers: `admitted` is what the caller declared,
/// `blocked` is the crash's raw leftover paths.
#[derive(Debug, Clone)]
enum Scope {
    Full,
    Paths {
        admitted: Vec<String>,
        blocked: Vec<String>,
    },
}

/// Held for the whole tracker mutation. Dropping removes the legacy
/// fence file first (only if it is still the file this writer made),
/// then releases the kernel lock with an explicit `LOCK_UN`.
#[derive(Debug)]
pub struct PmLock {
    legacy: PathBuf,
    /// `(dev, ino)` of the fence file this writer holds.
    ident: (u64, u64),
    /// False while a reused marker is still under suspicion: a refusal
    /// must leave it in place so the next attempt checks again.
    armed: bool,
    scope: Scope,
    /// When this writer took the lock, for the hold-time report.
    since: Instant,
    /// The caller of `Pm::lock` and friends (CAD-1234): named in the
    /// hold report and in a same-process busy refusal.
    site: &'static Location<'static>,
    /// Key of the process-wide holder record this guard set.
    site_key: PathBuf,
    /// A recovery guard (CAD-1601): it was taken over an interrupted
    /// tracker to settle the crash. It is never a general writer's
    /// lock, so the ordinary commit path refuses it — a recovery
    /// commits only through its own exact-index path.
    recovery: bool,
    _flock: Unlock,
}

/// What a crashed writer left behind, in the detail the operator
/// recovery flow needs (CAD-1601).
///
/// `paths` are the paths the crash is blamed for — the only ones a
/// recovery may select. `foreign` are protected: they pre-date the
/// crash or cannot be attributed to it, and selecting one is refused
/// however explicit the operator's confirmation is.
#[derive(Debug, Clone, Default)]
pub struct InterruptionReport {
    pub paths: Vec<String>,
    pub foreign: Vec<String>,
    /// The protected paths themselves, without the `kind` prefix that
    /// `foreign` carries for display. A recovery compares a selected
    /// path against these, so they must be bare paths.
    pub foreign_paths: Vec<String>,
    pub named: Vec<String>,
    /// Git-global hazards (`index.lock`, a merge/rebase/cherry-pick
    /// state). A path-local recovery cannot settle them.
    pub hazards: Vec<String>,
    /// The scan stopped at its cap: the names are a SAMPLE, not the
    /// complete leftover set. A recovery must not authorize a decision
    /// from a sample (CAD-1601).
    pub sampled: bool,
    /// The acquisition snapshot was present and trustworthy. Without
    /// it no path can be attributed to the crash (CAD-1601).
    pub snapshot_known: bool,
}

/// CAD-1234: the acquiring call site of every lock this process holds,
/// by coordination-file path. Set on acquire, cleared on drop, so a
/// `resource_busy` raised by another thread of this process can name the
/// holder. Diagnostic only: no decision reads it.
static HOLDER_SITES: Mutex<BTreeMap<PathBuf, &'static Location<'static>>> =
    Mutex::new(BTreeMap::new());

fn set_holder_site(key: &Path, site: &'static Location<'static>) {
    if let Ok(mut m) = HOLDER_SITES.lock() {
        m.insert(key.to_path_buf(), site);
    }
}

fn holder_site(key: &Path) -> Option<&'static Location<'static>> {
    HOLDER_SITES.lock().ok()?.get(key).copied()
}

fn clear_holder_site(key: &Path) {
    if let Ok(mut m) = HOLDER_SITES.lock() {
        m.remove(key);
    }
}

/// Repo-relative path overlap, component-wise in both directions: a
/// file under an admitted dir is admitted, and a dir over a blocked
/// file is blocked. The empty scope is the tracker root: it overlaps
/// everything, so a whole-tracker write is never "disjoint".
fn paths_overlap(a: &str, b: &str) -> bool {
    a.is_empty()
        || b.is_empty()
        || a == b
        || a.starts_with(&format!("{b}/"))
        || b.starts_with(&format!("{a}/"))
}

/// True when `path` is `scope` itself or lives under it. The empty
/// scope is the tracker root and contains every path.
fn path_within(path: &str, scope: &str) -> bool {
    scope.is_empty() || path == scope || path.starts_with(&format!("{scope}/"))
}

/// True when a repo-relative path carries git pathspec syntax that
/// would expand beyond the literal string scope checks compare:
/// wildcards, character classes, backslashes, and `:(magic)` or a
/// leading `:` form. Callers never generate these (attachment and
/// comment names are charset-restricted, issue files are fixed
/// names), so refusal is fail-closed with no legitimate breakage.
pub(super) fn has_pathspec_magic(s: &str) -> bool {
    s.contains(['*', '?', '[', ']', '\\']) || s.contains(":(") || s.starts_with(':')
}

impl PmLock {
    /// Refuse a guard acquired for a different tracker before touching files.
    pub(super) fn check_tracker(&self, pm: &Pm) -> Result<()> {
        let held = self
            .legacy
            .parent()
            .and_then(|path| path.canonicalize().ok());
        let requested = pm.dir.canonicalize().ok();
        if held.is_none() || held != requested {
            return Err(Error::rejected(
                "tracker lock belongs to a different tracker",
            ));
        }
        Ok(())
    }

    /// Refuse a commit that leaves this lock's scope: outside the
    /// declared paths, or overlapping the crashed writer's leftovers.
    /// `Full` locks admit everything (the unscoped behavior). Called
    /// by [`Pm::commit_scoped`](super::Pm::commit_scoped); the plain
    /// commit path never takes a scoped lock.
    pub(super) fn check_commit(&self, rel: &[String]) -> Result<()> {
        if self.recovery {
            // A recovery lock is not a writer's lock. The recovery
            // commits only its confirmed set, through its own
            // exact-index path; the ordinary commit path must never
            // carry it.
            return Err(Error::rejected(
                "a recovery lock may not be used for an ordinary tracker commit — the \
                 recovery commits only its confirmed set, through its own path",
            ));
        }
        let Scope::Paths { admitted, blocked } = &self.scope else {
            return Ok(());
        };
        for p in rel {
            if blocked.iter().any(|b| paths_overlap(p, b)) {
                return Err(Error::rejected(format!(
                    "the tracker has an interrupted write: refusing to commit {p}, \
                     which overlaps a crashed writer's leftovers ({}). Nothing was \
                     committed; resolve those paths first, or commit only paths \
                     disjoint from them",
                    blocked.join(", ")
                )));
            }
            if !admitted.iter().any(|a| path_within(p, a)) {
                return Err(Error::rejected(format!(
                    "commit {p} is outside this lock's admitted paths ({}); \
                     declare every path a scoped write touches",
                    admitted.join(", ")
                )));
            }
        }
        Ok(())
    }
}

/// A held `flock` that is released explicitly on drop. `close` alone
/// would leave the lock held by any forked copy of the descriptor.
#[derive(Debug)]
pub(crate) struct Unlock(pub(crate) File);

impl Drop for Unlock {
    fn drop(&mut self) {
        let _ = crate::fd_fs::flock_unlock(&self.0);
    }
}

/// One line naming a hold longer than [`HOLD_REPORT`]: how long
/// (`held_ms`), by which process and binary (the same `pid` and `cmd`
/// the CAD-1167 marker trailer carries) and, for a scoped write, the
/// declared paths. `None` for a short hold.
fn hold_line(held: Duration, scope: &Scope, site: &Location<'_>) -> Option<String> {
    if held <= HOLD_REPORT {
        return None;
    }
    let mut line = format!(
        "cadence: pm write lock held_ms={} pid={}",
        held.as_millis(),
        std::process::id()
    );
    if let Some(c) = cmd_name() {
        line.push_str(&format!(" cmd={c}"));
    }
    if let Scope::Paths { admitted, .. } = scope {
        line.push_str(&format!(" paths={}", admitted.join(",")));
    }
    line.push_str(&format!(" at={}:{}", site.file(), site.line()));
    Some(line)
}

#[cfg(test)]
thread_local! {
    pub(crate) static HOLD_LINES: std::cell::RefCell<Vec<String>> = const { std::cell::RefCell::new(Vec::new()) };
    pub(crate) static WAITING: std::cell::RefCell<Option<std::sync::mpsc::Sender<()>>> = const { std::cell::RefCell::new(None) };
}

impl PmLock {
    /// Report a long hold on stderr: the daemon's log, a CLI's terminal.
    /// (No `tracing` subscriber is installed in this crate, so an event
    /// would go nowhere.) Never panics: a closed stderr is ignored.
    fn report_hold(&self) {
        let Some(line) = hold_line(self.since.elapsed(), &self.scope, self.site) else {
            return;
        };
        #[cfg(test)]
        HOLD_LINES.with(|l| l.borrow_mut().push(line.clone()));
        use std::io::Write;
        let _ = writeln!(std::io::stderr(), "{line}");
    }
}

impl Drop for PmLock {
    fn drop(&mut self) {
        self.report_hold();
        clear_holder_site(&self.site_key);
        // The kernel lock is released after this body, when `_flock`
        // drops, on the unarmed path as well.
        if !self.armed {
            return;
        }
        // Unlink only the inode we published: a successor's file at the
        // same path (someone removed ours and another writer created
        // theirs) must survive a delayed guard.
        if let Ok(m) = std::fs::symlink_metadata(&self.legacy) {
            if m.is_file() && (m.dev(), m.ino()) == self.ident {
                let _ = std::fs::remove_file(&self.legacy);
            }
        }
    }
}

/// A helper thread parked in a blocking `flock` on the tracker's
/// coordination file. The kernel queues blocked lockers, so waiters
/// are served in turn and the winner takes the lock without a poll
/// gap; the lock it wins is handed to the waiter, not released. The
/// wait stays bounded: the waiter times out on the channel, and a
/// helper that wins after that releases at once.
struct Waiter {
    rx: mpsc::Receiver<Unlock>,
    won: Option<Unlock>,
    /// The helper ended without a lock (a `flock` error) or its lock
    /// was taken: this waiter cannot deliver another.
    spent: bool,
}

impl Waiter {
    fn wait(&mut self, slice: Duration) {
        match self.rx.recv_timeout(slice) {
            Ok(held) => self.won = Some(held),
            Err(mpsc::RecvTimeoutError::Timeout) => {}
            Err(mpsc::RecvTimeoutError::Disconnected) => self.spent = true,
        }
    }

    fn take(&mut self) -> Option<Unlock> {
        let held = self.won.take();
        if held.is_some() {
            self.spent = true;
        }
        held
    }

    fn spent(&self) -> bool {
        self.spent
    }
}

enum Attempt {
    Got(PmLock),
    Held,
    Legacy,
}

/// Why the coordination directory could not be resolved.
enum GitDirError {
    NotRepo,
    Io(std::io::Error),
}

pub(super) fn io_unknown(path: &Path, what: &str, e: impl std::fmt::Display) -> Error {
    Error::internal(format!(
        "tracker lock state unknown (I/O): {what} ({}): {e}; refusing to write",
        path.display()
    ))
}

/// The tracker's git state as the lock cares about it.
pub(super) struct Tree {
    pub(super) git_state: Vec<String>,
    pub(super) staged: Vec<String>,
    /// Untracked or modified (unstaged) paths, as `(kind, path)`.
    pub(super) loose: Vec<(&'static str, String)>,
}

/// What an interrupted write left, split from what was already there.
/// `paths` are the raw repo-relative paths behind `named`, for overlap
/// checks; `global` is true when git-level markers (`index.lock`,
/// merge/rebase heads) are present — those refuse every write,
/// disjoint or not.
pub(super) struct Interruption {
    pub(super) named: Vec<String>,
    pub(super) foreign: Vec<String>,
    /// The protected paths themselves, without the `kind` prefix that
    /// `foreign` carries for display (CAD-1601: a recovery compares a
    /// selected path against these).
    pub(super) foreign_paths: Vec<String>,
    pub(super) paths: Vec<String>,
    pub(super) global: bool,
    /// The Git-global hazards that make the interruption unresolvable by
    /// a path-local recovery: `index.lock`, a merge/rebase/cherry-pick
    /// state. Kept apart from `named` so a caller can name them
    /// exactly (CAD-1601).
    pub(super) hazards: Vec<String>,
    /// The file scan stopped at its cap: the names are a SAMPLE.
    pub(super) sampled: bool,
    /// The acquisition snapshot was present and trustworthy. Without
    /// it, no path can be attributed to the crash (CAD-1601).
    pub(super) snapshot_known: bool,
}

fn open_coordination(path: &Path, create: bool) -> std::io::Result<Option<File>> {
    let mut opts = OpenOptions::new();
    opts.read(true)
        .write(true)
        .create(create)
        .truncate(false)
        .mode(0o600)
        .custom_flags(libc::O_NOFOLLOW | libc::O_CLOEXEC | libc::O_NONBLOCK);
    let file = match opts.open(path) {
        Ok(f) => f,
        Err(e) if !create && e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(e),
    };
    if !file.metadata()?.is_file() {
        return Err(std::io::Error::other(
            "the coordination file is not a regular file",
        ));
    }
    Ok(Some(file))
}

fn try_flock_exclusive(file: &File) -> std::io::Result<bool> {
    match crate::fd_fs::flock_exclusive_nonblocking(file) {
        Ok(()) => Ok(true),
        Err(e) if e.raw_os_error() == Some(libc::EWOULDBLOCK) => Ok(false),
        Err(e) => Err(e),
    }
}

/// Create `path` exclusively without following a link at it.
pub(super) fn create_exclusive(path: &Path, content: &str) -> std::io::Result<File> {
    use std::io::Write;
    let mut f = OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .custom_flags(libc::O_NOFOLLOW | libc::O_CLOEXEC)
        .open(path)?;
    f.write_all(content.as_bytes())?;
    Ok(f)
}

impl Pm {
    /// The directory holding the coordination files: `.git`, or the git
    /// dir a gitfile `.git` names.
    fn lock_git_dir(&self) -> std::result::Result<PathBuf, GitDirError> {
        let dot = self.dir.join(".git");
        match std::fs::symlink_metadata(&dot) {
            Ok(m) if m.is_dir() => Ok(dot),
            Ok(m) if m.is_file() => super::hooks::git_dir(&self.dir).ok_or(GitDirError::NotRepo),
            Ok(_) => Err(GitDirError::Io(std::io::Error::other(
                ".git is neither a directory nor a gitfile",
            ))),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Err(GitDirError::NotRepo),
            Err(e) => Err(GitDirError::Io(e)),
        }
    }

    fn git_dir_error(&self, e: GitDirError) -> Error {
        match e {
            GitDirError::NotRepo => Error::rejected(format!(
                "{} is not a git repository — `cadence issue init` creates one",
                self.dir.display()
            )),
            GitDirError::Io(e) => io_unknown(&self.dir.join(".git"), "the git directory", e),
        }
    }

    /// Classify `.write.lock` without touching it. `Some((class, ident))`
    /// when it opens as a regular file: `class` says whether its
    /// content is ours (exact [`MARKER`], or MARKER plus a strictly
    /// well-formed trailer — see [`parse_marker`]); `ident` is
    /// `(dev, ino)` from the descriptor read. Opened
    /// `O_NOFOLLOW | O_NONBLOCK` so a link or FIFO swapped in can
    /// neither be followed nor block a writer. The read cap covers
    /// MARKER plus a full trailer; longer content is foreign.
    fn legacy_file(&self) -> std::io::Result<Option<(MarkerClass, (u64, u64))>> {
        let path = self.dir.join(MARKER_LOCK_FILE);
        let file = match OpenOptions::new()
            .read(true)
            .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK | libc::O_CLOEXEC)
            .open(&path)
        {
            Ok(f) => f,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
            // A symlink (ELOOP) is not our marker; owner unknown.
            Err(e) if e.raw_os_error() == Some(libc::ELOOP) => {
                return Ok(Some((MarkerClass::Foreign, (0, 0))))
            }
            Err(e) => return Err(e),
        };
        let m = file.metadata()?;
        let ident = (m.dev(), m.ino());
        if !m.is_file() {
            return Ok(Some((MarkerClass::Foreign, ident)));
        }
        let mut buf = Vec::new();
        file.take(4096).read_to_end(&mut buf)?;
        Ok(Some((parse_marker(&buf), ident)))
    }

    /// Holder attribution for a live writer: fstat the open flock
    /// descriptor (no path race) for the /proc scan, plus the fence
    /// file's trailer where it is ours.
    fn live_holder(&self, flock_fd: &File) -> String {
        use std::os::unix::fs::MetadataExt;
        let scan = match flock_fd.metadata() {
            Ok(m) => scan_holders(m.dev(), m.ino()),
            Err(_) => HolderScan::Unavailable,
        };
        let meta = self
            .legacy_file()
            .ok()
            .flatten()
            .and_then(|(c, _)| match c {
                MarkerClass::Ours(m) => m,
                MarkerClass::Foreign => None,
            });
        describe_holder(&scan, meta.as_ref())
    }

    /// Holder attribution for a legacy fence file: the /proc scan over
    /// the path's live inode. The content is never parsed — it is not
    /// ours by definition — and nothing here authorizes removal.
    fn legacy_holder(&self) -> String {
        use std::os::unix::fs::MetadataExt;
        let path = self.dir.join(MARKER_LOCK_FILE);
        let scan = match std::fs::metadata(&path) {
            Ok(m) => scan_holders(m.dev(), m.ino()),
            Err(_) => HolderScan::Unavailable,
        };
        describe_holder(&scan, None)
    }

    /// Holder attribution for a refusal: the flock file's live holders
    /// plus the fence trailer where it is ours (live-writer case), or
    /// the legacy file's holders (legacy case). Best effort throughout:
    /// an unresolvable git dir degrades to a static note, never an
    /// error on top of the refusal.
    fn refusal_holder(&self, legacy: bool) -> String {
        use std::os::unix::fs::MetadataExt;
        let git_dir = match self.lock_git_dir() {
            Ok(d) => d,
            Err(_) => return "holder scan skipped: git dir unresolvable".to_string(),
        };
        if legacy {
            return self.legacy_holder();
        }
        let flock_path = git_dir.join(FLOCK_FILE);
        let scan = match std::fs::metadata(&flock_path) {
            Ok(m) => scan_holders(m.dev(), m.ino()),
            Err(_) => HolderScan::Unavailable,
        };
        let meta = self
            .legacy_file()
            .ok()
            .flatten()
            .and_then(|(c, _)| match c {
                MarkerClass::Ours(m) => m,
                MarkerClass::Foreign => None,
            });
        describe_holder(&scan, meta.as_ref())
    }

    /// `git status` as the lock sees it (`--no-optional-locks`: the
    /// check must not take an index lock of its own). Untracked
    /// directories are reported as one `dir/` entry, not one line per
    /// file (CAD-1190): [`Self::interruption`] looks inside the ones
    /// that pre-date the crash, on the rare path that needs it.
    fn tree_state(&self, git_dir: &Path) -> Result<Tree> {
        let mut git_state = Vec::new();
        for name in [
            "index.lock",
            "MERGE_HEAD",
            "CHERRY_PICK_HEAD",
            "REVERT_HEAD",
            "rebase-merge",
            "rebase-apply",
        ] {
            if git_dir.join(name).exists() {
                git_state.push(name.to_string());
            }
        }
        let out = crate::reaper::output(
            std::process::Command::new("git")
                .arg("--no-optional-locks")
                .arg("-C")
                .arg(&self.dir)
                .args(["status", "--porcelain", "-z", "--untracked-files=normal"]),
        )
        .map_err(|e| io_unknown(&self.dir, "git status", e))?;
        if !out.status.success() {
            return Err(io_unknown(
                &self.dir,
                "git status",
                String::from_utf8_lossy(&out.stderr).trim(),
            ));
        }
        let text = String::from_utf8_lossy(&out.stdout);
        let (mut staged, mut loose) = (Vec::new(), Vec::new());
        let mut fields = text.split('\0');
        while let Some(rec) = fields.next() {
            if rec.len() < 4 {
                continue;
            }
            let (code, path) = (&rec[..2], &rec[3..]);
            // Renames and copies carry the source path in the next NUL
            // field (`R  <to>\0<from>\0` under -z): both ends are
            // affected paths. Dropping the source was safe for global
            // refusal, but selective admission must block it too — a
            // scoped write could otherwise recreate the source while
            // the crashed rename's destination stays staged.
            let renamed_from = if code.starts_with('R') || code.starts_with('C') {
                fields.next()
            } else {
                None
            };
            if path == MARKER_LOCK_FILE || path.starts_with(".index/") {
                continue;
            }
            match code {
                "??" => loose.push(("untracked", path.to_string())),
                c if !c.starts_with(' ') => {
                    staged.push(path.to_string());
                    if let Some(from) = renamed_from {
                        staged.push(from.to_string());
                    }
                }
                _ => loose.push(("modified", path.to_string())),
            }
        }
        Ok(Tree {
            git_state,
            staged,
            loose,
        })
    }

    /// The one classifier for "did a crashed writer leave work?" — used
    /// by the write path and by `lock_state`/doctor alike. Call it only
    /// with the kernel lock held.
    fn interruption(&self, git_dir: &Path, tree: &Tree) -> Result<Option<Interruption>> {
        let Some(snapshot) = read_snapshot(git_dir)? else {
            // An older build's crash: no snapshot means no provenance,
            // so classify protects every path it cannot prove.
            return Ok(classify(tree, None, &[], &[], &[], false));
        };
        // An untracked directory is one `dir/` line. A NEW one is the
        // crash's: every file in it is its work, so they are named and
        // may be recovered. One already in the snapshot cannot be told
        // apart from a crashed writer's write inside it by anything
        // better than a coarse mtime: its files block and are named,
        // but they are protected, and the operator settles them by
        // hand. `whole` keeps the bound past the scan cap.
        let mut inside = Vec::new();
        let mut ambiguous = Vec::new();
        let mut whole = Vec::new();
        let mut sampled = false;
        let taken = snapshot_time(git_dir).unwrap_or(std::time::UNIX_EPOCH);
        for (kind, p) in &tree.loose {
            if *kind != "untracked" || !p.ends_with('/') {
                continue;
            }
            if !snapshot_protects(&snapshot, p) {
                if files_since(&self.dir, p, std::time::UNIX_EPOCH, &mut inside) {
                    sampled = true;
                }
            } else {
                if files_since(&self.dir, p, taken, &mut ambiguous) {
                    sampled = true;
                }
                ambiguous.retain(|f| !snapshot.contains(f));
            }
            whole.push(p.clone());
        }
        Ok(classify(
            tree,
            Some(&snapshot),
            &inside,
            &ambiguous,
            &whole,
            sampled,
        ))
    }

    /// One acquisition attempt. `declared` (repo-relative or absolute
    /// paths, same convention as [`Pm::commit`](super::Pm::commit)) is
    /// `Some` for a scoped write ([`Pm::lock_for_paths`](super::Pm::lock_for_paths)):
    /// when a reused marker reveals an interrupted write, a scoped
    /// write disjoint from the leftovers is admitted with a scope its
    /// commit must stay inside; an overlapping write — and every
    /// unscoped one — is refused. `None` is today's global behavior.
    ///
    /// `queued` is a kernel lock a parked waiter already won (see
    /// [`Waiter`]): it is used as the lock taken, in place of a fresh
    /// non-blocking `flock`.
    #[track_caller]
    fn attempt(
        &self,
        declared: Option<&[PathBuf]>,
        queued: Option<Unlock>,
        recovery: bool,
    ) -> Result<Attempt> {
        let git_dir = self.lock_git_dir().map_err(|e| self.git_dir_error(e))?;
        let flock_path = git_dir.join(FLOCK_FILE);
        // From here every exit releases the lock explicitly.
        let file = match queued {
            Some(held) => held,
            None => {
                let file = open_coordination(&flock_path, true)
                    .map_err(|e| io_unknown(&flock_path, "the coordination file", e))?
                    .expect("created");
                match try_flock_exclusive(&file) {
                    Ok(true) => {}
                    Ok(false) => return Ok(Attempt::Held),
                    Err(e) => return Err(io_unknown(&flock_path, "flock", e)),
                }
                Unlock(file)
            }
        };
        // The kernel lock is ours, so any leaked temp marker is stale.
        sweep_tmp(&git_dir);
        let legacy = self.dir.join(MARKER_LOCK_FILE);
        // Publish the marker atomically: a crash can never leave an
        // empty `.write.lock` that would read as a legacy lock. The
        // content carries a diagnostic trailer (holder pid, host,
        // version, start time, binary); liveness still comes from the
        // flock alone.
        let (ident, reused, stale_meta) = if recovery {
            // A recovery never publishes a marker: the crash's own
            // marker is the evidence being acted on, and replacing it
            // would lose the exact marker the operator inspected.
            match self.legacy_file() {
                Ok(Some((MarkerClass::Ours(meta), id))) => (id, true, meta),
                Ok(Some((MarkerClass::Foreign, _))) => return Err(self.busy_error(true)),
                Ok(None) => {
                    return Err(Error::rejected(
                        "there is no interrupted write to recover — the tracker has no \
                         crash marker. Recovery needs the marker a crashed writer left; \
                         if the leftovers are real, inspect them with `git status` and \
                         decide by hand. A retry will not help.",
                    ))
                }
                Err(e) => return Err(io_unknown(&legacy, ".write.lock", e)),
            }
        } else {
            let tmp = git_dir.join(format!("{TMP_PREFIX}{}", std::process::id()));
            let tmp_file = create_exclusive(&tmp, &marker_content())
                .map_err(|e| io_unknown(&tmp, "the lock marker", e))?;
            let tmp_ident = tmp_file
                .metadata()
                .map(|m| (m.dev(), m.ino()))
                .map_err(|e| io_unknown(&tmp, "the lock marker", e))?;
            let linked = std::fs::hard_link(&tmp, &legacy);
            let _ = std::fs::remove_file(&tmp);
            match linked {
                Ok(()) => (tmp_ident, false, None),
                Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {
                    match self.legacy_file() {
                        // Our own marker under a flock we now hold: the writer
                        // that left it is gone. Reuse it once the git state
                        // is shown free of its leftovers. Its trailer, where
                        // present, names the dead writer in a refusal.
                        Ok(Some((MarkerClass::Ours(meta), id))) => (id, true, meta),
                        Ok(_) => return Ok(Attempt::Legacy),
                        Err(e) => return Err(io_unknown(&legacy, ".write.lock", e)),
                    }
                }
                Err(e) => return Err(io_unknown(&legacy, ".write.lock", e)),
            }
        };
        // Declared paths as repo-relative strings, up front: a path
        // outside the tracker is a caller bug, refused like commit's.
        let declared_rel: Option<Vec<String>> =
            declared.map(|ps| self.rel_paths(ps)).transpose()?;
        // Dropping an unarmed lock leaves the stale marker in place, so
        // a refused attempt is re-checked by the next one.
        let site = Location::caller();
        set_holder_site(&flock_path, site);
        let mut lock = PmLock {
            legacy,
            ident,
            armed: !reused,
            scope: Scope::Full,
            since: Instant::now(),
            site,
            site_key: flock_path,
            recovery,
            _flock: file,
        };
        let tree = self.tree_state(&git_dir)?;
        if recovery {
            // The recovery is the one operation that may run over an
            // interrupted tracker. It is deliberately narrow: the
            // crash's leftovers must exist, they must be path-local,
            // and the crash's marker and snapshot are left exactly as
            // the dead writer left them — the marker is the evidence
            // and the tripwire, and the snapshot is the attribution
            // baseline. A global Git hazard is not a path-local
            // interruption and cannot be settled here.
            let Some(i) = self.interruption(&git_dir, &tree)? else {
                return Err(Error::rejected(
                    "there is no interrupted write to recover — the crashed writer's \
                     leftovers are gone. Recovery needs the marker and the staged \
                     work they named; if the tracker really still holds work, inspect \
                     it with `git status` and decide by hand. A retry will not help.",
                ));
            };
            if i.global {
                return Err(Error::rejected(format!(
                    "the tracker has a Git-global state that a path-local recovery cannot \
                     settle: {}. Resolve the Git operation itself first (finish or abort \
                     the merge/rebase, or clear the stale index.lock), then review \
                     again. A retry of this recovery will not help.",
                    i.hazards.join(", ")
                )));
            }
            // The marker stays unarmed: it survives this guard, and only
            // a later writer reuses it once the leftovers are gone.
            return Ok(Attempt::Got(lock));
        }
        if reused {
            if let Some(i) = self.interruption(&git_dir, &tree)? {
                match &declared_rel {
                    // Unscoped writes keep today's global refusal.
                    None => return Err(self.interrupted_error(&i, stale_meta.as_ref())),
                    Some(admitted) => {
                        let overlap = i.global
                            || admitted
                                .iter()
                                .any(|a| i.paths.iter().any(|p| paths_overlap(a, p)));
                        if overlap {
                            return Err(self.interrupted_error(&i, stale_meta.as_ref()));
                        }
                        // Disjoint from the crash: admit, scoped. The
                        // commit must stay inside the declared paths.
                        // The crash's marker and snapshot stay exactly as
                        // the dead writer left them (unarmed, no snapshot
                        // rewrite): a scoped admission must not consume
                        // the tripwire a later writer still needs. The
                        // next writer re-classifies against the original
                        // snapshot, so only the crash's own leftovers —
                        // never this write's committed work — can refuse.
                        lock.scope = Scope::Paths {
                            admitted: admitted.clone(),
                            blocked: i.paths.clone(),
                        };
                        return Ok(Attempt::Got(lock));
                    }
                }
            }
            lock.armed = true;
        }
        // A scoped write on a clean tracker still commits scoped: the
        // admitted set is enforced even with nothing to avoid, so a
        // caller bug that commits outside its declaration refuses
        // instead of silently writing unscoped.
        if let Some(admitted) = declared_rel {
            if matches!(lock.scope, Scope::Full) {
                lock.scope = Scope::Paths {
                    admitted,
                    blocked: Vec::new(),
                };
            }
        }
        // Before any mutation: what was already dirty is not ours.
        write_snapshot(&git_dir, &tree)?;
        Ok(Attempt::Got(lock))
    }

    /// Take the writer lock, waiting up to `wait`. `declared` scopes
    /// the admission (see [`Self::attempt`]); `None` is the unscoped
    /// lock. The lease and actor fences are re-checked on every turn
    /// of the wait and again once the lock is ours: a kernel lock that
    /// frees up is not authority.
    #[track_caller]
    pub(super) fn acquire(
        &self,
        wait: Option<Duration>,
        declared: Option<&[PathBuf]>,
        recovery: bool,
    ) -> Result<Option<PmLock>> {
        self.fence_check()?;
        let deadline = wait.map(|w| Instant::now() + w);
        let mut retries = 0;
        let mut waiter: Option<Waiter> = None;
        loop {
            let queued = waiter.as_mut().and_then(Waiter::take);
            let busy = match self.attempt(declared, queued, recovery)? {
                Attempt::Got(lock) => {
                    self.fence_check()?;
                    return Ok(Some(lock));
                }
                Attempt::Held => false,
                Attempt::Legacy => true,
            };
            #[cfg(test)]
            WAITING.with(|observer| {
                if let Some(sender) = observer.borrow_mut().take() {
                    let _ = sender.send(());
                }
            });
            match deadline {
                None if !busy && retries < PROBE_RETRIES => {
                    retries += 1;
                    std::thread::sleep(PROBE_RETRY_GAP);
                }
                None => return Ok(None),
                Some(d) if Instant::now() >= d => return Err(self.busy_error(busy)),
                Some(d) => {
                    // A live writer holds the kernel lock: queue behind
                    // it in the kernel instead of polling. A legacy
                    // fence file has no kernel lock to queue on, so it
                    // is polled as before.
                    if !busy && waiter.as_ref().is_none_or(Waiter::spent) {
                        waiter = self.park_waiter();
                    }
                    match waiter.as_mut().filter(|w| !w.spent()) {
                        Some(w) => {
                            w.wait(WAIT_SLICE.min(d.saturating_duration_since(Instant::now())))
                        }
                        None => std::thread::sleep(Duration::from_millis(50)),
                    }
                    self.fence_check()?;
                }
            }
        }
    }

    /// Start a helper that blocks in `flock(LOCK_EX)` on its own open
    /// file description. `None` when the coordination file cannot be
    /// opened, a thread cannot be started or [`MAX_PARKED`] helpers are
    /// already parked: the caller polls, and the next [`Self::attempt`]
    /// reports any real error.
    fn park_waiter(&self) -> Option<Waiter> {
        let git_dir = self.lock_git_dir().ok()?;
        let file = open_coordination(&git_dir.join(FLOCK_FILE), true)
            .ok()
            .flatten()?;
        if PARKED.fetch_add(1, Ordering::SeqCst) >= MAX_PARKED {
            PARKED.fetch_sub(1, Ordering::SeqCst);
            return None;
        }
        let (tx, rx) = mpsc::channel();
        let spawned = std::thread::Builder::new()
            .name("pm-lock-wait".into())
            .spawn(move || {
                let got = loop {
                    match crate::fd_fs::flock_exclusive(&file) {
                        Ok(()) => break true,
                        Err(e) if e.raw_os_error() == Some(libc::EINTR) => continue,
                        Err(_) => break false,
                    }
                };
                if got {
                    // A waiter that gave up has dropped `rx`: the send
                    // fails and the guard's drop releases the lock.
                    let _ = tx.send(Unlock(file));
                }
                PARKED.fetch_sub(1, Ordering::SeqCst);
            });
        if spawned.is_err() {
            PARKED.fetch_sub(1, Ordering::SeqCst);
            return None;
        }
        Some(Waiter {
            rx,
            won: None,
            spent: false,
        })
    }

    #[track_caller]
    pub(super) fn acquire_default(&self) -> Result<PmLock> {
        self.acquire_for(WAIT)
    }

    #[track_caller]
    pub(super) fn acquire_scoped_default(&self, declared: &[PathBuf]) -> Result<PmLock> {
        Ok(self
            .acquire(Some(WAIT), Some(declared), false)?
            .expect("a waiting acquire answers"))
    }

    #[track_caller]
    pub(super) fn acquire_for(&self, wait: Duration) -> Result<PmLock> {
        Ok(self
            .acquire(Some(wait), None, false)?
            .expect("a waiting acquire answers"))
    }

    /// CAD-1601: the recovery lock — the kernel flock every other
    /// writer takes, taken over an interrupted tracker for the one
    /// operation that settles it.
    ///
    /// The admission does NOT wait: a live writer refuses the recovery
    /// with `busy` (75) rather than being waited through. A writer
    /// that releases without changing the bound state must not let the
    /// recovery mutate with a confirmation made against the old state.
    ///
    /// It differs from an ordinary write in three deliberate ways: it
    /// publishes no marker (the crash's own marker is the evidence
    /// being acted on), it rewrites no dirty snapshot (the snapshot is
    /// the attribution baseline), and the marker survives the guard
    /// (only a verified, complete recovery settles the transaction, and
    /// until then the tripwire must stay).
    ///
    /// A global Git hazard refuses it: a path-local recovery cannot
    /// settle Git-global state. A legacy or foreign marker refuses it:
    /// that is not this build's crash to settle.
    #[track_caller]
    pub fn lock_for_recovery(&self) -> Result<PmLock> {
        match self.acquire(None, None, true)? {
            Some(lock) => Ok(lock),
            None => Err(self.busy_error(false)),
        }
    }
}

#[cfg(test)]
mod tests {
    //! CAD-1190: blocking wait, cheap snapshot, hold-time report. The
    //! CAD-852 crash proofs stay in `lock_tests`.
    use super::*;

    fn tracker() -> (tempfile::TempDir, Pm) {
        let dir = tempfile::tempdir().unwrap();
        let pm = Pm::init(&dir.path().join("pm")).unwrap();
        (dir, pm)
    }

    #[test]
    fn a_waiter_gets_the_lock_when_the_holder_releases_mid_wait() {
        let (_d, pm) = tracker();
        let held = pm.lock().unwrap();
        let t = Instant::now();
        std::thread::scope(|sc| {
            let (waiting_tx, waiting_rx) = std::sync::mpsc::channel();
            WAITING.with(|observer| *observer.borrow_mut() = Some(waiting_tx));
            sc.spawn(move || {
                waiting_rx
                    .recv_timeout(Duration::from_secs(5))
                    .expect("writer never contended");
                drop(held);
            });
            let got = pm.lock_for(Duration::from_secs(10)).unwrap();
            let waited = t.elapsed();
            assert!(waited < Duration::from_secs(3), "waited {waited:?}");
            drop(got);
        });
    }

    #[test]
    fn a_waiter_gives_up_at_the_deadline_and_its_helper_frees_the_lock() {
        let (_d, pm) = tracker();
        let held = pm.lock().unwrap();
        let t = Instant::now();
        let err = pm.lock_for(Duration::from_millis(500)).unwrap_err();
        assert_eq!(err.code(), Some("resource_busy"), "{err}");
        assert!(err.to_string().contains("another live writer"), "{err}");
        let waited = t.elapsed();
        assert!(waited >= Duration::from_millis(450), "waited {waited:?}");
        assert!(waited < Duration::from_secs(3), "waited {waited:?}");
        // The abandoned helper wins the lock when the holder lets go and
        // must give it straight back.
        drop(held);
        let end = Instant::now() + Duration::from_secs(5);
        loop {
            if let Some(l) = pm.try_lock().unwrap() {
                drop(l);
                break;
            }
            assert!(Instant::now() < end, "the abandoned helper kept the lock");
            std::thread::sleep(Duration::from_millis(20));
        }
    }

    #[test]
    fn a_hold_over_one_second_reports_held_ms_pid_and_paths() {
        let (_d, pm) = tracker();
        HOLD_LINES.with(|l| l.borrow_mut().clear());
        drop(pm.lock().unwrap());
        assert!(
            HOLD_LINES.with(|l| l.borrow().is_empty()),
            "short hold reported"
        );
        let mut lock = pm.lock_for_paths(&[pm.dir.join("proj")]).unwrap();
        lock.since = Instant::now() - HOLD_REPORT - Duration::from_millis(100);
        drop(lock);
        let lines = HOLD_LINES.with(|l| l.borrow().clone());
        assert_eq!(lines.len(), 1, "{lines:?}");
        let line = &lines[0];
        assert!(line.contains("held_ms="), "{line}");
        assert!(
            line.contains(&format!("pid={}", std::process::id())),
            "{line}"
        );
        assert!(line.contains("paths=proj"), "{line}");
    }

    /// The acquire snapshot lists an untracked directory as one entry.
    /// A crashed writer's new file inside a directory that was already
    /// untracked must still read as its leftover; the old file must not.
    #[test]
    fn a_crash_leftover_inside_a_foreign_untracked_dir_still_refuses() {
        let (_d, pm) = tracker();
        std::fs::create_dir_all(pm.dir.join("foreign")).unwrap();
        std::fs::write(pm.dir.join("foreign/old.txt"), "mine\n").unwrap();
        std::fs::File::open(pm.dir.join("foreign/old.txt"))
            .unwrap()
            .set_times(
                std::fs::FileTimes::new()
                    .set_modified(std::time::SystemTime::now() - Duration::from_secs(2)),
            )
            .unwrap();
        let mut lock = pm.lock().unwrap();
        // Dying here leaves the fence file behind: a crashed writer.
        lock.armed = false;
        drop(lock);
        let clean = pm.lock().unwrap();
        // The foreign file alone is not a leftover: that lock was
        // admitted. Now the crash adds a file inside the foreign dir.
        let mut clean = clean;
        clean.armed = false;
        std::fs::write(pm.dir.join("foreign/half-written.md"), "x\n").unwrap();
        std::fs::File::open(pm.dir.join("foreign/half-written.md"))
            .unwrap()
            .set_times(
                std::fs::FileTimes::new()
                    .set_modified(std::time::SystemTime::now() + Duration::from_secs(2)),
            )
            .unwrap();
        drop(clean);
        let err = pm.lock().unwrap_err();
        assert!(err.to_string().contains("foreign/half-written.md"), "{err}");
        assert!(!err.to_string().contains("foreign/old.txt"), "{err}");
    }

    /// CAD-1208: a crash marker plus only an older build's per-file
    /// snapshot (`cadence-write.dirty`, a name this build never reads)
    /// must not turn a pre-existing untracked file into a leftover, and
    /// this build must leave the older file untouched.
    #[test]
    fn an_older_format_snapshot_blames_no_present_untracked_path() {
        let (_d, pm) = tracker();
        std::fs::create_dir_all(pm.dir.join("foreign")).unwrap();
        std::fs::write(pm.dir.join("foreign/old.txt"), "mine\n").unwrap();
        let mut lock = pm.lock().unwrap();
        lock.armed = false;
        drop(lock);
        // What the older writer left: its own file, no `.v2`.
        let git = pm.dir.join(".git");
        std::fs::remove_file(git.join(DIRTY_FILE)).unwrap();
        let old = git.join("cadence-write.dirty");
        std::fs::write(&old, "foreign/old.txt\0").unwrap();
        let got = pm.lock().expect("an untracked file is not blamed");
        drop(got);
        assert_eq!(std::fs::read(&old).unwrap(), b"foreign/old.txt\0");
    }
}

#[cfg(test)]
mod printed_text_tests {
    use super::*;
    use crate::printed_command::tests::{assert_inert_when_pasted, CRAFTED};

    #[test]
    fn an_interrupted_write_message_is_inert_when_the_whole_line_is_pasted() {
        for name in CRAFTED {
            let dir = Path::new("/repo").join(name);
            let named = interrupted_entry(&format!("untracked {name}/issue.md"));
            let text = interrupted_text(&dir, &named, "", " extra", " marker");
            assert_inert_when_pasted(&text);
            // Without the fixed `(`, which stops a shell before it reads the rest.
            assert_inert_when_pasted(&text.replace(['(', ')'], ""));
        }
    }

    /// An apostrophe in the fixed words would flip the quoting around the path. The
    /// only two here are the ones quoting the path.
    #[test]
    fn the_interrupted_write_message_has_no_apostrophe_of_its_own() {
        let text = interrupted_text(Path::new("/repo"), "staged a.md", "", "", "");
        assert_eq!(text.matches('\'').count(), 2, "{text}");
    }

    /// Labels stay readable, and a check for a blamed path can still fail.
    #[test]
    fn an_interrupted_entry_keeps_its_label_and_sanitizes_each_word() {
        assert_eq!(
            interrupted_entry("staged crashed/issue.md"),
            "staged crashed/issue.md"
        );
        assert_eq!(
            interrupted_entry("git state MERGE_HEAD"),
            "git state MERGE_HEAD"
        );
        assert_eq!(interrupted_entry("untracked x;y"), "untracked x?y");
    }
}
