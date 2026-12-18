import type * as Api from "./generated/board-api";

export type StatusSource = "file" | "notes" | "rollup" | "job";

/** One bound agent on an issue card/drawer — from the job binding,
 *  never a text scan. Generated from the daemon's Rust type. */
export type CardAgent = Api.CardAgent;

export type Ref = Api.Ref;

/** CAD-1817: the canonical avatar catalog slug — the daemon's closed union,
 *  matching `AVATAR_LOOKS` in `features/agents/AgentAvatar.tsx`. */
export type AvatarLook = Api.AvatarLook;

/** CAD-1817: the workspace coordinator's committed identity projection. */
export type MasterIdentity = Api.MasterIdentity;

export interface PendingApprovalSummary {
  id: string;
  short_code: string;
  repo: string;
  pr: number;
  head: string;
  summary: string;
  created_at: number;
  expires_at?: number;
}

/** A board card (`GET /api/issues` row): the core card, its work block and
 *  the bound-agent strip. Generated from the daemon's Rust type, with additive
 *  hosted pending approval summary. */
export type IssueCard = Api.IssueListItem & {
  pending_approval?: PendingApprovalSummary | null;
};

/** CAD-405 epic health. `stalled` is time in stage, not child activity. */
export type HealthState = "on_track" | "at_risk" | "stalled";

/** One reason an epic or milestone is not on track, with its next action. */
export type HealthReason = Api.HealthReason;
export type WorkProgress = Api.WorkProgress;
/** One move `epic_stage` accepts from the epic's current stage. */
export type StageMove = Api.StageMove;
export type WorkStage = Api.WorkStage;
/** The `work` block on `/api/issues` cards and `/api/issues/:id`. */
export type WorkBlock = Api.WorkBlock;

/** `GET /api/milestones` — one (project, milestone) roll-up. */
export interface MilestoneRow {
  config_error?: string | null;
  project: string;
  id: string;
  title: string | null;
  exit: string | null;
  configured: boolean;
  description?: string | null;
  owner?: string | null;
  start_date?: string | null;
  target_date?: string | null;
  status?: "planned" | "active" | "achieved" | "cancelled" | null;
  completed_date?: string | null;
  evidence?: string[];
  depends_on?: string[];
  schedule?: { state: "unscheduled" | "upcoming" | "due_today" | "overdue" | "achieved" | "cancelled"; days_remaining: number | null };
  progress: WorkProgress;
  health: { state: HealthState; reasons: HealthReason[] };
  epics: {
    id: string;
    title: string;
    owner?: string | null;
    stage: string | null;
    progress: number | null;
    health: HealthState;
    task_count?: number;
  }[];
  issues: {
    id: string;
    title: string;
    type: string;
    status: string;
    size?: string | null;
    owner?: string | null;
    blocked: boolean;
  }[];
  /** All scoped tasks; `issues` is the legacy list of tasks without an epic. */
  tasks?: {
    id: string;
    title: string;
    type: string;
    status: string;
    size?: string | null;
    owner?: string | null;
    parent?: string | null;
    blocked: boolean;
  }[];
}

export interface LinkRef {
  id: string;
  title?: string;
  status?: string;
  status_source?: StatusSource;
  missing: boolean;
}

/** CAD-2195 / CAD-2253: one project-scoped approval head on `GET /api/issues/:id`. */
export interface IssueApprovalHead {
  head_sha: string;
  repo: string;
  pr: number;
  state: "in-force" | "missing" | "unavailable";
  approval_id?: string;
  source?: string;
  action?: string;
  recorded_at?: string;
  reason?: string;
}

/** Hosted issue approval projection (`hosted-cadence-issue-approvals.v1`). */
export interface IssueApprovals {
  version: string;
  scope: string;
  available: boolean;
  reason: string | null;
  complete: boolean;
  heads: IssueApprovalHead[];
  heads_truncated?: boolean;
}

/** One participant-visible hosted assignment row on `GET /api/issues/:id`. */
export interface IssueAssignmentRow {
  assignment_id?: string;
  issue_id?: string;
  action?: "dispatch" | "start" | "resume";
  generation?: number;
  target?: string | null;
  client_agent_id?: string | null;
  reported_head_sha?: string | null;
  state: string;
  text?: string | null;
  text_truncated?: boolean;
  deliverable?: { type: "artifact" | "link"; ref: string; title?: string | null } | null;
  deliverable_check?: { found: boolean | null; reason: string | null };
  target_agent_id?: string;
  spawn?: HostedLocalDispatchSpawnSpec;
  resume?: HostedLocalDispatchResumeSpec;
  created_at?: string | null;
  updated_at?: string | null;
}

/** Hosted participant-scoped assignment projection on `GET /api/issues/:id`. */
export interface IssueLocalAssignment {
  version?: string;
  source?: string;
  scope?: string;
  available: boolean;
  reason: string | null;
  observed_at?: string;
  truncated?: boolean;
  complete?: boolean;
  assignments: IssueAssignmentRow[];
}

/** Hosted agent run summary on `GET /api/issues/:id`. */
export interface IssueAgentRun {
  agent?: string | null;
  agent_name?: string | null;
  state?: string | null;
  result_comment_id?: string;
}

export interface ActivityItem {
  at: string;
  kind: "note" | "comment" | "commit";
  note_kind?: string;
  title?: string;
  name?: string;
  author?: string;
  body?: string;
  commit?: string;
  subject?: string;
}

/** A code commit that names this issue — an `Issue: <ID>` trailer or
 *  a whole-word `(ID)` in the subject, found in a project repo. */
export interface IssueCommit {
  repo: string;
  sha: string;
  at: string;
  author: string;
  subject: string;
  /** Reachable from the repo's default branch; `null` when unknown. */
  on_default?: boolean | null;
}

/** `GET /api/issues/<id>/history` — one parsed git-log entry. */
export interface IssueHistoryEntry {
  sha: string;
  at: string;
  by: string;
  kind:
    | "created"
    | "set"
    | "link"
    | "unlink"
    | "ref"
    | "comment"
    | "attach"
    | "tag"
    | "stage"
    | "plan"
    | "other";
  summary: string;
  fields?: Record<string, string | null>;
  /** `stage` entries (CAD-432): the move and its note. */
  from?: string;
  to?: string;
  note?: string | null;
}

export type OwnerSource = "task" | "project" | "project_type";

export type TicketSubTask = {
  id: string;
  title: string;
  profile_id?: string | null;
  depends_on?: string[];
  status: "todo" | "doing" | "done" | "blocked";
  output_ref?: string | null;
};

/** `GET /api/issues/<id>`: the issue-detail contract. Unlike a board card it
 *  has no `counts`; its comments are the recorded `comments` rows. */
export interface IssueDetail extends Omit<IssueCard, "counts"> {
  frontmatter: Record<string, unknown>;
  body: string;
  path: string;
  links: {
    parent?: LinkRef;
    children: LinkRef[];
    blocked_by: LinkRef[];
    blocks: LinkRef[];
    relates: LinkRef[];
    duplicate_of?: LinkRef;
    duplicates: LinkRef[];
  };
  comments: { id?: string; name: string; author: string; at: string; kind?: string; body: string }[];
  notes_chain: { name: string; kind: string; at: string; title: string }[];
  artifacts: { name: string; size: number }[];
  activity: ActivityItem[];
  commits?: IssueCommit[];
  commits_skipped?: { repo: string; reason: string }[];
  /** CAD-359/360: plan state, tickets and progress — null unless a plan epic. */
  plan?: PlanBlock | null;
  /** CAD-341 task reports on the ticket (questions carry `open`). */
  reports?: TaskReport[];
  /** Hosted project-scoped approval heads (`hosted-cadence-issue-approvals.v1`). */
  approvals?: IssueApprovals | null;
  /** Hosted participant-scoped assignment read. */
  local_assignment?: IssueLocalAssignment | null;
  /** Hosted agent-run state when an agent run was dispatched on the ticket. */
  agent_run?: IssueAgentRun | null;
  /** CAD-3029: provenance of resolved owner (`task` | `project` | `project_type`). */
  owner_source?: OwnerSource | null;
  /** CAD-3029: additional reviewer profile IDs (`ap_*`). */
  extra_reviewers?: string[];
  /** CAD-3031: embedded sub-tasks on a deliverable ticket. */
  sub_tasks?: TicketSubTask[];
}

/** One ticket of a plan, with its derived status. */
export interface PlanTicket {
  id: string;
  title: string;
  status: string;
  size?: string | null;
  weight?: number;
  owner?: string | null;
  blocked_by?: string[];
  /** Number of acceptance criteria. */
  acceptance?: number;
}

/** The `plan` block of a plan epic's detail. */
export interface PlanBlock {
  state: string;
  proposed_by?: string;
  proposed_at?: string;
  decided_by?: string | null;
  decided_at?: string | null;
  reason?: string | null;
  tickets: PlanTicket[];
  progress?: {
    done_weight: number;
    total_weight: number;
    ratio: number;
    counts?: Record<string, number>;
  };
}

