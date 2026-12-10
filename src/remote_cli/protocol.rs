//! Hosted verb allowlists, scope selection, and mutation policy.

use std::time::Duration;

use serde_json::{Map, Value};

pub(super) const CLI_VERSION: &str = "hosted-cadence-cli.v1";
pub(super) const WIKI_VERSION: &str = "hosted-cadence-wiki.v1";
/// `ttl_seconds` ceiling (`HOSTED_CADENCE_MAX_TTL_SECONDS`): the server also
/// clamps to the live credential's expiry, so asking the maximum is exact.
pub(super) const MAX_TTL: u64 = 300;
/// Authorization/call bodies are small; answers can carry a whole tracker
/// board. Bounded either way (the relay caps upstream bodies at 16 MiB).
pub(super) const MAX_BODY: u64 = 8 * 1024 * 1024;
/// No single call waits on a waking/loaded remote past this; the wake
/// budget (`--wake-timeout`, default 120 s) caps the whole retry loop.
pub(super) const CALL_TIMEOUT: Duration = Duration::from_secs(90);
pub(super) const AUTH_TIMEOUT: Duration = Duration::from_secs(20);
/// Default `--wake-timeout`.
pub const WAKE_TIMEOUT_DEFAULT: u64 = 120;
/// Upper bound on one wake wait, whatever the remote advertises.
pub(super) const WAKE_WAIT_MAX: Duration = Duration::from_secs(30);

