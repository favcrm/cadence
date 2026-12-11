//! Host build slots (CAD-113) — bounded, fair, observable cargo
//! build/test scheduling, owned by the daemon.
//!
//! Two pools share one queue: `build`/`test` requests draw on
//! `build_slots` (default 3), `suite` requests on `suite_slots`
//! (default 1) — independent, so a queued full suite never starves
//! ordinary builds. Grant order is FIFO with two modifiers:
//! `test`/`suite` requests from a configured priority lane outrank
//! everything ordinary, and a `(lane, kind)` whose requests have
//! waited continuously longer than `starve_secs` (default 900) jumps
//! to the front so priority can never starve a lane out. Seniority
//! belongs to an *unserved* wait and is carried by exactly one
//! waiter — the lane's eldest for that kind: a caller re-queueing
//! under a new request id inherits the anchor through a brief polling
//! gap, but later arrivals of a burst stamp their own arrival, so a
//! lane cannot multiply one anchor into N front-runners. Every grant
//! for that `(lane, kind)` restarts the clock — a lane can never keep
//! an old anchor alive just by keeping one more request queued.
//!
//! A slot is held by a daemon-minted token bound to (lane, pid,
//! pid-starttime): `release` must name the holding caller, and a
//! holder whose process dies or is recycled is reaped on the next
//! operation so a killed agent frees its slot. Holds are also reaped
//! past `max_hold_secs` — a caller that never releases cannot wedge a
//! pool forever. Waiting is client-side — `acquire` answers instantly
//! with granted-or-queued, and the caller polls with a stable
//! `request_id` so its place in line is sticky. A second process
//! polling the same `request_id` is a DIFFERENT caller: it queues
//! like everyone else, it never adopts another caller's hold.
//!
//! Holds persist to `<state>/slots.json` (best-effort, atomic) so a
//! daemon restart revalidates them: a hold survives restart only
//! while its recorded process still lives (pid + starttime), a dead
//! holder's slot is reaped at boot rather than silently re-granted.
//!
//! Two bindings share the pools (CAD-230). A *legacy* hold is the
//! CAD-113 shape above — a pty pane's lane, its alive-only fallback and
//! its `max_hold_secs` reap, all unchanged. A *strict* hold belongs to
//! a daemon-minted [`Enrollment`] of a managed provider process
//! ([`strict`]): it is admitted only through verified process identity,
//! is written through a fail-closed writer (a failed write leaves disk
//! and memory unchanged and blocks strict admission), and is freed only
//! by an exact release or proven death — never by revocation, expiry
//! or `max_hold_secs`, which mark it `expired_pending_reconcile`.
//! Liveness is tri-state: `alive` retains, `dead` frees, `unknown`
//! stays accounted. The first strict record upgrades `slots.json` to
//! the v2 envelope (`enrollments`, strict `holds`, `legacy_holds`);
//! until then the file keeps its v1 shape.

use std::collections::HashMap;
use std::path::PathBuf;

use serde_json::{json, Value};
use uuid::Uuid;

use crate::error::{Error, Result};

mod enrollment;
mod heartbeat;
mod lease;
mod persistence;
mod queue;
mod strict;
#[cfg(test)]
mod strict_tests;

pub use strict::{AuthState, Enrollment, Liveness, ProcFs, ProcIdentity, StrictCaller};

/// The daemon's cap on one enrollment's lifetime. Expiry refuses new
/// work (holds stay accounted); the same endpoint identity renews at
/// its next open, a new process enrolls afresh.
pub const ENROLLMENT_TTL_SECS: f64 = 86_400.0;

