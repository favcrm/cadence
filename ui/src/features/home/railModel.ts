import type {
  Agent,
  AgentFeedItem,
  DocumentFollowUp,
  HostedLocalAssignmentTodo,
  Routine,
  RoutineRun,
  StagedRoutineProposal,
} from "../../lib/types";
import type { TemplateSummary } from "../templates/templatesApi";
import {
  externalToolReceipt,
  hasPendingExternalUncertainty,
  priceStatus,
  isExternalToolDecision,
  isLegacyExternalRequest,
  type StagedOutcome,
  type StagedWrite,
} from "../decisions/stagedWrite";
import type { AgentUpdate } from "./agentUpdateModel";
import { feedBucketForState } from "./feedRailModel";
import type { HomeNeed } from "./needs";

export type TodoCategory = "all" | "approvals" | "reviews" | "blocked";
export type TodoCategoryKey = Exclude<TodoCategory, "all">;
export type FeedCategory = "all" | "action" | "working" | "uploaded" | "completed" | "external";
export type FeedCategoryKey = Exclude<FeedCategory, "all">;
export type RailTone = "warn" | "info" | "ok" | "fail" | "muted";

export interface TodoPresentation {
  tone: Exclude<RailTone, "ok">;
  kindLabel: string;
  cueLabel: string;
  sourceLabel: string;
}

export const TODO_CATEGORY_ORDER: readonly { key: TodoCategoryKey; label: string }[] = [
  { key: "approvals", label: "Approvals" },
  { key: "reviews", label: "Reviews" },
  { key: "blocked", label: "Blocked" },
];

export const FEED_CATEGORY_ORDER: readonly { key: FeedCategoryKey; label: string }[] = [
  { key: "action", label: "Action" },
  { key: "working", label: "Working" },
  { key: "uploaded", label: "Uploaded" },
  { key: "completed", label: "Completed" },
  { key: "external", label: "External" },
];

const APPROVAL_NEED_KINDS = new Set(["staged_write", "master_permission", "merge_decision", "approval"]);
const REVIEW_NEED_KINDS = new Set(["plan", "idea_plan", "question"]);

const INLINE_QUICK_KINDS = new Set<StagedWrite["kind"]>([
  "app_call",
  "connected_effect",
  "custom_mcp_effect",
  "create_issue",
  "cadence_cli",
]);

/** App/connection group key for grouping pending staged approvals in Activity. */
export function stagedApprovalGroupKey(write: Pick<StagedWrite, "app" | "connected" | "customMcp">): string {
  const custom = write.customMcp?.connectionName?.trim();
  if (custom) return custom;
  const toolkit = write.connected?.preview?.toolkitLabel?.trim() || write.connected?.toolkit?.trim();
  if (toolkit) return toolkit;
  const app = write.app?.trim();
  return app || "Workspace";
}

/** True only for simple, non-consent, non-batch, non-destructive pending staged writes safe for inline action. */
export function isInlineQuickApprovable(
  write: StagedWrite,
  externalApprovalReceipts: boolean,
): boolean {
  if (write.status !== "pending") return false;
  if (!INLINE_QUICK_KINDS.has(write.kind)) return false;
  if (write.customMcp?.activity?.priceReview !== undefined) return false;
  if ((write.consent?.length ?? 0) > 0 || write.canAlwaysGrant === true) return false;
  if (isLegacyExternalRequest(write, externalApprovalReceipts)) return false;
  if (hasPendingExternalUncertainty(write)) return false;
  if (write.whatsapp?.destructive) return false;
  return true;
}

/** Concise primary verb label for an inline-approvable staged write. */
export function inlineApprovalVerb(write: Pick<StagedWrite, "kind" | "connected">): string {
  if (write.connected?.effect === "send") return "Send";
  if (write.connected?.effect === "draft") return "Draft";
  if (write.kind === "create_issue") return "Create";
  return "Approve";
}