/** One task report row (`reports` on an issue detail). */
export interface TaskReport {
  name: string;
  kind?: string;
  agent?: string;
  at?: string | null;
  options?: string[];
  impact?: string | null;
  answers?: string | null;
  body?: string;
  open?: boolean;
  error?: string;
  /** Reviewed head and verdict, emitted for daemon-filed reviews. */
  sha?: string | null;
  verdict?: string | null;
  /** Pull request recorded by a completion report. */
  pr?: string | null;
}

export interface Project {
  key: string;
  name?: string | null;
  prefix: string;
  goal?: string | null;
  preset?: string | null;
  client?: string | null;
  target_date?: string | null;
  financials_enabled?: boolean | null;
  components: string[];
  /** Declared tag vocabulary — empty accepts any well-formed tag. */
  tags?: string[];
  default_owner?: string;
  repos: { path?: string; remote?: string }[];
  issues: number;
  archived?: boolean;
  archived_at?: string | null;
  archived_by?: string | null;
}

export type ProjectPreset =
  | "general"
  | "client_delivery"
  | "marketing"
  | "design"
  | "construction"
  | "software"
  | "operations";

export interface ProjectBudgetLine {
  id: string;
  code: string;
  category: string;
  vendor_name: string;
  currency: string;
  budget_minor: number;
  approved_variation_cost_minor?: number;
  revised_budget_minor?: number;
  committed_minor: number;
  actual_minor: number;
  forecast_cost_minor?: number;
}

export interface ProjectVariation {
  id: string;
  title: string;
  cost_code: string;
  revenue_delta_minor: number;
  cost_delta_minor: number;
  status: "pending" | "approved" | "rejected";
  task_id?: string | null;
  wiki_path?: string | null;
  artifact_id?: string | null;
  approved_by?: string | null;
  approved_at?: string | null;
}

export interface ProjectQuotation {
  id: string;
  direction: "client_quote" | "vendor_quote";
  title: string;
  vendor_name: string;
  trade: string;
  cost_code: string;
  template_name: string;
  amount_minor: number;
  status: string;
  note: string;
  task_id?: string | null;
  wiki_path?: string | null;
  artifact_id?: string | null;
}

export interface ProjectInvoiceBill {
  id: string;
  direction: "client_invoice" | "vendor_bill";
  title: string;
  vendor_name: string;
  cost_code: string;
  milestone_id?: string | null;
  amount_minor: number;
  due_date: string;
  status: string;
  po_match: boolean;
  verified_match: boolean;
  flag_note: string;
  accounting_doc_ref?: string | null;
  task_id?: string | null;
  wiki_path?: string | null;
  artifact_id?: string | null;
}

export interface ProjectVendor {
  id: string;
  name: string;
  trade: string;
  contact_name: string;
  payment_terms: string;
  accounting_contact_ref: string;
  committed_minor: number;
  paid_minor: number;
}

export interface ProjectShareLink {
  id: string;
  task_id: string;
  kind: "client_signoff" | "vendor_upload";
  version: number;
  status: "active" | "revoked";
  created_by: string;
  created_at: string;
}

export interface ProjectFinancialsSummary {
  project: string;
  currency: string;
  kpis: {
    contract_minor: number;
    budget_minor: number;
    committed_minor: number;
    actual_minor: number;
    billed_minor: number;
    collected_minor?: number;
    paid_minor?: number;
    forecast_margin_pct: number;
    pending_variations: number;
    pending_bills: number;
  };
  budget_lines: ProjectBudgetLine[];
  variations: ProjectVariation[];
  quotations: ProjectQuotation[];
  invoices_bills: ProjectInvoiceBill[];
  vendors: ProjectVendor[];
  share_links: ProjectShareLink[];
}

export type ReviewWorkflowEvidenceKind = "standards" | "spec-security" | "general";

export type ReviewWorkflowAction = "enqueue_pr" | "accept_artifact";

export interface ReviewWorkflowSlot {
  key: string;
  profile: string;
  brief: string;
  evidence_kind?: ReviewWorkflowEvidenceKind;
}

export interface ReviewWorkflowStage {
  slots: ReviewWorkflowSlot[];
}

export interface ProjectReviewWorkflow {
  stages: ReviewWorkflowStage[];
  action: ReviewWorkflowAction;
}

export interface ProjectAssignedReviews {
  overridable_slots: string[];
  default_profile?: string;
}

export interface ProjectReviewWorkflowProfile {
  id: string;
  name: string;
  role: string;
  status: string;
}

export interface ProjectReviewWorkflowResponse {
  state: "recorded" | "not_stored";
  project: string;
  revision: number | null;
  repos: string[];
  delivery: string | null;
  assigned_reviews: ProjectAssignedReviews | null;
  review_workflow: ProjectReviewWorkflow | null;
  profiles: ProjectReviewWorkflowProfile[];
  my_role: "workspace_owner" | "owner" | "member" | "viewer";
  can_manage: boolean;
}

export type ProjectReviewWorkflowLookup =
  | ProjectReviewWorkflowResponse
  | { state: "unsupported"; project: string };

export interface SaveProjectReviewWorkflowInput {
  expected_revision: number | null;
  review_workflow: ProjectReviewWorkflow | null;
  assigned_reviews?: ProjectAssignedReviews | null;
}

export interface CreateProjectInput {
  name?: string;
  key?: string;
  prefix?: string;
  goal?: string;
  preset?: ProjectPreset;
  client?: string;
  target_date?: string;
  financials_enabled?: boolean;
  visibility?: "workspace-visible" | "private";
  repo?: string;
}

export interface CreateProjectResponse {
  project: Omit<Project, "issues"> & { issues?: number };
  visibility?: "workspace-visible" | "private";
  duplicate?: boolean;
}

export interface UpdateProjectInput {
  name?: string;
  goal?: string | null;
  preset?: ProjectPreset | "" | null;
  client?: string | null;
  target_date?: string | null;
  financials_enabled?: boolean;
}

export interface UpdateProjectResponse {
  project: Project;
}

export interface ProjectLifecycle {
  archive_capability?: string;
  project: string;
  archived: boolean;
  revision: number;
  archived_at: string | null;
  archived_by: string | null;
  changed_at: string | null;
  changed_by: string | null;
  blockers: string[];
}

export interface ArchivedProjectsPayload {
  archive_supported: boolean;
  projects: Project[];
}

export type ContextRole = "pm" | "dev" | "qa" | "devops";

export interface ProjectContextDocument {
  id: string;
  kind: string;
  path: string;
  title: string;
  required: boolean;
  selected: boolean;
  selection_reason: string;
  state: string;
  reason?: string;
  bytes?: number;
  excerpt?: string;
  truncated?: boolean;
}

export interface ProjectContext {
  project: string;
  state: string;
  manifest: {
    path: string;
    state: string;
    revision?: string;
    entry_count?: number;
    entries_omitted?: number;
    errors: string[];
  };
  snapshot: {
    head_revision?: string;
    expected_revision?: string;
    revision_state: string;
    dirty: boolean | null;
    dirty_truncated: boolean;
    repo_identity?: string;
    error?: string;
  };
  documents: ProjectContextDocument[];
  memories: {
    included: { id: string; kind: string; confidence: string; verified_at?: string }[];
    lessons: string;
    withheld: { id: string; status: string; reason: string }[];
    withheld_total: number;
    withheld_omitted: number;
    load_errors: string[];
    load_errors_total: number;
    load_errors_omitted: number;
    matched_total: number;
  };
  limits: {
    max_manifest_bytes: number;
    max_manifest_entries: number;
    max_path_bytes: number;
    max_title_bytes: number;
    max_document_bytes: number;
    max_excerpt_bytes: number;
    max_git_output_bytes: number;
    max_memory_entries: number;
    max_memory_lesson_bytes: number;
    max_response_bytes: number;
    response_truncated: boolean;
    response_excerpt_reductions: number;
  };
}

/** One `needs_me` row — what is waiting on a human, with the command. */
export interface NeedsMe {
  kind: string;
  title: string;
  /** CAD-1219: optional plain-words card title (about 50 characters) and
   *  one-sentence reason. Display text only; older rows omit them. */
  short_title?: string;
  why?: string;
  /** Seconds in this state. */
  age: number;
  project: string;
  link?: string | null;
  command: string;
  /** What the row is about — rows sharing a subject are merged. */
  subject?: { kind: string; id: string };
  /** Every cause for the subject, most severe first (`kind` is the first). */
  causes?: {
    cause: string;
    title: string;
    age: number;
    command: string;
    audience?: NeedAudience;
    since?: number | null;
  }[];
  /** Who must act on a stale inbox: its group root, or `operator`. */
  owner?: string;
  /** Who the row is for, resolved server-side (CAD-253): a team row
   *  escalates to `operator` when no live owner can act or it has waited
   *  past 60 minutes. */
  audience?: NeedAudience;
  /** Why — e.g. `owner pm is dead`, `no owner`, `unhandled 74m`,
   *  `owner pm can act`; null for dependency/info rows. */
  audience_reason?: string | null;
  /** Epoch secs when the row's condition began — the unhandled clock;
   *  null when the kind has no reliable start (owner-only escalation). */
  since?: number | null;
}

