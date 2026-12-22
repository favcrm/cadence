import Button from "../../ui/Button";
import type {
  HostedBillingAccount,
  HostedBillingOfferPlan,
  HostedBillingUsageSummary,
} from "./accountDisplay";

export interface HostedBillingSummaryCardsProps {
  account: HostedBillingAccount;
  summary: HostedBillingUsageSummary;
  allPlans: HostedBillingOfferPlan[];
  subActive: boolean;
  isExtraPrimary: boolean;
  openCheckoutUrl: string | null;
  onOpenModal: (kind: "plans" | "extra") => void;
  t: (english: string) => string;
}

export function HostedBillingSummaryCards({
  account,
  summary,
  allPlans,
  subActive,
  isExtraPrimary,
  openCheckoutUrl,
  onOpenModal,
  t,
}: HostedBillingSummaryCardsProps) {
  const planTitle =
    subActive && account.plan
      ? account.plan.name
      : account.trial?.status === "active"
        ? t("Free trial")
        : t("No active plan");
  const planUsedPct = summary.cycle
    ? summary.cycle.usedPercent
    : summary.mode === "depleted"
      ? 100
      : 0;
  const planRemPct = summary.cycle
    ? summary.cycle.remainingPercent
    : summary.mode === "depleted"
      ? 0
      : 100;
  const planFillTone =
    summary.mode === "depleted"
      ? "fail"
      : summary.mode === "overflow"
        ? "muted"
        : planUsedPct >= 80
          ? "warn"
          : "ok";
  const planBadge =
    account.plan?.status === "past_due"
      ? { label: t("Past due"), tone: "warn" as const }
      : summary.mode === "overflow"
        ? { label: t("100% used"), tone: undefined }
        : summary.mode === "depleted"
          ? { label: t("100% used"), tone: "fail" as const }
          : account.plan?.status === "active"
            ? { label: t("Active"), tone: "ok" as const }
            : account.trial?.status === "active"
              ? { label: t("Trial active"), tone: "info" as const }
              : summary.mode === "refill_only"
                ? { label: t("Pay-as-you-go"), tone: undefined }
                : { label: t("No active subscription"), tone: undefined };

  return (
    <section className="account-summary" aria-label={t("Account summary")}>
      <article className="card account-summary-card billing-hero-card" data-testid="billing-usage-summary">
        <div className="billing-card-head" data-testid="billing-plan-card">
          <div className="billing-hero-title-group">
            <div className="billing-head-left">
              <h2 className="billing-hero-heading">{planTitle}</h2>
              <span className="billing-status-pill" data-tone={planBadge.tone}>
                {planBadge.label}
              </span>
            </div>
            <p className="billing-hero-sub">
              {summary.mode === "trial"
                ? t("Included trial allowance · Upgrade anytime")
                : !subActive
                  ? t("No active monthly subscription")
                  : t("Included monthly allowance")}
            </p>
          </div>
          {allPlans.length > 0 && (
            <Button
              id="billing-open-plans"
              size="sm"
              variant={subActive || summary.mode === "trial" ? "primary" : "secondary"}
              onClick={() => onOpenModal("plans")}
            >
              {subActive ? t("Upgrade") : t("Choose plan")}
            </Button>
          )}
        </div>

        <div>
          <div className="billing-usage-row">
            <p className="account-balance" data-testid="billing-usage-percent">
              {planUsedPct}%
            </p>
            <span className="billing-usage-sub">{t("used")}</span>
            {summary.cycle?.resetsAt && (
              <span className="billing-usage-right">
                {summary.mode === "trial"
                  ? `${t("Trial ends")} ${new Date(summary.cycle.resetsAt).toLocaleDateString()}`
                  : t("Resets {date}").replace("{date}", new Date(summary.cycle.resetsAt).toLocaleDateString())}
              </span>
            )}
          </div>
          <div className="billing-usage-track" aria-hidden="true">
            <div className="billing-usage-fill" data-tone={planFillTone} style={{ width: `${planUsedPct}%` }} />
          </div>
        </div>

        <div className="billing-usage-meta">
          <span>{t("{pct}% remaining").replace("{pct}", String(planRemPct))}</span>
          {account.trial?.status === "active" ? (
            <span>
              {account.trial.tokensUsed.toLocaleString()} / {account.trial.tokenCap.toLocaleString()} {t("tokens")}
            </span>
          ) : (
            <span>{t("Cycle allowance")}</span>
          )}
        </div>

        {openCheckoutUrl && (
          <div className="billing-card-actions">
            <a className="btn btn-primary btn-sm" href={openCheckoutUrl}>
              {t("Resume checkout")}
            </a>
          </div>
        )}
      </article>

      <article className="card account-summary-card billing-hero-card" data-testid="billing-extra-card">
        <div className="billing-card-head">
          <div className="billing-hero-title-group">
            <div className="billing-head-left">
              <h2 className="billing-hero-heading">{t("Extra usage")}</h2>
              {isExtraPrimary ? (
                <span className="billing-status-pill" data-tone="info">{t("Active")}</span>
              ) : summary.extra.hasReserve ? (
                <span className="billing-status-pill" data-tone="ok">{t("Standby")}</span>
              ) : null}
            </div>
            <p className="billing-hero-sub">
              {isExtraPrimary
                ? t("Active overflow — drawing from prepaid reserve")
                : summary.extra.hasReserve
                  ? t("Applies automatically when monthly hits 100%")
                  : t("Optional prepaid buffer for overflow at 100%")}
            </p>
          </div>
          {account.packs.length > 0 && (
            <Button
              id="billing-open-extra"
              size="sm"
              variant={summary.mode === "depleted" ? "primary" : "secondary"}
              onClick={() => onOpenModal("extra")}
            >
              {t("Add extra usage")}
            </Button>
          )}
        </div>

        {!summary.extra.hasReserve ? (
          <p className="billing-empty-reserve">
            {t("No prepaid extra usage added. Add a pack so runs continue automatically if your monthly allowance reaches 100%.")}
          </p>
        ) : isExtraPrimary ? (
          <div>
            <div className="billing-usage-row">
              <p className="account-balance" data-testid="billing-extra-percent">
                {summary.extra.poolUsedPercent}%
              </p>
              <span className="billing-usage-sub">{t("of reserve used")}</span>
              <span className="billing-usage-right">
                {t("{pct}% remaining").replace("{pct}", String(summary.extra.poolRemainingPercent))}
              </span>
            </div>
            <div className="billing-usage-track" aria-hidden="true">
              <div
                className="billing-usage-fill"
                data-tone="info"
                style={{ width: `${summary.extra.poolUsedPercent}%` }}
              />
            </div>
          </div>
        ) : (
          <div data-testid="billing-extra-standby">
            <div className="billing-usage-row">
              <p className="account-balance" data-testid="billing-extra-percent">
                {summary.extra.poolRemainingPercent}%
              </p>
              <span className="billing-usage-sub">{t("left in reserve")}</span>
              <span className="billing-usage-right">
                {t("{pct}% used").replace("{pct}", String(summary.extra.poolUsedPercent))}
              </span>
            </div>
            <div className="billing-usage-track" aria-hidden="true">
              <div
                className="billing-usage-fill"
                data-tone="info"
                style={{ width: `${summary.extra.poolRemainingPercent}%` }}
              />
            </div>
          </div>
        )}

        <div className="billing-usage-meta">
          <span>{t("Prepaid · Never expires")}</span>
          <span>{t("No surprise overage bills")}</span>
        </div>
      </article>
    </section>
  );
}
