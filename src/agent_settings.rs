//! Operator agents settings. The SQLite settings row is the authority for
//! model defaults, Pi policy, and profile text. `.pi/agents` and
//! `.claude/agents` under the PM root are generated exports.

#![cfg_attr(not(test), forbid(unsafe_code))]
#![cfg_attr(not(test), deny(clippy::wildcard_imports, clippy::unwrap_used))]

use std::collections::BTreeMap;
use std::io::Read;
use std::os::fd::AsFd;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use serde_json::{json, Map, Value};
use sha2::{Digest, Sha256};

use crate::adapter::registry::{self, EndpointSpec};
use crate::error::{Error, Result};
use crate::fd_fs;
use crate::issue::Pm;
use crate::master;
use crate::model_defaults::validate_config;
use crate::pi_policy::{self, PiPolicy};
use crate::store::{Agent, Store};

mod export_fs;
mod overlay;
mod profiles;
mod snapshot_view;

pub use profiles::{
    create_catalogue_profile, launch_profile, profile_context, profile_exists, profile_list,
    refuse_profile_alias, LaunchProfile,
};
pub use snapshot_view::fleet_check;

use overlay::{
    check_references, parse_overlay, parse_profiles, present_overlay, profiles_from,
    project_defaults, project_pi, provider_kind,
};
#[cfg(test)]
use profiles::inherited_launch_model;
use profiles::{
    check_ident, check_markdown, check_short, normalize_pin, parse_pin_text, refuse_runtime_names,
};
use snapshot_view::{build_snapshot, retired_pi, with_retired};
#[cfg(test)]
use snapshot_view::{fleet_verdicts, FleetRow};

use export_fs::{
    export_sync_unknown, open_export_root, read_export, safe_export_id, walk_export_dir,
    write_export_at, ExportRead,
};

const PROFILE_MARKER: &str = "cadence_profile";
const GEN_MARKER: &str = "cadence-agent-profile";
const ACTOR: &str = "operator";

#[derive(Clone)]
pub(super) struct Profile {
    pub(super) id: String,
    pub(super) role: String,
    pub(super) model: String,
    pub(super) job: String,
    pub(super) text: String,
    /// CAD-1989: the catalogue role a hire copied this profile from, and the
    /// avatar look chosen for it. Both are optional front matter.
    pub(super) catalogue: Option<String>,
    pub(super) look: Option<String>,
}

pub(super) struct Overlay {
    pub(super) harnesses: Vec<Value>,
    pub(super) providers: Vec<Value>,
    pub(super) models: Vec<Value>,
    pub(super) scope: BTreeMap<String, String>,
    pub(super) role_defaults: BTreeMap<String, String>,
    pub(super) pins: Vec<Value>,
}

pub fn snapshot(pm_dir: &Path, store: &Store, agents: &[Agent]) -> Result<Value> {
    let current = store.settings()?;
    let profiles = profiles_from(&current.doc.profiles)?;
    let policy = current.doc.pi.clone();
    let overlay = present_overlay(&current.doc.model_defaults, policy.as_ref());
    let token = revision_token(
        current.revision,
        &current.doc.model_defaults.agent_settings,
        &profiles,
        policy.as_ref(),
    );
    Ok(with_retired(
        build_snapshot(
            token,
            &overlay,
            &profiles,
            policy.as_ref(),
            agents,
            pm_dir,
            &store.settings_history(8)?,
        ),
        retired_pi(pm_dir, current.legacy_imported, &policy),
    ))
}

pub fn save(
    pm: &Pm,
    state_dir: &Path,
    store: &Store,
    agents: &[Agent],
    expected: &str,
    config: &Value,
) -> Result<Value> {
    let _ = crate::secret::guard("agents settings", &config.to_string())?;
    store.import_legacy_settings(&pm.dir)?;
    let overlay = parse_overlay(config)?;
    let mut profiles = parse_profiles(config, &overlay)?;
    let current = store.settings()?;
    let previous = profiles_from(&current.doc.profiles)?;
    // The Settings form does not carry the catalogue id or look; an edit
    // must not drop what a hire recorded.
    for profile in &mut profiles {
        if let Some(prior) = previous.iter().find(|prev| prev.id == profile.id) {
            profile.catalogue = prior.catalogue.clone();
            profile.look = prior.look.clone();
        }
    }
    let policy = current.doc.pi.clone();
    let token = revision_token(
        current.revision,
        &current.doc.model_defaults.agent_settings,
        &previous,
        policy.as_ref(),
    );
    if token != expected {
        return Err(conflict(&token));
    }
    check_references(
        &present_overlay(&current.doc.model_defaults, policy.as_ref()),
        &overlay,
        &profiles,
        &previous,
        agents,
    )?;
    let mut next_defaults = project_defaults(&current.doc.model_defaults, &overlay)?;
    validate_config(&mut next_defaults)?;
    let _ = (pm, state_dir);
    let pi = project_pi(&policy, &overlay)?;
    let bodies = profiles
        .iter()
        .map(|profile| {
            let prior = previous.iter().find(|prev| prev.id == profile.id);
            if prior.is_none_or(|prev| prev.job != profile.job)
                && profile.job.len() > crate::store::MAX_INSTRUCTIONS_BYTES
            {
                return Err(Error::invalid(
                    "invalid_config",
                    format!(
                        "profile '{}' job must be at most {} UTF-8 bytes for launch",
                        profile.id,
                        crate::store::MAX_INSTRUCTIONS_BYTES,
                    ),
                ));
            }
            let text = prior
                .filter(|prev| {
                    prev.role == profile.role
                        && prev.model == profile.model
                        && prev.job == profile.job
                })
                .map(|prev| prev.text.clone())
                .unwrap_or_else(|| render_agent(profile));
            master::check_file("AGENT.md", &text)?;
            Ok(crate::store::ProfileBody {
                id: profile.id.clone(),
                text,
            })
        })
        .collect::<Result<Vec<_>>>()?;
    let saved = store.save_settings(
        current.revision,
        crate::store::SettingsDoc {
            model_defaults: next_defaults,
            pi,
            profiles: bodies,
        },
        ACTOR,
    )?;
    let profiles = profiles_from(&saved.doc.profiles)?;
    let token = revision_token(
        saved.revision,
        &saved.doc.model_defaults.agent_settings,
        &profiles,
        saved.doc.pi.as_ref(),
    );
    Ok(with_retired(
        build_snapshot(
            token,
            &present_overlay(&saved.doc.model_defaults, saved.doc.pi.as_ref()),
            &profiles,
            saved.doc.pi.as_ref(),
            agents,
            &pm.dir,
            &store.settings_history(8)?,
        ),
        retired_pi(&pm.dir, saved.legacy_imported, &saved.doc.pi),
    ))
}

