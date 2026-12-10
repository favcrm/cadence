use super::*;

/// These tests exercise the per-pool machinery in isolation, so
/// they opt out of CAD-1268's aggregate cap explicitly. Tests for
/// the shared budget itself build their own `SlotConfig` below.
fn slots(build: usize, suite: usize, starve: u64, priority: &[&str]) -> Slots {
    Slots::new(SlotConfig {
        build_slots: build,
        suite_slots: suite,
        starve_secs: starve,
        priority_lanes: priority.iter().map(|s| s.to_string()).collect(),
        total_slots: 64,
        ..Default::default()
    })
}

/// The test process's own pid — alive for the whole test.
fn me() -> u32 {
    std::process::id()
}

/// A `status` caller owning exactly `pids` — the derived identity
/// the daemon hands down.
fn sc<'a>(lane: &'a str, pids: &'a [u32]) -> SlotCaller<'a> {
    SlotCaller { lane, pids }
}

fn acquire(s: &mut Slots, kind: SlotKind, lane: &str, req: &str, now: f64) -> Value {
    s.acquire(
        kind,
        lane,
        me(),
        req,
        false,
        SlotClock::at(now, 1_000_000.0),
    )
    .unwrap()
    .0
}

fn acquire_pid(s: &mut Slots, kind: SlotKind, lane: &str, pid: u32, req: &str, now: f64) -> Value {
    s.acquire(kind, lane, pid, req, false, SlotClock::at(now, 1_000_000.0))
        .unwrap()
        .0
}

fn probe(s: &mut Slots, kind: SlotKind, lane: &str, req: &str, now: f64) -> Value {
    s.acquire(kind, lane, me(), req, true, SlotClock::at(now, 1_000_000.0))
        .unwrap()
        .0
}

fn release(s: &mut Slots, token: &str, lane: &str, now: f64) -> Value {
    s.release(token, lane, me(), now).unwrap().0
}

/// Release the first hold — the token is copied out before the
/// mutable borrow starts.
fn release_first(s: &mut Slots, lane: &str, now: f64) -> Value {
    let token = s.held[0].token.clone();
    release(s, &token, lane, now)
}

/// Release the current hold whichever lane owns it — the
/// contention tests hand the slot between lanes. The release
/// names the hold's recorded lane AND pid: requester children
/// own these holds, so `me()` would be a foreign caller.
fn release_any(s: &mut Slots, now: f64) -> Value {
    let h = &s.held[0];
    let (token, lane, pid) = (h.token.clone(), h.lane.clone(), h.pid);
    s.release(&token, &lane, pid, now).unwrap().0
}

/// A real child pid distinct from the test process — killed on drop.
struct Child(std::process::Child);
impl Child {
    fn spawn() -> Self {
        Self(
            std::process::Command::new("sleep")
                .arg("600")
                .spawn()
                .unwrap(),
        )
    }
    fn pid(&self) -> u32 {
        self.0.id()
    }
    fn reap(mut self) {
        self.0.kill().unwrap();
        self.0.wait().unwrap();
    }
}
impl Drop for Child {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

#[test]
fn fifo_within_a_pool() {
    let mut s = slots(1, 1, 900, &[]);
    let a = acquire(&mut s, SlotKind::Build, "dev-1", "r1", 100.0);
    assert_eq!(a["granted"], true);
    let t1 = a["token"].as_str().unwrap().to_string();
    assert!(t1.starts_with("slot-"), "daemon mints the token: {t1}");
    let b = acquire(&mut s, SlotKind::Build, "dev-2", "r2", 100.0);
    assert_eq!(b["granted"], false);
    release(&mut s, &t1, "dev-1", 110.0);
    let b = acquire(&mut s, SlotKind::Build, "dev-2", "r2", 110.0);
    assert_eq!(b["granted"], true);
    // Re-poll is idempotent — the same minted token back.
    let again = acquire(&mut s, SlotKind::Build, "dev-2", "r2", 111.0);
    assert_eq!(again["token"], b["token"]);
}

/// BLOCKER: two callers sharing a request_id — the second queues,
/// it never adopts the first's hold.
#[test]
fn duplicate_request_id_from_another_pid_queues() {
    let mut s = slots(1, 1, 900, &[]);
    let other = Child::spawn();
    let a = acquire_pid(&mut s, SlotKind::Build, "dev-1", other.pid(), "r1", 0.0);
    assert_eq!(a["granted"], true);
    // Same request_id, different pid — a different caller: queued.
    let b = acquire(&mut s, SlotKind::Build, "dev-1", "r1", 0.0);
    assert_eq!(b["granted"], false, "must not adopt another caller's hold");
    assert_eq!(b["position"], 1);
    // A second request identity while the first still queues is
    // refused outright — one caller, one queued request — even
    // under the SAME request_id with a different kind.
    let err = s
        .acquire(
            SlotKind::Test,
            "dev-1",
            me(),
            "r1",
            false,
            SlotClock::at(0.0, 0.0),
        )
        .unwrap_err();
    assert!(err.to_string().contains("deadlock guard"), "{err}");
    // A same-identity re-poll still adopts its own hold.
    let a2 = acquire_pid(&mut s, SlotKind::Build, "dev-1", other.pid(), "r1", 0.0);
    assert_eq!(a2["token"], a["token"]);
    other.reap();
}

/// BLOCKER: release must come from the holding (lane, pid) — a
/// foreign token is a named refusal, not a free pass.
#[test]
fn release_foreign_token_is_rejected() {
    let mut s = slots(1, 1, 900, &[]);
    let other = Child::spawn();
    let a = acquire_pid(&mut s, SlotKind::Build, "dev-1", other.pid(), "r1", 0.0);
    let token = a["token"].as_str().unwrap().to_string();
    // Wrong pid — even the right lane cannot release.
    let err = s.release(&token, "dev-1", me(), 0.0).unwrap_err();
    assert!(err.to_string().contains("another caller"), "{err}");
    // Wrong lane AND wrong pid — still refused.
    let err = s.release(&token, "dev-2", me(), 0.0).unwrap_err();
    assert!(err.to_string().contains("another caller"), "{err}");
    // The hold survives the failed releases.
    assert_eq!(
        s.status(sc("dev-1", &[other.pid()]), 0.0).0["pools"]["build"]["held"]
            .as_array()
            .unwrap()
            .len(),
        1
    );
    // The true caller releases normally.
    let ok = s.release(&token, "dev-1", other.pid(), 0.0).unwrap();
    assert_eq!(ok.0["released"], true);
    other.reap();
}

/// A dead holder is reaped by the next operation — and a release
/// racing that reap answers softly: the daemon already took the
/// slot back, so `released:false` + the reap reason instead of a
/// hard error a `trap`-style cleanup would trip on.
#[test]
fn reap_racing_release_is_deterministic() {
    let mut s = slots(1, 1, 900, &[]);
    let mut child = std::process::Command::new("sleep")
        .arg("600")
        .spawn()
        .unwrap();
    let pid = child.id();
    let a = acquire_pid(&mut s, SlotKind::Build, "dev-1", pid, "r1", 0.0);
    let token = a["token"].as_str().unwrap().to_string();
    child.kill().unwrap();
    child.wait().unwrap();
    // The release's own reap pass wins: the token is already gone
    // by the time the lookup runs — and the reply says so.
    let (r, events) = s.release(&token, "dev-1", pid, 1.0).unwrap();
    assert_eq!(r["released"], false);
    assert_eq!(r["reason"], "holder died");
    assert!(events.iter().any(|e| e.1 == "slot_released"
        && e.2["reason"] == "holder died"
        && e.2.get("token").is_none()));
    // A token that was never granted is still a hard rejection.
    let err = s
        .release("slot-never-granted", "dev-1", pid, 1.0)
        .unwrap_err();
    assert!(err.to_string().contains("Unknown slot token"), "{err}");
    // The reap emitted slot_released with the cause.
    let (status, _) = s.status(sc("dev-1", &[pid]), 2.0);
    assert!(status["pools"]["build"]["held"]
        .as_array()
        .unwrap()
        .is_empty());
}

/// pid starttime: a live pid whose recorded start differs is a
/// recycled process — the hold does not survive it.
#[test]
fn recycled_pid_does_not_keep_the_hold() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("slots.json");
    // A persisted hold on THIS pid but a bogus starttime — as if
    // the pid were recycled after the daemon wrote the file.
    let bogus = pid_start(me()).unwrap_or(0).wrapping_add(1);
    std::fs::write(
        &path,
        json!({"version": 1, "holds": [
            {"token": "slot-old", "request_id": "r1", "kind": "build",
             "lane": "dev-1", "pid": me(), "pid_start": bogus,
             "acquired_epoch": 900.0},
            {"token": "slot-live", "request_id": "r2", "kind": "build",
             "lane": "dev-2", "pid": me(), "pid_start": pid_start(me()),
             "acquired_epoch": 900.0},
            {"token": "slot-dead", "request_id": "r3", "kind": "build",
             "lane": "dev-3", "pid": 4_000_000, "pid_start": 1,
             "acquired_epoch": 900.0},
        ], "seniority": []})
        .to_string(),
    )
    .unwrap();
    let mut s = slots(3, 1, 900, &[]);
    s.persist_to(path.clone());
    let events = s.restore(SlotClock::at(10.0, 1000.0));
    assert_eq!(s.held.len(), 1);
    assert_eq!(s.held[0].token, "slot-live");
    // Its age carries across the clock epoch change: acquired at
    // wall 900, now wall 1000 → 100s held.
    assert_eq!(s.held[0].acquired_at, 10.0 - 100.0);
    let reasons: Vec<String> = events
        .iter()
        .map(|(_, _, p)| p["reason"].as_str().unwrap().to_string())
        .collect();
    assert!(reasons.contains(&"pid recycled".to_string()), "{reasons:?}");
    assert!(reasons.contains(&"holder died".to_string()), "{reasons:?}");
    // The canonical rewrite dropped the dead entries from disk.
    let on_disk: Value = serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
    assert_eq!(on_disk["holds"].as_array().unwrap().len(), 1);
}

