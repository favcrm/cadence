//! Scoped Cadence tools for a managed Codex endpoint.
//!
//! Codex starts local MCP servers outside its command sandbox. This process
//! remains a descendant of the enrolled provider, so the daemon derives the
//! caller from SO_PEERCRED and /proc ancestry. `self`, `app_run_artifact`,
//! `memory_match`, `memory_propose` and `thread_search` call one named daemon
//! RPC each in this process, with fixed fields; none is a general RPC tool,
//! and none spawns a CLI child that would carry a turn token in argv. The
//! memory tools never send a project, role or provider: the daemon takes them
//! from the caller's own running issue turn (CAD-2662). `thread_search` never
//! names an agent, thread or conversation: the daemon searches the caller's
//! own running turn's conversation (CAD-2663). The other tools still run the Cadence
//! CLI as children of this process, which keeps the same enrolled ancestry.

use std::collections::{BTreeMap, VecDeque};
use std::io::{BufRead, Write};
use std::path::Path;
use std::process::Command;
use std::sync::mpsc;
use std::time::{Duration, Instant};

use serde_json::{json, Map, Value};
use sha2::{Digest, Sha256};

use crate::error::{Error, Result};
use crate::local_assignment::reporting::BundleToolsPolicy;
use crate::private_app_update::{
    valid_generation, valid_install_id, valid_package_ref, valid_sha256_prefixed,
};

const TOOL_DEADLINE: Duration = Duration::from_secs(35);
const ELICIT_WAIT_DEADLINE: Duration = Duration::from_secs(120);
const MAX_ELICIT_BUFFERED_LINES: usize = 32;
const PRIVATE_APP_WAKE_TIMEOUT_SECS: u64 = 60;
const OUTPUT_LIMIT: usize = 512 * 1024;

pub fn run(state_dir: &Path) -> Result<i32> {
    let alias = std::env::var("CADENCE_ALIAS")
        .map_err(|_| Error::rejected("Cadence agent MCP requires CADENCE_ALIAS"))?;
    // Discovery is best effort and happens only after `initialize` has been
    // answered: the managed client allows ten seconds to start the server,
    // and a stalled daemon must not cost it even the static tools.
    let mut discovered: Option<Vec<PlatformTool>> = None;
    let mut elicitation_url_supported = false;
    let mut next_server_rpc_id: u64 = 1;
    let (tx_line, rx_line) = mpsc::sync_channel::<String>(64);
    std::thread::spawn(move || {
        let stdin = std::io::stdin();
        for line in stdin.lock().lines() {
            let Ok(line) = line else { break };
            if tx_line.send(line).is_err() {
                break;
            }
        }
    });
    let mut pending_inbound: VecDeque<String> = VecDeque::new();
    let mut stdout = std::io::stdout().lock();
    while let Some(line) = next_inbound_line(&mut pending_inbound, &rx_line) {
        let Ok(request) = serde_json::from_str::<Value>(&line) else {
            continue;
        };
        let Some(id) = request.get("id").cloned() else {
            continue;
        };
        if request.get("method").is_none() {
            continue;
        }
        let response = match request["method"].as_str() {
            Some("initialize") => {
                elicitation_url_supported = supports_url_elicitation(&request);
                json!({"jsonrpc":"2.0","id":id,"result":{
                    "protocolVersion":request.pointer("/params/protocolVersion")
                        .and_then(Value::as_str).unwrap_or("2025-11-25"),
                    "capabilities":{"tools":{}},
                    "serverInfo":{"name":"cadence-agent","version":cadence_agent::HOST_VERSION}
                }})
            }
            Some("tools/list") => {
                let list = discovered.get_or_insert_with(|| platform_tools(state_dir));
                let filtered = match resolve_active_bundle_tools_policy(state_dir, &alias) {
                    Ok(policy) => filter_tools_by_policy(tools(&*list), policy.as_ref()),
                    Err(_) => filter_tools_to_self_only(tools(&*list)),
                };
                let advertised = if env_all_tools_enabled() {
                    filtered
                } else {
                    compact_advertised_tools(&filtered)
                };
                json!({"jsonrpc":"2.0","id":id,"result":{"tools":advertised}})
            }
            Some("tools/call") => {
                let name = request
                    .pointer("/params/name")
                    .and_then(Value::as_str)
                    .unwrap_or("");
                let args = request
                    .pointer("/params/arguments")
                    .cloned()
                    .unwrap_or(json!({}));
                let result = dispatch_tools_call(
                    state_dir,
                    &alias,
                    name,
                    &args,
                    &mut discovered,
                    elicitation_url_supported,
                    &mut next_server_rpc_id,
                    &mut stdout,
                    &mut pending_inbound,
                    &rx_line,
                );
                match result {
                    Ok(text) => json!({"jsonrpc":"2.0","id":id,"result":{
                        "content":[{"type":"text","text":text}]
                    }}),
                    Err(error) => json!({"jsonrpc":"2.0","id":id,"result":{
                        "content":[{"type":"text","text":error.to_string()}],
                        "isError":true
                    }}),
                }
            }
            _ => json!({"jsonrpc":"2.0","id":id,"error":{
                "code":-32601,"message":"method not found"
            }}),
        };
        if writeln!(stdout, "{response}")
            .and_then(|()| stdout.flush())
            .is_err()
        {
            break;
        }
    }
    Ok(0)
}

fn tools(platform_tools: &[PlatformTool]) -> Value {
    let mut tools = json!([
        {"name":"self","description":"Show your Cadence identity and your own held turns. Each running entry is {id, turn_id, task} for this endpoint only. Use id as message and turn_id as token with app_run_artifact.",
         "inputSchema":{"type":"object","properties":{},"additionalProperties":false}},
        {"name":"wiki_search","description":"Lexical search of wiki pages visible to your Cadence identity. Not semantic: every token in q must appear (AND); punctuation splits tokens; only the first 12 tokens are used; q is at most 256 bytes. A full question usually matches nothing, so pass scoped keywords instead: the vendor, product or entity, the operation or field name, and the exact identifier, version or number from the question (e.g. '<vendor> <operation>', '<product> <field> <version>'). Drop filler words. Use path to limit to a collection you are authorized for (an organization/global folder, a project folder such as projects/<key>, or a private folder your identity may read); do not narrow by default. Results are candidates, not evidence: wiki_read each source before answering, and an empty result is not proof of absence.",
         "inputSchema":{"type":"object","properties":{
             "q":{"type":"string","description":"Scoped keywords; all tokens must match; first 12 tokens only."},
             "path":{"type":"string","description":"Optional authorized wiki folder prefix, e.g. global, projects/<key>, or global/pms/eva."}},
             "required":["q"],"additionalProperties":false}},
        {"name":"wiki_read","description":"Read a visible wiki page with its canonical path and original revision. Cite that path and revision, plus the section or PDF page when known. A full page whose JSON line would exceed the native tool line bound (50000 bytes) must be read with offset and bytes. Pass the returned rev on every later range of that page; a different revision is refused and returns no body. offset is a UTF-8 byte index, bytes is the exclusive length, and the reply's range is the exact slice.",
         "inputSchema":{"type":"object","properties":{
             "path":{"type":"string"},
             "offset":{"type":"integer","minimum":0,"description":"UTF-8 byte offset into the original. Omit for the start, or for a full read when the page fits."},
             "bytes":{"type":"integer","minimum":0,"description":"Maximum original bytes. Omit to take the longest slice that fits the line bound."},
             "rev":{"type":"string","description":"Original revision from an earlier range of this page. Required on every range after the first."}},
             "required":["path"],"additionalProperties":false}},
        {"name":"issue_show","description":"Read one Cadence issue by ID.",
         "inputSchema":{"type":"object","properties":{"id":{"type":"string"}},
             "required":["id"],"additionalProperties":false}},
        {"name":"issue_bundle","description":"Read the unified cadence-task-bundle.v1 payload (ticket, resolved agent profile, tools, approved skills, bounded memory, company context, subagent policy) for one Cadence issue by ID.",
         "inputSchema":{"type":"object","properties":{
             "id":{"type":"string"},
             "profile_id":{"type":"string","description":"Optional hosted profile id (ap_…) to resolve instead of the ticket owner."}},
             "required":["id"],"additionalProperties":false}},
        {"name":"workspace_skill_show","description":"Read one workspace skill's approved SKILL.md and references on demand (untrusted guidance; use for progressive disclosure after reading a Task Bundle skill manifest).",
         "inputSchema":{"type":"object","properties":{
             "name":{"type":"string","description":"Workspace skill name (for example 'cadence' or 'tdd-strict')."}},
             "required":["name"],"additionalProperties":false}},
        {"name":"issue_request_review","description":"Request hosted assigned reviews for an exact PR head on a Cadence issue. Never approves or merges.",
         "inputSchema":{"type":"object","properties":{
             "id":{"type":"string","description":"Issue id (for example CAD-42)."},
             "project":{"type":"string","description":"Lowercase project key (for example cadence)."},
             "repo":{"type":"string","description":"Repository slug owner/name."},
             "pr":{"type":"integer","minimum":1,"description":"Pull request number."},
             "head":{"type":"string","description":"Full 40-character lowercase hex commit SHA."}},
             "required":["id","project","repo","pr","head"],"additionalProperties":false}},
        {"name":"delivery_request_enqueue","description":"Stage an exact-head operator approval request (apr_*) when checks and reviews pass, and prompt the operator via MCP URL elicitation (if supported) or CLI command. Never approves or merges on its own.",
         "inputSchema":{"type":"object","properties":{
             "project":{"type":"string","description":"Lowercase project key (for example cadence)."},
             "issue":{"type":"string","description":"Issue id (for example CAD-3060)."},
             "repo":{"type":"string","description":"Repository slug owner/name."},
             "pr":{"type":"integer","minimum":1,"description":"Pull request number."},
             "head":{"type":"string","description":"Full 40-character lowercase hex commit SHA."},
             "actions":{"type":"array","items":{"type":"string","enum":["accept-revise","approve","enqueue"]},"description":"Operator actions requested on this exact head (defaults to [\"approve\",\"enqueue\"])."},
             "summary":{"type":"string","maxLength":200,"description":"Short human-facing summary shown on the approval prompt (1..=200 UTF-8 bytes, no control characters)."}},
             "required":["project","issue","repo","pr","head"],"additionalProperties":false}},
        {"name":"memory_match","description":MEMORY_MATCH_DESCRIPTION,
         "inputSchema":{"type":"object","properties":{
             "paths":{"type":"array","items":{"type":"string"},"description":"Repo-relative paths or globs you are now working on (src/adapter/**). Optional."},
             "components":{"type":"array","items":{"type":"string"},"description":"Project components you are now working in. Optional."},
             "tags":{"type":"array","items":{"type":"string"},"description":"Issue tags that now apply. Optional."},
             "message":{"type":"string","description":"Only when you hold several turns: the id from self."},
             "token":{"type":"string","description":"Only with message: that turn's turn_id from self."}},
             "additionalProperties":false}},
        {"name":"memory_propose","description":MEMORY_PROPOSE_DESCRIPTION,
         "inputSchema":{"type":"object","properties":{
             "kind":{"type":"string","enum":["rule","gotcha","decision","recipe"]},
             "text":{"type":"string","description":"The fact on the first line, then **Why:** and **How to apply:** sections."},
             "source":{"type":"string","description":"Where it was learned: an issue id, note path or commit."},
             "confidence":{"type":"string","enum":["low","medium","high"]},
             "id":{"type":"string","description":"Optional slug; otherwise taken from the fact's first line."},
             "nature":{"type":"string","enum":["judgement","mechanical"]},
             "scope_paths":{"type":"array","items":{"type":"string"},"description":"Repo-relative globs the lesson applies to."},
             "scope_components":{"type":"array","items":{"type":"string"}},
             "scope_providers":{"type":"array","items":{"type":"string"}},
             "scope_tags":{"type":"array","items":{"type":"string"}},
             "scope_project":{"type":"boolean","description":"The lesson applies to every task in the project."},
             "message":{"type":"string","description":"Only when you hold several turns: the id from self."},
             "token":{"type":"string","description":"Only with message: that turn's turn_id from self."}},
             "required":["kind","text","source"],"additionalProperties":false}},
        {"name":"thread_search","description":THREAD_SEARCH_DESCRIPTION,
         "inputSchema":{"type":"object","properties":{
             "query":{"type":"string","description":"An exact phrase, or up to 6 words. Omit when you pass around."},
             "limit":{"type":"integer","minimum":1,"maximum":10,"description":"Most hits to return (default 5). Only with query."},
             "around":{"type":"string","description":"A hit's handle from an earlier search: read the entries just before and after it."},
             "before":{"type":"integer","minimum":0,"maximum":6,"description":"Entries before the hit (default 3). Only with around."},
             "after":{"type":"integer","minimum":0,"maximum":6,"description":"Entries after the hit (default 3). Only with around."},
             "message":{"type":"string","description":"Only when you hold several turns: the id from self."},
             "token":{"type":"string","description":"Only with message: that turn's turn_id from self."}},
             "additionalProperties":false}},
        {"name":"app_run_artifact","description":"Read one text dependency artifact for your current assigned app turn. Required strings: artifact_id from the kickoff, plus message and token equal to the id and turn_id from self. Alias, provider, path, and command are refused.",
         "inputSchema":{"type":"object","properties":{
             "artifact_id":{"type":"string"},
             "message":{"type":"string"},
             "token":{"type":"string"}},
             "required":["artifact_id","message","token"],"additionalProperties":false}},
        {"name":"private_app_prepare","description":"Stage a private app ZIP package (using kickoff package_ref or a tagged public GitHub release .zip URL) and request owner review or routine-policy preparation without installing it directly. Re-call with the same request_id if the outcome is uncertain.",
         "inputSchema":{"type":"object","properties":{
             "package_ref":{"type":"string","description":"Turn-assigned private app package reference from your kickoff."},
             "url":{"type":"string","description":"Public tagged GitHub release .zip URL (https://github.com/...)."},
             "install_id":{"type":"string","description":"Target installed private app id (install_...) when updating."},
             "expected_digest":{"type":"string","description":"Expected current installed sha256:... digest when updating (requires install_id)."},
             "expected_generation":{"type":"string","description":"Expected current catalog generation when updating (requires install_id)."},
             "request_id":{"type":"string","description":"Optional idempotency key; deterministically derived when omitted."}},
             "additionalProperties":false}},
        {"name":"private_app_status","description":"Read the current state of your private app review request.",
         "inputSchema":{"type":"object","properties":{
             "id":{"type":"string","description":"Private app review ID (par_...)."}},
             "required":["id"],"additionalProperties":false}},
        {"name":"private_app_apply","description":"Apply a private app review under exact owner authorization or an active patch update policy. On an uncertain outcome, call private_app_reconcile with id before retrying.",
         "inputSchema":{"type":"object","properties":{
             "id":{"type":"string","description":"Private app review ID (par_...)."},
             "digest":{"type":"string","description":"Reviewed app package sha256:... digest."},
             "zip_sha256":{"type":"string","description":"Reviewed ZIP sha256:... digest."}},
             "required":["id","digest","zip_sha256"],"additionalProperties":false}},
        {"name":"private_app_reconcile","description":"Read the authoritative outcome of a private app review or apply without replaying it.",
         "inputSchema":{"type":"object","properties":{
             "id":{"type":"string","description":"Private app review ID (par_...)."}},
             "required":["id"],"additionalProperties":false}},
        {"name":"app_describe","description":"Describe an installed workspace app's callable operations and skills in the hosted workspace.",
         "inputSchema":{"type":"object","properties":{
             "app":{"type":"string","description":"Installed app slug (for example 'waba')."}},
             "required":["app"],"additionalProperties":false}},
        {"name":"app_skill","description":"Read one named skill guide packaged in an installed workspace app.",
         "inputSchema":{"type":"object","properties":{
             "app":{"type":"string","description":"Installed app slug (for example 'waba')."},
             "skill":{"type":"string","description":"Skill name listed by app_describe."}},
             "required":["app","skill"],"additionalProperties":false}},
        {"name":"app_call","description":"Invoke a callable operation on an installed hosted app (such as 'waba'). Read and draft verbs run directly when permitted; external sends and WhatsApp lifecycle mutations stage into the owner's Home queue (check board_pending_actions, and inspect status rather than retrying uncertain outcomes).",
         "inputSchema":{"type":"object","properties":{
             "app":{"type":"string","description":"Installed app slug (for example 'waba')."},
             "operation":{"type":"string","description":"Callable operation name from app_describe."},
             "args":{"type":"object","description":"Operation argument object (passed serialized to the app operation)."},
             "reason":{"type":"string","description":"Optional short owner-facing reason when staging a write or send."},
             "request_id":{"type":"string","description":"Optional idempotency key; deterministically derived when omitted."}},
             "required":["app","operation"],"additionalProperties":false}},
        {"name":"board_pending_actions","description":"List or inspect staged actions awaiting or decided by the owner in Home (read-only).",
         "inputSchema":{"type":"object","properties":{
             "id":{"type":"string","description":"Optional staged action id."},
             "status":{"type":"string","enum":["pending","approved","denied"],"description":"Optional status filter."}},
             "additionalProperties":false}},
        {"name":"issue_deliverable_submit","description":"Submit a structured deliverable on an assigned task (bumps version and moves task to review; never approves).",
         "inputSchema":{"type":"object","properties":{
             "id":{"type":"string","description":"Task/issue id (for example MKT-12)."},
             "summary":{"type":"string","description":"Concise human-readable summary of the finished deliverable."},
             "artifact":{"type":"string","description":"Optional attached artifact filename."}},
             "required":["id","summary"],"additionalProperties":false}},
        {"name":"project_schema","description":"Read a project's preset, stages, curated custom_fields, milestones, and financials flag.",
         "inputSchema":{"type":"object","properties":{
             "project":{"type":"string","description":"Project key."}},
             "required":["project"],"additionalProperties":false}},
        {"name":"issue_set_fields","description":"Set curated business fields (custom_fields, due_date, start_date, work_type) on an admitted task. Pass an empty string value for a custom_fields key to clear it.",
         "inputSchema":{"type":"object","properties":{
             "id":{"type":"string","description":"Task/issue id (for example MKT-12)."},
             "custom_fields":{"type":"object","additionalProperties":{"type":"string"},"description":"Map of preset custom field keys to string values (empty string removes a key)."},
             "due_date":{"type":"string","description":"Optional ISO due date (YYYY-MM-DD) or empty string to clear."},
             "start_date":{"type":"string","description":"Optional ISO start date (YYYY-MM-DD) or empty string to clear."},
             "work_type":{"type":"string","description":"Optional work type slug or empty string to clear."}},
             "required":["id"],"additionalProperties":false}},
        {"name":"project_financials_summary","description":"Read a project's budget lines, variations, quotations, invoices/bills, vendors, and margin KPIs.",
         "inputSchema":{"type":"object","properties":{
             "project":{"type":"string","description":"Project key."}},
             "required":["project"],"additionalProperties":false}},
        {"name":"project_variation_propose","description":"Propose a change-order variation on a project (always starts pending; requires owner approval).",
         "inputSchema":{"type":"object","properties":{
             "project":{"type":"string"},
             "title":{"type":"string"},
             "cost_code":{"type":"string"},
             "revenue_delta_minor":{"type":"integer"},
             "cost_delta_minor":{"type":"integer"},
             "task_id":{"type":"string"}},
             "required":["project","title","cost_code"],"additionalProperties":false}},
        {"name":"project_quotation_draft","description":"Draft a client quotation or record a vendor quote for comparison (never sends or awards).",
         "inputSchema":{"type":"object","properties":{
             "project":{"type":"string"},
             "direction":{"type":"string","enum":["client_quote","vendor_quote"]},
             "title":{"type":"string"},
             "amount_minor":{"type":"integer"},
             "vendor_name":{"type":"string"},
             "trade":{"type":"string"},
             "cost_code":{"type":"string"},
             "template_name":{"type":"string"},
             "note":{"type":"string"},
             "task_id":{"type":"string"}},
             "required":["project","direction","title","amount_minor"],"additionalProperties":false}},
        {"name":"project_bill_submit","description":"Record a vendor bill with 3-way match status or a milestone invoice schedule item (never approves or pays).",
         "inputSchema":{"type":"object","properties":{
             "project":{"type":"string"},
             "title":{"type":"string"},
             "amount_minor":{"type":"integer"},
             "direction":{"type":"string","enum":["vendor_bill","client_invoice"]},
             "vendor_name":{"type":"string"},
             "cost_code":{"type":"string"},
             "milestone_id":{"type":"string"},
             "due_date":{"type":"string"},
             "po_match":{"type":"boolean"},
             "verified_match":{"type":"boolean"},
             "flag_note":{"type":"string"},
             "task_id":{"type":"string"}},
             "required":["project","title","amount_minor"],"additionalProperties":false}}
    ]);
    if let Some(array) = tools.as_array_mut() {
        for tool in platform_tools {
            array.push(json!({
                "name": tool.name,
                "description": if tool.connected_read {
                    format!(
                        "{} (platform {}, effect {}). Runs through the Cadence platform gate; \
                         the caller is this connection. Requires `connection` (the provider's \
                         connection id) and `max_charge` (USD micro-units you accept for this \
                         read); every other property is the provider's own input.",
                        tool.description, tool.platform, tool.effect
                    )
                } else {
                    format!(
                        "{} (platform {}, effect {}). Runs through the Cadence platform gate; the caller is this connection.",
                        tool.description, tool.platform, tool.effect
                    )
                },
                "inputSchema": {"type":"object","properties":{},"additionalProperties":true}
            }));
        }
    }
    tools
}

