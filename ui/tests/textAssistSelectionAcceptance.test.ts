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
const social: ScreenPush = { v: 2, op: "screen", install_id: "social", context_id: "ctx", digest, tag: "main", installation: { install_id: "social", digest, title: "Social", name: "social-content", version: "1", summary: "" }, contexts: [{ id: "ctx", label: "Test" }], runs: [], outbox: [], now: 1, publish_intents: { status: "ok", withheld: 0, rows: [] }, actions: ["social.drafts.update", "social.drafts.publish.stage", "read.run"] };
const minutes: ScreenPush = {
  ...social, install_id: "minutes", tag: "minutes", actions: ["records.update"],
  installation: { ...social.installation, install_id: "minutes", name: "meeting-minutes", title: "Meeting Minutes" },
};
const minutesReceipt = {
  ...receipt, tag: "minutes", install_id: minutes.install_id, context_id: minutes.context_id, digest,
  host_contract: "screen-records.v1", operations: ["records.list", "records.update", "screen.route.patch"],
  navigation: { section_query: "minutes", default_section: "all", sections: [{ id: "all", label: "All meetings" }] },
  display_scope_key: "e".repeat(64), display_session_key: "f".repeat(64), remote_images: [],
};
const a = `sdr-${"1".repeat(32)}`, b = `sdr-${"2".repeat(32)}`;
type Selected = { kind: "social_draft"; draft_id: string } | { kind: "minutes_record"; record_id: string };
type SelectionRequest = { selection: Selected | null; selection_seq: number; action_token: string };
type AssistRequest = { request_id: string; purpose: string; draft: string; selection_receipt: string; context: Selected & { revision: number } };
const pending: Array<{ body: SelectionRequest; reply: (response: Response) => void }> = [];
const assists: AssistRequest[] = [];
const recordsActions: Array<{ operation: string; args: unknown }> = [];
let nextRecordReply: Promise<Response> | null = null;
let clearRequests = 0;
let deferredClear: Promise<Response> | null = null;
globalThis.fetch = async (path, init) => {
  if (String(path) === "/api/app-installations/social/screens/main/mount") return Response.json(receipt);
  if (String(path) === "/api/app-installations/minutes/screens/minutes/mount") return Response.json(minutesReceipt);
  if (String(path) === "/api/app-screen-tools/revoke") return Response.json({});
  if (String(path) === "/api/text-assist" && init?.method !== "POST") return Response.json({ purposes: ["content_draft", "summary"], context_version: 3 });
  if (String(path) === "/api/app-screen-services/call") {
    recordsActions.push(JSON.parse(String(init?.body)));
    const response = nextRecordReply;
    nextRecordReply = null;
    return response ?? Response.json({ status: "ok" });
  }
  if (String(path) === "/api/text-assist/selection") {
    const body: SelectionRequest = JSON.parse(String(init?.body));
    if (!body.selection) {
      clearRequests++;
      return deferredClear ?? new Response(null, { status: 204 });
    }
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
  sent: Array<Record<string, unknown>> = [];
  closed = false;
  start() {}
  close() { this.closed = true; }
  postMessage(value: Record<string, unknown>) { this.sent.push(value); }
  receive(data: unknown) { this.onmessage?.({ data }); }
}
const rootNode = document.createElement("main"); document.body.append(rootNode);
const root = createRoot(rootNode);
const flush = () => React.act(async () => { await Promise.resolve(); });
let setRoute!: (route: ScreenRoute) => void;
const genericCalls: string[] = [];
function Harness({ projection }: { projection: ScreenPush }) {
  const section = projection.install_id === "minutes" ? "all" : "studio";
  const [route, update] = React.useState<ScreenRoute>({ section, view: "list", record_id: null, segment_id: null });
  setRoute = update;
  return React.createElement(LocaleProvider, null, React.createElement(ScreenOutlet, {
    projection, fallback: null, route,
    onRoute: patch => update(old => ({ ...old, ...patch })),
    actions: { call: async (verb) => { genericCalls.push(verb); return { ok: true as const, data: {} }; }, planner: async () => ({ code: "forbidden", text: "Unavailable" }) },
  }));
}
async function mount(projection: ScreenPush, accepts: string[]) {
  await React.act(async () => root.render(React.createElement(Harness, { key: projection.install_id, projection })));
  await flush();
  const frame = rootNode.querySelector("iframe");
  if (!frame?.contentWindow) throw new Error(`${projection.install_id} editor did not mount`);
  frame.focus();
  const port = new Port();
  const event = new win.Event("message");
  const data = { v: 1, op: "init", tag: projection.tag, bridge_nonce: receipt.bridge_nonce, generation: receipt.generation };
  for (const [key, value] of Object.entries({ source: frame.contentWindow, origin: "null", ports: [port], data })) Object.defineProperty(event, key, { value });
  await React.act(async () => { win.dispatchEvent(event); port.receive({ v: 1, op: "ready", accepts }); });
  assert(!port.closed && port.sent.some(message => message.op === "screen"), `${projection.install_id} negotiated its editor protocol`);
  return port;
}

async function socialDraftRoute() {
  const port = await mount(social, ["screen.v2", "screen-actions.v1", "screen-text-assist-route.v1"]);
  const request = (id: string, draftId: string, revision = 1) => port.receive({ v: 2, op: "call", id, verb: "screen.text-assist.v2", args: { op: "request", request_id: "9b7a75a1-0a5a-4fee-9dc7-88c6b7a882dd", draft: "Draft", context: { kind: "social_draft", draft_id: draftId, revision } } });
  await React.act(async () => request("none", a));
  assert(pending.length === 0 && assists.length === 0, "an unselected draft cannot nominate authority");
  await React.act(async () => setRoute({ section: "studio", view: "list", record_id: a, segment_id: null }));
  await React.act(async () => request("first", a));
  const first = pending[0]?.body.selection;
  assert(pending.length === 1 && first?.kind === "social_draft" && first.draft_id === a, "host nominates the committed route");
  await React.act(async () => setRoute({ section: "studio", view: "list", record_id: b, segment_id: null }));
  await React.act(async () => request("replacement", b));
  const replacement = pending[1]?.body.selection;
  assert(pending.length === 2 && replacement?.kind === "social_draft" && replacement.draft_id === b && pending[1].body.selection_seq > pending[0].body.selection_seq, "replacement advances the selection fence");
  await React.act(async () => pending[0].reply(Response.json({ selection_receipt: "old", revision: 1, expires_at: Date.now() / 1000 + 60 })));
  await flush(); assert(assists.length === 0, "late old receipt cannot trigger inference");
  await React.act(async () => pending[1].reply(Response.json({ selection_receipt: "new", revision: 2, expires_at: Date.now() / 1000 + 60 })));
  await flush(); assert(assists.length === 0, "canonical revision mismatch refuses inference");
  await React.act(async () => request("fresh", b, 2));
  assert(pending.length === 3, "a fresh request obtains a new receipt");
  await React.act(async () => pending[2].reply(Response.json({ selection_receipt: "fresh", revision: 2, expires_at: Date.now() / 1000 + 60 })));
  await flush();
  const context = assists[0]?.context;
  assert(assists.length === 1 && assists[0].selection_receipt === "fresh" && context?.kind === "social_draft" && context.draft_id === b, "only the fresh committed record reaches inference");
  assert(genericCalls.length === 0 && recordsActions.length === 0, "a suggestion may not stage a publication or save a draft");
  await React.act(async () => port.receive({ v: 2, op: "call", id: "save", verb: "social.drafts.update", args: { draft_id: b, expected_revision: 2, caption: "Draft suffix" } }));
  assert(genericCalls.join() === "social.drafts.update", "explicit Save does not stage a publication");
  await React.act(async () => port.receive({ v: 2, op: "call", id: "publish", verb: "social.drafts.publish.stage", args: { draft_id: b, revision: 3 } }));
  assert(genericCalls.join() === "social.drafts.update,social.drafts.publish.stage", "only the separate Publish action stages a publication");
  await React.act(async () => port.receive({ v: 2, op: "call", id: "generic", verb: "read.run", args: {} }));
  assert(genericCalls.at(-1) === "read.run", "ordinary generic reads are unchanged");
}

async function meetingMinutesRoute() {
  const port = await mount(minutes, ["screen.v2", "screen-records.v1", "screen-locale.v1", "screen-audio.v2"]);
  const record = "meeting-fixture";
  const requestId = "6de767c1-4fd7-469e-b3b4-18d736602266";
  const request = (id: string, recordId: string) => port.receive({
    v: 2, op: "call", id, verb: "screen.text-assist.v2",
    args: { op: "request", request_id: requestId, draft: "Summary", context: { kind: "minutes_record", record_id: recordId, revision: 4 } },
  });
  const start = pending.length;
  const before = assists.length;
  await React.act(async () => request("no-route", record));
  await React.act(async () => setRoute({ section: "all", view: "list", record_id: record, segment_id: null }));
  await React.act(async () => request("wrong-record", "another-meeting"));
  assert(pending.length === start && assists.length === before, "Minutes only assists the meeting selected by the board");
  for (const id of ["no-route", "wrong-record"]) {
    assert(port.sent.some(reply => reply.id === id && reply.ok === true && reply.data === null), "Minutes refuses an unmatched selection without closing the editor");
  }
  await React.act(async () => request("summary", record));
  const selected = pending[start]?.body;
  assert(selected?.action_token === minutesReceipt.action_token && selected.selection?.kind === "minutes_record" && selected.selection.record_id === record, "Minutes requests a receipt using the mounted records editor");
  await React.act(async () => pending[start].reply(Response.json({ selection_receipt: "minutes-proof", revision: 4, expires_at: Date.now() / 1000 + 60 })));
  const result = assists[before];
  assert(assists.length === before + 1 && result.purpose === "summary" && result.draft === "Summary" && result.request_id === requestId && result.selection_receipt === "minutes-proof" && result.context.kind === "minutes_record" && result.context.record_id === record && result.context.revision === 4 && !("source" in result), "the summary request sends the selected record proof, not its transcript");
  assert(port.sent.some(reply => reply.id === "summary" && (reply.data as { completion?: string } | null)?.completion === " suffix"), "the Minutes editor gets a suggestion");
  assert(recordsActions.length === 0, "a returned summary suggestion does not write the meeting record");
  const save = { record_id: record, expected_revision: 4, profile: { summary: "Summary suffix" }, consent_provenance: { method: "screen_form" } };
  await React.act(async () => port.receive({ v: 2, op: "call", id: "save", verb: "records.update", args: save }));
  assert(recordsActions.length === 1 && recordsActions[0].operation === "records.update" && JSON.stringify(recordsActions[0].args) === JSON.stringify(save), "only explicit Save updates the selected revision with the accepted text");

  await meetingNavigationAuthority(port, record);
}

async function meetingNavigationAuthority(port: Port, initial: string) {
  const frame = rootNode.querySelector("iframe")!;
  const target = "next-meeting";
  let activated = false;
  const priorActivation = Object.getOwnPropertyDescriptor(navigator, "userActivation");
  Object.defineProperty(navigator, "userActivation", { configurable: true, value: { get isActive() { return activated; } } });
  const message = (id: string, verb: string, args: unknown) => port.receive({ v: 2, op: "call", id, verb, args });
  const navigate = (id: string) => message(id, "screen.route.patch", { record_id: target });
  const command = (record_id: string) => Response.json({ host_command: { operation: "screen.route.patch", args: { record_id } } });
  const currentRecord = () => (port.sent.findLast(message => message.op === "screen")?.route as ScreenRoute | undefined)?.record_id;
  const refused = (id: string, reason: string) => {
    assert(port.sent.some(message => message.id === id && message.ok === false) && currentRecord() === initial && !port.closed, reason);
  };
  const prepare = async (id: string) => {
    const recordCalls = recordsActions.length;
    const { promise, resolve } = Promise.withResolvers<Response>();
    nextRecordReply = promise;
    await React.act(async () => navigate(id));
    assert(recordsActions.length === recordCalls + 1 && recordsActions.at(-1)?.operation === "screen.route.patch", "activated navigation reaches the record service");
    return resolve;
  };
  try {
    const before = recordsActions.length;
    assert(document.activeElement === frame, "Minutes frame is focused before testing activation");
    await React.act(async () => navigate("no-activation"));
    refused("no-activation", "a focused frame cannot change meeting without user activation");
    assert(recordsActions.length === before, "non-activated navigation does not reach the record service");

    activated = true;
    const mismatch = await prepare("wrong-target");
    await React.act(async () => mismatch(command("unrequested-meeting")));
    refused("wrong-target", "a service response cannot redirect navigation to another meeting");

    const unfocused = await prepare("blurred-frame");
    frame.blur();
    assert(document.activeElement !== frame, "the iframe lost focus before the command arrived");
    await React.act(async () => unfocused(command(target)));
    refused("blurred-frame", "a matching navigation command still requires the editor to be focused");

    frame.focus();
    const allowed = await prepare("activated-route");
    await React.act(async () => allowed(command(target)));
    assert(port.sent.some(message => message.id === "activated-route" && message.ok === true) && currentRecord() === target, "the activated, focused request commits exactly its requested meeting");

    await React.act(async () => setRoute({ section: "all", view: "list", record_id: initial, segment_id: null }));
    nextRecordReply = Promise.resolve(command(target));
    await React.act(async () => message("replayed-command", "records.list", {}));
    refused("replayed-command", "a later unrelated record response cannot reuse the completed navigation");
  } finally {
    if (priorActivation) Object.defineProperty(navigator, "userActivation", priorActivation);
    else Reflect.deleteProperty(navigator, "userActivation");
    nextRecordReply = null;
  }
}

async function cancelManualBrief() {
  const port = await mount(social, ["screen.v2", "screen-actions.v1", "screen-text-assist-route.v1"]);
  const { promise, resolve } = Promise.withResolvers<Response>();
  const requestId = "48a19085-a848-45fe-ac29-6e6b655573bd";
  const request = (id: string) => port.receive({ v: 2, op: "call", id, verb: "screen.text-assist.v2", args: {
    op: "request", request_id: requestId, draft: "Draft", context: { kind: "social_manual_brief", brief: "Write a tasting note." },
  } });
  const before = assists.length;
  const clears = clearRequests;
  deferredClear = promise;
  try {
    await React.act(async () => request("manual"));
    assert(clearRequests === clears + 1, "a manual brief clears any saved selection before requesting text");
    await React.act(async () => port.receive({ v: 2, op: "call", id: "cancel", verb: "screen.text-assist.v2", args: { op: "cancel", request_id: requestId } }));
    await React.act(async () => resolve(new Response(null, { status: 204 })));
    assert(assists.length === before, "a canceled brief does not request a completion after its clear reply");
    await React.act(async () => request("retry"));
    assert(assists.length === before + 1 && !port.closed, "canceling a brief leaves the same mounted Social editor usable");
  } finally {
    deferredClear = null;
    resolve(new Response(null, { status: 204 }));
  }
}

async function main() {
  try {
    await React.act(async () => setTextAssistPreference(true));
    await socialDraftRoute();
    await meetingMinutesRoute();
    await cancelManualBrief();
  } finally {
    await React.act(async () => { setTextAssistPreference(false); root.unmount(); });
    await win.happyDOM.close();
  }

  console.log("text assist selection acceptance passed");
}
void main().catch((error: unknown) => { console.error(error); process.exitCode = 1; });
