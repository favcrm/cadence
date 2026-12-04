import { AUDIO_UPLOAD_BYTES_MAX, parseChild, parseDraftImageRef, parseInit, parseScreenAudioCapture, parseScreenAudioSessionSnapshot, SCREEN_AUDIO_V1, SCREEN_AUDIO_V2, SCREEN_LOCALE_V1, SCREEN_WHATSAPP_PDF_PREVIEW_V1, type AudioSessionRequest, type ScreenAudioSessionSnapshot, type ScreenPush } from "../src/features/workspace-apps/screen/screenProtocol";
import { parseMount, ScreenChannel } from "../src/features/workspace-apps/screen/screenLifecycle";

function check(value: unknown, label: string): void { if (!value) throw new Error(label); }
const nonce = "a".repeat(64);
const receipt = { mount: `/api/app-screen/${"b".repeat(64)}`, bridge_nonce: nonce, generation: 2, tag: "main" };
const init = { v: 1, op: "init", tag: "main", bridge_nonce: nonce, generation: 2 };
const push: ScreenPush = { v: 1, op: "screen", install_id: "i", digest: "d", tag: "main", context_id: "c",
  installation: { install_id: "i", digest: "d", title: "t", name: "n", version: "v", summary: "" },
  contexts: [{ id: "c", label: "context" }], runs: [], outbox: [], now: 1 };
check(parseMount(receipt, "main"), "valid distinct capability/nonce");
check(!parseMount({ ...receipt, mount: `/api/app-screen/${nonce}` }, "main"), "capability is not bridge nonce");
check(!parseMount({ ...receipt, mount: "https://other.example/token" }, "main"), "foreign frame URL refused");
check(!parseInit({ ...init, operator: true }), "forged init field refused");
check(!parseChild({ v: 1, op: "ready", actor: "operator" }), "forged port field refused");
check(!parseChild({ v: 1, op: "state", data: "界".repeat(12000) }), "UTF8 state bound");
check(parseChild({ v: 1, op: "state", data: "x".repeat(32768) }), "exact byte bound accepted");
check(parseChild({v:2,op:"tool",id:"t1",alias:"text.generate",input:{messages:[]},request_id:"request-a",generation_scope:{operation:"caption",draft_id:"draft-a",revision:2}}),"draft-revision generation intent parses");
check(!parseChild({v:2,op:"tool",id:"t1",alias:"text.generate",input:{messages:[]},request_id:"request-a",generation_scope:{operation:"caption",draft_id:"draft-a"}}),"generation intent without revision is refused");
check(!parseChild({v:2,op:"tool",id:"t1",alias:"text.generate",input:{messages:[]},request_id:"request-a",generation_scope:{operation:"caption",draft_id:"draft-a",revision:2,request_id:"other"}}),"generation intent cannot override its key");

class Port {
  onmessage: ((event: { data: unknown }) => void) | null = null;
  onmessageerror: (() => void) | null = null;
  sent: unknown[] = [];
  closed = false;
  start() {}
  close() { this.closed = true; }
  postMessage(value: unknown) { this.sent.push(value); }
  receive(value: unknown) { this.onmessage?.({ data: value }); }
}
function mount() {
  const source = {} as Window;
  const port = new Port();
  let removed = 0, failed = 0, ready = 0;
  const channel = new ScreenChannel(source, receipt, push, () => ++removed, () => ++failed, () => ++ready);
  const event = { source, origin: "null", data: init, ports: [port as unknown as MessagePort] };
  return { channel, port, event, counts: () => ({ removed, failed, ready }) };
}
const good = mount();
good.channel.receive(good.event);
check(good.port.sent.length === 0, "no private push before ready");
good.port.receive({ v: 1, op: "ready" });
check(good.port.sent.length === 1 && good.counts().ready === 1, "ready then one push");
good.channel.update({ ...push, context_id: "other" });
check(good.port.closed && good.counts().removed === 1, "context changes close port and remove frame");
good.port.receive({ v: 1, op: "ready" });
check(good.port.sent.length === 1, "late message cannot revive retired mount");
const foreign = mount(); foreign.channel.receive({ ...foreign.event, source: {} as Window });
check(!foreign.port.closed && foreign.counts().ready === 0, "unrelated listeners own foreign ports, no data disclosed");
const foreignOrigin = mount(); foreignOrigin.channel.receive({ ...foreignOrigin.event, origin: "https://foreign.example" });
check(foreignOrigin.port.closed && foreignOrigin.counts().failed === 1, "owned frame with foreign origin fails closed");
const wrong = mount(); wrong.channel.receive({ ...wrong.event, data: { ...init, generation: 3 } });
check(wrong.port.closed && wrong.counts().failed === 1, "wrong generation fails closed");
const twice = mount(); twice.channel.receive(twice.event); twice.channel.receive(twice.event);
check(twice.port.closed && twice.counts().failed === 1, "second init closes mount");
const navigate = mount(); navigate.channel.receive(navigate.event); navigate.channel.load(); navigate.channel.load();
check(navigate.port.closed && navigate.counts().removed === 1, "self navigation tears down");
const forged = mount(); forged.channel.receive(forged.event); forged.port.receive({ v: 1, op: "rpc", actor: "operator" });
check(forged.port.closed && forged.counts().failed === 1, "no child RPC authority");

// CAD-1025: publish-intents.v1 is opt-in at `ready`; the first PUSH already
// carries the latest projection, and a forged opt-in closes the mount.
const intents = { status: "ok" as const, withheld: 0, rows: [{ intent_id: "i", install_id: "i", context_id: "c", run_id: "r",
  effect_id: "e", state: "queued" as const, channel: "instagram" as const, destination_id: "d", due_epoch: 1, timezone: "UTC" }] };
const extended: ScreenPush = { ...push, runs: [{ id: "r", state: "running", title: "t", snapshot_digest: "s", workflow: { title: "t" }, context_id: "c" }],
  outbox: [{ effect_id: "e", state: "done", title: "t", run_id: "r", context_id: "c" }],
  publish_intents: { status: "loading", withheld: 0, rows: [] } };
check(parseChild({ v: 1, op: "ready", accepts: ["publish-intents.v1"] }), "intent opt-in accepted");
for (const accepts of [[], ["publish-intents.v2"], ["publish-intents.v1", "publish-intents.v1"], "publish-intents.v1", ["publish-intents.v1", "grants"]])
  check(!parseChild({ v: 1, op: "ready", accepts }), `forged opt-in refused: ${JSON.stringify(accepts)}`);
const opted = mount(); opted.channel.update(extended); opted.channel.receive(opted.event);
opted.channel.update({ ...extended, publish_intents: intents });
check(opted.port.sent.length === 0, "no push before ready even after updates");
opted.port.receive({ v: 1, op: "ready", accepts: ["publish-intents.v1"] });
const first = opted.port.sent[0] as ScreenPush;
check(opted.port.sent.length === 1 && first.publish_intents?.rows[0]?.intent_id === "i", "first push carries the latest intents");
const bare = mount(); bare.channel.update(extended); bare.channel.receive(bare.event); bare.port.receive({ v: 1, op: "ready" });
const legacy = bare.port.sent[0] as Record<string, unknown> & ScreenPush;
check(!("publish_intents" in legacy) && !("context_id" in legacy.runs[0]) && !("run_id" in legacy.outbox[0]),
  "a child that did not opt in receives the exact v1 shape");
bare.channel.update({ ...extended, publish_intents: intents });
check(!("publish_intents" in (bare.port.sent[1] as object)), "later updates keep the negotiated shape");
const forgedOptIn = mount(); forgedOptIn.channel.receive(forgedOptIn.event);
forgedOptIn.port.receive({ v: 1, op: "ready", accepts: ["publish-intents.v1", "credentials"] });
check(forgedOptIn.port.closed && forgedOptIn.port.sent.length === 0, "forged opt-in closes the mount with nothing sent");
const chatOptIn = mount(); chatOptIn.channel.update(extended); chatOptIn.channel.receive(chatOptIn.event); chatOptIn.port.receive({ v: 1, op: "ready", accepts: ["chat-directive.v1"] });
check(chatOptIn.port.closed && chatOptIn.counts().failed === 1 && chatOptIn.port.sent.length === 0, "a workspace screen sending the chat opt-in is closed with nothing pushed");
const unextended = mount(); unextended.channel.receive(unextended.event); unextended.port.receive({ v: 1, op: "ready", accepts: ["publish-intents.v1"] });
check(unextended.port.closed && unextended.port.sent.length === 0, "an opted-in child never gets a push without publish_intents");
const switched = mount(); switched.channel.update(extended); switched.channel.receive(switched.event); switched.port.receive({ v: 1, op: "ready", accepts: ["publish-intents.v1"] });
switched.channel.update({ ...extended, context_id: "other", publish_intents: intents });
check(switched.port.closed && switched.port.sent.length === 1, "intents for a switched context never reach the old mount");
const overCap = { ...extended, publish_intents: { status: "ok" as const, withheld: 0,
  rows: Array.from({ length: 100 }, (_, k) => ({ ...intents.rows[0], intent_id: `i${k}`, destination_id: "d".repeat(1400) })) } };
