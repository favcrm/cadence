//! Lower `cadence app` subcommand definitions and install/catalogue parameter helpers.

#![forbid(unsafe_code)]
#![cfg_attr(not(test), deny(clippy::wildcard_imports, clippy::unwrap_used))]

use std::path::PathBuf;

use cadence_agent::error::{Error, Result};
use clap::Subcommand;
use serde_json::{json, Value};

#[derive(Subcommand)]
pub(crate) enum BindingAction {
    /// Bind one declared capability slot to an exact connection ID.
    Create {
        install_id: String,
        #[arg(long)]
        context_id: Option<String>,
        #[arg(long)]
        slot: String,
        #[arg(long)]
        connection_id: String,
        #[arg(long)]
        request_id: String,
    },
    /// List bindings, optionally for an exact context.
    #[command(visible_alias = "list")]
    Ls {
        install_id: String,
        #[arg(long)]
        context_id: Option<String>,
    },
    /// Inspect one installation's exact binding.
    Show {
        install_id: String,
        binding_id: String,
    },
    /// Change the connection at the expected binding revision.
    Set {
        install_id: String,
        binding_id: String,
        #[arg(long)]
        expected_revision: u64,
        #[arg(long)]
        connection_id: String,
    },
    /// CAD-1123: record where this binding publishes (destination, label,
    /// toolkit, timezone and send grant) once, at the expected revision.
    Publish {
        install_id: String,
        binding_id: String,
        #[arg(long)]
        expected_revision: u64,
        #[arg(long)]
        destination_id: String,
        #[arg(long)]
        destination_label: String,
        #[arg(long)]
        toolkit: String,
        #[arg(long)]
        timezone: String,
        #[arg(long)]
        grant_id: String,
    },
    /// Revoke a binding at its expected revision.
    Revoke {
        install_id: String,
        binding_id: String,
        #[arg(long)]
        expected_revision: u64,
    },
}

#[derive(Clone, Copy, clap::ValueEnum)]
pub(crate) enum ResolutionChoice {
    Close,
    Acknowledge,
}

impl ResolutionChoice {
    pub(super) fn as_str(self) -> &'static str {
        match self {
            Self::Close => "close",
            Self::Acknowledge => "acknowledge",
        }
    }
}

#[derive(Subcommand)]
pub(crate) enum EffectAction {
    /// Close an uncertain receipt or acknowledge a flagged terminal outcome.
    /// Resolution retains history and never executes a release.
    Resolve {
        effect_id: String,
        #[arg(long)]
        digest: String,
        #[arg(long, value_enum)]
        resolution: ResolutionChoice,
    },
    /// Stage stored accepted artifact bytes; no caller content or path is accepted.
    Stage {
        run_id: String,
        #[arg(long)]
        artifact_id: String,
        #[arg(long)]
        slot: String,
        #[arg(long)]
        request_id: String,
        #[arg(long)]
        title: String,
    },
    /// Inspect the complete staged effect and approval digest.
    Show { effect_id: String },
    /// List release receipts; context filtering requires an installation.
    #[command(visible_alias = "list")]
    Ls {
        #[arg(long)]
        install_id: Option<String>,
        #[arg(long, requires = "install_id")]
        context_id: Option<String>,
    },
    /// Approve the exact staged digest for one outward release.
    Accept {
        effect_id: String,
        #[arg(long)]
        digest: String,
    },
    /// Decline the exact staged digest without publishing.
    Decline {
        effect_id: String,
        #[arg(long)]
        digest: String,
    },
}

/// The source the daemon installs from: URLs pass through, a local path
/// is made absolute because the daemon refuses relative ones. A
/// `builtin:` source is refused here — the built-in catalog is retired
/// (CAD-1422); the daemon refuses it too, but the CLI names the retired
/// form instead of passing it through. Shared by `install`,
/// `install-check`, `upgrade-check`.
pub(super) fn install_source(source: &str) -> Result<String> {
    if source.starts_with("builtin:") {
        return Err(Error::rejected(
            "builtin: sources are retired (CAD-1422) — install from the app's detached repository (a path or Git URL)",
        ));
    }
    if source.contains("://") || source.starts_with("git@") {
        return Ok(source.to_string());
    }
    Ok(std::fs::canonicalize(source)
        .map_err(|e| Error::rejected(format!("workspace app source: {e}")))?
        .to_string_lossy()
        .into_owned())
}

