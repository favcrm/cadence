//! The master agent's daemon side (CAD-339): starting it from its agent
//! files, the operator-only agent-file writer, the master policy every
//! RPC passes through, the master's own dispatch and escalation verbs,
//! the report router that brings workers' reports and unanswered
//! questions into the master's thread, and the "since you left" summary.
//!
//! The master is the agent whose alias is [`crate::master::ALIAS`]; the
//! daemon recognises it on a connection only through the one identity
//! verifier ([`Shared::caller_identity`], CAD-381) — never from request
//! fields or `CADENCE_ALIAS`. The policy is an **allowlist**: a master
//! connection reaches only [`MASTER_ALLOWED`]; every other method,
//! including any added later, is refused. Every check here is a process
//! guard, not a security boundary: a same-uid process that escapes the
//! master's process tree (setsid + double fork) is not recognised as the
//! master — CAD-276's residual, tracked for all agents in CAD-384.

#[cfg(test)]
use std::sync::atomic::Ordering;

use serde_json::{json, Value};

use super::unattended::DispatchAuthority;
use super::{optional_str, required_str, Caller, Shared, DAEMON_ALIAS};

use super::caller_rule::AgentCaller;
use crate::client;
use crate::error::{Error, Result};
use crate::issue::{self, task_report};
use crate::master::{self, ALIAS};
#[path = "master_rpc/lifecycle.rs"]
mod lifecycle;
#[path = "master_rpc/permissions.rs"]
mod permissions;

use self::lifecycle::compose_master_briefing;
pub(super) use self::lifecycle::route_id;

// Readers and protected writers share the file/digest/params publication boundary.
pub(super) static MASTER_IDENTITY_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

/// The daemon methods a master connection may call — everything else is
/// refused (review round 1, C2). Reads, proposing a plan, registering a
/// project (`project_new`, CAD-358), its own
/// dispatch/escalate/summary verbs, a report on its own message,
/// `interrupt` — only of a turn it dispatched (CAD-323, checked in
/// `rpc_interrupt`) — and `answer_route` (CAD-447) — only of an answer
/// it filed itself, and only to that question's author.
pub const MASTER_ALLOWED: &[&str] = &[
    "health",
    "daemon_info",
    "agent_list",
    "agent_show",
    "agent_events",
    "thread_read",
    "job_list",
    "job_show",
    "job_events",
    "task_show",
    "model_defaults_get",
    // CAD-552: the reads behind the completed verb allowlist — `issue
    // ls --json`'s work block and the `overview`/`status` sections.
    // Project-scoped handlers apply their own caller and policy checks.
    // Self-scoped reads like `agent_requests` stay refused: empty would
    // pass for "nothing pending".
    "project_work_approvals",
    "monitor_list",
    "monitor_alerts",
    "agent_probe",
    "plan_propose",
    // CAD-358: register a repo and seed PROJECT.md (tracker and state
    // dir refused; identity fields refused).
    "project_new",
    "master_dispatch",
    "question_escalate",
    "master_summary",
    "message_report",
    "interrupt",
    // CAD-447: route the master's own answer to the question's author
    // (only an answer it filed, only to that question's author).
    "answer_route",
    // CAD-431: read the review loop (never file a verdict or decide).
    "delivery_list",
    // CAD-614: wiki reads, plus a text write. The CAD-580 ACL still
    // decides the path — the master writes only
    // `agents/master/knowledge/`. mkdir/mv/rm/blobs stay closed.
    "wiki_ls",
    "wiki_read",
    "wiki_search",
    "wiki_history",
    "wiki_write",
    "routine_list",
    "routine_show",
    "wiki_propose",
    "routine_propose",
    // CAD-615: file a permission request, peek a grant, and retry an
    // approved command. Deciding a request is not on this list.
    "master_ask_permission",
    "master_peek_grant",
    "master_permission_use",
    // CAD-1586: petitions and exact operator-approved settings operations.
    // The handler owns grants; app turns keep their separate allowlist.
    "agent_settings_command",
    // CAD-1014(b): the master's scoped-chat redeem verbs — a bounded CSV
    // import and a segment save, each redeeming the operator's own
    // stamped scoped chat message on the live assigned turn. Narrow
    // delegated writes, never the operator verbs or a generic app write.
    "app_record_csv_assistant_import",
    "app_segment_assistant_save",
    // CAD-1014(b): the composer-free scoped-chat email draft — the turn
    // IS the request (no manual mint); one turn one inert proposal.
    "app_content_assistant_draft",
    // CAD-1014(b): the scoped-chat reads behind the commits — segment
    // revision/membership and the CSV preview. Read-only, no claim.
    "app_segment_assistant_list",
    "app_segment_assistant_show",
    "app_record_csv_assistant_preview",
    // Bounded membership preview over a saved segment — counts + a
    // bounded sample, never the full list, never a freeze or send.
    "app_segment_assistant_preview",
    // The agent's inert pending draft must be discoverable in the
    // campaign's proposal list before the operator applies it.
    "app_content_assistant_proposals",
    "app_content_assistant_proposal_show",
    // CAD-1184: generic host-registry actions, scoped by the same live turn.
    "app_assistant_actions",
    "app_assistant_invoke",
    "app_assistant_operation_show",
    // CAD-1168: read a retained chat attachment — the daemon still
    // checks the turn is the master's live one inside the handler.
    "chat_file_read",
    // CAD-1726: put a canvas artifact on the master's own live turn; the
    // handler binds scope to that turn and refuses every other caller.
    "artifact_put",
    // CAD-1752: propose hiring a catalogue role on the master's own live
    // turn; the handler binds to that turn and writes one inert entry.
    "hire_propose",
    // CAD-2285: ask the operator with a form on the master's own live
    // turn; the handler binds to that turn and writes one inert entry.
    "master_ask_form",
    // Retained Library image bytes, still exact-turn and source/receiver scoped.
    "app_media_inspect",
];

