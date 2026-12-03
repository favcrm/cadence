/** CAD-1777: independently authored from the ticket, not the implementation.
 * Exercise the mounted records frame, real parser and local action dispatch.
 */
import type { ScreenPush, ScreenRoute } from "../src/features/workspace-apps/screen/screenProtocol";
import type * as ReactModule from "react";
import type * as ReactDomModule from "react-dom/client";
import type * as LocaleModule from "../src/lib/locale";
import type ScreenOutletComponent from "../src/features/workspace-apps/screen/ScreenOutlet";
import { textAssistMatchesSelection } from "../src/features/workspace-apps/screen/screenProtocol";

declare function require(name: string): any;
export {};
function assert(value: unknown, why: string): asserts value {
  if (!value) throw new Error(why);
}
const minutes = { kind: "minutes_record" as const, record_id: "record-a", revision: 1 };
const draft = { kind: "social_draft" as const, draft_id: "record-a", revision: 1 };
const brief = { kind: "social_manual_brief" as const, brief: "Launch" };
assert(!textAssistMatchesSelection("summary", minutes, null, null), "a saved record needs a host selection");
assert(textAssistMatchesSelection("summary", minutes, "record-a", null), "matching route admits the record");
assert(textAssistMatchesSelection("content_draft", draft, null, "record-a"), "matching drawer admits the draft");
assert(!textAssistMatchesSelection("content_draft", draft, "record-b", "record-a"), "conflicting host IDs refuse the draft");
assert(!textAssistMatchesSelection("content_draft", draft, "record-b", null), "a different selected ID refuses the draft");
assert(!textAssistMatchesSelection("content_draft", brief, "record-a", null), "manual brief cannot replace a selected saved record");
assert(textAssistMatchesSelection("content_draft", brief, null, null), "an unselected manual brief remains available");
const { Window } = require("happy-dom");
const win = new Window({ url: "http://localhost/apps/records-drawer-acceptance", settings: { fetch: { interceptor: {
  beforeAsyncRequest: async ({ window }: { window: any }) => new window.Response("<!doctype html><title>Records acceptance</title>", { headers: { "Content-Type": "text/html" } }),
} } } });
for (const name of ["window", "document", "Node", "Element", "HTMLElement", "HTMLInputElement", "HTMLTextAreaElement", "SVGElement", "navigator", "MutationObserver", "ResizeObserver", "Event", "MouseEvent", "KeyboardEvent", "location", "history", "sessionStorage"])
  Object.defineProperty(globalThis, name, { value: name === "window" ? win : win[name], configurable: true, writable: true });
for (const name of ["addEventListener", "removeEventListener"])
  Object.defineProperty(globalThis, name, { value: win[name].bind(win), configurable: true });
