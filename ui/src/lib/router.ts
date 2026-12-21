import { parseIssueTab } from "../features/issues/model";
import { parseAgentTab } from "../features/agents/agentTabModel";
import { readFilters, writeFilters, NO_FILTERS } from "./filters";
import { readAppUrlState, type AppTab, type ProjectView } from "./urlState";
import { MY_WORK_URL_KEYS, readMyWorkView, writeMyWorkView } from "./myWorkQuery";
import {
  ACTIVITY_STATE_FILTERS,
  DOCUMENT_STAGE_FILTERS,
  projectFilter,
  type AppLocation,
  type Route,
} from "./routeTypes";
import { matchRoute, routePath } from "./routeMatch";

export {
  EMAIL_CONNECTIONS_HREF,
  EMAIL_SENDING_HREF,
  NAV,
  navItems,
  projectScope,
  showProjectChoices,
} from "./routeTypes";
export type {
  ActivityStateFilter,
  AppLocation,
  ConnectionPage,
  DocumentStageFilter,
  ProjectScope,
  ProjectSection,
  ProjectSettingsTab,
  Route,
  Screen,
  SettingsSection,
  WikiMode,
} from "./routeTypes";
export { projectFilter } from "./routeTypes";
export { matchRoute, routePath } from "./routeMatch";

/**
 * The app's routes — real paths with browser history, so every screen has
 * a link that survives a refresh or a paste:
 *
 *   /                          Home — the master's thread (CAD-328)
 *   /projects[/:slug]          a project's issues (board or list)
 *   /projects/:slug/epics      its epics: stage, progress, health (CAD-432)
 *   /projects/:slug/milestones its milestones: progress, worst health
 *   /projects/:slug/context    its context
 *   /projects/:slug/workflows  its stored workflows and new runs (CAD-496)
 *   /projects/:slug/documents  hosted only: its documents by stage (CAD-2860)
 *   /projects/:slug/issues/:id one issue (CAD-607). `?tab=` picks a section.
 *   /apps[/<project>/<app>]    installed apps, optionally one app's detail (CAD-557)
 *   /apps/<app-key>            one installed app resolved by package key
 *   /app-installations/<id>    retired (CAD-1438): compatibility redirect
 *                              to the same install's `/apps/<key>`, or a
 *                              clear retired page when no unique mapping
 *   /agents[/:alias]           agents, optionally one agent's page (CAD-1752); `?tab=` picks a section, `?recruit=1` the catalogue
 *   /threads                   Threads: agent, operator and group conversations (CAD-818); `?c=<id>` opens one
 *   /wiki[/<path>]             the wiki: folder tree + page (CAD-581)
 *   /wiki/edit|history|upload/<path>   its modes for one path
 *   /wiki/search[/<query>]     full-text search
 *   /documents                 hosted only: documents by stage (CAD-2286); `?archived=1` the Archived tab, `?stage=` the Active tab's filter
 *   /setup                     first-run setup
 *   /settings[/memory|update|account|permissions|connections]  model defaults, memory, update, account, master permissions, connections
 *   /settings/members                       hosted only: the workspace's people (CAD-2115)
 *   /settings/documents                     hosted only: document type preferences (CAD-2286)
 *   /settings/connections/new[/<provider>]   the add-connection chooser and one pinned service's setup
 *   /settings/connections/account/<id>       one connection's detail page
 *   /login                     a `cadence ui login` link lands here
 *
 * Query parameters carry the rest: `project` (the in-page filter on
 * screens that have one — Settings → Memory),
 * `issue` (the open issue drawer, on any screen), `view` and the filter
 * keys (Projects only). Home, Wiki, Outbox, the Apps home and the rest
 * of Settings carry no project scope. Parameters the app does not own
 * are kept. Pure functions — the React side is lib/useLocation.ts — so
 * routing is unit-tested in plain node (tests/router.test.ts).
 */

const RECRUIT_ROLE_RE = /^[a-z0-9]+(?:-[a-z0-9]+)*$/;

