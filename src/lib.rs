//! Cadence agent controller — library surface.
//!
//! The CLI binary `cadence` is a thin client over this library plus the
//! Unix-socket daemon defined in [`daemon`].

// Test code spawns freely: a test binary never runs the CAD-308 reaper
// (only `daemon run` does, and `reaper`'s own proof in a process of its
// own), so the spawn registry need not see test spawns.
#![cfg_attr(test, allow(clippy::disallowed_methods))]
// CAD-1085: the protected runtime and its whole daemon surface exist only on
// x86_64 Linux. Other targets compile the shared types so cross-platform code
// keeps building, and the protected paths are dormant by design, so their
// helpers read as dead code there. Keep the lint fully on where it matters.
#![cfg_attr(
    not(all(target_os = "linux", target_arch = "x86_64")),
    allow(dead_code, unused_imports)
)]

// Production console output must not interrupt a finite operation on EPIPE.
// Tests retain libtest's normal output capture; CLI integration tests run the
// production writers.
#[cfg(not(test))]
use crate::output as console_output;
#[cfg(not(test))]
#[macro_use]
mod console_macros;

pub mod adapter;
pub mod agent_roles;
pub mod agent_settings;
pub mod agent_uid;
pub mod app_assistant;
pub mod app_preview_export;
pub mod app_run_workflow;
pub mod attachment_image;
pub mod backup;
pub mod board_identity;
pub mod build_info;
pub mod business_templates;
pub mod cli_actor;
pub mod client;
pub mod cloud_agent;
pub mod confine;
pub mod context_pack;
pub mod continuity;
// Test support for the shared ADR 0006 fixture — a deterministic
// platform double, not a live adapter. Hidden from the public API docs.
#[doc(hidden)]
pub mod contract_fixture;
#[path = "daemon/shared.rs"]
pub mod daemon;
pub mod delivery;
// CAD-777: board sign-in through the AgenticOS device grant.
#[cfg(test)]
mod board_schema_test;
pub mod doctor;
pub mod error;
pub mod fd_fs;
pub mod filter;
pub mod gh_guard;
#[doc(hidden)]
pub mod hash;
pub mod home;
#[doc(hidden)]
pub mod ident;
pub mod inbox;
#[cfg(all(target_os = "linux", target_arch = "x86_64"))]
#[doc(hidden)]
pub mod installer_bundle;
pub mod issue;
#[doc(hidden)]
pub mod issuer_transport;
pub mod lease;
#[doc(hidden)]
pub mod managed_section;
pub mod master;
pub mod master_perm;
#[doc(hidden)]
pub mod mcp_tool_names;
pub mod memory;
pub mod model_defaults;
pub mod needs_dismiss;
#[path = "operator_auth_shared.rs"]
pub mod operator_auth;
#[doc(hidden)]
pub mod origin;
pub mod output;
pub mod peer;
pub mod pi_policy;
pub mod platform;
#[doc(hidden)]
pub mod printed_command;
pub mod proc;
#[doc(hidden)]
pub mod project_policy;
pub(crate) mod protected_pi_profile;
#[cfg(all(target_os = "linux", target_arch = "x86_64"))]
pub mod protected_runtime;
#[cfg(not(all(target_os = "linux", target_arch = "x86_64")))]
#[path = "protected_runtime_stub.rs"]
pub mod protected_runtime;
pub mod proto;
pub mod reaper;
pub mod release_path;
pub mod remote_auth;
pub mod remote_cli;
pub mod remote_enrollment;
pub mod remote_result_outbox;
pub mod rollout;
pub mod runner;
pub mod sandbox;
pub mod secret;
pub mod skill;
pub mod slots;
pub mod store;
pub mod tailnet_proof;
#[doc(hidden)]
pub mod task_acceptance;
#[cfg(any(test, feature = "test-seam"))]
#[doc(hidden)]
pub mod test_ports;
pub mod test_seam;
#[cfg(feature = "test-seam")]
#[doc(hidden)]
pub fn send_row_gate_take(gate: &test_seam::SendRowGate) {
    gate.take();
}
pub mod thread_search;
pub mod turn_snapshot;
pub mod ui;
pub mod web_publish;
pub mod web_sites;
pub mod wiki;
pub mod worktree;

// CAD-1429: test-only harness that compiles the production `cli/web.rs`
// into this library's unit tests (so the loopback test pin applies). Absent
// from every non-test build.
#[cfg(test)]
extern crate self as cadence_agent;
#[cfg(any(test, feature = "test-seam"))]
#[doc(hidden)]
pub mod test_web_issuer_tls;

pub use error::{Error, Result};

/// Shipped native host version, shared by workspace runtime crates.
pub const HOST_VERSION: &str = env!("CARGO_PKG_VERSION");

/// Root manifest path for workspace-relative converter assets.
#[doc(hidden)]
pub const WORKSPACE_MANIFEST_DIR: &str = env!("CARGO_MANIFEST_DIR");

/// Fixed no-argument non-setuid carrier entry, never a configurable exec API.
pub fn installer_carrier_entry() -> Result<()> {
    #[cfg(all(target_os = "linux", target_arch = "x86_64"))]
    {
        installer_bundle::carrier_entry()
    }
    #[cfg(not(all(target_os = "linux", target_arch = "x86_64")))]
    {
        Err(Error::rejected("installer bundle requires Linux x86_64"))
    }
}
/// Fixed host-stdin waiting entry; construction is not enrollment/release.
pub fn installer_waiting_client_entry() -> Result<()> {
    #[cfg(all(target_os = "linux", target_arch = "x86_64"))]
    {
        installer_bundle::client_entry()
    }
    #[cfg(not(all(target_os = "linux", target_arch = "x86_64")))]
    {
        Err(Error::rejected("installer bundle requires Linux x86_64"))
    }
}
/// Fixed host-only observer entry; bounded observations never elect authority.
pub fn installer_observer_entry() -> Result<()> {
    #[cfg(all(target_os = "linux", target_arch = "x86_64"))]
    {
        installer_bundle::observer_entry()
    }
    #[cfg(not(all(target_os = "linux", target_arch = "x86_64")))]
    {
        Err(Error::rejected("installer bundle requires Linux x86_64"))
    }
}
