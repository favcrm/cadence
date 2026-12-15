use std::path::Path;
use std::time::{Duration, Instant};

use serde_json::{json, Map, Value};
use sha2::{Digest, Sha256};

use super::{fields, PRIVATE_APP_WAKE_TIMEOUT_SECS};
use crate::error::{Error, Result};
use crate::private_app_update::{
    valid_generation, valid_install_id, valid_package_ref, valid_sha256_prefixed,
};

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum PrivateAppCall {
    Prepare {
        package_ref: Option<String>,
        url: Option<String>,
        install_id: Option<String>,
        expected_digest: Option<String>,
        expected_generation: Option<String>,
        request_id: Option<String>,
    },
    Status {
        id: String,
    },
    Apply {
        id: String,
        digest: String,
        zip_sha256: String,
    },
    Reconcile {
        id: String,
    },
}

pub(super) fn is_private_app_tool(name: &str) -> bool {
    matches!(
        name,
        "private_app_prepare"
            | "private_app_status"
            | "private_app_apply"
            | "private_app_reconcile"
    )
}

fn valid_github_zip_url(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= 800
        && value.starts_with("https://github.com/")
        && value.ends_with(".zip")
        && !value.bytes().any(|b| b <= 0x20 || b == 0x7f)
}

pub(super) fn valid_request_id(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= 128
        && value
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'.' | b':' | b'-'))
}

fn valid_review_id(value: &str) -> bool {
    value.strip_prefix("par_").is_some_and(|hex| {
        hex.len() == 32
            && hex
                .bytes()
                .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
    })
}

fn valid_artifact_id(value: &str) -> bool {
    value.strip_prefix("art-").is_some_and(|hex| {
        hex.len() == 32
            && hex
                .bytes()
                .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
    })
}

pub(super) fn optional_nonempty_str(
    object: &Map<String, Value>,
    key: &str,
) -> Result<Option<String>> {
    match object.get(key) {
        None => Ok(None),
        Some(Value::String(s)) if !s.is_empty() => Ok(Some(s.clone())),
        Some(_) => Err(Error::rejected(format!(
            "tool argument '{key}' must be a non-empty string"
        ))),
    }
}

pub(super) fn required_nonempty_str<'a>(
    object: &'a Map<String, Value>,
    key: &str,
) -> Result<&'a str> {
    match object.get(key) {
        Some(Value::String(s)) if !s.is_empty() => Ok(s.as_str()),
        _ => Err(Error::rejected(format!(
            "required tool argument '{key}' must be a non-empty string"
        ))),
    }
}