const heavyOpt = mount(); heavyOpt.channel.update(overCap); heavyOpt.channel.receive(heavyOpt.event);
heavyOpt.port.receive({ v: 1, op: "ready", accepts: ["publish-intents.v1"] });
check(!heavyOpt.port.closed && (heavyOpt.port.sent[0] as ScreenPush).publish_intents?.status === "unavailable",
  "an opted-in push over the cap degrades to unavailable intents");
const heavyBare = mount(); heavyBare.channel.update(overCap); heavyBare.channel.receive(heavyBare.event);
heavyBare.port.receive({ v: 1, op: "ready" });
check(!heavyBare.port.closed && !("publish_intents" in (heavyBare.port.sent[0] as object)), "a legacy child is sized on its own shape");
const badLink = mount(); badLink.channel.update({ ...extended, outbox: [{ ...extended.outbox[0], run_id: "" }] });
badLink.channel.receive(badLink.event); badLink.port.receive({ v: 1, op: "ready", accepts: ["publish-intents.v1"] });
check(badLink.port.closed && badLink.port.sent.length === 0 && badLink.counts().failed === 1 && badLink.counts().ready === 0,
  "out-of-range linkage closes an opted-in mount with nothing sent and no ready");

// CAD-1177: a declared tool alias is advertised in `actions`; an undeclared
// one is not; advertising needs a minted action context and a tool host.
const tokenA = "c".repeat(64);
const toolReceipt = { ...receipt, action_token: tokenA, tools: ["instagram.read"] };
check(parseMount(toolReceipt, "main"), "a mount receipt may name declared tool aliases");
check(!parseMount({ ...toolReceipt, tools: ["Bad Alias"] }, "main"), "a malformed tool alias refuses the receipt");
check(!parseMount({ ...toolReceipt, tools: ["a.b", "a.b"] }, "main"), "duplicate tool aliases refuse the receipt");
check(!parseMount({ ...toolReceipt, extra: 1 }, "main"), "an unknown receipt field still refuses");
const actingPush: ScreenPush = { ...push, defaults: { context_id: "c", revision: 0, values: {} }, readiness: { ok: true, blockers: [] }, publish_intents: { status: "ok", withheld: 0, rows: [] }, actions: ["read.run"] };
const toolHost = { call: async () => ({ ok: true }), planner: () => null, onSlot: () => {}, onLink: () => {},
  invoke: async () => ({ ok: true }) } as unknown as ConstructorParameters<typeof ScreenChannel>[7];
function actingMount(r: typeof toolReceipt | typeof receipt, host: typeof toolHost) {
  const source = {} as Window; const port = new Port();
  const channel = new ScreenChannel(source, r, actingPush, () => {}, () => {}, () => {}, undefined, host);
  channel.receive({ source, origin: "null", data: init, ports: [port as unknown as MessagePort] });
  port.receive({ v: 1, op: "ready", accepts: ["screen.v2", "screen-actions.v1"] });
  return port;
}
const advertised = (actingMount(toolReceipt, toolHost).sent[0] as ScreenPush).actions!;
check(advertised.includes("instagram.read") && !advertised.includes("facebook.read") && advertised.includes("read.run"),
  "a declared alias appears in actions and an undeclared one does not");
check(!(actingMount({ ...toolReceipt, action_token: null } as never, toolHost).sent[0] as ScreenPush).actions!.includes("instagram.read"),
  "no minted action context: nothing is advertised");
check(!(actingMount(toolReceipt, { ...toolHost, invoke: undefined } as never).sent[0] as ScreenPush).actions!.includes("instagram.read"),
  "no tool host: nothing is advertised");

// Gates that must each be the reason nothing is advertised or accepted.
const noActionsPush: ScreenPush = { ...actingPush, actions: [] };
function actingMountWith(r: typeof toolReceipt, pushed: ScreenPush, accepts: string[]) {
  const source = {} as Window; const port = new Port();
  const channel = new ScreenChannel(source, r, pushed, () => {}, () => {}, () => {}, undefined, toolHost);
  channel.receive({ source, origin: "null", data: init, ports: [port as unknown as MessagePort] });
  port.receive({ v: 1, op: "ready", accepts });
  return port;
}
check(!(actingMountWith(toolReceipt, actingPush, ["screen.v2"]).sent[0] as ScreenPush).actions!.includes("instagram.read"),
  "a v2 child that did not opt into screen-actions.v1 is advertised no tool alias");
check((actingMountWith(toolReceipt, noActionsPush, ["screen.v2", "screen-actions.v1"]).sent[0] as ScreenPush).actions!.length === 0,
  "a non-operator projection (empty actions) is never given a tool alias");
check(!parseMount({ ...receipt, action_token: "not-a-token" }, "main"), "any string action_token is not accepted");
check(!parseMount({ ...receipt, action_token: 7 }, "main"), "a non-string action_token is refused");
check(!parseMount({ ...receipt, action_token: "b".repeat(64) }, "main"), "an action token equal to the frame capability is refused");
check(parseMount({ ...receipt, action_token: "d".repeat(64) }, "main"), "a distinct 64-hex action token is accepted");
// A dotted tool alias in a host-held draft image ref parses (a literal dot, not a backslash escape).
check(JSON.stringify(parseDraftImageRef("draft-image:d1:instagram.read")) === JSON.stringify({ draftId: "d1", alias: "instagram.read" }),
  "a dotted-alias draft image ref parses");
check(parseDraftImageRef("draft-image:d1:instagram..read") === null && parseDraftImageRef("draft-image:d1:Bad.Alias") === null &&
  parseDraftImageRef("image:d1") === null, "a malformed draft image ref does not parse");
// SOC-55: only the host-created drawer child reads its own open context;
// a primary (or another mount) is refused, and the value is host-local.
const ctxToken = "e".repeat(64);
const drawerReceipt = { ...receipt, action_token: ctxToken };
const drawerPush = { ...actingPush, v: 2 } as ScreenPush;
const drawerHost = { ...toolHost, onScreenDrawer: () => {} } as unknown as ConstructorParameters<typeof ScreenChannel>[7];
function contextMount(role: "primary" | "drawer", context: unknown) {
  const source = {} as Window; const port = new Port();
  const channel = new ScreenChannel(source, drawerReceipt, drawerPush, () => {}, () => {}, () => {}, undefined, drawerHost);
  channel.surfaceRole = role;
  channel.setDrawerContext(context);
  channel.receive({ source, origin: "null", data: init, ports: [port as unknown as MessagePort] });
  port.receive({ v: 1, op: "ready", accepts: ["screen.v2", "screen-actions.v1", "screen-surfaces.v1"] });
  return { channel, port };
}
const child = contextMount("drawer", { receipt_id: "app-tool-1", post_id: "post-1" });
child.port.receive({ v: 2, op: "call", id: "ctx-1", verb: "screen.drawer.context", args: {} });
const ctxReply = child.port.sent.find(m => (m as { id?: string }).id === "ctx-1") as { ok?: boolean; data?: { context?: unknown } } | undefined;
check(ctxReply?.ok === true && JSON.stringify(ctxReply.data?.context) === JSON.stringify({ receipt_id: "app-tool-1", post_id: "post-1" }),
  "the drawer child reads its own open context");
check(!child.port.closed, "reading the context does not close the drawer");
const primaryCtx = contextMount("primary", { secret: "x" });
primaryCtx.port.receive({ v: 2, op: "call", id: "ctx-2", verb: "screen.drawer.context", args: {} });
check(primaryCtx.port.closed, "only a drawer child may read the host context");
const emptyCtx = contextMount("drawer", null);
emptyCtx.port.receive({ v: 2, op: "call", id: "ctx-3", verb: "screen.drawer.context", args: {} });
const emptyReply = emptyCtx.port.sent.find(m => (m as { id?: string }).id === "ctx-3") as { ok?: boolean; data?: { context?: unknown } } | undefined;
check(emptyReply?.ok === true && emptyReply.data?.context === null, "an open without context reads null");
// A presentation-only peer has no independently mounted child to receive a
// context. Refuse the handoff rather than claiming it was delivered.
const legacyDrawerCalls: unknown[] = [];
const legacyDrawerSource = {} as Window;
const legacyDrawerPort = new Port();
const legacyDrawerHost = { ...toolHost, onScreenDrawer: (...args: unknown[]) => legacyDrawerCalls.push(args) } as unknown as ConstructorParameters<typeof ScreenChannel>[7];
const legacyDrawer = new ScreenChannel(legacyDrawerSource, drawerReceipt, drawerPush, () => {}, () => {}, () => {}, undefined, legacyDrawerHost);
legacyDrawer.receive({ source: legacyDrawerSource, origin: "null", data: init, ports: [legacyDrawerPort as unknown as MessagePort] });
legacyDrawerPort.receive({ v: 1, op: "ready", accepts: ["screen.v2", "screen-actions.v1", "screen-presentation.v1"] });
legacyDrawerPort.receive({ v: 2, op: "call", id: "legacy-ctx", verb: "screen.drawer.open", args: { surface: "post-context-v1", context: { receipt_id: "app-tool-1", post_id: "post-1" } } });
const refusedLegacy = legacyDrawerPort.sent.find(m => (m as { id?: string }).id === "legacy-ctx") as { ok?: boolean } | undefined;
check(refusedLegacy?.ok === false && legacyDrawerCalls.length === 0, "presentation-only peers refuse context handoffs");
legacyDrawerPort.receive({ v: 2, op: "call", id: "legacy-open", verb: "screen.drawer.open", args: { surface: "settings" } });
const openedLegacy = legacyDrawerPort.sent.find(m => (m as { id?: string }).id === "legacy-open") as { ok?: boolean } | undefined;
check(openedLegacy?.ok === true && legacyDrawerCalls.length === 1, "legacy context-free opens still work");

