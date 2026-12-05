import { useEffect, useState } from "react";
import { useTranslate } from "../../lib/locale";
import { notifyPrivateSessionRequired, onPrivateReadsPaused, withPrivateOperation } from "../../lib/privateSession";
import { sessionHeaders } from "../../lib/sessionKey";
import { IconClose } from "../../ui/icons";
import StagedWriteDetail, { noticeText } from "../decisions/StagedWriteDetail";
import { deliveryDecisionAttemptIds, deliveryDecisions, useDecisions } from "../decisions/useDecisions";
import { parseIncomingDeliveryRead, type IncomingDelivery, type IncomingDeliveryRead } from "./incomingDelivery";

type ReadState = { status: "loading" | "denied" | "unavailable" | "unconfirmed" } | { status: "ready"; value: IncomingDeliveryRead };

function DeliveryProposalReview({ endpointId, deliveryId, id, open, onOpen, onClose }: {
  endpointId: string; deliveryId: string; id: string; open: boolean; onOpen: () => void; onClose: () => void;
}) {
  const t = useTranslate();
  const [store] = useState(() => deliveryDecisions(endpointId, deliveryId, id));
  const decisions = useDecisions(true, store);
  if (!open) {
    const attempt = decisions.attempts.get(id)?.phase;
    const unresolved = attempt === "busy" || attempt === "unconfirmed";
    if (!decisions.notice && !unresolved) return null;
    return <div>
      {decisions.notice && <p className="m-0 text-label text-ink-300" role="status">{noticeText(decisions.notice, t, "delivery")}</p>}
      {(unresolved || decisions.notice?.outcome !== "still-waiting") &&
        <button type="button" className="btn btn-ghost" onClick={onOpen}>{t(unresolved ? "Check decision" : "View decision")}</button>}
    </div>;
  }
  if (decisions.phase !== "ready") return <div role="status">
    <p>{decisions.phase === "unavailable" ? t("Staged approvals are not available in this view.") : decisions.phase === "error" ? t("Incoming delivery unavailable.") : t("Loading…")}</p>
    {decisions.phase === "error" && <button type="button" onClick={() => void store.reloadDecisions()}>{t("Retry")}</button>}
    <button type="button" onClick={onClose}>{t("Close")}</button>
  </div>;
  return <StagedWriteDetail decisions={decisions} store={store} queue={[id]} at={0}
    readOnly={false} onAt={() => {}} onClose={onClose} />;
}