/// `omp models <provider> --json --no-extensions`. The program and flags
/// are fixed. The provider id is one token, never a path or a flag, and
/// the child is not given an extension (`-e`) or a models.db refresh.
pub fn catalog(_pm_dir: &Path, provider: &str) -> Result<Value> {
    let source = format!("omp models {provider} --json --no-extensions");
    let fetched_at = iso_now();
    let err = |message: String| {
        json!({
            "source": source,
            "fetchedAt": fetched_at,
            "models": [],
            "error": message,
        })
    };
    if check_ident("provider", provider).is_err() || provider.starts_with('-') {
        return Ok(err(format!(
            "no supported native catalog for provider '{provider}'"
        )));
    }
    let program = match crate::adapter::pty::resolve_on_path("omp") {
        Ok(path) => path,
        Err(_) => {
            return Ok(err(
                "no supported native catalog: omp is not on PATH".to_string()
            ))
        }
    };
    let mut cmd = Command::new(program);
    cmd.args(["models", provider, "--json", "--no-extensions"])
        .env_clear()
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    for name in ["PATH", "HOME", "TMPDIR"] {
        if let Ok(value) = std::env::var(name) {
            cmd.env(name, value);
        }
    }
    let mut child = match crate::reaper::spawn(&mut cmd) {
        Ok(child) => child,
        Err(io) => return Ok(err(format!("omp models failed to start: {io}"))),
    };
    let fail = |child: &mut std::process::Child, message: &str| {
        let _ = child.kill();
        let _ = child.wait();
        Ok(err(message.to_string()))
    };
    let mut pipe = child.stdout.take().expect("catalog stdout was piped");
    if fd_fs::set_nonblocking(pipe.as_fd()).is_err() {
        return fail(&mut child, "catalog stdout could not be made nonblocking");
    }
    let deadline = Instant::now() + Duration::from_secs(8);
    let mut stdout = Vec::new();
    let mut chunk = [0; 16 * 1024];
    let status = loop {
        let exited = match child.try_wait() {
            Ok(exited) => exited,
            Err(_) => return fail(&mut child, "omp models status could not be read"),
        };
        loop {
            if Instant::now() >= deadline {
                return fail(&mut child, "omp models timed out");
            }
            match pipe.read(&mut chunk) {
                Ok(0) => break,
                Ok(len) => {
                    if stdout.len() + len > 16 * 1024 * 1024 {
                        return fail(&mut child, "omp models output exceeds 16 MiB");
                    }
                    stdout.extend_from_slice(&chunk[..len]);
                }
                Err(io) if io.kind() == std::io::ErrorKind::WouldBlock => break,
                Err(io) if io.kind() == std::io::ErrorKind::Interrupted => continue,
                Err(_) => return fail(&mut child, "omp models stdout could not be read"),
            }
        }
        if let Some(status) = exited {
            break status;
        }
        std::thread::sleep(Duration::from_millis(20));
    };
    if !status.success() {
        return Ok(err(format!("omp models exited {status}")));
    }
    let doc: Value = match serde_json::from_slice(&stdout) {
        Ok(doc) => doc,
        Err(parse) => return Ok(err(format!("omp models output is not JSON: {parse}"))),
    };
    let Some(rows) = doc.get("models").and_then(Value::as_array) else {
        return Ok(err("omp models output has no models array".to_string()));
    };
    let mut models = Vec::new();
    for row in rows {
        if row.get("kind").and_then(Value::as_str) != Some("chat")
            || row.get("provider").and_then(Value::as_str) != Some(provider)
        {
            continue;
        }
        let Some(id) = row.get("selector").and_then(Value::as_str) else {
            continue;
        };
        if id.is_empty() || id.chars().any(char::is_control) {
            continue;
        }
        models.push(json!({
            "id": id,
            "ctx": token_field(row, "contextWindow"),
            "out": token_field(row, "maxTokens"),
            "thinking": row.get("reasoning").and_then(Value::as_bool).map(|v| json!(v)).unwrap_or(Value::Null),
            "images": image_input(row),
        }));
    }
    if models.is_empty() {
        return Ok(err(format!(
            "omp models listed no chat selectors for provider '{provider}'"
        )));
    }
    Ok(json!({
        "source": source,
        "fetchedAt": fetched_at,
        "models": models,
    }))
}

