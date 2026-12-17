//! Hosted coordination for one member's local agent (CAD-1460).
//!
//! The board persists the assignment at
//! `/__platform/hosted-cadence/:organizationId/local-assignments`.
//! Version `hosted-cadence-local-assignment.v1`. This machine claims a
//! row only for its own directory user, then hands the issue to the
//! configured local actor. A worktree is the checkout, not execution.
//! When that actor finishes the kickoff message, the originating claim
//! is reported to the board. The daemon multiplexes explicitly connected
//! agents over one authenticated outbound workspace event stream.

use std::collections::BTreeMap;
use std::fs::{self, File, OpenOptions};
use std::io::{Read, Write};
use std::os::unix::fs::{MetadataExt, OpenOptionsExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use uuid::Uuid;

use crate::error::{Error, Result};
use crate::remote_cli::{self, CliMaterial, RemoteTarget};
use crate::worktree::{self, layout};

#[path = "local_assignment/activate.rs"]
mod activate;
#[path = "local_assignment/contract.rs"]
mod contract;
#[path = "local_assignment/delivery.rs"]
pub mod delivery;
#[path = "local_assignment/events.rs"]
pub mod events;
#[path = "local_assignment/finish_guidance.rs"]
pub mod finish_guidance;
#[path = "local_assignment/http.rs"]
pub mod http;
#[path = "local_assignment/notifications.rs"]
pub mod notifications;

#[path = "local_assignment/operations.rs"]
mod operations;
#[path = "local_assignment/repo_free.rs"]
mod repo_free;
#[path = "local_assignment/reporting.rs"]
pub mod reporting;
#[path = "local_assignment/wire.rs"]
mod wire;

use self::contract::{
    alias_name, assignment_custody_failed, assignment_prefix, assignment_unknown, attempt_key,
    bounded_lane, head_sha, hosted_id, message_id, operation_id, parse_assignment, prefixed_id,
    safe_code, session_client_agent_id, slug, valid_hct, CLIENT_FEATURES, CLIENT_FEATURES_HEADER,
};

#[cfg(test)]
use self::operations::ensure_lane;
use self::operations::explain_409;

// Independently authored CAD-2290 acceptance; implementers must not weaken it.
#[cfg(test)]
#[path = "local_assignment/cad2290_hosted_finish_acceptance.rs"]
mod cad2290_hosted_finish_acceptance;

// Independently authored CAD-2337 refusal acceptance; implementers must not weaken it.
#[cfg(test)]
#[path = "local_assignment/cad2337_stale_socket_finish_refusal.rs"]
mod cad2337_stale_socket_finish_refusal;

// Independently authored CAD-2584 acceptance; implementers must not weaken it.
#[cfg(test)]
#[path = "local_assignment/cad2584_private_app_acceptance.rs"]
mod cad2584_private_app_acceptance;

// Independently authored CAD-2948 refusal acceptance; implementers must not weaken it.
#[cfg(test)]
#[path = "local_assignment/cad2948_repo_free_refusal.rs"]
mod cad2948_repo_free_refusal;

#[cfg(test)]
#[path = "local_assignment/cad2948_repo_free_flow.rs"]
mod cad2948_repo_free_flow;

pub const VERSION: &str = "hosted-cadence-local-assignment.v1";
const MAX_BODY: u64 = 1024 * 1024;

pub struct Reply {
    status: u16,
    body: Value,
}

pub trait CoordHttp {
    fn send(&mut self, method: &str, path: &str, body: Option<&Value>) -> Result<Reply>;
}

/// What the local daemon actor must receive after a claim. The path is
/// this machine's checkout. It is not sent to the board.
pub struct Kickoff<'a> {
    pub alias: &'a str,
    pub issue_id: &'a str,
    pub assignment_id: &'a str,
    pub worktree: &'a str,
    pub message_id: &'a str,
    /// Claim that owned the kickoff. A later reclaim must not replace it.
    pub claim_id: &'a str,
    pub generation: u64,
    pub organization_id: &'a str,
    pub audience: &'a str,
    /// Directory member and issuer captured when this coordinator opened.
    /// Both are required together. A missing half is not inferred.
    pub subject_id: Option<&'a str>,
    pub issuer: Option<&'a str>,
    /// Optional profile recorded for this claim (`ap_...`).
    pub profile_id: Option<&'a str>,
    /// Assignment action (`dispatch`, `start`, `resume`).
    pub action: &'a str,
    /// Optional owner/dispatch note or follow-up guidance for this turn.
    pub note: Option<&'a str>,
    /// Pinned staged review metadata when dispatching `work_kind: "review"`.
    pub review: Option<reporting::ReviewKickoffMeta>,
    /// Hydrated `cadence-task-bundle.v1` payload when returned by the board.
    pub task_bundle: Option<Value>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SpawnSpec {
    pub runner_id: String,
    pub provider: String,
    pub model: Option<String>,
    pub effort: Option<String>,
    pub review_role: Option<String>,
    pub repo: String,
    pub profile_id: Option<String>,
    pub review_id: Option<String>,
    pub slot: Option<String>,
    pub target: Option<String>,
    pub brief: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ResumeSpec {
    pub runner_id: String,
    pub prior_assignment_id: Option<String>,
    pub lane_alias: Option<String>,
    pub target_agent_id: Option<String>,
    pub model: Option<String>,
    pub effort: Option<String>,
}

pub(super) enum PickupTarget {
    Seat {
        alias: String,
        repo_root: PathBuf,
    },
    Spawn {
        spec: SpawnSpec,
        repo_root: PathBuf,
    },
    Resume {
        spec: ResumeSpec,
        seat_aliases: std::collections::BTreeMap<String, String>,
    },
}

pub(super) type SpawnActorMut<'a> =
    &'a mut dyn FnMut(&SpawnSpec, &Path, &events::SpawnClaim<'_>) -> Result<(String, String)>;
pub(super) type ResumeActorMut<'a> =
    &'a mut dyn FnMut(&ResumeSpec, &str, &Path, &str, bool) -> Result<String>;

#[derive(Clone)]
pub(super) struct Assignment {
    assignment_id: String,
    organization_id: String,
    issue_id: String,
    action: String,
    execution: String,
    state: String,
    generation: u64,
    claim_id: Option<String>,
    target: Option<String>,
    created_by_subject_id: String,
    client_agent_id: Option<String>,
    /// The profile the board recorded for this claim, when it recorded one.
    profile_id: Option<String>,
    session_key: Option<String>,
    deliverable: Option<Value>,
    target_agent_id: Option<String>,
    spawn: Option<SpawnSpec>,
    resume: Option<ResumeSpec>,
    task_bundle: Option<Value>,
    guidance: Option<Value>,
    reported_head_sha: Option<String>,
    text: Option<String>,
    /// The board's work kind when it is not dev work. Still parsed, listed and
    /// fenced; only `claim_with_profile` and `pickup_rows` refuse to start it.
    unsupported_kind: Option<String>,
}

impl Assignment {
    pub(super) fn is_pinned_review(&self) -> bool {
        self.unsupported_kind.as_deref() == Some("review")
            && self.action != "resume"
            && self.resume.is_none()
            && self
                .spawn
                .as_ref()
                .is_some_and(|spec| spec.review_id.is_some() && spec.profile_id.is_some())
    }
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Attempt {
    operation_id: String,
    issue_id: String,
    action: String,
    target: Option<String>,
    assignment_id: Option<String>,
    generation: Option<u64>,
    claim_id: Option<String>,
    state: String,
    fenced: bool,
    reassign_operation_id: Option<String>,
    #[serde(default)]
    reassign_fingerprint: Option<String>,
    /// Generation saved with the pending reassign. A newer observation must
    /// not replace it; a lost response replays this value.
    #[serde(default)]
    reassign_expected_generation: Option<u64>,
    worktree: Option<String>,
    /// Lane chosen for this claim and generation. After a confirmed
    /// cancellation its original binding may remain for guarded release only;
    /// it never grants the retired claim authority over a newer generation.
    #[serde(default)]
    lane: Option<String>,
    #[serde(default)]
    lane_claim: Option<String>,
    #[serde(default)]
    lane_generation: Option<u64>,
    /// Old clients reject this field instead of reusing a retired lane.
    #[serde(default, skip_serializing_if = "is_false")]
    retired_lane_guard: bool,
    #[serde(default)]
    kickoff_message: Option<String>,
    /// Reserved before `agent_send`. Retries reuse it so the daemon dedupes.
    #[serde(default)]
    kickoff_reserved: Option<String>,
    /// Claim pinned for the current kickoff. Retired with that kickoff when
    /// the observed claim moves. The origins map is not.
    #[serde(default)]
    origin_claim_id: Option<String>,
    #[serde(default)]
    origin_generation: Option<u64>,
    /// CAD-1964: the hosted profile this session claimed under. There is no
    /// local actor and therefore no kickoff; the claim itself is the only
    /// authority a report may name.
    ///
    /// Omitted when unset: this struct refuses unknown fields, so writing a
    /// null here would make a shared ledger unreadable to an older client
    /// that has never heard of the key.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    session_profile: Option<String>,
    /// Claim-scoped provenance for automatic release. Omitted on legacy rows,
    /// which an older client interprets as a fence it cannot run.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    handoff: Option<Handoff>,
    /// Repository root of this lane reservation, recorded with it. A partial
    /// reservation without it cannot be located safely.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    lane_repo: Option<String>,
    /// Local actor alias bound when this assignment activated (`omp-...` or seat alias).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    lane_alias: Option<String>,
    /// Connected runner identity bound when this assignment activated (`lri_...`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    lane_runner_id: Option<String>,
    /// Lane/worktree/repo carried across a non-cancelled bumped-generation retry
    /// from `blocked` so retries reuse the existing checkout without duplicating it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    retry_lane: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    retry_worktree: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    retry_repo: Option<String>,
}

/// Binding as it was when a fresh cancellation reserved its safety marker.
struct CancellationGuardSnapshot {
    state: String,
    target: Option<String>,
    fenced: bool,
    generation: Option<u64>,
    claim_id: Option<String>,
    worktree: Option<String>,
    lane: Option<String>,
    lane_claim: Option<String>,
    lane_generation: Option<u64>,
}

impl CancellationGuardSnapshot {
    fn capture(attempt: &Attempt) -> Self {
        Self {
            state: attempt.state.clone(),
            target: attempt.target.clone(),
            fenced: attempt.fenced,
            generation: attempt.generation,
            claim_id: attempt.claim_id.clone(),
            worktree: attempt.worktree.clone(),
            lane: attempt.lane.clone(),
            lane_claim: attempt.lane_claim.clone(),
            lane_generation: attempt.lane_generation,
        }
    }

    fn matches(&self, attempt: &Attempt) -> bool {
        self.state == attempt.state
            && self.target == attempt.target
            && self.fenced == attempt.fenced
            && self.generation == attempt.generation
            && self.claim_id == attempt.claim_id
            && self.worktree == attempt.worktree
            && self.lane == attempt.lane
            && self.lane_claim == attempt.lane_claim
            && self.lane_generation == attempt.lane_generation
    }
}

/// The claim a kickoff message was allowed to report. Keyed by message id
/// so a later reclaim of the same assignment cannot upgrade it.
#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Origin {
    message_id: String,
    organization_id: String,
    audience: String,
    #[serde(default)]
    subject_id: Option<String>,
    #[serde(default)]
    issuer: Option<String>,
    assignment_id: String,
    claim_id: String,
    generation: u64,
    /// Checkout name for this kickoff. A new claim must not reuse it
    /// until this origin is terminal.
    #[serde(default)]
    lane: Option<String>,
    #[serde(default)]
    settled: bool,
}

/// What this client knows about whether a claim was ever handed to an actor.
/// Written when the claim is taken, before any lane or kickoff, so its absence
/// is unknown history — never proof that nobody could act.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Handoff {
    claim_id: String,
    generation: u64,
    /// An external session/profile claim can act without this ledger's
    /// kickoff message, so it never supports automatic release.
    #[serde(default, skip_serializing_if = "is_false")]
    external: bool,
}

