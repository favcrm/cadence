//! Static and deterministic generated MCP tool names shared with [`crate::adapter::codex`] and `cadence-ops`.

use sha2::{Digest, Sha256};

#[doc(hidden)]
pub const STATIC_TOOL_NAMES: [&str; 27] = [
    "self",
    "wiki_search",
    "wiki_read",
    "issue_show",
    "issue_bundle",
    "workspace_skill_show",
    "issue_request_review",
    "delivery_request_enqueue",
    "memory_match",
    "memory_propose",
    "thread_search",
    "app_run_artifact",
    "private_app_prepare",
    "private_app_status",
    "private_app_apply",
    "private_app_reconcile",
    "app_describe",
    "app_skill",
    "app_call",
    "board_pending_actions",
    "issue_deliverable_submit",
    "issue_set_fields",
    "project_schema",
    "project_financials_summary",
    "project_variation_propose",
    "project_quotation_draft",
    "project_bill_submit",
];

#[doc(hidden)]
pub fn mcp_name_part(value: &str) -> String {
    value
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '_' || c == '-' {
                c
            } else {
                '_'
            }
        })
        .collect()
}

#[doc(hidden)]
pub fn static_tool_names() -> &'static [&'static str] {
    &STATIC_TOOL_NAMES
}

/// Generated MCP names for one reviewed inventory, in one deterministic
/// order for every consumer.
#[doc(hidden)]
pub fn generated_tool_names<'a>(
    entries: impl Iterator<Item = (&'a str, &'a str, bool)>,
) -> Vec<(String, String, String)> {
    let mut used: std::collections::HashSet<String> = STATIC_TOOL_NAMES
        .iter()
        .map(|name| (*name).to_string())
        .collect();
    let mut out = Vec::new();
    for (platform, tool, direct) in entries {
        if !direct {
            continue;
        }
        let name = platform_tool_name(platform, tool, &mut used);
        out.push((name, platform.to_string(), tool.to_string()));
    }
    out
}

fn platform_tool_name(
    platform: &str,
    tool: &str,
    used: &mut std::collections::HashSet<String>,
) -> String {
    let base = format!("{}_{}", mcp_name_part(platform), mcp_name_part(tool));
    if used.insert(base.clone()) {
        return base;
    }
    let mut digest = Sha256::new();
    digest.update(platform.as_bytes());
    digest.update(b"\0");
    digest.update(tool.as_bytes());
    let hex = format!("{:x}", digest.finalize());
    let mut attempt = 0u32;
    loop {
        let suffix = match attempt {
            0 => format!("_{}", &hex[..6]),
            attempt => format!("_{}_{attempt}", &hex[..6]),
        };
        let room = 64usize.saturating_sub(suffix.len());
        let stem: String = base.chars().take(room).collect();
        let candidate = format!("{stem}{suffix}");
        if used.insert(candidate.clone()) {
            return candidate;
        }
        attempt = attempt.saturating_add(1);
    }
}
