import { appViewRef, type AppViewRef } from "../canvas/appView";
import { placementOf, type Placement } from "../canvas/canvasLayout";
import { routeParams, withParams, type RouteParams } from "../workspace-apps/screen/routeParams";
import { safeRevision, safeWikiPath } from "../wiki/citations";
import type { ThreadEntry } from "./threadState";

/** Shared internal payload helpers (used by `chatCards.ts` and the ref-card parsers below). */
export const isObject = (v: unknown): v is Record<string, unknown> =>
  v !== null && typeof v === "object" && !Array.isArray(v);

/** Only the listed keys, nothing else (the contract is a strict object). */
export const exactKeys = (v: Record<string, unknown>, keys: string[]): boolean => {
  const own = Object.keys(v);
  return own.length === keys.length && keys.every((k) => Object.prototype.hasOwnProperty.call(v, k));
};

/** The entry's payload when it is a `v: 1` object of the given kind. */
export function payloadOf(entry: ThreadEntry, kind: string): Record<string, unknown> | null {
  if (entry.kind !== kind || entry.role !== "agent") return null;
  const p = entry.payload;
  return isObject(p) && p.v === 1 ? p : null;
}

// ---- view_ref (CAD-2475; agenticos-v2 AOS-654 `viewRefPayloadSchema`) ----

const VIEW_APP = /^[A-Za-z0-9][A-Za-z0-9_.-]{0,63}$/;
const VIEW_ID = /^[A-Za-z0-9_-]{1,128}$/;
const VIEW_TAG = /^[A-Za-z0-9_-]{1,64}$/;
const VIEW_SECTION = /^[a-z0-9][a-z0-9-]{0,31}$/;
const VIEW_DECLARED = /^[a-z0-9_-]{1,32}$/;
const NO_CONTROLS = /^[^\u0000-\u001f\u007f-\u009f]*$/;

export interface ViewCardModel {
  app: string;
  appLabel: string;
  installId: string;
  screenTag: string;
  section: string;
  recordId: string | null;
  title: string;
  /** CAD-2555 — a declared app view: its id, label and params (grammar only; the host checked the declaration). */
  view?: string;
  viewLabel?: string;
  params?: RouteParams;
  /** CAD-2635 — where Nova asks for the view; a value the board does not know is dropped, never refused. */
  placement?: Placement;
}

const plainField = (v: unknown, max: number): v is string =>
  typeof v === "string" && v.length >= 1 && v.length <= max && NO_CONTROLS.test(v);

/** Strict like the contract: unknown keys, bad grammar or a missing key yield null (the text line shows). */
export function parseViewRef(entry: ThreadEntry): ViewCardModel | null {
  const p = payloadOf(entry, "view_ref");
  if (!p) return null;
  const hasRecord = Object.prototype.hasOwnProperty.call(p, "record_id");
  const optional = ["view", "view_label", "params", "placement"].filter((key) => Object.prototype.hasOwnProperty.call(p, key));
  if (!exactKeys(p, ["v", "app", "app_label", "install_id", "screen_tag", "section", "title", ...(hasRecord ? ["record_id"] : []), ...optional])) return null;
  const { app, app_label, install_id, screen_tag, section, record_id, title, view, view_label, params, placement } = p;
  if (typeof app !== "string" || !VIEW_APP.test(app)) return null;
  if (!plainField(app_label, 60) || !plainField(title, 120)) return null;
  if (typeof install_id !== "string" || !VIEW_ID.test(install_id)) return null;
  if (typeof screen_tag !== "string" || !VIEW_TAG.test(screen_tag)) return null;
  if (typeof section !== "string" || !VIEW_SECTION.test(section)) return null;
  if (hasRecord && record_id !== null && (typeof record_id !== "string" || !VIEW_ID.test(record_id))) return null;
  if (optional.includes("view") && (typeof view !== "string" || !VIEW_DECLARED.test(view))) return null;
  if (optional.includes("view_label") && !plainField(view_label, 60)) return null;
  if (optional.includes("params") && !routeParams(params)) return null;
  return {
    app, appLabel: app_label, installId: install_id, screenTag: screen_tag, section, recordId: typeof record_id === "string" ? record_id : null, title,
    ...(optional.includes("view") ? { view: view as string } : {}),
    ...(optional.includes("view_label") ? { viewLabel: view_label as string } : {}),
    ...(optional.includes("params") ? { params: params as RouteParams } : {}),
    ...(placementOf(placement) ? { placement: placementOf(placement) } : {}),
  };
}

