/**
 * CAD-1726: the agent canvas's state. One store for the whole shell: the
 * drawer is mounted once and Home and every app pane feed it through
 * `feedCanvas` (see feed.ts). No React here; `useCanvas` subscribes.
 *
 * Rules (the ticket's):
 * - the drawer opens by itself only for the FIRST artifact of a turn the
 *   operator started, and only when that artifact arrives live, and only on a
 *   host that allows artifact auto-open (`FeedInput.autoOpen`; personal
 *   Home may opt into requested app views and wiki views only, never artifacts), and only
 *   once that turn is no longer the one in flight (CAD-2548: the thread shows
 *   its cards with the answer, so the drawer waits for it too);
 * - a drawer the operator closed stays closed for the rest of that turn;
 * - the drawer closes when the conversation changes;
 * - opening an artifact already open focuses its tab; closing the active
 *   tab selects a neighbour; closing the last collapses the drawer, unless the
 *   Browser tab (browserStore.ts, not modelled here) has a live session or was
 *   opened on its own, and then the drawer stays on it;
 * - an app view (appView.ts, CAD-2471) is a tab that holds a reference to an
 *   installed app's screen. A tap opens it; the feed opens one only for a
 *   live `view_ref` card (CAD-2475) under the same once-per-operator-turn rule
 *   as artifacts, and never adds or moves a tab otherwise. It follows the same
 *   focus, close and conversation-change rules;
 * - a record view (recordView.ts, CAD-2543) is a tab that reads one stored
 *   `detail` record card (an email). It holds the card's own content, never
 *   fetches, and follows the same rules: a tap opens it, the feed opens one
 *   only for a live card under the once-per-operator-turn rule;
 * - legacy explicit placement hints still open their views past the once-per-turn
 *   rule, but each view is shown as a single active tab.
 */
import { useSyncExternalStore } from "react";
import { onPrivateReadsPaused, onPrivateSessionReset, privateReadsAllowed } from "../../lib/privateSession";
import { appViewId, appViewRef, appViewTitle, applyRoutePatch, sameRoute, type AppViewRef } from "./appView";
import type { RoutePatch } from "../workspace-apps/screen/screenRoute";
import type { RecordViewRef } from "./recordView";
import type { IncomingDelivery } from "./incomingDelivery";
import {
  issueViewId,
  normalizeIssueView,
  normalizeProjectView,
  projectViewId,
  type IssueViewRef,
  type ProjectViewRef,
} from "./boardView";
import {
  normalizeWikiView,
  wikiViewId,
  type WikiSearchDrillContext,
  type WikiViewRef,
} from "./wikiView";
import type { IssueRefTab, ProjectRefFilter, ProjectRefSection, WikiRefFilter } from "../home/chatCards";
import type { TypeFilter } from "../wiki/search";
import { isCurrentAgentSurface, onAgentSurfaceScopeChange, type AgentSurfaceView } from "../home/surfaceCanvas";
import { clearSavedLayouts, TABS_LAYOUT, type PaneLayout, type Placement } from "./canvasLayout";
import {
  transcriptViewId,
  type ArtifactRef,
  type CanvasState,
  type CanvasTab,
  type FeedInput,
  type FocusSource,
  type PdfOverlayDoc,
  type Surface,
  type TranscriptViewRef,
  type Working,
} from "./canvasStoreTypes";

export {
  ARTIFACT_KINDS,
  TRANSCRIPT_TAB_PREFIX,
  isArtifactTab,
  transcriptViewId,
  type ArtifactKind,
  type ArtifactRef,
  type ArtifactTab,
  type CanvasState,
  type CanvasTab,
  type FeedCard,
  type FeedInput,
  type FeedIssue,
  type FeedProject,
  type FeedRecord,
  type FeedView,
  type FeedWiki,
  type FocusSource,
  type PdfOverlayDoc,
  type SourceIssueLink,
  type Surface,
  type TabKind,
  type TranscriptViewRef,
  type VersionInfo,
  type Working,
} from "./canvasStoreTypes";

