use std::collections::{BTreeMap, BTreeSet};

use serde_json::{json, Map, Value};

use super::{
    active, agent_model, agent_profile, array_field, bool_req, check_ident, check_markdown,
    check_short, normalize_pin, parse_agent, parse_pin_text, refuse_runtime_names, registry_cli,
    str_field, tri_bool, Overlay, Profile,
};
use crate::adapter::registry;
use crate::error::{Error, Result};
use crate::model_defaults::{
    validate_model_id, ModelDefaults, ModelSelector, ProviderDefaults, TEAM_ROLES,
};
use crate::pi_policy::PiPolicy;
use crate::store::Agent;

fn overlay_from(value: &Value) -> Overlay {
    let empty = Map::new();
    let obj = value.as_object().unwrap_or(&empty);
    let harnesses = obj
        .get("harnesses")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    let providers = obj
        .get("providers")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    let models = obj
        .get("models")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    let mut scope = BTreeMap::new();
    if let Some(map) = obj.get("scope").and_then(Value::as_object) {
        for (k, v) in map {
            if let Some(s) = v.as_str() {
                scope.insert(k.clone(), s.to_string());
            }
        }
    }
    let mut role_defaults = BTreeMap::new();
    if let Some(map) = obj.get("roleDefaults").and_then(Value::as_object) {
        for (k, v) in map {
            if let Some(s) = v.as_str() {
                role_defaults.insert(k.clone(), s.to_string());
            }
        }
    }
    let pins = obj
        .get("pins")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    Overlay {
        harnesses,
        providers,
        models,
        scope,
        role_defaults,
        pins,
    }
}

