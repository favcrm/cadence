use super::*;

pub(super) fn tool_groups_for_mcp_tool(
    name: &str,
    is_platform_tool: bool,
) -> &'static [&'static str] {
    if is_platform_tool {
        return &["catalog"];
    }
    match name {
        "wiki_search" | "wiki_read" => &["wiki"],
        "app_describe" | "app_skill" | "app_call" => &["apps"],
        "board_pending_actions"
        | "issue_show"
        | "issue_bundle"
        | "issue_request_review"
        | "delivery_request_enqueue"
        | "issue_set_fields"
        | "project_schema"
        | "project_financials_summary"
        | "project_variation_propose"
        | "project_quotation_draft"
        | "project_bill_submit" => &["board"],
        "issue_deliverable_submit" => &["board", "artifacts"],
        "app_run_artifact" => &["artifacts"],
        "private_app_prepare"
        | "private_app_status"
        | "private_app_apply"
        | "private_app_reconcile" => &["private_app"],
        _ => &[],
    }
}

pub(super) fn required_opt_in_group_for_mcp_tool(name: &str) -> Option<&'static str> {
    match name {
        "issue_deliverable_submit"
        | "issue_set_fields"
        | "project_variation_propose"
        | "project_quotation_draft"
        | "project_bill_submit" => Some("cadence_writes"),
        _ => None,
    }
}

pub(super) fn is_disabled_by_policy(
    name: &str,
    is_platform_tool: bool,
    policy: &BundleToolsPolicy,
) -> bool {
    let norm_name = name.trim().to_ascii_lowercase();
    let groups = tool_groups_for_mcp_tool(name, is_platform_tool);
    policy.disabled_tools.iter().any(|entry| {
        let norm = entry.trim().to_ascii_lowercase();
        norm == "*" || norm == norm_name || groups.iter().any(|g| *g == norm)
    })
}

pub(super) fn missing_opt_in_group(name: &str, policy: &BundleToolsPolicy) -> Option<&'static str> {
    let opt_in_group = required_opt_in_group_for_mcp_tool(name)?;
    let norm_name = name.trim().to_ascii_lowercase();
    let enabled = policy.enabled_tools.iter().any(|entry| {
        let norm = entry.trim().to_ascii_lowercase();
        norm == opt_in_group || norm == norm_name
    });
    (!enabled).then_some(opt_in_group)
}

pub(super) fn tool_allowed_by_policy(
    name: &str,
    is_platform_tool: bool,
    policy: &BundleToolsPolicy,
) -> bool {
    if name == "self" {
        return true;
    }
    if is_disabled_by_policy(name, is_platform_tool, policy) {
        return false;
    }
    if missing_opt_in_group(name, policy).is_some() {
        return false;
    }
    if matches!(name, "app_describe" | "app_skill" | "app_call")
        && matches!(policy.allowed_apps.as_deref(), Some([]))
    {
        return false;
    }
    true
}

pub(super) fn filter_tools_to_self_only(tools_val: Value) -> Value {
    let Some(items) = tools_val.as_array() else {
        return Value::Array(Vec::new());
    };
    let kept: Vec<Value> = items
        .iter()
        .filter(|entry| entry.get("name").and_then(Value::as_str) == Some("self"))
        .cloned()
        .collect();
    Value::Array(kept)
}

pub(super) fn filter_tools_by_policy(
    tools_val: Value,
    policy: Option<&BundleToolsPolicy>,
) -> Value {
    let Some(policy) = policy else {
        return tools_val;
    };
    let Some(items) = tools_val.as_array() else {
        return Value::Array(Vec::new());
    };
    let kept: Vec<Value> = items
        .iter()
        .filter(|entry| {
            let Some(name) = entry.get("name").and_then(Value::as_str) else {
                return false;
            };
            let is_platform_tool = !STATIC_TOOL_NAMES.contains(&name);
            tool_allowed_by_policy(name, is_platform_tool, policy)
        })
        .cloned()
        .collect();
    Value::Array(kept)
}

pub(super) fn check_tool_call_policy(
    name: &str,
    args: &Value,
    is_platform_tool: bool,
    policy: Option<&BundleToolsPolicy>,
) -> Result<()> {
    let Some(policy) = policy else {
        return Ok(());
    };
    if name == "self" {
        return Ok(());
    }
    if is_disabled_by_policy(name, is_platform_tool, policy) {
        return Err(Error::rejected(format!(
            "tool '{name}' is disabled by active Task Bundle tools policy"
        )));
    }
    if let Some(opt_in_group) = missing_opt_in_group(name, policy) {
        return Err(Error::rejected(format!(
            "tool '{name}' requires opt-in group '{opt_in_group}' in active Task Bundle enabled_tools"
        )));
    }
    if matches!(name, "app_describe" | "app_skill" | "app_call") {
        if let Some(allowed_apps) = policy.allowed_apps.as_deref() {
            if allowed_apps.is_empty() {
                return Err(Error::rejected(format!(
                    "tool '{name}' is disabled by active Task Bundle tools policy"
                )));
            }
            let requested = args
                .get("app")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty());
            let allowed = requested.is_some_and(|app| {
                let norm_app = app.to_ascii_lowercase();
                allowed_apps
                    .iter()
                    .any(|entry| entry.trim().to_ascii_lowercase() == norm_app)
            });
            if !allowed {
                return Err(Error::rejected(format!(
                    "app '{}' is not permitted by active Task Bundle allowed_apps policy",
                    requested.unwrap_or("<missing>")
                )));
            }
        }
    }
    Ok(())
}

