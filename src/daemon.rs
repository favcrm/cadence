//! Persistent local controller: Unix-socket server + one actor per agent.
//!
//! The socket lives in a 0700 state directory and accepts only same-UID
//! peers (`SO_PEERCRED`). That establishes same-user access — it is not a
//! hostile same-user isolation boundary. Slot RPCs additionally bind
//! caller identity to the connection (CAD-113): the peer pid's /proc
//! ancestry must reach a registered pane, or the call is refused.
//!
//! Each registered agent gets one actor thread that owns its provider
//! adapter and serializes turns. The daemon relaunches enabled actors on
//! start — except actors fenced by an `unknown` in-flight attempt, which
//! stay in `attention` until a human reconciles them.

// CAD-534: existing RPC handlers keep their paths. This facade owns the
// public types and shared imports; boot, dispatch, state, and actor
// supervision live in the private modules below.

use cadence_agent::daemon::{
    app_team_state, delivery_classifier, monitor_scope, screen_frame, social_effect_id,
};

#[path = "daemon/activity_rpc.rs"]
mod activity_rpc;
#[path = "daemon/actor.rs"]
mod actor;
#[path = "daemon/agent_wait.rs"]
mod agent_wait;
#[path = "daemon/agents_rpc.rs"]
mod agents_rpc;
#[path = "daemon/answer_rpc.rs"]
mod answer_rpc;
#[path = "daemon/app_assistant_rpc.rs"]
mod app_assistant_rpc;
#[path = "daemon/app_assistant_social.rs"]
mod app_assistant_social;
#[path = "daemon/app_audiences_rpc.rs"]
mod app_audiences_rpc;
#[path = "daemon/app_bindings_rpc.rs"]
mod app_bindings_rpc;
#[path = "daemon/app_capabilities_rpc.rs"]
mod app_capabilities_rpc;
#[path = "daemon/app_chat_rpc.rs"]
mod app_chat_rpc;
#[path = "daemon/app_content_rpc.rs"]
mod app_content_rpc;
#[path = "daemon/app_contexts_rpc.rs"]
mod app_contexts_rpc;
#[path = "daemon/app_effects_rpc.rs"]
pub(crate) mod app_effects_rpc;
#[path = "daemon/app_explorer_rpc.rs"]
mod app_explorer_rpc;
#[path = "daemon/app_image_jobs.rs"]
mod app_image_jobs;
#[path = "daemon/app_media_rpc.rs"]
mod app_media_rpc;
#[path = "daemon/app_record_actions_rpc.rs"]
mod app_record_actions_rpc;
#[path = "daemon/app_works_rpc.rs"]
mod app_works_rpc;
#[path = "daemon/hosted_assignments.rs"]
mod hosted_assignments;
#[cfg(feature = "test-seam")]
pub use app_image_jobs::test_probe as image_job_probe;
#[path = "daemon/app_calendar_query.rs"]
mod app_calendar_query;
#[path = "daemon/app_records_rpc.rs"]
mod app_records_rpc;
#[path = "daemon/app_routines_list.rs"]
mod app_routines_list;
#[path = "daemon/app_runs_rpc.rs"]
mod app_runs_rpc;
#[path = "daemon/app_screen_services_rpc.rs"]
mod app_screen_services_rpc;
#[cfg(feature = "test-seam")]
#[path = "daemon/test_events.rs"]
pub mod test_events;

#[path = "daemon/app_screens_rpc.rs"]
mod app_screens_rpc;
#[path = "daemon/app_social_drafts_rpc.rs"]
mod app_social_drafts_rpc;
#[path = "daemon/app_teams_rpc.rs"]
pub(crate) mod app_teams_rpc;
#[path = "daemon/app_tools_rpc.rs"]
mod app_tools_rpc;
#[path = "daemon/approvals_rpc.rs"]
mod approvals_rpc;
#[path = "daemon/area_rpc.rs"]
mod area_rpc;
#[path = "daemon/business_templates_rpc.rs"]
mod business_templates_rpc;
#[cfg(all(test, feature = "test-seam"))]
#[path = "daemon/cad811_installed_crm_qa_fixture.rs"]
mod cad811_installed_crm_qa_fixture;
#[path = "daemon/company_zone_rpc.rs"]
mod company_zone_rpc;
#[path = "daemon/delivery_envelope.rs"]
mod delivery_envelope;
#[path = "daemon/routines_rpc.rs"]
mod routines_rpc;
#[path = "daemon/status_rpc.rs"]
mod status_rpc;

use delivery_envelope::{
    app_hint_envelope, app_hint_notice, attachments_envelope, delivery_envelope, thread_app,
    thread_attachments, thread_refs, visual_delivery_bytes,
};