/// Default wait before an unanswered question reaches the master.
/// The checkup (CAD-477) gives a report the same grace before it
/// backstops an absent PM with an operator escalation.
pub(super) const QUESTION_GRACE_SECS: u64 = 900;

pub(super) fn now_epoch() -> i64 {
    crate::issue::time::now_epoch()
}

/// `preferred` / `fallbacks` of AGENT.md's frontmatter: the provider,
/// model and effort the master launches with unless the operator names
/// them. Unreadable frontmatter just yields nothing.
pub(super) fn preferred(agent_md: &str) -> Vec<(String, Option<String>, Option<String>)> {
    let Ok((yaml, _)) = crate::issue::parse::split_front(agent_md) else {
        return vec![];
    };
    let Ok(front) = serde_yaml::from_str::<Value>(yaml) else {
        return vec![];
    };
    let one = |v: &Value| {
        Some((
            v["provider"].as_str()?.to_string(),
            v["model"].as_str().map(str::to_string),
            v["effort"].as_str().map(str::to_string),
        ))
    };
    let mut out: Vec<_> = one(&front["preferred"]).into_iter().collect();
    if let Some(list) = front["fallbacks"].as_array() {
        out.extend(list.iter().filter_map(one));
    }
    out
}

/// Which provider a `master_start` launches: the explicit request wins;
/// a bare start resolves AGENT.md's `preferred.provider`, then each
/// `fallbacks` entry, taking the first the daemon accepts
/// ([`master::PROVIDERS`]); none usable → the first accepted provider
/// (CAD-322 round 2, I2).
pub(super) fn resolve_provider(
    requested: Option<&str>,
    prefs: &[(String, Option<String>, Option<String>)],
) -> String {
    if let Some(p) = requested {
        return p.to_string();
    }
    prefs
        .iter()
        .map(|c| c.0.as_str())
        .find(|p| master::PROVIDERS.contains(p))
        .unwrap_or(master::PROVIDERS[0])
        .to_string()
}

pub(super) fn clip(text: &str, max: usize) -> String {
    if text.len() <= max {
        return text.to_string();
    }
    let mut end = max;
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    format!(
        "{} …[truncated — the report file has the rest]",
        &text[..end]
    )
}

/// Which gate a master connection's running turn falls under.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum MasterScope {
    Home,
    /// An app conversation, by thread id.
    App(String),
    /// No resolvable running message: treated as App (fail closed).
    Unresolved,
}

