import { useEffect, useSyncExternalStore } from "react";
import { onPrivateSessionReset, withPrivateOperation } from "../../lib/privateSession";
import { requestThreadReload, subscribeMasterChanged } from "../../lib/masterChanged";
import { decideAccessRequest, type AccessOutcome, type AccessRequestDuration, type AccessRequestScope } from "../home/accessRequest";
import { decideShareRequest, type ShareOutcome } from "../home/shareRequest";
import { isBatchActive } from "./actionBatch";
import { approvable, failureReason, hasPendingExternalUncertainty, isExternalToolDecision, outcomeOf, parseStagedList, type StagedOutcome, type StagedWrite } from "./stagedWrite";
import type { ReminderInput } from "./stagedWrite";

/**
 * CAD-2186: the owner's staged decisions as one shared store. The To do rail
 * and the sidebar's Home badge read the same list, so the count they show
 * can never disagree. The tenant Worker serves `/api/assist/actions` and the
 * owner-only approve/deny routes; every other board answers 404/501 (or
 * refuses a non-owner), and then the store is `unavailable` and adds nothing.
 * Nothing here invents a decision: the server owns the owner gate and
 * exactly-once.
 */

export type DecisionsPhase = "idle" | "loading" | "ready" | "error" | "unavailable";

export type ApproveGrantInput = {
  consent_confirmed: true;
  scope?: Record<string, string | number | boolean>;
  max_lines?: number;
  max_amount_minor?: number;
  ttl_seconds?: number;
};

// A durable refusal before dispatch is different from a timeout. The
// provider was not called, and only a fresh comparison is eligible now.
function refusedExpiredPrice(row: StagedWrite): boolean {
  return row.status === "pending" && !!row.customMcp?.activity?.priceReview && row.externalApprovalReceipts === true &&
    row.result?.ok === false && row.result.code === "expired" && !hasPendingExternalUncertainty(row);
}

/** What happened to one decision the owner just tried. */
export type Attempt =
  | { phase: "busy"; verb: Verb; reminder?: ReminderInput }
  /** The reply never arrived or was not understood: it may have gone through. */
  | { phase: "unconfirmed"; verb: Verb; reminder?: ReminderInput }
  /** The server refused the owner (403). */
  | { phase: "access" }
  /** It was decided, or is gone, by someone else. `winner` / `accessWinner`: a 409 naming who decided. */
  | { phase: "elsewhere"; winner?: Extract<ShareOutcome, { kind: "already" }>; accessWinner?: Extract<AccessOutcome, { kind: "already" }> }
  /** AOS-711: the report could not be prepared; the request is still pending and Share can be tried again. */
  | { phase: "snapshot" }
  /** AOS-816: the access request was refused (e.g. archived project or invalid scope). */
  | { phase: "refused"; message: string };

export type Verb = "approve" | "deny";
export type DecideResult = "decided" | "elsewhere" | "access" | "refused" | "unconfirmed" | "unavailable";

export interface DecisionNotice {
  outcome: StagedOutcome | "elsewhere" | "still-waiting";
  /** Never attach one request's result to another request in the queue. */
  actionId: string;
  title: string;
  /** English reason for a failed apply (translated where shown). */
  reason?: string;
  /** A connected draft or send: its outcome reads Sent or Drafted. */
  effect?: "draft" | "send";
  /** A confirmed provider outcome with a more precise label than Applied. */
  completedLabel?: string;
  /** AOS-711: a share request, whose outcome reads Shared or Declined. */
  share?: true;
  /** AOS-816: an access request, whose outcome reads Approved or Declined. */
  access?: true;
}

export type ApprovalRefreshState = "idle" | "refreshing" | "failed";

export interface DecisionsState {
  phase: DecisionsPhase;
  rows: readonly StagedWrite[];
  /** Waiting for the owner, oldest first. */
  pending: readonly StagedWrite[];
  /** Decided, newest first. */
  decided: readonly StagedWrite[];
  attempts: ReadonlyMap<string, Attempt>;
  /** The currently published list explicitly supports durable external receipts. */
  externalApprovalReceipts: boolean;
  /** Only a Home board with the owner-only price proposal route may offer recovery. */
  priceRecovery?: boolean;
  /** A cached external request is visible but not actionable during an unfinished refresh. */
  approvalRefresh: ApprovalRefreshState;
  notice: DecisionNotice | null;
  /** A write that was approved and did not apply, not yet seen in Updates. */
  failedUnseen: boolean;
}

