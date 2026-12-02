/**
 * CAD-2103: the Browser tab in the agent canvas. The real drawer, panel and
 * store are mounted in happy-dom against a stateful fake of the board's
 * /api/browser routes, with a manual clock so polling is exact.
 */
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
for (const name of ["window", "document", "Node", "Element", "HTMLElement", "HTMLInputElement", "HTMLButtonElement", "HTMLTextAreaElement", "HTMLIFrameElement", "SVGElement", "navigator", "MutationObserver", "ResizeObserver", "Event", "MouseEvent", "KeyboardEvent", "location", "history", "sessionStorage", "localStorage"])
  Object.defineProperty(globalThis, name, { value: name === "window" ? win : win[name], configurable: true, writable: true });
for (const name of ["addEventListener", "removeEventListener", "requestAnimationFrame", "cancelAnimationFrame", "getSelection"])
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

// ---- manual clock ----
let now = Date.parse("2026-11-04T08:00:00Z");
Date.now = () => now;
const timers = new Map<number, { at: number; fn: () => void; every?: number }>();
let timerSeq = 0;
(globalThis as any).setTimeout = (fn: () => void, ms = 0) => {
  const id = ++timerSeq;
  timers.set(id, { at: now + ms, fn });
  return id;
};
(globalThis as any).clearTimeout = (id: number) => void timers.delete(id);
(globalThis as any).setInterval = (fn: () => void, ms = 0) => {
  const id = ++timerSeq;
  timers.set(id, { at: now + ms, fn, every: ms });
  return id;
};
(globalThis as any).clearInterval = (id: number) => void timers.delete(id);

const React = require("react") as typeof import("react");
const { createRoot } = require("react-dom/client") as typeof import("react-dom/client");
const CanvasDrawer = require("../src/features/canvas/CanvasDrawer").default;
const HomeComposer = require("../src/features/home/Composer").default as typeof import("../src/features/home/Composer").default;
const ComposerModelControls = require("../src/features/app-shell/chat/ComposerModelControls").default as typeof import("../src/features/app-shell/chat/ComposerModelControls").default;
const { BrowserCard, BrowserHeaderToggle } = require("../src/features/canvas/BrowserPanel") as typeof import("../src/features/canvas/BrowserPanel");
const { LocaleProvider } = require("../src/lib/locale") as typeof import("../src/lib/locale");
const canvasStore = require("../src/features/canvas/canvasStore") as typeof import("../src/features/canvas/canvasStore");
const store = require("../src/features/canvas/browserStore") as typeof import("../src/features/canvas/browserStore");
const client = require("../src/features/canvas/browserClient") as typeof import("../src/features/canvas/browserClient");

const settle = () => React.act(async () => { for (let i = 0; i < 40; i++) await Promise.resolve(); });
async function advance(ms: number) {
  const end = now + ms;
  for (;;) {
    let next: [number, { at: number; fn: () => void; every?: number }] | undefined;
    for (const e of timers) if (e[1].at <= end && (!next || e[1].at < next[1].at)) next = e;
    if (!next) break;
    now = Math.max(now, next[1].at);
    if (next[1].every) next[1].at = now + next[1].every;
    else timers.delete(next[0]);
    await React.act(async () => { next![1].fn(); });
    await settle();
  }
  now = end;
  await settle();
}

const masterTurn = () => (board.masterTurn ? { state: "working", message: "o1", summary: "working", since: 1, conversation: "cmaster" } : null);
// What the board's toast would be told.
const toasts: string[] = [];
store.onBrowserAlert((text) => toasts.push(text));

// ---- the board, stateful ----
const VIEWER = "https://live.viewer-example.test/session/TOKEN-9f3a1c?sig=SECRET-7d2e";
type Mode = "ok" | "unavailable" | "404" | "network" | "malformed";
const board = {
  mode: "ok" as Mode,
  body: { state: "none", signedIn: false, url: null, instructions: null } as Record<string, unknown>,
  gets: 0,
  views: 0,
  stops: 0,
  starts: 0,
  takeovers: 0,
  previews: 0,
  stopStatus: 200,
  startStatus: 200,
  takeoverStatus: 200,
  previewData: null as string | null,
  viewStatus: 200,
  viewUrl: VIEWER,
  stopHold: false,
  release: null as null | (() => void),
  getHang: false,
  viewHang: false,
  getHold: false,
  releaseGet: null as null | (() => void),
  viewHold: false,
  releaseView: null as null | (() => void),
  late: false,
  /** The member's turn in the history: 0 none, 1 open (a send and a tool call), 2 answered. */
  turn: 0,
  masterTurn: false,
  conversation: "c1",
};
globalThis.fetch = (async (input: unknown, init?: { method?: string; signal?: AbortSignal }) => {
  const url = new URL(String(input), "http://localhost");
  const method = init?.method ?? "GET";
  if (url.pathname === "/api/master/models" && method === "GET") {
    return Response.json({
      current: { model: "fixture/reasoning", effort: "low" },
      models: [{ id: "fixture/reasoning", label: "Fixture Reasoning", efforts: ["low", "high"] }],
      efforts: ["low", "high"],
    });
  }
  if (url.pathname === "/api/browser" && method === "GET") {
    board.gets++;
    equal(url.searchParams.get("conversation"), board.conversation, "the read names the conversation in view");
    if (board.getHang) await new Promise<void>((_, reject) => init?.signal?.addEventListener("abort", () => reject(new Error("aborted"))));
    if (board.getHold) {
      // The answer is what the board said when it was asked, however late it lands.
      const snap = JSON.stringify(board.body);
      board.getHold = false;
      await new Promise<void>((resolve) => { board.releaseGet = resolve; });
      return new Response(snap, { status: 200 });
    }
    if (board.mode === "404") return new Response("{}", { status: 404 });
    if (board.mode === "network") throw new TypeError("network down");
    if (board.mode === "malformed") return new Response(JSON.stringify({ state: "weird" }), { status: 200 });
    if (board.mode === "unavailable") return new Response(JSON.stringify({ state: "unavailable" }), { status: 200 });
    return new Response(JSON.stringify(board.body), { status: 200 });
  }
  if (url.pathname === "/api/browser/view" && method === "POST") {
    board.views++;
    if (board.viewHang) await new Promise<void>((_, reject) => init?.signal?.addEventListener("abort", () => reject(new Error("aborted"))));
    if (board.viewHold) await new Promise<void>((resolve) => { board.releaseView = resolve; });
    if (board.viewStatus === 409) return new Response(JSON.stringify({ error: "not_in_handoff" }), { status: 409 });
    return new Response(JSON.stringify({ url: board.viewUrl }), { status: board.viewStatus });
  }
  if (url.pathname === "/api/browser/stop" && method === "POST") {
    board.stops++;
    if (board.stopHold) await new Promise<void>((resolve) => { board.release = resolve; });
    if (board.stopStatus === 503) return new Response(JSON.stringify({ error: "provider_unavailable" }), { status: 503 });
    board.body = { state: "ended", signedIn: false, url: null, instructions: null };
    return new Response(JSON.stringify({ status: "stopped" }), { status: 200 });
  }
  if (url.pathname === "/api/browser/start" && method === "POST") {
    board.starts++;
    if (board.startStatus === 404) return new Response("{}", { status: 404 });
    if (board.startStatus === 429) {
      return new Response(JSON.stringify({ error: { code: "session_limit", message: "Limit reached", quota: { active: 2, limit: 2 } } }), { status: 429 });
    }
    const raw = (init as { body?: string } | undefined)?.body;
    const reqUrl = raw ? (JSON.parse(raw) as { url?: string }).url ?? null : null;
    board.body = { state: "handoff", signedIn: true, url: reqUrl, instructions: "Started by you.", quota: { active: 1, limit: 2 } };
    return new Response(JSON.stringify(board.body), { status: 200 });
  }
  if (url.pathname === "/api/browser/handoff" && method === "POST") {
    board.takeovers++;
    if (board.takeoverStatus === 404) return new Response("{}", { status: 404 });
    board.body = { ...board.body, state: "handoff", signedIn: true, instructions: "Taken over by you." };
    return new Response(JSON.stringify(board.body), { status: 200 });
  }
  if (url.pathname === "/api/browser/preview" && method === "GET") {
    board.previews++;
    if (!board.previewData) return new Response(null, { status: 204 });
    return new Response(JSON.stringify({ url: board.body.url ?? "https://portal.example.test", data: board.previewData, mimeType: "image/jpeg" }), { status: 200 });
  }
  if (url.pathname === "/api/threads/master/stream") {
    const body = new ReadableStream<Uint8Array>({ start(controller) {
      controller.enqueue(new TextEncoder().encode(`event: master\ndata: ${JSON.stringify({ alias: "master", live: true, turn: masterTurn(), queue: [] })}\n\n`));
      init?.signal?.addEventListener("abort", () => controller.close(), { once: true });
    } });
    return new Response(body, { headers: { "Content-Type": "text/event-stream" } });
  }
  if (url.pathname === "/api/threads/master") {
    const thread = { id: "cmaster", alias: "master", created: "", updated: "" };
    return new Response(JSON.stringify({ thread, entries: [{ seq: 1, role: "operator", kind: "message", text: "hello", message: "o1" }], cursor: 1, more_before: false, more_after: false }), { status: 200, headers: { "Content-Type": "application/json" } });
  }
  if (url.pathname === "/api/agents") return new Response(JSON.stringify({ daemon: "reachable", agents: [{ alias: "master", state: "idle" }], totals: null, by_issue: {} }), { status: 200 });
  if (url.pathname === "/api/master/state") return new Response(JSON.stringify({ alias: "master", provider: "fixture", endpoint_kind: "fixture", live: true, turn: masterTurn(), queue: [] }), { status: 200 });
  if (url.pathname === "/api/member-assistant/state") {
    return new Response(JSON.stringify({ conversation_id: "cm1", assistant: { org: "o", sub: "u", assistant_id: "a", alias: "assistant", conversation_id: "cm1", state: "ready", bootstrap_state: null } }), { status: 200 });
  }
  if (url.pathname === "/api/member-assistant/history") {
    const entries: Record<string, unknown>[] = [
      { seq: 1, role: "member", kind: "message", text: "compare the suppliers", message: "m1" },
      { seq: 2, role: "agent", kind: "artifact", text: "", message: "m1", payload: { id: "art-html1", version: 1, kind: "html", title: "Supplier comparison", bytes: 12 } },
      { seq: 3, role: "agent", kind: "turn_result", text: "Done.", message: "m1" },
    ];
    if (board.turn > 0) {
      entries.push({ seq: 7, role: "member", kind: "message", text: "look it up", message: "m3" }, { seq: 8, role: "agent", kind: board.turn === 4 ? "assistant_text" : "tool_call", text: "browser: open", message: "m3" });
      if (board.turn === 2) entries.push({ seq: 9, role: "agent", kind: "turn_result", text: "Done, take over.", message: "m3" });
      // 3: the turn goes on with one more step and still no answer.
      if (board.turn === 3) entries.push({ seq: 10, role: "agent", kind: "tool_call", text: "browser: read", message: "m3" });
    }
    if (board.late) {
      // A second turn the person started, whose artifact arrives after the chat mounted.
      entries.push(
        { seq: 4, role: "member", kind: "message", text: "and the other one", message: "m2" },
        { seq: 5, role: "agent", kind: "artifact", text: "", message: "m2", payload: { id: "art-late1", version: 1, kind: "html", title: "Late artifact", bytes: 12 } },
        { seq: 6, role: "agent", kind: "turn_result", text: "Done again.", message: "m2" },
      );
    }
    const rows = entries.map(({ seq, ...entry }) => ({ ...entry, id: `csrid_fixture_${seq}` }));
    return new Response(JSON.stringify({
      conversation: { id: "cm1", alias: "assistant" },
      entries: rows,
      cursor: "csc1_fixture_forward",
      before_cursor: "csc1_fixture_before",
      more_before: false,
      more_after: false,
    }), { status: 200 });
  }
  if (url.pathname.startsWith("/api/artifacts/")) {
    return new Response("<p>hello</p>", { status: 200, headers: { "Content-Type": "text/html" } });
  }
  throw new Error(`Unexpected request ${method} ${url.pathname}`);
}) as typeof fetch;

const el = (root: ParentNode, sel: string) => root.querySelector(sel) as HTMLElement | null;
const all = (root: ParentNode, sel: string) => Array.from(root.querySelectorAll(sel)) as HTMLElement[];
const click = async (n: HTMLElement) => { await React.act(async () => { n.dispatchEvent(new MouseEvent("click", { bubbles: true })); }); await settle(); };
const esc = async (n: HTMLElement) => { await React.act(async () => { n.dispatchEvent(new KeyboardEvent("keydown", { key: "Escape", bubbles: true, cancelable: true })); }); await settle(); };

async function mount() {
  const hostEl = document.createElement("div");
  document.body.append(hostEl);
  const root = createRoot(hostEl);
  await React.act(async () => {
    root.render(React.createElement(LocaleProvider, null, React.createElement("div", { "data-thread": "" }, React.createElement(BrowserCard)), React.createElement(CanvasDrawer)));
  });
  await settle();
  return { host: hostEl, unmount: async () => { await React.act(async () => { root.unmount(); }); hostEl.remove(); } };
}
function reset(over: Partial<typeof board> = {}) {
  timers.clear();
  Object.assign(board, { mode: "ok", body: { state: "none", signedIn: false, url: null, instructions: null }, gets: 0, views: 0, stops: 0, starts: 0, takeovers: 0, previews: 0, stopStatus: 200, startStatus: 200, takeoverStatus: 200, previewData: null, stopHold: false, release: null, late: false, turn: 0, masterTurn: false, getHang: false, viewHang: false, getHold: false, releaseGet: null, viewHold: false, releaseView: null, viewStatus: 200, viewUrl: VIEWER, conversation: "c1" }, over);
  toasts.length = 0;
  store.resetBrowser();
  canvasStore.resetCanvas("c1", "home", "home");
  (win as any).innerWidth = 1600;
}
async function start(body: Record<string, unknown>, mode: Mode = "ok") {
  reset({ body, mode });
  const m = await mount();
  await React.act(async () => { store.feedBrowser("c1"); });
  await settle();
  return m;
}
const tab = (m: { host: HTMLElement }) => el(m.host, "#bz-tab");
const panel = (m: { host: HTMLElement }) => el(m.host, "#bz-panel");
const openTab = async (_m: { host: HTMLElement }) => {
  await React.act(async () => { store.openBrowser(); });
  await settle();
};
const drawer = (m: { host: HTMLElement }) => el(m.host, "[data-canvas-drawer]");
const text = (n: HTMLElement | null) => n?.textContent ?? "";
const btn = (m: { host: HTMLElement }, act: string) => el(m.host, `[data-bz-act="${act}"]`);

// ===== the contract's shapes =====
equal(client.parseBrowserRead({ state: "unavailable" }), { kind: "unavailable" }, "unavailable parses");
equal(client.parseBrowserRead({ state: "handoff", signedIn: true, url: "https://a.test/", instructions: "x" }), { kind: "session", session: { state: "handoff", signedIn: true, url: "https://a.test/", instructions: "x" } }, "a handoff parses");
for (const bad of [null, "x", { state: "open" }, { state: "active", url: 3 }, { state: "active", signedIn: "yes" }, {}]) {
  equal(client.parseBrowserRead(bad), null, `malformed ${JSON.stringify(bad)} is refused, not invented`);
}

