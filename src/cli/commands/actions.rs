use super::super::*;

/// Where an agent's process runs. Derived from `(provider, endpoint_kind)`
/// by the registry; this enum only lets a read filter name the value.
#[derive(Clone, Copy, Debug, PartialEq, Eq, clap::ValueEnum)]
pub(crate) enum PlacementArg {
    Local,
    Cloud,
    Queue,
}

impl PlacementArg {
    pub(crate) fn placement(self) -> registry::Placement {
        match self {
            Self::Local => registry::Placement::Local,
            Self::Cloud => registry::Placement::Cloud,
            Self::Queue => registry::Placement::Queue,
        }
    }
}

/// Delegation mode for hosted specialist `cadence send` / `message send` calls (`--org` only).
#[derive(Clone, Copy, Debug, PartialEq, Eq, clap::ValueEnum)]
pub(crate) enum RemoteSendMode {
    #[value(name = "read_only")]
    ReadOnly,
    #[value(name = "draft_stage")]
    DraftStage,
}

impl RemoteSendMode {
    pub(crate) fn as_str(self) -> &'static str {
        match self {
            Self::ReadOnly => "read_only",
            Self::DraftStage => "draft_stage",
        }
    }
}

/// Workspace role requested for an invite or a role change. This is the
/// target role only, never the caller's authority.
#[derive(Clone, Copy, Debug, clap::ValueEnum)]
pub(crate) enum TeamRole {
    Owner,
    Member,
}

impl TeamRole {
    pub(crate) fn as_str(self) -> &'static str {
        match self {
            Self::Owner => "owner",
            Self::Member => "member",
        }
    }
}

#[derive(Subcommand)]
pub(crate) enum SupportAction {
    /// Submit a support case; read its description from a file or stdin (-).
    New {
        #[arg(long)]
        subject: String,
        #[arg(long, value_enum)]
        impact: SupportImpact,
        #[arg(long)]
        file: PathBuf,
        /// Reuse this UUID to safely repeat the same request after an unknown outcome.
        #[arg(long)]
        request_id: Option<uuid::Uuid>,
    },
    /// Read one support case by its SUP- id.
    Status { id: String },
    /// List support cases, 50 at a time.
    #[command(visible_alias = "list")]
    Ls {
        #[arg(long, default_value_t = 0)]
        offset: u64,
    },
}

#[derive(Clone, Copy, clap::ValueEnum)]
pub(crate) enum SupportImpact {
    Blocked,
    Degraded,
    Question,
}

impl SupportImpact {
    pub(crate) fn as_str(self) -> &'static str {
        match self {
            Self::Blocked => "blocked",
            Self::Degraded => "degraded",
            Self::Question => "question",
        }
    }
}

#[derive(Subcommand)]
pub(crate) enum TeamAction {
    /// List workspace members: subject id, name and role. No email addresses.
    #[command(alias = "ls")]
    List,
    /// List invitations for this workspace. Owner only. No invite tokens.
    Invites,
    /// Invite an email address. Owner only. Role defaults to member.
    Invite {
        /// Address to invite.
        email: String,
        /// Role to grant: `owner` or `member`.
        #[arg(long, value_enum, default_value = "member")]
        role: TeamRole,
        /// Initial project access grant (`key` or `key:role`, where role is `owner`, `member`, or `viewer`). Repeatable.
        #[arg(long = "project", value_name = "KEY[:ROLE]")]
        project: Vec<String>,
    },
    /// Revoke one invitation by its id. Owner only.
    #[command(name = "revoke-invite")]
    RevokeInvite {
        /// Invitation id returned by `team invites`.
        invite_id: String,
    },
    /// Change one member's role. Owner only. `--role` is required.
    #[command(name = "set-role")]
    SetRole {
        /// Member user id from `team list`.
        user_id: String,
        /// New role: `owner` or `member`.
        #[arg(long, value_enum)]
        role: TeamRole,
    },
    /// Remove one member by user id. Owner only.
    Remove {
        /// Member user id from `team list`.
        user_id: String,
    },
}

#[derive(Subcommand)]
pub(crate) enum WorktreeAction {
    /// List per-turn shadow-git snapshots recorded for a worktree.
    Snapshots {
        /// Worktree directory (defaults to current working directory).
        #[arg(long)]
        workdir: Option<PathBuf>,
        /// Print JSON output.
        #[arg(long)]
        json: bool,
    },
    /// Show the unified diff recorded for one turn snapshot (`latest` or message id).
    #[command(name = "snapshot-diff")]
    SnapshotDiff {
        /// Turn selector (`latest` or message id).
        turn_id: String,
        /// Worktree directory (defaults to current working directory).
        #[arg(long)]
        workdir: Option<PathBuf>,
    },
    /// Restore worktree files changed in one turn snapshot (`latest` or message id).
    #[command(name = "snapshot-undo")]
    SnapshotUndo {
        /// Turn selector (`latest` or message id).
        turn_id: String,
        /// Worktree directory (defaults to current working directory).
        #[arg(long)]
        workdir: Option<PathBuf>,
        /// Overwrite files modified after the turn snapshot.
        #[arg(long)]
        force: bool,
    },
}

#[derive(Subcommand)]
pub(crate) enum ConnectAction {
    /// Connect GitHub to the saved hosted org.
    Github {
        /// AgenticOS HTTPS issuer origin. Defaults to the hosted issuer.
        #[arg(long)]
        issuer: Option<String>,
        /// Print the URL and code without opening a browser.
        #[arg(long)]
        no_open: bool,
        /// Seconds to keep polling before giving up (default 600).
        #[arg(long, value_name = "SECS", default_value_t = 600)]
        wait: u64,
    },
}
