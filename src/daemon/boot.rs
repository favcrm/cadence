//! Daemon startup, socket acceptance, and the ordered shutdown tail.

use super::*;

/// Cap on the serve loop's transient-accept backoff — per listener
/// pass, doubling from 5ms on each consecutive failure. With the
/// shared socket a pass can sleep twice plus the accept poll, so the
/// loop is silent for ~450ms at worst before it checks `closing`.
const ACCEPT_BACKOFF_MAX: Duration = Duration::from_millis(200);
/// Minimum gap between repeated transient-accept log lines.
const ACCEPT_LOG_INTERVAL: Duration = Duration::from_secs(10);

// Every long-lived daemon thread holds one unit of the process thread budget
// so the protected runtime stays inside Root's custody cap. Refusal is logged
// and never panics or falls back to an unbudgeted spawn.
fn spawn_watch<F>(what: &'static str, f: F)
where
    F: FnOnce() + Send + 'static,
{
    match crate::thread_budget::spawn(f) {
        Ok(thread) => thread.detach(),
        Err(e) => eprintln!("cadence: {what} not started: {e}"),
    }
}

fn spawn_watch_joined<F>(what: &'static str, f: F) -> Option<crate::thread_budget::Budgeted<()>>
where
    F: FnOnce() + Send + 'static,
{
    match crate::thread_budget::spawn(f) {
        Ok(handle) => Some(handle),
        Err(e) => {
            eprintln!("cadence: {what} not started: {e}");
            None
        }
    }
}

/// `serve` with per-instance options — in-process test daemons pass
/// their mock commands here instead of through the shared environment.
pub fn serve_with(state_dir: &Path, mut opts: ServeOptions) -> Result<()> {
    std::fs::create_dir_all(state_dir)?;
    if opts.agent_uid.is_none() {
        opts.agent_uid = crate::agent_uid::config::configured_uid(state_dir)?;
    }
    // One fixed path-only record also governs standalone artifact exclusion.
    // An in-process option cannot silently disagree with that admitted record.
    let configured = crate::platform::encrypted_config::load_paths(
        state_dir,
        Some(&pm_dir_of(&opts.provider_env)?),
    )?;
    match (&opts.encrypted_custody, configured.as_ref()) {
        (Some(selected), Some(record))
            if selected.key_file == record.key_file && selected.vault_dir == record.vault_dir => {}
        (Some(_), _) => {
            return Err(Error::invalid(
                "storage_unavailable",
                "custody path configuration mismatch",
            ))
        }
        (None, Some(record)) => opts.encrypted_custody = Some(record.clone()),
        (None, None) => {}
    }
    let euid = unsafe { libc::geteuid() };
    if opts.agent_uid.is_some_and(|uid| uid == 0 || uid == euid) {
        return Err(Error::rejected(
            "configured agent UID is root or the daemon UID",
        ));
    }
    // Before the marker is consumed and before recover() writes. A
    // direct `daemon run` of a different build by a non-holder must
    // leave shutdown.json and the database byte-identical. `daemon
    // start` already refuses before spawn; this is the hand-run path.
    crate::rollout::authorize_direct_run(state_dir)?;
    let _singleton = acquire_singleton(state_dir)?;
    // CAD-407: before the marker is consumed and before the store opens
    // (which would create an empty one): an interrupted restore's aside
    // files may be the only copy of the previous store. Every start path
    // — `daemon start`, `run`, `restart` — comes through here.
    crate::backup::refuse_interrupted_restore(state_dir)?;
    // CAD-1163: a portable restore committed inactive must not start a
    // daemon from any entrypoint; an unreadable marker refuses too.
    crate::backup::portable::refuse_if_inactive(state_dir)?;
    // Once split UID mode was admitted, losing its record must not
    // restart this state dir as a legacy same-UID daemon. Persist the
    // pin before a shared socket can accept any agent frame.
    crate::agent_uid::config::ensure_mode_marker(state_dir, opts.agent_uid)?;
    // CAD-482: the seam confines a fixture before the lease or the
    // store writes anything — a refused arm leaves only the singleton
    // lock behind. A state dir still carrying a minted token re-arms:
    // `daemon restart` respawns this process without the arming env.
    let seam = crate::test_seam::arm_if_requested(
        state_dir,
        opts.test_seam || crate::test_seam::armed(state_dir),
    )?;
    // Armed-fixture provider seal, immediately after the validated arm
    // and before hosted config, platform attach, lease acquisition and
    // `hot_restart_begin`: a blank provider command override refuses
    // startup before the shutdown marker is consumed or any restart
    // state is touched; a missing one seals to `false`. The store is
    // still unopened at this point — only the singleton lock, backup
    // check and seam token exist.
    if seam.is_some() {
        opts.provider_env.isolate_for_test()?;
    }
    // CAD-538: a configured hosted lease is taken before the marker is
    // consumed and before the store opens — a daemon that cannot hold
    // it refuses here having written nothing but the singleton lock.
    let hosted = hosted_config(&opts)?;
    // CAD-1713: a dev store may carry its own sandbox-scoped provider
    // deployment pin instead of the fixed root-owned `/etc` file.
    if opts.provider_deployments.is_none() {
        if let Some(metadata) = crate::platform::deployments::load_dev(state_dir)? {
            opts.provider_deployments = Some(metadata);
        }
    }
    // CAD-501: a hosted daemon (or one with CADENCE_AGENTICOS_URL)
    // registers the AgenticOS adapter before the store opens. An
    // unconfigured daemon leaves it unregistered and fails closed.
    crate::platform::agenticos::attach(&mut opts, &hosted)?;
    crate::platform::agenticos_external::attach(&mut opts)?;
    crate::platform::agenticos_web::attach(&mut opts, state_dir)?;
    // CAD-1974: read-only marketing provider tools. Registered always so the
    // listing can explain itself; a call with no enrolled account refuses at
    // the credential step.
    crate::platform::agenticos_provider::attach(&mut opts)?;
    // CAD-1640: one reviewed inventory, snapshotted after every adapter is
    // registered. The MCP server and the managed Codex allowlist both derive
    // their names from it, so they cannot drift.
    crate::platform::record_inventory(&opts.platforms);
    // CAD-798: the production publish transport registers only under
    // explicit config (URL + 0600 credential file); default-off leaves
    // the daemon without a sender and dispatch stays processing.
    crate::platform::agenticos_external::publish_sender::attach_publish_sender(
        state_dir, &mut opts,
    )?;
    #[cfg(all(debug_assertions, feature = "test-seam"))]
    let lease = crate::lease::acquire_with_test_endpoint(
        state_dir,
        &hosted,
        opts.lease_http_endpoint_override.as_deref(),
    )?;
    #[cfg(not(all(debug_assertions, feature = "test-seam")))]
    let lease = crate::lease::acquire(state_dir, &hosted)?;
    // CAD-947: renewal starts the moment the lease is held, before the
    // store opens or recovery runs — startup of any length rides a
    // renewed lease. The guard stops and joins it if startup fails; the
    // lease is then left to expire.
    let lease_heartbeat = lease
        .as_ref()
        .map(|lease| serve::LeaseHeartbeat::start(state_dir, lease))
        .transpose()?;
    let hot = hot_restart_begin(state_dir);
    let membership = public_membership::MembershipMode::capture(&hosted, &|name| {
        opts.provider_env.own(name).or_else(|| {
            // A present but malformed setting is not an absent opt-in.
            std::env::var_os(name).map(|raw| raw.into_string().unwrap_or_default())
        })
    });
    let (shared, prepared) = Shared::new_leased(state_dir, &opts, hot, lease, seam, membership)?;
    // Two-phase init: the backend/coordinator holds a Weak back-reference, so
    // it is installed only after the Arc exists and before the listener binds.
    #[cfg(all(feature = "test-seam", target_os = "linux", target_arch = "x86_64"))]
    if opts.credential_entry_fixture.is_none() {
        protected_runtime::initialize(&shared, prepared)?;
    }
    #[cfg(not(all(feature = "test-seam", target_os = "linux", target_arch = "x86_64")))]
    protected_runtime::initialize(&shared, prepared)?;
    if let Some(heartbeat) = &lease_heartbeat {
        heartbeat.attach(&shared);
    }
    // CAD-313: the operator secret exists from the first start, so an
    // upgrade needs no manual step. An existing file is never touched —
    // a wrong mode is refused at use, naming the fix — and a failure
    // here only disables board logins; it never stops the daemon.
    if let Err(e) = crate::operator_auth::ensure_secret(state_dir) {
        eprintln!("warning: operator secret unavailable, board logins refused: {e}");
    }
    // CAD-841: the device-login config is daemon-owned from here on —
    // sweep away a board-written legacy pin (and its lock) so it can
    // never mint; best-effort, like `ensure_secret` above.
    crate::device_login::migrate(state_dir);
    let shared_socket = if opts.agent_uid.is_some() {
        let (path, gid, fixture) = match &opts.shared_socket {
            Some((path, gid)) => {
                // The actual fixed runtime entry never uses the fixture's
                // relaxed parent-group/mode check for its shared socket.
                // CAD-1085: the fixed runtime entry is never the fixture path.
                let fixture = true;
                (path.clone(), *gid, fixture)
            }
            None => (
                crate::agent_uid::config::shared_socket_path().to_path_buf(),
                crate::agent_uid::config::shared_gid()?,
                false,
            ),
        };
        Some(serve::bind_shared_socket(&path, gid, fixture)?)
    } else {
        if opts.shared_socket.is_some() {
            return Err(Error::rejected(
                "shared socket needs a configured agent UID",
            ));
        }
        None
    };
    let socket_path = state_dir.join("cadence.sock");
    if socket_path.exists() {
        // Safe while the singleton is held: no live owner can exist.
        std::fs::remove_file(&socket_path)?;
    }
    let listener = UnixListener::bind(&socket_path)?;
    listener.set_nonblocking(true)?;
    // Outcome/config events wake the reporter and explicit workspace bridge.
    // Only pending obligations schedule retries; standalone opens no socket.
    {
        let shared = Arc::clone(&shared);
        spawn_watch("hosted assignments", move || {
            shared.run_hosted_assignments()
        });
    }
    // Signal-driven shutdown: set the same flag as the rpc. Installed
    // before actors launch so a signal during relaunch — or a relaunch
    // failure — still reaches `shutdown` below rather than exiting
    // unrecorded.
    {
        let shared = Arc::clone(&shared);
        let mut signals = signal_hook::iterator::Signals::new([
            signal_hook::consts::SIGTERM,
            signal_hook::consts::SIGINT,
        ])
        .map_err(|e| Error::internal(format!("signal hook: {e}")))?;
        spawn_watch("signal handler", move || {
            for _ in signals.forever() {
                shared.begin_closing();
            }
        });
    }
    // CAD-1163: a manual execution-disabled state dir relaunches nothing.
    let relaunch = if shared.execution_mode.fenced() {
        Ok(())
    } else if opts
        .relaunch_fault_for_test
        .as_ref()
        .is_some_and(|f| f.load(Ordering::SeqCst))
    {
        Err(Error::internal("injected relaunch fault (test seam)"))
    } else {
        relaunch_agents(&shared)
    };
    if let Err(e) = relaunch {
        // A partial relaunch can still own actor threads — drain them
        // so this exit records the same evidence every later exit does.
        shared.begin_closing();
        if let Err(se) = shared.shutdown() {
            eprintln!("cadence: shutdown after relaunch failure: {se}");
        }
        // The CAD-947 heartbeat is running here: the tail flushes, stops
        // and joins it, then releases the acquired lease and bound
        // sockets, or the hosted slot stays owned until the TTL expires.
        release_lease_tail(
            &shared,
            &hosted,
            &opts,
            lease_heartbeat,
            &socket_path,
            shared_socket,
        );
        return Err(e);
    }
    #[cfg(feature = "test-seam")]
    if let Some(ready) = opts.socket_bound_for_test.take() {
        let _ = ready.send(());
    }
    // Stall watch: a running turn that goes silent is reported to
    // whoever waits on it — never interrupted, never replayed.
    // CAD-1163: every execution-producing worker below is skipped in a
    // manual execution-disabled state dir (joins become no-ops).
    let fenced = shared.execution_mode.fenced();
    if !fenced {
        let shared = Arc::clone(&shared);
        spawn_watch("stall watch", move || shared.run_stall_watch());
    }
    // Persistent monitor reconciliation: registrations survive a daemon
    // restart and are checked without an LLM turn or provider invocation.
    // Joined before `serve` returns (CAD-408): the watcher can dispatch,
    // so a stopped daemon must not leave a tick in flight against the
    // store.
    let monitor_watch = (!fenced)
        .then(|| {
            let shared = Arc::clone(&shared);
            spawn_watch_joined("monitor watch", move || shared.run_monitor_watch())
        })
        .flatten();
    // Request promotion writes jobs and specs: join it before releasing the
    // daemon lease, rather than leaving an effectful watcher detached.
    let assist_request_watch = (!fenced)
        .then(|| {
            let shared = Arc::clone(&shared);
            spawn_watch_joined("member request watch", move || {
                shared.run_assist_request_watch()
            })
        })
        .flatten();
    // WAL watch: provider stores checkpointed while their provider
    // idles — CAD-132, the 30 GiB sessions.db-wal that ate the disk.
    if !fenced {
        let shared = Arc::clone(&shared);
        spawn_watch("wal watch", move || shared.run_wal_watch());
    }
    // Slot watch (CAD-230b): strict holds end with their holder.
    if !fenced {
        let shared = Arc::clone(&shared);
        spawn_watch("slot watch", move || shared.run_slot_watch());
    }
    // CAD-129: cargo test jobs. Limits are published before the thread
    // starts so a submit that races the first tick still keys on the
    // same CARGO_BUILD_JOBS. Joined on shutdown so an owned child is
    // waited, not left as a zombie.
    let test_limits = crate::test_queue::Limits::from_slot_config(&resolve_slot_config(&opts));
    if let Err(e) = crate::test_queue::publish_limits(&shared.state_dir, &test_limits) {
        eprintln!("cadence: test queue limits: {e}");
    }
    let test_watch = (!fenced)
        .then(|| {
            let shared = Arc::clone(&shared);
            spawn_watch_joined("test queue", move || {
                let runner = crate::test_queue::runner_for(&shared.state_dir);
                let mut worker =
                    match crate::test_queue::Worker::new(&shared.state_dir, test_limits, runner) {
                        Ok(worker) => worker,
                        Err(e) => {
                            eprintln!("cadence: test queue: {e}");
                            return;
                        }
                    };
                while !shared.closing.load(Ordering::SeqCst) {
                    if let Err(e) = worker.tick() {
                        eprintln!("cadence: test queue: {e}");
                    }
                    let deadline = Instant::now() + Duration::from_millis(200);
                    while !shared.closing.load(Ordering::SeqCst) && Instant::now() < deadline {
                        std::thread::sleep(Duration::from_millis(50));
                    }
                }
                worker.shutdown();
            })
        })
        .flatten();
    // CAD-1853: the bounded cloud-agent READBACK driver. It resumes
    // non-terminal operations after a restart and keeps reconciling an
    // ordinary queued turn until the contract settles it — never a resubmit.
    if !fenced {
        let shared = Arc::clone(&shared);
        thread::spawn(move || shared.run_cloud_agent_driver());
    }
    // Report router (CAD-339): workers' reports and unanswered
    // questions reach the master's thread. Idle without a master.
    if !fenced {
        let shared = Arc::clone(&shared);
        spawn_watch("report router", move || shared.run_report_router());
    }
    // CAD-1020: the publish driver — claims due intents, sends through
    // the attached sender, reconciles processing rows through status.
    // Joined before `Shared::shutdown` so a tick never outlives the
    // daemon; a SIGKILL mid-send is safe by construction (the row is
    // left `processing` for the next boot's reconcile).
    let publish_driver = (!fenced)
        .then(|| {
            let shared = Arc::clone(&shared);
            spawn_watch_joined("publish driver", move || shared.run_social_publish_driver())
        })
        .flatten();
    // CAD-1423: the Web Push initiator. Native placement only; joined with
    // the publish driver before `Shared::shutdown`.
    let notify_driver = (!fenced && shared.notify_driver_enabled())
        .then(|| {
            let shared = Arc::clone(&shared);
            spawn_watch_joined("notify driver", move || shared.run_notify_driver())
        })
        .flatten();

    // CAD-719: the wiki index refresh worker — a committed wiki
    // mutation kicks one coalesced rebuild; the query-time tree check
    // stays the correctness fallback. Joined at shutdown so a rebuild
    // never outlives the daemon.
    let wiki_index_worker = {
        let index = Arc::clone(&shared.wiki_index);
        match crate::thread_budget::spawn_named("wiki-index-refresh".to_string(), move || {
            index.run()
        }) {
            Ok(handle) => Some(handle),
            Err(e) => {
                eprintln!("cadence: wiki index refresh not started: {e}");
                None
            }
        }
    };
    // CAD-538 heartbeat under CAD-702 shutdown order: the single renewal
    // poster (started right after acquire, CAD-947) runs until after the
    // shutdown flush — stopped and joined only once the flush has
    // completed, then the lease releases.
    //
    // A loop error is a stop, never a skip: `serve_error` is returned
    // only after the shutdown below has run — the refusals and the
    // marker it writes are the next start's adoption evidence.
    let mut serve_error: Option<Error> = None;
    let mut accept_backoff = Duration::ZERO;
    // Persistent pressure (EMFILE) retries every ACCEPT_BACKOFF_MAX:
    // log the first failure, then at most one line per
    // ACCEPT_LOG_INTERVAL carrying the count it summarises.
    let mut accept_log_at: Option<std::time::Instant> = None;
    let mut accept_suppressed = 0u64;
    while !shared.closing.load(Ordering::SeqCst) && serve_error.is_none() {
        if opts.stop.as_ref().is_some_and(|s| s.load(Ordering::SeqCst)) {
            shared.begin_closing();
            continue;
        }
        // Test seam: the loop's fatal-error exit without a real
        // listener fault. Production leaves it unset.
        if opts
            .serve_loop_fault
            .as_ref()
            .is_some_and(|fault| fault.swap(false, Ordering::SeqCst))
        {
            serve_error = Some(Error::internal("injected serve loop fault"));
            break;
        }
        // Release units of finished handlers only after their join proves
        // the OS thread is gone, so a finishing handler can never overlap
        // its replacement under Root's cap.
        crate::thread_budget::reap_finished();
        let listeners: Vec<&UnixListener> = std::iter::once(&listener)
            .chain(shared_socket.as_ref().map(|socket| &socket.listener))
            .collect();
        let mut accepted = false;
        for listener in &listeners {
            match listener.accept() {
                Ok((stream, _)) => {
                    accepted = true;
                    let shared = Arc::clone(&shared);
                    // Budget the handler: an exhausted budget drops this socket
                    // and keeps serving, instead of pushing the protected
                    // runtime past Root's thread cap and getting it killed.
                    match crate::thread_budget::spawn(move || handle_conn(shared, stream)) {
                        Ok(thread) => thread.detach(),
                        Err(_) => accept_suppressed = accept_suppressed.saturating_add(1),
                    }
                }
                // Both idle and an aborted queued connection are normal.
                Err(e)
                    if matches!(
                        e.kind(),
                        std::io::ErrorKind::WouldBlock | std::io::ErrorKind::ConnectionAborted
                    ) => {}
                // Transient pressure (fd table, kernel memory, an
                // interrupted syscall) clears on its own: retry under a
                // bounded backoff instead of ending the daemon mid-turn.
                Err(e) if serve::accept_wait::transient_accept_error(&e) => {
                    accept_backoff = (accept_backoff * 2)
                        .max(Duration::from_millis(5))
                        .min(ACCEPT_BACKOFF_MAX);
                    if accept_log_at.is_none_or(|at| at.elapsed() >= ACCEPT_LOG_INTERVAL) {
                        let note = if accept_suppressed > 0 {
                            format!(" ({accept_suppressed} similar failures not logged)")
                        } else {
                            String::new()
                        };
                        eprintln!(
                            "cadence: listener accept failed ({e}); retrying in {}ms{note}",
                            accept_backoff.as_millis()
                        );
                        accept_log_at = Some(std::time::Instant::now());
                        accept_suppressed = 0;
                    } else {
                        accept_suppressed += 1;
                    }
                    std::thread::sleep(accept_backoff);
                }
                Err(e) => {
                    serve_error = Some(e.into());
                    break;
                }
            }
        }
        if accepted {
            accept_backoff = Duration::ZERO;
            accept_log_at = None;
            accept_suppressed = 0;
        } else if serve_error.is_none() {
            if let Err(e) = serve::accept_wait::wait_for_connections(&listeners) {
                serve_error = Some(e.into());
            }
        }
    }
    #[cfg(all(target_os = "linux", target_arch = "x86_64"))]
    // A loop that ended on error never observed `closing`: set it now
    // so the watches and actors drain through the normal stop below.
    // `begin_closing` is idempotent — a clean exit keeps the facts
    // snapshot taken when its stop was requested.
    shared.begin_closing();
    // Former facts snapshot lived in `shutdown`. A test holds this
    // barrier until it has observed idle actors detach, which is the
    // interleaving that used to erase adoption facts.
    if let Some(gate) = &opts.release_shutdown_snapshot {
        gate.wait();
    }
    // `closing` is set, so the watcher exits within its 100ms sub-step
    // or at the end of the tick it is in. Joining before the actors stop
    // lets a kickoff from that last tick settle into the shutdown marker.
    if let Some(handle) = monitor_watch {
        let _ = handle.join();
    }
    if let Some(handle) = assist_request_watch {
        let _ = handle.join();
    }
    if let Some(handle) = test_watch {
        let _ = handle.join();
    }
    // CAD-1020: join the publish driver before `Shared::shutdown` — a
    // tick can be mid-send; one in-flight send costs driver-preflight +
    // up to 2 staged preflights + POST + status ≈ 5×DOOR_TIMEOUT ≈
    // 150s worst case (the reconcile sweep's 16 status reads are
    // interruptible between items via the fence/`closing` checks).
    if let Some(handle) = publish_driver {
        let _ = handle.join();
    }
    if let Some(handle) = notify_driver {
        let _ = handle.join();
    }
    // CAD-702: the heartbeat is NOT joined here — it stays the single
    // renewal poster through the flush below. Joining it before the
    // flush would leave the final WAL checkpoint and tracker commit
    // uncovered; joining it only after guarantees never zero posters.
    // CAD-719: stop the refresh worker, then join it — a rebuild already
    // mid-flight finishes against the same committed tree it started on;
    // the query-time fallback still covers a daemon that restarts stale.
    shared.wiki_index.close();
    if let Some(handle) = wiki_index_worker {
        let _ = handle.join();
    }
    if let Err(e) = shared.shutdown() {
        // The loop's error still wins — it is why the daemon is leaving.
        serve_error.get_or_insert(e);
    }
    // CAD-538: flush before exit — WAL fold + the tracker's staged
    // index — then release the lease LAST: a successor may start the
    // moment it is gone, and this process must have no writes left.
    // CAD-702: the heartbeat renewed through all of the above; only
    // now is it stopped and joined, so there is never a window with
    // zero posters (heartbeat dead, flush still running) or two (a
    // late renew racing the release and rewriting a removed lease).
    let _flushed = release_lease_tail(
        &shared,
        &hosted,
        &opts,
        lease_heartbeat,
        &socket_path,
        shared_socket,
    );
    match serve_error {
        Some(error) => Err(error),
        None => Ok(()),
    }
}

/// The shared serve-exit tail once `Shared` exists (CAD-702): flush
/// the lease's stores, stop the heartbeat poster, release the lease
/// LAST — a successor may start the moment it is gone, so this process
/// must have no writes left — then unbind the sockets. `heartbeat` is
/// the CAD-947 guard, running from just after acquire on every exit
/// path (the relaunch failure included); it is stopped and joined
/// after the flush and before the release, so no renewal can race the
/// release and rewrite a removed lease.
///
/// CAD-694 (review): the lease is released only on PROVEN flush
/// completion — the flush worker owns the WAL fold and the tracker's
/// synchronous git commit, so its `send` is the joined-completion proof
/// for every store write this tail could otherwise orphan. When the
/// budget lapses the worker may still be writing; releasing then would
/// let a successor boot into a live writer, so the hold is left to TTL
/// expiry instead — the fence then bounds any late write to our own
/// still-valid window rather than a successor's epoch.
fn release_lease_tail(
    shared: &Arc<Shared>,
    hosted: &crate::lease::Hosted,
    opts: &ServeOptions,
    mut heartbeat: Option<serve::LeaseHeartbeat>,
    socket_path: &Path,
    shared_socket: Option<serve::SharedSocket>,
) -> bool {
    let flushed = lease_flush(
        shared,
        opts.flush_budget_for_test
            .unwrap_or_else(|| flush_budget(hosted, shared.lease.as_deref())),
        opts.flush_delay_for_test.unwrap_or_default(),
        opts.flush_gate_for_test.clone(),
        opts.flush_done_for_test.clone(),
    );
    if let Some(heartbeat) = &mut heartbeat {
        heartbeat.stop();
    }
    if let Some(lease) = &shared.lease {
        if flushed {
            if let Err(e) = lease.release() {
                eprintln!("cadence: lease release failed (expiry covers it): {e}");
            }
        } else {
            eprintln!(
                "cadence: lease release withheld — the shutdown flush never completed; \
                 the lease expires by TTL instead of handing a live writer to a successor"
            );
        }
    }
    let _ = std::fs::remove_file(socket_path);
    drop(shared_socket);
    flushed
}

impl Shared {
    pub fn new(state_dir: &Path, opts: &ServeOptions) -> Result<Arc<Self>> {
        Self::new_hot(state_dir, opts, HotStart::fresh())
    }

    /// `new` with the consumed hot-restart context: the adoption
    /// candidates the marker carried plus this run's instance id.
    pub fn new_hot(state_dir: &Path, opts: &ServeOptions, hot: HotStart) -> Result<Arc<Self>> {
        // CAD-482: the seam check runs before the lease is taken or
        // the store opens — a fixture that arms on the production dir
        // or outside the temp root refuses here, before anything is
        // written. A state dir that still carries a minted token
        // re-arms: `daemon restart` spawns this process without the
        // arming env.
        let seam = crate::test_seam::arm_if_requested(
            state_dir,
            opts.test_seam || crate::test_seam::armed(state_dir),
        )?;
        // Armed-fixture provider seal: blank or missing provider
        // command overrides refuse/seal before the lease is taken or
        // the store opens — the same point `serve_with` applies it,
        // before `hot_restart_begin` could consume restart state.
        if seam.is_some() {
            opts.provider_env.isolate_for_test()?;
        }
        // CAD-538: a configured hosted lease must be held before the
        // store opens — `recover` writes at open. A daemon that cannot
        // take the lease refuses here having written nothing.
        let hosted = hosted_config(opts)?;
        let lease = crate::lease::acquire(state_dir, &hosted)?;
        let membership = public_membership::MembershipMode::capture(&hosted, &|name| {
            opts.provider_env.var(name)
        });
        let (shared, prepared) = Self::new_leased(state_dir, opts, hot, lease, seam, membership)?;
        // Ordinary construction stays back-reference free so fixtures can set
        // private fields before the Arc escapes; a protected profile installs
        // its coordinator here because no serve path is involved.
        if prepared.is_some() {
            protected_runtime::initialize(&shared, prepared)?;
        }
        Ok(shared)
    }

    /// `new_hot` over an already-resolved lease and seam — `serve`
    /// acquires both before `hot_restart_begin` so a refused daemon
    /// leaves even the marker files untouched.
    fn new_leased(
        state_dir: &Path,
        opts: &ServeOptions,
        hot: HotStart,
        lease: Option<Arc<crate::lease::LeaseCtl>>,
        seam: Option<crate::test_seam::Seam>,
        membership: public_membership::MembershipMode,
    ) -> Result<(Arc<Self>, Option<protected_runtime::PreparedProtection>)> {
        // Backstop for the armed-fixture seal applied at the entry
        // points (`new_hot` above, `serve_with`): idempotent — an
        // already-sealed env validates and writes nothing — so it
        // covers this constructor no matter which entry reached it,
        // before the env is read or stored anywhere below. Production
        // (`seam` None) never runs it.
        if seam.is_some() {
            opts.provider_env.isolate_for_test()?;
        }
        #[cfg(any(test, feature = "test-seam"))]
        let membership = opts.membership_mode_for_test.clone().unwrap_or(membership);
        let HotStart {
            instance,
            mut marker,
        } = hot;
        let daemon_id = instance.clone();
        let db_path = state_dir.join("cadence.sqlite3");
        // Validate deployment provenance before opening a writable store.
        let prepared =
            protected_runtime::prepare_profile(opts.protected_runtime_profile.as_deref())?;
        // Authorise the holder before the store opens the file
        // read-write and migrates. A direct `daemon run` whose identity
        // does not hold the lease refuses here and leaves the database
        // unchanged. `open_adopting` repeats the same check.
        // CAD-1163: the persistent execution fence is read before the
        // store opens. A malformed or unknown receipt refuses here, so a
        // portable activation in manual mode can never be bypassed.
        let execution_mode = crate::backup::portable_fence::load(state_dir)?;
        // The OCI custody profile uses the permitted coordination store, not
        // the separate sealed-store constructor. Its recovery waits for the
        // authenticated external ledger floor and checkpoint transport.
        #[cfg(all(feature = "test-seam", target_os = "linux", target_arch = "x86_64"))]
        let fixture_active = opts.credential_entry_fixture.is_some();
        #[cfg(not(all(feature = "test-seam", target_os = "linux", target_arch = "x86_64")))]
        let fixture_active = false;
        let (mut store, mut recovered) = if prepared.is_some() || fixture_active {
            Store::open_unrecovered_mode(&db_path, crate::store::OpenMode::Legacy)?
        } else if execution_mode.fenced() {
            Store::open_unrecovered(&db_path)?
        } else {
            Store::open_adopting(&db_path, marker.take())?
        };
        if let Some(lease) = &lease {
            store.install_write_fence(lease.fence());
        }
        if let Some(prepared) = prepared.as_ref() {
            let boot = protected_runtime::install_store_gate(&store, prepared)?;
            if !execution_mode.fenced() {
                if let protected_runtime::PreparedBoot::Ready { owner_epoch, .. } = boot {
                    let owner_epoch =
                        cadence_core::connection_dispatch::primitives::Revision::new(owner_epoch)
                            .map_err(|_| {
                            Error::invalid("runtime_unqualified", "owner epoch is invalid")
                        })?;
                    recovered = store.run_guarded_recover(marker.as_ref(), owner_epoch)?;
                }
            }
        }
        #[cfg(all(feature = "test-seam", target_os = "linux", target_arch = "x86_64"))]
        if let Some(fixture) = &opts.credential_entry_fixture {
            if prepared.is_some() || execution_mode.fenced() {
                return Err(Error::rejected(
                    "fixture requires an unfenced ordinary test profile",
                ));
            }
            fixture.install_store(&store)?;
            recovered = store.run_guarded_recover(
                marker.as_ref(),
                cadence_core::connection_dispatch::primitives::Revision::new(1)
                    .map_err(|_| Error::internal("invalid fixture owner epoch"))?,
            )?;
        }
        store.set_shutdown_entries_hook(opts.shutdown_entries_hook.clone())?;
        if let Some(ms) = opts.shutdown_backoff_ms_for_test {
            store.shutdown_backoff_ms = ms;
        }
        // CAD-694: persist this start's recovery outcome before any
        // later failure path can lose it — the restart verdict reads
        // the record when no per-alias event cursor could have been
        // taken (the predecessor was already dead) and for endpoints
        // the cursors never covered.
        write_recovery_record(state_dir, &daemon_id, &recovered);
        if let Some(delay) = opts.startup_delay_for_test {
            std::thread::sleep(delay);
        }
        // Same-build crash restart is allowed with no lease. A different
        // build must already hold one — `daemon start` checks before
        // spawn, and this is the backstop for a direct `daemon run`. A
        // sandbox's own state dir never needs it (CAD-310).
        if !crate::rollout::sandbox_exempt(state_dir) {
            store.enforce_running_build()?;
        }
        // `daemon start` passes the holder on argv, not the environment.
        // Drop a parent-exported copy too, so panes do not inherit it.
        std::env::remove_var("CADENCE_ROLLOUT_AS");
        store.record_running_build(crate::overview::BUILD_COMMIT)?;
        store.ingest_rollout_gate(state_dir)?;
        let provider_log_dir = state_dir.join("agents");
        std::fs::create_dir_all(&provider_log_dir)?;
        // CAD-113: slot holds persist under the state dir; restore
        // revalidates them against live processes BEFORE the socket
        // opens, so a restart never forgets or double-grants a hold.
        let slot_clock = opts
            .slot_clock
            .clone()
            .unwrap_or_else(|| Arc::new(mono_secs));
        let mut slots = Slots::new(resolve_slot_config(opts));
        slots.persist_to(state_dir.join("slots.json"));
        let boot_events = slots.restore(crate::slots::SlotClock::at(slot_clock(), epoch_secs()));
        // CAD-719: the wiki index refresh worker reads the tracker through
        // the same lease/fence the write path holds; resolved before the
        // `Arc` so `lease` can move into the struct.
        let wiki_pm_dir = pm_dir_of(&opts.provider_env)?;
        // A sandbox daemon is its own home; a stale sandbox profile is
        // refused here rather than binding the host's workspace.
        let (provider_env, upload_workspace_dir) = opts
            .provider_env
            .bind_operational_workspace(&wiki_pm_dir, state_dir)?;
        if let Some(config) = &opts.encrypted_custody {
            if config.key_file.starts_with(state_dir)
                || config.key_file.starts_with(&wiki_pm_dir)
                || config.vault_dir != state_dir.join("vault")
                || config.key_file.components().any(|c| match c {
                    std::path::Component::ParentDir | std::path::Component::CurDir => true,
                    std::path::Component::Normal(name) => matches!(
                        name.to_str(),
                        Some("backups" | "exports" | "app-records" | "workspace-apps")
                    ),
                    _ => false,
                })
            {
                return Err(Error::invalid(
                    "key_unavailable",
                    "unsafe encrypted custody placement",
                ));
            }
        }
        let wiki_pm_lease = lease.as_ref().map(|l| l.pm_lease());
        // CAD-1416: the document door is selected by the image-owned tuple
        // alone, never by the lifecycle lease. Trusted in-memory metadata wins
        // over the root-owned file, as for the other image-owned assertions.
        let hosted_business_documents = opts
            .provider_deployments
            .as_ref()
            .and_then(|metadata| metadata.hosted_business_documents());
        // Import before serving or actor recovery in a normal workspace.
        // Portable execution-disabled stores deliberately omit authority;
        // never reconstruct it from their copied tracker.
        // Settings GET does not import.
        if !execution_mode.fenced() {
            store.import_legacy_settings(&wiki_pm_dir)?;
        }
        let store = Arc::new(store);
        let provider_env = provider_env
            .with_company_master(
                opts.provider_deployments
                    .as_ref()
                    .and_then(|metadata| metadata.hosted_company_master()),
            )
            .with_settings_store(Arc::clone(&store));
        // Actors consume Store candidates at open; retain an independent
        // copy until adoption succeeds, refuses, or is skipped entirely.
        let adoptions_pending = store
            .adoption_snapshot()
            .into_iter()
            .map(|(alias, entries)| {
                (
                    alias,
                    entries
                        .into_iter()
                        .map(|entry| (entry.message_id, entry.turn_id))
                        .collect(),
                )
            })
            .collect();
        let shared = Arc::new(Self {
            store,
            changed: Notify::new(),
            assist_requests_changed: Notify::new(),
            assist_request_worker_running: AtomicBool::new(false),
            pending: Mutex::new(HashMap::new()),
            answered: Mutex::new(HashMap::new()),
            lifecycle: Mutex::new(Lifecycle::default()),
            closing: AtomicBool::new(false),
            execution_mode,
            revalidate_pause_armed: AtomicBool::new(true),
            // CAD-561: a pending update recorded by an update that is
            // still running (a restart in the middle of one) keeps the
            // fleet drained across the restart. The marker is adopted on
            // first read, proved against the live rollout lease — the
            // file alone is not authority (any same-uid process can
            // write it). The file's mtime is the update's heartbeat: a
            // marker that stopped being rewritten (an update that died)
            // goes stale in minutes and never wedges the fleet.
            draining: Mutex::new(None),
            shutdown_facts: Mutex::new(None),
            provider_log_dir,
            state_dir: state_dir.to_path_buf(),
            upload_workspace_dir,
            agent_uid: opts.agent_uid,
            #[cfg(feature = "test-seam")]
            cloud_projection_observer: opts.cloud_projection_observer.clone(),
            #[cfg(feature = "test-seam")]
            agent_thread_batch_observer: opts.agent_thread_batch_observer.clone(),
            #[cfg(feature = "test-seam")]
            wait_baseline_observer: opts.wait_baseline_observer.clone(),
            #[cfg(feature = "test-seam")]
            wait_scan_observer: opts.wait_scan_observer.clone(),
            #[cfg(any(test, feature = "test-seam"))]
            master_state_ignore_relay: opts.master_state_ignore_relay,
            #[cfg(any(test, feature = "test-seam"))]
            job_list_ignore_relay: opts.job_list_ignore_relay,
            #[cfg(any(test, feature = "test-seam"))]
            thread_read_ignore_relay: opts.thread_read_ignore_relay.clone(),
            #[cfg(any(test, feature = "test-seam"))]
            member_history_page_fault: opts.member_history_page_fault.clone(),
            #[cfg(any(test, feature = "test-seam"))]
            human_room_page_fault: opts.human_room_page_fault.clone(),
            #[cfg(any(test, feature = "test-seam"))]
            agent_reads_ignore_relay: opts.agent_reads_ignore_relay.clone(),
            #[cfg(any(test, feature = "test-seam"))]
            assist_request_sweep_observer: opts.assist_request_sweep_observer.clone(),
            #[cfg(any(test, feature = "test-seam"))]
            app_grant_forward_snapshot_hook: opts.app_grant_forward_snapshot_hook.clone(),
            #[cfg(any(test, feature = "test-seam"))]
            job_events_snapshot_hook: opts.job_events_snapshot_hook.clone(),
            #[cfg(any(test, feature = "test-seam"))]
            agent_events_selected_hook: opts.agent_events_selected_hook.clone(),
            #[cfg(any(test, feature = "test-seam"))]
            monitor_read_snapshot_hook: opts.monitor_read_snapshot_hook.clone(),
            #[cfg(any(test, feature = "test-seam"))]
            monitor_ack_writer_hook: opts.monitor_ack_writer_hook.clone(),
            #[cfg(any(test, feature = "test-seam"))]
            job_detail_snapshot_hook: opts.job_detail_snapshot_hook.clone(),
            #[cfg(any(test, feature = "test-seam"))]
            job_list_snapshot_hook: opts.job_list_snapshot_hook.clone(),
            #[cfg(any(test, feature = "test-seam"))]
            agent_list_selected_hook: opts.agent_list_selected_hook.clone(),
            #[cfg(any(test, feature = "test-seam"))]
            agent_show_selected_hook: opts.agent_show_selected_hook.clone(),
            open_attach: Mutex::new(HashMap::new()),
            loaded_skills: Mutex::new(HashMap::new()),
            adoptions_pending: Mutex::new(adoptions_pending),
            adoptions_notify: Notify::new(),
            provider_env,
            started_at: epoch_secs(),
            stall_sample_secs: Arc::clone(&opts.stall_sample_secs),
            stall_clock_offset: Arc::clone(&opts.stall_clock_offset),
            stall_tick: opts.stall_tick.unwrap_or(watch::STALL_TICK),
            instance,
            slots: Mutex::new(slots),
            slot_clock,
            agent_gc: AgentGcTimer::new(opts.agent_gc.clone()),
            memory_tidy_at: Mutex::new(None),
            memory_tidy_running: AtomicBool::new(false),
            reports_dirty: AtomicBool::new(false),
            router_every: match opts.report_router {
                None => Some(Duration::from_secs(30)),
                Some(0) => None,
                Some(secs) => Some(Duration::from_secs(secs)),
            },
            checkup_every: match opts.checkup {
                None => Some(Duration::from_secs(checkup::DEFAULT_CHECKUP_SECS)),
                Some(0) => None,
                Some(secs) => Some(Duration::from_secs(secs)),
            },
            checkup_dispatch: opts.checkup_dispatch.clone(),
            master_rev: AtomicU64::new(0),
            router_backlog: std::sync::atomic::AtomicUsize::new(0),
            escalation_lock: Mutex::new(()),
            reclaim_at: Mutex::new(None),
            perm_exec: Mutex::new(HashMap::new()),
            dispatch_lock: Mutex::new(()),
            unattended_lock: std::sync::RwLock::new(()),
            delivery_lock: Mutex::new(()),
            delivery_gh: opts
                .delivery_gh
                .clone()
                .unwrap_or_else(|| crate::delivery::resolve_gh(std::env::var_os("PATH"))),
            idea_lock: Mutex::new(()),
            wake_lock: Mutex::new(()),
            continuity_due: Mutex::new(HashMap::new()),
            member_context_delivered: Mutex::new(members_rpc::MemberContextTracker::default()),
            auto_stop: AutoStopTimer::new(opts.auto_stop.clone(), opts.auto_stop_clock.clone()),
            idle_poll: opts.idle_poll.unwrap_or(IDLE_POLL),
            recover_lock: Mutex::new(()),
            operator_auth: Mutex::new(crate::operator_auth::Auth::load(state_dir)),
            operator_clock: opts
                .operator_clock
                .clone()
                .unwrap_or_else(|| Arc::new(crate::issue::time::now_epoch)),
            board_jwks: Mutex::new(crate::board_identity::JwksCache::default()),
            membership_mode: membership,
            #[cfg(any(test, feature = "test-seam"))]
            membership_lookup_for_test: opts.membership_lookup_for_test.clone().map(|lookup| {
                Box::new(
                    move |hash: &str, sub: &str, company: &str, instance: &str| {
                        lookup(hash, sub, company, instance)
                    },
                ) as MembershipLookupForTest
            }),
            platform_custody: custody_rpc::DaemonCustody::new(
                crate::platform::Custody::open(state_dir)?,
                opts.encrypted_custody
                    .as_ref()
                    .map(|config| {
                        crate::platform::encrypted_sqlite::EncryptedVault::new(config.clone())
                            .map(Arc::new)
                    })
                    .transpose()?,
            ),
            platform_custody_lock: Box::leak(Box::new(Mutex::new(()))),
            crm_send_workers: Mutex::new(std::collections::HashSet::new()),
            image_job_workers: Mutex::new(std::collections::HashSet::new()),
            image_job_window: Duration::from_millis(if opts.image_job_window_ms == 0 {
                app_image_jobs::JOB_WINDOW_MS
            } else {
                opts.image_job_window_ms
            }),
            image_job_backoff: Duration::from_millis(if opts.image_job_backoff_ms == 0 {
                app_image_jobs::BACKOFF_MIN_MS
            } else {
                opts.image_job_backoff_ms
            }),
            crm_send_interval: Duration::from_millis(if opts.crm_send_interval_ms == 0 {
                1000
            } else {
                opts.crm_send_interval_ms
            }),
            crm_send_pending_poll: Duration::from_millis(if opts.crm_send_pending_poll_ms == 0 {
                30_000
            } else {
                opts.crm_send_pending_poll_ms
            }),
            hosted_email: opts.hosted_email.clone(),
            hosted_whatsapp: opts.hosted_whatsapp.clone(),
            smtp_internal: opts.smtp_internal.clone(),
            unsubscribe_origin: opts.unsubscribe_origin.clone(),
            #[cfg(feature = "test-seam")]
            crm_send_row_gate: opts.crm_send_row_gate.clone(),
            connection_test_resolver: Arc::new(AtomicBool::new(false)),
            connection_test_fenced: AtomicBool::new(false),
            platforms: opts.platforms.clone(),
            effect_execute_gate: opts.effect_execute_gate.clone(),
            social_publish_sender: opts.social_publish_sender.clone(),
            social_publish_driver: social_publish_driver::Driver::new(opts),
            app_social_settle_clock: opts
                .app_social_settle_clock
                .clone()
                .unwrap_or_else(|| Arc::new(WallSettleClock)),
            social_media_importer: opts.social_media_importer.clone(),
            social_media_resolver: opts.social_media_resolver.clone(),
            screen_caps: Mutex::new(HashMap::new()),
            screen_mint_rate: Mutex::new(HashMap::new()),
            tool_contexts: Mutex::new(HashMap::new()),
            screen_service_confirmations: Mutex::new(HashMap::new()),
            screen_service_csv: Mutex::new(HashSet::new()),
            app_release_lock: Mutex::new(()),
            host_runs_in_flight: Mutex::new(HashSet::new()),
            app_assistant_lock: Mutex::new(()),
            member_job_lock: std::sync::RwLock::new(()),
            app_release_claim_gate: opts.app_release_claim_gate.clone(),
            outbox_dir: opts.outbox_dir.clone(),
            smtp_test_ca: opts.smtp_test_ca_pem.clone(),
            #[cfg(any(test, feature = "test-seam"))]
            agenticos_provider_fixture_origin: opts.agenticos_provider_fixture_origin.clone(),
            #[cfg(all(target_os = "linux", target_arch = "x86_64"))]
            protected: std::sync::OnceLock::new(),
            #[cfg(all(feature = "test-seam", target_os = "linux", target_arch = "x86_64"))]
            credential_entry_fixture: opts.credential_entry_fixture.clone(),
            protected_runtime: std::sync::OnceLock::new(),
            native_model: std::sync::OnceLock::new(),
            lease,
            hosted_business_documents,
            seam,
            #[cfg(feature = "test-seam")]
            after_done_write_failure: opts.after_done_write_failure.clone(),
            #[cfg(feature = "test-seam")]
            after_done_retry_saved: opts.after_done_retry_saved.clone(),
            devin_catalog: crate::devin_catalog::CatalogCache::default(),
            wiki_index: crate::wiki::index::IndexRefresh::new(
                state_dir.to_path_buf(),
                wiki_pm_dir,
                wiki_pm_lease,
            ),
        });
        #[cfg(all(feature = "test-seam", target_os = "linux", target_arch = "x86_64"))]
        if let Some(fixture) = &opts.credential_entry_fixture {
            shared.install_protected(Some(fixture.owner()?))?;
        }
        #[cfg(test)]
        if let Some(observer) = &opts.custody_acceptance_shared {
            *observer.lock().unwrap() = Some(shared.clone());
        }
        // Holds dropped by boot-time revalidation get their release
        // events now that the store-backed emitter exists.
        shared.emit_slot_events(boot_events);
        // Cloud sessions tag themselves `cadence:<id>` so a restart can
        // see which daemon opened them. The value is an instance id,
        // not a credential, and it stays in this daemon's provider env.
        shared.provider_env.set("CADENCE_DAEMON_ID", daemon_id);
        // CAD-1163: a manual execution-disabled state dir runs no recovery
        // or replay at boot. Runner, CRM, image and nudge recovery write
        // events or relaunch effects, and in manual mode those rows stay
        // inert until the operator leaves the fence, so none of them run.
        if !shared.execution_mode.fenced() {
            // Transfer completion is durable; its cache wake is not. Recover
            // only the derived index request, never replay publication.
            if shared.store.wiki_transfer_index_recovery_needed()? {
                shared.wiki_index.kick();
            }
            // CAD-230b: a runner in flight when the last daemon stopped is
            // `unknown` and incomplete — reported, never relaunched.
            for r in crate::runner::recover(state_dir, epoch_secs()) {
                let _ = shared.store.event_public(
                    &r.requester.lane,
                    "runner_unknown",
                    json!({"runner_id": r.runner_id, "recipe": r.recipe,
                           "last_state": r.last_state, "reason": r.reason}),
                );
            }
            // CAD-786: a campaign send in flight when the last daemon
            // stopped resumes — `submitting` rows go `uncertain` (maybe
            // delivered; never resent) and a worker respawns for the
            // still-`queued` rest.
            shared.reconcile_crm_sends();
            // CAD-1315: an image job in flight when the last daemon stopped
            // replays its key and settles; no intent stays `pending`.
            shared.reconcile_image_jobs();
            // CAD-1015: a `submitting` native nudge means the daemon died
            // between the durable bind and the provider reply — it may have
            // landed, so it closes non-fencing `unknown`, never replayed.
            let _ = shared.store.orphan_submitting_nudges("crash");
        }
        // Hosted completion retries run after the socket is bound. Doing
        // them here would hold startup on each remote timeout.
        Ok((shared, prepared))
    }
}
