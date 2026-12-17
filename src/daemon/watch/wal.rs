use super::super::*;
use super::epoch_secs;
use std::os::unix::fs::MetadataExt;

/// Provider WAL watch cadence — at the ~2 MiB/s a runaway devin WAL
/// wrote, a one-minute tick bounds overshoot past `wal_max_bytes` to
/// ~128 MiB.
const WAL_TICK: Duration = Duration::from_secs(60);

impl Shared {
    /// CAD-132: a provider WAL once grew 0 → 30 GiB in four hours and
    /// twice took the disk under 4 GiB. The daemon now checkpoints
    /// known provider stores itself — PASSIVE then TRUNCATE — whenever
    /// the WAL passes `[host] wal_max_bytes`, has been quiet for
    /// `WAL_QUIET_SECS`, and the owning provider has no in-flight
    /// cadence turn. A deferred checkpoint is retried next tick. The
    /// sleep is sub-stepped so `closing` lands within ~200ms, not
    /// after a whole tick.
    pub(in super::super) fn run_wal_watch(self: &Arc<Self>) {
        let mut watch = WalWatch::default();
        while !self.closing.load(Ordering::SeqCst) {
            self.wal_tick(&mut watch);
            let deadline = Instant::now() + WAL_TICK;
            while !self.closing.load(Ordering::SeqCst) && Instant::now() < deadline {
                std::thread::sleep(Duration::from_millis(200));
            }
        }
    }

    /// One pass: thresholds re-read each tick so a `pm.yaml` edit
    /// applies without a restart; the busy-provider set comes from
    /// the live store. `[host] wal_checkpoint: false` opts the whole
    /// watcher out; `wal_dry_run: true` — or a sandbox profile, since
    /// provider stores are the host's — records intent, never writes.
    fn wal_tick(&self, watch: &mut WalWatch) {
        let Some(home) = std::env::var_os("HOME")
            .map(PathBuf::from)
            .filter(|h| !h.as_os_str().is_empty())
        else {
            // HOME unset → provider roots would resolve against the
            // daemon's cwd; there is nothing to watch.
            return;
        };
        let data_home = std::env::var_os("XDG_DATA_HOME")
            .map(PathBuf::from)
            .unwrap_or_else(|| home.join(".local/share"));
        let roots = crate::doctor::host::wal_roots(&home, &data_home);
        let pm_dir = crate::issue::default_dir()
            .ok()
            .filter(|d| d.join("pm.yaml").is_file());
        let t = crate::doctor::host::host_thresholds(pm_dir.as_deref());
        if !t.wal_checkpoint {
            return;
        }
        // CAD-250: only live turns defer — an alias with an actor, and
        // a delivered pty turn still inside its report bound.
        let live: HashSet<String> = self
            .lifecycle
            .lock()
            .unwrap()
            .agents
            .keys()
            .cloned()
            .collect();
        let Ok(busy) = self.store.busy_providers(&live, epoch_secs()) else {
            return;
        };
        wal_pass(
            &roots,
            &busy,
            t.wal_max_bytes,
            WAL_QUIET_SECS,
            wal_observe_only(t.wal_dry_run, crate::sandbox::profile().as_deref()),
            &self.store,
            watch,
        );
    }
}

// ---------- provider WAL auto-checkpoint (CAD-132) ----------

/// What a TRUNCATE attempt learned. Contention under
/// `busy_timeout(0)` arrives as an error, and a non-WAL database
/// reports `(0, -1, -1)` — both mean "leave it for the next tick",
/// so they share one variant.
pub(in super::super) enum Checkpoint {
    /// The WAL checkpointed and truncated — record the event.
    Done,
    /// Busy, locked, not a WAL store, or open failed — all deferred.
    Deferred,
}

/// `PRAGMA wal_checkpoint(PASSIVE)` then `(TRUNCATE)` on `db` — a
/// second connection to the provider's own store. READ_WRITE without
/// CREATE: `find_wals` derives the db path from a `-wal` stem, and an
/// orphan `foo.db-wal` must never *create* `foo.db` in a provider's
/// directory. No busy timeout — a contended file defers instead of
/// stalling the watch. PASSIVE moves frames out while readers run;
/// TRUNCATE then frees the file unless someone is mid-snapshot.
pub(in super::super) fn checkpoint_wal(db: &Path) -> Checkpoint {
    let Ok(conn) = rusqlite::Connection::open_with_flags(
        db,
        rusqlite::OpenFlags::SQLITE_OPEN_READ_WRITE | rusqlite::OpenFlags::SQLITE_OPEN_NO_MUTEX,
    ) else {
        return Checkpoint::Deferred;
    };
    let _ = conn.busy_timeout(Duration::ZERO);
    // PASSIVE's own result is advisory — TRUNCATE does the real work.
    let _ = conn.query_row("PRAGMA wal_checkpoint(PASSIVE)", [], |_| Ok(()));
    match conn.query_row("PRAGMA wal_checkpoint(TRUNCATE)", [], |r| {
        Ok((r.get::<_, i64>(0)?, r.get::<_, i64>(1)?))
    }) {
        // (busy=0, log>=0): a real WAL store checkpointed. (0,-1,-1)
        // is a journal_mode=DELETE db answering the pragma — a stale
        // leftover -wal, not something we shrank: no event is owed.
        Ok((0, log)) if log >= 0 => Checkpoint::Done,
        Ok(_) | Err(_) => Checkpoint::Deferred,
    }
}