pub(super) fn parse_overlay(config: &Value) -> Result<Overlay> {
    let obj = config
        .as_object()
        .ok_or_else(|| Error::invalid("invalid_config", "config must be an object"))?;
    let harnesses = array_field(obj, "harnesses")?;
    let providers = array_field(obj, "providers")?;
    let models = array_field(obj, "models")?;
    let mut seen_h = BTreeSet::new();
    let mut norm_h = Vec::new();
    for harness in harnesses {
        let id = str_field(harness, "id")?;
        let label = str_field(harness, "label")?;
        let cli = str_field(harness, "cli")?;
        let note = str_field(harness, "note")?;
        check_short("harness label", &label, 120)?;
        check_short("harness note", &note, 400)?;
        if !seen_h.insert(id.clone()) {
            return Err(Error::invalid(
                "invalid_config",
                format!("duplicate harness '{id}'"),
            ));
        }
        if registry_cli(&id, &cli).is_none() {
            return Err(Error::invalid(
                "invalid_config",
                format!("harness '{id}' cli '{cli}' is not a registered adapter program"),
            ));
        }
        if cli.contains('/') || cli.contains('\\') {
            return Err(Error::invalid(
                "invalid_config",
                "harness cli must be a registry program name, not a path",
            ));
        }
        norm_h.push(json!({"id": id, "label": label, "cli": cli, "note": note}));
    }
    let mut seen_p = BTreeSet::new();
    let mut norm_p = Vec::new();
    for provider in providers {
        let id = str_field(provider, "id")?;
        check_ident("provider", &id)?;
        let label = str_field(provider, "label")?;
        let kind = str_field(provider, "kind")?;
        let mut pin = str_field(provider, "pin")?;
        let gate = bool_req(provider, "gate")?;
        let paid = bool_req(provider, "paid")?;
        let note = str_field(provider, "note")?;
        check_short("provider label", &label, 120)?;
        check_short("provider note", &note, 400)?;
        check_short("provider pin", &pin, 120)?;
        if !matches!(kind.as_str(), "Pi extension" | "native CLI") {
            return Err(Error::invalid(
                "invalid_config",
                "provider kind must be 'Pi extension' or 'native CLI'",
            ));
        }
        if (kind == "Pi extension") != gate {
            return Err(Error::invalid(
                "invalid_config",
                format!("provider '{id}' gate must be true only for a Pi extension"),
            ));
        }
        if !pin.is_empty() {
            if pin.contains('@') {
                parse_pin_text(&pin)?;
            } else {
                pin = normalize_pin(&pin)?;
            }
        }
        if !seen_p.insert(id.clone()) {
            return Err(Error::invalid(
                "invalid_config",
                format!("duplicate provider '{id}'"),
            ));
        }
        norm_p.push(json!({
            "id": id, "label": label, "kind": kind, "pin": pin, "gate": gate, "paid": paid, "note": note,
        }));
    }
    let mut seen_m = BTreeSet::new();
    let mut norm_m = Vec::new();
    for model in models {
        let id = validate_model_id(str_field(model, "id")?.as_str())?;
        let provider = str_field(model, "provider")?;
        if !seen_p.contains(&provider) {
            return Err(Error::invalid(
                "invalid_config",
                format!("model '{id}' names unknown provider '{provider}'"),
            ));
        }
        let ctx = str_field(model, "ctx")?;
        let out = str_field(model, "out")?;
        check_short("model ctx", &ctx, 32)?;
        check_short("model out", &out, 32)?;
        let thinking = tri_bool(model, "thinking")?;
        let images = tri_bool(model, "images")?;
        if !seen_m.insert(id.clone()) {
            return Err(Error::invalid(
                "invalid_config",
                format!("duplicate model '{id}'"),
            ));
        }
        norm_m.push(json!({
            "id": id, "provider": provider, "ctx": ctx, "out": out, "thinking": thinking, "images": images,
        }));
    }
    let scope_val = obj
        .get("scope")
        .ok_or_else(|| Error::invalid("invalid_config", "config.scope is required"))?;
    let scope_obj = scope_val
        .as_object()
        .ok_or_else(|| Error::invalid("invalid_config", "config.scope must be an object"))?;
    let mut scope = BTreeMap::new();
    for (key, value) in scope_obj {
        if !seen_m.contains(key) {
            continue;
        }
        let provider = norm_m
            .iter()
            .find(|row| row["id"].as_str() == Some(key.as_str()))
            .and_then(|row| row["provider"].as_str())
            .unwrap_or("");
        let kind = norm_p
            .iter()
            .find(|row| row["id"].as_str() == Some(provider))
            .and_then(|row| row["kind"].as_str())
            .unwrap_or("");
        if kind == "native CLI" {
            continue;
        }
        let mode = value.as_str().ok_or_else(|| {
            Error::invalid("invalid_config", format!("scope '{key}' must be a string"))
        })?;
        if !matches!(mode, "off" | "allow" | "master" | "worker") {
            return Err(Error::invalid(
                "invalid_config",
                format!("scope '{key}' must be off, allow, master, or worker"),
            ));
        }
        scope.insert(key.clone(), mode.to_string());
    }
    for id in &seen_m {
        if scope.contains_key(id) {
            continue;
        }
        let provider = norm_m
            .iter()
            .find(|row| row["id"].as_str() == Some(id.as_str()))
            .and_then(|row| row["provider"].as_str())
            .unwrap_or("");
        let kind = norm_p
            .iter()
            .find(|row| row["id"].as_str() == Some(provider))
            .and_then(|row| row["kind"].as_str())
            .unwrap_or("");
        if kind == "native CLI" {
            continue;
        }
        return Err(Error::invalid(
            "invalid_config",
            format!("model '{id}' needs a scope"),
        ));
    }
    let roles_val = obj
        .get("roleDefaults")
        .ok_or_else(|| Error::invalid("invalid_config", "config.roleDefaults is required"))?;
    let roles_obj = roles_val
        .as_object()
        .ok_or_else(|| Error::invalid("invalid_config", "config.roleDefaults must be an object"))?;
    let mut role_defaults = BTreeMap::new();
    for (role, _) in TEAM_ROLES {
        let value = roles_obj.get(*role).ok_or_else(|| {
            Error::invalid("invalid_config", format!("roleDefaults missing '{role}'"))
        })?;
        let model = value.as_str().ok_or_else(|| {
            Error::invalid(
                "invalid_config",
                format!("roleDefaults '{role}' must be a string"),
            )
        })?;
        if !model.is_empty() && !seen_m.contains(model) {
            return Err(Error::invalid(
                "invalid_config",
                format!("roleDefaults '{role}' names unknown model '{model}'"),
            ));
        }
        role_defaults.insert((*role).to_string(), model.to_string());
    }
    for key in roles_obj.keys() {
        if !TEAM_ROLES.iter().any(|(id, _)| id == key) {
            return Err(Error::invalid(
                "invalid_config",
                format!("unknown roleDefaults key '{key}'"),
            ));
        }
    }
    let pins_in = obj
        .get("pins")
        .and_then(Value::as_array)
        .ok_or_else(|| Error::invalid("invalid_config", "config.pins must be an array"))?;
    let mut pins = Vec::new();
    let mut seen_pins = BTreeSet::new();
    for pin in pins_in {
        let pkg = str_field(pin, "pkg")?;
        let pinned = str_field(pin, "pinned")?;
        check_short("pin package", &pkg, 80)?;
        check_short("pin version", &pinned, 80)?;
        let spec = format!("{pkg}@{pinned}");
        parse_pin_text(&spec)?;
        if !seen_pins.insert(spec) {
            return Err(Error::invalid(
                "invalid_config",
                format!("duplicate pin '{pkg}'"),
            ));
        }
        pins.push(json!({"pkg": pkg, "pinned": pinned}));
    }
    Ok(Overlay {
        harnesses: norm_h,
        providers: norm_p,
        models: norm_m,
        scope,
        role_defaults,
        pins,
    })
}