#[path = "daemon/artifacts_rpc.rs"]
mod artifacts_rpc;
#[cfg(all(test, feature = "test-seam"))]
#[path = "daemon/cad1482_independent_media_refusal.rs"]
mod cad1482_independent_media_refusal;
#[path = "daemon/caller_rule.rs"]
mod caller_rule;
#[path = "daemon/chat_files_rpc.rs"]
mod chat_files_rpc;
#[path = "daemon/checkup.rs"]
mod checkup;
#[path = "daemon/cli_rpc.rs"]
mod cli_rpc;
#[cfg(all(test, feature = "test-seam"))]
#[path = "daemon/wiki_trash_guard_acceptance.rs"]
mod wiki_trash_guard_acceptance;
#[cfg(all(test, feature = "cli-runtime-test"))]
pub(crate) use cli_rpc::prime_jwks_for_test as prime_cli_jwks_for_test;
#[cfg(all(test, feature = "test-seam"))]
#[path = "daemon/board_producer_golden.rs"]
mod board_producer_golden;
/// CAD-1913: independent adversarial acceptance for planned-path lesson
/// selection, project isolation and secret non-disclosure at the issue/job
/// delivery seam. Test-only registration; production carries neither.
/// CAD-1932: reviewer-owned refusal acceptance for the non-records drawer
/// parent proof. Test-only registration.
#[path = "daemon/cloud_agent_rpc.rs"]
mod cloud_agent_rpc;
#[path = "daemon/connection_test.rs"]
mod connection_test;
#[path = "daemon/connections_rpc.rs"]
mod connections_rpc;
#[cfg(all(feature = "test-seam", target_os = "linux", target_arch = "x86_64"))]
#[path = "daemon/credential_entry_fixture.rs"]
mod credential_entry_fixture;
#[cfg(all(target_os = "linux", target_arch = "x86_64"))]
#[path = "daemon/credential_entry_rpc.rs"]
mod credential_entry_rpc;
/// CAD-1128: the `connection_custody_*` operator verbs.
#[path = "daemon/custody_rpc.rs"]
pub(crate) mod custody_rpc;
#[path = "daemon/native_model_turn/mod.rs"]
pub(crate) mod native_model_turn;
#[cfg(all(target_os = "linux", target_arch = "x86_64"))]
#[path = "daemon/protected_connections.rs"]
pub(crate) mod protected_connections;
#[cfg(all(feature = "test-seam", target_os = "linux", target_arch = "x86_64"))]
#[doc(hidden)]
pub use credential_entry_fixture::configure_credential_entry_fixture;
#[cfg(all(target_os = "linux", target_arch = "x86_64"))]
#[path = "daemon/protected_management_rpc.rs"]
mod protected_management_rpc;
// the frozen acceptance check and its genuine fixture.
// Both compile only under `test-seam`; production carries neither.
#[path = "daemon/assistant_memory.rs"]
mod assistant_memory;
#[path = "daemon/assistant_memory_tidy.rs"]
mod assistant_memory_tidy;
#[cfg(all(test, feature = "test-seam"))]
#[path = "daemon/automatic_upgrade_consent.rs"]
mod automatic_upgrade_consent;
#[path = "daemon/bootstrap_files.rs"]
mod bootstrap_files;
#[path = "daemon/business_rpc.rs"]
mod business_rpc;
#[cfg(all(test, unix, feature = "test-seam"))]
#[path = "daemon/cached_return_tests.rs"]
mod cached_return_tests;
#[cfg(all(test, unix, feature = "test-seam"))]
#[path = "daemon/cad1128_canary_fx.rs"]
mod cad1128_canary_fx;
#[cfg(all(test, unix, feature = "test-seam"))]
#[path = "daemon/campaign_canary_tests.rs"]
mod campaign_canary_tests;
#[path = "daemon/conversations_rpc.rs"]
mod conversations_rpc;
#[path = "daemon/crm_send_rpc.rs"]
mod crm_send_rpc;
#[path = "daemon/crm_smtp_rpc.rs"]
mod crm_smtp_rpc;
#[cfg(all(test, unix, feature = "test-seam"))]
#[path = "daemon/custody_acceptance_fixture.rs"]
pub(crate) mod custody_acceptance_fixture;
#[cfg(all(test, unix, feature = "test-seam"))]
#[path = "daemon/custody_security_r2.rs"]
mod custody_security_r2;
#[path = "daemon/delivery_requirements_rpc.rs"]
mod delivery_requirements_rpc;
#[path = "daemon/delivery_rpc.rs"]
mod delivery_rpc;
#[path = "daemon/dispatch_rpc.rs"]
mod dispatch_rpc;
#[path = "daemon/effect_rpc.rs"]
mod effect_rpc;
#[cfg(all(test, feature = "test-seam"))]
#[path = "daemon/endpoints_gate_test.rs"]
mod endpoints_gate_test;
#[path = "daemon/endpoints_rpc.rs"]
mod endpoints_rpc;
#[path = "daemon/form_rpc.rs"]
mod form_rpc;
#[path = "daemon/hire_rpc.rs"]
mod hire_rpc;
#[path = "daemon/human_current.rs"]
mod human_current;
#[path = "daemon/human_threads_rpc.rs"]
mod human_threads_rpc;
#[path = "daemon/idea_rpc.rs"]
mod idea_rpc;
#[path = "daemon/identity.rs"]
mod identity;
#[path = "daemon/job_kickoff.rs"]
mod job_kickoff;
#[doc(hidden)]
#[path = "daemon/jobs_rpc.rs"]
pub mod jobs_rpc;
#[path = "daemon/lane_relaunch.rs"]
mod lane_relaunch;
#[path = "daemon/lane_rpc.rs"]
mod lane_rpc;
#[path = "daemon/master_rpc.rs"]
mod master_rpc;
#[path = "daemon/master_session_rpc.rs"]
mod master_session_rpc;
#[path = "daemon/master_status_rpc.rs"]
mod master_status_rpc;
#[path = "daemon/master_wake.rs"]
mod master_wake;
#[path = "daemon/members_rpc.rs"]
mod members_rpc;
#[path = "daemon/memory_rpc.rs"]
mod memory_rpc;
#[path = "daemon/messages_rpc.rs"]
mod messages_rpc;
#[path = "daemon/models_rpc.rs"]
mod models_rpc;
#[path = "daemon/monitors_rpc.rs"]
pub(crate) mod monitors_rpc;
#[path = "daemon/needs_rpc.rs"]
mod needs_rpc;
#[path = "daemon/next_action.rs"]
mod next_action;
#[path = "daemon/notify_driver.rs"]
mod notify_driver;
#[path = "daemon/operator_rpc.rs"]
mod operator_rpc;
#[path = "daemon/plans_rpc.rs"]
mod plans_rpc;
#[path = "daemon/platform_rpc.rs"]
mod platform_rpc;
#[path = "daemon/pm_activity_rpc.rs"]
mod pm_activity_rpc;
#[path = "daemon/portable_replace_rpc.rs"]
mod portable_replace_rpc;
#[path = "daemon/private_delivery_proof.rs"]
mod private_delivery_proof;
#[path = "daemon/private_delivery_recording.rs"]
mod private_delivery_recording;
#[cfg(all(target_os = "linux", target_arch = "x86_64"))]
#[path = "daemon/protected_runtime.rs"]
pub(crate) mod protected_runtime;
#[cfg(not(all(target_os = "linux", target_arch = "x86_64")))]
#[path = "daemon/protected_runtime_stub.rs"]
pub(crate) mod protected_runtime;
#[path = "daemon/pty_kill.rs"]
mod pty_kill;
#[path = "daemon/public_membership.rs"]
mod public_membership;
#[cfg(any(test, feature = "test-seam"))]
#[doc(hidden)]
pub use public_membership::MembershipMode as TestMembershipMode;
/// Read by the `test-seam` HTTP acceptance fixtures only, which is why the
/// re-export carries the same gate as the modules that import it.
#[cfg(feature = "test-seam")]
#[doc(hidden)]
pub use public_membership::NativeContext as TestNativeMembershipContext;
/// CAD-2215: opaque agent-event positions for every non-operator reader.
#[path = "daemon/agent_events_opaque.rs"]
mod agent_events_opaque;
/// CAD-2215: opaque job-event positions for every non-operator reader.
#[path = "daemon/job_events_opaque.rs"]
mod job_events_opaque;
#[path = "daemon/recovery_rpc.rs"]
mod recovery_rpc;
#[path = "daemon/requests_rpc.rs"]
mod requests_rpc;
#[path = "daemon/review_evidence_rpc.rs"]
mod review_evidence_rpc;
use cadence_agent::daemon::scoped_cursor;
use cadence_agent::daemon::scoped_cursor_config;
#[path = "daemon/serve.rs"]
mod serve;
#[path = "daemon/settings_rpc.rs"]
mod settings_rpc;
#[path = "daemon/slots_rpc.rs"]
mod slots_rpc;
#[path = "daemon/social_connect_rpc.rs"]
mod social_connect_rpc;
#[path = "daemon/social_publish_driver.rs"]
mod social_publish_driver;
#[path = "daemon/social_publish_rpc.rs"]
mod social_publish_rpc;
#[path = "daemon/social_publish_start.rs"]
mod social_publish_start;
#[cfg(all(target_os = "linux", target_arch = "x86_64"))]
use cadence_agent::daemon::supervisor_grant;
#[cfg(any(test, feature = "test-seam"))]
static ASSISTANT_FLAG_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

/// Holds `HOSTED_CADENCE_ASSISTANT_ENABLED="true"` under
/// [`ASSISTANT_FLAG_LOCK`] for the guard's lifetime, restoring the prior
/// value (or absence) on drop.
#[cfg(any(test, feature = "test-seam"))]
#[doc(hidden)]
pub struct AssistantFlagOn {
    _lock: std::sync::MutexGuard<'static, ()>,
    previous: Option<std::ffi::OsString>,
}

#[cfg(any(test, feature = "test-seam"))]
impl AssistantFlagOn {
    /// Arms the rollout flag for ONE enabled-path test. Panics on poison
    /// would hide a failing sibling's report — recover and still fail.
    #[doc(hidden)]
    pub fn arm() -> Self {
        let lock = ASSISTANT_FLAG_LOCK
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        let previous = std::env::var_os("HOSTED_CADENCE_ASSISTANT_ENABLED");
        std::env::set_var("HOSTED_CADENCE_ASSISTANT_ENABLED", "true");
        Self {
            _lock: lock,
            previous,
        }
    }
}

#[cfg(any(test, feature = "test-seam"))]
impl Drop for AssistantFlagOn {
    fn drop(&mut self) {
        match self.previous.take() {
            Some(v) => std::env::set_var("HOSTED_CADENCE_ASSISTANT_ENABLED", v),
            None => std::env::remove_var("HOSTED_CADENCE_ASSISTANT_ENABLED"),
        }
    }
}

#[cfg(all(not(test), feature = "test-seam"))]
#[doc(hidden)]
pub mod team_assistants_refusal {
    pub use super::AssistantFlagOn;
}

#[cfg(all(test, feature = "test-seam"))]
#[path = "daemon/team_assistants_refusal.rs"]
pub(crate) mod team_assistants_refusal;
#[path = "daemon/test_queue_rpc.rs"]
mod test_queue_rpc;
#[path = "daemon/thread_search_rpc.rs"]
mod thread_search_rpc;
#[path = "daemon/threads_rpc.rs"]
mod threads_rpc;
#[path = "daemon/timers.rs"]
mod timers;
#[path = "daemon/topics_rpc.rs"]
mod topics_rpc;
#[path = "daemon/turn_project.rs"]
mod turn_project;
#[path = "daemon/unattended.rs"]
mod unattended;
#[path = "daemon/unattended_landing.rs"]
mod unattended_landing;
#[path = "daemon/watch.rs"]
mod watch;
#[path = "daemon/whatsapp_copilot.rs"]
mod whatsapp_copilot;
#[path = "daemon/whatsapp_rpc.rs"]
mod whatsapp_rpc;
#[path = "daemon/wiki_rpc.rs"]
mod wiki_rpc;

#[path = "daemon/agent_view.rs"]
mod agent_view;
#[path = "daemon/boot.rs"]
mod boot;
#[path = "daemon/dispatch.rs"]
mod dispatch;
#[path = "daemon/options.rs"]
mod options;
#[path = "daemon/state.rs"]
mod state;
#[path = "daemon/supervisor.rs"]
mod supervisor;
#[path = "daemon/turn_context.rs"]
mod turn_context;
#[path = "daemon/turn_payload.rs"]
mod turn_payload;
#[path = "daemon/turn_redaction.rs"]
mod turn_redaction;

