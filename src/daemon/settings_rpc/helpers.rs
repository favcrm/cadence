use std::sync::Arc;

use serde_json::{json, Value};

use super::super::{reject_identity_fields, Shared};
use crate::error::{Error, Result};

// ---------- params hygiene ----------

/// Fields that must never appear on the local command: identity-shaped
/// names (`by`, `as`, `actor`, `caller`, `operator`, `reviewer`, `pane`,
/// `lane`, `pid`, `owner` — refused by `reject_identity_fields`), the
/// `agent` field (requester identity is connection-derived) and the
/// relay's `cli_envelope` (a local caller never presents one — its
/// presence on this socket means a caller is trying to ride the remote
/// authority channel).
pub(super) fn reject_command_fields(params: &Value) -> Result<()> {
    reject_identity_fields(params, "agent settings command")?;
    for field in ["agent", "cli_envelope"] {
        if params.get(field).is_some() {
            return Err(Error::rejected(format!(
                "agent settings command: request field '{field}' is not accepted"
            )));
        }
    }
    Ok(())
}

pub(super) fn payload_of(params: &Value) -> Result<&Value> {
    match params.get("payload") {
        None | Some(Value::Null) => Ok(&Value::Null),
        Some(p) => Ok(p),
    }
}

/// Every payload key must be in `allowed`; `grant_id` and
/// `payload_sha256` are always legal on op payloads.
pub(in super::super) fn check_payload(payload: &Value, allowed: &[&str], op: &str) -> Result<()> {
    let object = payload
        .as_object()
        .ok_or_else(|| Error::rejected(format!("{op} payload must be an object")))?;
    for key in object.keys() {
        if !allowed.contains(&key.as_str()) && key != "grant_id" && key != "payload_sha256" {
            return Err(Error::rejected(format!(
                "{op} payload field '{key}' is not accepted"
            )));
        }
    }
    Ok(())
}

pub(in super::super) fn need_str<'a>(payload: &'a Value, field: &str, op: &str) -> Result<&'a str> {
    payload
        .get(field)
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
        .ok_or_else(|| {
            Error::invalid(
                "invalid_request",
                format!("{op} requires payload field '{field}'"),
            )
        })
}

pub(super) fn opt_bool(payload: &Value, field: &str, op: &str) -> Result<Option<bool>> {
    match payload.get(field) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::Bool(b)) => Ok(Some(*b)),
        _ => Err(Error::invalid(
            "invalid_request",
            format!("{op} payload field '{field}' must be a boolean or null"),
        )),
    }
}

// ---------- config access ----------

/// One authoritative read: the presented config, the revision token
/// and the live observations — a single `agent_settings_get` snapshot
/// so rows and observations can never mix revisions.
pub(in super::super) fn current_view(shared: &Arc<Shared>) -> Result<(String, Value, Value)> {
    let snapshot = shared.rpc_agent_settings_get()?;
    let token = snapshot["revision"]
        .as_str()
        .ok_or_else(|| Error::internal("settings snapshot has no revision token"))?
        .to_string();
    let config = snapshot["config"].clone();
    let observations = snapshot["observations"].clone();
    Ok((token, config, observations))
}

/// Mutations need only the token + config from the one snapshot.
pub(in super::super) fn current_config(shared: &Arc<Shared>) -> Result<(String, Value)> {
    let (token, config, _) = current_view(shared)?;
    Ok((token, config))
}

/// `.put` merge: only the payload's supplied fields land in the row —
/// a mutation grant stays usable without an approved snapshot read,
/// and the digest binds exactly the requested patch. On an existing
/// row absent fields preserve; on a new row `defaults` supplies them
/// or the create refuses.
pub(super) fn merge_row(
    config: &mut Value,
    table: &str,
    payload: &Value,
    op: &str,
    defaults: impl FnOnce(&Value, Option<&Value>) -> Result<Value>,
) -> Result<()> {
    let id = need_str(payload, "id", op)?;
    let rows = config
        .get_mut(table)
        .and_then(Value::as_array_mut)
        .ok_or_else(|| Error::invalid("invalid_config", format!("config.{table} is missing")))?;
    let position = rows
        .iter()
        .position(|row| row.get("id").and_then(Value::as_str) == Some(id));
    let existing = position.map(|i| rows[i].clone());
    let merged = defaults(payload, existing.as_ref())?;
    match position {
        Some(i) => rows[i] = merged,
        None => rows.push(merged),
    }
    Ok(())
}

