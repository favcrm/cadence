use std::io::Read;
use std::path::Path;

use serde_json::{json, Value};
use tiny_http::{Header, Request, Response, StatusCode};

use super::super::operator;
use super::super::serve::{err_response, json_response};
use super::super::ServeOpts;
use super::http::{coded_response, write_err, HttpResp};
use crate::adapter::registry;
use crate::client;
use crate::error::Error;
use crate::issue::Pm;

pub(crate) fn health_supports_model_defaults(health: &Value) -> bool {
    health["capabilities"].as_array().is_some_and(|caps| {
        caps.iter()
            .any(|cap| cap.as_str() == Some(registry::MODEL_DEFAULTS_CAPABILITY))
    })
}

pub(crate) fn daemon_unavailable(err: &Error) -> bool {
    err.to_string().starts_with("Daemon is not reachable")
}

/// Health capability is the compatibility gate. An older daemon stays
/// reachable and answers `health` without `model_defaults`.
pub(crate) fn require_model_defaults(state_dir: &Path) -> std::result::Result<(), HttpResp> {
    match client::rpc(state_dir, "health", json!({})) {
        Err(err) => Err(coded_response(
            503,
            "daemon_unavailable",
            &err.to_string(),
            None,
        )),
        Ok(health) => {
            if health_supports_model_defaults(&health) {
                Ok(())
            } else {
                Err(coded_response(
                    501,
                    "unsupported_daemon",
                    "this daemon does not support model defaults",
                    None,
                ))
            }
        }
    }
}

pub(crate) fn settings_rpc_error(err: Error) -> HttpResp {
    if err.kind() == "unknown" {
        return coded_response(409, "outcome_unknown", &err.to_string(), None);
    }
    if daemon_unavailable(&err) {
        return coded_response(503, "daemon_unavailable", &err.to_string(), None);
    }
    if err.kind() == "conflict" {
        return coded_response(409, "revision_conflict", &err.to_string(), err.revision());
    }
    if err.kind() == "internal" {
        return err_response(500, &err.to_string());
    }
    let code = err.code().unwrap_or("invalid_request");
    coded_response(400, code, &err.to_string(), err.revision())
}

pub(crate) fn model_defaults_get(state_dir: &Path, read_only: bool) -> HttpResp {
    if let Err(resp) = require_model_defaults(state_dir) {
        return resp;
    }
    match client::rpc(state_dir, "model_defaults_get", json!({})) {
        Ok(mut snapshot) => {
            if let Some(obj) = snapshot.as_object_mut() {
                obj.insert("read_only".to_string(), json!(read_only));
            }
            json_response(snapshot)
        }
        Err(err) => settings_rpc_error(err),
    }
}

pub(crate) fn read_settings_body(request: &mut Request) -> std::result::Result<Vec<u8>, HttpResp> {
    let cap = crate::model_defaults::MAX_HTTP_BODY_BYTES as u64;
    let mut buf = Vec::new();
    let mut limited = request.as_reader().take(cap + 1);
    if let Err(e) = limited.read_to_end(&mut buf) {
        return Err(coded_response(
            400,
            "invalid_request",
            &format!("body read failed: {e}"),
            None,
        ));
    }
    if buf.len() as u64 > cap {
        return Err(coded_response(
            400,
            "invalid_request",
            &format!("settings body exceeds {cap} bytes"),
            None,
        ));
    }
    Ok(buf)
}

pub(crate) fn agent_settings_get(state_dir: &Path, read_only: bool) -> HttpResp {
    match client::rpc(state_dir, "agent_settings_get", json!({})) {
        Ok(mut snapshot) => {
            if let Some(obj) = snapshot.as_object_mut() {
                obj.insert("read_only".to_string(), json!(read_only));
            }
            json_response(snapshot)
        }
        Err(err) => settings_rpc_error(err),
    }
}

fn agent_settings_body(request: &mut Request) -> std::result::Result<Value, HttpResp> {
    const CAP: u64 = 256 * 1024;
    let mut buf = Vec::new();
    let mut limited = request.as_reader().take(CAP + 1);
    if let Err(e) = limited.read_to_end(&mut buf) {
        return Err(coded_response(
            400,
            "invalid_request",
            &format!("body read failed: {e}"),
            None,
        ));
    }
    if buf.len() as u64 > CAP {
        return Err(coded_response(
            400,
            "invalid_request",
            "settings body exceeds 256 KiB",
            None,
        ));
    }
    let text = std::str::from_utf8(&buf).map_err(|_| {
        coded_response(
            400,
            "invalid_request",
            "settings body must be UTF-8 JSON",
            None,
        )
    })?;
    serde_json::from_str(text).map_err(|_| {
        coded_response(
            400,
            "invalid_request",
            "settings body must be a JSON object",
            None,
        )
    })
}