const EMPTY: DecisionsState = {
  phase: "idle",
  rows: [],
  pending: [],
  decided: [],
  attempts: new Map(),
  externalApprovalReceipts: false,
  priceRecovery: false,
  approvalRefresh: "idle",
  notice: null,
  failedUnseen: false,
};


function hasUnresolved(attempts: ReadonlyMap<string, Attempt>): boolean {
  for (const attempt of attempts.values())
    if (attempt.phase === "busy" || attempt.phase === "unconfirmed") return true;
  return false;
}

const SEEN_FAILED_STORAGE_KEY = "cadence:decisions:seenFailed";

function loadPersistedSeenFailed(): string[] {
  try {
    const raw = globalThis.localStorage?.getItem(SEEN_FAILED_STORAGE_KEY);
    if (!raw) return [];
    const parsed: unknown = JSON.parse(raw);
    return Array.isArray(parsed)
      ? parsed.filter((item): item is string => typeof item === "string" && item.length > 0).slice(-200)
      : [];
  } catch {
    return [];
  }
}

function savePersistedSeenFailed(seen: ReadonlySet<string>) {
  try {
    globalThis.localStorage?.setItem(SEEN_FAILED_STORAGE_KEY, JSON.stringify(Array.from(seen).slice(-200)));
  } catch {
    // Ignore storage quota or private-mode refusal.
  }
}

function clearPersistedSeenFailed() {
  try {
    globalThis.localStorage?.removeItem(SEEN_FAILED_STORAGE_KEY);
  } catch {
    // Ignore storage refusal.
  }
}

const isActionableWrite = (row: StagedWrite): boolean =>
  row.kind === "action_batch" && row.batch ? isBatchActive(row.batch) : row.status === "pending";

