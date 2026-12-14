//! The one caller rule for every daemon RPC (CAD-384).
//!
//! [`RULES`] names a rule for EVERY method of `Shared::dispatch`; a test
//! parses the method table from the source, so a method added without
//! a rule fails the build's tests. `Shared::caller_gate` applies the
//! rule before the method runs — a refusal leaves no write.
//!
//! The caller ([`Who`]) comes from the connection alone: the nearest
//! registered pane or enrolled managed endpoint on the peer's `/proc`
//! ancestry IS that agent; deriving none, the peer is the operator only
//! on positive proof ([`crate::peer::operator_proof`], CAD-276). A
//! detached child of an agent — `setsid` + double fork, no agent
//! identity — is [`Who::Unproven`] and is refused by every rule that
//! checks the connection. Request fields never name the caller: an
//! agent is attributed to itself, and a request field naming anyone
//! else (the operator included) is refused.

use serde_json::{json, Value};

use super::IDENTITY_FIELDS;

/// Who is asking to change or delete an agent row — derived from the
/// connection, never from a request field (CAD-149, CAD-304 S3). The
/// daemon builds it from the peer's `/proc` ancestry (the nearest
/// registered pane or enrolled managed endpoint IS that agent) and,
/// deriving none, from [`crate::peer::operator_proof`]; anything else is refused
/// before a caller exists.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum AgentCaller {
    /// Positive operator proof.
    Operator,
    /// A registered agent, by alias.
    Agent(String),
}

impl AgentCaller {
    /// `(by, by_kind)` for audit events.
    pub(crate) fn audit(&self) -> (&str, &'static str) {
        match self {
            AgentCaller::Operator => ("operator", "operator"),
            AgentCaller::Agent(alias) => (alias, "agent"),
        }
    }
}

/// What a mutation of an agent can do — the key class of the policy.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum AgentMutation {
    /// Only self-service params (model, effort — see
    /// `registry::ParamClass::SelfService`).
    SelfService,
    /// Anything else: trust-bearing or posture params, and removal
    /// (which deletes the agent's history).
    Controlled,
    /// Steering the agent's queue (CAD-158): an `urgent` send, or one
    /// that supersedes its queued messages. Never self-service — and a
    /// worker is never its PM's PM, so worker output cannot jump its
    /// PM's queue.
    Steer,
}

/// The one rule for "may `caller` mutate agent `target`" (CAD-149,
/// shared with `agent remove`/`agent gc`, CAD-304 S3). `target_pm` is
/// the target's own PM — its `params.upstream`.
///
/// - the operator may do anything;
/// - the target's own PM may do anything to it (a PM is never its own
///   PM, even if an upstream names itself);
/// - the agent itself may make a self-service change only (it may not
///   steer its own queue);
/// - everyone else — a peer worker, the PM of another group, a worker
///   writing to its own PM — is refused.
///
/// `Err` is the refusal text, naming the rule.
pub(crate) fn may_mutate_agent(
    caller: &AgentCaller,
    target: &str,
    target_pm: Option<&str>,
    mutation: AgentMutation,
    verb: &str,
) -> Result<(), String> {
    let alias = match caller {
        AgentCaller::Operator => return Ok(()),
        AgentCaller::Agent(alias) => alias.as_str(),
    };
    if alias != target && target_pm == Some(alias) {
        return Ok(());
    }
    let owner = match target_pm.filter(|pm| *pm != target) {
        Some(pm) => format!("the operator or its PM '{pm}'"),
        None => "the operator (it has no PM)".to_string(),
    };
    if mutation == AgentMutation::Steer {
        return Err(format!(
            "{verb} refused: agent '{alias}' may not send urgent or superseding \
             messages to '{target}' — only {owner} may steer '{target}''s queue \
             (steering rule: operator or the recipient's PM, CAD-158)"
        ));
    }
    if alias == target {
        return match mutation {
            AgentMutation::SelfService => Ok(()),
            AgentMutation::Controlled | AgentMutation::Steer => Err(format!(
                "{verb} refused: agent '{alias}' cannot make this change to itself — \
                 an agent may set only its own model/effort; trust-bearing and \
                 posture params and removal of '{target}' belong to {owner} \
                 (caller rule, CAD-149)"
            )),
        };
    }
    Err(format!(
        "{verb} refused: agent '{alias}' cannot change another agent — only \
         '{target}' itself (model/effort) and {owner} may change '{target}' \
         (caller rule, CAD-149)"
    ))
}

/// Who is on the other end of the connection, for [`admit`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Who {
    /// Positive operator proof.
    Operator,
    /// A registered agent, by alias.
    Agent(String),
    /// No agent identity and no operator proof — `why` names the check
    /// that failed.
    Unproven(String),
}

/// Which agent a request acts on.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Target {
    /// The `alias` param.
    Alias,
    /// The recipient of the message named by the `message` param.
    Message,
    /// The `job` param.
    Job,
    /// The job of the task named by the `task` param.
    Task,
}

/// A method's caller rule.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Rule {
    /// Writes nothing — no caller check.
    Read,
    /// Authorized by a secret the request carries (a turn token or a
    /// request handle), not by the connection.
    Bearer,
    /// The handler binds the caller from the connection itself — named
    /// so the reader can find it.
    Handler(&'static str),
    /// Acts on an agent: [`may_mutate_agent`] decides with the target's
    /// own PM. Stamps `by` with the caller.
    OnAgent(Target, AgentMutation),
    /// Acts on a job or one of its tasks: the operator, or the job's
    /// PM bound to a registration that predates the job — a PM removed
    /// and re-registered under the same alias inherits nothing
    /// (CAD-422). Stamps `by` with the caller.
    OnJob(Target),
    /// A write attributed to its caller in `field`: an agent is
    /// attributed to itself; the operator's own value is kept, else
    /// `default`.
    Attributed {
        field: &'static str,
        default: Option<&'static str>,
    },
    /// `shutdown`: the operator, or the agent holding the live rollout
    /// lease under a live operator grant (the rollout owner's `daemon
    /// restart` from its pane); in a sandbox, also a caller tied to none
    /// of its agents.
    Shutdown,
}

use AgentMutation::{Controlled, SelfService};

const BY_OPERATOR: Rule = Rule::Attributed {
    field: "by",
    default: Some("operator"),
};