/// The allowlisted remote verbs this build can send — the CAD-1019 contract
/// ∩ AOS-128's `HOSTED_CADENCE_CLI_VERBS`: a command not listed here is
/// refused *locally* and its bytes never leave the process.
///
/// Platform team verbs are in this allowlist and are not native container
/// verbs: the hosted call path carries them, and the platform answers them
/// without a daemon.
///
/// Writes ride the same single-use envelope. The caller's authority never
/// travels as a request field, only inside the envelope `call_once` mints
/// for that attempt. A failed or ambiguous call is never retried: the wake
/// retry is the only loop, and it fires only on a pre-forward `waking`
/// verdict, re-minting because that refusal happens before the envelope is
/// consumed. Anything else stays unresolved.
///
/// The cli.write half (`issue_new`/`issue_comment`/`issue_set`/
/// `issue_attach`/`issue_review`/`project_policy`/`project_new`/
/// `message_send`/`team_*`, platform calls, the settings write operations and
/// the audit writes) rides the same envelope — the caller's authority never
/// travels as a request field, only inside the verified, single-use envelope.
/// A failed or ambiguous call is never retried by the client: the wake retry
/// is the only loop, and it fires only on a pre-forward `waking` verdict.
/// Every mutation is classified once in [`cli_effect`] / [`wiki_effect`]
/// (with its reconciliation read), so a timeout, a dropped connection, a 5xx
/// after forward, or a 2xx without a receipt stays explicitly unresolved.
/// A 2xx must also carry the verb's own correlated receipt: issue, project,
/// wiki and team writes name the thing written, and settings writes answer
/// their own bounded receipt. A malformed or foreign receipt is the same
/// unknown outcome, never a false success. The wiki `write` action is
/// classified the same way on its own surface. A proven pre-effect refusal
/// keeps its definite verdict. For `message_send`, the caller-chosen `message`
/// id in
/// `arguments` is the reconciliation key: `message_read` returns the
/// principal's own durable message by id, and resubmitting the same id
/// dedupes server-side — never a blind replay. A 2xx proves the enqueue
/// only as the complete correlated receipt
/// (`send_receipt_correlates`): an absent, malformed or foreign-bound
/// body is `unknown`, the same unresolved outcome a lost response has.
///
/// CAD-1586 / AOS-290: `settings_agents` and `master_status` mint narrow
/// `settings.*` envelopes (per operation, never the broad `cli.*` pair) —
/// see [`settings_op_scope`].
pub const REMOTE_VERBS: &[&str] = &[
    "review_request",
    "review_claim",
    "review_diff",
    "review_submit",
    "delivery_ship",
    // cli.read
    "status",
    "my_work",
    "agent_list",
    "agent_show",
    // CAD-1964: the role catalogue. A hosted org has no daemon, so the board
    // answers from its pinned copy of this build's own catalogue.
    "agent_roles",
    // CAD-1964: reusable agent profiles. Reads only; the hosted board applies
    // the caller's own role and wiki access, and returns no agent identity.
    "agent_profile_list",
    "agent_profile_context",
    // CAD-2101: one stored profile with its revision.
    "agent_profile_show",
    // CAD-2396: a hosted workspace's own skills. `check` validates and saves
    // nothing.
    "workspace_skill_list",
    "workspace_skill_show",
    "workspace_skill_check",
    // AOS-707 / CAD-3025: per-app autonomy read (owner-only on tenant).
    "app_autonomy_show",
    "issue_ls",
    "issue_show",
    "issue_bundle",
    "issue_history",
    "issue_messages",
    "issue_artifact",
    // AOS-346: artifacts a worker or the assistant produced. The upload is its
    // own multipart path, `upload_artifact`.
    "artifact_find",
    "artifact_show",
    "artifact_read",
    // CAD-2286: the workspace's document types and baseline. It is also the
    // one probe that decides whether the document lifecycle is available
    // ([`document_lifecycle_unavailable`]).
    "document_types",
    "message_read",
    "message_inbox",
    "channel_list",
    "channel_read",
    "team_list",
    "team_invites",
    // CAD-1999: the hosted org's own project registry — the projects a
    // workspace has registered, plus the ones that exist only as their
    // tickets' key. A read; the write beside it is `project_new`.
    "project_ls",
    // CAD-2240: one project's timeline (ticket changes, comments, messages,
    // reviews), newest first. A read.
    "project_timeline",
    // CAD-2650: read one project's recorded access policy (`cli.read`).
    "project_policy_read",
    "review_assignments",
    // cli.write
    "issue_new",
    "issue_comment",
    "issue_attach",
    "issue_review",
    // AOS-744: the hosted workspace mints and dispatches assigned reviews.
    "review_assignments_write",
    "issue_message_send",
    "issue_messages_read",
    "issue_set",
    // CAD-2286: submit a file the caller saved into the document lifecycle.
    // It rides a managed session's agent credential like any other verb: that
    // credential carries the member's subject, which the creator check reads,
    // and the board's read-only guard refuses a reader or reviewer session.
    "document_submit",
    // AOS-528: one link added or removed. The board applies the delta to the
    // card it holds, so the client sends ids and a kind, never a whole card.
    "issue_link",
    "issue_unlink",
    "team_invite",
    "team_revoke_invite",
    "team_set_role",
    "team_remove",
    "project_policy",
    // CAD-1999: register an empty project — its key, its human name and its
    // issue-id prefix — before any card exists. The tenant Worker answers it
    // from its own storage, and requires a live human owner: a project key
    // and prefix are workspace structure every later card inherits.
    "project_new",
    // CAD-2101: define or edit an agent profile. The board requires a live
    // human owner and owns the field limits and the revision fence.
    "agent_profile_create",
    "agent_profile_update",
    // CAD-2396: any cli.write caller saves a draft; approving one revision by
    // digest, and revoking it, need a live human owner on the board.
    "workspace_skill_draft",
    "workspace_skill_approve",
    "workspace_skill_revoke",
    // agenticos-v2 #2147: owner-only, removes an unapproved skill.
    "workspace_skill_delete",
    // AOS-707 / CAD-3025: per-app autonomy and read-only kill switch write (owner-only).
    "app_autonomy_set",
    "message_send",
    "message_ack",
    "channel_post",
    // CAD-1586 / AOS-290: scoped settings + master diagnostics.
    "settings_agents",
    "master_status",
    // CAD-1678 / AOS-328: the hosted workspace's own tool catalog. `tools`
    // needs `cli.read`, `call` needs `cli.write`; the Worker decides per
    // operation, so this client asks for the historical pair.
    // CAD-2226: `connection_providers`/`connection_list` are the owner's
    // reads and `connection_start` the enrollment write; all three are
    // refused to a managed caller here and the board requires a live human
    // owner.
    "platform_call",
    // CAD-1946: the merge gate. Reads (cli.read) and the operator's merge
    // approval (`audit.approve`, which only `cadence login --audit-approve`
    // requests; the hosted org admits it for the human owner only).
    // AOS-744: hosted delivery policy read/preview and owner apply.
    "delivery_policy",
    "delivery_policy_set",
    "audit_approval",
    "audit_verdicts",
    "audit_verdict",
    "audit_scope",
    "audit_approve",
    // AOS-473: the owner's reviewer attestations. The read is scoped like
    // every other gate read; the write rides the same `audit.approve` login
    // as the merge approval, because an attestation is the owner's own act.
    "audit_reviewers",
    "audit_reviewers_set",
    // CAD-2001: the project-scoped review-evidence path. Every one of these
    // carries an explicit `project` (and `issue` for the approvals), so a
    // read can never answer from another project's evidence and a write can
    // never be authorized by a repo's first project. The tenant serves the
    // repo-scoped verbs above to old clients; this build never sends them for
    // the gate or the operator, and a tenant that predates these names is
    // refused with the release order named — never a silent fallback.
    "audit_approval_project",
    // CAD-2201: the owner-only findings read. A read scope is enough to ask;
    // the tenant admits only the live human owner.
    "audit_findings_project",
    "audit_verdicts_project",
    "audit_verdict_project",
    "audit_approve_project",
    "review_producer",
    "review_producer_attest",
    // CAD-2197: the operator's head-pinned acceptance of a workflow revise.
    "audit_accept_revise_project",
    "audit_reviewers_project",
    "audit_reviewers_project_set",
    "audit_identities",
    "audit_identities_set",
    // CAD-1946: hosted merge gate evaluator, enqueue, scope/designate/digest/
    // revoke and agent delegated approvals.
    "delivery_check",
    "delivery_enqueue",
    "approval_request_create",
    "approval_request_read",
    "approval_request_list",
    "approval_request_decide",
    "audit_revoke_project",
    "audit_approve_scope_project",
    "audit_scope_project",
    "audit_designate_project",
    "audit_designations_project",
    "audit_digest_project",
    "audit_approve_delegated_project",
    // CAD-2316 / AOS-481: hosted HTML templates and document drafts. Source
    // bytes ride `POST /__platform/templates/upload`; reads/writes ride `/__platform/cli/call`.
    "template_list",
    "template_show",
    "template_blob_read",
    "template_create",
    "template_revise",
    "template_sample",
    "template_intake",
    "template_approve",
    "document_create",
    "document_show",
    "document_export",
    // CAD-2758 / AOS-739: enroll a hosted CLI login (`hosted_cli_sessions`)
    // as an existing agent profile. Answered by the platform (control/tenant),
    // never forwarded to a runtime.
    "agent_enroll_start",
    "agent_enroll_status",
    "agent_enroll_list",
    "agent_enroll_approve",
    "agent_enroll_revoke",
    // AOS-872: hosted app pending action decisions and standing approval grants.
    "app_grants_list",
    "app_grants_create",
    "app_grants_revoke",
    "app_pending_approve",
    "app_pending_reject",
];

