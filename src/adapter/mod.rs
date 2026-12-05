//! Provider adapters behind one small trait.
//!
//! An adapter owns a provider connection (or a test double) for the life of
//! one agent actor. Turn outcomes distinguish `Provider` rejections from
//! `OutcomeUnknown` transport failures; the daemon preserves the latter for
//! review rather than replaying potentially executed work.

pub mod agy;
pub mod claude;
pub mod cloud;
mod role_env;

/// Environment names a spawned worker must not inherit. Devin cloud
/// credentials stay on the daemon.
pub const CLOUD_SECRET_ENV: &[&str] = &[
    "DEVIN_API_KEY",
    "DEVIN_ORG_ID",
    "CADENCE_DEVIN_API_KEY",
    "CADENCE_DEVIN_ORG_ID",
    "CADENCE_DEVIN_API_BASE",
    "CADENCE_DEVIN_POLL_INTERVAL_MS",
    "CADENCE_DEVIN_POLL_BUDGET_MS",
    "CADENCE_DEVIN_RECOVER_BUDGET_MS",
];

/// How a native harness reaches the daemon's agent lookups — lessons
/// (CAD-2662) and its own thread (CAD-2663).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AgentToolRoute {
    /// The `cadence-agent` MCP tools: Codex, whose command sandbox cannot
    /// reach the daemon socket.
    Mcp,
    /// The `cadence` CLI from the agent's own shell.
    Cli,
}

/// The route for `provider`, or `None` for a provider nobody has checked
/// can reach these lookups (hosted, cloud, Devin, Cursor, or one added
/// later). An allowlist, so a new provider is never told to call a lookup
/// its guard refuses.
pub fn agent_tool_route(provider: &str) -> Option<AgentToolRoute> {
    match provider {
        "codex" => Some(AgentToolRoute::Mcp),
        "claude" | "pi" | "omp" | "agy" => Some(AgentToolRoute::Cli),
        _ => None,
    }
}

/// `env -u` arguments that drop [`CLOUD_SECRET_ENV`] before a pane command.
pub fn cloud_secret_env_prefix() -> String {
    CLOUD_SECRET_ENV
        .iter()
        .map(|name| format!("-u {name}"))
        .collect::<Vec<_>>()
        .join(" ")
}

/// Create `dir` (recursive) at mode 0700, tightening an existing one.
pub(super) fn ensure_private_dir(dir: &std::path::Path) -> Result<()> {
    use std::os::unix::fs::{DirBuilderExt, PermissionsExt};
    std::fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(dir)?;
    std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o700))?;
    Ok(())
}

pub(crate) use role_env::{is_reviewer_role, reviewer_auth_env, reviewer_gh_env, RoleEnv};

/// The daemon's own tracker and profile. Every agent it launches must
/// share them, so a sandbox worker's `cadence issue …` reaches the
/// sandbox's tracker, gated (CAD-310). Provider scrubs that drop
/// `CADENCE_*` re-inject exactly these beside the agent's alias and
/// state dir.
pub const DAEMON_CONTEXT_ENV: [&str; 2] = ["CADENCE_PM_DIR", "CADENCE_PROFILE"];

/// [`DAEMON_CONTEXT_ENV`] as this daemon has it; empty values are
/// skipped.
pub fn daemon_context_env(env: &ProviderEnv) -> Vec<(String, String)> {
    DAEMON_CONTEXT_ENV
        .iter()
        .filter_map(|name| {
            env.var(name)
                .filter(|v| !v.is_empty())
                .map(|v| (name.to_string(), v))
        })
        .collect()
}

/// Prepend `dir` ahead of any existing entries in `PATH`, keeping order and
/// avoiding duplicate `dir` entries when already present.
pub fn prepend_bin_dir_to_path(dir: &std::path::Path, existing: Option<&str>) -> String {
    let mut entries = vec![dir.to_path_buf()];
    if let Some(raw) = existing.filter(|v| !v.is_empty()) {
        for part in std::env::split_paths(raw) {
            if part != dir {
                entries.push(part);
            }
        }
    }
    std::env::join_paths(&entries)
        .map(|s| s.to_string_lossy().to_string())
        .unwrap_or_else(|_| match existing.filter(|v| !v.is_empty()) {
            Some(raw) => format!("{}:{raw}", dir.display()),
            None => dir.display().to_string(),
        })
}

/// Prepend the daemon's own executable directory to spawned agents' `PATH` so
/// bare `cadence` invocations resolve to this daemon binary rather than an
/// older copy on the user's login `PATH`.
pub fn daemon_bin_path_env(env: &ProviderEnv) -> Option<(String, String)> {
    let exe = std::env::current_exe().ok()?;
    let dir = exe.parent()?;
    if dir.as_os_str().is_empty() {
        return None;
    }
    let existing = env.var("PATH");
    Some((
        "PATH".to_string(),
        prepend_bin_dir_to_path(dir, existing.as_deref()),
    ))
}
/// CAD-1249: one provider log per agent is capped to this many bytes.
/// Opening a log first keeps only its newest `PROVIDER_LOG_MAX_BYTES`, so
/// a chatty or abandoned provider cannot grow an unbounded file.
pub const PROVIDER_LOG_MAX_BYTES: u64 = 8 * 1024 * 1024;

/// Open an agent's provider log for append, first trimming it to the
/// newest [`PROVIDER_LOG_MAX_BYTES`]. The trim is best-effort: a log is
/// not authoritative state, and a concurrent writer can race the read
/// and truncate; the next open converges.
pub fn open_provider_log(path: &std::path::Path) -> crate::error::Result<std::fs::File> {
    cap_provider_log(path, PROVIDER_LOG_MAX_BYTES)?;
    Ok(std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(path)?)
}

fn cap_provider_log(path: &std::path::Path, max: u64) -> crate::error::Result<()> {
    let Ok(meta) = std::fs::metadata(path) else {
        return Ok(());
    };
    let len = meta.len();
    if len <= max {
        return Ok(());
    }
    use std::io::{Read, Seek, SeekFrom, Write};
    let mut file = std::fs::File::open(path)?;
    file.seek(SeekFrom::Start(len - max))?;
    let mut tail = Vec::with_capacity(max as usize);
    // Byte-bounded even if another process appends between metadata and read.
    file.take(max).read_to_end(&mut tail)?;
    let mut out = std::fs::OpenOptions::new()
        .write(true)
        .truncate(true)
        .open(path)?;
    out.write_all(&tail)?;
    Ok(())
}

pub mod codex;
pub mod fake;
pub mod link;
pub mod pi;
// The protected managed-Pi launch seam is Linux x86_64-only: it compiles the
// installer_bundle constructor and helper_image_trust modules, which exist only
// there. On other targets the whole module is a stub whose
// `protected_prereqs_satisfied` still fails closed — such a build never
// reaches a spawn through the split path.
#[cfg(all(unix, target_os = "linux", target_arch = "x86_64"))]
pub(crate) mod pi_guest;

#[cfg(not(all(unix, target_os = "linux", target_arch = "x86_64")))]
pub(crate) mod pi_guest {
    use crate::error::{Error, Result};
    /// Non-Linux builds fail closed: the protected launch seam does not exist
    /// off Linux, so eligibility is permanently UNKNOWN.
    pub(crate) fn protected_prereqs_satisfied() -> Result<()> {
        Err(Error::rejected(
            "protected managed-Pi launch is Linux-only — openat2/fd-exec \
             unavailable; eligibility UNKNOWN and refused",
        ))
    }
}
pub mod pty;
pub mod registry;
pub mod sandbox;
pub mod stdio;
pub mod ws;

// CAD-1526: the message-window acceptance for the pi turn guard.
use std::collections::BTreeMap;
use std::sync::{Arc, RwLock};

use serde_json::Value;

use crate::error::{Error, Result};
use crate::store::Agent;

/// Every variable that names a provider's launch command. The test
/// harness points all of them at [`REFUSED_COMMAND`] (CAD-968), so a test
/// that forgets a mock fails loudly instead of launching a real,
/// credentialed provider (or a real tmux server holding the suite lock).
/// `tests/provider_commands.rs` fails when a new `CADENCE_*_COMMAND` read
/// appears in `src/` without being listed here or named as a non-provider.
pub const PROVIDER_COMMAND_VARS: [&str; 10] = [
    "CADENCE_AGY_COMMAND",
    "CADENCE_CLAUDE_COMMAND",
    "CADENCE_CLAUDE_TUI_COMMAND",
    "CADENCE_CODEX_COMMAND",
    "CADENCE_CODEX_WS_COMMAND",
    "CADENCE_CODEX_SANDBOX_COMMAND",
    "CADENCE_DEVIN_COMMAND",
    "CADENCE_CURSOR_COMMAND",
    "CADENCE_PI_COMMAND",
    "CADENCE_TMUX_COMMAND",
];

