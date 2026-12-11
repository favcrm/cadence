import type { MasterState } from "../../../lib/types";
import { stepSummary, type ThreadEntry } from "../../home/thread";

/** The turn bar's state, derived from the master state and this conversation's thread. */
export type TurnBarState =
  | { kind: "idle" }
  | { kind: "sending" }
  | { kind: "queued"; ahead: string; aheadConversation: string | null; cancelMessage: string | null }
  | {
      kind: "retrying";
      attempt: number | null;
      maxAttempts: number | null;
      nextAtMs: number | null;
      reason: string | null;
      cancelMessage: string | null;
    }
  | { kind: "working"; step: string | null; since: number | null; stopMessage: string | null }
  | { kind: "writing"; since: number | null; stopMessage: string | null }
  | { kind: "approval" }
  | { kind: "failed"; reason: string; message: string | null }
  | { kind: "stopped" };

export interface TurnBarInput {
  master: MasterState | null | undefined;
  /** This conversation's stored entries, oldest first. */
  entries: ThreadEntry[];
  /** Messages this surface sent that have no stored entry yet (not failed). */
  pendingMessages: string[];
  /** A permission or assistant operation waits on the operator now. */
  awaitingApproval: boolean;
  /** The stream is down: the bar shows the last known state, actions hidden. */
  reconnecting: boolean;
  /** Display name of a conversation id, when this surface knows it. */
  conversationName?: (id: string) => string | null;
  /** Epoch ms this surface opened the conversation; older results are history, not a live outcome. */
  liveSince?: number;
}

/** `turn_result` failure reason, shared with the thread view's rule. */
export function turnFailureReason(entry: ThreadEntry): string | null {
  const p = entry.payload;
  const error = typeof p?.error === "string" ? p.error.trim() : "";
  if (p?.status !== "failed" && p?.status !== "error" && !error) return null;
  return error || "Assistant could not finish this turn.";
}

function positiveInt(value: number | null | undefined): number | null {
  return typeof value === "number" && Number.isInteger(value) && value > 0 ? value : null;
}

function epochMs(value: number | null | undefined): number | null {
  if (typeof value !== "number" || !Number.isFinite(value) || value <= 0) return null;
  return value < 1e12 ? value * 1000 : value;
}

/**
 * The bar's state for one conversation (Home uses its server-issued thread id).
 * An unresolved id never proves ownership; this surface's own message ids can.
 * Stop carries the running message only when that turn belongs to this
 * conversation. Cancel is offered only for a message THIS surface sent
 * whose stored entry is the operator's own (a daemon notice or an agent
 * send in the same thread is never cancellable). The daemon refuses a
 * stop whose message is no longer the running turn, so a stale click
 * never reaches a newer turn.
 */