/// Scope a cli authorize request asks for. Existing container verbs keep
/// the historical `cli.read`+`cli.write` pair. Platform team verbs ask only
/// for the scope that verb requires.
pub(super) fn cli_requested_scopes(verb: &str) -> &'static [&'static str] {
    match verb {
        "team_list"
        | "team_invites"
        | "delivery_policy"
        | "audit_approval"
        | "audit_verdicts"
        | "audit_reviewers"
        | "audit_scope"
        | "audit_approval_project"
        | "audit_findings_project"
        | "audit_verdicts_project"
        | "audit_reviewers_project"
        | "audit_identities"
        | "delivery_check"
        | "review_producer"
        | "review_assignments"
        | "audit_scope_project"
        | "audit_designations_project"
        | "audit_digest_project"
        | "approval_request_read"
        | "approval_request_list"
        | "agent_profile_list"
        | "agent_profile_context"
        | "agent_profile_show"
        | "workspace_skill_list"
        | "workspace_skill_show"
        | "workspace_skill_check"
        | "app_autonomy_show"
        | "agent_roles"
        | "project_ls"
        | "project_timeline"
        | "project_policy_read"
        | "document_types"
        | "template_list"
        | "template_show"
        | "template_blob_read"
        | "document_show"
        | "issue_bundle"
        | "app_grants_list" => &["cli.read"],
        "app_grants_create" | "app_grants_revoke" => &["cli.write"],
        "agent_enroll_start" | "agent_enroll_status" => &["cli.read", "cli.write"],
        "approval_request_create" => &["cli.write"],
        // The tenant requires `cli.write` for the review job surface, including
        // the read-only diff: the claim it reads through is a write capability.
        "review_claim" | "review_diff" | "review_submit" => &["cli.write"],
        "agent_enroll_list" => &["cli.read", "audit.approve"],
        "agent_enroll_approve" | "agent_enroll_revoke" => &["cli.write", "audit.approve"],
        // CAD-2286: the tenant admits `document_submit` with cli.write alone.
        "document_submit" | "template_create" | "template_revise" | "template_sample"
        | "template_intake" | "template_approve" | "document_create" | "document_export" => {
            &["cli.write"]
        }
        // The owner's merge approval and the delivery inputs it binds both
        // ride the opt-in `audit.approve` login (`cadence login --audit-approve`).
        // A delegated approval is the designated agent's own act (`cli.write`),
        // never spending the owner's `audit.approve` token.
        "audit_verdict" | "audit_verdict_project" | "audit_approve_delegated_project" => {
            &["cli.write"]
        }
        // CAD-1999: creating a project is a workspace-structure write; the
        // board also requires a live human owner. Reading the registry is a
        // plain cli.read above.
        "project_new" | "agent_profile_create" | "agent_profile_update" => &["cli.write"],
        "workspace_skill_draft"
        | "workspace_skill_approve"
        | "workspace_skill_revoke"
        | "workspace_skill_delete"
        | "app_autonomy_set" => &["cli.write"],
        // CAD-2001: attesting project eligibility or a principal's GitHub
        // identity decides whose verdicts count, so both writes need the same
        // `audit.approve` login as the merge approval — and the tenant admits
        // them for the live human owner only.
        "audit_approve"
        | "audit_approve_project"
        | "audit_accept_revise_project"
        | "audit_reviewers_set"
        | "audit_reviewers_project_set"
        | "audit_identities_set"
        | "delivery_policy_set"
        | "delivery_enqueue"
        | "approval_request_decide"
        | "delivery_ship"
        | "review_producer_attest"
        | "audit_revoke_project"
        | "audit_approve_scope_project"
        | "audit_designate_project"
        | "app_pending_approve"
        | "app_pending_reject" => &["cli.write", "audit.approve"],
        "team_invite" | "team_revoke_invite" | "team_set_role" | "team_remove" => &["cli.write"],
        // Asking for one scope makes a login without it a refusal at mint, which
        // can be named. Asking for both would mint a narrower envelope, and the
        // call would then get a bare 401 that reads like an expired login.
        "issue_message_send" | "issue_messages_read" | "message_ack" | "channel_post" => {
            &["cli.write"]
        }
        "issue_messages" | "channel_list" | "channel_read" => &["cli.read"],
        _ => &["cli.read", "cli.write"],
    }
}

