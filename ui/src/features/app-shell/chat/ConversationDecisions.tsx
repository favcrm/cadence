import { useEffect, useLayoutEffect, useMemo, useRef, useState } from "react";
import { useTranslate } from "../../../lib/locale";
import StagedWriteDetail, { noticeText } from "../../decisions/StagedWriteDetail";
import { failureReason, isolate, outcomeOf, sourceLine, titleOf, type StagedWrite } from "../../decisions/stagedWrite";
import { api } from "../../../lib/api";
import { customMcpErrorText } from "../../settings/customMcpView";
import InlineToolDecision, { isInlineTool, type InlineEntry, type InlineVerb } from "./InlineToolDecision";
import { conversationDecisions, useDecisions, type DecisionsStore } from "../../decisions/useDecisions";

/** The caller keys this component by the selected, server-proven conversation. */
export default function ConversationDecisions({
  conversation,
  revision,
  onPendingChange,
  onReview,
  store: shared,
  canAlwaysAllow = false,
  showActivity = true,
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
}) {
  const t = useTranslate();
  const [store] = useState(() => shared ?? conversationDecisions(conversation));
  const decisions = useDecisions(true, store);
  const [review, setReview] = useState<{ queue: string[]; at: number } | null>(null);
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
  const inActivity = (row: StagedWrite) => isInlineTool(row) && (row.status === "pending" || inline[row.id] !== undefined);
  const active = [...decisions.pending, ...decisions.decided.filter(inActivity), ...missing.filter(inActivity)];
  const history = [...decisions.decided.filter((row) => !inActivity(row)), ...missing.filter((row) => !inActivity(row))];
  const opener = useRef<HTMLElement | null>(null);
  const activity = useRef<HTMLElement | null>(null);
  const historySummary = useRef<HTMLElement | null>(null);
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
    onPendingChange?.(conversation, decisions.pending.length > 0);
  }, [conversation, decisions.pending.length, onPendingChange]);

  useEffect(() => {
    if (previousRevision.current !== revision) store.backgroundReload();
    previousRevision.current = revision;
  }, [revision, store]);

  const open = (id: string, button: HTMLElement) => {
    const queue = decisions.pending.map((row) => row.id);
    const at = queue.indexOf(id);
    if (at < 0) return;
    onReview?.();
    opener.current = button;
    store.clearNotice();
    setReview({ queue, at });
  };
  // CAD-2364: a chip in an answer opens the same review card.
  const openRef = useRef(open);
  openRef.current = open;
  useEffect(() => store.onReviewRequest((id, button) => openRef.current(id, button)), [store]);
  const close = () => {
    setReview(null);
    window.requestAnimationFrame(() => {
      if (opener.current?.isConnected) opener.current.focus();
      else (activity.current ?? historySummary.current)?.focus();
    });
  };

  return (
    <>
      {decisions.notice && review === null && <p className="m-0 text-label text-ink-300" role="status">{noticeText(decisions.notice, t)}</p>}
      {showActivity && (decisions.phase === "error" || decisions.phase === "unavailable" || active.length > 0) && (
        <section ref={activity} className="app-assistant-activity" aria-label={t("Decisions")} tabIndex={-1}>
          {decisions.phase === "error" && (
            <p className="text-label text-fail" role="alert">
              {t("The list couldn't be loaded. It will try again.")} {" "}
              <button type="button" className="lnk" onClick={() => void store.reloadDecisions()}>{t("Retry")}</button>
            </p>
          )}
          {decisions.phase === "unavailable" && (
            <p className="text-label text-fail" role="alert">{t("Decisions are unavailable.")}</p>
          )}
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
                <button type="button" className="btn btn-sm" aria-label={`${t("Review")} \u2068${title}\u2069`} onClick={(event) => open(write.id, event.currentTarget)}>
                  {t("Review")}
                </button>
              </article>
            );
          })}
        </section>
      )}
      {showActivity && history.length > 0 && (
        <details className="app-decision-history">
          <summary ref={historySummary} className="text-label text-ink-300">{t("Updates")} ({history.length})</summary>
          <ul>
            {history.map((write) => {
              if (isInlineTool(write)) return <li key={write.id}>{inlineCard(write, !liveRows.has(write.id))}</li>;
              const outcome = outcomeOf(write);
              const label = outcome === "applied" ? t("Applied") : outcome === "denied" ? t("Denied") : outcome === "failed" ? t("Did not apply") : t("Result not confirmed");
              return (
                <li key={write.id} className="text-label text-ink-300">
                  <bdi>{isolate(write.kind === "reminder_propose" ? titleOf(write, t) : write.title)}</bdi> · {label}{outcome === "failed" ? ` · ${t(failureReason(write))}` : ""}
                </li>
              );
            })}
          </ul>
        </details>
      )}
      {review !== null && (
        <StagedWriteDetail
          decisions={decisions}
          store={store}
          queue={review.queue}
          at={review.at}
          readOnly={false}
          onAt={(at) => setReview((current) => current === null ? null : { ...current, at })}
          onClose={close}
        />
      )}
    </>
  );
}