pub use boot::serve_with;
pub use options::ServeOptions;
pub use supervisor::{
    format_unknown_fence, ordinary_terminal_kickoff_attention, unknown_fence_detail,
    unknown_kickoff_attention,
};

#[cfg(all(test, feature = "test-seam"))]
use turn_redaction::{redact_tokens, withhold_all_turn_ids};

use self::caller_rule::{AgentCaller, AgentMutation};
use crate::adapter;
use crate::adapter::registry;
use crate::adapter::ProviderAdapter;
use crate::adapter::ProviderEnv;
use crate::adapter::ProviderRequest;
use crate::adapter::TurnResult;
use crate::client;
use crate::error::Error;
use crate::error::Result;
use crate::peer::unmatched_caller;
use crate::proto;
use crate::slots::SlotConfig;
use crate::slots::Slots;
use crate::store;
use crate::store::Agent;
use crate::store::Message;
use crate::store::Store;
use crate::store::Take;
use crate::store::{
    unknown_inspect_lead, unknown_recovery_note, AGENT_GC_RECORDS_ONLY, UNKNOWN_GENERIC_REASON,
};
use serde_json::json;
use serde_json::Value;
use std::collections::HashMap;
use std::collections::HashSet;
use std::io::BufRead;
use std::os::unix::net::UnixListener;
use std::path::Path;
use std::path::PathBuf;
use std::sync::atomic::AtomicBool;
use std::sync::atomic::AtomicI64;
use std::sync::atomic::AtomicU64;
use std::sync::atomic::Ordering;
use std::sync::Arc;
use std::sync::Barrier;
use std::sync::Condvar;
use std::sync::Mutex;
use std::thread;
use std::time::Duration;
use std::time::Instant;
use uuid::Uuid;

/// The operator-price refusal predicate shared with the board HTTP server.
#[doc(hidden)]
pub use app_capabilities_rpc::operator_price_refusal;
/// CAD-339: the daemon methods a master connection may call.
pub use master_rpc::MASTER_ALLOWED;
#[doc(hidden)]
pub use screen_frame::{
    render_checked_package_frame_html, render_frame_html, SCREEN_KIT_CSS, SCREEN_KIT_VERSION,
};

/// A `(Mutex, Condvar)` pair used for queue/event wakeups.
///
/// `notify_all` bumps a generation. A waiter that samples
/// [`ticket`](Self::ticket) *before* its condition check, then
/// [`wait_if_unchanged`](Self::wait_if_unchanged), does not lose a
/// notify that lands in the gap — this condvar stores no permit on
/// its own.
pub struct Notify {
    lock: Mutex<u64>,
    cv: Condvar,
}

/// Grace period for a cooperative stop before the transport is force-closed.
const STOP_GRACE: Duration = Duration::from_secs(3);

/// How long an idle actor waits on an empty queue before it looks
/// again. Enqueues wake it at once; this is the backstop.
const IDLE_POLL: Duration = Duration::from_secs(5);

/// The clock `settle_social_send` waits by — time source and sleep in
/// one seam so a fixture advances both together. Production is the
/// wall clock; never set from RPC, PM or env.
pub trait AppSettleClock: Send + Sync {
    fn now(&self) -> Instant;
    fn wait(&self, step: Duration);
}

struct WallSettleClock;

impl AppSettleClock for WallSettleClock {
    fn now(&self) -> Instant {
        Instant::now()
    }
    fn wait(&self, step: Duration) {
        thread::sleep(step);
    }
}

/// How long a pty actor waits before retrying a requeued delivery: a
/// render-miss requeue waits this long, a gate refusal backs off from it
/// (×1, ×2, ×4, capped at ×6 — 5 → 10 → 20 → 30s). Claims and inbox
/// arrivals still wake either wait early. `CADENCE_PTY_RETRY_SECS`
/// overrides it per daemon — tests shrink it (see [`parse_pty_retry_base`]).
const PTY_RETRY_BASE: Duration = Duration::from_secs(5);

/// `CADENCE_PTY_RETRY_SECS` bounds. The floor keeps a busy pane's gate
/// from becoming a tight probe loop; the ceiling keeps a typo from
/// parking deliveries for hours.
const PTY_RETRY_MIN_SECS: f64 = 0.1;

const PTY_RETRY_MAX_SECS: f64 = 3600.0;

/// The pty retry base from `CADENCE_PTY_RETRY_SECS`: unset is the 5s
/// default; a number of seconds in [0.1, 3600] is used as is; anything
/// else (0, negative, NaN, inf, out of range, not a number) is refused
/// with the reason, and the caller falls back to the default.
fn parse_pty_retry_base(raw: Option<&str>) -> std::result::Result<Duration, String> {
    let Some(raw) = raw else {
        return Ok(PTY_RETRY_BASE);
    };
    let secs: f64 = raw
        .trim()
        .parse()
        .map_err(|_| format!("CADENCE_PTY_RETRY_SECS={raw:?} is not a number of seconds"))?;
    if !(PTY_RETRY_MIN_SECS..=PTY_RETRY_MAX_SECS).contains(&secs) {
        return Err(format!(
            "CADENCE_PTY_RETRY_SECS={raw:?} is outside [{PTY_RETRY_MIN_SECS}, {PTY_RETRY_MAX_SECS}]s"
        ));
    }
    Ok(Duration::from_secs_f64(secs))
}

/// Gate-refusal back-off before retry number `waits` (0-based): base ×1,
/// ×2, ×4, then capped at ×6 — 5 → 10 → 20 → 30 → 30s at the default.
fn gate_backoff(base: Duration, waits: u32) -> Duration {
    (base * (1u32 << waits.min(3))).min(base * 6)
}

/// The daemon's own event stream — `wal_checkpointed` lands here.
/// Readable via `cadence events daemon`; not a sendable alias.
const DAEMON_ALIAS: &str = Store::DAEMON_STREAM;

use store::APPROVAL_RECORDED_VIA;

/// Who a model-defaults change is recorded as: the only caller
/// `model_defaults_set` accepts (CAD-337).
const MODEL_DEFAULTS_ATTRIBUTION: &str = "operator";

/// The lane an operator-launched runner is accounted to — not a valid
/// alias, so it never collides with an agent's.
const OPERATOR_LANE: &str = "(operator)";

struct PendingRequest {
    alias: String,
    id: Value,
    method: String,
    params: Value,
}

/// Per-agent control surface shared by dispatch and the actor thread.
struct AgentCtl {
    /// The actor's live adapter, published before `open` so a stop can
    /// force-close it even while initialization is still in flight.
    adapter: Mutex<Option<Arc<dyn ProviderAdapter>>>,
    wake: Notify,
    thread: Mutex<Option<crate::thread_budget::Budgeted<()>>>,
    /// Stall-watch state for the in-flight turn — updated by provider
    /// events, the turn-start hook and the watch's own sampling.
    stall: Mutex<StallWatch>,
    /// A Devin cloud turn is held: its message is `unknown` while the
    /// session may still be working. Any exit then detaches instead of
    /// closing, so a stop does not archive the session the operator's
    /// reconcile has to inspect.
    cloud_held: AtomicBool,
}

impl AgentCtl {
    /// Fold a fresh proof of life into the watch's clock.
    fn bump_activity(&self) {
        self.stall.lock().unwrap().activity = Instant::now();
    }
}

/// Alias ownership: an alias is owned while an actor ctl exists OR while
/// a stop reservation is held. The reservation covers the whole stop —
/// interrupt through the final state write — so a resume can never start
/// a new actor generation underneath a finishing stop.
#[derive(Default)]
struct Lifecycle {
    agents: HashMap<String, Arc<AgentCtl>>,
    stopping: HashSet<String>,
    /// Single-use admission for a newly assigned OMP review. Never restored
    /// from an agent row, an ordinary resume, or a daemon restart.
    review_starts: HashSet<String>,
    review_turns: HashMap<String, ReviewTurnGrant>,
}

#[derive(Clone, PartialEq, Eq)]
struct ReviewAuthority {
    binding: crate::local_assignment::reporting::HostedBindingTarget,
    issue_id: String,
    profile_id: String,
    review_id: String,
    review_target: String,
}

struct ReviewTurnGrant {
    message: String,
    text: String,
    authority: Option<ReviewAuthority>,
    consumed: bool,
}

