/** CAD-2027: a hosted board offers only what it can run, and says so plainly. */
import type * as Navigation from "../screen-ui/src/navigation";
import type * as HostNavigation from "../src/ui/hostNavigation";
import { streamFixture } from "./streamFixture";
import type * as HappyDOM from "happy-dom";
import type * as ReactModule from "react";
import type * as ReactDOM from "react-dom/client";
import type * as HomeModule from "../src/features/home/Home";
import type * as Locale from "../src/lib/locale";
import type * as Stores from "../src/lib/resources";
import type * as Identity from "../src/features/assistant/AssistantIdentity";
declare function require<T>(name: string): T;
const { Window } = require<typeof HappyDOM>("happy-dom");
const win = new Window({ url: "http://localhost/" });
for (const key of ["window", "document", "navigator", "Node", "Element", "HTMLElement", "HTMLInputElement", "HTMLTextAreaElement", "HTMLButtonElement", "MutationObserver", "ResizeObserver", "IntersectionObserver", "getComputedStyle", "localStorage", "sessionStorage", "CustomEvent", "Event", "KeyboardEvent", "MouseEvent", "location", "history", "DOMParser"] as const)
  Object.defineProperty(globalThis, key, { value: key === "window" ? win : win[key], configurable: true });
for (const key of ["addEventListener", "removeEventListener", "requestAnimationFrame", "cancelAnimationFrame"] as const)
  Object.defineProperty(globalThis, key, { value: win[key].bind(win), configurable: true });
Object.defineProperty(globalThis, "IS_REACT_ACT_ENVIRONMENT", { value: true });
const loader = require<{ prototype: { require: (this: unknown, id: string) => unknown } }>("module");
const originalRequire = loader.prototype.require;
loader.prototype.require = function (this: unknown, id: string) {
  if (id.endsWith(".css")) return {};
  if (id === "@hugeicons/core-free-icons") return new Proxy({}, { get: () => ({}) });
  if (id === "@hugeicons/react" || id === "remark-gfm") return { HugeiconsIcon: () => null };
  if (id === "react-markdown") return { __esModule: true, default: ({ children }: { children: string }) => children };
  return originalRequire.call(this, id);
};
const React = require<typeof ReactModule>("react");
const { createRoot } = require<typeof ReactDOM>("react-dom/client");
const Home = require<typeof HomeModule>("../src/features/home/Home").default;
const { LocaleProvider } = require<typeof Locale>("../src/lib/locale");
const { NavigationProvider } = require<typeof Navigation>("../screen-ui/src/navigation");
const { hostNavigation } = require<typeof HostNavigation>("../src/ui/hostNavigation");
const { resources } = require<typeof Stores>("../src/lib/resources");
const { AssistantAboutButton, AssistantActorProvider, useConversationActor } = require<typeof Identity>("../src/features/assistant/AssistantIdentity");
const { setImmediate: nextTurn } = require<{ setImmediate: () => Promise<void> }>("node:timers/promises");

