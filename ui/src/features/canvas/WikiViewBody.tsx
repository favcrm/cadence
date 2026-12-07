import { useCallback, useContext, useEffect, useMemo, useState, type FormEvent, type MouseEvent } from "react";
import { fmtBytes } from "../../lib/fmt";
import { useTranslate } from "../../lib/locale";
import { onPrivateReadsPaused, privateReadsAllowed } from "../../lib/privateSession";
import { navigate } from "../../lib/useLocation";
import { IconCheck, IconClose, IconEdit, IconFolder, IconLock, IconSearch, IconWarning, IconWiki } from "../../ui/icons";
import { WriteGate } from "../auth/WriteGate";
import { composerDraftState, requestComposerFocus, setComposerRefs } from "../app-shell/chat/composerStore";
import { wiki, wikiBlob, WikiError, type WikiEntry, type WikiListing, type WikiPage, type WikiSearchResponse } from "../wiki/api";
import { safeWikiPath, wikiRevisionHref } from "../wiki/citations";
import { relTime } from "../wiki/history";
import { statusText, whoLabel } from "../wiki/hosted";
import { readRevision } from "../wiki/knowledge";
import { baseName, breadcrumbs, encodePath, parentPath } from "../wiki/paths";
import { extOf, kindLabel, previewKind, type PreviewKind } from "../wiki/preview";
import { filterHits, groupHits, snippetParts, TYPE_FILTERS, type SearchResult, type TypeFilter } from "../wiki/search";
import { KindIcon, useWikiBlobSource } from "../wiki/shared";
import WikiReader from "../wiki/WikiReader";
import WikiSourcePreview from "../wiki/WikiSourcePreview";
import { makeWikiRef } from "./askRefs";
import { updateWikiView } from "./canvasStore";
import PdfDocumentView from "./PdfDocumentView";
import {
  classifyWikiAccessError,
  normalizeWikiFilter,
  shortWikiRev,
  type WikiAccessErrorKind,
  type WikiSearchDrillContext,
  type WikiViewRef,
} from "./wikiView";

export interface WikiViewBodyProps {
  tabId: string;
  view: WikiViewRef;
  composerKey: string | null;
  sheet: boolean;
  expanded: boolean;
  canExpand: boolean;
  onExpand: () => void;
  onClose: () => void;
  onPaneClose?: () => void;
}

type BlobState =
  | { kind: "idle" }
  | { kind: "loading" }
  | { kind: "pdf"; bytes: ArrayBuffer; downloadUrl: string }
  | { kind: "media"; url: string; previewKind: "image" | "video" }
  | { kind: "download"; mime?: string | null; size?: number }
  | { kind: "error"; access: WikiAccessErrorKind; message: string };

type FileLoadState =
  | { state: "paused" }
  | { state: "loading" }
  | { state: "folder"; listing: WikiListing }
  | { state: "text"; page: WikiPage; listing?: WikiListing; kind: "md" | "json" | "text" }
  | { state: "binary"; listing: WikiListing; kind: PreviewKind }
  | { state: "error"; access: WikiAccessErrorKind; message: string };

const TEXT_SOURCE_EXT = new Set(["md", "mdx", "markdown", "json", "txt", "log", "yaml", "yml", "toml", "csv", "ts", "tsx", "js", "jsx", "css", "sql", "sh", "py"]);
const NEVER_INLINE_EXT = new Set(["svg", "svgz", "html", "htm", "xhtml", "xml", "mhtml"]);

function isNeverInline(path: string, mime?: string | null): boolean {
  const ext = extOf(path);
  const type = (mime ?? "").toLowerCase();
  return NEVER_INLINE_EXT.has(ext) || type.includes("svg") || type.includes("html") || type.includes("xml");
}

function classifyTextMode(path: string, listing: WikiListing): "md" | "json" | "text" | null {
  if (isNeverInline(path, listing.mime)) return null;
  const pKind = previewKind(path, listing.mime);
  if (pKind === "image" || pKind === "video" || pKind === "pdf") return null;
  const ext = extOf(path);
  if (ext === "json") return "json";
  if (ext === "md" || ext === "mdx" || ext === "markdown") return "md";
  if (listing.kind === "page" && !TEXT_SOURCE_EXT.has(ext)) return "md";
  if (TEXT_SOURCE_EXT.has(ext) || listing.mime?.startsWith("text/")) return "text";
  if (listing.kind === "page") return "md";
  return null;
}

const MAX_STEPPER_HITS = 25;

const FILTER_LABELS: Record<TypeFilter, string> = {
  all: "All",
  pages: "Wiki pages",
  images: "Images",
  video: "Video",
  pdf: "PDF",
};

function fullWikiHrefFor(view: WikiViewRef): string {
  const path = view.path ?? "";
  if (view.mode === "search") {
    const params = new URLSearchParams();
    if (view.query) params.set("q", view.query);
    if (view.filter && view.filter !== "all") params.set("type", view.filter);
    if (view.scope) params.set("path", view.scope);
    const qs = params.toString();
    return qs ? `/wiki/search?${qs}` : "/wiki/search";
  }
  if (view.mode === "file" && view.rev) {
    return wikiRevisionHref(path, {
      at: view.rev,
      section: view.section ?? undefined,
      page: view.page ?? undefined,
    });
  }
  if (!path) return "/wiki";
  const base = `/wiki/${encodePath(path)}`;
  return view.mode === "file" && view.section ? `${base}#${encodeURIComponent(view.section)}` : base;
}

