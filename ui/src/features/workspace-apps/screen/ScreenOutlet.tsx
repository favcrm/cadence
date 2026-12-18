import { createContext, useContext, useEffect, useLayoutEffect, useRef, useState, type ReactNode } from "react";
import { createPortal } from "react-dom";
import { sessionHeaders } from "../../../lib/sessionKey";
import { beginPrivateOperation, onPrivateReadsPaused, privateFetch, privateReadsAllowed, privateSessionGeneration, type PrivateOperation } from "../../../lib/privateSession";
import { requestTextAssist, textAssistAvailable } from "../../../lib/textAssist";
import { admitsWhatsAppComposer, admitsWhatsAppMediaDownload, compareShellVersions, parseMount, ScreenChannel, shellVersion, type AssetLoader, type MediaChatAttach, type ScreenActions } from "./screenLifecycle";
import type { ScreenFailure, ScreenPaneState } from "./screenFailure";
import { invokeTool, revokeTool } from "./screenActions";
import { mountRefusalCode, requestScreenMount, type PreparedScreenMount } from "./screenMount";
import { type SlotView } from "./screenSlot";
import ScreenSlotLayer from "./ScreenSlotLayer";
import ScreenAudioModal from "./ScreenAudioModal";
import CustomerSharing from "./CustomerSharing";
import { createScreenAudioSession, type ScreenAudioSessionController } from "./screenAudioSession";
import { cancelPendingAudioHandoff, claimPendingAudioHandoff } from "./pendingAudioHandoff";
import { transcribeWhatsAppMedia } from "./whatsappMediaTranscribe";
import { parseDraftImageRef, parseUploadImageRef, SOCIAL_SOURCES_INVALIDATED, textAssistMatchesSelection, type ActionArgs, type ActionResult, type AudioSessionRequest, type ScreenAudioMode, type ScreenPush, type ScreenSurfaceRole } from "./screenProtocol";
import { DrawerRestorer } from "./drawerRestore";
import { SourcesInvalidator } from "./sourcesInvalidation";
import { workspaceApps } from "../workspaceApps";
import { translateUiText, useLocale } from "../../../lib/locale";
import { appliedFrameTheme, onAppliedThemeChange, type FrameTheme } from "../../../lib/theme";
import { downscaleToDataUrl } from "./screenAssets";
import { navigate, registerNavigationGuard, useHref } from "../../../lib/useLocation";
import { recordServices, object, exact, type HostCommand } from "./screenServices";
import { hydrateDisplaySession, purgeDisplayCache, withReadObservations } from "./screenDisplayCache";
import InertPreviewLayer, { type InertPreview } from "./InertPreviewLayer";
import { frameRoute, parseRoutePatch, type RoutePatch } from "./screenRoute";
import {
  consumeWorksImportFile,
  handleScreenFileDownloadMessage,
  handleScreenPdfExportMessage,
  handleScreenSubmitDocumentMessage,
  SCREEN_IMPORT_FILE_ACK_TYPE,
  SCREEN_IMPORT_FILE_TYPE,
  subscribeWorksImportFile,
  type StagedWorksImportFile,
} from "./screenFileDownload";
import { createScreenVideoExport } from "./screenVideoExport";
import { createScreenVideoEditor } from "./screenVideoEditor";
import { WorkspaceDialog } from "../WorkspaceDialog";
import { create as createDocument } from "../../documents/documentsClient";
import { readOnlyReceipt } from "./screenReadOnly";
import { RECORD_CALL_VERBS, RECORD_SLOT_VERBS, WHATSAPP_COMPOSE_HASH, type RecordCallVerb, type RecordSlotVerb, type ScreenNavigation, type ScreenRoute, type ScreenPresentationMode, type ScreenDrawerSize, type WhatsAppComposeProvider, type WhatsAppReplyBounds } from "./screenProtocol";
import type { MountReceipt } from "./screenLifecycle";
import Button from "../../../ui/Button";
import { IconThreads } from "../../../ui/icons";
import AppLoadingSurface from "../AppLoadingSurface";
import PdfOverlayDrawer from "../../canvas/PdfOverlayDrawer";
import { canvasSnapshot, closePdfOverlay, openPdfOverlay } from "../../canvas/canvasStore";
import {
  getActiveWhatsAppView,
  markWhatsAppThreadUnread,
  requestWhatsAppUnreadRefresh,
  setActiveWhatsAppView,
} from "../../app-shell/whatsappUnread";
import WhatsAppReplyComposer, {
  getWhatsAppDraftPreviews,
  subscribeWhatsAppDrafts,
  type WhatsAppReplySelection,
} from "./WhatsAppReplyComposer";

const SOCIAL_NAVIGATION: ScreenNavigation = {
  section_query: "social", default_section: "studio", sections: [{ id: "studio", label: "Studio" }],
};

/** The pane renderer: the outlet's typed failure and a retry that re-mounts
 *  this same projection without a reload. */
export type ScreenFailurePane = (failure: ScreenPaneState, retry: () => void) => ReactNode;

/** Shell-owned capability; the frame cannot invoke or supply this callback. */
export const CustomerChatLauncher = createContext<((recordId: string, isCurrent: () => boolean) => Promise<void>) | null>(null);
/** Optional Board top-bar container into which ScreenOutlet portals trusted customer actions. */
export const CustomerHeaderActionsTarget = createContext<HTMLElement | null>(null);
/** Shell-owned pre-consent + popup OAuth interceptor for `mcp.connect` calls. */
export const McpConnectInterceptor = createContext<((args: ActionArgs, signal?: AbortSignal) => Promise<ActionResult | undefined>) | null>(null);

export function CustomerChatButton({ recordId, launch }: {
  recordId: string;
  launch: (recordId: string, isCurrent: () => boolean) => Promise<void>;
}) {
  const { t } = useLocale();
  const current = useRef(false);
  const busy = useRef(false);
  const [pending, setPending] = useState(false);
  const [error, setError] = useState(false);
  useLayoutEffect(() => {
    current.current = true;
    return () => { current.current = false; };
  }, []);
  const open = async () => {
    if (busy.current) return;
    busy.current = true;
    setPending(true);
    setError(false);
    try {
      await launch(recordId, () => current.current);
    } catch {
      if (current.current) setError(true);
    } finally {
      busy.current = false;
      if (current.current) setPending(false);
    }
  };
  return <div className="wa-customer-chat-trigger">
    <Button size="sm" icon={<IconThreads size={13} />} disabled={pending} onClick={() => void open()}>
      {t(pending ? "Opening customer chat…" : "Open customer chat")}
    </Button>
    {error && <p role="alert" className="wa-customer-chat-error text-secondary text-fail">{t("Customer chat could not be opened. Please try again.")}</p>}
  </div>;
}

/** App code lives in its independently installed bundle, never in the board.
 *
 *  CAD-1777 — a PRIMARY outlet stays in its normal layout box for its whole
 *  life. When its frame asks for the drawer it mounts a separate CHILD
 *  outlet (role `drawer`) into the shell-owned fixed target, passing only
 *  its host-private action token to that child's mount request. Role is
 *  host-derived: `surfaceRole` is set by the host's own mount, never by the
 *  frame. */
function triggerFileSave(bytes: ArrayBuffer, mimeType: string, fileName: string): void {
  const url = URL.createObjectURL(new Blob([bytes], { type: mimeType }));
  try {
    const link = document.createElement("a");
    link.href = url;
    link.download = fileName;
    document.body.appendChild(link);
    try { link.click(); } finally { link.remove(); }
  } finally {
    setTimeout(() => URL.revokeObjectURL(url), 0);
  }
}

function bytesToBase64(bytes: Uint8Array): string {
  const chunk = 0x4000;
  let binary = "";
  for (let i = 0; i < bytes.length; i += chunk) {
    binary += String.fromCharCode(...bytes.subarray(i, i + chunk));
  }
  return btoa(binary);
}