/// Delivery bookkeeping merged across duplicate rows of one claim.
type Delivery = (Option<String>, Option<String>, Option<String>, Option<u64>);

/// A distinct create request that the board coalesced into another assignment.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct CreateAlias {
    operation_id: String,
    assignment_id: String,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Ledger {
    version: u32,
    client_agent_id: String,
    repo: Option<String>,
    #[serde(default)]
    alias: Option<String>,
    attempts: BTreeMap<String, Attempt>,
    /// Additional create receipts share the assignment's single custody row.
    /// Omission keeps ordinary ledgers readable by clients predating this field.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    create_aliases: BTreeMap<String, CreateAlias>,
    /// Message id → originating claim. Never rewritten by `stamp`.
    #[serde(default)]
    origins: BTreeMap<String, Origin>,
}

fn equivalent_custody(a: &Attempt, b: &Attempt) -> bool {
    a.issue_id == b.issue_id
        && a.target == b.target
        && a.assignment_id == b.assignment_id
        && a.generation == b.generation
        && a.claim_id == b.claim_id
        && a.state == b.state
        && a.fenced == b.fenced
        && a.reassign_operation_id == b.reassign_operation_id
        && a.reassign_fingerprint == b.reassign_fingerprint
        && a.reassign_expected_generation == b.reassign_expected_generation
        && a.worktree == b.worktree
        && a.lane == b.lane
        && a.lane_claim == b.lane_claim
        && a.lane_generation == b.lane_generation
        && a.retired_lane_guard == b.retired_lane_guard
        && a.session_profile == b.session_profile
}

fn unbound_provisional(attempt: &Attempt) -> bool {
    attempt.state == "preparing"
        && attempt.assignment_id.is_none()
        && attempt.generation.is_none()
        && attempt.claim_id.is_none()
        && !attempt.fenced
        && attempt.reassign_operation_id.is_none()
        && attempt.reassign_fingerprint.is_none()
        && attempt.reassign_expected_generation.is_none()
        && attempt.worktree.is_none()
        && attempt.lane.is_none()
        && attempt.lane_claim.is_none()
        && attempt.lane_generation.is_none()
        && !attempt.retired_lane_guard
        && attempt.kickoff_message.is_none()
        && attempt.kickoff_reserved.is_none()
        && attempt.origin_claim_id.is_none()
        && attempt.origin_generation.is_none()
        && attempt.session_profile.is_none()
}

/// True only when this ledger's own protocol provably never handed the claim
/// to an actor: a local-agent claim written by this client, no kickoff reserved
/// or delivered, no origin for that claim, and a marker bound to the claim the
/// lane was opened under. Legacy, external and unrecorded history is never
/// proof. The marker is a client-protocol fact, not process containment: an
/// external writer, another ledger or an older client can still hold authority.
fn no_actor_handoff(attempt: &Attempt, origins: &BTreeMap<String, Origin>) -> bool {
    let (Some(handoff), Some(lane_claim), Some(lane_generation)) = (
        attempt.handoff.as_ref(),
        attempt.lane_claim.as_deref(),
        attempt.lane_generation,
    ) else {
        return false;
    };
    if handoff.external || handoff.claim_id != lane_claim || handoff.generation != lane_generation {
        return false;
    }
    if attempt.kickoff_reserved.is_some()
        || attempt.kickoff_message.is_some()
        || attempt.origin_claim_id.is_some()
        || attempt.origin_generation.is_some()
    {
        return false;
    }
    let assignment = attempt.assignment_id.as_deref();
    !origins.values().any(|origin| {
        Some(origin.assignment_id.as_str()) == assignment
            && origin.claim_id == handoff.claim_id
            && origin.generation == handoff.generation
    })
}

/// Collapse equivalent custody rows without discarding distinct create receipts.
fn normalize_assignment_rows(ledger: &mut Ledger, assignment: &str) -> Result<()> {
    let mut rows = ledger
        .attempts
        .iter()
        .filter(|(_, attempt)| attempt.assignment_id.as_deref() == Some(assignment));
    let Some((first_key, first)) = rows.next() else {
        return Ok(());
    };
    let Some((_, second)) = rows.next() else {
        return Ok(());
    };
    if !equivalent_custody(first, second)
        || rows.any(|(_, attempt)| !equivalent_custody(first, attempt))
    {
        return Err(Error::rejected(format!(
            "assignment {assignment} has conflicting local records; inspect them before retrying. \
             No new request was sent"
        )));
    }
    let keep = ledger
        .attempts
        .iter()
        .find(|(key, attempt)| {
            !key.starts_with("discovered:") && attempt.assignment_id.as_deref() == Some(assignment)
        })
        .map_or_else(|| first_key.clone(), |(key, _)| key.clone());
    let mut aliases = Vec::new();
    for (key, attempt) in &ledger.attempts {
        if attempt.assignment_id.as_deref() != Some(assignment) {
            continue;
        }
        if key.starts_with("discovered:") {
            if key != &format!("discovered:{assignment}") {
                return Err(Error::rejected(
                    "the discovered assignment identity is ambiguous",
                ));
            }
            continue;
        }
        let mut parts = key.split('\u{1}');
        if parts.next() != Some(attempt.issue_id.as_str())
            || parts.next() != Some(attempt.action.as_str())
            || !parts
                .next()
                .is_some_and(|target| target == "-" || hosted_id(target))
            || parts.next().is_some()
        {
            return Err(Error::rejected(
                "the assignment creation receipt is ambiguous",
            ));
        }
        if key == &keep {
            continue;
        }
        let alias = CreateAlias {
            operation_id: attempt.operation_id.clone(),
            assignment_id: assignment.to_string(),
        };
        if ledger
            .create_aliases
            .get(key)
            .is_some_and(|saved| saved != &alias)
        {
            return Err(Error::rejected("the assignment creation receipt conflicts"));
        }
        aliases.push((key.clone(), alias));
    }
    for (key, alias) in aliases {
        ledger.create_aliases.insert(key, alias);
    }
    // Duplicate rows may disagree about provenance — an older writer of the
    // same claim could have delivered without recording it. Keep a proof only
    // when every row carries the same one.
    let mut handoff: Option<Option<Handoff>> = None;
    // Delivery bookkeeping belongs to whichever row reserved the kickoff, so a
    // duplicate legitimately has none. Merge it forward, refusing only when
    // two rows claim different deliveries.
    let mut delivery: Option<Delivery> = None;
    for attempt in ledger
        .attempts
        .values()
        .filter(|attempt| attempt.assignment_id.as_deref() == Some(assignment))
    {
        match &handoff {
            None => handoff = Some(attempt.handoff.clone()),
            Some(known) if known == &attempt.handoff => {}
            Some(_) => handoff = Some(None),
        }
        let row = (
            attempt.kickoff_message.clone(),
            attempt.kickoff_reserved.clone(),
            attempt.origin_claim_id.clone(),
            attempt.origin_generation,
        );
        match delivery.as_mut() {
            None => delivery = Some(row),
            Some(known) => {
                for (slot, value) in [
                    (&mut known.0, row.0),
                    (&mut known.1, row.1),
                    (&mut known.2, row.2),
                ] {
                    if slot.is_none() {
                        *slot = value;
                    } else if value.is_some() && *slot != value {
                        return Err(Error::rejected(format!(
                            "assignment {assignment} has conflicting delivery records; inspect \
                             them before retrying. No new request was sent"
                        )));
                    }
                }
                if known.3.is_none() {
                    known.3 = row.3;
                } else if row.3.is_some() && known.3 != row.3 {
                    return Err(Error::rejected(format!(
                        "assignment {assignment} has conflicting delivery records; inspect \
                         them before retrying. No new request was sent"
                    )));
                }
            }
        }
    }
    let delivery = delivery.unwrap_or_default();
    let delivered = delivery.0.is_some()
        || delivery.1.is_some()
        || delivery.2.is_some()
        || delivery.3.is_some();
    let handoff = if delivered { None } else { handoff.flatten() };
    ledger.attempts.retain(|key, attempt| {
        key == &keep || attempt.assignment_id.as_deref() != Some(assignment)
    });
    if let Some(attempt) = ledger.attempts.get_mut(&keep) {
        attempt.handoff = handoff;
        attempt.kickoff_message = delivery.0;
        attempt.kickoff_reserved = delivery.1;
        attempt.origin_claim_id = delivery.2;
        attempt.origin_generation = delivery.3;
    }
    Ok(())
}

