#![cfg_attr(
    not(all(target_os = "linux", target_arch = "x86_64")),
    allow(dead_code, unused_imports)
)]

use std::collections::HashSet;

use serde_json::{json, Value};

use cadence_core::connection_dispatch::RoleV1;

use super::agenticos_gateway;
use super::catalog::{self, RouteBackend};
use super::dto::{self, InvokeArgsV1, NativeAssistantV1, NativeMessageV1, NativeToolV1};
use super::{refused, NativeModelRuntimeEvidence, MAX_ARTIFACT_BYTES};
use crate::error::{Error, Result};
use crate::store::native_model_turn as durable;

// ---------------------------------------------------------------------------
// Helpers
// ---------------------------------------------------------------------------

pub(super) fn role_of(role: &str) -> RoleV1 {
    if role == "master" {
        RoleV1::Master
    } else {
        RoleV1::Worker
    }
}

pub(super) fn is_canonical_uuid(value: &str) -> bool {
    let b = value.as_bytes();
    b.len() == 36
        && b.iter().enumerate().all(|(i, c)| {
            if matches!(i, 8 | 13 | 18 | 23) {
                *c == b'-'
            } else {
                c.is_ascii_digit() || (b'a'..=b'f').contains(c)
            }
        })
}

pub(super) fn destination(route: &catalog::RouteFacts, origin: &str) -> String {
    let path = match route.backend {
        RouteBackend::Devin(_) => "/exa.api_server_pb.ApiServerService/GetChatMessage",
        RouteBackend::AgenticOs { .. } => agenticos_gateway::CHAT_PATH,
    };
    format!("{origin}{path}")
}

pub(super) fn require_source_account(route: &catalog::RouteFacts, account: &str) -> Result<()> {
    if route
        .backend
        .agenticos_workspace()
        .is_some_and(|workspace_id| workspace_id != account)
    {
        return Err(refused(
            "auth_unavailable",
            "the linked source does not belong to the pinned AgenticOS workspace",
        ));
    }
    Ok(())
}

pub(super) fn approved_tool_bindings(route: &catalog::RouteFacts) -> Result<String> {
    let mut items: Vec<Value> = Vec::with_capacity(route.approved_tools.len());
    for tool in &route.approved_tools {
        items.push(json!({
            "name": tool.name,
            "declaration_digest": tool.declaration_digest()?,
            "schema_digest": tool.schema_digest()?,
        }));
    }
    items.sort_by(|left, right| {
        left["name"]
            .as_str()
            .unwrap_or("")
            .cmp(right["name"].as_str().unwrap_or(""))
    });
    serde_json::to_string(&cadence_core::connection_dispatch::canonical_value(
        &json!({
            "v": 1,
            "tools": items,
            "set_digest": route.approved_tools_digest,
        }),
    ))
    .map_err(|_| Error::internal("the approved tool set could not be encoded"))
}

fn canonical_declaration(tool: &NativeToolV1) -> Result<String> {
    serde_json::to_string(&cadence_core::connection_dispatch::canonical_value(
        &tool.to_json(),
    ))
    .map_err(|_| Error::internal("the tool declaration could not be encoded"))
}

pub(super) fn authorize_tools(
    messages: &[NativeMessageV1],
    evidence: &NativeModelRuntimeEvidence,
    route: &catalog::RouteFacts,
) -> Result<Vec<NativeToolV1>> {
    use std::collections::HashMap;
    let observed: HashMap<&str, &str> = evidence
        .approved_tools
        .iter()
        .map(|tool| (tool.name.as_str(), tool.schema_digest.as_str()))
        .collect();
    let approved: HashMap<&str, &NativeToolV1> = route
        .approved_tools
        .iter()
        .map(|tool| (tool.name.as_str(), tool))
        .collect();
    let check = |declared: &NativeToolV1| -> Result<()> {
        let expected = approved.get(declared.name.as_str()).ok_or_else(|| {
            refused(
                "operation_not_granted",
                "a declared tool is not in the approved loaded set",
            )
        })?;
        if canonical_declaration(declared)? != canonical_declaration(expected)? {
            return Err(refused(
                "operation_not_granted",
                &format!(
                    "a declared tool does not match its approved declaration: {}",
                    declared.name
                ),
            ));
        }
        let schema = declared.schema_digest()?;
        let seen = observed.get(declared.name.as_str()).ok_or_else(|| {
            refused(
                "operation_not_granted",
                "a declared tool was not observed in the loaded registry",
            )
        })?;
        if schema != *seen {
            return Err(refused(
                "operation_not_granted",
                "a declared tool schema does not match the observed registry",
            ));
        }
        Ok(())
    };
    for message in messages {
        for declared in message.declared_tools() {
            check(declared)?;
        }
    }
    let active = dto::active_tools(messages)?;
    for declared in &active {
        check(declared)?;
    }
    Ok(active)
}