/// A command that exists everywhere and exits non-zero at once.
pub const REFUSED_COMMAND: &str = "false";

/// Per-daemon values for the provider launch variables
/// (`CADENCE_CLAUDE_COMMAND`, `CADENCE_TMUX_COMMAND`, …). A name set
/// here wins; an unset one falls back to the process environment,
/// which stays the operator-facing override. In-process test daemons
/// set their mocks here — the environment is shared by every daemon
/// in the process, so a mock installed there reaches all of them.
#[derive(Clone, Default)]
pub struct ProviderEnv(
    Arc<RwLock<BTreeMap<String, String>>>,
    Option<std::path::PathBuf>,
    Option<crate::platform::deployments::HostedCompanyMaster>,
    Option<Arc<crate::store::Store>>,
);

impl ProviderEnv {
    /// An env whose every provider command is [`REFUSED_COMMAND`]: for
    /// test daemons, where launching a real provider is always a bug.
    pub fn refusing_providers() -> Self {
        let env = Self::default();
        for name in PROVIDER_COMMAND_VARS {
            env.set(name, REFUSED_COMMAND);
        }
        env
    }

    /// Fail-closed seal for an armed test-fixture daemon only —
    /// `Shared::new_leased` invokes it when the test seam is armed: a
    /// fixture that forgot a provider-command mock gets
    /// [`REFUSED_COMMAND`], never a silent fall-through to the
    /// installed CLI. Production daemons never reach it.
    ///
    /// For every [`PROVIDER_COMMAND_VARS`] name:
    /// - an explicit nonempty value set on this env (the supported
    ///   mock-override channel) is preserved;
    /// - a nonempty value inherited from the process environment is
    ///   snapshotted into this env, fixing [`Self::var`]'s resolution
    ///   to the value seen at seal time instead of tracking mutable
    ///   ambient env. [`Self::vars`] then *exposes* the entry — an
    ///   env-local mock still reaches a spawned or restarted daemon
    ///   only through an explicit handoff by the harness that spawns
    ///   it; nothing here adds that transport;
    /// - a blank value (whitespace-only counts), whether set here or
    ///   inherited, is a hard error: adapters treat blank as unset and
    ///   fall through to the installed CLI;
    /// - a name resolving nowhere becomes [`REFUSED_COMMAND`].
    ///
    /// All entries are validated before any is written, so a refused
    /// env is never left half-sealed.
    ///
    /// Limitation: a missing or blank override can no longer fall
    /// through to a real CLI, but an explicit nonempty override — set
    /// on this env or exported to the process — may still name a real
    /// binary. The seam proves the daemon is a fixture, not what a
    /// command points at; this is provider-command fail-closed
    /// behavior, not network isolation.
    pub fn isolate_for_test(&self) -> Result<()> {
        // `.ok()` maps unset and non-UTF-8 alike to `None` → sealed to
        // `false`; neither can reach the real CLI.
        self.isolate_for_test_with(|name| std::env::var(name).ok())
    }

    /// [`Self::isolate_for_test`] with the inherited-environment
    /// lookup injected, so tests exercise every branch without
    /// touching the shared process environment.
    fn isolate_for_test_with(&self, inherited: impl Fn(&str) -> Option<String>) -> Result<()> {
        let mut seal: Vec<(&str, String)> = Vec::new();
        for name in PROVIDER_COMMAND_VARS {
            match self.own(name) {
                Some(own) if own.trim().is_empty() => {
                    return Err(Error::rejected(format!(
                        "test fixture: {name} is set but blank — a blank provider \
                         command override falls through to the installed CLI; set a \
                         mock or leave it unset for {REFUSED_COMMAND}"
                    )));
                }
                Some(_) => {}
                None => match inherited(name) {
                    Some(value) if value.trim().is_empty() => {
                        return Err(Error::rejected(format!(
                            "test fixture: {name} is blank in the process environment \
                             — a blank provider command override falls through to the \
                             installed CLI; set a mock or unset it for {REFUSED_COMMAND}"
                        )));
                    }
                    Some(value) => seal.push((name, value)),
                    None => seal.push((name, REFUSED_COMMAND.to_string())),
                },
            }
        }
        for (name, value) in seal {
            self.set(name, value);
        }
        Ok(())
    }

    /// Resolve and validate an instance's upload workspace before binding
    /// it to provider policy. No caller-selected workspace is accepted.
    #[doc(hidden)]
    pub fn bind_operational_workspace(
        &self,
        tracker: &std::path::Path,
        state_dir: &std::path::Path,
    ) -> Result<(Self, std::path::PathBuf)> {
        let workspace = crate::home::workspace_for_provider_env(tracker, self)?;
        crate::home::validate_workspace_isolated(&workspace, state_dir, self)?;
        Ok((self.with_workspace(workspace.clone()), workspace))
    }

    /// Bind this environment to the daemon's immutable, checked workspace.
    /// The authority is outside the mutable environment map and is inherited
    /// by clones without being exposed through `set`, `remove` or `vars`.
    pub(crate) fn with_workspace(&self, workspace: std::path::PathBuf) -> Self {
        Self(
            Arc::clone(&self.0),
            Some(workspace),
            self.2.clone(),
            self.3.clone(),
        )
    }

    pub(crate) fn workspace(&self) -> Option<&std::path::Path> {
        self.1.as_deref()
    }

    /// Immutable image-owned authority; mutable environment values cannot grant it.
    pub fn with_company_master(
        mut self,
        admission: Option<crate::platform::deployments::HostedCompanyMaster>,
    ) -> Self {
        self.2 = admission;
        self
    }

    pub(crate) fn company_master(&self) -> bool {
        self.2.is_some()
    }

    /// Bind launch policy to the caller's actual workspace store, never an
    /// environment variable a provider or worker can replace.
    pub fn with_settings_store(&self, store: Arc<crate::store::Store>) -> Self {
        Self(
            Arc::clone(&self.0),
            self.1.clone(),
            self.2.clone(),
            Some(store),
        )
    }

    pub(crate) fn settings_store(&self) -> Option<&crate::store::Store> {
        self.3.as_deref()
    }

    pub fn set(&self, name: &str, value: impl Into<String>) {
        self.0
            .write()
            .unwrap()
            .insert(name.to_string(), value.into());
    }

    /// A copy whose own map carries `name = value`. The shared map is never
    /// mutated, so one endpoint's program override (an `omp` agent's
    /// `CADENCE_PI_COMMAND`) cannot reach a `pi` agent in the same daemon.
    pub fn with_var(&self, name: &str, value: impl Into<String>) -> Self {
        let mut vars = self.0.read().unwrap().clone();
        vars.insert(name.to_string(), value.into());
        Self(
            Arc::new(RwLock::new(vars)),
            self.1.clone(),
            self.2.clone(),
            self.3.clone(),
        )
    }

    pub fn remove(&self, name: &str) {
        self.0.write().unwrap().remove(name);
    }

    /// Every value set here — for handing to a daemon this one spawns
    /// as a separate process (`daemon restart`), which sees only env.
    pub fn vars(&self) -> Vec<(String, String)> {
        self.0
            .read()
            .unwrap()
            .iter()
            .map(|(k, v)| (k.clone(), v.clone()))
            .collect()
    }

    /// Value set on this daemon only. Does not consult the process
    /// environment, so a blank override cannot fall through to a real
    /// credential that happens to be exported.
    pub fn own(&self, name: &str) -> Option<String> {
        self.0.read().unwrap().get(name).cloned()
    }

    /// This daemon's value for `name`, else the environment's.
    pub fn var(&self, name: &str) -> Option<String> {
        let own = self.0.read().unwrap().get(name).cloned();
        own.or_else(|| std::env::var(name).ok())
    }
}

/// Native identity returned by a successful `open`.
pub struct Identity {
    pub thread_id: String,
    pub session_id: String,
    pub model: Option<String>,
    /// Provider-confirmed reasoning effort for the opened native thread,
    /// when the endpoint reports one (Codex app-server does).
    pub effort: Option<String>,
    pub pid: u32,
    /// Attachable endpoint (`ws://…`, `tmux://…`) when the kind has one.
    pub endpoint: Option<String>,
    /// Live endpoint generation minted per `open` (pty uses it for
    /// stale-report rejection); `None` where not applicable.
    pub generation: Option<String>,
    /// How the endpoint came up for attachable surfaces: `"adopted"`
    /// when an existing pane was re-attached (same pid and native
    /// session), `"respawned"` when a new pane was launched on the
    /// recorded session. `None` for kinds with no such distinction.
    pub attach: Option<&'static str>,
}

/// A provider-initiated request (approval, user input). `id` is the raw
/// JSON-RPC request id needed to reply.
#[derive(Debug, Clone)]
pub struct ProviderRequest {
    pub id: Value,
    pub method: String,
    pub params: Value,
}

