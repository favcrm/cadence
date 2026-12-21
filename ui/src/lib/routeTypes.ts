import type { IssueTab } from "../features/issues/model";
import type { AgentTab } from "../features/agents/agentTabModel";
import type { BoardFilters } from "./filters";
import type { ProjectView } from "./urlState";
import type { MyWorkView } from "./myWorkQuery";
import type { DocumentStage } from "../features/documents/documentsClient";

export type ProjectSection = "overview" | "timeline" | "issues" | "plan" | "epics" | "milestones" | "context" | "workflows" | "documents" | "financials" | "settings";
export type ProjectSettingsTab = "general" | "review" | "team";
/** `members` is hosted-only (CAD-2115): a native board serves no tenant member
 *  list, so nothing links there. `matchRoute` still parses the URL — dropping
 *  it would turn a stale link into "nothing lives here"; `settingsRedirect`
 *  moves it off a board whose `/api/meta` does not name it. */
export type SettingsSection = "models" | "memory" | "update" | "account" | "permissions" | "connections" | "email" | "templates" | "preferences" | "security" | "general" | "custody" | "members" | "documents" | "daemons" | "support";
/** The wiki's modes; `browse` opens a path by its kind (CAD-581). `trash`
 *  is the operator's deleted-landing browser (CAD-2018); its selector is a
 *  server-issued `.trash/…` value, never a logical wiki path. */
export type WikiMode = "browse" | "edit" | "history" | "search" | "upload" | "trash";

/**
 * CAD-2286: the Documents screen's Active-tab filter. `archived` is the
 * Archived tab, not a stage the Active tab filters by.
 */
export type DocumentStageFilter = Exclude<DocumentStage, "archived">;
export const DOCUMENT_STAGE_FILTERS: readonly DocumentStageFilter[] = ["draft", "in_review", "approved", "delivered"];

export type ActivityStateFilter = "in_progress" | "stalled" | "finished";
export const ACTIVITY_STATE_FILTERS: readonly ActivityStateFilter[] = ["in_progress", "stalled", "finished"];

export const EMAIL_CONNECTIONS_HREF = "/settings/connections/email";
export const EMAIL_SENDING_HREF = "/settings/connections/email/senders";

/**
 * CAD-1319: the Connections section's sub-pages. Absent = the index;
 * `add` = the service chooser; `addProvider` = one service's pinned
 * setup (the canonical provider name); `detail` = one connection's
 * page (its id). Never carries a credential — only identifiers.
 */
export type ConnectionPage =
  | { kind: "add" }
  | { kind: "addProvider"; provider: string }
  | { kind: "email"; focusSenders: boolean }
  | { kind: "emailAccount"; id: string }
  | { kind: "detail"; id: string };

export type Route =
  | { screen: "home"; privateChat?: true; actionId?: string }
  | { screen: "projects"; slug: string | null; section: ProjectSection; archived?: boolean; stage?: DocumentStageFilter; settingsTab?: ProjectSettingsTab }
  | { screen: "issue"; project: string; id: string; tab: IssueTab; approvalId?: string | null }
  | { screen: "apps"; project: string | null; name: string | null }
  | { screen: "appsExplore" }
  | { screen: "appsCatalog"; id: string }
  | { screen: "appsManage"; installId: string }
  | { screen: "workspaceApp"; installId: string }
  | { screen: "workspaceAppKey"; appKey: string }
  | { screen: "agents"; alias: string | null; profileId?: string; tab?: AgentTab; routineAgent?: "assistant"; recruit?: boolean; recruitRole?: string; ask?: boolean }
  | { screen: "threads" }
  /** CAD-1703: the tab, search and filters, from the query (`?tab=done&search=…`). */
  | { screen: "myWork"; view?: MyWorkView }
  | { screen: "wiki"; mode: WikiMode; path: string | null; query: string | null; at?: string; section?: string; page?: number; file?: string; version?: number; archived?: boolean; protectedFiles?: boolean }
  | { screen: "outbox" }
  | { screen: "activity"; state?: ActivityStateFilter }
  /** CAD-2286: hosted only. The tab and the Active tab's stage filter, from
   *  the query (`?archived=1`, `?stage=in_review`). */
  | { screen: "documents"; archived: boolean; stage?: DocumentStageFilter }
  | { screen: "setup" }
  | { screen: "settings"; section: SettingsSection; page?: ConnectionPage }
  /** CAD-1085: the trusted credential entry page for one metadata request.
   *  The id is a server-issued selector; no credential rides the URL. */
  | { screen: "credentialEntry"; requestId: string }
  /** CAD-1085: the ordinary Board page that authorizes one handoff to the
   *  pinned credential-entry origin. Selector only; no nonce in the URL. */
  | { screen: "credentialAuthorize"; requestId: string }
  | { screen: "login" }
  | { screen: "notFound"; path: string };

