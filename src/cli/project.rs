//! CAD-535: `cadence project` — moved verbatim from src/main.rs.

use super::*;
use cadence_agent::issue::cli::{IssueAction, PolicyVisibility, ProjectAction};

/// `cadence project` verbs.
#[derive(Subcommand)]
pub(crate) enum ProjectCmd {
    /// List registered projects. On a selected hosted org this reads the
    /// org's own registry, including projects that exist only as their
    /// tickets' key; `--sort`, `--limit` and `--fields` refuse there.
    #[command(after_long_help = cadence_agent::filter::GRAMMAR)]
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
    /// Create a local project or register a project in a hosted workspace.
    ///
    /// Locally, optionally register a git repo and seed `<pm>/<key>/PROJECT.md`
    /// (goal, staffing, default stages and empty milestones). Idempotent for
    /// the same key and mode; conflicts, an invalid key, unsafe repo paths and
    /// non-Git paths are refused without replacing metadata. The operator or
    /// the master, through the daemon.
    ///
    /// On a selected hosted org this registers an empty project in the
    /// org's own registry: `--name` is required, the repo/PROJECT.md flags
    /// refuse, and only the live human workspace owner is admitted.
    New {
        /// Project key (folder name): 1-32 lowercase letters, digits or
        /// hyphens.
        key: String,
        /// Hosted orgs only: the project's human-readable name, kept
        /// distinct from the key (required remotely; 1-200 bytes). A local
        /// project is named by its key and its PROJECT.md heading.
        #[arg(long)]
        name: Option<String>,
        /// Existing Git checkout to register; its root and origin are recorded.
        #[arg(long)]
        repo: Option<PathBuf>,
        /// Issue id prefix. Local default: the key's first three
        /// letters/digits, uppercased (`reminders` -> REM); local prefixes
        /// are 1-8 uppercase letters/digits starting with a letter. Hosted
        /// default: derived from the key — letters/digits, up to 16,
        /// starting with a letter, else `ISSUE`.
        #[arg(long)]
        prefix: Option<String>,
        /// The goal paragraph for PROJECT.md (requires --repo).
        #[arg(long)]
        goal: Option<String>,
        /// Staffing `<agent>=<sessions>` (repeatable or comma-separated;
        /// requires --repo) [default: pm=1,dev=1,qa=1].
        #[arg(long = "agent")]
        agents: Vec<String>,
        /// The issue this project is created for — the commit's
        /// `Issue:` trailer.
        #[arg(long)]
        issue: Option<String>,
        /// Access policy recorded in the project's first commit. Private is
        /// refused until the isolation gate passes; workspace-visible is the
        /// default and the only visibility this build records.
        ///
        /// No clap default: a hosted create records no policy at all, so
        /// naming the flag there must refuse rather than look like an
        /// omission — including `--visibility workspace-visible`.
        #[arg(long, value_enum)]
        visibility: Option<PolicyVisibility>,
        /// Grant a caller access to a private project
        /// (`users/<handle>` or `operator`); repeatable. Because the policy is
        /// written once at creation, grants cannot be added later by
        /// re-running this verb — use `issue project policy`.
        #[arg(long = "grant")]
        grants: Vec<String>,
        /// Business preset (`general`, `client_delivery`, `marketing`, `design`,
        /// `construction`, `operations`, `software`).
        #[arg(long)]
        preset: Option<String>,
        /// Optional client or account name.
        #[arg(long)]
        client: Option<String>,
        /// Optional target completion date (`YYYY-MM-DD`).
        #[arg(long = "target-date")]
        target_date: Option<String>,
        /// Enable or disable the Project Financials tab (`true` or `false`).
        #[arg(long)]
        financials: Option<bool>,
    },
    /// Update project display metadata (operator-only).
    Edit {
        /// Project key.
        key: String,
        #[arg(long)]
        name: Option<String>,
        #[arg(long)]
        goal: Option<String>,
        #[arg(long)]
        preset: Option<String>,
        #[arg(long)]
        client: Option<String>,
        #[arg(long = "target-date")]
        target_date: Option<String>,
        #[arg(long)]
        financials: Option<bool>,
    },
    /// Inspect a project's preset, stages, curated custom_fields, and milestones.
    Schema {
        /// Project key.
        key: String,
    },
    /// Project Financials: budget lines, variations, quotations, invoices/bills, and vendors.
    Financials {
        /// Project key.
        key: String,
        #[command(subcommand)]
        action: FinancialsCmd,
    },
}