/// Every `Shared::dispatch` method and its rule.
pub(crate) const RULES: &[(&str, Rule)] = &[
    ("health", Rule::Read),
    ("daemon_info", Rule::Read),
    ("shutdown", Rule::Shutdown),
    ("hosted_local_agent_connect", Rule::Handler("operator_connection_on_agent: explicit workspace binding only")),
    ("hosted_local_agent_disconnect", Rule::Handler("operator_connection_on_agent: original workspace binding only")),
    ("hosted_local_agent_observe", Rule::Handler("operator_connection_on_agent: private hosted informational inbox")),
    ("hosted_review_refresh", Rule::Handler("caller_identity: only the running assigned OMP review can refresh its scoped credential")),
    // CAD-561: the update's drain gate is an operator action — an agent
    // can never stop the fleet's work to push a build. `update_status`
    // is the read side (the board's banner, `cadence update status`).
    (
        "update_drain",
        Rule::Handler("operator_connection (CAD-561)"),
    ),
    ("update_status", Rule::Read),
    // CAD-2215: the one explicit bind of the operator-provisioned
    // scoped-cursor keyring. The handler proves the operator connection
    // itself, before any key file is read; no agent ever passes.
    (
        "scoped_cursor_initialize",
        Rule::Handler("operator_connection (CAD-2215)"),
    ),
    (
        "agent_register",
        Rule::Handler(
            "authorize_register: agent callers by CAD-149; an unattributed caller needs proven_operator (CAD-431)",
        ),
    ),
    // CAD-1752: the static role catalogue - a read.
    ("agent_roles", Rule::Read),
    // CAD-1989: a hire saves a profile; the operator only.
    (
        "agent_profile_create",
        Rule::Handler("operator_connection_on_agent: the operator only; no agent (CAD-1989)"),
    ),
    (
        "agent_profile_context",
        Rule::Handler("operator, or the agent whose own runtime row is registered against that profile (CAD-1989)"),
    ),
    (
        "agent_instructions_set",
        Rule::Handler("operator_connection_on_agent: the operator only; no agent, not even the target or its PM (CAD-1752)"),
    ),
    (
        "agent_skills_set",
        Rule::Handler("operator_connection_on_agent: the operator only; no agent, not even the target or its PM (CAD-2092)"),
    ),
    (
        "agent_tools_set",
        Rule::Handler("operator_connection_on_agent: the operator only; no agent, not even the target or its PM (CAD-2092)"),
    ),
    ("model_defaults_get", Rule::Read),
    (
        "model_defaults_set",
        Rule::Handler("operator_connection (CAD-337)"),
    ),
    (
        "agent_settings_get",
        Rule::Handler("operator_connection (CAD-1548)"),
    ),
    (
        "agent_settings_set",
        Rule::Handler("operator_connection (CAD-1548)"),
    ),
    (
        "agent_settings_catalog",
        Rule::Handler("operator_connection (CAD-1548)"),
    ),
    (
        "agent_settings_sync",
        Rule::Handler("operator_connection (CAD-1548)"),
    ),
    (
        "agent_settings_preview",
        Rule::Handler("operator_connection (CAD-1548)"),
    ),
    (
        "agent_settings_command",
        Rule::Handler(
            "settings_caller: operator, or a settings grant bound to the exact op+payload+revision+agent identity (CAD-1586)",
        ),
    ),
    (
        "cli_settings_command",
        Rule::Handler(
            "cli_caller: re-verified cli_envelope on a proven board relay; human owner or grant-bound agents/<h> principal (CAD-1586)",
        ),
    ),
    ("agent_list", Rule::Handler("agent_read_scope: proven caller or operator relay; CLI envelope re-verified; task bindings scoped")),
    ("agent_show", Rule::Handler("agent_read_scope and cloud projection; optional profile instructions require authorize_agent_mutation(SelfService)")),
    // CAD-886: `agent_wait` answers a strict subset of what `agent_show`
    // discloses (state/reason/message/turn/waited_secs) — same visibility.
    ("agent_wait", Rule::Read),
    (
        "agent_identity",
        Rule::Handler("caller_identity (verified agent endpoint only, CAD-744)"),
    ),
    (
        "agent_send",
        Rule::Handler(
            "thread_sender: the operator's thread write needs proof (CAD-384); \
             send_with: --priority/--supersedes need agent_caller + may_mutate_agent \
             Steer — the operator or the recipient's PM (CAD-158); \
             issue/worktree are refused for every caller — only dispatch_send \
             and task_dispatch write lane tags (CAD-378 R6)",
        ),
    ),
    (
        "agent_ask",
        Rule::Handler(
            "thread_sender: the operator's thread write needs proof (CAD-384); \
             send_with: --priority/--supersedes need agent_caller + may_mutate_agent \
             Steer — the operator or the recipient's PM (CAD-158)",
        ),
    ),
    ("thread_read", Rule::Read),
    (
        "thread_search",
        Rule::Handler("rpc_thread_search: caller_identity and owned active turn; the turn's own thread under the agent read scope (CAD-2663)"),
    ),
    // CAD-1374: the owner activity trail. The handler always proves the
    // operator connection; a present public_session must also be a live
    // board-owner session (AND, not OR). Export records its receipt after
    // the page is built and before its bytes return.
    (
        "activity_query",
        Rule::Handler("activity_owner: operator_connection AND, when public_session is present, a live verified owner session (CAD-1374)"),
    ),
    (
        "activity_export",
        Rule::Handler("activity_owner: operator_connection AND, when public_session is present, a live verified owner session (CAD-1374); prepared receipt written after the page is built, before bytes return"),
    ),
    (
        "pm_activity_prepare",
        Rule::Handler("pm_activity_prepare: agent connections refused (even app grants), operator_connection, and a live board session; a member may prepare only issue_comment_added (CAD-1374)"),
    ),
    (
        "thread_send",
        Rule::Handler("rpc_thread_send: agents refused, operator on proof (CAD-384)"),
    ),
    // CAD-1168: retained chat attachments. Upload is the operator's
    // chat (`operator_chat` — the `thread_send` proof); read is the
    // operator or the master under its live assigned turn.
    (
        "chat_file_upload",
        Rule::Handler("operator_chat: agents refused, operator on proof (CAD-1168)"),
    ),
    (
        "chat_file_read",
        Rule::Handler("operator or the master's live assigned turn (CAD-1168)"),
    ),
    // CAD-1726: canvas artifacts. Put is the master's live assigned turn
    // (scope from that turn); read and versions are the operator's, scope
    // re-proved against the conversation in view.
    (
        "artifact_put",
        Rule::Handler("the master's live assigned turn; scope from the turn, never the request (CAD-1726)"),
    ),
    // CAD-1752: the master's inert proposal to hire a catalogue role -
    // the same live-turn binding as `artifact_put`; nothing is registered.
    (
        "hire_propose",
        Rule::Handler("the master's live assigned turn, in its Home conversation; refuses every other caller; records one inert thread entry (CAD-1752)"),
    ),
    // CAD-2285: the master's form for the operator - the same live-turn,
    // Home-only binding as `hire_propose`; the answer is a chat message.
    (
        "master_ask_form",
        Rule::Handler("the master's live assigned turn, in its Home conversation; refuses every other caller; records one inert form entry (CAD-2285)"),
    ),
    (
        "artifact_read",
        Rule::Handler("operator only on proof; stored scope re-proved against the conversation in view (CAD-1726)"),
    ),
    (
        "artifact_versions",
        Rule::Handler("operator only on proof; stored scope re-proved against the conversation in view (CAD-1726)"),
    ),
    // CAD-1098: the app conversations are the operator's chat, like
    // `thread_send` — one proof (`operator_chat`), identical on the board.
    (
        "conversation_list",
        Rule::Handler("operator_chat: agents refused, operator on proof (CAD-1098 I1)"),
    ),
    (
        "conversation_create",
        Rule::Handler("operator_chat: agents refused, operator on proof (CAD-1098 I1)"),
    ),
    // CAD-818 threads. The work list and the operator's Ask are the
    // operator's chat (`operator_chat`). The topic verbs derive the caller
    // with `topic_caller` (an unproven connection is refused) and then
    // `may_use_topic` (an agent must be a subscriber; create/membership
    // checks live in the handler). The stamp returns counters only.
    (
        "work_conversation_list",
        Rule::Handler("operator_chat: agents refused, operator on proof (CAD-818)"),
    ),
    (
        "work_conversation_read",
        Rule::Handler("operator_chat: agents refused, operator on proof (CAD-818)"),
    ),
    (
        "topic_request",
        Rule::Handler("operator_chat: agents refused, operator on proof (CAD-818)"),
    ),
    (
        "topic_create",
        Rule::Handler("topic_caller: unproven refused; the handler checks the kind and creator (CAD-818)"),
    ),
    (
        "topic_subscribe",
        Rule::Handler("topic_caller: unproven refused; the handler checks membership rights (CAD-818)"),
    ),
    (
        "topic_unsubscribe",
        Rule::Handler("topic_caller: unproven refused; the handler checks membership rights (CAD-818)"),
    ),
    (
        "topic_publish",
        Rule::Handler("topic_caller + may_use_topic: an agent must be a subscriber (CAD-818)"),
    ),
    (
        "topic_read",
        Rule::Handler("topic_caller + may_use_topic: an agent must be a subscriber (CAD-818)"),
    ),
    (
        "threads_stamp",
        Rule::Handler(
            "operator connection (CAD-2215): the global topic/message change \
             counters describe the whole workspace, so only the board watcher \
             reads them; any other caller is refused before the read",
        ),
    ),
    (
        "master_stamp",
        Rule::Handler(
            "operator connection (CAD-2215): the global master change counters \
             describe the whole mailbox, so only the board watcher reads them; \
             any other caller is refused before the read",
        ),
    ),
    ("agent_events", Rule::Read),
    (
        "agent_requests",
        Rule::Handler(
            "agent_caller: pending rows disclose to the operator, the owning \
             agent and its PM — a peer sees none (CAD-506)",
        ),
    ),
    (
        "agent_respond",
        Rule::Handler("authorize_respond: the operator or the requester's PM (CAD-370)"),
    ),
    (
        "request_open",
        Rule::Handler(
            "request_caller: the named agent alone opens its own requests \
             (CAD-452; the stale Unguarded entry corrected, CAD-422)",
        ),
    ),
    ("request_wait", Rule::Bearer),
    ("request_close", Rule::Bearer),
    (
        "agent_ready",
        Rule::Attributed {
            field: "by",
            default: Some("operator"),
        },
    ),
    ("agent_capture", Rule::Handler("app endpoint operator transcript proof (CAD-631)")),
    ("agent_probe", Rule::Handler("app endpoint operator transcript proof (CAD-631)")),
    (
        "agent_answer",
        Rule::Handler("derived_caller: PeerTies (CAD-102)"),
    ),
    (
        "agent_set",
        Rule::Handler("authorize_agent_mutation (CAD-149)"),
    ),
    (
        "agent_recover_submit",
        Rule::Handler("authorize_agent_mutation: the operator or the target's PM (CAD-152)"),
    ),
    (
        "agent_inbox",
        Rule::Handler(
            "rpc_inbox: proven operator, or the agent whose inbox is named",
        ),
    ),
    (
        "agent_inbox_ack",
        Rule::Handler(
            "rpc_inbox_ack: proven operator, or the agent whose inbox is named; \
             cursor resets remain operator-only",
        ),
    ),
    (
        "message_read",
        Rule::Handler(
            "rpc_message_read: proven caller and project scope; an agent may read \
             only its own mail (CAD-565)",
        ),
    ),
    (
        "message_list",
        Rule::Handler(
            "rpc_message_list: proven caller and project scope; an agent lists \
             only its own alias",
        ),
    ),
    (
        "message_report",
        Rule::Handler(
            "rpc_message_report: an explicit id+token reports by bearer possession, \
             with id prefixes enumerating the caller's own alias (operator: \
             global; unproven: exact id only); the id-less default resolves \
             the connection caller's own single held turn (CAD-880)"
        ),
    ),
    (
        "message_reconcile",
        Rule::Handler("operator_connection (CAD-374)"),
    ),
    ("message_cancel", Rule::OnAgent(Target::Message, Controlled)),
    (
        "job_new",
        Rule::Handler(
            "rpc_job_new: the operator, or the agent the job names as its PM \
             creating its own job (CAD-422)",
        ),
    ),
    ("job_list", Rule::Handler("agent_caller + project scope")),
    ("job_show", Rule::Handler("agent_caller + job project")),
    // CAD-1380/AOS-216 member plane: every member_* method re-binds
    // `member_as` to a stored assistant row on a proven operator/board
    // connection only (members_rpc::member_caller); a request field, an
    // agent connection or an unproven one never mints a member identity.
    // CAD-1420: the dedicated platform-projection verb the assist relay
    // calls before state/history/send. Same channel as the member plane —
    // a proven operator/board connection plus a re-verified signed
    // envelope (`proven_operator` inside the handler); an agent or
    // unproven connection never projects a binding.
    (
        "platform_assistant_provision",
        Rule::Handler("proven_operator + re-verified member envelope (CAD-1420)"),
    ),
    // CAD-1568: the remote CLI's principal-bound plane. Every cli_message_*
    // verb re-binds `cli_envelope` on a proven operator/board relay only and
    // cryptographically re-verifies it (cli_rpc::cli_caller); the handler's
    // recipient classes and principal-scoped readback are daemon-enforced —
    // a request field never widens them.
    (
        "cli_message_send",
        Rule::Handler("cli_caller: re-verified human cli_envelope on a proven board relay; hosted master coordination is human-owner only (CAD-1568)"),
    ),
    (
        "cli_message_read",
        Rule::Handler("cli_caller + principal-owned messages only (CAD-1568)"),
    ),
    (
        "cli_message_inbox",
        Rule::Handler("cli_caller: re-verified human-owner cli_envelope for passive inbox inspection (CAD-1568)"),
    ),
    ("member_assist_state", Rule::Handler("member_caller: member_as on a proven board relay only")),
    ("member_assist_history", Rule::Handler("member_caller: member_as on a proven board relay only")),
    ("member_assist_send", Rule::Handler("member_caller: member_as on a proven board relay only")),
    ("member_assist_memory_get", Rule::Handler("member_caller: member_as on a proven board relay only")),
    ("member_assist_memory_edit", Rule::Handler("member_caller: member_as on a proven board relay only")),
    ("member_assist_memory_undo", Rule::Handler("member_caller: member_as on a proven board relay only")),
    ("member_job_request", Rule::Handler("member_caller: member_as on a proven board relay only")),
    ("member_job_list", Rule::Handler("member_caller: member_as on a proven board relay only")),
    ("member_job_evidence", Rule::Handler("member_caller: member_as on a proven board relay only")),
    ("member_job_events", Rule::Handler("member_caller: member_as on a proven board relay only")),
    ("member_job_subscribe", Rule::Handler("member_caller: member_as on a proven board relay only")),
    ("member_job_share", Rule::Handler("member_caller: member_as on a proven board relay only")),
    ("member_job_reconcile", Rule::Handler("member_caller: member_as on a proven board relay only")),
    (
        "assistant_context_update",
        Rule::Handler("rpc_assistant_context_update: bound active member assistant on its own running turn (CAD-2832)"),
    ),
    (
        "assistant_memory_search",
        Rule::Handler("rpc_assistant_memory_search: bound active member assistant on its own private cwd (CAD-2832)"),
    ),
    (
        "assistant_memory_read",
        Rule::Handler("rpc_assistant_memory_read: bound active member assistant on its own private cwd (CAD-2832)"),
    ),
    (
        "assistant_memory_undo",
        Rule::Handler("rpc_assistant_memory_undo: bound active member assistant on its own interactive turn (CAD-2832)"),
    ),
    (
        "assistant_skill_show",
        Rule::Handler("rpc_assistant_skill_show: bound active member assistant for its permitted bundled skills (CAD-2832)"),
    ),
    ("job_events", Rule::Handler("agent_caller + job project")),
    ("job_cancel", Rule::OnJob(Target::Job)),
    ("job_close", Rule::OnJob(Target::Job)),
    ("task_new", Rule::OnJob(Target::Job)),
    ("task_show", Rule::Handler("agent_caller + job project")),
    ("cloud_probe", Rule::Read),
    ("task_dispatch", Rule::OnJob(Target::Task)),
    (
        "task_verdict",
        Rule::Handler("agent_caller: any agent but the assignee/author, or the operator (CAD-372)"),
    ),
    ("task_accept", Rule::OnJob(Target::Task)),
    ("task_sha", Rule::OnJob(Target::Task)),
    ("task_fail", Rule::OnJob(Target::Task)),
    (
        "task_reopen",
        Rule::OnJob(Target::Task),
    ),
    ("task_cancel", Rule::OnJob(Target::Task)),
    (
        "memory_propose",
        Rule::Handler("memory_actor: caller_identity or positive proven_operator"),
    ),
    (
        "memory_review",
        Rule::Handler("memory_actor: caller_identity; native curator evidence"),
    ),
    (
        "memory_finalize",
        Rule::Handler("memory_actor and schema-bound native finalization policy"),
    ),
    ("memory_classify", Rule::Handler("rpc_memory_classify: proven_operator")),
    ("memory_feedback", Rule::Handler("rpc_memory_feedback: caller_identity and owned active turn")),
    (
        "memory_match",
        Rule::Handler("rpc_memory_match: caller_identity and owned active turn; project from the turn (CAD-2662)"),
    ),
    // The handler also admits every covered task's project before writing.
    (
        "monitor_register",
        Rule::Attributed {
            field: "owner",
            default: Some("operator"),
        },
    ),
    ("monitor_list", Rule::Handler("agent_caller + covered task projects")),
    ("monitor_show", Rule::Handler("agent_caller + covered task projects")),
    ("endpoint_add", Rule::Handler("operator_connection: the operator only (CAD-1857)")),
    ("endpoint_list", Rule::Read),
    ("endpoint_show", Rule::Read),
    ("endpoint_verify", Rule::Handler("operator_connection: the operator only (CAD-1857)")),
    ("endpoint_enable", Rule::Handler("operator_connection: the operator only (CAD-1857)")),
    ("endpoint_disable", Rule::Handler("operator_connection: the operator only (CAD-1857)")),
    ("endpoint_remove", Rule::Handler("operator_connection: the operator only (CAD-1857)")),
    ("company_zone_get", Rule::Read),
    ("company_zone_set", Rule::Handler("operator_connection: the operator only (CAD-2378)")),
    ("routine_list", Rule::Handler("admit_routine_read: operator_connection or master (CAD-2317)")),
    ("routine_show", Rule::Handler("admit_routine_read: operator_connection or master (CAD-2317)")),
    ("routine_create", Rule::Handler("operator_connection: the operator only (CAD-2317)")),
    ("routine_update", Rule::Handler("operator_connection: the operator only (CAD-2317)")),
    ("routine_approve", Rule::Handler("operator_connection: the operator only (CAD-2317)")),
    ("routine_run", Rule::Handler("operator_connection: the operator only (CAD-2317)")),
    ("routine_run_decide", Rule::Handler("operator_connection: the operator only (CAD-2317)")),
    ("routine_pause", Rule::Handler("operator_connection: the operator only (CAD-2317)")),
    ("routine_resume", Rule::Handler("operator_connection: the operator only (CAD-2317)")),
    ("routine_remove", Rule::Handler("operator_connection: the operator only (CAD-2317)")),
    ("wiki_propose", BY_OPERATOR),
    ("routine_propose", BY_OPERATOR),
    ("routine_proposal_decide", Rule::Handler("operator_connection: the operator only (CAD-2317)")),
    ("connection_policy_get", Rule::Handler("operator_connection: the operator only (CAD-2317)")),
    ("connection_policy_set", Rule::Handler("operator_connection: the operator only (CAD-2317)")),
    ("credential_request_continue", Rule::Handler("operator_connection: the operator only (CAD-2317)")),
    (
        "monitor_heartbeat",
        Rule::Handler(
            "rpc_monitor_heartbeat: the operator, or the monitor's owner bound \
             to a prior registration and admitted to each covered project (CAD-422)",
        ),
    ),
    ("monitor_alerts", Rule::Handler("agent_caller + covered task projects")),
    // The handler also checks project visibility before acknowledging.
    ("monitor_alert_ack", BY_OPERATOR),
    (
        "monitor_stop",
        Rule::Handler("operator_connection (CAD-373)"),
    ),
    (
        "monitor_dispatch",
        Rule::Handler("operator_connection (CAD-373)"),
    ),
    (
        "agent_unfence",
        Rule::Handler("operator_connection_on_agent (CAD-374)"),
    ),
    ("agent_stop", Rule::OnAgent(Target::Alias, SelfService)),
    (
        "agent_remove",
        Rule::Handler("authorize_agent_mutation (CAD-304 S3)"),
    ),
    (
        "agent_gc",
        Rule::Handler("agent_caller + gc_partition (CAD-304 S3)"),
    ),
    ("agent_gc_plan", Rule::Read),
    (
        "agent_archive_plan",
        Rule::Handler("operator_connection (CAD-1239)"),
    ),
    (
        "agent_archive",
        Rule::Handler("operator_connection (CAD-1239)"),
    ),
    (
        "agent_restore",
        Rule::Handler("operator_connection (CAD-1239)"),
    ),
    ("agent_resume", Rule::OnAgent(Target::Alias, SelfService)),
    (
        "slot_acquire",
        Rule::Handler("slot_or_unregistered: build/test run only for the unregistered label (CAD-113/230/1021)"),
    ),
    (
        "slot_release",
        Rule::Handler("slot_caller: no release for an unregistered caller (CAD-113/230/1021)"),
    ),
    (
        "slot_status",
        Rule::Handler("slot_or_unregistered: read-only, open to the unregistered label (CAD-1021)"),
    ),
    ("slot_reconcile", Rule::Handler("proven_operator (CAD-276)")),
    (
        "slot_launch",
        Rule::Handler("launch_requester: pane, endpoint, operator, or the unregistered label for env-less build/test recipes (CAD-230b/1021)"),
    ),
    (
        "slot_runner",
        Rule::Handler("connection_caller: a derived agent or the operator; the unregistered label reads only its own runner (CAD-230b/422/1021)"),
    ),
    (
        "approval_record",
        Rule::Handler("operator_connection (CAD-217)"),
    ),
    (
        "approval_revoke",
        Rule::Handler("operator_connection (CAD-217)"),
    ),
    (
        "approval_state",
        Rule::Handler("operator_connection + approver allowlist (CAD-1218)"),
    ),
    (
        "approval_revoke_shown",
        Rule::Handler("operator_connection + approver allowlist (CAD-1218)"),
    ),
    (
        "approval_record_shown",
        Rule::Handler("operator_connection + approver allowlist (CAD-1218)"),
    ),
    (
        "approval_designate",
        Rule::Handler("operator_connection_on_agent (CAD-918)"),
    ),
    (
        "business_template_list",
        Rule::Handler("connection_caller: proven operator or registered agent lists workspace templates (CAD-2316)"),
    ),
    (
        "business_template_create",
        Rule::Handler("connection_caller: operator or registered agent drafts a version; unproven refused (CAD-1393)"),
    ),
    (
        "business_template_revise",
        Rule::Handler("connection_caller: operator or registered agent drafts a new version from a base (CAD-1393)"),
    ),
    (
        "business_template_intake",
        Rule::Handler("connection_caller: operator or registered agent reads a reference (CAD-1393)"),
    ),
    (
        "business_template_sample",
        Rule::Handler("connection_caller: operator or registered agent previews a draft or approved version as a labelled SAMPLE; creates nothing (CAD-1393)"),
    ),
    (
        "business_template_show",
        Rule::Handler("connection_caller: proven operator or registered agent reads (CAD-1393)"),
    ),
    (
        "business_template_approve",
        Rule::Handler("operator_connection: human approval of an exact digest, never an agent (CAD-1393)"),
    ),
    (
        "business_document_create",
        Rule::Handler("connection_caller: draft from an approved version only (CAD-1393)"),
    ),
    (
        "business_document_export",
        Rule::Handler("connection_caller: export a retained draft; creates or sends nothing (CAD-1393)"),
    ),
    (
        "business_document_show",
        Rule::Handler("connection_caller: proven operator or registered agent reads (CAD-1393)"),
    ),
    ("approval_designations", Rule::Read),
    (
        "approval_scope",
        Rule::Handler("operator_connection (CAD-918)"),
    ),
    (
        "approval_delegate",
        Rule::Handler(
            "connection_caller: a designated agent only — the operator and unproven \
             callers are refused (CAD-918)",
        ),
    ),
    (
        "plan_propose",
        Rule::Handler("connection_caller: a derived agent or the operator (CAD-422)"),
    ),
    ("plan_approve", Rule::Handler("operator_connection")),
    (
        "idea_decide",
        Rule::Handler("operator_connection (CAD-139)"),
    ),
    ("plan_reject", Rule::Handler("operator_connection")),
    (
        "epic_stage",
        Rule::Handler(
            "connection_caller: a derived agent or the operator (CAD-422); \
             operator_connection into an operator stage or with operator_decision \
             (CAD-432: every board-relayed move)",
        ),
    ),
    ("project_work_approve", Rule::Handler("operator_connection")),
    (
        "area_ack",
        Rule::Handler("rpc_area_ack: the operator, or the area's owner PM by its connection (CAD-378)"),
    ),
    (
        "dispatch_record",
        Rule::Handler(
            "rpc_dispatch_record: the kickoff's attributed sender or the \
             operator; lane + pm bind the message row's daemon-written \
             fields, never a param or the tracker (CAD-378, CAD-467)",
        ),
    ),
    (
        "dispatch_send",
        Rule::Handler(
            "rpc_dispatch_send: the target's PM or the operator (steer gate); \
             an agent caller must also share the issue's holders when it is \
             doing/review; the lane tags come from the daemon's own \
             resolution, never caller fields (CAD-378 R6)",
        ),
    ),
    (
        "issue_kickoff",
        Rule::Handler("operator_connection (CAD-606)"),
    ),
    (
        "issue_kickoff_options",
        Rule::Handler("operator_connection (CAD-606)"),
    ),
    // CAD-1601: the operator recovery of an interrupted tracker write.
    // The two reads expose the tracker's own state and change nothing;
    // the two that decide or apply bind the operator from the
    // connection, so an agent, its detached child and a forged identity
    // field never reach the tracker.
    ("tracker_recovery_review", Rule::Read),
    (
        "tracker_recovery_decide",
        Rule::Handler("operator_connection (CAD-1601)"),
    ),
    (
        "tracker_recovery_execute",
        Rule::Handler("operator_connection (CAD-1601)"),
    ),
    ("tracker_recovery_status", Rule::Read),
    // CAD-608: the issue page's lane card. `lane_show` is a read of the
    // issue's own lane. Every mutation is operator-only inside the
    // handler — an agent, its detached child, and a forged identity
    // field never reach the worktree.
    ("lane_show", Rule::Handler("agent_caller + issue project")),
    (
        "lane_ask",
        Rule::Handler("operator_connection (CAD-608)"),
    ),
    (
        "lane_instruct",
        Rule::Handler("operator_connection (CAD-608)"),
    ),
    (
        "lane_interrupt",
        Rule::Handler("operator_connection (CAD-608)"),
    ),
    (
        "lane_stop",
        Rule::Handler("operator_connection (CAD-608)"),
    ),
    (
        "lane_unfence",
        Rule::Handler("operator_connection (CAD-608)"),
    ),
    (
        "lane_reassign",
        Rule::Handler("operator_connection (CAD-608)"),
    ),
    ("lane_snapshots", Rule::Handler("agent_caller + issue project")),
    (
        "lane_snapshot_diff",
        Rule::Handler("agent_caller + issue project"),
    ),
    (
        "lane_snapshot_undo",
        Rule::Handler("operator_connection (CAD-3086)"),
    ),
    ("app_workspace_migration_recover", Rule::Handler("operator_connection (CAD-667)")),
    ("app_chat_descriptor", Rule::Handler("operator_connection (CAD-1110)")),
    ("app_assistant_actions", Rule::Handler("scoped_chat_assistant: connection-derived agent and live turn (CAD-1184)")),
    ("app_assistant_invoke", Rule::Handler("scoped_chat_assistant: connection-derived agent and live turn (CAD-1184)")),
    ("app_assistant_operation_show", Rule::Handler("scoped_chat_assistant: connection-derived agent and live turn (CAD-1184)")),
    ("app_assistant_actions_operator", Rule::Handler("operator_connection (CAD-1184)")),
    ("app_assistant_operations", Rule::Handler("operator_connection (CAD-1184)")),
    ("app_assistant_operation_operator_show", Rule::Handler("operator_connection (CAD-1184)")),
    ("app_assistant_decision", Rule::Handler("operator_connection (CAD-1184)")),
    ("app_assistant_permissions", Rule::Handler("operator_connection (CAD-1184)")),
    ("app_assistant_permission_revoke", Rule::Handler("operator_connection (CAD-1184)")),
    ("app_assistant_permission_block", Rule::Handler("operator_connection (CAD-1184)")),
    ("app_screen_service_call", Rule::Handler("operator_connection + live scoped screen capability + governed native handler (CAD-811)")),
    ("app_screen_service_slot_prepare", Rule::Handler("operator_connection + live scoped screen capability + native confirmation custody (CAD-811)")),
    ("app_screen_service_slot_confirm", Rule::Handler("operator_connection + live scoped screen capability + bound native confirmation (CAD-811)")),
    ("app_screen_mint", Rule::Handler("operator_connection (CAD-1006)")),
    ("app_media_read", Rule::Handler("operator_connection + consumed live mount + declared media.read (CAD-1365)")),
    ("app_media_chat_attach", Rule::Handler("operator_connection + consumed live mount + declared media.chat.attach (CAD-1482)")),
    ("app_media_publish", Rule::Handler("operator_connection + consumed live mount + declared media.publish (CAD-1365)")),
    ("app_media_import", Rule::Handler("operator_connection + consumed live mount + declared media.import (CAD-1962)")),
    // The frame-GET peer: authority is the burned one-use nonce, not a
    // connection class — the handler binds it to the consuming session.
    ("app_screen_consume", Rule::Handler("operator_connection + burned one-use frame capability + stored-session liveness (CAD-1006)")),
    ("project_work_approvals", Rule::Handler("agent_caller + project scope")),
    ("app_local_install_approve", Rule::Handler("operator_connection (CAD-631)")),
    ("app_local_install_revoke", Rule::Handler("operator_connection (CAD-631)")),
    ("app_run_create", Rule::Handler("operator_connection (CAD-631)")),
    ("app_run_approve", Rule::Handler("operator_connection (CAD-631)")),
    ("app_run_start", Rule::Handler("operator_connection (CAD-1123): create+approve+dispatch from the install team")),
    ("app_install_team_set", Rule::Handler("operator_connection (CAD-1123)")),
    ("app_install_team_show", Rule::Handler("operator_connection (CAD-1123)")),
    ("app_run_cancel", Rule::Handler("operator_connection (CAD-631)")),
    (
        "app_run_retire_legacy",
        Rule::Handler("operator_connection (CAD-622): withdraw a terminal legacy run's unrecorded provenance"),
    ),
    ("app_run_dispatch", Rule::Handler("operator_connection (CAD-631)")),
    ("app_run_show", Rule::Handler("operator_connection (CAD-631)")),
    ("app_run_list", Rule::Handler("operator_connection (CAD-631)")),
    ("app_run_artifact", Rule::Handler("assigned turn or operator (CAD-631)")),
    (
        "app_run_disposition",
        Rule::Handler("operator_connection (CAD-1887): reviewed artifact decision, no release"),
    ),
    (
        "app_run_ticket_reserve",
        Rule::Handler("operator_connection (CAD-1887): one selected proposal"),
    ),
    (
        "app_run_ticket_bind",
        Rule::Handler("operator_connection (CAD-1887): bind the reserved issue"),
    ),
    ("app_binding_quote", Rule::Handler("operator_connection and exact current binding (CAD-632)")),
    // CAD-1177: standalone (no run/agent/team) screen tool invocation —
    // operator connection + the live mount's server-bound action context,
    // read/draft only. A send effect is refused at this door.
    ("app_tool_invoke", Rule::Handler("operator_connection + live mount action context + declared read/draft slot (CAD-1177)")),
    ("app_social_draft_create", Rule::Handler("operator_connection + live mount + context + draft slot (CAD-1177)")),
    ("app_social_image_upload", Rule::Handler("operator_connection + live mount + context + draft slot + bounded JPEG/PNG custody (SOC-32)")),
    ("app_social_upload_asset", Rule::Handler("operator_connection + live mount + context + retained upload custody (SOC-32)")),
    ("app_social_draft_list", Rule::Handler("operator_connection + live mount + context + declared slot (CAD-1177)")),
    ("app_social_draft_show", Rule::Handler("operator_connection + live mount + context + declared slot (CAD-1177)")),
    ("app_social_draft_update", Rule::Handler("operator_connection + live mount + context + draft slot (CAD-1177)")),
    ("app_social_draft_discard", Rule::Handler("operator_connection + live mount + context + draft slot (CAD-1303)")),
    ("app_social_draft_asset", Rule::Handler("operator_connection + live mount + context + attached draft asset (CAD-1177)")),
    ("app_social_sources_show", Rule::Handler("operator_connection + live mount + context + declared slot (CAD-1177)")),
    ("app_social_sources_page", Rule::Handler("operator_connection + live mount + context + declared slot, bounded scoped page (SOC-55)")),
    ("app_social_sources_get", Rule::Handler("operator_connection + live mount + context + declared slot, exact retained receipt (SOC-55)")),
    ("app_social_sources_save", Rule::Handler("operator_connection + live mount + context + draft slot (CAD-1177)")),
    ("app_tool_result", Rule::Handler("operator_connection (CAD-1177)")),
    ("app_tool_results", Rule::Handler("operator_connection (CAD-1177)")),
    ("app_tool_revoke", Rule::Handler("operator_connection + session-owned mount context (CAD-1177)")),
    ("app_run_capability_call", Rule::Handler("active assigned app turn and exact frozen binding (CAD-632)")),
    ("app_run_capability_results", Rule::Handler("operator_connection (CAD-632)")),
    ("app_run_capability_result", Rule::Handler("operator_connection (CAD-632)")),
    ("app_run_capability_asset", Rule::Handler("operator_connection (CAD-632)")),
    ("app_binding_create", Rule::Handler("operator_connection (CAD-692)")),
    ("app_binding_update", Rule::Handler("operator_connection (CAD-692)")),
    ("app_binding_revoke", Rule::Handler("operator_connection (CAD-692)")),
    ("app_binding_show", Rule::Handler("operator_connection (CAD-692)")),
    ("app_binding_list", Rule::Handler("operator_connection (CAD-692)")),
    ("app_binding_publish_set", Rule::Handler("operator_connection (CAD-1123)")),
    ("social_connect_link", Rule::Handler("operator_connection (CAD-1290)")),
    ("social_destinations", Rule::Handler("operator_connection (CAD-1290)")),
    ("app_binding_use_destination", Rule::Handler("operator_connection (CAD-1290)")),
    ("app_effect_stage", Rule::Handler("operator_connection (CAD-692)")),
    ("app_effect_show", Rule::Handler("operator_connection (CAD-692)")),
    ("app_effect_list", Rule::Handler("operator_connection (CAD-692)")),
    ("app_effect_decide", Rule::Handler("operator_connection (CAD-692)")),
    ("app_effect_publish_now", Rule::Handler("operator_connection (CAD-1177)")),
    ("app_effect_confirm_publish", Rule::Handler("operator_connection (CAD-1328)")),
    ("app_effect_schedule", Rule::Handler("operator_connection (CAD-1397)")),
    ("app_effect_reschedule", Rule::Handler("operator_connection (CAD-1397)")),
    ("app_effect_cancel", Rule::Handler("operator_connection (CAD-1397)")),
    ("app_social_effect_confirm", Rule::Handler("operator_connection + live session, install and context-bound effect (CAD-1876)")),
    ("app_social_effect_schedule", Rule::Handler("operator_connection + live session, install and context-bound effect (CAD-1876)")),
    ("app_social_effect_reschedule", Rule::Handler("operator_connection + live session, install and context-bound effect (CAD-1876)")),
    ("app_social_effect_cancel", Rule::Handler("operator_connection + live session, install and context-bound effect (CAD-1876)")),
    ("app_effect_resolve", Rule::Handler("operator_connection (CAD-692)")),
    ("social_publish_media_import", Rule::Handler("operator_connection (CAD-979)")),
    ("social_publish_schedule", Rule::Handler("operator_connection (CAD-771)")),
    ("social_publish_cancel", Rule::Handler("operator_connection (CAD-771)")),
    ("social_publish_show", Rule::Handler("operator_connection (CAD-771)")),
    ("social_publish_list", Rule::Handler("operator_connection (CAD-771)")),
    ("social_publish_claim_due", Rule::Handler("operator_connection (CAD-771)")),
    ("social_publish_send_now", Rule::Handler("operator_connection (CAD-1041)")),
    ("social_publish_reconcile", Rule::Handler("operator_connection (CAD-771)")),
    ("social_publish_report", Rule::Handler("operator_connection (CAD-771)")),
    ("social_publish_start", Rule::Handler("operator_connection (CAD-1123)")),
    ("social_publish_reschedule", Rule::Handler("operator_connection (CAD-1123)")),
    ("app_context_create", Rule::Handler("operator_connection (CAD-690)")),
    ("app_context_list", Rule::Handler("operator_connection (CAD-690)")),
    ("app_context_show", Rule::Handler("operator_connection (CAD-690)")),
    ("app_context_update", Rule::Handler("operator_connection (CAD-690)")),
    ("app_context_archive", Rule::Handler("operator_connection (CAD-690)")),
    ("app_record_create", Rule::Handler("operator_connection (CAD-753)")),
    ("app_record_list", Rule::Handler("operator_connection (CAD-753)")),
    ("app_record_show", Rule::Handler("operator_connection (CAD-753)")),
    ("app_record_update", Rule::Handler("operator_connection (CAD-753)")),
    ("app_record_csv_preview", Rule::Handler("operator_connection (CAD-779)")),
    ("app_record_csv_import", Rule::Handler("operator_connection (CAD-779)")),
    ("app_record_csv_confirm", Rule::Handler("operator_connection (CAD-1014: host-bound confirm receipt mint)")),
    ("app_segment_save", Rule::Handler("operator_connection (CAD-780)")),
    ("app_segment_delete", Rule::Handler("operator_connection (CAD-780)")),
    ("app_segment_show", Rule::Handler("operator_connection (CAD-780)")),
    ("app_segment_list", Rule::Handler("operator_connection (CAD-780)")),
    ("app_exclusion_save", Rule::Handler("operator_connection (CAD-780)")),
    ("app_exclusion_show", Rule::Handler("operator_connection (CAD-780)")),
    ("app_exclusion_list", Rule::Handler("operator_connection (CAD-780)")),
    ("app_suppression_add", Rule::Handler("operator_connection (CAD-780)")),
    ("app_suppression_remove", Rule::Handler("operator_connection (CAD-780)")),
    ("app_suppression_list", Rule::Handler("operator_connection (CAD-780)")),
    ("app_audience_preview", Rule::Handler("operator_connection (CAD-780)")),
    ("app_audience_prepare", Rule::Handler("operator_connection (CAD-780)")),
    ("app_audience_show", Rule::Handler("operator_connection (CAD-780)")),
    ("app_sender_binding_save", Rule::Handler("operator_connection (CAD-782)"),
    ),
    ("app_sender_binding_show", Rule::Handler("operator_connection (CAD-782)"),
    ),
    ("app_sender_binding_list", Rule::Handler("operator_connection (CAD-782)"),
    ),
    ("app_content_save", Rule::Handler("operator_connection (CAD-782)")),
    ("app_works_create", Rule::Handler("operator_connection (CAD-1649)")),
    ("app_works_get", Rule::Handler("operator_connection (CAD-1649)")),
    ("app_works_query", Rule::Handler("operator_connection (CAD-1649)")),
    ("app_works_patch", Rule::Handler("operator_connection (CAD-1649)")),
    ("app_works_trash", Rule::Handler("operator_connection (CAD-1649)")),
    ("app_works_restore", Rule::Handler("operator_connection (CAD-1649)")),
    (
        "app_works_request_review",
        Rule::Handler("operator_connection (CAD-1649)"),
    ),
    ("app_works_review", Rule::Handler("operator_connection (CAD-1649)")),
    ("app_works_export", Rule::Handler("operator_connection (CAD-1649)")),
    // CAD-1827: the read derives authorization and scope from the live
    // install/context; discovery enumerates installed packages by contract.
    ("crm_campaign_work_read", Rule::Handler("operator_connection + verified live campaign-work source and context (CAD-1827)")),
    ("crm_campaign_work_sources", Rule::Handler("operator_connection; declarative discovery of sources that require crm-campaign-work (CAD-1827)")),
    ("app_content_show", Rule::Handler("operator_connection (CAD-782)")),
    ("app_content_clone", Rule::Handler("operator_connection (CAD-1182)")),
    ("app_content_list", Rule::Handler("operator_connection (CAD-782)")),
    ("app_content_render", Rule::Handler("operator_connection (CAD-782)")),
    ("app_content_propose", Rule::Handler("operator_connection (CAD-782)")),
    ("app_content_proposal_request", Rule::Handler("operator_connection (CAD-813)")),
    ("app_content_assistant_propose", Rule::Handler("active assigned chat turn and verified App binding (CAD-813)")),
    ("app_content_assistant_draft", Rule::Handler("active assigned scoped chat turn and verified App binding; one turn one draft, host-derived source, inert pending (CAD-1014)")),
    ("app_record_csv_assistant_import", Rule::Handler("active assigned scoped chat turn and verified App binding (CAD-1014)")),
    ("app_segment_assistant_save", Rule::Handler("active assigned scoped chat turn and verified App binding (CAD-1014)")),
    ("app_segment_assistant_list", Rule::Handler("active assigned scoped chat turn and verified App binding (CAD-1014); read-only, no claim")),
    ("app_segment_assistant_show", Rule::Handler("active assigned scoped chat turn and verified App binding (CAD-1014); read-only, no claim")),
    ("app_record_csv_assistant_preview", Rule::Handler("active assigned scoped chat turn and verified App binding (CAD-1014); read-only preview, no claim")),
    ("app_segment_assistant_preview", Rule::Handler("active assigned scoped chat turn and verified App binding (CAD-1014); bounded membership read, no freeze/send")),
    ("app_content_assistant_proposals", Rule::Handler("active assigned scoped chat turn and verified App binding (CAD-1014); read-only proposal list, no claim")),
    ("app_content_assistant_proposal_show", Rule::Handler("active assigned scoped chat turn and verified App binding (CAD-1014); read-only proposal show, no claim")),
    ("app_content_proposal_show", Rule::Handler("operator_connection (CAD-782)")),
    ("app_content_proposal_render", Rule::Handler("operator_connection (CAD-782); before-Apply preview read (CAD-1014)")),
    ("app_content_proposal_list", Rule::Handler("operator_connection (CAD-782)")),
    ("app_content_proposal_apply", Rule::Handler("operator_connection (CAD-782)")),
    ("app_content_proposal_discard", Rule::Handler("operator_connection (CAD-782)")),
    ("app_content_approve", Rule::Handler("operator_connection (CAD-782)")),
    ("app_content_test_prepare", Rule::Handler("operator_connection (CAD-782)")),
    ("app_content_send_prepare", Rule::Handler("operator_connection (CAD-782)")),
    ("app_workspace_install", Rule::Handler("operator_connection (CAD-667)")),
    ("app_workspace_upgrade", Rule::Handler("operator_connection (CAD-743)")),
    ("app_workspace_install_check", Rule::Handler("operator_connection (CAD-1186)")),
    ("app_workspace_upgrade_check", Rule::Handler("operator_connection (CAD-743)")),
    ("app_workspace_upgrade_recover", Rule::Handler("operator_connection (CAD-743)")),
    ("app_workspace_list", Rule::Handler("operator_connection (CAD-667)")),
    ("app_workspace_show", Rule::Handler("operator_connection (CAD-667)")),
    ("app_workspace_migrate", Rule::Handler("operator_connection (CAD-667)")),
    ("app_workspace_recover", Rule::Handler("operator_connection (CAD-667)")),
    // CAD-1129: the apps Explorer. Reads and member verbs take the
    // operator connection OR a `member_as` the daemon re-proves against
    // a live public member session; writes stay the operator's.
    (
        "app_catalog_list",
        Rule::Handler("operator_connection (+ re-proven member_as for member scope) (CAD-1129)"),
    ),
    (
        "app_catalog_show",
        Rule::Handler("operator_connection (+ re-proven member_as for member scope) (CAD-1129)"),
    ),
    (
        "app_catalog_git_check",
        Rule::Handler("operator_connection (CAD-1129)"),
    ),
    ("app_home", Rule::Handler("operator_connection (+ re-proven member_as for member scope) (CAD-1129)")),
    (
        "app_favorites_get",
        Rule::Handler("operator_connection (+ re-proven member_as for member scope) (CAD-1129)"),
    ),
    (
        "app_favorites_put",
        Rule::Handler("operator_connection (+ re-proven member_as for member scope) (CAD-1129)"),
    ),
    (
        "app_favorites_put_default",
        Rule::Handler("operator_connection (CAD-1129)"),
    ),
    (
        "app_favorites_opened",
        Rule::Handler("operator_connection (+ re-proven member_as for member scope) (CAD-1129)"),
    ),
    (
        "app_install_request",
        Rule::Handler("operator_connection + re-proven member_as requester (CAD-1129)"),
    ),
    (
        "app_install_requests_list",
        Rule::Handler("operator_connection (CAD-1129)"),
    ),
    (
        "app_install_request_dismiss",
        Rule::Handler("operator_connection (CAD-1129)"),
    ),
    (
        "app_workspace_install_entry",
        Rule::Handler("operator_connection (CAD-1129)"),
    ),
    (
        "app_workspace_update_check",
        Rule::Handler("operator_connection (CAD-1129)"),
    ),
    (
        "app_automatic_updates_get",
        Rule::Handler("operator_connection (CAD-1129)"),
    ),
    (
        "app_automatic_updates_set",
        Rule::Handler("operator_connection (CAD-1129)"),
    ),
    (
        "app_workspace_remove_preview",
        Rule::Handler("operator_connection (CAD-1129)"),
    ),
    (
        "app_workspace_remove",
        Rule::Handler("operator_connection (CAD-1129)"),
    ),
    (
        "app_workspace_restore",
        Rule::Handler("operator_connection (CAD-1129)"),
    ),
    (
        "app_member_access_list",
        Rule::Handler("operator_connection + verified operator session when relayed (CAD-2215)"),
    ),
    (
        "app_member_access_grant",
        Rule::Handler("operator_connection + live owner roster + exact conversation (CAD-2215)"),
    ),
    (
        "app_member_access_revoke",
        Rule::Handler("operator_connection + verified operator session when relayed (CAD-2215)"),
    ),
    (
        "workflow_approve",
        Rule::Handler("operator_connection (CAD-487)"),
    ),
    (
        "app_approve",
        Rule::Handler("operator_connection (CAD-547)"),
    ),
    (
        "app_revoke",
        Rule::Handler("operator_connection (CAD-577)"),
    ),
    (
        "app_set_team",
        Rule::Handler("operator_connection (CAD-577)"),
    ),
    (
        "app_add_worker",
        Rule::Handler("operator_connection (CAD-577)"),
    ),
    // CAD-339: the master agent's verbs. `Shared::master_policy` runs
    // before this table for every method (the master's allowlist).
    (
        "master_dispatch",
        Rule::Handler("caller_is_master (CAD-339)"),
    ),
    (
        "question_escalate",
        Rule::Handler("master_or_operator (CAD-339)"),
    ),
    (
        "agent_file_write",
        Rule::Handler("operator_connection (CAD-339)"),
    ),
    (
        "master_identity_set",
        Rule::Handler(
            "operator_connection (CAD-1817): the workspace coordinator's bounded \
             name/tone/look write; the operator's alone",
        ),
    ),
    (
        "master_start",
        Rule::Handler("operator_connection (CAD-339)"),
    ),
    (
        "master_summary",
        Rule::Handler("agent_caller + project scope; `post` needs master_or_operator (CAD-339)"),
    ),
    (
        "master_state",
        Rule::Handler(
            "reader scope + member-private-job authority (CAD-2215): the handler \
             answers for the proved reader — operator, member session, anonymous \
             relay or local agent — never for the whole workspace",
        ),
    ),
    (
        "master_models",
        Rule::Handler(
            "operator_connection (CAD-575): the master's model vocabulary, cost \
             tiers and effort levels for the board's model picker",
        ),
    ),
    (
        "master_command",
        Rule::Handler(
            "operator_connection (CAD-551): the operator's allowlisted provider-session \
             commands for the master — the verb list is the daemon's, never raw input",
        ),
    ),
    // CAD-615: the master files and retries; the operator decides.
    (
        "master_ask_permission",
        Rule::Handler("require_master_caller (CAD-615)"),
    ),
    (
        "master_peek_grant",
        Rule::Handler("require_master_caller (CAD-615)"),
    ),
    (
        "master_permission_use",
        Rule::Handler("require_master_caller (CAD-615)"),
    ),
    (
        "master_permission_allow_once",
        Rule::Handler("operator_connection (CAD-615)"),
    ),
    (
        "master_permission_always",
        Rule::Handler("operator_connection (CAD-615)"),
    ),
    (
        "master_permission_reject",
        Rule::Handler("operator_connection (CAD-615)"),
    ),
    (
        "master_permission_revoke",
        Rule::Handler("operator_connection (CAD-615)"),
    ),
    (
        "master_permission_list",
        Rule::Handler("operator_connection (CAD-615)"),
    ),
    // CAD-574: a Needs-you row suppression is the operator's call —
    // `needs_dismissed.json` is daemon-owned like `area_acks.json`.
    (
        "needs_dismiss",
        Rule::Handler("operator_connection (CAD-574)"),
    ),
    (
        "reports_changed",
        Rule::Handler("proven_operator (CAD-339)"),
    ),
    // CAD-431: the worker loop's review and merge verbs.
    (
        "report_verdict",
        Rule::Handler("agent_caller: the report's assigned reviewer (CAD-431)"),
    ),
    // CAD-447: an answer reaches the question's author.
    (
        "answer_route",
        Rule::Handler("agent_caller: the answer's own recorded author (CAD-447)"),
    ),
    ("delivery_list", Rule::Read),
    (
        "delivery_private_list",
        Rule::Handler("agent_caller / operator_connection (CAD-2215 private read)"),
    ),
    (
        "delivery_private_reconcile",
        Rule::Handler("operator_connection (CAD-2215 private recovery)"),
    ),
    (
        "delivery_legacy_list",
        Rule::Handler("operator_connection (CAD-2215 legacy recovery)"),
    ),
    (
        "delivery_publish",
        Rule::Handler("operator_connection (CAD-2215 local publication)"),
    ),
    (
        "delivery_publish_reconcile",
        Rule::Handler("operator_connection (CAD-2215 publication recovery)"),
    ),
    ("delivery_requirements", Rule::Read),
    (
        "delivery_review_evidence",
        Rule::Handler("operator_connection (CAD-120)"),
    ),
    (
        "delivery_observe",
        Rule::Handler("operator_connection (CAD-431)"),
    ),
    (
        "delivery_merge",
        Rule::Handler("operator_connection (CAD-431)"),
    ),
    (
        "delivery_approve",
        Rule::Handler("operator_connection (CAD-140)"),
    ),
    (
        "delivery_decline",
        Rule::Handler("operator_connection (CAD-431)"),
    ),
    (
        "interrupt",
        Rule::Handler("authorize_agent_mutation / master_dispatched (CAD-323)"),
    ),
    (
        "rollout_grant",
        Rule::Handler("operator_connection (CAD-384)"),
    ),
    (
        "rollout_revoke",
        Rule::Handler("operator_connection (CAD-384)"),
    ),
    (
        "portable_replace",
        Rule::Handler("operator_connection (CAD-1163)"),
    ),
    (
        "portable_replace_preflight",
        Rule::Handler("operator_connection (CAD-1163)"),
    ),
    (
        "portable_activate",
        Rule::Handler("operator_connection (CAD-1163)"),
    ),
    (
        "portable_activate_preflight",
        Rule::Handler("operator_connection (CAD-1163)"),
    ),
    // CAD-1024: the staging allowlist and grant store. Every write is the
    // operator's alone — an agent, a detached child or a forged operator
    // field never reaches `staging_delegate`/`staging_revoke`/
    // `staging_register`. `staging_delegations` is read-only.
    (
        "staging_register",
        Rule::Handler("operator_connection (CAD-1024)"),
    ),
    (
        "staging_delegate",
        Rule::Handler("operator_connection (CAD-1024)"),
    ),
    (
        "staging_revoke",
        Rule::Handler("operator_connection (CAD-1024)"),
    ),
    ("staging_delegations", Rule::Read),
    (
        "project_new",
        Rule::Handler("caller_is_master or operator_connection (CAD-358)"),
    ),
    // CAD-2940: business project metadata, milestones, deliverables, financials & share links.
    (
        "project_patch",
        Rule::Handler("operator_connection (CAD-2942)"),
    ),
    (
        "milestone_upsert",
        Rule::Handler("operator_connection (CAD-2942)"),
    ),
    (
        "issue_deliverable_submit",
        Rule::Handler("resolve_business_actor: attributable agent or operator (CAD-2941)"),
    ),
    (
        "issue_deliverable_decide",
        Rule::Handler("operator_connection (CAD-2941)"),
    ),
    (
        "issue_set_fields",
        Rule::Handler("resolve_business_actor + admit_issue (CAD-2943)"),
    ),
    ("project_schema", Rule::Read),
    ("project_financials_summary", Rule::Read),
    (
        "project_budget_upsert",
        Rule::Handler("operator_connection (CAD-2944)"),
    ),
    (
        "project_variation_propose",
        Rule::Handler("resolve_business_actor: attributable agent or operator (CAD-2944)"),
    ),
    (
        "project_variation_approve",
        Rule::Handler("operator_connection (CAD-2944)"),
    ),
    (
        "project_quotation_draft",
        Rule::Handler("resolve_business_actor: attributable agent or operator (CAD-2944)"),
    ),
    (
        "project_vendor_quote_award",
        Rule::Handler("operator_connection (CAD-2944)"),
    ),
    (
        "project_client_quote_advance",
        Rule::Handler("operator_connection (CAD-2944)"),
    ),
    (
        "project_bill_submit",
        Rule::Handler("resolve_business_actor: attributable agent or operator (CAD-2944)"),
    ),
    (
        "project_client_invoice_draft",
        Rule::Handler("operator_connection (CAD-2944)"),
    ),
    (
        "project_vendor_bill_approve",
        Rule::Handler("operator_connection (CAD-2944)"),
    ),
    (
        "project_vendor_assign",
        Rule::Handler("operator_connection (CAD-2944)"),
    ),
    (
        "project_share_link_create",
        Rule::Handler("operator_connection (CAD-2943)"),
    ),
    (
        "project_share_link_revoke",
        Rule::Handler("operator_connection (CAD-2943)"),
    ),
    (
        "operator_link_mint",
        Rule::Handler("operator_with_secret: operator proof AND the operator secret (CAD-313)"),
    ),
    // CAD-313: the board's session verbs — the nonce or the session
    // token the request carries is the credential.
    (
        "operator_session_open",
        Rule::Handler("nonce bearer; a connection that derives an agent spends it and is refused (CAD-313)"),
    ),
    (
        "operator_session_open_device",
        Rule::Handler("issuer bearer, verified live against the daemon-owned device-login config; agent callers refused pre-mint (CAD-777, CAD-841)"),
    ),
    ("operator_session_check", Rule::Bearer),
    ("credential_entry_session_check", Rule::Bearer),
    (
        "credential_entry_config",
        Rule::Handler("rpc_credential_entry_config: positive operator, pinned deployment metadata only"),
    ),
    (
        "credential_entry_continue_mint",
        Rule::Handler("rpc_credential_entry_continue_mint: positive operator peer and genuine ordinary human session"),
    ),
    (
        "credential_entry_continue_open",
        Rule::Handler("rpc_credential_entry_continue_open: positive operator peer and one-use origin/request-bound entry nonce"),
    ),
    ("operator_session_logout", Rule::Bearer),
    ("operator_session_stolen", Rule::Bearer),
    // CAD-841: the daemon owns the device-login config — boards read
    // issuer+org through the open read; only the operator-secret verbs
    // write it or disclose the allowlist.
    ("device_login_config", Rule::Read),
    (
        "operator_device_login_set",
        Rule::Handler("operator_with_secret: operator proof AND the operator secret (CAD-841)"),
    ),
    (
        "operator_device_login_clear",
        Rule::Handler("operator_with_secret: operator proof AND the operator secret (CAD-841)"),
    ),
    (
        "operator_device_login_show",
        Rule::Handler("operator_with_secret: operator proof AND the operator secret (CAD-841)"),
    ),
    // CAD-526: the platform sign-in exchange — the compact JWS is the
    // credential; a connection that derives an agent is refused before
    // the `jti` is consumed (the handler checks).
    (
        "board_session_open",
        Rule::Handler(
            "assertion bearer; agent callers refused pre-verification (CAD-526)",
        ),
    ),
    ("board_session_check", Rule::Bearer),
    // CAD-1412: the human-actor proof. The connection is the operator's
    // own (`operator_connection` refuses agents); the token is the
    // cookie-only credential, and the handler reads no identity field.
    (
        "human_actor_check",
        Rule::Handler("operator_connection + public session token (CAD-1412)"),
    ),
    // CAD-1412: every human room method names the verified human through
    // the same gate (operator connection + stored verified scope) and the
    // store's room ACL. None grants operator, approval or agent power.
    (
        "human_roster_scope",
        Rule::Handler("operator_connection + verified human session (CAD-1412)"),
    ),
    (
        "human_people_search",
        Rule::Handler("operator_connection + verified human session (CAD-1453)"),
    ),
    (
        "human_rooms_list",
        Rule::Handler("operator_connection + verified human session (CAD-1412)"),
    ),
    (
        "human_dm_open",
        Rule::Handler("operator_connection + verified human session (CAD-1412)"),
    ),
    (
        "human_group_create",
        Rule::Handler("operator_connection + verified human session (CAD-1412)"),
    ),
    (
        "human_room_read",
        Rule::Handler("operator_connection + verified human session (CAD-1412)"),
    ),
    (
        "human_room_post",
        Rule::Handler("operator_connection + verified human session (CAD-1412)"),
    ),
    (
        "issue_comment_mentions",
        Rule::Handler("operator_connection + verified session/operator proof (CAD-2711)"),
    ),
    (
        "human_room_mark_read",
        Rule::Handler("operator_connection + verified human session (CAD-1412)"),
    ),
    (
        "human_room_add",
        Rule::Handler("operator_connection + verified human session (CAD-1412)"),
    ),
    (
        "human_room_remove",
        Rule::Handler("operator_connection + verified human session (CAD-1412)"),
    ),
    // CAD-1423: notification inbox, preferences, mute and push enrollment. Each
    // runs the same human guard; none grants room access, Ask or agent power.
    (
        "human_notification_delivery_prepare",
        Rule::Handler("platform service proof, verified before any business check (CAD-1423)"),
    ),
    (
        "human_notification_delivery_finish",
        Rule::Handler("platform service proof, verified before any business check (CAD-1423)"),
    ),
    (
        "human_push_presence",
        Rule::Handler("operator_connection + verified human session (CAD-1423)"),
    ),
    (
        "human_notifications",
        Rule::Handler("operator_connection + verified human session (CAD-1423)"),
    ),
    (
        "human_notifications_read",
        Rule::Handler("operator_connection + verified human session (CAD-1423)"),
    ),
    (
        "human_notification_prefs_set",
        Rule::Handler("operator_connection + verified human session (CAD-1423)"),
    ),
    (
        "human_room_mute",
        Rule::Handler("operator_connection + verified human session (CAD-1423)"),
    ),
    (
        "human_push_subscribe",
        Rule::Handler("operator_connection + verified human session (CAD-1423)"),
    ),
    (
        "human_push_rebind",
        Rule::Handler("operator_connection + verified human session (CAD-1423)"),
    ),
    (
        "human_push_unsubscribe",
        Rule::Handler("operator_connection + verified human session (CAD-1423)"),
    ),
    (
        "human_agents_list",
        Rule::Handler("operator_connection + verified human session (CAD-1412)"),
    ),
    (
        "human_room_ask",
        Rule::Handler("operator_chat + verified human operator session (CAD-1412)"),
    ),
    // CAD-1129: a member's public session the board opens for
    // `member_as` re-proof. The board relays it over its own operator
    // connection, so it is gated by `operator_connection` — a bearer
    // alone never admits it.
    ("board_session_member", Rule::Handler("operator_connection (CAD-1129)")),
    (
        "operator_sessions",
        Rule::Handler("operator_with_secret: operator proof AND the operator secret (CAD-313)"),
    ),
    (
        "operator_secret_rotate",
        Rule::Handler("operator_with_secret: operator proof AND the operator secret (CAD-313)"),
    ),
    // CAD-366: platform custody and grants (ADR 0006 §5.3) — every
    // custody write is the operator's alone; the reads bind an agent
    // caller to its own grants.
    (
        "platform_enroll",
        Rule::Handler("operator_connection (CAD-366)"),
    ),
    (
        "platform_rotate",
        Rule::Handler("operator_connection (CAD-366)"),
    ),
    (
        "platform_revoke",
        Rule::Handler("operator_connection (CAD-366)"),
    ),
    (
        "platform_grant",
        Rule::Handler("operator_connection (CAD-366)"),
    ),
    (
        "platform_ungrant",
        Rule::Handler("operator_connection (CAD-366)"),
    ),
    (
        "platform_default_set",
        Rule::Handler("operator_connection (CAD-366)"),
    ),
    ("connection_providers", Rule::Handler("rpc_connection")),
    ("connection_list", Rule::Handler("rpc_connection")),
    ("connection_show", Rule::Handler("rpc_connection")),
    ("connection_check", Rule::Handler("rpc_connection")),
    ("connection_create", Rule::Handler("rpc_connection")),
    ("connection_rotate", Rule::Handler("rpc_connection")),
    ("connection_revoke", Rule::Handler("rpc_connection")),
    (
        "connection_test",
        Rule::Handler("rpc_connection: operator_connection (CAD-1065)"),
    ),
    (
        "connection_custody_initialize",
        Rule::Handler("rpc_custody: operator_connection (CAD-1128)"),
    ),
    (
        "connection_custody_unlock",
        Rule::Handler("rpc_custody: operator_connection (CAD-1128)"),
    ),
    (
        "connection_custody_lock",
        Rule::Handler("rpc_custody: operator_connection (CAD-1128)"),
    ),
    (
        "connection_custody_status",
        Rule::Handler("rpc_custody: operator_connection (CAD-1128)"),
    ),
    (
        "credential_request_create",
        Rule::Handler("rpc_credential_entry: positive operator; metadata request only"),
    ),
    (
        "credential_request_show",
        Rule::Handler("rpc_credential_entry: positive operator"),
    ),
    (
        "credential_request_list",
        Rule::Handler("rpc_credential_entry: positive operator"),
    ),
    (
        "credential_request_status",
        Rule::Handler("rpc_credential_entry: positive operator"),
    ),
    (
        "credential_request_cancel",
        Rule::Handler("rpc_credential_entry: positive operator; metadata cancellation only"),
    ),
    (
        "credential_entry_session",
        Rule::Handler("rpc_credential_entry: positive operator and live owner session"),
    ),
    (
        "credential_request_submit",
        Rule::Handler("rpc_credential_entry: positive operator and live owner session"),
    ),
    (
        "protected_management_session",
        Rule::Handler("rpc_protected_management: positive operator and bound owner session"),
    ),
    (
        "protected_management_status",
        Rule::Handler("rpc_protected_management: positive operator, metadata status only"),
    ),
    (
        "protected_management_action",
        Rule::Handler("rpc_protected_management: positive operator and one-use bound management attempt"),
    ),
    ("crm_smtp_bind", Rule::Handler("rpc_crm_smtp")),
    ("crm_smtp_rebind", Rule::Handler("rpc_crm_smtp")),
    ("crm_smtp_revoke", Rule::Handler("rpc_crm_smtp")),
    ("crm_smtp_show", Rule::Handler("rpc_crm_smtp")),
    ("crm_smtp_test_send", Rule::Handler("rpc_crm_smtp")),
    // CAD-1562: every WhatsApp door verb enters `rpc_whatsapp`, whose
    // first act is `operator_connection`.
    ("whatsapp_status", Rule::Handler("rpc_whatsapp")),
    ("whatsapp_connect_session", Rule::Handler("rpc_whatsapp")),
    ("whatsapp_conversations_list", Rule::Handler("rpc_whatsapp")),
    ("whatsapp_conversations_show", Rule::Handler("rpc_whatsapp")),
    ("whatsapp_messages", Rule::Handler("rpc_whatsapp")),
    ("whatsapp_reply_prepare", Rule::Handler("rpc_whatsapp")),
    ("whatsapp_reply_send", Rule::Handler("rpc_whatsapp")),
    ("whatsapp_reply_status", Rule::Handler("rpc_whatsapp")),
    // CAD-1590: door v2 templates and broadcasts, same handler.
    ("whatsapp_templates_list", Rule::Handler("rpc_whatsapp")),
    ("whatsapp_template_show", Rule::Handler("rpc_whatsapp")),
    ("whatsapp_template_prepare", Rule::Handler("rpc_whatsapp")),
    ("whatsapp_template_send", Rule::Handler("rpc_whatsapp")),
    ("whatsapp_template_status", Rule::Handler("rpc_whatsapp")),
    ("whatsapp_broadcasts_list", Rule::Handler("rpc_whatsapp")),
    ("whatsapp_broadcast_show", Rule::Handler("rpc_whatsapp")),
    ("whatsapp_broadcast_estimate", Rule::Handler("rpc_whatsapp")),
    ("whatsapp_broadcast_results", Rule::Handler("rpc_whatsapp")),
    ("whatsapp_broadcast_draft", Rule::Handler("rpc_whatsapp")),
    ("whatsapp_broadcast_test_prepare", Rule::Handler("rpc_whatsapp")),
    ("whatsapp_broadcast_test_send", Rule::Handler("rpc_whatsapp")),
    ("whatsapp_broadcast_prepare", Rule::Handler("rpc_whatsapp")),
    ("whatsapp_broadcast_send", Rule::Handler("rpc_whatsapp")),
    ("whatsapp_broadcast_stop", Rule::Handler("rpc_whatsapp")),
    // CAD-1651: door v3 takeover, same handler.
    ("whatsapp_handoff_set", Rule::Handler("rpc_whatsapp")),
    ("whatsapp_handoff_release", Rule::Handler("rpc_whatsapp")),
    // CAD-786: the send verbs all enter `rpc_crm_send`, whose first
    // act is `operator_connection`.
    ("crm_send_prepare", Rule::Handler("rpc_crm_send")),
    ("crm_send_approve", Rule::Handler("rpc_crm_send")),
    ("crm_send_show", Rule::Handler("rpc_crm_send")),
    ("crm_send_list", Rule::Handler("rpc_crm_send")),
    ("crm_send_resolve", Rule::Handler("rpc_crm_send")),
    ("crm_send_origin_set", Rule::Handler("rpc_crm_send")),
    ("crm_send_origin_show", Rule::Handler("rpc_crm_send")),
    ("crm_autonomy_set", Rule::Handler("rpc_crm_send")),
    ("crm_autonomy_show", Rule::Handler("rpc_crm_send")),
    // CAD-786: the unsubscribe token is the credential — the verb
    // can only add a suppression.
    ("crm_unsubscribe_redeem", Rule::Bearer),
    ("platform_accounts", Rule::Read),
    ("platform_defaults", Rule::Read),
    // CAD-1640: the reviewed tables only — no credential, no network.
    ("platform_tools", Rule::Read),
    (
        "platform_grants",
        Rule::Handler(
            "grant_caller: an agent reads its own grants; the operator reads \
             any (CAD-366)",
        ),
    ),
    (
        "platform_check",
        Rule::Handler(
            "grant_caller: an agent checks its own grants; the operator names \
             the holder (CAD-366)",
        ),
    ),
    // CAD-506: the effect gate (ADR 0006 §5.2, §5.4).
    (
        "platform_call",
        Rule::Handler(
            "request_caller: the calling agent is connection-derived; a proven \
             operator may run read/draft tools, a send still needs an agent \
             (CAD-506, CAD-1642)",
        ),
    ),
    (
        "platform_effects",
        Rule::Handler(
            "effect_caller: an agent reads its own pending effects; the \
             operator reads all (CAD-506)",
        ),
    ),
    (
        "platform_effect_close",
        Rule::Handler(
            "effect_caller: the operator closes any closeable row; an agent \
             closes only its own waiting one (CAD-506)",
        ),
    ),
    // CAD-546: the `local` platform's outbox ledger — the operator's
    // read alone (the board's `/api/outbox` relays it, gated the same).
    (
        "platform_outbox",
        Rule::Handler("operator_connection (CAD-546)"),
    ),
    // CAD-580: the wiki v1 store. Every method binds `wiki_caller` —
    // agent_caller on the connection (unproven refused), reconciled
    // with `wiki_as` (operator connections only; an agent's claim must
    // name itself). `wiki::allowed` then decides per path prefix.
    (
        "wiki_ls",
        Rule::Handler("wiki_caller: agent_caller + wiki_as (CAD-580)"),
    ),
    (
        "wiki_read",
        Rule::Handler("wiki_caller: agent_caller + wiki_as (CAD-580)"),
    ),
    (
        "wiki_write",
        Rule::Handler("wiki_caller: agent_caller + wiki_as (CAD-580)"),
    ),
    (
        "wiki_put_blob",
        Rule::Handler("wiki_caller: agent_caller + wiki_as (CAD-580)"),
    ),
    (
        "wiki_transfer",
        Rule::Handler("wiki_caller + transfer owner/target/authority binding (CAD-914)"),
    ),
    (
        "wiki_mkdir",
        Rule::Handler("wiki_caller: agent_caller + wiki_as (CAD-580)"),
    ),
    (
        "wiki_mv",
        Rule::Handler("wiki_caller: agent_caller + wiki_as (CAD-580)"),
    ),
    (
        "wiki_rm",
        Rule::Handler("wiki_caller: agent_caller + wiki_as (CAD-580)"),
    ),
    (
        "wiki_search",
        Rule::Handler("wiki_caller: agent_caller + wiki_as (CAD-580)"),
    ),
    (
        "wiki_history",
        Rule::Handler("wiki_caller: agent_caller + wiki_as (CAD-580)"),
    ),
    (
        "wiki_collection_get",
        Rule::Handler("wiki_caller: agent_caller + wiki_as (CAD-1470)"),
    ),
    (
        "wiki_collection_put",
        Rule::Handler(
            "wiki_caller: owner connection only; metadata labels are not authority (CAD-1470)",
        ),
    ),
    (
        "wiki_read_revision",
        Rule::Handler("wiki_caller: agent_caller + wiki_as; historical selector never falls back to live (CAD-1470)"),
    ),
    (
        "wiki_corrections_list",
        Rule::Handler("wiki_caller: agent_caller + wiki_as (CAD-1470)"),
    ),
    (
        "wiki_corrections_submit",
        Rule::Handler(
            "wiki_caller plus verified human subject; not issue_created and not an operator alias (CAD-1470)",
        ),
    ),
    (
        "wiki_corrections_review",
        Rule::Handler(
            "wiki_caller owner plus a different verified human subject; session id is not identity (CAD-1470)",
        ),
    ),
    // CAD-719: index health is operator-only — a read-only status and
    // an explicit rebuild. These do not bind `wiki_caller`: they gate
    // on `operator_connection` like the other operator actions, and an
    // agent or relayed caller can never read or kick the index.
    (
        "wiki_index_status",
        Rule::Handler("operator_connection (CAD-719)"),
    ),
    (
        "wiki_index_refresh",
        Rule::Handler("operator_connection (CAD-719)"),
    ),
    // CAD-2018: the native trash browser. Operator-only and
    // connection-bound like the index reads; no `wiki_as` and no
    // identity field is accepted, so a relayed claim cannot enter.
    (
        "wiki_trash_list",
        Rule::Handler("operator_connection; no wiki_as/identity field (CAD-2018)"),
    ),
    (
        "wiki_trash_items",
        Rule::Handler("operator_connection; no wiki_as/identity field (CAD-2018)"),
    ),
    // CAD-129: submitting a test run is a mutation attributed to the
    // caller. Reading a job, its log, or the queue is not.
    (
        "test_submit",
        Rule::Attributed {
            field: "by",
            default: Some("operator"),
        },
    ),
    ("test_status", Rule::Read),
    ("test_log", Rule::Read),
    ("test_queue", Rule::Read),
];