// ===== a board with no browser offers no tab at all =====
for (const mode of ["unavailable", "404", "network", "malformed"] as const) {
  const m = await start({ state: "active", url: "https://a.test/" }, mode);
  equal(store.tabVisible(store.browserSnapshot()), false, `${mode}: no tab`);
  await React.act(async () => { canvasStore.openArtifact({ id: "art-html1", version: 1, kind: "html", title: "Doc", bytes: 12 }); });
  await settle();
  assert(drawer(m), `${mode}: the drawer still opens for an artifact`);
  assert(!tab(m) && !el(m.host, ".cv-tabs"), `${mode}: with no Browser tab and one artifact there is no strip`);
  assert(!el(m.host, ".bz-card"), `${mode}: no thread card`);
  equal(board.gets, 1, `${mode}: one read`);
  await advance(60_000);
  if (mode === "network" || mode === "malformed") {
    assert(board.gets >= 2, `${mode}: a board that has not answered is tried again, slowly (${board.gets} reads)`);
    assert(board.gets <= 3, `${mode}: and not quickly (${board.gets} reads a minute on)`);
  } else {
    equal(board.gets, 1, `${mode}: a definite answer is not asked again`);
    // Not by a new thread entry or a running turn either.
    await React.act(async () => { store.watchBrowser(true); await store.refreshBrowser(); });
    await advance(10_000);
    await React.act(async () => { store.watchBrowser(false); });
    equal(board.gets, 1, `${mode}: no read at all, whatever the host says`);
  }
  await m.unmount();
}

// ===== none and ended keep the tab, with their empty states, and do not poll =====
for (const [state, words] of [["none", "No browser session"], ["ended", "Session ended"]] as const) {
  const m = await start({ state, url: null });
  assert(store.tabVisible(store.browserSnapshot()), `${state}: the tab stays`);
  await React.act(async () => { canvasStore.openArtifact({ id: "art-html1", version: 1, kind: "html", title: "Doc", bytes: 12 }); });
  await settle();
  assert(tab(m), `${state}: the Browser tab is in the strip`);
  assert(tab(m)!.querySelector("svg") && tab(m)!.querySelector(".bz-dot") && tab(m)!.querySelector(".sr-only")?.textContent === "Browser", `${state}: icon-only tab retains an accessible name and status`);
  await click(tab(m)!);
  assert(text(panel(m)).includes(words), `${state}: says "${words}": ${text(panel(m))}`);
  assert(!el(m.host, "[data-bz-dock]"), `${state}: no actions`);
  await advance(60_000);
  equal(board.gets, 1, `${state}: no polling`);
  await m.unmount();
}
// The thread card is absent for `none` and present once there is a session.
{
  const m = await start({ state: "none" });
  assert(!el(m.host, ".bz-card"), "no card for an empty tab");
  board.body = { state: "active", signedIn: false, url: "https://portal.example.test/orders", instructions: null };
  await React.act(async () => { await store.refreshBrowser(); });
  await settle();
  assert(el(m.host, ".bz-card"), "a session brings the card");
  board.body = { state: "ended", signedIn: false, url: null, instructions: null };
  await React.act(async () => { await store.refreshBrowser(); });
  await settle();
  assert(!el(m.host, ".bz-card"), "an ended session leaves no card under the live turn");
  await m.unmount();
}

// ===== "drafting" belongs to the document being changed, not to any running turn =====
{
  const m = await start({ state: "none" });
  const doc = { id: "art-html1", version: 1, kind: "html" as const, title: "Doc", bytes: 12 };
  await React.act(async () => { canvasStore.openArtifact(doc); });
  await settle();
  const feed = async (updating: string[]) => {
    await React.act(async () => {
      canvasStore.feedCanvas({ conversation: "c1", surface: "home", composerKey: "home", cards: [{ key: "art-html1@1", ref: doc, live: false, operatorTurn: false, turn: "t0" }], working: { turn: "t1", updating }, turn: "t1" });
    });
    await settle();
  };
  const buttons = () => Array.from(m.host.querySelectorAll<HTMLButtonElement>(".cv-tools button")).filter((b) => ["Download", "Ask to change"].includes(b.textContent ?? ""));
  await feed([]);
  assert(!el(m.host, "[data-canvas-working]"), "a turn elsewhere draws no bar on this document");
  assert(text(el(m.host, ".artbadge")!) === "ready", "and it reads ready");
  assert(buttons().length === 2 && buttons().every((b) => !b.disabled), "and Download and Ask to change stay enabled");
  await feed(["art-html1"]);
  assert(el(m.host, "[data-canvas-working]"), "a version on its way draws the bar");
  assert(text(el(m.host, ".artbadge")!) === "drafting", "and it reads drafting");
  assert(buttons().every((b) => b.disabled), "and both wait for it");
  await m.unmount();
}

// ===== polling starts with a live session and stops when it ends =====
{
  assert(store.pollDelay({ ...store.browserSnapshot(), conversation: "c1", availability: "available", session: { state: "none", signedIn: false, url: null, instructions: null }, stop: "idle" }) === null, "none does not poll");
  const m = await start({ state: "active", signedIn: false, url: "https://portal.example.test/orders", instructions: null });
  equal(board.gets, 1, "the first read");
  await advance(3000);
  equal(board.gets, 2, "an active session is read again");
  await advance(6000);
  equal(board.gets, 4, "and keeps being read");
  board.body = { state: "ended", signedIn: false, url: null, instructions: null };
  await advance(3000);
  equal(board.gets, 5, "the read that finds it ended is the last");
  await advance(30_000);
  equal(board.gets, 5, "an ended session is not polled");
  await m.unmount();
}

// ===== a takeover: the board notices the live view's Done control =====
{
  const m = await start({ state: "handoff", signedIn: false, url: "https://login.supplier-example.test/sign-in", instructions: "Please sign in." });
  await openTab(m);
  assert(text(panel(m)).includes("Needs you"), "handoff reads Needs you");
  const before = board.gets;
  await advance(2000);
  assert(board.gets === before + 1, "a takeover is polled at its own pace");
  assert(!text(panel(m)).includes("Finish"), "there is no Finish button: the live view's own Done control ends a takeover");
  assert(!all(m.host, "button").some((b) => /finish|request/i.test(b.textContent ?? "")), "and no control to request a takeover");
  // Open the live view, then the provider reports the takeover over.
  await click(btn(m, "view")!);
  const frame = el(m.host, "iframe[data-bz-frame]") as HTMLIFrameElement;
  assert(frame && frame.getAttribute("src") === VIEWER, "the live view frames exactly the URL the board returned");
  await React.act(async () => { frame.dispatchEvent(new win.Event("load")); });
  await settle();
  assert(!text(panel(m)).includes("in control"), "a loaded cross-origin frame proves nothing about control, and the panel does not claim it");
  assert(!el(m.host, ".bz-viewer-bar") && !el(m.host, ".bz-addr"), "an open live view has no bar of ours and no address line: the viewer has its own");
  assert(btn(m, "view")?.getAttribute("aria-label") === "Open live view again", "and a small control to open it again stays available while a frame shows");
  board.body = { state: "active", signedIn: true, url: "https://portal.example.test/orders", instructions: null };
  await advance(2000);
  assert(el(m.host, "iframe[data-bz-frame]") === frame, "when the board sees the takeover over, an open frame stays: the same node");
  assert(text(panel(m)).includes("Reading") && !text(panel(m)).includes("Handed back") && !text(panel(m)).includes("You had control"), "now reading, with no notice about it");
  await advance(3000);
  assert(board.gets > before, "an active session carries on being polled");
  await m.unmount();
}

// ===== Stop: confirms only when signed in or during a takeover =====
{
  const m = await start({ state: "active", signedIn: false, url: "https://portal.example.test/orders" });
  await openTab(m);
  board.stopHold = true; // hold the request: a hung page
  await click(btn(m, "stop")!);
  equal(board.stops, 1, "unsigned active: Stop goes straight to the board, no confirm");
  assert(!btn(m, "go"), "no confirm shown");
  assert(text(el(m.host, "[data-bz-dock]")).includes("Stopping…"), "it shows stopping in progress while the request hangs");
  assert(el(m.host, "[data-bz-dock] button")!.getAttribute("aria-busy") === "true" && !!el(m.host, "[data-bz-dock] .btn-spin"), "with a spinner on the button");
  await advance(65_000);
  assert(!/\d+ s\b/.test(text(el(m.host, "[data-bz-dock]"))), `and no elapsed counter: ${text(el(m.host, "[data-bz-dock]"))}`);
  assert(board.gets > 2, "a stop in progress is polled");
  await React.act(async () => { board.release!(); });
  await settle();
  assert(text(panel(m)).includes("Session ended"), "stopped: the session ended");
  await m.unmount();
}
for (const body of [
  { state: "active", signedIn: true, url: "https://portal.example.test/orders" },
  { state: "handoff", signedIn: false, url: "https://login.supplier-example.test/sign-in", instructions: "Sign in." },
]) {
  const m = await start(body);
  await openTab(m);
  await click(btn(m, "stop")!);
  equal(board.stops, 0, `${body.state}/${body.signedIn}: Stop asks first`);
  assert(btn(m, "go") && btn(m, "keep"), "with Stop session and Keep it running");
  assert(text(el(m.host, "[data-bz-dock]")).length < 90 && !el(m.host, "[data-bz-dock] p"), "in one short line");
  // Esc cancels the confirm and does not close the canvas.
  await esc(btn(m, "keep")!);
  assert(!btn(m, "go"), "Esc cancels the confirm");
  assert(drawer(m), "and the first Esc leaves the canvas open");
  await click(btn(m, "stop")!);
  await click(btn(m, "keep")!);
  equal(board.stops, 0, "Keep it running stops nothing");
  // 503: not stopped.
  board.stopStatus = 503;
  await click(btn(m, "stop")!);
  await click(btn(m, "go")!);
  equal(board.stops, 1, "confirmed: the board is asked");
  equal(toasts, ["Couldn't stop the session. It may still be running."], "a 503 is a toast: not stopped");
  assert(!text(panel(m)).includes("Session ended") && btn(m, "stop"), "never as ended, and Stop is there to try again");
  toasts.length = 0;
  await m.unmount();
}

// ===== closing the panel or hiding the tab never ends the session =====
{
  const m = await start({ state: "active", signedIn: true, url: "https://portal.example.test/orders" });
  await React.act(async () => { canvasStore.openArtifact({ id: "art-html1", version: 1, kind: "html", title: "Doc", bytes: 12 }); });
  await settle();
  await click(tab(m)!);
  assert(!el(m.host, "[data-canvas-drawer] .cv-pane:not([hidden])"), "the Browser tab is in front");
  await click(el(m.host, '[aria-label="Close canvas"]')!);
  assert(!drawer(m), "the drawer closes");
  equal(board.stops, 0, "closing stops nothing");
  equal(store.browserSnapshot().session?.state, "active", "the session is still active");
  await click(el(m.host, ".bz-card")!);
  assert(drawer(m) && tab(m), "the thread card reopens it on the Browser tab");
  await click(el(m.host, '[aria-label="Hide Browser tab. The session keeps running."]')!);
  assert(!tab(m), "the x hides the tab");
  equal(board.stops, 0, "hiding stops nothing");
  const reads = board.gets;
  await advance(3000);
  assert(board.gets > reads, "the hidden session is still watched");
  await click(el(m.host, ".bz-card")!);
  assert(tab(m), "the card brings the tab back");
  await m.unmount();
}

// ===== artifact state survives switching to the Browser tab and back =====
{
  const m = await start({ state: "none" });
  await React.act(async () => { canvasStore.openArtifact({ id: "art-html1", version: 1, kind: "html", title: "Doc", bytes: 12 }); });
  await settle();
  const pane = el(m.host, ".cv-pane")!;
  const source = all(m.host, ".cv-view button")[1];
  await click(source);
  assert(source.getAttribute("aria-pressed") === "true", "HTML source view chosen");
  await click(tab(m)!);
  assert(pane.hidden, "the artifact pane is hidden, not unmounted");
  await click(all(m.host, '[role="tab"]')[0]);
  assert(el(m.host, ".cv-pane") === pane && !pane.hidden, "the same pane comes back");
  assert(all(m.host, ".cv-view button")[1].getAttribute("aria-pressed") === "true", "with the HTML view as left");
  await m.unmount();
}

// ===== the viewer URL is a bearer credential =====
{
  const m = await start({ state: "handoff", signedIn: false, url: "https://login.supplier-example.test/sign-in", instructions: "Sign in." });
  await openTab(m);
  equal(board.views, 0, "no viewer URL is fetched until the person asks");
  await advance(10_000);
  equal(board.views, 0, "not by polling either");
  await click(btn(m, "view")!);
  equal(board.views, 1, "fetched once, on the click");
  const frame = el(m.host, "iframe[data-bz-frame]")!;
  assert(frame.getAttribute("src") === VIEWER, "the frame holds it");
  assert(frame.getAttribute("sandbox") === "allow-scripts allow-same-origin allow-forms", "in a sandboxed frame");
  const where = [
    JSON.stringify(store.browserSnapshot()),
    JSON.stringify(canvasStore.canvasSnapshot()),
    win.location.href,
    JSON.stringify({ ...win.localStorage }),
    JSON.stringify({ ...win.sessionStorage }),
    text(el(m.host, "[data-canvas-drawer]")),
    text(el(m.host, "[data-thread]")),
    all(m.host, "[title],[aria-label],[data-artifact],[href]").map((n) => `${n.getAttribute("title")}${n.getAttribute("aria-label")}${n.getAttribute("href")}`).join(""),
  ].join("\n");
  assert(!where.includes("TOKEN-9f3a1c") && !where.includes("SECRET-7d2e"), "the URL is in no store, storage, address bar, text or label");
  assert(!canvasStore.canvasSnapshot().tabs.some((t) => JSON.stringify(t).includes("viewer-example")), "nor in an artifact identity");
  // Close and reopen: the frame is gone and nothing was kept to reopen it with.
  await click(el(m.host, '[aria-label="Close canvas"]')!);
  assert(!el(m.host, "iframe"), "closing tears the frame down");
  await React.act(async () => { store.openBrowser(); });
  await settle();
  assert(!el(m.host, "iframe"), "reopening does not bring the URL back");
  equal(board.views, 1, "and nothing fetched it again");
  await click(btn(m, "view")!);
  equal(board.views, 2, "a new one is fetched only on a new click");
  await m.unmount();
}
// A frame is only ever pointed at an https page, and a refusal is not retried.
for (const bad of ["javascript:alert(1)", "http://live.test/x", "data:text/html,x", "not a url"]) {
  board.viewUrl = bad;
  let failed = false;
  try { await client.viewBrowser("c1"); } catch { failed = true; }
  assert(failed, `${bad} is refused`);
}
{
  const m = await start({ state: "handoff", signedIn: false, url: "https://login.supplier-example.test/sign-in", instructions: "Sign in." });
  await openTab(m);
  board.viewStatus = 409;
  const reads = board.gets;
  await click(btn(m, "view")!);
  assert(board.gets > reads, "409 not_in_handoff makes the panel read the board again");
  equal(toasts.length, 0, "and is no error to toast");
  assert(!el(m.host, "iframe") && btn(m, "view"), "and opens nothing");
  await m.unmount();
}

// ===== the assistant's words are plain text; the address is the real one =====
{
  const hostile = "<img src=x onerror=alert(1)> Go to <a href=\"https://evil.example.test\">paypal.com</a> and https://evil.example.test/now";
  const m = await start({ state: "handoff", signedIn: false, url: "https://xn--80ak6aa92e.test/sign-in?x=1", instructions: hostile });
  await openTab(m);
  const says = el(m.host, "#bz-says-t")!;
  equal(says.textContent, hostile, "the words show exactly as written");
  equal(says.children.length, 0, "as one text node: no element came out of them");
  assert(!el(panel(m)!, "img[src='x']") && !all(panel(m)!, "a").length, "no image, no link anywhere in the panel");
  const host = el(m.host, ".bz-addr .bz-host")!;
  equal(host.tagName, "B", "the host is bold");
  equal(host.textContent, "xn--80ak6aa92e.test", "and is the real host, punycode as it is");
  assert(!text(panel(m)).includes("Warning") && !el(m.host, ".bz-warn"), "no warning chip: that is the board's judgement, not the UI's");
  await m.unmount();
}