fn agent_settings_error(err: Error) -> HttpResp {
    if err.kind() == "conflict" {
        let message = err.to_string();
        let revision = message
            .split_once("settings revision is ")
            .map(|(_, token)| token.trim().to_string());
        let body = serde_json::to_vec_pretty(&json!({
            "error": message,
            "code": "revision_conflict",
            "revision": revision,
        }))
        .unwrap_or_default();
        let mut resp = Response::from_data(body).with_status_code(StatusCode(409));
        resp.add_header(Header::from_bytes("Content-Type", "application/json").unwrap());
        return resp;
    }
    settings_rpc_error(err)
}

/// The daemon method one settings subpath relays. The path is parsed by the
/// endpoint table; this is the only place the four operations are named.
pub(super) fn agent_settings_rpc(op: Option<&str>) -> &'static str {
    match op {
        Some("catalog") => "agent_settings_catalog",
        Some("sync") => "agent_settings_sync",
        Some("preview") => "agent_settings_preview",
        _ => "agent_settings_set",
    }
}

pub(crate) fn agent_settings_post(
    request: &mut Request,
    state_dir: &Path,
    op: Option<&'static str>,
) -> HttpResp {
    let body = match agent_settings_body(request) {
        Ok(body) => body,
        Err(resp) => return resp,
    };
    let (method, params) = if op == Some("catalog") {
        (
            "agent_settings_catalog",
            json!({"provider": body.get("provider").cloned().unwrap_or(Value::Null)}),
        )
    } else if op == Some("sync") {
        (
            "agent_settings_sync",
            json!({
                "expected_revision": body.get("expected_revision").cloned().unwrap_or(Value::Null),
                "profile": body.get("profile").cloned().unwrap_or(Value::Null),
            }),
        )
    } else if op == Some("preview") {
        (
            "agent_settings_preview",
            json!({
                "expected_revision": body.get("expected_revision").cloned().unwrap_or(Value::Null),
                "profile": body.get("profile").cloned().unwrap_or(Value::Null),
                "harness": body.get("harness").cloned().unwrap_or(Value::Null),
            }),
        )
    } else {
        (
            agent_settings_rpc(op),
            json!({
                "expected_revision": body.get("expected_revision").cloned().unwrap_or(Value::Null),
                "config": body.get("config").cloned().unwrap_or(Value::Null),
            }),
        )
    };
    match client::rpc(state_dir, method, params) {
        Ok(mut snapshot) => {
            if method == "agent_settings_set" {
                if let Some(obj) = snapshot.as_object_mut() {
                    obj.insert("read_only".to_string(), json!(false));
                }
            }
            json_response(snapshot)
        }
        Err(err) => agent_settings_error(err),
    }
}

/// `POST /api/settings/model-defaults` — operator-only, admitted by
/// `operator::admit` (session plus process proof) before this runs.
pub(crate) fn model_defaults_post(request: &mut Request, state_dir: &Path) -> HttpResp {
    if let Err(resp) = require_model_defaults(state_dir) {
        return resp;
    }
    let bytes = match read_settings_body(request) {
        Ok(bytes) => bytes,
        Err(resp) => return resp,
    };
    let document = match std::str::from_utf8(&bytes) {
        Ok(text) => text,
        Err(_) => {
            return coded_response(
                400,
                "invalid_request",
                "settings body must be UTF-8 JSON",
                None,
            )
        }
    };
    match client::rpc(
        state_dir,
        "model_defaults_set",
        json!({"document": document}),
    ) {
        Ok(mut snapshot) => {
            if let Some(obj) = snapshot.as_object_mut() {
                obj.insert("read_only".to_string(), json!(false));
            }
            json_response(snapshot)
        }
        Err(err) => settings_rpc_error(err),
    }
}

/// CAD-1374: attach the human-attributed activity receipt to the PM for one
/// mutation. The daemon proves the server-held public session bearer (read
/// from the cookie, never a body field), persists the prepared receipt and
/// returns its canonical context, which the PM carries into the commit. A
/// local (non-public) write passes through unchanged. A public-host write
/// with no bearer is refused as 401, never an anonymous fallback.
pub(crate) fn activity_pm(
    pm: Pm,
    request: &Request,
    opts: &ServeOpts,
    state_dir: &Path,
    action: &str,
    resource: &str,
) -> std::result::Result<Pm, HttpResp> {
    let proof = match operator::public_relay(request, opts) {
        operator::PublicRelay::NotPublic => return Ok(pm),
        operator::PublicRelay::Proven(proof) => proof,
        operator::PublicRelay::Missing => {
            return Err(err_response(401, "board session required for this write"));
        }
    };
    let params = json!({
        "action": action,
        "resource": resource,
        "public_session": proof.token(),
    });
    let receipt =
        client::rpc(state_dir, "pm_activity_prepare", params).map_err(|e| write_err(&e))?;
    pm.with_activity_receipt(&receipt)
        .map_err(|e| write_err(&e))
}
