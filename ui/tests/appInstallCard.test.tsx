import { Window } from "happy-dom";

const win = new Window({ url: "http://127.0.0.1/" });
Object.assign(globalThis, {
  window: win,
  document: win.document,
  Element: win.Element,
  HTMLElement: win.HTMLElement,
  HTMLDialogElement: (win as unknown as { HTMLDialogElement?: unknown }).HTMLDialogElement ?? win.HTMLElement,
  SVGElement: win.SVGElement,
  Node: win.Node,
  Event: win.Event,
  CustomEvent: win.CustomEvent,
  MouseEvent: win.MouseEvent,
  KeyboardEvent: win.KeyboardEvent,
  PointerEvent: (win as unknown as { PointerEvent?: unknown }).PointerEvent ?? win.MouseEvent,
  MutationObserver: win.MutationObserver,
  ResizeObserver: (win as unknown as { ResizeObserver?: unknown }).ResizeObserver ?? class { observe() {} unobserve() {} disconnect() {} },
  localStorage: win.localStorage,
  sessionStorage: win.sessionStorage,
  addEventListener: win.addEventListener.bind(win),
  removeEventListener: win.removeEventListener.bind(win),
  IS_REACT_ACT_ENVIRONMENT: true,
});
Object.defineProperty(globalThis, "navigator", {
  value: win.navigator,
  configurable: true,
  writable: true,
});

import React from "react";
import { createRoot } from "react-dom/client";
import { NavigationProvider, type NavigationAdapter } from "../screen-ui/src/navigation";
import { HireBlock, WriteGate } from "../src/features/auth/WriteGate";
import AppInstallCard from "../src/features/home/AppInstallCard";
import type { ThreadEntry } from "../src/features/home/thread";
import { APPS_CHANGED_EVENT } from "../src/features/workspace-apps/workspaceApps";
import { LocaleProvider, translateUiText } from "../src/lib/locale";
import { cache, resources } from "../src/lib/resources";

declare const process: { cwd(): string; exit(code?: number): never };
declare const require: (name: string) => { readFileSync(path: string, encoding: string): string };

const requestWire = JSON.parse(require("fs").readFileSync(`${process.cwd()}/tests/fixtures/app-install-request.json`, "utf8"));

const SAMPLE_DIGEST = `sha256:${"a".repeat(64)}`;

function assert(cond: unknown, msg: string): asserts cond {
  if (!cond) throw new Error(`appInstallCard: ${msg}`);
}

function deferred<T = void>() {
  let resolve!: (value: T | PromiseLike<T>) => void;
  const promise = new Promise<T>((r) => {
    resolve = r;
  });
  return { promise, resolve };
}

function makeEntry(overrides: Partial<ThreadEntry> = {}): ThreadEntry {
  return {
    seq: 1,
    created: "2026-11-30T07:00:00Z",
    role: "agent",
    kind: "app_install_ref",
    text: "Install Ads Studio in Apps to continue.",
    payload: {
      v: 1,
      app_key: "ads-studio",
      app_label: "Ads Studio",
      reason: "Install Ads Studio to review and stage ad campaign proposals.",
      owner_only: true,
    },
    ...overrides,
  };
}

async function renderCard(
  entry: ThreadEntry,
  options: {
    writeBlock?: string | null;
    hireBlock?: string | null;
    locale?: "en" | "zh-HK";
    onNavigate?: (href: string) => void;
  } = {},
): Promise<{ container: HTMLDivElement; unmount: () => Promise<void> }> {
  const { writeBlock = null, hireBlock = null, locale = "en", onNavigate } = options;
  win.localStorage.clear();
  Object.defineProperty(win.navigator, "languages", {
    value: [locale],
    configurable: true,
  });
  Object.defineProperty(win.navigator, "language", {
    value: locale,
    configurable: true,
  });

  const container = document.createElement("div");
  document.body.appendChild(container);
  const root = createRoot(container);

  const navAdapter: NavigationAdapter = {
    navigate: (href) => {
      onNavigate?.(href);
    },
    href: (href) => href,
    modifiedClicks: "browser",
  };

  await React.act(async () => {
    root.render(
      <NavigationProvider adapter={navAdapter}>
        <LocaleProvider>
          <WriteGate.Provider value={writeBlock}>
            <HireBlock.Provider value={hireBlock}>
              <AppInstallCard entry={entry} />
            </HireBlock.Provider>
          </WriteGate.Provider>
        </LocaleProvider>
      </NavigationProvider>,
    );
    await Promise.resolve();
  });

  return {
    container,
    unmount: async () => {
      await React.act(async () => {
        root.unmount();
      });
      container.remove();
    },
  };
}

