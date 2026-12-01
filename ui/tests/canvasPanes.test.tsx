/** One active Canvas view, including legacy placement hints and saved layouts. */
import type * as PrivateSessionModule from "../src/lib/privateSession";
declare function require(name: string): any;
declare const process: any;
export {};
function assert(value: unknown, why: string): asserts value {
  if (!value) throw new Error(why);
}
function equal(a: unknown, e: unknown, why: string) {
  if (JSON.stringify(a) !== JSON.stringify(e)) throw new Error(`${why}: expected ${JSON.stringify(e)}, got ${JSON.stringify(a)}`);
}

async function main() {
const { Window } = require("happy-dom");
const win = new Window({ url: "http://localhost/", settings: { disableIframePageLoading: true } });
for (const name of ["window", "document", "location", "Node", "Element", "HTMLElement", "HTMLInputElement", "HTMLButtonElement", "HTMLTextAreaElement", "HTMLSelectElement", "HTMLIFrameElement", "SVGElement", "navigator", "MutationObserver", "ResizeObserver", "KeyboardEvent", "MouseEvent", "PointerEvent", "Event", "CustomEvent", "DOMRect", "localStorage", "CSS"])
  if (win[name] !== undefined) Object.defineProperty(globalThis, name, { value: name === "window" ? win : win[name], configurable: true, writable: true });
for (const name of ["addEventListener", "removeEventListener", "dispatchEvent", "requestAnimationFrame", "cancelAnimationFrame", "getSelection"])
  Object.defineProperty(globalThis, name, { value: win[name].bind(win), configurable: true, writable: true });
Object.defineProperty(globalThis, "crypto", { value: require("crypto").webcrypto, configurable: true });
Object.defineProperty(globalThis, "IS_REACT_ACT_ENVIRONMENT", { value: true });
const loader = require("module"), originalRequire = loader.prototype.require;
loader.prototype.require = function (this: unknown, id: string) {
  if (id.endsWith(".css")) return {};
  if (id === "@hugeicons/core-free-icons") return new Proxy({}, { get: () => ({}) });
  if (id === "@hugeicons/react") return { HugeiconsIcon: () => null };
  return originalRequire.apply(this, arguments);
};
globalThis.fetch = (async () => new Response("{}", { status: 500 })) as typeof fetch;

const React = require("react") as typeof import("react");
const { createRoot } = require("react-dom/client") as typeof import("react-dom/client");
const CanvasDrawer = require("../src/features/canvas/CanvasDrawer").default;
const { LocaleProvider } = require("../src/lib/locale") as typeof import("../src/lib/locale");
const store = require("../src/features/canvas/canvasStore") as typeof import("../src/features/canvas/canvasStore");
const layoutLib = require("../src/features/canvas/canvasLayout") as typeof import("../src/features/canvas/canvasLayout");
const { resetPrivateSession, allowPrivateReads } = require("../src/lib/privateSession") as typeof PrivateSessionModule;
const { appViewId, appViewRef } = require("../src/features/canvas/appView") as typeof import("../src/features/canvas/appView");
const { parseViewRef } = require("../src/features/home/chatCards") as typeof import("../src/features/home/chatCards");
const { asEntry } = require("../src/features/home/thread") as typeof import("../src/features/home/thread");
const { feedParts } = require("../src/features/canvas/feed") as typeof import("../src/features/canvas/feed");

const fixture = (name: string): any => JSON.parse(require("fs").readFileSync(`${process.cwd()}/tests/fixtures/chat-cards/${name}.json`, "utf8"));
const raw = (n: string) => ({
  installId: "inst_crm", tag: "crm", contextId: "ctx_1", appLabel: "CRM",
  route: { section: "customers", view: "list", record_id: n, segment_id: null },
  title: `Customer ${n}`, href: `/apps/crm?install=inst_crm&ctx=ctx_1&crm=customers&record=${n}`,
});
const id = (n: string) => appViewId(appViewRef(raw(n))!);
const snap = () => store.canvasSnapshot();
const open = (...names: string[]) => names.forEach((n) => store.openAppView(raw(n)));
const fv = (n: string, placement?: any, turn = "t1") => ({ key: `view:${n}:${turn}`, ref: appViewRef(raw(n))!, ...(placement ? { placement } : {}), live: true, operatorTurn: true, turn });
const feed = (views: any[]) => store.feedCanvas({ conversation: "c1", surface: "home", composerKey: "k", cards: [], views, working: null, turn: null });
// A fresh canvas has nothing saved, unless the test is about what was saved.
const fresh = (conversation = "c1", keepSaved = false) => { if (!keepSaved) layoutLib.clearSavedLayouts(); store.resetCanvas(conversation, "k", "home"); };

equal(layoutLib.placementOf("beside"), "beside", "known placement remains readable");
equal([layoutLib.placementOf("floating"), layoutLib.placementOf(3)], [undefined, undefined], "unknown placement is ignored");

// ---- the contract fixtures (agenticos-v2 copies view-ref-placement.json) ----
const entry = (name: string) => { const e = asEntry({ seq: 1, ...fixture(name) }); assert(e, name); return e!; };
equal(parseViewRef(entry("view-ref-placement"))?.placement, "beside", "placement parses");
const unknown = parseViewRef(entry("view-ref-placement-unknown"));
assert(unknown && unknown.placement === undefined && unknown.title === "Ada Example", "an unknown placement is ignored: the card still opens");
equal(parseViewRef(entry("view-ref"))?.placement, undefined, "absent placement: today's model");
const extra = fixture("view-ref-placement");
extra.payload.url = "https://example.test/x";
equal(parseViewRef(asEntry({ seq: 1, ...extra })!), null, "other unknown keys are still refused");

// Explicit legacy placements still open every view, but focus only the newest.
fresh();
feed([fv("a")]);
feed([fv("b", "beside"), fv("c", "below")]);
equal([snap().tabs.length, snap().active, snap().layout.mode], [3, id("c"), "tabs"], "placement hints open tabs without splitting");
feed([fv("d", "tab", "t2")]);
equal([snap().active, snap().tabs.length], [id("d"), 4], "tab hint focuses its view");
store.focusTab(id("a"));
store.closeTab(id("b"));
equal(snap().active, id("a"), "closing a background tab preserves focus");
const cardEntry = (n: string, placement?: string) => asEntry({ seq: 1, role: "agent", kind: "view_ref", text: "Opened", payload: { v: 1, app: "crm", app_label: "CRM", install_id: "inst_crm", screen_tag: "crm", section: "customers", record_id: n, title: `Customer ${n}`, ...(placement ? { placement } : {}) } })!;
// feedParts carries the placement from the card.
const parts = feedParts([{ type: "view", key: "k1", entry: cardEntry("p", "below") } as any], 0, null);
equal(parts.views.map((v) => v.placement), ["below"], "the feed carries placement");

// Previously persisted split layouts must not return when the conversation opens.
globalThis.localStorage.setItem("cadence.canvas.layout.c1", JSON.stringify({ mode: "split", panes: [id("a"), id("b")], cols: 0.4, rows: 0.5 }));
fresh("c1", true);
open("a", "b");
equal([snap().layout.mode, snap().active], ["tabs", id("b")], "saved split opens as single active tab");
resetPrivateSession();
equal(globalThis.localStorage.getItem("cadence.canvas.layout.c1"), null, "changing identity clears cached legacy view IDs");
allowPrivateReads();

// ---- the real drawer ----
const click = async (n: HTMLElement) => { await React.act(async () => { n.dispatchEvent(new MouseEvent("click", { bubbles: true })); }); await settle(); };
const settle = () => React.act(async () => { for (let i = 0; i < 40; i++) await Promise.resolve(); });
const el = (root: ParentNode, sel: string) => root.querySelector(sel) as HTMLElement | null;
const all = (root: ParentNode, sel: string) => Array.from(root.querySelectorAll(sel)) as HTMLElement[];
const setWidth = async (w: number) => { (win as any).innerWidth = w; await React.act(async () => { window.dispatchEvent(new Event("resize")); }); await settle(); };
(win as any).innerWidth = 1700;
fresh("c1");
const hostEl = document.createElement("div");
document.body.append(hostEl);
const root = createRoot(hostEl);
await React.act(async () => {
  root.render(React.createElement(LocaleProvider, null, React.createElement("div", { "data-canvas-main": "" }, React.createElement("main", { className: "home-workspace" }, React.createElement("textarea", { id: "chat-box" }))), React.createElement(CanvasDrawer)));
});
await React.act(async () => { open("a", "b", "c"); });
await settle();
await React.act(async () => { store.focusTab(id("a")); });
await settle();
const pane = (n: string) => el(hostEl, `[data-pane="${id(n)}"]`);
for (const width of [1700, 1000, 500]) {
  await setWidth(width);
  assert(pane("a") && all(hostEl, ".cv-pane").length === 1, `${width}: one active view`);
  assert(!el(hostEl, "[data-layout-mode], [data-panes-saved], [data-zones], .cv-tab[draggable=true]"), `${width}: no layout or drag controls`);
}
const tabs = all(hostEl, '[role="tab"]');
await React.act(async () => { tabs[0].dispatchEvent(new KeyboardEvent("keydown", { key: "ArrowRight", bubbles: true, cancelable: true })); });
equal(snap().active, id("b"), "arrow key switches to the next tab");
assert(pane("b") && all(hostEl, ".cv-pane").length === 1, "switching shows only the selected view");
await click(all(hostEl, ".cv-tab-close")[1]);
assert(!snap().tabs.some((tab) => tab.id === id("b")), "close removes the selected view");

await React.act(async () => { root.unmount(); });
console.log("canvas panes tests passed");
}
main().then(() => process.exit(0), (e) => { console.error(e); process.exit(1); });
