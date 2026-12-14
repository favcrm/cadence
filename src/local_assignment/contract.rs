//! Hosted local-assignment contract validators, constants, error builders, and parser.

#![forbid(unsafe_code)]
#![cfg_attr(not(test), deny(clippy::wildcard_imports, clippy::unwrap_used))]

use std::fmt::Write as _;

use serde_json::{json, Value};
use uuid::Uuid;

use super::{Assignment, VERSION};
use crate::error::{Error, Result};

pub(super) fn hosted_id(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= 200
        && value
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || byte == b'_' || byte == b'-')
}

pub(super) fn prefixed_id(value: &str, prefix: &str) -> bool {
    value.starts_with(prefix) && hosted_id(value) && value.len() > prefix.len()
}

pub(super) fn head_sha(value: &str) -> bool {
    (value.len() == 40 || value.len() == 64)
        && value
            .bytes()
            .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
}

pub(super) fn operation_id() -> String {
    format!("op_{}", Uuid::new_v4().simple())
}

pub(super) fn message_id() -> String {
    Uuid::new_v4().simple().to_string()
}

/// The client id a profile-scoped session claims under (CAD-1964). Derived
/// from the profile rather than random, so retrying the same start replays
/// the same claim instead of opening a second one.
pub(super) fn session_client_agent_id(profile: &str) -> String {
    format!("session-{profile}")
}

pub(super) fn valid_hct(token: &str) -> bool {
    let Some(rest) = token.strip_prefix("hct_") else {
        return false;
    };
    rest.len() == 43
        && rest
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || byte == b'_' || byte == b'-')
}

pub(super) fn safe_code(body: &Value) -> String {
    match body.get("code").and_then(Value::as_str) {
        Some(code)
            if code.len() <= 64
                && code
                    .bytes()
                    .all(|byte| byte.is_ascii_alphanumeric() || byte == b'_') =>
        {
            code.to_string()
        }
        _ => "unavailable".to_string(),
    }
}

pub(crate) const VALID_SPAWN_HARNESSES: &[&str] =
    &["agy", "omp", "pi", "claude", "codex", "cursor", "devin"];
pub(crate) const VALID_EFFORTS: &[&str] = &["low", "medium", "high", "xhigh", "max"];

pub(crate) fn logical_repo_name(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= 160
        && !value.contains('\0')
        && !value.contains("..")
        && !value.starts_with('/')
        && !value.starts_with('~')
        && !value.starts_with('\\')
        && !value.contains('\\')
        && !value.bytes().any(|byte| byte.is_ascii_control())
}

fn is_forbidden_custody_key(key: &str) -> bool {
    matches!(
        key,
        "path"
            | "repo"
            | "cwd"
            | "worktree"
            | "filesystem"
            | "bundle"
            | "result_custody"
            | "presence"
            | "attempt"
            | "target_user_id"
    )
}

fn forbidden_path_key(value: &Value) -> bool {
    match value {
        Value::Object(object) => object
            .iter()
            .any(|(key, child)| is_forbidden_custody_key(key) || forbidden_path_key(child)),
        Value::Array(items) => items.iter().any(forbidden_path_key),
        _ => false,
    }
}

fn forbidden_assignment_key(object: &serde_json::Map<String, Value>) -> bool {
    object.iter().any(|(key, child)| {
        if key == "spawn" || key == "resume" || key == "task_bundle" {
            // `spawn`, `resume`, and `task_bundle` are validated separately with exact allowlists;
            // every other key stays subject to recursive path/custody denial.
            return false;
        }
        is_forbidden_custody_key(key) || forbidden_path_key(child)
    })
}

const MAX_TASK_BUNDLE_BYTES: usize = 256 * 1024;
const TASK_BUNDLE_SCHEMA_VERSION: &str = "cadence-task-bundle.v1";

fn valid_relative_bundle_path(raw: &str, required_prefix: Option<&str>) -> bool {
    if raw.is_empty()
        || raw.len() > 512
        || raw.starts_with('/')
        || raw.starts_with('\\')
        || raw.contains('\\')
        || raw.contains("..")
        || raw.contains('\0')
        || raw.bytes().any(|b| b.is_ascii_control())
    {
        return false;
    }
    required_prefix.is_none_or(|prefix| raw.starts_with(prefix))
}

fn forbidden_task_bundle_key(
    value: &Value,
    allow_memory_page_path: bool,
    allow_skill_ref_path: bool,
) -> bool {
    match value {
        Value::Object(object) => object.iter().any(|(key, child)| {
            if key == "path" {
                let allowed = if allow_memory_page_path {
                    child
                        .as_str()
                        .is_some_and(|s| valid_relative_bundle_path(s, None))
                } else if allow_skill_ref_path {
                    child
                        .as_str()
                        .is_some_and(|s| valid_relative_bundle_path(s, Some("references/")))
                } else {
                    false
                };
                return !allowed;
            }
            is_forbidden_custody_key(key) || forbidden_task_bundle_key(child, false, false)
        }),
        Value::Array(items) => items.iter().any(|item| {
            forbidden_task_bundle_key(item, allow_memory_page_path, allow_skill_ref_path)
        }),
        _ => false,
    }
}

fn validate_memory_area(area: &Value) -> Result<()> {
    let obj = area
        .as_object()
        .ok_or_else(|| Error::rejected("task_bundle memory area must be an object"))?;
    let available = obj
        .get("available")
        .and_then(Value::as_bool)
        .ok_or_else(|| Error::rejected("task_bundle memory area missing available flag"))?;
    for (k, v) in obj {
        if available && k == "pages" {
            continue;
        }
        if is_forbidden_custody_key(k) || forbidden_task_bundle_key(v, false, false) {
            return Err(Error::rejected(
                "task_bundle memory area contains disallowed custody key",
            ));
        }
    }
    if available {
        let pages = obj
            .get("pages")
            .and_then(Value::as_array)
            .ok_or_else(|| Error::rejected("task_bundle memory area missing pages array"))?;
        for page in pages {
            let page_obj = page
                .as_object()
                .ok_or_else(|| Error::rejected("task_bundle memory page must be an object"))?;
            let path = page_obj
                .get("path")
                .and_then(Value::as_str)
                .ok_or_else(|| Error::rejected("task_bundle memory page missing path"))?;
            if !valid_relative_bundle_path(path, None) {
                return Err(Error::rejected("task_bundle memory page path is invalid"));
            }
            if !page_obj.get("rev").is_some_and(Value::is_string)
                || !page_obj.get("text").is_some_and(Value::is_string)
            {
                return Err(Error::rejected(
                    "task_bundle memory page missing rev or text",
                ));
            }
            if forbidden_task_bundle_key(page, true, false) {
                return Err(Error::rejected(
                    "task_bundle memory page contains disallowed custody key",
                ));
            }
        }
    } else if !obj.get("reason").is_some_and(Value::is_string) {
        return Err(Error::rejected(
            "task_bundle unavailable memory area missing reason",
        ));
    }
    Ok(())
}