/// The rule for `method`; `None` for a method the daemon does not
/// serve (dispatch refuses it as unknown).
pub(crate) fn rule_of(method: &str) -> Option<Rule> {
    RULES.iter().find(|(m, _)| *m == method).map(|(_, r)| *r)
}

impl Rule {
    /// Does [`admit`] need the connection's caller for this rule.
    pub(crate) fn checks_connection(self) -> bool {
        matches!(
            self,
            Rule::OnAgent(..) | Rule::OnJob(..) | Rule::Attributed { .. } | Rule::Shutdown
        )
    }
}

/// What [`admit`] needs besides the caller — gathered by the daemon
/// only for the rule and caller that need it.
#[derive(Debug, Clone, Default)]
pub(crate) struct Facts {
    /// [`Rule::OnAgent`]: the target agent and its own PM.
    pub(crate) target: Option<(String, Option<String>)>,
    /// [`Rule::OnJob`]: `(job id, its stored pm_alias, the bound PM)` —
    /// the PM row predating the job, or `None` when none does.
    pub(crate) job: Option<(String, String, Option<String>)>,
    /// [`Rule::Shutdown`]: the live rollout lease holder, when it also
    /// holds a live operator grant (`rollout::granted_lease_holder`).
    pub(crate) lease_holder: Option<String>,
    /// [`Rule::Shutdown`], [`Rule::OnAgent`]: this daemon serves a
    /// sandbox (CAD-310) and the caller is tied to none of its agents
    /// (`Shared::sandbox_outsider`) — e.g. `sandbox down` run from a
    /// production agent's pane.
    pub(crate) sandbox_outsider: bool,
}