pub(super) fn parse_profiles(config: &Value, overlay: &Overlay) -> Result<Vec<Profile>> {
    let rows = config
        .get("profiles")
        .and_then(Value::as_array)
        .ok_or_else(|| Error::invalid("invalid_config", "config.profiles must be an array"))?;
    let mut out = Vec::new();
    let mut seen = BTreeSet::new();
    for row in rows {
        let id = str_field(row, "id")?;
        if id == "master" {
            return Err(Error::rejected(
                "profile id 'master' is the master briefing, not a settings profile",
            ));
        }
        check_slug(&id)?;
        let role = str_field(row, "role")?;
        if !crate::model_defaults::canonical_team_role(&role) {
            return Err(Error::invalid(
                "invalid_config",
                format!("profile '{id}' role '{role}' is not a team role"),
            ));
        }
        let model = validate_model_id(&str_field(row, "model")?)?;
        if model != "inherit" {
            let known = overlay
                .models
                .iter()
                .any(|row| row["id"].as_str() == Some(model.as_str()));
            if !known {
                return Err(Error::invalid(
                    "invalid_config",
                    format!("profile '{id}' names unknown model '{model}'"),
                ));
            }
        }
        let job = str_field(row, "job")?;
        if job.trim().is_empty() {
            return Err(Error::invalid(
                "invalid_config",
                format!("profile '{id}' job is empty"),
            ));
        }
        check_markdown("profile job", &job, crate::master::AGENT_MAX_CHARS)?;
        if !seen.insert(id.clone()) {
            return Err(Error::invalid(
                "invalid_config",
                format!("duplicate profile '{id}'"),
            ));
        }
        let profile = Profile {
            id,
            role,
            model,
            job,
            text: String::new(),
            catalogue: None,
            look: None,
        };
        out.push(profile);
    }
    out.sort_by(|a, b| a.id.cmp(&b.id));
    Ok(out)
}

fn check_slug(slug: &str) -> Result<()> {
    if slug.is_empty()
        || slug.len() > 64
        || !slug
            .chars()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-')
    {
        return Err(Error::rejected(format!(
            "Bad agent slug '{slug}' — lowercase letters, digits and '-'"
        )));
    }
    Ok(())
}