/// One reviewed adapter tool exposed to the agent. Only tools the adapter
/// can execute through `platform_call` are listed; an app-run-only tool is
/// not offered as a promise this surface cannot keep.
struct PlatformTool {
    name: String,
    platform: String,
    tool: String,
    description: String,
    effect: String,
    /// CAD-1974: the call must state the connection it reads and the ceiling
    /// it accepts. They travel as control arguments, never inside the
    /// provider's own input object.
    connected_read: bool,
}

/// When to look up lessons. The Codex developer instructions
/// (`adapter::codex`) say the same in their own words.
const MEMORY_MATCH_DESCRIPTION: &str = "Project lessons that apply to your current task: \
    the same reviewed selection your kickoff was given, recomputed now. Call it at the start \
    of a task, whenever the scope changes (a new path, component or tag), and before you \
    repeat an approach that already failed. Pass the paths, components or tags you are now \
    working on to widen the match within your task's project. The project, issue, role and \
    provider come from your own running turn and cannot be chosen. A stale or withheld \
    lesson is listed as slug and reason only. Each call is recorded.";

const MEMORY_PROPOSE_DESCRIPTION: &str = "Propose a project lesson you learned on this task: \
    a rule, gotcha, decision or recipe a later task should know. It is filed into your current \
    task's project as a proposal and goes through the same review as `cadence memory propose`; \
    it is never accepted by this call. Give a source (the issue id, note or commit) and a \
    scope (paths, components, providers, tags, or scope_project). Propose after you resolve \
    something a later task would otherwise rediscover.";

/// When to search the conversation — the tool description and the
/// continuity pack's line (CAD-2663) say the same thing.
const THREAD_SEARCH_DESCRIPTION: &str = "Search your own earlier conversation in this task for an \
    exact fact: a number, decision, name, path or command. Your context may have been compacted \
    or rebuilt, and older turns survive only as one line each. Before you state something exact \
    from earlier that is not in front of you, search for it; if it is not found, say so instead \
    of guessing. Pass query: an exact phrase, or up to 6 words. Hits holding the whole phrase \
    come first, then hits ranked by how many words they hold. Each hit has a handle; call again \
    with around set to it to read the entries just before and after. Only your own \
    conversation is searched, and only messages that reached you.";

pub(crate) use cadence_agent::mcp_agent::generated_tool_names;
#[cfg(test)]
use cadence_agent::mcp_agent::mcp_name_part;
#[cfg(test)]
pub(crate) use cadence_agent::mcp_agent::static_tool_names;
use cadence_agent::mcp_agent::STATIC_TOOL_NAMES;

fn tool_groups_for_mcp_tool(name: &str, is_platform_tool: bool) -> &'static [&'static str] {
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

fn required_opt_in_group_for_mcp_tool(name: &str) -> Option<&'static str> {
    match name {
        "issue_deliverable_submit"
        | "issue_set_fields"
        | "project_variation_propose"
        | "project_quotation_draft"
        | "project_bill_submit" => Some("cadence_writes"),
        _ => None,
    }
}

fn is_disabled_by_policy(name: &str, is_platform_tool: bool, policy: &BundleToolsPolicy) -> bool {
    let norm_name = name.trim().to_ascii_lowercase();
    let groups = tool_groups_for_mcp_tool(name, is_platform_tool);
    policy.disabled_tools.iter().any(|entry| {
        let norm = entry.trim().to_ascii_lowercase();
        norm == "*" || norm == norm_name || groups.iter().any(|g| *g == norm)
    })
}

fn missing_opt_in_group(name: &str, policy: &BundleToolsPolicy) -> Option<&'static str> {
    let opt_in_group = required_opt_in_group_for_mcp_tool(name)?;
    let norm_name = name.trim().to_ascii_lowercase();
    let enabled = policy.enabled_tools.iter().any(|entry| {
        let norm = entry.trim().to_ascii_lowercase();
        norm == opt_in_group || norm == norm_name
    });
    (!enabled).then_some(opt_in_group)
}

