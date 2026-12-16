import { Suspense, useCallback, useEffect, useMemo, useRef, useState } from "react";
import { api, ApiError, type WriteResp } from "./lib/api";
import { useLocale } from "./lib/locale";
import type { AgentTab } from "./features/agents/agentTabModel";
import "./features/agents/recruit.css";
import { installationAppHref } from "./features/apps/appViewModel";
import type { ActiveInstallation, AppShellHeaderTargets } from "./features/app-shell/AppShell";
import { Notice } from "./features/app-shell/shared/States";
import { ScreenLoading } from "./ui/ScreenLoading";
import type { Viewer } from "./features/projects/work";
import { buildAppNav, readLastApp, sectionFromSearch, writeLastApp, type LastApp, type VerifiedApp } from "./features/app-shell/appNav";
import { useWhatsAppUnread } from "./features/app-shell/whatsappUnread";
import { useCanvasChrome } from "./features/canvas/canvasChrome";
import { noteAppScreen, noteProjectVisit, updateSidebarPrefs, useSidebarPrefs } from "./features/app-shell/sidebarPrefs";
import { parseAppDisplayI18n } from "./features/workspace-apps/appLocale";
import { isSocialContent } from "./features/workspace-apps/socialContentSupport";
import { parseNavigation } from "./features/workspace-apps/screen/screenLifecycle";
import { useInstallations, type InstallationsState } from "./features/workspace-apps/useInstallations";
import { APPS_CHANGED_EVENT, type Installation } from "./features/workspace-apps/workspaceApps";
import { appLoadErrorCopy } from "./features/explorer/appErrors";
import { restoreDetailFocus } from "./features/work-items/focus";
import { applyDecisionDone, homeNeedIssueId, type HomeDecisionOpen, type MyWorkDraft, type WorkItemOrigin } from "./lib/workItems";
import { presetPresentation } from "./features/projects/presetModel";
import { isProjectViewer, readPolicy } from "./features/projects/policyContract";
import { issuePath, refreshIssueIds } from "./features/issues/model";
import { IssuePageSkeleton } from "./features/issues/IssueSkeleton";
import { openIssueView } from "./features/canvas/canvasStore";
import { onBrowserAlert } from "./features/canvas/browserStore";
import { wikiHidesChatCanvas } from "./features/wiki/paths";
import { documentsNavHidden, documentsProbe } from "./features/documents/documentsProbe";
import { documentsViewer } from "./features/documents/documentsAccess";
import { parseHostedWorkspaces } from "./features/settings/accountDisplay";
import { isPersonalOwnerSession, offersBilling, settingsLabel, settingsNavGroups, settingsRedirect } from "./features/settings/settingsNav";
import { useHostedTrialStatus } from "./features/settings/useHostedTrialStatus";
import { MobileTrialPill, TrialStatusCard } from "./ui/TrialStatusCard";
import { useHostedTemplatePendingCount } from "./features/templates/HostedTemplateReview";
import type { DocumentFollowUpState } from "./features/home/NeedsRail";
import { countNonLegacyRequests } from "./features/decisions/stagedWrite";
import { ownerDecisionsOn, useDecisions } from "./features/decisions/useDecisions";
import { useHomeCount } from "./features/home/todoLocal";
import { useManagedDeliveryActivity } from "./features/home/useManagedDeliveryActivity";
import { contextNavigationSearch } from "./features/projects/contextRoute";
import Sidebar from "./ui/Sidebar";
import MobileNavigation from "./ui/MobileNavigation";
import { NavList, ProjectList } from "./ui/NavList";
import Link from "./ui/Link";
import Button from "./ui/Button";
import PageState from "./ui/PageState";
import { wikiAvailable } from "./lib/wikiAvailable";
import { boardSupports } from "./lib/capabilities";
import { MilestonesEnabled } from "./lib/boardCapabilities";
import SectionTabs from "./ui/SectionTabs";
import StatusChips from "./ui/StatusChips";
import AccountMenu from "./ui/AccountMenu";
import VersionLine from "./ui/VersionLine";
import ThemeToggle from "./ui/ThemeToggle";
import LocalLanguage from "./ui/LocalLanguage";
import BuildUpdateNotice from "./ui/BuildUpdateNotice";
import RouteErrorBoundary from "./ui/RouteErrorBoundary";
import HeaderSearch, { type HeaderSearchHandle } from "./ui/HeaderSearch";
import NotificationInbox from "./features/threads/NotificationInbox";
import { NotificationToastProvider } from "./features/threads/NotificationToast";
import SetupNudge from "./features/setup/SetupNudge";
import AuthBoundary, { type SubscribeVerifiedTick } from "./features/auth/AuthBoundary";
import SignIn from "./features/auth/SignIn";
import { metaAccess, wakingBanner } from "./features/auth/access";
import {
  hireBlock,
  kickoffBlock as operatorKickoffBlock,
  policyBlock,
  sessionAdmissible,
  writeBlock,
} from "./features/auth/gate";
import { HireBlock, WriteGate } from "./features/auth/WriteGate";
import { sessionHeaders } from "./lib/sessionKey";
import { onPrivateSessionReset, privateReadsAllowed, privateSessionGeneration, withPrivateOperation } from "./lib/privateSession";
import { lazyRoute, watchUiBuild } from "./lib/chunkRecovery";
import { useBoardLiveUpdates } from "./lib/useBoardLiveUpdates";
import { UI_BUILD } from "./lib/sse";
import { runningRelease } from "./lib/fmt";
import { applyDraft, composerField, sessionStore, stashDraft, takeDraft } from "./lib/draft";
import Toast, { type ToastMsg } from "./ui/Toast";
import { IconList, IconRefresh, IconSidebarCollapse, IconSidebarExpand } from "./ui/icons";
import type { BoardFilters } from "./lib/filters";
import type { UpdateBanner } from "./lib/types";
import { RESOURCE_NAMES, type ResourceState } from "./lib/cache";
import { noteThreadsChanged } from "./features/threads/threadsClient";
import { noteMasterChanged } from "./lib/masterChanged";
import { applyThemePref } from "./lib/theme";
import { isPrintPath } from "./features/print/printRequest";
import { useHomeUnread } from "./features/app-shell/chat/homeUnread";
import { AssistantUnreadProbes } from "./features/app-shell/chat/unreadShell";
import { WhatsAppUnreadProbes } from "./features/app-shell/WhatsAppUnreadProbes";
import { ScreenLaunchRoute } from "./features/workspace-apps/screen/ScreenLaunchRoute";
import { applyIssueCollectionChange, cache, onIssueUnavailable, optimisticIssueStatus, resources, type MyWorkList } from "./lib/resources";
import { useMaybeResource, useResource } from "./lib/useResource";
import { useDeferredOverview } from "./lib/useDeferredOverview";

const Home = lazyRoute(() => import("./features/home/Home"));
const MyWork = lazyRoute(() => import("./features/home/MyWork"));
const Agents = lazyRoute(() => import("./features/agents/Agents"));
const Apps = lazyRoute(() => import("./features/apps/Apps"));
const AppDetail = lazyRoute(() => import("./features/apps/AppDetail"));
const Explorer = lazyRoute(() => import("./features/explorer/Explorer"));
const CatalogDetail = lazyRoute(() => import("./features/explorer/CatalogDetail"));
const ManageApp = lazyRoute(() => import("./features/explorer/ManageApp"));
const loadAppShell = () => import("./features/app-shell/AppShell");
const AppShell = lazyRoute(loadAppShell);
const warmAppShell = () => { void loadAppShell().catch(() => {}); };

/** Only an ordinary primary route can take the combined scope/mount response. */
function primaryScreenLaunch(installation: Installation): string | null {
  if (
    isSocialContent(installation) ||
    (installation.name === "waba" && installation.navigation?.default_section === "connection")
  ) return null;
  return installation.screen_launch_tag ?? null;
}
const WorkspaceApp = lazyRoute(() => import("./features/workspace-apps/WorkspaceApp"));
const Board = lazyRoute(() => import("./features/projects/Board"));
const WorkItemDetail = lazyRoute(() => import("./features/work-items/WorkItemDetail"));
const ProjectSettings = lazyRoute(() => import("./features/projects/ProjectSettings"));
const ProjectFinancials = lazyRoute(() => import("./features/projects/ProjectFinancials"));
const ProjectsOverview = lazyRoute(() => import("./features/projects/ProjectsOverview"));
const loadIssuePage = () => import("./features/issues/IssuePage");
const IssuePage = lazyRoute(loadIssuePage);
const warmIssuePage = () => { void loadIssuePage().catch(() => {}); };
const Epics = lazyRoute(() => import("./features/projects/Epics"));
const Milestones = lazyRoute(() => import("./features/projects/Milestones"));
const Plan = lazyRoute(() => import("./features/projects/Plan"));
const Timeline = lazyRoute(() => import("./features/projects/Timeline"));
const MasterPermissions = lazyRoute(() => import("./features/settings/MasterPermissions"));
const CanvasDrawer = lazyRoute(() => import("./features/canvas/CanvasDrawer"));
const Memory = lazyRoute(() => import("./features/settings/Memory"));
const Members = lazyRoute(() => import("./features/settings/Members"));
const DocumentTypes = lazyRoute(() => import("./features/settings/DocumentTypes"));
const DocumentsScreen = lazyRoute(() => import("./features/documents/DocumentsScreen"));
const ModelDefaults = lazyRoute(() => import("./features/settings/ModelDefaults"));
const PlatformAccount = lazyRoute(() => import("./features/settings/PlatformAccount"));
const Connections = lazyRoute(() => import("./features/settings/Connections"));
const CredentialEntry = lazyRoute(() => import("./features/connections/CredentialEntry"));
const CredentialAuthorize = lazyRoute(() => import("./features/connections/CredentialAuthorize"));
const EmailSending = lazyRoute(() => import("./features/settings/EmailSending"));
const EmailAccount = lazyRoute(() =>
  import("./features/settings/EmailSending").then((m) =>
    m ? { default: m.EmailAccount } : (undefined as never),
  ),
);
const SettingsLayout = lazyRoute(() => import("./features/settings/SettingsLayout"));
const General = lazyRoute(() => import("./features/settings/General"));
const HostedStatus = lazyRoute(() => import("./features/settings/HostedStatus"));
const Daemons = lazyRoute(() => import("./features/settings/Daemons"));
const AdvancedCustody = lazyRoute(() => import("./features/settings/AdvancedCustody"));
const Preferences = lazyRoute(() => import("./features/settings/Preferences"));
const Security = lazyRoute(() => import("./features/settings/Security"));
const TechnicalSupport = lazyRoute(() => import("./features/settings/TechnicalSupport"));
const Templates = lazyRoute(() => import("./features/templates/Templates"));
const Update = lazyRoute(() => import("./features/settings/Update"));
const Outbox = lazyRoute(() => import("./features/outbox/Outbox"));
const JobHistory = lazyRoute(() => import("./features/home/JobHistory"));
const ThreadsPage = lazyRoute(() => import("./features/threads/ThreadsPage"));
const Context = lazyRoute(() => import("./features/projects/Context"));
const Wiki = lazyRoute(() => import("./features/wiki/Wiki"));
const Setup = lazyRoute(() => import("./features/setup/Setup"));
const PrintView = lazyRoute(() => import("./features/print/PrintView"));
import {
  appNavigationSearch,
  goTo,
  legacyRedirect,
  locationHref,
  matchRoute,
  openProject,
  readLocation,
  stripAppRouteParams,
  withProject,
  type AppLocation,
  type Route,
  type Screen,
  type SectionQueryInput,
} from "./lib/router";
import { humanThreadsAvailable } from "./lib/humanThreads";
import { navigate, setHardNavPredicate, useHref } from "./lib/useLocation";
import { NavigationProvider } from "../screen-ui/src/navigation";
import { hostNavigation } from "./ui/hostNavigation";
import {
  browserStoredProjectView,
  persistBrowserProjectView,
  type ProjectView,
} from "./lib/urlState";
import type { Health, IssueCard, Meta, Project } from "./lib/types";

/** The location as the app reads it — the URL is the only copy. */
function currentLocation(): AppLocation {
  return readLocation(location.pathname, location.search, browserStoredProjectView());
}

/** Active section query keys reported by the mounted workspace app or installed menu apps, cleared on exit or reset. */
let mountedAppSectionQueries: readonly string[] = [];

function navigationSearch(
  from: Route,
  to: Route,
  rawSearch: string,
  sectionQueries?: SectionQueryInput,
): string {
  return appNavigationSearch(
    from,
    to,
    contextNavigationSearch(from, to, rawSearch),
    sectionQueries ?? mountedAppSectionQueries,
  );
}

/** Move to a new location built from the current one. */
function update(fn: (current: AppLocation) => AppLocation, opts?: { replace?: boolean }): void {
  const current = currentLocation();
  const next = fn(current);
  navigate(locationHref(next, navigationSearch(current.route, next.route, location.search), current.route), opts);
}

const settingsHomeRoute: Route = { screen: "settings", section: "models" };

const SCREEN_LABEL: Record<Screen, string> = {
  home: "home",
  projects: "projects",
  apps: "apps",
  appsExplore: "explore",
  appsCatalog: "app",
  appsManage: "manage",
  workspaceApp: "app",
  workspaceAppKey: "app",
  agents: "agents",
  threads: "channels",
  myWork: "my work",
  wiki: "wiki",
  documents: "documents",
  outbox: "outbox",
  activity: "job history",
  setup: "setup",
  settings: "settings",
  credentialEntry: "secure form",
  credentialAuthorize: "authorize entry",
  login: "sign in",
  issue: "issue",
  notFound: "not found",
};


/** Patch a loaded queue row in place; an issue that left the caller drops out. */
function mergePersonalCard(previous: MyWorkList, card: IssueCard): MyWorkList {
  const index = previous.issues.findIndex((row) => row.id === card.id);
  // New/reassigned rows need a fresh scoped projection, never an unrelated
  // board patch or an old write response that could resurrect a removed row.
  if (index < 0) return previous;
  if (card.owner !== previous.owner) {
    return { ...previous, issues: previous.issues.filter((row) => row.id !== card.id) };
  }
  const old = previous.issues[index];
  const issues = previous.issues.slice();
  issues[index] = {
    ...old,
    title: card.title,
    status: card.status,
    priority: card.priority,
    blocked: card.blocked,
    blocked_reason: card.blocked_reason ?? null,
    checks: card.checks,
    counts: { comments: card.counts.comments },
  };
  return { ...previous, issues };
}

function routeLoadingLabel(screen: Route["screen"]): string {
  switch (screen) {
    case "projects":
      return "Loading projects…";
    case "issue":
      return "Loading issue…";
    case "wiki":
      return "Loading wiki…";
    case "apps":
    case "appsExplore":
    case "appsCatalog":
    case "appsManage":
    case "workspaceApp":
    case "workspaceAppKey":
      return "Loading apps…";
    case "agents":
      return "Loading agents…";
    case "threads":
      return "Loading channels…";
    case "activity":
      return "Loading job history…";
    case "settings":
      return "Loading settings…";
    default:
      return "Loading…";
  }
}

