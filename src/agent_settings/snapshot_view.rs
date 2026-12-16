use std::path::Path;

use serde_json::{json, Map, Value};

use super::{
    active, agent_model, agent_profile, digest, export_path, export_status, probe_cli,
    registry_cli, Overlay, Profile,
};
use crate::adapter::registry;
use crate::error::Error;
use crate::pi_policy::{self, PiPolicy};
use crate::store::Agent;

// Hosted receipt validators in remote_cli.rs mirror this module's normalization and
// projection; change them together (see "Seam note (CAD-2096)" there).
pub(super) fn build_snapshot(
    token: String,
    overlay: &Overlay,
    profiles: &[Profile],
    policy: Option<&PiPolicy>,
    agents: &[Agent],
    pm_dir: &Path,
    history: &[Value],
) -> Value {
    let mut harness_obs = Map::new();
    for harness in &overlay.harnesses {
        let id = harness["id"].as_str().unwrap_or("");
        let cli = harness["cli"].as_str().unwrap_or("");
        let (installed, version) = match registry_cli(id, cli) {
            Some(spec) => {
                let (ok, version) = probe_cli(spec, cli);
                (Some(ok), version)
            }
            None => (None, None),
        };
        let live = agents
            .iter()
            .filter(|a| active(a) && a.provider == id)
            .count();
        harness_obs.insert(
            id.to_string(),
            json!({"installed": installed, "version": version, "live": live}),
        );
    }
    let mut model_obs = Map::new();
    for model in &overlay.models {
        let id = model["id"].as_str().unwrap_or("");
        let live = agents
            .iter()
            .filter(|a| active(a) && agent_model(a) == Some(id))
            .count();
        model_obs.insert(id.to_string(), json!({"live": live}));
    }
    let mut profile_obs = Map::new();
    let mut profile_rows = Vec::new();
    for profile in profiles {
        let files: Vec<Value> = ["pi", "claude"]
            .into_iter()
            .map(|harness| {
                let path = export_path(pm_dir, harness, &profile.id);
                json!({
                    "harness": harness,
                    "path": path.display().to_string(),
                    "status": export_status(pm_dir, harness, &profile.id, profile),
                })
            })
            .collect();
        let used: Vec<&str> = agents
            .iter()
            .filter(|a| active(a) && agent_profile(a) == Some(profile.id.as_str()))
            .map(|a| a.alias.as_str())
            .collect();
        profile_obs.insert(
            profile.id.clone(),
            json!({
                "version": digest(&profile.text)[..12],
                "usedBy": used,
                "history": profile_history(history, &profile.id),
                "files": files,
            }),
        );
        profile_rows.push(json!({
            "id": profile.id,
            "role": profile.role,
            "model": profile.model,
            "job": profile.job,
        }));
    }
    let mut pins = Vec::new();
    if let Some(policy) = policy {
        for spec in &policy.providers {
            if let Some((pkg, pinned)) = spec.rsplit_once('@') {
                pins.push(json!({"pkg": pkg, "pinned": pinned}));
            }
        }
    }
    if pins.is_empty() {
        pins = overlay.pins.clone();
    }
    json!({
        "revision": token,
        "config": {
            "harnesses": overlay.harnesses,
            "providers": overlay.providers,
            "models": overlay.models,
            "profiles": profile_rows,
            "scope": overlay.scope,
            "roleDefaults": overlay.role_defaults,
            "pins": pins,
        },
        "observations": {
            "harnesses": harness_obs,
            "models": model_obs,
            "profiles": profile_obs,
        },
        "catalogs": {},
        "history": all_profile_changes(history),
    })
}

fn history_row(event: &Value, change: &Value) -> Value {
    let revision = event.get("revision").and_then(Value::as_i64);
    json!({
        "id": change.get("id").and_then(Value::as_str).unwrap_or(""),
        "at": revision.map(|n| format!("rev {n}")).unwrap_or_else(|| "rev".to_string()),
        "what": change.get("what").and_then(Value::as_str).unwrap_or("updated"),
        "revision": revision,
        "actor": event.get("actor").cloned().unwrap_or(Value::Null),
        "tombstone": change.get("tombstone").cloned().unwrap_or(json!(false)),
    })
}

fn profile_history(history: &[Value], id: &str) -> Vec<Value> {
    let mut out = Vec::new();
    for event in history {
        let Some(changes) = event.get("changes").and_then(Value::as_array) else {
            continue;
        };
        for change in changes {
            if change.get("id").and_then(Value::as_str) != Some(id) {
                continue;
            }
            out.push(history_row(event, change));
        }
    }
    out
}

