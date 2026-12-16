//! Event stream runner loop, assignment pickup, and review invalidation handlers.

use std::collections::BTreeMap;
use std::sync::{
    atomic::{AtomicBool, Ordering},
    Arc,
};

use tungstenite::Message;

use super::super::*;
use super::{
    atomic, authorize_spawn_locally, guarded_http, inbox_lock, is_assignment_default, load_inbox,
    optional_reviewer_auth_dir, pickup_reconciled, private_read, recover_notices, register,
    EventRuntime, Inbox, ReviewClaim, SpawnClaim, WorkspaceBinding, DIRECTORY_VERSION, INBOX_LIMIT,
    VERSION,
};

/// Each thread owns exactly one workspace socket. A stop flag is checked at
/// bounded socket deadlines; no inbound listener or session discovery exists.
pub fn run(
    state: PathBuf,
    binding: WorkspaceBinding,
    stop: Arc<AtomicBool>,
    runtime: EventRuntime,
) {
    let sessions: Vec<String> = binding
        .agents
        .iter()
        .map(|_| format!("las_{}", Uuid::new_v4()))
        .collect();
    let runtime = Arc::new(runtime);
    // A replacement configuration cannot overlap the old workspace socket.
    let _owner = loop {
        if stop.load(Ordering::SeqCst) {
            return;
        }
        if let Ok(lock) = remote_cli::assignment_coordination_lock(
            &state,
            remote_cli::AssignmentCoordinationLock::WorkspaceOwner {
                organization: &binding.organization_id,
            },
            Instant::now() + Duration::from_millis(250),
        ) {
            break lock;
        }
    };
    let lifetime: Arc<dyn Fn() -> bool + Send + Sync> = {
        let state = state.clone();
        let binding = binding.clone();
        let stop = stop.clone();
        Arc::new(move || {
            !stop.load(Ordering::SeqCst)
                && private_read::<WorkspaceBinding>(&binding.path(&state))
                    .ok()
                    .flatten()
                    .as_ref()
                    == Some(&binding)
        })
    };
    let (pending, receive) = std::sync::mpsc::sync_channel::<()>(1);
    // One writer per binding. A recovery watermark must not overtake an
    // in-flight inbox claim, or a cancellation can be consumed unseen.
    // Never hold this while waiting for socket traffic or an inbox wake.
    let assignment_pass = Arc::new(std::sync::Mutex::new(()));
    let processor = {
        let assignment_pass = Arc::clone(&assignment_pass);
        let state = state.clone();
        let binding = binding.clone();
        let stop = stop.clone();
        let runtime = Arc::clone(&runtime);
        let lifetime = lifetime.clone();
        std::thread::spawn(move || {
            let mut retry = false;
            while !stop.load(Ordering::SeqCst) {
                let wake = if retry {
                    receive.recv_timeout(Duration::from_secs(5)).map_err(|_| ())
                } else {
                    receive.recv().map_err(|_| ())
                };
                if wake.is_err() && !retry {
                    break;
                }
                if stop.load(Ordering::SeqCst) {
                    break;
                }
                let result = (|| {
                    let target = binding.target();
                    let mut http = guarded_http(&target, &lifetime)?;
                    let mut coord = guarded_http(&target, &lifetime)?.into_coordinator()?;
                    coord.delivery_guard = Some(lifetime.clone());
                    let mut deliver = |kickoff: &Kickoff| {
                        deliver_event_kickoff(&state, &binding, &runtime, &lifetime, kickoff)
                    };
                    let _pass = assignment_pass.lock().unwrap_or_else(|e| e.into_inner());
                    process(
                        &state,
                        &binding,
                        &mut coord,
                        &mut http,
                        runtime.as_ref(),
                        &mut deliver,
                        &stop,
                    )
                })();
                (runtime.notify)();
                retry = result.is_err();
            }
        })
    };
    let mut retry = Duration::from_secs(1);
    while !stop.load(Ordering::SeqCst) {
        let result = session(
            &state,
            SessionRegistration {
                binding: &binding,
                sessions: &sessions,
                assignment_pass: &assignment_pass,
            },
            &stop,
            runtime.as_ref(),
            &pending,
            &lifetime,
        );
        if stop.load(Ordering::SeqCst) {
            break;
        }
        if result.is_ok() {
            retry = Duration::from_secs(1);
        }
        let deadline = Instant::now() + retry;
        while Instant::now() < deadline && !stop.load(Ordering::SeqCst) {
            std::thread::sleep(Duration::from_millis(50));
        }
        retry = (retry * 2).min(Duration::from_secs(30));
    }
    drop(pending);
    // No network join on daemon shutdown. The stop-checked send closure fences
    // any context read still finishing; process exit bounds the detached read.
    drop(processor);
}

