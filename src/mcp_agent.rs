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
use std::time::Duration;
#[cfg(test)]
#[allow(unused_imports)]
use std::time::Instant;

use serde_json::{json, Map, Value};
#[cfg(test)]
#[allow(unused_imports)]
use sha2::{Digest, Sha256};

use crate::error::{Error, Result};
use crate::local_assignment::reporting::BundleToolsPolicy;
#[cfg(test)]
#[allow(unused_imports)]
use crate::private_app_update::{
    valid_generation, valid_install_id, valid_package_ref, valid_sha256_prefixed,
};

const TOOL_DEADLINE: Duration = Duration::from_secs(35);
pub(super) const ELICIT_WAIT_DEADLINE: Duration = Duration::from_secs(120);
pub(super) const MAX_ELICIT_BUFFERED_LINES: usize = 32;
pub(super) const PRIVATE_APP_WAKE_TIMEOUT_SECS: u64 = 60;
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

pub(crate) use cadence_agent::mcp_tool_names::generated_tool_names;
#[cfg(test)]
use cadence_agent::mcp_tool_names::mcp_name_part;
#[cfg(test)]
pub(crate) use cadence_agent::mcp_tool_names::static_tool_names;
use cadence_agent::mcp_tool_names::STATIC_TOOL_NAMES;

use self::policy_catalog::*;
use self::rpc_params::*;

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

pub(super) fn fields<'a>(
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

pub(super) fn parse_pr_binding_fields(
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

#[path = "mcp_agent/elicitation.rs"]
mod elicitation;
#[path = "mcp_agent/hosted_app.rs"]
mod hosted_app;
#[path = "mcp_agent/policy_catalog.rs"]
mod policy_catalog;
#[path = "mcp_agent/private_app.rs"]
mod private_app;
#[path = "mcp_agent/rpc_params.rs"]
mod rpc_params;

#[cfg(test)]
#[allow(unused_imports)]
use elicitation::{
    await_elicitation_reply, build_url_elicitation_request, execute_delivery_request_enqueue_with,
    parse_delivery_request_enqueue_call, DeliveryRequestEnqueueCall,
};
#[allow(unused_imports)]
use elicitation::{execute_delivery_request_enqueue, next_inbound_line, supports_url_elicitation};
#[cfg(test)]
#[allow(unused_imports)]
pub(crate) use hosted_app::invoke_hosted_app_tool_with;
#[cfg(test)]
#[allow(unused_imports)]
use hosted_app::{deterministic_app_call_request_id, HostedAppToolCall};
#[allow(unused_imports)]
use hosted_app::{execute_hosted_app_call, is_hosted_app_tool, parse_hosted_app_call};
#[cfg(test)]
#[allow(unused_imports)]
pub(crate) use private_app::invoke_private_app_tool_with;
#[cfg(test)]
#[allow(unused_imports)]
use private_app::{deterministic_prepare_request_id, execute_private_app_call_with};
#[allow(unused_imports)]
use private_app::{execute_private_app_call, is_private_app_tool, parse_private_app_call};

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

#[cfg(test)]
#[path = "mcp_agent/tests.rs"]
mod tests;