pub struct Coordinator<H> {
    http: H,
    org_id: String,
    org_slug: Option<String>,
    ledger: PathBuf,
    subject_id: Option<String>,
    issuer: Option<String>,
    /// Board audience recorded at login. Reports go here, not to whatever
    /// org a later process has selected.
    audience: String,
    /// Daemon binding lifetime. Cancellation is not an execution failure and
    /// must never turn a detached context read into a late blocked report.
    delivery_guard: Option<std::sync::Arc<dyn Fn() -> bool + Send + Sync>>,
    /// Test seam: runs after the delivery check and before reservation,
    /// while the ledger lock is not held.
    #[cfg(test)]
    before_reservation: Option<std::sync::Arc<dyn Fn() + Send + Sync>>,
    /// Test seam: runs after lane reservation, before opening its checkout.
    #[cfg(test)]
    before_lane_open: Option<std::sync::Arc<dyn Fn() + Send + Sync>>,
}

impl Ledger {
    fn load(dir: &Path, org: &str) -> Result<Self> {
        let path = dir.join(format!("local-assign-{org}.json"));
        let meta = match fs::symlink_metadata(&path) {
            Ok(meta) => meta,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                return Ok(Self {
                    version: 1,
                    client_agent_id: format!("la_{}", Uuid::new_v4().simple()),
                    repo: None,
                    alias: None,
                    attempts: BTreeMap::new(),
                    create_aliases: BTreeMap::new(),
                    origins: BTreeMap::new(),
                });
            }
            Err(error) => return Err(error.into()),
        };
        if !meta.is_file() || meta.file_type().is_symlink() || meta.mode() & 0o077 != 0 {
            return Err(Error::rejected(
                "local assignment ledger must be a private regular file",
            ));
        }
        let mut file = File::open(&path)?;
        let mut bytes = Vec::new();
        file.read_to_end(&mut bytes)?;
        serde_json::from_slice(&bytes)
            .map_err(|_| Error::rejected("local assignment ledger is unreadable"))
    }

    fn save(&self, dir: &Path, org: &str) -> Result<()> {
        let path = dir.join(format!("local-assign-{org}.json"));
        let tmp = dir.join(format!(".local-assign-{org}.tmp"));
        let bytes =
            serde_json::to_vec_pretty(self).map_err(|error| Error::internal(error.to_string()))?;
        {
            let mut file = OpenOptions::new()
                .write(true)
                .create(true)
                .truncate(true)
                .mode(0o600)
                .custom_flags(libc::O_NOFOLLOW)
                .open(&tmp)?;
            file.write_all(&bytes)?;
            file.sync_all()?;
        }
        fs::rename(tmp, path)?;
        File::open(dir)?.sync_all()?;
        Ok(())
    }
}

/// Preserve an existing non-cancelled checkout across a generation bump when
/// retrying a blocked or mid-activation assignment into `queued`/`waiting`/`running`.
fn preserve_retry_lane_if_eligible(attempt: &mut Attempt, next_state: &str) {
    if attempt.retired_lane_guard
        || attempt.reassign_fingerprint.as_deref() == Some("cancel")
        || attempt_ended(&attempt.state)
        || !matches!(next_state, "queued" | "waiting" | "running")
    {
        return;
    }
    if let (Some(lane), Some(wt)) = (attempt.lane.as_ref(), attempt.worktree.as_ref()) {
        if recorded_lane_present(wt) {
            attempt.retry_lane = Some(lane.clone());
            attempt.retry_worktree = Some(wt.clone());
            attempt.retry_repo = attempt.lane_repo.clone();
        }
    }
}

/// Drop mutable custody and delivery for a retired claim. A guarded lane
/// remains only as recovery evidence; origins and pending operations stay.
fn retire_current_claim(attempt: &mut Attempt) {
    // A guard retains the original lane as recovery evidence across any
    // observation, including a terminal report racing cancellation. It never
    // grants execution authority to a later claim.
    attempt.claim_id = None;
    // The session that marked this record no longer holds a claim here, so
    // its report authority retires with the claim it was given.
    attempt.session_profile = None;
    attempt.target = None;
    attempt.state = "discovered".to_string();
    // Once a kickoff existed, clearing its pins must not make the claim look
    // undelivered; the proof stays unknown for the rest of this row's life.
    if attempt.kickoff_message.is_some()
        || attempt.kickoff_reserved.is_some()
        || attempt.origin_claim_id.is_some()
        || attempt.origin_generation.is_some()
    {
        attempt.handoff = None;
    }
    attempt.kickoff_message = None;
    attempt.kickoff_reserved = None;
    attempt.origin_claim_id = None;
    attempt.origin_generation = None;
    if !attempt.retired_lane_guard {
        attempt.worktree = None;
        attempt.lane = None;
        attempt.lane_claim = None;
        attempt.lane_generation = None;
    }
}

fn attempt_ended(state: &str) -> bool {
    matches!(state, "result" | "failed" | "cancelled")
}

fn is_false(value: &bool) -> bool {
    !*value
}
fn recorded_lane_present(path: &str) -> bool {
    !matches!(fs::symlink_metadata(path), Err(error) if error.kind() == std::io::ErrorKind::NotFound)
}

/// Ledger row still belongs to this claim generation and can message an actor.
/// A newer generation, a fenced row, or a cancelled claim is not authority.
fn claim_still_active(attempt: &Attempt, claimed: &Assignment) -> bool {
    attempt.assignment_id.as_deref() == Some(claimed.assignment_id.as_str())
        && attempt.claim_id.as_deref() == claimed.claim_id.as_deref()
        && attempt.generation == Some(claimed.generation)
        && attempt.state == claimed.state
        && !attempt.fenced
        && !attempt_ended(&attempt.state)
}

// A cancellation can fence the ledger before the daemon publishes its
// spawn slot. A retained origin proves attribution, not continued custody.
fn guard_review_handoff(ledger: &Ledger, current: &Assignment, message_id: &str) -> Result<()> {
    if current
        .spawn
        .as_ref()
        .is_some_and(|s| s.review_role.is_some())
        && !ledger.attempts.values().any(|attempt| {
            claim_still_active(attempt, current)
                && attempt.kickoff_reserved.as_deref() == Some(message_id)
        })
    {
        return Err(Error::invalid(
            "fenced",
            "the review claim ended before delivery; the reviewer was not messaged",
        ));
    }
    Ok(())
}

/// Observe the board without letting delayed rows retire newer custody.
/// An older generation, a same-generation null or different claim, or a
/// non-terminal row for a claim that already ended is ignored. Only a higher
/// generation retires the current delivery. Pending reassignment receipts
/// retain their original expected generation.
fn stamp(attempt: &mut Attempt, assignment: &Assignment) {
    if let Some(generation) = attempt.generation {
        let same_generation = assignment.generation == generation;
        let claim_regressed = same_generation
            && attempt.claim_id.is_some()
            && assignment.claim_id != attempt.claim_id;
        let reopened =
            same_generation && attempt_ended(&attempt.state) && !attempt_ended(&assignment.state);
        if assignment.generation < generation || claim_regressed || reopened {
            return;
        }
        if assignment.generation > generation {
            preserve_retry_lane_if_eligible(attempt, &assignment.state);
            retire_current_claim(attempt);
        }
    }
    if attempt.claim_id != assignment.claim_id {
        // A record may only be reported through the claim this session took.
        // Once the observed claim moves, a later holder must never become
        // reportable through the retired marker.
        attempt.session_profile = None;
    }
    attempt.assignment_id = Some(assignment.assignment_id.clone());
    attempt.generation = Some(assignment.generation);
    attempt.claim_id = assignment.claim_id.clone();
    attempt.state = assignment.state.clone();
    attempt.target = assignment.target.clone();
    if assignment.state == "running" {
        attempt.fenced = false;
    }
}

impl<H: CoordHttp> Coordinator<H> {
    pub fn new(http: H, org_id: String, ledger: PathBuf) -> Result<Self> {
        Self::open(http, org_id, ledger, None, None, String::new())
    }

    fn open(
        http: H,
        org_id: String,
        ledger: PathBuf,
        subject_id: Option<String>,
        issuer: Option<String>,
        audience: String,
    ) -> Result<Self> {
        if !hosted_id(&org_id) {
            return Err(Error::rejected("workspace id is not a hosted id"));
        }
        if let Some(subject) = &subject_id {
            if !hosted_id(subject) {
                return Err(Error::rejected(
                    "session subject is not a directory user id",
                ));
            }
        }
        let _lock = remote_cli::assignment_coordination_lock(
            &ledger,
            remote_cli::AssignmentCoordinationLock::Ledger,
            Instant::now() + Duration::from_secs(5),
        )?;
        Ok(Self {
            http,
            org_id,
            org_slug: None,
            ledger,
            subject_id,
            issuer,
            audience,
            delivery_guard: None,
            #[cfg(test)]
            before_reservation: None,
            #[cfg(test)]
            before_lane_open: None,
        })
    }

    fn with_ledger<T>(&self, body: impl FnOnce(&mut Ledger) -> Result<T>) -> Result<T> {
        let _lock = remote_cli::assignment_coordination_lock(
            &self.ledger,
            remote_cli::AssignmentCoordinationLock::Ledger,
            Instant::now() + Duration::from_secs(5),
        )?;
        let mut ledger = Ledger::load(&self.ledger, &self.org_id)?;
        let out = body(&mut ledger)?;
        ledger.save(&self.ledger, &self.org_id)?;
        Ok(out)
    }
    fn assignment_lock(&self, assignment: &str) -> Result<remote_cli::AssignmentCoordinationGuard> {
        remote_cli::assignment_coordination_lock(
            &self.ledger,
            remote_cli::AssignmentCoordinationLock::Assignment {
                organization: &self.org_id,
                assignment,
            },
            Instant::now() + Duration::from_secs(5),
        )
    }

    fn base(&self) -> String {
        assignment_prefix(&self.org_id)
    }
    fn ensure_active(&self) -> Result<()> {
        if self.delivery_guard.as_ref().is_some_and(|active| !active()) {
            return Err(Error::busy_coded(
                "binding_cancelled",
                "the original local workspace binding is no longer active",
            ));
        }
        Ok(())
    }