pub fn sync(
    pm: &Pm,
    store: &Store,
    agents: &[Agent],
    expected: &str,
    profile: Option<&str>,
) -> Result<Value> {
    let current = store.settings()?;
    let profiles = profiles_from(&current.doc.profiles)?;
    let policy = current.doc.pi.clone();
    let token = revision_token(
        current.revision,
        &current.doc.model_defaults.agent_settings,
        &profiles,
        policy.as_ref(),
    );
    if token != expected {
        return Err(conflict(&token));
    }
    let selected: Vec<&Profile> = match profile {
        None => profiles.iter().collect(),
        Some(id) => {
            let found = profiles.iter().find(|p| p.id == id).ok_or_else(|| {
                Error::invalid("invalid_request", format!("unknown profile '{id}'"))
            })?;
            vec![found]
        }
    };
    if !selected.is_empty() {
        let root =
            open_export_root(&pm.dir)?.ok_or_else(|| Error::rejected("PM directory is missing"))?;
        for harness in ["pi", "claude"] {
            walk_export_dir(&root, harness, false)?;
        }
    }
    let mut files = Vec::new();
    let mut wrote_export = false;
    for profile in selected {
        for harness in ["pi", "claude"] {
            let path = export_path(&pm.dir, harness, &profile.id);
            let status = export_status(&pm.dir, harness, &profile.id, profile);
            if status == "unmanaged" || status == "in sync" {
                files.push(json!({
                    "profile": profile.id,
                    "harness": harness,
                    "path": path.display().to_string(),
                    "status": status,
                }));
                continue;
            }
            write_export(&pm.dir, harness, &profile.id, profile).map_err(|error| {
                if wrote_export {
                    export_sync_unknown(error)
                } else {
                    error
                }
            })?;
            wrote_export = true;
            files.push(json!({
                "profile": profile.id,
                "harness": harness,
                "path": path.display().to_string(),
                "status": "in sync",
            }));
        }
    }
    let token = revision_token(
        current.revision,
        &current.doc.model_defaults.agent_settings,
        &profiles,
        policy.as_ref(),
    );
    let history = store.settings_history(8).map_err(|error| {
        if wrote_export {
            export_sync_unknown(error)
        } else {
            error
        }
    })?;
    Ok(json!({
        "snapshot": build_snapshot(token, &present_overlay(&current.doc.model_defaults, policy.as_ref()), &profiles, policy.as_ref(), agents, &pm.dir, &history),
        "files": files,
    }))
}

pub fn preview(
    pm_dir: &Path,
    store: &Store,
    expected: &str,
    profile_id: &str,
    harness_id: &str,
) -> Result<Value> {
    let current = store.settings()?;
    let profiles = profiles_from(&current.doc.profiles)?;
    let policy = current.doc.pi.clone();
    let token = revision_token(
        current.revision,
        &current.doc.model_defaults.agent_settings,
        &profiles,
        policy.as_ref(),
    );
    if token != expected {
        return Err(conflict(&token));
    }
    let overlay = present_overlay(&current.doc.model_defaults, policy.as_ref());
    let profile = profiles
        .iter()
        .find(|p| p.id == profile_id)
        .ok_or_else(|| {
            Error::invalid("invalid_request", format!("unknown profile '{profile_id}'"))
        })?;
    let harness = overlay
        .harnesses
        .iter()
        .find(|h| h["id"].as_str() == Some(harness_id))
        .ok_or_else(|| {
            Error::invalid("invalid_request", format!("unknown harness '{harness_id}'"))
        })?;
    let cli = harness["cli"].as_str().unwrap_or("");
    let spec = registry_cli(harness_id, cli);
    let mut reasons = Vec::new();
    if profile.job.len() > crate::store::MAX_INSTRUCTIONS_BYTES {
        reasons.push(format!(
            "profile job exceeds the {} UTF-8 byte launch limit",
            crate::store::MAX_INSTRUCTIONS_BYTES,
        ));
    }
    let mut model = resolve_model(profile, &overlay);
    if model.is_none() {
        if let Some(spec) = spec {
            let endpoint = registry::default_kind(spec.provider)?;
            let resolved = crate::model_defaults::resolve(crate::model_defaults::ResolveRequest {
                provider: spec.provider,
                endpoint_kind: endpoint,
                runtime_role: "worker",
                team_role: Some(&profile.role),
                model_policy: None,
                params: None,
                config: &current.doc.model_defaults,
                revision: current.revision,
            })?;
            if let Some(params) = resolved.params {
                let params: Value = serde_json::from_str(&params)?;
                if let Some(id) = params.get("model").and_then(Value::as_str) {
                    let source = resolved
                        .model_selection
                        .as_ref()
                        .and_then(|selection| selection.get("source"))
                        .and_then(Value::as_str)
                        .unwrap_or("provider_default");
                    model = Some((id.to_string(), source.to_string()));
                }
            }
            if registry::pi_family_managed(spec.provider, spec.endpoint_kind) {
                match pi_policy::resolve_model_with_source(
                    policy.as_ref(),
                    "worker",
                    model.as_ref().map(|(id, _)| id.as_str()),
                ) {
                    Ok((id, platform)) if model.is_none() => {
                        model = Some((
                            id,
                            if platform {
                                "platform_default"
                            } else {
                                "pi_policy_default"
                            }
                            .to_string(),
                        ))
                    }
                    Ok(_) => {}
                    Err(err) => reasons.push(err.to_string()),
                }
            }
        }
    }
    let (model_id, source) = match model {
        Some((id, source)) => (Some(id), source),
        None => (None, "provider_default".to_string()),
    };
    if spec.is_none() {
        reasons.push(format!(
            "harness cli '{cli}' is not a registered adapter for '{harness_id}'"
        ));
    }
    if let Some(id) = &model_id {
        reasons.extend(permission_reasons(
            id,
            &overlay,
            spec,
            policy.as_ref(),
            &profile.role,
        ));
        if spec.is_some_and(|item| registry::pi_family_managed(item.provider, item.endpoint_kind)) {
            let confined = crate::doctor::host::read_host_overrides(pm_dir)
                .map_err(Error::rejected)?
                .and_then(|overrides| overrides.confine_pi_workers)
                == Some(true);
            if let Err(err) = crate::adapter::pi::refuse_confined_devin(profile_id, confined, id) {
                reasons.push(err.to_string());
            }
        }
    }
    if model_id.is_some()
        && spec.is_some_and(|item| {
            registry::default_kind(item.provider)
                .is_ok_and(|endpoint| !registry::supports_model(item.provider, endpoint))
        })
    {
        reasons.push("this harness does not accept a model".to_string());
    }
    if let Some(spec) = spec {
        let (installed, _) = probe_cli(spec, cli);
        if !installed {
            reasons.push(format!(
                "harness program '{}' is not installed",
                spec.probe_bins
                    .iter()
                    .find(|(p, _)| *p == cli)
                    .map(|(p, _)| *p)
                    .unwrap_or(cli)
            ));
        }
    }
    let command = if reasons.is_empty() {
        let provider = spec.map(|item| item.provider).unwrap_or(harness_id);
        let command = format!(
            "cadence join <pm> {} --profile {}",
            shell_quote(provider),
            shell_quote(profile_id),
        );
        Some(command)
    } else {
        None
    };
    Ok(json!({
        "command": command,
        "model": model_id,
        "source": source,
        "allowed": reasons.is_empty(),
        "reasons": reasons,
        "profile_revision": digest(&profile.text)[..12].to_string(),
    }))
}

