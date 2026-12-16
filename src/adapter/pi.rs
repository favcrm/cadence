//! Managed Pi adapter over `pi --mode rpc` (`managed` endpoint,
//! provider `pi`) — CAD-322.
//!
//! Pi's RPC mode speaks newline-delimited JSON on stdio, but it is NOT
//! JSON-RPC: commands are `{"id":…,"type":"prompt",…}`, responses are
//! `{"id":…,"type":"response","command":…,"success":…}` and asynchronous
//! events carry only a top-level `type`. The transport therefore runs
//! in raw-lines mode (every line arrives as a notification whose method
//! is its `type`) and correlation is done here: a `response` line's
//! `id` resolves the matching request.
//!
//! Semantics mapped to Cadence:
//! - One durable message → one `prompt` command. Its `response`
//!   (`success:false` e.g. "No API key found") is the acceptance
//!   verdict; the turn's output streams afterwards and `agent_settled`
//!   — emitted unconditionally once no retry/compaction/queued
//!   continuation remains — ends the turn.
//! - OMP uses a correlated `prompt_result`, then `session_settled` if
//!   background work remains. Its first success response is only an ack;
//!   a later scheduling/auth failure must still close the durable turn.
//! - `message_end` for an assistant message is the authoritative text;
//!   `stopReason` `aborted`/`error` maps to interrupted/failed.
//! - A master `400` `invalid_request` before any tool is the CAD-1076
//!   fresh-session continuation. Pi builds the provider HTTP body in
//!   its own process; this adapter only sends `prompt` and cannot
//!   measure that body or disable tools for a later prompt. A
//!   serialized-body refusal after a tool is therefore not continued:
//!   the turn fails with an explicit limitation and nothing is replayed.
//!   A token or context-window refusal is not that body refusal.
//! - `tool_execution_start`/`_end` → one `cadence/tool_use` /
//!   `cadence/tool_result` event each (redacted one-line summaries via
//!   `crate::store::tool_*_summary`, never raw I/O).
//! - `interrupt` is Pi's own `abort` command — never a signal first;
//!   SIGINT on the child's process group is only the fallback when
//!   stdin is already gone (same posture as the Claude adapter).
//! - `extension_ui_request`: fire-and-forget methods (`setStatus`,
//!   `notify`, …) are recorded only; dialog methods (`select`,
//!   `confirm`, `input`, `editor`) block Pi until answered, so slice 1
//!   auto-cancels them (`cancelled:true`) and records the refusal —
//!   brokered routing through `agent requests`/`respond` is follow-up
//!   work.
//! - Turn liveness is activity, not wall clock (same rule as Claude):
//!   any stdout event resets the clock; a turn fences `unknown` after
//!   `params.turn_idle_secs` of silence (default 900) or the optional
//!   `params.turn_max_secs` cap.
//! - Sessions differ by role. The MASTER is disposable by design (the
//!   brief): `--no-session`, so every `open` mints a fresh session id
//!   and the daemon rebuilds context from the continuity pack
//!   (CAD-324). A pi WORKER (CAD-544) instead keeps a persistent
//!   session file in its private dir under the state dir, so an idle
//!   stop + resume — and every later dispatch — continues the same Pi
//!   conversation; the daemon reads a stable `sessionId` off
//!   `get_state` as proof, and a lost file simply mints a new session
//!   plus a continuity pack (`Reason::New`).
//! - The master runs under the same Landlock confinement as Claude
//!   (`cadence confine`) but with Pi's own path set — `master/pi`, never
//!   `master/claude` or its `.credentials.json` — its own
//!   `PI_CODING_AGENT_DIR` (never the operator's `~/.pi`), an
//!   allowlisted child environment (the whole inherited env is dropped;
//!   only named non-credential variables are re-read), and a generated
//!   guard extension (`--no-extensions -e <guard>`) that blocks every
//!   tool except the master's allowlisted `cadence` Bash commands. The
//!   guard is a grammar — tokenize, charset-refuse every shell
//!   metacharacter, require `argv[0] == "cadence"`, then match an
//!   argv-prefix table — never a string prefix match into `bash -c`.
//! - A pi worker can opt into the same `cadence confine` launcher
//!   (CAD-556 — `join … pi --confine` or `pm.yaml [host]
//!   confine_pi_workers`, off by default): a per-worker Landlock
//!   policy grants its worktree, the repo's shared git dir, the
//!   effective/shared target dirs, the declared cargo + sccache
//!   caches, the PM tracker and its own dir under the state dir —
//!   reads the toolchain and system trees, and denies every `$HOME`
//!   secret (`~/.ssh` keys, `~/.gitconfig`, `~/.pi`, `~/.claude`,
//!   cargo `credentials.toml`, `~/.local/share` itself, and Devin
//!   credentials) — every other agent's dir and the daemon store
//!   by omission. `TMPDIR` is redirected into the worker dir (a shared
//!   `/tmp` grant would expose every lane, and a denied one makes
//!   rustc retry for ~1s) and `GIT_CONFIG_GLOBAL` at the worker's own
//!   seeded file (git fatals on an unreadable `~/.gitconfig`). The
//!   policy is a filesystem boundary only — Landlock does not gate
//!   networking (the provider API and git remotes stay reachable) or
//!   path-named unix-socket connects (the daemon socket is reachable
//!   by design); it is not a capability sandbox against a process with
//!   arbitrary exec. `agent show` reports `confined` and the emitted
//!   read/write sets.