/// Final turn outcome as reported by the provider.
pub struct TurnResult {
    pub turn_id: String,
    /// `completed`, `failed` or `interrupted`.
    pub status: String,
    pub text: String,
    pub stop_reason: Option<String>,
    pub error: Option<String>,
}

/// Native turn-bound input acceptance, not task completion (CAD-1015).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SteerOutcome {
    /// The runtime queued the input for this run. This does not prove application.
    Queued,
    /// The named run cannot accept input; never retry on its successor.
    NotRunning,
}

/// What [`ProviderAdapter::interrupt_turn`] did (CAD-323).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum InterruptOutcome {
    /// The provider's own interrupt reached the running turn; the turn's
    /// result arrives on the wire and finishes the message as usual.
    Delivered,
    /// A terminal with no result wire (pty): the caller's `settle` —
    /// the guarded `interrupted` finish — won while the turn was still
    /// the pane's, and only then were the interrupt keys sent. The
    /// message is already finished.
    Settled,
    /// The named turn is not the one in flight (it already ended) —
    /// nothing was sent.
    NotRunning,
}

/// Outcome of one held-recovery poll.
pub enum SettledPoll {
    /// The remote session reached a terminal outcome for this turn.
    Ready(TurnResult),
    /// Still working, or the poll could not be learned. `transient` is a
    /// 429, 5xx, or transport error; the caller backs off.
    Pending { transient: bool },
}

/// Screen-probe verdict for terminal endpoints: what the pane shows
/// right now, reduced to the facts the gate needs. `reason` names the
/// first condition that makes the pane not-idle (or "idle").
#[derive(Debug, Clone)]
pub struct Probe {
    pub idle: bool,
    pub reason: String,
    /// Text staged in the input line (typed but not submitted).
    pub input_nonempty: bool,
    /// An empty `❭`-style prompt line is visible.
    pub prompt_visible: bool,
    /// A working/spinner marker is on screen.
    pub busy_marker: bool,
    /// A provider approval/permission menu is on screen.
    pub approval_menu: bool,
    /// CAD-520: a folder-trust prompt blocks the TUI — Devin's
    /// directory-trust select (`↓↑ to select`). Also `approval_menu`,
    /// but named distinctly so `open` can report the real blocker
    /// instead of timing out on the session lock.
    pub trust_prompt: bool,
    /// A turn is running but the input box still accepts steering
    /// text — Devin's `Guide Devin while it works` watermark. False
    /// for TUIs whose busy input is inert or unproven.
    pub steerable: bool,
    /// The TUI holds staged input in its own send queue — Devin's
    /// `Press Enter to send queued messages` status. A second Enter
    /// flushes it into the running turn.
    pub queue_pending: bool,
}

impl Probe {
    pub fn to_json(&self) -> Value {
        serde_json::json!({
            "idle": self.idle,
            "reason": self.reason,
            "input_nonempty": self.input_nonempty,
            "prompt_visible": self.prompt_visible,
            "busy_marker": self.busy_marker,
            "approval_menu": self.approval_menu,
            "trust_prompt": self.trust_prompt,
            "steerable": self.steerable,
            "queue_pending": self.queue_pending,
        })
    }
}

/// A turn's client message and, on a protected path, its durable actor take.
/// A caller-supplied message id alone cannot authorize a protected turn.
pub struct TurnMessage<'a> {
    id: &'a str,
    claim: Option<&'a crate::store::NativeTurnClaim>,
}

impl<'a> TurnMessage<'a> {
    pub fn unclaimed(id: &'a str) -> Self {
        Self { id, claim: None }
    }

    pub fn id(&self) -> &str {
        self.id
    }

    #[doc(hidden)]
    pub fn from_actor(id: &'a str, claim: Option<&'a crate::store::NativeTurnClaim>) -> Self {
        Self { id, claim }
    }
}

/// What `agent recover-submit` found and did on the pane (CAD-152).
/// Never carries the draft or the message body — only the check that
/// decided and the probe verdicts around it.
#[derive(Debug, Clone)]
pub enum RecoverSubmit {
    /// A precondition failed; nothing was sent. `check` names it
    /// (`stale_generation`, `endpoint`, `pane_mode`, `approval_menu`,
    /// `busy`, `empty_input`, `draft_unreadable`, `draft_mismatch`,
    /// `ambiguous_wrap`, or a caller-side check raised by `confirm`).
    Refused {
        check: String,
        reason: String,
        probe: Option<Probe>,
    },
    /// One Enter was sent (or its send failed after the checks passed,
    /// `send_error` — it may still have landed). `confirmed` is true
    /// only on positive evidence within the bound — the TUI's prompt
    /// line back and empty on a live pane; false leaves the outcome
    /// visible as unconfirmed — it is never retried.
    Sent {
        before: Probe,
        after: Probe,
        confirmed: bool,
        send_error: Option<String>,
    },
}

/// `agent recover-submit`'s last check before the Enter
/// ([`ProviderAdapter::recover_submit`]): given the probe the Enter is
/// admitted under, `Err((check, reason))` refuses and nothing is sent.
pub type RecoverConfirm<'a> = dyn Fn(&Probe) -> std::result::Result<(), (String, String)> + 'a;

/// Notification sink: `(method, params)` for lifecycle events. Methods
/// prefixed `cadence/` are recorded verbatim as event kinds — the
/// adapter's own bookkeeping channel, not provider traffic.
pub type EventHook = Box<dyn Fn(&str, Value) + Send + Sync>;
/// Request sink: provider-initiated requests needing a user decision.
pub type RequestHook = Box<dyn Fn(ProviderRequest) + Send + Sync>;

/// Callbacks the adapter uses to surface provider traffic.
/// One retained image the provider prompt may see natively.
/// `media_type` is a static MIME the catalog already proved.
pub struct TurnImage {
    pub media_type: &'static str,
    pub bytes: Vec<u8>,
}

pub struct AdapterHooks {
    /// Notification events worth recording (turn lifecycle, message items).
    pub on_event: EventHook,
    /// Provider-initiated requests that need a user decision.
    pub on_request: RequestHook,
}