    fn exchange(&mut self, method: &str, path: &str, body: Option<&Value>) -> Result<Value> {
        if method == "POST" {
            self.ensure_active()?;
        }
        let reply = self.http.send(method, path, body)?;
        if method == "POST" {
            let code = reply.body.get("code").and_then(Value::as_str);
            return match (reply.status, code) {
                (200 | 201, _) => Ok(reply.body),
                (400, Some("invalid_request")) => Err(Error::invalid(
                    "invalid_request",
                    "the board refused this request body as invalid; nothing was recorded",
                )),
                (404, Some("not_found")) => Err(Error::invalid(
                    "api_missing",
                    "the requested hosted assignment was not found",
                )),
                (413, Some("payload_too_large")) => Err(Error::invalid(
                    "payload_too_large",
                    "the board refused this request body as too large",
                )),
                (
                    409,
                    Some("idempotency_conflict" | "hosted_execution_unavailable" | "not_claimable"),
                ) => Err(explain_409(&reply.body)),
                (409, Some("fenced")) if path.ends_with("/report") => Err(Error::unknown_coded(
                    "fenced",
                    assignment_unknown(&self.org_id, path, body).to_string(),
                )),
                _ => Err(assignment_unknown(&self.org_id, path, body)),
            };
        }
        if (300..400).contains(&reply.status) {
            return Err(Error::invalid(
                "redirect",
                "remote redirect refused; nothing was followed and nothing ran locally",
            ));
        }
        match reply.status {
            200 | 201 => Ok(reply.body),
            401 | 403 => Err(Error::rejected(
                "the hosted org refused this session — run `cadence login` again; nothing ran locally",
            )),
            400 => Err(Error::invalid(
                "invalid_request",
                "the board refused this request body as invalid; a field it does not know is the usual cause, and nothing was recorded",
            )),
            404 => Err(Error::invalid(
                "api_missing",
                "hosted local-assignment routes are not on this board yet; nothing ran locally and no container verb was sent",
            )),
            409 => Err(explain_409(&reply.body)),
            _ => Err(Error::invalid(
                "unavailable",
                "hosted assignment coordination is unavailable; nothing ran locally",
            )),
        }
    }

    fn parse_owned(&self, value: &Value) -> Result<Assignment> {
        let assignment = parse_assignment(value)?;
        if assignment.organization_id != self.org_id {
            return Err(Error::invalid(
                "cross_workspace",
                "the board returned another workspace; nothing ran locally",
            ));
        }
        Ok(assignment)
    }

    fn client_agent_id(&self) -> Result<String> {
        self.with_ledger(|ledger| Ok(ledger.client_agent_id.clone()))
    }

    fn stored_alias(&self) -> Result<Option<String>> {
        self.with_ledger(|ledger| Ok(ledger.alias.clone()))
    }
    pub fn configured_alias(&self) -> Result<Option<String>> {
        self.stored_alias()
    }

    pub fn bind_alias(&self, alias: &str) -> Result<String> {
        let alias = alias_name(alias)?;
        self.with_ledger(|ledger| {
            ledger.alias = Some(alias.clone());
            Ok(alias)
        })
    }

    fn default_target(&self) -> Result<Option<String>> {
        if self.stored_alias()?.is_none() {
            return Ok(None);
        }
        self.subject_id.clone().map(Some).ok_or_else(|| {
            Error::invalid(
                "config_required",
                "this workspace login has no directory subject, so dispatch cannot select you; nothing was sent",
            )
        })
    }

    fn queue(&mut self, issue: &str, action: &str, target: Option<&str>) -> Result<Assignment> {
        self.queue_profile(issue, action, target, None)
    }

    fn queue_profile(
        &mut self,
        issue: &str,
        action: &str,
        target: Option<&str>,
        profile: Option<&str>,
    ) -> Result<Assignment> {
        if !hosted_id(issue) {
            return Err(Error::rejected("issue id is not a hosted id"));
        }
        // Both start modes reserve their creation intent under the same issue lock.
        let _issue_lock = self.assignment_lock(issue)?;
        if self.repo_free_pending(issue)? {
            return Err(Error::rejected(
                "an unresolved repo-free creation exists for this issue; reconcile it first",
            ));
        }
        self.queue_kind_profile(issue, action, target, None, profile, false)
    }

    fn queue_kind(
        &mut self,
        issue: &str,
        action: &str,
        target: Option<&str>,
        kind: Option<&str>,
        first_create: bool,
    ) -> Result<Assignment> {
        self.queue_kind_profile(issue, action, target, kind, None, first_create)
    }

    fn queue_kind_profile(
        &mut self,
        issue: &str,
        action: &str,
        target: Option<&str>,
        kind: Option<&str>,
        profile: Option<&str>,
        first_create: bool,
    ) -> Result<Assignment> {
        if let Some(profile) = profile {
            if !prefixed_id(profile, "ap_") {
                return Err(Error::rejected(
                    "--profile must be a hosted profile id (ap_…)",
                ));
            }
        }
        let body = self.with_ledger(|ledger| {
            if !hosted_id(issue) {
                return Err(Error::rejected("issue id is not a hosted id"));
            }
            if let Some(target) = target {
                if !hosted_id(target) {
                    return Err(Error::rejected("--to must be a directory user id"));
                }
            }
            let key = attempt_key(issue, action, target);
            if ledger.attempts.values().any(|attempt| {
                attempt.issue_id == issue
                    && (attempt.retired_lane_guard
                        || attempt.reassign_fingerprint.as_deref() == Some("cancel"))
            }) {
                return Err(Error::rejected(format!(
                    "the previous cancellation for {issue} is not released or reconciled; \
                     inspect its original operation and lane before starting another assignment"
                )));
            }
            let assignment_id = ledger
                .create_aliases
                .get(&key)
                .map(|alias| alias.assignment_id.clone())
                .or_else(|| {
                    ledger
                        .attempts
                        .get(&key)
                        .and_then(|attempt| attempt.assignment_id.clone())
                });
            if let Some(id) = &assignment_id {
                normalize_assignment_rows(ledger, id)?;
            }
            if ledger.create_aliases.contains_key(&key) && ledger.attempts.contains_key(&key) {
                return Err(Error::rejected(
                    "the assignment creation receipt is ambiguous",
                ));
            }
            let custody_key = if let Some(alias) = ledger.create_aliases.get(&key) {
                ledger
                    .attempts
                    .iter()
                    .find(|(_, attempt)| {
                        attempt.assignment_id.as_deref() == Some(alias.assignment_id.as_str())
                            && attempt.issue_id == issue
                    })
                    .map(|(key, _)| key.clone())
                    .ok_or_else(|| Error::rejected("the assignment creation custody is missing"))?
            } else {
                key.clone()
            };
            let finished = ledger.attempts.get(&custody_key).is_some_and(|attempt| {
                matches!(attempt.state.as_str(), "result" | "failed" | "cancelled")
            });
            if finished {
                let previous_lane = ledger
                    .attempts
                    .get(&custody_key)
                    .and_then(|attempt| attempt.worktree.as_deref());
                if let Some(path) = previous_lane {
                    if recorded_lane_present(path) {
                        return Err(Error::rejected(format!(
                            "the previous finished lane for {issue} at {path:?} is not released; \
                             inspect it and use `cadence --org <workspace> issue finish \
                             {issue} --worktree <path>` before starting another assignment"
                        )));
                    }
                }
                if let Some(attempt) = ledger.attempts.remove(&custody_key) {
                    if let Some(id) = attempt.assignment_id {
                        ledger
                            .create_aliases
                            .retain(|_, alias| alias.assignment_id != id);
                    }
                }
            }
            let create_id = if let Some(alias) = ledger.create_aliases.get(&key) {
                alias.operation_id.clone()
            } else {
                ledger
                    .attempts
                    .entry(key)
                    .or_insert_with(|| Attempt {
                        operation_id: operation_id(),
                        issue_id: issue.to_string(),
                        action: action.to_string(),
                        target: target.map(str::to_string),
                        assignment_id: None,
                        generation: None,
                        claim_id: None,
                        state: "preparing".to_string(),
                        fenced: false,
                        reassign_operation_id: None,
                        reassign_fingerprint: None,
                        reassign_expected_generation: None,
                        worktree: None,
                        lane: None,
                        lane_claim: None,
                        lane_generation: None,
                        retired_lane_guard: false,
                        kickoff_message: None,
                        kickoff_reserved: None,
                        origin_claim_id: None,
                        origin_generation: None,
                        session_profile: None,
                        handoff: None,
                        lane_repo: None,
                        lane_alias: None,
                        lane_runner_id: None,
                        retry_lane: None,
                        retry_worktree: None,
                        retry_repo: None,
                    })
                    .operation_id
                    .clone()
            };
            let mut body = json!({
                "version": VERSION,
                "organization_id": self.org_id,
                "idempotency_key": create_id,
                "issue_id": issue,
                "action": action,
                "execution": "local",
                "identity_kind": "local_worker",
            });
            if let Some(target) = target {
                body["target"] = json!(target);
            }
            if let Some(kind) = kind {
                body["work_kind"] = json!(kind);
            }
            if let Some(profile) = profile {
                body["profile_id"] = json!(profile);
            }
            Ok(body)
        })?;
        let path = self.base();
        let value = match self.exchange("POST", &path, Some(&body)) {
            Ok(value) => value,
            Err(error)
                if kind.is_some() && first_create && error.code() == Some("invalid_request") =>
            {
                let key = attempt_key(issue, action, target);
                let removed = self.with_ledger(|ledger| {
                    if ledger.attempts.get(&key).is_some_and(|attempt| {
                        unbound_provisional(attempt)
                            && body["idempotency_key"].as_str()
                                == Some(attempt.operation_id.as_str())
                    }) {
                        ledger.attempts.remove(&key);
                        return Ok(true);
                    }
                    Ok(false)
                })?;
                if removed {
                    self.repo_free_remove(issue)?;
                }
                return Err(error);
            }
            Err(error) => return Err(error),
        };
        let assignment = self
            .parse_owned(&value)
            .map_err(|_| assignment_unknown(&self.org_id, &path, Some(&body)))?;
        if assignment.issue_id != issue
            || assignment.target.as_deref() != target
            || (kind.is_some()
                && (assignment.action != action || assignment.unsupported_kind.as_deref() != kind))
        {
            return Err(assignment_unknown(&self.org_id, &path, Some(&body)));
        }
        let key = attempt_key(issue, action, target);
        let creation_id = body["idempotency_key"]
            .as_str()
            .ok_or_else(|| Error::rejected("assignment creation receipt is missing"))?;
        self.with_ledger(|ledger| {
            let discovered_key = format!("discovered:{}", assignment.assignment_id);
            if let Some(discovered) = ledger.attempts.get(&discovered_key) {
                if discovered.assignment_id.as_deref() != Some(assignment.assignment_id.as_str())
                    || discovered.issue_id != issue
                    || discovered.action != assignment.action
                {
                    return Err(Error::rejected("the discovered assignment conflicts"));
                }
            }
            normalize_assignment_rows(ledger, &assignment.assignment_id)?;
            if let Some(alias) = ledger.create_aliases.get(&key) {
                if alias.operation_id != creation_id
                    || alias.assignment_id != assignment.assignment_id
                    || ledger.attempts.contains_key(&key)
                {
                    return Err(Error::rejected("the assignment creation receipt changed"));
                }
            } else {
                let attempt = ledger
                    .attempts
                    .get(&key)
                    .filter(|attempt| attempt.operation_id == creation_id)
                    .ok_or_else(|| Error::rejected("the assignment creation record changed"))?;
                if attempt.issue_id != issue
                    || attempt.action != action
                    || (attempt.assignment_id.is_none()
                        && (attempt.target.as_deref() != target || !unbound_provisional(attempt)))
                    || attempt
                        .assignment_id
                        .as_ref()
                        .is_some_and(|id| id != &assignment.assignment_id)
                {
                    return Err(Error::rejected(
                        "the provisional assignment custody changed",
                    ));
                }
                if attempt.assignment_id.is_none() {
                    let existing = ledger.attempts.iter().find_map(|(existing_key, existing)| {
                        (existing.assignment_id.as_deref()
                            == Some(assignment.assignment_id.as_str()))
                        .then(|| (existing_key.clone(), existing.issue_id == issue))
                    });
                    if let Some((existing_key, same_issue)) = existing {
                        if !same_issue {
                            return Err(Error::rejected("the existing assignment conflicts"));
                        }
                        if existing_key == discovered_key {
                            let mut discovered =
                                ledger.attempts.remove(&existing_key).ok_or_else(|| {
                                    Error::rejected("the discovered assignment disappeared")
                                })?;
                            discovered.operation_id = creation_id.to_string();
                            discovered.action = action.to_string();
                            ledger.attempts.insert(key.clone(), discovered);
                        } else {
                            ledger.attempts.remove(&key);
                            ledger.create_aliases.insert(
                                key.clone(),
                                CreateAlias {
                                    operation_id: creation_id.to_string(),
                                    assignment_id: assignment.assignment_id.clone(),
                                },
                            );
                        }
                    }
                }
            }
            let attempt = if ledger.create_aliases.contains_key(&key) {
                ledger.attempts.values_mut().find(|attempt| {
                    attempt.assignment_id.as_deref() == Some(assignment.assignment_id.as_str())
                        && attempt.issue_id == issue
                })
            } else {
                ledger.attempts.get_mut(&key)
            }
            .ok_or_else(|| Error::rejected("the assignment creation custody disappeared"))?;
            stamp(attempt, &assignment);
            Ok(())
        })
        .map_err(|error| {
            assignment_custody_failed(&self.org_id, "queue", &assignment, &body, error)
        })?;
        Ok(assignment)
    }

