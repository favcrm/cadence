import { useCallback, useEffect, useLayoutEffect, useRef, useState } from "react";
import { createPortal } from "react-dom";
import { useTranslate } from "../../lib/locale";
import { notifyPrivateSessionRequired, onPrivateReadsPaused, withPrivateOperation } from "../../lib/privateSession";
import type { Route } from "../../lib/router";
import { sessionHeaders } from "../../lib/sessionKey";
import { navigate } from "../../lib/useLocation";
import Button from "../../ui/Button";
import { SHEET_BELOW } from "../canvas/canvasStore";
import IncomingDeliveryBody from "../canvas/IncomingDeliveryBody";
import { parseIncomingDelivery, type IncomingDelivery } from "../canvas/incomingDelivery";
import { EmptyCard, Loading, Note, WikiToolbar } from "./shared";
import { agentEmailPath } from "./paths";
import "../canvas/canvas.css";

type EmailRows = { rows: IncomingDelivery[]; time: Intl.DateTimeFormat; zone: string; partial: boolean };
type Read = { state: "loading" | "denied" | "error" } | { state: "ready"; value: EmailRows };

function parseList(value: unknown): EmailRows | null {
  if (!value || typeof value !== "object") return null;
  const { v, deliveries, time_zone: zone, stored_mail_partial: partial } = value as Record<string, unknown>;
  if (v !== 1 || !Array.isArray(deliveries) || deliveries.length > 50 || typeof zone !== "string") return null;
  const rows: IncomingDelivery[] = [];
  for (const candidate of deliveries) {
    const row = parseIncomingDelivery(candidate);
    if (!row || row.kind !== "email") return null;
    rows.push(row);
  }
  try {
    const time = new Intl.DateTimeFormat(undefined, { timeZone: zone, timeStyle: "short" });
    return { rows, time, zone, partial: partial === true };
  } catch {
    return null;
  }
}