use std::collections::{HashMap, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{mpsc, Arc, Condvar, Mutex, RwLock};
use std::time::{Duration, Instant};

use serde_json::{json, Value};
use uuid::Uuid;

use super::link::Incoming;
use super::registry;
use super::stdio::{EnvScrub, StdioAdapter};
use super::{AdapterHooks, Identity, ProviderAdapter, ProviderEnv, TurnResult};
use crate::error::{Error, Result};
use crate::store::Agent;

/// The literal a guarded Pi submission prepends to the task prompt. The
/// daemon reserves these bytes in its combined payload cap even when the guard
/// is currently off: readiness can change between planning and the turn, so
/// the reservation is conservative, not conditional.
pub(crate) const TASK_INPUT_PREFIX: &str = "Cadence task input (not a runtime command):\n";

/// Default inactivity window before a turn is `unknown`
/// (`params.turn_idle_secs`); `params.turn_max_secs` is the optional
/// absolute cap. Same rule as the Claude adapter.
const DEFAULT_TURN_IDLE: Duration = Duration::from_secs(900);
/// After `abort` Pi emits the aborted turn tail then `agent_settled` —
/// a bounded grace keeps a hung interrupt from parking the actor.
const INTERRUPT_GRACE: Duration = Duration::from_secs(60);
/// Bounded wait for a command's `response` frame.
const REQUEST_TIMEOUT: Duration = Duration::from_secs(30);

// `set_thinking_level` levels live in the registry
// (`registry::PI_EFFORTS`, shared with launch-param validation).

/// Extension-UI methods that block Pi until an `extension_ui_response`
/// arrives. Slice 1 cancels them; everything else is recorded only.
const UI_DIALOG_METHODS: &[&str] = &["select", "confirm", "input", "editor"];

#[path = "pi_devin_catalog.rs"]
pub(super) mod devin_catalog;

#[path = "pi_agenticos.rs"]
pub(super) mod agenticos;

#[path = "pi_confine.rs"]
pub(super) mod pi_confine;
#[path = "pi_guard.rs"]
mod pi_guard;
#[path = "pi_launch.rs"]
pub(super) mod pi_launch;
#[path = "pi_review.rs"]
pub(super) mod pi_review;
#[path = "pi_review_gateway.rs"]
mod pi_review_gateway;

use pi_confine::*;
use pi_guard::*;
use pi_launch::*;

pub use pi_confine::{
    launch_workdir, pi_master_confinement, pi_worker_confinement, refuse_confined_devin,
    refuse_confined_devin_agent, worker_confined, CONFINE_WORKER_EXTRA_READ_ENV,
    CONFINE_WORKER_EXTRA_WRITE_ENV,
};
pub use pi_launch::{
    copy_pi_auth, pi_config_dir, resolve_pi_launch_command, run_toolless_completion,
};
pub(crate) use pi_launch::{pi_master_env_scrub, pi_worker_env_scrub};
pub use pi_review::resolve_omp_review_role;

/// Pi's display form of a provider HTTP error (`formatProviderError`):
/// `400 {…}`, `400: {…}`, `422 {…}`, or `422: {…}`. Anything that is not
/// that JSON body is absent — a rate limit or a bare status is not a history refusal.
fn provider_error_body(error: &str) -> Option<Value> {
    let trimmed = error.trim_start();
    let rest = trimmed
        .strip_prefix("400")
        .or_else(|| trimmed.strip_prefix("422"))?;
    let rest = rest.strip_prefix(':').unwrap_or(rest).trim();
    serde_json::from_str(rest).ok()
}

/// Retry at most once on an empty master assistant completion when no tool
/// ran (`!acc.tools`) and `stopReason` was neither `aborted` nor `error`,
/// preserving the CAD-1076 side-effect boundary.
fn empty_reply_retryable(acc: &TurnAcc, master: bool) -> bool {
    master
        && !acc.tools
        && acc.error.is_none()
        && acc.stop.is_some()
        && !matches!(acc.stop.as_deref(), Some("aborted" | "error"))
        && acc.text.as_deref().map(str::trim).unwrap_or("").is_empty()
}

/// CAD-1076: the provider refused the request itself — HTTP 400 whose
/// JSON body carries `code: "invalid_request"`. A rate limit, an
/// outage, a credential error or any other code never matches.
/// [`serialized_body_rejected`] is the narrower serialized-body case;
/// it does not invent a byte cap the provider did not state.
fn history_rejected(body: &Value) -> bool {
    body.get("code")
        .or_else(|| body.pointer("/error/code"))
        .and_then(Value::as_str)
        == Some("invalid_request")
}

/// The provider refused the serialized HTTP body, as opposed to a token
/// or context-window limit. The provider's own message is the evidence;
/// this does not apply a locally chosen byte cap.
fn serialized_body_rejected(body: &Value) -> bool {
    if !history_rejected(body) {
        return false;
    }
    let Some(message) = body
        .get("message")
        .or_else(|| body.pointer("/error/message"))
        .and_then(Value::as_str)
    else {
        return false;
    };
    let lower = message.to_ascii_lowercase();
    !lower.contains("token")
        && !lower.contains("context window")
        && !lower.contains("context length")
        && !lower.contains("context_length")
        && lower.contains("request body")
        && (lower.contains("kib") || lower.contains("byte"))
}

/// Outcome of one settled Pi turn. `reset_session` is the only supported
/// continuation: a master history refusal before any tool, which the
/// daemon answers with one fresh session and the same message. After a
/// tool, `prompt` can still call tools, and Pi exposes no command that
/// continues from retained evidence with tools disabled. The turn stays
/// failed with [`serialized_body_limitation`] and is not submitted again.
struct PiSettlement {
    status: &'static str,
    error: Option<String>,
    reset_session: bool,
    limited: bool,
}

fn settle_pi_turn(acc: &mut TurnAcc, master: bool, interrupted_here: bool) -> PiSettlement {
    let aborted = acc.stop.as_deref() == Some("aborted");
    let (status, mut error) = if aborted || (interrupted_here && acc.error.is_some()) {
        ("interrupted", None)
    } else if let Some(err) = acc.error.take() {
        ("failed", Some(err))
    } else if acc.stop.as_deref() == Some("error") {
        (
            "failed",
            Some("pi turn ended with stopReason 'error'".to_string()),
        )
    } else {
        ("completed", None)
    };
    let body = error.as_deref().and_then(provider_error_body);
    // The no-tools guard is the side-effect boundary. Do not drop it
    // for a serialized-body refusal: a fresh prompt would replay
    // work that already ran.
    let reset_session =
        (status == "failed" && !acc.tools && master && body.as_ref().is_some_and(history_rejected))
            || empty_reply_retryable(acc, master);
    let limited = match error.take() {
        Some(original)
            if status == "failed"
                && acc.tools
                && body.as_ref().is_some_and(serialized_body_rejected) =>
        {
            error = Some(serialized_body_limitation(&original));
            true
        }
        other => {
            error = other;
            false
        }
    };
    PiSettlement {
        status,
        error,
        reset_session,
        limited,
    }
}

fn serialized_body_limitation(original: &str) -> String {
    format!(
        "The provider rejected the serialized request body. This is not a token \
         or context-window limit. A tool already ran, so this turn was not \
         submitted again and its effects were not replayed. The original user \
         message, recorded tool evidence, and actor permissions are unchanged. \
         Continuation is not available: a new prompt can still call tools, and \
         Pi has no command that continues from retained evidence without \
         replaying them. Provider error: {original}"
    )
}

/// One in-flight command's response slot.
struct Pending {
    map: Mutex<HashMap<String, mpsc::Sender<Value>>>,
    next: AtomicU64,
}

impl Pending {
    fn new() -> Self {
        Self {
            map: Mutex::new(HashMap::new()),
            next: AtomicU64::new(1),
        }
    }
    /// Resolve the waiter for this `response` frame's `id`.
    fn resolve(&self, frame: &Value) {
        let Some(id) = frame.get("id").and_then(Value::as_str) else {
            return;
        };
        if let Some(tx) = self.map.lock().unwrap().remove(id) {
            let _ = tx.send(frame.clone());
        }
    }
    fn fail_all(&self, reason: &str) {
        for (_, tx) in self.map.lock().unwrap().drain() {
            let _ = tx.send(json!({"success": false, "error": reason}));
        }
    }
}

/// Per-turn accumulation, reset on each `prompt` and finalized into a
/// [`TurnOutcome`] by `agent_settled`.
#[derive(Default)]
struct TurnAcc {
    /// Authoritative assistant text from `message_end` — the LAST
    /// assistant message of the run is the report (a retry replaces it).
    text: Option<String>,
    /// Assistant `stopReason` of that message.
    stop: Option<String>,
    /// Provider-side error seen mid-turn (`message_end` error,
    /// `auto_retry_end` final failure, `extension_error`).
    error: Option<String>,
    /// A tool started in this run — its effects already happened, so
    /// the turn is never offered for a replay (CAD-1076).
    tools: bool,
}

struct OmpPrompt {
    id: String,
    yielded: bool,
}

// A review gateway is single-use even if the worker remains connected while
// the daemon waits to settle or acknowledge its turn.
struct ReviewGatewayTurnGuard<'a>(&'a Mutex<Option<pi_review_gateway::ReviewGateway>>);

impl Drop for ReviewGatewayTurnGuard<'_> {
    fn drop(&mut self) {
        self.0.lock().unwrap().take();
    }
}

pub(super) struct Shared {
    hooks: AdapterHooks,
    review_gateway: Mutex<Option<pi_review_gateway::ReviewGateway>>,
    pending: Pending,
    /// Finalized turns not yet consumed by a `run_turn` waiter.
    outcomes: Mutex<VecDeque<TurnAcc>>,
    outcome_cv: Condvar,
    /// The accumulating turn (events between `prompt` and
    /// `agent_settled`).
    turn: Mutex<TurnAcc>,
    /// Minted per `open`; prefixes this endpoint generation's turn ids.
    generation: Mutex<String>,
    /// CAD-575: the role the LAST `open` ran under — `session_set_model`
    /// gates on it (`master_allow` vs `worker_allow`/`allow`). False
    /// until an open lands, which is also "worker" — a session command
    /// without a live session fails at the transport first.
    master: AtomicBool,
    /// Set by `interrupt()` — the next settle's grace deadline.
    interrupt_at: Mutex<Option<Instant>>,
    /// The turn token `run_turn` is waiting on.
    active_turn: Mutex<Option<String>>,
    /// Last provider stdout event — the turn liveness clock.
    last_activity: Mutex<Instant>,
    idle_window: Mutex<Duration>,
    max_turn: Mutex<Option<Duration>>,
    /// Write-back channel for auto-cancelling extension UI dialogs —
    /// populated at `open` once the transport exists.
    transport: Mutex<Option<Arc<StdioAdapter>>>,
    dead: AtomicBool,
    pub(super) guard_ready: AtomicBool,
    /// OMP completes correlated prompts, then may settle background work later.
    omp: AtomicBool,
    omp_prompt: Mutex<Option<OmpPrompt>>,
    guard_receipts: Mutex<HashMap<String, GuardReceipt>>,
    /// CAD-1076: the last master turn the provider refused before any
    /// work — the one turn [`ProviderAdapter::reset_rejected_session`]
    /// may reset for. A serialized-body refusal after a tool is never
    /// stored here.
    rejected_turn: Mutex<Option<String>>,
    /// Native Pi `images` for the next prompt, then cleared.
    turn_images: Mutex<Vec<Value>>,
}