pub(super) fn operation_input_digest(
    binding: &Value,
    configuration: &durable::ConfigurationRow,
    max_output_tokens: u32,
    tool_choice: &str,
) -> Result<String> {
    dto::material_digest(
        "cadence-native-model-input-v1",
        &json!({
            "v": 1,
            "binding": binding,
            "configuration_id": configuration.configuration_id,
            "configuration_revision": configuration.revision,
            "model": configuration.model,
            "model_uid": configuration.model_uid,
            "effort": configuration.effort,
            "provider": configuration.provider,
            "source_id": configuration.source_id,
            "source_revision": configuration.source_revision,
            "account": configuration.account,
            "origin": configuration.origin,
            "sdk_graph_digest": configuration.sdk_graph_digest,
            "snapshot_id": configuration.snapshot_id,
            "loaded_receipt_id": configuration.loaded_receipt_id,
            "max_output_tokens": max_output_tokens,
            "tool_choice": tool_choice,
        }),
    )
}

pub(super) fn commitment_digest(
    input_digest: &str,
    source: &durable::SourceRow,
    configuration: &durable::ConfigurationRow,
    max_output_tokens: u32,
    tool_choice: &str,
    evidence: &NativeModelRuntimeEvidence,
) -> Result<String> {
    dto::material_digest(
        "cadence-native-model-commitment-v1",
        &json!({
            "v": 1,
            "input_digest": input_digest,
            "source_id": source.source_id,
            "source_revision": source.revision,
            "account": source.account,
            "origin": configuration.origin,
            "destination": configuration.destination,
            "model_uid": configuration.model_uid,
            "model": configuration.model,
            "effort": configuration.effort,
            "max_output_tokens": max_output_tokens,
            "tool_choice": tool_choice,
            "sdk_graph_digest": evidence.sdk_graph_digest,
            "configuration_id": configuration.configuration_id,
            "configuration_revision": configuration.revision,
            "snapshot_id": configuration.snapshot_id,
            "loaded_receipt_id": configuration.loaded_receipt_id,
            "runtime_generation": evidence.runtime_generation,
            "owner_epoch": evidence.owner_epoch,
        }),
    )
}

pub(super) fn runtime_binding_digest(
    evidence: &NativeModelRuntimeEvidence,
    snapshot_id: &str,
    loaded_receipt_id: &str,
) -> String {
    cadence_core::connection_dispatch::material_digest_for_domain(
        "cadence-native-model-runtime-binding-v1",
        &json!({
            "v": 1,
            "workspace_id": evidence.workspace_id,
            "agent_uid": evidence.agent_uid,
            "session_binding": evidence.session_binding,
            "runtime_id": evidence.runtime_id,
            "runtime_generation": evidence.runtime_generation,
            "owner_epoch": evidence.owner_epoch,
            "os_uid": evidence.os_uid,
            "node_pid": evidence.node_pid,
            "node_starttime": evidence.node_starttime,
            "container_id": evidence.container_id,
            "image_digest": evidence.image_digest,
            "profile_digest": evidence.profile_digest,
            "manifest_digest": evidence.manifest_digest,
            "sdk_graph_digest": evidence.sdk_graph_digest,
            "snapshot_id": snapshot_id,
            "loaded_receipt_id": loaded_receipt_id,
        }),
    )
}