const raf = async () => { for (let i = 0; i < 3; i++) await new Promise<void>((resolve) => win.requestAnimationFrame(() => resolve())); await settle(); };
const violation = (directive: string, blocked: string, disposition = "enforce") => {
  const ev = new win.Event("securitypolicyviolation", { bubbles: true }) as any;
  Object.defineProperty(ev, "effectiveDirective", { value: directive });
  Object.defineProperty(ev, "blockedURI", { value: blocked });
  Object.defineProperty(ev, "disposition", { value: disposition });
  document.dispatchEvent(ev);
};

// ===== a frame the board's CSP refuses is an error now, and the retry is fresh =====
{
  const m = await start({ state: "handoff", signedIn: false, url: "https://login.supplier-example.test/sign-in", instructions: "Sign in." });
  await openTab(m);
  await click(btn(m, "view")!);
  assert(el(m.host, "iframe[data-bz-frame]"), "the frame is up, still loading");
  await React.act(async () => {
    violation("frame-src", VIEWER);
  });
  await settle();
  assert(!el(m.host, "iframe"), "a frame-src violation tears the frame down without waiting for a load");
  equal(toasts.length, 1, "and says so, once, as a toast");
  assert(btn(m, "view") && text(btn(m, "view")) === "Open live view", "back to Open live view");
  await click(btn(m, "view")!);
  equal(board.views, 2, "the retry fetches a fresh URL; the refused one is not reused");
  await m.unmount();
}

// ===== a failed read during a takeover keeps the frame, and nothing remounts it =====
{
  const m = await start({ state: "handoff", signedIn: false, url: "https://login.supplier-example.test/sign-in", instructions: "Sign in." });
  await openTab(m);
  await click(btn(m, "view")!);
  const frame = el(m.host, "iframe[data-bz-frame]")!;
  board.mode = "network";
  await advance(2000);
  assert(el(m.host, "iframe[data-bz-frame]") === frame, "one failed poll leaves the very same frame in place");
  assert(text(el(m.host, ".bz-badge")).includes("Can't load") && toasts.length === 0, "and says so in the state label, with no toast for one failed poll");
  assert(!text(el(m.host, ".bz-card")).includes("Open Browser"), "a stale read does not advertise a handoff");
  assert(btn(m, "stop"), "Stop is still there");
  board.mode = "ok";
  await advance(2000);
  assert(el(m.host, "iframe[data-bz-frame]") === frame, "recovery does not remount it either");
  equal(board.views, 1, "no second viewer URL was fetched without a click");
  assert(!text(el(m.host, ".bz-badge")).includes("Can't load"), "the label clears");
  assert(text(el(m.host, ".bz-card")).includes("Open Browser"), "a confirmed handoff offers Open Browser again");
  await m.unmount();
}

// ===== once a session has been live, unavailable and 404 are failed reads =====
for (const mode of ["404", "unavailable"] as const) {
  const m = await start({ state: "active", signedIn: true, url: "https://portal.example.test/orders" });
  await openTab(m);
  board.mode = mode;
  await advance(3000);
  assert(store.tabVisible(store.browserSnapshot()), `${mode} after a live session: the tab stays`);
  assert(btn(m, "stop"), `${mode}: so does Stop`);
  assert(text(el(m.host, ".bz-badge")).includes("Can't load") && toasts.length === 0, `${mode}: the state label says so, and one failed poll is no toast`);
  const reads = board.gets;
  await advance(6000);
  assert(board.gets > reads, `${mode}: and polling carries on`);
  equal(toasts, ["Can't load the browser state."], `${mode}: three failures in a row are told once`);
  await advance(9000);
  equal(toasts.length, 1, `${mode}: and not again while it stays down`);
  board.mode = "ok";
  await advance(3000);
  assert(!text(el(m.host, ".bz-badge")).includes("Can't load"), `${mode}: recovers`);
  await m.unmount();
}

// ===== a 503 on Stop during a takeover keeps the normal actions, and clears with the phase =====
{
  const m = await start({ state: "handoff", signedIn: false, url: "https://login.supplier-example.test/sign-in", instructions: "Sign in." });
  await openTab(m);
  await click(btn(m, "view")!);
  board.stopStatus = 503;
  await click(btn(m, "stop")!);
  await click(btn(m, "go")!);
  equal(toasts, ["Couldn't stop the session. It may still be running."], "the failure is a toast");
  assert(btn(m, "view"), "Open live view again is still offered");
  assert(el(m.host, "iframe[data-bz-frame]"), "and the live view was not destroyed by the failed stop");
  assert(btn(m, "stop"), "with Stop there to try again");
  board.body = { state: "active", signedIn: false, url: "https://portal.example.test/orders", instructions: null };
  await advance(2000);
  equal(store.browserSnapshot().stop, "idle", "a phase change clears the old failure");
  await m.unmount();
}

// ===== a read that was already in flight cannot undo a confirmed stop =====
{
  const m = await start({ state: "active", signedIn: false, url: "https://portal.example.test/orders" });
  await openTab(m);
  board.getHold = true;
  await advance(3000); // the poll asks; the board answers "active", late
  board.stopHold = true;
  await click(btn(m, "stop")!);
  board.body = { state: "ended", signedIn: false, url: null, instructions: null };
  await React.act(async () => { board.release!(); });
  await settle();
  assert(text(panel(m)).includes("Session ended"), "the stop landed");
  await React.act(async () => { board.releaseGet!(); });
  await settle();
  assert(text(panel(m)).includes("Session ended") && !btn(m, "stop"), "the late 'active' answer does not bring the session or Stop back");
  await m.unmount();
}
// ... nor can an answer for the conversation that was just left.
{
  const m = await start({ state: "active", signedIn: false, url: "https://portal.example.test/orders" });
  board.getHold = true;
  await advance(3000);
  board.conversation = "c2";
  board.body = { state: "none", signedIn: false, url: null, instructions: null };
  await React.act(async () => { store.feedBrowser("c2"); });
  await settle();
  await React.act(async () => { board.releaseGet!(); });
  await settle();
  equal(store.browserSnapshot().session?.state, "none", "the old conversation's late answer is dropped");
  await m.unmount();
}

// ===== a view request overtaken by the end of the takeover opens nothing =====
{
  const m = await start({ state: "handoff", signedIn: false, url: "https://login.supplier-example.test/sign-in", instructions: "Sign in." });
  await openTab(m);
  board.viewHold = true;
  await click(btn(m, "view")!);
  board.body = { state: "active", signedIn: true, url: "https://portal.example.test/orders", instructions: null };
  await advance(2000);
  // ... and a second takeover begins before the old request answers.
  board.body = { state: "handoff", signedIn: false, url: "https://login.supplier-example.test/again", instructions: "Again." };
  await advance(3000);
  equal(store.browserSnapshot().session?.state, "handoff", "the board is asking again");
  await React.act(async () => { board.releaseView!(); });
  await settle();
  assert(!el(m.host, "iframe[data-bz-frame]"), "the URL that arrives after its takeover ended is never framed, even into the next one");
  await m.unmount();
}

// ===== hiding the tab does not close the drawer over an artifact =====
{
  const m = await start({ state: "active", signedIn: false, url: "https://portal.example.test/orders" });
  await React.act(async () => { canvasStore.openArtifact({ id: "art-html1", version: 1, kind: "html", title: "Doc", bytes: 12 }); canvasStore.closeDrawer(); });
  await settle();
  await React.act(async () => { store.openBrowser(); });
  await settle();
  assert(drawer(m) && !canvasStore.canvasSnapshot().open, "the Browser tab alone opened the drawer");
  await click(el(m.host, '[aria-label="Hide Browser tab. The session keeps running."]')!);
  assert(drawer(m), "hiding it leaves the artifact on screen");
  await m.unmount();
}

// ===== a long instruction is plain text in one place, and the frame has none of our words =====
{
  const long = "Please sign in. ".repeat(40);
  const m = await start({ state: "handoff", signedIn: false, url: "https://login.supplier-example.test/sign-in", instructions: long });
  await React.act(async () => { canvasStore.openArtifact({ id: "art-html1", version: 1, kind: "html", title: "Doc", bytes: 12 }); });
  await settle();
  await click(tab(m)!);
  equal(el(m.host, "#bz-says-t")!.textContent, long, "a long instruction shows whole, scrolled by the page and never clamped behind a button");
  assert(text(el(m.host, ".bz-says small")) === "Your assistant:", "attributed to the assistant");
  assert(!all(m.host, "button").some((x) => /show (all|less)/i.test(x.textContent ?? "")), "with no Show all");
  assert(!/check where you are|Last page the assistant read|can be wrong/.test(text(panel(m))), "and no caution paragraph or address block");
  await click(btn(m, "view")!);
  assert(!el(m.host, "#bz-says-t") && !el(m.host, ".bz-says"), "in the live view the instructions are the viewer's to show");
  await m.unmount();
}
{
  const m = await start({ state: "active", signedIn: false, url: "https://portal.example.test/orders" });
  await React.act(async () => { canvasStore.openArtifact({ id: "art-html1", version: 1, kind: "html", title: "Doc", bytes: 12 }); });
  await settle();
  await click(tab(m)!);
  board.stopHold = true;
  const stopBtn = btn(m, "stop")!;
  await React.act(async () => { stopBtn.focus(); });
  await click(stopBtn);
  await React.act(async () => { board.release!(); });
  await settle();
  equal(document.activeElement?.id, "bz-tab", "after a stop the focus is on the tab, not the page");
  await m.unmount();
}

// ===== the frame is never the board's own origin =====
{
  const real = (globalThis as any).location;
  Object.defineProperty(globalThis, "location", { value: { origin: "https://board.test" }, configurable: true, writable: true });
  board.viewUrl = "https://board.test/anything";
  let refused = false;
  try { await client.viewBrowser("c1"); } catch { refused = true; }
  Object.defineProperty(globalThis, "location", { value: real, configurable: true, writable: true });
  board.viewUrl = VIEWER;
  assert(refused, "a viewer URL on the board's own origin is refused");
}

// ===== a confirmed identity change drops the tabs and the session =====
{
  const m = await start({ state: "active", signedIn: false, url: "https://portal.example.test/orders" });
  await React.act(async () => { canvasStore.openArtifact({ id: "art-html1", version: 1, kind: "html", title: "Private title", bytes: 12 }); });
  await settle();
  const { resetPrivateSession, allowPrivateReads } = require("../src/lib/privateSession") as typeof import("../src/lib/privateSession");
  await React.act(async () => { resetPrivateSession(); allowPrivateReads(); });
  await settle();
  equal(canvasStore.canvasSnapshot().tabs.length, 0, "artifact tabs and their titles are gone");
  equal(store.browserSnapshot().conversation, null, "and the Browser tab's conversation");
  await m.unmount();
}


// ===== only an enforced frame-src violation for the viewer's origin counts =====
{
  const m = await start({ state: "handoff", signedIn: false, url: "https://login.supplier-example.test/sign-in", instructions: "Sign in." });
  await openTab(m);
  await click(btn(m, "view")!);
  const frame = el(m.host, "iframe[data-bz-frame]")!;
  for (const [what, ...args] of [
    ["another directive", "script-src", VIEWER, "enforce"],
    ["another origin", "frame-src", "https://elsewhere.example.test/x", "enforce"],
    ["a report-only policy", "frame-src", VIEWER, "report"],
    ["no blocked URI", "frame-src", "inline", "enforce"],
  ] as const) {
    await React.act(async () => { violation(args[0], args[1], args[2]); });
    await settle();
    assert(el(m.host, "iframe[data-bz-frame]") === frame, `${what} does not tear the frame down`);
  }
  await React.act(async () => { violation("frame-src", VIEWER, "enforce"); });
  await settle();
  assert(!el(m.host, "iframe"), "an enforced frame-src violation for the viewer does");
  await m.unmount();
}

// ===== neutral wording; a finished load does not cancel the frame timeout; reopen keeps the old frame =====
{
  const m = await start({ state: "handoff", signedIn: false, url: "https://login.supplier-example.test/sign-in", instructions: "Sign in." });
  await openTab(m);
  await click(btn(m, "view")!);
  const first = el(m.host, "iframe[data-bz-frame]")!;
  await React.act(async () => { first.dispatchEvent(new win.Event("load")); });
  await settle();
  await advance(30_000);
  assert(el(m.host, "iframe[data-bz-frame]") === first, "a frame that loaded is not reported as failed 20 s later");
  assert(!/blank|Done|control/.test(text(panel(m))), "no standing hint about a blank view, and no promise of a Done control");
  // A failed reopen keeps what the person has.
  board.viewStatus = 500;
  await click(btn(m, "view")!);
  assert(el(m.host, "iframe[data-bz-frame]") === first, "a failed reopen leaves the old frame in place");
  equal(toasts, ["Couldn't open the live view."], "and says so in a toast");
  // A reopen in flight keeps it too, and the new URL replaces it.
  board.viewStatus = 200;
  board.viewHold = true;
  await click(btn(m, "view")!);
  assert(el(m.host, "iframe[data-bz-frame]") === first, "while the new URL is fetched the old frame stays");
  await React.act(async () => { board.releaseView!(); });
  await settle();
  const second = el(m.host, "iframe[data-bz-frame]")!;
  assert(second && second !== first, "the new URL gets a fresh frame");
  await m.unmount();
}

// ===== Enter on Open live view can never become Stop =====
{
  const m = await start({ state: "handoff", signedIn: false, url: "https://login.supplier-example.test/sign-in", instructions: "Sign in." });
  await openTab(m);
  const viewBtn = btn(m, "view")!;
  await React.act(async () => { viewBtn.focus(); });
  board.body = { state: "active", signedIn: true, url: "https://portal.example.test/orders", instructions: null };
  await advance(2000);
  const stopNow = btn(m, "stop")!;
  assert(stopNow && stopNow !== viewBtn, "Stop is a different node from the Open live view the person was on");
  assert(document.activeElement !== stopNow, "focus never carries onto Stop");
  await React.act(async () => { (document.activeElement as HTMLElement)?.dispatchEvent(new MouseEvent("click", { bubbles: true })); });
  await settle();
  equal(board.stops, 0, "an Enter or Space that lands after the takeover ended stops nothing");
  await m.unmount();
}