/// `[host]` slot configuration from pm.yaml — every key optional,
/// unset keys keep the defaults.
#[derive(Clone, Debug)]
pub struct SlotConfig {
    /// Concurrent `build`+`test` grants (default 3, minimum 1).
    pub build_slots: usize,
    /// Concurrent `suite` grants (default 1, minimum 1).
    pub suite_slots: usize,
    /// `CARGO_BUILD_JOBS` value dispatch injects (default 2).
    pub jobs_per_lane: usize,
    /// CAD-1268: combined cap on grants across ALL pools (default 2,
    /// minimum 1). Per-pool limits still apply — a grant needs both —
    /// so `build`/`test`, `suite` and `check` can never cumulatively
    /// overcommit one host beyond this budget. This registry's
    /// aggregate only; coordination across separate daemon
    /// registries is a follow-up.
    pub total_slots: usize,
    /// A `(lane, kind)` waiting continuously longer than this outranks
    /// even priority lanes (default 900) — the never-starve bound.
    pub starve_secs: u64,
    /// Lanes whose `test`/`suite` requests outrank ordinary requests
    /// (`[host] priority_lanes` — the reviewer lane, e.g. `qa-1`).
    pub priority_lanes: Vec<String>,
    /// A hold older than this is reaped (default 7200) — a caller that
    /// dies without its pid dying, or simply forgets release, cannot
    /// wedge a pool forever.
    pub max_hold_secs: u64,
    /// CAD-1021: `check` requests draw on this pool (default 2) — a
    /// pre-push gate never queues behind a full build. A `check` grant
    /// is admitted only through the recipe allowlist (see
    /// [`Slots::check_admitted`]).
    pub check_slots: usize,
    /// Memory floor for a build/test grant: `MemAvailable` must be at
    /// least this (default 4 GiB). Below it the request WAITS with
    /// reason `memory` — never refused for being low.
    pub slot_mem_min_available_bytes: u64,
    /// The same floor for the lighter `check` pool (default 2 GiB).
    pub slot_mem_min_available_check_bytes: u64,
    /// Free disk on the worktree's filesystem for any grant (default
    /// 15 GiB). Below it the request waits with reason `disk`.
    pub slot_disk_min_free_bytes: u64,
}

/// A host-resource reading the daemon injects: `(mem_available_bytes,
/// disk_free_bytes)`. `None` fields read as "unmeasurable" — a request
/// waits rather than being refused on a probe failure.
pub type ResourceProbe = fn() -> (Option<u64>, Option<u64>);

impl Default for SlotConfig {
    fn default() -> Self {
        Self {
            build_slots: 3,
            suite_slots: 1,
            jobs_per_lane: 2,
            total_slots: 2,
            starve_secs: 900,
            priority_lanes: Vec::new(),
            max_hold_secs: 7200,
            check_slots: 2,
            slot_mem_min_available_bytes: 4 * GIB,
            slot_mem_min_available_check_bytes: 2 * GIB,
            slot_disk_min_free_bytes: 15 * GIB,
        }
    }
}

const GIB: u64 = 1 << 30;

/// CAD-1021: the lane label of a caller that derives no pane and no
/// managed endpoint. The daemon alone mints it (`unregistered:<uid>`,
/// from the socket peer's kernel credentials) — it is never read from a
/// request. A registered alias is `[A-Za-z0-9_-]` only (`check_alias`),
/// so no agent can own this prefix and no label can name an agent. It
/// buys a queue position and nothing else: such a lane ranks behind
/// every registered waiter (see `Slots::rank`).
pub const UNREGISTERED_LANE_PREFIX: &str = "unregistered:";

/// Whether `lane` is a daemon-minted unregistered label.
pub fn is_unregistered_lane(lane: &str) -> bool {
    lane.starts_with(UNREGISTERED_LANE_PREFIX)
}

/// Slot kinds map to pools: `build`/`test` share `build_slots`,
/// `suite` owns `suite_slots`.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum SlotKind {
    Build,
    Test,
    Suite,
    /// CAD-1021: the light pre-push class — fmt, split-map, clippy
    /// and `check` under `CARGO_BUILD_JOBS=2`. Its own pool so a full
    /// `build`/`test` wave never starves a lane's pre-push gate.
    Check,
}

impl SlotKind {
    pub fn parse(name: &str) -> Result<Self> {
        match name {
            "build" => Ok(Self::Build),
            "test" => Ok(Self::Test),
            "suite" => Ok(Self::Suite),
            "check" => Ok(Self::Check),
            _ => Err(Error::rejected(format!(
                "Slot kind must be build, test, suite or check — got '{name}'"
            ))),
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Build => "build",
            Self::Test => "test",
            Self::Suite => "suite",
            Self::Check => "check",
        }
    }