// CAD-2525: the canvas mount tells only a frame that opted into
// screen-canvas.v1 that it is `canvas` + `readOnly`; every other frame keeps
// today's `primary` message with no readOnly key, and a non-canvas mount never
// carries it.
function surfaceMessage(accepts: string[], canvasMount: boolean) {
  const source = {} as Window; const port = new Port();
  const channel = new ScreenChannel(source, drawerReceipt, drawerPush, () => {}, () => {}, () => {}, undefined, drawerHost);
  channel.surfaceRole = "primary";
  channel.canvasReadOnly = canvasMount;
  channel.surface("primary", false);
  channel.receive({ source, origin: "null", data: init, ports: [port as unknown as MessagePort] });
  port.receive({ v: 1, op: "ready", accepts });
  return port.sent.find(m => (m as { op?: string }).op === "surface") as Record<string, unknown> | undefined;
}
const canvasAccepts = ["screen.v2", "screen-actions.v1", "screen-surfaces.v1", "screen-canvas.v1"];
check(JSON.stringify(surfaceMessage(canvasAccepts, true)) === JSON.stringify({ v: 1, op: "surface", role: "canvas", modal: false, readOnly: true }),
  "a canvas mount tells a screen-canvas.v1 frame role canvas and readOnly");
check(JSON.stringify(surfaceMessage(canvasAccepts, false)) === JSON.stringify({ v: 1, op: "surface", role: "primary", modal: false }),
  "a full-page mount tells a screen-canvas.v1 frame primary with no readOnly");
check(JSON.stringify(surfaceMessage(["screen.v2", "screen-actions.v1", "screen-surfaces.v1"], true)) === JSON.stringify({ v: 1, op: "surface", role: "primary", modal: false }),
  "a frame without screen-canvas.v1 still gets exactly primary in the canvas");
check(surfaceMessage(["screen.v2", "screen-actions.v1", "screen-canvas.v1"], true) === undefined,
  "screen-canvas.v1 without screen-surfaces.v1 gets no surface message");

// CAD-2268: generic screen-locale.v1 and {v:2, op:"leave", unsaved} work on
// any screen.v2 mount; legacy CRM tokens and non-v2 mounts are refused.
check(SCREEN_LOCALE_V1 === "screen-locale.v1", "generic locale token exported");
check(!parseChild({ v: 1, op: "ready", accepts: ["screen.v2", "crm-locale.v1"] }), "legacy crm-locale.v1 token is refused");
check(parseChild({ v: 1, op: "ready", accepts: ["screen.v2", "screen-actions.v1", "screen-media.v1", "screen-surfaces.v1", "screen-locale.v1"] }),
  "up to five ready capabilities parse");
check(parseChild({ v: 1, op: "ready", accepts: ["screen.v2", "screen-records.v1", "screen-locale.v1", "screen-route-params.v1", "screen-whatsapp-compose.v1", "screen-whatsapp-reply-availability.v1", "screen-whatsapp-reply-layout.v2", "screen-whatsapp-media.v1", "screen-whatsapp-pdf-preview.v1", "screen-whatsapp-ux.v1"] }),
  "up to ten WABA ready capabilities parse within 16 cap");
check(!parseChild({ v: 1, op: "ready", accepts: ["publish-intents.v1", "screen.v2", "screen-actions.v1", "screen-media.v1", "screen-surfaces.v1", "screen-locale.v1", "screen-audio.v1", "screen-route-params.v1", "screen-whatsapp-media.v1", "screen-whatsapp-pdf-preview.v1", "screen-whatsapp-compose.v1", "screen-whatsapp-reply-availability.v1", "screen-whatsapp-reply-layout.v2", "screen-whatsapp-ux.v1", "screen-records.v1", "screen-presentation.v1", "screen-canvas.v1"] }),
  "more than sixteen ready capabilities refused");
check(parseChild({ v: 2, op: "leave", unsaved: true })?.op === "leave", "v2 leave boolean parses");
check(!parseChild({ v: 1, op: "leave", unsaved: true }), "v1 leave refused");
check(!parseChild({ v: 2, op: "leave", unsaved: "yes" }), "non-boolean leave refused");
check(!parseChild({ v: 2, op: "leave", unsaved: true, extra: 1 }), "extra leave field refused");

const unsavedEvents: boolean[] = [];
const genericLocaleSource = {} as Window;
const genericLocalePort = new Port();
const genericLocaleChannel = new ScreenChannel(
  genericLocaleSource,
  toolReceipt,
  { ...actingPush, presentation_locale: "zh-TW" },
  () => {},
  () => {},
  () => {},
  undefined,
  toolHost,
  undefined,
  flag => unsavedEvents.push(flag),
);
genericLocaleChannel.receive({ source: genericLocaleSource, origin: "null", data: init, ports: [genericLocalePort as unknown as MessagePort] });
genericLocalePort.receive({ v: 1, op: "ready", accepts: ["screen.v2", "screen-actions.v1", "screen-locale.v1"] });
check(!genericLocalePort.closed && (genericLocalePort.sent[0] as ScreenPush).presentation_locale === "zh-TW",
  "non-records screen.v2 mount opting into screen-locale.v1 receives presentation_locale");
genericLocalePort.receive({ v: 1, op: "state", data: JSON.stringify({ contract: "crm-leave.v1", unsaved: true }) });
check(unsavedEvents.length === 0, "opaque state never toggles leave guard");
genericLocalePort.receive({ v: 2, op: "leave", unsaved: true });
genericLocalePort.receive({ v: 2, op: "leave", unsaved: false });
check(JSON.stringify(unsavedEvents) === "[true,false]", "v2 leave toggles unsaved warning on any screen.v2 mount");
genericLocalePort.receive({ v: 2, op: "call", id: "forged-locale", verb: "read.run", args: { presentation_locale: "en" } });
check(genericLocalePort.closed, "frame cannot smuggle presentation_locale in call args");

const noLocaleOptIn = actingMountWith(toolReceipt, { ...actingPush, presentation_locale: "zh-TW" }, ["screen.v2", "screen-actions.v1"]);
check(!("presentation_locale" in (noLocaleOptIn.sent[0] as ScreenPush)), "presentation_locale is stripped without screen-locale.v1 opt-in");

const v1LocaleSource = {} as Window;
const v1LocalePort = new Port();
const v1LocaleChannel = new ScreenChannel(v1LocaleSource, receipt, push, () => {}, () => {}, () => {});
v1LocaleChannel.receive({ source: v1LocaleSource, origin: "null", data: init, ports: [v1LocalePort as unknown as MessagePort] });
v1LocalePort.receive({ v: 1, op: "ready", accepts: ["screen-locale.v1"] });
check(v1LocalePort.closed, "screen-locale.v1 without screen.v2 closes the mount");

const v1Leave = mount();
v1Leave.channel.receive(v1Leave.event);
v1Leave.port.receive({ v: 1, op: "ready" });
v1Leave.port.receive({ v: 2, op: "leave", unsaved: true });
check(v1Leave.port.closed, "v1 mount closes on v2 leave op");

