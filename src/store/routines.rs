//! Routines, deterministic schedule/event runs, connection policies, and staged
//! assistant proposals (CAD-2317).
//!
//! Invariants enforced in store + scheduler helpers:
//! - Recurring schedules require an explicit IANA timezone (`chrono_tz::Tz`) and
//!   a minimum 15-minute cadence (`interval_mins >= 15` and cron gap `>= 15m`).
//! - `(routine_id, due_instant)` is durably unique: retries or overlapping wakeups
//!   for the same slot deduplicate instead of double-firing.
//! - Scheduled slots more than 10 minutes (`600s`) stale record `skipped_stale`
//!   and advance `next_due_at` past `now_epoch` (no offline catch-up burst).
//! - At most one `running` run per routine is active at a time (overlap guard).
//! - Ten consecutive failed runs (`>= 10`) auto-pause the routine.
//! - Missing or archived `destination_thread` transitions the routine to
//!   `repoint_required` (`Choose thread`) until repointed to a live thread.

use rusqlite::params;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use uuid::Uuid;

use crate::error::{Error, Result};

use super::{now, Store, StoreConn};

mod policies;
mod schedule;
#[cfg(test)]
mod tests;

pub use schedule::{next_due_instant, parse_iana_timezone, schedule_text, utf16_prefix};
use schedule::{validate_schedule_fields, validate_target_fields};

pub const STALE_SLOT_SECS: i64 = 600;
pub const MIN_INTERVAL_MINS: i64 = 15;
pub const AUTO_PAUSE_FAILURES: i64 = 10;

pub(crate) const SCHEMA: &str = "
CREATE TABLE IF NOT EXISTS routines (
    id TEXT PRIMARY KEY,
    name TEXT NOT NULL,
    agent_alias TEXT NOT NULL,
    trigger_kind TEXT NOT NULL,
    cron TEXT,
    interval_mins INTEGER,
    timezone TEXT,
    event_source TEXT,
    target_kind TEXT NOT NULL,
    markdown_path TEXT,
    approved_rev TEXT,
    script_path TEXT,
    approved_sha256 TEXT,
    destination_thread TEXT,
    connection_account TEXT,
    checklist_json TEXT NOT NULL DEFAULT '[]',
    inputs_json TEXT NOT NULL DEFAULT '{}',
    status TEXT NOT NULL,
    pause_reason TEXT,
    consecutive_failures INTEGER NOT NULL DEFAULT 0,
    next_due_at INTEGER,
    last_run_at INTEGER,
    last_run_state TEXT,
    created REAL NOT NULL,
    updated REAL NOT NULL
);
CREATE INDEX IF NOT EXISTS routines_agent ON routines(agent_alias);
CREATE INDEX IF NOT EXISTS routines_due ON routines(status, next_due_at);

CREATE TABLE IF NOT EXISTS routine_runs (
    id TEXT PRIMARY KEY,
    routine_id TEXT NOT NULL,
    due_instant INTEGER NOT NULL,
    trigger_source TEXT NOT NULL,
    state TEXT NOT NULL,
    approved_rev TEXT,
    approved_sha256 TEXT,
    checklist_state_json TEXT NOT NULL DEFAULT '[]',
    script_output_json TEXT,
    message_id TEXT,
    error TEXT,
    started_at REAL NOT NULL,
    finished_at REAL,
    UNIQUE(routine_id, due_instant)
);
CREATE INDEX IF NOT EXISTS routine_runs_routine ON routine_runs(routine_id, started_at DESC);

CREATE TABLE IF NOT EXISTS connection_policies (
    connection_id TEXT PRIMARY KEY,
    provider TEXT NOT NULL DEFAULT '',
    visibility TEXT NOT NULL,
    owner_user_id TEXT,
    is_default INTEGER NOT NULL DEFAULT 0,
    write_mode TEXT NOT NULL,
    allow_external_triggers INTEGER NOT NULL DEFAULT 0,
    allowed_agents_json TEXT NOT NULL DEFAULT '[]',
    policy_revision INTEGER NOT NULL DEFAULT 1,
    updated REAL NOT NULL
);
CREATE INDEX IF NOT EXISTS connection_policies_provider ON connection_policies(provider, visibility);

CREATE TABLE IF NOT EXISTS staged_routine_proposals (
    id TEXT PRIMARY KEY,
    kind TEXT NOT NULL,
    proposed_by TEXT NOT NULL,
    state TEXT NOT NULL,
    title TEXT NOT NULL,
    payload_json TEXT NOT NULL,
    created REAL NOT NULL,
    updated REAL NOT NULL
);
CREATE INDEX IF NOT EXISTS staged_routine_proposals_state ON staged_routine_proposals(state, created DESC);

CREATE TABLE IF NOT EXISTS credential_request_resolutions (
    request_id TEXT PRIMARY KEY,
    connection_id TEXT NOT NULL,
    message_id TEXT NOT NULL,
    conversation_id TEXT,
    resumed_at REAL NOT NULL
);
";

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ChecklistStep {
    pub id: String,
    pub label: String,
    #[serde(default)]
    pub requires_approval: bool,
    #[serde(default = "default_step_state")]
    pub state: String,
}

fn default_step_state() -> String {
    "pending".to_string()
}

