import { useEffect, useSyncExternalStore } from "react";
import type { AgentFeedItem, HostedLocalAssignmentTodo, NeedsMe, Overview } from "../../lib/types";
import { onPrivateSessionReset } from "../../lib/privateSession";
import { needFingerprint, todoSplit, type HomeNeed } from "./needs";
import { coveredAttentionIssueIds, dedupeAttentionFeedItems } from "./railModel";
import type { ManagedDeliveryActivity } from "./useManagedDeliveryActivity";

/**
 * What the operator did to To do cards before the server's overview
 * catches up (CAD-1273): hidden (snoozed or dismissed), decided, "Fix it"
 * sending and sent. One store outside the rail so the sidebar badge counts
 * the same cards the list shows, and a slide-over that closes and
 * reopens keeps a sent (or sending) card from offering "Fix it" again.
 *
 * The server merges every cause for one subject into one row, so a key
 * can stay listed while the need behind it changes. Each entry therefore
 * records the row's fingerprint (`needFingerprint`) and only applies to a
 * row that still has it. Nothing is persisted.
 *
 * The overview is not read while the operator is off Home, so a decided or
 * sent mark also belongs to one visit: a new mount of the rail drops it. A
 * sent mark records the visit current when the send completes. A send in
 * flight is not scoped, so a remount mid-send cannot send twice.
 */
export interface TodoLocal {
  hidden: ReadonlyMap<string, string>;
  done: ReadonlyMap<string, { fp: string; text: string }>;
  sent: ReadonlyMap<string, string>;
  sending: ReadonlyMap<string, string>;
  decidedRoutines: ReadonlySet<string>;
  reviewedLocalAssignments: ReadonlyMap<string, string>;
  /** Counts mounts of the Home rail; see `scope`. */
  visit: number;
}

export type OverviewRoutines = Pick<
  Overview,
  "routine_needs" | "routine_proposals" | "routine_step_holds" | "local_assignment_todos"
>;

const LOCAL_REVIEWED_STORAGE_KEY = "cadence.home.reviewed_local_assignments.v1";

function loadReviewedLocalAssignments(): ReadonlyMap<string, string> {
  try {
    if (typeof localStorage === "undefined") return new Map();
    const raw = localStorage.getItem(LOCAL_REVIEWED_STORAGE_KEY);
    if (!raw) return new Map();
    const parsed = JSON.parse(raw) as unknown;
    if (!Array.isArray(parsed)) return new Map();
    const out = new Map<string, string>();
    for (const pair of parsed) {
      if (Array.isArray(pair) && typeof pair[0] === "string" && typeof pair[1] === "string") {
        out.set(pair[0], pair[1]);
      }
    }
    return out;
  } catch {
    return new Map();
  }
}

function saveReviewedLocalAssignments(map: ReadonlyMap<string, string>) {
  try {
    if (typeof localStorage === "undefined") return;
    if (map.size === 0) localStorage.removeItem(LOCAL_REVIEWED_STORAGE_KEY);
    else localStorage.setItem(LOCAL_REVIEWED_STORAGE_KEY, JSON.stringify([...map.entries()]));
  } catch {
    // Best-effort client persistence only.
  }
}

export function localAssignmentFingerprint(item: Pick<HostedLocalAssignmentTodo, "issue_id" | "assignment">): string {
  const { assignment } = item;
  return `${assignment.assignment_id ?? item.issue_id}:${assignment.generation ?? 0}:${assignment.state}`;
}

const empty = (visit = 0, reviewed = loadReviewedLocalAssignments()): TodoLocal => ({
  hidden: new Map(),
  done: new Map(),
  sent: new Map(),
  sending: new Map(),
  decidedRoutines: new Set(),
  reviewedLocalAssignments: reviewed,
  visit,
});
let state: TodoLocal = empty();
const listeners = new Set<() => void>();

function set(next: TodoLocal) {
  state = next;
  for (const fn of listeners) fn();
}

/** The fingerprint a decided or sent mark records: the need, within one visit to Home. */
const scope = (need: HomeNeed, visit: number) => `${needFingerprint(need)}|visit ${visit}`;

const mark = (m: ReadonlyMap<string, string>, need: HomeNeed, fp = needFingerprint(need)) => new Map(m).set(need.key, fp);
const unmark = (m: ReadonlyMap<string, string>, need: HomeNeed) => {
  const next = new Map(m);
  if (next.get(need.key) === needFingerprint(need)) next.delete(need.key);
  return next;
};