pub(super) fn parse_private_app_call(name: &str, args: &Value) -> Result<PrivateAppCall> {
    match name {
        "private_app_prepare" => {
            let object = fields(
                args,
                &[
                    "package_ref",
                    "url",
                    "install_id",
                    "expected_digest",
                    "expected_generation",
                    "request_id",
                ],
                &[],
            )?;
            let package_ref = optional_nonempty_str(object, "package_ref")?;
            let url = optional_nonempty_str(object, "url")?;
            if package_ref.is_some() == url.is_some() {
                return Err(Error::rejected(
                    "private_app_prepare requires exactly one of 'package_ref' or 'url'",
                ));
            }
            if let Some(ref value) = package_ref {
                if !valid_package_ref(value) {
                    return Err(Error::rejected("tool argument 'package_ref' is invalid"));
                }
            }
            if let Some(ref value) = url {
                if !valid_github_zip_url(value) {
                    return Err(Error::rejected(
                        "tool argument 'url' must be a public https://github.com/.../*.zip URL",
                    ));
                }
            }
            let install_id = optional_nonempty_str(object, "install_id")?;
            if let Some(ref value) = install_id {
                if !valid_install_id(value) {
                    return Err(Error::rejected("tool argument 'install_id' is invalid"));
                }
            }
            let expected_digest = optional_nonempty_str(object, "expected_digest")?;
            if let Some(ref value) = expected_digest {
                if !valid_sha256_prefixed(value) {
                    return Err(Error::rejected(
                        "tool argument 'expected_digest' must be sha256:<64 hex>",
                    ));
                }
            }
            let expected_generation = optional_nonempty_str(object, "expected_generation")?;
            if let Some(ref value) = expected_generation {
                if !valid_generation(value) {
                    return Err(Error::rejected(
                        "tool argument 'expected_generation' is invalid",
                    ));
                }
            }
            if (expected_digest.is_some() || expected_generation.is_some()) && install_id.is_none()
            {
                return Err(Error::rejected(
                    "expected_digest and expected_generation require install_id",
                ));
            }
            let request_id = optional_nonempty_str(object, "request_id")?;
            if let Some(ref value) = request_id {
                if !valid_request_id(value) {
                    return Err(Error::rejected("tool argument 'request_id' is invalid"));
                }
            }
            Ok(PrivateAppCall::Prepare {
                package_ref,
                url,
                install_id,
                expected_digest,
                expected_generation,
                request_id,
            })
        }
        "private_app_status" | "private_app_reconcile" => {
            let object = fields(args, &["id"], &["id"])?;
            let id = required_nonempty_str(object, "id")?;
            if !valid_review_id(id) {
                return Err(Error::rejected("tool argument 'id' must be par_<32 hex>"));
            }
            if name == "private_app_status" {
                Ok(PrivateAppCall::Status { id: id.into() })
            } else {
                Ok(PrivateAppCall::Reconcile { id: id.into() })
            }
        }
        "private_app_apply" => {
            let object = fields(
                args,
                &["id", "digest", "zip_sha256"],
                &["id", "digest", "zip_sha256"],
            )?;
            let id = required_nonempty_str(object, "id")?;
            let digest = required_nonempty_str(object, "digest")?;
            let zip_sha256 = required_nonempty_str(object, "zip_sha256")?;
            if !valid_review_id(id) {
                return Err(Error::rejected("tool argument 'id' must be par_<32 hex>"));
            }
            if !valid_sha256_prefixed(digest) {
                return Err(Error::rejected(
                    "tool argument 'digest' must be sha256:<64 hex>",
                ));
            }
            if !valid_sha256_prefixed(zip_sha256) {
                return Err(Error::rejected(
                    "tool argument 'zip_sha256' must be sha256:<64 hex>",
                ));
            }
            Ok(PrivateAppCall::Apply {
                id: id.into(),
                digest: digest.into(),
                zip_sha256: zip_sha256.into(),
            })
        }
        _ => Err(Error::rejected("unknown Cadence agent tool")),
    }
}

pub(super) fn deterministic_prepare_request_id(
    source_kind: &str,
    message_id: &str,
    source_pin: &str,
    install_id: Option<&str>,
    expected_digest: Option<&str>,
    expected_generation: Option<&str>,
) -> String {
    use std::fmt::Write as _;
    let mut hasher = Sha256::new();
    for part in [
        "cadence-private-app-prepare.v1",
        source_kind,
        message_id,
        source_pin,
        install_id.unwrap_or(""),
        expected_digest.unwrap_or(""),
        expected_generation.unwrap_or(""),
    ] {
        hasher.update(part.as_bytes());
        hasher.update(b"\0");
    }
    let digest = hasher.finalize();
    let mut out = String::with_capacity(5 + 32);
    out.push_str("parq_");
    for byte in &digest[..16] {
        let _ = write!(&mut out, "{byte:02x}");
    }
    out
}

fn merge_custody_pin(
    arg: Option<String>,
    custody: Option<&str>,
    label: &str,
) -> Result<Option<String>> {
    match (arg, custody) {
        (Some(arg), Some(pinned)) if arg != pinned => Err(Error::rejected(format!(
            "tool argument '{label}' does not match the turn-assigned private app target"
        ))),
        (Some(arg), _) => Ok(Some(arg)),
        (None, Some(pinned)) => Ok(Some(pinned.to_string())),
        (None, None) => Ok(None),
    }
}

fn safe_error_token(value: Option<&str>) -> Option<&str> {
    value.filter(|s| {
        !s.is_empty()
            && s.len() <= 64
            && s.bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-'))
    })
}