fn conflict(token: &str) -> Error {
    Error::conflict(0, format!("settings revision is {token}"))
}

fn revision_token(
    revision: i64,
    overlay: &Value,
    profiles: &[Profile],
    policy: Option<&PiPolicy>,
) -> String {
    let mut hasher = Sha256::new();
    hasher.update(canonical(overlay).as_bytes());
    hasher.update(b"\n");
    for profile in profiles {
        hasher.update(profile.id.as_bytes());
        hasher.update(b"\0");
        hasher.update(profile.text.as_bytes());
        hasher.update(b"\n");
    }
    hasher.update(pi_canonical(policy).as_bytes());
    let hash = hasher.finalize();
    let hex: String = hash.iter().take(6).map(|b| format!("{b:02x}")).collect();
    format!("{revision}:{hex}")
}

fn pi_canonical(policy: Option<&PiPolicy>) -> String {
    let Some(policy) = policy else {
        return "none".to_string();
    };
    let mut providers = policy.providers.clone();
    providers.sort();
    let mut allow = policy.models.allow.clone();
    allow.sort();
    let master = policy.models.master_allow.clone().map(|mut v| {
        v.sort();
        v
    });
    let worker = policy.models.worker_allow.clone().map(|mut v| {
        v.sort();
        v
    });
    json!({
        "providers": providers,
        "allow": allow,
        "master_allow": master,
        "worker_allow": worker,
        "default_master": policy.models.default.master,
        "default_worker": policy.models.default.worker,
    })
    .to_string()
}

/// Deterministic JSON: sorted object keys, minimal separators, escapes
/// only `"` and `\`. Shared by the settings grant digest (CAD-1586) so
/// the CLI and daemon hash identical canonical bytes.
#[doc(hidden)]
pub fn canonical(value: &Value) -> String {
    fn write(out: &mut String, value: &Value) {
        match value {
            Value::Null => out.push_str("null"),
            Value::Bool(v) => out.push_str(if *v { "true" } else { "false" }),
            Value::Number(n) => out.push_str(&n.to_string()),
            Value::String(s) => {
                out.push('"');
                for ch in s.chars() {
                    match ch {
                        '"' => out.push_str("\\\""),
                        '\\' => out.push_str("\\\\"),
                        c => out.push(c),
                    }
                }
                out.push('"');
            }
            Value::Array(items) => {
                out.push('[');
                for (i, item) in items.iter().enumerate() {
                    if i > 0 {
                        out.push(',');
                    }
                    write(out, item);
                }
                out.push(']');
            }
            Value::Object(map) => {
                out.push('{');
                let mut keys: Vec<&String> = map.keys().collect();
                keys.sort();
                for (i, key) in keys.iter().enumerate() {
                    if i > 0 {
                        out.push(',');
                    }
                    write(out, &Value::String((*key).clone()));
                    out.push(':');
                    write(out, &map[*key]);
                }
                out.push('}');
            }
        }
    }
    let mut out = String::new();
    write(&mut out, value);
    out
}