    /// The pool this kind draws on: suite is independent, check owns
    /// its pool, and build/test share — `kind` still rides the queue
    /// for reporting.
    fn pool(self) -> Pool {
        match self {
            Self::Suite => Pool::Suite,
            Self::Check => Pool::Check,
            _ => Pool::Build,
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
#[repr(usize)]
enum Pool {
    Build = 0,
    Suite = 1,
    Check = 2,
}

impl Pool {
    fn as_str(self) -> &'static str {
        match self {
            Self::Build => "build",
            Self::Suite => "suite",
            Self::Check => "check",
        }
    }
}

/// CAD-1268: one reason string for a refused nested acquire — the
/// message names the held pool and the refused one; they may match.
fn hold_and_wait_refusal(held: Pool, waiting: Pool) -> Error {
    Error::rejected(format!(
        "A caller holding a {} slot cannot queue for {} — \
         release that hold first (hold-and-wait deadlock guard)",
        held.as_str(),
        waiting.as_str(),
    ))
}

/// The mirror refusal: the caller's queued waiter is the dependency
/// that must resolve before any new grant — or any new enqueue.
fn wait_and_hold_refusal(wanted: Pool, waiting: Pool) -> Error {
    Error::rejected(format!(
        "A caller with a queued {} slot request cannot ask for {} — \
         that queued request must resolve first (wait-then-hold deadlock guard)",
        waiting.as_str(),
        wanted.as_str(),
    ))
}

struct SlotWait {
    request_id: String,
    kind: SlotKind,
    lane: String,
    pid: u32,
    pid_start: Option<u64>,
    /// CAD-1021: why this waiter is held — `capacity` (no free slot),
    /// `memory` or `disk` (below the kind's floor). Surfaces in
    /// `build-slot status`.
    wait_reason: WaitReason,
    /// Seniority start — when this `(lane, kind)` began its current
    /// unserved wait, which may predate this request_id (a re-queued
    /// caller keeps the lane's place rather than restarting at the
    /// back). The anchor can never outlive a serve: `grant` clears
    /// the record, so waiters enqueued later stamp fresh.
    queued_at: f64,
    /// Last time this request polled — a caller that stops polling is
    /// abandoned and reaped after `WAITER_TTL_SECS`, so a fast-failed
    /// or timed-out CLI never jams the queue behind a dead lane's pid.
    last_poll: f64,
    /// A strict waiter's enrollment binding — revalidated on every
    /// reap pass, before any ranking. `None` for legacy waiters.
    strict: Option<StrictBind>,
}

/// What ties a strict waiter or hold to its enrollment: the enrollment
/// and owner generation it was admitted under, and the exact holder
/// process (the claimed pid, verified on the caller's chain).
#[derive(Clone, Debug)]
struct StrictBind {
    enrollment_id: String,
    owner_generation: String,
    holder: ProcIdentity,
    /// Last observed holder liveness — status only, never persisted.
    liveness: Liveness,
    /// CAD-230b: the holder is exactly the process that execs the
    /// command — `build-slot run` itself (the requesting peer, never an
    /// ancestor) or a daemon-launched runner. Exec keeps the pid and
    /// starttime, so the hold names the running build and ends with it.
    exec_bound: bool,
}

#[derive(Clone)]
struct SlotHold {
    /// Daemon-minted grant token — never the caller's request_id.
    token: String,
    /// The acquire request that minted this hold: a re-poll with the
    /// same full identity returns this token (idempotent grant).
    request_id: String,
    kind: SlotKind,
    lane: String,
    pid: u32,
    /// `/proc/<pid>/stat` starttime at grant — a recycled pid is a
    /// different process and does not keep the hold.
    pid_start: Option<u64>,
    /// Monotonic grant instant — ages, expiry and ordering.
    acquired_at: f64,
    /// Wall-clock grant instant — persisted so a restart can restore
    /// the hold's age against the new clock epoch.
    acquired_epoch: f64,
    /// `Some` for a strict hold (CAD-230); `None` is the legacy
    /// binding with its unchanged alive-only and max-hold rules.
    strict: Option<StrictBind>,
}

impl SlotHold {
    fn enrollment_id(&self) -> Option<&str> {
        self.strict.as_ref().map(|b| b.enrollment_id.as_str())
    }

    /// The legacy persisted row — the v1 shape, `legacy_holds` in v2.
    fn legacy_json(&self) -> Value {
        json!({
            "token": self.token, "request_id": self.request_id,
            "kind": self.kind.as_str(), "lane": self.lane,
            "pid": self.pid, "pid_start": self.pid_start,
            "acquired_epoch": self.acquired_epoch,
        })
    }
}

/// Why strict admission is unavailable. `preserve_file` means the
/// state file itself was rejected — it is retained as evidence and
/// nothing overwrites it; a failed strict write leaves the last good
/// file and lets legacy best-effort writes continue.
#[derive(Clone, Debug)]
struct Blocked {
    reason: String,
    preserve_file: bool,
}

/// One event the caller should emit — `(alias, kind, payload)`; the
/// daemon routes them through `store.event_public`.
pub type SlotEvent = (String, &'static str, Value);

/// The two clocks a mutating call runs against: `mono` drives ages,
/// expiry and ordering (NTP-proof); `wall` rides the persist file so
/// a restart can restore hold age.
#[derive(Clone, Copy)]
pub struct SlotClock {
    pub mono: f64,
    pub wall: f64,
}

impl SlotClock {
    pub fn at(mono: f64, wall: f64) -> Self {
        Self { mono, wall }
    }
}

/// Compact wait age for status lines: `45s`, `4m12s`, `1h03m`.
pub fn fmt_wait(secs: f64) -> String {
    let s = secs.max(0.0) as u64;
    if s < 60 {
        format!("{s}s")
    } else if s < 3600 {
        format!("{}m{:02}s", s / 60, s % 60)
    } else {
        format!("{}h{:02}m", s / 3600, (s % 3600) / 60)
    }
}

/// `kill(pid, 0)`: ESRCH is dead, EPERM/alive both mean present.
fn pid_alive(pid: u32) -> bool {
    if pid == 0 {
        return false;
    }
    match crate::fd_fs::signal_pid(pid as i32, 0) {
        Ok(()) => true,
        Err(err) => err.raw_os_error() == Some(libc::EPERM),
    }
}

/// `/proc/<pid>/stat` field 22 — process start time (jiffies since
/// boot). Two pids with the same number but different starttimes are
/// different processes: this is the recycling check.
fn pid_start(pid: u32) -> Option<u64> {
    let stat = std::fs::read_to_string(format!("/proc/{pid}/stat")).ok()?;
    // comm (field 2) may contain spaces and parens — split after the
    // last ')'. Field 3 (state) is then index 0, so field 22 is 19.
    let after = stat.rsplit(')').next()?;
    after.split_whitespace().nth(19)?.parse().ok()
}

/// Liveness + identity: alive, and — when a starttime was captured —
/// still the same boot-time process. An unreadable starttime on
/// either side weakens the check to alive-only rather than reaping a
/// live process on a /proc hiccup — but never silently: a live pid
/// whose starttime cannot be compared degrades the recycling check,
/// so it is surfaced once per process.
fn pid_matches(pid: u32, recorded: Option<u64>) -> bool {
    if !pid_alive(pid) {
        return false;
    }
    match (recorded, pid_start(pid)) {
        (Some(recorded), Some(current)) => recorded == current,
        _ => {
            static WARNED: std::sync::Once = std::sync::Once::new();
            WARNED.call_once(|| {
                eprintln!(
                    "slots: pid starttime unavailable — recycled-pid \
                     detection is degraded (alive-only) until /proc reads work"
                );
            });
            true
        }
    }
}

/// A waiter that has not re-polled within this window is abandoned —
/// ~120× the CLI's 250ms poll cadence, generous under load.
const WAITER_TTL_SECS: f64 = 30.0;

/// The queue is a list, not a stream — bound it so a flood of
/// request_ids cannot grow memory without limit. Reaped stale
/// entries keep real queues far below this.
const MAX_WAITERS: usize = 128;

/// One lane's share of the queue — without it a single lane could
/// fill `MAX_WAITERS` and deny everyone else a place. A lane running
/// more than this many distinct slot requests at once is already
/// abusive (each should be one cargo invocation).
const MAX_WAITERS_PER_LANE: usize = 32;

/// A hold `reap_dead` just dropped — `release` answers these softly
/// (`released:false` + the reap reason) instead of calling them
/// unknown tokens — to the hold's own lane only, so a foreign caller
/// can't probe whether a token ever existed.
#[derive(Clone)]
struct Reaped {
    token: String,
    lane: String,
    kind: SlotKind,
    reason: &'static str,
}

/// One `(lane, kind)` wait episode: `anchor` is the stamp the lane's
/// eldest unserved waiter carries; `seen` is the last time the lane's
/// queue for that kind held a waiter — once it has stayed empty for
/// `WAITER_TTL_SECS` the episode ended and the next request anchors
/// fresh.
#[derive(Clone, Copy)]
struct Seniority {
    anchor: f64,
    seen: f64,
}

/// The unrevoked agent-owned enrollments at one instant: `(id, owner)`.
/// See [`Slots::enrollment_snapshot`].
#[derive(Clone, Debug, Default)]
pub struct EnrollmentSnapshot {
    members: Vec<(String, String)>,
}

impl EnrollmentSnapshot {
    /// The owners whose rows must be read — sorted, once each.
    pub fn owners(&self) -> Vec<String> {
        let mut owners: Vec<String> = self.members.iter().map(|(_, o)| o.clone()).collect();
        owners.sort();
        owners.dedup();
        owners
    }
}

/// The slot registry. In-memory for queue state (waiters re-poll
/// after a restart), persisted for holds: `persist_path` is written
/// on every hold change so a daemon restart can revalidate them
/// instead of forgetting (fail-open) or duplicating grants.
#[derive(Default)]
pub struct Slots {
    pub config: SlotConfig,
    waiting: Vec<SlotWait>,
    held: Vec<SlotHold>,
    /// Unserved-wait episode per `(lane, kind)` — the starvation
    /// clock that survives a caller re-queuing under a new
    /// request_id but NEVER a grant: `grant` removes the record, so
    /// the anchor can only be as old as the lane's current
    /// post-serve wait. Only the lane's eldest waiter of a kind ever
    /// inherits it — later arrivals stamp their own arrival.
    seniority: HashMap<(String, SlotKind), Seniority>,
    persist_path: Option<PathBuf>,
    /// Strict enrollments (CAD-230) — persisted with the holds.
    enrollments: Vec<Enrollment>,
    /// Where strict identity is read — `/proc`, a fixture in tests.
    proc: ProcFs,
    /// The only uid a strict root, worker, holder or peer may run as.
    daemon_uid: u32,
    /// `Some` once strict admission is unavailable — a rejected state
    /// file or a failed strict write. Legacy callers are unaffected.
    blocked: Option<Blocked>,
    /// The persisted file is the v2 envelope: set by loading one or by
    /// the first strict write, never cleared — a legacy write never
    /// downgrades it or drops a strict record.
    v2: bool,
    /// Bumped on every v2 write — the envelope's `state_generation`.
    state_generation: u64,
    /// Strict holds the daemon's own watcher freed between slot calls
    /// (CAD-230b) — bounded, so a holder's later `release` still gets
    /// the soft `released:false` answer a same-call reap would give.
    recent_reaped: Vec<Reaped>,
    /// CAD-1021: how the daemon reads host memory/disk before a grant.
    /// `None` uses the live probe (`/proc/meminfo` + statvfs of the
    /// state dir); tests inject a fixture. A probe returning `None`
    /// for a resource means "unmeasurable" — a request waits, never
    /// refuses, on an unreadable probe.
    resources: Option<ResourceProbe>,
    /// The state dir the disk floor probes — set by `persist_to` (the
    /// daemon's slots.json lives under it, so it shares the daemon's
    /// filesystem).
    disk_probe_path: Option<PathBuf>,
}

/// Why a grant is held up — a `wait_reason` on the acquire answer and
/// the status queue. `capacity` is the ordinary "no free slot" case;
/// `memory`/`disk` are the resource floors.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum WaitReason {
    Capacity,
    Memory,
    Disk,
}

impl WaitReason {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Capacity => "capacity",
            Self::Memory => "memory",
            Self::Disk => "disk",
        }
    }
}