struct SessionRegistration<'a> {
    binding: &'a WorkspaceBinding,
    sessions: &'a [String],
    assignment_pass: &'a std::sync::Mutex<()>,
}

#[allow(clippy::too_many_arguments)]
fn deliver_assignments<F: FnMut(&Kickoff) -> Result<Value>, H: CoordHttp>(
    state: &Path,
    binding: &WorkspaceBinding,
    coord: &mut Coordinator<H>,
    http: &mut impl CoordHttp,
    runtime: &EventRuntime,
    rows: Vec<Assignment>,
    resume_blocked: bool,
    deliver: &mut F,
) -> Result<()> {
    if rows.is_empty() {
        return Ok(());
    }
    let needs_default = rows
        .iter()
        .any(|row| row.target_agent_id.is_none() && row.spawn.is_none() && row.resume.is_none());
    let allow_default = if needs_default {
        is_assignment_default(http, binding)?
    } else {
        false
    };
    let stored_repo = coord.with_ledger(|ledger| Ok(ledger.repo.clone()))?;
    let seat_root = stored_repo
        .as_deref()
        .map(|raw| worktree::main_root(Path::new(raw)))
        .transpose()?;
    let seat_aliases: BTreeMap<String, String> = binding
        .agents
        .iter()
        .map(|agent| (agent.agent_id.clone(), agent.alias.clone()))
        .collect();
    let mut resolve = |row: &Assignment| -> Result<Option<PickupTarget>> {
        if row.action == "resume" || row.resume.is_some() {
            let Some(spec) = row.resume.as_ref() else {
                return Err(Error::invalid(
                    "resume_spec_missing",
                    "resume assignment is missing its resume target",
                ));
            };
            if spec.runner_id != binding.runner_id {
                return Ok(None);
            }
            return Ok(Some(PickupTarget::Resume {
                spec: spec.clone(),
                seat_aliases: seat_aliases.clone(),
            }));
        }
        if let Some(spec) = row.spawn.as_ref() {
            if spec.runner_id != binding.runner_id {
                return Ok(None);
            }
            if row.is_pinned_review() {
                let profile_id = spec.profile_id.as_deref().ok_or_else(|| {
                    Error::invalid(
                        "reviewer_profile_missing",
                        "local staged review spawn requires a profile_id",
                    )
                })?;
                if spec.review_role.is_none() {
                    optional_reviewer_auth_dir(state, &binding.org, profile_id)?;
                }
            }
            let active_lanes = (runtime.snapshot)(binding).active_spawn_lanes;
            let repo_root = authorize_spawn_locally(binding.spawn_policy(), spec, active_lanes)?;
            return Ok(Some(PickupTarget::Spawn {
                spec: spec.clone(),
                repo_root,
            }));
        }
        if let Some(target_agent_id) = row.target_agent_id.as_deref() {
            let Some(agent) = binding
                .agents
                .iter()
                .find(|candidate| candidate.agent_id == target_agent_id)
            else {
                return Ok(None);
            };
            let Some(repo_root) = seat_root.clone() else {
                return Err(Error::invalid(
                    "repo_required",
                    "connect this seat with --repo before claiming work",
                ));
            };
            return Ok(Some(PickupTarget::Seat {
                alias: agent.alias.clone(),
                repo_root,
            }));
        }
        if !allow_default {
            return Ok(None);
        }
        let Some(default_alias) = binding.default_alias() else {
            return Ok(None);
        };
        let Some(repo_root) = seat_root.clone() else {
            return Ok(None);
        };
        Ok(Some(PickupTarget::Seat {
            alias: default_alias.to_string(),
            repo_root,
        }))
    };
    let mut started_reviews = BTreeMap::new();
    let mut spawn_actor = |spec: &SpawnSpec, worktree: &Path, claim: &SpawnClaim<'_>| {
        let actor = (runtime.spawn_worker)(spec, worktree, claim)?;
        if let Some(review) = &claim.review {
            started_reviews.insert(claim.assignment_id.to_string(), review.clone());
        }
        Ok(actor)
    };
    let mut resume_actor =
        |spec: &ResumeSpec, alias: &str, worktree: &Path, assignment_id: &str, is_seat: bool| {
            (runtime.resume_worker)(spec, alias, worktree, assignment_id, is_seat)
        };
    let picked = coord.pickup_rows_routed(
        rows,
        binding.lane_name.as_deref(),
        resume_blocked,
        binding.default_alias.as_deref(),
        Some(&binding.runner_id),
        &mut resolve,
        &mut spawn_actor,
        &mut resume_actor,
        deliver,
    )?;
    if let Some(refused) = picked["refused"].as_array() {
        for item in refused {
            if let Some(id) = item["assignment_id"].as_str() {
                // Do not tear down somebody else's fenced claim. A reviewer
                // we just started but failed to deliver to is ours to stop.
                let started = started_reviews.get(id);
                if item["code"] != "fenced" || started.is_some() {
                    (runtime.on_terminal)(id, started);
                }
            }
        }
    }
    pickup_reconciled(coord, &picked)
}