export type NeedAudience = "operator" | "team" | "dependency" | "info";

/** Deploy drift — merged commits on the default branch past the
 *  running daemon's build commit. */
export interface Drift {
  matched: boolean;
  project?: string;
  repo?: string;
  ref?: string;
  build_commit?: string;
  known?: boolean;
  count?: number;
  commits?: { subject: string; pr?: number | null }[];
  reason?: string;
  /** Present when drift exists but the restart row is held back. */
  held?: string;
}

/** One default-branch SHA's own `ci.yml` push-run verdict (CAD-267).
 *  Only the SHA's own successful run is `passed`; a covered SHA keeps
 *  its `cancelled`/`missing` label. */
export interface ShaCi {
  sha: string;
  state: "passed" | "failed" | "pending" | "cancelled" | "missing";
  /** Cancelled/missing only: nearest later SHA whose own run passed. */
  covered_by?: string | null;
  run_id?: number | null;
  run_url?: string | null;
  /** Raw run conclusion (`cancelled`, `skipped`, `timed_out`, …). */
  conclusion?: string | null;
  created_at?: string | null;
}

/** Default-branch CI for one repo, newest SHA first. */
export interface MainCi {
  slug: string;
  project: string;
  branch?: string;
  workflow?: string;
  /** `first_parent` — ordered by the local clone; `runs` — no clone, run order. */
  order?: "first_parent" | "runs";
  log_error?: string | null;
  error?: string | null;
  shas?: ShaCi[];
}

/** CAD-383: one in-flight (doing/review) issue and who holds it. */
export interface OverviewClaim {
  issue: string;
  project: string;
  status: string;
  by: string | null;
  owner: string | null;
  note?: string | null;
  since: string | null;
  age_secs: number | null;
}

/** CAD-378: one open lane, the code areas it plans or changes, and
 *  the other lanes whose planned or changed paths it overlaps. */
export interface OverviewLane {
  issue: string;
  worker: string | null;
  pm: string | null;
  pr: string | null;
  planned: string[];
  changed_count: number;
  changed_error?: string | null;
  areas: string[];
  overlaps: string[];
}

export interface OverviewProject {
  key: string;
  open_by_status: Record<string, number>;
  oldest_review_age?: number | null;
  claims?: OverviewClaim[];
  lanes?: OverviewLane[];
  areas?: string[];
  areas_error?: string | null;
}

interface MonitorAlertBase {
  monitor: string;
  project: string;
  monitor_owner: string;
  task?: string | null;
  kind: string;
  payload: unknown;
  state: "open" | "acknowledged" | "resolved" | string;
  attempts: number;
  last_error?: string | null;
  created: number;
  updated: number;
  age_secs: number;
  next_action: string;
  next_owner: string;
  authority: string;
}

export type MonitorAlert = MonitorAlertBase & (
  | {
      seq: number;
      event_seq: number;
      fingerprint: string;
      id?: never;
      evidence: {
        monitor: string;
        alert_seq: number;
        event_seq: number;
        fingerprint: string;
        payload: unknown;
      };
    }
  | {
      id: string;
      seq?: never;
      event_seq?: never;
      fingerprint?: never;
      evidence: { monitor: string; alert: string; payload: unknown };
    }
);

export interface MonitorRow {
  id: string;
  project: string;
  owner: string;
  interval_secs: number;
  monitoring: "active" | "degraded" | "stale" | "off" | string;
  heartbeat_at?: number | null;
  last_check_at?: number | null;
  last_success_at?: number | null;
  next_check_at?: number | null;
  event_cursor?: number;
  coverage: string[];
  delivery: { configured: boolean; state: string; push?: boolean; detail?: string };
  dispatch_enabled: boolean;
  auto_dispatch_enabled: boolean;
  open_alerts: number;
  total_alerts: number;
  error?: string | null;
  alerts?: MonitorAlert[];
  alerts_error?: string;
}

export interface Monitoring {
  available: boolean;
  state: "active" | "degraded" | "stale" | "stopped" | "unavailable" | string;
  last_success_at?: number | null;
  last_check_at?: number | null;
  next_check_at?: number | null;
  open_alerts: number;
  errors: { monitor?: string; error: string }[];
  delivery: { configured: boolean; state: string; push: boolean; detail: string };
  monitors: MonitorRow[];
  alerts: MonitorAlert[];
}

export interface DocumentFollowUp {
  id: string;
  version: number;
  title: string;
  project: string | null;
  href: string;
  /** Server-recorded time in epoch milliseconds. */
  at: number;
}

export type DocumentFollowUps =
  | {
      status: "ready";
      pending: DocumentFollowUp[];
      recent: (DocumentFollowUp & { outcome: "approved" | "delivered" })[];
    }
  | { status: "unavailable" };

/** `GET /api/overview` — everything derived, nothing stored. */
export interface HostedLocalAssignmentTodo {
  issue_id: string;
  issue_title: string;
  project: string;
  category: "blocked" | "reviews";
  runner_label?: string | null;
  assignment: IssueAssignmentRow;
}

/** Live gate candidates, not decisions. Only the hosted owner's overview carries them. */
export interface ManagedDeliveryTarget {
  project: string;
  issue: string;
  repo: string;
  pr: number;
  title: string;
}

export interface Overview {
  needs_me: NeedsMe[];
  document_follow_ups?: DocumentFollowUps;
  /** AOS-764 / CAD-2806: owner-only latest blocked/failed/result local assignments per issue. */
  local_assignment_todos?: HostedLocalAssignmentTodo[];
  local_assignment_todos_deferred?: true;
  managed_delivery_targets?: ManagedDeliveryTarget[];
  drift: Drift;
  projects: OverviewProject[];
  github: {
    state: "ok" | "cached" | "stale" | "unavailable";
    error?: string | null;
    at?: number;
    /** When the served PR/CI rows were fetched. */
    as_of?: number | null;
  };
  /** Default-branch CI per repo from GitHub Actions runs (CAD-267). */
  main_ci?: MainCi[];
  daemon: { reachable: boolean; build_commit?: string; build_time?: string; started_at?: number; info?: string };
  monitoring?: Monitoring;
  /** Sources that missed their time bound — the view narrowed. */
  degraded?: { source: string; subject?: string; detail: string }[];
  /** CAD-2317: operator-only routines awaiting approval or repointing. */
  routine_needs?: Routine[];
  /** CAD-2317: operator-only pending staged routine/playbook proposals. */
  routine_proposals?: StagedRoutineProposal[];
  /** CAD-2317: operator-only routine runs paused on an approval-gated checklist step. */
  routine_step_holds?: RoutineRun[];
  generated_at: number;
}

/** A task assignment an agent is bound to through its job. */
export type AgentTask = Api.AgentTask;

export type UsageState =
  | "available"
  | "unknown"
  | "stale"
  | "error"
  | "unavailable"
  | "blocked";

/** Account/pool-scoped provider allowance telemetry. Optional because the
 * current daemon has no quota collector for most providers. */
export interface UsageLimit {
  state?: UsageState | string | null;
  provider?: string | null;
  assignee?: string | null;
  account_id?: string | null;
  thread_id?: string | null;
  used?: number | null;
  used_percent?: number | null;
  remaining?: number | null;
  limit?: number | null;
  unit?: string | null;
  window?: string | null;
  window_seconds?: number | null;
  reset_at?: string | null;
  source?: string | null;
  observed_at?: string | null;
  updated_at?: string | null;
  message?: string | null;
  reason?: string | null;
  /** Provider-owned buckets are preserved without collapsing them into a
   * synthetic scalar. */
  data?: Record<string, unknown> | null;
  pool?: {
    id?: string | null;
    label?: string | null;
    agents?: string[];
    count?: number | null;
  } | null;
}

/**
 * `POST /api/agents` body. `location` is the only setup choice: `cloud`
 * sends no provider or endpoint kind (the daemon sets `sandbox`/`sandbox`);
 * `local` sends the existing provider and endpoint kind plus cwd. No
 * per-issue location exists.
 */
export interface AgentRegisterBody {
  alias: string;
  location?: "local" | "cloud";
  provider?: string;
  endpoint_kind?: string;
  role?: string;
  team_role?: string;
  model_policy?: string;
  cwd?: string;
  sandbox?: string;
  instructions?: string;
  params?: string;
}