/// Mono vs wall: a wall-clock jump must not age or freeze waits —
/// every age derives from the monotonic `now`.
#[test]
fn clock_jump_does_not_touch_wait_ages() {
    let mut s = slots(1, 1, 900, &[]);
    acquire(&mut s, SlotKind::Build, "dev-1", "h1", 10.0);
    acquire(&mut s, SlotKind::Build, "dev-2", "w1", 10.0);
    // Wall jumps backwards an hour between polls — wait_secs still
    // reports the 10s of monotonic time that actually passed.
    let q = s
        .acquire(
            SlotKind::Build,
            "dev-2",
            me(),
            "w1",
            false,
            SlotClock::at(20.0, -1_000_000.0),
        )
        .unwrap()
        .0;
    assert_eq!(q["wait_secs"], 10.0);
}

/// The episode anchor is carried by ONE waiter — the lane's
/// eldest unserved request of that kind. Later arrivals of a
/// burst stamp their own arrival, so a lane cannot multiply a
/// stale anchor into a queue of front-runners; the anchor
/// survives a brief polling gap (a requeue under a new
/// request_id keeps the lane's place) but dies with the first
/// serve for that `(lane, kind)`.
#[test]
fn only_the_eldest_waiter_inherits_the_anchor() {
    let mut s = slots(1, 1, 60, &[]);
    acquire(&mut s, SlotKind::Build, "dev-1", "h1", 0.0);
    // dev-2 waits on build from t=0 — its eldest waiter w1
    // carries the t=0 anchor.
    acquire(&mut s, SlotKind::Build, "dev-2", "w1", 0.0);
    // qa-1 queues honestly at t=5.
    acquire(&mut s, SlotKind::Build, "qa-1", "qb", 5.0);
    // dev-2 bursts three more requests at t=10 — on the pre-r4
    // head all three inherited t=0 and pinned qa-1 behind them;
    // now they stamp their own arrival. Each burst requester is a
    // DISTINCT live process: one caller holds at most one queued
    // request (the wait-then-hold guard), so a lane burst is
    // always a fan-in of separate callers.
    let burst: Vec<Child> = (0..3).map(|_| Child::spawn()).collect();
    for (i, req) in ["w2", "w3", "w4"].iter().enumerate() {
        acquire_pid(&mut s, SlotKind::Build, "dev-2", burst[i].pid(), req, 10.0);
    }
    release_first(&mut s, "dev-1", 20.0);
    let g = acquire(&mut s, SlotKind::Build, "dev-2", "w1", 20.0);
    assert_eq!(g["granted"], true, "the eldest keeps the anchor");
    release_first(&mut s, "dev-2", 21.0);
    let g = acquire(&mut s, SlotKind::Build, "qa-1", "qb", 21.0);
    assert_eq!(g["granted"], true, "qa-1's t=5 beats the t=10 burst");
    release_first(&mut s, "qa-1", 22.0);
    let g = acquire_pid(&mut s, SlotKind::Build, "dev-2", burst[0].pid(), "w2", 22.0);
    assert_eq!(g["granted"], true, "the burst follows in arrival order");
}