/** Where a card opens its tab: the app pane's own context when the card is for that install, else the install's default. */
export interface ViewScope {
  installId: string | null;
  contextId: string;
  /** The app pane's own page: moves it to a route through the full-page app's route path. Absent on Home. */
  showHere?: (route: AppViewRef["route"]) => void;
}
/** A card for the installation whose page is on screen moves that page; it opens no canvas tab. */
export function viewHere(model: ViewCardModel, scope: ViewScope): boolean {
  return scope.showHere !== undefined && scope.installId === model.installId;
}
export const HOME_VIEW_SCOPE: ViewScope = { installId: null, contextId: "default" };

/** The canvas reference of a card, or null when the frame would refuse it (grammar the tab is stricter about). */
export function viewCardAppView(model: ViewCardModel, scope: ViewScope = HOME_VIEW_SCOPE): AppViewRef | null {
  const contextId = scope.installId === model.installId ? scope.contextId : "default";
  const ref = appViewRef({
    installId: model.installId,
    tag: model.screenTag,
    contextId,
    route: { section: model.section, view: "list", record_id: model.recordId, segment_id: null, ...withParams(model.params) },
    title: model.title,
    appLabel: model.appLabel,
    ...(model.viewLabel ? { viewLabel: model.viewLabel } : {}),
    ...(model.view ? { viewId: model.view } : {}),
    // A placeholder: the tab builds the real link from the installation it reads.
    fromCard: true,
    href: `/apps/${model.app}`,
  });
  return ref;
}

// ---- project_ref & issue_ref (CAD-2913; agenticos-v2 AOS-828) ----

export const PROJECT_REF_KEY = /^[a-z0-9][a-z0-9_-]{0,63}$/;
export const PROJECT_REF_SECTIONS = ["overview", "issues", "milestones", "board"] as const;
export const PROJECT_REF_FILTERS = ["all", "blocked", "review", "p1"] as const;
export const ISSUE_REF_ID = /^[A-Z][A-Z0-9_-]{0,31}-[0-9]+$/;
export const ISSUE_REF_TABS = ["overview", "evidence", "approvals", "activity"] as const;
export const ARTIFACT_REF_ID = /^art-[A-Za-z0-9]+$/;

export type ProjectRefSection = (typeof PROJECT_REF_SECTIONS)[number];
export type ProjectRefFilter = (typeof PROJECT_REF_FILTERS)[number];
export type IssueRefTab = (typeof ISSUE_REF_TABS)[number];

export interface ProjectCardModel {
  project: string;
  title: string;
  section?: ProjectRefSection;
  filter?: ProjectRefFilter;
  issueId: string | null;
}

export interface IssueCardModel {
  issue: string;
  project: string;
  title: string;
  tab?: IssueRefTab;
  trayArtifactId: string | null;
}

/** Strict like the contract: unknown keys, bad grammar or invalid enums yield null (the text line shows). */
export function parseProjectRef(entry: ThreadEntry): ProjectCardModel | null {
  const p = payloadOf(entry, "project_ref");
  if (!p) return null;
  const optional = ["section", "filter", "issue_id"].filter((key) =>
    Object.prototype.hasOwnProperty.call(p, key),
  );
  if (!exactKeys(p, ["v", "project", "title", ...optional])) return null;
  const { project, title, section, filter, issue_id } = p;
  if (typeof project !== "string" || !PROJECT_REF_KEY.test(project)) return null;
  if (!plainField(title, 120)) return null;
  if (
    optional.includes("section") &&
    (typeof section !== "string" || !(PROJECT_REF_SECTIONS as readonly string[]).includes(section))
  ) {
    return null;
  }
  if (
    optional.includes("filter") &&
    (typeof filter !== "string" || !(PROJECT_REF_FILTERS as readonly string[]).includes(filter))
  ) {
    return null;
  }
  if (
    optional.includes("issue_id") &&
    issue_id !== null &&
    (typeof issue_id !== "string" || !ISSUE_REF_ID.test(issue_id))
  ) {
    return null;
  }
  return {
    project,
    title,
    ...(optional.includes("section") ? { section: section as ProjectRefSection } : {}),
    ...(optional.includes("filter") ? { filter: filter as ProjectRefFilter } : {}),
    issueId: typeof issue_id === "string" ? issue_id : null,
  };
}

