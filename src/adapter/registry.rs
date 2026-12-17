//! Capability registry: one descriptor per `(provider, endpoint_kind)`
//! pair, consulted by the daemon, CLI, doctor and board instead of
//! scattered string comparisons.
//!
//! The table is the single place that knows what an endpoint can do —
//! actor ownership, attach surface, ready gate, reporting style, request
//! brokering, param surface and provider CLI probes. `build` keeps
//! constructing adapters; [`spec`] validates the pair first and its
//! rejections reproduce the factory's historical error text exactly.
//!
//! This module deliberately knows nothing about adapter construction —
//! the pty split keeps it that way.

use std::sync::LazyLock;

use serde_json::{json, Value};

use crate::error::{Error, Result};

mod native_tools;
mod params;
pub use native_tools::*;
#[cfg(test)]
use params::NEXT_LAUNCH_PARAMS;
pub use params::*;

/// The mailbox provider and endpoint kind share one name.
pub const INBOX: &str = "inbox";

/// `endpoint_kind` when `agent_register` callers omit it — the managed
/// default, kept verbatim from the historical `unwrap_or`.
pub const DEFAULT_ENDPOINT_KIND: &str = "managed";

/// The four modes `devin --permission-mode` accepts. `--bypass` is a
/// launch shorthand that stores `dangerous`; it is never a stored
/// value itself.
pub const DEVIN_PERMISSION_MODES: &[&str] = &["auto", "accept-edits", "smart", "dangerous"];

/// Modes Devin Cloud accepts on `devin_mode`.
pub const DEVIN_CLOUD_MODES: &[&str] = &["normal", "fast", "lite", "ultra", "fusion"];

const DEVIN_CLOUD_PARAMS: &[&str] = &[
    "repos",
    "devin_mode",
    "max_acu_limit",
    "playbook_id",
    "knowledge_ids",
    "secret_ids",
    "platform",
    "tags",
    "bypass_approval",
    "attachment_urls",
    "session",
    "upstream",
    "agents_md",
    "stall_secs",
    "profile",
    "profile_revision",
    "profile_digest",
];

/// The modes `cursor --permission-mode` accepts — each maps to one
/// `cursor-agent` flag (`--auto-review`, `--force`). `--bypass` is a
/// launch shorthand that stores `force`; it is never a stored value
/// itself.
pub const CURSOR_PERMISSION_MODES: &[&str] = &["auto-review", "force"];

/// How a live endpoint's native surface is attached.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Attach {
    /// Nothing attachable — no terminal surface exists.
    None,
    /// Headless provider process (managed stream-json): nothing to
    /// attach, but `agent attach` explains how to observe and drive it
    /// instead of issuing a bare rejection.
    Headless,
    /// cadence-owned tmux pane: `tmux -L <socket> attach-session`.
    Tmux,
    /// Provider TUI attach; the payload is the program to exec
    /// (`codex resume --remote <endpoint> <thread>`).
    ProviderTui(&'static str),
}

/// How a durable message on this endpoint gets completed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Reporting {
    /// The worker (or operator) reports via `cadence message result`.
    Explicit,
    /// The adapter's turn result completes the message — no token flow.
    TurnResult,
}

/// A turn-token scheme that binds a token to the endpoint generation
/// that minted it (CAD-162): `<prefix>-<generation>-<nonce>`. The same
/// value mints the token (in the adapter) and judges it (daemon report,
/// store adoption), so the two can never drift apart.
///
/// A token is current for generation `G` only under ITS OWN endpoint's
/// scheme: a pty token never satisfies a managed endpoint and the
/// reverse, whatever generation it carries.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TurnTokenScheme {
    prefix: &'static str,
}

/// Every pty endpoint (claude, devin, cursor, tui-stub): the pty adapter
/// mints `pty-<generation>-<uuid>` per submitted message; the generation
/// is a fresh simple uuid per pane `open`.
pub const PTY_TURN_TOKENS: TurnTokenScheme = TurnTokenScheme { prefix: "pty" };

/// Managed Claude (stream-json): the claude adapter mints
/// `claude-<generation>-<uuid>` per turn; the generation is minted per
/// provider-process `open`.
pub const CLAUDE_MANAGED_TURN_TOKENS: TurnTokenScheme = TurnTokenScheme { prefix: "claude" };

/// Managed Pi (`pi --mode rpc`, CAD-322): `pi-<generation>-<uuid>` per
/// turn; the generation is minted per provider-process `open`.
pub const PI_MANAGED_TURN_TOKENS: TurnTokenScheme = TurnTokenScheme { prefix: "pi" };

/// Managed Agy (stream-json): `agy-<generation>-<uuid>` per turn; the
/// generation is minted per provider-process `open`.
pub const AGY_MANAGED_TURN_TOKENS: TurnTokenScheme = TurnTokenScheme { prefix: "agy" };

/// Every scheme an adapter mints turn tokens under.
pub const TURN_TOKEN_SCHEMES: [TurnTokenScheme; 4] = [
    PTY_TURN_TOKENS,
    CLAUDE_MANAGED_TURN_TOKENS,
    PI_MANAGED_TURN_TOKENS,
    AGY_MANAGED_TURN_TOKENS,
];

/// CAD-407: a regex for the generation a turn token is minted under — 32
/// lowercase hex (pty: a simple uuid per pane `open`) or 12 (managed
/// claude: a truncated one).
pub const TURN_TOKEN_GENERATION: &str = "[0-9a-f]{32}|[0-9a-f]{12}";

