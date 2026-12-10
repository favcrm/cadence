/**
 * CAD-3136: Active screen auto-reload when a private `screen-records.v1` app
 * installation digest advances out of band (e.g. via `private_app_dev_sync`).
 *
 * 1. For `source_kind: "private"` mounts, focus/visibility/poll detail checks
 *    ignore unchanged digests and invoke `onRefreshScope(nextDigest)` once the
 *    server digest advances.
 * 2. For non-private mounts (`source_kind: null`), no detail polling or focus
 *    checks run, leaving standard mounts untouched.
 */
import type * as HappyDom from "happy-dom";
import type * as ReactNs from "react";
import type * as ReactDomClient from "react-dom/client";
import type * as LocaleModule from "../src/lib/locale";
import type * as PrivateSessionModule from "../src/lib/privateSession";
import type { InstalledScreenOutlet as InstalledScreenOutletType } from "../src/features/workspace-apps/screen/ScreenHost";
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
  const { allowPrivateReads, resetPrivateSession } = require("../src/lib/privateSession") as typeof PrivateSessionModule;
  const { InstalledScreenOutlet } = require("../src/features/workspace-apps/screen/ScreenHost") as {
    InstalledScreenOutlet: typeof InstalledScreenOutletType;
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

  Object.defineProperty(document, "visibilityState", { value: "visible", configurable: true });
  const host = document.createElement("div");
  document.body.appendChild(host);
  const previousFetch = globalThis.fetch;

  try {
    // 1. Private `screen-records.v1` installation detects digest advance on focus and calls onRefreshScope.
    const counts = { detail: 0 };
    let servedDigest = digestV1;
    const refreshedDigests: string[] = [];

    globalThis.fetch = (async (input) => {
      const url = String(input);
      if (url.endsWith("/mount")) {
        return json({
          mount: `/api/app-screen/${"b".repeat(64)}`,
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
      }
      if (url.endsWith("/api/app-installations/install_bookings")) {
        counts.detail += 1;
        return json(makeInstall("private", servedDigest));
      }
      if (url.includes("/revoke")) return json({ ok: true });
      throw new Error(`Unexpected fetch: ${url}`);
    }) as typeof fetch;

    const root1 = createRoot(host);
    try {
      await React.act(async () => {
        root1.render(React.createElement(LocaleProvider, null, React.createElement(InstalledScreenOutlet, {
          installation: makeInstall("private", digestV1),
          contexts,
          contextId: "ctx-1",
          admitted: true,
          fallback: React.createElement("div", null, "fallback"),
          renderFailure: (failure, retry) => React.createElement(ScreenFailurePane, { failure, appName: "Bookings", onRetry: retry }),
          onRefreshScope: (reportedDigest) => {
            refreshedDigests.push(reportedDigest);
            return true;
          },
        })));
      });
      for (let i = 0; i < 12 && !host.querySelector("iframe"); i += 1) await flush();
      assert(Boolean(host.querySelector("iframe")), "private records mount creates iframe");

      // Focus while digest matches -> no scope refresh.
      const detailCount = () => counts.detail;
      await React.act(async () => { window.dispatchEvent(new win.Event("focus") as unknown as Event); });
      for (let i = 0; i < 10 && detailCount() === 0; i += 1) await flush();
      assert(detailCount() === 1, "first focus fetches private installation detail");
      assert(refreshedDigests.length === 0, "matching digest does not trigger onRefreshScope");

      // Focus after out-of-band dev-sync updates digest -> triggers onRefreshScope(digestV2).
      servedDigest = digestV2;
      await React.act(async () => { window.dispatchEvent(new win.Event("focus") as unknown as Event); });
      for (let i = 0; i < 10 && refreshedDigests.length === 0; i += 1) await flush();
      assert(detailCount() === 2, "second focus re-checks private installation detail");
      assert(refreshedDigests.includes(digestV2), "advanced digest triggers onRefreshScope with digestV2");
    } finally {
      await React.act(async () => { root1.unmount(); });
    }

    // 2. Non-private installation (`source_kind: null`) never polls installation detail.
    const publicCounts = { detail: 0 };
    const publicRefreshes: string[] = [];
    globalThis.fetch = (async (input) => {
      const url = String(input);
      if (url.endsWith("/mount")) {
        return json({
          mount: `/api/app-screen/${"f".repeat(64)}`,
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
      }
      if (url.includes("/api/app-installations/")) {
        publicCounts.detail += 1;
        return json(makeInstall(null, digestV2));
      }
      if (url.includes("/revoke")) return json({ ok: true });
      throw new Error(`Unexpected fetch: ${url}`);
    }) as typeof fetch;

    const root2 = createRoot(host);
    try {
      await React.act(async () => {
        root2.render(React.createElement(LocaleProvider, null, React.createElement(InstalledScreenOutlet, {
          installation: makeInstall(null, digestV1),
          contexts,
          contextId: "ctx-1",
          admitted: true,
          fallback: React.createElement("div", null, "fallback"),
          renderFailure: (failure, retry) => React.createElement(ScreenFailurePane, { failure, appName: "Bookings", onRetry: retry }),
          onRefreshScope: (reportedDigest) => {
            publicRefreshes.push(reportedDigest);
            return true;
          },
        })));
      });
      for (let i = 0; i < 12 && !host.querySelector("iframe"); i += 1) await flush();
      assert(Boolean(host.querySelector("iframe")), "non-private records mount creates iframe");

      await React.act(async () => { window.dispatchEvent(new win.Event("focus") as unknown as Event); });
      await React.act(async () => { document.dispatchEvent(new win.Event("visibilitychange") as unknown as Event); });
      await flush();
      assert(publicCounts.detail === 0, "non-private records mount does not fetch installation detail");
      assert(publicRefreshes.length === 0, "non-private records mount does not trigger dev-sync refresh");
    } finally {
      await React.act(async () => { root2.unmount(); });
    }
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