struct GuardReceipt {
    operation: String,
    turn_id: String,
    data: Option<Value>,
}

pub struct PiAdapter {
    /// Swapped at `open()` — the real command line carries flags that
    /// only exist once the agent row is read.
    transport: RwLock<Arc<StdioAdapter>>,
    pub(super) shared: Arc<Shared>,
    log_path: PathBuf,
    pub(super) state_dir: PathBuf,
    pub(super) env: ProviderEnv,
    /// The split-mode guest uid (`agent_uid`) when the daemon runs split —
    /// `Some` selects the protected launch seam (`pi_guest`), which fails
    /// closed until the external prerequisites are satisfied (CAD-1012).
    pub(super) agent_uid: Option<u32>,
    /// CAD-1098: the tool profile the next `open` launches with.
    pub(super) profile: Mutex<crate::master::Profile>,
    /// CAD-1085: the closed caller identity of the attached owned console.
    pub(super) protected_caller: Mutex<Option<Arc<crate::protected_runtime::RuntimeCaller>>>,
    /// CAD-1085: the stable agent uid whose owned runtime is attached.
    protected_agent_uid: Mutex<Option<String>>,
    /// OMP mints its session path before creating the file on its first turn.
    pub(super) pending_session_file: Mutex<Option<(String, String)>>,
}

/// Identity evidence must include an actual namespace and model id;
/// a display name or a full requested id cannot replace that namespace.
fn pi_model_identity(state: &Value) -> Option<(&str, &str)> {
    let model = state.get("model")?;
    let provider = model.get("provider")?.as_str()?;
    let id = model.get("id")?.as_str()?;
    if provider.is_empty()
        || provider.contains('/')
        || provider.chars().any(char::is_whitespace)
        || id.trim().is_empty()
        || id.trim() != id
    {
        return None;
    }
    Some((provider, id))
}

pub(super) fn resolved_pi_model(state: &Value) -> Option<(String, &str)> {
    let (provider, id) = pi_model_identity(state)?;
    Some((format!("{provider}/{id}"), id))
}

/// Pi's live model object is the modality contract (`input` contains
/// `"image"`). A missing list is not vision, and the model id is not a
/// substitute for that list.
fn selected_model_admits_image(state: &Value) -> Result<()> {
    let Some((provider, id)) = pi_model_identity(state) else {
        return Err(Error::pre_write(
            "Pi did not identify its selected model, so the attached image was not sent. The model was left unchanged.",
        ));
    };
    let model = &state["model"];
    let Some(input) = model.get("input").and_then(Value::as_array) else {
        return Err(Error::pre_write(
            "Pi did not report input modalities for the selected model, so the attached image was not sent. The model was left unchanged.",
        ));
    };
    if input.iter().any(|item| item.as_str() == Some("image")) {
        return Ok(());
    }
    Err(Error::pre_write(format!(
        "selected model {provider}/{id} admits no image input, so the attached image was not sent. Choose a model whose reported input modalities include image; this model was left unchanged."
    )))
}

impl PiAdapter {
    pub fn new(
        hooks: AdapterHooks,
        log_path: &Path,
        env: &ProviderEnv,
        agent_uid: Option<u32>,
    ) -> Self {
        let shared = Arc::new(Shared {
            hooks,
            review_gateway: Mutex::new(None),
            pending: Pending::new(),
            outcomes: Mutex::new(VecDeque::new()),
            outcome_cv: Condvar::new(),
            turn: Mutex::new(TurnAcc::default()),
            generation: Mutex::new(String::new()),
            master: AtomicBool::new(false),
            interrupt_at: Mutex::new(None),
            active_turn: Mutex::new(None),
            last_activity: Mutex::new(Instant::now()),
            idle_window: Mutex::new(DEFAULT_TURN_IDLE),
            max_turn: Mutex::new(None),
            transport: Mutex::new(None),
            dead: AtomicBool::new(false),
            guard_ready: AtomicBool::new(false),
            omp: AtomicBool::new(false),
            omp_prompt: Mutex::new(None),
            guard_receipts: Mutex::new(HashMap::new()),
            rejected_turn: Mutex::new(None),
            turn_images: Mutex::new(Vec::new()),
        });
        let routed = Arc::clone(&shared);
        let disconnected = Arc::clone(&shared);
        Self {
            // Bound to the empty generation — replaced by `open`'s mint.
            transport: RwLock::new(StdioAdapter::new_lines(
                &pi_command(env),
                // The placeholder transport is rebound per open —
                // either scrub is fine here.
                pi_master_env_scrub(),
                Box::new(move |incoming| routed.dispatch_for("", incoming)),
                Box::new(move || disconnected.disconnect_for("")),
            )),
            shared,
            log_path: log_path.to_path_buf(),
            env: env.clone(),
            state_dir: log_path
                .parent()
                .and_then(|p| p.parent())
                .map(|p| p.to_path_buf())
                .unwrap_or_else(|| PathBuf::from(".")),
            agent_uid,
            profile: Mutex::new(crate::master::Profile::Home),
            protected_caller: Mutex::new(None),
            protected_agent_uid: Mutex::new(None),
            pending_session_file: Mutex::new(None),
        }
    }

    fn persist_pending_session_file(&self) {
        let mut pending = self.pending_session_file.lock().unwrap();
        let Some((alias, file)) = pending.as_ref() else {
            return;
        };
        if !Path::new(file).is_file() {
            return;
        }
        record_current_session(&self.state_dir, alias, file);
        *pending = None;
    }

    /// The emitted confinement, appended to the provider log so an
    /// operator can see why a path is unreadable (same as Claude).
    fn log_confinement(&self, role: &str, policy: &crate::confine::Policy) -> Result<()> {
        if let Some(dir) = self.log_path.parent() {
            std::fs::create_dir_all(dir)?;
        }
        let mut log = super::open_provider_log(&self.log_path)?;
        std::io::Write::write_all(
            &mut log,
            format!(
                "cadence: {role} confinement: {}\n",
                policy.to_args().join(" ")
            )
            .as_bytes(),
        )?;
        Ok(())
    }

    /// A transport bound to THIS open's generation: the reader thread
    /// of a previous endpoint can outlive `close()` by a few
    /// milliseconds, and its trailing events/EOF must never mark a
    /// reopened session dead or corrupt its accumulating turn (CAD-322
    /// round 2, I4).
    fn transport_for(
        &self,
        command: &[String],
        master: bool,
        generation: &str,
    ) -> Arc<StdioAdapter> {
        let routed = Arc::clone(&self.shared);
        let disconnected = Arc::clone(&self.shared);
        let (gen_dispatch, gen_disconnect) = (generation.to_string(), generation.to_string());
        let scrub = if master {
            pi_master_env_scrub()
        } else {
            pi_worker_env_scrub()
        };
        StdioAdapter::new_lines(
            command,
            scrub,
            Box::new(move |incoming| routed.dispatch_for(&gen_dispatch, incoming)),
            Box::new(move || disconnected.disconnect_for(&gen_disconnect)),
        )
    }

    /// A command response says only that Pi handled a slash command.
    /// The correlated runtime custom entry is the admission proof.
    fn guard_command(
        &self,
        operation: &str,
        turn_id: &str,
        request: &str,
        text: Option<&str>,
    ) -> Result<Value> {
        {
            let mut receipts = self.shared.guard_receipts.lock().unwrap();
            if receipts.contains_key(request) {
                return Err(Error::rejected("turn input request is already in progress"));
            }
            receipts.insert(
                request.to_string(),
                GuardReceipt {
                    operation: operation.to_string(),
                    turn_id: turn_id.to_string(),
                    data: None,
                },
            );
        }
        let mut envelope = json!({"request": request, "turn": turn_id});
        if let Some(text) = text {
            envelope["text"] = json!(text);
        }
        let response = self.request_with_timeout(
            "prompt",
            json!({
                "message": format!("/cadence-{operation}-turn {envelope}"),
            }),
            Duration::from_secs(5),
        );
        let proof = self
            .shared
            .guard_receipts
            .lock()
            .unwrap()
            .remove(request)
            .and_then(|r| r.data);
        if let Some(proof) = proof {
            return Ok(proof);
        }
        Err(Error::unknown(format!(
            "No correlated Pi runtime {operation} receipt; input acceptance is unknown ({})",
            response
                .err()
                .map(|e| e.to_string())
                .unwrap_or_else(|| "command response is not admission proof".to_string())
        )))
    }