impl Lifecycle {
    fn owned(&self, alias: &str) -> bool {
        self.agents.contains_key(alias) || self.stopping.contains(alias)
    }
}

/// Drops the caller's stop reservation on scope exit. Only the stop
/// that inserted the reservation ever holds this guard — overlapping
/// stops are rejected before mutation.
struct StopReservation<'a> {
    lifecycle: &'a Mutex<Lifecycle>,
    alias: &'a str,
}

impl Drop for StopReservation<'_> {
    fn drop(&mut self) {
        self.lifecycle.lock().unwrap().stopping.remove(self.alias);
    }
}

/// generation, pane pid, native session — one row per live PTY alias.
type ShutdownFacts = HashMap<String, (String, u32, String)>;

/// CAD-XXXX test seam: the platform membership lookup
/// `current_public_hash_from` calls when `membership_lookup_for_test` is
/// set — hash, subject, company, instance in, the fresh role answer or an
/// outage error out. Never constructed outside `#[cfg(test)]`.
#[cfg(any(test, feature = "test-seam"))]
#[doc(hidden)]
pub type MembershipLookupForTest = Box<
    dyn Fn(&str, &str, &str, &str) -> Result<Option<crate::board_identity::Role>> + Send + Sync,
>;
#[cfg(any(test, feature = "test-seam"))]
#[doc(hidden)]
pub type MembershipLookupForFixture = Arc<
    dyn Fn(&str, &str, &str, &str) -> Result<Option<crate::board_identity::Role>> + Send + Sync,
>;

/// Test-only witness for outcomes from the real joined request worker.
#[cfg(any(test, feature = "test-seam"))]
#[doc(hidden)]
pub type AssistRequestSweepObserver = Arc<dyn Fn(&str, &str) + Send + Sync>;

/// Test-only witness for a granted forward read's admission snapshot.
#[cfg(any(test, feature = "test-seam"))]
#[doc(hidden)]
pub type AppGrantForwardSnapshotHook = Arc<dyn Fn(&str) + Send + Sync>;

/// Test-only witness after a scoped job-event page is selected.
#[cfg(any(test, feature = "test-seam"))]
#[doc(hidden)]
pub type JobEventsSnapshotHook = Arc<dyn Fn(&str) + Send + Sync>;

/// Test-only witness after a scoped agent-event page's visible rows are
/// selected and before the reader is re-proved.
#[cfg(any(test, feature = "test-seam"))]
#[doc(hidden)]
pub type AgentEventsSelectedHook = Arc<dyn Fn(&str, &[crate::store::Event]) + Send + Sync>;

/// Test-only witness after monitor rows are selected and before reproof.
#[cfg(any(test, feature = "test-seam"))]
#[doc(hidden)]
pub type MonitorReadSnapshotHook = Arc<dyn Fn(&str) + Send + Sync>;

/// Test-only witness inside the scoped acknowledgement critical section:
/// after the tracker and enrollment guards are held and immediately before
/// the authoritative store write transaction opens (no store mutex/tx held).
#[cfg(any(test, feature = "test-seam"))]
#[doc(hidden)]
pub type MonitorAckWriterHook = Arc<dyn Fn() + Send + Sync>;

/// Test-only witness at a job or task detail's selected snapshot. `job_show`
/// and `task_show` pass their own id after assembly; `task_show` also reports
/// `task_show_kickoff` between admitting a kickoff and reading that task's
/// messages, which is the only window where the kickoff is in hand alone.
#[cfg(any(test, feature = "test-seam"))]
#[doc(hidden)]
pub type JobDetailSnapshotHook = Arc<dyn Fn(&str, &str) + Send + Sync>;

/// Test-only witness after a scoped `agent_list` page's rows, profiles and
/// visible-running set are built and before the post-selection reproof.
#[cfg(any(test, feature = "test-seam"))]
#[doc(hidden)]
pub type AgentListSelectedHook = Arc<dyn Fn() + Send + Sync>;

/// Test-only witness after a scoped `agent_show` projection is complete —
/// agent row, messages, `context_message` digest and task bindings — and
/// before the authority and cloud reproof; receives the resolved alias.
#[cfg(any(test, feature = "test-seam"))]
#[doc(hidden)]
pub type AgentShowSelectedHook = Arc<dyn Fn(&str) + Send + Sync>;