function addWikiCitation(composerKey: string | null, path: string, title?: string, rev?: string | null): void {
  if (!path) return;
  const target = composerKey ?? "home";
  const nextRef = makeWikiRef({ path, title: title ?? baseName(path), rev });
  const prev = composerDraftState(target).refs;
  const deduped = prev.filter((r) => !(r.kind === nextRef.kind && r.id === nextRef.id));
  setComposerRefs(target, [...deduped, nextRef]);
  requestComposerFocus(target);
}

function parseInternalWikiHref(href: string): { path: string; section?: string } | null {
  if (!href.startsWith("/wiki")) return null;
  if (href === "/wiki" || href === "/wiki/") return null;
  const hashIdx = href.indexOf("#");
  const rawSection = hashIdx >= 0 ? decodeURIComponent(href.slice(hashIdx + 1)) : undefined;
  const withoutHash = hashIdx >= 0 ? href.slice(0, hashIdx) : href;
  const queryIdx = withoutHash.indexOf("?");
  const rawPathname = queryIdx >= 0 ? withoutHash.slice(0, queryIdx) : withoutHash;
  if (!rawPathname.startsWith("/wiki/")) return null;
  const rawPath = decodeURIComponent(rawPathname.slice("/wiki/".length));
  const safe = safeWikiPath(rawPath);
  if (!safe) return null;
  return { path: safe, section: rawSection || undefined };
}

function triggerBlobDownload(blob: Blob, filename: string): void {
  const url = URL.createObjectURL(blob);
  const a = document.createElement("a");
  a.href = url;
  a.download = filename;
  a.rel = "noopener";
  document.body.appendChild(a);
  a.click();
  a.remove();
  window.setTimeout(() => URL.revokeObjectURL(url), 1000);
}

export default function WikiViewBody({
  tabId,
  view,
  composerKey,
  sheet,
  expanded,
  canExpand,
  onExpand,
  onClose,
  onPaneClose,
}: WikiViewBodyProps) {
  const t = useTranslate();
  const [paused, setPaused] = useState(() => !privateReadsAllowed());
  const [citedFeedback, setCitedFeedback] = useState(false);

  useEffect(() => {
    const sync = () => setPaused(!privateReadsAllowed());
    sync();
    return onPrivateReadsPaused(sync);
  }, []);

  const viewPath = view.path ?? "";

  const citeCurrent = useCallback(() => {
    if (view.mode === "search" || !viewPath) return;
    addWikiCitation(composerKey, viewPath, view.title ?? baseName(viewPath), view.mode === "file" ? view.rev : undefined);
    setCitedFeedback(true);
    window.setTimeout(() => setCitedFeedback(false), 1800);
  }, [composerKey, view, viewPath]);

  const openStandaloneHref = fullWikiHrefFor(view);

  return (
    <div className="cv-board-wrap cv-wiki-wrap" data-wiki-view={view.mode}>
      <div className="cv-doc-crumb-row cv-wiki-crumb-row">
        <div className="cv-doc-crumb">
          {sheet ? (
            <button type="button" className="btn btn-ghost cv-wiki-backbtn" onClick={onClose}>
              ← {t("Back to chat")}
            </button>
          ) : null}
          {view.mode === "search" ? (
            <span className="cv-wiki-headtitle">
              <IconSearch size={14} />
              <strong>{t("Wiki search")}</strong>
              {view.scope ? <span className="cv-wiki-scopechip mono">{view.scope}</span> : null}
            </span>
          ) : (
            <nav className="cv-wiki-crumbs" aria-label={t("Wiki path")}>
              <button
                type="button"
                className="cv-wiki-crumb"
                onClick={() => updateWikiView(tabId, { mode: "folder", path: "", title: t("Wiki") })}
              >
                <IconWiki size={13} />
                <span>{t("Wiki")}</span>
              </button>
              {breadcrumbs(viewPath).map((crumb, idx, all) => {
                const isLast = idx === all.length - 1;
                const openAsFolder = !isLast || view.mode === "folder";
                return (
                  <span key={crumb.path} className="cv-wiki-crumbsep">
                    <span aria-hidden>/</span>
                    {isLast && view.mode === "file" ? (
                      <span className="cv-wiki-crumblast" title={crumb.path}>{crumb.name}</span>
                    ) : (
                      <button
                        type="button"
                        className="cv-wiki-crumb"
                        onClick={() =>
                          updateWikiView(tabId, {
                            mode: openAsFolder ? "folder" : "file",
                            path: crumb.path,
                            title: crumb.name,
                          })
                        }
                      >
                        {crumb.name}
                      </button>
                    )}
                  </span>
                );
              })}
            </nav>
          )}
        </div>
        <div className="cv-doc-actions">
          {view.mode !== "search" && viewPath ? (
            <button
              type="button"
              className="btn btn-ghost"
              onClick={citeCurrent}
              title={t("Cite in chat")}
            >
              {citedFeedback ? <><IconCheck size={12} /> {t("Cited")}</> : t("Cite in chat")}
            </button>
          ) : null}
          <button
            type="button"
            className="btn btn-ghost"
            onClick={() => navigate(openStandaloneHref)}
            title={t("Open in Wiki")}
          >
            {t("Open in Wiki")} ↗
          </button>
          {!sheet ? (
            <>
              <button
                type="button"
                className="cv-iconbtn"
                onClick={onExpand}
                disabled={!canExpand}
                aria-pressed={expanded}
                aria-label={t(expanded ? "Collapse canvas" : "Expand canvas")}
                title={t(expanded ? "Collapse canvas" : "Expand canvas")}
              >
                <svg viewBox="0 0 24 24" width="14" height="14" fill="none" stroke="currentColor" strokeWidth="1.8" strokeLinecap="round" strokeLinejoin="round" aria-hidden>
                  {expanded ? <path d="M9 4v5H4M15 4v5h5M9 20v-5H4M15 20v-5h5" /> : <path d="M4 9V4h5M20 9V4h-5M4 15v5h5M20 15v5h-5" />}
                </svg>
              </button>
              <button
                type="button"
                className="cv-iconbtn"
                onClick={onPaneClose ?? onClose}
                aria-label={t(onPaneClose ? "Close pane" : "Close canvas")}
              >
                <IconClose size={12} />
              </button>
            </>
          ) : null}
        </div>
      </div>

      <div className="cv-body cv-doc-scroll cv-wiki-scroll" data-canvas-body>
        {view.mode === "search" ? (
          <WikiSearchPane tabId={tabId} view={view} paused={paused} />
        ) : view.mode === "folder" ? (
          <WikiFolderPane tabId={tabId} view={view} paused={paused} />
        ) : (
          <WikiFilePane tabId={tabId} view={view} paused={paused} />
        )}
      </div>
    </div>
  );
}

