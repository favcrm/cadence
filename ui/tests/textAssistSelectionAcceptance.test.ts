import type * as ReactModule from "react";
import type * as HappyDOM from "happy-dom";
import type * as ReactDomModule from "react-dom/client";
import type * as LocaleModule from "../src/lib/locale";
import type * as AssistModule from "../src/lib/textAssist";
import type ScreenOutletComponent from "../src/features/workspace-apps/screen/ScreenOutlet";
import type { ScreenPush, ScreenRoute } from "../src/features/workspace-apps/screen/screenProtocol";

declare function require<T>(name: string): T;
declare const process: { exitCode?: number };
function assert(value: unknown, message: string): void { if (!value) throw new Error(message); }
const { Window } = require<typeof HappyDOM>("happy-dom");
const win = new Window({ url: "http://localhost/apps/social", settings: { fetch: { interceptor: {
  beforeAsyncRequest: async ({ window }) => new window.Response("<!doctype html>", { headers: { "Content-Type": "text/html" } }),
} } } });
for (const name of ["window", "document", "Node", "Element", "HTMLElement", "HTMLInputElement", "HTMLTextAreaElement", "SVGElement", "navigator", "MutationObserver", "ResizeObserver", "Event", "location", "history", "sessionStorage"] as const)
  Object.defineProperty(globalThis, name, { value: name === "window" ? win : win[name], configurable: true, writable: true });
for (const name of ["addEventListener", "removeEventListener"] as const)
  Object.defineProperty(globalThis, name, { value: win[name].bind(win), configurable: true });