/// Required-on-create string: supplied wins, then the stored row, else
/// a refusal that names the field.
pub(super) fn merge_str(
    payload: &Value,
    existing: Option<&Value>,
    field: &str,
    op: &str,
) -> Result<String> {
    if let Some(v) = payload.get(field) {
        return match v.as_str() {
            Some(s) if !s.is_empty() => Ok(s.to_string()),
            _ => Err(Error::invalid(
                "invalid_request",
                format!("{op} payload field '{field}' must be a non-empty string"),
            )),
        };
    }
    existing
        .and_then(|row| row.get(field))
        .and_then(Value::as_str)
        .map(str::to_string)
        .ok_or_else(|| {
            Error::invalid(
                "invalid_request",
                format!("{op} requires payload field '{field}' (no stored value)"),
            )
        })
}

/// Optional string: supplied wins, then stored, then `default`.
pub(super) fn merge_str_opt(
    payload: &Value,
    existing: Option<&Value>,
    field: &str,
    default: &str,
) -> Result<String> {
    if let Some(v) = payload.get(field) {
        return match v.as_str() {
            Some(s) => Ok(s.to_string()),
            _ => Err(Error::invalid(
                "invalid_request",
                format!("payload field '{field}' must be a string"),
            )),
        };
    }
    Ok(existing
        .and_then(|row| row.get(field))
        .and_then(Value::as_str)
        .map(str::to_string)
        .unwrap_or_else(|| default.to_string()))
}

/// Optional bool: supplied wins, then stored, else `None` for the
/// caller to default.
pub(super) fn merge_bool(
    payload: &Value,
    existing: Option<&Value>,
    field: &str,
    op: &str,
) -> Result<Option<bool>> {
    if let Some(v) = payload.get(field) {
        return match v.as_bool() {
            Some(b) => Ok(Some(b)),
            _ => Err(Error::invalid(
                "invalid_request",
                format!("{op} payload field '{field}' must be a boolean"),
            )),
        };
    }
    Ok(existing
        .and_then(|row| row.get(field))
        .and_then(Value::as_bool))
}

/// Refuse a stale or absent expected revision. `expected` is what the
/// caller observed; `current` is the live token.
pub(in super::super) fn expect_revision(expected: Option<&str>, current: &str) -> Result<()> {
    match expected {
        Some(token) if token == current => Ok(()),
        Some(token) => Err(Error::conflict(
            0,
            format!("settings revision is {current} (expected {token})"),
        )),
        None => Err(Error::invalid(
            "invalid_request",
            format!("expected_revision is required (current revision is {current})"),
        )),
    }
}

/// What role `role` actually launches with, resolved the way launch
/// resolution resolves it: a stored claim wins only while the target
/// provider's role selector still records that exact model (a reset
/// or native replacement makes the claim stale, not effective); an
/// empty claim inherits — the provider role selector when one exists,
/// then the provider baseline, then provider_default. `claim` is the
/// raw `roleDefaults` string.
pub(in super::super) fn role_resolution(
    config: &Value,
    defaults: &crate::model_defaults::ModelDefaults,
    pi: Option<&crate::pi_policy::PiPolicy>,
    role: &str,
    claim: &str,
) -> Result<Value> {
    let mut rows = serde_json::Map::new();
    // The launch providers a claim or an inherit can land on: the pi
    // policy when a Pi-family provider exists, plus every native
    // provider id.
    let wants_pi = has_pi_provider(config)
        || !claim.is_empty()
            && launch_provider_of(config, claim)
                .is_some_and(|provider| crate::adapter::registry::pi_family_provider(&provider));
    if wants_pi {
        // Pi defaults are runtime-role shaped; the final resolver also
        // supplies the platform fallback when no policy default is set.
        rows.insert(
            "pi".to_string(),
            provider_role_row(defaults, "pi", role, pi)?,
        );
    }
    for provider in crate::adapter::registry::model_provider_ids() {
        if provider == "pi" {
            continue;
        }
        let policy = if crate::adapter::registry::pi_family_provider(provider) {
            pi
        } else {
            None
        };
        rows.insert(
            provider.to_string(),
            provider_role_row(defaults, provider, role, policy)?,
        );
    }
    Ok(json!({
        "requested": claim,
        "providers": Value::Object(rows),
    }))
}

