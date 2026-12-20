import {
  isMediaVerb,
  RECORD_OPERATIONS,
  SCREEN_MEDIA_V1,
  SCREEN_RECORDS_V1,
  TOOL_ALIAS,
  type ActionResult,
  type AudioSessionRequest,
  type CallVerb,
  type GenerationScope,
  type MediaVerb,
  type ScreenAudioLanguage,
  type ScreenAudioMode,
  type ScreenDrawerSize,
  type ScreenNavigation,
  type ScreenPresentationMode,
  type ScreenSection,
  type ScreenSectionI18n,
  type TextAssistContext,
  type WhatsAppComposeProvider,
  type WhatsAppReplyBounds,
} from "./screenProtocol";
import type { WhatsAppMediaDownloadResult } from "./screenServices";
import type { WhatsAppMediaTranscribeResult } from "./whatsappMediaTranscribe";
import type { Planner, SlotView } from "./screenSlot";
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
export const ASSET_PARALLEL = 4;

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
  invoke?(alias: string, input: Record<string, unknown>, requestId: string, scope?: GenerationScope): Promise<ActionResult>;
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
export const REPLY_BYTES_MAX = 64 * 1024;
export const AUDIO_REPLY_BYTES_MAX = 256 * 1024;
export const RECORD_REPLY_BYTES_MAX = 1048576;
export const RECORD_REPLY_WIRE_BYTES_MAX = RECORD_REPLY_BYTES_MAX + 1024;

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
