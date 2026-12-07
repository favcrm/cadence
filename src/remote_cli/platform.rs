//! Hosted platform replies, including connection validation and projection.

use serde_json::{json, Map, Value};

use super::reply::{refusal_fields, refusal_remediation_suffix};
use crate::error::Error;

/// CAD-2226: the hosted connection operations answer with the relay's own
/// `{ok:true,data:…}` envelope. A 2xx proves a read only when the complete
/// documented row shape is present: an absent, foreign or malformed answer is
/// not an empty list, and printing one would tell the person their workspace
/// has no providers or connections when nobody saw the catalog. Unknown
/// additive fields are tolerated so a newer server is not frozen out; a
/// missing or mistyped documented field is not.
fn connection_rows(answer: &Value, field: &str, row_ok: fn(&Value) -> bool) -> bool {
    answer.get("ok").and_then(Value::as_bool) == Some(true)
        && answer
            .get("data")
            .and_then(|data| data.get(field))
            .and_then(Value::as_array)
            .is_some_and(|rows| rows.iter().all(row_ok))
}

/// The hosted connector toolkit grammar (`connectorToolkitSlugSchema`): a
/// lowercase identifier of at most 64 characters. The enrollment request, the
/// provider rows and the enrolled-connection rows all use exactly this
/// identity grammar. A hosted enrollment sends it verbatim, so a malformed one
/// must refuse here — the relay would otherwise answer `invalid_request`, and
/// that answer is reserved below for a server that predates the operation.
pub fn connection_toolkit_slug(value: &str) -> bool {
    let mut bytes = value.bytes();
    value.len() <= 64
        && bytes.next().is_some_and(|byte| byte.is_ascii_lowercase())
        && bytes.all(|byte| {
            byte.is_ascii_lowercase() || byte.is_ascii_digit() || matches!(byte, b'_' | b'-')
        })
}

fn optional_pin(value: Option<&Value>) -> bool {
    matches!(value, Some(Value::Null | Value::String(_)))
}

fn provider_read(read: &Value) -> bool {
    read.as_object().is_some_and(|read| {
        read.get("slug")
            .and_then(Value::as_str)
            .is_some_and(connection_toolkit_slug)
            && read.get("qualified").is_some_and(Value::is_boolean)
            && read.get("pinned").is_some_and(Value::is_boolean)
            && read.get("projected").is_some_and(Value::is_boolean)
    })
}

/// One provider row: the toolkit identity, its manifest state, whether
/// enrollment can start, and the qualified-read projection (or `null`).
fn connection_provider_row(row: &Value) -> bool {
    row.as_object().is_some_and(|row| {
        row.get("provider")
            .and_then(Value::as_str)
            .is_some_and(connection_toolkit_slug)
            && row
                .get("descriptor_available")
                .is_some_and(Value::is_boolean)
            && matches!(
                row.get("manifest_status").and_then(Value::as_str),
                Some("matched" | "missing")
            )
            && optional_pin(row.get("reviewed_pin"))
            && optional_pin(row.get("reported_pin"))
            && matches!(
                row.get("enrollment").and_then(Value::as_str),
                Some("available" | "read_unqualified")
            )
            && match row.get("read") {
                Some(Value::Null) => true,
                Some(read) => provider_read(read),
                None => false,
            }
    })
}

/// The nested status of one enrolled connection. The two literal fields are
/// the projection's own invariant, not a caller preference.
fn connection_status(status: &Value) -> bool {
    status.as_object().is_some_and(|status| {
        status.get("adapter_registered").and_then(Value::as_bool) == Some(true)
            && status
                .get("descriptor_available")
                .is_some_and(Value::is_boolean)
            && status
                .get("custody_available")
                .is_some_and(Value::is_boolean)
            && matches!(
                status.get("manifest_status").and_then(Value::as_str),
                Some("matched" | "missing")
            )
            && optional_pin(status.get("reviewed_pin"))
            && optional_pin(status.get("reported_pin"))
            && status
                .get("execution_authority")
                .is_some_and(Value::is_boolean)
            && status.get("network_checked").and_then(Value::as_bool) == Some(false)
    })
}

