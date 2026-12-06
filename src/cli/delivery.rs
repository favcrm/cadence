//! CAD-535: `cadence delivery` — moved verbatim from src/main.rs.

use super::*;

#[derive(Subcommand)]
pub(crate) enum DeliveryAction {
    /// Every ticket in the loop and where it stands. Value flags
    /// repeat and comma-join and match ANY of their values; different
    /// flags AND.
    #[command(after_long_help = cadence_agent::filter::GRAMMAR)]
    #[command(visible_alias = "list")]
    Ls {
        /// Only this ticket — `delivery ls X-1` is `--issue X-1`.
        issue: Option<String>,
        /// Ticket ids; repeatable — any of them (joins the
        /// positional).
        #[arg(long = "issue", value_delimiter = ',')]
        issues: Vec<String>,
        /// Loop state (working reviewing unstaffed passed enqueued
        /// escalated merged declined closed); repeatable.
        #[arg(long, value_delimiter = ',')]
        state: Vec<String>,
        /// Tracker project key; repeatable.
        #[arg(long, value_delimiter = ',')]
        project: Vec<String>,
        /// Only rows still in the loop (not merged/declined/closed).
        #[arg(long)]
        open: bool,
        /// Sort by issue project state worker reviewer since
        /// dispatched_at; `-KEY` descending [default: dispatched_at].
        #[arg(long, allow_hyphen_values = true)]
        sort: Option<String>,
        /// Keep only the first N rows.
        #[arg(long)]
        limit: Option<usize>,
        /// Keep only these keys in each row (comma-joined).
        #[arg(long, value_delimiter = ',')]
        fields: Vec<String>,
        /// Output is JSON already — accepted for grammar parity.
        #[arg(long)]
        json: bool,
    },
    /// List private job deliveries the proven operator may see. An agent
    /// connection sees nothing. Native daemon read.
    #[command(name = "private-ls")]
    PrivateLs {
        /// Only this ticket.
        #[arg(long)]
        issue: Option<String>,
    },
    /// Publish selected results of one private job delivery to its bound
    /// shared ticket as a board comment. Operator only; the selection is
    /// explicit and every result must belong to that delivery.
    Publish {
        /// Delivery id (`cadence delivery private-ls`).
        delivery: String,
        /// The ticket the delivery is bound to.
        #[arg(long)]
        issue: String,
        /// That ticket's project key.
        #[arg(long)]
        project: String,
        /// Result message id to publish; repeatable, no "all" shorthand.
        #[arg(long = "result", required = true, value_delimiter = ',')]
        results: Vec<String>,
    },
    /// Operator recovery: records whose provenance could not be verified.
    /// Strict local read; never served to a board reader.
    #[command(name = "legacy-ls")]
    LegacyLs {
        /// Only this ticket.
        #[arg(long)]
        issue: Option<String>,
    },
    /// Retry private-ledger recovery from native rows; operator only.
    /// Idempotent, never reruns a task, reports unavailability truthfully.
    #[command(name = "private-reconcile")]
    PrivateReconcile {
        /// Only this job.
        #[arg(long)]
        job: Option<String>,
    },
    /// Reconcile one pending publication attempt (operator only): verify
    /// or write its exact keyed comment, then settle it.
    #[command(name = "publish-reconcile")]
    PublishReconcile {
        /// Private delivery id.
        delivery: String,
        /// The receipt's attempt id.
        #[arg(long)]
        attempt: String,
    },
    /// Read, preview, or apply a hosted project's delivery policy.
    Policy {
        /// Project key.
        project: String,
        /// JSON proposal to preview or apply.
        #[arg(long)]
        file: Option<PathBuf>,
        /// Apply the proposal instead of previewing it.
        #[arg(long, requires = "file")]
        apply: bool,
        /// Revision to replace; omit for the first record.
        #[arg(long, requires = "apply")]
        expected_revision: Option<u64>,
        /// Digest returned by a policy preview.
        #[arg(long, requires = "apply")]
        preview_digest: Option<String>,
    },
    /// Derive delivery requirements from the ticket, current PR and approved policy.
    Requirements {
        /// The ticket id.
        #[arg(long)]
        issue: String,
        /// Full GitHub pull-request URL.
        #[arg(long)]
        pr: String,
        /// Expected full 40-hex PR head.
        #[arg(long)]
        head: String,
        /// Output JSON (the command always returns JSON).
        #[arg(long)]
        json: bool,
    },
    /// Read each open PR in the loop from GitHub (head, CI, diff stats)
    /// and hand it to the daemon; turn auto-merge off where the head
    /// moved past what was reviewed. Operator only. `--watch <secs>`
    /// repeats until interrupted.
    Sync {
        /// Only this ticket.
        issue: Option<String>,
        /// Repeat every N seconds.
        #[arg(long)]
        watch: Option<u64>,
    },
    /// Merge a PASSed ticket: approve the reviewed head and land it —
    /// the daemon's approve-and-land transaction records the approval
    /// object, voids a moved head, and enqueues pinned to it
    /// (CAD-140). Operator only.
    Merge {
        /// The ticket id.
        issue: String,
    },
    /// Export native PASS receipts over the live operator connection.
    /// Output is unsigned transport evidence, not an offline attestation
    /// or a GitHub approval. Does not publish a status or enqueue a PR.
    ReviewEvidence {
        /// JSON object: requests: [{issue, pr, sha}]. Every head must be
        /// full lowercase 40-hex and match a standing native PASS.
        #[arg(long)]
        request_file: PathBuf,
    },
    /// Decline the merge decision (or an escalated review) with a
    /// reason. Operator only.
    Decline {
        /// The ticket id.
        issue: String,
        /// Why.
        #[arg(long)]
        reason: String,
    },
    /// Hosted (CAD-1946): evaluate the server-side merge gate for a PR
    /// without recording an approval or posting a signature. Exits 0 only
    /// when every gate passes.
    Check {
        /// Project key (optional; server resolves or verifies when given).
        #[arg(long)]
        project: Option<String>,
        /// Tracker issue id (optional; verified against the PR when given).
        #[arg(long)]
        issue: Option<String>,
        /// `owner/name` (default: the cwd checkout's github.com origin).
        #[arg(long)]
        repo: Option<String>,
        /// Pull request number.
        #[arg(long)]
        pr: u64,
        /// Full 40-hex head SHA to pin (optional for read-only check).
        #[arg(long)]
        head: Option<String>,
        /// Require fresh Browser QA attestation for UI changes.
        #[arg(long)]
        browser_qa: bool,
    },
    /// Ask the hosted owner route to deliver an exact reviewed target.
    Ship {
        issue: String,
        #[arg(long)]
        target: String,
        #[arg(long, requires = "reason")]
        r#override: bool,
        #[arg(long, requires = "override")]
        reason: Option<String>,
    },
    /// Hosted (CAD-1946): evaluate the merge gate server-side, record an
    /// owner approval + immutable `tenant_delivery_evidence`, sign `v2`
    /// SSHSIG, comment on the PR and enable auto-merge (operator only).
    Enqueue {
        /// Project key (optional; server resolves or verifies when given).
        #[arg(long)]
        project: Option<String>,
        /// Tracker issue id (optional; verified against the PR when given).
        #[arg(long)]
        issue: Option<String>,
        /// `owner/name` (default: the cwd checkout's github.com origin).
        #[arg(long)]
        repo: Option<String>,
        /// Pull request number.
        #[arg(long)]
        pr: u64,
        /// Exact full 40-hex head SHA being approved and enqueued.
        #[arg(long)]
        head: String,
        /// Require fresh Browser QA attestation for UI changes.
        #[arg(long)]
        browser_qa: bool,
        /// Record the owner's merge approval of this exact head, with this
        /// source, in the same call, so no separate `audit approve` is needed
        /// (CAD-2047). Nothing is recorded when any other gate rule fails.
        #[arg(long = "approve", value_name = "SOURCE")]
        approve: Option<String>,
    },
    /// Hosted (CAD-3060): create an exact-head operator approval request (`apr_*`)
    /// after verifying checks and non-revise reviews pass. Does not approve or
    /// enqueue on its own; returns the URL and `cadence approve <short_code>`
    /// for the workspace owner.
    #[command(name = "request-enqueue")]
    RequestEnqueue {
        /// Project key.
        #[arg(long)]
        project: String,
        /// Tracker issue id (for example CAD-3060).
        #[arg(long)]
        issue: String,
        /// `owner/name` (default: the cwd checkout's github.com origin).
        #[arg(long)]
        repo: Option<String>,
        /// Pull request number.
        #[arg(long)]
        pr: u64,
        /// Exact full 40-hex head SHA.
        #[arg(long)]
        head: String,
        /// Also include `accept-revise` in the requested operator actions.
        #[arg(long = "accept-revise")]
        accept_revise: bool,
        /// Request `enqueue` only (when the exact head is already approved).
        #[arg(long = "no-approve")]
        no_approve: bool,
        /// Short human-facing summary shown on the board and CLI prompt.
        #[arg(long)]
        summary: Option<String>,
        /// Poll until the owner approves, rejects, or supersedes the request.
        #[arg(long)]
        wait: bool,
        /// Maximum seconds to wait when `--wait` is set [default: 600].
        #[arg(long, default_value_t = 600)]
        timeout: u64,
        /// Output JSON rather than human-readable summary lines.
        #[arg(long)]
        json: bool,
    },
}

