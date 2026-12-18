import type { AvatarLook, MasterIdentity } from "../types";

export interface HostedStepUpVerified {
  ok: true;
  authenticated_at: number;
  fresh_until: number;
}

export type ApproveCardState =
  | "ready"
  | "needs_1"
  | "needs_n"
  | "merging"
  | "merged"
  | "head_moved"
  | "ejected"
  | "unavailable";

export interface GateChecklistItem {
  id: string;
  label: string;
  status: "pass" | "fail" | "pending" | "info";
  summary: string;
}

export interface HostedCheckProof {
  context: string;
  workflow_path: string;
  run_url: string;
}

export interface HostedCountedVerdict {
  kind?: string;
  outcome?: string;
  note_id?: string;
  reviewer?: string;
  principal?: string;
  github_login?: string | null;
  identity_source?: string;
  head_sha?: string;
  recorded_at?: string | number;
  risk?: string | null;
  summary?: string | null;
}

export type ApprovalRequestAction = "approve" | "enqueue" | "accept-revise";
export type ApprovalRequestState = "pending" | "approved" | "rejected" | "expired" | "superseded";

export interface HostedApprovalRequest {
  id: string;
  short_code: string;
  project: string;
  issue: string;
  repo: string;
  pr: number;
  head: string;
  actions: ApprovalRequestAction[];
  summary: string;
  requested_by: string;
  state: ApprovalRequestState;
  created_at: number;
  expires_at: number;
  decided_at: number | null;
  decided_by: string | null;
  url?: string;
  result?: unknown;
}

export interface HostedManagedReview {
  phase: "not_started" | "reviewing" | "changes_requested" | "waiting_for_gate" | "ready_for_approval" | "ready_to_queue" | "queue_unconfirmed" | "queue_unavailable" | "merge_requested" | "queued" | "merged" | "unavailable" | (string & {});
  slots: { key: string; label: string; status: "waiting" | "queued" | "running" | "pass" | "revise" | "blocked" | (string & {}); at: number | null }[];
}

export interface HostedReviewReceipt {
  ok: true;
  run_id: string;
  duplicate: boolean;
  jobs: unknown[];
}

export interface ApproveCardView {
  ok: true;
  project: string;
  issue: string;
  repo: string;
  pr: number;
  title: string;
  pr_url: string;
  state: ApproveCardState;
  headline: string;
  progress_stage: "checks" | "approved" | "in_queue" | "merged" | null;
  can_approve_and_merge: boolean;
  can_revoke: boolean;
  can_send_back: boolean;
  step_up_fresh: boolean;
  checklist: GateChecklistItem[];
  managed_review?: HostedManagedReview;
  details: {
    head_sha: string;
    live_head_sha?: string;
    base_ref: string;
    base_sha: string;
    merge_base_sha: string | null;
    delivery_class: string;
    policy_digest: string | null;
    approval_kind: string | null;
    approval_id: string | null;
    evidence_id: string | null;
    reasons: string[];
    check_proofs: HostedCheckProof[];
    counted_verdicts: HostedCountedVerdict[];
    pr_body_excerpt?: string | null;
    changed_files?: { path: string; status: string }[];
    changed_lines?: number | null;
    browser_qa_excerpt?: { author: string | null; url: string | null; body: string } | null;
  };
}

export interface HostedMergeReceipt {
  ok: true;
  state: "merging";
  approval_id: string | null;
  evidence_id: string;
  recorded_via: string | null;
  board_revocable: boolean;
  queued: boolean;
  auto_merge_enabled: boolean;
  comment_url: string | null;
}

export interface HostedSendBackReceipt {
  ok: true;
  state: "sent_back";
  issue: string;
  ticket: unknown;
  outcome?: "stopped" | "already_merged" | "dequeue_unavailable";
}

export interface HostedStepUpChallenge {
  challenge_id: string;
  expires_at: number;
  email_hint: string;
}

/** CAD-1485: `POST /api/member-assistant/state` — the member's assistant
 *  binding (daemon-owned `to_json`) plus the bound conversation id. */