export type Screen = Route["screen"];

/** The main navigation — MVP screens only (Setup is reached from Home). */
export const NAV: { screen: Screen; label: string; route: Route }[] = [
  { screen: "home", label: "Home", route: { screen: "home" } },
  { screen: "myWork", label: "My work", route: { screen: "myWork" } },
  { screen: "threads", label: "Channels", route: { screen: "threads" } },
  { screen: "projects", label: "Projects", route: { screen: "projects", slug: null, section: "overview" } },
  { screen: "wiki", label: "Wiki", route: { screen: "wiki", mode: "browse", path: null, query: null } },
  // CAD-2286: hosted only; App hides it unless the capability probe answers available.
  { screen: "documents", label: "Documents", route: { screen: "documents", archived: false } },
  { screen: "apps", label: "Apps", route: { screen: "apps", project: null, name: null } },
  { screen: "agents", label: "Agents", route: { screen: "agents", alias: null } },
  // CAD-1312: Outbox leaves the nav (its route, API and page remain).
  { screen: "settings", label: "Settings", route: { screen: "settings", section: "models" } },
];

/**
 * The nav a board carries. A board that does not serve the wiki (a hosted
 * tenant without `wiki: true`; the shared UI's requests answer 501) does not
 * advertise it; a local board keeps it. The route still explains itself if
 * reached by a deep link.
 */
export function navItems(noWiki: boolean, hiddenScreens?: readonly Screen[]): typeof NAV {
  const hidden = new Set<Screen>(hiddenScreens);
  if (noWiki) hidden.add("wiki");
  return hidden.size === 0 ? NAV : NAV.filter((item) => !hidden.has(item.screen));
}

/**
 * Where a project lives on a screen. The in-page chip row and the memory
 * picker read this. The sidebar and the phone menu do not: their highlight
 * is `route.screen === "projects"` (`navProject` in App.tsx).
 *
 * - `slug` — the project page (`/projects/:slug`). A sidebar project opens it.
 * - `picker` — an in-page project picker, stored as `?project=`
 *   (Settings → Memory).
 * - `none` — no project scope in the URL or in state.
 */
export type ProjectScope = "slug" | "picker" | "none";

export function projectScope(route: Route): ProjectScope {
  switch (route.screen) {
    case "projects":
      return "slug";
    case "settings":
      return route.section === "memory" ? "picker" : "none";
    default:
      // `/apps` is a workspace home (CAD-1607): it has no project scope,
      // so it neither shows a chip row nor keeps `?project=` in its URL.
      return "none";
  }
}

/** Screens that keep `?project=` as a visible in-page filter. */
export function projectFilter(route: Route): boolean {
  const scope = projectScope(route);
  return scope === "picker";
}

/**
 * The chip row and the memory picker are visible when there is a real
 * choice: more than one project, or a selected project that would
 * otherwise filter the page with nothing on screen to say so.
 */
export function showProjectChoices(projectCount: number, selected: string): boolean {
  return projectCount > 1 || (selected !== "all" && selected !== "");
}

export interface AppLocation {
  route: Route;
  /** The project page's slug, or the in-page filter; "all" when the screen has neither. */
  project: string;
  view: ProjectView;
  openId: string | null;
  filters: BoardFilters;
}
