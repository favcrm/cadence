import { useId, useState, type FormEvent } from "react";
import { api } from "../../lib/api";
import { useLocale } from "../../lib/locale";
import type { ProjectFinancialsSummary } from "../../lib/types";
import Button from "../../ui/Button";
import {
  buildProfitStatement,
  fmtDelta,
  fmtMoney,
  profitStatementToCsv,
  suggestNextCostCode,
  type ProfitCostLine,
} from "./profitStatementModel";

const COST_PRESETS = [
  { id: "trade", label: "Direct trade", suffix: "TRADE", category: "" },
  { id: "labor", label: "Internal labor", suffix: "LABOR", category: "Internal Labor" },
  { id: "overhead", label: "Overhead", suffix: "OVERHEAD", category: "Project Overhead" },
  { id: "contingency", label: "Contingency", suffix: "CONTING", category: "Contingency" },
  { id: "fees", label: "Permits & fees", suffix: "FEES", category: "Permits & Fees" },
] as const;

function toMinor(raw: string): number {
  return Math.round((Number.parseFloat(raw) || 0) * 100);
}

function profitTone(value: number): string {
  if (value > 0) return "text-ok";
  if (value < 0) return "text-fail";
  return "text-ink-200";
}

function varianceTone(varianceMinor: number): string {
  if (varianceMinor < 0) return "text-fail";
  if (varianceMinor > 0) return "text-ok";
  return "text-ink-400";
}