/** Each store owns one conversation; omission selects the owner's Home. */
export function createDecisionsStore(
  conversation: string | null,
  retain: (unresolved: boolean) => void = () => {},
  endpoint?: { endpointId: string; deliveryId: string; actionId: string },
  onlyKind?: StagedWrite["kind"],
) {
  const selector = endpoint
    ? `?${new URLSearchParams({ endpoint_id: endpoint.endpointId, delivery_id: endpoint.deliveryId, action_id: endpoint.actionId })}`
    : conversation === null ? "" : `?conversation=${encodeURIComponent(conversation)}`;
  const persistSeenFailed = conversation === null && !endpoint && !onlyKind;
  let lifetime = 0;
  let state: DecisionsState = EMPTY;
  const listeners = new Set<() => void>();
  const seenFailed = new Set<string>(persistSeenFailed ? loadPersistedSeenFailed() : []);
  let batchPollTimer: ReturnType<typeof setTimeout> | null = null;
  const BATCH_POLL_MS = 2_000;

  function syncBatchPolling(rows: readonly StagedWrite[]) {
    if (batchPollTimer !== null) {
      clearTimeout(batchPollTimer);
      batchPollTimer = null;
    }
    if (holders > 0 && rows.some((r) => r.batch?.status === "running")) {
      batchPollTimer = setTimeout(() => {
        batchPollTimer = null;
        if (document.visibilityState === "hidden") return;
        backgroundReload();
      }, BATCH_POLL_MS);
    }
  }

  let deadlineTimer: ReturnType<typeof setTimeout> | undefined;
  function publish(next: Omit<DecisionsState, "pending" | "decided" | "failedUnseen"> & Partial<Pick<DecisionsState, "failedUnseen">>) {
    // One clock for the rail, badge, open drawer and chat. A lost reply is
    // never converted to "expired" just because the preview clock ran out.
    clearTimeout(deadlineTimer);
    const now = Date.now();
    let tick = Infinity;
    const pending: StagedWrite[] = [];
    const decided: StagedWrite[] = [];
    for (const row of next.rows) {
      const price = row.customMcp?.activity?.priceReview;
      const phase = next.attempts.get(row.id)?.phase;
      if (row.status === "pending" && price && phase !== "unconfirmed" && phase !== "busy" && !hasPendingExternalUncertainty(row)) {
        const left = price.expiresAt * 1000 - now;
        if (left <= 0 || price.replacedBy || row.result?.code === "expired") {
          decided.push(row);
          continue;
        }
        tick = Math.min(tick, (left % 60_000) || 60_000);
      }
      (isActionableWrite(row) ? pending : decided).push(row);
    }
    if (holders && Number.isFinite(tick)) deadlineTimer = setTimeout(() => patch({}), tick);
    pending.sort((a, b) => a.createdAt - b.createdAt);
    decided.sort((a, b) => (b.decidedAt ?? b.createdAt) - (a.decidedAt ?? a.createdAt));
    const failedUnseen = decided.some((r) => outcomeOf(r) === "failed" && !seenFailed.has(r.id));
    state = { ...next, pending, decided, failedUnseen };
    syncBatchPolling(next.rows);
    retain(hasUnresolved(state.attempts));
    for (const fn of listeners) fn();
  }

  const patch = (change: Partial<Pick<DecisionsState, "phase" | "rows" | "attempts" | "notice" | "externalApprovalReceipts" | "priceRecovery" | "approvalRefresh">>) =>
    publish({ ...state, ...change });

  function setApprovalRefresh(approvalRefresh: ApprovalRefreshState) {
    if (state.approvalRefresh === approvalRefresh) return;
    state = { ...state, approvalRefresh };
    for (const fn of listeners) fn();
  }

  function setAttempt(id: string, attempt: Attempt | null) {
    const attempts = new Map(state.attempts);
    const previous = attempts.get(id);
    if (attempt?.phase === "unconfirmed" && (previous?.phase === "busy" || previous?.phase === "unconfirmed") && previous.reminder) {
      attempt = { ...attempt, reminder: previous.reminder };
    }
    if (attempt === null) attempts.delete(id);
    else attempts.set(id, attempt);
    patch({ attempts });
  }


  // ---- reading ----

  let generation = 0;
  // Capability belongs to the exact published list, never an earlier session or read.
  let listSource: { rows: readonly StagedWrite[]; generation: number; receipts: boolean } | null = null;
  let backgroundQueued = false;
  let retryTimer: ReturnType<typeof setTimeout> | null = null;
  let holders = 0;
  let stopMaster: (() => void) | null = null;
  let stopPoll: (() => void) | null = null;
  let stopReset: (() => void) | null = null;
  const POLL_MS = 30_000;
  const RETRY_MS = 5_000;
  const RETRY_MAX_MS = 60_000;
  let failures = 0;

  const deciding = (): boolean => [...state.attempts.values()].some((a) => a.phase === "busy");

  /** A read nobody asked for (timer, focus, stream, retry): never while a decision is in flight. */
  function backgroundReload() {
    if (deciding() || state.phase === "unavailable") return;
    if (state.approvalRefresh === "refreshing") {
      backgroundQueued = true;
      return;
    }
    void reloadDecisions();
  }

  const UNAVAILABLE_STATUSES = new Set([401, 403, 404, 501]);

  /** Read the list. Only the newest read may publish; returns the rows it published. */
  async function reloadDecisions(): Promise<readonly StagedWrite[] | null> {
    const mine = ++generation;
    listSource = null;
    backgroundQueued = false;
    if (retryTimer !== null) {
      clearTimeout(retryTimer);
      retryTimer = null;
    }
    setApprovalRefresh("refreshing");
    try {
      const { status, ok, body } = await withPrivateOperation(async (operation) => {
        const response = await operation.fetch(`/api/assist/actions${selector}`, {
          credentials: "same-origin",
          headers: { accept: "application/json" },
        });
        const body: unknown = UNAVAILABLE_STATUSES.has(response.status) ? null : await response.json().catch(() => null);
        return { status: response.status, ok: response.ok, body };
      });
      if (mine !== generation) return null;
      if (UNAVAILABLE_STATUSES.has(status)) {
        patch({ phase: "unavailable", rows: [], approvalRefresh: "idle" });
        return null;
      }
      const parsed = ok ? parseStagedList(body) : null;
      if (parsed === null) throw new Error("unreadable");
      const rows = onlyKind === undefined ? parsed : parsed.filter((row) => row.kind === onlyKind);
      failures = 0;
      listSource = {
        rows,
        generation: mine,
        receipts: typeof body === "object" && body !== null && !Array.isArray(body) &&
          (body as Record<string, unknown>).external_approval_receipts === true,
      };
      const refreshAgain = backgroundQueued;
      backgroundQueued = false;
      const priceRecovery = !selector && listSource.receipts && typeof body === "object" && body !== null &&
        "price_review_recovery" in body && body.price_review_recovery === true;
      // Focus, polling and Check again all read the same durable receipts.
      // Missing, pending or ambiguous rows cannot clear a lost response.
      let resolved: Map<string, Attempt> | undefined;
      if (listSource.receipts && state.attempts.size) {
        for (const row of rows) {
          if (row.customMcp?.activity?.priceReview === undefined || !row.externalApprovalReceipts ||
            state.attempts.get(row.id)?.phase !== "unconfirmed") continue;
          if (row.status === "pending" ? !refusedExpiredPrice(row) : outcomeOf(row) === "unconfirmed") continue;
          (resolved ??= new Map(state.attempts)).delete(row.id);
        }
      }
      patch({ phase: "ready", rows, attempts: resolved ?? state.attempts, externalApprovalReceipts: listSource.receipts, priceRecovery, approvalRefresh: "idle" });
      // Let receipt-check callers consume this result before a queued read invalidates it.
      if (refreshAgain) setTimeout(() => {
        if (mine === generation && holders > 0 && document.visibilityState !== "hidden") backgroundReload();
      }, 0);
      return rows;
    } catch {
      if (mine !== generation) return null;
      // Keep the last good list; a failed refresh is not an empty queue. A
      // first read that failed retries on its own so a 5xx cannot hide the
      // surface until the page is reloaded.
      // Back off, and do not poll a hidden tab: becoming visible reads at once.
      failures += 1;
      if (state.phase === "ready") setApprovalRefresh("failed");
      else patch({ phase: "error", approvalRefresh: "failed" });
      if (holders > 0 && retryTimer === null)
        retryTimer = setTimeout(() => {
          retryTimer = null;
          if (document.visibilityState === "hidden") return;
          backgroundReload();
        }, Math.min(RETRY_MS * 2 ** (failures - 1), RETRY_MAX_MS));
      return null;
    }
  }

  function acquire() {
    holders += 1;
    if (holders > 1) return;
    if (stopReset === null) stopReset = onPrivateSessionReset(resetDecisions);
    if (state.phase === "idle") patch({ phase: "loading" });
    void reloadDecisions();
    // The Home thread reports every master-state move, including a staged
    // write arriving while the queue is empty: the only refresh for an idle
    // queue, with no timer to leak.
    stopMaster = subscribeMasterChanged(() => {
      if (state.phase === "ready") backgroundReload();
    });
    // Hosted boards have no stream that names a new staged write, so the list
    // is also re-read on a timer, on focus and when the tab becomes visible.
    // A failed re-read keeps the known list (see `reloadDecisions`).
    const again = () => {
      if (document.visibilityState === "hidden") return;
      if (state.phase === "unavailable") return;
      backgroundReload();
    };
    const timer = setInterval(again, POLL_MS);
    addEventListener("focus", again);
    document.addEventListener("visibilitychange", again);
    stopPoll = () => {
      clearInterval(timer);
      removeEventListener("focus", again);
      document.removeEventListener("visibilitychange", again);
    };
  }

  function release() {
    holders -= 1;
    if (holders > 0) return;
    holders = 0;
    generation += 1;
    listSource = null;
    backgroundQueued = false;
    const attempts = new Map<string, Attempt>();
    for (const [id, attempt] of state.attempts)
      if (attempt.phase === "busy" || attempt.phase === "unconfirmed") attempts.set(id, attempt);
    if (attempts.size === 0) {
      lifetime += 1;
      stopReset?.();
      stopReset = null;
    }
    stopMaster?.();
    stopMaster = null;
    stopPoll?.();
    stopPoll = null;
    clearTimeout(deadlineTimer);
    clearTimeout(retryTimer ?? undefined);
    retryTimer = null;
    clearTimeout(batchPollTimer ?? undefined);
    batchPollTimer = null;
    // Discard private rows, but keep an unresolved request across remounts.
    state = attempts.size > 0 ? { ...EMPTY, attempts } : EMPTY;
    retain(attempts.size > 0);
    for (const fn of listeners) fn();
  }

  // ---- deciding ----

  const currentDecisions = (): DecisionsState => state;

  function failedOrDone(row: StagedWrite): DecisionNotice {
    const outcome = outcomeOf(row);
    const effect = row.share
      ? { share: true as const }
      : row.access
        ? { access: true as const }
        : row.connected === null
          ? {}
          : { effect: row.connected.effect };
    const completedLabel = row.customMcp?.activity?.completedLabel;
    return {
      actionId: row.id, outcome, title: row.title, ...effect,
      ...(outcome === "applied" && completedLabel ? { completedLabel } : {}),
      ...(outcome === "failed" ? { reason: failureReason(row) } : {}),
    };
  }

  /** Approve or deny one decision. Never retries; never submits twice. */
  async function decide(
    id: string,
    verb: Verb,
    reason?: string,
    reminder?: ReminderInput,
    grant?: ApproveGrantInput,
  ): Promise<DecideResult> {
    const epoch = lifetime;
    const current = state.rows.find((r) => r.id === id);
    // One decision at a time: a second click while one is in flight is dropped.
    if (current === undefined || current.status !== "pending") return "elsewhere";
    if (isExternalToolDecision(current) && (current.externalApprovalReceipts !== true || listSource?.rows !== state.rows || listSource.generation !== generation || !listSource.receipts)) return "unavailable";
    if (verb === "approve" && current.customMcp?.activity?.priceReview !== undefined && (grant || !approvable(current))) return "unavailable";
    if (deciding() || hasPendingExternalUncertainty(current)) return "unconfirmed";
    if (state.attempts.get(id)?.phase === "unconfirmed") return "unconfirmed";
    setAttempt(id, { phase: "busy", verb, ...(verb === "approve" && current.kind === "reminder_propose" && reminder ? { reminder: { ...reminder } } : {}) });
    const note = verb === "deny" && typeof reason === "string" ? reason.trim().slice(0, 500) : "";
    const payload = JSON.stringify(
      note
        ? { reason: note }
        : verb === "approve" && current.kind === "reminder_propose" && reminder
          ? { reminder: "when" in reminder ? { text: reminder.text } : reminder }
          : verb === "approve" && grant
            ? { grant }
            : {},
    );
    let status = 0;
    let reminderRefusal: unknown;
    let errorCode: unknown;
    try {
      status = await withPrivateOperation(async (operation) => {
        const response = await operation.fetch(`/api/assist/actions/${encodeURIComponent(id)}/${verb}${selector}`, {
          method: "POST",
          credentials: "same-origin",
          headers: { accept: "application/json", "content-type": "application/json" },
          body: payload,
        });
        if (
          verb === "approve" &&
          ((current.kind === "reminder_propose" && response.status === 409) ||
            (grant !== undefined && (response.status === 400 || response.status === 403)))
        ) {
          const body = await response.json().catch(() => null);
          reminderRefusal = body?.error?.code;
          errorCode = body?.error?.code;
        }
        return response.status;
      });
    } catch {
      if (epoch !== lifetime) return "unconfirmed";
      // The request may have reached the server: say so, do not resubmit.
      setAttempt(id, { phase: "unconfirmed", verb });
      return "unconfirmed";
    }
    if (epoch !== lifetime) return "unconfirmed";
    if (holders === 0) {
      // A reply without a visible list is not a confirmed outcome.
      setAttempt(id, { phase: "unconfirmed", verb });
      return "unconfirmed";
    }
    if (errorCode === "grant_forbidden" || errorCode === "consent_required") {
      setAttempt(id, {
        phase: "refused",
        message:
          errorCode === "grant_forbidden"
            ? "Standing approval grants are not allowed for this operation."
            : "Standing grant creation requires explicit confirmation.",
      });
      return "refused";
    }
    if (status === 403 || status === 401) {
      setAttempt(id, { phase: "access" });
      return "access";
    }
    if (status === 400 && current.kind === "reminder_propose") {
      setAttempt(id, { phase: "refused", message: reminder && "when" in reminder ? "Enter reminder text." : "Choose a future time with an explicit offset that matches the time zone." });
      return "refused";
    }
    if (status === 409 && reminderRefusal === "source_unavailable") {
      return settle(id, verb, epoch);
    }
    if (status === 409 && (
      reminderRefusal === "owner_required" || reminderRefusal === "approval_authority_changed" ||
      reminderRefusal === "destination_missing" || reminderRefusal === "not_found" ||
      reminderRefusal === "reminder_not_scheduled"
    )) {
      setAttempt(id, { phase: "refused", message: "The reminder was not scheduled. Check your access to this private chat and try again." });
      return "refused";
    }
    if (status === 409 || status === 404) {
      await reloadDecisions();
      if (epoch !== lifetime) return "unconfirmed";
      setAttempt(id, { phase: "elsewhere" });
      return "elsewhere";
    }
    if (status < 200 || status >= 300) {
      setAttempt(id, { phase: "unconfirmed", verb });
      return "unconfirmed";
    }
    return settle(id, verb, epoch);
  }

  /**
   * AOS-711: share or decline a member's request for an owner-only report. This
   * goes through the share-request routes, never the generic approve/deny (which
   * cannot see the request). A 503 leaves the row pending and retryable; a 409
   * names who decided first. Never resubmits on its own.
   */
  async function decideShare(id: string, verb: "share" | "decline", note?: string): Promise<DecideResult> {
    const epoch = lifetime;
    const current = state.rows.find((r) => r.id === id);
    if (current === undefined || current.status !== "pending" || current.share === undefined) return "elsewhere";
    for (const attempt of state.attempts.values()) if (attempt.phase === "busy") return "unconfirmed";
    if (state.attempts.get(id)?.phase === "unconfirmed") return "unconfirmed";
    setAttempt(id, { phase: "busy", verb: verb === "share" ? "approve" : "deny" });
    const outcome = await decideShareRequest(current.share.requestId, verb, note);
    if (epoch !== lifetime) return "unconfirmed";
    // The thread's own card follows the request; the rail follows the list.
    if (outcome.kind === "done" || outcome.kind === "already") requestThreadReload();
    switch (outcome.kind) {
      case "access":
        setAttempt(id, { phase: "access" });
        return "access";
      case "snapshot":
        setAttempt(id, { phase: "snapshot" });
        return "unconfirmed";
      case "already":
      case "missing":
        await reloadDecisions();
        if (epoch !== lifetime) return "unconfirmed";
        setAttempt(id, outcome.kind === "already" ? { phase: "elsewhere", winner: outcome } : { phase: "elsewhere" });
        return "elsewhere";
      case "unknown":
        setAttempt(id, { phase: "unconfirmed", verb: verb === "share" ? "approve" : "deny" });
        return "unconfirmed";
      case "done":
        if (holders === 0) {
          setAttempt(id, { phase: "unconfirmed", verb: verb === "share" ? "approve" : "deny" });
          return "unconfirmed";
        }
        return settle(id, verb === "share" ? "approve" : "deny", epoch);
    }
  }

  /**
   * AOS-816: approve or decline a member's project/wiki access request through
   * `/api/access-requests/:id/{approve,decline}`.
   */
  async function decideAccess(
    id: string,
    verb: "approve" | "decline",
    opts?: { scope?: AccessRequestScope; duration?: AccessRequestDuration; note?: string },
  ): Promise<DecideResult> {
    const epoch = lifetime;
    const current = state.rows.find((r) => r.id === id);
    if (current === undefined || current.status !== "pending" || current.access === undefined) return "elsewhere";
    for (const attempt of state.attempts.values()) if (attempt.phase === "busy") return "unconfirmed";
    if (state.attempts.get(id)?.phase === "unconfirmed") return "unconfirmed";
    const uiVerb: Verb = verb === "approve" ? "approve" : "deny";
    setAttempt(id, { phase: "busy", verb: uiVerb });
    const outcome = await decideAccessRequest(current.access.requestId, verb, opts);
    if (epoch !== lifetime) return "unconfirmed";
    if (outcome.kind === "done" || outcome.kind === "already") requestThreadReload();
    switch (outcome.kind) {
      case "access":
        setAttempt(id, { phase: "access" });
        return "access";
      case "refused":
        setAttempt(id, { phase: "refused", message: outcome.message });
        return "unconfirmed";
      case "already":
      case "missing":
        await reloadDecisions();
        if (epoch !== lifetime) return "unconfirmed";
        setAttempt(id, outcome.kind === "already" ? { phase: "elsewhere", accessWinner: outcome } : { phase: "elsewhere" });
        return "elsewhere";
      case "unknown":
        setAttempt(id, { phase: "unconfirmed", verb: uiVerb });
        return "unconfirmed";
      case "done":
        if (holders === 0) {
          setAttempt(id, { phase: "unconfirmed", verb: uiVerb });
          return "unconfirmed";
        }
        return settle(id, uiVerb, epoch);
    }
  }

  /** Retry failed items on a `partial_failed` ActionBatch; completed items stay skipped server-side. */
  async function retryBatchFailed(id: string): Promise<DecideResult> {
    const epoch = lifetime;
    const current = state.rows.find((r) => r.id === id);
    if (current === undefined || current.kind !== "action_batch" || current.batch?.status !== "partial_failed") {
      return "elsewhere";
    }
    for (const attempt of state.attempts.values()) if (attempt.phase === "busy") return "unconfirmed";
    if (state.attempts.get(id)?.phase === "unconfirmed") return "unconfirmed";
    setAttempt(id, { phase: "busy", verb: "approve" });
    let status = 0;
    try {
      status = await withPrivateOperation(async (operation) => {
        const response = await operation.fetch(
          `/api/assist/actions/${encodeURIComponent(id)}/retry-failed${selector}`,
          {
            method: "POST",
            credentials: "same-origin",
            headers: { accept: "application/json", "content-type": "application/json" },
            body: "{}",
          },
        );
        return response.status;
      });
    } catch {
      if (epoch !== lifetime) return "unconfirmed";
      setAttempt(id, { phase: "unconfirmed", verb: "approve" });
      return "unconfirmed";
    }
    if (epoch !== lifetime) return "unconfirmed";
    if (holders === 0) {
      setAttempt(id, { phase: "unconfirmed", verb: "approve" });
      return "unconfirmed";
    }
    if (status === 403 || status === 401) {
      setAttempt(id, { phase: "access" });
      return "access";
    }
    if (status === 409 || status === 404) {
      await reloadDecisions();
      if (epoch !== lifetime) return "unconfirmed";
      setAttempt(id, { phase: "elsewhere" });
      return "elsewhere";
    }
    if (status < 200 || status >= 300) {
      setAttempt(id, { phase: "unconfirmed", verb: "approve" });
      return "unconfirmed";
    }
    return settle(id, "approve", epoch);
  }

  /** After a reply that says it worked, trust the list, not the reply. */
  async function settle(id: string, verb: Verb, epoch: number): Promise<DecideResult> {
    const beforeRead = generation;
    await reloadDecisions();
    if (epoch !== lifetime) return "unconfirmed";
    // A failed or overtaken read cannot confirm with a list from before this POST.
    const rows = listSource !== null && listSource.generation > beforeRead && listSource.generation === generation ? listSource.rows : null;
    const row = rows?.find((r) => r.id === id);
    if (row && listSource?.receipts && refusedExpiredPrice(row)) {
      setAttempt(id, null);
      return "refused";
    }
    if (row === undefined || row.status === "pending") {
      // A successful reply without a matching terminal receipt does not settle the attempt.
      setAttempt(id, { phase: "unconfirmed", verb });
      return "unconfirmed";
    }
    const attempts = new Map(state.attempts);
    attempts.delete(id);
    // An ActionBatch still processing asynchronously keeps running without flashing a premature terminal notice.
    const batchInFlight = row.kind === "action_batch" && row.batch?.status === "running";
    patch({ attempts, ...(batchInFlight ? {} : { notice: failedOrDone(row) }) });
    return "decided";
  }

  /** "Check again" re-reads the scope, never resubmits. */
  async function checkDecision(id: string): Promise<DecideResult> {
    // Reads share a generation within this store, including other actions' settlement reads.
    if (deciding()) return "unconfirmed";
    const epoch = lifetime;
    const rows = await reloadDecisions();
    if (epoch !== lifetime || deciding()) return "unconfirmed";
    if (rows === null || listSource?.rows !== rows || listSource.generation !== generation) return "unconfirmed";
    const row = rows.find((r) => r.id === id);
    // Absence is not evidence of a decision; keep any unconfirmed attempt intact.
    if (row === undefined) return "unconfirmed";
    if (listSource.receipts && refusedExpiredPrice(row)) return "refused";
    if (row.status === "pending" && isExternalToolDecision(row)) {
      if (hasPendingExternalUncertainty(row)) return "unconfirmed";
      const attempt = state.attempts.get(id);
      if (attempt?.phase === "unconfirmed") {
        // A replay fence cannot prove a live price approval isn't still in flight.
        if (attempt.verb === "approve" && row.customMcp?.activity?.priceReview !== undefined) return "unconfirmed";
        if (!listSource.receipts || row.externalApprovalReceipts !== true) return "unconfirmed";
      }
    }
    if (row.status === "pending") {
      const attempts = new Map(state.attempts);
      attempts.delete(id);
      patch({ attempts, notice: isExternalToolDecision(row) ? null : { outcome: "still-waiting", actionId: id, title: row.title, ...(row.connected !== null && row.result?.ok === false ? { effect: row.connected.effect, reason: failureReason(row) } : {}) } });
      return "unconfirmed";
    }
    const attempts = new Map(state.attempts);
    attempts.delete(id);
    const batchInFlight = row.kind === "action_batch" && row.batch?.status === "running";
    patch({ attempts, ...(batchInFlight ? {} : { notice: failedOrDone(row) }) });
    return "decided";
  }

  function clearNotice() {
    if (state.notice !== null) patch({ notice: null });
  }

  /** Updates was viewed: failed writes stop asking for attention. */
  function markFailedSeen() {
    let changed = false;
    for (const r of state.decided)
      if (outcomeOf(r) === "failed" && !seenFailed.has(r.id)) {
        seenFailed.add(r.id);
        changed = true;
      }
    if (changed) {
      if (persistSeenFailed) savePersistedSeenFailed(seenFailed);
      patch({});
    }
  }

  function resetDecisions() {
    lifetime += 1;
    generation += 1;
    listSource = null;
    backgroundQueued = false;
    seenFailed.clear();
    if (persistSeenFailed) clearPersistedSeenFailed();
    clearTimeout(deadlineTimer);
    clearTimeout(batchPollTimer ?? undefined);
    batchPollTimer = null;
    state = holders > 0 ? { ...EMPTY, phase: "loading" } : EMPTY;
    retain(false);
    if (holders === 0) {
      stopReset?.();
      stopReset = null;
    }
    for (const fn of listeners) fn();
    if (holders > 0) void reloadDecisions();
  }

  // CAD-2364: a chat chip asks whoever shows this store's review card to
  // open one. A request only opens a card; it never decides anything.
  const reviewers = new Set<(id: string, opener: HTMLElement) => void>();
  function requestReview(id: string, opener: HTMLElement) {
    for (const fn of reviewers) fn(id, opener);
  }
  function onReviewRequest(fn: (id: string, opener: HTMLElement) => void) {
    reviewers.add(fn);
    return () => { reviewers.delete(fn); };
  }

  return {
    conversation,
    acquire, release, currentDecisions, reloadDecisions, backgroundReload, decide, decideShare, decideAccess, retryBatchFailed, checkDecision,
    clearNotice, markFailedSeen, resetDecisions, requestReview, onReviewRequest,
    subscribe(listener: () => void) {
      listeners.add(listener);
      return () => { listeners.delete(listener); };
    },
  };
}