/** CAD-1989: `POST /api/agent-profiles` body, generated from the Rust type. */
export type AgentProfileBody = Api.AgentProfileReq;

/** Recommended Cadence App pairing declared by an admin-managed specialist role. */
export interface RoleRecommendedApp {
  app_key: string;
  access: "read" | "draft";
  default_bind: boolean;
}

/** One role of `GET /api/agent-roles`. Roles carry no model. */
export interface AgentRole {
  id: string;
  category: string;
  title: string;
  look: string;
  team_role: string;
  kind: "tickets" | "apps";
  job: string;
  does: string[];
  skills: string[];
  tools: string[];
  first_tasks: string[];
  /** The text a hire stores as the agent's instructions. */
  instructions: string;
  /** Optional DB-backed specialist metadata (AOS-800 / CAD-2857). */
  recommended_apps?: RoleRecommendedApp[];
  disabled_tools?: string[];
  context_seed?: string | null;
}

export interface AgentRolesPayload {
  categories: { id: string; label: string }[];
  roles: AgentRole[];
  install: { hosted: boolean; provider: string; endpoint_kind: string };
}

/** `POST /api/agents/<alias>/instructions` reply. `applies` says when the
 *  agent sees the new text. */
export interface InstructionsResult {
  alias: string;
  state: string;
  applies: "next_turn" | "next_launch" | "not_delivered";
  briefing?: string | { error: string };
  old_sha256?: string | null;
  new_sha256?: string;
}

/** `GET|POST /api/agent-profiles/<id>` on a hosted board: the stored profile
 *  with the `revision` its writes are fenced on. Typed here because the board
 *  API generator covers the roster row, which carries neither. */
export interface StoredAgentProfile {
  id: string;
  name: string;
  role: string;
  responsibilities: string;
  skills: string[];
  status: "active" | "archived";
  revision: number;
  created_at: number;
  updated_at: number;
  created_by: string;
  catalogue: string | null;
  model: string;
  /** AOS-495: tool groups switched off. Absent means none are. */
  disabled_tools?: string[];
  /** AOS-679: opt-in tool groups switched on. Absent means none are. */
  enabled_tools?: string[];
  /** AOS-800: optional app allowlist (`null` = unrestricted). */
  allowed_apps?: string[] | null;
}

/** `GET /api/workspace-skills` on a hosted board (agenticos-v2 AOS-626): one
 *  skill of the workspace library. `latest_revision` may be a draft. */
export interface WorkspaceSkillSummary {
  name: string;
  latest_revision: number;
  latest_digest: string;
  description: string;
  /** Null until an owner approves a revision, and again after a revoke. */
  approved: { revision: number; digest: string; by: string; at: number } | null;
  created_by: string;
  created_at: number;
  updated_at: number;
  /** CAD-2429: the agents whose profile lists this skill. A board that
   *  predates it omits the field (agenticos-v2 #2193); absent is unknown, never none. */
  used_by?: WorkspaceSkillUser[];
  /** CAD-3113 / AOS-921: look-only verification state pinned to revision + digest. */
  last_dry_run_status?: "passed" | "failed" | null;
  last_dry_run_revision?: number | null;
  last_dry_run_digest?: string | null;
  last_dry_run_at?: number | null;
}

export interface WorkspaceSkillDryRunResult {
  skill: WorkspaceSkillSummary;
  dry_run?: {
    status: "passed" | "failed";
    revision: number;
    digest: string;
    at: number;
    summary?: string;
    blocked_outbound_channels?: string[];
    findings?: Array<{ severity: string; code: string; file: string; detail: string }>;
  };
}

export interface WorkspaceSkillUser {
  profile_id: string;
  name: string;
  status: "active" | "archived";
}

/** `GET /api/workspace-skills/<name>[?revision=N]`: one revision, its files as text. */
export interface WorkspaceSkillRead {
  notice: string;
  skill: WorkspaceSkillSummary;
  revision: {
    name: string;
    revision: number;
    digest: string;
    description: string;
    files: Record<string, string>;
    created_by: string;
    author: string | null;
    created_at: number;
  };
  /** Whether the revision shown is the approved one. */
  approved: boolean;
}

/** `POST /api/workspace-skills/<name>/draft`: saved draft revision and updated summary. */
export interface WorkspaceSkillDraftResult {
  skill: WorkspaceSkillSummary;
  revision: WorkspaceSkillRead["revision"];
  created: boolean;
}

/** One `/api/agents` row. Generated from the daemon's Rust type, except the
 *  fields re-declared here: a registered agent always reports `provider` and
 *  `endpoint_kind`, the board reads the allowance record as the wider
 *  `UsageLimit`, and the detail read merges the launch `params` in.
 *  CAD-2215: a scoped row reports `state` only when the reader's own work
 *  proves it (`"busy"`, else `null`) and omits `dead`/`fenced`, so those are
 *  nullable/optional here — absence is unavailable, never false. */
export type Agent = Omit<
  Api.AgentRow,
  "provider" | "endpoint_kind" | "state" | "dead" | "fenced" | "quota" | "usage_limit" | "model_selection" | "last_activity"
> & {
  provider: string;
  endpoint_kind: string;
  /** `"busy"` on work the reader can see running; `null` when unreported. */
  state: string | null;
  dead?: boolean | null;
  fenced?: boolean | null;
  /** Launch params; the detail read carries them. */
  params?: Record<string, unknown>;
  model_selection?: {
    source?: string | null;
    lookup_role?: string | null;
    revision?: number | null;
    model?: string | null;
  } | null;
  quota?: UsageLimit | null;
  usage_limit?: UsageLimit | null;
  /** Daemon messages use epoch seconds; older observations may use ISO text. */
  last_activity?: string | number | null;
  /** CAD-2353: hosted only. The `master` row says `"workspace"` (the company
   *  Master); absent on an older API and on native boards. */
  scope?: "workspace";
  /** True when bound as a member personal assistant (`assistants` table). */
  personal_assistant?: boolean;
  /** The workspace's own name for the company Master, when it has one. */
  name?: string | null;
};

/** CAD-2353: the caller's own assistant, beside the roster (hosted `GET
 *  /api/agents`). Absent on an older API and on native boards. `name` already
 *  carries the "Assistant" fallback; `conversation_id` is null until Home has
 *  been opened once. */
export interface PersonalAssistantRow {
  scope: "personal";
  opens: "home";
  name: string;
  look?: string | null;
  bootstrap_state?: string | null;
  conversation_id?: string | null;
}

export type AgentFeedState =
  | "action_required"
  | "working"
  | "monitoring"
  | "unverifiable"
  | "blocked"
  | "completed"
  | "failed";

export type AgentFeedCategory = "working" | "uploaded" | "completed" | "external";

export interface AgentFeedStep {
  label: string;
  status: "done" | "active" | "wait" | "fail";
}

export interface AgentFeedGate {
  name: string;
  status: string;
  ok: boolean;
}

export interface AgentFeedOperatorAction {
  kind: "delivery_enqueue" | "retry_assignment" | "review_gate";
  title: string;
  guard: "operator_only_terminal";
  command: string;
  head_sha?: string | null;
  gates?: AgentFeedGate[];
}

export interface AgentFeedItem {
  id: string;
  alias: string;
  look?: string | null;
  role: string;
  state: AgentFeedState;
  state_label: string;
  ticket_id?: string | null;
  pr_ref?: string | null;
  head_sha?: string | null;
  task_title: string;
  action_verb: string;
  latest_action: string;
  updated_at: string;
  started_at?: string | null;
  runner_label?: string | null;
  steps?: AgentFeedStep[];
  operator_action?: AgentFeedOperatorAction | null;
  category: AgentFeedCategory;
}

/** `GET /api/agents` (the roster beside its snapshot's freshness). */
export type AgentsPayload = Omit<Api.AgentsResponse, "agents"> & {
  agents: Agent[];
  /** CAD-2353: the caller's own assistant; hosted only, absent on an older API. */
  personal_assistant?: PersonalAssistantRow | null;
  /** AOS-759 / CAD-2786: compact live feed items for Home's right-panel Feed tab. */
  feed_items?: AgentFeedItem[];
};

/** One profile of `GET /api/agents` (CAD-1989): who an agent is, with the
 *  aliases of the runtimes registered against it. */
/** `wiki_root` is the hosted board's: a native profile's folder is its alias. */
export type HiredProfile = Api.AgentProfile & { wiki_root?: string };

/** Best-effort destination for a verified app-scoped master turn. This is
 * navigation metadata only; the app route proves its binding independently. */
export interface MasterAppOrigin {
  install_id: string;
  context_id: string;
  conversation_id: string;
}

/** `GET /api/master/state` (CAD-551) — the master's provider session for
 * the header chips and the working row. `null`/`undefined` fields are
 * "the provider could not say", never a fabricated value; a daemon that
 * predates the route answers 501 and the UI falls back to `/api/agents`. */
