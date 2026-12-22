import Button from "../../ui/Button";
import {
  formatApproxHkdFromMinor,
  formatApproxHkdFromScaled,
  formatUsdFromMinor,
  formatUsdFromScaled,
  packCapacityLabel,
  planCapacityLabel,
  type HostedBillingAccount,
  type HostedBillingOffer,
  type HostedBillingOfferPlan,
  type HostedBillingUsageSummary,
} from "./accountDisplay";
import { BillingModal } from "./NativePlatformAccount";

export interface HostedPlansModalProps {
  account: HostedBillingAccount;
  offer: HostedBillingOffer | null;
  allPlans: HostedBillingOfferPlan[];
  interval: "month" | "year";
  onIntervalChange: (interval: "month" | "year") => void;
  subActive: boolean;
  isIapManaged: boolean;
  planProvider: "stripe" | "apple" | "google" | undefined;
  busyAction: string | null;
  actionError: string | null;
  numLocale: string;
  isZh: boolean;
  onRunAction: (actionId: string, path: string, body: unknown) => Promise<void>;
  onClose: () => void;
  t: (english: string) => string;
}

export function HostedPlansModal({
  account,
  offer,
  allPlans,
  interval,
  onIntervalChange,
  subActive,
  isIapManaged,
  planProvider,
  busyAction,
  actionError,
  numLocale,
  isZh,
  onRunAction,
  onClose,
  t,
}: HostedPlansModalProps) {
  const hasMonthly = allPlans.some((p) => p.period === "month");
  const hasYearly = allPlans.some((p) => p.period === "year");
  const showIntervalToggle = hasMonthly && hasYearly;
  const visiblePlans = showIntervalToggle ? allPlans.filter((p) => p.period === interval) : allPlans;

  return (
    <BillingModal
      title={t("Subscription plans")}
      sizeClass="billing-modal-plans"
      testId="billing-plans-modal"
      busy={busyAction !== null}
      closeLabel={t("Close")}
      headerControls={
        showIntervalToggle ? (
          <div className="billing-interval-toggle" role="group" aria-label={t("Billing interval")}>
            <button
              type="button"
              className="billing-interval-btn"
              aria-pressed={interval === "month"}
              onClick={() => onIntervalChange("month")}
            >
              {t("Monthly billing")}
            </button>
            <button
              type="button"
              className="billing-interval-btn"
              aria-pressed={interval === "year"}
              onClick={() => onIntervalChange("year")}
            >
              {t("Yearly billing")}
            </button>
          </div>
        ) : undefined
      }
      onClose={onClose}
    >
      {actionError && (
        <div className="account-notice" data-tone="fail" role="alert">
          <strong>{t("Billing action failed")}</strong>
          <p>{actionError}</p>
        </div>
      )}
      {isIapManaged && (
        <div className="account-notice" role="status">
          <strong>
            {planProvider === "apple" ? t("Managed via App Store") : t("Managed via Google Play")}
          </strong>
          <p>
            {planProvider === "apple"
              ? t("This workspace subscription is billed through the Apple App Store. Manage or cancel it in your Apple ID subscriptions.")
              : t("This workspace subscription is billed through Google Play. Manage or cancel it in Google Play subscriptions.")}
          </p>
        </div>
      )}
      <div className="billing-catalog-grid">
        {visiblePlans.map((plan) => {
          const currentPlan =
            subActive &&
            (account.plan?.planId ? account.plan.planId === plan.id : account.plan?.name === plan.label);
          const usd = formatUsdFromScaled(plan.amount, numLocale) ?? plan.amount;
          const hkd = isZh ? formatApproxHkdFromScaled(plan.amount) : null;
          const capacity = planCapacityLabel(allPlans, plan);
          const actionKey = `sub:${plan.id}`;
          return (
            <article
              key={plan.id}
              className="card billing-catalog-card"
              data-current={currentPlan || undefined}
              data-plan-id={plan.id}
            >
              <div>
                <div className="billing-plan-card-head">
                  <strong>{plan.label}</strong>
                  <span className="billing-multiplier-badge">{capacity}</span>
                </div>
                <div className="billing-price-row">
                  <span className="billing-price-usd">{usd}</span>
                  <span className="billing-price-period">
                    {plan.period === "year" ? t("/ yr") : t("/ mo")}
                  </span>
                  {hkd && <span className="billing-price-hkd">{hkd}</span>}
                </div>
                <p className="billing-included-credits">
                  {capacity} {t("monthly usage capacity")}
                </p>
              </div>
              <div>
                {currentPlan ? (
                  <Button full size="sm" disabled>
                    {t("Current plan")}
                  </Button>
                ) : subActive || isIapManaged ? (
                  <Button
                    full
                    size="sm"
                    disabled={isIapManaged || busyAction !== null}
                    loading={busyAction === "portal"}
                    onClick={() => void onRunAction("portal", "/api/account/billing/portal", {})}
                  >
                    {t("Manage subscription")}
                  </Button>
                ) : (
                  <Button
                    full
                    size="sm"
                    variant="primary"
                    disabled={offer?.checkout.available === false || busyAction !== null}
                    loading={busyAction === actionKey}
                    onClick={() => void onRunAction(actionKey, "/api/account/billing/subscribe", { planId: plan.id })}
                  >
                    {t("Choose plan")}
                  </Button>
                )}
              </div>
            </article>
          );
        })}
      </div>
      {isZh && (
        <p className="billing-disclosure">
          {t("Billed in USD via Stripe. HKD figures are approximate references only.")}
        </p>
      )}
    </BillingModal>
  );
}