/// The verb as refusals name it: `agent_stop` → `agent stop`.
pub(crate) fn verb(method: &str) -> String {
    method.replace('_', " ")
}

/// Decide one request. `Ok(Some((field, value)))` admits it with
/// `field` stamped to the caller's attribution; `Ok(None)` admits it
/// unchanged; `Err` is the refusal text, naming the rule.
pub(crate) fn admit(
    method: &str,
    rule: Rule,
    who: &Who,
    params: &Value,
    facts: &Facts,
) -> Result<Option<(&'static str, Value)>, String> {
    if !rule.checks_connection() {
        return Ok(None);
    }
    let verb = verb(method);
    let alias = match who {
        Who::Unproven(why) => {
            // A sandbox's owner running `sandbox down` from a production
            // pane: tied to none of the sandbox's agents (CAD-310/384).
            if facts.sandbox_outsider {
                match rule {
                    Rule::Shutdown => return Ok(None),
                    Rule::OnAgent(..) | Rule::OnJob(..) => {
                        return Ok(Some(("by", json!("operator (sandbox)"))));
                    }
                    _ => {}
                }
            }
            return Err(format!(
                "{verb} refused: this connection derives no agent identity and is \
                 not provably the operator: {why}. Run it from the calling agent's \
                 own pane, or from an attached operator shell outside every pane \
                 and managed endpoint (caller rule, CAD-384)"
            ));
        }
        Who::Operator => {
            return Ok(match rule {
                Rule::OnAgent(..) | Rule::OnJob(..) => {
                    Some(("by", keep_or(params, "by", Some("operator"))))
                }
                Rule::Attributed { field, default } => {
                    Some((field, keep_or(params, field, default)))
                }
                _ => None,
            });
        }
        Who::Agent(alias) => alias.as_str(),
    };
    // The daemon's identity-shaped fields (CAD-149): an agent may carry
    // one only when it names the agent itself.
    for field in IDENTITY_FIELDS {
        match params.get(*field) {
            None | Some(Value::Null) => {}
            Some(v) if v.as_str() == Some(alias) => {}
            Some(v) => {
                // The CLI of an agent whose env lost `CADENCE_ALIAS`
                // defaults `--by`/`--owner` to the operator.
                let hint = if v.as_str() == Some("operator") {
                    format!(
                        "; drop `--{field} operator` (and set CADENCE_ALIAS={alias}) — the \
                         daemon records the caller itself"
                    )
                } else {
                    String::new()
                };
                return Err(format!(
                    "{verb} refused: agent '{alias}' is attributed to itself — request \
                     field '{field}' names {v}, and an agent never acts as another \
                     agent or as the operator{hint} (caller rule, CAD-384)"
                ));
            }
        }
    }
    match rule {
        Rule::Shutdown => match facts.lease_holder.as_deref() {
            Some(holder) if holder == alias => Ok(None),
            holder => Err(format!(
                "{verb} refused: agent '{alias}' does not hold the rollout lease under \
                 a live operator grant (granted holder: {}) — the daemon is stopped by \
                 the operator, or by the rollout owner the operator granted \
                 (`cadence rollout grant {alias}`, then `cadence rollout claim`) \
                 (caller rule, CAD-384)",
                holder.unwrap_or("none")
            )),
        },
        Rule::OnAgent(_, mutation) => {
            let (target, pm) = facts
                .target
                .as_ref()
                .ok_or_else(|| format!("{verb} refused: its target agent is unknown"))?;
            may_mutate_agent(
                &AgentCaller::Agent(alias.to_string()),
                target,
                pm.as_deref(),
                mutation,
                &verb,
            )?;
            Ok(Some(("by", json!(alias))))
        }
        Rule::OnJob(_) => match &facts.job {
            Some((_, _, Some(pm))) if pm == alias => Ok(Some(("by", json!(alias)))),
            Some((job_id, stored, bound)) => {
                let bound_note = match bound {
                    Some(b) => format!("bound to '{b}'"),
                    None => format!("'{stored}' names no registration predating the job"),
                };
                Err(format!(
                    "{verb} refused: agent '{alias}' is not job '{job_id}'s PM \
                     ({bound_note}) — the operator or that PM runs it (caller \
                     rule, CAD-422)"
                ))
            }
            None => Err(format!(
                "{verb} refused: agent '{alias}' — the job or task is unknown"
            )),
        },
        Rule::Attributed { field, .. } => Ok(Some((field, json!(alias)))),
        _ => Ok(None),
    }
}