export interface MemberAssistState {
  assistant: {
    org: string;
    sub: string;
    assistant_id: string;
    alias: string;
    conversation_id: string | null;
    state: string;
    bootstrap_state?: string | null;
    authority_rev?: number;
    created?: number;
    updated?: number;
    /** CAD-1817: the binding's committed identity. `name`/`tone` null
     *  mean unset; `look` is always a canonical catalog slug; `revision`
     *  is the binding's integer bootstrap revision. An unreadable
     *  identity fails the read rather than silently reporting unset. */
    identity: MemberAssistantIdentity;
  };
  conversation_id: string | null;
}

/** The private assistant's committed identity projection. User address
 *  and preferences are deliberately absent — they stay private and are
 *  not part of the displayed identity. */
export interface MemberAssistantIdentity {
  name: string | null;
  tone: string | null;
  look: AvatarLook;
  revision: number;
}

export type MemberAssistProfileAction = "update" | "complete" | "defer" | "resume";

/** CAD-2269 / AOS-570: `POST /api/member-assistant/profile` — zero-token
 *  fenced update of the signed-in subject's personal assistant identity
 *  (`name`, `look`) and `bootstrap_state` lifecycle. */
export interface MemberAssistProfileRequest {
  expected_revision: number;
  action: MemberAssistProfileAction;
  name?: string;
  tone?: string;
  look?: AvatarLook;
  /** CAD-2354: the member's own instructions; blank clears, omitted keeps. */
  instructions?: string;
  /** Personal assistant workspace skills; omitted keeps. */
  skills?: string[];
  /** Personal assistant opt-in tool groups (owner-only); omitted keeps. */
  enabled_tools?: string[];
}

/** CAD-2354: `POST /api/master/instructions` (owners) and
 *  `POST /api/member-assistant/instructions` (the caller). The workspace
 *  revision is a decimal string, the personal one a number. */
export interface InstructionsRead<R> {
  instructions: string | null;
  revision: R;
  built_in_instruction_tokens?: number;
  skills?: string[];
  enabled_tools?: string[];
}

export interface MemberAssistProfileResult extends MemberAssistState {
  action: MemberAssistProfileAction;
  skills?: string[];
  enabled_tools?: string[];
  applies: "next_turn";
}

/** `POST /api/master/identity` (CAD-1817): the proven operator's
 *  workspace-identity edit. Only the supplied fields change; an empty
 *  string clears `name`/`tone`. */
export interface MasterIdentityUpdate {
  expected_revision: string;
  name?: string;
  tone?: string;
  look?: AvatarLook;
  /** CAD-2354: the company instructions; blank clears, omitted keeps. */
  instructions?: string;
}

/** The committed result and when it takes effect for the coordinator. */
export interface MasterIdentityUpdateResult {
  identity: MasterIdentity;
  applies: "next_turn";
}

/** The member's bound assistant history, with opaque page positions. */
export interface MemberAssistHistory {
  conversation: { id: string; alias: string };
  entries: unknown[];
  cursor: string | null;
  before_cursor: string | null;
  more_before: boolean | null;
  more_after: boolean | null;
}

/** `POST /api/member-assistant/send` receipt: the accepted message id and
 *  queue state. `queued`/`attention` tell the truth when the assistant's
 *  endpoint could not start — the row stays queued, never a fabricated
 *  reply. */
export interface MemberAssistSend {
  message: string;
  state: string;
  duplicate?: boolean;
  queued?: boolean;
  attention?: string;
}

/** CAD-2834: one editable personal-assistant context file (`SOUL.md`, `USER.md`, `MEMORY.md`). */
export interface MemberAssistantMemoryFile {
  target: string;
  text: string;
  sha: string;
  line_count: number;
  cap?: number;
}

/** CAD-2834: one `memory/<slug>.md` topic file. */
export interface MemberAssistantMemoryTopic {
  slug: string;
  target: string;
  text: string;
  sha: string;
  line_count: number;
}

/** CAD-2834: one `.memory-history.jsonl` row exposed to the member UI. */
export interface MemberAssistantMemoryHistoryEntry {
  id: string;
  at: string;
  op: string;
  target: string;
  actor: string;
  turn_id: string;
  before_exists: boolean;
  before_sha: string;
  after_sha: string;
  added: string[];
  removed: string[];
  undone_by?: string | null;
}