// CAD-2272: generic screen-audio.v1 capability and {v:2, op:"audio", id, mode}.
check(SCREEN_AUDIO_V1 === "screen-audio.v1", "generic audio token exported");
check(parseChild({ v: 2, op: "audio", id: "aud-1", mode: "record" })?.op === "audio", "audio record request parses");
check(parseChild({ v: 2, op: "audio", id: "aud-2", mode: "upload" })?.op === "audio", "audio upload request parses");
check(!parseChild({ v: 1, op: "audio", id: "aud-1", mode: "record" }), "v1 audio request refused");
check(!parseChild({ v: 2, op: "audio", id: "aud-1", mode: "stream" }), "unknown audio mode refused");
check(!parseChild({ v: 2, op: "audio", id: "aud-1", mode: "record", audio_base64: "AAAA" }), "forged audio payload field refused");
check(!parseChild({ v: 2, op: "audio", id: "bad id", mode: "record" }), "malformed audio id refused");
check(
  parseScreenAudioCapture({
    transcript: "Action items agreed.",
    duration_seconds: 95,
    held_at: "2026-11-13T03:00:00.000Z",
    source: "recording",
  })?.duration_seconds === 95,
  "valid ScreenAudioCapture parses",
);
check(
  !parseScreenAudioCapture({
    transcript: "Action items agreed.",
    duration_seconds: 95,
    held_at: "2026-11-13T03:00:00.000Z",
    source: "recording",
    action_token: "leaked",
  }),
  "extra ScreenAudioCapture field refused",
);

// Forged incoming audio_capture is stripped unless all gates hold.
const noAudioOptIn = actingMountWith(toolReceipt, { ...actingPush, audio_capture: 1 }, ["screen.v2", "screen-actions.v1"]);
check(!("audio_capture" in (noAudioOptIn.sent[0] as ScreenPush)), "audio_capture stripped without screen-audio.v1 opt-in");
const noAudioHost = actingMountWith(toolReceipt, { ...actingPush, audio_capture: 1 }, ["screen.v2", "screen-actions.v1", "screen-audio.v1"]);
check(!("audio_capture" in (noAudioHost.sent[0] as ScreenPush)), "audio_capture stripped without host captureAudio handler");

// Sending op:"audio" without screen-audio.v1 opt-in closes the mount.
noAudioOptIn.receive({ v: 2, op: "audio", id: "forged-aud", mode: "record" });
check(noAudioOptIn.closed, "audio op without screen-audio.v1 opt-in closes mount");

// Reply layout is presentation-only and follows the current compose nomination.
function replyLayoutMount(options: { layout?: boolean; drawer?: boolean; overlay?: boolean } = {}) {
  const source = {} as Window;
  const port = new Port();
  const nominations: (number | null)[] = [];
  const layouts: ([number, number] | null)[] = [];
  const appliedInsets: number[] = [];
  let failed = 0;
  const wabaReceipt = {
    ...receipt, tag: "waba", action_token: "d".repeat(64), tools: [],
    host_contract: "screen-records.v1" as const,
    operations: ["whatsapp.conversations.show", "whatsapp.reply.prepare", "whatsapp.reply.send", "whatsapp.reply.status"],
  };
  const wabaPush: ScreenPush = {
    ...actingPush, v: 2, tag: "waba",
    installation: { ...actingPush.installation, name: "waba" },
  };
  const providers: (string | undefined)[] = [];
  const actions = {
    ...toolHost!,
    onWhatsAppCompose: (_conversationId: string | null, nomination: number | null, provider?: string) => {
      nominations.push(nomination);
      providers.push(provider);
    },
    onWhatsAppReplyLayout: (bounds: [number, number] | null) => layouts.push(bounds),
    onWhatsAppReplyInsetApplied: (px: number) => appliedInsets.push(px),
  };
  const channel = new ScreenChannel(source, wabaReceipt, wabaPush, () => {}, () => ++failed, () => {}, undefined, actions);
  if (options.drawer) channel.surfaceRole = "drawer";
  channel.receive({ source, origin: "null", data: { ...init, tag: "waba" }, ports: [port as unknown as MessagePort] });
  port.receive({ v: 1, op: "ready", accepts: [
    "screen.v2", "screen-records.v1", "screen-whatsapp-compose.v1", "screen-whatsapp-reply-availability.v1",
    ...(options.layout === false ? [] : [options.overlay ? "screen-whatsapp-reply-layout.v2" : "screen-whatsapp-reply-layout.v1"]),
  ] });
  return { channel, port, nominations, providers, layouts, appliedInsets, failed: () => failed };
}
const layout = replyLayoutMount();
const layoutMessage = (nomination: number, bounds: unknown) => ({ v: 2, op: "whatsapp-reply-layout", nomination, bounds });
check(!layout.port.closed, "admitted primary WABA negotiates reply layout");
layout.port.receive(layoutMessage(1, [1000, 9000]));
check(layout.layouts.length === 0 && !layout.port.closed, "layout before a nomination is ignored");
layout.port.receive({ v: 2, op: "whatsapp-compose", conversation_id: "15550001111@s.whatsapp.net" });
check(JSON.stringify(layout.nominations) === "[1]", "compose nominates the selected conversation");
layout.port.receive(layoutMessage(1, [1000, 9000]));
check(JSON.stringify(layout.layouts) === "[[1000,9000]]", "current nomination supplies viewport bounds");
layout.port.receive({ v: 2, op: "whatsapp-compose", conversation_id: "15550002222@s.whatsapp.net" });
layout.port.receive(layoutMessage(1, [0, 10000]));
check(JSON.stringify(layout.layouts) === "[[1000,9000]]" && !layout.port.closed, "stale nomination cannot change layout");
layout.port.receive(layoutMessage(2, null));
check(JSON.stringify(layout.layouts) === "[[1000,9000],null]", "current nomination can explicitly replace the message pane");
layout.port.receive({ v: 2, op: "whatsapp-compose", conversation_id: null });
layout.port.receive(layoutMessage(3, [0, 10000]));
layout.port.receive(layoutMessage(2, [0, 10000]));
check(JSON.stringify(layout.nominations) === "[1,2,3]" && JSON.stringify(layout.layouts) === "[[1000,9000],null]" && !layout.port.closed,
  "clear increments the nomination and neither cleared nor stale geometry changes layout");
for (const invalid of [
  layoutMessage(1, [9000, 1000]), layoutMessage(1, [5000, 5000]),
  layoutMessage(1, [-1, 10000]), layoutMessage(1, [0, 10001]),
  layoutMessage(1, [0.5, 10000]), layoutMessage(1, [0, 10000, 10000]),
  { ...layoutMessage(1, [0, 10000]), extra: true },
]) {
  const bad = replyLayoutMount();
  bad.port.receive({ v: 2, op: "whatsapp-compose", conversation_id: "15550001111@s.whatsapp.net" });
  bad.port.receive(invalid);
  check(bad.port.closed && bad.failed() === 1 && bad.layouts.length === 0, `malformed reply layout closes: ${JSON.stringify(invalid)}`);
}
const noLayoutOptIn = replyLayoutMount({ layout: false });
noLayoutOptIn.port.receive({ v: 2, op: "whatsapp-compose", conversation_id: "15550001111@s.whatsapp.net" });
noLayoutOptIn.port.receive(layoutMessage(1, [0, 10000]));
check(noLayoutOptIn.port.closed && noLayoutOptIn.layouts.length === 0, "unnegotiated reply layout closes without changing layout");
const drawerLayout = replyLayoutMount({ drawer: true });
drawerLayout.port.receive(layoutMessage(1, [0, 10000]));
check(drawerLayout.port.closed && drawerLayout.layouts.length === 0, "drawer cannot negotiate or change reply layout");

// CAD-2542: the overlay inset flows to the current v2 primary compose frame,
// which acknowledges only the latest inset it has applied.
const overlay = replyLayoutMount({ overlay: true });
const insetMessages = (port: Port) => port.sent.filter(message =>
  message !== null && typeof message === "object" && "op" in message && message.op === "whatsapp-reply-inset");
check(!overlay.port.closed, "primary WABA negotiates reply layout v2");
overlay.channel.whatsappReplyInset(1, 80);
check(insetMessages(overlay.port).length === 0, "inset before a selection is ignored");
overlay.port.receive({ v: 2, op: "whatsapp-compose", conversation_id: "15550001111@s.whatsapp.net" });
overlay.port.receive(layoutMessage(1, [1000, 9000]));
check(JSON.stringify(overlay.layouts) === "[[1000,9000]]", "v2 still delivers current child layout bounds");
overlay.channel.whatsappReplyInset(1, 80);
overlay.channel.whatsappReplyInset(1, 80);
overlay.channel.whatsappReplyInset(1, 0);
overlay.channel.whatsappReplyInset(1, 512);
check(JSON.stringify(insetMessages(overlay.port).map(message => {
  const inset = message as { nomination: number; px: number; seq: number };
  return [inset.nomination, inset.px, inset.seq];
})) === JSON.stringify([[1, 80, 1], [1, 0, 2], [1, 512, 3]]),
  "v2 sends only changed valid insets with increasing sequence numbers");