/// How many watcher-reaped holds `release` remembers for its soft answer.
const RECENT_REAPED: usize = 64;

impl Slots {
    pub fn new(config: SlotConfig) -> Self {
        Self {
            config,
            daemon_uid: crate::fd_fs::geteuid(),
            ..Default::default()
        }
    }

    /// Inject a resource probe (tests); `None` restores the live probe.
    #[cfg(any(test, all(debug_assertions, feature = "test-seam")))]
    #[cfg_attr(not(test), doc(hidden))]
    pub fn use_resources(&mut self, probe: Option<ResourceProbe>) {
        self.resources = probe;
    }

    /// The resource floor that would hold a grant of `kind`: `Some`
    /// reason when below floor (or unmeasurable), `None` when a grant
    /// is resource-safe. Never refuses — the caller waits.
    fn resource_floor(&self, kind: SlotKind) -> Option<WaitReason> {
        let (mem_min, disk_min) = (
            match kind {
                SlotKind::Check => self.config.slot_mem_min_available_check_bytes,
                _ => self.config.slot_mem_min_available_bytes,
            },
            self.config.slot_disk_min_free_bytes,
        );
        let (mem, disk) = match self.resources {
            Some(p) => p(),
            None => crate::slots::probe::live(self.disk_probe_path.as_deref()),
        };
        // Unreadable does not gate: a probe we cannot read proves
        // nothing either way, and a floor is protective, not
        // authoritative — a host whose meminfo/statvfs fails must
        // still build (the wait would never clear).
        if let Some(m) = mem {
            if m < mem_min {
                return Some(WaitReason::Memory);
            }
        }
        if let Some(d) = disk {
            if d < disk_min {
                return Some(WaitReason::Disk);
            }
        }
        None
    }