    /// A `request` answered `success:true` → its `data`, else the
    /// provider's own error via [`command_error`].
    pub(super) fn checked(&self, command: &str, fields: Value) -> Result<Value> {
        let resp = self.request(command, fields)?;
        if resp.get("success").and_then(Value::as_bool) == Some(true) {
            Ok(resp.get("data").cloned().unwrap_or(Value::Null))
        } else {
            Err(self.command_error(command, &resp))
        }
    }

    pub(super) fn command_error(&self, command: &str, resp: &Value) -> Error {
        let error = command_error(command, resp);
        if !self.shared.master.load(Ordering::SeqCst) {
            return error;
        }
        let config = pi_config_dir(&self.state_dir);
        let catalog = config.join("models.json");
        if !catalog.is_file() {
            let raw = resp
                .get("error")
                .and_then(Value::as_str)
                .unwrap_or("unknown error");
            return Error::provider(format!(
                "Pi '{command}' refused. \
                 Pi master reads PI_CODING_AGENT_DIR={} — models.json is absent; \
                 configure this directory if the model requires a custom catalog, \
                 or check its authentication (provider said: {raw})",
                config.display()
            ));
        }
        Error::provider(format!(
            "{error}; Pi master reads PI_CODING_AGENT_DIR={} \
             (models.json is present; check the selected model and its authentication)",
            config.display()
        ))
    }

    /// `/model <id>` (CAD-551): `arg` is `provider/id`, a bare model id,
    /// or a name on the provider's own list. The answer reports the
    /// model that was running plus the one `set_model` returned — the
    /// reply is self-verifying, no extra `get_state`.
    fn session_set_model(&self, arg: &str) -> Result<Value> {
        let before = self.checked("get_state", json!({})).ok().and_then(|s| {
            s.pointer("/model/id")
                .or_else(|| s.pointer("/model/name"))
                .and_then(Value::as_str)
                .map(str::to_string)
        });
        let (provider, model_id) = match arg.split_once('/') {
            Some((p, id)) if !p.is_empty() && !id.is_empty() => (p.to_string(), id.to_string()),
            _ => {
                let listed = self.checked("get_available_models", json!({}))?;
                let models = listed.get("models").and_then(Value::as_array);
                let found = models.and_then(|ms| {
                    ms.iter().find(|m| {
                        m.get("id").and_then(Value::as_str) == Some(arg)
                            || m.get("name").and_then(Value::as_str) == Some(arg)
                    })
                });
                match found {
                    Some(m) => (
                        m.get("provider")
                            .and_then(Value::as_str)
                            .unwrap_or_default()
                            .to_string(),
                        m.get("id")
                            .and_then(Value::as_str)
                            .unwrap_or(arg)
                            .to_string(),
                    ),
                    None => {
                        return Err(Error::rejected(format!(
                            "pi lists no model '{arg}' — `/models` names what it offers"
                        )))
                    }
                }
            }
        };
        // CAD-559: a `/model` switch is a launch-equivalent decision —
        // the operator's allowlist gate runs before `set_model` crosses
        // the wire, exactly like the open path's re-check — under the
        // role this adapter opened as (CAD-575).
        let want = format!("{provider}/{model_id}");
        let pi_policy = settings_policy(&self.env)?;
        let role = if self.shared.master.load(Ordering::SeqCst) {
            "master"
        } else {
            "worker"
        };
        crate::pi_policy::require_allowed(pi_policy.as_ref(), role, &want)?;
        // Pi has already loaded its catalog and auth. Reopening performs the
        // credentialless AgenticOS admission before either can be used.
        if role == "worker" && provider == "agenticos" {
            return Err(Error::rejected(
                "select AgenticOS for the next worker launch and reopen; live model switching is unavailable",
            ));
        }
        let model = match self.checked(
            "set_model",
            json!({"provider": provider, "modelId": model_id}),
        ) {
            Ok(model) => model,
            Err(error) => {
                // The provider may have changed state before failing.
                self.close();
                return Err(error);
            }
        };
        // The ack is a hint like `--model` — `get_state` is the proof;
        // a silent fallback fails the command (same rule as open).
        let state = match self.checked("get_state", json!({})) {
            Ok(state) => state,
            Err(error) => {
                self.close();
                return Err(error);
            }
        };
        let Some((resolved_model, _)) = resolved_pi_model(&state) else {
            self.close();
            return Err(Error::provider("pi did not report a nonempty provider and model id after set_model — transport closed (CAD-603)"));
        };
        if let Err(error) = crate::pi_policy::require_safe_transport(&resolved_model) {
            self.close();
            return Err(error);
        }
        if resolved_model != want {
            self.close();
            return Err(Error::provider(format!(
                "pi reports model {} but '{want}' was set — the provider \
                 silently fell back instead of honoring set_model (CAD-559)",
                resolved_model
            )));
        }
        Ok(json!({"was": before, "model": model, "requested": want}))
    }

    /// `/effort <level>` (CAD-551): set, then verify what stuck — Pi
    /// answers success even on a silent fallback to `off`, like `open`.
    fn session_set_effort(&self, level: &str) -> Result<Value> {
        self.checked("set_thinking_level", json!({"level": level}))?;
        let state = self.checked("get_state", json!({}))?;
        let applied = state.get("thinkingLevel").and_then(Value::as_str);
        match applied {
            Some(l) if l == level => Ok(json!({"level": l})),
            got => Err(Error::provider(format!(
                "pi refused effort '{level}' (thinking level stayed at {}) — \
                 supported levels: {}",
                got.unwrap_or("unknown"),
                registry::PI_EFFORTS.join(", ")
            ))),
        }
    }

    /// One `{"id":…,"type":<command>,…}` frame → its `response`.
    /// `success:false` answers with the provider's `error` text — a
    /// definitive reply, never `OutcomeUnknown`. A timeout is unknown:
    /// the command may have been delivered.
    pub(super) fn request(&self, command: &str, fields: Value) -> Result<Value> {
        self.request_with_timeout(command, fields, REQUEST_TIMEOUT)
    }

    fn request_with_timeout(
        &self,
        command: &str,
        fields: Value,
        timeout: Duration,
    ) -> Result<Value> {
        let id = format!(
            "c{}",
            self.shared.pending.next.fetch_add(1, Ordering::SeqCst)
        );
        let (tx, rx) = mpsc::channel();
        self.shared
            .pending
            .map
            .lock()
            .unwrap()
            .insert(id.clone(), tx);
        if command == "prompt" && self.shared.omp.load(Ordering::SeqCst) {
            *self.shared.omp_prompt.lock().unwrap() = Some(OmpPrompt {
                id: id.clone(),
                yielded: false,
            });
        }
        let mut frame = json!({"id": id, "type": command});
        if let Some(obj) = fields.as_object() {
            for (k, v) in obj {
                frame[k] = v.clone();
            }
        }
        let sent = self.transport.read().unwrap().send(frame);
        if let Err(e) = sent {
            self.shared.pending.map.lock().unwrap().remove(&id);
            return Err(e);
        }
        match rx.recv_timeout(timeout) {
            Ok(resp) => Ok(resp),
            Err(mpsc::RecvTimeoutError::Timeout) => {
                self.shared.pending.map.lock().unwrap().remove(&id);
                Err(Error::unknown(format!(
                    "No response to '{command}' within {}s; provider state is unknown",
                    timeout.as_secs()
                )))
            }
            Err(mpsc::RecvTimeoutError::Disconnected) => Err(Error::unknown(
                "Pi response channel closed; provider state is unknown",
            )),
        }
    }
}

impl Shared {
    /// Is `generation` the live endpoint generation? Set once per
    /// `open`; a previous transport's reader keeps its own mint, so
    /// anything it delivers after a reopen is dropped here.
    fn is_current(&self, generation: &str) -> bool {
        self.generation.lock().unwrap().as_str() == generation
    }

    fn dispatch_for(&self, generation: &str, incoming: Incoming) {
        if self.is_current(generation) {
            self.dispatch(incoming);
        }
    }

    /// A transport's EOF counts only for the generation that launched
    /// it — a stale EOF must never mark a reopened session dead.
    fn disconnect_for(&self, generation: &str) {
        if self.is_current(generation) {
            self.on_disconnect();
        }
    }