pub struct Shared {
    pub store: Arc<Store>,
    #[cfg(feature = "test-seam")]
    cloud_projection_observer: Option<CloudProjectionObserver>,
    #[cfg(feature = "test-seam")]
    agent_thread_batch_observer: Option<AgentThreadBatchObserver>,
    #[cfg(feature = "test-seam")]
    wait_baseline_observer: Option<WaitBaselineObserver>,
    #[cfg(feature = "test-seam")]
    wait_scan_observer: Option<WaitBaselineObserver>,
    /// CAD-2215 acceptance scaffolding (see
    /// [`ServeOptions::master_state_ignore_relay`]); test builds only.
    #[cfg(any(test, feature = "test-seam"))]
    master_state_ignore_relay: bool,
    /// CAD-2215 acceptance scaffolding for `job_list` (see
    /// [`ServeOptions::job_list_ignore_relay`]); test builds only.
    #[cfg(any(test, feature = "test-seam"))]
    job_list_ignore_relay: bool,
    /// CAD-2215 acceptance scaffolding for `thread_read` (see
    /// [`ServeOptions::thread_read_ignore_relay`]); test builds only.
    #[cfg(any(test, feature = "test-seam"))]
    thread_read_ignore_relay: Option<Arc<AtomicBool>>,
    #[cfg(any(test, feature = "test-seam"))]
    member_history_page_fault: Option<Arc<std::sync::atomic::AtomicU8>>,
    #[cfg(any(test, feature = "test-seam"))]
    human_room_page_fault: Option<Arc<std::sync::atomic::AtomicU8>>,
    /// Test-only bitmask: LIST=1, SHOW=2, EVENTS=4 ignore relay proof.
    #[cfg(any(test, feature = "test-seam"))]
    agent_reads_ignore_relay: Option<Arc<std::sync::atomic::AtomicU8>>,
    #[cfg(any(test, feature = "test-seam"))]
    assist_request_sweep_observer: Option<AssistRequestSweepObserver>,
    #[cfg(any(test, feature = "test-seam"))]
    app_grant_forward_snapshot_hook: Option<AppGrantForwardSnapshotHook>,
    #[cfg(any(test, feature = "test-seam"))]
    job_events_snapshot_hook: Option<JobEventsSnapshotHook>,
    #[cfg(any(test, feature = "test-seam"))]
    agent_events_selected_hook: Option<AgentEventsSelectedHook>,
    #[cfg(any(test, feature = "test-seam"))]
    monitor_read_snapshot_hook: Option<MonitorReadSnapshotHook>,
    #[cfg(any(test, feature = "test-seam"))]
    monitor_ack_writer_hook: Option<MonitorAckWriterHook>,
    #[cfg(any(test, feature = "test-seam"))]
    job_detail_snapshot_hook: Option<JobDetailSnapshotHook>,
    #[cfg(any(test, feature = "test-seam"))]
    job_list_snapshot_hook: Option<JobDetailSnapshotHook>,
    #[cfg(any(test, feature = "test-seam"))]
    agent_list_selected_hook: Option<AgentListSelectedHook>,
    #[cfg(any(test, feature = "test-seam"))]
    agent_show_selected_hook: Option<AgentShowSelectedHook>,
    /// Wakes the request worker without coupling it to unrelated daemon events.
    assist_requests_changed: Notify,
    assist_request_worker_running: AtomicBool,
    /// Broadcast on any queue/event change.
    changed: Notify,
    /// CAD-1700: the master's push revision (see `bump_master_rev`).
    master_rev: AtomicU64,
    pending: Mutex<HashMap<String, PendingRequest>>,
    /// Brokered requests answered by `agent respond` but not yet
    /// collected by their `request_wait` caller: handle → (alias,
    /// answer). In-memory like `pending` — a daemon restart drops both
    /// and the waiter hears `closed`, by design.
    answered: Mutex<HashMap<String, (String, Value)>>,
    lifecycle: Mutex<Lifecycle>,
    closing: AtomicBool,
    /// CAD-1163: the verified persistent execution mode, read once
    /// before the store opens. `Fenced` blocks every execution-capable
    /// start and RPC (see `start_actor_locked`, `dispatch_method`).
    execution_mode: crate::backup::portable_fence::Mode,
    /// CAD-893 test seam: one pause per daemon for
    /// `CADENCE_TEST_REVALIDATE_PAUSE_MS` (see `revalidate_enrollments`).
    revalidate_pause_armed: AtomicBool,
    /// CAD-561: the pending update while one drains — `None` when no
    /// update is in progress. Set by `update_drain`, adopted from
    /// `<state>/update.json` (proved against the rollout lease — see
    /// [`Shared::pending_update`]), cleared by `update_drain off`.
    draining: Mutex<Option<crate::update::PendingUpdate>>,
    /// PTY endpoint facts captured by [`Shared::begin_closing`] before
    /// any actor is woken. Idle actors detach on that wake and clear
    /// `pid`/`generation`; reading the rows later loses the adoption
    /// record. `None` until shutdown is requested.
    shutdown_facts: Mutex<Option<ShutdownFacts>>,
    provider_log_dir: PathBuf,
    pub(crate) state_dir: PathBuf,
    /// Captured at boot from this daemon's provider environment; upload
    /// custody never consults a request-selected or later process root.
    pub(crate) upload_workspace_dir: PathBuf,
    /// Captured at boot from the private per-state record. Absent means
    /// the original same-UID socket and caller rule, unchanged.
    agent_uid: Option<u32>,
    /// How each agent's endpoint last came up (`"adopted"` /
    /// `"respawned"` — attachable kinds only), recorded before the
    /// identity write so a resume report can say which happened.
    open_attach: Mutex<HashMap<String, &'static str>>,
    /// CAD-2092: runtime-reported loaded skill names for the live session
    /// only. Cleared when the actor closes; installed files never populate it.
    loaded_skills: Mutex<HashMap<String, Vec<String>>>,
    /// Recovery candidates whose actor has not yet settled its pane
    /// proof, keyed by alias and exact (message, submission token).
    adoptions_pending: Mutex<HashMap<String, Vec<(String, String)>>>,
    adoptions_notify: Notify,
    /// Provider launch overrides for this daemon instance.
    provider_env: ProviderEnv,
    /// Unix epoch seconds when this daemon process came up — the
    /// `started_at` half of `daemon_info`'s build/uptime report.
    started_at: f64,
    /// Stall screen-sample seconds for this daemon (0 = unset).
    stall_sample_secs: Arc<AtomicU64>,
    /// Stall-watch logic-time offset in seconds, added to wall `Instant`s
    /// at every accrual site (slice 2 of CAD-809). `0` is the wall clock;
    /// tests advance a running daemon past budgets without wall sleeps.
    /// Shared so the test holds the handle after start. Never set
    /// outside tests — production timing stays wall.
    stall_clock_offset: Arc<AtomicI64>,
    /// Stall-watch loop pacing — resolved `STALL_TICK` (2s) unless a test
    /// runs the loop hot while the offset provides elapsed time.
    stall_tick: Duration,
    /// This run's instance id — recorded at start and stamped on the
    /// shutdown marker, so the next daemon can prove a marker belongs
    /// to the immediately preceding run (CAD-89).
    instance: String,
    /// CAD-113 build-slot registry — holds persist to slots.json and
    /// are revalidated at boot; the queue itself is in-memory (its
    /// callers re-poll anyway).
    slots: Mutex<Slots>,
    /// The slot clock — `mono_secs` in production, injectable so the
    /// integration suite advances starvation/age without sleeping.
    slot_clock: Arc<dyn Fn() -> f64 + Send + Sync>,
    /// CAD-199: the opt-in, records-only agent-gc timer.
    agent_gc: AgentGcTimer,
    /// CAD-2835: last automatic memory sweep/tidy check instant.
    memory_tidy_at: Mutex<Option<Instant>>,
    /// CAD-2835: ensures only one background memory-tidy pass runs at a time.
    memory_tidy_running: AtomicBool,
    /// CAD-96: the idle auto-stop timer (default ON, resumable).
    auto_stop: AutoStopTimer,
    /// CAD-339: a report was filed — the report router scans at once.
    reports_dirty: AtomicBool,
    /// CAD-339: the report router's scan period; `None` is off.
    router_every: Option<Duration>,
    /// CAD-477: the checkup's pass period; `None` is off.
    checkup_every: Option<Duration>,
    /// CAD-484: test seam for the idle lane's dispatch — `None` runs
    /// the real `issue::dispatch::run`.
    checkup_dispatch: Option<Arc<CheckupDispatch>>,
    /// CAD-339: reports due to the master but held back by the per-pass
    /// cap at the router's last pass.
    router_backlog: std::sync::atomic::AtomicUsize,
    /// CAD-339: serializes writers of the escalation record.
    escalation_lock: Mutex<()>,
    /// CAD-1021: last time the reclaim pass (merged sweep + idle
    /// `target/`) ran inside the checkup — the sweep is throttled to
    /// [`checkup::RECLAIM_EVERY`] so a 60s checkup never re-runs a git
    /// walk every tick.
    reclaim_at: Mutex<Option<std::time::Instant>>,
    /// CAD-615: grant-execution token → the child this daemon spawned
    /// and the argv that child is allowed to run. A descendant, or a
    /// different argv, is not the operator.
    perm_exec: Mutex<HashMap<String, identity::GrantExec>>,
    /// CAD-339: serializes `master_dispatch` — the ticket's `ready`
    /// check and its dispatch are one step, so concurrent calls for a
    /// ticket dispatch it once.
    dispatch_lock: Mutex<()>,
    /// Workflow grant changes are exclusive; consuming dispatch/landing
    /// holds a read guard before the existing dispatch/delivery locks.
    unattended_lock: std::sync::RwLock<()>,
    /// CAD-431: serializes every transition of the worker loop's
    /// record (`delivery.json`).
    delivery_lock: Mutex<()>,
    /// CAD-140: the `gh` the approve-and-land transaction runs — the
    /// operator's own binary in production (`gh` on PATH, like the
    /// review read); fixtures inject their fake here.
    delivery_gh: PathBuf,
    /// CAD-139: serializes idea-pipeline.json and the operator decision.
    idea_lock: Mutex<()>,
    /// The actor's empty-queue poll — the backstop behind its wake.
    idle_poll: Duration,
    /// CAD-445: serialises `<state>/master-wakes.json` (blocker epochs,
    /// tickets a plan-approved wake already named).
    wake_lock: Mutex<()>,
    /// CAD-152: `agent recover-submit` runs one at a time, from its
    /// message checks through the recorded outcome — a racing second
    /// recovery (a PM and the operator on the same stuck draft) sees
    /// the first one's `submit_recovered` and refuses, never a second
    /// Enter.
    recover_lock: Mutex<()>,
    /// CAD-324: agents whose next delivered turn carries a continuity
    /// pack because an actor opened a new session or reopened one whose
    /// last turn was lost; taken by the actor at its next turn. A
    /// compaction is not kept here but as a thread note
    /// ([`Store::compaction_pending`]), so it survives a restart.
    continuity_due: Mutex<HashMap<String, crate::continuity::Reason>>,
    /// CAD-2832: per-session delivered Layer-1/2 personal context fingerprints
    /// and in-turn self-edit refresh state for member assistants.
    member_context_delivered: Mutex<members_rpc::MemberContextTracker>,
    /// CAD-313: login links and board sessions ([`crate::operator_auth`]).
    operator_auth: Mutex<crate::operator_auth::Auth>,
    /// CAD-313: the clock links and sessions expire by (epoch seconds) —
    /// the wall clock in production, injectable in tests.
    operator_clock: Arc<dyn Fn() -> i64 + Send + Sync>,
    /// CAD-526: the platform JWKS the board-identity assertions verify
    /// against — short-lived cache, refetched on an unknown `kid`
    /// ([`crate::board_identity::JwksCache`]).
    board_jwks: Mutex<crate::board_identity::JwksCache>,
    /// CAD-1374: the platform membership mode, captured once at startup
    /// from the same `hosted` value the lease was acquired with.
    membership_mode: public_membership::MembershipMode,
    /// CAD-XXXX: test-only injection for the platform membership lookup —
    /// when set, `current_public_hash_from` resolves the fresh platform role
    /// through this closure instead of the private `api.internal` POST, so a
    /// `#[cfg(test)]` driver can route a synthetic outage or answer through
    /// the real authority mapping. Production never sets it.
    #[cfg(any(test, feature = "test-seam"))]
    membership_lookup_for_test: Option<MembershipLookupForTest>,
    /// CAD-366: where enrolled platform credential bytes live — the
    /// host's keychain when usable, else the daemon-owned `0600`
    /// store under the state dir (ADR 0006 §5.3).
    platform_custody: custody_rpc::DaemonCustody,
    /// CAD-366: serializes a custody write against the record write it
    /// pairs with — concurrent enrolls of one account, or a revoke
    /// racing a put, must never leave a record's fingerprint and the
    /// custody bytes disagreeing. One lock for every custody mutation:
    /// these verbs are operator-paced and rare, so a per-key map buys
    /// nothing here.
    platform_custody_lock: &'static Mutex<()>,
    /// CAD-786: live send workers keyed `install/context/send` — at
    /// most one runner drains one send's queue.
    crm_send_workers: Mutex<std::collections::HashSet<String>>,
    /// CAD-1315: standalone image jobs with a live worker (by call id).
    image_job_workers: Mutex<std::collections::HashSet<String>>,
    image_job_window: Duration,
    image_job_backoff: Duration,
    /// CAD-786: pause between campaign submissions; default 1 s,
    /// tests shorten it.
    crm_send_interval: Duration,
    /// CAD-1063: how long a send waits before re-presenting deliveries
    /// that the platform ledger holds for owner approval.
    crm_send_pending_poll: Duration,
    /// CAD-1063: the hosted platform email door; `Some` only on a
    /// hosted daemon, where it replaces SMTP egress.
    hosted_email: Option<crate::platform::hosted_email::HostedEmail>,
    /// CAD-1562: the hosted WhatsApp door; `Some` only on a hosted
    /// daemon. A self-hosted daemon refuses every WhatsApp verb.
    hosted_whatsapp: Option<crate::platform::hosted_whatsapp::HostedWhatsapp>,
    /// CAD-1126: `Some` on a hosted daemon — enrolled SMTP senders send
    /// and verify through the `smtp.internal` pass-through instead of
    /// opening a socket the offline container does not have.
    smtp_internal: Option<crate::platform::smtp_internal::SmtpInternal>,
    /// CAD-1128: `Some` on a daemon configured for dedicated
    /// encrypted-SQLite custody of new SMTP-shape Connections. Owner-
    /// selected at serve time (never RPC/PM); the vault starts locked
    /// on every start and stays that way until an explicit operator
    /// `connection_custody_unlock` proves the key and header.