export default function IncomingDeliveryBody({ view, timeZone, receiptOnly = false, sheet = false, expanded = false, canExpand = false, onExpand, onClose, onPaneClose }: {
  view: IncomingDelivery; timeZone?: string; receiptOnly?: boolean; sheet?: boolean; expanded?: boolean; canExpand?: boolean;
  onExpand?: () => void; onClose: () => void; onPaneClose?: () => void;
}) {
  const t = useTranslate();
  const [state, setState] = useState<ReadState>({ status: "loading" });
  const [attempt, setAttempt] = useState(0);
  const [proposal, setProposal] = useState<{ endpointId: string; deliveryId: string; id: string; open: boolean } | null>(null);
  useEffect(() => {
    const controller = new AbortController();
    const unsubscribe = onPrivateReadsPaused(() => { controller.abort(); setState({ status: "denied" }); });
    setState({ status: "loading" });
    void withPrivateOperation(async (operation) => {
      const response = await operation.fetch(`/api/incoming-deliveries/${encodeURIComponent(view.endpoint_id)}/${encodeURIComponent(view.id)}`, { headers: sessionHeaders(), cache: "no-store" });
      if (!response.ok) {
        if (response.status === 401) {
          const body: unknown = await response.json().catch(() => null);
          notifyPrivateSessionRequired(response.status, body, operation);
        }
        if (response.status === 404) {
          const body = await response.json().catch(() => null);
          if (body?.error?.code === "delivery_unconfirmed") return { status: "unconfirmed" } as const;
        }
        return { status: response.status === 401 || response.status === 403 ? "denied" : "unavailable" } as const;
      }
      const body: unknown = await response.json();
      operation.assertCurrent();
      const value = parseIncomingDeliveryRead(body, view.endpoint_id, view.id);
      return value ? { status: "ready", value } as ReadState : { status: "unavailable" } as ReadState;
    }, controller.signal).then((result) => { if (!controller.signal.aborted) setState(result); })
      .catch(() => { if (!controller.signal.aborted) setState({ status: "unavailable" }); });
    return () => { controller.abort(); unsubscribe(); };
  }, [view.endpoint_id, view.id, attempt]);
  const pending = !receiptOnly && state.status === "ready" ? state.value.proposals : undefined;
  const mayReview = pending !== undefined;
  const retained = mayReview ? deliveryDecisionAttemptIds(view.endpoint_id, view.id) : [];
  const selection = proposal?.endpointId === view.endpoint_id && proposal.deliveryId === view.id ? proposal : null;
  const proposalIds = pending
    ? [...new Set([...pending.map(({ id }) => id), ...retained])].filter((id) => selection?.id !== id || !retained.includes(id))
    : [];

  const d = state.status === "ready" ? state.value.delivery : null;
  const evidence = state.status === "ready" ? state.value.evidence : null;
  const receivedAt = d ? new Date(d.received_at ?? d.created_at) : null;
  const rows: [string, string | null][] = d ? [
    [t("From"), d.sender], [t("Endpoint"), d.endpoint_slug], [t("Endpoint ID"), d.endpoint_id], [t("Delivery target"), d.target_kind && t(d.target_kind)],
    [t("Received"), receivedAt && Number.isFinite(receivedAt.getTime())
      ? receivedAt.toLocaleString(undefined, timeZone ? { timeZone, timeZoneName: "short" } : undefined)
      : null],
    [t("Delivery"), t(d.outcome === "unconfirmed" ? "Delivery unconfirmed" : d.outcome)],
    [t("Event ID"), d.event_id], [t("Delivery ID"), d.id], [t("Routine ID"), d.routine_id],
    [t("Run ID"), d.run_id], [t("Run status"), d.run_status && t(d.run_status)],
    [t("Authentication"), d.auth_withheld ? t("Withheld") : t("Not withheld")],
  ] : [];
  return <>
    <header className="cv-head">
      {sheet && <button type="button" className="cv-iconbtn cv-back" onClick={onClose} aria-label={t("Back to chat")}>←</button>}
      <span className="cv-title"><b>{t("Incoming delivery")}</b><span className="cv-appview-sub">{t("read-only")}</span></span>
      {!sheet && <>{onExpand && <button type="button" className="cv-iconbtn" onClick={onExpand} disabled={!canExpand} aria-pressed={expanded} aria-label={t("Expand canvas")}>⛶</button>}<button type="button" className="cv-iconbtn" onClick={onPaneClose ?? onClose} aria-label={t(onPaneClose ? "Close pane" : "Close canvas")}><IconClose size={12} /></button></>}
    </header>
    <div className="cv-body cv-record-body" data-canvas-body data-incoming-delivery>
      {selection && (mayReview || state.status === "loading") && <DeliveryProposalReview
        key={JSON.stringify([selection.endpointId, selection.deliveryId, selection.id])}
        endpointId={selection.endpointId} deliveryId={selection.deliveryId} id={selection.id} open={selection.open}
        onOpen={() => setProposal({ ...selection, open: true })}
        onClose={() => { setProposal({ ...selection, open: false }); setAttempt((n) => n + 1); }} />}
      {state.status === "loading" && <p role="status">{t("Loading delivery…")}</p>}
      {(state.status === "denied" || state.status === "unavailable" || state.status === "unconfirmed") && <div role="status">
        <p>{state.status === "denied" ? t("Delivery access is unavailable. Check your session or permissions.")
          : state.status === "unconfirmed" ? t("Delivery unconfirmed") : t("Incoming delivery unavailable.")}</p>
        <button type="button" className="btn btn-ghost" onClick={() => setAttempt((n) => n + 1)}>{t("Retry")}</button>
      </div>}
      {d && evidence && <>
        <h2 className="rv-subject break-words">{d.subject || (d.kind === "email" ? t("Incoming email") : t("Incoming webhook"))}</h2>
        <h3>{t("Delivery trace")}</h3>
        <dl className="rv-meta">{rows.filter(([, value]) => value !== null && value !== "").map(([label, value]) => <div className="rv-metarow" key={label}><dt>{label}</dt><dd className="break-words">{value}</dd></div>)}</dl>
        {proposalIds.length > 0 && <>
          <h3>{t("Proposed actions")}</h3>
          <ul>{proposalIds.map((id) => <li key={id}>
            <button type="button" className="btn btn-ghost" onClick={() => setProposal({ endpointId: view.endpoint_id, deliveryId: view.id, id, open: true })}>{t(retained.includes(id) ? "Check decision" : "Review request")} · {id}</button>
          </li>)}</ul>
        </>}
        <h3>{t("Evidence")}</h3>
        {evidence.state === "available" ? <><div className="rv-text break-words">{evidence.text ?? t("No text available.")}</div>{evidence.attachments.length > 0 && <ul className="rv-files" aria-label={t("Attachments")}>{evidence.attachments.map((file, i) => <li className="rv-file" key={i}>{file.name} · {file.size} {t("bytes")}</li>)}</ul>}</> : <p>{evidence.state === "withheld" ? t("Evidence withheld.") : t("Evidence unavailable.")}</p>}
      </>}
    </div>
    <footer className="cv-foot"><span className="cv-foot-ro">{t("read-only")}</span></footer>
  </>;
}