pub(super) fn catalogue_params(
    params: &mut Value,
    id: &Option<String>,
    version: &Option<String>,
    digest: &Option<String>,
    resolution: &Option<String>,
) -> Result<()> {
    let locator = match (id, version, digest) {
        (None, None, None) => None,
        (Some(id), Some(version), Some(digest)) => {
            Some(json!({"id": id, "version": version, "digest": digest}))
        }
        _ => {
            return Err(Error::rejected(
                "catalogue id, version and digest must be set together",
            ))
        }
    };
    if locator.is_some() && resolution.is_some() {
        return Err(Error::rejected(
            "catalogue locator and manual resolution are mutually exclusive",
        ));
    }
    if let Some(resolution) = resolution {
        if resolution != "manual" {
            return Err(Error::rejected("catalogue resolution must be manual"));
        }
        params["catalogue_resolution"] = json!("manual");
    }
    if let Some(locator) = locator {
        params["catalogue"] = locator;
    }
    Ok(())
}

#[derive(Subcommand)]
pub(crate) enum AssistantAction {
    /// List the actions this installation declares for the current context.
    Actions {
        /// Installation id; omitted means the live turn's verified App scope.
        install_id: Option<String>,
        #[arg(long)]
        context_id: Option<String>,
        #[arg(long)]
        message: Option<String>,
        #[arg(long)]
        token: Option<String>,
    },
    Invoke {
        /// Installation id; omitted means the live turn's verified App scope.
        install_id: Option<String>,
        #[arg(long)]
        context_id: Option<String>,
        #[arg(long)]
        message: Option<String>,
        #[arg(long)]
        token: Option<String>,
        #[arg(long)]
        action_id: String,
        /// Idempotency key; omitted derives one from the turn, action and input.
        #[arg(long)]
        operation_id: Option<String>,
        /// Inline JSON, `@file`, a file path, or `-` for stdin.
        #[arg(long)]
        input: String,
        /// Poll until the operation leaves `running`.
        #[arg(long)]
        wait: bool,
    },
    OperationShow {
        /// Installation id; omitted means the live turn's verified App scope.
        install_id: Option<String>,
        #[arg(long)]
        context_id: Option<String>,
        #[arg(long)]
        message: Option<String>,
        #[arg(long)]
        token: Option<String>,
        #[arg(long)]
        operation_id: String,
    },
    /// Operator decision on one pending permission request.
    Decide {
        install_id: String,
        #[arg(long)]
        context_id: String,
        #[arg(long)]
        operation_id: String,
        /// The operation revision the decision was made against.
        #[arg(long)]
        expected_revision: u64,
        #[arg(long, value_parser = ["allow_once", "allow_always", "deny"])]
        decision: String,
    },
}

