import { useCallback, useEffect, useState, type FormEvent } from "react";
import { api } from "../../lib/api";
import { useLocale } from "../../lib/locale";
import type { ProjectFinancialsSummary } from "../../lib/types";
import Button from "../../ui/Button";

type SubTab = "budget" | "quotations" | "invoices" | "vendors";

function fmtMoney(minor: number, currency: string): string {
  const major = minor / 100;
  return `${currency}${major.toLocaleString("en-US", {
    minimumFractionDigits: 0,
    maximumFractionDigits: 2,
  })}`;
}

export default function ProjectFinancials({
  project,
  readOnly,
  onToast,
}: {
  project: string;
  readOnly: boolean;
  onToast: (text: string) => void;
}) {
  const { t } = useLocale();
  const [data, setData] = useState<ProjectFinancialsSummary | null>(null);
  const [loading, setLoading] = useState(true);
  const [error, setError] = useState<string | null>(null);
  const [tab, setTab] = useState<SubTab>("budget");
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

  if (loading && !data) {
    return <div className="p-6 text-label text-ink-400">{t("Loading project financials…")}</div>;
  }

  const cur = data?.currency || "HK$";
  const kpis = data?.kpis;

  return (
    <div className="space-y-4">
      {error && (
        <div className="rounded-md border border-fail/40 bg-fail/10 px-3 py-2 text-label text-fail" role="alert">
          {error}
        </div>
      )}

      {kpis && (
        <div className="grid grid-cols-2 gap-3 sm:grid-cols-3 lg:grid-cols-6">
          {[
            { label: t("Contract Value"), value: fmtMoney(kpis.contract_minor, cur) },
            { label: t("Budget"), value: fmtMoney(kpis.budget_minor, cur) },
            { label: t("Committed"), value: fmtMoney(kpis.committed_minor, cur) },
            { label: t("Actual Spend"), value: fmtMoney(kpis.actual_minor, cur) },
            { label: t("Billed"), value: fmtMoney(kpis.billed_minor, cur) },
            { label: t("Forecast Margin"), value: `${kpis.forecast_margin_pct.toFixed(1)}%` },
          ].map((k) => (
            <div key={k.label} className="card p-3">
              <div className="text-micro text-ink-500">{k.label}</div>
              <div className="mt-1 text-cardtitle font-semibold text-ink-100 num">{k.value}</div>
            </div>
          ))}
        </div>
      )}

      <div className="flex flex-wrap items-center gap-2 border-b border-edge pb-2">
        {(
          [
            ["budget", t("Budget & Margin")],
            ["quotations", t("Quotations")],
            ["invoices", t("Invoices & Bills")],
            ["vendors", t("Vendors")],
          ] as const
        ).map(([id, label]) => (
          <button
            key={id}
            type="button"
            className={`btn btn-sm ${tab === id ? "btn-primary" : "btn-ghost"}`}
            onClick={() => setTab(id)}
          >
            {label}
          </button>
        ))}
      </div>

      {tab === "budget" && data && (
        <div className="space-y-4">
          <div className="card p-4">
            <div className="flex items-center justify-between mb-3">
              <h3 className="text-cardtitle font-semibold text-ink-100">{t("Cost-Code Budget")}</h3>
              {!readOnly && (
                <Button size="sm" variant="ghost" onClick={() => setAddingBudget((v) => !v)}>
                  {addingBudget ? t("Close") : t("+ Budget line")}
                </Button>
              )}
            </div>
            {addingBudget && (
              <form noValidate onSubmit={submitBudget} className="mb-4 grid gap-2 sm:grid-cols-5 items-end rounded-md border border-edge p-3">
                <input className="field" placeholder={t("Code (CC-01)")} value={bCode} onChange={(e) => setBCode(e.target.value)} required />
                <input className="field" placeholder={t("Category")} value={bCat} onChange={(e) => setBCat(e.target.value)} required />
                <input className="field" type="number" step="0.01" placeholder={t("Budget amount")} value={bAmt} onChange={(e) => setBAmt(e.target.value)} required />
                <input className="field" placeholder={t("Vendor (opt)")} value={bVendor} onChange={(e) => setBVendor(e.target.value)} />
                <Button type="submit" size="sm" variant="primary" loading={busyId === "add-budget"}>{t("Save")}</Button>
              </form>
            )}
            {data.budget_lines.length === 0 ? (
              <p className="text-label text-ink-500">{t("No budget lines yet.")}</p>
            ) : (
              <div className="overflow-x-auto">
                <table className="w-full text-left text-label">
                  <thead className="text-micro text-ink-500 border-b border-edge">
                    <tr>
                      <th className="py-1.5 pr-3">{t("Code")}</th>
                      <th className="py-1.5 pr-3">{t("Category")}</th>
                      <th className="py-1.5 pr-3">{t("Vendor")}</th>
                      <th className="py-1.5 pr-3 text-right">{t("Budget")}</th>
                      <th className="py-1.5 pr-3 text-right">{t("Committed")}</th>
                      <th className="py-1.5 text-right">{t("Actual")}</th>
                    </tr>
                  </thead>
                  <tbody className="divide-y divide-edge/60">
                    {data.budget_lines.map((row) => (
                      <tr key={row.id}>
                        <td className="py-2 pr-3 num font-medium text-ink-200">{row.code}</td>
                        <td className="py-2 pr-3 text-ink-100">{row.category}</td>
                        <td className="py-2 pr-3 text-ink-400">{row.vendor_name || "—"}</td>
                        <td className="py-2 pr-3 text-right num">{fmtMoney(row.budget_minor, row.currency || cur)}</td>
                        <td className="py-2 pr-3 text-right num">{fmtMoney(row.committed_minor, row.currency || cur)}</td>
                        <td className="py-2 text-right num">{fmtMoney(row.actual_minor, row.currency || cur)}</td>
                      </tr>
                    ))}
                  </tbody>
                </table>
              </div>
            )}
          </div>

          <div className="card p-4">
            <div className="flex items-center justify-between mb-3">
              <h3 className="text-cardtitle font-semibold text-ink-100">{t("Variation Orders (Change Orders)")}</h3>
              {!readOnly && (
                <Button size="sm" variant="ghost" onClick={() => setAddingVar((v) => !v)}>
                  {addingVar ? t("Close") : t("+ Propose variation")}
                </Button>
              )}
            </div>
            {addingVar && (
              <form noValidate onSubmit={submitVariation} className="mb-4 grid gap-2 sm:grid-cols-5 items-end rounded-md border border-edge p-3">
                <input className="field" placeholder={t("Variation title")} value={vTitle} onChange={(e) => setVTitle(e.target.value)} required />
                <input className="field" placeholder={t("Cost code")} value={vCode} onChange={(e) => setVCode(e.target.value)} required />
                <input className="field" type="number" step="0.01" placeholder={t("Revenue delta")} value={vRev} onChange={(e) => setVRev(e.target.value)} />
                <input className="field" type="number" step="0.01" placeholder={t("Cost delta")} value={vCost} onChange={(e) => setVCost(e.target.value)} />
                <Button type="submit" size="sm" variant="primary" loading={busyId === "add-var"}>{t("Propose")}</Button>
              </form>
            )}
            {data.variations.length === 0 ? (
              <p className="text-label text-ink-500">{t("No variations recorded.")}</p>
            ) : (
              <div className="space-y-2">
                {data.variations.map((v) => (
                  <div key={v.id} className="flex flex-wrap items-center justify-between gap-2 rounded-md border border-edge px-3 py-2 text-label">
                    <div>
                      <span className="font-medium text-ink-100">{v.title}</span>{" "}
                      <span className="text-micro text-ink-500 num">({v.cost_code})</span>
                      <div className="text-micro text-ink-400">
                        {t("Rev")} {fmtMoney(v.revenue_delta_minor, cur)} · {t("Cost")} {fmtMoney(v.cost_delta_minor, cur)} · {v.status}
                      </div>
                    </div>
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
                ))}
              </div>
            )}
          </div>
        </div>
      )}

      {tab === "quotations" && data && (
        <div className="card p-4 space-y-3">
          <div className="flex items-center justify-between">
            <h3 className="text-cardtitle font-semibold text-ink-100">{t("Client & Vendor Quotations")}</h3>
            {!readOnly && (
              <Button size="sm" variant="ghost" onClick={() => setAddingQuote((v) => !v)}>
                {addingQuote ? t("Close") : t("+ New quotation")}
              </Button>
            )}
          </div>
          {addingQuote && (
            <form noValidate onSubmit={submitQuote} className="grid gap-2 sm:grid-cols-6 items-end rounded-md border border-edge p-3">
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
          {data.quotations.length === 0 ? (
            <p className="text-label text-ink-500">{t("No quotations yet.")}</p>
          ) : (
            <div className="space-y-2">
              {data.quotations.map((q) => (
                <div key={q.id} className="flex flex-wrap items-center justify-between gap-2 rounded-md border border-edge px-3 py-2 text-label">
                  <div>
                    <span className="font-medium text-ink-100">{q.title}</span>{" "}
                    <span className="text-micro text-ink-500">({q.direction === "client_quote" ? t("Client") : t("Vendor")})</span>
                    <div className="text-micro text-ink-400">
                      {q.vendor_name ? `${q.vendor_name} · ` : ""}{fmtMoney(q.amount_minor, cur)} · {q.status}
                    </div>
                  </div>
                  <div className="flex gap-2">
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
              ))}
            </div>
          )}
        </div>
      )}

      {tab === "invoices" && data && (
        <div className="card p-4 space-y-3">
          <div className="flex items-center justify-between">
            <h3 className="text-cardtitle font-semibold text-ink-100">{t("Invoices & Vendor Bills (3-Way Match)")}</h3>
            {!readOnly && (
              <Button size="sm" variant="ghost" onClick={() => setAddingBill((v) => !v)}>
                {addingBill ? t("Close") : t("+ Record bill / invoice")}
              </Button>
            )}
          </div>
          {addingBill && (
            <form noValidate onSubmit={submitBill} className="grid gap-2 sm:grid-cols-6 items-end rounded-md border border-edge p-3">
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
          {data.invoices_bills.length === 0 ? (
            <p className="text-label text-ink-500">{t("No invoices or bills yet.")}</p>
          ) : (
            <div className="space-y-2">
              {data.invoices_bills.map((b) => (
                <div key={b.id} className="flex flex-wrap items-center justify-between gap-2 rounded-md border border-edge px-3 py-2 text-label">
                  <div>
                    <span className="font-medium text-ink-100">{b.title}</span>{" "}
                    <span className="text-micro text-ink-500">({b.direction === "client_invoice" ? t("Client invoice") : t("Vendor bill")})</span>
                    <div className="text-micro text-ink-400">
                      {b.vendor_name ? `${b.vendor_name} · ` : ""}{fmtMoney(b.amount_minor, cur)} · {b.status}
                      {b.direction === "vendor_bill" && (
                        <> · {b.po_match ? "PO ✓" : "PO ✗"} · {b.verified_match ? t("Verified ✓") : t("Unverified")}</>
                      )}
                    </div>
                  </div>
                  <div className="flex gap-2">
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
              ))}
            </div>
          )}
        </div>
      )}

      {tab === "vendors" && data && (
        <div className="card p-4 space-y-3">
          <div className="flex items-center justify-between">
            <h3 className="text-cardtitle font-semibold text-ink-100">{t("Assigned Vendors & Subcontractors")}</h3>
            {!readOnly && (
              <Button size="sm" variant="ghost" onClick={() => setAddingVendor((v) => !v)}>
                {addingVendor ? t("Close") : t("+ Assign vendor")}
              </Button>
            )}
          </div>
          {addingVendor && (
            <form noValidate onSubmit={submitVendor} className="grid gap-2 sm:grid-cols-5 items-end rounded-md border border-edge p-3">
              <input className="field" placeholder={t("Vendor name")} value={venName} onChange={(e) => setVenName(e.target.value)} required />
              <input className="field" placeholder={t("Trade / role")} value={venTrade} onChange={(e) => setVenTrade(e.target.value)} />
              <input className="field" placeholder={t("Contact")} value={venContact} onChange={(e) => setVenContact(e.target.value)} />
              <input className="field" placeholder={t("Payment terms")} value={venTerms} onChange={(e) => setVenTerms(e.target.value)} />
              <Button type="submit" size="sm" variant="primary" loading={busyId === "add-vendor"}>{t("Assign")}</Button>
            </form>
          )}
          {data.vendors.length === 0 ? (
            <p className="text-label text-ink-500">{t("No vendors assigned yet.")}</p>
          ) : (
            <div className="space-y-2">
              {data.vendors.map((v) => (
                <div key={v.id} className="flex flex-wrap items-center justify-between gap-2 rounded-md border border-edge px-3 py-2 text-label">
                  <div>
                    <span className="font-medium text-ink-100">{v.name}</span>
                    {v.trade && <span className="ml-2 text-micro text-ink-500">{v.trade}</span>}
                    <div className="text-micro text-ink-400">
                      {v.contact_name ? `${v.contact_name} · ` : ""}{v.payment_terms}
                    </div>
                  </div>
                  <div className="text-right text-micro num text-ink-300">
                    <div>{t("Committed:")} {fmtMoney(v.committed_minor, cur)}</div>
                    <div>{t("Paid:")} {fmtMoney(v.paid_minor, cur)}</div>
                  </div>
                </div>
              ))}
            </div>
          )}
        </div>
      )}
    </div>
  );
}
