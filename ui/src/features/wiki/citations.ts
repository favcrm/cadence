import { NO_FILTERS } from "../../lib/filters";
import { locationHref, type Route } from "../../lib/router";
import { collectionRoot } from "./knowledge";
import type { CorrectionCitation } from "./knowledge";
import { splitPath } from "./paths";

const REVISION = /^(?:fnv1a:[0-9a-f]{16}|[0-9a-f]{40}|[0-9a-f]{64})$/;
const WIKI_ROOT = /^(?:global|projects|agents|users)(?:\/|$)/;
const WIKI_BASE = "http://wiki.invalid";

export function safeWikiPath(path: string): string | null {
  // Hosted reads may return spaces or Unicode in a canonical path. Reject
  // unsafe route segments without rewriting the identity returned by the store.
  if (!WIKI_ROOT.test(path) || /[\\%\u0000-\u001f\u007f-\u009f\u202e\uD800-\uDFFF]/u.test(path)) return null;
  if (path.split("/").some((part) => !part || part === "." || part === "..")) return null;
  return path;
}

export function safeRevision(revision: string): string | null {
  const value = revision.trim().toLowerCase();
  return REVISION.test(value) ? value : null;
}

/** Real router href for one historical wiki path. `at` is always present. */
export function wikiRevisionHref(path: string, pin: { at: string; section?: string; page?: number }): string {
  const route: Route = {
    screen: "wiki",
    mode: "browse",
    path,
    query: null,
    at: pin.at,
    ...(pin.section ? { section: pin.section } : {}),
    ...(pin.page !== undefined ? { page: pin.page } : {}),
  };
  return locationHref({ route, project: "all", view: "list", openId: null, filters: NO_FILTERS });
}

export function isWikiRevisionHref(href: string): boolean {
  if (!href.startsWith("/wiki/")) return false;
  const query = href.indexOf("?");
  if (query < 0) return false;
  // The router reads the URL query, never an apparent selector in the fragment.
  const at = new URL(href, WIKI_BASE).searchParams.get("at");
  if (!at || !safeRevision(at)) return false;
  const path = href.slice("/wiki/".length, query).split("/").map((part) => {
    try {
      const decoded = decodeURIComponent(part);
      return decoded.includes("/") ? "" : decoded;
    } catch {
      return "";
    }
  }).join("/");
  return safeWikiPath(path) !== null;
}

interface FoundCitation {
  start: number;
  end: number;
  citation: CorrectionCitation;
  label: string;
}

// An unquoted candidate with multiple roots could include prose or one
// filename. Reject it even if punctuation interrupted the earlier candidate.
const CITE = /(?<![\p{L}\p{N}\p{M}._~/-])(?:"([^"\r\n]+)"|((?:global|projects|agents|users)(?:\/[\p{L}\p{N}\p{M}._~/-]+(?: +[\p{L}\p{N}\p{M}._~/-]+)*)?))[ \t]+@[ \t]+(?:rev[ \t]+)?((?:fnv1a:)?[0-9a-f]+)(?![\p{L}\p{N}_])/giu;
const AMBIGUOUS_ROOT = / +(?:global|projects|agents|users)\//i;
const EARLIER_ROOT = /(?:^|[^\p{L}\p{N}\p{M}._~/-])(?:global|projects|agents|users)\//iu;

function cleanSection(value: string | undefined): string | undefined {
  const cut = value?.split(/\.\s/)[0]?.trim().replace(/[.,;:]+$/, "").trim();
  if (!cut) return undefined;
  return cut.length > 120 ? cut.slice(0, 120) : cut;
}

/** Citations written in the visible answer. Unsafe paths and revisions are omitted. */
export function citationsIn(text: string): FoundCitation[] {
  const found: FoundCitation[] = [];
  let previousEnd = 0;
  for (const match of text.matchAll(CITE)) {
    const start = match.index;
    if (start === undefined || start < previousEnd) continue;
    const quoted = match[1];
    const leading = Math.max(previousEnd, text.lastIndexOf("\n", start - 1) + 1);
    let end = start + match[0].length;
    previousEnd = end;
    if (quoted === undefined &&
        (AMBIGUOUS_ROOT.test(match[2]) || EARLIER_ROOT.test(text.slice(leading, start)))) continue;
    const path = safeWikiPath(quoted ?? match[2].replace(/\/+$/, ""));
    const revision = safeRevision(match[3]);
    if (!path || !revision) continue;
    const rest = text.slice(end);
    const sectionMatch = /^[ \t]+#([^\n]+)/.exec(rest);
    const pageMatch = sectionMatch
      ? /[ \t]+page[ \t]+(\d{1,6})[.,;:]?[ \t]*$/.exec(sectionMatch[1])
      : /^[ \t]+page[ \t]+(\d{1,6})\b/.exec(rest);
    const section = cleanSection(sectionMatch?.[1].slice(0, pageMatch?.index));
    const page = pageMatch ? Number(pageMatch[1]) : undefined;
    end += (sectionMatch?.[0] ?? pageMatch?.[0] ?? "").length;
    if (page !== undefined && (page < 1 || page > 999999)) continue;
    previousEnd = end;
    found.push({
      start,
      end,
      label: text.slice(start, end).trim(),
      citation: { path, revision, ...(section ? { section } : {}), ...(page ? { page } : {}) },
    });
  }
  return found;
}

