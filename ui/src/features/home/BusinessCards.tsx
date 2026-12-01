import { useState, type FormEvent } from "react";
import { api } from "../../lib/api";
import { useTranslate } from "../../lib/locale";
import Button from "../../ui/Button";
import type { ThreadEntry } from "./thread";

export interface DeliverableReviewCardData {
  kind: "deliverable_review";
  issueId: string;
  project: string;
  title: string;
  version: number;
  summary: string;
  artifact?: string;
}

export interface BudgetSummaryCardData {
  kind: "budget_summary";
  project: string;
  currency: string;
  budgetMinor: number;
  committedMinor: number;
  actualMinor: number;
  marginPct: number;
}

export interface VendorQuoteCompareCardData {
  kind: "vendor_quote_compare";
  project: string;
  trade: string;
  currency: string;
  quotes: { id: string; vendor: string; amountMinor: number; status: string }[];
}

export interface BillMatchCardData {
  kind: "bill_match";
  project: string;
  billId: string;
  vendor: string;
  title: string;
  currency: string;
  amountMinor: number;
  poMatch: boolean;
  verifiedMatch: boolean;
}

export interface ExternalSignoffLinkCardData {
  kind: "external_signoff_link";
  project: string;
  linkId: string;
  taskId: string;
  url: string;
}

export type BusinessChatCard =
  | DeliverableReviewCardData
  | BudgetSummaryCardData
  | VendorQuoteCompareCardData
  | BillMatchCardData
  | ExternalSignoffLinkCardData;

function fmt(minor: number, currency: string): string {
  return `${currency}${(minor / 100).toLocaleString("en-US", { maximumFractionDigits: 2 })}`;
}

export function DeliverableReviewChatCard({
  card,
  readOnly = false,
}: {
  card: DeliverableReviewCardData;
  readOnly?: boolean;
}) {
  const t = useTranslate();
  const [busy, setBusy] = useState(false);
  const [done, setDone] = useState<string | null>(null);
  const [askingNote, setAskingNote] = useState(false);
  const [note, setNote] = useState("");
  const [error, setError] = useState<string | null>(null);

  const act = async (decision: "approved" | "changes_requested") => {
    if (busy || readOnly) return;
    setBusy(true);
    setError(null);
    try {
      await api.decideDeliverable(card.issueId, {
        decision,
        version: card.version,
        source: "chat-card",
        ...(note.trim() ? { note: note.trim() } : {}),
      });
      setDone(decision === "approved" ? t("Approved") : t("Changes requested"));
      setAskingNote(false);
    } catch (e: unknown) {
      setError(e instanceof Error ? e.message : String(e));
    } finally {
      setBusy(false);
    }
  };

  const onSubmit = (e: FormEvent) => {
    e.preventDefault();
    if (!note.trim()) return;
    void act("changes_requested");
  };

  return (
    <div className="card p-3 space-y-2" data-business-card="deliverable_review">
      <div className="flex items-center justify-between gap-2">
        <span className="slabel text-accent">{t("Deliverable review")} · {card.issueId} v{card.version}</span>
        {done && <span className="pill text-ok">{done}</span>}
      </div>
      <div className="font-medium text-ink-100 text-secondary">{card.title}</div>
      <p className="text-label text-ink-300 m-0">{card.summary}</p>
      {card.artifact && <div className="text-micro text-ink-400 num">{card.artifact}</div>}
      {error && <p className="text-micro text-fail m-0" role="alert">{error}</p>}
      {!done && !readOnly && (
        <div className="flex flex-wrap gap-2 pt-1">
          <Button size="sm" variant="primary" loading={busy} onClick={() => void act("approved")}>
            {t("Approve")} v{card.version}
          </Button>
          <Button size="sm" variant="ghost" disabled={busy} onClick={() => setAskingNote((v) => !v)}>
            {t("Request changes")}
          </Button>
        </div>
      )}
      {askingNote && (
        <form noValidate onSubmit={onSubmit} className="flex gap-2">
          <input className="field flex-1" placeholder={t("Revision note")} value={note} onChange={(e) => setNote(e.target.value)} required />
          <Button type="submit" size="sm" variant="primary" loading={busy}>{t("Send")}</Button>
        </form>
      )}
    </div>
  );
}

