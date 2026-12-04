//! Hosted artifact and template uploads, and document lifecycle replies.

use std::io::Read;
use std::path::Path;
use std::time::{Duration, Instant};

use base64::Engine;
use serde_json::{json, Map, Value};
use sha2::{Digest, Sha256};

use super::call::{authorize, call_verb_until_retry};
use super::http::request_timeout;
use super::protocol::{Surface, AUTH_TIMEOUT, CALL_TIMEOUT, CLI_VERSION, MAX_BODY};
use super::reply::{
    board_gate_refused, classify, explicit_mutation_uncertainty, refusal_error, refusal_fields,
    worker_waking, Verdict,
};
use super::session::{renewed_credential, Credential};
use super::{
    actor_credential, agent_credential, reject, AgentSlot, ArtifactUpload, RemoteAnswer,
    RemoteTarget, TemplateUpload, CREDENTIAL_REJECTED,
};
use crate::error::{Error, Result};
use crate::remote_auth::auth_dir;

/// CAD-2286: stable code for a workspace whose document lifecycle cannot be
/// used — the tenant predates it, the flag is off, or an older relay refuses
/// the verb. Only `document_types` decides it ([`document_lifecycle_unavailable`]).
pub const DOCUMENT_LIFECYCLE_UNAVAILABLE: &str = "document_lifecycle_unavailable";

/// CAD-2286: the `document_types` answers that mean "this workspace has no
/// document lifecycle", never "remote unavailable, retry later":
///
/// - `501` — a tenant without the verb (`not_implemented`);
/// - `404 not_found` — the tenant's flag is off; it answers that before it
///   reads any argument;
/// - `400 invalid_request`/`unknown_verb` — a relay older than the verb.
///   `document_types` takes no arguments, so the refusal can only be the
///   name, as [`tenant_cannot_serve`] reasons.
///
/// Every other verb, `document_submit` included, keeps its own answer: a 404
/// on submit is a missing file, not a missing lifecycle.
pub(super) fn document_lifecycle_unavailable(
    verb: &str,
    status: u16,
    body: Option<&Value>,
) -> Option<Error> {
    if verb != "document_types" {
        return None;
    }
    let state = body.and_then(|b| b["state"].as_str()).unwrap_or_default();
    if matches!(state, "waking" | "wake_failed") {
        return None;
    }
    let code = refusal_fields(body).0;
    let cause = match (status, code) {
        (501, _) | (400, Some("invalid_request" | "unknown_verb")) => {
            "the workspace's server is older than this command"
        }
        (404, Some("not_found")) => "document review is turned off on this workspace",
        _ => return None,
    };
    Some(Error::invalid(
        DOCUMENT_LIFECYCLE_UNAVAILABLE,
        format!(
            "document lifecycle is not available on this workspace (HTTP {status}{}): \
             {cause}. Nothing was read",
            code.map_or(String::new(), |c| format!(", {c}"))
        ),
    ))
}

/// CAD-2286: a `document_submit` 2xx is a receipt only in the shape of the
/// tenant's `documentSubmitView` (`apps/api/src/tenant-board/document-store.ts`):
/// a lifecycle stage (`DOCUMENT_STAGES` in `document-lifecycle.ts`), the type,
/// whether that type is confirmed, and the baseline object for an unconfirmed
/// one. The answer carries no id to correlate, so the shape is the proof; any
/// other body may follow a recorded submit and is an unknown outcome.
pub(super) fn document_submit_receipt(reply: &Value) -> bool {
    matches!(
        reply.get("stage").and_then(Value::as_str),
        Some("draft" | "in_review" | "approved" | "delivered" | "archived")
    ) && reply.get("type").is_some_and(Value::is_string)
        && reply.get("typeConfirmed").is_some_and(Value::is_boolean)
        && reply.get("baseline").is_none_or(Value::is_object)
}

