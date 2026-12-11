//! CAD-405 work model: item types, epic stages, computed progress and
//! health, milestones (docs/design/WORK-MODEL.md).
//!
//! Everything here is read-side and computed: an issue stores only its
//! `type`, `size`, `milestone` and — on an epic — `stage` + `stage_at`.
//! The stage list, the time-in-stage limit, the stages whose entry
//! needs the operator, and the milestones come from the project's
//! optional `<pm>/<key>/PROJECT.md` frontmatter, never `project.yaml`
//! (strict, `deny_unknown_fields` — older binaries would refuse a new
//! key there). A project without `PROJECT.md` gets the defaults.
//!
//! The gate keys — `stages` and `operator_stages` — decide who may
//! move an epic where, so an edit to them takes effect only once the
//! operator approves it (`project_work_approve`, recorded in the daemon
//! store with who and when). Until then every reader and every stage
//! move uses the default gates and reports `config_unapproved`;
//! `milestones` and `stage_limit_days` stay freely editable.
//!
//! Progress reuses the plan's size weights ([`plan::progress`](crate::issue::plan::progress)). Health
//! is `on_track`, `at_risk` (an open child is blocked, or the epic has
//! sat in its stage longer than the limit) or `stalled` (in the stage
//! for 2× the limit or more — time in stage, not child activity).

#![forbid(unsafe_code)]
#![cfg_attr(not(test), deny(clippy::wildcard_imports, clippy::unwrap_used))]

use std::collections::HashMap;
use std::path::Path;
#[cfg(test)]
use std::path::PathBuf;

use serde_json::json;

use crate::error::{Error, Result};
#[cfg(test)]
use crate::issue::areas::scrub;
use crate::issue::board::View;
#[cfg(test)]
use crate::issue::model;
use crate::issue::model::Front;
use crate::issue::project;
use cadence_core::board_api::StageMove;

pub(crate) mod config;
pub mod milestones_write;
mod view;

use config::date_epoch;
pub use config::{
    config_file, load_config, load_config_or_default, parse_config, read_project_md, Milestone,
    MilestoneStatus, Stage, WorkConfig, DEFAULT_OPERATOR_STAGES, DEFAULT_STAGES,
    DEFAULT_STAGE_LIMIT_DAYS,
};
pub use view::{
    card_json, detail, detail_json, epic_row, epics_json, health, health_json, item_block,
    item_json, milestone_show, milestones_json, progress, progress_json, HEALTH_STATES,
};

/// Project key → the gate digest the operator last approved.
pub type Approvals = HashMap<String, String>;

/// The normalized gate keys: the stage ids in order and the operator
/// stages as a set. Milestones and the limit are not gates.
pub fn gate_keys(cfg: &WorkConfig) -> String {
    let mut ops = cfg.operator_stages.clone();
    ops.sort();
    ops.dedup();
    format!(
        "stages={}\noperator_stages={}",
        cfg.stage_ids().join(","),
        ops.join(",")
    )
}

/// `sha256:<hex>` of [`gate_keys`] — what an approval records.
pub fn gate_digest(cfg: &WorkConfig) -> String {
    use sha2::{Digest, Sha256};
    let hash = Sha256::digest(gate_keys(cfg).as_bytes());
    let hex: String = hash.iter().map(|b| format!("{b:02x}")).collect();
    format!("sha256:{hex}")
}

/// The gates are the defaults — nothing to approve.
pub fn gates_default(cfg: &WorkConfig) -> bool {
    gate_keys(cfg) == gate_keys(&WorkConfig::default())
}

/// The config a reader or a stage move uses: the file's own when its
/// gate keys are the defaults or match the operator's approved digest;
/// else the default gates (keeping the file's milestones and limit)
/// plus the `config_unapproved` note. An agent editing PROJECT.md can
/// therefore never reorder, drop, rename or un-gate a stage.
pub fn effective(
    key: &str,
    cfg: WorkConfig,
    approved: Option<&str>,
) -> (WorkConfig, Option<String>) {
    if gates_default(&cfg) || approved == Some(gate_digest(&cfg).as_str()) {
        return (cfg, None);
    }
    let d = WorkConfig::default();
    let note = format!(
        "config_unapproved: {key}/PROJECT.md stages/operator_stages differ from the defaults \
         and are not operator-approved ({}) — the default stages apply until \
         `cadence issue project approve-work {key}`",
        gate_digest(&cfg)
    );
    (
        WorkConfig {
            stages: d.stages,
            operator_stages: d.operator_stages,
            ..cfg
        },
        Some(note),
    )
}

/// Every project's approved gate digest, from the daemon. An
/// unreachable daemon is no approvals — custom gates then read as the
/// defaults, the fail-safe direction. Best-effort: the read is bounded
/// by one absolute deadline (the courtesy-read cap), never the general
/// 700 s call bound, so a wedged daemon cannot hang a board read.
pub fn fetch_approvals(state_dir: &Path) -> Approvals {
    crate::client::rpc_deadline(
        state_dir,
        "project_work_approvals",
        json!({}),
        crate::client::MetaBudget::READ_CAP,
    )
    .ok()
    .and_then(|v| v["approvals"].as_object().cloned())
    .map(|m| {
        m.into_iter()
            .filter_map(|(k, v)| v["digest"].as_str().map(|d| (k, d.to_string())))
            .collect()
    })
    .unwrap_or_default()
}