for (const px of [-1, 513, 1.5, NaN, Infinity]) overlay.channel.whatsappReplyInset(1, px);
overlay.channel.whatsappReplyInset(2, 42);
check(insetMessages(overlay.port).length === 3, "invalid insets and wrong nominations are ignored");
overlay.port.receive({ v: 2, op: "whatsapp-compose", conversation_id: "15550002222@s.whatsapp.net" });
overlay.channel.whatsappReplyInset(1, 42);
check(insetMessages(overlay.port).length === 3, "stale selection receives no inset");
overlay.channel.whatsappReplyInset(2, 80);
const replacementInset = insetMessages(overlay.port)[3] as { nomination: number; px: number; seq: number };
check(replacementInset.nomination === 2 && replacementInset.px === 80 && replacementInset.seq === 1,
  "current replacement selection receives an inset with a reset sequence");
overlay.port.receive({ v: 2, op: "whatsapp-compose", conversation_id: "conv_official_1", provider: "official" });
check(overlay.providers[overlay.providers.length - 1] === "official" && overlay.nominations[overlay.nominations.length - 1] === 3 && !overlay.port.closed,
  "official whatsapp-compose provider is forwarded cleanly");
overlay.port.receive({ v: 2, op: "whatsapp-compose", conversation_id: null });
overlay.channel.whatsappReplyInset(2, 42);
overlay.channel.whatsappReplyInset(3, 42);
check(insetMessages(overlay.port).length === 4, "cleared selection and previous selection receive no inset");

const v1Inset = replyLayoutMount();
v1Inset.port.receive({ v: 2, op: "whatsapp-compose", conversation_id: "15550001111@s.whatsapp.net" });
v1Inset.channel.whatsappReplyInset(1, 80);
check(insetMessages(v1Inset.port).length === 0, "v1 layout client never receives overlay insets");
const drawerInset = replyLayoutMount({ overlay: true, drawer: true });
drawerInset.port.receive({ v: 2, op: "whatsapp-compose", conversation_id: "15550001111@s.whatsapp.net" });
drawerInset.channel.whatsappReplyInset(1, 80);
check(insetMessages(drawerInset.port).length === 0, "drawer never receives overlay insets");
const retiredInset = replyLayoutMount({ overlay: true });
retiredInset.port.receive({ v: 2, op: "whatsapp-compose", conversation_id: "15550001111@s.whatsapp.net" });
retiredInset.channel.update({ ...push, context_id: "other" });
retiredInset.channel.whatsappReplyInset(1, 80);
check(retiredInset.port.closed && insetMessages(retiredInset.port).length === 0, "retired frame never receives an inset");
const forgedInset = replyLayoutMount({ overlay: true });
forgedInset.port.receive({ v: 2, op: "whatsapp-compose", conversation_id: "15550001111@s.whatsapp.net" });
check(!parseChild({ v: 2, op: "whatsapp-reply-inset", nomination: 1, px: 80 }), "child inset op is not a valid child message");
forgedInset.port.receive({ v: 2, op: "whatsapp-reply-inset", nomination: 1, px: 80 });
check(forgedInset.port.closed && forgedInset.failed() === 1 && forgedInset.layouts.length === 0 && insetMessages(forgedInset.port).length === 0,
  "child cannot send or route a board-only inset");

const insetReady = (nomination: number, px: number, seq = 1) => ({ v: 2, op: "whatsapp-reply-inset-ready", nomination, px, seq });
const acknowledged = replyLayoutMount({ overlay: true });
acknowledged.port.receive(insetReady(1, 80));
check(!acknowledged.port.closed && acknowledged.appliedInsets.length === 0, "ack before selection and host inset is ignored");
acknowledged.port.receive({ v: 2, op: "whatsapp-compose", conversation_id: "15550001111@s.whatsapp.net" });
acknowledged.port.receive(insetReady(1, 80));
check(acknowledged.appliedInsets.length === 0, "ack before host inset is ignored");
acknowledged.channel.whatsappReplyInset(1, 80);
acknowledged.port.receive(insetReady(1, 81, 1));
check(!acknowledged.port.closed && acknowledged.appliedInsets.length === 0, "wrong current inset does not stage an acknowledgement");
acknowledged.channel.whatsappReplyInset(1, 81);
check(acknowledged.appliedInsets.length === 0, "sending a previously acknowledged wrong value does not apply it");
acknowledged.port.receive(insetReady(1, 81, 2));
acknowledged.port.receive(insetReady(1, 81, 2));
check(JSON.stringify(acknowledged.appliedInsets) === "[81]", "matching latest inset is applied once, including after a previously wrong ack");
acknowledged.channel.whatsappReplyInset(1, 0);
acknowledged.port.receive(insetReady(1, 0, 3));
acknowledged.channel.whatsappReplyInset(1, 512);
acknowledged.port.receive(insetReady(1, 512, 4));
check(JSON.stringify(acknowledged.appliedInsets) === "[81,0,512]", "zero and maximum insets can be acknowledged");
acknowledged.port.receive({ v: 2, op: "whatsapp-compose", conversation_id: "15550002222@s.whatsapp.net" });
acknowledged.channel.whatsappReplyInset(2, 80);
acknowledged.port.receive(insetReady(1, 80));
check(!acknowledged.port.closed && JSON.stringify(acknowledged.appliedInsets) === "[81,0,512]", "stale nomination does not stage an acknowledgement");
acknowledged.port.receive(insetReady(2, 80));
check(JSON.stringify(acknowledged.appliedInsets) === "[81,0,512,80]", "current nomination can acknowledge the same value after a stale ack");
acknowledged.port.receive({ v: 2, op: "whatsapp-compose", conversation_id: null });
acknowledged.port.receive(insetReady(2, 80));
acknowledged.port.receive(insetReady(3, 80));
check(!acknowledged.port.closed && JSON.stringify(acknowledged.appliedInsets) === "[81,0,512,80]", "cleared selection cannot apply an inset");

const repeatedHeight = replyLayoutMount({ overlay: true });
repeatedHeight.port.receive({ v: 2, op: "whatsapp-compose", conversation_id: "15550001111@s.whatsapp.net" });
repeatedHeight.channel.whatsappReplyInset(1, 225);
repeatedHeight.port.receive(insetReady(1, 225, 1));
repeatedHeight.channel.whatsappReplyInset(1, 141);
repeatedHeight.port.receive(insetReady(1, 141, 2));
repeatedHeight.channel.whatsappReplyInset(1, 225);
repeatedHeight.port.receive(insetReady(1, 225, 1));
check(!repeatedHeight.port.closed && JSON.stringify(repeatedHeight.appliedInsets) === "[225,141]",
  "a stale sequence cannot acknowledge a repeated height after a shrink");
repeatedHeight.port.receive(insetReady(1, 225, 3));
check(JSON.stringify(repeatedHeight.appliedInsets) === "[225,141,225]",
  "the current sequence acknowledges the repeated height");

for (const invalid of [
  { ...insetReady(1, 80), extra: true },
  { v: 2, op: "whatsapp-reply-inset-ready", nomination: 1 },
  { v: 2, op: "whatsapp-reply-inset-ready", px: 80 },
  { v: 2, op: "whatsapp-reply-inset-ready", nomination: 1, px: 80 },
  { ...insetReady(1, 80), v: 1 },
  ...[-1, 513, 1.5, NaN, Infinity, Number.MAX_SAFE_INTEGER + 1, "80", null].map(px => ({ ...insetReady(1, 80), px })),
  ...[-1, 1.5, NaN, Infinity, Number.MAX_SAFE_INTEGER + 1, "1", null].map(nomination => ({ ...insetReady(1, 80), nomination })),
  ...[0, -1, 1.5, NaN, Infinity, Number.MAX_SAFE_INTEGER + 1, "1", null].map(seq => ({ ...insetReady(1, 80), seq })),
]) {
  const bad = replyLayoutMount({ overlay: true });
  bad.port.receive({ v: 2, op: "whatsapp-compose", conversation_id: "15550001111@s.whatsapp.net" });
  bad.channel.whatsappReplyInset(1, 80);
  check(!parseChild(invalid), `malformed inset ack does not parse: ${JSON.stringify(invalid)}`);
  bad.port.receive(invalid);
  check(bad.port.closed && bad.failed() === 1 && bad.appliedInsets.length === 0, `malformed inset ack closes: ${JSON.stringify(invalid)}`);
}
const v1InsetReady = replyLayoutMount();
v1InsetReady.port.receive({ v: 2, op: "whatsapp-compose", conversation_id: "15550001111@s.whatsapp.net" });
v1InsetReady.port.receive(insetReady(1, 80));
check(v1InsetReady.port.closed && v1InsetReady.failed() === 1 && v1InsetReady.appliedInsets.length === 0,
  "v1 reply layout closes on an unsupported inset acknowledgement");