fn parse_task_bundle(value: Option<&Value>) -> Result<Option<Value>> {
    let Some(raw) = value else {
        return Ok(None);
    };
    if raw.is_null() {
        return Ok(None);
    }
    let obj = raw
        .as_object()
        .ok_or_else(|| Error::rejected("assignment task_bundle must be an object"))?;
    let serialized = serde_json::to_vec(raw)
        .map_err(|_| Error::rejected("assignment task_bundle could not be serialized"))?;
    if serialized.len() > MAX_TASK_BUNDLE_BYTES {
        return Err(Error::rejected(
            "assignment task_bundle exceeds 256 KiB limit",
        ));
    }
    if obj.get("schema_version").and_then(Value::as_str) != Some(TASK_BUNDLE_SCHEMA_VERSION) {
        return Err(Error::rejected(
            "assignment task_bundle schema_version is invalid",
        ));
    }
    if !matches!(
        obj.get("assignment_kind").and_then(Value::as_str),
        Some("worker" | "reviewer")
    ) {
        return Err(Error::rejected(
            "assignment task_bundle assignment_kind is invalid",
        ));
    }
    if !obj
        .get("assignment_id")
        .and_then(Value::as_str)
        .is_some_and(|id| !id.is_empty() && id.len() <= 128)
        || !obj
            .get("organization_id")
            .and_then(Value::as_str)
            .is_some_and(hosted_id)
        || !obj
            .get("project")
            .and_then(Value::as_str)
            .is_some_and(|p| !p.is_empty() && p.len() <= 128)
        || !obj
            .get("issue_id")
            .and_then(Value::as_str)
            .is_some_and(hosted_id)
    {
        return Err(Error::rejected(
            "assignment task_bundle identity fields are invalid",
        ));
    }
    let skills = obj
        .get("skills")
        .and_then(Value::as_object)
        .ok_or_else(|| Error::rejected("assignment task_bundle skills must be an object"))?;
    if skills.get("untrusted").and_then(Value::as_bool) != Some(true)
        || !skills.get("skills").is_some_and(Value::is_array)
        || !skills.get("truncated").is_some_and(Value::is_boolean)
    {
        return Err(Error::rejected(
            "assignment task_bundle skills envelope is invalid",
        ));
    }
    for (k, v) in skills {
        if k == "skills" {
            continue;
        }
        if is_forbidden_custody_key(k) || forbidden_task_bundle_key(v, false, false) {
            return Err(Error::rejected(
                "assignment task_bundle skills contains disallowed custody key",
            ));
        }
    }
    if let Some(skill_items) = skills.get("skills").and_then(Value::as_array) {
        for item in skill_items {
            if let Some(item_obj) = item.as_object() {
                for (k, v) in item_obj {
                    if k == "references" {
                        if v.is_null() {
                            continue;
                        }
                        let refs = v.as_array().ok_or_else(|| {
                            Error::rejected(
                                "assignment task_bundle skill references must be an array",
                            )
                        })?;
                        for r in refs {
                            if forbidden_task_bundle_key(r, false, true) {
                                return Err(Error::rejected(
                                    "assignment task_bundle skill reference contains disallowed key or path",
                                ));
                            }
                        }
                        continue;
                    }
                    if is_forbidden_custody_key(k) || forbidden_task_bundle_key(v, false, false) {
                        return Err(Error::rejected(
                            "assignment task_bundle skill contains disallowed custody key",
                        ));
                    }
                }
            } else if forbidden_task_bundle_key(item, false, false) {
                return Err(Error::rejected(
                    "assignment task_bundle skill contains disallowed custody key",
                ));
            }
        }
    }
    let memory = obj
        .get("memory")
        .and_then(Value::as_object)
        .ok_or_else(|| Error::rejected("assignment task_bundle memory must be an object"))?;
    if memory.get("untrusted").and_then(Value::as_bool) != Some(true) {
        return Err(Error::rejected(
            "assignment task_bundle memory must be marked untrusted",
        ));
    }
    for (k, v) in memory {
        if matches!(k.as_str(), "profile" | "project") {
            continue;
        }
        if is_forbidden_custody_key(k) || forbidden_task_bundle_key(v, false, false) {
            return Err(Error::rejected(
                "assignment task_bundle memory contains disallowed custody key",
            ));
        }
    }
    let mem_profile = memory
        .get("profile")
        .ok_or_else(|| Error::rejected("assignment task_bundle memory.profile is missing"))?;
    let mem_project = memory
        .get("project")
        .ok_or_else(|| Error::rejected("assignment task_bundle memory.project is missing"))?;
    validate_memory_area(mem_profile)?;
    validate_memory_area(mem_project)?;
    let subagent = obj
        .get("subagent_policy")
        .and_then(Value::as_object)
        .ok_or_else(|| Error::rejected("assignment task_bundle subagent_policy is missing"))?;
    if !subagent.get("allowed").is_some_and(Value::is_boolean)
        || !matches!(
            subagent.get("mode").and_then(Value::as_str),
            Some("native_read_write" | "native_read_only" | "disabled")
        )
        || !subagent
            .get("max_depth")
            .and_then(Value::as_u64)
            .is_some_and(|d| d <= 4)
        || !subagent.get("notes").is_some_and(Value::is_string)
    {
        return Err(Error::rejected(
            "assignment task_bundle subagent_policy is invalid",
        ));
    }
    for (k, v) in obj {
        if matches!(k.as_str(), "memory" | "skills") {
            continue;
        }
        if is_forbidden_custody_key(k) || forbidden_task_bundle_key(v, false, false) {
            return Err(Error::rejected(
                "assignment task_bundle contains disallowed custody or path key",
            ));
        }
    }
    Ok(Some(raw.clone()))
}