export interface HostedExtraUsageModalProps {
  account: HostedBillingAccount;
  allPlans: HostedBillingOfferPlan[];
  summary: HostedBillingUsageSummary;
  isExtraPrimary: boolean;
  busyAction: string | null;
  actionError: string | null;
  numLocale: string;
  isZh: boolean;
  onRunAction: (actionId: string, path: string, body: unknown) => Promise<void>;
  onClose: () => void;
  t: (english: string) => string;
}

export function HostedExtraUsageModal({
  account,
  allPlans,
  summary,
  isExtraPrimary,
  busyAction,
  actionError,
  numLocale,
  isZh,
  onRunAction,
  onClose,
  t,
}: HostedExtraUsageModalProps) {
  return (
    <BillingModal
      title={t("Add extra usage")}
      sizeClass="billing-modal-extra"
      testId="billing-extra-modal"
      busy={busyAction !== null}
      closeLabel={t("Close")}
      onClose={onClose}
    >
      {actionError && (
        <div className="account-notice" data-tone="fail" role="alert">
          <strong>{t("Billing action failed")}</strong>
          <p>{actionError}</p>
        </div>
      )}
      <div className="billing-extra-reserve-box">
        <div className="billing-extra-reserve-row">
          <strong>{t("Current prepaid reserve")}</strong>
          <span
            className="billing-status-pill"
            data-tone={!summary.extra.hasReserve ? undefined : isExtraPrimary ? "info" : "ok"}
          >
            {!summary.extra.hasReserve
              ? t("Not added")
              : `${t("{pct}% remaining").replace("{pct}", String(summary.extra.poolRemainingPercent))} · ${isExtraPrimary ? t("Active") : t("Standby")}`}
          </span>
        </div>
        {summary.extra.hasReserve && (
          <div className="billing-usage-track" aria-hidden="true">
            <div
              className="billing-usage-fill"
              data-tone="info"
              style={{ width: `${summary.extra.poolRemainingPercent}%` }}
            />
          </div>
        )}
      </div>
      <div id="billing-packs" className="billing-catalog-grid">
        {account.packs.map((pack) => {
          const usd = formatUsdFromMinor(pack.chargeMinor, numLocale) ?? `${pack.chargeMinor}`;
          const hkd = isZh ? formatApproxHkdFromMinor(pack.chargeMinor) : null;
          const capacity = packCapacityLabel(account.packs, allPlans, pack);
          const actionKey = `pack:${pack.id}`;
          return (
            <article key={pack.id} className="card billing-catalog-card" data-pack-id={pack.id}>
              <div>
                <div className="billing-plan-card-head">
                  <strong>{pack.label}</strong>
                  <span className="billing-multiplier-badge">{capacity}</span>
                </div>
                <div className="billing-price-row">
                  <span className="billing-price-usd">{usd}</span>
                  {hkd && <span className="billing-price-hkd">{hkd}</span>}
                </div>
                <p className="billing-included-credits">
                  {t("{capacity} standard monthly capacity").replace("{capacity}", capacity)}
                </p>
              </div>
              <Button
                full
                size="sm"
                variant="primary"
                disabled={!pack.available || busyAction !== null}
                loading={busyAction === actionKey}
                onClick={() => void onRunAction(actionKey, "/api/account/billing/topup", { pack: pack.id })}
              >
                {pack.available ? t("Buy pack") : t("Unavailable")}
              </Button>
            </article>
          );
        })}
      </div>
      <ul className="billing-explainer-list">
        <li>{t("Monthly or trial allowance is always used first; extra usage activates automatically at 100%.")}</li>
        <li>{t("Prepaid · Never expires · No surprise overage bills")}</li>
      </ul>
      {isZh && (
        <p className="billing-disclosure">
          {t("Billed in USD via Stripe. HKD figures are approximate references only.")}
        </p>
      )}
    </BillingModal>
  );
}