export {
  CHAT_MIN,
  MIN_WIDTH,
  SHEET_BELOW,
  SIDEBAR_RAIL,
  clampWidth,
  defaultWidth,
  defaultWidthFor,
  drawerLayout,
  readWidth,
  writeWidth,
  type CanvasMode,
  type DrawerLayout,
} from "./canvasDrawerLayout";

const listeners = new Set<() => void>();
let state: CanvasState = emptyState();
/** Per conversation bookkeeping; reset when the conversation changes. */
let seen = new Set<string>();
let closedTurns = new Set<string>();
let autoOpened = new Set<string>();
let currentTurn: string | null = null;
let pendingDismissal: readonly string[] | undefined;

function emptyState(
  conversation: string | null = null,
  composerKey: string | null = null,
  surface: Surface = "home",
): CanvasState {
  return { conversation, surface, composerKey, open: false, tabs: [], active: null, working: null, layout: TABS_LAYOUT, lastOpened: null, pdfOverlay: null };
}

const artifactFocusListeners = new Set<(source: FocusSource) => void>();
export function onArtifactFocus(listener: (source: FocusSource) => void): void {
  artifactFocusListeners.add(listener);
}
function artifactFocused(source: FocusSource): void {
  for (const l of [...artifactFocusListeners]) l(source);
}
/** The last artifact tab closed. A listener answers true to keep the drawer
 *  open on something else it shows (the Browser tab). */
const emptiedListeners = new Set<() => boolean>();
export function onArtifactsEmptied(listener: () => boolean): void {
  emptiedListeners.add(listener);
}

const WORKBOOK_TAB_PREFIX = "chat-xlsx:";


function set(next: CanvasState): void {
  if (next === state) return;
  state = next;
  for (const l of [...listeners]) l();
}

export function canvasSnapshot(): CanvasState {
  return state;
}

export function subscribeCanvas(listener: () => void): () => void {
  listeners.add(listener);
  return () => listeners.delete(listener);
}

export function useCanvas(): CanvasState {
  return useSyncExternalStore(subscribeCanvas, canvasSnapshot, canvasSnapshot);
}

/** Test and conversation-switch reset. */
export function resetCanvas(
  conversation: string | null = null,
  composerKey: string | null = null,
  surface: Surface = "home",
): void {
  seen = new Set();
  closedTurns = new Set();
  autoOpened = new Set();
  currentTurn = null;
  pendingDismissal = undefined;
  set(emptyState(conversation, composerKey, surface));
}

function sameWorking(a: Working | null, b: Working | null): boolean {
  return a === b || (a !== null && b !== null && JSON.stringify(a) === JSON.stringify(b));
}

function newTab(ref: ArtifactRef, turn: string | null): CanvasTab {
  return {
    id: ref.id,
    kind: ref.kind,
    title: ref.title,
    bytes: ref.bytes,
    ...(ref.aspect ? { aspect: ref.aspect } : {}),
    ...(ref.sourceIssue ? { sourceIssue: ref.sourceIssue } : {}),
    latest: ref.version,
    selected: ref.version,
    follow: true,
    versions: { [ref.version]: { bytes: ref.bytes, digest: ref.digest } },
    turn,
  };
}

function withVersion(t: CanvasTab, ref: ArtifactRef, turn: string | null): CanvasTab {
  const newer = ref.version > t.latest;
  const resolvedLabel = Boolean(ref.title && ref.title !== ref.id && (t.title === t.id || newer));
  return {
    ...t,
    versions: { ...t.versions, [ref.version]: { bytes: ref.bytes, digest: ref.digest } },
    ...(ref.aspect && !t.aspect ? { aspect: ref.aspect } : {}),
    ...(ref.sourceIssue ? { sourceIssue: ref.sourceIssue } : {}),
    ...(resolvedLabel ? { title: ref.title, kind: ref.kind } : {}),
    ...(newer
      ? { title: ref.title, kind: ref.kind, bytes: ref.bytes, latest: ref.version, selected: t.follow ? ref.version : t.selected, turn }
      : {}),
  };
}


interface Stage {
  layout: PaneLayout;
  active: string | null;
}

/** Focus an opened view; legacy placement hints do not create panes. */
function present(_tabs: CanvasTab[], _active: string | null, _lastOpened: string | null, layout: PaneLayout, id: string, _placement?: Placement): Stage {
  return { layout, active: id };
}