/// CAD-407: a regex for the shape of every turn token an adapter mints —
/// `<prefix>-<generation>-<nonce>`, the nonce a simple uuid. Capture
/// group 1 is the generation. Export redaction matches exactly this
/// shape, so a value that merely sits under a `turn_id` key is not taken
/// for a token.
pub fn turn_token_pattern() -> String {
    let prefixes: Vec<&str> = TURN_TOKEN_SCHEMES.iter().map(|s| s.prefix).collect();
    format!(
        "(?:{})-({TURN_TOKEN_GENERATION})-[0-9a-f]{{32}}",
        prefixes.join("|")
    )
}

impl TurnTokenScheme {
    /// A fresh token for one turn under `generation`.
    pub fn mint(&self, generation: &str) -> String {
        format!(
            "{}-{generation}-{}",
            self.prefix,
            uuid::Uuid::new_v4().simple()
        )
    }

    /// `token` was minted by this scheme under exactly `generation`.
    /// Fails closed: an empty generation, or one containing the `-`
    /// delimiter (which would let `pty-a-b-…`, minted under `a-b`, pass
    /// for generation `a`), is never current; neither is a token with
    /// no nonce after the generation.
    pub fn is_current(&self, generation: &str, token: &str) -> bool {
        if generation.is_empty() || generation.contains('-') {
            return false;
        }
        token
            .strip_prefix(self.prefix)
            .and_then(|rest| rest.strip_prefix('-'))
            .and_then(|rest| rest.strip_prefix(generation))
            .and_then(|rest| rest.strip_prefix('-'))
            .is_some_and(|nonce| !nonce.is_empty())
    }
}

/// One `(provider, endpoint_kind)` capability descriptor.
#[derive(Debug)]
pub struct EndpointSpec {
    pub provider: &'static str,
    pub endpoint_kind: &'static str,
    /// Human-readable name for listings.
    pub display: &'static str,
    /// False for the mailbox — durable queue, no actor or process.
    pub has_actor: bool,
    pub attach: Attach,
    /// Operator ready-claim gate before pty submission.
    pub ready_gate: bool,
    /// Screen capture/probe exists (pty only).
    pub screen_probe: bool,
    /// Transport fact: does the adapter's turn result complete messages.
    pub reports: Reporting,
    /// Briefing fact: which report instruction the briefing prints. Not
    /// always equal to `reports` — managed-ws workers are humans in a
    /// TUI and are still taught the explicit token flow.
    pub report_hint: Reporting,
    /// How this endpoint's turn tokens prove their generation, judged by
    /// [`turn_token_current`]. `None` — the token carries nothing
    /// cadence can check against the live generation (codex: provider
    /// turn ids; devin cloud: the message id; mailbox; fake) — so no
    /// token is ever accepted as current: fail closed.
    pub turn_token: Option<TurnTokenScheme>,
    /// Provider-initiated JSON-RPC requests reach `agent respond`.
    pub brokers_requests: bool,
    /// `agent resume` / launch `-r` is meaningful for this endpoint.
    pub resumable: bool,
    /// What resume means, for display (`codex resume --remote`, …).
    pub resume_label: &'static str,
    /// Params `agent set` may patch live.
    pub live_settable_params: &'static [&'static str],
    /// Params the launch verbs accept into `params` (validated by the
    /// verb's own flags; this list is the rendered surface).
    pub launch_params: &'static [&'static str],
    /// Label for the native session id in messages ("Codex thread").
    pub session_id_label: &'static str,
    /// Provider-specific `agent respond` rejection — `Some` short-circuits
    /// before the pending-request map is consulted.
    pub respond_rejection: Option<&'static str>,
    /// Capability names this spec contributes to `health.capabilities`.
    pub capabilities: &'static [&'static str],
    /// Keys this spec contributes to `doctor.capabilities`, each gated on
    /// every `probe_bins` binary being present.
    pub doctor_caps: &'static [&'static str],
    /// Provider binaries `doctor` probes: `(program, version-args)`.
    pub probe_bins: &'static [(&'static str, &'static [&'static str])],
    /// Whether a stored native session id may be discarded when a
    /// resume proves it can never come back — the daemon-side gate for
    /// `cadence/session_resume_failed`, paired with the profile's
    /// `session_is_disposable`. True only for cursor chats: cheap
    /// mintable ids with no operator-chosen meaning.
    pub session_disposable: bool,
    /// This pair is the provider's launch-verb endpoint kind
    /// (`cadence codex` → managed-ws, never managed stdio).
    pub launch_default: bool,
    /// Harness/test-double pair: builds through the factory but is not
    /// user-facing — excluded from `spec`'s "(implemented: …)" listings
    /// so its error text matches the factory arms verbatim.
    pub internal: bool,
}