/// A requeue gap keeps the episode only while the lane's last
/// poll is still inside the waiter TTL: a caller whose process
/// dies mid-wait gets its anchor carried to the restarted
/// request, but a lane that just went quiet spent the window
/// already — the next request anchors fresh.
#[test]
fn anchor_survives_a_polling_gap_but_not_silence() {
    let mut s = slots(1, 1, 60, &[]);
    acquire(&mut s, SlotKind::Build, "dev-1", "h1", 0.0);
    // dev-2's caller is a real process that polls at t=20 and is
    // then killed — the waiter reaps on pid death with a fresh
    // last_poll, leaving one TTL of gap grace.
    let child = Child::spawn();
    acquire_pid(&mut s, SlotKind::Build, "dev-2", child.pid(), "w1", 0.0);
    acquire_pid(&mut s, SlotKind::Build, "dev-2", child.pid(), "w1", 20.0);
    child.reap();
    // The requeue under a new request_id lands inside the window
    // and inherits the t=0 anchor.
    let g = acquire(&mut s, SlotKind::Build, "dev-2", "w2", 25.0);
    assert_eq!(g["wait_secs"], 25.0, "the requeue keeps the wait");
    // But a lane that goes QUIET (alive pid, silent past the TTL)
    // ends its episode — a later request anchors at arrival.
    let mut s = slots(1, 1, 60, &[]);
    acquire(&mut s, SlotKind::Build, "dev-1", "h1", 0.0);
    acquire(&mut s, SlotKind::Build, "dev-2", "w1", 0.0);
    let g = acquire(&mut s, SlotKind::Build, "dev-2", "w2", 45.0);
    assert_eq!(g["wait_secs"], 0.0, "silence spent the window");
}

/// Every serve ends the episode: after dev-2's eldest grants,
/// the `(dev-2, build)` anchor is gone — a new request stamps
/// its own arrival even inside the gap window.
#[test]
fn a_grant_still_ends_the_episode() {
    let mut s = slots(1, 1, 60, &[]);
    acquire(&mut s, SlotKind::Build, "dev-1", "h1", 0.0);
    acquire(&mut s, SlotKind::Build, "dev-2", "w1", 0.0);
    acquire(&mut s, SlotKind::Build, "qa-1", "qb", 5.0);
    release_first(&mut s, "dev-1", 10.0);
    let g = acquire(&mut s, SlotKind::Build, "dev-2", "w1", 10.0);
    assert_eq!(g["granted"], true, "anchor served the eldest");
    release_first(&mut s, "dev-2", 12.0);
    // qa-1 (t=5) grants next — dev-2's new request at t=13 must
    // NOT resurrect the t=0 episode.
    acquire(&mut s, SlotKind::Build, "dev-2", "w2", 13.0);
    let g = acquire(&mut s, SlotKind::Build, "qa-1", "qb", 14.0);
    assert_eq!(g["granted"], true, "post-serve request ranks honestly");
}

/// A probe is read-only: it must never arm a seniority anchor
/// for a lane that hasn't actually queued — otherwise a probe
/// would mint an anchor older than the lane's real first
/// request.
#[test]
fn a_probe_never_arms_an_anchor() {
    let mut s = slots(1, 1, 60, &[]);
    acquire(&mut s, SlotKind::Build, "dev-1", "h1", 0.0);
    // dev-2 probes at t=0 — this must NOT plant a t=0 anchor.
    let p = s
        .acquire(
            SlotKind::Build,
            "dev-2",
            me(),
            "p1",
            true,
            SlotClock::at(0.0, 0.0),
        )
        .unwrap()
        .0;
    assert_eq!(p["granted"], false);
    // qa-1 queues honestly at t=5; dev-2 really queues at t=10.
    acquire(&mut s, SlotKind::Build, "qa-1", "q1", 5.0);
    acquire(&mut s, SlotKind::Build, "dev-2", "w1", 10.0);
    release_first(&mut s, "dev-1", 20.0);
    let g = acquire(&mut s, SlotKind::Build, "qa-1", "q1", 20.0);
    assert_eq!(g["granted"], true, "qa-1's t=5 beats dev-2's real t=10");
}

/// Two waiters past `starve_secs` keep their FIFO order — the
/// starvation bound guarantees a grant, not a tie: a 2h waiter
/// still outranks a 901s one.
#[test]
fn starved_waiters_keep_their_order() {
    let mut s = slots(1, 1, 60, &[]);
    acquire(&mut s, SlotKind::Build, "dev-1", "h1", 0.0);
    // Two lanes waiting since t=0 and t=10 — at t=70 both are
    // starved, but the elder still grants first. (Both re-poll
    // inside the 30s waiter TTL so the original stamps hold.)
    acquire(&mut s, SlotKind::Build, "dev-2", "w1", 0.0);
    acquire(&mut s, SlotKind::Build, "dev-3", "x1", 10.0);
    acquire(&mut s, SlotKind::Build, "dev-2", "w1", 25.0);
    acquire(&mut s, SlotKind::Build, "dev-3", "x1", 35.0);
    acquire(&mut s, SlotKind::Build, "dev-2", "w1", 50.0);
    acquire(&mut s, SlotKind::Build, "dev-3", "x1", 60.0);
    release_first(&mut s, "dev-1", 70.0);
    let g = acquire(&mut s, SlotKind::Build, "dev-3", "x1", 70.0);
    assert_eq!(g["granted"], false, "the elder starved waiter is first");
    let g = acquire(&mut s, SlotKind::Build, "dev-2", "w1", 70.0);
    assert_eq!(g["granted"], true);
    release_first(&mut s, "dev-2", 71.0);
    let g = acquire(&mut s, SlotKind::Build, "dev-3", "x1", 71.0);
    assert_eq!(g["granted"], true, "then the younger");
}

/// max_hold_secs reaps a forgotten hold — one caller can never
/// wedge a pool forever.
#[test]
fn hold_expires_at_max_hold() {
    let mut s = Slots::new(SlotConfig {
        build_slots: 1,
        max_hold_secs: 100,
        total_slots: 64,
        ..Default::default()
    });
    acquire(&mut s, SlotKind::Build, "dev-1", "h1", 0.0);
    let g = acquire(&mut s, SlotKind::Build, "dev-2", "w1", 50.0);
    assert_eq!(g["granted"], false, "within max_hold the hold stands");
    let (g, events) = s
        .acquire(
            SlotKind::Build,
            "dev-2",
            me(),
            "w1",
            false,
            SlotClock::at(101.0, 0.0),
        )
        .unwrap();
    assert_eq!(g["granted"], true, "expired hold frees the pool");
    let reasons: Vec<String> = events
        .iter()
        .map(|(_, _, p)| p["reason"].as_str().unwrap_or("").to_string())
        .collect();
    assert!(reasons.contains(&"hold expired".to_string()), "{reasons:?}");
}