export type DecisionsStore = ReturnType<typeof createDecisionsStore>;
export const homeDecisions = createDecisionsStore(null);

// Retain only conversations with an unresolved decision, never their old rows.
const unresolvedConversations = new Map<string, DecisionsStore>();

export function conversationDecisions(conversation: string, onlyKind?: StagedWrite["kind"]): DecisionsStore {
  const key = JSON.stringify([conversation, onlyKind]);
  const existing = unresolvedConversations.get(key);
  if (existing) return existing;
  let store: DecisionsStore;
  store = createDecisionsStore(conversation, (unresolved) => {
    if (unresolved) unresolvedConversations.set(key, store);
    else if (unresolvedConversations.get(key) === store) unresolvedConversations.delete(key);
  }, undefined, onlyKind);
  return store;
}

// Like conversation stores, keep only unresolved attempts, not delivery rows.
const unresolvedDeliveries = new Map<string, { endpointId: string; deliveryId: string; actionId: string; store: DecisionsStore }>();

export function deliveryDecisionAttemptIds(endpointId: string, deliveryId: string): string[] {
  const ids: string[] = [];
  for (const attempt of unresolvedDeliveries.values()) {
    if (attempt.endpointId === endpointId && attempt.deliveryId === deliveryId) ids.push(attempt.actionId);
  }
  return ids;
}

