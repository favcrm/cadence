import type { HostedBillingSnapshot } from "../src/features/settings/accountDisplay";
import type * as TrialHookModule from "../src/features/settings/useHostedTrialStatus";
import type * as TrialCardModule from "../src/ui/TrialStatusCard";

declare function require(name: string): any;

const { createElement } = require("react");
const { renderToStaticMarkup } = require("react-dom/server");
const { LocaleTextProvider } = require("../src/lib/localeText");
const { translateUiText } = require("../src/lib/locale");
const { NavigationProvider } = require("../screen-ui/src/navigation") as typeof import("../screen-ui/src/navigation");
const { deriveHostedTrialStatus } = require("../src/features/settings/useHostedTrialStatus") as typeof TrialHookModule;
const { TrialStatusCard, MobileTrialPill } = require("../src/ui/TrialStatusCard") as typeof TrialCardModule;
const { trackUpgradeEvent, upgradeHref, parseUpgradeSurface } = require(
  "../src/features/settings/upgradeTelemetry",
) as typeof import("../src/features/settings/upgradeTelemetry");
const { installHostedDom } = require("./hostedDom.fixture") as typeof import("./hostedDom.fixture");
const navAdapter = { navigate: () => undefined, href: (h: string) => h, modifiedClicks: "browser" as const };

function assert(cond: boolean, message: string): void {
  if (!cond) throw new Error(`trialUpgradeUi: ${message}`);
}

const baseSnapshot: HostedBillingSnapshot = {
  canManage: true,
  role: "owner",
  manageUrl: null,
  workspace: { id: "ws_1", name: "N1 Warehouse", nameZh: null, slug: "n1-ws" },
  receivable: "0.000000",
  account: {
    company: { name: "N1 Warehouse" },
    balance: { amount: "5.000000", currency: "USD", low: false, zero: false, includedAmount: "5.000000", refillAmount: "0.000000" },
    plan: null,
    links: { account: "https://app-v2.agenticos.hk/billing" },
    packs: [],
    trial: {
      status: "active",
      startedAt: "2026-12-01T00:00:00Z",
      deadlineAt: "2026-12-15T00:00:00Z",
      credit: "5.000000",
      tokenCap: 1_000_000,
      tokensUsed: 380_000,
    },
    usageSummary: {
      mode: "trial",
      cycle: { usedPercent: 38, remainingPercent: 62, resetsAt: "2026-12-15T00:00:00Z" },
      extra: { hasReserve: false, poolRemainingPercent: 0, poolUsedPercent: 0, status: "none" },
      denominatorBasis: "trial",
    },
  },
  offer: null,
  usage: { rows: [], cursor: null },
};

const now = Date.parse("2026-12-04T00:00:00Z");

// 1. Active non-urgent trial (38% used, 11d left)
const active = deriveHostedTrialStatus(baseSnapshot, now);
assert(active !== null && active.usedPercent === 38 && active.daysLeft === 11 && !active.urgent && !active.exhausted, "active trial state");

// 2. Urgent when >= 75% used
const urgentUsage = deriveHostedTrialStatus({
  ...baseSnapshot,
  account: {
    ...baseSnapshot.account!,
    trial: { ...baseSnapshot.account!.trial!, tokensUsed: 780_000 },
  },
}, now);
assert(urgentUsage !== null && urgentUsage.usedPercent === 78 && urgentUsage.urgent && !urgentUsage.exhausted, "78% triggers urgent");

// 3. Urgent when <= 3 days left even if usage is low
const urgentDays = deriveHostedTrialStatus(baseSnapshot, Date.parse("2026-12-12T12:00:00Z"));
assert(urgentDays !== null && urgentDays.daysLeft === 3 && urgentDays.urgent && !urgentDays.exhausted, "3d left triggers urgent");

// 4. Exhausted when status expired
const expired = deriveHostedTrialStatus({
  ...baseSnapshot,
  account: {
    ...baseSnapshot.account!,
    trial: { ...baseSnapshot.account!.trial!, status: "expired" },
  },
}, now);
assert(expired !== null && expired.exhausted && expired.urgent, "expired trial marks exhausted");

// 5. Paid active subscription returns null
const paid = deriveHostedTrialStatus({
  ...baseSnapshot,
  account: {
    ...baseSnapshot.account!,
    plan: { name: "Basic", status: "active" },
  },
}, now);
assert(paid === null, "active paid subscription hides trial surface");