function WikiSearchPane({
  tabId,
  view,
  paused,
}: {
  tabId: string;
  view: WikiViewRef;
  paused: boolean;
}) {
  const t = useTranslate();
  const query = view.query ?? "";
  const filter = normalizeWikiFilter(view.filter);
  const [draftQuery, setDraftQuery] = useState(query);
  const [roots, setRoots] = useState<WikiEntry[]>([]);
  const [status, setStatus] = useState<"idle" | "paused" | "loading" | "done" | "error">("idle");
  const [errorMsg, setErrorMsg] = useState("");
  const [errorAccess, setErrorAccess] = useState<WikiAccessErrorKind | null>(null);
  const [response, setResponse] = useState<WikiSearchResponse | null>(null);

  useEffect(() => {
    setDraftQuery(query);
  }, [query]);

  useEffect(() => {
    if (paused || !privateReadsAllowed()) return;
    let alive = true;
    wiki
      .ls("")
      .then((listing) => {
        if (alive) setRoots((listing.entries ?? []).filter((e) => e.kind === "dir"));
      })
      .catch(() => {
        if (alive) setRoots([]);
      });
    return () => {
      alive = false;
    };
  }, [paused]);

  useEffect(() => {
    const trimmed = query.trim();
    if (paused || !privateReadsAllowed()) {
      setStatus("paused");
      return;
    }
    if (!trimmed) {
      setStatus("idle");
      setResponse(null);
      return;
    }
    let alive = true;
    setStatus("loading");
    setErrorAccess(null);
    const apiType = filter !== "all" ? filter : undefined;
    wiki
      .search(trimmed, apiType, view.scope)
      .then((res) => {
        if (!alive) return;
        setResponse(res);
        setStatus("done");
      })
      .catch((err: unknown) => {
        if (!alive) return;
        setErrorAccess(classifyWikiAccessError(err, view.scope ?? ""));
        setErrorMsg(err instanceof Error ? err.message : String(err));
        setStatus("error");
      });
    return () => {
      alive = false;
    };
  }, [query, filter, view.scope, paused]);

  const grouped = useMemo(() => {
    const raw = response?.hits ?? response?.results ?? [];
    return groupHits(filterHits(raw, filter));
  }, [response, filter]);

  const submitSearch = (e: FormEvent) => {
    e.preventDefault();
    const nextQ = draftQuery.trim();
    updateWikiView(tabId, {
      mode: "search",
      query: nextQ,
      scope: view.scope,
      filter,
      title: nextQ ? `“${nextQ}”` : t("Wiki search"),
    });
  };

  const openHit = (hit: SearchResult) => {
    const drill: WikiSearchDrillContext = {
      query,
      scope: view.scope,
      filter,
      partial: response?.partial,
      paths: grouped.slice(0, MAX_STEPPER_HITS).map((item) => item.path),
    };
    updateWikiView(tabId, {
      mode: "file",
      path: hit.path,
      title: baseName(hit.path),
      fromSearch: drill,
    });
  };

  return (
    <div className="cv-wiki-searchpane">
      <form className="cv-wiki-searchform" noValidate onSubmit={submitSearch}>
        <label className="cv-wiki-searchbox">
          <IconSearch size={14} />
          <input
            type="search"
            value={draftQuery}
            onChange={(e) => setDraftQuery(e.target.value)}
            placeholder={t("Search wiki pages, PDFs, folders…")}
            aria-label={t("Search wiki")}
          />
        </label>
        <select
          className="cv-wiki-scopeselect"
          aria-label={t("Search scope")}
          value={view.scope ?? ""}
          onChange={(e) =>
            updateWikiView(tabId, {
              mode: "search",
              query: draftQuery.trim(),
              scope: e.target.value || undefined,
              filter,
              title: draftQuery.trim() ? `“${draftQuery.trim()}”` : t("Wiki search"),
            })
          }
        >
          <option value="">{t("All Wiki")}</option>
          {view.scope && !roots.some((r) => r.path === view.scope) ? (
            <option value={view.scope}>{view.scope}</option>
          ) : null}
          {roots.map((r) => (
            <option key={r.path} value={r.path}>{r.path}</option>
          ))}
        </select>
        <button type="submit" className="btn btn-primary">{t("Search")}</button>
      </form>

      <div className="cv-wiki-filterrow" role="tablist" aria-label={t("File type filter")}>
        {TYPE_FILTERS.map((kind) => (
          <button
            key={kind}
            type="button"
            role="tab"
            aria-selected={filter === kind}
            className={`cv-wiki-filterpill${filter === kind ? " is-active" : ""}`}
            onClick={() =>
              updateWikiView(tabId, {
                mode: "search",
                query,
                scope: view.scope,
                filter: kind,
                title: view.title,
              })
            }
          >
            {t(FILTER_LABELS[kind])}
          </button>
        ))}
      </div>

      {status === "paused" ? (
        <div className="cv-wiki-notice">
          <IconLock size={14} />
          <span>{t("Sign in to search private wiki content.")}</span>
        </div>
      ) : status === "loading" ? (
        <div className="cv-wiki-loading">{t("Searching wiki…")}</div>
      ) : status === "error" ? (
        <div className="cv-wiki-notice" data-warn>
          <IconWarning size={14} />
          <span>
            {errorAccess === "denied"
              ? t("You don't have read access to search this wiki scope.")
              : errorMsg}
          </span>
        </div>
      ) : status === "idle" ? (
        <div className="cv-wiki-roots">
          <h3 className="cv-wiki-sectionhead">{t("Wiki spaces")}</h3>
          {roots.length > 0 ? (
            <ul className="cv-wiki-rootlist">
              {roots.map((root) => (
                <li key={root.path}>
                  <button
                    type="button"
                    className="wikihit-row"
                    onClick={() => updateWikiView(tabId, { mode: "folder", path: root.path, title: root.name })}
                  >
                    <span className="cv-wiki-entryleft">
                      <IconFolder size={14} />
                      <span className="wikihit-title">{root.name}</span>
                    </span>
                    <span className="wikihit-meta mono">{root.path}</span>
                  </button>
                </li>
              ))}
            </ul>
          ) : (
            <p className="cv-wiki-muted">{t("Enter keywords above to search across accessible wiki files and folders.")}</p>
          )}
        </div>
      ) : (
        <div className="cv-wiki-results">
          {response?.partial ? (
            <div className="cv-wiki-notice" data-warn>
              <IconWarning size={14} />
              <span>{t("No file matched every term; showing partial matches.")}</span>
            </div>
          ) : null}
          <div className="cv-wiki-resultmeta num">
            {grouped.length === 0
              ? t("No matching files found.")
              : t("{n} files matched").replace("{n}", String(grouped.length))}
          </div>
          <ul className="cv-wiki-hitlist">
            {grouped.map((hit) => {
              const first = hit.matches[0];
              const parts = first ? snippetParts(first.snippet, query) : [];
              return (
                <li key={hit.path}>
                  <button type="button" className="cv-wiki-hitcard" onClick={() => openHit(hit)}>
                    <div className="wikihit-top">
                      <KindIcon kind={first?.kind === "file" ? "file" : "page"} size={14} />
                      <span className="wikihit-title">{hit.name || baseName(hit.path)}</span>
                      <span className="wikihit-path mono">{hit.path}</span>
                      {typeof first?.line === "number" ? (
                        <span className="wikihit-count num">L{first.line}</span>
                      ) : null}
                      {hit.matches.length > 1 ? (
                        <span className="wikihit-count num">
                          {t("{n} matches").replace("{n}", String(hit.matches.length))}
                        </span>
                      ) : null}
                    </div>
                    {parts.length > 0 ? (
                      <p className="wikihit-snippet">
                        {parts.map((part, idx) =>
                          part.mark ? <mark key={idx}>{part.text}</mark> : <span key={idx}>{part.text}</span>,
                        )}
                      </p>
                    ) : null}
                  </button>
                </li>
              );
            })}
          </ul>
        </div>
      )}
    </div>
  );
}