export function BudgetSummaryChatCard({ card }: { card: BudgetSummaryCardData }) {
  const t = useTranslate();
  return (
    <div className="card p-3 space-y-2" data-business-card="budget_summary">
      <div className="slabel">{t("Project budget")} · {card.project}</div>
      <div className="grid grid-cols-2 sm:grid-cols-4 gap-2 text-label">
        <div><div className="text-micro text-ink-500">{t("Budget")}</div><div className="num font-medium">{fmt(card.budgetMinor, card.currency)}</div></div>
        <div><div className="text-micro text-ink-500">{t("Committed")}</div><div className="num font-medium">{fmt(card.committedMinor, card.currency)}</div></div>
        <div><div className="text-micro text-ink-500">{t("Actual")}</div><div className="num font-medium">{fmt(card.actualMinor, card.currency)}</div></div>
        <div><div className="text-micro text-ink-500">{t("Margin")}</div><div className="num font-medium">{card.marginPct.toFixed(1)}%</div></div>
      </div>
    </div>
  );
}

export function VendorQuoteCompareChatCard({
  card,
  readOnly = false,
}: {
  card: VendorQuoteCompareCardData;
  readOnly?: boolean;
}) {
  const t = useTranslate();
  const [awarded, setAwarded] = useState<string | null>(null);
  const [busy, setBusy] = useState<string | null>(null);
  const [error, setError] = useState<string | null>(null);

  const award = async (id: string) => {
    setBusy(id);
    setError(null);
    try {
      await api.awardVendorQuote(card.project, id);
      setAwarded(id);
    } catch (e: unknown) {
      setError(e instanceof Error ? e.message : String(e));
    } finally {
      setBusy(null);
    }
  };

  return (
    <div className="card p-3 space-y-2" data-business-card="vendor_quote_compare">
      <div className="slabel">{t("Vendor quote comparison")} · {card.trade}</div>
      {error && <p className="text-micro text-fail m-0" role="alert">{error}</p>}
      <div className="space-y-1.5">
        {card.quotes.map((q) => (
          <div key={q.id} className="flex items-center justify-between gap-2 text-label">
            <span>{q.vendor} · <strong className="num">{fmt(q.amountMinor, card.currency)}</strong></span>
            {awarded === q.id || q.status === "awarded" ? (
              <span className="pill text-ok">{t("Awarded")}</span>
            ) : !readOnly && !awarded ? (
              <Button size="sm" variant="primary" loading={busy === q.id} onClick={() => void award(q.id)}>
                {t("Award")}
              </Button>
            ) : null}
          </div>
        ))}
      </div>
    </div>
  );
}

export function BillMatchChatCard({
  card,
  readOnly = false,
}: {
  card: BillMatchCardData;
  readOnly?: boolean;
}) {
  const t = useTranslate();
  const [approved, setApproved] = useState(false);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);

  const approve = async () => {
    setBusy(true);
    setError(null);
    try {
      await api.approveVendorBill(card.project, card.billId);
      setApproved(true);
    } catch (e: unknown) {
      setError(e instanceof Error ? e.message : String(e));
    } finally {
      setBusy(false);
    }
  };

  return (
    <div className="card p-3 space-y-2" data-business-card="bill_match">
      <div className="slabel">{t("Vendor bill 3-way match")} · {card.vendor}</div>
      <div className="text-secondary font-medium text-ink-100">{card.title} · <span className="num">{fmt(card.amountMinor, card.currency)}</span></div>
      <div className="text-micro text-ink-400">
        {card.poMatch ? "PO ✓" : "PO ✗"} · {card.verifiedMatch ? t("Work verified ✓") : t("Unverified")}
      </div>
      {error && <p className="text-micro text-fail m-0" role="alert">{error}</p>}
      {approved ? (
        <span className="pill text-ok">{t("Approved")}</span>
      ) : !readOnly ? (
        <Button size="sm" variant="primary" loading={busy} onClick={() => void approve()}>
          {t("Approve bill")}
        </Button>
      ) : null}
    </div>
  );
}

export function ExternalSignoffLinkChatCard({
  card,
  readOnly = false,
}: {
  card: ExternalSignoffLinkCardData;
  readOnly?: boolean;
}) {
  const t = useTranslate();
  const [revoked, setRevoked] = useState(false);
  const [busy, setBusy] = useState(false);

  const revoke = async () => {
    setBusy(true);
    try {
      await api.revokeShareLink(card.project, card.linkId);
      setRevoked(true);
    } finally {
      setBusy(false);
    }
  };

  return (
    <div className="card p-3 space-y-2" data-business-card="external_signoff_link">
      <div className="slabel">{t("External sign-off link")} · {card.taskId}</div>
      <code className="block break-all text-micro text-ink-300">{card.url}</code>
      {revoked ? (
        <span className="pill text-warn">{t("Revoked")}</span>
      ) : !readOnly ? (
        <div className="flex gap-2">
          <Button size="sm" variant="ghost" onClick={() => void navigator.clipboard?.writeText(card.url)}>{t("Copy link")}</Button>
          <Button size="sm" variant="ghost" loading={busy} onClick={() => void revoke()}>{t("Revoke")}</Button>
        </div>
      ) : null}
    </div>
  );
}

