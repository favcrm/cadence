import type * as Api from "../generated/board-api";
import type { HostedLocalDispatchResumeSpec, HostedLocalDispatchSpawnSpec } from "./localDaemon";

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
  project?: string;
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