/// Hold-and-wait guard: a lane may never QUEUE for one pool while
/// holding a slot in the other — but a grant that never waits is
/// always fine.
#[test]
fn pool_order_guard() {
    let mut s = slots(1, 1, 900, &[]);
    // Fill the build pool, then qa-1 takes the suite slot.
    acquire(&mut s, SlotKind::Build, "dev-1", "h1", 0.0);
    acquire(&mut s, SlotKind::Suite, "qa-1", "s1", 0.0);
    // Holding suite and QUEUEING for build — refused.
    let err = s
        .acquire(
            SlotKind::Build,
            "qa-1",
            me(),
            "b1",
            false,
            SlotClock::at(0.0, 0.0),
        )
        .unwrap_err();
    assert!(err.to_string().contains("deadlock guard"), "{err}");
    // And the symmetric direction: holding build and queueing for
    // suite is refused too — waiters never hold the other pool.
    let mut s = slots(1, 1, 900, &[]);
    acquire(&mut s, SlotKind::Suite, "qa-2", "s0", 0.0);
    acquire(&mut s, SlotKind::Build, "qa-1", "b1", 0.0);
    let err = s
        .acquire(
            SlotKind::Suite,
            "qa-1",
            me(),
            "s1",
            false,
            SlotClock::at(0.0, 0.0),
        )
        .unwrap_err();
    assert!(err.to_string().contains("deadlock guard"), "{err}");
    // A grant that never waits is allowed in either direction:
    // hold suite, take a free build slot without queueing.
    let mut s = slots(2, 1, 900, &[]);
    acquire(&mut s, SlotKind::Suite, "qa-1", "s1", 0.0);
    let g = acquire(&mut s, SlotKind::Build, "qa-1", "b1", 0.0);
    assert_eq!(g["granted"], true, "free-pool grant never waits");
}

/// status shows a token only to the holding process's own chain —
/// same lane AND the hold's pid among the caller's claimable pids.
/// Other lanes, other processes — even a lane-mate in a different
/// process — see holder identity only.
#[test]
fn status_hides_foreign_tokens() {
    let mut s = slots(2, 1, 900, &[]);
    let other = Child::spawn();
    let a = acquire_pid(&mut s, SlotKind::Build, "dev-1", other.pid(), "r1", 0.0);
    let b = acquire(&mut s, SlotKind::Build, "dev-2", "r2", 0.0);
    let t1 = a["token"].as_str().unwrap();
    let t2 = b["token"].as_str().unwrap();
    // The owner sees its own token, never a foreign one.
    let (s1, _) = s.status(sc("dev-1", &[me(), other.pid()]), 0.0);
    let held = s1["pools"]["build"]["held"].as_array().unwrap();
    let mine = held.iter().find(|h| h["lane"] == "dev-1").unwrap();
    let theirs = held.iter().find(|h| h["lane"] == "dev-2").unwrap();
    assert_eq!(mine["token"], t1);
    assert!(
        theirs.get("token").is_none(),
        "foreign token hidden: {theirs}"
    );
    // A lane-MATE in a different process owns nothing: same lane,
    // pids not on the hold — its token stays hidden too.
    let (s1b, _) = s.status(sc("dev-1", &[me()]), 0.0);
    let held = s1b["pools"]["build"]["held"].as_array().unwrap();
    assert!(held.iter().all(|h| h.get("token").is_none()));
    // An unaffiliated caller sees no tokens at all.
    let (s2, _) = s.status(sc("unknown", &[me()]), 0.0);
    let held = s2["pools"]["build"]["held"].as_array().unwrap();
    assert!(held.iter().all(|h| h.get("token").is_none()));
    let _ = (t1, t2);
    other.reap();
}

/// The queue is bounded — the global cap refuses new request ids
/// (four lanes at the per-lane bound fill it to the brim).
#[test]
fn queue_cap_rejects_overflow() {
    let mut s = slots(1, 1, 900, &[]);
    acquire(&mut s, SlotKind::Build, "dev-1", "h1", 0.0);
    // Each queued request is a distinct live process — one caller
    // holds at most one queued request.
    let kids: Vec<Child> = (0..MAX_WAITERS).map(|_| Child::spawn()).collect();
    let mut next = kids.iter();
    for lane in 0..4 {
        for i in 0..MAX_WAITERS_PER_LANE {
            let q = acquire_pid(
                &mut s,
                SlotKind::Build,
                &format!("dev-w{lane}"),
                next.next().unwrap().pid(),
                &format!("w{i}"),
                0.0,
            );
            assert_eq!(q["granted"], false);
        }
    }
    assert_eq!(s.waiting.len(), MAX_WAITERS);
    let err = s
        .acquire(
            SlotKind::Build,
            "dev-9",
            me(),
            "one-more",
            false,
            SlotClock::at(0.0, 0.0),
        )
        .unwrap_err();
    assert!(err.to_string().contains("queue is full"), "{err}");
}

/// One lane's share of the queue is bounded too — a lane past its
/// own cap is refused while other lanes still queue fine.
#[test]
fn per_lane_queue_cap_bounds_one_lanes_share() {
    let mut s = slots(1, 1, 900, &[]);
    acquire(&mut s, SlotKind::Build, "dev-1", "h1", 0.0);
    // One caller queues at most one request — the lane's share is
    // filled by distinct live processes.
    let kids: Vec<Child> = (0..MAX_WAITERS_PER_LANE).map(|_| Child::spawn()).collect();
    for (i, kid) in kids.iter().enumerate() {
        let q = acquire_pid(
            &mut s,
            SlotKind::Build,
            "dev-2",
            kid.pid(),
            &format!("w{i}"),
            0.0,
        );
        assert_eq!(q["granted"], false);
    }
    let err = s
        .acquire(
            SlotKind::Build,
            "dev-2",
            me(),
            "one-more",
            false,
            SlotClock::at(0.0, 0.0),
        )
        .unwrap_err();
    assert!(err.to_string().contains("32 slot requests"), "{err}");
    // The refusal is per-lane — the queue itself still has room.
    let q = acquire(&mut s, SlotKind::Build, "dev-3", "b1", 0.0);
    assert_eq!(q["granted"], false);
}

#[test]
fn priority_lane_outranks_but_starve_wins() {
    let mut s = slots(1, 1, 60, &["qa-1"]);
    acquire(&mut s, SlotKind::Build, "dev-1", "h1", 0.0);
    acquire(&mut s, SlotKind::Build, "dev-2", "w1", 1.0);
    // Reviewer test arrives later but outranks the build waiter.
    acquire(&mut s, SlotKind::Test, "qa-1", "w2", 2.0);
    release_first(&mut s, "dev-1", 3.0);
    let g = acquire(&mut s, SlotKind::Build, "dev-2", "w1", 3.0);
    assert_eq!(g["granted"], false, "ordinary build must yield");
    let g = acquire(&mut s, SlotKind::Test, "qa-1", "w2", 3.0);
    assert_eq!(g["granted"], true);
    // After starve_secs the ordinary waiter jumps priority —
    // re-polling along the way, as a real caller would (the
    // waiter TTL reaps only polls gone silent).
    let mut s = slots(1, 1, 60, &["qa-1"]);
    acquire(&mut s, SlotKind::Build, "dev-1", "h1", 0.0);
    acquire(&mut s, SlotKind::Build, "dev-2", "w1", 1.0);
    for t in [20.0, 45.0] {
        acquire(&mut s, SlotKind::Build, "dev-2", "w1", t); // keep the poll fresh
    }
    acquire(&mut s, SlotKind::Test, "qa-1", "w2", 70.0); // w1 starved at 61
    release_first(&mut s, "dev-1", 71.0);
    let g = acquire(&mut s, SlotKind::Build, "dev-2", "w1", 71.0);
    assert_eq!(g["granted"], true, "starved waiter wins: {g}");
}

