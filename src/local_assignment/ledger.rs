use std::collections::BTreeMap;
use std::fs::{self, File, OpenOptions};
use std::io::{Read, Write};
use std::os::unix::fs::{MetadataExt, OpenOptionsExt};
use std::path::Path;

use serde::{Deserialize, Serialize};
use serde_json::Value;
use uuid::Uuid;

use super::*;
use crate::error::{Error, Result};

#[derive(Clone)]
pub(crate) struct Assignment {
    pub(crate) assignment_id: String,
    pub(crate) organization_id: String,
    pub(crate) issue_id: String,
    pub(crate) action: String,
    pub(crate) execution: String,
    pub(crate) state: String,
    pub(crate) generation: u64,
    pub(crate) claim_id: Option<String>,
    pub(crate) target: Option<String>,
    pub(crate) created_by_subject_id: String,
    pub(crate) client_agent_id: Option<String>,
    /// The profile the board recorded for this claim, when it recorded one.
    pub(crate) profile_id: Option<String>,
    pub(crate) session_key: Option<String>,
    pub(crate) deliverable: Option<Value>,
    pub(crate) target_agent_id: Option<String>,
    pub(crate) spawn: Option<SpawnSpec>,
    pub(crate) resume: Option<ResumeSpec>,
    pub(crate) task_bundle: Option<Value>,
    pub(crate) guidance: Option<Value>,
    pub(crate) reported_head_sha: Option<String>,
    pub(crate) text: Option<String>,
    /// The board's work kind when it is not dev work. Still parsed, listed and
    /// fenced; only `claim_with_profile` and `pickup_rows` refuse to start it.
    pub(crate) unsupported_kind: Option<String>,
}