fn parse_spawn_spec(value: Option<&Value>) -> Result<Option<super::SpawnSpec>> {
    let Some(raw) = value else {
        return Ok(None);
    };
    if raw.is_null() {
        return Ok(None);
    }
    let obj = raw
        .as_object()
        .ok_or_else(|| Error::rejected("assignment spawn field is not the contract"))?;
    for key in obj.keys() {
        if !matches!(
            key.as_str(),
            "runner_id"
                | "provider"
                | "model"
                | "effort"
                | "review_role"
                | "repo"
                | "profile_id"
                | "review_id"
                | "slot"
                | "target"
                | "brief"
        ) {
            return Err(Error::rejected(
                "assignment spawn contains an unknown or disallowed field",
            ));
        }
    }
    let runner_id = obj
        .get("runner_id")
        .and_then(Value::as_str)
        .filter(|id| prefixed_id(id, "lri_"))
        .ok_or_else(|| Error::rejected("assignment spawn runner_id is invalid"))?
        .to_string();
    let provider = obj
        .get("provider")
        .and_then(Value::as_str)
        .filter(|p| VALID_SPAWN_HARNESSES.contains(p))
        .ok_or_else(|| Error::rejected("assignment spawn provider is invalid"))?
        .to_string();
    let repo = obj
        .get("repo")
        .and_then(Value::as_str)
        .filter(|r| logical_repo_name(r))
        .ok_or_else(|| Error::rejected("assignment spawn repo identifier is invalid"))?
        .to_string();
    let model = match obj.get("model") {
        None | Some(Value::Null) => None,
        Some(Value::String(m))
            if !m.trim().is_empty()
                && m.len() <= 160
                && !m.bytes().any(|byte| byte.is_ascii_control()) =>
        {
            Some(m.trim().to_string())
        }
        _ => return Err(Error::rejected("assignment spawn model is invalid")),
    };
    let effort = match obj.get("effort") {
        None | Some(Value::Null) => None,
        Some(Value::String(e)) if VALID_EFFORTS.contains(&e.as_str()) => Some(e.clone()),
        _ => return Err(Error::rejected("assignment spawn effort is invalid")),
    };
    let review_role = match obj.get("review_role") {
        None => None,
        Some(Value::String(role)) if matches!(role.as_str(), "reviewer" | "security-reviewer") => {
            if provider != "omp" || obj.contains_key("model") || obj.contains_key("effort") {
                return Err(Error::rejected(
                    "OMP review role conflicts with spawn provider or model",
                ));
            }
            Some(role.clone())
        }
        _ => return Err(Error::rejected("assignment spawn review_role is invalid")),
    };
    let profile_id = match obj.get("profile_id") {
        None | Some(Value::Null) => None,
        Some(Value::String(id)) if prefixed_id(id, "ap_") => Some(id.clone()),
        _ => return Err(Error::rejected("assignment spawn profile_id is invalid")),
    };
    let review_id = match obj.get("review_id") {
        None | Some(Value::Null) => None,
        Some(Value::String(id)) if prefixed_id(id, "revjob_") && id.len() <= 207 => {
            Some(id.clone())
        }
        _ => return Err(Error::rejected("assignment spawn review_id is invalid")),
    };
    let slot = match obj.get("slot") {
        None | Some(Value::Null) => None,
        Some(Value::String(s))
            if !s.trim().is_empty()
                && s.len() <= 120
                && !s.bytes().any(|byte| byte.is_ascii_control()) =>
        {
            Some(s.trim().to_string())
        }
        _ => return Err(Error::rejected("assignment spawn slot is invalid")),
    };
    let target = match obj.get("target") {
        None | Some(Value::Null) => None,
        Some(Value::String(t))
            if !t.trim().is_empty()
                && t.len() <= 500
                && !t.bytes().any(|byte| byte.is_ascii_control()) =>
        {
            Some(t.trim().to_string())
        }
        _ => return Err(Error::rejected("assignment spawn target is invalid")),
    };
    let brief = match obj.get("brief") {
        None | Some(Value::Null) => None,
        Some(Value::String(b)) if !b.trim().is_empty() && b.len() <= 8000 && !b.contains('\0') => {
            Some(b.clone())
        }
        _ => return Err(Error::rejected("assignment spawn brief is invalid")),
    };
    Ok(Some(super::SpawnSpec {
        runner_id,
        provider,
        model,
        effort,
        review_role,
        repo,
        profile_id,
        review_id,
        slot,
        target,
        brief,
    }))
}

fn parse_resume_spec(value: Option<&Value>) -> Result<Option<super::ResumeSpec>> {
    let Some(raw) = value else {
        return Ok(None);
    };
    if raw.is_null() {
        return Ok(None);
    }
    let obj = raw
        .as_object()
        .ok_or_else(|| Error::rejected("assignment resume field is not the contract"))?;
    for key in obj.keys() {
        if !matches!(
            key.as_str(),
            "runner_id"
                | "prior_assignment_id"
                | "lane_alias"
                | "target_agent_id"
                | "model"
                | "effort"
        ) {
            return Err(Error::rejected(
                "assignment resume contains an unknown or disallowed field",
            ));
        }
    }
    let runner_id = obj
        .get("runner_id")
        .and_then(Value::as_str)
        .filter(|id| prefixed_id(id, "lri_"))
        .ok_or_else(|| Error::rejected("assignment resume runner_id is invalid"))?
        .to_string();
    let prior_assignment_id = match obj.get("prior_assignment_id") {
        None | Some(Value::Null) => None,
        Some(Value::String(id)) if prefixed_id(id, "hla_") => Some(id.clone()),
        _ => {
            return Err(Error::rejected(
                "assignment resume prior_assignment_id is invalid",
            ))
        }
    };
    let lane_alias = match obj.get("lane_alias") {
        None | Some(Value::Null) => None,
        Some(Value::String(alias)) => Some(alias_name(alias)?),
        _ => return Err(Error::rejected("assignment resume lane_alias is invalid")),
    };
    let target_agent_id = match obj.get("target_agent_id") {
        None | Some(Value::Null) => None,
        Some(Value::String(id)) if prefixed_id(id, "lag_") => Some(id.clone()),
        _ => {
            return Err(Error::rejected(
                "assignment resume target_agent_id is invalid",
            ))
        }
    };
    if prior_assignment_id.is_none() && lane_alias.is_none() && target_agent_id.is_none() {
        return Err(Error::rejected(
            "assignment resume must identify a prior assignment, lane alias, or seat",
        ));
    }
    let model = match obj.get("model") {
        None | Some(Value::Null) => None,
        Some(Value::String(m))
            if !m.trim().is_empty()
                && m.len() <= 160
                && !m.bytes().any(|byte| byte.is_ascii_control()) =>
        {
            Some(m.trim().to_string())
        }
        _ => return Err(Error::rejected("assignment resume model is invalid")),
    };
    let effort = match obj.get("effort") {
        None | Some(Value::Null) => None,
        Some(Value::String(e)) if VALID_EFFORTS.contains(&e.as_str()) => Some(e.clone()),
        _ => return Err(Error::rejected("assignment resume effort is invalid")),
    };
    Ok(Some(super::ResumeSpec {
        runner_id,
        prior_assignment_id,
        lane_alias,
        target_agent_id,
        model,
        effort,
    }))
}

