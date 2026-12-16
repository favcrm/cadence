//! Private-app updater resolution, staged artifact validation, and download.

use super::super::reporting::MAX_PRIVATE_APP_ZIP_BYTES;
use super::super::Kickoff;
use super::{ArtifactCandidate, PrivateAppUpdateFrontmatter, StagedPrivateAppPackage};
use crate::error::{Error, Result};
use crate::private_app_update::{
    format_readiness_refusal, resolve_private_app_updater, valid_zip_file_name,
    PrivateAppAdapterKind, PrivateAppReadinessReason, PrivateAppUpdaterCandidate,
    PrivateAppUpdaterResolution, ResolvedPrivateAppUpdater,
};
use crate::remote_cli::{self, RemoteAnswer, RemoteTarget};
use base64::Engine as _;
use serde_json::{json, Map, Value};
use sha2::{Digest, Sha256};
use std::time::{Duration, Instant};

fn valid_artifact_ref(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= 64
        && value.starts_with("art-")
        && value
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
}

fn sanitize_zip_file_name(raw: Option<&str>, artifact_id: &str) -> String {
    if let Some(name) = raw {
        let trimmed = name.trim();
        if valid_zip_file_name(trimmed) {
            return trimmed.to_string();
        }
    }
    format!("{artifact_id}.zip")
}

/// Extract `(artifact_id, optional_version)` from a hosted linked artifact name
/// such as `hosted:My-App--art-0123456789abcdef-v1.zip` or `art-...zip`.
fn parse_linked_zip_artifact_name(name: &str) -> Option<(String, Option<u64>)> {
    if !name.ends_with(".zip") {
        return None;
    }
    let stem = name.strip_suffix(".zip")?;
    let art_part = if let Some((_, tail)) = stem.rsplit_once("--art-") {
        format!("art-{tail}")
    } else if stem.starts_with("art-") {
        stem.to_string()
    } else {
        return None;
    };
    if let Some((base, ver_str)) = art_part.rsplit_once("-v") {
        if let Ok(ver) = ver_str.parse::<u64>() {
            if valid_artifact_ref(base) && ver > 0 {
                return Some((base.to_string(), Some(ver)));
            }
        }
    }
    valid_artifact_ref(&art_part).then_some((art_part, None))
}

fn probe_private_app_artifact_kind(
    target: &RemoteTarget,
    artifact_id: &str,
    expected_version: Option<u64>,
    deadline: Instant,
    wake_timeout: u64,
) -> Result<Option<ArtifactCandidate>> {
    let mut args = Map::new();
    args.insert("id".into(), json!(artifact_id));
    let answer = remote_cli::call_verb(
        target,
        "artifact_show",
        args,
        deadline,
        wake_timeout,
        |_| {},
    )?;
    let RemoteAnswer::Ok(body) = answer else {
        return Err(Error::rejected(
            "artifact metadata lookup answered a conflict",
        ));
    };
    let Some(versions) = body.get("versions").and_then(Value::as_array) else {
        return Ok(None);
    };
    let matched = versions.iter().find(|row| {
        row.get("id").and_then(Value::as_str) == Some(artifact_id)
            && expected_version
                .is_none_or(|ver| row.get("version").and_then(Value::as_u64) == Some(ver))
    });
    let Some(entry) = matched else {
        return Ok(None);
    };
    if entry.get("kind").and_then(Value::as_str) != Some("private-app-zip") {
        return Ok(None);
    }
    let version = entry
        .get("version")
        .and_then(Value::as_u64)
        .or(expected_version);
    let name = entry
        .get("name")
        .or_else(|| entry.get("title"))
        .and_then(Value::as_str)
        .map(str::to_string);
    Ok(Some(ArtifactCandidate {
        id: artifact_id.to_string(),
        version,
        name,
    }))
}