pub trait ProviderAdapter: Send + Sync {
    /// Open or resume the provider session for `agent`.
    fn open(&self, agent: &Agent) -> Result<Identity>;
    /// Verify a managed provider after its process is enrolled in the
    /// daemon's caller registry, before the actor can dispatch any work.
    /// Most providers need no post-enrollment check.
    fn post_enrollment_ready(&self, _agent: &Agent) -> Result<()> {
        Ok(())
    }
    /// Re-open after a provably clean daemon restart to adopt the
    /// recorded in-flight turn (CAD-89): the endpoint must still be
    /// the one the shutdown recorded — same pane pid, same native
    /// session — and the recorded endpoint generation is reused so
    /// the turn's token stays valid. Managed kinds cannot adopt: a
    /// provider process dies with its daemon, so the default refuses.
    fn open_adopted(
        &self,
        _agent: &Agent,
        _adoption: &crate::store::AdoptEntry,
    ) -> Result<Identity> {
        Err(crate::error::Error::rejected(
            "this endpoint kind cannot adopt turns",
        ))
    }
    /// Run one turn. `on_started` fires once the provider acknowledges a
    /// turn id; after that point a lost connection is `OutcomeUnknown`.
    fn run_turn(
        &self,
        prompt: &str,
        client_message_id: &str,
        on_started: &dyn Fn(&str),
    ) -> Result<TurnResult>;
    /// Native image parts for the next prompt. Empty is a no-op.
    /// Runtimes without a native image prompt refuse before any prompt
    /// is sent. The refusal is pre-write: the message fails and the
    /// endpoint stays up. Bytes are never pasted into the text.
    fn bind_turn_images(&self, images: &[TurnImage]) -> Result<()> {
        if images.is_empty() {
            Ok(())
        } else {
            Err(Error::pre_write(
                "this runtime has no native image prompt, so the attached image was not sent. Use an image-capable Pi session; the selected model was left unchanged.",
            ))
        }
    }
    /// Refuse a visual attachment before a send is accepted when this live
    /// runtime cannot deliver it. The delivery path still re-checks, but a
    /// queued message must not receive a successful receipt for an image the
    /// selected runtime/model provably cannot take. Empty is a no-op.
    fn preflight_turn_images(&self) -> Result<()> {
        Err(Error::rejected(
            "this runtime has no native image prompt, so the image attachment was refused before send. Use an image-capable Pi session; the selected model was left unchanged.",
        ))
    }
    /// CAD-1009: [`Self::run_turn`] for a prompt that may carry a
    /// scoped-turn token `slot` (a unique marker the daemon left after
    /// the App hint). An adapter that mints its turn token inside
    /// `run_turn` (managed Pi and Claude) replaces every occurrence of
    /// the slot with the very token it hands `on_started`, so what the model is shown is
    /// exactly what the redeem gate compares. This default is for
    /// endpoints that cannot redeem: it drops the slot and runs the
    /// turn unchanged.
    fn run_turn_slotted(
        &self,
        prompt: &str,
        slot: Option<&str>,
        message: TurnMessage<'_>,
        on_started: &dyn Fn(&str),
    ) -> Result<TurnResult> {
        let prompt = match slot {
            Some(slot) => without_turn_slot(prompt, slot),
            None => prompt.to_string(),
        };
        self.run_turn(&prompt, message.id(), on_started)
    }
    /// CAD-565: pre-write screening of the stored `body` — distinct
    /// from the check on the paste itself. A pty pane now receives a
    /// bounded notice while the body is pulled, so refusing the body
    /// up front keeps the "never deliver command-shaped or oversized
    /// input to this endpoint" contract the paste check used to imply.
    /// A `pre_write` error fails the message without consuming a claim.
    /// Endpoints with no pane have no screen to protect: default no-op.
    fn check_body(&self, _body: &str) -> Result<()> {
        Ok(())
    }
    /// One poll after a held cloud turn. `Pending` means keep waiting.
    /// `transient` is a 429, 5xx, or transport error. The default never
    /// settles.
    fn poll_settled(&self) -> Result<SettledPoll> {
        Ok(SettledPoll::Pending { transient: false })
    }
    /// Minimum gap between held-recovery polls. Cloud uses its poll interval.
    fn poll_interval(&self) -> std::time::Duration {
        std::time::Duration::from_secs(1)
    }
    /// How long held-recovery may keep polling before it escalates once
    /// and stops. Cloud reads `CADENCE_DEVIN_RECOVER_BUDGET_MS`.
    fn recover_budget(&self) -> std::time::Duration {
        std::time::Duration::from_secs(30 * 60)
    }
    /// Answer a pending provider request (approval/user input).
    fn respond(&self, request_id: &Value, result: Value) -> Result<()>;
    /// Best-effort cancellation of an active turn.
    fn interrupt(&self);
    /// `cadence interrupt` (CAD-323): stop exactly the running turn
    /// `turn_id` with the provider's own interrupt — never a kill. A
    /// turn that is no longer in flight is [`InterruptOutcome::NotRunning`]
    /// and nothing is sent. The default refuses: an endpoint without a
    /// provider-native, non-destructive interrupt (Devin cloud's
    /// `interrupt` terminates the session) must not pretend to have one.
    ///
    /// `settle` is the caller's guarded `interrupted` finish of the
    /// message; `Ok(true)` when it won. Only an endpoint with no result
    /// wire calls it — and then before sending anything, under the lock
    /// that keeps the next turn from starting, so a turn that already
    /// ended is never stopped in its successor's place ([`InterruptOutcome::Settled`]).
    /// Managed endpoints ignore it: their turn result finishes the message.
    fn interrupt_turn(
        &self,
        turn_id: &str,
        settle: &dyn Fn() -> Result<bool>,
    ) -> Result<InterruptOutcome> {
        let _ = (turn_id, settle);
        Err(Error::rejected(
            "this endpoint has no provider-native turn interrupt — \
             `cadence agent stop` ends the endpoint instead",
        ))
    }
    /// Whether this live runtime has a verified exact-turn input guard.
    /// Static provider support alone is not sufficient.
    fn native_turn_steering(&self) -> bool {
        false
    }
    /// Queue guidance only into `turn_id`, never wake/reach a later run.
    /// A host-side active-turn snapshot alone cannot satisfy this contract.
    fn steer_turn(
        &self,
        turn_id: &str,
        text: &str,
        client_message_id: &str,
    ) -> Result<SteerOutcome> {
        let _ = (turn_id, text, client_message_id);
        Err(Error::rejected(
            "this runtime has no verified native exact-turn input guard",
        ))
    }
    /// What `agent stop` does before it waits. Defaults to [`interrupt`].
    /// Devin cloud overrides this: `interrupt` terminates the remote
    /// session, while stop must archive it via [`close`] instead.
    fn release_for_stop(&self) {
        self.interrupt();
    }
    /// Transport is gone; any outstanding turn is ambiguous.
    fn disconnected(&self) -> bool;
    /// Release the provider process/connection and any owned resources.
    fn close(&self);
    /// Release control without killing user-visible resources — used on
    /// daemon shutdown. Defaults to `close`; pty overrides it so an
    /// owned tmux pane survives a controller restart (the operator may
    /// be looking at it) and is revalidated/reattached on next open.
    fn detach(&self) {
        self.close();
    }
    /// Record an operator readiness claim (pty-style gated endpoints
    /// only); `by` names the claimer (the caller's `CADENCE_ALIAS` when
    /// set) for the audit record. Claims stack FIFO — each is consumed
    /// by exactly one send. The claim runs the same screen probe the
    /// verified auto-ready gate uses and refuses a visibly busy pane —
    /// `force` overrides the refusal (recorded on the claim). Returns
    /// the probe verdict the claim was admitted under.
    fn claim_ready(&self, _by: Option<String>, _force: bool) -> Result<Probe> {
        Err(crate::error::Error::rejected(
            "this endpoint kind has no readiness gate",
        ))
    }
    /// Current terminal content for operator inspection (pty only).
    fn capture(&self) -> Result<String> {
        Err(crate::error::Error::rejected(
            "this endpoint kind has no capturable screen",
        ))
    }
    /// Inspect the screen and reduce it to gate facts (pty only).
    fn probe(&self) -> Result<Probe> {
        Err(crate::error::Error::rejected(
            "this endpoint kind has no screen probe",
        ))
    }
    /// Read-only proof that this adapter still owns the same native endpoint
    /// recorded by the store. Memory identity uses this instead of treating
    /// a live pid and metadata row as sufficient ownership.
    fn verify_owned_endpoint(
        &self,
        _expected_pid: u32,
        _expected_generation: &str,
        _expected_native: Option<&str>,
    ) -> Result<()> {
        Err(crate::error::Error::rejected(
            "endpoint kind has no native ownership proof",
        ))
    }
    /// `agent answer`: send one menu-choice keystroke to a pane that
    /// currently probes `approval_menu` (pty only). The adapter
    /// re-probes first and refuses anything that isn't a live menu —
    /// the key can never land in a prompt or a running turn. `choice`
    /// is the option's printed index; the profile's own keymap maps it
    /// to keystrokes. Returns the probe the answer was admitted under
    /// (the menu line rides on `reason`).
    fn answer_approval(&self, _choice: &str) -> Result<Probe> {
        Err(crate::error::Error::rejected(
            "this endpoint kind has no approval-menu channel",
        ))
    }
    /// `agent recover-submit` (CAD-152, pty only): submit a draft that
    /// was pasted but never submitted with exactly one Enter — never a
    /// re-paste. Every precondition is checked in one critical section
    /// with the keystroke: the live endpoint `generation`, a live owned
    /// pane in no tmux mode, no approval menu, no busy marker, a
    /// non-empty input line, and a visible draft equal to `body` once
    /// wrapping is normalised. `confirm` runs last, just before the
    /// Enter, with the probe the Enter is admitted under, so the caller
    /// can re-check its own state and durably reserve the action inside
    /// the same section; its `Err` is a refusal named `(check, reason)`
    /// and nothing is sent. `Err` from this method is a transport
    /// failure before any key.
    fn recover_submit(
        &self,
        _generation: &str,
        _body: &str,
        _confirm: &RecoverConfirm,
    ) -> Result<RecoverSubmit> {
        Err(crate::error::Error::rejected(
            "this endpoint kind has no staged-draft submit (pty only)",
        ))
    }
    /// One bounded liveness sample for the stall watch: the activity
    /// hash and the probe verdict from a single screen capture (pty
    /// only). A menu or an idle frame both carry information a plain
    /// hash cannot — the hash alone cannot tell "ended at the prompt"
    /// from "busy churning".
    fn sample_screen(&self) -> Result<(String, Probe)> {
        Err(crate::error::Error::rejected(
            "this endpoint kind has no screen sample",
        ))
    }
    /// A merged params patch landed in the store — live adapters that
    /// cache endpoint options (pty's `auto_ready`) refresh here. Stored
    /// params remain authoritative for the next `open` regardless.
    fn update_params(&self, _params: &Value) {}
    /// The actor is about to run one turn. `ok` is true only for a
    /// routed notice (`worker_result`, `worker_notice`, `job_event`):
    /// the pty gate may then paste into an idle pane with no operator
    /// claim. Cleared when the turn returns so a later user message
    /// cannot inherit it. No-op except on the pty adapter — the flag
    /// is not encoded in the message body.
    fn set_unclaimed_ok(&self, _ok: bool) {}
    /// The actor is about to run one `nudge` turn: the pty gate may
    /// admit the paste into a *busy* pane whose input box still takes
    /// steering text (`probe.steerable`). Cleared with the turn, like
    /// `unclaimed_ok`. No-op except on the pty adapter.
    fn set_steer_ok(&self, _ok: bool) {}
    /// External proof of life: a brokered permission request is open
    /// and waiting on a human — the provider is silent by design, so
    /// activity-based liveness must count the wait or the turn fences
    /// `unknown` while the operator thinks. No-op where liveness isn't
    /// activity-derived (pty watches its pane instead).
    fn note_activity(&self) {}
    /// The adapter's own last-observed provider activity, when it keeps
    /// a raw clock (managed transcripts stamp every notification).
    /// `None` means the daemon's event clock is the activity source —
    /// pty agents are additionally sampled by screen hash.
    fn activity_at(&self) -> Option<std::time::Instant> {
        None
    }
    /// Provider-owned allowance telemetry captured during `open`, when this
    /// adapter has a bounded source for it. The returned object is an
    /// adapter snapshot only; the store binds provider, assignee, thread,
    /// and timestamps before exposing it as `agent.quota`.
    fn quota_snapshot(&self) -> Option<Value> {
        None
    }
    /// The provider-session verbs this endpoint answers for the daemon's
    /// operator-level `master_command` allowlist (CAD-551): `state`,
    /// `stats`, `models`, `levels` are reads; `model`, `effort`,
    /// `compact`, `new` change the session; `stop` declares the running
    /// turn interruptible by [`interrupt_turn`]. The daemon refuses any
    /// verb the declaration does not list before the adapter sees it.
    /// The default advertises none.
    fn session_commands(&self) -> &'static [&'static str] {
        &[]
    }
    /// Run one declared [`session_commands`] verb. `command` is the
    /// allowlisted name; `arg` is the optional operand (`model` takes a
    /// `provider/id` or bare id, `effort` a thinking level). This is a
    /// mapping onto the provider's own RPCs — never a raw command
    /// passthrough — so the daemon's allowlist stays the only verb set.
    fn session_command(&self, command: &str, _arg: Option<&str>) -> Result<Value> {
        Err(Error::rejected(format!(
            "the '{command}' command is not supported by this provider"
        )))
    }
    /// CAD-1076: `result` failed because the provider refused the
    /// session's history before doing any work. When the endpoint can
    /// start a fresh provider session it does so and answers `true`:
    /// the daemon then retries that turn once with a continuity pack.
    /// Single use per turn; the default never resets.
    fn reset_rejected_session(&self, _result: &TurnResult) -> Result<bool> {
        Ok(false)
    }
    /// CAD-1098 Gate 1: the tool profile the NEXT `open` launches with
    /// (the master only; others ignore it). Set by the daemon from the
    /// conversation row before every open, so rules never carry over from
    /// the previous session.
    fn set_session_profile(&self, _profile: crate::master::Profile) {}
    /// The profile the last/next `open` uses — for the live-switch check.
    fn session_profile(&self) -> crate::master::Profile {
        crate::master::Profile::Home
    }
}