pub(super) fn attempt_key(issue: &str, action: &str, target: Option<&str>) -> String {
    format!("{issue}\u{1}{action}\u{1}{}", target.unwrap_or("-"))
}

pub(super) fn assignment_prefix(org: &str) -> String {
    format!("/__platform/hosted-cadence/{org}/local-assignments")
}

pub(super) fn assignment_unknown(org: &str, path: &str, body: Option<&Value>) -> Error {
    let prefix = assignment_prefix(org);
    let assignment = path
        .strip_prefix(&prefix)
        .and_then(|tail| tail.strip_prefix('/'))
        .and_then(|tail| tail.split('/').next())
        .filter(|id| prefixed_id(id, "hla_"));
    let mut message = match assignment {
        Some(id) => format!("hosted assignment {id} in workspace {org} may have changed"),
        None => format!("hosted coordination in workspace {org} may have changed"),
    };
    for key in ["operation_id", "idempotency_key", "claim_id"] {
        if let Some(value) = body
            .and_then(|value| value.get(key))
            .and_then(Value::as_str)
            .filter(|value| hosted_id(value))
        {
            message.push_str("; ");
            message.push_str(key);
            message.push('=');
            message.push_str(value);
        }
    }
    if let Some(generation) = body
        .and_then(|value| value.get("expected_generation"))
        .and_then(Value::as_u64)
    {
        write!(&mut message, "; expected_generation={generation}")
            .expect("writing to a String cannot fail");
    }
    message.push_str(
        "; the outcome is unknown. Inspect `cadence agent assignments` in the same \
         selected workspace and reconcile the original assignment and operation \
         before deciding whether to retry; do not replay blindly",
    );
    Error::unknown(message)
}

pub(super) fn assignment_custody_failed(
    org: &str,
    action: &str,
    assignment: &Assignment,
    body: &Value,
    error: Error,
) -> Error {
    let mut message = format!(
        "hosted {action} for assignment {} in workspace {org} was confirmed at generation={}; \
         local custody could not be recorded: {error}",
        assignment.assignment_id, assignment.generation
    );
    if let Some(claim) = assignment.claim_id.as_deref() {
        write!(&mut message, "; claim_id={claim}").expect("writing to a String cannot fail");
    }
    // Per path: queue sends `idempotency_key`, reassignment `operation_id`; claim and
    // report send neither (they name `claim_id` above and `expected_generation` below).
    for key in ["operation_id", "idempotency_key"] {
        if let Some(value) = body
            .get(key)
            .and_then(Value::as_str)
            .filter(|value| hosted_id(value))
        {
            write!(&mut message, "; {key}={value}").expect("writing to a String cannot fail");
        }
    }
    if let Some(generation) = body.get("expected_generation").and_then(Value::as_u64) {
        write!(&mut message, "; expected_generation={generation}")
            .expect("writing to a String cannot fail");
    }
    message.push_str(
        "; inspect `cadence agent assignments` in the same selected workspace and reconcile \
         the original assignment before deciding whether to retry; do not replay blindly",
    );
    if body.get("idempotency_key").is_some() {
        message.push_str("; repeating the same queue command reuses this idempotency_key");
    }
    Error::internal(message)
}

pub(super) fn slug(name: Option<&str>) -> Result<String> {
    let slug = name.unwrap_or("work").to_ascii_lowercase();
    if slug.is_empty()
        || slug.len() > 32
        || slug.starts_with('-')
        || !slug
            .chars()
            .all(|ch| ch.is_ascii_lowercase() || ch.is_ascii_digit() || ch == '-')
    {
        return Err(Error::rejected(
            "worktree name must be 1-32 lowercase letters, digits or hyphens",
        ));
    }
    Ok(slug)
}

/// One checkout per assignment generation. The human slug is kept when
/// it fits; the full assignment identity and generation keep distinct
/// assignments off each other's branches within the 64-character lane limit.
pub(super) fn bounded_lane(
    issue: &str,
    name: Option<&str>,
    assignment: &str,
    generation: u64,
) -> Result<String> {
    if !hosted_id(issue) || !prefixed_id(assignment, "hla_") || generation < 1 {
        return Err(Error::rejected(
            "lane identity needs a hosted issue, assignment, and generation",
        ));
    }
    let human = slug(name)?;
    let suffix = format!("-{}-g{generation}", &assignment["hla_".len()..]);
    if suffix.len() >= 62 {
        return Err(Error::rejected(
            "assignment generation does not fit in a worktree name",
        ));
    }
    let room = 64 - suffix.len();
    let stem_raw: String = issue
        .chars()
        .filter(|ch| ch.is_ascii_alphanumeric())
        .map(|ch| ch.to_ascii_lowercase())
        .collect();
    let slug_len = human.len().min(16).min(room.saturating_sub(2));
    let slug_part: String = human.chars().take(slug_len).collect();
    let stem_len = room - slug_part.len() - 1;
    let stem: String = stem_raw.chars().take(stem_len).collect();
    if stem.is_empty() || slug_part.is_empty() || stem.starts_with('-') {
        return Err(Error::rejected(
            "worktree name must keep the issue and the requested label",
        ));
    }
    let lane = format!("{stem}-{slug_part}{suffix}");
    crate::proto::identifier(&lane, "Worktree name")?;
    Ok(lane)
}