/// Observe owners *before* the authoritative read. Only the observed claim
/// can be released: a concurrent handoff may already have replaced it.
/// A running replay needs neither a second slot nor another kickoff.
pub(super) fn reconcile_reviews(
    rows: &mut Vec<Assignment>,
    mut observed: BTreeMap<String, ReviewClaim>,
    on_terminal: &dyn Fn(&str, Option<&ReviewClaim>),
) {
    if observed.is_empty() {
        return;
    }
    rows.retain(|row| {
        let Some(owner) = observed.remove(&row.assignment_id) else {
            return true;
        };
        if row.generation < owner.generation
            || (row.generation == owner.generation
                && row.state == "running"
                && row.claim_id.as_deref() == Some(owner.claim_id.as_str()))
        {
            return false;
        }
        on_terminal(&row.assignment_id, Some(&owner));
        true
    });
    // An exhausted snapshot that no longer contains our assignment also
    // ends custody. A one-row event read passes only that row's owner.
    for (id, owner) in observed {
        on_terminal(&id, Some(&owner));
    }
}

fn invalidates_claim(event: &Value, id: &str, generation: u64) -> bool {
    event["type"] == "assignment_changed"
        && event["assignment_id"] == id
        && event["generation"].as_u64().is_some_and(|new| {
            new > generation
                || (new == generation
                    && matches!(
                        event["state"].as_str(),
                        Some("result" | "failed" | "cancelled")
                    ))
        })
}

// The event is already sufficient to *remove* authority. A failed or stale GET
// must neither extend this claim nor revoke a replacement that superseded it.
pub(super) fn revoke_invalidated_review(
    event: &Value,
    owners: &mut BTreeMap<String, ReviewClaim>,
    on_terminal: &dyn Fn(&str, Option<&ReviewClaim>),
) {
    if let Some(id) = event["assignment_id"].as_str() {
        if let Some(owner) = owners.get(id) {
            if invalidates_claim(event, id, owner.generation) {
                on_terminal(id, Some(owner));
                owners.remove(id);
            }
        }
    }
}