export const hideTodo = (need: HomeNeed) => set({ ...state, hidden: mark(state.hidden, need) });
export const doneTodo = (need: HomeNeed, text: string) =>
  set({ ...state, done: new Map(state.done).set(need.key, { fp: scope(need, state.visit), text }) });
export const sendingTodo = (need: HomeNeed) => set({ ...state, sending: mark(state.sending, need) });
/** A send ended: success marks the card sent, failure leaves it idle. */
export const settleTodo = (need: HomeNeed, ok: boolean) =>
  set({ ...state, sending: unmark(state.sending, need), sent: ok ? mark(state.sent, need, scope(need, state.visit)) : state.sent });
export const decideRoutine = (id: string) => {
  if (state.decidedRoutines.has(id)) return;
  const next = new Set(state.decidedRoutines);
  next.add(id);
  set({ ...state, decidedRoutines: next });
};

export const markLocalAssignmentReviewed = (item: Pick<HostedLocalAssignmentTodo, "issue_id" | "assignment">) => {
  const fp = localAssignmentFingerprint(item);
  if (state.reviewedLocalAssignments.get(item.issue_id) === fp) return;
  const next = new Map(state.reviewedLocalAssignments);
  next.set(item.issue_id, fp);
  saveReviewedLocalAssignments(next);
  set({ ...state, reviewedLocalAssignments: next });
};

export const isLocalAssignmentReviewed = (
  local: TodoLocal,
  item: Pick<HostedLocalAssignmentTodo, "issue_id" | "assignment">,
): boolean => local.reviewedLocalAssignments.get(item.issue_id) === localAssignmentFingerprint(item);

const has = (m: ReadonlyMap<string, string>, need: HomeNeed, fp = needFingerprint(need)) => m.get(need.key) === fp;

/** The Home rail mounted: decided and sent marks of an earlier visit no longer apply. */
export const beginTodoVisit = () => set({ ...state, visit: state.visit + 1 });

/** The marks that still apply to this row. */
export function marksFor(local: TodoLocal, need: HomeNeed) {
  const d = local.done.get(need.key);
  return {
    hidden: has(local.hidden, need),
    doneText: d && d.fp === scope(need, local.visit) ? d.text : undefined,
    sent: has(local.sent, need, scope(need, local.visit)),
    sending: has(local.sending, need),
  };
}

/** A card the operator already hid or decided: it left the list and the count. */
export const isSettled = (local: TodoLocal, need: HomeNeed) => {
  const m = marksFor(local, need);
  return m.hidden || m.doneText !== undefined;
};

function routineIds(routines: OverviewRoutines | null | undefined): string[] {
  if (!routines) return [];
  return [
    ...(routines.routine_needs ?? []).map((r) => r.id),
    ...(routines.routine_proposals ?? []).map((p) => p.id),
    ...(routines.routine_step_holds ?? []).map((run) => run.id),
  ];
}

export function pendingRoutineCount(routines: OverviewRoutines | null | undefined, local: TodoLocal): number {
  return routineIds(routines).filter((id) => !local.decidedRoutines.has(id)).length;
}

export function pendingLocalAssignmentCount(
  items: readonly HostedLocalAssignmentTodo[] | null | undefined,
  local: TodoLocal,
): number {
  if (!items || items.length === 0) return 0;
  return items.filter((item) => !isLocalAssignmentReviewed(local, item)).length;
}

/** Forget reviewed local assignment marks whose issue disappeared or changed state/generation. */
export function reconcileLocalAssignments(items: readonly HostedLocalAssignmentTodo[]) {
  if (state.reviewedLocalAssignments.size === 0) return;
  const byIssue = new Map(items.map((item) => [item.issue_id, localAssignmentFingerprint(item)]));
  const kept = new Map(
    [...state.reviewedLocalAssignments].filter(([issueId, fp]) => byIssue.get(issueId) === fp),
  );
  if (kept.size === state.reviewedLocalAssignments.size) return;
  saveReviewedLocalAssignments(kept);
  set({ ...state, reviewedLocalAssignments: kept });
}

/** Forget decided routine marks whose IDs are no longer in the overview. */
export function reconcileRoutines(ids: readonly string[]) {
  if (state.decidedRoutines.size === 0) return;
  const live = new Set(ids);
  const kept = new Set([...state.decidedRoutines].filter((id) => live.has(id)));
  if (kept.size === state.decidedRoutines.size) return;
  set({ ...state, decidedRoutines: kept });
}