/**
 * Fold the conversation's cards and working state in. Idempotent: the
 * feed calls it on every render of the thread, so only a card never seen
 * before can add a tab, move a version or open the drawer.
 */
export function feedCanvas(input: FeedInput): void {
  if (input.conversation !== state.conversation) resetCanvas(input.conversation, input.composerKey, input.surface);
  currentTurn = input.turn;
  pendingDismissal = input.pendingDismissal;
  const autoOpenAll = input.autoOpen === undefined || input.autoOpen === true;
  let tabs = state.tabs;
  let open = state.open;
  let active = state.active;
  let layout = state.layout;
  let lastOpened = state.lastOpened;
  let focused = false;
  const show = (id: string, placement?: Placement) => {
    ({ layout, active } = present(tabs, active, lastOpened, layout, id, placement));
    lastOpened = id;
    open = true;
    focused = true;
  };
  // CAD-2548: a live card of the turn still in flight waits for that turn to
  // end (the thread paints its cards with the answer); it is not "seen" yet.
  const held = (x: { live: boolean; turn: string | null }) => x.live && x.turn !== null && x.turn === (input.working?.turn ?? null);
  for (const card of input.cards) {
    if (seen.has(card.key)) continue;
    if (!held(card)) seen.add(card.key);
    const { ref } = card;
    // A card only ever updates a tab that is already open. A tab is added by
    // opening a card, or by the one auto-open per operator turn (CAD-651).
    if (tabs.some((t) => t.id === ref.id)) {
      tabs = tabs.map((t) => (t.id === ref.id && !t.app ? withVersion(t, ref, card.turn) : t));
    }
    if (autoOpenAll && card.live && !held(card) && card.operatorTurn && card.turn && !autoOpened.has(card.turn) && !closedTurns.has(card.turn)) {
      autoOpened.add(card.turn);
      if (!tabs.some((t) => t.id === ref.id)) tabs = [...tabs, newTab(ref, card.turn)];
      show(ref.id);
    }
  }
  for (const view of input.views ?? []) {
    if (seen.has(view.key) || held(view)) continue;
    seen.add(view.key);
    // Legacy placement may override the default policy's once-per-turn rule,
    // but personal Home only opens the first requested view.
    if (input.autoOpen === false || !view.live || !view.operatorTurn || !view.turn || closedTurns.has(view.turn) || (autoOpened.has(view.turn) && (!autoOpenAll || view.placement === undefined))) continue;
    const id = appViewId(view.ref);
    autoOpened.add(view.turn);
    if (view.here) {
      input.showHere?.(view.ref.route);
      continue;
    }
    if (tabs.some((t) => (t.id === id || (!autoOpenAll && open && t.id === active)) && t.app?.editable)) continue;
    tabs = upsertAppView(tabs, id, view.ref);
    show(id, view.placement);
  }
  for (const record of input.records ?? []) {
    if (seen.has(record.key) || held(record)) continue;
    seen.add(record.key);
    if (!autoOpenAll || !record.live || !record.operatorTurn || !record.turn || autoOpened.has(record.turn) || closedTurns.has(record.turn)) continue;
    autoOpened.add(record.turn);
    if (!tabs.some((t) => t.id === record.ref.id)) tabs = [...tabs, recordTab(record.ref)];
    show(record.ref.id);
  }
  for (const project of input.projects ?? []) {
    if (seen.has(project.key) || held(project)) continue;
    seen.add(project.key);
    if (!autoOpenAll || !project.live || !project.operatorTurn || !project.turn || autoOpened.has(project.turn) || closedTurns.has(project.turn)) continue;
    autoOpened.add(project.turn);
    const id = projectViewId(project.ref.project);
    tabs = tabs.some((t) => t.id === id)
      ? tabs.map((t) => (t.id === id && t.project ? { ...t, title: project.ref.title, project: project.ref } : t))
      : [...tabs, projectTab(id, project.ref)];
    show(id);
  }
  for (const issue of input.issues ?? []) {
    if (seen.has(issue.key) || held(issue)) continue;
    seen.add(issue.key);
    if (!autoOpenAll || !issue.live || !issue.operatorTurn || !issue.turn || autoOpened.has(issue.turn) || closedTurns.has(issue.turn)) continue;
    autoOpened.add(issue.turn);
    const id = issueViewId(issue.ref.issue);
    tabs = tabs.some((t) => t.id === id)
      ? tabs.map((t) => (t.id === id && t.issue ? { ...t, title: issue.ref.title, issue: issue.ref } : t))
      : [...tabs, issueTab(id, issue.ref)];
    show(id);
  }
  for (const wikiItem of input.wikis ?? []) {
    if (seen.has(wikiItem.key) || held(wikiItem)) continue;
    seen.add(wikiItem.key);
    if (!privateReadsAllowed() || input.autoOpen === false || !wikiItem.live || !wikiItem.operatorTurn || !wikiItem.turn || closedTurns.has(wikiItem.turn) || autoOpened.has(wikiItem.turn)) continue;
    autoOpened.add(wikiItem.turn);
    if (!autoOpenAll && open && tabs.some((t) => t.id === active && t.app?.editable)) continue;
    const id = wikiViewId(wikiItem.ref);
    tabs = tabs.some((t) => t.id === id)
      ? tabs.map((t) => (t.id === id && t.wiki ? { ...t, title: wikiItem.ref.title, wiki: wikiItem.ref } : t))
      : [...tabs, wikiTab(id, wikiItem.ref)];
    show(id);
  }
  if (tabs.length === 0) {
    open = false;
    active = null;
  } else if (active === null || !tabs.some((t) => t.id === active)) {
    active = tabs[0].id;
  }
  if (focused) artifactFocused("auto");
  const composerKey = input.composerKey;
  const working = sameWorking(input.working, state.working) ? state.working : input.working;
  if (
    tabs === state.tabs && open === state.open && active === state.active && layout === state.layout && lastOpened === state.lastOpened &&
    composerKey === state.composerKey && working === state.working && input.surface === state.surface
  ) return;
  set({ ...state, tabs, open, active, layout, lastOpened, composerKey, working, surface: input.surface });
}

