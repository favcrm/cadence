/**
 * CAD-1013 mounted SMTP add-form checks. These mount AddConnection and
 * drive a real DOM submit against a stubbed fetch, asserting the actual
 * behavior the audit demanded — not a source regex:
 *  - an SMTP sender enrolls only its reviewed send capability's scope,
 *    never the union of every provider permission;
 *  - a `custody_unprotected` refusal surfaces a visible, explicit consent
 *    beside Save (never pre-checked);
 *  - an unknown/network error never claims "nothing was saved" and never
 *    echoes the credential back;
 *  - the password is cleared from the form on settle;
 *  - token providers and other providers are unchanged.
 */
declare function require(name: string): any;
import type { ConnectionProvider } from "../src/lib/types";
import type { act as reactAct } from "react";

function assert(cond: unknown, msg: string): asserts cond {
  if (!cond) throw new Error(`assert: ${msg}`);
}
function equal(a: unknown, e: unknown, msg: string) {
  if (JSON.stringify(a) !== JSON.stringify(e))
    throw new Error(`${msg}: expected ${JSON.stringify(e)}, got ${JSON.stringify(a)}`);
}
const sleep = (ms: number) => new Promise((r) => setTimeout(r, ms));
// React's real `act` is overloaded for sync and async callbacks; assign
// its actual type so every caller (sync act(() => …) and awaited
// act(async () => …)) typechecks — a hand-narrowed signature rejects
// valid callers.
let act: typeof reactAct;
async function settle(fn: () => void, ms = 12000) {
  const end = Date.now() + ms;
  for (;;) {
    try {
      fn();
      return;
    } catch (e) {
      if (Date.now() > end) throw e;
      await act(async () => sleep(25));
    }
  }
}



function smtpProvider(): ConnectionProvider {
  return {
    provider: "smtp",
    descriptor_available: true,
    manifest_status: "matched",
    reviewed_pin: "smtp@1",
    reported_pin: "smtp@1",
    network_checked: false,
    registration_digest: "sha256:smtp",
    descriptor: {
      schema: 1,
      provider: "smtp",
      revision: "1",
      enrollment_shapes: ["smtp"],
      builtin_accounts: [],
      capabilities: [
        // The send capability is the ONLY scope the enrollment may take.
        { id: "email.send", version: 1, tools: ["email.send"], scopes: ["email:send"], effect: "send", semantics: "email" },
        // A second, unrelated capability the SMTP form must NOT widen into.
        { id: "email.read", version: 1, tools: ["email.read"], scopes: ["email:read"], effect: "read", semantics: "read" },
      ],
    },
  };
}
function tokenProvider(): ConnectionProvider {
  return {
    provider: "agenticos_external",
    descriptor_available: true,
    manifest_status: "matched",
    reviewed_pin: "a@1",
    reported_pin: "a@1",
    network_checked: false,
    registration_digest: "sha256:a",
    descriptor: {
      schema: 1,
      provider: "agenticos_external",
      revision: "1",
      enrollment_shapes: ["token"],
      builtin_accounts: [],
      capabilities: [
        { id: "agenticos.exec", version: 1, tools: ["exec"], scopes: ["provider.read"], effect: "execute", semantics: "exec" },
      ],
    },
  };
}