    fn list_state(&mut self, state: Option<&str>) -> Result<Vec<Assignment>> {
        let mut path = self.base();
        if let Some(state) = state {
            path.reserve(7 + state.len());
            path.push_str("?state=");
            path.push_str(state);
        }
        let value = self.exchange("GET", &path, None)?;
        if value.get("version").and_then(Value::as_str) != Some(VERSION) {
            return Err(Error::rejected(
                "assignment list is not the assignment contract",
            ));
        }
        let rows = value
            .get("assignments")
            .and_then(Value::as_array)
            .ok_or_else(|| Error::rejected("assignment list is missing"))?;
        rows.iter().map(|row| self.parse_owned(row)).collect()
    }
    /// Exhaust recovery before adopting its watermark. The ledger's original
    /// generation and claim fences also apply to every snapshot observation.
    fn snapshot(&mut self) -> Result<(u64, Vec<Assignment>)> {
        let mut watermark = None;
        let mut after: Option<String> = None;
        let mut rows = Vec::new();
        loop {
            let mut path = format!("{}/snapshot", self.base());
            if let (Some(after), Some(watermark)) = (&after, watermark) {
                path.push_str(&format!("?after_id={after}&watermark={watermark}"));
            }
            let value = self.exchange("GET", &path, None)?;
            let page_watermark = value["watermark"]
                .as_u64()
                .ok_or_else(|| Error::rejected("snapshot watermark is missing"))?;
            if value["version"].as_str() != Some(events::VERSION)
                || watermark.is_some_and(|prior| prior != page_watermark)
            {
                return Err(Error::rejected("snapshot contract or watermark changed"));
            }
            watermark = Some(page_watermark);
            let page = value["assignments"]
                .as_array()
                .filter(|page| page.len() <= 50)
                .ok_or_else(|| Error::rejected("snapshot page is invalid"))?;
            for item in page {
                let row = self.parse_owned(item)?;
                if after
                    .as_ref()
                    .is_some_and(|after| row.assignment_id <= *after)
                    || rows
                        .last()
                        .is_some_and(|prior: &Assignment| prior.assignment_id >= row.assignment_id)
                {
                    return Err(Error::rejected("snapshot did not advance"));
                }
                self.remember_discovered(&row)?;
                rows.push(row);
            }
            match &value["after_id"] {
                Value::Null => return Ok((page_watermark, rows)),
                Value::String(next)
                    if prefixed_id(next, "hla_")
                        && after.as_ref().is_none_or(|prior| next > prior)
                        && rows.last().is_some_and(|row| &row.assignment_id == next) =>
                {
                    after = Some(next.clone());
                }
                _ => return Err(Error::rejected("snapshot continuation is invalid")),
            }
        }
    }

    fn live_assignments(&mut self, resume_blocked: bool) -> Result<Vec<Assignment>> {
        let states = ["waiting", "queued", "running", "blocked"];
        let count = if resume_blocked { 4 } else { 3 };
        let mut rows = Vec::new();
        for &state in states.iter().take(count) {
            rows.extend(self.list_state(Some(state))?);
        }
        // A row can move between state queries. Keep the newest generation
        // and latest observation without copying assignment identities.
        let query_order = |state: &str| {
            states
                .iter()
                .position(|candidate| *candidate == state)
                .unwrap_or(0)
        };
        rows.sort_unstable_by(|left, right| {
            left.assignment_id
                .cmp(&right.assignment_id)
                .then_with(|| right.generation.cmp(&left.generation))
                .then_with(|| query_order(&right.state).cmp(&query_order(&left.state)))
        });
        rows.dedup_by(|next, prior| next.assignment_id == prior.assignment_id);
        Ok(rows)
    }

    fn claim(&mut self, assignment: &Assignment) -> Result<Assignment> {
        let client_agent_id = self.client_agent_id()?;
        self.claim_as(assignment, &client_agent_id)
    }

    /// Claim as an explicit client. A bound local alias uses its own stored
    /// id; a profile-scoped session (CAD-1964) uses one derived from the
    /// profile, so the board can tell the two apart and refuse a report from
    /// the wrong holder.
    fn claim_as(&mut self, assignment: &Assignment, client_agent_id: &str) -> Result<Assignment> {
        self.claim_with_profile(assignment, client_agent_id, None)
    }

    /// Claim naming the profile the session runs under. The profile is
    /// descriptive: the board still authorizes the human subject, the target
    /// and this generation, and a claim made without one keeps the existing
    /// registered-agent rule.
    fn claim_with_profile(
        &mut self,
        assignment: &Assignment,
        client_agent_id: &str,
        profile: Option<&str>,
    ) -> Result<Assignment> {
        self.claim_profile_kind(assignment, client_agent_id, profile, None, None)
    }

    fn claim_profile_kind(
        &mut self,
        assignment: &Assignment,
        client_agent_id: &str,
        profile: Option<&str>,
        kind: Option<&str>,
        session_key: Option<&str>,
    ) -> Result<Assignment> {
        if kind.is_none() {
            if let Some(refusal) = assignment.work_kind_refusal() {
                return Err(refusal);
            }
        } else if assignment.unsupported_kind.as_deref() != kind {
            return Err(Error::rejected(
                "assignment work kind does not match the requested kind",
            ));
        }
        self.remember_discovered(assignment)?;
        let mut body = json!({
            "version": VERSION,
            "organization_id": self.org_id,
            "expected_generation": assignment.generation,
            "client_agent_id": client_agent_id,
        });
        let mut expected_profile = profile.is_some();
        if let Some(profile) = profile {
            body["profile_id"] = json!(profile);
        }
        if let Some(kind) = kind {
            body["work_kind"] = json!(kind);
        }
        if let Some(key) = session_key {
            body["session_key"] = json!(key);
        }
        let fresh_claim = assignment.claim_id.is_none();
        let path = format!("{}/{}/claim", self.base(), assignment.assignment_id);
        let value = match self.exchange("POST", &path, Some(&body)) {
            Ok(value) => value,
            // A board that predates profile claims refuses the extra field as
            // an invalid body before any effect. The profile is descriptive,
            // never authority, so claiming without it is the same claim under
            // the same client id — say so, and keep the fence.
            Err(error)
                if kind.is_none()
                    && profile.is_some()
                    && error.code() == Some("invalid_request") =>
            {
                eprintln!(
                    "cadence: this board does not accept a profile on a claim; claiming without \
                     it — the profile is not recorded here"
                );
                expected_profile = false;
                let retry = json!({
                    "version": VERSION,
                    "organization_id": self.org_id,
                    "expected_generation": assignment.generation,
                    "client_agent_id": client_agent_id,
                });
                self.exchange("POST", &path, Some(&retry))?
            }
            Err(error) => return Err(error),
        };
        let claimed = self
            .parse_owned(&value)
            .map_err(|_| assignment_unknown(&self.org_id, &path, Some(&body)))?;
        if expected_profile
            && profile.is_some_and(|profile| {
                value.get("profile_id").and_then(Value::as_str) != Some(profile)
            })
        {
            return Err(assignment_unknown(&self.org_id, &path, Some(&body)));
        }
        if claimed.assignment_id != assignment.assignment_id
            || claimed.generation != assignment.generation
            || claimed.issue_id != assignment.issue_id
            || claimed.client_agent_id.as_deref() != Some(client_agent_id)
            || claimed.claim_id.is_none()
            || claimed.state != "running"
            || kind.is_some_and(|kind| claimed.unsupported_kind.as_deref() != Some(kind))
            || session_key.is_some_and(|key| claimed.session_key.as_deref() != Some(key))
            || (kind.is_some() && claimed.reported_head_sha.is_some())
            || (kind.is_some()
                && (claimed.action != assignment.action || claimed.target != assignment.target))
        {
            return Err(assignment_unknown(&self.org_id, &path, Some(&body)));
        }
        self.with_ledger(|ledger| {
            let mut found = false;
            for attempt in ledger.attempts.values_mut() {
                if attempt.assignment_id.as_deref() == Some(claimed.assignment_id.as_str())
                    || (attempt.assignment_id.is_none()
                        && attempt.issue_id == claimed.issue_id
                        && attempt.action == claimed.action
                        && attempt.target == claimed.target)
                {
                    stamp(attempt, &claimed);
                    found = true;
                }
            }
            if !found {
                let mut attempt = Attempt {
                    operation_id: operation_id(),
                    issue_id: claimed.issue_id.clone(),
                    action: claimed.action.clone(),
                    target: None,
                    assignment_id: None,
                    generation: None,
                    claim_id: None,
                    state: "discovered".to_string(),
                    fenced: false,
                    reassign_operation_id: None,
                    reassign_fingerprint: None,
                    reassign_expected_generation: None,
                    worktree: None,
                    lane: None,
                    lane_claim: None,
                    lane_generation: None,
                    retired_lane_guard: false,
                    kickoff_message: None,
                    kickoff_reserved: None,
                    origin_claim_id: None,
                    origin_generation: None,
                    session_profile: None,
                    handoff: None,
                    lane_repo: None,
                    lane_alias: None,
                    lane_runner_id: None,
                    retry_lane: None,
                    retry_worktree: None,
                    retry_repo: None,
                };
                stamp(&mut attempt, &claimed);
                ledger
                    .attempts
                    .insert(format!("discovered:{}", claimed.assignment_id), attempt);
            }
            // Only a claim this client just acquired can be proven never to
            // have been handed off. A replay of a claim already on the board —
            // legacy, another ledger or a restart — leaves the marker absent.
            if fresh_claim {
                let claim = claimed.claim_id.as_deref().ok_or_else(|| {
                    Error::rejected("the claim has no id; provenance was not recorded")
                })?;
                for attempt in ledger.attempts.values_mut() {
                    if attempt.assignment_id.as_deref() == Some(claimed.assignment_id.as_str())
                        && attempt.claim_id.as_deref() == Some(claim)
                    {
                        attempt.handoff = Some(Handoff {
                            claim_id: claim.to_string(),
                            generation: claimed.generation,
                            external: profile.is_some(),
                        });
                    }
                }
            }
            Ok(())
        })
        .map_err(|error| {
            assignment_custody_failed(&self.org_id, "claim", &claimed, &body, error)
        })?;
        // The confirmed row is authoritative, but must never start unsupported work.
        if kind.is_none() {
            if let Some(refusal) = claimed.confirmed_kind_refusal("claim") {
                return Err(refusal);
            }
        }
        Ok(claimed)
    }