/// One enrolled connection row. `account` may be empty (no non-secret display
/// name recorded); it is never a connected-account id.
fn connection_row(row: &Value) -> bool {
    row.as_object().is_some_and(|row| {
        row.get("id").and_then(Value::as_str).is_some_and(|id| {
            !id.is_empty() && id.len() <= 256 && id.bytes().all(|byte| byte.is_ascii_graphic())
        }) && row
            .get("provider")
            .and_then(Value::as_str)
            .is_some_and(connection_toolkit_slug)
            && row.get("account").is_some_and(Value::is_string)
            && row.get("kind").and_then(Value::as_str) == Some("enrolled")
            && row.get("revision").is_some_and(Value::is_null)
            && row.get("registration_digest").is_some_and(Value::is_null)
            && row
                .get("scopes")
                .and_then(Value::as_array)
                .is_some_and(|scopes| scopes.iter().all(Value::is_string))
            && row.get("status").is_some_and(connection_status)
    })
}

pub fn connection_providers_answer(answer: &Value) -> bool {
    connection_rows(answer, "providers", connection_provider_row)
}

/// AOS-627: the strict `connected_effect` answer: `data` is exactly
/// `{action_id, outcome, replayed, result?}`. It is the staged action's state,
/// never a provider result.
pub fn connected_effect_stage_answer(answer: &Value) -> bool {
    let Some(data) = answer
        .get("data")
        .and_then(Value::as_object)
        .filter(|_| answer.get("ok").and_then(Value::as_bool) == Some(true))
    else {
        return false;
    };
    data.keys().all(|key| {
        matches!(
            key.as_str(),
            "action_id" | "outcome" | "replayed" | "result"
        )
    }) && data
        .get("action_id")
        .and_then(Value::as_str)
        .is_some_and(|id| {
            id.len() == 32
                && id
                    .bytes()
                    .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
        })
        && matches!(
            data.get("outcome").and_then(Value::as_str),
            Some("pending" | "applied" | "failed" | "denied")
        )
        && data.get("replayed").is_some_and(Value::is_boolean)
        && data.get("result").is_none_or(Value::is_object)
}
pub fn connection_list_answer(answer: &Value) -> bool {
    connection_rows(answer, "connections", connection_row)
}

fn key_has_qr_token(key: &str) -> bool {
    let chars: Vec<char> = key.chars().collect();
    let mut token = String::new();
    let mut matched = false;
    let flush = |token: &mut String, matched: &mut bool| {
        if token.eq_ignore_ascii_case("qr") {
            *matched = true;
        }
        token.clear();
    };
    for (idx, &ch) in chars.iter().enumerate() {
        if !ch.is_ascii_alphanumeric() {
            flush(&mut token, &mut matched);
            continue;
        }
        if !token.is_empty() && ch.is_ascii_uppercase() {
            let prev = chars[idx - 1];
            let next_is_lower = chars.get(idx + 1).is_some_and(|c| c.is_ascii_lowercase());
            if prev.is_ascii_lowercase()
                || prev.is_ascii_digit()
                || (prev.is_ascii_uppercase() && next_is_lower)
            {
                flush(&mut token, &mut matched);
            }
        }
        token.push(ch);
        if matched {
            return true;
        }
    }
    flush(&mut token, &mut matched);
    matched
}

/// SEC-001: raw WhatsApp pairing QR payloads must never appear in CLI or MCP output.
pub fn contains_qr_key(value: &Value) -> bool {
    match value {
        Value::Object(map) => map
            .iter()
            .any(|(key, child)| key_has_qr_token(key) || contains_qr_key(child)),
        Value::Array(items) => items.iter().any(contains_qr_key),
        _ => false,
    }
}

fn copy_opt_str_or_null(
    src: &Map<String, Value>,
    dst: &mut Map<String, Value>,
    key: &str,
) -> Option<()> {
    let Some(val) = src.get(key) else {
        return Some(());
    };
    match val {
        Value::Null | Value::String(_) => {
            dst.insert(key.into(), val.clone());
            Some(())
        }
        _ => None,
    }
}

fn copy_opt_bool(src: &Map<String, Value>, dst: &mut Map<String, Value>, key: &str) -> Option<()> {
    let Some(val) = src.get(key) else {
        return Some(());
    };
    let b = val.as_bool()?;
    dst.insert(key.into(), Value::Bool(b));
    Some(())
}

fn project_whatsapp_binding(value: &Value) -> Option<Value> {
    if value.is_null() {
        return Some(Value::Null);
    }
    let obj = value.as_object()?;
    let status = obj.get("status").and_then(Value::as_str)?;
    let mut out = Map::new();
    out.insert("status".into(), Value::String(status.to_owned()));
    copy_opt_str_or_null(obj, &mut out, "workspaceName")?;
    Some(Value::Object(out))
}

