import type * as ReactTypes from "react";
import type { Root } from "react-dom/client";
import type * as AuthBoundaryModule from "../src/features/auth/AuthBoundary";
import type * as HomeModule from "../src/features/home/Home";
import type * as LocaleModule from "../src/lib/locale";
import type * as PrivateSessionModule from "../src/lib/privateSession";

declare function require<T>(name: string): T;

function assert(value: unknown, message: string): asserts value {
  if (!value) throw new Error(message);
}

function deferred<T>() {
  let resolve!: (value: T) => void;
  const promise = new Promise<T>((complete) => {
    resolve = complete;
  });
  return { promise, resolve };
}

async function main(): Promise<void> {
  type Dom = Window &
    Pick<
      typeof globalThis,
      "Node" | "HTMLElement" | "HTMLInputElement" | "HTMLButtonElement" | "Event" | "MouseEvent"
    >;
  const { Window: BrowserWindow } = require<{ Window: new (options: { url: string }) => Dom }>("happy-dom");
  const win = new BrowserWindow({ url: "http://localhost/" });
  Object.defineProperty(win.navigator, "language", { value: "en-US", configurable: true });
  Object.defineProperty(win.navigator, "languages", { value: ["en-US"], configurable: true });
  Object.defineProperties(globalThis, {
    window: { value: win, configurable: true },
    document: { value: win.document, configurable: true },
    navigator: { value: win.navigator, configurable: true },
    location: { value: win.location, configurable: true },
    history: { value: win.history, configurable: true },
    sessionStorage: { value: win.sessionStorage, configurable: true },
    localStorage: { value: win.localStorage, configurable: true },
    Node: { value: win.Node, configurable: true },
    HTMLElement: { value: win.HTMLElement, configurable: true },
    HTMLInputElement: { value: win.HTMLInputElement, configurable: true },
    HTMLButtonElement: { value: win.HTMLButtonElement, configurable: true },
    Event: { value: win.Event, configurable: true },
    MouseEvent: { value: win.MouseEvent, configurable: true },
    addEventListener: { value: win.addEventListener.bind(win), configurable: true },
    removeEventListener: { value: win.removeEventListener.bind(win), configurable: true },
    IS_REACT_ACT_ENVIRONMENT: { value: true, configurable: true },
  });

  const loader = require<{ prototype: { require: (this: unknown, id: string) => unknown } }>("module");
  const originalRequire = loader.prototype.require;
  loader.prototype.require = function (this: unknown, id: string) {
    if (id.endsWith(".css")) return {};
    if (id === "@hugeicons/core-free-icons") return new Proxy({}, { get: () => ({}) });
    if (id === "@hugeicons/react") return { HugeiconsIcon: () => null };
    return originalRequire.call(this, id);
  };

  const React = require<typeof ReactTypes>("react");
  const { createRoot } = require<{ createRoot: (host: Element) => Root }>("react-dom/client");
  const { LocaleProvider, translateUiText, useLocale } = require<typeof LocaleModule>("../src/lib/locale");
  const AuthBoundary = require<typeof AuthBoundaryModule>("../src/features/auth/AuthBoundary").default;
  const { Examples, DAY0_EXAMPLES, EXAMPLES } = require<typeof HomeModule>("../src/features/home/Home");
  const { resetPrivateSession } = require<typeof PrivateSessionModule>("../src/lib/privateSession");
  const { setImmediate: nextTurn } = require<{ setImmediate: (callback: () => void) => void }>("node:timers");
  const flush = () =>
    React.act(async () => {
      await new Promise<void>(nextTurn);
    });
  const json = (value: unknown, status = 200) =>
    new Response(JSON.stringify(value), { status, headers: { "Content-Type": "application/json" } });

  async function settle(check: () => boolean, message: string) {
    for (let attempt = 0; attempt < 40; attempt += 1) {
      await flush();
      if (check()) return;
    }
    throw new Error(message);
  }

  // 1. Starter examples translate in zh-TW and pass translated text to onPick.
  win.localStorage.setItem("cadence-locale", "zh-TW");
  globalThis.fetch = async () => json({ read_only: false, signed_in: true, hosted: false });
  const picked: string[] = [];
  const host = document.createElement("div");
  document.body.append(host);
  const root = createRoot(host);
  try {
    await React.act(async () => {
      root.render(
        React.createElement(
          LocaleProvider,
          null,
          React.createElement(Examples, { onPick: (text) => picked.push(text), disabled: false, workspaceEmpty: true }),
          React.createElement(Examples, { onPick: (text) => picked.push(text), disabled: false, workspaceEmpty: false }),
        ),
      );
    });
    const buttons = Array.from(host.querySelectorAll<HTMLButtonElement>("button"));
    const prompts = [...DAY0_EXAMPLES, ...EXAMPLES];
    assert(buttons.length === prompts.length, "renders all starter prompt buttons");
    for (const [index, prompt] of prompts.entries()) {
      const button = buttons[index]!;
      const label = button.textContent ?? "";
      const translated = translateUiText(prompt, "zh-TW");
      assert(translated !== prompt && translated.trim() !== "", `Expected zh-TW translation for starter prompt "${prompt}"`);
      assert(label === translated, `expected translated starter label "${translated}", got "${label}"`);
      assert(!label.includes("global/COMPANY.md"), `expected natural prompt text without global/COMPANY.md, got ${label}`);
      await React.act(async () => {
        button.click();
      });
    }
    assert(picked.length === buttons.length, "clicking each starter button emits onPick");
    for (let i = 0; i < buttons.length; i += 1) {
      assert(picked[i] === buttons[i]!.textContent, `expected clicked prompt ${picked[i]} to match localized label`);
    }
  } finally {
    await React.act(async () => {
      root.unmount();
    });
    host.remove();
  }

  // 2. Hosted LocaleProvider uses stored cadence-locale while /api/locale is in-flight,
  //    then switches to authoritative server preferences once resolved.
  resetPrivateSession();
  win.localStorage.setItem("cadence-locale", "zh-TW");
  const pendingLocale = deferred<{ organization_locale: string; user_locale: string }>();
  globalThis.fetch = async (input: RequestInfo | URL) => {
    const url = new URL(input instanceof Request ? input.url : String(input), "http://localhost");
    if (url.pathname === "/api/meta") {
      return json({
        read_only: false,
        signed_in: true,
        actor: "member-a",
        hosted: true,
        operator: false,
        tailnet_url: null,
        version: "0",
        build_commit: "x",
        build_time: "t",
        session: {
          id: "session-member-a",
          origin: "public",
          created: 1700000000,
          last_used: 1700000000,
          idle_expires_at: 4102444800,
          expires_at: 4102444800,
          user_agent: "synthetic",
          user: { sub: "member-a", name: "Member A", email: "a@example.test", handle: "member-a", role: "member" },
        },
      });
    }
    if (url.pathname === "/api/locale") {
      const body = await pendingLocale.promise;
      return json(body);
    }
    throw new Error(`Unexpected request ${url.pathname}`);
  };

  function Probe() {
    const { locale } = useLocale();
    return React.createElement("output", { "data-hosted-locale": true }, locale);
  }

  const hostedHost = document.createElement("div");
  document.body.append(hostedHost);
  const hostedRoot = createRoot(hostedHost);
  try {
    await React.act(async () => {
      hostedRoot.render(
        React.createElement(
          LocaleProvider,
          null,
          React.createElement(AuthBoundary, { children: () => React.createElement(Probe) }),
        ),
      );
    });
    await settle(
      () => hostedHost.querySelector("[data-hosted-locale]")?.textContent === "zh-TW",
      "expected stored cadence-locale zh-TW to prevent English flash while /api/locale is pending",
    );
    pendingLocale.resolve({ organization_locale: "en", user_locale: "en" });
    await settle(
      () => hostedHost.querySelector("[data-hosted-locale]")?.textContent === "en",
      "expected authoritative server locale en once /api/locale resolves",
    );
  } finally {
    await React.act(async () => {
      hostedRoot.unmount();
    });
    hostedHost.remove();
  }
}

void main().catch((err) => {
  console.error(err);
  require<{ exitCode?: number }>("node:process").exitCode = 1;
});