    /// CAD-786: the base the unsubscribe links mint — the board's
    /// public origin; `None` refuses `crm_send_prepare`.
    unsubscribe_origin: Option<String>,
    /// `test-seam`: parks the send worker between recipient rows.
    #[cfg(feature = "test-seam")]
    crm_send_row_gate: Option<Arc<crate::test_seam::SendRowGate>>,
    connection_test_resolver: Arc<AtomicBool>,
    connection_test_fenced: AtomicBool,
    /// CAD-506: the registered platform adapters the effect gate drives
    /// (`platform` name → adapter). A platform with none fails closed —
    /// no reviewed table means no classification, so no call.
    platforms: effect_rpc::PlatformMap,
    effect_execute_gate: Option<effect_rpc::EffectExecuteGate>,
    /// CAD-771: daemon-side publish dispatch observation. When set, the
    /// dispatch claim executes the exact binding through this sender and
    /// persists the provider's evidence before any report; posted reports
    /// verify byte-exact against it, and its absence retains processing.
    /// Tests register a fake; production leaves it unset until the send
    /// adapter lands. Never set from PM, RPC, or worker input.
    social_publish_sender:
        Option<std::sync::Arc<dyn crate::platform::agenticos_external::publish::PublishSender>>,
    /// CAD-1020: daemon-owned publish driver. `off` forces it inert even
    /// with a sender attached (the canary kill switch); otherwise it
    /// ticks at `social_publish_driver_every` while a sender is registered.
    social_publish_driver: social_publish_driver::Driver,
    /// The clock `settle_social_send`'s status-poll loop waits by — the
    /// wall clock in production; fixtures inject one they advance.
    /// Never set from PM, RPC, or worker input.
    app_social_settle_clock: Arc<dyn AppSettleClock>,
    /// CAD-979: the retained-media import client, resolved once at attach
    /// beside the sender from the same `publish.send` credential. Serves the
    /// operator `social_publish_media_import` verb; absent → `capability_unavailable`.
    /// Never set from PM, RPC, or worker input.
    pub(crate) social_media_importer:
        Option<std::sync::Arc<crate::platform::agenticos_external::media_import::MediaImporter>>,
    /// CAD-979 v9: the `provider.read` destinations resolver mapping a local
    /// custody `conn-<uuid4>` to the remote AOS `connectionId` (the wire
    /// identity). Separate credential from the importer; absent →
    /// `capability_unavailable`. Never set from PM, RPC, or worker input.
    pub(crate) social_media_resolver:
        Option<std::sync::Arc<crate::platform::agenticos_external::media_import::MediaResolver>>,
    /// CAD-1006: outstanding one-use frame capabilities minted by
    /// `app_screen_mint` — nonce → ScreenCap. Bounded (≤128 global,
    /// ≤4/install, ≤8/session), 60 s TTL, atomic burn on consume.
    /// In-memory: a daemon restart drops every minted mount.
    screen_caps: Mutex<HashMap<String, app_screens_rpc::ScreenCap>>,
    /// CAD-1006: the mint RATE bound — per verified session, a rolling
    /// 60 s window of mint timestamps. Distinct from the outstanding-cap
    /// count: an attacker who mints-then-consumes forever would otherwise
    /// spin the expensive digest/approval/package re-proof each call.
    /// session_id → Vec<Instant> (≤64 per window); the map is bounded
    /// (≤128 sessions) and swept on each mint.
    screen_mint_rate: Mutex<HashMap<String, Vec<Instant>>>,
    /// CAD-1177: live mount action contexts minted at `app_screen_mint`.
    /// An opaque token maps to a ToolContext binding the verified session,
    /// install, digest and declared tool map server-side. The token is held
    /// by the trusted host (never the frame); a tool call re-proves it plus
    /// the live session/digest on every invoke. Bounded (≤256), 1 h TTL,
    /// swept on mint. In-memory: a restart drops every live mount's action
    /// context (the frame just remounts).
    tool_contexts: Mutex<HashMap<String, app_tools_rpc::ToolContext>>,
    screen_service_confirmations:
        Mutex<HashMap<String, app_screen_services_rpc::ScreenServiceConfirmation>>,
    screen_service_csv: Mutex<HashSet<String>>,
    /// Serializes an app's checked execution claim through bounded Local
    /// commit/readback against binding/context/custody mutations.
    app_release_lock: Mutex<()>,
    /// Process-local host dispatch ownership. Durable capability claims still
    /// decide recovery after restart; this set only suppresses live re-entry.
    host_runs_in_flight: Mutex<HashSet<String>>,
    /// Serializes local CRM assistant permission checks and their bounded
    /// mutation/receipt writes. Never spans a network operation.
    app_assistant_lock: Mutex<()>,
    /// Request/promotion writers serialize queue and ownership changes.
    /// Publication holds a read guard from provenance proof through the
    /// shared effect: concurrent publishers still use their atomic receipt
    /// claim, while ownership cannot change under either of them.
    member_job_lock: std::sync::RwLock<()>,
    app_release_claim_gate: Option<effect_rpc::EffectExecuteGate>,
    /// CAD-546: the `local` platform's outbox root — what
    /// `platform_outbox` lists. Set by `platform::local::register`
    /// alongside the adapter so the read serves what the write lands.
    outbox_dir: Option<PathBuf>,
    /// CAD-785: extra TLS trust anchors (DER/PEM bytes) for the
    /// isolated synthetic SMTP rig only. Set verbatim by in-process
    /// fixtures; production leaves it unset and verifies against the
    /// platform roots alone. Never sourced from RPC, PM or env — it
    /// is operator test configuration, not a caller-controlled
    /// bypass: certificate verification still runs on every send.
    smtp_test_ca: Option<Vec<u8>>,
    #[cfg(any(test, feature = "test-seam"))]
    #[cfg_attr(
        not(all(target_os = "linux", target_arch = "x86_64")),
        allow(dead_code)
    )]
    agenticos_provider_fixture_origin: Option<String>,
    #[cfg(all(target_os = "linux", target_arch = "x86_64"))]
    protected: std::sync::OnceLock<Arc<protected_connections::ProtectedConnections>>,
    #[cfg(all(feature = "test-seam", target_os = "linux", target_arch = "x86_64"))]
    credential_entry_fixture: Option<Arc<credential_entry_fixture::Fixture>>,
    protected_runtime: std::sync::OnceLock<Arc<protected_runtime::ProtectedRuntimeCoordinator>>,
    #[cfg_attr(
        not(all(target_os = "linux", target_arch = "x86_64")),
        allow(dead_code)
    )]
    native_model: std::sync::OnceLock<Arc<native_model_turn::NativeModelBroker>>,
    /// CAD-538: the hosted lease this daemon holds when `hosted.lease`
    /// is configured. The heartbeat renews it; its fence is shared with
    /// `store` (every `write_conn`) and with each [`Self::pm`] handle.
    lease: Option<Arc<crate::lease::LeaseCtl>>,
    /// CAD-1416: the image-owned business-documents admission. `Some` only
    /// when the trusted metadata carries the exact tuple; it selects the
    /// hosted template document door, independent of [`Self::lease`]. Never
    /// set by RPC, PM, env or a caller flag.
    hosted_business_documents:
        Option<crate::platform::deployments::HostedBusinessDocumentsAdmission>,
    /// CAD-482: the test-only caller seam's armed credential — `Some`
    /// only when a fixture asked for it ([`ServeOptions::test_seam`])
    /// on a `test-seam` build. Request frames carrying `test_caller`
    /// are honored against it; without it they are refused.
    seam: Option<crate::test_seam::Seam>,
    /// CAD-575: the `devin models list` outcome `master_models` reads
    /// cost tiers from — the pi-devin cache file wins fresh every call;
    /// only the spawned CLI path memoizes ([`crate::devin_catalog`]).
    devin_catalog: crate::devin_catalog::CatalogCache,
    /// CAD-719: the post-commit wiki index refresh scheduler. Every
    /// committed wiki mutation `kick()`s it; the worker runs one
    /// coalesced rebuild while the query-time tree check remains the
    /// correctness fallback.
    wiki_index: Arc<crate::wiki::index::IndexRefresh>,
    #[cfg(feature = "test-seam")]
    after_done_write_failure: Option<Arc<dyn Fn() + Send + Sync>>,
    #[cfg(feature = "test-seam")]
    after_done_retry_saved: Option<DoneRetrySavedHook>,
}