export function deliveryDecisions(endpointId: string, deliveryId: string, actionId: string): DecisionsStore {
  const key = JSON.stringify([endpointId, deliveryId, actionId]);
  const existing = unresolvedDeliveries.get(key);
  if (existing) return existing.store;
  let store: DecisionsStore;
  store = createDecisionsStore(null, (unresolved) => {
    if (unresolved) unresolvedDeliveries.set(key, { endpointId, deliveryId, actionId, store });
    else if (unresolvedDeliveries.get(key)?.store === store) unresolvedDeliveries.delete(key);
  }, { endpointId, deliveryId, actionId });
  return store;
}

/**
 * Whether this viewer is asked for owner decisions at all: signed in, on a
 * hosted board, and not a member. One predicate for the badge and the rail.
 */
export function ownerDecisionsOn(meta: {
  signed_in?: boolean | null;
  hosted?: boolean | null;
  session?: { origin?: string; user?: { role?: string } | null } | null;
} | null | undefined): boolean {
  return meta?.signed_in === true && (meta.hosted === true || meta.session?.origin === "public") && meta.session?.user?.role !== "member";
}

/**
 * The shared decisions. With `enabled` false the caller holds nothing and
 * sees an empty store, so a board that has no such route is never asked.
 */
export function useDecisions(enabled: boolean, store: DecisionsStore = homeDecisions): DecisionsState {
  useEffect(() => {
    if (!enabled) return;
    store.acquire();
    return store.release;
  }, [enabled, store]);
  const snapshot = useSyncExternalStore(store.subscribe, store.currentDecisions);
  return enabled ? snapshot : EMPTY;
}