function parseRecruitRole(raw: string | null): string | undefined {
  const trimmed = raw?.trim() ?? "";
  if (!trimmed || trimmed.length > 64 || !RECRUIT_ROLE_RE.test(trimmed)) return undefined;
  return trimmed;
}

function parseView(value: string | null): ProjectView | undefined {
  return value === "kanban" || value === "list" ? value : undefined;
}

export function readLocation(pathname: string, search: string, storedView?: ProjectView): AppLocation {
  const matched = matchRoute(pathname);
  const q = new URLSearchParams(search);
  let route: Route = matched;
  if (matched.screen === "issue") {
    const rawApproval = q.get("approval")?.trim() ?? "";
    const approvalId = rawApproval.length > 0 && rawApproval.length <= 128 ? rawApproval : null;
    const rawTab = q.get("tab");
    const tab = rawTab ? parseIssueTab(rawTab) : approvalId ? "approve" : "overview";
    route = { ...matched, tab, ...(approvalId ? { approvalId } : {}) };
  }
  if (route.screen === "wiki") {
    const at = q.get("at");
    const section = q.get("section");
    const page = q.get("page");
    const parsedPage = page !== null && /^[1-9][0-9]{0,5}$/.test(page) ? Number(page) : undefined;
    const file = q.get("file");
    const rawVersion = q.get("version");
    const version = rawVersion && /^[1-9][0-9]*$/.test(rawVersion) ? Number(rawVersion) : undefined;
    const archived = q.get("archived") === "1";
    const protectedFiles = q.get("wiki_scope") === "protected";
    if (at !== null || section || parsedPage !== undefined || file !== null || archived || protectedFiles) {
      route = {
        ...route,
        ...(at !== null ? { at } : {}),
        ...(section ? { section } : {}),
        ...(parsedPage !== undefined ? { page: parsedPage } : {}),
        ...(file !== null ? { file, ...(version && Number.isSafeInteger(version) ? { version } : {}) } : {}),
        ...(archived ? { archived: true } : {}),
        ...(protectedFiles ? { protectedFiles: true } : {}),
      };
    }
  }
  if (route.screen === "projects" && route.section === "overview" && q.has("view")) {
    route = { ...route, section: "issues" };
  }
  if (route.screen === "projects" && route.slug === null && route.section === "overview" && q.get("archived") === "1") {
    route = { ...route, archived: true };
  }
  if (route.screen === "projects" && route.slug !== null && route.section === "documents") {
    const archived = q.get("archived") === "1";
    const stage = DOCUMENT_STAGE_FILTERS.find((value) => value === q.get("stage"));
    if (archived || stage) {
      route = {
        ...route,
        ...(archived ? { archived: true } : {}),
        ...(!archived && stage ? { stage } : {}),
      };
    }
  }
  if (route.screen === "projects" && route.slug !== null && route.section === "settings") {
    const rawTab = q.get("tab");
    if (rawTab === "review" || rawTab === "team") {
      route = { ...route, settingsTab: rawTab };
    }
  }
  if (route.screen === "home") {
    const privateChat = q.get("chat") === "assistant";
    const rawAction = q.get("action")?.trim();
    const actionId = rawAction ? rawAction : undefined;
    if (privateChat || actionId) {
      route = {
        ...route,
        ...(privateChat ? { privateChat: true } : {}),
        ...(actionId ? { actionId } : {}),
      };
    }
  }
  if (route.screen === "agents") {
    const tab = parseAgentTab(q.get("tab"));
    const detail = route.alias !== null || route.profileId !== undefined;
    const recruit = !detail && q.get("recruit") === "1";
    const recruitRole = recruit ? parseRecruitRole(q.get("role")) : undefined;
    route = {
      ...route,
      ...(detail && tab !== "overview" ? { tab } : {}),
      ...(route.alias === "master" && tab === "routines" && q.get("routineAgent") === "assistant" ? { routineAgent: "assistant" } : {}),
      ...(recruit ? { recruit: true } : {}),
      ...(recruitRole ? { recruitRole } : {}),
      ...(!detail && q.get("ask") === "1" ? { ask: true } : {}),
    };
  }
  if (route.screen === "myWork") {
    const view = readMyWorkView(q);
    route = Object.keys(view).length ? { screen: "myWork", view } : { screen: "myWork" };
  }
  if (route.screen === "documents") {
    // CAD-2286: unknown or malformed values fall back to the default, as My
    // work's do. The Archived tab has no stage filter.
    const archived = q.get("archived") === "1";
    const stage = DOCUMENT_STAGE_FILTERS.find((value) => value === q.get("stage"));
    route = { screen: "documents", archived, ...(!archived && stage ? { stage } : {}) };
  }
  if (route.screen === "activity") {
    const state = ACTIVITY_STATE_FILTERS.find((value) => value === q.get("state"));
    route = { screen: "activity", ...(state ? { state } : {}) };
  }
  const onProjects = route.screen === "projects";
  const queried = q.get("project");
  return {
    route,
    // The slug is the project on a project page. An issue page carries its
    // project in the path. A filter screen reads `?project=`. Every other
    // screen ignores it — an app detail's project lives on the route.
    project:
      route.screen === "issue"
        ? route.project
        : route.screen === "projects"
          ? (route.slug ?? "all")
          : projectFilter(route)
            ? queried || "all"
            : "all",
    view: parseView(q.get("view")) ?? storedView ?? "list",
    openId: route.screen === "issue" ? null : q.get("issue"),
    filters: onProjects ? readFilters(q) : NO_FILTERS,
  };
}