/// Is `method` open to a master connection.
pub(crate) fn master_may_call(method: &str) -> bool {
    MASTER_ALLOWED.contains(&method)
}

/// CAD-1098 Gate 2: the daemon methods a master turn whose running
/// message is in an APP conversation (or whose running message cannot be
/// resolved — fail closed) may call: the twelve scoped assistant verbs,
/// `chat_file_read` for the retained file the turn was sent (CAD-1168 —
/// the handler binds the call to the live assigned turn),
/// `message_report` (own running message only — it finishes the turn) and
/// `thread_read` (only the running message's own conversation). Nothing
/// else: no `health` (fleet metadata), no permission verbs (so
/// `run_approved` never starts from an app turn, standing rules
/// included), no `agent_*`, `job_*`, `wiki_*`, plan, project, dispatch,
/// escalate, interrupt or answer verbs. An allowlist, so a method added
/// later is closed to app turns until it is listed here.
pub const MASTER_APP_ALLOWED: &[&str] = &[
    "app_assistant_actions",
    "app_assistant_invoke",
    "app_assistant_operation_show",
    "app_record_csv_assistant_import",
    "app_record_csv_assistant_preview",
    "app_segment_assistant_save",
    "app_segment_assistant_list",
    "app_segment_assistant_show",
    "app_segment_assistant_preview",
    "app_content_assistant_draft",
    "app_content_assistant_proposals",
    "app_content_assistant_proposal_show",
    // CAD-1168: the attachment an app conversation's turn was sent is
    // readable by it — the handler still binds the call to the live
    // assigned turn (message + current token), and an id is only ever
    // learned from that turn's own envelope.
    "chat_file_read",
    "artifact_put",
    "app_media_inspect",
    "message_report",
    "thread_read",
];

pub(crate) fn master_app_may_call(method: &str) -> bool {
    MASTER_APP_ALLOWED.contains(&method)
}

// In-process test daemons may have no tracing subscriber. Preserve the reason
// for an unavailable identity in captured stderr without changing the refusal.
fn record_master_identity_error(
    output: &mut impl std::io::Write,
    peer_pid: u32,
    stage: &str,
    error: &Error,
) {
    let reason: String = error
        .to_string()
        .chars()
        .take(256)
        .map(|c| if c.is_control() { ' ' } else { c })
        .collect();
    // Diagnostics must not turn an unavailable identity into an I/O panic.
    let _ = writeln!(
        output,
        "master identity unavailable: peer_pid={peer_pid} stage={stage} reason={reason}"
    );
}

impl Shared {
    /// Is a master registered at all — every master check is skipped,
    /// at no cost, on an install without one.
    pub(super) fn master_exists(&self) -> bool {
        self.store.agent_opt(ALIAS).ok().flatten().is_some()
    }

    /// Is this connection the master's (its process tree, per the one
    /// identity verifier). An underivable identity is not the master.
    pub(super) fn caller_is_master(&self, peer_pid: u32) -> bool {
        // The same registration read and short circuit as master_exists, with
        // diagnostics for errors that would otherwise be collapsed to false.
        self.store
            .agent_opt(ALIAS)
            .inspect_err(|error| {
                record_master_identity_error(
                    &mut std::io::stderr().lock(),
                    peer_pid,
                    "registration",
                    error,
                );
            })
            .ok()
            .flatten()
            .is_some()
            && matches!(
                self.caller_identity(peer_pid).inspect_err(|error| {
                    record_master_identity_error(
                        &mut std::io::stderr().lock(),
                        peer_pid,
                        "identity",
                        error,
                    );
                }),
                Ok(Caller::Agent(v)) if master::is_master(&v.agent.alias)
            )
    }

