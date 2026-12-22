import { useId, type FormEvent } from "react";
import { useLocale } from "../../lib/locale";
import Button from "../../ui/Button";
import { fmtDelta, type ProfitCostLine } from "./profitStatementModel";

export const COST_PRESETS = [
  { id: "trade", label: "Direct trade", suffix: "TRADE", category: "" },
  { id: "labor", label: "Internal labor", suffix: "LABOR", category: "Internal Labor" },
  { id: "overhead", label: "Overhead", suffix: "OVERHEAD", category: "Project Overhead" },
  { id: "contingency", label: "Contingency", suffix: "CONTING", category: "Contingency" },
  { id: "fees", label: "Permits & fees", suffix: "FEES", category: "Permits & Fees" },
] as const;

export function ProfitRevenueAddRow({
  title,
  onTitleChange,
  amount,
  onAmountChange,
  acceptNow,
  onAcceptNowChange,
  busy,
  onSubmit,
  onCancel,
}: {
  title: string;
  onTitleChange: (value: string) => void;
  amount: string;
  onAmountChange: (value: string) => void;
  acceptNow: boolean;
  onAcceptNowChange: (value: boolean) => void;
  busy: boolean;
  onSubmit: (keepOpen: boolean) => void;
  onCancel: () => void;
}) {
  const { t } = useLocale();
  const revAcceptId = useId();

  return (
    <tr className="fin-no-print">
      <td colSpan={6}>
        <form
          noValidate
          onSubmit={(e) => {
            e.preventDefault();
            onSubmit(false);
          }}
          className="fin-form space-y-2.5"
        >
          <div className="grid gap-2 sm:grid-cols-3 items-end">
            <input
              className="field sm:col-span-2"
              placeholder={t("Revenue item (e.g. Base Contract, Design Fee, Phase 2)")}
              value={title}
              onChange={(e) => onTitleChange(e.target.value)}
              required
            />
            <input
              className="field"
              type="number"
              step="0.01"
              placeholder={t("Amount")}
              value={amount}
              onChange={(e) => onAmountChange(e.target.value)}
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
                checked={acceptNow}
                onChange={(e) => onAcceptNowChange(e.target.checked)}
              />
              {t("Include in contract (mark accepted)")}
            </label>
            <div className="flex flex-wrap items-center gap-2">
              <Button type="submit" size="sm" variant="primary" loading={busy}>
                {t("Save")}
              </Button>
              <Button
                type="button"
                size="sm"
                variant="ghost"
                disabled={busy}
                onClick={() => onSubmit(true)}
              >
                {t("Save & add another")}
              </Button>
              <Button type="button" size="sm" variant="ghost" onClick={onCancel}>
                {t("Cancel")}
              </Button>
            </div>
          </div>
        </form>
      </td>
    </tr>
  );
}

export function ProfitCostAddRow({
  code,
  onCodeChange,
  category,
  onCategoryChange,
  amount,
  onAmountChange,
  vendor,
  onVendorChange,
  busy,
  onApplyPreset,
  onSubmit,
  onCancel,
}: {
  code: string;
  onCodeChange: (value: string) => void;
  category: string;
  onCategoryChange: (value: string) => void;
  amount: string;
  onAmountChange: (value: string) => void;
  vendor: string;
  onVendorChange: (value: string) => void;
  busy: boolean;
  onApplyPreset: (suffix: string, category: string) => void;
  onSubmit: (keepOpen: boolean) => void;
  onCancel: () => void;
}) {
  const { t } = useLocale();

  return (
    <tr className="fin-no-print">
      <td colSpan={6}>
        <form
          noValidate
          onSubmit={(e) => {
            e.preventDefault();
            onSubmit(false);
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
                onClick={() => onApplyPreset(p.suffix, p.category)}
              >
                {t(p.label)}
              </button>
            ))}
          </div>
          <div className="grid gap-2 sm:grid-cols-4 items-end">
            <input
              className="field"
              placeholder={t("Code (e.g. 04-LABOR)")}
              value={code}
              onChange={(e) => onCodeChange(e.target.value)}
              required
            />
            <input
              className="field"
              placeholder={t("Line item description")}
              value={category}
              onChange={(e) => onCategoryChange(e.target.value)}
              required
            />
            <input
              className="field"
              type="number"
              step="0.01"
              placeholder={t("Estimated cost")}
              value={amount}
              onChange={(e) => onAmountChange(e.target.value)}
              required
            />
            <input
              className="field"
              placeholder={t("Vendor / owner (opt)")}
              value={vendor}
              onChange={(e) => onVendorChange(e.target.value)}
            />
          </div>
          <div className="flex flex-wrap items-center justify-end gap-2">
            <Button type="submit" size="sm" variant="primary" loading={busy}>
              {t("Save")}
            </Button>
            <Button
              type="button"
              size="sm"
              variant="ghost"
              disabled={busy}
              onClick={() => onSubmit(true)}
            >
              {t("Save & add another")}
            </Button>
            <Button type="button" size="sm" variant="ghost" onClick={onCancel}>
              {t("Cancel")}
            </Button>
          </div>
        </form>
      </td>
    </tr>
  );
}

export function ProfitCostEditRow({
  line,
  currency,
  category,
  onCategoryChange,
  amount,
  onAmountChange,
  vendor,
  onVendorChange,
  busy,
  onSubmit,
  onCancel,
}: {
  line: ProfitCostLine;
  currency: string;
  category: string;
  onCategoryChange: (value: string) => void;
  amount: string;
  onAmountChange: (value: string) => void;
  vendor: string;
  onVendorChange: (value: string) => void;
  busy: boolean;
  onSubmit: (e: FormEvent) => void;
  onCancel: () => void;
}) {
  const { t } = useLocale();

  return (
    <tr className="fin-no-print">
      <td colSpan={6}>
        <form noValidate onSubmit={onSubmit} className="fin-form space-y-2">
          <div className="flex flex-wrap items-center justify-between gap-2 text-micro text-ink-400">
            <span>
              {t("Editing")} <strong className="text-ink-200 num">{line.code}</strong>
            </span>
            {line.addsVoExternally && line.approvedVarCostMinor !== 0 && (
              <span className="num">
                {t("Base budget")} ({t("Approved VOs")} {fmtDelta(line.approvedVarCostMinor, currency)}{" "}
                {t("added automatically")})
              </span>
            )}
          </div>
          <div className="grid gap-2 sm:grid-cols-4 items-end">
            <input
              className="field sm:col-span-2"
              placeholder={t("Line item description")}
              value={category}
              onChange={(e) => onCategoryChange(e.target.value)}
              required
            />
            <input
              className="field"
              type="number"
              step="0.01"
              placeholder={t("Base budget amount")}
              value={amount}
              onChange={(e) => onAmountChange(e.target.value)}
              required
            />
            <input
              className="field"
              placeholder={t("Vendor / owner (opt)")}
              value={vendor}
              onChange={(e) => onVendorChange(e.target.value)}
            />
          </div>
          <div className="flex items-center justify-end gap-2">
            <Button type="submit" size="sm" variant="primary" loading={busy}>
              {t("Save")}
            </Button>
            <Button type="button" size="sm" variant="ghost" onClick={onCancel}>
              {t("Cancel")}
            </Button>
          </div>
        </form>
      </td>
    </tr>
  );
}