void (async () => {
  let activeSignals: AbortSignal[] = [];
  let releaseFirst: ((res: { ok: true; data: unknown }) => void) | null = null;
  const audioHost = {
    ...toolHost,
    captureAudio: (_mode: "record" | "upload", opts: { actionToken: string; signal: AbortSignal }) => {
      check(opts.actionToken === tokenA, "captureAudio receives host-held actionToken");
      activeSignals.push(opts.signal);
      return new Promise<{ ok: true; data: unknown }>(resolve => {
        releaseFirst = resolve;
      });
    },
  } as unknown as ConstructorParameters<typeof ScreenChannel>[7];

  const noTokenAudioSource = {} as Window;
  const noTokenAudioPort = new Port();
  const noTokenAudioChannel = new ScreenChannel(
    noTokenAudioSource,
    receipt,
    actingPush,
    () => {},
    () => {},
    () => {},
    undefined,
    audioHost,
  );
  noTokenAudioChannel.receive({ source: noTokenAudioSource, origin: "null", data: init, ports: [noTokenAudioPort as unknown as MessagePort] });
  noTokenAudioPort.receive({ v: 1, op: "ready", accepts: ["screen.v2", "screen-audio.v1"] });
  check(!("audio_capture" in (noTokenAudioPort.sent[0] as ScreenPush)), "audio_capture omitted without receipt action_token");

  const audioSource = {} as Window;
  const audioPort = new Port();
  const audioChannel = new ScreenChannel(
    audioSource,
    toolReceipt,
    actingPush,
    () => {},
    () => {},
    () => {},
    undefined,
    audioHost,
  );
  audioChannel.receive({ source: audioSource, origin: "null", data: init, ports: [audioPort as unknown as MessagePort] });
  audioPort.receive({ v: 1, op: "ready", accepts: ["screen.v2", "screen-audio.v1"] });
  check((audioPort.sent[0] as ScreenPush).audio_capture === 1, "audio_capture projected when opted in with action_token and host");

  audioPort.receive({ v: 2, op: "audio", id: "aud-1", mode: "record" });
  audioPort.receive({ v: 2, op: "audio", id: "aud-2", mode: "upload" });
  const conflictReply = audioPort.sent.find(m => (m as { id?: string }).id === "aud-2") as { ok?: boolean; refusal?: { code?: string } } | undefined;
  check(conflictReply?.ok === false && conflictReply.refusal?.code === "conflict" && !audioPort.closed,
    "concurrent audio capture refuses in-place with conflict");

  releaseFirst!({
    ok: true,
    data: {
      transcript: "Captured transcript",
      duration_seconds: 12,
      held_at: "2026-11-13T03:00:00.000Z",
      source: "recording",
    },
  });
  await Promise.resolve();
  await Promise.resolve();
  const okReply = audioPort.sent.find(m => (m as { id?: string }).id === "aud-1") as { ok?: boolean; data?: { transcript?: string } } | undefined;
  check(okReply?.ok === true && okReply.data?.transcript === "Captured transcript", "audio-reply delivers validated transcript");

  // Channel close aborts an in-flight captureAudio signal.
  activeSignals = [];
  audioPort.receive({ v: 2, op: "audio", id: "aud-3", mode: "upload" });
  check(activeSignals.length === 1 && !activeSignals[0]!.aborted, "in-flight signal starts active");
  audioChannel.close();
  check(activeSignals[0]!.aborted, "closing channel aborts in-flight captureAudio signal");

  // CAD-2281: screen-audio.v2 headless inline audio session negotiation & fencing.
  check(SCREEN_AUDIO_V2 === "screen-audio.v2", "screen-audio.v2 token exported");
  check(parseChild({ v: 2, op: "audio-session", id: "as-1", action: "start", language: "zh" })?.op === "audio-session",
    "audio-session start parses");
  check(parseChild({ v: 2, op: "audio-session", id: "as-2", action: "stop" })?.op === "audio-session",
    "audio-session stop parses");
  check(
    parseChild({
      v: 2,
      op: "audio-session",
      id: "as-3",
      action: "upload",
      bytes: new Uint8Array([1, 2, 3]).buffer,
      mime_type: "audio/wav",
      file_name: "clip.wav",
      last_modified: 1_763_000_000_000,
    })?.op === "audio-session",
    "audio-session upload with ArrayBuffer parses",
  );
  check(!parseChild({ v: 2, op: "audio-session", id: "as-bad", action: "upload", bytes: new Uint8Array([1]), mime_type: "audio/wav" }),
    "audio-session upload rejects non-ArrayBuffer typed array");
  const vmMod = await (Function('return import("node:vm")')() as Promise<{ runInNewContext(code: string): unknown }>);
  const crossRealmBuffer = vmMod.runInNewContext("new ArrayBuffer(16)");
  check(
    parseChild({
      v: 2,
      op: "audio-session",
      id: "as-cross-realm",
      action: "upload",
      bytes: crossRealmBuffer,
      mime_type: "audio/wav",
    })?.op === "audio-session",
    "audio-session upload accepts genuine cross-realm ArrayBuffer",
  );
  const spoofedBuffer = Object.create(ArrayBuffer.prototype);
  Object.defineProperty(spoofedBuffer, "byteLength", { value: 16 });
  Object.defineProperty(spoofedBuffer, Symbol.toStringTag, { value: "ArrayBuffer" });
  check(!parseChild({ v: 2, op: "audio-session", id: "as-spoof", action: "upload", bytes: spoofedBuffer, mime_type: "audio/wav" }),
    "audio-session upload rejects Symbol.toStringTag spoof without [[ArrayBufferData]]");
  check(!parseChild({ v: 2, op: "audio-session", id: "as-nan", action: "upload", bytes: { [Symbol.toStringTag]: "ArrayBuffer", byteLength: Number.NaN }, mime_type: "audio/wav" }),
    "audio-session upload rejects NaN byteLength spoof");
  check(!parseChild({ v: 2, op: "audio-session", id: "as-huge", action: "upload", bytes: new ArrayBuffer(AUDIO_UPLOAD_BYTES_MAX + 1), mime_type: "audio/wav" }),
    "audio-session upload rejects genuine ArrayBuffer over 50 MiB");
  check(!parseChild({ v: 2, op: "audio-session", id: "as-extra", action: "start", action_token: "forged" }),
    "audio-session start rejects extra authority fields");

  const validSessionSnap: ScreenAudioSessionSnapshot = {
    session_id: "sess_v2",
    mode: "record",
    phase: "recording",
    held_at: "2026-11-13T05:00:00.000Z",
    elapsed_seconds: 8,
    level: 50,
    peak: 75,
    segments_total: 1,
    segments_done: 1,
    segments_in_flight: 0,
    segments_failed: 0,
    no_speech_segments: 0,
    transcript: "Hello team",
    error: null,
  };
  check(parseScreenAudioSessionSnapshot(validSessionSnap)?.session_id === "sess_v2", "valid session snapshot parses");
  check(!parseScreenAudioSessionSnapshot({ ...validSessionSnap, level: 101 }), "out-of-range level rejected");
  check(
    !parseScreenAudioSessionSnapshot({
      ...validSessionSnap,
      error: { code: "BAD-CODE", text: "Invalid code" },
    }),
    "non-canonical error.code rejected by parseScreenAudioSessionSnapshot",
  );

  // Combining screen-audio.v1 and screen-audio.v2 in ready.accepts closes the mount.
  const combinedSource = {} as Window;
  const combinedPort = new Port();
  const combinedChannel = new ScreenChannel(combinedSource, toolReceipt, actingPush, () => {}, () => {}, () => {}, undefined, audioHost);
  combinedChannel.receive({ source: combinedSource, origin: "null", data: init, ports: [combinedPort as unknown as MessagePort] });
  combinedPort.receive({ v: 1, op: "ready", accepts: ["screen.v2", "screen-audio.v1", "screen-audio.v2"] });
  check(combinedPort.closed, "combining screen-audio.v1 and screen-audio.v2 closes mount");

  // Unopted or v1-audio-only frame sending op:"audio-session" closes immediately.
  const v1OnlySource = {} as Window;
  const v1OnlyPort = new Port();
  const v1OnlyChannel = new ScreenChannel(v1OnlySource, toolReceipt, actingPush, () => {}, () => {}, () => {}, undefined, audioHost);
  v1OnlyChannel.receive({ source: v1OnlySource, origin: "null", data: init, ports: [v1OnlyPort as unknown as MessagePort] });
  v1OnlyPort.receive({ v: 1, op: "ready", accepts: ["screen.v2", "screen-audio.v1"] });
  v1OnlyChannel.sendAudioSessionEvent(validSessionSnap);
  check(!v1OnlyPort.sent.some(m => (m as { op?: string }).op === "audio-session-event"),
    "audio-session-event is never pushed to screen-audio.v1 mounts");
  v1OnlyPort.receive({ v: 2, op: "audio-session", id: "forged-v2", action: "start" });
  check(v1OnlyPort.closed, "op:audio-session closes a frame that did not negotiate screen-audio.v2");

  let disposedCount = 0;
  const sessionSignals: AbortSignal[] = [];
  let releaseSessionStart: ((res: { ok: true; data: unknown }) => void) | null = null;
  const v2Host = {
    ...toolHost,
    audioSession: (_req: AudioSessionRequest, opts: { actionToken: string; signal: AbortSignal }) => {
      check(opts.actionToken === tokenA, "audioSession receives host-held actionToken");
      sessionSignals.push(opts.signal);
      return new Promise<{ ok: true; data: unknown }>(resolve => {
        releaseSessionStart = resolve;
      });
    },
    disposeAudioSession: () => { disposedCount += 1; },
  } as unknown as ConstructorParameters<typeof ScreenChannel>[7];

  const v2Source = {} as Window;
  const v2Port = new Port();
  const v2Channel = new ScreenChannel(v2Source, toolReceipt, actingPush, () => {}, () => {}, () => {}, undefined, v2Host);
  v2Channel.receive({ source: v2Source, origin: "null", data: init, ports: [v2Port as unknown as MessagePort] });
  v2Port.receive({ v: 1, op: "ready", accepts: ["screen.v2", "screen-audio.v2"] });
  check((v2Port.sent[0] as ScreenPush).audio_capture === 1, "screen-audio.v2 projects audio_capture: 1");

  v2Channel.sendAudioSessionEvent(validSessionSnap);
  const pushedEvt = v2Port.sent.find(m => (m as { op?: string }).op === "audio-session-event") as { state?: ScreenAudioSessionSnapshot } | undefined;
  check(pushedEvt?.state?.transcript === "Hello team", "sendAudioSessionEvent forwards validated snapshot");

  v2Port.receive({ v: 2, op: "audio-session", id: "as-run-1", action: "start" });
  releaseSessionStart!({ ok: true, data: validSessionSnap });
  await Promise.resolve();
  await Promise.resolve();
  const v2Reply = v2Port.sent.find(m => (m as { id?: string }).id === "as-run-1") as { op?: string; ok?: boolean } | undefined;
  check(v2Reply?.op === "audio-session-reply" && v2Reply.ok === true, "audio-session-reply delivers validated snapshot");

  v2Port.receive({ v: 2, op: "audio-session", id: "as-run-2", action: "stop" });
  check(sessionSignals.length === 2 && !sessionSignals[1]!.aborted, "in-flight audioSession signal starts active");
  v2Channel.close();
  check(sessionSignals[1]!.aborted && disposedCount === 1, "closing channel aborts in-flight audioSession and calls disposeAudioSession");

  // Malformed refusal from audioSession dispatcher is sanitized to canonical CODE instead of crashing child bridge.
  const badRefusalHost = {
    ...toolHost,
    audioSession: async () => ({ ok: false as const, refusal: { code: "BAD-UPSTREAM", text: "Upstream error" } }),
  } as unknown as ConstructorParameters<typeof ScreenChannel>[7];
  const sanitizeSource = {} as Window;
  const sanitizePort = new Port();
  const sanitizeChannel = new ScreenChannel(sanitizeSource, toolReceipt, actingPush, () => {}, () => {}, () => {}, undefined, badRefusalHost);
  sanitizeChannel.receive({ source: sanitizeSource, origin: "null", data: init, ports: [sanitizePort as unknown as MessagePort] });
  sanitizePort.receive({ v: 1, op: "ready", accepts: ["screen.v2", "screen-audio.v2"] });
  sanitizePort.receive({ v: 2, op: "audio-session", id: "as-bad-ref", action: "start" });
  await Promise.resolve();
  await Promise.resolve();
  const sanitizedReply = sanitizePort.sent.find(m => (m as { id?: string }).id === "as-bad-ref") as { ok?: boolean; refusal?: { code?: string; text?: string } } | undefined;
  check(sanitizedReply?.ok === false && sanitizedReply.refusal?.code === "failed" && !sanitizePort.closed,
    "malformed host audioSession refusal is sanitized to canonical code");

  console.log("screen lifecycle adversarial checks pass");
})();

