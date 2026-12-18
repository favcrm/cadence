use super::*;

pub(super) type RpcParse = fn(&Value) -> Result<(&'static str, Value)>;

/// The tools that call the daemon in-process: each maps to exactly one RPC.
pub(super) fn rpc_tool(name: &str) -> Option<RpcParse> {
    match name {
        "memory_match" => Some(memory_match_params),
        "memory_propose" => Some(memory_propose_params),
        "thread_search" => Some(thread_search_params),
        "issue_deliverable_submit" => Some(deliverable_submit_params),
        "issue_set_fields" => Some(issue_set_fields_params),
        "project_schema" => Some(project_schema_params),
        "project_financials_summary" => Some(project_financials_summary_params),
        "project_variation_propose" => Some(project_variation_propose_params),
        "project_quotation_draft" => Some(project_quotation_draft_params),
        "project_bill_submit" => Some(project_bill_submit_params),
        _ => None,
    }
}

pub(super) fn pass_allowed(
    rpc: &'static str,
    args: &Value,
    allowed: &[&str],
    required: &[&str],
) -> Result<(&'static str, Value)> {
    let obj = tool_object(args, allowed)?;
    for req in required {
        if !obj.contains_key(*req) || obj.get(*req).is_some_and(Value::is_null) {
            return Err(Error::rejected(format!(
                "missing required tool argument '{req}'"
            )));
        }
    }
    Ok((rpc, Value::Object(obj.clone())))
}

pub(super) fn deliverable_submit_params(args: &Value) -> Result<(&'static str, Value)> {
    pass_allowed(
        "issue_deliverable_submit",
        args,
        &["id", "summary", "artifact"],
        &["id", "summary"],
    )
}

pub(super) fn issue_set_fields_params(args: &Value) -> Result<(&'static str, Value)> {
    pass_allowed(
        "issue_set_fields",
        args,
        &["id", "custom_fields", "due_date", "start_date", "work_type"],
        &["id"],
    )
}

pub(super) fn project_schema_params(args: &Value) -> Result<(&'static str, Value)> {
    pass_allowed("project_schema", args, &["project"], &["project"])
}

pub(super) fn project_financials_summary_params(args: &Value) -> Result<(&'static str, Value)> {
    pass_allowed(
        "project_financials_summary",
        args,
        &["project"],
        &["project"],
    )
}

pub(super) fn project_variation_propose_params(args: &Value) -> Result<(&'static str, Value)> {
    pass_allowed(
        "project_variation_propose",
        args,
        &[
            "project",
            "title",
            "cost_code",
            "revenue_delta_minor",
            "cost_delta_minor",
            "task_id",
        ],
        &["project", "title", "cost_code"],
    )
}

pub(super) fn project_quotation_draft_params(args: &Value) -> Result<(&'static str, Value)> {
    pass_allowed(
        "project_quotation_draft",
        args,
        &[
            "project",
            "direction",
            "title",
            "amount_minor",
            "vendor_name",
            "trade",
            "cost_code",
            "template_name",
            "note",
            "task_id",
        ],
        &["project", "direction", "title", "amount_minor"],
    )
}

pub(super) fn project_bill_submit_params(args: &Value) -> Result<(&'static str, Value)> {
    pass_allowed(
        "project_bill_submit",
        args,
        &[
            "project",
            "title",
            "amount_minor",
            "direction",
            "vendor_name",
            "cost_code",
            "milestone_id",
            "due_date",
            "po_match",
            "verified_match",
            "flag_note",
            "task_id",
        ],
        &["project", "title", "amount_minor"],
    )
}

/// `thread_search`: the query or hit handle and its bounds, plus an
/// optional turn pair. An agent, thread or conversation argument is refused
/// by name; the daemon also refuses them.
pub(super) fn thread_search_params(args: &Value) -> Result<(&'static str, Value)> {
    let object = tool_object(
        args,
        &[
            "query", "limit", "around", "before", "after", "message", "token",
        ],
    )?;
    let number = |key: &str| -> Result<Option<u64>> {
        match object.get(key) {
            None => Ok(None),
            Some(value) => value.as_u64().map(Some).ok_or_else(|| {
                Error::rejected(format!("tool argument '{key}' must be a whole number"))
            }),
        }
    };
    let mut params = crate::thread_search::request(
        tool_str(object, "query")?,
        tool_str(object, "around")?,
        number("limit")?,
        number("before")?,
        number("after")?,
    );
    match (tool_str(object, "message")?, tool_str(object, "token")?) {
        (Some(message), Some(token)) => {
            params["message"] = json!(message);
            params["token"] = json!(token);
        }
        (None, None) => {}
        _ => {
            return Err(Error::rejected(
                "thread_search takes message and token together, or neither",
            ))
        }
    }
    Ok(("thread_search", params))
}

/// An object whose keys are all in `allowed`, so a `project`, `role`,
/// `provider` or `alias` argument is refused by name.
pub(super) fn tool_object<'a>(args: &'a Value, allowed: &[&str]) -> Result<&'a Map<String, Value>> {
    let object = args
        .as_object()
        .ok_or_else(|| Error::rejected("tool arguments must be an object"))?;
    if let Some(key) = object.keys().find(|key| !allowed.contains(&key.as_str())) {
        return Err(Error::rejected(format!("unexpected tool argument '{key}'")));
    }
    Ok(object)
}