/// CAD-1009: the opener and closer of the scoped-turn block the daemon
/// writes into a scoped App prompt (`master::scoped_verb_reference`),
/// with the one-use `slot` standing where the turn token goes.
const TURN_BLOCK_OPEN: &str = "[Scoped chat turn";
const TURN_BLOCK_CLOSE: &str = "[end scoped chat turn]";

/// CAD-1009: `prompt` with every occurrence of `slot` replaced by
/// `token`. The block around the slot (message id, install/context,
/// verb reference) is daemon-written; the slot is a random per-turn
/// value the daemon never stores, so only daemon-placed text can
/// match and the model sees exactly the token the redeem gate compares.
pub fn with_turn_token(prompt: &str, slot: Option<&str>, token: &str) -> String {
    match slot {
        Some(slot) => prompt.replace(slot, token),
        None => prompt.to_string(),
    }
}

/// CAD-1009: `prompt` without its scoped block — the endpoint cannot
/// redeem, so the turn carries the hint only. A bare slot line (no
/// block) is dropped too.
fn without_turn_slot(prompt: &str, slot: &str) -> String {
    let Some(at) = prompt.find(slot) else {
        return prompt.to_string();
    };
    let start = prompt[..at]
        .rfind(&format!("\n{TURN_BLOCK_OPEN}"))
        .map(|i| i + 1)
        .or_else(|| prompt[..at].rfind('\n').map(|i| i + 1))
        .unwrap_or(0);
    let end = prompt[at..]
        .find(TURN_BLOCK_CLOSE)
        .map(|i| at + i + TURN_BLOCK_CLOSE.len())
        .or_else(|| prompt[at..].find('\n').map(|i| at + i))
        .unwrap_or(prompt.len());
    let end = prompt[end..].strip_prefix('\n').map_or(end, |_| end + 1);
    format!("{}{}", &prompt[..start], &prompt[end..])
}

/// Build the adapter for an agent's `provider`/`endpoint_kind`.
/// `endpoint_kind == "fake"` selects the in-process test double.
/// `log_path` receives provider stderr for managed adapters.
pub fn build(
    agent: &Agent,
    hooks: AdapterHooks,
    log_path: &std::path::Path,
    env: &ProviderEnv,
    agent_uid: Option<u32>,
) -> Result<Box<dyn ProviderAdapter>> {
    // The registry is consulted for pair validation only — its
    // rejections carry the same per-kind text the match arms below
    // produced inline. `fake` resolves for any provider via the
    // registry's provider-agnostic lookup, so no bypass is needed here.
    registry::spec(&agent.provider, &agent.endpoint_kind)?;
    // CAD-2239: a reviewer is headless. Every open path (launch, resume,
    // relaunch, restore, restart) builds here, so a stored reviewer pane row
    // is refused too.
    registry::refuse_reviewer_pane(&agent.provider, &agent.endpoint_kind, &agent.role)?;
    // Only the PTY layer and the managed-Pi seam consume the fixed agent-UID
    // launch context; every other provider/endpoint refuses a split launch
    // here rather than silently executing as the protected operator. The
    // managed-Pi constructor is reached only to fail closed inside `open`
    // (the external protected prerequisites are unavailable → Err UNKNOWN).
    require_split_launch_path(agent_uid, &agent.provider, &agent.endpoint_kind)?;
    match agent.endpoint_kind.as_str() {
        "managed" => match agent.provider.as_str() {
            "codex" => Ok(Box::new(codex::CodexAdapter::new(hooks, log_path, env))),
            "claude" => Ok(Box::new(claude::ClaudeAdapter::new(hooks, log_path, env))),
            "agy" => Ok(Box::new(agy::AgyAdapter::new(hooks, log_path, env))),
            "pi" => Ok(Box::new(pi::PiAdapter::new(
                hooks, log_path, env, agent_uid,
            ))),
            // CAD-1624: omp is pi-compatible on every flag the adapter uses, so
            // it is the same adapter with its own program — and therefore the
            // same Settings allowlist gate (`PiAdapter::open`), not a bypass.
            // Only a default program is replaced: a fixture's sealed command
            // (`refusing_providers`/`isolate_for_test`) or an operator's
            // explicit command must win, or a test daemon would spawn the real
            // binary.
            "omp" => {
                let env = provider_env_for("omp", env);
                Ok(Box::new(pi::PiAdapter::new(
                    hooks, log_path, &env, agent_uid,
                )))
            }
            other => Err(crate::error::Error::rejected(format!(
                "No managed adapter for provider '{other}' (implemented: codex, claude, pi, omp, agy)"
            ))),
        },
        "managed-ws" => match agent.provider.as_str() {
            "codex" => Ok(Box::new(codex::CodexAdapter::new_ws(hooks, log_path, env))),
            other => Err(crate::error::Error::rejected(format!(
                "No managed-ws adapter for provider '{other}' (implemented: codex)"
            ))),
        },
        "cloud" => match agent.provider.as_str() {
            "devin" => Ok(Box::new(cloud::DevinCloudAdapter::new(hooks, env))),
            other => Err(crate::error::Error::rejected(format!(
                "No cloud adapter for provider '{other}' (implemented: devin)"
            ))),
        },
        "pty" => match agent.provider.as_str() {
            "devin" => Ok(Box::new(pty::PtyAdapter::new(
                hooks,
                log_path,
                agent,
                env,
                agent_uid,
                // The stored permission mode rides the profile so the
                // same argv is replayed on every open — fresh launch
                // and `-r` resume alike.
                pty::DevinProfile::new(env)?.with_permission_mode(agent.params.as_ref().and_then(
                    |p| {
                        p.get("permission_mode")
                            .and_then(Value::as_str)
                            .map(str::to_string)
                    },
                )),
            )?)),
            "claude" => Ok(Box::new(pty::PtyAdapter::new(
                hooks,
                log_path,
                agent,
                env,
                agent_uid,
                pty::ClaudeProfile::new(agent, env)?,
            )?)),
            "cursor" => Ok(Box::new(pty::PtyAdapter::new(
                hooks,
                log_path,
                agent,
                env,
                agent_uid,
                pty::CursorProfile::new(agent, env)?,
            )?)),
            // Harness double: proves the adapter is profile-driven.
            "tui-stub" => Ok(Box::new(pty::PtyAdapter::new(
                hooks,
                log_path,
                agent,
                env,
                agent_uid,
                pty::StubProfile::new(env)?,
            )?)),
            other => Err(crate::error::Error::rejected(format!(
                "No pty adapter for provider '{other}' (implemented: devin, claude, cursor)"
            ))),
        },
        "fake" => Ok(Box::new(fake::FakeAdapter::new(hooks))),
        other => Err(crate::error::Error::rejected(format!(
            "Endpoint kind '{other}' is not implemented \
             (implemented: managed, managed-ws, pty, cloud, fake)"
        ))),
    }
}