/// CAD-2286: the tenant's `document_submit` refusals
/// (`DOCUMENT_SUBMIT_STATUS` in `apps/api/src/tenant-board/cli.ts`), each a
/// typed error carrying its code. Without this, the generic decoder drops a
/// 403 code as an access denial. A 501 is a server that predates the submit
/// (the release order is named, as for the ticket-message verbs); no other
/// 5xx is mapped: an unmapped store code answers 500 `internal`, after a
/// possible write, so it stays unknown.
pub(super) fn document_submit_refusal(
    verb: &str,
    status: u16,
    body: Option<&Value>,
) -> Option<Error> {
    if verb != "document_submit" {
        return None;
    }
    if status == 501 {
        return Some(Error::invalid(
            "not_implemented",
            artifact_tenant_too_old("artifact submit", status, "submitted"),
        ));
    }
    let (code, why): (&'static str, &str) = match (status, refusal_fields(body).0?) {
        (404, "not_found") => (
            "not_found",
            "no such file that you can see on this workspace",
        ),
        (403, "not_creator") => ("not_creator", "only the file's creator can submit it"),
        (400, "unlabelled") => (
            "unlabelled",
            "give the file a document type label before submitting it",
        ),
        (409, "already_shared") => (
            "already_shared",
            "this version is already shared; save a new version to submit it for review",
        ),
        (409, "document_archived") => ("document_archived", "this document is archived"),
        _ => return None,
    };
    Some(Error::invalid(
        code,
        format!("{why} ({code}, HTTP {status}). Nothing was submitted"),
    ))
}

/// AOS-346: one `POST /__platform/artifacts/upload`, the wiki upload's shape on
/// the CLI surface: the bearer, a fresh `cli.write` envelope, then one multipart
/// body. `request_id` is fixed for the command, so a wake retry cannot add a
/// second version.
fn artifact_upload_once(
    target: &RemoteTarget,
    cred: &Credential,
    upload: &ArtifactUpload,
    request_id: &str,
    deadline: Instant,
) -> Result<(u16, Option<u64>, Option<Value>)> {
    let envelope = authorize(
        target,
        cred,
        Surface::Cli,
        "",
        &["cli.write"],
        request_timeout(deadline, AUTH_TIMEOUT)?,
    )?;
    let mut random = [0u8; 16];
    getrandom::fill(&mut random).map_err(|_| reject("unable to create upload boundary"))?;
    let boundary = base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(random);
    let mut fields = vec![
        ("version", CLI_VERSION),
        ("kind", upload.kind),
        ("request_id", request_id),
    ];
    if !upload.title.is_empty() {
        fields.push(("title", upload.title));
    }
    for (name, value) in [
        ("id", upload.id),
        ("issue", upload.issue),
        ("label", upload.label),
        ("customer", upload.customer),
    ] {
        if let Some(value) = value {
            fields.push((name, value));
        }
    }
    let body =
        crate::wiki::upload::build_multipart(&boundary, &fields, upload.file_name, upload.bytes);
    let builder = ureq::Agent::config_builder()
        .timeout_global(Some(request_timeout(deadline, CALL_TIMEOUT)?))
        .http_status_as_error(false)
        .max_redirects(0)
        .proxy(None);
    let response = crate::issuer_transport::agent(builder)
        .post(format!("{}/__platform/artifacts/upload", target.endpoint))
        .header("Authorization", format!("Bearer {}", cred.access_token))
        .header("X-Cadence-Cli-Envelope", envelope.as_str())
        .header(
            "Content-Type",
            format!("multipart/form-data; boundary={boundary}"),
        )
        .send(&body[..])
        .map_err(|_| artifact_outcome_unknown())?;
    let status = response.status().as_u16();
    let retry_after = response
        .headers()
        .get("retry-after")
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.parse::<u64>().ok());
    let mut bytes = Vec::new();
    response
        .into_body()
        .as_reader()
        .take(MAX_BODY + 1)
        .read_to_end(&mut bytes)
        .map_err(|_| artifact_outcome_unknown())?;
    if bytes.len() as u64 > MAX_BODY {
        return Err(artifact_outcome_unknown());
    }
    Ok((status, retry_after, serde_json::from_slice(&bytes).ok()))
}

/// AOS-346 `artifact put`: hand one local file to a hosted workspace. A tenant
/// that predates the route is named as such, never reported as an outage.
pub fn upload_artifact(
    target: &RemoteTarget,
    upload: &ArtifactUpload,
    wake_timeout: u64,
    note: impl Fn(&str),
) -> Result<Value> {
    let dir = auth_dir(None).map_err(|_| {
        reject("remote credential directory is unavailable — set HOME or XDG_CONFIG_HOME")
    })?;
    let agent = agent_credential::bound_session();
    upload_artifact_in(&dir, target, upload, wake_timeout, agent.as_deref(), note)
}