/// An epic's effective stage and where it came from.
#[derive(Clone, Debug, PartialEq)]
pub struct StageState {
    pub id: String,
    /// `field` (a recorded move), `plan` (mapped from the plan state),
    /// `status` (a done epic never moved) or `default` (never moved —
    /// the first stage).
    pub source: &'static str,
    /// When the epic entered the stage; `None` when unknown.
    pub since: Option<i64>,
    /// Position in the project's list; `None` for a stage the list does
    /// not have (a hand edit, a changed PROJECT.md) or `rejected`.
    pub index: Option<usize>,
    /// Last stage, or a rejected plan — no further health checks.
    pub terminal: bool,
}

/// The earliest stage an epic may be in: an approved plan owns the
/// first stage (shaping is the plan's proposal), so it never goes back
/// before the second — to reshape, reject or re-propose the plan.
pub fn floor(front: &Front, cfg: &WorkConfig) -> usize {
    match &front.plan {
        Some(p) if p.state == "approved" => 1.min(cfg.stages.len() - 1),
        _ => 0,
    }
}

/// The stage of an epic. A plan's state bounds it: `proposed` is always
/// the first stage (nothing may start), `rejected` is terminal, and an
/// approved plan is never before its [`floor`] (the second stage, where
/// it reads when no move is recorded). Else a recorded `stage`, else
/// the last stage for an epic whose status is `done` (`done`), else the
/// first stage. A dropped `stage` (an older binary rewrote the file)
/// therefore reads earlier, never later.
pub fn stage_of(front: &Front, cfg: &WorkConfig, done: bool) -> StageState {
    let at = |s: Option<&str>| s.and_then(crate::issue::time::parse_iso);
    let last = cfg.stages.len() - 1;
    let at_index = |i: usize, source, since| StageState {
        id: cfg.stages[i].id.clone(),
        source,
        since,
        index: Some(i),
        terminal: i == last,
    };
    if let Some(p) = &front.plan {
        match p.state.as_str() {
            "proposed" => return at_index(0, "plan", at(Some(&p.proposed_at))),
            "rejected" => {
                return StageState {
                    id: "rejected".to_string(),
                    source: "plan",
                    since: at(p.decided_at.as_deref()),
                    index: None,
                    terminal: true,
                }
            }
            _ => {}
        }
    }
    let floor = floor(front, cfg);
    let plan_at = || at(front.plan.as_ref().and_then(|p| p.decided_at.as_deref()));
    if let Some(stage) = front.stage.as_deref().filter(|s| !s.is_empty()) {
        let since = at(front.stage_at.as_deref());
        return match cfg.index(stage) {
            Some(i) if i < floor => at_index(floor, "plan", plan_at()),
            Some(i) => at_index(i, "field", since),
            None => StageState {
                id: stage.to_string(),
                source: "field",
                since,
                index: None,
                terminal: false,
            },
        };
    }
    if floor > 0 {
        return at_index(floor, "plan", plan_at());
    }
    if done {
        return at_index(last, "status", None);
    }
    at_index(0, "default", None)
}

/// A checked stage move.
#[derive(Clone, Debug, PartialEq)]
pub struct Move {
    pub from: String,
    pub to: String,
    pub forward: bool,
    /// A forward move into one of the project's `operator_stages`.
    pub needs_operator: bool,
    /// The exit criterion of the stage being left — what the mover
    /// asserts is met on a forward move.
    pub exit: String,
}

