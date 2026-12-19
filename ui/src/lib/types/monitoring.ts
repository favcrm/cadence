import type { IssueAssignmentRow } from "../types";
import type { Routine, RoutineRun, StagedRoutineProposal } from "./routinesAndChannels";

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