fn parse_agent(slug: &str, text: &str) -> Result<Profile> {
    let Some(rest) = text.strip_prefix("---\n") else {
        return Ok(Profile {
            id: slug.to_string(),
            role: "worker".to_string(),
            model: "inherit".to_string(),
            job: text.trim().to_string(),
            text: text.to_string(),
            catalogue: None,
            look: None,
        });
    };
    let Some((front, body)) = rest.split_once("\n---\n") else {
        return Ok(Profile {
            id: slug.to_string(),
            role: "worker".to_string(),
            model: "inherit".to_string(),
            job: text.trim().to_string(),
            text: text.to_string(),
            catalogue: None,
            look: None,
        });
    };
    let mut role = None;
    let mut model = None;
    let mut catalogue = None;
    let mut look = None;
    for line in front.lines() {
        let Some((key, raw)) = line.split_once(':') else {
            continue;
        };
        if !matches!(key.trim(), "role" | "model" | "catalogue" | "look") {
            continue;
        }
        let raw = raw.trim();
        let value = if raw.starts_with('"') || raw.starts_with('\'') {
            serde_yaml::from_str::<String>(raw).map_err(|err| {
                Error::invalid(
                    "invalid_config",
                    format!("profile '{slug}' {}: {err}", key.trim()),
                )
            })?
        } else {
            raw.to_string()
        };
        match key.trim() {
            "role" => role = Some(value),
            "model" => model = Some(value),
            "catalogue" => catalogue = Some(value).filter(|v| !v.is_empty()),
            "look" => look = Some(value).filter(|v| !v.is_empty()),
            _ => unreachable!(),
        }
    }
    let role = role.unwrap_or_default();
    let role = if role.is_empty() {
        "worker".to_string()
    } else {
        role
    };
    let model = model.unwrap_or_else(|| "inherit".to_string());
    Ok(Profile {
        id: slug.to_string(),
        role,
        model,
        job: body.trim().to_string(),
        text: text.to_string(),
        catalogue,
        look,
    })
}

fn render_agent(profile: &Profile) -> String {
    let mut extra = String::new();
    for (key, value) in [("catalogue", &profile.catalogue), ("look", &profile.look)] {
        if let Some(value) = value {
            extra.push_str(&format!(
                "{key}: {}\n",
                serde_json::to_string(value).expect("profile field is a serializable string")
            ));
        }
    }
    format!(
        "---\n{PROFILE_MARKER}: \"1\"\nrole: {}\nmodel: {}\n{extra}---\n{}\n",
        serde_json::to_string(&profile.role).expect("profile role is a serializable string"),
        serde_json::to_string(&profile.model).expect("profile model is a serializable string"),
        profile.job.trim()
    )
}

fn render_export(profile: &Profile) -> String {
    let stamp = &digest(&profile.text)[..12];
    format!(
        "---\n# {GEN_MARKER} {stamp}\nname: {}\ndescription: {}\nmodel: {}\n---\n{}\n",
        serde_json::to_string(&profile.id).expect("profile id is a serializable string"),
        serde_json::to_string(profile.job.lines().next().unwrap_or_default().trim())
            .expect("profile description is a serializable string"),
        serde_json::to_string(&profile.model).expect("profile model is a serializable string"),
        profile.job.trim()
    )
}

fn export_path(pm_dir: &Path, harness: &str, id: &str) -> PathBuf {
    let dir = match harness {
        "claude" => ".claude/agents",
        _ => ".pi/agents",
    };
    pm_dir.join(dir).join(format!("{id}.md"))
}

fn export_status(pm_dir: &Path, harness: &str, id: &str, profile: &Profile) -> &'static str {
    match read_export(pm_dir, harness, id) {
        ExportRead::Missing => "not written",
        ExportRead::Keep => "unmanaged",
        ExportRead::Body(text) if text == render_export(profile) => "in sync",
        ExportRead::Body(_) => "needs sync",
    }
}

fn write_export(pm_dir: &Path, harness: &str, id: &str, profile: &Profile) -> Result<()> {
    if !safe_export_id(id) {
        return Err(Error::rejected(
            "profile id cannot be used as an export file name",
        ));
    }
    let Some(root) = open_export_root(pm_dir)? else {
        return Err(Error::rejected("PM directory is missing"));
    };
    let Some(dir) = walk_export_dir(&root, harness, true)? else {
        return Err(Error::rejected("export directory is missing"));
    };
    let name = format!("{id}.md");
    write_export_at(&dir, &name, &render_export(profile))
}

fn resolve_model(profile: &Profile, overlay: &Overlay) -> Option<(String, String)> {
    if profile.model != "inherit" {
        return Some((profile.model.clone(), "profile".to_string()));
    }
    let default = overlay.role_defaults.get(&profile.role)?;
    if default.is_empty() {
        return None;
    }
    Some((default.clone(), "role_default".to_string()))
}

pub(crate) fn validate_model_harness(
    model: &str,
    harness: &str,
    models: &[Value],
    providers: &[Value],
) -> Result<()> {
    let Some(record) = models
        .iter()
        .find(|record| record["id"].as_str() == Some(model))
    else {
        return Ok(());
    };
    let owner = record["provider"].as_str().unwrap_or("");
    let kind = providers
        .iter()
        .find(|provider| provider["id"].as_str() == Some(owner))
        .and_then(|provider| provider["kind"].as_str());
    // A Pi-extension model rides the Pi adapter, so any managed endpoint that
    // runs that adapter (pi, omp) owns it — the capability, not the name.
    if kind == Some("Pi extension") {
        if !registry::pi_family_managed(harness, "managed") {
            return Err(Error::rejected(format!(
                "model '{model}' belongs to the Pi adapter, not harness '{harness}'"
            )));
        }
        return Ok(());
    }
    let expected = match kind {
        Some("native CLI") => owner,
        _ => {
            return Err(Error::rejected(format!(
                "model '{model}' has no registered provider"
            )))
        }
    };
    if expected != harness {
        return Err(Error::rejected(format!(
            "model '{model}' belongs to harness '{expected}', not '{harness}'"
        )));
    }
    Ok(())
}