/// Decide whether `to` is a legal move from `cur`. Forward moves go one
/// stage at a time (each exit criterion is a gate); backward moves —
/// sending an epic back — may go to any earlier stage down to `floor`,
/// and need the operator when they land in an operator stage from a
/// stage that was never entered; any move out of a status-derived
/// stage needs the operator
/// ([`floor`]: an approved plan's first stage belongs to the plan). From
/// a stage the list does not know, only the floor stage is reachable.
pub fn check_move(cfg: &WorkConfig, cur: &StageState, to: &str, floor: usize) -> Result<Move> {
    let Some(target) = cfg.index(to) else {
        return Err(Error::rejected(format!(
            "Unknown stage '{to}' — one of {}",
            cfg.stage_ids().join(" ")
        )));
    };
    if target < floor {
        return Err(Error::invalid(
            "plan_owns_stage",
            format!(
                "an approved plan's epic is never before '{}' — the plan owns '{to}'; \
                 reject or re-propose the plan to reshape it",
                cfg.stages[floor].id
            ),
        ));
    }
    let forward = match cur.index {
        Some(i) if i == target => {
            return Err(Error::rejected(format!("already in stage '{to}'")));
        }
        Some(i) if target == i + 1 => true,
        Some(i) if target > i + 1 => {
            return Err(Error::rejected(format!(
                "'{}' → '{to}' skips a stage — move one stage at a time (next: '{}')",
                cur.id,
                cfg.stages[i + 1].id
            )));
        }
        Some(_) => false,
        None if target == floor => false,
        None => {
            return Err(Error::rejected(format!(
                "stage '{}' is not in this project's list — move it to '{}' first",
                cur.id, cfg.stages[floor].id
            )));
        }
    };
    let exit = cur
        .index
        .map(|i| cfg.stages[i].exit.clone())
        .unwrap_or_default();
    Ok(Move {
        from: cur.id.clone(),
        to: to.to_string(),
        forward,
        // A stage read off the status (a done epic never moved) was never
        // entered, so every move out of it is the operator's — whatever
        // the target, or a pane could step to a non-operator stage and
        // then "back" into build. From an entered stage (recorded by a
        // move, or mapped from the approved plan) a move into an
        // operator stage needs the operator unless it goes back. The
        // `default` source is always the floor (first) stage: its only
        // move is one step forward, under that same rule.
        needs_operator: cur.source == "status"
            || (cfg.operator_stages.iter().any(|s| s == to)
                && (forward || !matches!(cur.source, "field" | "plan"))),
        exit,
    })
}

/// A plan that is not approved owns its epic's stage: no move, by
/// anyone — the one rule [`crate::issue::write::move_stage`] and
/// [`legal_moves`] share.
pub fn plan_allows_moves(front: &Front) -> Result<()> {
    match &front.plan {
        Some(plan) if plan.state != "approved" => Err(Error::invalid(
            "plan_not_approved",
            format!(
                "{} is a {} plan — its stage follows the plan: \
                 `cadence plan approve {}` moves it to build",
                front.id, plan.state, front.id
            ),
        )),
        _ => Ok(()),
    }
}

/// Every stage `epic_stage` would accept from `cur` right now —
/// [`check_move`] over the whole list, so a view offers exactly the
/// moves the writer allows and never re-derives the rule. A plan that
/// is not approved owns the stage: no moves (`move_stage` refuses them).
/// `needs_operator` marks the moves only the proven operator may make.
pub fn legal_moves(front: &Front, cfg: &WorkConfig, cur: &StageState) -> Vec<StageMove> {
    if plan_allows_moves(front).is_err() {
        return vec![];
    }
    let floor = floor(front, cfg);
    cfg.stages
        .iter()
        .filter_map(|s| check_move(cfg, cur, &s.id, floor).ok())
        .map(|mv| StageMove {
            to: mv.to,
            forward: mv.forward,
            needs_operator: mv.needs_operator,
        })
        .collect()
}

/// One project's work settings as a render uses them.
#[derive(Clone, Debug)]
pub struct ProjectWork {
    /// The effective config ([`effective`]).
    pub cfg: WorkConfig,
    /// PROJECT.md could not be read or parsed — the defaults apply.
    pub error: Option<String>,
    /// Its gate keys are not operator-approved — the default gates apply.
    pub unapproved: Option<String>,
}

impl ProjectWork {
    /// Load `key`'s PROJECT.md and apply the approvals.
    pub fn load(pm_dir: &Path, key: &str, approvals: &Approvals) -> Self {
        let (raw, error) = load_config_or_default(pm_dir, key);
        let (cfg, unapproved) = effective(key, raw, approvals.get(key).map(String::as_str));
        Self {
            cfg,
            error,
            unapproved,
        }
    }
}

/// Everything a render needs once: the views by id, each project's
/// effective work config, and the clock.
pub struct Ctx<'a> {
    pub by_id: &'a HashMap<String, &'a View>,
    pub configs: HashMap<String, ProjectWork>,
    pub now: i64,
}

impl<'a> Ctx<'a> {
    pub fn new(
        pm_dir: &Path,
        by_id: &'a HashMap<String, &'a View>,
        now: i64,
        approvals: &Approvals,
    ) -> Self {
        let configs = project::list(pm_dir)
            .unwrap_or_default()
            .into_iter()
            .map(|p| {
                let work = ProjectWork::load(pm_dir, &p.key, approvals);
                (p.key, work)
            })
            .collect();
        Self {
            by_id,
            configs,
            now,
        }
    }

    pub(super) fn work(&self, key: &str) -> Option<&ProjectWork> {
        self.configs.get(key)
    }

    pub(super) fn config(&self, key: &str) -> &WorkConfig {
        static DEFAULT: std::sync::OnceLock<WorkConfig> = std::sync::OnceLock::new();
        match self.configs.get(key) {
            Some(w) => &w.cfg,
            None => DEFAULT.get_or_init(WorkConfig::default),
        }
    }

    pub(super) fn kids(&self, view: &View) -> Vec<&'a View> {
        view.children
            .iter()
            .filter_map(|id| self.by_id.get(id).copied())
            .collect()
    }
}

#[cfg(test)]
mod tests;