fn collect_private_app_artifacts(
    context: &Value,
    target: &RemoteTarget,
    deadline: Instant,
    wake_timeout: u64,
) -> Result<Vec<ArtifactCandidate>> {
    let issue_envelope = &context["issue"];
    let issue_obj = issue_envelope
        .get("issue")
        .filter(|v| v.is_object())
        .unwrap_or(issue_envelope);
    let items = issue_envelope
        .get("artifacts")
        .and_then(Value::as_array)
        .or_else(|| issue_obj.get("artifacts").and_then(Value::as_array));
    let Some(items) = items else {
        return Ok(Vec::new());
    };
    let mut out = Vec::new();
    for item in items {
        let Some(obj) = item.as_object() else {
            continue;
        };
        if let Some(id) = obj
            .get("id")
            .or_else(|| obj.get("artifact_id"))
            .and_then(Value::as_str)
            .filter(|id| valid_artifact_ref(id))
        {
            match obj.get("kind").and_then(Value::as_str) {
                Some("private-app-zip") => {
                    out.push(ArtifactCandidate {
                        id: id.to_string(),
                        version: obj.get("version").and_then(Value::as_u64),
                        name: obj.get("name").and_then(Value::as_str).map(str::to_string),
                    });
                }
                None => {
                    if let Some(found) = probe_private_app_artifact_kind(
                        target,
                        id,
                        obj.get("version").and_then(Value::as_u64),
                        deadline,
                        wake_timeout,
                    )? {
                        out.push(found);
                    }
                }
                Some(_) => {}
            }
            continue;
        }
        if let Some(name) = obj.get("name").and_then(Value::as_str) {
            if let Some((id, ver)) = parse_linked_zip_artifact_name(name) {
                if let Some(mut found) =
                    probe_private_app_artifact_kind(target, &id, ver, deadline, wake_timeout)?
                {
                    if found.name.is_none() {
                        found.name = Some(name.to_string());
                    }
                    if !out.iter().any(|existing| existing.id == found.id) {
                        out.push(found);
                    }
                }
            }
        }
    }
    Ok(out)
}

fn fetch_profile_enabled_tools(
    target: &RemoteTarget,
    actor: &str,
    deadline: Instant,
    wake_timeout: u64,
) -> Option<Vec<String>> {
    let profile_id = actor.strip_prefix("agents/")?;
    if !profile_id.starts_with("ap_") {
        return None;
    }
    let mut args = Map::new();
    args.insert("id".into(), json!(profile_id));
    let Ok(RemoteAnswer::Ok(body)) = remote_cli::call_verb(
        target,
        "agent_profile_show",
        args,
        deadline,
        wake_timeout,
        |_| {},
    ) else {
        return None;
    };
    let tools = body
        .pointer("/profile/enabled_tools")
        .or_else(|| body.get("enabled_tools"))
        .and_then(Value::as_array)?;
    Some(
        tools
            .iter()
            .filter_map(Value::as_str)
            .map(str::to_string)
            .collect(),
    )
}

fn non_empty_trimmed(opt: Option<&str>) -> Option<&str> {
    opt.map(str::trim).filter(|s| !s.is_empty())
}

fn canonical_agent_actor(raw: &str) -> String {
    if raw.starts_with("agents/") || raw.starts_with("service/") {
        raw.to_string()
    } else if raw.starts_with("ap_") {
        format!("agents/{raw}")
    } else {
        raw.to_string()
    }
}

fn make_updater_candidate<'a>(
    actor_opt: Option<&'a str>,
    fm_is_chat_default_only: bool,
    chat_default_actor: Option<&str>,
    selected_actor_for_tools: Option<&str>,
    enabled_tools: Option<&'a [String]>,
    adapter: PrivateAppAdapterKind,
    fm: &'a PrivateAppUpdateFrontmatter,
) -> Option<PrivateAppUpdaterCandidate<'a>> {
    actor_opt.map(|actor| PrivateAppUpdaterCandidate {
        actor: Some(actor),
        is_chat_default_only: fm_is_chat_default_only || chat_default_actor == Some(actor),
        capabilities: None,
        enabled_tools: if selected_actor_for_tools == Some(actor) {
            enabled_tools
        } else {
            None
        },
        adapter,
        workspace_mcp_paired: fm.workspace_mcp_paired,
        board_active: fm.board_active,
        server_readiness: fm.server_readiness.as_ref(),
    })
}

