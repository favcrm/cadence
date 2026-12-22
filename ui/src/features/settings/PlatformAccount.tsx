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
  formatUsdFromScaled,
  parseCheckoutUrlResponse,
  parseHostedBilling,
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
import { NativePlatformAccount } from "./NativePlatformAccount";
import { HostedBillingSummaryCards } from "./HostedBillingSummaryCards";
import { HostedExtraUsageModal, HostedPlansModal } from "./HostedBillingModals";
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

              <HostedBillingSummaryCards
                account={account}
                summary={summary}
                allPlans={allPlans}
                subActive={subActive}
                isExtraPrimary={isExtraPrimary}
                openCheckoutUrl={openCheckoutUrl}
                onOpenModal={openModal}
                t={t}
              />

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
                <HostedPlansModal
                  account={account}
                  offer={offer}
                  allPlans={allPlans}
                  interval={interval}
                  onIntervalChange={setInterval}
                  subActive={subActive}
                  isIapManaged={isIapManaged}
                  planProvider={planProvider}
                  busyAction={busyAction}
                  actionError={actionError}
                  numLocale={numLocale}
                  isZh={isZh}
                  onRunAction={runAction}
                  onClose={closeModal}
                  t={t}
                />
              )}

              {activeModal === "extra" && account.packs.length > 0 && (
                <HostedExtraUsageModal
                  account={account}
                  allPlans={allPlans}
                  summary={summary}
                  isExtraPrimary={isExtraPrimary}
                  busyAction={busyAction}
                  actionError={actionError}
                  numLocale={numLocale}
                  isZh={isZh}
                  onRunAction={runAction}
                  onClose={closeModal}
                  t={t}
                />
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