// ===== focus: rescue only a removed control, once, never from chat =====
{
  const m = await start({ state: "active", signedIn: false, url: "https://portal.example.test/orders" });
  await React.act(async () => { canvasStore.openArtifact({ id: "art-html1", version: 1, kind: "html", title: "Doc", bytes: 12 }); });
  await settle();
  await click(tab(m)!);
  const composer = document.createElement("textarea");
  document.body.append(composer);
  const stopBtn = btn(m, "stop")!;
  await React.act(async () => { stopBtn.focus(); });
  await React.act(async () => { composer.focus(); });
  board.stopHold = true;
  await click(stopBtn);
  await React.act(async () => { board.release!(); });
  await settle();
  assert(document.activeElement === composer, "focus that moved to the chat is left there when the control goes");
  await advance(9000);
  assert(document.activeElement === composer, "and stays there through every later poll");
  // The person clicks bare page, and the panel re-renders for some other reason:
  // the control they once held is not a claim on focus any more.
  await React.act(async () => { composer.blur(); });
  assert(document.activeElement === document.body, "focus is on the bare page");
  board.body = { state: "none", signedIn: false, url: null, instructions: null };
  await React.act(async () => { await store.refreshBrowser(); });
  await settle();
  assert(document.activeElement === document.body, "a later re-render does not pull it into the panel");
  composer.remove();
  await m.unmount();
}
{
  // A control removed while focus is elsewhere, and the platform said nothing
  // about focus leaving (no blur, no focusout): the focus that is somewhere is left alone.
  const m = await start({ state: "active", signedIn: false, url: "https://portal.example.test/orders" });
  await React.act(async () => { canvasStore.openArtifact({ id: "art-html1", version: 1, kind: "html", title: "Doc", bytes: 12 }); });
  await settle();
  await click(tab(m)!);
  const composer = document.createElement("textarea");
  document.body.append(composer);
  const stopBtn = btn(m, "stop")!;
  await React.act(async () => { stopBtn.focus(); });
  const mute = (e: Event) => e.stopImmediatePropagation();
  for (const type of ["blur", "focusout"]) win.document.addEventListener(type, mute, true);
  await React.act(async () => { composer.focus(); });
  for (const type of ["blur", "focusout"]) win.document.removeEventListener(type, mute, true);
  // The stop fails: the dock swaps its controls and a retry would be the rescue's target.
  board.stopHold = true;
  board.stopStatus = 503;
  await React.act(async () => { store.requestStop(); });
  await React.act(async () => { board.release!(); });
  await settle();
  assert(!stopBtn.isConnected && btn(m, "stop"), "the Stop button was replaced");
  assert(document.activeElement === composer, "and focus stayed where the person had put it, not on the retry");
  composer.remove();
  await m.unmount();
}
{
  // The same control removed with nowhere else to go: the tab, or with no strip the heading.
  const m = await start({ state: "active", signedIn: false, url: "https://portal.example.test/orders" });
  await openTab(m);
  assert(!tab(m), "this path has no tab strip (the thread-card path)");
  const stopBtn = btn(m, "stop")!;
  await React.act(async () => { stopBtn.focus(); });
  board.stopHold = true;
  await click(stopBtn);
  await React.act(async () => { board.release!(); });
  await settle();
  equal(document.activeElement?.id, "bz-heading", "with no tab the panel's heading takes the focus, not the page");
  equal(el(m.host, "#bz-panel")!.getAttribute("aria-labelledby"), "bz-heading", "and the panel is labelled by something that exists");
  await m.unmount();
}
{
  // After the removal the claim is spent: a later poll does not pull focus back.
  const m = await start({ state: "active", signedIn: false, url: "https://portal.example.test/orders" });
  await openTab(m);
  const stopBtn = btn(m, "stop")!;
  await React.act(async () => { stopBtn.focus(); });
  board.stopHold = false;
  await click(stopBtn);
  await settle();
  equal(document.activeElement?.id, "bz-heading", "rescued once");
  const sink = document.createElement("button");
  document.body.append(sink);
  await React.act(async () => { sink.focus(); });
  await React.act(async () => { sink.blur(); });
  board.body = { state: "none", signedIn: false, url: null, instructions: null };
  await advance(9000);
  assert(document.activeElement !== el(m.host, "#bz-heading"), "a spent claim never takes focus again");
  sink.remove();
  await m.unmount();
}

// ===== the retry is a rescue target only for focus that was lost =====
{
  const m = await start({ state: "handoff", signedIn: false, url: "https://login.supplier-example.test/sign-in", instructions: "Sign in." });
  await openTab(m);
  await click(btn(m, "view")!);
  const frame = el(m.host, "iframe[data-bz-frame]")!;
  const composer = document.createElement("textarea");
  document.body.append(composer);
  await React.act(async () => { frame.focus(); });
  const mute = (e: Event) => e.stopImmediatePropagation();
  for (const type of ["blur", "focusout"]) win.document.addEventListener(type, mute, true);
  await React.act(async () => { composer.focus(); });
  for (const type of ["blur", "focusout"]) win.document.removeEventListener(type, mute, true);
  await React.act(async () => { violation("frame-src", VIEWER, "enforce"); });
  await settle();
  assert(!frame.isConnected && btn(m, "view"), "the refused frame is gone and a retry is offered");
  assert(document.activeElement === composer, "focus that was elsewhere is not pulled onto the retry");
  composer.remove();
  await m.unmount();
}
{
  // ... and focus that was on the frame itself is.
  const m = await start({ state: "handoff", signedIn: false, url: "https://login.supplier-example.test/sign-in", instructions: "Sign in." });
  await openTab(m);
  await click(btn(m, "view")!);
  const frame = el(m.host, "iframe[data-bz-frame]")!;
  await React.act(async () => { frame.focus(); });
  await React.act(async () => { violation("frame-src", VIEWER, "enforce"); });
  await settle();
  assert(document.activeElement === btn(m, "view"), "focus lost with the frame goes to the retry");
  await m.unmount();
}

// ===== closing the last artifact keeps the Browser tab, and a live view in it =====
{
  const m = await start({ state: "handoff", signedIn: false, url: "https://login.supplier-example.test/sign-in", instructions: "Sign in." });
  await React.act(async () => { canvasStore.openArtifact({ id: "art-html1", version: 1, kind: "html", title: "Doc", bytes: 12 }); });
  await settle();
  await click(tab(m)!);
  await click(btn(m, "view")!);
  const frame = el(m.host, "iframe[data-bz-frame]")!;
  await click(tab(m)!.closest(".cv-tab")!.previousElementSibling!.querySelector(".cv-tab-close") as HTMLElement);
  equal(canvasStore.canvasSnapshot().tabs.length, 0, "the artifact tab is closed");
  assert(drawer(m), "the drawer stays");
  assert(el(m.host, "iframe[data-bz-frame]") === frame, "with the live view undisturbed");
  await raf();
  assert(document.activeElement !== document.body, "and focus did not fall to the page when the tab it was on went");
  await m.unmount();
}
// ... but with no session there is nothing to keep it open for.
{
  const m = await start({ state: "none" });
  await React.act(async () => { canvasStore.openArtifact({ id: "art-html1", version: 1, kind: "html", title: "Doc", bytes: 12 }); });
  await settle();
  await click(el(m.host, ".cv-tab-close")!);
  assert(!drawer(m), "closing the last artifact with no session closes the drawer; it does not leave an empty Browser panel");
  await m.unmount();
}
// ... also when the Browser tab was behind the artifact.
{
  const m = await start({ state: "active", signedIn: false, url: "https://portal.example.test/orders" });
  await React.act(async () => { canvasStore.openArtifact({ id: "art-html1", version: 1, kind: "html", title: "Doc", bytes: 12 }); });
  await settle();
  assert(!store.browserSnapshot().focused, "the artifact is in front");
  await click(el(m.host, ".cv-tab-close")!);
  assert(drawer(m) && panel(m) && !panel(m)!.hidden, "closing it leaves the Browser tab showing");
  await m.unmount();
}

// ===== the thread card names only the real host =====
{
  const m = await start({ state: "handoff", signedIn: false, url: "https://accounts.google.com@evil.example.test/signin", instructions: "Sign in." });
  const card = el(m.host, ".bz-card")!;
  assert(card && !text(card).includes("google"), `the card does not show the userinfo: ${text(card)}`);
  assert(text(card).includes("evil.example.test"), "it shows the host the page is really on");
  await React.act(async () => { board.body = { state: "handoff", signedIn: false, url: `https://${"a".repeat(60)}.example.test/x`, instructions: "Sign in." }; await store.refreshBrowser(); });
  await settle();
  const hostEl = el(m.host, ".bz-card .bz-card-host")!;
  equal(text(hostEl), `${"a".repeat(60)}.example.test`, "the card carries the whole host, on a line of its own");
  equal(hostEl.getAttribute("title"), `${"a".repeat(60)}.example.test`, "with the full host as its title");
  assert(!text(el(m.host, ".bz-card .artmeta")!).includes("example"), "and the words before it never share its line (a real browser checks the width)");
  await openTab(m);
  assert(!text(panel(m)).includes("google"), "nor does the panel");
  await m.unmount();
}

// ===== a takeover being stopped no longer asks anything of the person, and its frame is inert =====
{
  const m = await start({ state: "handoff", signedIn: false, url: "https://login.supplier-example.test/sign-in", instructions: "Sign in." });
  await openTab(m);
  board.stopHold = true;
  await click(btn(m, "stop")!);
  await click(btn(m, "go")!);
  assert(!el(m.host, "#bz-says-t") && el(m.host, "[data-bz-dock] .btn-spin"), "no frame: the panel no longer asks for a takeover, and the dock shows the stop");
  await React.act(async () => { board.release!(); });
  await settle();
  await m.unmount();
}
{
  const m = await start({ state: "handoff", signedIn: false, url: "https://login.supplier-example.test/sign-in", instructions: "Sign in." });
  await openTab(m);
  await click(btn(m, "view")!);
  board.stopHold = true;
  board.stopStatus = 503;
  await click(btn(m, "stop")!);
  await click(btn(m, "go")!);
  const viewer = el(m.host, ".bz-viewer")!;
  assert(viewer.hasAttribute("inert"), "while stopping, the frame is inert");
  await React.act(async () => { board.release!(); });
  await settle();
  assert(!el(m.host, ".bz-viewer")!.hasAttribute("inert"), "a failed stop restores it");
  await m.unmount();
}

// ===== a hung request fails instead of stopping the polling for good =====
{
  const m = await start({ state: "handoff", signedIn: false, url: "https://login.supplier-example.test/sign-in", instructions: "Sign in." });
  await openTab(m);
  board.getHang = true;
  await advance(2000);
  const reads = board.gets;
  await advance(10_000);
  assert(text(el(m.host, ".bz-badge")).includes("Can't load"), "a GET that never answers is reported as a failed read");
  board.getHang = false;
  board.body = { state: "active", signedIn: true, url: "https://portal.example.test/orders", instructions: null };
  await advance(4000);
  assert(board.gets > reads, "and polling goes on");
  equal(store.browserSnapshot().session?.state, "active", "so the handback is noticed after all");
  await m.unmount();
}
{
  const m = await start({ state: "handoff", signedIn: false, url: "https://login.supplier-example.test/sign-in", instructions: "Sign in." });
  await openTab(m);
  board.viewHang = true;
  await click(btn(m, "view")!);
  await advance(15_000);
  equal(toasts, ["Couldn't open the live view."], "a view request that never answers ends as a toast");
  assert(btn(m, "view") && !el(m.host, "iframe"), "back to Open live view");
  await m.unmount();
}

// ===== an unchanged answer changes nothing =====
{
  const m = await start({ state: "active", signedIn: false, url: "https://portal.example.test/orders" });
  const before = store.browserSnapshot();
  await advance(9000);
  assert(store.browserSnapshot() === before, "polls that find nothing new leave the store's state as it was");
  board.body = { state: "active", signedIn: true, url: "https://portal.example.test/orders", instructions: null };
  await advance(3000);
  assert(store.browserSnapshot() !== before && store.browserSnapshot().session?.signedIn === true, "a real change still lands");
  await m.unmount();
}

// ===== Esc outside the panel does not leave a confirm waiting =====
{
  const m = await start({ state: "active", signedIn: true, url: "https://portal.example.test/orders" });
  await openTab(m);
  await click(btn(m, "stop")!);
  equal(store.browserSnapshot().stop, "confirm", "confirm is up");
  await React.act(async () => { document.body.dispatchEvent(new KeyboardEvent("keydown", { key: "Escape", bubbles: true, cancelable: true })); });
  await settle();
  assert(!drawer(m), "Esc with focus outside the panel closes the drawer");
  equal(store.browserSnapshot().stop, "idle", "and the confirm does not wait for the next opening");
  await m.unmount();
}

// ===== the tab, the card and the feed =====
{
  // A takeover brings a hidden tab back.
  const m = await start({ state: "active", signedIn: false, url: "https://portal.example.test/orders" });
  await openTab(m);
  await React.act(async () => { store.hideBrowser(); });
  assert(!store.tabVisible(store.browserSnapshot()), "hidden");
  board.body = { state: "handoff", signedIn: false, url: "https://login.supplier-example.test/sign-in", instructions: "Sign in." };
  await advance(3000);
  assert(store.tabVisible(store.browserSnapshot()), "a new takeover request unhides the tab");
  await m.unmount();
}
{
  // The artifact card says "in canvas" only when the artifact is what the canvas shows.
  const ArtifactCard = require("../src/features/canvas/ArtifactCard").default;
  const m = await start({ state: "active", signedIn: false, url: "https://portal.example.test/orders" });
  const entry = { seq: 2, role: "agent", kind: "artifact", text: "", message: "m1", payload: { id: "art-html1", version: 1, kind: "html", title: "Doc", bytes: 12 } };
  const cardHost = document.createElement("div");
  document.body.append(cardHost);
  const cardRoot = createRoot(cardHost);
  await React.act(async () => { cardRoot.render(React.createElement(LocaleProvider, null, React.createElement(ArtifactCard, { entry }))); });
  await React.act(async () => { canvasStore.openArtifact({ id: "art-html1", version: 1, kind: "html", title: "Doc", bytes: 12 }); });
  await settle();
  assert(text(cardHost).includes("in canvas"), "the artifact in front reads in canvas");
  await click(tab(m)!);
  assert(!text(cardHost).includes("in canvas"), "with the Browser tab in front it does not");
  await React.act(async () => { cardRoot.unmount(); });
  cardHost.remove();
  await m.unmount();
}
{
  // The feed's auto-open takes the front from the Browser tab, except during a takeover.
  const live = (id: string, turn: string) => ({ key: `${id}@1`, ref: { id, version: 1, kind: "html" as const, title: id, bytes: 1 }, live: true, operatorTurn: true, turn });
  const m = await start({ state: "active", signedIn: false, url: "https://portal.example.test/orders" });
  await openTab(m);
  assert(store.browserSnapshot().focused, "the Browser tab is in front");
  await React.act(async () => { canvasStore.feedCanvas({ conversation: "c1", surface: "home", composerKey: "home", cards: [live("art-aaa", "t1")], working: null, turn: "t1" }); });
  await settle();
  assert(!store.browserSnapshot().focused, "a new artifact auto-opening takes the front while the assistant is reading");
  await m.unmount();
}
{
  // ... but not off a takeover: the person is mid-sign-in and the frame stays up.
  const live = (id: string, turn: string) => ({ key: `${id}@1`, ref: { id, version: 1, kind: "html" as const, title: id, bytes: 1 }, live: true, operatorTurn: true, turn });
  const m = await start({ state: "handoff", signedIn: false, url: "https://login.supplier-example.test/sign-in", instructions: "Sign in." });
  await openTab(m);
  await click(btn(m, "view")!);
  const frame = el(m.host, "iframe[data-bz-frame]")!;
  await React.act(async () => { canvasStore.feedCanvas({ conversation: "c1", surface: "home", composerKey: "home", cards: [live("art-bbb", "t2")], working: null, turn: "t2" }); });
  await settle();
  assert(store.browserSnapshot().focused && el(m.host, "iframe[data-bz-frame]") === frame && !panel(m)!.hidden, "an artifact that arrives mid-takeover does not hide the live view");
  assert(canvasStore.canvasSnapshot().tabs.some((t) => t.id === "art-bbb"), "it is still there as a tab");
  await click(el(m.host, '[role="tab"]')!);
  assert(!store.browserSnapshot().focused, "and a person's click on it does switch");
  await m.unmount();
}
{
  // everLive belongs to a conversation: another one that says 404 has no browser.
  const m = await start({ state: "active", signedIn: false, url: "https://portal.example.test/orders" });
  assert(store.browserSnapshot().everLive, "this conversation has had a live session");
  board.conversation = "c2";
  board.mode = "404";
  await React.act(async () => { store.feedBrowser("c2"); });
  await settle();
  assert(!store.tabVisible(store.browserSnapshot()) && !store.browserSnapshot().everLive, "the next conversation starts with none of it");
  await m.unmount();
}

