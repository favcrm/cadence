import { useEffect, useMemo, useState, type FormEvent } from "react";
import { useTranslate } from "../../lib/locale";
import { privateReadsAllowed } from "../../lib/privateSession";
import { IconFolder, IconLock, IconSearch, IconWarning } from "../../ui/icons";
import { wiki, type WikiEntry, type WikiSearchResponse } from "../wiki/api";
import { baseName } from "../wiki/paths";
import { filterHits, groupHits, snippetParts, TYPE_FILTERS, type SearchResult, type TypeFilter } from "../wiki/search";
import { KindIcon } from "../wiki/shared";
import { updateWikiView } from "./canvasStore";
import {
  classifyWikiAccessError,
  normalizeWikiFilter,
  type WikiAccessErrorKind,
  type WikiSearchDrillContext,
  type WikiViewRef,
} from "./wikiView";

const MAX_STEPPER_HITS = 25;

const FILTER_LABELS: Record<TypeFilter, string> = {
  all: "All",
  pages: "Wiki pages",
  images: "Images",
  video: "Video",
  pdf: "PDF",
};

export function WikiViewSearchPane({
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