pub(super) fn run_delivery(state_dir: &Path, action: DeliveryAction) -> Result<i32> {
    use cadence_agent::delivery;
    let result = match action {
        DeliveryAction::Ls {
            issue,
            issues,
            state,
            project,
            open,
            sort,
            limit,
            fields,
            json: _,
        } => {
            let mut all = issues.clone();
            if let Some(one) = &issue {
                all.push(one.clone());
            }
            // The grammar: an unknown --project is an error naming the
            // valid set, never an empty page. The daemon re-checks.
            if !project.is_empty() {
                let pm = cadence_agent::issue::Pm::open_default()?;
                let keys: Vec<String> = cadence_agent::issue::project::list(&pm.dir)?
                    .into_iter()
                    .map(|p| p.key)
                    .collect();
                for want in &project {
                    if !keys.iter().any(|k| k == want) {
                        return Err(Error::rejected(format!(
                            "Unknown --project '{want}' — known: {}",
                            keys.join(" ")
                        )));
                    }
                }
            }
            let mut out = client::rpc(
                state_dir,
                "delivery_list",
                json!({"issues": all, "states": state, "projects": project,
                       "open": open}),
            )?;
            shape_rows(
                &mut out,
                "records",
                sort.as_deref(),
                &[
                    ("issue", "issue"),
                    ("project", "project"),
                    ("state", "state"),
                    ("worker", "worker"),
                    ("reviewer", "reviewer"),
                    ("since", "since"),
                    ("dispatched_at", "dispatched_at"),
                ],
                "issue",
                limit,
                &fields,
            )?;
            out
        }
        DeliveryAction::PrivateLs { issue } => {
            client::rpc(state_dir, "delivery_private_list", json!({"issue": issue}))?
        }
        DeliveryAction::Publish {
            delivery,
            issue,
            project,
            results,
        } => client::rpc(
            state_dir,
            "delivery_publish",
            json!({
                "delivery": delivery,
                "issue": issue,
                "project": project,
                "results": results,
            }),
        )?,
        DeliveryAction::LegacyLs { issue } => {
            client::rpc(state_dir, "delivery_legacy_list", json!({"issue": issue}))?
        }
        DeliveryAction::PrivateReconcile { job } => {
            client::rpc(state_dir, "delivery_private_reconcile", json!({"job": job}))?
        }
        DeliveryAction::PublishReconcile { delivery, attempt } => client::rpc(
            state_dir,
            "delivery_publish_reconcile",
            json!({"delivery": delivery, "attempt": attempt}),
        )?,
        DeliveryAction::Requirements {
            issue,
            pr,
            head,
            json: _,
        } => client::rpc(
            state_dir,
            "delivery_requirements",
            json!({"issue": issue, "pr": pr, "head": head}),
        )?,
        DeliveryAction::Sync { issue, watch } => match watch {
            None => delivery::sync(state_dir, issue.as_deref(), delivery::GH)?,
            Some(secs) => loop {
                match delivery::sync(state_dir, issue.as_deref(), delivery::GH) {
                    Ok(v) => {
                        println!("{v}");
                        if cadence_agent::output::stdout_closed() {
                            return Ok(0);
                        }
                    }
                    Err(e) => {
                        if cadence_agent::output::stdout_closed() {
                            return Err(e);
                        }
                        eprintln!("delivery sync: {e}");
                    }
                }
                std::thread::sleep(std::time::Duration::from_secs(secs.max(5)));
            },
        },
        // CAD-140: the merge is the daemon's approve-and-land
        // transaction — the CLI names the reviewed head it approves
        // (from `authorize`, the standing PASS) and the daemon voids
        // a moved one. Neither the CLI nor the board shells `gh`.
        DeliveryAction::Merge { issue } => {
            let auth = client::rpc(
                state_dir,
                "delivery_merge",
                json!({"issue": issue, "phase": "authorize"}),
            )?;
            let sha = auth["sha"].as_str().unwrap_or_default().to_string();
            client::rpc(
                state_dir,
                "delivery_approve",
                json!({"issue": issue, "sha": sha}),
            )?
        }
        DeliveryAction::ReviewEvidence { request_file } => {
            let request: serde_json::Value = serde_json::from_slice(&std::fs::read(request_file)?)
                .map_err(|e| Error::rejected(format!("invalid evidence request JSON: {e}")))?;
            client::rpc(state_dir, "delivery_review_evidence", request)?
        }
        DeliveryAction::Decline { issue, reason } => client::rpc(
            state_dir,
            "delivery_decline",
            json!({"issue": issue, "reason": reason}),
        )?,
        DeliveryAction::Policy { .. } => {
            return Err(Error::rejected(
                "delivery policy is hosted-only: select a hosted org with `--org <org>`; nothing was sent",
            ));
        }
        DeliveryAction::Ship { .. } => {
            return Err(Error::rejected(
                "delivery ship is hosted-only: select a hosted org with `--org <org>`; nothing was sent",
            ));
        }
        DeliveryAction::Check { .. } => {
            return Err(Error::rejected(
                "delivery check is hosted-only: select a hosted org with `--org <org>`, \
                 or run `scripts/enqueue-reviewed --dry-run` in local mode",
            ));
        }
        DeliveryAction::Enqueue { .. } => {
            return Err(Error::rejected(
                "delivery enqueue is hosted-only: select a hosted org with `--org <org>`, \
                 or run `scripts/enqueue-reviewed` in local mode",
            ));
        }
        DeliveryAction::RequestEnqueue { .. } => {
            return Err(Error::rejected(
                "delivery request-enqueue is hosted-only: select a hosted org with `--org <org>`; nothing was sent",
            ));
        }
    };
    print_json(&result);
    Ok(0)
}

pub(super) fn run(state_dir: PathBuf, action: DeliveryAction) -> Result<i32> {
    run_delivery(&state_dir, action)
}
