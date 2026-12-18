use std::path::{Path, PathBuf};

use super::*;

/// What a read-only probe saw. The states are never merged: an
/// unreadable lock is not a free one, and a legacy file is not a held
/// one.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LockState {
    /// A live new-protocol writer holds the kernel lock. `holder`
    /// names it where the scan could (see [`describe_holder`]).
    Held { holder: String },
    /// No writer holds it and no earlier writer left work behind.
    Free,
    /// No writer holds it, but a crashed writer left the tracker
    /// mid-write. Writes touching `paths` are refused until the
    /// operator resolves them; writes to disjoint paths (via
    /// [`Pm::lock_for_paths`](super::Pm::lock_for_paths)) proceed.
    /// `foreign` paths pre-date the crash and are left alone.
    Interrupted {
        paths: Vec<String>,
        foreign: Vec<String>,
        /// The Git-global hazards (`index.lock`, a merge/rebase/
        /// cherry-pick state). They are not a path-local interruption
        /// and no path-scoped recovery can settle them (CAD-1601).
        hazards: Vec<String>,
    },
    /// A `.write.lock` this build did not write: an older binary may
    /// hold it, or crashed holding it. `holder` names it where the
    /// scan could — it never proves death, and the file is never
    /// removed on that basis.
    LegacyUnknown { holder: String },
    /// The lock could not be examined.
    IoUnknown(String),
}

impl std::fmt::Display for LockState {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            LockState::Held { .. } => write!(f, "held by a live writer"),
            LockState::Free => write!(f, "free"),
            LockState::Interrupted { paths, .. } => write!(
                f,
                "free, but a crashed writer left an interrupted write: {}",
                paths.join(", ")
            ),
            LockState::LegacyUnknown { .. } => write!(f, "legacy lock, owner unknown"),
            LockState::IoUnknown(e) => write!(f, "unknown (I/O error: {e})"),
        }
    }
}

impl Pm {
    pub(super) fn busy_error(&self, legacy: bool) -> Error {
        // A live writer is not evidence that authority changed: app
        // validation defers on busy rather than revoking approval.
        // Both refusals name the holder where the scan could — a
        // positive "no live holder found" included — so the operator
        // can tell waiting from clearing without a separate probe.
        let holder = self.refusal_holder(legacy);
        if legacy {
            // Not transient: this build never removes or ages out the
            // file, so a retry loop would spin forever (CAD-876). A
            // non-retryable gate with its own code sends the caller to
            // the rollout owner instead.
            Error::gate_coded(
                "legacy_write_lock",
                format!(
                    "PM dir is locked by a legacy write lock ({}) that this build did not \
                     write; an older cadence writer may be live, or may have \
                     crashed holding it ({holder}). This build \
                     will not write beside it and will not remove it, and retrying will \
                     not help. Do not delete it as routine: the rollout owner must \
                     clear it during a quiescent migration, after every pre-flock \
                     cadence process is stopped",
                    self.dir.join(MARKER_LOCK_FILE).display()
                ),
            )
        } else {
            // CAD-1234: when this process is the holder, name its call site.
            let at = self
                .lock_git_dir()
                .ok()
                .and_then(|d| holder_site(&d.join(FLOCK_FILE)))
                .map(|l| format!(" at={}:{}", l.file(), l.line()))
                .unwrap_or_default();
            Error::busy(format!(
                "PM dir is locked by another live writer (kernel lock on \
                 .git/cadence-write.flock); it frees when that process exits ({holder}{at})"
            ))
        }
    }

    /// CAD-1202: the legacy-storage generation (a seqlock counter in the
    /// git dir, outside the tracked tree). Even: no legacy app file is
    /// being rewritten. Odd: a writer is mid-rewrite, or crashed in one.
    /// Absent counts as 0. `None` when unreadable or malformed, which a
    /// reader treats like odd.
    pub(crate) fn legacy_generation(&self) -> Option<u64> {
        let dir = self.lock_git_dir().ok()?;
        match std::fs::read_to_string(dir.join(LEGACY_GENERATION_FILE)) {
            Ok(text) => text.trim().parse().ok(),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Some(0),
            Err(_) => None,
        }
    }

    /// CAD-1202: mark a legacy app rewrite. The caller holds the PM write
    /// lock. The counter goes odd now (refusing the write if it cannot be
    /// saved, before any file is touched) and to the next even value when
    /// the guard drops, on success, on an early return and on a panic.
    pub(crate) fn begin_legacy_write(&self) -> Result<LegacyWrite> {
        let path = self
            .lock_git_dir()
            .map_err(|e| self.git_dir_error(e))?
            .join(LEGACY_GENERATION_FILE);
        let current = match std::fs::read_to_string(&path) {
            Ok(text) => text.trim().parse::<u64>().unwrap_or(0),
            Err(_) => 0,
        };
        // An odd value is a crashed writer's leftover: stay odd.
        let odd = if current % 2 == 0 {
            current + 1
        } else {
            current + 2
        };
        write_generation(&path, odd)?;
        Ok(LegacyWrite { path, odd })
    }