#[derive(Subcommand)]
pub(crate) enum CatalogAction {
    /// Selected hosted workspace only: inspect an immutable published release; never uploads local files.
    ReleaseCheck {
        listing: String,
        #[arg(long)]
        version: String,
        #[arg(long)]
        digest: String,
        #[arg(long, requires_all = ["expected_digest", "expected_generation"])]
        install_id: Option<String>,
        #[arg(long, requires = "install_id")]
        expected_digest: Option<String>,
        #[arg(long, requires = "install_id")]
        expected_generation: Option<String>,
    },
    /// Selected hosted workspace only: consent to the exact release-check JSON review.
    ReleaseInstall {
        listing: String,
        #[arg(long)]
        version: String,
        #[arg(long)]
        digest: String,
        #[arg(long)]
        operation_id: String,
        #[arg(long)]
        review: PathBuf,
    },
    /// Selected hosted workspace only: update exact old bytes/generation to a reviewed published release.
    ReleaseUpdate {
        install_id: String,
        listing: String,
        #[arg(long)]
        version: String,
        #[arg(long)]
        digest: String,
        #[arg(long)]
        expected_digest: String,
        #[arg(long)]
        expected_generation: String,
        #[arg(long)]
        operation_id: String,
        #[arg(long)]
        review: PathBuf,
    },
    /// Selected hosted workspace only: revoke package approval, not business data or run recovery.
    ReleaseRevoke {
        install_id: String,
        #[arg(long)]
        digest: String,
        #[arg(long)]
        expected_generation: String,
        #[arg(long)]
        operation_id: String,
    },
    /// Selected hosted workspace only: read a durable receipt; dispatched is not executed.
    Operation { operation_id: String },
    /// Selected hosted workspace only: discover the pending operation as a current owner.
    Pending { app: String },
    /// Selected hosted workspace only: observe/cancel preparation; never redispatch a mutation.
    Reconcile { operation_id: String },
    /// Approve the exact installed digest for supported local artifact steps.
    Approve {
        install_id: String,
        #[arg(long)]
        digest: String,
    },
    /// Revoke local capabilities without changing legacy project approvals.
    Revoke {
        install_id: String,
        #[arg(long)]
        digest: String,
    },
    /// Explicitly resume or roll back a retained catalog migration journal.
    MigrationRecover {
        journal_id: String,
        #[arg(long)]
        rollback: bool,
    },
    /// Install a validated bundle without creating a project or grants.
    Install {
        source: String,
        /// Refuse unless the resolved bundle digest equals this value, as
        /// returned by `install-check`. Omitted: install whatever resolves.
        #[arg(long)]
        expected_digest: Option<String>,
        /// Catalogue id, with `--catalogue-version` and `--catalogue-digest`.
        #[arg(long)]
        catalogue_id: Option<String>,
        #[arg(long)]
        catalogue_version: Option<String>,
        #[arg(long)]
        catalogue_digest: Option<String>,
        /// `manual` clears catalogue provenance on a non-catalogue install.
        #[arg(long)]
        catalogue_resolution: Option<String>,
    },
    /// Read-only: resolve and validate a bundle exactly as install would and
    /// return its digest, name, version and file list. Writes nothing.
    InstallCheck {
        source: String,
        #[arg(long)]
        catalogue_id: Option<String>,
        #[arg(long)]
        catalogue_version: Option<String>,
        #[arg(long)]
        catalogue_digest: Option<String>,
        #[arg(long)]
        catalogue_resolution: Option<String>,
    },
    /// Replace one exact workspace bundle while keeping its installation ID.
    /// The current digest and catalog generation must match the inspected row.
    UpgradeCheck {
        install_id: String,
        source: String,
        #[arg(long)]
        expected_digest: String,
        #[arg(long)]
        expected_generation: String,
        #[arg(long)]
        catalogue_id: Option<String>,
        #[arg(long)]
        catalogue_version: Option<String>,
        #[arg(long)]
        catalogue_digest: Option<String>,
        /// `manual` when this source is not a catalogue release.
        #[arg(long)]
        catalogue_resolution: Option<String>,
    },
    /// Apply an inspected upgrade, pinned to both old and proposed bytes.
    Upgrade {
        install_id: String,
        source: String,
        #[arg(long)]
        expected_digest: String,
        #[arg(long)]
        expected_generation: String,
        #[arg(long)]
        expected_new_digest: String,
        #[arg(long)]
        request_id: String,
        #[arg(long)]
        catalogue_id: Option<String>,
        #[arg(long)]
        catalogue_version: Option<String>,
        #[arg(long)]
        catalogue_digest: Option<String>,
        #[arg(long)]
        catalogue_resolution: Option<String>,
    },
    /// Resume a retained workspace upgrade after interrupted Git delivery.
    UpgradeRecover {
        install_id: String,
        #[arg(long)]
        request_id: String,
    },
    /// List catalogued installations. Never migrates on read.
    #[command(visible_alias = "list")]
    Ls,
    /// Inspect an exact stable installation ID.
    Show { install_id: String },
    /// Explicitly catalogue/backfill existing legacy installations.
    Migrate,
    /// Resume a retained installation journal after a failed delivery.
    Recover { install_id: String },
}