function WikiFolderPane({
  tabId,
  view,
  paused,
}: {
  tabId: string;
  view: WikiViewRef;
  paused: boolean;
}) {
  const t = useTranslate();
  const folderPath = view.path ?? "";
  const [state, setState] = useState<{
    status: "paused" | "loading" | "ready" | "error";
    listing?: WikiListing;
    access?: WikiAccessErrorKind;
    message?: string;
  }>({ status: paused ? "paused" : "loading" });

  useEffect(() => {
    if (paused || !privateReadsAllowed()) {
      setState({ status: "paused" });
      return;
    }
    let alive = true;
    setState({ status: "loading" });
    wiki
      .ls(folderPath)
      .then((listing) => {
        if (!alive) return;
        if (listing.kind && listing.kind !== "dir") {
          updateWikiView(tabId, { mode: "file", path: folderPath, title: baseName(folderPath) });
          return;
        }
        setState({ status: "ready", listing });
      })
      .catch((err: unknown) => {
        if (!alive) return;
        setState({
          status: "error",
          access: classifyWikiAccessError(err, folderPath),
          message: err instanceof Error ? err.message : String(err),
        });
      });
    return () => {
      alive = false;
    };
  }, [tabId, folderPath, paused]);

  if (state.status === "paused") {
    return (
      <div className="cv-wiki-notice">
        <IconLock size={14} />
        <span>{t("Sign in to browse this wiki folder.")}</span>
      </div>
    );
  }
  if (state.status === "loading") {
    return <div className="cv-wiki-loading">{t("Loading folder…")}</div>;
  }
  if (state.status === "error") {
    return (
      <div className="cv-wiki-notice" data-warn>
        <IconWarning size={14} />
        <div className="cv-wiki-errorstack">
          <p>
            {state.access === "denied"
              ? t("You don't have read access to this folder.")
              : state.access === "missing"
                ? t("This wiki folder does not exist or was removed.")
                : state.message}
          </p>
          <button
            type="button"
            className="btn btn-ghost"
            onClick={() => updateWikiView(tabId, { mode: "search", query: baseName(folderPath), title: t("Wiki search") })}
          >
            {t("Search similar in Wiki")}
          </button>
        </div>
      </div>
    );
  }

  const listing = state.listing!;
  const entries = listing.entries ?? [];
  const upPath = folderPath ? parentPath(folderPath) : null;

  return (
    <div className="cv-wiki-folderpane">
      <div className="cv-wiki-folderbar">
        <span className="cv-wiki-badge">
          {listing.locked || listing.writable === false ? (
            <><IconLock size={11} /> {t("Read-only")}</>
          ) : (
            t("Writable")
          )}
        </span>
        <span className="cv-wiki-muted num">{t("{n} items").replace("{n}", String(entries.length))}</span>
        <span className="cv-gap" />
        <button
          type="button"
          className="btn btn-ghost"
          onClick={() =>
            updateWikiView(tabId, {
              mode: "search",
              query: "",
              scope: folderPath || undefined,
              title: folderPath ? `Search ${baseName(folderPath)}` : t("Wiki search"),
            })
          }
        >
          <IconSearch size={13} /> {folderPath ? t("Search this folder") : t("Search wiki")}
        </button>
      </div>

      {upPath !== null || entries.length > 0 ? (
        <ul className="cv-wiki-entrylist" aria-label={t("Folder contents")}>
          {upPath !== null ? (
            <li key="..">
              <button
                type="button"
                className="cv-wiki-entryrow cv-wiki-uprow"
                data-wiki-up=""
                aria-label={upPath ? t("Up to {path}").replace("{path}", upPath) : t("Up to Wiki")}
                onClick={() =>
                  updateWikiView(tabId, {
                    mode: "folder",
                    path: upPath,
                    title: upPath ? `${baseName(upPath)}/` : t("Wiki"),
                  })
                }
              >
                <span className="cv-wiki-entryleft">
                  <svg
                    viewBox="0 0 16 16"
                    width="14"
                    height="14"
                    fill="none"
                    stroke="currentColor"
                    strokeWidth="1.6"
                    strokeLinecap="round"
                    strokeLinejoin="round"
                    aria-hidden
                  >
                    <path d="M6.5 3.5 3 7l3.5 3.5" />
                    <path d="M3 7h6.5a3.5 3.5 0 0 1 3.5 3.5V12" />
                  </svg>
                  <span className="cv-wiki-entryname">..</span>
                </span>
                <span className="cv-wiki-entrymeta">{upPath || t("Wiki")}</span>
              </button>
            </li>
          ) : null}
          {entries.map((entry) => (
            <li key={entry.path}>
              <button
                type="button"
                className="cv-wiki-entryrow"
                onClick={() =>
                  updateWikiView(tabId, {
                    mode: entry.kind === "dir" ? "folder" : "file",
                    path: entry.path,
                    title: entry.kind === "dir" ? `${entry.name}/` : entry.name,
                  })
                }
              >
                <span className="cv-wiki-entryleft">
                  <KindIcon kind={entry.kind} size={14} />
                  <span className="cv-wiki-entryname">{entry.name}</span>
                  {entry.locked ? <IconLock size={11} /> : null}
                </span>
                <span className="cv-wiki-entrymeta num">
                  {typeof entry.size === "number" ? <span>{fmtBytes(entry.size)}</span> : null}
                  {entry.mtime ? <span>{relTime(entry.mtime)}</span> : null}
                </span>
              </button>
            </li>
          ))}
        </ul>
      ) : null}

      {entries.length === 0 ? (
        <p className="cv-wiki-empty">{t("This folder is empty.")}</p>
      ) : null}
    </div>
  );
}