#[derive(Debug, Clone)]
pub struct Routine {
    pub id: String,
    pub name: String,
    pub agent_alias: String,
    pub trigger_kind: String,
    pub cron: Option<String>,
    pub interval_mins: Option<i64>,
    pub timezone: Option<String>,
    pub event_source: Option<String>,
    pub target_kind: String,
    pub markdown_path: Option<String>,
    pub approved_rev: Option<String>,
    pub script_path: Option<String>,
    pub approved_sha256: Option<String>,
    pub destination_thread: Option<String>,
    pub connection_account: Option<String>,
    pub checklist: Vec<ChecklistStep>,
    pub inputs: Value,
    pub status: String,
    pub pause_reason: Option<String>,
    pub consecutive_failures: i64,
    pub next_due_at: Option<i64>,
    pub last_run_at: Option<i64>,
    pub last_run_state: Option<String>,
    pub created: f64,
    pub updated: f64,
}

impl Routine {
    pub fn requires_markdown(&self) -> bool {
        matches!(
            self.target_kind.as_str(),
            "markdown" | "script_then_markdown"
        )
    }

    pub fn requires_script(&self) -> bool {
        matches!(self.target_kind.as_str(), "script" | "script_then_markdown")
    }

    pub fn to_json(
        &self,
        current_rev: Option<&str>,
        current_sha256: Option<&str>,
        thread_live: bool,
    ) -> Value {
        let rev_drift = self.requires_markdown()
            && match (&self.approved_rev, current_rev) {
                (Some(approved), Some(live)) => approved != live,
                _ => true,
            };
        let sha_drift = self.requires_script()
            && match (&self.approved_sha256, current_sha256) {
                (Some(approved), Some(live)) => approved != live,
                _ => true,
            };
        let approval_drift = rev_drift || sha_drift;
        let effective_status = if !thread_live && self.destination_thread.is_some() {
            "repoint_required"
        } else if self.status == "paused" {
            "paused"
        } else if approval_drift || self.status == "waiting_approval" {
            "waiting_approval"
        } else {
            self.status.as_str()
        };
        json!({
            "id": self.id,
            "name": self.name,
            "agent_alias": self.agent_alias,
            "trigger_kind": self.trigger_kind,
            "cron": self.cron,
            "interval_mins": self.interval_mins,
            "timezone": self.timezone,
            "event_source": self.event_source,
            "target_kind": self.target_kind,
            "markdown_path": self.markdown_path,
            "approved_rev": self.approved_rev,
            "current_rev": current_rev,
            "script_path": self.script_path,
            "approved_sha256": self.approved_sha256,
            "current_sha256": current_sha256,
            "approval_drift": approval_drift,
            "destination_thread": self.destination_thread,
            "destination_thread_live": thread_live,
            "connection_account": self.connection_account,
            "checklist": self.checklist,
            "inputs": self.inputs,
            "status": effective_status,
            "stored_status": self.status,
            "pause_reason": self.pause_reason,
            "consecutive_failures": self.consecutive_failures,
            "next_due_at": self.next_due_at,
            "last_run_at": self.last_run_at,
            "last_run_state": self.last_run_state,
            "schedule_summary": self.schedule_summary(),
            "created": self.created,
            "updated": self.updated,
        })
    }

    pub fn schedule_summary(&self) -> String {
        if self.trigger_kind == "event" {
            return format!(
                "When {}",
                self.event_source.as_deref().unwrap_or("event arrives")
            );
        }
        let tz = self.timezone.as_deref().unwrap_or("UTC");
        if let Some(cron) = self.cron.as_deref() {
            return format!("{cron} ({tz})");
        }
        if let Some(mins) = self.interval_mins {
            if mins % 1440 == 0 {
                let days = mins / 1440;
                if days == 1 {
                    return format!("Every day ({tz})");
                }
                return format!("Every {days} days ({tz})");
            }
            if mins % 60 == 0 {
                let hours = mins / 60;
                if hours == 1 {
                    return format!("Every hour ({tz})");
                }
                return format!("Every {hours} hours ({tz})");
            }
            return format!("Every {mins} min ({tz})");
        }
        format!("Scheduled ({tz})")
    }
}

#[derive(Debug, Clone)]
pub struct RoutineRun {
    pub id: String,
    pub routine_id: String,
    pub due_instant: i64,
    pub trigger_source: String,
    pub state: String,
    pub approved_rev: Option<String>,
    pub approved_sha256: Option<String>,
    pub checklist_state: Vec<ChecklistStep>,
    pub script_output: Option<Value>,
    pub message_id: Option<String>,
    pub error: Option<String>,
    pub started_at: f64,
    pub finished_at: Option<f64>,
}

impl RoutineRun {
    pub fn to_json(&self, deduped: bool) -> Value {
        json!({
            "id": self.id,
            "routine_id": self.routine_id,
            "due_instant": self.due_instant,
            "trigger_source": self.trigger_source,
            "state": self.state,
            "deduped": deduped,
            "approved_rev": self.approved_rev,
            "approved_sha256": self.approved_sha256,
            "checklist": self.checklist_state,
            "checklist_state": self.checklist_state,
            "script_output": self.script_output,
            "message_id": self.message_id,
            "error": self.error,
            "started_at": self.started_at,
            "finished_at": self.finished_at,
        })
    }
}