    fn capacity(&self, pool: Pool) -> usize {
        match pool {
            Pool::Build => self.config.build_slots.max(1),
            Pool::Suite => self.config.suite_slots.max(1),
            Pool::Check => self.config.check_slots.max(1),
        }
    }

    fn held_in(&self, pool: Pool) -> usize {
        self.held.iter().filter(|h| h.kind.pool() == pool).count()
    }

    /// CAD-1268: the aggregate cap — combined grants across every
    /// pool. `0` clamps to 1, matching the per-pool capacities.
    fn total_capacity(&self) -> usize {
        self.config.total_slots.max(1)
    }

    /// Grants admitted need `held_total() < total_capacity()` AND the
    /// per-pool room — both are checked together at the probe and the
    /// real grant.
    fn held_total(&self) -> usize {
        self.held.len()
    }

    /// Whether a request for `kind` could be served right now: its
    /// pool has free capacity, the aggregate has room and its kind's
    /// resource floors hold. Shared by the probe, the real grant and
    /// cross-pool ranking so eligibility reads identically
    /// everywhere.
    fn grantable(&self, kind: SlotKind, resource: Option<WaitReason>) -> bool {
        resource.is_none()
            && self.held_in(kind.pool()) < self.capacity(kind.pool())
            && self.held_total() < self.total_capacity()
    }
}