pub(super) fn alias_name(alias: &str) -> Result<String> {
    crate::proto::identifier(alias, "local agent alias")
}

impl Assignment {
    pub(super) fn to_json(&self) -> Value {
        let mut row = json!({
            "version": VERSION,
            "assignment_id": self.assignment_id,
            "organization_id": self.organization_id,
            "issue_id": self.issue_id,
            "action": self.action,
            "execution": self.execution,
            "state": self.state,
            "generation": self.generation,
            "claim_id": self.claim_id,
            "target": self.target,
            "created_by_subject_id": self.created_by_subject_id,
            "client_agent_id": self.client_agent_id,
            "profile_id": self.profile_id,
            "guidance": self.guidance,
            "reported_head_sha": self.reported_head_sha,
            "text": self.text,
        });
        if let Some(target_agent_id) = &self.target_agent_id {
            row["target_agent_id"] = json!(target_agent_id);
        }
        if let Some(spawn) = &self.spawn {
            let mut obj = json!({
                "runner_id": spawn.runner_id,
                "provider": spawn.provider,
                "repo": spawn.repo,
            });
            if let Some(model) = &spawn.model {
                obj["model"] = json!(model);
            }
            if let Some(effort) = &spawn.effort {
                obj["effort"] = json!(effort);
            }
            if let Some(role) = &spawn.review_role {
                obj["review_role"] = json!(role);
            }
            if let Some(profile_id) = &spawn.profile_id {
                obj["profile_id"] = json!(profile_id);
            }
            if let Some(review_id) = &spawn.review_id {
                obj["review_id"] = json!(review_id);
            }
            if let Some(slot) = &spawn.slot {
                obj["slot"] = json!(slot);
            }
            if let Some(target) = &spawn.target {
                obj["target"] = json!(target);
            }
            if let Some(brief) = &spawn.brief {
                obj["brief"] = json!(brief);
            }
            row["spawn"] = obj;
        }
        if let Some(resume) = &self.resume {
            let mut obj = json!({
                "runner_id": resume.runner_id,
            });
            if let Some(prior) = &resume.prior_assignment_id {
                obj["prior_assignment_id"] = json!(prior);
            }
            if let Some(lane_alias) = &resume.lane_alias {
                obj["lane_alias"] = json!(lane_alias);
            }
            if let Some(target_agent_id) = &resume.target_agent_id {
                obj["target_agent_id"] = json!(target_agent_id);
            }
            if let Some(model) = &resume.model {
                obj["model"] = json!(model);
            }
            if let Some(effort) = &resume.effort {
                obj["effort"] = json!(effort);
            }
            row["resume"] = obj;
        }
        if let Some(kind) = &self.unsupported_kind {
            row["kind"] = json!(kind);
        }
        if let Some(deliverable) = &self.deliverable {
            row["deliverable"] = deliverable.clone();
        }
        if let Some(task_bundle) = &self.task_bundle {
            row["task_bundle"] = task_bundle.clone();
        }
        row
    }

    pub(super) fn work_kind_refusal(&self) -> Option<Error> {
        self.unsupported_kind.as_ref().map(|kind| {
            Error::invalid(
                "unsupported_work_kind",
                format!(
                    "{} is {kind} work, which this client cannot run; nothing local was started",
                    self.issue_id
                ),
            )
        })
    }

    pub(super) fn confirmed_kind_refusal(&self, action: &str) -> Option<Error> {
        self.unsupported_kind.as_ref().map(|kind| {
            Error::invalid(
                "unsupported_work_kind",
                format!(
                    "the hosted {action} for {} was confirmed; this client cannot run {kind} \
                     work, so no further local work was started",
                    self.issue_id
                ),
            )
        })
    }
}

fn optional_id(value: &Value, key: &str) -> Result<Option<String>> {
    match value.get(key) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::String(id)) if hosted_id(id) => Ok(Some(id.clone())),
        _ => Err(Error::rejected("assignment id field is invalid")),
    }
}

fn optional_text(value: &Value, key: &str) -> Result<Option<String>> {
    match value.get(key) {
        Some(Value::Null) => Ok(None),
        Some(Value::String(text)) if text.len() <= 32 * 1024 && !text.contains('\0') => {
            Ok(Some(text.clone()))
        }
        _ => Err(Error::rejected("assignment text is invalid")),
    }
}

fn parse_guidance(value: &Value) -> Result<Option<Value>> {
    match value.get("guidance") {
        Some(Value::Null) => Ok(None),
        Some(object @ Value::Object(_)) if !forbidden_path_key(object) => Ok(Some(object.clone())),
        _ => Err(Error::rejected("assignment guidance is not the contract")),
    }
}

fn parse_references(value: &Value, issue: &str) -> Result<()> {
    match value.get("references") {
        None => Ok(()),
        Some(object) => {
            let fields = object.as_object().ok_or_else(|| {
                Error::rejected("claim references are not the assignment contract")
            })?;
            if fields.len() != 1 || fields.get("issue_id").and_then(Value::as_str) != Some(issue) {
                return Err(Error::rejected(
                    "claim references must be the issue id only; nothing local was started",
                ));
            }
            Ok(())
        }
    }
}

/// What this client tolerates, announced on every assignment-plane request
/// (CAD-2060).
/// A header, because the board's request bodies and queries refuse unknown
/// fields: an older board ignores a header and would reject anything else.
pub(super) const CLIENT_FEATURES_HEADER: &str = "X-Cadence-Client-Features";
pub(super) const CLIENT_FEATURES: &str =
    "assignment-unknown-keys,event-unknown-types,target-agent,daemon-spawn,daemon-resume,work-kind.research,work-kind.design,work-kind.business,work-kind.manual,work-kind.review,result-deliverable,claim-session,task-bundle,review-scoped-credential,omp-review-role";