export interface MasterState {
  alias: string;
  provider: string;
  endpoint_kind: string;
  /** A live provider endpoint answered — chips marked live only then. */
  live: boolean;
  /** Effective model id (live session wins over launch config). */
  model?: string | null;
  /** Display name when the provider has one (else `model`). */
  model_label?: string | null;
  effort?: string | null;
  context?: {
    tokens?: number | null;
    window?: number | null;
    percent?: number | null;
  } | null;
  session?: {
    id?: string | null;
    messages?: number | null;
    streaming?: boolean | null;
    compacting?: boolean | null;
  } | null;
  /** Provider session verbs the daemon will relay. */
  commands?: string[];
  /** The turn in flight, retrying with backoff, or the queue head waiting on one. */
  turn?: {
    state: "working" | "queued" | "retrying";
    message: string;
    /** The persisted message's conversation, when its enqueue entry exists. */
    conversation?: string | null;
    /** Current verified app scope; null when no origin can be re-proved. */
    app_origin?: MasterAppOrigin | null;
    summary?: string | null;
    /** Epoch seconds the message started (working) or was created (queued). */
    since?: number | null;
    /** 1-based queue position of a queued message; null while working. */
    position?: number | null;
    /** Optional structured backoff metadata when the turn is retrying transiently. */
    retry?: {
      attempt?: number | null;
      max_attempts?: number | null;
      retry_after_secs?: number | null;
      next_at?: number | null;
      reason?: string | null;
    } | null;
  } | null;
  /** Queued master messages in delivery order (max 20). */
  queue?: { message: string; conversation?: string | null }[];
  queued?: number;
  /**
   * The runtime's own sentence for a blocking compaction that failed and left
   * its run unanswered, or null. Never provider text.
   */
  compaction_failure?: string | null;
  /** CAD-1817: the workspace coordinator's committed identity — its own
   *  protected IDENTITY/SOUL projection, never a member's private profile.
   *  Generated as `MasterIdentity` from the daemon's Rust type. */
  identity: MasterIdentity;
  /** Hosted-only actor projection, bound to its selected conversation. */
  actor_identity?: Api.MasterState["actor_identity"];
}

/** `POST /api/master/command` — one allowlisted session verb's answer. */
export interface MasterCommandResult {
  command: string;
  ok: boolean;
  result?: unknown;
  /** Queued messages the command withdrew: this surface offers them back. */
  withdrawn?: string[];
}

/**
 * `GET /api/master/models` — the model picker's read (CAD-575's route;
 * CAD-574's dropdowns consume it). `cost_tier` is the catalog's
 * Free / Low cost / Paid / unknown; `allowed_for` names the roles the
 * model may serve. Every field is optional — a daemon or provider that
 * cannot say simply omits it.
 */
export interface MasterModels {
  current?: { model?: string | null; effort?: string | null } | null;
  models?: {
    id?: string;
    label?: string | null;
    is_default?: boolean;
    efforts?: string[];
    default_effort?: string | null;
    cost_tier?: string | null;
    allowed_for?: string[];
  }[];
  efforts?: string[];
}

/** A needs-me subject a thread message cites (CAD-574 `thread_send` refs). */
export interface ThreadRef {
  kind: string;
  id: string;
  form?: string;
}

/** CAD-2092: one bundled skill on a native agent detail payload. */
export interface NativeSkillItem {
  name: string;
  line: string;
  source: string;
  bundled: boolean;
  required: boolean;
  enabled: boolean;
  /** Strictly from live runtime evidence; null when the runtime did not report. */
  loaded: boolean | null;
  applies: "next_launch" | "immediate";
  skill_md: string;
  files: string[];
}

/** CAD-2092: one built-in runtime tool on a native agent detail payload. */
export interface NativeToolItem {
  name: string;
  line: string;
  description: string;
  source: string;
  bundled: boolean;
  required: boolean;
  enabled: boolean;
  applies: "next_launch" | "immediate";
}

export interface AgentSkillsResult {
  alias: string;
  state: string;
  applies: string;
  skills: string[];
}

export interface AgentToolsResult {
  alias: string;
  state: string;
  applies: string;
  disabled_tools: string[];
}

/** GET /api/agents/<alias> — the drawer detail. */
export interface AgentDetail {
  agent: {
    alias: string;
    provider: string;
    endpoint_kind: string;
    role?: string;
    cwd?: string;
    sandbox?: string;
    thread_id?: string | null;
    session_id?: string | null;
    model?: string | null;
    model_reported?: string | null;
    model_configured?: string | null;
    model_source?: string | null;
    effort?: string | null;
    effort_reported?: string | null;
    effort_source?: string | null;
    effort_applicable?: boolean | null;
    quota?: UsageLimit | null;
    usage_limit?: UsageLimit | null;
    pid?: number | null;
    /** `"busy"` on work the reader can see running; `null` when unreported. */
    state: string | null;
    enabled: boolean;
    error?: string | null;
    endpoint?: string | null;
    params?: Record<string, unknown>;
    generation?: number;
    dead?: boolean | null;
    silent_secs?: number;
    stalled?: boolean;
    capabilities?: Record<string, unknown> | null;
    tasks?: string[];
    /** CAD-1752: the project of the task this agent is running now. */
    turn_project?: string | null;
    /** The stored job, when the board serves it. */
    instructions?: string | null;
    team_role?: string | null;
    /** CAD-2092: runtime-reported loaded skill names for the live session only. */
    loaded_skills?: string[] | null;
  };
  queued: number;
  unknown: number;
  /** The agent page's figures; a null one is genuinely absent. */
  stats?: {
    hired_at: number | null;
    tasks_done: number;
    reports: number;
    avg_turn_secs: number | null;
    prs_merged: number | null;
    drafts_sent: number | null;
  } | null;
  /** CAD-2092: native bundled skills with per-agent toggle and runtime evidence. */
  native_skills?: NativeSkillItem[] | null;
  /** CAD-2092: native built-in runtime tools with per-agent toggle. */
  native_tools?: NativeToolItem[] | null;
  running: {
    id: string;
    task?: string;
    created?: string;
    summary?: string | null;
  }[];
  /** Why `events` is empty when the daemon's event read failed. */
  events_error?: string | null;
  events: ({
    alias: string;
    kind: string;
    payload?: Record<string, unknown>;
    job_id?: string | null;
    task_id?: string | null;
    at: string;
  } & ({ seq: number; id?: never; cursor?: never } | { id: string; cursor: string; seq?: never }))[];
  /** Whether the agent is fenced; `null`/absent for a scoped reader, whose
   *  daemon reports no state to decide it from. */
  fenced?: boolean | null;
  recovery?: string | null;
  resume?: string | null;
  tasks?: string[];
  /** Issue ids bound through tasks × jobs.issue_id. */
  on?: string[];
}

/** GET /api/meta — what this client may do and who writes credit to,
 *  plus the build identity of the serving binary and the daemon's when
 *  reachable. Tailnet-shared boards resolve the actor from Tailscale
 *  identity headers; `read_only` boards refuse every write. */
export type Meta = Api.MetaResponse & {
  /** A hosted board sets this when its Worker serves /api/wiki. */
  wiki?: boolean;
  /** Hosted recent pages and Wiki name lookup use /api/wiki/discovery. */
  wiki_discovery?: true;
  wiki_managed_files?: true;
  wiki_agent_email?: true;
  /** Optional capability flags advertised by a hosted board's /api/meta. */
  my_work?: boolean;
  milestones?: boolean;
  workflows?: boolean;
  work_conversations?: boolean;
  human_threads?: boolean;
  credential_requests?: boolean;
  app_automatic_updates?: boolean;
  app_private_removal?: boolean;
  screen_launch_scope?: true;
  /** Authenticated tenant workspace selector for the copyable support reference. */
  support_workspace_id?: string;
  /** The Settings sections this board serves for this viewer. Absent: not stated. */
  settings_sections?: readonly string[];
};

export interface Health {
  ok: boolean;
  pm_dir?: string;
  pm_present: boolean;
  projects: number;
  issues: number;
  daemon: string;
  embedded: boolean;
}

/** GET /api/memories — one project-memory card. */
export interface MemoryQuorumCheck {
  eligible: boolean;
  reason?: string | null;
}

export interface MemoryQuorum {
  /** Whether this current revision is available to agents. */
  eligible: boolean;
  reason?: string | null;
  /** Whether the candidate's policy permits native finalization. */
  accept?: MemoryQuorumCheck | null;
  /** Whether revalidation requirements permit native finalization. */
  verify?: MemoryQuorumCheck | null;
}

export interface MemoryFinalization {
  operation: string;
  cycle: number;
  digest: string;
  finalized_at: string;
  finalizer: string;
}