#[doc(hidden)]
pub fn upload_artifact_for_slot(
    dir: &Path,
    target: &RemoteTarget,
    upload: &ArtifactUpload,
    wake_timeout: u64,
    agent: &AgentSlot,
    note: impl Fn(&str),
) -> Result<Value> {
    upload_artifact_in(dir, target, upload, wake_timeout, Some(agent), note)
}

/// Upload with an explicit credential directory, as in `upload_file_in`.
pub(super) fn upload_artifact_in(
    dir: &Path,
    target: &RemoteTarget,
    upload: &ArtifactUpload,
    wake_timeout: u64,
    agent: Option<&AgentSlot>,
    note: impl Fn(&str),
) -> Result<Value> {
    let deadline = Instant::now()
        .checked_add(Duration::from_secs(wake_timeout))
        .ok_or_else(|| reject("invalid wake timeout"))?;
    let waking = || {
        Error::busy_coded(
            "waking",
            format!(
                "org '{}' is still waking after {}s — retry, or pass a larger --wake-timeout",
                target.org, wake_timeout
            ),
        )
    };
    // The tenant keys private ZIP custody to the same principal that requests
    // its review. A human-staged ZIP is not readable by their agent.
    let custody_agent = if (upload.kind == "private-app-zip" && agent.is_some())
        || agent.is_some_and(|s| s.require_agent)
    {
        Some(
            agent_credential::applies(agent, target, Surface::Cli, "artifact_put")
                .ok_or_else(agent_credential::platform_agent_required)?,
        )
    } else {
        None
    };
    let mut random = [0u8; 16];
    getrandom::fill(&mut random).map_err(|_| reject("unable to create a request id"))?;
    let request_id = base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(random);
    let managed_pane = agent.is_some();
    let mut reissued_actor = false;
    loop {
        request_timeout(deadline, AUTH_TIMEOUT).map_err(|_| waking())?;
        let (cred, actor_source) = match custody_agent {
            Some(slot) => (
                agent_credential::bearer(slot, target, dir, deadline, &note, false)?
                    .map(|(credential, _)| credential)
                    .ok_or_else(agent_credential::platform_agent_required)?,
                None,
            ),
            None if managed_pane => (renewed_credential(dir, target, deadline)?, None),
            None => {
                let (c, src) = actor_credential::bearer_for(
                    target,
                    dir,
                    deadline,
                    Surface::Cli,
                    "artifact_put",
                    None,
                )?;
                (c, Some(src))
            }
        };
        if !cred.capabilities.is_empty() && !cred.capabilities.iter().any(|c| c == "cli.write") {
            return Err(reject(
                "artifact put needs the cli.write capability, which this remote login \
                 lacks — nothing was sent",
            ));
        }
        let (status, retry_after, body) =
            artifact_upload_once(target, &cred, upload, &request_id, deadline)?;
        if status == 401
            && !reissued_actor
            && actor_source.as_ref().is_some_and(|src| src.is_cached())
        {
            if let Some(src) = actor_source {
                src.invalidate_cached();
            }
            reissued_actor = true;
            continue;
        }
        if explicit_mutation_uncertainty(body.as_ref()).is_some() {
            return Err(artifact_outcome_unknown());
        }
        if status == 501 || (status == 404 && body.is_none()) {
            return Err(reject(artifact_tenant_too_old(
                "artifact put",
                status,
                "stored",
            )));
        }
        // A board gate or the documented waking response is pre-forward.
        // Other 5xx replies may hide a committed upload; the native CLI
        // tracker's refusal codes do not prove anything for this endpoint.
        let pre_forward = board_gate_refused(body.as_ref()) || worker_waking(status, body.as_ref());
        if status >= 500 && !pre_forward {
            return Err(artifact_outcome_unknown());
        }
        if !(200..300).contains(&status) && status != 503 {
            return Err(artifact_refusal(status, body.as_ref()));
        }
        match classify(status, retry_after, body) {
            Verdict::Done(Ok(answer)) => {
                // Reject a foreign receipt before hashing the uploaded bytes.
                if upload
                    .id
                    .is_some_and(|id| answer["file"]["id"].as_str() != Some(id))
                {
                    return Err(artifact_outcome_unknown());
                }
                return artifact_receipt(answer, upload.bytes);
            }
            Verdict::Done(Err(_)) if (200..300).contains(&status) => {
                return Err(artifact_outcome_unknown());
            }
            Verdict::Done(Err(error)) => return Err(error),
            Verdict::Conflict(_) => return Err(reject("remote upload conflicted")),
            Verdict::Waking(wait) => {
                let remaining = deadline
                    .checked_duration_since(Instant::now())
                    .filter(|remaining| !remaining.is_zero())
                    .ok_or_else(waking)?;
                if wait >= remaining {
                    return Err(waking());
                }
                note(&format!("waking {}… ({}s)", target.org, wait.as_secs()));
                std::thread::sleep(wait);
            }
        }
    }
}