// CAD-2555: route params reach only a frame that opted into screen-route-params.v1,
// and only such a frame may send them back on screen.route.patch.
function routeMount(accepts: string[]) {
  const source = {} as Window; const port = new Port();
  const calls: { verb: string; args: unknown }[] = [];
  const host = { ...toolHost!, call: async (verb: string, args: unknown) => { calls.push({ verb, args }); return { ok: true }; } } as unknown as ConstructorParameters<typeof ScreenChannel>[7];
  const routeReceipt = { ...receipt, action_token: "d".repeat(64), tools: [], host_contract: "screen-records.v1" as const, operations: ["screen.route.patch"] };
  const routePush: ScreenPush = { ...actingPush, v: 2, route: { section: "reports", view: "list", record_id: "pnl", segment_id: null, params: { from: "2026-07-01", to: "2026-09-30" } } };
  const channel = new ScreenChannel(source, routeReceipt, routePush, () => {}, () => {}, () => {}, undefined, host);
  channel.receive({ source, origin: "null", data: init, ports: [port as unknown as MessagePort] });
  port.receive({ v: 1, op: "ready", accepts });
  return { port, calls };
}
const patchCall = (id: string, args: Record<string, unknown>) => ({ v: 2, op: "call", id, verb: "screen.route.patch", args });
const capableRoute = routeMount(["screen.v2", "screen-records.v1", "screen-route-params.v1"]);
check(JSON.stringify((capableRoute.port.sent[0] as ScreenPush).route) === JSON.stringify({ section: "reports", view: "list", record_id: "pnl", segment_id: null, params: { from: "2026-07-01", to: "2026-09-30" } }),
  "a screen-route-params.v1 frame is pushed the route with its params");
capableRoute.port.receive(patchCall("p1", { params: { from: "2026-10-01" } }));
check(!capableRoute.port.closed && capableRoute.calls.length === 1, "a capable frame may patch params");
const oldRoute = routeMount(["screen.v2", "screen-records.v1"]);
check(JSON.stringify((oldRoute.port.sent[0] as ScreenPush).route) === JSON.stringify({ section: "reports", view: "list", record_id: "pnl", segment_id: null }),
  "a frame without it is pushed the route exactly as before");
oldRoute.port.receive(patchCall("p2", { section: "reports" }));
check(!oldRoute.port.closed && oldRoute.calls.length === 1, "an old frame still patches its route");
oldRoute.port.receive(patchCall("p3", { params: { from: "2026-10-01" } }));
check(oldRoute.port.closed && oldRoute.calls.length === 1, "an old frame may not send params");
check(parseChild({ v: 1, op: "ready", accepts: ["screen.v2", "screen-records.v1", "screen-route-params.v1"] }), "the capability parses at ready");
const nonRecords = mount(); nonRecords.channel.receive(nonRecords.event);
nonRecords.port.receive({ v: 1, op: "ready", accepts: ["screen.v2", "screen-route-params.v1"] });
check(nonRecords.port.closed, "route params without a records screen close the mount");

// CAD-2883: screen-whatsapp-pdf-preview.v1 capability fencing and payload validation.
check(parseChild({ v: 2, op: "whatsapp-pdf-preview", conversation_id: "85261034412@s.whatsapp.net", message_id: "msg-1", provider: "linked" })?.op === "whatsapp-pdf-preview",
  "whatsapp-pdf-preview message parses");
check(!parseChild({ v: 2, op: "whatsapp-pdf-preview", conversation_id: "bad\nid", message_id: "msg-1" }),
  "control chars in whatsapp-pdf-preview rejected");
check(!parseChild({ v: 2, op: "whatsapp-pdf-preview", conversation_id: "c1", message_id: "m1", provider: "sms" }),
  "invalid provider in whatsapp-pdf-preview rejected");

const wabaPdfReceipt = { ...receipt, tag: "waba", action_token: "e".repeat(64), tools: [], host_contract: "screen-records.v1" as const, operations: ["whatsapp.messages"] };
const wabaPdfPush: ScreenPush = { ...actingPush, tag: "waba", installation: { ...actingPush.installation, name: "waba" } };
const previewed: { c: string; m: string; p?: string }[] = [];
const pdfHost = {
  ...toolHost!,
  onWhatsAppMediaDownload: async () => ({ ok: false as const, refusal: { code: "unavailable", text: "nope" } }),
  onWhatsAppPdfPreview: (c: string, m: string, p?: string) => { previewed.push({ c, m, p }); },
} as unknown as ConstructorParameters<typeof ScreenChannel>[7];

const pdfOptedSource = {} as Window;
const pdfOptedPort = new Port();
const pdfOptedChannel = new ScreenChannel(pdfOptedSource, wabaPdfReceipt, wabaPdfPush, () => {}, () => {}, () => {}, undefined, pdfHost);
pdfOptedChannel.receive({ source: pdfOptedSource, origin: "null", data: { ...init, tag: "waba" }, ports: [pdfOptedPort as unknown as MessagePort] });
pdfOptedPort.receive({ v: 1, op: "ready", accepts: ["screen.v2", "screen-records.v1", SCREEN_WHATSAPP_PDF_PREVIEW_V1] });
pdfOptedPort.receive({ v: 2, op: "whatsapp-pdf-preview", conversation_id: "conv_1", message_id: "msg_pdf_1", provider: "official" });
check(!pdfOptedPort.closed && previewed.length === 1 && previewed[0].p === "official",
  "opted-in WABA frame dispatches whatsapp-pdf-preview");