/// Runners (CAD-230b) — daemon-launched processes that hold one strict,
/// exec-bound slot for their whole life. Only the daemon enrolls,
/// queues, grants and ends them; nothing here takes a caller's word.
impl Slots {
    /// The lane a strict caller may launch a runner for: its
    /// enrollment must be an active managed endpoint's. A runner's own
    /// process tree never launches another runner.
    pub fn launch_lane(&self, caller: &StrictCaller, now: f64) -> Result<String> {
        if let Some(b) = &self.blocked {
            return Err(strict_unavailable(&b.reason));
        }
        let e = self
            .enrollments
            .iter()
            .find(|e| e.id == caller.enrollment_id)
            .ok_or_else(|| Error::rejected("Launch caller's enrollment is gone"))?;
        if let Some(runner) = &e.runner {
            return Err(runner_tree_refused(runner));
        }
        if e.auth != AuthState::Active || now >= e.expires_at {
            return Err(Error::rejected(format!(
                "Enrollment {} is not active — a revoked or expired managed \
                 endpoint launches no runner",
                e.id
            )));
        }
        Ok(e.owner_actor.clone())
    }

    /// Enroll the process the daemon just spawned for runner
    /// `runner_id`: root = worker = that exact process (pid, starttime,
    /// uid as `/proc` reads it now), accounted to `lane`, its owner
    /// generation binding the launch-intent `digest` to the runner id.
    /// Refuses what [`Self::enroll`] refuses, a process that is already
    /// enrolled, and a runner id already in use.
    pub fn enroll_runner(
        &mut self,
        lane: &str,
        runner_id: &str,
        digest: &str,
        pid: u32,
        clk: SlotClock,
    ) -> Result<(String, ProcIdentity, Vec<SlotEvent>)> {
        self.heal_write_latch()?;
        if pid <= 1 || pid == std::process::id() {
            return Err(Error::rejected(format!(
                "pid {pid} cannot be a runner root — the daemon never enrolls \
                 itself or init"
            )));
        }
        let root = self
            .proc
            .identity(pid)
            .map_err(|why| Error::rejected(format!("cannot enroll runner pid {pid}: {why}")))?;
        if root.uid != self.daemon_uid {
            return Err(Error::rejected(format!(
                "cannot enroll runner pid {pid}: it runs as uid {} — not the daemon's uid {}",
                root.uid, self.daemon_uid
            )));
        }
        if let Some(e) = self
            .enrollments
            .iter()
            .find(|e| e.root == root || e.runner.as_deref() == Some(runner_id))
        {
            return Err(Error::rejected(format!(
                "cannot enroll runner {runner_id} (pid {pid}): already enrolled as {}",
                e.id
            )));
        }
        let id = format!("enr-{}", Uuid::new_v4().simple());
        let mut next = self.enrollments.clone();
        next.push(Enrollment {
            id: id.clone(),
            owner_actor: lane.to_string(),
            owner_generation: format!("runner:{runner_id}:{digest}"),
            runner: Some(runner_id.to_string()),
            root,
            worker: root,
            issued_epoch: clk.wall,
            expires_epoch: clk.wall + ENROLLMENT_TTL_SECS,
            expires_at: clk.mono + ENROLLMENT_TTL_SECS,
            auth: AuthState::Active,
        });
        self.commit(next, self.held.clone())?;
        let event = (
            lane.to_string(),
            "slot_runner_enrolled",
            json!({"enrollment_id": id, "runner_id": runner_id, "root_pid": pid}),
        );
        Ok((id, root, vec![event]))
    }