function upsertArtifactTab(ref: ArtifactRef, preserveSelected: boolean): CanvasTab[] {
  const existing = state.tabs.find((t) => t.id === ref.id);
  return existing
    ? state.tabs.map((t) =>
        t.id !== ref.id || t.app
          ? t
          : {
              ...withVersion(t, ref, t.turn),
              ...(preserveSelected
                ? {}
                : {
                    selected: ref.version,
                    follow: ref.version >= Math.max(t.latest, ref.version),
                  }),
            },
      )
    : [...state.tabs, newTab(ref, null)];
}

/** Open (or focus) an artifact from its card or issue link row. */
export function openArtifact(ref: ArtifactRef, options?: { focus?: boolean }): void {
  const focus = options?.focus !== false;
  const tabs = upsertArtifactTab(ref, !focus);
  if (!focus) {
    set({ ...state, tabs });
    return;
  }
  set({ ...state, tabs, ...present(tabs, state.active, state.lastOpened, state.layout, ref.id), lastOpened: ref.id, open: true });
  artifactFocused("user");
}

/** Add or refresh a sibling artifact tab in the strip without shifting focus away from the active tab. */
export function ensureArtifactTab(ref: ArtifactRef): void {
  openArtifact(ref, { focus: false });
}

function appTab(id: string, ref: AppViewRef): CanvasTab {
  return { id, kind: "app", title: ref.title, app: ref, latest: 1, selected: 1, follow: false, versions: {}, turn: null };
}

function recordTab(ref: RecordViewRef): CanvasTab {
  return { id: ref.id, kind: "record", title: ref.title, record: ref, latest: 1, selected: 1, follow: false, versions: {}, turn: null };
}

function projectTab(id: string, ref: ProjectViewRef): CanvasTab {
  return { id, kind: "project", title: ref.title, project: ref, latest: 1, selected: 1, follow: false, versions: {}, turn: null };
}

function issueTab(id: string, ref: IssueViewRef): CanvasTab {
  return { id, kind: "issue", title: ref.title, issue: ref, latest: 1, selected: 1, follow: false, versions: {}, turn: null };
}