/** A lesson's freshness as retrieval reads it (CAD-395). */
export interface MemoryEvidence {
  /** verified | unverified | withheld (stale or unused-expired). */
  state: "verified" | "unverified" | "withheld" | string;
  /** "verified <date>", "unverified (last verified <date>)", "unverified" or "withheld". */
  label: string;
  /** Why a withheld lesson is not injected. */
  reason?: string | null;
  /** The verify finalization time — not the raw verified_at field. */
  last_verified?: string | null;
  window_days?: number | null;
}

/** Bounded policy projection; canonical audit history stays in project memory. */
export interface MemoryPolicyV2 {
  revision: number;
  nature: string;
  provenance: string;
  audience: string;
  roles: string[];
  author_vendor?: string | null;
  contributors_count: number;
  evidence_refs_count: number;
  requirements: string[];
  verification_condition?: {
    check_id: string;
    source_revision?: string | null;
    target_revision?: string | null;
  } | null;
  feedback: {
    used_reports: number;
    wrong_reports: number;
    reread_reports: number;
    last_used_at?: string | null;
  };
}

export interface MemoryCard {
  project: string;
  slug: string;
  type: string;
  status: string;
  confidence: string;
  scope: {
    project: boolean;
    components: string[];
    paths: string[];
    providers: string[];
    tags: string[];
  };
  source?: string | null;
  author?: string | null;
  created: string;
  verified_at?: string | null;
  /** Absent on older daemons; absence shows no evidence label. */
  evidence?: MemoryEvidence | null;
  supersedes?: string | null;
  /** Semantic revision digest used by native review/finalization. */
  revision_digest?: string | null;
  review_cycle?: number | null;
  active_operation?: string | null;
  /** Immutable receipts retained across review cycles. */
  review_count?: number | null;
  finalization_count?: number | null;
  /** V2 returns the latest eight decisions; full counts/history are retained. */
  finalized_operations?: MemoryFinalization[] | null;
  /** Absent on older daemons or for an existing legacy record. */
  policy?: MemoryPolicyV2 | null;
  /** Absent on older daemons; absence means verification is unavailable. */
  quorum?: MemoryQuorum | null;
  fact: string;
  path: string;
}

/** GET /api/memories/<project>/<slug> — card + raw body. */
export interface MemoryDetail extends MemoryCard {
  body: string;
}

/** CAD-1548 Settings > Agents. Field names match the approved draft document. */
export type AgentScope = "off" | "allow" | "master" | "worker";
export type AgentProviderKind = "Pi extension" | "native CLI";

export interface AgentHarness {
  id: string;
  label: string;
  cli: string;
  note: string;
}

export interface AgentProvider {
  id: string;
  label: string;
  kind: AgentProviderKind;
  pin: string;
  gate: boolean;
  paid: boolean;
  note: string;
}

export interface AgentModel {
  id: string;
  provider: string;
  ctx: string;
  out: string;
  thinking: boolean | null;
  images: boolean | null;
}

export interface AgentProfile {
  id: string;
  role: string;
  model: string;
  job: string;
}

export interface AgentPin {
  pkg: string;
  pinned: string;
}

export interface AgentSettingsConfig {
  harnesses: AgentHarness[];
  providers: AgentProvider[];
  models: AgentModel[];
  profiles: AgentProfile[];
  scope: Record<string, AgentScope>;
  roleDefaults: Record<string, string>;
  pins: AgentPin[];
}

export interface AgentHarnessObservation {
  installed: boolean | null;
  version: string | null;
  live: number;
}

export interface AgentProfileFile {
  path: string;
  status: "not written" | "in sync" | "needs sync" | "unmanaged";
}

export interface AgentProfileObservation {
  version: string;
  usedBy: string[];
  history: Array<{ at: string; what: string }>;
  files: AgentProfileFile[];
}

export interface AgentSettingsObservations {
  harnesses: Record<string, AgentHarnessObservation>;
  models: Record<string, { live: number }>;
  profiles: Record<string, AgentProfileObservation>;
}

export interface AgentCatalogModel {
  id: string;
  ctx: string;
  out: string;
  thinking: boolean | null;
  images: boolean | null;
}

export interface AgentCatalog {
  source: string;
  fetchedAt: string;
  models: AgentCatalogModel[];
  error?: string;
}

export interface AgentSettingsSnapshot {
  revision: string;
  read_only: boolean;
  config: AgentSettingsConfig;
  observations: AgentSettingsObservations;
  catalogs: Record<string, AgentCatalog>;
}

export interface AgentSyncResult {
  snapshot: AgentSettingsSnapshot;
  files: Array<{ profile: string; path: string; status: string }>;
}

export interface AgentPreviewResult {
  command: string | null;
  model: string | null;
  source: string;
  allowed: boolean;
  reasons: string[];
  profile_revision: string;
}

/** One declared `inputs:` entry in a workflow's frontmatter (CAD-496). */
export interface WorkflowInput {
  name: string;
  ask?: string | null;
  optional?: boolean;
  /** The declared shape (`kind: slug`), when the workflow pins one. */
  kind?: string | null;
  /** An example value the run form shows in the empty field. */
  example?: string | null;
}

/**
 * `GET /api/projects/<key>/workflows` row — one stored workflow beside
 * PROJECT.md. `approved` is `true`/`false`, or the string
 * "unknown — daemon unreachable" when approvals cannot be read.
 * `error` marks a file that never parsed (a symlink, broken template).
 */
export interface WorkflowRow {
  project: string;
  /** Stored name, or `<app>/<workflow>` for an installed app's (CAD-547). */
  name: string;
  /** The app an `<app>/<wf>` row comes from — absent on stored workflows. */
  app?: string;
  title?: string | null;
  goal?: string | null;
  tickets?: number | null;
  inputs?: WorkflowInput[] | null;
  approved?: boolean | string | null;
  digest?: string | null;
  errors?: string[];
  notes?: string[];
  error?: string;
}

export interface WorkflowsPayload {
  workflows: WorkflowRow[];
}

/**
 * `GET /api/projects/<key>/workflows/<name>/preview` — what
 * `plan propose --workflow` would render for the current inputs, or
 * the refusal in `error` with its named `code` (the daemon's
 * one_line / not_distinct / render_diverged).
 */
export interface WorkflowPreview {
  project: string;
  name: string;
  rendered?: string | null;
  error?: string;
  code?: string | null;
  approved?: boolean | string | null;
  digest?: string | null;
}

/**
 * `GET /api/outbox` — one published `local`-platform item (CAD-546):
 * the effect's project, title and a bounded `preview` of the rendered
 * post, plus the item's outbox path and its board link.
 */
export interface OutboxItem {
  effect_id: string;
  project: string;
  title: string;
  published_at: string;
  post_sha256?: string;
  content_sha256?: string;
  attachments?: { name: string; sha256: string; bytes: number }[];
  preview?: string;
  path?: string;
  board_url?: string;
}

export interface OutboxList {
  items: OutboxItem[];
}

/** `GET /api/outbox?effect_id=` — the item plus its rendered post. */
export interface OutboxDetail {
  item: OutboxItem & { post?: string | null };
}

/**
 * The Apps board's approval word (CAD-557) — why `approved` is false:
 * a matching recorded digest, a record whose digest moved (`changed`),
 * none at all (`unapproved`), or an unreadable approval store
 * (`unknown` — never shown as granted).
 */
export type AppApproval = "approved" | "changed" | "unapproved" | "unknown";

/** Where an app was installed from — a git install pins its commit SHA. */
export interface AppSource {
  kind?: string;
  path?: string;
  url?: string;
  sha?: string;
}

/** One declared connection slot and its effective binding. */
export interface AppSlot {
  slot: string;
  /** The bound connection's name; `null` reads "unbound". */
  bound: string | null;
}

/**
 * `GET /api/apps` row — one installed app per project (`app::ls`).
 * `error` marks a row that never described (a symlink, a stray record,
 * a broken manifest) — the rest of the fields may be absent.
 */
export interface AppRow {
  project: string;
  name: string | null;
  title?: string;
  version?: string;
  /** The app's one-line purpose (`summary:` in app.md), when declared. */
  summary?: string | null;
  /** The bundle's workflow names — bare `do-check`, not `app/do-check`. */
  workflows?: string[];
  /** The card's primary action: the first workflow and its human label. */
  primary?: { workflow: string; label?: string | null } | null;
  connections?: AppSlot[];
  digest?: string;
  state?: string;
  removed?: number | boolean | null;
  approved?: boolean | string | null;
  approval?: AppApproval | string;
  source?: AppSource | null;
  /** The app's default team (CAD-577): input role → agent alias. */
  team?: Record<string, string>;
  installed_at?: string;
  installed_by?: string;
  updated_at?: string;
  error?: string;
}

export interface AppsPayload {
  apps: AppRow[];
  count: number;
}

/** One step of a bundle workflow, from the canonical render (CAD-563). */
export interface AppWorkflowStep {
  /** The ticket's title, input names standing in for values. */
  title: string;
  /** The `agent:` line's value — an input name when it is `{{input}}`. */
  agent?: string | null;
  size?: string | null;
}