/// The registry. Order is deliberate: capabilities and doctor output
/// render in this order.
pub static SPECS: &[EndpointSpec] = &[
    EndpointSpec {
        provider: "codex",
        endpoint_kind: "managed",
        display: "Codex (managed stdio)",
        has_actor: true,
        attach: Attach::None,
        ready_gate: false,
        screen_probe: false,
        reports: Reporting::TurnResult,
        report_hint: Reporting::Explicit,
        turn_token: None,
        brokers_requests: true,
        resumable: true,
        resume_label: "codex resume --remote",
        live_settable_params: &["stall_secs", "auto_stop", "auto_stop_idle_secs"],
        launch_params: &[
            "model",
            "effort",
            "session",
            "upstream",
            "agents_md",
            "stall_secs",
            "approval_policy",
            "turn_idle_secs",
            "turn_max_secs",
        ],
        session_id_label: "Codex thread",
        respond_rejection: None,
        capabilities: &["managed_codex_stdio", "native_turn_steering"],
        doctor_caps: &["managed_codex_stdio"],
        probe_bins: &[("codex", &["--version"])],
        session_disposable: false,
        launch_default: false,
        internal: false,
    },
    EndpointSpec {
        provider: "codex",
        endpoint_kind: "managed-ws",
        display: "Codex (managed-ws app-server)",
        has_actor: true,
        attach: Attach::ProviderTui("codex"),
        ready_gate: false,
        screen_probe: false,
        reports: Reporting::TurnResult,
        report_hint: Reporting::Explicit,
        turn_token: None,
        brokers_requests: true,
        resumable: true,
        resume_label: "codex resume --remote",
        live_settable_params: &["stall_secs", "auto_stop", "auto_stop_idle_secs"],
        launch_params: &[
            "model",
            "effort",
            "session",
            "upstream",
            "agents_md",
            "stall_secs",
            "approval_policy",
            "turn_idle_secs",
            "turn_max_secs",
        ],
        session_id_label: "Codex thread",
        respond_rejection: None,
        capabilities: &["managed_codex_ws", "native_turn_steering"],
        doctor_caps: &["managed_codex_ws"],
        probe_bins: &[("codex", &["--version"])],
        session_disposable: false,
        launch_default: true,
        internal: false,
    },
    EndpointSpec {
        provider: "claude",
        endpoint_kind: "managed",
        display: "Claude (managed stream-json)",
        has_actor: true,
        attach: Attach::Headless,
        ready_gate: false,
        screen_probe: false,
        reports: Reporting::TurnResult,
        report_hint: Reporting::TurnResult,
        turn_token: Some(CLAUDE_MANAGED_TURN_TOKENS),
        brokers_requests: true,
        resumable: true,
        resume_label: "claude --resume <session>",
        live_settable_params: &["stall_secs", "auto_stop", "auto_stop_idle_secs"],
        launch_params: &[
            "model",
            "effort",
            "permission_mode",
            "allowed_tools",
            "disabled_tools",
            "turn_idle_secs",
            "turn_max_secs",
            "broker_approvals",
            "permission_timeout_secs",
            "session",
            "upstream",
            "agents_md",
            "stall_secs",
        ],
        session_id_label: "Claude session",
        respond_rejection: Some(
            "no request is pending for this managed claude endpoint — \
             permission prompts are brokered only when launched with \
             `--broker-approvals`; otherwise widen permissions by \
             relaunching or rejoining with `--permission-mode <mode>` \
             or `--allow \"<pattern>\"` (or `--bypass`); denials are \
             recorded as permission_denied events on the agent",
        ),
        capabilities: &["managed_claude_stream"],
        doctor_caps: &["managed_claude_stream"],
        probe_bins: &[("claude", &["--version"])],
        session_disposable: false,
        launch_default: true,
        internal: false,
    },
    EndpointSpec {
        provider: "pi",
        endpoint_kind: "managed",
        display: "Pi (managed rpc)",
        has_actor: true,
        attach: Attach::Headless,
        ready_gate: false,
        screen_probe: false,
        reports: Reporting::TurnResult,
        report_hint: Reporting::TurnResult,
        turn_token: Some(PI_MANAGED_TURN_TOKENS),
        // CAD-322 slice 1: extension UI dialogs are auto-cancelled and
        // recorded; nothing routes to `agent respond` yet.
        brokers_requests: false,
        // CAD-544: a pi WORKER keeps a session file under the state dir,
        // so a stopped/idle-stopped worker reopens on the same Pi
        // session. The master alias is the exception — it launches
        // `--no-session` and is rebuilt from the continuity pack
        // (adapter-level split the spec cannot express). The resume
        // hint stays unrendered: the file path is cadence-internal, and
        // a placeholder-less label maps to `None` in `resume_command`.
        resumable: true,
        resume_label: "cadence agent resume <alias> (stored pi session file)",
        live_settable_params: &["stall_secs", "auto_stop", "auto_stop_idle_secs"],
        launch_params: &[
            "model",
            "effort",
            "skills",
            "disabled_tools",
            "turn_idle_secs",
            "turn_max_secs",
            "session",
            "upstream",
            "agents_md",
            "stall_secs",
            "confine",
        ],
        session_id_label: "Pi session",
        respond_rejection: Some(
            "managed pi endpoints broker no requests in slice 1 — extension UI \
             dialogs are auto-cancelled and recorded as pi_ui_request events",
        ),
        capabilities: &["managed_pi_rpc", "native_turn_steering"],
        doctor_caps: &["managed_pi_rpc"],
        probe_bins: &[("pi", &["--version"])],
        // The session file is cadence-owned state: if it is lost or
        // corrupt the daemon may clear the native session and mint
        // fresh — never wedge on a dead id.
        session_disposable: true,
        // CAD-544: `join <pm> pi` resolves the managed endpoint.
        launch_default: true,
        internal: false,
    },
    // CAD-1624: omp is the team's primary harness. It ships the same managed-rpc
    // surface as Pi (`--mode rpc`, `--tools`, `-e`/`--no-extensions`,
    // `--session-dir`, `--thinking`), so it rides the Pi adapter with its own
    // program and inherits the same Settings allowlist gate — never a second,
    // ungated launch path.
    EndpointSpec {
        provider: "omp",
        endpoint_kind: "managed",
        display: "OMP (managed rpc)",
        has_actor: true,
        attach: Attach::Headless,
        ready_gate: false,
        screen_probe: false,
        reports: Reporting::TurnResult,
        report_hint: Reporting::TurnResult,
        turn_token: Some(PI_MANAGED_TURN_TOKENS),
        brokers_requests: false,
        resumable: true,
        resume_label: "cadence agent resume <alias> (stored omp session file)",
        live_settable_params: &["stall_secs", "auto_stop", "auto_stop_idle_secs"],
        launch_params: &[
            "model",
            "effort",
            "skills",
            "disabled_tools",
            "turn_idle_secs",
            "turn_max_secs",
            "session",
            "upstream",
            "agents_md",
            "stall_secs",
            "confine",
        ],
        session_id_label: "OMP session",
        respond_rejection: Some(
            "managed omp endpoints broker no requests — extension UI dialogs are \
             auto-cancelled and recorded as pi_ui_request events",
        ),
        capabilities: &["managed_pi_rpc", "native_turn_steering"],
        doctor_caps: &["managed_pi_rpc"],
        probe_bins: &[("omp", &["--version"])],
        session_disposable: true,
        // The endpoint an explicitly named `join <pm> omp` selects. This is not
        // the installation default provider — `join <pm>` keeps resolving to pi
        // until the operator moves that default deliberately.
        launch_default: true,
        internal: false,
    },
    EndpointSpec {
        provider: "agy",
        endpoint_kind: "managed",
        display: "Agy (managed stream-json)",
        has_actor: true,
        attach: Attach::Headless,
        ready_gate: false,
        screen_probe: false,
        reports: Reporting::TurnResult,
        report_hint: Reporting::TurnResult,
        turn_token: Some(AGY_MANAGED_TURN_TOKENS),
        brokers_requests: false,
        resumable: true,
        resume_label: "agy --resume <session>",
        live_settable_params: &["stall_secs", "auto_stop", "auto_stop_idle_secs"],
        launch_params: &[
            "model",
            "effort",
            "permission_mode",
            "settings",
            "sandbox",
            "turn_idle_secs",
            "turn_max_secs",
            "session",
            "upstream",
            "agents_md",
            "stall_secs",
        ],
        session_id_label: "Agy conversation",
        respond_rejection: Some(
            "managed agy endpoints broker no requests — configure permissions \
             with `--permission-mode <mode>` (auto, accept-edits, plan)",
        ),
        capabilities: &["managed_agy_stream"],
        doctor_caps: &["managed_agy_stream"],
        probe_bins: &[("agy", &["--version"])],
        session_disposable: false,
        launch_default: true,
        internal: false,
    },
    EndpointSpec {
        provider: "claude",
        endpoint_kind: "pty",
        display: "Claude (pty/tmux)",
        has_actor: true,
        attach: Attach::Tmux,
        ready_gate: true,
        screen_probe: true,
        reports: Reporting::Explicit,
        report_hint: Reporting::Explicit,
        turn_token: Some(PTY_TURN_TOKENS),
        brokers_requests: false,
        resumable: true,
        resume_label: "claude --resume <session>",
        live_settable_params: &[
            "auto_ready",
            "stall_secs",
            "silent_end_secs",
            "auto_stop",
            "auto_stop_idle_secs",
            "report_timeout_secs",
            "delivery_watch_secs",
        ],
        launch_params: &[
            "model",
            "effort",
            "permission_mode",
            "bypass",
            "allowed_tools",
            "session",
            "upstream",
            "auto_ready",
            "silent_end_secs",
            "report_timeout_secs",
            "delivery_watch_secs",
            "agents_md",
            "stall_secs",
        ],
        session_id_label: "Claude session",
        respond_rejection: None,
        capabilities: &["pty_claude_tmux", "pty_verified_autoready"],
        doctor_caps: &["pty_claude_tmux"],
        probe_bins: &[("claude", &["--version"]), ("tmux", &["-V"])],
        session_disposable: false,
        launch_default: false,
        internal: false,
    },
    EndpointSpec {
        provider: "devin",
        endpoint_kind: "pty",
        display: "Devin (pty/tmux)",
        has_actor: true,
        attach: Attach::Tmux,
        ready_gate: true,
        screen_probe: true,
        reports: Reporting::Explicit,
        report_hint: Reporting::Explicit,
        turn_token: Some(PTY_TURN_TOKENS),
        brokers_requests: false,
        resumable: true,
        resume_label: "devin -r <slug>",
        live_settable_params: &[
            "auto_ready",
            "stall_secs",
            "silent_end_secs",
            "auto_stop",
            "auto_stop_idle_secs",
            "report_timeout_secs",
            "delivery_watch_secs",
        ],
        launch_params: &[
            "session",
            "upstream",
            "auto_ready",
            "silent_end_secs",
            "report_timeout_secs",
            "delivery_watch_secs",
            "permission_mode",
            "bypass",
            "agents_md",
            "stall_secs",
        ],
        session_id_label: "Devin session",
        respond_rejection: None,
        capabilities: &["pty_devin_tmux", "pty_verified_autoready"],
        doctor_caps: &["pty_devin_tmux"],
        probe_bins: &[("devin", &["--version"]), ("tmux", &["-V"])],
        session_disposable: false,
        launch_default: true,
        internal: false,
    },
    EndpointSpec {
        provider: "devin",
        endpoint_kind: "cloud",
        display: "Devin (cloud)",
        has_actor: true,
        attach: Attach::Headless,
        ready_gate: false,
        screen_probe: false,
        reports: Reporting::TurnResult,
        report_hint: Reporting::TurnResult,
        turn_token: None,
        brokers_requests: true,
        resumable: true,
        resume_label: "wake archived devin session <session>",
        live_settable_params: &["stall_secs"],
        launch_params: &[
            "repos",
            "devin_mode",
            "max_acu_limit",
            "playbook_id",
            "knowledge_ids",
            "secret_ids",
            "platform",
            "tags",
            "bypass_approval",
            "attachment_urls",
            "session",
            "upstream",
            "agents_md",
            "stall_secs",
        ],
        session_id_label: "Devin cloud session",
        respond_rejection: None,
        capabilities: &["devin_cloud"],
        doctor_caps: &["devin_cloud"],
        probe_bins: &[],
        session_disposable: false,
        launch_default: false,
        internal: false,
    },
    EndpointSpec {
        provider: "cursor",
        endpoint_kind: "pty",
        display: "Cursor (pty/tmux)",
        has_actor: true,
        attach: Attach::Tmux,
        ready_gate: true,
        screen_probe: true,
        reports: Reporting::Explicit,
        report_hint: Reporting::Explicit,
        turn_token: Some(PTY_TURN_TOKENS),
        brokers_requests: false,
        resumable: true,
        resume_label: "cursor-agent --resume <session>",
        live_settable_params: &[
            "auto_ready",
            "stall_secs",
            "silent_end_secs",
            "auto_stop",
            "auto_stop_idle_secs",
            "report_timeout_secs",
            "delivery_watch_secs",
        ],
        launch_params: &[
            "model",
            "permission_mode",
            "bypass",
            "session",
            "upstream",
            "auto_ready",
            "silent_end_secs",
            "report_timeout_secs",
            "delivery_watch_secs",
            "agents_md",
            "stall_secs",
        ],
        session_id_label: "Cursor chat",
        respond_rejection: None,
        capabilities: &["pty_cursor_tmux", "pty_verified_autoready"],
        doctor_caps: &["pty_cursor_tmux"],
        probe_bins: &[("cursor-agent", &["--version"]), ("tmux", &["-V"])],
        session_disposable: true,
        launch_default: true,
        internal: false,
    },
    EndpointSpec {
        provider: "tui-stub",
        endpoint_kind: "pty",
        display: "Stub TUI (pty profile double)",
        has_actor: true,
        attach: Attach::Tmux,
        ready_gate: true,
        screen_probe: true,
        reports: Reporting::Explicit,
        report_hint: Reporting::Explicit,
        turn_token: Some(PTY_TURN_TOKENS),
        brokers_requests: false,
        resumable: true,
        resume_label: "stub -r <session>",
        live_settable_params: &[
            "auto_ready",
            "stall_secs",
            "silent_end_secs",
            "auto_stop",
            "auto_stop_idle_secs",
            "report_timeout_secs",
            "delivery_watch_secs",
        ],
        launch_params: &[
            "session",
            "upstream",
            "auto_ready",
            "silent_end_secs",
            "report_timeout_secs",
            "delivery_watch_secs",
            "agents_md",
            "stall_secs",
        ],
        session_id_label: "Stub session",
        respond_rejection: None,
        capabilities: &[],
        doctor_caps: &[],
        probe_bins: &[],
        session_disposable: false,
        launch_default: false,
        internal: true,
    },
    EndpointSpec {
        provider: INBOX,
        endpoint_kind: INBOX,
        display: "Inbox (durable mailbox)",
        has_actor: false,
        attach: Attach::None,
        ready_gate: false,
        screen_probe: false,
        reports: Reporting::Explicit,
        report_hint: Reporting::Explicit,
        turn_token: None,
        brokers_requests: false,
        resumable: false,
        resume_label: "n/a — mailbox",
        live_settable_params: &["inbox_warn_unread", "inbox_warn_idle_secs"],
        launch_params: &[],
        session_id_label: "none",
        respond_rejection: None,
        capabilities: &["inbox_endpoint"],
        doctor_caps: &["native_inbox_endpoint"],
        probe_bins: &[],
        session_disposable: false,
        launch_default: false,
        internal: false,
    },
    EndpointSpec {
        provider: "fake",
        endpoint_kind: "fake",
        display: "Fake (test double)",
        has_actor: true,
        attach: Attach::None,
        ready_gate: false,
        screen_probe: false,
        reports: Reporting::TurnResult,
        report_hint: Reporting::Explicit,
        turn_token: None,
        brokers_requests: true,
        resumable: true,
        resume_label: "in-process double",
        live_settable_params: &["stall_secs", "auto_stop", "auto_stop_idle_secs"],
        launch_params: &["session", "upstream", "agents_md", "stall_secs"],
        session_id_label: "Fake session",
        respond_rejection: None,
        capabilities: &["fake_provider_tests"],
        doctor_caps: &["fake_provider_tests"],
        probe_bins: &[],
        session_disposable: false,
        launch_default: true,
        internal: false,
    },
    // CAD-1673: the cloud sandbox runner seam (see `adapter::sandbox`).
    // AOS-324: registered cloud runner. It has no local actor; dispatch
    // selects it by `endpoint_kind` and starts the remote job. The image
    // and budget are AOS-owned; no launch params are accepted.
    EndpointSpec {
        provider: "sandbox",
        endpoint_kind: "sandbox",
        display: "Cloud sandbox",
        has_actor: false,
        attach: Attach::None,
        ready_gate: false,
        screen_probe: false,
        reports: Reporting::TurnResult,
        report_hint: Reporting::TurnResult,
        turn_token: None,
        brokers_requests: false,
        resumable: false,
        resume_label: "",
        live_settable_params: &[],
        launch_params: &[],
        session_id_label: "Sandbox session",
        respond_rejection: None,
        capabilities: &[],
        doctor_caps: &[],
        probe_bins: &[],
        session_disposable: false,
        launch_default: false,
        internal: false,
    },
    // CAD-1853: the externally connected AgenticOS cloud conversational
    // agent. It owns NO local actor, process or adapter: it is reached only
    // through the published contract and its truthful state is projected
    // from the cloud-agent rows. Declaring it actorless keeps a daemon
    // restart from trying to relaunch an unsupported local adapter (which
    // would fence a healthy remote connection) and keeps every mailbox-only
    // verb from claiming it.
    EndpointSpec {
        provider: "agenticos-cloud",
        endpoint_kind: "cloud",
        display: "AgenticOS cloud agent (Worker/Pi Durable)",
        has_actor: false,
        attach: Attach::None,
        ready_gate: false,
        screen_probe: false,
        reports: Reporting::TurnResult,
        report_hint: Reporting::TurnResult,
        turn_token: None,
        brokers_requests: false,
        resumable: false,
        resume_label: "n/a — remote cloud session",
        live_settable_params: &[],
        launch_params: &[],
        session_id_label: "Remote provider session",
        respond_rejection: Some(
            "a cloud agent has no local approval channel — answer remotely in Threads",
        ),
        capabilities: &["cloud_agent_conversation"],
        doctor_caps: &[],
        probe_bins: &[],
        session_disposable: false,
        launch_default: false,
        internal: false,
    },
];