/// What one attempted hosted call can change, and — for a mutation — the read
/// that reconciles an answer which does not prove its effect.
///
/// The classification is total: [`cli_effect`] names every verb in
/// [`REMOTE_VERBS`], [`wiki_effect`] every action in [`WIKI_ACTIONS`], and an
/// unlisted name fails closed as a possible mutation, so no call that may have
/// been applied can be reported as a definite refusal. A read changes nothing,
/// so its lost answer proves nothing ran.
#[derive(Clone, Copy)]
pub(super) enum Effect {
    Read,
    Mutation { reconcile: &'static str },
}

impl Effect {
    pub(super) fn is_mutation(self) -> bool {
        matches!(self, Self::Mutation { .. })
    }

    /// The read that reconciles a mutation whose answer was lost or did not
    /// prove the write; `None` for a read, which has no effect to reconcile.
    pub(super) fn reconciliation(self) -> Option<&'static str> {
        match self {
            Self::Mutation { reconcile } => Some(reconcile),
            Self::Read => None,
        }
    }
}

/// One mutating effect: the verb can change durable state, and `reconcile` is
/// the read a caller runs before repeating it when the answer is lost or does
/// not prove the write.
fn mutation(reconcile: &'static str) -> Effect {
    Effect::Mutation { reconcile }
}

// Reconciliation guidance for every mutation this build can send: what the
// caller reads before repeating a write whose answer was lost, post-forward or
// unusable. A note never claims the write failed and never invites a blind
// retry.
const RECONCILE_SEND: &str = "the send may or may not have been recorded";
const RECONCILE_ISSUE_NEW: &str = "the ticket may or may not have been created — read `issue ls` for the same project (and `issue show` the id or title) before filing it again";
const RECONCILE_ISSUE_COMMENT: &str = "the comment may or may not have been recorded — read `issue show` for the same issue before repeating it";
const RECONCILE_ISSUE_SET: &str = "the edit may or may not have been applied — read `issue show` for the same issue (a new rev proves it) before repeating it";
const RECONCILE_ISSUE_ATTACH: &str = "the attachment may or may not have been recorded — inspect the same issue and artifact before repeating it";
const RECONCILE_ISSUE_REVIEW: &str = "the verdict may or may not have been recorded — read the same issue before repeating it; a reviewer holds one verdict per revision";
const RECONCILE_ISSUE_MESSAGE_SEND: &str =
    "the message may or may not have been stored — repeat `issue say` with the same \
    --message, --to, --from and text: an identical retry reports `duplicate` and stores \
    nothing new, and any difference is refused as a conflict";
const RECONCILE_ISSUE_MESSAGES_READ: &str =
    "the read point may or may not have moved — repeating the same call is safe, because \
    it only moves forward";
pub(super) const RECONCILE_MESSAGE_ACK: &str =
    "run `cadence inbox <alias> --peek` to check which messages remain unacknowledged";
const RECONCILE_CHANNEL_POST: &str =
    "the channel post may or may not have been recorded — read `channel read <room>` or repeat the same `channel post` with the same --id, room and text: an identical retry deduplicates and stores nothing new, and any difference is refused as a conflict";
const RECONCILE_PROJECT_POLICY: &str = "the recorded policy may or may not have been written — read the project's recorded policy again before repeating it";
const RECONCILE_PROJECT_NEW: &str = "the project may or may not have been registered — read `issue project ls` with the same explicit --org before repeating it; the same key, name and prefix is the same project";
const RECONCILE_PROFILE_CREATE: &str = "the profile may or may not have been saved — read `agent profiles` with the same explicit --org before repeating it; the same alias is refused as taken if it landed";
const RECONCILE_SKILL_DRAFT: &str = "the draft may or may not have been saved — read `workspace-skill show <name>` with the same explicit --org before repeating it; its latest revision says whether the draft landed";
const RECONCILE_SKILL_DECISION: &str = "the decision may or may not have been recorded — read `workspace-skill show <name>` with the same explicit --org before repeating it; its approved revision and digest say whether it landed";
const RECONCILE_APP_AUTONOMY: &str =
    "run `cadence app autonomy show <app> --org <name>` to see whether the change landed";
