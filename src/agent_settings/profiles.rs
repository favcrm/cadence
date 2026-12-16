use serde_json::{json, Value};

use super::{
    agent_profile, digest, parse_agent, present_overlay, render_agent, resolve_model,
    validate_model_harness, Profile, ACTOR,
};
use crate::adapter::registry;
use crate::error::{Error, Result};
use crate::master;
use crate::model_defaults::validate_model_id;
use crate::store::{Agent, Store};

pub struct LaunchProfile {
    pub id: String,
    pub role: String,
    pub model: String,
    pub job: String,
    pub revision: i64,
    pub digest: String,
}

/// What an `inherit` profile launches with: the role default when this
/// harness can carry it, else `inherit` for the runtime to resolve. Never a
/// refusal - only a model the profile or the caller names is strict.
pub(super) fn inherited_launch_model(
    resolved: Option<&str>,
    provider: &str,
    endpoint: &str,
    models: &[Value],
    providers: &[Value],
) -> String {
    match resolved {
        Some(model)
            if registry::supports_model(provider, endpoint)
                && validate_model_harness(model, provider, models, providers).is_ok() =>
        {
            model.to_string()
        }
        _ => "inherit".to_string(),
    }
}

/// Resolve a settings profile for registration. The job is the instruction
/// text. `role` is the team-role lookup, not the runtime role.
pub fn launch_profile(
    store: &Store,
    id: &str,
    provider: &str,
    endpoint: &str,
    requested_model: Option<&str>,
    provider_default: bool,
) -> Result<LaunchProfile> {
    let current = store.settings()?;
    let body = current
        .doc
        .profiles
        .iter()
        .find(|profile| profile.id == id)
        .ok_or_else(|| Error::rejected(format!("unknown profile '{id}'")))?;
    let profile = parse_agent(&body.id, &body.text)?;
    if profile.job.len() > crate::store::MAX_INSTRUCTIONS_BYTES {
        return Err(Error::rejected(format!(
            "profile '{id}' job exceeds the {} UTF-8 byte launch limit",
            crate::store::MAX_INSTRUCTIONS_BYTES,
        )));
    }
    let requested_model = requested_model.map(validate_model_id).transpose()?;
    let overlay = present_overlay(&current.doc.model_defaults, current.doc.pi.as_ref());
    let resolved = resolve_model(&profile, &overlay).map(|(id, _)| id);
    let model = resolved.clone().unwrap_or_else(|| "inherit".to_string());
    // Only a model the profile or the caller names is strict. `inherit`
    // takes the role default when this harness can carry it and otherwise
    // stays `inherit` for the runtime to resolve - it is never a refusal.
    let strict = requested_model
        .clone()
        .or_else(|| (!provider_default && profile.model != "inherit").then(|| model.clone()));
    let mut model = model;
    if let Some(selected) = strict {
        if !registry::supports_model(provider, endpoint) {
            return Err(Error::rejected(format!(
                "harness '{provider}' does not accept a model"
            )));
        }
        let record = overlay
            .models
            .iter()
            .find(|record| record["id"].as_str() == Some(selected.as_str()));
        if record.is_none() && requested_model.is_none() {
            return Err(Error::rejected(format!(
                "profile model '{selected}' has no registered provider"
            )));
        }
        validate_model_harness(&selected, provider, &overlay.models, &overlay.providers)?;
    } else if profile.model == "inherit" && !provider_default {
        model = inherited_launch_model(
            resolved.as_deref(),
            provider,
            endpoint,
            &overlay.models,
            &overlay.providers,
        );
    }
    Ok(LaunchProfile {
        id: profile.id,
        role: profile.role,
        model,
        job: profile.job,
        revision: current.revision,
        digest: digest(&body.text),
    })
}

pub(super) fn check_markdown(label: &str, text: &str, cap: usize) -> Result<()> {
    if text.chars().count() > cap
        || text
            .chars()
            .any(|c| c.is_control() && c != '\n' && c != '\t')
    {
        return Err(Error::invalid(
            "invalid_config",
            format!("{label} must be at most {cap} characters; newlines and tabs are allowed"),
        ));
    }
    Ok(())
}

pub(super) fn check_short(label: &str, text: &str, cap: usize) -> Result<()> {
    if text.chars().count() > cap || text.chars().any(char::is_control) {
        return Err(Error::invalid(
            "invalid_config",
            format!("{label} must be at most {cap} characters without control characters"),
        ));
    }
    Ok(())
}