function wikiTab(id: string, ref: WikiViewRef): CanvasTab {
  return { id, kind: "wiki", title: ref.title, wiki: ref, latest: 1, selected: 1, follow: false, versions: {}, turn: null };
}

function transcriptTab(id: string, ref: TranscriptViewRef): CanvasTab {
  return { id, kind: "transcript", title: ref.title, transcript: ref, latest: 1, selected: 1, follow: false, versions: {}, turn: null };
}

/** Open (or focus) a live meeting transcript tab inside the Canvas drawer (CAD-2924). */
export function openTranscriptView(
  input: { sessionId: string; title?: string },
  placement?: Placement,
): boolean {
  const sessionId = input.sessionId.trim();
  if (!sessionId) return false;
  const id = transcriptViewId(sessionId);
  const title = input.title?.trim() || "Transcript";
  const ref: TranscriptViewRef = { sessionId, title };
  const tabs = state.tabs.some((t) => t.id === id)
    ? state.tabs.map((t) => (t.id === id && t.transcript ? { ...t, title, transcript: ref } : t))
    : [...state.tabs, transcriptTab(id, ref)];
  set({
    ...state,
    tabs,
    ...present(tabs, state.active, state.lastOpened, state.layout, id, placement),
    lastOpened: id,
    open: true,
  });
  artifactFocused("user");
  return true;
}


/** Open (or focus) a project inside the Canvas drawer. */
export function openProjectView(input: {
  project: string;
  title?: string;
  section?: ProjectRefSection;
  filter?: ProjectRefFilter;
  issueId?: string | null;
}): boolean {
  const ref = normalizeProjectView(input);
  if (!ref) return false;
  const id = projectViewId(ref.project);
  const hasExplicitView =
    input.section !== undefined || input.filter !== undefined || input.issueId !== undefined;
  const tabs = state.tabs.some((t) => t.id === id)
    ? state.tabs.map((t) => {
        if (t.id !== id || !t.project) return t;
        const next: ProjectViewRef = hasExplicitView
          ? {
              project: ref.project,
              title: input.title?.trim() ? ref.title : t.project.title,
              section: input.section ?? t.project.section,
              filter: input.filter ?? t.project.filter,
              issueId: input.issueId !== undefined ? ref.issueId : t.project.issueId,
            }
          : {
              ...t.project,
              title: input.title?.trim() ? ref.title : t.project.title,
            };
        return { ...t, title: next.title, project: next };
      })
    : [...state.tabs, projectTab(id, ref)];
  set({ ...state, tabs, ...present(tabs, state.active, state.lastOpened, state.layout, id), lastOpened: id, open: true });
  artifactFocused("user");
  return true;
}

/** Open (or focus) an issue inside the Canvas drawer. */
export function openIssueView(input: {
  issue: string;
  project?: string | null;
  title?: string;
  tab?: IssueRefTab;
  trayArtifactId?: string | null;
}): boolean {
  const ref = normalizeIssueView(input);
  if (!ref) return false;
  const id = issueViewId(ref.issue);
  const tabs = state.tabs.some((t) => t.id === id)
    ? state.tabs.map((t) => {
        if (t.id !== id || !t.issue) return t;
        const next: IssueViewRef = {
          ...t.issue,
          project: input.project !== undefined ? ref.project : t.issue.project,
          title: input.title?.trim() ? ref.title : t.issue.title,
          tab: input.tab !== undefined ? ref.tab : t.issue.tab,
          trayArtifactId:
            input.trayArtifactId !== undefined ? ref.trayArtifactId : t.issue.trayArtifactId,
        };
        return { ...t, title: next.title, issue: next };
      })
    : [...state.tabs, issueTab(id, ref)];
  set({ ...state, tabs, ...present(tabs, state.active, state.lastOpened, state.layout, id), lastOpened: id, open: true });
  artifactFocused("user");
  return true;
}

