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