    /// CAD-1189: true while a live process holds the write flock. A
    /// non-blocking probe that releases at once: no git status, no marker
    /// work, no fence check. Unreadable or absent counts as not held.
    pub(crate) fn write_lock_held(&self) -> bool {
        let Ok(dir) = self.lock_git_dir() else {
            return false;
        };
        match open_coordination(&dir.join(FLOCK_FILE), false) {
            Ok(Some(f)) => match try_flock_exclusive(&f) {
                Ok(true) => {
                    drop(Unlock(f));
                    false
                }
                Ok(false) => true,
                Err(_) => false,
            },
            _ => false,
        }
    }

    /// Read-only probe: who, if anyone, holds the tracker. It takes the
    /// kernel lock without waiting and releases it at once, so a writer
    /// racing the probe sees it busy for an instant (a non-waiting
    /// acquire retries a few times). It holds the lock for the length
    /// of a `git status` only when a stale marker needs classifying, so
    /// the answer is exactly what the write path would decide. It never
    /// creates or removes anything.
    pub fn lock_state(&self) -> LockState {
        let git_dir = match self.lock_git_dir() {
            Ok(d) => d,
            Err(GitDirError::NotRepo) => {
                return LockState::IoUnknown(format!(
                    "{} is not a git repository",
                    self.dir.display()
                ))
            }
            Err(GitDirError::Io(e)) => {
                return LockState::IoUnknown(format!("{}: {e}", self.dir.join(".git").display()))
            }
        };
        let flock_path = git_dir.join(FLOCK_FILE);
        // Held across the classification below, released on return.
        let _probe = match open_coordination(&flock_path, false) {
            Ok(Some(f)) => match try_flock_exclusive(&f) {
                Ok(true) => Some(Unlock(f)),
                Ok(false) => {
                    return LockState::Held {
                        holder: self.live_holder(&f),
                    };
                }
                Err(e) => return LockState::IoUnknown(format!("{}: {e}", flock_path.display())),
            },
            Ok(None) => None,
            Err(e) => return LockState::IoUnknown(format!("{}: {e}", flock_path.display())),
        };
        match self.legacy_file() {
            Ok(Some((MarkerClass::Foreign, _))) => LockState::LegacyUnknown {
                holder: self.legacy_holder(),
            },
            Ok(Some((MarkerClass::Ours(_), _))) => {
                match self
                    .tree_state(&git_dir)
                    .and_then(|t| self.interruption(&git_dir, &t))
                {
                    Ok(None) => LockState::Free,
                    Ok(Some(i)) => LockState::Interrupted {
                        paths: i.named,
                        foreign: i.foreign,
                        hazards: i.hazards,
                    },
                    Err(e) => LockState::IoUnknown(e.to_string()),
                }
            }
            Ok(None) => LockState::Free,
            Err(e) => LockState::IoUnknown(format!(
                "{}: {e}",
                self.dir.join(MARKER_LOCK_FILE).display()
            )),
        }
    }

    /// CAD-1601: the interruption details, read under the coordination
    /// lock so the answer is exactly what the write path would decide.
    /// Read-only: it creates, rewrites and removes nothing.
    pub fn interruption_report(&self) -> Result<InterruptionReport> {
        let git_dir = match self.lock_git_dir() {
            Ok(d) => d,
            Err(GitDirError::NotRepo) => {
                return Err(Error::internal(format!(
                    "{} is not a git repository",
                    self.dir.display()
                )))
            }
            Err(GitDirError::Io(e)) => {
                return Err(Error::internal(format!(
                    "{}: {e}",
                    self.dir.join(".git").display()
                )))
            }
        };
        let flock_path = git_dir.join(FLOCK_FILE);
        let _probe = match open_coordination(&flock_path, false) {
            Ok(Some(f)) => match try_flock_exclusive(&f) {
                Ok(true) => Some(Unlock(f)),
                Ok(false) => {
                    return Err(self.busy_error(false));
                }
                Err(e) => return Err(Error::internal(format!("{}: {e}", flock_path.display()))),
            },
            Ok(None) => None,
            Err(e) => return Err(Error::internal(format!("{}: {e}", flock_path.display()))),
        };
        let tree = self.tree_state(&git_dir)?;
        // The marker this flow acts on must be this build's and
        // readable: a foreign or unreadable one is a different refusal,
        // and it must not degrade into "no start time" (CAD-1601).
        match self.legacy_file() {
            Ok(Some((MarkerClass::Foreign, _))) => {
                return Err(Error::gate_coded(
                    "legacy_write_lock",
                    format!(
                        "the tracker's write marker ({}) is not one this build wrote; an older \
                         writer may be live or may have crashed holding it. This build will not \
                         act on it, and retrying will not help: the rollout owner clears it in \
                         a quiescent migration after every pre-flock cadence process stops",
                        self.dir.join(MARKER_LOCK_FILE).display()
                    ),
                ))
            }
            Ok(_) => {}
            Err(e) => {
                return Err(Error::internal(format!(
                    "the tracker's write marker could not be read ({e}); the interrupted state \
                     is unknown, so no recovery can be authorized. Restore readable evidence, \
                     then review again."
                )))
            }
        }
        Ok(match self.interruption(&git_dir, &tree)? {
            Some(i) => InterruptionReport {
                paths: i.paths,
                foreign: i.foreign,
                foreign_paths: i.foreign_paths,
                named: i.named,
                hazards: i.hazards,
                sampled: i.sampled,
                snapshot_known: i.snapshot_known,
            },
            None => InterruptionReport::default(),
        })
    }