/** Normalize raw HTTP+JSON provider errors and path-prefixed git errors into concise rail card titles. */
export function formatRailErrorTitle(raw: string): { title: string; detail?: string } {
  const trimmed = raw.trim();
  if (!trimmed) return { title: raw };

  const httpJson = /^(?:HTTP\s+)?(\d{3})\s+(\{[\s\S]*\})$/.exec(trimmed);
  if (httpJson) {
    try {
      const parsed = JSON.parse(httpJson[2]!) as Record<string, unknown>;
      const nested = typeof parsed.error === "object" && parsed.error !== null
        ? (parsed.error as Record<string, unknown>)
        : parsed;
      const msg = typeof nested.message === "string" ? nested.message.trim() : "";
      if (/credit balance is too low|insufficient.*credit|quota exceeded|billing/i.test(msg)) {
        return { title: "Provider credit balance too low", detail: msg };
      }
      if (msg) {
        const firstSentence = msg.split(/(?<=[.!?])\s+/)[0] ?? msg;
        const concise = firstSentence.length > 96 ? `${firstSentence.slice(0, 93).trimEnd()}…` : firstSentence;
        return { title: concise, detail: msg !== concise ? msg : undefined };
      }
      return { title: `Provider rejected request (HTTP ${httpJson[1]})` };
    } catch {
      // Fall through when JSON payload is truncated or malformed.
    }
  }

  if (/^'[^']*'\s+is not inside a git repository\b/i.test(trimmed) || /\bnot inside a git repository\b/i.test(trimmed)) {
    return { title: "Worktree is not inside a git repository", detail: trimmed };
  }

  return { title: raw };
}

/** Map one `HomeNeed` to its unified To do category pill. */
export function todoCategoryForNeed(need: Pick<HomeNeed, "kind">): TodoCategoryKey {
  if (APPROVAL_NEED_KINDS.has(need.kind)) return "approvals";
  if (REVIEW_NEED_KINDS.has(need.kind)) return "reviews";
  return "blocked";
}

/** Sort priority for unified To do cards: Approvals -> Reviews -> Blocked. */
export function todoPriorityRank(category: TodoCategoryKey): number {
  if (category === "approvals") return 0;
  if (category === "reviews") return 1;
  return 2;
}

/** Calm dot tone, short label, and right-footer cue for a `HomeNeed` card. */
export function todoPresentation(need: Pick<HomeNeed, "kind" | "agent" | "project" | "why">): TodoPresentation {
  const category = todoCategoryForNeed(need);
  const sourceLabel =
    need.agent ??
    (need.project && need.project !== "all" ? need.project : null) ??
    need.why ??
    "Workspace";
  if (category === "approvals") {
    return { tone: "warn", kindLabel: "Approval", cueLabel: "Review", sourceLabel };
  }
  if (category === "reviews") {
    return { tone: "info", kindLabel: "Review", cueLabel: "Review", sourceLabel };
  }
  return { tone: "fail", kindLabel: "Blocked", cueLabel: "Inspect", sourceLabel };
}

export interface LocalAssignmentPresentation {
  tone: "fail" | "info";
  statusLabel: string;
  cueLabel: string;
  sourceLabel: string;
  metaLabel: string;
  summaryText: string;
}

/** Strip internal session/profile tokens and duplicate segments from rail source subtitles. */
export function formatRailSourceLabel(raw: string | null | undefined, fallback = "Local runner"): string {
  const cleaned = (raw ?? "")
    .replace(/\bsession[-_][a-z0-9_-]{6,}\b/gi, "")
    .replace(/\bap_[a-z0-9_-]{6,}\b/gi, "");
  const parts: string[] = [];
  const seen = new Set<string>();
  for (const part of cleaned.split(/\s*[·|]\s*/)) {
    const seg = part.replace(/^[\s\-:]+|[\s\-:]+$/g, "").trim();
    if (!seg) continue;
    const key = seg.toLowerCase();
    if (seen.has(key)) continue;
    seen.add(key);
    parts.push(seg);
  }
  if (parts.length === 0) return fallback;
  if (parts.length === 1 && parts[0]!.toLowerCase() === "local" && fallback === "Local runner") {
    return fallback;
  }
  return parts.join(" · ");
}

/** Normalize an issue identifier for deduplication across overview and feed rows. */
export function normalizeIssueKey(id: string | null | undefined): string | null {
  const trimmed = id?.trim();
  return trimmed ? trimmed.toUpperCase() : null;
}