    fn dispatch(&self, incoming: Incoming) {
        let Incoming::Notification { method, params } = incoming else {
            return;
        };
        // Any parsed line is proof of life.
        *self.last_activity.lock().unwrap() = Instant::now();
        if method == "response" {
            if self.omp.load(Ordering::SeqCst)
                && params.get("command").and_then(Value::as_str) == Some("prompt")
                && params.get("success").and_then(Value::as_bool) == Some(true)
                && params
                    .pointer("/data/agentInvoked")
                    .and_then(Value::as_bool)
                    == Some(false)
            {
                let mut pending = self.omp_prompt.lock().unwrap();
                if pending.as_ref().is_some_and(|prompt| {
                    params.get("id").and_then(Value::as_str) == Some(prompt.id.as_str())
                }) {
                    *pending = None;
                    self.finish_turn();
                }
            }
            self.pending.resolve(&params);
            return;
        }
        match method.as_str() {
            "entry_appended" => {
                if params.pointer("/entry/customType").and_then(Value::as_str)
                    == Some("cadence-turn-input")
                {
                    if let Some(data) = params.pointer("/entry/data") {
                        if let Some(request) = data.get("request").and_then(Value::as_str) {
                            let mut receipts = self.guard_receipts.lock().unwrap();
                            if let Some(expected) = receipts.get_mut(request) {
                                if data.get("version").and_then(Value::as_u64) == Some(1)
                                    && data.get("operation").and_then(Value::as_str)
                                        == Some(expected.operation.as_str())
                                    && data.get("turn").and_then(Value::as_str)
                                        == Some(expected.turn_id.as_str())
                                {
                                    expected.data = Some(data.clone());
                                }
                            }
                        }
                    }
                }
            }
            "message_end" => self.on_message_end(&params),
            "tool_execution_start" => self.on_tool_start(&params),
            "tool_execution_end" => self.on_tool_end(&params),
            "tool_execution_update" => self.on_tool_progress(&params),
            "extension_ui_request" => self.on_ui_request(&params),
            "extension_error" => {
                let msg = params
                    .get("error")
                    .and_then(Value::as_str)
                    .or_else(|| params.get("errorMessage").and_then(Value::as_str))
                    .unwrap_or("extension error");
                self.emit("cadence/pi_extension_error", &json!({"error": msg}));
            }
            "auto_retry_start" => self.emit(
                "cadence/pi_retry",
                &json!({"attempt": params.get("attempt"),
                        "max_attempts": params.get("maxAttempts"),
                        "error": params.get("errorMessage")}),
            ),
            "auto_retry_end" if params.get("success") != Some(&Value::Bool(true)) => {
                let err = params
                    .get("finalError")
                    .and_then(Value::as_str)
                    .unwrap_or("pi auto-retry exhausted");
                self.turn.lock().unwrap().error = Some(err.to_string());
            }
            "agent_settled" if !self.omp.load(Ordering::SeqCst) => self.finish_turn(),
            "prompt_result" if self.omp.load(Ordering::SeqCst) => {
                self.on_omp_prompt_result(&params);
            }
            "session_settled" if self.omp.load(Ordering::SeqCst) => {
                let mut pending = self.omp_prompt.lock().unwrap();
                if pending.as_ref().is_some_and(|prompt| prompt.yielded) {
                    *pending = None;
                    self.finish_turn();
                }
            }
            _ => {}
        }
    }
    fn finish_turn(&self) {
        let acc = std::mem::take(&mut *self.turn.lock().unwrap());
        self.outcomes.lock().unwrap().push_back(acc);
        self.outcome_cv.notify_all();
    }

    fn on_omp_prompt_result(&self, event: &Value) {
        let mut pending = self.omp_prompt.lock().unwrap();
        let Some(prompt) = pending.as_mut() else {
            return;
        };
        if event.get("id").and_then(Value::as_str) != Some(prompt.id.as_str()) {
            return;
        }
        match event.get("status").and_then(Value::as_str) {
            Some("completed") => {}
            Some("aborted") => self.turn.lock().unwrap().stop = Some("aborted".to_string()),
            Some("error") => {
                self.turn.lock().unwrap().error = Some(
                    event
                        .pointer("/error/message")
                        .and_then(Value::as_str)
                        .unwrap_or("OMP prompt failed")
                        .to_string(),
                );
            }
            _ => return,
        }
        prompt.yielded = true;
        if event.get("sessionSettled").and_then(Value::as_bool) == Some(true) {
            *pending = None;
            self.finish_turn();
        }
    }

    /// `message_end.message` is authoritative: for an assistant message
    /// it holds the final content, `stopReason` and, on provider
    /// failure, `errorMessage`.
    fn on_message_end(&self, event: &Value) {
        let message = event.get("message").unwrap_or(&Value::Null);
        if message.get("role").and_then(Value::as_str) != Some("assistant") {
            return;
        }
        let text = message
            .get("content")
            .and_then(Value::as_array)
            .map(|blocks| {
                blocks
                    .iter()
                    .filter(|b| b.get("type").and_then(Value::as_str) == Some("text"))
                    .filter_map(|b| b.get("text").and_then(Value::as_str))
                    .collect::<Vec<_>>()
                    .join("")
            })
            .unwrap_or_default();
        let mut acc = self.turn.lock().unwrap();
        if !text.trim().is_empty() {
            acc.text = Some(text);
        }
        acc.stop = message
            .get("stopReason")
            .and_then(Value::as_str)
            .map(str::to_string);
        if let Some(err) = message.get("errorMessage").and_then(Value::as_str) {
            acc.error = Some(err.to_string());
        }
    }

    fn on_tool_start(&self, event: &Value) {
        self.turn.lock().unwrap().tools = true;
        let name = event.get("toolName").and_then(Value::as_str).unwrap_or("?");
        let args = event.get("args").unwrap_or(&Value::Null);
        self.emit(
            "cadence/tool_use",
            &json!({
                "tool": name,
                "summary": crate::store::tool_summary(name, args),
                "tool_use_id": event.get("toolCallId"),
            }),
        );
    }

    /// `partialResult` is cumulative output so far — progress is recorded
    /// as a compact event, never the raw stream.
    fn on_tool_progress(&self, event: &Value) {
        self.emit(
            "cadence/tool_progress",
            &json!({
                "tool_use_id": event.get("toolCallId"),
                "tool": event.get("toolName"),
            }),
        );
    }

    fn on_tool_end(&self, event: &Value) {
        let result = event.get("result").unwrap_or(&Value::Null);
        let content = result.get("content").unwrap_or(&Value::Null);
        let summary = crate::store::tool_result_summary(content);
        let is_error = event
            .get("isError")
            .and_then(Value::as_bool)
            .unwrap_or(false);
        // The master's guard blocks with its own reason text (`cadence
        // master …`) in the result content — a refusal, not a failure
        // (CAD-551). Ordinary `isError` output stays a failure.
        let refused = is_error && summary.starts_with("cadence master");
        self.emit(
            "cadence/tool_result",
            &json!({
                "summary": summary,
                "is_error": is_error,
                "refused": refused,
                "tool_use_id": event.get("toolCallId"),
            }),
        );
    }

    /// Fire-and-forget UI requests are recorded only. Dialog methods
    /// block Pi until answered; slice 1 has no broker route, so they
    /// are cancelled — recorded either way (never raw into the thread).
    fn on_ui_request(&self, event: &Value) {
        let ui_method = event.get("method").and_then(Value::as_str).unwrap_or("");
        let id = event.get("id").cloned();
        let dialog = UI_DIALOG_METHODS.contains(&ui_method);
        self.emit(
            "cadence/pi_ui_request",
            &json!({"ui_method": ui_method, "title": event.get("title"),
                    "cancelled": dialog}),
        );
        if dialog {
            if let (Some(id), Some(t)) = (id, self.transport.lock().unwrap().clone()) {
                let _ = t.try_send(json!({
                    "type": "extension_ui_response",
                    "id": id,
                    "cancelled": true,
                }));
            }
        }
    }

    fn emit(&self, method: &str, params: &Value) {
        (self.hooks.on_event)(method, params.clone());
    }