/// `health.capabilities` entry for daemon-wide model defaults.
pub const MODEL_DEFAULTS_CAPABILITY: &str = "model_defaults";

/// CAD-2215: `health.capabilities` entry naming the opaque job-event cursor
/// protocol. It is an ADVISORY compatibility signal — a client may use it to
/// choose between an opaque continuation and a numeric one, but it is never
/// authorization: every scoped read still re-proves its reader and job, and a
/// missing capability means "unknown", never a downgrade.
pub const JOB_EVENTS_OPAQUE_CAPABILITY: &str = "job_events_opaque_cursors";

/// Advisory support for the signed member-assistant opaque history protocol.
pub const MEMBER_ASSIST_HISTORY_OPAQUE_CAPABILITY: &str = "member_assist_history_opaque_cursors";

/// Advisory support for scoped human-room cursors and receipts.
pub const HUMAN_ROOM_OPAQUE_CAPABILITY: &str = "human_room_opaque_cursors";

/// Daemon-level features reported alongside the per-spec capability
/// names — not properties of any one endpoint.
const DAEMON_FEATURES: &[&str] = &[
    "agent_registry",
    "durable_queue",
    "operator_reconcile",
    "job_lifecycle",
    "revision_bound_verdicts",
    "approval_brokering",
    "result_routing",
    MODEL_DEFAULTS_CAPABILITY,
    // CAD-2215: the opaque job-event cursor protocol (`cursor_format:
    // "opaque-v1"`); advisory compatibility only.
    JOB_EVENTS_OPAQUE_CAPABILITY,
    MEMBER_ASSIST_HISTORY_OPAQUE_CAPABILITY,
    HUMAN_ROOM_OPAQUE_CAPABILITY,
    // CAD-319: durable conversation threads (`thread_read`/`thread_send`).
    "threads",
];