pub(super) fn tool_strings(object: &Map<String, Value>, key: &str) -> Result<Vec<String>> {
    match object.get(key) {
        None => Ok(Vec::new()),
        Some(Value::Array(items)) => items
            .iter()
            .map(|item| {
                item.as_str().map(str::to_owned).ok_or_else(|| {
                    Error::rejected(format!("tool argument '{key}' must be an array of strings"))
                })
            })
            .collect(),
        Some(_) => Err(Error::rejected(format!(
            "tool argument '{key}' must be an array of strings"
        ))),
    }
}

pub(super) fn tool_str<'a>(object: &'a Map<String, Value>, key: &str) -> Result<Option<&'a str>> {
    match object.get(key) {
        None => Ok(None),
        Some(Value::String(value)) if !value.is_empty() => Ok(Some(value)),
        Some(_) => Err(Error::rejected(format!(
            "tool argument '{key}' must be a non-empty string"
        ))),
    }
}

pub(super) fn memory_match_params(args: &Value) -> Result<(&'static str, Value)> {
    let object = tool_object(args, &["paths", "components", "tags", "message", "token"])?;
    let mut params = crate::memory::cli::turn_match_params(
        &tool_strings(object, "components")?,
        &tool_strings(object, "paths")?,
        &tool_strings(object, "tags")?,
    );
    match (tool_str(object, "message")?, tool_str(object, "token")?) {
        (Some(message), Some(token)) => {
            params["message"] = json!(message);
            params["token"] = json!(token);
        }
        (None, None) => {}
        _ => {
            return Err(Error::rejected(
                "memory_match takes message and token together, or neither",
            ))
        }
    }
    Ok(("memory_match", params))
}

pub(super) fn memory_propose_params(args: &Value) -> Result<(&'static str, Value)> {
    let object = tool_object(
        args,
        &[
            "kind",
            "text",
            "source",
            "confidence",
            "id",
            "nature",
            "scope_paths",
            "scope_components",
            "scope_providers",
            "scope_tags",
            "scope_project",
            "message",
            "token",
        ],
    )?;
    let required = |key: &str| {
        tool_str(object, key)?
            .ok_or_else(|| Error::rejected(format!("required string argument '{key}' is missing")))
    };
    let scope_project = match object.get("scope_project") {
        None => false,
        Some(Value::Bool(value)) => *value,
        Some(_) => {
            return Err(Error::rejected(
                "tool argument 'scope_project' must be a boolean",
            ))
        }
    };
    let scope = crate::memory::Scope {
        components: tool_strings(object, "scope_components")?,
        paths: tool_strings(object, "scope_paths")?,
        providers: tool_strings(object, "scope_providers")?,
        tags: tool_strings(object, "scope_tags")?,
        project: scope_project,
    };
    // The CLI's own defaults for what this tool does not expose.
    let mut params = crate::memory::cli::propose_params(&crate::memory::cli::Proposal {
        project: None,
        kind: required("kind")?,
        scope: &scope,
        source: Some(required("source")?),
        confidence: tool_str(object, "confidence")?,
        from: None,
        text: Some(required("text")?),
        id: tool_str(object, "id")?,
        nature: tool_str(object, "nature")?.unwrap_or("judgement"),
        audience: "project",
        roles: &[],
        evidence_refs: &[],
        verification_condition: None,
    });
    // Only to name one turn when the agent holds several; the daemon checks
    // the pair against its own running turns.
    match (tool_str(object, "message")?, tool_str(object, "token")?) {
        (Some(message), Some(token)) => {
            params["message"] = json!(message);
            params["token"] = json!(token);
        }
        (None, None) => {}
        _ => {
            return Err(Error::rejected(
                "memory_propose takes message and token together, or neither",
            ))
        }
    }
    Ok(("memory_propose", params))
}

pub(super) fn tool_u64(object: &Map<String, Value>, key: &str) -> Result<Option<u64>> {
    match object.get(key) {
        None => Ok(None),
        Some(Value::Number(n)) => n
            .as_u64()
            .ok_or_else(|| {
                Error::rejected(format!(
                    "tool argument '{key}' must be a non-negative integer"
                ))
            })
            .map(Some),
        Some(_) => Err(Error::rejected(format!(
            "tool argument '{key}' must be a non-negative integer"
        ))),
    }
}