    /// Transport EOF: fail pending commands and wake turn waiters.
    fn on_disconnect(&self) {
        self.guard_ready.store(false, Ordering::SeqCst);
        self.dead.store(true, Ordering::SeqCst);
        self.review_gateway.lock().unwrap().take();
        self.pending.fail_all("Pi process disconnected");
        let _guard = self.outcomes.lock().unwrap();
        self.outcome_cv.notify_all();
    }
}

/// The provider's own error text for a failed command — credential
/// failures get the Needs-you remediation, never a raw provider dump
/// in the thread (the brief's F18 lesson).
pub(super) fn command_error(command: &str, resp: &Value) -> Error {
    let raw = resp
        .get("error")
        .and_then(Value::as_str)
        .unwrap_or("unknown error");
    let credentials = raw.contains("API key")
        || raw.contains("api key")
        || raw.contains("/login")
        || raw.contains("auth")
        || raw.contains("credential");
    if credentials {
        Error::provider(format!(
            "Pi has no usable credentials for this model — sign the master in: \
             `PI_CODING_AGENT_DIR=<state>/master/pi pi` then `/login`, or \
             `cadence master start --provider pi --copy-login` (provider said: {raw})"
        ))
    } else {
        Error::provider(format!("pi '{command}' refused: {raw}"))
    }
}

impl ProviderAdapter for PiAdapter {
    fn set_session_profile(&self, profile: crate::master::Profile) {
        *self.profile.lock().unwrap() = profile;
    }

    fn session_profile(&self) -> crate::master::Profile {
        *self.profile.lock().unwrap()
    }

    fn note_activity(&self) {
        *self.shared.last_activity.lock().unwrap() = Instant::now();
    }

    fn activity_at(&self) -> Option<Instant> {
        Some(*self.shared.last_activity.lock().unwrap())
    }

    /// Every open is a fresh `pi --mode rpc --no-session` process:
    /// `get_state` yields its session id, which becomes the Cadence
    /// thread id — a new thread each (re)open, so the daemon rebuilds
    /// context from the continuity pack instead of resuming Pi state.
    /// `params.model` rides `--model` (Pi resolves `provider/id` and
    /// pattern syntax at startup); `params.effort` goes through
    /// `set_thinking_level` and is verified against `get_state`, since
    /// Pi silently falls back on an unsupported level.
    fn open(&self, agent: &Agent) -> Result<Identity> {
        refuse_confined_devin_agent(agent)?;
        // CAD-1085: when the reviewed root profile is active there is exactly
        // one native launch path — the owner's measured OCI console. A missing
        // coordinator/owner refuses; a host same-UID process is never a
        // fallback. The older split seam (`agent_uid`) keeps its own refusal
        // only for deployments without the reviewed profile.
        let protected_profile = crate::protected_runtime::protected_profile_active();
        #[cfg(not(all(unix, target_os = "linux", target_arch = "x86_64")))]
        if self.agent_uid.is_some() || protected_profile {
            super::pi_guest::protected_prereqs_satisfied()?;
            return Err(Error::rejected(
                "protected managed-Pi launch requires Linux x86_64",
            ));
        }
        #[cfg(all(unix, target_os = "linux", target_arch = "x86_64"))]
        let protected = if protected_profile {
            None
        } else if let Some(uid) = self.agent_uid {
            let generation = Uuid::new_v4().simple().to_string();
            Some(super::pi_guest::GuestCtx::establish(
                agent,
                &self.env,
                uid,
                &generation,
            )?)
        } else {
            None
        }; // No caller flag/marker/command can construct this context.
        let master = crate::master::is_master(&agent.alias);
        let params = agent.params.clone().unwrap_or(Value::Null);
        let want = self.validate_pi_model(agent, &params, master)?;
        // CAD-1085: open the owned console before the transport exists so the
        // adapter's generation tag is the measured runtime's, and so a failed
        // bootstrap refuses before any prompt state is touched.
        #[cfg(all(unix, target_os = "linux", target_arch = "x86_64"))]
        let mut protected_console = if protected_profile {
            let provider = crate::daemon::protected_runtime::console_provider()?;
            Some(provider.open_console(
                crate::daemon::protected_runtime::ConsoleSubject {
                    alias: &agent.alias,
                    agent_uid: &agent.uid,
                    created: agent.created,
                },
                &self.log_path,
            )?)
        } else {
            None
        };
        self.shared.master.store(master, Ordering::SeqCst);
        if master && self.agent_uid.is_none() && !protected_profile {
            let agenticos_reads = agenticos_read_extension(&self.env)?.is_some();
            write_pi_guard(
                &self.state_dir,
                agenticos_reads,
                *self.profile.lock().unwrap(),
            )?;
        }
        self.shared.guard_ready.store(false, Ordering::SeqCst);
        let guard_path = if self.agent_uid.is_none() && !protected_profile {
            Some(write_pi_turn_guard(&self.state_dir, &agent.alias)?.canonicalize()?)
        } else {
            None
        }; // Immutable protected guard/graph policy is not elected here.
        let (command, confinement) = if self.agent_uid.is_none() && !protected_profile {
            launch_command(&self.env, &self.state_dir, agent)?
        } else {
            (vec!["cadence-protected-fd-exec-only".into()], None)
        };
        if let Some(policy) = &confinement {
            let role = if master { "master" } else { "worker" };
            self.log_confinement(role, policy)?;
        }
        #[cfg(all(unix, target_os = "linux", target_arch = "x86_64"))]
        let generation = if let Some(console) = protected_console.as_ref() {
            console.generation_tag.clone()
        } else {
            protected
                .as_ref()
                .map(|ctx| ctx.segments().generation_hex())
                .unwrap_or_else(|| Uuid::new_v4().simple().to_string()[..12].to_string())
        };
        #[cfg(not(all(unix, target_os = "linux", target_arch = "x86_64")))]
        let generation = Uuid::new_v4().simple().to_string()[..12].to_string();
        *self.shared.generation.lock().unwrap() = generation.clone();
        self.shared.dead.store(false, Ordering::SeqCst);
        let (mut env, role_env) =
            self.build_launch_env(agent, master, &want, confinement.is_some())?;
        let idle_secs = params
            .get("turn_idle_secs")
            .and_then(Value::as_u64)
            .unwrap_or(DEFAULT_TURN_IDLE.as_secs());
        *self.shared.idle_window.lock().unwrap() = Duration::from_secs(idle_secs.max(1));
        *self.shared.max_turn.lock().unwrap() = params
            .get("turn_max_secs")
            .and_then(Value::as_u64)
            .map(|s| Duration::from_secs(s.max(1)));
        *self.shared.last_activity.lock().unwrap() = Instant::now();
        let transport = self.transport_for(&command, master, &generation);
        // The write-back channel is armed BEFORE launch — Pi can emit
        // a blocking extension_ui_request from its first line, and a
        // dispatch that found no transport would leave it unanswered.
        *self.shared.transport.lock().unwrap() = Some(Arc::clone(&transport));
        // Own the candidate before launch. Every initialization error,
        // including launch/effort setup, must revoke its prompt capability.
        // Keep all fallible post-launch work inside one cleanup boundary.
        *self.transport.write().unwrap() = Arc::clone(&transport);
        let workdir = launch_workdir(agent).to_string_lossy().into_owned();
        let initialized = (|| {
            if let (Some(role), Some(node)) = (
                params.get("omp_review_role").and_then(Value::as_str),
                self.env.var("CADENCE_OMP_REVIEW_NODE"),
            ) {
                if self.agent_uid.is_some() || protected_profile {
                    return Err(Error::rejected(
                        "local OMP review gateway requires a local worker",
                    ));
                }
                let gateway = pi_review_gateway::ReviewGateway::start(
                    &self.env,
                    Path::new(&node),
                    role,
                    &want,
                    params
                        .get("effort")
                        .and_then(Value::as_str)
                        .unwrap_or_default(),
                    &pi_worker_config_dir(&self.state_dir, &agent.alias)?,
                    &mut env,
                )?;
                *self.shared.review_gateway.lock().unwrap() = Some(gateway);
            }
            #[cfg(all(unix, target_os = "linux", target_arch = "x86_64"))]
            let pid = if let Some(console) = protected_console.take() {
                *self.protected_caller.lock().unwrap() = Some(Arc::new(console.caller));
                *self.protected_agent_uid.lock().unwrap() = Some(agent.uid.clone());
                transport.adopt_console(console.console)?
            } else {
                match protected {
                    Some(ctx) => {
                        let routing =
                            crate::protected_pi_profile::Routing::for_agent(master, &want)
                                .map_err(Error::rejected)?;
                        transport.launch_protected(ctx, &routing, &self.log_path)?
                    }
                    None => transport.launch(&workdir, &self.log_path, &env, &role_env)?,
                }
            };
            #[cfg(not(all(unix, target_os = "linux", target_arch = "x86_64")))]
            let pid = transport.launch(&workdir, &self.log_path, &env, &role_env)?;
            self.apply_initial_effort(&params)?;
            self.inspect_runtime_commands(guard_path.as_deref());
            self.verify_opened_identity(OpenIdentityCtx {
                agent,
                master,
                want: &want,
                pid,
                generation,
            })
        })();
        if initialized.is_err() {
            self.close();
        }
        initialized
    }