function reloadWithDraft(): void {
  const storage = sessionStore();
  if (storage) stashDraft(storage, composerField(document)?.value);
  location.reload();
}

export default function App() {
  // CAD-1085: the trusted entry page is deliberately OUTSIDE AuthBoundary.
  // It holds no credential, renders its selector-only "continue on the
  // board" handoff even when signed out, and the auth POST document mounts
  // it with the memory-only entry key.
  // CAD-3141: preload the IssuePage chunk in parallel with AuthBoundary's `/api/meta`
  // verification when deep-linking directly to an issue or approval link.
  useEffect(() => {
    const initial = currentLocation().route;
    if (initial.screen === "issue") warmIssuePage();
  }, []);
  const entry = matchRoute(window.location.pathname);
  if (entry.screen === "credentialEntry") {
    return (
      <NavigationProvider adapter={hostNavigation}>
        <RouteErrorBoundary resetKey={entry.requestId} onReload={reloadWithDraft}>
          <Suspense fallback={<div className="px-4 lg:px-8 py-6"><ScreenLoading label="Loading…" /></div>}>
            <CredentialEntry requestId={entry.requestId} />
          </Suspense>
        </RouteErrorBoundary>
      </NavigationProvider>
    );
  }
  // AOS-711: the snapshot renderer's page — one app view, no chrome, under the signed-in viewer's own session.
  if (isPrintPath(window.location.pathname)) {
    applyThemePref("light");
    return (
      <NavigationProvider adapter={hostNavigation}>
        <AuthBoundary>
          {() => (
            <RouteErrorBoundary resetKey={window.location.search} onReload={reloadWithDraft}>
              <Suspense fallback={<div className="px-4 lg:px-8 py-6"><ScreenLoading label="Loading…" /></div>}>
                <PrintView search={window.location.search} />
              </Suspense>
            </RouteErrorBoundary>
          )}
        </AuthBoundary>
      </NavigationProvider>
    );
  }
  // Private room alerts share the admitted workspace's concealment and reset lifecycle.
  return (
    <NavigationProvider adapter={hostNavigation}>
      <AuthBoundary>{(meta, recheck, subscribeVerifiedTick) => (
        <NotificationToastProvider>
          <Workspace meta={meta} recheck={recheck} subscribeVerifiedTick={subscribeVerifiedTick} />
        </NotificationToastProvider>
      )}</AuthBoundary>
    </NavigationProvider>
  );
}