/** One bundle workflow's checked summary, as `app show` reports it. */
export interface AppWorkflow {
  /** The app-qualified name — `studio/do-check`. */
  name: string;
  ok?: boolean;
  errors?: string[];
  notes?: string[];
  title?: string | null;
  /** The workflow's human label (`label:`), when declared. */
  label?: string | null;
  tickets?: number | null;
  inputs?: WorkflowInput[] | null;
  /** The steps, in order (CAD-563 r2). */
  steps?: AppWorkflowStep[] | null;
  /** Inputs whose values must differ at render. */
  distinct?: string[] | null;
  uses?: string[];
}

/** A bundle rubric's name and body. */
export interface AppRubric {
  name: string;
  body: string;
}

/**
 * This app's row of `cadence app doctor` — its slot findings. Absent
 * (`null`) when the app is missing from the scan.
 */
export interface AppDoctor {
  project: string;
  app: string;
  slots_ok?: { slot: string; connection: string; verified?: string }[];
  unbound?: string[];
  unknown_connection?: { slot: string; connection: string }[];
  stray_bindings?: string[];
  connection_check?: string;
}

/**
 * `GET /api/apps/<project>/<name>` — the row plus the agent guide, the
 * checked workflow summaries, the rubrics, the install record and the
 * doctor findings.
 */
export interface AppDetail extends Omit<AppRow, "workflows"> {
  project: string;
  name: string;
  guide?: string;
  workflows?: AppWorkflow[];
  rubrics?: AppRubric[];
  record?: Record<string, unknown> | null;
  doctor?: AppDoctor | null;
}

/** One ticket of an app run's plan, as `plan_json` reports it. */
export interface RunTicket {
  id: string;
  title: string;
  status: string;
  size?: string | null;
  /** S=1, M=3, L=8 — the size-weighted progress unit. */
  weight?: number;
  owner?: string | null;
  blocked_by?: string[];
  acceptance?: number;
}

/** The plan block of a run — `plan show`'s shape (CAD-563). */
export interface AppRunPlan {
  /** `proposed` | `approved` | `rejected`. */
  state: string;
  proposed_by?: string | null;
  proposed_at?: string | null;
  decided_by?: string | null;
  decided_at?: string | null;
  reason?: string | null;
  tickets: RunTicket[];
  /** `plan.rs` counts by status (backlog, ready, doing, ...), not by bucket. */
  progress: Omit<WorkProgress, "counts"> & { counts: Record<string, number> };
}

/**
 * `GET /api/apps/<project>/<name>/runs` row — one plan/epic proposed
 * from this app's workflows, by the recorded `plan.workflow`
 * provenance (CAD-563).
 */
export interface AppRun {
  epic: string;
  title: string;
  /** The epic's derived status (rollup over its tickets). */
  status: string;
  /** `<app>/<wf>` — the provenance the epic records. */
  workflow: string;
  plan: AppRunPlan;
}

export interface AppRunsPayload {
  project: string;
  name: string;
  runs: AppRun[];
}

/**
 * `GET /api/apps/<project>/<name>/outputs` — the outbox items this
 * app's runs produced (CAD-563), each naming the runs it is attributed
 * to, plus the sends those runs staged and the operator has not
 * released. Operator-only, like `/api/outbox`: a board that cannot
 * prove the operator gets the route's refusal.
 */
export interface AppOutputsPayload {
  project: string;
  name: string;
  items: AppRunOutput[];
  /** Staged sends awaiting the operator's release (or in flight). */
  pending?: AppPendingSend[];
}

/** One published item, with the runs it is attributed to. */
export interface AppRunOutput extends OutboxItem {
  runs?: string[];
}

/** One staged send of the app's runs the operator has not released. */
export interface AppPendingSend {
  effect_id: string;
  /** `waiting` (awaiting the release) or `decided` (in flight). */
  state: string;
  title?: string | null;
  runs: string[];
}

/** CAD-561: the update another process has in flight (the marker). */
export interface PendingUpdate {
  phase: string;
  target: string;
  from?: string | null;
  by: string;
  since: number;
}

/** One in-flight turn an update waits on. */
export interface WaitingTurn {
  alias: string;
  message: string;
  state: string;
  age_secs: number;
}

/** `GET /api/update` — the Settings Update card's whole view. */
export interface UpdateStatus {
  current: { sha: string | null; version: string | null };
  check: UpdateCheck | null;
  /** Complete check when its summary cannot safely be represented to older tabs. */
  check_with_unavailable_summary?: UpdateCheck | null;
  checked_at: number | null;
  checking: boolean;
  update_available: boolean;
  changes_available?: boolean;
  change_count: number | null;
  changes: string[] | null;
  migration: boolean;
  blockers: string[];
  running: boolean;
  lines: string[];
  result: Record<string, unknown> | null;
  error: string | null;
  pending: PendingUpdate | null;
  waiting: WaitingTurn[];
}

/** `cadence update --check`'s report, as the board caches it. */
export interface UpdateCheck {
  current: string | null;
  current_version: string | null;
  target: string;
  target_version: string | null;
  up_to_date: boolean;
  changes_available?: boolean;
  changes: string[] | null;
  change_count: number | null;
  schema: { current: number | null; target: number | null; migration: boolean };
  lease: Record<string, unknown> | null;
  waiters: WaitingTurn[];
  blockers: string[];
}

/** `GET /api/update/banner` — non-null while an update is draining. */
export interface UpdateBanner {
  pending: PendingUpdate;
  waiting: WaitingTurn[];
  count: number;
}

export type * from "./types/connections";

/** CAD-2240: `GET /api/projects/<key>/timeline` on a hosted board
 *  (`hosted-cadence-project-timeline.v1`), newest first. */
export type TimelineKind = "created" | "status" | "owner" | "claim" | "comment" | "message" | "review";
export interface TimelineEvent {
  id: string;
  at: string;
  kind: TimelineKind;
  ticket: string;
  title: string;
  actor: { name: string; kind: "member" | "agent" | "system" } | null;
  from: string | null;
  to: string | null;
  landed: boolean;
  text: string | null;
  to_role: string | null;
  decision: string | null;
  open: boolean;
  open_days: number | null;
}
export interface ProjectTimeline {
  version: string;
  project: string;
  recording_since: string | null;
  events: TimelineEvent[];
  next_before: string | null;
  truncated: boolean;
}

/** CAD-2317: Routines (`Context Markdown` playbooks & `sha256`-pinned scripts). */
export interface ChecklistStep {
  id: string;
  label: string;
  requires_approval: boolean;
  state: string;
}

export interface RoutineRun {
  id: string;
  routine_id: string;
  due_instant: number;
  trigger_source: "manual" | "schedule" | "external_event" | string;
  state:
    | "running"
    | "completed"
    | "skipped_empty"
    | "skipped_quiet_hours"
    | "skipped_busy"
    | "skipped_daily_cap"
    | "skipped_stale"
    | "skipped_overlap"
    | "waiting_approval"
    | "failed"
    | string;
  skip_reason?: string | null;
  approved_rev: string | null;
  approved_sha256: string | null;
  checklist_state: ChecklistStep[];
  checklist?: ChecklistStep[];
  script_output: unknown;
  message_id: string | null;
  error: string | null;
  started_at: number;
  finished_at: number | null;
  deduped?: boolean;
  routine_name?: string;
  agent_alias?: string;
}

export type ReminderSchedule =
  | { text: string; timezone: string; at: string }
  | { text: string; timezone: string; weekday: number; hour: number; minute: number }
  | { text: string; when: { kind: "ticket_status"; issueId: string; toStatus: string } };

export interface Routine {
  id: string;
  name: string;
  agent_alias: string;
  trigger_kind: "schedule" | "event";
  cron: string | null;
  interval_mins: number | null;
  timezone: string | null;
  active_hours?: { start: string; end: string };
  idle_only?: boolean;
  max_runs_per_day?: number;
  max_runs?: number;
  bound_runs_used?: number;
  event_source: string | null;
  target_kind: "markdown" | "script" | "script_then_markdown" | "reminder";
  once_at?: number | null;
  reminder_text?: string;
  when?: { kind: "ticket_status"; issueId: string; toStatus: string };
  reminder_state?: "scheduled" | "waiting" | "posting" | "posted" | "posted_late" | "missed" | "failed" | "cancelled" | "paused";
  reminder_schedule?: ReminderSchedule;
  event_state?: "waiting" | "delivering" | "completed" | "stopped";
  markdown_path: string | null;
  approved_rev: string | null;
  current_rev: string | null;
  script_path: string | null;
  approved_sha256: string | null;
  current_sha256: string | null;
  approval_drift: boolean;
  destination_thread: string | null;
  connection_account: string | null;
  checklist: ChecklistStep[];
  inputs: Record<string, unknown>;
  status: "on" | "waiting_approval" | "repoint_required" | "paused";
  stored_status: string;
  pause_reason: string | null;
  consecutive_failures: number;
  next_due_at: number | null;
  last_run_at: number | null;
  last_run_state: string | null;
  created: number;
  updated: number;
  runs?: RoutineRun[];
}