/// Whether this endpoint accepts a launch `model` param. Test doubles
/// and internal profiles are excluded even if a future spec lists one.
pub fn supports_model(provider: &str, kind: &str) -> bool {
    match spec_opt(provider, kind) {
        Some(spec) if !spec.internal && spec.provider != "fake" && provider != "fake" => {
            spec.launch_params.contains(&"model")
        }
        _ => false,
    }
}

/// One provider row for the settings matrix. Ineligible rows stay visible
/// so the operator can see why that provider has no model default.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ModelProviderRow {
    pub id: &'static str,
    pub eligible: bool,
    pub kinds: Vec<&'static str>,
    pub limitation: Option<&'static str>,
}

/// Public providers in registry order. Inbox, fake, and internal
/// profiles are omitted. Devin remains as an ineligible row.
pub fn model_provider_matrix() -> &'static [ModelProviderRow] {
    static ROWS: LazyLock<Vec<ModelProviderRow>> = LazyLock::new(|| {
        let mut rows: Vec<ModelProviderRow> = Vec::new();
        for spec in SPECS {
            if spec.internal || spec.provider == INBOX || spec.provider == "fake" {
                continue;
            }
            let eligible_kind = spec.launch_params.contains(&"model");
            if let Some(row) = rows.iter_mut().find(|row| row.id == spec.provider) {
                if !row.kinds.contains(&spec.endpoint_kind) {
                    row.kinds.push(spec.endpoint_kind);
                }
                if eligible_kind {
                    row.eligible = true;
                    row.limitation = None;
                }
                continue;
            }
            let limitation = if !eligible_kind && spec.provider == "devin" {
                Some(
                    "Devin does not accept a model at launch. Cadence cannot apply a model default to Devin agents.",
                )
            } else if !eligible_kind {
                Some("This provider does not accept a launch model.")
            } else {
                None
            };
            rows.push(ModelProviderRow {
                id: spec.provider,
                eligible: eligible_kind,
                kinds: vec![spec.endpoint_kind],
                limitation,
            });
        }
        rows
    });
    &ROWS
}

