//! Subcommand action enums, policy validation, and deliverable runner for the issue CLI.

use std::path::Path;

use clap::Subcommand;
use serde_json::json;

use crate::error::{Error, Result};
use crate::issue::{model, sprint, write};

use super::{open_pm, print_json};

#[derive(Subcommand)]
pub enum SprintAction {
    /// Close a batch: report each tagged item (done / in-flight /
    /// untouched / blocked stragglers), strip the tag from finished
    /// work, and move every survivor — `--next <tag>` re-tags them
    /// into the next batch, `--drop` returns them to plain status.
    Close {
        /// The pick-batch tag being closed (e.g. sprint-2026w40).
        tag: String,
        /// Re-tag every survivor to this tag in the same commit.
        #[arg(long, value_name = "TAG", conflicts_with = "drop")]
        next: Option<String>,
        /// Drop the tag from survivors — they keep their status.
        #[arg(long)]
        drop: bool,
        /// Report without writing.
        #[arg(long)]
        dry_run: bool,
    },
    /// Open a batch: tag the first `--cap` computed-ready leaves in
    /// priority order; blocked items are skipped and named.
    Open {
        /// The pick-batch tag to populate.
        tag: String,
        /// Batch size cap [default: 10].
        #[arg(long, default_value_t = sprint::DEFAULT_CAP)]
        cap: usize,
        /// Report without writing.
        #[arg(long)]
        dry_run: bool,
    },
}

