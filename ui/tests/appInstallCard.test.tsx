import { Window } from "happy-dom";

const win = new Window({ url: "http://127.0.0.1/" });
Object.assign(globalThis, {
  window: win,
  document: win.document,
  Element: win.Element,
  HTMLElement: win.HTMLElement,
  SVGElement: win.SVGElement,
  Node: win.Node,
  Event: win.Event,
  MouseEvent: win.MouseEvent,
  MutationObserver: win.MutationObserver,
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
import { LocaleProvider, translateUiText } from "../src/lib/locale";
import { resources } from "../src/lib/resources";

declare const process: { exit(code?: number): never };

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
  options: { writeBlock?: string | null; hireBlock?: string | null; locale?: "en" | "zh-HK" } = {},
): Promise<{ container: HTMLDivElement; unmount: () => Promise<void> }> {
  const { writeBlock = null, hireBlock = null, locale = "en" } = options;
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
    navigate: () => undefined,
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
  let nonGetRequests = 0;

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
    if (url.includes("/api/apps")) {
      appsFetched.resolve();
      return new Response(
        JSON.stringify({
          apps: [{ name: "social-content", title: "Social Content", project: "main", screens: ["main"] }],
        }),
        { status: 200, headers: { "content-type": "application/json" } },
      );
    }
    return new Response("{}", { status: 404 });
  }) as typeof fetch;

  // 1. Owner + missing app
  {
    const { container, unmount } = await renderCard(makeEntry());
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

    const text = container.textContent ?? "";
    assert(text.includes("Hosted App"), "renders Hosted App kind label");
    assert(text.includes("Ads Studio"), "renders app label");
    assert(text.includes("Not installed"), "renders Not installed status");
    assert(text.includes("Install Ads Studio to review and stage ad campaign proposals."), "renders reason");
    assert(!text.includes("Only a workspace owner can install apps."), "omits owner-only reminder for owners");

    const reviewLink = container.querySelector('a[data-app-install-review="ads-studio"]');
    assert(reviewLink?.getAttribute("href") === "/apps/catalog/ads-studio", "links owner to catalog review page");
    assert((reviewLink?.textContent ?? "").includes("Review & install"), "renders Review & install CTA");

    const browseLink = container.querySelector('a[href="/apps/explore"]');
    assert((browseLink?.textContent ?? "").includes("Browse Apps"), "renders Browse Apps secondary link");
    assert(nonGetRequests === 0, "does not trigger any non-GET/install API request");
    await unmount();
  }

  // 2. Non-owner (HireBlock and WriteGate) + missing app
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
      container.querySelector('a[data-app-install-review="ads-studio"]') === null,
      `${gate.name}: hides Review & install CTA`,
    );
    const viewLink = container.querySelector('a[data-app-install-view="ads-studio"]');
    assert(viewLink?.getAttribute("href") === "/apps/catalog/ads-studio", `${gate.name}: links to catalog view`);
    assert((viewLink?.textContent ?? "").includes("View in Apps"), `${gate.name}: renders View in Apps`);
    assert(
      text.includes("Only a workspace owner can install apps. Ask an owner to review it in Apps."),
      `${gate.name}: shows owner-only reminder`,
    );
    await unmount();
  }

  // 3. Installed app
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
    assert(container.querySelector('a[data-app-install-review]') === null, "hides Review & install when installed");
    assert(container.querySelector('a[data-app-install-view]') === null, "hides View in Apps when installed");
    await unmount();
  }

  // 4. Malformed / unknown-version / extra-key payloads fall back to plain text
  for (const [label, badPayload] of [
    [
      "v: 2",
      { v: 2, app_key: "ads-studio", app_label: "Ads Studio", owner_only: true },
    ],
    [
      "unknown key",
      { v: 1, app_key: "ads-studio", app_label: "Ads Studio", owner_only: true, url: "https://evil.example" },
    ],
  ] as const) {
    const { container, unmount } = await renderCard(
      makeEntry({ text: "Plain fallback text.", payload: badPayload as Record<string, unknown> }),
    );
    assert(container.querySelector("section") === null, `${label}: does not render TurnCard section`);
    assert(container.querySelector("a") === null, `${label}: does not render any link`);
    const fallback = container.querySelector('p[data-kind="app_install_ref"]');
    assert(fallback !== null, `${label}: renders plain-text fallback paragraph`);
    assert((fallback?.textContent ?? "").includes("Plain fallback text."), `${label}: preserves entry text`);
    await unmount();
  }

  // 5. Traditional Chinese (zh-HK resolves to zh-TW via browserLocale())
  for (const label of [
    "Hosted App",
    "Not installed",
    "Review & install",
    "Browse Apps",
    "Installed",
    "Open app",
    "View in Apps",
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
    const { container, unmount } = await renderCard(makeEntry(), { locale: "zh-HK", hireBlock: "owner only" });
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

  assert(nonGetRequests === 0, "zero non-GET API calls across all scenarios");
  console.log("appInstallCard checks passed");
}

main().catch((err) => {
  console.error(err);
  process.exit(1);
});