pub(super) fn check_ident(label: &str, text: &str) -> Result<()> {
    if text.is_empty()
        || text.len() > 64
        || !text
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.'))
    {
        return Err(Error::invalid(
            "invalid_config",
            format!("{label} '{text}' must be 1-64 letters, digits, '.', '_' or '-'"),
        ));
    }
    Ok(())
}

pub(super) fn parse_pin_text(spec: &str) -> Result<()> {
    let Some((name, version)) = spec.rsplit_once('@') else {
        return Err(Error::invalid(
            "invalid_config",
            format!("pin '{spec}' must be name@version"),
        ));
    };
    if name.is_empty()
        || version.is_empty()
        || name.chars().any(char::is_control)
        || version.chars().any(|c| c.is_control() || c == '@')
    {
        return Err(Error::invalid(
            "invalid_config",
            format!("pin '{spec}' must be name@version"),
        ));
    }
    Ok(())
}

pub(super) fn normalize_pin(pin: &str) -> Result<String> {
    if let Some((name, version)) = pin.rsplit_once('@') {
        let spec = format!("{name}@{version}");
        parse_pin_text(&spec)?;
        return Ok(spec);
    }
    if let Some((name, version)) = pin.split_once(' ') {
        if !version.contains(' ') {
            let spec = format!("{name}@{version}");
            parse_pin_text(&spec)?;
            return Ok(spec);
        }
    }
    Err(Error::invalid(
        "invalid_config",
        format!("provider pin '{pin}' must be name@version or 'name version'"),
    ))
}

/// CAD-1989: one profile as the board and `agent context` show it. `role` is
/// the catalogue role's title when the profile came from one, else the team
/// role; `team_role` is always the stored team role.
fn profile_json(profile: &Profile, runtimes: &[String], with_job: bool) -> Value {
    let role = profile
        .catalogue
        .as_deref()
        .and_then(crate::agent_roles::find)
        .map_or(profile.role.as_str(), |role| role.title);
    json!({
        "id": profile.id, "alias": profile.id, "role": role,
        "team_role": profile.role, "catalogue": profile.catalogue,
        "look": profile.look, "job": with_job.then_some(&profile.job),
        "model": profile.model, "runtimes": runtimes,
    })
}

/// Does a settings profile have this id?
pub fn profile_exists(store: &Store, id: &str) -> Result<bool> {
    Ok(store
        .settings()?
        .doc
        .profiles
        .iter()
        .any(|profile| profile.id == id))
}

/// A new runtime may not take an alias a profile holds: two cards with one
/// name would be two things to @-mention. A runtime row that already holds
/// the alias is left to the store's duplicate error, so reopening an old
/// runtime keeps working.
pub fn refuse_profile_alias(store: &Store, alias: &str) -> Result<()> {
    if profile_exists(store, alias)? && store.agent_opt(alias)?.is_none() {
        return Err(Error::rejected(format!(
            "'{alias}' is already an agent profile - give the runtime another alias"
        )));
    }
    Ok(())
}

/// A profile saved under a name a runtime already holds is refused.
pub(super) fn refuse_runtime_names(
    profiles: &[Profile],
    previous: &[Profile],
    runtime_aliases: &[&str],
) -> Result<()> {
    for profile in profiles {
        if !previous.iter().any(|p| p.id == profile.id)
            && runtime_aliases.contains(&profile.id.as_str())
        {
            return Err(Error::rejected(format!(
                "'{}' is already an agent - pick another profile id",
                profile.id
            )));
        }
    }
    Ok(())
}

/// Every settings profile with the aliases of the runtimes registered
/// against it (`params.profile == id`). The job is the operator's to read:
/// `with_job` is false unless the caller proved it. A body that cannot be
/// parsed is logged and skipped, so one bad row does not fail the list.
pub fn profile_list(store: &Store, agents: &[Agent], with_job: bool) -> Result<Vec<Value>> {
    let mut out = Vec::new();
    for body in &store.settings()?.doc.profiles {
        let profile = match parse_agent(&body.id, &body.text) {
            Ok(profile) => profile,
            Err(err) => {
                eprintln!(
                    "cadence: skipping unreadable agent profile '{}': {err}",
                    body.id
                );
                continue;
            }
        };
        let runtimes: Vec<String> = agents
            .iter()
            .filter(|agent| agent_profile(agent) == Some(profile.id.as_str()))
            .map(|agent| agent.alias.clone())
            .collect();
        out.push(profile_json(&profile, &runtimes, with_job));
    }
    Ok(out)
}