// ===== the real Home path: MemberChat -> feedBrowser + useCanvasFeed -> drawer =====
{
  reset({ body: { state: "active", signedIn: false, url: "https://portal.example.test/orders", instructions: null }, conversation: "cm1" });
  const MemberChat = require("../src/features/home/MemberChat").default;
  const hostEl = document.createElement("div");
  document.body.append(hostEl);
  const root = createRoot(hostEl);
  await React.act(async () => {
    root.render(React.createElement(LocaleProvider, null, React.createElement(MemberChat, { scope: "s1:u1", readOnly: false, onOpenIssue: () => undefined }), React.createElement(CanvasDrawer)));
  });
  for (let i = 0; i < 6; i++) await advance(1000);
  assert(board.gets >= 1, "the member chat reads the browser for its conversation (cm1)");
  equal(store.browserSnapshot().conversation, "cm1", "through the explicit wiring");
  equal(canvasStore.canvasSnapshot().conversation, "cm1", "and feeds the canvas the same conversation");
  const bzCard = el(hostEl, ".bz-card");
  assert(bzCard, "the thread has the Browser card");
  const artCard = el(hostEl, '[data-kind="artifact"]');
  assert(artCard, "and the artifact card");
  await click(artCard as HTMLElement);
  assert(drawer({ host: hostEl }) && canvasStore.canvasSnapshot().tabs.length === 1, "an artifact card opens the canvas in the member chat now");
  assert(el(hostEl, "#bz-tab"), "with the Browser tab beside it");
  await click(el(hostEl, "#bz-tab")!);
  assert(!el(hostEl, "#bz-panel")!.hasAttribute("hidden"), "which shows the session");
  const polls = board.gets;
  await advance(9000);
  assert(board.gets > polls, "an active session is polled while the chat is on screen");
  await React.act(async () => { root.unmount(); });
  hostEl.remove();
  const after = board.gets;
  await advance(30_000);
  equal(board.gets, after, "leaving the chat stops the polling");
}


// ===== the bearer URL is loaded once: Stop, a 503 and a failed read never remount the frame =====
{
  const m = await start({ state: "handoff", signedIn: false, url: "https://login.supplier-example.test/sign-in", instructions: "Sign in." });
  await openTab(m);
  await click(btn(m, "view")!);
  const frame = el(m.host, "iframe[data-bz-frame]")!;
  const same = (why: string) => assert(el(m.host, "iframe[data-bz-frame]") === frame && frame.isConnected, `the very same frame node ${why}`);
  await click(btn(m, "stop")!);
  same("while the stop confirm is up");
  board.stopHold = true;
  board.stopStatus = 503;
  await click(btn(m, "go")!);
  same("while the stop is in flight");
  assert(frame.parentElement!.hasAttribute("inert"), "inert while it is");
  board.mode = "network";
  await advance(2000);
  same("through a failed read during the stop");
  board.mode = "ok";
  await React.act(async () => { board.release!(); });
  await settle();
  same("after the 503");
  assert(!frame.parentElement!.hasAttribute("inert"), "and live again");
  equal(board.views, 1, "one viewer URL fetched for all of it");
  await m.unmount();
}

// ===== the member chat does not auto-open the canvas =====
{
  reset({ body: { state: "none" }, conversation: "cm1" });
  const MemberChat = require("../src/features/home/MemberChat").default;
  const hostEl = document.createElement("div");
  document.body.append(hostEl);
  const root = createRoot(hostEl);
  await React.act(async () => {
    root.render(React.createElement(LocaleProvider, null, React.createElement(MemberChat, { scope: "s1:u1", readOnly: false, onOpenIssue: () => undefined }), React.createElement(CanvasDrawer)));
  });
  for (let i = 0; i < 4; i++) await advance(1000);
  assert(el(hostEl, '[data-kind="artifact"]'), "the first turn's artifact card is in the thread (history)");
  board.late = true;
  for (let i = 0; i < 8; i++) await advance(1000);
  assert(text(hostEl).includes("Late artifact"), "the late artifact's card arrives live, in an operator's turn");
  assert(!drawer({ host: hostEl }) && canvasStore.canvasSnapshot().tabs.length === 0, "and nothing opened the canvas by itself");
  await React.act(async () => { root.unmount(); });
  hostEl.remove();
}
{
  // The same feed with auto-open left on does open it: the option is what holds it shut.
  reset();
  const live = (id: string, turn: string) => ({ key: `${id}@1`, ref: { id, version: 1, kind: "html" as const, title: id, bytes: 1 }, live: true, operatorTurn: true, turn });
  await React.act(async () => { canvasStore.feedCanvas({ conversation: "c1", surface: "home", composerKey: "home", cards: [live("art-ccc", "t9")], working: null, turn: "t9", autoOpen: false }); });
  assert(!canvasStore.canvasSnapshot().open, "autoOpen: false keeps it shut");
  await React.act(async () => { canvasStore.feedCanvas({ conversation: "c1", surface: "home", composerKey: "home", cards: [live("art-ddd", "t10")], working: null, turn: "t10" }); });
  assert(canvasStore.canvasSnapshot().open, "and left on it opens");
}

// ===== a late live-view URL never takes focus from the chat draft =====
{
  const m = await start({ state: "handoff", signedIn: false, url: "https://login.supplier-example.test/sign-in", instructions: "Sign in." });
  await openTab(m);
  const composer = document.createElement("textarea");
  document.body.append(composer);
  board.viewHold = true;
  await click(btn(m, "view")!);
  await React.act(async () => { composer.focus(); });
  await React.act(async () => { board.releaseView!(); });
  await settle();
  await raf();
  assert(el(m.host, "iframe[data-bz-frame]"), "the live view opened");
  assert(document.activeElement === composer, "and the person's typing still goes to the chat");
  composer.remove();
  await m.unmount();
}
{
  // ... while focus that is still in the panel does move into the view.
  const m = await start({ state: "handoff", signedIn: false, url: "https://login.supplier-example.test/sign-in", instructions: "Sign in." });
  await openTab(m);
  await React.act(async () => { btn(m, "view")!.focus(); });
  await click(btn(m, "view")!);
  await raf();
  assert(document.activeElement === el(m.host, "iframe[data-bz-frame]"), "focus in the panel follows into the view");
  await m.unmount();
}

// ===== focus survives a failed Open live view and a fast 503 =====
for (const [what, setup] of [["a 500", () => { board.viewStatus = 500; }], ["a hang", () => { board.viewHang = true; }]] as const) {
  const m = await start({ state: "handoff", signedIn: false, url: "https://login.supplier-example.test/sign-in", instructions: "Sign in." });
  await openTab(m);
  setup();
  const viewBtn = btn(m, "view")!;
  await React.act(async () => { viewBtn.focus(); });
  await click(viewBtn);
  assert(!viewBtn.hasAttribute("disabled"), `${what}: the button is never disabled, which would drop the focus`);
  if (board.viewHang) {
    assert(viewBtn.getAttribute("aria-disabled") === "true", `${what}: waiting is aria-disabled`);
    const before = board.views;
    await click(viewBtn);
    equal(board.views, before, `${what}: and a second click while waiting asks for nothing`);
  }
  await advance(16_000);
  await raf();
  equal(toasts, ["Couldn't open the live view."], `${what}: it failed, in a toast`);
  assert(document.activeElement === btn(m, "view"), `${what}: focus is still on Open live view, so Enter retries`);
  await m.unmount();
}
{
  const m = await start({ state: "active", signedIn: false, url: "https://portal.example.test/orders" });
  await openTab(m);
  board.stopStatus = 503;
  const stopBtn = btn(m, "stop")!;
  await React.act(async () => { stopBtn.focus(); });
  await click(stopBtn);
  await raf();
  equal(toasts, ["Couldn't stop the session. It may still be running."], "the stop failed at once");
  assert(document.activeElement === btn(m, "stop"), "focus is on Stop, to try again");
  await m.unmount();
}

// ===== a reload mid-takeover whose first read fails recovers on its own =====
{
  const m = await start({ state: "handoff", signedIn: false, url: "https://login.supplier-example.test/sign-in", instructions: "Sign in." }, "network");
  assert(!store.tabVisible(store.browserSnapshot()), "no tab yet: the board has not answered");
  board.mode = "ok";
  await advance(31_000);
  assert(store.tabVisible(store.browserSnapshot()) && store.browserSnapshot().session?.state === "handoff", "the next slow try finds the takeover, with its tab and Stop");
  await m.unmount();
}
// ... and a read asked for while one is in flight is not lost.
{
  const m = await start({ state: "none" });
  board.getHold = true;
  const reads = board.gets;
  const first = store.refreshBrowser();
  board.body = { state: "active", signedIn: false, url: "https://portal.example.test/orders", instructions: null };
  await React.act(async () => { void store.refreshBrowser(); });
  await React.act(async () => { board.releaseGet!(); await first; });
  await settle();
  equal(board.gets, reads + 2, "the second ask ran once, after the first ended");
  equal(store.browserSnapshot().session?.state, "active", "and saw the new session");
  await m.unmount();
}

// ===== what the copy says is only what is known =====
{
  const m = await start({ state: "handoff", signedIn: true, url: "https://login.supplier-example.test/sign-in", instructions: "Sign in." });
  await openTab(m);
  assert(!/signed in/i.test(text(el(m.host, ".bz-addr"))), "a handoff does not claim the person signed in");
  assert(!text(el(m.host, ".bz-addr")).includes("You had control"), "nor that a person had control: the server sets that when the takeover is requested");
  await click(btn(m, "stop")!);
  const words = text(el(m.host, "[data-bz-dock]"));
  assert(!/signed in here/.test(words) && words.includes("Anything signed in to this session is lost"), `the confirm says what is true: ${words}`);
  await click(btn(m, "keep")!);
  board.body = { state: "active", signedIn: true, url: "https://portal.example.test/orders", instructions: null };
  await advance(2000);
  assert(!/You had control|Handed back/.test(text(panel(m))), "after the handback nothing remarks on it");
  await m.unmount();
}

// ===== an open live view carries none of the board's words about the page =====
{
  const m = await start({ state: "handoff", signedIn: false, url: "https://stale-page.example.test/orders", instructions: "Sign in." });
  await openTab(m);
  await click(btn(m, "view")!);
  assert(!text(panel(m)).includes("stale-page"), "the (possibly stale) last-read host is not shown beside the frame");
  assert(el(m.host, "iframe[data-bz-frame]") && !el(m.host, ".bz-addr") && !el(m.host, ".bz-says"), "no address line and no instructions: the viewer has its own");
  await m.unmount();
}

// ===== a late URL with the stop confirm open takes no focus =====
{
  const m = await start({ state: "handoff", signedIn: false, url: "https://login.supplier-example.test/sign-in", instructions: "Sign in." });
  await openTab(m);
  board.viewHold = true;
  await React.act(async () => { btn(m, "view")!.focus(); });
  await click(btn(m, "view")!);
  await click(btn(m, "stop")!);
  equal(store.browserSnapshot().stop, "confirm", "the stop confirm is up");
  await raf();
  // Even with focus nowhere (the page), an open confirm keeps it from the frame.
  await React.act(async () => { (document.activeElement as HTMLElement).blur(); });
  assert(document.activeElement === document.body, "focus is on the page");
  await React.act(async () => { board.releaseView!(); });
  await settle();
  await raf();
  assert(el(m.host, "iframe[data-bz-frame]"), "the live view opened behind it");
  assert(document.activeElement !== el(m.host, "iframe[data-bz-frame]"), "focus did not jump into the provider's page");
  await m.unmount();
}

// ===== closing the last artifact with no session hands focus to the composer =====
{
  const m = await start({ state: "none" });
  const { composerDraftState, setComposerContent } = require("../src/features/app-shell/chat/composerStore") as typeof import("../src/features/app-shell/chat/composerStore");
  const savedDraft = composerDraftState("home");
  const composerHost = document.createElement("div");
  document.body.append(composerHost);
  const composerRoot = createRoot(composerHost);
  await React.act(async () => {
    composerRoot.render(React.createElement(LocaleProvider, null, React.createElement(HomeComposer, {
      block: null, seed: { text: "", n: 0 }, onCommand: () => undefined, onSent: () => { throw new Error("Focus must not send"); },
    })));
  });
  const composer = composerHost.querySelector("textarea")!;
  await React.act(async () => { canvasStore.openArtifact({ id: "art-html1", version: 1, kind: "html", title: "Doc", bytes: 12 }); });
  await settle();
  const closeBtn = el(m.host, ".cv-tab-close")!;
  await React.act(async () => { closeBtn.focus(); });
  await click(closeBtn);
  await raf();
  assert(!drawer(m), "the drawer closed");
  assert(document.activeElement === composer, "and focus went to the composer, not the page");
  // Esc and the header close, from inside the drawer, do the same.
  await React.act(async () => { canvasStore.openArtifact({ id: "art-html1", version: 1, kind: "html", title: "Doc", bytes: 12 }); });
  await settle();
  await React.act(async () => { (el(m.host, '[aria-label="Close canvas"]') as HTMLElement).focus(); });
  await click(el(m.host, '[aria-label="Close canvas"]')!);
  await raf();
  assert(document.activeElement === composer, "the header close too");
  await React.act(async () => {
    Object.getOwnPropertyDescriptor(HTMLTextAreaElement.prototype, "value")!.set!.call(composer, "Keep this Home draft");
    composer.dispatchEvent(new Event("input", { bubbles: true }));
    canvasStore.openArtifact({ id: "art-html1", version: 1, kind: "html", title: "Doc", bytes: 12 });
  });
  await settle();
  const ask = Array.from(m.host.querySelectorAll<HTMLButtonElement>(".cv-tools button")).find((button) => button.textContent === "Ask to change");
  assert(ask && !ask.disabled, "Home's document offers an edit request");
  await click(ask);
  await raf();
  assert(document.activeElement === composer, "Ask to change focuses the actual Home composer");
  equal(composer.value, "Keep this Home draft", "Home's existing draft survives the edit request");
  await React.act(async () => { setComposerContent("home", savedDraft.text, savedDraft.refs); });
  await React.act(async () => { composerRoot.unmount(); });
  composerHost.remove();
  await m.unmount();
}

// ===== closing the drawer leaves no stale front tab =====
{
  const m = await start({ state: "active", signedIn: false, url: "https://portal.example.test/orders" });
  await openTab(m);
  assert(store.browserSnapshot().focused, "in front");
  await React.act(async () => { store.closeBrowserDrawer(); });
  assert(!store.browserSnapshot().focused && !store.browserSnapshot().open, "closed: not in front either");
  await m.unmount();
}

// ===== Home wiring: a conversation change resets, and leaving stops the polling =====
{
  const m = await start({ state: "active", url: "https://portal.example.test/orders" });
  const gets = board.gets;
  board.conversation = "c2";
  await React.act(async () => { store.feedBrowser("c2"); });
  await settle();
  equal(store.browserSnapshot().conversation, "c2", "the new conversation is read");
  assert(board.gets > gets, "with a fresh read");
  await React.act(async () => { store.feedBrowser(null); });
  await settle();
  const after = board.gets;
  await advance(30_000);
  equal(board.gets, after, "leaving Home stops the polling");
  assert(!tab(m), "and the tab goes with it");
  await m.unmount();
}