/// The `--provider`/`--kind` vocabularies for `agent list` (CAD-437):
/// the distinct non-internal providers and endpoint kinds.
pub fn provider_ids() -> Vec<&'static str> {
    let mut out: Vec<&'static str> = SPECS
        .iter()
        .filter(|s| !s.internal)
        .map(|s| s.provider)
        .collect();
    out.sort_unstable();
    out.dedup();
    out
}

/// Where an endpoint's process actually runs, derived from the pair the
/// caller cannot choose. `Queue` is a durable mailbox with no process.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Placement {
    Local,
    Cloud,
    Queue,
}

impl Placement {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Local => "local",
            Self::Cloud => "cloud",
            Self::Queue => "queue",
        }
    }
}

/// Placement of one registered endpoint. Total by construction: an endpoint
/// kind named `cloud` is hosted (whether or not it owns a local actor), a
/// non-cloud pair without an actor is a queue, everything else runs on the
/// daemon's own host.
pub fn placement(provider: &str, endpoint_kind: &str) -> Placement {
    // A hosted cloud runtime has no local actor by design; naming the kind
    // `cloud` is the truthful placement even when no process runs here.
    if endpoint_kind == "cloud" {
        Placement::Cloud
    } else if !has_actor(provider, endpoint_kind) {
        Placement::Queue
    } else {
        Placement::Local
    }
}