async function main() {
  const appsFetched = deferred();
  const appsReady = deferred();
  const publicAppFetched = deferred();
  const publicVersionsFetched = deferred();
  const notFoundFetched = deferred();
  const secondAppsFetched = deferred();
  let nonGetRequests = 0;
  const BASE_APPS_PAYLOAD: Array<Record<string, unknown>> = [
    { name: "social-content", title: "Social Content", project: "main", screens: ["main"] },
    { name: "waba", title: "WhatsApp Business", project: "", state: "removed", approved: true },
    { name: "disabled-app", title: "Disabled App", project: "", state: "disabled", approved: true },
    { name: "pending-app", title: "Pending App", project: "", state: "active", approved: false },
    { name: "ts-removed-app", title: "Removed Ts App", project: "", removed: 1700000000000 },
    { name: "bool-removed-app", title: "Removed Bool App", project: "", removed: true },
  ];
  let installedAppsPayload: Array<Record<string, unknown>> = [...BASE_APPS_PAYLOAD];
  let appsFetchCount = 0;
  let requestReceipt: object | null = null;
  let requestReadError = 0;
  const submitted = deferred();
  const finishWrite = deferred();
  const requestMethods: string[] = [];

  const unsubscribe = resources.apps.subscribe(() => {
    if (resources.apps.get().data !== undefined) {
      appsReady.resolve();
    }
  });
  if (resources.apps.get().data !== undefined) {
    appsReady.resolve();
  }

  globalThis.fetch = (async (input: RequestInfo | URL, init?: RequestInit) => {
    const method = (init?.method ?? "GET").toUpperCase();
    if (method !== "GET") {
      nonGetRequests += 1;
    }
    const url = String(input);
    if (url === requestWire.memberPath) {
      requestMethods.push(method);
      if (!requestReceipt) return Response.json({ code: "not_implemented" }, { status: 501 });
      if (method === "POST") {
        assert(init?.body === "{}", "member submits no actor, version, or installation data");
        submitted.resolve();
        await finishWrite.promise;
        requestReceipt = requestWire.pending;
        return Response.json({}, { status: 503 });
      } else if (requestReadError) {
        return Response.json({}, { status: requestReadError });
      }
      return Response.json(requestReceipt);
    }
    if (url.includes("/api/public-apps/ads-studio/versions")) {
      publicVersionsFetched.resolve();
      return new Response(
        JSON.stringify({
          app_id: "ads-studio",
          app: "ads-studio",
          recommended_version: "0.8.0",
          releases: [
            {
              version: "0.8.0",
              digest: SAMPLE_DIGEST,
              installable: true,
              unavailableReason: null,
              release_notes: "Initial release.",
            },
          ],
        }),
        { status: 200, headers: { "content-type": "application/json" } },
      );
    }
    if (url.includes("/api/public-apps/ads-studio")) {
      publicAppFetched.resolve();
      return new Response(
        JSON.stringify({
          ok: true,
          data: {
            app: {
              id: "ads-studio",
              app: "ads-studio",
              title: "Ads Studio",
              summary: "Review and stage Meta & Google Ads proposals.",
              version: "0.8.0",
              digest: SAMPLE_DIGEST,
              installable: true,
              listing: {
                tagline: "Meta & Google Ads spend audit",
                category: "marketing",
                about: "Connect ad accounts and review proposals before spend changes.",
                can: ["Audit 7-day spend", "Stage budget proposals"],
              },
            },
          },
        }),
        { status: 200, headers: { "content-type": "application/json" } },
      );
    }
    if (url.includes("/api/public-apps/calendar")) {
      notFoundFetched.resolve();
      return new Response(JSON.stringify({ ok: false, error: "not_found" }), {
        status: 404,
        headers: { "content-type": "application/json" },
      });
    }
    if (url.includes("/api/app-installations")) {
      return new Response(JSON.stringify({ ok: true, installations: [] }), {
        status: 200,
        headers: { "content-type": "application/json" },
      });
    }
    if (url.includes("/api/apps")) {
      appsFetchCount += 1;
      appsFetched.resolve();
      if (appsFetchCount >= 2) secondAppsFetched.resolve();
      return new Response(JSON.stringify({ apps: installedAppsPayload }), {
        status: 200,
        headers: { "content-type": "application/json" },
      });
    }
    return new Response("{}", { status: 404 });
  }) as typeof fetch;

  // 1. Owner + missing app -> opens in-chat AppInstallDrawer without navigating away
  {
    const navigations: string[] = [];
    const { container, unmount } = await renderCard(makeEntry(), {
      onNavigate: (href) => navigations.push(href),
    });
    await React.act(async () => {
      await Promise.all([appsFetched.promise, appsReady.promise]);
      await Promise.resolve();
    });
    unsubscribe();

    const section = container.querySelector('section[data-kind="app_install_ref"]');
    assert(section !== null, "owner missing renders TurnCard section");
    assert(section.getAttribute("data-app-key") === "ads-studio", "sets data-app-key");
    assert(section.getAttribute("data-install-state") === "missing", "marks missing install state");
    assert(section.getAttribute("aria-label") === "Hosted App: Ads Studio", "sets app-specific aria-label");

    const reviewBtn = container.querySelector('button[data-app-install-review="ads-studio"]') as HTMLButtonElement | null;
    assert(reviewBtn !== null, "renders Review & install button for owner");
    assert((reviewBtn.textContent ?? "").includes("Review & install"), "button label is Review & install");

    const browseLink = container.querySelector('a[href="/apps/explore"]');
    assert((browseLink?.textContent ?? "").includes("Browse Apps"), "renders Browse Apps secondary link");

    // Click opens in-chat drawer without navigating away from Home.
    await React.act(async () => {
      reviewBtn.click();
    });
    await publicAppFetched.promise;
    await React.act(async () => {
      await Promise.resolve();
      await Promise.resolve();
    });
    await publicVersionsFetched.promise;
    await React.act(async () => {
      await Promise.resolve();
      await Promise.resolve();
    });

    assert(navigations.length === 0, "opening in-chat install drawer does not navigate away from Home");
    const drawer = document.querySelector('[data-app-install-drawer="ads-studio"]');
    assert(drawer !== null, "mounts AppInstallDrawer in portal");
    const drawerText = drawer.textContent ?? "";
    assert(drawerText.includes("Ads Studio"), "drawer shows app title");
    assert(drawerText.includes("Meta & Google Ads spend audit"), "drawer shows tagline");
    assert(drawerText.includes("Open full catalog page"), "drawer includes fallback link to catalog page");
    const catalogFallback = drawer.querySelector('a[href="/apps/catalog/ads-studio"]');
    assert(catalogFallback !== null, "drawer links to /apps/catalog/ads-studio");
    assert(nonGetRequests === 0, "opening drawer triggers zero non-GET/install requests");

    // Simulate install completion via APPS_CHANGED_EVENT + updated /api/apps response.
    installedAppsPayload = [
      ...installedAppsPayload,
      { name: "ads-studio", title: "Ads Studio", project: "main", screens: ["main"] },
    ];
    await React.act(async () => {
      window.dispatchEvent(new window.Event(APPS_CHANGED_EVENT));
    });
    await secondAppsFetched.promise;
    await React.act(async () => {
      await Promise.resolve();
      await Promise.resolve();
    });
    const updatedSection = container.querySelector('section[data-kind="app_install_ref"]');
    assert(updatedSection?.getAttribute("data-install-state") === "installed", "flips live to installed after APPS_CHANGED_EVENT");
    assert(container.querySelector('a[href="/apps/ads-studio"]') !== null, "shows Open app link after install");

    // Reset installedAppsPayload for subsequent scenarios (preserving inactive CAD-2957 rows).
    installedAppsPayload = [...BASE_APPS_PAYLOAD];
    await React.act(async () => {
      await resources.apps.invalidate();
    });
    await React.act(async () => {
      await Promise.resolve();
      await Promise.resolve();
    });
    await unmount();
  }

  // 2. Fail-closed 404 when app does not exist in published catalog
  {
    const phantomEntry = makeEntry({
      payload: {
        v: 1,
        app_key: "calendar",
        app_label: "Calendar",
        owner_only: true,
      },
    });
    const { container, unmount } = await renderCard(phantomEntry);
    const reviewBtn = container.querySelector('button[data-app-install-review="calendar"]') as HTMLButtonElement | null;
    assert(reviewBtn !== null, "renders review button for calendar card");
    await React.act(async () => {
      reviewBtn.click();
    });
    await notFoundFetched.promise;
    await React.act(async () => {
      await Promise.resolve();
      await Promise.resolve();
    });
    const notFound = document.querySelector('[data-app-install-not-found="calendar"]');
    assert(notFound !== null, "404 renders fail-closed not-found state");
    assert(
      (notFound.textContent ?? "").includes("This app is not available in the Apps catalog."),
      "shows clear non-catalog message",
    );
    await unmount();
  }

  // 3. Non-owner (HireBlock and WriteGate) + missing app
  for (const gate of [
    { name: "HireBlock", hireBlock: "owner only", writeBlock: null },
    { name: "WriteGate", hireBlock: null, writeBlock: "read only" },
  ]) {
    const { container, unmount } = await renderCard(makeEntry(), {
      hireBlock: gate.hireBlock,
      writeBlock: gate.writeBlock,
    });
    const text = container.textContent ?? "";
    assert(
      container.querySelector('[data-app-install-review="ads-studio"]') === null,
      `${gate.name}: hides Review & install button`,
    );
    const viewLink = container.querySelector('a[data-app-install-view="ads-studio"]');
    assert(viewLink?.getAttribute("href") === "/apps/catalog/ads-studio", `${gate.name}: links to catalog view`);
    assert((viewLink?.textContent ?? "").includes("View in Apps"), `${gate.name}: renders View in Apps`);
    assert(!container.querySelector("button"), `${gate.name}: a read-only or older board offers only the catalog link`);
    assert(
      text.includes("Only a workspace owner can install apps. Ask an owner to review it in Apps."),
      `${gate.name}: shows owner-only reminder`,
    );
    await unmount();
  }

  // 4. Installed app
  {
    const installedEntry = makeEntry({
      payload: {
        v: 1,
        app_key: "social-content",
        app_label: "Social Content",
        reason: "Draft social posts in Social Content.",
        owner_only: true,
      },
    });
    const { container, unmount } = await renderCard(installedEntry);
    const section = container.querySelector('section[data-kind="app_install_ref"]');
    assert(section?.getAttribute("data-install-state") === "installed", "marks installed state");
    const text = container.textContent ?? "";
    assert(text.includes("Installed"), "renders Installed status");
    const openLink = container.querySelector('a[href="/apps/social-content"]');
    assert((openLink?.textContent ?? "").includes("Open app"), "renders Open app link");
    assert(container.querySelector("[data-app-install-review]") === null, "hides Review & install when installed");
    assert(container.querySelector("[data-app-install-view]") === null, "hides View in Apps when installed");
    await unmount();
  }

  // 5. Malformed / unknown-version / extra-key payloads fall back to plain text
  for (const [label, badPayload] of [
    ["v: 2", { v: 2, app_key: "ads-studio", app_label: "Ads Studio", owner_only: true }],
    ["unknown key", { v: 1, app_key: "ads-studio", app_label: "Ads Studio", owner_only: true, url: "https://evil.example" }],
  ] as const) {
    const { container, unmount } = await renderCard(
      makeEntry({ text: "Plain fallback text.", payload: badPayload as Record<string, unknown> }),
    );
    assert(container.querySelector("section") === null, `${label}: does not render TurnCard section`);
    assert(container.querySelector("a, button") === null, `${label}: does not render any interactive control`);
    const fallback = container.querySelector('p[data-kind="app_install_ref"]');
    assert(fallback !== null, `${label}: renders plain-text fallback paragraph`);
    assert((fallback?.textContent ?? "").includes("Plain fallback text."), `${label}: preserves entry text`);
    await unmount();
  }

  // 6. Traditional Chinese (zh-HK resolves to zh-TW via browserLocale())
  for (const label of [
    "Hosted App",
    "Not installed",
    "Review & install",
    "Browse Apps",
    "Installed",
    "Open app",
    "View in Apps",
    "This app is not available in the Apps catalog.",
    "Open full catalog page",
    "Only a workspace owner can install apps. Ask an owner to review it in Apps.",
  ]) {
    assert(translateUiText(label, "zh-TW") !== label, `zh-TW translation present for ${label}`);
  }

  {
    const { container, unmount } = await renderCard(makeEntry(), { locale: "zh-HK" });
    const text = container.textContent ?? "";
    assert(text.includes("託管應用程式"), "zh-HK owner missing renders 託管應用程式");
    assert(text.includes("未安裝"), "zh-HK owner missing renders 未安裝");
    assert(text.includes("檢視並安裝"), "zh-HK owner missing renders 檢視並安裝");
    assert(text.includes("瀏覽應用程式"), "zh-HK owner missing renders 瀏覽應用程式");
    await unmount();
  }
  {
    const { container, unmount } = await renderCard(makeEntry(), {
      locale: "zh-HK",
      hireBlock: "owner only",
    });
    const text = container.textContent ?? "";
    assert(text.includes("在應用程式檢視"), "zh-HK member missing renders 在應用程式檢視");
    assert(
      text.includes("只有工作區擁有者可以安裝應用程式，請通知擁有者在「應用程式」中審閱並安裝。"),
      "zh-HK member missing renders owner-only reminder",
    );
    await unmount();
  }
  {
    const installedEntry = makeEntry({
      payload: {
        v: 1,
        app_key: "social-content",
        app_label: "Social Content",
        owner_only: true,
      },
    });
    const { container, unmount } = await renderCard(installedEntry, { locale: "zh-HK" });
    const text = container.textContent ?? "";
    assert(text.includes("已安裝"), "zh-HK installed renders 已安裝");
    assert(text.includes("開啟應用程式"), "zh-HK installed renders 開啟應用程式");
    await unmount();
  }

  // CAD-2957: removed, disabled, and unapproved /api/apps rows must not render as installed.
  const loadedAppNames = new Set((resources.apps.get().data ?? []).map((app) => app.name));
  for (const [appKey, appLabel] of [
    ["waba", "WhatsApp Business"],
    ["disabled-app", "Disabled App"],
    ["pending-app", "Pending App"],
    ["ts-removed-app", "Removed Ts App"],
    ["bool-removed-app", "Removed Bool App"],
  ] as const) {
    assert(loadedAppNames.has(appKey), `fixture row ${appKey} is present in resources.apps`);
    const entry = makeEntry({
      payload: {
        v: 1,
        app_key: appKey,
        app_label: appLabel,
        owner_only: true,
      },
    });
    const { container, unmount } = await renderCard(entry);
    const card = container.querySelector('[data-kind="app_install_ref"]');
    assert(
      card?.getAttribute("data-install-state") === "missing",
      `${appKey} inactive/removed/unapproved row renders missing state`,
    );
    assert(
      container.querySelector(`button[data-app-install-review="${appKey}"]`) !== null,
      `${appKey} renders owner Review & install button`,
    );
    assert(
      container.querySelector(`a[href="/apps/${appKey}"]`) === null,
      `${appKey} does not render Open app link`,
    );
    await unmount();
  }

  assert(nonGetRequests === 0, "owner install review and unsupported member cards make no writes");

  // A lost receipt must be read back; later read failure must not erase a
  // confirmed pending request. Installed does not imply app access.
  requestReceipt = requestWire.notRequested;
  const member = { hireBlock: "owner only" };
  let card = await renderCard(makeEntry(), member);
  let sibling = await renderCard(makeEntry(), member);
  const buttonFor = (label: string, container = card.container) => {
    const button = [...container.querySelectorAll("button")].find((el) => el.textContent === label);
    assert(button, `${label} is available in Chat`);
    return button;
  };
  const press = async (label: string, container = card.container) => {
    await React.act(async () => { buttonFor(label, container).click(); });
  };
  const methodsBefore = requestMethods.length;
  const firstSubmit = buttonFor("Request app");
  const secondSubmit = buttonFor("Request app", sibling.container);
  await React.act(async () => {
    firstSubmit.click();
    secondSubmit.click();
    await submitted.promise;
  });
  assert(requestMethods.slice(methodsBefore).join() === "POST", "two cards cannot submit concurrently");
  assert(buttonFor("Sending request…", sibling.container).getAttribute("aria-disabled") === "true", "a sibling is disabled during submission");
  await card.unmount();
  await sibling.unmount();
  const otherCards = cache.family<string, null>("app-request-test-unrelated", async () => null);
  for (let i = 0; i < 64; i++) otherCards(`other-${i}`);
  card = await renderCard(makeEntry(), member);
  sibling = await renderCard(makeEntry(), member);
  assert(buttonFor("Sending request…").getAttribute("aria-disabled") === "true", "leaving Chat during submission cannot reopen Request app");
  assert(requestMethods.slice(methodsBefore).join() === "POST", "cache pressure does not lose the active send");
  await React.act(async () => { finishWrite.resolve(); });
  assert(card.container.textContent?.includes("Request not confirmed"), "lost response requires readback");
  assert(sibling.container.textContent?.includes("Request not confirmed"), "the sibling shares the unconfirmed receipt");
  await press("Check request", sibling.container);
  assert(card.container.textContent?.includes("Waiting on owner"), "readback confirms the queued request");
  assert(requestMethods.slice(methodsBefore).join() === "POST,GET", "Check request does not replay the write");
  await card.unmount();
  await sibling.unmount();

  const readsBefore = requestMethods.length;
  card = await renderCard(makeEntry(), member);
  assert(requestMethods.slice(readsBefore).includes("GET"), "reopening Chat reads the saved request");
  assert(card.container.textContent?.includes("Waiting on owner"), "pending survives reopening the card");
  for (const status of [503, 404]) {
    requestReadError = status;
    await press("Check request");
    assert(card.container.textContent?.includes("Waiting on owner"), `HTTP ${status} preserves the known receipt`);
    assert(card.container.textContent?.includes("Request status unavailable"), `HTTP ${status} is shown separately`);
  }
  requestReadError = 0;
  requestReceipt = requestWire.installed;
  await press("Check request");
  assert(card.container.textContent?.includes("Installed"), "verified workspace install replaces the pending receipt");
  assert(!card.container.querySelector('a[href="/apps/ads-studio"]'), "receipt alone never enables Open app");
  assert(!card.container.textContent?.includes("Waiting on owner"), "verified installation settles the request");
  await card.unmount();
  assert(requestMethods.filter((method) => method === "POST").length === 1, "one member request was submitted");
  console.log("appInstallCard checks passed");
}

main().catch((err) => {
  console.error(err);
  process.exit(1);
});
