import type { WikiRefFilter, WikiRefMode } from "../home/chatCards";
import { isMissingWikiFolder, WikiError } from "../wiki/api";
import { safeRevision, safeWikiPath } from "../wiki/citations";
import { baseName } from "../wiki/paths";
import type { TypeFilter } from "../wiki/search";

/**
 * CAD-3082: Canvas tab view model and pure access/navigation helpers for Wiki
 * files, folders, and searches. No React so tests load it directly.
 */

export interface WikiSearchDrillContext {
  query: string;
  scope?: string;
  filter: TypeFilter;
  paths: string[];
  partial?: boolean;
}

export interface WikiViewRef {
  mode: WikiRefMode;
  path?: string;
  title: string;
  rev?: string | null;
  section?: string | null;
  page?: number | null;
  query?: string;
  scope?: string;
  filter: TypeFilter;
  fromSearch?: WikiSearchDrillContext | null;
}

export const WIKI_SEARCH_TAB_ID = "wiki:search";
export const WIKI_BROWSE_TAB_ID = "wiki:browse";
export const WIKI_FILE_TAB_PREFIX = "wiki:file:";

export function wikiViewId(view: Pick<WikiViewRef, "mode" | "path">): string {
  if (view.mode === "search") return WIKI_SEARCH_TAB_ID;
  if (view.mode === "folder") return WIKI_BROWSE_TAB_ID;
  return `${WIKI_FILE_TAB_PREFIX}${view.path ?? ""}`;
}

export function normalizeWikiFilter(filter?: WikiRefFilter | TypeFilter | null): TypeFilter {
  switch (filter) {
    case "pages":
    case "images":
    case "video":
    case "pdf":
      return filter;
    default:
      return "all";
  }
}

export function normalizeWikiView(input: {
  mode: WikiRefMode;
  path?: string | null;
  title?: string;
  rev?: string | null;
  section?: string | null;
  page?: number | null;
  query?: string | null;
  scope?: string | null;
  filter?: WikiRefFilter | TypeFilter | null;
  fromSearch?: WikiSearchDrillContext | null;
}): WikiViewRef | null {
  const filter = normalizeWikiFilter(input.filter);
  if (input.mode === "search") {
    const query = (input.query ?? "").trim().slice(0, 256);
    const scope = input.scope ? safeWikiPath(input.scope.trim()) ?? undefined : undefined;
    const title = input.title?.trim()
      ? input.title.trim().slice(0, 120)
      : query
        ? `Search: ${query}`
        : "Wiki Search";
    return {
      mode: "search",
      title,
      query,
      ...(scope ? { scope } : {}),
      filter,
    };
  }
  const rawPath = (input.path ?? "").trim();
  const path = input.mode === "folder" && rawPath === "" ? "" : safeWikiPath(rawPath);
  if (path === null) return null;
  const fallbackTitle = path === "" ? "Wiki" : baseName(path);
  const title = input.title?.trim() ? input.title.trim().slice(0, 200) : fallbackTitle;
  if (input.mode === "folder") {
    return {
      mode: "folder",
      path,
      title: title.endsWith("/") || path === "" ? title : `${title}/`,
      filter,
    };
  }
  const rev = input.rev ? safeRevision(input.rev) : null;
  const section = input.section?.trim() ? input.section.trim().slice(0, 120) : null;
  const page =
    typeof input.page === "number" && Number.isInteger(input.page) && input.page >= 1 && input.page <= 999_999
      ? input.page
      : null;
  return {
    mode: "file",
    path,
    title,
    rev,
    section,
    page,
    filter,
    fromSearch: input.fromSearch ?? null,
  };
}

export type WikiAccessErrorKind = "denied" | "missing" | "error";

export function classifyWikiAccessError(error: unknown, path = ""): WikiAccessErrorKind {
  if (error instanceof WikiError) {
    if (error.status === 401 || error.status === 403) return "denied";
    if (error.status === 404 || (path !== "" && isMissingWikiFolder(error, path))) return "missing";
  }
  return "error";
}

export function shortWikiRev(rev: string | null | undefined): string {
  if (!rev) return "";
  if (rev.startsWith("fnv1a:")) return `fnv1a:${rev.slice(6, 12)}`;
  return rev.length > 10 ? rev.slice(0, 8) : rev;
}