/// The operator's own value for `field` when it carries one, else
/// `default` (JSON null when there is none).
fn keep_or(params: &Value, field: &str, default: Option<&str>) -> Value {
    match params.get(field) {
        Some(v) if !v.is_null() => v.clone(),
        _ => default.map_or(Value::Null, |d| json!(d)),
    }
}

/// Every method name in `Shared::dispatch_method`'s match — parsed from
/// the source so a test sees methods added later (the CAD-339 table
/// parse). One parser for the whole daemon: the caller-rule table, the
/// master allowlist and the app-conversation allowlist all read the same
/// list, so a method missing from one is missing from all.
#[cfg(test)]
pub(crate) fn dispatch_methods() -> Vec<String> {
    let src = include_str!("dispatch.rs");
    let (_, method) = src
        .split_once("fn dispatch_method(")
        .expect("dispatch method");
    let (_, arms) = method
        .split_once("\n        match method {\n")
        .expect("dispatch match");
    let (body, _) = arms
        .split_once("\n        }\n")
        .expect("dispatch match end");
    // rustfmt splits a long `"a" | "b" | "c" =>` arm across lines,
    // so join each arm's continuation lines (they start with `|`)
    // before reading its names — a wrapped arm still counts once.
    let mut out = Vec::new();
    let mut arm_text = String::new();
    let mut in_arm = false;
    for line in body.lines() {
        let t = line.trim_start();
        let indent = line.len() - t.len();
        if in_arm && t.starts_with('|') {
            // A wrapped `| "next"` continuation — same 12-space
            // indent as the arm's first line.
            arm_text.push_str(t);
        } else {
            in_arm = false;
        }
        if indent == 12 && t.starts_with('"') {
            arm_text.clear();
            arm_text.push_str(t);
            in_arm = true;
        }
        if in_arm && arm_text.contains("=>") {
            let (arms, _) = arm_text.split_once("=>").unwrap();
            for arm in arms.split('|') {
                let name = arm.trim().trim_matches('"');
                if !name.is_empty() && name.chars().all(|c| c.is_ascii_lowercase() || c == '_') {
                    out.push(name.to_string());
                }
            }
            in_arm = false;
        }
    }
    out
}