    /// Record a board row before claim, reassign, or delivery. A known row
    /// is stamped again, including when another process already claimed the
    /// replacement, so the old kickoff is not treated as delivered.
    fn remember_discovered(&self, assignment: &Assignment) -> Result<()> {
        self.with_ledger(|ledger| {
            let mut found = false;
            for attempt in ledger.attempts.values_mut() {
                if attempt.assignment_id.as_deref() == Some(assignment.assignment_id.as_str()) {
                    stamp(attempt, assignment);
                    found = true;
                }
            }
            if found {
                return Ok(());
            }
            let mut attempt = Attempt {
                operation_id: operation_id(),
                issue_id: assignment.issue_id.clone(),
                action: assignment.action.clone(),
                target: assignment.target.clone(),
                assignment_id: None,
                generation: None,
                claim_id: None,
                state: "discovered".to_string(),
                fenced: false,
                reassign_operation_id: None,
                reassign_fingerprint: None,
                reassign_expected_generation: None,
                worktree: None,
                lane: None,
                lane_claim: None,
                lane_generation: None,
                retired_lane_guard: false,
                kickoff_message: None,
                kickoff_reserved: None,
                origin_claim_id: None,
                origin_generation: None,
                session_profile: None,
                handoff: None,
                lane_repo: None,
                lane_alias: None,
                lane_runner_id: None,
                retry_lane: None,
                retry_worktree: None,
                retry_repo: None,
            };
            stamp(&mut attempt, assignment);
            ledger
                .attempts
                .insert(format!("discovered:{}", assignment.assignment_id), attempt);
            Ok(())
        })
    }
}

#[cfg(test)]
#[path = "local_assignment/assignment_contract_tests.rs"]
mod assignment_contract_tests;

// Independently authored CAD-2009 acceptance; implementers must not weaken it.
// Runs only synthetic loopback HTTP through real BoardHttp and Coordinator.
#[cfg(all(test, unix))]
mod cad2009_assignment_acceptance {
    use super::*;
    use std::io::{BufRead, BufReader};
    use std::net::{Shutdown, TcpListener, TcpStream};
    use std::os::fd::AsRawFd;
    use std::os::unix::net::UnixStream;
    use std::sync::{Arc, Mutex};

    const ORG: &str = "ws_synthetic";
    const ID: &str = "hla_00000000-0000-4000-8000-000000000001";
    const CLAIM: &str = "hlc_00000000-0000-4000-8000-000000000002";
    const SHA: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
    const TEXT: &str = "Independent synthetic result";

    #[derive(Clone, Copy, Debug)]
    enum Mutation {
        Report,
        Reassign,
        Cancel,
    }
    #[derive(Clone, Copy, Debug)]
    enum Answer {
        Lost,
        Unauthorized,
        Forbidden,
        ReloadUnavailable,
        InvalidJson,
        Truncated,
    }

    fn original() -> Value {
        json!({
            "version": VERSION, "assignment_id": ID, "organization_id": ORG,
            "issue_id": "SYN-1", "action": "dispatch", "execution": "local",
            "state": "running", "generation": 1, "claim_id": CLAIM,
            "target": "user_target", "created_by_subject_id": "user_caller",
            "client_agent_id": "local_selected_actor", "guidance": null,
            "reported_head_sha": null, "text": null
        })
    }

    fn committed(mutation: Mutation) -> Value {
        let mut value = original();
        match mutation {
            Mutation::Report => {
                value["state"] = json!("result");
                value["text"] = json!(TEXT);
                value["reported_head_sha"] = json!(SHA);
            }
            Mutation::Reassign | Mutation::Cancel => {
                value["generation"] = json!(2);
                value["claim_id"] = Value::Null;
                value["client_agent_id"] = Value::Null;
                value["state"] = json!(if matches!(mutation, Mutation::Cancel) {
                    "cancelled"
                } else {
                    "queued"
                });
                if matches!(mutation, Mutation::Reassign) {
                    value["target"] = json!("user_next");
                }
            }
        }
        value
    }

    #[derive(Debug)]
    struct Request {
        method: String,
        path: String,
        body: Vec<u8>,
    }

    fn request(stream: &TcpStream) -> Request {
        stream
            .set_read_timeout(Some(Duration::from_secs(2)))
            .unwrap();
        stream
            .set_write_timeout(Some(Duration::from_secs(2)))
            .unwrap();
        let mut reader = BufReader::new(stream);
        let mut line = String::new();
        reader.read_line(&mut line).unwrap();
        let fields: Vec<_> = line.split_whitespace().collect();
        assert_eq!(fields.len(), 3, "invalid synthetic request line");
        let method = fields[0].to_owned();
        let path = fields[1].to_owned();
        let mut length = 0;
        let mut header_bytes = line.len();
        loop {
            line.clear();
            assert_ne!(
                reader.read_line(&mut line).unwrap(),
                0,
                "incomplete HTTP headers"
            );
            header_bytes += line.len();
            assert!(header_bytes <= 16_384, "unbounded HTTP headers");
            if line == "\r\n" {
                break;
            }
            let (name, value) = line.split_once(':').expect("HTTP header");
            if name.eq_ignore_ascii_case("content-length") {
                length = value.trim().parse::<usize>().unwrap();
            }
            assert!(
                !name.eq_ignore_ascii_case("transfer-encoding"),
                "fixture expects ureq's finite JSON body"
            );
        }
        assert!(length <= 8192, "producer request body bound");
        let mut body = vec![0; length];
        reader.read_exact(&mut body).unwrap();
        Request { method, path, body }
    }

    fn response(mut stream: &TcpStream, status: u16, body: &[u8], length: usize) {
        write!(stream, "HTTP/1.1 {status} Synthetic\r\nContent-Type: application/json\r\nContent-Length: {length}\r\nConnection: close\r\n\r\n").unwrap();
        stream.write_all(body).unwrap();
        stream.flush().unwrap();
    }

    fn verify_mutation(request: &Request, mutation: Mutation) {
        assert_eq!(request.method, "POST");
        let suffix = if matches!(mutation, Mutation::Report) {
            "report"
        } else {
            "reassign"
        };
        assert_eq!(
            request.path,
            format!("{}/{ID}/{suffix}", assignment_prefix(ORG))
        );
        let body: Value = serde_json::from_slice(&request.body).unwrap();
        // Exact current producer keys, not a source-text or error-echo check.
        let expected = match mutation {
            Mutation::Report => json!({"version": VERSION, "organization_id": ORG,
                "expected_generation": 1, "claim_id": CLAIM, "state": "result",
                "text": TEXT, "reported_head_sha": SHA}),
            Mutation::Reassign | Mutation::Cancel => {
                let operation = body["operation_id"].as_str().expect("durable operation id");
                assert!(!operation.is_empty() && operation.encode_utf16().count() <= 120);
                let mut expected = json!({"version": VERSION, "organization_id": ORG,
                    "expected_generation": 1, "operation_id": operation});
                if matches!(mutation, Mutation::Cancel) {
                    expected["cancel"] = json!(true);
                } else {
                    expected["target"] = json!("user_next");
                }
                expected
            }
        };
        assert_eq!(body, expected);
    }

    struct Fixture {
        endpoint: String,
        done: UnixStream,
        worker: std::thread::JoinHandle<(usize, usize)>,
    }