const RECONCILE_PROFILE_UPDATE: &str = "the edit may or may not have been applied — read `agent profile get <id>` with the same explicit --org before repeating it; the revision it shows says whether the edit landed";
const RECONCILE_PLATFORM_CALL: &str = "the tool call may or may not have been recorded or charged — inspect `cadence --org <org> platform status` for the same `--request` key before repeating it; replaying `platform call` returns a recorded call's outcome, but will start and charge a new call if the original was unrecorded (`get_media_job` polls the existing job)";
const RECONCILE_WHATSAPP_STATUS: &str = "check live WhatsApp connection state with `cadence --org <org> connection whatsapp status --provider <linked|official>` before repeating";
const RECONCILE_APP_ACTION: &str = "the app action may or may not have been applied — inspect the app's records before repeating it; keep the same request and input, and do not use an unrecorded platform status as proof that no app write landed";
const RECONCILE_PRIVATE_APP_APPLY: &str =
    "read the private app review by its original ID with the same acting identity; do not repeat activation";
const RECONCILE_PLATFORM_STAGE: &str = "the staged action may or may not have been recorded — nothing runs without an owner's approval, and `platform status` does not cover staged actions; repeat the same `platform stage` with the same `--request` key, which replays the same action instead of staging a second one";
const RECONCILE_CONNECTION_START: &str = "the provider authorization link may or may not have been created — the account appears in `cadence --org <org> connection ls` only after the provider callback completes, so an empty list does not prove no link was issued. Nothing is retried automatically; start again only as a deliberate new enrollment";
const RECONCILE_DELIVERY_POLICY: &str = "the project's delivery inputs may or may not have been recorded — read the project's delivery policy again before repeating it";
const RECONCILE_TEAM: &str =
    "the team change may or may not have been applied — inspect `team list` or \
     `team invites` with the same explicit --org before repeating it";
const RECONCILE_SETTINGS: &str = "the settings change may or may not have been applied — read `settings agents show` (and `settings agents history`) with the same explicit --org before repeating it";
const RECONCILE_SETTINGS_GRANTS: &str = "the grant change may or may not have been applied — read `settings agents grant list` with the same explicit --org before repeating it";
const RECONCILE_MASTER_STATUS: &str = "the master resume may or may not have been applied — read `master status` with the same explicit --org before repeating it";
const RECONCILE_AUDIT_APPROVE: &str = "the approval may or may not have been recorded — read `audit approval` for the same repo and head before repeating it";
const RECONCILE_AUDIT_APPROVE_PROJECT: &str = "the approval may or may not have been recorded — read `audit approval` for the same issue, repo and head before repeating it";
const RECONCILE_REVIEW_PRODUCER: &str = "the producer attestation may have been recorded — read `audit producer` for the same issue, repo, PR and head before repeating it";
const RECONCILE_AUDIT_VERDICT: &str = "the verdict may or may not have been recorded — read `audit verdicts` for the same head before repeating it";
const RECONCILE_AUDIT_REVIEWERS: &str = "the attestation may or may not have been recorded — read `audit reviewers` for the same repo before repeating it";
const RECONCILE_AUDIT_REVIEWERS_PROJECT: &str = "the project's eligibility map may or may not have been recorded — read `audit reviewers` for the same project before repeating it";
const RECONCILE_AUDIT_IDENTITIES: &str = "the identity attestations may or may not have been recorded — read `audit identities` before repeating it";
const RECONCILE_DELIVERY_ENQUEUE: &str = "the PR may or may not have been approved and enqueued — run `delivery check` for the same repo, PR and head before repeating it";
const RECONCILE_APPROVAL_REQUEST_CREATE: &str = "the approval request may or may not have been created — run `approval_request_list` before repeating it";
const RECONCILE_APPROVAL_REQUEST_DECIDE: &str = "the approval request decision may or may not have landed — read the request and `delivery check` before repeating it";
const RECONCILE_AUDIT_REVOKE_PROJECT: &str = "the revocation may or may not have been recorded — read `audit digest` (or `audit approval`) for the same project before repeating it";
const RECONCILE_AUDIT_SCOPE_PROJECT: &str = "the scope pre-approval may or may not have been recorded — read `audit scope` for the same project and issue before repeating it";
const RECONCILE_AUDIT_DESIGNATE_PROJECT: &str = "the designation may or may not have been updated — read `audit designations` for the same project before repeating it";
const RECONCILE_AUDIT_APPROVE_DELEGATED: &str = "the delegated approval may or may not have been recorded — read `audit approval` for the same project, issue, repo and head before repeating it";
const RECONCILE_WIKI_WRITE: &str = "the wiki write may or may not have been recorded — read the same path with `cadence wiki cat` (or resume the transfer job with `wiki cp --resume <job_id>`) before repeating it";
const RECONCILE_DOCUMENT_SUBMIT: &str = "the submit may or may not have been recorded — repeat `artifact submit <id>`, which answers the document's current stage and does not submit it twice";
const RECONCILE_TEMPLATE_WRITE: &str = "the template version may or may not have been created — read `template show` for the same template name before repeating it";
const RECONCILE_TEMPLATE_APPROVE: &str = "the template approval may or may not have been recorded — read `template show` for the same template and version before repeating it";
const RECONCILE_TEMPLATE_PREVIEW: &str = "the template preview/intake request did not return a usable answer — nothing was approved or issued";
const RECONCILE_DOCUMENT_CREATE: &str = "the document draft may or may not have been created — check `artifact find` (if --save-artifact was set) before repeating it";
const RECONCILE_DOCUMENT_EXPORT: &str = "the document export may or may not have been recorded — read `document show` for the same id before repeating it";
const RECONCILE_AGENT_ENROLL_START: &str = "the enrollment request may or may not have been created — run `cadence agent enroll status` before repeating it";
const RECONCILE_AGENT_ENROLL_APPROVE: &str = "the enrollment approval may or may not have been recorded — run `cadence agent enroll list` before repeating it";
const RECONCILE_AGENT_ENROLL_REVOKE: &str = "the enrollment revocation may or may not have been recorded — run `cadence agent enroll list` before repeating it";
const RECONCILE_APP_GRANTS: &str = "the standing grant change may or may not have been recorded — run `cadence app approvals list` with the same explicit --org before repeating it";
const RECONCILE_APP_PENDING_DECISION: &str = "the pending action decision may or may not have been recorded — run `cadence app pending` with the same explicit --org before repeating it";
pub(super) const RECONCILE_UNKNOWN: &str =
    "the action may or may not have been applied — read the same resource before repeating it";