fn ids_of(rows: &[Value]) -> BTreeSet<&str> {
    rows.iter().filter_map(|row| row["id"].as_str()).collect()
}

pub(super) fn check_references(
    previous_overlay: &Overlay,
    overlay: &Overlay,
    profiles: &[Profile],
    previous: &[Profile],
    agents: &[Agent],
) -> Result<()> {
    let next_models = ids_of(&overlay.models);
    let runtime_aliases: Vec<&str> = agents.iter().map(|a| a.alias.as_str()).collect();
    refuse_runtime_names(profiles, previous, &runtime_aliases)?;
    for profile in profiles {
        if profile.model != "inherit" && !next_models.contains(profile.model.as_str()) {
            return Err(Error::invalid(
                "dangling_reference",
                format!(
                    "profile '{}' still names model '{}'",
                    profile.id, profile.model
                ),
            ));
        }
    }
    let prev_models = ids_of(&previous_overlay.models);
    let removed_models: Vec<&str> = prev_models.difference(&next_models).copied().collect();
    let prev_harness = ids_of(&previous_overlay.harnesses);
    let next_harness = ids_of(&overlay.harnesses);
    let prev_providers = ids_of(&previous_overlay.providers);
    let next_providers = ids_of(&overlay.providers);
    for agent in agents.iter().filter(|a| active(a)) {
        if let Some(model) = agent_model(agent) {
            if removed_models.contains(&model) {
                return Err(Error::rejected(format!(
                    "model '{model}' is still used by active agent '{}'",
                    agent.alias
                )));
            }
        }
        if let Some(id) = agent_profile(agent) {
            if previous.iter().any(|p| p.id == id) && !profiles.iter().any(|p| p.id == id) {
                return Err(Error::rejected(format!(
                    "profile '{id}' is still used by active agent '{}'",
                    agent.alias
                )));
            }
        }
        if prev_harness.contains(agent.provider.as_str())
            && !next_harness.contains(agent.provider.as_str())
        {
            return Err(Error::rejected(format!(
                "harness '{}' still has active agent '{}'",
                agent.provider, agent.alias
            )));
        }
        if prev_providers.contains(agent.provider.as_str())
            && !next_providers.contains(agent.provider.as_str())
        {
            return Err(Error::rejected(format!(
                "provider '{}' still has active agent '{}'",
                agent.provider, agent.alias
            )));
        }
    }
    Ok(())
}

pub(super) fn project_defaults(
    current: &ModelDefaults,
    overlay: &Overlay,
) -> Result<ModelDefaults> {
    let mut config = current.clone();
    let previous = overlay_from(&current.agent_settings);
    for (role, _) in TEAM_ROLES {
        let old = previous
            .role_defaults
            .get(*role)
            .map(String::as_str)
            .unwrap_or("");
        let new = overlay
            .role_defaults
            .get(*role)
            .map(String::as_str)
            .unwrap_or("");
        if old.is_empty() || old == new {
            continue;
        }
        let Some(target) = launch_target(&previous, old) else {
            continue;
        };
        let Some(provider) = config.providers.get_mut(&target) else {
            continue;
        };
        if provider.roles.get(*role).and_then(selector_model) == Some(old) {
            provider.roles.remove(*role);
        }
    }
    for (role, model) in &overlay.role_defaults {
        if model.is_empty() {
            continue;
        }
        let target = launch_target(overlay, model).ok_or_else(|| {
            Error::invalid(
                "invalid_config",
                format!("role default '{model}' has no launch provider"),
            )
        })?;
        config
            .providers
            .entry(target)
            .or_insert_with(|| ProviderDefaults {
                default: ModelSelector::ProviderDefault,
                roles: BTreeMap::new(),
            })
            .roles
            .insert(
                role.clone(),
                ModelSelector::Model {
                    model: model.clone(),
                },
            );
    }
    config.agent_settings = overlay_value(overlay);
    Ok(config)
}