/** CAD-2834: `POST /api/member-assistant/memory-get` response. */
export interface MemberAssistantMemorySnapshot {
  files: MemberAssistantMemoryFile[];
  topics: MemberAssistantMemoryTopic[];
  history: MemberAssistantMemoryHistoryEntry[];
  applies: "next_turn";
}

export interface MemberAssistantMemoryEditRequest {
  target: string;
  content: string;
  expected_sha?: string;
}

export interface MemberAssistantMemoryEditResult {
  target: string;
  sha: string;
  history_id: string;
  applies: "next_turn";
}

export interface MemberAssistantMemoryUndoResult {
  undone: string;
  undo_history_id: string;
  op: string;
  target: string;
  sha: string;
  revision_sha: string;
  applies: "next_turn";
}

export type MorningBriefScheduleDays = "weekdays" | "daily";

export interface MemberAssistantMorningBrief {
  enabled: boolean;
  time: string;
  days: MorningBriefScheduleDays;
  timezone: string;
  is_default: boolean;
  next_due_at: number | null;
  last_sent_date: string | null;
}

export interface MemberAssistantMorningBriefResult {
  brief: MemberAssistantMorningBrief;
}

export interface MemberAssistantMorningBriefSetRequest {
  enabled?: boolean;
  time?: string;
  days?: MorningBriefScheduleDays;
}

export interface TenderReview {
  reference: string;
  revision: number;
  status: "needs_input" | "stale" | "ready";
  can_update: boolean;
  actions: {
    id: string;
    kind: "rate" | "declaration" | "submission" | "payment" | "source";
    status: "open" | "verified" | "stale";
    label: string;
    owner: string;
    evidence: string;
    source?: { path: string; rev: string };
    line?: number;
  }[];
  files: { presentation: string; quotation: string; checklist: string };
  summary?: {
    deadline: { date: string; time: string; source: string };
    base: { currency: string; amount: string | null };
    payment: { status: "sourced" | "unresolved"; text: string };
    optional_unpriced: number;
    change: { kind: "initial" } | { kind: "regenerated" } | { kind: "rate" | "declaration"; label: string };
  };
}

export type TenderReviewCommand =
  | { revision: number; action: "confirm_rate"; line: number; rate: string; evidence: string }
  | { revision: number; action: "confirm_declaration"; file: string; signed: true };

export interface MasterPermissionRequest {
  id: string;
  command: string;
  cwd: string;
  reason: string;
  risk: string;
  status: string;
  decision_label?: string;
  expires_at: number;
  prefix: string[] | null;
}

export interface MasterPermissionRule {
  id: string;
  effect: "allow" | "deny";
  scope: "exact" | "prefix";
  argv: string[];
  tail: string[];
  cwd: string;
  by: string;
  at: number;
}

/** Recorded owner handoff for the current personal assignment, never a Git-author guess. */
export interface AssignmentContext {
  kind: "assigned" | "initial_owner";
  actor: string;
  at: string;
  self_assigned: boolean;
}

/** One My work queue row (CAD-1703): what a card renders, not the full board card. */
export interface MyWorkIssue {
  id: string;
  project: string;
  title: string;
  status: string;
  priority: string;
  blocked: boolean;
  blocked_reason: string | null;
  container: boolean;
  checks: { done: number; total: number };
  counts: { comments: number };
  created: string;
  /** Last recorded activity (status/owner change, comment or creation). */
  updated: string | null;
}

/** One page of `GET /api/my-work`. `counts` cover every filter except the tab. */
export interface MyWorkPayload {
  owner: string;
  issues: MyWorkIssue[];
  total: number;
  next_cursor: string | null;
  counts: { active: number; done: number; dropped: number; all: number };
  status_counts: Record<string, number>;
  /** Projects the caller has any issue in — the project filter's options. */
  projects: string[];
}

/** `GET /api/my-work/issues/<ID>` — whether the issue is still the caller's. */
export interface MyWorkMembership {
  owner: string;
  id: string;
  assigned: boolean;
  assignment: AssignmentContext | null;
}