pub(super) fn env_all_tools_enabled() -> bool {
    std::env::var("CADENCE_MCP_ALL_TOOLS").is_ok_and(|value| {
        matches!(
            value.trim(),
            "1" | "true" | "TRUE" | "yes" | "YES" | "on" | "ON"
        )
    })
}

pub(super) fn find_tools_definition() -> Value {
    json!({
        "name": "find_tools",
        "description": "Discover Cadence MCP tools permitted for this turn. Call with no arguments for a grouped overview, query to search by keyword, or id for one tool's full inputSchema. Run discovered tools with use_tool.",
        "inputSchema": {
            "type": "object",
            "properties": {
                "query": {"type": "string", "maxLength": 200},
                "id": {"type": "string", "maxLength": 200}
            },
            "additionalProperties": false
        }
    })
}

pub(super) fn use_tool_definition() -> Value {
    json!({
        "name": "use_tool",
        "description": "Execute one Cadence MCP tool discovered via find_tools by its exact id. args: JSON object matching the tool's inputSchema (a JSON object string is also accepted).",
        "inputSchema": {
            "type": "object",
            "properties": {
                "id": {"type": "string", "maxLength": 200},
                "args": {"type": ["object", "string"]}
            },
            "required": ["id"],
            "additionalProperties": false
        }
    })
}

pub(super) fn compact_advertised_tools(filtered_catalog: &Value) -> Value {
    let items = filtered_catalog
        .as_array()
        .map(Vec::as_slice)
        .unwrap_or(&[]);
    let self_tool = items
        .iter()
        .find(|entry| entry.get("name").and_then(Value::as_str) == Some("self"))
        .cloned();
    let has_other = items.iter().any(|entry| {
        entry
            .get("name")
            .and_then(Value::as_str)
            .is_some_and(|name| name != "self")
    });
    let mut advertised = Vec::new();
    if let Some(tool) = self_tool {
        advertised.push(tool);
    }
    if has_other {
        advertised.push(find_tools_definition());
        advertised.push(use_tool_definition());
    }
    Value::Array(advertised)
}

pub(super) fn tool_group_label(name: &str, is_platform_tool: bool) -> &'static str {
    if let Some(group) = tool_groups_for_mcp_tool(name, is_platform_tool)
        .first()
        .copied()
    {
        return group;
    }
    match name {
        "self" => "identity",
        "workspace_skill_show" => "skills",
        "memory_match" | "memory_propose" | "thread_search" => "memory",
        _ => "general",
    }
}

pub(super) fn catalog_summary(description: &str) -> String {
    let normalized = description.split_whitespace().collect::<Vec<_>>().join(" ");
    let first_sentence = normalized
        .split_once(". ")
        .map(|(head, _)| head)
        .unwrap_or(normalized.as_str());
    let mut chars = first_sentence.chars();
    let prefix: String = chars.by_ref().take(140).collect();
    if chars.next().is_some() {
        format!("{prefix}...")
    } else {
        prefix
    }
}