export function sharedCollectionCitations(text: string): { root: string; citations: CorrectionCitation[] } | { error: string } {
  const citations = citationsIn(text).map((item) => item.citation);
  if (citations.length === 0) return { error: "The visible answer cites no shared-collection revision." };
  // Hosted SHA-256 revisions are valid links, but the hosted Wiki does not
  // implement the native correction endpoint or its revision workflow.
  if (citations.some(({ revision }) => revision.length === 64)) {
    return { error: "Reporting corrections for hosted Wiki revisions is unavailable." };
  }
  let root: string | null = null;
  for (const cite of citations) {
    const collection = collectionRoot(cite.path);
    if (!collection || !(cite.path === collection || cite.path.startsWith(`${collection}/`))) {
      return { error: "A cited path is outside a shared collection." };
    }
    if (root && root !== collection) return { error: "Cited sources belong to more than one collection." };
    root = collection;
  }
  return root ? { root, citations } : { error: "A cited path is outside a shared collection." };
}

export function citationSpans(text: string): FoundCitation[] {
  return citationsIn(text);
}

/**
 * CAD-1915: the in-app href for a link written inside the wiki page at
 * `pagePath`. The target resolves like a browser would against the page's
 * own URL — `./`, `../`, encoded dot segments and backslashes included — and
 * is a wiki link only when the result stays on the board under `/wiki/`; its
 * query (`?at=` revision, section, page) and fragment are kept. Anything else
 * (a scheme, another host, a bare fragment, a climb out of `/wiki/`) returns
 * null, so the caller keeps its safe external-link handling.
 */
export function wikiLinkHref(pagePath: string, href: string): string | null {
  if (!href || href.startsWith("#") || /^[a-z][a-z0-9+.-]*:/i.test(href)) return null;
  let url: URL;
  try {
    url = new URL(href, `${WIKI_BASE}/wiki/${splitPath(pagePath).map(encodeURIComponent).join("/")}`);
  } catch {
    return null;
  }
  if (url.origin !== WIKI_BASE) return null;
  const tail = url.pathname === "/wiki" ? "" : url.pathname.startsWith("/wiki/") ? url.pathname.slice(6) : null;
  if (tail === null) return null;
  for (const segment of tail.split("/")) {
    let decoded: string;
    try { decoded = decodeURIComponent(segment); } catch { return null; }
    // A segment that decodes to a separator or a control character is not a store path.
    if (/[/\\\u0000-\u001f\u007f]/.test(decoded)) return null;
  }
  return (tail === "" || tail === "/" ? "/wiki" : url.pathname) + url.search + url.hash;
}

/**
 * CAD-1915: a page's leading YAML-style frontmatter block (`---` … `---`),
 * allowed after leading HTML comments and blank lines, split from the body as
 * `key: value` pairs for a metadata line. Only the leading block is read; the
 * stored text is never changed, and a body without one is returned as is.
 */
export function splitFrontmatter(text: string): { meta: [string, string][]; body: string } {
  const lead = /^(?:\s*<!--[\s\S]*?-->)*\s*/.exec(text)?.[0] ?? "";
  const rest = text.slice(lead.length);
  const block = /^---[ \t]*\r?\n([\s\S]*?)\r?\n---[ \t]*(?:\r?\n|$)/.exec(rest);
  if (!block) return { meta: [], body: text };
  const meta: [string, string][] = [];
  for (const line of block[1].split(/\r?\n/)) {
    const pair = /^([A-Za-z0-9_-]+)\s*:\s*(.*)$/.exec(line.trim());
    if (pair) {
      meta.push([pair[1], pair[2].replace(/^(["'])(.*)\1$/, "$2")]);
      continue;
    }
    // A YAML list under a key: its items join that key's value.
    const item = /^-\s+(.+)$/.exec(line.trim());
    const last = meta[meta.length - 1];
    if (item && last) last[1] = last[1] ? `${last[1]}, ${item[1]}` : item[1];
  }
  if (meta.length === 0) return { meta, body: text };
  return { meta, body: lead + rest.slice(block[0].length) };
}
