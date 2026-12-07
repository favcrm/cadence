import type * as HappyDOM from "happy-dom";
import type * as ReactModule from "react";
import type * as ReactDOM from "react-dom/client";
import type * as Locale from "../src/lib/locale";
import type * as Assist from "../src/lib/textAssist";
import type * as AssistantComposerModule from "../src/features/app-shell/chat/AssistantComposer";

declare function require<T>(name: string): T;
declare const process: { exitCode?: number };
const { Window } = require<typeof HappyDOM>("happy-dom");
const win = new Window({ url: "http://localhost/" });
for (const name of ["window", "document", "navigator", "Node", "HTMLElement", "Event", "location", "history", "localStorage", "sessionStorage"] as const) {
  Object.defineProperty(globalThis, name, { value: name === "window" ? win : win[name], configurable: true });
}
Object.defineProperty(globalThis, "IS_REACT_ACT_ENVIRONMENT", { value: true });
const assert = require<{
  equal(actual: unknown, expected: unknown, message?: string): void;
  deepEqual(actual: unknown, expected: unknown, message?: string): void;
}>("node:assert/strict");
const React = require<typeof ReactModule>("react");
const { createRoot } = require<typeof ReactDOM>("react-dom/client");
const { LocaleProvider } = require<typeof Locale>("../src/lib/locale");
const { setTextAssistPreference } = require<typeof Assist>("../src/lib/textAssist");
const AssistantComposer = require<typeof AssistantComposerModule>("../src/features/app-shell/chat/AssistantComposer").default;