#[derive(Subcommand)]
pub enum ProjectAction {
    /// Register a project.
    Add {
        /// Project key (folder name), e.g. `cadence`.
        key: String,
        /// Issue id prefix, e.g. `CAD`.
        #[arg(long)]
        prefix: String,
        /// A repo path belonging to the project (repeatable); its
        /// origin remote is recorded for cwd resolution.
        #[arg(long = "repo")]
        repos: Vec<String>,
        /// A component label (repeatable).
        #[arg(long = "component")]
        components: Vec<String>,
        /// A declared tag (repeatable) — with any declared, issues may
        /// only carry tags from the list.
        #[arg(long = "tag")]
        tags: Vec<String>,
        /// Default owner applied by `issue new`.
        #[arg(long)]
        owner: Option<String>,
    },
    /// List registered projects. On a selected hosted org this reads the
    /// org's own registry, including projects that exist only as their
    /// tickets' key; `--sort`, `--limit` and `--fields` refuse there.
    #[command(after_long_help = crate::filter::GRAMMAR)]
    #[command(visible_alias = "list")]
    Ls {
        /// Sort by key prefix default_owner; `-KEY` descending.
        #[arg(long, allow_hyphen_values = true)]
        sort: Option<String>,
        /// Keep only the first N rows.
        #[arg(long)]
        limit: Option<usize>,
        /// Keep only these keys in each row (comma-joined).
        #[arg(long, value_delimiter = ',')]
        fields: Vec<String>,
        /// Show archived projects instead of active ones.
        #[arg(long)]
        archived: bool,
        /// Output is JSON already — accepted for grammar parity.
        #[arg(long)]
        json: bool,
    },
    /// Archive a project locally (hides from active listings and refuses writes).
    Archive {
        /// Project key.
        key: String,
        /// Exact project key confirmation (`--confirm <key>`).
        #[arg(long)]
        confirm: Option<String>,
    },
    /// Restore an archived project locally without restarting prior jobs.
    #[command(visible_alias = "unarchive")]
    Restore {
        /// Project key.
        key: String,
        /// Optional confirmation (`--confirm <key>`).
        #[arg(long)]
        confirm: Option<String>,
    },
    /// Approve the project's PROJECT.md gate keys (`stages`,
    /// `operator_stages`) and its `delivery:` policy as they are now —
    /// operator only, through the daemon. Until approved (and after
    /// any later edit), the default stages and operator stages apply;
    /// a custom `delivery:` policy likewise applies only while it
    /// matches this approval.
    ApproveWork {
        /// Project key.
        key: String,
    },
    /// Update a registered repository remote after a GitHub transfer or
    /// rename. Run this after the GitHub transfer; old-slug PR URLs then
    /// stop matching. `--from` is the current recorded remote and `--to`
    /// is the new `host/owner/repo` (a git URL is fine). Local tracker
    /// write, same caller model as `project add`.
    SetRemote {
        /// Project key.
        key: String,
        /// Current recorded remote (`host/owner/repo` or a git URL).
        #[arg(long)]
        from: String,
        /// New remote (`host/owner/repo` or a git URL).
        #[arg(long)]
        to: String,
    },
    /// Read or update a project's access policy: visibility and the callers
    /// it admits.
    ///
    /// Running without `--visibility` reads the current recorded policy without
    /// modifying anything. Passing `--visibility` replaces the recorded policy
    /// (`--grant` is the full member list and replaces whatever was recorded;
    /// omitting `--grant` with `--visibility private` requires `--clear-grants`).
    Policy {
        /// Project key.
        key: String,
        /// Visibility to record; omit to read the current policy without mutating.
        #[arg(long, value_enum)]
        visibility: Option<PolicyVisibility>,
        /// Grant a caller access (`users/<handle>`, `agents/<profile_id>`, or `operator`);
        /// repeatable (replaces recorded grants when `--visibility` is given).
        #[arg(long = "grant")]
        grants: Vec<String>,
        /// Confirm clearing all grants when setting `--visibility private` with no `--grant`.
        #[arg(long = "clear-grants")]
        clear_grants: bool,
        /// Output is JSON already — accepted for grammar parity.
        #[arg(long)]
        json: bool,
    },
    /// Inspect, preview, or record a hosted project's repositories and
    /// delivery policy. Writing requires a live workspace owner.
    Delivery {
        /// Project key.
        key: String,
        /// A GitHub repo of the project, `owner/name` (repeatable).
        #[arg(long = "repo", required_unless_present = "show")]
        repos: Vec<String>,
        /// A file holding the project's `delivery:` section: its YAML
        /// value, the section under its own top-level `delivery:` key, or a
        /// `---` frontmatter block holding that key. Comments, blank lines,
        /// a BOM and CRLF line endings are accepted;
        /// the file is checked with the native parser before anything is
        /// sent. Omitted: no section, so the default policy applies.
        #[arg(long)]
        delivery_file: Option<std::path::PathBuf>,
        /// Read the recorded policy without changing it.
        #[arg(long, conflicts_with_all = ["repos", "delivery_file", "preview", "expect_rev", "preview_digest"])]
        show: bool,
        /// Validate a proposed replacement without saving it.
        #[arg(long, conflicts_with_all = ["show", "expect_rev", "preview_digest"])]
        preview: bool,
        /// Apply against the revision returned by preview. Use 0 for no record.
        #[arg(long, requires = "preview_digest")]
        expect_rev: Option<u64>,
        /// Apply only the exact proposal returned by preview.
        #[arg(long, requires = "expect_rev")]
        preview_digest: Option<String>,
    },
    /// A project's timeline on a hosted org (CAD-2240): ticket changes,
    /// comments, role messages and reviews, newest first. Hosted only; a
    /// native board records no such timeline.
    Timeline {
        /// Project key.
        key: String,
        /// Only entries at or after this time (30m, 24h, 7d, YYYY-MM-DD,
        /// epoch).
        #[arg(long)]
        since: Option<String>,
        /// Only these kinds (created status owner claim comment message
        /// review); comma-separated or repeated.
        #[arg(long = "kind", value_delimiter = ',')]
        kinds: Vec<String>,
        /// Only role messages still open (not yet read by the addressed role).
        #[arg(long)]
        open: bool,
        /// Entries per page, 1 to 100 (default 50).
        #[arg(long)]
        limit: Option<u32>,
        /// The `next_before` cursor of the previous page.
        #[arg(long)]
        before: Option<String>,
        /// Output is JSON already — accepted for grammar parity.
        #[arg(long)]
        json: bool,
    },
}

/// `--visibility` for `project policy`: the recorded vocabulary, before it
/// is mapped to the project policy type.
#[derive(Clone, Copy, Debug, PartialEq, Eq, clap::ValueEnum)]
pub enum PolicyVisibility {
    WorkspaceVisible,
    Private,
}

impl PolicyVisibility {
    #[doc(hidden)]
    pub fn recorded(self) -> crate::issue::project::Visibility {
        match self {
            Self::WorkspaceVisible => crate::issue::project::Visibility::WorkspaceVisible,
            Self::Private => crate::issue::project::Visibility::Private,
        }
    }