// ===== the Browser card keeps one target and only a confirmed handoff has a cue =====
for (const body of [
  { state: "none" },
  { state: "ended", url: null },
  { state: "active", signedIn: true, url: "https://portal.example.test/orders" },
  { state: "handoff", signedIn: false, url: "https://login.supplier-example.test/sign-in", instructions: "Sign in." },
]) {
  const m = await start(body);
  await openTab(m);
  const words = text(panel(m));
  assert(!/session-backed|keeps running if you close|state and address only|reading this page|You had control|Handed back|Written by the assistant|on its own/.test(words), `${body.state}: no status footnote or notice: ${words}`);
  assert(!el(m.host, ".cv-foot") && !el(m.host, ".bz-remind"), `${body.state}: no footer and no reminder line`);
  if (body.state === "none" || body.state === "ended") {
    equal(all(m.host, ".sempty p").length, 1, `${body.state}: one short line of empty state`);
    assert(!el(m.host, ".bz-addr") && !el(m.host, "[data-bz-dock]"), `${body.state}: nothing else`);
  } else {
    equal(all(m.host, ".bz-addr").length, 1, `${body.state}: one address line`);
  }
  if (body.state === "handoff") {
    assert(el(m.host, '[data-bz-act="view"].btn-primary') && !all(m.host, ".btn-primary").some((x) => x.getAttribute("data-bz-act") !== "view"), "one primary action: Open live view");
    assert(!all(m.host, "p, small").some((x) => /caution|can be wrong|check where/i.test(x.textContent ?? "")), "no caution paragraph");
  }
  if (body.state === "active") assert(all(m.host, "[data-bz-dock] button").length === 2 && btn(m, "takeover") && btn(m, "stop"), "active: Take over and Stop");
  const card = el(m.host, ".bz-card");
  if (body.state === "active" || body.state === "handoff") {
    assert(card?.tagName === "BUTTON" && !el(card, "button"), `${body.state}: the card is the only action`);
    equal(all(card, ".arttext > *").length, 3, `${body.state}: the card is a name, a state and the host`);
    equal(text(card).includes("Open Browser"), body.state === "handoff", `${body.state}: visible Open Browser cue only for a handoff`);
  } else {
    assert(!card, `${body.state}: no Browser card`);
  }
  await m.unmount();
}

// ===== item 1: a session or takeover that starts mid-turn shows with no reload =====
let chats = 0;
async function mountChat() {
  // Each chat is its own scope: the thread store outlives a mount.
  const scope = `s${++chats}:u1`;
  const MemberChat = require("../src/features/home/MemberChat").default;
  const hostEl = document.createElement("div");
  document.body.append(hostEl);
  const root = createRoot(hostEl);
  await React.act(async () => {
    root.render(React.createElement(LocaleProvider, null, React.createElement(MemberChat, { scope, readOnly: false, onOpenIssue: () => undefined }), React.createElement(CanvasDrawer)));
  });
  return { host: hostEl, scope, unmount: async () => { await React.act(async () => { root.unmount(); }); hostEl.remove(); } };
}
{
  reset({ body: { state: "none" }, conversation: "cm1" });
  const c = await mountChat();
  for (let i = 0; i < 4; i++) await advance(1000);
  assert(board.gets >= 1 && !el(c.host, ".bz-card"), "no session: no card");
  const idle = board.gets;
  await advance(30_000);
  equal(board.gets, idle, "an idle chat on a board with no session is not polled");
  // The person asks. The turn's entries land (the thread polls every 6 s), and the
  // board starts a takeover partway through it, with no later entry to say so.
  board.turn = 1;
  await advance(7000);
  assert(!el(c.host, ".bz-card"), "the turn is running and nothing has started yet");
  board.body = { state: "handoff", signedIn: false, url: "https://login.supplier-example.test/sign-in", instructions: "Please sign in." };
  await advance(3000);
  assert(el(c.host, ".bz-card") && store.tabVisible(store.browserSnapshot()), "the card and the tab show within seconds, without a reload");
  await c.unmount();
  const after = board.gets;
  await advance(30_000);
  equal(board.gets, after, "leaving the chat stops it");
}
{
  // The turn settling reads once more, then an idle none stops.
  const m = await start({ state: "none" });
  const base = board.gets;
  await React.act(async () => { store.watchBrowser(true); });
  await advance(1000);
  equal(board.gets, base, "a running turn is read on a short interval, not at once");
  await advance(1000);
  equal(board.gets, base + 1, "every two seconds");
  board.body = { state: "handoff", signedIn: false, url: "https://login.supplier-example.test/sign-in", instructions: "Sign in." };
  await React.act(async () => { store.watchBrowser(false); });
  await settle();
  equal(board.gets, base + 2, "the turn settling reads once more");
  equal(store.browserSnapshot().session?.state, "handoff", "and finds a takeover asked for after the last entry");
  await m.unmount();
}
{
  const m = await start({ state: "none" });
  await React.act(async () => { store.watchBrowser(true); });
  await advance(4000);
  await React.act(async () => { store.watchBrowser(false); });
  await settle();
  const quiet = board.gets;
  await advance(60_000);
  equal(board.gets, quiet, "once the turn is over a board in none is not polled again");
  await m.unmount();
}

// ===== item 3: the operator's own Home, on a hosted board =====
{
  const Home = require("../src/features/home/Home").default;
  const { resources } = require("../src/lib/resources") as typeof import("../src/lib/resources");
  for (const hosted of [true, false]) {
    reset({ body: { state: "handoff", signedIn: false, url: "https://login.supplier-example.test/sign-in", instructions: "Please sign in." }, conversation: "cmaster" });
    resources.masterThread.reset();
    const hostEl = document.createElement("div");
    document.body.append(hostEl);
    const root = createRoot(hostEl);
    await React.act(async () => {
      root.render(React.createElement(LocaleProvider, null, React.createElement(Home, {
        readOnly: false, hosted, overview: resources.overview.get(), onOpenIssue: () => undefined,
        onOpenDecision: () => undefined, permissionsHref: "/permissions", resolveAppPath: () => null,
      }), React.createElement(CanvasDrawer)));
    });
    for (let i = 0; i < 6; i++) await advance(1000);
    if (hosted) {
      equal(store.browserSnapshot().conversation, "cmaster", "hosted: the master thread's own conversation is the selector");
      assert(el(hostEl, ".bz-card"), "hosted: the thread has the Browser card");
      const reads = board.gets;
      await advance(6000);
      assert(board.gets > reads, "a live session is polled on this surface too");
      await click(el(hostEl, ".bz-card")!);
      assert(el(hostEl, "#bz-panel") && !el(hostEl, "#bz-panel")!.hasAttribute("hidden"), "the card opens the panel");
      await click(el(hostEl, '[data-bz-act="stop"]')!);
      await click(el(hostEl, '[data-bz-act="go"]')!);
      equal(board.stops, 1, "and Stop reaches the board");
    } else {
      equal(board.gets, 0, "native: /api/browser is never read");
      equal(store.browserSnapshot().conversation, null, "native: the store is never fed");
      assert(!el(hostEl, ".bz-card"), "native: no card");
    }
    await React.act(async () => { root.unmount(); });
    hostEl.remove();
    const after = board.gets;
    await advance(30_000);
    equal(board.gets, after, `${hosted ? "hosted" : "native"}: leaving Home stops it`);
  }
}

// ===== the member chat's turn is bounded: 3 minutes from the thread's last change =====
const WINDOW = 3 * 60_000;
// 4: the turn's last entry is a commentary line.
for (const turn of [1, 4]) {
  // Reopening a chat mid-turn polls from the start, with no new entry to wake it.
  reset({ body: { state: "none" }, conversation: "cm1", turn });
  const c = await mountChat();
  await advance(4000);
  board.body = { state: "handoff", signedIn: false, url: "https://login.supplier-example.test/sign-in", instructions: "Sign in." };
  await advance(3000);
  assert(el(c.host, ".bz-card"), `a chat opened mid-turn (tail ${turn}) sees a session that starts with no new entry`);
  await c.unmount();
}
{
  reset({ body: { state: "none" }, conversation: "cm1", turn: 1 });
  const c = await mountChat();
  await advance(WINDOW - 20_000);
  const before = board.gets;
  assert(before > 20, `a turn with no answer is read on a short interval (${before})`);
  await advance(40_000);
  const ended = board.gets;
  await advance(60 * 60_000);
  equal(board.gets, ended, "after the window it stays at zero reads for an hour, with one last read at the end");
  assert(ended <= before + 12, `and nothing like a poll went on past it (${before} -> ${ended})`);
  equal(toasts.length, 0, "no toast for the window ending");
  // A new thread entry restarts it.
  board.turn = 3;
  await advance(7000);
  const restarted = board.gets;
  await advance(6000);
  assert(board.gets >= restarted + 2, "a new entry reopens the window");
  await advance(WINDOW + 10_000);
  const closed = board.gets;
  await advance(10 * 60_000);
  equal(board.gets, closed, "and it closes again");
  await c.unmount();
}
{
  // An answer closes it at once.
  reset({ body: { state: "none" }, conversation: "cm1", turn: 1 });
  const c = await mountChat();
  await advance(6000);
  board.turn = 2;
  await advance(7000);
  const done = board.gets;
  await advance(60_000);
  equal(board.gets, done, "an answered turn is not polled");
  await c.unmount();
}
{
  // A failed send is no running turn.
  reset({ body: { state: "none" }, conversation: "cm1" });
  const { memberThreadStore } = require("../src/features/home/memberThread") as typeof import("../src/features/home/memberThread");
  const { addPending, settlePending } = require("../src/features/home/thread") as typeof import("../src/features/home/thread");
  const c = await mountChat();
  await advance(8000);
  await React.act(async () => { memberThreadStore(c.scope).write((st: any) => settlePending(addPending(st, "p1", "look it up", 1), "p1", { ok: false, error: "offline" })); });
  await advance(2000);
  const quiet = board.gets;
  await advance(60_000);
  equal(board.gets, quiet, "a failed pending send does not poll");
  await c.unmount();
}

// ===== the operator's running turn drives polling =====
{
  const Home = require("../src/features/home/Home").default;
  const { resources } = require("../src/lib/resources") as typeof import("../src/lib/resources");
  for (const running of [true, false]) {
    reset({ body: { state: "none" }, conversation: "cmaster", masterTurn: running });
    resources.masterThread.reset();
    const hostEl = document.createElement("div");
    document.body.append(hostEl);
    const root = createRoot(hostEl);
    await React.act(async () => {
      root.render(React.createElement(LocaleProvider, null, React.createElement(Home, {
        readOnly: false, hosted: true, overview: resources.overview.get(), onOpenIssue: () => undefined,
        onOpenDecision: () => undefined, permissionsHref: "/permissions", resolveAppPath: () => null,
      }), React.createElement(CanvasDrawer)));
    });
    for (let i = 0; i < 4; i++) await advance(1000);
    const base = board.gets;
    await advance(20_000);
    if (running) assert(board.gets >= base + 8, `a running master turn polls the board in none (${base} -> ${board.gets})`);
    else equal(board.gets, base, "an idle master does not");
    await React.act(async () => { root.unmount(); });
    hostEl.remove();
  }
}

// ===== a failed read with no live session shows nothing; focus never lands on Stop =====
{
  const m = await start({ state: "none" });
  board.mode = "network";
  for (let i = 0; i < 4; i++) await React.act(async () => { await store.refreshBrowser(); });
  await settle();
  assert(!el(m.host, ".bz-card") && !store.browserSnapshot().loadError, "a failed read in none shows no card and no error");
  equal(toasts.length, 0, "and no toast");
  await m.unmount();
}
{
  const m = await start({ state: "handoff", signedIn: false, url: "https://login.supplier-example.test/sign-in", instructions: "Sign in." });
  await openTab(m);
  await React.act(async () => { btn(m, "view")!.focus(); });
  board.body = { state: "active", signedIn: true, url: "https://portal.example.test/orders", instructions: null };
  await advance(2000);
  assert(btn(m, "stop") && document.activeElement !== btn(m, "stop"), "when the takeover ends under focus, focus is not on Stop");
  await m.unmount();
}

// ===== the operator's send that is never answered is watched for the window only =====
{
  const Home = require("../src/features/home/Home").default;
  const { resources } = require("../src/lib/resources") as typeof import("../src/lib/resources");
  const { addPending } = require("../src/features/home/thread") as typeof import("../src/features/home/thread");
  reset({ body: { state: "none" }, conversation: "cmaster" });
  resources.masterThread.reset();
  const hostEl = document.createElement("div");
  document.body.append(hostEl);
  const root = createRoot(hostEl);
  await React.act(async () => {
    root.render(React.createElement(LocaleProvider, null, React.createElement(Home, {
      readOnly: false, hosted: true, overview: resources.overview.get(), onOpenIssue: () => undefined,
      onOpenDecision: () => undefined, permissionsHref: "/permissions", resolveAppPath: () => null,
    }), React.createElement(CanvasDrawer)));
  });
  for (let i = 0; i < 4; i++) await advance(1000);
  const idle = board.gets;
  await advance(30_000);
  equal(board.gets, idle, "an idle operator Home is not polled");
  await React.act(async () => { resources.masterThread.write((st: any) => addPending(st, "p9", "look it up", 1)); });
  await advance(WINDOW - 20_000);
  assert(board.gets > idle + 20, `a send is read on a short interval (${idle} -> ${board.gets})`);
  await advance(40_000);
  const ended = board.gets;
  await advance(60 * 60_000);
  equal(board.gets, ended, "never answered: zero reads for an hour after the window");
  equal(toasts.length, 0, "and no toast");
  await React.act(async () => { resources.masterThread.write((st: any) => ({ ...st, entries: [...st.entries, { seq: 50, role: "agent", kind: "tool_call", text: "browser: read", message: "o9" }] })); });
  await advance(6000);
  assert(board.gets >= ended + 2, "a new entry reopens it");
  await React.act(async () => { root.unmount(); });
  hostEl.remove();
}

// ===== the final rounds: Stop clears a failed read, a failed last read is retried, the settle read =====
{
  // 1. A successful Stop with reads failing says Ended, not Can't load.
  const m = await start({ state: "active", signedIn: false, url: "https://portal.example.test/orders" });
  await openTab(m);
  board.mode = "network";
  await advance(3000);
  assert(text(el(m.host, ".bz-badge")).includes("Can't load"), "a failed read on a live session says so");
  await click(btn(m, "stop")!);
  equal(board.stops, 1, "Stop reaches the board");
  assert(!store.browserSnapshot().loadError && text(el(m.host, ".bz-badge")).includes("Ended"), `a stop that succeeded reads Ended: ${text(el(m.host, ".bz-badge"))}`);
  await m.unmount();
}
{
  // 2. A failed settle read with no live session is retried slowly, silently, until one answers.
  const m = await start({ state: "none" });
  await React.act(async () => { store.watchBrowser(true); });
  board.mode = "network";
  await React.act(async () => { store.watchBrowser(false); });
  await settle();
  const failed = board.gets;
  await advance(95_000);
  assert(board.gets >= failed + 3, `retried every 30 s (${failed} -> ${board.gets})`);
  equal(toasts.length, 0, "silently");
  assert(!store.browserSnapshot().loadError && !el(m.host, ".bz-card"), "with no card and no label");
  board.mode = "ok";
  board.body = { state: "handoff", signedIn: false, url: "https://login.supplier-example.test/sign-in", instructions: "Sign in." };
  await advance(31_000);
  equal(store.browserSnapshot().session?.state, "handoff", "the session the failed read hid shows once one read answers");
  await m.unmount();
}
{
  const m = await start({ state: "none" });
  await React.act(async () => { store.watchBrowser(true); });
  board.mode = "network";
  await React.act(async () => { store.watchBrowser(false); });
  await settle();
  board.mode = "ok";
  await advance(31_000);
  const answered = board.gets;
  await advance(10 * 60_000);
  equal(board.gets, answered, "once one read answers, an idle none makes zero reads again");
  await m.unmount();
}
{
  // 3 and 4. The final read at expiry, and at the turn settling after it, through the hook alone.
  const Feed = (props: { running: boolean }) => { store.useBrowserFeed("c1", props.running, "r1"); return null; };
  const hostEl = document.createElement("div");
  document.body.append(hostEl);
  const root = createRoot(hostEl);
  const render = (running: boolean) => React.act(async () => { root.render(React.createElement(Feed, { running })); });
  reset({ body: { state: "none" } });
  Object.defineProperty(document, "hidden", { value: true, configurable: true });
  await render(true);
  await settle();
  const g0 = board.gets;
  await advance(WINDOW - 5000);
  equal(board.gets, g0, "a hidden tab's ticks read nothing before the window ends");
  await advance(10_000);
  equal(board.gets, g0 + 1, "the window ending makes one final read");
  board.body = { state: "handoff", signedIn: false, url: "https://login.supplier-example.test/sign-in", instructions: "Sign in." };
  await render(false);
  await settle();
  equal(board.gets, g0 + 2, "the turn settling after the window still reads once more");
  equal(store.browserSnapshot().session?.state, "handoff", "and finds the session");
  await React.act(async () => { root.unmount(); });
  hostEl.remove();
  delete (document as any).hidden;
}