/**
 * The route with the project scope folded in: on Projects the scope is the
 * slug (a section needs one — context without a project falls back to the
 * issues of all projects).
 */
function scopedRoute(route: Route, project: string): Route {
  if (route.screen !== "projects") return route;
  const slug = project === "all" ? null : project;
  const section = slug ? route.section : route.section === "overview" ? "overview" : "issues";
  return {
    screen: "projects",
    slug,
    section,
    ...(slug === null && section === "overview" && route.archived ? { archived: true } : {}),
    ...(slug !== null && section === "documents" && route.archived ? { archived: true } : {}),
    ...(slug !== null && section === "documents" && !route.archived && route.stage ? { stage: route.stage } : {}),
    ...(slug !== null && section === "settings" && route.settingsTab && route.settingsTab !== "general"
      ? { settingsTab: route.settingsTab }
      : {}),
  };
}

/** Query parameters only a mounted app route owns. `install` is the
 *  CAD-1438 pin of a generated contextual link — the immutable install id
 *  the ctx/conversation/record selectors were minted for. `drawer` and
 *  `drawer_size` are the host's return hint for the drawer surface an app
 *  asked to open (a connect that leaves the board and comes back); they are
 *  the app page's alone and never follow the operator elsewhere. */
const APP_ROUTE_PARAMS = ["crm", "record", "ctx", "appview", "segment", "conversation", "install", "drawer", "drawer_size", "wa_thread"] as const;

/** CAD-2555: the page's declared-view params (`p.<name>`) are app-owned too. */
function deleteAppRouteParams(q: URLSearchParams): void {
  for (const key of [...q.keys()]) if (key.startsWith("p.")) q.delete(key);
  for (const key of APP_ROUTE_PARAMS) q.delete(key);
}

/** Query keys owned by host screens so an app key matching one is never stripped as app state. */
const HOST_QUERY_KEYS = new Set<string>([
  "tab", "approval", "view", "project", "issue", "run", "new", "screen", "at", "section", "page",
  "recruit", "role", "ask", "h", "dm", "chat", "action", "file", "mode", "q",
  "c", "kind", "agent", "system",
  "item", "outbox_q", "outbox_project", "state",
  ...MY_WORK_URL_KEYS,
]);

/** Global cross-route host query keys preserved even if explicitly passed as a section query. */
const GLOBAL_HOST_QUERY_KEYS = new Set<string>(["project", "issue"]);

