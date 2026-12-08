import { ASSET_BYTES_MAX, ASSET_DATA_URL, MEDIA_ARTIFACT_MAX_BYTES, ORIGINAL_DOWNLOAD_VERB, SCREEN_TEXT_ASSIST, SCREEN_TEXT_ASSIST_ROUTE, parseActionRefusal, parseChild, parseInit, parseScreenAudioCapture, parseScreenAudioSessionSnapshot, pushedAssetRefs, shapeFor, shapeOf,
  wantsActions, wantsMedia, isMediaVerb, isScreenDrawerVerb, parseScreenDrawerCall, SCREEN_AUDIO_V1, SCREEN_AUDIO_V2, SCREEN_DRAWER_CHILD_VERBS, SCREEN_DRAWER_VERBS, SCREEN_MEDIA_V1, SCREEN_SURFACES_V1, SCREEN_CANVAS_V1, SCREEN_ROUTE_PARAMS_V1, TOOL_ALIAS, ASSET_REF, SCREEN_RECORDS_V1, SCREEN_LOCALE_V1, SCREEN_PRESENTATION_V1, SCREEN_V2, RECORD_OPERATIONS, RECORD_CALL_VERBS, RECORD_SLOT_VERBS, CALL_VERBS, SLOT_VERBS,
  type ScreenNavigation,
  type ScreenSection,
  type ScreenSectionI18n,
  type ActionResult, type AssetReply, type AudioRequest, type AudioSessionEvent, type AudioSessionRequest, type CallRequest, type CallVerb, type ChildToHost, type MediaVerb, type ReplyMessage, type ScreenAudioMode, type ScreenAudioSessionSnapshot, type ScreenPush,
  type ScreenDrawerVerb, type ScreenDrawerSize, type ScreenPresentation, type ScreenPresentationMode, type ScreenSurface, type ScreenSurfaceRole, type Shape, type SlotRequest, type ToolRequest } from "./screenProtocol";
import { SCREEN_WHATSAPP_COMPOSE_V1, SCREEN_WHATSAPP_MEDIA_V1, SCREEN_WHATSAPP_PDF_PREVIEW_V1, SCREEN_WHATSAPP_REPLY_AVAILABILITY_V1, SCREEN_WHATSAPP_REPLY_LAYOUT_V1, SCREEN_WHATSAPP_REPLY_LAYOUT_V2, SCREEN_WHATSAPP_TRANSCRIBE_V1, SCREEN_WHATSAPP_UX_V1, WHATSAPP_REPLY_INSET_MAX, type ScreenAudioLanguage, type WhatsAppComposeProvider, type WhatsAppDraftsMessage, type WhatsAppMediaReply, type WhatsAppMediaRequest, type WhatsAppMediaTranscribeReply, type WhatsAppMediaTranscribeRequest, type WhatsAppOpenThreadMessage, type WhatsAppOutboundEchoMessage, type WhatsAppReplyAvailability, type WhatsAppReplyBounds } from "./screenProtocol";
import type { WhatsAppMediaDownloadResult } from "./screenServices";
import type { WhatsAppMediaTranscribeResult } from "./whatsappMediaTranscribe";
import type { TextAssistContext } from "./screenProtocol";
import { SlotController, type Planner, type SlotView } from "./screenSlot";
import { isPlainJsonObject, parseLocaleEntries } from "../appLocale";

/** Resolves one pushed asset ref to a downscaled `data:` URL, or `null`
 *  when it cannot be loaded now. Supplied by the board; never by the frame. */
export type AssetLoader = (ref: string) => Promise<string | null>;

export interface MediaChatAttachArgs {
  asset_id: string;
  expected_revision: number;
}
export interface MediaChatAttached {
  asset_id: string;
  revision: number;
}

/** Private host handoff: the frame cannot choose a conversation or supply a pin. */
export type MediaChatAttach = (
  args: MediaChatAttachArgs,
  actionToken: string,
  isCurrent: () => boolean,
) => Promise<MediaChatAttached>;
/** Most asset requests one frame may have outstanding (the package's
 *  per-mount budget); one more closes it. At most ASSET_PARALLEL load at once. */
export const ASSET_QUEUE_MAX = 256;
const ASSET_PARALLEL = 4;

/** What the board lends one mounted frame for CAD-1123 HP3 actions. Absent
 *  (a non-operator view, a chat frame) the `call` and `slot` ops close the port. */
export interface ScreenActions {
  /** Run a non-spending verb as the board's operator session. */
  call(verb: CallVerb, args: Record<string, unknown>, ui: {
    showLink(url: string): void;
    actionToken?: string;
    signal?: AbortSignal;
    attachMedia?: (args: MediaChatAttachArgs, actionToken: string) => Promise<MediaChatAttached>;
    /** CAD-1615 — the app asks for the board-wide drawer; the shell owns
     *  the geometry. Absent (no shell behind this frame) the verb refuses. */
    openScreenDrawer?(surface: string): boolean;
    closeScreenDrawer?(): boolean;
    /** The surface this frame is mounted as, host-derived; set only for a
     *  drawer child, so a connect started there returns to that drawer. */
    returnSurface?: string;
    /** The width that drawer was opened with, so the return reopens it alike. */
    returnSize?: ScreenDrawerSize;
  }): Promise<ActionResult>;
  /** Validate a spend verb, fetch what the host must check, and name the work. */
  planner: Planner;
  /** The host-drawn slot to show (or hide, `null`). */
  onSlot(view: SlotView | null): void;
  onLink(url: string): void;
  /** CAD-1615 / CAD-1777 — the shell presents this frame in the
   *  board-wide drawer (`"drawer"`) or back in the app outlet (`"outlet"`).
   *  `independent` is stamped by the host from the negotiated
   *  `screen-surfaces.v1` capability: an independent open mounts a separate
   *  drawer frame in the shell's own fixed overlay instead of promoting
   *  this frame. */
  onScreenDrawer?(mode: ScreenPresentationMode, surface?: string, independent?: boolean, size?: ScreenDrawerSize, context?: unknown): void;
  onWhatsAppCompose?(conversationId: string | null, nomination: number | null, provider?: WhatsAppComposeProvider): void;
  onWhatsAppReplyLayout?(bounds: WhatsAppReplyBounds | null): void;
  onWhatsAppReplyInsetApplied?(px: number, seq: number): void;
  onWhatsAppMediaDownload?(
    conversationId: string,
    messageId: string,
    signal: AbortSignal,
    provider?: WhatsAppComposeProvider,
  ): Promise<WhatsAppMediaDownloadResult>;
  onWhatsAppMediaSave?(bytes: ArrayBuffer, mimeType: string, fileName: string): void;
  onWhatsAppPdfPreview?(conversationId: string, messageId: string, provider?: WhatsAppComposeProvider): void;
  onWhatsAppMediaTranscribe?(args: {
    conversationId: string;
    messageId: string;
    provider: WhatsAppComposeProvider;
    language?: ScreenAudioLanguage;
    actionToken: string;
    signal: AbortSignal;
  }): Promise<WhatsAppMediaTranscribeResult>;
  onWhatsAppThreadUnread?(conversationId: string, provider: WhatsAppComposeProvider, unread: boolean): void;
  /** CAD-1177: invoke one declared tool alias under the operator's own
   *  session + this mount's server-bound action context. Absent (no tool
   *  context was minted, e.g. a v1/read-only screen) the `tool` op closes. */
  invoke?(alias: string, input: Record<string, unknown>, requestId: string, scope?:import("./screenProtocol").GenerationScope): Promise<ActionResult>;
  /** CAD-2272: open the generic host-mediated audio capture/upload modal under
   *  this mount's server-bound action context. Raw audio stays on the host. */
  captureAudio?(mode: ScreenAudioMode, ui: { actionToken: string; signal: AbortSignal }): Promise<ActionResult>;
  /** CAD-2281: dispatch a headless inline audio session command (`screen-audio.v2`). */
  audioSession?(request: AudioSessionRequest, ui: { actionToken: string; signal: AbortSignal }): Promise<ActionResult>;
  disposeAudioSession?(): void;
  textAssist?: {
    current(requireFocus?: boolean): boolean;
    available(purpose: "summary" | "content_draft"): boolean;
    currentContext(purpose: "summary" | "content_draft", context: TextAssistContext): boolean;
    request(purpose: "summary" | "content_draft", input: { request_id: string; draft: string; context: TextAssistContext }, signal: AbortSignal): Promise<{ request_id: string; completion: string } | null>;
    route?(recordId: string | null): boolean;
  };
}
/** Most calls one frame may have outstanding; one more closes it. */
export const CALL_QUEUE_MAX = 8;
/** A reply's data is at most this many bytes of JSON. */
const REPLY_BYTES_MAX = 64 * 1024;
const AUDIO_REPLY_BYTES_MAX = 256 * 1024;
const RECORD_REPLY_BYTES_MAX = 1048576;
const RECORD_REPLY_WIRE_BYTES_MAX = RECORD_REPLY_BYTES_MAX + 1024;
const jsonBytes = (value: unknown): number => new TextEncoder().encode(JSON.stringify(value)).byteLength;

declare const __SHELL_VERSION__: string | undefined;
/** The shell's own version, injected by the Vite build from `ui/package.json`.
 *  The test runner has no define, so the package version's default stands. */
export const shellVersion: string = typeof __SHELL_VERSION__ === "string" ? __SHELL_VERSION__ : "0.1.0";

/** Order two dotted numeric versions. Both sides here are validated shell
 *  versions (at most three numeric parts), so a missing part reads as 0. */
export function compareShellVersions(left: string, right: string): number {
  const a = left.split(".").map(Number);
  const b = right.split(".").map(Number);
  for (let i = 0; i < Math.max(a.length, b.length); i++) {
    const diff = (a[i] ?? 0) - (b[i] ?? 0);
    if (diff !== 0) return diff > 0 ? 1 : -1;
  }
  return 0;
}

