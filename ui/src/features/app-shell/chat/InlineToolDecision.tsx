import { useEffect, useRef, useState, type MouseEvent } from "react";
import { ARM_MS } from "../../decisions/StagedWriteDetail";
import { externalToolDestination, externalToolReceipt, isolate, visible, type StagedWrite } from "../../decisions/stagedWrite";
import CheckActionStatus from "../../decisions/CheckActionStatus";
import Button from "../../../ui/Button";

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
  decisionUnavailable?: boolean;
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
  t,
}: {
  entry: InlineEntry;
  canAlwaysAllow: boolean;
  onDecide: (verb: InlineVerb) => void;
  onCheck: () => Promise<unknown>;
  unconfirmed: boolean;
  missing: boolean;
  externalApprovalReceipts: boolean;
  t: (key: string) => string;
}) {
  const { write, busy, alwaysAllowed, note, decisionUnavailable } = entry;
  // Same guard as the drawer: a new card ignores Approve and Always allow until armed, and a double-click.
  const armedAt = useRef(Date.now() + ARM_MS);
  const [armed, setArmed] = useState(false);
  const disclosure = useRef<HTMLElement>(null);
  useEffect(() => {
    const timer = setTimeout(() => setArmed(true), ARM_MS);
    return () => clearTimeout(timer);
  }, []);
  const guarded = (verb: InlineVerb) => (event: MouseEvent) => {
    if (event.detail > 1 || Date.now() < armedAt.current) return;
    onDecide(verb);
  };
  const { tool, connection } = names(write);
  const receipt = externalToolReceipt(write);
  const uncertain = receipt.execution === "Tool execution unconfirmed";
  const decided = missing || unconfirmed || receipt.decision !== null || uncertain;
  const legacy = write.status === "pending" && (!externalApprovalReceipts || write.externalApprovalReceipts !== true);
  const blockedNotice = !decided && !legacy && decisionUnavailable
    ? t("Decision not sent. Try again after the request refreshes.")
    : null;
  const heading = t("Run {tool} on {connection}?")
    .replace("{tool}", () => `⁨${isolate(tool)}⁩`)
    .replace("{connection}", () => `⁨${isolate(connection)}⁩`);
  const operation = operationLine(write);
  const destination = externalToolDestination(write);
  return (
    <article className="app-assistant-card" data-chat-staged data-inline-decided={decided || undefined} data-inline-decision={!decided || undefined}>
      {decided ? (
        <>
          <p className="m-0 text-label text-ink-300">
            {t(missing ? "Receipt unavailable" : receipt.decision ?? "Decision not confirmed")} · <bdi>{isolate(tool)}</bdi>
          </p>
          {missing
            ? <p className="m-0 text-label text-ink-300" role="status">{t("The latest list does not include this request. Its outcome is still unknown.")}</p>
            : receipt.execution && <p className="m-0 text-label text-ink-300">{t(receipt.execution)}</p>}
          {!missing && alwaysAllowed && <p className="m-0 text-label text-ink-400">{t("Always allowed")}</p>}
        </>
      ) : (
        <div className="app-assistant-card-head">
          <strong className="text-label text-ink-100">{heading}</strong>
          <span className="text-micro text-ink-400">{t("Waiting")}</span>
        </div>
      )}
      {!missing && destination && <p className="m-0 text-label text-ink-300"><bdi>{isolate(visible(destination))}</bdi></p>}
      {!missing && operation && <p className="m-0 text-label text-ink-300"><bdi>{isolate(operation)}</bdi></p>}
      {!missing && (
        <details>
          <summary ref={disclosure} className="text-label text-ink-300">{t("Show input")}</summary>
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
      <div className="flex gap-2">
        <Button size="sm" variant="primary" disabled={busy || !armed} onClick={guarded("approve")}>{t("Approve")}</Button>
        {canAlwaysAllow && write.kind === "custom_mcp_effect" && (
          <Button size="sm" variant="secondary" disabled={busy || !armed} onClick={guarded("always")}>{t("Always allow")}</Button>
        )}
        <Button size="sm" variant="ghost" disabled={busy} onClick={() => onDecide("reject")}>{t("Reject")}</Button>
        </div>
      )}
      {!decided && (note || blockedNotice) && <p className="m-0 text-label text-fail" role="alert">{note ?? blockedNotice}</p>}
    </article>
  );
}