/// The effect of one allowlisted CLI verb. Every name in [`REMOTE_VERBS`] is
/// classified here: the reads are listed explicitly, so a verb cannot become a
/// read by omission, and the fallback is a possible mutation rather than a
/// read — a name this table does not know must never turn a lost answer into a
/// definite refusal. (An unlisted name is refused before any request anyway.)
///
/// The team mutations commit in the same D1 batch that records their receipt;
/// the issue writes, `project_policy`, `delivery_policy_set`, the settings
/// write operations and the audit writes each change durable state. A lost or
/// ambiguous answer to any of them follows a possible commit, exactly as a
/// lost send answer does.
fn cli_effect(verb: &str) -> Effect {
    match verb {
        // cli.read: answered from state, changing none of it.
        "status"
        | "my_work"
        | "agent_list"
        | "agent_show"
        | "agent_roles"
        | "agent_profile_list"
        | "agent_profile_context"
        | "agent_profile_show"
        | "workspace_skill_list"
        | "workspace_skill_show"
        | "workspace_skill_check"
        | "app_autonomy_show"
        | "issue_ls"
        | "issue_show"
        | "issue_bundle"
        | "issue_history"
        | "issue_messages"
        | "issue_artifact"
        | "artifact_find"
        | "artifact_show"
        | "artifact_read"
        | "document_types"
        | "message_read"
        | "message_inbox"
        | "channel_list"
        | "channel_read"
        | "team_list"
        | "team_invites"
        | "master_status"
        | "delivery_policy"
        | "audit_approval"
        | "audit_verdicts"
        | "audit_scope"
        | "audit_reviewers"
        | "audit_approval_project"
        | "audit_verdicts_project"
        | "audit_reviewers_project"
        | "audit_identities"
        | "delivery_check"
        | "review_producer"
        | "review_assignments"
        | "review_diff"
        | "audit_scope_project"
        | "audit_designations_project"
        | "audit_digest_project"
        | "approval_request_read"
        | "approval_request_list"
        | "project_ls"
        | "project_timeline"
        | "project_policy_read"
        | "template_list"
        | "template_show"
        | "template_blob_read"
        | "document_show"
        | "agent_enroll_status"
        | "agent_enroll_list"
        | "app_grants_list" => Effect::Read,
        "agent_enroll_start" => mutation(RECONCILE_AGENT_ENROLL_START),
        "agent_enroll_approve" => mutation(RECONCILE_AGENT_ENROLL_APPROVE),
        "agent_enroll_revoke" => mutation(RECONCILE_AGENT_ENROLL_REVOKE),
        "app_grants_create" | "app_grants_revoke" => mutation(RECONCILE_APP_GRANTS),
        "app_pending_approve" | "app_pending_reject" => mutation(RECONCILE_APP_PENDING_DECISION),
        "template_create" | "template_revise" => mutation(RECONCILE_TEMPLATE_WRITE),
        "template_approve" => mutation(RECONCILE_TEMPLATE_APPROVE),
        "template_sample" | "template_intake" => mutation(RECONCILE_TEMPLATE_PREVIEW),
        "document_create" => mutation(RECONCILE_DOCUMENT_CREATE),
        "document_export" => mutation(RECONCILE_DOCUMENT_EXPORT),
        // cli.write: every one of these can change durable state.
        "issue_new" => mutation(RECONCILE_ISSUE_NEW),
        "issue_comment" => mutation(RECONCILE_ISSUE_COMMENT),
        "issue_set" => mutation(RECONCILE_ISSUE_SET),
        "issue_attach" => mutation(RECONCILE_ISSUE_ATTACH),
        "issue_review" => mutation(RECONCILE_ISSUE_REVIEW),
        "issue_message_send" => mutation(RECONCILE_ISSUE_MESSAGE_SEND),
        "issue_messages_read" => mutation(RECONCILE_ISSUE_MESSAGES_READ),
        "document_submit" => mutation(RECONCILE_DOCUMENT_SUBMIT),
        "project_policy" => mutation(RECONCILE_PROJECT_POLICY),
        "project_new" => mutation(RECONCILE_PROJECT_NEW),
        "agent_profile_create" => mutation(RECONCILE_PROFILE_CREATE),
        "agent_profile_update" => mutation(RECONCILE_PROFILE_UPDATE),
        "workspace_skill_draft" => mutation(RECONCILE_SKILL_DRAFT),
        "workspace_skill_approve" | "workspace_skill_revoke" | "workspace_skill_delete" => {
            mutation(RECONCILE_SKILL_DECISION)
        }
        "app_autonomy_set" => mutation(RECONCILE_APP_AUTONOMY),
        "platform_call" => mutation(RECONCILE_PLATFORM_CALL),
        "message_send" => mutation(RECONCILE_SEND),
        "message_ack" => mutation(RECONCILE_MESSAGE_ACK),
        "channel_post" => mutation(RECONCILE_CHANNEL_POST),
        // `settings_agents` is refined per operation by [`call_effect`]; without
        // the operation this is a write, the same fail-closed default
        // [`settings_op_scope`] takes.
        "settings_agents" => mutation(RECONCILE_SETTINGS),
        "delivery_policy_set" => mutation(RECONCILE_DELIVERY_POLICY),
        "audit_approve" => mutation(RECONCILE_AUDIT_APPROVE),
        "audit_approve_project" => mutation(RECONCILE_AUDIT_APPROVE_PROJECT),
        "review_producer_attest" => mutation(RECONCILE_REVIEW_PRODUCER),
        "audit_verdict" | "audit_verdict_project" => mutation(RECONCILE_AUDIT_VERDICT),
        "audit_reviewers_set" => mutation(RECONCILE_AUDIT_REVIEWERS),
        "audit_reviewers_project_set" => mutation(RECONCILE_AUDIT_REVIEWERS_PROJECT),
        "audit_identities_set" => mutation(RECONCILE_AUDIT_IDENTITIES),
        "delivery_enqueue" => mutation(RECONCILE_DELIVERY_ENQUEUE),
        "approval_request_create" => mutation(RECONCILE_APPROVAL_REQUEST_CREATE),
        "approval_request_decide" => mutation(RECONCILE_APPROVAL_REQUEST_DECIDE),
        "audit_revoke_project" => mutation(RECONCILE_AUDIT_REVOKE_PROJECT),
        "audit_approve_scope_project" => mutation(RECONCILE_AUDIT_SCOPE_PROJECT),
        "audit_designate_project" => mutation(RECONCILE_AUDIT_DESIGNATE_PROJECT),
        "audit_approve_delegated_project" => mutation(RECONCILE_AUDIT_APPROVE_DELEGATED),
        "team_invite" | "team_revoke_invite" | "team_set_role" | "team_remove" => {
            mutation(RECONCILE_TEAM)
        }
        _ => mutation(RECONCILE_UNKNOWN),
    }
}