pub(super) fn parse_assignment(value: &Value) -> Result<Assignment> {
    let Some(object) = value.as_object() else {
        return Err(Error::rejected(
            "coordination response is not the assignment contract",
        ));
    };
    if forbidden_assignment_key(object) {
        return Err(Error::rejected(
            "coordination response is not the assignment contract; nothing local was started",
        ));
    }
    let required = [
        "version",
        "assignment_id",
        "organization_id",
        "issue_id",
        "action",
        "execution",
        "state",
        "generation",
        "claim_id",
        "target",
        "created_by_subject_id",
        "client_agent_id",
        "guidance",
        "reported_head_sha",
        "text",
    ];
    // An unknown key is ignored so a newer board can add one. Required keys,
    // their values and the forbidden path check above stay strict.
    if !required.iter().all(|key| object.contains_key(*key)) {
        return Err(Error::rejected(
            "coordination response is not the assignment contract",
        ));
    }
    // Ignoring a work kind would run review or research as dev work. Refusing
    // the row here would stop every later event, snapshot and list, so it is
    // kept and refused where work would start.
    let unsupported_kind = match object.get("kind") {
        None => None,
        Some(kind) if kind == "dev" => None,
        // Board text reaches messages, so only a plain bounded token is shown.
        Some(kind) => Some(
            kind.as_str()
                .filter(|kind| {
                    kind.len() <= 32
                        && kind
                            .bytes()
                            .all(|b| b.is_ascii_lowercase() || b == b'-' || b == b'_')
                })
                .unwrap_or("unrecognized")
                .to_string(),
        ),
    };
    if object.get("version").and_then(Value::as_str) != Some(VERSION) {
        return Err(Error::rejected(
            "coordination response is not the assignment contract",
        ));
    }
    let assignment_id = object["assignment_id"].as_str().unwrap_or("");
    let organization_id = object["organization_id"].as_str().unwrap_or("");
    let issue_id = object["issue_id"].as_str().unwrap_or("");
    let action = object["action"].as_str().unwrap_or("");
    let state = object["state"].as_str().unwrap_or("");
    let created_by = object["created_by_subject_id"].as_str().unwrap_or("");
    let Some(generation) = object["generation"]
        .as_u64()
        .filter(|generation| *generation >= 1)
    else {
        return Err(Error::rejected(
            "coordination response has an invalid assignment",
        ));
    };
    if !prefixed_id(assignment_id, "hla_")
        || !hosted_id(organization_id)
        || !hosted_id(issue_id)
        || !hosted_id(created_by)
        || !matches!(action, "dispatch" | "start" | "resume")
        || !matches!(
            state,
            "waiting" | "queued" | "running" | "blocked" | "failed" | "result" | "cancelled"
        )
    {
        return Err(Error::rejected(
            "coordination response has an invalid assignment",
        ));
    }
    if let Some(profile) = object.get("profile_id") {
        let valid = profile
            .as_str()
            .is_some_and(|value| prefixed_id(value, "ap_"));
        if !valid {
            return Err(Error::rejected(
                "coordination response has an invalid profile id",
            ));
        }
    }
    if object["execution"].as_str() != Some("local") {
        return Err(Error::invalid(
            "hosted_execution_unavailable",
            "the board returned hosted execution; this client will not run it and did not fall back",
        ));
    }
    parse_references(value, issue_id)?;
    let claim_id = match optional_id(value, "claim_id")? {
        Some(id) if prefixed_id(&id, "hlc_") => Some(id),
        Some(_) => return Err(Error::rejected("claim id is not the assignment contract")),
        None => None,
    };
    let client_agent_id = optional_id(value, "client_agent_id")?;
    let target = optional_id(value, "target")?;
    let live_target = matches!(state, "queued" | "running" | "blocked");
    if state == "waiting" && target.is_some() || live_target && target.is_none() {
        return Err(Error::rejected(
            "assignment target does not match its state",
        ));
    }
    if state == "running" && (claim_id.is_none() || client_agent_id.is_none()) {
        return Err(Error::rejected(
            "a running assignment has no claim; nothing local was started",
        ));
    }
    if state == "blocked" && claim_id.is_none() {
        return Err(Error::rejected(
            "a blocked assignment has no claim to resume",
        ));
    }
    let profile_id = match value.get("profile_id") {
        None | Some(Value::Null) => None,
        Some(Value::String(id)) if prefixed_id(id, "ap_") => Some(id.clone()),
        _ => {
            return Err(Error::rejected(
                "coordination response has an invalid profile id",
            ))
        }
    };
    let reported_head_sha = match value.get("reported_head_sha") {
        Some(Value::Null) => None,
        Some(Value::String(sha)) if head_sha(sha) => Some(sha.clone()),
        _ => {
            return Err(Error::rejected(
                "reported head is not 40 or 64 lowercase hex",
            ))
        }
    };
    let target_agent_id = match value.get("target_agent_id") {
        None | Some(Value::Null) => None,
        Some(Value::String(id)) if prefixed_id(id, "lag_") => Some(id.clone()),
        _ => {
            return Err(Error::rejected(
                "coordination response has an invalid target_agent_id",
            ))
        }
    };
    let spawn = parse_spawn_spec(value.get("spawn"))?;
    let resume = parse_resume_spec(value.get("resume"))?;
    let task_bundle = parse_task_bundle(value.get("task_bundle"))?;
    if let Some(spec) = spawn.as_ref().filter(|spec| spec.review_role.is_some()) {
        let pinned_pr = spec
            .target
            .as_deref()
            .and_then(|target| target.strip_prefix("pr:"))
            .and_then(|target| target.split_once('#'))
            .is_some_and(|(repo, pin)| {
                repo == spec.repo
                    && crate::delivery::hosted_gate::valid_repo(repo)
                    && !repo.split('/').any(|part| part == ".")
                    && pin.split_once('@').is_some_and(|(number, sha)| {
                        number
                            .as_bytes()
                            .first()
                            .is_some_and(|b| matches!(b, b'1'..=b'9'))
                            && number.bytes().all(|b| b.is_ascii_digit())
                            && number.parse::<u64>().is_ok_and(|n| n <= (1 << 53) - 1)
                            && sha.len() == 40
                            && head_sha(sha)
                    })
            });
        if action != "dispatch"
            || unsupported_kind.as_deref() != Some("review")
            || spec.profile_id.is_none()
            || spec.review_id.is_none()
            || spec.slot.is_none()
            || !pinned_pr
        {
            return Err(Error::rejected(
                "OMP review role requires pinned PR review metadata",
            ));
        }
    }
    if spawn.as_ref().is_some_and(|spec| spec.review_id.is_some())
        && unsupported_kind.as_deref() != Some("review")
    {
        return Err(Error::rejected(
            "assignment spawn review_id requires kind 'review'",
        ));
    }
    if (action == "resume") != resume.is_some() || (resume.is_some() && spawn.is_some()) {
        return Err(Error::rejected(
            "assignment action does not match its resume/spawn target",
        ));
    }
    Ok(Assignment {
        unsupported_kind,
        assignment_id: assignment_id.to_string(),
        organization_id: organization_id.to_string(),
        issue_id: issue_id.to_string(),
        action: action.to_string(),
        execution: "local".to_string(),
        state: state.to_string(),
        generation,
        claim_id,
        target,
        created_by_subject_id: created_by.to_string(),
        client_agent_id,
        profile_id,
        session_key: match value.get("session_key") {
            None => None,
            Some(_) => optional_text(value, "session_key")?,
        },
        deliverable: value.get("deliverable").cloned(),
        target_agent_id,
        spawn,
        resume,
        task_bundle,
        guidance: parse_guidance(value)?,
        reported_head_sha,
        text: optional_text(value, "text")?,
    })
}

