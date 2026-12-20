import {
  useCallback,
  useEffect,
  useRef,
  useState,
} from "react";
import Button from "../../ui/Button";
import { IconRefresh } from "../../ui/icons";
import { ScreenLoading } from "../../ui/ScreenLoading";
import { sessionHeaders } from "../../lib/sessionKey";
import { privateFetch, withPrivateOperation } from "../../lib/privateSession";
import {
  formatApproxHkdFromMinor,
  formatApproxHkdFromScaled,
  formatUsdFromMinor,
  formatUsdFromScaled,
  packCapacityLabel,
  parseCheckoutUrlResponse,
  parseHostedBilling,
  planCapacityLabel,
  readBillingReturnParams,
  resolveUsageSummary,
  safeStripeCheckoutUrl,
  type HostedBillingOfferPlan,
  type HostedBillingSnapshot,
  type HostedBillingUsageRow,
} from "./accountDisplay";
import "./account.css";
import { parseUpgradeSurface, trackUpgradeEvent, type UpgradeSurface } from "./upgradeTelemetry";
import { useLocale } from "../../lib/locale";
import { BillingModal, NativePlatformAccount } from "./NativePlatformAccount";
import { HostedUsageActivitySection } from "./HostedUsageActivitySection";

export default function PlatformAccount({
  hosted = false,
  onRedirect,
}: {
  hosted?: boolean;
  onRedirect?: (url: string) => void;
} = {}) {
  return hosted ? (
    <HostedBilling onRedirect={onRedirect} />
  ) : (
    <NativePlatformAccount />
  );
}