pub(super) fn material_digest_for_runtime(
    source: &durable::SourceRow,
    workspace_id: &str,
) -> Result<String> {
    Ok(
        cadence_core::connection_dispatch::material_digest_for_domain(
            "cadence-native-model-source-v1",
            &json!({
                "v": 1,
                "workspace_id": workspace_id,
                "source_id": source.source_id,
                "provider": source.provider,
                "account": source.account,
                "revision": source.revision,
                "origin": source.origin,
                "origin_kind": source.origin_kind,
                "catalog_revision": source.catalog_revision,
                "model_uid_map": source.model_uid_map,
                "state": source.state,
            }),
        ),
    )
}

/// Reject a completed assistant that cannot be projected: wrong identity,
/// unauthorized tool calls, invalid arguments, or a truncated tool turn.
pub(super) fn authorize_result(
    assistant: &NativeAssistantV1,
    messages: &[NativeMessageV1],
    evidence: &NativeModelRuntimeEvidence,
    configuration: &durable::ConfigurationRow,
    route: &catalog::RouteFacts,
    parsed: &InvokeArgsV1,
) -> Result<()> {
    if assistant.api != route.provider
        || assistant.provider != route.provider
        || assistant.model != configuration.model
    {
        return Err(refused(
            "result_refused",
            "the model result identity is not the configured route",
        ));
    }
    // The configuration itself was frozen from this route; re-resolving here
    // only proves the executable route still matches it.
    let resolved = route.resolve(
        &configuration.model,
        Some(configuration.effort.as_str()),
        Some(configuration.origin.as_str()),
    )?;
    if resolved.model_uid != configuration.model_uid || resolved.effort != configuration.effort {
        return Err(refused(
            "route_unavailable",
            "the model route changed under the frozen configuration",
        ));
    }
    let active = authorize_tools(messages, evidence, route)?;
    let active_names: HashSet<&str> = active.iter().map(|tool| tool.name.as_str()).collect();
    let mut tool_calls = 0usize;
    for call in assistant.tool_calls() {
        tool_calls += 1;
        if call.arguments_error.is_some() {
            return Err(refused(
                "result_refused",
                "the model returned a malformed tool call",
            ));
        }
        if !active_names.contains(call.name.as_str()) {
            return Err(refused(
                "operation_not_granted",
                "the model requested a tool that is not active and approved",
            ));
        }
        let declared = active
            .iter()
            .find(|tool| tool.name == call.name)
            .ok_or_else(|| {
                refused(
                    "operation_not_granted",
                    "the model requested an unknown tool",
                )
            })?;
        dto::validate_integer_json(&call.arguments, 0)?;
        let _ = declared;
    }
    if assistant.stop_reason == "length" && tool_calls > 0 {
        return Err(refused(
            "result_refused",
            "a length-truncated result cannot execute tools",
        ));
    }
    if assistant.stop_reason == "toolUse" && tool_calls == 0 {
        return Err(refused(
            "result_refused",
            "the model reported tool use without a tool call",
        ));
    }
    if parsed.tool_choice == dto::ToolChoiceV1::None && tool_calls > 0 {
        return Err(refused(
            "result_refused",
            "the model returned a tool call when tools were disabled",
        ));
    }
    Ok(())
}

pub(super) fn model_uid_map(route: &catalog::RouteFacts) -> Result<String> {
    let mut families = Vec::with_capacity(route.families.len());
    for family in &route.families {
        let mut levels = serde_json::Map::new();
        for (level, uid) in &family.thinking_level_map {
            levels.insert(level.clone(), json!(uid));
        }
        families.push(json!({
            "model_id": family.model_id,
            "family_uid": family.family_uid,
            "label": family.family_label,
            "reasoning": family.reasoning,
            "levels": Value::Object(levels),
            "variants": family.variants.iter().map(|variant| json!({
                "model_uid": variant.model_uid,
                "max_context_tokens": variant.max_context_tokens,
                "max_output_tokens": variant.max_output_tokens,
            })).collect::<Vec<_>>(),
        }));
    }
    serde_json::to_string(&cadence_core::connection_dispatch::canonical_value(
        &json!({
            "v": 1,
            "families": families,
        }),
    ))
    .map_err(|_| Error::internal("the model uid map could not be encoded"))
}