    /// The master's and the operator's verbs (escalate, posting the
    /// summary): the caller as #221's shared derivation
    /// ([`Shared::agent_caller`]) names it — the master's connection, or
    /// the proven operator; any other agent is refused. Identity-shaped
    /// request fields are refused, never read. Returns who acted.
    fn master_or_operator(
        &self,
        params: &Value,
        peer_pid: u32,
        verb: &str,
    ) -> Result<&'static str> {
        super::reject_identity_fields(params, verb)?;
        match self.agent_caller(peer_pid, verb)? {
            AgentCaller::Operator => Ok("operator"),
            AgentCaller::Agent(alias) if master::is_master(&alias) => Ok(ALIAS),
            AgentCaller::Agent(alias) => Err(Error::rejected(format!(
                "{verb} is an operator action (or the master's) — this connection is \
                 agent '{alias}'"
            ))),
        }
    }

    /// CAD-339: run before every RPC. Nobody but `master_start` registers
    /// the alias `master`; a master connection reaches only
    /// [`MASTER_ALLOWED`], and its `message_report` only for its own
    /// messages. A refusal happens before the method runs, so it leaves
    /// no write.
    pub(super) fn master_policy(&self, method: &str, params: &Value, peer_pid: u32) -> Result<()> {
        if method == "agent_register" {
            if let Some(alias) = optional_str(params, "alias") {
                master::refuse_reserved_alias(alias)?;
            }
        }
        if !self.caller_is_master(peer_pid) {
            return Ok(());
        }
        // CAD-1098 Gate 2: the scope comes from the running message's
        // stored conversation, never a param. Home keeps `MASTER_ALLOWED`;
        // an app conversation — or no resolvable running message — is
        // narrowed to `MASTER_APP_ALLOWED`.
        let scope = self.master_turn_scope();
        if scope != MasterScope::Home {
            // CAD-1767 / CAD-2285: say what is actually missing for a verb
            // bound to a live Home turn instead of the app-conversation rule.
            let home_verb = match method {
                "hire_propose" => Some("hire propose"),
                "master_ask_form" => Some("master ask-form"),
                _ => None,
            };
            if let Some(verb) = home_verb {
                return Err(Error::invalid(
                    "master_refused",
                    match scope {
                        MasterScope::App(_) => format!(
                            "{verb} is made in the master's Home conversation, \
                             not in an app conversation"
                        ),
                        _ => format!(
                            "{verb} needs the master's live assigned turn in its \
                             Home conversation - none is running"
                        ),
                    },
                ));
            }
            if !master_app_may_call(method) {
                return Err(Error::invalid(
                    "master_refused",
                    format!(
                        "an app conversation's turn may call only the scoped app verbs, \
                         `message report` and `thread read` of its own conversation — not \
                         {method}; setup and admin work is the home thread's"
                    ),
                ));
            }
            if method == "thread_read" {
                let own = match &scope {
                    MasterScope::App(conversation) => conversation,
                    _ => "",
                };
                if optional_str(params, "conversation") != Some(own) || own.is_empty() {
                    return Err(Error::invalid(
                        "master_refused",
                        "an app turn reads only its own conversation (name it with \
                         `conversation`)",
                    ));
                }
            }
        }
        if !master_may_call(method) {
            return Err(Error::invalid(
                "master_refused",
                format!(
                    "the master may not call {method} — it reads, proposes plans, dispatches \
                     approved tickets (`cadence master dispatch`), answers and escalates \
                     questions, reads the wiki and writes only its own knowledge pages \
                     (`wiki put agents/master/knowledge/…`); everything else is the operator's"
                ),
            ));
        }
        if method == "message_report" {
            let id = required_str(params, "message")?;
            let own = self.store.message(id)?.is_some_and(|m| m.alias == ALIAS);
            if !own {
                return Err(Error::invalid(
                    "master_refused",
                    format!("the master reports only on its own messages, not {id}"),
                ));
            }
        }
        Ok(())
    }

    /// The conversation the master's running turn belongs to, from the
    /// store. A running (or submitting) message in an app conversation is
    /// `App(<thread id>)`; one in home is `Home`; none, or one whose
    /// conversation cannot be read, is `Unresolved` (fail closed).
    pub(super) fn master_turn_scope(&self) -> MasterScope {
        let running = match self.store.active_message_id(ALIAS) {
            Ok(Some(id)) => id,
            _ => return MasterScope::Unresolved,
        };
        match self.store.message_conversation(ALIAS, &running) {
            Ok(Some(t)) if !t.runs_as_home() => MasterScope::App(t.id),
            Ok(_) => MasterScope::Home,
            Err(_) => MasterScope::Unresolved,
        }
    }

    /// `master_dispatch` — the master's only way to hand work to an
    /// agent (review round 1, I1). The daemon, not the master, decides
    /// what is sent: the issue must be a ticket of an approved plan
    /// ([`crate::issue::plan::gate_master`]), `ready`, with every
    /// `blocked_by` done or dropped; it goes to the ticket's own agent
    /// (`owner`, set from the plan's `agent:`), or to `to` only when the
    /// ticket names none; and the kickoff is the standard one composed
    /// from the ticket (its `issue.md` is the note). A ticket dispatches
    /// once: dispatch moves it to `doing`, and every master dispatch runs
    /// under `dispatch_lock`, check included.
    pub(super) fn rpc_master_dispatch(&self, params: &Value, peer_pid: u32) -> Result<Value> {
        super::reject_identity_fields(params, "master dispatch")?;
        if !self.caller_is_master(peer_pid) {
            return Err(Error::invalid(
                "master_only",
                "master_dispatch is the master's verb — others use `cadence dispatch`",
            ));
        }
        let id = required_str(params, "issue")?;
        // One master dispatch at a time (review round 2): the ticket is
        // read — `ready`, blockers done — under the same lock the
        // dispatch runs under, so a concurrent second call sees `doing`
        // and is refused having written nothing. The dispatch's own
        // daemon calls (agent_show, dispatch_send) never take this lock.
        let _grant = self
            .unattended_lock
            .read()
            .unwrap_or_else(|e| e.into_inner());
        let _serial = self.dispatch_lock.lock().unwrap_or_else(|e| e.into_inner());
        // CAD-431: a dispatch the review loop cannot record does not
        // happen — an unreadable delivery.json refuses before anything.
        crate::delivery::load(&self.state_dir).map_err(|e| {
            Error::invalid(
                "delivery_unreadable",
                format!("{e} — the operator repairs it before the master dispatches"),
            )
        })?;
        let pm = self.pm()?;
        let ticket = issue::board::find_issue(&pm.dir, id)?;
        let front = &ticket.front;
        crate::issue::plan::gate_master(&pm.dir, front, &ticket.body)?;
        let repo = self
            .unattended_dispatch_authority(id)?
            .map(|authority| authority.checkout);
        if front.status != "ready" {
            return Err(Error::invalid(
                "master_dispatch_state",
                format!(
                    "{id} is {} — the master dispatches a ticket once, from ready",
                    front.status
                ),
            ));
        }
        for blocker in &front.blocked_by {
            let b = issue::board::find_issue(&pm.dir, blocker)?;
            if !matches!(b.front.status.as_str(), "done" | "dropped") {
                return Err(Error::invalid(
                    "master_dispatch_blocked",
                    format!(
                        "{id} depends on {blocker}, which is {} — dispatch it once that is done",
                        b.front.status
                    ),
                ));
            }
        }
        let to = match (front.owner.as_deref(), optional_str(params, "to")) {
            (Some(owner), None) => owner.to_string(),
            (Some(owner), Some(to)) if owner == to => owner.to_string(),
            (Some(owner), Some(to)) => {
                return Err(Error::invalid(
                    "master_dispatch_target",
                    format!(
                        "{id} is assigned to {owner} — the master cannot send it to {to}; \
                         ask the operator to reassign it"
                    ),
                ))
            }
            (None, Some(to)) => to.to_string(),
            (None, None) => {
                return Err(Error::invalid(
                    "master_dispatch_target",
                    format!("{id} names no agent — pass --to <alias>"),
                ))
            }
        };
        if master::is_master(&to) {
            return Err(Error::invalid(
                "master_dispatch_target",
                "the master never dispatches to itself — it does not implement",
            ));
        }
        let agent = self.store.agent(&to)?;
        if agent.state == "attention" {
            return Err(Error::rejected(format!(
                "{to} is fenced — the operator reconciles it before work goes there"
            )));
        }
        let args = issue::dispatch::DispatchArgs {
            to: to.clone(),
            note: None,
            name: None,
            base: None,
            repo: repo.map(Into::into),
            reply_to: Some(ALIAS.to_string()),
            summary: None,
            job_spec: None,
            no_lessons: false,
            force: false,
            take_over: None,
        };
        // The daemon runs the ordinary dispatch on the master's behalf:
        // worktree, tracker refs and comment, one kickoff — attributed
        // to the master.
        // CAD-482: its internal `dispatch_send` call goes back over the
        // socket with the daemon itself as peer — under the test seam it
        // asserts the operator identity an operator-launched daemon
        // proves in production, rather than leaning on the daemon's own
        // ambient ancestry (which a test pane marks as an agent's).
        let out = crate::test_seam::scoped(crate::test_seam::Asserted::Operator, || {
            issue::dispatch::run(
                &pm,
                id,
                &args,
                ALIAS,
                &self.state_dir,
                Some(ALIAS),
                issue::dispatch::DispatchOrigin::Automatic,
            )
        })?;
        // Only a real send is the master's dispatch: a duplicate answers
        // with the live kickoff someone else sent (`dispatched: false`),
        // and recording that would hand the master interrupt rights over
        // it (CAD-323).
        if out["dispatched"] != json!(false) {
            // CAD-431: the ticket enters the review loop; its worker's
            // done report is what moves it on. CAD-2215: the accepted
            // kickoff id is the record's exact native receipt — without
            // one there is no ordinary record to open.
            match out["message"].as_str().filter(|m| !m.is_empty()) {
                Some(message) => {
                    if let Err(e) = self.delivery_start(id, &ticket.project, &to, message) {
                        tracing::warn!("delivery record for {id}: {e}");
                    }
                }
                None => tracing::warn!(
                    "delivery record for {id}: the dispatch answered no accepted message id"
                ),
            }
            let _ = self.store.event_public(
                DAEMON_ALIAS,
                "master_dispatched",
                json!({"issue": id, "to": to, "message": out["message"]}),
            );
        }
        Ok(out)
    }

    /// Pin an unattended kickoff to the grant's registered checkout, never
    /// the controller cwd's default repository in a multi-repository project.
    /// Carry the live expiry into enqueue for its in-transaction deadline check.
    pub(super) fn unattended_dispatch_authority(
        &self,
        id: &str,
    ) -> Result<Option<DispatchAuthority>> {
        let Some(run) = self.unattended_authorization_for_issue(id)? else {
            return Ok(None);
        };
        let pm = self.pm()?;
        let mut file = pm.dir.join(&run.project);
        file.push("project.yaml");
        let project = issue::project::load(&file)?;
        let remote = format!("github.com/{}", run.repo);
        let mut selected = None;
        for repo in &project.repos {
            if !repo.remote.as_deref().is_some_and(|value| {
                issue::project::normalize_remote(value).eq_ignore_ascii_case(&remote)
            }) {
                continue;
            }
            let path = repo.path.as_deref().ok_or_else(|| {
                Error::rejected("the authorized repository has no registered local checkout")
            })?;
            let (root, origin) = issue::project::repo_identity(&issue::project::expand_home(path))
                .ok_or_else(|| {
                    Error::rejected("the authorized checkout has no proven Git identity")
                })?;
            if !origin
                .as_deref()
                .is_some_and(|origin| origin.eq_ignore_ascii_case(&remote))
            {
                return Err(Error::rejected(
                    "the authorized checkout's actual Git origin differs from the registered repository",
                ));
            }
            if selected.as_ref().is_some_and(|previous| previous != &root) {
                return Err(Error::rejected(
                    "the authorized repository has multiple local roots; operator must resolve the ambiguity",
                ));
            }
            selected = Some(root);
        }
        if crate::issue::time::now_epoch() as f64 >= run.expires_at {
            return Err(Error::rejected(
                "the workflow grant expired before dispatch",
            ));
        }
        let root = selected.ok_or_else(|| {
            Error::rejected("the workflow grant's repository is no longer registered")
        })?;
        let root = root
            .into_os_string()
            .into_string()
            .map_err(|_| Error::rejected("the authorized checkout path is not valid UTF-8"))?;
        Ok(Some(DispatchAuthority {
            checkout: root,
            expires_at: run.expires_at,
        }))
    }

    /// `question_escalate` — hand an open question the master cannot
    /// answer to the operator (review round 1, I3). Only the master's
    /// connection (or the proven operator) may; the record lives in the
    /// daemon's state dir, which is the only source the operator's
    /// Needs-you reads — a report file can never put a question there.
    /// A tracker comment keeps the human record on the ticket.
    pub(super) fn rpc_question_escalate(&self, params: &Value, peer_pid: u32) -> Result<Value> {
        let by = self.master_or_operator(params, peer_pid, "question escalate")?;
        let id = required_str(params, "issue")?;
        let question = required_str(params, "question")?;
        let summary = required_str(params, "summary")?.trim();
        if summary.is_empty() || summary.len() > master::ESCALATION_SUMMARY_MAX {
            return Err(Error::rejected(format!(
                "the summary is 1-{} bytes",
                master::ESCALATION_SUMMARY_MAX
            )));
        }
        crate::secret::guard(&format!("{id}: escalation"), summary)?;
        let pm = self.pm()?;
        let ticket = issue::board::find_issue(&pm.dir, id)?;
        let open = task_report::open_questions(&ticket.dir, id)
            .into_iter()
            .any(|q| q["name"] == question);
        if !open {
            return Err(Error::rejected(format!(
                "{id} has no open question '{question}' — `cadence issue show {id}` lists its reports"
            )));
        }
        let key = format!("{id}/{question}");
        let record = json!({
            "issue": id, "question": question, "summary": summary,
            "by": by, "at": crate::issue::time::iso(now_epoch()),
        });
        {
            let _guard = self
                .escalation_lock
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            master::record_escalation(&self.state_dir, &key, record.clone())?;
        }
        let _ = issue::write::add_comment(
            &pm,
            id,
            &format!("Question {question} escalated to the operator by {by}:\n\n{summary}"),
            Some(by),
            None,
            None,
            by,
        );
        let _ = self
            .store
            .event_public(DAEMON_ALIAS, "question_escalated", record.clone());
        self.wake();
        Ok(record)
    }

    /// `agent_file_write` — the one writer of an agent's SOUL.md and
    /// AGENT.md, for the proven operator only. The file's digest is
    /// recorded so a later edit around this writer is caught at
    /// `master start`.
    pub(super) fn rpc_agent_file_write(&self, params: &Value, peer_pid: u32) -> Result<Value> {
        self.operator_connection("agent file write", params, peer_pid)?;
        let slug = required_str(params, "agent")?;
        let name = required_str(params, "file")?;
        let text = required_str(params, "text")?;
        // Master SOUL.md, AGENT.md, and permissions stay on this writer
        // and its digest record. Only a migrated non-master profile
        // definition has moved into the settings row.
        if name == "AGENT.md"
            && slug != crate::master::ALIAS
            && self.store.settings()?.legacy_imported
        {
            return Err(Error::rejected(
                "legacy_authority_retired: AGENT.md is a settings export; edit profiles through agent_settings_set",
            ));
        }
        let pm = self.pm()?;
        let protected_master_file = slug == ALIAS;
        let _identity_guard = if protected_master_file {
            Some(
                MASTER_IDENTITY_LOCK
                    .lock()
                    .map_err(|_| Error::internal("master identity lock poisoned"))?,
            )
        } else {
            None
        };
        let out = master::write_file(&pm, slug, name, text, "operator")?;
        master::record(&self.state_dir, slug, name, &master::digest(text))?;
        if protected_master_file {
            self.bump_master_rev();
        }
        Ok(out)
    }

    /// `master_identity_set` (CAD-1817) — the workspace coordinator's bounded
    /// identity write, for a proven operator only (an agent, the master
    /// included, is refused by the connection gate before any effect).
    ///
    /// Closed request: `expected_revision` plus at least one of `name`,
    /// `tone`, `look`. `name`/`tone` go to the protected IDENTITY.md/SOUL.md
    /// managed sections through the same writer/digest path as
    /// `agent_file_write`; `look` is the master's ordinary `params.look` and
    /// requires a registered master. Every write is fenced on the identity
    /// revision, so a stale editor never overwrites a newer identity. The
    /// response reports `next_turn`: the actor briefs each new turn from the
    /// committed name/tone, including after a provider session reset.
    pub(super) fn rpc_master_identity_set(&self, params: &Value, peer_pid: u32) -> Result<Value> {
        self.operator_connection("master identity", params, peer_pid)?;
        const FIELDS: [&str; 4] = ["expected_revision", "name", "tone", "look"];
        if let Some(field) = params
            .as_object()
            .and_then(|object| object.keys().find(|key| !FIELDS.contains(&key.as_str())))
        {
            return Err(Error::rejected(format!(
                "master identity takes {} only; field '{field}' is not accepted",
                FIELDS.join(", ")
            )));
        }
        let expected_revision = required_str(params, "expected_revision")?;
        if expected_revision.is_empty() {
            return Err(Error::rejected(
                "master identity needs a non-empty expected_revision",
            ));
        }
        let scalar = |key: &str, max: usize| -> Result<Option<String>> {
            match params.get(key) {
                None => Ok(None),
                Some(Value::String(text)) => {
                    let value = crate::managed_section::clean(text);
                    if value.chars().count() > max {
                        return Err(Error::rejected(format!(
                            "master identity {key} is longer than {max} characters"
                        )));
                    }
                    Ok(Some(value))
                }
                Some(_) => Err(Error::rejected(format!(
                    "master identity {key} must be a string"
                ))),
            }
        };
        let name = scalar("name", 80)?;
        let tone = scalar("tone", 240)?;
        let look = match params.get("look") {
            None => None,
            Some(Value::String(text)) => Some(
                crate::agent_roles::canonical_look(text.trim()).ok_or_else(|| {
                    Error::rejected(format!(
                        "master identity look '{text}' is not one of: {}",
                        crate::agent_roles::LOOKS.join(", ")
                    ))
                })?,
            ),
            Some(_) => return Err(Error::rejected("master identity look must be a string")),
        };
        if name.is_none() && tone.is_none() && look.is_none() {
            return Err(Error::rejected(
                "master identity needs at least one of name, tone, look",
            ));
        }
        let pm = self.pm()?;
        let identity_guard = MASTER_IDENTITY_LOCK
            .lock()
            .map_err(|_| Error::internal("master identity lock poisoned"))?;
        let current = self.master_identity_locked(&identity_guard)?;
        if current.revision != expected_revision {
            return Err(Error::rejected(format!(
                "master identity revision is stale (current {}); reload the \
                 identity and retry",
                current.revision
            )));
        }
        if look.is_some() && self.store.agent_opt(ALIAS)?.is_none() {
            return Err(Error::rejected(
                "the master is not started — `cadence master start` registers it \
                 before its avatar can change",
            ));
        }
        let files_changed = name.is_some() || tone.is_some();
        if files_changed {
            master::write_identity(
                &pm,
                expected_revision,
                current.look.as_str(),
                name.as_deref(),
                tone.as_deref(),
                "operator",
            )?;
            master::record_identity(&self.state_dir, &pm.dir, name.is_some(), tone.is_some())?;
            // Keep the launch briefing and stored instructions current too;
            // per-turn identity context is the live provider's refresh path.
            let files = master::read_files(&pm.dir, ALIAS, false)?;
            master::verify(&self.state_dir, ALIAS, &files)?;
            let briefing = compose_master_briefing(&pm.dir, &files);
            let file = client::briefing_path(&self.state_dir, &Value::Null, ALIAS);
            if let Some(dir) = file.parent() {
                std::fs::create_dir_all(dir)?;
            }
            std::fs::write(&file, &briefing)?;
            if self.store.agent_opt(ALIAS)?.is_some() {
                self.store.set_instructions_by(
                    ALIAS,
                    &briefing,
                    &super::caller_audit(&AgentCaller::Operator),
                )?;
            }
        }
        if let Some(look) = look {
            self.store.set_params_by(
                ALIAS,
                &json!({ "look": look }),
                &super::caller_audit(&AgentCaller::Operator),
            )?;
        }
        let identity = self.master_identity_locked(&identity_guard)?;
        // The board's master push frame keys on this revision, so an open
        // header refetches the identity it just missed.
        self.bump_master_rev();
        Ok(json!({
            "identity": identity,
            "applies": "next_turn",
        }))
    }
}

#[cfg(test)]
#[path = "master_rpc/tests.rs"]
mod tests;
