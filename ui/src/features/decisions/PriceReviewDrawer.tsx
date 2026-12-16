import { useEffect, useRef, useState } from "react";
import { useTranslate } from "../../lib/locale";
import { withPrivateOperation } from "../../lib/privateSession";
import DrawerShell from "../app-shell/shared/DrawerShell";
import { READ_ONLY_COPY } from "../home/AnswerForm";
import CheckActionStatus from "./CheckActionStatus";
import { McpActivityAudit, PriceComparison } from "./McpActivityDetail";
import { mcpActivitySubject, mcpActivityTitle, priceTimeLeft } from "./mcpActivity";
import { approvable, failureReason, isolate, outcomeOf, priceStatus, reasonText, type StagedWrite } from "./stagedWrite";
import type { DecisionsState, DecisionsStore } from "./useDecisions";

type Mode = "refresh" | "rollback";

async function prepareReview(id: string, mode: Mode) {
  return withPrivateOperation(async (operation) => {
    const response = await operation.fetch(`/api/assist/actions/${encodeURIComponent(id)}/price-review`, {
      method: "POST", credentials: "same-origin",
      headers: { accept: "application/json", "content-type": "application/json" },
      body: JSON.stringify({ mode }),
    });
    if (!response.ok) return null;
    const body: unknown = await response.json();
    if (!body || typeof body !== "object" || !("status" in body)) return null;
    if (body.status === "ready" && "actionId" in body && typeof body.actionId === "string") return { actionId: body.actionId };
    if (body.status === "conflict") return "Prices have changed since this review. Ask Atlas to compare the latest prices.";
    if (body.status === "no_changes") return "These prices already match. No update is needed.";
    return "This preview cannot be reused. Ask Atlas for a new comparison.";
  });
}

