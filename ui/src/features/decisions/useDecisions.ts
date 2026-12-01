import { useEffect, useSyncExternalStore } from "react";
import { onPrivateSessionReset, withPrivateOperation } from "../../lib/privateSession";
import { requestThreadReload, subscribeMasterChanged } from "../../lib/masterChanged";
import { decideAccessRequest, type AccessOutcome, type AccessRequestDuration, type AccessRequestScope } from "../home/accessRequest";
import { decideShareRequest, type ShareOutcome } from "../home/shareRequest";
import { isBatchActive } from "./actionBatch";
import { failureReason, hasPendingExternalUncertainty, isExternalToolDecision, outcomeOf, parseStagedList, type StagedOutcome, type StagedWrite } from "./stagedWrite";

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

/** What happened to one decision the owner just tried. */
export type Attempt =
  | { phase: "busy"; verb: Verb }
  /** The reply never arrived or was not understood: it may have gone through. */
  | { phase: "unconfirmed"; verb: Verb }
  /** The server refused the owner (403). */
  | { phase: "access" }
  /** The browser could not record a reload-safe marker; no request was sent. */
  | { phase: "not-submitted" }
  /** It was decided, or is gone, by someone else. `winner` / `accessWinner`: a 409 naming who decided. */
  | { phase: "elsewhere"; winner?: Extract<ShareOutcome, { kind: "already" }>; accessWinner?: Extract<AccessOutcome, { kind: "already" }> }
  /** AOS-711: the report could not be prepared; the request is still pending and Share can be tried again. */
  | { phase: "snapshot" }
  /** AOS-816: the access request was refused (e.g. archived project or invalid scope). */
  | { phase: "refused"; message: string };

export type Verb = "approve" | "deny";
export type DecideResult = "decided" | "elsewhere" | "access" | "unconfirmed" | "not-submitted";

export interface DecisionNotice {
  outcome: StagedOutcome | "elsewhere" | "still-waiting";
  /** An explicit receipt check reports only on the action it asked about. */
  actionId?: string;
  title: string;
  /** English reason for a failed apply (translated where shown). */
  reason?: string;
  /** A connected draft or send: its outcome reads Sent or Drafted. */
  effect?: "draft" | "send";
  /** AOS-711: a share request, whose outcome reads Shared or Declined. */
  share?: true;
  /** AOS-816: an access request, whose outcome reads Approved or Declined. */
  access?: true;
}

export interface DecisionsState {
  phase: DecisionsPhase;
  rows: readonly StagedWrite[];
  /** Waiting for the owner, oldest first. */
  pending: readonly StagedWrite[];
  /** Decided, newest first. */
  decided: readonly StagedWrite[];
  attempts: ReadonlyMap<string, Attempt>;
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
  notice: null,
  failedUnseen: false,
};

// The tab remembers only a scoped action ID and decision verb, never inputs,
// provider results, or credentials. It cannot reconcile another tab/device.
const EXTERNAL_SUBMISSIONS = "cadence.externalActionSubmissions";
onPrivateSessionReset(() => {
  try { window.sessionStorage.removeItem(EXTERNAL_SUBMISSIONS); } catch { /* Storage may be denied. */ }
});

function externalSubmissions(): Record<string, unknown> {
  const saved = window.sessionStorage.getItem(EXTERNAL_SUBMISSIONS);
  if (saved === null) return {};
  const receipts: unknown = JSON.parse(saved);
  if (receipts === null || typeof receipts !== "object" || Array.isArray(receipts)) throw new Error("Invalid receipt storage");
  return receipts as Record<string, unknown>;
}

function saveExternalSubmissions(receipts: Record<string, unknown>) {
  window.sessionStorage.setItem(EXTERNAL_SUBMISSIONS, JSON.stringify(receipts));
}

function hasUnresolved(attempts: ReadonlyMap<string, Attempt>): boolean {
  for (const attempt of attempts.values())
    if (attempt.phase === "busy" || attempt.phase === "unconfirmed") return true;
  return false;
}

const isActionableWrite = (row: StagedWrite): boolean =>
  row.kind === "action_batch" && row.batch ? isBatchActive(row.batch) : row.status === "pending";