export interface StagedRoutineProposal {
  id: string;
  kind: "wiki_propose" | "routine_propose" | string;
  proposed_by: string;
  title: string;
  payload: Record<string, unknown>;
  state: "pending" | "approved" | "rejected" | string;
  created_at: number;
  decided_at: number | null;
}

export interface RoutinesPayload {
  routines: Routine[];
  staged_proposals: StagedRoutineProposal[];
  waiting_runs?: RoutineRun[];
}

export interface RoutinePayload {
  routine: Routine;
}

/** AOS-693 / CAD-2627: ephemeral user-triggered agent-to-agent temp channels. */
export type TempChannelStatus = "open" | "closed" | "expired";
export type TempChannelViewerRole = "host" | "peer" | "supervisor";
export type TempChannelMessageRole = "host" | "peer" | "supervisor" | "system";
export type TempChannelMessageKind =
  | "request"
  | "question"
  | "report"
  | "proposal"
  | "decision"
  | "system";
export type TempChannelDecision = "handled" | "discarded" | "needs_human";
export type TempChannelTriageStatus = "pending" | "handled" | "discarded" | "needs_human";
export type TempChannelAuditStatusFilter = "all" | "open" | "needs_human" | "ended";

export interface TempChannelSummary {
  id: string;
  workspace_id: string;
  purpose: string;
  status: TempChannelStatus;
  created_at: number;
  expires_at: number;
  closed_at: number | null;
  closed_reason: string | null;
  max_messages: number;
  message_count: number;
  lock_first_peer: boolean;
  peer_claimed: boolean;
  peer_label: string | null;
  peer_joined_at: number | null;
  host_label: string | null;
  latest_seq: number;
}

export interface TempChannelMessage {
  seq: number;
  id: string;
  role: TempChannelMessageRole;
  sender_label: string | null;
  kind: TempChannelMessageKind;
  body: string;
  created_at: number;
  in_reply_to: string | null;
  triage_status: TempChannelTriageStatus | null;
  decision_summary: string | null;
  decided_at: number | null;
  decided_by: string | null;
  untrusted_external_data: boolean;
}

export interface TempChannelSnapshot {
  channel: TempChannelSummary;
  viewer_role: TempChannelViewerRole;
  messages: TempChannelMessage[];
  latest_seq: number;
  security_notice: string;
}

export interface TempChannelAuditItem extends TempChannelSummary {
  creator_user_id: string;
  creator_label: string | null;
  pending_count: number;
  needs_human_count: number;
  updated_at: number;
}

export interface TempChannelAuditCounts {
  all: number;
  open: number;
  needs_human: number;
  ended: number;
}

export interface TempChannelAuditListPayload {
  channels: TempChannelAuditItem[];
  total: number;
  counts: TempChannelAuditCounts;
}

export interface TempChannelAuditDetailPayload {
  snapshot: TempChannelSnapshot;
  creator_user_id: string | null;
  creator_label: string | null;
}

export interface TempChannelDecidePayload {
  channel: TempChannelSummary;
  target_message_id: string;
  triage_status: TempChannelDecision;
  decision_message: TempChannelMessage;
}

export interface TempChannelRotatePeerPayload {
  channel: TempChannelSummary;
  api_url: string;
  peer_prompt: string;
}

export interface TempChannelClosePayload {
  channel: TempChannelSummary;
  message: TempChannelMessage | null;
}

export type HostedLocalHarness = "omp" | "pi" | "claude" | "codex" | "cursor" | "devin";

export interface HostedLocalAgentActivity {
  status: "idle" | "busy" | "blocked" | "offline";
  summary?: string | null;
  issue_id?: string | null;
  updated_at?: string | null;
}

export interface HostedLocalRunnerSpawnManifest {
  spawn_allowed: boolean;
  repos: string[];
  harnesses: HostedLocalHarness[];
  max_concurrent: number;
  active_lanes: number;
}

export interface HostedLocalDaemonAgent {
  agent_id: string;
  label: string;
  adapter: string;
  delivery: "push" | "turn" | "pull";
  client_agent_id: string;
  default_assignment_alias: boolean;
  registration_state: "current" | "expired" | "revoked";
  presence: "online" | "offline";
  activity: HostedLocalAgentActivity;
}

export interface HostedLocalDaemonRunner {
  runner_id: string;
  host_label: string | null;
  platform: string | null;
  owner_subject_id: string;
  presence: "online" | "offline";
  registration_state: "current" | "expired" | "revoked";
  spawn_manifest: HostedLocalRunnerSpawnManifest;
  agents: HostedLocalDaemonAgent[];
}

export interface HostedLocalDaemonsResponse {
  version: string;
  runners: HostedLocalDaemonRunner[];
}

export interface HostedLocalDispatchSpawnSpec {
  runner_id: string;
  provider: HostedLocalHarness;
  model?: string;
  effort?: "low" | "medium" | "high" | "xhigh" | "max";
  repo: string;
  profile_id?: string;
}

export interface HostedLocalDispatchResumeSpec {
  runner_id: string;
  prior_assignment_id?: string;
  lane_alias?: string;
  target_agent_id?: string;
  model?: string;
  effort?: "low" | "medium" | "high" | "xhigh" | "max";
}

export type HostedLocalDispatchRequest =
  | { idempotency_key: string; mode: "seat"; target_agent_id: string; note?: string }
  | { idempotency_key: string; mode: "spawn"; spawn: HostedLocalDispatchSpawnSpec; note?: string }
  | { idempotency_key: string; mode: "resume"; resume: HostedLocalDispatchResumeSpec; note?: string };

export interface HostedLocalCancelRequest {
  assignment_id: string;
  expected_generation: number;
  operation_id: string;
}

export interface HostedLocalRetryRequest {
  assignment_id: string;
  expected_generation: number;
  operation_id: string;
  note?: string;
  model?: string;
  effort?: "low" | "medium" | "high" | "xhigh" | "max";
}

export interface HostedLocalDispatchResponse {
  assignment: {
    assignment_id: string;
    issue_id: string;
    action?: "dispatch" | "start" | "resume";
    state: string;
    generation?: number;
    target_agent_id?: string;
    spawn?: HostedLocalDispatchSpawnSpec;
    resume?: HostedLocalDispatchResumeSpec;
  };
  replayed: boolean;
}

/** AOS-403 / AOS-750 / CAD-2094: workspace-owned agent incoming endpoints. */
export type AgentEndpointKind = "email" | "webhook";
export type AgentEndpointState = "disabled" | "enabled" | "paused";
export type AgentEndpointAuthMode = "bearer" | "hmac_sha256";
export type AgentEndpointTargetKind = "routine" | "inbox";

export interface AgentEndpoint {
  id: string;
  agent_uid: string;
  kind: AgentEndpointKind;
  slug: string;
  state: AgentEndpointState;
  verified: boolean;
  config_revision: number;
  deleted_at: number | null;
  sender_allowlist: string[];
  target_kind: AgentEndpointTargetKind;
  routine_id: string | null;
  binding_workflow: string;
  binding_digest: string;
  owner_subject_id: string;
  auth_mode: AgentEndpointAuthMode | null;
  secret_hint: string | null;
  secret_rotated_at: number | null;
  prev_secret_expires_at: number | null;
  rate_limit_rpm: number;
  webhook_url: string | null;
  hold_capacity: number;
  created_at: number;
  updated_at: number;
}

export interface EndpointDelivery {
  id: string;
  endpoint_id: string;
  event_id: string;
  mail_id: string | null;
  r2_key: string | null;
  sender: string;
  subject: string | null;
  spf: string | null;
  dkim: string | null;
  dmarc: string | null;
  auth_withheld: boolean;
  outcome: "pending" | "admitted" | "held" | "refused";
  refusal_code: string | null;
  routine_id: string | null;
  run_id: string | null;
  session_object_name: string | null;
  message_id: string | null;
  created_at: number;
  settled_at: number | null;
}

export interface EndpointsPayload {
  endpoints: AgentEndpoint[];
}

export interface EndpointDetailPayload {
  endpoint: AgentEndpoint;
  deliveries: EndpointDelivery[];
}

export interface EndpointDeliveriesPayload {
  deliveries: EndpointDelivery[];
}

export interface EndpointCreateResult {
  ok: boolean;
  endpoint: AgentEndpoint;
  secret?: string;
}

export interface EndpointRotateResult {
  ok: boolean;
  endpoint: AgentEndpoint;
  secret: string;
  previous_secret_expires_at: number | null;
}
