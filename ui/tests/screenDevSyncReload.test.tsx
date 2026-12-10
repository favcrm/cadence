/**
 * CAD-3136: Active screen auto-reload when a private `screen-records.v1` app
 * installation digest advances out of band (e.g. via `private_app_dev_sync`).
 *
 * 1. On sandbox origins (`demo-company` or `?dev_sync=1`), `source_kind: "private"`
 *    focus/visibility/poll checks ignore unchanged digests and invoke
 *    `onRefreshScope(nextDigest)` once the server digest advances.
 * 2. On production origins (`acme.cadencecloud.app`), non-private mounts
 *    (`source_kind: null`), or when `privateReadsAllowed()` is false, no
 *    detail polling or focus fetches run.
 */
import type * as HappyDom from "happy-dom";
import type * as ReactNs from "react";
import type * as ReactDomClient from "react-dom/client";
import type * as LocaleModule from "../src/lib/locale";
import type * as PrivateSessionModule from "../src/lib/privateSession";
import type {
  InstalledScreenOutlet as InstalledScreenOutletType,
  isSandboxDevSyncOrigin as isSandboxDevSyncOriginType,
} from "../src/features/workspace-apps/screen/ScreenHost";
import type ScreenFailurePaneType from "../src/features/workspace-apps/screen/ScreenFailurePane";
import type { AppContext, Installation } from "../src/features/workspace-apps/workspaceApps";

declare function require(name: string): unknown;
declare const process: { exit(code: number): never };
export {};

function assert(value: unknown, why: string): asserts value {
  if (!value) throw new Error(why);
}

type ModuleLoader = {
  prototype: { require: (this: unknown, id: string) => unknown };
};