/// Seconds a WAL must go unwritten before the watcher calls the
/// store idle — the gate against writers cadence cannot see
/// (interactive terminals, another daemon, provider background jobs).
const WAL_QUIET_SECS: u64 = 60;

/// The watcher's dry-run switch: `[host] wal_dry_run`, forced on under
/// a sandbox profile — a sandbox never checkpoints the host's provider
/// stores (CAD-310).
pub(in super::super) fn wal_observe_only(configured: bool, sandbox: Option<&str>) -> bool {
    configured || sandbox.is_some()
}

/// Keep this many `daemon` events — the stream has no agents row, so
/// agent-removal pruning never reaches it; unbounded growth in a
/// feature whose purpose is bounding growth would be embarrassing.
const DAEMON_EVENTS_KEEP: i64 = 200;

/// Cross-tick watch state: `pending` dedupes dry-run events (one per
/// db per crossing, cleared when it drops under the limit), and
/// `truncated_seen` keeps a stuck scan from re-eventing every tick.
#[derive(Default)]
pub(in super::super) struct WalWatch {
    pub(in super::super) pending: HashSet<PathBuf>,
    pub(in super::super) truncated_seen: bool,
}

/// One watch pass over `roots`: each `*-wal` over `max_bytes`, quiet
/// for `quiet_secs`, owned by this uid and not a symlink, whose
/// provider has no in-flight *cadence* turn gets checkpointed — the
/// busy gate is a courtesy over cadence's own store; SQLite's locking
/// and the quiet-window are what protect data. `dry_run` records
/// `wal_checkpoint_pending` instead of touching the db.
pub(in super::super) fn wal_pass(
    roots: &[crate::doctor::host::WalRoot],
    busy: &HashSet<String>,
    max_bytes: u64,
    quiet_secs: u64,
    dry_run: bool,
    store: &Store,
    watch: &mut WalWatch,
) {
    let uid = unsafe { libc::geteuid() };
    let mut truncated = false;
    for root in roots {
        if busy.contains(root.provider) {
            continue;
        }
        let scan = crate::doctor::host::find_wals(&root.root);
        truncated |= scan.truncated;
        for db in scan.dbs {
            let Some(wal) = crate::doctor::host::wal_sibling(&db) else {
                continue;
            };
            // symlink_metadata + uid: a root-run daemon checkpointing
            // a user's db would leave root-owned -wal/-shm the provider
            // then cannot open; a symlinked store is never ours to
            // write through.
            let Ok(wal_meta) = std::fs::symlink_metadata(&wal) else {
                watch.pending.remove(&db);
                continue;
            };
            let Ok(db_meta) = std::fs::symlink_metadata(&db) else {
                // Orphan -wal with no db beside it — never create one.
                watch.pending.remove(&db);
                continue;
            };
            if wal_meta.is_symlink()
                || db_meta.is_symlink()
                || wal_meta.uid() != uid
                || db_meta.uid() != uid
            {
                continue;
            }
            let before = wal_meta.len();
            if before <= max_bytes {
                watch.pending.remove(&db);
                continue;
            }
            // Recently-written WAL: some writer is live — defer.
            let quiet = wal_meta
                .modified()
                .ok()
                .and_then(|m| m.elapsed().ok())
                .is_some_and(|ago| ago >= Duration::from_secs(quiet_secs));
            if !quiet {
                continue;
            }
            if dry_run {
                if watch.pending.insert(db.clone()) {
                    let _ = store.event_public(
                        DAEMON_ALIAS,
                        "wal_checkpoint_pending",
                        json!({
                            "provider": root.provider,
                            "store": root.label,
                            "db": db,
                            "wal_bytes_before": before,
                            "dry_run": true,
                        }),
                    );
                }
                continue;
            }
            match checkpoint_wal(&db) {
                Checkpoint::Done => {
                    watch.pending.remove(&db);
                    let after = std::fs::metadata(&wal).ok().map(|m| m.len()).unwrap_or(0);
                    let _ = store.event_public(
                        DAEMON_ALIAS,
                        "wal_checkpointed",
                        json!({
                            "provider": root.provider,
                            "store": root.label,
                            "db": db,
                            "wal_bytes_before": before,
                            "wal_bytes_after": after,
                        }),
                    );
                }
                Checkpoint::Deferred => {}
            }
        }
    }
    if truncated {
        if !watch.truncated_seen {
            let _ = store.event_public(
                DAEMON_ALIAS,
                "wal_scan_truncated",
                json!({"reason": "find_wals hit its cap — a runaway WAL may be unwatched"}),
            );
        }
        watch.truncated_seen = true;
    } else {
        watch.truncated_seen = false;
    }
    let _ = store.prune_stream(DAEMON_ALIAS, DAEMON_EVENTS_KEEP);
}