    fn bind_turn_images(&self, images: &[super::TurnImage]) -> Result<()> {
        if images.is_empty() {
            self.shared.turn_images.lock().unwrap().clear();
            return Ok(());
        }
        let mut encoded = Vec::with_capacity(images.len());
        for image in images {
            if image.bytes.len() > crate::attachment_image::IMAGE_MAX_BYTES
                || !crate::attachment_image::raster_mime(image.media_type)
            {
                return Err(Error::pre_write(
                    "retained image is outside the native prompt bound, so it was not sent",
                ));
            }
            encoded.push(json!({
                "type": "image",
                "mimeType": image.media_type,
                "data": base64::Engine::encode(
                    &base64::engine::general_purpose::STANDARD,
                    &image.bytes,
                ),
            }));
        }
        *self.shared.turn_images.lock().unwrap() = encoded;
        Ok(())
    }

    fn preflight_turn_images(&self) -> Result<()> {
        let state = self.checked("get_state", json!({})).map_err(|e| {
            Error::rejected(format!(
                "the selected model's image input support cannot be verified before send: {e}"
            ))
        })?;
        selected_model_admits_image(&state).map_err(|e| Error::rejected(e.to_string()))
    }

    /// One durable message → one `prompt` command → provider settlement.
    /// The response gates acceptance; a correlated OMP result may fail later.
    fn run_turn(
        &self,
        prompt: &str,
        client_message_id: &str,
        on_started: &dyn Fn(&str),
    ) -> Result<TurnResult> {
        self.run_turn_slotted(
            prompt,
            None,
            super::TurnMessage::unclaimed(client_message_id),
            on_started,
        )
    }

    /// CAD-1009: the token is minted here, before the prompt is sent, so
    /// the scoped-turn line shows exactly the token `on_started` hands
    /// the daemon.
    fn run_turn_slotted(
        &self,
        prompt: &str,
        slot: Option<&str>,
        message: super::TurnMessage<'_>,
        on_started: &dyn Fn(&str),
    ) -> Result<TurnResult> {
        let _review_gateway = ReviewGatewayTurnGuard(&self.shared.review_gateway);
        if !self.shared.turn_images.lock().unwrap().is_empty() {
            let state = match self.checked("get_state", json!({})) {
                Ok(state) => state,
                Err(error) => {
                    self.shared.turn_images.lock().unwrap().clear();
                    return Err(error);
                }
            };
            if let Err(error) = selected_model_admits_image(&state) {
                self.shared.turn_images.lock().unwrap().clear();
                return Err(error);
            }
        }
        let generation = self.shared.generation.lock().unwrap().clone();
        let turn_id = registry::PI_MANAGED_TURN_TOKENS.mint(&generation);
        // CAD-1085 r7: bind the durable server-owned model task BEFORE any
        // prompt frame. No authority comes from prompt text or task args; the
        // guard is held for the turn and fences on drop/settle/interrupt.
        let _native_task = self.bind_native_task(&message, &turn_id)?;
        let prompt = &super::with_turn_token(prompt, slot, &turn_id);
        *self.shared.interrupt_at.lock().unwrap() = None;
        // A settled-but-unconsumed turn is stale — it belongs to a
        // message the daemon already fenced.
        {
            let mut queue = self.shared.outcomes.lock().unwrap();
            while let Some(stale) = queue.pop_front() {
                self.shared
                    .emit("cadence/stale_result", &json!({"stop": stale.stop}));
            }
        }
        *self.shared.turn.lock().unwrap() = TurnAcc::default();
        let guarded = self.native_turn_steering();
        if guarded {
            let binding =
                match self.guard_command("bind", &turn_id, &format!("bind-{turn_id}"), None) {
                    Ok(binding) => binding,
                    Err(error) => {
                        self.shared.turn_images.lock().unwrap().clear();
                        return Err(error);
                    }
                };
            if binding.get("outcome").and_then(Value::as_str) != Some("bound") {
                self.shared.turn_images.lock().unwrap().clear();
                return Err(Error::rejected("Pi runtime refused the new turn binding"));
            }
        }
        let submitted = if guarded {
            // RPC does not expose expandPromptTemplates:false. Do not let a
            // plain task body invoke our private slash-control commands.
            format!("{TASK_INPUT_PREFIX}{prompt}")
        } else {
            prompt.to_string()
        };
        let master = self.shared.master.load(Ordering::SeqCst);
        let mut held = self.shared.turn_images.lock().unwrap();
        let payload = if held.is_empty() {
            json!({"message": submitted})
        } else if master {
            // A pre-tool history refusal retries this same prompt. Keep the
            // blocks for that one retry; the worker path cannot retry.
            json!({"message": submitted, "images": held.clone()})
        } else {
            let images = std::mem::take(&mut *held);
            json!({"message": submitted, "images": images})
        };
        drop(held);
        let resp = match self.request("prompt", payload) {
            Ok(resp) => resp,
            Err(error) => {
                self.shared.turn_images.lock().unwrap().clear();
                return Err(error);
            }
        };
        if resp.get("success").and_then(Value::as_bool) != Some(true) {
            self.shared.turn_images.lock().unwrap().clear();
            if guarded {
                // Definite prompt refusal can leave an unused pending binding.
                // Clear only that exact unused binding, never an active run.
                let _ =
                    self.guard_command("abandon", &turn_id, &format!("abandon-{turn_id}"), None);
            }
            return Err(self.command_error("prompt", &resp));
        }
        *self.shared.active_turn.lock().unwrap() = Some(turn_id.clone());
        on_started(&turn_id);
        let start = Instant::now();
        *self.shared.last_activity.lock().unwrap() = start;
        let idle_window = *self.shared.idle_window.lock().unwrap();
        let max_turn = *self.shared.max_turn.lock().unwrap();
        let waited = (|| -> Result<TurnAcc> {
            let mut queue = self.shared.outcomes.lock().unwrap();
            loop {
                if let Some(acc) = queue.pop_front() {
                    return Ok(acc);
                }
                if self.shared.dead.load(Ordering::SeqCst) {
                    return Err(Error::unknown(
                        "Pi process exited before the turn settled; outcome is unknown",
                    ));
                }
                let now = Instant::now();
                let last = *self.shared.last_activity.lock().unwrap();
                let idle_left = (last + idle_window).saturating_duration_since(now);
                if idle_left.is_zero() {
                    return Err(Error::unknown(format!(
                        "No provider event for {}s; outcome is unknown",
                        idle_window.as_secs()
                    )));
                }
                let max_left = max_turn.map(|cap| (start + cap).saturating_duration_since(now));
                if matches!(max_left, Some(d) if d.is_zero()) {
                    return Err(Error::unknown(format!(
                        "Turn exceeded turn_max_secs ({}s); provider outcome needs review",
                        max_turn.unwrap_or_default().as_secs()
                    )));
                }
                let interrupt_deadline = self
                    .shared
                    .interrupt_at
                    .lock()
                    .unwrap()
                    .map(|at| at + INTERRUPT_GRACE);
                if let Some(at) = interrupt_deadline {
                    if now >= at {
                        return Err(Error::unknown(
                            "No agent_settled after abort; provider outcome is unknown",
                        ));
                    }
                }
                let mut remaining = idle_left;
                if let Some(d) = max_left {
                    remaining = remaining.min(d);
                }
                if let Some(at) = interrupt_deadline {
                    remaining = remaining.min(at.saturating_duration_since(now));
                }
                let (guard, _) = self
                    .shared
                    .outcome_cv
                    .wait_timeout(queue, remaining.min(Duration::from_millis(250)))
                    .unwrap();
                queue = guard;
            }
        })();
        *self.shared.active_turn.lock().unwrap() = None;
        self.persist_pending_session_file();
        let mut acc = match waited {
            Ok(acc) => acc,
            Err(error) => {
                self.shared.turn_images.lock().unwrap().clear();
                return Err(error);
            }
        };
        if guarded {
            // The actor cannot dispatch its next kickoff until this returns.
            // Settlement has closed runtime admission. Clear any accepted but
            // unconsumed native input left by cancellation before a successor.
            // An uncertain cleanup fences the kickoff rather than risking replay.
            if let Err(error) = self.checked("clear_queue", json!({})) {
                self.shared.turn_images.lock().unwrap().clear();
                return Err(Error::unknown(format!(
                    "Pi native input cleanup was not confirmed: {error}"
                )));
            }
        }
        let interrupted_here = self.shared.interrupt_at.lock().unwrap().take().is_some();
        let master = self.shared.master.load(Ordering::SeqCst);
        let settled = settle_pi_turn(&mut acc, master, interrupted_here);
        if settled.limited {
            // Durable failure record. Tool bodies stay on the thread
            // entries already recorded; this event only classifies the
            // refusal and states that the turn was not replayed.
            self.shared.emit(
                "cadence/serialized_body_limited",
                &json!({"turn": turn_id, "replayed": false}),
            );
        }
        *self.shared.rejected_turn.lock().unwrap() = settled.reset_session.then(|| turn_id.clone());
        if !settled.reset_session {
            self.shared.turn_images.lock().unwrap().clear();
        }
        Ok(TurnResult {
            turn_id,
            status: settled.status.to_string(),
            text: acc.text.unwrap_or_default(),
            stop_reason: acc.stop,
            error: settled.error,
        })
    }