pub(super) fn private_app_conflict_error(op: &str, body: &Value) -> Error {
    let code = safe_error_token(
        body.pointer("/error/code")
            .or_else(|| body.get("code"))
            .and_then(Value::as_str),
    );
    let request_id = safe_error_token(body.pointer("/error/request_id").and_then(Value::as_str));
    let msg = match (code, request_id) {
        (Some(code), Some(req)) => format!("{op} conflicted ({code}, request {req})"),
        (Some(code), None) => format!("{op} conflicted ({code})"),
        (None, Some(req)) => format!("{op} conflicted (HTTP 409, request {req})"),
        (None, None) => format!("{op} conflicted (HTTP 409)"),
    };
    Error::rejected(msg)
}

fn resolve_running_message_id(state_dir: &Path, alias: &str) -> Result<String> {
    let identity = crate::client::rpc(state_dir, "agent_identity", json!({}))?;
    if identity["alias"].as_str() != Some(alias) {
        return Err(Error::rejected(
            "Cadence MCP identity differs from endpoint",
        ));
    }
    let running = identity["running"]
        .as_array()
        .ok_or_else(|| Error::rejected("Cadence MCP identity did not report running turns"))?;
    if running.len() != 1 {
        return Err(Error::rejected(
            "private app operations require exactly one active held turn on this endpoint",
        ));
    }
    let message_id = running[0]["id"]
        .as_str()
        .filter(|id| !id.is_empty())
        .ok_or_else(|| Error::rejected("running turn identity is missing message id"))?;
    Ok(message_id.to_string())
}

pub(super) fn execute_private_app_call(
    state_dir: &Path,
    alias: &str,
    call: PrivateAppCall,
) -> Result<String> {
    let (auth_dir, message_id, target, slot) = resolve_hosted_turn_context(state_dir, alias)?;
    execute_private_app_call_with(
        &auth_dir,
        state_dir,
        &message_id,
        &target,
        &slot,
        call,
        PRIVATE_APP_WAKE_TIMEOUT_SECS,
    )
}

pub(super) fn resolve_hosted_turn_context(
    state_dir: &Path,
    alias: &str,
) -> Result<(
    std::path::PathBuf,
    String,
    crate::remote_cli::RemoteTarget,
    crate::remote_cli::AgentSlot,
)> {
    let message_id = resolve_running_message_id(state_dir, alias)?;
    let binding =
        crate::local_assignment::reporting::hosted_binding_target(state_dir, &message_id)?
            .ok_or_else(|| Error::rejected("current turn has no active hosted kickoff binding"))?;
    let cred_path =
        crate::local_assignment::reporting::agent_credential_path(state_dir, &message_id)?;
    let target = crate::remote_cli::RemoteTarget {
        org: binding.org,
        endpoint: binding.endpoint,
        org_id: binding.organization_id,
        identity: Some(crate::remote_cli::CliIdentityPin {
            subject_id: binding.subject_id,
            issuer: binding.issuer,
        }),
    };
    let slot = crate::remote_cli::AgentSlot::new(
        cred_path,
        &target,
        binding.assignment_id,
        binding.claim_id,
        binding.generation,
    );
    let auth_dir = crate::remote_auth::auth_dir(None).map_err(|_| {
        Error::rejected("remote credential directory is unavailable — set HOME or XDG_CONFIG_HOME")
    })?;
    Ok((auth_dir, message_id, target, slot))
}

#[cfg(test)]
#[allow(clippy::too_many_arguments)]
pub(crate) fn invoke_private_app_tool_with(
    auth_dir: &Path,
    state_dir: &Path,
    message_id: &str,
    target: &crate::remote_cli::RemoteTarget,
    slot: &crate::remote_cli::AgentSlot,
    name: &str,
    args: &Value,
    wake_timeout: u64,
) -> Result<String> {
    let call = parse_private_app_call(name, args)?;
    execute_private_app_call_with(
        auth_dir,
        state_dir,
        message_id,
        target,
        slot,
        call,
        wake_timeout,
    )
}