export default function ProfitStatement({
  project,
  projectTitle,
  clientName,
  data,
  readOnly,
  onChanged,
  onToast,
  onError,
}: {
  project: string;
  projectTitle?: string;
  clientName?: string;
  data: ProjectFinancialsSummary;
  readOnly: boolean;
  onChanged: () => void;
  onToast: (text: string) => void;
  onError: (text: string | null) => void;
}) {
  const { t } = useLocale();
  const [includePending, setIncludePending] = useState(false);
  const [busyId, setBusyId] = useState<string | null>(null);

  // Inline revenue line creation
  const [addingRev, setAddingRev] = useState(false);
  const [revTitle, setRevTitle] = useState("");
  const [revAmt, setRevAmt] = useState("");
  const [revAcceptNow, setRevAcceptNow] = useState(true);
  const revAcceptId = useId();

  // Inline cost line creation
  const [addingCost, setAddingCost] = useState(false);
  const [costCode, setCostCode] = useState("");
  const [costCat, setCostCat] = useState("");
  const [costAmt, setCostAmt] = useState("");
  const [costVendor, setCostVendor] = useState("");

  // Inline cost line edit
  const [editingCode, setEditingCode] = useState<string | null>(null);
  const [editCat, setEditCat] = useState("");
  const [editAmt, setEditAmt] = useState("");
  const [editVendor, setEditVendor] = useState("");

  const statement = buildProfitStatement(data, { includePendingVariations: includePending });
  const cur = statement.currency;
  const existingCodes = (data.budget_lines ?? []).map((b) => b.code);

  const openAddCost = () => {
    setAddingRev(false);
    setEditingCode(null);
    setCostCode(suggestNextCostCode(existingCodes, "COST"));
    setCostCat("");
    setCostAmt("");
    setCostVendor("");
    setAddingCost(true);
  };

  const applyPreset = (suffix: string, category: string) => {
    setCostCode(suggestNextCostCode(existingCodes, suffix));
    if (category) setCostCat(t(category));
  };

  const openAddRevenue = () => {
    setAddingCost(false);
    setEditingCode(null);
    setRevTitle("");
    setRevAmt("");
    setRevAcceptNow(true);
    setAddingRev(true);
  };

  const startEditCost = (line: ProfitCostLine) => {
    setAddingCost(false);
    setAddingRev(false);
    setEditingCode(line.code);
    setEditCat(line.category);
    setEditAmt(String(line.storedBudgetMinor / 100));
    setEditVendor(line.vendorName);
  };

  const advanceQuoteToAccepted = async (quoteId: string, startingStatus?: string): Promise<boolean> => {
    try {
      if (startingStatus === "draft" || !startingStatus) {
        await api.advanceClientQuote(project, quoteId);
      }
      if (startingStatus !== "accepted") {
        await api.advanceClientQuote(project, quoteId);
      }
      return true;
    } catch {
      return false;
    }
  };

  const submitRevenue = async (keepOpen: boolean) => {
    const title = revTitle.trim();
    const amountMinor = toMinor(revAmt);
    if (!title || amountMinor <= 0) {
      onError(t("Enter a revenue description and a positive amount."));
      return;
    }
    setBusyId("add-rev");
    onError(null);
    try {
      const created = (await api.draftQuotation(project, {
        direction: "client_quote",
        title,
        amount_minor: amountMinor,
      })) as { id?: string; status?: string } | null | undefined;
      if (revAcceptNow && created?.id) {
        const promoted = await advanceQuoteToAccepted(created.id, created.status ?? "draft");
        if (promoted) {
          onToast(t("Revenue line added to contract"));
        } else {
          onToast(t("Revenue line drafted — owner approval required to mark accepted"));
        }
      } else {
        onToast(t("Revenue line drafted"));
      }
      onChanged();
      setRevTitle("");
      setRevAmt("");
      if (!keepOpen) setAddingRev(false);
    } catch (e: unknown) {
      onError(e instanceof Error ? e.message : String(e));
    } finally {
      setBusyId(null);
    }
  };

  const includeDraftQuote = async (quoteId: string) => {
    setBusyId(`inc-${quoteId}`);
    onError(null);
    try {
      const promoted = await advanceQuoteToAccepted(quoteId, "draft");
      if (promoted) {
        onToast(t("Quotation included in contract revenue"));
        onChanged();
      } else {
        onError(t("Owner approval required to mark a client quotation accepted."));
      }
    } catch (e: unknown) {
      onError(e instanceof Error ? e.message : String(e));
    } finally {
      setBusyId(null);
    }
  };

  const submitCostLine = async (keepOpen: boolean) => {
    const code = costCode.trim();
    const category = costCat.trim();
    if (!code || !category) {
      onError(t("Cost code and description are required."));
      return;
    }
    setBusyId("add-cost");
    onError(null);
    try {
      await api.upsertBudgetLine(project, {
        code,
        category,
        budget_minor: toMinor(costAmt),
        vendor_name: costVendor.trim() || undefined,
      });
      onToast(t("Cost line saved"));
      onChanged();
      const nextCodes = [...existingCodes, code];
      setCostCode(suggestNextCostCode(nextCodes, "COST"));
      setCostCat("");
      setCostAmt("");
      setCostVendor("");
      if (!keepOpen) setAddingCost(false);
    } catch (e: unknown) {
      onError(e instanceof Error ? e.message : String(e));
    } finally {
      setBusyId(null);
    }
  };

  const saveEditCost = async (e: FormEvent, line: ProfitCostLine) => {
    e.preventDefault();
    const category = editCat.trim();
    if (!category) {
      onError(t("Cost line description is required."));
      return;
    }
    setBusyId(`edit-${line.code}`);
    onError(null);
    try {
      await api.upsertBudgetLine(project, {
        code: line.code,
        category,
        budget_minor: toMinor(editAmt),
        vendor_name: editVendor.trim() || undefined,
      });
      onToast(t("Cost line updated"));
      setEditingCode(null);
      onChanged();
    } catch (e: unknown) {
      onError(e instanceof Error ? e.message : String(e));
    } finally {
      setBusyId(null);
    }
  };

  const handleExportCsv = () => {
    const csv = profitStatementToCsv(statement, {
      project,
      projectTitle,
      client: clientName,
      currency: cur,
    });
    const blob = new Blob([csv], { type: "text/csv;charset=utf-8;" });
    const url = URL.createObjectURL(blob);
    const link = document.createElement("a");
    link.href = url;
    link.download = `${project}-profit-statement.csv`;
    document.body.append(link);
    link.click();
    link.remove();
    URL.revokeObjectURL(url);
  };

  const wipLabel =
    statement.wipDeltaMinor > 0
      ? t("Under-billed")
      : statement.wipDeltaMinor < 0
        ? t("Over-billed")
        : t("Balanced");

  return (
    <div className="fin-statement-root space-y-4">
      <div className="fin-card space-y-4">
        <div className="fin-statement-head">
          <div className="min-w-0">
            <h3 className="text-cardtitle font-semibold text-ink-100">
              {t("Project Profit & Loss Estimate")}
            </h3>
            <p className="mt-0.5 text-micro text-ink-400">
              {[projectTitle || project, clientName, t("Per-code Estimate at Completion (EAC)")]
                .filter(Boolean)
                .join(" · ")}
            </p>
          </div>
          <div className="fin-no-print flex flex-wrap items-center gap-2">
            {statement.pendingVariationsCount > 0 && (
              <button
                type="button"
                aria-pressed={includePending}
                className={`fin-toggle-pill ${includePending ? "is-on" : ""}`}
                onClick={() => setIncludePending((v) => !v)}
              >
                {t("Include pending VOs")} ({statement.pendingVariationsCount})
              </button>
            )}
            <Button size="sm" variant="ghost" onClick={handleExportCsv}>
              {t("Export CSV")}
            </Button>
            <Button size="sm" variant="ghost" onClick={() => window.print()}>
              {t("Print / PDF")}
            </Button>
          </div>
        </div>

        <div className="fin-statement-summary-grid">
          <div className="fin-statement-tile">
            <div className="text-micro text-ink-500">{t("Projected Revenue")}</div>
            <div className="mt-1 text-cardtitle font-semibold text-ink-100 num">
              {fmtMoney(statement.projectedRevenueMinor, cur)}
            </div>
            <div className="mt-1 text-micro text-ink-400 num">
              {t("Base")} {fmtMoney(statement.baseContractMinor, cur)}
              {statement.approvedVariationRevMinor !== 0 &&
                ` · ${t("VOs")} ${fmtDelta(statement.approvedVariationRevMinor, cur)}`}
              {includePending &&
                statement.pendingVariationRevMinor !== 0 &&
                ` · ${t("Pending")} ${fmtDelta(statement.pendingVariationRevMinor, cur)}`}
            </div>
          </div>

          <div className="fin-statement-tile">
            <div className="text-micro text-ink-500">{t("Forecast Cost (EAC)")}</div>
            <div className="mt-1 text-cardtitle font-semibold text-ink-100 num">
              {fmtMoney(statement.totalForecastCostMinor, cur)}
            </div>
            <div className="mt-1 text-micro text-ink-400 num">
              {t("Budget")} {fmtMoney(statement.totalRevisedBudgetMinor, cur)} · {t("Actual")}{" "}
              {fmtMoney(statement.totalActualMinor, cur)}
            </div>
          </div>

          <div className="fin-statement-tile">
            <div className="text-micro text-ink-500">{t("Estimated Gross Profit")}</div>
            <div
              className={`mt-1 text-cardtitle font-semibold num ${profitTone(statement.estimatedProfitMinor)}`}
            >
              {fmtMoney(statement.estimatedProfitMinor, cur)}
            </div>
            <div className="mt-1 text-micro text-ink-400 num">
              {statement.estimatedMarginPct.toFixed(1)}% {t("margin")} ·{" "}
              {statement.estimatedMarkupPct.toFixed(1)}% {t("markup")}
              {statement.marginDriftPts !== 0 &&
                ` (${statement.marginDriftPts > 0 ? "+" : ""}${statement.marginDriftPts.toFixed(1)} pts)`}
            </div>
          </div>
        </div>

        <div className="overflow-x-auto">
          <table className="fin-table fin-statement-table">
            <thead>
              <tr>
                <th>{t("Line Item")}</th>
                <th className="text-right">{t("Budget / Contract")}</th>
                <th className="text-right">{t("Committed")}</th>
                <th className="text-right">{t("Actual")}</th>
                <th className="text-right">{t("Forecast (EAC)")}</th>
                <th className="text-right">{t("Variance")}</th>
              </tr>
            </thead>
            <tbody>
              {/* Section 1: Revenue */}
              <tr className="fin-statement-sec-row">
                <td colSpan={6}>
                  <div className="flex flex-wrap items-center justify-between gap-2">
                    <span className="fin-statement-sec-label">{t("Revenue")}</span>
                    {!readOnly && (
                      <span className="fin-no-print">
                        <Button
                          size="sm"
                          variant="ghost"
                          onClick={() => (addingRev ? setAddingRev(false) : openAddRevenue())}
                        >
                          {addingRev ? t("Close") : t("+ Add revenue line")}
                        </Button>
                      </span>
                    )}
                  </div>
                </td>
              </tr>

              {addingRev && (
                <tr className="fin-no-print">
                  <td colSpan={6}>
                    <form
                      noValidate
                      onSubmit={(e) => {
                        e.preventDefault();
                        void submitRevenue(false);
                      }}
                      className="fin-form space-y-2.5"
                    >
                      <div className="grid gap-2 sm:grid-cols-3 items-end">
                        <input
                          className="field sm:col-span-2"
                          placeholder={t("Revenue item (e.g. Base Contract, Design Fee, Phase 2)")}
                          value={revTitle}
                          onChange={(e) => setRevTitle(e.target.value)}
                          required
                        />
                        <input
                          className="field"
                          type="number"
                          step="0.01"
                          placeholder={t("Amount")}
                          value={revAmt}
                          onChange={(e) => setRevAmt(e.target.value)}
                          required
                        />
                      </div>
                      <div className="flex flex-wrap items-center justify-between gap-2">
                        <label
                          htmlFor={revAcceptId}
                          className="flex items-center gap-2 text-micro text-ink-300 cursor-pointer"
                        >
                          <input
                            id={revAcceptId}
                            type="checkbox"
                            checked={revAcceptNow}
                            onChange={(e) => setRevAcceptNow(e.target.checked)}
                          />
                          {t("Include in contract (mark accepted)")}
                        </label>
                        <div className="flex flex-wrap items-center gap-2">
                          <Button type="submit" size="sm" variant="primary" loading={busyId === "add-rev"}>
                            {t("Save")}
                          </Button>
                          <Button
                            type="button"
                            size="sm"
                            variant="ghost"
                            disabled={busyId === "add-rev"}
                            onClick={() => void submitRevenue(true)}
                          >
                            {t("Save & add another")}
                          </Button>
                          <Button type="button" size="sm" variant="ghost" onClick={() => setAddingRev(false)}>
                            {t("Cancel")}
                          </Button>
                        </div>
                      </div>
                    </form>
                  </td>
                </tr>
              )}

              {statement.baseRevenueLines.length === 0 &&
              statement.approvedVariationRevLines.length === 0 &&
              (!includePending || statement.pendingVariationRevLines.length === 0) ? (
                <tr>
                  <td colSpan={6} className="text-ink-400">
                    {statement.projectedRevenueMinor > 0
                      ? t("Contract revenue summarized from project total.")
                      : t("No accepted contract revenue lines yet.")}
                  </td>
                </tr>
              ) : (
                <>
                  {statement.baseRevenueLines.map((r) => (
                    <tr key={r.id}>
                      <td>
                        <div className="flex flex-wrap items-center gap-2">
                          <span className="font-medium text-ink-100">{r.title}</span>
                          <span className={`fin-chip ${r.status === "accepted" ? "is-ok" : "is-info"}`}>
                            {r.status === "accepted" ? t("Accepted") : t("Sent")}
                          </span>
                        </div>
                      </td>
                      <td className="text-right num text-ink-200">{fmtMoney(r.amountMinor, cur)}</td>
                      <td className="text-right num text-ink-500">—</td>
                      <td className="text-right num text-ink-500">—</td>
                      <td className="text-right num text-ink-100">{fmtMoney(r.amountMinor, cur)}</td>
                      <td className="text-right num text-ink-400">{fmtMoney(0, cur)}</td>
                    </tr>
                  ))}
                  {statement.approvedVariationRevLines.map((r) => (
                    <tr key={`rev-vo-${r.id}`}>
                      <td>
                        <div className="flex flex-wrap items-center gap-2">
                          <span className="text-ink-200">{r.title}</span>
                          {r.costCode && <span className="fin-chip num">{r.costCode}</span>}
                          <span className="fin-chip is-ok">{t("Approved VO")}</span>
                        </div>
                      </td>
                      <td className="text-right num text-ink-200">{fmtDelta(r.amountMinor, cur)}</td>
                      <td className="text-right num text-ink-500">—</td>
                      <td className="text-right num text-ink-500">—</td>
                      <td className="text-right num text-ink-100">{fmtDelta(r.amountMinor, cur)}</td>
                      <td className="text-right num text-ink-400">—</td>
                    </tr>
                  ))}
                  {includePending &&
                    statement.pendingVariationRevLines.map((r) => (
                      <tr key={`rev-pvo-${r.id}`}>
                        <td>
                          <div className="flex flex-wrap items-center gap-2">
                            <span className="text-ink-200">{r.title}</span>
                            {r.costCode && <span className="fin-chip num">{r.costCode}</span>}
                            <span className="fin-chip is-warn">{t("Pending VO")}</span>
                          </div>
                        </td>
                        <td className="text-right num text-ink-300">{fmtDelta(r.amountMinor, cur)}</td>
                        <td className="text-right num text-ink-500">—</td>
                        <td className="text-right num text-ink-500">—</td>
                        <td className="text-right num text-ink-200">{fmtDelta(r.amountMinor, cur)}</td>
                        <td className="text-right num text-ink-400">—</td>
                      </tr>
                    ))}
                </>
              )}

              {statement.draftRevenueLines.map((q) => (
                <tr key={`draft-${q.id}`} className="fin-no-print">
                  <td>
                    <div className="flex flex-wrap items-center gap-2 text-ink-400">
                      <span>{q.title}</span>
                      <span className="fin-chip">{t("Draft — excluded")}</span>
                    </div>
                  </td>
                  <td className="text-right num text-ink-400">{fmtMoney(q.amount_minor, cur)}</td>
                  <td colSpan={3} />
                  <td className="text-right">
                    {!readOnly && (
                      <Button
                        size="sm"
                        variant="ghost"
                        loading={busyId === `inc-${q.id}`}
                        onClick={() => void includeDraftQuote(q.id)}
                      >
                        {t("Include")}
                      </Button>
                    )}
                  </td>
                </tr>
              ))}

              <tr className="fin-statement-subtotal">
                <td className="font-semibold text-ink-100">{t("Total Projected Revenue")}</td>
                <td className="text-right num font-semibold text-ink-200">
                  {fmtMoney(statement.projectedRevenueMinor, cur)}
                </td>
                <td className="text-right num text-ink-500">—</td>
                <td className="text-right num text-ink-200" title={t("Billed to date")}>
                  {fmtMoney(statement.billedMinor, cur)}
                </td>
                <td className="text-right num font-semibold text-ink-100">
                  {fmtMoney(statement.projectedRevenueMinor, cur)}
                </td>
                <td className="text-right num text-ink-400">{fmtMoney(0, cur)}</td>
              </tr>

              {/* Section 2: Direct Costs & Expenses */}
              <tr className="fin-statement-sec-row">
                <td colSpan={6}>
                  <div className="flex flex-wrap items-center justify-between gap-2">
                    <span className="fin-statement-sec-label">{t("Direct Costs & Expenses")}</span>
                    {!readOnly && (
                      <span className="fin-no-print">
                        <Button
                          size="sm"
                          variant="ghost"
                          onClick={() => (addingCost ? setAddingCost(false) : openAddCost())}
                        >
                          {addingCost ? t("Close") : t("+ Add cost line")}
                        </Button>
                      </span>
                    )}
                  </div>
                </td>
              </tr>

              {addingCost && (
                <tr className="fin-no-print">
                  <td colSpan={6}>
                    <form
                      noValidate
                      onSubmit={(e) => {
                        e.preventDefault();
                        void submitCostLine(false);
                      }}
                      className="fin-form space-y-2.5"
                    >
                      <div className="flex flex-wrap items-center gap-1.5">
                        <span className="text-micro text-ink-400 mr-1">{t("Preset:")}</span>
                        {COST_PRESETS.map((p) => (
                          <button
                            key={p.id}
                            type="button"
                            className="fin-preset-chip"
                            onClick={() => applyPreset(p.suffix, p.category)}
                          >
                            {t(p.label)}
                          </button>
                        ))}
                      </div>
                      <div className="grid gap-2 sm:grid-cols-4 items-end">
                        <input
                          className="field"
                          placeholder={t("Code (e.g. 04-LABOR)")}
                          value={costCode}
                          onChange={(e) => setCostCode(e.target.value)}
                          required
                        />
                        <input
                          className="field"
                          placeholder={t("Line item description")}
                          value={costCat}
                          onChange={(e) => setCostCat(e.target.value)}
                          required
                        />
                        <input
                          className="field"
                          type="number"
                          step="0.01"
                          placeholder={t("Estimated cost")}
                          value={costAmt}
                          onChange={(e) => setCostAmt(e.target.value)}
                          required
                        />
                        <input
                          className="field"
                          placeholder={t("Vendor / owner (opt)")}
                          value={costVendor}
                          onChange={(e) => setCostVendor(e.target.value)}
                        />
                      </div>
                      <div className="flex flex-wrap items-center justify-end gap-2">
                        <Button type="submit" size="sm" variant="primary" loading={busyId === "add-cost"}>
                          {t("Save")}
                        </Button>
                        <Button
                          type="button"
                          size="sm"
                          variant="ghost"
                          disabled={busyId === "add-cost"}
                          onClick={() => void submitCostLine(true)}
                        >
                          {t("Save & add another")}
                        </Button>
                        <Button type="button" size="sm" variant="ghost" onClick={() => setAddingCost(false)}>
                          {t("Cancel")}
                        </Button>
                      </div>
                    </form>
                  </td>
                </tr>
              )}

              {statement.costLines.length === 0 ? (
                <tr>
                  <td colSpan={6} className="text-ink-400">
                    {t("No cost lines added yet.")}
                  </td>
                </tr>
              ) : (
                statement.costLines.map((c) => {
                  const isEditing = editingCode === c.code && !c.isUnallocated;
                  if (isEditing) {
                    return (
                      <tr key={c.id} className="fin-no-print">
                        <td colSpan={6}>
                          <form
                            noValidate
                            onSubmit={(e) => void saveEditCost(e, c)}
                            className="fin-form space-y-2"
                          >
                            <div className="flex flex-wrap items-center justify-between gap-2 text-micro text-ink-400">
                              <span>
                                {t("Editing")} <strong className="text-ink-200 num">{c.code}</strong>
                              </span>
                              {c.addsVoExternally && c.approvedVarCostMinor !== 0 && (
                                <span className="num">
                                  {t("Base budget")} ({t("Approved VOs")}{" "}
                                  {fmtDelta(c.approvedVarCostMinor, cur)} {t("added automatically")})
                                </span>
                              )}
                            </div>
                            <div className="grid gap-2 sm:grid-cols-4 items-end">
                              <input
                                className="field sm:col-span-2"
                                placeholder={t("Line item description")}
                                value={editCat}
                                onChange={(e) => setEditCat(e.target.value)}
                                required
                              />
                              <input
                                className="field"
                                type="number"
                                step="0.01"
                                placeholder={t("Base budget amount")}
                                value={editAmt}
                                onChange={(e) => setEditAmt(e.target.value)}
                                required
                              />
                              <input
                                className="field"
                                placeholder={t("Vendor / owner (opt)")}
                                value={editVendor}
                                onChange={(e) => setEditVendor(e.target.value)}
                              />
                            </div>
                            <div className="flex items-center justify-end gap-2">
                              <Button
                                type="submit"
                                size="sm"
                                variant="primary"
                                loading={busyId === `edit-${c.code}`}
                              >
                                {t("Save")}
                              </Button>
                              <Button
                                type="button"
                                size="sm"
                                variant="ghost"
                                onClick={() => setEditingCode(null)}
                              >
                                {t("Cancel")}
                              </Button>
                            </div>
                          </form>
                        </td>
                      </tr>
                    );
                  }

                  return (
                    <tr key={c.id}>
                      <td>
                        <div className="flex flex-wrap items-center gap-2">
                          <span className="fin-chip num">{c.code}</span>
                          <span className="font-medium text-ink-100">{c.category}</span>
                          {includePending && c.pendingVarCostMinor !== 0 && (
                            <span className="fin-chip is-warn num">
                              {t("Pending VO")} {fmtDelta(c.pendingVarCostMinor, cur)}
                            </span>
                          )}
                          {!readOnly && !c.isUnallocated && (
                            <button
                              type="button"
                              className="fin-no-print fin-inline-action"
                              onClick={() => startEditCost(c)}
                            >
                              {t("Edit")}
                            </button>
                          )}
                        </div>
                        {(c.vendorName || c.etcMinor > 0) && (
                          <div className="mt-0.5 text-micro text-ink-400 num">
                            {[
                              c.vendorName,
                              c.etcMinor > 0 ? `${t("ETC")} ${fmtMoney(c.etcMinor, cur)}` : "",
                            ]
                              .filter(Boolean)
                              .join(" · ")}
                          </div>
                        )}
                      </td>
                      <td className="text-right num text-ink-200">
                        {fmtMoney(c.revisedBudgetMinor, cur)}
                      </td>
                      <td className="text-right num text-ink-300">
                        {fmtMoney(c.committedMinor, cur)}
                      </td>
                      <td className="text-right num text-ink-300">{fmtMoney(c.actualMinor, cur)}</td>
                      <td className="text-right num font-medium text-ink-100">
                        {fmtMoney(c.forecastCostMinor, cur)}
                      </td>
                      <td className={`text-right num font-medium ${varianceTone(c.varianceMinor)}`}>
                        {fmtDelta(c.varianceMinor, cur)}
                      </td>
                    </tr>
                  );
                })
              )}

              <tr className="fin-statement-subtotal">
                <td className="font-semibold text-ink-100">{t("Total Forecast Cost (EAC)")}</td>
                <td className="text-right num font-semibold text-ink-200">
                  {fmtMoney(statement.totalRevisedBudgetMinor, cur)}
                </td>
                <td className="text-right num font-semibold text-ink-200">
                  {fmtMoney(statement.totalCommittedMinor, cur)}
                </td>
                <td className="text-right num font-semibold text-ink-200">
                  {fmtMoney(statement.totalActualMinor, cur)}
                </td>
                <td className="text-right num font-semibold text-ink-100">
                  {fmtMoney(statement.totalForecastCostMinor, cur)}
                </td>
                <td
                  className={`text-right num font-semibold ${varianceTone(statement.totalVarianceMinor)}`}
                >
                  {fmtDelta(statement.totalVarianceMinor, cur)}
                </td>
              </tr>

              {/* Section 3: Bottom Line */}
              <tr className="fin-statement-total">
                <td>
                  <div className="font-semibold text-ink-100">{t("Estimated Gross Profit")}</div>
                  <div className="text-micro text-ink-400 num">
                    {t("Gross margin")} {statement.estimatedMarginPct.toFixed(1)}% · {t("Markup")}{" "}
                    {statement.estimatedMarkupPct.toFixed(1)}%
                    {statement.marginDriftPts !== 0 &&
                      ` · ${statement.marginDriftPts > 0 ? "+" : ""}${statement.marginDriftPts.toFixed(1)} pts ${t("vs original")}`}
                  </div>
                </td>
                <td className="text-right num font-semibold text-ink-200">
                  {fmtMoney(
                    statement.projectedRevenueMinor - statement.totalRevisedBudgetMinor,
                    cur,
                  )}
                </td>
                <td className="text-right num text-ink-500">—</td>
                <td
                  className={`text-right num font-medium ${profitTone(statement.actualToDateProfitMinor)}`}
                  title={t("Billed minus actual spend to date")}
                >
                  {fmtMoney(statement.actualToDateProfitMinor, cur)}
                </td>
                <td
                  className={`text-right num font-semibold ${profitTone(statement.estimatedProfitMinor)}`}
                >
                  {fmtMoney(statement.estimatedProfitMinor, cur)}
                </td>
                <td
                  className={`text-right num font-semibold ${varianceTone(statement.totalVarianceMinor)}`}
                >
                  {fmtDelta(statement.totalVarianceMinor, cur)}
                </td>
              </tr>
            </tbody>
          </table>
        </div>
      </div>

      {/* Cash Flow & WIP Strip */}
      <div className="fin-card space-y-3">
        <div className="flex flex-wrap items-center justify-between gap-2">
          <h4 className="text-label font-semibold text-ink-100">
            {t("Cash Flow & Work-in-Progress (WIP)")}
          </h4>
          <span className="text-micro text-ink-400 num">
            {statement.costProgressPct.toFixed(1)}% {t("cost incurred")}
          </span>
        </div>
        <div className="fin-cash-grid">
          <div className="fin-statement-tile">
            <div className="text-micro text-ink-500">{t("Billed & Collected")}</div>
            <div className="mt-1 text-label font-semibold text-ink-100 num">
              {fmtMoney(statement.billedMinor, cur)}
            </div>
            <div className="mt-1 text-micro text-ink-400 num">
              {t("Collected")} {fmtMoney(statement.collectedMinor, cur)} · {t("Unbilled")}{" "}
              {fmtMoney(statement.unbilledMinor, cur)}
            </div>
          </div>

          <div className="fin-statement-tile">
            <div className="text-micro text-ink-500">{t("Payables & Paid")}</div>
            <div className="mt-1 text-label font-semibold text-ink-100 num">
              {fmtMoney(statement.billsApprovedMinor, cur)}
            </div>
            <div className="mt-1 text-micro text-ink-400 num">
              {t("Paid")} {fmtMoney(statement.paidOutMinor, cur)} · {t("Unpaid")}{" "}
              {fmtMoney(statement.payableMinor, cur)}
            </div>
          </div>

          <div className="fin-statement-tile">
            <div className="text-micro text-ink-500">{t("Net Cash Position")}</div>
            <div
              className={`mt-1 text-label font-semibold num ${
                statement.netCashMinor >= 0 ? "text-ok" : "text-warn"
              }`}
            >
              {fmtDelta(statement.netCashMinor, cur)}
            </div>
            <div className="mt-1 text-micro text-ink-400">
              {t("Collected minus paid out")}
            </div>
          </div>

          <div className="fin-statement-tile">
            <div className="text-micro text-ink-500">{t("WIP Position")}</div>
            <div className="mt-1 text-label font-semibold text-ink-100 num">
              {wipLabel}
              {statement.wipDeltaMinor !== 0 && ` ${fmtMoney(Math.abs(statement.wipDeltaMinor), cur)}`}
            </div>
            <div className="mt-1 text-micro text-ink-400 num">
              {t("Earned revenue")} {fmtMoney(statement.earnedRevenueMinor, cur)}
            </div>
          </div>
        </div>
      </div>
    </div>
  );
}
