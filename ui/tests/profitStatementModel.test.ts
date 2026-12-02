import {
  buildProfitStatement,
  profitStatementToCsv,
  suggestNextCostCode,
} from "../src/features/projects/profitStatementModel";
import type { ProjectFinancialsSummary } from "../src/lib/types";

function equal(actual: unknown, expected: unknown, what: string): void {
  const a = JSON.stringify(actual);
  const e = JSON.stringify(expected);
  if (a !== e) throw new Error(`${what}: expected ${e}, got ${a}`);
}

function assert(cond: boolean, what: string): void {
  if (!cond) throw new Error(`assertion failed: ${what}`);
}

// 1. Per-code EAC catches 01-MEP overrun even when 02-JOINERY is uncommitted
const overrunSummary: ProjectFinancialsSummary = {
  project: "k11-fitout",
  currency: "HK$",
  kpis: {
    contract_minor: 1_000_000,
    budget_minor: 850_000,
    committed_minor: 600_000,
    actual_minor: 200_000,
    billed_minor: 300_000,
    forecast_margin_pct: 15,
    pending_variations: 0,
    pending_bills: 0,
  },
  budget_lines: [
    {
      id: "01-MEP",
      code: "01-MEP",
      category: "MEP Fitout",
      vendor_name: "Pacific MEP",
      currency: "HK$",
      budget_minor: 500_000,
      committed_minor: 600_000,
      actual_minor: 200_000,
    },
    {
      id: "02-JOINERY",
      code: "02-JOINERY",
      category: "Joinery",
      vendor_name: "",
      currency: "HK$",
      budget_minor: 350_000,
      committed_minor: 0,
      actual_minor: 0,
    },
  ],
  variations: [],
  quotations: [
    {
      id: "qt_base",
      direction: "client_quote",
      title: "Base Contract",
      vendor_name: "",
      trade: "",
      cost_code: "",
      template_name: "",
      amount_minor: 1_000_000,
      status: "accepted",
      note: "",
    },
  ],
  invoices_bills: [],
  vendors: [],
  share_links: [],
};

const s1 = buildProfitStatement(overrunSummary, { includePendingVariations: false });
equal(s1.totalForecastCostMinor, 950_000, "per-code EAC adds 01-MEP 600k + 02-JOINERY 350k");
equal(s1.estimatedProfitMinor, 50_000, "estimated profit drops by 100k overrun");
equal(s1.estimatedMarginPct, 5, "margin pct becomes 5.0%");
equal(s1.totalVarianceMinor, -100_000, "negative variance highlights 100k overrun");

// 2. Hosted explicit variation fields vs native single-field budget never double-counts
const hostedWithVo: ProjectFinancialsSummary = {
  ...overrunSummary,
  kpis: {
    ...overrunSummary.kpis,
    contract_minor: 1_100_000,
    budget_minor: 900_000, // base 850k + approved VO 50k
    pending_variations: 1,
  },
  budget_lines: [
    {
      id: "01-MEP",
      code: "01-MEP",
      category: "MEP Fitout",
      vendor_name: "Pacific MEP",
      currency: "HK$",
      budget_minor: 500_000, // hosted stores base budget
      approved_variation_cost_minor: 50_000,
      revised_budget_minor: 550_000,
      committed_minor: 450_000,
      actual_minor: 150_000,
      forecast_cost_minor: 550_000,
    },
    {
      id: "02-JOINERY",
      code: "02-JOINERY",
      category: "Joinery",
      vendor_name: "",
      currency: "HK$",
      budget_minor: 350_000,
      approved_variation_cost_minor: 0,
      revised_budget_minor: 350_000,
      committed_minor: 0,
      actual_minor: 0,
      forecast_cost_minor: 350_000,
    },
  ],
  variations: [
    {
      id: "v1",
      title: "VO-01 Client upgrade",
      cost_code: "01-MEP",
      revenue_delta_minor: 100_000,
      cost_delta_minor: 50_000,
      status: "approved",
    },
    {
      id: "v2",
      title: "VO-02 Pending marble",
      cost_code: "02-JOINERY",
      revenue_delta_minor: 200_000,
      cost_delta_minor: 80_000,
      status: "pending",
    },
  ],
};