#[derive(Debug, Clone)]
pub struct RoutineCreate {
    pub name: String,
    pub agent_alias: String,
    pub trigger_kind: String,
    pub cron: Option<String>,
    pub interval_mins: Option<i64>,
    pub timezone: Option<String>,
    pub event_source: Option<String>,
    pub target_kind: String,
    pub markdown_path: Option<String>,
    pub script_path: Option<String>,
    pub destination_thread: Option<String>,
    pub connection_account: Option<String>,
    pub checklist: Vec<ChecklistStep>,
    pub inputs: Value,
    pub now_epoch: i64,
}

#[derive(Debug, Clone)]
pub struct RoutineUpdate {
    pub name: Option<String>,
    pub trigger_kind: Option<String>,
    pub cron: Option<Option<String>>,
    pub interval_mins: Option<Option<i64>>,
    pub timezone: Option<String>,
    pub event_source: Option<Option<String>>,
    pub target_kind: Option<String>,
    pub markdown_path: Option<Option<String>>,
    pub script_path: Option<Option<String>>,
    pub destination_thread: Option<Option<String>>,
    pub connection_account: Option<Option<String>>,
    pub checklist: Option<Vec<ChecklistStep>>,
    pub inputs: Option<Value>,
    pub now_epoch: i64,
}

#[derive(Debug, Clone)]
pub enum SlotAdmission {
    Started(RoutineRun),
    Duplicate(RoutineRun),
    SkippedStale(RoutineRun),
    SkippedOverlap(RoutineRun),
    RepointRequired,
}

#[derive(Debug, Clone)]
pub enum RunOutcome {
    Completed {
        message_id: Option<String>,
        script_output: Option<Value>,
        checklist_state: Vec<ChecklistStep>,
    },
    SkippedEmpty {
        script_output: Option<Value>,
    },
    Failed {
        error: String,
    },
}

#[derive(Debug, Clone)]
pub struct ConnectionPolicy {
    pub connection_id: String,
    pub provider: String,
    pub visibility: String,
    pub owner_user_id: Option<String>,
    pub is_default: bool,
    pub write_mode: String,
    pub allow_external_triggers: bool,
    pub allowed_agents: Vec<String>,
    pub policy_revision: i64,
    pub updated: f64,
}

impl ConnectionPolicy {
    pub fn default_for(connection_id: &str, provider: &str) -> Self {
        Self {
            connection_id: connection_id.to_string(),
            provider: provider.to_string(),
            visibility: "shared".to_string(),
            owner_user_id: None,
            is_default: false,
            write_mode: "ask_approval".to_string(),
            allow_external_triggers: false,
            allowed_agents: Vec::new(),
            policy_revision: 0,
            updated: 0.0,
        }
    }

    pub fn to_json(&self) -> Value {
        json!({
            "connection_id": self.connection_id,
            "provider": self.provider,
            "visibility": self.visibility,
            "owner_user_id": self.owner_user_id,
            "is_default": self.is_default,
            "write_mode": self.write_mode,
            "allow_external_triggers": self.allow_external_triggers,
            "allowed_agents": self.allowed_agents,
            "policy_revision": self.policy_revision,
            "updated": self.updated,
            "updated_at": self.updated,
        })
    }
}

#[derive(Debug, Clone)]
pub struct ConnectionPolicyInput {
    pub connection_id: String,
    pub provider: String,
    pub visibility: String,
    pub owner_user_id: Option<String>,
    pub is_default: bool,
    pub write_mode: String,
    pub allow_external_triggers: bool,
    pub allowed_agents: Vec<String>,
    pub expected_policy_revision: Option<i64>,
}

#[derive(Debug, Clone)]
pub struct StagedRoutineProposal {
    pub id: String,
    pub kind: String,
    pub proposed_by: String,
    pub state: String,
    pub title: String,
    pub payload: Value,
    pub created: f64,
    pub updated: f64,
}

impl StagedRoutineProposal {
    pub fn to_json(&self) -> Value {
        let decided_at = (self.state != "pending").then_some(self.updated);
        json!({
            "id": self.id,
            "kind": self.kind,
            "proposed_by": self.proposed_by,
            "state": self.state,
            "title": self.title,
            "payload": self.payload,
            "created": self.created,
            "created_at": self.created,
            "updated": self.updated,
            "decided_at": decided_at,
        })
    }
}

#[derive(Debug, Clone)]
pub struct CredentialRequestResolution {
    pub request_id: String,
    pub connection_id: String,
    pub message_id: String,
    pub conversation_id: Option<String>,
    pub resumed_at: f64,
}

fn row_routine(row: &rusqlite::Row<'_>) -> rusqlite::Result<Routine> {
    let checklist_raw: String = row.get("checklist_json")?;
    let inputs_raw: String = row.get("inputs_json")?;
    let checklist: Vec<ChecklistStep> = serde_json::from_str(&checklist_raw).unwrap_or_default();
    let inputs: Value = serde_json::from_str(&inputs_raw).unwrap_or_else(|_| json!({}));
    Ok(Routine {
        id: row.get("id")?,
        name: row.get("name")?,
        agent_alias: row.get("agent_alias")?,
        trigger_kind: row.get("trigger_kind")?,
        cron: row.get("cron")?,
        interval_mins: row.get("interval_mins")?,
        timezone: row.get("timezone")?,
        event_source: row.get("event_source")?,
        target_kind: row.get("target_kind")?,
        markdown_path: row.get("markdown_path")?,
        approved_rev: row.get("approved_rev")?,
        script_path: row.get("script_path")?,
        approved_sha256: row.get("approved_sha256")?,
        destination_thread: row.get("destination_thread")?,
        connection_account: row.get("connection_account")?,
        checklist,
        inputs,
        status: row.get("status")?,
        pause_reason: row.get("pause_reason")?,
        consecutive_failures: row.get("consecutive_failures")?,
        next_due_at: row.get("next_due_at")?,
        last_run_at: row.get("last_run_at")?,
        last_run_state: row.get("last_run_state")?,
        created: row.get("created")?,
        updated: row.get("updated")?,
    })
}

