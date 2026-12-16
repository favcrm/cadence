import { useEffect, useRef, useState, type MouseEvent } from "react";
import { ARM_MS } from "../../decisions/StagedWriteDetail";
import { approvable, externalToolDestination, externalToolReceipt, isolate, visible, type StagedWrite } from "../../decisions/stagedWrite";
import { PriceComparison } from "../../decisions/McpActivityDetail";
import { priceTimeLeft } from "../../decisions/mcpActivity";
import CheckActionStatus from "../../decisions/CheckActionStatus";
import type { ApprovalRefreshState } from "../../decisions/useDecisions";

/** CAD-2755: the staged writes decided right in the chat card, with no drawer. */
export const isInlineTool = (write: StagedWrite): boolean =>
  write.kind === "custom_mcp_effect" || write.kind === "connected_effect";

export type InlineVerb = "approve" | "always" | "reject";

export interface InlineEntry {
  write: StagedWrite;
  busy: boolean;
  /** Standing permission is separate from the decision and provider receipt. */
  alwaysAllowed?: boolean;
  /** One line shown under the result or the buttons: a refusal or a failure. */
  note?: string;
}

function names(write: StagedWrite): { tool: string; connection: string } {
  if (write.customMcp) return { tool: write.customMcp.tool, connection: write.customMcp.connectionName };
  const c = write.connected;
  return { tool: c?.slug ?? write.title, connection: c?.preview?.toolkitLabel ?? c?.toolkit ?? "" };
}

/** The operation or the main input, when the staged write names one. */
function operationLine(write: StagedWrite): string | null {
  const preview = write.customMcp?.preview ?? write.connected?.preview;
  if (preview?.title) return preview.title;
  const first = write.changes[0];
  if (first === undefined || typeof first.after !== "string") return null;
  return `${first.label}: ${first.after}`;
}