export default function AgentEmailPane({ path, agentId, date, navHref }: {
  path: string; agentId: string; date?: string; navHref: (route: Route) => string;
}) {
  const t = useTranslate();
  const [read, setRead] = useState<Read>({ state: "loading" });
  const [attempt, setAttempt] = useState(0);
  const [invalidDate, setInvalidDate] = useState(false);
  // The dated pane is keyed by its route. A receipt must never reopen or
  // replace a retained chat Canvas tab.
  const [receipt, setReceipt] = useState<{ row: IncomingDelivery; zone: string } | null>(null);
  const opener = useRef<HTMLElement | null>(null);
  const drawer = useRef<HTMLDialogElement | null>(null);
  const receiptOpen = receipt !== null;
  const closeReceipt = useCallback(() => {
    drawer.current?.close();
    setReceipt(null);
    opener.current?.focus();
  }, []);
  useLayoutEffect(() => {
    const element = drawer.current;
    if (!receiptOpen || !element) return;
    const narrow = window.matchMedia(`(width < ${SHEET_BELOW}px)`);
    const show = () => {
      if (element.open) element.close();
      if (narrow.matches) element.showModal();
      else element.show();
      element.querySelector("button")?.focus();
    };
    const escape = (event: KeyboardEvent) => {
      if (narrow.matches || event.key !== "Escape" || event.defaultPrevented) return;
      event.preventDefault();
      closeReceipt();
    };
    show();
    narrow.addEventListener("change", show);
    window.addEventListener("keydown", escape);
    return () => {
      narrow.removeEventListener("change", show);
      window.removeEventListener("keydown", escape);
    };
  }, [receiptOpen, closeReceipt]);
  useEffect(() => {
    if (!date) return;
    const controller = new AbortController();
    const unsubscribe = onPrivateReadsPaused(() => {
      controller.abort();
      setReceipt(null);
      setRead({ state: "denied" });
    });
    setRead({ state: "loading" });
    void withPrivateOperation(async (operation): Promise<Read> => {
      const query = new URLSearchParams({ agent_id: agentId, date });
      const res = await operation.fetch(`/api/incoming-deliveries?${query}`, { headers: sessionHeaders(), cache: "no-store" });
      if (res.status === 401) notifyPrivateSessionRequired(401, await res.json().catch(() => null), operation);
      if (!res.ok) return { state: res.status === 401 || res.status === 403 ? "denied" : "error" };
      const body: unknown = await res.json();
      operation.assertCurrent();
      const value = parseList(body);
      return value ? { state: "ready", value } : { state: "error" };
    }, controller.signal).then((result) => {
      if (!controller.signal.aborted) setRead(result);
    }).catch(() => { if (!controller.signal.aborted) setRead({ state: "error" }); });
    return () => { controller.abort(); unsubscribe(); };
  }, [agentId, date, attempt]);

  const retry = <Button onClick={() => setAttempt((n) => n + 1)}>{t("Retry")}</Button>;
  const loaded = read.state === "ready" ? read.value : null;
  return <>
    <WikiToolbar path={path} navHref={navHref} label={t("Read-only mailbox")} />
    <section className="grid gap-3 p-4" aria-label={t("Emails")}>
      <form noValidate className="flex flex-wrap items-end gap-2" onSubmit={(event) => {
        event.preventDefault();
        const selected = new FormData(event.currentTarget).get("date");
        if (typeof selected !== "string" || !/^\d{4}-\d{2}-\d{2}$/.test(selected)) {
          setInvalidDate(true);
          return;
        }
        setInvalidDate(false);
        navigate(navHref({ screen: "wiki", mode: "browse", path: agentEmailPath(agentId, selected), query: null }));
      }}>
        <label className="grid gap-1 text-sm">
          {t("Received date")}
          <input name="date" type="date" required defaultValue={date} className="rounded border border-ink-200 px-2 py-1"
            aria-invalid={invalidDate || undefined}
            aria-describedby={invalidDate ? "wiki-email-date-error" : undefined}
            onChange={() => setInvalidDate(false)} />
        </label>
        <Button type="submit">{t("Show emails")}</Button>
        {loaded && <span className="text-sm text-ink-500">{loaded.zone}</span>}
      </form>
      {invalidDate && <p id="wiki-email-date-error" role="alert">{t("Enter a received date.")}</p>}
      {!date ? <EmptyCard title={t("Choose a received date")} /> :
        read.state === "denied" ? <EmptyCard title={t("Email access unavailable")} action={retry} warn /> :
        read.state === "error" ? <EmptyCard title={t("Could not load emails")} action={retry} /> :
        !loaded ? <Loading what="Loading emails…" /> : <>
          {loaded.partial && <Note warn>{t("Some stored email could not be checked. This list may be incomplete.")}</Note>}
          {loaded.rows.length === 0 ? <EmptyCard title={t(loaded.partial ? "No confirmed emails shown" : "No visible emails on this date")} /> :
            <ul className="grid min-w-0 gap-2">
              {loaded.rows.map((row) => {
                const at = new Date(row.received_at ?? row.created_at);
                return <li key={`${row.endpoint_id}:${row.id}`} className="card flex min-w-0 flex-wrap items-center justify-between gap-3 p-3">
                  <div className="grid min-w-0 gap-1 break-words">
                    <strong>{row.subject || t("(No subject)")}</strong>
                    <span className="text-sm text-ink-500">{row.sender}</span>
                  </div>
                  <div className="flex flex-wrap items-center gap-2 text-sm">
                    <time dateTime={at.toISOString()}>{loaded.time.format(at)}</time>
                    <span>{t(row.outcome === "unconfirmed" ? "Delivery unconfirmed" : row.outcome)}</span>
                    <Button onClick={(event) => {
                      opener.current = event.currentTarget;
                      setReceipt({ row, zone: loaded.zone });
                    }}>{t("Open in Canvas")}</Button>
                  </div>
                </li>;
              })}
            </ul>}
        </>}
    </section>
    {date && receipt && createPortal(
      <dialog ref={drawer} className="canvas-drawer" data-canvas-drawer data-wiki-receipt-canvas
        data-mode="cover" aria-label={t("Canvas")} onCancel={(event) => {
          event.preventDefault();
          closeReceipt();
        }}>
        <div className="cv-main">
          <IncomingDeliveryBody key={JSON.stringify([receipt.row.endpoint_id, receipt.row.id])}
            view={receipt.row} timeZone={receipt.zone} receiptOnly onClose={closeReceipt} />
        </div>
      </dialog>,
      document.body,
    )}
  </>;
}