function WikiFilePane({
  tabId,
  view,
  paused,
}: {
  tabId: string;
  view: WikiViewRef;
  paused: boolean;
}) {
  const t = useTranslate();
  const writeGate = useContext(WriteGate);
  const filePath = view.path ?? "";
  const [fileLoad, setFileLoad] = useState<FileLoadState>({ state: paused ? "paused" : "loading" });
  const [blobState, setBlobState] = useState<BlobState>({ kind: "idle" });
  const [editing, setEditing] = useState(false);
  const [draft, setDraft] = useState("");
  const [saving, setSaving] = useState(false);
  const [saveError, setSaveError] = useState<string | null>(null);
  const [conflict, setConflict] = useState(false);
  const [reloadNonce, setReloadNonce] = useState(0);

  const drill = view.fromSearch ?? null;
  const drillPaths = drill?.paths ?? [];
  const currentDrillIndex = drillPaths.findIndex((p) => p === filePath);

  const backToSearch = useCallback(() => {
    if (!drill) return;
    updateWikiView(tabId, {
      mode: "search",
      query: drill.query,
      scope: drill.scope,
      filter: drill.filter,
      title: drill.query ? `“${drill.query}”` : t("Wiki search"),
      fromSearch: null,
    });
  }, [drill, tabId, t]);

  useEffect(() => {
    if (!drill || editing) return;
    const onKeyDown = (e: KeyboardEvent) => {
      if (e.key !== "Escape") return;
      const target = e.target as HTMLElement | null;
      if (target && (target.tagName === "INPUT" || target.tagName === "TEXTAREA" || target.isContentEditable)) return;
      e.preventDefault();
      e.stopPropagation();
      backToSearch();
    };
    window.addEventListener("keydown", onKeyDown, true);
    return () => window.removeEventListener("keydown", onKeyDown, true);
  }, [drill, editing, backToSearch]);

  useEffect(() => {
    setEditing(false);
    setSaveError(null);
    setConflict(false);
    if (paused || !privateReadsAllowed()) {
      setFileLoad({ state: "paused" });
      return;
    }
    let alive = true;
    setFileLoad({ state: "loading" });

    (async () => {
      if (view.rev) {
        const page = await readRevision(filePath, view.rev);
        if (!alive) return;
        const ext = extOf(filePath);
        const textMode: "md" | "json" | "text" =
          ext === "json"
            ? "json"
            : ext === "md" || ext === "mdx" || ext === "markdown" || page.kind === "page"
              ? "md"
              : "text";
        setFileLoad({ state: "text", page, kind: textMode });
        return;
      }
      const listing = await wiki.ls(filePath);
      if (!alive) return;
      if (listing.kind === "dir") {
        setFileLoad({ state: "folder", listing });
        return;
      }
      const textMode = classifyTextMode(filePath, listing);
      if (textMode) {
        const page = await wiki.file(filePath);
        if (!alive) return;
        setFileLoad({ state: "text", page, listing, kind: textMode });
      } else {
        setFileLoad({ state: "binary", listing, kind: previewKind(filePath, listing.mime) });
      }
    })().catch((err: unknown) => {
      if (!alive) return;
      setFileLoad({
        state: "error",
        access: classifyWikiAccessError(err, filePath),
        message: err instanceof Error ? err.message : String(err),
      });
    });

    return () => {
      alive = false;
    };
  }, [filePath, view.rev, paused, reloadNonce]);

  useEffect(() => {
    if (fileLoad.state !== "binary" || fileLoad.kind === "image") {
      setBlobState({ kind: "idle" });
      return;
    }
    if (fileLoad.kind !== "pdf" && fileLoad.kind !== "video") {
      setBlobState({
        kind: "download",
        mime: fileLoad.listing.mime,
        size: fileLoad.listing.size,
      });
      return;
    }

    const mediaKind = fileLoad.kind;
    const ac = new AbortController();
    let objectUrl: string | null = null;
    setBlobState({ kind: "loading" });

    wikiBlob(filePath, ac.signal)
      .then(async (blob) => {
        if (ac.signal.aborted) return;
        if (mediaKind === "pdf") {
          const bytes = await blob.arrayBuffer();
          if (ac.signal.aborted) return;
          objectUrl = URL.createObjectURL(blob);
          setBlobState({ kind: "pdf", bytes, downloadUrl: objectUrl });
        } else {
          objectUrl = URL.createObjectURL(blob);
          setBlobState({ kind: "media", url: objectUrl, previewKind: mediaKind });
        }
      })
      .catch((err: unknown) => {
        if (ac.signal.aborted) return;
        setBlobState({
          kind: "error",
          access: classifyWikiAccessError(err, filePath),
          message: err instanceof Error ? err.message : String(err),
        });
      });

    return () => {
      ac.abort();
      if (objectUrl) URL.revokeObjectURL(objectUrl);
    };
  }, [fileLoad, filePath]);

  const handleReaderClick = (e: MouseEvent<HTMLDivElement>) => {
    if (e.metaKey || e.ctrlKey || e.shiftKey || e.altKey || e.button !== 0) return;
    const anchor = (e.target as HTMLElement | null)?.closest("a[href]");
    if (!(anchor instanceof HTMLAnchorElement)) return;
    const href = anchor.getAttribute("href");
    if (!href) return;
    const internal = parseInternalWikiHref(href);
    if (!internal) return;
    e.preventDefault();
    e.stopPropagation();
    updateWikiView(tabId, {
      mode: "file",
      path: internal.path,
      title: baseName(internal.path),
      rev: null,
      section: internal.section,
      fromSearch: drill,
    });
  };

  const canQuickEdit =
    fileLoad.state === "text" &&
    !view.rev &&
    writeGate === null &&
    !fileLoad.listing?.locked &&
    fileLoad.listing?.writable !== false &&
    !fileLoad.page.historical;

  const startEdit = () => {
    if (fileLoad.state !== "text") return;
    setDraft(fileLoad.page.text ?? "");
    setSaveError(null);
    setConflict(false);
    setEditing(true);
  };

  const saveEdit = async () => {
    if (fileLoad.state !== "text") return;
    setSaving(true);
    setSaveError(null);
    setConflict(false);
    const ifRev = fileLoad.page.rev ?? fileLoad.listing?.rev ?? "";
    try {
      const saved = await wiki.save(filePath, draft, ifRev);
      setFileLoad({
        ...fileLoad,
        page: { ...fileLoad.page, ...saved, text: saved.text ?? draft },
      });
      setEditing(false);
    } catch (err: unknown) {
      if (err instanceof WikiError && (err.status === 409 || err.code === "conflict")) {
        setConflict(true);
        setSaveError(t("This page changed since you opened it. Reload latest before saving."));
      } else {
        setSaveError(err instanceof Error ? err.message : String(err));
      }
    } finally {
      setSaving(false);
    }
  };

  const stepSearch = (delta: number) => {
    if (!drill || currentDrillIndex < 0) return;
    const targetPath = drillPaths[currentDrillIndex + delta];
    if (!targetPath) return;
    updateWikiView(tabId, {
      mode: "file",
      path: targetPath,
      title: baseName(targetPath),
      fromSearch: drill,
    });
  };

  return (
    <div className="cv-wiki-filepane">
      {drill ? (
        <div className="cv-queue-stepper cv-wiki-drillbar">
          <button type="button" className="btn btn-ghost" onClick={backToSearch}>
            ← {t("{n} results").replace("{n}", String(drillPaths.length))}
            {drill.query ? ` · “${drill.query}”` : ""}
          </button>
          <span className="cv-gap" />
          {currentDrillIndex >= 0 ? (
            <div className="cv-wiki-stepgroup">
              <span className="cv-wiki-stepcount num">
                {currentDrillIndex + 1} / {drillPaths.length}
              </span>
              <button
                type="button"
                className="btn btn-ghost"
                disabled={currentDrillIndex <= 0}
                onClick={() => stepSearch(-1)}
              >
                {t("Prev")}
              </button>
              <button
                type="button"
                className="btn btn-ghost"
                disabled={currentDrillIndex >= drillPaths.length - 1}
                onClick={() => stepSearch(1)}
              >
                {t("Next")}
              </button>
            </div>
          ) : null}
        </div>
      ) : null}

      {view.rev ? (
        <div className="cv-wiki-notice">
          <span>
            {t("Viewing pinned revision")} <code className="mono">{shortWikiRev(view.rev)}</code>
          </span>
          <span className="cv-gap" />
          <button
            type="button"
            className="btn btn-ghost"
            onClick={() =>
              updateWikiView(tabId, {
                mode: "file",
                path: filePath,
                title: view.title,
                rev: null,
                section: view.section,
                fromSearch: drill,
              })
            }
          >
            {t("Open latest")}
          </button>
        </div>
      ) : null}

      {fileLoad.state === "paused" ? (
        <div className="cv-wiki-notice">
          <IconLock size={14} />
          <span>{t("Sign in to read this wiki file.")}</span>
        </div>
      ) : fileLoad.state === "loading" ? (
        <div className="cv-wiki-loading">{t("Loading wiki file…")}</div>
      ) : fileLoad.state === "folder" ? (
        <WikiFolderPane tabId={tabId} view={{ ...view, mode: "folder", path: filePath }} paused={paused} />
      ) : fileLoad.state === "error" ? (
        <div className="cv-wiki-notice" data-warn>
          <IconWarning size={14} />
          <div className="cv-wiki-errorstack">
            <p>
              {view.rev && fileLoad.access === "missing"
                ? t("This revision is unavailable")
                : view.rev && fileLoad.access === "denied"
                  ? t("Access unavailable")
                  : fileLoad.access === "denied"
                    ? t("You don't have read access to this wiki file.")
                    : fileLoad.access === "missing"
                      ? t("This wiki file was moved or removed.")
                      : fileLoad.message}
            </p>
            <button
              type="button"
              className="btn btn-ghost"
              onClick={() => updateWikiView(tabId, { mode: "search", query: baseName(filePath), title: t("Wiki search") })}
            >
              {t("Search similar in Wiki")}
            </button>
          </div>
        </div>
      ) : fileLoad.state === "text" ? (
        <>
          <div className="cv-wiki-filemeta num">
            {fileLoad.page.mtime ? <span>{t("Updated")} {relTime(fileLoad.page.mtime)}</span> : null}
            {fileLoad.page.edited_by ? (
              <span>{t("by")} {whoLabel(fileLoad.page.edited_by, undefined, t)}</span>
            ) : null}
            {fileLoad.page.rev ? <code className="mono">{shortWikiRev(fileLoad.page.rev)}</code> : null}
            {fileLoad.listing?.locked ? <span className="wikicard-lock"><IconLock size={11} /> {t("Locked")}</span> : null}
            <span className="cv-gap" />
            {canQuickEdit && !editing ? (
              <button type="button" className="btn btn-ghost" onClick={startEdit}>
                <IconEdit size={12} /> {t("Quick edit")}
              </button>
            ) : null}
          </div>

          {editing ? (
            <div className="cv-wiki-editorwrap">
              {saveError ? (
                <div className="cv-wiki-notice" data-warn>
                  <IconWarning size={14} />
                  <span>{saveError}</span>
                  {conflict ? (
                    <button
                      type="button"
                      className="btn btn-ghost"
                      onClick={() => {
                        setEditing(false);
                        setReloadNonce((n) => n + 1);
                      }}
                    >
                      {t("Reload")}
                    </button>
                  ) : null}
                </div>
              ) : null}
              <textarea
                className="cv-wiki-editor mono"
                value={draft}
                onChange={(e) => setDraft(e.target.value)}
                rows={18}
                aria-label={t("Edit wiki page")}
              />
              <div className="cv-wiki-editoractions">
                <button type="button" className="btn btn-ghost" onClick={() => setEditing(false)} disabled={saving}>
                  {t("Cancel")}
                </button>
                <button type="button" className="btn btn-primary" onClick={saveEdit} disabled={saving}>
                  {saving ? t("Saving…") : t("Save")}
                </button>
              </div>
            </div>
          ) : fileLoad.kind === "md" ? (
            <div className="cv-wiki-reader" onClickCapture={handleReaderClick}>
              <WikiReader
                path={filePath}
                text={fileLoad.page.text ?? ""}
                header={(heading) => (heading ? <h1 className="cv-wiki-pagetitle">{heading}</h1> : null)}
              />
            </div>
          ) : (
            <WikiSourcePreview text={fileLoad.page.text ?? ""} format={fileLoad.kind === "json" ? "json" : "text"} />
          )}
        </>
      ) : (
        <div className="cv-wiki-binary">
          <div className="cv-wiki-filemeta num">
            <span>{t(kindLabel(filePath, fileLoad.listing.mime))}</span>
            {typeof fileLoad.listing.size === "number" ? <span>{fmtBytes(fileLoad.listing.size)}</span> : null}
            {statusText(fileLoad.listing.status) ? (
              <span>{t(statusText(fileLoad.listing.status)!.text)}</span>
            ) : null}
          </div>
          {fileLoad.kind === "image" ? (
            <WikiCanvasImage path={filePath} alt={baseName(filePath)} />
          ) : blobState.kind === "loading" ? (
            <div className="cv-wiki-loading">{t("Loading preview…")}</div>
          ) : blobState.kind === "error" ? (
            <div className="cv-wiki-notice" data-warn>
              <IconWarning size={14} />
              <span>{blobState.message}</span>
            </div>
          ) : blobState.kind === "pdf" ? (
            <PdfDocumentView
              title={baseName(filePath)}
              bytes={blobState.bytes}
              onOpenTab={() => navigate(fullWikiHrefFor(view))}
              onDownload={() => {
                const a = document.createElement("a");
                a.href = blobState.downloadUrl;
                a.download = baseName(filePath);
                a.click();
              }}
            />
          ) : blobState.kind === "media" ? (
            <div className="cv-wiki-mediaframe">
              <video src={blobState.url} controls className="cv-wiki-video" />
            </div>
          ) : (
            <div className="cv-wiki-downloadcard">
              <p className="cv-wiki-muted">
                {t("Inline preview is disabled for this file type. Download to inspect safely.")}
              </p>
              <button
                type="button"
                className="btn btn-primary"
                onClick={() => {
                  const ac = new AbortController();
                  void wikiBlob(filePath, ac.signal).then((blob) => triggerBlobDownload(blob, baseName(filePath)));
                }}
              >
                {t("Download file")}
              </button>
            </div>
          )}
        </div>
      )}
    </div>
  );
}

function WikiCanvasImage({ path, alt }: { path: string; alt: string }) {
  const t = useTranslate();
  const { src, error, loading } = useWikiBlobSource(path, "image");
  if (error) {
    return (
      <div className="cv-wiki-notice" data-warn>
        <IconWarning size={14} />
        <span>{error}</span>
      </div>
    );
  }
  if (loading || !src) return <div className="cv-wiki-loading">{t("Loading preview…")}</div>;
  return (
    <div className="cv-wiki-mediaframe">
      <img src={src} alt={alt} className="cv-wiki-img" />
    </div>
  );
}
