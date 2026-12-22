import { useLocale } from "../../lib/locale";
import { fmtDelta, fmtMoney, type ProfitStatementData } from "./profitStatementModel";

export function profitTone(value: number): string {
  if (value > 0) return "text-ok";
  if (value < 0) return "text-fail";
  return "text-ink-200";
}

export function varianceTone(varianceMinor: number): string {
  if (varianceMinor < 0) return "text-fail";
  if (varianceMinor > 0) return "text-ok";
  return "text-ink-400";
}

export function ProfitSummaryTiles({
  statement,
  currency,
  includePending,
}: {
  statement: ProfitStatementData;
  currency: string;
  includePending: boolean;
}) {
  const { t } = useLocale();

  return (
    <div className="fin-statement-summary-grid">
      <div className="fin-statement-tile">
        <div className="text-micro text-ink-500">{t("Projected Revenue")}</div>
        <div className="mt-1 text-cardtitle font-semibold text-ink-100 num">
          {fmtMoney(statement.projectedRevenueMinor, currency)}
        </div>
        <div className="mt-1 text-micro text-ink-400 num">
          {t("Base")} {fmtMoney(statement.baseContractMinor, currency)}
          {statement.approvedVariationRevMinor !== 0 &&
            ` · ${t("VOs")} ${fmtDelta(statement.approvedVariationRevMinor, currency)}`}
          {includePending &&
            statement.pendingVariationRevMinor !== 0 &&
            ` · ${t("Pending")} ${fmtDelta(statement.pendingVariationRevMinor, currency)}`}
        </div>
      </div>

      <div className="fin-statement-tile">
        <div className="text-micro text-ink-500">{t("Forecast Cost (EAC)")}</div>
        <div className="mt-1 text-cardtitle font-semibold text-ink-100 num">
          {fmtMoney(statement.totalForecastCostMinor, currency)}
        </div>
        <div className="mt-1 text-micro text-ink-400 num">
          {t("Budget")} {fmtMoney(statement.totalRevisedBudgetMinor, currency)} · {t("Actual")}{" "}
          {fmtMoney(statement.totalActualMinor, currency)}
        </div>
      </div>

      <div className="fin-statement-tile">
        <div className="text-micro text-ink-500">{t("Estimated Gross Profit")}</div>
        <div
          className={`mt-1 text-cardtitle font-semibold num ${profitTone(statement.estimatedProfitMinor)}`}
        >
          {fmtMoney(statement.estimatedProfitMinor, currency)}
        </div>
        <div className="mt-1 text-micro text-ink-400 num">
          {statement.estimatedMarginPct.toFixed(1)}% {t("margin")} ·{" "}
          {statement.estimatedMarkupPct.toFixed(1)}% {t("markup")}
          {statement.marginDriftPts !== 0 &&
            ` (${statement.marginDriftPts > 0 ? "+" : ""}${statement.marginDriftPts.toFixed(1)} pts)`}
        </div>
      </div>
    </div>
  );
}

export function ProfitCashWipCard({
  statement,
  currency,
}: {
  statement: ProfitStatementData;
  currency: string;
}) {
  const { t } = useLocale();

  const wipLabel =
    statement.wipDeltaMinor > 0
      ? t("Under-billed")
      : statement.wipDeltaMinor < 0
        ? t("Over-billed")
        : t("Balanced");

  return (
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
            {fmtMoney(statement.billedMinor, currency)}
          </div>
          <div className="mt-1 text-micro text-ink-400 num">
            {t("Collected")} {fmtMoney(statement.collectedMinor, currency)} · {t("Unbilled")}{" "}
            {fmtMoney(statement.unbilledMinor, currency)}
          </div>
        </div>

        <div className="fin-statement-tile">
          <div className="text-micro text-ink-500">{t("Payables & Paid")}</div>
          <div className="mt-1 text-label font-semibold text-ink-100 num">
            {fmtMoney(statement.billsApprovedMinor, currency)}
          </div>
          <div className="mt-1 text-micro text-ink-400 num">
            {t("Paid")} {fmtMoney(statement.paidOutMinor, currency)} · {t("Unpaid")}{" "}
            {fmtMoney(statement.payableMinor, currency)}
          </div>
        </div>

        <div className="fin-statement-tile">
          <div className="text-micro text-ink-500">{t("Net Cash Position")}</div>
          <div
            className={`mt-1 text-label font-semibold num ${
              statement.netCashMinor >= 0 ? "text-ok" : "text-warn"
            }`}
          >
            {fmtDelta(statement.netCashMinor, currency)}
          </div>
          <div className="mt-1 text-micro text-ink-400">
            {t("Collected minus paid out")}
          </div>
        </div>

        <div className="fin-statement-tile">
          <div className="text-micro text-ink-500">{t("WIP Position")}</div>
          <div className="mt-1 text-label font-semibold text-ink-100 num">
            {wipLabel}
            {statement.wipDeltaMinor !== 0 && ` ${fmtMoney(Math.abs(statement.wipDeltaMinor), currency)}`}
          </div>
          <div className="mt-1 text-micro text-ink-400 num">
            {t("Earned revenue")} {fmtMoney(statement.earnedRevenueMinor, currency)}
          </div>
        </div>
      </div>
    </div>
  );
}