/** Open (or focus) a wiki file, folder, or search inside the Canvas drawer (CAD-3082). */
export function openWikiView(input: {
  mode: WikiViewRef["mode"];
  path?: string | null;
  title?: string;
  rev?: string | null;
  section?: string | null;
  page?: number | null;
  query?: string | null;
  scope?: string | null;
  filter?: WikiRefFilter | TypeFilter | null;
  fromSearch?: WikiSearchDrillContext | null;
}): boolean {
  const ref = normalizeWikiView(input);
  if (!ref) return false;
  const id = wikiViewId(ref);
  const tabs = state.tabs.some((t) => t.id === id)
    ? state.tabs.map((t) => {
        if (t.id !== id || !t.wiki) return t;
        const next: WikiViewRef =
          ref.mode === "search"
            ? {
                ...t.wiki,
                mode: "search",
                title: input.title?.trim() || ref.title,
                query: input.query !== undefined ? ref.query : t.wiki.query,
                scope: input.scope !== undefined ? ref.scope : t.wiki.scope,
                filter: input.filter !== undefined ? ref.filter : t.wiki.filter,
              }
            : ref.mode === "folder"
              ? { ...t.wiki, mode: "folder", path: ref.path, title: ref.title }
              : {
                  ...t.wiki,
                  mode: "file",
                  path: ref.path,
                  title: input.title?.trim() ? ref.title : t.wiki.title,
                  rev: input.rev !== undefined ? ref.rev : t.wiki.rev,
                  section: input.section !== undefined ? ref.section : t.wiki.section,
                  page: input.page !== undefined ? ref.page : t.wiki.page,
                  fromSearch: input.fromSearch !== undefined ? ref.fromSearch : t.wiki.fromSearch,
                };
        return { ...t, title: next.title, wiki: next };
      })
    : [...state.tabs, wikiTab(id, ref)];
  set({ ...state, tabs, ...present(tabs, state.active, state.lastOpened, state.layout, id), lastOpened: id, open: true });
  artifactFocused("user");
  return true;
}

/** Update an existing wiki tab in place (e.g. search filter, pinned rev cleared, folder browse). */
export function updateWikiView(tabId: string, patch: Partial<WikiViewRef>): void {
  set({
    ...state,
    tabs: state.tabs.map((t) => {
      if (t.id !== tabId || !t.wiki) return t;
      const next: WikiViewRef = { ...t.wiki, ...patch };
      return { ...t, title: next.title, wiki: next };
    }),
  });
}

export function setProjectViewSection(tabId: string, section: ProjectRefSection): void {
  set({
    ...state,
    tabs: state.tabs.map((t) =>
      t.id === tabId && t.project ? { ...t, project: { ...t.project, section } } : t,
    ),
  });
}

export function setProjectViewFilter(tabId: string, filter: ProjectRefFilter): void {
  set({
    ...state,
    tabs: state.tabs.map((t) =>
      t.id === tabId && t.project ? { ...t, project: { ...t.project, filter } } : t,
    ),
  });
}

export function openProjectDrillInIssue(tabId: string, issueId: string): void {
  const normalized = normalizeIssueView({ issue: issueId });
  if (!normalized) return;
  set({
    ...state,
    tabs: state.tabs.map((t) =>
      t.id === tabId && t.project
        ? { ...t, project: { ...t.project, issueId: normalized.issue } }
        : t,
    ),
  });
}

export function closeProjectDrillInIssue(tabId: string): void {
  set({
    ...state,
    tabs: state.tabs.map((t) =>
      t.id === tabId && t.project && t.project.issueId !== null
        ? { ...t, project: { ...t.project, issueId: null } }
        : t,
    ),
  });
}

export function setIssueViewTab(tabId: string, tab: IssueRefTab): void {
  set({
    ...state,
    tabs: state.tabs.map((t) =>
      t.id === tabId && t.issue ? { ...t, issue: { ...t.issue, tab } } : t,
    ),
  });
}

/** Open (or focus) a `detail` record card's reader from the card. */
export function openRecordView(ref: RecordViewRef): void {
  const tabs = state.tabs.some((t) => t.id === ref.id) ? state.tabs : [...state.tabs, recordTab(ref)];
  set({ ...state, tabs, ...present(tabs, state.active, state.lastOpened, state.layout, ref.id), lastOpened: ref.id, open: true });
  artifactFocused("user");
}