export function turnBarState(input: TurnBarInput, conversationId: string | null): TurnBarState {
  const { master, entries, pendingMessages, awaitingApproval, reconnecting } = input;
  const turn = master?.turn ?? null;
  // Messages whose stored entry this surface's operator wrote (or that it
  // is still sending). Assistant turns, daemon notices and agent sends are
  // somebody else's to stop or cancel.
  const own = new Set<string>(pendingMessages);
  for (const e of entries) if (e.message && e.role === "operator") own.add(e.message);
  const belongsHere =
    turn !== null &&
    ((conversationId !== null && turn.conversation === conversationId) || own.has(turn.message));

  const retrying = turn !== null && (turn.state === "retrying" || (turn.state === "working" && turn.retry != null));
  if (belongsHere && retrying && turn) {
    if (awaitingApproval) return { kind: "approval" };
    const retry = turn.retry ?? null;
    const explicitNextAt = epochMs(retry?.next_at);
    const sinceMs = epochMs(turn.since);
    const delaySecs =
      typeof retry?.retry_after_secs === "number" && Number.isFinite(retry.retry_after_secs)
        ? Math.max(0, retry.retry_after_secs)
        : null;
    const nextAtMs =
      explicitNextAt ?? (sinceMs !== null && delaySecs !== null ? sinceMs + delaySecs * 1000 : null);
    const reason = typeof retry?.reason === "string" && retry.reason.trim() ? retry.reason.trim() : null;
    return {
      kind: "retrying",
      attempt: positiveInt(retry?.attempt),
      maxAttempts: positiveInt(retry?.max_attempts),
      nextAtMs,
      reason,
      cancelMessage: !reconnecting && own.has(turn.message) ? turn.message : null,
    };
  }

  const running = turn && turn.state === "working" ? turn : null;
  const runningHere = running !== null && belongsHere;

  if (runningHere && running) {
    if (awaitingApproval) return { kind: "approval" };
    const stopMessage = reconnecting ? null : running.message;
    // Writing: the turn's newest item here is its own assistant text.
    const last = entries.at(-1);
    if (last && last.kind === "assistant_text" && last.message === running.message) {
      return { kind: "writing", since: running.since ?? null, stopMessage };
    }
    return { kind: "working", step: liveStep(entries, running.message, running.summary), since: running.since ?? null, stopMessage };
  }

  // Queued: this conversation's own message waits in the master queue
  // (delivery order, `submitting` first). What is ahead is the running turn
  // when it is first in line, else the queued message just before ours.
  const queue = master?.queue ?? [];
  const ownIndex = queue.findIndex((q) => own.has(q.message));
  if (ownIndex >= 0) {
    const ahead =
      ownIndex > 0
        ? (queue[ownIndex - 1].conversation ?? null)
        : running
          ? (running.conversation ?? null)
          : undefined;
    return {
      kind: "queued",
      ahead: ahead === undefined ? "" : aheadLabel(ahead, conversationId, input.conversationName),
      aheadConversation: ahead ?? null,
      cancelMessage: reconnecting ? null : queue[ownIndex].message,
    };
  }

  if (pendingMessages.length > 0) return { kind: "sending" };

  // A finished turn shows only when its result arrived while this surface
  // was open: a reload does not replay the last historic outcome. A
  // successful finish carries no state of its own — the reply is the
  // completion signal — so it reads as idle; failures and interruptions
  // still need saying.
  const last = entries.at(-1);
  const arrived = last?.created ? Date.parse(last.created) : NaN;
  if (last && last.kind === "turn_result" && !(arrived < (input.liveSince ?? 0))) {
    const reason = turnFailureReason(last);
    if (reason !== null) return { kind: "failed", reason, message: last.message ?? null };
    if (last.payload?.status === "interrupted" || last.payload?.status === "stopped") return { kind: "stopped" };
  }
  // A blocking compaction that failed leaves no stored entry, so the runtime
  // reports it on the master state until a later record owns the thread. It
  // is the conversation's current condition, not a historic outcome, so a
  // reload still shows it — but only in the conversation whose session it is:
  // an unbound draft, or another thread's snapshot, never inherits it.
  const compactionFailure =
    typeof master?.compaction_failure === "string" ? master.compaction_failure.trim() : "";
  if (
    compactionFailure !== "" &&
    conversationId !== null &&
    master?.endpoint_kind === "durable_object" &&
    master?.session?.id === conversationId
  ) {
    return { kind: "failed", reason: compactionFailure, message: null };
  }
  return { kind: "idle" };
}

/**
 * The running turn's live step: its newest tool entry, else the request
 * summary. `master_state`'s `summary` is the original operator body, so a
 * tool frame alone would never change it without this.
 */
export function liveStep(entries: ThreadEntry[], message: string, fallback: string | null | undefined): string | null {
  for (let i = entries.length - 1; i >= 0; i--) {
    const e = entries[i];
    if (e.message !== message) continue;
    if (e.kind === "tool_call" || e.kind === "tool_result") {
      const text = stepSummary(e.text ?? "");
      if (text) return text;
    }
  }
  return fallback ?? null;
}

/** What is ahead of a queued message: Home, a known conversation name, or a generic name. */
export function aheadLabel(
  conversation: string | null,
  self: string | null,
  name?: (id: string) => string | null,
): string {
  if (conversation === null || conversation === "") return "Home";
  if (conversation === self) return "an earlier message here";
  return name?.(conversation) ?? "another conversation";
}