fn permission_reasons(
    model: &str,
    overlay: &Overlay,
    spec: Option<&EndpointSpec>,
    policy: Option<&PiPolicy>,
    role: &str,
) -> Vec<String> {
    let mut reasons = Vec::new();
    let record = overlay
        .models
        .iter()
        .find(|m| m["id"].as_str() == Some(model));
    let provider = record.and_then(|m| m["provider"].as_str()).unwrap_or("");
    let kind = provider_kind(overlay, provider);
    let scope = overlay.scope.get(model).map(String::as_str).unwrap_or("");
    let harness_provider = spec.map(|s| s.provider).unwrap_or("");
    if pi_family(kind, spec) {
        if scope == "off" || scope.is_empty() {
            reasons.push(format!("model '{model}' scope is off"));
        }
        if scope == "master" {
            reasons.push(format!(
                "model '{model}' is scoped to the master runtime; profile role '{role}' does not grant it"
            ));
        }
    }
    if let Err(err) =
        validate_model_harness(model, harness_provider, &overlay.models, &overlay.providers)
    {
        reasons.push(err.to_string());
    }
    if pi_family(kind, spec) {
        if let Err(err) = pi_policy::require_allowed(policy, "worker", model) {
            reasons.push(err.to_string());
        }
    }
    reasons
}

/// Does this harness consume the Settings Pi policy? A Pi-extension provider
/// always does, and so does any registered managed-rpc endpoint (pi, omp, and
/// whatever joins them) — the capability, never a provider name, so a new
/// pi-compatible runtime cannot arrive ungated (CAD-559, CAD-1624).
fn pi_family(kind: &str, spec: Option<&EndpointSpec>) -> bool {
    kind == "Pi extension" || spec.is_some_and(|spec| spec.capabilities.contains(&"managed_pi_rpc"))
}

fn registry_cli(harness: &str, cli: &str) -> Option<&'static EndpointSpec> {
    registry::SPECS.iter().find(|spec| {
        !spec.internal
            && spec.provider == harness
            && spec.probe_bins.iter().any(|(program, _)| *program == cli)
    })
}

fn probe_cli(spec: &EndpointSpec, cli: &str) -> (bool, Option<String>) {
    let Some((program, args)) = spec.probe_bins.iter().find(|(program, _)| *program == cli) else {
        return (false, None);
    };
    let mut cmd = Command::new(program);
    cmd.args(*args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    let mut child = match crate::reaper::spawn(&mut cmd) {
        Ok(child) => child,
        Err(_) => return (false, None),
    };
    let start = Instant::now();
    let status = loop {
        match child.try_wait() {
            Ok(Some(status)) => break Some(status),
            Ok(None) if start.elapsed() < Duration::from_secs(2) => {
                std::thread::sleep(Duration::from_millis(20));
            }
            _ => {
                let _ = child.kill();
                let _ = child.wait();
                return (true, None);
            }
        }
    };
    let mut out = String::new();
    if let Some(mut stdout) = child.stdout {
        let _ = stdout.read_to_string(&mut out);
    }
    let version = status
        .filter(|s| s.success())
        .and_then(|_| out.lines().next().map(str::trim))
        .filter(|line| !line.is_empty())
        .map(str::to_string);
    (true, version)
}

fn active(agent: &Agent) -> bool {
    !matches!(agent.state.as_str(), "stopped" | "offline")
}

fn agent_model(agent: &Agent) -> Option<&str> {
    agent
        .params
        .as_ref()
        .and_then(|p| p.get("model"))
        .and_then(Value::as_str)
        .or(agent.model.as_deref())
}

fn agent_profile(agent: &Agent) -> Option<&str> {
    agent
        .params
        .as_ref()
        .and_then(|p| p.get("profile"))
        .and_then(Value::as_str)
}

fn digest(text: &str) -> String {
    let hash = Sha256::digest(text.as_bytes());
    hash.iter().map(|b| format!("{b:02x}")).collect()
}

fn iso_now() -> String {
    let secs = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    chrono::DateTime::from_timestamp(secs as i64, 0)
        .map(|t| t.to_rfc3339_opts(chrono::SecondsFormat::Secs, true))
        .unwrap_or_else(|| "1970-01-01T00:00:00Z".to_string())
}

/// Format a token count the listing actually returned. Missing stays blank.
fn token_field(row: &Value, key: &str) -> String {
    let Some(n) = row.get(key).and_then(Value::as_u64) else {
        return String::new();
    };
    if n >= 1_000_000 {
        let whole = n / 1_000_000;
        let tenth = (n % 1_000_000) / 100_000;
        if tenth == 0 {
            format!("{whole}M")
        } else {
            format!("{whole}.{tenth}M")
        }
    } else if n >= 1_000 {
        let whole = n / 1_000;
        let tenth = (n % 1_000) / 100;
        if tenth == 0 {
            format!("{whole}K")
        } else {
            format!("{whole}.{tenth}K")
        }
    } else {
        n.to_string()
    }
}

/// `input` containing `image` is the observed image capability. A missing
/// `input` stays unknown; a present list without `image` is false.
fn image_input(row: &Value) -> Value {
    match row.get("input").and_then(Value::as_array) {
        None => Value::Null,
        Some(kinds) => json!(kinds.iter().any(|k| k.as_str() == Some("image"))),
    }
}

fn array_field<'a>(obj: &'a Map<String, Value>, key: &str) -> Result<&'a Vec<Value>> {
    obj.get(key)
        .and_then(Value::as_array)
        .ok_or_else(|| Error::invalid("invalid_config", format!("config.{key} must be an array")))
}