/** Collect issue identifiers already represented in Pending approval or Needs attention. */
export function coveredAttentionIssueIds(input: {
  needs?: readonly HomeNeed[];
  localAssignments?: readonly HostedLocalAssignmentTodo[];
  deliveryCards?: readonly { target: { issue: string }; placement: string }[];
}): Set<string> {
  const covered = new Set<string>();
  const add = (id: string | null | undefined) => {
    const key = normalizeIssueKey(id);
    if (key) covered.add(key);
  };
  for (const item of input.localAssignments ?? []) add(item.issue_id);
  for (const card of input.deliveryCards ?? []) {
    if (card.placement === "approval" || card.placement === "attention") add(card.target.issue);
  }
  for (const need of input.needs ?? []) {
    add(need.issue);
    const a = need.action;
    if (a.type === "plan") add(a.epic);
    else if (a.type === "idea" || a.type === "merge" || a.type === "answer") add(a.issue);
  }
  return covered;
}

/** Keep attention-bucket feed items while removing items already covered by higher-priority rows or earlier feed entries. */
export function dedupeAttentionFeedItems(
  items: readonly AgentFeedItem[] | null | undefined,
  options?: {
    coveredIssueIds?: ReadonlySet<string>;
    skipItem?: (item: AgentFeedItem) => boolean;
  },
): AgentFeedItem[] {
  if (!items || items.length === 0) return [];
  const seenIssues = new Set<string>(options?.coveredIssueIds ?? []);
  const result: AgentFeedItem[] = [];
  for (const item of items) {
    if (options?.skipItem?.(item)) continue;
    const isLive = !item.operator_action && feedBucketForState(item.state) === "live";
    if (isLive) continue;
    if (!item.operator_action && feedBucketForState(item.state) !== "attention") continue;
    const issueKey = normalizeIssueKey(item.ticket_id);
    if (issueKey) {
      if (seenIssues.has(issueKey)) continue;
      seenIssues.add(issueKey);
    }
    result.push(item);
  }
  return result;
}

/** Calm presentation for a hosted local assignment surfaced in Home -> To do. */
export function localAssignmentPresentation(item: HostedLocalAssignmentTodo): LocalAssignmentPresentation {
  const { assignment } = item;
  const isBlocked = item.category === "blocked";
  const statusLabel =
    assignment.state === "failed"
      ? "Failed · Local"
      : isBlocked
        ? "Blocked · Local"
        : "Review · Local";
  const sourceLabel = formatRailSourceLabel(item.runner_label ?? assignment.client_agent_id, "Local runner");
  const metaParts: string[] = [item.issue_id];
  if (typeof assignment.generation === "number") metaParts.push(`g${assignment.generation}`);
  const model = assignment.spawn?.model ?? assignment.resume?.model;
  if (model) metaParts.push(model);
  const summaryText =
    assignment.text?.trim() ||
    (isBlocked
      ? "Local worker requires retry or cancellation."
      : "Local worker finished and is awaiting owner review.");
  return {
    tone: isBlocked ? "fail" : "info",
    statusLabel,
    cueLabel: isBlocked ? "Inspect" : "Review",
    sourceLabel,
    metaLabel: metaParts.join(" · "),
    summaryText,
  };
}

export type UnifiedTodoItem =
  | { kind: "need"; key: string; category: TodoCategoryKey; need: HomeNeed }
  | { kind: "routine_step_hold"; key: string; category: "approvals"; run: RoutineRun }
  | { kind: "routine_proposal"; key: string; category: "approvals"; proposal: StagedRoutineProposal }
  | { kind: "waiting_routine"; key: string; category: "reviews"; routine: Routine }
  | { kind: "document"; key: string; category: "approvals"; doc: DocumentFollowUp }
  | { kind: "template"; key: string; category: "reviews"; template: TemplateSummary }
  | { kind: "local_assignment"; key: string; category: "blocked" | "reviews"; item: HostedLocalAssignmentTodo };

/** Stably sort all pending To do cards by urgency: Approvals -> Reviews -> Blocked. */
export function sortUnifiedTodos(items: readonly UnifiedTodoItem[]): UnifiedTodoItem[] {
  return items
    .map((item, index) => ({ item, index }))
    .sort((a, b) => todoPriorityRank(a.item.category) - todoPriorityRank(b.item.category) || a.index - b.index)
    .map(({ item }) => item);
}

/** Return the ordered To do categories that have at least one pending card. */
export function presentTodoCategories(
  items: readonly { category: TodoCategoryKey }[],
): { key: TodoCategoryKey; label: string; count: number }[] {
  return TODO_CATEGORY_ORDER.map((entry) => ({
    ...entry,
    count: items.filter((item) => item.category === entry.key).length,
  })).filter((entry) => entry.count > 0);
}

export function feedCategoriesForDecidedWrite(write: Pick<StagedWrite, "kind">): FeedCategoryKey[] {
  return isExternalToolDecision(write) ? ["completed", "external"] : ["completed"];
}