// Serialize only the final local enqueue with inbox persistence, not the
// network call or worker startup. The socket ACK follows that persistence.
pub(super) fn send_if_current(
    state: &Path,
    binding: &WorkspaceBinding,
    kickoff: &Kickoff,
    send: impl FnOnce() -> Result<Value>,
) -> Result<Value> {
    let _lock = inbox_lock(state)?;
    let inbox = load_inbox(state, binding)?;
    if inbox
        .entries
        .iter()
        .any(|event| invalidates_claim(event, kickoff.assignment_id, kickoff.generation))
    {
        return Err(Error::invalid(
            "fenced",
            "review invalidated before delivery",
        ));
    }
    send()
}

fn deliver_event_kickoff(
    state: &Path,
    binding: &WorkspaceBinding,
    runtime: &EventRuntime,
    lifetime: &Arc<dyn Fn() -> bool + Send + Sync>,
    kickoff: &Kickoff,
) -> Result<Value> {
    let check_binding = || {
        if !lifetime() {
            return Err(Error::busy_coded(
                "binding_cancelled",
                "workspace binding stopped or changed",
            ));
        }
        Ok(())
    };
    check_binding()?;
    let sent = super::delivery::deliver_kickoff_with_adapter(
        &binding.target(),
        state,
        kickoff,
        30,
        &|| binding.adapter_for(kickoff.alias).map(str::to_string),
        &|params| {
            let send = || {
                check_binding()?;
                (runtime.send)(kickoff, params)
            };
            if kickoff.review.is_some() {
                send_if_current(state, binding, kickoff, send)
            } else {
                send()
            }
        },
    )?;
    (runtime.on_kickoff)(kickoff);
    Ok(sent)
}