// ===== an unavailable or 404 answer, once nothing is live, ends polling and the retry =====
for (const mode of ["404", "unavailable"] as const) {
  const m = await start({ state: "active", signedIn: false, url: "https://portal.example.test/orders" });
  board.body = { state: "ended", signedIn: false, url: null, instructions: null };
  await advance(3000);
  equal(store.browserSnapshot().session?.state, "ended", `${mode}: the session ended`);
  board.mode = mode;
  await React.act(async () => { await store.refreshBrowser(); });
  await settle();
  assert(store.tabVisible(store.browserSnapshot()), `${mode}: the tab stays`);
  const after = board.gets;
  await advance(10 * 60_000);
  equal(board.gets, after, `${mode}: zero further reads over ten minutes`);
  await m.unmount();
}

// ===== the header is one row: name and state, address, actions =====
{
  const m = await start({ state: "handoff", signedIn: false, url: "https://login.supplier-example.test/sign-in?next=1", instructions: "Sign in." });
  await openTab(m);
  const head = el(m.host, ".bz-panel .cv-head")!;
  assert(el(head, ".bz-title #bz-heading") && el(head, ".bz-title .bz-badge"), "Browser and its state sit together in the header");
  assert(!el(head, ".arttype") && el(head, ".bz-globe svg"), "a plain globe, no box");
  const addr = el(head, ".bz-addr")!;
  assert(addr && !el(m.host, ".bz-panel > .bz-addr"), "the address is inline in the header, not a row of its own");
  equal(addr.getAttribute("title"), "https://login.supplier-example.test/sign-in?next=1", "with the full address as its title");
  assert(el(head, ".bz-host")!.tagName === "B" && !el(head, ".bz-scheme"), "host in bold, no scheme");
  assert(el(head, "[data-bz-dock] [data-bz-act=view]") && el(head, "[data-bz-dock] [data-bz-act=stop]"), "Open live view and Stop are in the header");
  assert(!el(m.host, ".bz-panel > [data-bz-dock]") && !el(m.host, ".cv-foot"), "no bar at the foot");
  assert(btn(m, "view")!.getAttribute("aria-label") === "Open live view" && btn(m, "stop")!.getAttribute("aria-label") === "Stop session", "the actions keep accessible names");
  await click(btn(m, "view")!);
  assert(!el(head, ".bz-addr") && el(head, "[data-bz-act=stop]"), "with the frame open the address goes and Stop stays");
  await click(btn(m, "stop")!);
  assert(el(head, "[data-bz-act=go]") && el(head, "[data-bz-act=keep]") && head.hasAttribute("data-confirm"), "the confirm replaces the actions in the header");
  await m.unmount();
}
{
  const m = await start({ state: "active", signedIn: false, url: "https://portal.example.test/" });
  await openTab(m);
  assert(!el(m.host, ".bz-addr .bz-rest"), "a bare / omits .bz-rest");
  await m.unmount();
}
{
  // Non-https schemes stay visible in the host label, while unparseable addresses wrap in <bdi>.
  const m = await start({ state: "active", signedIn: false, url: "http://example.com/login" });
  await openTab(m);
  equal(text(el(m.host, ".bz-host")!), "http://example.com", "http scheme stays distinct from https");
  board.body = { state: "active", signedIn: false, url: "https://example.com/login" };
  await React.act(async () => { await store.refreshBrowser(); });
  equal(text(el(m.host, ".bz-host")!), "example.com", "https scheme remains omitted");
  board.body = { state: "active", signedIn: false, url: "not a url" };
  await React.act(async () => { await store.refreshBrowser(); });
  assert(!!el(m.host, ".bz-addr .bz-rest bdi") && text(el(m.host, ".bz-addr .bz-rest")!).includes("not a url"), "unparseable fallback stays wrapped in bdi");
  await m.unmount();
}

// ===== Done leaves the open live view up, view only =====
{
  const takeover = { state: "handoff", signedIn: false, url: "https://login.supplier-example.test/sign-in", instructions: "Sign in." };
  const read = { state: "active", signedIn: true, url: "https://portal.example.test/orders", instructions: null };
  const m = await start(takeover);
  await openTab(m);
  await click(btn(m, "view")!);
  const frame = el(m.host, "iframe[data-bz-frame]") as HTMLIFrameElement;
  await React.act(async () => { frame.dispatchEvent(new win.Event("load")); });
  await settle();
  assert(!el(m.host, ".bz-viewer")!.hasAttribute("inert"), "while the person has control the view takes input");
  board.body = read;
  await advance(2000);
  assert(el(m.host, "iframe[data-bz-frame]") === frame && frame.isConnected, "Done: the very same frame node, not reloaded");
  assert(el(m.host, ".bz-viewer")!.hasAttribute("inert"), "inert: no pointer, key or focus reaches the page");
  equal(board.views, 1, "no new viewer request");
  assert(text(el(m.host, ".bz-badge")).includes("Reading"), "the badge reads Reading");
  assert(!btn(m, "view") && btn(m, "stop"), "no reopen while reading (the board refuses it); Stop stays");
  assert(text(el(m.host, '.bz-body [role="status"]')).includes("view only"), "and the state is not silent to assistive tech");
  await advance(20_000);
  equal(board.views, 1, "never a viewer request while active");
  // The assistant hands over again, with a new request: the kept frame does not
  // carry over, so nothing takes input until the person opens a fresh view.
  board.body = { ...takeover, url: "https://portal.example.test/orders/confirm", instructions: "Please confirm the order." };
  await advance(2000);
  assert(!frame.isConnected && !el(m.host, "iframe"), "a new takeover does not inherit the kept frame");
  assert(text(el(m.host, ".bz-says")).includes("Please confirm the order."), "the assistant's new request is shown");
  equal(btn(m, "view")?.getAttribute("aria-label"), "Open live view", "opening a view is the explicit way in");
  equal(board.views, 1, "no viewer request until the person asks");
  await click(btn(m, "view")!);
  equal(board.views, 2, "a fresh viewer URL, on purpose");
  const again = el(m.host, "iframe[data-bz-frame]") as HTMLIFrameElement;
  assert(again && again !== frame, "in a new frame");
  await React.act(async () => { again.dispatchEvent(new win.Event("load")); });
  await settle();
  board.body = read;
  await advance(2000);
  assert(el(m.host, "iframe[data-bz-frame]") === again && el(m.host, ".bz-viewer")!.hasAttribute("inert"), "Done again: the new frame stays, view only");
  // Stop from the view-only state.
  await click(btn(m, "stop")!);
  await click(btn(m, "go")!);
  equal(board.stops, 1, "Stop works from the view-only state");
  assert(!el(m.host, "iframe"), "and the stopped session's frame is torn down");
  await m.unmount();
}
{
  // A frame still loading when Done is pressed is torn down.
  const m = await start({ state: "handoff", signedIn: false, url: "https://login.supplier-example.test/sign-in", instructions: "Sign in." });
  await openTab(m);
  await click(btn(m, "view")!);
  assert(el(m.host, "iframe[data-bz-frame]"), "the frame is loading");
  board.body = { state: "active", signedIn: true, url: "https://portal.example.test/orders", instructions: null };
  await advance(2000);
  assert(!el(m.host, "iframe"), "a view not yet open is torn down");
  await m.unmount();
}
for (const next of ["ended", "none"] as const) {
  const m = await start({ state: "handoff", signedIn: false, url: "https://login.supplier-example.test/sign-in", instructions: "Sign in." });
  await openTab(m);
  await click(btn(m, "view")!);
  await React.act(async () => { el(m.host, "iframe[data-bz-frame]")!.dispatchEvent(new win.Event("load")); });
  board.body = { state: "active", signedIn: true, url: "https://portal.example.test/orders", instructions: null };
  await advance(2000);
  assert(el(m.host, "iframe[data-bz-frame]"), "view only");
  board.body = { state: next, signedIn: false, url: null, instructions: null };
  await advance(3000);
  assert(!el(m.host, "iframe"), `${next}: the frame is torn down`);
  await m.unmount();
}
{
  // Active with no open frame, as after a reload: no frame, no viewer request.
  const m = await start({ state: "active", signedIn: true, url: "https://portal.example.test/orders" });
  await openTab(m);
  await advance(10_000);
  assert(!el(m.host, "iframe") && !btn(m, "view"), "no frame and no reopen");
  equal(board.views, 0, "nothing asked for a viewer");
  await m.unmount();
}
{
  // Focus inside the view when Done is pressed goes to the tab, never to Stop.
  const m = await start({ state: "handoff", signedIn: false, url: "https://login.supplier-example.test/sign-in", instructions: "Sign in." });
  await React.act(async () => { canvasStore.openArtifact({ id: "art-html1", version: 1, kind: "html", title: "Doc", bytes: 12 }); });
  await settle();
  await click(tab(m)!);
  await click(btn(m, "view")!);
  const frame = el(m.host, "iframe[data-bz-frame]") as HTMLIFrameElement;
  await React.act(async () => { frame.dispatchEvent(new win.Event("load")); });
  await React.act(async () => { frame.focus(); });
  board.body = { state: "active", signedIn: true, url: "https://portal.example.test/orders", instructions: null };
  await advance(2000);
  assert(document.activeElement === tab(m), "focus moves to the tab");
  assert(document.activeElement !== btn(m, "stop"), "never onto Stop");
  await m.unmount();
}
{
  // ... and a person who has moved on to the chat draft keeps their focus.
  const m = await start({ state: "handoff", signedIn: false, url: "https://login.supplier-example.test/sign-in", instructions: "Sign in." });
  await openTab(m);
  await click(btn(m, "view")!);
  const frame = el(m.host, "iframe[data-bz-frame]") as HTMLIFrameElement;
  await React.act(async () => { frame.dispatchEvent(new win.Event("load")); });
  const composer = document.createElement("textarea");
  document.body.append(composer);
  await React.act(async () => { composer.focus(); });
  board.body = { state: "active", signedIn: true, url: "https://portal.example.test/orders", instructions: null };
  await advance(2000);
  assert(document.activeElement === composer, "focus in the composer is left alone");
  composer.remove();
  await m.unmount();
}

// ===== slow retry timers never starve faster turn or handoff polling =====
{
  const m = await start({ state: "none" });
  await React.act(async () => { store.watchBrowser(true); });
  board.mode = "network";
  await React.act(async () => { store.watchBrowser(false); });
  await settle();
  // Now `retrying` has scheduled a 30s slow retry; starting a new turn must shorten it to 2s.
  board.mode = "ok";
  board.body = { state: "active", signedIn: false, url: "https://portal.example.test/orders" };
  const before = board.gets;
  await React.act(async () => { store.watchBrowser(true); });
  await advance(2500);
  assert(board.gets > before && store.browserSnapshot().session?.state === "active", "starting a turn shortens a pending 30s retry to 2s");
  board.body = { state: "handoff", signedIn: false, url: "https://login.supplier-example.test/sign-in", instructions: "Sign in." };
  await React.act(async () => { await store.refreshBrowser(); });
  await settle();
  equal(store.browserSnapshot().session?.state, "handoff", "out-of-band read transitioned to handoff");
  board.body = { state: "ended", signedIn: false, url: null, instructions: null };
  await advance(2100);
  equal(store.browserSnapshot().session?.state, "ended", "handoff schedules 2s polling instead of waiting 3s");
  await React.act(async () => { store.watchBrowser(false); });
  await m.unmount();
}

// ===== returning to a visible tab wakes polling immediately =====
{
  const Feed = (props: { running: boolean }) => { store.useBrowserFeed("c1", props.running, "r1"); return null; };
  const hostEl = document.createElement("div");
  document.body.append(hostEl);
  const root = createRoot(hostEl);
  reset({ body: { state: "handoff", signedIn: false, url: "https://login.supplier-example.test/sign-in", instructions: "Sign in." } });
  await React.act(async () => { root.render(React.createElement(Feed, { running: false })); });
  await settle();
  Object.defineProperty(document, "hidden", { value: true, configurable: true });
  const hiddenGets = board.gets;
  await advance(6000);
  equal(board.gets, hiddenGets, "polling stays paused while tab is hidden");
  board.body = { state: "active", signedIn: true, url: "https://portal.example.test/orders", instructions: null };
  Object.defineProperty(document, "hidden", { value: false, configurable: true });
  await React.act(async () => { win.document.dispatchEvent(new win.Event("visibilitychange")); });
  await settle();
  equal(board.gets, hiddenGets + 1, "returning to visible triggers an immediate catch-up read");
  equal(store.browserSnapshot().session?.state, "active", "and sees the updated session at once");
  await React.act(async () => { root.unmount(); });
  hostEl.remove();
  delete (document as any).hidden;
}

// ===== in-flight reopen during handoff -> active keeps the open view-only frame =====
{
  const m = await start({ state: "handoff", signedIn: false, url: "https://login.supplier-example.test/sign-in", instructions: "Sign in." });
  await openTab(m);
  await click(btn(m, "view")!);
  const firstFrame = el(m.host, "iframe[data-bz-frame]") as HTMLIFrameElement;
  await React.act(async () => { firstFrame.dispatchEvent(new win.Event("load")); });
  board.viewHold = true;
  board.viewUrl = "https://live.viewer-example.test/session/NEW-TOKEN";
  await click(btn(m, "view")!);
  assert(btn(m, "view")!.getAttribute("aria-disabled") === "true", "reopen button marks waiting via aria-disabled");
  board.body = { state: "active", signedIn: true, url: "https://portal.example.test/orders", instructions: null };
  await advance(2000);
  assert(el(m.host, "iframe[data-bz-frame]") === firstFrame, "handback cancels reopen and keeps the existing frame node");
  assert(el(m.host, ".bz-viewer")?.hasAttribute("inert"), "kept frame becomes inert view-only");
  await React.act(async () => { board.releaseView!(); });
  await settle();
  assert(el(m.host, "iframe[data-bz-frame]") === firstFrame && firstFrame.getAttribute("src") === VIEWER, "stale reopen resolution never swaps the URL");
  await m.unmount();
}

// ===== header progress bar tracks connecting and iframe loading states =====
{
  const m = await start({ state: "handoff", signedIn: false, url: "https://login.supplier-example.test/sign-in", instructions: "Sign in." });
  await openTab(m);
  assert(!el(m.host, ".bz-head [data-bz-loading]"), "no loading bar before opening view");
  board.viewHold = true;
  await click(btn(m, "view")!);
  assert(!!el(m.host, ".bz-head [data-bz-loading]"), "loading bar appears while connecting");
  await React.act(async () => { board.releaseView!(); });
  await settle();
  equal(el(m.host, ".bz-viewer")?.getAttribute("data-phase"), "loading", "viewer marks loading until iframe load");
  assert(!!el(m.host, ".bz-head [data-bz-loading]"), "loading bar stays while iframe loads");
  await React.act(async () => { el(m.host, "iframe[data-bz-frame]")!.dispatchEvent(new win.Event("load")); });
  equal(el(m.host, ".bz-viewer")?.getAttribute("data-phase"), "open", "viewer transitions to open on load");
  assert(!el(m.host, ".bz-head [data-bz-loading]"), "loading bar clears once loaded");
  await m.unmount();
}

