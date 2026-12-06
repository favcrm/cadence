import { useEffect, useLayoutEffect, useMemo, useRef, useState } from "react";
import { createPortal } from "react-dom";
import IdToken from "../../../ui/IdToken";
import { useTranslate } from "../../../lib/locale";
import StagedWriteDetail, { noticeText } from "../../decisions/StagedWriteDetail";
import { failureReason, isolate, outcomeOf, sourceLine, titleOf, visible, type StagedWrite } from "../../decisions/stagedWrite";
import { api } from "../../../lib/api";
import { customMcpErrorText } from "../../settings/customMcpView";
import InlineToolDecision, { isInlineTool, type InlineEntry, type InlineVerb } from "./InlineToolDecision";
import { conversationDecisions, useDecisions, type DecisionsStore } from "../../decisions/useDecisions";

type AppActivity = {
  triggerHost: HTMLElement | null;
  paneHost: HTMLElement | null;
  open: boolean;
  onOpenChange: (open: boolean) => void;
};

const activeBatch = (write: StagedWrite) => write.batch?.status === "running" || write.batch?.status === "partial_failed";

/** The caller keys this component by the selected, server-proven conversation. */
export default function ConversationDecisions({
  conversation,
  revision,
  onPendingChange,
  onReview,
  store: shared,
  canAlwaysAllow = false,
  showActivity = true,
  appActivity,
}: {
  conversation: string;
  revision: number | string;
  onPendingChange?: (conversation: string, pending: boolean) => void;
  onReview?: () => void;
  /** CAD-2364: the pane's store for this conversation, so its answers' chips read the same list. */
  store?: DecisionsStore;
  /** Signed-in members see Always allow on custom MCP cards; `agenticos-v2` authoritatively enforces `403 owner_required` on shared servers and non-MCP actions. */
  canAlwaysAllow?: boolean;
  /** A surface with inline chips can mount just the review drawer. */
  showActivity?: boolean;
  appActivity?: AppActivity;
}) {
  const t = useTranslate();
  const [store] = useState(() => shared ?? conversationDecisions(conversation));
  const decisions = useDecisions(true, store);
  const [review, setReview] = useState<{ queue: string[]; at: number; inPane: boolean } | null>(null);
  const [inline, setInline] = useState<Record<string, Omit<InlineEntry, "write">>>({});
  // Keep an in-flight or unresolved receipt mounted if the latest list omits it.
  const [retained, setRetained] = useState<ReadonlyMap<string, StagedWrite>>(() => new Map());
  const receiptOperations = useRef(new Set<string>());
  const liveRows = useMemo(() => new Map(decisions.rows.map((row) => [row.id, row])), [decisions.rows]);
  const previousLiveRows = useRef(liveRows);
  const patchInline = (id: string, next: Omit<InlineEntry, "write">) => setInline((cur) => ({ ...cur, [id]: next }));
  const retain = (write: StagedWrite) => {
    receiptOperations.current.add(write.id);
    setRetained((current) => current.get(write.id) === write ? current : new Map(current).set(write.id, write));
  };
  const settleRetention = (id: string, unconfirmed: boolean) => {
    receiptOperations.current.delete(id);
    const current = store.currentDecisions();
    if (unconfirmed && current.phase === "ready" && !current.rows.some((row) => row.id === id)) return;
    setRetained((previous) => {
      if (!previous.has(id)) return previous;
      const next = new Map(previous);
      next.delete(id);
      return next;
    });
  };

  const decideInline = async (write: StagedWrite, verb: InlineVerb) => {
    retain(write);
    patchInline(write.id, { busy: true, note: undefined });
    const result = await store.decide(write.id, verb === "reject" ? "deny" : "approve");
    settleRetention(write.id, result === "unconfirmed");
    if (result !== "decided") {
      const note = result === "access" ? t("Only the workspace owner can decide this request.")
        : result === "elsewhere" ? t("Already decided elsewhere. See Feed.")
        : undefined;
      patchInline(write.id, { busy: false, note, decisionUnavailable: result === "unavailable" });
      return;
    }
    const current = store.currentDecisions().rows.find((row) => row.id === write.id);
    if (verb !== "always" || current?.status !== "approved" || write.customMcp == null)
      return patchInline(write.id, { busy: false });
    try {
      await api.customMcpUpdateTools(write.customMcp.connectionId, [{ tool_name: write.customMcp.tool, mode: "read" }]);
      patchInline(write.id, { busy: false, alwaysAllowed: true });
    } catch (e: unknown) {
      // The standing permission was refused, independently of the call.
      patchInline(write.id, { busy: false, note: t(customMcpErrorText(e)) });
    }
  };
  const inlineCard = (write: StagedWrite, missing: boolean) => (
    <InlineToolDecision key={write.id} entry={{ ...inline[write.id], write, busy: inline[write.id]?.busy ?? false }} canAlwaysAllow={canAlwaysAllow} t={t} externalApprovalReceipts={decisions.externalApprovalReceipts} unconfirmed={decisions.attempts.get(write.id)?.phase === "unconfirmed"} missing={missing} onCheck={async () => {
      retain(write);
      if (write.status === "pending") {
        setInline((current) => ({ ...current, [write.id]: current[write.id] ?? { busy: false } }));
      }
      settleRetention(write.id, await store.checkDecision(write.id) === "unconfirmed");
    }} onDecide={(verb) => void decideInline(write, verb)} />
  );
  const missing = decisions.phase === "ready" ? [...retained.values()].filter((row) => !liveRows.has(row.id)) : [];
  const waitingBatches = appActivity ? decisions.pending.filter(activeBatch) : [];
  const pausedCount = waitingBatches.filter((write) => write.batch?.status === "partial_failed").length;
  const staysInline = (row: StagedWrite) => !appActivity && isInlineTool(row) && (row.status === "pending" || inline[row.id] !== undefined);
  const active = appActivity
    ? decisions.pending.filter((row) => !activeBatch(row))
    : [...decisions.pending, ...decisions.decided.filter(staysInline), ...missing.filter(staysInline)];
  const history = [...decisions.decided.filter((row) => !staysInline(row)), ...missing.filter((row) => !staysInline(row))];
  const pendingCount = appActivity ? active.length : decisions.pending.length;
  const opener = useRef<HTMLElement | null>(null);
  const activity = useRef<HTMLElement | null>(null);
  const historySummary = useRef<HTMLElement | null>(null);
  const activityTrigger = useRef<HTMLButtonElement | null>(null);
  const activityBack = useRef<HTMLButtonElement | null>(null);
  const focusAfterExit = useRef<"chat" | "activity" | null>(null);
  const activityOpen = appActivity?.open === true;
  const batchOpen = review?.inPane === true;
  const previousRevision = useRef(revision);

  // A definitive outcome retires an unknown fallback even if an older check is held.
  useLayoutEffect(() => {
    const previous = previousLiveRows.current;
    previousLiveRows.current = liveRows;
    setRetained((current) => {
      let next: Map<string, StagedWrite> | undefined;
      for (const id of current.keys()) {
        const row = liveRows.get(id);
        const outcome = row && outcomeOf(row);
        const resolved = outcome === "applied" || outcome === "failed" || outcome === "denied";
        const restored = row !== undefined && !previous.has(id) && !receiptOperations.current.has(id);
        if (decisions.phase !== "ready" || resolved || restored) {
          (next ??= new Map(current)).delete(id);
        }
      }
      return next ?? current;
    });
  }, [liveRows, decisions.phase]);

  useEffect(() => {
    onPendingChange?.(conversation, pendingCount > 0);
  }, [conversation, pendingCount, onPendingChange]);

  useEffect(() => {
    if (previousRevision.current !== revision) store.backgroundReload();
    previousRevision.current = revision;
  }, [revision, store]);

  useLayoutEffect(() => {
    if (activityOpen) activityBack.current?.focus({ preventScroll: true });
    else setReview((current) => current?.inPane ? null : current);
  }, [activityOpen]);

  // Restore against the committed pane, once its inert attribute is gone.
  // This intent belongs to the keyed conversation, not a later animation frame.
  useLayoutEffect(() => {
    const destination = focusAfterExit.current;
    if (destination === "chat" && !activityOpen) {
      focusAfterExit.current = null;
      activityTrigger.current?.focus({ preventScroll: true });
    } else if (destination === "activity" && !batchOpen) {
      focusAfterExit.current = null;
      if (!activityOpen) return;
      const target = opener.current;
      (target?.isConnected && !target.closest("[inert]") ? target : activityBack.current)?.focus({ preventScroll: true });
    }
  }, [activityOpen, batchOpen]);

  const backToChat = () => {
    focusAfterExit.current = "chat";
    appActivity?.onOpenChange(false);
  };

  const open = (id: string, button: HTMLElement) => {
    const inPane = waitingBatches.some((row) => row.id === id);
    const queue = inPane ? [id] : (appActivity ? active : decisions.pending).map((row) => row.id);
    const at = queue.indexOf(id);
    if (at < 0) return;
    if (inPane && !activityOpen) appActivity?.onOpenChange(true);
    onReview?.();
    opener.current = button;
    store.clearNotice();
    setReview({ queue, at, inPane });
  };
  // CAD-2364: a chip in an answer opens the same review card.
  const openRef = useRef(open);
  openRef.current = open;
  useEffect(() => store.onReviewRequest((id, button) => openRef.current(id, button)), [store]);
  const close = () => {
    if (batchOpen) focusAfterExit.current = "activity";
    setReview(null);
    if (batchOpen) return;
    window.requestAnimationFrame(() => {
      const target = opener.current;
      if (target?.isConnected && !target.closest("[inert]")) target.focus({ preventScroll: true });
      else (activity.current ?? historySummary.current)?.focus({ preventScroll: true });
    });
  };

  const loadState = decisions.phase === "error" ? (
    <p className="text-label text-fail" role="alert">
      {t("The list couldn't be loaded. It will try again.")}{" "}
      <button type="button" className="lnk" onClick={() => void store.reloadDecisions()}>{t("Retry")}</button>
    </p>
  ) : decisions.phase === "unavailable" ? (
    <p className="text-label text-fail" role="alert">{t("Decisions are unavailable.")}</p>
  ) : null;

  const reviewButton = (write: StagedWrite, title: string) => (
    <button type="button" className="btn btn-sm" aria-label={`${t("Review")} \u2068${title}\u2069`} onClick={(event) => open(write.id, event.currentTarget)}>
      {t("Review")}
    </button>
  );
  const historyRows = (appActivity ? activityOpen : showActivity) ? history.map((write) => {
    if (isInlineTool(write)) return <li key={write.id}>{inlineCard(write, !liveRows.has(write.id))}</li>;
    const outcome = outcomeOf(write);
    const label = outcome === "applied" ? t("Applied") : outcome === "denied" ? t("Denied") : outcome === "failed" ? t("Did not apply") : t("Result not confirmed");
    const receiptId = appActivity && outcome === "applied" ? write.result?.record?.id ?? write.result?.ticket : undefined;
    return (
      <li key={write.id} className="text-label text-ink-300">
        <bdi>{isolate(write.kind === "reminder_propose" ? titleOf(write, t) : write.title)}</bdi> · {label}{outcome === "failed" ? ` · ${t(failureReason(write))}` : ""}
        {receiptId && visible(receiptId) === receiptId && (
          <details className="app-chat-receipt-actions">
            <summary className="btn btn-sm" aria-label={t("More actions")}>⋯</summary>
            <IdToken id={receiptId} showCopyLabel />
          </details>
        )}
      </li>
    );
  }) : null;
  const detail = review !== null && (
    <StagedWriteDetail
      decisions={decisions}
      store={store}
      queue={review.queue}
      at={review.at}
      readOnly={false}
      batchInPane={review.inPane}
      onAt={(at) => setReview((current) => current === null ? null : { ...current, at })}
      onClose={close}
    />
  );

  return (
    <>
      {appActivity?.triggerHost && createPortal(
        <button ref={activityTrigger} type="button" className="btn btn-sm app-chat-activity-trigger"
          aria-expanded={activityOpen}
          aria-label={pausedCount > 0 ? `${t("Activity")} · ${t("Paused batches")}: ${pausedCount}` : t("Activity")}
          onClick={() => appActivity.onOpenChange(true)}>
          {t("Activity")}
          {pausedCount > 0 && <span className="num" aria-hidden="true">{pausedCount}</span>}
        </button>, appActivity.triggerHost,
      )}
      {decisions.notice && review === null && <p className="m-0 text-label text-ink-300" role="status">{noticeText(decisions.notice, t)}</p>}
      {showActivity && (loadState !== null || active.length > 0) && (
        <section ref={activity} className="app-assistant-activity" aria-label={t("Decisions")} tabIndex={-1}>
          {loadState}
          {active.map((write) => {
            if (isInlineTool(write)) return inlineCard(write, !liveRows.has(write.id));
            const source = sourceLine(write, t);
            const title = isolate(write.kind === "reminder_propose" ? titleOf(write, t) : write.title);
            const batchBadge = write.batch
              ? write.batch.status === "running"
                ? `${t("Running")} · ${write.batch.completedCount}/${write.batch.totalCount}`
                : write.batch.status === "partial_failed"
                  ? write.batch.completedCount === 0 ? t("Paused") : t("Partially applied · {done}/{total}").replace("{done}", String(write.batch.completedCount)).replace("{total}", String(write.batch.totalCount))
                  : `${write.batch.totalCount} ${t("items")}`
              : t("Waiting");
            return (
              <article className="app-assistant-card" key={write.id} data-chat-staged>
                <div className="app-assistant-card-head">
                  <strong className="text-label text-ink-100"><bdi>{title}</bdi></strong>
                  <span className="text-micro text-ink-400 num">{batchBadge}</span>
                </div>
                {source && <p className="text-label text-ink-300"><bdi>{isolate(source)}</bdi></p>}
                {reviewButton(write, title)}
              </article>
            );
          })}
        </section>
      )}
      {!appActivity && showActivity && history.length > 0 && (
        <details className="app-decision-history">
          <summary ref={historySummary} className="text-label text-ink-300">{t("Updates")} ({history.length})</summary>
          <ul>{historyRows}</ul>
        </details>
      )}
      {appActivity?.paneHost && activityOpen && createPortal(
        <>
          <section className="app-chat-activity-view" aria-label={t("Activity")} inert={batchOpen || undefined}>
            <header className="app-chat-head">
              <button ref={activityBack} type="button" className="btn btn-sm" onClick={backToChat}>← {t("Back")}</button>
              <h2 className="text-body text-ink-100">{t("Activity")}</h2>
            </header>
            <div className="app-chat-activity-body">
              {loadState}
              {decisions.notice && <p className="text-label text-ink-300" role="status">{noticeText(decisions.notice, t)}</p>}
              {waitingBatches.length > 0 && (
                <section aria-label={t("Batches")}>
                  <h3 className="text-micro text-warn">
                    {pausedCount > 0 ? `${t("Paused batches")} (${pausedCount})` : t("Running")}
                  </h3>
                  <ul className="app-chat-activity-list">
                    {waitingBatches.map((write) => {
                      const batch = write.batch!;
                      const title = isolate(write.title);
                      return (
                        <li key={write.id} className="app-chat-batch-row">
                          <div>
                            <strong className="text-label text-ink-100"><bdi>{title}</bdi></strong>
                            <p className="text-micro text-ink-400">
                              {t(batch.status === "running" ? "Running" : "Paused")} · {t("{done}/{total} completed").replace("{done}", String(batch.completedCount)).replace("{total}", String(batch.totalCount))}
                            </p>
                          </div>
                          {reviewButton(write, title)}
                        </li>
                      );
                    })}
                  </ul>
                </section>
              )}
              {history.length > 0 && (
                <section aria-label={t("History")}>
                  <h3 className="text-micro text-ink-400">{t("History")}</h3>
                  <ul className="app-chat-activity-list">{historyRows}</ul>
                </section>
              )}
              {decisions.phase === "loading" && <p className="text-label text-ink-400" role="status">{t("Loading…")}</p>}
              {decisions.phase === "ready" && waitingBatches.length === 0 && history.length === 0 && (
                <p className="text-label text-ink-400">{t("No activity yet")}</p>
              )}
            </div>
          </section>
          {review?.inPane && detail}
        </>,
        appActivity.paneHost,
      )}
      {!review?.inPane && detail}
    </>
  );
}
