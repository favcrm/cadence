import { lazyRoute } from "../lib/chunkRecovery";
import { isSocialContent } from "../features/workspace-apps/socialContentSupport";
import type { Installation } from "../features/workspace-apps/workspaceApps";
import { contextNavigationSearch } from "../features/projects/contextRoute";
import { composerField, sessionStore, stashDraft } from "../lib/draft";
import type { MyWorkList } from "../lib/resources";
import {
  appNavigationSearch,
  locationHref,
  readLocation,
  type AppLocation,
  type Route,
  type Screen,
  type SectionQueryInput,
} from "../lib/router";
import type { IssueCard } from "../lib/types";
import { browserStoredProjectView } from "../lib/urlState";
import { navigate } from "../lib/useLocation";

export { lazyRoute };

export const Home = lazyRoute(() => import("../features/home/Home"));
export const MyWork = lazyRoute(() => import("../features/home/MyWork"));
export const Agents = lazyRoute(() => import("../features/agents/Agents"));
export const Apps = lazyRoute(() => import("../features/apps/Apps"));
export const AppDetail = lazyRoute(() => import("../features/apps/AppDetail"));
export const Explorer = lazyRoute(() => import("../features/explorer/Explorer"));
export const CatalogDetail = lazyRoute(() => import("../features/explorer/CatalogDetail"));
export const ManageApp = lazyRoute(() => import("../features/explorer/ManageApp"));
const loadAppShell = () => import("../features/app-shell/AppShell");
export const AppShell = lazyRoute(loadAppShell);
export const warmAppShell = () => { void loadAppShell().catch(() => {}); };

/** Only an ordinary primary route can take the combined scope/mount response. */
export function primaryScreenLaunch(installation: Installation): string | null {
  if (
    isSocialContent(installation) ||
    (installation.name === "waba" && installation.navigation?.default_section === "connection")
  ) return null;
  return installation.screen_launch_tag ?? null;
}

export const WorkspaceApp = lazyRoute(() => import("../features/workspace-apps/WorkspaceApp"));
export const Board = lazyRoute(() => import("../features/projects/Board"));
export const WorkItemDetail = lazyRoute(() => import("../features/work-items/WorkItemDetail"));
export const ProjectSettings = lazyRoute(() => import("../features/projects/ProjectSettings"));
export const ProjectFinancials = lazyRoute(() => import("../features/projects/ProjectFinancials"));
export const ProjectsOverview = lazyRoute(() => import("../features/projects/ProjectsOverview"));
const loadIssuePage = () => import("../features/issues/IssuePage");
export const IssuePage = lazyRoute(loadIssuePage);
export const warmIssuePage = () => { void loadIssuePage().catch(() => {}); };
export const Epics = lazyRoute(() => import("../features/projects/Epics"));
export const Milestones = lazyRoute(() => import("../features/projects/Milestones"));
export const Plan = lazyRoute(() => import("../features/projects/Plan"));
export const Timeline = lazyRoute(() => import("../features/projects/Timeline"));
export const MasterPermissions = lazyRoute(() => import("../features/settings/MasterPermissions"));
export const CanvasDrawer = lazyRoute(() => import("../features/canvas/CanvasDrawer"));
export const Memory = lazyRoute(() => import("../features/settings/Memory"));
export const Members = lazyRoute(() => import("../features/settings/Members"));
export const DocumentTypes = lazyRoute(() => import("../features/settings/DocumentTypes"));
export const DocumentsScreen = lazyRoute(() => import("../features/documents/DocumentsScreen"));
export const ModelDefaults = lazyRoute(() => import("../features/settings/ModelDefaults"));
export const PlatformAccount = lazyRoute(() => import("../features/settings/PlatformAccount"));
export const Connections = lazyRoute(() => import("../features/settings/Connections"));
export const CredentialEntry = lazyRoute(() => import("../features/connections/CredentialEntry"));
export const CredentialAuthorize = lazyRoute(() => import("../features/connections/CredentialAuthorize"));
export const EmailSending = lazyRoute(() => import("../features/settings/EmailSending"));
export const EmailAccount = lazyRoute(() =>
  import("../features/settings/EmailSending").then((m) =>
    m ? { default: m.EmailAccount } : (undefined as never),
  ),
);
export const SettingsLayout = lazyRoute(() => import("../features/settings/SettingsLayout"));
export const General = lazyRoute(() => import("../features/settings/General"));
export const HostedStatus = lazyRoute(() => import("../features/settings/HostedStatus"));
export const Daemons = lazyRoute(() => import("../features/settings/Daemons"));
export const AdvancedCustody = lazyRoute(() => import("../features/settings/AdvancedCustody"));
export const Preferences = lazyRoute(() => import("../features/settings/Preferences"));
export const Security = lazyRoute(() => import("../features/settings/Security"));
export const TechnicalSupport = lazyRoute(() => import("../features/settings/TechnicalSupport"));
export const Templates = lazyRoute(() => import("../features/templates/Templates"));
export const Update = lazyRoute(() => import("../features/settings/Update"));
export const Outbox = lazyRoute(() => import("../features/outbox/Outbox"));
export const JobHistory = lazyRoute(() => import("../features/home/JobHistory"));
export const ThreadsPage = lazyRoute(() => import("../features/threads/ThreadsPage"));
export const Context = lazyRoute(() => import("../features/projects/Context"));
export const Wiki = lazyRoute(() => import("../features/wiki/Wiki"));
export const Setup = lazyRoute(() => import("../features/setup/Setup"));
export const PrintView = lazyRoute(() => import("../features/print/PrintView"));

/** The location as the app reads it — the URL is the only copy. */
export function currentLocation(): AppLocation {
  return readLocation(location.pathname, location.search, browserStoredProjectView());
}

/** Active section query keys reported by the mounted workspace app or installed menu apps, cleared on exit or reset. */
let mountedAppSectionQueries: readonly string[] = [];

export function setMountedAppSectionQueries(queries: readonly string[]): void {
  mountedAppSectionQueries = queries;
}

export function navigationSearch(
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
export function update(fn: (current: AppLocation) => AppLocation, opts?: { replace?: boolean }): void {
  const current = currentLocation();
  const next = fn(current);
  navigate(locationHref(next, navigationSearch(current.route, next.route, location.search), current.route), opts);
}

export const settingsHomeRoute: Route = { screen: "settings", section: "models" };

export const SCREEN_LABEL: Record<Screen, string> = {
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
export function mergePersonalCard(previous: MyWorkList, card: IssueCard): MyWorkList {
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

export function routeLoadingLabel(screen: Route["screen"]): string {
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

export function reloadWithDraft(): void {
  const storage = sessionStore();
  if (storage) stashDraft(storage, composerField(document)?.value);
  location.reload();
}