async function main() {
  const sent: string[] = [];
  const realSetTimeout = globalThis.setTimeout;
  const realClearTimeout = globalThis.clearTimeout;
  const timers = new Map<number, () => void>();
  let nextTimer = 0;
  globalThis.setTimeout = ((callback: TimerHandler, delay?: number, ...args: unknown[]) => {
    if (delay !== 250 || typeof callback !== "function") return realSetTimeout(callback, delay, ...args);
    const id = ++nextTimer;
    timers.set(id, () => callback(...args));
    return id as unknown as ReturnType<typeof setTimeout>;
  }) as typeof setTimeout;
  globalThis.clearTimeout = ((id: ReturnType<typeof setTimeout>) => {
    if (!timers.delete(id as unknown as number)) realClearTimeout(id);
  }) as typeof clearTimeout;
  const pending: Array<{ input: { request_id: string; draft: string }; signal: AbortSignal; reply(text: string): void }> = [];
  globalThis.fetch = async (path, init) => {
    assert.equal(path, "/api/text-assist");
    if (init?.method !== "POST") return Response.json({ purposes: ["chat"] });
    const signal = init.signal;
    if (!signal) throw new Error("The suggestion request must be cancellable");
    const input = JSON.parse(String(init.body));
    assert.deepEqual(Object.keys(input).sort(), ["draft", "locale", "purpose", "request_id"]);
    assert.equal(input.purpose, "chat");
    return new Promise<Response>(resolve => {
      pending.push({ input, signal, reply: completion => resolve(Response.json({ request_id: input.request_id, completion })) });
    });
  };
  const host = document.createElement("main");
  document.body.append(host);
  const root = createRoot(host);
  const settle = () => React.act(async () => {
    const pendingTimers = [...timers.values()];
    timers.clear();
    for (const fire of pendingTimers) fire();
  });
  const type = async (input: HTMLTextAreaElement, value: string) => {
    await React.act(async () => {
      const setter = Object.getOwnPropertyDescriptor(win.HTMLTextAreaElement.prototype, "value")!.set!;
      setter.call(input, value);
      input.setSelectionRange(value.length, value.length);
      input.dispatchEvent(new win.InputEvent("input", { bubbles: true, inputType: "insertText" }) as unknown as Event);
    });
  };
  const key = async (input: HTMLTextAreaElement, name: string, modifiers: { shiftKey?: boolean; isComposing?: boolean } = {}) => {
    const event = new win.KeyboardEvent("keydown", { key: name, bubbles: true, cancelable: true, ...modifiers });
    await React.act(async () => { input.dispatchEvent(event as unknown as Event); });
    return event.defaultPrevented;
  };
  const paint = () => host.querySelector(".text-assist-ghost")?.textContent ?? null;
  const mount = (scope: string) => React.act(async () => {
    root.render(React.createElement(LocaleProvider, null,
      React.createElement(AssistantComposer, { key: scope, density: "compact", storeKey: scope, block: null, onSend: ({ body }) => { sent.push(body); } })));
  });
  setTextAssistPreference(false);
  await mount("cad2993-a");
  const textarea = host.querySelector("textarea")!;
  await React.act(async () => textarea.focus());
  await type(textarea, "Check the brief");
  await settle();
  assert.deepEqual(pending, [], "ordinary typing never leaves the editor before opt-in");
  assert.equal(await key(textarea, "Tab"), false, "normal Tab is unhindered when there is no ghost");

  await React.act(async () => setTextAssistPreference(true));
  await type(textarea, "Check the brief again");
  await settle();
  assert.equal(pending[0]?.input.draft, "Check the brief again");
  await React.act(async () => pending[0]!.reply(" tomorrow."));
  assert.equal(paint(), " tomorrow.");
  assert.equal(textarea.value, "Check the brief again", "the visible suggestion is not part of the draft");
  assert.equal(await key(textarea, "Tab", { shiftKey: true }), false);
  assert.equal(await key(textarea, "Tab", { isComposing: true }), false);
  const ghost = host.querySelector(".text-assist-ghost")!;
  let ghostRect = new win.DOMRect(10, 40, 70, 16);
  Object.defineProperty(ghost.parentElement!, "getBoundingClientRect", { value: () => new win.DOMRect(0, 0, 200, 50) });
  Object.defineProperty(ghost, "getClientRects", { value: () => [ghostRect] });
  Object.defineProperty(document, "elementFromPoint", { value: () => textarea });
  assert.equal(await key(textarea, "Tab"), false, "a clipped suffix must not intercept native Tab");
  assert.equal(textarea.value, "Check the brief again");
  ghostRect = new win.DOMRect(10, 12, 70, 16);
  assert.equal(await key(textarea, "Tab"), true);
  assert.equal(textarea.value, "Check the brief again tomorrow.");
  assert.equal(paint(), null);
  assert.deepEqual(sent, [], "inserting a suggestion never submits the composer");
  assert.equal(await key(textarea, "Enter"), true);
  assert.deepEqual(sent, ["Check the brief again tomorrow."], "only explicit Send submits the accepted text");

  await type(textarea, "Review the notes");
  await settle();
  await React.act(async () => pending[1]!.reply(" before Friday."));
  assert.equal(await key(textarea, "Escape"), true);
  assert.equal(paint(), null);
  assert.equal(textarea.value, "Review the notes");
  assert.equal(await key(textarea, "Tab"), false);

  await type(textarea, "Review the revised notes");
  await settle();
  await type(textarea, "Review the final notes");
  assert.equal(pending[2]!.signal.aborted, true);
  await React.act(async () => pending[2]!.reply(" OLD."));
  assert.equal(paint(), null, "late results cannot apply to a different revision");
  await settle();
  await mount("cad2993-b");
  await React.act(async () => pending[3]!.reply(" WRONG THREAD."));
  assert.equal(pending[3]!.signal.aborted, true);
  assert.equal(paint(), null, "another editor never paints the retired suggestion");
  assert.equal(host.querySelector("textarea")!.value, "");
  await React.act(async () => { setTextAssistPreference(false); root.unmount(); });
  globalThis.setTimeout = realSetTimeout;
  globalThis.clearTimeout = realClearTimeout;
}

void main().catch(error => { console.error(error); process.exitCode = 1; });