fn launch_target(overlay: &Overlay, model: &str) -> Option<String> {
    let record = overlay
        .models
        .iter()
        .find(|row| row["id"].as_str() == Some(model))?;
    let provider = record["provider"].as_str().unwrap_or("");
    match provider_kind(overlay, provider) {
        "Pi extension" => Some("pi".to_string()),
        "native CLI" if registry::model_provider_ids().contains(&provider) => {
            Some(provider.to_string())
        }
        _ => None,
    }
}

fn selector_model(selector: &ModelSelector) -> Option<&str> {
    match selector {
        ModelSelector::Model { model } => Some(model.as_str()),
        ModelSelector::ProviderDefault => None,
    }
}

/// Role defaults shown to the UI follow the central provider map. A stored
/// overlay entry is kept only while that provider role is still the same
/// model. A reset or a native replacement becomes empty instead of a stale
/// claim. Unrelated provider roles are not copied into the map.
fn viewed_overlay(defaults: &ModelDefaults) -> Overlay {
    let mut overlay = overlay_from(&defaults.agent_settings);
    let mut roles = BTreeMap::new();
    for (role, _) in TEAM_ROLES {
        let claimed = overlay
            .role_defaults
            .get(*role)
            .cloned()
            .unwrap_or_default();
        let visible = if claimed.is_empty() {
            String::new()
        } else if launch_target(&overlay, &claimed)
            .as_deref()
            .and_then(|target| defaults.providers.get(target))
            .and_then(|provider| provider.roles.get(*role))
            .and_then(selector_model)
            == Some(claimed.as_str())
        {
            claimed
        } else {
            String::new()
        };
        roles.insert((*role).to_string(), visible);
    }
    overlay.role_defaults = roles;
    overlay
}

/// Show configured Pi ids that are not yet copied into the overlay. This
/// does not add catalog text. A later save stores whatever the client sends.
pub(super) fn present_overlay(defaults: &ModelDefaults, policy: Option<&PiPolicy>) -> Overlay {
    let mut overlay = viewed_overlay(defaults);
    let Some(policy) = policy else {
        return overlay;
    };
    let mut known = BTreeSet::new();
    for model in &overlay.models {
        if let Some(id) = model["id"].as_str() {
            known.insert(id.to_string());
        }
    }
    let mut added = false;
    for (id, mode) in policy_scope_view(policy) {
        overlay.scope.entry(id.clone()).or_insert(mode);
        if known.insert(id.clone()) {
            overlay.models.push(json!({
                "id": id,
                "provider": "pi",
                "ctx": "",
                "out": "",
                "thinking": null,
                "images": null,
            }));
            added = true;
        }
    }
    if added
        && !overlay
            .providers
            .iter()
            .any(|row| row["kind"].as_str() == Some("Pi extension"))
    {
        overlay.providers.push(json!({
            "id": "pi",
            "label": "Pi",
            "kind": "Pi extension",
            "pin": "",
            "gate": true,
            "paid": false,
            "note": "",
        }));
    }
    for spec in &policy.providers {
        let Some((pkg, pinned)) = spec.rsplit_once('@') else {
            continue;
        };
        if overlay
            .pins
            .iter()
            .any(|row| row["pkg"].as_str() == Some(pkg))
        {
            continue;
        }
        overlay.pins.push(json!({"pkg": pkg, "pinned": pinned}));
    }
    if let Some(model) = policy.models.default.worker.as_deref() {
        let slot = overlay
            .role_defaults
            .entry("worker".to_string())
            .or_default();
        if slot.is_empty()
            && overlay
                .scope
                .get(model)
                .is_some_and(|mode| mode == "allow" || mode == "worker")
        {
            *slot = model.to_string();
        }
    }
    overlay
}