/// CAD-1822: one planned task-context append for a managed turn.
pub(super) struct ContextDelivery {
    pub(super) plan: crate::context_pack::Plan,
    pin: String,
    task: String,
    task_revision: String,
    manifest: String,
    project_revision: String,
    role: String,
    assigned_role: Option<String>,
    conversation: String,
    body_bytes: usize,
    /// Known local prompt material the adapter adds after planning (Pi guard
    /// prefix). Counted in the continuity budget too.
    pub(super) reserved_bytes: usize,
    limit: usize,
}

fn ctl_finished(ctl: &AgentCtl) -> bool {
    ctl.thread
        .lock()
        .unwrap()
        .as_ref()
        .is_none_or(|h| h.is_finished())
}

fn is_terminal(state: &str) -> bool {
    matches!(
        state,
        "completed" | "failed" | "interrupted" | "unknown" | "cancelled"
    )
}

fn is_task_terminal(state: &str) -> bool {
    matches!(state, "verified" | "done" | "cancelled" | "failed")
}

/// The tracker dir a daemon (or its index worker) reads: the instance's
/// own `CADENCE_PM_DIR` from `provider_env`, else the process default.
/// Pulled out of [`Shared::pm_dir`] so `Shared::new_leased` can name it
/// before the `Arc` exists.
fn pm_dir_of(provider_env: &ProviderEnv) -> Result<PathBuf> {
    pm_dir_of_with(provider_env, crate::home::guard_tracker)
}

/// [`pm_dir_of`] with the CAD-1210 test guard injected, so a unit test
/// can pass a fake real home without touching process env.
fn pm_dir_of_with(
    provider_env: &ProviderEnv,
    guard: impl FnOnce(PathBuf) -> Result<PathBuf>,
) -> Result<PathBuf> {
    match provider_env.var("CADENCE_PM_DIR") {
        Some(dir) if !dir.is_empty() => guard(PathBuf::from(dir)),
        _ => crate::issue::default_dir(),
    }
}

// Daemon unit tests rely on cadence-agent's debug-only `test-seam` hooks
// so `--profile ci` and `--release` workspace builds never enable them by
// default. All CI suites (`tests.yml`, `changed-tests.yml`, `clippy --features test-seam`)
// pass `--features test-seam`.
#[cfg(all(test, feature = "test-seam"))]
#[path = "daemon/tests/mod.rs"]
mod tests;

/// Content hash for spec-drift detection — the same value the CLI
/// computes at `job new`. Returns None when the file is unreadable
/// (the show path surfaces that as its own flag).
fn sha256_file(path: &std::path::Path) -> Option<String> {
    use sha2::{Digest, Sha256};
    let bytes = std::fs::read(path).ok()?;
    Some(format!("{:x}", Sha256::digest(&bytes)))
}

fn required_str<'a>(params: &'a Value, field: &str) -> Result<&'a str> {
    params
        .get(field)
        .and_then(Value::as_str)
        .ok_or_else(|| Error::rejected(format!("Missing required parameter '{field}'")))
}

fn optional_str<'a>(params: &'a Value, field: &str) -> Option<&'a str> {
    params.get(field).and_then(Value::as_str)
}

/// A repeated-value param (CAD-437): a string or an array of strings.
/// `None`/absent → empty; anything else is a rejection, never a silent
/// skip.
fn optional_strs(params: &Value, field: &str) -> Result<Vec<String>> {
    match params.get(field) {
        None | Some(Value::Null) => Ok(vec![]),
        Some(Value::String(s)) => Ok(vec![s.clone()]),
        Some(Value::Array(items)) => items
            .iter()
            .map(|v| {
                v.as_str().map(str::to_string).ok_or_else(|| {
                    Error::invalid(
                        "invalid_request",
                        format!("'{field}' items must be strings"),
                    )
                })
            })
            .collect(),
        Some(_) => Err(Error::invalid(
            "invalid_request",
            format!("'{field}' must be a string or an array of strings"),
        )),
    }
}

/// Every `values` member in `valid` — a wire peer is untrusted, so the
/// daemon re-checks the vocabulary the CLI already checked.
fn check_values(field: &str, values: &[String], valid: &[&str]) -> Result<()> {
    for v in values {
        if !valid.contains(&v.as_str()) {
            return Err(Error::invalid(
                "invalid_request",
                format!("'{field}' value '{v}' — one of {}", valid.join(" ")),
            ));
        }
    }
    Ok(())
}

/// A present string field. JSON null and omission are both absent; any
/// other type is a rejection rather than a silent skip.
fn optional_text<'a>(params: &'a Value, field: &str) -> Result<Option<&'a str>> {
    match params.get(field) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::String(value)) => Ok(Some(value.as_str())),
        Some(_) => Err(Error::invalid(
            "invalid_request",
            format!("'{field}' must be a string"),
        )),
    }
}

fn optional_u64(params: &Value, field: &str) -> Option<u64> {
    params.get(field).and_then(Value::as_u64)
}

fn optional_i64(params: &Value, field: &str) -> Option<i64> {
    params.get(field).and_then(Value::as_i64)
}

// ---- Agent-gc timer (CAD-199): opt-in, registry records only ----
//
// `agent gc` removes stopped agents that are otherwise resumable, so the
// timer is OFF unless the operator sets `[host] agent_gc_older_than_secs`
// in pm.yaml. It never kills a process and never touches a pane: it
// deletes registry rows (and their message/event history) and nothing
// else, so it frees no memory and no disk.

/// Every alias some agent names as its upstream — a group root even
/// when it was registered as a worker.
fn upstream_roots(agents: &[Agent]) -> HashSet<String> {
    agents
        .iter()
        .filter_map(|a| agent_upstream(a).map(str::to_string))
        .collect()
}

/// Request fields that claim an identity — refused on the
/// agent-mutating verbs (CAD-149): the caller is the connection's,
/// never a name the request carries.
const IDENTITY_FIELDS: &[&str] = &[
    "by", "as", "actor", "caller", "operator", "reviewer", "pane", "lane", "pid", "owner",
];

/// Request fields an operator-connection verb refuses rather than reads
/// ([`Shared::operator_connection`]).
const OPERATOR_FIELDS: &[&str] = &[
    "by",
    "operator",
    "actor",
    "alias",
    "lane",
    "pid",
    "pane",
    "recorded_via",
    "attribution",
    "as",
    "sub",
];

fn reject_operator_fields(verb: &str, params: &Value) -> Result<()> {
    for field in OPERATOR_FIELDS {
        if params.get(field).is_some() {
            return Err(Error::rejected(format!(
                "{verb} authority is connection-bound; request field \
                 '{field}' is not accepted"
            )));
        }
    }
    Ok(())
}