/// The environment an endpoint actually launches with. The omp arm runs the
/// Pi adapter on its own program: an absent, blank or default-`pi` command is
/// replaced on a copy (never the shared map), and every other command —
/// including a fixture's sealed one — is preserved. Display code that
/// recomputes launch policy (confinement) must use this, or it reports the
/// wrong program's grants.
pub fn provider_env_for(provider: &str, env: &ProviderEnv) -> ProviderEnv {
    if provider != "omp" {
        return env.clone();
    }
    match env.var("CADENCE_PI_COMMAND") {
        Some(value) if !value.trim().is_empty() && value.trim() != "pi" => env.clone(),
        _ => env.with_var("CADENCE_PI_COMMAND", "omp"),
    }
}

fn require_split_launch_path(
    agent_uid: Option<u32>,
    provider: &str,
    endpoint_kind: &str,
) -> Result<()> {
    if agent_uid.is_none() {
        return Ok(());
    }
    // `pty` and `fake` carry their own split proofs. A `managed` row of the
    // Pi family (pi, omp) is the single managed seam under construction
    // (CAD-1012) — it constructs so `open` can reach the fail-closed
    // protected-prereq gate, never to launch.
    let allowed = matches!(endpoint_kind, "pty" | "fake")
        || crate::adapter::registry::pi_family_managed(provider, endpoint_kind);
    if !allowed {
        return Err(crate::error::Error::rejected(
            "This endpoint does not implement protected agent-UID launch; refusing operator-UID fallback",
        ));
    }
    Ok(())
}

#[cfg(test)]
mod split_launch_tests {
    use super::{build, require_split_launch_path, AdapterHooks, ProviderEnv};
    use crate::store::Agent;
    #[test]
    fn actual_adapter_entrypoint_refuses_every_uncovered_provider_and_master() {
        // A managed Pi-family row is the one constructed seam — it is
        // covered separately below: build succeeds so `open` can reach the
        // fail-closed protected-prereq gate, but no launch can occur. Every
        // other provider/endpoint still refuses at construction.
        for (provider, endpoint) in [
            ("agy", "managed"),
            ("claude", "managed"),
            ("codex", "managed"),
            ("codex", "managed-ws"),
            ("devin", "cloud"),
        ] {
            for alias in ["master", "fixture-worker"] {
                let agent = Agent {
                    alias: alias.into(),
                    uid: format!("agt-{alias}"),
                    provider: provider.into(),
                    endpoint_kind: endpoint.into(),
                    role: if alias == "master" {
                        "master"
                    } else {
                        "worker"
                    }
                    .into(),
                    team_role: None,
                    cwd: "/tmp".into(),
                    sandbox: "".into(),
                    instructions: None,
                    thread_id: None,
                    session_id: None,
                    model: None,
                    effort: None,
                    pid: None,
                    pid_start: None,
                    endpoint: None,
                    params: None,
                    model_selection: None,
                    quota: None,
                    generation: None,
                    state: "registered".into(),
                    enabled: true,
                    gc_keep: false,
                    archived_at: None,
                    archived_by: None,
                    archive_reason: None,
                    lifecycle_rev: 0,
                    error: None,
                    created: 0.0,
                    updated: 0.0,
                };
                let hooks = AdapterHooks {
                    on_event: Box::new(|_, _| panic!("unsupported provider emitted traffic")),
                    on_request: Box::new(|_| panic!("unsupported provider requested authority")),
                };
                let result = build(
                    &agent,
                    hooks,
                    std::path::Path::new("/nonexistent/fixture.log"),
                    &ProviderEnv::refusing_providers(),
                    Some(21001),
                );
                let Err(error) = result else {
                    panic!("{provider}/{endpoint}/{alias} constructed");
                };
                assert!(
                    error.to_string().contains("protected agent-UID launch"),
                    "{error}"
                );
            }
        }
    }
    /// A managed Pi-family row constructs under split so `open` reaches the
    /// protected gate — but `open` itself must fail closed on the
    /// unavailable external prerequisites. Construction is not launch
    /// authority.
    #[test]
    fn managed_pi_family_constructs_but_open_fails_closed_on_prereqs() {
        for provider in ["pi", "omp"] {
            let agent = Agent {
                alias: "fixture-worker".into(),
                uid: "agt-fixture-worker".into(),
                provider: provider.into(),
                endpoint_kind: "managed".into(),
                role: "worker".into(),
                team_role: None,
                cwd: "/tmp".into(),
                sandbox: "".into(),
                instructions: None,
                thread_id: None,
                session_id: None,
                model: None,
                effort: None,
                pid: None,
                pid_start: None,
                endpoint: None,
                params: Some(serde_json::json!({"model":"devin/swe-2-high"})),
                model_selection: None,
                quota: None,
                generation: None,
                state: "registered".into(),
                enabled: true,
                gc_keep: false,
                archived_at: None,
                archived_by: None,
                archive_reason: None,
                lifecycle_rev: 0,
                error: None,
                created: 0.0,
                updated: 0.0,
            };
            let hooks = AdapterHooks {
                on_event: Box::new(|_, _| {}),
                on_request: Box::new(|_| {}),
            };
            // Bind a real settings store so open() reaches the protected
            // prerequisite gate instead of refusing on an unbound adapter.
            let dir = tempfile::tempdir().unwrap();
            let tracker = dir.path().join("pm");
            crate::issue::Pm::init(&tracker).unwrap();
            let store = std::sync::Arc::new(
                crate::store::Store::open(&dir.path().join("cadence.sqlite3")).unwrap(),
            );
            let mut settings = store.import_legacy_settings(&tracker).unwrap();
            settings.doc.pi = Some(
                serde_json::from_value(serde_json::json!({
                    "models": { "allow": ["devin/swe-2-high"] }
                }))
                .unwrap(),
            );
            store
                .save_settings(settings.revision, settings.doc, "cad-1159-fixture")
                .unwrap();
            let env = ProviderEnv::refusing_providers().with_settings_store(store);
            env.set("CADENCE_PM_DIR", tracker.to_str().unwrap());
            let adapter = build(
                &agent,
                hooks,
                std::path::Path::new("/nonexistent/fixture.log"),
                &env,
                Some(21001),
            )
            .unwrap_or_else(|e| panic!("managed/{provider} constructs under split: {e}"));
            // open() must fail closed — the protected prerequisites are absent.
            let e = match adapter.open(&agent) {
                Err(e) => e,
                Ok(_) => panic!("{provider}: open succeeded with the prerequisites unavailable"),
            };
            // x86_64-linux reaches the fixed-supervisor gate; every other
            // target stops at the unsupported-target stub. Both are
            // fail-closed, and each asserts its own exact refusal rather than
            // accepting any earlier error.
            #[cfg(all(unix, target_os = "linux", target_arch = "x86_64"))]
            assert!(
                e.to_string()
                    .contains("protected managed-Pi prerequisites unavailable"),
                "{provider}: {e}"
            );
            #[cfg(not(all(unix, target_os = "linux", target_arch = "x86_64")))]
            assert!(
                e.to_string()
                    .contains("protected managed-Pi launch is Linux-only"),
                "{provider}: {e}"
            );
        }
    }
    #[test]
    fn split_managed_and_remote_paths_refuse_before_constructors() {
        // The managed Pi family constructs; every other managed/remote
        // path refuses.
        for provider in ["pi", "omp"] {
            assert!(
                require_split_launch_path(Some(21001), provider, "managed").is_ok(),
                "{provider}/managed"
            );
        }
        for (provider, endpoint) in [
            ("agy", "managed"),
            ("claude", "managed"),
            ("codex", "managed"),
            ("codex", "managed-ws"),
            ("devin", "cloud"),
            ("pi", "managed-ws"),
            ("pi", "cloud"),
            ("pi", "unknown"),
            ("omp", "managed-ws"),
            ("omp", "cloud"),
            ("omp", "unknown"),
        ] {
            assert!(
                require_split_launch_path(Some(21001), provider, endpoint).is_err(),
                "{provider}/{endpoint}"
            );
            assert!(require_split_launch_path(None, provider, endpoint).is_ok());
        }
    }
    #[test]
    fn pty_retains_its_own_profile_gate_and_fake_is_not_production_coverage() {
        assert!(require_split_launch_path(Some(21001), "devin", "pty").is_ok());
        assert!(require_split_launch_path(Some(21001), "claude", "pty").is_ok());
        assert!(require_split_launch_path(Some(21001), "pi", "fake").is_ok());
    }
}

