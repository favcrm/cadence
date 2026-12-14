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

#[path = "local_assignment/activate.rs"]
mod activate;
#[path = "local_assignment/ledger.rs"]
mod ledger;
#[path = "local_assignment/operations.rs"]
mod operations;
#[path = "local_assignment/queue_claim.rs"]
mod queue_claim;

pub(super) use self::ledger::CreateAlias;
pub(super) use self::ledger::{
    attempt_ended, no_actor_handoff, preserve_retry_lane_if_eligible, recorded_lane_present,
    retire_current_claim, stamp, Assignment, Attempt, Handoff, Ledger, Origin,
};
#[cfg(test)]
use self::operations::ensure_lane;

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
    &'a mut dyn FnMut(&SpawnSpec, &Path, &str) -> Result<(String, String)>;
pub(super) type ResumeActorMut<'a> =
    &'a mut dyn FnMut(&ResumeSpec, &str, &Path, &str, bool) -> Result<String>;

pub struct Coordinator<H> {
    pub(super) http: H,
    pub(super) org_id: String,
    pub(super) org_slug: Option<String>,
    pub(super) ledger: PathBuf,
    pub(super) subject_id: Option<String>,
    pub(super) issuer: Option<String>,
    /// Board audience recorded at login. Reports go here, not to whatever
    /// org a later process has selected.
    pub(super) audience: String,
    /// Daemon binding lifetime. Cancellation is not an execution failure and
    /// must never turn a detached context read into a late blocked report.
    pub(super) delivery_guard: Option<std::sync::Arc<dyn Fn() -> bool + Send + Sync>>,
    /// Test seam: runs after the delivery check and before reservation,
    /// while the ledger lock is not held.
    #[cfg(test)]
    pub(super) before_reservation: Option<std::sync::Arc<dyn Fn() + Send + Sync>>,
    /// Test seam: runs after lane reservation, before opening its checkout.
    #[cfg(test)]
    pub(super) before_lane_open: Option<std::sync::Arc<dyn Fn() + Send + Sync>>,
}

#[cfg(test)]
#[path = "local_assignment/assignment_contract_tests.rs"]
mod assignment_contract_tests;

// Independently authored CAD-2009 acceptance; implementers must not weaken it.
// Runs only synthetic loopback HTTP through real BoardHttp and Coordinator.
#[cfg(all(test, unix))]
#[path = "local_assignment/cad2009_assignment_acceptance.rs"]
mod cad2009_assignment_acceptance;