const UPLOAD_HINT = /\b(upload|uploaded|file|files|doc|document|wiki|template|deliverable|artifact|pdf|png|html|md)\b/i;
const EXTERNAL_HINT = /\b(send|sent|publish|published|external|email|whatsapp|webhook)\b/i;

export function feedCategoriesForUpdate(update: Pick<AgentUpdate, "label" | "text">): FeedCategoryKey[] {
  const hay = `${update.label} ${update.text}`;
  const out = new Set<FeedCategoryKey>();
  out.add(UPLOAD_HINT.test(hay) ? "uploaded" : "completed");
  if (EXTERNAL_HINT.test(hay)) out.add("external");
  return [...out];
}

export function feedCategoriesForAgent(
  agent: Pick<Agent, "running"> | null,
  hasActiveTasks: boolean,
  updates: readonly Pick<AgentUpdate, "label" | "text">[],
): FeedCategoryKey[] {
  const out = new Set<FeedCategoryKey>();
  if ((agent?.running ?? 0) > 0 || hasActiveTasks) out.add("working");
  for (const update of updates) {
    for (const category of feedCategoriesForUpdate(update)) out.add(category);
  }
  if (out.size === 0) out.add("completed");
  return [...out];
}

export function feedCategoriesForInfoNeed(need: Pick<HomeNeed, "kind" | "title">): FeedCategoryKey[] {
  const hay = `${need.kind} ${need.title}`;
  const out = new Set<FeedCategoryKey>();
  out.add(UPLOAD_HINT.test(hay) ? "uploaded" : "completed");
  if (EXTERNAL_HINT.test(hay)) out.add("external");
  return [...out];
}

export function countFeedCategories(
  entries: readonly { categories: readonly FeedCategoryKey[] }[],
): Record<FeedCategory, number> {
  const counts: Record<FeedCategory, number> = {
    all: entries.length,
    action: 0,
    working: 0,
    uploaded: 0,
    completed: 0,
    external: 0,
  };
  for (const entry of entries) {
    for (const category of entry.categories) counts[category] += 1;
  }
  return counts;
}

/** Shared summary copy for waiting routines in both the rail card and drawer. */
export function waitingRoutineReason(
  routine: Pick<Routine, "status" | "approval_drift" | "approved_rev" | "approved_sha256">,
  t: (english: string) => string,
): string {
  if (routine.status === "repoint_required") return t("Choose thread");
  if (routine.approval_drift && (routine.approved_rev !== null || routine.approved_sha256 !== null)) {
    return t("Playbook or script updated — approve to run");
  }
  return t("Approve routine before first run");
}

/** Shared status label for decided staged writes in Feed cards and the Feed drawer. */
export function decidedWriteStatusLabel(
  write: StagedWrite,
  outcome: StagedOutcome,
  t: (english: string) => string,
): string {
  if (write.kind === "action_batch" && write.batch) {
    if (write.batch.status === "denied") return t("Denied");
    if (write.batch.status === "completed") {
      return t("Completed · {done}/{total}")
        .replace("{done}", String(write.batch.completedCount))
        .replace("{total}", String(write.batch.totalCount));
    }
    if (write.batch.completedCount === 0) return t("Paused");
    return t("Partially applied · {done}/{total}")
      .replace("{done}", String(write.batch.completedCount))
      .replace("{total}", String(write.batch.totalCount));
  }
  const mcp = write.customMcp;
  if (mcp?.activity?.priceReview !== undefined) return priceStatus(write, t);
  if (mcp?.activity && outcome === "applied") return t(mcp.activity.completedLabel ?? "Completed");
  if (mcp && write.externalApprovalReceipts && outcome === "denied") return t("Not run");
  if (isExternalToolDecision(write)) {
    const receipt = externalToolReceipt(write);
    return t(receipt.execution ?? receipt.decision ?? (write.status === "pending" ? "Waiting" : "Decision not confirmed"));
  }
  if (outcome === "failed") return t("Did not apply");
  if (outcome === "unconfirmed") return t("Result not confirmed");
  if (outcome === "denied") return t("Denied");
  if (write.kind === "create_issue" && write.result?.ticket) return `${t("Created")} ${write.result.ticket}`;
  if (write.connected !== null) return t(write.connected.effect === "send" ? "Sent" : "Drafted");
  return t("Applied");
}