    /// The spelling on the wire and in `project.yaml`, so the CLI flag, the
    /// daemon payload and the recorded enum cannot drift apart. `pub` because
    /// the `cadence` binary builds the `project new` payload from it.
    pub fn wire(self) -> &'static str {
        match self {
            Self::WorkspaceVisible => "workspace-visible",
            Self::Private => "private",
        }
    }

    /// Parse the wire spelling. `None` for anything else — the daemon then
    /// refuses rather than guessing a visibility.
    #[doc(hidden)]
    pub fn from_wire(raw: &str) -> Option<Self> {
        match raw {
            "workspace-visible" => Some(Self::WorkspaceVisible),
            "private" => Some(Self::Private),
            _ => None,
        }
    }
}

/// Validate `issue project policy` key and flags cleanly before either local
/// execution (`open_pm`) or remote RPC encoding (CAD-2650).
///
/// Returns `Ok(None)` when bare `issue project policy <KEY>` should perform a
/// read-only lookup, `Ok(Some(visibility))` for a guarded write, and
/// `Err(...)` for malformed keys, blank grants, or partial/ambiguous write flags.
pub fn resolve_project_policy_request(
    key: &str,
    visibility: Option<PolicyVisibility>,
    grants: &[String],
    clear_grants: bool,
) -> Result<Option<PolicyVisibility>> {
    model::check_key(key)?;
    match visibility {
        None => {
            if !grants.is_empty() || clear_grants {
                return Err(Error::usage(
                    "modifying a project's policy requires `--visibility <workspace-visible|private>`; \
                     bare `cadence issue project policy <KEY>` is read-only",
                ));
            }
            Ok(None)
        }
        Some(vis) => {
            if grants.iter().any(|grant| grant.trim().is_empty()) {
                return Err(Error::usage(
                    "`--grant` values must be non-empty (`users/<handle>`, `agents/<profile_id>`, or `operator`)",
                ));
            }
            if !grants.is_empty() && clear_grants {
                return Err(Error::usage(
                    "`--grant` and `--clear-grants` cannot be combined",
                ));
            }
            if vis != PolicyVisibility::Private && clear_grants {
                return Err(Error::usage(
                    "`--clear-grants` applies only when setting `--visibility private`",
                ));
            }
            if vis == PolicyVisibility::Private && grants.is_empty() && !clear_grants {
                return Err(Error::usage(
                    "setting `--visibility private` with no `--grant` clears all existing grants; \
                     pass `--grant <caller>` or confirm with `--clear-grants`",
                ));
            }
            Ok(Some(vis))
        }
    }
}

#[derive(Subcommand)]
pub enum DeliverableAction {
    /// Submit a deliverable version (agent or operator; moves task to `review`).
    Submit {
        #[arg(long)]
        summary: String,
        #[arg(long)]
        artifact: Option<String>,
    },
    /// Show the current deliverable record on a task.
    Show,
    /// Approve a specific deliverable version (operator-only).
    Approve {
        #[arg(long)]
        version: u32,
        #[arg(long, default_value = "operator-cli")]
        source: String,
        #[arg(long)]
        note: Option<String>,
    },
    /// Request changes on a specific deliverable version (operator-only).
    RequestChanges {
        #[arg(long)]
        version: u32,
        #[arg(long)]
        note: String,
        #[arg(long, default_value = "operator-cli")]
        source: String,
    },
}