pub(super) fn execute_find_tools(args: &Value, filtered_catalog: &Value) -> Result<String> {
    let obj = args
        .as_object()
        .ok_or_else(|| Error::rejected("find_tools arguments must be an object"))?;
    if let Some(key) = obj.keys().find(|k| !matches!(k.as_str(), "query" | "id")) {
        return Err(Error::rejected(format!(
            "unexpected find_tools argument '{key}'"
        )));
    }
    let parse_opt = |key: &str| -> Result<Option<&str>> {
        match obj.get(key) {
            None | Some(Value::Null) => Ok(None),
            Some(Value::String(text)) => {
                if text.chars().count() > 200 {
                    return Err(Error::rejected(format!(
                        "find_tools '{key}' exceeds 200 characters"
                    )));
                }
                Ok(Some(text.as_str()))
            }
            Some(_) => Err(Error::rejected(format!(
                "find_tools '{key}' must be a string"
            ))),
        }
    };
    let query = parse_opt("query")?;
    let id = parse_opt("id")?;
    if query.is_some() && id.is_some() {
        return Err(Error::rejected("Pass a query or an id, not both."));
    }

    let items: Vec<&Value> = filtered_catalog
        .as_array()
        .map(Vec::as_slice)
        .unwrap_or(&[])
        .iter()
        .filter(|entry| {
            entry
                .get("name")
                .and_then(Value::as_str)
                .is_some_and(|n| n != "find_tools" && n != "use_tool")
        })
        .collect();

    if let Some(raw_id) = id {
        let wanted = raw_id.trim();
        if wanted.is_empty() {
            return Err(Error::rejected("find_tools id must not be empty"));
        }
        let found = items
            .into_iter()
            .find(|entry| entry.get("name").and_then(Value::as_str) == Some(wanted))
            .ok_or_else(|| Error::rejected(format!("tool '{wanted}' is not available")))?;
        return Ok(json!({ "tool": found }).to_string());
    }

    if let Some(raw_query) = query.map(str::trim).filter(|q| !q.is_empty()) {
        let terms: Vec<String> = raw_query
            .to_ascii_lowercase()
            .split(|ch: char| !ch.is_ascii_alphanumeric())
            .filter(|part| !part.is_empty())
            .take(12)
            .map(str::to_string)
            .collect();
        if terms.is_empty() {
            return Err(Error::rejected(
                "find_tools query must include searchable terms",
            ));
        }
        let mut all_hits: Vec<(usize, &str, Value)> = Vec::new();
        let mut any_hits: Vec<(usize, &str, Value)> = Vec::new();
        for entry in &items {
            let Some(name) = entry.get("name").and_then(Value::as_str) else {
                continue;
            };
            let desc = entry
                .get("description")
                .and_then(Value::as_str)
                .unwrap_or("");
            let is_platform = !STATIC_TOOL_NAMES.contains(&name);
            let group = tool_group_label(name, is_platform);
            let haystack = format!("{name} {group} {desc}").to_ascii_lowercase();
            let score = terms
                .iter()
                .filter(|term| haystack.contains(term.as_str()))
                .count();
            if score == 0 {
                continue;
            }
            let row = json!({
                "id": name,
                "group": group,
                "summary": catalog_summary(desc),
            });
            if score == terms.len() {
                all_hits.push((score, name, row));
            } else {
                any_hits.push((score, name, row));
            }
        }
        let mut selected = if !all_hits.is_empty() {
            all_hits
        } else {
            any_hits
        };
        selected.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| a.1.cmp(b.1)));
        let matches: Vec<Value> = selected
            .into_iter()
            .take(20)
            .map(|(_, _, row)| row)
            .collect();
        return Ok(json!({
            "matches": matches,
            "total_available": items.len(),
            "hint": "Call find_tools with id for the full inputSchema, then run it with use_tool."
        })
        .to_string());
    }

    let mut groups: BTreeMap<&'static str, Vec<Value>> = BTreeMap::new();
    let mut total = 0usize;
    for entry in items {
        let Some(name) = entry.get("name").and_then(Value::as_str) else {
            continue;
        };
        let desc = entry
            .get("description")
            .and_then(Value::as_str)
            .unwrap_or("");
        let is_platform = !STATIC_TOOL_NAMES.contains(&name);
        let group = tool_group_label(name, is_platform);
        groups.entry(group).or_default().push(json!({
            "id": name,
            "summary": catalog_summary(desc),
        }));
        total += 1;
    }
    Ok(json!({
        "groups": groups,
        "total": total,
        "hint": "Call find_tools with query to search or id for the full inputSchema, then run it with use_tool."
    })
    .to_string())
}

pub(super) fn parse_use_tool_args(args: &Value) -> Result<(String, Value)> {
    let obj = args
        .as_object()
        .ok_or_else(|| Error::rejected("use_tool arguments must be an object"))?;
    if let Some(key) = obj.keys().find(|k| !matches!(k.as_str(), "id" | "args")) {
        return Err(Error::rejected(format!(
            "unexpected use_tool argument '{key}'"
        )));
    }
    let raw_id = obj
        .get("id")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .ok_or_else(|| Error::rejected("use_tool requires non-empty string 'id'"))?;
    if raw_id.chars().count() > 200 {
        return Err(Error::rejected("use_tool 'id' exceeds 200 characters"));
    }
    if matches!(raw_id, "find_tools" | "use_tool") {
        return Err(Error::rejected(
            "use_tool cannot invoke discovery meta-tools",
        ));
    }
    let inner_args = match obj.get("args") {
        None | Some(Value::Null) => json!({}),
        Some(Value::Object(_)) => obj["args"].clone(),
        Some(Value::String(raw)) => {
            let parsed: Value = serde_json::from_str(raw)
                .map_err(|_| Error::rejected("use_tool args string must be valid JSON"))?;
            if !parsed.is_object() {
                return Err(Error::rejected("use_tool args must be a JSON object"));
            }
            parsed
        }
        Some(_) => return Err(Error::rejected("use_tool args must be a JSON object")),
    };
    Ok((raw_id.to_string(), inner_args))
}
