import { useCallback, useEffect, useMemo, useRef, useState, type FormEvent } from "react";
import { api } from "../../lib/api";
import { useLocale } from "../../lib/locale";
import type { ProjectFinancialsSummary } from "../../lib/types";
import Button from "../../ui/Button";
import { projectWikiRoot } from "./contextRoute";
import ProfitStatement from "./ProfitStatement";
import { buildProfitStatement, fmtDelta, fmtMoney } from "./profitStatementModel";

type SubTab = "statement" | "budget" | "quotations" | "invoices" | "vendors";
type FinancialItemKind = "quotations" | "bills" | "invoices" | "variations";

function financialWikiHref(project: string, wikiPath?: string | null): string | null {
  if (!wikiPath) return null;
  const prefix = `${projectWikiRoot(project)}/`;
  if (!wikiPath.startsWith(prefix)) return null;
  const relative = wikiPath.slice(prefix.length);
  if (!relative) return null;
  return `/projects/${encodeURIComponent(project)}/context?file=${encodeURIComponent(relative)}`;
}

function FinancialFileAction({
  project,
  kind,
  itemId,
  wikiPath,
  readOnly,
  uploading,
  onUpload,
}: {
  project: string;
  kind: FinancialItemKind;
  itemId: string;
  wikiPath?: string | null;
  readOnly: boolean;
  uploading: boolean;
  onUpload: (kind: FinancialItemKind, itemId: string, file: File) => void;
}) {
  const { t } = useLocale();
  const inputRef = useRef<HTMLInputElement>(null);
  const href = financialWikiHref(project, wikiPath);
  const fileName = wikiPath ? wikiPath.split("/").pop() || wikiPath : undefined;
  return (
    <>
      {href && (
        <Button size="sm" variant="ghost" href={href} title={fileName}>
          {t("Open in Wiki")}
        </Button>
      )}
      {!readOnly && (
        <>
          <input
            ref={inputRef}
            type="file"
            className="hidden"
            accept=".pdf,.png,.jpg,.jpeg,.webp,.docx,.xlsx,.csv,.md,.html,.txt"
            onChange={(e) => {
              const file = e.target.files?.[0];
              e.target.value = "";
              if (file) onUpload(kind, itemId, file);
            }}
          />
          <Button
            size="sm"
            variant="ghost"
            loading={uploading}
            onClick={() => inputRef.current?.click()}
          >
            {href ? t("Replace") : t("Attach file")}
          </Button>
        </>
      )}
    </>
  );
}

const STATUS_META: Record<string, { label: string; tone: string }> = {
  pending: { label: "Pending", tone: "is-warn" },
  pending_review: { label: "Pending review", tone: "is-warn" },
  approved: { label: "Approved", tone: "is-ok" },
  approved_posted: { label: "Approved", tone: "is-ok" },
  accepted: { label: "Accepted", tone: "is-ok" },
  awarded: { label: "Awarded", tone: "is-ok" },
  paid: { label: "Paid", tone: "is-ok" },
  rejected: { label: "Rejected", tone: "is-fail" },
  declined: { label: "Rejected", tone: "is-fail" },
  sent: { label: "Sent", tone: "is-info" },
  drafted: { label: "Drafted", tone: "is-info" },
  issued: { label: "Issued", tone: "is-info" },
  ready_to_draft: { label: "Ready to draft", tone: "is-warn" },
  scheduled: { label: "Scheduled", tone: "" },
  draft: { label: "Draft", tone: "" },
};

function statusPresentation(status: string): { label: string; tone: string } {
  const hit = STATUS_META[status];
  if (hit) return hit;
  return { label: status.replaceAll("_", " "), tone: "" };
}

