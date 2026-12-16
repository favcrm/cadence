//! Configuration inputs for daemon startup.

use super::*;

/// Per-instance daemon configuration.
#[derive(Clone, Default)]
pub struct ServeOptions {
    #[cfg(all(feature = "test-seam", target_os = "linux", target_arch = "x86_64"))]
    #[doc(hidden)]
    pub credential_entry_fixture: Option<Arc<credential_entry_fixture::Fixture>>,
    #[cfg(test)]
    pub(crate) custody_acceptance_shared: Option<Arc<Mutex<Option<Arc<Shared>>>>>,
    #[cfg(any(test, feature = "test-seam"))]
    #[doc(hidden)]
    pub membership_mode_for_test: Option<TestMembershipMode>,
    #[cfg(any(test, feature = "test-seam"))]
    #[doc(hidden)]
    pub membership_lookup_for_test: Option<MembershipLookupForFixture>,
    /// Observes each real autonomous request outcome; never supplied by RPC.
    #[cfg(any(test, feature = "test-seam"))]
    #[doc(hidden)]
    pub assist_request_sweep_observer: Option<AssistRequestSweepObserver>,
    /// Observes the admitted grant before a forward read; never supplied by RPC.
    #[cfg(any(test, feature = "test-seam"))]
    #[doc(hidden)]
    pub app_grant_forward_snapshot_hook: Option<AppGrantForwardSnapshotHook>,
    /// Observes the selected job-event page before reproof; never supplied by RPC.
    #[cfg(any(test, feature = "test-seam"))]
    #[doc(hidden)]
    pub job_events_snapshot_hook: Option<JobEventsSnapshotHook>,
    /// Observes the selected scoped agent-event rows before reproof; never
    /// supplied by RPC.
    #[cfg(any(test, feature = "test-seam"))]
    #[doc(hidden)]
    pub agent_events_selected_hook: Option<AgentEventsSelectedHook>,
    /// Observes monitor reads before reproof; never supplied by RPC.
    #[cfg(any(test, feature = "test-seam"))]
    #[doc(hidden)]
    pub monitor_read_snapshot_hook: Option<MonitorReadSnapshotHook>,
    /// CAD-2215 acceptance scaffolding only: called inside the native scoped
    /// acknowledgement critical section, after the tracker/enrollment guards
    /// are held and immediately before the authoritative store write opens.
    /// The callback must not be used to inject authority; it only lets a test
    /// commit a real revocation in the exact remaining window.
    #[cfg(any(test, feature = "test-seam"))]
    #[doc(hidden)]
    pub monitor_ack_writer_hook: Option<MonitorAckWriterHook>,
    /// Observes a job/task detail before reproof; never supplied by RPC.
    #[cfg(any(test, feature = "test-seam"))]
    #[doc(hidden)]
    pub job_detail_snapshot_hook: Option<JobDetailSnapshotHook>,
    /// Observes a scoped `job_list` after selection and before its reproof, so
    /// a test can commit a real interleaving; never supplied by RPC.
    #[cfg(any(test, feature = "test-seam"))]
    #[doc(hidden)]
    pub job_list_snapshot_hook: Option<JobDetailSnapshotHook>,
    /// Observes the selected scoped `agent_list` rows before reproof; never
    /// supplied by RPC.
    #[cfg(any(test, feature = "test-seam"))]
    #[doc(hidden)]
    pub agent_list_selected_hook: Option<AgentListSelectedHook>,
    /// Observes a completed scoped `agent_show` projection before the
    /// authority and cloud reproof; never supplied by RPC.
    #[cfg(any(test, feature = "test-seam"))]
    #[doc(hidden)]
    pub agent_show_selected_hook: Option<AgentShowSelectedHook>,
    /// CAD-2215 acceptance scaffolding only: a PROVEN relayed
    /// `master_state` request is answered with the real unscoped document
    /// and NO relay ack, exactly as a pre-CAD-2215 daemon that ignored the
    /// relayed proof would. Session verification, the thread scope and the
    /// operator path stay real, so this can only simulate a rolling-version
    /// daemon — it is not a production switch (compiled only in tests).
    #[cfg(any(test, feature = "test-seam"))]
    #[doc(hidden)]
    pub master_state_ignore_relay: bool,
    /// CAD-2215 acceptance scaffolding only, `job_list` only: strip a
    /// supplied `public_session`/`read_as` proof before the real handler, so
    /// the daemon answers with the genuine unscoped job list and no scope
    /// acknowledgement — what a pre-CAD-2215 daemon that ignored relayed
    /// proofs would produce. Every other RPC (and every signed session) stays
    /// real; compiled only in tests.
    #[cfg(any(test, feature = "test-seam"))]
    #[doc(hidden)]
    pub job_list_ignore_relay: bool,
    /// CAD-2215 acceptance scaffolding only, `thread_read` only and
    /// dynamic: after the real session/proof admission, an armed flag makes
    /// a relayed non-operator page come back as the genuine unscoped page
    /// with no scope acknowledgement (a pre-CAD-2215 daemon that ignored the
    /// proof). Toggleable while a member SSE polls, so refusal/EOF before any
    /// unscoped page is forwarded can be exercised. Operator reads and every
    /// other RPC are untouched; compiled only in tests.
    #[cfg(any(test, feature = "test-seam"))]
    #[doc(hidden)]
    pub thread_read_ignore_relay: Option<Arc<AtomicBool>>,
    /// Test-only response corruption after genuine member-history selection:
    /// 1 removes the acknowledgement, 2 makes the cursor numeric, 3 changes
    /// the acknowledgement, and 4 adds private conversation metadata.
    /// No mode bypasses the member admission.
    #[cfg(any(test, feature = "test-seam"))]
    #[doc(hidden)]
    pub member_history_page_fault: Option<Arc<std::sync::atomic::AtomicU8>>,
    /// Test-only corruption of an already-authorized human-room page or
    /// receipt: 1 removes its scope acknowledgement, 2 adds a numeric post
    /// position, and 3 substitutes a wrong acknowledgement.
    #[cfg(any(test, feature = "test-seam"))]
    #[doc(hidden)]
    pub human_room_page_fault: Option<Arc<std::sync::atomic::AtomicU8>>,
    /// Test-only rolling-version simulation. Bits 1, 2 and 4 strip only the
    /// selected agent-list, agent-show or agent-events relay proof.
    #[cfg(any(test, feature = "test-seam"))]
    #[doc(hidden)]
    pub agent_reads_ignore_relay: Option<Arc<std::sync::atomic::AtomicU8>>,
    #[cfg(feature = "test-seam")]
    pub cloud_projection_observer: Option<CloudProjectionObserver>,
    #[cfg(feature = "test-seam")]
    pub agent_thread_batch_observer: Option<AgentThreadBatchObserver>,
    #[cfg(feature = "test-seam")]
    pub wait_baseline_observer: Option<WaitBaselineObserver>,
    #[cfg(feature = "test-seam")]
    pub wait_scan_observer: Option<WaitBaselineObserver>,
    /// In-process fixture override; `serve()` leaves this unset and
    /// resolves the private state record. Never sourced from an RPC.
    pub agent_uid: Option<u32>,
    /// In-process fixture path/gid for the second socket. Production
    /// uses `/var/lib/cadence/cadence.sock` and the fixed cadence group.
    pub shared_socket: Option<(PathBuf, u32)>,
    /// Provider launch overrides (`CADENCE_CLAUDE_COMMAND`, …) for this
    /// daemon only; unset names fall back to the environment. When the
    /// test seam is armed (`test_seam`), the start paths seal this env
    /// with [`ProviderEnv::isolate_for_test`] — immediately after the
    /// arm validates and before the lease, restart marker or store is
    /// touched: an unset provider command seals to `false` instead of
    /// falling through to the installed CLI, an explicit or inherited
    /// nonempty mock is snapshotted, and a blank override refuses
    /// startup. Production is untouched.
    pub provider_env: ProviderEnv,
    /// Stall screen-sample interval in seconds for this daemon; 0 falls
    /// back to `CADENCE_STALL_SAMPLE_SECS`, then one minute. Shared so
    /// an in-process test can shrink it after start.
    pub stall_sample_secs: Arc<AtomicU64>,
    /// Stall-watch logic-time offset in seconds (`0` = wall clock).
    /// Tests advance a running daemon's budgets; production never sets it.
    pub stall_clock_offset: Arc<AtomicI64>,
    /// Stall-watch loop pacing (`None` = 2s tick); tests run it hot
    /// while the offset provides elapsed time.
    pub stall_tick: Option<Duration>,
    /// CAD-113 slot configuration: `Some` is verbatim (tests);
    /// `None` resolves `[host]` in pm.yaml, falling back to defaults.
    pub slots: Option<SlotConfig>,
    /// The slot clock — `None` is `mono_secs`; tests inject a
    /// counter they advance on demand instead of sleeping.
    pub slot_clock: Option<Arc<dyn Fn() -> f64 + Send + Sync>>,
    /// Test seam (CAD-241). When set, `serve` waits here after
    /// shutdown is requested and before `Shared::shutdown` — where
    /// endpoint facts used to be read. Production leaves it unset. The
    /// waiter observes that idle actors have already detached, then
    /// waits on the same barrier so the marker is written after that
    /// detach.
    pub release_shutdown_snapshot: Option<Arc<Barrier>>,
    /// Test-only scheduling of a second writer after the failed done
    /// transaction releases its tracker lock. Never present in release.
    #[cfg(feature = "test-seam")]
    pub after_done_write_failure: Option<Arc<dyn Fn() + Send + Sync>>,
    /// Test-only pause after a failed retry is saved as pending, while
    /// delivery_lock still excludes the next router pass.
    #[cfg(feature = "test-seam")]
    pub after_done_retry_saved: Option<DoneRetrySavedHook>,
    /// CAD-199 agent-gc timer: `Some` is verbatim (tests keep daemons
    /// hermetic this way); `None` reads `[host]
    /// agent_gc_older_than_secs` from pm.yaml each check — unset is off.
    pub agent_gc: Option<AgentGcSetting>,
    /// CAD-96 idle auto-stop: `Some` is verbatim (test daemons pin
    /// [`AutoStopSetting::off`]); `None` reads `[host]` from pm.yaml
    /// each check — unset is ON at one hour.
    pub auto_stop: Option<AutoStopSetting>,
    /// The auto-stop clock (epoch seconds) — `None` is the wall clock;
    /// tests inject one they advance instead of sleeping.
    pub auto_stop_clock: Option<Arc<dyn Fn() -> f64 + Send + Sync>>,
    /// CAD-339 report router scan period in seconds: `None` (production)
    /// is 30; `Some(0)` turns it off — test daemons stay hermetic, no
    /// tracker scan.
    pub report_router: Option<u64>,
    /// CAD-140: the `gh` the approve-and-land transaction shells.
    /// `None` is `gh` on PATH; fixtures inject their fake. Never
    /// sourced from an RPC — the binary is fixed at boot.
    pub delivery_gh: Option<PathBuf>,
    /// CAD-477 checkup period in seconds: `None` (production) is
    /// [`checkup::DEFAULT_CHECKUP_SECS`]; `Some(0)` turns it off — test
    /// daemons stay hermetic, no unattended lane judgements.
    pub checkup: Option<u64>,
    /// CAD-484: the idle lane's dispatch seam — `None` (production)
    /// runs `issue::dispatch::run`; a test injects a recorder so the
    /// pick-and-dispatch logic runs without a provider.
    pub checkup_dispatch: Option<Arc<CheckupDispatch>>,
    /// The actor's empty-queue poll — `None` is five seconds. A test
    /// that must prove a delivery came from the wake, not the poll,
    /// sets it past its own wait bound (CAD-391).
    pub idle_poll: Option<Duration>,
    /// Test seam (CAD-471): the in-process owner's stop. Setting it
    /// stops `serve` as the `shutdown` RPC does, without a connection.
    /// A test daemon on a thread of the test runner cannot stop itself
    /// over its socket when the suite runs in an agent pane: the caller
    /// rule refuses `shutdown` from that ancestry (CAD-384), correctly.
    /// Only code in this process holding the flag can set it, so the
    /// gate is untouched. Production leaves it unset.
    pub stop: Option<Arc<AtomicBool>>,
    /// Test seam: a one-shot serve-loop failure. Setting the flag makes
    /// the accept loop take its fatal-error exit — the path that must
    /// still run the shutdown below. Production leaves it unset.
    pub serve_loop_fault: Option<Arc<AtomicBool>>,
    /// Test seam (CAD-694): invoked inside every `shutdown_entries`
    /// transaction with that attempt's live tx — a test can mutate rows
    /// or return a synthetic sqlite error, proving rollback and the
    /// retry bound without wedging the store a restart then opens.
    /// Never set from RPC, PM, or the environment. `pub(crate)` — the
    /// hook type references the crate-internal `WriteTxn` facade and is
    /// not a public/producer authority surface.
    pub shutdown_entries_hook: Option<crate::store::ShutdownEntriesHook>,
    /// CAD-313: the operator-auth clock (epoch seconds) — `None` is the
    /// wall clock; tests inject one they advance past a link's TTL.
    pub operator_clock: Option<Arc<dyn Fn() -> i64 + Send + Sync>>,
    /// CAD-506: the platform adapters this daemon proxies through —
    /// `platform` name → adapter. CAD-367/501 register real ones;
    /// tests register the shared-fixture `FakePlatform`.
    pub platforms: effect_rpc::PlatformMap,
    /// Trusted embedding composition assertions; never deserialized from PM,
    /// app, RPC or worker input. None reads the fixed root-owned image file.
    pub provider_deployments: Option<crate::platform::deployments::DeploymentMetadata>,
    /// CAD-506 test seam: consulted once per accepted effect between
    /// the durable `decided` write and execution. `false` models the
    /// daemon dying inside §5.4 step 5's window — the decision is
    /// recorded, the run never starts, and a restart reconciles the
    /// row. Production leaves it unset (always executes).
    pub effect_execute_gate: Option<effect_rpc::EffectExecuteGate>,
    /// CAD-771: daemon-side publish dispatch observation (see Shared).
    /// Tests register a fake; production leaves it unset until the send
    /// adapter lands. Never set from PM, RPC, or worker input.
    pub social_publish_sender:
        Option<std::sync::Arc<dyn crate::platform::agenticos_external::publish::PublishSender>>,
    /// CAD-1020: driver tick interval override in milliseconds — the
    /// test seam; bypasses the production seconds clamp so tests run
    /// the loop hot. `None` resolves env/default. Never from PM/RPC.
    pub social_publish_driver_ms: Option<u64>,
    /// Test seam only: parks the publish driver so a fixture can observe a
    /// crashed daemon's rows untouched. No env knob; production always runs it.
    pub social_publish_driver_off: bool,
    /// CAD-1020: test-only clock for the driver's due/lateness
    /// comparisons — `None` is wall epoch. Tests pin it to schedule
    /// in the past/future without sleeping.
    pub social_publish_driver_clock: Option<Arc<dyn Fn() -> i64 + Send + Sync>>,
    /// CAD-1020, lib tests only: runs inside the driver between a
    /// committed claim and its send (the lease-loss window).
    #[cfg(test)]
    pub(crate) social_publish_driver_after_claim: Option<Arc<dyn Fn() + Send + Sync>>,
    /// Test seam: the clock `settle_social_send` waits by — `None` is
    /// the wall clock. Never set from PM, RPC, or env.
    pub app_social_settle_clock: Option<Arc<dyn AppSettleClock>>,
    /// CAD-979: retained-media import client resolved once at attach (same
    /// credential as the sender). Never set from PM, RPC, or worker input.
    pub social_media_importer:
        Option<std::sync::Arc<crate::platform::agenticos_external::media_import::MediaImporter>>,
    /// CAD-979 v9: `provider.read` destinations resolver (local→AOS
    /// `connectionId` map). Never set from PM, RPC, or worker input.
    pub social_media_resolver:
        Option<std::sync::Arc<crate::platform::agenticos_external::media_import::MediaResolver>>,
    /// Trusted test callback after the exact app executing claim, before
    /// Local commit, while the release lock remains held and SQL is dropped.
    /// False preserves executing uncertainty for restart reconciliation.
    /// Production leaves this unset; it is never controlled by RPC fields.
    pub app_release_claim_gate: Option<effect_rpc::EffectExecuteGate>,
    /// CAD-546: the `local` platform's outbox root —
    /// `platform_outbox` lists it. `platform::local::register` sets it
    /// with the adapter; a daemon without the `local` platform leaves
    /// it `None` and the read refuses.
    pub outbox_dir: Option<PathBuf>,
    /// CAD-785: extra TLS trust anchors for the isolated synthetic
    /// SMTP rig (PEM bytes of the test CA). In-process fixtures set
    /// this verbatim; production leaves it `None` and verifies SMTP
    /// certificates against the platform roots alone. Never read
    /// from RPC, PM or the environment.
    pub smtp_test_ca_pem: Option<Vec<u8>>,
    #[cfg(any(test, feature = "test-seam"))]
    pub agenticos_provider_fixture_origin: Option<String>,
    /// CAD-538: the hosted lifecycle — `Some` is verbatim (a `Hosted`
    /// with `lease` unset is explicitly off, which is how tests pin
    /// it); `None` reads the tracker's `hosted:` table in pm.yaml.
    pub lease: Option<crate::lease::Hosted>,
    /// CAD-702: test-only HTTP lease endpoint override — when the
    /// configured spec is HTTP, the renewal transport dials this URL
    /// (a loopback stub) instead of `lease.internal`. The configured
    /// spec is still parsed, so endpoint restrictions hold; only
    /// in-process fixtures set this, never pm.yaml, RPC, or env.
    /// Production leaves it unset.
    #[cfg(all(debug_assertions, feature = "test-seam"))]
    pub lease_http_endpoint_override: Option<String>,
    /// CAD-702: test-only extra dwell inside the shutdown flush, so a
    /// test can prove renewal spans a slow flush. In-process fixtures
    /// only; production leaves it unset.
    pub flush_delay_for_test: Option<Duration>,
    /// CAD-947: test-only dwell inside startup, after the store opens
    /// and the lease fence is installed but before the first startup
    /// write — a recovery that outlives the lease TTL. In-process
    /// fixtures only; production leaves it unset.
    pub startup_delay_for_test: Option<Duration>,
    /// Signals a bound daemon socket to the owning in-process fixture.
    #[cfg(feature = "test-seam")]
    #[doc(hidden)]
    pub socket_bound_for_test: Option<std::sync::mpsc::Sender<()>>,
    /// Test seam (CAD-694): runs inside the shutdown flush worker
    /// before the checkpoint — park it to hold the flush open while the
    /// exit tail's budget lapses. Production leaves it unset.
    pub flush_gate_for_test: Option<FlushGate>,
    /// Test seam (CAD-694): runs as the flush worker's last act — its
    /// completion receipt, so a test that parks the worker can wait for
    /// its late completion instead of racing it. Production leaves it
    /// unset.
    pub flush_done_for_test: Option<FlushGate>,
    /// Test seam (CAD-694): replaces the flush bound the exit tail
    /// waits on — a test proves the withheld-release path without
    /// paying a real lease `flush_timeout`. Production leaves it unset.
    pub flush_budget_for_test: Option<Duration>,
    /// Test seam (CAD-694): when set, `serve` treats `relaunch_agents`
    /// as failed — the failed-start exit must still drain actors and
    /// release the lease tail. Production leaves it unset.
    pub relaunch_fault_for_test: Option<Arc<AtomicBool>>,
    /// Test seam (CAD-694): replaces the `shutdown_entries` retry
    /// backoff multiplier (production 50ms) — tests prove the retry
    /// bound without paying wall-clock sleeps. Production leaves it
    /// unset.
    pub shutdown_backoff_ms_for_test: Option<u64>,
    /// CAD-482: arm the test-only caller seam. Honored only in
    /// `test-seam` builds; a daemon asked for it on any other build
    /// refuses to start rather than fall back to ambient identity.
    /// Arming mints `<state>/seam/token` — the credential asserting
    /// callers present — and is refused for the production state dir
    /// or a dir outside the temp root.
    pub test_seam: bool,
    /// CAD-786: pause between campaign-send submissions in
    /// milliseconds; `0` is the production default (1 s). Tests pin
    /// a small value so waits stay short.
    pub crm_send_interval_ms: u64,
    /// CAD-1063: pause before re-presenting deliveries waiting on the
    /// platform's owner approval, in milliseconds; `0` is the
    /// production default (30 s).
    pub crm_send_pending_poll_ms: u64,
    /// CAD-1315: window before a still-unresolved image job settles
    /// `uncertain`, in milliseconds; `0` is the production default (10 min).
    pub image_job_window_ms: u64,
    /// CAD-1315: first retry pause after a transient image failure, in
    /// milliseconds; `0` is the production default (5 s).
    pub image_job_backoff_ms: u64,
    /// CAD-1063: the hosted CRM email transport. Set by
    /// `platform::agenticos::attach` on a daemon holding a hosted
    /// lease (and by fixtures); `None` keeps the SMTP path. Never
    /// sourced from RPC or PM.
    pub hosted_email: Option<crate::platform::hosted_email::HostedEmail>,
    /// CAD-1562: the hosted WhatsApp door (`agenticos.whatsapp-door.v1`).
    /// Set by `platform::agenticos::attach` only on a daemon holding a
    /// hosted lease (and by fixtures). Never sourced from RPC or PM.
    pub hosted_whatsapp: Option<crate::platform::hosted_whatsapp::HostedWhatsapp>,
    /// CAD-1126: the hosted `smtp.internal` pass-through. Set by
    /// `platform::agenticos::attach` on a daemon holding a hosted lease
    /// (and by fixtures), or — CAD-1158 — from the dedicated versioned
    /// image-owned SMTP admission (`hosted-smtp-relay@1` on fixed
    /// `http://smtp.internal`) with the lifecycle lease off; `None` keeps
    /// direct SMTP. Never sourced from RPC or PM.
    pub smtp_internal: Option<crate::platform::smtp_internal::SmtpInternal>,
    /// CAD-1128: owner-selected dedicated encrypted-SQLite custody for
    /// new SMTP-shape Connections — the key file lives outside the
    /// state dir and every ordinary artifact root. `None` keeps the
    /// legacy backend selection. Never sourced from RPC or PM.
    pub encrypted_custody: Option<crate::platform::encrypted_sqlite::EncryptedCustodyConfig>,
    /// Root-owned protected runtime deployment profile. This is deployment
    /// metadata, never a model, RPC, PM or environment-selected authority.
    pub protected_runtime_profile: Option<PathBuf>,
    /// CAD-786: the public origin unsubscribe links mint
    /// (`{origin}/unsubscribe/<token>`). `https://` anywhere or
    /// loopback `http://` for rigs; `None` refuses
    /// `crm_send_prepare`. Never sourced from RPC, PM or env —
    /// daemon configuration sets it.
    pub unsubscribe_origin: Option<String>,
    /// `test-seam`: budget gate parked on between campaign-send rows.
    /// `None` in production — the field does not exist there.
    #[cfg(feature = "test-seam")]
    pub crm_send_row_gate: Option<Arc<crate::test_seam::SendRowGate>>,
}

impl crate::platform::PlatformRegistry for ServeOptions {
    fn platforms_mut(&mut self) -> &mut crate::platform::PlatformMap {
        &mut self.platforms
    }
}

impl crate::platform::LocalRegistry for ServeOptions {
    fn outbox_dir_mut(&mut self) -> &mut Option<PathBuf> {
        &mut self.outbox_dir
    }
}

impl crate::platform::PlatformComposition for ServeOptions {
    fn attach_view(&mut self) -> crate::platform::AttachView<'_> {
        crate::platform::AttachView {
            platforms: &mut self.platforms,
            provider_deployments: &mut self.provider_deployments,
            hosted_email: &mut self.hosted_email,
            hosted_whatsapp: &mut self.hosted_whatsapp,
            smtp_internal: &mut self.smtp_internal,
            social_publish_sender: &mut self.social_publish_sender,
            social_media_importer: &mut self.social_media_importer,
            social_media_resolver: &mut self.social_media_resolver,
        }
    }
}