fn project_whatsapp_webhook(value: &Value) -> Option<Value> {
    if value.is_null() {
        return Some(Value::Null);
    }
    let obj = value.as_object()?;
    let subscribed = obj.get("subscribed").and_then(Value::as_bool)?;
    let mut out = Map::new();
    out.insert("subscribed".into(), Value::Bool(subscribed));
    copy_opt_str_or_null(obj, &mut out, "status")?;
    Some(Value::Object(out))
}

/// Strict allowlist projection for hosted `whatsapp_*` CLI answers: refuses any
/// response carrying a QR key token and emits only reviewed `data` fields.
pub fn project_whatsapp_connection_answer(operation: &str, answer: &Value) -> Option<Value> {
    if contains_qr_key(answer) || answer.get("ok").and_then(Value::as_bool) != Some(true) {
        return None;
    }
    let data = answer.get("data")?.as_object()?;
    let provider = data.get("provider").and_then(Value::as_str)?;
    if !matches!(provider, "linked" | "official") {
        return None;
    }
    let mut projected = Map::new();
    projected.insert("provider".into(), Value::String(provider.to_owned()));

    match operation {
        "whatsapp_status" => {
            let connected = data.get("connected").and_then(Value::as_bool)?;
            projected.insert("connected".into(), Value::Bool(connected));
            if provider == "linked" {
                copy_opt_str_or_null(data, &mut projected, "state")?;
            } else {
                copy_opt_bool(data, &mut projected, "enabled")?;
                if let Some(binding) = data.get("binding") {
                    projected.insert("binding".into(), project_whatsapp_binding(binding)?);
                }
                copy_opt_str_or_null(data, &mut projected, "displayPhoneNumber")?;
                copy_opt_str_or_null(data, &mut projected, "verifiedName")?;
                if let Some(webhook) = data.get("webhook") {
                    projected.insert("webhook".into(), project_whatsapp_webhook(webhook)?);
                }
            }
        }
        "whatsapp_connect"
        | "whatsapp_start"
        | "whatsapp_stop"
        | "whatsapp_disconnect"
        | "whatsapp_rescope" => {
            let expected_action = operation.strip_prefix("whatsapp_")?;
            if data.get("action").and_then(Value::as_str) != Some(expected_action) {
                return None;
            }
            projected.insert("action".into(), Value::String(expected_action.to_owned()));
            copy_opt_str_or_null(data, &mut projected, "state")?;
            copy_opt_bool(data, &mut projected, "connected")?;
            copy_opt_bool(data, &mut projected, "enabled")?;
            copy_opt_bool(data, &mut projected, "alreadyConnected")?;
            copy_opt_bool(data, &mut projected, "disconnected")?;
            if let Some(binding) = data.get("binding") {
                projected.insert("binding".into(), project_whatsapp_binding(binding)?);
            }
            copy_opt_str_or_null(data, &mut projected, "expiresAt")?;
            if let Some(url) = data.get("url") {
                match url {
                    Value::Null => {
                        projected.insert("url".into(), Value::Null);
                    }
                    Value::String(u) if https_authorization_url(u) => {
                        projected.insert("url".into(), Value::String(u.clone()));
                    }
                    _ => return None,
                }
            }
        }
        _ => return None,
    }

    Some(json!({ "ok": true, "data": Value::Object(projected) }))
}

/// The one-time provider authorization link, only when the answer carries one
/// this client can hand to a person: HTTPS, a real host, no embedded
/// credentials, no control byte. Anything else is never printed and never
/// becomes a success.
pub fn connection_authorization_url(answer: &Value) -> Option<&str> {
    if answer.get("ok").and_then(Value::as_bool) != Some(true) {
        return None;
    }
    let url = answer.get("data")?.get("url")?.as_str()?;
    https_authorization_url(url).then_some(url)
}