#[cfg(test)]
mod tests {
    /// CAD-149: the policy per caller kind and mutation class.
    #[test]
    fn may_mutate_agent_per_caller_kind() {
        use AgentMutation::{Controlled, SelfService};
        let op = AgentCaller::Operator;
        let pm = AgentCaller::Agent("pm".into());
        let pm2 = AgentCaller::Agent("pm2".into());
        let w1 = AgentCaller::Agent("w1".into());
        let w2 = AgentCaller::Agent("w2".into());
        let may = |c: &AgentCaller, target: &str, target_pm: Option<&str>, m| {
            may_mutate_agent(c, target, target_pm, m, "agent set")
        };
        for m in [SelfService, Controlled] {
            // Operator: everything, PM or not.
            assert!(may(&op, "w2", Some("pm"), m).is_ok());
            assert!(may(&op, "root", None, m).is_ok());
            // The target's own PM: everything.
            assert!(may(&pm, "w2", Some("pm"), m).is_ok());
            // A peer worker and another group's PM: nothing.
            let e = may(&w1, "w2", Some("pm"), m).unwrap_err();
            assert!(e.contains("cannot change another agent"), "{e}");
            assert!(e.contains("its PM 'pm'"), "{e}");
            assert!(may(&pm2, "w2", Some("pm"), m).is_err());
            // A worker that happens to be named as nothing: refused.
            assert!(may(&w2, "w1", None, m).is_err());
        }
        // Self: self-service only — trust/posture/removal refused, and
        // the refusal names the rule.
        assert!(may(&w1, "w1", Some("pm"), SelfService).is_ok());
        let e = may(&w1, "w1", Some("pm"), Controlled).unwrap_err();
        assert!(e.contains("cannot make this change to itself"), "{e}");
        assert!(e.contains("caller rule"), "{e}");
        // A PM on itself is not its own PM.
        assert!(may(&pm, "pm", None, Controlled).is_err());
        assert!(may(&pm, "pm", None, SelfService).is_ok());
        // An upstream naming the target itself grants it nothing.
        assert!(may(&w1, "w1", Some("w1"), Controlled).is_err());
    }