/// The effect of one wiki action. `write` is the only mutating action — a text
/// put or a transfer `begin`/`chunk`/`apply`/`finish`; `enumerate`, `read` and
/// `job_status` (status/export) change nothing.
fn wiki_effect(action: &str) -> Effect {
    match action {
        "enumerate" | "read" | "job_status" => Effect::Read,
        "write" => mutation(RECONCILE_WIKI_WRITE),
        _ => mutation(RECONCILE_UNKNOWN),
    }
}

/// The effect of one call on its surface. Settings operations have distinct
/// scopes, while platform catalogue discovery is a read and a tool call can
/// change state. Unknown operations fail closed as writes.
pub(super) fn call_effect(surface: Surface, verb: &str, arguments: &Map<String, Value>) -> Effect {
    match surface {
        Surface::Cli if verb == REMOTE_SETTINGS_VERB => {
            let operation = arguments
                .get("operation")
                .and_then(Value::as_str)
                .unwrap_or_default();
            // The hosted scope is deliberately broader than this read's effect.
            if operation != "fleet.check" && settings_op_scope(operation) == "settings.write" {
                mutation(settings_reconcile(operation))
            } else {
                Effect::Read
            }
        }
        Surface::Cli if verb == "platform_call" => {
            match arguments.get("operation").and_then(Value::as_str) {
                Some(
                    "tools"
                    | "status"
                    | "artifact"
                    | "connection_providers"
                    | "connection_list"
                    | "whatsapp_status",
                ) => Effect::Read,
                // CAD-2226: starting an owner enrollment mints a one-time provider
                // link, so its lost or unusable answer is a possible mutation; the
                // read above the link (`connection ls`) is what reconciles it.
                Some("connection_start") => mutation(RECONCILE_CONNECTION_START),
                Some(
                    "whatsapp_connect"
                    | "whatsapp_start"
                    | "whatsapp_stop"
                    | "whatsapp_disconnect"
                    | "whatsapp_rescope",
                ) => mutation(RECONCILE_WHATSAPP_STATUS),
                Some("connected_effect") => mutation(RECONCILE_PLATFORM_STAGE),
                Some("call") => match arguments.get("tool").and_then(Value::as_str) {
                    Some(
                        "app_describe"
                        | "app_skill"
                        | "board_pending_actions"
                        | "private_app_review_status"
                        | "private_app_review_reconcile"
                        | "endpoint_delivery_list"
                        | "endpoint_delivery_read",
                    ) => Effect::Read,
                    Some(
                        "app_call" | "board_request_approval_code" | "board_confirm_action_code",
                    ) => mutation(RECONCILE_APP_ACTION),
                    Some("private_app_review_apply") => mutation(RECONCILE_PRIVATE_APP_APPLY),
                    _ => cli_effect(verb),
                },
                _ => cli_effect(verb),
            }
        }
        Surface::Cli => cli_effect(verb),
        Surface::Wiki => wiki_effect(verb),
    }
}