export default function PriceReviewDrawer({ write, store, decisions, blocked, busy, uncertain, arming, onDecide, onCheck, onClose }: {
  write: StagedWrite;
  store: DecisionsStore;
  decisions: DecisionsState;
  blocked: boolean;
  busy: boolean;
  uncertain: boolean;
  arming: boolean;
  onDecide: (verb: "approve" | "deny", id: string, clicks: number) => void;
  onCheck: () => Promise<void>;
  onClose: () => void;
}) {
  const t = useTranslate();
  const mcp = write.customMcp!;
  const activity = mcp.activity!;
  const review = activity.priceReview;
  const attempt = decisions.attempts.get(write.id);
  const pending = write.status === "pending";
  const applied = outcomeOf(write) === "applied";
  const check = uncertain || (pending && attempt?.phase === "elsewhere") || outcomeOf(write) === "unconfirmed";
  const expired = pending && !!review && !approvable(write);
  const refreshable = expired && (!write.result || write.result.code === "expired");
  const mode = refreshable ? "refresh" : applied && review?.receipt?.verified ? "rollback" : null;
  const canPropose = mode && decisions.priceRecovery && !blocked && !check && !review?.replacedBy;
  const canDecide = pending && !expired && !check && !blocked;
  const [preparing, setPreparing] = useState(false);
  const [message, setMessage] = useState("");
  const current = useRef(true);
  useEffect(() => {
    current.current = true;
    return () => { current.current = false; };
  }, []);
  const refresh = decisions.approvalRefresh;
  const paused = busy || preparing || refresh !== "idle";
  const title = pending && !expired && !check ? mcpActivityTitle(activity, t) : priceStatus(write, t, check);
  const openPreview = async (opener: HTMLElement) => {
    if (paused || blocked || check || !decisions.priceRecovery || (!review?.replacedBy && !canPropose)) return;
    setPreparing(true);
    setMessage("");
    const next = review?.replacedBy ? { actionId: review.replacedBy } : await prepareReview(write.id, mode!).catch(() => null);
    if (!current.current) return;
    if (typeof next === "string") {
      setPreparing(false);
      setMessage(next);
      return;
    }
    // A lost response may already have staged the replacement. Read back
    // the owner list and navigate only to the exact linked comparison.
    const rows = await store.reloadDecisions();
    if (!current.current) return;
    setPreparing(false);
    const replacement = rows?.find((row) => {
      const source = row.customMcp?.activity?.priceReview?.source;
      return source?.actionId === write.id && (!next || row.id === next.actionId) && (review?.replacedBy || source.mode === mode);
    });
    if (replacement) store.requestReview(replacement.id, opener);
    else setMessage("Could not confirm a new preview. Check recent activity before trying again.");
  };
  return (
    <DrawerShell kind="staged" modal trapFocus scrim="board" size="md" preventClose={busy || preparing}
      label={title} title={title} kicker={<bdi>{isolate(mcp.connectionName)}</bdi>}
      subtitle={<bdi>{mcpActivitySubject(activity, t)}</bdi>} onClose={onClose}
      foot={<div className="crm-drawer-actions">
        {check ? <CheckActionStatus onCheck={onCheck} /> : canDecide ? <>
          {review && <button type="button" className="btn btn-sm btn-primary" disabled={paused || arming} onClick={(event) => onDecide("approve", write.id, event.detail)}>
            {t(attempt?.phase === "busy" && attempt.verb === "approve" ? "Applying…" : "Apply prices")}
          </button>}
          <button type="button" className="btn btn-sm" disabled={paused || arming} onClick={(event) => onDecide("deny", write.id, event.detail)}>{t("Reject")}</button>
        </> : !blocked && decisions.priceRecovery && (review?.replacedBy || canPropose) ? (
          <button type="button" className="btn btn-sm btn-primary" disabled={paused} onClick={(event) => void openPreview(event.currentTarget)}>
            {t(preparing ? "Checking prices…" : review?.replacedBy ? "View newer preview" : mode === "refresh" ? "Refresh preview" : "Preview rollback")}
          </button>
        ) : null}
        {!check && refresh === "failed" && <CheckActionStatus purpose="request" onCheck={() => store.reloadDecisions()} />}
        <button type="button" className="btn btn-sm btn-ghost" disabled={busy || preparing} onClick={onClose}>{t(canDecide ? "Decide later" : "Close")}</button>
      </div>}
    >
      <div className="dx-panel">
        <section className="dx-kv-card dx-tool-effect" role="status">
          {check ? <p>{t("We could not confirm the result. It may already have gone through, so do not approve again; check first.")}</p>
            : attempt?.phase === "busy" ? <p>{t("Waiting for the result…")}</p>
            : pending && review?.replacedBy ? <p>{t("This preview was replaced. Only the newer comparison can be approved.")}</p>
            : expired ? <p>{t(canPropose ? "This preview expired. Refresh to check live prices before deciding." : "This price review expired. Ask Atlas for a new preview.")}</p>
            : pending && review ? <><strong className="text-label">{priceTimeLeft(review, t)} · {t("Expires at {time}").replace("{time}", new Date(review.expiresAt * 1000).toLocaleTimeString([], { hour: "2-digit", minute: "2-digit" }))}</strong><p>{t(activity.effect!)}</p></>
            : applied ? <p>{t(review?.receipt?.verified ? "EMW confirmed every price below at the time of the update." : review?.receipt ? "The saved prices did not all match. Check live prices before making another change." : "EMW reported success. Live prices were not independently verified.")}</p>
            : !pending ? <p>{t(write.status === "denied" ? "This request was rejected. It did not change any prices." : "EMW did not confirm this update. Check live prices before starting again.")}</p> : null}
          {canPropose && mode === "rollback" && <p>{t("Preview rollback compares the previous prices with the store. It does not apply them.")}</p>}
        </section>
        {blocked && <p className="issue-peek-note warn m-0">{t(READ_ONLY_COPY)}</p>}
        {attempt?.phase === "refused" && <p role="alert">{t(attempt.message)}</p>}
        {message && <p className="issue-peek-note warn m-0" role="status">{t(message)}</p>}
        {pending && !check && !expired && write.result?.ok === false && (
          <p className="issue-peek-note warn m-0" role="status">
            {t("The last approval attempt did not finish: {reason}. It is still waiting; check before approving again.").replace("{reason}", reasonText(failureReason(write), t))}
          </p>
        )}
        {refresh !== "idle" && !check && !busy && <p role="status">{t(refresh === "refreshing" ? "Refreshing request…" : "Could not refresh. Showing the last known status.")}</p>}
        <PriceComparison activity={activity} pending={pending && !expired && !check && write.result === null} t={t} />
        <details><summary>{t("Technical details & audit")}</summary><McpActivityAudit write={write} mcp={mcp} t={t} /></details>
      </div>
    </DrawerShell>
  );
}