export function openIncomingDelivery(ref: IncomingDelivery): void {
  const id = `incoming-delivery:${JSON.stringify([ref.endpoint_id, ref.id])}`;
  const tab: CanvasTab = { id, kind: "incoming_delivery", title: ref.subject || (ref.kind === "email" ? "Incoming email" : "Incoming webhook"), incomingDelivery: ref, latest: 1, selected: 1, follow: false, versions: {}, turn: null };
  const tabs = state.tabs.some((t) => t.id === id) ? state.tabs.map((t) => t.id === id ? tab : t) : [...state.tabs, tab];
  set({ ...state, tabs, ...present(tabs, state.active, state.lastOpened, state.layout, id), lastOpened: id, open: true });
  artifactFocused("user");
}

/** Open a retained workbook only in the chat that owns the chip. */
export function openWorkbook(conversation: string, attachment: { id: string; name: string; size: number }): void {
  if (state.conversation !== conversation || !privateReadsAllowed()) return;
  const id = WORKBOOK_TAB_PREFIX + attachment.id;
  const tabs = state.tabs.some((t) => t.id === id) ? state.tabs : [...state.tabs, {
    id, kind: "workbook" as const, workbook: { id: attachment.id, conversation }, title: attachment.name,
    bytes: attachment.size, latest: 1, selected: 1, follow: false, versions: {}, turn: null,
  }];
  set({ ...state, tabs, ...present(tabs, state.active, state.lastOpened, state.layout, id), lastOpened: id, open: true });
  artifactFocused("user");
}

/** Open the stored snapshot as a tab, not as a feed item or an artifact. */
export function openAgentSurface(view: AgentSurfaceView, title: string, trigger: HTMLButtonElement): boolean {
  if (state.surface !== "home" || !isCurrentAgentSurface(view, state.conversation)) return false;
  const index = state.tabs.findIndex((tab) => tab.id === view.key);
  if (index >= 0 && state.tabs[index].agentSurface?.trigger === trigger && state.tabs[index].agentSurface?.view === view) {
    focusTab(view.key);
    return true;
  }
  const tab: CanvasTab = {
    id: view.key, kind: "agent_surface", title, agentSurface: { view, trigger },
    latest: 1, selected: 1, follow: false, versions: {}, turn: null,
  };
  const tabs = index < 0 ? [...state.tabs, tab] : state.tabs.map((existing, i) => i === index ? tab : existing);
  set({ ...state, tabs, active: view.key, lastOpened: view.key, open: true });
  artifactFocused("user");
  return true;
}

/** Open (or focus) an installed app's screen from a resource link. A
 *  malformed reference opens nothing and says so. */
export function openAppView(input: unknown, placement?: Placement): boolean {
  return openValidatedAppView(input, false, placement);
}

/** Open (or focus) an installed app's screen in editable mode from a local operator control. */
export function openAppViewEditable(input: unknown, placement?: Placement): boolean {
  return openValidatedAppView(input, true, placement);
}

function openValidatedAppView(input: unknown, editable: boolean, placement?: Placement): boolean {
  const base = appViewRef(input);
  if (!base) return false;
  const ref = editable ? { ...base, editable: true as const } : base;
  const id = appViewId(ref);
  const tabs = upsertAppView(state.tabs, id, ref);
  set({ ...state, tabs, ...present(tabs, state.active, state.lastOpened, state.layout, id, placement), lastOpened: id, open: true });
  artifactFocused("user");
  return true;
}

/** Reopening a view supplies its route and view identity, not a second tab. */
function upsertAppView(tabs: CanvasTab[], id: string, ref: AppViewRef): CanvasTab[] {
  const current = tabs.find((tab) => tab.id === id);
  if (!current) return [...tabs, appTab(id, ref)];
  if (!current.app || (sameRoute(current.app.route, ref.route) && current.app.viewId === ref.viewId && current.app.editable === ref.editable)) return tabs;
  const { viewId: _viewId, viewLabel: _viewLabel, editable: _editable, ...rest } = current.app;
  const { route, viewId, viewLabel, editable } = ref;
  const next = {
    ...current,
    title: ref.title,
    app: {
      ...rest, route,
      ...(viewId === undefined ? {} : { viewId }),
      ...(viewLabel === undefined ? {} : { viewLabel }),
      ...(editable === undefined ? {} : { editable }),
    },
  };
  return tabs.map((tab) => tab === current ? next : tab);
}