/** All private routes, subscriptions and effects live below read admission. */
function Workspace({ meta, recheck, subscribeVerifiedTick }: {
  meta: Meta;
  recheck: () => Promise<boolean>;
  subscribeVerifiedTick: SubscribeVerifiedTick;
}) {
  const { locale, t } = useLocale();
  // App selection lives in the URL — the route (`/projects/cadence`) plus
  // `?view=list&issue=CAD-16` — so a refresh or pasted link restores it.
  const href = useHref();
  const loc = useMemo(() => currentLocation(), [href]);
  const { route: matchedRoute, view, project, openId, filters } = loc;
  const hostedBoard = meta.hosted === true || meta.session?.origin === "public";
  const route: Route = hostedBoard && matchedRoute.screen === "settings" && matchedRoute.section === "templates"
    ? { screen: "notFound", path: window.location.pathname }
    : matchedRoute;
  const screen = route.screen;
  useHomeUnread(screen === "home");
  const fullHeight =
    screen === "home" || screen === "agents" || screen === "wiki" || screen === "threads" || screen === "settings" ||
    screen === "workspaceApp" || screen === "workspaceAppKey" ||
    (route.screen === "projects" && route.section === "context" && Boolean(route.slug));
  const search = href.includes("?") ? href.slice(href.indexOf("?")) : "";
  const [activeApp, setActiveApp] = useState<ActiveInstallation | null>(null);
  const onAppScreen = route.screen === "workspaceApp" || route.screen === "workspaceAppKey";
  // Fetch the route chunk while the installed-app index is being verified.
  useEffect(() => {
    if (onAppScreen) warmAppShell();
  }, [onAppScreen]);
  const setView = useCallback(
    (v: ProjectView) => update((c) => ({ ...c, view: v }), { replace: true }),
    [],
  );
  const setFilters = useCallback(
    (f: BoardFilters) => update((c) => ({ ...c, filters: f }), { replace: true }),
    [],
  );
  const goRoute = useCallback((r: Route) => update((c) => goTo(c, r)), []);
  const clearDeepLinkAction = useCallback(
    () =>
      update(
        (c) =>
          c.route.screen === "home" && c.route.actionId
            ? { ...c, route: { screen: "home", ...(c.route.privateChat ? { privateChat: true } : {}) } }
            : c,
        { replace: true },
      ),
    [],
  );
  const [query, setQuery] = useState("");
  // Per-resource state (lib/cache.ts): loading, failed and empty stay
  // distinct, and a failed refresh keeps the last good payload as stale.
  const boardProject = route.screen === "projects" && route.section === "issues" ? route.slug : null;
  const issueList = useMemo(() => boardProject === null ? resources.issues : resources.projectIssues(boardProject), [boardProject]);
  const issueListRef = useRef(issueList);
  useEffect(() => {
    if (issueListRef.current === issueList) return;
    issueListRef.current = issueList;
    void issueList.revalidate();
  }, [issueList]);
  const issuesState = useResource(issueList);
  const projectsState = useResource(resources.projects);
  const agentsState = useResource(resources.agents);
  const rawOverviewState = useResource(resources.overview);
  const viewerSub = meta?.session?.user?.sub ?? null;
  const viewerIsMember = meta?.session?.user?.role === "member";
  const supportWorkspaceId = meta?.support_workspace_id;
  const privateAssistantView = Boolean(
    hostedBoard && viewerSub !== null && (viewerIsMember || (route.screen === "home" && route.privateChat === true)),
  );
  const overviewState = useDeferredOverview(
    rawOverviewState,
    hostedBoard && meta.signed_in === true && meta.session?.origin === "public" &&
      sessionAdmissible(meta.session) && meta.session.user?.role === "operator" &&
      viewerSub !== null && !viewerSub.startsWith("operator-token:") && !privateAssistantView,
  );
  const decisionsOn = ownerDecisionsOn(meta);
  const decisions = useDecisions(decisionsOn);
  const templatePendingCount = useHostedTemplatePendingCount();
  const issues = issuesState.data ?? [];
  const projects = projectsState.data ?? [];
  const agents = agentsState.data;
  const [health, setHealth] = useState<Health | null | "unavailable">(null);
  const [partialUpdates, setPartialUpdates] = useState(false);
  const [streamHealthy, setStreamHealthy] = useState(false);
  const [updateBanner, setUpdateBanner] = useState<UpdateBanner | null>(null);
  // The open drawer's detail, cached per id: reopening a drawer paints
  // the last payload while it revalidates.
  const detailState = useMaybeResource(openId ? resources.issue(openId) : null);
  // CAD-1811: one shared work-item detail. `openId` (the URL) names the
  // issue; the origin and any hosted Home decision are mount state.
  const [workOrigin, setWorkOrigin] = useState<WorkItemOrigin | null>(null);
  const [decision, setDecision] = useState<HomeDecisionOpen | null>(null);
  const workOpener = useRef<Element | null>(null);
  const headerSearch = useRef<HeaderSearchHandle>(null);
  // Late decision replies read the live selection, never the render they
  // were created in (CAD-1811 review): a dismissed/replaced decision must
  // not close or replace what the operator is looking at now.
  const decisionRef = useRef<HomeDecisionOpen | null>(null);
  decisionRef.current = decision;
  // A deep-linked `?issue=` has no opener in this session: its origin is the
  // screen showing it. An explicit open records its own origin.
  const effectiveOrigin: WorkItemOrigin = workOrigin ??
    (screen === "home" ? "home" : screen === "myWork" ? "myWork" : screen === "threads" ? "threads" : "issue");
  const myWorkOn = boardSupports(meta, "my_work");
  const milestonesOn = boardSupports(meta, "milestones");
  const milestonesReady = meta !== null && milestonesOn;
  const workflowsOn = boardSupports(meta, "workflows");
  const workConversationsOn = boardSupports(meta, "work_conversations");
  const humanThreadsOn = boardSupports(meta, "human_threads");
  const credentialRequestsOn = boardSupports(meta, "credential_requests");
  const automaticUpdatesOn = boardSupports(meta, "app_automatic_updates");
  // Visibility only. The AOS-776 tenant independently authorizes each POST.
  const hostedRemovalEnabled = hostedBoard && meta.signed_in === true && meta.app_private_removal === true;
  // CAD-2286: the document lifecycle is hosted only. Only a hosted board is
  // probed; the nav shows Documents once the probe answers `available`.
  const documentsHosted = meta?.hosted === true;
  const managedFiles = documentsHosted && meta?.wiki_managed_files === true && wikiAvailable(meta);
  const wikiDiscovery = documentsHosted && meta?.signed_in === true && meta.wiki_discovery === true && wikiAvailable(meta);
  const wikiAgentEmail = documentsHosted && meta.wiki_agent_email === true && wikiAvailable(meta);
  const documentsProbeState = useMaybeResource(documentsHosted ? documentsProbe : null);
  const hiddenScreens: Screen[] = [
    ...(!myWorkOn ? ["myWork" as const] : []),
    ...(!workConversationsOn && !humanThreadsOn ? ["threads" as const] : []),
    ...(managedFiles || documentsNavHidden(documentsHosted, documentsProbeState?.data) ? ["documents" as const] : []),
  ];

  const personalState = useMaybeResource(screen === "myWork" && myWorkOn ? resources.myWork : null);
  // The peek's membership: one issue, asked of the server (the list holds one page).
  const membershipState = useMaybeResource(screen === "myWork" && myWorkOn && openId ? resources.myWorkIssue(openId) : null);
  const personalWanted = useRef(screen === "myWork" && myWorkOn);
  personalWanted.current = screen === "myWork" && myWorkOn;
  const [personalDrafts] = useState(() => new Map<string, MyWorkDraft>());
  const [, notifyPersonalDrafts] = useState(0);
  useEffect(() => onPrivateSessionReset(() => {
    personalDrafts.clear();
    mountedAppSectionQueries = [];
  }), [personalDrafts]);
  useEffect(() => onIssueUnavailable((id) => {
    const suffix = `:${id}`;
    let changed = false;
    for (const key of personalDrafts.keys()) {
      if (key.endsWith(suffix)) changed = personalDrafts.delete(key) || changed;
    }
    if (changed) notifyPersonalDrafts((version) => version + 1);
  }), [personalDrafts]);
  const personalReturn = useRef<{ id: string; scroll: number } | null>(null);
  const previousScreen = useRef(screen);
  const restorePersonal = useRef(false);
  const [toast, setToast] = useState<ToastMsg | null>(null);
  const [menuOpen, setMenuOpen] = useState(false);
  const closeMenu = useCallback(() => setMenuOpen(false), []);
  // A full-width canvas folds the sidebar to its rail without touching the person's own preference (CAD-2657).
  const { collapsed: sidebarPref, appsOpen } = useSidebarPrefs();
  const canvasFull = useCanvasChrome().full;
  const sidebarCollapsed = sidebarPref || canvasFull;
  const [desktopSidebar, setDesktopSidebar] = useState(() =>
    typeof window === "undefined" || typeof window.matchMedia !== "function" || window.matchMedia("(min-width: 1024px)").matches);
  useEffect(() => {
    if (typeof window.matchMedia !== "function") return;
    const media = window.matchMedia("(min-width: 1024px)");
    const update = () => setDesktopSidebar(media.matches);
    update();
    media.addEventListener("change", update);
    return () => media.removeEventListener("change", update);
  }, []);
  const sidebarCollapseRef = useRef<HTMLButtonElement>(null);
  const setSidebarCollapsed = (collapsed: boolean) => {
    updateSidebarPrefs((prefs) => ({ ...prefs, collapsed }));
    requestAnimationFrame(() => sidebarCollapseRef.current?.focus());
  };
  const [accountOpen, setAccountOpen] = useState(false);
  const trialStatus = useHostedTrialStatus(meta, route.screen === "settings" ? 1 : 0);
  const canUpgradeBilling = offersBilling(meta);
  // Hosted Worker builds do not identify the UI. Only the UI manifest can
  // confirm a hosted update; native boards can also use the stream stamp.
  const [nativeStaleBuild, setNativeStaleBuild] = useState<string | null>(null);
  const [uiStaleBuild, setUiStaleBuild] = useState<string | null>(null);
  const pendingBuild = (hostedBoard ? null : nativeStaleBuild) ?? uiStaleBuild;
  const [dismissedBuild, setDismissedBuild] = useState<string | null>(null);
  const toastTimer = useRef<number>(0);

  // Writes are off on a read-only board and, since CAD-313, until this
  // browser holds the operator's session — `block` says why.
  const boardReadOnly = meta?.read_only ?? false;
  const block = writeBlock(meta);
  const readOnly = block !== null;
  const [lifecycleVersion, setLifecycleVersion] = useState(0);
  const [archivedProjectsState, setArchivedProjectsState] = useState<{
    supported: boolean;
    projects: Project[] | null;
    loading: boolean;
    error: string | null;
  }>({ supported: true, projects: null, loading: false, error: null });
  const [archivedIssuesState, setArchivedIssuesState] = useState<ResourceState<IssueCard[]>>({
    status: "loading",
    data: null,
    error: null,
    inFlight: false,
    asOf: null,
  });

  const onProjectsIndex = route.screen === "projects" && route.slug === null && route.section === "overview";
  const viewedProjectSlug =
    route.screen === "issue" ? route.project : route.screen === "projects" ? route.slug : null;
  const viewedProjectMissingFromActive =
    viewedProjectSlug !== null &&
    (projectsState.status === "ok" || projectsState.status === "empty") &&
    !projects.some((p) => p.key === viewedProjectSlug);
  const needsArchivedLookup =
    viewedProjectMissingFromActive &&
    !(archivedProjectsState.projects?.some((p) => p.key === viewedProjectSlug) ?? false);

  useEffect(() => {
    if (!onProjectsIndex && !needsArchivedLookup && lifecycleVersion === 0) return;
    if (archivedProjectsState.supported === false) return;
    let active = true;
    setArchivedProjectsState((prev) => ({ ...prev, loading: true, error: null }));
    api
      .archivedProjects()
      .then((res) => {
        if (!active) return;
        setArchivedProjectsState({
          supported: res.archive_supported !== false,
          projects: res.projects,
          loading: false,
          error: null,
        });
      })
      .catch((e: unknown) => {
        if (!active) return;
        if (e instanceof ApiError && (e.status === 404 || e.status === 501)) {
          setArchivedProjectsState({ supported: false, projects: null, loading: false, error: null });
          return;
        }
        setArchivedProjectsState((prev) => ({
          ...prev,
          loading: false,
          error: e instanceof Error ? e.message : "Could not load archived projects",
        }));
      });
    return () => {
      active = false;
    };
  }, [onProjectsIndex, needsArchivedLookup, lifecycleVersion, archivedProjectsState.supported]);

  const viewedProjectArchived =
    viewedProjectMissingFromActive &&
    (archivedProjectsState.projects?.some((p) => p.key === viewedProjectSlug) ?? false);

  useEffect(() => {
    if (!viewedProjectArchived || !viewedProjectSlug) return;
    let active = true;
    setArchivedIssuesState((prev) => ({
      ...prev,
      status: prev.data ? prev.status : "loading",
      inFlight: true,
      error: null,
    }));
    api
      .archivedProjectIssues(viewedProjectSlug)
      .then((res) => {
        if (!active) return;
        setArchivedIssuesState({
          status: res.issues.length === 0 ? "empty" : "ok",
          data: res.issues,
          error: null,
          inFlight: false,
          asOf: Date.now(),
        });
      })
      .catch((e: unknown) => {
        if (!active) return;
        setArchivedIssuesState((prev) => ({
          ...prev,
          status: prev.data ? prev.status : "failed",
          inFlight: false,
          error: e instanceof Error ? e.message : "Could not load archived issues",
        }));
      });
    return () => {
      active = false;
    };
  }, [viewedProjectArchived, viewedProjectSlug, lifecycleVersion]);

  const handleLifecycleChange = useCallback(() => {
    setLifecycleVersion((v) => v + 1);
    void resources.projects.refresh();
    void issueListRef.current.refresh();
    if (overviewWantedRef.current) void resources.overview.refresh();
    if (personalWanted.current) void resources.myWork.refresh();
  }, []);

  const viewedProjectPolicyResource = useMemo(
    () => (hostedBoard && viewedProjectSlug ? resources.projectPolicy(viewedProjectSlug) : null),
    [hostedBoard, viewedProjectSlug],
  );
  const viewedProjectPolicyState = useMaybeResource(viewedProjectPolicyResource);
  useEffect(() => {
    if (viewedProjectPolicyResource && privateReadsAllowed()) {
      void viewedProjectPolicyResource.revalidate();
    }
  }, [viewedProjectPolicyResource]);
  const viewedProjectPolicy = useMemo(
    () =>
      hostedBoard && viewedProjectSlug && viewedProjectPolicyState?.data
        ? readPolicy(viewedProjectPolicyState.data, true)
        : null,
    [hostedBoard, viewedProjectSlug, viewedProjectPolicyState?.data],
  );
  const viewedProjectViewerReadOnly = isProjectViewer(viewedProjectPolicy);

  const projectWriteBlock = viewedProjectArchived
    ? t("This project is archived. Restore it in Project settings to make changes.")
    : viewedProjectViewerReadOnly
      ? t("You have read-only Viewer access to this project.")
      : block;
  const projectReadOnly = projectWriteBlock !== null;
  const documentFollowUps: DocumentFollowUpState | undefined = managedFiles && meta?.signed_in === true
    ? overviewState.status === "failed"
      ? { status: "unavailable" }
      : overviewState.data?.document_follow_ups ??
        (overviewState.data ? { status: "unavailable" } : { status: "loading" })
    : undefined;
  const hosted = meta ? meta.hosted === true : undefined;
  const templateReviewEnabled = Boolean(hostedBoard && meta?.signed_in === true && meta.session?.origin === "public" && sessionAdmissible(meta.session) && viewerSub && !viewerSub.startsWith("operator-token:"));
  const templateReviewCanApprove = templateReviewEnabled && meta?.session?.user?.role === "operator" && meta?.operator === true && !readOnly;
  const actor = meta?.actor ?? "operator (ui)";
  // Platform operator sessions do not own a private app-agent setting.
  const appAgentSession = hosted && meta?.signed_in && meta.session?.id && viewerSub && !viewerSub.startsWith("operator-token:")
    ? JSON.stringify([meta.session.id, viewerSub])
    : null;
  // CAD-1423: change signal for the notification inbox. The verified identity is
  // still read from the daemon by the inbox itself; this only says when to re-check.
  const authEpoch = JSON.stringify([meta?.signed_in ?? null, meta?.session?.id ?? null, meta?.session?.user?.sub ?? null, meta?.read_only ?? null]);
  const personalGeneration = privateSessionGeneration();
  const personalIdentity = JSON.stringify([personalGeneration, meta.session?.id, meta.session?.user?.sub, meta.actor]);
  // The routine `refresh` below is the only probe: it runs on mount and on
  // every recheck, so a mount probes once. A latched `unavailable` answer
  // makes no request for the rest of the session.

  // A board that says what Settings it serves never shows a page it doesn't.
  const emailAvailable = !meta?.settings_sections || meta.settings_sections.includes("email");
  const settingsTarget = route.screen === "settings"
    ? settingsRedirect(route.section, meta) ?? (!emailAvailable && route.section === "connections" && (route.page?.kind === "email" || route.page?.kind === "emailAccount") ? settingsRedirect("email", meta) : null)
    : null;
  useEffect(() => {
    const path = href.split("?")[0];
    if (path === "/settings/email" || path === "/settings/email/") {
      const target = legacyRedirect(path, search);
      if (target) navigate(target, { replace: true });
    }
  }, [href, search]);
  const settingsCrumb = route.screen === "settings" ? settingsLabel(settingsTarget ?? route.section) : null;
  useEffect(() => {
    if (settingsTarget) {
      const targetRoute: Route = { screen: "settings", section: settingsTarget };
      navigate(locationHref(goTo(loc, targetRoute), navigationSearch(route, targetRoute, search, null), route), { replace: true });
    }
  }, [settingsTarget]);
  const legacyDocumentsHref = managedFiles && route.screen === "documents"
    ? route.archived ? "/wiki?archived=1" : "/wiki"
    : null;
  useEffect(() => {
    if (legacyDocumentsHref) navigate(legacyDocumentsHref, { replace: true });
  }, [legacyDocumentsHref]);
  // The breadcrumb uses workspace identity, not the owner's financial data.
  const [orgIdentity, setOrgIdentity] = useState<{ scope: string; name: string; nameZh: string | null } | null>(null);
  useEffect(() => {
    if (meta.platform_account_configured !== true) return;
    const abort = new AbortController();
    void withPrivateOperation(async (operation) => {
      if (hostedBoard) {
        const response = await operation.fetch("/api/account/workspaces", { headers: sessionHeaders() });
        const data: unknown = response.ok ? await response.json() : null;
        operation.assertCurrent();
        const payload = parseHostedWorkspaces(data);
        const current = payload?.workspaces.find((workspace) => workspace.workspaceId === payload.currentWorkspaceId);
        if (current) {
          setOrgIdentity({ scope: personalIdentity, name: current.name, nameZh: current.nameZh });
        }
        return;
      }
      const response = await operation.fetch("/api/platform-account", { headers: sessionHeaders() });
      const data: unknown = response.ok ? await response.json() : null;
      operation.assertCurrent();
      const account = data && typeof data === "object" && "account" in data ? data.account : null;
      const company = account && typeof account === "object" && "company" in account ? account.company : null;
      const name = company && typeof company === "object" && "name" in company && typeof company.name === "string" ? company.name : "";
      setOrgIdentity({ scope: personalIdentity, name, nameZh: null });
    }, abort.signal).catch(() => undefined);
    return () => abort.abort();
  }, [meta.platform_account_configured, hostedBoard, personalIdentity]);
  const headerOrgName = meta.platform_account_configured === true && orgIdentity?.scope === personalIdentity
    ? (locale === "zh-TW" ? orgIdentity.nameZh?.trim() : "") || orgIdentity.name.trim() || "Cadence"
    : "Cadence";

  useEffect(() => {
    persistBrowserProjectView(view);
  }, [view]);

  // Home and Apps consume the overview payload.
  const overviewWanted = screen === "home" || screen === "apps";
  const overviewWantedRef = useRef(overviewWanted);
  overviewWantedRef.current = overviewWanted;


  // The peek's id and the issue page's id, read through refs so the
  // stream and poll handlers stay stable. The page clears `openId`, so
  // the fallback has to name the id on screen or that detail goes stale
  // while `/api/stream` is down.
  const openIdRef = useRef(openId);
  openIdRef.current = openId;
  const pageIssueRef = useRef<string | null>(route.screen === "issue" ? route.id : null);
  pageIssueRef.current = route.screen === "issue" ? route.id : null;
  const hostedRef = useRef(meta?.hosted === true);
  hostedRef.current = meta?.hosted === true;
  const loadDetail = useCallback((force = true) => {
    for (const id of refreshIssueIds(openIdRef.current, pageIssueRef.current)) {
      if (force) {
        void resources.issue(id).invalidate();
        if (!hostedRef.current) void resources.lane(id).invalidate();
      } else {
        void resources.issue(id).revalidate();
        if (!hostedRef.current) void resources.lane(id).revalidate();
      }
    }
    // The peek's quick actions need a current membership too, so a refresh
    // recovers a failed membership read without reopening the peek.
    if (personalWanted.current && openIdRef.current) {
      if (force) void resources.myWorkIssue(openIdRef.current).invalidate();
      else void resources.myWorkIssue(openIdRef.current).revalidate();
    }
  }, []);
  useEffect(() => {
    if (openId) void resources.issue(openId).revalidate();
  }, [openId]);
  useEffect(() => {
    setWorkOrigin(null);
  }, [screen]);
  // A route change, Back/Forward, "Open full issue" or any other selection
  // replaces or removes the hosted decision: retire it at once so a late
  // reply for that opening cannot close or advance what is shown now.
  useEffect(() => {
    if (decision === null) return;
    if (homeNeedIssueId(decision.need) === openId && effectiveOrigin === "home") return;
    decisionRef.current = null;
    setDecision(null);
  }, [decision, openId, effectiveOrigin]);

  const invalidatePersonal = useCallback(() => {
    if (personalWanted.current) void resources.myWork.invalidate();
    else resources.myWork.markInvalid();
    cache.invalidate("myWorkIssue");
  }, []);
  useEffect(() => {
    if (screen === "myWork" && openId) void resources.myWorkIssue(openId).revalidate();
  }, [screen, openId]);

  useEffect(() => {
    if (screen === "myWork" && previousScreen.current !== "myWork") restorePersonal.current = true;
    previousScreen.current = screen;
    if (screen !== "myWork" || !restorePersonal.current || !personalReturn.current ||
        !personalState?.data || personalState.status === "failed" || personalState.status === "stale") return;
    const saved = personalReturn.current;
    const frame = requestAnimationFrame(() => {
      restorePersonal.current = false;
      window.scrollTo(0, saved.scroll);
      let trigger: HTMLElement | null = null;
      document.querySelectorAll<HTMLElement>("[data-my-work-inspect]").forEach((element) => {
        if (element.dataset.myWorkInspect === saved.id) trigger = element;
      });
      const target = trigger ?? document.querySelector<HTMLElement>("[data-my-work] h1");
      if (target) {
        if (!trigger) target.tabIndex = -1;
        target.focus({ preventScroll: true });
      }
    });
    return () => cancelAnimationFrame(frame);
  }, [screen, personalState?.data, personalState?.status]);

  // The overview costs a daemon probe + gh cache read (~seconds), so it
  // is fetched only while a screen that reads it is on screen —
  // revalidated when that screen comes back, painting the last payload
  // meanwhile. Requests coalesce.
  useEffect(() => {
    if (overviewWanted) void resources.overview.revalidate();
  }, [overviewWanted]);

  // Bootstrap is owned by AuthBoundary. A private refresh first verifies
  // the current session; failed verification pauses this entire Activity.
  const healthRequest = useRef(0);
  const initialRouteRef = useRef(route);
  const deferredBootTimer = useRef<number | null>(null);
  const deferredBootUnsub = useRef<(() => void) | null>(null);
  useEffect(() => () => {
    if (deferredBootTimer.current !== null) window.clearTimeout(deferredBootTimer.current);
    deferredBootUnsub.current?.();
  }, []);

  const runWorkspaceWave = useCallback((generation: number, force: boolean) => {
    if (!privateReadsAllowed() || generation !== privateSessionGeneration()) return;
    const healthProbe = ++healthRequest.current;
    api.health()
      .then((next) => {
        if (healthProbe === healthRequest.current) setHealth(next);
      })
      .catch(() => {
        if (healthProbe === healthRequest.current) setHealth("unavailable");
      });
    void resources.projects.refresh();
    const activeIssues = issueListRef.current;
    void activeIssues.refresh();
    if (activeIssues !== resources.issues && resources.issues.observed()) void resources.issues.refresh();
    void resources.agents.refresh();
    // A remounted boot effect can follow the route's settled Overview read.
    if (overviewWantedRef.current) void (force ? resources.overview.refresh() : resources.overview.revalidate());
    if (personalWanted.current) void resources.myWork.refresh();
    // CAD-2286: a probe that failed recovers on the routine recheck; a
    // latched `unavailable` answers from the store without a request.
    if (documentsHosted) void documentsProbe.revalidate();
  }, [documentsHosted]);

  const runRefreshReads = useCallback((generation: number, force = true, coldRoute: Route | null = null) => {
    if (!privateReadsAllowed() || generation !== privateSessionGeneration()) return;
    loadDetail(force);
    // CAD-3141: on a cold deep-link to an issue/approval URL, prioritize the issue +
    // approval request reads first and defer heavy workspace-wide list scans until the
    // initial issue read settles (or 1.5 s fallback) so they do not saturate the DO.
    if (coldRoute?.screen === "issue") {
      if (hostedRef.current && coldRoute.approvalId?.trim()) {
        void resources.approvalRequest(coldRoute.approvalId.trim()).revalidate();
      }
      const issueStore = resources.issue(coldRoute.id);
      const snap = issueStore.get();
      if (!snap.inFlight && snap.status !== "loading") {
        runWorkspaceWave(generation, force);
        return;
      }
      let flushed = false;
      const flush = () => {
        if (flushed) return;
        flushed = true;
        if (deferredBootTimer.current !== null) {
          window.clearTimeout(deferredBootTimer.current);
          deferredBootTimer.current = null;
        }
        deferredBootUnsub.current?.();
        deferredBootUnsub.current = null;
        runWorkspaceWave(generation, force);
      };
      deferredBootUnsub.current?.();
      deferredBootUnsub.current = issueStore.subscribe(() => {
        const next = issueStore.get();
        if (!next.inFlight && next.status !== "loading") flush();
      });
      if (deferredBootTimer.current !== null) window.clearTimeout(deferredBootTimer.current);
      deferredBootTimer.current = window.setTimeout(flush, 1_500);
      return;
    }
    runWorkspaceWave(generation, force);
  }, [loadDetail, runWorkspaceWave]);
  const runRefresh = useCallback((verifySession: boolean, force = true, coldRoute: Route | null = null) => {
    const generation = privateSessionGeneration();
    if (!verifySession) {
      runRefreshReads(generation, force, coldRoute);
      return;
    }
    void recheck().then((verified) => {
      if (!verified) return;
      runRefreshReads(generation, force, coldRoute);
    });
  }, [recheck, runRefreshReads]);
  const refresh = useCallback(() => {
    runRefresh(true);
  }, [runRefresh]);
  const retryAccess = useCallback(() => { void recheck(); }, [recheck]);
  // An unsigned reader (admitted only by --allow-anonymous-reads) is a
  // resolved non-operator: the server omits `operator` for it. Only a
  // claimed session whose proof is missing is genuinely unavailable.
  const access = metaAccess(meta);
  const { metaUnavailable } = access;
  const [recheckFinished, setRecheckFinished] = useState(false);
  useEffect(() => {
    setRecheckFinished(false);
    if (!metaUnavailable) return;
    const timer = window.setTimeout(() => setRecheckFinished(true), 60_000);
    return () => window.clearTimeout(timer);
  }, [metaUnavailable]);
  const initialMountGenRef = useRef<number | null>(privateReadsAllowed() ? privateSessionGeneration() : null);
  const initialReconcileGenRef = useRef<number | null>(privateReadsAllowed() ? privateSessionGeneration() : null);
  const bootedAtRef = useRef(Date.now());
  useEffect(() => {
    const generation = privateSessionGeneration();
    if (initialMountGenRef.current !== null && initialMountGenRef.current === generation && privateReadsAllowed()) {
      initialMountGenRef.current = null;
      runRefresh(false, false, initialRouteRef.current);
      return;
    }
    runRefresh(true, false, initialRouteRef.current);
  }, [runRefresh]);

  const reconcile = useCallback(() => {
    const generation = privateSessionGeneration();
    const isInitialBootReconcile =
      initialReconcileGenRef.current !== null &&
      initialReconcileGenRef.current === generation &&
      privateReadsAllowed();
    if (isInitialBootReconcile) {
      initialReconcileGenRef.current = null;
      // Initial mount already kicked off fresh reads for boot resources (`health`,
      // `projects`, `issues`, `agents`, `document-types`, `master`). When SSE
      // opens within 5s of mount, skip the duplicate post-open refetch wave.
      if (Date.now() - bootedAtRef.current < 5000) return;
    }
    // A GET begun before subscription can still be in flight. Invalidate
    // before refresh so it schedules one trailing post-subscription read;
    // refresh alone would merely join the potentially stale request.
    for (const key of RESOURCE_NAMES) {
      if (key === "overview" && !overviewWantedRef.current) resources.overview.markInvalid();
      else cache.invalidate(key);
    }
    cache.invalidate("lane");
    invalidatePersonal();
    noteThreadsChanged();
    noteMasterChanged();
    if (isInitialBootReconcile) {
      runRefresh(false);
      return;
    }
    refresh();
  }, [refresh, runRefresh, invalidatePersonal]);

  const liveUpdates = useBoardLiveUpdates(
    reconcile, invalidatePersonal, overviewWantedRef, mergePersonalCard, setPartialUpdates, setStreamHealthy,
    hostedBoard ? undefined : setNativeStaleBuild,
  );

  // Reload is explicit — never automatic. The composer draft is
  // stashed first so one click costs no text (CAD-573).
  const reload = useCallback(reloadWithDraft, []);

  // Detect UI-only deploys lazily on tab focus and upgrade cleanly on the
  // next navigation when no composer draft is active (CAD-3026).
  useEffect(() => watchUiBuild({
    localBuild: UI_BUILD,
    onStale: (build) => setUiStaleBuild(build),
  }), []);
  useEffect(() => {
    setHardNavPredicate(() => pendingBuild !== null);
    return () => setHardNavPredicate(null);
  }, [pendingBuild]);

  // After that reload the draft waits in storage; write it back once
  // the composer mounts — the reload may land on any route.
  useEffect(() => {
    const storage = sessionStore();
    const draft = storage ? takeDraft(storage) : null;
    if (!draft) return;
    const restore = () => {
      const field = composerField(document);
      if (field) applyDraft(field, draft);
      return field !== null;
    };
    if (restore()) return;
    const observer = new MutationObserver(() => {
      if (restore()) observer.disconnect();
    });
    observer.observe(document.body, { childList: true, subtree: true });
    const giveUp = window.setTimeout(() => observer.disconnect(), 30_000);
    return () => {
      window.clearTimeout(giveUp);
      observer.disconnect();
    };
  }, []);

  // Full reads are recovery only: suppress them while named heartbeat
  // frames prove the stream healthy; reconnects resync immediately.
  useEffect(() => {
    const onFocus = () => {
      if (!liveUpdates.current?.healthy()) {
        setStreamHealthy(false);
        refresh();
      }
    };
    const tick = () => {
      if (document.visibilityState === "visible") onFocus();
    };
    const timer = hostedBoard ? undefined : setInterval(tick, 30_000);
    const unsubscribe = hostedBoard ? subscribeVerifiedTick((generation) => {
      if (liveUpdates.current?.healthy()) return;
      setStreamHealthy(false);
      runRefreshReads(generation);
    }) : undefined;
    addEventListener("focus", onFocus);
    document.addEventListener("visibilitychange", tick);
    return () => {
      clearInterval(timer);
      unsubscribe?.();
      removeEventListener("focus", onFocus);
      document.removeEventListener("visibilitychange", tick);
    };
  }, [hostedBoard, refresh, runRefreshReads, subscribeVerifiedTick]);

  const say = useCallback((kind: ToastMsg["kind"], text: string) => {
    setToast({ kind, text });
    clearTimeout(toastTimer.current);
    toastTimer.current = window.setTimeout(() => setToast(null), 4200);
  }, []);
  // Share the rail's verified actions with the sidebar. Poll only on Home.
  const managedDelivery = useManagedDeliveryActivity(
    !hostedBoard || readOnly || privateAssistantView ? undefined : overviewState.data?.managed_delivery_targets,
    screen === "home",
    (ready) => {
      const first = ready[0]!;
      say("ok", ready.length > 1
        ? t("{count} pull requests need your decision in Activity.").replace("{count}", String(ready.length))
        : t(first.phase === "ready_to_queue"
          ? "{issue} is approved and ready to queue."
          : "{issue} is ready for your approval.").replace("{issue}", first.issue));
    },
  );
  const homeCount =
    useHomeCount(
      privateAssistantView ? undefined : overviewState.data?.needs_me,
      countNonLegacyRequests(decisions.pending, decisions.externalApprovalReceipts),
      privateAssistantView ? undefined : overviewState.data,
      managedDelivery,
      privateAssistantView ? undefined : agentsState.data?.feed_items,
    ) +
    (!readOnly && documentFollowUps?.status === "ready" ? documentFollowUps.pending.length : 0) +
    (templateReviewCanApprove ? templatePendingCount : 0);
  const homeCountPartial = overviewState.assignmentRead !== undefined;
  // CAD-2103: the Browser tab's failures reach the person here.
  useEffect(() => onBrowserAlert((text) => say("err", t(text))), [say, t]);


  /// A write response is authoritative: merge the fresh card into the
  /// board and the fresh detail into the drawer — no second fetch.
  const applyWrite = useCallback(
    (resp: WriteResp, verb: string) => {
      // A response can arrive after a newer GET retired this record. A
      // successful current read, not an older write response, restores it.
      if (resources.issue(resp.issue.id).get().discarded) {
        void resources.issue(resp.issue.id).invalidate();
        invalidatePersonal();
        return;
      }
      applyIssueCollectionChange({ type: "upsert", card: resp.card });
      resources.issue(resp.issue.id).write(() => resp.issue);
      resources.myWork.mutate((body) => mergePersonalCard(body, resp.card));
      // A status or owner change can move the row to another tab or person.
      invalidatePersonal();
      const warns = (resp.warnings ?? []).filter(Boolean);
      if (warns.length) {
        say("warn", `${verb} · ${warns.join(" · ")}`);
      } else {
        say("ok", verb);
      }
    },
    [say, invalidatePersonal],
  );

  const writeError = useCallback(
    (e: unknown, verb: string) => {
      const err = e as ApiError;
      // A delayed conflict snapshot can predate a newer move or removal.
      // Re-read the authorized collections instead of replaying its card.
      if (err.card) {
        cache.invalidate("issues");
        cache.invalidate("issue");
        invalidatePersonal();
      }
      say("err", `${verb} failed: ${err.message ?? e}`);
    },
    [say, invalidatePersonal],
  );

  /// Drag or drawer status change. `rev` is the card's if_rev token;
  /// Rollback only restores a row that is still speculative.
  const moveIssue = useCallback(
    (issue: IssueCard, status: string) => {
      if (block) {
        say("err", `writes are disabled — ${block}`);
        return;
      }
      if (issue.status === status) return;
      const rollback = optimisticIssueStatus(issue, status);
      api
        .patch(issue.id, { status }, issue.rev)
        .then((resp) => applyWrite(resp, `${issue.id} → ${status}`))
        .catch((e) => {
          rollback();
          writeError(e, `${issue.id} move`);
        });
    },
    [applyWrite, writeError, block, say],
  );

  /**
   * Open the shared detail for one issue. `nextDecision` carries the Home
   * decision that owns this opening; every other opener retires any hosted
   * decision immediately, so a late reply can never touch its successor.
   */
  const openWorkItem = useCallback((id: string, origin: WorkItemOrigin, nextDecision: HomeDecisionOpen | null = null) => {
    if (!openIdRef.current) workOpener.current = document.activeElement;
    decisionRef.current = nextDecision;
    setDecision(nextDecision);
    setWorkOrigin(origin);
    update((c) => ({ ...c, openId: id }));
  }, []);
  const openIssue = useCallback((id: string) => openWorkItem(id, "issue"), [openWorkItem]);
  const openHomeWork = useCallback((id: string) => openWorkItem(id, "home"), [openWorkItem]);
  const openHomeChatIssue = useCallback((id: string) => { openIssueView({ issue: id }); }, []);
  const openThreadsWork = useCallback((id: string) => openWorkItem(id, "threads"), [openWorkItem]);
  const closeIssue = useCallback(() => update((c) => ({ ...c, openId: null })), []);
  const rememberPersonal = useCallback((id: string) => {
    personalReturn.current = { id, scroll: window.scrollY };
  }, []);
  const openPersonal = useCallback((id: string) => {
    rememberPersonal(id);
    openWorkItem(id, "myWork");
  }, [rememberPersonal, openWorkItem]);
  const openDecision = useCallback((open: HomeDecisionOpen) => {
    const id = homeNeedIssueId(open.need);
    if (id === null) return;
    openWorkItem(id, "home", open);
  }, [openWorkItem]);
  /** Close the shared detail; My work gets its reading position back. */
  const closeWorkItem = useCallback(() => {
    const saved = effectiveOrigin === "myWork" ? personalReturn.current : null;
    setDecision(null);
    closeIssue();
    restoreDetailFocus(workOpener.current);
    if (saved !== null) requestAnimationFrame(() => window.scrollTo(0, saved.scroll));
  }, [effectiveOrigin, closeIssue]);
  /** A Home decision landed: mark the card, then move to the next reading item. */
  const finishDecision = useCallback((done: HomeDecisionOpen, _key: string, text: string) => {
    const outcome = applyDecisionDone(done, text, {
      decision: decisionRef.current,
      issueId: openIdRef.current,
      origin: effectiveOrigin,
    });
    if (outcome.kind === "ignored") return;
    if (outcome.kind === "closed") {
      closeWorkItem();
      return;
    }
    const id = homeNeedIssueId(outcome.next.need);
    if (id === null) closeWorkItem();
    else openWorkItem(id, "home", outcome.next);
  }, [effectiveOrigin, closeWorkItem, openWorkItem]);
  const openAgent = useCallback(
    (alias: string | null, tab?: AgentTab, profileId?: string) =>
      update((c) => ({ ...c, route: { screen: "agents", alias, profileId, ...(tab && tab !== "overview" ? { tab } : {}) } })),
    [],
  );
  // CAD-561: the draining banner. Cheap (the daemon's own view), polled
  // board-wide so an update is visible on every page, not only Settings.
  // Reads never overlap: the next one is scheduled after the last settles.
  // A hidden tab reads nothing; a visible tab reads at once on return.
  useEffect(() => {
    let stop = false;
    let inFlight = false;
    let timer: number | null = null;
    const clear = () => {
      if (timer !== null) window.clearTimeout(timer);
      timer = null;
    };
    const tick = () => {
      clear();
      if (stop || inFlight || document.hidden) return;
      inFlight = true;
      api
        .updateBanner()
        .then((next) => {
          if (!stop) setUpdateBanner(next);
        })
        .catch(() => undefined)
        .finally(() => {
          inFlight = false;
          if (!stop && !document.hidden) timer = window.setTimeout(tick, 15000);
        });
    };
    const onVisibility = () => {
      if (document.hidden) clear();
      else tick();
    };
    tick();
    document.addEventListener("visibilitychange", onVisibility);
    return () => {
      stop = true;
      clear();
      document.removeEventListener("visibilitychange", onVisibility);
    };
  }, []);

  const shortcutSlug = route.screen === "projects" ? route.slug : null;
  const navProject = shortcutSlug && projects.some((item) => item.key === shortcutSlug && !item.archived) ? shortcutSlug : null;
  useEffect(() => { if (navProject) noteProjectVisit(navProject); }, [navProject]);
  // Board-level Apps menu (CAD-784, CAD-1116): the installed apps come
  // from the verified installation list (or the shell's receipt for the
  // open one), never from the bare route, so a forged installId in the
  // URL produces no entry. The active or last-used app also lists its
  // sections, and that stays on every screen.
  const reportInstallation = useCallback((info: ActiveInstallation | null) => {
    setActiveApp((prev) => {
      if (prev === null && info === null) return prev;
      if (
        prev !== null && info !== null &&
        prev.installId === info.installId && prev.kind === info.kind && prev.title === info.title &&
        JSON.stringify(prev.navigation) === JSON.stringify(info.navigation) &&
        JSON.stringify(prev.i18n) === JSON.stringify(info.i18n)
      ) {
        return prev;
      }
      return info;
    });
  }, []);
  // Loading, error and ready stay separate: a failed refresh keeps the last
  // good list and says so; a busy daemon is retried before it does.
  // Only the operator may read the list; member and agent sessions would get a
  // 403 and a permanent notice, so they do not ask. CAD-1537: a signed-in
  // viewer of a `--read-only` board reads it as the operator's session does.
  const screenReader = meta?.operator === false && meta.signed_in === true &&
    (meta.session?.user?.role === "member" || boardReadOnly);
  const [appsTick, setAppsTick] = useState(0);
  useEffect(() => {
    const bump = () => setAppsTick((n) => n + 1);
    window.addEventListener(APPS_CHANGED_EVENT, bump);
    return () => window.removeEventListener(APPS_CHANGED_EVENT, bump);
  }, []);
  const listReader = meta?.operator === true || screenReader;
  // CAD-1537: a member resolves app keys from `/api/app-home`, never the
  // operator-only installed-app list.
  const memberHome = screenReader && !boardReadOnly;
  const onAppsBrowserRoute = route.screen === "apps" || route.screen === "appsExplore";
  const wasOnAppsBrowserRef = useRef(onAppsBrowserRoute);
  const [appsVisitTick, setAppsVisitTick] = useState(0);
  useEffect(() => {
    const entering = onAppsBrowserRoute && !wasOnAppsBrowserRef.current;
    wasOnAppsBrowserRef.current = onAppsBrowserRoute;
    if (entering) setAppsVisitTick((n) => n + 1);
  }, [onAppsBrowserRoute]);
  const installationsRefreshKey = `${appsVisitTick}:${appsTick}`;
  const installations = useInstallations(listReader, installationsRefreshKey, memberHome ? "home" : "list", meta?.operator === true);
  const screenLaunchScope = hostedBoard && meta.screen_launch_scope === true;
  const warmAppOnIntent = (installId: string, href: string): boolean => {
    if (!screenLaunchScope || href.includes("?")) return false;
    const installation = installations.list?.find((entry) => entry.install_id === installId);
    if (!installation || !primaryScreenLaunch(installation)) return false;
    // Intent can warm static code, never mint a document or action capability.
    warmAppShell();
    return true;
  };
  // A removed or disabled app is not an app to open: drop it from the menu.
  // It stays visible on the Apps surface, which is where it is managed.
  const installed: VerifiedApp[] = useMemo(
    () => (installations.list ?? [])
      .filter((i) => i.removed == null && (i.state ?? "active") === "active")
      .map((i) => ({
        installId: i.install_id,
        kind: i.name,
        title: i.title || i.name,
        navigation: parseNavigation(i.navigation),
        i18n: parseAppDisplayI18n(i.i18n, { wire: true }),
        listing: i.listing ?? null,
      })),
    [installations.list],
  );
  const keyInstallations = route.screen === "workspaceAppKey"
    ? (installations.list ?? []).filter((installation) =>
        installation.name === route.appKey &&
        installation.removed == null &&
        (installation.state ?? "active") === "active",
      )
    : [];
  let routeInstallId: string | null = null;
  if (route.screen === "workspaceApp") routeInstallId = route.installId;
  else if (route.screen === "workspaceAppKey" && installations.error === null && keyInstallations.length === 1) {
    routeInstallId = keyInstallations[0].install_id;
  }
  // CAD-1438: resolve an install id to its canonical `/apps/<key>` path
  // against the operator-verified list only — a removed install, an
  // unknown id or a shared key answers null (retired), never a guess.
  const resolveAppPath = useCallback(
    (installId: string) => installationAppHref(installations.list, installId),
    [installations.list],
  );
  const wabaInstalled = installed.find((app) => app.kind === "waba");
  const wabaAppPath = wabaInstalled ? resolveAppPath(wabaInstalled.installId) : null;
  const homeWabaHref = wabaAppPath ? `${wabaAppPath}?waba=connection` : null;
  const [appBreadcrumbTarget, setAppBreadcrumbTarget] = useState<HTMLSpanElement | null>(null);
  const [appActionsTarget, setAppActionsTarget] = useState<HTMLDivElement | null>(null);
  const receipt = onAppScreen && activeApp !== null && activeApp.installId === routeInstallId ? activeApp : null;
  const menuApps = receipt === null ? installed
    : installed.some((a) => a.installId === receipt.installId)
      ? installed.map((app) => app.installId === receipt.installId
          ? {
              ...app,
              navigation: receipt.navigation ?? app.navigation,
              i18n: receipt.i18n ?? app.i18n,
            }
          : app)
      : [...installed, receipt];
  const activeId = onAppScreen && routeInstallId !== null
    ? menuApps.find((a) => a.installId === routeInstallId)?.installId ?? null
    : null;
  // Keep existing unread subscriptions once mounted. Only defer initial
  // probes on an Apps route when the sidebar does not display those badges.
  const browsingApps = onAppsBrowserRoute || route.screen === "appsCatalog" || route.screen === "appsManage";
  const appsSidebarVisible = appsOpen && (menuOpen || (desktopSidebar && !sidebarCollapsed));
  const waitForApp = onAppScreen && activeApp === null;
  const deferUnreadProbes = waitForApp || route.screen === "settings" || (browsingApps && !appsSidebarVisible);
  const [unreadProbesMounted, setUnreadProbesMounted] = useState(false);
  useEffect(() => {
    if (!listReader) {
      setUnreadProbesMounted(false);
      return;
    }
    if (unreadProbesMounted) return;
    if (!deferUnreadProbes) {
      setUnreadProbesMounted(true);
      return;
    }
    // Bound the delay so a cold visit with a closed sidebar still gets
    // background notifications. Opening the sidebar cancels the delay.
    const timer = window.setTimeout(() => setUnreadProbesMounted(true), 2500);
    return () => window.clearTimeout(timer);
  }, [listReader, unreadProbesMounted, deferUnreadProbes]);
  // CAD-1193: one viewer for every consumer — `access` splits the
  // `operator: null` unknown into "checking" (a probe is still in
  // flight or has never run) and "unavailable" (a completed probe
  // could not answer), and `onRetryAccess` gives the surfaces a real
  // re-check instead of a reload. `operator === true` stays the only
  // grant; both unknowns and every failure grant nothing.
  const viewer = {
    readOnly,
    operator: access.operator,
    access: access.access,
    onRetryAccess: retryAccess,
    screenReader,
  };
  const [last, setLast] = useState<LastApp | null>(() => readLastApp());
  const selectedMenuApp = menuApps.find((app) => app.installId === activeId);
  const rememberedSectionQuery = onAppScreen && last?.sectionQuery && (
    (route.screen === "workspaceApp" && last.installId === route.installId) ||
    (route.screen === "workspaceAppKey" && last.appKey === route.appKey)
  ) ? last.sectionQuery : null;
  const keyMatchedSectionQuery = route.screen === "workspaceAppKey"
    ? installed.find((app) => app.kind === route.appKey)?.navigation?.section_query ?? null
    : null;
  const currentSectionQuery = onAppScreen
    ? (selectedMenuApp?.navigation?.section_query ??
        receipt?.navigation?.section_query ??
        keyMatchedSectionQuery ??
        rememberedSectionQuery)
    : null;
  const activeSectionQueries = useMemo(() => {
    if (!onAppScreen) return [];
    const set = new Set<string>();
    if (currentSectionQuery) set.add(currentSectionQuery);
    for (const app of menuApps) {
      if (app.navigation?.section_query) set.add(app.navigation.section_query);
    }
    return Array.from(set);
  }, [onAppScreen, currentSectionQuery, menuApps]);
  useEffect(() => {
    mountedAppSectionQueries = activeSectionQueries;
    return () => {
      mountedAppSectionQueries = [];
    };
  }, [activeSectionQueries]);
  const activeAppKey = selectedMenuApp?.kind ?? receipt?.kind ?? (route.screen === "workspaceAppKey" ? route.appKey : null);
  const activeDeclaredSectionQuery = selectedMenuApp?.navigation?.section_query ?? receipt?.navigation?.section_query ?? null;
  const activeSection = selectedMenuApp ? sectionFromSearch(search, selectedMenuApp.navigation) : null;
  useEffect(() => {
    if (activeId === null) return;
    setLast((prev) => {
      if (
        prev !== null &&
        prev.installId === activeId &&
        prev.section === activeSection &&
        (prev.appKey ?? null) === activeAppKey &&
        (prev.sectionQuery ?? null) === activeDeclaredSectionQuery
      ) {
        return prev;
      }
      const next: LastApp = {
        installId: activeId,
        section: activeSection,
        ...(activeAppKey ? { appKey: activeAppKey } : {}),
        ...(activeDeclaredSectionQuery ? { sectionQuery: activeDeclaredSectionQuery } : {}),
      };
      writeLastApp(next);
      return next;
    });
  }, [activeId, activeSection, activeAppKey, activeDeclaredSectionQuery]);
  // CAD-1692: the sidebar unfolds Apps on entering an app, judged from the route.
  useEffect(() => { noteAppScreen(onAppScreen, activeId); }, [onAppScreen, activeId]);
  /** The href of a route, carrying the scope and drawer like `goTo`. */
  const hrefFor = (r: Route) => {
    // The directory is an explicit destination, not the carried project scope.
    const next = r.screen === "projects" && r.slug === null && r.section === "overview"
      ? { ...loc, route: r, project: "all" }
      : goTo(loc, r);
    return locationHref(next, navigationSearch(route, r, search, activeSectionQueries), route);
  };
  // The sidebar and the phone menu open a project page. The chip row
  // and the memory picker filter the screen, and only a screen that has one.
  const projectHref = (key: string) => {
    const next = openProject(loc, key);
    return locationHref(next, navigationSearch(route, next.route, search, activeSectionQueries), route);
  };
  const filterHref = (key: string) => {
    const next = withProject(loc, key);
    return locationHref(next, navigationSearch(route, next.route, search, activeSectionQueries), route);
  };
  const whatsappUnread = useWhatsAppUnread();
  const hiddenAppSections = useCallback(
    (app: VerifiedApp): ReadonlySet<string> | null => {
      if (app.kind !== "waba") return null;
      // Templates & Broadcasts are Official API only; hide when unconfigured, loading, or Linked.
      const provider = whatsappUnread.get(app.installId)?.provider ?? null;
      return provider === "official" ? null : new Set(["templates", "broadcasts"]);
    },
    [whatsappUnread],
  );
  const appMenu = {
    ...buildAppNav({
      apps: menuApps,
      onAppScreen,
      activeId,
      activeHref: href,
      last,
      hiddenSections: hiddenAppSections,
      locale,
      t,
      installHref: (installId) => {
        // CAD-1438: app menu entries emit only the canonical key route.
        // A receipt-only app (in the menu but not the list) or a shared
        // key cannot spell one — the entry falls back to the inert
        // current href rather than the retired installation-ID route.
        const href2 = resolveAppPath(installId);
        if (href2 === null) return href;
        // `installationAppHref` returns the encoded path; the route stores
        // the decoded key, and valid keys carry no encodable characters.
        const next: Route = { screen: "workspaceAppKey", appKey: decodeURIComponent(href2.slice("/apps/".length)) };
        if (installId === activeId) {
          return locationHref(goTo(loc, next), contextNavigationSearch(route, next, search), next);
        }
        const targetSectionQuery = menuApps.find((app) => app.installId === installId)?.navigation?.section_query ?? null;
        return locationHref(
          goTo(loc, next),
          stripAppRouteParams(navigationSearch(route, next, search, activeSectionQueries), targetSectionQuery),
          route,
        );
      },
    }),
    notice: installations.retrying
      ? { text: "The workspace is busy. Retrying the app list…", retrying: true, onRetry: installations.retry }
      : installations.error !== null
        ? { text: appLoadErrorCopy(installations.error, "Your apps didn't load."), retrying: false, onRetry: installations.retry }
        : null,
  };
  const accountFooter = (
    <VersionLine
      release={runningRelease(meta)}
      build={UI_BUILD}
      href={hrefFor({ screen: "settings", section: "update" })}
      updatePending={updateBanner !== null || pendingBuild !== null}
    />
  );

  const projectsLoaded = projectsState.status === "ok" || projectsState.status === "empty";
  const agentsLoaded = agentsState.status === "ok" || agentsState.status === "empty";
  const nonMasterAgents = (agents?.agents ?? []).filter((agent) => agent.alias !== "master");
  const workspaceEmpty =
    projectsLoaded &&
    projects.length === 0 &&
    agentsLoaded &&
    nonMasterAgents.length === 0 &&
    (agents?.profiles?.length ?? 0) === 0;

  return (
    <WriteGate.Provider value={meta === null
      ? metaUnavailable
        ? "The access check could not confirm this session — writes stay off until it answers."
        : "Checking write access…"
      : block}>
    <HireBlock.Provider value={meta === null
      ? metaUnavailable
        ? "The access check could not confirm this session — hiring stays off until it answers."
        : "Checking write access…"
      : hireBlock(meta)}>
    <MilestonesEnabled.Provider value={milestonesReady}>
    <div
      data-app-shell
      data-sidebar-collapsed={sidebarCollapsed || undefined}
      className={`app-shell-root grid bg-ink-900 ${
        fullHeight ? "app-workspace h-[100dvh] grid-rows-[minmax(0,1fr)] overflow-clip" : "min-h-screen"
      }`}
    >
      <Sidebar
        collapsed={sidebarCollapsed}
        onExpand={() => setSidebarCollapsed(false)}
        noWiki={!wikiAvailable(meta)}
        hiddenScreens={hiddenScreens}
        screen={screen === "workspaceApp" || screen === "workspaceAppKey" ? "apps" : screen}
        navHref={hrefFor}
        appMenu={appMenu}
        warmAppOnIntent={warmAppOnIntent}
        homeCount={homeCount}
        homeCountPartial={homeCountPartial}
        project={navProject}
        projectHref={projectHref}
        projects={projects}
        projectsError={projectsState.status === "failed" ? projectsState.error : null}
        signedIn={meta?.signed_in ?? null}
        accountOpen={accountOpen}
        trialBanner={trialStatus ? <TrialStatusCard status={trialStatus} surface="sidebar" /> : undefined}
        recovery={
          <div className="flex flex-wrap items-center gap-1">
            <button type="button" onClick={refresh} className="header-icon text-ink-400" aria-label={t("Refresh board")} title={t("Refresh board")}>
              <IconRefresh size={14} />
            </button>
            {pendingBuild !== null && pendingBuild !== dismissedBuild && (
              <BuildUpdateNotice onReload={reload} onDismiss={() => setDismissedBuild(pendingBuild)} />
            )}
          </div>
        }
        account={<AccountMenu
          onOpenChange={setAccountOpen}
          meta={meta}
          onChange={refresh}
          footer={accountFooter}
        />}
      />

      {/* Workspaces fill the dynamic viewport; their panes own scrolling.
          Other screens retain the natural document flow. */}
      <div data-canvas-main className={`min-w-0 flex flex-col ${fullHeight ? "h-full min-h-0" : ""}`}>
        <header data-home-header={screen === "home" || undefined} data-installed-app={onAppScreen || undefined} className="app-header sticky top-0 z-10 flex items-center gap-2 sm:gap-3 px-4 lg:pr-8 border-b border-ink-700 bg-ink-900/95 backdrop-blur">
          <button
            onClick={() => setMenuOpen((o) => !o)}
            className="header-menu header-icon -ml-1 shrink-0 gap-1 text-ink-200"
            aria-label={t("Open navigation")}
            aria-expanded={menuOpen}
            aria-controls="mobile-navigation"
          >
            <IconList size={16} />
          </button>
          <div className="desktop-collapse-control">
            <button ref={sidebarCollapseRef} type="button" className="header-icon text-ink-400" aria-label={t(sidebarCollapsed ? "Expand sidebar" : "Collapse sidebar")} aria-expanded={!sidebarCollapsed} aria-controls="desktop-sidebar" title={t(sidebarCollapsed ? "Expand sidebar" : "Collapse sidebar")} onClick={() => setSidebarCollapsed(!sidebarCollapsed)}>
              {sidebarCollapsed ? <IconSidebarExpand size={16} /> : <IconSidebarCollapse size={16} />}
            </button>
          </div>
          <nav className="header-breadcrumb min-w-0 flex-1" aria-label={t("Breadcrumb")}>
            {onAppScreen ? (
              <>
                <Link href={hrefFor({ screen: "apps", project: null, name: null })}>{t("Apps")}</Link>
                <span key="app-breadcrumb-target" ref={setAppBreadcrumbTarget} className="app-header-location-target" />
              </>
            ) : (
              <>
            {/* The organisation's display name, or the board's neutral
                label — never a hostname or project mistaken for an org. */}
            <span className="header-org hidden truncate font-medium text-ink-100 sm:inline" title={headerOrgName}>{headerOrgName}</span>
            <span key="org-sep" className="hidden sm:inline text-ink-600" aria-hidden="true">/</span>
            {route.screen === "projects" && route.slug ? (
              <>
                <Link href={hrefFor({ screen: "projects", slug: null, section: "overview" })} className="hidden sm:inline-flex">{t("Projects")}</Link>
                <span className="hidden sm:inline text-ink-600" aria-hidden="true">/</span>
                <span className="truncate text-ink-100" title={route.slug}>{route.slug}</span>
              </>
            ) : settingsCrumb ? (
              <>
                <Link href={hrefFor(settingsHomeRoute)} className="hidden sm:inline truncate text-ink-400">{t("Settings")}</Link>
                <span className="hidden sm:inline text-ink-600" aria-hidden="true">/</span>
                <span className="truncate text-ink-100">{t(settingsCrumb)}</span>
              </>
            ) : <span className="truncate text-ink-200 capitalize">{route.screen === "issue" ? route.id : t(SCREEN_LABEL[screen])}</span>}
              </>
            )}
          </nav>

          <HeaderSearch
            ref={headerSearch}
            noWiki={!wikiAvailable(meta)}
            wikiDiscovery={wikiDiscovery && route.screen === "wiki"}
            issueCatalog={resources.issues}
            navHref={hrefFor}
          />

          {humanThreadsAvailable(meta) && (
            <NotificationInbox
              authEpoch={authEpoch}
              localAssignmentTodos={privateAssistantView ? undefined : overviewState.data?.local_assignment_todos}
              assignmentStatus={overviewState.assignmentRead?.status}
              onOpenIssue={openHomeWork}
            />
          )}
          {trialStatus !== null && <MobileTrialPill status={trialStatus} />}
          <div className="app-header-utilities ml-auto flex items-center gap-1 shrink-0">
            <StatusChips
              variant="header"
              readOnly={boardReadOnly}
              health={health}
              hosted={meta?.hosted === true}
              onRefresh={refresh}
            >
              <SignIn meta={meta} onChange={refresh} access={viewer.access} recheckFinished={recheckFinished} onRetryWorkspace={reload} />
            </StatusChips>
            {meta?.signed_in !== true && <div className="header-local-preferences contents"><LocalLanguage /><ThemeToggle /></div>}
          </div>
          {onAppScreen && <div ref={setAppActionsTarget} className="app-header-actions-target" />}
        </header>

        {unreadProbesMounted && (
          <>
            <AssistantUnreadProbes apps={installed} boardVersion={meta?.version} />
            <WhatsAppUnreadProbes apps={installed} resolveHref={resolveAppPath} />
          </>
        )}

        {updateBanner && (
          <details className="update-notice border-b border-amber-500/30 bg-amber-500/5 px-4 lg:px-8 py-2 text-label text-ink-300">
            <summary className="cursor-pointer"><span className="font-medium text-ink-200">{t("Updating Cadence")}</span> · {updateBanner.count > 0 ? `Waiting for ${updateBanner.count} active turn${updateBanner.count === 1 ? "" : "s"}` : t("No active turns remaining")}<span className="text-ink-500 ml-3">{t("Details")}</span></summary>
            <p className="num text-micro text-ink-500 mt-2 break-all">{updateBanner.pending.from ?? "?"} → {updateBanner.pending.target} · {updateBanner.pending.phase} · {updateBanner.pending.by}</p>
          </details>
        )}

        {menuOpen && (
          <MobileNavigation onClose={closeMenu}>
            <NavList
              noWiki={!wikiAvailable(meta)}
              hiddenScreens={hiddenScreens}
              screen={screen === "workspaceApp" || screen === "workspaceAppKey" ? "apps" : screen}
              projectOpen={navProject !== null}
              navHref={hrefFor}
              appMenu={appMenu}
              warmAppOnIntent={warmAppOnIntent}
              homeCount={homeCount}
              homeCountPartial={homeCountPartial}
              label={t("Workspace")}
              onNavigate={closeMenu}
            />
            <ProjectList
              project={navProject}
              projectHref={projectHref}
              projects={projects}
              projectsError={projectsState.status === "failed" ? projectsState.error : null}
              onNavigate={closeMenu}
            />
            {/* Keep the manual refresh and build recovery in the navigation menu. */}
            <div className="slabel pt-2">{t("board")}</div>
            <div role="region" aria-label={t("Board")} className="flex flex-wrap items-center gap-1.5">
              <StatusChips
                variant="menu"
                readOnly={boardReadOnly}
                health={health}
                hosted={meta?.hosted === true}
                onRefresh={refresh}
              >
                <SignIn meta={meta} onChange={refresh} access={viewer.access} recheckFinished={recheckFinished} onRetryWorkspace={reload} />
                {pendingBuild !== null && pendingBuild !== dismissedBuild && (
                  <BuildUpdateNotice onReload={reload} onDismiss={() => setDismissedBuild(pendingBuild)} />
                )}
              </StatusChips>
            </div>
            {meta?.signed_in === true && <div className="mt-3 border-t border-ink-700 pt-2" onClick={(event) => { if ((event.target as Element).closest("a")) closeMenu(); }}>
              {trialStatus !== null && <TrialStatusCard status={trialStatus} surface="mobile_drawer" onNavigate={closeMenu} />}
              <AccountMenu
              meta={meta}
              onChange={refresh}
              footer={accountFooter}
            /></div>}
            {meta?.signed_in !== true && <div className="mt-3 flex flex-wrap items-center gap-1.5 border-t border-ink-700 pt-2">
              <LocalLanguage />
              <ThemeToggle />
            </div>}
          </MobileNavigation>
        )}

        <RouteErrorBoundary resetKey={href} onReload={reload}>
        <Suspense
          fallback={
            route.screen === "issue" ? (
              <IssuePageSkeleton
                id={route.id}
                project={route.project}
                card={(viewedProjectArchived ? (archivedIssuesState.data ?? issues) : issues).find((item) => item.id === route.id) ?? null}
                hosted={meta?.hosted === true}
                tab={route.tab}
              />
            ) : (
              <div className="px-4 lg:px-8 py-6">
                <ScreenLoading label={t(routeLoadingLabel(route.screen))} />
              </div>
            )
          }
        >
        {route.screen === "myWork" && (
          myWorkOn ? (
            <MyWork
              view={route.view ?? {}}
              onView={(view) => update((c) => ({ ...c, route: { screen: "myWork", view } }), { replace: true })}
              onOpen={openPersonal}
              onDetails={rememberPersonal}
            />
          ) : (
            <PageState title={t("My work is not available here")} actions={<Button href="/">{t("Home")}</Button>}>
              {t("This hosted workspace does not serve a personal work queue.")}
            </PageState>
          )
        )}

        {screen === "home" && (
          <Home
            readOnly={readOnly}
            canLocalDispatch={meta?.settings_sections?.includes("daemons") === true}
            onToast={(text) => say("ok", text)}
            privateChat={route.screen === "home" && route.privateChat === true}
            deepLinkActionId={route.screen === "home" ? route.actionId ?? null : null}
            onClearDeepLinkAction={clearDeepLinkAction}
            hosted={meta ? meta.hosted === true || meta.session?.origin === "public" : null}
            supportWorkspaceId={
              meta?.hosted === true &&
              typeof supportWorkspaceId === "string" &&
              /^[A-Za-z0-9_-]{1,128}$/.test(supportWorkspaceId)
                ? supportWorkspaceId
                : undefined
            }
            credentialRequestsEnabled={credentialRequestsOn}
            viewerSub={viewerSub}
            viewerIsMember={viewerIsMember}
            sessionId={meta?.session?.id ?? null}
            operator={meta?.operator === true}
            templateReviewEnabled={templateReviewEnabled}
            templateReviewCanApprove={templateReviewCanApprove}
            wikiEnabled={wikiAvailable(meta)}
            overview={overviewState}
            managedDelivery={managedDelivery}
            documentFollowUps={documentFollowUps}
            onOpenIssue={openHomeChatIssue}
            onOpenDecision={openDecision}
            decisions={decisionsOn}
            permissionsHref={hrefFor({ screen: "settings", section: "permissions" })}
            resolveAppPath={resolveAppPath}
            streamHealthy={streamHealthy}
            workspaceEmpty={workspaceEmpty}
            wabaHref={homeWabaHref}
            canUpgrade={canUpgradeBilling}
            trialStatus={trialStatus}
            setupNotice={
              <SetupNudge
                readOnly={meta ? boardReadOnly : null}
                hosted={meta ? meta.hosted === true || meta.session?.origin === "public" : null}
              />
            }
          />
        )}
        </Suspense>
        </RouteErrorBoundary>
        {(route.screen === "issue" || (route.screen === "projects" && route.slug)) && (
          <SectionTabs
            label={route.screen === "issue" ? route.project : route.slug!}
            tabs={[
              {
                label: "Overview",
                href: hrefFor({ screen: "projects", slug: route.screen === "issue" ? route.project : route.slug, section: "overview" }),
                on: route.screen === "projects" && route.section === "overview",
              },
              // CAD-2240: the project timeline is a hosted-board read.
              ...(meta?.hosted !== true ? [] : [{
                label: presetPresentation(
                  projects.find((p) => p.key === (route.screen === "issue" ? route.project : route.slug))?.preset,
                ).activityTabLabel,
                href: hrefFor({
                  screen: "projects",
                  slug: route.screen === "issue" ? route.project : route.slug,
                  section: "timeline",
                }),
                on: route.screen === "projects" && route.section === "timeline",
              }]),
              {
                label: "Work",
                href: hrefFor({
                  screen: "projects",
                  slug: route.screen === "issue" ? route.project : route.slug,
                  section: "issues",
                }),
                on: route.screen === "issue" || route.section === "issues",
              },
              {
                label: "Plan",
                href: hrefFor({
                  screen: "projects",
                  slug: route.screen === "issue" ? route.project : route.slug,
                  section: "plan",
                }),
                on: route.screen === "projects" && (route.section === "plan" || route.section === "milestones" || route.section === "epics"),
              },
              ...(!wikiAvailable(meta) && !workflowsOn ? [] : [{
                label: "Context",
                href: hrefFor({
                  screen: "projects",
                  slug: route.screen === "issue" ? route.project : route.slug,
                  section: wikiAvailable(meta) ? "context" : "workflows",
                }),
                on: route.screen === "projects" && (route.section === "context" || route.section === "workflows"),
              }]),
              ...(!documentsHosted || documentsProbeState?.data?.kind !== "available" ? [] : [{
                label: "Documents",
                href: hrefFor({
                  screen: "projects",
                  slug: route.screen === "issue" ? route.project : route.slug,
                  section: "documents",
                }),
                on: route.screen === "projects" && route.section === "documents",
              }]),
              ...(!(
                projects.find((p) => p.key === (route.screen === "issue" ? route.project : route.slug))?.financials_enabled ||
                (route.screen === "projects" && route.section === "financials")
              ) ? [] : [{
                label: "Financials",
                href: hrefFor({
                  screen: "projects",
                  slug: route.screen === "issue" ? route.project : route.slug,
                  section: "financials",
                }),
                on: route.screen === "projects" && route.section === "financials",
              }]),
              // CAD-1950: access is a property of the project, so its
              // control lives on the project page rather than in a list.
              {
                label: "Settings",
                href: hrefFor({
                  screen: "projects",
                  slug: route.screen === "issue" ? route.project : route.slug,
                  section: "settings",
                }),
                on: route.screen === "projects" && route.section === "settings",
              },
            ]}
          />
        )}
        {viewedProjectArchived && viewedProjectSlug && (
          <div
            role="status"
            className="flex flex-wrap items-center justify-between gap-2 border-b border-amber-500/30 bg-amber-500/10 px-4 lg:px-8 py-2 text-label text-ink-200"
          >
            <span>{t("This project is archived · Read-only")}</span>
            {!(route.screen === "projects" && route.section === "settings") && (
              <Link
                className="lnk"
                href={hrefFor({ screen: "projects", slug: viewedProjectSlug, section: "settings" })}
              >
                {t("Manage in settings")}
              </Link>
            )}
          </div>
        )}
        {!viewedProjectArchived && viewedProjectViewerReadOnly && viewedProjectSlug && (
          <div
            role="status"
            className="flex flex-wrap items-center justify-between gap-2 bg-ink-900/60 px-4 lg:px-8 py-2 text-label text-ink-300"
          >
            <span>{t("Viewer access · Read-only")}</span>
          </div>
        )}
        <RouteErrorBoundary resetKey={href} onReload={reload}>
        <Suspense
          fallback={
            route.screen === "issue" ? (
              <IssuePageSkeleton
                id={route.id}
                project={route.project}
                card={(viewedProjectArchived ? (archivedIssuesState.data ?? issues) : issues).find((item) => item.id === route.id) ?? null}
                hosted={meta?.hosted === true}
                tab={route.tab}
              />
            ) : (
              <div className="px-4 lg:px-8 py-6">
                <ScreenLoading label={t(routeLoadingLabel(route.screen))} />
              </div>
            )
          }
        >
        {route.screen === "projects" && route.section === "overview" && (
          <ProjectsOverview
            project={project}
            projects={projects}
            issues={viewedProjectArchived ? archivedIssuesState : issuesState}
            onOpenIssue={openIssue}
            onRetry={() => {
              if (!viewedProjectArchived) void resources.issues.refresh();
              else setLifecycleVersion((v) => v + 1);
            }}
            milestonesEnabled={milestonesOn}
            workflowsEnabled={workflowsOn}
            archivedTab={route.slug === null && route.archived === true}
            activeHref={hrefFor({ screen: "projects", slug: null, section: "overview" })}
            archivedHref={hrefFor({ screen: "projects", slug: null, section: "overview", archived: true })}
            archivedProjects={archivedProjectsState.projects}
            archivedLoading={archivedProjectsState.loading}
            archivedError={archivedProjectsState.error}
            archivedSupported={archivedProjectsState.supported}
            onRetryArchived={() => setLifecycleVersion((v) => v + 1)}
            canCreateProject={access.operator === true && !readOnly}
            hosted={meta?.hosted === true}
            projectPolicy={route.slug ? viewedProjectPolicy : null}
            onProjectCreated={(created) => {
              say("ok", `${t("Created project")} ${created.project.name || created.project.key}`);
            }}
          />
        )}
        {route.screen === "projects" && route.slug && route.section === "timeline" && hosted !== undefined && (
          <Timeline
            key={route.slug}
            project={route.slug}
            hosted={hosted}
            onOpenIssue={openIssue}
            browseHref={hrefFor({ screen: "projects", slug: route.slug, section: "issues" })}
          />
        )}
        {route.screen === "projects" && route.slug && route.section === "documents" && (
          <DocumentsScreen
            project={route.slug}
            hosted={documentsHosted}
            viewer={documentsViewer({ sub: viewerSub, operator: access.operator, readOnly: readOnly || projectReadOnly })}
            archived={route.archived === true}
            stage={route.stage}
            hrefFor={hrefFor}
            onOpenIssue={openIssue}
          />
        )}
        {route.screen === "projects" && route.slug && route.section === "financials" && (() => {
          const viewedProject =
            projects.find((item) => item.key === route.slug) ??
            archivedProjectsState.projects?.find((item) => item.key === route.slug) ??
            null;
          return (
            <div className="px-4 lg:px-8 py-6 max-w-6xl">
              <ProjectFinancials
                project={route.slug}
                projectTitle={viewedProject?.name || route.slug}
                clientName={viewedProject?.client || undefined}
                readOnly={readOnly || projectReadOnly}
                onToast={(msg) => say("ok", msg)}
              />
            </div>
          );
        })()}
        {route.screen === "projects" && route.slug && route.section === "settings" && (
          <ProjectSettings
            project={route.slug}
            projectInfo={
              projects.find((item) => item.key === route.slug) ??
              archivedProjectsState.projects?.find((item) => item.key === route.slug) ??
              null
            }
            block={policyBlock(meta)}
            sessionBlock={block}
            archived={viewedProjectArchived}
            hosted={meta ? meta.hosted === true || meta.session?.origin === "public" : null}
            tab={route.settingsTab ?? "general"}
            onSelectTab={(nextTab) =>
              goRoute({
                screen: "projects",
                slug: route.slug,
                section: "settings",
                ...(nextTab !== "general" ? { settingsTab: nextTab } : {}),
              })
            }
            openIssuesCount={
              issues.filter(
                (card) =>
                  card.project === route.slug &&
                  card.status !== "done" &&
                  card.status !== "dropped" &&
                  !card.container,
              ).length
            }
            onLifecycleChange={handleLifecycleChange}
            onToast={(text) => say("ok", text)}
          />
        )}
        {route.screen === "issue" && (
          <IssuePage
            project={route.project}
            id={route.id}
            tab={route.tab}
            approvalId={route.approvalId ?? null}
            tabHref={(tab) => locationHref({ ...loc, route: { ...route, tab } }, search)}
            issues={viewedProjectArchived ? (archivedIssuesState.data ?? issues) : issues}
            agents={agents ?? null}
            readOnly={projectReadOnly}
            writeBlock={projectWriteBlock}
            kickoffBlock={projectWriteBlock ?? operatorKickoffBlock(meta)}
            hosted={meta?.hosted === true}
            viewerSub={viewerSub}
            canLocalDispatch={meta?.settings_sections?.includes("daemons") === true}
            daemonsHref={meta?.settings_sections?.includes("daemons") ? hrefFor({ screen: "settings", section: "daemons" }) : undefined}
            managedFiles={managedFiles}
            projectRepos={projects.find((p) => p.key === route.project)?.repos ?? null}
            stagedActions={decisions.rows}
            onWrite={applyWrite}
            onError={writeError}
            onOpen={(issueId) => {
              const card = issues.find((i) => i.id === issueId);
              const nextProject = card?.project ?? route.project;
              update((c) => ({
                ...c,
                openId: null,
                project: nextProject,
                route: { screen: "issue", project: nextProject, id: issueId, tab: "overview" },
              }));
            }}
            planHref={hrefFor({ screen: "home" })}
            onToast={(text) => say("ok", text)}
          />
        )}
        {route.screen === "projects" && route.section === "issues" && (
          <Board
            issues={viewedProjectArchived ? archivedIssuesState : issuesState}
            workspaceIssueCatalog={boardProject !== null && !viewedProjectArchived ? resources.issues : undefined}
            onRetry={() => {
              if (!viewedProjectArchived) void issueList.refresh();
              else setLifecycleVersion((v) => v + 1);
            }}
            projects={projects}
            agents={agents}
            health={health}
            project={project}
            view={view}
            onView={setView}
            query={query}
            readOnly={projectReadOnly || meta === null}
            sessionId={meta === null ? undefined : meta.session?.id ?? null}
            hosted={meta?.hosted === true}
            actor={actor}
            onQuery={setQuery}
            filters={filters}
            onFilters={setFilters}
            onOpen={openIssue}
            onMove={moveIssue}
            onCreated={applyWrite}
            onError={writeError}
            onAgents={() => goRoute({ screen: "agents", alias: null })}
          />
        )}
        {route.screen === "projects" && route.slug && route.section === "plan" && (
          <Plan
            project={route.slug}
            issues={viewedProjectArchived ? archivedIssuesState : issuesState}
            viewer={{ ...viewer, readOnly: projectReadOnly }}
            milestonesEnabled={milestonesOn}
            onOpenIssue={openIssue}
            onRetry={() => {
              if (!viewedProjectArchived) void resources.issues.refresh();
              else setLifecycleVersion((v) => v + 1);
            }}
          />
        )}
        {route.screen === "projects" && route.slug && route.section === "epics" && (
          <Epics
            project={route.slug}
            issues={viewedProjectArchived ? archivedIssuesState : issuesState}
            viewer={{ ...viewer, readOnly: projectReadOnly }}
            onOpenIssue={openIssue}
            onRetry={() => {
              if (!viewedProjectArchived) void resources.issues.refresh();
              else setLifecycleVersion((v) => v + 1);
            }}
          />
        )}
        {route.screen === "projects" && route.slug && route.section === "milestones" && (
          milestonesOn ? (
            <Milestones
              project={route.slug}
              issues={viewedProjectArchived ? archivedIssuesState : issuesState}
              onOpenIssue={openIssue}
            />
          ) : (
            <PageState title={t("Milestones are not available here")} actions={<Button href={hrefFor({ screen: "projects", slug: route.slug, section: "overview" })}>{t("Project overview")}</Button>}>
              {t("This hosted workspace does not serve project milestones.")}
            </PageState>
          )
        )}
        {route.screen === "projects" && route.slug && route.section === "workflows" && (
          workflowsOn ? (
            <Context
              noWiki={!wikiAvailable(meta)}
              hosted={hosted}
              viewerSub={viewerSub}
              readOnly={projectReadOnly}
              readOnlyReason={projectWriteBlock}
              actor={actor}
              onToast={say}
              navHref={hrefFor}
              project={route.slug}
              workflowsEnabled={workflowsOn}
              initialSubtab="workflows"
              workflowsProps={{
                viewer: { ...viewer, readOnly: projectReadOnly },
                onOpenIssue: openIssue,
                onHome: () => goRoute({ screen: "home" }),
              }}
            />
          ) : (
            <PageState title={t("Workflows live in Apps")} actions={<Button href="/apps">{t("Apps")}</Button>}>
              {t("Hosted workspaces run workflows through installed apps.")}
            </PageState>
          )
        )}
        {route.screen === "projects" && route.section === "context" && (
          <Context
            noWiki={!wikiAvailable(meta)}
            hosted={hosted}
            viewerSub={viewerSub}
            readOnly={projectReadOnly}
            readOnlyReason={projectWriteBlock}
            actor={actor}
            onToast={say}
            navHref={hrefFor}
            project={project}
            workflowsEnabled={workflowsOn}
            initialSubtab="knowledge"
            workflowsProps={{
              viewer: { ...viewer, readOnly: projectReadOnly },
              onOpenIssue: openIssue,
              onHome: () => goRoute({ screen: "home" }),
            }}
          />
        )}
        {route.screen === "apps" && !route.project && (
          <Apps key={`${viewer.operator}:${viewer.readOnly}`} viewer={viewer} installationsList={installations.list} hosted={hostedBoard} hostedRemovalEnabled={hostedRemovalEnabled} warmAppOnIntent={warmAppOnIntent} />
        )}
        {route.screen === "appsExplore" && (
          <Explorer viewer={viewer} />
        )}
        {route.screen === "appsCatalog" && (
          <CatalogDetail key={route.id} id={route.id} viewer={viewer} />
        )}
        {route.screen === "appsManage" && (
          <ManageApp key={route.installId} installId={route.installId} viewer={viewer} automaticUpdatesEnabled={automaticUpdatesOn} appAgentSession={appAgentSession} hosted={hostedBoard} hostedRemovalEnabled={hostedRemovalEnabled} />
        )}
        {(route.screen === "workspaceApp" || route.screen === "workspaceAppKey") && (
          <WorkspaceAppEntry
            route={route}
            search={search}
            installations={installations}
            viewer={viewer}
            // CAD-1537: a member resolves only the canonical app-key route;
            // the retired id route stays unavailable to it.
            listReader={listReader && !(memberHome && route.screen === "workspaceApp")}
            recheckFinished={recheckFinished}
            onRetryWorkspace={reload}
            onInstallation={reportInstallation}
            header={{ breadcrumbs: appBreadcrumbTarget, actions: appActionsTarget }}
            onBack={() => goRoute({ screen: "apps", project: null, name: null })}
            automaticUpdatesEnabled={automaticUpdatesOn}
            screenLaunchScope={screenLaunchScope}
          />
        )}
        {route.screen === "apps" && route.project && route.name && (
          <AppDetail
            project={route.project}
            name={route.name}
            viewer={viewer}
            onOpenIssue={openIssue}
            onHome={() => goRoute({ screen: "home" })}
          />
        )}
        {route.screen === "agents" && (
          <Agents
            key={meta.session?.id ?? ""}
            operator={access.operator}
            onRetryAccess={retryAccess}
            hostedBoard={meta.hosted === true}
            viewerSub={meta.signed_in && viewerSub && !viewerSub.startsWith("operator-token:") ? viewerSub : null}
            sessionId={meta.session?.id ?? null}
            state={agentsState}
            issues={issuesState}
            open={route.alias}
            openProfileId={route.profileId}
            tab={route.tab ?? "overview"}
            routineAgent={route.routineAgent}
            recruit={route.recruit === true}
            recruitRole={route.recruitRole}
            ask={route.ask === true}
            onAsk={() =>
              update((c) => ({ ...c, route: { screen: "agents", alias: null, ask: true } }))
            }
            onOpenAgent={openAgent}
            onToast={say}
            onTab={(tab) =>
              update((c) => ({
                ...c,
                route: { ...route, tab: tab === "overview" ? undefined : tab },
              }))
            }
            onRecruit={(on) =>
              update((c) => ({ ...c, route: { screen: "agents", alias: null, ...(on ? { recruit: true } : {}) } }))
            }
            onOpenIssue={openIssue}
            onRetry={() => void resources.agents.refresh()}
          />
        )}
        {route.screen === "wiki" && (
          !wikiAvailable(meta) ? (
            <PageState
              title={t("The wiki isn’t available on this board.")}
              actions={<Link href={hrefFor({ screen: "home" })}>{t("Back to Home")}</Link>}
            >
              {t("This board carries the tracker, apps and the assistant.")}
            </PageState>
          ) : (
            <Wiki
              hosted={hosted}
              viewerSub={viewerSub}
              operator={meta?.operator ?? null}
              route={route}
              navHref={hrefFor}
              readOnly={readOnly || meta === null}
              readOnlyReason={block}
              actor={actor}
              managedFiles={managedFiles}
              wikiDiscovery={wikiDiscovery}
              onWikiSearch={(trigger) => headerSearch.current?.openWiki(trigger)}
              agentEmail={wikiAgentEmail}
              onManagedChange={() => void resources.overview.refresh()}
              onToast={say}
            />
          )
        )}
        {route.screen === "threads" && (
          workConversationsOn || humanThreadsOn ? (
            <ThreadsPage
              key={meta.session?.id ?? ""}
              operator={meta.operator === true}
              onOpenWorkItem={openThreadsWork}
              workConversationsEnabled={workConversationsOn}
              humanThreadsEnabled={humanThreadsOn}
            />
          ) : (
            <PageState title={t("Channels are not available here")} actions={<Button href="/">{t("Home")}</Button>}>
              {t("This hosted workspace does not serve agent or human channels.")}
            </PageState>
          )
        )}
        {route.screen === "credentialEntry" && (
          <CredentialEntry key={route.requestId} requestId={route.requestId} />
        )}
        {route.screen === "credentialAuthorize" && (
          <CredentialAuthorize key={route.requestId} requestId={route.requestId} />
        )}
        {screen === "outbox" && <Outbox operator={meta?.operator === true} onOpenIssue={openIssue} />}
        {route.screen === "activity" && (
          <JobHistory
            stateFilter={route.state ?? "all"}
            onStateFilter={(next) =>
              update(
                (c) => ({
                  ...c,
                  route: { screen: "activity", ...(next !== "all" ? { state: next } : {}) },
                }),
                { replace: true },
              )
            }
            readOnly={readOnly}
            homeHref={hrefFor({ screen: "home" })}
            onOpenIssue={openIssue}
            onAskFeedItem={
              !readOnly
                ? (item) => {
                    goRoute({ screen: "home" });
                    say("ok", t("Open Home to follow up on {alias}").replace("{alias}", item.alias));
                  }
                : undefined
            }
          />
        )}
        {/* CAD-2286: hosted only. A native board, or a hosted one whose probe is
            not available, gets the screen's unavailable state, never a blank body. */}
        {route.screen === "documents" && !managedFiles && (
          <DocumentsScreen
            hosted={documentsHosted}
            viewer={documentsViewer({ sub: viewerSub, operator: access.operator, readOnly })}
            archived={route.archived}
            stage={route.stage}
            hrefFor={hrefFor}
            onOpenIssue={openIssue}
          />
        )}
        {screen === "setup" && (
          <Setup settingsHref={hrefFor({ screen: "settings", section: "models" })} readOnly={meta ? boardReadOnly : null} />
        )}
        {route.screen === "settings" && (
          <SettingsLayout
            groups={settingsNavGroups({ ...meta, hosted: hostedBoard }).map((group) => ({
              label: group.label,
              items: group.items.map((item) => ({
                label: item.label,
                icon: item.icon,
                href: hrefFor({ screen: "settings", section: item.section }),
                on: route.section === item.section,
              })),
            }))}
          >
            <RouteErrorBoundary resetKey={href} onReload={reload}>
            <Suspense fallback={<div className="px-4 lg:px-8 py-6"><ScreenLoading label={t("Loading settings…")} /></div>}>
            {/* Mount nothing that's about to redirect: its failed read would flash first. */}
            {!settingsTarget && !(route.section === "models" && meta === null) && (<>
            {route.section === "memory" && (
              <Memory project={project} projects={projects} projectHref={filterHref} onError={writeError} />
            )}
            {route.section === "models" && <ModelDefaults />}
            {/* CAD-2115: Members is hosted-only. The board names it in
                `settings_sections` when it serves the page, and a native board
                never does — so a direct link here mounts nothing, and
                `settingsRedirect` has already moved the URL off. */}
            {route.section === "members" && meta?.settings_sections?.includes("members") && (
              <Members
                viewer={viewer}
                projects={projects
                  .filter((p) => !p.archived)
                  .map((p) => ({ key: p.key, name: p.name?.trim() || p.key }))}
              />
            )}
            {/* CAD-2286: hosted only, offered while the board names `documents`
                in `settings_sections`. The page reads the shared probe and
                says when the lifecycle is unavailable or unsupported. */}
            {route.section === "documents" && meta?.settings_sections?.includes("documents") && (
              <DocumentTypes hosted={documentsHosted} viewer={viewer} viewerSub={viewerSub} />
            )}
            {route.section === "connections" && (route.page?.kind === "email" ? (
              <EmailSending viewer={viewer} fixedUnsubscribeAddress={Boolean(meta?.settings_sections)} focusSenders={route.page.focusSenders} />
            ) : route.page?.kind === "emailAccount" ? (
              <EmailAccount key={route.page.id} id={route.page.id} viewer={viewer} hostedBoard={Boolean(meta?.settings_sections)} />
            ) : (
              <Connections viewer={viewer} page={route.page} hostedBoard={Boolean(meta?.settings_sections)} emailAvailable={emailAvailable} />
            ))}
            {route.section === "templates" && (
              <Templates viewer={{ operator: viewer.operator, hosted: false }} />
            )}
            {route.section === "preferences" && <Preferences organizationDefault={!meta?.settings_sections} />}
            {(() => {
              const isPersonalOwner = isPersonalOwnerSession(viewer, readOnly, viewerSub);
              return (
                <>
                  {route.section === "security" && meta?.settings_sections?.includes("security") && (
                    <Security onSessionInvalidated={refresh} isOwner={isPersonalOwner} />
                  )}
                  {route.section === "support" && hostedBoard && meta.signed_in === true && meta.settings_sections?.includes("support") && (
                    <TechnicalSupport search={search} />
                  )}
                  {route.section === "general" && (
                    <General
                      documentPolicy={
                        managedFiles && isPersonalOwner
                          ? { hosted: documentsHosted, viewer, viewerSub }
                          : undefined
                      }
                    />
                  )}
                </>
              );
            })()}
            {route.section === "account" && <PlatformAccount key={personalIdentity} hosted={hostedBoard} />}
            {route.section === "daemons" && meta?.settings_sections?.includes("daemons") && (
              <Daemons onOpenIssue={openIssue} />
            )}
            {route.section === "update" && (meta?.settings_sections
              ? <HostedStatus meta={meta} canReadConnections={viewer.operator === true} partialUpdates={partialUpdates} />
              : <Update viewer={viewer} health={health} />)}
            {route.section === "custody" && <AdvancedCustody viewer={viewer} />}
            {route.section === "permissions" && <MasterPermissions viewer={{ ...viewer, boardReadOnly, signedIn: meta?.signed_in === true, sessionId: meta?.session?.id ?? null }} />}
            </>)}
            </Suspense>
            </RouteErrorBoundary>
          </SettingsLayout>
        )}
        </Suspense>
        </RouteErrorBoundary>
        {screen === "notFound" && (
          <main className="px-4 lg:px-8 pt-10 pb-9">
            <h1 className="text-section font-semibold text-ink-100">{t("Nothing lives here")}</h1>
            <p className="text-body text-ink-400 mt-2">
              <span className="num break-all">{route.screen === "notFound" ? route.path : ""}</span> {t("is not a page of this board.")}{" "}
              <Link href={hrefFor({ screen: "home" })} className="lnk">
                {t("Go home")}
              </Link>
            </p>
          </main>
        )}
      </div>

      {openId && route.screen !== "issue" && (
        <RouteErrorBoundary resetKey={`${href}:${openId}`} onReload={reload}>
        <Suspense fallback={null}>
        <WorkItemDetail
          key={`${openId}:${decision?.need.key ?? ""}`}
          id={openId}
          origin={effectiveOrigin}
          managedFiles={managedFiles}
          detail={detailState?.data?.id === openId ? detailState.data : null}
          readState={detailState}
          onRetry={() => {
            void resources.issue(openId).refresh();
            if (screen === "myWork") void resources.myWorkIssue(openId).refresh();
          }}
          readOnly={readOnly}
          onOpen={openIssue}
          card={screen === "myWork" ? personalState?.data?.issues.find((row) => row.id === openId) ?? null : null}
          home={decision && homeNeedIssueId(decision.need) === openId ? {
            open: decision,
            onDone: finishDecision,
            onAsk: (_need, lead) => decision.ask(lead),
          } : undefined}
          myWork={screen === "myWork" ? {
            owner: membershipState?.data?.owner ?? "",
            assignment: membershipState?.data?.id === openId ? membershipState.data.assignment : null,
            membership: !membershipState?.data || membershipState.data.id !== openId || membershipState.inFlight ||
              membershipState.status === "stale" || membershipState.status === "failed"
              ? "checking"
              : membershipState.data.assigned ? "assigned" : "unassigned",
            identityKey: personalIdentity,
            drafts: personalDrafts,
            draftKey: `${personalIdentity}:${openId}`,
            onWrite: (resp, verb) => {
              if (privateReadsAllowed() && privateSessionGeneration() === personalGeneration) applyWrite(resp, verb);
            },
            onError: (error, verb) => {
              if (privateReadsAllowed() && privateSessionGeneration() === personalGeneration) {
                writeError(error, verb);
                if (error instanceof ApiError && (error.status === 401 || error.status === 403)) void recheck();
              }
            },
            writeBlock: block,
            onDraftChange: () => {
              if (privateSessionGeneration() === personalGeneration) notifyPersonalDrafts((version) => version + 1);
            },
          } : undefined}
          {...(() => {
            const fromDetail = detailState?.data?.id === openId ? detailState.data.project : null;
            const fromCard = personalState?.data?.issues.find((row) => row.id === openId)?.project
              ?? issues.find((i) => i.id === openId)?.project ?? null;
            const key = fromDetail ?? fromCard ?? (project !== "all" ? project : null);
            return {
              href: key ? issuePath(key, openId) : null,
              projectRepos: key ? projects.find((p) => p.key === key)?.repos ?? null : null,
            };
          })()}
          hosted={meta?.hosted === true}
          stagedActions={decisions.rows}
          onClose={closeWorkItem}
        />
        </Suspense>
        </RouteErrorBoundary>
      )}

      <Toast msg={toast} />
      <RouteErrorBoundary resetKey={href} onReload={reload}>
        <Suspense fallback={null}>
          <CanvasDrawer hosted={hostedBoard} templateReviewEnabled={templateReviewEnabled} milestonesEnabled={milestonesReady}
            wikiEnabled={wikiAvailable(meta)}
            hidden={wikiHidesChatCanvas(route, wikiAgentEmail)} />
        </Suspense>
      </RouteErrorBoundary>
    </div>
    </MilestonesEnabled.Provider>
    </HireBlock.Provider>
    </WriteGate.Provider>
  );
}