#[test]
fn suite_pool_is_independent() {
    let mut s = slots(1, 1, 900, &[]);
    acquire(&mut s, SlotKind::Suite, "qa-1", "s1", 0.0);
    // The second suite request comes from another lane: qa-1's
    // own process already holds, and under the shared-budget
    // hold-and-wait guard it could never queue (refused, not
    // queued) — the queueing caller here is qa-2.
    let q = acquire(&mut s, SlotKind::Suite, "qa-2", "s2", 0.0);
    assert_eq!(q["granted"], false);
    // Build pool unaffected by a full suite pool.
    let b = acquire(&mut s, SlotKind::Build, "dev-1", "b1", 0.0);
    assert_eq!(b["granted"], true);
    // test shares the build pool — now full too. (qa-1 itself
    // holds suite, so it could never QUEUE for build — the
    // hold-and-wait guard; the queueing caller here is dev-2.)
    let t = acquire(&mut s, SlotKind::Test, "dev-2", "t1", 0.0);
    assert_eq!(t["granted"], false, "build pool now full");
}

#[test]
fn probe_answers_without_queueing() {
    let mut s = slots(1, 1, 900, &[]);
    acquire(&mut s, SlotKind::Build, "dev-1", "h1", 0.0);
    // A probe on a full pool answers position but joins nothing.
    let p = probe(&mut s, SlotKind::Build, "dev-2", "q1", 0.0);
    assert_eq!(p["granted"], false);
    assert_eq!(p["position"], 1);
    assert!(s.status(sc("dev-2", &[me()]), 1.0).0["waiting"]
        .as_array()
        .unwrap()
        .is_empty());
    // A probe on a free pool grants like an acquire — with a
    // minted token.
    release_first(&mut s, "dev-1", 1.0);
    let p = probe(&mut s, SlotKind::Build, "dev-2", "q1", 1.0);
    assert_eq!(p["granted"], true);
    assert!(p["token"].as_str().unwrap().starts_with("slot-"));
}

#[test]
fn abandoned_waiter_is_reaped() {
    let mut s = slots(1, 1, 900, &[]);
    acquire(&mut s, SlotKind::Build, "dev-1", "h1", 0.0);
    // w1 queues at t=0 and never polls again — live pid, stale.
    acquire(&mut s, SlotKind::Build, "dev-2", "w1", 0.0);
    // w2 queues at t=10 keeping its poll fresh.
    acquire(&mut s, SlotKind::Build, "dev-3", "w2", 10.0);
    release_first(&mut s, "dev-1", 20.0);
    // At t=31 w1's poll is 31s stale (> TTL) — reaped; w2 granted.
    let g = acquire(&mut s, SlotKind::Build, "dev-3", "w2", 31.0);
    assert_eq!(g["granted"], true, "stale waiter must not outrank");
    // Inside the TTL w1 still holds its place.
    let mut s = slots(1, 1, 900, &[]);
    acquire(&mut s, SlotKind::Build, "dev-1", "h1", 0.0);
    acquire(&mut s, SlotKind::Build, "dev-2", "w1", 0.0);
    acquire(&mut s, SlotKind::Build, "dev-3", "w2", 1.0);
    release_first(&mut s, "dev-1", 2.0);
    let g = acquire(&mut s, SlotKind::Build, "dev-3", "w2", 2.0);
    assert_eq!(g["granted"], false, "fresh waiter keeps its place");
    let g = acquire(&mut s, SlotKind::Build, "dev-2", "w1", 2.0);
    assert_eq!(g["granted"], true);
}

/// REGRESSION (r3 blocker): a lane keeping requests continuously
/// in flight must not own the pool. Seniority ends at each serve
/// and ordering age is capped at `starve_secs`, so a rival lane
/// grants within the bound no matter how often the first lane
/// re-queues. On the pre-r3 head the `(lane, kind)` anchor
/// survived every grant — every fresh A waiter stamped t=0 and B
/// never reached the front (this test's loop runs to its end and
/// `b_granted_at` stays None).
#[test]
fn continuous_requeue_cannot_monopolize_a_pool() {
    let mut s = slots(1, 1, 900, &[]);
    // Lane A holds the only build slot and already keeps two
    // waiters in flight riding the t=0 anchor. Every lane-A
    // requester is a DISTINCT live pid: under the hold-and-wait
    // guard one process may hold OR wait, never both — the holder
    // and the two waiters are separate children of this test.
    let holder = Child::spawn();
    let waiter_a = Child::spawn();
    let waiter_b = Child::spawn();
    acquire_pid(&mut s, SlotKind::Build, "A", holder.pid(), "h", 0.0);
    acquire_pid(&mut s, SlotKind::Build, "A", waiter_a.pid(), "w1", 0.0);
    acquire_pid(&mut s, SlotKind::Build, "A", waiter_b.pid(), "w2", 0.0);
    // Lane B requests once, a second later, as this test process.
    acquire(&mut s, SlotKind::Build, "B", "b1", 1.0);
    let mut a_waiters = vec![
        ("w1".to_string(), waiter_a.pid()),
        ("w2".to_string(), waiter_b.pid()),
    ];
    let mut next = 3u32;
    let mut b_granted_at = None;
    // Every 20s the holder releases; A's waiters poll first
    // (adversarial), B polls once, and A tops back up to two
    // in-flight requests — the monopolization pattern. A granted
    // waiter's request flips to the holder's pid (the seat is now
    // its own), so each request's pid stays stable: no pid ever
    // holds and waits at once, and the three children bound the
    // live processes the whole run.
    for tick in 1..=45 {
        let t = tick as f64 * 20.0;
        release_any(&mut s, t);
        let mut still = Vec::new();
        for (r, pid) in &a_waiters {
            let g = acquire_pid(&mut s, SlotKind::Build, "A", *pid, r, t);
            if !g["granted"].as_bool().unwrap_or(false) {
                still.push((r.clone(), *pid));
            }
        }
        a_waiters = still;
        let g = acquire(&mut s, SlotKind::Build, "B", "b1", t);
        if g["granted"].as_bool().unwrap_or(false) {
            b_granted_at = Some(t);
            break;
        }
        while a_waiters.len() < 2 {
            let r = format!("w{next}");
            next += 1;
            // A topped-up request queues under a child that now
            // neither waits nor holds — a granted waiter's pid
            // took the hold this tick, so it is busy.
            let busy: Vec<u32> = a_waiters
                .iter()
                .map(|(_, p)| *p)
                .chain(s.held.iter().map(|h| h.pid))
                .collect();
            let pid = [holder.pid(), waiter_a.pid(), waiter_b.pid()]
                .into_iter()
                .find(|p| !busy.contains(p))
                .unwrap();
            acquire_pid(&mut s, SlotKind::Build, "A", pid, &r, t);
            a_waiters.push((r, pid));
        }
    }
    let t = b_granted_at.expect("B never granted — A owned the pool");
    assert!(t <= 900.0, "B granted only at t={t} — past starve_secs");
}