export type MountReceipt = { mount: string; bridge_nonce: string; generation: number; tag: string;
  /** The oldest shell the screen's contract supports (three numeric parts,
   *  e.g. `1.2.3`). The shell refuses to mount below it. */
  min_shell?: string;
  /** CAD-1177: the mount's server-bound action context token, held by the
   *  host only (never sent to the frame) to prove a `tool` call belongs to
   *  this mount. `null`/absent for a read-only screen. */
  action_token?: string | null;
  /** CAD-1177: the tool aliases the screen declared, named by the daemon
   *  only when a tool context was minted. Advertising an alias grants
   *  nothing: every invoke still re-proves binding, approval and operator. */
  tools?: string[];
  /** CAD-1365: host-held media metadata for a `screen-media.v1` package
   *  — the daemon-minted record of the media permissions the screen
   *  DECLARED (`media.read` / `media.publish` / `media.import`, any
   *  subset, never
   *  wider). Declaration metadata only: dispatch still requires the
   *  mount's action token and the child's `screen-media.v1` opt-in, and
   *  the daemon re-proves the declaration natively on every call. */
  media?: { contract: "screen-media.v1"; may: MediaVerb[] };
  host_contract?: typeof SCREEN_RECORDS_V1;
  operations?: string[];
  navigation?: ScreenNavigation | null;
  display_scope_key?: string | null;
  display_session_key?: string;
  install_id?: string; context_id?: string | null; digest?: string;
  remote_images?: string[] };
const SECTION_CTRL_RE = /[\u0000-\u001f\u007f-\u009f\u2028\u2029]/;
const SECTION_I18N_KEYS = new Set(["label"]);
const RESERVED_SECTION_QUERIES = new Set([
  "app", "install", "install_id", "context", "context_id", "ctx", "actor", "identity",
  "auth", "token", "key", "session", "session_key", "origin", "project", "workspace",
  "conversation", "thread", "message", "view", "appview", "record", "record_id",
  "segment", "segment_id", "screen", "contract-preview", "nonce", "proof",
  "generation", "digest",
]);

function parseSectionI18n(raw: unknown): Record<string, ScreenSectionI18n> | undefined | null {
  if (raw === undefined || raw === null) return undefined;
  if (!isPlainJsonObject(raw)) return null;
  // agenticos-v2 permits empty `{}` maps on the wire; treat as absent.
  if (Object.keys(raw).length === 0) return undefined;
  return parseLocaleEntries(raw, SECTION_I18N_KEYS, (entry) => {
    const label = entry.label;
    return typeof label === "string" && label.trim().length > 0 && label.length <= 40 && !SECTION_CTRL_RE.test(label)
      ? { label }
      : null;
  });
}

export function parseNavigation(value: unknown): ScreenNavigation | null {
  if (!value || typeof value !== "object" || Array.isArray(value)) return null;
  const nav = value as Record<string, unknown>;
  if (Object.keys(nav).sort().join() !== "default_section,section_query,sections" || typeof nav.section_query !== "string" || !/^[a-z][a-z0-9_-]{0,31}$/.test(nav.section_query) || RESERVED_SECTION_QUERIES.has(nav.section_query) || typeof nav.default_section !== "string" || !Array.isArray(nav.sections) || nav.sections.length < 1 || nav.sections.length > 8) return null;
  const seen = new Set<string>();
  const sections: ScreenSection[] = [];
  for (const rawSection of nav.sections) {
    if (!rawSection || typeof rawSection !== "object" || Array.isArray(rawSection)) return null;
    const s = rawSection as Record<string, unknown>;
    const keys = Object.keys(s);
    if (!keys.includes("id") || !keys.includes("label") || keys.some((k) => k !== "id" && k !== "label" && k !== "i18n")) return null;
    if (typeof s.id !== "string" || !/^[a-z0-9][a-z0-9-]{0,31}$/.test(s.id) || seen.has(s.id)) return null;
    seen.add(s.id);
    if (typeof s.label !== "string" || s.label.trim().length === 0 || s.label.length > 40 || SECTION_CTRL_RE.test(s.label)) return null;
    const i18n = parseSectionI18n(s.i18n);
    if (i18n === null) return null;
    sections.push(i18n ? { id: s.id, label: s.label, i18n } : { id: s.id, label: s.label });
  }
  if (!seen.has(nav.default_section)) return null;
  return { section_query: nav.section_query, default_section: nav.default_section, sections };
}
export function parseMount(value: unknown, tag: string): MountReceipt | null {
  if (!value || typeof value !== "object" || Array.isArray(value)) return null;
  const v = value as Record<string, unknown>;
  const keySet = Object.keys(v);
  const keysOk = ["bridge_nonce", "generation", "mount", "tag"].every(k => keySet.includes(k)) &&
    keySet.every(k => ["bridge_nonce", "generation", "mount", "tag", "min_shell", "action_token", "tools", "media", "host_contract", "operations", "navigation", "display_scope_key", "display_session_key", "install_id", "context_id", "digest", "remote_images"].includes(k));
  const minShell = v.min_shell;
  const minShellOk = minShell === undefined || (typeof minShell === "string" && /^\d+\.\d+\.\d+$/.test(minShell));
  const tools = v.tools;
  const toolsOk = tools === undefined || (Array.isArray(tools) && tools.length <= 32 &&
    new Set(tools).size === tools.length && tools.every(a => typeof a === "string" && TOOL_ALIAS.test(a)));
  // `media` is a closed object when present: exactly
  // {contract:"screen-media.v1", may:[1..4 distinct declared verbs]}.
  const media = v.media;
  const mediaOk = media === undefined || (typeof media === "object" && media !== null && !Array.isArray(media) &&
    Object.keys(media as Record<string, unknown>).sort().join() === "contract,may" &&
    (media as Record<string, unknown>).contract === SCREEN_MEDIA_V1 &&
    Array.isArray((media as Record<string, unknown>).may) &&
    ((media as Record<string, unknown>).may as unknown[]).length >= 1 &&
    ((media as Record<string, unknown>).may as unknown[]).length <= 4 &&
    new Set((media as Record<string, unknown>).may as unknown[]).size === ((media as Record<string, unknown>).may as unknown[]).length &&
    ((media as Record<string, unknown>).may as unknown[]).every(m => isMediaVerb(m as string)));
  const action = v.action_token;
  const actionOk = action === null || action === undefined ||
    (typeof action === "string" && /^[a-f0-9]{64}$/.test(action) && !v.mount?.toString().endsWith(action));
  const records = v.host_contract === SCREEN_RECORDS_V1;
  const recordsKeys = ["operations", "navigation", "display_scope_key", "display_session_key", "install_id", "context_id", "digest", "remote_images"];
  const recordsOk = records ?
    media === undefined && typeof action === "string" && Array.isArray(tools) && tools.length === 0 && Array.isArray(v.operations) && v.operations.length > 0 && v.operations.length <= 64 && new Set(v.operations).size === v.operations.length && v.operations.every(op => typeof op === "string" && RECORD_OPERATIONS.includes(op)) &&
    (v.navigation === null || parseNavigation(v.navigation) !== null) && typeof v.display_session_key === "string" && /^[a-f0-9]{64}$/.test(v.display_session_key) &&
    typeof v.install_id === "string" && /^[A-Za-z0-9_-]{1,128}$/.test(v.install_id) && typeof v.context_id === "string" && /^[A-Za-z0-9_-]{1,128}$/.test(v.context_id) && typeof v.digest === "string" && /^sha256:[a-f0-9]{64}$/.test(v.digest) && typeof v.display_scope_key === "string" && /^[a-f0-9]{64}$/.test(v.display_scope_key) &&
    Array.isArray(v.remote_images) && v.remote_images.length <= 1 && v.remote_images.every(x => x === "instagram-cdn")
    : v.host_contract === undefined && recordsKeys.every(k => v[k] === undefined);
  if (!keysOk || !minShellOk || !toolsOk || !mediaOk || !recordsOk ||
      typeof v.mount !== "string" || !/^\/api\/app-screen\/[a-f0-9]{64}$/.test(v.mount) ||
      typeof v.bridge_nonce !== "string" || !/^[a-f0-9]{64}$/.test(v.bridge_nonce) ||
      v.mount.endsWith(v.bridge_nonce) || v.tag !== tag || !actionOk ||
      typeof v.generation !== "number" || !Number.isSafeInteger(v.generation) || v.generation < 0) return null;
  return v as MountReceipt;
}

/**
 * The closed receive side every mounted frame shares (CAD-1006): source,
 * opaque-origin, single-init, tag/nonce/generation and the closed child
 * vocabulary are checked here and nowhere else. A subclass decides only
 * what a child's `ready` opts into and what is pushed after it. Teardown
 * precedes replacement.
 */