async function main() {
  // Same DOM + loader stub the other mounted suites use: happy-dom
  // globals before React is required, and a require hook so .css and the
  // icon packages resolve to inert stubs.
  const { Window } = require("happy-dom");
  const win = new Window({ url: "http://localhost/settings/connections" });
  for (const name of ["window", "document", "Node", "Element", "HTMLElement", "HTMLInputElement", "HTMLTextAreaElement", "HTMLSelectElement", "SVGElement", "navigator", "MutationObserver", "ResizeObserver", "Event", "MouseEvent", "KeyboardEvent", "location", "history", "sessionStorage"])
    Object.defineProperty(globalThis, name, { value: name === "window" ? win : win[name], configurable: true, writable: true });
  for (const name of ["addEventListener", "removeEventListener"])
    Object.defineProperty(globalThis, name, { value: win[name].bind(win), configurable: true });
  Object.defineProperty(globalThis, "IS_REACT_ACT_ENVIRONMENT", { value: true });
  const loader = require("module"), originalRequire = loader.prototype.require;
  loader.prototype.require = function (this: unknown, id: string) {
    if (id.endsWith(".css")) return {};
    if (id === "@hugeicons/core-free-icons") return new Proxy({}, { get: () => ({}) });
    if (id === "@hugeicons/react") return { HugeiconsIcon: () => null };
    return originalRequire.apply(this, arguments);
  };

  const React = require("react") as typeof import("react");
  act = React.act;
  const { createRoot } = require("react-dom/client") as typeof import("react-dom/client");
  const { LocaleProvider } = require("../src/lib/locale") as typeof import("../src/lib/locale");
  const withLocale = (node: unknown) => React.createElement(LocaleProvider, null, node as import("react").ReactNode);
  const { AddConnection } = require("../src/features/settings/Connections") as typeof import("../src/features/settings/Connections");

  const host = document.createElement("div");
  document.body.appendChild(host);
  const text = () => host.textContent ?? "";
  const byText = (tag: string, label: string) =>
    Array.from(host.querySelectorAll(tag)).find((el) => (el.textContent ?? "").includes(label)) ?? null;
  const field = (label: string) =>
    Array.from(host.querySelectorAll("label")).find((l) => (l.textContent ?? "").includes(label));
  const fill = (label: string, value: string) => {
    const lab = field(label);
    assert(lab, `field labelled ${label}`);
    const input = lab!.parentElement!.querySelector("input,textarea,select") as HTMLInputElement;
    act(() => {
      const setter = Object.getOwnPropertyDescriptor(window.HTMLInputElement.prototype, "value")!.set!;
      setter.call(input, value);
      input.dispatchEvent(new Event("input", { bubbles: true }));
    });
  };

  const posts: { url: string; body: any }[] = [];
  let nextResponse: (() => Response) | null = null;
  const innerFetch = globalThis.fetch;
  globalThis.fetch = (async (input: unknown, init?: RequestInit) => {
    const url = String(input);
    if (init?.method === "POST" && url.endsWith("/api/connections")) {
      posts.push({ url, body: JSON.parse(String(init.body)) });
      return nextResponse
        ? nextResponse()
        : new Response(JSON.stringify({ connection: { id: "c-new" } }), {
            status: 200,
            headers: { "Content-Type": "application/json" },
          });
    }
    return innerFetch(input as RequestInfo | URL, init);
  }) as typeof fetch;

  const providers = [smtpProvider(), tokenProvider()];
  const root = createRoot(host);
  act(() => {
    root.render(
      withLocale(React.createElement(AddConnection, {
        providers,
        existing: [],
        onClose: () => {},
        onAdded: () => {},
      })),
    );
  });
  await settle(() => assert(host.querySelector('section[aria-label="add connection"]'), "add connection renders"));

  // Pick the SMTP provider, then the form is SMTP-focused. The guided
  // form leads with email address + app password behind presets; the
  // custom host/port/security live behind "Other".
  const providerSelect = host.querySelector("select") as HTMLSelectElement;
  act(() => {
    const setter = Object.getOwnPropertyDescriptor(window.HTMLSelectElement.prototype, "value")!.set!;
    setter.call(providerSelect, "smtp");
    providerSelect.dispatchEvent(new Event("change", { bubbles: true }));
  });
  await settle(() => assert(field("Your email address"), "SMTP email field renders"));
  assert(field("Email account name"), "account is labelled for email");
  assert(field("App password"), "app password field renders");
  assert(field("Sender address"), "sender address renders");
  assert(!field("Scopes"), "no raw Scopes grant field in the SMTP form");
  assert(byText("button", "Gmail / Google Workspace"), "Gmail preset renders");
  assert(byText("button", "Other"), "Other preset renders");
  // Advanced host + paired port/security only under the Other preset.
  assert(!field("Mail server"), "custom host hidden until Other");
  act(() => (byText("button", "Other") as HTMLButtonElement).click());
  await settle(() => assert(field("Mail server"), "Other opens the custom mail server"));
  assert(field("Port & security"), "paired port & security select renders");
  // CAD-1319: a custom SMTP server speaks SMTP, not app-password mail
  // accounts — the labels never pretend otherwise, and the sender line
  // does not claim a verified status it does not have.
  assert(field("SMTP username"), "custom SMTP labels its username");
  assert(field("SMTP password"), "custom SMTP labels its password");
  assert(!field("Your email address"), "custom SMTP does not call its login an email address");
  assert(!field("App password"), "custom SMTP does not call its secret an app password");
  const senderLab = field("Sender address");
  assert(senderLab && !(senderLab.textContent ?? "").includes("verified"), "sender label does not claim verification");

  // Fill the SMTP form and submit: the body carries ONLY email:send —
  // never the union including email:read.
  fill("Email account name", "newsletter");
  fill("Mail server", "mail.example.com");
  fill("SMTP username", "mailer");
  fill("SMTP password", "s3cret-password");
  fill("Sender address", "news@example.com");
  const addBtn = () => byText("button", "Add connection") as HTMLButtonElement | null;
  await act(async () => addBtn()!.click());
  await settle(() => assert(posts.length === 1, "one connection create posted"));
  equal(posts[0].body.scopes, ["email:send"], "SMTP enrolls only the send scope");
  equal(posts[0].body.shape, "smtp", "smtp shape sent");
  assert(posts[0].body.secret === undefined || posts[0].body.secret === "s3cret-password", "secret crosses only in the request body");

  // Password cleared from the form on settle.
  const pw = field("SMTP password")!.parentElement!.querySelector("input") as HTMLInputElement;
  assert(pw.value === "", "password field is cleared after submit");

  // custody_unprotected → visible explicit consent beside Save, not pre-checked.
  nextResponse = () =>
    new Response(JSON.stringify({ error: "unprotected", code: "custody_unprotected" }), {
      status: 400,
      headers: { "Content-Type": "application/json" },
    });
  fill("SMTP password", "s3cret-password");
  await act(async () => addBtn()!.click());
  await settle(() => {
    assert(text().includes("nothing was stored"), "custody_unprotected reports nothing was stored");
    assert(host.querySelector("[data-risk-needed]"), "the storage-consent control renders inline near Save");
  });
  const consent = host.querySelector("[data-risk-needed] input") as HTMLInputElement;
  assert(consent && !consent.checked, "consent is never pre-checked");

  // Unknown error → honest 'could not confirm', never fake 'saved'/'nothing'.
  nextResponse = () =>
    new Response(JSON.stringify({ error: "TLS handshake failed for mail.example.com:465 x509 verify secret=s3cret" }), {
      status: 502,
      headers: { "Content-Type": "application/json" },
    });
  act(() => {
    if (consent.checked) consent.click();
  });
  fill("SMTP password", "s3cret-password");
  await act(async () => addBtn()!.click());
  await settle(() => assert(text().includes("Could not confirm the connection was added"), "unknown failure is honest"));
  assert(!text().includes("s3cret"), "the credential never echoes back in the error");
  assert(!text().includes("nothing was saved") || text().includes("Could not confirm"), "no fake 'nothing saved' on an unknown outcome");

  // Token provider: permissions are explicit labeled checkboxes derived
  // from the reviewed scope hint, not a raw text field and never a union.
  act(() => {
    const setter = Object.getOwnPropertyDescriptor(window.HTMLSelectElement.prototype, "value")!.set!;
    setter.call(providerSelect, "agenticos_external");
    providerSelect.dispatchEvent(new Event("change", { bubbles: true }));
  });
  await settle(() => assert(text().includes("provider.read"), "token provider shows its reviewed scope as a choice"));
  assert(!field("Mail server"), "token provider has no SMTP fields");
  assert(!field("Scopes"), "token provider has no raw Scopes text field");
  const scopeBox = Array.from(host.querySelectorAll('input[type="checkbox"]')).find((c) =>
    (c.parentElement?.textContent ?? "").includes("provider.read"),
  ) as HTMLInputElement | undefined;
  assert(scopeBox, "provider.read is a checkbox choice");
  assert(!scopeBox!.checked, "permissions are never pre-checked");
  act(() => scopeBox!.click());
  await settle(() => assert(scopeBox!.checked, "the chosen scope checks on"));

  globalThis.fetch = innerFetch;
  await act(async () => root.unmount());

  // ---- CAD-1009 rotate audit: the SMTP rotate form is password-primary,
  // server details collapsed w/ human labels, a PAIRED port/security
  // selector, and NEVER a raw scopes or tls_mode box. ----
  const { RotateForm } = require("../src/features/settings/Connections") as typeof import("../src/features/settings/Connections");
  const rotatePosts: { url: string; body: any }[] = [];
  const innerFetch2 = globalThis.fetch;
  globalThis.fetch = (async (input: unknown, init?: RequestInit) => {
    const url = String(input);
    if (init?.method === "POST" && url.includes("/rotate")) {
      rotatePosts.push({ url, body: JSON.parse(String(init.body)) });
      return new Response(JSON.stringify({ connection: { id: "c-1", revision: 2 } }), {
        status: 200, headers: { "Content-Type": "application/json" },
      });
    }
    return innerFetch2(input as RequestInfo | URL, init);
  }) as typeof fetch;

  const smtpRow: any = {
    id: "c-1", provider: "smtp", account: "newsletter",
    display_name: "newsletter",
    scopes: ["email:send"],
    smtp: { host: "mail.example.com", port: 465, tls_mode: "implicit", username: "mailer", sender: "news@example.com", sender_name: "News" },
    status: { adapter_registered: true, descriptor_available: true, custody_available: true, manifest_status: "matched", reviewed_pin: "smtp@1", reported_pin: "smtp@1", execution_authority: true, network_checked: false },
  };
  const host2 = document.createElement("div");
  document.body.appendChild(host2);
  const root2 = createRoot(host2);
  const field2 = (label: string) => Array.from(host2.querySelectorAll("label")).find((l) => (l.textContent ?? "").includes(label));
  const fill2 = (label: string, value: string) => {
    const lab = field2(label);
    assert(lab, `rotate field labelled ${label}`);
    const input = lab!.parentElement!.querySelector("input,select,textarea") as HTMLInputElement;
    act(() => {
      const setter = Object.getOwnPropertyDescriptor(window.HTMLInputElement.prototype, "value")!.set!;
      setter.call(input, value);
      input.dispatchEvent(new Event("input", { bubbles: true }));
    });
  };
  act(() => {
    root2.render(withLocale(React.createElement(RotateForm, { row: smtpRow, onDone: () => {}, onClose: () => {} })));
  });
  await settle(() => assert(field2("New SMTP password"), "rotate is password-primary"), 30000);
  // No raw scopes box for SMTP, and no independent raw tls_mode field.
  assert(!field2("Scopes"), "SMTP rotate exposes NO scopes field — it preserves live scopes");
  assert(!field2("tls_mode"), "SMTP rotate exposes NO raw tls_mode input");
  // Server details are collapsed behind a summary; the transport selector
  // is the PAIRED choice (keep current / 465 implicit / 587 starttls).
  assert(host2.querySelector("details summary"), "server details are collapsed behind a summary");
  assert(field2("Port & security"), "the paired Port & security selector renders");

  const submitRotate = () => {
    const btn = Array.from(host2.querySelectorAll("button")).find((b) => (b.textContent ?? "").includes("Replace credential")) as HTMLButtonElement;
    return act(async () => btn.click());
  };

  // (a) Blank everything-but-password -> INHERIT: only `secret` is sent;
  // no host/port/tls_mode and NO scopes in the body.
  fill2("New SMTP password", "rotate-secret-1");
  await submitRotate();
  await settle(() => assert(rotatePosts.length === 1, "rotate posted once"), 30000);
  const b0 = rotatePosts[0].body;
  equal(b0.secret, "rotate-secret-1", "rotate sends the new password as secret");
  assert(b0.host === undefined && b0.port === undefined && b0.tls_mode === undefined, "blank details inherit live host/port/tls — nothing sent");
  assert(b0.scopes === undefined, "SMTP rotate sends NO scopes — live grant preserved");

  // (b) Choose the paired 587/STARTTLS transport -> port+tls_mode travel
  // together; scopes still absent.
  const transport = field2("Port & security")!.parentElement!.querySelector("select") as HTMLSelectElement;
  act(() => {
    const setter = Object.getOwnPropertyDescriptor(window.HTMLSelectElement.prototype, "value")!.set!;
    setter.call(transport, "starttls");
    transport.dispatchEvent(new Event("change", { bubbles: true }));
  });
  fill2("New SMTP password", "rotate-secret-2");
  await submitRotate();
  await settle(() => assert(rotatePosts.length === 2, "second rotate posted"), 30000);
  const b1 = rotatePosts[1].body;
  equal(b1.port, 587, "paired selector sends port 587");
  equal(b1.tls_mode, "starttls", "paired selector sends tls_mode starttls");
  assert(b1.scopes === undefined, "paired transport still sends no scopes");

  // (c) Reset the transport back to "Keep current" and change only the
  // host — the effective inherited 465/implicit pairing is re-validated
  // and only the host crosses the wire (port/tls inherit the live pair).
  act(() => {
    const setter = Object.getOwnPropertyDescriptor(window.HTMLSelectElement.prototype, "value")!.set!;
    setter.call(transport, "");
    transport.dispatchEvent(new Event("change", { bubbles: true }));
  });
  fill2("Server host", "smtp2.example.com");
  fill2("New SMTP password", "rotate-secret-3");
  await submitRotate();
  await settle(() => assert(rotatePosts.length === 3, "host-only rotate posted"), 30000);
  const b2 = rotatePosts[2].body;
  equal(b2.host, "smtp2.example.com", "a changed host is sent");
  assert(b2.port === undefined && b2.tls_mode === undefined, "host-only change inherits the live port/tls pair — none sent");

  globalThis.fetch = innerFetch2;
  await act(async () => root2.unmount());

  // ---- CAD-1064: an SMTP sender whose settings cannot be read. ----
  const { ConnectionDetail } = require("../src/features/settings/Connections") as typeof import("../src/features/settings/Connections");
  const unreadableRow = (code: string): any => ({
    ...smtpRow, smtp: null, smtp_sender: true, smtp_error: code,
  });
  const host3 = document.createElement("div");
  document.body.appendChild(host3);
  const root3 = createRoot(host3);

  // Detail: readable settings show host, port+security, login and sender.
  act(() => {
    root3.render(withLocale(React.createElement(ConnectionDetail, { row: { ...smtpRow, smtp_sender: true, smtp_error: null }, capabilities: null, canWrite: true, onChanged: () => {}, onRevoked: () => {} })));
  });
  await settle(() => {
    const t = host3.textContent ?? "";
    assert(t.includes("mail.example.com:465") && t.includes("implicit TLS"), "detail shows host, port and security");
    assert(t.includes("login mailer") && t.includes("news@example.com") && t.includes("News"), "detail shows username, sender and sender name");
    assert(!host3.querySelector("[data-smtp-error]"), "a readable sender shows no error");
  });

  // Detail: each typed error gives a human message and the fix.
  for (const [code, phrase] of [
    ["custody_corrupt", "Rotate it to re-enter them"],
    ["unavailable", "Rotate it to re-enter them"],
    ["withheld_leak", "different password or app password"],
  ] as const) {
    act(() => {
      root3.render(withLocale(React.createElement(ConnectionDetail, { row: unreadableRow(code), capabilities: null, canWrite: true, onChanged: () => {}, onRevoked: () => {} })));
    });
    await settle(() => {
      const err = host3.querySelector(`[data-smtp-error="${code}"]`);
      assert(err && (err.textContent ?? "").includes(phrase), `${code}: message carries the fix`);
    });
    assert(!(host3.textContent ?? "").includes("null"), `${code}: no raw null leaks into the page`);
  }
  await act(async () => root3.unmount());

  // Rotate on an unreadable sender uses the SMTP form (password-first),
  // never the generic token form, and nothing is inherited.
  const rotatePosts3: any[] = [];
  const innerFetch3 = globalThis.fetch;
  globalThis.fetch = (async (input: unknown, init?: RequestInit) => {
    if (init?.method === "POST" && String(input).includes("/rotate")) {
      rotatePosts3.push(JSON.parse(String(init.body)));
      return new Response(JSON.stringify({ connection: { id: "c-1", revision: 2 } }), { status: 200, headers: { "Content-Type": "application/json" } });
    }
    return innerFetch3(input as RequestInfo | URL, init);
  }) as typeof fetch;
  const host4 = document.createElement("div");
  document.body.appendChild(host4);
  const root4 = createRoot(host4);
  const field4 = (label: string) => Array.from(host4.querySelectorAll("label")).find((l) => (l.textContent ?? "").includes(label));
  const set4 = (label: string, value: string, kind: "Input" | "Select" = "Input") => {
    const el = field4(label)!.parentElement!.querySelector("input,select") as HTMLInputElement;
    act(() => {
      const setter = Object.getOwnPropertyDescriptor((window as any)[`HTML${kind}Element`].prototype, "value")!.set!;
      setter.call(el, value);
      el.dispatchEvent(new Event(kind === "Input" ? "input" : "change", { bubbles: true }));
    });
  };
  act(() => {
    root4.render(withLocale(React.createElement(RotateForm, { row: unreadableRow("custody_corrupt"), onDone: () => {}, onClose: () => {} })));
  });
  await settle(() => assert(field4("New SMTP password"), "unreadable sender rotates with the SMTP password form"));
  assert(!field4("New token") && !field4("Scopes"), "no generic token form or scopes box");
  assert((host4.textContent ?? "").includes("Rotate it to re-enter them"), "rotate repeats why");
  assert(host4.querySelector("details")?.hasAttribute("open"), "transport fields are open, not collapsed");
  const keepCurrent = Array.from(host4.querySelectorAll("option")).some((o) => (o.textContent ?? "").includes("Keep current"));
  assert(!keepCurrent, "there is no 'keep current' choice when nothing is readable");
  const replace4 = () => Array.from(host4.querySelectorAll("button")).find((b) => (b.textContent ?? "").includes("Replace credential")) as HTMLButtonElement;
  // Password alone is refused client-side: all fields are required.
  set4("New SMTP password", "pw-one-two-three");
  await act(async () => replace4().click());
  await settle(() => assert((host4.textContent ?? "").includes("Enter the server host"), "missing fields are named"));
  assert(rotatePosts3.length === 0, "nothing posts until every field is entered");
  set4("Server host", "mail.example.com");
  set4("Port & security", "implicit", "Select");
  set4("Username", "mailer");
  set4("Sender address", "news@example.com");
  set4("New SMTP password", "pw-one-two-three");
  await act(async () => replace4().click());
  await settle(() => assert(rotatePosts3.length === 1, "full re-entry posts"));
  const full = rotatePosts3[0];
  equal(
    { host: full.host, port: full.port, tls_mode: full.tls_mode, username: full.username, sender: full.sender, secret: full.secret },
    { host: "mail.example.com", port: 465, tls_mode: "implicit", username: "mailer", sender: "news@example.com", secret: "pw-one-two-three" },
    "every transport field travels with the secret",
  );
  assert(full.scopes === undefined, "scopes are still never sent");
  globalThis.fetch = innerFetch3;
  await act(async () => root4.unmount());

  // ---- CAD-1166: the page groups by service (mockup C), keeps a
  // provider-list failure from blanking loaded accounts, renders the
  // built-in non-editable, and never advertises remote verification. ----
  const { default: ConnectionsPageView } = require("../src/features/settings/Connections") as typeof import("../src/features/settings/Connections");
  const { NavigationProvider } = require("../screen-ui/src/navigation") as typeof import("../screen-ui/src/navigation");
  const { hostNavigation } = require("../src/ui/hostNavigation") as typeof import("../src/ui/hostNavigation");
  // The page renders localized chips and must sit inside the locale provider (CAD-1331).
  const ConnectionsPage = (props: import("react").ComponentProps<typeof ConnectionsPageView>) =>
    React.createElement(LocaleProvider, null,
      React.createElement(NavigationProvider, { adapter: hostNavigation, children: React.createElement(ConnectionsPageView, props) }));
  const { resources } = require("../src/lib/resources") as typeof import("../src/lib/resources");

  const conns: any[] = [
    { id: "builtin-local", provider: "local", account: "local", kind: "builtin", revision: null, registration_digest: null, scopes: [], status: { adapter_registered: true, descriptor_available: true, custody_available: true, manifest_status: "missing", reviewed_pin: null, reported_pin: null, execution_authority: false, network_checked: false } },
    { id: "c-smtp", provider: "smtp", account: "news", kind: "enrolled", revision: 2, registration_digest: "sha256:x", scopes: ["email:send"], smtp_sender: true, smtp: { host: "mail.example.com", port: 465, tls_mode: "implicit", username: "mailer", sender: "news@example.com", sender_name: "News" }, status: { adapter_registered: true, descriptor_available: true, custody_available: true, manifest_status: "matched", reviewed_pin: "smtp@1", reported_pin: "smtp@1", execution_authority: false, network_checked: false } },
    { id: "c-tok", provider: "agenticos_external", account: "ws_12345678-1234-1234-1234-123456789012", kind: "enrolled", revision: 1, registration_digest: "sha256:y", scopes: ["provider.read"], status: { adapter_registered: true, descriptor_available: true, custody_available: true, manifest_status: "matched", reviewed_pin: "a@1", reported_pin: "a@1", execution_authority: false, network_checked: false } },
    // A connection whose provider is NOT in the registered list — kept
    // under its own name, never dropped or folded into built-ins.
    { id: "c-stale", provider: "ghost_provider", account: "leftover", kind: "enrolled", revision: 1, registration_digest: "sha256:z", scopes: ["x"], status: { adapter_registered: false, descriptor_available: false, custody_available: true, manifest_status: "missing", reviewed_pin: null, reported_pin: null, execution_authority: false, network_checked: false } },
  ];
  const provs: any[] = [
    { provider: "local", descriptor: { schema: 1, provider: "local", revision: "l@1", enrollment_shapes: [], builtin_accounts: ["local"], capabilities: [] }, descriptor_available: true, manifest_status: "missing", reviewed_pin: null, reported_pin: null, network_checked: false, registration_digest: null },
    { provider: "smtp", descriptor: { schema: 1, provider: "smtp", revision: "s@1", enrollment_shapes: ["smtp"], builtin_accounts: [], capabilities: [{ id: "email.send", version: 1, tools: ["email.send"], scopes: ["email:send"], effect: "send", semantics: "email" }] }, descriptor_available: true, manifest_status: "matched", reviewed_pin: "smtp@1", reported_pin: "smtp@1", network_checked: false, registration_digest: "sha256:smtp" },
    { provider: "agenticos_external", descriptor: { schema: 1, provider: "agenticos_external", revision: "a@1", enrollment_shapes: ["token"], builtin_accounts: [], capabilities: [{ id: "social.read", version: 1, tools: ["read"], scopes: ["provider.read"], effect: "read", semantics: "read" }] }, descriptor_available: true, manifest_status: "matched", reviewed_pin: "a@1", reported_pin: "a@1", network_checked: false, registration_digest: "sha256:a" },
    // A registered provider with no accounts — still gets a group.
    { provider: "empty_svc", descriptor: { schema: 1, provider: "empty_svc", revision: "e@1", enrollment_shapes: ["token"], builtin_accounts: [], capabilities: [] }, descriptor_available: true, manifest_status: "matched", reviewed_pin: "e@1", reported_pin: "e@1", network_checked: false, registration_digest: "sha256:e" },
  ];

  let failProviders = false;
  const innerFetch4 = globalThis.fetch;
  globalThis.fetch = (async (input: unknown, init?: RequestInit) => {
    const url = String(input);
    if (url.endsWith("/api/connection-providers")) {
      if (failProviders) return new Response(JSON.stringify({ error: "boom" }), { status: 503, headers: { "Content-Type": "application/json" } });
      return new Response(JSON.stringify({ providers: provs }), { status: 200, headers: { "Content-Type": "application/json" } });
    }
    if (url.endsWith("/api/connections")) {
      return new Response(JSON.stringify({ connections: conns }), { status: 200, headers: { "Content-Type": "application/json" } });
    }
    return innerFetch4(input as RequestInfo | URL, init);
  }) as typeof fetch;

  const host5 = document.createElement("div");
  document.body.appendChild(host5);
  const root5 = createRoot(host5);
  const accountRows = () => Array.from(host5.querySelectorAll("button.settings-row"));

  act(() => {
    root5.render(withLocale(React.createElement(ConnectionsPage, { viewer: { operator: true, readOnly: false } })));
  });
  // Drive the two resources through their real stores.
  await act(async () => {
    await Promise.all([resources.connections.refresh(), resources.connectionProviders.refresh()]);
  });
  await settle(() => {
    const names = accountRows().map((row) => row.querySelector("b")?.textContent);
    assert(!names.includes("Email (SMTP)"), "SMTP accounts live behind the Email connector, not among other services");
    assert(names.includes("Ghost_provider"), "an unregistered provider's account is never dropped");
  }, 30000);

  const text5 = () => host5.textContent ?? "";
  // A row is a name and one line: no custody panel, no expanded detail, no form.
  assert(!text5().includes("Credential custody"), "custody is not on the index");
  assert(!text5().includes("Check configuration"), "index carries no expanded detail");
  assert(!host5.querySelector('section[aria-label="add connection"]'), "index carries no credential form");
  assert(!text5().includes("reviewed contract"), "the pin fact stays out of the row");
  assert(
    (byTextIn(host5, "a", "+ Add") as HTMLAnchorElement)?.getAttribute("href") === "/settings/connections/new",
    "add goes to the chooser",
  );

  // Boards that do not advertise Email settings keep their generic account rows.
  await act(async () => {
    root5.render(withLocale(React.createElement(ConnectionsPage, {
      viewer: { operator: true, readOnly: false },
      emailAvailable: false,
    })));
  });
  assert(!host5.querySelector('a[href="/settings/connections/email"]'), "no Email link when that settings surface is unavailable");

  // A row opens one drawer holding the account's details and actions, and Esc
  // gives focus back to the row. The /account/<id> page stays for old links.
  const smtpAccountRow = accountRows().find((row) => (row.textContent ?? "").includes("news")) as HTMLButtonElement;
  assert(smtpAccountRow, "smtp account row renders as a button");
  await act(async () => { smtpAccountRow.focus(); smtpAccountRow.click(); });
  await settle(() => {
    const drawerText = document.querySelector(".crm-drawer")?.textContent ?? "";
    assert(drawerText.includes("Check configuration"), "the drawer has the local check action");
    assert(drawerText.includes("Disconnect"), "the drawer offers disconnect");
  });
  // A credential typed for one account must never carry to another: rows stay
  // reachable by keyboard behind the drawer, so this path is real.
  await act(async () => { (byTextIn(document.body, "button", "Update credentials…") as HTMLButtonElement).click(); });
  const typed = document.querySelector('.crm-drawer input[type="password"], .crm-drawer input') as HTMLInputElement;
  assert(typed, "the update form opened");
  await act(async () => {
    Object.getOwnPropertyDescriptor(Object.getPrototypeOf(typed), "value")!.set!.call(typed, "ALPHA-SECRET");
    typed.dispatchEvent(new window.Event("input", { bubbles: true }) as unknown as Event);
  });
  const otherRow = accountRows().find((row) => row !== smtpAccountRow && /ghost/i.test(row.textContent ?? "")) as HTMLButtonElement;
  assert(otherRow, "a second account row exists");
  await act(async () => { otherRow.click(); });
  await settle(() => {
    const values = Array.from(document.querySelectorAll<HTMLInputElement>(".crm-drawer input")).map((i) => i.value);
    assert(!values.includes("ALPHA-SECRET"), "the typed credential did not follow to the other account");
  });
  await act(async () => {
    document.dispatchEvent(new window.KeyboardEvent("keydown", { key: "Escape", bubbles: true }) as unknown as Event);
  });

  // The dedicated detail page mounts the exact row — check, update and
  // disconnect in place; the honest unsupported remote-verification line
  // stays behind the collapsed technical details.
  const host6 = document.createElement("div");
  document.body.appendChild(host6);
  const root6 = createRoot(host6);
  act(() => {
    root6.render(React.createElement(ConnectionsPage, {
      viewer: { operator: true, readOnly: false },
      page: { kind: "detail", id: "c-smtp" },
    }));
  });
  const text6 = () => host6.textContent ?? "";
  await settle(() => {
    assert(text6().includes("Check configuration"), "detail page has the local check action");
    assert(text6().includes("Technical details"), "technical disclosure present");
    assert(text6().includes("Update credentials"), "enrolled account offers update");
    assert(text6().includes("Disconnect"), "enrolled account offers disconnect");
  });
  // Open the technical disclosure to find the remote-verification line.
  const summary6 = host6.querySelector("summary");
  await act(async () => (summary6 as HTMLElement)?.click?.() ?? summary6?.dispatchEvent(new Event("click", { bubbles: true })));
  await settle(() => {
    assert(text6().includes("Remote verification"), "disclosure carries a remote-verification line");
    assert(text6().includes("unsupported"), "remote verification reports unsupported, never a fake success");
    assert(!text6().includes("Login verified"), "no simulated success ships");
  });

  // A hosted board offers only what it serves. Its email accounts can be updated or
  // removed; there's no local check or secure entry, and a sign-in account has neither.
  act(() => {
    root6.render(React.createElement(ConnectionsPage, {
      viewer: { operator: true, readOnly: false },
      page: { kind: "detail", id: "c-smtp" },
      hostedBoard: true,
    }));
  });
  await settle(() => {
    assert(text6().includes("Update credentials"), "hosted email account can be updated");
    assert(text6().includes("Disconnect"), "hosted email account can be removed");
    assert(!text6().includes("Check configuration"), "no local check on a hosted board");
    assert(!text6().includes("secure entry"), "no secure entry on a hosted board");
  });

  // A hosted board replaces the settings whole and requires every field, so a
  // password-only update sends the live values, including the sender name.
  {
    const hostR = document.createElement("div");
    document.body.appendChild(hostR);
    const rootR = createRoot(hostR);
    const liveRow = { ...smtpRow, smtp: { ...smtpRow.smtp, sender_name: "Example Owner" } };
    act(() => {
      rootR.render(React.createElement(RotateForm, {
        row: liveRow, hostedBoard: true, onDone: () => {}, onClose: () => {},
      }));
    });
    const password = hostR.querySelector('input[type="password"]') as HTMLInputElement;
    await act(async () => {
      Object.getOwnPropertyDescriptor(window.HTMLInputElement.prototype, "value")!.set!.call(password, "hosted-secret");
      password.dispatchEvent(new window.Event("input", { bubbles: true }) as unknown as Event);
    });
    const hostedPosts: any[] = [];
    const earlierFetch = globalThis.fetch;
    globalThis.fetch = (async (input: unknown, init?: RequestInit) => {
      if (init?.method === "POST" && String(input).includes("/rotate")) {
        hostedPosts.push(JSON.parse(String(init.body)));
        return new Response(JSON.stringify({ connection: { id: "c-1", revision: 2 } }), {
          status: 200, headers: { "Content-Type": "application/json" },
        });
      }
      return earlierFetch(input as RequestInfo | URL, init);
    }) as typeof fetch;
    await act(async () => {
      hostR.querySelector("form")!.dispatchEvent(new window.Event("submit", { bubbles: true, cancelable: true }) as unknown as Event);
    });
    await settle(() => assert(hostedPosts.length === 1, "the hosted update posted"), 30000);
    globalThis.fetch = earlierFetch;
    const sent = hostedPosts[0];
    equal(sent.secret, "hosted-secret", "hosted update sends the new password");
    equal(sent.host, liveRow.smtp.host, "hosted update keeps the live host");
    equal(sent.port, liveRow.smtp.port, "hosted update keeps the live port");
    equal(sent.tls_mode, liveRow.smtp.tls_mode, "hosted update keeps the live security");
    equal(sent.username, liveRow.smtp.username, "hosted update keeps the live username");
    equal(sent.sender, liveRow.smtp.sender, "hosted update keeps the live sender");
    equal(sent.sender_name, "Example Owner", "hosted update keeps the sender name");
    // A definite refusal arrives nested under `error`, and keeps its specific words.
    globalThis.fetch = (async (input: unknown, init?: RequestInit) => {
      if (init?.method === "POST" && String(input).includes("/rotate"))
        return new Response(JSON.stringify({ ok: false, error: { code: "smtp_auth", message: "no" } }), {
          status: 400, headers: { "Content-Type": "application/json" },
        });
      return earlierFetch(input as RequestInfo | URL, init);
    }) as typeof fetch;
    const passwordAgain = hostR.querySelector('input[type="password"]') as HTMLInputElement;
    await act(async () => {
      Object.getOwnPropertyDescriptor(window.HTMLInputElement.prototype, "value")!.set!.call(passwordAgain, "wrong");
      passwordAgain.dispatchEvent(new window.Event("input", { bubbles: true }) as unknown as Event);
    });
    await act(async () => {
      hostR.querySelector("form")!.dispatchEvent(new window.Event("submit", { bubbles: true, cancelable: true }) as unknown as Event);
    });
    await settle(() => assert((hostR.textContent ?? "").includes("Couldn't sign in"), "a hosted refusal keeps its specific words"), 30000);
    globalThis.fetch = earlierFetch;
    await act(async () => rootR.unmount());
  }

  // A list the board couldn't fully read says so, rather than looking complete or empty.
  {
    const earlierFetch = globalThis.fetch;
    globalThis.fetch = (async (input: unknown, init?: RequestInit) => {
      const path = new URL(String(input), "http://localhost").pathname;
      if (path === "/api/connections" && (init?.method ?? "GET") === "GET")
        return new Response(JSON.stringify({ connections: [], hosted_smtp: true, connections_unavailable: { code: "x" } }), {
          status: 200, headers: { "Content-Type": "application/json" },
        });
      return earlierFetch(input as RequestInfo | URL, init);
    }) as typeof fetch;
    const hostP = document.createElement("div");
    document.body.appendChild(hostP);
    const rootP = createRoot(hostP);
    act(() => {
      rootP.render(React.createElement(ConnectionsPage, {
        viewer: { operator: true, readOnly: false },
        hostedBoard: true,
      }));
    });
    await act(async () => {
      await resources.connectionsSummary.refresh();
    });
    await settle(() => {
      const text = hostP.textContent ?? "";
      assert(text.includes("may be incomplete"), "a partial list says so");
      assert(!text.includes("No accounts connected"), "a partial list isn't presented as empty");
      assert(text.includes("Retry"), "a partial list offers Retry");
    }, 30000);
    await act(async () => rootP.unmount());
    globalThis.fetch = earlierFetch;
    await act(async () => { await Promise.all([resources.connections.refresh(), resources.connectionsSummary.refresh()]); });
  }

  // The built-in Local outbox detail has NO edit/disconnect actions.
  act(() => {
    root6.render(React.createElement(ConnectionsPage, {
      viewer: { operator: true, readOnly: false },
      page: { kind: "detail", id: "builtin-local" },
    }));
  });
  await settle(() => {
    const detail = host6.querySelector('section[aria-label="Local outbox detail"]');
    assert(detail, "outbox detail renders on its own route");
    const dt = detail!.textContent ?? "";
    assert(!dt.includes("Update credentials") && !dt.includes("Disconnect"), "built-in has no edit/disconnect");
    assert(dt.includes("cannot be") || dt.includes("always present"), "built-in explains why");
  });

  // An unknown id is not-found only on a fresh answer — never a loading
  // or stale read mislabelled as deleted.
  act(() => {
    root6.render(React.createElement(ConnectionsPage, {
      viewer: { operator: true, readOnly: false },
      page: { kind: "detail", id: "c-gone" },
    }));
  });
  await settle(() => {
    assert(text6().includes("not found") || text6().includes("not on this board"), "a fresh list's missing row reads not-found");
  });
  await act(async () => root6.unmount());

  // Provider-list failure must NOT blank the loaded account list.
  failProviders = true;
  await act(async () => { await resources.connectionProviders.refresh(); });
  await settle(() => {
    assert(text5().includes("could not load") || text5().includes("stale") || text5().includes("unavailable"), "provider failure is surfaced");
    assert(text5().includes("news"), "accounts still render after provider failure");
  });

  globalThis.fetch = innerFetch4;
  await act(async () => root5.unmount());

  console.log("connections smtp form checks passed");
}

/** Text search helper scoped to a host (kept near the bottom for reuse). */
function byTextIn(host: HTMLElement, tag: string, label: string): Element | null {
  return Array.from(host.querySelectorAll(tag)).find((el) => (el.textContent ?? "").includes(label)) ?? null;
}

void main();