export default function InlineToolDecision({
  entry,
  canAlwaysAllow,
  onDecide,
  onCheck,
  unconfirmed,
  missing,
  externalApprovalReceipts,
  approvalRefresh,
  onRefresh,
  t,
}: {
  entry: InlineEntry;
  canAlwaysAllow: boolean;
  onDecide: (verb: InlineVerb) => void;
  onCheck: () => Promise<unknown>;
  unconfirmed: boolean;
  missing: boolean;
  externalApprovalReceipts: boolean;
  approvalRefresh: ApprovalRefreshState;
  onRefresh: () => Promise<unknown>;
  t: (key: string) => string;
}) {
  const { write, busy, alwaysAllowed, note } = entry;
  // Same guard as the drawer: a new card ignores Approve and Always allow until armed, and a double-click.
  const armedAt = useRef(Date.now() + ARM_MS);
  const [armed, setArmed] = useState(false);
  const disclosure = useRef<HTMLElement>(null);
  const approveButton = useRef<HTMLButtonElement>(null);
  useEffect(() => {
    const timer = setTimeout(() => setArmed(true), ARM_MS);
    return () => clearTimeout(timer);
  }, []);
  const guarded = (verb: InlineVerb) => (event: MouseEvent) => {
    if (approvalRefresh !== "idle" || event.detail > 1 || Date.now() < armedAt.current) return;
    onDecide(verb);
  };
  const { tool, connection } = names(write);
  const activity = write.customMcp?.activity;
  const activityTitle = activity?.title ? t(activity.title) : undefined;
  const receipt = externalToolReceipt(write);
  const execution = receipt.execution === "Applied" ? activity?.completedLabel ?? receipt.execution : receipt.execution;
  const uncertain = receipt.execution === "Tool execution unconfirmed";
  const decided = missing || unconfirmed || receipt.decision !== null || uncertain;
  const legacy = write.status === "pending" && (!externalApprovalReceipts || write.externalApprovalReceipts !== true);
  const refreshBlocked = approvalRefresh !== "idle";
  const showApprovalRefresh = !decided && !legacy && !busy && refreshBlocked;
  const heading = activityTitle ?? t("Run {tool} on {connection}?")
    .replace("{tool}", () => `⁨${isolate(tool)}⁩`)
    .replace("{connection}", () => `⁨${isolate(connection)}⁩`);
  const priceDecision = activity?.priceReview !== undefined;
  const operation = priceDecision ? null : operationLine(write);
  const inactive = priceDecision && !approvable(write);
  const destination = externalToolDestination(write);
  const connectionLabel = activityTitle && connection !== destination ? connection : "";
  return (
    <article className="app-assistant-card" data-chat-staged data-inline-decided={decided || undefined} data-inline-decision={!decided || undefined}>
      {decided ? (
        <>
          <p className="m-0 text-label text-ink-300">
            {t(missing ? "Receipt unavailable" : receipt.decision ?? "Decision not confirmed")} · <bdi>{isolate(activityTitle ?? tool)}</bdi>
          </p>
          {missing
            ? <p className="m-0 text-label text-ink-300" role="status">{t("The latest list does not include this request. Its outcome is still unknown.")}</p>
            : execution && <p className="m-0 text-label text-ink-300">{t(execution)}</p>}
          {!missing && alwaysAllowed && <p className="m-0 text-label text-ink-400">{t("Always allowed")}</p>}
        </>
      ) : (
        <div className="app-assistant-card-head">
          <strong className="text-label text-ink-100">{heading}</strong>
          <span className="text-micro text-ink-400">{activity?.priceReview ? activity.priceReview.replacedBy ? t("Preview replaced") : inactive ? t("Preview expired") : priceTimeLeft(activity.priceReview, t) : priceDecision ? t("Incomplete price review") : t("Waiting")}</span>
        </div>
      )}
      {!missing && (connectionLabel || destination) && (
        <p className="m-0 text-label text-ink-300">
          {connectionLabel && <bdi>{isolate(visible(connectionLabel))}</bdi>}
          {connectionLabel && destination && " · "}
          {destination && <bdi>{isolate(visible(destination))}</bdi>}
        </p>
      )}
      {!decided && !legacy && !inactive && activity?.effect && <p className="m-0 text-label text-ink-300">{t(activity.effect)}</p>}
      {!decided && inactive && activity?.priceReview && !activity.priceReview.replacedBy && <p className="m-0 text-label text-ink-300">{t("This price review expired. Ask Atlas for a new preview.")}</p>}
      {!missing && operation && <p className="m-0 text-label text-ink-300"><bdi>{isolate(operation)}</bdi></p>}
      {!missing && activity && <PriceComparison activity={activity} pending={!decided && !inactive} t={t} />}
      {!missing && (
        <details>
          <summary ref={disclosure} className="text-label text-ink-300">{t(priceDecision ? "Technical details & audit" : "Show input")}</summary>
          <pre className="text-label text-ink-300" style={{ whiteSpace: "pre-wrap", overflowWrap: "anywhere" }}>{isolate(write.raw)}</pre>
        </details>
      )}
      {decided ? (
        <>
          {!missing && note && <p className="m-0 text-label text-ink-400" role="status">{note}</p>}
          {!missing && legacy && <p className="m-0 text-label text-ink-400">{t("External decisions require a newer board API.")} {t("For a request staged before the upgrade, check its original outcome before starting a fresh request.")}</p>}
          {(missing || uncertain || (unconfirmed && receipt.decision === null)) && <CheckActionStatus onCheck={onCheck} returnFocusTo={disclosure} />}
        </>
      ) : legacy ? (
        <p className="m-0 text-label text-ink-400">{t("External decisions require a newer board API.")} {t("For a request staged before the upgrade, check its original outcome before starting a fresh request.")}</p>
      ) : (
        <div className="flex flex-wrap gap-2">
          {!inactive && <button ref={approveButton} type="button" className="btn btn-sm btn-primary" disabled={busy || !armed || !approvable(write)} aria-disabled={refreshBlocked || undefined} onClick={guarded("approve")}>
            {t(activity?.approveLabel ?? "Approve")}
          </button>}
          {!priceDecision && canAlwaysAllow && write.kind === "custom_mcp_effect" && (
            <button type="button" className="btn btn-sm" disabled={busy || !armed} aria-disabled={refreshBlocked || undefined} onClick={guarded("always")}>{t("Always allow")}</button>
          )}
          {!(inactive && activity?.priceReview) && <button type="button" className="btn btn-sm btn-ghost" disabled={busy} aria-disabled={refreshBlocked || undefined} onClick={() => { if (!refreshBlocked) onDecide("reject"); }}>{t("Reject")}</button>}
          {showApprovalRefresh && approvalRefresh === "failed" && <CheckActionStatus purpose="request" onCheck={onRefresh} returnFocusTo={approveButton} />}
        </div>
      )}
      {!decided && note && <p className="m-0 text-label text-fail" role="alert">{note}</p>}
      {showApprovalRefresh && (
        <p className={`m-0 text-label ${approvalRefresh === "failed" ? "text-fail" : "text-ink-300"}`} role="status">
          {t(approvalRefresh === "refreshing" ? "Refreshing request…" : "Could not refresh this request. No decision was sent.")}
        </p>
      )}
    </article>
  );
}
