import { useCallback, useEffect, useId, useLayoutEffect, useMemo, useRef, useState } from "react";
import { createPortal } from "react-dom";
import { navigate, useHref } from "../../lib/useLocation";
import { EMAIL_SENDING_HREF } from "../../lib/router";
import { ApiError } from "../../lib/api";
import Button from "../../ui/Button";
import Link from "../../ui/Link";
import { IconClose, IconMore, IconThreads } from "../../ui/icons";
import { ErrorNotice, Loading, Notice } from "./shared/States";
import type { Viewer } from "../projects/work";
import { dropWorkspaceAppSnapshot, readAppScopeFresh, workspaceApps, type AppContext, type Installation } from "../workspace-apps/workspaceApps";
import AppLoadingSurface from "../workspace-apps/AppLoadingSurface";
import { chatScreenFor } from "./chatScreen";
import { screenTag } from "../workspace-apps/screen/screenProjection";
import { readScreenLaunch, ScreenLaunchError, type PreparedScreenMount } from "../workspace-apps/screen/screenMount";
import { mayPrepareScreenLaunch, type ScreenLaunchHint, type TakeRouteScreenLaunch } from "../workspace-apps/screen/ScreenLaunchRoute";
import ScreenUnavailable from "../workspace-apps/screen/ScreenUnavailable";
import { isSocialContent } from "../workspace-apps/socialContentSupport";
import { readReturnDrawer, withoutConnectParams, withoutReturnDrawer } from "../workspace-apps/socialConnect";
import { hostedConnectCommandUrl } from "../workspace-apps/screen/screenServices";
import { appSectionHref, sectionFromSearch } from "./appNav";
import { requestWhatsAppUnreadRefresh } from "./whatsappUnread";
import { ensureTextAssist } from "../../lib/textAssist";
import Conversation from "./chat/Conversation";
import { beginLibraryImagePin, composerScope, settleLibraryImagePin } from "./chat/composerStore";
import { localizeAppChat } from "./chat/contract";
import { useAppChatProjection } from "./chat/descriptorClient";
import type { ChatBinding, ChatScope, MediaComposerTarget } from "./chat/types";
import { assertRecordId, type HostScope } from "./hostActions";
import { isDev } from "../../env";
import AppViewContractPreview, { contractPreviewHref, contractPreviewKey } from "./app-views/AppViewContractPreview";
import { resolveChatCollapsed, useChatCollapsed, selectConversation, setDraftSubject, campaignSubject, whatsappSubject, conversationList, createConversation, type ConversationLinkRequest } from "./conversationClient";
import { installedAppHref } from "../apps/appViewModel";
import { useLocale } from "../../lib/locale";
import { InstalledScreenOutlet } from "../workspace-apps/screen/ScreenHost";
import { CustomerChatLauncher, CustomerHeaderActionsTarget, McpConnectInterceptor } from "../workspace-apps/screen/ScreenOutlet";
import { McpConnectModal, type McpConnectModalRequest } from "../workspace-apps/screen/McpConnectModal";
import type { ActionResult } from "../workspace-apps/screen/screenProtocol";
import ScreenFailurePane from "../workspace-apps/screen/ScreenFailurePane";
import type { ScreenFailure } from "../workspace-apps/screen/screenFailure";
import type { ScreenDrawerSize, ScreenNavigation } from "../workspace-apps/screen/screenProtocol";
import RunLauncher from "./RunLauncher";
import { parseNavigation, type MediaChatAttach } from "../workspace-apps/screen/screenLifecycle";
import { displayI18nFromListing, localizedAppTitle, localizedSectionLabel, parseAppDisplayI18n, type AppDisplayI18n } from "../workspace-apps/appLocale";
import { setQueryParams } from "../workspace-apps/screen/routeParams";
import { parseRoutePatch, type RoutePatch } from "../workspace-apps/screen/screenRoute";
import type { HostCommand } from "../workspace-apps/screen/screenServices";
import { purgeDisplayCache } from "../workspace-apps/screen/screenDisplayCache";
import WhatsAppSettingsPanel from "../workspace-apps/WhatsAppSettingsPanel";
import {
  isMarkedWhatsAppSettingsUnsupported,
  parseWhatsAppModeParam,
} from "../workspace-apps/whatsappSettings";
import "./app-shell.css";

type ParsedConversationLink = Omit<ConversationLinkRequest, "visit"> & { key: string };
type OutletView = "list" | "new";

function rawQueryValues(rawQuery: string, parameter: string): (string | null)[] {
  const values: (string | null)[] = [];
  for (const part of rawQuery.split("&")) {
    const separator = part.indexOf("=");
    const rawName = separator < 0 ? part : part.slice(0, separator);
    let name: string;
    try {
      name = decodeURIComponent(rawName.replace(/\+/g, " "));
    } catch {
      continue;
    }
    if (name !== parameter) continue;
    const rawValue = separator < 0 ? "" : part.slice(separator + 1);
    try {
      values.push(decodeURIComponent(rawValue.replace(/\+/g, " ")));
    } catch {
      values.push(null);
    }
  }
  return values;
}

/** Read host selectors only. Membership and current scope are checked
 *  separately against the installation's list and verified shell binding. */
function parseConversationLink(href: string): ParsedConversationLink | null {
  const queryStart = href.indexOf("?");
  if (queryStart < 0) return null;
  const rawQuery = href.slice(queryStart + 1).split("#", 1)[0];
  const params = new URLSearchParams(rawQuery);
  const values = params.getAll("conversation");
  if (values.length === 0) return null;
  const rawValues = rawQueryValues(rawQuery, "conversation");
  const contextValues = params.getAll("ctx");
  const rawContexts = rawQueryValues(rawQuery, "ctx");
  let contextTarget: string | null = null;
  let contextError: string | null = null;
  if (contextValues.length > 1 || rawContexts.length > 1) {
    contextError = "This conversation link names more than one context — nothing was opened.";
  } else if (contextValues.length === 1 && (rawContexts.length !== 1 || rawContexts[0] === null)) {
    contextError = "This conversation link has a malformed context — nothing was opened.";
  } else if (contextValues.length === 1 && contextValues[0] === "") {
    contextError = "This conversation link does not name an active context — nothing was opened.";
  } else if (contextValues.length === 1) {
    contextTarget = contextValues[0];
  }
  const invalid = (error: string): ParsedConversationLink => ({
    key: JSON.stringify(["invalid", values, rawValues, contextTarget, contextError, error]),
    target: null,
    error,
    contextTarget,
    contextError,
  });
  if (values.length > 1 || rawValues.length > 1) {
    return invalid("This link names more than one conversation — nothing was opened.");
  }
  if (values.length !== 1 || rawValues.length !== 1 || rawValues[0] === null) {
    return invalid("This link has a malformed conversation id — nothing was opened.");
  }
  if (values[0] === "") {
    return invalid("This link does not name a conversation — nothing was opened.");
  }
  return {
    key: JSON.stringify(["target", values[0], contextTarget, contextError]),
    target: values[0],
    error: null,
    contextTarget,
    contextError,
  };
}

/**
 * The trusted shared App shell (CAD-802): host-owned board surface for
 * every installed App. The shell portals its verified location and controls
 * into the board header. Its workspace is left and assistant is right.
 *
 * One conversation and one outlet stay mounted while the header control
 * changes visibility, including at narrow widths. Drafts, streams and the
 * app frame survive opening and closing the assistant.
 *
 * Installation and context come from the trusted route plus verified
 * HTTP receipts; record links are context-bound (`ctx` + `record`).
 * The selected record is chat context only — never an authorization
 * claim. Switching installation or context clears the selection, the
 * New view and unsaved drafts. Social-content owns its context
 * selector internally, so the shell shows none there and never a
 * second, divergent one. No App-provided JavaScript runs here.
 */
/** Verified installation identity for the board-level App menu.
 *  Reported only from the shell's HTTP receipt — never the bare
 *  route — so a forged installId cannot conjure menu entries. */
export interface ActiveInstallation {
  installId: string;
  kind: string;
  title: string;
  navigation?: ScreenNavigation | null;
  i18n?: AppDisplayI18n | null;
}

export interface AppShellHeaderTargets {
  breadcrumbs: HTMLElement | null;
  actions: HTMLElement | null;
}