function HostedBilling({
  onRedirect,
}: {
  onRedirect?: (url: string) => void;
}) {
  const { locale, t } = useLocale();
  const [data, setData] = useState<HostedBillingSnapshot | null>(null);
  const [loading, setLoading] = useState(true);
  const [unsupported, setUnsupported] = useState(false);
  const [error, setError] = useState(false);
  const [actionError, setActionError] = useState<string | null>(null);
  const [busyAction, setBusyAction] = useState<string | null>(null);
  const [checkedAt, setCheckedAt] = useState<Date | null>(null);
  const [interval, setInterval] = useState<"month" | "year">("month");
  const [activeModal, setActiveModal] = useState<"plans" | "extra" | null>(null);
  const [returnBanner, setReturnBanner] = useState<{ kind: "subscription" | "topup"; status: "success" | "cancel" } | null>(null);
  const [logPage, setLogPage] = useState(1);
  const [extraUsageRows, setExtraUsageRows] = useState<HostedBillingUsageRow[]>([]);
  const [extraUsageCursor, setExtraUsageCursor] = useState<string | null | undefined>(undefined);
  const [loadingMoreUsage, setLoadingMoreUsage] = useState(false);

  const navigateExternal = useCallback((url: string) => {
    if (onRedirect) onRedirect(url);
    else window.location.assign(url);
  }, [onRedirect]);

  const refresh = useCallback(async (opts: { background?: boolean; signal?: AbortSignal } = {}) => {
    if (!opts.background) setLoading(true);
    setError(false);
    try {
      await withPrivateOperation(async (op) => {
        const response = await privateFetch("/api/account/billing", {
          headers: sessionHeaders(),
        }, op);
        op.assertCurrent();
        if (response.status === 404 || response.status === 501) {
          setUnsupported(true);
          return;
        }
        if (!response.ok) throw new Error("Billing request failed");
        const next: unknown = await response.json();
        op.assertCurrent();
        const parsed = parseHostedBilling(next);
        if (!parsed) throw new Error("Billing response malformed");
        setUnsupported(false);
        setData(parsed);
        setExtraUsageRows([]);
        setExtraUsageCursor(undefined);
        setLogPage(1);
        setCheckedAt(new Date());
      }, opts.signal);
    } catch (err) {
      if (err instanceof DOMException && err.name === "AbortError") return;
      setError(true);
    } finally {
      if (!opts.background) setLoading(false);
    }
  }, []);

  useEffect(() => {
    const abort = new AbortController();
    const returned = readBillingReturnParams(window.location.search);
    if (returned) {
      setReturnBanner(returned);
      const url = new URL(window.location.href);
      url.searchParams.delete("subscription");
      url.searchParams.delete("topup");
      const cleaned = `${url.pathname}${url.search}${url.hash}`;
      window.history.replaceState(null, "", cleaned);
    }
    void refresh({ signal: abort.signal });

    let timer: ReturnType<typeof setTimeout> | undefined;
    let remaining = returned?.status === "success" ? 5 : 0;
    const poll = () => {
      if (abort.signal.aborted || remaining <= 0) return;
      remaining -= 1;
      timer = setTimeout(() => {
        if (abort.signal.aborted) return;
        void refresh({ background: true, signal: abort.signal }).finally(() => {
          poll();
        });
      }, 2000);
    };
    if (remaining > 0) poll();

    return () => {
      abort.abort();
      if (timer !== undefined) clearTimeout(timer);
    };
  }, [refresh]);

  useEffect(() => {
    const period = data?.offer?.subscription.period;
    if (period === "month" || period === "year") {
      setInterval(period);
    }
  }, [data?.offer?.subscription.period]);

  const runAction = useCallback(async (actionId: string, path: string, body: unknown) => {
    setBusyAction(actionId);
    setActionError(null);
    try {
      await withPrivateOperation(async (op) => {
        const response = await privateFetch(
          path,
          {
            method: "POST",
            headers: {
              ...sessionHeaders(),
              "Content-Type": "application/json",
              "X-Cadence-Board": "1",
            },
            body: JSON.stringify(body),
          },
          op,
        );
        const payload: unknown = await response.json().catch(() => null);
        op.assertCurrent();
        if (!response.ok) {
          const msg =
            payload &&
            typeof payload === "object" &&
            "error" in payload &&
            payload.error &&
            typeof payload.error === "object" &&
            "message" in payload.error &&
            typeof payload.error.message === "string"
              ? payload.error.message
              : t("Unable to start Stripe checkout. Please try again.");
          setActionError(msg);
          return;
        }
        const safeUrl = parseCheckoutUrlResponse(payload);
        if (!safeUrl) {
          setActionError(t("Unable to open billing checkout because the redirect link was invalid."));
          return;
        }
        navigateExternal(safeUrl);
      });
    } catch {
      setActionError(t("Unable to start Stripe checkout. Please try again."));
    } finally {
      setBusyAction(null);
    }
  }, [navigateExternal, t]);

  const openModal = useCallback((kind: "plans" | "extra") => {
    setActionError(null);
    if (kind === "plans") {
      trackUpgradeEvent("upgrade_cta_clicked", "billing_page");
      trackUpgradeEvent("plans_modal_opened", "billing_page");
    }
    setActiveModal(kind);
  }, []);

  const closeModal = useCallback(() => {
    setActionError(null);
    setActiveModal(null);
  }, []);

  const wantOpenPlansRef = useRef(false);
  const pendingPlansSurfaceRef = useRef<UpgradeSurface>("billing_page");
  useEffect(() => {
    if (typeof window === "undefined") return;
    const url = new URL(window.location.href);
    const openParam = url.searchParams.get("open");
    const srcParam = url.searchParams.get("src");
    if (openParam !== "plans") return;
    const attributedSurface = parseUpgradeSurface(srcParam) ?? "billing_page";
    pendingPlansSurfaceRef.current = attributedSurface;
    if (attributedSurface === "email") {
      trackUpgradeEvent("upgrade_cta_clicked", "email");
    }
    wantOpenPlansRef.current = true;
    url.searchParams.delete("open");
    url.searchParams.delete("src");
    window.history.replaceState(null, "", `${url.pathname}${url.search}${url.hash}`);
  }, []);

  const account = data?.account ?? null;
  const offer = data?.offer ?? null;
  const workspaceLabel =
    locale === "zh-TW" && data?.workspace.nameZh?.trim()
      ? data.workspace.nameZh.trim()
      : data?.workspace.name ?? "";
  const isZh = locale === "zh-TW";
  const numLocale = isZh ? "zh-Hant-HK" : "en-US";
  const allPlans: HostedBillingOfferPlan[] =
    offer?.plans && offer.plans.length > 0
      ? offer.plans
      : offer?.plan
        ? [offer.plan]
        : [];
  const hasMonthly = allPlans.some((p) => p.period === "month");
  const hasYearly = allPlans.some((p) => p.period === "year");
  const showIntervalToggle = hasMonthly && hasYearly;
  const visiblePlans = showIntervalToggle ? allPlans.filter((p) => p.period === interval) : allPlans;
  const planProvider = account?.plan?.provider ?? offer?.subscription.provider;
  const isIapManaged = planProvider === "apple" || planProvider === "google";
  const subActive = account?.plan?.status === "active" || account?.plan?.status === "past_due";

  useEffect(() => {
    if (!wantOpenPlansRef.current || !data?.canManage || allPlans.length === 0 || isIapManaged) return;
    wantOpenPlansRef.current = false;
    trackUpgradeEvent("plans_modal_opened", pendingPlansSurfaceRef.current);
    setActionError(null);
    setActiveModal("plans");
  }, [allPlans.length, data?.canManage, isIapManaged]);
  const openCheckoutUrl =
    offer?.checkout.state === "open" ? safeStripeCheckoutUrl(offer.checkout.url) : null;
  const summary = account ? resolveUsageSummary(account, offer) : null;
  const isExtraPrimary = summary?.mode === "overflow" || summary?.mode === "refill_only";
  const dailyList = data?.usage.dailyUsage ?? [];

  const combinedLogRows = [
    ...(data?.usage.rows ?? []),
    ...extraUsageRows,
  ];
  const currentCursor =
    extraUsageCursor !== undefined ? extraUsageCursor : (data?.usage.cursor ?? null);

  const loadOlderUsagePage = useCallback(async () => {
    if (!currentCursor || loadingMoreUsage) return;
    setLoadingMoreUsage(true);
    try {
      await withPrivateOperation(async (op) => {
        const response = await privateFetch(
          `/api/account/billing?cursor=${encodeURIComponent(currentCursor)}`,
          { headers: sessionHeaders() },
          op,
        );
        op.assertCurrent();
        if (!response.ok) return;
        const payload: unknown = await response.json();
        op.assertCurrent();
        const parsed = parseHostedBilling(payload);
        if (!parsed) return;
        setExtraUsageRows((prev) => [...prev, ...parsed.usage.rows]);
        setExtraUsageCursor(parsed.usage.cursor);
        setLogPage((p) => p + 1);
      });
    } catch {
      /* keep existing loaded rows visible */
    } finally {
      setLoadingMoreUsage(false);
    }
  }, [currentCursor, loadingMoreUsage]);

  return (
    <section className="account-workspace" aria-labelledby="account-title" aria-busy={loading}>
      <header className="account-heading">
        <div>
          <h1 id="account-title">{t("Billing")}</h1>
          <p>{t("Manage monthly usage, extra usage packs, plans and usage activity for this workspace.")}</p>
          {checkedAt && (
            <p className="account-checked">
              {t("Last checked")} <time dateTime={checkedAt.toISOString()}>{checkedAt.toLocaleString()}</time>
            </p>
          )}
        </div>
        <div className="account-actions">
          <Button icon={<IconRefresh />} loading={loading} onClick={() => void refresh()}>
            {t("Refresh")}
          </Button>
        </div>
      </header>

      {returnBanner && (
        <div
          className={`account-notice ${returnBanner.status === "success" ? "billing-notice-ok" : ""}`}
          role="status"
        >
          <strong>
            {returnBanner.status === "success"
              ? returnBanner.kind === "subscription"
                ? t("Subscription updated")
                : t("Top-up payment received")
              : t("Checkout cancelled")}
          </strong>
          <p>
            {returnBanner.status === "success"
              ? t("Your workspace balance and plan status are refreshing.")
              : t("No charge was made. You can pick a plan or extra usage pack anytime.")}
          </p>
        </div>
      )}

      {actionError && !activeModal && (
        <div className="account-notice" data-tone="fail" role="alert">
          <strong>{t("Billing action failed")}</strong>
          <p>{actionError}</p>
        </div>
      )}

      {error && (
        <div className="account-notice" data-tone="fail" role="alert">
          <strong>{data ? t("Couldn’t refresh billing") : t("Couldn’t load billing")}</strong>
          <p>
            {data
              ? t("Showing the information from the last successful check. Refresh to try again.")
              : t("Billing information is unavailable. Refresh to try again.")}
          </p>
        </div>
      )}

      {unsupported && (
        <div className="account-state" role="status">
          <h2>{t("Billing is not enabled on this board yet.")}</h2>
          <p>{t("Workspace billing controls become available once the billing service is connected.")}</p>
        </div>
      )}

      {!data && !unsupported && loading && (
        <ScreenLoading variant="card" label={t("Loading billing…")} />
      )}

      {data && !unsupported && (
        <>
          {workspaceLabel && (
            <div className="account-identity">
              <span>{t("Workspace")}</span>
              <strong>{workspaceLabel}</strong>
            </div>
          )}

          {(!data.canManage || !account || !summary) ? (
            <div className="account-state" data-testid="billing-member-readonly">
              <h2>{t("Billing is managed by workspace owners.")}</h2>
              <p>{t("Only workspace owners can view capacity, change plans, or purchase extra usage packs.")}</p>
            </div>
          ) : (
            <>
              {data.receivable && Number(data.receivable) > 0 && (
                <div className="account-notice" role="status">
                  <strong>{t("Outstanding balance")}</strong>
                  <p>
                    {t("Unsettled provider charges:")}{" "}
                    {formatUsdFromScaled(data.receivable, numLocale) ?? data.receivable}
                  </p>
                </div>
              )}

              {summary.mode === "overflow" && (
                <div className="account-notice billing-notice-info billing-notice-row" role="status" data-testid="billing-overflow-banner">
                  <div>
                    <strong>{t("Monthly allowance reached — Extra usage active")}</strong>
                    <p>{t("Requests are now drawing automatically from your prepaid extra usage pool.")}</p>
                  </div>
                  {allPlans.length > 0 && !isIapManaged && (
                    <Button size="sm" variant="primary" onClick={() => openModal("plans")}>
                      {t("Upgrade plan")}
                    </Button>
                  )}
                </div>
              )}

              {summary.mode === "depleted" && (
                <div className="account-notice billing-notice-row" data-tone="fail" role="status" data-testid="billing-depleted-banner">
                  <div>
                    <strong>{t("Monthly allowance reached — agent runs paused")}</strong>
                    <p>{t("Capacity is paused until your cycle resets or you upgrade or add an extra usage pack.")}</p>
                  </div>
                  <div className="billing-banner-actions">
                    {allPlans.length > 0 && !isIapManaged && (
                      <Button size="sm" onClick={() => openModal("plans")}>
                        {t("Choose plan")}
                      </Button>
                    )}
                    {account.packs.length > 0 && (
                      <Button size="sm" variant="primary" onClick={() => openModal("extra")}>
                        {t("Add extra usage")}
                      </Button>
                    )}
                  </div>
                </div>
              )}

              {isIapManaged && (
                <div className="account-notice" role="status" data-testid="billing-iap-notice">
                  <strong>
                    {planProvider === "apple"
                      ? t("Managed via App Store")
                      : t("Managed via Google Play")}
                  </strong>
                  <p>
                    {planProvider === "apple"
                      ? t("This workspace subscription is billed through the Apple App Store. Manage or cancel it in your Apple ID subscriptions.")
                      : t("This workspace subscription is billed through Google Play. Manage or cancel it in Google Play subscriptions.")}
                  </p>
                </div>
              )}

              {(() => {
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
                            onClick={() => openModal("plans")}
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
                            onClick={() => openModal("extra")}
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
              })()}

              {(subActive || isIapManaged) && (
                <section className="card billing-manage-strip" data-testid="billing-manage-strip">
                  <div>
                    <strong className="billing-manage-title">{t("Invoices & payment details")}</strong>
                    <p className="billing-manage-sub">
                      {isIapManaged
                        ? planProvider === "apple"
                          ? t("Managed via Apple App Store.")
                          : t("Managed via Google Play.")
                        : t("Payment methods, tax details, and invoices are managed in Stripe.")}
                    </p>
                  </div>
                  {!isIapManaged && (
                    <Button
                      size="sm"
                      loading={busyAction === "portal"}
                      disabled={busyAction !== null}
                      onClick={() => void runAction("portal", "/api/account/billing/portal", {})}
                    >
                      {t("Open billing portal")}
                    </Button>
                  )}
                </section>
              )}

              {activeModal === "plans" && allPlans.length > 0 && (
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
                          onClick={() => setInterval("month")}
                        >
                          {t("Monthly billing")}
                        </button>
                        <button
                          type="button"
                          className="billing-interval-btn"
                          aria-pressed={interval === "year"}
                          onClick={() => setInterval("year")}
                        >
                          {t("Yearly billing")}
                        </button>
                      </div>
                    ) : undefined
                  }
                  onClose={closeModal}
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
                                onClick={() => void runAction("portal", "/api/account/billing/portal", {})}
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
                                onClick={() => void runAction(actionKey, "/api/account/billing/subscribe", { planId: plan.id })}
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
              )}

              {activeModal === "extra" && account.packs.length > 0 && (
                <BillingModal
                  title={t("Add extra usage")}
                  sizeClass="billing-modal-extra"
                  testId="billing-extra-modal"
                  busy={busyAction !== null}
                  closeLabel={t("Close")}
                  onClose={closeModal}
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
                            onClick={() => void runAction(actionKey, "/api/account/billing/topup", { pack: pack.id })}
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
              )}

              <HostedUsageActivitySection
                dailyList={dailyList}
                combinedLogRows={combinedLogRows}
                currentCursor={currentCursor}
                loadingMoreUsage={loadingMoreUsage}
                logPage={logPage}
                onLogPageChange={setLogPage}
                onLoadOlderUsagePage={loadOlderUsagePage}
                numLocale={numLocale}
                t={t}
              />
            </>
          )}
        </>
      )}
    </section>
  );
}
