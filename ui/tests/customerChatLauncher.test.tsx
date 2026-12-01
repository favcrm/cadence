import type * as ReactModule from "react";
import type * as ReactDomClient from "react-dom/client";
import type * as LocaleModule from "../src/lib/locale";
import type * as OutletModule from "../src/features/workspace-apps/screen/ScreenOutlet";
import type * as ConversationModule from "../src/features/app-shell/conversationClient";
import type { Window as HappyWindow } from "happy-dom";
declare function require(name: string): unknown;
const { Window } = require("happy-dom") as { Window: typeof HappyWindow };
const win = new Window({ url: "http://localhost/" });
const browserGlobals = win as unknown as Record<string, unknown>;
for (const name of ["window", "document", "Node", "Element", "HTMLElement", "navigator", "Event", "MouseEvent", "location", "localStorage", "sessionStorage"])
  Object.defineProperty(globalThis, name, { value: name === "window" ? win : browserGlobals[name], configurable: true, writable: true });
Object.defineProperty(globalThis, "IS_REACT_ACT_ENVIRONMENT", { value: true });
const cryptoModule = require("crypto") as { webcrypto: Crypto };
Object.defineProperty(globalThis, "crypto", { value: cryptoModule.webcrypto, configurable: true });
const loader = require("module") as { prototype: { require: (this: unknown, ...args: unknown[]) => unknown } };
const originalRequire = loader.prototype.require;
loader.prototype.require = function(this: unknown, ...args: unknown[]) {
  const id = args[0] as string;
  if (id.endsWith(".css")) return {};
  if (id === "@hugeicons/core-free-icons") return new Proxy({}, { get: () => ({}) });
  if (id === "@hugeicons/react") return { HugeiconsIcon: () => null };
  return originalRequire.apply(this, args);
};
const React = require("react") as typeof ReactModule;
const { createRoot } = require("react-dom/client") as typeof ReactDomClient;
const { LocaleProvider } = require("../src/lib/locale") as typeof LocaleModule;
const { CustomerChatButton } = require("../src/features/workspace-apps/screen/ScreenOutlet") as typeof OutletModule;
const { createConversation, selectConversation } = require("../src/features/app-shell/conversationClient") as typeof ConversationModule;
function assert(value: unknown, message: string): asserts value { if (!value) throw new Error(message); }

async function main() {
  const host = document.createElement("div"); document.body.append(host);
  const root = createRoot(host);
  let resolve!: () => void;
  let reject!: (error: Error) => void;
  let current!: () => boolean;
  const calls: string[] = [];
  const launch = (id: string, isCurrent: () => boolean) => {
    calls.push(id); current = isCurrent;
    return new Promise<void>((yes, no) => { resolve = yes; reject = no; });
  };
  const render = (id: string) => root.render(React.createElement(LocaleProvider, null,
    React.createElement(CustomerChatButton, { key: id, recordId: id, launch })));
  await React.act(async () => render("a"));
  const button = () => host.querySelector("button")!;
  await React.act(async () => { button().click(); button().click(); });
  assert(calls.length === 1 && button().disabled, "pending launch prevents duplicate clicks");
  await React.act(async () => { reject(new Error("refused")); });
  assert(host.querySelector('[role="alert"]') && !button().disabled, "refusal is visible and retryable");
  await React.act(async () => { button().click(); });
  assert(calls.join(",") === "a,a" && current(), "retry is bound to the selected customer");
  await React.act(async () => render("b"));
  assert(!current(), "changing selection invalidates the in-flight launch");
  await React.act(async () => { resolve(); });
  assert(!host.querySelector('[role="alert"]') && !button().disabled, "old completion does not change the new customer control");
  await React.act(async () => root.unmount());
  const subject = `customer:${"a".repeat(32)}`;
  selectConversation("customer-test", "prior");
  let responseSubject: string | null = null;
  let general = true;
  globalThis.fetch = async (_input, init) => new Response(JSON.stringify(init?.method === "POST"
    ? { conversation: { id: "result", subject: responseSubject, is_general: general } }
    : { conversations: [{ id: "result", subject: responseSubject, is_general: general }] }),
  { status: 200, headers: { "Content-Type": "application/json" } });
  let refused = false;
  try { await createConversation("customer-test", "ctx", subject); } catch { refused = true; }
  assert(refused && localStorage.getItem("chat-conv:customer-test") === "prior", "old host General response is refused without selection");
  responseSubject = subject;
  general = false;
  await createConversation("customer-test", "ctx", subject);
  assert(localStorage.getItem("chat-conv:customer-test") === "result", "matching customer response is selected");
  host.remove();
}
void main().catch((error) => { setTimeout(() => { throw error; }, 0); });