/** Toggle editable mode on an existing app tab in place. */
export function setAppViewEditable(id: string, editable: boolean): void {
  set({
    ...state,
    tabs: state.tabs.map((t) => {
      if (!t.app || t.id !== id) return t;
      const { editable: _prev, ...rest } = t.app;
      return { ...t, app: editable ? { ...rest, editable: true as const } : rest };
    }),
  });
}

/** The frame navigated inside its tab. The route stays on the tab: the
 *  board URL is the full-page app's, and is never written from here. */
export function patchAppViewRoute(id: string, patch: RoutePatch): void {
  set({
    ...state,
    tabs: state.tabs.map((t) => {
      if (!t.app || t.id !== id) return t;
      const route = applyRoutePatch(t.app.route, patch);
      // Navigating to another section or record leaves the declared view (CAD-2710); a params-only change stays in it.
      const same = route.section === t.app.route.section && route.record_id === t.app.route.record_id;
      const { viewId: _viewId, viewLabel: _viewLabel, ...rest } = t.app;
      return { ...t, title: appViewTitle(t.id, t.app.title, route), app: same ? { ...t.app, route } : { ...rest, route } };
    }),
  });
}

export function focusTab(id: string): void {
  if (!state.tabs.some((t) => t.id === id)) return;
  const shown = present(state.tabs, state.active, state.lastOpened, state.layout, id);
  if (shown.active !== state.active || shown.layout !== state.layout || !state.open) set({ ...state, ...shown, open: true });
  artifactFocused("user");
}

export function closeTab(id: string): void {
  const index = state.tabs.findIndex((t) => t.id === id);
  if (index < 0) return;
  const tabs = state.tabs.filter((t) => t.id !== id);
  if (tabs.length === 0) {
    const kept = [...emptiedListeners].some((l) => l());
    if (!kept) rememberDismissal();
    set({ ...state, tabs, active: null, open: false });
    return;
  }
  const active = state.active === id ? tabs[Math.min(index, tabs.length - 1)].id : state.active;
  set({ ...state, tabs, active });
}


function rememberDismissal(): void {
  if (currentTurn !== null) closedTurns.add(currentTurn);
  else if (pendingDismissal) for (const turn of pendingDismissal) closedTurns.add(turn);
}

export function openPdfOverlay(doc: PdfOverlayDoc): void {
  set({ ...state, pdfOverlay: doc });
}

export function closePdfOverlay(): void {
  if (!state.pdfOverlay) return;
  set({ ...state, pdfOverlay: null });
}

/** Keep the drawer closed for the active turn, or for already pending requests. */
export function closeDrawer(): void {
  const open = state.open || state.pdfOverlay !== null;
  if (open || pendingDismissal !== undefined) rememberDismissal();
  if (open) set({ ...state, open: false, pdfOverlay: null });
}

/** Show the drawer again over the tabs it already holds (the Browser tab
 *  was hiding itself out of a drawer that it alone had opened). */
export function showDrawer(): void {
  if (state.tabs.length > 0 && !state.open) set({ ...state, open: true });
}

onAgentSurfaceScopeChange(() => {
  for (const tab of state.tabs) {
    if (tab.agentSurface && !isCurrentAgentSurface(tab.agentSurface.view, state.conversation)) closeTab(tab.id);
  }
});

// An uncertain session pauses reads immediately, even before an identity reset.
onPrivateReadsPaused(() => {
  if (state.pdfOverlay) closePdfOverlay();
  for (const tab of state.tabs) if (tab.workbook || tab.agentSurface || tab.wiki) closeTab(tab.id);
});

// A confirmed identity change drops this conversation's tabs: titles and
// versions belong to the person who was signed in.
onPrivateSessionReset(() => {
  clearSavedLayouts();
  resetCanvas();
});

export function selectVersion(id: string, version: number): void {
  set({
    ...state,
    tabs: state.tabs.map((t) => (t.id !== id || t.app ? t : { ...t, selected: version, follow: version >= t.latest })),
  });
}