/// `~/.local/share/devin/credentials.toml`-shaped content, submitted by the
/// human on the isolated form. Only the provider key and its server URL are
/// read; nothing is executed and no path/environment is consulted.
pub(super) fn parse_devin_credentials(text: &str) -> Result<(Vec<u8>, Option<String>)> {
    let mut key: Option<String> = None;
    let mut origin: Option<String> = None;
    for line in text.lines() {
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') || line.starts_with('[') {
            continue;
        }
        let Some((name, value)) = line.split_once('=') else {
            return Err(refused(
                "unsupported_content",
                "the credential file is not a supported Devin credentials file",
            ));
        };
        let name = name.trim();
        let value = value.trim();
        if !value.starts_with('"') || !value.ends_with('"') || value.len() < 2 {
            continue;
        }
        let value = &value[1..value.len() - 1];
        if value.contains('"')
            || value.contains('\\')
            || value.bytes().any(|b| b.is_ascii_control())
        {
            return Err(refused(
                "unsupported_content",
                "the credential file is not a supported Devin credentials file",
            ));
        }
        match name {
            "windsurf_api_key" | "api_key" => {
                if key.is_none() && !value.is_empty() && value.len() <= 8192 {
                    key = Some(value.to_string());
                }
            }
            "api_server_url" if origin.is_none() && !value.is_empty() && value.len() <= 200 => {
                origin = Some(value.to_string());
            }
            _ => {}
        }
    }
    let key = key.ok_or_else(|| {
        refused(
            "unsupported_content",
            "the credential file carries no Devin API key",
        )
    })?;
    if key.bytes().any(|b| b == b' ' || b == b'\t') {
        return Err(refused(
            "invalid_request",
            "the native model key is unusable",
        ));
    }
    Ok((key.into_bytes(), origin))
}

pub(super) fn receipt(row: &durable::RequestRow) -> Result<Value> {
    let state = match row.state.as_str() {
        durable::STATE_PREPARED => "prepared",
        durable::STATE_COMMITTED => "committed",
        durable::STATE_DONE => "done",
        durable::STATE_REFUSED => "refused",
        durable::STATE_UNKNOWN => "unknown",
        durable::STATE_RESULT_REFUSED => "done",
        _ => "unknown",
    };
    let assistant = if row.state == durable::STATE_DONE {
        match &row.assistant_json {
            Some(json_text) if json_text.len() <= MAX_ARTIFACT_BYTES => {
                let value: Value = serde_json::from_str(json_text)
                    .map_err(|_| Error::internal("the model result is unreadable"))?;
                // Re-validate on every read: a stored row is not authority.
                NativeAssistantV1::parse(&value)?.to_json()
            }
            _ => Value::Null,
        }
    } else {
        Value::Null
    };
    let usage = match &row.usage_json {
        Some(json_text) if json_text.len() <= MAX_ARTIFACT_BYTES => serde_json::from_str(json_text)
            .map_err(|_| Error::internal("the model usage is unreadable"))?,
        _ => Value::Null,
    };
    let error = match &row.error_json {
        Some(json_text) if json_text.len() <= MAX_ARTIFACT_BYTES => serde_json::from_str(json_text)
            .map_err(|_| Error::internal("the model error is unreadable"))?,
        _ => Value::Null,
    };
    let billing: Value = serde_json::from_str(&row.billing_json)
        .map_err(|_| Error::internal("the model billing projection is unreadable"))?;
    let value = json!({
        "v": 1,
        "request_id": row.request_id,
        "input_digest": row.input_digest,
        "state": state,
        "assistant": assistant,
        "usage": usage,
        "error": error,
        "billing": billing,
    });
    let bytes = serde_json::to_vec(&value)
        .map_err(|_| Error::internal("the model receipt could not be encoded"))?;
    if bytes.len() > dto::MAX_RECEIPT_BYTES {
        return Err(refused(
            "payload_too_large",
            "the model receipt exceeds its bound",
        ));
    }
    Ok(value)
}