export type SectionQueryInput = string | readonly (string | null | undefined)[] | null | undefined;

function deleteSectionQueries(q: URLSearchParams, queries: SectionQueryInput): void {
  if (!queries) return;
  const list = typeof queries === "string" ? [queries] : queries;
  for (const key of list) {
    if (key && !GLOBAL_HOST_QUERY_KEYS.has(key)) q.delete(key);
  }
}

export function isAppRoute(route: Route): boolean {
  return route.screen === "workspaceApp" || route.screen === "workspaceAppKey";
}

export function sameAppRoute(a: Route | null, b: Route): boolean {
  if (a === null) return false;
  if (a.screen === "workspaceApp" && b.screen === "workspaceApp") return a.installId === b.installId;
  if (a.screen === "workspaceAppKey" && b.screen === "workspaceAppKey") return a.appKey === b.appKey;
  return false;
}

/** Strip parameters owned by a mounted app when leaving it or switching to another app. */
export function appNavigationSearch(
  from: Route,
  to: Route,
  search: string,
  activeSectionQuery?: SectionQueryInput,
): string {
  if (!isAppRoute(from) || sameAppRoute(from, to)) return search;
  const q = new URLSearchParams(search);
  deleteAppRouteParams(q);
  if (from.screen === "workspaceAppKey" && !HOST_QUERY_KEYS.has(from.appKey)) {
    q.delete(from.appKey);
  }
  deleteSectionQueries(q, activeSectionQuery);
  return q.toString();
}

/** Strip app-owned query parameters unconditionally before entering another app. */
export function stripAppRouteParams(search: string, extraSectionQuery?: SectionQueryInput): string {
  const q = new URLSearchParams(search);
  deleteAppRouteParams(q);
  deleteSectionQueries(q, extraSectionQuery);
  return q.toString();
}