const master = {
  alias: "master", provider: "cadence", endpoint_kind: "durable_object", live: true,
  model: "deepseek/flash", model_label: "deepseek/flash", effort: null, context: null,
  identity: { name: null, tone: null, look: "robot", revision: "fixture" },
  session: { id: "home-thread", messages: null, streaming: false, compacting: false },
  commands: [] as string[], turn: null, queue: [], queued: 0,
};
// Another conversation on a hosted board, served a different model from Home.
const paneMaster = {
  ...master, model: "pane/model", model_label: "pane/model",
  actor_identity: {
    scope: "personal", conversation_id: "app-a",
    identity: { name: "Ada", tone: null, look: "robot", revision: 1 },
  },
};
const requests: string[] = [];
let stopAnswer: unknown = null;
const json = (value: unknown) => new Response(JSON.stringify(value), { headers: { "Content-Type": "application/json" } });
globalThis.fetch = async (input, init) => {
  const url = new URL(String(input), "http://localhost");
  if (url.pathname.endsWith("/stream")) return streamFixture(url.href, master as never, init?.signal);
  requests.push(`${init?.method ?? "GET"} ${url.pathname}`);
  if (url.pathname === "/api/threads/master") return json({ thread: { id: "home-thread", alias: "master" }, conversation: "home-thread", entries: [], more_before: false });
  if (url.pathname === "/api/master/state" && url.searchParams.get("conversation") === "app-a") return json(paneMaster);
  if (url.pathname === "/api/master/state") return json(master);
  if (url.pathname === "/api/agents") return json({ daemon: "reachable", agents: [{ alias: "master", state: "running" }], totals: null });
  if (url.pathname === "/api/meta") return json({ operator: true, read_only: false });
  if (url.pathname === "/api/master/command" && stopAnswer !== null) return json(stopAnswer);
  return new Response(JSON.stringify({ ok: false }), { status: 501, headers: { "Content-Type": "application/json" } });
};
function assert(value: unknown, why: string): asserts value { if (!value) throw new Error(why); }
async function main() {
  const host = document.createElement("div"); document.body.append(host);
  const root = createRoot(host);
  const settle = async () => { for (let i = 0; i < 6; i++) await React.act(async () => { await nextTurn(); }); };
  const mount = async (hosted: boolean, operator?: boolean) => {
    await React.act(async () => {
      root.render(React.createElement(LocaleProvider, null,
        React.createElement(NavigationProvider, { adapter: hostNavigation, children: React.createElement(Home, {
          readOnly: false, hosted, operator, overview: resources.overview.get(),
          onOpenIssue: () => undefined, onOpenDecision: () => undefined,
          permissionsHref: "/permissions", resolveAppPath: () => null,
        }) })));
    });
    await settle();
    await React.act(async () => {
      resources.agents.write(() => ({ daemon: "reachable", agents: [{ alias: "master", state: "running" }], totals: null }) as never);
    });
    await settle();
  };
  const box = () => host.querySelector<HTMLTextAreaElement>("[data-composer] textarea")!;
  const type = async (text: string) => {
    const setter = Object.getOwnPropertyDescriptor(win.HTMLTextAreaElement.prototype, "value")!.set!;
    await React.act(async () => {
      setter.call(box(), text);
      box().dispatchEvent(new win.Event("input", { bubbles: true }) as unknown as Event);
    });
    await settle();
  };
  const enter = async () => {
    await React.act(async () => {
      box().dispatchEvent(new win.KeyboardEvent("keydown", { key: "Enter", bubbles: true, cancelable: true }) as unknown as Event);
    });
    await settle();
  };
  const menu = () => Array.from(host.querySelectorAll(".slashmenu [role=option]")).map((row) => row.textContent ?? "");

  await mount(true, true);
  assert(box() !== null, "the composer is on the page");
  assert(host.querySelector(".master-chips .chip-btn") === null, "a hosted board shows no model chip");
  assert(!requests.some((r) => r.includes("/api/master/models")), "a hosted chip reads no model list");

  const about = host.querySelector<HTMLButtonElement>('[aria-label^="About"]');
  assert(about, "the About button is on the page");
  await React.act(async () => { about.click(); });
  await settle();
  assert(document.body.querySelector("[data-assistant-model]")?.textContent?.includes("deepseek/flash"), "About shows the model");
  assert(document.querySelector('.assistant-about[data-identity-state="ready"]'), "the identity fixture is ready");
  assert(!document.querySelector(".assistant-about")?.textContent?.includes("View assistant profile"),
    "a tenant response missing its actor projection never offers a profile link");
  await React.act(async () => {
    document.dispatchEvent(new win.KeyboardEvent("keydown", { key: "Escape", bubbles: true }) as unknown as Event);
  });
  await settle();

  await type("/");
  assert(menu().length === 2 && menu().some((row) => row.includes("/help")) && menu().some((row) => row.includes("/skills")), "an unadvertised hosted menu offers only local Help and Skills");

  requests.length = 0;
  await type("/compact");
  await enter();
  assert(!requests.some((r) => r.startsWith("POST")), `an unavailable command sends nothing (got ${requests.join(", ")})`);
  assert(box()?.value === "" && menu().length === 0, "a submitted command leaves the box empty and the menu closed");
  const card = host.querySelector('[data-cmd="compact"]');
  assert(card?.textContent?.includes("not available"), "the card says it is not available");
  assert(!card?.textContent?.includes("failed"), "an unavailable command did not fail");

  requests.length = 0;
  await type("/permissions");
  await enter();
  assert(!requests.some((r) => r.startsWith("POST") || r.includes("/api/master/permissions")), `hosted /permissions sends and reads nothing (got ${requests.join(", ")})`);
  const permCard = host.querySelector('[data-cmd="permissions"]');
  assert(permCard?.textContent?.includes("not available"), "hosted /permissions says it is not available");

  // No such verb: the words may be a message, and they must not be lost.
  const prose = "/tmp is full and the nightly backup stopped";
  requests.length = 0;
  await type(prose);
  await enter();
  assert(!requests.some((r) => r.startsWith("POST")), `an unknown verb sends nothing (got ${requests.join(", ")})`);
  assert(box()?.value === prose, "an unknown verb keeps the operator's text");
  assert(host.querySelector('[data-cmd="tmp"]'), "and says it was refused");
  for (const words of ["/compact the nightly logs before the audit", "/help me fix the login bug"]) {
    await type(words);
    await enter();
    assert(box()?.value === words, `words after a verb that did not run stay in the box: ${words}`);
  }

  // A bare refused verb is replaced by the next keystroke, so `/nosuch` then
  // `/new` is not sent as `/nosuch/new`. Words are not selected away.
  await type("/nosuch");
  await enter();
  assert(box()?.value === "/nosuch" && box()?.selectionStart === 0 && box()?.selectionEnd === 7, "a bare refused verb is selected");
  await type(prose);
  await enter();
  assert(box()?.value === prose && box()?.selectionStart === box()?.selectionEnd, "a refused line with words is not selected");

  await type("/help");
  await enter();
  assert(!host.querySelector('[data-cmd="compact"]'), "the next send clears a command's answer");
  const help = host.querySelector('[data-cmd="help"]')?.textContent ?? "";
  assert(!help.includes("/compact") && !help.includes("/model") && !help.includes("/permissions"), "help lists only what this board can run");
  assert(help.includes("/skills") && help.includes("Browse approved workspace skills"), "help identifies the local skills browser");

  // A board that advertises a verb gets it in the menu and sends it.
  await React.act(async () => { root.render(null); });
  await settle();
  master.commands = ["new", "stop"];
  await React.act(async () => { resources.masterState.write(() => master as never); });
  await mount(true);
  await type("/");
  assert(menu().length === 4 && menu().some((row) => row.includes("/new")) && menu().some((row) => row.includes("/stop")), "a hosted menu adds the server’s advertised verbs");
  requests.length = 0;
  stopAnswer = { ok: true, result: "Started fresh. Your earlier messages stay here, and the assistant no longer uses them." };
  await type("/new");
  await enter();
  stopAnswer = null;
  assert(requests.includes("POST /api/master/command"), "an advertised command is sent");
  assert(host.querySelector('[data-cmd="new"]') === null, "bare /new renders no command card");
  assert(host.querySelector("[data-session-reset]") !== null, "bare /new renders a quiet session divider");
  // A verb that takes nothing, followed by words, is a sentence and does not run.
  requests.length = 0;
  const sentence = "/new hire starts Monday";
  await type(sentence);
  await enter();
  assert(!requests.some((r) => r.startsWith("POST")), `words after a no-argument verb send nothing (got ${requests.join(", ")})`);
  assert(box()?.value === sentence, "and stay in the box");
  assert(host.querySelector('[data-cmd="new"]')?.textContent?.includes("takes nothing after its name"), "and the card says why");
  assert(host.querySelector('[data-cmd="new"]')?.textContent?.includes("not run") && !host.querySelector('[data-cmd="new"]')?.textContent?.includes("not available"), "and does not call an available verb unavailable");

  // Stopping withdraws what was queued, and the board hands it back.
  await React.act(async () => { root.render(null); });
  await settle();
  master.commands = ["stop"];
  (master as { turn: unknown }).turn = { state: "working", message: "turn-1", conversation: "home-thread" };
  stopAnswer = { ok: true, result: "Stopped.", withdrawn: ["queued-1"] };
  await mount(true);
  await React.act(async () => {
    resources.masterThread.write((state) => ({
      ...state!,
      entries: [{ seq: 1, role: "operator", kind: "message", message: "turn-1", text: "Go" }],
      pending: [{ message: "queued-1", text: "And then this", state: "sent", at: 1 }],
    }));
    resources.masterState.write(() => master as never);
  });
  await settle();
  const stop = host.querySelector<HTMLButtonElement>('[aria-label="Stop this turn"]');
  assert(stop, "a named hosted turn offers Stop");
  await React.act(async () => { stop.click(); });
  await settle();
  const handedBack = resources.masterThread.get().data?.pending.find((row) => row.text === "And then this");
  assert(handedBack?.state === "failed", "a withdrawn message is no longer sending");
  assert(handedBack?.message !== "queued-1", "a Retry must not reuse the withdrawn id, which the engine would treat as already handled");
  assert(Array.from(host.querySelectorAll("button")).some((button) => button.textContent === "Retry"), "a withdrawn message offers Retry");
  assert(!host.querySelector('[data-cmd="stop"]'), "a row handed back needs no separate notice");
  // A message queued from another tab has no row here, so the notice carries it.
  await React.act(async () => { resources.masterThread.write((state) => ({ ...state!, pending: [] })); });
  await settle();
  stopAnswer = { ok: true, result: "Stopped.", withdrawn: ["from-another-tab"] };
  await React.act(async () => { host.querySelector<HTMLButtonElement>('[aria-label="Stop this turn"]')!.click(); });
  await settle();
  assert(host.querySelector('[data-cmd="stop"]')?.textContent?.includes("A queued message was withdrawn too"), "a withdrawal with no row here still says so");
  // Typed, the notice is its own card beside the command's answer.
  await React.act(async () => {
    resources.masterThread.write((state) => ({ ...state!, pending: [] }));
    resources.masterState.write(() => master as never);
  });
  await settle();
  await type("/stop");
  await enter();
  const typed = Array.from(host.querySelectorAll('[data-cmd="stop"]')).map((card) => card.textContent ?? "");
  assert(typed.length === 2, `a typed stop shows its answer and the notice (got ${typed.length})`);
  assert(typed.some((text) => text.includes("Stopped.")) && typed.some((text) => text.includes("A queued message was withdrawn too")), "the typed stop's notice is not overwritten by its answer");
  stopAnswer = null;
  (master as { turn: unknown }).turn = null;

  // About in another conversation names that conversation's model, not Home's.
  await React.act(async () => { root.render(null); });
  await settle();
  function Pane() {
    const actor = useConversationActor({ data: { ...master, actor_identity: paneMaster.actor_identity }, status: "ready" } as never, false, "app-a", null);
    return React.createElement(AssistantActorProvider, { actor, children: React.createElement(AssistantAboutButton) });
  }
  await React.act(async () => { root.render(React.createElement(LocaleProvider, null, React.createElement(Pane))); });
  await settle();
  await React.act(async () => { host.querySelector<HTMLButtonElement>(".assistant-about-trigger")?.click(); });
  await settle();
  const paneModel = document.body.querySelector("[data-assistant-model]")?.textContent ?? "";
  assert(paneModel.includes("pane/model") && !paneModel.includes("deepseek"), `About reads the pane's own conversation (got "${paneModel}")`);
  await React.act(async () => {
    document.dispatchEvent(new win.KeyboardEvent("keydown", { key: "Escape", bubbles: true }) as unknown as Event);
  });
  await settle();

  // A native board keeps everything, whatever its provider's partial list says.
  await React.act(async () => { root.render(null); });
  await settle();
  master.commands = ["state", "stats"];
  await React.act(async () => { resources.masterState.write(() => master as never); });
  requests.length = 0;
  await mount(false);
  await type("/");
  assert(menu().length === 11, `a native menu keeps every verb (got ${menu().length})`);
  assert(menu().some((row) => row.includes("/permissions")), "native menu includes /permissions");
  assert(host.querySelector<HTMLButtonElement>("[data-composer-model]")?.disabled === false, "a native model picker stays enabled");

  // CAD-2319: `offeredCommands` excludes `permissions` whenever hosted !== false,
  // even when `/api/meta` is unresolved (null) or a hosted board advertises it.
  const { offeredCommands } = require("../src/features/home/master") as typeof import("../src/features/home/master");
  assert(!offeredCommands(null, ["permissions"]).some((c) => c.name === "permissions"), "unresolved hosted (null) excludes /permissions");
  assert(!offeredCommands(true, ["permissions"]).some((c) => c.name === "permissions"), "hosted (true) excludes /permissions even if advertised");
  assert(offeredCommands(false, []).some((c) => c.name === "permissions"), "native (false) keeps /permissions");

  // CAD-2319: hosted Home (hosted=null or true) never reads `/api/master/permissions`
  // even when the transcript carries a permission request entry, and native Home
  // requires operator=true for writable permission controls.
  const threadEntriesFixture: Record<string, unknown>[] = [
    { seq: 1, role: "system", kind: "system", text: "Permission requested (perm-h1, risk high): ls", payload: { source: "permission" } },
  ];
  (master as { turn: unknown }).turn = {
    state: "working",
    message: "m-perm",
    conversation: "home-thread",
    summary: null,
    since: 1,
  };
  let hostedPermFetchCount = 0;
  const baseFetch = globalThis.fetch;
  globalThis.fetch = async (input, init) => {
    const url = new URL(String(input), "http://localhost");
    if (url.pathname === "/api/threads/master") {
      return json({ thread: { id: "home-thread", alias: "master" }, conversation: "home-thread", entries: threadEntriesFixture, more_before: false });
    }
    if (url.pathname === "/api/master/permissions") {
      hostedPermFetchCount += 1;
      return json({
        requests: [{ id: "perm-h1", command: "ls", cwd: "/tmp", reason: "Inspect", risk: "high", status: "pending", expires_at: 9999999999, prefix: null }],
        rules: [],
      });
    }
    return baseFetch(input, init);
  };
  await React.act(async () => { root.render(null); });
  await settle();
  await React.act(async () => {
    resources.masterState.write(() => ({ ...master }) as never);
    resources.agents.write(() => ({ daemon: "reachable", agents: [{ alias: "master", state: "running" }], totals: null }) as never);
    await resources.masterThread.refresh();
  });
  await settle();

  hostedPermFetchCount = 0;
  await React.act(async () => {
    root.render(React.createElement(LocaleProvider, null, React.createElement(Home, {
      readOnly: false, hosted: null, overview: resources.overview.get(),
      onOpenIssue: () => undefined, onOpenDecision: () => undefined,
      permissionsHref: "/permissions", resolveAppPath: () => null,
    })));
  });
  await settle();
  assert(hostedPermFetchCount === 0, `hosted=null Home makes zero /api/master/permissions reads (got ${hostedPermFetchCount})`);
  assert(host.querySelector("[data-turn-allow-once]") === null, "hosted=null Home shows no writable TurnBar Allow once");

  await React.act(async () => {
    root.render(React.createElement(LocaleProvider, null, React.createElement(Home, {
      readOnly: false, hosted: true, overview: resources.overview.get(),
      onOpenIssue: () => undefined, onOpenDecision: () => undefined,
      permissionsHref: "/permissions", resolveAppPath: () => null,
    })));
  });
  await settle();
  assert(hostedPermFetchCount === 0, `hosted=true Home makes zero /api/master/permissions reads even with ThreadPermission entry (got ${hostedPermFetchCount})`);

  await React.act(async () => {
    root.render(React.createElement(LocaleProvider, null, React.createElement(Home, {
      readOnly: false, hosted: false, operator: false, overview: resources.overview.get(),
      onOpenIssue: () => undefined, onOpenDecision: () => undefined,
      permissionsHref: "/permissions", resolveAppPath: () => null,
    })));
  });
  await settle();
  assert(hostedPermFetchCount >= 1, "native Home reads /api/master/permissions for pending request");
  assert(host.querySelector("[data-turn-bar][data-state='needs_approval']") !== null, "native Home with operator=false still shows TurnBar approval state");
  assert(host.querySelector("[data-turn-allow-once]") === null, "native Home with operator=false hides writable TurnBar Allow once");
  await React.act(async () => {
    root.render(React.createElement(LocaleProvider, null, React.createElement(Home, {
      readOnly: false, hosted: false, operator: true, overview: resources.overview.get(),
      onOpenIssue: () => undefined, onOpenDecision: () => undefined,
      permissionsHref: "/permissions", resolveAppPath: () => null,
    })));
  });
  await settle();
  assert(host.querySelector("[data-turn-bar][data-state='needs_approval']") !== null, "native Home with operator=true shows TurnBar approval state");
  assert(host.querySelector("[data-turn-allow-once]") !== null, "native Home with operator=true enables TurnBar Allow once");
  (master as { turn: unknown }).turn = null;
  globalThis.fetch = baseFetch;

  await React.act(async () => { root.unmount(); });
  await win.happyDOM.close();
  console.log("hosted commands checks passed");
}
void main();