function WorkspaceAppEntry({
  route,
  search,
  installations,
  viewer,
  listReader,
  recheckFinished,
  onRetryWorkspace,
  onInstallation,
  header,
  onBack,
  automaticUpdatesEnabled,
  screenLaunchScope,
}: {
  route: Extract<Route, { screen: "workspaceApp" | "workspaceAppKey" }>;
  /** The current query — the `install` pin is read from it. */
  search: string;
  installations: InstallationsState;
  viewer: Viewer;
  /** CAD-1537: this viewer may resolve an installed app (the operator, a
   *  signed-in `--read-only` board viewer, or a member via app-home). */
  listReader: boolean;
  recheckFinished: boolean;
  onRetryWorkspace: () => void;
  onInstallation: (installation: ActiveInstallation | null) => void;
  header: AppShellHeaderTargets;
  onBack: () => void;
  automaticUpdatesEnabled: boolean;
  screenLaunchScope: boolean;
}) {
  const { t } = useLocale();
  if (viewer.operator === null) {
    return (
      <main className="px-4 lg:px-8 pt-10 pb-9">
        {wakingBanner(viewer) ? (
          <Notice state="access-unavailable">
            <span role="status">{t("Workspace waking or unreachable.")} {recheckFinished ? t("Retry when ready.") : t("Checking again for up to 60 seconds…")}</span>
            {recheckFinished && <button type="button" className="lnk ml-2" onClick={onRetryWorkspace}>{t("Retry workspace")}</button>}
          </Notice>
        ) : <ScreenLoading label={t("Checking access…")} />}
      </main>
    );
  }
  if (!listReader) {
    return (
      <main className="px-4 lg:px-8 pt-10 pb-9">
        <h1 className="text-section font-semibold text-ink-100">{t(route.screen === "workspaceApp" ? "App link unavailable" : "App unavailable")}</h1>
        <p className="text-body text-ink-400 mt-2">{t("Sign in as the operator to resolve an installed app.")}</p>
        <Link href="/apps" className="lnk">{t("All apps")}</Link>
      </main>
    );
  }
  if (installations.error !== null) {
    return (
      <main className="px-4 lg:px-8 pt-10 pb-9">
        <h1 className="text-section font-semibold text-ink-100">{t("Couldn’t load installed apps")}</h1>
        <p className="text-body text-ink-400 mt-2" role="alert">
          {t(appLoadErrorCopy(installations.error, "The installed-app list is unavailable."))}
        </p>
        <button type="button" className="lnk mt-3" onClick={installations.retry}>{t("Retry")}</button>
      </main>
    );
  }
  if (installations.list === null) {
    return (
      <main className="px-4 lg:px-8 pt-10 pb-9">
        <ScreenLoading label={t("Loading installed apps…")} />
      </main>
    );
  }

  const legacyId = route.screen === "workspaceApp" ? route.installId : null;
  const canonicalPath = legacyId === null ? null : installationAppHref(installations.list, legacyId);
  if (legacyId !== null && canonicalPath === null) {
    const known = installations.list.some((installation) => installation.install_id === legacyId);
    return (
      <main className="px-4 lg:px-8 pt-10 pb-9">
        <h1 className="text-section font-semibold text-ink-100">{t("App link retired")}</h1>
        <p className="text-body text-ink-400 mt-2">
          {known
            ? t("This installation’s old link cannot name it anymore — open it from your apps.")
            : t("This link does not name an installed app anymore — it may have been removed.")}
        </p>
        <Link href="/apps" className="lnk">{t("All apps")}</Link>
      </main>
    );
  }
  const matches = installations.list.filter(
    (installation) => installation.removed == null && (route.screen === "workspaceAppKey"
      ? installation.name === route.appKey
      : installation.install_id === route.installId),
  );
  const appKey = route.screen === "workspaceAppKey" ? route.appKey : matches[0].name;
  if (matches.length === 0) {
    return (
      <main className="px-4 lg:px-8 pt-10 pb-9">
        <h1 className="text-section font-semibold text-ink-100">{t("App not installed")}</h1>
        <p className="text-body text-ink-400 mt-2">{t("No active installation with app key “{appKey}” was found.").replace("{appKey}", () => appKey)}</p>
        <Link href="/apps" className="lnk">{t("All apps")}</Link>
      </main>
    );
  }
  if (matches.length > 1) {
    // CAD-1438: an ambiguous key cannot spell a canonical URL and the
    // retired ID route must not resolve it either — say so, with the
    // installations named for the operator, but no dead-end links.
    return (
      <main className="px-4 lg:px-8 pt-10 pb-9">
        <h1 className="text-section font-semibold text-ink-100">{t("App key is ambiguous")}</h1>
        <p className="text-body text-ink-400 mt-2">
          {t("More than one active installation uses app key “{appKey}”, so this route cannot pick one. Remove or rename the duplicates and the link works again.").replace("{appKey}", () => appKey)}
        </p>
        <ul className="mt-4 space-y-1 text-body text-ink-400">
          {matches.map((installation) => (
            <li key={installation.install_id}>
              {installation.title || installation.name} · {installation.project_link || "workspace"}
            </li>
          ))}
        </ul>
        <p className="mt-3"><Link href="/apps" className="lnk">{t("All apps")}</Link></p>
      </main>
    );
  }

  const installation = matches[0];
  // A pin only refuses a different installation; it never selects one or
  // grants access. Check it before either redirecting or mounting the app.
  const pinnedInstall = new URLSearchParams(search).get("install");
  if (pinnedInstall !== null && pinnedInstall !== installation.install_id) {
    return (
      <main className="px-4 lg:px-8 pt-10 pb-9">
        <h1 className="text-section font-semibold text-ink-100">{t("App link retired")}</h1>
        <p className="text-body text-ink-400 mt-2">
          {t("This link was made for a different installation of “{appKey}” — its context cannot be carried to the current one.").replace("{appKey}", () => appKey)}
        </p>
        <Link href="/apps" className="lnk">{t("All apps")}</Link>
      </main>
    );
  }
  if (legacyId !== null && canonicalPath !== null) {
    // Keep the original query bytes; add only the missing immutable pin.
    const pinnedSearch = pinnedInstall === null
      ? `${search}${search ? "&" : "?"}install=${encodeURIComponent(legacyId)}`
      : search;
    return <LegacyAppRedirect href={canonicalPath + pinnedSearch + location.hash} />;
  }
  const launchTag = screenLaunchScope && !search ? primaryScreenLaunch(installation) : null;
  const screenLaunch = launchTag ? { tag: launchTag, appName: installation.name } : undefined;
  return (
    <RouteErrorBoundary resetKey={`${installation.install_id}:${appKey}:${search}`} onReload={reloadWithDraft}>
    <ScreenLaunchRoute
      installId={installation.install_id}
      hint={screenLaunch}
      viewer={viewer}
      fallback={<div className="px-4 lg:px-8 py-6"><ScreenLoading label={t("Loading apps…")} /></div>}
    >
    {(takeRouteScreenLaunch) => (
    <AppShell
      key={installation.install_id}
      installId={installation.install_id}
      initialTitle={installation.title || installation.name}
      screenLaunch={screenLaunch}
      takeRouteScreenLaunch={takeRouteScreenLaunch}
      viewer={viewer}
      onInstallation={onInstallation}
      header={header}
    >
      {(onMediaAttach, contextId, screen) => (
        <WorkspaceApp
          installId={installation.install_id}
          appKey={appKey}
          viewer={viewer}
          onBack={onBack}
          contextId={contextId}
          onMediaAttach={onMediaAttach}
          onScreenDrawer={screen.onScreenDrawer}
          onRoute={screen.onRoute}
          presentation={screen.presentation}
          onScreenClosed={screen.onScreenClosed}
          drawerTarget={screen.drawerTarget}
          restoreDrawer={screen.restoreDrawer}
          onRestoreDrawerConsumed={screen.onRestoreDrawerConsumed}
          automaticUpdatesEnabled={automaticUpdatesEnabled}
          initialScope={screen.initialScope}
          onScreenState={screen.onScreenState}
          suppressLoadingOverlay={screen.suppressLoadingOverlay}
        />
      )}
    </AppShell>
    )}
    </ScreenLaunchRoute>
    </RouteErrorBoundary>
  );
}

/** Compatibility changes the URL only; all entry guards live above it. */
function LegacyAppRedirect({ href }: { href: string }) {
  const { t } = useLocale();
  useEffect(() => {
    navigate(href, { replace: true });
  }, [href]);
  return (
    <main className="px-4 lg:px-8 pt-10 pb-9">
      <p className="text-body text-ink-400" role="status">{t("Opening the app…")}</p>
    </main>
  );
}