fn session(
    state: &Path,
    registration: SessionRegistration<'_>,
    stop: &AtomicBool,
    runtime: &EventRuntime,
    pending: &std::sync::mpsc::SyncSender<()>,
    lifetime: &Arc<dyn Fn() -> bool + Send + Sync>,
) -> Result<()> {
    let SessionRegistration {
        binding,
        sessions,
        assignment_pass,
    } = registration;
    let target = binding.target();
    let mut http = guarded_http(&target, lifetime)?;
    let mut inbox = {
        let _lock = inbox_lock(state)?;
        load_inbox(state, binding)?
    };
    let mut coord = guarded_http(&target, lifetime)?.into_coordinator()?;
    coord.delivery_guard = Some(lifetime.clone());
    coord.ensure_active()?;
    let snap = (runtime.snapshot)(binding);
    // A new credential for this same pinned member must refresh the directory
    // credential fence while retaining stable IDs/session, spawn policy, and status.
    register(
        &mut http,
        binding,
        sessions,
        binding.resume_operation.is_some() && inbox.selected_operation != binding.resume_operation,
        &coord.client_agent_id()?,
        &snap,
    )?;
    {
        let _lock = inbox_lock(state)?;
        inbox = load_inbox(state, binding)?;
        inbox.selected_operation = binding.resume_operation.clone();
        atomic(&binding.inbox_path(state), &inbox)?;
    }
    let mut deliver =
        |kickoff: &Kickoff| deliver_event_kickoff(state, binding, runtime, lifetime, kickoff);
    if !inbox.initialized {
        let _pass = assignment_pass.lock().unwrap_or_else(|e| e.into_inner());
        if inbox.recovery_watermark.is_none() {
            let owners = (runtime.snapshot)(binding).reviews;
            let (watermark, mut rows) = coord.snapshot()?;
            if watermark < inbox.cursor {
                return Err(Error::rejected("snapshot watermark regressed"));
            }
            if !stop.load(Ordering::SeqCst) {
                reconcile_reviews(&mut rows, owners, runtime.on_terminal.as_ref());
                let resume = binding.resume_operation.is_some()
                    && inbox.resumed_operation != binding.resume_operation;
                deliver_assignments(
                    state,
                    binding,
                    &mut coord,
                    &mut http,
                    runtime,
                    rows,
                    resume,
                    &mut deliver,
                )?;
            }
            let _lock = inbox_lock(state)?;
            inbox = load_inbox(state, binding)?;
            inbox.recovery_watermark = Some(watermark);
            inbox.recovery_notice_after = None;
            atomic(&binding.inbox_path(state), &inbox)?;
        }
        inbox = recover_notices(state, binding, &mut http, stop, runtime.notify.as_ref())?;
    } else {
        let resume = binding.resume_operation.is_some()
            && inbox.resumed_operation != binding.resume_operation;
        if resume || inbox.reread_assignments {
            let _pass = assignment_pass.lock().unwrap_or_else(|e| e.into_inner());
            let owners = (runtime.snapshot)(binding).reviews;
            let (_, mut rows) = coord.snapshot()?;
            if !stop.load(Ordering::SeqCst) {
                reconcile_reviews(&mut rows, owners, runtime.on_terminal.as_ref());
                deliver_assignments(
                    state,
                    binding,
                    &mut coord,
                    &mut http,
                    runtime,
                    rows,
                    resume,
                    &mut deliver,
                )?;
            }
            let _lock = inbox_lock(state)?;
            inbox = load_inbox(state, binding)?;
            inbox.reread_assignments = false;
            if resume {
                inbox.resumed_operation = binding.resume_operation.clone();
            }
            atomic(&binding.inbox_path(state), &inbox)?;
        }
    }
    let mut socket = http.events_socket(inbox.cursor, &binding.runner_id)?;
    let _ = pending.try_send(());
    let renewed = Instant::now() + Duration::from_secs(60);
    while !stop.load(Ordering::SeqCst) && Instant::now() < renewed {
        let message = match socket.read() {
            Ok(message) => message,
            Err(tungstenite::Error::Io(error))
                if matches!(
                    error.kind(),
                    std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut
                ) =>
            {
                continue
            }
            Err(_) => return Err(Error::rejected("hosted event stream disconnected")),
        };
        let text = match message {
            Message::Text(text) => text,
            Message::Ping(_) | Message::Pong(_) => {
                let _ = socket.flush();
                continue;
            }
            Message::Close(_) => break,
            _ => return Err(Error::rejected("hosted event frame is not text")),
        };
        let event: Value = serde_json::from_str(text.as_ref())
            .map_err(|_| Error::rejected("hosted event frame is invalid"))?;
        if event["version"] != VERSION {
            return Err(Error::rejected("hosted event version is invalid"));
        }
        let retain = match event["type"].as_str() {
            Some("ready") => continue,
            Some("error") => {
                if matches!(
                    event["code"].as_str(),
                    Some("replay_gap" | "resync_required")
                ) {
                    let _lock = inbox_lock(state)?;
                    inbox = load_inbox(state, binding)?;
                    inbox.initialized = false;
                    atomic(&binding.inbox_path(state), &inbox)?;
                }
                return Err(Error::rejected(
                    "hosted event stream requires reconnect or reconciliation",
                ));
            }
            Some("assignment_changed") => {
                if !event["assignment_id"]
                    .as_str()
                    .is_some_and(|id| prefixed_id(id, "hla_"))
                    || event["generation"]
                        .as_u64()
                        .is_none_or(|generation| generation == 0)
                    || !matches!(
                        event["state"].as_str(),
                        Some(
                            "waiting"
                                | "queued"
                                | "running"
                                | "blocked"
                                | "failed"
                                | "result"
                                | "cancelled"
                        )
                    )
                {
                    return Err(Error::rejected("assignment event is invalid"));
                }
                true
            }
            Some("agent_notified") => {
                if event["kind"] != "fyi"
                    || !event["notice_id"]
                        .as_str()
                        .is_some_and(|id| prefixed_id(id, "lan_"))
                    || !event["agent_id"]
                        .as_str()
                        .is_some_and(|id| prefixed_id(id, "lag_"))
                {
                    return Err(Error::rejected("agent notice event is invalid"));
                }
                true
            }
            // A newer board's event: acknowledged so the stream keeps moving,
            // never kept or acted on. It may be the only signal for a change,
            // so `record_event` asks for a snapshot on the next session.
            Some(_) => false,
            None => return Err(Error::rejected("hosted event type is invalid")),
        };
        let seq = event["seq"]
            .as_u64()
            .filter(|seq| *seq > 0)
            .ok_or_else(|| Error::rejected("event sequence is invalid"))?;
        {
            let _lock = inbox_lock(state)?;
            inbox = load_inbox(state, binding)?;
            if record_event(&mut inbox, event, seq, retain)? {
                atomic(&binding.inbox_path(state), &inbox)?;
            }
        }
        socket
            .send(Message::Text(
                json!({"version": VERSION, "type": "ack", "seq": seq})
                    .to_string()
                    .into(),
            ))
            .map_err(|_| Error::rejected("hosted event ACK failed"))?;
        let _ = pending.try_send(());
        (runtime.notify)();
    }
    let _ = socket.close(None);
    Ok(())
}