export abstract class FrameChannel {
  protected port: MessagePort | null = null;
  protected ready = false;
  protected closed = false;
  private initialized = false;
  private loads = 0;
  constructor(protected source: Window, protected receipt: MountReceipt,
    protected removeFrame: () => void, protected failed: () => void, private onReady: () => void) {}
  /** The child's one `ready`: record its opt-in, or refuse it (return false closes). */
  protected abstract accept(ready: Extract<ChildToHost, { op: "ready" }>): boolean;
  /** Send the negotiated shape (called once after `ready`). */
  protected abstract send(): void;
  /** A screen.v2 `asset` request (only after `ready`). A frame kind that has
   *  no image channel refuses it: the default closes the port. */
  protected asset(_ref: string): void { this.close(true); }
  /** screen.v2 `call` / `slot` / `tool` ops: a frame kind with no action
   *  host closes. */
  protected call(_request: CallRequest): void { this.close(true); }
  protected slot(_request: SlotRequest): void { this.close(true); }
  protected tool(_request: ToolRequest): void { this.close(true); }
  protected recordsRights(): readonly string[] | undefined { return undefined; }
  /** CAD-1777 — whether this frame may use the host's local drawer UI verbs,
   *  and which of them. Only the screen channel can ever say yes; a
   *  primary admits both, a drawer frame only `close`. */
  protected drawerCapable(): boolean | readonly ScreenDrawerVerb[] { return false; }
  protected textAssistCapable(): boolean { return false; }
  /** Opaque state is ignored unless this frame kind explicitly understands it. */
  protected state(_data: string): void {}
  /** screen.v2 unsaved-edit leave warning hint: a frame kind without it closes. */
  protected leave(_unsaved: boolean): void { this.close(true); }
  protected whatsappCompose(_conversationId: string | null, _provider?: WhatsAppComposeProvider): void { this.close(true); }
  protected whatsappReplyLayout(_nomination: number, _bounds: WhatsAppReplyBounds | null): void { this.close(true); }
  protected whatsappReplyInsetReady(_nomination: number, _seq: number, _px: number): void { this.close(true); }
  protected whatsappMedia(_request: WhatsAppMediaRequest): void { this.close(true); }
  protected whatsappMediaTranscribe(_request: WhatsAppMediaTranscribeRequest): void { this.close(true); }
  protected whatsappPdfPreview(_conversationId: string, _messageId: string, _provider?: WhatsAppComposeProvider): void { this.close(true); }
  protected whatsappThreadUnread(_conversationId: string, _provider: WhatsAppComposeProvider, _unread: boolean): void { this.close(true); }
  /** screen.v2 host-mediated audio capture/upload: a frame kind without it closes. */
  protected audio(_request: AudioRequest): void { this.close(true); }
  protected audioSession(_request: AudioSessionRequest): void { this.close(true); }
  receive(event: Pick<MessageEvent, "origin" | "source" | "data" | "ports">): void {
    if (this.closed || event.source !== this.source) return;
    if (event.origin !== "null") {
      event.ports.forEach(p => p.close()); this.close(true); return;
    }
    const init = parseInit(event.data);
    if (!init || init.tag !== this.receipt.tag || init.bridge_nonce !== this.receipt.bridge_nonce ||
        init.generation !== this.receipt.generation || event.ports.length !== 1 || this.initialized) {
      event.ports.forEach(p => p.close()); this.close(true); return;
    }
    this.initialized = true;
    this.port = event.ports[0];
    this.port.onmessage = event => {
      if (this.closed) return;
      const child = parseChild(event.data, this.recordsRights(), this.drawerCapable(), this.textAssistCapable());
      if (!child || child.op === "state" && !this.ready) {
        console.warn("screen frame closed: protocol violation (unparsable or early message)");
        this.close(true); return;
      }
      if (child.op === "ready") {
        if (this.ready || !this.accept(child)) { this.close(true); return; }
        this.ready = true;
        this.send();
        if (!this.closed) this.onReady();
      }
      if (child.op === "asset") {
        if (!this.ready) { this.close(true); return; }
        this.asset(child.ref);
      }
      if (child.op === "leave") {
        if (!this.ready) { this.close(true); return; }
        this.leave(child.unsaved);
      }
      if (child.op === "audio") {
        if (!this.ready) { this.close(true); return; }
        this.audio(child);
      }
      if (child.op === "audio-session") {
        if (!this.ready) { this.close(true); return; }
        this.audioSession(child);
      }
      if (child.op === "whatsapp-compose") {
        if (!this.ready) { this.close(true); return; }
        this.whatsappCompose(child.conversation_id, child.provider);
      }
      if (child.op === "whatsapp-reply-layout") {
        if (!this.ready) { this.close(true); return; }
        this.whatsappReplyLayout(child.nomination, child.bounds);
      }
      if (child.op === "whatsapp-reply-inset-ready") {
        if (!this.ready) { this.close(true); return; }
        this.whatsappReplyInsetReady(child.nomination, child.seq, child.px);
      }
      if (child.op === "whatsapp-media") {
        if (!this.ready) { this.close(true); return; }
        this.whatsappMedia(child);
      }
      if (child.op === "whatsapp-media-transcribe") {
        if (!this.ready) { this.close(true); return; }
        this.whatsappMediaTranscribe(child);
      }
      if (child.op === "whatsapp-pdf-preview") {
        if (!this.ready) { this.close(true); return; }
        this.whatsappPdfPreview(child.conversation_id, child.message_id, child.provider);
      }
      if (child.op === "whatsapp-thread-unread") {
        if (!this.ready) { this.close(true); return; }
        this.whatsappThreadUnread(child.conversation_id, child.provider, child.unread);
      }
      if (child.op === "call" || child.op === "slot" || child.op === "tool") {
        if (!this.ready) { this.close(true); return; }
        if (child.op === "call") this.call(child);
        else if (child.op === "slot") this.slot(child);
        else this.tool(child);
      }
      if (child.op === "state") this.state(child.data);
      // No local draft content is persisted.
    };
    this.port.onmessageerror = () => this.close(true);
    this.port.start();
  }
  load(): void { if (++this.loads > 1) this.close(true); }
  close(report = false): void {
    if (this.closed) return;
    this.closed = true;
    if (this.port) { this.port.onmessage = null; this.port.onmessageerror = null; this.port.close(); }
    this.port = null;
    this.removeFrame();
    if (report) this.failed();
  }
}

/** Each instance owns one frame generation. Teardown precedes replacement. */
/** Verbs whose planner runs against the consumed mount receipt: the original download and
 *  the social publish relays send the host-held action token, never a frame-supplied credential. */
const RECEIPT_TOKEN_VERBS: readonly string[] = [ORIGINAL_DOWNLOAD_VERB, "publish.draft.confirm", "publish.draft.schedule"];

export function admitsWhatsAppComposer(receipt: MountReceipt): boolean {
  return receipt.tag === "waba" && receipt.host_contract === SCREEN_RECORDS_V1 && !!receipt.action_token &&
    ["whatsapp.conversations.show", "whatsapp.reply.prepare", "whatsapp.reply.send", "whatsapp.reply.status"].every(verb => receipt.operations?.includes(verb));
}

export function admitsWhatsAppMediaDownload(receipt: MountReceipt): boolean {
  return receipt.tag === "waba" && receipt.host_contract === SCREEN_RECORDS_V1 && !!receipt.action_token &&
    !!receipt.operations?.includes("whatsapp.messages");
}

const WHATSAPP_MEDIA_FALLBACK_FILENAMES: Readonly<Record<string, string>> = {
  "image/jpeg": "whatsapp-image.jpg",
  "image/png": "whatsapp-image.png",
  "image/webp": "whatsapp-image.webp",
  "video/mp4": "whatsapp-video.mp4",
  "video/webm": "whatsapp-video.webm",
  "video/3gpp": "whatsapp-video.3gp",
  "video/quicktime": "whatsapp-video.mov",
  "audio/mpeg": "whatsapp-audio.mp3",
  "audio/ogg": "whatsapp-audio.ogg",
  "audio/mp4": "whatsapp-audio.m4a",
  "audio/aac": "whatsapp-audio.aac",
  "audio/wav": "whatsapp-audio.wav",
  "audio/webm": "whatsapp-audio.webm",
  "application/pdf": "whatsapp-document.pdf",
  "text/plain": "whatsapp-document.txt",
  "text/csv": "whatsapp-document.csv",
  "application/vnd.openxmlformats-officedocument.wordprocessingml.document": "whatsapp-document.docx",
  "application/vnd.openxmlformats-officedocument.spreadsheetml.sheet": "whatsapp-document.xlsx",
  "application/vnd.openxmlformats-officedocument.presentationml.presentation": "whatsapp-document.pptx",
};

function fallbackWhatsAppMediaFileName(mimeType: string): string {
  return WHATSAPP_MEDIA_FALLBACK_FILENAMES[mimeType] ?? "whatsapp-media.bin";
}