pub fn endpoint_kind_ids() -> Vec<&'static str> {
    let mut out: Vec<&'static str> = SPECS
        .iter()
        .filter(|s| !s.internal)
        .map(|s| s.endpoint_kind)
        .collect();
    out.sort_unstable();
    out.dedup();
    out
}

/// Providers whose settings may store a baseline.
pub fn model_provider_ids() -> Vec<&'static str> {
    model_provider_matrix()
        .iter()
        .filter(|row| row.eligible)
        .map(|row| row.id)
        .collect()
}

/// `health.capabilities`: daemon features plus each spec's contribution,
/// generated from the table — never hand-listed per provider.
pub fn capabilities() -> &'static [&'static str] {
    static CAPS: LazyLock<Vec<&'static str>> = LazyLock::new(|| {
        // A capability several specs share (pty_verified_autoready)
        // lists once — the set is semantic, not per-pair.
        let mut caps: Vec<&'static str> = DAEMON_FEATURES.to_vec();
        for c in SPECS.iter().flat_map(|s| s.capabilities.iter().copied()) {
            if !caps.contains(&c) {
                caps.push(c);
            }
        }
        caps
    });
    &CAPS
}

/// Exact pair lookup. The `fake` endpoint kind is provider-agnostic —
/// it resolves to the test-double spec for any provider, mirroring the
/// factory's `fake` arm.
pub fn spec_opt(provider: &str, kind: &str) -> Option<&'static EndpointSpec> {
    SPECS
        .iter()
        .find(|s| s.provider == provider && s.endpoint_kind == kind)
        .or_else(|| {
            SPECS
                .iter()
                .find(|s| kind == "fake" && s.endpoint_kind == "fake")
        })
}

/// CAD-2239: a reviewer is always a headless process. A `pty` endpoint (a
/// terminal pane) on a non-internal pair is refused for a review role; every
/// other role keeps its pane. The `tui-stub` harness pair is internal and
/// stays buildable.
pub fn refuse_reviewer_pane(provider: &str, kind: &str, role: &str) -> Result<()> {
    if kind != "pty"
        || !super::is_reviewer_role(role)
        || !spec_opt(provider, kind).is_some_and(|s| !s.internal)
    {
        return Ok(());
    }
    Err(Error::rejected(format!(
        "a reviewer does not run in a terminal pane ({provider} pty): use a headless \
         endpoint, `cadence join <pm> claude`, `cadence join <pm> pi` or \
         `cadence join <pm> codex`"
    )))
}

/// Validating lookup used by the factory: unknown pairs are rejected
/// with the supported combinations, reproducing the historical per-kind
/// error text ("No <kind> adapter for provider 'x' (implemented: …)",
/// "Endpoint kind 'x' is not implemented (implemented: …)").
pub fn spec(provider: &str, kind: &str) -> Result<&'static EndpointSpec> {
    if let Some(s) = spec_opt(provider, kind) {
        return Ok(s);
    }
    // Only actor-owning, user-facing kinds are buildable — a mailbox
    // pair is "not implemented" for factory purposes, and internal
    // test doubles are excluded from the supported-combination text,
    // matching the factory arms' literals verbatim.
    let providers: Vec<&str> = SPECS
        .iter()
        .filter(|s| s.has_actor && !s.internal && s.endpoint_kind == kind)
        .map(|s| s.provider)
        .collect();
    if providers.is_empty() {
        let mut kinds: Vec<&str> = Vec::new();
        for s in SPECS.iter().filter(|s| s.has_actor && !s.internal) {
            if !kinds.contains(&s.endpoint_kind) {
                kinds.push(s.endpoint_kind);
            }
        }
        Err(Error::rejected(format!(
            "Endpoint kind '{kind}' is not implemented \
             (implemented: {})",
            kinds.join(", ")
        )))
    } else {
        Err(Error::rejected(format!(
            "No {kind} adapter for provider '{provider}' \
             (implemented: {})",
            providers.join(", ")
        )))
    }
}

/// The provider's launch-verb endpoint kind (`cadence devin` → `pty`,
/// `cadence codex` → `managed-ws`, `join <pm> pi` → `managed`).
/// Providers without a launch verb are rejected with the same text the
/// inline match produced.
pub fn default_kind(provider: &str) -> Result<&'static str> {
    SPECS
        .iter()
        .find(|s| s.provider == provider && s.launch_default)
        .map(|s| s.endpoint_kind)
        .ok_or_else(|| {
            Error::rejected(format!(
                "Unknown provider '{provider}' — expected devin, codex, claude, pi, omp, agy, cursor or fake"
            ))
        })
}

/// Provider is the mailbox provider.
pub fn is_inbox_provider(provider: &str) -> bool {
    provider == INBOX
}

/// Endpoint kind is the mailbox kind.
pub fn is_inbox_kind(kind: &str) -> bool {
    kind == INBOX
}

/// Does this endpoint own an actor/process. Pair lookup first, then
/// kind-level fallback (an unregistered pair like `devin`/`inbox` still
/// answers by kind, matching the old `!= "inbox"` checks exactly);
/// wholly unknown kinds default to `true` — they were never the
/// mailbox.
pub fn has_actor(provider: &str, kind: &str) -> bool {
    spec_opt(provider, kind)
        .or_else(|| SPECS.iter().find(|s| s.endpoint_kind == kind))
        .map(|s| s.has_actor)
        .unwrap_or(true)
}