#[cfg(test)]
mod tests {
    /// CAD-1624: omp rides the Pi adapter with its own program. The override
    /// must stay on the copy — a shared map would silently launch every pi
    /// agent as omp, and vice versa.
    #[test]
    fn with_var_does_not_mutate_the_shared_env() {
        let env = ProviderEnv::default();
        env.set("CADENCE_PI_COMMAND", "pi");
        let omp = env.with_var("CADENCE_PI_COMMAND", "omp");
        assert_eq!(env.var("CADENCE_PI_COMMAND").as_deref(), Some("pi"));
        assert_eq!(omp.var("CADENCE_PI_COMMAND").as_deref(), Some("omp"));
    }

    /// CAD-1624/CAD-1633: the omp endpoint runs its own program only when
    /// the configured command is absent, blank or the bare default `pi`;
    /// any explicit command (operator or sealed fixture) wins, and the
    /// shared map is never mutated. Display code recomputing launch policy
    /// uses the same rule.
    #[test]
    fn provider_env_keeps_explicit_commands_and_defaults_omp() {
        let absent = ProviderEnv::default();
        assert_eq!(
            provider_env_for("omp", &absent)
                .var("CADENCE_PI_COMMAND")
                .as_deref(),
            Some("omp")
        );
        for default in ["", "   ", "pi", " pi "] {
            let env = ProviderEnv::default();
            env.set("CADENCE_PI_COMMAND", default);
            assert_eq!(
                provider_env_for("omp", &env)
                    .var("CADENCE_PI_COMMAND")
                    .as_deref(),
                Some("omp"),
                "{default:?}"
            );
            assert_eq!(
                env.var("CADENCE_PI_COMMAND").as_deref(),
                Some(default),
                "shared env mutated for {default:?}"
            );
        }
        for explicit in ["/bin/false", "/opt/omp/bin/omp --flag"] {
            let env = ProviderEnv::default();
            env.set("CADENCE_PI_COMMAND", explicit);
            assert_eq!(
                provider_env_for("omp", &env)
                    .var("CADENCE_PI_COMMAND")
                    .as_deref(),
                Some(explicit)
            );
        }
        let env = ProviderEnv::default();
        env.set("CADENCE_PI_COMMAND", "pi");
        assert_eq!(
            provider_env_for("pi", &env)
                .var("CADENCE_PI_COMMAND")
                .as_deref(),
            Some("pi")
        );
    }

    /// CAD-1009: the slot stands for the token wherever the daemon's
    /// block puts it (many places), all filled with the one token; and
    /// an endpoint that cannot redeem loses the whole block, not just
    /// the first slot.
    #[test]
    fn turn_slot_fills_every_token_position_or_drops_the_block() {
        let slot = "<<cadence-turn-slot:abc>>";
        let block = crate::master::scoped_verb_reference(
            "i",
            "c",
            "m1",
            slot,
            std::path::Path::new("/t"),
            &crate::app_assistant::Declared {
                actions: ["segments.save".to_string()].into(),
                ..Default::default()
            },
        )
        .unwrap();
        let prompt = format!("[App context]\n{block}\n\nhello");
        assert!(prompt.matches(slot).count() >= 2);
        let filled = with_turn_token(&prompt, Some(slot), "pi-1-ff");
        assert!(!filled.contains(slot));
        assert!(filled.matches("pi-1-ff").count() >= 2);
        assert_eq!(with_turn_token("x", None, "t"), "x");
        let dropped = without_turn_slot(&prompt, slot);
        assert_eq!(dropped, "[App context]\n\nhello");
    }

    use std::process::Command;

    use super::*;

    fn assert_child_lacks_secrets(command: &mut Command) {
        let output = command.output().expect("spawn env");
        let text = String::from_utf8_lossy(&output.stdout);
        assert!(
            !text.contains("cog_test_secret_value"),
            "spawned env contained a devin cloud secret:\n{text}"
        );
        for name in CLOUD_SECRET_ENV {
            assert!(
                !text
                    .lines()
                    .any(|line| line.starts_with(&format!("{name}="))),
                "{name} leaked into a spawned worker:\n{text}"
            );
        }
    }

    #[test]
    fn spawned_worker_env_drops_devin_cloud_secrets() {
        let mut pane = Command::new("env");
        for name in CLOUD_SECRET_ENV {
            pane.env(name, "cog_test_secret_value");
        }
        pane.args(cloud_secret_env_prefix().split_whitespace());
        assert_child_lacks_secrets(&mut pane);

        let claude = claude::claude_env_scrub();
        let mut managed = Command::new("env");
        for name in CLOUD_SECRET_ENV {
            assert!(claude.removes_name(name), "claude scrub missed {name}");
            managed.env(name, "cog_test_secret_value");
            managed.env_remove(name);
        }
        assert_child_lacks_secrets(&mut managed);

        let agy = agy::agy_env_scrub();
        for name in CLOUD_SECRET_ENV {
            assert!(agy.removes_name(name), "agy scrub missed {name}");
        }

        let codex = codex::scrub_names();
        let mut app = Command::new("env");
        for name in CLOUD_SECRET_ENV {
            assert!(codex.contains(name), "codex scrub missed {name}");
            app.env(name, "cog_test_secret_value");
            app.env_remove(name);
        }
        assert_child_lacks_secrets(&mut app);
    }

    /// `isolate_for_test` — the armed-fixture seal `Shared::new_leased`
    /// invokes. Pure `ProviderEnv` cases only: every scenario is armed
    /// through the env's own entries and a synthetic inherited lookup,
    /// never by reading or mutating the shared process environment.
    mod isolate_for_test {
        use super::*;