export default function ScreenOutlet({ projection, fallback, renderFailure, onRefreshScope, loadAsset, actions, onMounted, onToolInvoked, onRoute, onCommand, onNavigation, onMediaAttach, onScreenDrawer, presentation, readOnly = false, allowCrmLinkage = false, allowVideoEditor = false, route, surfaceRole = "primary", drawerSurface, drawerSize, drawerTarget, parentActionToken, drawerContext, restoreDrawer, onRestoreDrawerConsumed, socialSources, socialVisit, suppressLoadingOverlay = false, onStateChange, preparedMount, audioHandoffKey }: {
  projection: ScreenPush; fallback: ReactNode;
  /** Render the specific pane for a mount failure; absent keeps `fallback`. */
  renderFailure?: ScreenFailurePane;
  /** Request an installation scope refresh when `/mount` returns a newer digest than `projection.digest`.
   *  Return `false` to decline another automatic refresh and surface the failure pane instead. */
  onRefreshScope?: (reportedDigest: string) => boolean | void;
  loadAsset?: AssetLoader;
  /** The operator's verbs for this frame (HP3); absent for a non-operator, so every `call`/`slot` closes it. */
  actions?: Pick<ScreenActions, "call" | "planner">;
  /** Called once a verified mount receipt lands (`null` when retired or failed). */
  onMounted?: (info: { hostContract: string | null } | null) => void;
  /** Refresh retained tool receipts after a successful invoke, without remounting. */
  onToolInvoked?: () => Promise<void>;
  onRoute?: (patch: RoutePatch, navigation: ScreenNavigation) => void;
  onCommand?: (command: HostCommand) => void;
  onNavigation?: (navigation: ScreenNavigation | null) => void;
  onMediaAttach?: MediaChatAttach;
  /** CAD-1615 / CAD-1777 — the shell opens and closes the board-wide
   *  drawer. `independent` is stamped by the channel from the negotiated
   *  `screen-surfaces.v1` capability: an independent open mounts a separate
   *  drawer frame in the shell's fixed overlay instead of promoting this
   *  one. */
  onScreenDrawer?: (mode: ScreenPresentationMode, surface?: string, independent?: boolean, size?: ScreenDrawerSize, context?: unknown) => void;
  /** CAD-1615 — which surface this frame is presented in (legacy). */
  presentation?: ScreenPresentationMode;
  /** CAD-2471 — the canvas's app view: the frame may only read (see
   *  screenReadOnly.ts) and runs none of the screen's tools. */
  readOnly?: boolean;
  /** The full-page shell authorizes CRM linkage for its current owner only. */
  allowCrmLinkage?: boolean;
  /** Only the current full-page operator may ask the host to probe the editor. */
  allowVideoEditor?: boolean;
  /** CAD-2471 — where this frame opens, held by its owner. Absent, the route
   *  comes from the board URL (the full-page app); present, the board URL is
   *  never consulted. */
  route?: ScreenRoute;
  /** CAD-1777 — the host-derived role of THIS outlet. */
  surfaceRole?: ScreenSurfaceRole;
  /** CAD-1777 — the closed surface idiom this drawer child draws. */
  drawerSurface?: string;
  /** CAD-2221 — the width the primary opened this child with, so a connect
   *  started here asks for that width back on return. */
  drawerSize?: ScreenDrawerSize;
  /** CAD-1777 — the shell-owned fixed overlay target a primary portals its
   *  child drawer outlet into; null while the overlay is closed. */
  drawerTarget?: HTMLElement | null;
  /** CAD-1777 — the primary's host-private action token, used ONLY for the
   *  child's private mount POST. It never reaches the child port or DOM. */
  parentActionToken?: string;
  /** SOC-55 — the bounded, non-authoritative context this host-created
   *  drawer child was opened with; readable only through the drawer child's
   *  own `screen.drawer.context` call. */
  drawerContext?: unknown;
  /** A connect that left the board asked the shell to re-open this drawer
   *  surface on return; null when it named none. A primary opens it once its
   *  frame has handshaken, so the child mount has a live token. */
  restoreDrawer?: { surface: string; size?: ScreenDrawerSize } | null;
  /** The hint was used (or the frame cannot mount): drop it from the URL. */
  onRestoreDrawerConsumed?: () => void;
  /** A host-confirmed social source save, scoped to the install/context it was made in: the
   *  primary of that very scope tells its own frame, with a data-free window message, that its
   *  source settings are stale. Another scope never receives it. */
  socialSources?: { installId: string; contextId: string; epoch: number; visit: number } | null;
  /** The current scope's visit, from the workspace's synchronous transition counter. */
  socialVisit?: number;
  /** Suppress the outlet's own loading overlay when an outer shell owns a single unified surface. */
  suppressLoadingOverlay?: boolean;
  /** Observe mount lifecycle transitions ("loading" | "ready" | "fallback") without remounting. */
  onStateChange?: (state: "loading" | "ready" | "fallback") => void;
  /** A one-use handoff for this primary outlet only; retries still request a fresh mount. */
  preparedMount?: PreparedScreenMount;
  /** CAD-3142: optional host-initiated audio handoff key claimed once an editable mount is ready. */
  audioHandoffKey?: string;
}) {
  const { t, locale } = useLocale();
  const customerChat = useContext(CustomerChatLauncher);
  const interceptMcpConnect = useContext(McpConnectInterceptor);
  const mcpConnectRef = useRef(interceptMcpConnect);
  mcpConnectRef.current = interceptMcpConnect;
  const presentationLocale = useRef(locale);
  presentationLocale.current = locale;
  const assistSurface = useRef({ readOnly, surfaceRole, presentation });
  assistSurface.current = { readOnly, surfaceRole, presentation };
  const href = useHref();
  const navigationCallbacks = useRef({ onMounted, onRoute, onCommand, onNavigation, onMediaAttach, onScreenDrawer, href, route });
  useLayoutEffect(() => {
    navigationCallbacks.current = { onMounted, onRoute, onCommand, onNavigation, onMediaAttach, onScreenDrawer, href, route };
  }, [onMounted, onRoute, onCommand, onNavigation, onMediaAttach, onScreenDrawer, href, route]);
  const mounted = useRef<MountReceipt | null>(null);
  const decorate = (p: ScreenPush, receipt: MountReceipt): ScreenPush => receipt.host_contract === "screen-records.v1" ? withReadObservations({ ...p, presentation_locale: presentationLocale.current, route: frameRoute(receipt.navigation, receipt.tag, navigationCallbacks.current), actions: receipt.operations ?? [] }, receipt.display_scope_key!, receipt.operations ?? []) : {
    ...p, presentation_locale: presentationLocale.current,
    ...(p.installation.name === "social-content" && primary && !readOnly && onRoute
      ? { route: frameRoute(SOCIAL_NAVIGATION, receipt.tag, navigationCallbacks.current) } : {}),
  };
  const container = useRef<HTMLDivElement>(null);
  const channel = useRef<ScreenChannel | null>(null);
  const latest = useRef(projection);
  const retireSelection = useRef<() => void>(() => {});
  latest.current = projection;
  const loader = useRef(loadAsset);
  loader.current = loadAsset;
  const acting = useRef(actions);
  acting.current = actions;
  const toolInvoked = useRef(onToolInvoked);
  toolInvoked.current = onToolInvoked;
  const [preview, setPreview] = useState<InertPreview | null>(null);
  const [remoteImages, setRemoteImages] = useState<string[]>([]);
  const [slot, setSlot] = useState<SlotView | null>(null);
  const [whatsappReply, setWhatsAppReply] = useState<{
    revision: number;
    selection: WhatsAppReplySelection;
    bounds?: WhatsAppReplyBounds | null;
    inset?: { px: number; seq: number };
  } | null>(null);
  const whatsappRevision = useRef(0);
  const [link, setLink] = useState<string | null>(null);
  const [editorLink, setEditorLink] = useState<string | null>(null);
  const [audioModal, setAudioModal] = useState<{
    key: number;
    mode: ScreenAudioMode;
    actionToken: string;
    signal: AbortSignal;
    resolve: (result: ActionResult) => void;
  } | null>(null);
  const audioKeyRef = useRef(0);
  const [screenPdfOverlay, setScreenPdfOverlay] = useState<{
    title: string;
    bytes: ArrayBuffer | null;
    mime: string;
    fileName?: string;
    loading: boolean;
    error: string | null;
  } | null>(null);
  const pdfPreviewAbortRef = useRef<AbortController | null>(null);
  const pdfPreviewSeqRef = useRef(0);
  const [state, setState] = useState<"loading" | "ready" | "fallback">("loading");
  const stateChangeRef = useRef(onStateChange);
  stateChangeRef.current = onStateChange;
  useEffect(() => { stateChangeRef.current?.(state); }, [state]);
  const inlineAudioRef = useRef<ScreenAudioSessionController | null>(null);
  const audioHandoffKeyRef = useRef(audioHandoffKey);
  audioHandoffKeyRef.current = audioHandoffKey;
  useEffect(() => {
    if (state !== "ready" || readOnly || !audioHandoffKey) return;
    const handoff = claimPendingAudioHandoff(audioHandoffKey);
    if (handoff) void inlineAudioRef.current?.startWithStream(handoff);
  }, [state, readOnly, audioHandoffKey, route]);
  // The board's applied pick, carried on the frame URL: a sandboxed frame is
  // its own document and never sees the board's `data-theme`. A later change is
  // pushed to the live frame (see the effect below) — never a re-mount, which
  // would discard whatever the operator had typed.
  const [frameTheme, setFrameTheme] = useState<FrameTheme | null>(() => appliedFrameTheme());
  // Read by the frame's load handler: a pick that changed while the document
  // was still parsing must still land once the listener exists.
  const frameThemeRef = useRef<FrameTheme | null>(frameTheme);
  useEffect(() => onAppliedThemeChange(setFrameTheme), []);
  const [failure, setFailure] = useState<ScreenPaneState | null>(null);
  const [attempt, setAttempt] = useState(0);
  const autoRemountRef = useRef<{ scope: string; at: number } | null>(null);
  const refreshScopeRef = useRef(onRefreshScope);
  refreshScopeRef.current = onRefreshScope;
  const refreshedDigestRef = useRef<string | null>(null);
  const hiddenRetriedRef = useRef<string | null>(null);
  /** Retry re-mounts the same projection: the effect's scope identity is
   *  unchanged, so only the attempt counter rebuilds the frame. */
  const retry = () => {
    refreshedDigestRef.current = null;
    hiddenRetriedRef.current = null;
    setFailure(null);
    setState("loading");
    setAttempt(value => value + 1);
  };
  // CAD-1777 — the primary's own record of the independent drawer it asked
  // the shell to open, and the shell-private action token for the child's
  // mount POST (never rendered, never sent over a port).
  const [overlay, setOverlay] = useState<string | null>(null);
  const [overlayContext, setOverlayContext] = useState<unknown>(null);
  const [overlaySize, setOverlaySize] = useState<ScreenDrawerSize | undefined>(undefined);
  const overlayRef = useRef<string | null>(null);
  overlayRef.current = overlay;
  const actionTokenRef = useRef<string | null>(null);
  const hadDrawerTarget = useRef(false);
  // A drawer outlet is the child of a primary mount; it never opens another.
  const primary = surfaceRole === "primary";
  const videoExportAllowed = useRef(false);
  videoExportAllowed.current = primary && !readOnly && projection.installation.name === "video-studio";
  const videoEditorAllowed = useRef(false);
  videoEditorAllowed.current = primary && !readOnly && allowVideoEditor && projection.installation.name === "video-studio";
  // The one place the two overlay verbs act. Kept in a ref so the mount
  // effect (scoped to the frame identity) always calls the current
  // callbacks without restarting the frame.
  const drawerApi = useRef<{ open: (surface: string, size?: ScreenDrawerSize, context?: unknown) => void; close: () => void }>({ open: () => {}, close: () => {} });
  drawerApi.current = {
    open: (surface: string, size?: ScreenDrawerSize, context?: unknown) => {
      if (!primary) return;
      const shell = navigationCallbacks.current.onScreenDrawer;
      // No live shell drawer target: never leave a local "open" state with
      // nothing to show. The frame keeps its normal list.
      if (!shell) return;
      setOverlay(surface);
      setOverlayContext(context ?? null);
      setOverlaySize(size);
      shell("drawer", surface, true, size);
    },
    close: () => {
      setOverlay(null);
      setOverlayContext(null);
      setOverlaySize(undefined);
      navigationCallbacks.current.onScreenDrawer?.("outlet", undefined, true);
    },
  };
  // CAD-1615 — the surface the shell presents this frame in reaches the
  // child over the same port. The host owns the geometry; the child draws
  // its surface there.
  useEffect(() => {
    if (!presentation) return;
    channel.current?.present(presentation);
  }, [presentation, state]);
  // CAD-1777 — the host-owned role/modal state. A primary is modal while
  // its own child overlay is open; a drawer hosts no overlay.
  useEffect(() => {
    channel.current?.surface(surfaceRole, primary && overlay !== null, primary ? undefined : drawerSurface);
  }, [surfaceRole, primary, overlay, state]);
  useLayoutEffect(() => {
    retireSelection.current();
    channel.current?.cancelTextAssist();
    setEditorLink(null);
  }, [readOnly, surfaceRole, presentation, allowVideoEditor]);
  // SOC-55 — the drawer child's own open context. It is host-local data,
  // never authority; a closed/reopened drawer gets a new mount and a fresh
  // value.
  useEffect(() => {
    channel.current?.setDrawerContext(drawerContext ?? null);
  }, [drawerContext, state]);
  // The shell closed the overlay (scrim, Escape, route loss): drop the
  // child. Only a target that was really attached and then removed counts,
  // so the first open does not clear itself while the shell renders it.
  useEffect(() => {
    if (drawerTarget) { hadDrawerTarget.current = true; return; }
    if (hadDrawerTarget.current) { hadDrawerTarget.current = false; setOverlay(null); setOverlayContext(null); setOverlaySize(undefined); }
  }, [drawerTarget]);
  const scope = JSON.stringify([projection.install_id, projection.digest, projection.tag, projection.context_id, allowCrmLinkage, allowVideoEditor]);
  const latestScope = useRef(scope);
  latestScope.current = scope;
  // A connect that left the board returns with the surface it was started from. The hint is
  // taken only once a primary frame is READY and can actually open the drawer: a first mount
  // that fails keeps it for the retry, and the ready mount opens it exactly once. Nothing is
  // latched or consumed while loading or after a failure.
  const restorer = useRef<{ scope: string; restore: DrawerRestorer } | null>(null);
  if (restorer.current?.scope !== scope) restorer.current = { scope, restore: new DrawerRestorer(scope) };
  useEffect(() => {
    if (!primary || state !== "ready" || !navigationCallbacks.current.onScreenDrawer) return;
    const open = restorer.current?.restore.take(state, restoreDrawer ?? null);
    if (!open) return;
    drawerApi.current.open(open.surface, open.size);
    onRestoreDrawerConsumed?.();
  }, [primary, restoreDrawer, state, scope, onRestoreDrawerConsumed]);
  // A social source save confirmed by the host (including one whose drawer child has already
  // gone) tells the PRIMARY frame of that same install/context that its source settings are
  // stale. The hint is data-free and parent-scoped, the way the applied theme reaches a frame:
  // it is fenced to its own scope (another install/context drops it and reads fresh on mount)
  // and held until that primary is ready with a live window, then delivered once.
  const invalidator = useRef<SourcesInvalidator | null>(null);
  invalidator.current ??= new SourcesInvalidator();
  const sourcesHint = socialSources
    ? { scope: `${socialSources.installId}:${socialSources.contextId}`, epoch: socialSources.epoch, visit: socialSources.visit }
    : null;
  const ownSourcesScope = `${projection.install_id}:${projection.context_id}`;
  const ownSourcesVisit = socialVisit ?? 0;
  useEffect(() => {
    if (!primary) return;
    const frame = container.current?.querySelector("iframe");
    const next = invalidator.current!.take({ state, ownScope: ownSourcesScope, ownVisit: ownSourcesVisit, hint: sourcesHint, liveWindow: !!frame?.contentWindow });
    if (next === null || !frame?.contentWindow) return;
    frame.contentWindow.postMessage({ type: SOCIAL_SOURCES_INVALIDATED }, "*");
  }, [primary, state, ownSourcesScope, ownSourcesVisit, sourcesHint?.scope, sourcesHint?.epoch, sourcesHint?.visit]);
  useLayoutEffect(() => {
    const generation = privateSessionGeneration();
    const controller = new AbortController();
    const unsubscribe = onPrivateReadsPaused(() => { setEditorLink(null); controller.abort(); });
    let operation: PrivateOperation | null = null;
    try {
      operation = beginPrivateOperation(controller.signal);
    } catch {
      unsubscribe();
      return;
    }
    if (operation === null) return;
    const session = operation;
    let retired = false;
    let owned: ScreenChannel | null = null;
    let activeFrameWindow: Window | null = null;
    let timer: ReturnType<typeof setTimeout> | undefined;
    let handshakeWaiting = false;
    let hiddenRetryCleanup: (() => void) | null = null;
    let stopHandshakeWait = () => {
      handshakeWaiting = false;
      clearTimeout(timer);
      timer = undefined;
    };
    // The live mount's action token, held host-side for invoke relay and
    // revoked on teardown so a stale mount's handle cannot be reused.
    let actionToken: string | null = null;
    const releaseActionToken = () => {
      const token = actionToken;
      actionToken = null;
      if (token && generation === privateSessionGeneration() && privateReadsAllowed()) void revokeTool(token);
    };
    let selectionSeq = 0;
    let selectedReceipt: { id: string; revision: number; receipt: string; expires: number } | null = null;
    let cleared = false;
    let selectionExposed = false;
    let selectionPending: { id: string; promise: Promise<{ receipt: string; revision: number; expires: number } | null> } | null = null;
    let routePermit: { id: string; before: string | null } | null = null;
    const selectionPost = async (selection: { kind: "minutes_record"; record_id: string } | { kind: "social_draft"; draft_id: string } | null) => {
      if (selection) selectionExposed = true;
      const seq = ++selectionSeq;
      const response = await privateFetch("/api/text-assist/selection", {
        method: "POST", credentials: "same-origin", cache: "no-store",
        headers: { ...sessionHeaders(), "Content-Type": "application/json", "X-Cadence-Board": "1" },
        body: JSON.stringify({ action_token: actionToken, selection_seq: seq, selection }),
      }, session);
      if (seq !== selectionSeq || !isCurrent()) return null;
      if (selection === null) { if (response.status === 204) cleared = true; return null; }
      if (response.status !== 200) return null;
      const body: unknown = await response.json();
      if (seq !== selectionSeq || !isCurrent() || !object(body) || typeof body.selection_receipt !== "string" || !body.selection_receipt ||
          !Number.isSafeInteger(body.revision) || typeof body.expires_at !== "number" || body.expires_at * 1000 <= Date.now()) return null;
      return { receipt: body.selection_receipt, revision: body.revision as number, expires: body.expires_at };
    };
    const clearSelection = () => {
      routePermit = null;
      selectionPending = null;
      selectedReceipt = null;
      cleared = false;
      owned?.cancelTextAssist();
      const exposed = selectionExposed;
      selectionExposed = false;
      if (exposed && actionToken && isCurrent()) void selectionPost(null).catch(() => {});
      else ++selectionSeq;
    };
    retireSelection.current = clearSelection;
    let inlineAudio: ScreenAudioSessionController | null = null;
    let services: ReturnType<typeof recordServices> | null = null;
    const isCurrent = () => !retired && !controller.signal.aborted && !session.signal.aborted && privateReadsAllowed() && generation === privateSessionGeneration() && latestScope.current === scope;
    let releaseLeaveGuard: (() => void) | null = null;
    let frameUnsaved = false;
    let composerUnsaved = false;
    const warnBeforeUnload = (event: BeforeUnloadEvent) => {
      if (!releaseLeaveGuard || !isCurrent() || owned !== channel.current) return;
      event.preventDefault();
      event.returnValue = "";
    };
    const clearLeaveGuard = () => {
      releaseLeaveGuard?.();
      releaseLeaveGuard = null;
      window.removeEventListener("beforeunload", warnBeforeUnload);
    };
    const updateLeaveGuard = () => {
      if (!frameUnsaved && !composerUnsaved) { clearLeaveGuard(); return; }
      if (releaseLeaveGuard) return;
      releaseLeaveGuard = registerNavigationGuard(() => !isCurrent() || channel.current !== owned ||
        window.confirm(translateUiText("You have unsaved changes. Leave this page and discard your local edits?", presentationLocale.current)));
      window.addEventListener("beforeunload", warnBeforeUnload);
    };
    const command = (c: HostCommand) => {
      if (!isCurrent() || !mounted.current) return;
      if (c.operation === "screen.route.patch") {
        const nav = mounted.current.navigation;
        const patch = nav ? parseRoutePatch(c.args, nav) : null;
        if (!nav || !patch || !navigationCallbacks.current.onRoute) throw new Error("Unsupported screen route");
        if (latest.current.installation.name === "meeting-minutes" && patch.record_id && patch.record_id !== frameRoute(nav, mounted.current.tag, navigationCallbacks.current).record_id) {
          const permit = routePermit;
          routePermit = null;
          const frame = container.current?.querySelector("iframe");
          if (!permit || permit.id !== patch.record_id || permit.before !== frameRoute(nav, mounted.current.tag, navigationCallbacks.current).record_id ||
              !frame || !document.hasFocus() || document.visibilityState !== "visible" || document.activeElement !== frame) throw new Error("Navigation requires user activation");
        }
        navigationCallbacks.current.onRoute(patch, nav);
      } else if (c.operation === "screen.preview.show") {
        const a = c.args;
        const anchor = a.anchor;
        if (!exact(a, ["preview_id", "document", "anchor", "mode"]) || typeof a.preview_id !== "string" || !/^[A-Za-z0-9_-]{1,128}$/.test(a.preview_id) || typeof a.document !== "string" || new TextEncoder().encode(a.document).byteLength > 49152 || a.mode !== "draft" && a.mode !== "saved" || anchor !== "footer" && (!object(anchor) || Object.keys(anchor).sort().join() !== "h,w,x,y" || ![anchor.x, anchor.y].every(n => typeof n === "number" && Number.isFinite(n) && Math.abs(n) <= 16384) || ![anchor.w, anchor.h].every(n => typeof n === "number" && Number.isFinite(n) && n >= 0 && n <= 16384))) throw new Error("Invalid preview command");
        setPreview({ id: a.preview_id, document: a.document, anchor: anchor as InertPreview["anchor"], mode: a.mode });
      } else if (c.operation === "screen.preview.clear") {
        if (!exact(c.args, ["preview_id"]) || typeof c.args.preview_id !== "string") throw new Error("Invalid preview clear");
        setPreview(p => p?.id === c.args.preview_id ? null : p);
      } else if (["smtp.manage", "chat.campaign.open", "chat.campaign.brief", "chat.whatsapp.open", "chat.whatsapp.brief", "connections.connect"].includes(c.operation)) {
        if (!navigationCallbacks.current.onCommand) throw new Error("Host command unavailable");
        navigationCallbacks.current.onCommand(c);
      } else throw new Error("Unsupported host command");
    };
    setState("loading");
    setFailure(null);
    setSlot(null); setLink(null); setEditorLink(null); setPreview(null); setRemoteImages([]); setAudioModal(null);
    setWhatsAppReply(null);
    // A new frame identity cannot keep the old identity's drawer.
    setOverlay(null);
    setOverlaySize(undefined);
    const fail = (why: ScreenPaneState) => {
      stopHandshakeWait();
      clearLeaveGuard();
      inlineAudio?.dispose();
      inlineAudioRef.current = null;
      if (audioHandoffKeyRef.current) cancelPendingAudioHandoff(audioHandoffKeyRef.current);
      pdfPreviewAbortRef.current?.abort();
      pdfPreviewAbortRef.current = null;
      setScreenPdfOverlay(null);
      if (navigationCallbacks.current.route !== undefined) closePdfOverlay();
      if (!isCurrent()) return;
      setFailure(why);
      services?.retire();
      mounted.current = null;
      navigationCallbacks.current.onMounted?.(null);
      navigationCallbacks.current.onNavigation?.(null);
      setPreview(null);
      setSlot(null);
      setEditorLink(null);
      setAudioModal(null);
      setState("fallback");
      setOverlay(null);
      setOverlaySize(undefined);
      if (overlayRef.current !== null) navigationCallbacks.current.onScreenDrawer?.("outlet", undefined, true);
      const retryableWhileHidden = why.kind === "handshake_timeout" || why.kind === "frame_unavailable" ||
        (why.kind === "refused" && (why.status === 0 || why.status >= 500));
      if (
        retryableWhileHidden &&
        hiddenRetriedRef.current !== scope &&
        typeof document !== "undefined" &&
        document.visibilityState === "hidden" &&
        hiddenRetryCleanup === null
      ) {
        const onReturnVisible = () => {
          if (document.visibilityState === "hidden") return;
          hiddenRetryCleanup?.();
          hiddenRetryCleanup = null;
          if (!isCurrent() || hiddenRetriedRef.current === scope) return;
          hiddenRetriedRef.current = scope;
          setFailure(null);
          setState("loading");
          setAttempt(value => value + 1);
        };
        document.addEventListener("visibilitychange", onReturnVisible);
        hiddenRetryCleanup = () => document.removeEventListener("visibilitychange", onReturnVisible);
      }
    };
    let videoExportReady = false;
    const videoExportMessage = createScreenVideoExport(controller.signal, () =>
      isCurrent() && videoExportReady && videoExportAllowed.current &&
      mounted.current?.host_contract === "screen-records.v1" &&
      !!mounted.current.action_token, triggerFileSave,
    );
    const videoEditorMessage = createScreenVideoEditor({
      installId: projection.install_id,
      signal: controller.signal,
      current: () => isCurrent() && videoExportReady && !!owned && channel.current === owned && !!mounted.current,
      available: () => videoEditorAllowed.current,
      show: setEditorLink,
    });
    const onMessage = (event: MessageEvent) => {
      if (videoEditorMessage(event, activeFrameWindow)) return;
      if (videoExportMessage(event, activeFrameWindow)) return;
      if (handleScreenFileDownloadMessage(event, activeFrameWindow, isCurrent, triggerFileSave)) return;
      if (
        handleScreenPdfExportMessage(event, activeFrameWindow, isCurrent, async (parsed) => {
          const response = await privateFetch(
            "/api/screen-pdf",
            {
              method: "POST",
              credentials: "same-origin",
              cache: "no-store",
              signal: controller.signal,
              headers: { "Content-Type": "application/json", "X-Cadence-Board": "1", ...sessionHeaders() },
              body: JSON.stringify({
                html: parsed.html,
                ...(parsed.paper ? { paper: parsed.paper } : {}),
              }),
            },
            session,
          );
          if (!response.ok) {
            const payload = (await response.json().catch(() => null)) as { error?: { message?: string } | string; message?: string } | null;
            const detail =
              (typeof payload?.error === "object" ? payload.error?.message : payload?.error) ??
              payload?.message ??
              `HTTP ${response.status}`;
            throw new Error(`PDF export failed: ${detail}`);
          }
          const ct = response.headers.get("Content-Type")?.split(";", 1)[0]?.trim().toLowerCase() ?? "";
          if (ct !== "application/pdf") {
            throw new Error("Unexpected PDF response type.");
          }
          const bytes = await response.arrayBuffer();
          if (bytes.byteLength === 0) {
            throw new Error("Received empty PDF response.");
          }
          if (!isCurrent()) return;
          triggerFileSave(bytes, "application/pdf", parsed.fileName);
        })
      ) {
        return;
      }
      if (
        handleScreenSubmitDocumentMessage(event, activeFrameWindow, isCurrent, async (parsed) => {
          if (readOnly) {
            throw new Error("Document submission is unavailable in read-only mode.");
          }
          let contentBase64: string;
          if (parsed.kind === "pdf") {
            const response = await privateFetch(
              "/api/screen-pdf",
              {
                method: "POST",
                credentials: "same-origin",
                cache: "no-store",
                signal: controller.signal,
                headers: { "Content-Type": "application/json", "X-Cadence-Board": "1", ...sessionHeaders() },
                body: JSON.stringify({
                  html: parsed.html,
                  ...(parsed.paper ? { paper: parsed.paper } : {}),
                }),
              },
              session,
            );
            if (!response.ok) {
              const payload = (await response.json().catch(() => null)) as { error?: { message?: string } | string; message?: string } | null;
              const detail =
                (typeof payload?.error === "object" ? payload.error?.message : payload?.error) ??
                payload?.message ??
                `HTTP ${response.status}`;
              throw new Error(`PDF export failed: ${detail}`);
            }
            const ct = response.headers.get("Content-Type")?.split(";", 1)[0]?.trim().toLowerCase() ?? "";
            if (ct !== "application/pdf") {
              throw new Error("Unexpected PDF response type.");
            }
            const bytes = await response.arrayBuffer();
            if (bytes.byteLength === 0) {
              throw new Error("Received empty PDF response.");
            }
            contentBase64 = bytesToBase64(new Uint8Array(bytes));
          } else {
            contentBase64 = bytesToBase64(new Uint8Array(parsed.bytes));
          }
          const created = await createDocument({
            title: parsed.title,
            label: parsed.label,
            kind: parsed.kind,
            contentBase64,
            submit: parsed.submit,
          });
          if (!created.ok) {
            throw new Error(created.failure.message || "Could not create document.");
          }
          return { id: created.value.file.id, stage: created.value.document.stage };
        })
      ) {
        return;
      }
      owned?.receive(event);
    };
    window.addEventListener("message", onMessage);
    void (async () => {
      let pending: ScreenFailure = { kind: "frame_unavailable" };
      try {
        const current = latest.current;
        let mountReceipt = primary && !readOnly && !parentActionToken && !route
          ? preparedMount?.take(current, session) ?? null
          : null;
        if (!mountReceipt) {
          const response = await requestScreenMount({
            installId: current.install_id,
            tag: current.tag,
            appName: current.installation.name,
            contextId: current.context_id,
            parentActionToken,
          }, session);
          if (!response.ok) {
            if ([401, 403].includes(response.status)) purgeDisplayCache();
            pending = { kind: "refused", status: response.status, code: mountRefusalCode(await response.json().catch(() => null)) };
            throw new Error("Screen mount refused");
          }
          mountReceipt = parseMount(await response.json(), current.tag);
        }
        const receipt = mountReceipt && readOnly ? readOnlyReceipt(mountReceipt) : mountReceipt;
        if (!receipt) { pending = { kind: "invalid_receipt" }; throw new Error("Invalid screen mount receipt"); }
        session.assertCurrent();
        actionToken = receipt.action_token ?? null;
        if (receipt.host_contract === "screen-records.v1" && (receipt.install_id !== current.install_id || receipt.context_id !== current.context_id || receipt.digest !== current.digest)) {
          if (
            receipt.install_id === current.install_id &&
            receipt.context_id === current.context_id &&
            typeof receipt.digest === "string" &&
            receipt.digest !== current.digest &&
            refreshScopeRef.current
          ) {
            const refreshKey = JSON.stringify([scope, receipt.digest]);
            if (refreshedDigestRef.current !== refreshKey) {
              refreshedDigestRef.current = refreshKey;
              if (refreshScopeRef.current(receipt.digest) !== false) {
                releaseActionToken();
                retired = true;
                return;
              }
            }
          }
          pending = { kind: "invalid_receipt" };
          throw new Error("Screen receipt scope changed");
        }
        if (receipt.min_shell && compareShellVersions(receipt.min_shell, shellVersion) > 0) {
          releaseActionToken();
          fail({ kind: "needs_host_update", required: receipt.min_shell, current: shellVersion });
          return;
        }
        if (!isCurrent() || !container.current) return;
        mounted.current = receipt;
        const crmLinkage = allowCrmLinkage && primary && !readOnly && current.installation.name === "waba" &&
          receipt.host_contract === "screen-records.v1" && receipt.operations?.includes("records.show") &&
          receipt.operations.includes("records.update");
        navigationCallbacks.current.onMounted?.({ hostContract: receipt.host_contract ?? null });
        if (receipt.host_contract === "screen-records.v1") {
          await hydrateDisplaySession(receipt.display_session_key!, receipt.operations);
          session.assertCurrent();
          if (!isCurrent() || !container.current) return;
          setRemoteImages(receipt.remote_images ?? []);
          services = recordServices(receipt, JSON.stringify([current.install_id, current.context_id]), {
            current: isCurrent,
            ...(crmLinkage ? { crmNavigation: {
              location: () => isCurrent() && mounted.current === receipt &&
                /^\/apps\/waba\/?$/.test(location.pathname) && !navigationCallbacks.current.route &&
                frameRoute(receipt.navigation, receipt.tag, navigationCallbacks.current).section === "inbox"
                ? location.pathname + location.search : null,
              open: (href: string) => {
                navigate(href);
                return location.pathname + location.search === href;
              },
            } } : {}),
            ...(mcpConnectRef.current
              ? {
                  onMcpConnect: (args, signal) =>
                    mcpConnectRef.current ? mcpConnectRef.current(args, signal) : Promise.resolve(undefined),
                }
              : {}),
            command,
            refused: reason => {
              if (
                reason?.status === 403 &&
                reason.code === "screen_access_denied" &&
                isCurrent() &&
                privateReadsAllowed()
              ) {
                const now = Date.now();
                const prev = autoRemountRef.current;
                if (!prev || prev.scope !== scope || now - prev.at >= 30_000) {
                  autoRemountRef.current = { scope, at: now };
                  retired = true;
                  stopHandshakeWait();
                  owned?.close();
                  retry();
                  return;
                }
              }
              owned?.close(true);
            },
          });
        }
        let selectedWhatsApp: { conversationId: string; provider: WhatsAppComposeProvider } | null = null;
        const whatsappUxEnabled = primary && !readOnly && current.installation.name === "waba";
        const composeServices = primary && !readOnly && current.installation.name === "waba" && admitsWhatsAppComposer(receipt)
          ? services : null;
        const mediaDownloadServices = current.installation.name === "waba" && admitsWhatsAppMediaDownload(receipt)
          ? services : null;
        const composeCurrent = () => isCurrent() && !!owned && channel.current === owned && mounted.current === receipt &&
          frameRoute(receipt.navigation, receipt.tag, navigationCallbacks.current).section === "inbox";
        const selectWhatsApp = (conversationId: string | null, nomination: number | null, provider: WhatsAppComposeProvider = "linked") => {
          if (!composeServices || !isCurrent() || !owned || channel.current !== owned) return;
          if (conversationId === null && selectedWhatsApp === null) return;
          if (selectedWhatsApp?.conversationId === conversationId && selectedWhatsApp?.provider === provider) return;
          selectedWhatsApp = composeCurrent() && conversationId !== null ? { conversationId, provider } : null;
          setActiveWhatsAppView(
            selectedWhatsApp
              ? { installId: current.installation.install_id, conversationId: selectedWhatsApp.conversationId }
              : null,
          );
          const revision = ++whatsappRevision.current;
          composerUnsaved = false;
          updateLeaveGuard();
          owned.whatsappComposeState(false, false);
          if (!selectedWhatsApp) { setWhatsAppReply(null); return; }
          const selected = selectedWhatsApp;
          const currentSelection = () => composeCurrent() && revision === whatsappRevision.current;
          setWhatsAppReply({
            revision,
            selection: {
              conversationId: selected.conversationId,
              actionToken: receipt.action_token!,
              provider: selected.provider,
              receiptScope: `${generation}:${scope}`,
              services: composeServices,
              current: currentSelection,
              draftScope: current.installation.install_id,
              preserveTextDrafts: owned.whatsappUx,
              announceOutboundEcho: owned.whatsappUx ? echo => {
                if (currentSelection()) owned?.whatsappOutboundEcho(echo);
              } : undefined,
              onSentRefreshUnread: () => {
                requestWhatsAppUnreadRefresh(current.installation.install_id);
              },
              announceAvailability: nomination === null ? undefined : state => {
                if (currentSelection()) owned?.whatsappReplyAvailability(nomination, state);
              },
              announceInset: nomination !== null && owned.whatsappReplyOverlay ? px => {
                return currentSelection() ? owned?.whatsappReplyInset(nomination, px) : undefined;
              } : undefined,
              announce: (dirty, refresh = false) => {
                if (!currentSelection()) return;
                const changed = composerUnsaved !== dirty;
                composerUnsaved = dirty;
                updateLeaveGuard();
                if (changed || refresh) owned?.whatsappComposeState(dirty, refresh);
              },
            },
          });
        };
        const frame = document.createElement("iframe");
        frame.title = current.installation.title;
        frame.setAttribute("sandbox", "allow-scripts");
        frame.referrerPolicy = "no-referrer";
        frame.style.cssText = "display:block;width:100%;height:100%;border:0;min-height:0";
        // The frame URL is what survives a restart or a reload, so the pick
        // rides there too: a cap minted before the theme existed still gets
        // the right document. `system` stays query-less (the OS decides).
        // Read it now, not from this effect's render: a pick that changed while
        // the mount request was pending must not mint the old theme.
        const mountedTheme = appliedFrameTheme();
        const mountQuery = new URLSearchParams();
        mountQuery.set("inline", "1");
        const socialRouteOffered = primary && !readOnly && current.installation.name === "social-content" &&
          Boolean(receipt.action_token && navigationCallbacks.current.onRoute);
        if (socialRouteOffered) mountQuery.set("text_assist_route", "1");
        if (mountedTheme) mountQuery.set("theme", mountedTheme);
        if (composeServices) {
          mountQuery.set("wa_compose_availability", "1");
          mountQuery.set("wa_compose_layout", "1");
          mountQuery.set("wa_compose_inset_ack", "1");
        }
        if (mediaDownloadServices) {
          mountQuery.set("wa_media_download", "1");
          mountQuery.set("wa_pdf_preview", "1");
          if (!readOnly && actionToken) mountQuery.set("wa_media_transcribe", "1");
        }
        if (whatsappUxEnabled) mountQuery.set("wa_ux", "1");
        if (crmLinkage) mountQuery.set("wa_crm_link", "1");
        frame.src = `${receipt.mount}${mountQuery.size ? `?${mountQuery}` : ""}${composeServices ? WHATSAPP_COMPOSE_HASH : ""}`;
        // The URL carries the pick at mount time; a change during the load can
        // only be delivered once the document's listener runs, so repeat the
        // current pick on load. A host that has no listener ignores it.
        frame.addEventListener("load", () => {
          frame.contentWindow?.postMessage(
            { type: "cadence-theme", theme: frameThemeRef.current ?? "system" },
            "*",
          );
        }, { once: true });
        // The container has no earlier frame: previous layout cleanup removed it.
        container.current.replaceChildren(frame);
        if (!frame.contentWindow) { pending = { kind: "frame_unavailable" }; throw new Error("Screen frame unavailable"); }
        activeFrameWindow = frame.contentWindow;
        const assistCurrent = (requireFocus = true) => isCurrent() && channel.current === owned && mounted.current === receipt &&
          !assistSurface.current.readOnly && assistSurface.current.surfaceRole === surfaceRole &&
          assistSurface.current.surfaceRole !== "canvas" && assistSurface.current.presentation === presentation &&
          document.visibilityState === "visible" && (!requireFocus || (document.hasFocus() && document.activeElement === frame));
        const retireAssist = () => clearSelection();
        frame.addEventListener("blur", retireAssist);
        document.addEventListener("visibilitychange", () => {
          if (document.visibilityState !== "visible") retireAssist();
        }, { signal: controller.signal });
        window.addEventListener("blur", () => {
          queueMicrotask(() => { if (!assistCurrent()) retireAssist(); });
        }, { signal: controller.signal });
        controller.signal.addEventListener("abort", retireAssist, { once: true });
        session.signal.addEventListener("abort", retireAssist, { once: true, signal: controller.signal });
        // CAD-1177: hold the mount's action token host-side. It is never
        // rendered into the frame and never crosses the MessagePort — a
        // `tool` op only carries alias/input/request_id, and the host
        // appends this token on the invoke relay.
        // Ownership was taken at receipt validation, before further asynchronous work.
        actionTokenRef.current = actionToken;
        if (actionToken && !readOnly) {
          inlineAudio = createScreenAudioSession({
            actionToken,
            signal: session.signal,
            getLocale: () => presentationLocale.current,
            onEvent: nextState => {
              if (isCurrent()) owned?.sendAudioSessionEvent(nextState);
            },
          });
          inlineAudioRef.current = inlineAudio;
        }
        owned = new ScreenChannel(frame.contentWindow, receipt, decorate(latest.current, receipt),
          () => { clearLeaveGuard(); frame.remove(); }, () => { if (audioHandoffKeyRef.current) cancelPendingAudioHandoff(audioHandoffKeyRef.current); fail({ kind: "frame_unavailable" }); }, () => { if (isCurrent()) { videoExportReady = true; stopHandshakeWait(); hiddenRetriedRef.current = null; setState("ready"); const key = audioHandoffKeyRef.current; const handoff = key ? claimPendingAudioHandoff(key) : null; if (handoff && inlineAudio) void inlineAudio.startWithStream(handoff); navigationCallbacks.current.onNavigation?.(receipt.navigation ?? null); } },
          async ref => {
            const draft=parseDraftImageRef(ref);
            const upload=parseUploadImageRef(ref);
            if((draft||upload)&&actionToken){
              const image=draft
                ? await workspaceApps.socialDraftAsset({action_token:actionToken,alias:draft.alias,draft_id:draft.draftId})
                : await workspaceApps.socialUploadedAsset({action_token:actionToken,alias:upload!.alias,asset_id:upload!.assetId});
              const bytes=new Uint8Array(image.bytes);let binary="";
              for(let offset=0;offset<bytes.length;offset+=0x8000) binary+=String.fromCharCode(...bytes.subarray(offset,offset+0x8000));
              return downscaleToDataUrl(btoa(binary),image.mime);
            }
            return loader.current ? loader.current(ref) : null;
          },
          services || (!readOnly && acting.current) ? {
            call: (verb, args, ui) => {
              if (services) {
                if (!(RECORD_CALL_VERBS as readonly string[]).includes(verb)) return Promise.resolve({ ok: false as const, refusal: { code: "forbidden", text: "This operation is unavailable." } });
                if (verb === "screen.route.patch" && current.installation.name === "meeting-minutes") {
                  const nav = receipt.navigation;
                  const patch = nav ? parseRoutePatch(args, nav) : null;
                  const before = nav ? frameRoute(nav, receipt.tag, navigationCallbacks.current).record_id : null;
                  routePermit = null;
                  if (patch?.record_id && patch.record_id !== before) {
                    if (!assistCurrent() || (navigator.userActivation && !navigator.userActivation.isActive)) return Promise.resolve({ ok: false as const, refusal: { code: "unavailable", text: "That navigation is unavailable." } });
                    routePermit = { id: patch.record_id, before };
                  }
                  const permit = routePermit;
                  return services.call(verb as RecordCallVerb, args, ui?.signal ? { signal: ui.signal } : undefined).finally(() => { if (routePermit === permit) routePermit = null; });
                }
                return services.call(verb as RecordCallVerb, args, ui?.signal ? { signal: ui.signal } : undefined);
              }
              const attach = navigationCallbacks.current.onMediaAttach;
              return acting.current!.call(verb, args, {
                ...ui,
                // The surface this frame is mounted as, host-derived: a connect
                // started in the drawer returns to that drawer, never to a page.
                returnSurface: primary ? undefined : drawerSurface,
                returnSize: primary ? undefined : drawerSize,
                attachMedia: attach ? (selected, token) => attach(selected, token, isCurrent) : undefined,
              });
            },
            planner: (verb, args) => services ? (RECORD_SLOT_VERBS as readonly string[]).includes(verb) ? services.planner(verb as RecordSlotVerb, args) : Promise.resolve({ code: "forbidden", text: "This operation is unavailable." }) : acting.current!.planner(verb, args, actionToken ? { actionToken, allowAssetRef: ref => channel.current?.allowAssetRef(ref) } : undefined),
            onSlot: view => { if (isCurrent()) setSlot(view); },
            onLink: url => { if (isCurrent()) setLink(url); },
            ...(composeServices ? {
              onWhatsAppCompose: selectWhatsApp,
              onWhatsAppReplyLayout: bounds => {
                if (!selectedWhatsApp || !composeCurrent()) return;
                const revision = whatsappRevision.current;
                setWhatsAppReply(reply => reply?.revision === revision ? { ...reply, bounds } : reply);
              },
              onWhatsAppReplyInsetApplied: (px, seq) => {
                if (!selectedWhatsApp || !composeCurrent()) return;
                const revision = whatsappRevision.current;
                setWhatsAppReply(reply => reply?.revision === revision ? { ...reply, inset: { px, seq } } : reply);
              },
            } : {}),
            ...(mediaDownloadServices ? {
              onWhatsAppMediaDownload: (
                conversationId: string,
                messageId: string,
                signal: AbortSignal,
                provider = "linked",
              ) =>
                mediaDownloadServices.downloadWhatsAppMedia(conversationId, messageId, signal, provider),
              onWhatsAppMediaSave: triggerFileSave,
              ...(!readOnly && actionToken ? {
                onWhatsAppMediaTranscribe: ({ conversationId, messageId, provider, language, actionToken: token, signal }) =>
                  transcribeWhatsAppMedia({
                    conversationId,
                    messageId,
                    provider,
                    language,
                    actionToken: token,
                    signal,
                    getLocale: () => presentationLocale.current,
                    downloadMedia: (convId, msgId, abortSignal, mediaProvider) =>
                      mediaDownloadServices.downloadWhatsAppMedia(convId, msgId, abortSignal, mediaProvider),
                  }),
              } : {}),
              onWhatsAppPdfPreview: (
                conversationId: string,
                messageId: string,
                provider: WhatsAppComposeProvider = "linked",
              ) => {
                if (!isCurrent()) return;
                pdfPreviewAbortRef.current?.abort();
                const abort = new AbortController();
                pdfPreviewAbortRef.current = abort;
                const inCanvas = navigationCallbacks.current.route !== undefined;
                if (inCanvas) {
                  openPdfOverlay({ title: "PDF", bytes: null, mime: "application/pdf", loading: true, error: null });
                } else {
                  setScreenPdfOverlay({ title: "PDF", bytes: null, mime: "application/pdf", loading: true, error: null });
                }
                const seq = ++pdfPreviewSeqRef.current;
                void mediaDownloadServices
                  .downloadWhatsAppMedia(conversationId, messageId, abort.signal, provider)
                  .then((result) => {
                    if (!isCurrent() || abort.signal.aborted || seq !== pdfPreviewSeqRef.current) return;
                    if (!result.ok) {
                      const err = result.refusal.text || t("Could not load this PDF attachment.");
                      if (inCanvas) {
                        if (canvasSnapshot().pdfOverlay?.loading) {
                          openPdfOverlay({ title: "PDF", bytes: null, mime: "application/pdf", loading: false, error: err });
                        }
                      } else {
                        setScreenPdfOverlay((cur) => (cur?.loading ? { ...cur, loading: false, error: err } : cur));
                      }
                      return;
                    }
                    const mime = result.mimeType.split(";")[0].toLowerCase();
                    if (mime !== "application/pdf") {
                      const err = t("This file is not a PDF document.");
                      if (inCanvas) {
                        if (canvasSnapshot().pdfOverlay?.loading) {
                          openPdfOverlay({ title: result.fileName ?? "Document", bytes: null, mime: result.mimeType, loading: false, error: err });
                        }
                      } else {
                        setScreenPdfOverlay((cur) => (cur?.loading ? { ...cur, loading: false, error: err } : cur));
                      }
                      return;
                    }
                    const fileName = result.fileName ?? "whatsapp-document.pdf";
                    if (inCanvas) {
                      if (canvasSnapshot().pdfOverlay?.loading) {
                        openPdfOverlay({ title: fileName, bytes: result.bytes, mime: "application/pdf", fileName, loading: false, error: null });
                      }
                    } else {
                      setScreenPdfOverlay((cur) =>
                        cur?.loading ? { title: fileName, bytes: result.bytes, mime: "application/pdf", fileName, loading: false, error: null } : cur,
                      );
                    }
                  })
                  .catch(() => {
                    if (!isCurrent() || abort.signal.aborted || seq !== pdfPreviewSeqRef.current) return;
                    const err = t("Could not load this PDF attachment.");
                    if (inCanvas) {
                      if (canvasSnapshot().pdfOverlay?.loading) {
                        openPdfOverlay({ title: "PDF", bytes: null, mime: "application/pdf", loading: false, error: err });
                      }
                    } else {
                      setScreenPdfOverlay((cur) => (cur?.loading ? { ...cur, loading: false, error: err } : cur));
                    }
                  });
              },
            } : {}),
            ...(whatsappUxEnabled ? {
              onWhatsAppThreadUnread: (conversationId: string, provider: WhatsAppComposeProvider, unread: boolean) => {
                if (!isCurrent()) return;
                void markWhatsAppThreadUnread(current.installation.install_id, provider, conversationId, unread);
              },
            } : {}),
            onScreenDrawer: onScreenDrawer
              ? (mode, surface, independent, size, context) => {
                  if (!isCurrent()) return;
                  // A drawer frame may only close itself; it never opens
                  // another drawer. The native parent proof refuses it too.
                  if (!primary) { if (mode === "outlet") drawerApi.current.close(); return; }
                  // Independent opens mount a separate child frame in the
                  // shell's fixed overlay; this primary never moves.
                  if (independent) {
                    if (mode === "drawer") drawerApi.current.open(surface ?? "", size, context);
                    else drawerApi.current.close();
                    return;
                  }
                  // Legacy presentation peers keep the old embedded drawer.
                  navigationCallbacks.current.onScreenDrawer?.(mode, surface, false);
                }
              : undefined,
            ...(actionToken && !readOnly ? { textAssist: {
              current: assistCurrent,
              available: textAssistAvailable,
              ...(socialRouteOffered ? {
                route: (recordId: string | null) => {
                  if (!assistCurrent(false) || !navigationCallbacks.current.onRoute) return false;
                  const selected = frameRoute(SOCIAL_NAVIGATION, receipt.tag, navigationCallbacks.current).record_id;
                  if (recordId && recordId !== selected && (!assistCurrent() || (navigator.userActivation && !navigator.userActivation.isActive))) return false;
                  navigationCallbacks.current.onRoute({ section: "studio", record_id: recordId }, SOCIAL_NAVIGATION);
                  return true;
                },
              } : {}),
              currentContext: (purpose, context) => {
                const nav = current.installation.name === "social-content" ? SOCIAL_NAVIGATION : receipt.navigation;
                const selected = frameRoute(nav, receipt.tag, navigationCallbacks.current).record_id;
                return primary && textAssistMatchesSelection(purpose, context, selected);
              },
              request: async (purpose, input, signal) => {
                const nav = current.installation.name === "social-content" ? SOCIAL_NAVIGATION : receipt.navigation;
                const selected = frameRoute(nav, receipt.tag, navigationCallbacks.current).record_id;
                if (!assistCurrent() || !textAssistMatchesSelection(purpose, input.context, selected)) return null;
                let proof: string | undefined;
                if (input.context.kind === "social_manual_brief") {
                  // Selection changes belong to the mount; canceling a suggestion must not retire it.
                  if (!cleared) await selectionPost(null);
                  if (!cleared) return null;
                } else {
                  const id = selected!;
                  if (!selectedReceipt || selectedReceipt.id !== id || selectedReceipt.revision !== input.context.revision || selectedReceipt.expires * 1000 <= Date.now()) {
                    selectedReceipt = null;
                    const selection = input.context.kind === "minutes_record"
                      ? { kind: "minutes_record" as const, record_id: id }
                      : { kind: "social_draft" as const, draft_id: id };
                    if (!selectionPending || selectionPending.id !== id) {
                      const pending = { id, promise: selectionPost(selection) };
                      selectionPending = pending;
                      void pending.promise.finally(() => { if (selectionPending === pending) selectionPending = null; }).catch(() => {});
                    }
                    const result = await selectionPending.promise;
                    if (signal.aborted || !assistCurrent() || frameRoute(nav, receipt.tag, navigationCallbacks.current).record_id !== id ||
                        !result || result.revision !== input.context.revision) return null;
                    selectedReceipt = { id, ...result };
                    cleared = false;
                  }
                  proof = selectedReceipt.receipt;
                }
                if (signal.aborted || !assistCurrent() || frameRoute(nav, receipt.tag, navigationCallbacks.current).record_id !== selected) return null;
                return requestTextAssist({ ...input, purpose, action_token: actionToken!, ...(proof ? { selection_receipt: proof } : {}), locale: presentationLocale.current === "zh-TW" ? "zh-HK" : "en" }, signal);
              },
            } } : {}),
            ...(actionToken && !readOnly ? { invoke: async (alias: string, input: Record<string, unknown>, requestId: string, scope?:import("./screenProtocol").GenerationScope) => {
              const result = await invokeTool(actionToken!, alias, input, requestId, scope);
              if (result.ok && isCurrent()) await toolInvoked.current?.();
              return result;
            } } : {}),
            ...(actionToken && !readOnly ? { captureAudio: (mode: ScreenAudioMode, ui: { actionToken: string; signal: AbortSignal }) =>
              new Promise<ActionResult>(resolve => {
                if (!isCurrent() || ui.signal.aborted) {
                  resolve({ ok: false, refusal: { code: "cancelled", text: "Audio capture was cancelled." } });
                  return;
                }
                const key = ++audioKeyRef.current;
                setAudioModal({
                  key,
                  mode,
                  actionToken: ui.actionToken,
                  signal: ui.signal,
                  resolve: result => {
                    setAudioModal(currentModal => (currentModal?.key === key ? null : currentModal));
                    resolve(result);
                  },
                });
              }),
              audioSession: (req: AudioSessionRequest, ui: { actionToken: string; signal: AbortSignal }) =>
                !isCurrent() || !inlineAudio || ui.signal.aborted
                  ? Promise.resolve({ ok: false as const, refusal: { code: "cancelled", text: "Audio capture was cancelled." } })
                  : inlineAudio.dispatch(req, ui.signal),
              disposeAudioSession: () => inlineAudio?.dispose(),
            } : {}),
          } : undefined, undefined, unsaved => {
            if (!isCurrent() || mounted.current !== receipt || channel.current !== owned) return;
            frameUnsaved = unsaved;
            updateLeaveGuard();
          });
        // The role is host-derived from this outlet's mount; the surface
        // state is stored before the handshake, so `send()` can post it
        // before the first projection.
        owned.surfaceRole = surfaceRole;
        owned.canvasReadOnly = readOnly;
        owned.setDrawerContext(drawerContext);
        owned.surface(surfaceRole, primary && overlayRef.current !== null, primary ? undefined : drawerSurface);
        channel.current = owned;
        frame.addEventListener("load", () => owned?.load());
        handshakeWaiting = true;
        const armHandshakeTimer = () => {
          clearTimeout(timer);
          timer = undefined;
          if (!handshakeWaiting || !isCurrent() || owned === null || owned !== channel.current) return;
          if (typeof document !== "undefined" && document.visibilityState === "hidden") return;
          timer = setTimeout(() => {
            timer = undefined;
            if (!handshakeWaiting || !isCurrent() || owned === null || owned !== channel.current) return;
            if (typeof document !== "undefined" && document.visibilityState === "hidden") return;
            stopHandshakeWait();
            fail({ kind: "handshake_timeout" });
            owned.close();
          }, 10000);
        };
        const onHandshakeVisibility = () => {
          if (!handshakeWaiting) return;
          if (typeof document !== "undefined" && document.visibilityState === "hidden") {
            clearTimeout(timer);
            timer = undefined;
          } else {
            armHandshakeTimer();
          }
        };
        stopHandshakeWait = () => {
          handshakeWaiting = false;
          clearTimeout(timer);
          timer = undefined;
          if (typeof document !== "undefined") {
            document.removeEventListener("visibilitychange", onHandshakeVisibility);
          }
        };
        if (typeof document !== "undefined") {
          document.addEventListener("visibilitychange", onHandshakeVisibility);
        }
        armHandshakeTimer();
      } catch {
        releaseActionToken();
        if (!retired && !session.signal.aborted && !controller.signal.aborted && privateReadsAllowed() && generation === privateSessionGeneration()) {
          owned?.close(); container.current?.replaceChildren(); fail(pending);
        }
      }
    })();
    return () => {
      retireSelection.current = () => {};
      retired = true;
      if (primary && latest.current.installation.name === "waba") {
        const cur = getActiveWhatsAppView();
        if (cur?.installId === latest.current.installation.install_id) setActiveWhatsAppView(null);
      }
      unsubscribe();
      session.dispose();
      clearLeaveGuard();
      inlineAudio?.dispose();
      inlineAudioRef.current = null;
      if (audioHandoffKeyRef.current) cancelPendingAudioHandoff(audioHandoffKeyRef.current);
      pdfPreviewAbortRef.current?.abort();
      pdfPreviewAbortRef.current = null;
      setScreenPdfOverlay(null);
      if (navigationCallbacks.current.route !== undefined) closePdfOverlay();
      services?.retire();
      mounted.current = null;
      navigationCallbacks.current.onMounted?.(null);
      navigationCallbacks.current.onNavigation?.(null);
      controller.abort();
      stopHandshakeWait();
      hiddenRetryCleanup?.();
      hiddenRetryCleanup = null;
      window.removeEventListener("message", onMessage);
      activeFrameWindow = null;
      owned?.close();
      channel.current = null;
      setSlot(null); setLink(null); setEditorLink(null); setPreview(null); setAudioModal(null);
      setWhatsAppReply(null);
      container.current?.replaceChildren();
      // A primary's retirement takes its child drawer with it; the shell
      // overlay closes so no blank blocking panel can remain.
      if (primary && overlayRef.current !== null) navigationCallbacks.current.onScreenDrawer?.("outlet", undefined, true);
      setOverlay(null);
      setOverlaySize(undefined);
      actionTokenRef.current = null;
      // Retire the mount's action handle server-side so a torn-down or
      // remounted screen's token cannot be replayed. Best-effort — the
      // daemon's own consume/supersede already refuses a stale mount.
      releaseActionToken();
    };
  }, [scope, attempt]);
  // A pick change while the screen is open: post it to the frame, which
  // applies it without a reload. Re-mounting here would throw away unsaved
  // edits; a host that has no listener simply ignores the message.
  useEffect(() => {
    frameThemeRef.current = frameTheme;
    const frame = container.current?.querySelector("iframe");
    frame?.contentWindow?.postMessage({ type: "cadence-theme", theme: frameTheme ?? "system" }, "*");
  }, [frameTheme]);
  useLayoutEffect(() => {
    retireSelection.current();
    if (mounted.current) channel.current?.update(decorate(projection, mounted.current));
  }, [href, route]);
  useEffect(() => { if (mounted.current) channel.current?.update(decorate(projection, mounted.current)); }, [projection, locale]);
  useEffect(() => {
    if (!primary || readOnly || projection.installation.name !== "waba" || state !== "ready") return;
    const ch = channel.current;
    if (!ch?.whatsappUx) return;
    const installId = projection.installation.install_id;
    const pushDrafts = () => {
      ch.whatsappDrafts(getWhatsAppDraftPreviews(installId));
    };
    pushDrafts();
    return subscribeWhatsAppDrafts(pushDrafts);
  }, [primary, readOnly, projection.installation.install_id, projection.installation.name, state]);
  useEffect(() => {
    if (!primary || readOnly || projection.installation.name !== "waba" || state !== "ready") return;
    const ch = channel.current;
    if (!ch?.whatsappUx || typeof window === "undefined") return;
    const currentUrl = new URL(window.location.href);
    const target = currentUrl.searchParams.get("wa_thread");
    if (!target || target.length > 256) return;
    for (let i = 0; i < target.length; i++) {
      const code = target.charCodeAt(i);
      if (code < 32 || code === 127) return;
    }
    ch.whatsappOpenThread(target);
    currentUrl.searchParams.delete("wa_thread");
    const nextUrl = currentUrl.pathname + (currentUrl.searchParams.size ? `?${currentUrl.searchParams}` : "") + currentUrl.hash;
    window.history.replaceState(window.history.state, "", nextUrl);
  }, [primary, readOnly, projection.installation.name, state, href]);
  useEffect(() => {
    if (readOnly || projection.installation.name !== "works" || state !== "ready") return;
    const installId = projection.installation.install_id;
    let cancelled = false;
    let retryTimer: ReturnType<typeof setTimeout> | undefined;
    let pendingItem: StagedWorksImportFile | null = null;
    let activeReqId: string | null = null;
    let retries = 0;

    const deliver = () => {
      if (cancelled) return;
      const frame = container.current?.querySelector("iframe");
      pendingItem ??= consumeWorksImportFile(installId);
      if (!frame?.contentWindow || !pendingItem) return;
      clearTimeout(retryTimer);
      activeReqId = `${pendingItem.id}_${retries}`;
      const copy = pendingItem.bytes.slice(0);
      frame.contentWindow.postMessage(
        {
          type: SCREEN_IMPORT_FILE_TYPE,
          requestId: activeReqId,
          filename: pendingItem.fileName,
          mimeType: pendingItem.mimeType,
          bytes: copy,
        },
        "*",
        [copy],
      );
    };

    const onImportAck = (event: MessageEvent) => {
      const frame = container.current?.querySelector("iframe");
      if (!frame?.contentWindow || event.source !== frame.contentWindow) return;
      const data = event.data as Record<string, unknown> | null;
      if (!data || typeof data !== "object" || data.type !== SCREEN_IMPORT_FILE_ACK_TYPE) return;
      if (data.requestId !== activeReqId || !pendingItem) return;
      if (data.ok === true) {
        pendingItem = null;
        activeReqId = null;
        return;
      }
      if (!cancelled && retries < 10) {
        retries += 1;
        retryTimer = setTimeout(deliver, 150);
      }
    };

    window.addEventListener("message", onImportAck);
    const unsub = subscribeWorksImportFile((changedId) => {
      if (changedId === installId) {
        const next = consumeWorksImportFile(installId);
        if (next) pendingItem = next;
        retries = 0;
        deliver();
      }
    });
    deliver();
    return () => {
      cancelled = true;
      clearTimeout(retryTimer);
      pendingItem = null;
      window.removeEventListener("message", onImportAck);
      unsub();
    };
  }, [readOnly, projection.installation.install_id, projection.installation.name, state]);
  // The child portal exists only for a live primary with a real private
  // token; the token goes into the mount POST and nowhere else.
  const drawerToken = primary ? actionTokenRef.current : null;
  const headerActionsTarget = useContext(CustomerHeaderActionsTarget);
  const liveReceipt = mounted.current;
  const sharingRoute = primary && !readOnly && presentation !== "drawer" && state === "ready" && overlay === null &&
    projection.installation.name === "crm" && liveReceipt?.host_contract === "screen-records.v1" &&
    liveReceipt.operations?.includes("records.show")
    ? frameRoute(liveReceipt.navigation, liveReceipt.tag, { href, route })
    : null;
  const customerRecordId = sharingRoute?.section === "customers" && sharingRoute.view === "list" ? sharingRoute.record_id : null;
  const showSharing = Boolean(drawerToken && customerRecordId);
  const showChat = Boolean(customerChat && typeof customerRecordId === "string" && /^[A-Za-z0-9_-]{1,128}$/.test(customerRecordId));
  const customerActions = (showSharing || showChat) && customerRecordId ? <>
    {showSharing && drawerToken &&
      <CustomerSharing key={`${scope}:${attempt}:${projection.installation.install_id}:${projection.installation.digest}:${customerRecordId}`} actionToken={drawerToken} recordId={customerRecordId} installId={projection.installation.install_id} installedDigest={projection.installation.digest} inHeader={headerActionsTarget !== null} />}
    {showChat && customerChat &&
      <CustomerChatButton key={`${scope}:${attempt}:${customerRecordId}`} recordId={customerRecordId} launch={customerChat} />}
  </> : null;
  return <>
    {customerActions && (headerActionsTarget !== null ? createPortal(customerActions, headerActionsTarget) : <div className="wa-customer-actions-bar">{customerActions}</div>)}
    <div data-installed-app-screen="" aria-label={t("Installed app screen")} style={{ position: "relative", flex: "1 1 0%", minHeight: 0, height: "100%", display: state === "fallback" ? "none" : "flex", flexDirection: "column" }}>
      <div style={{ position: "relative", flex: "1 1 0%", minHeight: 0 }}>
        <div
          ref={container}
          className="wa-screen-frame-container"
          aria-hidden={state !== "ready" || undefined}
          inert={state !== "ready"}
          style={{
            position: "absolute",
            inset: 0,
            opacity: state === "ready" ? 1 : 0,
            pointerEvents: state === "ready" ? "auto" : "none",
            transition: "opacity 140ms ease-out",
          }}
        />
        {/* CAD-1137 / CAD-2534: quiet layout-neutral overlay with 120ms reveal grace delay. */}
        {state === "loading" && !suppressLoadingOverlay && (
          <AppLoadingSurface
            className="wa-screen-loading-overlay"
            label={t("Loading installed app…")}
            variant={surfaceRole === "drawer" ? "drawer" : route ? "canvas" : "page"}
          />
        )}
      </div>
      {whatsappReply?.selection.current() && <WhatsAppReplyComposer key={whatsappReply.revision}
        selection={whatsappReply.selection} bounds={whatsappReply.bounds} inset={whatsappReply.inset} />}
      <InertPreviewLayer preview={preview} remoteImages={remoteImages} />
      <ScreenSlotLayer view={slot} link={link} onDismissLink={() => setLink(null)}
        onTap={(token, trusted, at, input) => { channel.current?.tapSlot(token, trusted, at, input); }}
        onCancel={token => channel.current?.cancelSlot(token)} />
      {editorLink && videoEditorAllowed.current && state === "ready" && (
        <WorkspaceDialog title={t("Open video editor?")} className="wa-confirm" onClose={() => setEditorLink(null)}>
          <div className="wa-stack">
            <p>{t("Open this project in the video editor in a new tab.")}</p>
            <div style={{ display: "flex", gap: 8, justifyContent: "flex-end" }}>
              <Button onClick={() => setEditorLink(null)}>{t("Cancel")}</Button>
              <a className="btn btn-primary" href={editorLink} target="_blank" rel="noopener noreferrer">{t("Open editor")}</a>
            </div>
          </div>
        </WorkspaceDialog>
      )}
      {screenPdfOverlay ? (
        <PdfOverlayDrawer
          title={screenPdfOverlay.title}
          bytes={screenPdfOverlay.bytes}
          mime={screenPdfOverlay.mime}
          fileName={screenPdfOverlay.fileName}
          loading={screenPdfOverlay.loading}
          error={screenPdfOverlay.error}
          scope="screen"
          onClose={() => {
            pdfPreviewAbortRef.current?.abort();
            pdfPreviewAbortRef.current = null;
            setScreenPdfOverlay(null);
          }}
        />
      ) : null}
    </div>
    {audioModal && typeof document !== "undefined" && createPortal(
      <ScreenAudioModal
        key={audioModal.key}
        initialMode={audioModal.mode}
        actionToken={audioModal.actionToken}
        signal={audioModal.signal}
        onResolve={audioModal.resolve}
      />,
      document.body,
    )}
    {state === "fallback" && (failure && renderFailure ? renderFailure(failure, retry) : fallback)}
    {/* CAD-1777 — the primary keeps its normal flow; its drawer child is a
        separate admitted frame in the shell's fixed overlay. The child gets
        the same projection/tag/context and the primary's private token for
        its mount POST only, and may close but never open another drawer. */}
    {primary && overlay !== null && !!drawerTarget && drawerToken !== null && createPortal(
      <ScreenOutlet
        projection={projection}
        fallback={
          <div className="app-shell-screen-drawer-error" role="alert">
            <p className="text-secondary">{t("This screen could not be opened.")}</p>
            <Button size="sm" onClick={() => drawerApi.current.close()}>{t("Close")}</Button>
          </div>
        }
        loadAsset={loadAsset}
        actions={actions}
        onToolInvoked={onToolInvoked}
        surfaceRole="drawer"
        drawerSurface={overlay ?? undefined}
        drawerSize={overlaySize}
        drawerContext={overlayContext}
        parentActionToken={drawerToken}
        onRoute={navigationCallbacks.current.onRoute}
        onCommand={navigationCallbacks.current.onCommand}
        onMediaAttach={navigationCallbacks.current.onMediaAttach}
        onScreenDrawer={(mode) => { if (mode === "outlet") drawerApi.current.close(); }}
      />,
      drawerTarget,
    )}
  </>;
}