fn str_field(value: &Value, key: &str) -> Result<String> {
    value
        .get(key)
        .and_then(Value::as_str)
        .map(str::to_string)
        .ok_or_else(|| Error::invalid("invalid_config", format!("'{key}' must be a string")))
}

fn bool_req(value: &Value, key: &str) -> Result<bool> {
    value
        .get(key)
        .and_then(Value::as_bool)
        .ok_or_else(|| Error::invalid("invalid_config", format!("'{key}' must be a boolean")))
}

fn tri_bool(value: &Value, key: &str) -> Result<Value> {
    match value.get(key) {
        None | Some(Value::Null) => Ok(Value::Null),
        Some(Value::Bool(flag)) => Ok(json!(flag)),
        _ => Err(Error::invalid(
            "invalid_config",
            format!("'{key}' must be a boolean or null"),
        )),
    }
}

fn shell_quote(text: &str) -> String {
    format!("'{}'", text.replace('\'', "'\\''"))
}

#[cfg(test)]
mod fleet_check_tests {
    use super::*;
    use crate::pi_policy::{PiModels, PiPolicy};

    fn row<'a>(alias: &'a str, provider: &'a str, model: Option<&'a str>) -> FleetRow<'a> {
        FleetRow {
            alias,
            provider,
            model,
        }
    }

    fn policy() -> PiPolicy {
        PiPolicy {
            providers: vec!["pi-devin@0.2.1".to_string()],
            models: PiModels {
                allow: vec!["devin/swe-2-high".to_string()],
                master_allow: Some(vec!["openrouter/z-ai/glm-5.3-flash".to_string()]),
                worker_allow: Some(vec!["devin/swe-2-high".to_string()]),
                ..Default::default()
            },
            ..Default::default()
        }
    }

    /// CAD-1624: the check must name exactly the agents a launch would refuse,
    /// judging the role the launch uses (master vs worker) — not the
    /// registration label — and it must skip endpoints that do not consume
    /// the Pi policy.
    #[test]
    fn fleet_check_names_the_agents_the_policy_refuses() {
        let rows = vec![
            row("dev-a", "pi", Some("devin/swe-2-high")),
            row("dev-b", "pi", Some("openrouter/z-ai/glm-5.3-flash")),
            row("master", "pi", Some("openrouter/z-ai/glm-5.3-flash")),
            // PiAdapter::open refuses a row with no params.model — the report
            // must not invent a fallback that the launch never uses.
            row("dev-c", "pi", None),
            // A padded id is passed to the exact-membership allowlist check at
            // launch, so trimming it here would report a false launchable.
            row("dev-d", "pi", Some(" devin/swe-2-high ")),
            row("codex-a", "codex", Some("openai-codex/gpt-6.1-sol")),
        ];
        let report = fleet_verdicts(Some(&policy()), &rows);
        assert_eq!(report["checked"], 5);
        assert_eq!(report["not_gated"], 1);
        assert_eq!(report["launchable"], 2);
        let refused = report["refused"].as_array().expect("refused rows");
        assert_eq!(refused.len(), 3);
        assert_eq!(refused[0]["alias"], "dev-b");
        assert_eq!(refused[0]["role"], "worker");
        assert!(refused[0]["reason"]
            .as_str()
            .unwrap_or("")
            .contains("allowlist"));
        assert_eq!(refused[1]["alias"], "dev-c");
        assert!(refused[1]["reason"]
            .as_str()
            .unwrap_or("")
            .contains("no model configured"));
        assert_eq!(refused[2]["alias"], "dev-d");
        // The padded id is refused as an invalid model id before the
        // exact-membership allowlist is consulted; either refusal is
        // fail-closed, and this one is the earlier, stronger check.
        assert!(refused[2]["reason"]
            .as_str()
            .unwrap_or("")
            .contains("not a valid model id"));
    }

    /// An absent policy allows nothing; the check must report that instead of
    /// a healthy fleet.
    #[test]
    fn an_absent_policy_refuses_every_gated_agent() {
        let rows = vec![row("dev-a", "pi", Some("devin/swe-2-high"))];
        let report = fleet_verdicts(None, &rows);
        assert_eq!(report["launchable"], 0);
        assert_eq!(report["refused"].as_array().map(|rows| rows.len()), Some(1));
        assert_eq!(report["policy"], Value::Null);
    }
}

#[cfg(test)]
mod omp_harness_tests {
    use super::*;