fn tool_allowed_by_policy(name: &str, is_platform_tool: bool, policy: &BundleToolsPolicy) -> bool {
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

fn filter_tools_to_self_only(tools_val: Value) -> Value {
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

fn filter_tools_by_policy(tools_val: Value, policy: Option<&BundleToolsPolicy>) -> Value {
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

fn check_tool_call_policy(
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

fn env_all_tools_enabled() -> bool {
    std::env::var("CADENCE_MCP_ALL_TOOLS").is_ok_and(|value| {
        matches!(
            value.trim(),
            "1" | "true" | "TRUE" | "yes" | "YES" | "on" | "ON"
        )
    })
}

fn find_tools_definition() -> Value {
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

fn use_tool_definition() -> Value {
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

fn compact_advertised_tools(filtered_catalog: &Value) -> Value {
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

fn tool_group_label(name: &str, is_platform_tool: bool) -> &'static str {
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

fn catalog_summary(description: &str) -> String {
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

fn execute_find_tools(args: &Value, filtered_catalog: &Value) -> Result<String> {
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

fn parse_use_tool_args(args: &Value) -> Result<(String, Value)> {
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

#[allow(clippy::too_many_arguments)]
fn dispatch_tools_call(
    state_dir: &Path,
    alias: &str,
    name: &str,
    args: &Value,
    discovered: &mut Option<Vec<PlatformTool>>,
    elicitation_url_supported: bool,
    next_server_rpc_id: &mut u64,
    stdout: &mut impl Write,
    pending_inbound: &mut VecDeque<String>,
    rx_line: &mpsc::Receiver<String>,
) -> Result<String> {
    match name {
        "find_tools" => {
            let policy = resolve_active_bundle_tools_policy(state_dir, alias)?;
            let list = discovered.get_or_insert_with(|| platform_tools(state_dir));
            let filtered = filter_tools_by_policy(tools(list), policy.as_ref());
            execute_find_tools(args, &filtered)
        }
        "use_tool" => {
            let policy = resolve_active_bundle_tools_policy(state_dir, alias)?;
            let (target_name, target_args) = parse_use_tool_args(args)?;
            execute_tool_call(
                state_dir,
                alias,
                &target_name,
                &target_args,
                policy.as_ref(),
                discovered,
                elicitation_url_supported,
                next_server_rpc_id,
                stdout,
                pending_inbound,
                rx_line,
            )
        }
        "self" => execute_tool_call(
            state_dir,
            alias,
            name,
            args,
            None,
            discovered,
            elicitation_url_supported,
            next_server_rpc_id,
            stdout,
            pending_inbound,
            rx_line,
        ),
        _ => {
            let policy = resolve_active_bundle_tools_policy(state_dir, alias)?;
            execute_tool_call(
                state_dir,
                alias,
                name,
                args,
                policy.as_ref(),
                discovered,
                elicitation_url_supported,
                next_server_rpc_id,
                stdout,
                pending_inbound,
                rx_line,
            )
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn execute_tool_call(
    state_dir: &Path,
    alias: &str,
    name: &str,
    args: &Value,
    policy: Option<&BundleToolsPolicy>,
    discovered: &mut Option<Vec<PlatformTool>>,
    elicitation_url_supported: bool,
    next_server_rpc_id: &mut u64,
    stdout: &mut impl Write,
    pending_inbound: &mut VecDeque<String>,
    rx_line: &mpsc::Receiver<String>,
) -> Result<String> {
    if name != "self" {
        let is_platform_tool = !STATIC_TOOL_NAMES.contains(&name);
        check_tool_call_policy(name, args, is_platform_tool, policy)?;
    }
    if name == "delivery_request_enqueue" {
        return execute_delivery_request_enqueue(
            state_dir,
            alias,
            args,
            elicitation_url_supported,
            next_server_rpc_id,
            stdout,
            pending_inbound,
            rx_line,
        );
    }
    if is_private_app_tool(name) {
        return parse_private_app_call(name, args)
            .and_then(|call| execute_private_app_call(state_dir, alias, call));
    }
    if is_hosted_app_tool(name) {
        return parse_hosted_app_call(name, args)
            .and_then(|call| execute_hosted_app_call(state_dir, alias, call));
    }
    if let Some(parse) = rpc_tool(name) {
        return parse(args)
            .and_then(|(method, params)| crate::client::rpc(state_dir, method, params))
            .map(|out| out.to_string());
    }
    let list = discovered.get_or_insert_with(|| platform_tools(state_dir));
    command_args(name, args, list).and_then(|argv| invoke(state_dir, alias, &argv))
}

/// Resolve active turn `BundleToolsPolicy` from held hosted kickoff bindings.
/// Fails closed on daemon RPC errors/timeouts, identity mismatch, malformed
/// `running` entries, or tampered/symlinked `.bind` files.
fn resolve_active_bundle_tools_policy(
    state_dir: &Path,
    alias: &str,
) -> Result<Option<BundleToolsPolicy>> {
    let identity = crate::client::rpc_deadline(
        state_dir,
        "agent_identity",
        json!({}),
        Duration::from_secs(5),
    )?;
    resolve_bundle_tools_from_identity(state_dir, alias, &identity)
}

fn resolve_bundle_tools_from_identity(
    state_dir: &Path,
    alias: &str,
    identity: &Value,
) -> Result<Option<BundleToolsPolicy>> {
    if identity["alias"].as_str() != Some(alias) {
        return Err(Error::rejected(
            "Cadence MCP identity differs from endpoint",
        ));
    }
    let running = identity["running"]
        .as_array()
        .ok_or_else(|| Error::rejected("Cadence MCP identity did not report running turns"))?;
    let mut policies = Vec::new();
    for entry in running {
        let message_id = entry["id"]
            .as_str()
            .filter(|id| !id.is_empty())
            .ok_or_else(|| Error::rejected("running turn identity is missing message id"))?;
        if let Some(binding) =
            crate::local_assignment::reporting::hosted_binding_target(state_dir, message_id)?
        {
            if let Some(policy) = binding.bundle_tools {
                policies.push(policy);
            }
        }
    }
    Ok(match policies.len() {
        0 => None,
        1 => Some(policies.into_iter().next().expect("len 1")),
        _ => Some(BundleToolsPolicy::merge_restrictive(&policies)),
    })
}

fn platform_tools(state_dir: &Path) -> Vec<PlatformTool> {
    // Bounded end to end: `rpc_deadline` puts connect, the write and the
    // complete reply under one five-second deadline, so a stale daemon
    // cannot block the single MCP request loop.
    let Ok(listing) = crate::client::rpc_deadline(
        state_dir,
        "platform_tools",
        json!({}),
        Duration::from_secs(5),
    ) else {
        return Vec::new();
    };
    platform_tools_from(&listing)
}

/// The listing → advertised-tools projection, split out so the availability
/// rule is testable without a daemon.
fn platform_tools_from(listing: &Value) -> Vec<PlatformTool> {
    let mut rows: Vec<(&str, &str, bool, bool, &Value)> = Vec::new();
    for platform in listing["platforms"].as_array().into_iter().flatten() {
        let Some(platform_name) = platform["platform"].as_str() else {
            continue;
        };
        for tool in platform["tools"].as_array().into_iter().flatten() {
            let Some(tool_name) = tool["tool"].as_str() else {
                continue;
            };
            // CAD-1974: an unavailable tool is not advertised. This surface
            // cannot carry the enrollment step, so offering the name would
            // promise a call the gate refuses.
            if tool["available"].as_bool() == Some(false) {
                continue;
            }
            rows.push((
                platform_name,
                tool_name,
                tool["direct"].as_bool() == Some(true),
                tool["connected_read"].as_bool() == Some(true),
                tool,
            ));
        }
    }
    let mut out = Vec::new();
    for (name, platform, tool) in generated_tool_names(rows.iter().map(|row| (row.0, row.1, row.2)))
    {
        let Some(entry) = rows.iter().find(|row| row.0 == platform && row.1 == tool) else {
            continue;
        };
        let (_, connected_read, row) = (entry.2, entry.3, entry.4);
        out.push(PlatformTool {
            name,
            platform,
            tool,
            description: row["label"]
                .as_str()
                .unwrap_or("Cadence platform tool")
                .to_string(),
            effect: row["effect"].as_str().unwrap_or("unknown").to_string(),
            connected_read,
        });
    }
    out
}

fn fields<'a>(
    args: &'a Value,
    allowed: &[&str],
    required: &[&str],
) -> Result<&'a Map<String, Value>> {
    let object = args
        .as_object()
        .ok_or_else(|| Error::rejected("tool arguments must be an object"))?;
    if let Some(key) = object.keys().find(|key| !allowed.contains(&key.as_str())) {
        return Err(Error::rejected(format!("unexpected tool argument '{key}'")));
    }
    for key in required {
        if object
            .get(*key)
            .and_then(Value::as_str)
            .is_none_or(str::is_empty)
        {
            return Err(Error::rejected(format!(
                "required string argument '{key}' is missing"
            )));
        }
    }
    if let Some(key) = object
        .iter()
        .find_map(|(key, value)| (!value.is_string()).then_some(key))
    {
        return Err(Error::rejected(format!(
            "tool argument '{key}' must be a string"
        )));
    }
    Ok(object)
}

fn positional(value: &str) -> Result<String> {
    if value.starts_with('-') {
        return Err(Error::rejected(
            "positional tool values cannot begin with '-'",
        ));
    }
    Ok(value.to_string())
}

fn command_args(name: &str, args: &Value, platform_tools: &[PlatformTool]) -> Result<Vec<String>> {
    if let Some(tool) = platform_tools.iter().find(|tool| tool.name == name) {
        if !args.is_object() {
            return Err(Error::rejected("tool arguments must be an object"));
        }
        let mut out = vec![
            "platform".into(),
            "call".into(),
            tool.tool.clone(),
            "--platform".into(),
            tool.platform.clone(),
        ];
        let mut body = args.clone();
        if tool.connected_read {
            // The two controls the gate requires, taken out of the provider's
            // own input: forwarding them inside it would be refused as unknown
            // request fields by the platform.
            let connection = body
                .get("connection")
                .and_then(Value::as_str)
                .filter(|value| !value.is_empty())
                .ok_or_else(|| Error::rejected("required string argument 'connection' is missing"))?
                .to_string();
            let max_charge = body
                .get("max_charge")
                .and_then(Value::as_u64)
                .ok_or_else(|| Error::usage("required integer argument 'max_charge' is missing"))?;
            if let Some(object) = body.as_object_mut() {
                object.remove("connection");
                object.remove("max_charge");
            }
            out.push("--connection".into());
            out.push(connection);
            out.push("--max-charge".into());
            out.push(max_charge.to_string());
        }
        out.push("--input".into());
        out.push(
            serde_json::to_string(&body)
                .map_err(|_| Error::internal("platform tool arguments do not serialize"))?,
        );
        return Ok(out);
    }
    match name {
        "self" => {
            fields(args, &[], &[])?;
            Ok(vec!["self".into()])
        }
        "wiki_search" => {
            let args = fields(args, &["q", "path"], &["q"])?;
            let mut out = vec![
                "wiki".into(),
                "search".into(),
                positional(args["q"].as_str().unwrap())?,
                "--json".into(),
            ];
            if let Some(path) = args.get("path").and_then(Value::as_str) {
                out.extend(["--path".into(), positional(path)?]);
            }
            Ok(out)
        }
        "wiki_read" => wiki_read_args(args),
        "issue_show" => {
            let args = fields(args, &["id"], &["id"])?;
            let id = args["id"].as_str().unwrap();
            if !cadence_core::issue::valid_id(id) {
                return Err(Error::rejected("issue id must match <PREFIX>-<number>"));
            }
            Ok(vec!["issue".into(), "show".into(), id.into()])
        }
        "issue_bundle" => {
            let args = fields(args, &["id", "profile_id"], &["id"])?;
            let id = args["id"].as_str().unwrap();
            if !cadence_core::issue::valid_id(id) {
                return Err(Error::rejected("issue id must match <PREFIX>-<number>"));
            }
            let mut out = vec!["issue".into(), "bundle".into(), id.into()];
            if let Some(pid) = args.get("profile_id").and_then(Value::as_str) {
                if !crate::remote_cli::valid_profile_id(pid) {
                    return Err(Error::rejected(
                        "profile_id must be a hosted profile id (ap_…)",
                    ));
                }
                out.extend(["--profile".into(), positional(pid)?]);
            }
            out.push("--json".into());
            Ok(out)
        }
        "workspace_skill_show" => {
            let args = fields(args, &["name"], &["name"])?;
            let name = args["name"].as_str().unwrap().trim();
            if name.is_empty()
                || name.len() > 128
                || name.contains('/')
                || name.contains('\\')
                || name.contains("..")
                || name
                    .bytes()
                    .any(|b| b.is_ascii_control() || b.is_ascii_whitespace())
            {
                return Err(Error::rejected(
                    "workspace_skill_show name must be a plain skill identifier",
                ));
            }
            Ok(vec![
                "workspace-skill".into(),
                "show".into(),
                positional(name)?,
            ])
        }
        "issue_request_review" => {
            let (id, project, repo, pr, head) = parse_pr_binding_args(args, "id")?;
            Ok(vec![
                "issue".into(),
                "request-review".into(),
                id,
                "--project".into(),
                project,
                "--repo".into(),
                repo,
                "--pr".into(),
                pr.to_string(),
                "--head".into(),
                head,
            ])
        }
        "app_run_artifact" => {
            let args = fields(
                args,
                &["artifact_id", "message", "token"],
                &["artifact_id", "message", "token"],
            )?;
            Ok(vec![
                "app".into(),
                "run".into(),
                "artifact".into(),
                positional(args["artifact_id"].as_str().unwrap())?,
                "--message".into(),
                positional(args["message"].as_str().unwrap())?,
                "--token".into(),
                positional(args["token"].as_str().unwrap())?,
            ])
        }
        _ => Err(Error::rejected("unknown Cadence agent tool")),
    }
}

type RpcParse = fn(&Value) -> Result<(&'static str, Value)>;

/// The tools that call the daemon in-process: each maps to exactly one RPC.
fn rpc_tool(name: &str) -> Option<RpcParse> {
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

fn pass_allowed(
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

fn deliverable_submit_params(args: &Value) -> Result<(&'static str, Value)> {
    pass_allowed(
        "issue_deliverable_submit",
        args,
        &["id", "summary", "artifact"],
        &["id", "summary"],
    )
}

fn issue_set_fields_params(args: &Value) -> Result<(&'static str, Value)> {
    pass_allowed(
        "issue_set_fields",
        args,
        &["id", "custom_fields", "due_date", "start_date", "work_type"],
        &["id"],
    )
}

fn project_schema_params(args: &Value) -> Result<(&'static str, Value)> {
    pass_allowed("project_schema", args, &["project"], &["project"])
}

fn project_financials_summary_params(args: &Value) -> Result<(&'static str, Value)> {
    pass_allowed(
        "project_financials_summary",
        args,
        &["project"],
        &["project"],
    )
}

fn project_variation_propose_params(args: &Value) -> Result<(&'static str, Value)> {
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

fn project_quotation_draft_params(args: &Value) -> Result<(&'static str, Value)> {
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

fn project_bill_submit_params(args: &Value) -> Result<(&'static str, Value)> {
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
fn thread_search_params(args: &Value) -> Result<(&'static str, Value)> {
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
fn tool_object<'a>(args: &'a Value, allowed: &[&str]) -> Result<&'a Map<String, Value>> {
    let object = args
        .as_object()
        .ok_or_else(|| Error::rejected("tool arguments must be an object"))?;
    if let Some(key) = object.keys().find(|key| !allowed.contains(&key.as_str())) {
        return Err(Error::rejected(format!("unexpected tool argument '{key}'")));
    }
    Ok(object)
}

fn tool_strings(object: &Map<String, Value>, key: &str) -> Result<Vec<String>> {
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

fn tool_str<'a>(object: &'a Map<String, Value>, key: &str) -> Result<Option<&'a str>> {
    match object.get(key) {
        None => Ok(None),
        Some(Value::String(value)) if !value.is_empty() => Ok(Some(value)),
        Some(_) => Err(Error::rejected(format!(
            "tool argument '{key}' must be a non-empty string"
        ))),
    }
}

fn memory_match_params(args: &Value) -> Result<(&'static str, Value)> {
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

fn memory_propose_params(args: &Value) -> Result<(&'static str, Value)> {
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

fn tool_u64(object: &Map<String, Value>, key: &str) -> Result<Option<u64>> {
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

fn wiki_read_args(args: &Value) -> Result<Vec<String>> {
    let object = args
        .as_object()
        .ok_or_else(|| Error::rejected("tool arguments must be an object"))?;
    if let Some(key) = object
        .keys()
        .find(|key| !matches!(key.as_str(), "path" | "offset" | "bytes" | "rev"))
    {
        return Err(Error::rejected(format!("unexpected tool argument '{key}'")));
    }
    let path = object
        .get("path")
        .and_then(Value::as_str)
        .filter(|path| !path.is_empty())
        .ok_or_else(|| Error::rejected("required string argument 'path' is missing"))?;
    let offset = tool_u64(object, "offset")?;
    let bytes = tool_u64(object, "bytes")?;
    let rev = match object.get("rev") {
        None => None,
        Some(Value::String(rev)) if !rev.is_empty() => Some(positional(rev)?),
        Some(_) => return Err(Error::rejected("tool argument 'rev' must be a string")),
    };
    // `rev` is moved into argv below; the unbounded flag has to be known first.
    let unbounded = offset.is_none() && bytes.is_none() && rev.is_none();
    let mut argv = vec!["wiki".into(), "cat".into(), positional(path)?];
    if let Some(offset) = offset {
        argv.extend(["--offset".into(), offset.to_string()]);
    }
    if let Some(bytes) = bytes {
        argv.extend(["--bytes".into(), bytes.to_string()]);
    }
    if let Some(rev) = rev {
        argv.extend(["--rev".into(), rev]);
    }
    if unbounded {
        argv.push("--meta".into());
    }
    Ok(argv)
}

fn hosted_binding_org(state_dir: &Path, alias: &str) -> Result<Option<String>> {
    let identity = crate::client::rpc(state_dir, "agent_identity", json!({}))?;
    if identity["alias"].as_str() != Some(alias) {
        return Err(Error::rejected(
            "Cadence MCP identity differs from endpoint",
        ));
    }
    let running = identity["running"]
        .as_array()
        .ok_or_else(|| Error::rejected("Cadence MCP identity did not report running turns"))?;
    if running.is_empty() {
        return Ok(None);
    }
    if running.len() > 1 {
        return Err(Error::rejected(
            "hosted tool routing requires at most one active held turn on this endpoint",
        ));
    }
    let message_id = running[0]["id"]
        .as_str()
        .filter(|id| !id.is_empty())
        .ok_or_else(|| Error::rejected("running turn identity is missing message id"))?;
    let Some(binding) =
        crate::local_assignment::reporting::hosted_binding_target(state_dir, message_id)?
    else {
        return Ok(None);
    };
    Ok(Some(validated_hosted_org(&binding.org)?))
}

fn validated_hosted_org(raw: &str) -> Result<String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err(Error::rejected("hosted org binding cannot be empty"));
    }
    positional(trimmed)
}

fn build_invoke_args(
    state_dir: &Path,
    hosted_org: Option<&str>,
    argv: &[String],
) -> Result<Vec<std::ffi::OsString>> {
    let mut out = Vec::with_capacity(argv.len() + 2);
    if let Some(org) = hosted_org {
        // Never combine `--org` with `--state-dir`: `org::settle_managed` treats
        // `cli.state_dir.is_some()` as an explicit local-instance pin conflict.
        // `CADENCE_STATE_DIR` in child env still supplies the state directory.
        out.push("--org".into());
        out.push(validated_hosted_org(org)?.into());
    } else {
        out.push("--state-dir".into());
        out.push(state_dir.as_os_str().to_os_string());
    }
    out.extend(argv.iter().map(Into::into));
    Ok(out)
}

fn parse_pr_binding_args(
    args: &Value,
    issue_key: &str,
) -> Result<(String, String, String, u64, String)> {
    let object = args
        .as_object()
        .ok_or_else(|| Error::rejected("tool arguments must be an object"))?;
    let allowed = [issue_key, "project", "repo", "pr", "head"];
    if let Some(key) = object.keys().find(|key| !allowed.contains(&key.as_str())) {
        return Err(Error::rejected(format!("unexpected tool argument '{key}'")));
    }
    parse_pr_binding_fields(object, issue_key)
}

fn parse_pr_binding_fields(
    object: &Map<String, Value>,
    issue_key: &str,
) -> Result<(String, String, String, u64, String)> {
    let req_str = |key: &str| -> Result<&str> {
        object
            .get(key)
            .and_then(Value::as_str)
            .filter(|value| !value.is_empty())
            .ok_or_else(|| Error::rejected(format!("required string argument '{key}' is missing")))
    };
    let issue = req_str(issue_key)?;
    if !cadence_core::issue::valid_id(issue) {
        return Err(Error::rejected("issue id must match <PREFIX>-<number>"));
    }
    let project = req_str("project")?;
    if project.is_empty()
        || project.len() > 64
        || project.starts_with('-')
        || project.ends_with('-')
        || !project
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
    {
        return Err(Error::rejected(
            "project must be a lowercase project key without leading or trailing hyphens",
        ));
    }
    let repo = req_str("repo")?;
    let valid_repo = repo
        .split_once('/')
        .filter(|(owner, name)| {
            !owner.is_empty()
                && !name.is_empty()
                && !name.contains('/')
                && !owner.starts_with('-')
                && !name.starts_with('-')
                && !owner.contains("..")
                && !name.contains("..")
                && owner
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-'))
                && name
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-'))
        })
        .is_some();
    if !valid_repo {
        return Err(Error::rejected("repo must be owner/name"));
    }
    let pr = object
        .get("pr")
        .and_then(Value::as_u64)
        .filter(|pr| (1..=9_007_199_254_740_991).contains(pr))
        .ok_or_else(|| Error::rejected("pr must be a positive integer"))?;
    let head = req_str("head")?;
    if head.len() != 40
        || !head
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
    {
        return Err(Error::rejected(
            "head must be a 40-character lowercase hex SHA",
        ));
    }
    Ok((
        issue.to_string(),
        project.to_string(),
        repo.to_string(),
        pr,
        head.to_string(),
    ))
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct DeliveryRequestEnqueueCall {
    project: String,
    issue: String,
    repo: String,
    pr: u64,
    head: String,
    actions: Vec<String>,
    summary: String,
}

fn parse_delivery_request_enqueue_call(args: &Value) -> Result<DeliveryRequestEnqueueCall> {
    let object = args
        .as_object()
        .ok_or_else(|| Error::rejected("tool arguments must be an object"))?;
    let allowed = [
        "project", "issue", "repo", "pr", "head", "actions", "summary",
    ];
    if let Some(key) = object.keys().find(|key| !allowed.contains(&key.as_str())) {
        return Err(Error::rejected(format!("unexpected tool argument '{key}'")));
    }
    let (issue, project, repo, pr, head) = parse_pr_binding_fields(object, "issue")?;
    let mut actions: Vec<String> = Vec::new();
    match object.get("actions") {
        None => actions.extend(["approve".to_string(), "enqueue".to_string()]),
        Some(Value::Array(items)) if !items.is_empty() && items.len() <= 3 => {
            for item in items {
                let Some(act) = item.as_str() else {
                    return Err(Error::rejected("actions items must be strings"));
                };
                if !matches!(act, "accept-revise" | "approve" | "enqueue") {
                    return Err(Error::rejected(format!(
                        "unsupported approval action '{act}'"
                    )));
                }
                if actions.iter().any(|existing| existing == act) {
                    return Err(Error::rejected(format!(
                        "duplicate approval action '{act}'"
                    )));
                }
                actions.push(act.to_string());
            }
            if !actions.iter().any(|act| act == "enqueue") {
                return Err(Error::rejected(
                    "delivery_request_enqueue actions must include 'enqueue'",
                ));
            }
        }
        Some(_) => {
            return Err(Error::rejected(
                "tool argument 'actions' must be a non-empty array of valid actions",
            ))
        }
    }
    let summary = match object.get("summary") {
        None => {
            let head_short = &head[..12];
            let raw = if actions.iter().any(|act| act == "approve") {
                format!("Approve & enqueue {repo}#{pr} ({head_short}) for {issue}")
            } else {
                format!("Enqueue {repo}#{pr} ({head_short}) for {issue}")
            };
            crate::delivery::hosted_gate::truncate_utf8_bytes(&raw, 200)
        }
        Some(Value::String(s)) => {
            let trimmed = s.trim();
            if !crate::delivery::hosted_gate::valid_delivery_text(trimmed) {
                return Err(Error::rejected(
                    "tool argument 'summary' must be 1..=200 UTF-8 bytes with no control characters and not 'user' or 'daemon'",
                ));
            }
            trimmed.to_string()
        }
        Some(_) => return Err(Error::rejected("tool argument 'summary' must be a string")),
    };

    Ok(DeliveryRequestEnqueueCall {
        project,
        issue,
        repo,
        pr,
        head,
        actions,
        summary,
    })
}

fn supports_url_elicitation(request: &Value) -> bool {
    matches!(
        request.pointer("/params/capabilities/elicitation/url"),
        Some(Value::Object(_)) | Some(Value::Bool(true))
    )
}

fn valid_https_url(url: &str) -> bool {
    let Some(rest) = url.strip_prefix("https://") else {
        return false;
    };
    !url.bytes().any(|b| b <= 0x20 || b == 0x7f)
        && rest
            .split(['/', '?', '#'])
            .next()
            .is_some_and(|authority| !authority.is_empty())
}

fn build_url_elicitation_request(rpc_id: Value, org: &str, request: &Value) -> Result<Value> {
    let id = request
        .get("id")
        .and_then(Value::as_str)
        .filter(|v| crate::delivery::hosted_gate::valid_approval_id(v))
        .ok_or_else(|| Error::rejected("approval request receipt missing apr_* id"))?;
    let short_code = request
        .get("short_code")
        .and_then(Value::as_str)
        .filter(|v| crate::delivery::hosted_gate::valid_approval_short_code(v))
        .ok_or_else(|| Error::rejected("approval request receipt missing APR-* short_code"))?;
    let url = request
        .get("url")
        .and_then(Value::as_str)
        .filter(|v| valid_https_url(v))
        .ok_or_else(|| Error::rejected("approval request receipt missing valid https url"))?;
    let repo = request
        .get("repo")
        .and_then(Value::as_str)
        .unwrap_or("repo");
    let pr = request.get("pr").and_then(Value::as_u64).unwrap_or(0);
    let head = request.get("head").and_then(Value::as_str).unwrap_or("");
    let head_short = head.get(..12).unwrap_or(head);
    Ok(json!({
        "jsonrpc": "2.0",
        "id": rpc_id,
        "method": "elicitation/create",
        "params": {
            "mode": "url",
            "elicitationId": id,
            "url": url,
            "message": format!(
                "Approve exact-head request {short_code} for {repo}#{pr} @ {head_short}. CLI fallback: cadence --org {org} approve {short_code}"
            )
        }
    }))
}

fn next_inbound_line(
    pending_inbound: &mut VecDeque<String>,
    rx_line: &mpsc::Receiver<String>,
) -> Option<String> {
    pending_inbound.pop_front().or_else(|| rx_line.recv().ok())
}

fn await_elicitation_reply(
    rpc_id: &Value,
    stdout: &mut impl Write,
    pending_inbound: &mut VecDeque<String>,
    rx_line: &mpsc::Receiver<String>,
    deadline: Duration,
) -> (String, usize) {
    let cutoff = Instant::now()
        .checked_add(deadline)
        .unwrap_or_else(Instant::now);
    let mut buffered = 0usize;
    loop {
        if pending_inbound.len() >= MAX_ELICIT_BUFFERED_LINES {
            return ("interrupted".to_string(), buffered);
        }
        let now = Instant::now();
        if now >= cutoff {
            return ("timeout".to_string(), buffered);
        }
        let line = match rx_line.recv_timeout(cutoff.saturating_duration_since(now)) {
            Ok(line) => line,
            Err(mpsc::RecvTimeoutError::Timeout) => return ("timeout".to_string(), buffered),
            Err(mpsc::RecvTimeoutError::Disconnected) => {
                return ("disconnected".to_string(), buffered)
            }
        };
        let Ok(msg) = serde_json::from_str::<Value>(&line) else {
            continue;
        };
        if msg.get("method").is_none() && msg.get("id") == Some(rpc_id) {
            let action = if let Some(act) = msg.pointer("/result/action").and_then(Value::as_str) {
                act.to_string()
            } else if msg.get("error").is_some() {
                "error".to_string()
            } else {
                "unknown".to_string()
            };
            return (action, buffered);
        }
        if msg.get("method").and_then(Value::as_str) == Some("ping") {
            if let Some(ping_id) = msg.get("id") {
                let pong = json!({"jsonrpc": "2.0", "id": ping_id, "result": {}});
                let _ = writeln!(stdout, "{pong}").and_then(|()| stdout.flush());
            }
            continue;
        }
        pending_inbound.push_back(line);
        buffered += 1;
        if pending_inbound.len() >= MAX_ELICIT_BUFFERED_LINES {
            return ("interrupted".to_string(), buffered);
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn execute_delivery_request_enqueue(
    state_dir: &Path,
    alias: &str,
    args: &Value,
    elicitation_url_supported: bool,
    next_server_rpc_id: &mut u64,
    stdout: &mut impl Write,
    pending_inbound: &mut VecDeque<String>,
    rx_line: &mpsc::Receiver<String>,
) -> Result<String> {
    let call = parse_delivery_request_enqueue_call(args)?;
    let (auth_dir, _message_id, target, slot) = resolve_hosted_turn_context(state_dir, alias)?;
    execute_delivery_request_enqueue_with(
        &auth_dir,
        &target,
        &slot,
        call,
        PRIVATE_APP_WAKE_TIMEOUT_SECS,
        elicitation_url_supported,
        next_server_rpc_id,
        stdout,
        pending_inbound,
        rx_line,
        ELICIT_WAIT_DEADLINE,
    )
}

#[allow(clippy::too_many_arguments)]
fn execute_delivery_request_enqueue_with(
    auth_dir: &Path,
    target: &crate::remote_cli::RemoteTarget,
    slot: &crate::remote_cli::AgentSlot,
    call: DeliveryRequestEnqueueCall,
    wake_timeout: u64,
    elicitation_url_supported: bool,
    next_server_rpc_id: &mut u64,
    stdout: &mut impl Write,
    pending_inbound: &mut VecDeque<String>,
    rx_line: &mpsc::Receiver<String>,
    elicit_deadline: Duration,
) -> Result<String> {
    let deadline = Instant::now()
        .checked_add(Duration::from_secs(wake_timeout))
        .ok_or_else(|| Error::rejected("invalid approval request wake timeout"))?;
    let mut arguments = Map::new();
    arguments.insert("project".into(), json!(call.project));
    arguments.insert("issue".into(), json!(call.issue));
    arguments.insert("repo".into(), json!(call.repo));
    arguments.insert("pr".into(), json!(call.pr));
    arguments.insert("head".into(), json!(call.head));
    arguments.insert("actions".into(), json!(call.actions));
    arguments.insert("summary".into(), json!(call.summary));

    let raw = match crate::remote_cli::call_verb_for_slot(
        auth_dir,
        target,
        "approval_request_create",
        arguments,
        deadline,
        wake_timeout,
        slot,
        |_| {},
    ) {
        Ok(crate::remote_cli::RemoteAnswer::Ok(val)) => val,
        Ok(crate::remote_cli::RemoteAnswer::Conflict(body)) => {
            return Err(Error::rejected(format!(
                "approval_request_create refused: {body}"
            )));
        }
        Err(error) => return Err(error),
    };
    let created = crate::delivery::hosted_gate::approval_request_create_answer(
        &raw,
        &call.project,
        &call.issue,
        &call.repo,
        call.pr,
        &call.head,
    )?;
    let req = created
        .get("request")
        .filter(|v| v.is_object())
        .ok_or_else(|| Error::rejected("approval request JSON reply missing request"))?;
    let short_code = req
        .get("short_code")
        .and_then(Value::as_str)
        .unwrap_or_default();
    let approve_command = format!("cadence --org {} approve {short_code}", target.org);

    if !elicitation_url_supported {
        return Ok(json!({
            "ok": true,
            "elicitation_mode": "fallback_cli",
            "approve_command": approve_command,
            "request": req,
        })
        .to_string());
    }

    if req.get("state").and_then(Value::as_str) != Some("pending") {
        return Ok(json!({
            "ok": true,
            "elicitation_mode": "not_needed",
            "approve_command": approve_command,
            "request": req,
        })
        .to_string());
    }

    let rpc_id = json!(format!("elicit_{}", *next_server_rpc_id));
    *next_server_rpc_id += 1;
    let elicit_req = build_url_elicitation_request(rpc_id.clone(), &target.org, req)?;
    if writeln!(stdout, "{elicit_req}")
        .and_then(|()| stdout.flush())
        .is_err()
    {
        return Ok(json!({
            "ok": true,
            "elicitation_mode": "fallback_cli",
            "approve_command": approve_command,
            "request": req,
        })
        .to_string());
    }

    let (elicitation_action, queued_inbound) =
        await_elicitation_reply(&rpc_id, stdout, pending_inbound, rx_line, elicit_deadline);

    Ok(json!({
        "ok": true,
        "elicitation_mode": "url",
        "elicitation_action": elicitation_action,
        "queued_inbound": queued_inbound,
        "approve_command": approve_command,
        "request": req,
    })
    .to_string())
}

fn invoke(state_dir: &Path, alias: &str, argv: &[String]) -> Result<String> {
    if argv == ["self"] {
        // The ordinary CLI `self` command reads CADENCE_ALIAS for display;
        // an idle forged alias could therefore look valid. This RPC derives
        // identity only from the enrolled MCP process's peer ancestry.
        let identity = crate::client::rpc(state_dir, "agent_identity", json!({}))?;
        if identity["alias"].as_str() != Some(alias) {
            return Err(Error::rejected(
                "Cadence MCP identity differs from endpoint",
            ));
        }
        return Ok(identity.to_string());
    }
    if argv.len() == 8
        && argv[0] == "app"
        && argv[1] == "run"
        && argv[2] == "artifact"
        && argv[4] == "--message"
        && argv[6] == "--token"
    {
        // Same guarded route, without putting the turn token in child argv.
        let artifact = crate::client::rpc(
            state_dir,
            "app_run_artifact",
            json!({"artifact_id": argv[3], "message": argv[5], "token": argv[7]}),
        )?;
        return Ok(artifact.to_string());
    }
    let is_hosted_cli = matches!(
        argv.first().map(String::as_str),
        Some("wiki" | "issue" | "workspace-skill")
    );
    let hosted_org = if is_hosted_cli {
        hosted_binding_org(state_dir, alias)?
    } else {
        None
    };
    let invoke_args = build_invoke_args(state_dir, hosted_org.as_deref(), argv)?;
    let binary = std::env::current_exe()?;
    let mut command = Command::new(binary);
    command.args(&invoke_args);
    command
        .env("CADENCE_STATE_DIR", state_dir)
        .env("CADENCE_ALIAS", alias);
    let (output, bounds) =
        crate::proc::run_bounded_limited(&mut command, TOOL_DEADLINE, OUTPUT_LIMIT)
            .map_err(|error| Error::provider(format!("Cadence agent tool failed: {error}")))?;
    if bounds.stdout_exceeded || bounds.stderr_exceeded {
        return Err(Error::rejected("Cadence tool output exceeded its limit"));
    }
    if !output.status.success() {
        return Err(Error::rejected(
            String::from_utf8_lossy(&output.stderr).trim().to_string(),
        ));
    }
    Ok(String::from_utf8_lossy(&output.stdout).to_string())
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum PrivateAppCall {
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

fn is_private_app_tool(name: &str) -> bool {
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

fn valid_request_id(value: &str) -> bool {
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

fn optional_nonempty_str(object: &Map<String, Value>, key: &str) -> Result<Option<String>> {
    match object.get(key) {
        None => Ok(None),
        Some(Value::String(s)) if !s.is_empty() => Ok(Some(s.clone())),
        Some(_) => Err(Error::rejected(format!(
            "tool argument '{key}' must be a non-empty string"
        ))),
    }
}

fn required_nonempty_str<'a>(object: &'a Map<String, Value>, key: &str) -> Result<&'a str> {
    match object.get(key) {
        Some(Value::String(s)) if !s.is_empty() => Ok(s.as_str()),
        _ => Err(Error::rejected(format!(
            "required tool argument '{key}' must be a non-empty string"
        ))),
    }
}

fn parse_private_app_call(name: &str, args: &Value) -> Result<PrivateAppCall> {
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

fn deterministic_prepare_request_id(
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

fn private_app_conflict_error(op: &str, body: &Value) -> Error {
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

fn execute_private_app_call(state_dir: &Path, alias: &str, call: PrivateAppCall) -> Result<String> {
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

fn resolve_hosted_turn_context(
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

#[derive(Clone, Debug, PartialEq, Eq)]
enum HostedAppToolCall {
    Describe {
        app: String,
    },
    Skill {
        app: String,
        skill: String,
    },
    Call {
        app: String,
        operation: String,
        args_json: String,
        reason: Option<String>,
        request_id: Option<String>,
    },
    PendingActions {
        id: Option<String>,
        status: Option<String>,
    },
}

fn is_hosted_app_tool(name: &str) -> bool {
    matches!(
        name,
        "app_describe" | "app_skill" | "app_call" | "board_pending_actions"
    )
}

fn valid_hosted_app_slug(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= 64
        && value.bytes().enumerate().all(|(idx, b)| {
            b.is_ascii_lowercase() || b.is_ascii_digit() || (idx > 0 && matches!(b, b'-' | b'_'))
        })
}

fn valid_hosted_app_operation(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= 128
        && value.bytes().enumerate().all(|(idx, b)| {
            b.is_ascii_lowercase()
                || b.is_ascii_digit()
                || (idx > 0 && matches!(b, b'.' | b'-' | b'_'))
        })
}

fn valid_hosted_skill_name(value: &str) -> bool {
    !value.is_empty() && value.len() <= 128 && !value.bytes().any(|b| b < 0x20 || b == 0x7f)
}

fn valid_hosted_action_id(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= 64
        && value
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'))
}

fn deterministic_app_call_request_id(
    message_id: &str,
    app: &str,
    operation: &str,
    args_json: &str,
    reason: Option<&str>,
) -> String {
    use std::fmt::Write as _;
    let mut hasher = Sha256::new();
    for part in [
        "cadence-mcp-app-call.v1",
        message_id,
        app,
        operation,
        args_json,
        reason.unwrap_or(""),
    ] {
        hasher.update(part.as_bytes());
        hasher.update(b"\0");
    }
    let digest = hasher.finalize();
    let mut out = String::with_capacity(7 + 32);
    out.push_str("mcpapp_");
    for byte in &digest[..16] {
        let _ = write!(&mut out, "{byte:02x}");
    }
    out
}

fn parse_hosted_app_call(name: &str, args: &Value) -> Result<HostedAppToolCall> {
    match name {
        "app_describe" => {
            let object = fields(args, &["app"], &["app"])?;
            let app = required_nonempty_str(object, "app")?;
            if !valid_hosted_app_slug(app) {
                return Err(Error::rejected("tool argument 'app' is invalid"));
            }
            Ok(HostedAppToolCall::Describe { app: app.into() })
        }
        "app_skill" => {
            let object = fields(args, &["app", "skill"], &["app", "skill"])?;
            let app = required_nonempty_str(object, "app")?;
            let skill = required_nonempty_str(object, "skill")?;
            if !valid_hosted_app_slug(app) {
                return Err(Error::rejected("tool argument 'app' is invalid"));
            }
            if !valid_hosted_skill_name(skill) {
                return Err(Error::rejected("tool argument 'skill' is invalid"));
            }
            Ok(HostedAppToolCall::Skill {
                app: app.into(),
                skill: skill.into(),
            })
        }
        "app_call" => {
            let object = args
                .as_object()
                .ok_or_else(|| Error::rejected("tool arguments must be an object"))?;
            if let Some(key) = object.keys().find(|key| {
                !matches!(
                    key.as_str(),
                    "app" | "operation" | "args" | "reason" | "request_id"
                )
            }) {
                return Err(Error::rejected(format!("unexpected tool argument '{key}'")));
            }
            let app = required_nonempty_str(object, "app")?;
            let operation = required_nonempty_str(object, "operation")?;
            if !valid_hosted_app_slug(app) {
                return Err(Error::rejected("tool argument 'app' is invalid"));
            }
            if !valid_hosted_app_operation(operation) {
                return Err(Error::rejected("tool argument 'operation' is invalid"));
            }
            let op_args = match object.get("args") {
                None => json!({}),
                Some(Value::Object(map)) => Value::Object(map.clone()),
                Some(_) => return Err(Error::rejected("tool argument 'args' must be an object")),
            };
            let args_json = serde_json::to_string(&op_args)
                .map_err(|_| Error::rejected("tool argument 'args' could not be serialized"))?;
            let reason = optional_nonempty_str(object, "reason")?;
            if let Some(ref value) = reason {
                if value.len() > 1000
                    || value
                        .bytes()
                        .any(|b| (b < 0x20 && !matches!(b, b'\t' | b'\n' | b'\r')) || b == 0x7f)
                {
                    return Err(Error::rejected("tool argument 'reason' is invalid"));
                }
            }
            let request_id = optional_nonempty_str(object, "request_id")?;
            if let Some(ref value) = request_id {
                if !valid_request_id(value) {
                    return Err(Error::rejected("tool argument 'request_id' is invalid"));
                }
            }
            Ok(HostedAppToolCall::Call {
                app: app.into(),
                operation: operation.into(),
                args_json,
                reason,
                request_id,
            })
        }
        "board_pending_actions" => {
            let object = fields(args, &["id", "status"], &[])?;
            let id = optional_nonempty_str(object, "id")?;
            if let Some(ref value) = id {
                if !valid_hosted_action_id(value) {
                    return Err(Error::rejected("tool argument 'id' is invalid"));
                }
            }
            let status = optional_nonempty_str(object, "status")?;
            if let Some(ref value) = status {
                if !matches!(value.as_str(), "pending" | "approved" | "denied") {
                    return Err(Error::rejected(
                        "tool argument 'status' must be pending, approved, or denied",
                    ));
                }
            }
            Ok(HostedAppToolCall::PendingActions { id, status })
        }
        _ => Err(Error::rejected("unknown Cadence agent tool")),
    }
}

fn execute_hosted_app_call(
    state_dir: &Path,
    alias: &str,
    call: HostedAppToolCall,
) -> Result<String> {
    let (auth_dir, message_id, target, slot) = resolve_hosted_turn_context(state_dir, alias)?;
    execute_hosted_app_call_with(
        &auth_dir,
        &message_id,
        &target,
        &slot,
        call,
        PRIVATE_APP_WAKE_TIMEOUT_SECS,
    )
}

#[cfg(test)]
#[allow(clippy::too_many_arguments)]
pub(crate) fn invoke_hosted_app_tool_with(
    auth_dir: &Path,
    message_id: &str,
    target: &crate::remote_cli::RemoteTarget,
    slot: &crate::remote_cli::AgentSlot,
    name: &str,
    args: &Value,
    wake_timeout: u64,
) -> Result<String> {
    let call = parse_hosted_app_call(name, args)?;
    execute_hosted_app_call_with(auth_dir, message_id, target, slot, call, wake_timeout)
}

fn execute_hosted_app_call_with(
    auth_dir: &Path,
    message_id: &str,
    target: &crate::remote_cli::RemoteTarget,
    slot: &crate::remote_cli::AgentSlot,
    call: HostedAppToolCall,
    wake_timeout: u64,
) -> Result<String> {
    let deadline = Instant::now()
        .checked_add(Duration::from_secs(wake_timeout))
        .ok_or_else(|| Error::rejected("invalid hosted app wake timeout"))?;
    let mut arguments = Map::new();
    arguments.insert("operation".into(), json!("call"));
    let (tool_label, req_key) = match call {
        HostedAppToolCall::Describe { app } => {
            arguments.insert("tool".into(), json!("app_describe"));
            arguments.insert("body".into(), json!({ "app": app }));
            ("app_describe", None)
        }
        HostedAppToolCall::Skill { app, skill } => {
            arguments.insert("tool".into(), json!("app_skill"));
            arguments.insert("body".into(), json!({ "app": app, "skill": skill }));
            ("app_skill", None)
        }
        HostedAppToolCall::Call {
            app,
            operation,
            args_json,
            reason,
            request_id,
        } => {
            let key = request_id.unwrap_or_else(|| {
                deterministic_app_call_request_id(
                    message_id,
                    &app,
                    &operation,
                    &args_json,
                    reason.as_deref(),
                )
            });
            let mut body = Map::new();
            body.insert("app".into(), json!(app));
            body.insert("operation".into(), json!(operation));
            body.insert("args".into(), json!(args_json));
            if let Some(reason) = reason {
                body.insert("reason".into(), json!(reason));
            }
            arguments.insert("tool".into(), json!("app_call"));
            arguments.insert("key".into(), json!(key));
            arguments.insert("body".into(), Value::Object(body));
            ("app_call", Some(key))
        }
        HostedAppToolCall::PendingActions { id, status } => {
            let mut body = Map::new();
            if let Some(id) = id {
                body.insert("id".into(), json!(id));
            }
            if let Some(status) = status {
                body.insert("status".into(), json!(status));
            }
            arguments.insert("tool".into(), json!("board_pending_actions"));
            arguments.insert("body".into(), Value::Object(body));
            ("board_pending_actions", None)
        }
    };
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
            Err(private_app_conflict_error(tool_label, &body))
        }
        Err(Error::OutcomeUnknown(_)) if tool_label == "app_call" => {
            let key = req_key.unwrap_or_default();
            Err(Error::unknown(format!(
                "app_call outcome is uncertain for request_id '{key}'; inspect board_pending_actions or a read-only status verb (for example whatsapp.status, whatsapp.reply.status, or whatsapp.template.status) before retrying"
            )))
        }
        Err(error) => Err(error),
    }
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

fn execute_private_app_call_with(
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn operator_actions_and_forged_identity_are_not_bridge_tools() {
        for (name, args) in [
            ("wiki_index_status", json!({})),
            ("wiki_index_refresh", json!({})),
            ("wiki_search", json!({"q":"needle","alias":"operator"})),
            ("wiki_search", json!({"q":"needle","as":"operator"})),
            ("issue_show", json!({"id":"--state-dir"})),
            ("issue_bundle", json!({"id":"--state-dir"})),
            (
                "app_run_artifact",
                json!({"artifact_id":"artifact-1","message":"m1","token":"t1","alias":"other"}),
            ),
            (
                "app_run_artifact",
                json!({"artifact_id":"artifact-1","message":"m1","token":"t1","provider":"codex"}),
            ),
            (
                "app_run_artifact",
                json!({"artifact_id":"artifact-1","message":"m1","token":"t1","path":"/tmp/x"}),
            ),
            (
                "app_run_artifact",
                json!({"artifact_id":"artifact-1","message":"m1","token":"t1","command":"sh"}),
            ),
            (
                "app_run_artifact",
                json!({"artifact_id":"artifact-1","message":"m1"}),
            ),
            (
                "app_run_artifact",
                json!({"artifact_id":"artifact-1","token":"t1"}),
            ),
            (
                "app_run_artifact",
                json!({"artifact_id":"artifact-1","message":"m1","token":""}),
            ),
            (
                "app_run_artifact",
                json!({"artifact_id":"--help","message":"m1","token":"t1"}),
            ),
        ] {
            assert!(command_args(name, &args, &[]).is_err(), "{name}: {args}");
        }
    }

    /// CAD-1974: the two control values leave the provider's input and become
    /// flags. Sending them inside `--input` would be refused by the platform as
    /// unknown request fields, and omitting them would be refused by the gate.
    #[test]
    fn a_connected_read_marshals_its_controls_as_flags() {
        let generated = [PlatformTool {
            name: "agenticos-provider_search_console_report".into(),
            platform: "agenticos-provider".into(),
            tool: "search_console_report".into(),
            description: "Report".into(),
            effect: "read".into(),
            connected_read: true,
        }];
        let argv = command_args(
            "agenticos-provider_search_console_report",
            &json!({"connection":"con_alpha","max_charge":25,"site_url":"sc-domain:x.test"}),
            &generated,
        )
        .unwrap();
        assert_eq!(
            argv,
            vec![
                "platform",
                "call",
                "search_console_report",
                "--platform",
                "agenticos-provider",
                "--connection",
                "con_alpha",
                "--max-charge",
                "25",
                "--input",
                r#"{"site_url":"sc-domain:x.test"}"#,
            ]
        );
        // Both controls are required: a call missing either never becomes argv.
        assert!(command_args(
            "agenticos-provider_search_console_report",
            &json!({"max_charge":25}),
            &generated
        )
        .is_err());
        assert!(command_args(
            "agenticos-provider_search_console_report",
            &json!({"connection":"con_alpha"}),
            &generated
        )
        .is_err());
        let error = command_args(
            "agenticos-provider_search_console_report",
            &json!({"connection":"con_alpha","max_charge":"25"}),
            &generated,
        )
        .unwrap_err();
        assert!(error.to_string().contains("max_charge"), "{error}");
    }

    /// CAD-1974: discovery never advertises a tool the gate would refuse for
    /// want of an enrollment this surface cannot perform.
    #[test]
    fn an_unavailable_platform_tool_is_not_advertised() {
        let listing = json!({"platforms": [
            {"platform": "agenticos-provider",
             "tools": [
                {"tool":"search_console_report","effect":"read","direct":true,
                 "connected_read":true,"available":true,"label":"Report"},
                {"tool":"analytics_report","effect":"read","direct":true,
                 "connected_read":true,"available":false,
                 "unavailable":"no credential is enrolled for agenticos-provider — run ..."}]},
            {"platform": "local",
             "tools": [{"tool":"publish","effect":"send","direct":true,"available":true}]}
        ]});
        let tools = platform_tools_from(&listing);
        let names: Vec<&str> = tools.iter().map(|tool| tool.name.as_str()).collect();
        assert!(
            names.contains(&"agenticos-provider_search_console_report"),
            "got {names:?}"
        );
        assert!(names.contains(&"local_publish"));
        assert!(
            !names.iter().any(|name| name.contains("analytics")),
            "an unavailable tool must not be offered: {names:?}"
        );
        assert!(tools
            .iter()
            .find(|tool| tool.tool == "search_console_report")
            .is_some_and(|tool| tool.connected_read));
    }

    #[test]
    fn a_generated_platform_tool_marshals_its_arguments() {
        let generated = [PlatformTool {
            name: "agenticos_post_draft".into(),
            platform: "agenticos".into(),
            tool: "post_draft".into(),
            description: "Draft".into(),
            effect: "draft".into(),
            connected_read: false,
        }];
        let argv = command_args(
            "agenticos_post_draft",
            &json!({"connection_id":"conn-1"}),
            &generated,
        )
        .unwrap();
        let expected: Vec<String> = [
            "platform",
            "call",
            "post_draft",
            "--platform",
            "agenticos",
            "--input",
            "{\"connection_id\":\"conn-1\"}",
        ]
        .into_iter()
        .map(str::to_string)
        .collect();
        assert_eq!(argv, expected);
        // The static tools stay reachable, and the listing grows by one.
        assert_eq!(
            tools(&[]).as_array().unwrap().len(),
            STATIC_TOOL_NAMES.len()
        );
        assert_eq!(
            tools(&generated).as_array().unwrap().len(),
            STATIC_TOOL_NAMES.len() + 1
        );
        // A dotted tool slug survives as an MCP-safe name.
        assert_eq!(mcp_name_part("email.send"), "email_send");
        assert_eq!(mcp_name_part("account-images"), "account-images");
    }

    #[test]
    fn generated_names_do_not_collide() {
        let names = generated_tool_names(
            [
                ("a.b", "c", true),
                ("a_b", "c", true),
                ("local", "hidden", false),
            ]
            .into_iter(),
        );
        assert_eq!(names.len(), 2, "a non-direct tool is absent");
        assert_ne!(names[0].0, names[1].0);
        assert_eq!(names[0].0, "a_b_c");
        assert!(names[1].0.starts_with("a_b_c_"), "{}", names[1].0);
    }

    #[test]
    fn private_app_tools_validate_arguments_and_exclude_owner_controls() {
        let valid_sha = format!("sha256:{}", "a".repeat(64));
        let valid_par = format!("par_{}", "b".repeat(32));
        for args in [
            json!({}),
            json!({"package_ref": "pkg_1", "url": "https://github.com/org/repo/releases/download/v1/app.zip"}),
            json!({"package_ref": "../escape"}),
            json!({"url": "http://github.com/org/repo/releases/download/v1/app.zip"}),
            json!({"url": "https://evil.example/org/repo/app.zip"}),
            json!({"url": "https://github.com/org/repo/archive/v1.tar.gz"}),
            json!({"package_ref": "pkg_1", "expected_digest": valid_sha}),
            json!({"package_ref": "pkg_1", "expected_generation": "gen_1"}),
            json!({"package_ref": "pkg_1", "install_id": "bad_id"}),
        ] {
            assert!(parse_private_app_call("private_app_prepare", &args).is_err());
            assert!(command_args("private_app_prepare", &args, &[]).is_err());
        }
        for key in ["path", "file", "org", "alias", "provider"] {
            let args = json!({"package_ref": "pkg_1", key: "val"});
            assert!(parse_private_app_call("private_app_prepare", &args).is_err());
            assert!(command_args("private_app_prepare", &args, &[]).is_err());
        }
        for (name, args) in [
            ("private_app_review_authorize", json!({"id": valid_par})),
            (
                "private_app_update_policy",
                json!({"operation": "read", "install_id": "install_demo"}),
            ),
            ("private_app_status", json!({"id": "par_short"})),
            ("private_app_status", json!({"id": 123})),
            ("private_app_reconcile", json!({"id": "par_short"})),
            ("private_app_reconcile", json!({"id": true})),
            (
                "private_app_apply",
                json!({"id": valid_par, "digest": valid_sha}),
            ),
            (
                "private_app_apply",
                json!({"id": 123, "digest": 456, "zip_sha256": 789}),
            ),
            (
                "private_app_apply",
                json!({"id": valid_par, "digest": "bad", "zip_sha256": valid_sha}),
            ),
        ] {
            assert!(
                parse_private_app_call(name, &args).is_err(),
                "expected refusal for {name}: {args}"
            );
            assert!(command_args(name, &args, &[]).is_err());
        }

        let r1 = deterministic_prepare_request_id(
            "artifact",
            "msg_1",
            &valid_sha,
            Some("install_demo"),
            Some(&valid_sha),
            Some("g1"),
        );
        let r2 = deterministic_prepare_request_id(
            "artifact",
            "msg_1",
            &valid_sha,
            Some("install_demo"),
            Some(&valid_sha),
            Some("g1"),
        );
        let r3 = deterministic_prepare_request_id(
            "artifact",
            "msg_2",
            &valid_sha,
            Some("install_demo"),
            Some(&valid_sha),
            Some("g1"),
        );
        assert!(r1.starts_with("parq_") && r1.len() == 37);
        assert_eq!(r1, r2);
        assert_ne!(r1, r3);
    }

    #[test]
    fn private_app_tools_loopback_end_to_end_and_uncertain_guidance() {
        use crate::local_assignment::reporting;
        use crate::private_app_update::test_helpers;
        use std::sync::{
            atomic::{AtomicUsize, Ordering},
            Arc, Mutex,
        };

        let root = std::env::temp_dir().join(format!("cad2584-mcp-e2e-{}", uuid::Uuid::new_v4()));
        let state_dir = root.join("state");
        let auth_dir = root.join("auth");
        std::fs::create_dir_all(&state_dir).unwrap();
        std::fs::create_dir_all(&auth_dir).unwrap();

        let zip_bytes = b"PK\x03\x04\x14\x00\x00\x00\x00\x00demo-private-app-zip-payload";
        let zip_hex = test_helpers::sha256_hex(zip_bytes);
        let zip_sha256 = format!("sha256:{zip_hex}");
        let pkg_digest = format!("sha256:{}", "d".repeat(64));
        let expected_installed_digest = format!("sha256:{}", "e".repeat(64));
        let review_id = format!("par_{}", "f".repeat(32));
        let artifact_id = format!("art-{}", "1".repeat(32));
        let message_id = "msg-cad2584-e2e";

        let fail_mode = Arc::new(AtomicUsize::new(0));
        let recorded = Arc::new(Mutex::new(Vec::<(String, Value)>::new()));
        let fail_mode_srv = Arc::clone(&fail_mode);
        let recorded_srv = Arc::clone(&recorded);
        let review_id_srv = review_id.clone();
        let pkg_digest_srv = pkg_digest.clone();
        let zip_sha_srv = zip_sha256.clone();

        let (endpoint, handle) = test_helpers::spawn_platform_loopback(
            32,
            artifact_id.clone(),
            zip_hex,
            move |path, req| match path {
                "/__platform/cli/call" => {
                    let args = req["arguments"].clone();
                    let tool = args["tool"].as_str().unwrap_or("").to_string();
                    recorded_srv
                        .lock()
                        .unwrap()
                        .push((tool.clone(), args.clone()));
                    let mode = fail_mode_srv.load(Ordering::SeqCst);
                    if (mode == 1 && tool == "private_app_review_request")
                        || (mode == 2 && tool == "private_app_review_apply")
                    {
                        (500, json!({"ok": false, "error": {"code": "internal"}}))
                    } else if mode == 3 {
                        (
                            409,
                            json!({"ok": false, "error": {"code": "installation_stale"}}),
                        )
                    } else {
                        (
                            200,
                            json!({"ok": true, "data": test_helpers::review_tool_data(&tool, &review_id_srv, &pkg_digest_srv, &zip_sha_srv)}),
                        )
                    }
                }
                _ => (404, json!({"error": {"code": "not_found"}})),
            },
        );

        let ko = test_helpers::kickoff(
            "updater", "CAD-2584", "/tmp/wt", message_id, &endpoint, None,
        );
        reporting::store_kickoff_binding(&state_dir, "acme", &endpoint, &ko, "update private app")
            .unwrap();
        reporting::store_private_app_package(
            &state_dir,
            message_id,
            "pkg_ref_1",
            "app-update.zip",
            zip_bytes,
            Some("install_app1"),
            Some(&expected_installed_digest),
            Some("c1:g1"),
        )
        .unwrap();

        let target = test_helpers::remote_target(&endpoint);
        let slot = test_helpers::write_agent_slot(&state_dir, message_id, &target);
        let expected_req_id = deterministic_prepare_request_id(
            "artifact",
            message_id,
            &zip_sha256,
            Some("install_app1"),
            Some(&expected_installed_digest),
            Some("c1:g1"),
        );

        let call = |name, args: Value| {
            execute_private_app_call_with(
                &auth_dir,
                &state_dir,
                message_id,
                &target,
                &slot,
                parse_private_app_call(name, &args).unwrap(),
                10,
            )
        };
        let call_json = |name, args: Value| -> Value {
            serde_json::from_str(&call(name, args).unwrap()).unwrap()
        };

        assert_eq!(
            call_json("private_app_prepare", json!({"package_ref": "pkg_ref_1"}))["data"]["id"],
            review_id
        );
        assert_eq!(
            call_json("private_app_status", json!({"id": review_id}))["data"]["outcome"],
            "authorized"
        );
        assert_eq!(
            call_json(
                "private_app_apply",
                json!({"id": review_id, "digest": pkg_digest, "zip_sha256": zip_sha256})
            )["data"]["outcome"],
            "applied"
        );

        // Uncertain prepare error names exact request_id for idempotent reconciliation.
        fail_mode.store(1, Ordering::SeqCst);
        let prep_err =
            call("private_app_prepare", json!({"package_ref": "pkg_ref_1"})).unwrap_err();
        assert!(matches!(prep_err, Error::OutcomeUnknown(_)), "{prep_err:?}");
        assert!(
            prep_err.to_string().contains(&expected_req_id),
            "{prep_err}"
        );

        // Uncertain apply error names private_app_reconcile + review id; reconcile succeeds as a read.
        fail_mode.store(2, Ordering::SeqCst);
        let apply_err = call(
            "private_app_apply",
            json!({"id": review_id, "digest": pkg_digest, "zip_sha256": zip_sha256}),
        )
        .unwrap_err();
        assert!(
            matches!(apply_err, Error::OutcomeUnknown(_)),
            "{apply_err:?}"
        );
        let apply_msg = apply_err.to_string();
        assert!(
            apply_msg.contains("private_app_reconcile") && apply_msg.contains(&review_id),
            "{apply_msg}"
        );
        assert_eq!(
            call_json("private_app_reconcile", json!({"id": review_id}))["data"]["outcome"],
            "applied"
        );

        // HTTP 409 conflicts fail closed as Rejected (never returned as Ok).
        fail_mode.store(3, Ordering::SeqCst);
        let conflict_err = call(
            "private_app_apply",
            json!({"id": review_id, "digest": pkg_digest, "zip_sha256": zip_sha256}),
        )
        .unwrap_err();
        assert!(
            matches!(conflict_err, Error::Rejected(_)),
            "{conflict_err:?}"
        );
        assert!(
            conflict_err.to_string().contains("installation_stale"),
            "{conflict_err}"
        );

        let log = recorded.lock().unwrap();
        let req_call = log
            .iter()
            .find(|(tool, _)| tool == "private_app_review_request")
            .unwrap();
        assert_eq!(req_call.1["body"]["artifact_id"], artifact_id);
        assert_eq!(req_call.1["body"]["zip_sha256"], zip_sha256);
        assert_eq!(req_call.1["body"]["install_id"], "install_app1");
        assert_eq!(
            req_call.1["body"]["expected_digest"],
            expected_installed_digest
        );
        assert_eq!(req_call.1["body"]["expected_generation"], "c1:g1");
        assert_eq!(req_call.1["body"]["request_id"], expected_req_id);

        let _ = std::fs::remove_dir_all(&root);
        drop(handle);
    }

    #[test]
    fn hosted_app_tools_advertise_strict_schemas_and_validate_inputs() {
        let listed = tools(&[]);
        let arr = listed.as_array().unwrap();
        for name in [
            "app_describe",
            "app_skill",
            "app_call",
            "board_pending_actions",
        ] {
            let entry = arr
                .iter()
                .find(|t| t["name"] == name)
                .unwrap_or_else(|| panic!("missing tool {name}"));
            assert_eq!(entry["inputSchema"]["additionalProperties"], json!(false));
        }

        assert!(matches!(
            parse_hosted_app_call("app_describe", &json!({"app": "waba"})).unwrap(),
            HostedAppToolCall::Describe { .. }
        ));
        assert!(matches!(
            parse_hosted_app_call("app_skill", &json!({"app": "waba", "skill": "waba-ops"}))
                .unwrap(),
            HostedAppToolCall::Skill { .. }
        ));
        assert!(matches!(
            parse_hosted_app_call(
                "app_call",
                &json!({
                    "app": "waba",
                    "operation": "whatsapp.reply.stage",
                    "args": {"provider": "official", "conversation_id": "conv_1", "text": "hi"},
                    "reason": "reply to customer",
                    "request_id": "req_1"
                })
            )
            .unwrap(),
            HostedAppToolCall::Call { .. }
        ));
        assert!(matches!(
            parse_hosted_app_call("board_pending_actions", &json!({"status": "pending"})).unwrap(),
            HostedAppToolCall::PendingActions { .. }
        ));

        for (name, bad_args) in [
            ("app_describe", json!({})),
            ("app_describe", json!({"app": "Bad_App"})),
            ("app_skill", json!({"app": "waba"})),
            ("app_skill", json!({"app": "waba", "skill": ""})),
            ("app_call", json!({"app": "waba"})),
            (
                "app_call",
                json!({"app": "waba", "operation": "whatsapp.status", "args": "not_object"}),
            ),
            ("app_call", json!({"app": "waba", "operation": "BadOp"})),
            (
                "app_call",
                json!({"app": "waba", "operation": "whatsapp.status", "request_id": "bad id!"}),
            ),
            (
                "app_call",
                json!({"app": "waba", "operation": "whatsapp.status", "extra": true}),
            ),
            ("board_pending_actions", json!({"conversation": "home"})),
            ("board_pending_actions", json!({"status": "executed"})),
        ] {
            assert!(
                parse_hosted_app_call(name, &bad_args).is_err(),
                "expected refusal for {name}: {bad_args}"
            );
        }
    }

    #[test]
    fn hosted_app_tools_loopback_end_to_end_qr_guard_and_uncertain() {
        use crate::local_assignment::reporting;
        use crate::private_app_update::test_helpers;
        use std::sync::{
            atomic::{AtomicUsize, Ordering},
            Arc, Mutex,
        };

        let root = std::env::temp_dir().join(format!("cad2649-mcp-app-{}", uuid::Uuid::new_v4()));
        let state_dir = root.join("state");
        let auth_dir = root.join("auth");
        std::fs::create_dir_all(&state_dir).unwrap();
        std::fs::create_dir_all(&auth_dir).unwrap();

        let message_id = "msg-cad2649-mcp";
        let mode = Arc::new(AtomicUsize::new(0));
        let recorded = Arc::new(Mutex::new(Vec::<(String, Value)>::new()));
        let mode_srv = Arc::clone(&mode);
        let recorded_srv = Arc::clone(&recorded);
        let artifact_id = format!("art-{}", "1".repeat(32));
        let dummy_hex = "0".repeat(64);

        let (endpoint, handle) = test_helpers::spawn_platform_loopback(
            32,
            artifact_id,
            dummy_hex,
            move |path, req| match path {
                "/__platform/cli/call" => {
                    let args = req["arguments"].clone();
                    let tool = args["tool"].as_str().unwrap_or("").to_string();
                    recorded_srv
                        .lock()
                        .unwrap()
                        .push((tool.clone(), args.clone()));
                    match mode_srv.load(Ordering::SeqCst) {
                        1 => (500, json!({"ok": false, "error": {"code": "internal"}})),
                        2 => (
                            200,
                            json!({"ok": true, "data": {"state": "pairing", "qr": "SECRET-QR"}}),
                        ),
                        3 => (
                            200,
                            json!({"ok": true, "data": {"state": "pairing", "qrCode": "CAMEL-QR"}}),
                        ),
                        _ => (
                            200,
                            json!({
                                "ok": true,
                                "data": {
                                    "tool": tool,
                                    "staged": args["body"]["operation"] == "whatsapp.reply.stage",
                                    "action_id": "0123456789abcdef0123456789abcdef"
                                }
                            }),
                        ),
                    }
                }
                _ => (404, json!({"error": {"code": "not_found"}})),
            },
        );

        let ko = test_helpers::kickoff(
            "waba-agent",
            "CAD-2649",
            "/tmp/wt",
            message_id,
            &endpoint,
            None,
        );
        reporting::store_kickoff_binding(&state_dir, "acme", &endpoint, &ko, "handle waba")
            .unwrap();
        let target = test_helpers::remote_target(&endpoint);
        let slot = test_helpers::write_agent_slot(&state_dir, message_id, &target);

        let desc: Value = serde_json::from_str(
            &invoke_hosted_app_tool_with(
                &auth_dir,
                message_id,
                &target,
                &slot,
                "app_describe",
                &json!({"app": "waba"}),
                10,
            )
            .unwrap(),
        )
        .unwrap();
        assert_eq!(desc["data"]["tool"], "app_describe");

        let skill: Value = serde_json::from_str(
            &invoke_hosted_app_tool_with(
                &auth_dir,
                message_id,
                &target,
                &slot,
                "app_skill",
                &json!({"app": "waba", "skill": "waba-ops"}),
                10,
            )
            .unwrap(),
        )
        .unwrap();
        assert_eq!(skill["data"]["tool"], "app_skill");

        let staged: Value = serde_json::from_str(
            &invoke_hosted_app_tool_with(
                &auth_dir,
                message_id,
                &target,
                &slot,
                "app_call",
                &json!({
                    "app": "waba",
                    "operation": "whatsapp.reply.stage",
                    "args": {"provider": "official", "conversation_id": "conv_1", "text": "Hi"},
                    "reason": "customer asked",
                    "request_id": "req_stage_1"
                }),
                10,
            )
            .unwrap(),
        )
        .unwrap();
        assert_eq!(staged["data"]["staged"], true);

        let pending: Value = serde_json::from_str(
            &invoke_hosted_app_tool_with(
                &auth_dir,
                message_id,
                &target,
                &slot,
                "board_pending_actions",
                &json!({"id": "0123456789abcdef0123456789abcdef"}),
                10,
            )
            .unwrap(),
        )
        .unwrap();
        assert_eq!(pending["data"]["tool"], "board_pending_actions");

        // QR payloads (including camelCase variants) are refused even if returned from app_call.
        for qr_mode in [2, 3] {
            mode.store(qr_mode, Ordering::SeqCst);
            let qr_err = invoke_hosted_app_tool_with(
                &auth_dir,
                message_id,
                &target,
                &slot,
                "app_call",
                &json!({"app": "waba", "operation": "whatsapp.status", "args": {"provider": "linked"}}),
                10,
            )
            .unwrap_err();
            assert!(qr_err.to_string().contains("QR"), "{qr_err}");
        }

        // Uncertain app_call names exact request_id and board_pending_actions.
        mode.store(1, Ordering::SeqCst);
        let expected_req = deterministic_app_call_request_id(
            message_id,
            "waba",
            "whatsapp.reply.stage",
            r#"{"conversation_id":"conv_1","provider":"official","text":"Hi"}"#,
            None,
        );
        let unc_err = invoke_hosted_app_tool_with(
            &auth_dir,
            message_id,
            &target,
            &slot,
            "app_call",
            &json!({
                "app": "waba",
                "operation": "whatsapp.reply.stage",
                "args": {"provider": "official", "conversation_id": "conv_1", "text": "Hi"}
            }),
            10,
        )
        .unwrap_err();
        assert!(matches!(unc_err, Error::OutcomeUnknown(_)), "{unc_err:?}");
        let msg = unc_err.to_string();
        assert!(
            msg.contains(&expected_req) && msg.contains("board_pending_actions"),
            "{msg}"
        );

        let log = recorded.lock().unwrap();
        let app_call_req = log.iter().find(|(t, _)| t == "app_call").unwrap();
        assert_eq!(app_call_req.1["key"], "req_stage_1");
        assert!(app_call_req.1["body"]["args"].is_string());

        let _ = std::fs::remove_dir_all(&root);
        drop(handle);
    }

    /// CAD-2662: `memory_match` sends only the extra axes (and an optional
    /// turn pair). A project, role, provider or alias argument is refused by
    /// name, so a caller cannot widen past its own turn from here.
    #[test]
    fn memory_match_refuses_project_role_and_provider_arguments() {
        let (method, params) = memory_match_params(&json!({
            "paths": ["src/adapter/codex.rs"], "components": ["daemon"], "tags": ["memory"]
        }))
        .unwrap();
        assert_eq!(method, "memory_match");
        assert_eq!(
            params,
            json!({"paths": ["src/adapter/codex.rs"], "components": ["daemon"], "tags": ["memory"]})
        );
        let (_, bare) = memory_match_params(&json!({})).unwrap();
        assert_eq!(bare, json!({"paths": [], "components": [], "tags": []}));
        for (key, value) in [
            ("project", json!("other")),
            ("role", json!("pm")),
            ("provider", json!("claude")),
            ("alias", json!("someone")),
            ("issue", json!("CAD-1")),
        ] {
            let mut args = json!({"paths": ["src/x.rs"]});
            args[key] = value;
            let error = memory_match_params(&args).unwrap_err();
            assert_eq!(
                error.to_string(),
                format!("unexpected tool argument '{key}'"),
                "{key}"
            );
        }
        assert!(memory_match_params(&json!({"paths": "src/x.rs"})).is_err());
        assert!(memory_match_params(&json!({"message": "m1"})).is_err());
        let (_, turn) = memory_match_params(&json!({"message": "m1", "token": "t1"})).unwrap();
        assert_eq!(turn["message"], "m1");
        assert_eq!(turn["token"], "t1");
    }

    /// CAD-2662: `memory_propose` builds the CLI's own request through the
    /// shared builder, minus the project the daemon derives from the turn.
    #[test]
    fn memory_propose_sends_the_cli_request_without_a_project() {
        let (method, params) = memory_propose_params(&json!({
            "kind": "gotcha",
            "text": "Fact line\n\n**Why:** w\n\n**How to apply:** h\n",
            "source": "CAD-2662",
            "scope_paths": ["src/adapter/**"],
            "scope_project": false
        }))
        .unwrap();
        assert_eq!(method, "memory_propose");
        let scope = crate::memory::Scope {
            paths: vec!["src/adapter/**".into()],
            ..crate::memory::Scope::default()
        };
        let cli = crate::memory::cli::propose_params(&crate::memory::cli::Proposal {
            project: Some("cadence"),
            kind: "gotcha",
            scope: &scope,
            source: Some("CAD-2662"),
            confidence: None,
            from: None,
            text: Some("Fact line\n\n**Why:** w\n\n**How to apply:** h\n"),
            id: None,
            nature: "judgement",
            audience: "project",
            roles: &[],
            evidence_refs: &[],
            verification_condition: None,
        });
        let mut expected = cli;
        expected.as_object_mut().unwrap().remove("project");
        assert_eq!(params, expected);
        assert!(params.get("project").is_none());
        let error = memory_propose_params(&json!({
            "kind": "rule", "text": "x", "source": "CAD-1", "project": "other"
        }))
        .unwrap_err();
        assert_eq!(error.to_string(), "unexpected tool argument 'project'");
        let missing = memory_propose_params(&json!({"kind": "rule", "text": "x"})).unwrap_err();
        assert_eq!(
            missing.to_string(),
            "required string argument 'source' is missing"
        );
    }

    /// CAD-2663: `thread_search` sends only its query or hit handle, its
    /// bounds and an optional turn pair. An agent, thread or conversation
    /// argument is refused by name, so a call cannot leave its own thread.
    #[test]
    fn thread_search_refuses_agent_thread_and_conversation_arguments() {
        let (method, params) =
            thread_search_params(&json!({"query": "retry budget", "limit": 3})).unwrap();
        assert_eq!(method, "thread_search");
        assert_eq!(params, json!({"query": "retry budget", "limit": 3}));
        let (_, around) =
            thread_search_params(&json!({"around": "csc1_x", "before": 1, "after": 2})).unwrap();
        assert_eq!(around, json!({"around": "csc1_x", "before": 1, "after": 2}));
        for key in ["alias", "thread", "conversation", "project", "agent"] {
            let mut args = json!({"query": "x"});
            args[key] = json!("other");
            let error = thread_search_params(&args).unwrap_err().to_string();
            assert!(error.contains(key), "{key}: {error}");
        }
        assert!(thread_search_params(&json!({"query": "x", "limit": "3"})).is_err());
        assert!(thread_search_params(&json!({"query": "x", "message": "m1"})).is_err());
        let (_, turn) =
            thread_search_params(&json!({"query": "x", "message": "m1", "token": "t1"})).unwrap();
        assert_eq!(turn["message"], "m1");
        assert!(static_tool_names().contains(&"thread_search"));
        for phrase in ["exact fact", "say so instead", "around", "only your own"] {
            assert!(
                THREAD_SEARCH_DESCRIPTION.to_lowercase().contains(phrase),
                "{phrase}"
            );
        }
    }

    #[test]
    fn memory_tool_descriptions_say_when_to_call() {
        for phrase in [
            "at the start of a task",
            "whenever the scope changes",
            "before you repeat an approach that already failed",
        ] {
            assert!(MEMORY_MATCH_DESCRIPTION.contains(phrase), "{phrase}");
        }
        assert!(MEMORY_PROPOSE_DESCRIPTION.contains("never accepted by this call"));
        let listed = tools(&[]);
        for name in ["memory_match", "memory_propose"] {
            assert!(
                listed
                    .as_array()
                    .unwrap()
                    .iter()
                    .any(|tool| tool["name"] == name),
                "{name}"
            );
            assert!(static_tool_names().contains(&name));
        }
    }

    #[test]
    fn issue_bundle_and_workspace_skill_show_args_and_validation() {
        assert!(static_tool_names().contains(&"issue_bundle"));
        assert!(static_tool_names().contains(&"workspace_skill_show"));

        assert_eq!(
            command_args("issue_bundle", &json!({"id": "CAD-42"}), &[]).unwrap(),
            vec!["issue", "bundle", "CAD-42", "--json"]
        );
        assert_eq!(
            command_args(
                "issue_bundle",
                &json!({"id": "CAD-42", "profile_id": "ap_worker_1"}),
                &[]
            )
            .unwrap(),
            vec![
                "issue",
                "bundle",
                "CAD-42",
                "--profile",
                "ap_worker_1",
                "--json"
            ]
        );
        for bad in [
            "bad_id",
            "ap_../etc/passwd",
            "ap_foo/bar",
            " ap_worker_1 ",
            "-ap_worker_1",
        ] {
            assert!(
                command_args(
                    "issue_bundle",
                    &json!({"id": "CAD-42", "profile_id": bad}),
                    &[]
                )
                .is_err(),
                "expected refusal for {bad:?}"
            );
        }

        let state = std::path::Path::new("/tmp/cadence-state");
        let argv = vec![
            "issue".into(),
            "bundle".into(),
            "CAD-42".into(),
            "--json".into(),
        ];
        assert_eq!(
            build_invoke_args(state, Some("demo-company"), &argv).unwrap(),
            vec![
                std::ffi::OsString::from("--org"),
                std::ffi::OsString::from("demo-company"),
                "issue".into(),
                "bundle".into(),
                "CAD-42".into(),
                "--json".into(),
            ]
        );
        assert_eq!(
            build_invoke_args(state, None, &argv).unwrap(),
            vec![
                std::ffi::OsString::from("--state-dir"),
                std::ffi::OsString::from("/tmp/cadence-state"),
                "issue".into(),
                "bundle".into(),
                "CAD-42".into(),
                "--json".into(),
            ]
        );
        assert!(build_invoke_args(state, Some("-bad"), &argv).is_err());
        assert!(build_invoke_args(state, Some(""), &argv).is_err());

        assert_eq!(
            command_args("workspace_skill_show", &json!({"name": "cadence"}), &[]).unwrap(),
            vec!["workspace-skill", "show", "cadence"]
        );
        for bad in ["../cadence", "-flag", "a/b", "a b", ""] {
            assert!(
                command_args("workspace_skill_show", &json!({"name": bad}), &[]).is_err(),
                "expected refusal for {bad:?}"
            );
        }
    }

    #[test]
    fn issue_request_review_marshals_and_validates_strictly() {
        assert!(static_tool_names().contains(&"issue_request_review"));
        let head = "a".repeat(40);
        assert_eq!(
            command_args(
                "issue_request_review",
                &json!({
                    "id": "CAD-42",
                    "project": "cadence",
                    "repo": "favcrm/cadence",
                    "pr": 2412,
                    "head": head,
                }),
                &[],
            )
            .unwrap(),
            vec![
                "issue",
                "request-review",
                "CAD-42",
                "--project",
                "cadence",
                "--repo",
                "favcrm/cadence",
                "--pr",
                "2412",
                "--head",
                &head,
            ]
        );
        for bad in [
            json!({"id": "bad", "project": "cadence", "repo": "favcrm/cadence", "pr": 1, "head": "a".repeat(40)}),
            json!({"id": "CAD-42", "project": "-cadence", "repo": "favcrm/cadence", "pr": 1, "head": "a".repeat(40)}),
            json!({"id": "CAD-42", "project": "CADENCE", "repo": "favcrm/cadence", "pr": 1, "head": "a".repeat(40)}),
            json!({"id": "CAD-42", "project": "cadence", "repo": "bad/repo/extra", "pr": 1, "head": "a".repeat(40)}),
            json!({"id": "CAD-42", "project": "cadence", "repo": "favcrm/..", "pr": 1, "head": "a".repeat(40)}),
            json!({"id": "CAD-42", "project": "cadence", "repo": "favcrm/cadence", "pr": 0, "head": "a".repeat(40)}),
            json!({"id": "CAD-42", "project": "cadence", "repo": "favcrm/cadence", "pr": 1, "head": "not-sha"}),
            json!({"id": "CAD-42", "project": "cadence", "repo": "favcrm/cadence", "pr": 1, "head": "A".repeat(40)}),
            json!({"id": "CAD-42", "project": "cadence", "repo": "favcrm/cadence", "pr": 1, "head": "a".repeat(40), "extra": true}),
        ] {
            assert!(
                command_args("issue_request_review", &bad, &[]).is_err(),
                "expected refusal for {bad}"
            );
        }
        assert!(parse_delivery_request_enqueue_call(&json!({"project": "cadence", "issue": "CAD-3060", "repo": "favcrm/cadence", "pr": 1, "head": "A".repeat(40)})).is_err());
    }

    #[test]
    fn delivery_request_enqueue_validates_schema_elicitation_and_url_mode_only() {
        assert!(static_tool_names().contains(&"delivery_request_enqueue"));
        let tools_json = tools(&[]);
        let entry = tools_json
            .as_array()
            .unwrap()
            .iter()
            .find(|item| item["name"] == "delivery_request_enqueue")
            .expect("delivery_request_enqueue tool registered");
        assert_eq!(entry["inputSchema"]["additionalProperties"], json!(false));

        let head = "b".repeat(40);
        let parsed = parse_delivery_request_enqueue_call(&json!({
            "project": "cadence",
            "issue": "CAD-3060",
            "repo": "favcrm/cadence",
            "pr": 42,
            "head": head,
            "actions": ["accept-revise", "enqueue"],
            "summary": "Review & merge #42"
        }))
        .unwrap();
        assert_eq!(
            parsed,
            DeliveryRequestEnqueueCall {
                project: "cadence".into(),
                issue: "CAD-3060".into(),
                repo: "favcrm/cadence".into(),
                pr: 42,
                head: head.clone(),
                actions: vec!["accept-revise".into(), "enqueue".into()],
                summary: "Review & merge #42".into(),
            }
        );

        let default_no_approve = parse_delivery_request_enqueue_call(&json!({
            "project": "cadence",
            "issue": "CAD-3060",
            "repo": "favcrm/cadence",
            "pr": 42,
            "head": head,
            "actions": ["enqueue"]
        }))
        .unwrap();
        assert!(default_no_approve.summary.starts_with("Enqueue "));

        let dash_summary = parse_delivery_request_enqueue_call(&json!({
            "project": "cadence",
            "issue": "CAD-3060",
            "repo": "favcrm/cadence",
            "pr": 42,
            "head": head,
            "summary": "- fix bug"
        }))
        .unwrap();
        assert_eq!(dash_summary.summary, "- fix bug");

        for bad in [
            json!({"project": "cadence", "issue": "bad", "repo": "favcrm/cadence", "pr": 1, "head": head}),
            json!({"project": "cadence", "issue": "CAD-3060", "repo": "favcrm/cadence", "pr": 1, "head": head, "extra": true}),
            json!({"project": "cadence", "issue": "CAD-3060", "repo": "favcrm/cadence", "pr": 1, "head": head, "actions": []}),
            json!({"project": "cadence", "issue": "CAD-3060", "repo": "favcrm/cadence", "pr": 1, "head": head, "actions": ["approve"]}),
            json!({"project": "cadence", "issue": "CAD-3060", "repo": "favcrm/cadence", "pr": 1, "head": head, "actions": ["approve", "approve", "enqueue"]}),
            json!({"project": "cadence", "issue": "CAD-3060", "repo": "favcrm/cadence", "pr": 1, "head": head, "summary": ""}),
            json!({"project": "cadence", "issue": "CAD-3060", "repo": "favcrm/cadence", "pr": 1, "head": head, "summary": "user"}),
            json!({"project": "cadence", "issue": "CAD-3060", "repo": "favcrm/cadence", "pr": 1, "head": head, "summary": "daemon"}),
            json!({"project": "cadence", "issue": "CAD-3060", "repo": "favcrm/cadence", "pr": 1, "head": head, "summary": "x".repeat(201)}),
            json!({"project": "cadence", "issue": "CAD-3060", "repo": "favcrm/cadence", "pr": 1, "head": head, "summary": "bad\u{0085}ctrl"}),
            json!({"project": "cadence", "issue": "CAD-3060", "repo": "favcrm/cadence", "pr": 1, "head": head, "summary": "line1\nline2"}),
        ] {
            assert!(
                parse_delivery_request_enqueue_call(&bad).is_err(),
                "expected error for {bad}"
            );
        }

        assert!(supports_url_elicitation(
            &json!({"params": {"capabilities": {"elicitation": {"url": {}}}}})
        ));
        assert!(!supports_url_elicitation(
            &json!({"params": {"capabilities": {"elicitation": {"form": {}}}}})
        ));
        assert!(!supports_url_elicitation(
            &json!({"params": {"capabilities": {}}})
        ));

        let elicit = build_url_elicitation_request(
            json!("elicit_1"),
            "acme",
            &json!({
                "id": "apr_1234",
                "short_code": "APR-ABCD1234",
                "repo": "favcrm/cadence",
                "pr": 42,
                "head": head,
                "url": "https://fav-limited.cadencecloud.app/projects/cadence/issues/CAD-3060?approval=apr_1234"
            }),
        )
        .unwrap();
        assert_eq!(elicit["method"], "elicitation/create");
        assert_eq!(elicit["params"]["mode"], "url");
        assert_ne!(elicit["params"]["mode"], "form");
        assert_eq!(elicit["params"]["elicitationId"], "apr_1234");
        assert!(elicit["params"]["message"]
            .as_str()
            .unwrap()
            .contains("cadence --org acme approve APR-ABCD1234"));

        for bad_url in [
            "https://",
            "https:///missing-host",
            "https://fav.example/a b",
            "https://fav.example/a\nb",
            "http://fav.example/insecure",
        ] {
            assert!(
                build_url_elicitation_request(
                    json!("elicit_1"),
                    "acme",
                    &json!({
                        "id": "apr_1234",
                        "short_code": "APR-ABCD1234",
                        "repo": "favcrm/cadence",
                        "pr": 42,
                        "head": head,
                        "url": bad_url
                    }),
                )
                .is_err(),
                "expected error for url {bad_url}"
            );
        }
        assert!(build_url_elicitation_request(
            json!("elicit_1"),
            "acme",
            &json!({
                "id": "apr_1234",
                "short_code": "APR-\x1bBAD",
                "repo": "favcrm/cadence",
                "pr": 42,
                "head": head,
                "url": "https://fav-limited.cadencecloud.app/projects/cadence/issues/CAD-3060?approval=apr_1234"
            }),
        )
        .is_err());

        let (tx, rx) = mpsc::sync_channel::<String>(64);
        let mut pending = VecDeque::new();
        let mut out: Vec<u8> = Vec::new();
        // A JSON-RPC request carrying the same id must be buffered, not treated as our reply.
        tx.send(json!({"jsonrpc":"2.0","id":"elicit_1","method":"tools/list"}).to_string())
            .unwrap();
        for idx in 1..MAX_ELICIT_BUFFERED_LINES {
            tx.send(
                json!({"jsonrpc":"2.0","id":idx,"method":"notifications/progress"}).to_string(),
            )
            .unwrap();
        }
        let (status, buffered) = await_elicitation_reply(
            &json!("elicit_1"),
            &mut out,
            &mut pending,
            &rx,
            Duration::from_millis(200),
        );
        assert_eq!(status, "interrupted");
        assert_eq!(buffered, MAX_ELICIT_BUFFERED_LINES);
        assert_eq!(pending.len(), MAX_ELICIT_BUFFERED_LINES);
    }

    #[test]
    fn delivery_request_enqueue_loopback_end_to_end_url_elicitation_and_fallback() {
        use crate::local_assignment::reporting;
        use crate::private_app_update::test_helpers;
        use std::sync::{
            atomic::{AtomicUsize, Ordering},
            Arc,
        };

        let root = std::env::temp_dir().join(format!("cad3060-mcp-{}", uuid::Uuid::new_v4()));
        let state_dir = root.join("state");
        let auth_dir = root.join("auth");
        std::fs::create_dir_all(&state_dir).unwrap();
        std::fs::create_dir_all(&auth_dir).unwrap();

        let head = "c".repeat(40);
        let other_head = "d".repeat(40);
        let mode = Arc::new(AtomicUsize::new(0));
        let mode_srv = Arc::clone(&mode);
        let head_srv = head.clone();
        let other_head_srv = other_head.clone();
        let artifact_id = format!("art-{}", "1".repeat(32));
        let dummy_hex = "0".repeat(64);

        let (endpoint, handle) = test_helpers::spawn_platform_loopback(
            8,
            artifact_id,
            dummy_hex,
            move |path, req| match path {
                "/__platform/cli/call" => {
                    assert_eq!(req["verb"], "approval_request_create");
                    let args = &req["arguments"];
                    match mode_srv.load(Ordering::SeqCst) {
                        1 => (
                            409,
                            json!({"ok": false, "error": {"code": "gate_not_ready", "message": "CI is still running"}}),
                        ),
                        2 => (
                            200,
                            json!({
                                "ok": true,
                                "request": {
                                    "id": "apr_9999",
                                    "short_code": "APR-MISMATCH",
                                    "project": args["project"],
                                    "issue": args["issue"],
                                    "repo": args["repo"],
                                    "pr": args["pr"],
                                    "head": other_head_srv,
                                    "state": "pending",
                                    "url": "https://fav-limited.cadencecloud.app/projects/cadence/issues/CAD-3060?approval=apr_9999"
                                }
                            }),
                        ),
                        _ => (
                            200,
                            json!({
                                "ok": true,
                                "request": {
                                    "id": "apr_3060",
                                    "short_code": "APR-3060CAFE",
                                    "project": args["project"],
                                    "issue": args["issue"],
                                    "repo": args["repo"],
                                    "pr": args["pr"],
                                    "head": head_srv,
                                    "state": "pending",
                                    "url": "https://fav-limited.cadencecloud.app/projects/cadence/issues/CAD-3060?approval=apr_3060"
                                }
                            }),
                        ),
                    }
                }
                _ => (404, json!({"error": {"code": "not_found"}})),
            },
        );

        let message_id = "msg-cad3060-mcp";
        let ko = test_helpers::kickoff(
            "delivery-agent",
            "CAD-3060",
            "/tmp/wt",
            message_id,
            &endpoint,
            None,
        );
        reporting::store_kickoff_binding(&state_dir, "acme", &endpoint, &ko, "enqueue PR").unwrap();
        let target = test_helpers::remote_target(&endpoint);
        let slot = test_helpers::write_agent_slot(&state_dir, message_id, &target);

        let call_args = json!({
            "project": "cadence",
            "issue": "CAD-3060",
            "repo": "favcrm/cadence",
            "pr": 2431,
            "head": head,
        });

        // 1. URL-mode elicitation happy path with interleaved ping + queued request.
        let call = parse_delivery_request_enqueue_call(&call_args).unwrap();
        let mut next_rpc_id = 1u64;
        let mut stdout: Vec<u8> = Vec::new();
        let mut pending = VecDeque::new();
        let (tx, rx) = mpsc::sync_channel::<String>(8);
        tx.send(json!({"jsonrpc":"2.0","id":"ping_1","method":"ping"}).to_string())
            .unwrap();
        tx.send(json!({"jsonrpc":"2.0","id":77,"method":"tools/list"}).to_string())
            .unwrap();
        tx.send(json!({"jsonrpc":"2.0","id":"elicit_1","result":{"action":"accept"}}).to_string())
            .unwrap();

        let url_out: Value = serde_json::from_str(
            &execute_delivery_request_enqueue_with(
                &auth_dir,
                &target,
                &slot,
                call.clone(),
                10,
                true,
                &mut next_rpc_id,
                &mut stdout,
                &mut pending,
                &rx,
                Duration::from_secs(2),
            )
            .unwrap(),
        )
        .unwrap();
        assert_eq!(url_out["elicitation_mode"], "url");
        assert_eq!(url_out["elicitation_action"], "accept");
        assert_eq!(url_out["queued_inbound"], 1);
        assert_eq!(
            url_out["approve_command"],
            "cadence --org acme approve APR-3060CAFE"
        );
        assert_eq!(pending.len(), 1);
        let emitted: Vec<Value> = String::from_utf8(stdout)
            .unwrap()
            .lines()
            .map(|l| serde_json::from_str::<Value>(l).unwrap())
            .collect();
        assert_eq!(emitted.len(), 2);
        assert_eq!(emitted[0]["method"], "elicitation/create");
        assert_eq!(emitted[0]["params"]["mode"], "url");
        assert_eq!(emitted[1]["id"], "ping_1");

        // 2. Clean CLI fallback when client does not advertise capabilities.elicitation.url.
        let mut fb_stdout: Vec<u8> = Vec::new();
        let fb_out: Value = serde_json::from_str(
            &execute_delivery_request_enqueue_with(
                &auth_dir,
                &target,
                &slot,
                call.clone(),
                10,
                false,
                &mut next_rpc_id,
                &mut fb_stdout,
                &mut pending,
                &rx,
                Duration::from_secs(2),
            )
            .unwrap(),
        )
        .unwrap();
        assert_eq!(fb_out["elicitation_mode"], "fallback_cli");
        assert!(fb_stdout.is_empty());

        // 3. Domain 409 conflict surfaces cleanly without emitting elicitation.
        mode.store(1, Ordering::SeqCst);
        let err_conflict = execute_delivery_request_enqueue_with(
            &auth_dir,
            &target,
            &slot,
            call.clone(),
            10,
            true,
            &mut next_rpc_id,
            &mut fb_stdout,
            &mut pending,
            &rx,
            Duration::from_secs(2),
        )
        .unwrap_err();
        assert!(
            err_conflict.to_string().contains("gate_not_ready"),
            "{err_conflict}"
        );
        assert!(fb_stdout.is_empty());

        // 4. Mismatched head receipt refused fail-closed before emitting elicitation.
        mode.store(2, Ordering::SeqCst);
        let err_head = execute_delivery_request_enqueue_with(
            &auth_dir,
            &target,
            &slot,
            call,
            10,
            true,
            &mut next_rpc_id,
            &mut fb_stdout,
            &mut pending,
            &rx,
            Duration::from_secs(2),
        )
        .unwrap_err();
        assert!(err_head.to_string().contains("does not name"), "{err_head}");
        assert!(fb_stdout.is_empty());

        let _ = std::fs::remove_dir_all(&root);
        drop(handle);
    }

    #[test]
    fn bundle_tools_policy_filters_list_and_refuses_disallowed_calls() {
        let generated = vec![PlatformTool {
            name: "stripe_charges_list".into(),
            platform: "stripe".into(),
            tool: "charges_list".into(),
            description: "List charges".into(),
            effect: "read".into(),
            connected_read: true,
        }];
        let all_tools = tools(&generated);
        let listed_names = |policy: Option<&BundleToolsPolicy>| -> Vec<String> {
            filter_tools_by_policy(all_tools.clone(), policy)
                .as_array()
                .unwrap()
                .iter()
                .map(|entry| entry["name"].as_str().unwrap().to_string())
                .collect()
        };

        // Unrestricted policy advertises everything.
        assert_eq!(listed_names(None).len(), STATIC_TOOL_NAMES.len() + 1);

        // `filter_tools_to_self_only` strips every tool except `self` on fail-closed error paths.
        let self_only = filter_tools_to_self_only(all_tools.clone())
            .as_array()
            .unwrap()
            .iter()
            .map(|entry| entry["name"].as_str().unwrap().to_string())
            .collect::<Vec<_>>();
        assert_eq!(self_only, vec!["self".to_string()]);

        // `deny_all_mcp()` (malformed tools fail-closed) hides & refuses EVERY non-`self` tool,
        // including ungrouped static tools (`memory_propose`, `workspace_skill_show`, etc.).
        let deny_all = BundleToolsPolicy::deny_all_mcp();
        assert_eq!(listed_names(Some(&deny_all)), vec!["self".to_string()]);
        assert!(check_tool_call_policy("self", &json!({}), false, Some(&deny_all)).is_ok());
        for denied in [
            "memory_propose",
            "workspace_skill_show",
            "memory_match",
            "thread_search",
            "issue_show",
            "app_call",
            "wiki_search",
        ] {
            assert!(
                check_tool_call_policy(denied, &json!({}), false, Some(&deny_all)).is_err(),
                "{denied} must fail closed under deny_all_mcp"
            );
        }
        assert!(
            check_tool_call_policy("stripe_charges_list", &json!({}), true, Some(&deny_all))
                .is_err()
        );

        // `disabled_tools: ["wiki", "memory_propose"]` with empty `enabled_tools` hides & refuses wiki,
        // `memory_propose`, and opt-in `cadence_writes` tools, while keeping reads/PR review tools open.
        let wiki_policy = BundleToolsPolicy {
            allowed_apps: None,
            enabled_tools: vec![],
            disabled_tools: vec!["wiki".into(), "memory_propose".into()],
        };
        let names = listed_names(Some(&wiki_policy));
        assert!(names.contains(&"self".to_string()));
        assert!(names.contains(&"issue_show".to_string()));
        assert!(names.contains(&"project_schema".to_string()));
        assert!(names.contains(&"project_financials_summary".to_string()));
        assert!(names.contains(&"issue_request_review".to_string()));
        assert!(names.contains(&"delivery_request_enqueue".to_string()));
        assert!(names.contains(&"memory_match".to_string()));
        assert!(!names.contains(&"wiki_search".to_string()));
        assert!(!names.contains(&"wiki_read".to_string()));
        assert!(!names.contains(&"memory_propose".to_string()));
        for opt_in_tool in [
            "issue_deliverable_submit",
            "issue_set_fields",
            "project_variation_propose",
            "project_quotation_draft",
            "project_bill_submit",
        ] {
            assert!(
                !names.contains(&opt_in_tool.to_string()),
                "{opt_in_tool} must be hidden without cadence_writes"
            );
            let err = check_tool_call_policy(opt_in_tool, &json!({}), false, Some(&wiki_policy))
                .expect_err(
                    "opt-in cadence_writes tool must be refused when enabled_tools lacks it",
                );
            assert!(
                err.to_string()
                    .contains("requires opt-in group 'cadence_writes'"),
                "{err}"
            );
        }
        assert!(check_tool_call_policy("self", &json!({}), false, Some(&wiki_policy)).is_ok());
        assert!(check_tool_call_policy(
            "issue_show",
            &json!({"id": "CAD-1"}),
            false,
            Some(&wiki_policy)
        )
        .is_ok());
        assert!(check_tool_call_policy(
            "issue_request_review",
            &json!({}),
            false,
            Some(&wiki_policy)
        )
        .is_ok());
        assert!(check_tool_call_policy(
            "wiki_search",
            &json!({"q": "x"}),
            false,
            Some(&wiki_policy)
        )
        .is_err());
        assert!(check_tool_call_policy(
            "wiki_read",
            &json!({"path": "global/a.md"}),
            false,
            Some(&wiki_policy)
        )
        .is_err());
        assert!(
            check_tool_call_policy("memory_propose", &json!({}), false, Some(&wiki_policy))
                .is_err()
        );

        // Opting into `cadence_writes` advertises & allows opt-in write tools, unless explicitly disabled.
        let cadence_writes_policy = BundleToolsPolicy {
            allowed_apps: None,
            enabled_tools: vec!["cadence_writes".into()],
            disabled_tools: vec!["project_bill_submit".into()],
        };
        let names = listed_names(Some(&cadence_writes_policy));
        assert!(names.contains(&"issue_set_fields".to_string()));
        assert!(names.contains(&"project_quotation_draft".to_string()));
        assert!(!names.contains(&"project_bill_submit".to_string()));
        assert!(check_tool_call_policy(
            "issue_set_fields",
            &json!({"id": "CAD-1"}),
            false,
            Some(&cadence_writes_policy)
        )
        .is_ok());
        assert!(check_tool_call_policy(
            "project_bill_submit",
            &json!({}),
            false,
            Some(&cadence_writes_policy)
        )
        .is_err());

        // `disabled_tools: ["apps", "catalog", "board", "artifacts", "private_app"]` wins even with `cadence_writes`.
        let grouped_policy = BundleToolsPolicy {
            allowed_apps: None,
            enabled_tools: vec!["cadence_writes".into()],
            disabled_tools: vec![
                "apps".into(),
                "catalog".into(),
                "board".into(),
                "artifacts".into(),
                "private_app".into(),
            ],
        };
        let names = listed_names(Some(&grouped_policy));
        for blocked in [
            "app_describe",
            "app_skill",
            "app_call",
            "stripe_charges_list",
            "issue_show",
            "issue_bundle",
            "delivery_request_enqueue",
            "issue_deliverable_submit",
            "issue_set_fields",
            "app_run_artifact",
            "private_app_prepare",
            "private_app_apply",
        ] {
            assert!(!names.contains(&blocked.to_string()), "{blocked} leaked");
            let is_platform = blocked == "stripe_charges_list";
            assert!(
                check_tool_call_policy(blocked, &json!({}), is_platform, Some(&grouped_policy))
                    .is_err(),
                "{blocked} should be refused"
            );
        }

        // `allowed_apps: []` disables all app_* tools in list & call.
        let no_apps_policy = BundleToolsPolicy {
            allowed_apps: Some(vec![]),
            enabled_tools: vec![],
            disabled_tools: vec![],
        };
        let names = listed_names(Some(&no_apps_policy));
        assert!(!names.contains(&"app_describe".to_string()));
        assert!(!names.contains(&"app_call".to_string()));
        assert!(check_tool_call_policy(
            "app_describe",
            &json!({"app": "github"}),
            false,
            Some(&no_apps_policy)
        )
        .is_err());

        // `allowed_apps: ["github"]` permits github, refuses crm or missing app.
        let github_only = BundleToolsPolicy {
            allowed_apps: Some(vec!["github".into()]),
            enabled_tools: vec![],
            disabled_tools: vec![],
        };
        let names = listed_names(Some(&github_only));
        assert!(names.contains(&"app_describe".to_string()));
        assert!(names.contains(&"app_call".to_string()));
        assert!(check_tool_call_policy(
            "app_describe",
            &json!({"app": "github"}),
            false,
            Some(&github_only)
        )
        .is_ok());
        assert!(check_tool_call_policy(
            "app_call",
            &json!({"app": "GitHub", "operation": "status"}),
            false,
            Some(&github_only)
        )
        .is_ok());
        assert!(check_tool_call_policy(
            "app_describe",
            &json!({"app": "crm"}),
            false,
            Some(&github_only)
        )
        .is_err());
        assert!(check_tool_call_policy(
            "app_skill",
            &json!({"app": "crm", "skill": "s"}),
            false,
            Some(&github_only)
        )
        .is_err());
        assert!(check_tool_call_policy(
            "app_call",
            &json!({"app": "crm", "operation": "records.list"}),
            false,
            Some(&github_only)
        )
        .is_err());
        assert!(check_tool_call_policy(
            "app_call",
            &json!({"operation": "status"}),
            false,
            Some(&github_only)
        )
        .is_err());
    }

    #[test]
    fn resolve_bundle_tools_policy_fails_closed_on_identity_binding_and_rpc_errors() {
        use crate::local_assignment::reporting::store_kickoff_binding;
        use crate::local_assignment::Kickoff;
        use std::os::unix::fs::PermissionsExt;

        let dir = tempfile::tempdir().unwrap();
        let org_id = format!("org_{}", "1".repeat(32));

        // 1. Unreachable daemon fails closed (no `Ok(None)`).
        let err_rpc = resolve_active_bundle_tools_policy(dir.path(), "coder1")
            .expect_err("unreachable daemon must fail closed");
        assert!(!err_rpc.to_string().is_empty());

        // 2. Identity mismatch and malformed/missing `running` fail closed.
        assert!(resolve_bundle_tools_from_identity(
            dir.path(),
            "coder1",
            &json!({"alias": "other-agent", "running": []})
        )
        .is_err());
        assert!(resolve_bundle_tools_from_identity(
            dir.path(),
            "coder1",
            &json!({"alias": "coder1", "running": "not-an-array"})
        )
        .is_err());
        assert!(resolve_bundle_tools_from_identity(
            dir.path(),
            "coder1",
            &json!({"alias": "coder1", "running": [{"id": ""}]})
        )
        .is_err());

        // 3. Native turn (no `.bind` file) yields `Ok(None)`.
        assert_eq!(
            resolve_bundle_tools_from_identity(
                dir.path(),
                "coder1",
                &json!({"alias": "coder1", "running": [{"id": "native-msg-1"}]})
            )
            .unwrap(),
            None
        );

        // 4. Two held hosted turns merge conservatively (`allowed_apps` intersection + `disabled_tools` union).
        let store_turn = |msg_id: &'static str, claim_id: &'static str, bundle: Value| {
            let ko = Kickoff {
                alias: "coder1",
                issue_id: "CAD-3064",
                assignment_id: "hla_00000000000000000000000000000001",
                worktree: "/tmp/wt",
                message_id: msg_id,
                claim_id,
                generation: 1,
                organization_id: &org_id,
                audience: "https://acme.example",
                subject_id: Some("sub_12345"),
                issuer: Some("https://auth.example"),
                profile_id: None,
                action: "start",
                note: None,
                review: None,
                task_bundle: Some(bundle),
            };
            store_kickoff_binding(dir.path(), "acme", "https://acme.example", &ko, "go").unwrap();
        };
        store_turn(
            "msg-guard-1",
            "hlc_00000000000000000000000000000001",
            json!({"tools": {"allowed_apps": ["github", "waba"], "enabled_tools": ["cadence_writes", "channels_post"], "disabled_tools": ["wiki"]}}),
        );
        store_turn(
            "msg-guard-2",
            "hlc_00000000000000000000000000000002",
            json!({"tools": {"allowed_apps": ["waba", "crm"], "enabled_tools": ["cadence_writes"], "disabled_tools": ["catalog"]}}),
        );
        let merged = resolve_bundle_tools_from_identity(
            dir.path(),
            "coder1",
            &json!({
                "alias": "coder1",
                "running": [{"id": "msg-guard-1"}, {"id": "msg-guard-2"}]
            }),
        )
        .unwrap()
        .expect("merged policy present");
        assert_eq!(merged.allowed_apps, Some(vec!["waba".to_string()]));
        assert_eq!(merged.enabled_tools, vec!["cadence_writes".to_string()]);
        assert_eq!(
            merged.disabled_tools,
            vec!["wiki".to_string(), "catalog".to_string()]
        );

        // 5. Non-private (0o644) or symlinked `.bind` file fails closed.
        let bind_file = dir.path().join("hosted-assignments/msg-guard-1.bind");
        std::fs::set_permissions(&bind_file, std::fs::Permissions::from_mode(0o644)).unwrap();
        assert!(resolve_bundle_tools_from_identity(
            dir.path(),
            "coder1",
            &json!({"alias": "coder1", "running": [{"id": "msg-guard-1"}]})
        )
        .is_err());

        std::fs::remove_file(&bind_file).unwrap();
        let target_bind = dir.path().join("hosted-assignments/msg-guard-2.bind");
        std::os::unix::fs::symlink(&target_bind, &bind_file).unwrap();
        assert!(resolve_bundle_tools_from_identity(
            dir.path(),
            "coder1",
            &json!({"alias": "coder1", "running": [{"id": "msg-guard-1"}]})
        )
        .is_err());
    }

    #[test]
    fn compact_discovery_hides_full_list_and_respects_bundle_policy() {
        let generated = vec![PlatformTool {
            name: "stripe_charges_list".into(),
            platform: "stripe".into(),
            tool: "charges_list".into(),
            description: "List charges".into(),
            effect: "read".into(),
            connected_read: true,
        }];
        let all_tools = tools(&generated);

        // Unrestricted catalog collapses to [self, find_tools, use_tool].
        let unrestricted = filter_tools_by_policy(all_tools.clone(), None);
        let compact = compact_advertised_tools(&unrestricted);
        let compact_names: Vec<&str> = compact
            .as_array()
            .unwrap()
            .iter()
            .filter_map(|e| e.get("name").and_then(Value::as_str))
            .collect();
        assert_eq!(compact_names, vec!["self", "find_tools", "use_tool"]);

        // Fail-closed self-only catalog stays strictly ["self"].
        let deny_all = BundleToolsPolicy::deny_all_mcp();
        let denied_filtered = filter_tools_by_policy(all_tools.clone(), Some(&deny_all));
        let denied_compact = compact_advertised_tools(&denied_filtered);
        let denied_names: Vec<&str> = denied_compact
            .as_array()
            .unwrap()
            .iter()
            .filter_map(|e| e.get("name").and_then(Value::as_str))
            .collect();
        assert_eq!(denied_names, vec!["self"]);

        // Filtered find_tools overview/query/id never leak disallowed tools.
        let policy = BundleToolsPolicy {
            allowed_apps: Some(vec![]),
            enabled_tools: vec![],
            disabled_tools: vec!["wiki".into(), "catalog".into()],
        };
        let filtered = filter_tools_by_policy(all_tools, Some(&policy));
        let overview: Value =
            serde_json::from_str(&execute_find_tools(&json!({}), &filtered).unwrap()).unwrap();
        assert!(overview["groups"].get("wiki").is_none());
        assert!(overview["groups"].get("catalog").is_none());
        assert!(overview["groups"].get("apps").is_none());
        assert!(overview["groups"].get("board").is_some());

        let search: Value = serde_json::from_str(
            &execute_find_tools(&json!({"query": "issue"}), &filtered).unwrap(),
        )
        .unwrap();
        let match_ids: Vec<&str> = search["matches"]
            .as_array()
            .unwrap()
            .iter()
            .filter_map(|m| m["id"].as_str())
            .collect();
        assert!(match_ids.contains(&"issue_show"));
        assert!(!match_ids.contains(&"issue_deliverable_submit"));
        assert!(!match_ids.contains(&"wiki_search"));

        let detail: Value = serde_json::from_str(
            &execute_find_tools(&json!({"id": "issue_show"}), &filtered).unwrap(),
        )
        .unwrap();
        assert_eq!(detail["tool"]["name"], "issue_show");
        assert!(detail["tool"]["inputSchema"].is_object());
        assert!(execute_find_tools(&json!({"id": "wiki_search"}), &filtered).is_err());
        assert!(execute_find_tools(&json!({"id": "issue_deliverable_submit"}), &filtered).is_err());
        assert!(
            execute_find_tools(&json!({"query": "issue", "id": "issue_show"}), &filtered).is_err()
        );
    }

    #[test]
    fn use_tool_parses_args_and_rejects_recursive_or_disallowed_calls() {
        assert_eq!(
            parse_use_tool_args(&json!({"id": "issue_show", "args": {"id": "CAD-1"}})).unwrap(),
            ("issue_show".to_string(), json!({"id": "CAD-1"}))
        );
        assert_eq!(
            parse_use_tool_args(&json!({"id": "issue_show", "args": "{\"id\":\"CAD-2\"}"}))
                .unwrap(),
            ("issue_show".to_string(), json!({"id": "CAD-2"}))
        );
        assert_eq!(
            parse_use_tool_args(&json!({"id": "self"})).unwrap(),
            ("self".to_string(), json!({}))
        );
        assert!(parse_use_tool_args(&json!({"id": "find_tools"})).is_err());
        assert!(parse_use_tool_args(&json!({"id": "use_tool"})).is_err());
        assert!(parse_use_tool_args(&json!({"id": "issue_show", "args": "[1,2]"})).is_err());

        // execute_tool_call enforces BundleToolsPolicy identically for use_tool targets.
        let dir = tempfile::tempdir().unwrap();
        let (tx, rx) = mpsc::sync_channel::<String>(1);
        drop(tx);
        let mut discovered = Some(Vec::new());
        let mut next_id = 1u64;
        let mut stdout: Vec<u8> = Vec::new();
        let mut pending = VecDeque::new();
        let policy = BundleToolsPolicy {
            allowed_apps: None,
            enabled_tools: vec![],
            disabled_tools: vec!["wiki".into()],
        };
        let err_wiki = execute_tool_call(
            dir.path(),
            "coder1",
            "wiki_search",
            &json!({"q": "cadence"}),
            Some(&policy),
            &mut discovered,
            false,
            &mut next_id,
            &mut stdout,
            &mut pending,
            &rx,
        )
        .unwrap_err();
        assert!(err_wiki.to_string().contains("disabled"), "{err_wiki}");

        let err_write = execute_tool_call(
            dir.path(),
            "coder1",
            "issue_deliverable_submit",
            &json!({"id": "CAD-1", "summary": "done"}),
            Some(&policy),
            &mut discovered,
            false,
            &mut next_id,
            &mut stdout,
            &mut pending,
            &rx,
        )
        .unwrap_err();
        assert!(
            err_write.to_string().contains("cadence_writes"),
            "{err_write}"
        );
    }
}