export default function ProjectFinancials({
  project,
  projectTitle,
  clientName,
  readOnly,
  onToast,
}: {
  project: string;
  projectTitle?: string;
  clientName?: string;
  readOnly: boolean;
  onToast: (text: string) => void;
}) {
  const { t } = useLocale();
  const [data, setData] = useState<ProjectFinancialsSummary | null>(null);
  const [loading, setLoading] = useState(true);
  const [error, setError] = useState<string | null>(null);
  const [tab, setTab] = useState<SubTab>("statement");
  const [includePending, setIncludePending] = useState(false);
  const [busyId, setBusyId] = useState<string | null>(null);

  // Quick-add form toggles
  const [addingBudget, setAddingBudget] = useState(false);
  const [bCode, setBCode] = useState("");
  const [bCat, setBCat] = useState("");
  const [bAmt, setBAmt] = useState("");
  const [bVendor, setBVendor] = useState("");

  const [addingVar, setAddingVar] = useState(false);
  const [vTitle, setVTitle] = useState("");
  const [vCode, setVCode] = useState("");
  const [vRev, setVRev] = useState("");
  const [vCost, setVCost] = useState("");

  const [addingQuote, setAddingQuote] = useState(false);
  const [qDir, setQDir] = useState<"client_quote" | "vendor_quote">("vendor_quote");
  const [qTitle, setQTitle] = useState("");
  const [qVendor, setQVendor] = useState("");
  const [qCode, setQCode] = useState("");
  const [qAmt, setQAmt] = useState("");

  const [addingBill, setAddingBill] = useState(false);
  const [iDir, setIDir] = useState<"vendor_bill" | "client_invoice">("vendor_bill");
  const [iTitle, setITitle] = useState("");
  const [iVendor, setIVendor] = useState("");
  const [iCode, setICode] = useState("");
  const [iAmt, setIAmt] = useState("");
  const [iDue, setIDue] = useState("");
  const [iPoMatch, setIPoMatch] = useState(true);
  const [iVerified, setIVerified] = useState(true);

  const [addingVendor, setAddingVendor] = useState(false);
  const [venName, setVenName] = useState("");
  const [venTrade, setVenTrade] = useState("");
  const [venContact, setVenContact] = useState("");
  const [venTerms, setVenTerms] = useState("Net 30");

  const reload = useCallback(() => {
    setLoading(true);
    setError(null);
    api
      .projectFinancials(project)
      .then((res) => setData(res))
      .catch((e: unknown) => setError(e instanceof Error ? e.message : String(e)))
      .finally(() => setLoading(false));
  }, [project]);

  useEffect(() => {
    reload();
  }, [reload]);

  const runAction = async (id: string, fn: () => Promise<unknown>, okMsg: string) => {
    setBusyId(id);
    setError(null);
    try {
      await fn();
      onToast(okMsg);
      reload();
    } catch (e: unknown) {
      setError(e instanceof Error ? e.message : String(e));
    } finally {
      setBusyId(null);
    }
  };

  const uploadFile = (kind: FinancialItemKind, itemId: string, file: File) => {
    void runAction(
      `file:${itemId}`,
      () => api.uploadProjectFinancialFile(project, kind, itemId, file),
      t("Filed to Wiki"),
    );
  };

  const toMinor = (raw: string) => Math.round((Number.parseFloat(raw) || 0) * 100);

  const submitBudget = (e: FormEvent) => {
    e.preventDefault();
    if (!bCode.trim() || !bCat.trim()) return;
    void runAction(
      "add-budget",
      () =>
        api.upsertBudgetLine(project, {
          code: bCode.trim(),
          category: bCat.trim(),
          budget_minor: toMinor(bAmt),
          vendor_name: bVendor.trim() || undefined,
        }),
      t("Budget line saved"),
    ).then(() => {
      setAddingBudget(false);
      setBCode("");
      setBCat("");
      setBAmt("");
      setBVendor("");
    });
  };

  const submitVariation = (e: FormEvent) => {
    e.preventDefault();
    if (!vTitle.trim() || !vCode.trim()) return;
    void runAction(
      "add-var",
      () =>
        api.proposeVariation(project, {
          title: vTitle.trim(),
          cost_code: vCode.trim(),
          revenue_delta_minor: toMinor(vRev),
          cost_delta_minor: toMinor(vCost),
        }),
      t("Variation proposed"),
    ).then(() => {
      setAddingVar(false);
      setVTitle("");
      setVCode("");
      setVRev("");
      setVCost("");
    });
  };

  const submitQuote = (e: FormEvent) => {
    e.preventDefault();
    if (!qTitle.trim()) return;
    void runAction(
      "add-quote",
      () =>
        api.draftQuotation(project, {
          direction: qDir,
          title: qTitle.trim(),
          vendor_name: qVendor.trim() || undefined,
          cost_code: qCode.trim() || undefined,
          amount_minor: toMinor(qAmt),
        }),
      t("Quotation drafted"),
    ).then(() => {
      setAddingQuote(false);
      setQTitle("");
      setQVendor("");
      setQCode("");
      setQAmt("");
    });
  };

  const submitBill = (e: FormEvent) => {
    e.preventDefault();
    if (!iTitle.trim()) return;
    void runAction(
      "add-bill",
      () =>
        api.submitBill(project, {
          direction: iDir,
          title: iTitle.trim(),
          vendor_name: iVendor.trim() || undefined,
          cost_code: iCode.trim() || undefined,
          amount_minor: toMinor(iAmt),
          due_date: iDue || undefined,
          po_match: iPoMatch,
          verified_match: iVerified,
        }),
      t("Record saved"),
    ).then(() => {
      setAddingBill(false);
      setITitle("");
      setIVendor("");
      setICode("");
      setIAmt("");
      setIDue("");
    });
  };

  const submitVendor = (e: FormEvent) => {
    e.preventDefault();
    if (!venName.trim()) return;
    void runAction(
      "add-vendor",
      () =>
        api.assignVendor(project, {
          name: venName.trim(),
          trade: venTrade.trim() || undefined,
          contact_name: venContact.trim() || undefined,
          payment_terms: venTerms.trim() || "Net 30",
        }),
      t("Vendor assigned"),
    ).then(() => {
      setAddingVendor(false);
      setVenName("");
      setVenTrade("");
      setVenContact("");
    });
  };

  const budgetLines = useMemo(() => data?.budget_lines ?? [], [data]);
  const statement = useMemo(
    () => (data ? buildProfitStatement(data, { includePendingVariations: includePending }) : null),
    [data, includePending],
  );
  const existingCodes = useMemo(() => budgetLines.map((b) => b.code), [budgetLines]);

  if (loading && !data) {
    return <div className="p-6 text-label text-ink-400">{t("Loading project financials…")}</div>;
  }

  const cur = data?.currency || "HK$";
  const kpis = data?.kpis;
  const variations = data?.variations ?? [];
  const quotations = data?.quotations ?? [];
  const invoicesBills = data?.invoices_bills ?? [];
  const vendors = data?.vendors ?? [];

  const contractMinor = statement?.projectedRevenueMinor ?? kpis?.contract_minor;
  const actualMinor = statement?.totalActualMinor ?? kpis?.actual_minor;
  const marginText = statement
    ? `${statement.estimatedMarginPct.toFixed(1)}% ${t("margin")}`
    : typeof kpis?.forecast_margin_pct === "number" && Number.isFinite(kpis.forecast_margin_pct)
      ? `${kpis.forecast_margin_pct.toFixed(1)}% ${t("margin")}`
      : "—";

  return (
    <div className="space-y-4">
      {error && (
        <div className="fin-error" role="alert">
          {error}
        </div>
      )}

      {kpis && (
        <div className="fin-kpi-grid">
          {[
            { label: t("Contract Value"), value: fmtMoney(contractMinor, cur) },
            { label: t("Budget"), value: fmtMoney(statement?.totalRevisedBudgetMinor ?? kpis.budget_minor, cur) },
            { label: t("Committed"), value: fmtMoney(statement?.totalCommittedMinor ?? kpis.committed_minor, cur) },
            { label: t("Actual Spend"), value: fmtMoney(actualMinor, cur) },
            { label: t("Billed"), value: fmtMoney(statement?.billedMinor ?? kpis.billed_minor, cur) },
            {
              label: t("Forecast Profit"),
              value: statement ? fmtMoney(statement.estimatedProfitMinor, cur) : marginText,
              sub: statement ? marginText : undefined,
            },
          ].map((k) => (
            <div key={k.label} className="fin-kpi-card">
              <div className="text-micro text-ink-500">{k.label}</div>
              <div className="mt-1 text-cardtitle font-semibold text-ink-100 num">{k.value}</div>
              {"sub" in k && k.sub && <div className="mt-0.5 text-micro text-ink-400 num">{k.sub}</div>}
            </div>
          ))}
        </div>
      )}

      <div className="fin-tabs" role="tablist" aria-label={t("Financials")}>
        {(
          [
            ["statement", t("Profit Statement"), budgetLines.length],
            ["budget", t("Budget & Margin"), budgetLines.length + variations.length],
            ["quotations", t("Quotations"), quotations.length],
            ["invoices", t("Invoices & Bills"), invoicesBills.length],
            ["vendors", t("Vendors"), vendors.length],
          ] as const
        ).map(([id, label, count]) => (
          <button
            key={id}
            type="button"
            role="tab"
            aria-selected={tab === id}
            className={`fin-tab ${tab === id ? "is-active" : ""}`}
            onClick={() => setTab(id)}
          >
            <span>{label}</span>
            {count > 0 && <span className="fin-tab-count">{count}</span>}
          </button>
        ))}
      </div>

      {tab === "statement" && statement && (
        <ProfitStatement
          project={project}
          projectTitle={projectTitle}
          clientName={clientName}
          statement={statement}
          existingCodes={existingCodes}
          includePending={includePending}
          onTogglePending={() => setIncludePending((v) => !v)}
          readOnly={readOnly}
          onChanged={reload}
          onToast={onToast}
          onError={setError}
        />
      )}

      {tab === "budget" && data && (
        <div className="space-y-4">
          <div className="fin-card">
            <div className="flex items-center justify-between mb-3">
              <h3 className="text-cardtitle font-semibold text-ink-100">{t("Cost-Code Budget")}</h3>
              {!readOnly && (
                <Button size="sm" variant="ghost" onClick={() => setAddingBudget((v) => !v)}>
                  {addingBudget ? t("Close") : t("+ Budget line")}
                </Button>
              )}
            </div>
            {addingBudget && (
              <form noValidate onSubmit={submitBudget} className="fin-form mb-4 grid gap-2 sm:grid-cols-5 items-end">
                <input className="field" placeholder={t("Code (CC-01)")} value={bCode} onChange={(e) => setBCode(e.target.value)} required />
                <input className="field" placeholder={t("Category")} value={bCat} onChange={(e) => setBCat(e.target.value)} required />
                <input className="field" type="number" step="0.01" placeholder={t("Budget amount")} value={bAmt} onChange={(e) => setBAmt(e.target.value)} required />
                <input className="field" placeholder={t("Vendor (opt)")} value={bVendor} onChange={(e) => setBVendor(e.target.value)} />
                <Button type="submit" size="sm" variant="primary" loading={busyId === "add-budget"}>{t("Save")}</Button>
              </form>
            )}
            {budgetLines.length === 0 ? (
              <p className="text-label text-ink-500">{t("No budget lines yet.")}</p>
            ) : (
              <div className="overflow-x-auto">
                <table className="fin-table">
                  <thead>
                    <tr>
                      <th>{t("Code")}</th>
                      <th>{t("Category")}</th>
                      <th>{t("Vendor")}</th>
                      <th className="text-right">{t("Budget")}</th>
                      <th className="text-right">{t("Committed")}</th>
                      <th className="text-right">{t("Actual")}</th>
                    </tr>
                  </thead>
                  <tbody>
                    {budgetLines.map((row) => (
                      <tr key={row.id || row.code}>
                        <td className="num font-medium text-ink-200">{row.code}</td>
                        <td className="text-ink-100">{row.category}</td>
                        <td className="text-ink-400">{row.vendor_name || "—"}</td>
                        <td className="text-right num">{fmtMoney(row.budget_minor, row.currency || cur)}</td>
                        <td className="text-right num">{fmtMoney(row.committed_minor, row.currency || cur)}</td>
                        <td className="text-right num">{fmtMoney(row.actual_minor, row.currency || cur)}</td>
                      </tr>
                    ))}
                  </tbody>
                </table>
              </div>
            )}
          </div>

          <div className="fin-card">
            <div className="flex items-center justify-between mb-3">
              <h3 className="text-cardtitle font-semibold text-ink-100">{t("Variation Orders (Change Orders)")}</h3>
              {!readOnly && (
                <Button size="sm" variant="ghost" onClick={() => setAddingVar((v) => !v)}>
                  {addingVar ? t("Close") : t("+ Propose variation")}
                </Button>
              )}
            </div>
            {addingVar && (
              <form noValidate onSubmit={submitVariation} className="fin-form mb-4 grid gap-2 sm:grid-cols-5 items-end">
                <input className="field" placeholder={t("Variation title")} value={vTitle} onChange={(e) => setVTitle(e.target.value)} required />
                <input className="field" placeholder={t("Cost code")} value={vCode} onChange={(e) => setVCode(e.target.value)} required />
                <input className="field" type="number" step="0.01" placeholder={t("Revenue delta")} value={vRev} onChange={(e) => setVRev(e.target.value)} />
                <input className="field" type="number" step="0.01" placeholder={t("Cost delta")} value={vCost} onChange={(e) => setVCost(e.target.value)} />
                <Button type="submit" size="sm" variant="primary" loading={busyId === "add-var"}>{t("Propose")}</Button>
              </form>
            )}
            {variations.length === 0 ? (
              <p className="text-label text-ink-500">{t("No variations recorded.")}</p>
            ) : (
              <div className="space-y-2">
                {variations.map((v) => {
                  const st = statusPresentation(v.status);
                  return (
                    <div key={v.id} className="fin-row">
                      <div className="min-w-0 space-y-1">
                        <div className="flex flex-wrap items-center gap-2">
                          <span className="font-medium text-ink-100">{v.title}</span>
                          <span className="fin-chip num">{v.cost_code}</span>
                          <span className={`fin-chip ${st.tone}`}>{t(st.label)}</span>
                        </div>
                        <div className="flex flex-wrap items-center gap-3 text-micro text-ink-400 num">
                          <span>{t("Rev")} {fmtDelta(v.revenue_delta_minor, cur)}</span>
                          <span>{t("Cost")} {fmtDelta(v.cost_delta_minor, cur)}</span>
                        </div>
                      </div>
                      <div className="flex flex-wrap items-center gap-2">
                        <FinancialFileAction
                          project={project}
                          kind="variations"
                          itemId={v.id}
                          wikiPath={v.wiki_path}
                          readOnly={readOnly}
                          uploading={busyId === `file:${v.id}`}
                          onUpload={uploadFile}
                        />
                        {!readOnly && v.status === "pending" && (
                          <Button
                            size="sm"
                            variant="primary"
                            loading={busyId === v.id}
                            onClick={() => void runAction(v.id, () => api.approveVariation(project, v.id), t("Variation approved"))}
                          >
                            {t("Approve variation")}
                          </Button>
                        )}
                      </div>
                    </div>
                  );
                })}
              </div>
            )}
          </div>
        </div>
      )}

      {tab === "quotations" && data && (
        <div className="fin-card space-y-3">
          <div className="flex items-center justify-between">
            <h3 className="text-cardtitle font-semibold text-ink-100">{t("Client & Vendor Quotations")}</h3>
            {!readOnly && (
              <Button size="sm" variant="ghost" onClick={() => setAddingQuote((v) => !v)}>
                {addingQuote ? t("Close") : t("+ New quotation")}
              </Button>
            )}
          </div>
          {addingQuote && (
            <form noValidate onSubmit={submitQuote} className="fin-form grid gap-2 sm:grid-cols-6 items-end">
              <select className="field" value={qDir} onChange={(e) => setQDir(e.target.value as "client_quote" | "vendor_quote")}>
                <option value="vendor_quote">{t("Vendor quote")}</option>
                <option value="client_quote">{t("Client quote")}</option>
              </select>
              <input className="field" placeholder={t("Title")} value={qTitle} onChange={(e) => setQTitle(e.target.value)} required />
              <input className="field" placeholder={t("Vendor")} value={qVendor} onChange={(e) => setQVendor(e.target.value)} />
              <input className="field" placeholder={t("Cost code")} value={qCode} onChange={(e) => setQCode(e.target.value)} />
              <input className="field" type="number" step="0.01" placeholder={t("Amount")} value={qAmt} onChange={(e) => setQAmt(e.target.value)} required />
              <Button type="submit" size="sm" variant="primary" loading={busyId === "add-quote"}>{t("Draft")}</Button>
            </form>
          )}
          {quotations.length === 0 ? (
            <p className="text-label text-ink-500">{t("No quotations yet.")}</p>
          ) : (
            <div className="space-y-2">
              {quotations.map((q) => {
                const st = statusPresentation(q.status);
                return (
                  <div key={q.id} className="fin-row">
                    <div className="min-w-0 space-y-1">
                      <div className="flex flex-wrap items-center gap-2">
                        <span className="font-medium text-ink-100">{q.title}</span>
                        <span className="fin-chip">{q.direction === "client_quote" ? t("Client") : t("Vendor")}</span>
                        <span className={`fin-chip ${st.tone}`}>{t(st.label)}</span>
                      </div>
                      <div className="flex flex-wrap items-center gap-2 text-micro text-ink-400">
                        {q.vendor_name && <span>{q.vendor_name}</span>}
                        {q.vendor_name && <span>·</span>}
                        <span className="num text-ink-200">{fmtMoney(q.amount_minor, cur)}</span>
                      </div>
                    </div>
                    <div className="flex flex-wrap items-center gap-2">
                      <FinancialFileAction
                        project={project}
                        kind="quotations"
                        itemId={q.id}
                        wikiPath={q.wiki_path}
                        readOnly={readOnly}
                        uploading={busyId === `file:${q.id}`}
                        onUpload={uploadFile}
                      />
                      {!readOnly && q.direction === "vendor_quote" && q.status !== "awarded" && (
                        <Button
                          size="sm"
                          variant="primary"
                          loading={busyId === q.id}
                          onClick={() => void runAction(q.id, () => api.awardVendorQuote(project, q.id), t("Vendor quote awarded"))}
                        >
                          {t("Award")}
                        </Button>
                      )}
                      {!readOnly && q.direction === "client_quote" && q.status !== "accepted" && (
                        <Button
                          size="sm"
                          variant="ghost"
                          loading={busyId === q.id}
                          onClick={() => void runAction(q.id, () => api.advanceClientQuote(project, q.id), t("Quotation advanced"))}
                        >
                          {q.status === "draft" ? t("Mark sent") : t("Mark accepted")}
                        </Button>
                      )}
                    </div>
                  </div>
                );
              })}
            </div>
          )}
        </div>
      )}

      {tab === "invoices" && data && (
        <div className="fin-card space-y-3">
          <div className="flex items-center justify-between">
            <h3 className="text-cardtitle font-semibold text-ink-100">{t("Invoices & Vendor Bills (3-Way Match)")}</h3>
            {!readOnly && (
              <Button size="sm" variant="ghost" onClick={() => setAddingBill((v) => !v)}>
                {addingBill ? t("Close") : t("+ Record bill / invoice")}
              </Button>
            )}
          </div>
          {addingBill && (
            <form noValidate onSubmit={submitBill} className="fin-form grid gap-2 sm:grid-cols-6 items-end">
              <select className="field" value={iDir} onChange={(e) => setIDir(e.target.value as "vendor_bill" | "client_invoice")}>
                <option value="vendor_bill">{t("Vendor bill")}</option>
                <option value="client_invoice">{t("Client invoice")}</option>
              </select>
              <input className="field" placeholder={t("Description")} value={iTitle} onChange={(e) => setITitle(e.target.value)} required />
              <input className="field" placeholder={t("Vendor")} value={iVendor} onChange={(e) => setIVendor(e.target.value)} />
              <input className="field" placeholder={t("Cost code")} value={iCode} onChange={(e) => setICode(e.target.value)} />
              <input className="field" type="number" step="0.01" placeholder={t("Amount")} value={iAmt} onChange={(e) => setIAmt(e.target.value)} required />
              <input className="field" type="date" value={iDue} onChange={(e) => setIDue(e.target.value)} />
              <label className="flex items-center gap-1.5 text-micro text-ink-300">
                <input type="checkbox" checked={iPoMatch} onChange={(e) => setIPoMatch(e.target.checked)} />
                {t("PO matched")}
              </label>
              <label className="flex items-center gap-1.5 text-micro text-ink-300">
                <input type="checkbox" checked={iVerified} onChange={(e) => setIVerified(e.target.checked)} />
                {t("Work verified")}
              </label>
              <Button type="submit" size="sm" variant="primary" loading={busyId === "add-bill"}>{t("Save")}</Button>
            </form>
          )}
          {invoicesBills.length === 0 ? (
            <p className="text-label text-ink-500">{t("No invoices or bills yet.")}</p>
          ) : (
            <div className="space-y-2">
              {invoicesBills.map((b) => {
                const st = statusPresentation(b.status);
                return (
                  <div key={b.id} className="fin-row">
                    <div className="min-w-0 space-y-1">
                      <div className="flex flex-wrap items-center gap-2">
                        <span className="font-medium text-ink-100">{b.title}</span>
                        <span className="fin-chip">{b.direction === "client_invoice" ? t("Client invoice") : t("Vendor bill")}</span>
                        <span className={`fin-chip ${st.tone}`}>{t(st.label)}</span>
                      </div>
                      <div className="flex flex-wrap items-center gap-2 text-micro text-ink-400">
                        {b.vendor_name && <span>{b.vendor_name}</span>}
                        {b.vendor_name && <span>·</span>}
                        <span className="num text-ink-200">{fmtMoney(b.amount_minor, cur)}</span>
                        {b.direction === "vendor_bill" && (
                          <>
                            <span>·</span>
                            <span className={b.po_match ? "text-ok" : "text-warn"}>{b.po_match ? "PO ✓" : "PO ✗"}</span>
                            <span>·</span>
                            <span className={b.verified_match ? "text-ok" : "text-ink-400"}>
                              {b.verified_match ? t("Verified ✓") : t("Unverified")}
                            </span>
                          </>
                        )}
                      </div>
                    </div>
                    <div className="flex flex-wrap items-center gap-2">
                      <FinancialFileAction
                        project={project}
                        kind={b.direction === "client_invoice" ? "invoices" : "bills"}
                        itemId={b.id}
                        wikiPath={b.wiki_path}
                        readOnly={readOnly}
                        uploading={busyId === `file:${b.id}`}
                        onUpload={uploadFile}
                      />
                      {!readOnly && b.direction === "vendor_bill" && b.status !== "approved_posted" && b.status !== "paid" && (
                        <Button
                          size="sm"
                          variant="primary"
                          loading={busyId === b.id}
                          onClick={() => void runAction(b.id, () => api.approveVendorBill(project, b.id), t("Vendor bill approved"))}
                        >
                          {t("Approve bill")}
                        </Button>
                      )}
                      {!readOnly && b.direction === "client_invoice" && (b.status === "scheduled" || b.status === "ready_to_draft") && (
                        <Button
                          size="sm"
                          variant="ghost"
                          loading={busyId === b.id}
                          onClick={() => void runAction(b.id, () => api.draftClientInvoice(project, b.id), t("Draft staged in Accounting"))}
                        >
                          {t("Draft in Accounting")}
                        </Button>
                      )}
                    </div>
                  </div>
                );
              })}
            </div>
          )}
        </div>
      )}

      {tab === "vendors" && data && (
        <div className="fin-card space-y-3">
          <div className="flex items-center justify-between">
            <h3 className="text-cardtitle font-semibold text-ink-100">{t("Assigned Vendors & Subcontractors")}</h3>
            {!readOnly && (
              <Button size="sm" variant="ghost" onClick={() => setAddingVendor((v) => !v)}>
                {addingVendor ? t("Close") : t("+ Assign vendor")}
              </Button>
            )}
          </div>
          {addingVendor && (
            <form noValidate onSubmit={submitVendor} className="fin-form grid gap-2 sm:grid-cols-5 items-end">
              <input className="field" placeholder={t("Vendor name")} value={venName} onChange={(e) => setVenName(e.target.value)} required />
              <input className="field" placeholder={t("Trade / role")} value={venTrade} onChange={(e) => setVenTrade(e.target.value)} />
              <input className="field" placeholder={t("Contact")} value={venContact} onChange={(e) => setVenContact(e.target.value)} />
              <input className="field" placeholder={t("Payment terms")} value={venTerms} onChange={(e) => setVenTerms(e.target.value)} />
              <Button type="submit" size="sm" variant="primary" loading={busyId === "add-vendor"}>{t("Assign")}</Button>
            </form>
          )}
          {vendors.length === 0 ? (
            <p className="text-label text-ink-500">{t("No vendors assigned yet.")}</p>
          ) : (
            <div className="space-y-2">
              {vendors.map((v) => {
                const contact = v.contact_name || "";
                return (
                  <div key={v.id || v.name} className="fin-row">
                    <div className="min-w-0 space-y-1">
                      <div className="flex flex-wrap items-center gap-2">
                        <span className="font-medium text-ink-100">{v.name}</span>
                        {v.trade && <span className="fin-chip">{v.trade}</span>}
                      </div>
                      <div className="text-micro text-ink-400">
                        {contact ? `${contact} · ` : ""}{v.payment_terms}
                      </div>
                    </div>
                    <div className="text-right text-micro num text-ink-300">
                      <div>{t("Committed:")} {fmtMoney(v.committed_minor, cur)}</div>
                      <div>{t("Paid:")} {fmtMoney(v.paid_minor, cur)}</div>
                    </div>
                  </div>
                );
              })}
            </div>
          )}
        </div>
      )}
    </div>
  );
}