/// A managed provider process the daemon launches itself (Claude or
/// Codex over stdio/WebSocket) — the endpoints whose process the daemon
/// enrolls for strict build-slot admission (CAD-230). Panes keep their
/// legacy binding; the fake and mailbox kinds own no provider process.
pub fn enrolls_build_slots(provider: &str, kind: &str) -> bool {
    (matches!(provider, "claude" | "codex" | "agy") && matches!(kind, "managed" | "managed-ws"))
        || pi_family_managed(provider, kind)
}

/// The endpoint exposes an attachable surface (tmux pane or provider
/// TUI). Headless and actorless endpoints are not attachable.
pub fn attachable(provider: &str, kind: &str) -> bool {
    matches!(
        spec_opt(provider, kind).map(|s| s.attach),
        Some(Attach::Tmux) | Some(Attach::ProviderTui(_))
    )
}

/// Operator ready-claim gate exists on this endpoint (pty only).
pub fn ready_gate(provider: &str, kind: &str) -> bool {
    spec_opt(provider, kind)
        .map(|s| s.ready_gate)
        .unwrap_or(false)
}

/// Screen probe exists on this endpoint (pty only).
pub fn screen_probe(provider: &str, kind: &str) -> bool {
    spec_opt(provider, kind)
        .map(|s| s.screen_probe)
        .unwrap_or(false)
}

/// The adapter's turn result completes the message (managed/fake), so
/// the report contract is the final `SHA:` trailer — not `message result`.
pub fn reports_turn_result(provider: &str, kind: &str) -> bool {
    spec_opt(provider, kind)
        .map(|s| s.reports == Reporting::TurnResult)
        .unwrap_or(false)
}

/// CAD-162: THE predicate for "is `token` current for generation
/// `generation` of this `(provider, kind)` endpoint". The daemon's
/// `message_report` and the store's adoption checks all call it; none
/// of them knows a token shape. Fails closed: an unknown pair, an
/// endpoint whose tokens carry no checkable generation, or a missing
/// generation (cleared at store open, not yet proven) is never current.
pub fn turn_token_current(
    provider: &str,
    kind: &str,
    generation: Option<&str>,
    token: &str,
) -> bool {
    match (
        spec_opt(provider, kind).and_then(|s| s.turn_token),
        generation,
    ) {
        (Some(scheme), Some(generation)) => scheme.is_current(generation, token),
        _ => false,
    }
}

/// Which report instruction the briefing prints for this endpoint.
pub fn report_hint(provider: &str, kind: &str) -> Reporting {
    spec_opt(provider, kind)
        .map(|s| s.report_hint)
        .unwrap_or(Reporting::Explicit)
}

/// Provider-specific `agent respond` rejection, if any.
pub fn respond_rejection(provider: &str, kind: &str) -> Option<&'static str> {
    spec_opt(provider, kind).and_then(|s| s.respond_rejection)
}

/// The concrete resume command for a stopped agent — the spec's
/// `resume_label` template with the agent's live ids filled in. `None`
/// where the endpoint has no meaningful resume surface (mailbox, test
/// double) or the agent has no native session recorded.
pub fn resume_command(
    provider: &str,
    kind: &str,
    thread_id: &str,
    session_id: &str,
    endpoint: &str,
) -> Option<String> {
    let s = spec_opt(provider, kind)?;
    if !s.resumable || thread_id.is_empty() {
        return None;
    }
    let label = s.resume_label;
    if label.contains("<slug>") {
        Some(label.replace("<slug>", thread_id))
    } else if label.contains("<session>") {
        let session = if session_id.is_empty() {
            thread_id
        } else {
            session_id
        };
        Some(label.replace("<session>", session))
    } else if !endpoint.is_empty() && label.starts_with("codex resume") {
        Some(format!("{label} {endpoint} {thread_id}"))
    } else {
        None
    }
}

impl Attach {
    fn label(&self) -> &'static str {
        match self {
            Attach::None => "none",
            Attach::Headless => "headless",
            Attach::Tmux => "tmux",
            Attach::ProviderTui(_) => "provider_tui",
        }
    }
}

impl EndpointSpec {
    /// Potential support; the live adapter must also verify its runtime guard.
    pub fn supports_native_turn_steering(&self) -> bool {
        self.capabilities.contains(&"native_turn_steering")
    }

    /// The `capabilities` object `agent show`/`agent list` emit.
    pub fn to_json(&self) -> Value {
        json!({
            "provider": self.provider,
            "endpoint_kind": self.endpoint_kind,
            "display": self.display,
            "has_actor": self.has_actor,
            "attach": self.attach.label(),
            "ready_gate": self.ready_gate,
            "screen_probe": self.screen_probe,
            "reports": match self.reports {
                Reporting::Explicit => "explicit",
                Reporting::TurnResult => "turn_result",
            },
            "brokers_requests": self.brokers_requests,
            "native_turn_steering": self.supports_native_turn_steering(),
            "resumable": self.resumable,
            "resume": self.resume_label,
            "live_settable_params": self.live_settable_params,
            "launch_params": self.launch_params,
            "session_id_label": self.session_id_label,
            "internal": self.internal,
        })
    }
}

/// `agent show`/`agent list` helper: the spec's capabilities object, or
/// `null` when the registered pair has no spec.
pub fn capabilities_json(provider: &str, kind: &str) -> Value {
    spec_opt(provider, kind)
        .map(|s| s.to_json())
        .unwrap_or(Value::Null)
}

#[cfg(test)]
mod tests;