#[cfg(test)]
mod contract_tests {
    use super::*;

    fn base_assignment() -> Value {
        json!({
            "version": VERSION,
            "assignment_id": "hla_00000000-0000-4000-8000-000000000001",
            "organization_id": "ws_1",
            "issue_id": "CAD-2746",
            "action": "dispatch",
            "execution": "local",
            "state": "queued",
            "generation": 1,
            "claim_id": null,
            "target": "usr_1",
            "created_by_subject_id": "usr_owner",
            "client_agent_id": null,
            "guidance": null,
            "reported_head_sha": null,
            "text": null,
        })
    }

    #[test]
    fn cad2746_parses_target_agent_and_validated_spawn_spec() {
        let mut seat = base_assignment();
        seat["target_agent_id"] = json!("lag_00000000-0000-4000-8000-000000000002");
        let parsed_seat = parse_assignment(&seat).expect("seat assignment parses");
        assert_eq!(
            parsed_seat.target_agent_id.as_deref(),
            Some("lag_00000000-0000-4000-8000-000000000002")
        );
        assert!(parsed_seat.spawn.is_none());

        let mut spawn = base_assignment();
        spawn["spawn"] = json!({
            "runner_id": "lri_00000000-0000-4000-8000-000000000003",
            "provider": "omp",
            "model": "sonnet-4",
            "effort": "high",
            "repo": "fav-limited/cadence",
            "profile_id": "ap_2ca20330f4db4195",
        });
        let parsed_spawn = parse_assignment(&spawn).expect("spawn assignment parses");
        let spec = parsed_spawn.spawn.expect("spawn populated");
        assert_eq!(spec.provider, "omp");
        assert_eq!(spec.repo, "fav-limited/cadence");
        assert_eq!(spec.effort.as_deref(), Some("high"));
    }

    #[test]
    fn cad2746_refuses_forbidden_paths_and_traversal_in_spawn_repo() {
        for bad_repo in [
            "/etc/passwd",
            "../escape",
            "foo/../../bar",
            "~/repo",
            "a\\b",
        ] {
            let mut row = base_assignment();
            row["spawn"] = json!({
                "runner_id": "lri_00000000-0000-4000-8000-000000000003",
                "provider": "omp",
                "repo": bad_repo,
            });
            assert!(
                parse_assignment(&row).is_err(),
                "must refuse repo '{bad_repo}'"
            );
        }

        let mut bad_guidance = base_assignment();
        bad_guidance["guidance"] = json!({"repo": "/host/path"});
        assert!(
            parse_assignment(&bad_guidance).is_err(),
            "forbidden_path_key must remain active outside spawn"
        );

        let mut bad_top = base_assignment();
        bad_top["repo"] = json!("any");
        assert!(
            parse_assignment(&bad_top).is_err(),
            "top-level repo key remains forbidden"
        );
    }

    #[test]
    fn cad2777_parses_resume_spec_and_announces_daemon_resume() {
        assert!(CLIENT_FEATURES
            .split(',')
            .any(|feat| feat == "daemon-resume"));

        let mut row = base_assignment();
        row["action"] = json!("resume");
        row["resume"] = json!({
            "runner_id": "lri_00000000-0000-4000-8000-000000000003",
            "prior_assignment_id": "hla_00000000-0000-4000-8000-000000000010",
            "lane_alias": "omp-abc123",
            "model": "sonnet-4",
            "effort": "high",
        });
        let parsed = parse_assignment(&row).expect("resume assignment parses");
        assert_eq!(parsed.action, "resume");
        let spec = parsed.resume.as_ref().expect("resume populated");
        assert_eq!(
            spec.prior_assignment_id.as_deref(),
            Some("hla_00000000-0000-4000-8000-000000000010")
        );
        assert_eq!(spec.lane_alias.as_deref(), Some("omp-abc123"));
        assert_eq!(spec.model.as_deref(), Some("sonnet-4"));
        assert_eq!(spec.effort.as_deref(), Some("high"));
        assert_eq!(parsed.to_json()["resume"]["lane_alias"], "omp-abc123");

        // action=resume without resume spec refuses
        let mut missing_spec = base_assignment();
        missing_spec["action"] = json!("resume");
        assert!(parse_assignment(&missing_spec).is_err());

        // resume with unknown key or forbidden path key refuses
        let mut bad_field = row.clone();
        bad_field["resume"]["worktree"] = json!("/tmp/evil");
        assert!(parse_assignment(&bad_field).is_err());

        // resume with no locator refuses
        let mut no_locator = base_assignment();
        no_locator["action"] = json!("resume");
        no_locator["resume"] = json!({
            "runner_id": "lri_00000000-0000-4000-8000-000000000003",
        });
        assert!(parse_assignment(&no_locator).is_err());

        // resume + spawn combined refuses
        let mut both = row;
        both["spawn"] = json!({
            "runner_id": "lri_00000000-0000-4000-8000-000000000003",
            "provider": "omp",
            "repo": "fav-limited/cadence",
        });
        assert!(parse_assignment(&both).is_err());
    }