/// The selector state for one (provider, role), in launch order: the
/// role's own selector wins, else the provider baseline - the same
/// precedence `inherit` applies at launch. A concrete model there is the
/// answer. With no concrete team model, Pi uses its stored runtime-role
/// default, then the existing final resolver's platform fallback.
fn provider_role_row(
    defaults: &crate::model_defaults::ModelDefaults,
    provider: &str,
    role: &str,
    pi: Option<&crate::pi_policy::PiPolicy>,
) -> Result<Value> {
    let team = defaults.providers.get(provider).map(|entry| {
        if let Some(selector) = entry.roles.get(role) {
            (selector, crate::model_defaults::SOURCE_ROLE_DEFAULT)
        } else {
            (
                &entry.default,
                crate::model_defaults::SOURCE_PROVIDER_BASELINE,
            )
        }
    });
    match team {
        Some((crate::model_defaults::ModelSelector::Model { model }, source)) => {
            Ok(json!({"model": model, "source": source}))
        }
        _ if crate::adapter::registry::pi_family_provider(provider) => {
            let runtime_role = if role == "master" { "master" } else { "worker" };
            let configured = pi.and_then(|policy| {
                if runtime_role == "master" {
                    policy.models.default.master.as_deref()
                } else {
                    policy.models.default.worker.as_deref()
                }
            });
            if let Some(model) = configured {
                return Ok(json!({
                    "model": model,
                    "source": crate::model_defaults::SOURCE_PI_POLICY_DEFAULT,
                }));
            }
            let (model, platform) =
                crate::pi_policy::resolve_model_with_source(pi, runtime_role, None)?;
            Ok(json!({
                "model": model,
                "source": if platform {
                    crate::model_defaults::SOURCE_PLATFORM_DEFAULT
                } else {
                    crate::model_defaults::SOURCE_PI_POLICY_DEFAULT
                },
            }))
        }
        _ => Ok(json!({
            "model": Value::Null,
            "source": crate::model_defaults::SOURCE_PROVIDER_DEFAULT,
        })),
    }
}

/// Does any provider row carry the "Pi extension" kind — the
/// launch-provider gate for the pi row in the role report.
fn has_pi_provider(config: &Value) -> bool {
    config
        .get("providers")
        .and_then(Value::as_array)
        .map(|providers| {
            providers
                .iter()
                .any(|row| row.get("kind").and_then(Value::as_str) == Some("Pi extension"))
        })
        .unwrap_or(false)
}
/// One provider row's `kind` from the presented config.
pub(in super::super) fn provider_kind_of<'a>(config: &'a Value, provider: &str) -> Option<&'a str> {
    config
        .get("providers")
        .and_then(Value::as_array)?
        .iter()
        .find(|row| row.get("id").and_then(Value::as_str) == Some(provider))?
        .get("kind")
        .and_then(Value::as_str)
}

/// The launch provider for model id `model` — the `launch_target`
/// mapping read off the presented config: a Pi extension provider's
/// models launch on "pi"; a registered native provider's on itself.
/// `None` when the model or its provider is unknown or the kind can
/// not launch — the claim then cannot resolve anywhere.
fn launch_provider_of(config: &Value, model: &str) -> Option<String> {
    let provider = config
        .get("models")
        .and_then(Value::as_array)?
        .iter()
        .find(|row| row.get("id").and_then(Value::as_str) == Some(model))?
        .get("provider")
        .and_then(Value::as_str)?
        .to_string();
    let kind = config
        .get("providers")
        .and_then(Value::as_array)?
        .iter()
        .find(|row| row.get("id").and_then(Value::as_str) == Some(provider.as_str()))?
        .get("kind")
        .and_then(Value::as_str)?;
    match kind {
        "Pi extension" => Some("pi".to_string()),
        "native CLI"
            if crate::adapter::registry::model_provider_ids().contains(&provider.as_str()) =>
        {
            Some(provider)
        }
        _ => None,
    }
}