fn policy_scope_view(policy: &PiPolicy) -> Vec<(String, String)> {
    let mut ids: Vec<&str> = policy
        .models
        .allow
        .iter()
        .chain(policy.models.master_allow.iter().flatten())
        .chain(policy.models.worker_allow.iter().flatten())
        .chain(policy.models.default.master.iter())
        .chain(policy.models.default.worker.iter())
        .map(String::as_str)
        .collect();
    ids.sort_unstable();
    ids.dedup();
    ids.into_iter()
        .map(|id| {
            let master = policy
                .models
                .allow_for("master")
                .iter()
                .any(|row| row == id);
            let worker = policy
                .models
                .allow_for("worker")
                .iter()
                .any(|row| row == id);
            let mode = match (master, worker) {
                (true, true) => "allow",
                (true, false) => "master",
                (false, true) => "worker",
                (false, false) => "off",
            };
            (id.to_string(), mode.to_string())
        })
        .collect()
}

fn overlay_value(overlay: &Overlay) -> Value {
    json!({
        "harnesses": overlay.harnesses,
        "providers": overlay.providers,
        "models": overlay.models,
        "scope": overlay.scope,
        "roleDefaults": overlay.role_defaults,
        "pins": overlay.pins,
    })
}

pub(super) fn provider_kind<'a>(overlay: &'a Overlay, id: &str) -> &'a str {
    overlay
        .providers
        .iter()
        .find(|p| p["id"].as_str() == Some(id))
        .and_then(|p| p["kind"].as_str())
        .unwrap_or("")
}

pub(super) fn profiles_from(bodies: &[crate::store::ProfileBody]) -> Result<Vec<Profile>> {
    bodies
        .iter()
        .map(|body| parse_agent(&body.id, &body.text))
        .collect()
}

fn pi_scopes(overlay: &Overlay) -> BTreeMap<String, String> {
    let mut scopes = BTreeMap::new();
    for model in &overlay.models {
        let id = model["id"].as_str().unwrap_or("");
        let provider = model["provider"].as_str().unwrap_or("");
        if provider_kind(overlay, provider) != "Pi extension" {
            continue;
        }
        let mode = overlay.scope.get(id).map(String::as_str).unwrap_or("off");
        scopes.insert(id.to_string(), mode.to_string());
    }
    scopes
}

fn pi_pins(overlay: &Overlay) -> BTreeSet<String> {
    let mut pins = BTreeSet::new();
    for pin in &overlay.pins {
        let pkg = pin["pkg"].as_str().unwrap_or("");
        let pinned = pin["pinned"].as_str().unwrap_or("");
        if !pkg.is_empty() && !pinned.is_empty() {
            pins.insert(format!("{pkg}@{pinned}"));
        }
    }
    for provider in &overlay.providers {
        if provider["kind"].as_str() != Some("Pi extension") {
            continue;
        }
        let pin = provider["pin"].as_str().unwrap_or("");
        if pin.is_empty() {
            continue;
        }
        if let Ok(spec) = normalize_pin(pin) {
            pins.insert(spec);
        }
    }
    pins
}