    /// One queue poll for runner enrollment `enrollment_id`: a strict,
    /// exec-bound request for its exact root process under the
    /// runner's lane, `request_id` = the runner id. The root must still
    /// be the enrolled process (pid AND starttime) — a recycled pid is
    /// refused, never queued or granted.
    pub fn acquire_runner(
        &mut self,
        enrollment_id: &str,
        kind: SlotKind,
        clk: SlotClock,
    ) -> Result<(Value, Vec<SlotEvent>)> {
        self.heal_write_latch()?;
        let e = self
            .enrollments
            .iter()
            .find(|e| e.id == enrollment_id)
            .ok_or_else(|| Error::rejected("Runner enrollment is gone"))?;
        let Some(runner_id) = e.runner.clone() else {
            return Err(Error::rejected(format!(
                "Enrollment {enrollment_id} is not a runner's"
            )));
        };
        if e.auth != AuthState::Active || clk.mono >= e.expires_at {
            return Err(Error::rejected(format!(
                "Runner enrollment {enrollment_id} is no longer active"
            )));
        }
        let (lane, owner_generation, root) =
            (e.owner_actor.clone(), e.owner_generation.clone(), e.root);
        let holder = self
            .proc
            .identity(root.pid)
            .map_err(|why| Error::rejected(format!("runner pid {}: {why}", root.pid)))?;
        if holder != root {
            return Err(Error::rejected(format!(
                "runner pid {} is no longer the enrolled process",
                root.pid
            )));
        }
        self.acquire_as(
            kind,
            &lane,
            root.pid,
            &runner_id,
            false,
            clk,
            Some(StrictBind {
                enrollment_id: enrollment_id.to_string(),
                owner_generation,
                holder,
                liveness: Liveness::Alive,
                exec_bound: true,
            }),
        )
    }

    /// The runner ended — its process exited and was reaped by the
    /// daemon, or never started. Frees its hold only through the
    /// tri-state rule (the holder must read `dead`), drops its waiter,
    /// and revokes the enrollment, which [`Self::commit`] prunes once
    /// nothing holds under it.
    pub fn end_runner(&mut self, enrollment_id: &str, reason: &str, now: f64) -> Vec<SlotEvent> {
        let mut events = self.reap_strict_holds(now);
        self.waiting
            .retain(|w| w.strict.as_ref().map(|b| b.enrollment_id.as_str()) != Some(enrollment_id));
        let reason = reason.to_string();
        events.extend(self.revoke_where(|e| e.id == enrollment_id, |_| reason.clone()));
        events
    }
}