fn artifact_outcome_unknown() -> Error {
    Error::unknown(
        "the upload may or may not have been recorded — check `artifact find` before \
         repeating it, because a repeat can add a version",
    )
}

/// A success must name a usable version and the digest of the sent bytes.
pub(super) fn artifact_receipt(answer: Value, bytes: &[u8]) -> Result<Value> {
    let file = &answer["file"];
    if !file["id"].as_str().is_some_and(crate::store::artifact_id)
        || !file["version"].as_u64().is_some_and(|version| version > 0)
    {
        return Err(artifact_outcome_unknown());
    }
    let digest = file["digest"]
        .as_str()
        .filter(|digest| digest.len() == 64)
        .ok_or_else(artifact_outcome_unknown)?;
    let hex = b"0123456789abcdef";
    if !Sha256::digest(bytes)
        .iter()
        .zip(digest.as_bytes().as_chunks::<2>().0.iter())
        .all(|(byte, pair)| {
            pair[0] == hex[(byte >> 4) as usize] && pair[1] == hex[(byte & 0x0f) as usize]
        })
    {
        return Err(artifact_outcome_unknown());
    }
    Ok(answer)
}

/// The store's refusals carry a safe code and message of its own; anything else
/// goes through the shared decoder, which never echoes a raw body.
pub(super) fn artifact_refusal(status: u16, body: Option<&Value>) -> Error {
    const STORE_CODES: &[&str] = &[
        "invalid_request",
        "not_found",
        "conflict",
        "payload_too_large",
    ];
    let error = body.and_then(|b| b.get("error"));
    let code = error.and_then(|e| e["code"].as_str());
    let message = error.and_then(|e| e["message"].as_str());
    match (code, message) {
        (Some(code), Some(message)) if STORE_CODES.contains(&code) => {
            let message: String = message.chars().take(300).collect();
            let message = message.trim_end_matches('.');
            reject(format!(
                "artifact put refused ({code}): {message}. Nothing was stored"
            ))
        }
        _ => refusal_error(status, body),
    }
}

/// Deploy order is the tenant first, then this client. The fallback is a named
/// refusal, so a mismatch never reads as an outage or an empty result.
pub fn artifact_tenant_too_old(verb: &str, status: u16, nothing: &str) -> String {
    format!(
        "this workspace's server does not serve `{verb}` yet (HTTP {status}): update the \
         tenant server first, then this Cadence client. Nothing was {nothing}"
    )
}

fn template_upload_once(
    target: &RemoteTarget,
    cred: &Credential,
    upload: &TemplateUpload,
    req_id: &str,
    dl: Instant,
) -> Result<(u16, Option<u64>, Option<Value>)> {
    let to = request_timeout(dl, AUTH_TIMEOUT)?;
    let env = authorize(target, cred, Surface::Cli, "", &["cli.write"], to)?;
    let mut rand = [0u8; 16];
    getrandom::fill(&mut rand).map_err(|_| reject("unable to create upload boundary"))?;
    let bnd = base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(rand);
    let flds = [
        ("version", CLI_VERSION),
        ("media_type", upload.media_type),
        ("request_id", req_id),
    ];
    let body = crate::wiki::upload::build_multipart(&bnd, &flds, upload.file_name, upload.bytes);
    let cfg = ureq::Agent::config_builder()
        .timeout_global(Some(request_timeout(dl, CALL_TIMEOUT)?))
        .http_status_as_error(false)
        .max_redirects(0)
        .proxy(None);
    let resp = crate::issuer_transport::agent(cfg)
        .post(format!("{}/__platform/templates/upload", target.endpoint))
        .header("Authorization", format!("Bearer {}", cred.access_token))
        .header("X-Cadence-Cli-Envelope", env.as_str())
        .header(
            "Content-Type",
            format!("multipart/form-data; boundary={bnd}"),
        )
        .send(&body[..])
        .map_err(|_| template_upload_outcome_unknown())?;
    let status = resp.status().as_u16();
    let ra = resp
        .headers()
        .get("retry-after")
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.parse::<u64>().ok());
    let mut bytes = Vec::new();
    resp.into_body()
        .as_reader()
        .take(MAX_BODY + 1)
        .read_to_end(&mut bytes)
        .map_err(|_| template_upload_outcome_unknown())?;
    if bytes.len() as u64 > MAX_BODY {
        return Err(template_upload_outcome_unknown());
    }
    Ok((status, ra, serde_json::from_slice(&bytes).ok()))
}