/// REGRESSION (r3 blocker): `slot_acquired` rides the lane's event
/// stream — readable by ANY local caller — so it must never carry
/// the token. token+lane+pid are the whole release credential;
/// publishing all three hands every peer the keys to a live hold.
/// On the pre-r3 head the event payload contained `token` and the
/// first assertion fails.
#[test]
fn slot_events_never_carry_tokens() {
    let mut s = slots(1, 1, 900, &[]);
    let (g, events) = s
        .acquire(
            SlotKind::Build,
            "victim",
            me(),
            "r1",
            false,
            SlotClock::at(0.0, 0.0),
        )
        .unwrap();
    // The RPC reply still returns the token to the acquirer.
    let token = g["token"].as_str().unwrap().to_string();
    assert!(token.starts_with("slot-"));
    let ev = events
        .iter()
        .find(|e| e.1 == "slot_acquired")
        .expect("acquired event");
    assert!(
        ev.2.get("token").is_none() && !ev.2.to_string().contains(&token),
        "slot_acquired leaks the token: {}",
        ev.2
    );
    // A peer who read the event knows lane+pid but not the token —
    // every guess is refused, and the hold survives.
    assert!(s.release("slot-guess", "victim", me(), 1.0).is_err());
    assert_eq!(s.held.len(), 1);
    // The owner releases normally; the released event doesn't
    // print the spent token either.
    let (r, events) = s.release(&token, "victim", me(), 1.0).unwrap();
    assert_eq!(r["released"], true);
    let ev = events
        .iter()
        .find(|e| e.1 == "slot_released")
        .expect("released event");
    assert!(
        ev.2.get("token").is_none(),
        "slot_released leaks the token: {}",
        ev.2
    );
}

/// The deadlock guard binds the holding PROCESS — a second shell
/// in the same lane (`$USER` fallback makes lanes collide) is an
/// independent actor and may queue across pools.
#[test]
fn same_lane_other_pid_may_queue_across_pools() {
    let mut s = slots(1, 1, 900, &[]);
    let child = Child::spawn();
    // The child holds the suite slot; another lane fills build.
    acquire_pid(&mut s, SlotKind::Suite, "shared", child.pid(), "s1", 0.0);
    acquire(&mut s, SlotKind::Build, "dev-9", "b9", 0.0);
    // Same lane, DIFFERENT process queueing for build — allowed.
    let q = acquire_pid(&mut s, SlotKind::Build, "shared", me(), "b1", 0.0);
    assert_eq!(q["granted"], false, "queued, not refused");
    // The holding process itself is still guarded.
    let err = s
        .acquire(
            SlotKind::Build,
            "shared",
            child.pid(),
            "b2",
            false,
            SlotClock::at(0.0, 0.0),
        )
        .unwrap_err();
    assert!(err.to_string().contains("deadlock guard"), "{err}");
    child.reap();
}

// ---------- CAD-1021: check pool + resource floors ----------

fn generous() -> ResourceProbe {
    // A probe that always reports a comfortably-provisioned host.
    fn g() -> (Option<u64>, Option<u64>) {
        (Some(64 * GIB), Some(500 * GIB))
    }
    g
}

fn below_memory() -> ResourceProbe {
    fn low() -> (Option<u64>, Option<u64>) {
        (Some(512 * (1 << 20)), Some(500 * GIB))
    }
    low
}

fn below_disk() -> ResourceProbe {
    fn low() -> (Option<u64>, Option<u64>) {
        (Some(64 * GIB), Some(1 << 20))
    }
    low
}

#[test]
fn check_pool_is_independent_of_build_and_suite() {
    // Three build holders + one suite fill both pools; a check
    // request still grants on its own pool.
    let mut s = slots(3, 1, 900, &[]);
    s.use_resources(Some(generous()));
    for i in 0..3 {
        let r = acquire(&mut s, SlotKind::Build, "b", &format!("b{i}"), 0.0);
        assert_eq!(r["granted"], true, "build {i}");
    }
    let q = acquire(&mut s, SlotKind::Build, "dev-x", "bx", 0.0);
    assert_eq!(q["granted"], false);
    // The 4th build waits on capacity; a different caller can
    // still take a free check slot without holding while queued.
    let c = acquire(&mut s, SlotKind::Check, "dev-y", "c1", 0.0);
    assert_eq!(c["granted"], true, "check granted on its own pool: {c}");
    assert_eq!(c["kind"], "check");
}

#[test]
fn below_memory_floor_waits_with_reason_not_refused() {
    let mut s = slots(3, 1, 900, &[]);
    s.use_resources(Some(below_memory()));
    let r = acquire(&mut s, SlotKind::Build, "dev-1", "b1", 0.0);
    // Below floor: queued, never refused, reason=memory.
    assert_eq!(r["granted"], false);
    assert_eq!(r["wait_reason"], "memory", "{r}");
    // A different caller tests the check pool's own (lower)
    // floor without submitting a second queued request.
    let c = acquire(&mut s, SlotKind::Check, "dev-2", "c1", 0.0);
    assert_eq!(c["granted"], false);
    assert_eq!(c["wait_reason"], "memory", "{c}");
}

#[test]
fn below_memory_floor_recovers_when_memory_frees() {
    let mut s = slots(3, 1, 900, &[]);
    // Start low, then a later probe reports recovered memory — the
    // same request id re-polls and is granted.
    s.use_resources(Some(below_memory()));
    assert_eq!(
        acquire(&mut s, SlotKind::Build, "dev-1", "b1", 0.0)["granted"],
        false
    );
    s.use_resources(Some(generous()));
    let r = acquire(&mut s, SlotKind::Build, "dev-1", "b1", 0.0);
    assert_eq!(r["granted"], true, "recovered memory grants: {r}");
}

#[test]
fn below_disk_floor_waits_with_reason() {
    let mut s = slots(3, 1, 900, &[]);
    s.use_resources(Some(below_disk()));
    let r = acquire(&mut s, SlotKind::Build, "dev-1", "b1", 0.0);
    assert_eq!(r["granted"], false);
    assert_eq!(r["wait_reason"], "disk", "{r}");
    s.use_resources(Some(generous()));
    let r = acquire(&mut s, SlotKind::Build, "dev-1", "b1", 0.0);
    assert_eq!(r["granted"], true);
}