#[derive(Subcommand)]
pub(crate) enum FinancialsCmd {
    /// Show KPI summary, budget lines, variations, quotations, invoices/bills, and vendors.
    Summary,
    /// Upsert a cost-code budget line (operator-only).
    BudgetSet {
        #[arg(long)]
        code: String,
        #[arg(long)]
        category: String,
        #[arg(long = "budget-minor")]
        budget_minor: i64,
        #[arg(long)]
        vendor: Option<String>,
        #[arg(long)]
        currency: Option<String>,
    },
    /// Propose a change-order variation (starts pending).
    VariationPropose {
        #[arg(long)]
        title: String,
        #[arg(long = "cost-code")]
        cost_code: String,
        #[arg(long = "revenue-delta-minor", default_value_t = 0)]
        revenue_delta_minor: i64,
        #[arg(long = "cost-delta-minor", default_value_t = 0)]
        cost_delta_minor: i64,
        #[arg(long)]
        task: Option<String>,
    },
    /// Approve a pending variation (operator-only).
    VariationApprove {
        id: String,
        #[arg(long, default_value = "operator-cli")]
        source: String,
    },
    /// Draft a client or vendor quotation.
    QuoteDraft {
        #[arg(long)]
        direction: String,
        #[arg(long)]
        title: String,
        #[arg(long = "amount-minor")]
        amount_minor: i64,
        #[arg(long)]
        vendor: Option<String>,
        #[arg(long)]
        trade: Option<String>,
        #[arg(long = "cost-code")]
        cost_code: Option<String>,
        #[arg(long)]
        template: Option<String>,
        #[arg(long)]
        note: Option<String>,
    },
    /// Award a vendor quotation (operator-only).
    QuoteAward { id: String },
    /// Advance a client quotation (`draft` -> `sent` -> `accepted`, operator-only).
    QuoteAdvance { id: String },
    /// Submit a vendor bill or milestone invoice line.
    BillSubmit {
        #[arg(long)]
        title: String,
        #[arg(long = "amount-minor")]
        amount_minor: i64,
        #[arg(long, default_value = "vendor_bill")]
        direction: String,
        #[arg(long)]
        vendor: Option<String>,
        #[arg(long = "cost-code")]
        cost_code: Option<String>,
        #[arg(long = "due-date")]
        due_date: Option<String>,
        #[arg(long = "po-match")]
        po_match: bool,
        #[arg(long = "verified-match")]
        verified_match: bool,
        #[arg(long = "flag-note")]
        flag_note: Option<String>,
    },
    /// Approve a matched vendor bill (operator-only).
    BillApprove { id: String },
    /// Stage a draft client invoice in Accounting Sales (operator-only).
    InvoiceDraft { id: String },
    /// Assign a vendor to the project roster (operator-only).
    VendorAdd {
        #[arg(long)]
        name: String,
        #[arg(long)]
        trade: Option<String>,
        #[arg(long)]
        contact: Option<String>,
        #[arg(long = "payment-terms")]
        payment_terms: Option<String>,
    },
}