async function main() {
  const { Window } = require("happy-dom") as typeof HappyDom;
  const win = new Window({ url: "https://demo-company.cadencecloud.app/apps/bookings" });
  for (const name of ["window", "document", "Node", "Element", "HTMLElement", "HTMLIFrameElement", "SVGElement", "navigator", "MutationObserver", "ResizeObserver", "Event", "MessageEvent", "location", "history"] as const) {
    Object.defineProperty(globalThis, name, { value: name === "window" ? win : win[name], configurable: true, writable: true });
  }
  for (const name of ["addEventListener", "removeEventListener", "requestAnimationFrame", "cancelAnimationFrame"] as const) {
    Object.defineProperty(globalThis, name, { value: win[name].bind(win), configurable: true, writable: true });
  }
  Object.defineProperty(globalThis, "IS_REACT_ACT_ENVIRONMENT", { value: true, configurable: true });

  const loader = require("module") as ModuleLoader;
  const originalRequire = loader.prototype.require;
  loader.prototype.require = function (this: unknown, id: string) {
    if (id.endsWith(".css")) return {};
    if (id === "@hugeicons/core-free-icons") return new Proxy({}, { get: () => ({}) });
    if (id === "@hugeicons/react") return { HugeiconsIcon: () => null };
    return originalRequire.apply(this, [id]);
  };

  const React = require("react") as typeof ReactNs;
  const { createRoot } = require("react-dom/client") as typeof ReactDomClient;
  const { LocaleProvider } = require("../src/lib/locale") as typeof LocaleModule;
  const { allowPrivateReads, pausePrivateReads, resetPrivateSession } = require("../src/lib/privateSession") as typeof PrivateSessionModule;
  const { InstalledScreenOutlet, isSandboxDevSyncOrigin } = require("../src/features/workspace-apps/screen/ScreenHost") as {
    InstalledScreenOutlet: typeof InstalledScreenOutletType;
    isSandboxDevSyncOrigin: typeof isSandboxDevSyncOriginType;
  };
  const ScreenFailurePane = (require("../src/features/workspace-apps/screen/ScreenFailurePane") as {
    default: typeof ScreenFailurePaneType;
  }).default;

  resetPrivateSession();
  allowPrivateReads();

  const delay = (ms: number) => new Promise<void>((resolve) => { setTimeout(resolve, ms); });
  const flush = () => React.act(async () => { await delay(0); });
  const json = (body: unknown, status = 200) =>
    new Response(JSON.stringify(body), { status, headers: { "Content-Type": "application/json" } });

  const digestV1 = `sha256:${"1".repeat(64)}`;
  const digestV2 = `sha256:${"2".repeat(64)}`;
  const nonce = "a".repeat(64);
  const makeInstall = (sourceKind: "private" | null, digest = digestV1): Installation => ({
    install_id: "install_bookings",
    name: "bookings",
    title: "Bookings",
    version: "1.0.0",
    digest,
    source_kind: sourceKind,
    summary: "Bookings workbench",
    executable: true,
    approval: { state: "approved" },
    files: ["screens/bookings/screens.json"],
    removed: null,
  } as unknown as Installation);
  const contexts: AppContext[] = [{
    id: "ctx-1",
    install_id: "install_bookings",
    revision: 1,
    state: "active",
    digest: "ctx-d",
    config: { schema: 1, label: "Default", input_defaults: {} },
  } as unknown as AppContext];
  const makeMountResponse = (hexChar: string) => json({
    mount: `/api/app-screen/${hexChar.repeat(64)}`,
    bridge_nonce: nonce,
    generation: 1,
    tag: "bookings",
    host_contract: "screen-records.v1",
    install_id: "install_bookings",
    context_id: "ctx-1",
    digest: digestV1,
    display_session_key: "c".repeat(64),
    display_scope_key: "d".repeat(64),
    action_token: "e".repeat(64),
    tools: [],
    navigation: null,
    remote_images: [],
    operations: ["records.list"],
  });

  Object.defineProperty(document, "visibilityState", { value: "visible", configurable: true });
  const host = document.createElement("div");
  document.body.appendChild(host);
  const previousFetch = globalThis.fetch;

  async function mountAndRun(
    url: string,
    sourceKind: "private" | null,
    getServedDigest: () => string,
    body: (state: { detailCount: () => number; refreshes: string[] }) => Promise<void>,
  ) {
    win.happyDOM.setURL(url);
    const counts = { detail: 0 };
    const refreshes: string[] = [];
    globalThis.fetch = (async (input) => {
      const reqUrl = String(input);
      if (reqUrl.endsWith("/mount")) return makeMountResponse("b");
      if (reqUrl.endsWith("/api/app-installations/install_bookings")) {
        counts.detail += 1;
        return json(makeInstall(sourceKind, getServedDigest()));
      }
      if (reqUrl.includes("/revoke")) return json({ ok: true });
      throw new Error(`Unexpected fetch: ${reqUrl}`);
    }) as typeof fetch;

    const root = createRoot(host);
    try {
      await React.act(async () => {
        root.render(React.createElement(LocaleProvider, null, React.createElement(InstalledScreenOutlet, {
          installation: makeInstall(sourceKind, digestV1),
          contexts,
          contextId: "ctx-1",
          admitted: true,
          fallback: React.createElement("div", null, "fallback"),
          renderFailure: (failure, retry) => React.createElement(ScreenFailurePane, { failure, appName: "Bookings", onRetry: retry }),
          onRefreshScope: (reportedDigest) => {
            refreshes.push(reportedDigest);
            return true;
          },
        })));
      });
      for (let i = 0; i < 12 && !host.querySelector("iframe"); i += 1) await flush();
      assert(Boolean(host.querySelector("iframe")), `mount creates iframe for ${url}`);
      await body({ detailCount: () => counts.detail, refreshes });
    } finally {
      await React.act(async () => { root.unmount(); });
    }
  }

  try {
    assert(isSandboxDevSyncOrigin("demo-company.cadencecloud.app") === true, "demo-company is sandbox dev-sync origin");
    assert(isSandboxDevSyncOrigin("demo-company-staging.cadencecloud.app") === true, "demo-company canary is sandbox dev-sync origin");
    assert(isSandboxDevSyncOrigin("localhost") === true && isSandboxDevSyncOrigin("127.0.0.1") === true, "loopback hosts are dev-sync origins");
    assert(isSandboxDevSyncOrigin("acme.cadencecloud.app") === false, "ordinary production host does not poll by default");
    assert(isSandboxDevSyncOrigin("custom-sb.cadencecloud.app", "?dev_sync=1") === true, "explicit ?dev_sync=1 opts in custom sandbox");

    // 1. Sandbox origin (`demo-company`) + private mount detects digest advance on focus.
    let servedDigest = digestV1;
    await mountAndRun(
      "https://demo-company.cadencecloud.app/apps/bookings",
      "private",
      () => servedDigest,
      async ({ detailCount, refreshes }) => {
        await React.act(async () => { window.dispatchEvent(new win.Event("focus") as unknown as Event); });
        for (let i = 0; i < 10 && detailCount() === 0; i += 1) await flush();
        assert(detailCount() === 1, "first focus fetches private installation detail");
        assert(refreshes.length === 0, "matching digest does not trigger onRefreshScope");

        servedDigest = digestV2;
        await React.act(async () => { window.dispatchEvent(new win.Event("focus") as unknown as Event); });
        for (let i = 0; i < 10 && refreshes.length === 0; i += 1) await flush();
        assert(detailCount() === 2, "second focus re-checks private installation detail");
        assert(refreshes.includes(digestV2), "advanced digest triggers onRefreshScope with digestV2");
      },
    );

    // 2. Non-private installation (`source_kind: null`) on sandbox never fetches detail.
    await mountAndRun(
      "https://demo-company.cadencecloud.app/apps/bookings",
      null,
      () => digestV2,
      async ({ detailCount, refreshes }) => {
        await React.act(async () => { window.dispatchEvent(new win.Event("focus") as unknown as Event); });
        await React.act(async () => { document.dispatchEvent(new win.Event("visibilitychange") as unknown as Event); });
        await flush();
        assert(detailCount() === 0, "non-private records mount does not fetch installation detail");
        assert(refreshes.length === 0, "non-private records mount does not trigger dev-sync refresh");
      },
    );

    // 3. Ordinary production origin (`acme.cadencecloud.app`) + private mount never fetches detail.
    await mountAndRun(
      "https://acme.cadencecloud.app/apps/bookings",
      "private",
      () => digestV2,
      async ({ detailCount, refreshes }) => {
        await React.act(async () => { window.dispatchEvent(new win.Event("focus") as unknown as Event); });
        await React.act(async () => { document.dispatchEvent(new win.Event("visibilitychange") as unknown as Event); });
        await flush();
        assert(detailCount() === 0, "production host does not poll private installation detail");
        assert(refreshes.length === 0, "production host does not trigger dev-sync refresh");
      },
    );

    // 4. Custom sandbox (`?dev_sync=1`) respects paused private reads and triggers when allowed.
    await mountAndRun(
      "https://custom-sb.cadencecloud.app/apps/bookings?dev_sync=1",
      "private",
      () => digestV2,
      async ({ detailCount, refreshes }) => {
        pausePrivateReads();
        await React.act(async () => { window.dispatchEvent(new win.Event("focus") as unknown as Event); });
        await flush();
        assert(detailCount() === 0, "paused private reads block dev-sync installation detail fetch");

        allowPrivateReads();
        await React.act(async () => { window.dispatchEvent(new win.Event("focus") as unknown as Event); });
        for (let i = 0; i < 10 && refreshes.length === 0; i += 1) await flush();
        assert(detailCount() === 1, "custom sandbox with ?dev_sync=1 fetches detail when private reads allowed");
        assert(refreshes.includes(digestV2), "custom sandbox with ?dev_sync=1 triggers onRefreshScope");
      },
    );
  } finally {
    globalThis.fetch = previousFetch;
    host.remove();
  }

  console.log("screen dev-sync reload checks passed");
}

void main().catch((error: unknown) => {
  console.error(error);
  process.exit(1);
});