/// Apply one validated frame to the inbox. A skipped event still moves the
/// cursor and needs no inbox room, and it asks the next session to re-read
/// assignments over HTTPS. It keeps the cursor, so no retained event is dropped
/// and no notice recovery runs. True when the inbox changed and must be saved.
pub(super) fn record_event(
    inbox: &mut Inbox,
    event: Value,
    seq: u64,
    retain: bool,
) -> Result<bool> {
    if seq <= inbox.cursor {
        return Ok(false);
    }
    if retain {
        if inbox.entries.len() >= INBOX_LIMIT {
            return Err(Error::rejected(
                "hosted event inbox is full; observe and clear FYI notices",
            ));
        }
        inbox.entries.push(event);
    } else {
        inbox.reread_assignments = true;
    }
    inbox.cursor = seq; // Recipient sequences are sparse, not contiguous.
    Ok(true)
}

pub(super) fn process<F: FnMut(&Kickoff) -> Result<Value>, H: CoordHttp>(
    state: &Path,
    binding: &WorkspaceBinding,
    coord: &mut Coordinator<H>,
    http: &mut impl CoordHttp,
    runtime: &EventRuntime,
    deliver: &mut F,
    stop: &AtomicBool,
) -> Result<()> {
    let entries = {
        let _lock = inbox_lock(state)?;
        load_inbox(state, binding)?.entries
    };
    // Apply every persisted removal of authority before any fallible read or
    // pickup. A retained earlier event must not hold a later cancellation
    // behind a capacity refusal or a failed board request.
    for event in &entries {
        if event["type"] == "assignment_changed" {
            let id = event["assignment_id"]
                .as_str()
                .ok_or_else(|| Error::rejected("stored assignment event is invalid"))?;
            // A stale old-recipient invalidation still fences local custody,
            // even when its row is no longer visible over HTTPS.
            let generation = event["generation"].as_u64().unwrap_or(0);
            if matches!(
                event["state"].as_str(),
                Some("result" | "failed" | "cancelled" | "blocked" | "queued" | "waiting")
            ) {
                (runtime.on_terminal)(id, None);
            }
            let mut owners = (runtime.snapshot)(binding).reviews;
            owners.retain(|key, _| key == id);
            revoke_invalidated_review(event, &mut owners, runtime.on_terminal.as_ref());
            coord.with_ledger(|ledger| {
                for attempt in ledger
                    .attempts
                    .values_mut()
                    .filter(|attempt| attempt.assignment_id.as_deref() == Some(id))
                {
                    if attempt.generation.is_none_or(|prior| generation > prior) {
                        preserve_retry_lane_if_eligible(
                            attempt,
                            event["state"].as_str().unwrap_or(""),
                        );
                        retire_current_claim(attempt);
                        attempt.generation = Some(generation);
                        attempt.fenced = true;
                    }
                    if attempt.generation == Some(generation)
                        && matches!(
                            event["state"].as_str(),
                            Some("result" | "failed" | "cancelled")
                        )
                    {
                        attempt.state = event["state"].as_str().unwrap_or("cancelled").to_string();
                        attempt.fenced = true;
                    }
                }
                Ok(())
            })?;
        }
    }
    for event in entries {
        if stop.load(Ordering::SeqCst) {
            return Ok(());
        }
        let seq = event["seq"].as_u64();
        if event["type"] == "assignment_changed" {
            let id = event["assignment_id"]
                .as_str()
                .ok_or_else(|| Error::rejected("stored assignment event is invalid"))?;
            let mut owners = (runtime.snapshot)(binding).reviews;
            owners.retain(|key, _| key == id);
            let path = format!("{}/{id}", coord.base());
            let reply = coord.http.send("GET", &path, None)?;
            let mut invalidated_read = false;
            let mut awaiting_current_event = false;
            let mut rows = match reply.status {
                200 => {
                    let row = coord.parse_owned(&reply.body)?;
                    if row.assignment_id != id {
                        return Err(Error::rejected("event read named another assignment"));
                    }
                    // A delayed read cannot recreate authority revoked by a
                    // later persisted event, even when no ledger row existed
                    // when the invalidations were applied.
                    let invalidated = if attempt_ended(&row.state) {
                        false
                    } else {
                        let _lock = inbox_lock(state)?;
                        load_inbox(state, binding)?.entries.iter().any(|pending| {
                            invalidates_claim(pending, &row.assignment_id, row.generation)
                        })
                    };
                    if invalidated {
                        invalidated_read = true;
                        awaiting_current_event =
                            invalidates_claim(&event, &row.assignment_id, row.generation);
                        Vec::new()
                    } else {
                        coord.remember_discovered(&row)?;
                        vec![row]
                    }
                }
                403 | 404 => Vec::new(),
                _ => return Err(Error::rejected("event assignment read was refused")),
            };
            // Keep the invalidation itself until readback catches up; otherwise
            // a stale nonterminal response could erase the durable fence.
            if awaiting_current_event {
                return Err(Error::busy_coded(
                    "pickup_pending",
                    "the assignment read has not caught up with its event",
                ));
            }
            // An invalidated stale read is not an authoritative absence.
            // The pre-pass already released the exact invalidated owner.
            if !invalidated_read {
                reconcile_reviews(&mut rows, owners, runtime.on_terminal.as_ref());
            }
            deliver_assignments(state, binding, coord, http, runtime, rows, false, deliver)?;
            let _lock = inbox_lock(state)?;
            let mut inbox = load_inbox(state, binding)?;
            inbox.entries.retain(|entry| entry["seq"].as_u64() != seq);
            atomic(&binding.inbox_path(state), &inbox)?;
        } else if event["type"] == "agent_notified" && event.get("notice").is_none() {
            let agent = event["agent_id"]
                .as_str()
                .ok_or_else(|| Error::rejected("stored agent notice is invalid"))?;
            let notice = event["notice_id"]
                .as_str()
                .ok_or_else(|| Error::rejected("stored notice identity is invalid"))?;
            let reply = http.send(
                "GET",
                &format!(
                    "/__platform/hosted-cadence/{}/local-agents/{agent}/notices/{notice}",
                    binding.organization_id
                ),
                None,
            )?;
            if reply.status != 200
                || reply.body["version"] != DIRECTORY_VERSION
                || reply.body["kind"] != "fyi"
                || reply.body["agent_id"] != agent
                || reply.body["notice_id"] != notice
                || reply.body["text"]
                    .as_str()
                    .is_none_or(|text| text.len() > 16000)
            {
                return Err(Error::rejected(
                    "workspace refused the informational notice",
                ));
            }
            let _lock = inbox_lock(state)?;
            let mut inbox = load_inbox(state, binding)?;
            if let Some(entry) = inbox
                .entries
                .iter_mut()
                .find(|entry| entry["seq"].as_u64() == seq)
            {
                entry["notice"] = reply.body;
            }
            atomic(&binding.inbox_path(state), &inbox)?;
            // Deliberately no agent_send, actor wake, or model call for FYI.
        }
    }
    Ok(())
}