// 6. Card & Mobile pill render cleanly in zh-TW with deep-link to ?open=plans
const cardHtml = renderToStaticMarkup(
  createElement(
    NavigationProvider,
    {
      adapter: navAdapter,
      children: createElement(
        LocaleTextProvider,
        { value: (s: string) => translateUiText(s, "zh-TW") },
        createElement(TrialStatusCard, { status: urgentUsage! }),
      ),
    },
  ),
);
assert(cardHtml.includes('href="/settings/account?open=plans&amp;src=sidebar"'), "card deep-links to ?open=plans&src=sidebar");
assert(cardHtml.includes("已用 78%") && cardHtml.includes("尚餘 11 天") && cardHtml.includes("升級方案 →"), "card renders localized zh-TW trial copy");

const drawerHtml = renderToStaticMarkup(
  createElement(
    NavigationProvider,
    {
      adapter: navAdapter,
      children: createElement(
        LocaleTextProvider,
        { value: (s: string) => translateUiText(s, "zh-TW") },
        createElement(TrialStatusCard, { status: urgentUsage!, surface: "mobile_drawer" }),
      ),
    },
  ),
);
assert(drawerHtml.includes('href="/settings/account?open=plans&amp;src=mobile_drawer"'), "drawer card deep-links to ?open=plans&src=mobile_drawer");

const pillHtml = renderToStaticMarkup(
  createElement(
    NavigationProvider,
    {
      adapter: navAdapter,
      children: createElement(
        LocaleTextProvider,
        { value: (s: string) => translateUiText(s, "zh-TW") },
        createElement(MobileTrialPill, { status: expired! }),
      ),
    },
  ),
);
assert(pillHtml.includes('href="/settings/account?open=plans&amp;src=mobile_header"'), "mobile pill deep-links to ?open=plans&src=mobile_header");
assert(pillHtml.includes("額度已用完 · 升級"), "mobile pill shows localized exhausted copy");

// 7. Telemetry helper attributes surfaces and degrades silently on HTTP/network failure
assert(upgradeHref("turnbar_402") === "/settings/account?open=plans&src=turnbar_402", "upgradeHref formats surface query");
assert(parseUpgradeSurface("email") === "email" && parseUpgradeSurface("bogus") === null, "parseUpgradeSurface validates allowlist");

const recorded: Array<{ url: string; method?: string; headers: Headers; body?: string; keepalive?: boolean }> = [];
const prevFetch = globalThis.fetch;
globalThis.fetch = (async (input: RequestInfo | URL, init?: RequestInit) => {
  recorded.push({
    url: String(input),
    method: init?.method,
    headers: new Headers(init?.headers),
    body: typeof init?.body === "string" ? init.body : undefined,
    keepalive: init?.keepalive,
  });
  return new Response(JSON.stringify({ recorded: true }), { status: 200 });
}) as typeof fetch;

const win = installHostedDom("https://acme.cadencecloud.app/");
const { createRoot } = require("react-dom/client");
const { flushSync } = require("react-dom");
const host = win.document.createElement("div");
win.document.body.appendChild(host);
const root = createRoot(host);
flushSync(() => {
  root.render(
    createElement(
      NavigationProvider,
      {
        adapter: navAdapter,
        children: createElement(
          LocaleTextProvider,
          { value: (s: string) => translateUiText(s, "en") },
          createElement(
            "div",
            null,
            createElement(TrialStatusCard, { status: urgentUsage!, surface: "sidebar" }),
            createElement(TrialStatusCard, { status: urgentUsage!, surface: "mobile_drawer" }),
            createElement(MobileTrialPill, { status: expired! }),
          ),
        ),
      },
    ),
  );
});
for (const link of host.querySelectorAll("a")) {
  flushSync(() => {
    (link as unknown as { click: () => void }).click();
  });
}
assert(recorded.length === 3, `expected 3 telemetry events from clicks, got ${recorded.length}`);
assert(recorded[0].url === "/api/account/billing/events" && recorded[0].headers.get("X-Cadence-Board") === "1" && recorded[0].keepalive === true, "telemetry header & keepalive set");
assert(JSON.parse(recorded[0].body ?? "{}").surface === "sidebar", "sidebar card emits sidebar surface");
assert(JSON.parse(recorded[1].body ?? "{}").surface === "mobile_drawer", "drawer card emits mobile_drawer surface");
assert(JSON.parse(recorded[2].body ?? "{}").surface === "mobile_header", "mobile pill emits mobile_header surface");
root.unmount();
host.remove();

// Never throws if fetch rejects or returns 404
globalThis.fetch = (async () => Promise.reject(new Error("network down"))) as typeof fetch;
trackUpgradeEvent("upgrade_cta_clicked", "home_nudge");
globalThis.fetch = (async () => new Response("not found", { status: 404 })) as typeof fetch;
trackUpgradeEvent("plans_modal_opened", "turnbar_402");
globalThis.fetch = prevFetch;

console.log("trialUpgradeUi checks passed");