Object.defineProperty(globalThis, "crypto", { value: require<{ webcrypto: Crypto }>("crypto").webcrypto, configurable: true });
Object.defineProperty(globalThis, "IS_REACT_ACT_ENVIRONMENT", { value: true });
Object.defineProperty(document, "visibilityState", { value: "visible", configurable: true });
Object.defineProperty(document, "hasFocus", { value: () => true, configurable: true });
const React = require<typeof ReactModule>("react");
const { createRoot } = require<typeof ReactDomModule>("react-dom/client");
const { LocaleProvider } = require<typeof LocaleModule>("../src/lib/locale");
const { setTextAssistPreference } = require<typeof AssistModule>("../src/lib/textAssist");
const ScreenOutlet = require<{ default: typeof ScreenOutletComponent }>("../src/features/workspace-apps/screen/ScreenOutlet").default;
const digest = `sha256:${"c".repeat(64)}`;
const receipt = { mount: `/api/app-screen/${"b".repeat(64)}`, bridge_nonce: "a".repeat(64), generation: 1, tag: "main", action_token: "d".repeat(64), tools: [] };
const projection: ScreenPush = { v: 2, op: "screen", install_id: "social", context_id: "ctx", digest, tag: "main", installation: { install_id: "social", digest, title: "Social", name: "social-content", version: "1", summary: "" }, contexts: [{ id: "ctx", label: "Test" }], runs: [], outbox: [], now: 1, publish_intents: { status: "ok", withheld: 0, rows: [] }, actions: ["social.drafts.update", "read.run"] };
const a = `sdr-${"1".repeat(32)}`, b = `sdr-${"2".repeat(32)}`;
type SelectionRequest = { selection: { draft_id: string } | null; selection_seq: number };
type AssistRequest = { request_id: string; selection_receipt: string; context: { draft_id: string } };
const pending: Array<{ body: SelectionRequest; reply: (response: Response) => void }> = [];
const assists: AssistRequest[] = [];
globalThis.fetch = async (path, init) => {
  if (String(path).endsWith("/mount")) return Response.json(receipt);
  if (String(path) === "/api/app-screen-tools/revoke") return Response.json({});
  if (String(path) === "/api/text-assist" && init?.method !== "POST") return Response.json({ purposes: ["content_draft"], context_version: 3 });
  if (String(path) === "/api/text-assist/selection") {
    const body: SelectionRequest = JSON.parse(String(init?.body));
    if (!body.selection) return new Response(null, { status: 204 });
    const { promise, resolve } = Promise.withResolvers<Response>();
    pending.push({ body, reply: resolve });
    return promise;
  }
  if (String(path) === "/api/text-assist") { const body: AssistRequest = JSON.parse(String(init?.body)); assists.push(body); return Response.json({ request_id: body.request_id, completion: " suffix" }); }
  throw new Error(`Unexpected fetch ${String(path)}`);
};
class Port {
  onmessage: ((event: { data: unknown }) => void) | null = null;
  onmessageerror: (() => void) | null = null;
  sent: unknown[] = [];
  closed = false;
  start() {}
  close() { this.closed = true; }
  postMessage(value: unknown) { this.sent.push(value); }
  receive(data: unknown) { this.onmessage?.({ data }); }
}
const rootNode = document.createElement("main"); document.body.append(rootNode);
const root = createRoot(rootNode);
const flush = () => React.act(async () => { await Promise.resolve(); });
let setRoute!: (route: ScreenRoute) => void;
let genericCalls = 0;
function Harness() {
  const [route, update] = React.useState<ScreenRoute>({ section: "studio", view: "list", record_id: null, segment_id: null });
  setRoute = update;
  return React.createElement(LocaleProvider, null, React.createElement(ScreenOutlet, {
    projection, fallback: null, route,
    onRoute: patch => update(old => ({ ...old, ...patch })),
    actions: { call: async () => { genericCalls++; return { ok: true as const, data: {} }; }, planner: async () => ({ code: "forbidden", text: "Unavailable" }) },
  }));
}
async function main() {
  await React.act(async () => { setTextAssistPreference(true); root.render(React.createElement(Harness)); });
  await flush();
  const frame = rootNode.querySelector("iframe"); if (!frame?.contentWindow) throw new Error("social frame mounted");
  frame.focus();
  const port = new Port(); const event = new win.Event("message");
  for (const [key, value] of Object.entries({ source: frame.contentWindow, origin: "null", ports: [port], data: { v: 1, op: "init", tag: "main", bridge_nonce: receipt.bridge_nonce, generation: 1 } })) Object.defineProperty(event, key, { value });
  await React.act(async () => { win.dispatchEvent(event); port.receive({ v: 1, op: "ready", accepts: ["screen.v2", "screen-actions.v1", "screen-text-assist-route.v1"] }); });
  const request = (id: string, draftId: string, revision = 1) => port.receive({ v: 2, op: "call", id, verb: "screen.text-assist.v2", args: { op: "request", request_id: "9b7a75a1-0a5a-4fee-9dc7-88c6b7a882dd", draft: "Draft", context: { kind: "social_draft", draft_id: draftId, revision } } });
  await React.act(async () => request("none", a));
  assert(pending.length === 0 && assists.length === 0, "an unselected draft cannot nominate authority");
  await React.act(async () => setRoute({ section: "studio", view: "list", record_id: a, segment_id: null }));
  await React.act(async () => request("first", a));
  assert(pending.length === 1 && pending[0].body.selection?.draft_id === a, "host nominates the committed route");
  await React.act(async () => setRoute({ section: "studio", view: "list", record_id: b, segment_id: null }));
  await React.act(async () => request("replacement", b));
  assert(pending.length === 2 && pending[1].body.selection?.draft_id === b && pending[1].body.selection_seq > pending[0].body.selection_seq, "replacement advances the selection fence");
  await React.act(async () => pending[0].reply(Response.json({ selection_receipt: "old", revision: 1, expires_at: Date.now() / 1000 + 60 })));
  await flush(); assert(assists.length === 0, "late old receipt cannot trigger inference");
  await React.act(async () => pending[1].reply(Response.json({ selection_receipt: "new", revision: 2, expires_at: Date.now() / 1000 + 60 })));
  await flush(); assert(assists.length === 0, "canonical revision mismatch refuses inference");
  await React.act(async () => request("fresh", b, 2));
  assert(pending.length === 3, "a fresh request obtains a new receipt");
  await React.act(async () => pending[2].reply(Response.json({ selection_receipt: "fresh", revision: 2, expires_at: Date.now() / 1000 + 60 })));
  await flush(); assert(assists.length === 1 && assists[0].selection_receipt === "fresh" && assists[0].context.draft_id === b, "only the fresh committed record reaches inference");
  await React.act(async () => port.receive({ v: 2, op: "call", id: "generic", verb: "read.run", args: {} }));
  await flush(); assert(genericCalls === 1, "ordinary generic actions are unchanged");
  await React.act(async () => { setTextAssistPreference(false); root.unmount(); });
  await win.happyDOM.close();
  console.log("text assist selection acceptance passed");
}
void main().catch((error: unknown) => { console.error(error); process.exitCode = 1; });