        /// Lookup table → the injected `inherited` closure.
        fn inherits<'a>(table: &'a [(&'a str, &'a str)]) -> impl Fn(&str) -> Option<String> + 'a {
            move |name| {
                table
                    .iter()
                    .find(|(n, _)| *n == name)
                    .map(|(_, v)| v.to_string())
            }
        }

        /// A fixture that mocked nothing: every provider command
        /// resolves to `false`, held on this env so `var()` answers
        /// `REFUSED_COMMAND` without consulting ambient env.
        #[test]
        fn missing_commands_seal_to_refused() {
            let env = ProviderEnv::default();
            env.isolate_for_test_with(|_| None).unwrap();
            for name in PROVIDER_COMMAND_VARS {
                assert_eq!(env.own(name).as_deref(), Some(REFUSED_COMMAND), "{name}");
            }
        }

        /// A blank override — the value adapters silently fall past to
        /// the real CLI — must refuse, whether it sits on the env or
        /// arrives inherited.
        #[test]
        fn blank_overrides_refuse() {
            let env = ProviderEnv::default();
            env.set("CADENCE_CLAUDE_COMMAND", "");
            let err = env.isolate_for_test_with(|_| None).unwrap_err().to_string();
            assert!(err.contains("CADENCE_CLAUDE_COMMAND"), "{err}");

            let env = ProviderEnv::default();
            env.set("CADENCE_TMUX_COMMAND", "   ");
            assert!(env.isolate_for_test_with(|_| None).is_err());

            let env = ProviderEnv::default();
            let err = env
                .isolate_for_test_with(inherits(&[("CADENCE_TMUX_COMMAND", "\t")]))
                .unwrap_err()
                .to_string();
            assert!(err.contains("CADENCE_TMUX_COMMAND"), "{err}");
        }

        /// The supported mock channel, both forms: an explicit fake
        /// command set on the env survives verbatim, and a nonempty
        /// inherited fake is snapshotted into the env — `var()`
        /// resolves it from this env's own entries (visible via
        /// `vars()`), not from ambient env.
        #[test]
        fn explicit_and_inherited_fakes_are_preserved() {
            let env = ProviderEnv::default();
            env.set("CADENCE_CLAUDE_COMMAND", "python3 /fixtures/fake-claude.py");
            env.isolate_for_test_with(inherits(&[("CADENCE_TMUX_COMMAND", "/fixtures/fake-tmux")]))
                .unwrap();
            assert_eq!(
                env.var("CADENCE_CLAUDE_COMMAND").as_deref(),
                Some("python3 /fixtures/fake-claude.py")
            );
            assert_eq!(
                env.own("CADENCE_TMUX_COMMAND").as_deref(),
                Some("/fixtures/fake-tmux")
            );
            assert!(env.vars().contains(&(
                "CADENCE_TMUX_COMMAND".to_string(),
                "/fixtures/fake-tmux".to_string()
            )));
        }

        /// An own entry wins over the inherited value — a fixture's
        /// explicit mock is never displaced by ambient env.
        #[test]
        fn own_override_wins_over_inherited() {
            let env = ProviderEnv::default();
            env.set("CADENCE_CLAUDE_COMMAND", "/fixture/fake-claude");
            env.isolate_for_test_with(inherits(&[(
                "CADENCE_CLAUDE_COMMAND",
                "/ambient/other-claude",
            )]))
            .unwrap();
            assert_eq!(
                env.var("CADENCE_CLAUDE_COMMAND").as_deref(),
                Some("/fixture/fake-claude")
            );
        }

        /// Validation precedes every write: a refused env retains
        /// exactly its prior entries — no half-sealed state.
        #[test]
        fn a_refused_env_is_not_partially_sealed() {
            let env = ProviderEnv::default();
            env.set("CADENCE_PM_DIR", "/fixture/pm");
            env.set("CADENCE_TMUX_COMMAND", "");
            assert!(env.isolate_for_test_with(|_| None).is_err());
            assert_eq!(env.own("CADENCE_PM_DIR").as_deref(), Some("/fixture/pm"));
            for name in PROVIDER_COMMAND_VARS {
                if name != "CADENCE_TMUX_COMMAND" {
                    assert!(
                        env.own(name).is_none(),
                        "{name} was sealed before the error"
                    );
                }
            }
        }

        /// Non-command configuration rides the same env and is not
        /// provider-boundary state — the seal leaves it alone.
        #[test]
        fn unrelated_config_is_preserved() {
            let env = ProviderEnv::default();
            env.set("CADENCE_PM_DIR", "/fixture/pm");
            env.set("CADENCE_PROFILE", "sandbox:x");
            env.set("CADENCE_DAEMON_ID", "inst-1");
            env.isolate_for_test_with(|_| None).unwrap();
            assert_eq!(env.own("CADENCE_PM_DIR").as_deref(), Some("/fixture/pm"));
            assert_eq!(env.own("CADENCE_PROFILE").as_deref(), Some("sandbox:x"));
            assert_eq!(env.own("CADENCE_DAEMON_ID").as_deref(), Some("inst-1"));
        }

        /// Production behavior is unchanged: a fresh default env
        /// carries no entries — nothing is refused, injected, or
        /// rewritten until the armed-seam path asks for it.
        #[test]
        fn default_env_is_untouched() {
            let env = ProviderEnv::default();
            assert!(env.vars().is_empty());
            for name in PROVIDER_COMMAND_VARS {
                assert!(env.own(name).is_none(), "{name}");
            }
        }
    }

    /// CAD-310: the tracker and profile a launched agent gets back are
    /// the daemon's own values; an empty one is not re-injected.
    #[test]
    fn daemon_context_env_is_the_daemon_tracker_and_profile() {
        let env = ProviderEnv::default();
        env.set("CADENCE_PM_DIR", "/sbx/pm");
        env.set("CADENCE_PROFILE", "sandbox:x");
        assert_eq!(
            daemon_context_env(&env),
            vec![
                ("CADENCE_PM_DIR".to_string(), "/sbx/pm".to_string()),
                ("CADENCE_PROFILE".to_string(), "sandbox:x".to_string()),
            ]
        );
        env.set("CADENCE_PROFILE", "");
        assert_eq!(
            daemon_context_env(&env),
            vec![("CADENCE_PM_DIR".to_string(), "/sbx/pm".to_string())]
        );
    }

    #[test]
    fn prepend_bin_dir_to_path_puts_daemon_dir_first_without_duplicates() {
        let dir = std::path::Path::new("/opt/cadence/bin");
        assert_eq!(
            prepend_bin_dir_to_path(dir, Some("/home/user/.local/bin:/usr/bin")),
            "/opt/cadence/bin:/home/user/.local/bin:/usr/bin"
        );
        assert_eq!(
            prepend_bin_dir_to_path(
                dir,
                Some("/opt/cadence/bin:/home/user/.local/bin:/opt/cadence/bin")
            ),
            "/opt/cadence/bin:/home/user/.local/bin"
        );
        assert_eq!(prepend_bin_dir_to_path(dir, None), "/opt/cadence/bin");
    }

    #[test]
    fn a_provider_log_keeps_only_the_newest_cap() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("worker.provider.log");
        let cap = PROVIDER_LOG_MAX_BYTES as usize;
        let mut data = vec![b'x'; cap + 4096];
        let tail = b"newest-line\n";
        let at = data.len() - tail.len();
        data[at..].copy_from_slice(tail);
        std::fs::write(&path, data).unwrap();
        drop(open_provider_log(&path).unwrap());
        let after = std::fs::read(&path).unwrap();
        assert_eq!(after.len(), cap);
        assert!(after.ends_with(tail));
        // A log under the cap is untouched.
        std::fs::write(&path, b"short log").unwrap();
        drop(open_provider_log(&path).unwrap());
        assert_eq!(std::fs::read(&path).unwrap(), b"short log");

        // A scratch agents/ dir: four over-cap logs shrink to the cap each.
        let agents = dir.path().join("agents");
        std::fs::create_dir(&agents).unwrap();
        for i in 0..4 {
            let log = agents.join(format!("worker-{i}.provider.log"));
            std::fs::write(&log, vec![b'x'; cap + 1024]).unwrap();
        }
        let total = |dir: &std::path::Path| {
            std::fs::read_dir(dir)
                .unwrap()
                .map(|entry| entry.unwrap().metadata().unwrap().len())
                .sum::<u64>()
        };
        let before = total(&agents);
        for i in 0..4 {
            let log = agents.join(format!("worker-{i}.provider.log"));
            drop(open_provider_log(&log).unwrap());
        }
        let after = total(&agents);
        assert!(after <= 4 * PROVIDER_LOG_MAX_BYTES);
        eprintln!(
            "scratch agents/ 4 logs: before={before} bytes, after={after} bytes, cap={}",
            PROVIDER_LOG_MAX_BYTES
        );
    }
}

#[cfg(test)]
mod reviewer_env_tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt;

    // CAD-844: a reviewer's `gh` must not read the operator's saved login. It
    // gets a private empty config plus, only when provisioned, a token under
    // its own name; other roles are unchanged.
    #[test]
    fn a_reviewer_gets_a_private_empty_gh_config() {
        let state = tempfile::tempdir().unwrap();
        let agent_dir = state.path().join("agents/rev-1");
        let env = ProviderEnv::default();
        let pairs = reviewer_gh_env(&env, "reviewer", &agent_dir)
            .unwrap()
            .pairs()
            .to_vec();
        let config = pairs
            .iter()
            .find(|(name, _)| name == "GH_CONFIG_DIR")
            .expect("a reviewer is pinned");
        let path = std::path::PathBuf::from(&config.1);
        assert!(path.starts_with(&agent_dir), "{path:?}");
        assert!(
            std::fs::read_dir(&path).unwrap().next().is_none(),
            "the reviewer gh config must start empty"
        );
        assert_eq!(
            std::fs::symlink_metadata(&path)
                .unwrap()
                .permissions()
                .mode()
                & 0o777,
            0o700
        );
        // Both token names are pinned empty: an inherited value would
        // otherwise override the config pin and authenticate as the operator.
        for name in [
            "GH_TOKEN",
            "GITHUB_TOKEN",
            "GH_ENTERPRISE_TOKEN",
            "GITHUB_ENTERPRISE_TOKEN",
        ] {
            assert!(
                pairs
                    .iter()
                    .any(|(key, value)| key == name && value.is_empty()),
                "{name} is pinned empty when the operator provisioned nothing"
            );
        }
        assert!(reviewer_gh_env(&env, "developer", &agent_dir)
            .unwrap()
            .pairs()
            .is_empty());
        assert!(reviewer_gh_env(&env, "pm", &agent_dir)
            .unwrap()
            .pairs()
            .is_empty());
        for role in ["Reviewer", "review", "code-reviewer"] {
            assert!(
                !reviewer_gh_env(&env, role, &agent_dir)
                    .unwrap()
                    .pairs()
                    .is_empty(),
                "a role that reads as a review is pinned whatever its spelling: {role}"
            );
        }

        env.set("CADENCE_REVIEWER_GH_TOKEN", "ghp_read_only_synthetic");
        let pairs = reviewer_gh_env(&env, "reviewer", &agent_dir)
            .unwrap()
            .pairs()
            .to_vec();
        assert!(
            pairs
                .iter()
                .any(|(name, value)| name == "GH_TOKEN" && value == "ghp_read_only_synthetic"),
            "the provisioned reviewer token is the only credential passed"
        );
        assert!(
            pairs
                .iter()
                .any(|(name, value)| name == "GITHUB_TOKEN" && value.is_empty()),
            "the generic token stays empty even when the reviewer token is set"
        );
    }
}