/** Path plus query for a location, keeping query parameters the app does not own. */
export function locationHref(loc: AppLocation, search = "", from: Route | null = null): string {
  const q = new URLSearchParams(search);
  // `run` is owned by the Workflows section — it opens one row's form
  // there — and `new` by an app page (it opens the New post drawer on
  // arrival); neither follows a navigation elsewhere. `screen=native` is
  // an app page's too (CAD-1040: the operator's back door to native
  // controls instead of the mounted app screen); it never carries over to
  // another installation.
  // CAD-1811: Threads owns its list scope in `?project=` (threadsView). It is
  // not a board filter, so opening or closing the shared issue detail there
  // must carry it across the delete below. Only a Threads → Threads move
  // keeps it: another screen's `?project=` is that screen's filter.
  const threadsProject = from?.screen === "threads" && loc.route.screen === "threads" ? q.get("project") : null;
  for (const key of ["tab", "approval", "view", "project", "issue", "run", "new", "screen", "at", "section", "page", "recruit", "role", "ask", "action", "file", "version", "routineAgent"]) q.delete(key);
  // CAD-1703: My work's view belongs to its own route.
  for (const key of MY_WORK_URL_KEYS) q.delete(key);
  writeFilters(q, NO_FILTERS);
  const route = scopedRoute(loc.route, loc.project);
  if (!isAppRoute(route) || from?.screen === "home") q.delete("chat");
  // CAD-2286: Documents owns `archived` and `stage` and drops them elsewhere,
  // except on a mounted app route, whose own query may use either name. Leaving
  // Documents for an app route drops them too: there they are still Documents'.
  if (!isAppRoute(route) || from?.screen === "documents" || from?.screen === "projects") {
    q.delete("archived");
    if (!isAppRoute(route) || from?.screen === "documents" || (from?.screen === "projects" && from.section === "documents")) {
      q.delete("stage");
    }
  }
  if (!isAppRoute(route) || from?.screen === "wiki") q.delete("wiki_scope");
  if (!isAppRoute(route) || from?.screen === "activity") q.delete("state");
  // CAD-1068: the mounted app routes (`workspaceAppKey`, and the retired
  // `workspaceApp` compat route) own these; they stay on the app's own
  // route and never follow the user to /settings, /threads, or another app.
  const leavingApp = !isAppRoute(route) || (from !== null && isAppRoute(from) && !sameAppRoute(from, route));
  if (leavingApp) {
    deleteAppRouteParams(q);
    if (from?.screen === "workspaceAppKey" && !HOST_QUERY_KEYS.has(from.appKey)) {
      q.delete(from.appKey);
    }
  }
  if (route.screen === "issue") {
    if (route.tab !== "overview" || route.approvalId) q.set("tab", route.tab);
    if (route.approvalId) q.set("approval", route.approvalId);
    const issueSearch = q.toString();
    return routePath(route) + (issueSearch ? `?${issueSearch}` : "");
  }
  if (route.screen === "home") {
    if (route.privateChat) q.set("chat", "assistant");
    if (route.actionId) q.set("action", route.actionId);
  }
  if (route.screen === "agents") {
    const detail = route.alias !== null || route.profileId !== undefined;
    if (detail && route.tab) q.set("tab", route.tab);
    if (route.alias === "master" && route.tab === "routines" && route.routineAgent) q.set("routineAgent", route.routineAgent);
    if (!detail && route.recruit) {
      q.set("recruit", "1");
      if (route.recruitRole) q.set("role", route.recruitRole);
    }
    if (!detail && route.ask) q.set("ask", "1");
  }
  if (route.screen === "projects") {
    if (route.section === "issues") {
      q.set("view", loc.view);
      writeFilters(q, loc.filters);
    } else if (route.slug === null && route.section === "overview" && route.archived) {
      q.set("archived", "1");
    } else if (route.slug !== null && route.section === "documents") {
      if (route.archived) q.set("archived", "1");
      else if (route.stage) q.set("stage", route.stage);
    } else if (route.slug !== null && route.section === "settings") {
      if (route.settingsTab && route.settingsTab !== "general") q.set("tab", route.settingsTab);
    }
  } else if (projectFilter(route) && loc.project !== "all") {
    q.set("project", loc.project);
  }
  if (threadsProject !== null) q.set("project", threadsProject);
  if (loc.openId) q.set("issue", loc.openId);
  if (route.screen === "myWork" && route.view) writeMyWorkView(q, route.view);
  // CAD-2286: Documents owns `archived` and `stage`; the defaults are a bare URL.
  if (route.screen === "documents") {
    if (route.archived) q.set("archived", "1");
    else if (route.stage) q.set("stage", route.stage);
  }
  if (route.screen === "activity" && route.state) {
    q.set("state", route.state);
  }
  if (route.screen === "wiki") {
    if (route.at !== undefined) q.set("at", route.at);
    if (route.section) q.set("section", route.section);
    if (route.page !== undefined) q.set("page", String(route.page));
    if (route.file && route.version) {
      q.set("file", route.file);
      q.set("version", String(route.version));
    }
    if (route.archived) q.set("archived", "1");
    if (route.protectedFiles) q.set("wiki_scope", "protected");
  }
  const s = q.toString();
  return routePath(route) + (s ? `?${s}` : "");
}

/** Each pre-router tab's new home. */
const LEGACY_TABS: Record<AppTab, Route> = {
  overview: { screen: "home" },
  board: { screen: "projects", slug: null, section: "issues" },
  plan: { screen: "projects", slug: null, section: "context" },
  agents: { screen: "agents", alias: null },
  memory: { screen: "settings", section: "memory" },
  settings: { screen: "settings", section: "models" },
};

/**
 * Where a pre-router URL now lives. The board used to be one page with
 * `?tab=` (overview, board, plan, agents, memory, settings) and `?view=`
 * for the board; those links redirect to their route with the project,
 * issue and filters intact. Returns null for a URL that needs no redirect.
 */