#[test]
fn unreadable_probe_does_not_gate() {
    // A probe returning None for both resources means "cannot
    // measure" — the floor is protective, not authoritative, so a
    // host whose probe fails still builds.
    fn none() -> (Option<u64>, Option<u64>) {
        (None, None)
    }
    let mut s = slots(1, 1, 900, &[]);
    s.use_resources(Some(none));
    let r = acquire(&mut s, SlotKind::Build, "dev-1", "b1", 0.0);
    assert_eq!(r["granted"], true, "unmeasurable probe grants: {r}");
}

#[test]
fn status_shows_check_pool_and_wait_reason() {
    let mut s = slots(1, 1, 900, &[]);
    s.use_resources(Some(below_memory()));
    let _ = acquire(&mut s, SlotKind::Build, "dev-1", "b1", 0.0);
    let status = s.status(sc("dev-1", &[me()]), 0.0).0;
    // The check pool is reported; the waiter names its reason.
    assert_eq!(status["pools"]["check"]["capacity"], 2);
    assert_eq!(status["waiting"][0]["wait_reason"], "memory");
    assert_eq!(status["config"]["check_slots"], 2);
    assert!(status["config"]["slot_mem_min_available_bytes"].is_u64());
}

/// CAD-1021 (D5): an unregistered lane never leaps a registered one,
/// even when it has waited past `starve_secs` and the registered
/// waiter arrived later.
#[test]
fn unregistered_waiter_ranks_behind_every_registered_waiter() {
    let mut s = slots(1, 1, 60, &["qa-1"]);
    acquire(&mut s, SlotKind::Build, "dev-1", "h1", 0.0);
    let u = format!("{UNREGISTERED_LANE_PREFIX}1000");
    // The unregistered caller queues FIRST and keeps polling until it
    // is long past the starve bound; registered waiters arrive later.
    acquire(&mut s, SlotKind::Build, &u, "u1", 1.0);
    for t in [20.0, 45.0, 70.0, 95.0] {
        acquire(&mut s, SlotKind::Build, &u, "u1", t);
    }
    acquire(&mut s, SlotKind::Build, "dev-2", "w1", 96.0);
    acquire(&mut s, SlotKind::Test, "qa-1", "w2", 97.0);
    release_first(&mut s, "dev-1", 98.0);
    let g = acquire(&mut s, SlotKind::Build, &u, "u1", 98.0);
    assert_eq!(g["granted"], false, "unregistered must yield: {g}");
    assert_eq!(g["position"], 3, "{g}");
    // The registered waiters are served first, in their own order.
    let g = acquire(&mut s, SlotKind::Test, "qa-1", "w2", 98.0);
    assert_eq!(g["granted"], true, "{g}");
    release_any(&mut s, 99.0);
    let g = acquire(&mut s, SlotKind::Build, &u, "u1", 99.0);
    assert_eq!(g["granted"], false, "still behind dev-2: {g}");
    let g = acquire(&mut s, SlotKind::Build, "dev-2", "w1", 99.0);
    assert_eq!(g["granted"], true, "{g}");
    release_any(&mut s, 100.0);
    // Only with no registered waiter left does it get the slot.
    let g = acquire(&mut s, SlotKind::Build, &u, "u1", 100.0);
    assert_eq!(g["granted"], true, "{g}");
}

/// CAD-1021 part 4: `status` names each waiter's own reason and marks
/// an unregistered one — capacity first, then a disk floor.
#[test]
fn status_names_each_waiters_reason_and_flags_unregistered() {
    let mut s = slots(1, 1, 900, &[]);
    s.use_resources(Some(generous()));
    acquire(&mut s, SlotKind::Build, "dev-1", "h1", 0.0);
    let u = format!("{UNREGISTERED_LANE_PREFIX}1000");
    acquire(&mut s, SlotKind::Build, "dev-2", "w1", 1.0);
    acquire(&mut s, SlotKind::Build, &u, "u1", 2.0);
    let st = s.status(sc("dev-2", &[me()]), 3.0).0;
    assert_eq!(st["pools"]["build"]["capacity"], 1);
    assert_eq!(st["pools"]["build"]["held"][0]["lane"], "dev-1");
    let w = st["waiting"].as_array().unwrap();
    assert_eq!(w.len(), 2);
    assert_eq!(
        (w[0]["lane"].as_str(), w[0]["wait_reason"].as_str()),
        (Some("dev-2"), Some("capacity"))
    );
    assert_eq!(
        (w[1]["lane"].as_str(), w[1]["unregistered"].as_bool()),
        (Some(u.as_str()), Some(true))
    );
    assert_eq!(w[0]["unregistered"], false);
    // The disk floor drops; both waiters re-poll and report it.
    s.use_resources(Some(below_disk()));
    acquire(&mut s, SlotKind::Build, "dev-2", "w1", 4.0);
    acquire(&mut s, SlotKind::Build, &u, "u1", 4.0);
    let st = s.status(sc("dev-2", &[me()]), 5.0).0;
    for w in st["waiting"].as_array().unwrap() {
        assert_eq!(w["wait_reason"], "disk", "{w}");
    }
}

// ---------- CAD-1268: aggregate budget ----------

/// One scheduler under the shared cap with roomy per-pool limits
/// and no resource floors — the aggregate is the only binder.
fn budgeted(total: usize) -> Slots {
    let mut s = Slots::new(SlotConfig {
        total_slots: total,
        build_slots: 8,
        suite_slots: 8,
        check_slots: 8,
        ..Default::default()
    });
    s.use_resources(Some(generous()));
    s
}

/// The combined cap binds every pool and the probe alike: with one
/// grant held, no second grant lands — a full suite pool does not
/// head-of-line block a build waiter either.
#[test]
fn aggregate_cap_binds_every_pool_and_probe() {
    let mut s = budgeted(2);
    let a = acquire(&mut s, SlotKind::Build, "dev-1", "b1", 0.0);
    let b = acquire(&mut s, SlotKind::Build, "dev-2", "b2", 0.0);
    assert_eq!(a["granted"], true);
    assert_eq!(b["granted"], true);
    // Third grant — any pool — exceeds the shared budget even
    // though suite and check have per-pool room.
    let p = probe(&mut s, SlotKind::Check, "dev-3", "c1", 1.0);
    assert_eq!(p["granted"], false, "probe obeys the combined cap: {p}");
    assert_eq!(p["total_held"], 2);
    assert_eq!(p["total_capacity"], 2);
    let q = acquire(&mut s, SlotKind::Suite, "dev-3", "s1", 1.0);
    assert_eq!(q["granted"], false, "acquire obeys the combined cap: {q}");
    // Saturated suite is irrelevant once a seat frees: release one
    // build hold and the suite waiter drains into it — a FULL
    // pool's waiters never block an eligible rival's claim.
    let mut s = budgeted(1);
    acquire(&mut s, SlotKind::Suite, "dev-1", "s0", 0.0);
    acquire(&mut s, SlotKind::Suite, "dev-2", "s1", 0.0); // own pool full
    let q = acquire(&mut s, SlotKind::Build, "dev-3", "b1", 0.0);
    assert_eq!(q["granted"], false, "aggregate full: {q}");
    release_any(&mut s, 1.0);
    let g = acquire(&mut s, SlotKind::Build, "dev-3", "b1", 2.0);
    assert_eq!(g["granted"], true, "saturated suite pool cannot block: {g}");
}