fn row_routine_run(row: &rusqlite::Row<'_>) -> rusqlite::Result<RoutineRun> {
    let checklist_raw: String = row.get("checklist_state_json")?;
    let output_raw: Option<String> = row.get("script_output_json")?;
    Ok(RoutineRun {
        id: row.get("id")?,
        routine_id: row.get("routine_id")?,
        due_instant: row.get("due_instant")?,
        trigger_source: row.get("trigger_source")?,
        state: row.get("state")?,
        approved_rev: row.get("approved_rev")?,
        approved_sha256: row.get("approved_sha256")?,
        checklist_state: serde_json::from_str(&checklist_raw).unwrap_or_default(),
        script_output: output_raw.and_then(|s| serde_json::from_str(&s).ok()),
        message_id: row.get("message_id")?,
        error: row.get("error")?,
        started_at: row.get("started_at")?,
        finished_at: row.get("finished_at")?,
    })
}

fn row_connection_policy(row: &rusqlite::Row<'_>) -> rusqlite::Result<ConnectionPolicy> {
    let agents_raw: String = row.get("allowed_agents_json")?;
    Ok(ConnectionPolicy {
        connection_id: row.get("connection_id")?,
        provider: row.get("provider")?,
        visibility: row.get("visibility")?,
        owner_user_id: row.get("owner_user_id")?,
        is_default: row.get::<_, i64>("is_default")? != 0,
        write_mode: row.get("write_mode")?,
        allow_external_triggers: row.get::<_, i64>("allow_external_triggers")? != 0,
        allowed_agents: serde_json::from_str(&agents_raw).unwrap_or_default(),
        policy_revision: row.get("policy_revision")?,
        updated: row.get("updated")?,
    })
}

fn thread_live_in(conn: &impl StoreConn, thread_id: Option<&str>) -> Result<bool> {
    let Some(tid) = thread_id else {
        return Ok(true);
    };
    let archived: Option<i64> = conn.query_opt(
        "SELECT archived FROM threads WHERE id = ?1",
        params![tid],
        |r| r.get(0),
    )?;
    Ok(matches!(archived, Some(0)))
}

fn get_routine_in(conn: &impl StoreConn, id: &str) -> Result<Routine> {
    conn.query_opt(
        "SELECT * FROM routines WHERE id = ?1",
        params![id],
        row_routine,
    )?
    .ok_or_else(|| Error::rejected(format!("routine '{id}' not found")))
}

impl Store {
    pub fn destination_thread_live(&self, thread_id: Option<&str>) -> Result<bool> {
        let conn = self.conn();
        thread_live_in(&*conn, thread_id)
    }