    #[test]
    fn cad3010_parses_pinned_review_spawn_and_keeps_bare_review_refused() {
        assert!(CLIENT_FEATURES
            .split(',')
            .any(|feat| feat == "work-kind.review"));

        let mut pinned = base_assignment();
        pinned["kind"] = json!("review");
        pinned["spawn"] = json!({
            "runner_id": "lri_00000000-0000-4000-8000-000000000003",
            "provider": "omp",
            "repo": "favcrm/cadence",
            "profile_id": "ap_1d02f4ed-601b-4439-8572-27e6d5b7e5ba",
            "review_id": "revjob_00000000-0000-4000-8000-000000000099",
            "slot": "refactor",
            "target": "pr:favcrm/cadence#2380@aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa",
            "brief": "Check diff correctness",
        });
        let parsed = parse_assignment(&pinned).expect("pinned review parses");
        assert!(parsed.is_pinned_review());
        assert_eq!(
            parsed.spawn.as_ref().and_then(|s| s.review_id.as_deref()),
            Some("revjob_00000000-0000-4000-8000-000000000099")
        );

        let mut bare_review = base_assignment();
        bare_review["kind"] = json!("review");
        let parsed_bare = parse_assignment(&bare_review).expect("bare review parses safely");
        assert!(!parsed_bare.is_pinned_review());
        assert_eq!(
            parsed_bare.work_kind_refusal().unwrap().code(),
            Some("unsupported_work_kind")
        );

        let mut bad_review_id = pinned.clone();
        bad_review_id["spawn"]["review_id"] = json!("not_a_review_job");
        assert!(parse_assignment(&bad_review_id).is_err());

        // CAD-3030: agy harness is also accepted for pinned reviews.
        let mut agy_pinned = pinned;
        agy_pinned["spawn"]["provider"] = json!("agy");
        let parsed_agy = parse_assignment(&agy_pinned).expect("agy pinned review parses");
        assert!(parsed_agy.is_pinned_review());
        assert_eq!(VALID_SPAWN_HARNESSES[0], "agy");
    }

    #[test]
    fn cad3030_parses_task_bundle_and_rejects_custody_keys() {
        assert!(CLIENT_FEATURES.split(',').any(|feat| feat == "task-bundle"));
        assert!(CLIENT_FEATURES
            .split(',')
            .any(|feat| feat == "review-scoped-credential"));

        let valid_bundle = json!({
            "schema_version": "cadence-task-bundle.v1",
            "assignment_kind": "reviewer",
            "assignment_id": "hla_00000000-0000-4000-8000-000000000001",
            "organization_id": "ws_1",
            "project": "cadence",
            "issue_id": "CAD-3030",
            "target": "pr:favcrm/cadence#2400@aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa",
            "slot": "spec",
            "brief": "Verify spec compliance",
            "profile": {
                "id": "ap_1",
                "revision": 1,
                "name": "Spec Reviewer",
                "role": "reviewer",
                "responsibilities": "Review specs",
                "skills": ["code-review"],
                "model": "gemini-3-pro",
            },
            "context": {
                "project": { "key": "cadence", "name": "Cadence", "preset": "software", "goal": "Ship" },
                "ticket": {
                    "id": "CAD-3030",
                    "title": "Unified Task Bundle",
                    "status": "in_progress",
                    "body": "Body text",
                    "acceptance": { "done": 1, "total": 4 }
                },
                "company": { "available": true, "summary": "Company summary", "soul": "Be crisp" },
                "prior_reviews": []
            },
            "skills": {
                "untrusted": true,
                "skills": [{
                    "name": "code-review",
                    "description": "Review",
                    "body": "Do review",
                    "references": [{ "path": "references/guide.md", "content": "guide" }],
                    "version": "sha256:abc"
                }],
                "truncated": false
            },
            "memory": {
                "untrusted": true,
                "profile": {
                    "available": true,
                    "pages": [{ "path": "agents/ap_1/memory/notes.md", "rev": "r1", "text": "note" }]
                },
                "project": { "available": false, "reason": "empty" }
            },
            "subagent_policy": {
                "allowed": true,
                "mode": "native_read_only",
                "max_depth": 1,
                "notes": "Read-only subagents only"
            }
        });

        let mut row = base_assignment();
        row["task_bundle"] = valid_bundle.clone();
        let parsed = parse_assignment(&row).expect("valid task_bundle parses");
        assert_eq!(parsed.task_bundle.as_ref(), Some(&valid_bundle));

        // Forbidden local-custody keys anywhere inside task_bundle refuse.
        for bad_key in [
            "cwd",
            "worktree",
            "filesystem",
            "result_custody",
            "presence",
            "attempt",
            "target_user_id",
            "bundle",
        ] {
            let mut bad_row = row.clone();
            bad_row["task_bundle"]["context"][bad_key] = json!("evil");
            assert!(
                parse_assignment(&bad_row).is_err(),
                "must reject {bad_key} in task_bundle"
            );
        }

        // `path` outside memory pages / skill references refuses.
        let mut bad_path = row.clone();
        bad_path["task_bundle"]["context"]["path"] = json!("/etc/passwd");
        assert!(parse_assignment(&bad_path).is_err());

        // Traversal inside memory page path refuses.
        let mut bad_mem_path = row.clone();
        bad_mem_path["task_bundle"]["memory"]["profile"]["pages"][0]["path"] =
            json!("../../etc/passwd");
        assert!(parse_assignment(&bad_mem_path).is_err());

        // Wrong schema_version refuses.
        let mut bad_ver = row.clone();
        bad_ver["task_bundle"]["schema_version"] = json!("cadence-task-bundle.v0");
        assert!(parse_assignment(&bad_ver).is_err());

        // Non-array references with custody keys must refuse.
        let mut bad_refs = row.clone();
        bad_refs["task_bundle"]["skills"]["skills"][0]["references"] =
            json!({"cwd": "/etc", "path": "/etc/passwd"});
        assert!(parse_assignment(&bad_refs).is_err());

        // Sibling custody keys on skills / memory / memory area (even unavailable) must refuse.
        let mut bad_skills_extra = row.clone();
        bad_skills_extra["task_bundle"]["skills"]["cwd"] = json!("/evil");
        assert!(parse_assignment(&bad_skills_extra).is_err());

        let mut bad_mem_extra = row.clone();
        bad_mem_extra["task_bundle"]["memory"]["cwd"] = json!("/evil");
        assert!(parse_assignment(&bad_mem_extra).is_err());

        let mut bad_area_extra = row;
        bad_area_extra["task_bundle"]["memory"]["project"]["cwd"] = json!("/evil");
        assert!(parse_assignment(&bad_area_extra).is_err());
    }
}