/** Strict like the contract: unknown keys, bad grammar or invalid enums yield null (the text line shows). */
export function parseIssueRef(entry: ThreadEntry): IssueCardModel | null {
  const p = payloadOf(entry, "issue_ref");
  if (!p) return null;
  const optional = ["tab", "tray_artifact_id"].filter((key) =>
    Object.prototype.hasOwnProperty.call(p, key),
  );
  if (!exactKeys(p, ["v", "issue", "project", "title", ...optional])) return null;
  const { issue, project, title, tab, tray_artifact_id } = p;
  if (typeof issue !== "string" || !ISSUE_REF_ID.test(issue)) return null;
  if (typeof project !== "string" || !PROJECT_REF_KEY.test(project)) return null;
  if (!plainField(title, 200)) return null;
  if (
    optional.includes("tab") &&
    (typeof tab !== "string" || !(ISSUE_REF_TABS as readonly string[]).includes(tab))
  ) {
    return null;
  }
  if (
    optional.includes("tray_artifact_id") &&
    tray_artifact_id !== null &&
    (typeof tray_artifact_id !== "string" || !ARTIFACT_REF_ID.test(tray_artifact_id))
  ) {
    return null;
  }
  return {
    issue,
    project,
    title,
    ...(optional.includes("tab") ? { tab: tab as IssueRefTab } : {}),
    trayArtifactId: typeof tray_artifact_id === "string" ? tray_artifact_id : null,
  };
}

// ---- meeting_capture (CAD-2924; agenticos-v2 AOS-836) ----

export const MEETING_CAPTURE_TITLE_MAX = 120;
export const MEETING_CAPTURE_SESSION_ID = /^mc_[0-9a-f]{16,32}$/;
export const SPEECH_LANGUAGE_HINT = /^[a-z]{2,3}(?:-[A-Z]{2})?$/;

export interface MeetingCaptureCardModel {
  sessionId: string;
  title: string;
  language?: string;
}

/** Strict like the contract: unknown keys, bad session/language grammar or missing `untrusted: true` yield null. */
export function parseMeetingCapture(entry: ThreadEntry): MeetingCaptureCardModel | null {
  const p = payloadOf(entry, "meeting_capture");
  if (!p) return null;
  const hasLanguage = Object.prototype.hasOwnProperty.call(p, "language");
  if (!exactKeys(p, ["v", "session_id", "title", "untrusted", ...(hasLanguage ? ["language"] : [])])) return null;
  const { session_id, title, language, untrusted } = p;
  if (untrusted !== true) return null;
  if (typeof session_id !== "string" || !MEETING_CAPTURE_SESSION_ID.test(session_id)) return null;
  if (!plainField(title, MEETING_CAPTURE_TITLE_MAX) || title.trim() === "") return null;
  if (hasLanguage && (typeof language !== "string" || !SPEECH_LANGUAGE_HINT.test(language))) return null;
  return {
    sessionId: session_id,
    title: title.trim(),
    ...(hasLanguage ? { language: language as string } : {}),
  };
}

// ---- app_install_ref (CAD-2936; agenticos-v2 AOS-839) ----

export const APP_INSTALL_KEY = /^[a-z0-9][a-z0-9_-]{0,63}$/;
export const APP_INSTALL_LABEL_MAX = 80;
export const APP_INSTALL_REASON_MAX = 200;

export interface AppInstallCardModel {
  appKey: string;
  appLabel: string;
  reason?: string;
  ownerOnly: true;
}

/** Strict like the contract: unknown keys (e.g. url), bad app_key or owner_only !== true yield null. */
export function parseAppInstallRef(entry: ThreadEntry): AppInstallCardModel | null {
  const p = payloadOf(entry, "app_install_ref");
  if (!p || p.v !== 1) return null;
  const hasReason = Object.prototype.hasOwnProperty.call(p, "reason");
  if (!exactKeys(p, ["v", "app_key", "app_label", "owner_only", ...(hasReason ? ["reason"] : [])])) return null;
  const { app_key, app_label, reason, owner_only } = p;
  if (owner_only !== true) return null;
  if (typeof app_key !== "string" || !APP_INSTALL_KEY.test(app_key)) return null;
  if (!plainField(app_label, APP_INSTALL_LABEL_MAX) || app_label.trim() === "") return null;
  if (hasReason && (!plainField(reason, APP_INSTALL_REASON_MAX) || reason.trim() === "")) return null;
  return {
    appKey: app_key,
    appLabel: app_label.trim(),
    ...(hasReason ? { reason: (reason as string).trim() } : {}),
    ownerOnly: true,
  };
}