/// CAD-2316 / AOS-481: upload a local HTML template or intake DOCX to a hosted workspace.
pub fn upload_template(
    target: &RemoteTarget,
    upload: &TemplateUpload,
    wake_timeout: u64,
    note: impl Fn(&str),
) -> Result<Value> {
    let dir = auth_dir(None).map_err(|_| {
        reject("remote credential directory is unavailable — set HOME or XDG_CONFIG_HOME")
    })?;
    let agent = agent_credential::bound_session();
    upload_template_in(&dir, target, upload, wake_timeout, agent.as_deref(), note)
}

pub(super) fn upload_template_in(
    dir: &Path,
    target: &RemoteTarget,
    upload: &TemplateUpload,
    wake_timeout: u64,
    agent: Option<&AgentSlot>,
    note: impl Fn(&str),
) -> Result<Value> {
    let deadline = Instant::now()
        .checked_add(Duration::from_secs(wake_timeout))
        .ok_or_else(|| reject("invalid wake timeout"))?;
    let waking = || {
        Error::busy_coded(
            "waking",
            format!(
                "org '{}' is still waking after {}s — retry, or pass a larger --wake-timeout",
                target.org, wake_timeout
            ),
        )
    };
    let mut random = [0u8; 16];
    getrandom::fill(&mut random).map_err(|_| reject("unable to create a request id"))?;
    let request_id = base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(random);
    let managed_pane = agent.is_some();
    let require_agent = agent.is_some_and(|s| s.require_agent);
    let mut on_agent = agent_credential::applies(agent, target, Surface::Cli, "template_upload");
    if require_agent && on_agent.is_none() {
        return Err(agent_credential::platform_agent_required());
    }
    let mut reissued = false;
    loop {
        request_timeout(deadline, AUTH_TIMEOUT).map_err(|_| waking())?;
        let agent_pair = match on_agent {
            Some(slot) => {
                match agent_credential::bearer(slot, target, dir, deadline, &note, !require_agent)?
                {
                    Some(pair) => Some(pair),
                    None if require_agent => {
                        return Err(agent_credential::platform_agent_required());
                    }
                    None => None,
                }
            }
            None => None,
        };
        let using_agent = agent_pair.is_some();
        let from_agent_cache = agent_pair
            .as_ref()
            .is_some_and(|(_, src)| matches!(src, agent_credential::Source::Cached));
        let (cred, actor_source) = match agent_pair {
            Some((c, _)) => (c, None),
            None if managed_pane => (renewed_credential(dir, target, deadline)?, None),
            None => {
                let (c, src) = actor_credential::bearer_for(
                    target,
                    dir,
                    deadline,
                    Surface::Cli,
                    "template_upload",
                    None,
                )?;
                (c, Some(src))
            }
        };
        let from_cache =
            from_agent_cache || actor_source.as_ref().is_some_and(|src| src.is_cached());
        if !cred.capabilities.is_empty() && !cred.capabilities.iter().any(|c| c == "cli.write") {
            return Err(reject(
                "template upload needs the cli.write capability, which this remote login lacks — nothing was sent",
            ));
        }
        if Instant::now() >= deadline {
            return Err(waking());
        }
        let answered = template_upload_once(target, &cred, upload, &request_id, deadline);
        let hr = agent_credential::HUMAN_SESSION_REQUIRED;
        let refused_agent = using_agent
            && on_agent.is_some()
            && match &answered {
                Err(e) => e.code() == Some(hr),
                Ok((403, _, b)) => refusal_fields(b.as_ref()).0 == Some(hr),
                _ => false,
            };
        if refused_agent {
            if require_agent {
                return Err(Error::invalid(
                    agent_credential::HUMAN_SESSION_REQUIRED,
                    "This platform action requires a person. The member login was not used for the action.",
                ));
            }
            if let Some(slot) = on_agent.take() {
                slot.keep_login(&note, "this workspace has not been updated to accept it");
            }
            continue;
        }
        let rej_cache = (using_agent || actor_source.as_ref().is_some_and(|src| src.is_cached()))
            && from_cache
            && !reissued
            && match &answered {
                Ok((401, ..)) => true,
                Err(e) => e.code() == Some(CREDENTIAL_REJECTED),
                _ => false,
            };
        if rej_cache {
            if let Some(slot) = on_agent {
                slot.invalidate();
            }
            if let Some(src) = actor_source {
                src.invalidate_cached();
            }
            reissued = true;
            continue;
        }
        let (status, retry_after, body) = answered?;
        if explicit_mutation_uncertainty(body.as_ref()).is_some() {
            return Err(template_upload_outcome_unknown());
        }
        if status == 501 || (status == 404 && body.is_none()) {
            let msg = template_tenant_too_old("template upload", status, "stored");
            return Err(Error::invalid("not_implemented", msg));
        }
        if let Some(err) = template_store_refusal("template_upload", status, body.as_ref()) {
            return Err(err);
        }
        let pre_fwd = board_gate_refused(body.as_ref()) || worker_waking(status, body.as_ref());
        if status >= 500 && !pre_fwd {
            return Err(template_upload_outcome_unknown());
        }
        if !(200..300).contains(&status) && status != 503 {
            return Err(refusal_error(status, body.as_ref()));
        }
        match classify(status, retry_after, body) {
            Verdict::Done(Ok(ans)) => {
                return template_upload_receipt(ans, &request_id, upload.bytes);
            }
            Verdict::Done(Err(_)) if (200..300).contains(&status) => {
                return Err(template_upload_outcome_unknown());
            }
            Verdict::Done(Err(e)) => return Err(e),
            Verdict::Conflict(_) => return Err(reject("remote template upload conflicted")),
            Verdict::Waking(wait) => {
                let rem = deadline
                    .checked_duration_since(Instant::now())
                    .filter(|r| !r.is_zero())
                    .ok_or_else(waking)?;
                if wait >= rem {
                    return Err(waking());
                }
                note(&format!("waking {}… ({}s)", target.org, wait.as_secs()));
                std::thread::sleep(wait);
            }
        }
    }
}