const str = (v: unknown): string | null => (typeof v === "string" && v.trim() ? v.trim() : null);
const num = (v: unknown): number | null => (typeof v === "number" && Number.isFinite(v) ? v : null);

/** Parse a business chat thread entry (`deliverable_review`, `budget_summary`, etc.) into a typed card model. */
export function parseBusinessCard(entry: Pick<ThreadEntry, "kind" | "payload">): BusinessChatCard | null {
  const p = entry.payload;
  if (!p || typeof p !== "object") return null;
  switch (entry.kind) {
    case "deliverable_review": {
      const issueId = str(p.issueId ?? p.issue_id);
      const project = str(p.project);
      const title = str(p.title);
      const version = num(p.version);
      const summary = str(p.summary);
      if (!issueId || !project || !title || version === null || !summary) return null;
      return {
        kind: "deliverable_review",
        issueId,
        project,
        title,
        version,
        summary,
        ...(str(p.artifact) ? { artifact: str(p.artifact)! } : {}),
      };
    }
    case "budget_summary": {
      const project = str(p.project);
      const budgetMinor = num(p.budgetMinor ?? p.budget_minor);
      const committedMinor = num(p.committedMinor ?? p.committed_minor);
      const actualMinor = num(p.actualMinor ?? p.actual_minor);
      const marginPct = num(p.marginPct ?? p.forecast_margin_pct) ?? 0;
      if (!project || budgetMinor === null || committedMinor === null || actualMinor === null) return null;
      return {
        kind: "budget_summary",
        project,
        currency: str(p.currency) ?? "HK$",
        budgetMinor,
        committedMinor,
        actualMinor,
        marginPct,
      };
    }
    case "vendor_quote_compare": {
      const project = str(p.project);
      const trade = str(p.trade) ?? "";
      const rawQuotes = Array.isArray(p.quotes) ? p.quotes : null;
      if (!project || !rawQuotes) return null;
      const quotes = rawQuotes
        .map((q) => {
          if (!q || typeof q !== "object") return null;
          const rec = q as Record<string, unknown>;
          const id = str(rec.id);
          const vendor = str(rec.vendor ?? rec.vendor_name);
          const amountMinor = num(rec.amountMinor ?? rec.amount_minor);
          if (!id || !vendor || amountMinor === null) return null;
          return { id, vendor, amountMinor, status: str(rec.status) ?? "comparing" };
        })
        .filter((q): q is NonNullable<typeof q> => q !== null);
      if (quotes.length === 0) return null;
      return { kind: "vendor_quote_compare", project, trade, currency: str(p.currency) ?? "HK$", quotes };
    }
    case "bill_match": {
      const project = str(p.project);
      const billId = str(p.billId ?? p.bill_id ?? p.id);
      const vendor = str(p.vendor ?? p.vendor_name) ?? "";
      const title = str(p.title);
      const amountMinor = num(p.amountMinor ?? p.amount_minor);
      if (!project || !billId || !title || amountMinor === null) return null;
      return {
        kind: "bill_match",
        project,
        billId,
        vendor,
        title,
        currency: str(p.currency) ?? "HK$",
        amountMinor,
        poMatch: Boolean(p.poMatch ?? p.po_match),
        verifiedMatch: Boolean(p.verifiedMatch ?? p.verified_match),
      };
    }
    case "external_signoff_link": {
      const project = str(p.project);
      const linkId = str(p.linkId ?? p.link_id ?? p.id);
      const taskId = str(p.taskId ?? p.task_id);
      const url = str(p.url);
      if (!project || !linkId || !taskId || !url) return null;
      return { kind: "external_signoff_link", project, linkId, taskId, url };
    }
    default:
      return null;
  }
}

export function BusinessCardEntry({
  entry,
  readOnly = false,
}: {
  entry: ThreadEntry;
  readOnly?: boolean;
}) {
  const card = parseBusinessCard(entry);
  if (!card) return null;
  switch (card.kind) {
    case "deliverable_review":
      return <DeliverableReviewChatCard card={card} readOnly={readOnly} />;
    case "budget_summary":
      return <BudgetSummaryChatCard card={card} />;
    case "vendor_quote_compare":
      return <VendorQuoteCompareChatCard card={card} readOnly={readOnly} />;
    case "bill_match":
      return <BillMatchChatCard card={card} readOnly={readOnly} />;
    case "external_signoff_link":
      return <ExternalSignoffLinkChatCard card={card} readOnly={readOnly} />;
  }
}
