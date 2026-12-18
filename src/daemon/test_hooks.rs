//! Test-only hooks, observers, and fault injections mounted on [`Shared`].

use super::*;

pub(super) struct TestHooks {
    #[cfg(feature = "test-seam")]
    pub(super) cloud_projection_observer: Option<CloudProjectionObserver>,
    #[cfg(feature = "test-seam")]
    pub(super) agent_thread_batch_observer: Option<AgentThreadBatchObserver>,
    #[cfg(feature = "test-seam")]
    pub(super) wait_baseline_observer: Option<WaitBaselineObserver>,
    #[cfg(feature = "test-seam")]
    pub(super) wait_scan_observer: Option<WaitBaselineObserver>,
    /// CAD-2215 acceptance scaffolding (see
    /// [`ServeOptions::master_state_ignore_relay`]); test builds only.
    pub(super) master_state_ignore_relay: bool,
    /// CAD-2215 acceptance scaffolding for `job_list` (see
    /// [`ServeOptions::job_list_ignore_relay`]); test builds only.
    pub(super) job_list_ignore_relay: bool,
    /// CAD-2215 acceptance scaffolding for `thread_read` (see
    /// [`ServeOptions::thread_read_ignore_relay`]); test builds only.
    pub(super) thread_read_ignore_relay: Option<Arc<AtomicBool>>,
    pub(super) member_history_page_fault: Option<Arc<std::sync::atomic::AtomicU8>>,
    pub(super) human_room_page_fault: Option<Arc<std::sync::atomic::AtomicU8>>,
    /// Test-only bitmask: LIST=1, SHOW=2, EVENTS=4 ignore relay proof.
    pub(super) agent_reads_ignore_relay: Option<Arc<std::sync::atomic::AtomicU8>>,
    pub(super) assist_request_sweep_observer: Option<AssistRequestSweepObserver>,
    pub(super) app_grant_forward_snapshot_hook: Option<AppGrantForwardSnapshotHook>,
    pub(super) job_events_snapshot_hook: Option<JobEventsSnapshotHook>,
    pub(super) agent_events_selected_hook: Option<AgentEventsSelectedHook>,
    pub(super) monitor_read_snapshot_hook: Option<MonitorReadSnapshotHook>,
    pub(super) monitor_ack_writer_hook: Option<MonitorAckWriterHook>,
    pub(super) job_detail_snapshot_hook: Option<JobDetailSnapshotHook>,
    pub(super) job_list_snapshot_hook: Option<JobDetailSnapshotHook>,
    pub(super) agent_list_selected_hook: Option<AgentListSelectedHook>,
    pub(super) agent_show_selected_hook: Option<AgentShowSelectedHook>,
    /// CAD-XXXX: test-only injection for the platform membership lookup —
    /// when set, `current_public_hash_from` resolves the fresh platform role
    /// through this closure instead of the private `api.internal` POST, so a
    /// `#[cfg(test)]` driver can route a synthetic outage or answer through
    /// the real authority mapping. Production never sets it.
    pub(super) membership_lookup_for_test: Option<MembershipLookupForTest>,
    /// `test-seam`: parks the send worker between recipient rows.
    #[cfg(feature = "test-seam")]
    pub(super) crm_send_row_gate: Option<Arc<crate::test_seam::SendRowGate>>,
    #[cfg_attr(
        not(all(target_os = "linux", target_arch = "x86_64")),
        allow(dead_code)
    )]
    pub(super) agenticos_provider_fixture_origin: Option<String>,
    #[cfg(all(feature = "test-seam", target_os = "linux", target_arch = "x86_64"))]
    pub(super) credential_entry_fixture: Option<Arc<credential_entry_fixture::Fixture>>,
    #[cfg(feature = "test-seam")]
    pub(super) after_done_write_failure: Option<Arc<dyn Fn() + Send + Sync>>,
    #[cfg(feature = "test-seam")]
    pub(super) after_done_retry_saved: Option<DoneRetrySavedHook>,
}

impl TestHooks {
    pub(super) fn from_options(opts: &ServeOptions) -> Self {
        Self {
            #[cfg(feature = "test-seam")]
            cloud_projection_observer: opts.cloud_projection_observer.clone(),
            #[cfg(feature = "test-seam")]
            agent_thread_batch_observer: opts.agent_thread_batch_observer.clone(),
            #[cfg(feature = "test-seam")]
            wait_baseline_observer: opts.wait_baseline_observer.clone(),
            #[cfg(feature = "test-seam")]
            wait_scan_observer: opts.wait_scan_observer.clone(),
            master_state_ignore_relay: opts.master_state_ignore_relay,
            job_list_ignore_relay: opts.job_list_ignore_relay,
            thread_read_ignore_relay: opts.thread_read_ignore_relay.clone(),
            member_history_page_fault: opts.member_history_page_fault.clone(),
            human_room_page_fault: opts.human_room_page_fault.clone(),
            agent_reads_ignore_relay: opts.agent_reads_ignore_relay.clone(),
            assist_request_sweep_observer: opts.assist_request_sweep_observer.clone(),
            app_grant_forward_snapshot_hook: opts.app_grant_forward_snapshot_hook.clone(),
            job_events_snapshot_hook: opts.job_events_snapshot_hook.clone(),
            agent_events_selected_hook: opts.agent_events_selected_hook.clone(),
            monitor_read_snapshot_hook: opts.monitor_read_snapshot_hook.clone(),
            monitor_ack_writer_hook: opts.monitor_ack_writer_hook.clone(),
            job_detail_snapshot_hook: opts.job_detail_snapshot_hook.clone(),
            job_list_snapshot_hook: opts.job_list_snapshot_hook.clone(),
            agent_list_selected_hook: opts.agent_list_selected_hook.clone(),
            agent_show_selected_hook: opts.agent_show_selected_hook.clone(),
            membership_lookup_for_test: opts.membership_lookup_for_test.clone().map(|lookup| {
                Box::new(
                    move |hash: &str, sub: &str, company: &str, instance: &str| {
                        lookup(hash, sub, company, instance)
                    },
                ) as MembershipLookupForTest
            }),
            #[cfg(feature = "test-seam")]
            crm_send_row_gate: opts.crm_send_row_gate.clone(),
            agenticos_provider_fixture_origin: opts.agenticos_provider_fixture_origin.clone(),
            #[cfg(all(feature = "test-seam", target_os = "linux", target_arch = "x86_64"))]
            credential_entry_fixture: opts.credential_entry_fixture.clone(),
            #[cfg(feature = "test-seam")]
            after_done_write_failure: opts.after_done_write_failure.clone(),
            #[cfg(feature = "test-seam")]
            after_done_retry_saved: opts.after_done_retry_saved.clone(),
        }
    }
}
