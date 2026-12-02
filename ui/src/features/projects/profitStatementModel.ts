import type {
  ProjectBudgetLine,
  ProjectFinancialsSummary,
  ProjectInvoiceBill,
  ProjectQuotation,
  ProjectVariation,
} from "../../lib/types";

export function fmtMoney(minor: number | undefined | null, currency: string): string {
  if (typeof minor !== "number" || !Number.isFinite(minor)) return "—";
  const sign = minor < 0 ? "-" : "";
  const major = Math.abs(minor) / 100;
  return `${sign}${currency}${major.toLocaleString("en-US", {
    minimumFractionDigits: 0,
    maximumFractionDigits: 2,
  })}`;
}

export function fmtDelta(minor: number | undefined | null, currency: string): string {
  if (typeof minor !== "number" || !Number.isFinite(minor)) return "—";
  if (minor > 0) return `+${fmtMoney(minor, currency)}`;
  if (minor < 0) return fmtMoney(minor, currency);
  return fmtMoney(0, currency);
}

export interface ProfitRevenueLine {
  id: string;
  kind: "base_contract" | "approved_variation" | "pending_variation";
  title: string;
  status: string;
  costCode?: string;
  amountMinor: number;
}

export interface ProfitCostLine {
  id: string;
  code: string;
  category: string;
  vendorName: string;
  isUnallocated: boolean;
  storedBudgetMinor: number;
  addsVoExternally: boolean;
  originalBudgetMinor: number;
  approvedVarCostMinor: number;
  pendingVarCostMinor: number;
  revisedBudgetMinor: number;
  committedMinor: number;
  actualMinor: number;
  etcMinor: number;
  forecastCostMinor: number;
  varianceMinor: number;
}

export interface ProfitStatementData {
  currency: string;
  includePendingVariations: boolean;
  pendingVariationsCount: number;
  baseRevenueLines: ProfitRevenueLine[];
  draftRevenueLines: ProjectQuotation[];
  approvedVariationRevLines: ProfitRevenueLine[];
  pendingVariationRevLines: ProfitRevenueLine[];
  baseContractMinor: number;
  approvedVariationRevMinor: number;
  pendingVariationRevMinor: number;
  projectedRevenueMinor: number;
  costLines: ProfitCostLine[];
  totalOriginalBudgetMinor: number;
  totalRevisedBudgetMinor: number;
  totalCommittedMinor: number;
  totalActualMinor: number;
  totalEtcMinor: number;
  totalForecastCostMinor: number;
  totalVarianceMinor: number;
  originalProfitMinor: number;
  originalMarginPct: number;
  estimatedProfitMinor: number;
  estimatedMarginPct: number;
  estimatedMarkupPct: number;
  marginDriftPts: number;
  actualToDateProfitMinor: number;
  billedMinor: number;
  draftedInvoiceMinor: number;
  issuedInvoiceMinor: number;
  collectedMinor: number;
  receivableMinor: number;
  unbilledMinor: number;
  billsApprovedMinor: number;
  paidOutMinor: number;
  payableMinor: number;
  netCashMinor: number;
  costProgressPct: number;
  earnedRevenueMinor: number;
  wipDeltaMinor: number;
}

type SummaryCompat = ProjectFinancialsSummary & {
  bills?: ProjectInvoiceBill[];
  kpis?: Partial<ProjectFinancialsSummary["kpis"]> & {
    contract_value_minor?: number;
    actual_spend_minor?: number;
  };
};

function num(value: number | undefined | null, fallback = 0): number {
  return typeof value === "number" && Number.isFinite(value) ? value : fallback;
}

function roundPct(numerator: number, denominator: number): number {
  if (denominator <= 0) return 0;
  return Math.round((numerator / denominator) * 1000) / 10;
}

function sumByCode(items: ProjectVariation[], status: "approved" | "pending"): Map<string, number> {
  const map = new Map<string, number>();
  for (const v of items) {
    if (v.status !== status || !v.cost_code) continue;
    map.set(v.cost_code, (map.get(v.cost_code) ?? 0) + num(v.cost_delta_minor));
  }
  return map;
}