/// The same URI parse the browser-login links use (`remote_auth`), plus the
/// explicit u16 port fit the URI crate does not enforce: it validates the
/// authority's characters but accepts `host:999999` as an authority. The
/// original string is returned unchanged, so a query is never re-encoded.
fn https_authorization_url(url: &str) -> bool {
    if url.is_empty() || url.len() > 4096 || !url.bytes().all(|byte| (0x20..=0x7e).contains(&byte))
    {
        return false;
    }
    let Ok(uri) = url.parse::<ureq::http::Uri>() else {
        return false;
    };
    if uri.scheme_str() != Some("https") {
        return false;
    }
    let Some(authority) = uri.authority() else {
        return false;
    };
    let raw = authority.as_str();
    if raw.contains('@') || uri.host().is_none_or(str::is_empty) {
        return false;
    }
    // An IPv6 literal keeps its own colons; its port, if any, follows `]`.
    let port = match raw.strip_prefix('[') {
        Some(rest) => match rest.split_once(']') {
            Some((_, tail)) => tail.strip_prefix(':'),
            None => return false,
        },
        None => raw.split_once(':').map(|(_, port)| port),
    };
    port.is_none_or(|port| {
        !port.is_empty()
            && port.bytes().all(|byte| byte.is_ascii_digit())
            && port.parse::<u16>().is_ok()
    })
}

/// Bounded diagnostic fields a failed `platform_call` may carry: the safe
/// `error.code`, an allowlisted `error.stage`, and whether the server proved
/// the request was not recorded (`error.recorded`). Never echoes free-text
/// messages, keys, prompts, credentials or URLs.
pub(super) fn platform_error_details(body: Option<&Value>) -> String {
    fn safe_token(v: Option<&str>) -> Option<&str> {
        v.filter(|c| {
            !c.is_empty() && c.len() <= 64 && c.bytes().all(|b| b.is_ascii_lowercase() || b == b'_')
        })
    }
    let error = body.and_then(|b| b.get("error"));
    let code = refusal_fields(body).0;
    let stage = safe_token(error.and_then(|e| e.get("stage")).and_then(Value::as_str));
    let recorded = error
        .and_then(|e| e.get("recorded"))
        .and_then(Value::as_bool);
    let mut out = String::new();
    if let Some(code) = code {
        out.push_str(&format!(", code {code}"));
    }
    if let Some(stage) = stage {
        out.push_str(&format!(", stage {stage}"));
    }
    if let Some(recorded) = recorded {
        out.push_str(&format!(", recorded={recorded}"));
    }
    out
}

