use serde_json::{json, Map, Value};

use crate::error::Result;
use crate::protected_runtime::strict;

use super::{
    canonical_uuid, decimal_field, invalid, optional_safe, optional_string, refused, required_str,
    safe_field, validate_integer_json, AssistantPartV1, NativeMessageV1, NativeToolV1, PiUsageV1,
    ToolCallPartV1, MAX_ACTIVE_TOOLS, MAX_INVOCATION_BYTES, MAX_MESSAGES, MAX_OUTPUT_BYTES,
    MAX_OUTPUT_TOKENS_CAP, MAX_TOOL_CALLS,
};

// ---------------------------------------------------------------------------
// Frame arguments
// ---------------------------------------------------------------------------

#[derive(Clone, Debug, PartialEq)]
pub(crate) struct PrepareArgsV1 {
    pub request_index: u64,
}

pub(crate) fn parse_prepare_args(v: &Value) -> Result<PrepareArgsV1> {
    let m = strict::object(v, &["v", "request_index"])?;
    if strict::safe_u64(m, "v")? != 1 {
        return Err(invalid());
    }
    Ok(PrepareArgsV1 {
        request_index: decimal_field(m, "request_index", false)?,
    })
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum ToolChoiceV1 {
    Auto,
    None,
}

impl ToolChoiceV1 {
    pub(crate) fn as_str(self) -> &'static str {
        match self {
            Self::Auto => "auto",
            Self::None => "none",
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub(crate) struct InvokeArgsV1 {
    pub request_id: String,
    pub configuration_id: String,
    pub expected_configuration_revision: u64,
    pub snapshot_id: String,
    pub loaded_receipt_id: String,
    pub messages: Vec<NativeMessageV1>,
    pub max_output_tokens: u32,
    pub tool_choice: ToolChoiceV1,
}

pub(crate) fn parse_invoke_args(v: &Value) -> Result<InvokeArgsV1> {
    let m = strict::object(
        v,
        &[
            "v",
            "request_id",
            "configuration_id",
            "expected_configuration_revision",
            "snapshot_id",
            "loaded_receipt_id",
            "messages",
            "max_output_tokens",
            "tool_choice",
        ],
    )?;
    if strict::safe_u64(m, "v")? != 1 {
        return Err(invalid());
    }
    let items = m
        .get("messages")
        .and_then(Value::as_array)
        .ok_or_else(invalid)?;
    if items.is_empty() || items.len() > MAX_MESSAGES {
        return Err(refused(
            "payload_too_large",
            "the model request message count is out of bounds",
        ));
    }
    let mut messages = Vec::with_capacity(items.len());
    for item in items {
        messages.push(NativeMessageV1::parse(item)?);
    }
    let max_output_tokens = safe_field(m, "max_output_tokens")?;
    if max_output_tokens == 0 || max_output_tokens > MAX_OUTPUT_TOKENS_CAP as u64 {
        return Err(refused(
            "payload_too_large",
            "the model output bound is out of range",
        ));
    }
    let tool_choice = match strict::string(m, "tool_choice")? {
        "auto" => ToolChoiceV1::Auto,
        "none" => ToolChoiceV1::None,
        _ => return Err(invalid()),
    };
    let args = InvokeArgsV1 {
        request_id: canonical_uuid(required_str(m, "request_id")?)?,
        configuration_id: canonical_uuid(required_str(m, "configuration_id")?)?,
        expected_configuration_revision: decimal_field(m, "expected_configuration_revision", true)?,
        snapshot_id: canonical_uuid(required_str(m, "snapshot_id")?)?,
        loaded_receipt_id: canonical_uuid(required_str(m, "loaded_receipt_id")?)?,
        messages,
        max_output_tokens: max_output_tokens as u32,
        tool_choice,
    };
    let total = serde_json::to_vec(v).map_err(|_| invalid())?;
    if total.len() > MAX_INVOCATION_BYTES {
        return Err(refused(
            "payload_too_large",
            "the model invocation exceeds its bound",
        ));
    }
    Ok(args)
}

#[derive(Clone, Debug, PartialEq)]
pub(crate) struct ResultArgsV1 {
    pub request_id: String,
}

pub(crate) fn parse_result_args(v: &Value) -> Result<ResultArgsV1> {
    let m = strict::object(v, &["v", "request_id"])?;
    if strict::safe_u64(m, "v")? != 1 {
        return Err(invalid());
    }
    Ok(ResultArgsV1 {
        request_id: canonical_uuid(required_str(m, "request_id")?)?,
    })
}

// ---------------------------------------------------------------------------
// The active tool set and the canonical operation digest
// ---------------------------------------------------------------------------

/// Resolve the active declarations after replaying every system delta. This
/// mirrors Pi's `getCurrentTools`: a later complete declaration replaces the
/// earlier one; a removal drops it.
pub(crate) fn active_tools(messages: &[NativeMessageV1]) -> Result<Vec<NativeToolV1>> {
    let mut current: Vec<NativeToolV1> = Vec::new();
    for message in messages {
        if let NativeMessageV1::System {
            tools_added,
            tools_removed,
            ..
        } = message
        {
            for tool in tools_added {
                if let Some(existing) = current.iter_mut().find(|t| t.name == tool.name) {
                    *existing = tool.clone();
                } else {
                    if current.len() >= MAX_ACTIVE_TOOLS {
                        return Err(refused(
                            "payload_too_large",
                            "too many active tool declarations",
                        ));
                    }
                    current.push(tool.clone());
                }
            }
            for name in tools_removed {
                current.retain(|tool| &tool.name != name);
            }
        }
    }
    Ok(current)
}

/// The credential-free typed input/options binding. The same value is the
/// durable input digest and the child commitment; no secret or provider body
/// can enter it.
pub(crate) fn operation_binding(args: &InvokeArgsV1, active: &[NativeToolV1]) -> Result<Value> {
    let mut messages = Vec::with_capacity(args.messages.len());
    for message in &args.messages {
        messages.push(message.to_pi_json());
    }
    let mut tools = Vec::with_capacity(active.len());
    for tool in active {
        tools.push(tool.to_json());
    }
    let value = json!({
        "v": 1,
        "messages": messages,
        "tools": tools,
        "tool_choice": args.tool_choice.as_str(),
        "max_output_tokens": args.max_output_tokens,
    });
    validate_integer_json(&value, 0)?;
    Ok(value)
}

// ---------------------------------------------------------------------------
// Assistant result, usage, closed errors and billing
// ---------------------------------------------------------------------------

#[derive(Clone, Debug, PartialEq)]
pub(crate) struct NativeAssistantV1 {
    pub content: Vec<AssistantPartV1>,
    pub api: String,
    pub provider: String,
    pub model: String,
    pub response_model: Option<String>,
    pub response_id: Option<String>,
    pub provider_thinking_level: Option<String>,
    pub thinking_level: Option<String>,
    pub usage: PiUsageV1,
    pub stop_reason: String,
    pub timestamp: u64,
    pub duration_ms: Option<u64>,
}

impl NativeAssistantV1 {
    /// Validate the private child's terminal assistant projection. This is
    /// the only shape a guest can reconstruct a stream from.
    pub(crate) fn parse(value: &Value) -> Result<Self> {
        let m = strict::object_with(
            value,
            &[
                "role",
                "content",
                "api",
                "provider",
                "model",
                "usage",
                "stopReason",
                "timestamp",
            ],
            &[
                "responseModel",
                "responseId",
                "providerThinkingLevel",
                "thinkingLevel",
                "durationMs",
            ],
        )?;
        if strict::string(m, "role")? != "assistant" {
            return Err(refused(
                "result_refused",
                "the model result is not an assistant message",
            ));
        }
        let items = m
            .get("content")
            .and_then(Value::as_array)
            .ok_or_else(|| refused("result_refused", "the model result content is malformed"))?;
        let mut content = Vec::with_capacity(items.len());
        let mut tool_calls = 0usize;
        for item in items {
            let part = AssistantPartV1::parse(item)
                .map_err(|_| refused("result_refused", "the model result content is malformed"))?;
            if matches!(part, AssistantPartV1::ToolCall(_)) {
                tool_calls += 1;
            }
            content.push(part);
        }
        if tool_calls > MAX_TOOL_CALLS {
            return Err(refused(
                "result_refused",
                "the model result carries too many tool calls",
            ));
        }
        let stop_reason = strict::string(m, "stopReason")?.to_string();
        if !matches!(stop_reason.as_str(), "stop" | "length" | "toolUse") {
            return Err(refused(
                "result_refused",
                "the model result stop reason is not terminal",
            ));
        }
        let api = strict::string(m, "api")?.to_string();
        let provider = strict::string(m, "provider")?.to_string();
        let model = strict::string(m, "model")?.to_string();
        let usage = PiUsageV1::parse(m.get("usage").ok_or_else(|| {
            refused(
                "result_refused",
                "the model result has no usage observation",
            )
        })?)
        .map_err(|_| refused("result_refused", "the model result usage is malformed"))?;
        let assistant = Self {
            content,
            api,
            provider,
            model,
            response_model: optional_string(m, "responseModel")
                .map_err(|_| refused("result_refused", "the model result is malformed"))?,
            response_id: optional_string(m, "responseId")
                .map_err(|_| refused("result_refused", "the model result is malformed"))?,
            provider_thinking_level: optional_string(m, "providerThinkingLevel")
                .map_err(|_| refused("result_refused", "the model result is malformed"))?,
            thinking_level: optional_string(m, "thinkingLevel")
                .map_err(|_| refused("result_refused", "the model result is malformed"))?,
            usage,
            stop_reason,
            timestamp: safe_field(m, "timestamp")
                .map_err(|_| refused("result_refused", "the model result is malformed"))?,
            duration_ms: optional_safe(m, "durationMs")
                .map_err(|_| refused("result_refused", "the model result is malformed"))?,
        };
        let bytes = serde_json::to_vec(&assistant.to_json()).map_err(|_| invalid())?;
        if bytes.len() > MAX_OUTPUT_BYTES {
            return Err(refused(
                "payload_too_large",
                "the model result exceeds its bound",
            ));
        }
        Ok(assistant)
    }

    pub(crate) fn to_json(&self) -> Value {
        let mut m = Map::new();
        m.insert("role".into(), json!("assistant"));
        m.insert(
            "content".into(),
            Value::Array(self.content.iter().map(|p| p.to_json()).collect()),
        );
        m.insert("api".into(), json!(self.api));
        m.insert("provider".into(), json!(self.provider));
        m.insert("model".into(), json!(self.model));
        if let Some(value) = &self.response_model {
            m.insert("responseModel".into(), json!(value));
        }
        if let Some(value) = &self.response_id {
            m.insert("responseId".into(), json!(value));
        }
        if let Some(value) = &self.provider_thinking_level {
            m.insert("providerThinkingLevel".into(), json!(value));
        }
        if let Some(value) = &self.thinking_level {
            m.insert("thinkingLevel".into(), json!(value));
        }
        m.insert("usage".into(), self.usage.to_json());
        m.insert("stopReason".into(), json!(self.stop_reason));
        m.insert("timestamp".into(), json!(self.timestamp));
        if let Some(duration) = self.duration_ms {
            m.insert("durationMs".into(), json!(duration));
        }
        Value::Object(m)
    }

    pub(crate) fn tool_calls(&self) -> impl Iterator<Item = &ToolCallPartV1> {
        self.content.iter().filter_map(|part| match part {
            AssistantPartV1::ToolCall(call) => Some(call),
            _ => None,
        })
    }
}

/// The actual provider usage observation. `present` distinguishes a real
/// observation from the SDK's fabricated zero default.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct NativeUsageObservationV1 {
    pub input: u64,
    pub output: u64,
    pub cache_read: u64,
    pub cache_write: u64,
    pub total: u64,
}

impl NativeUsageObservationV1 {
    /// The child's `usage` object for a result_refused outcome: five safe
    /// integers that reconcile, with no assistant content.
    pub(crate) fn parse(value: &Value) -> Result<Self> {
        let m = strict::object_with(
            value,
            &["input", "output", "cacheRead", "cacheWrite", "totalTokens"],
            &[],
        )?;
        let input = strict::safe_u64(m, "input")?;
        let output = strict::safe_u64(m, "output")?;
        let cache_read = strict::safe_u64(m, "cacheRead")?;
        let cache_write = strict::safe_u64(m, "cacheWrite")?;
        let total = strict::safe_u64(m, "totalTokens")?;
        let sum = input
            .checked_add(output)
            .and_then(|v| v.checked_add(cache_read))
            .and_then(|v| v.checked_add(cache_write))
            .ok_or_else(invalid)?;
        if sum != total {
            return Err(invalid());
        }
        Ok(Self {
            input,
            output,
            cache_read,
            cache_write,
            total,
        })
    }

    pub(crate) fn from_assistant(assistant: &NativeAssistantV1) -> Option<Self> {
        let usage = &assistant.usage;
        let sum = usage
            .input
            .checked_add(usage.output)?
            .checked_add(usage.cache_read)?
            .checked_add(usage.cache_write)?;
        if sum != usage.total {
            return None;
        }
        Some(Self {
            input: usage.input,
            output: usage.output,
            cache_read: usage.cache_read,
            cache_write: usage.cache_write,
            total: usage.total,
        })
    }

    pub(crate) fn to_json(&self) -> Value {
        json!({
            "v": 1,
            "present": true,
            "input": self.input,
            "output": self.output,
            "cache_read": self.cache_read,
            "cache_write": self.cache_write,
            "total": self.total,
        })
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct ClosedModelTurnErrorV1 {
    pub code: &'static str,
    pub message: &'static str,
}

impl ClosedModelTurnErrorV1 {
    pub(crate) fn to_json(self) -> Value {
        json!({"v": 1, "code": self.code, "message": self.message})
    }

    pub(crate) fn invalid_request() -> Self {
        Self {
            code: "invalid_request",
            message: "the model request is malformed",
        }
    }
    pub(crate) fn payload_too_large() -> Self {
        Self {
            code: "payload_too_large",
            message: "the model request exceeds its bound",
        }
    }
    pub(crate) fn route_unavailable() -> Self {
        Self {
            code: "route_unavailable",
            message: "the model route is not available",
        }
    }
    pub(crate) fn auth_unavailable() -> Self {
        Self {
            code: "auth_unavailable",
            message: "the model authentication is not available",
        }
    }
    pub(crate) fn unsupported_transport() -> Self {
        Self {
            code: "unsupported_transport",
            message: "the model transport is not supported",
        }
    }
    pub(crate) fn unsupported_content() -> Self {
        Self {
            code: "unsupported_content",
            message: "the model content is not supported",
        }
    }
    pub(crate) fn result_refused() -> Self {
        Self {
            code: "result_refused",
            message: "the model result is not usable",
        }
    }
    pub(crate) fn outcome_unknown() -> Self {
        Self {
            code: "outcome_unknown",
            message: "the model outcome is unknown and remains reserved",
        }
    }
}

/// The upstream-owned billing projection. No local bill and no USD
/// conversion of Pi's floating cost.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct NativeBillingProjectionV1 {
    pub route_kind: &'static str,
    pub status: &'static str,
}

impl NativeBillingProjectionV1 {
    pub(crate) const NOT_DISPATCHED: Self = Self {
        route_kind: "subscription",
        status: "not_dispatched",
    };
    pub(crate) const UPSTREAM_OWNED: Self = Self {
        route_kind: "subscription",
        status: "upstream_owned",
    };
    pub(crate) const UNKNOWN: Self = Self {
        route_kind: "subscription",
        status: "unknown",
    };

    pub(crate) fn to_json(self) -> Value {
        json!({"route_kind": self.route_kind, "status": self.status})
    }
}