const hostedBase = buildProfitStatement(hostedWithVo, { includePendingVariations: false });
equal(hostedBase.projectedRevenueMinor, 1_100_000, "hosted base projected revenue");
equal(hostedBase.totalRevisedBudgetMinor, 900_000, "hosted adds approved VO cost once");
equal(hostedBase.costLines[0]?.originalBudgetMinor, 500_000, "hosted original budget preserved");
equal(hostedBase.costLines[0]?.revisedBudgetMinor, 550_000, "hosted line revised budget = 550k");
equal(hostedBase.costLines[0]?.addsVoExternally, true, "hosted line flags external VO delta");

const nativeWithVo: ProjectFinancialsSummary = {
  ...hostedWithVo,
  budget_lines: [
    {
      id: "01-MEP",
      code: "01-MEP",
      category: "MEP Fitout",
      vendor_name: "Pacific MEP",
      currency: "HK$",
      budget_minor: 550_000, // native already mutated budget_minor without explicit revised field
      committed_minor: 450_000,
      actual_minor: 150_000,
    },
    {
      id: "02-JOINERY",
      code: "02-JOINERY",
      category: "Joinery",
      vendor_name: "",
      currency: "HK$",
      budget_minor: 350_000,
      committed_minor: 0,
      actual_minor: 0,
    },
  ],
};
const nativeBase = buildProfitStatement(nativeWithVo, { includePendingVariations: false });
equal(nativeBase.totalRevisedBudgetMinor, 900_000, "native uses budget_minor without double-counting");
equal(nativeBase.costLines[0]?.addsVoExternally, false, "native line stores revised budget directly");

// 3. Pending variations toggle updates projected revenue, cost, profit, and margin
const withPending = buildProfitStatement(hostedWithVo, { includePendingVariations: true });
equal(withPending.projectedRevenueMinor, 1_300_000, "pending VO adds +200k revenue");
equal(withPending.totalRevisedBudgetMinor, 980_000, "pending VO adds +80k cost");
equal(withPending.totalForecastCostMinor, 980_000, "pending VO updates forecast cost");
equal(withPending.estimatedProfitMinor, 320_000, "pending VO updates profit");

// 4. Unallocated spend appears cleanly and reconciles totals
const unallocSummary: ProjectFinancialsSummary = {
  ...overrunSummary,
  invoices_bills: [
    {
      id: "inv_1",
      direction: "client_invoice",
      title: "Deposit",
      vendor_name: "",
      cost_code: "",
      amount_minor: 400_000,
      due_date: "",
      status: "paid",
      po_match: false,
      verified_match: false,
      flag_note: "",
    },
    {
      id: "bill_misc",
      direction: "vendor_bill",
      title: "Courier & site hoarding",
      vendor_name: "Misc Co",
      cost_code: "",
      amount_minor: 50_000,
      due_date: "",
      status: "paid",
      po_match: true,
      verified_match: true,
      flag_note: "",
    },
  ],
};
const sUnalloc = buildProfitStatement(unallocSummary, { includePendingVariations: false });
const unallocRow = sUnalloc.costLines.find((c) => c.isUnallocated);
assert(Boolean(unallocRow), "unallocated cost row exists");
equal(unallocRow?.actualMinor, 50_000, "unallocated actual captured");
equal(sUnalloc.totalActualMinor, 250_000, "total actual reconciles allocated + unallocated");
equal(sUnalloc.netCashMinor, 350_000, "net cash = 400k collected - 50k paid");

// 5. suggestNextCostCode and profitStatementToCsv
equal(
  suggestNextCostCode(["01-MEP", "02-JOINERY", "03-PRELIM"], "labor"),
  "04-LABOR",
  "suggests 04-LABOR",
);
equal(suggestNextCostCode([], "cost"), "01-COST", "suggests 01-COST when empty");

const csv = profitStatementToCsv(sUnalloc, {
  project: "k11-fitout",
  projectTitle: 'K11, Flagship "Fitout"',
  client: "K11 Retail",
  currency: "HK$",
});
assert(csv.includes('"K11, Flagship ""Fitout"""'), "CSV escapes commas and quotes");
assert(csv.includes("Total Projected Revenue"), "CSV has revenue subtotal");
assert(csv.includes("Total Forecast Cost (EAC)"), "CSV has cost subtotal");
assert(csv.includes("Estimated Gross Profit"), "CSV has gross profit row");

console.log("profitStatementModel.test.ts ok");