/** Forget entries whose row is gone or has changed, so a returning need starts fresh. */
export function reconcileTodo(current: readonly HomeNeed[]) {
  const by = new Map(current.map((n) => [n.key, n]));
  const keep = <V>(m: ReadonlyMap<string, V>, pick: (v: V) => string, fpOf: (n: HomeNeed) => string) =>
    new Map([...m].filter(([k, v]) => { const n = by.get(k); return !!n && fpOf(n) === pick(v); }));
  const here = (n: HomeNeed) => scope(n, state.visit);
  const next: TodoLocal = {
    hidden: keep(state.hidden, (v) => v, needFingerprint),
    done: keep(state.done, (v) => v.fp, here),
    sent: keep(state.sent, (v) => v, here),
    sending: keep(state.sending, (v) => v, needFingerprint),
    decidedRoutines: state.decidedRoutines,
    reviewedLocalAssignments: state.reviewedLocalAssignments,
    visit: state.visit,
  };
  const same = (a: ReadonlyMap<string, unknown>, b: ReadonlyMap<string, unknown>) => a.size === b.size;
  if (same(next.hidden, state.hidden) && same(next.done, state.done) && same(next.sent, state.sent) && same(next.sending, state.sending)) return;
  set(next);
}

/** Clears private To do decisions without reusing an earlier visit. */
export const resetTodoLocal = () => {
  saveReviewedLocalAssignments(new Map());
  set(empty(state.visit, new Map()));
};

onPrivateSessionReset(resetTodoLocal);

export function useTodoLocal(): TodoLocal {
  return useSyncExternalStore(
    (fn) => {
      listeners.add(fn);
      return () => listeners.delete(fn);
    },
    () => state,
  );
}

/** The sidebar's Home badge uses the same pending managed actions as the rail. */
export function useHomeCount(
  rows: NeedsMe[] | null | undefined,
  staged = 0,
  routines?: OverviewRoutines | null,
  managedDelivery?: ManagedDeliveryActivity,
  feedItems?: readonly AgentFeedItem[] | null,
): number {
  const local = useTodoLocal();
  const needs = rows ? todoSplit(rows).todo : null;
  const sig = needs?.map((n) => `${n.key}\t${needFingerprint(n)}`).join("\n") ?? null;
  const ids = routines ? routineIds(routines) : null;
  const routineSig = ids ? ids.join("\n") : null;
  const localAssignments = routines?.local_assignment_todos ?? null;
  const localSig =
    localAssignments?.map((item) => `${item.issue_id}\t${localAssignmentFingerprint(item)}`).join("\n") ??
    null;
  // `sig` stands for `needs`: re-run only when a key or fingerprint changes.
  useEffect(() => {
    if (needs) reconcileTodo(needs);
  }, [sig]);
  useEffect(() => {
    if (ids) reconcileRoutines(ids);
  }, [routineSig]);
  useEffect(() => {
    if (localAssignments) reconcileLocalAssignments(localAssignments);
  }, [localSig]);
  const isNeedSettled = (need: HomeNeed) =>
    isSettled(local, need) ||
    (need.action.type === "merge" &&
      managedDelivery?.replaces(need.action.issue, need.action.pr, need.action.sha) === true);
  const activeNeeds = (needs ?? []).filter((need) => !isNeedSettled(need));
  const activeLocalAssignments = (localAssignments ?? []).filter(
    (item) => !isLocalAssignmentReviewed(local, item),
  );
  const coveredIssueIds = feedItems?.length
    ? coveredAttentionIssueIds({
        needs: activeNeeds,
        localAssignments: activeLocalAssignments,
        deliveryCards: managedDelivery?.cards,
      })
    : undefined;
  const feedAttentionCount = feedItems?.length
    ? dedupeAttentionFeedItems(feedItems, {
        coveredIssueIds,
        skipItem: (item) =>
          item.state === "action_required" &&
          item.operator_action?.kind === "delivery_enqueue" &&
          managedDelivery?.replaces(
            item.ticket_id,
            item.pr_ref,
            item.operator_action?.head_sha ?? item.head_sha,
          ) === true,
      }).length
    : 0;
  // Staged decisions (CAD-2186), pending routines (CAD-2317), local assignments, and uncovered feed items count together.
  return (
    activeNeeds.length +
    (managedDelivery?.pendingCount ?? 0) +
    staged +
    pendingRoutineCount(routines, local) +
    activeLocalAssignments.length +
    feedAttentionCount
  );
}