export class ScreenChannel extends FrameChannel {
  /** Set once, by the child's `ready`: the PUSH shape it negotiated. */
  private shape: Shape = "v1";
  /** The image refs of the last PUSH actually sent — the only refs the
   *  child may request. */
  private refs = new Set<string>();
  private dynamicDraftRefs = new Set<string>();
  /** Outstanding refs (queued or loading), deduplicated. */
  private assets = new Set<string>();
  private queue: string[] = [];
  private loading = 0;
  constructor(source: Window, receipt: MountReceipt, private projection: ScreenPush,
    removeFrame: () => void, failed: () => void, onReady: () => void,
    private loadAsset: AssetLoader = async () => null, private actions?: ScreenActions,
    private clock?: () => number, private onUnsaved?: (unsaved: boolean) => void) {
    super(source, receipt, removeFrame, failed, onReady);
  }
  private records = false;
  private wantsLocale = false;
  private wantsPresentation = false;
  private wantsSurfaces = false;
  private wantsCanvas = false;
  /** CAD-2555 — the frame opted into `params` on its route (`screen-route-params.v1`). */
  private wantsRouteParams = false;
  private wantsTextAssistRoute = false;
  private wantsWhatsAppCompose = false;
  private wantsReplyAvailability = false;
  private wantsReplyLayout = false;
  private wantsReplyOverlay = false;
  private wantsWhatsAppPdfPreview = false;
  private wantsWhatsAppUx = false;
  get whatsappUx(): boolean { return this.wantsWhatsAppUx && !this.closed; }
  private replyInset: number | undefined;
  private replyInsetSeq = 0;
  private replyInsetAcknowledged = false;
  get whatsappReplyOverlay(): boolean { return this.wantsReplyOverlay; }
  private whatsappSelected = false;
  // Both ends count the existing selections (including clears) on the ordered port.
  private whatsappNomination = 0;
  /** CAD-1777 — the host-derived surface role of this mount. The outlet
   *  sets it from its own mount request (a drawer only exists behind a
   *  private parent token); the ready opt-in and call args cannot choose
   *  it. */
  surfaceRole: ScreenSurfaceRole = "primary";
  /** SOC-55 — the bounded context this host-created drawer child was opened
   *  with. It is host-local data, never authority, and lives only on this
   *  child mount; a reopen starts with a new channel. */
  drawerContext: unknown = null;
  setDrawerContext(context: unknown): void { this.drawerContext = context ?? null; }
  /** CAD-2525 — this mount is the chat canvas's read-only app view. Host-
   *  derived like the role; told to the frame only if it opted into
   *  `screen-canvas.v1`. */
  canvasReadOnly = false;
  private surfaceState: { role: ScreenSurfaceRole; modal: boolean } | null = null;
  private assistPending: { id: string; controller: AbortController; finish(result: { request_id: string; completion: string } | null): void } | null = null;
  cancelTextAssist(): void {
    const pending = this.assistPending;
    if (!pending) return;
    pending.controller.abort();
    pending.finish(null);
  }
  private assistPurpose(): "summary" | "content_draft" | null {
    if (this.projection.installation.name === "meeting-minutes") return "summary";
    if (this.projection.installation.name === "social-content") return "content_draft";
    return null;
  }
  protected textAssistCapable(): boolean {
    const writable = this.records
      ? !!this.receipt.operations?.some(op => op === "records.update" || op === "content.save")
      : !!this.projection.actions?.includes("social.drafts.update");
    return this.shape === "v2" && !!this.assistPurpose() && !!this.actions?.textAssist &&
      !!this.receipt.action_token && !this.canvasReadOnly && this.surfaceRole !== "canvas" && writable;
  }
  private assistCurrent(requireFocus = true): boolean {
    return !this.closed && this.ready && this.textAssistCapable() &&
      this.surfaceState?.role !== "canvas" && !this.surfaceState?.modal && !!this.actions?.textAssist?.current(requireFocus);
  }
  private assistCall(request: CallRequest): void {
    const assist = this.actions!.textAssist!;
    const purpose = this.assistPurpose()!;
    const reply = (data: unknown) => {
      if (!this.closed) this.port?.postMessage({ v: 2, op: "reply", id: request.id, ok: true, data });
    };
    if (request.args.op === "cancel") {
      if (this.assistPending?.id === request.args.request_id) this.cancelTextAssist();
      reply(null);
      return;
    }
    if (request.args.op === "available") {
      reply({ enabled: this.assistCurrent(false) && assist.available(purpose) });
      return;
    }
    this.cancelTextAssist();
    const context = request.args.context as TextAssistContext;
    if (!this.assistCurrent() || !assist.available(purpose) || !assist.currentContext(purpose, context)) { reply(null); return; }
    const id = request.args.request_id as string;
    const controller = new AbortController();
    let settled = false;
    const finish = (result: { request_id: string; completion: string } | null) => {
      if (settled) return;
      settled = true;
      clearTimeout(timer);
      const current = this.assistPending === pending && !controller.signal.aborted && this.assistCurrent() &&
        assist.available(purpose) && assist.currentContext(purpose, context);
      if (this.assistPending === pending) this.assistPending = null;
      reply(current && result?.request_id === id ? result : null);
    };
    const pending = { id, controller, finish };
    const timer = setTimeout(() => { controller.abort(); finish(null); }, 8000);
    this.assistPending = pending;
    try {
      void assist.request(purpose, { request_id: id, draft: request.args.draft as string, context }, controller.signal)
        .catch(() => null).then(finish);
    } catch {
      finish(null);
    }
  }
  private surfaceSent: string | null = null;
  /** CAD-1615 — tell the child which surface its frame is in (legacy). The
   *  host owns the geometry; the child draws its surface there. */
  present(mode: ScreenPresentationMode): void {
    if (this.closed || !this.ready || !this.port || !this.wantsPresentation) return;
    const message: ScreenPresentation = { v: 1, op: "presentation", mode };
    this.port.postMessage(message);
  }
  /** CAD-1777 — the host-owned role/modal state for a `screen-surfaces.v1`
   *  child. `send()` posts it before the first projection, so a primary
   *  never flashes list content when it is meant to draw a drawer; every
   *  later change is posted once. */
  surface(role: ScreenSurfaceRole, modal: boolean, drawerSurface?: string): void {
    if (this.surfaceState?.role === role && this.surfaceState.modal === modal && this.drawerSurface === drawerSurface) return;
    this.cancelTextAssist();
    this.surfaceState = { role, modal };
    this.drawerSurface = drawerSurface;
    this.postSurface();
  }
  /** CAD-1777 — the closed surface idiom a mounted drawer child draws. */
  private drawerSurface: string | undefined;
  private postSurface(): void {
    if (this.closed || !this.ready || !this.port || !this.wantsSurfaces) return;
    this.surfaceState ??= { role: this.surfaceRole, modal: false };
    const named = this.surfaceState.role === "drawer" && this.drawerSurface ? this.drawerSurface : undefined;
    // CAD-2525 — only a frame that opted into `screen-canvas.v1` is told it is
    // in the canvas; every other frame keeps `primary` and no `readOnly`.
    const canvas = this.wantsCanvas && this.canvasReadOnly && this.surfaceState.role === "primary";
    const role: ScreenSurfaceRole = canvas ? "canvas" : this.surfaceState.role;
    const key = `${role}:${this.surfaceState.modal ? 1 : 0}:${named ?? ""}`;
    if (this.surfaceSent === key) return;
    this.surfaceSent = key;
    const message: ScreenSurface = { v: 1, op: "surface", role, modal: this.surfaceState.modal, ...(named ? { surface: named } : {}), ...(canvas ? { readOnly: true as const } : {}) };
    this.port.postMessage(message);
  }
  protected leave(unsaved: boolean): void {
    // Any screen.v2 frame may publish the boolean warning hint; it carries no
    // navigation or effect authority, and non-v2 mounts close on v2 ops.
    if (!this.ready || this.closed || this.shape !== "v2") { this.close(true); return; }
    this.onUnsaved?.(unsaved);
  }
  protected whatsappCompose(conversationId: string | null, provider?: WhatsAppComposeProvider): void {
    if (!this.wantsWhatsAppCompose || !this.actions?.onWhatsAppCompose) { this.close(true); return; }
    this.whatsappSelected = conversationId !== null;
    this.replyInset = undefined;
    this.replyInsetSeq = 0;
    this.actions.onWhatsAppCompose(conversationId, this.wantsReplyAvailability ? ++this.whatsappNomination : null, provider);
  }
  protected whatsappReplyLayout(nomination: number, bounds: WhatsAppReplyBounds | null): void {
    if (!this.wantsReplyLayout || !this.actions?.onWhatsAppReplyLayout) { this.close(true); return; }
    if (this.whatsappSelected && nomination === this.whatsappNomination) this.actions.onWhatsAppReplyLayout(bounds);
  }
  protected whatsappReplyInsetReady(nomination: number, seq: number, px: number): void {
    if (!this.wantsReplyOverlay || !this.actions?.onWhatsAppReplyInsetApplied) { this.close(true); return; }
    if (!this.whatsappSelected || nomination !== this.whatsappNomination ||
        seq !== this.replyInsetSeq || px !== this.replyInset || this.replyInsetAcknowledged) return;
    this.replyInsetAcknowledged = true;
    this.actions.onWhatsAppReplyInsetApplied(px, seq);
  }
  whatsappComposeState(dirty: boolean, refresh: boolean): void {
    if (!this.closed && this.ready && this.wantsWhatsAppCompose)
      this.port?.postMessage({ v: 2, op: "whatsapp-compose-state", dirty, refresh });
  }
  whatsappReplyAvailability(nomination: number, state: WhatsAppReplyAvailability): void {
    if (!this.closed && this.ready && this.wantsReplyAvailability && nomination === this.whatsappNomination)
      this.port?.postMessage({ v: 2, op: "whatsapp-reply-availability", nomination, state });
  }
  whatsappReplyInset(nomination: number, px: number): number | undefined {
    if (this.closed || !this.ready || !this.port || !this.wantsReplyOverlay || !this.whatsappSelected ||
        nomination !== this.whatsappNomination || !Number.isSafeInteger(px) || px < 0 || px > WHATSAPP_REPLY_INSET_MAX) return;
    if (px !== this.replyInset) {
      this.replyInset = px;
      this.replyInsetAcknowledged = false;
      this.port.postMessage({ v: 2, op: "whatsapp-reply-inset", nomination, seq: ++this.replyInsetSeq, px });
    }
    return this.replyInsetSeq;
  }
  protected override whatsappThreadUnread(conversationId: string, provider: WhatsAppComposeProvider, unread: boolean): void {
    if (!this.wantsWhatsAppUx || !this.actions?.onWhatsAppThreadUnread) { this.close(true); return; }
    this.actions.onWhatsAppThreadUnread(conversationId, provider, unread);
  }
  protected override whatsappPdfPreview(conversationId: string, messageId: string, provider?: WhatsAppComposeProvider): void {
    if (!this.wantsWhatsAppPdfPreview || !this.actions?.onWhatsAppPdfPreview) { this.close(true); return; }
    this.actions.onWhatsAppPdfPreview(conversationId, messageId, provider);
  }
  whatsappOpenThread(conversationId: string): void {
    if (!this.closed && this.ready && this.wantsWhatsAppUx) {
      const message: WhatsAppOpenThreadMessage = { v: 2, op: "whatsapp-open-thread", conversation_id: conversationId };
      this.port?.postMessage(message);
    }
  }
  whatsappDrafts(drafts: Record<string, string>): void {
    if (!this.closed && this.ready && this.wantsWhatsAppUx) {
      const message: WhatsAppDraftsMessage = { v: 2, op: "whatsapp-drafts", drafts };
      this.port?.postMessage(message);
    }
  }
  whatsappOutboundEcho(echo: Omit<WhatsAppOutboundEchoMessage, "v" | "op">): void {
    if (!this.closed && this.ready && this.wantsWhatsAppUx) {
      const message: WhatsAppOutboundEchoMessage = { v: 2, op: "whatsapp-outbound-echo", ...echo };
      this.port?.postMessage(message);
    }
  }
  private csvBusy = false;
  private csvSlot: string | null = null;
  protected recordsRights(): readonly string[] | undefined { return this.records ? this.receipt.operations ?? [] : undefined; }
  /** CAD-1777 / CAD-1932 — the host-local presentation capability of THIS
   *  live mount: any screen.v2 frame (records or not) that negotiated
   *  `screen-presentation.v1` or `screen-surfaces.v1`, has an admitted
   *  action host, a live action context and a live shell drawer callback.
   *  A read-only viewer's shell withholds the callback, so it never
   *  inherits geometry authority from a receipt. A primary admits both
   *  verbs; a drawer frame admits only its own close. */
  private drawerVerbs(): readonly ScreenDrawerVerb[] | null {
    if (this.shape !== "v2" || !(this.wantsPresentation || this.wantsSurfaces) ||
        !this.actions?.onScreenDrawer || !this.receipt.action_token) return null;
    return this.surfaceRole === "drawer" ? SCREEN_DRAWER_CHILD_VERBS : SCREEN_DRAWER_VERBS;
  }
  protected drawerCapable(): readonly ScreenDrawerVerb[] | false { return this.drawerVerbs() ?? false; }
  /** One validated host-local presentation request. It is never dispatched
   *  to a records service or an app action, never spends and never widens
   *  rights; malformed arguments are refused in place so the frame (and its
   *  draft) survives. A verb outside this mount's admitted subset (a drawer
   *  frame's open) closes, as on the records parser. */
  private drawerCall(request: CallRequest & { verb: ScreenDrawerVerb }): void {
    const onDrawer = this.actions?.onScreenDrawer;
    if (!this.drawerVerbs()?.includes(request.verb) || !onDrawer) { this.close(true); return; }
    const independent = this.wantsSurfaces;
    const reply = (message: ReplyMessage) => { if (!this.closed) this.port?.postMessage(message); };
    const parsed = parseScreenDrawerCall(request.verb, request.args);
    if (!parsed) {
      reply({ v: 2, op: "reply", id: request.id, ok: false, refusal: { code: "bad_args", text: "That request is not valid." } });
      return;
    }
    if (parsed.mode === "context") {
      reply({ v: 2, op: "reply", id: request.id, ok: true, data: { context: this.drawerContext } });
      return;
    }
    if (parsed.mode === "drawer" && "context" in parsed && !independent) {
      reply({ v: 2, op: "reply", id: request.id, ok: false, refusal: { code: "unavailable", text: "This app cannot pass context to a drawer here." } });
      return;
    }
    if (parsed.mode === "outlet") {
      onDrawer("outlet", undefined, independent);
      reply({ v: 2, op: "reply", id: request.id, ok: true, data: { mode: "outlet" } });
      return;
    }
    onDrawer("drawer", parsed.surface, independent, parsed.size, parsed.context);
    reply({ v: 2, op: "reply", id: request.id, ok: true, data: { mode: "drawer", surface: parsed.surface } });
  }
  private calls = 0;
  /** In-flight call continuations. Close aborts them; resume does not restart them. */
  private callRetire: AbortController[] = [];
  private slots: SlotController | null = null;
  /** CAD-1365: a media verb dispatches only for a v2 child that opted
   *  into `screen-media.v1`, on an operator-scoped mount (nonempty
   *  projected actions) holding a live action token, whose minted
   *  receipt declares this exact verb in `media.may`. Every check is
   *  host-held metadata — the frame's own fields never widen it, and a
   *  denied verb closes before any dispatch. */
  private mediaAdmits(verb: MediaVerb): boolean {
    return !this.records && this.shape === "v2" && this.wantsMedia && !!this.actions &&
      !!this.projection.actions?.length && !!this.receipt.action_token &&
      this.receipt.media?.contract === SCREEN_MEDIA_V1 &&
      this.receipt.media.may.includes(verb);
  }
  /** CAD-1365: the original download is qualified only on the same media
   *  gates as `media.read`, plus the real planner. Support is never permission. */
  private originalDownloadAdmits(): boolean {
    return this.mediaAdmits("media.read") && !!this.actions?.planner;
  }
  /** Only a v2 child with an action host; the verb set was closed by the parser. */
  protected call(request: CallRequest): void {
    const actions = this.actions;
    if (this.wantsLocale && Object.hasOwn(request.args, "presentation_locale")) { this.close(true); return; }
    // CAD-2555 — route params are the capability's alone: a frame that did not opt in never sends them.
    if (!this.wantsRouteParams && request.verb === "screen.route.patch" && Object.hasOwn(request.args, "params")) { this.close(true); return; }
    if (this.shape !== "v2" || !actions || this.calls >= CALL_QUEUE_MAX) { this.close(true); return; }
    if (request.verb === SCREEN_TEXT_ASSIST) {
      if (!this.textAssistCapable()) { this.close(true); return; }
      this.assistCall(request);
      return;
    }
    if (request.verb === SCREEN_TEXT_ASSIST_ROUTE) {
      if (!this.socialRouteCapable()) { this.close(true); return; }
      const ok = this.actions!.textAssist!.route!(request.args.record_id as string | null);
      this.port?.postMessage(ok
        ? { v: 2, op: "reply", id: request.id, ok: true, data: null }
        : { v: 2, op: "reply", id: request.id, ok: false, refusal: { code: "unavailable", text: "That navigation is unavailable." } });
      return;
    }
    // CAD-1777 / CAD-1932 — a drawer request is host-local UI, never a
    // records operation or an app action: a capable frame (records or not)
    // is answered here and never reaches the services. A non-records
    // `screen-presentation.v1` peer without that capability keeps its
    // CAD-1615 path below; any other non-records frame (no opt-in, or a
    // surfaces frame without a live action context or shell callback) is
    // refused in place.
    if (isScreenDrawerVerb(request.verb)) {
      if (this.records || this.drawerVerbs()) { this.drawerCall(request as CallRequest & { verb: ScreenDrawerVerb }); return; }
      if (!this.wantsPresentation || this.wantsSurfaces) {
        this.port?.postMessage({ v: 2, op: "reply", id: request.id, ok: false, refusal: { code: "unavailable", text: "This app cannot open a board drawer here." } });
        return;
      }
    }
    const csv = this.records && request.verb === "records.csv.preview";
    if (csv && (this.csvBusy || this.csvSlot)) { this.close(true); return; }
    if (csv) this.csvBusy = true;
    if (this.records ? !this.receipt.operations?.includes(request.verb) || !(RECORD_CALL_VERBS as readonly string[]).includes(request.verb) : !(CALL_VERBS as readonly string[]).includes(request.verb)) { this.close(true); return; }
    if (isMediaVerb(request.verb) && !this.mediaAdmits(request.verb)) { this.close(true); return; }
    // Live ad account data is available only to the primary owner screen.
    if ((request.verb === "connections.ads.report.accounts" || request.verb === "connections.ads.report.read") && (this.surfaceRole !== "primary" || this.canvasReadOnly)) {
      this.port?.postMessage({ v: 2, op: "reply", id: request.id, ok: false, refusal: { code: "forbidden", text: "This operation is unavailable." } });
      return;
    }
    this.calls++;
    const retire = new AbortController();
    this.callRetire.push(retire);
    const reply = (message: ReplyMessage, transfer: Transferable[] = []) => {
      if (this.closed) return;
      if (transfer.length === 0 && this.records && jsonBytes(message) > RECORD_REPLY_WIRE_BYTES_MAX) {
        this.port?.postMessage({ v: 2, op: "reply", id: request.id, ok: false, refusal: { code: "too_large", text: "That is too large to show." } });
      } else this.port?.postMessage(message, transfer);
    };
    void actions.call(request.verb, request.args, { showLink: url => actions.onLink(url), actionToken: this.receipt.action_token ?? undefined, signal: retire.signal, openScreenDrawer: actions.onScreenDrawer ? (surface: string) => { actions.onScreenDrawer?.("drawer", surface); return true; } : undefined, closeScreenDrawer: actions.onScreenDrawer ? () => { actions.onScreenDrawer?.("outlet"); return true; } : undefined })
      .catch((): ActionResult => ({ ok: false, refusal: { code: "failed", text: "That didn't work." } }))
      .then(result => {
        this.calls--;
        if (csv) this.csvBusy = false;
        if (this.closed) return;
        if (!result.ok) { reply({ v: 2, op: "reply", id: request.id, ok: false, refusal: result.refusal }); return; }
        if (request.verb === "media.artifact.read") {
          const payload = result.data as { bytes?: unknown; mime_type?: unknown; sha256?: unknown } | null;
          if (
            !payload ||
            !(payload.bytes instanceof ArrayBuffer) ||
            payload.bytes.byteLength < 1 ||
            payload.bytes.byteLength > MEDIA_ARTIFACT_MAX_BYTES ||
            typeof payload.mime_type !== "string" ||
            typeof payload.sha256 !== "string"
          ) {
            reply({ v: 2, op: "reply", id: request.id, ok: false, refusal: { code: "failed", text: "That media artifact is invalid." } });
            return;
          }
          reply({ v: 2, op: "reply", id: request.id, ok: true, data: payload }, [payload.bytes]);
          return;
        }
        const previewBytes = request.verb === "media.read" && request.args.kind === "preview" ? 2 * 1024 * 1024 * 4 / 3 + 1024 : 0;
        const size = jsonBytes(result.data ?? null);
        if (size > Math.max(this.records ? RECORD_REPLY_BYTES_MAX : REPLY_BYTES_MAX, previewBytes)) reply({ v: 2, op: "reply", id: request.id, ok: false, refusal: { code: "too_large", text: "That is too large to show." } });
        else {
          const admitted = this.rememberDraftAssetRefs(result.data,request.args);
          // CAD-1921: name the draft-image refs this reply made requestable, so the app can ask at
          // once instead of waiting for the next PUSH. Older receivers ignore extra reply keys; a
          // records frame (whose bridge is exact-key) never gets it, and an older host never sends it.
          reply({ v: 2, op: "reply", id: request.id, ok: true, data: result.data ?? null, ...(admitted.length && !this.records ? { asset_refs: admitted } : {}) });
        }
      })
      .finally(() => {
        const index = this.callRetire.indexOf(retire);
        if (index >= 0) this.callRetire.splice(index, 1);
      });
  }
/** Only a v2 child with an action host. At most one live slot per frame. */
  protected slot(request: SlotRequest): void {
    const actions = this.actions;
    if (this.wantsLocale && Object.hasOwn(request.args, "presentation_locale")) { this.close(true); return; }
    if (this.shape !== "v2" || !actions || (this.records ? !this.receipt.operations?.includes(request.verb) || !(RECORD_SLOT_VERBS as readonly string[]).includes(request.verb) : !(SLOT_VERBS as readonly string[]).includes(request.verb))) { this.close(true); return; }
    const csv = this.records && (request.verb === "records.csv.import" || request.verb === "records.csv.confirm");
    if (csv && (this.csvBusy || this.csvSlot !== null && this.csvSlot !== request.id)) { this.close(true); return; }
    if (csv) this.csvSlot = request.id;
    if (request.verb === ORIGINAL_DOWNLOAD_VERB && !this.originalDownloadAdmits()) { this.close(true); return; }
    // The action token comes only from the consumed mount receipt, never from the frame's args.
    const token = this.receipt.action_token ?? undefined;
    const planner: Planner = (verb, args) => actions.planner(verb, args, RECEIPT_TOKEN_VERBS.includes(verb)
      ? { actionToken: token, isCurrent: () => !this.closed && this.receipt.action_token === token } : undefined);
    this.slots ??= new SlotController(message => {
      if (message.op === "slot-state" && message.state !== "pending" && this.csvSlot === message.id) this.csvSlot = null;
      if (this.closed) return;
      if (this.records && (jsonBytes(message) > RECORD_REPLY_WIRE_BYTES_MAX || "data" in message && jsonBytes(message.data ?? null) > RECORD_REPLY_BYTES_MAX)) {
        this.port?.postMessage({ v: 2, op: "slot-state", id: message.id, state: "refused", refusal: { code: "too_large", text: "That receipt is too large to show." } });
      } else this.port?.postMessage(message);
    }, view => actions.onSlot(view), planner, this.clock);
    void this.slots.request(request);
  }
  /** Only a v2 child that opted into `screen-actions.v1` AND whose host
   *  holds a live mount action context. The alias is dispatched by the
   *  daemon against the closed declared set — the host never trusts the
   *  frame's choice. One outstanding tool call at a time. */
  private wantsTools = false;
  private wantsMedia = false;
  private wantsAudio = false;
  private wantsAudioV2 = false;
  private toolBusy = false;
  private audioBusy = false;
  private audioRetire: AbortController | null = null;
  private audioSessionRetire = new Set<AbortController>();
  private wantsWhatsAppMedia = false;
  private whatsappMediaRetire = new Set<AbortController>();
  private wantsWhatsAppTranscribe = false;
  private whatsappTranscribeRetire = new Set<AbortController>();
  protected whatsappMedia(request: WhatsAppMediaRequest): void {
    const download = this.actions?.onWhatsAppMediaDownload;
    if (!this.wantsWhatsAppMedia || !download) {
      this.close(true);
      return;
    }
    const reply = (message: WhatsAppMediaReply, transfer: Transferable[] = []) => {
      if (!this.closed) this.port?.postMessage(message, transfer);
    };
    const isSave = request.disposition === "download";
    const save = this.actions?.onWhatsAppMediaSave;
    if (isSave && !save) {
      reply({
        v: 2,
        op: "whatsapp-media-reply",
        id: request.id,
        ok: false,
        refusal: { code: "unavailable", text: "Downloads are unavailable on this screen." },
      });
      return;
    }
    if (this.whatsappMediaRetire.size >= 4) {
      reply({
        v: 2,
        op: "whatsapp-media-reply",
        id: request.id,
        ok: false,
        refusal: { code: "busy", text: "Too many downloads in progress." },
      });
      return;
    }
    const retire = new AbortController();
    this.whatsappMediaRetire.add(retire);
    void download(
      request.conversation_id,
      request.message_id,
      retire.signal,
      request.provider ?? "linked",
    )
      .catch((): WhatsAppMediaDownloadResult => ({ ok: false, refusal: { code: "failed", text: "Download failed." } }))
      .then(result => {
        this.whatsappMediaRetire.delete(retire);
        if (this.closed) return;
        if (!result.ok) {
          reply({ v: 2, op: "whatsapp-media-reply", id: request.id, ok: false, refusal: result.refusal });
          return;
        }
        if (isSave && save) {
          const fileName = result.fileName ?? fallbackWhatsAppMediaFileName(result.mimeType);
          save(result.bytes, result.mimeType, fileName);
          reply({
            v: 2,
            op: "whatsapp-media-reply",
            id: request.id,
            ok: true,
            saved: true,
            mime_type: result.mimeType,
            file_name: fileName,
            sha256: result.sha256,
          });
          return;
        }
        reply(
          {
            v: 2,
            op: "whatsapp-media-reply",
            id: request.id,
            ok: true,
            bytes: result.bytes,
            mime_type: result.mimeType,
            file_name: result.fileName,
            sha256: result.sha256,
          },
          [result.bytes],
        );
      });
  }
  protected whatsappMediaTranscribe(request: WhatsAppMediaTranscribeRequest): void {
    const transcribe = this.actions?.onWhatsAppMediaTranscribe;
    if (!this.wantsWhatsAppTranscribe || !transcribe) {
      this.close(true);
      return;
    }
    const reply = (message: WhatsAppMediaTranscribeReply) => {
      if (!this.closed) this.port?.postMessage(message);
    };
    const token = this.receipt.action_token;
    if (!token || !this.hasBaseActions()) {
      reply({
        v: 2,
        op: "whatsapp-media-transcribe-reply",
        id: request.id,
        ok: false,
        refusal: { code: "unavailable", text: "Audio transcription is unavailable on this screen." },
      });
      return;
    }
    if (this.whatsappTranscribeRetire.size >= 2) {
      reply({
        v: 2,
        op: "whatsapp-media-transcribe-reply",
        id: request.id,
        ok: false,
        refusal: { code: "busy", text: "Too many transcriptions in progress." },
      });
      return;
    }
    const retire = new AbortController();
    this.whatsappTranscribeRetire.add(retire);
    void transcribe({
      conversationId: request.conversation_id,
      messageId: request.message_id,
      provider: request.provider ?? "linked",
      ...(request.language !== undefined ? { language: request.language } : {}),
      actionToken: token,
      signal: retire.signal,
    })
      .catch((): WhatsAppMediaTranscribeResult => ({
        ok: false,
        refusal: { code: "failed", text: "Audio transcription failed." },
      }))
      .then((result) => {
        this.whatsappTranscribeRetire.delete(retire);
        if (this.closed) return;
        if (!result.ok) {
          const safeRefusal = parseActionRefusal(result.refusal) ?? {
            code: "failed",
            text: "Audio transcription failed.",
          };
          reply({
            v: 2,
            op: "whatsapp-media-transcribe-reply",
            id: request.id,
            ok: false,
            refusal: safeRefusal,
          });
          return;
        }
        const message: WhatsAppMediaTranscribeReply = {
          v: 2,
          op: "whatsapp-media-transcribe-reply",
          id: request.id,
          ok: true,
          text: result.text,
          duration_seconds: result.durationSeconds,
          sha256: result.sha256,
        };
        if (jsonBytes(message) > AUDIO_REPLY_BYTES_MAX) {
          reply({
            v: 2,
            op: "whatsapp-media-transcribe-reply",
            id: request.id,
            ok: false,
            refusal: { code: "too_large", text: "That transcript is too large to return." },
          });
          return;
        }
        reply(message);
      });
  }
  sendAudioSessionEvent(state: ScreenAudioSessionSnapshot): void {
    if (this.closed || !this.ready || this.shape !== "v2" || !this.wantsAudioV2) return;
    const parsed = parseScreenAudioSessionSnapshot(state);
    if (!parsed || jsonBytes(parsed) > AUDIO_REPLY_BYTES_MAX) return;
    const message: AudioSessionEvent = { v: 2, op: "audio-session-event", state: parsed };
    this.port?.postMessage(message);
  }
  protected audioSession(request: AudioSessionRequest): void {
    if (this.shape !== "v2" || !this.wantsAudioV2) {
      this.close(true); return;
    }
    const reply = (message: ReplyMessage) => { if (!this.closed) this.port?.postMessage(message); };
    const dispatchSession = this.actions?.audioSession;
    const token = this.receipt.action_token;
    if (!dispatchSession || !token || !this.hasBaseActions()) {
      reply({ v: 2, op: "audio-session-reply", id: request.id, ok: false, refusal: { code: "unavailable", text: "Audio capture is unavailable on this screen." } });
      return;
    }
    if (this.audioSessionRetire.size >= CALL_QUEUE_MAX) {
      this.close(true); return;
    }
    const retire = new AbortController();
    this.audioSessionRetire.add(retire);
    void dispatchSession(request, { actionToken: token, signal: retire.signal })
      .catch((): ActionResult => ({ ok: false, refusal: { code: "failed", text: "That didn't work." } }))
      .then(result => {
        this.audioSessionRetire.delete(retire);
        if (this.closed) return;
        if (!result.ok) {
          const safeRefusal = parseActionRefusal(result.refusal) ?? { code: "failed", text: "Audio session failed." };
          reply({ v: 2, op: "audio-session-reply", id: request.id, ok: false, refusal: safeRefusal });
          return;
        }
        const parsed = parseScreenAudioSessionSnapshot(result.data);
        if (!parsed) {
          reply({ v: 2, op: "audio-session-reply", id: request.id, ok: false, refusal: { code: "failed", text: "Audio session returned an invalid state." } });
          return;
        }
        if (jsonBytes(parsed) > AUDIO_REPLY_BYTES_MAX) {
          reply({ v: 2, op: "audio-session-reply", id: request.id, ok: false, refusal: { code: "too_large", text: "That transcript is too large to return." } });
          return;
        }
        reply({ v: 2, op: "audio-session-reply", id: request.id, ok: true, data: parsed });
      });
  }
  protected audio(request: AudioRequest): void {
    if (this.shape !== "v2" || !this.wantsAudio) {
      this.close(true); return;
    }
    const reply = (message: ReplyMessage) => { if (!this.closed) this.port?.postMessage(message); };
    const capture = this.actions?.captureAudio;
    const token = this.receipt.action_token;
    if (!capture || !token) {
      reply({ v: 2, op: "audio-reply", id: request.id, ok: false, refusal: { code: "unavailable", text: "Audio capture is unavailable on this screen." } });
      return;
    }
    if (this.audioBusy) {
      reply({ v: 2, op: "audio-reply", id: request.id, ok: false, refusal: { code: "conflict", text: "Audio capture is already open." } });
      return;
    }
    this.audioBusy = true;
    const retire = new AbortController();
    this.audioRetire = retire;
    void capture(request.mode, { actionToken: token, signal: retire.signal })
      .catch((): ActionResult => ({ ok: false, refusal: { code: "failed", text: "That didn't work." } }))
      .then(result => {
        if (this.audioRetire === retire) {
          this.audioRetire = null;
          this.audioBusy = false;
        }
        if (this.closed) return;
        if (!result.ok) { reply({ v: 2, op: "audio-reply", id: request.id, ok: false, refusal: result.refusal }); return; }
        const parsed = parseScreenAudioCapture(result.data);
        if (!parsed) {
          reply({ v: 2, op: "audio-reply", id: request.id, ok: false, refusal: { code: "failed", text: "Audio capture returned an invalid result." } });
          return;
        }
        if (jsonBytes(parsed) > AUDIO_REPLY_BYTES_MAX) {
          reply({ v: 2, op: "audio-reply", id: request.id, ok: false, refusal: { code: "too_large", text: "That transcript is too large to return." } });
          return;
        }
        reply({ v: 2, op: "audio-reply", id: request.id, ok: true, data: parsed });
      });
  }
  protected tool(request: ToolRequest): void {
    const actions = this.actions;
    if (this.shape !== "v2" || !this.wantsTools || !actions?.invoke || this.toolBusy) {
      this.close(true); return;
    }
    this.toolBusy = true;
    const reply = (message: ReplyMessage) => { if (!this.closed) this.port?.postMessage(message); };
    void actions.invoke(request.alias, request.input, request.request_id, request.generation_scope)
      .catch((): ActionResult => ({ ok: false, refusal: { code: "failed", text: "That didn't work." } }))
      .then(result => {
        this.toolBusy = false;
        if (!result.ok) { reply({ v: 2, op: "tool-reply", id: request.id, ok: false, refusal: result.refusal }); return; }
        const size = new TextEncoder().encode(JSON.stringify(result.data ?? null)).byteLength;
        if (size > REPLY_BYTES_MAX) reply({ v: 2, op: "tool-reply", id: request.id, ok: false, refusal: { code: "too_large", text: "That is too large to show." } });
        else reply({ v: 2, op: "tool-reply", id: request.id, ok: true, data: result.data ?? null });
      });
  }
  /** A press on the host-drawn button (the board component calls this). */
  tapSlot(token: string, trusted: boolean, pressedAt: number, input?: string): boolean {
    return !this.closed && (this.slots?.tap(token, trusted, pressedAt, input) ?? false);
  }
  /** SOC-32: admit one host-minted ref for the asset channel after a host
   *  upload slot. The ref grammar is closed; the loader still re-proves the
   *  live action token and context before returning any bytes. */
  allowAssetRef(ref: string): void {
    if (this.closed || this.shape !== "v2" || !ASSET_REF.test(ref) || this.dynamicDraftRefs.size >= 128) return;
    this.dynamicDraftRefs.add(ref);
    this.refs.add(ref);
  }
  /** The person closed the host-drawn confirm card. */
  cancelSlot(token: string): void {
    if (!this.closed) this.slots?.cancel(token);
  }
  close(report = false): void {
    this.cancelTextAssist();
    for (const retire of this.callRetire) retire.abort();
    this.callRetire = [];
    for (const retire of this.audioSessionRetire) retire.abort();
    this.audioSessionRetire.clear();
    for (const retire of this.whatsappMediaRetire) retire.abort();
    this.whatsappMediaRetire.clear();
    for (const retire of this.whatsappTranscribeRetire) retire.abort();
    this.whatsappTranscribeRetire.clear();
    this.actions?.disposeAudioSession?.();
    this.audioRetire?.abort();
    this.audioRetire = null;
    this.audioBusy = false;
    this.slots?.close();
    super.close(report);
  }
  protected accept(ready: Extract<ChildToHost, { op: "ready" }>): boolean {
    // Only the opt-ins a workspace screen can honour; the chat opt-in closes it.
    const shape = shapeOf(ready.accepts);
    if (!shape) return false;
    const accepts: readonly string[] = ready.accepts ?? [];
    const records = accepts.includes(SCREEN_RECORDS_V1);
    const wantsLocale = accepts.includes(SCREEN_LOCALE_V1);
    const wantsAudio = accepts.includes(SCREEN_AUDIO_V1);
    const wantsAudioV2 = accepts.includes(SCREEN_AUDIO_V2);
    if (wantsAudio && wantsAudioV2) return false;
    if (wantsLocale && (shape !== "v2" || !accepts.includes(SCREEN_V2))) return false;
    // CAD-2555 — the route (and so its params) exists only on a records screen.
    const wantsRouteParams = accepts.includes(SCREEN_ROUTE_PARAMS_V1);
    if (wantsRouteParams && !records) return false;
    this.wantsTextAssistRoute = accepts.includes("screen-text-assist-route.v1");
    if (this.wantsTextAssistRoute && (shape !== "v2" || records || this.projection.installation.name !== "social-content")) return false;
    if ((wantsAudio || wantsAudioV2) && (shape !== "v2" || !accepts.includes(SCREEN_V2))) return false;
    if (records !== (this.receipt.host_contract === SCREEN_RECORDS_V1) || records && (shape !== "v2" || !accepts.includes(SCREEN_V2) || wantsActions(ready.accepts) || !this.receipt.action_token || !this.actions)) return false;
    const wantsWhatsAppCompose = accepts.includes(SCREEN_WHATSAPP_COMPOSE_V1);
    if (wantsWhatsAppCompose && (!records || this.surfaceRole !== "primary" || !admitsWhatsAppComposer(this.receipt) ||
        this.projection.installation.name !== "waba" || !this.actions?.onWhatsAppCompose)) return false;
    this.wantsWhatsAppCompose = wantsWhatsAppCompose;
    this.wantsReplyAvailability = accepts.includes(SCREEN_WHATSAPP_REPLY_AVAILABILITY_V1);
    if (this.wantsReplyAvailability && !wantsWhatsAppCompose) return false;
    this.wantsReplyOverlay = accepts.includes(SCREEN_WHATSAPP_REPLY_LAYOUT_V2);
    this.wantsReplyLayout = this.wantsReplyOverlay || accepts.includes(SCREEN_WHATSAPP_REPLY_LAYOUT_V1);
    if (this.wantsReplyLayout && (!this.wantsReplyAvailability || !this.actions?.onWhatsAppReplyLayout)) return false;
    const wantsWhatsAppMedia = accepts.includes(SCREEN_WHATSAPP_MEDIA_V1);
    if (wantsWhatsAppMedia && (!records || !admitsWhatsAppMediaDownload(this.receipt) ||
        this.projection.installation.name !== "waba" || !this.actions?.onWhatsAppMediaDownload)) return false;
    this.wantsWhatsAppMedia = wantsWhatsAppMedia;
    const wantsWhatsAppPdfPreview = accepts.includes(SCREEN_WHATSAPP_PDF_PREVIEW_V1);
    if (wantsWhatsAppPdfPreview && (!records || !admitsWhatsAppMediaDownload(this.receipt) ||
        this.projection.installation.name !== "waba" || !this.actions?.onWhatsAppPdfPreview)) return false;
    this.wantsWhatsAppPdfPreview = wantsWhatsAppPdfPreview;
    const wantsWhatsAppTranscribe = accepts.includes(SCREEN_WHATSAPP_TRANSCRIBE_V1);
    if (wantsWhatsAppTranscribe && (!records || !admitsWhatsAppMediaDownload(this.receipt) ||
        this.projection.installation.name !== "waba" || !this.actions?.onWhatsAppMediaTranscribe)) return false;
    this.wantsWhatsAppTranscribe = wantsWhatsAppTranscribe;
    const wantsWhatsAppUx = accepts.includes(SCREEN_WHATSAPP_UX_V1);
    if (wantsWhatsAppUx && (!records || this.surfaceRole !== "primary" ||
        this.projection.installation.name !== "waba" || !this.actions?.onWhatsAppThreadUnread)) return false;
    this.wantsWhatsAppUx = wantsWhatsAppUx;
    this.records = records;
    this.wantsLocale = wantsLocale;
    this.wantsRouteParams = wantsRouteParams;
    this.wantsAudio = wantsAudio;
    this.wantsAudioV2 = wantsAudioV2;
    this.shape = shape;
    // Record the tool/action opt-in: the child may then send `tool` ops,
    // which only run when the host holds a live mount action context.
    this.wantsTools = wantsActions(ready.accepts);
    // Record the media opt-in: the child may then send media call verbs,
    // which still dispatch only on the receipt's declared `may` (a
   //  tool-less media mount's receipt carries no action token and its
    // calls refuse in `call`).
    this.wantsMedia = wantsMedia(ready.accepts);
    // Record the presentation opt-in: only a child that advertises it may
    // be told which surface its frame is in.
    this.wantsPresentation = accepts.includes(SCREEN_PRESENTATION_V1);
    // CAD-1777 — the newer host-owned surface push (role + modal). It
    // replaces the presentation token for packages that can draw as a
    // primary or a drawer; a frame that does not advertise it never sees
    // the message.
    this.wantsSurfaces = accepts.includes(SCREEN_SURFACES_V1);
    // CAD-2525 — canvas/readOnly ride on the surface push, never alone.
    this.wantsCanvas = this.wantsSurfaces && accepts.includes(SCREEN_CANVAS_V1);
    return true;
  }
  /** Only a v2 child, for a ref the last PUSH carried or a call reply just
   *  returned (CAD-1324); anything else closes. */
  protected asset(ref: string): void {
    if (this.shape !== "v2" || !(this.refs.has(ref) || this.dynamicDraftRefs.has(ref)) ||
        (!this.assets.has(ref) && this.assets.size >= ASSET_QUEUE_MAX)) {
      // The ref class only: a full ref names a draft, and nothing else about the request is logged.
      const kind = ref.startsWith("draft-image:") ? "draft-image" : this.refs.has(ref) ? "pushed" : "unknown";
      console.warn(`screen frame closed: asset request refused (${this.shape === "v2" ? kind : "not v2"})`);
      this.close(true); return;
    }
    if (!this.assets.has(ref)) { this.assets.add(ref); this.queue.push(ref); this.pump(); }
  }
  update(projection: ScreenPush): void {
    if (this.closed) return;
    if (projection.install_id !== this.projection.install_id || projection.digest !== this.projection.digest ||
        projection.tag !== this.projection.tag || projection.context_id !== this.projection.context_id) {
      this.close(true); return;
    }
    this.projection = projection;
    if (this.ready) this.send();
  }
  /** Advertise the mount's declared tool aliases beside the closed verbs,
   *  only to an operator-scoped (non-empty `actions`) v2 child that opted
   *  into tools on a mount that holds an action context. Advertising grants
   *  nothing: the invoke path re-proves everything per call. */
  private withToolAliases(projection: ScreenPush): ScreenPush {
    const aliases = this.receipt.tools;
    if (this.shape !== "v2" || !this.wantsTools || !this.actions?.invoke || !this.receipt.action_token ||
        !aliases?.length || !projection.actions?.length) return projection;
    return { ...projection, actions: [...projection.actions, ...aliases.filter(a => !projection.actions!.includes(a))] };
  }
  /** Advertise the media verbs this mount was minted with — only to a
   *  media-opted-in v2 child on an eligible mount (the same gates
   *  `mediaAdmits` enforces at dispatch). Media verbs are never in the
   *  generic `ACTION_VERBS` set, so a legacy or non-media frame never
   *  sees them. */
  private withMediaVerbs(projection: ScreenPush): ScreenPush {
    const may = this.receipt.media?.may ?? [];
    const advertised: string[] = may.filter(verb => this.mediaAdmits(verb) && !projection.actions?.includes(verb));
    if (this.originalDownloadAdmits() && projection.actions?.length && !projection.actions.includes(ORIGINAL_DOWNLOAD_VERB))
      advertised.push(ORIGINAL_DOWNLOAD_VERB);
    if (!advertised.length || !projection.actions?.length) return projection;
    return { ...projection, actions: [...projection.actions, ...advertised] };
  }
  private hasBaseActions(): boolean {
    return this.records ? Boolean(this.receipt.operations?.length) : Boolean(this.projection.actions?.length);
  }
  private socialRouteCapable(): boolean {
    return this.wantsTextAssistRoute && this.textAssistCapable() && this.projection.installation.name === "social-content" &&
      this.surfaceRole === "primary" && !this.records && !!this.actions?.textAssist?.route;
  }
  /** Send the negotiated shape, or close when it cannot be sent within bounds. */
  protected send(): void {
    // DSN-1: `run_receipts` is a host-derived marker, never forwarded. Any
    // value on the incoming projection is discarded first; it is set only
    // for a v2 child whose mount holds a real planner AND whose projected
    // action list already carries `run.start` (a no-action host or a
    // frame that merely forges the marker gets none). Granting nothing:
    // the slot path still validates, plans and confirms natively.
    // CAD-1447: the marker also requires the child's `screen-media.v1` opt-in —
    // the released `screen-actions.v1` SDK rejects the unknown root field.
    const hasBaseActions = this.hasBaseActions();
    const projection: ScreenPush = this.records ? { ...this.projection, actions: [...(this.receipt.operations ?? [])] } : { ...this.projection };
    if (!this.records && this.projection.installation.name === "social-content" && !this.socialRouteCapable()) delete projection.route;
    // CAD-1777 — the host-local presentation verbs are advertised beside
    // the receipt's records operations, and only to a frame that has both
    // the negotiated capability and the live shell drawer. A primary gets
    // both; a drawer frame gets only its own close. They are UI, not
    // records rights: a non-capable peer keeps exactly its old shape.
    const drawerVerbs = this.drawerVerbs();
    if (drawerVerbs) {
      const advertised = projection.actions ?? [];
      projection.actions = [...advertised, ...drawerVerbs.filter(verb => !advertised.includes(verb))];
    }
    // Presentation negotiation grants no actions. Older/other peers retain their exact shape.
    if (!this.wantsLocale || !["en", "zh-TW"].includes(projection.presentation_locale ?? "")) delete projection.presentation_locale;
    // CAD-2555 — a frame without `screen-route-params.v1` is pushed the route exactly as before.
    if (!this.wantsRouteParams && projection.route?.params) { const { params: _params, ...route } = projection.route; projection.route = route; }
    delete projection.run_receipts;
    if (!this.records && this.shape === "v2" && this.wantsMedia && this.actions?.planner && projection.actions?.includes("run.start")) {
      projection.run_receipts = 1;
    }
    // CAD-1365: `original_downloads` is host-derived the same way, and only for
    // a v2 child whose mount may read media. It grants nothing by itself.
    delete projection.original_downloads;
    delete projection.media_previews;
    delete projection.media_chat_references;
    delete projection.audio_capture;
    if (this.shape === "v2" && this.originalDownloadAdmits() && projection.actions?.length) projection.original_downloads = 1;
    if (this.shape === "v2" && this.mediaAdmits("media.read")) projection.media_previews = 1;
    if (this.shape === "v2" && this.mediaAdmits("media.chat.attach")) projection.media_chat_references = 1;
    if (this.shape === "v2" && ((this.wantsAudio && this.actions?.captureAudio) || (this.wantsAudioV2 && this.actions?.audioSession)) && this.receipt.action_token && hasBaseActions) projection.audio_capture = 1;
    const withVerbs = this.records ? projection : this.withMediaVerbs(this.withToolAliases(projection));
    if (this.textAssistCapable() && (withVerbs.actions?.length ?? 0) < 256 && !withVerbs.actions?.includes(SCREEN_TEXT_ASSIST)) {
      withVerbs.actions = [...(withVerbs.actions ?? []), SCREEN_TEXT_ASSIST];
    }
    if (this.socialRouteCapable() && (withVerbs.actions?.length ?? 0) < 256 && !withVerbs.actions?.includes(SCREEN_TEXT_ASSIST_ROUTE)) {
      withVerbs.actions = [...(withVerbs.actions ?? []), SCREEN_TEXT_ASSIST_ROUTE];
    }
    if (!this.records && this.projection.installation.name === "social-content" && !withVerbs.actions?.includes(SCREEN_TEXT_ASSIST_ROUTE)) delete withVerbs.route;
    const push = shapeFor(withVerbs, this.shape);
    if (!push) { this.close(true); return; }
    this.refs = this.shape === "v2" ? pushedAssetRefs(push) : new Set();
    if(this.shape==="v2") for(const ref of this.dynamicDraftRefs) this.refs.add(ref);
    // CAD-1777 — the host-owned surface arrives BEFORE the first projection
    // (and before every later one, deduplicated), so a primary never draws
    // list content when it is meant to draw the drawer.
    this.postSurface();
    this.port?.postMessage(push);
  }
  private rememberDraftAssetRefs(data:unknown,args:Record<string,unknown>):string[] {
    const admitted:string[]=[];
    const alias=args.alias;
    if(typeof alias!=="string"||!TOOL_ALIAS.test(alias)) return admitted;
    const values=Array.isArray((data as Record<string,unknown>|null)?.drafts)?(data as {drafts:unknown[]}).drafts:[data];
    for(const value of values){
      if(!value||typeof value!=="object"||Array.isArray(value)) continue;
      const row=value as Record<string,unknown>; const id=row.draft_id;
      if(typeof id!=="string"||!/^[A-Za-z0-9_-]{1,128}$/.test(id)) continue;
      const prefix=`draft-image:${id}:`;
      for(const ref of this.dynamicDraftRefs) if(ref.startsWith(prefix)) this.dynamicDraftRefs.delete(ref);
      if(typeof row.asset_id==="string"&&row.asset_id.length>0){
        const ref=`draft-image:${id}:${alias}`;
        if(ASSET_REF.test(ref)&&this.dynamicDraftRefs.size<128){this.dynamicDraftRefs.add(ref);admitted.push(ref);}
      }
    }
    return admitted;
  }
  private pump(): void {
    while (!this.closed && this.loading < ASSET_PARALLEL && this.queue.length) {
      const ref = this.queue.shift()!;
      this.loading++;
      void this.serveAsset(ref).finally(() => { this.loading--; this.pump(); });
    }
  }
  /** One reply per request, and none when the ref cannot be loaded now or
   *  the result breaks the image contract (the frame keeps a placeholder). */
  private async serveAsset(ref: string): Promise<void> {
    let dataUrl: string | null = null;
    try { dataUrl = await this.loadAsset(ref); } catch { dataUrl = null; }
    this.assets.delete(ref);
    if (this.closed || typeof dataUrl !== "string" || dataUrl.length > ASSET_BYTES_MAX || !ASSET_DATA_URL.test(dataUrl)) return;
    const reply: AssetReply = { v: 2, op: "asset", ref, data_url: dataUrl };
    this.port?.postMessage(reply);
  }
}
