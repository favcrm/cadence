import { useEffect, useState } from "react";
import type { Route } from "../../lib/router";
import { navigate } from "../../lib/useLocation";
import { wiki } from "./api";
import { filterHits, groupHits, snippetParts, TYPE_FILTERS, type SearchHit, type TypeFilter } from "./search";
import Link from "../../ui/Link";
import Button from "../../ui/Button";
import { EmptyCard, Failure, Loading, Note, useWikiScope, WikiToolbar } from "./shared";
import type { WikiRoute } from "./Wiki";
import { withinScope } from "./scope";
import { useTranslate } from "../../lib/locale";
import { ManagedFileResults, useManagedFiles } from "./ManagedFileViews";

const FILTER_LABELS: Record<TypeFilter, string> = { all: "All", pages: "Pages", images: "Images", video: "Video", pdf: "PDF" };

/**
 * Search (CAD-581): the query lives in the URL (`/wiki/search/<query>`),
 * the type chips filter the hits client-side, and every result renders
 * its path, name and snippet with the query's occurrences marked.
 */

export default function SearchPane({
  route,
  navHref,
  managedFiles,
}: {
  route: WikiRoute;
  navHref: (route: Route) => string;
  managedFiles?: boolean;
}) {
  const t = useTranslate();
  const scope = useWikiScope();
  const query = route.query ?? "";
  const [value, setValue] = useState(query);
  const [hits, setHits] = useState<SearchHit[] | null>(null);
  const [partial, setPartial] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [filter, setFilter] = useState<TypeFilter>("all");
  const includeFiles = !!managedFiles && !!query && filter !== "pages" && filter !== "video";
  const files = useManagedFiles({ path: scope?.root ?? "", query }, !!managedFiles && !!query);
  const shownFiles = !includeFiles ? [] : files.rows?.filter(({ file }) =>
    filter === "all" || (filter === "images" && file.kind === "image") || (filter === "pdf" && file.kind === "pdf"),
  );

  useEffect(() => setValue(query), [query]);

  useEffect(() => {
    if (!query) {
      setHits(null);
      setPartial(false);
      setError(null);
      return;
    }
    let cancelled = false;
    setHits(null);
    setPartial(false);
    setError(null);
    wiki
      .search(query, undefined, scope?.root)
      .then((resp) => {
        if (cancelled) return;
        setHits((resp.hits ?? resp.results ?? []).filter((hit) => !scope || withinScope(hit.path, scope.root)));
        setPartial(resp.partial === true);
      })
      .catch((e) => {
        if (!cancelled) setError(e instanceof Error ? e.message : String(e));
      });
    return () => {
      cancelled = true;
    };
  }, [query, scope?.root]);

  const shown = hits ? groupHits(filterHits(hits, filter)) : null;

  return (
    <>
      <WikiToolbar path="" navHref={navHref} label={t("Search")} actions={<>
          {TYPE_FILTERS.map((type) => (
            <button
              key={type}
              type="button"
              className={`wk-fchip${filter === type ? " on" : ""}`}
              aria-pressed={filter === type}
              onClick={() => setFilter(type)}
            >
              {FILTER_LABELS[type]}
            </button>
          ))}
      </>}>
        <form noValidate
          className="wk-sinput"
          onSubmit={(e) => {
            e.preventDefault();
            navigate(navHref({ screen: "wiki", mode: "search", path: null, query: value.trim() || null }));
          }}
        >
          <input
            className="field"
            type="search"
            name="q"
            enterKeyHint="search"
            value={value}
            aria-label={scope ? t("Search project context") : t("Search the wiki")}
            placeholder={t("Search pages and files…")}
            onChange={(e) => setValue(e.target.value)}
          />
          <Button type="submit">{t("Search")}</Button>
        </form>
      </WikiToolbar>
      {files.error !== null && includeFiles && <Failure what="file search failed" error={files.error} />}
      {!!shownFiles?.length && <ManagedFileResults rows={shownFiles} navHref={navHref} />}

      {error !== null ? (
        <Failure what="search failed" error={error} />
      ) : !query ? (
        <EmptyCard title={scope ? t("Search project context") : t("Search the wiki")}>
          {t("Enter a word or path, then choose Search.")}
        </EmptyCard>
      ) : shown === null ? (
        <Loading what={`searching for “${query}”…`} />
      ) : includeFiles && !shownFiles && files.error === null && shown.length === 0 ? (
        <Loading what={`searching files for “${query}”…`} />
      ) : shown.length === 0 ? (
        !shownFiles?.length && (!includeFiles || files.error === null) && (
          <EmptyCard title={t("No matches")}>
            {t("No matches for")} <span className="num">{query}</span>
            {filter !== "all" ? ` ${t("among")} ${filter}` : ""}.
          </EmptyCard>
        )
      ) : (
        <>
          {partial && (
            <Note>
              {t("No page matched every word — these results match some of them.")}
            </Note>
          )}
          <div className="wk-sres">
            {shown.map((file) => (
              <div key={file.path} className="card wk-srow">
                <div className="wk-spath num">{scope ? file.path.slice(scope.root.length + 1) : file.path}</div>
                <div className="wk-sheading">
                  <Link
                    className="wk-sname lnk"
                    href={navHref({ screen: "wiki", mode: "browse", path: file.path, query: null })}
                  >
                    {file.name}
                  </Link>
                  <span className="wk-smatches">{file.matches.length} {file.matches.length === 1 ? "match" : "matches"}</span>
                </div>
                <div className="wk-sexcerpts">
                  {file.matches.slice(0, 3).map((hit, index) => (
                    <div key={index} className="wk-snip">
                      {hit.line != null && <span className="wk-sline num">{t("Line")} {hit.line}</span>}
                      <span>{snippetParts(hit.snippet, query).map((part, i) =>
                        part.mark ? <mark key={i}>{part.text}</mark> : <span key={i}>{part.text}</span>,
                      )}</span>
                    </div>
                  ))}
                </div>
                {file.matches.length > 3 && <div className="wk-smatches wk-smore">{file.matches.length - 3} {file.matches.length === 4 ? t("more match") : t("more matches")} {t("in this file")}</div>}
              </div>
            ))}
          </div>
        </>
      )}
    </>
  );
}