export default function AppShell({
  installId,
  initialTitle,
  screenLaunch,
  takeRouteScreenLaunch,
  viewer,
  children,
  onInstallation,
  header,
}: {
  installId: string;
  /** Optional known app title from the board's installation list so breadcrumbs and loading states stay named immediately. */
  initialTitle?: string;
  /** From the installed-app index; only the response supplies a fresh scope. */
  screenLaunch?: ScreenLaunchHint;
  takeRouteScreenLaunch?: TakeRouteScreenLaunch;
  viewer: Viewer;
  header?: AppShellHeaderTargets;
  /** Installed screen receives only the trusted native chat handoff and
   *  the shell's one verified app scope (CAD-1560). */
  children?: (onMediaAttach: MediaChatAttach, contextId: string, screen: {
    /** CAD-1615 / CAD-1777 — the board-wide drawer the app screen may ask
     *  for. Absent for a read-only or screen-reader view, so its frames
     *  cannot drive it. `independent` marks a negotiated
     *  `screen-surfaces.v1` request, which the shell mounts as its own
     *  fixed child overlay instead of promoting the primary. */
    onScreenDrawer?: (mode: "outlet" | "drawer", surface?: string, independent?: boolean, size?: "narrow" | "wide") => void;
    onRoute?: (patch: RoutePatch, navigation: ScreenNavigation) => void;
    presentation: "outlet" | "drawer";
    /** The fixed overlay target the primary portals its child
     *  drawer frame into; null while the overlay is closed. */
    drawerTarget: HTMLElement | null;
    /** A connect that left the board asked for this drawer surface to be
     *  re-opened on return; null when the return named none. */
    restoreDrawer: { surface: string; size?: ScreenDrawerSize } | null;
    /** The outlet opened it (or the screen cannot mount): drop the hint. */
    onRestoreDrawerConsumed: () => void;
    /** The screen went away: the drawer closes with it. */
    onScreenClosed: () => void;
    /** Verified `(installation, contexts)` already fetched by AppShell so WorkspaceApp does not re-fetch or block on it. */
    initialScope?: { installation: Installation; contexts: AppContext[] };
    /** Notify AppShell of the mounted screen lifecycle so one unified loading surface spans the entire transition. */
    onScreenState?: (state: "loading" | "ready" | "fallback") => void;
    /** Suppress the child screen's duplicate overlay while AppShell renders the single unified loading surface. */
    suppressLoadingOverlay?: boolean;
  }) => React.ReactNode;
  /** Board menu wiring: receives the verified installation (or null
   *  while loading, failed, or switched away). The parent matches
   *  installId to its route and compares values before storing. */
  onInstallation?: (info: ActiveInstallation | null) => void;
}) {
  const { locale, t } = useLocale();
  const appActionsId = useId();
  // Suggestions are on for the session by default; discovery runs once.
  useEffect(() => { ensureTextAssist(); }, []);
  const href = useHref();
  const query = useMemo(() => new URLSearchParams(href.split("?")[1] ?? ""), [href]);
  // A connect that left the board comes back with the drawer surface it was
  // started from. The hint is the app page's own query, validated as a drawer
  // surface name; anything else leaves the app screen in place.
  const returnDrawer = useMemo(() => readReturnDrawer(href.split("?")[1] ?? ""), [href]);
  const parsedConversationLink = useMemo(() => parseConversationLink(href), [href]);
  const conversationVisit = useRef(0);
  const conversationRequestRef = useRef<{ key: string | null; request: ConversationLinkRequest | null }>({
    key: null,
    request: null,
  });
  const requestKey = parsedConversationLink === null
    ? null
    : JSON.stringify([installId, parsedConversationLink.key]);
  if (conversationRequestRef.current.key !== requestKey) {
    conversationRequestRef.current = {
      key: requestKey,
      request: parsedConversationLink === null
        ? null
        : {
            visit: ++conversationVisit.current,
            target: parsedConversationLink.target,
            error: parsedConversationLink.error,
            contextTarget: parsedConversationLink.contextTarget,
            contextError: parsedConversationLink.contextError,
          },
    };
  }
  const conversationRequest = conversationRequestRef.current.request;
  const [screenNavigation, setScreenNavigation] = useState<ScreenNavigation | null>(null);
  // CAD-1537: the operator, or a proven member/read-only viewer, loads the
  // receipts and mounts the screen; General setup and diagnostics stay the
  // operator's.
  const screenViewer = viewer.operator === true || viewer.screenReader === true;
  useEffect(() => { if (!screenViewer) purgeDisplayCache(); }, [screenViewer]);
  const [installation, setInstallation] = useState<Installation | null>(null);
  const [contexts, setContexts] = useState<AppContext[]>([]);
  const [loadFailure, setLoadFailure] = useState<{ key: string; message: string; screen?: ScreenFailure } | null>(null);
  const [requestLoading, setRequestLoading] = useState(true);
  const [completedReceiptKey, setCompletedReceiptKey] = useState<string | null>(null);
  const [generalSetup, setGeneralSetup] = useState<{ key: string; error: string | null } | null>(null);
  const [generalSetupAttempt, setGeneralSetupAttempt] = useState(0);
  const [contextId, setContextId] = useState("");
  const [screenState, setScreenState] = useState<"loading" | "ready" | "fallback">("loading");
  const [mcpScreenRevision, setMcpScreenRevision] = useState(0);
  const [mcpConnectRequest, setMcpConnectRequest] = useState<McpConnectModalRequest | null>(null);
  useEffect(() => {
    setMcpConnectRequest((prev) => {
      prev?.resolve({ ok: false, refusal: { code: "cancelled", text: "Authorization cancelled." } });
      return null;
    });
  }, [installId, contextId]);
  // CAD-1615 — the legacy embedded drawer: an older presentation peer asks
  // for it, and the shell promotes the app outlet (kept unchanged).
  const [screenDrawer, setScreenDrawer] = useState<string | null>(null);
  // CAD-1777 — the independent drawer: a `screen-surfaces.v1` frame asks
  // for a detail surface. The primary list frame never moves; the shell
  // owns a fixed panel/scrim and hands the primary its portal target, so the
  // drawer is a separate child mount.
  const [independentDrawer, setIndependentDrawer] = useState<string | null>(null);
  const [independentClosing, setIndependentClosing] = useState(false);
  const independentDrawerRef = useRef<string | null>(null);
  independentDrawerRef.current = independentDrawer;
  const independentClosingRef = useRef(false);
  independentClosingRef.current = independentClosing;
  const independentCloseTimer = useRef<number | null>(null);
  // CAD-1932 — the open's validated width hint; `narrow` is today's panel.
  const [independentSize, setIndependentSize] = useState<ScreenDrawerSize>("narrow");
  const [drawerTarget, setDrawerTarget] = useState<HTMLElement | null>(null);
  const attachDrawerTarget = useCallback((node: HTMLElement | null) => setDrawerTarget(node), []);
  const clearIndependentCloseTimer = useCallback(() => {
    if (independentCloseTimer.current !== null) {
      window.clearTimeout(independentCloseTimer.current);
      independentCloseTimer.current = null;
    }
  }, []);
  const finishIndependentClose = useCallback(() => {
    clearIndependentCloseTimer();
    independentClosingRef.current = false;
    independentDrawerRef.current = null;
    setIndependentClosing(false);
    setIndependentDrawer(null);
  }, [clearIndependentCloseTimer]);
  const drawerPanelRef = useRef<HTMLDivElement | null>(null);
  const closeIndependentDrawer = useCallback(() => {
    if (independentDrawerRef.current === null || independentClosingRef.current) return;
    const panel = drawerPanelRef.current;
    const reduced = typeof window !== "undefined" && window.matchMedia?.("(prefers-reduced-motion: reduce)").matches;
    const dur = panel && typeof getComputedStyle === "function"
      ? Number.parseFloat(getComputedStyle(panel).transitionDuration || "0")
      : 0;
    if (reduced || !Number.isFinite(dur) || dur <= 0) {
      finishIndependentClose();
      return;
    }
    independentClosingRef.current = true;
    setIndependentClosing(true);
    clearIndependentCloseTimer();
    independentCloseTimer.current = window.setTimeout(finishIndependentClose, 260);
  }, [clearIndependentCloseTimer, finishIndependentClose]);
  useEffect(() => clearIndependentCloseTimer, [clearIndependentCloseTimer]);
  // CAD-1615: the drawer is a write-shaped action. A read-only or
  // screen-reader view may render the screen, but it never drives the shell
  // drawer — the frame's callback and the presentation are withheld, so the
  // verb refuses at the host instead of presenting a surface for a viewer
  // who cannot act on it.
  const canDriveScreen = viewer.operator === true && !viewer.readOnly;
  const onScreenDrawer = useCallback((mode: "outlet" | "drawer", surface?: string, independent?: boolean, size?: ScreenDrawerSize) => {
    // The callback re-checks the capability, so a frame mounted while the
    // operator could drive one never leaves a drawer behind once access drops.
    if (!canDriveScreen) return;
    // `independent` is stamped by the channel from the frame's negotiated
    // capability; it is never a caller choice. The two drawers are
    // exclusive: the new mechanism never promotes the primary frame.
    if (independent) {
      setScreenDrawer(null);
      if (mode === "drawer") {
        clearIndependentCloseTimer();
        const nextSurface = surface ?? "";
        independentClosingRef.current = false;
        independentDrawerRef.current = nextSurface;
        setIndependentClosing(false);
        setIndependentDrawer(nextSurface);
        setIndependentSize(size ?? "narrow");
      } else {
        closeIndependentDrawer();
      }
      return;
    }
    finishIndependentClose();
    setScreenDrawer(mode === "drawer" ? (surface ?? "") : null);
  }, [canDriveScreen, clearIndependentCloseTimer, closeIndependentDrawer, finishIndependentClose]);
  const closeScreenDrawer = useCallback(() => setScreenDrawer(null), []);
  // The return hint is single-use: once the outlet has re-opened the surface
  // (or the screen cannot mount), the URL stops asking for a drawer, so a
  // reload shows the operator's next state rather than a drawer they closed.
  // Read the live location: the workspace strips the connect params itself
  // with a direct history replace, which `href` does not observe.
  const consumeReturnDrawer = useCallback(() => {
    const rest = withoutReturnDrawer(window.location.search);
    if (rest !== window.location.search) navigate(window.location.pathname + rest, { replace: true });
  }, []);
  // CAD-2734: a connections.connect flow returns with `aos_connect` and `toolkit`.
  // Clear those one-shot return params from non-social app routes while preserving `section`
  // (Social Content's WorkspaceApp consumes its own return params and toast once mounted).
  useEffect(() => {
    if (!installation || isSocialContent(installation)) return;
    const live = new URLSearchParams(window.location.search);
    if (!live.has("aos_connect") && !live.has("toolkit")) return;
    const rest = withoutConnectParams(window.location.search);
    if (rest !== window.location.search) navigate(window.location.pathname + rest, { replace: true });
  }, [installId, href, installation]);
  // A different installation or scope is a different screen: the drawer never
  // outlives the frame that opened it.
  useEffect(() => { setScreenDrawer(null); finishIndependentClose(); }, [installId, contextId, finishIndependentClose]);
  // A read-only or signed-out view lends no drawer callback, so any drawer a
  // stale frame asked for closes with that capability.
  useEffect(() => { if (!canDriveScreen) { setScreenDrawer(null); finishIndependentClose(); } }, [canDriveScreen, finishIndependentClose]);
  const outletRef = useRef<HTMLElement | null>(null);
  const drawerScrimRef = useRef<HTMLDivElement | null>(null);
  const drawerReturn = useRef<{ focus: HTMLElement | null; windowX: number; windowY: number; outletTop: number } | null>(null);
  const independentReturn = useRef<{ focus: HTMLElement | null; windowX: number; windowY: number; outletTop: number } | null>(null);
  const restoringFocus = useRef(false);
  const drawerOpen = screenDrawer !== null;
  const independentOpen = independentDrawer !== null;
  // CAD-1777 — remember where the operator was (both board and outlet
  // scroll, and focus) when the app asked for the drawer, and put it back
  // exactly once the drawer closes. Promotion never moves focus: the frame
  // is the same mounted node, so the app keeps its own focus, draft and its
  // in-frame Escape chain (menu, then edit, then the drawer).
  useLayoutEffect(() => {
    if (!drawerOpen) return;
    const outlet = outletRef.current;
    const active = document.activeElement;
    drawerReturn.current = {
      focus: active instanceof HTMLElement && active !== document.body ? active : null,
      windowX: window.scrollX,
      windowY: window.scrollY,
      outletTop: outlet?.scrollTop ?? 0,
    };
    // CAD-1777 — the drawer is modal over the WHOLE board, not only this
    // shell: every sibling along the chain from the shell up to the board
    // root (the app rail, the header, any workspace peers) is inert while it
    // is open, and the document cannot scroll behind the scrim. Only
    // attributes on OTHER nodes change — the promoted outlet, its mounted
    // iframe and the app's own scrolling are untouched.
    const boardChrome: HTMLElement[] = [];
    for (let node: Element | null = outlet?.closest(".app-shell") ?? null;
         node && node !== document.body; node = node.parentElement) {
      if ((node as HTMLElement).hasAttribute("data-app-shell")) break;
      for (const sibling of Array.from(node.parentElement?.children ?? [])) {
        if (sibling === node || !(sibling instanceof HTMLElement) || sibling.hasAttribute("inert")) continue;
        sibling.setAttribute("inert", "");
        boardChrome.push(sibling);
      }
    }
    const rootOverflow = document.documentElement.style.overflow;
    const bodyOverflow = document.body.style.overflow;
    document.documentElement.style.overflow = "hidden";
    document.body.style.overflow = "hidden";
    return () => {
      for (const node of boardChrome) node.removeAttribute("inert");
      document.documentElement.style.overflow = rootOverflow;
      document.body.style.overflow = bodyOverflow;
      const saved = drawerReturn.current;
      drawerReturn.current = null;
      if (!saved) return;
      const node = outletRef.current;
      if (node && node.scrollTop !== saved.outletTop) node.scrollTop = saved.outletTop;
      if (window.scrollX !== saved.windowX || window.scrollY !== saved.windowY) window.scrollTo(saved.windowX, saved.windowY);
      if (saved.focus?.isConnected) saved.focus.focus({ preventScroll: true });
    };
  }, [drawerOpen]);
  // Background interaction exclusion for the keyboard: the board's own panes
  // are inert, and this pulls focus back if anything outside the promoted
  // panel (the rail or header) still takes it. Focus INSIDE the frame is
  // within the panel, so the app's own controls and draft keep working.
  useEffect(() => {
    if (!drawerOpen) return;
    const outlet = outletRef.current;
    if (!outlet) return;
    const contain = (event: FocusEvent) => {
      const target = event.target;
      if (target instanceof Node && outlet.contains(target)) return;
      outlet.focus({ preventScroll: true });
    };
    document.addEventListener("focusin", contain);
    return () => document.removeEventListener("focusin", contain);
  }, [drawerOpen]);
  // CAD-1777 — the independent drawer is modal over the whole board while
  // the primary list keeps its exact box. The shell saves focus/scroll,
  // marks the board chrome (and the workspace outlet itself) inert,
  // reserves the scrollbar gutter so hiding document scroll does not jump
  // the layout, and puts focus + scroll back on close.
  useLayoutEffect(() => {
    if (!independentOpen) return;
    const outlet = outletRef.current;
    const active = document.activeElement;
    independentReturn.current = {
      focus: active instanceof HTMLElement && active !== document.body ? active : null,
      windowX: window.scrollX,
      windowY: window.scrollY,
      outletTop: outlet?.scrollTop ?? 0,
    };
    const boardChrome: HTMLElement[] = [];
    for (let node: Element | null = outlet?.closest(".app-shell") ?? null;
         node && node !== document.body; node = node.parentElement) {
      if ((node as HTMLElement).hasAttribute("data-app-shell")) break;
      for (const sibling of Array.from(node.parentElement?.children ?? [])) {
        if (sibling === node || !(sibling instanceof HTMLElement) || sibling.hasAttribute("inert")) continue;
        sibling.setAttribute("inert", "");
        boardChrome.push(sibling);
      }
    }
    const root = document.documentElement;
    const body = document.body;
    const gutter = Math.max(0, window.innerWidth - root.clientWidth);
    const rootOverflow = root.style.overflow;
    const bodyOverflow = body.style.overflow;
    const bodyPad = body.style.paddingRight;
    root.style.overflow = "hidden";
    body.style.overflow = "hidden";
    if (gutter > 0) body.style.paddingRight = `${(Number.parseFloat(getComputedStyle(body).paddingRight) || 0) + gutter}px`;
    drawerPanelRef.current?.focus({ preventScroll: true });
    return () => {
      for (const node of boardChrome) node.removeAttribute("inert");
      root.style.overflow = rootOverflow;
      body.style.overflow = bodyOverflow;
      body.style.paddingRight = bodyPad;
      const saved = independentReturn.current;
      independentReturn.current = null;
      if (!saved) return;
      const node = outletRef.current;
      if (node && node.scrollTop !== saved.outletTop) node.scrollTop = saved.outletTop;
      if (window.scrollX !== saved.windowX || window.scrollY !== saved.windowY) window.scrollTo(saved.windowX, saved.windowY);
      // The passive focus guard is still attached during this layout
      // cleanup; let the operator's opener take focus back.
      restoringFocus.current = true;
      if (saved.focus?.isConnected) saved.focus.focus({ preventScroll: true });
      restoringFocus.current = false;
    };
  }, [independentOpen]);
  // Keyboard containment targets the overlay panel (the child frame is
  // inside it); the primary outlet stays untouched and inert.
  useEffect(() => {
    if (!independentOpen) return;
    const contain = (event: FocusEvent) => {
      if (restoringFocus.current) return;
      const panel = drawerPanelRef.current;
      if (!panel) return;
      const target = event.target;
      if (target instanceof Node && panel.contains(target)) return;
      panel.focus({ preventScroll: true });
    };
    document.addEventListener("focusin", contain);
    return () => document.removeEventListener("focusin", contain);
  }, [independentOpen]);
  // The shell itself may be a scroll container (`.app-shell` in a bounded
  // workspace). A wheel or touch over the scrim/panel must not chain into
  // it: the primary list keeps its scroll position untouched, and only the
  // child frame scrolls. React's wheel listener is passive, so this is a
  // native non-passive guard on the two host-owned nodes.
  useEffect(() => {
    if (!independentOpen) return;
    const roots = [drawerScrimRef.current, drawerPanelRef.current].filter((node): node is HTMLDivElement => node !== null);
    if (!roots.length) return;
    const block = (event: Event) => event.preventDefault();
    for (const node of roots) {
      node.addEventListener("wheel", block, { passive: false });
      node.addEventListener("touchmove", block, { passive: false });
    }
    return () => {
      for (const node of roots) {
        node.removeEventListener("wheel", block);
        node.removeEventListener("touchmove", block);
      }
    };
  }, [independentOpen]);
  useEffect(() => {
    if (screenDrawer === null && !independentOpen) return;
    const onKey = (event: KeyboardEvent) => {
      // The app's own Escape chain (menu, then edit, then the drawer) runs
      // inside the frame and asks the host to close last; this listener only
      // sees Escape the host document owns.
      if (event.key !== "Escape" || event.defaultPrevented) return;
      // CAD-1777: only a MODAL host dialog owns Escape. Its native cancel/close
      // runs on the same keypress, so the drawer (and the child frame's draft)
      // must survive it, and the next Escape closes the drawer. A nonmodal
      // dialog left open elsewhere on the board (a popover in the chrome) is
      // not modal and never swallows the drawer's dismissal.
      const modal = Array.from(document.querySelectorAll("dialog[open]"))
        .some((dialog) => dialog.matches(":modal"));
      if (modal) return;
      setScreenDrawer(null);
      closeIndependentDrawer();
    };
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, [screenDrawer, independentOpen, closeIndependentDrawer]);
  const [linkNotice, setLinkNotice] = useState<string | null>(null);
  // CAD-1560: one shell-owned scope for every active app view. The
  // in-workspace selection (Social's picker, a screen's saved-context
  // verb) persists and emits through contextSelection; the subscription
  // below applies it here, so chat, screen and launcher share exactly
  // this value — never a second render-time writer.
  const emitByHost = useRef(false);
  // Host-driven adoption: set the one scope without re-emitting as a user pick.
  const adoptScope = useCallback((next: string) => {
    emitByHost.current = true;
    try {
      setContextId(next);
    } finally {
      emitByHost.current = false;
    }
  }, []);
  const hrefRef = useRef(href);
  hrefRef.current = href;
  const [scopeReload, setScopeReload] = useState(0);
  const refreshScope = useCallback(() => {
    setScopeReload((n) => n + 1);
  }, []);
  const autoScopeRefreshRef = useRef<{ key: string; at: number } | null>(null);
  const launchHintRef = useRef(screenLaunch);
  launchHintRef.current = screenLaunch;
  const preparedMount = useRef<{ key: string; mount: PreparedScreenMount } | null>(null);
  const [launcherRun, setLauncherRun] = useState<{ name: string; contextId: string; installDigest: string; contextRevision: number | null; contextDigest: string | null } | null>(null);
  // Context receipts are per operator/install/selection and per scoped
  // conversation visit. The browser selection only invalidates a receipt;
  // membership still comes exclusively from the fresh server response.
  const scopedConversationVisit =
    conversationRequest !== null &&
    conversationRequest.target !== null &&
    conversationRequest.contextTarget !== null
      ? conversationRequest.visit
      : null;
  const readInputKey = JSON.stringify([
    installId,
    viewer.operator,
    screenViewer,
    viewer.readOnly,
    scopeReload,
    // CAD-2534: initial context adoption derives from the contexts response we
    // just fetched, so keeping `contextId` out avoids a Round-2 re-fetch.
    scopedConversationVisit,
  ]);
  const readVersionRef = useRef({ inputKey: "", version: 0 });
  if (readVersionRef.current.inputKey !== readInputKey) {
    readVersionRef.current = {
      inputKey: readInputKey,
      version: readVersionRef.current.version + 1,
    };
  }
  const receiptKey = JSON.stringify([readInputKey, readVersionRef.current.version]);
  const setupScopeKey = JSON.stringify([receiptKey, query.get("ctx")]);
  const currentReceiptKeyRef = useRef(receiptKey);
  currentReceiptKeyRef.current = receiptKey;
  const currentReadComplete = completedReceiptKey === receiptKey;
  const currentFailure = loadFailure?.key === receiptKey ? loadFailure : null;
  const loadError = currentFailure?.message ?? null;
  const loading = screenViewer
    ? requestLoading || !currentReadComplete
    : requestLoading;
  const receiptReady =
    screenViewer &&
    currentReadComplete &&
    loadError === null &&
    installation?.install_id === installId;
  // Outlet state lives in the URL (`ctx`, `appview`, `record`) so
  // direct links and browser back keep scope.
  const view: OutletView = query.get("appview") === "new" ? "new" : "list";
  const recordId = query.get("record");
  const mediaTarget = useRef<MediaComposerTarget | null>(null);
  const registerMediaTarget = useCallback((target: MediaComposerTarget) => {
    mediaTarget.current = target;
    return () => { if (mediaTarget.current === target) mediaTarget.current = null; };
  }, []);
  // Explicit choices persist; content navigation only selects the narrow pane.
  const [chatChoice, setChatCollapsed] = useChatCollapsed(installId);
  const [narrow, setNarrow] = useState(() => window.innerWidth < 1024);
  const [navigationPane, setNavigationPane] = useState<{ installId: string; pane: "workspace" | "chat" } | null>(null);
  const initialAppNavigation = useRef<string | null>(installId);
  useEffect(() => {
    const resize = () => {
      const next = window.innerWidth < 1024;
      setNarrow(next);
      if (!next) setNavigationPane((current) => current?.pane === "workspace" ? null : current);
    };
    window.addEventListener("resize", resize);
    return () => window.removeEventListener("resize", resize);
  }, []);
  const [pendingDecision, setPendingDecision] = useState({ installId, pending: false });
  const [waitingReply, setWaitingReply] = useState(false);
  const [appChatPrompt, setAppChatPrompt] = useState<{ id: number; installId: string; text: string } | null>(null);
  const promptSeqRef = useRef(0);
  useEffect(() => {
    setAppChatPrompt(null);
  }, [installId]);
  // Re-key the reporter so cached permissions replay when the installation changes.
  const reportPendingDecision = useCallback((pending: boolean) => {
    setPendingDecision({ installId, pending });
  }, [installId]);
  const pendingForInstall = pendingDecision.installId === installId && pendingDecision.pending;
  const selectedPane = navigationPane?.installId === installId ? navigationPane.pane : null;
  const chatCollapsed = selectedPane === "chat" ? false :
    (narrow && selectedPane === "workspace") || resolveChatCollapsed(chatChoice, installId, pendingForInstall);
  useEffect(() => {
    if (pendingForInstall) setNavigationPane((current) => current?.pane === "workspace" ? null : current);
  }, [installId, pendingForInstall]);
  const chatToggleRef = useRef<HTMLButtonElement | null>(null);
  const collapseChat = useCallback((collapsed: boolean) => {
    initialAppNavigation.current = null;
    setNavigationPane(null);
    setChatCollapsed(collapsed);
    if (collapsed) chatToggleRef.current?.focus({ preventScroll: true });
  }, [setChatCollapsed]);
  // CAD-861: the app-views/v1 contract preview is a dev-only overlay
  // keyed by `contract-preview` in the URL — it never mounts in a
  // production bundle and never replaces the trusted outlet by default.
  const previewKey = isDev ? contractPreviewKey(query) : null;
  // Installation switches reset outlet state but keep the chat: the
  // first mount preserves direct links, later switches strip them.
  const firstInstall = useRef(installId);
  const handledQuery = useRef<string | undefined>(undefined);
  const [adoptedContextKey, setAdoptedContextKey] = useState<string | null>(null);

  // CAD-1193: the render right after an installId switch still holds
  // the departed installation's receipt state — React commits the new
  // route before the reset effect below runs. That state is pending
  // receipts for THIS route: nothing may read it as the new
  // installation's binding, scope or contexts. Resetting here (before
  // `activeIds`, `binding` and `scope` are computed) is React's
  // documented adjust-state-during-render pattern — the states settle
  // in the same commit, so the stale install/context pair never
  // reaches Conversation, AssistantOperations or the outlet. The
  // effect below still does the real cleanup (query strip, notice).
  // `loadError` is keyed to the departed route's receiptKey, so the
  // keyed `loadFailure` needs no clearing here — the new route's
  // `loadError` computes to null and the stale entry is overwritten
  // by the switch effect's `setLoadFailure(null)`.
  if (firstInstall.current !== installId && (installation !== null || contexts.length > 0 || contextId !== "" || linkNotice !== null || loadError !== null || launcherRun !== null || screenState !== "loading")) {
    setInstallation(null);
    setScreenNavigation(null);
    setContexts([]);
    setContextId("");
    setLinkNotice(null);
    setLauncherRun(null);
    setScreenState("loading");
  }
  // Receipts count only when they are the current route's verified
  // ones: a departed install's `installation`/`contexts`, or a load
  // that has not answered yet, leaves the scope unresolved.
  const receiptsPending = !receiptReady || installation === null || installation.install_id !== installId || loading || loadError !== null;

  // Every internal query write marks the resulting key as handled, so
  // the adoption effect below only answers external URL changes
  // (direct links, browser back/forward) — never our own writes.
  const queryKey = (
    ctx: string | null,
    record: string | null,
    appview: string | null,
  ) => JSON.stringify([installId, ctx, record, appview]);
  const writeQuery = useCallback(
    (
      patch: {
        appview?: OutletView | null;
        record?: string | null;
        conversation?: string | null;
        clearContractPreview?: boolean;
        screenRoute?: { patch: RoutePatch; navigation: ScreenNavigation };
      },
      opts?: { replace?: boolean },
    ) => {
      const [path, search] = href.split("?");
      const q = new URLSearchParams(search ?? "");
      // Single-context mode: the URL never carries a context selector for
      // new work. A conversation link keeps its `ctx` claim only so the
      // conversation gate can verify or refuse it; the scope itself is
      // resolved independently of the URL.
      if (patch.appview !== undefined) {
        if (patch.appview === null || patch.appview === "list") q.delete("appview");
        else q.set("appview", patch.appview);
        // CAD-1058: `segment` is the New campaign dialog's preselect; it
        // never outlives the dialog (cancel, create or any other view).
        if (patch.appview !== "new") q.delete("segment");
      }
      if (patch.record !== undefined) {
        if (patch.record === null) q.delete("record");
        else q.set("record", patch.record);
      }
      if (patch.conversation !== undefined) {
        if (patch.conversation === null) q.delete("conversation");
        else q.set("conversation", patch.conversation);
      }
      if (!q.has("conversation")) q.delete("ctx");
      if (patch.screenRoute) {
        const { patch: route, navigation } = patch.screenRoute;
        // Closed app-local selectors only. Native scope, session, conversation
        // and recovery parameters cannot be named by this adapter.
        const safe = parseRoutePatch({ ...route }, navigation);
        if (!safe) return;
        if (safe.section !== undefined) {
          if (safe.section === navigation.default_section) q.delete(navigation.section_query);
          else q.set(navigation.section_query, safe.section);
        }
        if (safe.view !== undefined) {
          if (safe.view === "list") { q.delete("appview"); q.delete("segment"); }
          else q.set("appview", "new");
        }
        for (const [field, parameter] of [["record_id", "record"], ["segment_id", "segment"]] as const) {
          if (safe[field] !== undefined) { if (safe[field] === null) q.delete(parameter); else q.set(parameter, safe[field]); }
        }
        // CAD-2555 — a patch that carries `params` replaces the page's whole set (`{}` clears it).
        if (safe.params !== undefined) setQueryParams(q, safe.params);
      }
      if (patch.clearContractPreview) {
        q.delete("contract-preview");
        q.delete("contract-preview-view");
      }
      const adoptedKey = queryKey(q.get("ctx"), q.get("record"), q.get("appview"));
      handledQuery.current = adoptedKey;
      setAdoptedContextKey(adoptedKey);
      const s = q.toString();
      navigate(path + (s ? `?${s}` : ""), { replace: opts?.replace });
    },
    [href, installId],
  );

  // Verified installation/context receipts. A current key mismatch is
  // pending synchronously (before this effect runs); stale requests cannot
  // publish data or settle loading after selection/install/unmount changes.
  useEffect(() => {
    let current = true;
    const controller = new AbortController();
    const isCurrent = () =>
      current &&
      !controller.signal.aborted &&
      currentReceiptKeyRef.current === receiptKey;
    // CAD-1193: `null` (still checking/unavailable) is not a refusal —
    // wait for the resolved role rather than painting a sign-in, and
    // never issue the protected detail/context reads before
    // `operator === true`.
    if (!screenViewer) {
      setRequestLoading(false);
      return () => {
        current = false;
        controller.abort();
      };
    }
    setRequestLoading(true);
    const hint = launchHintRef.current;
    const launchHref = hrefRef.current;
    let ownedMount: PreparedScreenMount | undefined;
    const readScope = async (): Promise<[Installation, AppContext[]]> => {
      if (hint && mayPrepareScreenLaunch(viewer) && !launchHref.includes("?")) {
        // A replayed effect must not take the committed route's only receipt.
        await Promise.resolve();
        controller.signal.throwIfAborted();
        const early = takeRouteScreenLaunch?.(launchHref, controller.signal);
        const launch = await (early?.result ?? readScreenLaunch({ installId, ...hint }, controller.signal));
        early?.signal.throwIfAborted();
        if (launch) {
          if (isCurrent() && hrefRef.current === launchHref) {
            ownedMount = launch.mount;
            preparedMount.current = { key: receiptKey, mount: ownedMount };
          } else {
            launch.mount.discard();
          }
          return launch.scope;
        }
      } else {
        takeRouteScreenLaunch?.(null, controller.signal);
      }
      return readAppScopeFresh(installId, controller.signal);
    };
    readScope()
      .then(([next, nextContexts]) => {
        if (!isCurrent()) return;
        const search = hrefRef.current.split("?")[1] ?? "";
        const currentQuery = new URLSearchParams(search);
        const urlCtx = currentQuery.get("ctx");
        const urlRecord = currentQuery.get("record");
        const urlView = currentQuery.get("appview");
        const nextActive = nextContexts.filter((c) => c.state === "active");
        if (
          urlCtx === null &&
          urlRecord === null &&
          urlView === null &&
          (nextActive.length === 1 || (nextActive.length === 0 && !wantsGeneralContext(next)))
        ) {
          const cleanKey = JSON.stringify([installId, null, null, null]);
          handledQuery.current = cleanKey;
          setAdoptedContextKey(cleanKey);
          adoptScope(nextActive[0]?.id ?? "");
        }
        setInstallation(next);
        setContexts(nextContexts);
        setLoadFailure(null);
        setCompletedReceiptKey(receiptKey);
      })
      .catch((e: unknown) => {
        if (isCurrent()) {
          if (e instanceof ApiError && [401, 403, 404].includes(e.status)) {
            if (e.status === 401 || e.status === 403) purgeDisplayCache();
            dropWorkspaceAppSnapshot(installId);
          }
          setLoadFailure({
            key: receiptKey,
            message: e instanceof Error ? e.message : "Could not load this app",
            screen: e instanceof ScreenLaunchError ? e.failure : undefined,
          });
          setCompletedReceiptKey(receiptKey);
        }
      })
      .finally(() => {
        if (isCurrent()) setRequestLoading(false);
      });
    return () => {
      current = false;
      ownedMount?.discard();
      if (preparedMount.current?.key === receiptKey) preparedMount.current = null;
      controller.abort();
    };
  }, [installId, receiptKey, screenViewer, takeRouteScreenLaunch, viewer.operator, viewer.readOnly, viewer.screenReader]);

  // CAD-1519/CAD-1702: an app that mounts a screen (including Social's
  // native workspace) and has no active context gets its General context on
  // the operator's first open. The setup is retriable in place; the request
  // identity is installation-stable and its result is adopted only while
  // this verified receipt is still current.
  useEffect(() => {
    if (
      !receiptReady ||
      !wantsGeneralContext(installation) ||
      contexts.some((context) => context.state === "active") ||
      viewer.operator !== true ||
      viewer.readOnly
    ) return;
    let current = true;
    const isCurrent = () => current && currentReceiptKeyRef.current === receiptKey;
    const create = (requestId: string) =>
      workspaceApps.createContext(installId, {
        label: "General",
        input_defaults: {},
        request_id: requestId,
      });
    const activeRow = (created: AppContext | null | undefined) =>
      created && created.install_id === installId && typeof created.id === "string" && created.state === "active"
        ? created
        : null;
    setGeneralSetup({ key: setupScopeKey, error: null });
    // Recovery identity is derived from the installation's context history,
    // so it advances past every archived generation: a second recovery after
    // another archive uses a new id, while concurrent tabs reading the same
    // history converge on the same one.
    const recoveryRequestId = () => `general-${installId}-${contexts.length}`;
    const createGeneral = async () => {
      try {
        const row = activeRow(await create(`general-${installId}`));
        if (row !== null) return row;
      } catch (error) {
        // The store rejects a replayed request id whose context was
        // archived. The HTTP boundary reports that as a generic conflict,
        // so recover once under a deterministic id: stable across tabs, so
        // concurrent recoveries still converge on one context.
        if (!(error instanceof ApiError && error.status === 409)) throw error;
      }
      return activeRow(await create(recoveryRequestId()));
    };
    createGeneral()
      .then((row) => {
        if (!isCurrent()) return;
        if (row === null) {
          setGeneralSetup({ key: setupScopeKey, error: "App setup did not return an active context. Retry setup or ask an administrator to review this installation." });
          return;
        }
        handledQuery.current = undefined;
        setContexts((previous) => previous.some((context) => context.id === row.id) ? previous : [...previous, row]);
        setGeneralSetup(null);
      }).catch((error: unknown) => {
      if (!isCurrent()) return;
      setGeneralSetup({
        key: setupScopeKey,
        error: error instanceof Error
          ? `App setup failed: ${error.message}`
          : "App setup failed. Retry setup or ask an administrator to review this installation.",
      });
    });
    return () => { current = false; };
  }, [contexts, generalSetupAttempt, installation, installId, receiptKey, receiptReady, setupScopeKey, viewer.operator, viewer.readOnly]);

  const effectiveNavigation = useMemo(
    () => screenNavigation ?? parseNavigation(installation?.navigation),
    [installation?.navigation, screenNavigation],
  );
  // A direct link reveals its destination without changing the saved chat
  // preference; an explicit toggle after navigation still wins.
  useEffect(() => {
    if (initialAppNavigation.current === null) return;
    if (initialAppNavigation.current !== installId) {
      initialAppNavigation.current = null;
      return;
    }
    const search = href.split("?")[1] ?? "";
    const params = new URLSearchParams(search);
    if (params.has("conversation")) {
      initialAppNavigation.current = null;
      setNavigationPane({ installId, pane: "chat" });
      return;
    }
    if (!narrow) {
      initialAppNavigation.current = null;
      return;
    }
    if (params.has("record") || params.get("appview") === "new" ||
      (effectiveNavigation !== null && sectionFromSearch(search, effectiveNavigation) !== effectiveNavigation.default_section)) {
      initialAppNavigation.current = null;
      setNavigationPane({ installId, pane: "workspace" });
    } else if (effectiveNavigation !== null) {
      initialAppNavigation.current = null;
    }
  }, [effectiveNavigation, href, installId, narrow]);
  // Explicit content or conversation navigation reveals its destination.
  const previousAppNavigation = useRef({ installId, href });
  useEffect(() => {
    const previous = previousAppNavigation.current;
    previousAppNavigation.current = { installId, href };
    if (previous.installId === installId && previous.href === href) return;
    const previousSearch = previous.href.split("?")[1] ?? "";
    const currentSearch = href.split("?")[1] ?? "";
    const before = new URLSearchParams(previousSearch);
    const after = new URLSearchParams(currentSearch);
    if (before.get("conversation") !== after.get("conversation")) {
      initialAppNavigation.current = null;
      if (after.has("conversation")) {
        setNavigationPane({ installId, pane: "chat" });
        return;
      }
      setNavigationPane(null);
    }
    if (window.innerWidth >= 1024) return;
    const sectionChanged = effectiveNavigation !== null &&
      sectionFromSearch(previousSearch, effectiveNavigation) !== sectionFromSearch(currentSearch, effectiveNavigation);
    if (previous.installId !== installId || sectionChanged ||
      before.get("record") !== after.get("record") ||
      (before.get("appview") === "new") !== (after.get("appview") === "new")) {
      setNavigationPane({ installId, pane: "workspace" });
    }
  }, [effectiveNavigation, href, installId]);

  // Board-level App menu identity: report the verified receipt (or
  // null while it is loading, failed, or belongs to another install)
  // so the shared sidebar/phone menu can nest this installation's
  // sections. Clearing on cleanup keeps a departed installation from
  // lingering in host navigation.
  useEffect(() => {
    if (!onInstallation) return;
    if (receiptReady && installation && installation.install_id === installId) {
      onInstallation({
        installId,
        kind: installation.name,
        title: installation.title || installation.name,
        navigation: effectiveNavigation,
        i18n: parseAppDisplayI18n(installation.i18n, { wire: true }) ?? displayI18nFromListing(installation.listing?.i18n, { wire: true }),
      });
    } else {
      onInstallation(null);
    }
    return () => onInstallation(null);
  }, [effectiveNavigation, installId, installation, onInstallation, receiptReady]);
  // In-workspace scope changes (Social's picker, a screen's saved-context
  // verb) persist and emit through contextSelection. The shell applies the
  // emission to its own selection — the one scope chat, screen and the run
  // launcher share — and keeps the URL truthful: a deliberate in-workspace
  // pick drops a stale conversation/record view that was bound to the
  // previous scope. Host-driven writes (URL adoption, setup) flag out so
  // their emit cannot rewrite the authored URL they came from.
  // Installation switch: stale outlet state must never follow the
  // operator across the boundary. The first mount keeps direct links.
  useEffect(() => {
    if (firstInstall.current === installId) return;
    firstInstall.current = installId;
    handledQuery.current = undefined;
    // The render-phase reset above already cleared the departed
    // installation's state on this commit; setting it again here is a
    // no-op for anything already mounted on the new route, but keeps
    // the reset self-contained for paths that skipped the render gate.
    setInstallation(null);
    setContexts([]);
    setLoadFailure(null);
    setLinkNotice(null);
    setContextId("");
    setScreenState("loading");
    writeQuery({ appview: null, record: null, conversation: null, clearContractPreview: true }, { replace: true });
    // The strip marks the emptied query handled: unmark so adoption
    // still runs once the new installation's contexts load.
    handledQuery.current = undefined;
    setAdoptedContextKey(null);
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [installId]);

  const activeContexts = useMemo(
    () => (receiptReady ? contexts.filter((c) => c.state === "active") : []),
    [contexts, receiptReady],
  );
  const activeIds = useMemo(() => activeContexts.map((c) => c.id), [activeContexts]);
  const needsSetup = receiptReady && wantsGeneralContext(installation) && activeIds.length === 0;
  const generalSetupError = generalSetup?.key === setupScopeKey ? generalSetup.error : null;
  const canRetryGeneralSetup = viewer.operator === true && !viewer.readOnly;

  // The default selection for this install's screens: a declared screen
  // has no in-shell picker moment, so a lone active context wins there
  // over a fresh/empty remembered choice (`screenContext`); the picker
  // view keeps remembered choice. Stale nonempty ids resolve to the
  // stale id itself — the binding refuses, never an auto-retarget.
  // Storage is read here, once, in the owner — resolvers take data only.
  // Single-company mode: the workspace has exactly one active app context.
  // It is the scope for every screen, chat and run; nothing remembers or
  // switches a selection.
  const fallbackContext = () => activeIds[0] ?? "";
  const autoRefreshScope = useCallback((reportedDigest: string) => {
    const currentDigest = installation?.digest ?? "";
    const key = JSON.stringify([installId, currentDigest, reportedDigest]);
    const now = Date.now();
    const prev = autoScopeRefreshRef.current;
    if (prev && prev.key === key && now - prev.at < 30_000) return false;
    autoScopeRefreshRef.current = { key, at: now };
    setScopeReload((n) => n + 1);
    return true;
  }, [installId, installation?.digest]);

  // Adopt the URL's context once contexts load, and on later external
  // URL changes (browser back). A linked context must be active here;
  // a stale, inactive or ambiguous link clears the selection with a
  // notice instead of guessing. Malformed record ids are stripped.
  useEffect(() => {
    // The loaded receipts must belong to this installation: on a
    // switch commit the state still holds the previous install while
    // the URL already names the next one — adopting there would clear
    // or poison the wrong scope.
    if (!receiptReady || loading || installation === null || installation.install_id !== installId) return;
    const urlCtx = query.get("ctx");
    const urlRecord = query.get("record");
    const urlView = query.get("appview");
    // A rewrite this pass emits is still "external" until adoption has
    // run against it: marking only the pre-write URL handled and
    // returning would let the next pass re-enter, and marking the
    // rewritten URL handled would make the next pass return early and
    // never adopt the surviving ctx (the cold deep-link defect). So
    // adoption is fall-through, not early-return: normalize each
    // param, then act on the still-valid remainder.
    const incomingQueryKey = queryKey(urlCtx, urlRecord, urlView);
    if (handledQuery.current === incomingQueryKey) {
      setAdoptedContextKey(incomingQueryKey);
      return;
    }
    handledQuery.current = incomingQueryKey;
    setAdoptedContextKey(incomingQueryKey);
    let badRecord = false;
    if (urlRecord !== null) {
      try {
        assertRecordId(urlRecord);
      } catch {
        badRecord = true;
      }
    }
    const staleCtx = urlCtx !== null && !activeIds.includes(urlCtx);
    // Single-company mode: with exactly one active context a scopeless
    // record link is unambiguous, so it resolves to that context.
    const soleContext = urlCtx === null && urlRecord !== null && !badRecord && activeIds.length === 1;
    const scopelessRecord = urlCtx === null && urlRecord !== null && !badRecord && !soleContext;
    let legacyMismatch = false;
    if (staleCtx) {
      // The linked context died since the link was authored: adopt the
      // fallback (like returning to the app) and say so.
      adoptScope(fallbackContext());
      setLinkNotice("The linked context is not active in this installation — the selection was cleared.");
    } else if (soleContext) {
      adoptScope(activeIds[0]);
      setLinkNotice(null);
    } else if (scopelessRecord) {
      // A record link without scope is ambiguous: refuse it with a
      // notice rather than guessing which context it names.
      adoptScope(fallbackContext());
      setLinkNotice("The record link names no context — the selection was cleared.");
    } else if (urlCtx !== null) {
      // A legacy `?ctx=` selector is validation evidence, never an
      // alternate scope: the workspace's single active context is the
      // authority, so a link cannot bind new work to a different one.
      const resolved = fallbackContext();
      adoptScope(resolved);
      legacyMismatch = urlCtx !== resolved;
      setLinkNotice(
        urlCtx === resolved
          ? null
          : "The linked context is not this workspace's active scope — the workspace context was used.",
      );
    } else {
      adoptScope(fallbackContext());
    }
    // One normalized write emits every strip at once. A conversation link
    // keeps its `ctx` claim (writeQuery preserves it while a conversation
    // param exists) so the gate can verify or refuse it; everything else
    // loses its selector here.
    if (badRecord || staleCtx || scopelessRecord || soleContext || legacyMismatch || urlCtx !== null) {
      writeQuery(
        {
          record: badRecord || staleCtx || scopelessRecord || legacyMismatch ? null : undefined,
          appview: staleCtx || legacyMismatch ? null : undefined,
        },
        { replace: true },
      );
    }
  }, [loading, receiptReady, installation, activeIds, query, installId, writeQuery]);
  // The App binding for chat sends: install plus the one verified
  // shell scope (every app view, social included). CAD-1193: receipts
  // pending (loading, a failed load, or a departed installation still
  // held on this commit) mean the wanted context is "" — no
  // install/context pair is exposed, so AssistantOperations runs zero
  // scoped reads instead of querying the new install with the old
  // context. Plain chat stays; nothing invents or auto-binds a
  // context. A selected context that is no longer active blocks the
  // send early with a clear message; the server re-proves every
  // binding on send regardless.
  const verified = receiptReady === true && installation !== null && installation.install_id === installId;
  const contextAdoptionReady = adoptedContextKey === queryKey(query.get("ctx"), query.get("record"), query.get("appview"));
  const wantedContext = receiptsPending || !contextAdoptionReady ? "" : contextId;
  const bindingUnavailableError = loadError ??
    (viewer.operator === false
      ? "Sign in as the operator to verify this app context before sending."
      : viewer.operator === null
        ? viewer.access === "unavailable"
          ? "Access could not be confirmed. Retry the access check before sending."
          : "The board is still checking access. Wait before sending."
        : loading || !contextAdoptionReady
          ? "The current app context is still being verified. Wait before sending."
          : "The current app context could not be verified. Retry before sending.");
  const binding: ChatBinding = verified && contextAdoptionReady
    ? chatBinding({ installId, wanted: wantedContext, known: true, activeIds })
    : { scope: null, error: bindingUnavailableError };
  const contextProofStatus = loadError !== null || (viewer.operator === false && !loading)
    ? "failed"
    : loading || !verified || !contextAdoptionReady
      ? "pending"
      : "ready";
  const conversationContextProof = {
    status: contextProofStatus as "pending" | "ready" | "failed",
    contextId: binding.scope?.context_id ?? null,
    error: contextProofStatus === "failed"
      ? loadError ?? "The current app context could not be verified."
      : binding.error ?? (binding.scope === null ? "No active app context is available." : null),
  };
  // The outlet's scope follows the same rule — a context id is only
  // ever named alongside an installation receipt that proved it.
  const scope: HostScope = { installId, contextId: receiptsPending || !contextAdoptionReady ? "" : contextId };
  // CAD-813: the Campaigns page mints assistant proposal requests
  // against the operator's most recent chat message stamped by the
  // daemon with exactly this scope. The id travels as ordinary
  // shell state — read back from the shared master-thread store,
  // never a global — so a message bound to another install or
  // context can never mint here.

  const screenRoute = (patch: RoutePatch, navigation: ScreenNavigation) => {
    // CAD-1537: a route patch only rewrites this page's URL, so a read-only
    // screen viewer may navigate too.
    if (receiptReady && contextAdoptionReady && scope.contextId && (viewer.operator === true && !viewer.readOnly || viewer.screenReader === true)) writeQuery({ screenRoute: { patch, navigation } }, { replace: patch.replace });
  };
  const attachMediaReference: MediaChatAttach = async (selected, actionToken, isCurrent) => {
    const target = mediaTarget.current;
    if (!isCurrent() || !receiptReady || !contextAdoptionReady || !scope.contextId ||
        viewer.operator !== true || viewer.readOnly || !target ||
        target.scope.install_id !== scope.installId || target.scope.context_id !== scope.contextId)
      throw new Error("The current chat draft is not ready for an image.");
    const owner = composerScope(target.composerKey);
    if (owner !== undefined && (owner === null || owner.install_id !== target.scope.install_id ||
        owner.context_id !== target.scope.context_id))
      throw new Error("Return to this draft's original app context before attaching an image.");
    const request = beginLibraryImagePin(target.composerKey);
    if (request === null) throw new Error("Wait for the current message to finish before attaching an image.");
    collapseChat(false);
    try {
      const out = await workspaceApps.mediaChatAttach({
        action_token: actionToken,
        asset_id: selected.asset_id,
        expected_revision: selected.expected_revision,
        conversation_id: target.conversationId,
      });
      const command = out.host_command;
      const pin = command?.args;
      if (!isCurrent() || Object.keys(out).sort().join() !== "asset_id,host_command,revision" ||
          out.asset_id !== selected.asset_id || out.revision !== selected.expected_revision ||
          !command || Object.keys(command).sort().join() !== "args,conversation_id,operation" ||
          command.operation !== "media.chat.attach" || command.conversation_id !== target.conversationId ||
          !pin || Object.keys(pin).sort().join() !== "asset_id,context_id,install_id,media_type,preview,revision,sha256,title" ||
          pin.install_id !== target.scope.install_id || pin.context_id !== target.scope.context_id ||
          pin.asset_id !== selected.asset_id || pin.revision !== selected.expected_revision ||
          typeof pin.sha256 !== "string" || !/^sha256:[a-f0-9]{64}$/.test(pin.sha256) ||
          !["image/png", "image/jpeg", "image/webp"].includes(pin.media_type) ||
          typeof pin.title !== "string" || typeof pin.preview !== "string" || pin.preview.length > 131100 ||
          !/^data:image\/jpeg;base64,[A-Za-z0-9+/]+={0,2}$/.test(pin.preview))
        throw new Error("The host did not accept that image for this chat.");
      if (!settleLibraryImagePin(request, {
        asset_id: pin.asset_id, revision: pin.revision, sha256: pin.sha256,
        media_type: pin.media_type, title: pin.title || "Library image", preview: pin.preview,
      })) throw new Error("That image attachment was replaced or removed.");
      return { asset_id: out.asset_id, revision: out.revision };
    } catch (error) {
      settleLibraryImagePin(request, null);
      throw error;
    }
  };
  const screenCommand = (command: HostCommand) => {
    if (!receiptReady || !contextAdoptionReady || !scope.contextId || viewer.operator !== true || viewer.readOnly) return;
    if (command.operation === "smtp.manage") { navigate(EMAIL_SENDING_HREF); return; }
    if (command.operation === "connections.connect") {
      const url = hostedConnectCommandUrl(command.args);
      if (url) window.location.assign(url);
      return;
    }
    if (command.operation === "chat.campaign.open" || command.operation === "chat.campaign.brief") {
      const campaign = command.args.campaign_id;
      if (typeof campaign !== "string" || !/^[A-Za-z0-9_-]{1,128}$/.test(campaign)) return;
      // Selection only. The protected server executor has already validated
      // scope and, for a brief, enqueued the host-minted message under its fence.
      if (command.conversation_id) selectConversation(installId, command.conversation_id);
      else setDraftSubject(installId, campaignSubject(campaign));
      if (command.operation === "chat.campaign.brief") void conversationList(installId).refresh();
      collapseChat(false);
    }
    if (command.operation === "chat.whatsapp.open" || command.operation === "chat.whatsapp.brief") {
      // CAD-1636: the subject chat of one WhatsApp conversation; same selection-only rule.
      const conversation = command.args.conversation_id;
      if (typeof conversation !== "string" || !/^[A-Za-z0-9_.:-]{1,128}$/.test(conversation)) return;
      if (command.conversation_id) selectConversation(installId, command.conversation_id);
      else setDraftSubject(installId, whatsappSubject(conversation));
      if (command.operation === "chat.whatsapp.brief") void conversationList(installId).refresh();
      collapseChat(false);
    }
  };
  const title = installation
    ? localizedAppTitle(
        {
          title: installation.title || installation.name,
          i18n: parseAppDisplayI18n(installation.i18n, { wire: true }),
          listing: installation.listing,
        },
        locale,
        t,
      ) || t("App")
    : (initialTitle || t("App"));
  const interceptMcpConnect = useCallback(
    (args: Record<string, unknown>, signal?: AbortSignal) => {
      if (!installation || viewer.operator !== true || viewer.readOnly) {
        return Promise.resolve(undefined);
      }
      if (signal?.aborted) {
        return Promise.resolve({ ok: false as const, refusal: { code: "cancelled", text: t("Request was cancelled.") } });
      }
      const sectionKey = installation.name;
      const section = typeof args.section === "string" && /^[a-z][a-z0-9_-]{0,31}$/.test(args.section)
        ? args.section
        : undefined;
      const queryParams = new URLSearchParams();
      if (section) queryParams.set(sectionKey, section);
      const baseReturn = `${window.location.origin}/apps/${encodeURIComponent(installation.name)}`;
      const returnTo = queryParams.size > 0 ? `${baseReturn}?${queryParams.toString()}` : baseReturn;
      return new Promise<ActionResult | undefined>((resolve) => {
        if (signal) {
          signal.addEventListener(
            "abort",
            () => {
              setMcpConnectRequest(null);
              resolve({ ok: false, refusal: { code: "cancelled", text: t("Request was cancelled.") } });
            },
            { once: true },
          );
        }
        setMcpConnectRequest((prev) => {
          prev?.resolve({ ok: false, refusal: { code: "cancelled", text: "Authorization cancelled." } });
          return {
            appName: installation.name,
            appTitle: title,
            ...(typeof args.endpoint_url === "string" ? { endpointUrl: args.endpoint_url } : {}),
            ...(typeof args.name === "string" ? { name: args.name } : {}),
            ...(Array.isArray(args.required_scopes)
              ? { requiredScopes: args.required_scopes.filter((s): s is string => typeof s === "string") }
              : {}),
            ...(section ? { section } : {}),
            ...(typeof args.connection_id === "string" ? { connectionId: args.connection_id } : {}),
            returnTo,
            resolve,
          };
        });
      });
    },
    [installation, viewer.operator, viewer.readOnly, title, t],
  );
  const isSocial = isSocialContent(installation);
  const initialScope = useMemo(
    () => (installation && installation.install_id === installId ? { installation, contexts } : undefined),
    [installation, contexts, installId],
  );
  // The chat's descriptor comes from the installation's own approved package
  // (served pinned to its digest); with none, the pane is plain shared chat.
  // CAD-1174: with a single active scope the context concept is not a
  // choice — the operator never sees it. `General` is the one scope an
  // installation gets when it has none (created above).
  const singleScope = verified && activeContexts.length <= 1;
  const chatProjection = useAppChatProjection(
    installId,
    verified ? installation.digest : null,
    verified ? installation.name : null,
  );
  const rawChatDescriptor = chatProjection.projection?.chat ?? null;
  const chatDescriptor = useMemo(
    () => (rawChatDescriptor ? localizeAppChat(rawChatDescriptor, locale, t) : null),
    [rawChatDescriptor, locale, t],
  );
  const customerContext = activeContexts.find((item) => item.id === binding.scope?.context_id);
  const customerChatReady = verified && contextAdoptionReady && !loading && !chatProjection.loading &&
    viewer.operator === true && !viewer.readOnly && installation?.name === "crm" &&
    binding.scope !== null && customerContext !== undefined &&
    rawChatDescriptor?.subjects.some((subject) => subject.kind === "customer") === true;
  const customerChatKey = customerChatReady && installation && customerContext
    ? JSON.stringify([installId, installation.digest, customerContext.id, customerContext.revision, customerContext.digest])
    : null;
  const customerChatOwner = useRef<{ key: string | null; visit: number }>({ key: null, visit: 0 });
  if (customerChatOwner.current.key !== customerChatKey) {
    customerChatOwner.current = { key: customerChatKey, visit: customerChatOwner.current.visit + 1 };
  }
  const customerChat = customerChatReady && customerChatKey !== null && binding.scope !== null
    ? async (recordId: string, isCurrent: () => boolean) => {
        const visit = customerChatOwner.current.visit;
        const stillCurrent = () => isCurrent() && customerChatOwner.current.key === customerChatKey &&
          customerChatOwner.current.visit === visit;
        if (!stillCurrent()) return;
        await createConversation(installId, binding.scope!.context_id, `customer:${recordId}`, { shouldSelect: stillCurrent });
        if (stillCurrent()) collapseChat(false);
      }
    : null;
  // The chat descriptor's screen id (D5): the mounted screen's declared
  // section when it declares navigation, else its screen tag.
  const section = effectiveNavigation ? sectionFromSearch(href.split("?")[1] ?? "", effectiveNavigation) : null;
  const isWabaConnection =
    installation?.name === "waba" &&
    (section === "connection" || query.get("waba") === "connection");
  const wabaInitialMode = parseWhatsAppModeParam(query.get("mode"));
  const [wabaFallbackInstallId, setWabaFallbackInstallId] = useState<string | null>(null);
  const [wabaScreenRevision, setWabaScreenRevision] = useState(0);
  const wabaHostFallback =
    wabaFallbackInstallId === installId || isMarkedWhatsAppSettingsUnsupported(installId);
  const isWabaSettingsActive =
    isWabaConnection &&
    !wabaHostFallback &&
    ((viewer.operator === true && !viewer.readOnly) || viewer.screenReader === true);
  const isNativeBackdoor = query.get("screen") === "native";
  const canMountScreen = isSocial
    ? Boolean(children) && viewer.operator !== null
    : (viewer.operator === true && !viewer.readOnly) || viewer.screenReader === true;
  const expectsScreen =
    receiptReady &&
    contextAdoptionReady &&
    installation !== null &&
    !needsSetup &&
    previewKey === null &&
    loadError === null &&
    !isWabaSettingsActive &&
    !isNativeBackdoor &&
    canMountScreen &&
    screenTag(installation) !== null;
  const showUnifiedLoading =
    loading ||
    (receiptReady && !needsSetup && !contextAdoptionReady && loadError === null) ||
    (expectsScreen && screenState === "loading");
  const chatScreen = chatScreenFor(installation, verified, section, view);
  const currentHeaderSection = verified && effectiveNavigation && section !== effectiveNavigation.default_section
    ? effectiveNavigation.sections.find((item) => item.id === section) ?? null
    : null;
  const headerSection = currentHeaderSection
    ? localizedSectionLabel(currentHeaderSection, locale, t)
    : verified && view === "new" ? t("New") : null;
  const appParentHref = appSectionHref(href, effectiveNavigation);
  // `open-view` card action: a declared section of the mounted screen, or
  // the generic list/new view, within this installation and context.
  const openView = useCallback(
    (target: string) => {
      if (effectiveNavigation) {
        if (effectiveNavigation.sections.some((s) => s.id === target)) {
          writeQuery({ screenRoute: { patch: { section: target, view: "list", record_id: null }, navigation: effectiveNavigation } });
        }
      } else if (target === "list" || target === "new") {
        writeQuery({ appview: target === "list" ? null : target, record: null });
      }
    },
    [effectiveNavigation, writeQuery],
  );

  // CAD-2512: a view card for this installation moves this page: the same
  // route patch the full-page app writes to the board URL, never a canvas tab.
  const showRoute = useCallback(
    (route: RoutePatch) => {
      // A card names its whole place, so it replaces the page's params too (CAD-2555).
      if (effectiveNavigation) writeQuery({ screenRoute: { patch: { ...route, params: route.params ?? {} }, navigation: effectiveNavigation } });
    },
    [effectiveNavigation, writeQuery],
  );

  // Capability-free local-text workflows reuse the guarded start lifecycle.
  // Host execution and priced capability calls keep their existing approval UI.
  // `scope.contextId` is exactly the context the run binds to; "" is the
  // install scope itself.
  const launchableWorkflows = verified && contextAdoptionReady && !isSocialContent(installation)
    ? (installation?.workflows ?? []).filter((flow) =>
      (flow.execution ?? "agent") !== "host" && (flow.capability_slots ?? []).length === 0)
    : [];
  const canLaunch = viewer.operator === true && !viewer.readOnly;
  const launchFlow = launcherRun !== null
    ? launchableWorkflows.find((flow) => flow.name === launcherRun.name) ?? null
    : null;
  const launcherOwnership = useRef<{ intent: typeof launcherRun; current: boolean }>({ intent: null, current: false });
  const launchContext = launcherRun === null ? undefined : contexts.find((c) => c.id === launcherRun.contextId);
  const launcherIsCurrent = canLaunch && launchFlow !== null && launcherRun !== null &&
    installation !== null && installation.install_id === installId && installation.digest === launcherRun.installDigest &&
    contextId === launcherRun.contextId &&
    (launcherRun.contextRevision === null
      ? launcherRun.contextId === ""
      : launchContext?.state === "active" && launchContext.revision === launcherRun.contextRevision && launchContext.digest === launcherRun.contextDigest);
  useLayoutEffect(() => {
    launcherOwnership.current.intent = launcherRun;
    launcherOwnership.current.current = launcherIsCurrent;
    if (launcherRun !== null && !launcherIsCurrent) {
      setLauncherRun((open) => open === launcherRun ? null : open);
    }
    return () => { launcherOwnership.current.current = false; };
  }, [launcherRun, launcherIsCurrent]);
  const [customerActionsTarget, setCustomerActionsTarget] = useState<HTMLDivElement | null>(null);

  return (
    <div className="app-shell" data-app-shell-outlet={installId} data-screen-drawer={drawerOpen ? "true" : undefined} data-screen-drawer-surface={screenDrawer || undefined}>
      {(drawerOpen || independentOpen) && <div ref={independentOpen ? drawerScrimRef : undefined} className="app-shell-screen-scrim" data-closing={independentOpen && independentClosing ? "true" : undefined} aria-hidden="true" onClick={independentOpen ? closeIndependentDrawer : closeScreenDrawer} />}
      {header?.breadcrumbs && createPortal(
        <span className="app-header-location" inert={drawerOpen || independentOpen}>
          <span className="text-ink-600" aria-hidden="true">/</span>
          {headerSection !== null ? (
            <Link href={appParentHref} className="app-header-name" title={title}>{title}</Link>
          ) : (
            <span className="app-header-name" aria-current="page" title={verified ? title : initialTitle || undefined}>
              {loading ? (initialTitle || t("Loading…")) : verified ? title : t("App")}
            </span>
          )}
          {verified && installation.version && (
            <span className="app-header-version text-micro text-ink-500" data-app-version={installation.version}>
              v{installation.version}
            </span>
          )}
          {headerSection !== null && (
            <>
              <span className="text-ink-600" aria-hidden="true">/</span>
              <span className="app-header-section" aria-current="page" title={headerSection}>{headerSection}</span>
            </>
          )}
        </span>,
        header.breadcrumbs,
      )}
      {header?.actions && createPortal(
      <div className="app-header-app-actions" inert={drawerOpen || independentOpen}>
        <div ref={setCustomerActionsTarget} className="app-header-customer-actions" />
        {verified && (launchableWorkflows.length > 0 || isDev) && <>
          <button type="button" className="header-icon app-header-more" popoverTarget={appActionsId} aria-label={t("More actions")} title={t("More actions")}>
            <IconMore size={16} />
          </button>
          <div id={appActionsId} popover="auto" className="app-header-action-menu" onClick={(event) => {
            if ((event.target as Element).closest("button, a")) event.currentTarget.hidePopover();
          }}>
        {launchableWorkflows.map((flow) => (
          <Button
            key={flow.name}
            size="sm"
            disabled={!canLaunch}
            onClick={() => {
              const scopeContext = contexts.find((c) => c.id === scope.contextId) ?? null;
              setLauncherRun({
                name: flow.name,
                contextId: scope.contextId,
                installDigest: installation?.digest ?? "",
                contextRevision: scopeContext?.revision ?? null,
                contextDigest: scopeContext?.digest ?? null,
              });
            }}
          >
            {flow.label?.trim() || `New ${flow.name}`}
          </Button>
        ))}

        {isDev && verified && (
          <a
            href={contractPreviewHref(href, previewKey === null ? "crm" : null)}
            className="lnk text-label app-shell-preview-toggle"
            data-contract-preview-toggle
            onClick={(e) => {
              e.preventDefault();
              navigate(contractPreviewHref(href, previewKey === null ? "crm" : null));
            }}
          >
            {t(previewKey === null ? "Contract preview (dev)" : "Exit contract preview")}
          </a>
        )}
          </div>
        </>}
        <button
          ref={chatToggleRef}
          type="button"
          className="app-header-assistant"
          aria-label={t(chatCollapsed ? "Expand assistant chat" : "Collapse assistant chat")}
          aria-expanded={!chatCollapsed}
          aria-controls="app-shell-chat"
          onClick={() => collapseChat(!chatCollapsed)}
        >
          <IconThreads size={14} />
          <span>{t("Assistant")}</span>
          {waitingReply && <span className="app-header-assistant-unread" role="status" aria-label={t("New reply waiting")} />}
        </button>
      </div>,
      header.actions,
      )}

      <div className="app-shell-grid" data-chat-collapsed={chatCollapsed || undefined}>
        <section id="app-shell-workspace" ref={outletRef} className="app-shell-outlet" data-app-name={installation?.name || undefined} data-screen-drawer={drawerOpen ? "true" : undefined} inert={independentOpen} aria-label={`${title} ${t("workspace")}`} role={drawerOpen ? "dialog" : undefined} aria-modal={drawerOpen ? true : undefined} tabIndex={drawerOpen ? -1 : undefined}>
          {showUnifiedLoading && (
            <AppLoadingSurface
              key="shell-loading"
              className="wa-shell-loading-overlay"
              label={t("Loading this app…")}
              title={verified ? title : initialTitle}
              variant="page"
            />
          )}
          {currentFailure?.screen ? (
            <ScreenFailurePane failure={currentFailure.screen} appName={title} onRetry={refreshScope} />
          ) : loadError && (
            <p className="card px-4 py-5 text-secondary text-fail border-fail/40" role="alert">
              {t(loadError)}{" "}
              <Button size="sm" onClick={() => location.reload()}>
                {t("Retry")}
              </Button>
            </p>
          )}
          {!loading && !installation && !loadError && viewer.operator === null && (
            <main className="card px-4 py-5" aria-label={t("App")} role="status">
              <h2 className="text-cardtitle font-medium text-ink-100">
                {title}
              </h2>
              {viewer.access === "unavailable" ? (
                // CAD-1193: a completed check that could not answer is
                // unavailable, not still checking and not a sign-out —
                // the retry re-runs the real metadata probe, never a
                // reload and never a login.
                <p className="text-secondary text-ink-400 mt-1">
                  {t("Access could not be confirmed — the board's access check did not answer. Write controls stay off and no records load until it does.")}{" "}
                  {viewer.onRetryAccess && (
                    <Button size="sm" onClick={viewer.onRetryAccess}>
                      {t("Retry access check")}
                    </Button>
                  )}
                </p>
              ) : (
                <p className="text-secondary text-ink-400 mt-1">
                  {t("Checking whether this session may inspect this installation… If access was denied, the board will say so here.")}
                </p>
              )}
            </main>
          )}
          {!loading && !installation && !loadError && viewer.operator === false && (
            <main className="card px-4 py-5" aria-label={t("App")}>
              <h2 className="text-cardtitle font-medium text-ink-100">
                {title}
              </h2>
              <p className="text-secondary text-ink-400 mt-1">
                {t("Sign in as the operator to inspect this installation.")}
              </p>
              <p className="mt-2">
                <Link href="/apps" className="lnk text-label">
                  ← {t("All apps")}
                </Link>
              </p>
            </main>
          )}
          {receiptReady && installation && (
            needsSetup ? (
              generalSetupError !== null ? (
                <ErrorNotice
                  onRetry={canRetryGeneralSetup ? () => {
                    setGeneralSetup({ key: setupScopeKey, error: null });
                    setGeneralSetupAttempt((attempt) => attempt + 1);
                  } : undefined}
                >
                  {generalSetupError}
                </ErrorNotice>
              ) : canRetryGeneralSetup ? (
                <Loading>{t("Setting up this app's General context…")}</Loading>
              ) : (
                <Notice state="read-only">
                  {t("This app needs setup before it can open. Setup is unavailable in this read-only view; ask an administrator to review the installation.")}
                </Notice>
              )
            ) : <>
              {linkNotice && (
                <p className="self-start rounded border border-warn/40 px-3 py-1.5 text-label text-warn" role="alert" data-link-notice>
                  {linkNotice}
                </p>
              )}
              {previewKey !== null ? (
                <AppViewContractPreview
                  exampleKey={previewKey}
                  installationKind={installation.name}
                />
              ) : isWabaConnection &&
                !wabaHostFallback &&
                contextAdoptionReady &&
                ((viewer.operator === true && !viewer.readOnly) || viewer.screenReader === true) ? (
                <WhatsAppSettingsPanel
                  key={`waba-settings:${installId}`}
                  installId={installId}
                  initialMode={wabaInitialMode}
                  inboxHref={section === "connection" || query.get("waba") === "connection" ? appParentHref : null}
                  onUnsupported={() => setWabaFallbackInstallId(installId)}
                  onSettingsChanged={() => {
                    setWabaScreenRevision((n) => n + 1);
                    requestWhatsAppUnreadRefresh(installId);
                  }}
                  onOpenSetupChat={
                    viewer.operator === true && !viewer.readOnly
                      ? (prompt?: string) => {
                          collapseChat(false);
                          const trimmed = prompt?.trim();
                          if (trimmed) {
                            promptSeqRef.current += 1;
                            setAppChatPrompt({ id: promptSeqRef.current, installId, text: trimmed });
                          }
                        }
                      : undefined
                  }
                />
              ) : isSocial && children && contextAdoptionReady ? (
                // Social keeps its legacy native workspace (and its
                // `?screen=native` back door). Other apps mount the
                // screen their package declares.
                children(attachMediaReference, scope.contextId, { onScreenDrawer: canDriveScreen ? onScreenDrawer : undefined, onRoute: canDriveScreen ? screenRoute : undefined, presentation: canDriveScreen && screenDrawer !== null ? "drawer" : "outlet", drawerTarget: independentOpen ? drawerTarget : null, restoreDrawer: canDriveScreen && screenViewer ? returnDrawer : null, onRestoreDrawerConsumed: consumeReturnDrawer, onScreenClosed: closeScreenDrawer, initialScope, onScreenState: setScreenState, suppressLoadingOverlay: true })
              ) : (
                <McpConnectInterceptor.Provider value={viewer.operator === true && !viewer.readOnly ? interceptMcpConnect : null}>
                <CustomerChatLauncher.Provider value={customerChat}><CustomerHeaderActionsTarget.Provider value={customerActionsTarget}><InstalledScreenOutlet
                  key={installation.name === "waba" ? `waba-screen:${wabaScreenRevision}:${mcpScreenRevision}` : `mcp-screen:${mcpScreenRevision}`}
                  installation={installation} contexts={contexts} contextId={scope.contextId}
                  onScreenDrawer={canDriveScreen ? onScreenDrawer : undefined} presentation={canDriveScreen && screenDrawer !== null ? "drawer" : "outlet"}
                  drawerTarget={independentOpen ? drawerTarget : null}
                  admitted={receiptReady && contextAdoptionReady && (viewer.operator === true && !viewer.readOnly || viewer.screenReader === true)}
                  preparedMount={preparedMount.current?.key === receiptKey ? preparedMount.current.mount : undefined}
                  allowCrmLinkage={installation.name === "waba" && canDriveScreen}
                  allowVideoEditor={installation.name === "video-studio" && canDriveScreen}
                  onRefreshScope={autoRefreshScope}
                  suppressLoadingOverlay={true}
                  onStateChange={setScreenState}
                  renderFailure={(failure, retry) => (
                    <ScreenFailurePane
                      failure={failure}
                      appName={title}
                      onRetry={failure.kind === "invalid_receipt" ? refreshScope : retry}
                    />
                  )}
                  onRoute={screenRoute} onCommand={screenCommand} onNavigation={(navigation) => { setScreenNavigation(navigation); if (navigation === null) closeScreenDrawer(); }} onMediaAttach={attachMediaReference}
                  fallback={contextAdoptionReady
                    ? <ScreenUnavailable installation={installation} contexts={contexts} contextId={scope.contextId}
                        admitted={viewer.operator === true && !viewer.readOnly} operator={viewer.operator === true} />
                    : null} /></CustomerHeaderActionsTarget.Provider></CustomerChatLauncher.Provider></McpConnectInterceptor.Provider>
              )}
            </>
          )}
        </section>
        <div id="app-shell-chat" className="app-shell-chat" aria-label={t("Assistant chat")} inert={drawerOpen || independentOpen}>
          <Conversation
            mode={{
              kind: "app",
              installId,
              contextId: binding.scope?.context_id ?? "",
              screen: chatScreen,
              recordOpen: recordId !== null,
              contextName: singleScope ? null : contextLabel(activeContexts, contextId),
              scopeLabel: (singleScope ? null : contextLabel(activeContexts, contextId)) || title,
              descriptor: chatDescriptor,
              conversationRequest,
              contextProof: conversationContextProof,
              // CAD-1438: shareable links spell the canonical key route. The
              // shell only mounts after the route proved the key unique for
              // this install, so the verified receipt's name is its path.
              appPath: verified && installation ? installedAppHref(installation.name) : null,
              screenTag: verified && installation ? screenTag(installation) : null,
              appLabel: verified && installation ? title : null,
              fileUpload: chatProjection.projection?.fileUpload ?? { declared: false, available: false },
              fileUploadLoading: chatProjection.loading || !verified || loading || loadError !== null,
            }}
            density="compact"
            viewer={viewer}
            binding={binding}
            onFileUploadUnavailable={() => void chatProjection.refresh()}
            onMediaTarget={registerMediaTarget}
            promptRequest={appChatPrompt}
            collapsed={chatCollapsed}
            onCollapsed={collapseChat}
            onPendingDecision={reportPendingDecision}
            onWaitingChange={setWaitingReply}
            onOpenView={openView}
            onShowRoute={effectiveNavigation ? showRoute : undefined}
          />
        </div>
      </div>
      {/* CAD-1777 — the one trusted host overlay for an independent drawer.
          The primary list keeps its normal box; only this fixed panel (and
          the scrim above) is modal. The close control lives above the child
          frame, so it survives a failed child mount. */}
      {independentOpen && (
        <div
          ref={drawerPanelRef}
          className="app-shell-screen-drawer"
          data-size={independentSize}
          data-closing={independentClosing ? "true" : undefined}
          role="dialog"
          aria-modal="true"
          tabIndex={-1}
          aria-label={`${title} ${independentDrawer === "create" ? t("New design") : t("Details")}`}
          onTransitionEnd={(e) => {
            if (independentClosing && e.target === e.currentTarget && e.propertyName === "transform") {
              finishIndependentClose();
            }
          }}
        >
          <div className="app-shell-screen-drawer-bar">
            <span className="truncate text-label text-ink-300">{independentDrawer === "create" ? t("New design") : t("Details")}</span>
            <Button size="sm" variant="ghost" icon={<IconClose size={15} />} onClick={closeIndependentDrawer} aria-label={t("Close")} />
          </div>
          <div ref={attachDrawerTarget} className="app-shell-screen-drawer-body" />
        </div>
      )}
      {receiptReady && installation && !needsSetup && launcherIsCurrent && launchFlow !== null && launcherRun !== null && (
        <RunLauncher
          key={`${installId}:${launcherRun.name}:${launcherRun.contextId}:${launcherRun.installDigest}:${launcherRun.contextRevision}`}
          installation={installation}
          workflow={launchFlow}
          contextId={launcherRun.contextId}
          context={contexts.find((c) => c.id === launcherRun.contextId) ?? null}
          viewer={viewer}
          stillCurrent={() => launcherOwnership.current.intent === launcherRun && launcherOwnership.current.current}
          onClose={() => setLauncherRun((open) => open === launcherRun ? null : open)}
        />
      )}
      {mcpConnectRequest && (
        <McpConnectModal
          request={mcpConnectRequest}
          onConnected={() => setMcpScreenRevision((n) => n + 1)}
          onDismiss={() => setMcpConnectRequest(null)}
        />
      )}
    </div>
  );
}

export type { ChatBinding, ChatScope };

/** The chat send's App scope: empty wants plain chat, a selected but
 *  inactive context blocks early, otherwise the server proves the
 *  binding on send. Pure — unit-tested through the mounted suite. */
export function chatBinding({ installId, wanted, known, activeIds }: {
  installId: string;
  wanted: string;
  known: boolean;
  activeIds: string[];
}): ChatBinding {
  if (wanted === "") return { scope: null, error: null };
  if (known && !activeIds.includes(wanted)) {
    return {
      scope: null,
      error: `Context “${wanted}” is not active in this installation — pick a current one before sending.`,
    };
  }
  return { scope: { install_id: installId, context_id: wanted }, error: null };
}

/** The apps the shell sets up a General context for: an installation that
 *  mounts a screen (portable or Social's native workspace) and has none. */
function wantsGeneralContext(installation: Installation | null): installation is Installation {
  return (
    installation !== null &&
    installation.removed == null &&
    (isSocialContent(installation) || screenTag(installation) !== null)
  );
}

function contextLabel(contexts: AppContext[], contextId: string): string | null {
  if (!contextId) return null;
  return contexts.find((c) => c.id === contextId)?.config.label ?? null;
}

/** The daemon-stamped App binding on an entry's payload, if verified. */
export function entryApp(payload: unknown): {
  install_id: string;
  context_id: string;
} | null {
  const app = (payload as { app?: unknown } | null)?.app;
  if (!app || typeof app !== "object") return null;
  const row = app as Record<string, unknown>;
  if (row.verified !== true || typeof row.install_id !== "string" || typeof row.context_id !== "string") {
    return null;
  }
  return { install_id: row.install_id, context_id: row.context_id };
}

/**
 * CAD-813: the most recent operator chat message the daemon stamped
 * with exactly `scope`'s verified App binding — the only
 * `message_id` a proposal-request mint may name. Entries read back
 * from the shared master-thread store are the source: a pending send
 * or a foreign-scope message never qualifies. `null` when the
 * operator has not sent a scoped message in this App yet.
 */
export function latestScopedChatMessage(
  state: { entries?: { role?: string; message?: string | null; payload?: unknown }[] } | null,
  scope: HostScope,
): string | null {
  if (scope.contextId === "") return null;
  const entries = state?.entries ?? [];
  for (let i = entries.length - 1; i >= 0; i--) {
    const entry = entries[i];
    if (entry.role !== "operator" || typeof entry.message !== "string") continue;
    const bound = entryApp(entry.payload);
    if (bound?.install_id === scope.installId && bound.context_id === scope.contextId) {
      return entry.message;
    }
  }
  return null;
}