impl Assignment {
    pub(crate) fn is_pinned_review(&self) -> bool {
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
pub(crate) struct Attempt {
    pub(crate) operation_id: String,
    pub(crate) issue_id: String,
    pub(crate) action: String,
    pub(crate) target: Option<String>,
    pub(crate) assignment_id: Option<String>,
    pub(crate) generation: Option<u64>,
    pub(crate) claim_id: Option<String>,
    pub(crate) state: String,
    pub(crate) fenced: bool,
    pub(crate) reassign_operation_id: Option<String>,
    #[serde(default)]
    pub(crate) reassign_fingerprint: Option<String>,
    /// Generation saved with the pending reassign. A newer observation must
    /// not replace it; a lost response replays this value.
    #[serde(default)]
    pub(crate) reassign_expected_generation: Option<u64>,
    pub(crate) worktree: Option<String>,
    /// Lane chosen for this claim and generation. After a confirmed
    /// cancellation its original binding may remain for guarded release only;
    /// it never grants the retired claim authority over a newer generation.
    #[serde(default)]
    pub(crate) lane: Option<String>,
    #[serde(default)]
    pub(crate) lane_claim: Option<String>,
    #[serde(default)]
    pub(crate) lane_generation: Option<u64>,
    /// Old clients reject this field instead of reusing a retired lane.
    #[serde(default, skip_serializing_if = "is_false")]
    pub(crate) retired_lane_guard: bool,
    #[serde(default)]
    pub(crate) kickoff_message: Option<String>,
    /// Reserved before `agent_send`. Retries reuse it so the daemon dedupes.
    #[serde(default)]
    pub(crate) kickoff_reserved: Option<String>,
    /// Claim pinned for the current kickoff. Retired with that kickoff when
    /// the observed claim moves. The origins map is not.
    #[serde(default)]
    pub(crate) origin_claim_id: Option<String>,
    #[serde(default)]
    pub(crate) origin_generation: Option<u64>,
    /// CAD-1964: the hosted profile this session claimed under. There is no
    /// local actor and therefore no kickoff; the claim itself is the only
    /// authority a report may name.
    ///
    /// Omitted when unset: this struct refuses unknown fields, so writing a
    /// null here would make a shared ledger unreadable to an older client
    /// that has never heard of the key.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) session_profile: Option<String>,
    /// Claim-scoped provenance for automatic release. Omitted on legacy rows,
    /// which an older client interprets as a fence it cannot run.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) handoff: Option<Handoff>,
    /// Repository root of this lane reservation, recorded with it. A partial
    /// reservation without it cannot be located safely.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) lane_repo: Option<String>,
    /// Local actor alias bound when this assignment activated (`omp-...` or seat alias).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) lane_alias: Option<String>,
    /// Connected runner identity bound when this assignment activated (`lri_...`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) lane_runner_id: Option<String>,
    /// Lane/worktree/repo carried across a non-cancelled bumped-generation retry
    /// from `blocked` so retries reuse the existing checkout without duplicating it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) retry_lane: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) retry_worktree: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) retry_repo: Option<String>,
}

/// Binding as it was when a fresh cancellation reserved its safety marker.
pub(crate) struct CancellationGuardSnapshot {
    pub(crate) state: String,
    pub(crate) target: Option<String>,
    pub(crate) fenced: bool,
    pub(crate) generation: Option<u64>,
    pub(crate) claim_id: Option<String>,
    pub(crate) worktree: Option<String>,
    pub(crate) lane: Option<String>,
    pub(crate) lane_claim: Option<String>,
    pub(crate) lane_generation: Option<u64>,
}

impl CancellationGuardSnapshot {
    pub(crate) fn capture(attempt: &Attempt) -> Self {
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

    pub(crate) fn matches(&self, attempt: &Attempt) -> bool {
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
pub(crate) struct Origin {
    pub(crate) message_id: String,
    pub(crate) organization_id: String,
    pub(crate) audience: String,
    #[serde(default)]
    pub(crate) subject_id: Option<String>,
    #[serde(default)]
    pub(crate) issuer: Option<String>,
    pub(crate) assignment_id: String,
    pub(crate) claim_id: String,
    pub(crate) generation: u64,
    /// Checkout name for this kickoff. A new claim must not reuse it
    /// until this origin is terminal.
    #[serde(default)]
    pub(crate) lane: Option<String>,
    #[serde(default)]
    pub(crate) settled: bool,
}

/// What this client knows about whether a claim was ever handed to an actor.
/// Written when the claim is taken, before any lane or kickoff, so its absence
/// is unknown history — never proof that nobody could act.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Handoff {
    pub(crate) claim_id: String,
    pub(crate) generation: u64,
    /// An external session/profile claim can act without this ledger's
    /// kickoff message, so it never supports automatic release.
    #[serde(default, skip_serializing_if = "is_false")]
    pub(crate) external: bool,
}

/// Delivery bookkeeping merged across duplicate rows of one claim.
pub(crate) type Delivery = (Option<String>, Option<String>, Option<String>, Option<u64>);

/// A distinct create request that the board coalesced into another assignment.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct CreateAlias {
    pub(crate) operation_id: String,
    pub(crate) assignment_id: String,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Ledger {
    pub(crate) version: u32,
    pub(crate) client_agent_id: String,
    pub(crate) repo: Option<String>,
    #[serde(default)]
    pub(crate) alias: Option<String>,
    pub(crate) attempts: BTreeMap<String, Attempt>,
    /// Additional create receipts share the assignment's single custody row.
    /// Omission keeps ordinary ledgers readable by clients predating this field.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub(crate) create_aliases: BTreeMap<String, CreateAlias>,
    /// Message id → originating claim. Never rewritten by `stamp`.
    #[serde(default)]
    pub(crate) origins: BTreeMap<String, Origin>,
}

pub(crate) fn equivalent_custody(a: &Attempt, b: &Attempt) -> bool {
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

pub(crate) fn unbound_provisional(attempt: &Attempt) -> bool {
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
pub(crate) fn no_actor_handoff(attempt: &Attempt, origins: &BTreeMap<String, Origin>) -> bool {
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
pub(crate) fn normalize_assignment_rows(ledger: &mut Ledger, assignment: &str) -> Result<()> {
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

impl Ledger {
    pub(crate) fn load(dir: &Path, org: &str) -> Result<Self> {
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

    pub(crate) fn save(&self, dir: &Path, org: &str) -> Result<()> {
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
pub(crate) fn preserve_retry_lane_if_eligible(attempt: &mut Attempt, next_state: &str) {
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
pub(crate) fn retire_current_claim(attempt: &mut Attempt) {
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

pub(crate) fn attempt_ended(state: &str) -> bool {
    matches!(state, "result" | "failed" | "cancelled")
}

pub(crate) fn is_false(value: &bool) -> bool {
    !*value
}
pub(crate) fn recorded_lane_present(path: &str) -> bool {
    !matches!(fs::symlink_metadata(path), Err(error) if error.kind() == std::io::ErrorKind::NotFound)
}

/// Ledger row still belongs to this claim generation and can message an actor.
/// A newer generation, a fenced row, or a cancelled claim is not authority.
pub(crate) fn claim_still_active(attempt: &Attempt, claimed: &Assignment) -> bool {
    attempt.assignment_id.as_deref() == Some(claimed.assignment_id.as_str())
        && attempt.claim_id.as_deref() == claimed.claim_id.as_deref()
        && attempt.generation == Some(claimed.generation)
        && attempt.state == claimed.state
        && !attempt.fenced
        && !attempt_ended(&attempt.state)
}

/// Observe the board without letting delayed rows retire newer custody.
/// An older generation, a same-generation null or different claim, or a
/// non-terminal row for a claim that already ended is ignored. Only a higher
/// generation retires the current delivery. Pending reassignment receipts
/// retain their original expected generation.
pub(crate) fn stamp(attempt: &mut Attempt, assignment: &Assignment) {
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