    pub fn routine_create(&self, input: RoutineCreate) -> Result<Routine> {
        let name = input.name.trim().to_string();
        if name.is_empty() || name.len() > 160 {
            return Err(Error::rejected("routine name must be 1..=160 characters"));
        }
        crate::proto::identifier(&input.agent_alias, "Agent alias")?;
        validate_target_fields(
            &input.target_kind,
            input.markdown_path.as_deref(),
            input.script_path.as_deref(),
        )?;
        let (effective_interval, next_due) = validate_schedule_fields(
            &input.trigger_kind,
            input.cron.as_deref(),
            input.interval_mins,
            input.timezone.as_deref(),
            input.event_source.as_deref(),
            input.now_epoch,
        )?;
        let id = format!("rtn_{}", Uuid::new_v4().simple());
        let checklist_json = serde_json::to_string(&input.checklist)?;
        let inputs_json = if input.inputs.is_object() {
            serde_json::to_string(&input.inputs)?
        } else {
            "{}".to_string()
        };

        self.write_tx(move |tx| {
            let thread_ok = thread_live_in(&*tx, input.destination_thread.as_deref())?;
            let initial_status = if !thread_ok {
                "repoint_required"
            } else {
                "waiting_approval"
            };
            let ts = now();
            tx.execute(
                "INSERT INTO routines (
                    id, name, agent_alias, trigger_kind, cron, interval_mins, timezone,
                    event_source, target_kind, markdown_path, approved_rev, script_path,
                    approved_sha256, destination_thread, connection_account,
                    checklist_json, inputs_json, status, pause_reason,
                    consecutive_failures, next_due_at, last_run_at, last_run_state,
                    created, updated
                ) VALUES (
                    ?1, ?2, ?3, ?4, ?5, ?6, ?7,
                    ?8, ?9, ?10, NULL, ?11,
                    NULL, ?12, ?13,
                    ?14, ?15, ?16, NULL,
                    0, ?17, NULL, NULL,
                    ?18, ?18
                )",
                params![
                    id,
                    name,
                    input.agent_alias,
                    input.trigger_kind,
                    input.cron,
                    effective_interval,
                    input.timezone,
                    input.event_source,
                    input.target_kind,
                    input.markdown_path,
                    input.script_path,
                    input.destination_thread,
                    input.connection_account,
                    checklist_json,
                    inputs_json,
                    initial_status,
                    next_due,
                    ts,
                ],
            )?;
            get_routine_in(&*tx, &id)
        })
    }

    pub fn routine_get(&self, id: &str) -> Result<Routine> {
        let conn = self.conn();
        get_routine_in(&*conn, id)
    }

    pub fn routine_list(&self, agent_alias: Option<&str>) -> Result<Vec<Routine>> {
        let conn = self.conn();
        if let Some(agent) = agent_alias {
            Ok(conn.query_vec(
                "SELECT * FROM routines WHERE agent_alias = ?1 ORDER BY created ASC, id ASC",
                params![agent],
                row_routine,
            )?)
        } else {
            Ok(conn.query_vec(
                "SELECT * FROM routines ORDER BY created ASC, id ASC",
                [],
                row_routine,
            )?)
        }
    }

    pub fn routine_runs(&self, routine_id: &str, limit: usize) -> Result<Vec<RoutineRun>> {
        let conn = self.conn();
        let cap = i64::try_from(limit.clamp(1, 100)).unwrap_or(25);
        Ok(conn.query_vec(
            "SELECT * FROM routine_runs WHERE routine_id = ?1 ORDER BY started_at DESC, id DESC LIMIT ?2",
            params![routine_id, cap],
            row_routine_run,
        )?)
    }

    /// CAD-2379: every routine's runs whose slot falls in `[from_epoch,
    /// to_epoch)`, oldest first. The calendar read bounds it by `limit`.
    pub fn routine_runs_between(
        &self,
        from_epoch: i64,
        to_epoch: i64,
        limit: usize,
    ) -> Result<Vec<RoutineRun>> {
        let conn = self.conn();
        let cap = i64::try_from(limit).unwrap_or(i64::MAX);
        Ok(conn.query_vec(
            "SELECT * FROM routine_runs WHERE due_instant >= ?1 AND due_instant < ?2 ORDER BY due_instant ASC, id ASC LIMIT ?3",
            params![from_epoch, to_epoch, cap],
            row_routine_run,
        )?)
    }

    pub fn routine_update(&self, id: &str, patch: RoutineUpdate) -> Result<Routine> {
        let id = id.to_string();
        self.write_tx(move |tx| {
            let mut cur = get_routine_in(&*tx, &id)?;
            let mut target_changed = false;
            if let Some(name) = patch.name {
                let trimmed = name.trim().to_string();
                if trimmed.is_empty() || trimmed.len() > 160 {
                    return Err(Error::rejected("routine name must be 1..=160 characters"));
                }
                cur.name = trimmed;
            }
            if let Some(tk) = patch.trigger_kind {
                cur.trigger_kind = tk;
            }
            if let Some(cron) = patch.cron {
                cur.cron = cron;
            }
            if let Some(mins) = patch.interval_mins {
                cur.interval_mins = mins;
            }
            if let Some(tz) = patch.timezone {
                cur.timezone = Some(tz);
            }
            if let Some(ev) = patch.event_source {
                cur.event_source = ev;
            }
            if let Some(tk) = patch.target_kind {
                if tk != cur.target_kind {
                    target_changed = true;
                    cur.target_kind = tk;
                }
            }
            if let Some(md) = patch.markdown_path {
                if md != cur.markdown_path {
                    target_changed = true;
                    cur.markdown_path = md;
                    cur.approved_rev = None;
                }
            }
            if let Some(sp) = patch.script_path {
                if sp != cur.script_path {
                    target_changed = true;
                    cur.script_path = sp;
                    cur.approved_sha256 = None;
                }
            }
            if let Some(dt) = patch.destination_thread {
                cur.destination_thread = dt;
            }
            if let Some(ca) = patch.connection_account {
                cur.connection_account = ca;
            }
            if let Some(cl) = patch.checklist {
                cur.checklist = cl;
            }
            if let Some(inp) = patch.inputs {
                cur.inputs = inp;
            }

            validate_target_fields(
                &cur.target_kind,
                cur.markdown_path.as_deref(),
                cur.script_path.as_deref(),
            )?;
            let (effective_interval, next_due) = validate_schedule_fields(
                &cur.trigger_kind,
                cur.cron.as_deref(),
                cur.interval_mins,
                cur.timezone.as_deref(),
                cur.event_source.as_deref(),
                patch.now_epoch,
            )?;
            cur.interval_mins = effective_interval;
            cur.next_due_at = next_due;

            let thread_ok = thread_live_in(&*tx, cur.destination_thread.as_deref())?;
            let approval_ready = (!cur.requires_markdown() || cur.approved_rev.is_some())
                && (!cur.requires_script() || cur.approved_sha256.is_some());

            if !thread_ok {
                cur.status = "repoint_required".to_string();
                cur.pause_reason = Some("destination_thread_missing".to_string());
            } else if target_changed || !approval_ready {
                if cur.status != "paused" {
                    cur.status = "waiting_approval".to_string();
                }
            } else if cur.status == "repoint_required" {
                cur.status = "on".to_string();
                cur.pause_reason = None;
            }

            let ts = now();
            let checklist_json = serde_json::to_string(&cur.checklist)?;
            let inputs_json = serde_json::to_string(&cur.inputs)?;
            tx.execute(
                "UPDATE routines SET
                    name = ?2, trigger_kind = ?3, cron = ?4, interval_mins = ?5, timezone = ?6,
                    event_source = ?7, target_kind = ?8, markdown_path = ?9,
                    approved_rev = ?10, script_path = ?11, approved_sha256 = ?12,
                    destination_thread = ?13, connection_account = ?14,
                    checklist_json = ?15, inputs_json = ?16, status = ?17,
                    pause_reason = ?18, next_due_at = ?19, updated = ?20
                 WHERE id = ?1",
                params![
                    cur.id,
                    cur.name,
                    cur.trigger_kind,
                    cur.cron,
                    cur.interval_mins,
                    cur.timezone,
                    cur.event_source,
                    cur.target_kind,
                    cur.markdown_path,
                    cur.approved_rev,
                    cur.script_path,
                    cur.approved_sha256,
                    cur.destination_thread,
                    cur.connection_account,
                    checklist_json,
                    inputs_json,
                    cur.status,
                    cur.pause_reason,
                    cur.next_due_at,
                    ts,
                ],
            )?;
            get_routine_in(&*tx, &cur.id)
        })
    }

    pub fn routine_approve(
        &self,
        id: &str,
        approved_rev: Option<String>,
        approved_sha256: Option<String>,
        now_epoch: i64,
    ) -> Result<Routine> {
        let id = id.to_string();
        self.write_tx(move |tx| {
            let cur = get_routine_in(&*tx, &id)?;
            if cur.requires_markdown() && approved_rev.is_none() {
                return Err(Error::rejected(
                    "approving a markdown routine requires 'expect_rev'",
                ));
            }
            if cur.requires_script() && approved_sha256.is_none() {
                return Err(Error::rejected(
                    "approving a script routine requires 'digest' (sha256)",
                ));
            }
            let thread_ok = thread_live_in(&*tx, cur.destination_thread.as_deref())?;
            let next_status = if !thread_ok { "repoint_required" } else { "on" };
            let next_due = if cur.trigger_kind == "schedule" {
                Some(next_due_instant(
                    cur.cron.as_deref(),
                    cur.interval_mins,
                    cur.timezone.as_deref().unwrap_or("UTC"),
                    now_epoch,
                )?)
            } else {
                None
            };
            let ts = now();
            tx.execute(
                "UPDATE routines SET
                    approved_rev = ?2,
                    approved_sha256 = ?3,
                    status = ?4,
                    pause_reason = ?5,
                    consecutive_failures = 0,
                    next_due_at = ?6,
                    updated = ?7
                 WHERE id = ?1",
                params![
                    id,
                    approved_rev,
                    approved_sha256,
                    next_status,
                    (!thread_ok).then_some("destination_thread_missing"),
                    next_due,
                    ts,
                ],
            )?;
            get_routine_in(&*tx, &id)
        })
    }

    pub fn routine_pause(&self, id: &str, reason: Option<&str>) -> Result<Routine> {
        let id = id.to_string();
        let reason = reason.unwrap_or("operator_paused").to_string();
        self.write_tx(move |tx| {
            let _ = get_routine_in(&*tx, &id)?;
            tx.execute(
                "UPDATE routines SET status = 'paused', pause_reason = ?2, updated = ?3 WHERE id = ?1",
                params![id, reason, now()],
            )?;
            get_routine_in(&*tx, &id)
        })
    }

    pub fn routine_resume(&self, id: &str, now_epoch: i64) -> Result<Routine> {
        let id = id.to_string();
        self.write_tx(move |tx| {
            let cur = get_routine_in(&*tx, &id)?;
            let thread_ok = thread_live_in(&*tx, cur.destination_thread.as_deref())?;
            let approval_ready = (!cur.requires_markdown() || cur.approved_rev.is_some())
                && (!cur.requires_script() || cur.approved_sha256.is_some());
            let next_status = if !thread_ok {
                "repoint_required"
            } else if !approval_ready {
                "waiting_approval"
            } else {
                "on"
            };
            let next_due = if cur.trigger_kind == "schedule" {
                Some(next_due_instant(
                    cur.cron.as_deref(),
                    cur.interval_mins,
                    cur.timezone.as_deref().unwrap_or("UTC"),
                    now_epoch,
                )?)
            } else {
                None
            };
            tx.execute(
                "UPDATE routines SET
                    status = ?2,
                    pause_reason = ?3,
                    consecutive_failures = 0,
                    next_due_at = ?4,
                    updated = ?5
                 WHERE id = ?1",
                params![
                    id,
                    next_status,
                    (!thread_ok).then_some("destination_thread_missing"),
                    next_due,
                    now(),
                ],
            )?;
            get_routine_in(&*tx, &id)
        })
    }

    pub fn routine_remove(&self, id: &str) -> Result<Routine> {
        let id = id.to_string();
        self.write_tx(move |tx| {
            let cur = get_routine_in(&*tx, &id)?;
            tx.execute(
                "DELETE FROM routine_runs WHERE routine_id = ?1",
                params![id],
            )?;
            tx.execute("DELETE FROM routines WHERE id = ?1", params![id])?;
            Ok(cur)
        })
    }

    /// Due routines at `now_epoch` (`status = 'on'` and `next_due_at <= now_epoch`).
    pub fn routines_due(&self, now_epoch: i64) -> Result<Vec<Routine>> {
        let conn = self.conn();
        Ok(conn.query_vec(
            "SELECT * FROM routines WHERE status = 'on' AND trigger_kind = 'schedule' AND next_due_at IS NOT NULL AND next_due_at <= ?1 ORDER BY next_due_at ASC, id ASC",
            params![now_epoch],
            row_routine,
        )?)
    }

    /// Pick a fresh ad-hoc `due_instant` anchored at `now_epoch` when a manual or
    /// un-keyed external trigger omits an explicit slot key, avoiding collision
    /// with a prior ad-hoc run in the same wall-clock second.
    pub fn next_adhoc_slot(&self, routine_id: &str, now_epoch: i64) -> Result<i64> {
        let conn = self.conn();
        let mut candidate = now_epoch;
        for _ in 0..1024 {
            let exists: i64 = conn.query_row(
                "SELECT COUNT(*) FROM routine_runs WHERE routine_id = ?1 AND due_instant = ?2",
                params![routine_id, candidate],
                |r| r.get(0),
            )?;
            if exists == 0 {
                return Ok(candidate);
            }
            candidate -= 1;
        }
        Ok(candidate)
    }

    /// Deterministic `(routine_id, due_instant)` slot admission with 10-minute
    /// stale skip, single-flight overlap guard, and deleted-thread repoint fence.
    pub fn routine_admit_slot(
        &self,
        routine_id: &str,
        due_instant: i64,
        now_epoch: i64,
        trigger_source: &str,
    ) -> Result<SlotAdmission> {
        let routine_id = routine_id.to_string();
        let trigger_source = trigger_source.to_string();
        self.write_tx(move |tx| {
            if let Some(existing) = tx.query_opt(
                "SELECT * FROM routine_runs WHERE routine_id = ?1 AND due_instant = ?2",
                params![routine_id, due_instant],
                row_routine_run,
            )? {
                return Ok(SlotAdmission::Duplicate(existing));
            }

            let cur = get_routine_in(&*tx, &routine_id)?;
            if !thread_live_in(&*tx, cur.destination_thread.as_deref())? {
                tx.execute(
                    "UPDATE routines SET status = 'repoint_required', pause_reason = 'destination_thread_missing', updated = ?2 WHERE id = ?1",
                    params![routine_id, now()],
                )?;
                return Ok(SlotAdmission::RepointRequired);
            }

            if cur.status != "on" {
                return Err(Error::rejected(format!(
                    "routine '{}' cannot run while status is '{}'",
                    cur.id, cur.status
                )));
            }
            if (cur.requires_markdown() && cur.approved_rev.is_none())
                || (cur.requires_script() && cur.approved_sha256.is_none())
            {
                return Err(Error::rejected(
                    "unapproved_target: routine requires owner approval before running",
                ));
            }

            let advance_next = if cur.trigger_kind == "schedule" && trigger_source == "schedule" {
                let anchor = now_epoch.max(due_instant);
                Some(next_due_instant(
                    cur.cron.as_deref(),
                    cur.interval_mins,
                    cur.timezone.as_deref().unwrap_or("UTC"),
                    anchor,
                )?)
            } else {
                cur.next_due_at
            };

            let ts = now();
            let run_id = format!("rrun_{}", Uuid::new_v4().simple());
            let checklist_json = serde_json::to_string(&cur.checklist)?;

            // 10-minute stale-slot skip for scheduled runs (never replay a burst after downtime).
            if trigger_source == "schedule" && now_epoch.saturating_sub(due_instant) > STALE_SLOT_SECS {
                tx.execute(
                    "INSERT INTO routine_runs (
                        id, routine_id, due_instant, trigger_source, state,
                        approved_rev, approved_sha256, checklist_state_json,
                        script_output_json, message_id, error, started_at, finished_at
                    ) VALUES (?1, ?2, ?3, ?4, 'skipped_stale', ?5, ?6, ?7, NULL, NULL, 'slot exceeded 10m staleness window', ?8, ?8)",
                    params![
                        run_id,
                        routine_id,
                        due_instant,
                        trigger_source,
                        cur.approved_rev,
                        cur.approved_sha256,
                        checklist_json,
                        ts,
                    ],
                )?;
                tx.execute(
                    "UPDATE routines SET next_due_at = ?2, last_run_at = ?3, last_run_state = 'skipped_stale', updated = ?4 WHERE id = ?1",
                    params![routine_id, advance_next, due_instant, ts],
                )?;
                let run = tx
                    .query_opt("SELECT * FROM routine_runs WHERE id = ?1", params![run_id], row_routine_run)?
                    .ok_or_else(|| Error::internal("missing inserted stale run"))?;
                return Ok(SlotAdmission::SkippedStale(run));
            }

            // Single-flight overlap guard.
            let in_flight: i64 = tx.query_row(
                "SELECT COUNT(*) FROM routine_runs WHERE routine_id = ?1 AND state IN ('running', 'waiting_approval')",
                params![routine_id],
                |r| r.get(0),
            )?;
            if in_flight > 0 {
                if trigger_source == "schedule" {
                    tx.execute(
                        "INSERT INTO routine_runs (
                            id, routine_id, due_instant, trigger_source, state,
                            approved_rev, approved_sha256, checklist_state_json,
                            script_output_json, message_id, error, started_at, finished_at
                        ) VALUES (?1, ?2, ?3, ?4, 'skipped_overlap', ?5, ?6, ?7, NULL, NULL, 'previous run still in flight', ?8, ?8)",
                        params![
                            run_id,
                            routine_id,
                            due_instant,
                            trigger_source,
                            cur.approved_rev,
                            cur.approved_sha256,
                            checklist_json,
                            ts,
                        ],
                    )?;
                    tx.execute(
                        "UPDATE routines SET next_due_at = ?2, updated = ?3 WHERE id = ?1",
                        params![routine_id, advance_next, ts],
                    )?;
                    let run = tx
                        .query_opt("SELECT * FROM routine_runs WHERE id = ?1", params![run_id], row_routine_run)?
                        .ok_or_else(|| Error::internal("missing inserted overlap run"))?;
                    return Ok(SlotAdmission::SkippedOverlap(run));
                }
                return Err(Error::rejected(
                    "routine_overlap: another run for this routine is still in progress or awaiting approval",
                ));
            }

            tx.execute(
                "INSERT INTO routine_runs (
                    id, routine_id, due_instant, trigger_source, state,
                    approved_rev, approved_sha256, checklist_state_json,
                    script_output_json, message_id, error, started_at, finished_at
                ) VALUES (?1, ?2, ?3, ?4, 'running', ?5, ?6, ?7, NULL, NULL, NULL, ?8, NULL)",
                params![
                    run_id,
                    routine_id,
                    due_instant,
                    trigger_source,
                    cur.approved_rev,
                    cur.approved_sha256,
                    checklist_json,
                    ts,
                ],
            )?;
            tx.execute(
                "UPDATE routines SET next_due_at = ?2, last_run_at = ?3, last_run_state = 'running', updated = ?4 WHERE id = ?1",
                params![routine_id, advance_next, due_instant, ts],
            )?;
            let run = tx
                .query_opt("SELECT * FROM routine_runs WHERE id = ?1", params![run_id], row_routine_run)?
                .ok_or_else(|| Error::internal("missing inserted routine run"))?;
            Ok(SlotAdmission::Started(run))
        })
    }

    pub fn routine_finish_run(&self, run_id: &str, outcome: RunOutcome) -> Result<RoutineRun> {
        let run_id = run_id.to_string();
        self.write_tx(move |tx| {
            let run = tx
                .query_opt(
                    "SELECT * FROM routine_runs WHERE id = ?1",
                    params![run_id],
                    row_routine_run,
                )?
                .ok_or_else(|| Error::rejected(format!("routine run '{run_id}' not found")))?;
            let cur = get_routine_in(&*tx, &run.routine_id)?;
            let ts = now();

            match outcome {
                RunOutcome::Completed {
                    message_id,
                    script_output,
                    checklist_state,
                } => {
                    let holds_approval = checklist_state.iter().any(|s| {
                        s.requires_approval && !matches!(s.state.as_str(), "completed" | "approved")
                    });
                    let final_state = if holds_approval {
                        "waiting_approval"
                    } else {
                        "completed"
                    };
                    let finished_at = (!holds_approval).then_some(ts);
                    let checklist_json = serde_json::to_string(&checklist_state)?;
                    let output_json = script_output
                        .as_ref()
                        .map(serde_json::to_string)
                        .transpose()?;
                    tx.execute(
                        "UPDATE routine_runs SET
                            state = ?2,
                            checklist_state_json = ?3,
                            script_output_json = ?4,
                            message_id = ?5,
                            finished_at = ?6
                         WHERE id = ?1",
                        params![
                            run_id,
                            final_state,
                            checklist_json,
                            output_json,
                            message_id,
                            finished_at,
                        ],
                    )?;
                    tx.execute(
                        "UPDATE routines SET consecutive_failures = 0, last_run_state = ?2, updated = ?3 WHERE id = ?1",
                        params![cur.id, final_state, ts],
                    )?;
                }
                RunOutcome::SkippedEmpty { script_output } => {
                    let output_json = script_output
                        .as_ref()
                        .map(serde_json::to_string)
                        .transpose()?;
                    tx.execute(
                        "UPDATE routine_runs SET
                            state = 'skipped_empty',
                            script_output_json = ?2,
                            finished_at = ?3
                         WHERE id = ?1",
                        params![run_id, output_json, ts],
                    )?;
                    tx.execute(
                        "UPDATE routines SET consecutive_failures = 0, last_run_state = 'skipped_empty', updated = ?2 WHERE id = ?1",
                        params![cur.id, ts],
                    )?;
                }
                RunOutcome::Failed { error } => {
                    let failures = cur.consecutive_failures.saturating_add(1);
                    let auto_pause = failures >= AUTO_PAUSE_FAILURES;
                    let next_status = if auto_pause {
                        "paused"
                    } else {
                        cur.status.as_str()
                    };
                    let pause_reason = if auto_pause {
                        Some("auto_paused_failures".to_string())
                    } else {
                        cur.pause_reason.clone()
                    };
                    tx.execute(
                        "UPDATE routine_runs SET state = 'failed', error = ?2, finished_at = ?3 WHERE id = ?1",
                        params![run_id, error, ts],
                    )?;
                    tx.execute(
                        "UPDATE routines SET
                            consecutive_failures = ?2,
                            status = ?3,
                            pause_reason = ?4,
                            last_run_state = 'failed',
                            updated = ?5
                         WHERE id = ?1",
                        params![cur.id, failures, next_status, pause_reason, ts],
                    )?;
                }
            }

            tx.query_opt(
                "SELECT * FROM routine_runs WHERE id = ?1",
                params![run_id],
                row_routine_run,
            )?
            .ok_or_else(|| Error::internal("missing updated routine run"))
        })
    }
}