fn resolve_updater_before_download(
    target: &RemoteTarget,
    kickoff: &Kickoff,
    fm: &PrivateAppUpdateFrontmatter,
    adapter: &dyn Fn() -> Option<String>,
    deadline: Instant,
    wake_timeout: u64,
) -> Result<ResolvedPrivateAppUpdater> {
    let adapter_str = adapter();
    let adapter_kind = PrivateAppAdapterKind::from_endpoint_adapter(adapter_str.as_deref());

    // Never promote a claimed profile or CAD-2434 chat-only default into an updater.
    let explicit_actor = if let Some(agent) = non_empty_trimmed(fm.updater_agent.as_deref()) {
        Some(canonical_agent_actor(agent))
    } else if fm.personal_assistant_requested == Some(true) {
        Some("service/personal_assistant".to_string())
    } else {
        None
    };
    let dedicated_actor =
        non_empty_trimmed(fm.dedicated_updater.as_deref()).map(canonical_agent_actor);
    let workspace_default_actor =
        non_empty_trimmed(fm.workspace_default_updater.as_deref()).map(canonical_agent_actor);
    let chat_default_actor =
        non_empty_trimmed(fm.default_app_agent.as_deref()).map(canonical_agent_actor);

    // Fetch only the selected updater profile's own opt-in scopes, never the dispatcher login's.
    let selected_actor_for_tools = explicit_actor
        .as_deref()
        .or(dedicated_actor.as_deref())
        .or(workspace_default_actor.as_deref());
    let profile_enabled_tools = selected_actor_for_tools
        .and_then(|actor| fetch_profile_enabled_tools(target, actor, deadline, wake_timeout));
    let enabled_tools_slice = profile_enabled_tools.as_deref();
    let fm_chat_default = fm.is_chat_default_only == Some(true);

    let resolution = PrivateAppUpdaterResolution {
        explicit_agent: make_updater_candidate(
            explicit_actor.as_deref(),
            fm_chat_default,
            chat_default_actor.as_deref(),
            selected_actor_for_tools,
            enabled_tools_slice,
            adapter_kind,
            fm,
        ),
        dedicated_app_updater: make_updater_candidate(
            dedicated_actor.as_deref(),
            fm_chat_default,
            chat_default_actor.as_deref(),
            selected_actor_for_tools,
            enabled_tools_slice,
            adapter_kind,
            fm,
        ),
        workspace_default_updater: make_updater_candidate(
            workspace_default_actor.as_deref(),
            fm_chat_default,
            chat_default_actor.as_deref(),
            selected_actor_for_tools,
            enabled_tools_slice,
            adapter_kind,
            fm,
        ),
        has_chat_default_app_agent: chat_default_actor.is_some(),
        chat_default_actor: chat_default_actor.as_deref(),
        personal_assistant_requested: fm.personal_assistant_requested == Some(true),
    };

    let resolved = resolve_private_app_updater(&resolution).map_err(|reasons| {
        Error::invalid(
            "private_app_readiness_refused",
            format_readiness_refusal(&reasons),
        )
    })?;
    let Some(claimed_profile) = non_empty_trimmed(kickoff.profile_id) else {
        return Err(Error::invalid(
            "private_app_readiness_refused",
            format_readiness_refusal(&[PrivateAppReadinessReason::ActorMismatch]),
        ));
    };
    if resolved.actor != canonical_agent_actor(claimed_profile) {
        return Err(Error::invalid(
            "private_app_readiness_refused",
            format_readiness_refusal(&[PrivateAppReadinessReason::ActorMismatch]),
        ));
    }
    Ok(resolved)
}