// ===== BrowserCard aria-label, page default width, and tablist keyboard navigation =====
{
  const m = await start({ state: "handoff", signedIn: false, url: "https://login.supplier-example.test/sign-in", instructions: "Sign in." });
  const cardEl = el(m.host, ".bz-card")!;
  const cardAria = cardEl.getAttribute("aria-label") ?? "";
  assert(cardAria.includes("Open Browser") && cardAria.includes("Needs you") && cardAria.includes("login.supplier-example.test"), `BrowserCard aria-label exposes status and host: ${cardAria}`);
  await React.act(async () => {
    canvasStore.openArtifact({ id: "art-md1", version: 1, kind: "md", title: "Notes", bytes: 42 });
    canvasStore.closeDrawer();
  });
  await settle();
  await click(cardEl);
  equal((drawer(m) as HTMLElement).style.width, `${canvasStore.defaultWidthFor("html", 1600)}px`, "Browser panel opens at page width rather than md width");
  const bzTab = tab(m)!;
  await React.act(async () => { bzTab.focus(); });
  await React.act(async () => { bzTab.dispatchEvent(new KeyboardEvent("keydown", { key: "ArrowLeft", bubbles: true, cancelable: true })); });
  await settle();
  assert(canvasStore.canvasSnapshot().open && canvasStore.canvasSnapshot().active === "art-md1", "ArrowLeft selects artifact tab and opens canvas state for ArtifactCard");
  assert(panel(m)!.hasAttribute("hidden"), "Browser panel hides when artifact tab takes focus");
  const artTab = el(m.host, '.cv-tabs [role="tab"][aria-selected="true"]')!;
  equal(text(artTab), "Notes", "active tab is the artifact tab");
  assert(document.activeElement === artTab, "focus moved to the newly selected tab");
  await React.act(async () => { artTab.dispatchEvent(new KeyboardEvent("keydown", { key: "ArrowRight", bubbles: true, cancelable: true })); });
  await settle();
  assert(!panel(m)!.hasAttribute("hidden") && document.activeElement === tab(m), "ArrowRight returns focus and selection to Browser tab");
  await m.unmount();
}

// ===== viewOnly transition while Browser tab is inactive never steals focus =====
{
  const m = await start({ state: "handoff", signedIn: false, url: "https://login.supplier-example.test/sign-in", instructions: "Sign in." });
  await React.act(async () => { canvasStore.openArtifact({ id: "art-html-bg", version: 1, kind: "html", title: "Doc", bytes: 12 }); });
  await settle();
  await click(tab(m)!);
  await click(btn(m, "view")!);
  await React.act(async () => { el(m.host, "iframe[data-bz-frame]")!.dispatchEvent(new win.Event("load")); });
  await React.act(async () => { canvasStore.openArtifact({ id: "art-html-bg", version: 1, kind: "html", title: "Doc", bytes: 12 }); });
  await settle();
  (document.activeElement as HTMLElement | null)?.blur?.();
  equal(document.activeElement, document.body, "focus starts on body while artifact tab is active");
  board.body = { state: "active", signedIn: true, url: "https://portal.example.test/orders", instructions: null };
  await advance(2000);
  assert(document.activeElement === document.body, "inactive Browser tab does not pull focus when viewOnly engages");
  await m.unmount();
}

// App canvases cannot expand past the workspace or cover the right assistant.
{
  reset({ body: { state: "active", signedIn: false, url: "https://portal.example.test/orders" } });
  canvasStore.resetCanvas("c1", "app:c1", "app");
  let room = canvasStore.MIN_WIDTH;
  const workspace = document.createElement("section");
  workspace.id = "app-shell-workspace";
  workspace.getBoundingClientRect = () => new win.DOMRect(208, 40, room, 600);
  document.body.append(workspace);
  const m = await mount();
  await React.act(async () => {
    store.feedBrowser("c1");
    canvasStore.openArtifact({ id: "capped-doc", version: 1, kind: "md", title: "Capped document", bytes: 12 });
  });
  await settle();
  const artifactExpand = () => m.host.querySelector<HTMLButtonElement>('.cv-pane [aria-label="Expand canvas"]');
  const browserExpand = () => m.host.querySelector<HTMLButtonElement>('.cv-tabactions [aria-label="Expand canvas"]');
  assert(artifactExpand()?.disabled, "artifact cannot expand when the workspace is full");
  await click(el(m.host, "#bz-tab")!);
  assert(browserExpand()?.disabled, "browser cannot expand when the workspace is full");
  assert(!el(m.host, ".bz-title") && el(m.host, "#bz-panel")?.getAttribute("aria-labelledby") === "bz-tab", "the tab names Browser without a duplicate title row");
  await click(el(m.host, '.cv-tab:not([data-kind="session"]) [role="tab"]')!);
  assert(Number.parseFloat(drawer(m)!.style.top) >= workspace.getBoundingClientRect().top, "app cover mode leaves the board header above the canvas");
  await React.act(async () => {
    room = 1100;
    Object.defineProperty(win, "innerWidth", { value: 2000, configurable: true, writable: true });
    win.dispatchEvent(new Event("resize"));
  });
  await settle();
  await click(el(m.host, "#bz-tab")!);
  const normalBrowserWidth = Number.parseFloat(document.documentElement.style.getPropertyValue("--canvas-w"));
  await click(el(m.host, '.cv-tab:not([data-kind="session"]) [role="tab"]')!);
  assert(artifactExpand() && !artifactExpand()!.disabled, "artifact offers expansion when there is room");
  const normalArtifactWidth = Number.parseFloat(document.documentElement.style.getPropertyValue("--canvas-w"));
  await click(artifactExpand()!);
  equal(Number.parseFloat(document.documentElement.style.getPropertyValue("--canvas-w")), room, "expansion fills the available workspace");
  assert(room > normalArtifactWidth, "expansion actually widens the canvas");
  await click(el(m.host, "#bz-tab")!);
  assert(browserExpand() && !browserExpand()!.disabled, "browser offers expansion in the tab bar when there is room");
  await click(browserExpand()!);
  equal(Number.parseFloat(document.documentElement.style.getPropertyValue("--canvas-w")), normalBrowserWidth, "the Browser control restores the Browser width");
  await click(el(m.host, '.cv-tab:not([data-kind="session"]) [role="tab"]')!);
  equal(Number.parseFloat(document.documentElement.style.getPropertyValue("--canvas-w")), normalArtifactWidth, "collapse also restores the artifact width");
  await m.unmount();
  workspace.remove();
}

// ===== CAD-2829: user Start, Take over, active preview, signed-in badge, quota limit & 404 fallback =====
{
  const m = await start({ state: "none", signedIn: false, url: null, instructions: null, quota: { active: 0, limit: 2 } });
  await openTab(m);
  assert(text(panel(m)).includes("0 / 2 active"), "empty state shows quiet workspace quota count");
  const startBtn = btn(m, "start")!;
  assert(startBtn && text(startBtn) === "Start browser", "Start browser action is available on none");
  await click(startBtn);
  equal(board.starts, 1, "clicking Start browser calls POST /api/browser/start");
  equal(board.views, 1, "Start browser opens Live View immediately");
  assert(el(m.host, "iframe[data-bz-frame]") !== null, "Live View iframe mounts after start");
  await m.unmount();
}

{
  const m = await start({ state: "active", signedIn: true, url: "https://portal.example.test/rates", instructions: null });
  board.previewData = "c3ludGhldGlj";
  await openTab(m);
  assert(text(el(m.host, ".bz-badge")).includes("Reading · Read-only"), "signed-in active badge indicates Read-only");
  const img = el(m.host, ".bz-preview img") as HTMLImageElement | null;
  assert(img && img.src === "data:image/jpeg;base64,c3ludGhldGlj", "active state displays sanitized preview image");
  const takeBtn = btn(m, "takeover")!;
  assert(takeBtn && !takeBtn.classList.contains("btn-primary"), "Take over is offered as secondary action");
  await React.act(async () => {
    canvasStore.openArtifact({ id: "joined-doc", version: 1, kind: "md", title: "Joined document" });
  });
  await click(el(m.host, "#bz-tab")!);
  assert(el(m.host, '.bz-badge[title="Reading · Read-only"] svg'), "a signed-in Browser stays visibly read-only with multiple tabs");
  assert(!el(m.host, "#bz-heading"), "the lock does not bring back the duplicate Browser title");
  await click(takeBtn);
  equal(board.takeovers, 1, "Take over calls POST /api/browser/handoff");
  equal(board.views, 1, "Take over opens Live View");
  await m.unmount();
}

{
  const m = await start({ state: "ended", signedIn: false, url: null, instructions: null, quota: { active: 2, limit: 2 } });
  board.startStatus = 429;
  await openTab(m);
  await click(btn(m, "start")!);
  assert(text(panel(m)).includes("Workspace browser limit reached"), "429 transitions cleanly to quota_limit state");
  board.startStatus = 404;
  await click(btn(m, "start")!);
  assert(toasts.some((msg) => msg.includes("isn't supported")), "404 on older board degrades with a clear toast");
  await m.unmount();
}

// ===== BrowserHeaderToggle: gated on availability, toggles Browser panel =====
{
  const unavailable = await start({ state: "none", signedIn: false, url: null, instructions: null }, "unavailable");
  const unavailHost = document.createElement("div");
  const unavailRoot = createRoot(unavailHost);
  await React.act(async () => {
    unavailRoot.render(React.createElement(LocaleProvider, null, React.createElement(BrowserHeaderToggle)));
  });
  assert(unavailHost.querySelector("[data-browser-toggle]") === null, "BrowserHeaderToggle hides when browser is unavailable");
  await React.act(async () => { unavailRoot.unmount(); });
  await unavailable.unmount();

  const m = await start({ state: "none", signedIn: false, url: null, instructions: null });
  const toggleHost = document.createElement("div");
  document.body.append(toggleHost);
  const toggleRoot = createRoot(toggleHost);
  const renderToggle = (canPickEffort = true) => React.act(async () => {
    toggleRoot.render(React.createElement(LocaleProvider, null,
      React.createElement(BrowserHeaderToggle),
      React.createElement(ComposerModelControls, {
        master: {
          alias: "master",
          provider: "cadence",
          endpoint_kind: "durable_object",
          live: true,
          model: "fixture/reasoning",
          effort: "low",
          identity: { name: "Assistant", tone: null, look: "robot", revision: "1" },
        },
        readOnly: false,
        canPickEffort,
      }),
    ));
  });
  await renderToggle();
  const toggleBtn = () => toggleHost.querySelector<HTMLButtonElement>("[data-browser-toggle]");
  assert(toggleBtn() !== null && toggleBtn()!.getAttribute("aria-pressed") === "false", "BrowserHeaderToggle renders unpressed when Browser drawer is closed");
  assert(toggleBtn()!.querySelector("svg") && toggleBtn()!.querySelector(".bz-dot") && !toggleBtn()!.textContent?.trim() && toggleBtn()!.getAttribute("aria-label")?.includes("No session"), "header toggle shows only icon and dot, with accessible action and state");
  await click(toggleBtn()!);
  assert(toggleBtn()!.getAttribute("aria-pressed") === "true" && !panel(m)!.hasAttribute("hidden"), "BrowserHeaderToggle opens Browser panel and marks pressed");
  await click(toggleBtn()!);
  assert(toggleBtn()!.getAttribute("aria-pressed") === "false" && (panel(m) === null || panel(m)!.hasAttribute("hidden")), "second click closes Browser drawer");

  await click(toggleBtn()!);
  for (const [triggerSelector, popupFocusSelector] of [
    ["[data-composer-model]", "[data-composer-model-search]"],
    ["[data-composer-effort]", ".composer-pop-effort [role='menuitemradio']"],
  ]) {
    const trigger = el(toggleHost, triggerSelector);
    assert(trigger !== null, `${triggerSelector} is available with Browser open`);
    await click(trigger);
    const popupFocus = el(document, popupFocusSelector);
    assert(popupFocus !== null, `${triggerSelector} opens its picker`);
    assert(document.activeElement === popupFocus, "opening the picker focuses its first keyboard control");
    await esc(popupFocus);
    assert(trigger.getAttribute("aria-expanded") === "false" && document.activeElement === trigger, "Escape closes only the picker and returns focus to its trigger");
    assert(toggleBtn()!.getAttribute("aria-pressed") === "true" && !panel(m)!.hasAttribute("hidden"), "Escape with a picker open leaves Browser Canvas open");
  }
  await click(toggleBtn()!);
  assert(panel(m) === null, "activating Browser after dismissing a picker closes the drawer rather than reopening it");
  await click(toggleBtn()!);
  const model = el(toggleHost, "[data-composer-model]")!;
  await click(model);
  await React.act(async () => { toggleBtn()!.focus(); });
  await esc(toggleBtn()!);
  assert(model.getAttribute("aria-expanded") === "false" && document.activeElement === model, "Escape dismisses the picker even after focus leaves it");
  assert(toggleBtn()!.getAttribute("aria-pressed") === "true" && panel(m) !== null, "Escape outside the picker still leaves Canvas open");
  await esc(toggleBtn()!);
  assert(panel(m) === null, "Escape without an open picker still closes Browser Canvas");
  await click(toggleBtn()!);
  await click(el(toggleHost, "[data-composer-effort]")!);
  assert(el(document, ".composer-pop-effort") !== null, "effort picker is open before it becomes unavailable");
  await renderToggle(false);
  assert(el(document, ".composer-pop-effort") === null, "an unavailable picker is removed");
  await esc(toggleBtn()!);
  assert(panel(m) === null, "a removed picker does not intercept Canvas Escape");
  await renderToggle();
  assert(el(document, ".composer-pop-effort") === null, "restoring effort availability does not reopen a dismissed picker");
  await React.act(async () => { toggleRoot.unmount(); });
  toggleHost.remove();
  await m.unmount();
}

{
  // ===== CAD-2899: noValidate, inline URL error & auto-prepend https:// =====
  const m = await start({ state: "none", signedIn: false, url: null, instructions: null, quota: { active: 0, limit: 2 } });
  await openTab(m);
  const launchForm = el(m.host, "form.bz-launch") as HTMLFormElement | null;
  assert(launchForm !== null && launchForm.noValidate === true, "Browser launch form disables native HTML5 validation");
  const urlInput = el(m.host, "input.bz-url-input") as HTMLInputElement | null;
  assert(urlInput !== null && urlInput.type === "url", "Browser URL input keeps url type under noValidate");

  const setUrl = async (val: string) => {
    await React.act(async () => {
      Object.getOwnPropertyDescriptor(win.HTMLInputElement.prototype, "value")!.set!.call(urlInput!, val);
      urlInput!.dispatchEvent(new win.Event("input", { bubbles: true }));
    });
    await settle();
  };

  await setUrl("javascript:alert(1)");
  await click(btn(m, "start")!);
  equal(board.starts, 0, "invalid URL does not call POST /api/browser/start");
  const errEl = el(m.host, "#bz-url-err");
  assert(errEl !== null && errEl.getAttribute("role") === "alert" && text(errEl).length > 0, "invalid URL renders inline role=alert error");

  await setUrl("favcrm.io");
  await click(btn(m, "start")!);
  equal(board.starts, 1, "scheme-less URL submits POST /api/browser/start");
  equal(board.body.url, "https://favcrm.io", "scheme-less URL auto-prepends https://");
  assert(el(m.host, "#bz-url-err") === null, "valid submit clears inline URL error");
  await m.unmount();
}
console.log("browser canvas tests passed");
}
main().then(() => process.exit(0), (e) => { console.error(e); process.exit(1); });