    impl Fixture {
        fn start(mutation: Mutation, answer: Answer, read_only: bool) -> Self {
            let listener = TcpListener::bind("127.0.0.1:0").unwrap();
            listener.set_nonblocking(true).unwrap();
            let endpoint = format!("http://{}", listener.local_addr().unwrap());
            let (done, completion) = UnixStream::pair().unwrap();
            let worker = std::thread::spawn(move || {
                let deadline = Instant::now() + Duration::from_secs(30);
                let mut posts = 0;
                let mut gets = 0;
                let mut state = original();
                loop {
                    let remaining = deadline.saturating_duration_since(Instant::now());
                    assert!(
                        !remaining.is_zero(),
                        "client did not complete bounded fixture work"
                    );
                    let mut fds = [
                        libc::pollfd {
                            fd: listener.as_raw_fd(),
                            events: libc::POLLIN,
                            revents: 0,
                        },
                        libc::pollfd {
                            fd: completion.as_raw_fd(),
                            events: libc::POLLIN,
                            revents: 0,
                        },
                    ];
                    // SAFETY: both descriptors are live and the array is writable for poll.
                    let ready = unsafe {
                        libc::poll(
                            fds.as_mut_ptr(),
                            2,
                            remaining.as_millis().clamp(1, i32::MAX as u128) as i32,
                        )
                    };
                    if ready < 0 {
                        assert_eq!(
                            std::io::Error::last_os_error().kind(),
                            std::io::ErrorKind::Interrupted
                        );
                        continue;
                    }
                    assert!(ready > 0, "fixture deadline elapsed");
                    // Drain queued requests before honoring completion: a replay is not hidden
                    // by a racing client return. Every connection closes; there is no pool race.
                    if fds[0].revents & libc::POLLIN != 0 {
                        let (stream, _) = listener.accept().unwrap();
                        let req = request(&stream);
                        assert!(posts + gets < 8, "automatic replay exceeded fixture budget");
                        if req.method == "POST" {
                            posts += 1;
                            verify_mutation(&req, mutation);
                            // The independent synthetic producer commits before choosing its
                            // response. GET below reads this state, not the submitted JSON.
                            state = committed(mutation);
                            match answer {
                                Answer::Lost => {}
                                Answer::Unauthorized => response(
                                    &stream,
                                    401,
                                    br#"{"ok":false,"code":"unauthorized"}"#,
                                    34,
                                ),
                                Answer::Forbidden => {
                                    let bytes = br#"{"ok":false,"code":"forbidden"}"#;
                                    response(&stream, 403, bytes, bytes.len());
                                }
                                Answer::ReloadUnavailable => {
                                    let bytes = br#"{"ok":false,"code":"capability_unavailable"}"#;
                                    response(&stream, 503, bytes, bytes.len());
                                }
                                Answer::InvalidJson => response(&stream, 200, b"{", 1),
                                Answer::Truncated => response(&stream, 200, b"{", 100),
                            }
                        } else {
                            gets += 1;
                            assert_eq!(req.method, "GET");
                            assert_eq!(req.path, assignment_prefix(ORG));
                            assert!(req.body.is_empty());
                            if read_only {
                                let bytes = br#"{"ok":false,"code":"unauthorized"}"#;
                                response(&stream, 401, bytes, bytes.len());
                            } else {
                                let bytes = serde_json::to_vec(
                                    &json!({"version": VERSION, "assignments": [state.clone()]}),
                                )
                                .unwrap();
                                response(&stream, 200, &bytes, bytes.len());
                            }
                        }
                        stream.shutdown(Shutdown::Both).unwrap();
                    } else if fds[1].revents & (libc::POLLIN | libc::POLLHUP) != 0 {
                        return (posts, gets);
                    } else {
                        panic!("unexpected fixture poll events");
                    }
                }
            });
            Self {
                endpoint,
                done,
                worker,
            }
        }

        fn finish(mut self) -> (usize, usize) {
            self.done.write_all(b"done").unwrap();
            self.worker.join().expect("bounded synthetic producer")
        }
    }

    struct ObservedHttp {
        inner: http::BoardHttp,
        calls: Arc<Mutex<Vec<String>>>,
    }
    impl CoordHttp for ObservedHttp {
        fn send(&mut self, method: &str, path: &str, body: Option<&Value>) -> Result<Reply> {
            self.calls.lock().unwrap().push(method.to_owned());
            self.inner.send(method, path, body)
        }
    }

    fn coordinator(
        endpoint: &str,
        dir: &Path,
        bearer: String,
    ) -> (Coordinator<ObservedHttp>, Arc<Mutex<Vec<String>>>) {
        fs::set_permissions(dir, fs::Permissions::from_mode(0o700)).unwrap();
        let calls = Arc::new(Mutex::new(Vec::new()));
        let http = http::BoardHttp::from_parts(
            endpoint.to_owned(),
            ORG.to_owned(),
            bearer,
            dir.to_path_buf(),
            Some("user_target".into()),
            Some("https://issuer.board.localhost".into()),
        );
        let coord = Coordinator::open(
            ObservedHttp {
                inner: http,
                calls: calls.clone(),
            },
            ORG.to_owned(),
            dir.to_path_buf(),
            Some("user_target".into()),
            Some("https://issuer.board.localhost".into()),
            endpoint.to_owned(),
        )
        .unwrap();
        let assignment = parse_assignment(&original()).unwrap();
        coord.remember_discovered(&assignment).unwrap();
        coord.reserve_kickoff(&assignment).unwrap();
        (coord, calls)
    }

    fn invoke(coord: &mut Coordinator<ObservedHttp>, mutation: Mutation) -> Result<Value> {
        match mutation {
            Mutation::Report => coord.report(ID, "result", Some(TEXT), Some(SHA)),
            Mutation::Reassign => coord.reassign(ID, Some("user_next"), false),
            Mutation::Cancel => coord.reassign(ID, None, true),
        }
    }

    include!("local_assignment/cad2009_activation_acceptance.rs");
    include!("local_assignment/cad2009_confirmed_custody_acceptance.rs");
    include!("local_assignment/cad2096_queue_custody_authored_acceptance.rs");

    /// CAD-2096: the confirmed-but-unsaved queue attempt keeps its durable
    /// key, so the retry after the local fault is repaired reuses it and the
    /// board can deduplicate, instead of creating a second assignment.
    struct Cad2096RetryTransport {
        lock: PathBuf,
        keys: Vec<String>,
        break_first_lock: bool,
    }

    impl CoordHttp for Cad2096RetryTransport {
        fn send(&mut self, method: &str, path: &str, body: Option<&Value>) -> Result<Reply> {
            assert_eq!(method, "POST");
            assert_eq!(path, assignment_prefix(ORG));
            let key = body.expect("queue body")["idempotency_key"]
                .as_str()
                .expect("durable key")
                .to_owned();
            self.keys.push(key);
            if self.break_first_lock {
                self.break_first_lock = false;
                fs::remove_file(&self.lock).unwrap();
                fs::create_dir(&self.lock).unwrap();
            }
            let mut receipt = original();
            receipt["state"] = json!("queued");
            Ok(Reply {
                status: 200,
                body: receipt,
            })
        }
    }

    #[test]
    fn cad2096_queue_retry_reuses_the_persisted_operation_key() {
        let authority = tempfile::tempdir().unwrap();
        fs::set_permissions(authority.path(), fs::Permissions::from_mode(0o700)).unwrap();
        let lock = authority.path().join(".cli-local-assign.lock");
        let transport = Cad2096RetryTransport {
            lock: lock.clone(),
            keys: Vec::new(),
            break_first_lock: true,
        };
        let mut coord = Coordinator::new(transport, ORG.into(), authority.path().into()).unwrap();
        assert!(coord
            .queue("SYN-1", "dispatch", Some("user_target"))
            .is_err());
        fs::remove_dir(&lock).unwrap();
        assert!(coord
            .queue("SYN-1", "dispatch", Some("user_target"))
            .is_ok());
        assert_eq!(
            coord.http.keys.len(),
            2,
            "the retry either skipped or replayed the POST"
        );
        assert_eq!(
            coord.http.keys[0], coord.http.keys[1],
            "the retry must reuse the persisted operation key"
        );
    }

    fn exercise(mutation: Mutation) {
        for answer in [
            Answer::Lost,
            Answer::Unauthorized,
            Answer::Forbidden,
            Answer::ReloadUnavailable,
            Answer::InvalidJson,
            Answer::Truncated,
        ] {
            let dir = tempfile::tempdir().unwrap();
            let fixture = Fixture::start(mutation, answer, false);
            let (mut coord, calls) = coordinator(
                &fixture.endpoint,
                dir.path(),
                format!("hct_{}", "a".repeat(43)),
            );
            let outcome = invoke(&mut coord, mutation);
            // Reconcile explicitly by READ in the same workspace, never by replay.
            let readback = coord.status();
            let counts = fixture.finish();
            assert_eq!(
                counts,
                (1, 1),
                "{mutation:?} / {answer:?}: exactly one POST and one explicit GET"
            );
            assert_eq!(
                *calls.lock().unwrap(),
                vec!["POST", "GET"],
                "no hidden coordinator replay"
            );
            // Coordinator::status serializes Assignment::to_json, which adds
            // profile_id: null; keep the producer wire fixture unchanged.
            let mut expected_readback = committed(mutation);
            expected_readback["profile_id"] = Value::Null;
            assert_eq!(readback.unwrap()["assignments"], json!([expected_readback]));
            let error = outcome.expect_err("unproved mutation response must not be success");
            assert_eq!(
                error.kind(),
                "unknown",
                "{mutation:?} / {answer:?}: {error}"
            );
            let guidance = error.to_string();
            let lower = guidance.to_lowercase();
            assert!(
                guidance.contains(ORG) && guidance.contains(ID),
                "reconciliation must pin the same workspace AND assignment: {guidance}"
            );
            assert!(
                lower.contains("check")
                    || lower.contains("inspect")
                    || lower.contains("reconcil")
                    || lower.contains("status"),
                "missing read/reconciliation direction: {guidance}"
            );
            assert!(
                lower.contains("retry") || lower.contains("replay"),
                "must warn against blind replay: {guidance}"
            );
            for false_claim in [
                "nothing was recorded",
                "nothing was stored",
                "nothing was sent",
                "not written",
                "nothing ran locally",
            ] {
                assert!(
                    !lower.contains(false_claim),
                    "post-commit false certainty: {guidance}"
                );
            }
        }
    }

    #[test]
    fn cad2009_report_lost_and_postcommit_answers_require_reconciliation() {
        exercise(Mutation::Report);
    }
    #[test]
    fn cad2009_reassign_lost_and_postcommit_answers_require_reconciliation() {
        exercise(Mutation::Reassign);
    }
    #[test]
    fn cad2009_cancel_lost_and_postcommit_answers_require_reconciliation() {
        exercise(Mutation::Cancel);
    }