fn download_private_app_zip(
    target: &RemoteTarget,
    artifact_id: &str,
    requested_version: Option<u64>,
    fallback_name: Option<&str>,
    deadline: Instant,
    wake_timeout: u64,
) -> Result<(Vec<u8>, String, String)> {
    fn malformed() -> Error {
        Error::rejected(
            "private app artifact download returned malformed or inconsistent data; local agent was not messaged",
        )
    }

    let mut bytes = Vec::new();
    let mut pinned_version = requested_version;
    let mut pinned_total: Option<usize> = None;
    let mut pinned_digest: Option<String> = None;

    let file_meta = loop {
        let mut args = Map::new();
        args.insert("id".into(), json!(artifact_id));
        args.insert("offset".into(), json!(bytes.len()));
        if let Some(ver) = pinned_version {
            args.insert("version".into(), json!(ver));
        }
        let RemoteAnswer::Ok(mut body) = remote_cli::call_verb(
            target,
            "artifact_read",
            args,
            deadline,
            wake_timeout,
            |_| {},
        )?
        else {
            return Err(Error::rejected(
                "private app artifact read answered a conflict",
            ));
        };
        let metadata = body
            .get("file")
            .and_then(Value::as_object)
            .ok_or_else(malformed)?;
        if metadata.get("id").and_then(Value::as_str) != Some(artifact_id) {
            return Err(malformed());
        }
        if metadata.get("kind").and_then(Value::as_str) != Some("private-app-zip") {
            return Err(Error::rejected(
                "assigned artifact is not a private-app-zip package; local agent was not messaged",
            ));
        }
        let page_version = metadata
            .get("version")
            .and_then(Value::as_u64)
            .filter(|v| *v > 0 && *v <= 9_007_199_254_740_991)
            .ok_or_else(malformed)?;
        if pinned_version.is_some_and(|v| v != page_version) {
            return Err(malformed());
        }
        pinned_version = Some(page_version);
        let total = body
            .get("total")
            .and_then(Value::as_u64)
            .filter(|t| *t > 0 && *t <= MAX_PRIVATE_APP_ZIP_BYTES as u64)
            .and_then(|t| usize::try_from(t).ok())
            .ok_or_else(malformed)?;
        if pinned_total.is_some_and(|expected| expected != total)
            || body.get("offset").and_then(Value::as_u64) != Some(bytes.len() as u64)
            || metadata
                .get("bytes")
                .is_some_and(|size| size.as_u64() != Some(total as u64))
        {
            return Err(malformed());
        }
        pinned_total = Some(total);
        let digest = metadata
            .get("digest")
            .and_then(Value::as_str)
            .filter(|d| {
                d.len() == 64
                    && d.bytes()
                        .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
            })
            .ok_or_else(malformed)?;
        if let Some(expected) = &pinned_digest {
            if expected != digest {
                return Err(malformed());
            }
        } else {
            pinned_digest = Some(digest.to_string());
        }
        let encoded = body
            .get("content_base64")
            .and_then(Value::as_str)
            .ok_or_else(malformed)?;
        let remaining = total.checked_sub(bytes.len()).ok_or_else(malformed)?;
        if encoded.len() > remaining.div_ceil(3) * 4 {
            return Err(malformed());
        }
        let prev_len = bytes.len();
        base64::engine::general_purpose::STANDARD
            .decode_vec(encoded, &mut bytes)
            .map_err(|_| malformed())?;
        if bytes.len() > total || (bytes.len() == prev_len && bytes.len() < total) {
            return Err(malformed());
        }
        if bytes.len() == total {
            break body["file"].take();
        }
    };

    if !(bytes.starts_with(b"PK\x03\x04") || bytes.starts_with(b"PK\x05\x06")) {
        return Err(Error::rejected(
            "downloaded private app package is not a valid ZIP archive; local agent was not messaged",
        ));
    }

    let expected_hex = pinned_digest.ok_or_else(malformed)?;
    let actual_hex = {
        use std::fmt::Write as _;
        let mut s = String::with_capacity(64);
        for b in Sha256::digest(&bytes) {
            let _ = write!(&mut s, "{b:02x}");
        }
        s
    };
    if actual_hex != expected_hex {
        return Err(Error::rejected(
            "downloaded private app artifact bytes do not match digest; local agent was not messaged",
        ));
    }

    let raw_name = file_meta
        .get("name")
        .or_else(|| file_meta.get("title"))
        .and_then(Value::as_str)
        .or(fallback_name);
    let file_name = sanitize_zip_file_name(raw_name, artifact_id);
    Ok((bytes, format!("sha256:{actual_hex}"), file_name))
}