/**
 * Derive a reconciled Project Profit & Loss Statement from `ProjectFinancialsSummary`.
 * Computes Estimate at Completion (EAC) per cost code rather than masking code overruns
 * beneath unspent budget in other cost codes.
 */
export function buildProfitStatement(
  rawSummary: ProjectFinancialsSummary,
  options: { includePendingVariations: boolean },
): ProfitStatementData {
  const summary = rawSummary as SummaryCompat;
  const currency = summary.currency || "HK$";
  const kpis = summary.kpis ?? {};
  const budgetLines: ProjectBudgetLine[] = Array.isArray(summary.budget_lines)
    ? summary.budget_lines
    : [];
  const variations: ProjectVariation[] = Array.isArray(summary.variations) ? summary.variations : [];
  const quotations: ProjectQuotation[] = Array.isArray(summary.quotations) ? summary.quotations : [];
  const invoicesBills: ProjectInvoiceBill[] = Array.isArray(summary.invoices_bills)
    ? summary.invoices_bills
    : Array.isArray(summary.bills)
      ? summary.bills
      : [];

  // Revenue composition
  const baseRevenueLines: ProfitRevenueLine[] = [];
  const draftRevenueLines: ProjectQuotation[] = [];
  for (const q of quotations) {
    if (q.direction !== "client_quote") continue;
    if (q.status === "accepted" || q.status === "sent") {
      baseRevenueLines.push({
        id: q.id,
        kind: "base_contract",
        title: q.title,
        status: q.status,
        costCode: q.cost_code || undefined,
        amountMinor: num(q.amount_minor),
      });
    } else if (q.status === "draft") {
      draftRevenueLines.push(q);
    }
  }

  const approvedVariations = variations.filter((v) => v.status === "approved");
  const pendingVariations = variations.filter((v) => v.status === "pending");

  const approvedVariationRevLines: ProfitRevenueLine[] = approvedVariations
    .filter((v) => num(v.revenue_delta_minor) !== 0)
    .map((v) => ({
      id: v.id,
      kind: "approved_variation",
      title: v.title,
      status: v.status,
      costCode: v.cost_code || undefined,
      amountMinor: num(v.revenue_delta_minor),
    }));

  const pendingVariationRevLines: ProfitRevenueLine[] = pendingVariations.map((v) => ({
    id: v.id,
    kind: "pending_variation",
    title: v.title,
    status: v.status,
    costCode: v.cost_code || undefined,
    amountMinor: num(v.revenue_delta_minor),
  }));

  const baseFromQuotes = baseRevenueLines.reduce((acc, r) => acc + r.amountMinor, 0);
  const approvedVariationRevMinor = approvedVariations.reduce(
    (acc, v) => acc + num(v.revenue_delta_minor),
    0,
  );
  const pendingVariationRevMinor = pendingVariations.reduce(
    (acc, v) => acc + num(v.revenue_delta_minor),
    0,
  );

  // Respect explicit contract KPI if client quotes are absent (e.g. partial summary fixtures)
  const kpiContract = kpis.contract_minor ?? kpis.contract_value_minor;
  const baseContractMinor =
    baseRevenueLines.length > 0
      ? baseFromQuotes
      : Math.max(0, num(kpiContract) - approvedVariationRevMinor);

  const projectedRevenueMinor =
    baseContractMinor +
    approvedVariationRevMinor +
    (options.includePendingVariations ? pendingVariationRevMinor : 0);

  // Roll up commitments and actual spend per cost code when line items omit them
  const committedByCode = new Map<string, number>();
  const actualByCode = new Map<string, number>();
  const knownCodes = new Set(budgetLines.map((b) => b.code));
  let unallocatedCommitted = 0;
  let unallocatedActual = 0;

  for (const q of quotations) {
    if (q.direction !== "vendor_quote" || q.status !== "awarded") continue;
    const amt = num(q.amount_minor);
    if (q.cost_code && knownCodes.has(q.cost_code)) {
      committedByCode.set(q.cost_code, (committedByCode.get(q.cost_code) ?? 0) + amt);
    } else {
      unallocatedCommitted += amt;
    }
  }

  let billedFromRows = 0;
  let draftedInvoiceMinor = 0;
  let issuedInvoiceMinor = 0;
  let collectedFromRows = 0;
  let billsApprovedMinor = 0;
  let paidFromRows = 0;

  for (const b of invoicesBills) {
    const amt = num(b.amount_minor);
    if (b.direction === "client_invoice") {
      if (b.status !== "scheduled" && b.status !== "ready_to_draft") {
        billedFromRows += amt;
      }
      if (b.status === "drafted" || b.status === "draft_in_accounting") {
        draftedInvoiceMinor += amt;
      } else if (b.status === "issued") {
        issuedInvoiceMinor += amt;
      } else if (b.status === "paid") {
        collectedFromRows += amt;
      }
      continue;
    }
    if (b.direction !== "vendor_bill") continue;
    if (b.status === "paid") paidFromRows += amt;
    if (b.status !== "approved_posted" && b.status !== "paid" && b.status !== "approved") {
      continue;
    }
    billsApprovedMinor += amt;
    if (b.cost_code && knownCodes.has(b.cost_code)) {
      actualByCode.set(b.cost_code, (actualByCode.get(b.cost_code) ?? 0) + amt);
    } else {
      unallocatedActual += amt;
    }
  }

  // Detect hosted (base budget_minor + VO delta) vs native (budget_minor already includes approved VO)
  const approvedVarCostByCode = sumByCode(approvedVariations, "approved");
  const pendingVarCostByCode = sumByCode(pendingVariations, "pending");
  const approvedVarCostTotal = approvedVariations.reduce(
    (acc, v) => acc + num(v.cost_delta_minor),
    0,
  );
  const rawBudgetSum = budgetLines.reduce((acc, b) => acc + num(b.budget_minor), 0);
  const hasExplicitRevisedField = budgetLines.some(
    (b) =>
      typeof b.revised_budget_minor === "number" ||
      typeof b.approved_variation_cost_minor === "number",
  );
  const kpiBudget = num(kpis.budget_minor, rawBudgetSum);
  const hostedAddsVoToBudget =
    !hasExplicitRevisedField &&
    approvedVarCostTotal !== 0 &&
    Math.abs(kpiBudget - (rawBudgetSum + approvedVarCostTotal)) <
      Math.abs(kpiBudget - rawBudgetSum);

  const costLines: ProfitCostLine[] = budgetLines.map((b) => {
    const rawBudget = num(b.budget_minor);
    const codeApprovedVo =
      typeof b.approved_variation_cost_minor === "number"
        ? b.approved_variation_cost_minor
        : (approvedVarCostByCode.get(b.code) ?? 0);

    let originalBudgetMinor = rawBudget;
    let baseRevisedMinor = rawBudget;
    if (typeof b.revised_budget_minor === "number") {
      baseRevisedMinor = b.revised_budget_minor;
      originalBudgetMinor = baseRevisedMinor - codeApprovedVo;
    } else if (hostedAddsVoToBudget) {
      originalBudgetMinor = rawBudget;
      baseRevisedMinor = rawBudget + codeApprovedVo;
    } else if (codeApprovedVo !== 0) {
      originalBudgetMinor = rawBudget - codeApprovedVo;
      baseRevisedMinor = rawBudget;
    }

    const pendingVarCostMinor = pendingVarCostByCode.get(b.code) ?? 0;
    const revisedBudgetMinor =
      baseRevisedMinor + (options.includePendingVariations ? pendingVarCostMinor : 0);
    const committedMinor =
      typeof b.committed_minor === "number" ? b.committed_minor : (committedByCode.get(b.code) ?? 0);
    const actualMinor =
      typeof b.actual_minor === "number" ? b.actual_minor : (actualByCode.get(b.code) ?? 0);

    const forecastCostMinor =
      !options.includePendingVariations && typeof b.forecast_cost_minor === "number"
        ? b.forecast_cost_minor
        : Math.max(revisedBudgetMinor, committedMinor, actualMinor);
    const etcMinor = Math.max(0, forecastCostMinor - actualMinor);
    const varianceMinor = revisedBudgetMinor - forecastCostMinor;

    return {
      id: b.id || b.code,
      code: b.code,
      category: b.category,
      vendorName: b.vendor_name || "",
      isUnallocated: false,
      storedBudgetMinor: rawBudget,
      addsVoExternally: hostedAddsVoToBudget || typeof b.revised_budget_minor === "number",
      originalBudgetMinor,
      approvedVarCostMinor: codeApprovedVo,
      pendingVarCostMinor,
      revisedBudgetMinor,
      committedMinor,
      actualMinor,
      etcMinor,
      forecastCostMinor,
      varianceMinor,
    };
  });

  // Unallocated costs (variations, awarded quotes, or approved bills with no matching budget code)
  let unallocatedApprovedVar = 0;
  for (const v of approvedVariations) {
    if (!v.cost_code || !knownCodes.has(v.cost_code)) {
      unallocatedApprovedVar += num(v.cost_delta_minor);
    }
  }
  let unallocatedPendingVar = 0;
  for (const v of pendingVariations) {
    if (!v.cost_code || !knownCodes.has(v.cost_code)) {
      unallocatedPendingVar += num(v.cost_delta_minor);
    }
  }
  const unallocatedRevisedBudget =
    unallocatedApprovedVar + (options.includePendingVariations ? unallocatedPendingVar : 0);

  if (
    unallocatedRevisedBudget !== 0 ||
    unallocatedCommitted > 0 ||
    unallocatedActual > 0
  ) {
    const forecastCostMinor = Math.max(
      unallocatedRevisedBudget,
      unallocatedCommitted,
      unallocatedActual,
    );
    costLines.push({
      id: "__unallocated__",
      code: "UNALLOC",
      category: "Unallocated costs",
      vendorName: "",
      isUnallocated: true,
      storedBudgetMinor: 0,
      addsVoExternally: false,
      originalBudgetMinor: 0,
      approvedVarCostMinor: unallocatedApprovedVar,
      pendingVarCostMinor: unallocatedPendingVar,
      revisedBudgetMinor: unallocatedRevisedBudget,
      committedMinor: unallocatedCommitted,
      actualMinor: unallocatedActual,
      etcMinor: Math.max(0, forecastCostMinor - unallocatedActual),
      forecastCostMinor,
      varianceMinor: unallocatedRevisedBudget - forecastCostMinor,
    });
  }

  const totalOriginalBudgetMinor = costLines.reduce((acc, c) => acc + c.originalBudgetMinor, 0);
  const totalRevisedBudgetMinor = costLines.reduce((acc, c) => acc + c.revisedBudgetMinor, 0);
  const totalCommittedMinor =
    costLines.length > 0
      ? costLines.reduce((acc, c) => acc + c.committedMinor, 0)
      : num(kpis.committed_minor);
  const totalActualMinor =
    costLines.length > 0
      ? costLines.reduce((acc, c) => acc + c.actualMinor, 0)
      : num(kpis.actual_minor ?? kpis.actual_spend_minor);
  const totalForecastCostMinor =
    costLines.length > 0
      ? costLines.reduce((acc, c) => acc + c.forecastCostMinor, 0)
      : Math.max(totalRevisedBudgetMinor, totalCommittedMinor, totalActualMinor);
  const totalEtcMinor = Math.max(0, totalForecastCostMinor - totalActualMinor);
  const totalVarianceMinor = totalRevisedBudgetMinor - totalForecastCostMinor;

  const originalProfitMinor = baseContractMinor - totalOriginalBudgetMinor;
  const originalMarginPct = roundPct(originalProfitMinor, baseContractMinor);
  const estimatedProfitMinor = projectedRevenueMinor - totalForecastCostMinor;
  const estimatedMarginPct = roundPct(estimatedProfitMinor, projectedRevenueMinor);
  const estimatedMarkupPct = roundPct(estimatedProfitMinor, totalForecastCostMinor);
  const marginDriftPts = Math.round((estimatedMarginPct - originalMarginPct) * 10) / 10;

  const billedMinor = invoicesBills.length > 0 ? billedFromRows : num(kpis.billed_minor);
  const collectedMinor =
    typeof kpis.collected_minor === "number" ? kpis.collected_minor : collectedFromRows;
  const paidOutMinor = typeof kpis.paid_minor === "number" ? kpis.paid_minor : paidFromRows;
  const actualToDateProfitMinor = billedMinor - totalActualMinor;

  const receivableMinor = Math.max(0, billedMinor - collectedMinor);
  const unbilledMinor = Math.max(0, projectedRevenueMinor - billedMinor);
  const effectiveBillsApproved = Math.max(billsApprovedMinor, totalActualMinor);
  const payableMinor = Math.max(0, effectiveBillsApproved - paidOutMinor);
  const netCashMinor = collectedMinor - paidOutMinor;

  const costProgressPct =
    totalForecastCostMinor > 0
      ? Math.min(100, Math.round((totalActualMinor / totalForecastCostMinor) * 1000) / 10)
      : 0;
  const earnedRevenueMinor = Math.round((costProgressPct / 100) * projectedRevenueMinor);
  const wipDeltaMinor = earnedRevenueMinor - billedMinor;

  return {
    currency,
    includePendingVariations: options.includePendingVariations,
    pendingVariationsCount: pendingVariations.length,
    baseRevenueLines,
    draftRevenueLines,
    approvedVariationRevLines,
    pendingVariationRevLines,
    baseContractMinor,
    approvedVariationRevMinor,
    pendingVariationRevMinor,
    projectedRevenueMinor,
    costLines,
    totalOriginalBudgetMinor,
    totalRevisedBudgetMinor,
    totalCommittedMinor,
    totalActualMinor,
    totalEtcMinor,
    totalForecastCostMinor,
    totalVarianceMinor,
    originalProfitMinor,
    originalMarginPct,
    estimatedProfitMinor,
    estimatedMarginPct,
    estimatedMarkupPct,
    marginDriftPts,
    actualToDateProfitMinor,
    billedMinor,
    draftedInvoiceMinor,
    issuedInvoiceMinor,
    collectedMinor,
    receivableMinor,
    unbilledMinor,
    billsApprovedMinor: effectiveBillsApproved,
    paidOutMinor,
    payableMinor,
    netCashMinor,
    costProgressPct,
    earnedRevenueMinor,
    wipDeltaMinor,
  };
}