/// Zero configured clamps to one, matching the per-pool floors.
#[test]
fn aggregate_cap_zero_clamps_to_one() {
    let mut s = budgeted(0);
    let g = acquire(&mut s, SlotKind::Build, "dev-1", "b1", 0.0);
    assert_eq!(g["granted"], true, "clamped to one: {g}");
    let g = acquire(&mut s, SlotKind::Build, "dev-2", "b2", 0.0);
    assert_eq!(g["granted"], false);
}

/// The hold-and-wait guard reaches a SAME-POOL hold under the
/// shared budget, and re-polling the identical request still
/// returns the same minted token.
#[test]
fn holding_process_cannot_queue_anywhere_but_repolling_is_idempotent() {
    let mut s = budgeted(2);
    let g = acquire(&mut s, SlotKind::Build, "dev-1", "r1", 0.0);
    assert_eq!(g["granted"], true);
    // Same full identity — the original token back, never queued.
    let again = acquire(&mut s, SlotKind::Build, "dev-1", "r1", 1.0);
    assert_eq!(again["token"], g["token"]);
    // Same process, different request, same pool: queued would be
    // hold-and-wait once the aggregate binds — refused outright.
    acquire(&mut s, SlotKind::Build, "dev-2", "r2", 1.0); // cap full
    let err = s
        .acquire(
            SlotKind::Build,
            "dev-1",
            me(),
            "r3",
            false,
            SlotClock::at(2.0, 0.0),
        )
        .unwrap_err();
    assert!(err.to_string().contains("deadlock guard"), "{err}");
    assert!(s.waiting.is_empty(), "the refused request never queued");
}

/// Status exposes the aggregate next to the pools, and the
/// resolved config carries `total_slots` — no token escapes into
/// either block.
#[test]
fn status_reports_aggregate_capacity_without_tokens() {
    let mut s = budgeted(2);
    acquire(&mut s, SlotKind::Build, "dev-1", "b1", 0.0);
    let st = s.status(sc("stranger", &[]), 0.0).0;
    assert_eq!(st["total_capacity"], 2);
    assert_eq!(st["total_held"], 1);
    assert_eq!(st["config"]["total_slots"], 2);
    assert_eq!(st["config"]["jobs_per_lane"], 2);
    assert!(!st.to_string().contains("slot-"), "no token leaked: {st}");
}

/// Slots restored over a reduced cap keep their holds — they drain
/// on release, never revoked — while new work waits.
#[test]
fn restored_overcap_holds_drain_without_revocation() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("slots.json");
    std::fs::write(
        &file,
        json!({"holds": [
            {"token": "slot-a", "request_id": "ra", "kind": "build",
             "lane": "dev-1", "pid": me(), "pid_start": null,
             "acquired_epoch": 0.0},
            {"token": "slot-b", "request_id": "rb", "kind": "suite",
             "lane": "dev-2", "pid": me(), "pid_start": null,
             "acquired_epoch": 0.0},
        ]})
        .to_string(),
    )
    .unwrap();
    let mut s = budgeted(1);
    s.persist_to(file);
    s.restore(SlotClock::at(10.0, 10.0));
    assert_eq!(s.held.len(), 2, "over-capacity holds are retained");
    let q = acquire(&mut s, SlotKind::Check, "dev-3", "c1", 11.0);
    assert_eq!(q["granted"], false, "new work waits while over cap");
    release(&mut s, "slot-a", "dev-1", 12.0);
    let q = acquire(&mut s, SlotKind::Check, "dev-3", "c1", 13.0);
    assert_eq!(q["granted"], false, "still over the reduced cap");
    release(&mut s, "slot-b", "dev-2", 14.0);
    let q = acquire(&mut s, SlotKind::Check, "dev-3", "c1", 15.0);
    assert_eq!(q["granted"], true, "drained to the cap: {q}");
}

/// The wait-then-hold mirror guard: one caller keeps at most one
/// request in the queue — a NEW request identity (probe or
/// acquire) from a process already waiting is refused before it
/// joins or grants, because granting it would mint a holder that
/// still waits, and queuing it could never be granted without
/// creating the same state. The queued request is untouched and
/// grants normally once it leads.
#[test]
fn queued_caller_cannot_take_a_new_grant_elsewhere() {
    let mut s = Slots::new(SlotConfig {
        total_slots: 2,
        build_slots: 1,
        ..Default::default()
    });
    s.use_resources(Some(generous()));
    // The only build seat is held, but aggregate capacity remains
    // available for suite: refusal must come from the caller guard.
    acquire(&mut s, SlotKind::Build, "dev-9", "b9", 0.0);
    let w = acquire(&mut s, SlotKind::Build, "dev-1", "b1", 0.0);
    assert_eq!(w["granted"], false);
    // A NEW suite request identity while the build request still
    // queues — refused BEFORE it joins, probe or acquire alike.
    let err = s
        .acquire(
            SlotKind::Suite,
            "dev-1",
            me(),
            "s1",
            false,
            SlotClock::at(1.0, 0.0),
        )
        .unwrap_err();
    assert!(err.to_string().contains("deadlock guard"), "{err}");
    // Same for the read-only probe: refused, never granted.
    let err = s
        .acquire(
            SlotKind::Suite,
            "dev-1",
            me(),
            "s2",
            true,
            SlotClock::at(1.0, 0.0),
        )
        .unwrap_err();
    assert!(err.to_string().contains("deadlock guard"), "{err}");
    // The refusal removed nothing: dev-1's build waiter is alone.
    assert_eq!(s.waiting.len(), 1);
    assert_eq!(s.waiting[0].request_id, "b1");
    assert_eq!(s.waiting[0].kind, SlotKind::Build);
    assert!(s.held.iter().all(|h| h.kind.pool() != Pool::Suite));
    // The queued request itself re-polls and grants normally —
    // only NEW request identities are refused.
    release_any(&mut s, 2.0);
    let g = acquire(&mut s, SlotKind::Build, "dev-1", "b1", 3.0);
    assert_eq!(g["granted"], true, "queued request grants normally: {g}");
    // A different process in the same lane is not the queued
    // caller — the guard binds (lane, pid), so it grants freely.
    let child = Child::spawn();
    let q = acquire_pid(&mut s, SlotKind::Suite, "dev-1", child.pid(), "s2", 4.0);
    assert_eq!(q["granted"], true, "other pid in lane is unguarded: {q}");
    child.reap();
}