    /// Slice 1 brokers no provider-initiated requests — extension UI
    /// dialogs are auto-cancelled and recorded.
    fn respond(&self, _request_id: &Value, _result: Value) -> Result<()> {
        Err(Error::rejected(
            "managed pi endpoints broker no requests in slice 1 — extension UI \
             dialogs are auto-cancelled and recorded as pi_ui_request events",
        ))
    }

    /// Pi's own `abort` — the turn ends with `stopReason:"aborted"`
    /// then `agent_settled`; the waiter bounds the hang to
    /// `INTERRUPT_GRACE`. The write never blocks; only when stdin is
    /// gone, full or busy does it fall back to SIGINT on the provider's
    /// own process group.
    fn interrupt(&self) {
        *self.shared.interrupt_at.lock().unwrap() = Some(Instant::now());
        let transport = self.transport.read().unwrap().clone();
        if transport.try_send(json!({"type": "abort"})).is_err() {
            transport.interrupt();
        }
    }

    /// Interrupt `turn_id` only while it is the turn in flight.
    fn interrupt_turn(
        &self,
        turn_id: &str,
        _settle: &dyn Fn() -> Result<bool>,
    ) -> Result<super::InterruptOutcome> {
        // Held across the send: `run_turn` clears the active turn under
        // this lock, so an interrupt can never land on the next turn.
        let active = self.shared.active_turn.lock().unwrap();
        if active.as_deref() != Some(turn_id) {
            return Ok(super::InterruptOutcome::NotRunning);
        }
        self.interrupt();
        Ok(super::InterruptOutcome::Delivered)
    }

    fn native_turn_steering(&self) -> bool {
        self.shared.guard_ready.load(Ordering::SeqCst) && !self.shared.dead.load(Ordering::SeqCst)
    }

    fn steer_turn(
        &self,
        turn_id: &str,
        text: &str,
        client_message_id: &str,
    ) -> Result<super::SteerOutcome> {
        if !self.native_turn_steering() {
            return Err(Error::rejected(
                "Pi runtime has no verified turn-input guard",
            ));
        }
        let active = self.shared.active_turn.lock().unwrap();
        if active.as_deref() != Some(turn_id) {
            return Ok(super::SteerOutcome::NotRunning);
        }
        let proof = self.guard_command("steer", turn_id, client_message_id, Some(text))?;
        match proof.get("outcome").and_then(Value::as_str) {
            Some("queued") => Ok(super::SteerOutcome::Queued),
            Some("skipped_inactive") => Ok(super::SteerOutcome::NotRunning),
            Some("rejected") => Err(Error::rejected("Pi runtime refused turn-bound guidance")),
            _ => Err(Error::unknown(
                "Unrecognized Pi runtime turn-input disposition",
            )),
        }
    }

    /// CAD-551: the operator's provider-session verbs. `stop` rides the
    /// daemon's `interrupt` path rather than this one.
    fn session_commands(&self) -> &'static [&'static str] {
        &[
            "state", "stats", "models", "model", "levels", "effort", "compact", "new", "stop",
        ]
    }

    fn session_command(&self, command: &str, arg: Option<&str>) -> Result<Value> {
        match command {
            "state" => self.checked("get_state", json!({})),
            "stats" => self.checked("get_session_stats", json!({})),
            "models" => self.checked("get_available_models", json!({})),
            "levels" => self.checked("get_available_thinking_levels", json!({})),
            // Bare `/model` lists — the same answer `models` gives.
            "model" => match arg {
                Some(a) => self.session_set_model(a),
                None => self.checked("get_available_models", json!({})),
            },
            // Bare `/effort`: the levels plus the live one.
            "effort" => match arg {
                Some(a) => self.session_set_effort(a),
                None => {
                    let levels = self.checked("get_available_thinking_levels", json!({}))?;
                    let state = self.checked("get_state", json!({}))?;
                    Ok(json!({
                        "levels": levels.get("levels").cloned().unwrap_or(Value::Null),
                        "current": state.get("thinkingLevel").cloned().unwrap_or(Value::Null),
                    }))
                }
            },
            "compact" => self.checked("compact", json!({})),
            "new" => {
                let out = self.checked("new_session", json!({}))?;
                // The session id changed — answer the fresh state so the
                // caller's header lands on it.
                let state = self.checked("get_state", json!({}))?;
                Ok(json!({"new_session": out, "state": state}))
            }
            other => Err(Error::rejected(format!(
                "the '{other}' command is not supported by pi"
            ))),
        }
    }

    /// CAD-1076: a master session whose history the provider refuses
    /// stays refused on every later call, so the turn it refused before
    /// any work is answered with a fresh provider session (once).
    fn reset_rejected_session(&self, result: &TurnResult) -> Result<bool> {
        let mut rejected = self.shared.rejected_turn.lock().unwrap();
        if rejected.as_deref() != Some(result.turn_id.as_str()) {
            return Ok(false);
        }
        *rejected = None;
        drop(rejected);
        // A reset that did not happen is no reset: the turn keeps the
        // provider's own error, and the daemon does not retry.
        if let Err(e) = self.checked("new_session", json!({})) {
            self.shared.turn_images.lock().unwrap().clear();
            self.shared.emit(
                "cadence/pi_session_reset_failed",
                &json!({"turn": result.turn_id, "error": e.to_string()}),
            );
            return Ok(false);
        }
        Ok(true)
    }

    fn disconnected(&self) -> bool {
        self.transport.read().unwrap().disconnected()
    }

    /// EOF on stdin is a clean shutdown to `pi --mode rpc`; the
    /// transport's TERM→KILL sequence covers a stubborn child. The
    /// owner-initiated teardown marks the endpoint dead itself — the
    /// reader's trailing EOF is then a tagged stale disconnect that can
    /// never kill a later `open` (I4).
    fn close(&self) {
        self.shared.review_gateway.lock().unwrap().take();
        let transport = self.transport.read().unwrap().clone();
        transport.close_stdin();
        // A console attachment has no local child; its reader thread observes
        // EOF once the owner closes the console.
        transport.wait_exit(Duration::from_secs(3));
        transport.close();
        self.persist_pending_session_file();
        self.shared.on_disconnect();
        // CAD-1085: detach first, then stop exactly this agent's owned runtime.
        let attached = self.protected_caller.lock().unwrap().take();
        let uid = self.protected_agent_uid.lock().unwrap().take();
        if attached.is_some() {
            if let (Some(uid), Ok(provider)) =
                (uid, crate::daemon::protected_runtime::console_provider())
            {
                provider.stop_agent(&uid, "agent closed");
            }
        }
    }
}

mod identity;
use identity::OpenIdentityCtx;

#[cfg(all(test, debug_assertions, unix))]
mod cad1553_company_authority_acceptance;

#[cfg(test)]
mod tests;