const pdfUnoptedSource = {} as Window;
const pdfUnoptedPort = new Port();
const pdfUnoptedChannel = new ScreenChannel(pdfUnoptedSource, wabaPdfReceipt, wabaPdfPush, () => {}, () => {}, () => {}, undefined, pdfHost);
pdfUnoptedChannel.receive({ source: pdfUnoptedSource, origin: "null", data: { ...init, tag: "waba" }, ports: [pdfUnoptedPort as unknown as MessagePort] });
pdfUnoptedPort.receive({ v: 1, op: "ready", accepts: ["screen.v2", "screen-records.v1"] });
pdfUnoptedPort.receive({ v: 2, op: "whatsapp-pdf-preview", conversation_id: "conv_1", message_id: "msg_pdf_1" });
check(pdfUnoptedPort.closed && previewed.length === 1,
  "unopted frame sending whatsapp-pdf-preview closes immediately");

// Host-local assistance stays on the mounted, focused, opted-in app.
{
  const verb = "screen.text-assist.v2";
  const id = "9b7a75a1-0a5a-4fee-9dc7-88c6b7a882dd";
  const envelope = (args: Record<string, unknown>) => ({ v: 2, op: "call", id: "assist", verb, args });
  const args = { op: "request", request_id: id, draft: "Draft", context: { kind: "social_manual_brief", brief: "Source" } };
  check(!parseChild(envelope(args)), "assist is not a generic call");
  check(parseChild(envelope(args), undefined, false, true), "eligible host parses assist");
  for (const invalid of [
    { ...args, purpose: "chat" }, { ...args, request_id: "bad" },
    { ...args, context: { kind: "social_manual_brief", brief: " " } }, { ...args, context: { kind: "social_manual_brief", brief: "x".repeat(1001) } },
    { ...args, context: { kind: "social_draft", draft_id: "bad", revision: 1 } },
    { ...args, context: { kind: "minutes_record", record_id: "record", revision: 0 } },
    { ...args, context: { kind: "minutes_record", record_id: "record", revision: 1, source: "extra" } },
    { ...args, draft: "x".repeat(2001) }, { op: "cancel", request_id: id, source: "extra" },
  ]) check(!parseChild(envelope(invalid), undefined, false, true), "invalid assist arguments are refused");
  const routeVerb = "screen.text-assist.route";
  const routeId = `sdr-${"a".repeat(32)}`;
  const routeEnvelope = (record_id: unknown) => ({ v: 2, op: "call", id: "route", verb: routeVerb, args: { record_id } });
  check(!parseChild(routeEnvelope(routeId)), "social route is not a generic action");
  check(parseChild(routeEnvelope(routeId), undefined, false, true), "eligible host parses saved route");
  check(parseChild(routeEnvelope(null), undefined, false, true), "eligible host parses a clear");
  check(!parseChild(routeEnvelope("bad"), undefined, false, true), "malformed route is rejected");
  let allowedRoute = false;
  const nominated: (string | null)[] = [];
  let enabled = true, current = true;
  const signals: AbortSignal[] = [];
  const resolutions: ((value: { request_id: string; completion: string } | null) => void)[] = [];
  const host = { ...toolHost, textAssist: {
    current: (requireFocus = true) => !requireFocus || current,
    currentContext: () => true,
    available: () => enabled,
    route: (recordId: string | null) => { if (!allowedRoute && recordId !== null) return false; nominated.push(recordId); return true; },
    request: (_purpose: string, _input: unknown, signal: AbortSignal) => {
      signals.push(signal);
      return new Promise<{ request_id: string; completion: string } | null>(resolve => resolutions.push(resolve));
    },
  } } as NonNullable<ConstructorParameters<typeof ScreenChannel>[7]>;
  const source = {} as Window, port = new Port();
  const socialPush = { ...actingPush, actions: ["social.drafts.update"], installation: { ...actingPush.installation, name: "social-content" } };
  const legacySource = {} as Window, legacyPort = new Port();
  const legacyChannel = new ScreenChannel(legacySource, toolReceipt, { ...socialPush, route: { section: "studio", view: "list", record_id: routeId, segment_id: null } }, () => {}, () => {}, () => {}, undefined, host);
  legacyChannel.receive({ source: legacySource, origin: "null", data: init, ports: [legacyPort as unknown as MessagePort] });
  legacyPort.receive({ v: 1, op: "ready", accepts: ["screen.v2", "screen-actions.v1"] });
  const legacyPush = legacyPort.sent[0] as ScreenPush;
  check(!legacyPush.actions?.includes(routeVerb) && !legacyPush.route, "legacy social gets neither route verb nor route field");
  const channel = new ScreenChannel(source, toolReceipt, socialPush, () => {}, () => {}, () => {}, undefined, host);
  channel.receive({ source, origin: "null", data: init, ports: [port as unknown as MessagePort] });
  port.receive({ v: 1, op: "ready", accepts: ["screen.v2", "screen-actions.v1", "screen-text-assist-route.v1"] });
  check((port.sent[0] as ScreenPush).actions?.includes(verb), "eligible mount advertises assist without another ready capability");
  check((port.sent[0] as ScreenPush).actions?.includes(routeVerb), "eligible primary advertises the host-local route");
  port.receive(routeEnvelope(routeId));
  check((port.sent.at(-1) as { ok: boolean }).ok === false && nominated.length === 0, "rejected navigation does not select a record");
  allowedRoute = true;
  port.receive(routeEnvelope(routeId));
  check((port.sent.at(-1) as { ok: boolean }).ok === true && nominated[0] === routeId, "admitted navigation reaches only the host");
  port.receive(routeEnvelope(null));
  check(nominated[1] === null, "host can clear the route");
  const availability = () => {
    port.receive(envelope({ op: "available" }));
    const reply = port.sent.at(-1);
    if (!reply || typeof reply !== "object" || !("data" in reply)) return undefined;
    const data = reply.data;
    return data && typeof data === "object" && "enabled" in data ? data.enabled : undefined;
  };
  check(availability() === true, "focused opted-in app sees availability");
  enabled = false;
  check(availability() === false, "opt-out is not advertised as available");
  port.receive(envelope(args));
  check(signals.length === 0 && (port.sent.at(-1) as { data: unknown }).data === null, "opt-out prevents dispatch");
  enabled = true;
  current = false;
  check(availability() === true, "live app discovers preference before focus");
  port.receive(envelope(args));
  check(signals.length === 0, "unfocused app cannot dispatch");
  current = true;
  port.receive(envelope(args));
  port.receive({ ...envelope({ op: "cancel", request_id: id }), id: "cancel" });
  check(signals[0]?.aborted, "matching cancellation aborts dispatch");
  port.receive(envelope(args));
  channel.surface("primary", true);
  check(signals[1]?.aborted, "surface change aborts dispatch");
  channel.surface("primary", false);
  const originalSetTimeout = globalThis.setTimeout;
  const originalClearTimeout = globalThis.clearTimeout;
  let deadline: (() => void) | undefined;
  globalThis.setTimeout = ((callback: TimerHandler, delay?: number, ...rest: unknown[]) => {
    if (delay !== 8000 || typeof callback !== "function") return originalSetTimeout(callback, delay, ...rest);
    deadline = () => callback(...rest);
    return 123 as unknown as ReturnType<typeof setTimeout>;
  }) as typeof setTimeout;
  globalThis.clearTimeout = ((timer: ReturnType<typeof setTimeout>) => {
    if (timer !== 123) originalClearTimeout(timer);
  }) as typeof clearTimeout;
  port.receive({ ...envelope(args), id: "deadline" });
  check(!!deadline, "assist has a bounded host deadline");
  deadline!();
  check(signals[2]?.aborted, "deadline aborts an unresponsive provider");
  check((port.sent.at(-1) as { id: string; data: unknown }).id === "deadline" &&
    (port.sent.at(-1) as { data: unknown }).data === null, "deadline resolves the frame with no suggestion");
  globalThis.setTimeout = originalSetTimeout;
  globalThis.clearTimeout = originalClearTimeout;
  port.receive(envelope(args));
  for (const resolve of resolutions.slice(0, 3)) resolve({ request_id: id, completion: " suffix" });
  void Promise.resolve().then(() => {}).then(() => {
    check(port.sent.filter(message => (message as { id?: string }).id === "deadline").length === 1,
      "late provider replies never produce a second frame reply");
    channel.close();
    check(signals[3]?.aborted, "retirement aborts dispatch");
    resolutions[3]?.({ request_id: id, completion: " suffix" });
  });
}