/** Each store owns one conversation; omission selects the owner's Home. */
export function createDecisionsStore(conversation: string | null, retain: (unresolved: boolean) => void = () => {}, endpoint?: { endpointId: string; deliveryId: string; actionId: string }) {
  const selector = endpoint
    ? `?${new URLSearchParams({ endpoint_id: endpoint.endpointId, delivery_id: endpoint.deliveryId, action_id: endpoint.actionId })}`
    : conversation === null ? "" : `?conversation=${encodeURIComponent(conversation)}`;
  const submissionKey = (id: string): string => JSON.stringify([selector, id]);
  let lifetime = 0;
  let state: DecisionsState = EMPTY;
  const listeners = new Set<() => void>();
  const seenFailed = new Set<string>();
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

  function publish(next: Omit<DecisionsState, "pending" | "decided" | "failedUnseen"> & Partial<Pick<DecisionsState, "failedUnseen">>) {
    const pending = next.rows.filter(isActionableWrite).sort((a, b) => a.createdAt - b.createdAt);
    const decided = next.rows.filter((r) => !isActionableWrite(r)).sort((a, b) => (b.decidedAt ?? b.createdAt) - (a.decidedAt ?? a.createdAt));
    const failedUnseen = decided.some((r) => outcomeOf(r) === "failed" && !seenFailed.has(r.id));
    state = { ...next, pending, decided, failedUnseen };
    syncBatchPolling(next.rows);
    retain(hasUnresolved(state.attempts));
    for (const fn of listeners) fn();
  }

  const patch = (change: Partial<Pick<DecisionsState, "phase" | "rows" | "attempts" | "notice">>) =>
    publish({ phase: state.phase, rows: state.rows, attempts: state.attempts, notice: state.notice, ...change });

  function setAttempt(id: string, attempt: Attempt | null) {
    const attempts = new Map(state.attempts);
    if (attempt === null) attempts.delete(id);
    else attempts.set(id, attempt);
    patch({ attempts });
  }

  function forgetSubmission(id: string) {
    try {
      const receipts = externalSubmissions();
      const key = submissionKey(id);
      if (key in receipts) {
        delete receipts[key];
        saveExternalSubmissions(receipts);
      }
    } catch { /* Keep an unresolved marker rather than allowing a retry on an unreadable receipt. */ }
  }

  function reconcileSubmissions(rows: readonly StagedWrite[]): ReadonlyMap<string, Attempt> {
    let attempts: Map<string, Attempt> | undefined;
    try {
      const receipts = externalSubmissions();
      let changed = false;
      for (const row of rows) {
        if (!isExternalToolDecision(row)) continue;
        const key = submissionKey(row.id);
        const verb = receipts[key];
        if (verb !== "approve" && verb !== "deny") continue;
        const attempt = state.attempts.get(row.id);
        if (row.status !== "pending") {
          delete receipts[key];
          changed = true;
          if (attempt?.phase === "unconfirmed") (attempts ??= new Map(state.attempts)).delete(row.id);
        } else if (attempt?.phase !== "busy" && attempt?.phase !== "unconfirmed") {
          (attempts ??= new Map(state.attempts)).set(row.id, { phase: "unconfirmed", verb });
        }
      }
      if (changed) saveExternalSubmissions(receipts);
    } catch { /* On unreadable storage, a new submission will fail before sending. */ }
    return attempts ?? state.attempts;
  }

  // ---- reading ----

  let generation = 0;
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
    void reloadDecisions();
  }

  const UNAVAILABLE_STATUSES = new Set([401, 403, 404, 501]);

  /** Read the list. Only the newest read may publish; returns the rows it published. */
  async function reloadDecisions(): Promise<readonly StagedWrite[] | null> {
    const mine = ++generation;
    if (retryTimer !== null) {
      clearTimeout(retryTimer);
      retryTimer = null;
    }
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
        patch({ phase: "unavailable", rows: [] });
        return null;
      }
      const rows = ok ? parseStagedList(body) : null;
      if (rows === null) throw new Error("unreadable");
      failures = 0;
      patch({ phase: "ready", rows, attempts: reconcileSubmissions(rows) });
      return rows;
    } catch {
      if (mine !== generation) return null;
      // Keep the last good list; a failed refresh is not an empty queue. A
      // first read that failed retries on its own so a 5xx cannot hide the
      // surface until the page is reloaded.
      // Back off, and do not poll a hidden tab: becoming visible reads at once.
      failures += 1;
      if (state.phase !== "ready") patch({ phase: "error" });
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
    return outcome === "failed" ? { outcome, title: row.title, reason: failureReason(row), ...effect } : { outcome, title: row.title, ...effect };
  }

  /** Approve or deny one decision. Never retries; never submits twice. */
  async function decide(id: string, verb: Verb, reason?: string): Promise<DecideResult> {
    const epoch = lifetime;
    const current = state.rows.find((r) => r.id === id);
    // One decision at a time: a second click while one is in flight is dropped.
    if (current === undefined || current.status !== "pending") return "elsewhere";
    if (deciding() || hasPendingExternalUncertainty(current)) return "unconfirmed";
    if (state.attempts.get(id)?.phase === "unconfirmed") return "unconfirmed";
    const external = isExternalToolDecision(current);
    if (external) {
      try {
        const receipts = externalSubmissions();
        const key = submissionKey(id);
        const previous = receipts[key];
        if (previous === "approve" || previous === "deny") {
          setAttempt(id, { phase: "unconfirmed", verb: previous });
          return "unconfirmed";
        }
        // Commit the marker before starting the request, including a reload while it is in flight.
        receipts[key] = verb;
        saveExternalSubmissions(receipts);
      } catch {
        setAttempt(id, { phase: "not-submitted" });
        return "not-submitted";
      }
    }
    setAttempt(id, { phase: "busy", verb });
    const note = verb === "deny" && typeof reason === "string" ? reason.trim().slice(0, 500) : "";
    const payload = note ? JSON.stringify({ reason: note }) : "{}";
    let status = 0;
    try {
      status = await withPrivateOperation(async (operation) => {
        const response = await operation.fetch(`/api/assist/actions/${encodeURIComponent(id)}/${verb}${selector}`, {
          method: "POST",
          credentials: "same-origin",
          headers: { accept: "application/json", "content-type": "application/json" },
          body: payload,
        });
        return response.status;
      });
    } catch {
      if (epoch !== lifetime) return "unconfirmed";
      // The request may have reached the server: say so, do not resubmit.
      setAttempt(id, { phase: "unconfirmed", verb });
      return "unconfirmed";
    }
    if (epoch !== lifetime) return "unconfirmed";
    if (external && (status === 401 || status === 403 || status === 404 || status === 409)) forgetSubmission(id);
    if (holders === 0) {
      // A reply without a visible list is not a confirmed outcome.
      setAttempt(id, { phase: "unconfirmed", verb });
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
    // If this read was superseded, the list that superseded it is as good.
    const read = await reloadDecisions();
    if (epoch !== lifetime) return "unconfirmed";
    const rows = read ?? (state.phase === "ready" ? state.rows : null);
    const row = rows?.find((r) => r.id === id);
    if (row === undefined) {
      // The list did not come back, or the row left it: we cannot say what happened.
      setAttempt(id, rows === null ? { phase: "unconfirmed", verb } : { phase: "elsewhere" });
      return rows === null ? "unconfirmed" : "elsewhere";
    }
    if (row.status === "pending") {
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

  /**
   * "Check again" re-reads the scope, never resubmits. A pending external
   * row cannot resolve an uncertain submission or provider result.
   */
  async function checkDecision(id: string): Promise<DecideResult> {
    // Reads share a generation within this store, including other actions' settlement reads.
    if (deciding()) return "unconfirmed";
    const epoch = lifetime;
    const rows = await reloadDecisions();
    if (epoch !== lifetime || deciding()) return "unconfirmed";
    if (rows === null) return "unconfirmed";
    const row = rows.find((r) => r.id === id);
    if (row === undefined) {
      setAttempt(id, { phase: "elsewhere" });
      return "elsewhere";
    }
    if (row.status === "pending" && isExternalToolDecision(row) &&
        (hasPendingExternalUncertainty(row) || state.attempts.get(id)?.phase === "unconfirmed")) {
      return "unconfirmed";
    }
    if (row.status === "pending") {
      const attempts = new Map(state.attempts);
      attempts.delete(id);
      patch({ attempts, notice: { outcome: "still-waiting", actionId: id, title: row.title, ...(row.connected !== null && row.result?.ok === false ? { effect: row.connected.effect, reason: failureReason(row) } : {}) } });
      return "unconfirmed";
    }
    const attempts = new Map(state.attempts);
    attempts.delete(id);
    const batchInFlight = row.kind === "action_batch" && row.batch?.status === "running";
    patch({ attempts, ...(batchInFlight ? {} : { notice: { ...failedOrDone(row), actionId: id } }) });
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
    if (changed) patch({});
  }

  function resetDecisions() {
    lifetime += 1;
    generation += 1;
    seenFailed.clear();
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

export function conversationDecisions(conversation: string): DecisionsStore {
  const existing = unresolvedConversations.get(conversation);
  if (existing) return existing;
  let store: DecisionsStore;
  store = createDecisionsStore(conversation, (unresolved) => {
    if (unresolved) unresolvedConversations.set(conversation, store);
    else if (unresolvedConversations.get(conversation) === store) unresolvedConversations.delete(conversation);
  });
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