/// The `CADENCE_ALIAS` in `pid`'s environment: `Ok(None)` when unset,
/// `Err(())` when the environment cannot be read — the caller decides
/// (the sandbox-outsider check fails closed on it).
fn proc_env_alias(pid: u32) -> std::result::Result<Option<String>, ()> {
    let env = std::fs::read(format!("/proc/{pid}/environ")).map_err(|_| ())?;
    Ok(env
        .split(|b| *b == 0)
        .filter_map(|kv| std::str::from_utf8(kv).ok())
        .find_map(|kv| kv.strip_prefix("CADENCE_ALIAS="))
        .filter(|a| !a.is_empty())
        .map(str::to_string))
}

/// An inbox reader name (CAD-480): the alias grammar — `[A-Za-z0-9._-]`,
/// 1-80 chars — so a cursor key can never carry path or query syntax
/// into the event log it is recorded on.
fn inbox_reader(params: &Value) -> Result<&str> {
    let reader = optional_str(params, "reader").unwrap_or("default");
    if reader.is_empty()
        || reader.len() > 80
        || !reader
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_'))
    {
        return Err(Error::rejected(format!(
            "invalid reader name '{reader}' — [A-Za-z0-9._-], 1-80 chars"
        )));
    }
    Ok(reader)
}

/// CAD-140 `request_actor`: attribution, not authority. The operator
/// connection already gated the call — whoever passes it could already
/// do anything (the same-uid residual), so naming the human behind the
/// request widens nothing: it only decides what the recorded object
/// says. That is why the field is `request_actor` and not `actor` —
/// `OPERATOR_FIELDS` still refuses every bare identity name, and a
/// worker's output can never smuggle one in through a routed verb that
/// keeps the refusal. Absent (the CLI, direct RPC) means `operator`.
/// A tailnet board passes its proven login (`<login> (tailscale)`), a
/// loopback board `operator (ui)`.
pub(super) fn request_actor(params: &Value) -> Result<String> {
    let Some(actor) = params
        .get("request_actor")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
    else {
        return Ok("operator".to_string());
    };
    if actor.len() > 200 || actor.chars().any(char::is_control) {
        return Err(Error::rejected(
            "request_actor must be 1-200 non-control characters",
        ));
    }
    // `user` is the default daemon message source, `daemon` the event
    // stream identity — neither names the human who decided (the same
    // rule the approval store applies to approval evidence).
    if ["user", "daemon"]
        .iter()
        .any(|s| actor.eq_ignore_ascii_case(s))
    {
        return Err(Error::rejected(
            "request_actor must identify the deciding operator",
        ));
    }
    Ok(actor.to_string())
}

fn reject_identity_fields(params: &Value, verb: &str) -> Result<()> {
    for field in IDENTITY_FIELDS {
        if params.get(field).is_some() {
            return Err(Error::rejected(format!(
                "{verb}: caller identity is connection-bound; request field \
                 '{field}' is not accepted"
            )));
        }
    }
    Ok(())
}

/// `{"by", "by_kind"}` for an agent-mutation audit stamp.
fn caller_audit(caller: &AgentCaller) -> Value {
    let (by, by_kind) = caller.audit();
    json!({"by": by, "by_kind": by_kind})
}

fn agent_upstream(agent: &Agent) -> Option<&str> {
    agent
        .params
        .as_ref()
        .and_then(|p| p.get("upstream"))
        .and_then(Value::as_str)
        .filter(|u| !u.is_empty())
}

/// Why `agent` is a group root, if it is one: role/team role `pm`, no
/// upstream (the codebase's `group_root` rule), or named as another
/// agent's upstream.
fn group_root_reason(agent: &Agent, roots: &HashSet<String>) -> Option<&'static str> {
    if agent.role == "pm" || agent.team_role.as_deref() == Some("pm") {
        Some("role pm")
    } else if roots.contains(&agent.alias) {
        Some("has members")
    } else if agent_upstream(agent).is_none() {
        Some("no upstream")
    } else {
        None
    }
}

/// Test-only callback for a persisted second failed done write.
#[cfg(feature = "test-seam")]
pub type DoneRetrySavedHook = Arc<dyn Fn(&str) + Send + Sync>;

/// Test seam (CAD-694): a one-shot barrier inside the shutdown flush
/// worker — the closure runs before the checkpoint and may park the
/// worker so a test can hold a flush open while the exit tail waits on
/// its budget. Production leaves it unset.
pub type FlushGate = Arc<dyn Fn() + Send + Sync>;

/// Test-seam-only observer: called with (alias, final withholding code) after
/// every completed projection decision, including local denials and empty
/// admissions. The callback must be nonblocking. Never sourced from an RPC.
#[cfg(feature = "test-seam")]
pub type CloudProjectionObserver = std::sync::Arc<dyn Fn(&str, Option<&str>) + Send + Sync>;

/// Test-only witness after a scoped thread scan batch or authority refresh.
#[cfg(feature = "test-seam")]
pub type AgentThreadBatchObserver = Arc<dyn Fn(&str, &str, usize) + Send + Sync>;

/// Test-only witness after an agent wait captures its baseline cursor.
#[cfg(feature = "test-seam")]
pub type WaitBaselineObserver = Arc<dyn Fn(&str, i64) + Send + Sync>;

/// Run the daemon in the foreground until `shutdown` or a signal.
/// Earlier setup exits (lease acquire, socket bind, signal hooks) return
/// before anything is launched; once the sockets and signal hooks are
/// bound — including a partial actor relaunch — every exit drains
/// through `shutdown`, so a fatal listener or drain failure
/// returns `Err` only after the shutdown below has run: adoption
/// evidence (or a recorded failure) is never skipped.
pub fn serve(state_dir: &Path) -> Result<()> {
    // CAD-482: a spawned fixture daemon (`daemon run`/`daemon start`
    // under the test suite) arms the seam from its environment —
    // `env_armed` reads CADENCE_TEST_SEAM and is `false` in every
    // build without the feature, so production never consults it.
    let mut opts = ServeOptions {
        test_seam: crate::test_seam::env_armed(),
        protected_runtime_profile: protected_runtime::default_profile_path()?,
        ..ServeOptions::default()
    };
    // CAD-546: the built-in `local` platform rides the production
    // daemon — no network, no credential; its `publish` send still
    // stages and presses like every other adapter's.
    crate::platform::local::register(state_dir, &mut opts);
    // CAD-785: the SMTP sender provider rides the production daemon
    // like `local` — the adapter holds no credential and opens no
    // socket. Enrollment is the operator's explicit act; a daemon
    // without one fails every SMTP send closed. In-process fixture
    // daemons stay hermetic and register it only when the test asks.
    crate::platform::smtp::attach(&mut opts);
    serve_with(state_dir, opts)
}

// Re-exports — every name the areas moved keeps resolving
// at `crate::daemon::<Item>`; `pub(super)` lines re-bind moved
// helpers at module scope (CAD-534).
#[allow(unused_imports)]
use identity::{Caller, SlotPeer, SlotWho, VerifiedAgent};
pub use serve::HotStart;
#[allow(unused_imports)]
use serve::{
    acquire_singleton, flush_budget, handle_conn, hosted_config, hot_restart_begin, lease_flush,
    process_start_identity, relaunch_agents, resolve_slot_config, write_failed_shutdown_marker,
    write_recovery_record, write_shutdown_marker, CheckupDispatch, SHUTDOWN_FILE,
};
pub use serve::{INSTANCE_FILE, LAST_RECOVERY_FILE};
#[allow(unused_imports)]
use timers::{
    apply_auto_stop_view, apply_delivery_view, auto_stop_view, delivery_view, AgentGcState,
    AgentGcTimer, AutoStopState, AutoStopTimer, AutoStopVerdict, AGENT_GC_EVERY,
    AUTO_STOP_MARKER_KINDS, AUTO_STOP_PASSIVE_KINDS,
};
pub use timers::{
    auto_stop_label, AgentGcSetting, AutoStopSetting, AGENT_GC_FLOOR_SECS, AUTO_RESUME_EVENT,
    AUTO_RESUME_FAILED_EVENT, AUTO_STOP_ATTACH_NOTE, AUTO_STOP_DEFAULT_SECS, AUTO_STOP_EVENT,
    AUTO_STOP_FLOOR_SECS,
};
#[allow(unused_imports)]
use watch::{
    checkpoint_wal, epoch_secs, fmt_duration, mono_secs, wal_observe_only, wal_pass, Checkpoint,
    StallView, StallWatch, WalWatch, NUDGE_MAX_CHARS, PANE_TREE_KINDS,
};