    /// A crashed writer leaves the git index and worktree mid-write.
    /// Refuse, naming the exact state, rather than commit or replay it.
    /// `meta` is the dead writer's marker trailer where it left one:
    /// diagnostic only, never authority.
    pub(super) fn interrupted_error(&self, i: &Interruption, meta: Option<&MarkerMeta>) -> Error {
        const SHOW: usize = 8;
        let more = i.named.len().saturating_sub(SHOW);
        let named: Vec<String> = i
            .named
            .iter()
            .take(SHOW)
            .map(|name| interrupted_entry(name))
            .collect();
        let tail = if more > 0 {
            format!(" (+{more} more)")
        } else {
            String::new()
        };
        let foreign = if i.foreign.is_empty() {
            String::new()
        } else {
            format!(
                " {} foreign path(s) already present before the crash, or not attributable to it, are left alone.",
                i.foreign.len()
            )
        };
        let trailer = match meta {
            Some(m) => format!(
                " The marker from the crashed writer said: {}.",
                describe_holder(&HolderScan::NoneFound, Some(m))
            ),
            None => String::new(),
        };
        Error::rejected(interrupted_text(
            &self.dir,
            &named.join(", "),
            &tail,
            &foreign,
            &trailer,
        ))
    }
}

/// One `"{kind} {path}"` entry for the refusal, each word sanitized on its own so
/// the label still reads and a checker can still look for it.
pub(super) fn interrupted_entry(name: &str) -> String {
    name.split(' ')
        .map(crate::printed_command::sanitized)
        .collect::<Vec<_>>()
        .join(" ")
}

/// The refusal for an interrupted write. A person may paste the whole line, so it has
/// no apostrophe in its fixed words: one would flip the quoting around the path.
pub(super) fn interrupted_text(
    dir: &Path,
    named: &str,
    tail: &str,
    foreign: &str,
    trailer: &str,
) -> String {
    format!(
        "the tracker has an interrupted write: a writer exited without \
         finishing, leaving {named}{tail}. Nothing was replayed or committed and \
         the lock itself is free.{foreign} The outcome of the write is uncertain — check \
         {} and `cadence issue lint`, then commit or discard \
         those paths yourself; writes touching them resume once they are resolved, \
         while writes to disjoint paths (via lock_for_paths) proceed.{trailer}",
        crate::printed_command::with_path("git -C", dir, " status")
    )
}

const LEGACY_GENERATION_FILE: &str = "cadence-legacy-generation";

/// Atomic: a reader sees the old or the new value, never a partial one.
fn write_generation(path: &std::path::Path, value: u64) -> Result<()> {
    let tmp = path.with_extension(format!("tmp{}", std::process::id()));
    std::fs::write(&tmp, value.to_string())?;
    if let Err(e) = std::fs::rename(&tmp, path) {
        let _ = std::fs::remove_file(&tmp);
        return Err(e.into());
    }
    Ok(())
}

/// Held for the span of a legacy app rewrite (CAD-1202). Declare it right
/// after `pm.lock()` so it drops first and the counter is even again while
/// the PM lock is still held.
pub(crate) struct LegacyWrite {
    path: PathBuf,
    odd: u64,
}

impl Drop for LegacyWrite {
    fn drop(&mut self) {
        // A failed save leaves the counter odd: readers fall back to the
        // PM lock, and the next legacy write moves it on. Never lets a
        // reader accept a half-written bundle.
        for _ in 0..3 {
            if write_generation(&self.path, self.odd + 1).is_ok() {
                return;
            }
        }
    }
}