pub(super) fn run_project(state_dir: &Path, action: ProjectCmd) -> Result<i32> {
    match action {
        ProjectCmd::Ls {
            sort,
            limit,
            fields,
            archived,
            json,
        } => cadence_agent::issue::cli::run(
            &IssueAction::Project {
                action: ProjectAction::Ls {
                    sort,
                    limit,
                    fields,
                    archived,
                    json,
                },
            },
            state_dir,
        ),
        ProjectCmd::Archive { key, confirm } => cadence_agent::issue::cli::run(
            &IssueAction::Project {
                action: ProjectAction::Archive { key, confirm },
            },
            state_dir,
        ),
        ProjectCmd::Restore { key, confirm } => cadence_agent::issue::cli::run(
            &IssueAction::Project {
                action: ProjectAction::Restore { key, confirm },
            },
            state_dir,
        ),
        ProjectCmd::New {
            key,
            name,
            repo,
            prefix,
            goal,
            agents,
            issue,
            visibility,
            grants,
            preset,
            client,
            target_date,
            financials,
        } => {
            if repo
                .as_ref()
                .is_some_and(|repo| repo.as_os_str().is_empty())
            {
                return Err(Error::rejected("--repo path must not be empty"));
            }
            let repo = repo
                .map(|repo| {
                    let repo = cadence_agent::issue::project::expand_home(&repo.to_string_lossy());
                    let repo = if repo.is_absolute() {
                        repo
                    } else {
                        std::env::current_dir()?.join(repo)
                    };
                    repo.canonicalize().map_err(|_| {
                        Error::rejected(format!(
                            "{} is not a git repo with a checkout — it does not exist",
                            repo.display()
                        ))
                    })
                })
                .transpose()?;
            print_json(&client::rpc(
                state_dir,
                "project_new",
                json!({
                    "key": key,
                    "name": name,
                    "repo": repo,
                    "prefix": prefix,
                    "goal": goal,
                    "preset": preset,
                    "client": client,
                    "target_date": target_date,
                    "financials_enabled": financials,
                    "agents": agents,
                    "issue": issue,
                    "visibility": visibility
                        .unwrap_or(PolicyVisibility::WorkspaceVisible).wire(),
                    "grants": grants
                }),
            )?);
            Ok(0)
        }
        ProjectCmd::Edit {
            key,
            name,
            goal,
            preset,
            client,
            target_date,
            financials,
        } => {
            print_json(&client::rpc(
                state_dir,
                "project_patch",
                json!({
                    "key": key,
                    "name": name,
                    "goal": goal,
                    "preset": preset,
                    "client": client,
                    "target_date": target_date,
                    "financials_enabled": financials,
                }),
            )?);
            Ok(0)
        }
        ProjectCmd::Schema { key } => {
            print_json(&client::rpc(
                state_dir,
                "project_schema",
                json!({ "project": key }),
            )?);
            Ok(0)
        }
        ProjectCmd::Financials { key, action } => {
            let (method, params) = match action {
                FinancialsCmd::Summary => ("project_financials_summary", json!({ "project": key })),
                FinancialsCmd::BudgetSet {
                    code,
                    category,
                    budget_minor,
                    vendor,
                    currency,
                } => (
                    "project_budget_upsert",
                    json!({
                        "project": key,
                        "code": code,
                        "category": category,
                        "budget_minor": budget_minor,
                        "vendor_name": vendor,
                        "currency": currency,
                    }),
                ),
                FinancialsCmd::VariationPropose {
                    title,
                    cost_code,
                    revenue_delta_minor,
                    cost_delta_minor,
                    task,
                } => (
                    "project_variation_propose",
                    json!({
                        "project": key,
                        "title": title,
                        "cost_code": cost_code,
                        "revenue_delta_minor": revenue_delta_minor,
                        "cost_delta_minor": cost_delta_minor,
                        "task_id": task,
                    }),
                ),
                FinancialsCmd::VariationApprove { id, source } => (
                    "project_variation_approve",
                    json!({ "project": key, "id": id, "source": source }),
                ),
                FinancialsCmd::QuoteDraft {
                    direction,
                    title,
                    amount_minor,
                    vendor,
                    trade,
                    cost_code,
                    template,
                    note,
                } => (
                    "project_quotation_draft",
                    json!({
                        "project": key,
                        "direction": direction,
                        "title": title,
                        "amount_minor": amount_minor,
                        "vendor_name": vendor,
                        "trade": trade,
                        "cost_code": cost_code,
                        "template_name": template,
                        "note": note,
                    }),
                ),
                FinancialsCmd::QuoteAward { id } => (
                    "project_vendor_quote_award",
                    json!({ "project": key, "id": id }),
                ),
                FinancialsCmd::QuoteAdvance { id } => (
                    "project_client_quote_advance",
                    json!({ "project": key, "id": id }),
                ),
                FinancialsCmd::BillSubmit {
                    title,
                    amount_minor,
                    direction,
                    vendor,
                    cost_code,
                    due_date,
                    po_match,
                    verified_match,
                    flag_note,
                } => (
                    "project_bill_submit",
                    json!({
                        "project": key,
                        "direction": direction,
                        "title": title,
                        "amount_minor": amount_minor,
                        "vendor_name": vendor,
                        "cost_code": cost_code,
                        "due_date": due_date,
                        "po_match": po_match,
                        "verified_match": verified_match,
                        "flag_note": flag_note,
                    }),
                ),
                FinancialsCmd::BillApprove { id } => (
                    "project_vendor_bill_approve",
                    json!({ "project": key, "id": id }),
                ),
                FinancialsCmd::InvoiceDraft { id } => (
                    "project_client_invoice_draft",
                    json!({ "project": key, "id": id }),
                ),
                FinancialsCmd::VendorAdd {
                    name,
                    trade,
                    contact,
                    payment_terms,
                } => (
                    "project_vendor_assign",
                    json!({
                        "project": key,
                        "name": name,
                        "trade": trade,
                        "contact_name": contact,
                        "payment_terms": payment_terms,
                    }),
                ),
            };
            print_json(&client::rpc(state_dir, method, params)?);
            Ok(0)
        }
    }
}

pub(super) fn run(state_dir: PathBuf, action: ProjectCmd) -> Result<i32> {
    run_project(&state_dir, action)
}