    /// CAD-158: urgent/supersede sends — the operator or the recipient's
    /// own PM only; the refusal names the steering rule on every route.
    #[test]
    fn steer_is_operator_or_recipients_pm_only() {
        let steer = |c: &AgentCaller, target: &str, target_pm: Option<&str>| {
            may_mutate_agent(
                c,
                target,
                target_pm,
                AgentMutation::Steer,
                "send --priority",
            )
        };
        let agent = |a: &str| AgentCaller::Agent(a.into());
        assert!(steer(&AgentCaller::Operator, "w1", Some("pm")).is_ok());
        assert!(steer(&AgentCaller::Operator, "pm", None).is_ok());
        assert!(steer(&agent("pm"), "w1", Some("pm")).is_ok());
        for (caller, target, target_pm) in [
            // A worker to its own PM: never urgent.
            ("w1", "pm", None),
            // A worker on itself.
            ("w1", "w1", Some("pm")),
            // A peer worker in the same group.
            ("w2", "w1", Some("pm")),
            // Another group's PM.
            ("pm2", "w1", Some("pm")),
            // A PM on itself, and an upstream naming the target itself.
            ("pm", "pm", None),
            ("w1", "w1", Some("w1")),
        ] {
            let e = steer(&agent(caller), target, target_pm).unwrap_err();
            assert!(e.contains("steering rule"), "{caller}->{target}: {e}");
            assert!(e.contains(&format!("agent '{caller}'")), "{e}");
        }
    }
    use super::*;