    /// CAD-1624: omp is a registered managed-rpc harness, so a Settings
    /// harness row validates (`registry_cli`) and the policy gate covers it by
    /// capability rather than by a provider name — the generic seam.
    #[test]
    fn omp_is_a_registered_gated_harness() {
        assert!(
            registry_cli("omp", "omp").is_some(),
            "harness put omp --cli omp must validate"
        );
        let omp = registry::SPECS
            .iter()
            .find(|spec| spec.provider == "omp")
            .expect("omp endpoint spec");
        assert_eq!(omp.endpoint_kind, "managed");
        assert!(omp.capabilities.contains(&"managed_pi_rpc"));
        assert!(pi_family("", Some(omp)));
        assert!(pi_family("Pi extension", None));
        assert!(!pi_family("", None));
    }
}

#[cfg(test)]
mod profile_context_tests {
    use super::*;

    /// CAD-1989: the native context is the hosted `agent_profile_context`
    /// envelope, and a hire writes a profile but no agent row.
    #[test]
    fn native_context_matches_the_hosted_envelope() {
        let dir = tempfile::TempDir::new().unwrap();
        let store = Store::open(&dir.path().join("t.sqlite3")).unwrap();
        let role = crate::agent_roles::find("developer").unwrap();
        create_catalogue_profile(&store, "dev-1", role, role.look, None, None).unwrap();
        assert!(store.agents().unwrap().is_empty());

        let out = profile_context(&store, &[], "dev-1").unwrap();
        let context = &out["context"];
        assert_eq!(context["profile"]["id"], "dev-1");
        assert_eq!(context["profile"]["model"], "inherit");
        assert_eq!(context["profile"]["skills"], json!(role.skills));
        assert_eq!(context["profile"]["status"], "active");
        assert_eq!(context["identity"]["attribution"], "external");
        assert_eq!(context["identity"]["agent_authenticated"], false);
        assert_eq!(context["knowledge"]["memory"]["available"], false);
        assert_eq!(context["unavailable"].as_array().unwrap().len(), 3);
        assert!(profile_context(&store, &[], "nope").is_err());
    }
}

#[cfg(test)]
mod inherit_tests {
    use super::*;

    /// CAD-1989: a Pi role default is not a refusal for an `inherit` profile
    /// joined on another harness; it is simply not used there.
    #[test]
    fn inherit_with_a_pi_role_default_is_not_refused_on_claude_or_codex() {
        let models = [json!({"id": "pi/fast", "provider": "pi-ext"})];
        let providers = [json!({"id": "pi-ext", "kind": "Pi extension"})];
        let on = |provider: &str, endpoint: &str| {
            inherited_launch_model(Some("pi/fast"), provider, endpoint, &models, &providers)
        };
        assert_eq!(on("claude", "pty"), "inherit");
        assert_eq!(on("codex", "managed"), "inherit");
        assert_eq!(on("pi", "managed"), "pi/fast");
        assert_eq!(
            inherited_launch_model(None, "pi", "managed", &models, &providers),
            "inherit"
        );
    }

    #[test]
    fn a_profile_and_a_runtime_never_share_a_name() {
        let dir = tempfile::TempDir::new().unwrap();
        let store = Store::open(&dir.path().join("t.sqlite3")).unwrap();
        let role = crate::agent_roles::find("developer").unwrap();
        create_catalogue_profile(&store, "dev-1", role, role.look, None, None).unwrap();
        // A new runtime may not take the profile's name ...
        assert!(refuse_profile_alias(&store, "dev-1").is_err());
        assert!(refuse_profile_alias(&store, "free").is_ok());
        // ... but a runtime row that already holds it can still be reopened.
        let cwd = dir.path().to_string_lossy().to_string();
        store
            .register_agent(&crate::store::NewAgent {
                alias: "dev-1",
                provider: "fake",
                endpoint_kind: "fake",
                role: "worker",
                cwd: &cwd,
                sandbox: "read-only",
                instructions: None,
                params: None,
                team_role: None,
                model_policy: None,
            })
            .unwrap();
        assert!(refuse_profile_alias(&store, "dev-1").is_ok());
        // Settings save refuses a NEW profile id that a runtime holds.
        let p = |id: &str| Profile {
            id: id.to_string(),
            role: "worker".to_string(),
            model: "inherit".to_string(),
            job: "j".to_string(),
            text: String::new(),
            catalogue: None,
            look: None,
        };
        assert!(refuse_runtime_names(&[p("rt-9")], &[], &["rt-9"]).is_err());
        assert!(refuse_runtime_names(&[p("rt-9")], &[p("rt-9")], &["rt-9"]).is_ok());
        assert!(refuse_runtime_names(&[p("fresh")], &[], &["rt-9"]).is_ok());
    }

    #[test]
    fn one_unreadable_profile_does_not_fail_the_list() {
        let dir = tempfile::TempDir::new().unwrap();
        let store = Store::open(&dir.path().join("t.sqlite3")).unwrap();
        let role = crate::agent_roles::find("developer").unwrap();
        create_catalogue_profile(&store, "dev-1", role, role.look, None, None).unwrap();
        let current = store.settings().unwrap();
        let mut doc = current.doc.clone();
        doc.profiles.push(crate::store::ProfileBody {
            id: "broken".to_string(),
            text: "---\nrole: \"unterminated\n---\nbody\n".to_string(),
        });
        store.save_settings(current.revision, doc, ACTOR).unwrap();
        let listed = profile_list(&store, &[], false).unwrap();
        assert_eq!(listed.len(), 1);
        assert_eq!(listed[0]["id"], "dev-1");
        assert!(listed[0]["job"].is_null());
    }
}

#[cfg(test)]
#[path = "cad2009_profile_sync_acceptance.rs"]
mod cad2009_profile_sync_acceptance;