/** Suggest the next numbered cost code from existing codes (e.g. `01-MEP`, `02-JOINERY` -> `03-LABOR`). */
export function suggestNextCostCode(existingCodes: string[], suffix: string): string {
  let maxPrefix = 0;
  for (const code of existingCodes) {
    const match = /^(\d+)/.exec(code.trim());
    if (match) {
      const n = Number.parseInt(match[1], 10);
      if (Number.isFinite(n) && n > maxPrefix) maxPrefix = n;
    }
  }
  const nextNum = String(maxPrefix + 1).padStart(2, "0");
  const cleanSuffix = suffix
    .trim()
    .toUpperCase()
    .replace(/[^A-Z0-9]+/g, "-")
    .replace(/^-|-$/g, "");
  return cleanSuffix ? `${nextNum}-${cleanSuffix}` : nextNum;
}

function csvCell(value: string | number): string {
  const s = String(value);
  if (/[",\n\r]/.test(s)) {
    return `"${s.replaceAll('"', '""')}"`;
  }
  return s;
}

function minorToMajorStr(minor: number): string {
  return (minor / 100).toFixed(2);
}

/** Serialize the Project Profit Statement into RFC-4180 CSV. */
export function profitStatementToCsv(
  statement: ProfitStatementData,
  meta: { project: string; projectTitle?: string; client?: string; currency: string },
): string {
  const rows: (string | number)[][] = [];
  rows.push(["Project Profit & Loss Statement", meta.projectTitle || meta.project]);
  if (meta.client) rows.push(["Client", meta.client]);
  rows.push(["Currency", meta.currency]);
  rows.push([
    "Pending Variations Included",
    statement.includePendingVariations ? "Yes" : "No",
  ]);
  rows.push([]);
  rows.push([
    "Section",
    "Code",
    "Line Item",
    "Status / Vendor",
    "Budget / Contract",
    "Committed",
    "Actual",
    "Forecast (EAC)",
    "Variance",
  ]);

  for (const r of statement.baseRevenueLines) {
    rows.push([
      "Revenue",
      r.costCode ?? "",
      r.title,
      r.status,
      minorToMajorStr(r.amountMinor),
      "",
      "",
      minorToMajorStr(r.amountMinor),
      minorToMajorStr(0),
    ]);
  }
  for (const r of statement.approvedVariationRevLines) {
    rows.push([
      "Revenue",
      r.costCode ?? "",
      `VO: ${r.title}`,
      "approved",
      minorToMajorStr(r.amountMinor),
      "",
      "",
      minorToMajorStr(r.amountMinor),
      minorToMajorStr(0),
    ]);
  }
  if (statement.includePendingVariations) {
    for (const r of statement.pendingVariationRevLines) {
      rows.push([
        "Revenue",
        r.costCode ?? "",
        `VO (Pending): ${r.title}`,
        "pending",
        minorToMajorStr(r.amountMinor),
        "",
        "",
        minorToMajorStr(r.amountMinor),
        minorToMajorStr(0),
      ]);
    }
  }
  rows.push([
    "Revenue Subtotal",
    "",
    "Total Projected Revenue",
    "",
    minorToMajorStr(statement.projectedRevenueMinor),
    "",
    minorToMajorStr(statement.billedMinor),
    minorToMajorStr(statement.projectedRevenueMinor),
    minorToMajorStr(0),
  ]);

  for (const c of statement.costLines) {
    rows.push([
      "Direct Cost",
      c.code,
      c.category,
      c.vendorName,
      minorToMajorStr(c.revisedBudgetMinor),
      minorToMajorStr(c.committedMinor),
      minorToMajorStr(c.actualMinor),
      minorToMajorStr(c.forecastCostMinor),
      minorToMajorStr(c.varianceMinor),
    ]);
  }
  rows.push([
    "Direct Cost Subtotal",
    "",
    "Total Forecast Cost (EAC)",
    "",
    minorToMajorStr(statement.totalRevisedBudgetMinor),
    minorToMajorStr(statement.totalCommittedMinor),
    minorToMajorStr(statement.totalActualMinor),
    minorToMajorStr(statement.totalForecastCostMinor),
    minorToMajorStr(statement.totalVarianceMinor),
  ]);

  rows.push([]);
  rows.push([
    "Profit Summary",
    "",
    "Estimated Gross Profit",
    `${statement.estimatedMarginPct.toFixed(1)}% margin`,
    minorToMajorStr(statement.projectedRevenueMinor - statement.totalRevisedBudgetMinor),
    "",
    minorToMajorStr(statement.actualToDateProfitMinor),
    minorToMajorStr(statement.estimatedProfitMinor),
    minorToMajorStr(statement.totalVarianceMinor),
  ]);
  rows.push([
    "Cash Flow",
    "",
    "Net Cash Position (Collected - Paid)",
    "",
    "",
    "",
    minorToMajorStr(statement.collectedMinor),
    minorToMajorStr(statement.netCashMinor),
    minorToMajorStr(statement.wipDeltaMinor),
  ]);

  return rows.map((line) => line.map(csvCell).join(",")).join("\n");
}