pub(super) fn run_deliverable(
    id: &str,
    action: &DeliverableAction,
    state_dir: &Path,
) -> Result<i32> {
    match action {
        DeliverableAction::Show => {
            let pm = open_pm()?;
            let (_, dir) = write::issue_dir(&pm, id)?;
            let (front, _) = write::load_front(&dir)?;
            print_json(&json!({
                "id": front.id,
                "status": front.status,
                "deliverable": front.deliverable,
            }));
            Ok(0)
        }
        DeliverableAction::Submit { summary, artifact } => {
            let out = crate::client::rpc(
                state_dir,
                "issue_deliverable_submit",
                json!({ "id": id, "summary": summary, "artifact": artifact }),
            )?;
            print_json(&out);
            Ok(0)
        }
        DeliverableAction::Approve {
            version,
            source,
            note,
        } => {
            let out = crate::client::rpc(
                state_dir,
                "issue_deliverable_decide",
                json!({
                    "id": id,
                    "decision": "approved",
                    "version": version,
                    "source": source,
                    "note": note,
                }),
            )?;
            print_json(&out);
            Ok(0)
        }
        DeliverableAction::RequestChanges {
            version,
            note,
            source,
        } => {
            let out = crate::client::rpc(
                state_dir,
                "issue_deliverable_decide",
                json!({
                    "id": id,
                    "decision": "changes_requested",
                    "version": version,
                    "source": source,
                    "note": note,
                }),
            )?;
            print_json(&out);
            Ok(0)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::{run, IssueAction};
    use super::{resolve_project_policy_request, PolicyVisibility, ProjectAction};

    /// CAD-1950: one spelling crosses the CLI/daemon boundary. The flag's
    /// wire form and the daemon's parser are the same pair, so a change to
    /// either that the other does not learn is a test failure, not a private
    /// project silently created workspace-visible.
    #[test]
    fn the_visibility_wire_spelling_round_trips() {
        for option in [
            PolicyVisibility::WorkspaceVisible,
            PolicyVisibility::Private,
        ] {
            assert_eq!(
                PolicyVisibility::from_wire(option.wire()),
                Some(option),
                "{}",
                option.wire()
            );
        }
        assert_eq!(
            PolicyVisibility::WorkspaceVisible.wire(),
            "workspace-visible"
        );
        // Anything else is unknown, never a default.
        for raw in ["", "workspace_visible", "Private", "public", "secret"] {
            assert_eq!(PolicyVisibility::from_wire(raw), None, "{raw:?}");
        }
    }

    #[test]
    fn project_policy_request_defaults_to_read_and_guards_writes() {
        assert_eq!(
            resolve_project_policy_request("atlas", None, &[], false).unwrap(),
            None
        );
        assert!(resolve_project_policy_request("../escape", None, &[], false).is_err());
        assert!(resolve_project_policy_request("ATLAS", None, &[], false).is_err());
        assert!(
            resolve_project_policy_request("atlas", None, &["users/alex".into()], false).is_err()
        );
        assert!(resolve_project_policy_request("atlas", None, &[], true).is_err());
        assert!(
            resolve_project_policy_request("atlas", None, &["users/alex".into()], true).is_err()
        );
        assert!(resolve_project_policy_request(
            "atlas",
            Some(PolicyVisibility::Private),
            &[],
            false
        )
        .is_err());
        assert!(resolve_project_policy_request(
            "atlas",
            Some(PolicyVisibility::Private),
            &["".into()],
            false
        )
        .is_err());
        assert!(resolve_project_policy_request(
            "atlas",
            Some(PolicyVisibility::Private),
            &["   ".into()],
            false
        )
        .is_err());
        assert!(resolve_project_policy_request(
            "atlas",
            Some(PolicyVisibility::Private),
            &["operator".into()],
            true
        )
        .is_err());
        assert!(resolve_project_policy_request(
            "atlas",
            Some(PolicyVisibility::WorkspaceVisible),
            &[],
            true
        )
        .is_err());
        assert!(resolve_project_policy_request(
            "atlas",
            Some(PolicyVisibility::WorkspaceVisible),
            &["users/alex".into()],
            true
        )
        .is_err());
        assert_eq!(
            resolve_project_policy_request("atlas", Some(PolicyVisibility::Private), &[], true)
                .unwrap(),
            Some(PolicyVisibility::Private)
        );
        assert_eq!(
            resolve_project_policy_request(
                "atlas",
                Some(PolicyVisibility::Private),
                &["agents/ap_11111111-1111-4111-8111-111111111111".into()],
                false
            )
            .unwrap(),
            Some(PolicyVisibility::Private)
        );
        assert_eq!(
            resolve_project_policy_request(
                "atlas",
                Some(PolicyVisibility::WorkspaceVisible),
                &[],
                false
            )
            .unwrap(),
            Some(PolicyVisibility::WorkspaceVisible)
        );

        // Local CLI runner rejects invalid flags/keys before calling `open_pm()`.
        let err = run(
            &IssueAction::Project {
                action: ProjectAction::Policy {
                    key: "atlas".into(),
                    visibility: Some(PolicyVisibility::WorkspaceVisible),
                    grants: Vec::new(),
                    clear_grants: true,
                    json: false,
                },
            },
            std::path::Path::new("/nonexistent-state-dir"),
        )
        .unwrap_err();
        assert_eq!(err.kind(), "usage");
        assert!(err.to_string().contains("--clear-grants"), "{err}");
    }
}