/// `cadence agent context <id>` on a local board, in the hosted
/// `agent_profile_context` envelope: `{context: {profile, identity,
/// knowledge, unavailable}}`. A native board keeps no per-profile wiki areas,
/// so each is named in `unavailable` rather than invented. `revision` is the
/// settings revision the profile was read at.
pub fn profile_context(store: &Store, agents: &[Agent], id: &str) -> Result<Value> {
    let listed = profile_list(store, agents, true)?
        .into_iter()
        .find(|profile| profile["id"].as_str() == Some(id))
        .ok_or_else(|| Error::rejected(format!("unknown profile '{id}'")))?;
    let skills = listed["catalogue"]
        .as_str()
        .and_then(crate::agent_roles::find)
        .map_or(&[][..], |role| role.skills);
    let reason = "a native board keeps no per-profile wiki area";
    let area = json!({"available": false, "reason": reason});
    Ok(json!({"context": {
        "profile": {
            "id": listed["id"], "name": listed["alias"], "role": listed["role"],
            "responsibilities": listed["job"], "skills": skills,
            "status": "active", "revision": store.settings()?.revision,
            "model": listed["model"],
        },
        "identity": {
            "attribution": "external",
            "agent_authenticated": false,
            "note": "This profile is context for an external session. Loading it does not authenticate the session as the agent, and it grants no review, merge or execution authority.",
        },
        "knowledge": {"profile": area, "knowledge": area, "memory": area},
        "unavailable": [
            format!("profile: {reason}"),
            format!("knowledge: {reason}"),
            format!("memory: {reason}"),
        ],
    }}))
}

/// A hire from the role catalogue: save a settings profile and nothing else.
/// No runtime row, no home directory, no launch. `job` replaces the role's
/// instructions only when given; a model other than `inherit` must be a
/// registered one (an explicit model stays strict).
pub fn create_catalogue_profile(
    store: &Store,
    alias: &str,
    role: &crate::agent_roles::Role,
    look: &str,
    job: Option<&str>,
    model: Option<&str>,
) -> Result<Value> {
    crate::proto::identifier(alias, "Agent name")?;
    master::refuse_reserved_alias(alias)?;
    let current = store.settings()?;
    let taken =
        current.doc.profiles.iter().any(|p| p.id == alias) || store.agent_opt(alias)?.is_some();
    if taken {
        return Err(Error::conflict_coded(
            "alias_taken",
            format!("Agent '{alias}' already exists - pick another alias"),
        ));
    }
    let model = validate_model_id(model.unwrap_or("inherit"))?;
    if model != "inherit" {
        let overlay = present_overlay(&current.doc.model_defaults, current.doc.pi.as_ref());
        if !overlay
            .models
            .iter()
            .any(|row| row["id"].as_str() == Some(model.as_str()))
        {
            return Err(Error::rejected(format!(
                "model '{model}' is not a registered model - pick one from Settings > Agents or leave it to inherit"
            )));
        }
    }
    let job = job
        .filter(|job| !job.trim().is_empty())
        .map_or_else(|| role.instructions(), str::to_string);
    check_markdown("profile job", &job, crate::master::AGENT_MAX_CHARS)?;
    if job.len() > crate::store::MAX_INSTRUCTIONS_BYTES {
        return Err(Error::rejected(format!(
            "the job must be at most {} UTF-8 bytes",
            crate::store::MAX_INSTRUCTIONS_BYTES
        )));
    }
    let mut profile = Profile {
        id: alias.to_string(),
        role: role.team_role.to_string(),
        model,
        job,
        text: String::new(),
        catalogue: Some(role.id.to_string()),
        look: Some(look.to_string()),
    };
    profile.text = render_agent(&profile);
    master::check_file("AGENT.md", &profile.text)?;
    let _ = crate::secret::guard("agent profile", &profile.text)?;
    let mut doc = current.doc.clone();
    doc.profiles.push(crate::store::ProfileBody {
        id: profile.id.clone(),
        text: profile.text.clone(),
    });
    store.save_settings(current.revision, doc, ACTOR)?;
    Ok(profile_json(&profile, &[], true))
}