fn template_upload_outcome_unknown() -> Error {
    Error::unknown(
        "the template source upload may or may not have been recorded — retry the command only after checking `template list` or `template show`",
    )
}

fn template_upload_receipt(answer: Value, req_id: &str, bytes: &[u8]) -> Result<Value> {
    let blob = &answer["blob"];
    let dig = blob["sha256"].as_str().unwrap_or("");
    let ok = answer.get("request_id").and_then(Value::as_str) == Some(req_id)
        && blob["blob_key"].as_str().is_some_and(|k| !k.is_empty())
        && blob["byte_length"].as_u64() == Some(bytes.len() as u64)
        && dig.len() == 64
        && crate::business_templates::sha256_hex(bytes).eq_ignore_ascii_case(dig);
    if !ok {
        return Err(template_upload_outcome_unknown());
    }
    Ok(answer)
}

pub fn template_tenant_too_old(verb: &str, status: u16, nothing: &str) -> String {
    format!(
        "this workspace's server does not serve `{verb}` yet (HTTP {status}; requires AOS-481): update the tenant server first, then use this Cadence client. Nothing was {nothing}"
    )
}

pub(super) fn is_template_or_document_verb(verb: &str) -> bool {
    const VERBS: &str = "template_upload template_list template_show template_blob_read template_create template_revise template_sample template_intake template_approve document_create document_show document_export";
    VERBS.split_ascii_whitespace().any(|v| v == verb)
}