// ---- wiki_ref (CAD-3082; agenticos-v2 AOS-902) ----

export const WIKI_REF_MODES = ["file", "folder", "search"] as const;
export const WIKI_REF_FILTERS = ["all", "pages", "images", "video", "pdf"] as const;
export type WikiRefMode = (typeof WIKI_REF_MODES)[number];
export type WikiRefFilter = (typeof WIKI_REF_FILTERS)[number];

export type WikiCardModel =
  | {
      mode: "file";
      path: string;
      title: string;
      rev?: string;
      section?: string;
      page?: number;
    }
  | {
      mode: "folder";
      path: string;
      title: string;
    }
  | {
      mode: "search";
      query: string;
      title: string;
      scope?: string;
      filter?: WikiRefFilter;
    };

function safeWikiCardPath(value: unknown): string | null {
  if (typeof value !== "string" || value.length < 1 || value.length > 200) return null;
  return safeWikiPath(value);
}

/** Strict like the contract: unknown keys, bad paths/revisions or invalid filters yield null. */
export function parseWikiRef(entry: ThreadEntry): WikiCardModel | null {
  const p = payloadOf(entry, "wiki_ref");
  if (!p) return null;
  const { mode, title } = p;
  if (typeof mode !== "string" || !(WIKI_REF_MODES as readonly string[]).includes(mode)) return null;
  if (!plainField(title, 200) || title.trim() === "") return null;
  if (mode === "file") {
    const optional = ["rev", "section", "page"].filter((key) =>
      Object.prototype.hasOwnProperty.call(p, key),
    );
    if (!exactKeys(p, ["v", "mode", "path", "title", ...optional])) return null;
    const path = safeWikiCardPath(p.path);
    if (!path) return null;
    let rev: string | undefined;
    if (optional.includes("rev")) {
      if (typeof p.rev !== "string") return null;
      const checkedRev = safeRevision(p.rev);
      if (!checkedRev) return null;
      rev = checkedRev;
    }
    let section: string | undefined;
    if (optional.includes("section")) {
      if (!plainField(p.section, 120) || p.section.trim() === "") return null;
      section = p.section.trim();
    }
    let page: number | undefined;
    if (optional.includes("page")) {
      if (typeof p.page !== "number" || !Number.isInteger(p.page) || p.page < 1 || p.page > 999_999) {
        return null;
      }
      page = p.page;
    }
    return {
      mode: "file",
      path,
      title: title.trim(),
      ...(rev !== undefined ? { rev } : {}),
      ...(section !== undefined ? { section } : {}),
      ...(page !== undefined ? { page } : {}),
    };
  }
  if (mode === "folder") {
    if (!exactKeys(p, ["v", "mode", "path", "title"])) return null;
    const path = safeWikiCardPath(p.path);
    if (!path) return null;
    return { mode: "folder", path, title: title.trim() };
  }
  const optional = ["scope", "filter"].filter((key) =>
    Object.prototype.hasOwnProperty.call(p, key),
  );
  if (!exactKeys(p, ["v", "mode", "query", "title", ...optional])) return null;
  const { query, scope, filter } = p;
  if (!plainField(query, 256) || query.trim() === "") return null;
  let validScope: string | undefined;
  if (optional.includes("scope")) {
    const checkedScope = safeWikiCardPath(scope);
    if (!checkedScope) return null;
    validScope = checkedScope;
  }
  let validFilter: WikiRefFilter | undefined;
  if (optional.includes("filter")) {
    if (typeof filter !== "string" || !(WIKI_REF_FILTERS as readonly string[]).includes(filter)) {
      return null;
    }
    validFilter = filter as WikiRefFilter;
  }
  return {
    mode: "search",
    query: query.trim(),
    title: title.trim(),
    ...(validScope !== undefined ? { scope: validScope } : {}),
    ...(validFilter !== undefined ? { filter: validFilter } : {}),
  };
}