/// A slot call from inside a daemon-launched runner's ATTACHED process
/// tree (its verified ancestry reaches the runner's enrolled root). A
/// descendant that detaches and scrubs `CADENCE_RUNNER_ID` leaves that
/// tree and can pass operator proof instead — the known residual,
/// closed by the daemon child-subreaper follow-up (CAD-308).
fn runner_tree_refused(runner: &str) -> Error {
    Error::rejected(format!(
        "This process runs under daemon-launched runner {runner}, which already \
         holds its slot — a recipe must not nest build-slot acquire/run/release \
         or launch; its hold ends when the runner exits"
    ))
}

/// An exec-bound request claiming anything but the connection peer.
pub fn exec_not_peer(pid: u32) -> Error {
    Error::rejected(format!(
        "An exec-bound hold names the requesting process itself — pid {pid} is \
         not the connection peer (`build-slot run` binds its own pid, then execs)"
    ))
}

fn strict_unavailable(reason: &str) -> Error {
    Error::rejected(format!(
        "Strict build-slot admission is unavailable — {reason}"
    ))
}

/// Borrowed acquire inputs — `grant`/`find_hold` take them as one
/// argument.
struct SlotReq<'a> {
    kind: SlotKind,
    lane: &'a str,
    pid: u32,
    request_id: &'a str,
    strict: Option<StrictBind>,
}

impl SlotReq<'_> {
    fn enrollment_id(&self) -> Option<&str> {
        self.strict.as_ref().map(|b| b.enrollment_id.as_str())
    }

    /// The holder's starttime — read from `/proc` for a legacy caller,
    /// the verified identity for a strict one.
    fn pid_start(&self) -> Option<u64> {
        match &self.strict {
            Some(b) => Some(b.holder.starttime),
            None => pid_start(self.pid),
        }
    }
}

/// The caller identity a status read runs as — connection-derived by
/// the daemon, never asserted (CAD-113): `lane` is the registered
/// pane the socket peer descends from and `pids` is every pid the
/// caller may claim as a hold owner — the peer plus its /proc
/// ancestors. A hold's token is visible only to its owner: same lane
/// AND the hold's pid on the caller's own chain, so a lane-mate in a
/// different process still cannot see it.
#[derive(Clone, Copy)]
pub struct SlotCaller<'a> {
    pub lane: &'a str,
    pub pids: &'a [u32],
}

/// Resolve the caller's slot lane the same way everywhere:
/// `$CADENCE_ALIAS`, else `$USER`, else `unknown`.
pub fn default_lane() -> String {
    std::env::var("CADENCE_ALIAS")
        .ok()
        .or_else(|| std::env::var("USER").ok())
        .unwrap_or_else(|| "unknown".to_string())
}

/// CAD-1021: the live host resource reading — `MemAvailable` from
/// `/proc/meminfo` and free bytes on `path`'s filesystem via statvfs.
/// Each field is `Option` so an unreadable probe is "unmeasurable"
/// (the floor treats it as not-gating), never a refused admission.
mod probe {
    use std::ffi::CString;
    use std::os::unix::ffi::OsStrExt;
    use std::path::Path;

    fn meminfo_available() -> Option<u64> {
        let text = std::fs::read_to_string("/proc/meminfo").ok()?;
        for line in text.lines() {
            let (key, rest) = line.split_once(':')?;
            if key.trim() == "MemAvailable" {
                let kb: u64 = rest.split_whitespace().next()?.parse().ok()?;
                return Some(kb.saturating_mul(1024));
            }
        }
        None
    }

    fn fs_free(path: &Path) -> Option<u64> {
        let c_path = CString::new(path.as_os_str().as_bytes()).ok()?;
        let mut st = unsafe { std::mem::zeroed::<libc::statvfs>() };
        if unsafe { libc::statvfs(c_path.as_ptr(), &mut st) } != 0 {
            return None;
        }
        #[allow(clippy::useless_conversion)]
        Some(u64::from(st.f_bavail).saturating_mul(u64::from(st.f_frsize)))
    }

    /// `(mem_available, disk_free)` — the daemon probes the state dir's
    /// filesystem (where slots.json lives, so it shares its device).
    pub(super) fn live(disk_path: Option<&Path>) -> (Option<u64>, Option<u64>) {
        (meminfo_available(), disk_path.and_then(fs_free))
    }
}

#[cfg(test)]
mod tests;