Object.defineProperty(globalThis, "crypto", { value: require("crypto").webcrypto, configurable: true });
Object.defineProperty(globalThis, "IS_REACT_ACT_ENVIRONMENT", { value: true });
const loader = require("module"), originalRequire = loader.prototype.require;
loader.prototype.require = function(this: unknown, id: string) {
  if (id.endsWith(".css")) return {};
  if (id === "@hugeicons/core-free-icons") return new Proxy({}, { get: () => ({}) });
  if (id === "@hugeicons/react") return { HugeiconsIcon: () => null };
  return originalRequire.apply(this, arguments);
};
const React = require("react") as typeof ReactModule;
const { createRoot } = require("react-dom/client") as typeof ReactDomModule;
const { LocaleProvider } = require("../src/lib/locale") as typeof LocaleModule;
const ScreenOutlet = require("../src/features/workspace-apps/screen/ScreenOutlet").default as typeof ScreenOutletComponent;
const digest = "sha256:" + "c".repeat(64);
const receipt = {
  mount: `/api/app-screen/${"b".repeat(64)}`, bridge_nonce: "a".repeat(64), generation: 1, tag: "main",
  action_token: "d".repeat(64), tools: [], host_contract: "screen-records.v1", operations: ["records.list", "records.show"],
  navigation: { section_query: "crm", default_section: "customers", sections: [{ id: "customers", label: "Customers" }, { id: "segments", label: "Segments" }] },
  install_id: "records-drawer-acceptance", context_id: "context-a", digest,
  display_scope_key: "e".repeat(64), display_session_key: "f".repeat(64), remote_images: [],
};
const projection: ScreenPush = {
  v: 2, op: "screen", install_id: receipt.install_id, digest, tag: "main", context_id: receipt.context_id,
  installation: { install_id: receipt.install_id, name: receipt.install_id, title: "Records drawer", version: "1.0.0", digest, summary: "" },
  contexts: [{ id: receipt.context_id, label: "Acceptance" }], runs: [], outbox: [], now: 1,
  publish_intents: { status: "ok", withheld: 0, rows: [] }, actions: ["records.list"],
};
const requests: string[] = [];
let wabaReceipt = false;
globalThis.fetch = async (input, init) => {
  requests.push(String(input));
  // Frame teardown revokes its mount token; this is not a records operation.
  if (String(input) === "/api/app-screen-tools/revoke" && init?.method === "POST")
    return new Response("{}", { headers: { "Content-Type": "application/json" } });
  assert(String(input) === `/api/app-installations/${receipt.install_id}/screens/main/mount` && init?.method === "POST", "presentation must never reach a backend operation");
  return new Response(JSON.stringify(wabaReceipt ? { ...receipt, operations: ["records.list", "records.show", "records.update"] } : receipt), { headers: { "Content-Type": "application/json" } });
};
class Port {
  onmessage: ((event: { data: unknown }) => void) | null = null;
  onmessageerror: (() => void) | null = null;
  sent: Record<string, unknown>[] = [];
  closed = false;
  start() {}
  close() { this.closed = true; }
  postMessage(value: Record<string, unknown>) { this.sent.push(value); }
  receive(data: unknown) { this.onmessage?.({ data }); }
}
const host = document.createElement("section");
document.body.append(host);
const flush = () => React.act(async () => { await Promise.resolve(); });
async function mount(shell: boolean, optedIn = true, customer?: { route: ScreenRoute; readOnly: boolean }) {
  const root = createRoot(host);
  const effects: string[] = [];
  function Harness() {
    const [mode, setMode] = React.useState<"outlet" | "drawer">("outlet");
    return React.createElement(LocaleProvider, null, React.createElement(ScreenOutlet, {
      projection: customer ? { ...projection, installation: { ...projection.installation, name: "crm" } } : projection,
      fallback: React.createElement("p", null, "Frame refused"), presentation: mode,
      route: customer?.route, readOnly: customer?.readOnly,
      onScreenDrawer: shell ? (next, surface) => { effects.push(`${next}:${surface ?? ""}`); setMode(next); } : undefined,
    }));
  }
  await React.act(async () => root.render(React.createElement(Harness)));
  await flush();
  const frame = host.querySelector("iframe");
  assert(frame?.contentWindow, "the real records outlet mounted");
  const port = new Port();
  const event = new win.Event("message");
  for (const [key, value] of Object.entries({ source: frame.contentWindow, origin: "null", ports: [port], data: { v: 1, op: "init", tag: "main", bridge_nonce: receipt.bridge_nonce, generation: 1 } }))
    Object.defineProperty(event, key, { value });
  await React.act(async () => {
    win.dispatchEvent(event);
    port.receive({ v: 1, op: "ready", accepts: ["screen.v2", "screen-records.v1", ...(optedIn ? ["screen-presentation.v1"] : [])] });
  });
  await flush();
  assert(!port.closed && port.sent.some(message => message.op === "screen"), "records handshake succeeded before exercising the guard");
  const send = async (id: string, verb: string, args: Record<string, unknown>) => {
    await React.act(async () => { port.receive({ v: 2, op: "call", id, verb, args }); });
    await flush();
    return port.sent.find(message => message.op === "reply" && message.id === id);
  };
  return { port, effects, frame, send, close: () => React.act(async () => root.unmount()) };
}
async function main() {
  const live = await mount(true);
  try {
    const before = requests.length;
    const bad = await live.send("forged", "screen.drawer.open", { surface: "customer", install_id: "another-install" });
    const refusal = bad?.refusal;
    assert(bad?.ok === false && refusal !== null && typeof refusal === "object" && "code" in refusal && refusal.code === "bad_args", "forged scope field is refused by the actual local guard");
    assert(!live.port.closed && live.effects.length === 0, "bad arguments neither open the drawer nor retire a valid frame");
    assert((await live.send("open", "screen.drawer.open", { surface: "customer" }))?.ok === true, "valid control opens an authorized negotiated records drawer");
    assert(live.port.sent.some(message => message.op === "presentation" && message.mode === "drawer"), "real host state reaches the same frame");
    assert((await live.send("close", "screen.drawer.close", {}))?.ok === true, "valid control closes the drawer");
    assert(JSON.stringify(live.effects) === JSON.stringify(["drawer:customer", "outlet:"]), "only validated presentation calls change geometry");
    assert(host.querySelector("iframe") === live.frame && requests.length === before, "open and close preserve the frame and make no backend call");
    await live.send("cross-contract", "social.drafts.create", {});
    assert(live.port.closed && !host.querySelector("iframe") && JSON.stringify(live.effects) === JSON.stringify(["drawer:customer", "outlet:"]), "presentation does not admit unrelated generic social actions");
  } finally { await live.close(); }

  for (const [label, shell, optedIn] of [["no-capable-host", false, true], ["no-negotiation", true, false]] as const) {
    const denied = await mount(shell, optedIn);
    try {
      const reply = await denied.send(label, "screen.drawer.open", { surface: "customer" });
      assert(denied.effects.length === 0 && (denied.port.closed || reply?.ok === false), `${label}: a forged call cannot change presentation`);
    } finally { await denied.close(); }
  }
  const retired = await mount(true);
  await retired.close();
  await retired.send("retired", "screen.drawer.open", { surface: "segment" });
  assert(retired.port.closed && retired.effects.length === 0, "a retired records frame cannot reopen host presentation");
  const selected = { section: "customers", view: "list", record_id: "selected", segment_id: null } as const;
  win.history.replaceState(null, "", "/apps/records-drawer-acceptance?crm=segments&record=elsewhere");
  const sharingVisible = () => Array.from(host.querySelectorAll("button")).some(button => button.textContent === "Customer sharing");
  for (const readOnly of [false, true]) {
    const recordView = await mount(true, true, { route: selected, readOnly });
    try {
      assert(sharingVisible() === !readOnly, readOnly
        ? "a read-only outlet cannot open customer sharing"
        : "a normal outlet follows its selected customer, not the unrelated board URL");
      if (!readOnly) {
        assert((await recordView.send("open-sharing-drawer", "screen.drawer.open", { surface: "customer" }))?.ok === true, "the legacy customer drawer opens");
        assert(!sharingVisible(), "the legacy drawer does not present the sharing control");
        assert((await recordView.send("close-sharing-drawer", "screen.drawer.close", {}))?.ok === true, "the legacy customer drawer closes");
        assert(sharingVisible(), "returning to the outlet restores the sharing control for the selected customer");
      }
    } finally { await recordView.close(); }
  }
  wabaReceipt = true;
  const wabaProjection = { ...projection, installation: { ...projection.installation, name: "waba" } };
  const root = createRoot(host);
  const renderWaba = (allowCrmLinkage: boolean) => React.createElement(LocaleProvider, null, React.createElement(ScreenOutlet, {
    projection: wabaProjection,
    fallback: React.createElement("p", null, "Frame refused"),
    allowCrmLinkage,
  }));
  try {
    await React.act(async () => root.render(renderWaba(true)));
    await flush();
    const ownerFrame = host.querySelector("iframe");
    assert(ownerFrame, "an admitted WABA owner mounts a real screen iframe");
    assert(new URL(ownerFrame.src, win.location.href).searchParams.get("wa_crm_link") === "1", "the owner iframe receives the CRM linkage hint");

    await React.act(async () => root.render(renderWaba(false)));
    await flush();
    const memberFrame = host.querySelector("iframe");
    assert(memberFrame, "a WABA member with the same generic record operations mounts an iframe");
    assert(memberFrame !== ownerFrame && !ownerFrame.isConnected, "changing owner capability displaces the old iframe");
    assert(!new URL(memberFrame.src, win.location.href).searchParams.has("wa_crm_link"), "the member iframe receives no CRM linkage hint");
  } finally {
    await React.act(async () => root.unmount());
    wabaReceipt = false;
  }
  assert(requests.every(path => path === `/api/app-installations/${receipt.install_id}/screens/main/mount` || path === "/api/app-screen-tools/revoke"), `no presentation path used a records backend endpoint: ${JSON.stringify(requests)}`);
  await win.happyDOM.close();
  console.log("CAD-1777 independent records drawer guard acceptance passed");
}
void main();