fn all_profile_changes(history: &[Value]) -> Vec<Value> {
    let mut out = Vec::new();
    for event in history {
        let Some(changes) = event.get("changes").and_then(Value::as_array) else {
            continue;
        };
        for change in changes {
            out.push(history_row(event, change));
        }
    }
    out
}

/// After import, `pm.yaml` `[pi]` is not a launch input. A byte difference
/// from the settings row is drift; a match is only a retired source.
pub(super) fn retired_pi(pm_dir: &Path, imported: bool, stored: &Option<PiPolicy>) -> Vec<Value> {
    if !imported {
        return Vec::new();
    }
    let status = match pi_policy::read(pm_dir) {
        Err(_) => "drift",
        Ok(on_disk) => {
            let same = serde_json::to_value(&on_disk).ok() == serde_json::to_value(stored).ok();
            if same {
                "retired"
            } else {
                "drift"
            }
        }
    };
    vec![json!({
        "source": pm_dir.join("pm.yaml").display().to_string(),
        "section": "[pi]",
        "status": status,
        "effect": "launch uses the settings row, not this file",
    })]
}

pub(super) fn with_retired(mut snapshot: Value, sources: Vec<Value>) -> Value {
    snapshot["retiredSources"] = json!(sources);
    snapshot
}

/// One registered agent reduced to the fields the launch gate reads.
pub(super) struct FleetRow<'a> {
    pub(super) alias: &'a str,
    pub(super) provider: &'a str,
    pub(super) model: Option<&'a str>,
}

/// CAD-1624: evaluate every registered agent against the stored Pi policy —
/// the same launch check ([`pi_policy::require_allowed`]) — so a policy edit
/// can be inspected before it strands the fleet.
///
/// Read-only: nothing is launched, mutated or written. An agent on an endpoint
/// that does not consume the Pi policy (a native CLI provider) is counted as
/// `not_gated`, never as a refusal.
pub fn fleet_check(policy: Option<&PiPolicy>, agents: &[Agent]) -> Value {
    let rows: Vec<FleetRow> = agents
        .iter()
        .map(|agent| FleetRow {
            alias: &agent.alias,
            provider: &agent.provider,
            // The launch reads `params.model` only: the registration-time
            // `model` column is a label, never a fallback (CAD-559).
            model: agent
                .params
                .as_ref()
                .and_then(|params| params.get("model"))
                .and_then(Value::as_str),
        })
        .collect();
    fleet_verdicts(policy, &rows)
}

pub(super) fn fleet_verdicts(policy: Option<&PiPolicy>, rows: &[FleetRow]) -> Value {
    let gated = |provider: &str| {
        registry::SPECS.iter().any(|spec| {
            !spec.internal
                && spec.provider == provider
                && spec.capabilities.contains(&"managed_pi_rpc")
        })
    };
    let mut refused = Vec::new();
    let mut checked = 0usize;
    let mut not_gated = 0usize;
    for row in rows {
        if !gated(row.provider) {
            not_gated += 1;
            continue;
        }
        checked += 1;
        // `PiModels::allow_for` treats every non-master role as worker.
        let role = if row.alias == "master" {
            "master"
        } else {
            "worker"
        };
        // Trim only to detect a missing/blank model: `PiAdapter::open` passes
        // the original non-empty string to the exact-membership allowlist
        // check, so a padded id is refused at launch and must be refused here.
        let (model, refusal) = match row.model.filter(|model| !model.trim().is_empty()) {
            Some(model) => (
                Some(model),
                pi_policy::require_allowed(policy, role, model).err(),
            ),
            // `PiAdapter::open` refuses a row with no `params.model` before
            // the allowlist check — it never falls back to the registration
            // label or the role default (CAD-559). Say the same thing.
            None => (
                None,
                Some(Error::rejected(format!(
                    "pi agent '{}' has no model configured — pass --model <provider/id> \
                     or configure the {role} default in Settings > Agents; a silent \
                     provider fallback is never used (CAD-559)",
                    row.alias
                ))),
            ),
        };
        if let Some(err) = refusal {
            refused.push(json!({
                "alias": row.alias,
                "provider": row.provider,
                "model": model,
                "role": role,
                "reason": err.to_string(),
            }));
        }
    }
    json!({
        "checked": checked,
        "launchable": checked.saturating_sub(refused.len()),
        "refused": refused,
        "not_gated": not_gated,
        "policy": policy.map(|p| json!({
            "providers": p.providers,
            "allow": p.models.allow,
            "master_allow": p.models.master_allow,
            "worker_allow": p.models.worker_allow,
            "default": {"master": p.models.default.master, "worker": p.models.default.worker},
        })).unwrap_or(Value::Null),
    })
}