    #[test]
    fn cad2009_assignment_predispatch_credential_refusal_is_not_unknown() {
        let dir = tempfile::tempdir().unwrap();
        let fixture = Fixture::start(Mutation::Report, Answer::Lost, false);
        let (mut coord, calls) = coordinator(
            &fixture.endpoint,
            dir.path(),
            "invalid-synthetic-credential".into(),
        );
        let outcome = invoke(&mut coord, Mutation::Report);
        assert_eq!(
            fixture.finish(),
            (0, 0),
            "credential validation must precede HTTP"
        );
        assert_eq!(*calls.lock().unwrap(), vec!["POST"]);
        assert_eq!(
            outcome.unwrap_err().kind(),
            "rejected",
            "a proven local refusal must retain certainty"
        );
    }

    #[test]
    fn cad2009_assignment_readonly_authorization_failure_is_not_unknown() {
        let dir = tempfile::tempdir().unwrap();
        let fixture = Fixture::start(Mutation::Report, Answer::Unauthorized, true);
        let (mut coord, calls) = coordinator(
            &fixture.endpoint,
            dir.path(),
            format!("hct_{}", "a".repeat(43)),
        );
        let outcome = coord.status();
        assert_eq!(fixture.finish(), (0, 1));
        assert_eq!(*calls.lock().unwrap(), vec!["GET"]);
        assert_eq!(
            outcome.unwrap_err().kind(),
            "rejected",
            "read-only refusal is not an uncertain mutation"
        );
    }

    #[test]
    fn dispatch_with_profile_sends_profile_id_and_rejects_malformed_profile() {
        use std::cell::RefCell;
        use std::rc::Rc;

        #[derive(Default)]
        struct NoHttp;
        impl CoordHttp for NoHttp {
            fn send(&mut self, _method: &str, _path: &str, _body: Option<&Value>) -> Result<Reply> {
                panic!("malformed profile must fail before HTTP")
            }
        }

        let dir = tempfile::tempdir().unwrap();
        let ledger = dir.path().join("ledger");
        fs::create_dir_all(&ledger).unwrap();
        fs::set_permissions(&ledger, PermissionsExt::from_mode(0o700)).unwrap();
        let mut no_calls = Coordinator::new(NoHttp, "ws_dispatch".into(), ledger.clone()).unwrap();
        let err = no_calls
            .dispatch("CAD-1", Some("user_1"), Some("not_a_profile"))
            .unwrap_err();
        assert_eq!(err.kind(), "rejected");

        struct CaptureCreate {
            seen_profile: Rc<RefCell<Option<String>>>,
        }
        impl CoordHttp for CaptureCreate {
            fn send(&mut self, method: &str, _path: &str, body: Option<&Value>) -> Result<Reply> {
                assert_eq!(method, "POST");
                let req = body.unwrap();
                *self.seen_profile.borrow_mut() = req
                    .get("profile_id")
                    .and_then(Value::as_str)
                    .map(str::to_string);
                Ok(Reply {
                    status: 201,
                    body: json!({
                        "version": VERSION,
                        "assignment_id": "hla_00000000-0000-4000-8000-000000000091",
                        "organization_id": "ws_dispatch",
                        "issue_id": "CAD-1",
                        "action": "dispatch",
                        "execution": "local",
                        "state": "queued",
                        "generation": 1,
                        "claim_id": null,
                        "target": "user_1",
                        "created_by_subject_id": "user_owner",
                        "client_agent_id": null,
                        "profile_id": "ap_00000000-0000-4000-8000-000000000001",
                        "guidance": null,
                        "reported_head_sha": null,
                        "text": null,
                    }),
                })
            }
        }
        let seen = Rc::new(RefCell::new(None));
        let mut coord = Coordinator::open(
            CaptureCreate {
                seen_profile: Rc::clone(&seen),
            },
            "ws_dispatch".into(),
            ledger,
            Some("user_owner".into()),
            Some("https://board.test".into()),
            "https://board.test".into(),
        )
        .unwrap();
        let out = coord
            .dispatch(
                "CAD-1",
                Some("user_1"),
                Some("ap_00000000-0000-4000-8000-000000000001"),
            )
            .unwrap();
        assert_eq!(
            seen.borrow().as_deref(),
            Some("ap_00000000-0000-4000-8000-000000000001")
        );
        assert_eq!(
            out.get("profile_id").and_then(Value::as_str),
            Some("ap_00000000-0000-4000-8000-000000000001")
        );
    }

    #[test]
    fn start_session_writes_task_bundle_outside_worktree_and_returns_summary() {
        let temp = tempfile::tempdir().unwrap();
        let repo = temp.path().join("repo");
        let ledger = temp.path().join("ledger");
        fs::create_dir_all(&repo).unwrap();
        fs::create_dir_all(&ledger).unwrap();
        fs::set_permissions(&ledger, PermissionsExt::from_mode(0o700)).unwrap();
        let git = |args: &[&str]| {
            let status = Command::new("git")
                .args(["-C", repo.to_str().unwrap()])
                .args(args)
                .status()
                .unwrap();
            assert!(status.success(), "git {args:?}");
        };
        git(&["init", "-b", "main"]);
        git(&["config", "user.name", "Test"]);
        git(&["config", "user.email", "test@example.com"]);
        fs::write(repo.join("README.md"), "hello\n").unwrap();
        fs::write(repo.join(".gitignore"), ".env\n").unwrap();
        git(&["add", "."]);
        git(&["commit", "-m", "init"]);

        let profile_id = "ap_00000000-0000-4000-8000-000000000077";
        let assignment_id = "hla_00000000-0000-4000-8000-000000000078";
        struct SessionBundleHttp {
            profile_id: String,
            assignment_id: String,
        }
        impl CoordHttp for SessionBundleHttp {
            fn send(&mut self, method: &str, path: &str, _body: Option<&Value>) -> Result<Reply> {
                if method == "GET" {
                    return Ok(Reply {
                        status: 200,
                        body: json!({
                            "version": VERSION,
                            "assignments": [{
                                "version": VERSION,
                                "assignment_id": self.assignment_id,
                                "organization_id": "ws_sess",
                                "issue_id": "CAD-77",
                                "action": "start",
                                "execution": "local",
                                "state": "queued",
                                "generation": 1,
                                "claim_id": null,
                                "target": "user_1",
                                "created_by_subject_id": "user_1",
                                "client_agent_id": null,
                                "guidance": null,
                                "reported_head_sha": null,
                                "text": null
                            }]
                        }),
                    });
                }
                if method == "POST" && path.ends_with("/claim") {
                    return Ok(Reply {
                        status: 200,
                        body: json!({
                            "version": VERSION,
                            "assignment_id": self.assignment_id,
                            "organization_id": "ws_sess",
                            "issue_id": "CAD-77",
                            "action": "start",
                            "execution": "local",
                            "state": "running",
                            "generation": 1,
                            "claim_id": "hlc_00000000-0000-4000-8000-000000000079",
                            "target": "user_1",
                            "created_by_subject_id": "user_1",
                            "client_agent_id": session_client_agent_id(&self.profile_id),
                            "profile_id": self.profile_id,
                            "guidance": null,
                            "reported_head_sha": null,
                            "text": null,
                            "references": { "issue_id": "CAD-77" },
                            "task_bundle": {
                                "schema_version": "cadence-task-bundle.v1",
                                "assignment_kind": "worker",
                                "assignment_id": self.assignment_id,
                                "organization_id": "ws_sess",
                                "project": "cadence",
                                "issue_id": "CAD-77",
                                "profile": {
                                    "id": self.profile_id,
                                    "revision": 1,
                                    "name": "Dev",
                                    "role": "developer",
                                    "model": "inherit",
                                    "skills": ["cadence"]
                                },
                                "tools": {
                                    "allowed_apps": ["github"],
                                    "enabled_tools": ["cadence_writes"],
                                    "disabled_tools": []
                                },
                                "context": {
                                    "project": { "key": "cadence", "name": "Cadence", "preset": "software", "goal": "Ship" },
                                    "ticket": { "id": "CAD-77", "title": "Hydrate session", "status": "in_progress", "acceptance": { "done": 0, "total": 1 } },
                                    "company": { "available": true, "summary": "Company policy summary" },
                                    "prior_reviews": []
                                },
                                "skills": {
                                    "untrusted": true,
                                    "truncated": false,
                                    "skills": [{ "name": "cadence", "description": "Use cadence", "body": "Full skill body", "references": [] }]
                                },
                                "memory": { "untrusted": true, "profile": { "available": true, "pages": [] }, "project": { "available": false, "reason": "none" } },
                                "subagent_policy": { "allowed": true, "mode": "native_read_write", "max_depth": 1, "notes": "Worker notes" }
                            }
                        }),
                    });
                }
                panic!("unexpected HTTP {method} {path}");
            }
        }

        let mut coord = Coordinator::open(
            SessionBundleHttp {
                profile_id: profile_id.into(),
                assignment_id: assignment_id.into(),
            },
            "ws_sess".into(),
            ledger.clone(),
            Some("user_1".into()),
            Some("https://board.test".into()),
            "https://board.test".into(),
        )
        .unwrap();
        let receipt = coord
            .start_session("CAD-77", &repo, None, profile_id, None)
            .unwrap();
        let bundle_path = PathBuf::from(receipt["task_bundle_path"].as_str().unwrap());
        let skills_dir = PathBuf::from(receipt["task_bundle_skills_dir"].as_str().unwrap());
        let context_dir = PathBuf::from(receipt["task_bundle_context_dir"].as_str().unwrap());
        let worktree_path = PathBuf::from(receipt["worktree"].as_str().unwrap());
        assert!(bundle_path.exists());
        assert!(skills_dir.join("cadence.md").exists());
        assert!(context_dir.join("company.md").exists());
        assert!(!bundle_path.starts_with(&worktree_path));
        assert!(!skills_dir.starts_with(&worktree_path));
        assert!(!context_dir.starts_with(&worktree_path));
        assert_eq!(receipt["task_bundle_summary"]["profile_id"], profile_id);
        assert_eq!(receipt["task_bundle_summary"]["skills"], json!(["cadence"]));
        assert_eq!(
            receipt["task_bundle_summary"]["memory_available"]["profile"],
            json!(true)
        );
        let status_out = Command::new("git")
            .args(["-C", worktree_path.to_str().unwrap(), "status", "--short"])
            .output()
            .unwrap();
        assert!(
            status_out.stdout.is_empty(),
            "worktree must stay clean: {}",
            String::from_utf8_lossy(&status_out.stdout)
        );
    }
}
