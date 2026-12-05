/** CAD-2994: Wiki receipts must not reopen a retained Home Canvas. */
import type * as HappyDom from "happy-dom";
import type * as ReactModule from "react";
import type * as ReactDOMClient from "react-dom/client";
import type * as LocaleModule from "../src/lib/locale";
import type * as LocationModule from "../src/lib/useLocation";
import type * as RouterModule from "../src/lib/router";
import type * as PrivateSessionModule from "../src/lib/privateSession";
import type * as CanvasStoreModule from "../src/features/canvas/canvasStore";
import type * as WikiPathsModule from "../src/features/wiki/paths";
import type { IncomingDelivery } from "../src/features/canvas/incomingDelivery";

declare function require(name: string): unknown;
declare const process: { cwd(): string; exit(code: number): never };

function assert(value: unknown, message: string): asserts value {
  if (!value) throw new Error(message);
}

async function main() {
  const { Window } = require("happy-dom") as typeof HappyDom;
  const win = new Window({ url: "http://localhost/", settings: { disableIframePageLoading: true } });
  // happy-dom supplies the browser globals used by the mounted components.
  const globals = win as unknown as Record<string, unknown>;
  for (const name of ["window", "document", "location", "history", "Node", "Element", "HTMLElement", "HTMLInputElement", "HTMLButtonElement", "HTMLTextAreaElement", "HTMLSelectElement", "HTMLIFrameElement", "SVGElement", "navigator", "MutationObserver", "ResizeObserver", "KeyboardEvent", "MouseEvent", "PointerEvent", "Event", "CustomEvent", "DOMRect", "FormData", "localStorage", "sessionStorage", "CSS"])
    if (globals[name] !== undefined) Object.defineProperty(globalThis, name, { value: name === "window" ? win : globals[name], configurable: true, writable: true });
  for (const name of ["addEventListener", "removeEventListener", "dispatchEvent", "requestAnimationFrame", "cancelAnimationFrame", "getSelection"]) {
    const fn = globals[name];
    if (typeof fn === "function") Object.defineProperty(globalThis, name, { value: fn.bind(win), configurable: true, writable: true });
  }
  const { webcrypto } = require("crypto") as { webcrypto: Crypto };
  Object.defineProperty(globalThis, "crypto", { value: webcrypto, configurable: true });
  Object.defineProperty(globalThis, "IS_REACT_ACT_ENVIRONMENT", { value: true });
  const loader = require("module") as { prototype: { require: (this: unknown, id: string) => unknown } }, originalRequire = loader.prototype.require;
  loader.prototype.require = function (this: unknown, id: string) {
    if (id.endsWith(".css")) return {};
    if (id === "@hugeicons/core-free-icons") return new Proxy({}, { get: () => ({}) });
    if (id === "@hugeicons/react") return { HugeiconsIcon: () => null };
    if (id === "react-markdown") return { __esModule: true, default: () => null };
    if (id === "remark-gfm") return { __esModule: true, default: () => undefined };
    return originalRequire.call(this, id);
  };

  const React = require("react") as typeof ReactModule;
  const { createRoot } = require("react-dom/client") as typeof ReactDOMClient;
  const { LocaleProvider } = require("../src/lib/locale") as typeof LocaleModule;
  const { useHref, navigate } = require("../src/lib/useLocation") as typeof LocationModule;
  const { readLocation } = require("../src/lib/router") as typeof RouterModule;
  const { pausePrivateReads, allowPrivateReads } = require("../src/lib/privateSession") as typeof PrivateSessionModule;
  const { wikiHidesChatCanvas } = require("../src/features/wiki/paths") as typeof WikiPathsModule;
  const store = require("../src/features/canvas/canvasStore") as typeof CanvasStoreModule;
  const canvasModule = require("../src/features/canvas/CanvasDrawer") as { default: ReactModule.ComponentType<{ hosted?: boolean; hidden?: boolean }> };
  const paneModule = require("../src/features/wiki/AgentEmailPane") as { default: ReactModule.ComponentType<{ path: string; agentId: string; date?: string; navHref: (route: RouterModule.Route) => string }> };
  const { readFileSync } = require("fs") as { readFileSync(path: string, encoding: string): string };
  const CanvasDrawer = canvasModule.default;
  const AgentEmailPane = paneModule.default;
  const fixture: { date: string; list: { v: number; deliveries: IncomingDelivery[] }; evidence: unknown } = JSON.parse(readFileSync(`${process.cwd()}/tests/fixtures/agent-email-wiki.json`, "utf8"));
  const delivery = fixture.list.deliveries[0];
  assert(delivery?.subject && delivery.sender, "shared fixture has an email subject and sender");
  const agent = "ap_00000000-0000-4000-8000-000000000001";
  const folder = `/wiki/agents/${agent}/emails`;
  const proposalId = "0123456789abcdef0123456789abcdef";
  const requests: string[] = [];
  const json = (value: unknown) => new Response(JSON.stringify(value), { headers: { "Content-Type": "application/json" } });
  globalThis.fetch = (async (input: unknown) => {
    const url = new URL(String(input), "http://localhost");
    requests.push(url.pathname + url.search);
    if (url.pathname === "/api/incoming-deliveries") {
      assert(url.searchParams.get("agent_id") === agent, "mail list identifies the agent");
      return json(url.searchParams.get("date") === fixture.date ? fixture.list : { ...fixture.list, deliveries: [] });
    }
    if (url.pathname === `/api/incoming-deliveries/${delivery.endpoint_id}/${delivery.id}`)
      return json({ v: fixture.list.v, delivery, evidence: fixture.evidence, proposals: [{ id: proposalId }] });
    if (url.pathname.startsWith("/api/artifacts/")) return new Response("<p>Old artifact body</p>", { headers: { "Content-Type": "text/html" } });
    return new Response("{}", { status: 404 });
  }) as typeof fetch;

  // This is the same route seam as the shell: Wiki is route-owned and the
  // normal chat drawer remains mounted independently across navigation.
  function Harness() {
    const href = useHref();
    const { route } = readLocation(href.split("?")[0], href.includes("?") ? `?${href.split("?")[1]}` : "");
    const path = route.screen === "wiki" ? route.path ?? "" : "";
    const match = /^agents\/([^/]+)\/emails(?:\/(\d{4}-\d{2}-\d{2}))?$/.exec(path);
    const navHref = (next: RouterModule.Route) => next.screen === "wiki" ? `/wiki/${next.path}/` : "/";
    return React.createElement(React.Fragment, null,
      React.createElement("main", { "data-canvas-main": "" }, match
        ? React.createElement(AgentEmailPane, { key: path, path, agentId: match[1], date: match[2], navHref })
        : React.createElement("p", null, "Home chat")),
      React.createElement(CanvasDrawer, { hosted: true, hidden: wikiHidesChatCanvas(route, true) }));
  }

  const host = document.createElement("div");
  document.body.append(host);
  const root = createRoot(host);
  const flush = () => React.act(async () => {});
  const settle = async (condition: () => unknown, message: string) => {
    await flush();
    assert(condition(), message);
  };
  const click = async (element: Element | null, message: string) => {
    assert(element, message);
    await React.act(async () => { element.dispatchEvent(new MouseEvent("click", { bubbles: true, cancelable: true })); });
    await flush();
  };
  const button = (text: string) => Array.from(host.querySelectorAll("button")).find((el) => el.textContent?.trim() === text) ?? null;
  const go = async (url: string) => { await React.act(async () => { navigate(url); }); await flush(); };
  const drawer = () => document.querySelector("[data-canvas-drawer]");
  const artifact = { id: "art-html1", version: 1, kind: "html" as const, title: "Old supplier artifact", bytes: 24 };
  win.innerWidth = 1700;
  allowPrivateReads();
  store.resetCanvas("home-conversation", "home", "home");
  await React.act(async () => { root.render(React.createElement(LocaleProvider, null, React.createElement(Harness))); });
  await React.act(async () => { store.openArtifact(artifact); });
  await settle(() => drawer()?.textContent?.includes(artifact.title), "the Home artifact opens in Canvas");
  const readsBeforeWiki = requests.filter((request) => request.startsWith("/api/artifacts/")).length;
  await go(`${folder}/${fixture.date}/`);
  await settle(() => button("Open in Canvas"), "dated Wiki renders with the Home artifact still open");
  assert(!drawer(), "the open Home Canvas is hidden on dated Wiki");
  await go(`${folder}/2026-11-02/`);
  await settle(() => host.textContent?.includes("No visible emails on this date"), "another Wiki date loads");
  assert(!drawer(), "the open Home Canvas remains hidden on another date");
  assert(requests.filter((request) => request.startsWith("/api/artifacts/")).length === readsBeforeWiki, "email routes do not fetch the retained Home artifact");
  await go("/wiki/projects/notes.md/");
  await settle(() => drawer()?.textContent?.includes(artifact.title), "ordinary Wiki keeps the retained chat drawer available");
  await go("/");
  await settle(() => drawer()?.textContent?.includes(artifact.title), "the already-open Home artifact is restored on return");
  await click(drawer()?.querySelector('[aria-label="Close canvas"]') ?? null, "Home Canvas has a close control");
  assert(!drawer(), "closing Home Canvas hides the drawer but retains its tab");

  await go(`${folder}/${fixture.date}/`);
  await settle(() => button("Open in Canvas"), "dated Wiki email list renders its Open in Canvas button");
  const artifactReads = requests.filter((request) => request.startsWith("/api/artifacts/")).length;
  await click(button("Open in Canvas"), "Wiki email opens via its real button");
  await settle(() => drawer()?.textContent?.includes("Evidence unavailable."), "the actual receipt loads its evidence");
  assert(document.querySelectorAll("[data-canvas-drawer]").length === 1, "only one receipt drawer opens");
  assert(drawer()?.textContent?.includes(delivery.subject) && drawer()?.textContent?.includes(delivery.sender), "receipt shows the selected email");
  assert(!drawer()?.textContent?.includes(artifact.title), "the retained Home artifact is not shown in the Wiki receipt");
  assert(!drawer()?.textContent?.includes("Proposed actions") && !drawer()?.textContent?.includes("Review request"), "Wiki receipt does not offer proposal review");
  assert(!drawer()?.textContent?.includes(proposalId), "Wiki receipt does not expose the pending proposal");
  assert(!Array.from(drawer()?.querySelectorAll("button") ?? []).some((el) => /approve|reject|review|decision/i.test(el.textContent ?? "")), "Wiki receipt exposes no approval actions");
  assert(requests.filter((request) => request.startsWith("/api/artifacts/")).length === artifactReads, "opening the receipt does not fetch the retained artifact");

  await go(`${folder}/2026-11-02/`);
  await settle(() => host.textContent?.includes("No visible emails on this date"), "navigation while the receipt is open loads the next day");
  assert(!drawer(), "changing dates removes the receipt without reopening Home Canvas");

  const dateInput = host.querySelector<HTMLInputElement>('input[name="date"]');
  assert(dateInput, "mailbox has a date control");
  dateInput.value = fixture.date;
  await click(button("Show emails"), "the mailbox can submit a date with the receipt closed");
  await settle(() => location.pathname.includes(fixture.date) && button("Open in Canvas"), "submitting the original date restores its email list");
  await click(button("Open in Canvas"), "the receipt reopens");
  await settle(() => drawer()?.textContent?.includes("Evidence unavailable."), "receipt loaded before private reads pause");
  await React.act(async () => { pausePrivateReads(); });
  await flush();
  assert(!drawer(), "pausing private reads removes the receipt without opening another drawer");
  allowPrivateReads();
  await go("/");
  assert(!drawer(), "leaving Wiki does not open the retained chat drawer");
  await React.act(async () => { store.openArtifact(artifact); });
  await settle(() => drawer()?.textContent?.includes(artifact.title), "the original Home artifact remains reopenable");
  assert(!drawer()?.textContent?.includes(delivery.sender), "the Wiki receipt was not retained in chat Canvas");
  await React.act(async () => { store.openIncomingDelivery(delivery); });
  await settle(() => drawer()?.textContent?.includes(`Review request · ${proposalId}`), "normal chat delivery offers review of the same pending proposal");
  await React.act(async () => { root.unmount(); });
  console.log("wiki email canvas regression passed");
}

main().then(() => process.exit(0), (error) => { console.error(error); process.exit(1); });