    fn agent(a: &str) -> Who {
        Who::Agent(a.to_string())
    }

    fn detached() -> Who {
        Who::Unproven("pid 7 on its ancestry carries CADENCE_ALIAS".into())
    }

    fn p_facts() -> Facts {
        Facts::default()
    }

    /// Facts for a request on `tgt`, a worker in pm's group.
    fn on_tgt() -> Facts {
        Facts {
            target: Some(("tgt".into(), Some("pm".into()))),
            ..Facts::default()
        }
    }

    /// CAD-384 acceptance 4: the table covers the whole method table, so
    /// a method added without a rule fails here; and every mutating
    /// method's rule is asserted for an agent (a stranger, the target
    /// itself, the target's PM), a detached child and the operator.
    #[test]
    fn every_dispatch_method_has_a_caller_rule() {
        let table = dispatch_methods();
        // The weak (pre-consolidation) parser saw 417 of 450 methods
        // because it skipped rustfmt-wrapped arms. Keep the floor above
        // that result and below the real count, so the regression fails
        // here instead of silently shrinking the table.
        assert!(table.len() > 440, "method table parse: {}", table.len());
        for m in &table {
            assert!(
                rule_of(m).is_some(),
                "method {m} has no caller rule (CAD-384)"
            );
        }
        for (m, _) in RULES {
            assert!(table.iter().any(|t| t == m), "rule for unknown method {m}");
        }
        assert!(rule_of("a_method_added_tomorrow").is_none());

        let p = json!({});
        for (m, rule) in RULES {
            let facts = on_tgt();
            let stranger = admit(m, *rule, &agent("pm2"), &p, &facts);
            let own = admit(m, *rule, &agent("tgt"), &p, &facts);
            let pm = admit(m, *rule, &agent("pm"), &p, &facts);
            let det = admit(m, *rule, &detached(), &p, &facts);
            let op = admit(m, *rule, &Who::Operator, &p, &facts);
            match rule {
                Rule::Read | Rule::Bearer | Rule::Handler(_) => {
                    for r in [&stranger, &own, &pm, &det, &op] {
                        assert_eq!(r, &Ok(None), "{m}: the gate never checks a {rule:?}");
                    }
                }
                Rule::OnAgent(_, mutation) => {
                    assert!(
                        stranger
                            .unwrap_err()
                            .contains("cannot change another agent"),
                        "{m}"
                    );
                    assert!(
                        det.unwrap_err().contains("not provably the operator"),
                        "{m}"
                    );
                    assert_eq!(pm, Ok(Some(("by", json!("pm")))), "{m}");
                    assert_eq!(op, Ok(Some(("by", json!("operator")))), "{m}");
                    match mutation {
                        SelfService => assert_eq!(own, Ok(Some(("by", json!("tgt")))), "{m}"),
                        Controlled | AgentMutation::Steer => {
                            assert!(own.is_err(), "{m}: an agent on itself")
                        }
                    }
                }
                Rule::Attributed { field, default } => {
                    assert_eq!(stranger, Ok(Some((*field, json!("pm2")))), "{m}");
                    assert!(
                        det.unwrap_err().contains("not provably the operator"),
                        "{m}"
                    );
                    let want = default.map_or(Value::Null, |d| json!(d));
                    assert_eq!(op, Ok(Some((*field, want))), "{m}");
                    // An agent naming the operator, or another agent, is refused.
                    for forged in [json!({*field: "operator"}), json!({*field: "pm"})] {
                        let r = admit(m, *rule, &agent("pm2"), &forged, &facts);
                        assert!(r.unwrap_err().contains("attributed to itself"), "{m}");
                    }
                    // Naming itself is fine; the operator's own value is kept.
                    let own_name = json!({*field: "pm2"});
                    assert!(admit(m, *rule, &agent("pm2"), &own_name, &facts).is_ok());
                    let named = json!({*field: "pm"});
                    assert_eq!(
                        admit(m, *rule, &Who::Operator, &named, &facts),
                        Ok(Some((*field, json!("pm")))),
                        "{m}"
                    );
                }
                Rule::OnJob(_) => {
                    // `on_tgt` binds no job, so every agent is refused
                    // with the unknown-job refusal; only the operator
                    // passes, stamped `by`.
                    for r in [&stranger, &own, &pm] {
                        assert!(
                            r.as_ref()
                                .unwrap_err()
                                .contains("the job or task is unknown"),
                            "{m}: {r:?}"
                        );
                    }
                    assert!(
                        det.unwrap_err().contains("not provably the operator"),
                        "{m}"
                    );
                    assert_eq!(op, Ok(Some(("by", json!("operator")))), "{m}");
                }
                Rule::Shutdown => {
                    for r in [&stranger, &own, &pm, &det] {
                        assert!(
                            r.as_ref().unwrap_err().contains("caller rule"),
                            "{m}: {r:?}"
                        );
                    }
                    assert_eq!(op, Ok(None), "{m}");
                }
            }
        }
    }

    /// The methods named in CAD-384's acceptance, and the operator-only
    /// and operator-attributed verbs, carry the rule the issue asks for —
    /// never a pass-through one.
    #[test]
    fn cad384_methods_carry_their_rule() {
        for m in ["agent_stop", "agent_resume", "message_cancel"] {
            assert!(matches!(rule_of(m), Some(Rule::OnAgent(..))), "{m}");
        }
        // Gated in their handlers by #221 (CAD-370/372/373/374), on the
        // same derivation (`agent_caller`) and operator proof.
        for m in [
            "agent_unfence",
            "message_reconcile",
            "agent_respond",
            "task_verdict",
            "monitor_stop",
            "monitor_dispatch",
            "job_new",
            "monitor_heartbeat",
            "request_open",
        ] {
            assert!(matches!(rule_of(m), Some(Rule::Handler(_))), "{m}");
        }
        // CAD-422: a job's PM alone runs its job and task verbs; a
        // stranger agent is refused at the rule layer.
        for m in ["job_cancel", "job_close", "task_new"] {
            assert_eq!(rule_of(m), Some(Rule::OnJob(Target::Job)), "{m}");
        }
        for m in [
            "task_dispatch",
            "task_accept",
            "task_sha",
            "task_fail",
            "task_reopen",
            "task_cancel",
        ] {
            assert_eq!(rule_of(m), Some(Rule::OnJob(Target::Task)), "{m}");
        }
        for m in ["monitor_alert_ack", "monitor_register", "agent_ready"] {
            assert!(matches!(rule_of(m), Some(Rule::Attributed { .. })), "{m}");
        }
        assert_eq!(rule_of("shutdown"), Some(Rule::Shutdown));
        // CAD-422 closed the last `Unguarded` entries: the variant is
        // gone, so a new method that needs no connection check can only
        // be a `Read` or a `Handler` that names its own proof — both a
        // deliberate edit here, never a silent default.
    }

    /// Shutdown: the rollout lease holder's pane may stop the daemon; a
    /// sandbox also admits a caller tied to none of its agents (an agent
    /// of production running `cadence sandbox down`); nothing else.
    #[test]
    fn shutdown_admits_the_operator_and_the_lease_holder() {
        let holder = Facts {
            lease_holder: Some("pm".into()),
            ..Facts::default()
        };
        let p = json!({});
        assert_eq!(
            admit("shutdown", Rule::Shutdown, &agent("pm"), &p, &holder),
            Ok(None)
        );
        let e = admit("shutdown", Rule::Shutdown, &agent("w1"), &p, &holder).unwrap_err();
        assert!(e.contains("holder: pm"), "{e}");
        assert!(admit("shutdown", Rule::Shutdown, &detached(), &p, &holder).is_err());
        let sandbox = Facts {
            sandbox_outsider: true,
            ..Facts::default()
        };
        assert_eq!(
            admit("shutdown", Rule::Shutdown, &detached(), &p, &sandbox),
            Ok(None)
        );
        assert!(admit("shutdown", Rule::Shutdown, &agent("w1"), &p, &sandbox).is_err());
        // The sandbox outsider may also stop and resume the sandbox's
        // agents (`sandbox down`), recorded as the sandbox's operator;
        // an unproven caller outside a sandbox still may not.
        let stop = Rule::OnAgent(Target::Alias, SelfService);
        assert_eq!(
            admit("agent_stop", stop, &detached(), &p, &sandbox),
            Ok(Some(("by", json!("operator (sandbox)"))))
        );
        assert!(admit("agent_stop", stop, &detached(), &p, &Facts::default()).is_err());
        // Attributed and handler rules get no sandbox exemption.
        assert!(admit("task_fail", BY_OPERATOR, &detached(), &p, &sandbox).is_err());
        // An agent naming the operator is told to drop the flag.
        let e = admit(
            "task_fail",
            BY_OPERATOR,
            &agent("w1"),
            &json!({"by": "operator"}),
            &p_facts(),
        )
        .unwrap_err();
        assert!(e.contains("drop `--by operator`"), "{e}");
        assert_eq!(
            admit(
                "shutdown",
                Rule::Shutdown,
                &Who::Operator,
                &p,
                &Facts::default()
            ),
            Ok(None)
        );
    }

    /// CAD-561: `update_drain` is the update's fleet gate — an agent can
    /// never stop the fleet's work to push a build, and a detached
    /// (unproven) caller cannot either; only the operator passes. The
    /// read side, `update_status`, is open like every other read.
    #[test]
    fn update_drain_is_operator_only_and_never_an_agent() {
        assert_eq!(
            rule_of("update_drain"),
            Some(Rule::Handler("operator_connection (CAD-561)"))
        );
        assert_eq!(rule_of("update_status"), Some(Rule::Read));
        assert!(!rule_of("update_status").unwrap().checks_connection());
        // `Handler` leaves the operator proof to the handler. The
        // lifecycle acceptance test drives that dispatch as a pane
        // caller and checks the refusal and unchanged drain state.
        assert!(!rule_of("update_drain").unwrap().checks_connection());
        assert!(!rule_of("update_status").unwrap().checks_connection());
    }

    #[test]
    fn lane_snapshot_undo_is_operator_only_and_reads_are_project_scoped() {
        assert_eq!(
            rule_of("lane_snapshot_undo"),
            Some(Rule::Handler("operator_connection (CAD-3086)"))
        );
        assert_eq!(
            rule_of("lane_snapshots"),
            Some(Rule::Handler("agent_caller + issue project"))
        );
        assert_eq!(
            rule_of("lane_snapshot_diff"),
            Some(Rule::Handler("agent_caller + issue project"))
        );
    }
}