pub(super) fn prepare_private_app_kickoff(
    target: &RemoteTarget,
    kickoff: &Kickoff,
    wake_timeout: u64,
    adapter: &dyn Fn() -> Option<String>,
    context: &mut Value,
) -> Result<Option<StagedPrivateAppPackage>> {
    let issue_envelope = &context["issue"];
    let issue_obj = issue_envelope
        .get("issue")
        .filter(|v| v.is_object())
        .unwrap_or(issue_envelope);
    let fm_value = issue_obj
        .pointer("/frontmatter/private_app_update")
        .or_else(|| issue_envelope.pointer("/frontmatter/private_app_update"));
    let has_frontmatter = fm_value.is_some_and(|v| !v.is_null());

    let fm = match fm_value {
        None | Some(Value::Null) => PrivateAppUpdateFrontmatter::default(),
        Some(v) if v.is_object() => {
            serde_json::from_value::<PrivateAppUpdateFrontmatter>(v.clone())
                .map_err(|_| Error::rejected("invalid private_app_update frontmatter on issue"))?
        }
        Some(_) => {
            return Err(Error::rejected(
                "private_app_update frontmatter must be an object",
            ))
        }
    };

    let Some(deadline) = Instant::now().checked_add(Duration::from_secs(wake_timeout)) else {
        return Err(Error::rejected(
            "invalid wake timeout; local agent was not messaged",
        ));
    };

    let candidates = collect_private_app_artifacts(context, target, deadline, wake_timeout)?;
    if !has_frontmatter && candidates.is_empty() {
        return Ok(None);
    }

    let selected: Option<ArtifactCandidate> = if let Some(explicit_art) = fm.artifact_id.as_deref()
    {
        if !valid_artifact_ref(explicit_art) {
            return Err(Error::rejected(
                "private_app_update.artifact_id is invalid; local agent was not messaged",
            ));
        }
        Some(
            candidates
                .into_iter()
                .find(|c| c.id == explicit_art)
                .unwrap_or(ArtifactCandidate {
                    id: explicit_art.to_string(),
                    version: fm.version,
                    name: None,
                }),
        )
    } else if candidates.len() == 1 {
        candidates.into_iter().next()
    } else if candidates.len() > 1 {
        return Err(Error::rejected(
            "multiple private-app-zip artifacts are attached; specify private_app_update.artifact_id",
        ));
    } else {
        None
    };

    let updater =
        resolve_updater_before_download(target, kickoff, &fm, adapter, deadline, wake_timeout)?;

    let Some(art) = selected else {
        return Ok(None);
    };

    let version = fm.version.or(art.version);
    let (bytes, zip_sha256, file_name) = download_private_app_zip(
        target,
        &art.id,
        version,
        art.name.as_deref(),
        deadline,
        wake_timeout,
    )?;

    let mut pkg_note = json!({
        "package_ref": art.id,
        "zip_sha256": zip_sha256,
        "file_name": file_name,
        "updater_actor": updater.actor,
        "updater_source": updater.source,
    });
    if let Some(install_id) = fm.install_id.as_deref() {
        pkg_note["install_id"] = json!(install_id);
    }
    if let Some(expected_digest) = fm.expected_digest.as_deref() {
        pkg_note["expected_digest"] = json!(expected_digest);
    }
    if let Some(expected_generation) = fm.expected_generation.as_deref() {
        pkg_note["expected_generation"] = json!(expected_generation);
    }
    context["private_app_package"] = pkg_note;

    Ok(Some(StagedPrivateAppPackage {
        artifact_id: art.id,
        file_name,
        zip_sha256,
        bytes,
        meta: fm,
        updater,
    }))
}