#[derive(Subcommand)]
pub(crate) enum RunAction {
    /// Freeze a checked local workflow and explicit inputs; does not dispatch.
    Create {
        install_id: String,
        #[arg(long)]
        workflow: String,
        /// JSON object of string inputs, including declared worker roles.
        #[arg(long)]
        inputs: PathBuf,
        /// Idempotency key; reuse with different inputs is refused.
        #[arg(long)]
        request_id: String,
        /// Registered PM whose workers execute this run. Omitted for a
        /// host-execution workflow (CAD-1171), which runs no worker.
        #[arg(long)]
        owner_pm: Option<String>,
        /// Optional discovery link; confers no authority.
        #[arg(long)]
        project_link: Option<String>,
        /// Exact optional brand context; omission means a context-free run.
        #[arg(long)]
        context_id: Option<String>,
        /// Exact previously fetched provider result, if this run uses a source post.
        #[arg(long, requires = "selected_post_id")]
        source_receipt_id: Option<String>,
        #[arg(long, requires = "source_receipt_id")]
        selected_post_id: Option<String>,
    },
    /// Approve the exact frozen run snapshot; does not authorize outward release.
    Approve {
        run_id: String,
        #[arg(long)]
        digest: String,
    },
    /// Cancel a run and prevent further dispatch.
    Cancel { run_id: String },
    /// Retire a terminal legacy run's unrecorded team-role provenance.
    /// The run's state and history are unchanged; the app-team check
    /// stops holding its input values.
    RetireLegacy { run_id: String },
    /// Dispatch eligible steps of an explicitly approved run.
    Dispatch { run_id: String },
    /// Inspect an exact app-owned run and its output receipts.
    Show { run_id: String },
    /// List app-owned runs, optionally for an exact installation.
    #[command(visible_alias = "list")]
    Ls {
        #[arg(long)]
        install_id: Option<String>,
        #[arg(long, requires = "install_id")]
        context_id: Option<String>,
    },
    /// Read a bounded text artifact as the operator or its assigned dependent turn.
    Artifact {
        artifact_id: String,
        /// Active dependent kickoff; requires its current turn token.
        #[arg(long, requires = "token")]
        message: Option<String>,
        #[arg(long, requires = "message")]
        token: Option<String>,
    },
    /// Invoke one frozen read/draft capability during the assigned app turn.
    CapabilityCall {
        #[arg(long)]
        message: String,
        #[arg(long)]
        token: String,
        #[arg(long)]
        slot: String,
        #[arg(long)]
        request_id: String,
        #[arg(long)]
        input_json: String,
    },
    /// Operator view of durable capability receipts for one run.
    CapabilityResults { run_id: String },
    /// Operator or assigned turn view of one exact receipt.
    CapabilityResult {
        receipt_id: String,
        #[arg(long, requires = "token")]
        message: Option<String>,
        #[arg(long, requires = "message")]
        token: Option<String>,
    },
    /// Operator or assigned turn download of one exact bounded asset.
    CapabilityAsset {
        receipt_id: String,
        #[arg(long, requires = "token")]
        message: Option<String>,
        #[arg(long, requires = "message")]
        token: Option<String>,
    },
    /// Record accept or decline of one reviewed artifact. Does not publish.
    /// One decision per run; the same request replays and a different
    /// decision conflicts.
    Disposition {
        run_id: String,
        #[arg(long)]
        request_id: String,
        #[arg(long)]
        artifact_id: String,
        #[arg(long)]
        digest: String,
        #[arg(long, value_enum)]
        decision: RunDisposition,
    },
    /// Write one host issue for one 1-based proposal. Requires an accepted
    /// disposition of this artifact. The same request returns the same
    /// issue; any other proposal on the run conflicts.
    Ticket {
        run_id: String,
        #[arg(long)]
        request_id: String,
        #[arg(long)]
        artifact_id: String,
        #[arg(long)]
        digest: String,
        /// 1-based index into `## Proposed next steps`.
        #[arg(long)]
        index: u32,
        #[arg(long)]
        project: String,
    },
}

#[derive(Clone, Copy, Debug, clap::ValueEnum)]
pub(crate) enum RunDisposition {
    Accept,
    Decline,
}

impl RunDisposition {
    pub(super) fn as_str(self) -> &'static str {
        match self {
            Self::Accept => "accept",
            Self::Decline => "decline",
        }
    }
}