/// Only fixed app refusal codes cross this boundary; provider text stays private,
/// and bounded typed remediation fields (`remediation`, `latest_closed`,
/// `earliest_open_month`, `retry_after_seconds`) are sanitized before display.
pub(super) fn app_action_refusal(
    status: u16,
    code: Option<&str>,
    body: Option<&Value>,
) -> Option<Error> {
    let non_human = super::actor_credential::cli_actor_is_non_human();
    let (code, message) = match (status, code) {
        (400, Some("validation_failed")) => (
            "validation_failed",
            "The app action arguments were refused. Use `cadence --org <workspace> app describe <app>` to check the action's required fields.",
        ),
        (403, Some("owner_required")) => (
            "owner_required",
            if non_human {
                "This app action requires the workspace owner. External-harness CLI mode runs as a non-owner assistant (CAD-2747); ask the workspace owner to perform it from the board, an owner-connected Workspace MCP session, or an authorized human shell with `--as-human`."
            } else {
                "This app action requires the workspace owner. Ask the owner to perform it."
            },
        ),
        (403, Some("no_decider")) => (
            "no_decider",
            if non_human {
                "No owner decider is available for this call because external-harness CLI mode runs as a non-owner assistant (CAD-2747). Ask the workspace owner to perform it from the board, an owner-connected Workspace MCP session, or an authorized human shell with `--as-human`."
            } else {
                "No one can decide this write yet: only an owner's own writes, or their agent's, can be staged from the CLI. Ask an owner to make the change."
            },
        ),
        (403, Some("not_permitted")) => (
            "not_permitted",
            "This login lacks the required permission (`cli.write`) or owner authority for this action.",
        ),
        (403, Some("approval_required")) => (
            "approval_required",
            "This action is not available through app call. Use the app's own controls or ask the workspace owner.",
        ),
        (403, Some("read_only_mode")) => (
            "read_only_mode",
            "This workspace or app is in read-only mode. Ask the workspace owner to lift the read-only switch before retrying.",
        ),
        (403, Some("grant_forbidden")) => (
            "grant_forbidden",
            "Standing approval grants cannot be created for ledger-mutating accounting operations (`journal.*`, `period.*`, `document.*`); approve the action once instead.",
        ),
        (403, Some("conversation_required")) => (
            "conversation_required",
            "This action needs a board conversation. Open the app in the board.",
        ),
        (403, Some("otp_invalid")) => (
            "otp_invalid",
            "Invalid approval code. Check the 6-digit code from the workspace owner's email and retry.",
        ),
        (403, Some("challenge_expired")) => (
            "challenge_expired",
            "Approval code expired. Request a new code with `board_request_approval_code` and ask the workspace owner for the fresh 6-digit code.",
        ),
        (403, Some("challenge_invalid")) => (
            "challenge_invalid",
            "No matching approval code challenge for this action. Request a fresh code with `board_request_approval_code`.",
        ),
        (403, Some("authority_changed")) => (
            "authority_changed",
            "The connection or workspace authority changed before this action could complete; verify access and retry.",
        ),
        (403 | 409, Some("approval_authority_changed")) => (
            "approval_authority_changed",
            "Workspace owner approval authority changed before the decision could complete; verify membership and retry.",
        ),
        (404, Some("app_unavailable")) => (
            "app_unavailable",
            "The app is unavailable in this workspace. Use `cadence --org <workspace> app describe` to list available apps.",
        ),
        (404, Some("not_found")) => (
            "not_found",
            "No matching staged action was found in this workspace. Inspect `cadence --org <workspace> app pending`.",
        ),
        (409, Some("stale_revision")) => (
            "stale_revision",
            "The record changed. Read it again and use its current revision for a new request.",
        ),
        (409, Some("period_closed")) => (
            "period_closed",
            "The target accounting period is closed. Reopen the period or post into an open month.",
        ),
        (409, Some("unbalanced_journal")) => (
            "unbalanced_journal",
            "The journal entry debits and credits do not balance. Correct the lines so debits equal credits and retry.",
        ),
        (409, Some("already_posted")) => (
            "already_posted",
            "This accounting record has already been posted.",
        ),
        (409, Some("already_reversed")) => (
            "already_reversed",
            "This journal entry has already been reversed.",
        ),
        (409, Some("already_voided")) => (
            "already_voided",
            "This document has already been voided.",
        ),
        (409, Some("not_pending")) => (
            "not_pending",
            "This staged action is no longer pending (it was already approved, rejected, or expired).",
        ),
        (409, Some("action_already_decided")) => (
            "action_already_decided",
            "This staged action was already approved or denied.",
        ),
        (409, Some("action_denied")) => (
            "action_denied",
            "This staged action was denied and did not run.",
        ),
        (409, Some("action_conflict")) => (
            "action_conflict",
            "This staged action could not be applied because the underlying record changed or conflicted.",
        ),
        (400, Some("request_id_reused")) => (
            "request_id_reused",
            "This request belongs to different action input. Use a new request only for a deliberate new action.",
        ),
        (409, Some("unsupported_verb")) => (
            "unsupported_verb",
            "This app does not offer that action. Use `cadence --org <workspace> app describe` to list its actions.",
        ),
        (413, Some("payload_too_large")) => (
            "payload_too_large",
            "The app action payload exceeds the workspace size limit. Split large batches into smaller chunks and retry.",
        ),
        (413, Some("body_too_large")) => (
            "body_too_large",
            "The app action payload exceeds the workspace size limit. Split large batches into smaller chunks and retry.",
        ),
        (413, Some("batch_too_large")) => (
            "batch_too_large",
            "The app action batch exceeds the maximum line count. Split the batch into smaller chunks and retry.",
        ),
        (429, Some("rate_limited")) => (
            "rate_limited",
            "Too many app actions were submitted in a short window. Wait briefly before retrying.",
        ),
        (429, Some("too_many_requests")) => (
            "too_many_requests",
            "Too many app actions were submitted in a short window. Wait briefly before retrying.",
        ),
        (429, Some("too_many_attempts")) => (
            "too_many_attempts",
            "Too many invalid approval code attempts; request a new code with `board_request_approval_code`.",
        ),
        (503, Some("email_delivery_unavailable")) => (
            "email_delivery_unavailable",
            "Approval code email delivery is temporarily unavailable; nothing was confirmed. Retry later or approve on the board.",
        ),
        _ => return None,
    };
    let mut full = message.to_owned();
    if let Some(hint) = refusal_remediation_suffix(status, body) {
        full.push_str(&hint);
    }
    Some(Error::invalid(code, full))
}