pub(super) fn execute_private_app_call_with(
    auth_dir: &Path,
    state_dir: &Path,
    message_id: &str,
    target: &crate::remote_cli::RemoteTarget,
    slot: &crate::remote_cli::AgentSlot,
    call: PrivateAppCall,
    wake_timeout: u64,
) -> Result<String> {
    let deadline = Instant::now()
        .checked_add(Duration::from_secs(wake_timeout))
        .ok_or_else(|| Error::rejected("invalid private app wake timeout"))?;
    match call {
        PrivateAppCall::Prepare {
            package_ref,
            url,
            mut install_id,
            mut expected_digest,
            mut expected_generation,
            request_id,
        } => {
            let mut body = Map::new();
            let req_id = if let Some(pkg_ref) = package_ref {
                let (custody, bytes) =
                    crate::local_assignment::reporting::read_private_app_package(
                        state_dir, message_id, &pkg_ref,
                    )?;
                install_id =
                    merge_custody_pin(install_id, custody.install_id.as_deref(), "install_id")?;
                expected_digest = merge_custody_pin(
                    expected_digest,
                    custody.expected_digest.as_deref(),
                    "expected_digest",
                )?;
                expected_generation = merge_custody_pin(
                    expected_generation,
                    custody.expected_generation.as_deref(),
                    "expected_generation",
                )?;
                if (expected_digest.is_some() || expected_generation.is_some())
                    && install_id.is_none()
                {
                    return Err(Error::rejected(
                        "expected_digest and expected_generation require install_id",
                    ));
                }
                let upload = crate::remote_cli::ArtifactUpload {
                    kind: "private-app-zip",
                    title: &custody.file_name,
                    id: None,
                    issue: None,
                    label: None,
                    customer: None,
                    file_name: &custody.file_name,
                    bytes: &bytes,
                };
                let uploaded = crate::remote_cli::upload_artifact_for_slot(
                    auth_dir,
                    target,
                    &upload,
                    wake_timeout,
                    slot,
                    |_| {},
                )?;
                let artifact_id = uploaded
                    .pointer("/file/id")
                    .and_then(Value::as_str)
                    .filter(|id| valid_artifact_id(id))
                    .ok_or_else(|| {
                        Error::unknown(
                            "staged private app artifact receipt was malformed; inspect artifacts before retrying",
                        )
                    })?;
                let uploaded_hex = uploaded
                    .pointer("/file/digest")
                    .and_then(Value::as_str)
                    .ok_or_else(|| {
                        Error::unknown(
                            "staged private app artifact receipt omitted digest; inspect artifacts before retrying",
                        )
                    })?;
                if format!("sha256:{uploaded_hex}") != custody.zip_sha256 {
                    return Err(Error::unknown(
                        "uploaded private app artifact digest did not match staged ZIP; inspect artifacts before retrying",
                    ));
                }
                let req_id = request_id.unwrap_or_else(|| {
                    deterministic_prepare_request_id(
                        "artifact",
                        message_id,
                        &custody.zip_sha256,
                        install_id.as_deref(),
                        expected_digest.as_deref(),
                        expected_generation.as_deref(),
                    )
                });
                body.insert("request_id".into(), json!(req_id));
                body.insert("artifact_id".into(), json!(artifact_id));
                body.insert("zip_sha256".into(), json!(custody.zip_sha256));
                req_id
            } else {
                let url = url.ok_or_else(|| {
                    Error::rejected("private_app_prepare requires package_ref or url")
                })?;
                if (expected_digest.is_some() || expected_generation.is_some())
                    && install_id.is_none()
                {
                    return Err(Error::rejected(
                        "expected_digest and expected_generation require install_id",
                    ));
                }
                let req_id = request_id.unwrap_or_else(|| {
                    deterministic_prepare_request_id(
                        "github",
                        message_id,
                        &url,
                        install_id.as_deref(),
                        expected_digest.as_deref(),
                        expected_generation.as_deref(),
                    )
                });
                body.insert("request_id".into(), json!(req_id));
                body.insert("url".into(), json!(url));
                req_id
            };
            if let Some(install_id) = install_id {
                body.insert("install_id".into(), json!(install_id));
            }
            if let Some(expected_digest) = expected_digest {
                body.insert("expected_digest".into(), json!(expected_digest));
            }
            if let Some(expected_generation) = expected_generation {
                body.insert("expected_generation".into(), json!(expected_generation));
            }
            let mut arguments = Map::new();
            arguments.insert("operation".into(), json!("call"));
            arguments.insert("tool".into(), json!("private_app_review_request"));
            arguments.insert("key".into(), json!(req_id));
            arguments.insert("body".into(), Value::Object(body));
            match crate::remote_cli::call_verb_for_slot(
                auth_dir,
                target,
                "platform_call",
                arguments,
                deadline,
                wake_timeout,
                slot,
                |_| {},
            ) {
                Ok(crate::remote_cli::RemoteAnswer::Ok(val)) => Ok(val.to_string()),
                Ok(crate::remote_cli::RemoteAnswer::Conflict(body)) => {
                    Err(private_app_conflict_error("private_app_prepare", &body))
                }
                Err(Error::OutcomeUnknown(_)) => Err(Error::unknown(format!(
                    "private_app_prepare outcome is uncertain; call private_app_prepare again with exact request_id '{req_id}' before creating a new request"
                ))),
                Err(error) => Err(error),
            }
        }
        PrivateAppCall::Status { id } => {
            let mut arguments = Map::new();
            arguments.insert("operation".into(), json!("call"));
            arguments.insert("tool".into(), json!("private_app_review_status"));
            arguments.insert("key".into(), json!(format!("status-{id}")));
            arguments.insert("body".into(), json!({ "id": id }));
            match crate::remote_cli::call_verb_for_slot(
                auth_dir,
                target,
                "platform_call",
                arguments,
                deadline,
                wake_timeout,
                slot,
                |_| {},
            )? {
                crate::remote_cli::RemoteAnswer::Ok(val) => Ok(val.to_string()),
                crate::remote_cli::RemoteAnswer::Conflict(body) => {
                    Err(private_app_conflict_error("private_app_status", &body))
                }
            }
        }
        PrivateAppCall::Reconcile { id } => {
            let mut arguments = Map::new();
            arguments.insert("operation".into(), json!("call"));
            arguments.insert("tool".into(), json!("private_app_review_reconcile"));
            arguments.insert("key".into(), json!(format!("reconcile-{id}")));
            arguments.insert("body".into(), json!({ "id": id }));
            match crate::remote_cli::call_verb_for_slot(
                auth_dir,
                target,
                "platform_call",
                arguments,
                deadline,
                wake_timeout,
                slot,
                |_| {},
            )? {
                crate::remote_cli::RemoteAnswer::Ok(val) => Ok(val.to_string()),
                crate::remote_cli::RemoteAnswer::Conflict(body) => {
                    Err(private_app_conflict_error("private_app_reconcile", &body))
                }
            }
        }
        PrivateAppCall::Apply {
            id,
            digest,
            zip_sha256,
        } => {
            let mut arguments = Map::new();
            arguments.insert("operation".into(), json!("call"));
            arguments.insert("tool".into(), json!("private_app_review_apply"));
            arguments.insert("key".into(), json!(format!("apply-{id}")));
            arguments.insert(
                "body".into(),
                json!({
                    "id": id,
                    "digest": digest,
                    "zip_sha256": zip_sha256,
                }),
            );
            match crate::remote_cli::call_verb_for_slot(
                auth_dir,
                target,
                "platform_call",
                arguments,
                deadline,
                wake_timeout,
                slot,
                |_| {},
            ) {
                Ok(crate::remote_cli::RemoteAnswer::Ok(val)) => Ok(val.to_string()),
                Ok(crate::remote_cli::RemoteAnswer::Conflict(body)) => {
                    Err(private_app_conflict_error("private_app_apply", &body))
                }
                Err(Error::OutcomeUnknown(_)) => Err(Error::unknown(format!(
                    "private_app_apply outcome is uncertain; call private_app_reconcile with id '{id}' before retrying"
                ))),
                Err(error) => Err(error),
            }
        }
    }
}