export function legacyRedirect(
  pathname: string,
  search: string,
  storedView?: ProjectView,
): string | null {
  if (pathname === "/settings/email" || pathname === "/settings/email/") {
    const loc = readLocation(pathname, search, storedView);
    return locationHref(loc, search);
  }
  const q = new URLSearchParams(search);
  if (matchRoute(pathname).screen !== "home" || (!q.has("tab") && !q.has("view"))) {
    // `/index.html` is Home under its file name.
    return pathname === "/index.html" ? `/${search}` : null;
  }
  const old = readAppUrlState(search, storedView);
  const next = LEGACY_TABS[old.tab];
  return locationHref(
    {
      route: next,
      project: old.project,
      view: old.view,
      openId: old.openId,
      filters: next.screen === "projects" ? old.filters : NO_FILTERS,
    },
    search,
  );
}

/** A project worth carrying onto another screen that has a filter or a slug. */
function carriedProject(current: AppLocation): string {
  if (current.route.screen === "issue") return current.route.project;
  return projectFilter(current.route) || current.route.screen === "projects" ? current.project : "all";
}

/** The location after moving to another screen. A filter or a project page
 *  keeps its project; Home, Wiki, Outbox and the rest of Settings drop it.
 *  The open issue drawer still comes along. */
export function goTo(current: AppLocation, route: Route): AppLocation {
  if (route.screen === "issue") {
    return { ...current, route, project: route.project, openId: null };
  }
  if (route.screen === "projects") {
    const slug = route.slug ?? (carriedProject(current) === "all" ? null : carriedProject(current));
    const section = slug ? route.section : route.section === "overview" ? "overview" : "issues";
    return {
      ...current,
      route: {
        screen: "projects",
        slug,
        section,
        ...(slug === null && section === "overview" && route.archived ? { archived: true } : {}),
        ...(slug !== null && section === "documents" && route.archived ? { archived: true } : {}),
        ...(slug !== null && section === "documents" && !route.archived && route.stage ? { stage: route.stage } : {}),
        ...(slug !== null && section === "settings" && route.settingsTab && route.settingsTab !== "general"
          ? { settingsTab: route.settingsTab }
          : {}),
      },
      project: slug ?? "all",
    };
  }
  if (projectFilter(route)) return { ...current, route, project: carriedProject(current) };
  return { ...current, route, project: "all" };
}

/**
 * Sidebar and the phone menu. Opens that project's page (keeping the
 * section when already on one). Never filters the screen you are on.
 */
export function openProject(current: AppLocation, project: string): AppLocation {
  const section = current.route.screen === "projects" ? current.route.section : "overview";
  const slug = project === "all" ? null : project;
  return {
    ...current,
    project: slug ?? "all",
    route: { screen: "projects", slug, section: slug ? section : section === "overview" ? "overview" : "issues" },
  };
}

/** The in-page filter. No-op on a screen that has none. */
export function withProject(current: AppLocation, project: string): AppLocation {
  if (current.route.screen === "issue") {
    return {
      ...current,
      project,
      openId: null,
      route: { screen: "projects", slug: project === "all" ? null : project, section: "issues" },
    };
  }
  if (!projectFilter(current.route)) return current;
  return { ...current, project: project || "all" };
}

/**
 * A legacy `?tab=` redirect, or a `?project=` dropped from a screen that
 * has no project scope. Null when the URL is already canonical.
 */
export function scopeRedirect(
  pathname: string,
  search: string,
  storedView?: ProjectView,
): string | null {
  const legacy = legacyRedirect(pathname, search, storedView);
  if (legacy) return legacy;
  if (!new URLSearchParams(search).has("project")) return null;
  const loc = readLocation(pathname, search, storedView);
  // My work's `?project=` is its own filter (CAD-1703), not a screen scope.
  if (projectFilter(loc.route) || loc.route.screen === "projects" || loc.route.screen === "myWork") return null;
  const next = locationHref(loc, search);
  const current = pathname + (search ? (search.startsWith("?") ? search : `?${search}`) : "");
  return next === current ? null : next;
}