pub(super) fn project_pi(stored: &Option<PiPolicy>, overlay: &Overlay) -> Result<Option<PiPolicy>> {
    let scopes = pi_scopes(overlay);
    let pins = pi_pins(overlay);
    if let Some(policy) = stored {
        let canonical_scopes: BTreeMap<String, String> =
            policy_scope_view(policy).into_iter().collect();
        let canonical_pins: BTreeSet<String> = policy.providers.iter().cloned().collect();
        if scopes == canonical_scopes && pins == canonical_pins {
            let mut kept = policy.clone();
            if let Some(model) = overlay.role_defaults.get("worker") {
                let visible = |id: &str| {
                    scopes
                        .get(id)
                        .is_some_and(|mode| mode == "allow" || mode == "worker")
                };
                if model.is_empty() {
                    if kept.models.default.worker.as_deref().is_some_and(visible) {
                        kept.models.default.worker = None;
                    }
                } else if visible(model) {
                    kept.models.default.worker = Some(model.clone());
                }
            }
            kept.validate_public()?;
            return Ok(Some(kept));
        }
    } else if scopes.is_empty() && pins.is_empty() {
        return Ok(None);
    }
    let mut policy = stored.clone().unwrap_or_default();
    let mut allow_scoped = Vec::new();
    let mut global_only = Vec::new();
    let mut master_only = Vec::new();
    let mut worker_only = Vec::new();
    let mut split = false;
    for model in &overlay.models {
        let id = model["id"].as_str().unwrap_or("");
        let provider = model["provider"].as_str().unwrap_or("");
        if provider_kind(overlay, provider) != "Pi extension" || id.is_empty() {
            continue;
        }
        match overlay.scope.get(id).map(String::as_str) {
            Some("allow") => allow_scoped.push(id.to_string()),
            Some("off") => {
                split = true;
                global_only.push(id.to_string());
            }
            Some("master") => {
                split = true;
                master_only.push(id.to_string());
            }
            Some("worker") => {
                split = true;
                worker_only.push(id.to_string());
            }
            _ => {
                split = true;
                global_only.push(id.to_string());
            }
        }
    }
    let mut pin_specs = Vec::new();
    for pin in &overlay.pins {
        let pkg = pin["pkg"].as_str().unwrap_or("");
        let pinned = pin["pinned"].as_str().unwrap_or("");
        if pkg.is_empty() || pinned.is_empty() {
            continue;
        }
        pin_specs.push(format!("{pkg}@{pinned}"));
    }
    for provider in &overlay.providers {
        if provider["kind"].as_str() != Some("Pi extension") {
            continue;
        }
        let pin = provider["pin"].as_str().unwrap_or("");
        if pin.is_empty() {
            continue;
        }
        let spec = normalize_pin(pin)?;
        if !pin_specs.iter().any(|e| e == &spec) {
            pin_specs.push(spec);
        }
    }
    pin_specs.sort();
    pin_specs.dedup();
    allow_scoped.sort();
    global_only.sort();
    master_only.sort();
    worker_only.sort();
    let mut allow = allow_scoped.clone();
    allow.extend(global_only.iter().cloned());
    allow.extend(master_only.iter().cloned());
    allow.extend(worker_only.iter().cloned());
    allow.sort();
    allow.dedup();
    let (master_allow, worker_allow) = if split {
        let mut master_list = allow_scoped.clone();
        master_list.extend(master_only.iter().cloned());
        master_list.sort();
        let mut worker_list = allow_scoped.clone();
        worker_list.extend(worker_only.iter().cloned());
        worker_list.sort();
        (Some(master_list), Some(worker_list))
    } else {
        (None, None)
    };
    policy.providers = pin_specs.clone();
    policy.models.allow = allow.clone();
    policy.models.master_allow = master_allow;
    policy.models.worker_allow = worker_allow;
    let launchable = |model: &str| allow.iter().any(|item| item == model);
    if policy
        .models
        .default
        .master
        .as_ref()
        .is_some_and(|model| !launchable(model))
    {
        policy.models.default.master = None;
    }
    if policy
        .models
        .default
        .worker
        .as_ref()
        .is_some_and(|model| !launchable(model))
    {
        policy.models.default.worker = None;
    }
    if allow.is_empty() && pin_specs.is_empty() {
        policy.models.allow.clear();
        policy.models.master_allow = None;
        policy.models.worker_allow = None;
        policy.models.default.master = None;
        policy.models.default.worker = None;
        policy.providers.clear();
    } else if let Some(model) = overlay.role_defaults.get("worker") {
        policy.models.default.worker = if !model.is_empty()
            && policy
                .models
                .allow_for("worker")
                .iter()
                .any(|item| item == model)
        {
            Some(model.clone())
        } else {
            None
        };
    }
    policy.validate_public()?;
    Ok(Some(policy))
}