/// Operation-specific read for a settings mutation whose answer was lost or
/// unusable. Ordinary config writes reconcile with `settings agents show`;
/// grant mutations with `settings agents grant list` (where requests/grants
/// live); the bounded master recovery with `master status`. Unknown operations
/// take the conservative show/history default.
fn settings_reconcile(operation: &str) -> &'static str {
    match operation {
        "master.resume" => RECONCILE_MASTER_STATUS,
        "grant.request" | "grant.allow" | "grant.reject" | "grant.revoke" => {
            RECONCILE_SETTINGS_GRANTS
        }
        _ => RECONCILE_SETTINGS,
    }
}

/// A CLI verb that can change server state. When the answer to one of these is
/// lost or ambiguous, the mutation may already have landed, so the outcome is
/// unknown and the caller must reconcile with a read before repeating it —
/// never a plain refusal, and never a bare retry.
pub(super) fn mutating_cli_verb(verb: &str) -> bool {
    cli_effect(verb).is_mutation()
}

/// The read that reconciles a hosted mutation whose answer was lost or did not
/// prove the write; `None` for a read. Crate-private so the verb-specific
/// receipt checks outside this module (`delivery::hosted_gate`) name the same
/// guidance as the transport classification here.
pub(crate) fn mutation_reconcile(verb: &str) -> Option<&'static str> {
    cli_effect(verb).reconciliation()
}

/// The read a caller must run before repeating a mutating verb whose answer
/// was lost. A lost response is not a refusal: the write may have landed, so
/// the next step is a read of the same workspace, never a blind retry.
/// `message_send` reconciles on its own stable id; the team mutations
/// reconcile with the directory read.
///
/// Production code reads the note from the [`Effect`] it already classified
/// (so `settings_agents` is judged by its operation and the wiki surface keeps
/// its own note); this per-verb view is what the tests assert.
#[cfg(test)]
pub(super) fn lost_mutation_note(verb: &str) -> &'static str {
    // Callers only ask about a mutation; a read has no effect to reconcile,
    // and says so rather than inventing one.
    mutation_reconcile(verb).unwrap_or("nothing was changed — this verb is a read")
}

/// CAD-1586 / AOS-290: `settings_agents` carries the explicit
/// `{operation, expected_revision, payload}` resource command for
/// Settings > Agents — the same object the local `agent_settings_command`
/// RPC takes, forwarded verbatim to the hosted daemon. `master_status`
/// takes no arguments. Both mint narrow envelopes (`settings.read` /
/// `settings.write` per operation; `settings.read` for master status)
/// instead of the broad cli.* pair the other verbs request.
pub const REMOTE_SETTINGS_VERB: &str = "settings_agents";
pub const REMOTE_MASTER_STATUS_VERB: &str = "master_status";

/// The hosted scope a `settings_agents` operation needs — the AOS-290
/// operation table in `hosted-cadence-auth.ts` classifies the same names;
/// anything not an explicit read fails closed as a write.
pub fn settings_op_scope(operation: &str) -> &'static str {
    match operation {
        "snapshot" | "history" | "master.status" | "harness.list" | "harness.show"
        | "provider.list" | "provider.show" | "model.list" | "model.show" | "role.list"
        | "profile.list" | "profile.show" | "profile.preview" | "pin.list" | "grant.list" => {
            "settings.read"
        }
        // master.resume is write explicitly — it starts a process;
        // every other non-read fails closed the same way.
        "master.resume" => "settings.write",
        _ => "settings.write",
    }
}

/// The hosted relay a verb rides: the cli envelope or the wiki envelope. It is
/// chosen by the verb name on the shared path, so a wiki action never travels
/// the cli route and a cli verb never travels the wiki route.
#[derive(Clone, Copy)]
pub(super) enum Surface {
    Cli,
    Wiki,
}

impl Surface {
    /// The relay path prefix and its protocol version.
    pub(super) fn relay(self) -> (&'static str, &'static str) {
        match self {
            Surface::Cli => ("/__platform/cli", CLI_VERSION),
            Surface::Wiki => ("/__platform/wiki", WIKI_VERSION),
        }
    }
}
