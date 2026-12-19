//! Grouped low-fanout runtime state sub-structs mounted on [`Shared`].

use super::*;

pub(super) struct StallWatchState {
    /// Stall screen-sample seconds for this daemon (0 = unset).
    pub(super) stall_sample_secs: Arc<AtomicU64>,
    /// Stall-watch logic-time offset in seconds, added to wall `Instant`s
    /// at every accrual site (slice 2 of CAD-809). `0` is the wall clock;
    /// tests advance a running daemon past budgets without wall sleeps.
    /// Shared so the test holds the handle after start. Never set
    /// outside tests — production timing stays wall.
    pub(super) stall_clock_offset: Arc<AtomicI64>,
    /// Stall-watch loop pacing — resolved `STALL_TICK` (2s) unless a test
    /// runs the loop hot while the offset provides elapsed time.
    pub(super) stall_tick: Duration,
    /// CAD-477: the checkup's pass period; `None` is off.
    pub(super) checkup_every: Option<Duration>,
    /// CAD-484: test seam for the idle lane's dispatch — `None` runs
    /// the real `issue::dispatch::run`.
    pub(super) checkup_dispatch: Option<Arc<CheckupDispatch>>,
}

pub(super) struct BackgroundWorkersState {
    /// CAD-786: live send workers keyed `install/context/send` — at
    /// most one runner drains one send's queue.
    pub(super) crm_send_workers: Mutex<std::collections::HashSet<String>>,
    /// CAD-786: pause between campaign submissions; default 1 s,
    /// tests shorten it.
    pub(super) crm_send_interval: Duration,
    /// CAD-1063: how long a send waits before re-presenting deliveries
    /// that the platform ledger holds for owner approval.
    pub(super) crm_send_pending_poll: Duration,
    /// CAD-1315: standalone image jobs with a live worker (by call id).
    pub(super) image_job_workers: Mutex<std::collections::HashSet<String>>,
    pub(super) image_job_window: Duration,
    pub(super) image_job_backoff: Duration,
}

pub(super) struct MessagingGateways {
    /// CAD-1063: the hosted platform email door; `Some` only on a
    /// hosted daemon, where it replaces SMTP egress.
    pub(super) hosted_email: Option<crate::platform::hosted_email::HostedEmail>,
    /// CAD-1562: the hosted WhatsApp door; `Some` only on a hosted
    /// daemon. A self-hosted daemon refuses every WhatsApp verb.
    pub(super) hosted_whatsapp: Option<crate::platform::hosted_whatsapp::HostedWhatsapp>,
    /// CAD-1126: `Some` on a hosted daemon — enrolled SMTP senders send
    /// and verify through the `smtp.internal` pass-through instead of
    /// opening a socket the offline container does not have.
    pub(super) smtp_internal: Option<crate::platform::smtp_internal::SmtpInternal>,
    /// CAD-786: the base the unsubscribe links mint — the board's
    /// public origin; `None` refuses `crm_send_prepare`.
    pub(super) unsubscribe_origin: Option<String>,
}

pub(super) struct SocialRuntimeState {
    /// CAD-771: daemon-side publish dispatch observation. When set, the
    /// dispatch claim executes the exact binding through this sender and
    /// persists the provider's evidence before any report; posted reports
    /// verify byte-exact against it, and its absence retains processing.
    /// Tests register a fake; production leaves it unset until the send
    /// adapter lands. Never set from PM, RPC, or worker input.
    pub(super) social_publish_sender:
        Option<std::sync::Arc<dyn crate::platform::agenticos_external::publish::PublishSender>>,
    /// CAD-1020: daemon-owned publish driver. `off` forces it inert even
    /// with a sender attached (the canary kill switch); otherwise it
    /// ticks at `social_publish_driver_every` while a sender is registered.
    pub(super) social_publish_driver: social_publish_driver::Driver,
    /// The clock `settle_social_send`'s status-poll loop waits by — the
    /// wall clock in production; fixtures inject one they advance.
    /// Never set from PM, RPC, or worker input.
    pub(super) app_social_settle_clock: Arc<dyn AppSettleClock>,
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
}

pub(super) struct AuthState {
    /// CAD-313: login links and board sessions ([`crate::operator_auth`]).
    pub(super) operator_auth: Mutex<crate::operator_auth::Auth>,
    /// CAD-313: the clock links and sessions expire by (epoch seconds) —
    /// the wall clock in production, injectable in tests.
    pub(super) operator_clock: Arc<dyn Fn() -> i64 + Send + Sync>,
    /// CAD-526: the platform JWKS the board-identity assertions verify
    /// against — short-lived cache, refetched on an unknown `kid`
    /// ([`crate::board_identity::JwksCache`]).
    pub(super) board_jwks: Mutex<crate::board_identity::JwksCache>,
    /// CAD-1374: the platform membership mode, captured once at startup
    /// from the same `hosted` value the lease was acquired with.
    pub(super) membership_mode: public_membership::MembershipMode,
}

pub(super) struct AppScreenState {
    /// CAD-1006: outstanding one-use frame capabilities minted by
    /// `app_screen_mint` — nonce → ScreenCap. Bounded (≤128 global,
    /// ≤4/install, ≤8/session), 60 s TTL, atomic burn on consume.
    /// In-memory: a daemon restart drops every minted mount.
    pub(super) screen_caps: Mutex<HashMap<String, app_screens_rpc::ScreenCap>>,
    /// CAD-1006: the mint RATE bound — per verified session, a rolling
    /// 60 s window of mint timestamps. Distinct from the outstanding-cap
    /// count: an attacker who mints-then-consumes forever would otherwise
    /// spin the expensive digest/approval/package re-proof each call.
    /// session_id → Vec<Instant> (≤64 per window); the map is bounded
    /// (≤128 sessions) and swept on each mint.
    pub(super) screen_mint_rate: Mutex<HashMap<String, Vec<Instant>>>,
    /// CAD-1177: live mount action contexts minted at `app_screen_mint`.
    /// An opaque token maps to a ToolContext binding the verified session,
    /// install, digest and declared tool map server-side. The token is held
    /// by the trusted host (never the frame); a tool call re-proves it plus
    /// the live session/digest on every invoke. Bounded (≤256), 1 h TTL,
    /// swept on mint. In-memory: a restart drops every live mount's action
    /// context (the frame just remounts).
    pub(super) tool_contexts: Mutex<HashMap<String, app_tools_rpc::ToolContext>>,
    pub(super) screen_service_confirmations:
        Mutex<HashMap<String, app_screen_services_rpc::ScreenServiceConfirmation>>,
    pub(super) screen_service_csv: Mutex<HashSet<String>>,
    /// Serializes an app's checked execution claim through bounded Local
    /// commit/readback against binding/context/custody mutations.
    pub(super) app_release_lock: Mutex<()>,
    /// Process-local host dispatch ownership. Durable capability claims still
    /// decide recovery after restart; this set only suppresses live re-entry.
    pub(super) host_runs_in_flight: Mutex<HashSet<String>>,
    /// Serializes local CRM assistant permission checks and their bounded
    /// mutation/receipt writes. Never spans a network operation.
    pub(super) app_assistant_lock: Mutex<()>,
    /// Request/promotion writers serialize queue and ownership changes.
    /// Publication holds a read guard from provenance proof through the
    /// shared effect: concurrent publishers still use their atomic receipt
    /// claim, while ownership cannot change under either of them.
    pub(super) member_job_lock: std::sync::RwLock<()>,
    pub(super) app_release_claim_gate: Option<effect_rpc::EffectExecuteGate>,
}