pub(super) fn template_store_refusal(
    verb: &str,
    status: u16,
    body: Option<&Value>,
) -> Option<Error> {
    const CODES: &str = "invalid_request not_found conflict docx_executable_unsupported owner_required template_not_approved already_approved digest_mismatch export_required payload_too_large pdf_too_large pdf_renderer_unavailable pdf_render_failed";
    if !is_template_or_document_verb(verb) {
        return None;
    }
    let err = body?.get("error")?;
    let (raw_code, msg) = (err.get("code")?.as_str()?, err.get("message")?.as_str()?);
    let code = CODES.split_ascii_whitespace().find(|&c| c == raw_code)?;
    let pdf_err = matches!(code, "pdf_renderer_unavailable" | "pdf_render_failed")
        && matches!(verb, "template_sample" | "document_export")
        && (500..=599).contains(&status);
    if !(400..=422).contains(&status) && !pdf_err {
        return None;
    }
    let bounded: String = msg.chars().take(300).collect();
    Some(Error::invalid(
        code,
        format!("{verb} refused ({code}): {}", bounded.trim_end_matches('.')),
    ))
}

fn jstr<'a>(v: &'a Value, k: &str) -> Option<&'a str> {
    v.get(k).and_then(Value::as_str)
}

pub(super) fn template_receipt_correlates(
    verb: &str,
    reply: &Value,
    args: &Map<String, Value>,
) -> bool {
    let name_arg = args.get("name").and_then(Value::as_str);
    match verb {
        "template_create" | "template_revise" => {
            reply.pointer("/template/name").and_then(Value::as_str) == name_arg
                && reply
                    .pointer("/template/version")
                    .and_then(Value::as_u64)
                    .is_some_and(|v| v > 0)
        }
        "template_approve" => {
            reply.pointer("/template/name").and_then(Value::as_str) == name_arg
                && reply.pointer("/template/version").and_then(Value::as_u64)
                    == args.get("version").and_then(Value::as_u64)
                && reply.pointer("/template/status").and_then(Value::as_str) == Some("approved")
        }
        "document_create" => {
            jstr(reply, "id").is_some_and(|id| !id.is_empty())
                && jstr(reply, "template_name").or_else(|| jstr(reply, "template"))
                    == args.get("template").and_then(Value::as_str)
        }
        "document_export" => jstr(reply, "id") == args.get("id").and_then(Value::as_str),
        _ => true,
    }
}

/// CAD-2286: `artifact submit <id>` on a hosted org. It asks `document_types`
/// first, so an unavailable lifecycle is named as such
/// ([`document_lifecycle_unavailable`]) and a 404 from the submit itself can
/// only mean the file. Both calls ride a managed session's agent credential.
///
/// The probe and the submit are two calls, so the lifecycle can be turned off
/// between them. The submit then answers 404 `not_found` and is reported as no
/// such file; nothing was submitted, and running the command again names the
/// unavailable lifecycle. The window is one round trip, so it is accepted
/// rather than closed.
pub fn submit_document(
    target: &RemoteTarget,
    id: &str,
    deadline: Instant,
    wake_timeout: u64,
    note: impl Fn(&str),
) -> Result<Value> {
    let dir = auth_dir(None).map_err(|_| {
        reject("remote credential directory is unavailable — set HOME or XDG_CONFIG_HOME")
    })?;
    let session = agent_credential::bound_session();
    submit_document_in(
        target,
        id,
        deadline,
        wake_timeout,
        &dir,
        session.as_deref(),
        note,
        std::thread::sleep,
    )
}

/// [`submit_document`] with the credential dir, the managed session and the
/// sleep injectable, so a test drives the real order.
#[allow(clippy::too_many_arguments)]
pub(super) fn submit_document_in(
    target: &RemoteTarget,
    id: &str,
    deadline: Instant,
    wake_timeout: u64,
    dir: &Path,
    agent: Option<&AgentSlot>,
    note: impl Fn(&str),
    sleep: impl Fn(Duration),
) -> Result<Value> {
    let call = |verb: &str, arguments: Map<String, Value>| {
        call_verb_until_retry(
            target,
            verb,
            arguments,
            deadline,
            wake_timeout,
            dir,
            true,
            agent,
            &note,
            &sleep,
        )
    };
    // The probe decides availability only; its body is not read. What proves
    // the submit is the submit's own receipt (`document_submit_receipt`).
    if let RemoteAnswer::Conflict(_) = call("document_types", Map::new())? {
        return Err(reject(
            "remote read answered a conflict; nothing was submitted",
        ));
    }
    let mut arguments = Map::new();
    arguments.insert("id".into(), json!(id));
    match call("document_submit", arguments)? {
        RemoteAnswer::Ok(body) => Ok(body),
        RemoteAnswer::Conflict(_) => Err(reject(
            "remote submit answered a conflict; nothing was submitted",
        )),
    }
}
